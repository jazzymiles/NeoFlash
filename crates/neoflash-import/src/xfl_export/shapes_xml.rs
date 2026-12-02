//! XFL DOMShape contour quantization, cubic-to-quadratic subdivision, and XML formatting helpers.
use super::*;

pub(super) struct ShapePaintSpec {
    pub(super) fill_color: Color,
    pub(super) fill_gradient: Option<GradientPaint>,
    pub(super) fill_bitmap: Option<(String, [f64; 6], bool)>,
    pub(super) stroke_color: Color,
    pub(super) stroke_gradient: Option<GradientPaint>,
    pub(super) stroke_width: f64,
}

#[derive(Clone, Copy)]
pub(super) struct ShapeSeg {
    start: Point24_8,
    ctrl: Option<Point24_8>,
    end: Point24_8,
}

#[derive(Clone, Copy)]
pub(super) struct StyledSeg {
    seg: ShapeSeg,
    has_fill: bool,
    has_stroke: bool,
}

pub(super) fn render_dom_shapes(
    element: &Element,
    commands: &[PathCommand],
    fill_rule: FillRule,
    paint: ShapePaintSpec,
    location: &str,
) -> Result<Vec<String>, ImportError> {
    let valid_fill_grad = paint.fill_gradient.as_ref().and_then(sanitize_gradient);
    let valid_fill_bmp = paint
        .fill_bitmap
        .as_ref()
        .filter(|(_, m, _)| m.iter().all(|v| v.is_finite() && v.abs() <= 1.0e9));
    let has_fill_paint = valid_fill_bmp.is_some()
        || valid_fill_grad
            .as_ref()
            .is_some_and(|g| g.stops.iter().any(|s| s.color[3] > 0))
        || paint.fill_color[3] > 0;

    let valid_stroke_grad = paint.stroke_gradient.as_ref().and_then(sanitize_gradient);
    let has_stroke_paint = paint.stroke_width.is_finite()
        && paint.stroke_width > 0.0
        && (valid_stroke_grad
            .as_ref()
            .is_some_and(|g| g.stops.iter().any(|s| s.color[3] > 0))
            || paint.stroke_color[3] > 0);

    if !has_fill_paint && !has_stroke_paint {
        return Ok(Vec::new());
    }

    let contour_groups = build_styled_contour_groups(
        commands,
        fill_rule,
        has_fill_paint,
        has_stroke_paint,
        location,
    )?;
    if contour_groups.is_empty() {
        return Ok(Vec::new());
    }

    // Group contours (keeping outer-ring + hole components together) into `<DOMShape>` chunks.
    let mut shape_chunks: Vec<Vec<StyledSeg>> = Vec::new();
    let mut current_chunk: Vec<StyledSeg> = Vec::new();
    for (group_idx, group) in contour_groups.into_iter().enumerate() {
        if !current_chunk.is_empty() && current_chunk.len() + group.len() > MAX_SHAPE_SEGMENTS {
            shape_chunks.push(std::mem::take(&mut current_chunk));
        }
        if group.len() <= MAX_SHAPE_SEGMENTS {
            current_chunk.extend(group);
        } else if group.len() <= 16_384 {
            shape_chunks.push(group);
        } else if !has_fill_paint {
            // Very long stroke-only polyline can be sliced directly at MAX_SHAPE_SEGMENTS.
            for slice in group.chunks(MAX_SHAPE_SEGMENTS) {
                shape_chunks.push(slice.to_vec());
            }
        } else {
            return Err(ImportError::Blocked(format!(
                "{location}: filled contour group #{} requires {} XFL edges after adaptive curve coarsening, exceeding DOMShape's 16384-segment limit",
                group_idx + 1,
                group.len()
            )));
        }
    }
    if !current_chunk.is_empty() {
        shape_chunks.push(current_chunk);
    }

    let mut out = Vec::with_capacity(shape_chunks.len());
    for segs in shape_chunks {
        let used_fill = segs.iter().any(|s| s.has_fill);
        let used_stroke = segs.iter().any(|s| s.has_stroke);
        if !used_fill && !used_stroke {
            continue;
        }
        let mut xml = String::with_capacity(512);
        writeln!(
            xml,
            "<DOMShape name=\"{}\">",
            escape_xml_attr(&element.name)
        )
        .unwrap();
        append_matrix_and_pivot(&mut xml, element.transform);

        if used_fill {
            xml.push_str("  <fills>\n    <FillStyle index=\"1\">\n");
            render_paint_element(
                &mut xml,
                "      ",
                paint.fill_color,
                valid_fill_grad.as_ref(),
                valid_fill_bmp,
            );
            xml.push_str("    </FillStyle>\n  </fills>\n");
        }
        if used_stroke {
            let weight = paint.stroke_width.clamp(0.05, 100_000.0);
            xml.push_str("  <strokes>\n    <StrokeStyle index=\"1\">\n");
            writeln!(
                xml,
                "      <SolidStroke scaleMode=\"normal\" weight=\"{}\">",
                fmt_num(weight)
            )
            .unwrap();
            xml.push_str("        <fill>\n");
            render_paint_element(
                &mut xml,
                "          ",
                paint.stroke_color,
                valid_stroke_grad.as_ref(),
                None,
            );
            xml.push_str(
                "        </fill>\n      </SolidStroke>\n    </StrokeStyle>\n  </strokes>\n",
            );
        }

        xml.push_str("  <edges>\n");
        render_edge_elements(&mut xml, &segs);
        xml.push_str("  </edges>\n</DOMShape>");
        out.push(xml);
    }
    Ok(out)
}

