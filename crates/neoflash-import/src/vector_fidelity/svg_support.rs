//! SVG geometry, `viewBox`, planar clip intersection, and font-outline helpers (`IO-42`..`IO-45`, `IO-47`, `IO-53`).

use base64::Engine as _;
use neoflash_core::{
    BooleanOp, FillRule, PathCommand, PortableFontMetrics, Project, boolean_paths,
    extract_ttc_face_to_sfnt, resolve_project_font_bytes, select_best_sfnt_face_index,
    sfnt_view_bytes, split_bezier_path_with_segments,
};
use roxmltree::Node;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Convert an SVG elliptical arc (`A`/`a`) from `(x1, y1)` to `(x2, y2)` into `<= 4` cubic
/// Bézier segments per W3C SVG 1.1 Appendix F.6, bounded by `max_commands`.
#[allow(clippy::too_many_arguments)]
pub(super) fn svg_arc_to_cubics(
    commands: &mut Vec<PathCommand>,
    x1: f64,
    y1: f64,
    rx_in: f64,
    ry_in: f64,
    x_axis_rotation_deg: f64,
    large_arc: bool,
    sweep: bool,
    x2: f64,
    y2: f64,
    max_commands: usize,
) {
    if commands.len() >= max_commands {
        return;
    }
    if (x1 - x2).abs() <= 1e-12 && (y1 - y2).abs() <= 1e-12 {
        return;
    }
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if !rx.is_finite()
        || !ry.is_finite()
        || rx <= 1e-12
        || ry <= 1e-12
        || !x_axis_rotation_deg.is_finite()
    {
        commands.push(PathCommand::LineTo { x: x2, y: y2 });
        return;
    }

    let phi = x_axis_rotation_deg.rem_euclid(360.0).to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();

    let dx2 = (x1 - x2) * 0.5;
    let dy2 = (y1 - y2) * 0.5;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    let mut rx2 = rx * rx;
    let mut ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let lambda = x1p2 / rx2 + y1p2 / ry2;
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
        rx2 = rx * rx;
        ry2 = ry * ry;
    }

    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = rx2 * y1p2 + ry2 * x1p2;
    let coef_mag = if den > 1e-24 { (num / den).sqrt() } else { 0.0 };
    let coef = if large_arc == sweep {
        -coef_mag
    } else {
        coef_mag
    };
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);

    let center_x = cos_phi * cxp - sin_phi * cyp + (x1 + x2) * 0.5;
    let center_y = sin_phi * cxp + cos_phi * cyp + (y1 + y2) * 0.5;

    let vec_angle = |ux: f64, uy: f64, vx: f64, vy: f64| -> f64 {
        let dot = ux * vx + uy * vy;
        let cross = ux * vy - uy * vx;
        cross.atan2(dot)
    };

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f64::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f64::consts::TAU;
    }
    if dtheta.abs() <= 1e-12 {
        commands.push(PathCommand::LineTo { x: x2, y: y2 });
        return;
    }

    let n_segs =
        ((dtheta.abs() / (std::f64::consts::FRAC_PI_2 + 1e-9)).ceil() as usize).clamp(1, 4);
    let seg_angle = dtheta / (n_segs as f64);
    let alpha = (4.0 / 3.0) * (seg_angle * 0.25).tan();

    let map_pt = |px: f64, py: f64| -> (f64, f64) {
        (
            center_x + cos_phi * rx * px - sin_phi * ry * py,
            center_y + sin_phi * rx * px + cos_phi * ry * py,
        )
    };

    for i in 0..n_segs {
        if commands.len() >= max_commands {
            break;
        }
        let a0 = theta1 + (i as f64) * seg_angle;
        let a1 = a0 + seg_angle;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let (cx1, cy1) = map_pt(c0 - alpha * s0, s0 + alpha * c0);
        let (cx2, cy2) = map_pt(c1 + alpha * s1, s1 - alpha * c1);
        let (ex, ey) = if i + 1 == n_segs {
            (x2, y2)
        } else {
            map_pt(c1, s1)
        };
        commands.push(PathCommand::CubicTo {
            cx1,
            cy1,
            cx2,
            cy2,
            x: ex,
            y: ey,
        });
    }
}

