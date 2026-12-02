//! Bulk transfer and original CPU image pipeline. All mutation remains in the
//! premultiplied arena; temporary rasters and PNG output have separate bounds.
use super::*;
use crate::{ColorTransform, FilterSpec, filter_padding};
use image::{ExtendedColorType, ImageEncoder};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BitmapRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
impl BitmapRect {
    fn clipped(self, b: &Buffer) -> (usize, usize, usize, usize) {
        clip(self.x, self.y, self.width, self.height, b.width, b.height)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct PixelWrite {
    pub consumed: usize,
    pub complete: bool,
}
impl PixelArena {
    pub(crate) fn histogram(
        &self,
        r: &PixelRef,
        rect: Option<BitmapRect>,
    ) -> Result<Vec<Vec<u32>>, BitmapError> {
        let b = self.live(r)?;
        let (x0, y0, x1, y1) = rect.map_or((0, 0, b.width as usize, b.height as usize), |r| {
            r.clipped(b)
        });
        let mut counts = vec![vec![0u32; 256]; 4];
        let pixels = b.pixels.as_ref().unwrap();
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * b.width as usize + x) * 4;
                let p = straight(&pixels[i..i + 4]);
                for c in 0..4 {
                    counts[c][usize::from(p[c])] += 1;
                }
            }
        }
        Ok(counts)
    }
    pub(crate) fn get_pixels(
        &self,
        r: &PixelRef,
        rect: BitmapRect,
        little: bool,
    ) -> Result<Vec<u8>, BitmapError> {
        let b = self.live(r)?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        let mut result = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * b.width as usize + x) * 4;
                let p = straight(&b.pixels.as_ref().unwrap()[i..i + 4]);
                let word = u32::from_be_bytes([p[3], p[0], p[1], p[2]]);
                result.extend_from_slice(&if little {
                    word.to_le_bytes()
                } else {
                    word.to_be_bytes()
                });
            }
        }
        Ok(result)
    }
    pub(crate) fn set_pixels(
        &mut self,
        r: &PixelRef,
        rect: BitmapRect,
        bytes: &[u8],
        little: bool,
    ) -> Result<PixelWrite, BitmapError> {
        if bytes.len() > 64 * 1024 * 1024 {
            return Err(error("pixel input exceeds 64 MiB"));
        }
        let b = self.live_mut(r)?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        let count = (x1 - x0) * (y1 - y0);
        let available = count.min(bytes.len() / 4);
        for (index, word) in bytes.as_chunks::<4>().0.iter().take(available).enumerate() {
            let x = x0 + index % (x1 - x0);
            let y = y0 + index / (x1 - x0);
            let color = if little {
                u32::from_le_bytes(*word)
            } else {
                u32::from_be_bytes(*word)
            };
            let i = (y * b.width as usize + x) * 4;
            b.pixels.as_mut().unwrap()[i..i + 4].copy_from_slice(&premul(color, b.transparent));
        }
        if available > 0 {
            b.revision += 1;
        }
        // The caller advances its ByteArray by consumed, then reports EOFError.
        // A trailing incomplete word is not consumed, matching readUnsignedInt.
        Ok(PixelWrite {
            consumed: available * 4,
            complete: available == count,
        })
    }
    pub(crate) fn color_transform(
        &mut self,
        r: &PixelRef,
        rect: BitmapRect,
        color: ColorTransform,
    ) -> Result<(), BitmapError> {
        color.validate().map_err(|e| BitmapError(e.to_string()))?;
        let b = self.live_mut(r)?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * b.width as usize + x) * 4;
                let p = color.apply(straight(&b.pixels.as_ref().unwrap()[i..i + 4]));
                b.pixels.as_mut().unwrap()[i..i + 4].copy_from_slice(&premul(
                    u32::from_be_bytes([p[3], p[0], p[1], p[2]]),
                    b.transparent,
                ));
            }
        }
        if x1 > x0 && y1 > y0 {
            b.revision += 1;
        }
        Ok(())
    }
    pub(crate) fn generate_filter_rect(
        &self,
        r: &PixelRef,
        rect: BitmapRect,
        filter: &FilterSpec,
    ) -> Result<BitmapRect, BitmapError> {
        let b = self.live(r)?;
        let pad =
            filter_padding(std::slice::from_ref(filter)).map_err(|e| BitmapError(e.to_string()))?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        if x0 == x1 || y0 == y1 {
            return Ok(BitmapRect {
                x: x0 as i32,
                y: y0 as i32,
                width: 0,
                height: 0,
            });
        }
        Ok(BitmapRect {
            x: x0 as i32 - pad.left as i32,
            y: y0 as i32 - pad.top as i32,
            width: (x1 - x0) as i32 + pad.left as i32 + pad.right as i32,
            height: (y1 - y0) as i32 + pad.top as i32 + pad.bottom as i32,
        })
    }
    pub(crate) fn apply_filter(
        &mut self,
        dst: &PixelRef,
        src: &PixelRef,
        rect: BitmapRect,
        dx: i32,
        dy: i32,
        filter: &FilterSpec,
    ) -> Result<(), BitmapError> {
        let dest = self.live(dst)?;
        let opaque = !dest.transparent;
        if opaque
            && matches!(
                filter,
                FilterSpec::Glow { .. }
                    | FilterSpec::DropShadow { .. }
                    | FilterSpec::Bevel { .. }
                    | FilterSpec::GradientGlow { .. }
                    | FilterSpec::GradientBevel { .. }
            )
        {
            return Err(error(
                "Glow, shadow, bevel and gradient filters require a transparent destination",
            ));
        }
        let affected = self.generate_filter_rect(src, rect, filter)?;
        if affected.width == 0 || affected.height == 0 {
            return Ok(());
        }
        let b = self.live(src)?;
        let pad =
            filter_padding(std::slice::from_ref(filter)).map_err(|e| BitmapError(e.to_string()))?;
        let w = b.width + pad.left + pad.right;
        let h = b.height + pad.top + pad.bottom;
        raster_budget(w, h)?;
        // Include neighbours outside sourceRect; crop only the result. This also
        // makes self-filtering immutable until the entire kernel has succeeded.
        let mut rgba = vec![0; w as usize * h as usize * 4];
        for y in 0..b.height as usize {
            for x in 0..b.width as usize {
                let i = (y * b.width as usize + x) * 4;
                let j = ((y + pad.top as usize) * w as usize + x + pad.left as usize) * 4;
                let mut p = straight(&b.pixels.as_ref().unwrap()[i..i + 4]);
                if opaque && matches!(filter, FilterSpec::Blur { .. }) {
                    p[3] = 255;
                }
                rgba[j..j + 4].copy_from_slice(&p);
            }
        }
        let active_filter = if let Some(mut disp) = filter.as_displacement()
            && let Some(ref map_ref) = disp.map_bitmap
            && disp.map_rgba.is_empty()
        {
            let map_rgba: std::sync::Arc<[u8]> = if let Ok(info) = self.info(map_ref)
                && !info.disposed
                && let Ok(bytes) = self.pixels(map_ref)
            {
                disp.map_width = info.width;
                disp.map_height = info.height;
                bytes.into()
            } else {
                (&[][..]).into()
            };
            crate::filters::RuntimeFilter::Displacement {
                enabled: filter.is_enabled(),
                spec: disp,
                map_rgba,
            }
        } else {
            crate::filters::RuntimeFilter::Spec(filter)
        };
        let result =
            crate::filters::filter_rgba_resolved(w, h, &rgba, std::slice::from_ref(&active_filter))
                .map_err(|e| BitmapError(e.to_string()))?;
        let b = self.live_mut(dst)?;
        let mut changed = false;
        for y in 0..affected.height {
            for x in 0..affected.width {
                let source_x = i64::from(affected.x) + i64::from(x);
                let source_y = i64::from(affected.y) + i64::from(y);
                let target_x = i64::from(dx) + source_x - i64::from(rect.x);
                let target_y = i64::from(dy) + source_y - i64::from(rect.y);
                if target_x < 0
                    || target_y < 0
                    || target_x >= i64::from(b.width)
                    || target_y >= i64::from(b.height)
                {
                    continue;
                }
                let i = ((source_y + i64::from(pad.top)) as usize * w as usize
                    + (source_x + i64::from(pad.left)) as usize)
                    * 4;
                let p = &result[i..i + 4];
                let j = (target_y as usize * b.width as usize + target_x as usize) * 4;
                b.pixels.as_mut().unwrap()[j..j + 4].copy_from_slice(&premul(
                    u32::from_be_bytes([p[3], p[0], p[1], p[2]]),
                    b.transparent,
                ));
                changed = true;
            }
        }
        if changed {
            b.revision += 1;
        }
        Ok(())
    }
    pub(crate) fn encode_png(
        &self,
        r: &PixelRef,
        rect: BitmapRect,
        fast: bool,
    ) -> Result<Vec<u8>, BitmapError> {
        let b = self.live(r)?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        if x0 == x1 || y0 == y1 {
            return Err(error("PNG encoding requires a nonempty clipped rectangle"));
        }
        let mut rgba = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * b.width as usize + x) * 4;
                rgba.extend_from_slice(&straight(&b.pixels.as_ref().unwrap()[i..i + 4]));
            }
        }
        let mut output = BoundedPng(Vec::new());
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        PngEncoder::new_with_quality(
            &mut output,
            if fast {
                CompressionType::Fast
            } else {
                CompressionType::Default
            },
            FilterType::Adaptive,
        )
        .write_image(
            &rgba,
            (x1 - x0) as u32,
            (y1 - y0) as u32,
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| BitmapError(format!("PNG encoding failed: {e}")))?;
        Ok(output.0)
    }
    pub(crate) fn encode_jpeg(
        &self,
        r: &PixelRef,
        rect: BitmapRect,
        quality: u8,
    ) -> Result<Vec<u8>, BitmapError> {
        if !(1..=100).contains(&quality) {
            return Err(error("JPEGEncoderOptions.quality requires 1..=100"));
        }
        let b = self.live(r)?;
        let (x0, y0, x1, y1) = rect.clipped(b);
        if x0 == x1 || y0 == y1 {
            return Err(error("JPEG encoding requires a nonempty clipped rectangle"));
        }
        let mut rgb = Vec::with_capacity((x1 - x0) * (y1 - y0) * 3);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * b.width as usize + x) * 4;
                let px = straight(&b.pixels.as_ref().unwrap()[i..i + 4]);
                rgb.extend_from_slice(&px[..3]);
            }
        }
        let mut output = BoundedPng(Vec::new());
        use image::codecs::jpeg::JpegEncoder;
        JpegEncoder::new_with_quality(&mut output, quality)
            .write_image(
                &rgb,
                (x1 - x0) as u32,
                (y1 - y0) as u32,
                ExtendedColorType::Rgb8,
            )
            .map_err(|e| BitmapError(format!("JPEG encoding failed: {e}")))?;
        Ok(output.0)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_rgba(
        &mut self,
        r: &PixelRef,
        w: u32,
        h: u32,
        rgba: &[u8],
        rect: Option<BitmapRect>,
        expected_revision: &str,
    ) -> Result<(), BitmapError> {
        self.draw_rgba_blended(r, w, h, rgba, rect, expected_revision, "normal")
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_rgba_blended(
        &mut self,
        r: &PixelRef,
        w: u32,
        h: u32,
        rgba: &[u8],
        rect: Option<BitmapRect>,
        expected_revision: &str,
        blend_mode: &str,
    ) -> Result<(), BitmapError> {
        if blend_mode == "shader" {
            return Err(error(
                "BlendMode.SHADER requires blendShader bytecode evaluation",
            ));
        }
        if !matches!(
            blend_mode,
            "" | "normal"
                | "layer"
                | "multiply"
                | "screen"
                | "lighten"
                | "darken"
                | "difference"
                | "add"
                | "subtract"
                | "invert"
                | "alpha"
                | "erase"
                | "overlay"
                | "hardlight"
        ) {
            return Err(error("unsupported BlendMode"));
        }
        raster_budget(w, h)?;
        let b = self.live_mut(r)?;
        if b.width != w || b.height != h || rgba.len() != w as usize * h as usize * 4 {
            return Err(error(
                "draw raster must match destination dimensions and RGBA byte length",
            ));
        }
        if b.revision.to_string() != expected_revision {
            return Err(error("draw destination changed during raster capture"));
        }
        let (x0, y0, x1, y1) = rect
            .unwrap_or(BitmapRect {
                x: 0,
                y: 0,
                width: w as i32,
                height: h as i32,
            })
            .clipped(b);
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * w as usize + x) * 4;
                let s = &rgba[i..i + 4];
                let source = premul(u32::from_be_bytes([s[3], s[0], s[1], s[2]]), true);
                let d = &mut b.pixels.as_mut().unwrap()[i..i + 4];
                blend_pixel(d, source, s, blend_mode, b.transparent);
            }
        }
        if x1 > x0 && y1 > y0 {
            b.revision += 1;
        }
        Ok(())
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn draw_rgba_shader(
        &mut self,
        r: &PixelRef,
        w: u32,
        h: u32,
        fg_rgba: &[u8],
        rect: Option<BitmapRect>,
        expected_revision: &str,
        bytecode_base64: &str,
        precision_hint: &str,
        params_json: &str,
    ) -> Result<(), BitmapError> {
        raster_budget(w, h)?;
        let b_check = self.live(r)?;
        if b_check.width != w || b_check.height != h || fg_rgba.len() != w as usize * h as usize * 4
        {
            return Err(error(
                "draw raster must match destination dimensions and RGBA byte length",
            ));
        }
        if b_check.revision.to_string() != expected_revision {
            return Err(error("draw destination changed during raster capture"));
        }
        let (x0, y0, x1, y1) = rect
            .unwrap_or(BitmapRect {
                x: 0,
                y: 0,
                width: w as i32,
                height: h as i32,
            })
            .clipped(b_check);
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        let mut bx0 = x1;
        let mut by0 = y1;
        let mut bx1 = x0;
        let mut by1 = y0;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * w as usize + x) * 4;
                if fg_rgba[i + 3] > 0 {
                    bx0 = bx0.min(x);
                    by0 = by0.min(y);
                    bx1 = bx1.max(x + 1);
                    by1 = by1.max(y + 1);
                }
            }
        }
        if bx0 >= bx1 || by0 >= by1 {
            return Ok(());
        }
        let sub_w = bx1 - bx0;
        let sub_h = by1 - by0;
        let mut bg_sub = Vec::with_capacity(sub_w * sub_h * 4);
        let mut fg_sub = Vec::with_capacity(sub_w * sub_h * 4);
        let dst_pixels = b_check.pixels.as_ref().unwrap();
        for y in by0..by1 {
            for x in bx0..bx1 {
                let i = (y * w as usize + x) * 4;
                bg_sub.extend_from_slice(&straight(&dst_pixels[i..i + 4]));
                fg_sub.extend_from_slice(&fg_rgba[i..i + 4]);
            }
        }
        let blended = crate::as3_fte_3d::evaluate_blend_shader_rgba(
            &bg_sub,
            &fg_sub,
            sub_w as u32,
            sub_h as u32,
            bytecode_base64,
            precision_hint,
            params_json,
        )
        .map_err(|e| BitmapError(e.to_string()))?;
        let b = self.live_mut(r)?;
        let transparent = b.transparent;
        let dst_mut = b.pixels.as_mut().unwrap();
        for sy in 0..sub_h {
            for sx in 0..sub_w {
                let si = (sy * sub_w + sx) * 4;
                if fg_sub[si + 3] == 0 {
                    continue;
                }
                let di = ((by0 + sy) * w as usize + (bx0 + sx)) * 4;
                let p = &blended[si..si + 4];
                dst_mut[di..di + 4].copy_from_slice(&premul(
                    u32::from_be_bytes([p[3], p[0], p[1], p[2]]),
                    transparent,
                ));
            }
        }
        b.revision += 1;
        Ok(())
    }
}

