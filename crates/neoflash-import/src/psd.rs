//! Layered Adobe Photoshop (`.psd` / `.psb`) binary parser and timeline/symbol/keyframe importer (`T-115`, `T-418`).
//!
//! Decodes PSD v1 and PSB v2 headers, layer records, Pascal and `luni` Unicode layer names,
//! `lsct` folder hierarchies, blend modes, opacity, visibility flags, clipping mask chains,
//! `TySh` text descriptors, `lfx2`/`lmfx`/`lrFX` editable Layer Styles (`FilterSpec` & `ColorTransform`),
//! `vmsk`/`vsms` shape paths with `SoCo`/`GdFl`/`vscg` fills and `vstk` strokes, raw (`0`) and PackBits RLE (`1`) channel image planes,
//! and merged composite image data.

pub mod layer_styles;
mod raster;
mod text;
mod vector;
pub use layer_styles::{
    PsdDescriptor, PsdDescriptorValue, PsdGradientFillData, PsdGradientFillKind,
    PsdGradientOffsetAxis, PsdParsedLayerEffects, convert_lfx2_descriptor,
    descriptor_color_to_rgb24, extract_psd_global_lighting_angle, parse_descriptor_body,
    parse_gdfl_block, parse_legacy_lrfx_block, parse_versioned_effects_descriptor,
    parse_vmsk_block, photoshop_light_to_flash_angle,
};
pub use vector::PsdVectorStroke;

use crate::{ImportError, ImportFormat, ImportReport, Statistics};
use neoflash_core::{
    BlendMode, Color, ColorTransform, Element, ElementKind, ElementVectorEffects, FillRule,
    FilterSpec, IDENTITY_COLOR_MATRIX, InstancePlayback, Keyframe, Layer, LayerProperties,
    LayerRole, MAX_BITMAP_DIMENSION, MAX_OBJECT_FILTERS, MaskMode, PathCommand, Project,
    RectangleOptions, ResourceUnit, Symbol, SymbolKind, Timeline, Transform, adjust_color_matrix,
    new_id, path_bounds, rectangle_path_commands,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};

/// Maximum aggregate allocation for decoded PSD channel planes and retained
/// RGBA buffers. Compressed source bytes and the final encoded project
/// resources have their own independent document limits.
const MAX_PSD_DECODE_BYTES: usize = 128 * 1024 * 1024;
pub(crate) const MAX_PSD_FILE_BYTES: usize = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PsdDecodePlan {
    All,
    Automatic,
    CompositeOnly,
    LayersWithCompositeFallback,
}

#[derive(Debug, Default)]
struct PsdDecodeReport {
    composite_budget_skipped: bool,
    used_merged_appearance: bool,
}

/// How PSD layers are mapped into the NeoFlash document structure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PsdLayerMapping {
    /// Prefer individual editable layers. Use a saved composition for documents without usable layer data.
    #[default]
    Automatic,
    /// Each PSD layer or folder group becomes a NeoFlash `Layer` on the target timeline.
    TimelineLayers,
    /// Each PSD visual layer is wrapped in its own `SymbolKind::MovieClip` symbol and placed on its layer.
    MovieClipSymbols,
    /// Each PSD visual layer becomes a sequential `Keyframe` on a single timeline layer.
    Keyframes,
    /// Ignore individual layers and import the merged PSD composite image onto a single layer.
    FlattenComposite,
}

/// How PSD `TySh` text layers are converted during import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PsdTextHandling {
    /// Convert Photoshop type layers into editable plain or formatted text.
    #[default]
    EditableText,
    /// Convert `TySh` text layers into editable vector `ElementKind::Path` glyph contours.
    VectorOutlines,
    /// Keep the rasterized pixel channels of the PSD text layer as a `Bitmap`.
    RasterizeLayer,
}

/// Options controlling layered PSD import (`T-115`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PsdImportOptions {
    pub layer_mapping: PsdLayerMapping,
    pub text_handling: PsdTextHandling,
    /// Import invisible PSD layers (`visible = false` in NeoFlash) when `true`; skip them when `false`.
    pub import_hidden_layers: bool,
    /// Map PSD blend mode keys to NeoFlash `BlendMode`s (emitting a warning when approximated).
    pub preserve_blend_modes: bool,
    /// Map PSD clipping masks (`clipping == 1`) to a `LayerRole::Mask` (`MaskMode::Alpha`) base
    /// layer and masked target layers.
    pub preserve_clipping_masks: bool,
    /// Resize the destination `Project` width and height to match the PSD canvas dimensions.
    pub resize_stage_to_canvas: bool,
}

impl Default for PsdImportOptions {
    fn default() -> Self {
        Self {
            layer_mapping: PsdLayerMapping::Automatic,
            text_handling: PsdTextHandling::EditableText,
            import_hidden_layers: true,
            preserve_blend_modes: true,
            preserve_clipping_masks: true,
            resize_stage_to_canvas: true,
        }
    }
}

/// Parsed PSD/PSB file header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PsdHeader {
    pub version: u16,
    pub channels: u16,
    pub height: u32,
    pub width: u32,
    pub depth: u16,
    pub color_mode: u16,
}

/// Extracted `TySh` text layer metadata.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PsdTextLayerData {
    pub text: String,
    pub font_family: String,
    pub font_size: f64,
    pub color: Color,
    pub transform: [f64; 6],
    /// Native formatting, including any distinct UTF-16 character runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<neoflash_core::TextFormat>,
    /// Local paragraph text bounds [left, top, right, bottom]. Point text has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub box_bounds: Option<[f64; 4]>,
}

/// Section divider (`lsct` / `lsdk`) kind for PSD layer groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PsdSectionDivider {
    #[default]
    Normal,
    OpenFolder,
    ClosedFolder,
    BoundingSectionEnd,
}

/// Parsed metadata and reconstructed RGBA8 pixels for one PSD layer record.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PsdLayerRecord {
    pub name: String,
    pub top: i32,
    pub left: i32,
    pub bottom: i32,
    pub right: i32,
    pub blend_key: String,
    pub opacity: u8,
    pub clipping: bool,
    pub visible: bool,
    pub section_divider: PsdSectionDivider,
    pub text_data: Option<PsdTextLayerData>,
    pub has_vector_mask: bool,
    pub has_layer_mask: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(skip)]
    mask_info: Option<raster::MaskInfo>,
    #[serde(skip)]
    channel_start: usize,
    pub is_adjustment_layer: Option<String>,
    pub is_smart_object: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FilterSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_overlay_tint: Option<ColorTransform>,
    #[serde(skip)]
    pub folder_color_overlay_filter: Option<FilterSpec>,
    #[serde(skip)]
    pub effects_approximations: Vec<String>,
    #[serde(skip)]
    pub solid_fill_color: Option<Color>,
    #[serde(skip)]
    pub gradient_fill: Option<PsdGradientFillData>,
    #[serde(skip)]
    pub vector_mask_paths: Option<(Vec<PathCommand>, FillRule)>,
    #[serde(skip)]
    pub vector_stroke: PsdVectorStroke,
    #[serde(skip)]
    pub adjustment: Option<PsdAdjustmentOp>,
    #[serde(skip)]
    pub has_unsupported_adjustment: bool,
    #[serde(skip)]
    pub channels_meta: Vec<(i16, usize)>,
    #[serde(skip)]
    pub rgba_pixels: Option<Vec<u8>>,
}

impl PsdLayerRecord {
    pub fn width(&self) -> u32 {
        (i64::from(self.right) - i64::from(self.left)).clamp(0, i64::from(u32::MAX)) as u32
    }

    pub fn height(&self) -> u32 {
        (i64::from(self.bottom) - i64::from(self.top)).clamp(0, i64::from(u32::MAX)) as u32
    }
}

/// Parsed PSD header, layer records, and optional merged composite RGBA pixels.
pub type ParsedPsdDocument = (PsdHeader, Vec<PsdLayerRecord>, Option<Vec<u8>>);
type ParsedPsdDocumentWithReport = (
    PsdHeader,
    Vec<PsdLayerRecord>,
    Option<Vec<u8>>,
    PsdDecodeReport,
);

fn portable_pixel_count(width: usize, height: usize) -> Option<usize> {
    if width == 0
        || height == 0
        || width > MAX_BITMAP_DIMENSION as usize
        || height > MAX_BITMAP_DIMENSION as usize
    {
        return None;
    }
    width.checked_mul(height)
}

fn checked_section_end(
    start: usize,
    len: usize,
    limit: usize,
    section: &str,
) -> Result<usize, ImportError> {
    start
        .checked_add(len)
        .filter(|end| *end <= limit)
        .ok_or_else(|| ImportError::Container(format!("PSD {section} section exceeds file bounds")))
}

fn read_u8(data: &[u8], pos: &mut usize) -> Result<u8, ImportError> {
    if *pos + 1 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF in PSD stream".into(),
        ));
    }
    let v = data[*pos];
    *pos += 1;
    Ok(v)
}

fn read_u16_be(data: &[u8], pos: &mut usize) -> Result<u16, ImportError> {
    if *pos + 2 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF reading u16 in PSD".into(),
        ));
    }
    let v = u16::from_be_bytes([data[*pos], data[*pos + 1]]);
    *pos += 2;
    Ok(v)
}

fn read_i16_be(data: &[u8], pos: &mut usize) -> Result<i16, ImportError> {
    if *pos + 2 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF reading i16 in PSD".into(),
        ));
    }
    let v = i16::from_be_bytes([data[*pos], data[*pos + 1]]);
    *pos += 2;
    Ok(v)
}

fn read_u32_be(data: &[u8], pos: &mut usize) -> Result<u32, ImportError> {
    if *pos + 4 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF reading u32 in PSD".into(),
        ));
    }
    let v = u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]);
    *pos += 4;
    Ok(v)
}

fn read_i32_be(data: &[u8], pos: &mut usize) -> Result<i32, ImportError> {
    if *pos + 4 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF reading i32 in PSD".into(),
        ));
    }
    let v = i32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]]);
    *pos += 4;
    Ok(v)
}

fn read_u64_be(data: &[u8], pos: &mut usize) -> Result<u64, ImportError> {
    if *pos + 8 > data.len() {
        return Err(ImportError::Container(
            "Unexpected EOF reading u64 in PSB".into(),
        ));
    }
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&data[*pos..*pos + 8]);
    *pos += 8;
    Ok(u64::from_be_bytes(bytes))
}

fn read_f64_be(data: &[u8], pos: &mut usize) -> Result<f64, ImportError> {
    let bits = read_u64_be(data, pos)?;
    Ok(f64::from_bits(bits))
}

/// Decode PackBits RLE scanline data into `expected_len` uncompressed bytes.
pub fn decode_packbits_rle(encoded: &[u8], expected_len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(expected_len);
    let mut i = 0usize;
    while i < encoded.len() && out.len() < expected_len {
        let header = encoded[i] as i8;
        i += 1;
        if header >= 0 {
            let count = (header as usize) + 1;
            let available = encoded.len().saturating_sub(i).min(count);
            let limit = (expected_len - out.len()).min(available);
            out.extend_from_slice(&encoded[i..i + limit]);
            i += available;
        } else if header > -128 {
            let count = ((-header) as usize) + 1;
            if i < encoded.len() {
                let val = encoded[i];
                i += 1;
                let limit = (expected_len - out.len()).min(count);
                out.extend(std::iter::repeat_n(val, limit));
            }
        }
    }
    if out.len() < expected_len {
        out.resize(expected_len, 0);
    }
    out
}

/// Encode raw bytes using PackBits RLE per scanline (`height` rows of `row_width` bytes),
/// prefixed with big-endian `u16` row byte counts (for testing and round-trip tools).
pub fn encode_packbits_channel(pixels: &[u8], row_width: usize, height: usize) -> Vec<u8> {
    let mut row_blobs = Vec::with_capacity(height);
    for r in 0..height {
        let start = r * row_width;
        let end = (start + row_width).min(pixels.len());
        let row = if start < pixels.len() {
            &pixels[start..end]
        } else {
            &[]
        };
        let mut encoded_row = Vec::new();
        let mut idx = 0;
        while idx < row.len() {
            let run_val = row[idx];
            let mut run_len = 1usize;
            while idx + run_len < row.len() && row[idx + run_len] == run_val && run_len < 128 {
                run_len += 1;
            }
            if run_len >= 2 {
                let header = (1i16 - run_len as i16) as i8;
                encoded_row.push(header as u8);
                encoded_row.push(run_val);
                idx += run_len;
            } else {
                let lit_start = idx;
                let mut lit_len = 1usize;
                while lit_start + lit_len < row.len() && lit_len < 128 {
                    if lit_start + lit_len + 1 < row.len()
                        && row[lit_start + lit_len] == row[lit_start + lit_len + 1]
                    {
                        break;
                    }
                    lit_len += 1;
                }
                encoded_row.push((lit_len - 1) as u8);
                encoded_row.extend_from_slice(&row[lit_start..lit_start + lit_len]);
                idx += lit_len;
            }
        }
        row_blobs.push(encoded_row);
    }
    let mut out = Vec::new();
    // Compression = 1 (RLE)
    out.extend_from_slice(&1u16.to_be_bytes());
    for blob in &row_blobs {
        out.extend_from_slice(&(blob.len() as u16).to_be_bytes());
    }
    for blob in row_blobs {
        out.extend_from_slice(&blob);
    }
    out
}

fn is_adjustment_key(key: &[u8; 4]) -> Option<&'static str> {
    match key {
        b"levl" => Some("Levels"),
        b"curv" => Some("Curves"),
        b"brit" | b"CgEd" => Some("Brightness/Contrast"),
        b"hue " | b"hue2" => Some("Hue/Saturation"),
        b"blnc" => Some("Color Balance"),
        b"nvrt" => Some("Invert"),
        b"post" => Some("Posterize"),
        b"thrs" => Some("Threshold"),
        b"grdm" => Some("Gradient Map"),
        b"selc" => Some("Selective Color"),
        b"phfl" => Some("Photo Filter"),
        b"expA" => Some("Exposure"),
        b"vibr" | b"vibA" => Some("Vibrance"),
        b"bw  " | b"blwh" => Some("Black & White"),
        _ => None,
    }
}