/// Parse an SVG length attribute (`100`, `100px`, `72pt`, `2.54cm`, `25.4mm`, `1in`, `6pc`) into CSS px.
/// Percentage lengths (`100%`) return `None` so callers fall back to `viewBox` or Stage dimensions.
pub(super) fn parse_svg_length_px(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.ends_with('%') {
        return None;
    }
    let (num_str, factor) = if let Some(v) = s.strip_suffix("px") {
        (v, 1.0)
    } else if let Some(v) = s.strip_suffix("pt") {
        (v, 96.0 / 72.0)
    } else if let Some(v) = s.strip_suffix("pc") {
        (v, 16.0)
    } else if let Some(v) = s.strip_suffix("mm") {
        (v, 96.0 / 25.4)
    } else if let Some(v) = s.strip_suffix("cm") {
        (v, 96.0 / 2.54)
    } else if let Some(v) = s.strip_suffix("in") {
        (v, 96.0)
    } else {
        (s, 1.0)
    };
    let val = num_str.trim().parse::<f64>().ok()?;
    (val.is_finite() && val > 0.0).then_some(val * factor)
}

pub(super) fn parse_svg_viewbox_attr(raw: &str) -> Option<[f64; 4]> {
    let nums: Vec<f64> = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if nums.len() == 4 && nums.iter().all(|n| n.is_finite()) && nums[2] > 0.0 && nums[3] > 0.0 {
        Some([nums[0], nums[1], nums[2], nums[3]])
    } else {
        None
    }
}