fn blend_pixel(d: &mut [u8], sp: [u8; 4], s_raw: &[u8], mode: &str, transparent: bool) {
    let sa = u32::from(sp[3]);
    match mode {
        "alpha" => {
            for item in d.iter_mut().take(4) {
                *item = ((u32::from(*item) * sa + 127) / 255) as u8;
            }
        }
        "erase" => {
            let inv = 255 - sa;
            for item in d.iter_mut().take(4) {
                *item = ((u32::from(*item) * inv + 127) / 255) as u8;
            }
        }
        "" | "normal" | "layer" => {
            let inv = 255 - sa;
            for c in 0..4 {
                d[c] = (u32::from(sp[c]) + (u32::from(d[c]) * inv + 127) / 255).min(255) as u8;
            }
        }
        "add" => {
            for c in 0..3 {
                d[c] = (u32::from(d[c]) + u32::from(sp[c])).min(255) as u8;
            }
            d[3] = (sa + (u32::from(d[3]) * (255 - sa) + 127) / 255).min(255) as u8;
        }
        "subtract" => {
            for c in 0..3 {
                d[c] = u32::from(d[c]).saturating_sub(u32::from(sp[c])) as u8;
            }
            d[3] = (sa + (u32::from(d[3]) * (255 - sa) + 127) / 255).min(255) as u8;
        }
        "invert" => {
            for channel in d.iter_mut().take(3) {
                let dc = u32::from(*channel);
                *channel = ((sa * (255 - dc) + (255 - sa) * dc + 127) / 255).min(255) as u8;
            }
            d[3] = (sa + (u32::from(d[3]) * (255 - sa) + 127) / 255).min(255) as u8;
        }
        "screen" => {
            for c in 0..3 {
                let sc = u32::from(sp[c]);
                let dc = u32::from(d[c]);
                d[c] = (sc + dc - (sc * dc + 127) / 255).min(255) as u8;
            }
            d[3] = (sa + (u32::from(d[3]) * (255 - sa) + 127) / 255).min(255) as u8;
        }
        _ => {
            if sa == 0 {
                if !transparent {
                    d[3] = 255;
                }
                return;
            }
            let d_raw = straight(d);
            let da_f = f64::from(d_raw[3]) / 255.0;
            let sa_f = f64::from(s_raw[3]) / 255.0;
            let out_a = sa_f + da_f * (1.0 - sa_f);
            for c in 0..3 {
                let cb = f64::from(d_raw[c]) / 255.0;
                let cs = f64::from(s_raw[c]) / 255.0;
                let mixed = match mode {
                    "multiply" => cb * cs,
                    "lighten" => cb.max(cs),
                    "darken" => cb.min(cs),
                    "difference" => (cb - cs).abs(),
                    "invert" => 1.0 - cb,
                    "overlay" => {
                        if cb <= 0.5 {
                            2.0 * cb * cs
                        } else {
                            1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
                        }
                    }
                    "hardlight" => {
                        if cs <= 0.5 {
                            2.0 * cb * cs
                        } else {
                            1.0 - 2.0 * (1.0 - cb) * (1.0 - cs)
                        }
                    }
                    _ => cs,
                };
                let premul_f =
                    sa_f * (1.0 - da_f) * cs + da_f * (1.0 - sa_f) * cb + sa_f * da_f * mixed;
                d[c] = (premul_f * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            d[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    if !transparent {
        d[3] = 255;
    }
}
fn raster_budget(w: u32, h: u32) -> Result<(), BitmapError> {
    if w == 0
        || h == 0
        || w > 8192
        || h > 8192
        || u64::from(w) * u64::from(h) > crate::MAX_FILTER_PIXELS as u64
    {
        Err(error(
            "image pipeline raster exceeds 4 Mi pixels / 8192 per side",
        ))
    } else {
        Ok(())
    }
}
struct BoundedPng(Vec<u8>);
impl Write for BoundedPng {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > 16 * 1024 * 1024 - self.0.len() {
            return Err(std::io::Error::other("PNG output exceeds 16 MiB"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn operation_to_blend_mode(op: &str) -> &'static str {
    match op {
        "multiply" => "multiply",
        "screen" => "screen",
        "lighten" => "lighten",
        "darken" => "darken",
        "difference" => "difference",
        "lighter" | "add" => "add",
        "subtract" => "subtract",
        "invert" => "invert",
        "destination-in" | "alpha" => "alpha",
        "destination-out" | "erase" => "erase",
        "overlay" => "overlay",
        "hard-light" | "hardlight" => "hardlight",
        _ => "normal",
    }
}

fn invert_affine(m: [f64; 6]) -> Option<[f64; 6]> {
    let det = m[0] * m[3] - m[1] * m[2];
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    Some([
        m[3] * inv,
        -m[1] * inv,
        -m[2] * inv,
        m[0] * inv,
        (m[2] * m[5] - m[3] * m[4]) * inv,
        (m[1] * m[4] - m[0] * m[5]) * inv,
    ])
}

const MAX_RASTER_WORKING_BYTES: usize = 128 * 1024 * 1024;

struct RasterWorkingBudget {
    live_bytes: std::cell::Cell<usize>,
    max_bytes: usize,
}

struct BudgetLease<'a> {
    budget: &'a RasterWorkingBudget,
    bytes: usize,
}

impl Drop for BudgetLease<'_> {
    fn drop(&mut self) {
        self.budget
            .live_bytes
            .set(self.budget.live_bytes.get().saturating_sub(self.bytes));
    }
}

struct TrackedCanvas<'a> {
    buf: Vec<u8>,
    x0: u32,
    y0: u32,
    width: u32,
    height: u32,
    _lease: BudgetLease<'a>,
}

impl RasterWorkingBudget {
    fn new(max_bytes: usize) -> Self {
        Self {
            live_bytes: std::cell::Cell::new(0),
            max_bytes,
        }
    }

    fn reserve(&self, bytes: usize) -> Result<BudgetLease<'_>, BitmapError> {
        let next = self
            .live_bytes
            .get()
            .checked_add(bytes)
            .ok_or_else(|| error("image pipeline working memory overflow"))?;
        if next > self.max_bytes {
            return Err(error(
                "image pipeline nested filter working memory exceeds 128 MiB budget",
            ));
        }
        self.live_bytes.set(next);
        Ok(BudgetLease {
            budget: self,
            bytes,
        })
    }

    fn alloc_canvas(
        &self,
        x0: u32,
        y0: u32,
        width: u32,
        height: u32,
    ) -> Result<TrackedCanvas<'_>, BitmapError> {
        let len = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| error("image pipeline canvas size overflow"))?;
        let lease = self.reserve(len)?;
        Ok(TrackedCanvas {
            buf: vec![0u8; len],
            x0,
            y0,
            width,
            height,
            _lease: lease,
        })
    }
}

impl crate::Player {
    /// Native CPU rasterizer for `RuntimeSnapshot` supporting dynamic `SimpleButton` states,
    /// rotated/skewed transforms, styled strokes (`hairline`, `caps`, `joints`, `miterLimit`,
    /// `pixelHinting`, `scaleMode`), `Extend`/`Reflect`/`Repeat` + `linearRGB` gradients, clips,
    /// filters, and all 14 Flash blend modes (`Layer`, `Alpha`, `Erase`, `Subtract`, `Invert`, etc.).
    pub fn render_snapshot_rgba(
        &self,
        project: &crate::Project,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, BitmapError> {
        let snapshot = self.runtime_snapshot(project);
        self.render_runtime_snapshot_rgba(project, &snapshot, width, height)
    }

    pub fn render_runtime_snapshot_rgba(
        &self,
        project: &crate::Project,
        snapshot: &crate::RuntimeSnapshot,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, BitmapError> {
        use crate::geometry::hit_test_flattened_fill;
        use crate::runtime_graphics::{
            BitmapPaint, LineCaps, LineJoints, LineScaleMode, PreparedStyledStroke,
        };
        use crate::{ElementKind, MaskCoverage, RuntimeDrawItem, RuntimeDrawKind};

        raster_budget(width, height)?;
        let coverage = if snapshot.clips.is_empty() {
            None
        } else {
            MaskCoverage::new(project, &snapshot.clips).ok()
        };

        // Pre-decode each referenced PixelRef once across all draws & alpha clips (`RT-78`).
        let mut bitmap_cache: HashMap<PixelRef, std::sync::Arc<[u8]>> = HashMap::new();
        let mut cache_pixel_ref = |pref: &PixelRef| {
            if !bitmap_cache.contains_key(pref)
                && let Ok(bytes) = self.bitmap_pixels(pref)
            {
                bitmap_cache.insert(pref.clone(), bytes.into());
            }
        };
        for rc in &snapshot.clips {
            if let Some(alpha_comps) = &rc.alpha_components {
                for ac in alpha_comps {
                    if let Some(bp) = &ac.fill_bitmap {
                        cache_pixel_ref(&bp.pixel_ref);
                    }
                }
            }
        }
        for draw in &snapshot.draws {
            match &draw.item.kind {
                RuntimeDrawKind::GradientPath {
                    fill_bitmap,
                    stroke_bitmap,
                    ..
                } => {
                    if let Some(bp) = fill_bitmap {
                        cache_pixel_ref(&bp.pixel_ref);
                    }
                    if let Some(bp) = stroke_bitmap {
                        cache_pixel_ref(&bp.pixel_ref);
                    }
                }
                RuntimeDrawKind::BitmapPixels { pixel_ref, .. } => {
                    cache_pixel_ref(pixel_ref);
                }
                _ => {}
            }
        }

        let sample_rgba = |bytes: &[u8],
                           bw: u32,
                           bh: u32,
                           u: f64,
                           v: f64,
                           repeat: bool,
                           smooth: bool|
         -> [u8; 4] {
            let (fw, fh) = (f64::from(bw), f64::from(bh));
            let fetch = |mut x: i64, mut y: i64| -> [u8; 4] {
                if repeat {
                    x = x.rem_euclid(i64::from(bw));
                    y = y.rem_euclid(i64::from(bh));
                } else {
                    x = x.clamp(0, i64::from(bw) - 1);
                    y = y.clamp(0, i64::from(bh) - 1);
                }
                let idx = (y as usize * bw as usize + x as usize) * 4;
                bytes
                    .get(idx..idx + 4)
                    .map_or([0; 4], |s| [s[0], s[1], s[2], s[3]])
            };
            if !smooth {
                let mut bx = u;
                let mut by = v;
                if repeat {
                    bx = bx.rem_euclid(fw);
                    by = by.rem_euclid(fh);
                } else {
                    bx = bx.clamp(0.0, fw - 1.0);
                    by = by.clamp(0.0, fh - 1.0);
                }
                return fetch(bx.floor() as i64, by.floor() as i64);
            }
            let fx = u - 0.5;
            let fy = v - 0.5;
            let x0 = fx.floor() as i64;
            let y0 = fy.floor() as i64;
            let wx = fx - x0 as f64;
            let wy = fy - y0 as f64;
            let p00 = fetch(x0, y0);
            let p10 = fetch(x0 + 1, y0);
            let p01 = fetch(x0, y0 + 1);
            let p11 = fetch(x0 + 1, y0 + 1);
            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;
            let a = f64::from(p00[3]) * w00
                + f64::from(p10[3]) * w10
                + f64::from(p01[3]) * w01
                + f64::from(p11[3]) * w11;
            if a <= 0.5 {
                return [0; 4];
            }
            let ch = |c: usize| -> u8 {
                let pm = f64::from(p00[c]) * f64::from(p00[3]) * w00
                    + f64::from(p10[c]) * f64::from(p10[3]) * w10
                    + f64::from(p01[c]) * f64::from(p01[3]) * w01
                    + f64::from(p11[c]) * f64::from(p11[3]) * w11;
                (pm / a).round().clamp(0.0, 255.0) as u8
            };
            [ch(0), ch(1), ch(2), a.round().clamp(0.0, 255.0) as u8]
        };

        #[derive(Clone)]
        struct PreparedBitmapSampler {
            bytes: std::sync::Arc<[u8]>,
            width: u32,
            height: u32,
            inv: [f64; 6],
            repeat: bool,
            smoothing: bool,
        }

        let prepare_bitmap_paint = |bp: &BitmapPaint| -> Option<PreparedBitmapSampler> {
            if bp.width == 0 || bp.height == 0 {
                return None;
            }
            let bytes = bitmap_cache.get(&bp.pixel_ref)?.clone();
            let inv = invert_affine(bp.matrix)?;
            Some(PreparedBitmapSampler {
                bytes,
                width: bp.width,
                height: bp.height,
                inv,
                repeat: bp.repeat,
                smoothing: bp.smoothing,
            })
        };

        let sample_prepared_bitmap = |pbp: &PreparedBitmapSampler, lx: f64, ly: f64| -> [u8; 4] {
            let bx = pbp.inv[0] * lx + pbp.inv[2] * ly + pbp.inv[4];
            let by = pbp.inv[1] * lx + pbp.inv[3] * ly + pbp.inv[5];
            sample_rgba(
                &pbp.bytes,
                pbp.width,
                pbp.height,
                bx,
                by,
                pbp.repeat,
                pbp.smoothing,
            )
        };

        let paint_over_pixel = |dst: &mut [u8], straight_src: [u8; 4], clip_a: f64| {
            if straight_src[3] == 0 || clip_a <= 0.0 {
                return;
            }
            let a = (f64::from(straight_src[3]) * clip_a.clamp(0.0, 1.0))
                .round()
                .clamp(0.0, 255.0) as u8;
            if a == 0 {
                return;
            }
            let raw = [straight_src[0], straight_src[1], straight_src[2], a];
            let sp = premul(u32::from_be_bytes([a, raw[0], raw[1], raw[2]]), true);
            blend_pixel(dst, sp, &raw, "normal", true);
        };

        enum PreparedAlphaClipEntry {
            Bitmap {
                inv_m: Option<[f64; 6]>,
                contours: Vec<crate::FlattenedContour>,
                fill_rule: crate::FillRule,
                sampler: Option<PreparedBitmapSampler>,
                ct_mul_a: f64,
                ct_off_a: f64,
                alpha: f64,
            },
            CoverageFallback,
        }

        struct PreparedBitmapClip {
            invert: bool,
            entries: Vec<PreparedAlphaClipEntry>,
        }

        let mut prepared_bitmap_clips: HashMap<&str, PreparedBitmapClip> = HashMap::new();
        for rc in &snapshot.clips {
            if let Some(alpha_comps) = &rc.alpha_components
                && alpha_comps.iter().any(|ac| ac.fill_bitmap.is_some())
            {
                let mut entries = Vec::with_capacity(alpha_comps.len());
                for ac in alpha_comps {
                    if let Some(bp) = &ac.fill_bitmap {
                        let contours =
                            crate::flatten_path(&ac.commands, crate::FlattenOptions::default())
                                .unwrap_or_default();
                        entries.push(PreparedAlphaClipEntry::Bitmap {
                            inv_m: invert_affine(ac.matrix),
                            contours,
                            fill_rule: ac.fill_rule,
                            sampler: prepare_bitmap_paint(bp),
                            ct_mul_a: bp.color_transform.multipliers[3],
                            ct_off_a: bp.color_transform.offsets[3],
                            alpha: ac.alpha.clamp(0.0, 1.0),
                        });
                    } else {
                        entries.push(PreparedAlphaClipEntry::CoverageFallback);
                    }
                }
                prepared_bitmap_clips.insert(
                    rc.id.as_str(),
                    PreparedBitmapClip {
                        invert: rc.invert,
                        entries,
                    },
                );
            }
        }

        let clip_alpha_at = |clip_ids: &[String], deferred: &[String], px: f64, py: f64| -> f64 {
            if clip_ids.is_empty() {
                return 1.0;
            }
            let mut total = 1.0;
            for id in clip_ids {
                if deferred.contains(id) {
                    continue;
                }
                if let Some(pbc) = prepared_bitmap_clips.get(id.as_str()) {
                    let mut comp_complement = 1.0;
                    for entry in &pbc.entries {
                        let ca = match entry {
                            PreparedAlphaClipEntry::Bitmap {
                                inv_m,
                                contours,
                                fill_rule,
                                sampler,
                                ct_mul_a,
                                ct_off_a,
                                alpha,
                            } => {
                                if let (Some(inv), Some(pbp)) = (inv_m, sampler) {
                                    let lx = inv[0] * px + inv[2] * py + inv[4];
                                    let ly = inv[1] * px + inv[3] * py + inv[5];
                                    if hit_test_flattened_fill(contours, *fill_rule, [lx, ly]) {
                                        let rgba = sample_prepared_bitmap(pbp, lx, ly);
                                        let ct_a = (f64::from(rgba[3]) * *ct_mul_a + *ct_off_a)
                                            .clamp(0.0, 255.0)
                                            / 255.0;
                                        ct_a * *alpha
                                    } else {
                                        0.0
                                    }
                                } else {
                                    0.0
                                }
                            }
                            PreparedAlphaClipEntry::CoverageFallback => coverage
                                .as_ref()
                                .map_or(1.0, |cov| cov.alpha(std::slice::from_ref(id), [px, py])),
                        };
                        comp_complement *= 1.0 - ca.clamp(0.0, 1.0);
                    }
                    let union_a = 1.0 - comp_complement;
                    total *= if pbc.invert { 1.0 - union_a } else { union_a };
                } else {
                    total *= coverage
                        .as_ref()
                        .map_or(1.0, |cov| cov.alpha(std::slice::from_ref(id), [px, py]));
                }
                if total <= 0.0 {
                    return 0.0;
                }
            }
            total
        };

        let world_bbox =
            |m: [f64; 6], l: f64, t: f64, r: f64, b: f64, pad: f64| -> (u32, u32, u32, u32) {
                let corners = [[l, t], [r, t], [r, b], [l, b]];
                let mut min_x = f64::INFINITY;
                let mut min_y = f64::INFINITY;
                let mut max_x = f64::NEG_INFINITY;
                let mut max_y = f64::NEG_INFINITY;
                for [cx, cy] in corners {
                    let wx = m[0] * cx + m[2] * cy + m[4];
                    let wy = m[1] * cx + m[3] * cy + m[5];
                    min_x = min_x.min(wx);
                    min_y = min_y.min(wy);
                    max_x = max_x.max(wx);
                    max_y = max_y.max(wy);
                }
                let x0 = (min_x - pad).floor().clamp(0.0, f64::from(width)) as u32;
                let y0 = (min_y - pad).floor().clamp(0.0, f64::from(height)) as u32;
                let x1 = (max_x + pad).ceil().clamp(0.0, f64::from(width)) as u32;
                let y1 = (max_y + pad).ceil().clamp(0.0, f64::from(height)) as u32;
                (x0, y0, x1, y1)
            };

        enum PreparedDrawShape<'a> {
            Skip,
            Rect {
                rw: f64,
                rh: f64,
                sw: f64,
                fill: [u8; 4],
                stroke: [u8; 4],
            },
            Ellipse {
                cx: f64,
                cy: f64,
                sw: f64,
                fill: [u8; 4],
                stroke: [u8; 4],
            },
            VectorPath {
                contours: Vec<crate::FlattenedContour>,
                fill_rule: crate::FillRule,
                has_fill: bool,
                fill: [u8; 4],
                fill_gradient: Option<&'a crate::GradientPaint>,
                fill_bitmap: Option<PreparedBitmapSampler>,
                stroke_geom: Option<PreparedStyledStroke>,
                stroke: [u8; 4],
                stroke_gradient: Option<&'a crate::GradientPaint>,
                stroke_bitmap: Option<PreparedBitmapSampler>,
                hint_dx: f64,
                hint_dy: f64,
            },
            Bitmap {
                bytes: std::sync::Arc<[u8]>,
                bw: u32,
                bh: u32,
                smoothing: bool,
                color_transform: crate::ColorTransform,
            },
        }

        struct PreparedDrawItem<'a> {
            item: &'a RuntimeDrawItem,
            inv: [f64; 6],
            bbox: (u32, u32, u32, u32),
            shape: PreparedDrawShape<'a>,
        }

        let mut prepared_draws: Vec<PreparedDrawItem<'_>> =
            Vec::with_capacity(snapshot.draws.len());
        for item in &snapshot.draws {
            let m = item.item.transform;
            let Some(inv) = invert_affine(m) else {
                prepared_draws.push(PreparedDrawItem {
                    item,
                    inv: [0.0; 6],
                    bbox: (0, 0, 0, 0),
                    shape: PreparedDrawShape::Skip,
                });
                continue;
            };
            let sx = m[0].hypot(m[1]);
            let sy = m[2].hypot(m[3]);
            let avg_scale = ((sx + sy) * 0.5).max(1e-6);

            let (bbox, shape) = match &item.item.kind {
                RuntimeDrawKind::Element(el) => match el {
                    ElementKind::Rectangle {
                        width: rw,
                        height: rh,
                        fill,
                        stroke,
                        stroke_width,
                    } => {
                        let sw = if *stroke_width > 0.0 && stroke[3] > 0 {
                            *stroke_width * 0.5
                        } else {
                            0.0
                        };
                        (
                            world_bbox(m, -sw, -sw, *rw + sw, *rh + sw, 2.0),
                            PreparedDrawShape::Rect {
                                rw: *rw,
                                rh: *rh,
                                sw,
                                fill: *fill,
                                stroke: *stroke,
                            },
                        )
                    }
                    ElementKind::Ellipse {
                        width: ew,
                        height: eh,
                        fill,
                        stroke,
                        stroke_width,
                    } => {
                        if *ew <= 0.0 || *eh <= 0.0 {
                            ((0, 0, 0, 0), PreparedDrawShape::Skip)
                        } else {
                            let sw = if *stroke_width > 0.0 && stroke[3] > 0 {
                                *stroke_width * 0.5
                            } else {
                                0.0
                            };
                            (
                                world_bbox(m, -sw, -sw, *ew + sw, *eh + sw, 2.0),
                                PreparedDrawShape::Ellipse {
                                    cx: *ew * 0.5,
                                    cy: *eh * 0.5,
                                    sw,
                                    fill: *fill,
                                    stroke: *stroke,
                                },
                            )
                        }
                    }
                    ElementKind::Path {
                        commands,
                        fill_rule,
                        fill,
                        stroke,
                        stroke_width,
                    } => {
                        if let Ok(Some(pb)) = crate::geometry::path_bounds(commands)
                            && let Ok(contours) =
                                crate::flatten_path(commands, crate::FlattenOptions::default())
                        {
                            let pad = *stroke_width * sx.max(sy) + 2.0;
                            let has_fill = fill[3] > 0;
                            let stroke_geom = if *stroke_width > 0.0 && stroke[3] > 0 {
                                PreparedStyledStroke::from_contours(
                                    &contours,
                                    *stroke_width,
                                    LineCaps::Round,
                                    LineJoints::Round,
                                    3.0,
                                )
                            } else {
                                None
                            };
                            (
                                world_bbox(m, pb.x_min, pb.y_min, pb.x_max, pb.y_max, pad),
                                PreparedDrawShape::VectorPath {
                                    contours,
                                    fill_rule: *fill_rule,
                                    has_fill,
                                    fill: *fill,
                                    fill_gradient: None,
                                    fill_bitmap: None,
                                    stroke_geom,
                                    stroke: *stroke,
                                    stroke_gradient: None,
                                    stroke_bitmap: None,
                                    hint_dx: 0.0,
                                    hint_dy: 0.0,
                                },
                            )
                        } else {
                            ((0, 0, 0, 0), PreparedDrawShape::Skip)
                        }
                    }
                    ElementKind::PaintedPath {
                        commands,
                        fill_rule,
                        fill,
                        stroke,
                        fill_gradient,
                        stroke_gradient,
                        stroke_width,
                    } => {
                        if let Ok(Some(pb)) = crate::geometry::path_bounds(commands)
                            && let Ok(contours) =
                                crate::flatten_path(commands, crate::FlattenOptions::default())
                        {
                            let pad = *stroke_width * sx.max(sy) + 2.0;
                            let has_fill = fill[3] > 0 || fill_gradient.is_some();
                            let stroke_geom = if *stroke_width > 0.0
                                && (stroke[3] > 0 || stroke_gradient.is_some())
                            {
                                PreparedStyledStroke::from_contours(
                                    &contours,
                                    *stroke_width,
                                    LineCaps::Round,
                                    LineJoints::Round,
                                    3.0,
                                )
                            } else {
                                None
                            };
                            (
                                world_bbox(m, pb.x_min, pb.y_min, pb.x_max, pb.y_max, pad),
                                PreparedDrawShape::VectorPath {
                                    contours,
                                    fill_rule: *fill_rule,
                                    has_fill,
                                    fill: *fill,
                                    fill_gradient: fill_gradient.as_ref(),
                                    fill_bitmap: None,
                                    stroke_geom,
                                    stroke: *stroke,
                                    stroke_gradient: stroke_gradient.as_ref(),
                                    stroke_bitmap: None,
                                    hint_dx: 0.0,
                                    hint_dy: 0.0,
                                },
                            )
                        } else {
                            ((0, 0, 0, 0), PreparedDrawShape::Skip)
                        }
                    }
                    _ => ((0, 0, 0, 0), PreparedDrawShape::Skip),
                },
                RuntimeDrawKind::GradientPath {
                    commands,
                    fill_rule,
                    fill,
                    stroke,
                    fill_gradient,
                    stroke_gradient,
                    fill_bitmap,
                    stroke_bitmap,
                    stroke_width,
                    stroke_caps,
                    stroke_joints,
                    stroke_miter_limit,
                    stroke_pixel_hinting,
                    stroke_scale_mode,
                    stroke_hairline,
                } => {
                    if let Ok(Some(pb)) = crate::geometry::path_bounds(commands)
                        && let Ok(contours) =
                            crate::flatten_path(commands, crate::FlattenOptions::default())
                    {
                        let has_fill =
                            fill[3] > 0 || fill_gradient.is_some() || fill_bitmap.is_some();
                        let has_stroke = (*stroke_width > 0.0 || *stroke_hairline)
                            && (stroke[3] > 0
                                || stroke_gradient.is_some()
                                || stroke_bitmap.is_some());
                        let eff_local_w = if *stroke_hairline {
                            1.0 / avg_scale
                        } else {
                            match stroke_scale_mode {
                                LineScaleMode::Normal => *stroke_width,
                                LineScaleMode::None => *stroke_width / avg_scale,
                                LineScaleMode::Horizontal => *stroke_width * sx / avg_scale,
                                LineScaleMode::Vertical => *stroke_width * sy / avg_scale,
                            }
                        };
                        let world_sw = eff_local_w * avg_scale;
                        let pad = world_sw * (*stroke_miter_limit).max(1.5) + 2.0;
                        let (hint_dx, hint_dy) =
                            if *stroke_pixel_hinting && m[1].abs() < 1e-6 && m[2].abs() < 1e-6 {
                                let odd = (world_sw.round() as i64) % 2 == 1;
                                let snap_delta = |t: f64| {
                                    if odd {
                                        t.floor() + 0.5 - t
                                    } else {
                                        t.round() - t
                                    }
                                };
                                (snap_delta(m[4]), snap_delta(m[5]))
                            } else {
                                (0.0, 0.0)
                            };
                        let stroke_geom = if has_stroke {
                            PreparedStyledStroke::from_contours(
                                &contours,
                                eff_local_w,
                                *stroke_caps,
                                *stroke_joints,
                                *stroke_miter_limit,
                            )
                        } else {
                            None
                        };
                        (
                            world_bbox(m, pb.x_min, pb.y_min, pb.x_max, pb.y_max, pad),
                            PreparedDrawShape::VectorPath {
                                contours,
                                fill_rule: *fill_rule,
                                has_fill,
                                fill: *fill,
                                fill_gradient: fill_gradient.as_ref(),
                                fill_bitmap: fill_bitmap.as_ref().and_then(prepare_bitmap_paint),
                                stroke_geom,
                                stroke: *stroke,
                                stroke_gradient: stroke_gradient.as_ref(),
                                stroke_bitmap: stroke_bitmap
                                    .as_deref()
                                    .and_then(prepare_bitmap_paint),
                                hint_dx,
                                hint_dy,
                            },
                        )
                    } else {
                        ((0, 0, 0, 0), PreparedDrawShape::Skip)
                    }
                }
                RuntimeDrawKind::BitmapPixels {
                    pixel_ref,
                    width: bw,
                    height: bh,
                    smoothing: bmp_smooth,
                    color_transform,
                    ..
                } => {
                    if *bw == 0 || *bh == 0 {
                        ((0, 0, 0, 0), PreparedDrawShape::Skip)
                    } else if let Some(bytes) = bitmap_cache.get(pixel_ref).cloned() {
                        (
                            world_bbox(m, 0.0, 0.0, f64::from(*bw), f64::from(*bh), 2.0),
                            PreparedDrawShape::Bitmap {
                                bytes,
                                bw: *bw,
                                bh: *bh,
                                smoothing: *bmp_smooth,
                                color_transform: *color_transform,
                            },
                        )
                    } else {
                        ((0, 0, 0, 0), PreparedDrawShape::Skip)
                    }
                }
                _ => ((0, 0, 0, 0), PreparedDrawShape::Skip),
            };
            prepared_draws.push(PreparedDrawItem {
                item,
                inv,
                bbox,
                shape,
            });
        }

        let paint_prepared = |canvas: &mut TrackedCanvas<'_>,
                              pdraw: &PreparedDrawItem<'_>,
                              deferred_clips: &[String]| {
            let (ix0, iy0, ix1, iy1) = pdraw.bbox;
            let cx0 = canvas.x0;
            let cy0 = canvas.y0;
            let cx1 = cx0 + canvas.width;
            let cy1 = cy0 + canvas.height;
            let x0 = ix0.max(cx0);
            let y0 = iy0.max(cy0);
            let x1 = ix1.min(cx1);
            let y1 = iy1.min(cy1);
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            let inv = pdraw.inv;
            let stride = canvas.width as usize;

            match &pdraw.shape {
                PreparedDrawShape::Skip => {}
                PreparedDrawShape::Rect {
                    rw,
                    rh,
                    sw,
                    fill,
                    stroke,
                } => {
                    for py in y0..y1 {
                        for px in x0..x1 {
                            let wx = f64::from(px) + 0.5;
                            let wy = f64::from(py) + 0.5;
                            let ca = clip_alpha_at(&pdraw.item.clip_ids, deferred_clips, wx, wy);
                            if ca <= 0.0 {
                                continue;
                            }
                            let lx = inv[0] * wx + inv[2] * wy + inv[4];
                            let ly = inv[1] * wx + inv[3] * wy + inv[5];
                            let idx = ((py - cy0) as usize * stride + (px - cx0) as usize) * 4;
                            if fill[3] > 0 && lx >= 0.0 && ly >= 0.0 && lx <= *rw && ly <= *rh {
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], *fill, ca);
                            }
                            if *sw > 0.0
                                && lx >= -*sw
                                && ly >= -*sw
                                && lx <= *rw + *sw
                                && ly <= *rh + *sw
                                && !(lx > *sw && ly > *sw && lx < *rw - *sw && ly < *rh - *sw)
                            {
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], *stroke, ca);
                            }
                        }
                    }
                }
                PreparedDrawShape::Ellipse {
                    cx,
                    cy,
                    sw,
                    fill,
                    stroke,
                } => {
                    let in_el = |lx: f64, ly: f64, rx: f64, ry: f64| {
                        rx > 0.0
                            && ry > 0.0
                            && ((lx - *cx) / rx).powi(2) + ((ly - *cy) / ry).powi(2) <= 1.0
                    };
                    for py in y0..y1 {
                        for px in x0..x1 {
                            let wx = f64::from(px) + 0.5;
                            let wy = f64::from(py) + 0.5;
                            let ca = clip_alpha_at(&pdraw.item.clip_ids, deferred_clips, wx, wy);
                            if ca <= 0.0 {
                                continue;
                            }
                            let lx = inv[0] * wx + inv[2] * wy + inv[4];
                            let ly = inv[1] * wx + inv[3] * wy + inv[5];
                            let idx = ((py - cy0) as usize * stride + (px - cx0) as usize) * 4;
                            if fill[3] > 0 && in_el(lx, ly, *cx, *cy) {
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], *fill, ca);
                            }
                            if *sw > 0.0
                                && in_el(lx, ly, *cx + *sw, *cy + *sw)
                                && !in_el(lx, ly, *cx - *sw, *cy - *sw)
                            {
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], *stroke, ca);
                            }
                        }
                    }
                }
                PreparedDrawShape::VectorPath {
                    contours,
                    fill_rule,
                    has_fill,
                    fill,
                    fill_gradient,
                    fill_bitmap,
                    stroke_geom,
                    stroke,
                    stroke_gradient,
                    stroke_bitmap,
                    hint_dx,
                    hint_dy,
                } => {
                    for py in y0..y1 {
                        for px in x0..x1 {
                            let wx = f64::from(px) + 0.5;
                            let wy = f64::from(py) + 0.5;
                            let ca = clip_alpha_at(&pdraw.item.clip_ids, deferred_clips, wx, wy);
                            if ca <= 0.0 {
                                continue;
                            }
                            let lx = inv[0] * wx + inv[2] * wy + inv[4];
                            let ly = inv[1] * wx + inv[3] * wy + inv[5];
                            let idx = ((py - cy0) as usize * stride + (px - cx0) as usize) * 4;
                            if *has_fill && hit_test_flattened_fill(contours, *fill_rule, [lx, ly])
                            {
                                let color = if let Some(grad) = fill_gradient {
                                    grad.sample(lx, ly)
                                } else if let Some(pbp) = fill_bitmap {
                                    sample_prepared_bitmap(pbp, lx, ly)
                                } else {
                                    *fill
                                };
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], color, ca);
                            }
                            if let Some(sgeom) = stroke_geom {
                                let slx =
                                    inv[0] * (wx - *hint_dx) + inv[2] * (wy - *hint_dy) + inv[4];
                                let sly =
                                    inv[1] * (wx - *hint_dx) + inv[3] * (wy - *hint_dy) + inv[5];
                                if sgeom.contains([slx, sly]) {
                                    let color = if let Some(grad) = stroke_gradient {
                                        grad.sample(slx, sly)
                                    } else if let Some(pbp) = stroke_bitmap {
                                        sample_prepared_bitmap(pbp, slx, sly)
                                    } else {
                                        *stroke
                                    };
                                    paint_over_pixel(&mut canvas.buf[idx..idx + 4], color, ca);
                                }
                            }
                        }
                    }
                }
                PreparedDrawShape::Bitmap {
                    bytes,
                    bw,
                    bh,
                    smoothing,
                    color_transform,
                } => {
                    for py in y0..y1 {
                        for px in x0..x1 {
                            let wx = f64::from(px) + 0.5;
                            let wy = f64::from(py) + 0.5;
                            let ca = clip_alpha_at(&pdraw.item.clip_ids, deferred_clips, wx, wy);
                            if ca <= 0.0 {
                                continue;
                            }
                            let lx = inv[0] * wx + inv[2] * wy + inv[4];
                            let ly = inv[1] * wx + inv[3] * wy + inv[5];
                            if lx >= 0.0 && ly >= 0.0 && lx < f64::from(*bw) && ly < f64::from(*bh)
                            {
                                let src = sample_rgba(bytes, *bw, *bh, lx, ly, false, *smoothing);
                                let c = color_transform.apply(src);
                                let idx = ((py - cy0) as usize * stride + (px - cx0) as usize) * 4;
                                paint_over_pixel(&mut canvas.buf[idx..idx + 4], c, ca);
                            }
                        }
                    }
                }
            }
        };

        let budget = RasterWorkingBudget::new(MAX_RASTER_WORKING_BYTES);
        let pixel_len = width as usize * height as usize * 4;
        if snapshot.filter_groups.is_empty() {
            let mut root_canvas = budget.alloc_canvas(0, 0, width, height)?;
            for pdraw in &prepared_draws {
                paint_prepared(&mut root_canvas, pdraw, &[]);
            }
            for p in root_canvas.buf.as_chunks_mut::<4>().0 {
                *p = straight(p);
            }
            return Ok(std::mem::take(&mut root_canvas.buf));
        }

        #[derive(Clone)]
        enum Entry {
            Item(usize),
            Group(usize),
        }
        struct GroupNode {
            id: Option<String>,
            parent_id: Option<String>,
            filters: Vec<FilterSpec>,
            clip_ids: Vec<String>,
            composite_operation: String,
            opaque_background: Option<[u8; 4]>,
            entries: Vec<Entry>,
            bounds: (u32, u32, u32, u32),
        }

        let mut nodes = vec![GroupNode {
            id: None,
            parent_id: None,
            filters: vec![],
            clip_ids: vec![],
            composite_operation: "source-over".into(),
            opaque_background: None,
            entries: vec![],
            bounds: (0, 0, width, height),
        }];
        let mut id_to_idx: HashMap<String, usize> = HashMap::new();
        for g in &snapshot.filter_groups {
            let idx = nodes.len();
            id_to_idx.insert(g.id.clone(), idx);
            nodes.push(GroupNode {
                id: Some(g.id.clone()),
                parent_id: g.parent_id.clone(),
                filters: g.filters.clone(),
                clip_ids: g.clip_ids.clone(),
                composite_operation: g.composite_operation.clone(),
                opaque_background: g.opaque_background,
                entries: vec![],
                bounds: (width, height, 0, 0),
            });
        }
        let ancestry = |nodes: &[GroupNode], filter_id: Option<&String>| -> Vec<usize> {
            let Some(fid) = filter_id else {
                return vec![];
            };
            let mut chain = Vec::new();
            let mut cur = id_to_idx.get(fid).copied();
            while let Some(idx) = cur {
                if chain.contains(&idx) || chain.len() >= 64 {
                    break;
                }
                chain.insert(0, idx);
                cur = nodes[idx]
                    .parent_id
                    .as_ref()
                    .and_then(|pid| id_to_idx.get(pid).copied());
            }
            chain
        };
        let mut previous: Vec<usize> = Vec::new();
        for (item_idx, item) in snapshot.draws.iter().enumerate() {
            let chain = ancestry(&nodes, item.filter_id.as_ref());
            let mut common = 0;
            while common < previous.len()
                && common < chain.len()
                && previous[common] == chain[common]
            {
                common += 1;
            }
            for at in common..chain.len() {
                let g_idx = chain[at];
                let parent_idx = if at == 0 { 0 } else { chain[at - 1] };
                nodes[parent_idx].entries.push(Entry::Group(g_idx));
            }
            let target_idx = chain.last().copied().unwrap_or(0);
            nodes[target_idx].entries.push(Entry::Item(item_idx));
            previous = chain;
        }

        // Compute tight geometry + filter-padding bounds bottom-up for every GroupNode (`RT-79`).
        fn compute_group_bounds(
            node_idx: usize,
            nodes: &mut [GroupNode],
            prepared_draws: &[PreparedDrawItem<'_>],
            full_w: u32,
            full_h: u32,
        ) -> (u32, u32, u32, u32) {
            let entries = nodes[node_idx].entries.clone();
            let mut bx0 = full_w;
            let mut by0 = full_h;
            let mut bx1 = 0u32;
            let mut by1 = 0u32;
            for entry in &entries {
                let (ex0, ey0, ex1, ey1) = match entry {
                    Entry::Item(i) => prepared_draws[*i].bbox,
                    Entry::Group(child_idx) => {
                        compute_group_bounds(*child_idx, nodes, prepared_draws, full_w, full_h)
                    }
                };
                if ex0 < ex1 && ey0 < ey1 {
                    bx0 = bx0.min(ex0);
                    by0 = by0.min(ey0);
                    bx1 = bx1.max(ex1);
                    by1 = by1.max(ey1);
                }
            }
            if node_idx == 0 {
                let full = (0, 0, full_w, full_h);
                nodes[node_idx].bounds = full;
                return full;
            }
            let node = &nodes[node_idx];
            let needs_full_canvas = node.opaque_background.is_some()
                || matches!(
                    operation_to_blend_mode(&node.composite_operation),
                    "alpha" | "erase"
                )
                || node.filters.iter().any(|f| {
                    if !f.is_enabled() {
                        return false;
                    }
                    if f.as_displacement().is_some() || f.as_shader().is_some() {
                        return true;
                    }
                    match f {
                        FilterSpec::ColorMatrix { matrix } => matrix[19] > 0.0,
                        FilterSpec::Convolution {
                            preserve_alpha,
                            bias,
                            alpha,
                            ..
                        } => !*preserve_alpha && (*bias > 0.0 || *alpha > 0.0),
                        _ => false,
                    }
                });
            let resolved = if needs_full_canvas {
                (0, 0, full_w, full_h)
            } else if bx0 >= bx1 || by0 >= by1 {
                (0, 0, 0, 0)
            } else {
                let pad = crate::filters::filter_padding(&node.filters).unwrap_or_default();
                let mut conv_pad_x = 0u32;
                let mut conv_pad_y = 0u32;
                for f in &node.filters {
                    if f.is_enabled()
                        && let FilterSpec::Convolution {
                            matrix_x, matrix_y, ..
                        } = f
                    {
                        conv_pad_x += u32::from(*matrix_x) / 2;
                        conv_pad_y += u32::from(*matrix_y) / 2;
                    }
                }
                (
                    bx0.saturating_sub(pad.left.saturating_add(conv_pad_x)),
                    by0.saturating_sub(pad.top.saturating_add(conv_pad_y)),
                    bx1.saturating_add(pad.right.saturating_add(conv_pad_x))
                        .min(full_w),
                    by1.saturating_add(pad.bottom.saturating_add(conv_pad_y))
                        .min(full_h),
                )
            };
            nodes[node_idx].bounds = resolved;
            resolved
        }
        compute_group_bounds(0, &mut nodes, &prepared_draws, width, height);

        type PaintPreparedFn<'a, 'b> =
            dyn Fn(&mut TrackedCanvas<'b>, &PreparedDrawItem<'a>, &[String]) + 'a;
        type ClipAlphaFn<'a> = dyn Fn(&[String], &[String], f64, f64) -> f64 + 'a;

        struct RenderNodeCtx<'a, 'b> {
            nodes: &'a [GroupNode],
            prepared_draws: &'a [PreparedDrawItem<'a>],
            budget: &'b RasterWorkingBudget,
            player: &'a crate::Player,
            paint_prepared: &'a PaintPreparedFn<'a, 'b>,
            clip_alpha_at: &'a ClipAlphaFn<'a>,
        }

        fn render_node<'a, 'b>(
            node_idx: usize,
            ctx: &RenderNodeCtx<'a, 'b>,
        ) -> Result<Option<TrackedCanvas<'b>>, BitmapError> {
            let node = &ctx.nodes[node_idx];
            let (gx0, gy0, gx1, gy1) = node.bounds;
            if gx0 >= gx1 || gy0 >= gy1 {
                return Ok(None);
            }
            let gw = gx1 - gx0;
            let gh = gy1 - gy0;
            let mut canvas = ctx.budget.alloc_canvas(gx0, gy0, gw, gh)?;
            if let Some(bg) = node.opaque_background {
                let p = premul(u32::from_be_bytes([bg[3], bg[0], bg[1], bg[2]]), true);
                for px in canvas.buf.as_chunks_mut::<4>().0 {
                    px.copy_from_slice(&p);
                }
            }
            for entry in &node.entries {
                match entry {
                    Entry::Item(i) => {
                        (ctx.paint_prepared)(&mut canvas, &ctx.prepared_draws[*i], &node.clip_ids);
                    }
                    Entry::Group(child_idx) => {
                        let Some(child_canvas) = render_node(*child_idx, ctx)? else {
                            continue;
                        };
                        let child = &ctx.nodes[*child_idx];
                        let ix0 = gx0.max(child_canvas.x0);
                        let iy0 = gy0.max(child_canvas.y0);
                        let ix1 = gx1.min(child_canvas.x0 + child_canvas.width);
                        let iy1 = gy1.min(child_canvas.y0 + child_canvas.height);
                        if ix0 >= ix1 || iy0 >= iy1 {
                            drop(child_canvas);
                            continue;
                        }
                        if let Some(spec_json) = child.composite_operation.strip_prefix("shader:") {
                            #[derive(serde::Deserialize)]
                            struct InlineShaderSpec {
                                #[serde(default)]
                                bytecode_base64: String,
                                #[serde(default)]
                                precision_hint: String,
                                #[serde(default)]
                                params_json: String,
                            }
                            let spec: InlineShaderSpec =
                                serde_json::from_str(spec_json).map_err(|e| {
                                    BitmapError(format!("Invalid shader blend spec: {e}"))
                                })?;
                            let mut bx0 = ix1;
                            let mut by0 = iy1;
                            let mut bx1 = ix0;
                            let mut by1 = iy0;
                            for py in iy0..iy1 {
                                for px in ix0..ix1 {
                                    let ci = ((py - child_canvas.y0) as usize
                                        * child_canvas.width as usize
                                        + (px - child_canvas.x0) as usize)
                                        * 4;
                                    if child_canvas.buf[ci + 3] == 0 {
                                        continue;
                                    }
                                    let ca = (ctx.clip_alpha_at)(
                                        &child.clip_ids,
                                        &node.clip_ids,
                                        f64::from(px) + 0.5,
                                        f64::from(py) + 0.5,
                                    )
                                    .clamp(0.0, 1.0);
                                    if ca > 0.0 {
                                        bx0 = bx0.min(px);
                                        by0 = by0.min(py);
                                        bx1 = bx1.max(px + 1);
                                        by1 = by1.max(py + 1);
                                    }
                                }
                            }
                            if bx0 < bx1 && by0 < by1 {
                                let bw = bx1 - bx0;
                                let bh = by1 - by0;
                                let sub_pixels = bw as usize * bh as usize;
                                let _shader_lease = ctx.budget.reserve(sub_pixels * 16)?;
                                let mut bg_straight = Vec::with_capacity(sub_pixels * 4);
                                let mut fg_straight = Vec::with_capacity(sub_pixels * 4);
                                let mut mask_alphas = Vec::with_capacity(sub_pixels);
                                for py in by0..by1 {
                                    for px in bx0..bx1 {
                                        let pi = ((py - gy0) as usize * gw as usize
                                            + (px - gx0) as usize)
                                            * 4;
                                        let ci = ((py - child_canvas.y0) as usize
                                            * child_canvas.width as usize
                                            + (px - child_canvas.x0) as usize)
                                            * 4;
                                        bg_straight
                                            .extend_from_slice(&straight(&canvas.buf[pi..pi + 4]));
                                        let ca = (ctx.clip_alpha_at)(
                                            &child.clip_ids,
                                            &node.clip_ids,
                                            f64::from(px) + 0.5,
                                            f64::from(py) + 0.5,
                                        )
                                        .clamp(0.0, 1.0);
                                        mask_alphas.push(ca);
                                        if ca > 0.0 {
                                            fg_straight.extend_from_slice(&straight(
                                                &child_canvas.buf[ci..ci + 4],
                                            ));
                                        } else {
                                            fg_straight.extend_from_slice(&[0, 0, 0, 0]);
                                        }
                                    }
                                }
                                let blended = crate::as3_fte_3d::evaluate_blend_shader_rgba(
                                    &bg_straight,
                                    &fg_straight,
                                    bw,
                                    bh,
                                    &spec.bytecode_base64,
                                    &spec.precision_hint,
                                    &spec.params_json,
                                )
                                .map_err(|e| BitmapError(e.to_string()))?;
                                for sy in 0..bh as usize {
                                    for sx in 0..bw as usize {
                                        let si = sy * bw as usize + sx;
                                        let ca = mask_alphas[si];
                                        if ca <= 0.0 || fg_straight[si * 4 + 3] == 0 {
                                            continue;
                                        }
                                        let di = (((by0 - gy0) as usize + sy) * gw as usize
                                            + ((bx0 - gx0) as usize + sx))
                                            * 4;
                                        let p = &blended[si * 4..si * 4 + 4];
                                        let sh_pre = premul(
                                            u32::from_be_bytes([p[3], p[0], p[1], p[2]]),
                                            true,
                                        );
                                        if ca >= 1.0 {
                                            canvas.buf[di..di + 4].copy_from_slice(&sh_pre);
                                        } else {
                                            for (c, &s_byte) in sh_pre.iter().enumerate() {
                                                let b_val = f64::from(canvas.buf[di + c]);
                                                let s_val = f64::from(s_byte);
                                                canvas.buf[di + c] = (b_val * (1.0 - ca)
                                                    + s_val * ca)
                                                    .round()
                                                    .clamp(0.0, 255.0)
                                                    as u8;
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            let mode = operation_to_blend_mode(&child.composite_operation);
                            // Alpha and Erase modes affect pixels outside child_canvas if cropped,
                            // which is why `needs_full_canvas` already gave them `(0, 0, full_w, full_h)`.
                            for py in iy0..iy1 {
                                for px in ix0..ix1 {
                                    let pi = ((py - gy0) as usize * gw as usize
                                        + (px - gx0) as usize)
                                        * 4;
                                    let ci = ((py - child_canvas.y0) as usize
                                        * child_canvas.width as usize
                                        + (px - child_canvas.x0) as usize)
                                        * 4;
                                    let ca = (ctx.clip_alpha_at)(
                                        &child.clip_ids,
                                        &node.clip_ids,
                                        f64::from(px) + 0.5,
                                        f64::from(py) + 0.5,
                                    );
                                    let s_straight = straight(&child_canvas.buf[ci..ci + 4]);
                                    let sa = (f64::from(s_straight[3]) * ca.clamp(0.0, 1.0))
                                        .round()
                                        .clamp(0.0, 255.0)
                                        as u8;
                                    let s_raw = [s_straight[0], s_straight[1], s_straight[2], sa];
                                    let sp = premul(
                                        u32::from_be_bytes([sa, s_raw[0], s_raw[1], s_raw[2]]),
                                        true,
                                    );
                                    blend_pixel(
                                        &mut canvas.buf[pi..pi + 4],
                                        sp,
                                        &s_raw,
                                        mode,
                                        true,
                                    );
                                }
                            }
                        }
                        // Release child canvas working bytes immediately before the next sibling (`RT-79`).
                        drop(child_canvas);
                    }
                }
            }
            if node.id.is_some() && !node.filters.is_empty() {
                let scratch_bytes = (gw as usize).saturating_mul(gh as usize).saturating_mul(8);
                let _filter_lease = ctx.budget.reserve(scratch_bytes)?;
                for p in canvas.buf.as_chunks_mut::<4>().0 {
                    *p = straight(p);
                }
                let mut filtered = ctx
                    .player
                    .filter_rgba(gw, gh, &canvas.buf, &node.filters)
                    .map_err(|e| BitmapError(e.to_string()))?;
                for px in filtered.as_chunks_mut::<4>().0 {
                    *px = premul(u32::from_be_bytes([px[3], px[0], px[1], px[2]]), true);
                }
                canvas.buf = filtered;
            }
            Ok(Some(canvas))
        }

        let render_ctx = RenderNodeCtx {
            nodes: &nodes,
            prepared_draws: &prepared_draws,
            budget: &budget,
            player: self,
            paint_prepared: &paint_prepared,
            clip_alpha_at: &clip_alpha_at,
        };
        let Some(mut root_canvas) = render_node(0, &render_ctx)? else {
            return Ok(vec![0u8; pixel_len]);
        };
        for p in root_canvas.buf.as_chunks_mut::<4>().0 {
            *p = straight(p);
        }
        Ok(std::mem::take(&mut root_canvas.buf))
    }
}

impl BitmapRect {
    pub fn clipped_dims(self, full_w: u32, full_h: u32) -> (usize, usize, usize, usize) {
        clip(self.x, self.y, self.width, self.height, full_w, full_h)
    }

    /// Encodes big-endian ARGB8 (`[A, R, G, B]` per pixel) into a spec-conformant ITU-T T.832
    /// / ISO/IEC 29199-2 `.jxr` bitstream (`0x49, 0x49, 0xBC, 0x01`, `WMPHOTO\0` `IMAGE_HEADER`,
    /// `YCoCg-R` + two-stage `4x4` `PCT` macroblock bitstream).
    pub fn encode_jpegxr_argb(
        cw: u32,
        ch: u32,
        transparent: bool,
        argb_be: &[u8],
        quantization: u8,
        color_space: &str,
        trim_flex_bits: u8,
    ) -> Result<Vec<u8>, BitmapError> {
        super::jxr::encode_jxr_argb(
            cw,
            ch,
            transparent,
            argb_be,
            quantization,
            color_space,
            trim_flex_bits,
        )
    }
}

#[cfg(test)]
mod jpegxr_tests {
    use super::*;

    #[test]
    fn jpegxr_validates_options_and_roundtrips_itu_t_832_bitstream() {
        let mut argb = Vec::with_capacity(19 * 13 * 4);
        for y in 0..13u8 {
            for x in 0..19u8 {
                argb.extend_from_slice(&[
                    128u8.wrapping_add(x.wrapping_mul(5)),
                    x.wrapping_mul(13),
                    y.wrapping_mul(19),
                    x.wrapping_add(y).wrapping_mul(7),
                ]);
            }
        }
        let trim_err = BitmapRect::encode_jpegxr_argb(19, 13, true, &argb, 20, "auto", 16)
            .expect_err("trimFlexBits > 15 rejected");
        assert!(trim_err.0.contains("trimFlexBits"));

        let cs_err = BitmapRect::encode_jpegxr_argb(19, 13, true, &argb, 20, "invalid", 0)
            .expect_err("invalid colorSpace rejected");
        assert!(cs_err.0.contains("colorSpace"));

        for cs in ["auto", "4:4:4", "4:2:2", "4:2:0"] {
            let jxr = BitmapRect::encode_jpegxr_argb(19, 13, true, &argb, 0, cs, 0)
                .expect("valid ITU-T T.832 .jxr bitstream emitted");
            assert_eq!(&jxr[..4], &[0x49, 0x49, 0xBC, 0x01]);
            let decoded = super::jxr::decode_jxr_to_rgba(&jxr).expect("decode .jxr");
            assert_eq!((decoded.width, decoded.height), (19, 13));
            if matches!(cs, "auto" | "4:4:4") {
                for (px_in, px_out) in argb
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(decoded.rgba.as_chunks::<4>().0.iter())
                {
                    assert_eq!(*px_out, [px_in[1], px_in[2], px_in[3], px_in[0]]);
                }
            }
        }
    }

    #[test]
    fn pixel_arena_draw_rgba_shader_blends_bg_and_fg_and_preserves_unmasked_pixels_with_invert_shader()
     {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let mut arena = PixelArena::default();
        let dst = arena.create(4, 1, true, 0xFF40_2010).unwrap();
        let rev = arena.info(&dst).unwrap().revision;
        // Invert shader: dst = float4(1.0 - bg.rgb, bg.a), ignoring fg.rgb/fg.a!
        // Unmasked pixels (fg.a == 0) at x=0, x=2, x=3 MUST remain 0xFF402010;
        // only covered pixel x=1 (fg.a == 255) is inverted to (255-64, 255-32, 255-16, 255) = (0xBF, 0xDF, 0xEF, 0xFF).
        let invert_pb_json = r#"{"op":"invert","inputs":[{"name":"bg"},{"name":"fg"}]}"#;
        let invert_b64 = STANDARD.encode(invert_pb_json.as_bytes());
        let fg_rgba = [
            0u8, 0, 0, 0, // x=0: unmasked
            255, 255, 255, 255, // x=1: covered
            0, 0, 0, 0, // x=2: unmasked
            0, 0, 0, 0, // x=3: unmasked
        ];
        arena
            .draw_rgba_shader(&dst, 4, 1, &fg_rgba, None, &rev, &invert_b64, "full", "{}")
            .unwrap();
        let out_rgba = arena.pixels(&dst).unwrap();
        assert_eq!(
            &out_rgba[0..4],
            &[0x40, 0x20, 0x10, 0xFF],
            "x=0 unmasked preserved"
        );
        assert_eq!(
            &out_rgba[4..8],
            &[0xBF, 0xDF, 0xEF, 0xFF],
            "x=1 inverted bg"
        );
        assert_eq!(
            &out_rgba[8..12],
            &[0x40, 0x20, 0x10, 0xFF],
            "x=2 unmasked preserved"
        );
        assert_eq!(
            &out_rgba[12..16],
            &[0x40, 0x20, 0x10, 0xFF],
            "x=3 unmasked preserved"
        );

        assert!(
            arena
                .draw_rgba_blended(
                    &dst,
                    4,
                    1,
                    &fg_rgba,
                    None,
                    &arena.info(&dst).unwrap().revision,
                    "shader"
                )
                .is_err()
        );
    }
}