pub(super) fn sanitize_gradient(grad: &GradientPaint) -> Option<GradientPaint> {
    if grad.stops.is_empty() {
        return None;
    }
    let mut stops = grad.stops.clone();
    stops.sort_by_key(|s| s.ratio);
    if stops.len() > 15 {
        let total = stops.len();
        let mut sampled = Vec::with_capacity(15);
        for i in 0..15 {
            let idx = (i * (total - 1)) / 14;
            sampled.push(stops[idx].clone());
        }
        stops = sampled;
    }
    let focal = if grad.focal_point_ratio.is_finite() {
        grad.focal_point_ratio.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let candidate = GradientPaint {
        kind: grad.kind,
        matrix: grad.matrix,
        stops,
        focal_point_ratio: focal,
        spread: grad.spread,
        linear_rgb: grad.linear_rgb,
    };
    candidate.validate().is_ok().then_some(candidate)
}

pub(super) fn render_paint_element(
    xml: &mut String,
    indent: &str,
    fallback_color: Color,
    gradient: Option<&GradientPaint>,
    bitmap: Option<&(String, [f64; 6], bool)>,
) {
    if let Some((bmp_path, m, clipped)) = bitmap {
        write!(
            xml,
            "{indent}<BitmapFill bitmapPath=\"{}\"",
            escape_xml_attr(bmp_path)
        )
        .unwrap();
        if *clipped {
            xml.push_str(" bitmapIsClipped=\"true\"");
        }
        xml.push_str(">\n");
        append_raw_matrix(
            xml,
            &format!("{indent}  "),
            [
                m[0] * 20.0,
                m[1] * 20.0,
                m[2] * 20.0,
                m[3] * 20.0,
                m[4],
                m[5],
            ],
            true,
        );
        writeln!(xml, "{indent}</BitmapFill>").unwrap();
    } else if let Some(grad) = gradient {
        let tag = match grad.kind {
            GradientKind::Linear => "LinearGradient",
            GradientKind::Radial => "RadialGradient",
        };
        write!(xml, "{indent}<{tag}").unwrap();
        match grad.spread {
            neoflash_core::GradientSpread::Extend => {}
            neoflash_core::GradientSpread::Reflect => xml.push_str(" spreadMethod=\"reflect\""),
            neoflash_core::GradientSpread::Repeat => xml.push_str(" spreadMethod=\"repeat\""),
        }
        if grad.linear_rgb {
            xml.push_str(" interpolationMethod=\"linearRGB\"");
        }
        if grad.kind == GradientKind::Radial && grad.focal_point_ratio.abs() > 1e-6 {
            write!(
                xml,
                " focalPointRatio=\"{}\"",
                fmt_num(grad.focal_point_ratio)
            )
            .unwrap();
        }
        xml.push_str(">\n");
        append_raw_matrix(xml, &format!("{indent}  "), grad.matrix, true);
        for stop in &grad.stops {
            let (hex, alpha_opt) = fmt_color_alpha(stop.color);
            let ratio = f64::from(stop.ratio) / 255.0;
            write!(
                xml,
                "{indent}  <GradientEntry color=\"{hex}\" ratio=\"{}\"",
                fmt_num(ratio)
            )
            .unwrap();
            if let Some(a) = alpha_opt {
                write!(xml, " alpha=\"{a}\"").unwrap();
            }
            xml.push_str("/>\n");
        }
        writeln!(xml, "{indent}</{tag}>").unwrap();
    } else {
        let (hex, alpha_opt) = fmt_color_alpha(fallback_color);
        write!(xml, "{indent}<SolidColor color=\"{hex}\"").unwrap();
        if let Some(a) = alpha_opt {
            write!(xml, " alpha=\"{a}\"").unwrap();
        }
        xml.push_str("/>\n");
    }
}

fn split_raw_command_subpaths(commands: &[PathCommand]) -> Vec<&[PathCommand]> {
    let mut subpaths = Vec::new();
    let mut sub_start: Option<usize> = None;
    for (idx, cmd) in commands.iter().enumerate() {
        match cmd {
            PathCommand::MoveTo { .. } => {
                if let Some(s) = sub_start.replace(idx)
                    && idx > s
                {
                    subpaths.push(&commands[s..idx]);
                }
            }
            PathCommand::Close => {
                if let Some(s) = sub_start.take() {
                    subpaths.push(&commands[s..=idx]);
                }
            }
            _ => {}
        }
    }
    if let Some(s) = sub_start
        && commands.len() > s
    {
        subpaths.push(&commands[s..]);
    }
    subpaths
}

fn build_styled_contours_with_params(
    commands: &[PathCommand],
    has_fill: bool,
    has_stroke: bool,
    max_depth: u8,
    tol_px: f64,
) -> Vec<Vec<StyledSeg>> {
    let mut contours: Vec<Vec<StyledSeg>> = Vec::new();
    let mut start_px: Option<[f64; 2]> = None;
    let mut start_pt: Option<Point24_8> = None;
    let mut cur_px: Option<[f64; 2]> = None;
    let mut cur_pt: Option<Point24_8> = None;
    let mut explicit_close = false;
    let mut raw_segs: Vec<ShapeSeg> = Vec::new();

    let flush_contour = |raw_segs: &mut Vec<ShapeSeg>,
                         start_pt: Option<Point24_8>,
                         cur_pt: Option<Point24_8>,
                         explicit_close: bool,
                         contours: &mut Vec<Vec<StyledSeg>>| {
        let (Some(s_pt), Some(mut end_pt)) = (start_pt, cur_pt) else {
            raw_segs.clear();
            return;
        };
        if explicit_close && end_pt != s_pt {
            push_quantized_segment(raw_segs, end_pt, None, s_pt);
            end_pt = s_pt;
        }
        if raw_segs.is_empty() {
            return;
        }
        let is_closed = explicit_close || end_pt == s_pt;
        let mut styled: Vec<StyledSeg> = raw_segs
            .drain(..)
            .map(|seg| StyledSeg {
                seg,
                has_fill,
                has_stroke,
            })
            .collect();
        if has_fill && !is_closed {
            // Implicitly close the fill boundary without adding a closing stroke edge.
            styled.push(StyledSeg {
                seg: ShapeSeg {
                    start: end_pt,
                    ctrl: None,
                    end: s_pt,
                },
                has_fill: true,
                has_stroke: false,
            });
        }
        contours.push(styled);
    };

    for &cmd in commands {
        match cmd {
            PathCommand::MoveTo { x, y } => {
                flush_contour(
                    &mut raw_segs,
                    start_pt,
                    cur_pt,
                    explicit_close,
                    &mut contours,
                );
                let q = point_px_to_24_8(x, y);
                start_px = Some([x, y]);
                start_pt = Some(q);
                cur_px = Some([x, y]);
                cur_pt = Some(q);
                explicit_close = false;
            }
            PathCommand::LineTo { x, y } => {
                if let Some(c_pt) = cur_pt {
                    let next_pt = point_px_to_24_8(x, y);
                    push_quantized_segment(&mut raw_segs, c_pt, None, next_pt);
                    cur_px = Some([x, y]);
                    cur_pt = Some(next_pt);
                }
            }
            PathCommand::QuadraticTo { cx, cy, x, y } => {
                if let Some(c_pt) = cur_pt {
                    let ctrl_pt = point_px_to_24_8(cx, cy);
                    let next_pt = point_px_to_24_8(x, y);
                    push_quantized_segment(&mut raw_segs, c_pt, Some(ctrl_pt), next_pt);
                    cur_px = Some([x, y]);
                    cur_pt = Some(next_pt);
                }
            }
            PathCommand::CubicTo {
                cx1,
                cy1,
                cx2,
                cy2,
                x,
                y,
            } => {
                if let (Some(c_px), Some(mut c_pt)) = (cur_px, cur_pt) {
                    let mut quads = Vec::with_capacity(4);
                    cubic_to_quadratics_with_params(
                        c_px,
                        [cx1, cy1],
                        [cx2, cy2],
                        [x, y],
                        0,
                        max_depth,
                        tol_px,
                        &mut quads,
                    );
                    let total_q = quads.len();
                    let final_pt = point_px_to_24_8(x, y);
                    for (qi, (ctrl_px, end_px)) in quads.into_iter().enumerate() {
                        let q_ctrl = point_px_to_24_8(ctrl_px[0], ctrl_px[1]);
                        let q_end = if qi + 1 == total_q {
                            final_pt
                        } else {
                            point_px_to_24_8(end_px[0], end_px[1])
                        };
                        push_quantized_segment(&mut raw_segs, c_pt, Some(q_ctrl), q_end);
                        c_pt = q_end;
                    }
                    cur_px = Some([x, y]);
                    cur_pt = Some(final_pt);
                }
            }
            PathCommand::Close => {
                if start_px.is_some() {
                    explicit_close = true;
                    flush_contour(
                        &mut raw_segs,
                        start_pt,
                        cur_pt,
                        explicit_close,
                        &mut contours,
                    );
                    start_px = None;
                    start_pt = None;
                    cur_px = None;
                    cur_pt = None;
                    explicit_close = false;
                }
            }
        }
    }
    flush_contour(
        &mut raw_segs,
        start_pt,
        cur_pt,
        explicit_close,
        &mut contours,
    );
    contours
}

fn build_styled_contour_groups(
    commands: &[PathCommand],
    fill_rule: FillRule,
    has_fill: bool,
    has_stroke: bool,
    location: &str,
) -> Result<Vec<Vec<StyledSeg>>, ImportError> {
    const COARSEN_TIERS: [(u8, f64); 4] = [
        (CUBIC_SUBDIV_MAX_DEPTH, CUBIC_SUBDIV_TOL_PX),
        (2, 0.125),
        (1, 0.5),
        (0, f64::INFINITY),
    ];

    let subpaths = split_raw_command_subpaths(commands);
    let mut contours: Vec<Vec<StyledSeg>> = Vec::with_capacity(subpaths.len());
    for (sub_idx, sub_cmds) in subpaths.into_iter().enumerate() {
        let mut chosen: Option<Vec<Vec<StyledSeg>>> = None;
        let mut smallest_len = usize::MAX;
        for (max_depth, tol_px) in COARSEN_TIERS {
            let built = build_styled_contours_with_params(
                sub_cmds, has_fill, has_stroke, max_depth, tol_px,
            );
            let max_c_len = built.iter().map(Vec::len).max().unwrap_or(0);
            smallest_len = smallest_len.min(max_c_len);
            if !has_fill || max_c_len <= 16_384 {
                chosen = Some(built);
                break;
            }
        }
        let Some(built) = chosen else {
            return Err(ImportError::Blocked(format!(
                "{location}: filled contour #{} requires {smallest_len} XFL edges after adaptive curve coarsening, exceeding DOMShape's 16384-segment limit",
                sub_idx + 1
            )));
        };
        contours.extend(built);
    }

    if contours.is_empty() {
        return Ok(Vec::new());
    }
    if has_fill && fill_rule == FillRule::EvenOdd {
        normalize_and_group_even_odd_contours(contours, location)
    } else if has_fill && contours.len() > 1 {
        Ok(group_nested_fill_contours(contours, None))
    } else {
        Ok(contours)
    }
}

fn sample_contour_polygon(contour: &[StyledSeg]) -> (Vec<[f64; 2]>, [f64; 4], f64) {
    let mut pts = Vec::with_capacity(contour.len() * 2);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut record_pt = |p: [f64; 2], out: &mut Vec<[f64; 2]>| {
        min_x = min_x.min(p[0]);
        min_y = min_y.min(p[1]);
        max_x = max_x.max(p[0]);
        max_y = max_y.max(p[1]);
        if out.last().is_none_or(|last| *last != p) {
            out.push(p);
        }
    };
    for s in contour {
        let a = [s.seg.start[0] as f64, s.seg.start[1] as f64];
        let b = [s.seg.end[0] as f64, s.seg.end[1] as f64];
        record_pt(a, &mut pts);
        if let Some(ctrl) = s.seg.ctrl {
            let c = [ctrl[0] as f64, ctrl[1] as f64];
            for step in 1..4 {
                let t = f64::from(step) * 0.25;
                let mt = 1.0 - t;
                let q = [
                    mt * mt * a[0] + 2.0 * mt * t * c[0] + t * t * b[0],
                    mt * mt * a[1] + 2.0 * mt * t * c[1] + t * t * b[1],
                ];
                record_pt(q, &mut pts);
            }
        }
    }
    if pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    let mut area2 = 0.0_f64;
    for i in 0..pts.len() {
        let p0 = pts[i];
        let p1 = pts[(i + 1) % pts.len()];
        area2 += p0[0] * p1[1] - p1[0] * p0[1];
    }
    (pts, [min_x, min_y, max_x, max_y], area2)
}

fn proper_segment_crossing(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
) -> Option<[f64; 2]> {
    let a_min_x = a0[0].min(a1[0]);
    let a_max_x = a0[0].max(a1[0]);
    let a_min_y = a0[1].min(a1[1]);
    let a_max_y = a0[1].max(a1[1]);
    let b_min_x = b0[0].min(b1[0]);
    let b_max_x = b0[0].max(b1[0]);
    let b_min_y = b0[1].min(b1[1]);
    let b_max_y = b0[1].max(b1[1]);
    if a_max_x <= b_min_x || b_max_x <= a_min_x || a_max_y <= b_min_y || b_max_y <= a_min_y {
        return None;
    }
    let cross = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| -> f64 {
        (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0])
    };
    let eps = 1.0;
    let d1 = cross(a0, a1, b0);
    let d2 = cross(a0, a1, b1);
    let d3 = cross(b0, b1, a0);
    let d4 = cross(b0, b1, a1);
    if ((d1 > eps && d2 < -eps) || (d1 < -eps && d2 > eps))
        && ((d3 > eps && d4 < -eps) || (d3 < -eps && d4 > eps))
    {
        let denom = d1 - d2;
        if denom.abs() > 1e-9 {
            let t = (d1 / denom).clamp(0.0, 1.0);
            return Some([b0[0] + (b1[0] - b0[0]) * t, b0[1] + (b1[1] - b0[1]) * t]);
        }
    }
    None
}