/// Compute the 2D affine matrix `[a, b, c, d, tx, ty]` mapping SVG `viewBox = [vx, vy, vw, vh]`
/// into `[0..vp_w, 0..vp_h]` according to `preserveAspectRatio`.
pub(super) fn compute_svg_viewbox_matrix(
    vb: [f64; 4],
    vp_w: f64,
    vp_h: f64,
    par_attr: Option<&str>,
) -> [f64; 6] {
    let [vx, vy, vw, vh] = vb;
    if vw <= 0.0 || vh <= 0.0 || vp_w <= 0.0 || vp_h <= 0.0 {
        return [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    }
    let mut iter = par_attr.unwrap_or("").split_ascii_whitespace().peekable();
    if iter.peek() == Some(&"defer") {
        iter.next();
    }
    let align = iter.next().unwrap_or("xMidYMid");
    let meet_or_slice = iter.next().unwrap_or("meet");

    if align == "none" {
        let sx = vp_w / vw;
        let sy = vp_h / vh;
        return [sx, 0.0, 0.0, sy, -vx * sx, -vy * sy];
    }

    let scale_x = vp_w / vw;
    let scale_y = vp_h / vh;
    let scale = if meet_or_slice == "slice" {
        scale_x.max(scale_y)
    } else {
        scale_x.min(scale_y)
    };

    let (x_align, y_align) = match align {
        "xMinYMin" => (0.0, 0.0),
        "xMidYMin" => (0.5, 0.0),
        "xMaxYMin" => (1.0, 0.0),
        "xMinYMid" => (0.0, 0.5),
        "xMidYMid" => (0.5, 0.5),
        "xMaxYMid" => (1.0, 0.5),
        "xMinYMax" => (0.0, 1.0),
        "xMidYMax" => (0.5, 1.0),
        "xMaxYMax" => (1.0, 1.0),
        _ => (0.5, 0.5),
    };

    let tx = -vx * scale + (vp_w - vw * scale) * x_align;
    let ty = -vy * scale + (vp_h - vh * scale) * y_align;
    [scale, 0.0, 0.0, scale, tx, ty]
}

/// Ensure every non-empty subpath ends with `PathCommand::Close` so `boolean_paths` sees closed
/// contours even when SVG / PostScript / PDF fill commands omitted an explicit `Z`/`closepath`.
pub(super) fn ensure_closed_subpaths(commands: &[PathCommand]) -> Vec<PathCommand> {
    let mut out = Vec::with_capacity(commands.len() + 2);
    let mut in_subpath = false;
    let mut has_segment = false;
    for &cmd in commands {
        match cmd {
            PathCommand::MoveTo { .. } => {
                if in_subpath && has_segment {
                    out.push(PathCommand::Close);
                }
                in_subpath = true;
                has_segment = false;
                out.push(cmd);
            }
            PathCommand::Close => {
                if in_subpath {
                    out.push(PathCommand::Close);
                    in_subpath = false;
                    has_segment = false;
                }
            }
            _ => {
                if in_subpath {
                    has_segment = true;
                    out.push(cmd);
                }
            }
        }
    }
    if in_subpath && has_segment {
        out.push(PathCommand::Close);
    }
    out
}

/// Intersect two clip path geometries `(a_cmds, a_rule)` and `(b_cmds, b_rule)` into a single
/// compound path with `FillRule::NonZero`. An empty `Vec<PathCommand>` represents an empty
/// (disjoint) clip region that clips away all subsequent drawing in the scope.
pub(super) fn intersect_clip_paths(
    a_cmds: &[PathCommand],
    a_rule: FillRule,
    b_cmds: &[PathCommand],
    b_rule: FillRule,
) -> (Vec<PathCommand>, FillRule) {
    if a_cmds.is_empty() || b_cmds.is_empty() {
        return (Vec::new(), FillRule::NonZero);
    }
    let closed_a = ensure_closed_subpaths(a_cmds);
    let closed_b = ensure_closed_subpaths(b_cmds);
    let shapes = boolean_paths(
        &closed_a,
        a_rule,
        &closed_b,
        b_rule,
        BooleanOp::Intersection,
    );
    let combined: Vec<PathCommand> = shapes.into_iter().flatten().collect();
    (combined, FillRule::NonZero)
}

/// Clip a filled path against `(clip_cmds, clip_rule)`, returning `(clipped_cmds, FillRule::NonZero)`.
pub(super) fn clip_fill_commands(
    fill_cmds: &[PathCommand],
    fill_rule: FillRule,
    clip_cmds: &[PathCommand],
    clip_rule: FillRule,
) -> (Vec<PathCommand>, FillRule) {
    intersect_clip_paths(fill_cmds, fill_rule, clip_cmds, clip_rule)
}

fn eval_cmd_at(p0: [f64; 2], cmd: PathCommand, t: f64) -> [f64; 2] {
    let u = 1.0 - t;
    match cmd {
        PathCommand::MoveTo { x, y } => [x, y],
        PathCommand::LineTo { x, y } => [p0[0] + (x - p0[0]) * t, p0[1] + (y - p0[1]) * t],
        PathCommand::QuadraticTo { cx, cy, x, y } => [
            u * u * p0[0] + 2.0 * u * t * cx + t * t * x,
            u * u * p0[1] + 2.0 * u * t * cy + t * t * y,
        ],
        PathCommand::CubicTo {
            cx1,
            cy1,
            cx2,
            cy2,
            x,
            y,
        } => [
            u * u * u * p0[0] + 3.0 * u * u * t * cx1 + 3.0 * u * t * t * cx2 + t * t * t * x,
            u * u * u * p0[1] + 3.0 * u * u * t * cy1 + 3.0 * u * t * t * cy2 + t * t * t * y,
        ],
        PathCommand::Close => p0,
    }
}

fn flatten_commands_to_rings(commands: &[PathCommand]) -> Vec<Vec<[f64; 2]>> {
    let closed = ensure_closed_subpaths(commands);
    let mut rings = Vec::new();
    let mut cur: Vec<[f64; 2]> = Vec::new();
    let mut cursor = [0.0, 0.0];
    let mut start = [0.0, 0.0];
    for cmd in closed {
        match cmd {
            PathCommand::MoveTo { x, y } => {
                if cur.len() >= 3 {
                    rings.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                cursor = [x, y];
                start = cursor;
                cur.push(cursor);
            }
            PathCommand::LineTo { x, y } => {
                cursor = [x, y];
                cur.push(cursor);
            }
            PathCommand::QuadraticTo { .. } | PathCommand::CubicTo { .. } => {
                let p0 = cursor;
                const STEPS: usize = 16;
                for s in 1..=STEPS {
                    let pt = eval_cmd_at(p0, cmd, s as f64 / STEPS as f64);
                    cur.push(pt);
                    cursor = pt;
                }
            }
            PathCommand::Close => {
                if cur.len() >= 3 {
                    if (cursor[0] - start[0]).hypot(cursor[1] - start[1]) > 1e-6 {
                        cur.push(start);
                    }
                    rings.push(std::mem::take(&mut cur));
                } else {
                    cur.clear();
                }
                cursor = start;
            }
        }
    }
    if cur.len() >= 3 {
        rings.push(cur);
    }
    rings
}

fn point_on_segment(p: [f64; 2], a: [f64; 2], b: [f64; 2], eps: f64) -> bool {
    let abx = b[0] - a[0];
    let aby = b[1] - a[1];
    let len2 = abx * abx + aby * aby;
    if len2 <= 1e-18 {
        return (p[0] - a[0]).hypot(p[1] - a[1]) <= eps;
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * aby) / len2).clamp(0.0, 1.0);
    let proj = [a[0] + abx * t, a[1] + aby * t];
    (p[0] - proj[0]).hypot(p[1] - proj[1]) <= eps
}

fn point_in_or_on_rings(p: [f64; 2], rings: &[Vec<[f64; 2]>], rule: FillRule) -> bool {
    let mut winding = 0i32;
    let mut crossings = 0u32;
    for ring in rings {
        if ring.len() < 2 {
            continue;
        }
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            if point_on_segment(p, a, b, 1e-3) {
                return true;
            }
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x_hit = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if p[0] < x_hit {
                    crossings += 1;
                }
            }
            if a[1] <= p[1] {
                if b[1] > p[1]
                    && ((b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1])) > 0.0
                {
                    winding += 1;
                }
            } else if b[1] <= p[1]
                && ((b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1])) < 0.0
            {
                winding -= 1;
            }
        }
    }
    match rule {
        FillRule::EvenOdd => (crossings & 1) == 1,
        FillRule::NonZero => winding != 0,
    }
}

