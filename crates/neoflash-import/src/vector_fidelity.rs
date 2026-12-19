//! High-fidelity SVG, PDF, and Adobe Illustrator (`.ai`) vector import workflows (`T-115`).
//!
//! Provides explicit choices for:
//! - Layer / group mapping (`PreserveGroupsAsLayers`, `ConvertGroupsToSymbols`, `KeyframesPerTopGroup`, `FlattenToSingleLayer`)
//! - Text handling (`EditableText` vs `ConvertToPaths`)
//! - Clipping path / mask handling (`MaskLayers` vs `FlattenClip`)
//! - Transform handling (`BakeTransformsIntoPaths` vs `KeepElementTransforms`)
//!
//! Produces a location-aware [`crate::ImportReport`] and never silently drops unsupported content.

mod eps;
mod pdf;
mod pdf_color_fn;
mod pdf_interp;
mod pdf_text_font;
mod pdf_xref;
mod stylesheet;
pub(crate) mod svg_support;
use pdf_interp::{ctm_stroke_scale, dash_subdivide_path, invert_affine_2x2_with_origin};
pub use pdf_interp::{import_eps_clipboard, import_pdf_clipboard};
use stylesheet::SvgStyles;

use crate::{Diagnostic, ImportError, ImportFormat, ImportReport, Severity, Statistics};
use neoflash_core::{
    BlendMode, Color, Element, ElementKind, FillRule, FilterSpec, GradientKind, GradientPaint,
    GradientStop, InstancePlayback, Keyframe, Layer, LayerProperties, LayerRole, MaskMode,
    PathCommand, Project, ResourceUnit, Symbol, SymbolKind, Timeline, Transform, affine_multiply,
    new_id, validate_path_commands,
};
use roxmltree::{Document, Node};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Maximum byte size accepted on the native Stage vector clipboard (`64 MiB`).
pub const MAX_STAGE_VECTOR_CLIPBOARD_BYTES: usize = 64 * 1024 * 1024;

/// Output of importing a PDF or EPS/AICB Stage clipboard payload.
#[derive(Clone, Debug)]
pub struct VectorClipboardImport {
    pub project: Project,
    pub report: ImportReport,
    /// Stage-space `[min_x, min_y, max_x, max_y]` bounds (for `Paste in Place` `⌘⇧V`).
    pub stage_bounds: [f64; 4],
}

/// How top-level SVG `<g>` groups or PDF/AI layer groups map into NeoFlash structures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorLayerMapping {
    /// Each top-level group becomes its own NeoFlash `Layer`.
    #[default]
    PreserveGroupsAsLayers,
    /// Each top-level group is converted into a `SymbolKind::MovieClip` symbol and instantiated on its layer.
    ConvertGroupsToSymbols,
    /// Each top-level group becomes a sequential `Keyframe` on a single layer.
    KeyframesPerTopGroup,
    /// Flatten all groups and shapes onto a single timeline `Layer`.
    FlattenToSingleLayer,
}

/// How SVG `<text>` and PDF `BT...ET` text objects are imported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorTextHandling {
    /// Import as editable `ElementKind::Text` elements.
    #[default]
    EditableText,
    /// Convert text strings into editable vector `ElementKind::Path` glyph contours.
    ConvertToPaths,
}

/// How SVG `clip-path` / `mask` and PDF `W` / `W*` clipping operators are imported.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorMaskHandling {
    /// Create explicit `LayerRole::Mask` layers paired with masked content layers.
    #[default]
    MaskLayers,
    /// Flatten clips directly onto the content layer and record a fidelity diagnostic.
    FlattenClip,
}

/// How affine transforms (`transform="..."` in SVG or `cm` in PDF/AI) are applied to vector paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VectorTransformHandling {
    /// Multiply path coordinates by the cumulative affine matrix and keep `Element::transform` at identity.
    #[default]
    BakeTransformsIntoPaths,
    /// Keep path coordinates in local space and decompose the affine matrix into `Element::transform`.
    KeepElementTransforms,
}

/// Options controlling high-fidelity SVG / PDF / AI vector import (`T-115`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VectorImportOptions {
    pub layer_mapping: VectorLayerMapping,
    pub text_handling: VectorTextHandling,
    pub mask_handling: VectorMaskHandling,
    pub transform_handling: VectorTransformHandling,
    pub resize_stage_to_viewbox: bool,
}

impl Default for VectorImportOptions {
    fn default() -> Self {
        Self {
            layer_mapping: VectorLayerMapping::PreserveGroupsAsLayers,
            text_handling: VectorTextHandling::EditableText,
            mask_handling: VectorMaskHandling::MaskLayers,
            transform_handling: VectorTransformHandling::BakeTransformsIntoPaths,
            resize_stage_to_viewbox: true,
        }
    }
}

#[derive(Clone, Debug)]
struct VectorGroupBucket {
    name: String,
    elements: Vec<Element>,
    vector_effects: Vec<neoflash_core::ElementVectorEffects>,
    mask_elements: Vec<Element>,
    mask_mode: MaskMode,
}

fn identity_matrix() -> [f64; 6] {
    [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]
}