fn polygon_winding_number(pt: [f64; 2], poly: &[[f64; 2]]) -> Option<i32> {
    let mut winding = 0i32;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let dx = b[0] - a[0];
        let dy = b[1] - a[1];
        let len_sq = dx * dx + dy * dy;
        if len_sq > 1e-9 {
            let t = (((pt[0] - a[0]) * dx + (pt[1] - a[1]) * dy) / len_sq).clamp(0.0, 1.0);
            let proj = [a[0] + t * dx, a[1] + t * dy];
            let dist_sq = (pt[0] - proj[0]).powi(2) + (pt[1] - proj[1]).powi(2);
            if dist_sq < 4.0 {
                return None; // On boundary
            }
        }
        let cross = (b[0] - a[0]) * (pt[1] - a[1]) - (pt[0] - a[0]) * (b[1] - a[1]);
        if a[1] <= pt[1] {
            if b[1] > pt[1] && cross > 0.0 {
                winding += 1;
            }
        } else if b[1] <= pt[1] && cross < 0.0 {
            winding -= 1;
        }
    }
    Some(winding)
}

fn point_strictly_inside_even_odd(pt: [f64; 2], poly: &[[f64; 2]], bbox: [f64; 4]) -> Option<bool> {
    if pt[0] <= bbox[0] || pt[0] >= bbox[2] || pt[1] <= bbox[1] || pt[1] >= bbox[3] {
        return Some(false);
    }
    polygon_winding_number(pt, poly).map(|w| w.rem_euclid(2) != 0)
}