/// Clip a stroked path against `(clip_cmds, clip_rule)` while preserving exact Bézier sub-arcs.
pub(super) fn clip_stroke_commands(
    stroke_cmds: &[PathCommand],
    clip_cmds: &[PathCommand],
    clip_rule: FillRule,
) -> Vec<PathCommand> {
    if stroke_cmds.is_empty() || clip_cmds.is_empty() {
        return Vec::new();
    }
    let clip_rings = flatten_commands_to_rings(clip_cmds);
    if clip_rings.is_empty() {
        return Vec::new();
    }
    let mut cutters = Vec::new();
    for ring in &clip_rings {
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            if (a[0] - b[0]).hypot(a[1] - b[1]) > 1e-9 {
                cutters.push((a, b));
            }
        }
    }

    // Expand `Close` into explicit `LineTo` back to subpath start so closed stroked outlines split cleanly.
    let mut expanded = Vec::with_capacity(stroke_cmds.len() + 2);
    let mut cursor = [0.0, 0.0];
    let mut start = [0.0, 0.0];
    for &cmd in stroke_cmds {
        match cmd {
            PathCommand::MoveTo { x, y } => {
                cursor = [x, y];
                start = cursor;
                expanded.push(cmd);
            }
            PathCommand::Close => {
                if (cursor[0] - start[0]).hypot(cursor[1] - start[1]) > 1e-6 {
                    expanded.push(PathCommand::LineTo {
                        x: start[0],
                        y: start[1],
                    });
                }
                cursor = start;
            }
            _ => {
                cursor = eval_cmd_at(cursor, cmd, 1.0);
                expanded.push(cmd);
            }
        }
    }

    let pieces = split_bezier_path_with_segments(&expanded, &cutters);
    let mut out = Vec::new();
    for piece in pieces {
        let mut p_cur = [0.0, 0.0];
        let mut pen_down = false;
        for cmd in piece {
            match cmd {
                PathCommand::MoveTo { x, y } => {
                    p_cur = [x, y];
                    pen_down = false;
                }
                PathCommand::LineTo { .. }
                | PathCommand::QuadraticTo { .. }
                | PathCommand::CubicTo { .. } => {
                    let mid = eval_cmd_at(p_cur, cmd, 0.5);
                    let next_pt = eval_cmd_at(p_cur, cmd, 1.0);
                    if point_in_or_on_rings(mid, &clip_rings, clip_rule) {
                        if !pen_down {
                            out.push(PathCommand::MoveTo {
                                x: p_cur[0],
                                y: p_cur[1],
                            });
                            pen_down = true;
                        }
                        out.push(cmd);
                    } else {
                        pen_down = false;
                    }
                    p_cur = next_pt;
                }
                PathCommand::Close => {
                    pen_down = false;
                }
            }
        }
    }
    out
}