/// Non-destructive per-pixel RGBA / `FilterSpec` Photoshop adjustment layer operator (`T-501`).
#[derive(Clone, Debug, PartialEq)]
pub enum PsdAdjustmentOp {
    Invert,
    BrightnessContrast {
        brightness: f64,
        contrast: f64,
    },
    HueSaturation {
        hue_deg: f64,
        saturation: f64,
        lightness: f64,
        colorize: bool,
    },
    BlackAndWhite {
        reds: f64,
        yellows: f64,
        greens: f64,
        cyans: f64,
        blues: f64,
        magentas: f64,
        tint_rgb: Option<[u8; 3]>,
    },
    Exposure {
        lut: Box<[u8; 256]>,
    },
    Vibrance {
        vibrance: f64,
        saturation: f64,
    },
    Levels {
        r_lut: Box<[u8; 256]>,
        g_lut: Box<[u8; 256]>,
        b_lut: Box<[u8; 256]>,
    },
    Curves {
        r_lut: Box<[u8; 256]>,
        g_lut: Box<[u8; 256]>,
        b_lut: Box<[u8; 256]>,
    },
    Posterize {
        lut: Box<[u8; 256]>,
    },
    Threshold {
        level: u8,
    },
    ColorBalance {
        shadows: [f64; 3],
        midtones: [f64; 3],
        highlights: [f64; 3],
        preserve_luminosity: bool,
    },
}

fn blend_color_matrix_with_identity(matrix: [f64; 20], weight: f64) -> [f64; 20] {
    let w = weight.clamp(0.0, 1.0);
    if (w - 1.0).abs() <= 1e-9 {
        return matrix;
    }
    std::array::from_fn(|idx| IDENTITY_COLOR_MATRIX[idx] * (1.0 - w) + matrix[idx] * w)
}

fn apply_color_matrix_rgb(m: &[f64; 20], r: u8, g: u8, b: u8, a: u8) -> [u8; 3] {
    let rf = f64::from(r);
    let gf = f64::from(g);
    let bf = f64::from(b);
    let af = f64::from(a);
    let nr = (m[0] * rf + m[1] * gf + m[2] * bf + m[3] * af + m[4])
        .round()
        .clamp(0.0, 255.0) as u8;
    let ng = (m[5] * rf + m[6] * gf + m[7] * bf + m[8] * af + m[9])
        .round()
        .clamp(0.0, 255.0) as u8;
    let nb = (m[10] * rf + m[11] * gf + m[12] * bf + m[13] * af + m[14])
        .round()
        .clamp(0.0, 255.0) as u8;
    [nr, ng, nb]
}

fn hsl_to_rgb01(hue_deg: f64, sat: f64, light: f64) -> [f64; 3] {
    let h = hue_deg.rem_euclid(360.0);
    let s = sat.clamp(0.0, 1.0);
    let l = light.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    [
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    ]
}

fn rgb01_to_hsl(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    let l = 0.5 * (max_c + min_c);
    let d = max_c - min_c;
    if d <= 1e-9 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 {
        d / (2.0 - max_c - min_c).max(1e-9)
    } else {
        d / (max_c + min_c).max(1e-9)
    };
    let h = if (max_c - r).abs() <= 1e-9 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max_c - g).abs() <= 1e-9 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

impl PsdAdjustmentOp {
    /// Convert linear / affine-color adjustments (`nvrt`, `brit`, `hue`/`hue2`, `bw  `/`blwh`)
    /// into an editable [`FilterSpec::ColorMatrix`].
    pub fn filter_spec(&self, weight: f64) -> Option<FilterSpec> {
        let w = weight.clamp(0.0, 1.0);
        let raw_matrix = match *self {
            Self::Invert => [
                -1.0, 0.0, 0.0, 0.0, 255.0, // R
                0.0, -1.0, 0.0, 0.0, 255.0, // G
                0.0, 0.0, -1.0, 0.0, 255.0, // B
                0.0, 0.0, 0.0, 1.0, 0.0, // A
            ],
            Self::BrightnessContrast {
                brightness,
                contrast,
            } => adjust_color_matrix(
                (brightness * w).clamp(-100.0, 100.0),
                (contrast * w).clamp(-100.0, 100.0),
                0.0,
                0.0,
            ),
            Self::HueSaturation {
                hue_deg,
                saturation,
                lightness,
                colorize,
            } => {
                if !colorize {
                    return {
                        let m = adjust_color_matrix(
                            (lightness * w).clamp(-100.0, 100.0),
                            0.0,
                            (saturation * w).clamp(-100.0, 100.0),
                            (hue_deg * w).clamp(-180.0, 180.0),
                        );
                        let spec = FilterSpec::ColorMatrix { matrix: m };
                        spec.validate().is_ok().then_some(spec)
                    };
                }
                let [tr, tg, tb] = hsl_to_rgb01(hue_deg, saturation / 100.0, 0.5);
                let l_scale = if lightness < 0.0 {
                    (1.0 + lightness / 100.0).clamp(0.0, 1.0)
                } else {
                    (1.0 - lightness / 100.0).clamp(0.0, 1.0)
                };
                let l_off = if lightness > 0.0 {
                    (lightness / 100.0).clamp(0.0, 1.0) * 255.0
                } else {
                    0.0
                };
                let r_gain = (tr * 2.0 * l_scale).clamp(0.0, 4.0);
                let g_gain = (tg * 2.0 * l_scale).clamp(0.0, 4.0);
                let b_gain = (tb * 2.0 * l_scale).clamp(0.0, 4.0);
                [
                    0.299 * r_gain,
                    0.587 * r_gain,
                    0.114 * r_gain,
                    0.0,
                    l_off,
                    0.299 * g_gain,
                    0.587 * g_gain,
                    0.114 * g_gain,
                    0.0,
                    l_off,
                    0.299 * b_gain,
                    0.587 * b_gain,
                    0.114 * b_gain,
                    0.0,
                    l_off,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                ]
            }
            Self::BlackAndWhite {
                reds,
                greens,
                blues,
                tint_rgb,
                ..
            } => {
                let wr = (reds / 100.0).clamp(-3.0, 3.0);
                let wg = (greens / 100.0).clamp(-3.0, 3.0);
                let wb = (blues / 100.0).clamp(-3.0, 3.0);
                let (tr, tg, tb) = if let Some([r, g, b]) = tint_rgb {
                    (
                        f64::from(r) / 255.0,
                        f64::from(g) / 255.0,
                        f64::from(b) / 255.0,
                    )
                } else {
                    (1.0, 1.0, 1.0)
                };
                [
                    wr * tr,
                    wg * tr,
                    wb * tr,
                    0.0,
                    0.0,
                    wr * tg,
                    wg * tg,
                    wb * tg,
                    0.0,
                    0.0,
                    wr * tb,
                    wg * tb,
                    wb * tb,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    0.0,
                    1.0,
                    0.0,
                ]
            }
            _ => return None,
        };

        let matrix = if matches!(self, Self::BrightnessContrast { .. }) {
            raw_matrix
        } else {
            blend_color_matrix_with_identity(raw_matrix, w)
        };
        let spec = FilterSpec::ColorMatrix { matrix };
        spec.validate().is_ok().then_some(spec)
    }

