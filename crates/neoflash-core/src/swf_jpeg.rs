//! Pure bounded SWF JPEG / alpha-plane bitmap decoder (`RT-13`).
//!
//! Handles SWF `DefineBits` (`6` + optional `JPEGTables` `8`), `DefineBitsJPEG2` (`21`),
//! `DefineBitsJPEG3` (`35`), and `DefineBitsJPEG4` (`90`) without `std::fs`, enforcing strict
//! dimension and decode buffer caps (`MAX_SWF_BITMAP_RAW_BYTES = 16 MiB`) and un-premultiplying
//! Flash's premultiplied RGB channels when a zlib-compressed per-pixel alpha plane is present.

use flate2::read::ZlibDecoder;
use image::{ExtendedColorType, ImageDecoder, ImageEncoder};
use std::io::{Cursor, Read};

/// Maximum single-axis dimension (`1..=4096`) permitted for decoded SWF bitmaps.
pub const MAX_SWF_BITMAP_DIMENSION: u32 = crate::MAX_BITMAP_DIMENSION;

/// Maximum validation output for an opaque JPEG, or RGBA working buffer for other tags.
pub const MAX_SWF_BITMAP_RAW_BYTES: usize = 16 * 1024 * 1024;

/// Decoded SWF bitmap payload ready for registration as an image resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedSwfBitmap {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
    pub extension: &'static str,
    pub width: u32,
    pub height: u32,
}

/// Decode a SWF JPEG/PNG/GIF bitmap tag (`6`, `21`, `35`, or `90`) from its raw tag payload
/// (starting with the 2-byte `CharacterID`), returning `(character_id, DecodedSwfBitmap)`.
pub fn decode_swf_jpeg_bitmap_tag(
    tag_code: u16,
    tag_data: &[u8],
    jpeg_tables: Option<&[u8]>,
) -> Result<(u16, DecodedSwfBitmap), String> {
    if tag_data.len() < 2 {
        return Err("Truncated SWF bitmap tag header".into());
    }
    let char_id = u16::from_le_bytes([tag_data[0], tag_data[1]]);
    let rest = &tag_data[2..];

    let (img_data, alpha_zlib) = match tag_code {
        6 => (rest, None),
        21 => (rest, None),
        35 => {
            if rest.len() < 4 {
                return Err("Truncated DefineBitsJPEG3 header".into());
            }
            let alpha_offset = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let body = &rest[4..];
            if alpha_offset > body.len() {
                return Err("DefineBitsJPEG3 alpha offset exceeds tag payload".into());
            }
            (&body[..alpha_offset], Some(&body[alpha_offset..]))
        }
        90 => {
            if rest.len() < 6 {
                return Err("Truncated DefineBitsJPEG4 header".into());
            }
            let alpha_offset = u32::from_le_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
            let _deblock_param = u16::from_le_bytes([rest[4], rest[5]]);
            let body = &rest[6..];
            if alpha_offset > body.len() {
                return Err("DefineBitsJPEG4 alpha offset exceeds tag payload".into());
            }
            (&body[..alpha_offset], Some(&body[alpha_offset..]))
        }
        _ => {
            return Err(format!(
                "Unsupported SWF JPEG bitmap tag code {tag_code} (expected 6, 21, 35, or 90)"
            ));
        }
    };

    if img_data.is_empty() {
        return Err("Empty SWF bitmap image stream".into());
    }

    let tables = if tag_code == 6 { jpeg_tables } else { None };
    if img_data.len().saturating_add(tables.map_or(0, <[u8]>::len)) > crate::MAX_RESOURCE_BYTES {
        return Err(format!(
            "SWF bitmap #{char_id} exceeds the encoded image budget"
        ));
    }
    let normalized = normalize_swf_image_stream(img_data, tables);

    let reader = image::ImageReader::new(Cursor::new(&normalized))
        .with_guessed_format()
        .map_err(|e| format!("Cannot inspect SWF bitmap #{char_id}: {e}"))?;
    let alpha_zlib = alpha_zlib.filter(|plane| !plane.is_empty());
    let keep_jpeg = alpha_zlib.is_none() && reader.format() == Some(image::ImageFormat::Jpeg);
    let keep_png = alpha_zlib.is_none() && reader.format() == Some(image::ImageFormat::Png);
    let decoder = reader
        .into_decoder()
        .map_err(|e| format!("Cannot read SWF bitmap #{char_id} dimensions: {e}"))?;
    let (width, height) = decoder.dimensions();
    // Opaque JPEGs retain their encoded stream. Check the decoder's actual
    // native output (usually RGB), without reserving a nonexistent alpha plane.
    // The mounted project's separate pixel budget still charges full RGBA.
    validate_swf_bitmap_dimensions(
        char_id,
        width,
        height,
        keep_jpeg.then(|| decoder.total_bytes()),
    )?;

    // Decode once here so a malformed scan is isolated to its own tag instead
    // of failing validation of the whole child movie at mount time.
    let decoded = image::DynamicImage::from_decoder(decoder)
        .map_err(|e| format!("Cannot decode SWF bitmap #{char_id}: {e}"))?;
    if keep_jpeg || keep_png {
        let (media_type, extension) = if keep_jpeg {
            ("image/jpeg", "jpg")
        } else {
            ("image/png", "png")
        };
        return Ok((
            char_id,
            DecodedSwfBitmap {
                bytes: normalized,
                media_type,
                extension,
                width,
                height,
            },
        ));
    }

    let mut rgba = decoded.into_rgba8().into_raw();
    if let Some(alpha_compressed) = alpha_zlib {
        let pixel_count = (width as usize) * (height as usize);
        let alpha_plane = decompress_bounded_alpha(alpha_compressed, pixel_count)
            .map_err(|e| format!("Invalid DefineBitsJPEG alpha plane on #{char_id}: {e}"))?;
        if alpha_plane.len() < pixel_count {
            return Err(format!(
                "Truncated DefineBitsJPEG alpha plane on #{char_id}: got {} of {pixel_count} bytes",
                alpha_plane.len()
            ));
        }
        for (px, &a) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&alpha_plane[..pixel_count])
        {
            *px = unpremultiply_swf_rgba([px[0], px[1], px[2], a]);
        }
    }

    let png = encode_rgba_png(&rgba, width, height)?;
    Ok((
        char_id,
        DecodedSwfBitmap {
            bytes: png,
            media_type: "image/png",
            extension: "png",
            width,
            height,
        },
    ))
}

