//! Bounded SWF media extraction shared by the HTML5 publisher and Loader.
//! Never interprets actions or follows URLs contained in a movie.

mod video_sorenson;
mod video_vp6;
mod video_yuv;

pub use video_sorenson::SorensonSparkDecoder;
pub use video_vp6::Vp6StreamDecoder;

use std::collections::BTreeMap;

pub const MAX_SWF_DECOMPRESSED_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_SWF_FRAMES: u32 = 4096;
const MAX_SWF_TAGS: usize = 32768;

/// Converted payloads indexed by DefineVideoStream character id within one source SWF.
pub type VideoProxies = BTreeMap<u16, crate::ResourcePayload>;

pub fn decode_swf_body(bytes: &[u8]) -> Result<Vec<u8>, String> {
    decode_swf_body_bounded(bytes, MAX_SWF_DECOMPRESSED_BYTES)
}

fn decode_swf_body_bounded(bytes: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    if bytes.len() < 12 {
        return Err("SWF payload is shorter than 12 bytes.".into());
    }
    let sig = &bytes[0..3];
    if sig != b"FWS" && sig != b"CWS" && sig != b"ZWS" {
        return Err("Unsupported SWF signature.".into());
    }
    let file_len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if bytes.len() > limit || file_len as usize > limit {
        return Err("SWF payload exceeds 64 MiB limit.".into());
    }
    // Never use FileLength alone for allocation or expansion limits. Malformed
    // compressed SWFs can understate their actual size.
    let body: Vec<u8> = if sig == b"FWS" {
        bytes[8..].to_vec()
    } else if sig == b"CWS" {
        crate::as_binary::binary_transform("uncompress", &bytes[8..], "", "zlib", limit - 8)
            .map_err(|e| format!("Invalid CWS zlib stream: {e}"))?
    } else {
        if bytes.len() < 17 {
            return Err("Truncated ZWS LZMA header.".into());
        }
        let uncomp_len = u64::from(file_len.saturating_sub(8));
        let mut lzma_stream = Vec::with_capacity(13 + (bytes.len() - 17));
        lzma_stream.extend_from_slice(&bytes[12..17]);
        lzma_stream.extend_from_slice(&uncomp_len.to_le_bytes());
        lzma_stream.extend_from_slice(&bytes[17..]);
        crate::as_binary::binary_transform("uncompress", &lzma_stream, "", "lzma", limit - 8)
            .map_err(|e| format!("Invalid ZWS LZMA stream: {e}"))?
    };

    Ok(body)
}

/// Split a bounded movie or sprite tag stream without reading outside a tag.
pub fn parse_tag_slice(data: &[u8]) -> Result<Vec<(u16, &[u8])>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos + 2 <= data.len() && out.len() < MAX_SWF_TAGS {
        let hdr = u16::from_le_bytes([data[pos], data[pos + 1]]);
        pos += 2;
        let code = hdr >> 6;
        let mut len = usize::from(hdr & 0x3F);
        if len == 0x3F {
            if pos + 4 > data.len() {
                break;
            }
            len = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]])
                as usize;
            pos += 4;
        }
        if code == 0 {
            break;
        }
        let end = pos.saturating_add(len).min(data.len());
        out.push((code, &data[pos..end]));
        pos = end;
    }
    Ok(out)
}

#[derive(Clone, Debug)]
pub struct SwfVideoStreamDef {
    pub stream_id: u16,
    pub num_frames: u16,
    pub width: u16,
    pub height: u16,
    pub codec_id: u8,
    pub frames: BTreeMap<u16, Vec<u8>>,
}

/// Read only the header and video tags, with the same frame rate as Loader.
pub fn embedded_video_streams(
    bytes: &[u8],
) -> Result<(f64, BTreeMap<u16, SwfVideoStreamDef>), String> {
    let body = decode_swf_body(bytes)?;
    let nbits = body.first().ok_or("Missing SWF frame rectangle")? >> 3;
    let offset = (5 + usize::from(nbits) * 4).div_ceil(8);
    let header = body
        .get(offset..offset + 4)
        .ok_or("Truncated SWF movie header")?;
    let fps = (f64::from(u16::from_le_bytes([header[0], header[1]])) / 256.0).clamp(1.0, 120.0);
    let tags = parse_tag_slice(&body[offset + 4..])?;
    Ok((fps, collect_video_streams(&tags)))
}