    pub fn apply_pixel(&self, rgba: Color, weight: f64) -> Color {
        let w = weight.clamp(0.0, 1.0);
        if w <= 1e-9 || rgba[3] == 0 {
            return rgba;
        }
        let [r, g, b, a] = rgba;
        let [nr, ng, nb] = match self {
            Self::Invert => [255 - r, 255 - g, 255 - b],
            Self::BrightnessContrast { .. } | Self::HueSaturation { .. } => {
                if let Some(FilterSpec::ColorMatrix { matrix }) = self.filter_spec(1.0) {
                    apply_color_matrix_rgb(&matrix, r, g, b, a)
                } else {
                    [r, g, b]
                }
            }
            Self::BlackAndWhite {
                reds,
                yellows,
                greens,
                cyans,
                blues,
                magentas,
                tint_rgb,
            } => {
                let rf = f64::from(r) / 255.0;
                let gf = f64::from(g) / 255.0;
                let bf = f64::from(b) / 255.0;
                let max_c = rf.max(gf).max(bf);
                let min_c = rf.min(gf).min(bf);
                let mid_c = rf + gf + bf - max_c - min_c;
                let (w_prim, w_sec) = if (max_c - rf).abs() <= 1e-9 {
                    if gf >= bf {
                        (*reds / 100.0, *yellows / 100.0)
                    } else {
                        (*reds / 100.0, *magentas / 100.0)
                    }
                } else if (max_c - gf).abs() <= 1e-9 {
                    if rf >= bf {
                        (*greens / 100.0, *yellows / 100.0)
                    } else {
                        (*greens / 100.0, *cyans / 100.0)
                    }
                } else if rf >= gf {
                    (*blues / 100.0, *magentas / 100.0)
                } else {
                    (*blues / 100.0, *cyans / 100.0)
                };
                let gray =
                    (min_c + (mid_c - min_c) * w_sec + (max_c - mid_c) * w_prim).clamp(0.0, 1.0);
                if let Some([tr, tg, tb]) = *tint_rgb {
                    [
                        (gray * f64::from(tr)).round().clamp(0.0, 255.0) as u8,
                        (gray * f64::from(tg)).round().clamp(0.0, 255.0) as u8,
                        (gray * f64::from(tb)).round().clamp(0.0, 255.0) as u8,
                    ]
                } else {
                    let gv = (gray * 255.0).round().clamp(0.0, 255.0) as u8;
                    [gv, gv, gv]
                }
            }
            Self::Exposure { lut } | Self::Posterize { lut } => [
                lut[usize::from(r)],
                lut[usize::from(g)],
                lut[usize::from(b)],
            ],
            Self::Vibrance {
                vibrance,
                saturation,
            } => {
                let rf = f64::from(r) / 255.0;
                let gf = f64::from(g) / 255.0;
                let bf = f64::from(b) / 255.0;
                let max_c = rf.max(gf).max(bf);
                let min_c = rf.min(gf).min(bf);
                let chroma = max_c - min_c;
                let luma = 0.2126 * rf + 0.7152 * gf + 0.0722 * bf;
                let vib_gain = (vibrance / 100.0) * (1.0 - chroma);
                let sat_gain = saturation / 100.0;
                let scale = (1.0 + vib_gain + sat_gain).max(0.0);
                [
                    ((luma + (rf - luma) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    ((luma + (gf - luma) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                    ((luma + (bf - luma) * scale) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8,
                ]
            }
            Self::Levels {
                r_lut,
                g_lut,
                b_lut,
            }
            | Self::Curves {
                r_lut,
                g_lut,
                b_lut,
            } => [
                r_lut[usize::from(r)],
                g_lut[usize::from(g)],
                b_lut[usize::from(b)],
            ],
            Self::Threshold { level } => {
                let luma = (77 * u32::from(r) + 150 * u32::from(g) + 29 * u32::from(b) + 128) >> 8;
                let v = if luma >= u32::from(*level) { 255 } else { 0 };
                [v, v, v]
            }
            Self::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            } => {
                let orig = [
                    f64::from(r) / 255.0,
                    f64::from(g) / 255.0,
                    f64::from(b) / 255.0,
                ];
                let mut shifted = [0.0_f64; 3];
                for ch in 0..3 {
                    let v = orig[ch];
                    let ws = (1.0 - v) * (1.0 - v);
                    let wm = 4.0 * v * (1.0 - v);
                    let wh = v * v;
                    let delta = (shadows[ch] / 100.0) * ws
                        + (midtones[ch] / 100.0) * wm
                        + (highlights[ch] / 100.0) * wh;
                    let gain = if *preserve_luminosity { 1. / 3. } else { 0.5 };
                    shifted[ch] = (v + delta * gain).clamp(0.0, 1.0);
                }
                if *preserve_luminosity {
                    // Compensate for luma drift without changing the relative RGB shifts.
                    let luma = |v: [f64; 3]| 0.25 * v[0] + 0.5 * v[1] + 0.25 * v[2];
                    let offset = luma(orig) - luma(shifted);
                    shifted = shifted.map(|v| (v + offset).clamp(0., 1.));
                }
                [
                    (shifted[0] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (shifted[1] * 255.0).round().clamp(0.0, 255.0) as u8,
                    (shifted[2] * 255.0).round().clamp(0.0, 255.0) as u8,
                ]
            }
        };

        if (w - 1.0).abs() <= 1e-6 {
            [nr, ng, nb, a]
        } else {
            [
                (f64::from(r) * (1.0 - w) + f64::from(nr) * w)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                (f64::from(g) * (1.0 - w) + f64::from(ng) * w)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                (f64::from(b) * (1.0 - w) + f64::from(nb) * w)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                a,
            ]
        }
    }

    pub fn apply_rgba_buffer(&self, rgba: &mut [u8], weight: f64) {
        let w = weight.clamp(0.0, 1.0);
        if w <= 1e-9 {
            return;
        }
        for px in rgba.as_chunks_mut::<4>().0 {
            *px = self.apply_pixel(*px, w);
        }
    }

    pub fn apply_to_layer(&self, layer: &mut PsdLayerRecord, weight: f64) {
        let w = weight.clamp(0.0, 1.0);
        if w <= 1e-9 {
            return;
        }
        if let Some(rgba) = layer.rgba_pixels.as_mut() {
            self.apply_rgba_buffer(rgba, w);
        }
        if let Some(col) = layer.solid_fill_color.as_mut() {
            *col = self.apply_pixel(*col, w);
        }
        if layer.vector_stroke.width > 0.0 {
            layer.vector_stroke.color = self.apply_pixel(layer.vector_stroke.color, w);
        }
        if let Some(grad) = layer.gradient_fill.as_mut() {
            grad.transform_colors(|c| self.apply_pixel(c, w));
        }
        if let Some(txt) = layer.text_data.as_mut() {
            txt.adjust_colors(|color| self.apply_pixel(color, w));
        }
    }
}

fn identity_lut() -> [u8; 256] {
    std::array::from_fn(|i| i as u8)
}

fn parse_levels_record_10(rec: &[u8]) -> Option<[u8; 256]> {
    if rec.len() < 10 {
        return None;
    }
    let in_black = u16::from_be_bytes([rec[0], rec[1]]).min(253);
    let in_white = u16::from_be_bytes([rec[2], rec[3]]).clamp(in_black.saturating_add(1), 255);
    let out_black = u16::from_be_bytes([rec[4], rec[5]]).min(255);
    let out_white = u16::from_be_bytes([rec[6], rec[7]]).min(255);
    let gamma_raw = u16::from_be_bytes([rec[8], rec[9]]);
    if gamma_raw == 0 {
        return None;
    }
    let gamma = (f64::from(gamma_raw) / 100.0).clamp(0.1, 9.99);
    let in_span = f64::from(in_white - in_black).max(1.0);
    let out_b = f64::from(out_black);
    let out_span = f64::from(out_white) - out_b;
    Some(std::array::from_fn(|i| {
        let t = ((i as f64 - f64::from(in_black)) / in_span).clamp(0.0, 1.0);
        let tg = if t <= 0.0 {
            0.0
        } else if t >= 1.0 {
            1.0
        } else {
            t.powf(1.0 / gamma)
        };
        (out_b + tg * out_span).round().clamp(0.0, 255.0) as u8
    }))
}

fn build_monotone_curve_lut(mut points: Vec<(f64, f64)>) -> [u8; 256] {
    if points.is_empty() {
        return identity_lut();
    }
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|a, b| (a.0 - b.0).abs() < 0.5);
    if points.len() == 1 {
        let v = points[0].1.round().clamp(0.0, 255.0) as u8;
        return [v; 256];
    }
    let n = points.len();
    if n == 2 {
        let (x0, y0) = points[0];
        let (x1, y1) = points[1];
        let span = (x1 - x0).max(1e-6);
        return std::array::from_fn(|i| {
            let x = i as f64;
            let y = if x <= x0 {
                y0
            } else if x >= x1 {
                y1
            } else {
                y0 + (y1 - y0) * ((x - x0) / span)
            };
            y.round().clamp(0.0, 255.0) as u8
        });
    }

    // Fritsch–Carlson monotone cubic Hermite spline (never overshoots control points).
    let mut dx = vec![0.0_f64; n - 1];
    let mut sec = vec![0.0_f64; n - 1];
    for k in 0..(n - 1) {
        dx[k] = (points[k + 1].0 - points[k].0).max(1e-6);
        sec[k] = (points[k + 1].1 - points[k].1) / dx[k];
    }
    let mut m = vec![0.0_f64; n];
    m[0] = sec[0];
    m[n - 1] = sec[n - 2];
    for k in 1..(n - 1) {
        if sec[k - 1] * sec[k] <= 0.0 {
            m[k] = 0.0;
        } else {
            m[k] = 0.5 * (sec[k - 1] + sec[k]);
        }
    }
    for k in 0..(n - 1) {
        if sec[k].abs() <= 1e-9 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
        } else {
            let a = m[k] / sec[k];
            let b = m[k + 1] / sec[k];
            let h = a.hypot(b);
            if h > 3.0 {
                let tau = 3.0 / h;
                m[k] = tau * a * sec[k];
                m[k + 1] = tau * b * sec[k];
            }
        }
    }

    std::array::from_fn(|i| {
        let x = i as f64;
        if x <= points[0].0 {
            return points[0].1.round().clamp(0.0, 255.0) as u8;
        }
        if x >= points[n - 1].0 {
            return points[n - 1].1.round().clamp(0.0, 255.0) as u8;
        }
        let seg = points
            .partition_point(|(px, _)| *px <= x)
            .saturating_sub(1)
            .min(n - 2);
        let h = dx[seg];
        let t = ((x - points[seg].0) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        let y =
            h00 * points[seg].1 + h10 * h * m[seg] + h01 * points[seg + 1].1 + h11 * h * m[seg + 1];
        y.round().clamp(0.0, 255.0) as u8
    })
}

/// Parse a Photoshop adjustment layer payload (`levl`, `curv`, `brit`/`CgEd`, `hue `/`hue2`,
/// `blnc`, `nvrt`, `post`, `thrs`, `expA`, `vibr`/`vibA`, `bw  `/`blwh`) safely (`T-501`).
pub fn parse_psd_adjustment_block(key: &[u8; 4], block: &[u8]) -> Option<PsdAdjustmentOp> {
    match key {
        b"nvrt" => Some(PsdAdjustmentOp::Invert),
        b"brit" | b"CgEd" => {
            if block.len() >= 20
                && u32::from_be_bytes([block[0], block[1], block[2], block[3]]) == 16
            {
                let mut pos = 4usize;
                let desc = parse_descriptor_body(block, &mut pos, 0)?;
                let brgh = desc.number("Brgh").unwrap_or(0.0).clamp(-150.0, 150.0);
                let cntr = desc.number("Cntr").unwrap_or(0.0).clamp(-100.0, 100.0);
                return Some(PsdAdjustmentOp::BrightnessContrast {
                    brightness: brgh,
                    contrast: cntr,
                });
            }
            if block.len() < 4 {
                return None;
            }
            let brgh = f64::from(i16::from_be_bytes([block[0], block[1]])).clamp(-150.0, 150.0);
            let cntr = f64::from(i16::from_be_bytes([block[2], block[3]])).clamp(-100.0, 100.0);
            Some(PsdAdjustmentOp::BrightnessContrast {
                brightness: brgh,
                contrast: cntr,
            })
        }
        b"hue " | b"hue2" => {
            if block.len() >= 20
                && u32::from_be_bytes([block[0], block[1], block[2], block[3]]) == 16
            {
                let mut pos = 4usize;
                let desc = parse_descriptor_body(block, &mut pos, 0)?;
                let colorize = desc.bool_or("Clrz", false);
                let hue_deg = desc.number("H   ").unwrap_or(0.0).clamp(-360.0, 360.0);
                let saturation = desc.number("Strt").unwrap_or(0.0).clamp(-100.0, 100.0);
                let lightness = desc.number("Lght").unwrap_or(0.0).clamp(-100.0, 100.0);
                return Some(PsdAdjustmentOp::HueSaturation {
                    hue_deg,
                    saturation,
                    lightness,
                    colorize,
                });
            }
            if block.len() < 10 {
                return None;
            }
            let version = u16::from_be_bytes([block[0], block[1]]);
            if version != 1 && version != 2 {
                return None;
            }
            let colorize = block[2] != 0;
            let tuple_offset = if block.len() >= 16 && !colorize {
                10
            } else {
                4
            };
            let hue_deg = f64::from(i16::from_be_bytes([
                block[tuple_offset],
                block[tuple_offset + 1],
            ]))
            .clamp(-360.0, 360.0);
            let saturation = f64::from(i16::from_be_bytes([
                block[tuple_offset + 2],
                block[tuple_offset + 3],
            ]))
            .clamp(-100.0, 100.0);
            let lightness = f64::from(i16::from_be_bytes([
                block[tuple_offset + 4],
                block[tuple_offset + 5],
            ]))
            .clamp(-100.0, 100.0);
            Some(PsdAdjustmentOp::HueSaturation {
                hue_deg,
                saturation,
                lightness,
                colorize,
            })
        }
        b"bw  " | b"blwh" => {
            if block.is_empty() {
                return Some(PsdAdjustmentOp::BlackAndWhite {
                    reds: 40.0,
                    yellows: 60.0,
                    greens: 40.0,
                    cyans: 60.0,
                    blues: 20.0,
                    magentas: 80.0,
                    tint_rgb: None,
                });
            }
            if block.len() >= 20
                && u32::from_be_bytes([block[0], block[1], block[2], block[3]]) == 16
            {
                let mut pos = 4usize;
                let desc = parse_descriptor_body(block, &mut pos, 0)?;
                let tint_rgb = if desc.bool_or("useTint", false) {
                    desc.object("tintColor").map(|co| {
                        let rgb = descriptor_color_to_rgb24(co, 0xe1_d3b3);
                        [
                            ((rgb >> 16) & 0xff) as u8,
                            ((rgb >> 8) & 0xff) as u8,
                            (rgb & 0xff) as u8,
                        ]
                    })
                } else {
                    None
                };
                return Some(PsdAdjustmentOp::BlackAndWhite {
                    reds: desc.number("Rd  ").unwrap_or(40.0).clamp(-200.0, 300.0),
                    yellows: desc.number("Yllw").unwrap_or(60.0).clamp(-200.0, 300.0),
                    greens: desc.number("Grn ").unwrap_or(40.0).clamp(-200.0, 300.0),
                    cyans: desc.number("Cyn ").unwrap_or(60.0).clamp(-200.0, 300.0),
                    blues: desc.number("Bl  ").unwrap_or(20.0).clamp(-200.0, 300.0),
                    magentas: desc.number("Mgnt").unwrap_or(80.0).clamp(-200.0, 300.0),
                    tint_rgb,
                });
            }
            let vals_slice = if block.len() == 14 && u16::from_be_bytes([block[0], block[1]]) == 1 {
                &block[2..14]
            } else if block.len() == 12 {
                &block[0..12]
            } else {
                return None;
            };
            let rd = |o: usize| {
                f64::from(i16::from_be_bytes([vals_slice[o], vals_slice[o + 1]]))
                    .clamp(-200.0, 300.0)
            };
            Some(PsdAdjustmentOp::BlackAndWhite {
                reds: rd(0),
                yellows: rd(2),
                greens: rd(4),
                cyans: rd(6),
                blues: rd(8),
                magentas: rd(10),
                tint_rgb: None,
            })
        }
        b"expA" => {
            let (exposure, offset, gamma) = if block.len() >= 20
                && u32::from_be_bytes([block[0], block[1], block[2], block[3]]) == 16
            {
                let mut pos = 4usize;
                let desc = parse_descriptor_body(block, &mut pos, 0)?;
                (
                    desc.number_any(&["Exps", "exposure"]).unwrap_or(0.0),
                    desc.number_any(&["Ofst", "offset"]).unwrap_or(0.0),
                    desc.number_any(&["Gmm ", "gammaCorrection"]).unwrap_or(1.0),
                )
            } else if block.len() >= 14 && u16::from_be_bytes([block[0], block[1]]) == 1 {
                let exp = f64::from(f32::from_be_bytes([block[2], block[3], block[4], block[5]]));
                let ofs = f64::from(f32::from_be_bytes([block[6], block[7], block[8], block[9]]));
                let gam = f64::from(f32::from_be_bytes([
                    block[10], block[11], block[12], block[13],
                ]));
                (exp, ofs, gam)
            } else if block.len() == 12 {
                let exp = f64::from(f32::from_be_bytes([block[0], block[1], block[2], block[3]]));
                let ofs = f64::from(f32::from_be_bytes([block[4], block[5], block[6], block[7]]));
                let gam = f64::from(f32::from_be_bytes([
                    block[8], block[9], block[10], block[11],
                ]));
                (exp, ofs, gam)
            } else {
                return None;
            };
            if !exposure.is_finite() || !offset.is_finite() || !gamma.is_finite() || gamma <= 0.0 {
                return None;
            }
            let mult = 2.0_f64.powf(exposure.clamp(-20.0, 20.0));
            let ofs = offset.clamp(-2.0, 2.0);
            let inv_gamma = 1.0 / gamma.clamp(0.01, 9.99);
            let lut = Box::new(std::array::from_fn(|i| {
                let x = (i as f64) / 255.0;
                let lin = (x * mult + ofs).clamp(0.0, 1.0);
                (lin.powf(inv_gamma) * 255.0).round().clamp(0.0, 255.0) as u8
            }));
            Some(PsdAdjustmentOp::Exposure { lut })
        }
        b"vibr" | b"vibA" => {
            if block.len() >= 20
                && u32::from_be_bytes([block[0], block[1], block[2], block[3]]) == 16
            {
                let mut pos = 4usize;
                let desc = parse_descriptor_body(block, &mut pos, 0)?;
                let vibrance = desc
                    .number_any(&["vibrance", "Vibr"])
                    .unwrap_or(0.0)
                    .clamp(-100.0, 100.0);
                let saturation = desc.number("Strt").unwrap_or(0.0).clamp(-100.0, 100.0);
                return Some(PsdAdjustmentOp::Vibrance {
                    vibrance,
                    saturation,
                });
            }
            let vals = if block.len() == 6 && u16::from_be_bytes([block[0], block[1]]) == 1 {
                &block[2..6]
            } else if block.len() == 4 {
                &block[0..4]
            } else {
                return None;
            };
            let vibrance = f64::from(i16::from_be_bytes([vals[0], vals[1]])).clamp(-100.0, 100.0);
            let saturation = f64::from(i16::from_be_bytes([vals[2], vals[3]])).clamp(-100.0, 100.0);
            Some(PsdAdjustmentOp::Vibrance {
                vibrance,
                saturation,
            })
        }
        b"levl" => {
            if block.len() < 12 || u16::from_be_bytes([block[0], block[1]]) != 2 {
                return None;
            }
            let master = parse_levels_record_10(&block[2..12])?;
            let ch_r = if block.len() >= 22 {
                parse_levels_record_10(&block[12..22])?
            } else {
                identity_lut()
            };
            let ch_g = if block.len() >= 32 {
                parse_levels_record_10(&block[22..32])?
            } else {
                identity_lut()
            };
            let ch_b = if block.len() >= 42 {
                parse_levels_record_10(&block[32..42])?
            } else {
                identity_lut()
            };
            let r_lut = Box::new(std::array::from_fn(|i| master[usize::from(ch_r[i])]));
            let g_lut = Box::new(std::array::from_fn(|i| master[usize::from(ch_g[i])]));
            let b_lut = Box::new(std::array::from_fn(|i| master[usize::from(ch_b[i])]));
            Some(PsdAdjustmentOp::Levels {
                r_lut,
                g_lut,
                b_lut,
            })
        }
        b"curv" => {
            if block.len() < 6 {
                return None;
            }
            let (mut pos, is_map) = {
                let v0 = u16::from_be_bytes([block[0], block[1]]);
                if v0 == 1 || v0 == 4 {
                    (2usize, false)
                } else if block.len() >= 7
                    && (block[0] == 0 || block[0] == 1)
                    && matches!(u16::from_be_bytes([block[1], block[2]]), 1 | 4)
                {
                    (3usize, block[0] == 1)
                } else {
                    return None;
                }
            };
            let bitmask = read_u32_be(block, &mut pos).ok()?;
            if (bitmask & 0x0f) == 0 {
                return None;
            }
            let mut luts = [identity_lut(); 4];
            let mut decoded_any = false;
            for ch in 0..32u32 {
                if (bitmask & (1u32 << ch)) == 0 {
                    continue;
                }
                if is_map {
                    let end = pos.checked_add(256)?;
                    let map_slice = block.get(pos..end)?;
                    pos = end;
                    if (ch as usize) < 4 {
                        let mut arr = [0u8; 256];
                        arr.copy_from_slice(map_slice);
                        luts[ch as usize] = arr;
                        decoded_any = true;
                    }
                } else {
                    let pt_count = read_u16_be(block, &mut pos).ok()? as usize;
                    if !(2..=256).contains(&pt_count) {
                        return None;
                    }
                    let byte_len = pt_count.checked_mul(4)?;
                    let end = pos.checked_add(byte_len)?;
                    let raw_pts = block.get(pos..end)?;
                    pos = end;
                    if (ch as usize) < 4 {
                        let mut pts = Vec::with_capacity(pt_count);
                        for chunk in raw_pts.as_chunks::<4>().0 {
                            let output =
                                f64::from(u16::from_be_bytes([chunk[0], chunk[1]]).min(255));
                            let input =
                                f64::from(u16::from_be_bytes([chunk[2], chunk[3]]).min(255));
                            pts.push((input, output));
                        }
                        luts[ch as usize] = build_monotone_curve_lut(pts);
                        decoded_any = true;
                    }
                }
            }
            if !decoded_any {
                return None;
            }
            let [master, cr, cg, cb] = luts;
            let r_lut = Box::new(std::array::from_fn(|i| master[usize::from(cr[i])]));
            let g_lut = Box::new(std::array::from_fn(|i| master[usize::from(cg[i])]));
            let b_lut = Box::new(std::array::from_fn(|i| master[usize::from(cb[i])]));
            Some(PsdAdjustmentOp::Curves {
                r_lut,
                g_lut,
                b_lut,
            })
        }
        b"post" => {
            if block.len() < 2 {
                return None;
            }
            let levels = u16::from_be_bytes([block[0], block[1]]);
            if !(2..=255).contains(&levels) {
                return None;
            }
            let lv = f64::from(levels);
            let denom = (lv - 1.0).max(1.0);
            let lut = Box::new(std::array::from_fn(|i| {
                let step = ((i as f64 / 255.0) * lv).floor().min(lv - 1.0);
                ((step / denom) * 255.0).round().clamp(0.0, 255.0) as u8
            }));
            Some(PsdAdjustmentOp::Posterize { lut })
        }
        b"thrs" => {
            if block.len() < 2 {
                return None;
            }
            let level = u16::from_be_bytes([block[0], block[1]]);
            if !(1..=255).contains(&level) {
                return None;
            }
            Some(PsdAdjustmentOp::Threshold { level: level as u8 })
        }
        b"blnc" => {
            if block.len() < 18 {
                return None;
            }
            let rd = |o: usize| {
                f64::from(i16::from_be_bytes([block[o], block[o + 1]])).clamp(-100.0, 100.0)
            };
            let shadows = [rd(0), rd(2), rd(4)];
            let midtones = [rd(6), rd(8), rd(10)];
            let highlights = [rd(12), rd(14), rd(16)];
            let preserve_luminosity = if block.len() >= 20 {
                u16::from_be_bytes([block[18], block[19]]) != 0
            } else {
                true
            };
            Some(PsdAdjustmentOp::ColorBalance {
                shadows,
                midtones,
                highlights,
                preserve_luminosity,
            })
        }
        _ => None,
    }
}

fn map_psd_blend_mode(key: &str) -> (BlendMode, bool) {
    match key {
        "norm" | "pass" => (BlendMode::Normal, true),
        "mult" | "mul " => (BlendMode::Multiply, true),
        "scrn" => (BlendMode::Screen, true),
        "over" => (BlendMode::Overlay, true),
        "dark" => (BlendMode::Darken, true),
        "lite" => (BlendMode::Lighten, true),
        "lddg" => (BlendMode::Add, true),
        "diff" => (BlendMode::Difference, true),
        "hard" | "hLit" => (BlendMode::Hardlight, true),
        "fsub" | "sub " => (BlendMode::Subtract, true),
        "soft" | "sLit" => (BlendMode::Overlay, false),
        "lbrn" | "idiv" | "dkCl" => (BlendMode::Darken, false),
        "div " | "lgCl" => (BlendMode::Lighten, false),
        "vLit" | "lLit" | "pLit" | "hMix" => (BlendMode::Hardlight, false),
        "smud" | "fdiv" | "hue " | "sat " | "colr" | "lum " => (BlendMode::Normal, false),
        _ => (BlendMode::Normal, false),
    }
}

fn decode_channel_slice(
    raw_block: &[u8],
    width: usize,
    height: usize,
    version: u16,
) -> Result<Vec<u8>, String> {
    let pixel_count = raster::plane_pixels(width, height).ok_or_else(|| {
        format!("channel dimensions {width}x{height} exceed the PSD plane budget")
    })?;
    if raw_block.len() < 2 {
        return Err("channel block shorter than 2-byte compression header".into());
    }
    let compression = u16::from_be_bytes([raw_block[0], raw_block[1]]);
    let payload = &raw_block[2..];
    match compression {
        0 => Ok(payload
            .get(..pixel_count)
            .ok_or("truncated raw channel")?
            .to_vec()),
        1 => {
            let count_bytes = if version == 2 { 4 } else { 2 };
            let (counts, mut encoded) = payload
                .split_at_checked(height * count_bytes)
                .ok_or("truncated PackBits count table")?;
            let mut out = Vec::with_capacity(pixel_count);
            let mut row = Vec::with_capacity(width);
            for count in counts.chunks_exact(count_bytes) {
                let len = count.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b));
                let (data, rest) = encoded
                    .split_at_checked(len)
                    .ok_or("truncated PackBits row")?;
                unpack_composite_row(data, &mut row, width).ok_or("invalid PackBits row")?;
                out.extend_from_slice(&row);
                encoded = rest;
            }
            Ok(out)
        }
        2 | 3 => {
            let decoder = flate2::read::ZlibDecoder::new(payload);
            let mut out = Vec::new();
            decoder
                .take(pixel_count.saturating_add(1) as u64)
                .read_to_end(&mut out)
                .map_err(|e| format!("zlib channel error: {e}"))?;
            if out.len() > pixel_count {
                return Err("zlib channel expands beyond its declared dimensions".into());
            }
            if out.len() != pixel_count {
                return Err("truncated zlib channel".into());
            }
            if compression == 3 {
                for row in out.chunks_exact_mut(width) {
                    for i in 1..width {
                        row[i] = row[i].wrapping_add(row[i - 1]);
                    }
                }
            }
            Ok(out)
        }
        other => Err(format!("unsupported PSD channel compression {other}")),
    }
}

fn combine_channels_to_rgba(
    width: usize,
    height: usize,
    color_mode: u16,
    decoded_channels: &BTreeMap<i16, Vec<u8>>,
) -> Vec<u8> {
    let pixel_count = portable_pixel_count(width, height).unwrap_or(0);
    let mut rgba = vec![0u8; pixel_count.saturating_mul(4)];
    let r_plane = decoded_channels.get(&0);
    let g_plane = decoded_channels.get(&1);
    let b_plane = decoded_channels.get(&2);
    let a_plane = decoded_channels.get(&-1);

    for i in 0..pixel_count {
        let (r, g, b) = if color_mode == 1 {
            // Grayscale
            let v = r_plane.and_then(|p| p.get(i)).copied().unwrap_or(0);
            (v, v, v)
        } else {
            (
                r_plane.and_then(|p| p.get(i)).copied().unwrap_or(0),
                g_plane.and_then(|p| p.get(i)).copied().unwrap_or(0),
                b_plane.and_then(|p| p.get(i)).copied().unwrap_or(0),
            )
        };
        let a = a_plane.and_then(|p| p.get(i)).copied().unwrap_or(255);
        rgba[i * 4] = r;
        rgba[i * 4 + 1] = g;
        rgba[i * 4 + 2] = b;
        rgba[i * 4 + 3] = a;
    }
    rgba
}

/// Decode whole PackBits rows, respecting their declared lengths and pixel count.
fn unpack_composite_row(encoded: &[u8], row: &mut Vec<u8>, width: usize) -> Option<()> {
    row.clear();
    let mut src = encoded;
    while let Some((&code, rest)) = src.split_first() {
        src = rest;
        match code {
            0..=127 => {
                let len = usize::from(code) + 1;
                if row.len() + len > width {
                    return None;
                }
                let (literal, rest) = src.split_at_checked(len)?;
                row.extend_from_slice(literal);
                src = rest;
            }
            129..=255 => {
                let len = 257 - usize::from(code);
                if row.len() + len > width {
                    return None;
                }
                let (&value, rest) = src.split_first()?;
                row.resize(row.len() + len, value);
                src = rest;
            }
            128 => {}
        }
    }
    (row.len() == width).then_some(())
}

/// Read a length-prefixed 8BIM image resource, including even name/data padding.
fn psd_resource(mut resources: &[u8], wanted: u16) -> Option<&[u8]> {
    while resources.starts_with(b"8BIM") && resources.len() >= 12 {
        let id = u16::from_be_bytes([resources[4], resources[5]]);
        let name_len = (usize::from(resources[6]) + 1).next_multiple_of(2);
        let start = 6 + name_len;
        let Some(len) = resources.get(start..start + 4) else {
            break;
        };
        let len = u32::from_be_bytes(len.try_into().unwrap()) as usize;
        let Some(data) = resources.get(start + 4..start + 4 + len) else {
            break;
        };
        if id == wanted {
            return Some(data);
        }
        let Some(tail) = resources.get(start + 4 + len.next_multiple_of(2)..) else {
            break;
        };
        resources = tail;
    }
    None
}

fn has_saved_composite(resources: &[u8]) -> bool {
    psd_resource(resources, 1057)
        .and_then(|b| b.get(4))
        .is_none_or(|&b| b != 0)
}

fn decode_merged(
    header: &PsdHeader,
    data: &[u8],
    transparency: bool,
    white_matte: bool,
    retained: usize,
    report: &mut PsdDecodeReport,
) -> Option<Vec<u8>> {
    let (width, height) = (header.width as usize, header.height as usize);
    let pixels = portable_pixel_count(width, height)?;
    let color_channels = match (header.depth, header.color_mode) {
        (8, 1) => 1,
        (8, 3) => 3,
        _ => return None,
    };
    let channels = usize::from(header.channels);
    if channels < color_channels {
        return None;
    }
    let compression = u16::from_be_bytes(data.get(..2)?.try_into().ok()?);
    let payload = &data[2..];
    let needed = color_channels + usize::from(transparency && channels > color_channels);
    let mut rows = &[][..];
    let count_size = if header.version == 2 { 4 } else { 2 };
    let mut src = payload;
    match compression {
        0 if pixels.checked_mul(channels)? <= src.len() => {}
        1 => {
            let table_len = height.checked_mul(channels)?.checked_mul(count_size)?;
            (rows, src) = src.split_at_checked(table_len)?;
        }
        _ => return None,
    }
    let bytes = pixels.checked_mul(4)?;
    if retained.checked_add(bytes)?.checked_add(width)? > MAX_PSD_DECODE_BYTES {
        report.composite_budget_skipped = true;
        return None;
    }
    let mut rgba = vec![255; bytes];
    let mut scratch = Vec::with_capacity(width);
    for channel in 0..needed {
        for (y, dest) in rgba.chunks_exact_mut(width * 4).enumerate() {
            let row = if compression == 0 {
                let (row, rest) = src.split_at(width);
                src = rest;
                row
            } else {
                let start = (channel * height + y) * count_size;
                let count = &rows[start..start + count_size];
                let len = if count_size == 4 {
                    u32::from_be_bytes(count.try_into().ok()?) as usize
                } else {
                    usize::from(u16::from_be_bytes(count.try_into().ok()?))
                };
                let (encoded, rest) = src.split_at_checked(len)?;
                src = rest;
                unpack_composite_row(encoded, &mut scratch, width)?;
                &scratch
            };
            for (pixel, value) in dest.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                if color_channels == 1 && channel == 0 {
                    pixel[..3].fill(*value);
                } else {
                    pixel[if channel == color_channels {
                        3
                    } else {
                        channel
                    }] = *value;
                }
            }
        }
    }
    if white_matte && needed > color_channels {
        // In Photoshop's merged transparency channel the RGB is composited over
        // white. Remove that matte before storing straight-alpha PNG samples.
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = u32::from(pixel[3]);
            if (1..255).contains(&alpha) {
                for channel in &mut pixel[..3] {
                    let premul = u32::from(*channel).saturating_sub(255 - alpha);
                    *channel = ((255 * premul + alpha / 2) / alpha).min(255) as u8;
                }
            }
        }
    }
    Some(rgba)
}