/// Decode a SWF JPEG/PNG/GIF bitmap tag (`6`, `21`, `35`, or `90`) from its raw tag payload
/// (starting with the 2-byte `CharacterID`), returning `(encoded_bytes, media_type)`.
pub fn decode_swf_jpeg_with_alpha(
    tag_code: u16,
    tag_data: &[u8],
    jpeg_tables: Option<&[u8]>,
) -> Result<(Vec<u8>, &'static str), String> {
    let (_, decoded) = decode_swf_jpeg_bitmap_tag(tag_code, tag_data, jpeg_tables)?;
    Ok((decoded.bytes, decoded.media_type))
}

fn validate_swf_bitmap_dimensions(
    char_id: u16,
    width: u32,
    height: u32,
    native_jpeg_bytes: Option<u64>,
) -> Result<(), String> {
    if width == 0
        || height == 0
        || width > MAX_SWF_BITMAP_DIMENSION
        || height > MAX_SWF_BITMAP_DIMENSION
    {
        return Err(format!(
            "SWF bitmap #{char_id} dimensions {width}x{height} exceed 1..={MAX_SWF_BITMAP_DIMENSION} limit"
        ));
    }
    let (kind, raw_bytes) = match native_jpeg_bytes {
        Some(size) => ("JPEG", size),
        None => ("RGBA", u64::from(width) * u64::from(height) * 4),
    };
    if raw_bytes > MAX_SWF_BITMAP_RAW_BYTES as u64 {
        return Err(format!(
            "SWF bitmap #{char_id} raw {kind} size {raw_bytes} exceeds {MAX_SWF_BITMAP_RAW_BYTES} byte budget"
        ));
    }
    Ok(())
}

/// Normalize SWF JPEG streams by prepending `JPEGTables` when present and stripping legacy
/// Flash `FF D9 FF D8` / `FF D8 FF D9` glue markers prior to `SOS` (`FF DA`).
pub fn normalize_swf_image_stream(img: &[u8], jpeg_tables: Option<&[u8]>) -> Vec<u8> {
    if img.starts_with(b"\x89PNG\r\n\x1a\n") || img.starts_with(b"GIF8") {
        return img.to_vec();
    }
    let mut combined = Vec::with_capacity(img.len() + jpeg_tables.map_or(0, <[u8]>::len));
    if let Some(tables) = jpeg_tables
        && !tables.is_empty()
    {
        let mut t = strip_leading_empty_soi_eoi(tables);
        if t.ends_with(&[0xFF, 0xD9]) {
            t = &t[..t.len() - 2];
        }
        combined.extend_from_slice(t);
        let mut body = strip_leading_empty_soi_eoi(img);
        if !combined.is_empty() && body.starts_with(&[0xFF, 0xD8]) {
            body = &body[2..];
        }
        combined.extend_from_slice(body);
    } else {
        combined.extend_from_slice(strip_leading_empty_soi_eoi(img));
    }

    let mut cleaned = Vec::with_capacity(combined.len());
    let mut i = 0usize;
    let mut in_scan = false;
    while i < combined.len() {
        if !in_scan && i + 4 <= combined.len() && combined[i..i + 4] == [0xFF, 0xD9, 0xFF, 0xD8] {
            if i == 0 {
                cleaned.extend_from_slice(&[0xFF, 0xD8]);
            }
            i += 4;
            continue;
        }
        if !in_scan && i + 2 <= combined.len() && combined[i..i + 2] == [0xFF, 0xDA] {
            in_scan = true;
        }
        cleaned.push(combined[i]);
        i += 1;
    }
    if !cleaned.starts_with(&[0xFF, 0xD8]) && combined.len() >= 2 {
        let mut with_soi = Vec::with_capacity(cleaned.len() + 2);
        with_soi.extend_from_slice(&[0xFF, 0xD8]);
        with_soi.extend_from_slice(&cleaned);
        return with_soi;
    }
    cleaned
}