fn reverse_styled_contour(contour: &mut [StyledSeg]) {
    contour.reverse();
    for s in contour.iter_mut() {
        std::mem::swap(&mut s.seg.start, &mut s.seg.end);
    }
}

type SampledContourRing = (Vec<[f64; 2]>, [f64; 4], f64);

fn group_nested_fill_contours(
    contours: Vec<Vec<StyledSeg>>,
    precomputed: Option<&[SampledContourRing]>,
) -> Vec<Vec<StyledSeg>> {
    let owned_samples;
    let samples = if let Some(s) = precomputed {
        s
    } else {
        owned_samples = contours
            .iter()
            .map(|c| sample_contour_polygon(c))
            .collect::<Vec<_>>();
        &owned_samples
    };
    let n = contours.len();
    let mut root_owner: Vec<usize> = (0..n).collect();
    for i in 0..n {
        let (ref poly_i, _, area_i) = samples[i];
        if poly_i.len() < 3 || area_i.abs() < 1.0 {
            continue;
        }
        let probe = poly_i[0];
        let mut largest_encloser: Option<(usize, f64)> = None;
        for (j, (_, bbox_j, area_j)) in samples.iter().enumerate() {
            if i == j || samples[j].0.len() < 3 || area_j.abs() <= area_i.abs() {
                continue;
            }
            if point_strictly_inside_even_odd(probe, &samples[j].0, *bbox_j) == Some(true)
                && largest_encloser.is_none_or(|(_, best_a)| area_j.abs() > best_a)
            {
                largest_encloser = Some((j, area_j.abs()));
            }
        }
        if let Some((outer_idx, _)) = largest_encloser {
            root_owner[i] = outer_idx;
        }
    }
    let mut groups: BTreeMap<usize, Vec<StyledSeg>> = BTreeMap::new();
    for (idx, contour) in contours.into_iter().enumerate() {
        groups.entry(root_owner[idx]).or_default().extend(contour);
    }
    groups.into_values().collect()
}