/// PNG stripes collectively retain full resolution when an encoded composite exceeds the
/// single-resource limit. Pixel and encoded document budgets are still enforced.
fn append_composite(
    project: &mut Project,
    elements: &mut Vec<Element>,
    name: &str,
    width: u32,
    top: u32,
    rgba: &[u8],
) -> Result<(), ImportError> {
    use image::{
        ImageEncoder,
        codecs::png::{CompressionType, FilterType, PngEncoder},
    };
    let stride = width as usize * 4;
    let height = (rgba.len() / stride) as u32;
    let mut encoded = Vec::new();
    PngEncoder::new_with_quality(&mut encoded, CompressionType::Default, FilterType::Adaptive)
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|error| {
            ImportError::Container(format!("Failed to encode composite PNG: {error}"))
        })?;
    if encoded.len() > neoflash_core::MAX_RESOURCE_BYTES && height > 1 {
        let half = height / 2;
        let (upper, lower) = rgba.split_at(half as usize * stride);
        drop(encoded);
        append_composite(project, elements, name, width, top, upper)?;
        return append_composite(project, elements, name, width, top + half, lower);
    }
    let id = new_id("resource");
    let resource = ResourceUnit::from_bytes(
        id.clone(),
        format!("psd/{id}_composite.png"),
        "image/png",
        &encoded,
    )
    .map_err(|error| ImportError::Container(error.to_string()))?;
    project.resources.push(resource);
    elements.push(Element {
        id: new_id("element"),
        name: format!("{name} Composite"),
        transform: Transform {
            y: f64::from(top),
            ..Default::default()
        },
        kind: ElementKind::Bitmap {
            resource_id: id,
            width,
            height,
            smoothing: true,
        },
        ..Default::default()
    });
    Ok(())
}

/// Parse a binary `.psd` / `.psb` file into its header, layer records, and optional merged composite RGBA8 buffer.
pub fn parse_psd_document(bytes: &[u8]) -> Result<ParsedPsdDocument, ImportError> {
    let (header, layers, composite, _) = parse_psd_document_with_plan(bytes, PsdDecodePlan::All)?;
    Ok((header, layers, composite))
}