fn strip_leading_empty_soi_eoi(mut s: &[u8]) -> &[u8] {
    while s.starts_with(&[0xFF, 0xD8, 0xFF, 0xD9]) || s.starts_with(&[0xFF, 0xD9, 0xFF, 0xD8]) {
        s = &s[4..];
    }
    s
}

fn decompress_bounded_alpha(compressed: &[u8], pixel_count: usize) -> Result<Vec<u8>, String> {
    let max_alpha = MAX_SWF_BITMAP_RAW_BYTES / 4;
    if pixel_count > max_alpha {
        return Err("alpha plane exceeds bitmap budget".into());
    }
    let limit = pixel_count.saturating_add(1);
    let mut decoder = ZlibDecoder::new(compressed).take(limit as u64);
    let mut out = Vec::with_capacity(pixel_count.min(256 * 1024));
    decoder
        .read_to_end(&mut out)
        .map_err(|e| format!("zlib error: {e}"))?;
    if out.len() > pixel_count {
        return Err("alpha plane decompressed past expected pixel count".into());
    }
    Ok(out)
}

#[inline]
fn unpremultiply_swf_rgba([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    if a == 0 {
        [0, 0, 0, 0]
    } else if a == 255 {
        [r, g, b, 255]
    } else {
        let af = f32::from(a);
        [
            ((f32::from(r) * 255.0 / af).round() as u32).min(255) as u8,
            ((f32::from(g) * 255.0 / af).round() as u32).min(255) as u8,
            ((f32::from(b) * 255.0 / af).round() as u32).min(255) as u8,
            a,
        ]
    }
}

fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb_jpeg(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let pixels = vec![128; (width * height * 3) as usize];
        image::codecs::jpeg::JpegEncoder::new(&mut bytes)
            .encode(&pixels, width, height, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[test]
    fn large_opaque_jpeg_uses_native_output_budget_but_alpha_requires_rgba() {
        // A 2560×1920 photograph fits as RGB (14 MiB), but not as RGBA (18.75 MiB).
        let jpeg = rgb_jpeg(2560, 1920);
        let sos = jpeg.windows(2).position(|m| m == [0xff, 0xda]).unwrap();
        let mut tables = jpeg[..sos].to_vec();
        tables.extend_from_slice(&[0xff, 0xd9]);
        let mut tag = vec![7, 0, 0xff, 0xd8];
        tag.extend_from_slice(&jpeg[sos..]);
        let (id, image) = decode_swf_jpeg_bitmap_tag(6, &tag, Some(&tables)).unwrap();
        assert_eq!(id, 7);
        assert_eq!((image.width, image.height), (2560, 1920));
        assert_eq!(image.media_type, "image/jpeg");
        assert_eq!(image.bytes, jpeg);

        let mut tag = vec![7, 0];
        tag.extend_from_slice(&(jpeg.len() as u32).to_le_bytes());
        tag.extend_from_slice(&jpeg);
        tag.push(1);
        let err = decode_swf_jpeg_bitmap_tag(35, &tag, None).unwrap_err();
        assert!(err.contains("raw RGBA size"), "{err}");
    }

    #[test]
    fn opaque_jpeg_rejects_bad_scans_and_oversized_headers_before_registration() {
        let mut tag = vec![3, 0];
        tag.extend_from_slice(&rgb_jpeg(8, 8));
        let sof = tag.windows(2).position(|m| m == [0xff, 0xc0]).unwrap();
        // Valid dimensions, but the first component uses an undefined quantization table.
        tag[sof + 12] = 3;
        let err = decode_swf_jpeg_bitmap_tag(21, &tag, None).unwrap_err();
        assert!(err.contains("Cannot decode SWF bitmap #3"), "{err}");

        tag[sof + 12] = 0;
        tag[sof + 5..sof + 7].copy_from_slice(&2048u16.to_be_bytes());
        tag[sof + 7..sof + 9].copy_from_slice(&3072u16.to_be_bytes());
        let err = decode_swf_jpeg_bitmap_tag(21, &tag, None).unwrap_err();
        assert!(err.contains("raw JPEG size"), "{err}");
        tag[sof + 7..sof + 9].copy_from_slice(&4097u16.to_be_bytes());
        let err = decode_swf_jpeg_bitmap_tag(21, &tag, None).unwrap_err();
        assert!(err.contains("dimensions 4097x2048"), "{err}");
    }
}