/// Extract embedded `@font-face` `data:` SFNT/WOFF binaries from `<style>` blocks inside an SVG.
pub(super) fn parse_svg_embedded_font_faces(root: Node<'_, '_>) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for node in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "style")
    {
        let css: String = node
            .children()
            .filter(|c| c.is_text())
            .filter_map(|c| c.text())
            .collect();
        let mut rest = css.as_str();
        while let Some(idx) = rest.find("@font-face") {
            let after = &rest[idx + "@font-face".len()..];
            let Some(open) = after.find('{') else { break };
            let Some(close) = after[open + 1..].find('}') else {
                break;
            };
            let body = &after[open + 1..open + 1 + close];
            rest = &after[open + 1 + close + 1..];

            let mut family_opt = None;
            let mut data_bytes_opt = None;
            for decl in body.split(';') {
                let Some((prop, val)) = decl.split_once(':') else {
                    continue;
                };
                let prop_lc = prop.trim().to_ascii_lowercase();
                let val_trim = val.trim();
                if prop_lc == "font-family" {
                    let cleaned = val_trim.trim_matches(['"', '\'']).trim();
                    if !cleaned.is_empty() {
                        family_opt = Some(normalize_font_key(cleaned));
                    }
                } else if prop_lc == "src"
                    && let Some(data_idx) = val_trim.find("data:")
                {
                    let from_data = &val_trim[data_idx..];
                    let end_idx = from_data.find([')', '"', '\'']).unwrap_or(from_data.len());
                    let data_uri = &from_data[..end_idx];
                    if let Some((_, b64_part)) = data_uri.split_once(";base64,") {
                        if out.len() >= 64 {
                            continue;
                        }
                        let total_so_far: usize = out.values().map(Vec::len).sum();
                        let cleaned_b64: String = b64_part
                            .chars()
                            .filter(|c| !c.is_ascii_whitespace())
                            .collect();
                        if cleaned_b64.len() <= 16 * 1024 * 1024
                            && let Ok(decoded) =
                                base64::engine::general_purpose::STANDARD.decode(cleaned_b64)
                            && total_so_far.saturating_add(decoded.len()) <= 64 * 1024 * 1024
                        {
                            data_bytes_opt = Some(decoded);
                        }
                    }
                }
            }
            if let (Some(fam), Some(bytes)) = (family_opt, data_bytes_opt) {
                out.insert(fam, bytes);
            }
        }
    }
    out
}