fn parse_psd_document_with_plan(
    bytes: &[u8],
    decode_plan: PsdDecodePlan,
) -> Result<ParsedPsdDocumentWithReport, ImportError> {
    if bytes.len() < 26 || &bytes[0..4] != b"8BPS" {
        return Err(ImportError::Container(
            "Invalid PSD signature (expected '8BPS')".into(),
        ));
    }
    let mut pos = 4usize;
    let version = read_u16_be(bytes, &mut pos)?;
    if version != 1 && version != 2 {
        return Err(ImportError::Container(format!(
            "Unsupported PSD version {version} (expected 1 or 2)"
        )));
    }
    pos += 6; // reserved
    let channels = read_u16_be(bytes, &mut pos)?;
    let height = read_u32_be(bytes, &mut pos)?;
    let width = read_u32_be(bytes, &mut pos)?;
    let depth = read_u16_be(bytes, &mut pos)?;
    let color_mode = read_u16_be(bytes, &mut pos)?;

    if width == 0 || height == 0 || width > 300_000 || height > 300_000 {
        return Err(ImportError::Container(format!(
            "Invalid PSD dimensions {width}x{height}"
        )));
    }

    let header = PsdHeader {
        version,
        channels,
        height,
        width,
        depth,
        color_mode,
    };

    // 1. Color Mode Data
    let color_mode_len = read_u32_be(bytes, &mut pos)? as usize;
    pos = checked_section_end(pos, color_mode_len, bytes.len(), "Color Mode Data")?;

    // 2. Image Resources
    let resources_len = read_u32_be(bytes, &mut pos)? as usize;
    let resources_end = checked_section_end(pos, resources_len, bytes.len(), "Image Resources")?;
    let has_composite = has_saved_composite(&bytes[pos..resources_end]);
    let doc_global_angle = extract_psd_global_lighting_angle(&bytes[pos..resources_end]);
    let dpi = psd_resource(&bytes[pos..resources_end], 1005)
        .and_then(|data| data.first_chunk::<4>())
        .map(|w| f64::from(u32::from_be_bytes(*w)) / 65536.);
    let convert_effects = |mut desc: PsdDescriptor| {
        // Photoshop can store a document-wide DPI scale alongside already
        // pixel-valued distances. Do not multiply those distances a second time.
        if let Some(res) = dpi
            && res > 0.
            && let Some(scale) = desc.number("Scl ")
            && (scale - res * 100. / 72.).abs() < 0.01
        {
            desc.items.retain(|(key, _)| key != "Scl ");
        }
        convert_lfx2_descriptor(&desc, doc_global_angle)
    };
    pos = resources_end;

    // 3. Layer and Mask Information
    let layer_mask_len = if version == 2 {
        read_u64_be(bytes, &mut pos)? as usize
    } else {
        read_u32_be(bytes, &mut pos)? as usize
    };
    let layer_mask_end = checked_section_end(pos, layer_mask_len, bytes.len(), "Layer and Mask")?;

    let mut layers = Vec::new();
    let mut merged_transparency = false;
    let mut decode_report = PsdDecodeReport::default();
    let mut retained_decoded_bytes = 0usize;
    if layer_mask_len > 0 {
        let layer_info_length_bytes = if version == 2 { 8 } else { 4 };
        checked_section_end(
            pos,
            layer_info_length_bytes,
            layer_mask_end,
            "Layer Information length",
        )?;
        let layer_info_len = if version == 2 {
            read_u64_be(bytes, &mut pos)? as usize
        } else {
            read_u32_be(bytes, &mut pos)? as usize
        };
        let layer_info_end =
            checked_section_end(pos, layer_info_len, layer_mask_end, "Layer Information")?;
        if layer_info_len > 0 && pos.saturating_add(2) <= layer_info_end {
            let raw_layer_count = read_i16_be(bytes, &mut pos)?;
            merged_transparency = raw_layer_count < 0;
            let layer_count = raw_layer_count.unsigned_abs() as usize;

            for layer_idx in 0..layer_count {
                checked_section_end(pos, 18, layer_info_end, "layer record")?;
                let top = read_i32_be(bytes, &mut pos)?;
                let left = read_i32_be(bytes, &mut pos)?;
                let bottom = read_i32_be(bytes, &mut pos)?;
                let right = read_i32_be(bytes, &mut pos)?;
                let num_channels = read_u16_be(bytes, &mut pos)? as usize;
                let channel_metadata_bytes = num_channels
                    .checked_mul(if version == 2 { 10 } else { 6 })
                    .ok_or_else(|| {
                        ImportError::Container("PSD layer channel count overflow".into())
                    })?;
                checked_section_end(
                    pos,
                    channel_metadata_bytes,
                    layer_info_end,
                    "layer channel metadata",
                )?;

                let mut channels_meta = Vec::with_capacity(num_channels);
                for _ in 0..num_channels {
                    let ch_id = read_i16_be(bytes, &mut pos)?;
                    let ch_len = if version == 2 {
                        read_u64_be(bytes, &mut pos)? as usize
                    } else {
                        read_u32_be(bytes, &mut pos)? as usize
                    };
                    channels_meta.push((ch_id, ch_len));
                }

                checked_section_end(pos, 16, layer_info_end, "layer blend record")?;
                let blend_sig = &bytes[pos..pos + 4];
                if blend_sig != b"8BIM" {
                    return Err(ImportError::Container(format!(
                        "Invalid PSD layer blend signature at layer {layer_idx}"
                    )));
                }
                pos += 4;
                let mut blend_key = String::from_utf8_lossy(&bytes[pos..pos + 4]).into_owned();
                pos += 4;
                let opacity = read_u8(bytes, &mut pos)?;
                let clipping = read_u8(bytes, &mut pos)? != 0;
                let flags = read_u8(bytes, &mut pos)?;
                let _filler = read_u8(bytes, &mut pos)?;
                let visible = (flags & 0x02) == 0;

                let extra_len = read_u32_be(bytes, &mut pos)? as usize;
                let extra_end =
                    checked_section_end(pos, extra_len, layer_info_end, "layer extra data")?;

                // Layer mask data
                checked_section_end(pos, 4, extra_end, "layer mask data length")?;
                let mask_data_len = read_u32_be(bytes, &mut pos)? as usize;
                let mask_end =
                    checked_section_end(pos, mask_data_len, extra_end, "layer mask data")?;
                let mask_slice = &bytes[pos..mask_end];
                let mask_info = raster::MaskInfo::parse(mask_slice);
                let has_layer_mask = mask_info.is_some();
                let mut locked = false;
                pos = mask_end;

                // Blending ranges
                if pos.saturating_add(4) <= extra_end {
                    let ranges_len = read_u32_be(bytes, &mut pos)? as usize;
                    pos = checked_section_end(pos, ranges_len, extra_end, "layer blending ranges")?;
                }

                // Pascal string layer name (padded to 4-byte boundary)
                let mut name = format!("Layer {}", layer_idx + 1);
                if pos < extra_end {
                    let name_len = read_u8(bytes, &mut pos)? as usize;
                    let avail = extra_end.saturating_sub(pos).min(name_len);
                    let parsed_name =
                        String::from_utf8_lossy(&bytes[pos..pos + avail]).into_owned();
                    if !parsed_name.is_empty() {
                        name = parsed_name;
                    }
                    let total_pascal = 1 + name_len;
                    let padded = (total_pascal + 3) & !3;
                    pos = checked_section_end(pos, padded - 1, extra_end, "layer Pascal name")?;
                }

                let mut section_divider = PsdSectionDivider::Normal;
                let mut text_data = None;
                let mut has_vector_mask = false;
                let mut vector_mask_paths = None;
                let mut raw_vstk = None;
                let mut is_adjustment_layer = None;
                let mut adjustment = None;
                let mut has_unsupported_adjustment = false;
                let mut is_smart_object = false;
                let mut solid_fill_color: Option<Color> = None;
                let mut gradient_fill: Option<PsdGradientFillData> = None;
                let mut raw_lmfx: Option<&[u8]> = None;
                let mut raw_lfx2: Option<&[u8]> = None;
                let mut raw_lrfx: Option<&[u8]> = None;

                // Additional Layer Information tagged blocks
                while pos.saturating_add(12) <= extra_end {
                    let sig = &bytes[pos..pos + 4];
                    if sig != b"8BIM" && sig != b"8B64" {
                        break;
                    }
                    pos += 4;
                    let mut key_bytes = [0u8; 4];
                    key_bytes.copy_from_slice(&bytes[pos..pos + 4]);
                    pos += 4;
                    let uses_u64_len = version == 2
                        && matches!(
                            &key_bytes,
                            b"LMsk"
                                | b"Lr16"
                                | b"Lr32"
                                | b"Layr"
                                | b"Mt16"
                                | b"Mt32"
                                | b"Mtrn"
                                | b"Alph"
                                | b"FMsk"
                                | b"lnk2"
                                | b"FEid"
                                | b"FXid"
                                | b"PxSD"
                        );
                    let block_len = if uses_u64_len {
                        checked_section_end(pos, 8, extra_end, "PSB 64-bit block length")?;
                        usize::try_from(read_u64_be(bytes, &mut pos)?).map_err(|_| {
                            ImportError::Container("PSB block length overflows usize".into())
                        })?
                    } else {
                        read_u32_be(bytes, &mut pos)? as usize
                    };
                    let block_end = checked_section_end(
                        pos,
                        block_len,
                        extra_end,
                        "additional layer information",
                    )?;
                    let block = &bytes[pos..block_end];

                    match &key_bytes {
                        b"luni" => {
                            if block.len() >= 4 {
                                let char_count =
                                    u32::from_be_bytes([block[0], block[1], block[2], block[3]])
                                        as usize;
                                if let Some(byte_len) = char_count.checked_mul(2)
                                    && let Some(end) = 4usize.checked_add(byte_len)
                                    && end <= block.len()
                                {
                                    let units: Vec<u16> = block[4..end]
                                        .as_chunks::<2>()
                                        .0
                                        .iter()
                                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                                        .filter(|&u| u != 0)
                                        .collect();
                                    let uni_name = String::from_utf16_lossy(&units);
                                    if !uni_name.is_empty() {
                                        name = uni_name;
                                    }
                                }
                            }
                        }
                        b"lspf" if block.len() >= 4 => {
                            // Pixel, position or full protection. Alpha-only protection still permits moving the layer.
                            locked = u32::from_be_bytes(block[..4].try_into().unwrap())
                                & 0x8000_000e
                                != 0;
                        }
                        b"lsct" | b"lsdk" => {
                            if block.len() >= 12 && &block[4..8] == b"8BIM" {
                                blend_key = String::from_utf8_lossy(&block[8..12]).into_owned();
                            }
                            if block.len() >= 4 {
                                let div_type =
                                    u32::from_be_bytes([block[0], block[1], block[2], block[3]]);
                                section_divider = match div_type {
                                    1 => PsdSectionDivider::OpenFolder,
                                    2 => PsdSectionDivider::ClosedFolder,
                                    3 => PsdSectionDivider::BoundingSectionEnd,
                                    _ => PsdSectionDivider::Normal,
                                };
                            }
                        }
                        b"TySh" => text_data = text::parse_tysh_block(block),
                        b"lmfx" => raw_lmfx = Some(block),
                        b"lfx2" => raw_lfx2 = Some(block),
                        b"lrFX" => raw_lrfx = Some(block),
                        b"SoCo" | b"GdFl" | b"vscg" => vector::parse_fill(
                            &key_bytes,
                            block,
                            &mut solid_fill_color,
                            &mut gradient_fill,
                        ),
                        b"vstk" => raw_vstk = Some(block),
                        b"vmsk" | b"vsms" => {
                            has_vector_mask = true;
                            let has_cache =
                                channels_meta.iter().any(|&(id, len)| id == 0 && len > 2);
                            vector_mask_paths =
                                vector::parse_shape_mask(block, width, height, has_cache);
                        }
                        b"SoLd" | b"PlLd" => {
                            is_smart_object = true;
                        }
                        other => {
                            if let Some(adj) = is_adjustment_key(other) {
                                is_adjustment_layer = Some(adj.to_owned());
                                if let Some(op) = parse_psd_adjustment_block(other, block) {
                                    adjustment = Some(op);
                                } else {
                                    has_unsupported_adjustment = true;
                                }
                            }
                        }
                    }

                    // Tagged blocks are padded to even (or 4-byte) boundary
                    let padded_len = (block_len + 1) & !1;
                    pos = checked_section_end(
                        pos,
                        padded_len,
                        extra_end,
                        "additional layer information padding",
                    )?;
                    if pos.saturating_add(6) <= extra_end
                        && bytes[pos..pos + 2] == [0, 0]
                        && (&bytes[pos + 2..pos + 6] == b"8BIM"
                            || &bytes[pos + 2..pos + 6] == b"8B64")
                    {
                        pos += 2;
                    }
                }

                let vector_stroke = raw_vstk
                    .filter(|_| vector_mask_paths.is_some())
                    .map(|block| {
                        vector::parse_stroke(block, &mut solid_fill_color, &mut gradient_fill)
                    })
                    .unwrap_or_default();
                let parsed_effects = if let Some(desc) =
                    raw_lmfx.and_then(parse_versioned_effects_descriptor)
                {
                    convert_effects(desc)
                } else if let Some(desc) = raw_lfx2.and_then(parse_versioned_effects_descriptor) {
                    convert_effects(desc)
                } else if let Some(legacy) =
                    raw_lrfx.and_then(|b| parse_legacy_lrfx_block(b, doc_global_angle))
                {
                    legacy
                } else if raw_lmfx.is_some() || raw_lfx2.is_some() || raw_lrfx.is_some() {
                    PsdParsedLayerEffects {
                        has_unreconstructable_effect: true,
                        approximations: vec![
                            "PSD layer effects block (lfx2/lrFX) was malformed or used an unsupported descriptor version and could not be reconstructed.".to_owned(),
                        ],
                        ..PsdParsedLayerEffects::default()
                    }
                } else {
                    PsdParsedLayerEffects::default()
                };

                pos = extra_end;
                layers.push(PsdLayerRecord {
                    name,
                    top,
                    left,
                    bottom,
                    right,
                    blend_key,
                    opacity,
                    clipping,
                    visible,
                    section_divider,
                    text_data,
                    has_vector_mask,
                    has_layer_mask,
                    locked,
                    mask_info,
                    channel_start: 0,
                    is_adjustment_layer,
                    is_smart_object,
                    filters: parsed_effects.filters,
                    color_overlay_tint: parsed_effects.color_overlay_tint,
                    folder_color_overlay_filter: parsed_effects.folder_color_overlay_filter,
                    effects_approximations: parsed_effects.approximations,
                    solid_fill_color,
                    gradient_fill,
                    vector_mask_paths,
                    vector_stroke,
                    adjustment,
                    has_unsupported_adjustment,
                    channels_meta,
                    rgba_pixels: None,
                });
            }

            // The public parser returns RGBA planes. Import instead records the channel
            // offsets and decodes each layer just before encoding its project resource.
            // A mask, blend mode or effect must never collapse the rest of the timeline.
            if decode_plan == PsdDecodePlan::Automatic
                && has_composite
                && !layers.is_empty()
                && !layers.iter().any(|l| {
                    l.section_divider == PsdSectionDivider::Normal
                        && (l.text_data.is_some()
                            || l.solid_fill_color.is_some()
                            || l.gradient_fill.is_some()
                            || (depth == 8
                                && matches!(color_mode, 1 | 3)
                                && l.width() != 0
                                && l.height() != 0
                                && l.channels_meta.iter().any(|&(id, len)| id == 0 && len > 2)))
                })
                && let Some(merged) = decode_merged(
                    &header,
                    &bytes[layer_mask_end..],
                    merged_transparency,
                    merged_transparency,
                    0,
                    &mut decode_report,
                )
            {
                decode_report.used_merged_appearance = true;
                return Ok((header, layers, Some(merged), decode_report));
            }
            for layer in &mut layers {
                layer.channel_start = pos;
                if decode_plan != PsdDecodePlan::All {
                    for &(_, len) in &layer.channels_meta {
                        pos = checked_section_end(
                            pos,
                            len,
                            layer_info_end,
                            "layer channel image data",
                        )?;
                    }
                    continue;
                }
                let lw = layer.width() as usize;
                let lh = layer.height() as usize;
                let pixel_count = portable_pixel_count(lw, lh);
                let relevant_channels: BTreeSet<i16> = layer
                    .channels_meta
                    .iter()
                    .map(|(channel, _)| *channel)
                    .filter(|channel| (-1..=2).contains(channel))
                    .collect();
                let transient_bytes = pixel_count
                    .and_then(|pixels| {
                        pixels.checked_mul(4usize.saturating_add(relevant_channels.len()))
                    })
                    .and_then(|bytes| retained_decoded_bytes.checked_add(bytes));
                let within_budget =
                    transient_bytes.is_some_and(|total| total <= MAX_PSD_DECODE_BYTES);
                let should_decode =
                    pixel_count.is_some() && !relevant_channels.is_empty() && within_budget;
                let mut decoded_channels = BTreeMap::new();
                for &(ch_id, ch_len) in &layer.channels_meta {
                    let end = checked_section_end(
                        pos,
                        ch_len,
                        layer_info_end,
                        "layer channel image data",
                    )?;
                    let slice = &bytes[pos..end];
                    pos = end;
                    if should_decode
                        && relevant_channels.contains(&ch_id)
                        && let Ok(plane) = decode_channel_slice(slice, lw, lh, version)
                    {
                        decoded_channels.insert(ch_id, plane);
                    }
                }
                if should_decode && !decoded_channels.is_empty() {
                    let rgba = combine_channels_to_rgba(lw, lh, color_mode, &decoded_channels);
                    retained_decoded_bytes = retained_decoded_bytes.saturating_add(rgba.len());
                    layer.rgba_pixels = Some(rgba);
                }
            }
        }
    }

    let composite_rgba = if has_composite
        && (matches!(
            decode_plan,
            PsdDecodePlan::All | PsdDecodePlan::CompositeOnly
        ) || layers.is_empty())
    {
        // Layerless RGBA exports use the first extra plane for transparency. Layered
        // PSDs explicitly signal merged transparency with a negative layer count.
        decode_merged(
            &header,
            &bytes[layer_mask_end..],
            merged_transparency || layers.is_empty(),
            merged_transparency,
            retained_decoded_bytes,
            &mut decode_report,
        )
    } else {
        None
    };
    Ok((header, layers, composite_rgba, decode_report))
}

