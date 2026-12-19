//! Photoshop shape layers can contain a complete set of raster channels as well
//! as an editable vector mask, fill and stroke. Keep the channels for masks or
//! unsupported paint, but prefer the native path when we can reconstruct it.

use super::{
    PsdDescriptor, PsdDescriptorValue, PsdGradientFillData, PsdLayerRecord,
    descriptor_color_to_rgb24, parse_descriptor_body, parse_gdfl_block, parse_vmsk_block,
};
use neoflash_core::{Color, FillRule, PathCommand};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PsdVectorStroke {
    pub color: Color,
    pub width: f64,
    pub(super) approximation: Option<&'static str>,
}

impl PsdLayerRecord {
    pub(super) fn has_editable_vector_shape(&self) -> bool {
        self.vector_mask_paths.is_some()
            && (self.solid_fill_color.is_some() || self.gradient_fill.is_some())
            && !self.has_layer_mask
            && !self.is_smart_object
            && self.text_data.is_none()
            && self.vector_stroke.approximation.is_none()
    }
}

/// The low-level mask reader recovers complete knots from damaged files. When
/// Photoshop saved a layer cache, a partial contour must not replace its pixels.
pub(super) fn parse_shape_mask(
    block: &[u8],
    width: u32,
    height: u32,
    has_cache: bool,
) -> Option<(Vec<PathCommand>, FillRule)> {
    let (commands, mut rule) = parse_vmsk_block(block, width, height)?;
    let (records, padding) = block[8..].as_chunks::<26>();
    let mut remaining = 0;
    let mut closed = false;
    let mut paths = 0;
    let mut compound_op = None;
    for record in records {
        let selector = u16::from_be_bytes([record[0], record[1]]);
        match selector {
            0 | 3 => {
                let count = u16::from_be_bytes([record[2], record[3]]);
                if has_cache && (remaining != 0 || count < 2) {
                    return None;
                }
                remaining = count;
                closed = selector == 0;
                let op = i16::from_be_bytes([record[4], record[5]]);
                if paths > 0 {
                    // XOR is even-odd. A merge (-1) keeps the original winding.
                    // Subtraction, intersection and mixed component operations
                    // cannot in general be expressed with a single fill rule.
                    if has_cache
                        && (!matches!(op, -1..=1) || compound_op.is_some_and(|prev| prev != op))
                    {
                        return None;
                    }
                    compound_op = Some(op);
                } else if has_cache && !matches!(op, -1..=1 | 3) {
                    return None;
                }
                paths += 1;
            }
            1 | 2 | 4 | 5 => {
                if has_cache && (remaining == 0 || closed != (selector <= 2)) {
                    return None;
                }
                remaining = remaining.saturating_sub(1);
            }
            _ => {}
        }
    }
    if has_cache && (remaining != 0 || paths == 0 || padding.len() > 3) {
        return None;
    }
    if compound_op == Some(0) {
        rule = FillRule::EvenOdd;
    }
    Some((commands, rule))
}

fn descriptor(block: &[u8]) -> Option<PsdDescriptor> {
    let payload = block.strip_prefix(&16_u32.to_be_bytes())?;
    parse_descriptor_body(payload, &mut 0, 0)
}

fn solid_color(content: &PsdDescriptor) -> Option<Color> {
    let color = content.object("Clr ")?;
    // Avoid turning an unknown or empty color space into a black shape.
    color.number_any(&[
        "Rd  ", "Grn ", "Bl  ", "Cyn ", "H   ", "Gry ", "Bk  ", "Lmnc",
    ])?;
    let [_, r, g, b] = descriptor_color_to_rgb24(color, 0).to_be_bytes();
    Some([r, g, b, 255])
}

pub(super) fn parse_fill(
    key: &[u8; 4],
    block: &[u8],
    solid: &mut Option<Color>,
    gradient: &mut Option<PsdGradientFillData>,
) {
    // Shape layers with a stroke store the fill under vscg, prefixed with its
    // four-byte paint type. The following descriptor is the same as SoCo/GdFl.
    let (key, block) = if key == b"vscg" {
        let Some(parts) = block.split_first_chunk::<4>() else {
            return;
        };
        parts
    } else {
        (key, block)
    };
    match key {
        b"SoCo" => {
            if let Some(color) = descriptor(block).as_ref().and_then(solid_color) {
                *solid = Some(color);
            }
        }
        b"GdFl" => {
            if let Some(fill) = parse_gdfl_block(block) {
                *gradient = Some(fill);
            }
        }
        _ => {}
    }
}

fn line_width(style: &PsdDescriptor) -> Option<f64> {
    let key = "strokeStyleLineWidth";
    let width = match style.get(key) {
        None => 1.0,
        Some(PsdDescriptorValue::UnitFloat { unit, value }) => match unit {
            b"#Pxl" => *value,
            b"#Pnt" => *value * style.number("strokeStyleResolution").unwrap_or(72.0) / 72.0,
            _ => return None,
        },
        _ => style.number(key)?,
    };
    (0.0..=1e9).contains(&width).then_some(width)
}

pub(super) fn parse_stroke(
    block: &[u8],
    solid: &mut Option<Color>,
    gradient: &mut Option<PsdGradientFillData>,
) -> PsdVectorStroke {
    let unsupported = PsdVectorStroke {
        approximation: Some("PSD vector stroke has an unsupported paint, width or descriptor."),
        ..PsdVectorStroke::default()
    };
    let Some(style) = descriptor(block) else {
        return unsupported;
    };
    // vstk and vscg can occur in either order. Only decide whether to use the
    // fill after all the layer's tagged blocks have been read.
    if !style.bool_or("fillEnabled", true) {
        *solid = Some([0; 4]);
        *gradient = None;
    }
    if !style.bool_or("strokeEnabled", false) {
        return PsdVectorStroke::default();
    }
    let Some(width) = line_width(&style) else {
        return unsupported;
    };
    let Some(mut color) = style.object("strokeStyleContent").and_then(solid_color) else {
        return unsupported;
    };
    let opacity = style.number("strokeStyleOpacity").unwrap_or(100.0);
    color[3] = (opacity.clamp(0.0, 100.0) * 255.0 / 100.0).round() as u8;
    let dashed = matches!(
        style.get("strokeStyleLineDashSet"),
        Some(PsdDescriptorValue::List(dashes)) if !dashes.is_empty()
    );
    let centered = matches!(
        style.enum_value("strokeStyleLineAlignment"),
        None | Some("strokeStyleAlignCenter")
    );
    let normal = matches!(
        style.enum_value("strokeStyleBlendMode"),
        None | Some("Nrml" | "normal")
    );
    PsdVectorStroke {
        color,
        width,
        approximation: (dashed || !centered || !normal).then_some(
            "PSD dashed, inside/outside or blended vector stroke cannot be represented by a centered solid line.",
        ),
    }
}