fn normalize_font_key(raw: &str) -> String {
    raw.trim()
        .trim_matches(['"', '\''])
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn system_font_file_index() -> &'static BTreeMap<String, Vec<PathBuf>> {
    static INDEX: OnceLock<BTreeMap<String, Vec<PathBuf>>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/System/Library/Fonts/Supplemental"),
            PathBuf::from("/Library/Fonts"),
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
            PathBuf::from(r"C:\Windows\Fonts"),
        ];
        if let Ok(home) = std::env::var("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
        let mut index: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        let mut stack = dirs;
        let mut visited_dirs = 0usize;
        while let Some(dir) = stack.pop() {
            if visited_dirs >= 128 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            visited_dirs += 1;
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_dir() {
                    stack.push(path);
                    continue;
                }
                let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                    continue;
                };
                if !matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "ttf" | "otf" | "ttc" | "woff"
                ) {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let key = normalize_font_key(stem);
                if !key.is_empty() {
                    index.entry(key.clone()).or_default().push(path.clone());
                    // Also index base family before `-Regular`, `-Bold`, ` Bold`, etc.
                    for suffix in [
                        "regular",
                        "bolditalic",
                        "boldoblique",
                        "bold",
                        "italic",
                        "oblique",
                        "roman",
                        "medium",
                    ] {
                        if let Some(stripped) = key.strip_suffix(suffix)
                            && !stripped.is_empty()
                        {
                            index
                                .entry(stripped.to_owned())
                                .or_default()
                                .push(path.clone());
                        }
                    }
                }
            }
        }
        index
    })
}

fn load_metrics_from_raw_bytes(
    family: &str,
    raw_bytes: &[u8],
    bold: bool,
    italic: bool,
) -> Option<Arc<PortableFontMetrics>> {
    let face_idx = select_best_sfnt_face_index(raw_bytes, family, bold, italic);
    let sfnt = extract_ttc_face_to_sfnt(raw_bytes, face_idx)
        .or_else(|| sfnt_view_bytes(raw_bytes).map(|cow| cow.into_owned()))?;
    let metrics = PortableFontMetrics::from_bytes(family, &sfnt).ok()?;
    (!metrics.glyphs.is_empty()).then(|| Arc::new(metrics))
}

fn load_cached_system_font_metrics(
    path: &Path,
    family: &str,
    bold: bool,
    italic: bool,
) -> Option<Arc<PortableFontMetrics>> {
    type CacheMap = HashMap<(PathBuf, bool, bool), Option<Arc<PortableFontMetrics>>>;
    static CACHE: OnceLock<Mutex<CacheMap>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (path.to_path_buf(), bold, italic);
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return cached.clone();
    }
    let loaded = std::fs::metadata(path)
        .ok()
        .filter(|m| m.len() <= 64 * 1024 * 1024)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|bytes| load_metrics_from_raw_bytes(family, &bytes, bold, italic));
    if let Ok(mut guard) = cache.lock()
        && guard.len() < 128
    {
        guard.insert(key, loaded.clone());
    }
    loaded
}

fn expand_font_family_candidates(font_family_raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for part in font_family_raw.split(',') {
        let trimmed = part.trim().trim_matches(['"', '\'']).trim();
        if trimmed.is_empty() {
            continue;
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "sans-serif" | "system-ui" | "-apple-system" | "ui-sans-serif" | "_sans" => {
                for cand in [
                    "Helvetica",
                    "Arial",
                    "Helvetica Neue",
                    "DejaVu Sans",
                    "Liberation Sans",
                    "FreeSans",
                    "Segoe UI",
                ] {
                    out.push((cand.to_owned(), normalize_font_key(cand)));
                }
            }
            "serif" | "ui-serif" | "_serif" => {
                for cand in [
                    "Times New Roman",
                    "Times",
                    "Georgia",
                    "DejaVu Serif",
                    "Liberation Serif",
                    "FreeSerif",
                ] {
                    out.push((cand.to_owned(), normalize_font_key(cand)));
                }
            }
            "monospace" | "ui-monospace" | "_typewriter" => {
                for cand in [
                    "Menlo",
                    "Courier New",
                    "Courier",
                    "SFNSMono",
                    "DejaVu Sans Mono",
                    "Liberation Mono",
                    "FreeMono",
                    "Consolas",
                ] {
                    out.push((cand.to_owned(), normalize_font_key(cand)));
                }
            }
            _ => {
                let key = normalize_font_key(trimmed);
                if !key.is_empty() {
                    out.push((trimmed.to_owned(), key));
                }
            }
        }
    }
    out
}