/// Import a `.psd` / `.psb` binary into an existing [`Project`] with explicit [`PsdImportOptions`].
///
/// Emits location-aware [`crate::Diagnostic`] entries in [`ImportReport`]:
/// - `psd-unsupported-blend-mode`
/// - `psd-layer-effect-approximated`
/// - `psd-adjustment-layer-approximated`
/// - `psd-vector-mask-approximated` / `psd-vector-stroke-approximated`
/// - `psd-smart-object-rasterized`
/// - `psd-text-outlines-approximated`
/// - `psd-composite-bitmap-too-large` / `psd-layer-bitmap-too-large`
/// - `psd-composite-pixels-unavailable` / `psd-layer-pixels-unavailable`
/// - `psd-composite-decode-budget-exceeded` / `psd-layers-resampled`
pub fn import_psd_into_project(
    project: &mut Project,
    bytes: &[u8],
    source_name: &str,
    options: &PsdImportOptions,
) -> Result<ImportReport, ImportError> {
    let mut candidate = project.clone();
    let report = import_psd_into_project_inner(&mut candidate, bytes, source_name, options)?;
    candidate.validate().map_err(|error| {
        ImportError::Container(format!("PSD import produced an invalid project: {error}"))
    })?;
    *project = candidate;
    Ok(report)
}

