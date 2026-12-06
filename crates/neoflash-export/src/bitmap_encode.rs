use crate::ExportError;
use base64::{Engine, engine::general_purpose::STANDARD};
use neoflash_core::{ElementKind, Project};

/// Pure-Rust FIPS 180-4 SHA-256 digest for content-addressed asset caching and deduplication.
#[must_use]
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    neoflash_core::sha256::Sha256::digest(data)
}

/// Lowercase 64-character hex string for [`sha256_bytes`].
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    neoflash_core::sha256::Sha256::digest_hex(data)
}

/// Summary of bitmap re-encoding, content-hash cache reuse, and deduplication during publish.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BitmapPublishStats {
    pub inspected: usize,
    pub reencoded: usize,
    pub cache_hits: usize,
    pub deduplicated: usize,
    pub saved_bytes: isize,
}

type BitmapCacheKey = ([u8; 32], u8, u8);
type BitmapCacheVal = (String, std::sync::Arc<str>, usize, bool);

static BITMAP_ENCODE_CACHE: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<BitmapCacheKey, BitmapCacheVal>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Applies personal Library [`neoflash_core::BitmapExportSettings`] (`Photo JPEG` custom or
/// document-default quality, `Lossless PNG`, `WebP`, and `Allow smoothing`) and global publish
/// JPEG quality on a derived publish copy, reusing cached re-encodes by SHA-256 content digest
/// and sharing `Arc<str>` payloads across identical bitmaps (`T-251`).
pub fn apply_bitmap_export_settings(
    project: &mut Project,
    default_quality: u8,
) -> (BitmapPublishStats, Vec<String>) {
    let quality = default_quality.clamp(1, 100);
    let mut stats = BitmapPublishStats::default();
    let mut warnings = Vec::new();
    let mut smoothing_overrides: std::collections::HashMap<String, bool> =
        std::collections::HashMap::new();
    let mut seen_outputs: std::collections::HashMap<[u8; 32], std::sync::Arc<str>> =
        std::collections::HashMap::new();

    for resource in &mut project.resources {
        if !resource.media_type.starts_with("image/") {
            continue;
        }
        stats.inspected += 1;
        if let Some(settings) = resource.bitmap_export {
            smoothing_overrides.insert(resource.id.clone(), settings.allow_smoothing);
        }
        let target: Option<(u8, u8)> = match resource.bitmap_export {
            Some(settings) => match settings.compression {
                neoflash_core::BitmapCompression::PhotoJpeg => {
                    if !settings.use_imported_jpeg_data {
                        Some((1, settings.jpeg_quality.clamp(1, 100)))
                    } else if quality != 80 || resource.media_type != "image/jpeg" {
                        Some((1, quality))
                    } else {
                        None
                    }
                }
                neoflash_core::BitmapCompression::LosslessPng => {
                    (resource.media_type != "image/png").then_some((2, 100))
                }
                neoflash_core::BitmapCompression::Webp => {
                    (resource.media_type != "image/webp").then_some((3, 100))
                }
            },
            None => {
                if quality != 80 && resource.media_type == "image/jpeg" {
                    Some((1, quality))
                } else if matches!(
                    resource.media_type.as_str(),
                    "image/bmp" | "image/x-bmp" | "image/tiff"
                ) {
                    Some((2, 100))
                } else {
                    None
                }
            }
        };

        let Ok(raw) = STANDARD.decode(resource.data_base64.as_ref()) else {
            continue;
        };
        if raw.is_empty() {
            continue;
        }
        let raw_len = raw.len();

        let Some((mode_tag, target_q)) = target else {
            let digest = sha256_bytes(&raw);
            if let Some(shared_arc) = seen_outputs.get(&digest) {
                resource.data_base64 = shared_arc.clone();
                stats.deduplicated += 1;
            } else {
                seen_outputs.insert(digest, resource.data_base64.clone());
            }
            continue;
        };

        let src_digest = sha256_bytes(&raw);
        let cache_key: BitmapCacheKey = (src_digest, mode_tag, target_q);

        if let Some((cached_mime, cached_b64, out_len, cached_has_alpha)) = BITMAP_ENCODE_CACHE
            .lock()
            .ok()
            .and_then(|guard| guard.get(&cache_key).cloned())
        {
            if mode_tag == 1 && cached_has_alpha {
                warnings.push(format!(
                    "Bitmap '{}' has translucent alpha pixels; Photo JPEG flattens alpha onto opaque RGB (switch its Library Bitmap Properties to Lossless PNG or WebP to preserve transparency).",
                    resource.path
                ));
            }
            stats.cache_hits += 1;
            stats.saved_bytes += raw_len as isize - out_len as isize;
            let out_digest = sha256_bytes(cached_b64.as_bytes());
            if let Some(shared) = seen_outputs.get(&out_digest) {
                resource.data_base64 = shared.clone();
                stats.deduplicated += 1;
            } else {
                seen_outputs.insert(out_digest, cached_b64.clone());
                resource.data_base64 = cached_b64;
            }
            resource.media_type = cached_mime;
            continue;
        }

        let Ok(img) = image::load_from_memory(&raw) else {
            continue;
        };
        let has_alpha = img.to_rgba8().pixels().any(|px| px[3] < 255);
        if mode_tag == 1 && has_alpha {
            warnings.push(format!(
                "Bitmap '{}' has translucent alpha pixels; Photo JPEG flattens alpha onto opaque RGB (switch its Library Bitmap Properties to Lossless PNG or WebP to preserve transparency).",
                resource.path
            ));
        }
        let mut out = Vec::new();
        let out_mime = match mode_tag {
            1 => {
                let rgb = img.to_rgb8();
                let mut encoder =
                    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, target_q);
                if encoder
                    .encode(
                        rgb.as_raw(),
                        rgb.width(),
                        rgb.height(),
                        image::ExtendedColorType::Rgb8,
                    )
                    .is_err()
                {
                    continue;
                }
                "image/jpeg"
            }
            2 => {
                let rgba = img.to_rgba8();
                let encoder = image::codecs::png::PngEncoder::new(&mut out);
                if image::ImageEncoder::write_image(
                    encoder,
                    rgba.as_raw(),
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .is_err()
                {
                    continue;
                }
                "image/png"
            }
            3 => {
                let rgba = img.to_rgba8();
                let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
                if encoder
                    .encode(
                        rgba.as_raw(),
                        rgba.width(),
                        rgba.height(),
                        image::ExtendedColorType::Rgba8,
                    )
                    .is_err()
                {
                    continue;
                }
                "image/webp"
            }
            _ => continue,
        };
        if out.len() <= neoflash_core::MAX_RESOURCE_BYTES {
            let b64_arc: std::sync::Arc<str> = STANDARD.encode(&out).into();
            let out_len = out.len();
            stats.reencoded += 1;
            stats.saved_bytes += raw_len as isize - out_len as isize;
            if let Ok(mut guard) = BITMAP_ENCODE_CACHE.lock() {
                if guard.len() >= 256 {
                    guard.clear();
                }
                guard.insert(
                    cache_key,
                    (out_mime.to_owned(), b64_arc.clone(), out_len, has_alpha),
                );
            }
            let out_digest = sha256_bytes(b64_arc.as_bytes());
            if let Some(shared) = seen_outputs.get(&out_digest) {
                resource.data_base64 = shared.clone();
                stats.deduplicated += 1;
            } else {
                seen_outputs.insert(out_digest, b64_arc.clone());
                resource.data_base64 = b64_arc;
            }
            resource.media_type = out_mime.to_owned();
        }
    }

    if !smoothing_overrides.is_empty() {
        for symbol in &mut project.symbols {
            for layer in &mut symbol.timeline.layers {
                for key in &mut layer.keyframes {
                    for el in &mut key.elements {
                        if let ElementKind::Bitmap {
                            resource_id,
                            smoothing,
                            ..
                        } = &mut el.kind
                            && let Some(&allow) = smoothing_overrides.get(resource_id)
                        {
                            *smoothing = allow;
                        }
                    }
                    for bf in &mut key.bitmap_fills {
                        if let Some(&allow) = smoothing_overrides.get(&bf.resource_id) {
                            bf.smoothing = allow;
                        }
                    }
                }
            }
        }
    }

    (stats, warnings)
}

/// Encode an RGBA8 buffer to lossless PNG bytes (`T-260` shared export helper).
pub(crate) fn encode_rgba_png(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, ExportError> {
    if rgba.len()
        != (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    {
        return Err(ExportError::InvalidProject(format!(
            "Invalid RGBA buffer dimensions {width}x{height} ({} bytes)",
            rgba.len()
        )));
    }
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(
        encoder,
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| ExportError::InvalidProject(format!("PNG encode failed: {e}")))?;
    Ok(out)
}

/// Composite an RGBA8 buffer over `bg` and encode as JPEG at `quality` (`1..=100`) (`T-260`).
pub(crate) fn encode_rgba_jpeg_composited(
    rgba: &[u8],
    width: u32,
    height: u32,
    quality: u8,
    bg: [u8; 4],
) -> Result<Vec<u8>, ExportError> {
    if rgba.len()
        != (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    {
        return Err(ExportError::InvalidProject(format!(
            "Invalid RGBA buffer dimensions {width}x{height} ({} bytes)",
            rgba.len()
        )));
    }
    let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u16::from(px[3]);
        let inv = 255 - a;
        rgb.push(((u16::from(px[0]) * a + u16::from(bg[0]) * inv + 127) / 255) as u8);
        rgb.push(((u16::from(px[1]) * a + u16::from(bg[1]) * inv + 127) / 255) as u8);
        rgb.push(((u16::from(px[2]) * a + u16::from(bg[2]) * inv + 127) / 255) as u8);
    }
    let mut out = Vec::new();
    let mut encoder =
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100));
    encoder
        .encode(&rgb, width, height, image::ExtendedColorType::Rgb8)
        .map_err(|e| ExportError::InvalidProject(format!("JPEG encode failed: {e}")))?;
    Ok(out)
}

/// Encode an RGBA8 buffer to lossless WebP bytes (`T-260` shared export helper).
pub(crate) fn encode_rgba_webp_lossless(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, ExportError> {
    if rgba.len()
        != (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    {
        return Err(ExportError::InvalidProject(format!(
            "Invalid RGBA buffer dimensions {width}x{height} ({} bytes)",
            rgba.len()
        )));
    }
    let mut out = Vec::new();
    let encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
    encoder
        .encode(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| ExportError::InvalidProject(format!("WebP encode failed: {e}")))?;
    Ok(out)
}