fn transform_point(m: [f64; 6], x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

fn bake_matrix_into_commands(commands: &[PathCommand], m: [f64; 6]) -> Vec<PathCommand> {
    if m == [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] {
        return commands.to_vec();
    }
    commands
        .iter()
        .map(|cmd| match *cmd {
            PathCommand::MoveTo { x, y } => {
                let (nx, ny) = transform_point(m, x, y);
                PathCommand::MoveTo { x: nx, y: ny }
            }
            PathCommand::LineTo { x, y } => {
                let (nx, ny) = transform_point(m, x, y);
                PathCommand::LineTo { x: nx, y: ny }
            }
            PathCommand::QuadraticTo { cx, cy, x, y } => {
                let (ncx, ncy) = transform_point(m, cx, cy);
                let (nx, ny) = transform_point(m, x, y);
                PathCommand::QuadraticTo {
                    cx: ncx,
                    cy: ncy,
                    x: nx,
                    y: ny,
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
                let (ncx1, ncy1) = transform_point(m, cx1, cy1);
                let (ncx2, ncy2) = transform_point(m, cx2, cy2);
                let (nx, ny) = transform_point(m, x, y);
                PathCommand::CubicTo {
                    cx1: ncx1,
                    cy1: ncy1,
                    cx2: ncx2,
                    cy2: ncy2,
                    x: nx,
                    y: ny,
                }
            }
            PathCommand::Close => PathCommand::Close,
        })
        .collect()
}

fn parse_svg_transform(raw: &str) -> [f64; 6] {
    let mut result = identity_matrix();
    let mut rest = raw.trim();
    while let Some(open) = rest.find('(') {
        let fn_name = rest[..open].trim();
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        let args_str = &after_open[..close];
        let nums: Vec<f64> = args_str
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        let step = match fn_name
            .rsplit(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or(fn_name)
        {
            "translate" => {
                let tx = nums.first().copied().unwrap_or(0.0);
                let ty = nums.get(1).copied().unwrap_or(0.0);
                [1.0, 0.0, 0.0, 1.0, tx, ty]
            }
            "scale" => {
                let sx = nums.first().copied().unwrap_or(1.0);
                let sy = nums.get(1).copied().unwrap_or(sx);
                [sx, 0.0, 0.0, sy, 0.0, 0.0]
            }
            "rotate" => {
                let deg = nums.first().copied().unwrap_or(0.0);
                let rad = deg.to_radians();
                let (s, c) = rad.sin_cos();
                if nums.len() >= 3 {
                    let cx = nums[1];
                    let cy = nums[2];
                    let t1 = [1.0, 0.0, 0.0, 1.0, cx, cy];
                    let r = [c, s, -s, c, 0.0, 0.0];
                    let t2 = [1.0, 0.0, 0.0, 1.0, -cx, -cy];
                    affine_multiply(affine_multiply(t1, r), t2)
                } else {
                    [c, s, -s, c, 0.0, 0.0]
                }
            }
            "skewX" => {
                let deg = nums.first().copied().unwrap_or(0.0);
                [1.0, 0.0, deg.to_radians().tan(), 1.0, 0.0, 0.0]
            }
            "skewY" => {
                let deg = nums.first().copied().unwrap_or(0.0);
                [1.0, deg.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]
            }
            "matrix" if nums.len() >= 6 => [nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]],
            _ => identity_matrix(),
        };
        result = affine_multiply(result, step);
        rest = after_open[close + 1..].trim();
    }
    result
}

fn parse_svg_color(raw: &str, opacity: f64) -> Option<Color> {
    let s = raw.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("transparent") {
        return Some([0, 0, 0, 0]);
    }
    let a = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    if let Some(hex) = s.strip_prefix('#') {
        if !hex.is_ascii() {
            return None;
        }
        match hex.len() {
            3 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                return Some([r, g, b, a]);
            }
            4 => {
                let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
                let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
                let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
                let ha = u8::from_str_radix(&hex[3..4], 16).ok()? * 17;
                let comb_a =
                    ((f64::from(ha) / 255.0) * opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                return Some([r, g, b, comb_a]);
            }
            6 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                return Some([r, g, b, a]);
            }
            8 => {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let ha = u8::from_str_radix(&hex[6..8], 16).ok()?;
                let comb_a = ((ha as f64 / 255.0) * opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
                return Some([r, g, b, comb_a]);
            }
            _ => return None,
        }
    }
    if let Some(rgb_inner) = s.strip_prefix("rgb(").or_else(|| s.strip_prefix("rgba("))
        && let Some(end) = rgb_inner.strip_suffix(')')
    {
        let parts: Vec<&str> = end
            .split(|c: char| c == ',' || c.is_ascii_whitespace())
            .filter(|p| !p.is_empty())
            .collect();
        if parts.len() >= 3 {
            let parse_chan = |raw: &str| -> Option<u8> {
                if let Some(pct) = raw.strip_suffix('%') {
                    let v = pct.parse::<f64>().ok()?;
                    Some(((v.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8)
                } else {
                    Some(raw.parse::<f64>().ok()?.round().clamp(0.0, 255.0) as u8)
                }
            };
            let r = parse_chan(parts[0])?;
            let g = parse_chan(parts[1])?;
            let b = parse_chan(parts[2])?;
            let alpha_mul = parts
                .get(3)
                .and_then(|v| {
                    if let Some(pct) = v.strip_suffix('%') {
                        pct.parse::<f64>().ok().map(|p| p / 100.0)
                    } else {
                        v.parse::<f64>().ok()
                    }
                })
                .unwrap_or(1.0);
            let comb_a =
                (alpha_mul.clamp(0.0, 1.0) * opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
            return Some([r, g, b, comb_a]);
        }
    }
    match s.to_ascii_lowercase().as_str() {
        "black" => Some([0, 0, 0, a]),
        "white" => Some([255, 255, 255, a]),
        "red" => Some([255, 0, 0, a]),
        "green" => Some([0, 128, 0, a]),
        "lime" => Some([0, 255, 0, a]),
        "blue" => Some([0, 0, 255, a]),
        "yellow" => Some([255, 255, 0, a]),
        "cyan" | "aqua" => Some([0, 255, 255, a]),
        "magenta" | "fuchsia" => Some([255, 0, 255, a]),
        "gray" | "grey" => Some([128, 128, 128, a]),
        "orange" => Some([255, 165, 0, a]),
        "purple" => Some([128, 0, 128, a]),
        _ => None,
    }
}

fn extract_url_id(val: &str) -> Option<String> {
    let trimmed = val.trim();
    let inner = trimmed.strip_prefix("url(")?.strip_suffix(')')?.trim();
    let unquoted = inner.trim_matches(['"', '\'']);
    unquoted.strip_prefix('#').map(str::to_owned)
}

const MAX_SVG_PATH_COMMANDS: usize = 32_768;
const MAX_SHARED_SVG_PATH_COMMANDS: usize = neoflash_core::MAX_PATH_COMMANDS + 1;
const MAX_SVG_SUBTREE_DEPTH: usize = 128;

fn tokenize_svg_path_bounded(d: &str, max_commands: usize) -> Vec<String> {
    let max_tokens = max_commands.saturating_mul(8);
    let mut tokens = Vec::new();
    let mut chars = d.chars().peekable();
    let mut in_arc = false;
    let mut arc_slot = 0u8;
    while let Some(&ch) = chars.peek() {
        if tokens.len() >= max_tokens {
            break;
        }
        if ch.is_ascii_whitespace() || ch == ',' {
            chars.next();
            continue;
        }
        if ch.is_ascii_alphabetic() {
            let cmd = chars.next().unwrap();
            in_arc = matches!(cmd, 'A' | 'a');
            arc_slot = 0;
            tokens.push(cmd.to_string());
            continue;
        }
        if in_arc && matches!(arc_slot, 3 | 4) && matches!(ch, '0' | '1') {
            tokens.push(chars.next().unwrap().to_string());
            arc_slot = (arc_slot + 1) % 7;
            continue;
        }
        let mut num = String::new();
        if ch == '+' || ch == '-' {
            num.push(chars.next().unwrap());
        }
        let mut seen_dot = false;
        let mut seen_exp = false;
        while let Some(&c) = chars.peek() {
            if num.len() >= 128 {
                break;
            }
            if c.is_ascii_digit() {
                num.push(chars.next().unwrap());
            } else if c == '.' && !seen_dot {
                seen_dot = true;
                num.push(chars.next().unwrap());
            } else if (c == 'e' || c == 'E') && !seen_exp && num.chars().any(|d| d.is_ascii_digit())
            {
                seen_exp = true;
                seen_dot = true;
                num.push(chars.next().unwrap());
                if let Some(&sign) = chars.peek()
                    && (sign == '+' || sign == '-')
                {
                    num.push(chars.next().unwrap());
                }
            } else {
                break;
            }
        }
        if !num.is_empty() {
            tokens.push(num);
            if in_arc {
                arc_slot = (arc_slot + 1) % 7;
            }
        } else {
            chars.next();
        }
    }
    tokens
}

/// Parse an SVG `d="..."` path string into `Vec<PathCommand>` (bounded at `MAX_PATH_COMMANDS + 1`
/// so callers such as FXG `<Path>` can detect `> MAX_PATH_COMMANDS` and emit located placeholders
/// without unbounded allocation).
pub fn parse_svg_path_data(d: &str) -> Vec<PathCommand> {
    parse_svg_path_data_bounded(d, MAX_SHARED_SVG_PATH_COMMANDS)
}

fn parse_svg_path_data_bounded(d: &str, max_commands: usize) -> Vec<PathCommand> {
    let tokens = tokenize_svg_path_bounded(d, max_commands);
    let mut commands = Vec::new();
    let mut idx = 0usize;
    let mut cur_cmd = 'M';
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum PrevCurve {
        None,
        Cubic,
        Quad,
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    let (mut start_x, mut start_y) = (0.0, 0.0);
    let (mut last_ctrl_x, mut last_ctrl_y) = (0.0, 0.0);
    let mut prev_curve = PrevCurve::None;

    let next_f64 = |tokens: &[String], idx: &mut usize| -> Option<f64> {
        let tok = tokens.get(*idx)?;
        if tok.chars().next()?.is_ascii_alphabetic() {
            return None;
        }
        let v = tok.parse::<f64>().ok()?;
        *idx += 1;
        Some(v)
    };

    while idx < tokens.len() {
        if commands.len() >= max_commands {
            break;
        }
        if let Some(ch) = tokens[idx].chars().next()
            && ch.is_ascii_alphabetic()
        {
            cur_cmd = ch;
            idx += 1;
            if matches!(cur_cmd, 'Z' | 'z') {
                commands.push(PathCommand::Close);
                cx = start_x;
                cy = start_y;
                last_ctrl_x = cx;
                last_ctrl_y = cy;
                prev_curve = PrevCurve::None;
                continue;
            }
        }

        match cur_cmd {
            'M' | 'm' => {
                let (Some(x), Some(y)) = (next_f64(&tokens, &mut idx), next_f64(&tokens, &mut idx))
                else {
                    break;
                };
                if cur_cmd == 'm' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                start_x = cx;
                start_y = cy;
                commands.push(PathCommand::MoveTo { x: cx, y: cy });
                last_ctrl_x = cx;
                last_ctrl_y = cy;
                prev_curve = PrevCurve::None;
                cur_cmd = if cur_cmd == 'm' { 'l' } else { 'L' };
            }
            'L' | 'l' => {
                let (Some(x), Some(y)) = (next_f64(&tokens, &mut idx), next_f64(&tokens, &mut idx))
                else {
                    break;
                };
                if cur_cmd == 'l' {
                    cx += x;
                    cy += y;
                } else {
                    cx = x;
                    cy = y;
                }
                commands.push(PathCommand::LineTo { x: cx, y: cy });
                last_ctrl_x = cx;
                last_ctrl_y = cy;
                prev_curve = PrevCurve::None;
            }
            'H' | 'h' => {
                let Some(x) = next_f64(&tokens, &mut idx) else {
                    break;
                };
                cx = if cur_cmd == 'h' { cx + x } else { x };
                commands.push(PathCommand::LineTo { x: cx, y: cy });
                last_ctrl_x = cx;
                last_ctrl_y = cy;
                prev_curve = PrevCurve::None;
            }
            'V' | 'v' => {
                let Some(y) = next_f64(&tokens, &mut idx) else {
                    break;
                };
                cy = if cur_cmd == 'v' { cy + y } else { y };
                commands.push(PathCommand::LineTo { x: cx, y: cy });
                last_ctrl_x = cx;
                last_ctrl_y = cy;
                prev_curve = PrevCurve::None;
            }
            'C' | 'c' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                ) else {
                    break;
                };
                let (cx1, cy1, cx2, cy2, nx, ny) = if cur_cmd == 'c' {
                    (cx + x1, cy + y1, cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x1, y1, x2, y2, x, y)
                };
                commands.push(PathCommand::CubicTo {
                    cx1,
                    cy1,
                    cx2,
                    cy2,
                    x: nx,
                    y: ny,
                });
                last_ctrl_x = cx2;
                last_ctrl_y = cy2;
                prev_curve = PrevCurve::Cubic;
                cx = nx;
                cy = ny;
            }
            'S' | 's' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                ) else {
                    break;
                };
                let (cx1, cy1) = if prev_curve == PrevCurve::Cubic {
                    (2.0 * cx - last_ctrl_x, 2.0 * cy - last_ctrl_y)
                } else {
                    (cx, cy)
                };
                let (cx2, cy2, nx, ny) = if cur_cmd == 's' {
                    (cx + x2, cy + y2, cx + x, cy + y)
                } else {
                    (x2, y2, x, y)
                };
                commands.push(PathCommand::CubicTo {
                    cx1,
                    cy1,
                    cx2,
                    cy2,
                    x: nx,
                    y: ny,
                });
                last_ctrl_x = cx2;
                last_ctrl_y = cy2;
                prev_curve = PrevCurve::Cubic;
                cx = nx;
                cy = ny;
            }
            'Q' | 'q' => {
                let (Some(qx), Some(qy), Some(x), Some(y)) = (
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                ) else {
                    break;
                };
                let (ncx, ncy, nx, ny) = if cur_cmd == 'q' {
                    (cx + qx, cy + qy, cx + x, cy + y)
                } else {
                    (qx, qy, x, y)
                };
                commands.push(PathCommand::QuadraticTo {
                    cx: ncx,
                    cy: ncy,
                    x: nx,
                    y: ny,
                });
                last_ctrl_x = ncx;
                last_ctrl_y = ncy;
                prev_curve = PrevCurve::Quad;
                cx = nx;
                cy = ny;
            }
            'T' | 't' => {
                let (Some(x), Some(y)) = (next_f64(&tokens, &mut idx), next_f64(&tokens, &mut idx))
                else {
                    break;
                };
                let (ncx, ncy) = if prev_curve == PrevCurve::Quad {
                    (2.0 * cx - last_ctrl_x, 2.0 * cy - last_ctrl_y)
                } else {
                    (cx, cy)
                };
                let (nx, ny) = if cur_cmd == 't' {
                    (cx + x, cy + y)
                } else {
                    (x, y)
                };
                commands.push(PathCommand::QuadraticTo {
                    cx: ncx,
                    cy: ncy,
                    x: nx,
                    y: ny,
                });
                last_ctrl_x = ncx;
                last_ctrl_y = ncy;
                prev_curve = PrevCurve::Quad;
                cx = nx;
                cy = ny;
            }
            'A' | 'a' => {
                prev_curve = PrevCurve::None;
                let (Some(rx), Some(ry), Some(rot), Some(large), Some(sweep), Some(x), Some(y)) = (
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                    next_f64(&tokens, &mut idx),
                ) else {
                    break;
                };
                let (nx, ny) = if cur_cmd == 'a' {
                    (cx + x, cy + y)
                } else {
                    (x, y)
                };
                svg_support::svg_arc_to_cubics(
                    &mut commands,
                    cx,
                    cy,
                    rx,
                    ry,
                    rot,
                    large != 0.0,
                    sweep != 0.0,
                    nx,
                    ny,
                    max_commands,
                );
                last_ctrl_x = nx;
                last_ctrl_y = ny;
                cx = nx;
                cy = ny;
            }
            _ => break,
        }
    }
    commands
}

fn shape_node_to_commands(node: Node<'_, '_>) -> Option<Vec<PathCommand>> {
    match node.tag_name().name() {
        "path" => {
            let d = node.attribute("d")?;
            let cmds = parse_svg_path_data_bounded(d, MAX_SVG_PATH_COMMANDS);
            (!cmds.is_empty()).then_some(cmds)
        }
        "rect" => {
            let x = node
                .attribute("x")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let y = node
                .attribute("y")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let w = node.attribute("width")?.parse::<f64>().ok()?;
            let h = node.attribute("height")?.parse::<f64>().ok()?;
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            Some(vec![
                PathCommand::MoveTo { x, y },
                PathCommand::LineTo { x: x + w, y },
                PathCommand::LineTo { x: x + w, y: y + h },
                PathCommand::LineTo { x, y: y + h },
                PathCommand::Close,
            ])
        }
        "circle" | "ellipse" => {
            let cx = node
                .attribute("cx")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let cy = node
                .attribute("cy")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let (rx, ry) = if node.tag_name().name() == "circle" {
                let r = node.attribute("r")?.parse::<f64>().ok()?;
                (r, r)
            } else {
                (
                    node.attribute("rx")?.parse::<f64>().ok()?,
                    node.attribute("ry")?.parse::<f64>().ok()?,
                )
            };
            if rx <= 0.0 || ry <= 0.0 {
                return None;
            }
            let k = 0.552_284_749_831;
            let kx = rx * k;
            let ky = ry * k;
            Some(vec![
                PathCommand::MoveTo { x: cx + rx, y: cy },
                PathCommand::CubicTo {
                    cx1: cx + rx,
                    cy1: cy + ky,
                    cx2: cx + kx,
                    cy2: cy + ry,
                    x: cx,
                    y: cy + ry,
                },
                PathCommand::CubicTo {
                    cx1: cx - kx,
                    cy1: cy + ry,
                    cx2: cx - rx,
                    cy2: cy + ky,
                    x: cx - rx,
                    y: cy,
                },
                PathCommand::CubicTo {
                    cx1: cx - rx,
                    cy1: cy - ky,
                    cx2: cx - kx,
                    cy2: cy - ry,
                    x: cx,
                    y: cy - ry,
                },
                PathCommand::CubicTo {
                    cx1: cx + kx,
                    cy1: cy - ry,
                    cx2: cx + rx,
                    cy2: cy - ky,
                    x: cx + rx,
                    y: cy,
                },
                PathCommand::Close,
            ])
        }
        "line" => {
            let x1 = node
                .attribute("x1")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let y1 = node
                .attribute("y1")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let x2 = node
                .attribute("x2")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            let y2 = node
                .attribute("y2")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0);
            Some(vec![
                PathCommand::MoveTo { x: x1, y: y1 },
                PathCommand::LineTo { x: x2, y: y2 },
            ])
        }
        "polyline" | "polygon" => {
            let pts_str = node.attribute("points")?;
            let max_pairs = if node.tag_name().name() == "polygon" {
                MAX_SVG_PATH_COMMANDS.saturating_sub(1)
            } else {
                MAX_SVG_PATH_COMMANDS
            };
            let nums: Vec<f64> = pts_str
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse::<f64>().ok())
                .take(max_pairs * 2)
                .collect();
            if nums.len() < 4 {
                return None;
            }
            let mut cmds = Vec::with_capacity(nums.len() / 2 + 1);
            cmds.push(PathCommand::MoveTo {
                x: nums[0],
                y: nums[1],
            });
            for pair in nums[2..].as_chunks::<2>().0 {
                cmds.push(PathCommand::LineTo {
                    x: pair[0],
                    y: pair[1],
                });
            }
            if node.tag_name().name() == "polygon" {
                cmds.push(PathCommand::Close);
            }
            Some(cmds)
        }
        _ => None,
    }
}