fn resolve_svg_font_metrics_for_text(
    project: &Project,
    embedded_faces: &BTreeMap<String, Vec<u8>>,
    font_family_raw: &str,
    bold: bool,
    italic: bool,
    text: &str,
) -> Option<Arc<PortableFontMetrics>> {
    let candidates = expand_font_family_candidates(font_family_raw);
    let covers_text = |m: &PortableFontMetrics| -> bool {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .all(|ch| m.has_outline_for_char(ch))
    };

    for (display_name, key) in &candidates {
        if let Some(bytes) = embedded_faces.get(key)
            && let Some(m) = load_metrics_from_raw_bytes(display_name, bytes, bold, italic)
            && covers_text(&m)
        {
            return Some(m);
        }
        if let Some(bytes) = resolve_project_font_bytes(project, display_name, bold, italic)
            && let Some(m) = load_metrics_from_raw_bytes(display_name, &bytes, bold, italic)
            && covers_text(&m)
        {
            return Some(m);
        }
        if let Some(paths) = system_font_file_index().get(key) {
            for path in paths {
                if let Some(m) = load_cached_system_font_metrics(path, display_name, bold, italic)
                    && covers_text(&m)
                {
                    return Some(m);
                }
            }
        }
    }
    None
}

/// Extract real glyph outline `PathCommand`s for an SVG `<text>` element at baseline `(x, y)`.
/// Returns `None` when no matching embedded/project/system font provides real glyph outlines for
/// all non-whitespace characters in `text`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn try_svg_text_to_outline_commands(
    project: &Project,
    embedded_faces: &BTreeMap<String, Vec<u8>>,
    text: &str,
    x: f64,
    y: f64,
    font_family_raw: &str,
    font_size: f64,
    bold: bool,
    italic: bool,
    text_anchor: &str,
) -> Option<Vec<PathCommand>> {
    let metrics = resolve_svg_font_metrics_for_text(
        project,
        embedded_faces,
        font_family_raw,
        bold,
        italic,
        text,
    )?;
    let size = font_size.max(1.0);
    let upm = f64::from(metrics.units_per_em.max(1));
    let scale = size / upm;
    let ascent_px = f64::from(metrics.ascent.max(1)) * scale;
    let line_h = size * 1.2;

    let mut commands = Vec::new();
    for (line_idx, line) in text.split('\n').enumerate() {
        let line_width: f64 = line
            .chars()
            .filter(|&c| c != '\r')
            .map(|c| f64::from(metrics.advance_for_char(c)) * scale)
            .sum();
        let start_x = match text_anchor.trim().to_ascii_lowercase().as_str() {
            "middle" => x - line_width * 0.5,
            "end" => x - line_width,
            _ => x,
        };
        let top_y = y - ascent_px + (line_idx as f64) * line_h;
        let mut cur_x = start_x;
        for ch in line.chars() {
            if ch == '\r' {
                continue;
            }
            let adv = f64::from(metrics.advance_for_char(ch)) * scale;
            if !ch.is_whitespace() {
                let glyph_cmds = metrics.try_glyph_outline(ch, cur_x, top_y, size)?;
                commands.extend(glyph_cmds);
            }
            cur_x += adv;
        }
    }
    (!commands.is_empty()).then_some(commands)
}