fn import_psd_into_project_inner(
    project: &mut Project,
    bytes: &[u8],
    source_name: &str,
    options: &PsdImportOptions,
) -> Result<ImportReport, ImportError> {
    let decode_plan = match options.layer_mapping {
        PsdLayerMapping::FlattenComposite => PsdDecodePlan::CompositeOnly,
        PsdLayerMapping::Automatic => PsdDecodePlan::Automatic,
        _ => PsdDecodePlan::LayersWithCompositeFallback,
    };
    let (header, mut psd_layers, composite_rgba, decode_report) =
        parse_psd_document_with_plan(bytes, decode_plan)?;
    let mut report = ImportReport {
        source: source_name.to_owned(),
        format: ImportFormat::Unknown,
        version: Some(if header.version == 2 {
            "PSB v2".to_owned()
        } else {
            "PSD v1".to_owned()
        }),
        can_import: false,
        statistics: Statistics::default(),
        diagnostics: Vec::new(),
        binary_fla: None,
        swf: None,
        swc: None,
    };

    if options.resize_stage_to_canvas {
        project.width = header.width.clamp(1, 65535);
        project.height = header.height.clamp(1, 65535);
    }

    let mapping = if options.layer_mapping == PsdLayerMapping::Automatic {
        if decode_report.used_merged_appearance {
            report.warning("psd-merged-appearance", source_name, format!(
                "Used the saved Photoshop composite because none of the {} layer records provided usable artwork.", psd_layers.len()
            ));
            PsdLayerMapping::FlattenComposite
        } else {
            PsdLayerMapping::TimelineLayers
        }
    } else {
        options.layer_mapping
    };
    // Handle FlattenComposite or 0-layer PSDs
    if mapping == PsdLayerMapping::FlattenComposite || psd_layers.is_empty() {
        let mut elements = Vec::new();
        if let Some(rgba) = composite_rgba {
            if options.resize_stage_to_canvas
                && rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] < 255)
            {
                project.background[3] = 0;
            }
            append_composite(project, &mut elements, source_name, header.width, 0, &rgba)?;
        } else {
            let (code, reason) = if portable_pixel_count(
                header.width as usize,
                header.height as usize,
            )
            .is_none()
            {
                (
                    "psd-composite-bitmap-too-large",
                    format!(
                        "PSD composite {}x{} exceeds the portable {}x{} bitmap limit.",
                        header.width, header.height, MAX_BITMAP_DIMENSION, MAX_BITMAP_DIMENSION
                    ),
                )
            } else if decode_report.composite_budget_skipped {
                (
                    "psd-composite-decode-budget-exceeded",
                    format!(
                        "PSD composite exceeded the {} MiB decode budget.",
                        MAX_PSD_DECODE_BYTES / (1024 * 1024)
                    ),
                )
            } else {
                ("psd-composite-pixels-unavailable", "The saved composite is missing, unreadable or outside the supported 8-bit RGB/grayscale raw or RLE formats.".to_owned())
            };
            report.warning(
                code,
                source_name,
                format!("{reason} Inserted an explicit vector placeholder."),
            );
            elements.push(Element {
                id: new_id("element"),
                name: format!("{source_name} Composite placeholder"),
                kind: ElementKind::Rectangle {
                    width: f64::from(header.width),
                    height: f64::from(header.height),
                    fill: [180, 180, 180, 255],
                    stroke: [255; 4],
                    stroke_width: 1.0,
                },
                ..Default::default()
            });
        }
        report.statistics.elements = elements.len();
        let layer = Layer {
            id: new_id("layer"),
            name: "PSD Composite".to_owned(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        };
        let root_id = project.root.clone();
        if let Some(root) = project.symbol_mut(&root_id) {
            if crate::timeline_has_single_pristine_blank_layer(&root.timeline) {
                root.timeline.layers = vec![layer];
            } else {
                root.timeline.layers.push(layer);
            }
        }
        report.statistics.layers = 1;
        report.statistics.keyframes = 1;
        project.format_version = project.format_version.max(3);
        project.upgrade_format_for_features();
        report.can_import = true;
        return Ok(report);
    }

    // PSD and NeoFlash both store bottom-to-top. Compute folder ancestry first, resolve
    // clipped and unclipped adjustment layers, identify clipping mask bases, and then walk
    // top-to-bottom to attach children to folders before restoring bottom-to-top paint order.
    let layer_ids: Vec<String> = (0..psd_layers.len()).map(|_| new_id("layer")).collect();

    let mut parent_folder_of: Vec<Option<usize>> = vec![None; psd_layers.len()];
    {
        let mut f_stack: Vec<usize> = Vec::new();
        for i in (0..psd_layers.len()).rev() {
            match psd_layers[i].section_divider {
                PsdSectionDivider::OpenFolder | PsdSectionDivider::ClosedFolder => {
                    parent_folder_of[i] = f_stack.last().copied();
                    f_stack.push(i);
                }
                PsdSectionDivider::BoundingSectionEnd => {
                    let _ = f_stack.pop();
                }
                PsdSectionDivider::Normal => {
                    parent_folder_of[i] = f_stack.last().copied();
                }
            }
        }
    }

    let isolated_scope_ancestor =
        |idx: usize, layers_ref: &[PsdLayerRecord], parents: &[Option<usize>]| -> Option<usize> {
            let mut cur = parents[idx];
            while let Some(f_idx) = cur {
                if layers_ref[f_idx].blend_key != "pass" {
                    return Some(f_idx);
                }
                cur = parents[f_idx];
            }
            None
        };

    let has_folder_ancestor =
        |idx: usize, target_folder: usize, parents: &[Option<usize>]| -> bool {
            let mut cur = parents[idx];
            while let Some(f_idx) = cur {
                if f_idx == target_folder {
                    return true;
                }
                cur = parents[f_idx];
            }
            false
        };

    let visible = raster::effective_visibility(&psd_layers, &parent_folder_of);
    let mut raster_plan = raster::Plan::new(
        bytes,
        &header,
        &psd_layers,
        &visible,
        options,
        project,
        &mut report,
    )?;
    if options.resize_stage_to_canvas {
        project.background[3] = 0;
    }
    let mut consumed_adjustment_layers: BTreeSet<usize> = BTreeSet::new();
    let mut unclipped_folder_adjustments: BTreeMap<usize, FilterSpec> = BTreeMap::new();
    {
        let mut current_adj_base: Option<usize> = None;
        for i in 0..psd_layers.len() {
            if psd_layers[i].section_divider != PsdSectionDivider::Normal {
                current_adj_base = None;
                continue;
            }
            if !options.import_hidden_layers && !visible[i] {
                if !psd_layers[i].clipping && psd_layers[i].adjustment.is_none() {
                    current_adj_base = None;
                }
                continue;
            }
            if let Some(adj_op) = psd_layers[i].adjustment.clone() {
                let adj_vis = visible[i];
                let masked = psd_layers[i].has_layer_mask;
                if masked {
                    report.warning("psd-masked-adjustment",format!("{source_name}::{}",psd_layers[i].name),
                        "Masked color correction is baked into the affected raster layers when visible.");
                }
                let w = (f64::from(psd_layers[i].opacity) / 255.0).clamp(0.0, 1.0);
                if psd_layers[i].clipping {
                    if let Some(base_idx) = current_adj_base {
                        if !masked
                            && let Some(mut spec) = adj_op.filter_spec(w)
                            && psd_layers[base_idx].filters.len() < MAX_OBJECT_FILTERS
                        {
                            spec.set_enabled(adj_vis);
                            psd_layers[base_idx].filters.push(spec);
                        } else if adj_vis && w > 0.0 {
                            raster_plan.adjust(base_idx, i);
                            if !masked {
                                adj_op.apply_to_layer(&mut psd_layers[base_idx], w);
                            }
                        }
                    }
                    consumed_adjustment_layers.insert(i);
                } else {
                    current_adj_base = None;
                    if !masked
                        && let Some(mut spec) = adj_op.filter_spec(w)
                        && matches!(
                            mapping,
                            PsdLayerMapping::TimelineLayers | PsdLayerMapping::MovieClipSymbols
                        )
                    {
                        spec.set_enabled(adj_vis);
                        unclipped_folder_adjustments.insert(i, spec);
                    } else {
                        if adj_vis && w > 0.0 {
                            let iso_folder =
                                isolated_scope_ancestor(i, &psd_layers, &parent_folder_of);
                            for (k, layer_k) in psd_layers[..i].iter_mut().enumerate() {
                                if layer_k.section_divider != PsdSectionDivider::Normal
                                    || layer_k.adjustment.is_some()
                                {
                                    continue;
                                }
                                if let Some(req_f) = iso_folder
                                    && !has_folder_ancestor(k, req_f, &parent_folder_of)
                                {
                                    continue;
                                }
                                if !masked
                                    && mapping == PsdLayerMapping::Keyframes
                                    && let Some(spec) = adj_op.filter_spec(w)
                                    && layer_k.filters.len() < MAX_OBJECT_FILTERS
                                {
                                    layer_k.filters.push(spec);
                                } else {
                                    raster_plan.adjust(k, i);
                                    if !masked {
                                        adj_op.apply_to_layer(layer_k, w);
                                    }
                                }
                            }
                        }
                        consumed_adjustment_layers.insert(i);
                    }
                }
            } else if psd_layers[i].has_unsupported_adjustment {
                let has_own_visuals = psd_layers[i].text_data.is_some()
                    || raster_plan.has_pixels(i)
                    || psd_layers[i].solid_fill_color.is_some()
                    || psd_layers[i].gradient_fill.is_some();
                if !has_own_visuals {
                    consumed_adjustment_layers.insert(i);
                } else if !psd_layers[i].clipping {
                    current_adj_base = Some(i);
                }
            } else if !psd_layers[i].clipping {
                current_adj_base = Some(i);
            }
        }
    }

    let mut clipping_base_for: BTreeMap<usize, usize> = BTreeMap::new();
    let mut is_clipping_base: std::collections::HashSet<usize> = std::collections::HashSet::new();

    if options.preserve_clipping_masks
        && matches!(
            mapping,
            PsdLayerMapping::TimelineLayers | PsdLayerMapping::MovieClipSymbols
        )
    {
        let mut current_base: Option<usize> = None;
        for (i, rec) in psd_layers.iter().enumerate() {
            if rec.section_divider != PsdSectionDivider::Normal {
                current_base = None;
                continue;
            }
            if !options.import_hidden_layers && !visible[i] {
                continue;
            }
            if consumed_adjustment_layers.contains(&i)
                || unclipped_folder_adjustments.contains_key(&i)
            {
                if !rec.clipping {
                    current_base = None;
                }
                continue;
            }
            if !rec.clipping {
                current_base = Some(i);
            } else if let Some(base_idx) = current_base {
                clipping_base_for.insert(i, base_idx);
                is_clipping_base.insert(base_idx);
            }
        }
    }

    let clipping_ids: BTreeMap<_, _> = is_clipping_base
        .iter()
        .map(|&i| (i, new_id("layer")))
        .collect();
    let mut built_layers = Vec::new();
    let mut keyframe_mode_frames: Vec<(String, Element, Vec<ElementVectorEffects>)> = Vec::new();
    let mut folder_stack: Vec<String> = Vec::new();
    let mut adj_wrapper_stack: Vec<(usize, String)> = Vec::new();

    // Walk top-to-bottom (reverse of PSD bottom-to-top array)
    for (i, rec) in psd_layers.iter().enumerate().rev() {
        let loc = format!("{source_name}::{}", rec.name);

        if rec.section_divider == PsdSectionDivider::BoundingSectionEnd {
            let cur_depth = folder_stack.len();
            while adj_wrapper_stack
                .last()
                .is_some_and(|(d, _)| *d == cur_depth)
            {
                let _ = adj_wrapper_stack.pop();
            }
            folder_stack.pop();
            continue;
        }

        if !options.import_hidden_layers && !visible[i] {
            if matches!(
                rec.section_divider,
                PsdSectionDivider::OpenFolder | PsdSectionDivider::ClosedFolder
            ) {
                folder_stack.push(layer_ids[i].clone());
            }
            continue;
        }

        for approx_msg in &rec.effects_approximations {
            report.warning(
                "psd-layer-effect-approximated",
                loc.clone(),
                approx_msg.clone(),
            );
        }

        let active_parent_id = {
            let cur_depth = folder_stack.len();
            if let Some((_, wid)) = adj_wrapper_stack.last().filter(|(d, _)| *d == cur_depth) {
                Some(wid.clone())
            } else {
                folder_stack.last().cloned()
            }
        };

        if let Some(adj_spec) = unclipped_folder_adjustments.remove(&i) {
            let wrapper_id = layer_ids[i].clone();
            let (adj_blend, exact_adj_blend) = if options.preserve_blend_modes {
                map_psd_blend_mode(&rec.blend_key)
            } else {
                (BlendMode::Normal, true)
            };
            if options.preserve_blend_modes && !exact_adj_blend {
                report.warning(
                    "psd-unsupported-blend-mode",
                    loc.clone(),
                    format!(
                        "PSD adjustment layer blend mode '{}' is not natively supported; approximated as '{}'.",
                        rec.blend_key,
                        adj_blend.label()
                    ),
                );
            }
            let mut folder_filters = rec.filters.clone();
            if folder_filters.len() < MAX_OBJECT_FILTERS {
                folder_filters.push(adj_spec);
            }
            built_layers.push(Layer {
                id: wrapper_id.clone(),
                name: rec.name.clone(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: Vec::new(),
                    ..Keyframe::default()
                }],
                properties: LayerProperties {
                    role: LayerRole::Folder,
                    parent: active_parent_id,
                    collapsed: false,
                    blend_mode: adj_blend,
                    filters: folder_filters,
                    ..LayerProperties::default()
                },
            });
            report.statistics.layers += 1;
            report.statistics.keyframes += 1;
            adj_wrapper_stack.push((folder_stack.len(), wrapper_id));
            continue;
        }

        if consumed_adjustment_layers.contains(&i) {
            if rec.has_unsupported_adjustment
                && let Some(adj_kind) = &rec.is_adjustment_layer
            {
                report.warning(
                    "psd-adjustment-layer-approximated",
                    loc,
                    format!(
                        "PSD adjustment layer '{adj_kind}' was malformed or unsupported and could not be reconstructed."
                    ),
                );
            }
            continue;
        }

        if matches!(
            rec.section_divider,
            PsdSectionDivider::OpenFolder | PsdSectionDivider::ClosedFolder
        ) {
            let folder_id = layer_ids[i].clone();
            let parent_id = active_parent_id;
            if matches!(
                mapping,
                PsdLayerMapping::TimelineLayers | PsdLayerMapping::MovieClipSymbols
            ) {
                let (folder_blend, exact_folder_blend) = if options.preserve_blend_modes {
                    map_psd_blend_mode(&rec.blend_key)
                } else {
                    (BlendMode::Normal, true)
                };
                if options.preserve_blend_modes && !exact_folder_blend {
                    report.warning(
                        "psd-unsupported-blend-mode",
                        loc.clone(),
                        format!(
                            "PSD folder blend mode '{}' is not natively supported; approximated as '{}'.",
                            rec.blend_key,
                            folder_blend.label()
                        ),
                    );
                }
                let mut folder_filters = rec.filters.clone();
                if let Some(cm) = rec.folder_color_overlay_filter.clone()
                    && cm.validate().is_ok()
                {
                    if folder_filters.len() < MAX_OBJECT_FILTERS {
                        folder_filters.push(cm);
                    } else {
                        report.warning(
                            "psd-layer-effect-approximated",
                            loc.clone(),
                            format!(
                                "PSD group Color Overlay ('SoFi') omitted because the folder already carries {MAX_OBJECT_FILTERS} active filters."
                            ),
                        );
                    }
                }
                built_layers.push(Layer {
                    id: folder_id.clone(),
                    name: rec.name.clone(),
                    visible: rec.visible,
                    locked: rec.locked,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: Vec::new(),
                        ..Keyframe::default()
                    }],
                    properties: LayerProperties {
                        role: LayerRole::Folder,
                        parent: parent_id,
                        collapsed: rec.section_divider == PsdSectionDivider::ClosedFolder,
                        blend_mode: folder_blend,
                        filters: folder_filters,
                        ..LayerProperties::default()
                    },
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
                folder_stack.push(folder_id);
            }
            continue;
        }

        if (rec.width() == 0 || rec.height() == 0)
            && rec.text_data.is_none()
            && rec.solid_fill_color.is_none()
            && rec.gradient_fill.is_none()
            && rec.is_adjustment_layer.is_none()
        {
            if mapping != PsdLayerMapping::Keyframes {
                built_layers.push(Layer {
                    id: layer_ids[i].clone(),
                    name: rec.name.clone(),
                    visible: rec.visible,
                    locked: rec.locked,
                    keyframes: vec![Keyframe::default()],
                    properties: LayerProperties {
                        parent: active_parent_id,
                        ..Default::default()
                    },
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
            }
            continue;
        }
        let mut layer_rgba = raster_plan.decode(i, &psd_layers, &parent_folder_of);
        // Emit fidelity diagnostics for special PSD layer features
        if rec.has_unsupported_adjustment
            && let Some(adj_kind) = &rec.is_adjustment_layer
        {
            report.warning(
                "psd-adjustment-layer-approximated",
                loc.clone(),
                format!(
                    "PSD adjustment layer '{adj_kind}' has no direct runtime equivalent and was approximated."
                ),
            );
        }
        if let Some(message) = rec.vector_stroke.approximation {
            report.warning("psd-vector-stroke-approximated", loc.clone(), message);
        }
        let vector_mask_reconstructed = rec.vector_mask_paths.is_some()
            && (rec.solid_fill_color.is_some() || rec.gradient_fill.is_some())
            && (layer_rgba.is_none() || rec.has_editable_vector_shape());
        if rec.has_vector_mask && !vector_mask_reconstructed {
            report.warning(
                "psd-vector-mask-approximated",
                loc.clone(),
                "PSD vector mask (vmsk/vsms) was approximated into the layer's alpha channel.",
            );
        }
        if rec.is_smart_object {
            report.warning(
                "psd-smart-object-rasterized",
                loc.clone(),
                "PSD Smart Object layer was imported using its rasterized composite pixels.",
            );
        }

        let (mapped_blend, exact_blend) = if options.preserve_blend_modes
            && rec.blend_key == "colr"
            && let Some(data) = layer_rgba.as_mut()
        {
            // Overlay's neutral point is 50% grey. Center the source chroma there
            // to approximate Color without painting over the backdrop's detail.
            for [r, g, b, _] in data.as_chunks_mut::<4>().0 {
                let luma =
                    (77 * i32::from(*r) + 150 * i32::from(*g) + 29 * i32::from(*b) + 128) / 256;
                for ch in [r, g, b] {
                    *ch = (128 + i32::from(*ch) - luma).clamp(0, 255) as u8;
                }
            }
            (BlendMode::Overlay, false)
        } else if options.preserve_blend_modes {
            map_psd_blend_mode(&rec.blend_key)
        } else {
            (BlendMode::Normal, true)
        };
        if options.preserve_blend_modes && !exact_blend {
            report.warning(
                "psd-unsupported-blend-mode",
                loc.clone(),
                format!(
                    "PSD blend mode '{}' is not natively supported; approximated as '{}'.",
                    rec.blend_key,
                    mapped_blend.label()
                ),
            );
        }

        let mut alpha = f64::from(rec.opacity) / 255.;
        let mut parent = parent_folder_of[i];
        while let Some(k) = parent {
            alpha *= f64::from(psd_layers[k].opacity) / 255.;
            parent = parent_folder_of[k];
        }
        let mut element_vector_effects: Vec<ElementVectorEffects> = Vec::new();

        // Build the visual Element for this layer
        let element = if let Some(text_info) = &rec.text_data
            && options.text_handling != PsdTextHandling::RasterizeLayer
            && (!rec.has_layer_mask || layer_rgba.is_none())
        {
            let (kind, transform) = if options.text_handling == PsdTextHandling::VectorOutlines {
                let outlines = text_info.outlines(project);
                report.warning(
                    "psd-text-outlines-approximated",
                    loc.clone(),
                    if outlines.is_some() {
                        "PSD type was outlined using available glyphs. Spacing may differ."
                    } else {
                        "A matching font or single outline style was unavailable. Kept editable text."
                    },
                );
                if let Some(kind) = outlines {
                    let mut transform =
                        Transform::from_matrix(text_info.transform).unwrap_or_default();
                    transform.alpha = alpha;
                    (kind, transform)
                } else {
                    text_info.editable(rec, alpha)
                }
            } else {
                text_info.editable(rec, alpha)
            };
            Element {
                id: new_id("element"),
                name: rec.name.clone(),
                transform,
                blend_mode: mapped_blend,
                kind,
                ..Element::default()
            }
        } else if let Some(gdfl) = &rec.gradient_fill
            && (layer_rgba.is_none() || rec.has_editable_vector_shape())
        {
            let el_id = new_id("element");
            if let Some((cmds, rule)) = rec.vector_mask_paths.clone() {
                let paint_bounds = if gdfl.align_with_layer
                    && let Ok(Some(b)) = path_bounds(&cmds)
                {
                    [
                        b.x_min,
                        b.y_min,
                        (b.x_max - b.x_min).max(1.0),
                        (b.y_max - b.y_min).max(1.0),
                    ]
                } else {
                    [0.0, 0.0, f64::from(header.width), f64::from(header.height)]
                };
                let (fallback, fill_gradient, mesh_opt) = gdfl.build_paint_and_mesh(paint_bounds);
                if let Some(mesh) = mesh_opt {
                    element_vector_effects.push(ElementVectorEffects {
                        element_id: el_id.clone(),
                        vector_mesh: Some(mesh),
                        ..ElementVectorEffects::default()
                    });
                }
                Element {
                    id: el_id,
                    name: rec.name.clone(),
                    transform: Transform {
                        x: 0.0,
                        y: 0.0,
                        alpha,
                        ..Transform::default()
                    },
                    blend_mode: mapped_blend,
                    kind: ElementKind::PaintedPath {
                        commands: cmds,
                        fill_rule: rule,
                        fill: fallback,
                        stroke: rec.vector_stroke.color,
                        fill_gradient,
                        stroke_gradient: None,
                        stroke_width: rec.vector_stroke.width,
                    },
                    ..Element::default()
                }
            } else {
                let (bx, by, bw, bh) = if rec.width() > 0 && rec.height() > 0 {
                    (
                        f64::from(rec.left),
                        f64::from(rec.top),
                        f64::from(rec.width()),
                        f64::from(rec.height()),
                    )
                } else {
                    (0.0, 0.0, f64::from(header.width), f64::from(header.height))
                };
                let cmds = rectangle_path_commands(bw, bh, RectangleOptions::default());
                let paint_bounds = if gdfl.align_with_layer {
                    [0.0, 0.0, bw, bh]
                } else {
                    [-bx, -by, f64::from(header.width), f64::from(header.height)]
                };
                let (fallback, fill_gradient, mesh_opt) = gdfl.build_paint_and_mesh(paint_bounds);
                if let Some(mesh) = mesh_opt {
                    element_vector_effects.push(ElementVectorEffects {
                        element_id: el_id.clone(),
                        vector_mesh: Some(mesh),
                        ..ElementVectorEffects::default()
                    });
                }
                Element {
                    id: el_id,
                    name: rec.name.clone(),
                    transform: Transform {
                        x: bx,
                        y: by,
                        alpha,
                        ..Transform::default()
                    },
                    blend_mode: mapped_blend,
                    kind: ElementKind::PaintedPath {
                        commands: cmds,
                        fill_rule: FillRule::NonZero,
                        fill: fallback,
                        stroke: [0; 4],
                        fill_gradient,
                        stroke_gradient: None,
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }
            }
        } else if let Some(fill_col) = rec.solid_fill_color
            && (layer_rgba.is_none() || rec.has_editable_vector_shape())
        {
            if let Some((cmds, rule)) = rec.vector_mask_paths.clone() {
                Element {
                    id: new_id("element"),
                    name: rec.name.clone(),
                    transform: Transform {
                        x: 0.0,
                        y: 0.0,
                        alpha,
                        ..Transform::default()
                    },
                    blend_mode: mapped_blend,
                    kind: ElementKind::Path {
                        commands: cmds,
                        fill_rule: rule,
                        fill: fill_col,
                        stroke: rec.vector_stroke.color,
                        stroke_width: rec.vector_stroke.width,
                    },
                    ..Element::default()
                }
            } else {
                let (bx, by, bw, bh) = if rec.width() > 0 && rec.height() > 0 {
                    (
                        f64::from(rec.left),
                        f64::from(rec.top),
                        f64::from(rec.width()),
                        f64::from(rec.height()),
                    )
                } else {
                    (0.0, 0.0, f64::from(header.width), f64::from(header.height))
                };
                Element {
                    id: new_id("element"),
                    name: rec.name.clone(),
                    transform: Transform {
                        x: bx,
                        y: by,
                        alpha,
                        ..Transform::default()
                    },
                    blend_mode: mapped_blend,
                    kind: ElementKind::Rectangle {
                        width: bw,
                        height: bh,
                        fill: fill_col,
                        stroke: [0; 4],
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }
            }
        } else if let Some(rgba) = layer_rgba {
            let mut element = raster_plan.place(i, rec, rgba, project, &mut report)?;
            element.transform.alpha = alpha;
            element.blend_mode = mapped_blend;
            element
        } else {
            let code =
                if portable_pixel_count(rec.width() as usize, rec.height() as usize).is_some() {
                    "psd-layer-pixels-unavailable"
                } else {
                    "psd-layer-bitmap-too-large"
                };
            report.warning(code, loc.clone(), format!(
                "PSD layer '{}' ({}x{}) is unreadable or exceeds the safe decode dimensions. Inserted a placeholder.",
                rec.name,rec.width(),rec.height()
            ));
            Element {
                id: new_id("element"),
                name: format!("{} placeholder", rec.name),
                transform: Transform {
                    x: rec.left as f64,
                    y: rec.top as f64,
                    alpha,
                    ..Default::default()
                },
                blend_mode: mapped_blend,
                kind: ElementKind::Rectangle {
                    width: f64::from(rec.width().max(1)).min(1e9),
                    height: f64::from(rec.height().max(1)).min(1e9),
                    fill: [180, 180, 180, 255],
                    stroke: [255; 4],
                    stroke_width: 1.,
                },
                ..Default::default()
            }
        };

        let mut element = element;
        let layer_filters = if matches!(element.kind, ElementKind::Bitmap { .. }) {
            std::mem::take(&mut element.filters)
        } else {
            rec.filters.clone()
        };
        let layer_tint = rec.color_overlay_tint;

        report.statistics.elements += 1;

        match mapping {
            PsdLayerMapping::Keyframes => {
                element.filters = layer_filters;
                if let Some(tint) = layer_tint {
                    element.transform.color_transform = tint;
                }
                keyframe_mode_frames.push((rec.name.clone(), element, element_vector_effects));
            }
            PsdLayerMapping::MovieClipSymbols | PsdLayerMapping::TimelineLayers => {
                let is_mask_base = is_clipping_base.contains(&i);
                let (placed_element, outer_vector_effects) =
                    if mapping == PsdLayerMapping::MovieClipSymbols && !is_mask_base {
                        let sym_id = new_id("symbol");
                        let sym_pos = [element.transform.x, element.transform.y];
                        let mut local_elem = element;
                        local_elem.transform.x = 0.0;
                        local_elem.transform.y = 0.0;
                        let sym = Symbol {
                            id: sym_id.clone(),
                            name: rec.name.clone(),
                            folder: String::new(),
                            kind: SymbolKind::MovieClip,
                            timeline: Timeline {
                                frame_count: 1,
                                layers: vec![Layer {
                                    id: new_id("layer"),
                                    name: rec.name.clone(),
                                    visible: true,
                                    locked: false,
                                    keyframes: vec![Keyframe {
                                        frame: 0,
                                        elements: vec![local_elem],
                                        vector_effects: element_vector_effects,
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
                            Element {
                                id: new_id("element"),
                                name: rec.name.clone(),
                                transform: Transform {
                                    x: sym_pos[0],
                                    y: sym_pos[1],
                                    color_transform: layer_tint.unwrap_or_default(),
                                    ..Transform::default()
                                },
                                blend_mode: mapped_blend,
                                filters: layer_filters,
                                kind: ElementKind::Instance {
                                    symbol_id: sym_id,
                                    playback: InstancePlayback::Independent,
                                },
                                ..Element::default()
                            },
                            Vec::new(),
                        )
                    } else {
                        element.filters = layer_filters;
                        if let Some(tint) = layer_tint {
                            element.transform.color_transform = tint;
                        }
                        (element, element_vector_effects)
                    };

                let mut props = LayerProperties {
                    parent: active_parent_id,
                    blend_mode: mapped_blend,
                    ..LayerProperties::default()
                };
                if is_mask_base {
                    // Photoshop paints the base as well as clipping to its alpha.
                    // NeoFlash mask layers never paint, so share the base's resource
                    // with an independent, locked mask instead of hiding the base.
                    let mut mask = placed_element.clone();
                    mask.id = new_id("element");
                    mask.blend_mode = BlendMode::Normal;
                    mask.filters.clear();
                    let mut effects = outer_vector_effects.clone();
                    for effect in &mut effects {
                        effect.element_id = mask.id.clone();
                    }
                    built_layers.push(Layer {
                        id: clipping_ids[&i].clone(),
                        name: format!("{} · clipping mask", rec.name),
                        visible: rec.visible,
                        locked: true,
                        keyframes: vec![Keyframe {
                            elements: vec![mask],
                            vector_effects: effects,
                            ..Default::default()
                        }],
                        properties: LayerProperties {
                            role: LayerRole::Mask,
                            mask_mode: MaskMode::Alpha,
                            parent: props.parent.clone(),
                            ..Default::default()
                        },
                    });
                    report.statistics.layers += 1;
                    report.statistics.keyframes += 1;
                    report.statistics.elements += 1;
                } else if let Some(&base_idx) = clipping_base_for.get(&i) {
                    props.role = LayerRole::Normal;
                    props.mask = Some(clipping_ids[&base_idx].clone());
                }

                built_layers.push(Layer {
                    id: layer_ids[i].clone(),
                    name: rec.name.clone(),
                    visible: rec.visible,
                    locked: rec.locked,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: vec![placed_element],
                        vector_effects: outer_vector_effects,
                        ..Keyframe::default()
                    }],
                    properties: props,
                });
                report.statistics.layers += 1;
                report.statistics.keyframes += 1;
            }
            PsdLayerMapping::FlattenComposite | PsdLayerMapping::Automatic => unreachable!(),
        }
    }

    let root_id = project.root.clone();
    if mapping == PsdLayerMapping::Keyframes {
        // Keyframes are ordered bottom-to-top in PSD (so Layer 1 is frame 0, Layer 2 is frame 1...)
        keyframe_mode_frames.reverse();
        let mut keyframes = Vec::with_capacity(keyframe_mode_frames.len());
        for (f_idx, (label, elem, vfx)) in keyframe_mode_frames.into_iter().enumerate() {
            keyframes.push(Keyframe {
                frame: f_idx as u32,
                label,
                elements: vec![elem],
                vector_effects: vfx,
                ..Keyframe::default()
            });
            report.statistics.keyframes += 1;
        }
        if keyframes.is_empty() {
            keyframes.push(Keyframe {
                frame: 0,
                elements: Vec::new(),
                ..Keyframe::default()
            });
            report.statistics.keyframes += 1;
        }
        let frame_count = (keyframes.len() as u32).max(1);
        let single_layer = Layer {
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
            if crate::timeline_has_single_pristine_blank_layer(&root.timeline) {
                root.timeline.layers = vec![single_layer];
            } else {
                root.timeline.layers.push(single_layer);
            }
        }
    } else if let Some(root) = project.symbol_mut(&root_id)
        && !built_layers.is_empty()
    {
        // The player paints index zero first. Restore the PSD's bottom-to-top stacking order.
        built_layers.reverse();
        if crate::timeline_has_single_pristine_blank_layer(&root.timeline) {
            root.timeline.layers = built_layers;
        } else {
            root.timeline.layers.extend(built_layers);
        }
    }

    if !project.resources.is_empty() {
        project.format_version = project.format_version.max(3);
    }
    if project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .any(|l| !l.properties.is_default())
    {
        project.format_version = project.format_version.max(4);
    }
    if project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .any(|e| !e.transform.color_transform.is_identity())
    {
        project.format_version = project.format_version.max(5);
    }
    project.upgrade_format_for_features();
    report.can_import = true;
    Ok(report)
}

/// Import a `.psd` / `.psb` binary buffer into a fresh [`Project`].
pub fn import_psd_bytes(
    bytes: &[u8],
    source_name: &str,
    options: &PsdImportOptions,
) -> Result<(Project, ImportReport), ImportError> {
    let mut project = Project::blank();
    if !source_name.trim().is_empty() {
        project.name = source_name.trim().to_owned();
    }
    let report = import_psd_into_project(&mut project, bytes, source_name, options)?;
    Ok((project, report))
}

/// Import a `.psd` / `.psb` file from disk into a fresh [`Project`].
pub fn import_psd_path(
    path: &Path,
    options: &PsdImportOptions,
) -> Result<(Project, ImportReport), ImportError> {
    if std::fs::metadata(path)?.len() > MAX_PSD_FILE_BYTES as u64 {
        return Err(ImportError::Container(format!(
            "PSD/PSB container exceeds the {} MiB file limit",
            MAX_PSD_FILE_BYTES / (1024 * 1024)
        )));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_PSD_FILE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_PSD_FILE_BYTES {
        return Err(ImportError::Container(format!(
            "PSD/PSB container exceeds the {} MiB file limit",
            MAX_PSD_FILE_BYTES / (1024 * 1024)
        )));
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("PSD Document");
    import_psd_bytes(&bytes, name, options)
}

#[cfg(test)]
mod t552_import_audit_tests {
    use super::*;
    use crate::{
        VectorImportOptions, import_clr_palette, import_fxg_into_project, import_svg_into_project,
        import_vector_bytes_with_options,
    };
    use neoflash_core::{Element, ElementKind, Transform};

    fn minimal_one_layer_psd(width: u32, height: u32, layer_name: &str) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"8BPS");
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&[0u8; 6]);
        out.extend_from_slice(&4u16.to_be_bytes());
        out.extend_from_slice(&height.to_be_bytes());
        out.extend_from_slice(&width.to_be_bytes());
        out.extend_from_slice(&8u16.to_be_bytes());
        out.extend_from_slice(&3u16.to_be_bytes()); // RGB
        out.extend_from_slice(&0u32.to_be_bytes()); // Color Mode Data
        out.extend_from_slice(&0u32.to_be_bytes()); // Image Resources

        let px_count = (width * height) as usize;
        let chan_len = (2 + px_count) as u32;
        let mut layer_info = Vec::new();
        layer_info.extend_from_slice(&1i16.to_be_bytes());
        layer_info.extend_from_slice(&0i32.to_be_bytes());
        layer_info.extend_from_slice(&0i32.to_be_bytes());
        layer_info.extend_from_slice(&(height as i32).to_be_bytes());
        layer_info.extend_from_slice(&(width as i32).to_be_bytes());
        layer_info.extend_from_slice(&4u16.to_be_bytes());
        for cid in [-1i16, 0, 1, 2] {
            layer_info.extend_from_slice(&cid.to_be_bytes());
            layer_info.extend_from_slice(&chan_len.to_be_bytes());
        }
        layer_info.extend_from_slice(b"8BIMnorm");
        layer_info.extend_from_slice(&[255, 0, 0, 0]);

        let mut extra = Vec::new();
        extra.extend_from_slice(&0u32.to_be_bytes()); // mask
        extra.extend_from_slice(&0u32.to_be_bytes()); // blending ranges
        let nb = layer_name.as_bytes();
        extra.push(nb.len() as u8);
        extra.extend_from_slice(nb);
        while !extra.len().is_multiple_of(4) {
            extra.push(0);
        }
        layer_info.extend_from_slice(&(extra.len() as u32).to_be_bytes());
        layer_info.extend_from_slice(&extra);

        for val in [255u8, 200, 100, 50] {
            layer_info.extend_from_slice(&0u16.to_be_bytes());
            layer_info.resize(layer_info.len() + px_count, val);
        }
        if !layer_info.len().is_multiple_of(2) {
            layer_info.push(0);
        }

        let mut lmi = Vec::new();
        lmi.extend_from_slice(&(layer_info.len() as u32).to_be_bytes());
        lmi.extend_from_slice(&layer_info);
        lmi.extend_from_slice(&0u32.to_be_bytes()); // global mask
        out.extend_from_slice(&(lmi.len() as u32).to_be_bytes());
        out.extend_from_slice(&lmi);

        out.extend_from_slice(&0u16.to_be_bytes()); // raw composite
        out.resize(out.len() + px_count * 4, 255);
        out
    }

    #[test]
    fn t552_utf8_char_boundaries_dtd_rejection_and_psd_into_existing_project() {
        // 1. Multibyte UTF-8 near tag/color slices never panics across EPS, SVG, FXG, or CLR.
        let eps_utf8 = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n€€BeginDocument€€\n0 0 moveto 50 50 lineto stroke\n%%EOF\n";
        let _ = import_vector_bytes_with_options(
            eps_utf8.as_bytes(),
            "utf8.eps",
            &VectorImportOptions::default(),
        );

        let mut svg_proj = Project::blank();
        let svg_utf8 = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="10" height="10" fill="#€€"/></svg>"##;
        assert!(
            import_svg_into_project(
                &mut svg_proj,
                svg_utf8,
                "utf8.svg",
                &VectorImportOptions::default()
            )
            .is_ok()
        );

        // 2. DTD / entity declarations are rejected (`allow_dtd: false`).
        let svg_dtd = r#"<!DOCTYPE svg [ <!ENTITY xxe "boom"> ]><svg xmlns="http://www.w3.org/2000/svg"><text>&xxe;</text></svg>"#;
        assert!(
            import_svg_into_project(
                &mut Project::blank(),
                svg_dtd,
                "dtd.svg",
                &VectorImportOptions::default()
            )
            .is_err()
        );

        let fxg_utf8 = r##"<Graphic version="2.0" xmlns="http://ns.adobe.com/fxg/2008"><Rect width="10" height="10"><fill><SolidColor color="#€€"/></fill></Rect></Graphic>"##;
        assert!(import_fxg_into_project(&mut Project::blank(), fxg_utf8, "utf8.fxg").is_ok());

        let clr_utf8 = "NSColorList\n#€€\n";
        let _ = import_clr_palette(clr_utf8.as_bytes(), "clr");

        // 3. `import_psd_into_project` into a project that already has authored artwork preserves existing layers!
        let mut proj = Project::blank();
        let root_id = proj.root.clone();
        {
            let root = proj.symbol_mut(&root_id).unwrap();
            root.timeline.layers[0].name = "Existing Stage Layer".into();
            root.timeline.layers[0].keyframes[0].elements.push(Element {
                id: "existing_rect".into(),
                name: "bg_rect".into(),
                transform: Transform::default(),
                kind: ElementKind::Rectangle {
                    width: 50.0,
                    height: 50.0,
                    fill: [10, 20, 30, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Element::default()
            });
        }
        let psd_bytes = minimal_one_layer_psd(8, 8, "ImportedPsdLayer");
        import_psd_into_project(
            &mut proj,
            &psd_bytes,
            "overlay.psd",
            &PsdImportOptions::default(),
        )
        .expect("import psd into existing project");
        let layers = &proj.symbol(&root_id).unwrap().timeline.layers;
        assert_eq!(
            layers.len(),
            2,
            "existing layer must be preserved alongside imported PSD layer"
        );
        assert_eq!(layers[0].name, "Existing Stage Layer");
        assert_eq!(layers[0].keyframes[0].elements[0].id, "existing_rect");
        assert_eq!(layers[1].name, "ImportedPsdLayer");
    }
}