fn axial_gradient_matrix(x1: f64, y1: f64, x2: f64, y2: f64) -> [f64; 6] {
    let dx = (x2 - x1) / 1638.4;
    let dy = (y2 - y1) / 1638.4;
    [dx, dy, -dy, dx, (x1 + x2) * 0.5, (y1 + y2) * 0.5]
}

#[derive(Clone)]
enum SvgGradientKind {
    Paint(GradientPaint),
    Mesh {
        mesh: neoflash_core::VectorMeshPaint,
        transform: [f64; 6],
    },
}

#[derive(Clone)]
enum SvgResolvedPaint {
    Gradient(GradientPaint),
    Mesh(neoflash_core::VectorMeshPaint),
}

#[derive(Clone)]
struct SvgGradient {
    kind: SvgGradientKind,
    object_bounds: bool,
}

impl SvgGradient {
    fn resolve(
        &self,
        path: &[PathCommand],
        outer: [f64; 6],
        opacity: f64,
    ) -> Option<SvgResolvedPaint> {
        let bounds = if self.object_bounds {
            let b = neoflash_core::path_bounds(path).ok()??;
            [
                b.x_max - b.x_min,
                0.,
                0.,
                b.y_max - b.y_min,
                b.x_min,
                b.y_min,
            ]
        } else {
            identity_matrix()
        };
        match &self.kind {
            SvgGradientKind::Paint(src) => {
                let mut paint = src.clone();
                paint.matrix = affine_multiply(affine_multiply(outer, bounds), paint.matrix);
                for stop in &mut paint.stops {
                    stop.color[3] =
                        (f64::from(stop.color[3]) * opacity.clamp(0., 1.)).round() as u8;
                }
                paint.validate().ok()?;
                Some(SvgResolvedPaint::Gradient(paint))
            }
            SvgGradientKind::Mesh { mesh, transform } => {
                let mut m = mesh.clone();
                let combined = affine_multiply(affine_multiply(outer, bounds), *transform);
                m.transform_in_place(combined);
                m.apply_alpha_in_place(opacity);
                m.validate().ok()?;
                Some(SvgResolvedPaint::Mesh(m))
            }
        }
    }

    fn fallback_solid_color(&self, opacity: f64) -> Color {
        let mut col = match &self.kind {
            SvgGradientKind::Paint(paint) => paint
                .stops
                .last()
                .map(|s| s.color)
                .unwrap_or([0, 0, 0, 255]),
            SvgGradientKind::Mesh { mesh, .. } => mesh.representative_color(),
        };
        col[3] = (f64::from(col[3]) * opacity.clamp(0., 1.)).round() as u8;
        col
    }
}

fn parse_svg_mesh_edge_segment(
    start: [f64; 2],
    path_attr: Option<&str>,
    fallback_end: Option<[f64; 2]>,
) -> Option<([f64; 2], [f64; 2], [f64; 2])> {
    let raw = path_attr.unwrap_or("").trim();
    if raw.is_empty() {
        let end = fallback_end?;
        return Some((
            [
                start[0] + (end[0] - start[0]) / 3.0,
                start[1] + (end[1] - start[1]) / 3.0,
            ],
            [
                start[0] + 2.0 * (end[0] - start[0]) / 3.0,
                start[1] + 2.0 * (end[1] - start[1]) / 3.0,
            ],
            end,
        ));
    }
    let tokens = tokenize_svg_path_bounded(raw, 16);
    let cmd = tokens.first()?.chars().next()?;
    let nums: Vec<f64> = tokens[1..]
        .iter()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    match cmd {
        'c' | 'C' => {
            let rel = cmd == 'c';
            let p1 = if nums.len() >= 2 {
                if rel {
                    [start[0] + nums[0], start[1] + nums[1]]
                } else {
                    [nums[0], nums[1]]
                }
            } else {
                start
            };
            let p2 = if nums.len() >= 4 {
                if rel {
                    [start[0] + nums[2], start[1] + nums[3]]
                } else {
                    [nums[2], nums[3]]
                }
            } else {
                p1
            };
            let end = if nums.len() >= 6 {
                if rel {
                    [start[0] + nums[4], start[1] + nums[5]]
                } else {
                    [nums[4], nums[5]]
                }
            } else {
                fallback_end?
            };
            Some((p1, p2, end))
        }
        'l' | 'L' => {
            let end = if nums.len() >= 2 {
                if cmd == 'l' {
                    [start[0] + nums[0], start[1] + nums[1]]
                } else {
                    [nums[0], nums[1]]
                }
            } else {
                fallback_end?
            };
            Some((
                [
                    start[0] + (end[0] - start[0]) / 3.0,
                    start[1] + (end[1] - start[1]) / 3.0,
                ],
                [
                    start[0] + 2.0 * (end[0] - start[0]) / 3.0,
                    start[1] + 2.0 * (end[1] - start[1]) / 3.0,
                ],
                end,
            ))
        }
        'h' | 'H' if !nums.is_empty() => {
            let ex = if cmd == 'h' {
                start[0] + nums[0]
            } else {
                nums[0]
            };
            let end = [ex, start[1]];
            Some((
                [start[0] + (ex - start[0]) / 3.0, start[1]],
                [start[0] + 2.0 * (ex - start[0]) / 3.0, start[1]],
                end,
            ))
        }
        'v' | 'V' if !nums.is_empty() => {
            let ey = if cmd == 'v' {
                start[1] + nums[0]
            } else {
                nums[0]
            };
            let end = [start[0], ey];
            Some((
                [start[0], start[1] + (ey - start[1]) / 3.0],
                [start[0], start[1] + 2.0 * (ey - start[1]) / 3.0],
                end,
            ))
        }
        _ => None,
    }
}