/// DefineVideoStream is global, but VideoFrame tags may live on a sprite timeline.
pub fn collect_video_streams(tags: &[(u16, &[u8])]) -> BTreeMap<u16, SwfVideoStreamDef> {
    let mut defs = BTreeMap::new();
    let mut accept = |code, bytes| match code {
        60 => decode_define_video_stream_tag(&mut defs, bytes),
        61 => decode_video_frame_tag(&mut defs, bytes),
        _ => {}
    };
    for &(code, bytes) in tags {
        if code == 39 && bytes.len() >= 4 {
            if let Ok(sprite_tags) = parse_tag_slice(&bytes[4..]) {
                for (sub_code, payload) in sprite_tags {
                    accept(sub_code, payload);
                }
            }
        } else {
            accept(code, bytes);
        }
    }
    defs
}

fn decode_define_video_stream_tag(defs: &mut BTreeMap<u16, SwfVideoStreamDef>, data: &[u8]) {
    if data.len() < 10 {
        return;
    }
    let stream_id = u16::from_le_bytes([data[0], data[1]]);
    let num_frames = u16::from_le_bytes([data[2], data[3]]);
    let width = u16::from_le_bytes([data[4], data[5]]).clamp(1, 4096);
    let height = u16::from_le_bytes([data[6], data[7]]).clamp(1, 4096);
    let codec_id = data[9];
    defs.insert(
        stream_id,
        SwfVideoStreamDef {
            stream_id,
            num_frames,
            width,
            height,
            codec_id,
            frames: BTreeMap::new(),
        },
    );
}

fn decode_video_frame_tag(defs: &mut BTreeMap<u16, SwfVideoStreamDef>, data: &[u8]) {
    if data.len() < 4 {
        return;
    }
    let stream_id = u16::from_le_bytes([data[0], data[1]]);
    let frame_num = u16::from_le_bytes([data[2], data[3]]);
    if let Some(def) = defs.get_mut(&stream_id)
        && def.frames.len() < MAX_SWF_FRAMES as usize
    {
        def.frames.insert(frame_num, data[4..].to_vec());
    }
}