fn normalize_and_group_even_odd_contours(
    mut contours: Vec<Vec<StyledSeg>>,
    location: &str,
) -> Result<Vec<Vec<StyledSeg>>, ImportError> {
    let samples: Vec<(Vec<[f64; 2]>, [f64; 4], f64)> =
        contours.iter().map(|c| sample_contour_polygon(c)).collect();
    let n = contours.len();

    // 1. Check single-contour self-intersections with |winding| >= 2 (e.g. pentagram star)
    for (idx, (poly, _, area2)) in samples.iter().enumerate() {
        if poly.len() < 4 || area2.abs() < 1.0 || poly.len() > 2048 {
            continue;
        }
        let m = poly.len();
        for a in 0..m {
            let a0 = poly[a];
            let a1 = poly[(a + 1) % m];
            let b_end = if a == 0 { m - 1 } else { m };
            for b in (a + 2)..b_end {
                let b0 = poly[b];
                let b1 = poly[(b + 1) % m];
                if let Some(hit) = proper_segment_crossing(a0, a1, b0, b1) {
                    let la = (a1[0] - a0[0]).hypot(a1[1] - a0[1]).max(1e-6);
                    let lb = (b1[0] - b0[0]).hypot(b1[1] - b0[1]).max(1e-6);
                    let ua = [(a1[0] - a0[0]) / la, (a1[1] - a0[1]) / la];
                    let ub = [(b1[0] - b0[0]) / lb, (b1[1] - b0[1]) / lb];
                    let bis1 = [ua[0] + ub[0], ua[1] + ub[1]];
                    let bis2 = [ua[0] - ub[0], ua[1] - ub[1]];
                    let n1 = bis1[0].hypot(bis1[1]).max(1e-6);
                    let n2 = bis2[0].hypot(bis2[1]).max(1e-6);
                    let step = 128.0; // ~0.025 px in 24.8 sub-twip units
                    for dir in [
                        [bis1[0] / n1, bis1[1] / n1],
                        [-bis1[0] / n1, -bis1[1] / n1],
                        [bis2[0] / n2, bis2[1] / n2],
                        [-bis2[0] / n2, -bis2[1] / n2],
                    ] {
                        let probe = [hit[0] + dir[0] * step, hit[1] + dir[1] * step];
                        if let Some(w) = polygon_winding_number(probe, poly)
                            && (w != 0) != (w.rem_euclid(2) != 0)
                        {
                            return Err(ImportError::Blocked(format!(
                                "{location}: self-overlapping EvenOdd contour #{} has interior winding {w} and cannot be represented losslessly as NonZero XFL edges",
                                idx + 1
                            )));
                        }
                    }
                }
            }
        }
    }

    if n <= 1 {
        return Ok(contours);
    }

    // 2. Check contour-contour partial overlap crossings
    for i in 0..n {
        let (ref pi, bi, ai) = samples[i];
        if pi.len() < 3 || ai.abs() < 1.0 {
            continue;
        }
        for (j, (pj, bj, aj)) in samples.iter().enumerate().skip(i + 1) {
            if pj.len() < 3
                || aj.abs() < 1.0
                || bi[2] <= bj[0]
                || bj[2] <= bi[0]
                || bi[3] <= bj[1]
                || bj[3] <= bi[1]
            {
                continue;
            }
            if pi.len().saturating_mul(pj.len()) <= 4_000_000 {
                for a in 0..pi.len() {
                    let a0 = pi[a];
                    let a1 = pi[(a + 1) % pi.len()];
                    for b in 0..pj.len() {
                        let b0 = pj[b];
                        let b1 = pj[(b + 1) % pj.len()];
                        if proper_segment_crossing(a0, a1, b0, b1).is_some() {
                            return Err(ImportError::Blocked(format!(
                                "{location}: overlapping EvenOdd contours #{} and #{} cross each other and cannot be represented losslessly as NonZero XFL edges",
                                i + 1,
                                j + 1
                            )));
                        }
                    }
                }
            }
        }
    }

    // 3. Compute EvenOdd nesting depth for each ring and normalize orientation (+ outer, - hole)
    for i in 0..n {
        let (ref pi, _, ai) = samples[i];
        if pi.len() < 3 || ai.abs() < 1.0 {
            continue;
        }
        let mut depth = 0usize;
        for (j, (pj, bj, aj)) in samples.iter().enumerate() {
            if i == j || pj.len() < 3 || aj.abs() < 1.0 {
                continue;
            }
            let larger_or_prior =
                aj.abs() > ai.abs() + 1.0 || ((aj.abs() - ai.abs()).abs() <= 1.0 && j < i);
            if !larger_or_prior {
                continue;
            }
            let mut inside = false;
            for k in 0..pi.len() {
                let mid = [
                    0.5 * (pi[k][0] + pi[(k + 1) % pi.len()][0]),
                    0.5 * (pi[k][1] + pi[(k + 1) % pi.len()][1]),
                ];
                if let Some(res) = point_strictly_inside_even_odd(mid, pj, *bj) {
                    inside = res;
                    break;
                }
            }
            if inside {
                depth += 1;
            }
        }
        let want_positive = depth.is_multiple_of(2);
        let is_positive = ai > 0.0;
        if is_positive != want_positive {
            reverse_styled_contour(&mut contours[i]);
        }
    }

    Ok(group_nested_fill_contours(contours, Some(&samples)))
}