fn parse_svg_meshgradient<'a>(node: Node<'a, 'a>, styles: &SvgStyles<'a>) -> Option<SvgGradient> {
    use neoflash_core::{MAX_VECTOR_MESH_PATCHES, VectorMeshPaint, VectorMeshPatch};

    let parse_coord = |attr: &str| -> f64 {
        node.attribute(attr)
            .and_then(|s| {
                let s = s.trim();
                if let Some(pct) = s.strip_suffix('%') {
                    pct.parse::<f64>().ok().map(|v| v / 100.0)
                } else {
                    s.trim_end_matches("px").parse::<f64>().ok()
                }
            })
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
    };
    let origin_x = parse_coord("x");
    let origin_y = parse_coord("y");
    let gradient_transform = node
        .attribute("gradientTransform")
        .or_else(|| node.attribute("transform"))
        .map(parse_svg_transform)
        .unwrap_or_else(identity_matrix);
    let object_bounds = node.attribute("gradientUnits") == Some("objectBoundingBox");

    #[derive(Clone, Copy)]
    struct BuiltPatch {
        b: [[f64; 2]; 12],
        colors: [Color; 4], // [c00, c03, c30, c33]
    }

    let mut prev_row: Vec<BuiltPatch> = Vec::new();
    let mut paint = VectorMeshPaint {
        linear_rgb: node.attribute("color-interpolation") == Some("linearRGB"),
        ..VectorMeshPaint::default()
    };

    for (r_idx, row_node) in node
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "meshrow")
        .enumerate()
    {
        let mut cur_row: Vec<BuiltPatch> = Vec::new();
        for (c_idx, patch_node) in row_node
            .children()
            .filter(|c| c.is_element() && c.tag_name().name() == "meshpatch")
            .enumerate()
        {
            if paint.patches.len() >= MAX_VECTOR_MESH_PATCHES {
                break;
            }
            let stops: Vec<Node<'a, 'a>> = patch_node
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "stop")
                .collect();
            let stop_col = |st: Node<'a, 'a>| -> Option<Color> {
                let op = styles
                    .value(st, "stop-opacity")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0);
                styles
                    .value(st, "stop-color")
                    .and_then(|c| parse_svg_color(&c, op))
            };

            let explicit_origin = patch_node.attribute("data-nf-patch-origin").and_then(|s| {
                let mut parts = s.split(',').filter_map(|v| v.trim().parse::<f64>().ok());
                let x = parts.next()?;
                let y = parts.next()?;
                (x.is_finite() && y.is_finite()).then_some([x, y])
            });

            let built = if (r_idx == 0 && c_idx == 0) || explicit_origin.is_some() {
                if stops.len() < 4 {
                    return None;
                }
                let p00 = explicit_origin.unwrap_or([origin_x, origin_y]);
                let (p01, p02, p03) =
                    parse_svg_mesh_edge_segment(p00, stops[0].attribute("path"), None)?;
                let (p13, p23, p33) =
                    parse_svg_mesh_edge_segment(p03, stops[1].attribute("path"), None)?;
                let (p32, p31, p30) =
                    parse_svg_mesh_edge_segment(p33, stops[2].attribute("path"), None)?;
                let (p20, p10, _) =
                    parse_svg_mesh_edge_segment(p30, stops[3].attribute("path"), Some(p00))?;
                let c00 = stop_col(stops[0]).unwrap_or([0, 0, 0, 255]);
                let c03 = stop_col(stops[1]).unwrap_or(c00);
                let c33 = stop_col(stops[2]).unwrap_or(c03);
                let c30 = stop_col(stops[3]).unwrap_or(c00);
                BuiltPatch {
                    b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                    colors: [c00, c03, c30, c33],
                }
            } else if r_idx == 0 {
                // Left edge shared with `cur_row[c_idx - 1]` right edge
                let left = cur_row.get(c_idx - 1)?;
                let p00 = left.b[3];
                let p10 = left.b[4];
                let p20 = left.b[5];
                let p30 = left.b[6];
                let c00 = left.colors[1];
                let c30 = left.colors[3];
                if stops.len() >= 4 {
                    let (p01, p02, p03) =
                        parse_svg_mesh_edge_segment(p00, stops[0].attribute("path"), None)?;
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[1].attribute("path"), None)?;
                    let (p32, p31, _) =
                        parse_svg_mesh_edge_segment(p33, stops[2].attribute("path"), Some(p30))?;
                    let c03 = stop_col(stops[1]).unwrap_or(c00);
                    let c33 = stop_col(stops[2]).unwrap_or(c03);
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [
                            stop_col(stops[0]).unwrap_or(c00),
                            c03,
                            stop_col(stops[3]).unwrap_or(c30),
                            c33,
                        ],
                    }
                } else if stops.len() >= 3 {
                    let (p01, p02, p03) =
                        parse_svg_mesh_edge_segment(p00, stops[0].attribute("path"), None)?;
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[1].attribute("path"), None)?;
                    let (p32, p31, _) =
                        parse_svg_mesh_edge_segment(p33, stops[2].attribute("path"), Some(p30))?;
                    let c03 = stop_col(stops[0]).unwrap_or(c00);
                    let c33 = stop_col(stops[1]).unwrap_or(c03);
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [c00, c03, stop_col(stops[2]).unwrap_or(c30), c33],
                    }
                } else {
                    return None;
                }
            } else if c_idx == 0 {
                // Top edge shared with `prev_row[0]` bottom edge
                let above = prev_row.first()?;
                let p00 = above.b[9];
                let p01 = above.b[8];
                let p02 = above.b[7];
                let p03 = above.b[6];
                let c00 = above.colors[2];
                let c03 = above.colors[3];
                if stops.len() >= 4 {
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[1].attribute("path"), None)?;
                    let (p32, p31, p30) =
                        parse_svg_mesh_edge_segment(p33, stops[2].attribute("path"), None)?;
                    let (p20, p10, _) =
                        parse_svg_mesh_edge_segment(p30, stops[3].attribute("path"), Some(p00))?;
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [
                            stop_col(stops[0]).unwrap_or(c00),
                            stop_col(stops[1]).unwrap_or(c03),
                            stop_col(stops[3]).unwrap_or(c00),
                            stop_col(stops[2]).unwrap_or(c03),
                        ],
                    }
                } else if stops.len() >= 3 {
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[0].attribute("path"), None)?;
                    let (p32, p31, p30) =
                        parse_svg_mesh_edge_segment(p33, stops[1].attribute("path"), None)?;
                    let (p20, p10, _) =
                        parse_svg_mesh_edge_segment(p30, stops[2].attribute("path"), Some(p00))?;
                    let c33 = stop_col(stops[1]).unwrap_or(c03);
                    let c30 = stop_col(stops[2]).unwrap_or(c00);
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [c00, stop_col(stops[0]).unwrap_or(c03), c30, c33],
                    }
                } else {
                    return None;
                }
            } else {
                // Top edge shared with `prev_row[c_idx]` AND left edge shared with `cur_row[c_idx - 1]`
                let above = prev_row.get(c_idx)?;
                let left = cur_row.get(c_idx - 1)?;
                let p00 = above.b[9];
                let p01 = above.b[8];
                let p02 = above.b[7];
                let p03 = above.b[6];
                let p10 = left.b[4];
                let p20 = left.b[5];
                let p30 = left.b[6];
                let c00 = above.colors[2];
                let c03 = above.colors[3];
                let c30 = left.colors[3];
                if stops.len() >= 4 {
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[1].attribute("path"), None)?;
                    let (p32, p31, _) =
                        parse_svg_mesh_edge_segment(p33, stops[2].attribute("path"), Some(p30))?;
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [
                            stop_col(stops[0]).unwrap_or(c00),
                            stop_col(stops[1]).unwrap_or(c03),
                            stop_col(stops[3]).unwrap_or(c30),
                            stop_col(stops[2]).unwrap_or(c03),
                        ],
                    }
                } else if stops.len() >= 2 {
                    let (p13, p23, p33) =
                        parse_svg_mesh_edge_segment(p03, stops[0].attribute("path"), None)?;
                    let (p32, p31, _) =
                        parse_svg_mesh_edge_segment(p33, stops[1].attribute("path"), Some(p30))?;
                    let c33 = stop_col(stops[0]).unwrap_or(c03);
                    BuiltPatch {
                        b: [p00, p01, p02, p03, p13, p23, p33, p32, p31, p30, p20, p10],
                        colors: [c00, c03, stop_col(stops[1]).unwrap_or(c30), c33],
                    }
                } else {
                    return None;
                }
            };
            let mut patch = VectorMeshPatch::from_coons_12(built.b, built.colors);
            if let Some(inner_str) = patch_node.attribute("data-nf-inner") {
                let vals: Vec<f64> = inner_str
                    .split(',')
                    .filter_map(|v| v.trim().parse::<f64>().ok())
                    .filter(|v| v.is_finite())
                    .collect();
                if vals.len() == 8 {
                    patch.points[5] = [vals[0], vals[1]];
                    patch.points[6] = [vals[2], vals[3]];
                    patch.points[9] = [vals[4], vals[5]];
                    patch.points[10] = [vals[6], vals[7]];
                }
            }
            paint.patches.push(patch);
            cur_row.push(built);
        }
        if !cur_row.is_empty() {
            prev_row = cur_row;
        }
    }

    paint.validate().ok()?;
    Some(SvgGradient {
        object_bounds,
        kind: SvgGradientKind::Mesh {
            mesh: paint,
            transform: gradient_transform,
        },
    })
}

#[derive(Clone, Debug)]
struct SvgClipDef {
    commands: Vec<PathCommand>,
    fill_rule: FillRule,
    object_bounds: bool,
}

type SvgDefinitions = (
    BTreeMap<String, SvgGradient>,
    BTreeMap<String, SvgClipDef>,
    BTreeMap<String, SvgClipDef>,
    BTreeMap<String, String>,
);

fn collect_svg_clip_def<'a>(
    node: Node<'a, 'a>,
    styles: &SvgStyles<'a>,
    is_mask: bool,
) -> Option<SvgClipDef> {
    let root_tf = node
        .attribute("transform")
        .map(parse_svg_transform)
        .unwrap_or_else(identity_matrix);
    let mut shapes: Vec<(Vec<PathCommand>, FillRule)> = Vec::new();
    let mut stack = Vec::new();
    for ch in node
        .children()
        .filter(|c| c.is_element())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        stack.push((ch, root_tf));
    }
    while let Some((cur, parent_m)) = stack.pop() {
        let local_m = cur
            .attribute("transform")
            .map(parse_svg_transform)
            .unwrap_or_else(identity_matrix);
        let m = affine_multiply(parent_m, local_m);
        if matches!(cur.tag_name().name(), "g" | "a") {
            for ch in cur
                .children()
                .filter(|c| c.is_element())
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                stack.push((ch, m));
            }
            continue;
        }
        if let Some(raw_cmds) = shape_node_to_commands(cur) {
            let rule_attr = styles
                .value(cur, "clip-rule")
                .or_else(|| styles.value(cur, "fill-rule"));
            let rule = match rule_attr.as_deref() {
                Some("evenodd") => FillRule::EvenOdd,
                _ => FillRule::NonZero,
            };
            shapes.push((bake_matrix_into_commands(&raw_cmds, m), rule));
        }
    }
    if shapes.is_empty() {
        return None;
    }
    let (mut acc_cmds, mut acc_rule) = shapes.remove(0);
    for (next_cmds, next_rule) in shapes {
        let closed_a = svg_support::ensure_closed_subpaths(&acc_cmds);
        let closed_b = svg_support::ensure_closed_subpaths(&next_cmds);
        let unioned = neoflash_core::boolean_paths(
            &closed_a,
            acc_rule,
            &closed_b,
            next_rule,
            neoflash_core::BooleanOp::Union,
        );
        acc_cmds = unioned.into_iter().flatten().collect();
        acc_rule = FillRule::NonZero;
    }
    let object_bounds = if is_mask {
        node.attribute("maskContentUnits") == Some("objectBoundingBox")
    } else {
        node.attribute("clipPathUnits") == Some("objectBoundingBox")
    };
    Some(SvgClipDef {
        commands: acc_cmds,
        fill_rule: acc_rule,
        object_bounds,
    })
}

fn parse_svg_defs<'a>(root: Node<'a, 'a>, styles: &SvgStyles<'a>) -> SvgDefinitions {
    let mut gradients = BTreeMap::new();
    let mut clip_paths = BTreeMap::new();
    let mut masks = BTreeMap::new();
    let mut filters = BTreeMap::new();

    for node in root.descendants().filter(|n| n.is_element()) {
        let tag = node.tag_name().name();
        let Some(id) = node.attribute("id") else {
            continue;
        };
        match tag {
            "linearGradient" | "radialGradient" => {
                let mut stops = Vec::new();
                for stop in node
                    .children()
                    .filter(|c| c.is_element() && c.tag_name().name() == "stop")
                {
                    let offset_raw = stop.attribute("offset").unwrap_or("0");
                    let offset = if let Some(pct) = offset_raw.strip_suffix('%') {
                        pct.parse::<f64>().unwrap_or(0.0) / 100.0
                    } else {
                        offset_raw.parse::<f64>().unwrap_or(0.0)
                    }
                    .clamp(0.0, 1.0);
                    let stop_opacity = styles
                        .value(stop, "stop-opacity")
                        .and_then(|v| v.parse::<f64>().ok())
                        .unwrap_or(1.0);
                    let color = styles
                        .value(stop, "stop-color")
                        .and_then(|c| parse_svg_color(&c, stop_opacity))
                        .unwrap_or([0, 0, 0, 255]);
                    let ratio = (offset * 255.0).round().clamp(0.0, 255.0) as u8;
                    stops.push(GradientStop { ratio, color });
                }
                if stops.len() >= 2 {
                    let coordinate = |name, default| {
                        node.attribute(name)
                            .and_then(|s| {
                                if let Some(percent) = s.strip_suffix('%') {
                                    percent.parse::<f64>().ok().map(|n| n / 100.)
                                } else {
                                    s.parse().ok()
                                }
                            })
                            .unwrap_or(default)
                    };
                    let (matrix, focal_point_ratio) = if tag == "linearGradient" {
                        (
                            axial_gradient_matrix(
                                coordinate("x1", 0.),
                                coordinate("y1", 0.),
                                coordinate("x2", 1.),
                                coordinate("y2", 0.),
                            ),
                            0.0,
                        )
                    } else {
                        let r_raw = coordinate("r", 0.5);
                        let cx = coordinate("cx", 0.5);
                        let cy = coordinate("cy", 0.5);
                        let fx = coordinate("fx", cx);
                        let fy = coordinate("fy", cy);
                        let s = r_raw / 819.2;
                        let dx = fx - cx;
                        let dy = fy - cy;
                        let dist = dx.hypot(dy);
                        if r_raw > 1e-9 && dist > 1e-9 {
                            if dy.abs() <= 1e-9 {
                                ([s, 0., 0., s, cx, cy], (dx / r_raw).clamp(-0.999, 0.999))
                            } else {
                                let cos_t = dx / dist;
                                let sin_t = dy / dist;
                                (
                                    [s * cos_t, s * sin_t, -s * sin_t, s * cos_t, cx, cy],
                                    (dist / r_raw).clamp(-0.999, 0.999),
                                )
                            }
                        } else {
                            ([s, 0., 0., s, cx, cy], 0.0)
                        }
                    };
                    let gradient_transform = node
                        .attribute("gradientTransform")
                        .map(parse_svg_transform)
                        .unwrap_or_else(identity_matrix);
                    gradients.insert(
                        id.to_owned(),
                        SvgGradient {
                            object_bounds: node.attribute("gradientUnits")
                                != Some("userSpaceOnUse"),
                            kind: SvgGradientKind::Paint(GradientPaint {
                                kind: if tag == "radialGradient" {
                                    GradientKind::Radial
                                } else {
                                    GradientKind::Linear
                                },
                                stops,
                                matrix: affine_multiply(gradient_transform, matrix),
                                focal_point_ratio,
                                ..Default::default()
                            }),
                        },
                    );
                }
            }
            "meshgradient" | "meshGradient" => {
                if let Some(mg) = parse_svg_meshgradient(node, styles) {
                    gradients.insert(id.to_owned(), mg);
                }
            }
            "clipPath" => {
                if let Some(def) = collect_svg_clip_def(node, styles, false) {
                    clip_paths.insert(id.to_owned(), def);
                }
            }
            "mask" => {
                if let Some(def) = collect_svg_clip_def(node, styles, true) {
                    masks.insert(id.to_owned(), def);
                }
            }
            "filter" => {
                let prims: Vec<&str> = node
                    .children()
                    .filter(|c| c.is_element())
                    .map(|c| c.tag_name().name())
                    .collect();
                filters.insert(id.to_owned(), prims.join("+"));
            }
            _ => {}
        }
    }
    (gradients, clip_paths, masks, filters)
}