pub fn build_flv_from_video_frames(def: &SwfVideoStreamDef, fps: f64) -> Vec<u8> {
    let mut flv = Vec::new();
    // FLV v1 header: signature "FLV", version 1, flags 0x01 (video), header size 9, PreviousTagSize0 = 0
    flv.extend_from_slice(&[b'F', b'L', b'V', 0x01, 0x01, 0x00, 0x00, 0x00, 0x09]);
    flv.extend_from_slice(&0u32.to_be_bytes());
    let eff_fps = fps.clamp(1.0, 120.0);

    for (idx, (&frame_num, raw)) in def.frames.iter().enumerate() {
        let ts_ms = ((f64::from(frame_num) * 1000.0) / eff_fps).round().max(0.0) as u32;
        // VP6 packets start with a codec bitstream; its quantizer can look
        // exactly like an FLV tag header. SWF omits both FLV framing bytes.
        let vp6 = matches!(def.codec_id, 4 | 5);
        let already_prefixed = !vp6
            && raw.len() >= 5
            && (raw[0] & 0x0F) == def.codec_id
            && matches!(raw[0] >> 4, 1..=3)
            && (def.codec_id != 3
                || ((u16::from_be_bytes([raw[1], raw[2]]) & 0x0FFF) == def.width
                    && (u16::from_be_bytes([raw[3], raw[4]]) & 0x0FFF) == def.height));

        let data_size = if already_prefixed {
            raw.len()
        } else if vp6 {
            raw.len() + 2
        } else if def.codec_id == 7 {
            raw.len() + 5 // AVC: header byte + AVCPacketType(1) + CompositionTime(3)
        } else {
            raw.len() + 1
        } as u32;

        // TagType = 9 (video)
        flv.push(0x09);
        // DataSize (UI24 BE)
        flv.push(((data_size >> 16) & 0xFF) as u8);
        flv.push(((data_size >> 8) & 0xFF) as u8);
        flv.push((data_size & 0xFF) as u8);
        // Timestamp (UI24 BE) + TimestampExtended (UI8)
        flv.push(((ts_ms >> 16) & 0xFF) as u8);
        flv.push(((ts_ms >> 8) & 0xFF) as u8);
        flv.push((ts_ms & 0xFF) as u8);
        flv.push(((ts_ms >> 24) & 0xFF) as u8);
        // StreamID (UI24 = 0)
        flv.extend_from_slice(&[0, 0, 0]);

        if already_prefixed {
            flv.extend_from_slice(raw);
        } else {
            let key_frame = match def.codec_id {
                4 => raw.first().is_some_and(|b| b & 0x80 == 0),
                // VP6A has a 24-bit offset before the colour packet.
                5 => raw.get(3).is_some_and(|b| b & 0x80 == 0),
                _ => idx == 0,
            };
            let frame_type: u8 = if key_frame { 1 } else { 2 };
            flv.push((frame_type << 4) | (def.codec_id & 0x0F));
            if vp6 {
                // FLV HorizontalAdjustment and VerticalAdjustment remove
                // padding up to the nearest 16-pixel VP6 macroblock.
                let pad = |n: u16| ((16 - n % 16) % 16) as u8;
                flv.push((pad(def.width) << 4) | pad(def.height));
            } else if def.codec_id == 7 {
                flv.extend_from_slice(&[1, 0, 0, 0]); // AVC NALU
            }
            flv.extend_from_slice(raw);
        }
        let prev_tag_size = 11u32.saturating_add(data_size);
        flv.extend_from_slice(&prev_tag_size.to_be_bytes());
    }
    flv
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swf_video_vp6_adjustment_frame_type_and_timestamps() {
        let mut def = SwfVideoStreamDef {
            stream_id: 17,
            num_frames: 2,
            width: 30,
            height: 20,
            codec_id: 4,
            // A valid VP6 quantizer can be mistaken for an FLV header.
            frames: BTreeMap::from([(0, vec![0x14, 2, 3, 4, 5]), (1, vec![0x86, 7])]),
        };
        let flv = build_flv_from_video_frames(&def, 25.0);
        assert_eq!(&flv[24..31], &[0x14, 0x2c, 0x14, 2, 3, 4, 5]);
        assert_eq!(&flv[39..42], &[0, 0, 40]);
        assert_eq!(&flv[46..50], &[0x24, 0x2c, 0x86, 7]);
        def.codec_id = 5;
        def.frames = BTreeMap::from([(0, vec![0, 0, 2, 0x80, 5, 6])]);
        let alpha = build_flv_from_video_frames(&def, 25.0);
        assert_eq!(&alpha[24..32], &[0x25, 0x2c, 0, 0, 2, 0x80, 5, 6]);
    }

    #[test]
    fn swf_video_allows_large_movies_but_checks_declared_and_actual_sizes() {
        let mut bytes = vec![0; crate::MAX_RESOURCE_BYTES + 16];
        bytes[..4].copy_from_slice(b"FWS\x08");
        let len = bytes.len() as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        assert_eq!(decode_swf_body(&bytes).unwrap().len(), bytes.len() - 8);
        bytes.truncate(18);
        for sig in [b"FWS", b"CWS", b"ZWS"] {
            bytes[..3].copy_from_slice(sig);
            bytes[4..8].copy_from_slice(&(MAX_SWF_DECOMPRESSED_BYTES as u32 + 1).to_le_bytes());
            assert!(decode_swf_body(&bytes).unwrap_err().contains("64 MiB"));
        }
        let mut cws = b"CWS\x08\x0c\x00\x00\x00".to_vec();
        cws.extend(
            crate::as_binary::binary_transform("compress", &[0; 2048], "", "zlib", 4096).unwrap(),
        );
        assert!(
            decode_swf_body_bounded(&cws, 128)
                .unwrap_err()
                .contains("limit")
        );
    }
}