pub(super) fn push_quantized_segment(
    out: &mut Vec<ShapeSeg>,
    start: Point24_8,
    ctrl: Option<Point24_8>,
    end: Point24_8,
) {
    let simplified_ctrl = ctrl.filter(|&c| c != start && c != end);
    match simplified_ctrl {
        None => {
            if start != end {
                out.push(ShapeSeg {
                    start,
                    ctrl: None,
                    end,
                });
            }
        }
        Some(c) => {
            if start != end {
                out.push(ShapeSeg {
                    start,
                    ctrl: Some(c),
                    end,
                });
            } else {
                // Split degenerate self-loop quadratic (`start == end`, `c != start`) at t = 0.5
                // into two non-self-loop segments so `order_stroke_chain` never sees `a == b`.
                let mid = [(start[0] + c[0]) / 2, (start[1] + c[1]) / 2];
                if mid != start {
                    out.push(ShapeSeg {
                        start,
                        ctrl: None,
                        end: mid,
                    });
                    out.push(ShapeSeg {
                        start: mid,
                        ctrl: None,
                        end: start,
                    });
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn cubic_to_quadratics_with_params(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    depth: u8,
    max_depth: u8,
    tol_px: f64,
    out: &mut Vec<([f64; 2], [f64; 2])>,
) {
    // Degree-reduction error bound between cubic (p0, p1, p2, p3) and midpoint-matched
    // quadratic with control c = (3*(p1 + p2) - (p0 + p3)) / 4 is (sqrt(3)/36) * |p3 - 3*p2 + 3*p1 - p0|.
    let dx = p3[0] - 3.0 * p2[0] + 3.0 * p1[0] - p0[0];
    let dy = p3[1] - 3.0 * p2[1] + 3.0 * p1[1] - p0[1];
    let err = dx.hypot(dy) * 0.048_112_522_432_468_81;

    if depth >= max_depth || !err.is_finite() || err <= tol_px {
        let ctrl = [
            0.75 * (p1[0] + p2[0]) - 0.25 * (p0[0] + p3[0]),
            0.75 * (p1[1] + p2[1]) - 0.25 * (p0[1] + p3[1]),
        ];
        out.push((ctrl, p3));
        return;
    }

    let p01 = midpoint(p0, p1);
    let p12 = midpoint(p1, p2);
    let p23 = midpoint(p2, p3);
    let p012 = midpoint(p01, p12);
    let p123 = midpoint(p12, p23);
    let mid = midpoint(p012, p123);

    cubic_to_quadratics_with_params(p0, p01, p012, mid, depth + 1, max_depth, tol_px, out);
    cubic_to_quadratics_with_params(mid, p123, p23, p3, depth + 1, max_depth, tol_px, out);
}

#[cfg(test)]
#[allow(dead_code)]
pub(super) fn cubic_to_quadratics(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    p3: [f64; 2],
    depth: u8,
    out: &mut Vec<([f64; 2], [f64; 2])>,
) {
    cubic_to_quadratics_with_params(
        p0,
        p1,
        p2,
        p3,
        depth,
        CUBIC_SUBDIV_MAX_DEPTH,
        CUBIC_SUBDIV_TOL_PX,
        out,
    );
}

pub(super) fn midpoint(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]
}

pub(super) fn render_edge_elements(xml: &mut String, segs: &[StyledSeg]) {
    let mut idx = 0usize;
    while idx < segs.len() {
        let fill_flag = segs[idx].has_fill;
        let stroke_flag = segs[idx].has_stroke;
        let mut edge_str = String::new();
        let mut cursor: Option<Point24_8> = None;

        while idx < segs.len()
            && segs[idx].has_fill == fill_flag
            && segs[idx].has_stroke == stroke_flag
        {
            let s = segs[idx].seg;
            let mut token = String::with_capacity(48);
            if cursor != Some(s.start) {
                if !edge_str.is_empty() {
                    token.push(' ');
                }
                write!(token, "!{} {}", fmt_24_8(s.start[0]), fmt_24_8(s.start[1])).unwrap();
            }
            match s.ctrl {
                None => {
                    write!(token, "|{} {}", fmt_24_8(s.end[0]), fmt_24_8(s.end[1])).unwrap();
                }
                Some(c) => {
                    write!(
                        token,
                        "[{} {} {} {}",
                        fmt_24_8(c[0]),
                        fmt_24_8(c[1]),
                        fmt_24_8(s.end[0]),
                        fmt_24_8(s.end[1])
                    )
                    .unwrap();
                }
            }
            if !edge_str.is_empty() && edge_str.len() + token.len() > MAX_EDGE_ATTR_BYTES {
                break;
            }
            edge_str.push_str(&token);
            cursor = Some(s.end);
            idx += 1;
        }

        if !edge_str.is_empty() {
            xml.push_str("    <Edge");
            if fill_flag {
                xml.push_str(" fillStyle1=\"1\"");
            }
            if stroke_flag {
                xml.push_str(" strokeStyle=\"1\"");
            }
            writeln!(xml, " edges=\"{edge_str}\"/>").unwrap();
        }
    }
}

pub(super) fn px_to_24_8(px: f64) -> i64 {
    if !px.is_finite() {
        return 0;
    }
    // 1 pixel = 20 twips; 24.8 fixed-point twips = 20 * 256 = 5120 units per pixel.
    (px * 5120.0)
        .round()
        .clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i64
}

pub(super) fn point_px_to_24_8(x: f64, y: f64) -> Point24_8 {
    [px_to_24_8(x), px_to_24_8(y)]
}

/// Formats a signed 24.8 fixed-point twip value (`val_24_8` within `i32::MIN..=i32::MAX`).
/// Exact integer twips emit decimal integers so `xfl/shape.rs::solid_polygon` fast-path
/// applies; fractional sub-twips emit canonical XFL `#HHHHHH.HH` 24.8 two's-complement hex.
pub(super) fn fmt_24_8(val_24_8: i64) -> String {
    let clamped = val_24_8.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    if (clamped & 0xff) == 0 {
        return (clamped >> 8).to_string();
    }
    let bits = clamped as u32;
    let raw_whole = (bits >> 8) & 0xff_ffff;
    let frac = (bits & 0xff) as u8;
    if clamped < 0 {
        format!("#{raw_whole:06X}.{frac:02X}")
    } else {
        format!("#{raw_whole:X}.{frac:02X}")
    }
}

pub(super) fn safe_placement_matrix(mut t: Transform) -> [f64; 6] {
    if !t.x.is_finite() {
        t.x = 0.0;
    }
    if !t.y.is_finite() {
        t.y = 0.0;
    }
    if !t.rotation.is_finite() {
        t.rotation = 0.0;
    }
    if !t.skew.is_finite() {
        t.skew = 0.0;
    }
    if !t.scale_x.is_finite() {
        t.scale_x = 1.0;
    }
    if !t.scale_y.is_finite() {
        t.scale_y = 1.0;
    }
    t.x = t.x.clamp(-1.0e9, 1.0e9);
    t.y = t.y.clamp(-1.0e9, 1.0e9);

    let clamp_scale = |s: f64| -> f64 {
        if s.abs() < 1.0e-4 {
            if s.is_sign_negative() && s != 0.0 {
                -1.0e-4
            } else {
                1.0e-4
            }
        } else {
            s.clamp(-1.0e4, 1.0e4)
        }
    };
    t.scale_x = clamp_scale(t.scale_x);
    t.scale_y = clamp_scale(t.scale_y);

    // Keep X and Y basis vectors non-collinear (`skew` away from ±90° mod 180°).
    let skew_mod = t.skew.rem_euclid(180.0);
    if (skew_mod - 90.0).abs() < 0.05 {
        t.skew += if skew_mod >= 90.0 { 0.05 } else { -0.05 };
    }

    transform_matrix(t)
}

pub(super) fn append_matrix_and_pivot(out: &mut String, transform: Transform) {
    let m = safe_placement_matrix(transform);
    append_raw_matrix(out, "  ", m, false);
    if let Some([px, py]) = transform.pivot
        && px.is_finite()
        && py.is_finite()
        && (px.abs() > 1.0e-9 || py.abs() > 1.0e-9)
    {
        writeln!(
            out,
            "  <transformationPoint>\n    <Point x=\"{}\" y=\"{}\"/>\n  </transformationPoint>",
            fmt_num(px),
            fmt_num(py),
        )
        .unwrap();
    }
}

pub(super) fn append_raw_matrix(out: &mut String, indent: &str, m: [f64; 6], always_emit: bool) {
    let [a, b, c, d, tx, ty] = m;
    let is_identity = (a - 1.0).abs() <= 1.0e-9
        && b.abs() <= 1.0e-9
        && c.abs() <= 1.0e-9
        && (d - 1.0).abs() <= 1.0e-9
        && tx.abs() <= 1.0e-9
        && ty.abs() <= 1.0e-9;
    if is_identity && !always_emit {
        return;
    }
    writeln!(out, "{indent}<matrix>").unwrap();
    write!(out, "{indent}  <Matrix").unwrap();
    if (a - 1.0).abs() > 1.0e-9 {
        write!(out, " a=\"{}\"", fmt_num(a)).unwrap();
    }
    if b.abs() > 1.0e-9 {
        write!(out, " b=\"{}\"", fmt_num(b)).unwrap();
    }
    if c.abs() > 1.0e-9 {
        write!(out, " c=\"{}\"", fmt_num(c)).unwrap();
    }
    if (d - 1.0).abs() > 1.0e-9 {
        write!(out, " d=\"{}\"", fmt_num(d)).unwrap();
    }
    if tx.abs() > 1.0e-9 {
        write!(out, " tx=\"{}\"", fmt_num(tx)).unwrap();
    }
    if ty.abs() > 1.0e-9 {
        write!(out, " ty=\"{}\"", fmt_num(ty)).unwrap();
    }
    out.push_str("/>\n");
    writeln!(out, "{indent}</matrix>").unwrap();
}

pub(super) fn is_valid_xml_char(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
    )
}

pub(super) fn escape_xml_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if !is_valid_xml_char(ch) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' => out.push_str("&#x9;"),
            '\n' => out.push_str("&#xA;"),
            '\r' => out.push_str("&#xD;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn escape_xml_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if !is_valid_xml_char(ch) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn escape_xfl_characters(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push_str("&#xD;");
            continue;
        }
        if ch == '\n' {
            out.push_str("&#xD;");
            continue;
        }
        if !is_valid_xml_char(ch) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn cdata_wrap(s: &str) -> String {
    let filtered: String = s.chars().filter(|&c| is_valid_xml_char(c)).collect();
    let escaped = filtered.replace("]]>", "]]]]><![CDATA[>");
    format!("<![CDATA[{escaped}]]>")
}

pub(super) fn fmt_num(v: f64) -> String {
    if !v.is_finite() || v.abs() < 1.0e-10 {
        return "0".to_owned();
    }
    let rounded = v.round();
    if v.abs() < 1.0e15 && (v - rounded).abs() < 1.0e-10 {
        let int_val = rounded as i64;
        return if int_val == 0 {
            "0".to_owned()
        } else {
            int_val.to_string()
        };
    }
    let formatted = format!("{v:.9}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn fmt_hex_rgb(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub(super) fn fmt_color_alpha(c: Color) -> (String, Option<String>) {
    let hex = fmt_hex_rgb([c[0], c[1], c[2]]);
    let alpha = (c[3] != 255).then(|| fmt_num(f64::from(c[3]) / 255.0));
    (hex, alpha)
}

#[cfg(test)]
pub(super) fn test_subpath_signed_areas(commands: &[PathCommand]) -> Vec<f64> {
    let mut areas = Vec::new();
    for sub in split_raw_command_subpaths(commands) {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for cmd in sub {
            match *cmd {
                PathCommand::MoveTo { x, y }
                | PathCommand::LineTo { x, y }
                | PathCommand::QuadraticTo { x, y, .. }
                | PathCommand::CubicTo { x, y, .. } => {
                    if pts
                        .last()
                        .is_none_or(|p| (p[0] - x).abs() > 1e-6 || (p[1] - y).abs() > 1e-6)
                    {
                        pts.push([x, y]);
                    }
                }
                PathCommand::Close => {}
            }
        }
        if pts.len() >= 2
            && let (Some(f), Some(l)) = (pts.first().copied(), pts.last().copied())
            && (f[0] - l[0]).abs() <= 1e-6
            && (f[1] - l[1]).abs() <= 1e-6
        {
            pts.pop();
        }
        if pts.len() >= 3 {
            let mut sum = 0.0;
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                sum += a[0] * b[1] - b[0] * a[1];
            }
            let area = 0.5 * sum;
            if area.abs() > 1e-4 {
                areas.push(area);
            }
        }
    }
    areas
}