fn wrap_masked_bucket_as_graphic_instance(
    project: &mut Project,
    b: VectorGroupBucket,
    report: &mut ImportReport,
) -> Element {
    let sym_id = new_id("symbol");
    let mid = new_id("layer");
    let mask_layer = Layer {
        id: mid.clone(),
        name: format!("{} Mask", b.name),
        visible: true,
        locked: false,
        keyframes: vec![Keyframe {
            frame: 0,
            elements: b.mask_elements,
            ..Keyframe::default()
        }],
        properties: LayerProperties {
            role: LayerRole::Mask,
            mask_mode: b.mask_mode,
            ..LayerProperties::default()
        },
    };
    let content_layer = Layer {
        id: new_id("layer"),
        name: b.name.clone(),
        visible: true,
        locked: false,
        keyframes: vec![Keyframe {
            frame: 0,
            elements: b.elements,
            vector_effects: b.vector_effects,
            ..Keyframe::default()
        }],
        properties: LayerProperties {
            mask: Some(mid),
            ..LayerProperties::default()
        },
    };
    let sym = Symbol {
        id: sym_id.clone(),
        name: format!("{} Clipped", b.name),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![mask_layer, content_layer],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        class_name: None,
        linkage_id: None,
    };
    project.symbols.push(sym);
    report.statistics.symbols += 1;
    report.statistics.layers += 2;
    report.statistics.keyframes += 2;
    report.statistics.elements += 1;
    Element {
        id: new_id("element"),
        name: b.name,
        transform: Transform::default(),
        kind: ElementKind::Instance {
            symbol_id: sym_id,
            playback: InstancePlayback::SingleFrame(0),
        },
        ..Element::default()
    }
}

fn assemble_vector_buckets(
    project: &mut Project,
    buckets: Vec<VectorGroupBucket>,
    source_name: &str,
    options: &VectorImportOptions,
    report: &mut ImportReport,
) {
    let root_id = project.root.clone();
    match options.layer_mapping {
        VectorLayerMapping::FlattenToSingleLayer => {
            let mut layers = Vec::new();
            let single_uniform_masked = buckets.len() == 1
                && !buckets[0].mask_elements.is_empty()
                && options.mask_handling == VectorMaskHandling::MaskLayers;
            if single_uniform_masked {
                let b = buckets.into_iter().next().unwrap();
                let mid = new_id("layer");
                layers.push(Layer {
                    id: mid.clone(),
                    name: format!("{source_name} Mask"),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: b.mask_elements,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties {
                        role: LayerRole::Mask,
                        mask_mode: b.mask_mode,
                        ..LayerProperties::default()
                    },
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
                layers.push(Layer {
                    id: new_id("layer"),
                    name: source_name.to_owned(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: b.elements,
                        vector_effects: b.vector_effects,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties {
                        mask: Some(mid),
                        ..LayerProperties::default()
                    },
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
            } else {
                let mut all_elements = Vec::new();
                let mut all_vector_effects = Vec::new();
                for mut b in buckets {
                    if !b.mask_elements.is_empty()
                        && options.mask_handling == VectorMaskHandling::MaskLayers
                    {
                        all_elements
                            .push(wrap_masked_bucket_as_graphic_instance(project, b, report));
                    } else {
                        all_elements.append(&mut b.elements);
                        all_vector_effects.append(&mut b.vector_effects);
                    }
                }
                layers.push(Layer {
                    id: new_id("layer"),
                    name: source_name.to_owned(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: all_elements,
                        vector_effects: all_vector_effects,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties::default(),
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
            }
            if let Some(root) = project.symbol_mut(&root_id) {
                root.timeline.layers = layers;
            }
        }
        VectorLayerMapping::KeyframesPerTopGroup => {
            let mut keyframes = Vec::with_capacity(buckets.len());
            for (idx, b) in buckets.into_iter().enumerate() {
                let label = b.name.clone();
                let (elements, vector_effects) = if !b.mask_elements.is_empty()
                    && options.mask_handling == VectorMaskHandling::MaskLayers
                {
                    (
                        vec![wrap_masked_bucket_as_graphic_instance(project, b, report)],
                        Vec::new(),
                    )
                } else {
                    (b.elements, b.vector_effects)
                };
                keyframes.push(Keyframe {
                    frame: idx as u32,
                    label,
                    elements,
                    vector_effects,
                    ..Keyframe::default()
                });
                report.statistics.keyframes += 1;
            }
            let frame_count = (keyframes.len() as u32).max(1);
            let layer = Layer {
                id: new_id("layer"),
                name: source_name.to_owned(),
                visible: true,
                locked: false,
                keyframes,
                properties: LayerProperties::default(),
            };
            report.statistics.layers += 1;
            if let Some(root) = project.symbol_mut(&root_id) {
                root.timeline.frame_count = root.timeline.frame_count.max(frame_count);
                root.timeline.layers = vec![layer];
            }
        }
        VectorLayerMapping::PreserveGroupsAsLayers | VectorLayerMapping::ConvertGroupsToSymbols => {
            let mut layers = Vec::new();
            // Layer zero is backmost in the authored evaluator, just as in the source painter order.
            for b in buckets {
                let mut mask_layer_id = None;
                if !b.mask_elements.is_empty()
                    && options.mask_handling == VectorMaskHandling::MaskLayers
                {
                    let mid = new_id("layer");
                    mask_layer_id = Some(mid.clone());
                    layers.push(Layer {
                        id: mid,
                        name: format!("{} Mask", b.name),
                        visible: true,
                        locked: false,
                        keyframes: vec![Keyframe {
                            frame: 0,
                            elements: b.mask_elements,
                            ..Keyframe::default()
                        }],
                        properties: LayerProperties {
                            role: LayerRole::Mask,
                            mask_mode: b.mask_mode,
                            ..LayerProperties::default()
                        },
                    });
                    report.statistics.layers += 1;
                    report.statistics.keyframes += 1;
                }

                let (placed_elements, placed_vector_effects) =
                    if options.layer_mapping == VectorLayerMapping::ConvertGroupsToSymbols {
                        let sym_id = new_id("symbol");
                        let sym = Symbol {
                            id: sym_id.clone(),
                            name: b.name.clone(),
                            folder: String::new(),
                            kind: SymbolKind::MovieClip,
                            timeline: Timeline {
                                frame_count: 1,
                                layers: vec![Layer {
                                    id: new_id("layer"),
                                    name: b.name.clone(),
                                    visible: true,
                                    locked: false,
                                    keyframes: vec![Keyframe {
                                        frame: 0,
                                        elements: b.elements,
                                        vector_effects: b.vector_effects,
                                        ..Keyframe::default()
                                    }],
                                    properties: LayerProperties::default(),
                                }],
                                scripts: Vec::new(),
                                guides: Vec::new(),
                            },
                            class_name: None,
                            linkage_id: None,
                        };
                        project.symbols.push(sym);
                        report.statistics.symbols += 1;
                        report.statistics.layers += 1;
                        report.statistics.keyframes += 1;
                        report.statistics.elements += 1;
                        (
                            vec![Element {
                                id: new_id("element"),
                                name: b.name.clone(),
                                transform: Transform::default(),
                                kind: ElementKind::Instance {
                                    symbol_id: sym_id,
                                    playback: InstancePlayback::Independent,
                                },
                                ..Element::default()
                            }],
                            Vec::new(),
                        )
                    } else {
                        (b.elements, b.vector_effects)
                    };

                layers.push(Layer {
                    id: new_id("layer"),
                    name: b.name,
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: placed_elements,
                        vector_effects: placed_vector_effects,
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties {
                        mask: mask_layer_id,
                        ..LayerProperties::default()
                    },
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
            }
            if let Some(root) = project.symbol_mut(&root_id)
                && !layers.is_empty()
            {
                root.timeline.layers = layers;
            }
        }
    }

    if project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .any(|l| !l.properties.is_default())
    {
        project.format_version = project.format_version.max(4);
    }
    if !project.resources.is_empty() {
        project.format_version = project.format_version.max(3);
    }
    if project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .any(|e| matches!(e.kind, ElementKind::PaintedPath { .. }) || e.transform.skew != 0.0)
    {
        project.format_version = project.format_version.max(5);
    }
    project.upgrade_format_for_features();
}

/// Import an SVG document into an existing [`Project`] with explicit [`VectorImportOptions`].
pub fn import_svg_into_project(
    project: &mut Project,
    svg_text: &str,
    source_name: &str,
    options: &VectorImportOptions,
) -> Result<ImportReport, ImportError> {
    let trimmed = svg_text.trim_start_matches('\u{feff}');
    let doc = Document::parse_with_options(
        trimmed,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 100_000,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|e| ImportError::Container(format!("Invalid SVG XML: {e}")))?;
    let root = doc.root_element();
    if root.tag_name().name() != "svg" {
        return Err(ImportError::Container(
            "Document root element is not <svg>".into(),
        ));
    }

    let mut report = ImportReport {
        source: source_name.to_owned(),
        format: ImportFormat::Unknown,
        version: Some("SVG".to_owned()),
        can_import: false,
        statistics: Statistics::default(),
        diagnostics: Vec::new(),
        binary_fla: None,
        swf: None,
        swc: None,
    };

    let svg_w = root
        .attribute("width")
        .and_then(svg_support::parse_svg_length_px);
    let svg_h = root
        .attribute("height")
        .and_then(svg_support::parse_svg_length_px);
    let viewbox = root
        .attribute("viewBox")
        .and_then(svg_support::parse_svg_viewbox_attr);

    if options.resize_stage_to_viewbox {
        let w = svg_w.or_else(|| viewbox.map(|vb| vb[2]));
        let h = svg_h.or_else(|| viewbox.map(|vb| vb[3]));
        if let (Some(width), Some(height)) = (w, h)
            && width > 0.0
            && height > 0.0
        {
            project.width = (width.round() as u32).clamp(1, 65535);
            project.height = (height.round() as u32).clamp(1, 65535);
        }
    }

    let vp_w = svg_w.unwrap_or_else(|| {
        if options.resize_stage_to_viewbox {
            viewbox.map_or(f64::from(project.width), |vb| vb[2])
        } else {
            f64::from(project.width)
        }
    });
    let vp_h = svg_h.unwrap_or_else(|| {
        if options.resize_stage_to_viewbox {
            viewbox.map_or(f64::from(project.height), |vb| vb[3])
        } else {
            f64::from(project.height)
        }
    });
    let viewbox_matrix = viewbox.map_or_else(identity_matrix, |vb| {
        svg_support::compute_svg_viewbox_matrix(
            vb,
            vp_w,
            vp_h,
            root.attribute("preserveAspectRatio"),
        )
    });

    let styles = SvgStyles::new(root);
    let embedded_font_faces = svg_support::parse_svg_embedded_font_faces(root);
    let (gradients, clip_paths, masks, filters) = parse_svg_defs(root, &styles);

    #[derive(Clone)]
    struct SvgActiveClip {
        key: String,
        commands: Vec<PathCommand>,
        fill_rule: FillRule,
        mode: MaskMode,
    }

    let mut buckets: Vec<VectorGroupBucket> = Vec::new();
    let mut loose_sub_buckets: Vec<(Option<String>, VectorGroupBucket)> = Vec::new();
    let mut next_clip_serial = 0u64;

    fn target_sub_bucket<'b>(
        sub_buckets: &'b mut Vec<(Option<String>, VectorGroupBucket)>,
        base_name: &str,
        active_clip: Option<&SvgActiveClip>,
        mask_handling: VectorMaskHandling,
    ) -> &'b mut VectorGroupBucket {
        let want_key = if mask_handling == VectorMaskHandling::MaskLayers {
            active_clip.map(|c| c.key.as_str())
        } else {
            None
        };
        let can_reuse = sub_buckets
            .last()
            .is_some_and(|(k, _)| k.as_deref() == want_key);
        if !can_reuse {
            let (key_owned, mask_elements, mask_mode) = match (mask_handling, active_clip) {
                (VectorMaskHandling::MaskLayers, Some(clip)) => {
                    let elems = if clip.commands.is_empty() {
                        Vec::new()
                    } else {
                        vec![Element {
                            id: new_id("element"),
                            name: format!("{base_name} Mask"),
                            transform: Transform::default(),
                            kind: ElementKind::Path {
                                commands: clip.commands.clone(),
                                fill_rule: clip.fill_rule,
                                fill: [255, 255, 255, 255],
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            },
                            ..Element::default()
                        }]
                    };
                    (Some(clip.key.clone()), elems, clip.mode)
                }
                _ => (None, Vec::new(), MaskMode::Geometry),
            };
            sub_buckets.push((
                key_owned,
                VectorGroupBucket {
                    name: base_name.to_owned(),
                    elements: Vec::new(),
                    vector_effects: Vec::new(),
                    mask_elements,
                    mask_mode,
                },
            ));
        }
        &mut sub_buckets.last_mut().unwrap().1
    }

    fn flush_group_sub_buckets(
        project: &mut Project,
        sub_buckets: Vec<(Option<String>, VectorGroupBucket)>,
        base_name: &str,
        options: &VectorImportOptions,
        report: &mut ImportReport,
        out_buckets: &mut Vec<VectorGroupBucket>,
    ) {
        let non_empty: Vec<VectorGroupBucket> = sub_buckets
            .into_iter()
            .map(|(_, b)| b)
            .filter(|b| !b.elements.is_empty() || !b.mask_elements.is_empty())
            .collect();
        if non_empty.is_empty() {
            return;
        }
        match options.layer_mapping {
            VectorLayerMapping::PreserveGroupsAsLayers
            | VectorLayerMapping::FlattenToSingleLayer => {
                out_buckets.extend(non_empty);
            }
            VectorLayerMapping::KeyframesPerTopGroup
            | VectorLayerMapping::ConvertGroupsToSymbols => {
                if non_empty.len() == 1 {
                    out_buckets.extend(non_empty);
                } else {
                    let mut combined = VectorGroupBucket {
                        name: base_name.to_owned(),
                        elements: Vec::new(),
                        vector_effects: Vec::new(),
                        mask_elements: Vec::new(),
                        mask_mode: MaskMode::Geometry,
                    };
                    for mut sub in non_empty {
                        if !sub.mask_elements.is_empty()
                            && options.mask_handling == VectorMaskHandling::MaskLayers
                        {
                            combined
                                .elements
                                .push(wrap_masked_bucket_as_graphic_instance(project, sub, report));
                        } else {
                            combined.elements.append(&mut sub.elements);
                            combined.vector_effects.append(&mut sub.vector_effects);
                        }
                    }
                    out_buckets.push(combined);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_svg_subtree<'a>(
        project: &mut Project,
        start_node: Node<'a, 'a>,
        start_depth: usize,
        styles: &SvgStyles<'a>,
        embedded_font_faces: &BTreeMap<String, Vec<u8>>,
        start_parent_matrix: [f64; 6],
        start_clip: Option<SvgActiveClip>,
        base_group_name: &str,
        sub_buckets: &mut Vec<(Option<String>, VectorGroupBucket)>,
        next_clip_serial: &mut u64,
        options: &VectorImportOptions,
        gradients: &BTreeMap<String, SvgGradient>,
        clip_paths: &BTreeMap<String, SvgClipDef>,
        masks: &BTreeMap<String, SvgClipDef>,
        filters: &BTreeMap<String, String>,
        source_name: &str,
        report: &mut ImportReport,
    ) {
        let mut worklist = vec![(start_node, start_depth, start_parent_matrix, start_clip)];
        while let Some((node, depth, parent_matrix, parent_clip)) = worklist.pop() {
            let tag = node.tag_name().name();
            if depth > MAX_SVG_SUBTREE_DEPTH {
                report.warning(
                    "svg-nesting-limit-exceeded",
                    format!("{source_name}::{tag}"),
                    format!(
                        "SVG group nesting depth exceeded {MAX_SVG_SUBTREE_DEPTH}; deeper elements were skipped."
                    ),
                );
                continue;
            }
            if matches!(
                tag,
                "defs"
                    | "title"
                    | "desc"
                    | "metadata"
                    | "style"
                    | "clipPath"
                    | "mask"
                    | "filter"
                    | "linearGradient"
                    | "radialGradient"
                    | "meshgradient"
                    | "meshGradient"
            ) {
                continue;
            }
            let node_id = node
                .attribute("id")
                .or_else(|| {
                    node.attribute(("http://www.inkscape.org/namespaces/inkscape", "label"))
                })
                .unwrap_or(tag);
            let loc = format!("{source_name}::{node_id}");

            let local_matrix = node
                .attribute("transform")
                .map(parse_svg_transform)
                .unwrap_or_else(identity_matrix);
            let cumulative_matrix = affine_multiply(parent_matrix, local_matrix);

            // Check filter reference
            if let Some(filter_attr) = styles.value(node, "filter")
                && let Some(fid) = extract_url_id(&filter_attr)
            {
                let desc = filters.get(&fid).map_or("SVG filter", String::as_str);
                report.warning(
                    "svg-filter-approximated",
                    loc.clone(),
                    format!(
                        "SVG filter '#{fid}' ({desc}) was approximated onto display filter specs."
                    ),
                );
            }

            // Check clip-path or mask reference scoped strictly to this node/subtree
            let mut active_clip = parent_clip;
            for (attr_name, def_map, mode) in [
                ("clip-path", clip_paths, MaskMode::Geometry),
                ("mask", masks, MaskMode::Luminance),
            ] {
                if let Some(attr_val) = styles.value(node, attr_name)
                    && let Some(cid) = extract_url_id(&attr_val)
                    && let Some(clip_def) = def_map.get(&cid)
                {
                    let clip_matrix = if clip_def.object_bounds
                        && let Some(local_shape) = shape_node_to_commands(node)
                        && let Ok(Some(b)) = neoflash_core::path_bounds(&local_shape)
                    {
                        affine_multiply(
                            cumulative_matrix,
                            [
                                b.x_max - b.x_min,
                                0.0,
                                0.0,
                                b.y_max - b.y_min,
                                b.x_min,
                                b.y_min,
                            ],
                        )
                    } else {
                        cumulative_matrix
                    };
                    let baked_clip = bake_matrix_into_commands(&clip_def.commands, clip_matrix);
                    let (combined_cmds, combined_rule, combined_mode) =
                        if let Some(prev) = active_clip.take() {
                            let (inter_cmds, inter_rule) = svg_support::intersect_clip_paths(
                                &prev.commands,
                                prev.fill_rule,
                                &baked_clip,
                                clip_def.fill_rule,
                            );
                            let m = if mode == MaskMode::Luminance {
                                MaskMode::Luminance
                            } else {
                                prev.mode
                            };
                            (inter_cmds, inter_rule, m)
                        } else {
                            (baked_clip, clip_def.fill_rule, mode)
                        };
                    *next_clip_serial += 1;
                    active_clip = Some(SvgActiveClip {
                        key: format!("{attr_name}:#{cid}#{}", *next_clip_serial),
                        commands: combined_cmds,
                        fill_rule: combined_rule,
                        mode: combined_mode,
                    });
                    match options.mask_handling {
                        VectorMaskHandling::MaskLayers => {
                            report.diagnostics.push(Diagnostic {
                                severity: Severity::Info,
                                code: "svg-mask-layer-created".to_owned(),
                                location: loc.clone(),
                                message: format!(
                                    "Created Timeline Mask layer from SVG {attr_name} '#{cid}'."
                                ),
                            });
                        }
                        VectorMaskHandling::FlattenClip => {
                            report.warning(
                                "svg-clip-flattened",
                                loc.clone(),
                                format!(
                                    "SVG {attr_name} '#{cid}' was flattened into the target layer."
                                ),
                            );
                        }
                    }
                }
            }

            if tag == "g" || tag == "svg" || tag == "a" {
                let children: Vec<_> = node.children().filter(|c| c.is_element()).collect();
                for child in children.into_iter().rev() {
                    worklist.push((child, depth + 1, cumulative_matrix, active_clip.clone()));
                }
                continue;
            }

            if tag == "text" {
                let text_content: String = node
                    .descendants()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect::<Vec<_>>()
                    .join("");
                let trimmed_text = text_content.trim();
                if trimmed_text.is_empty() {
                    continue;
                }
                let x = node
                    .attribute("x")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let y = node
                    .attribute("y")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(20.0);
                let font_size = styles
                    .value(node, "font-size")
                    .and_then(|v| svg_support::parse_svg_length_px(&v))
                    .unwrap_or(20.0)
                    .max(1.0);
                let font_family = styles
                    .value(node, "font-family")
                    .unwrap_or_else(|| "sans-serif".to_owned());
                let bold = styles.value(node, "font-weight").is_some_and(|w| {
                    let wt = w.trim();
                    wt.eq_ignore_ascii_case("bold")
                        || wt.eq_ignore_ascii_case("bolder")
                        || wt.parse::<u32>().is_ok_and(|n| n >= 600)
                });
                let italic = styles.value(node, "font-style").is_some_and(|s| {
                    matches!(s.trim().to_ascii_lowercase().as_str(), "italic" | "oblique")
                });
                let text_anchor = styles.value(node, "text-anchor").unwrap_or_default();
                let opacity = styles
                    .value(node, "opacity")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0);
                let fill_color = styles
                    .value(node, "fill")
                    .and_then(|c| parse_svg_color(&c, opacity))
                    .unwrap_or([0, 0, 0, 255]);

                let outlined_opt = if options.text_handling == VectorTextHandling::ConvertToPaths {
                    let res = svg_support::try_svg_text_to_outline_commands(
                        project,
                        embedded_font_faces,
                        trimmed_text,
                        x,
                        y,
                        &font_family,
                        font_size,
                        bold,
                        italic,
                        &text_anchor,
                    );
                    if res.is_none() {
                        report.warning(
                            "svg-text-outline-font-unavailable",
                            loc.clone(),
                            format!(
                                "No font with vector glyph outlines matched '{font_family}' for SVG <text> '{trimmed_text}'; preserved editable text."
                            ),
                        );
                    }
                    res
                } else {
                    None
                };

                if let Some(raw_cmds) = outlined_opt {
                    report.warning(
                        "svg-text-converted-to-paths",
                        loc,
                        format!(
                            "Converted SVG <text> '{trimmed_text}' into editable vector paths."
                        ),
                    );
                    let mut final_fill_rule = FillRule::NonZero;
                    let (final_cmds, elem_transform) = if options.mask_handling
                        == VectorMaskHandling::FlattenClip
                        && let Some(ref clip) = active_clip
                    {
                        let stage_cmds = bake_matrix_into_commands(&raw_cmds, cumulative_matrix);
                        let (clipped, rule) = svg_support::clip_fill_commands(
                            &stage_cmds,
                            FillRule::NonZero,
                            &clip.commands,
                            clip.fill_rule,
                        );
                        final_fill_rule = rule;
                        (clipped, Transform::default())
                    } else {
                        match options.transform_handling {
                            VectorTransformHandling::BakeTransformsIntoPaths => (
                                bake_matrix_into_commands(&raw_cmds, cumulative_matrix),
                                Transform::default(),
                            ),
                            VectorTransformHandling::KeepElementTransforms => {
                                if let Some(tf) = Transform::from_matrix(cumulative_matrix) {
                                    (raw_cmds, tf)
                                } else {
                                    (
                                        bake_matrix_into_commands(&raw_cmds, cumulative_matrix),
                                        Transform::default(),
                                    )
                                }
                            }
                        }
                    };
                    if !final_cmds.is_empty() && validate_path_commands(&final_cmds).is_ok() {
                        let bucket = target_sub_bucket(
                            sub_buckets,
                            base_group_name,
                            active_clip.as_ref(),
                            options.mask_handling,
                        );
                        bucket.elements.push(Element {
                            id: new_id("element"),
                            name: node_id.to_owned(),
                            transform: elem_transform,
                            kind: ElementKind::Path {
                                commands: final_cmds,
                                fill_rule: final_fill_rule,
                                fill: fill_color,
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            },
                            ..Element::default()
                        });
                        report.statistics.elements += 1;
                    }
                } else {
                    let (tx, ty) = transform_point(cumulative_matrix, x, y);
                    let scaled_font_size =
                        (font_size * ctm_stroke_scale(cumulative_matrix)).max(1.0);
                    let text_elem = Element {
                        id: new_id("element"),
                        name: node_id.to_owned(),
                        transform: Transform {
                            x: tx,
                            y: ty,
                            ..Transform::default()
                        },
                        kind: ElementKind::Text {
                            text: trimmed_text.to_owned(),
                            font_family,
                            font_size: scaled_font_size,
                            color: fill_color,
                        },
                        ..Element::default()
                    };
                    if options.mask_handling == VectorMaskHandling::FlattenClip
                        && let Some(ref clip) = active_clip
                    {
                        if !clip.commands.is_empty() {
                            let wrapped = wrap_masked_bucket_as_graphic_instance(
                                project,
                                VectorGroupBucket {
                                    name: node_id.to_owned(),
                                    elements: vec![text_elem],
                                    vector_effects: Vec::new(),
                                    mask_elements: vec![Element {
                                        id: new_id("element"),
                                        name: format!("{node_id} Mask"),
                                        transform: Transform::default(),
                                        kind: ElementKind::Path {
                                            commands: clip.commands.clone(),
                                            fill_rule: clip.fill_rule,
                                            fill: [255, 255, 255, 255],
                                            stroke: [0, 0, 0, 0],
                                            stroke_width: 0.0,
                                        },
                                        ..Element::default()
                                    }],
                                    mask_mode: clip.mode,
                                },
                                report,
                            );
                            let bucket = target_sub_bucket(
                                sub_buckets,
                                base_group_name,
                                None,
                                options.mask_handling,
                            );
                            bucket.elements.push(wrapped);
                        }
                    } else {
                        let bucket = target_sub_bucket(
                            sub_buckets,
                            base_group_name,
                            active_clip.as_ref(),
                            options.mask_handling,
                        );
                        bucket.elements.push(text_elem);
                        report.statistics.elements += 1;
                    }
                }
                continue;
            }

            if let Some(raw_cmds) = shape_node_to_commands(node) {
                let opacity = styles
                    .value(node, "opacity")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0);
                let fill_opacity = styles
                    .value(node, "fill-opacity")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0)
                    * opacity;
                let stroke_opacity = styles
                    .value(node, "stroke-opacity")
                    .and_then(|v| v.parse::<f64>().ok())
                    .unwrap_or(1.0)
                    * opacity;

                let flatten_clip_active = options.mask_handling == VectorMaskHandling::FlattenClip
                    && active_clip.is_some();
                let bake_into_stage = flatten_clip_active
                    || options.transform_handling
                        == VectorTransformHandling::BakeTransformsIntoPaths
                    || Transform::from_matrix(cumulative_matrix).is_none();

                let grad_outer = if bake_into_stage {
                    cumulative_matrix
                } else {
                    identity_matrix()
                };
                let fill_raw = styles.value(node, "fill");
                let fill_grad_def = fill_raw
                    .as_deref()
                    .and_then(extract_url_id)
                    .and_then(|id| gradients.get(&id).map(|g| (id, g)));
                let fill_resolved = fill_grad_def.as_ref().and_then(|(_, gradient)| {
                    gradient.resolve(&raw_cmds, grad_outer, fill_opacity)
                });
                let mut fill_mesh = None;
                let fill_grad = match fill_resolved {
                    Some(SvgResolvedPaint::Gradient(g)) => Some(g),
                    Some(SvgResolvedPaint::Mesh(m)) => {
                        fill_mesh = Some(m);
                        None
                    }
                    None => None,
                };
                let fill_color = if let Some(ref m) = fill_mesh {
                    m.representative_color()
                } else {
                    match (&fill_raw, &fill_grad_def, &fill_grad) {
                        (_, Some((gid, gradient)), None) => {
                            report.warning(
                                "svg-gradient-approximated",
                                loc.clone(),
                                format!(
                                    "SVG fill gradient '#{gid}' has a degenerate vector, transform, or 1D bounding box and was approximated with its final stop color."
                                ),
                            );
                            gradient.fallback_solid_color(fill_opacity)
                        }
                        (Some(f), None, None) => {
                            parse_svg_color(f, fill_opacity).unwrap_or([0, 0, 0, 255])
                        }
                        (None, _, _) => [
                            0,
                            0,
                            0,
                            (fill_opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                        ],
                        _ => [0, 0, 0, 255],
                    }
                };

                let stroke_raw = styles.value(node, "stroke");
                let stroke_grad_def = stroke_raw
                    .as_deref()
                    .and_then(extract_url_id)
                    .and_then(|id| gradients.get(&id).map(|g| (id, g)));
                let stroke_grad = stroke_grad_def
                    .as_ref()
                    .and_then(|(_, gradient)| {
                        gradient.resolve(&raw_cmds, grad_outer, stroke_opacity)
                    })
                    .and_then(|res| match res {
                        SvgResolvedPaint::Gradient(g) => Some(g),
                        SvgResolvedPaint::Mesh(_) => None,
                    });
                let stroke_color = match (&stroke_raw, &stroke_grad_def, &stroke_grad) {
                    (_, Some((gid, gradient)), None) => {
                        report.warning(
                            "svg-gradient-approximated",
                            loc.clone(),
                            format!(
                                "SVG stroke gradient '#{gid}' has a degenerate vector, transform, or 1D bounding box and was approximated with its final stop color."
                            ),
                        );
                        gradient.fallback_solid_color(stroke_opacity)
                    }
                    (_, Some((_, gradient)), Some(_)) => {
                        gradient.fallback_solid_color(stroke_opacity)
                    }
                    (Some(s), None, None) => {
                        parse_svg_color(s, stroke_opacity).unwrap_or([0, 0, 0, 0])
                    }
                    _ => [0, 0, 0, 0],
                };
                let base_stroke_width = styles
                    .value(node, "stroke-width")
                    .and_then(|v| svg_support::parse_svg_length_px(&v))
                    .unwrap_or(if stroke_color[3] > 0 || stroke_grad.is_some() {
                        1.0
                    } else {
                        0.0
                    });
                let stroke_width = if bake_into_stage {
                    base_stroke_width * ctm_stroke_scale(cumulative_matrix)
                } else {
                    base_stroke_width
                };
                let fill_rule = match styles.value(node, "fill-rule").as_deref() {
                    Some("evenodd") => FillRule::EvenOdd,
                    _ => FillRule::NonZero,
                };

                let mut filters_vec = Vec::new();
                if let Some(filter_attr) = styles.value(node, "filter")
                    && extract_url_id(&filter_attr).is_some()
                {
                    filters_vec.push(FilterSpec::Blur {
                        blur_x: 4.0,
                        blur_y: 4.0,
                        quality: 1,
                    });
                }

                if flatten_clip_active && let Some(ref clip) = active_clip {
                    let stage_cmds = bake_matrix_into_commands(&raw_cmds, cumulative_matrix);
                    let has_fill = fill_color[3] > 0 || fill_grad.is_some() || fill_mesh.is_some();
                    let has_stroke =
                        (stroke_color[3] > 0 || stroke_grad.is_some()) && stroke_width > 0.0;
                    if has_fill {
                        let (clipped_fill, clipped_rule) = svg_support::clip_fill_commands(
                            &stage_cmds,
                            fill_rule,
                            &clip.commands,
                            clip.fill_rule,
                        );
                        if !clipped_fill.is_empty() && validate_path_commands(&clipped_fill).is_ok()
                        {
                            let kind = if fill_grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: clipped_fill,
                                    fill_rule: clipped_rule,
                                    fill: [0, 0, 0, 0],
                                    stroke: [0, 0, 0, 0],
                                    fill_gradient: fill_grad.clone(),
                                    stroke_gradient: None,
                                    stroke_width: 0.0,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: clipped_fill,
                                    fill_rule: clipped_rule,
                                    fill: fill_color,
                                    stroke: [0, 0, 0, 0],
                                    stroke_width: 0.0,
                                }
                            };
                            let el_id = new_id("element");
                            let bucket = target_sub_bucket(
                                sub_buckets,
                                base_group_name,
                                None,
                                options.mask_handling,
                            );
                            if let Some(mesh) = fill_mesh {
                                bucket
                                    .vector_effects
                                    .push(neoflash_core::ElementVectorEffects {
                                        element_id: el_id.clone(),
                                        vector_mesh: Some(mesh),
                                        ..Default::default()
                                    });
                            }
                            bucket.elements.push(Element {
                                id: el_id,
                                name: node_id.to_owned(),
                                transform: Transform::default(),
                                kind,
                                filters: filters_vec.clone(),
                                ..Element::default()
                            });
                            report.statistics.elements += 1;
                        }
                    }
                    if has_stroke {
                        let clipped_stroke = svg_support::clip_stroke_commands(
                            &stage_cmds,
                            &clip.commands,
                            clip.fill_rule,
                        );
                        if !clipped_stroke.is_empty()
                            && validate_path_commands(&clipped_stroke).is_ok()
                        {
                            let kind = if stroke_grad.is_some() {
                                ElementKind::PaintedPath {
                                    commands: clipped_stroke,
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: [0, 0, 0, 0],
                                    fill_gradient: None,
                                    stroke_gradient: stroke_grad,
                                    stroke_width,
                                }
                            } else {
                                ElementKind::Path {
                                    commands: clipped_stroke,
                                    fill_rule: FillRule::NonZero,
                                    fill: [0, 0, 0, 0],
                                    stroke: stroke_color,
                                    stroke_width,
                                }
                            };
                            let bucket = target_sub_bucket(
                                sub_buckets,
                                base_group_name,
                                None,
                                options.mask_handling,
                            );
                            bucket.elements.push(Element {
                                id: new_id("element"),
                                name: if has_fill {
                                    format!("{node_id} Stroke")
                                } else {
                                    node_id.to_owned()
                                },
                                transform: Transform::default(),
                                kind,
                                filters: filters_vec,
                                ..Element::default()
                            });
                            report.statistics.elements += 1;
                        }
                    }
                    continue;
                }

                let (final_cmds, elem_transform) = if bake_into_stage {
                    (
                        bake_matrix_into_commands(&raw_cmds, cumulative_matrix),
                        Transform::default(),
                    )
                } else {
                    (
                        raw_cmds,
                        Transform::from_matrix(cumulative_matrix).unwrap_or_default(),
                    )
                };

                if validate_path_commands(&final_cmds).is_ok() {
                    let kind = if fill_grad.is_some() || stroke_grad.is_some() {
                        ElementKind::PaintedPath {
                            commands: final_cmds,
                            fill_rule,
                            fill: if fill_grad.is_some() {
                                [0, 0, 0, 0]
                            } else {
                                fill_color
                            },
                            stroke: if stroke_grad.is_some() {
                                [0, 0, 0, 0]
                            } else {
                                stroke_color
                            },
                            fill_gradient: fill_grad,
                            stroke_gradient: stroke_grad,
                            stroke_width,
                        }
                    } else {
                        ElementKind::Path {
                            commands: final_cmds,
                            fill_rule,
                            fill: fill_color,
                            stroke: stroke_color,
                            stroke_width,
                        }
                    };
                    let el_id = new_id("element");
                    let bucket = target_sub_bucket(
                        sub_buckets,
                        base_group_name,
                        active_clip.as_ref(),
                        options.mask_handling,
                    );
                    if let Some(mesh) = fill_mesh {
                        bucket
                            .vector_effects
                            .push(neoflash_core::ElementVectorEffects {
                                element_id: el_id.clone(),
                                vector_mesh: Some(mesh),
                                ..Default::default()
                            });
                    }
                    bucket.elements.push(Element {
                        id: el_id,
                        name: node_id.to_owned(),
                        transform: elem_transform,
                        kind,
                        filters: filters_vec,
                        ..Element::default()
                    });
                    report.statistics.elements += 1;
                }
                continue;
            }

            // Unsupported SVG element: emit location-aware fidelity warning, never silently ignore!
            report.warning(
                "svg-unsupported-element",
                loc,
                format!("SVG element <{tag}> is not directly representable as vector artwork and was recorded in the fidelity report."),
            );
        }
    }

    let root_transform_matrix = root
        .attribute("transform")
        .map(parse_svg_transform)
        .unwrap_or_else(identity_matrix);
    let root_matrix = affine_multiply(root_transform_matrix, viewbox_matrix);

    let mut root_clip: Option<SvgActiveClip> = None;
    for (attr_name, def_map, mode) in [
        ("clip-path", &clip_paths, MaskMode::Geometry),
        ("mask", &masks, MaskMode::Luminance),
    ] {
        if let Some(attr_val) = styles.value(root, attr_name)
            && let Some(cid) = extract_url_id(&attr_val)
            && let Some(clip_def) = def_map.get(&cid)
        {
            let baked_clip = bake_matrix_into_commands(&clip_def.commands, root_matrix);
            let (combined_cmds, combined_rule, combined_mode) = if let Some(prev) = root_clip.take()
            {
                let (inter_cmds, inter_rule) = svg_support::intersect_clip_paths(
                    &prev.commands,
                    prev.fill_rule,
                    &baked_clip,
                    clip_def.fill_rule,
                );
                (
                    inter_cmds,
                    inter_rule,
                    if mode == MaskMode::Luminance {
                        MaskMode::Luminance
                    } else {
                        prev.mode
                    },
                )
            } else {
                (baked_clip, clip_def.fill_rule, mode)
            };
            next_clip_serial += 1;
            root_clip = Some(SvgActiveClip {
                key: format!("{attr_name}:#{cid}#{next_clip_serial}"),
                commands: combined_cmds,
                fill_rule: combined_rule,
                mode: combined_mode,
            });
            match options.mask_handling {
                VectorMaskHandling::MaskLayers => {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Info,
                        code: "svg-mask-layer-created".to_owned(),
                        location: format!("{source_name}::svg"),
                        message: format!(
                            "Created Timeline Mask layer from SVG {attr_name} '#{cid}'."
                        ),
                    });
                }
                VectorMaskHandling::FlattenClip => {
                    report.warning(
                        "svg-clip-flattened",
                        format!("{source_name}::svg"),
                        format!("SVG {attr_name} '#{cid}' was flattened into the target layer."),
                    );
                }
            }
        }
    }

    let loose_base_name = format!("{source_name} Artwork");
    for child in root.children().filter(|c| c.is_element()) {
        let tag = child.tag_name().name();
        if matches!(
            tag,
            "defs"
                | "title"
                | "desc"
                | "metadata"
                | "style"
                | "clipPath"
                | "mask"
                | "filter"
                | "linearGradient"
                | "radialGradient"
                | "meshgradient"
                | "meshGradient"
        ) {
            continue;
        }
        if tag == "g" {
            if !loose_sub_buckets.is_empty() {
                flush_group_sub_buckets(
                    project,
                    std::mem::take(&mut loose_sub_buckets),
                    &loose_base_name,
                    options,
                    &mut report,
                    &mut buckets,
                );
            }
            let group_name = child
                .attribute("id")
                .or_else(|| {
                    child.attribute(("http://www.inkscape.org/namespaces/inkscape", "label"))
                })
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Group {}", buckets.len() + 1));
            let mut group_sub_buckets = Vec::new();
            collect_svg_subtree(
                project,
                child,
                0,
                &styles,
                &embedded_font_faces,
                root_matrix,
                root_clip.clone(),
                &group_name,
                &mut group_sub_buckets,
                &mut next_clip_serial,
                options,
                &gradients,
                &clip_paths,
                &masks,
                &filters,
                source_name,
                &mut report,
            );
            flush_group_sub_buckets(
                project,
                group_sub_buckets,
                &group_name,
                options,
                &mut report,
                &mut buckets,
            );
        } else {
            collect_svg_subtree(
                project,
                child,
                0,
                &styles,
                &embedded_font_faces,
                root_matrix,
                root_clip.clone(),
                &loose_base_name,
                &mut loose_sub_buckets,
                &mut next_clip_serial,
                options,
                &gradients,
                &clip_paths,
                &masks,
                &filters,
                source_name,
                &mut report,
            );
        }
    }

    if !loose_sub_buckets.is_empty() {
        flush_group_sub_buckets(
            project,
            loose_sub_buckets,
            &loose_base_name,
            options,
            &mut report,
            &mut buckets,
        );
    }

    assemble_vector_buckets(project, buckets, source_name, options, &mut report);
    report.can_import = true;
    Ok(report)
}

/// Import an SVG string into a fresh [`Project`] with explicit [`VectorImportOptions`].
pub fn import_svg_with_options(
    svg_text: &str,
    source_name: &str,
    options: &VectorImportOptions,
) -> Result<(Project, ImportReport), ImportError> {
    let mut project = Project::blank();
    if !source_name.trim().is_empty() {
        project.name = source_name.trim().to_owned();
    }
    let report = import_svg_into_project(&mut project, svg_text, source_name, options)?;
    Ok((project, report))
}

fn extract_pdf_streams(bytes: &[u8]) -> Vec<String> {
    let mut streams = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let Some(rel) = bytes[pos..].windows(6).position(|w| w == b"stream") else {
            break;
        };
        let mut data_start = pos + rel + 6;
        if data_start < bytes.len() && bytes[data_start] == b'\r' {
            data_start += 1;
        }
        if data_start < bytes.len() && bytes[data_start] == b'\n' {
            data_start += 1;
        }
        let Some(end_rel) = bytes[data_start..]
            .windows(9)
            .position(|w| w == b"endstream")
        else {
            break;
        };
        let raw_stream = &bytes[data_start..data_start + end_rel];
        // Called only for the bounded uncompressed legacy snippet form.
        streams.push(pdf::pdf_bytes_to_latin1_string(raw_stream));
        pos = data_start + end_rel + 9;
    }
    if streams.is_empty() {
        streams.push(pdf::pdf_bytes_to_latin1_string(bytes));
    }
    streams
}

fn parse_pdf_media_box(text: &str) -> Option<(u32, u32)> {
    for key in ["/MediaBox", "/CropBox"] {
        if let Some(idx) = text.find(key) {
            let after = &text[idx + key.len()..];
            if let Some(open) = after.find('[')
                && let Some(close) = after[open + 1..].find(']')
            {
                let nums: Vec<f64> = after[open + 1..open + 1 + close]
                    .split_whitespace()
                    .filter_map(|s| s.parse::<f64>().ok())
                    .collect();
                if nums.len() == 4 {
                    let w = (nums[2] - nums[0]).abs().round() as u32;
                    let h = (nums[3] - nums[1]).abs().round() as u32;
                    if w > 0 && h > 0 {
                        return Some((w.clamp(1, 65535), h.clamp(1, 65535)));
                    }
                }
            }
        }
    }
    None
}

/// Import a PDF or Adobe Illustrator (`.ai` / `.pdf`) vector document into an existing [`Project`].
///
/// Parses PDF/AI vector content stream operators (`m`, `l`, `c`, `v`, `y`, `re`, `h`, `S`, `s`,
/// `f`, `F`, `f*`, `B`, `B*`, `b`, `W`, `W*`, `n`, `q`, `Q`, `cm`, `w`, `rg`, `RG`, `g`, `G`,
/// `BT`/`ET`/`Tf`/`Td`/`TD`/`Tm`/`Tj`/`TJ`, and `BDC`/`EMC` optional content layer groups).
pub fn import_pdf_ai_into_project(
    project: &mut Project,
    bytes: &[u8],
    source_name: &str,
    options: &VectorImportOptions,
) -> Result<ImportReport, ImportError> {
    pdf_interp::import_pdf_ai_with_bounds(project, bytes, source_name, options, 128 * 1024 * 1024)
        .map(|(report, _)| report)
}

/// Import a PDF or Adobe Illustrator (`.pdf` / `.ai`) byte buffer into a fresh [`Project`].
pub fn import_pdf_ai_with_options(
    bytes: &[u8],
    source_name: &str,
    options: &VectorImportOptions,
) -> Result<(Project, ImportReport), ImportError> {
    let mut project = Project::blank();
    if !source_name.trim().is_empty() {
        project.name = source_name.trim().to_owned();
    }
    let report = import_pdf_ai_into_project(&mut project, bytes, source_name, options)?;
    Ok((project, report))
}

/// Auto-detect SVG vs PDF/AI vector content and import with [`VectorImportOptions`].
pub fn import_vector_bytes_with_options(
    bytes: &[u8],
    source_name: &str,
    options: &VectorImportOptions,
) -> Result<(Project, ImportReport), ImportError> {
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    if bytes.starts_with(eps::MAGIC) || prefix.contains("%PDF-") || prefix.contains("%!PS-Adobe") {
        import_pdf_ai_with_options(bytes, source_name, options)
    } else {
        let text = std::str::from_utf8(bytes)
            .map_err(|_| ImportError::Container("SVG file must be valid UTF-8".into()))?;
        import_svg_with_options(text, source_name, options)
    }
}

#[cfg(test)]
mod tests;
