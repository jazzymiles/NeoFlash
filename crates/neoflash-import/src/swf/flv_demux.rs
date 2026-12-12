//! Pure-Rust FLV (`video/x-flv`) demuxer, `onMetaData` AMF0 inspector, and stateful windowed
//! frame decoder for Sorenson Spark (`codec_id == 2`), ScreenVideo v1 (`3`), On2 VP6 (`4`),
//! On2 VP6 with Alpha (`5`), and ScreenVideo v2 (`6`).

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex};

use neoflash_core::DecodedImage;

use super::media::{
    apply_screen_video_packet, is_screen_video_keyframe, is_screen_video_v2_keyframe,
};
use super::video_sorenson::SorensonSparkDecoder;
use super::video_vp6::Vp6StreamDecoder;

const MAX_FLV_INDEXED_FRAMES: usize = 216_000;

/// Metadata and frame table for a pure-Rust decodable `.flv` video stream.
#[derive(Debug)]
pub struct FlvIndexedContainer {
    pub codec_id: u8,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_ms: u32,
    /// True if an audio tag was present, independently of the FLV header flags.
    pub has_audio: bool,
    complete: bool,
    frames: Vec<FlvIndexedFrame>,
    live: Mutex<Option<CachedFlvDecodeCursor>>,
}

#[derive(Clone, Copy, Debug)]
struct FlvIndexedFrame {
    timestamp_ms: u32,
    is_keyframe: bool,
    crop_xy: (u8, u8),
    payload_offset: usize,
    payload_len: usize,
}

#[derive(Debug)]
enum FlvCodecRunner {
    Sorenson(SorensonSparkDecoder),
    ScreenVideo {
        codec_id: u8,
        width: u16,
        height: u16,
        canvas: Vec<u8>,
    },
    Vp6(Vp6StreamDecoder),
}

#[derive(Debug)]
struct CachedFlvDecodeCursor {
    last_idx: usize,
    runner: FlvCodecRunner,
    last_image: Arc<DecodedImage>,
}

impl FlvCodecRunner {
    fn new(codec_id: u8, width: u32, height: u32) -> Result<Self, String> {
        match codec_id {
            2 => Ok(Self::Sorenson(SorensonSparkDecoder::new())),
            3 | 6 => {
                let w =
                    u16::try_from(width).map_err(|_| "Invalid ScreenVideo width.".to_owned())?;
                let h =
                    u16::try_from(height).map_err(|_| "Invalid ScreenVideo height.".to_owned())?;
                let len = (width as usize)
                    .checked_mul(height as usize)
                    .and_then(|px| px.checked_mul(4))
                    .ok_or_else(|| "ScreenVideo canvas size overflow.".to_owned())?;
                Ok(Self::ScreenVideo {
                    codec_id,
                    width: w,
                    height: h,
                    canvas: vec![0u8; len],
                })
            }
            4 => Ok(Self::Vp6(Vp6StreamDecoder::new(false))),
            5 => Ok(Self::Vp6(Vp6StreamDecoder::new(true))),
            other => Err(format!(
                "FLV video codec_id={other} is not supported by the pure-Rust FLV decoder."
            )),
        }
    }

    fn decode_step(
        &mut self,
        payload: &[u8],
        crop_xy: (u8, u8),
        display_dims: Option<(u32, u32)>,
    ) -> Result<DecodedImage, String> {
        match self {
            Self::Sorenson(dec) => dec.decode_frame(payload, None),
            Self::ScreenVideo {
                codec_id,
                width,
                height,
                canvas,
            } => {
                if !apply_screen_video_packet(*codec_id, payload, *width, *height, canvas) {
                    return Err(format!(
                        "Malformed ScreenVideo (codec_id={codec_id}) FLV packet."
                    ));
                }
                Ok(DecodedImage {
                    width: u32::from(*width),
                    height: u32::from(*height),
                    rgba: canvas.clone().into(),
                })
            }
            Self::Vp6(dec) => dec.decode_frame(payload, crop_xy, display_dims),
        }
    }
}

#[derive(Default)]
struct FlvScriptMeta {
    width: Option<u32>,
    height: Option<u32>,
    framerate: Option<f32>,
    duration_ms: Option<u32>,
}

fn skip_amf0_value(data: &[u8], pos: &mut usize, depth: u8) -> bool {
    if depth > 8 || *pos >= data.len() {
        return false;
    }
    let marker = data[*pos];
    *pos += 1;
    match marker {
        0x00 => {
            if *pos + 8 > data.len() {
                return false;
            }
            *pos += 8;
            true
        }
        0x01 => {
            if *pos + 1 > data.len() {
                return false;
            }
            *pos += 1;
            true
        }
        0x02 => {
            if *pos + 2 > data.len() {
                return false;
            }
            let slen = usize::from(u16::from_be_bytes([data[*pos], data[*pos + 1]]));
            *pos += 2;
            if *pos + slen > data.len() {
                return false;
            }
            *pos += slen;
            true
        }
        0x03 | 0x08 => {
            if marker == 0x08 {
                if *pos + 4 > data.len() {
                    return false;
                }
                *pos += 4;
            }
            loop {
                if *pos + 3 <= data.len()
                    && data[*pos] == 0
                    && data[*pos + 1] == 0
                    && data[*pos + 2] == 0x09
                {
                    *pos += 3;
                    return true;
                }
                if *pos + 2 > data.len() {
                    return false;
                }
                let klen = usize::from(u16::from_be_bytes([data[*pos], data[*pos + 1]]));
                *pos += 2;
                if *pos + klen > data.len() {
                    return false;
                }
                *pos += klen;
                if !skip_amf0_value(data, pos, depth + 1) {
                    return false;
                }
            }
        }
        0x05 | 0x06 => true,
        0x0A => {
            if *pos + 4 > data.len() {
                return false;
            }
            let count =
                u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]])
                    as usize;
            *pos += 4;
            if count > 4096 {
                return false;
            }
            for _ in 0..count {
                if !skip_amf0_value(data, pos, depth + 1) {
                    return false;
                }
            }
            true
        }
        0x0B => {
            if *pos + 10 > data.len() {
                return false;
            }
            *pos += 10;
            true
        }
        0x0C => {
            if *pos + 4 > data.len() {
                return false;
            }
            let slen =
                u32::from_be_bytes([data[*pos], data[*pos + 1], data[*pos + 2], data[*pos + 3]])
                    as usize;
            *pos += 4;
            if *pos + slen > data.len() {
                return false;
            }
            *pos += slen;
            true
        }
        _ => false,
    }
}

fn parse_flv_on_metadata(body: &[u8], out: &mut FlvScriptMeta) {
    if body.len() < 13 || body[0] != 0x02 {
        return;
    }
    let name_len = usize::from(u16::from_be_bytes([body[1], body[2]]));
    if 3 + name_len >= body.len() || &body[3..3 + name_len] != b"onMetaData" {
        return;
    }
    let mut pos = 3 + name_len;
    let container_marker = body[pos];
    pos += 1;
    if container_marker == 0x08 {
        if pos + 4 > body.len() {
            return;
        }
        pos += 4;
    } else if container_marker != 0x03 {
        return;
    }

    while pos + 2 <= body.len() {
        if pos + 3 <= body.len() && body[pos] == 0 && body[pos + 1] == 0 && body[pos + 2] == 0x09 {
            break;
        }
        let klen = usize::from(u16::from_be_bytes([body[pos], body[pos + 1]]));
        pos += 2;
        if pos + klen >= body.len() {
            break;
        }
        let key = std::str::from_utf8(&body[pos..pos + klen]).unwrap_or("");
        pos += klen;
        if body[pos] == 0x00 && pos + 9 <= body.len() {
            let bytes: [u8; 8] = body[pos + 1..pos + 9].try_into().unwrap();
            let num = f64::from_be_bytes(bytes);
            pos += 9;
            if num.is_finite() {
                match key {
                    "width" if (1.0..=4096.0).contains(&num) => {
                        out.width = Some(num.round() as u32)
                    }
                    "height" if (1.0..=4096.0).contains(&num) => {
                        out.height = Some(num.round() as u32);
                    }
                    "framerate" | "fps" if num > 0.0 && num <= 240.0 => {
                        out.framerate = Some((num as f32).clamp(1.0, 120.0));
                    }
                    "duration" if num > 0.0 && num <= 7200.0 => {
                        out.duration_ms = Some((num * 1000.0).round() as u32);
                    }
                    _ => {}
                }
            }
        } else if !skip_amf0_value(body, &mut pos, 0) {
            break;
        }
    }
}

fn inspect_screen_video_dims(codec_id: u8, payload: &[u8]) -> Option<(u32, u32)> {
    let min_len = if codec_id == 6 { 5 } else { 4 };
    if payload.len() < min_len {
        return None;
    }
    let w = u32::from(u16::from_be_bytes([payload[0], payload[1]]) & 0x0FFF);
    let h = u32::from(u16::from_be_bytes([payload[2], payload[3]]) & 0x0FFF);
    (w > 0 && h > 0 && w <= 4096 && h <= 4096).then_some((w, h))
}

/// Index an `.flv` byte buffer for pure-Rust video decoding (`codec_id` `2..=6`).
///
/// Returns `Ok(None)` when the container is not an FLV or uses `codec_id == 7` (`AVC` / `H.264`)
/// or another codec requiring an external media decoder, and `Err(...)` when a supported legacy
/// FLV stream is corrupt or exceeds bounds.
pub fn index_flv_container(bytes: &[u8]) -> Result<Option<FlvIndexedContainer>, String> {
    if bytes.len() < 13 || &bytes[0..3] != b"FLV" {
        return Ok(None);
    }
    let data_offset = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]) as usize;
    if data_offset < 9 || data_offset.saturating_add(4) > bytes.len() {
        return Err("Truncated FLV container header.".to_owned());
    }

    let mut pos = data_offset + 4; // skip PrevTagSize0
    let mut meta = FlvScriptMeta::default();
    let mut has_audio = false;
    let mut stream_codec_id: Option<u8> = None;
    let mut frames = Vec::new();

    while pos + 11 <= bytes.len() {
        let tag_type = bytes[pos];
        let data_size = (usize::from(bytes[pos + 1]) << 16)
            | (usize::from(bytes[pos + 2]) << 8)
            | usize::from(bytes[pos + 3]);
        let ts_low = (u32::from(bytes[pos + 4]) << 16)
            | (u32::from(bytes[pos + 5]) << 8)
            | u32::from(bytes[pos + 6]);
        let timestamp_ms = ts_low | (u32::from(bytes[pos + 7]) << 24);
        let body_start = pos + 11;
        let Some(body_end) = body_start.checked_add(data_size) else {
            break;
        };
        if body_end > bytes.len() {
            if frames.is_empty() {
                return Err("Truncated FLV tag payload.".to_owned());
            }
            break;
        }
        let body = &bytes[body_start..body_end];

        match tag_type {
            8 => has_audio = true,
            18 => parse_flv_on_metadata(body, &mut meta),
            9 if !body.is_empty() => {
                let hdr = body[0];
                let frame_type = (hdr >> 4) & 0x0F;
                let codec_id = hdr & 0x0F;
                if frame_type != 5 {
                    if !matches!(codec_id, 2..=6) {
                        return Ok(None);
                    }
                    if let Some(prev_codec) = stream_codec_id {
                        if prev_codec != codec_id {
                            return Err(format!(
                                "FLV stream switches video codec mid-stream ({prev_codec} -> {codec_id})."
                            ));
                        }
                    } else {
                        stream_codec_id = Some(codec_id);
                    }

                    let (crop_xy, payload_rel) = if matches!(codec_id, 4 | 5) {
                        if body.len() < 3 {
                            return Err("Truncated On2 VP6 FLV video tag.".to_owned());
                        }
                        ((body[1] >> 4, body[1] & 0x0F), 2usize)
                    } else {
                        if body.len() < 2 {
                            return Err("Truncated FLV video tag.".to_owned());
                        }
                        ((0, 0), 1usize)
                    };
                    let payload_offset = body_start + payload_rel;
                    let payload_len = data_size - payload_rel;
                    let payload = &bytes[payload_offset..payload_offset + payload_len];

                    let is_keyframe = match codec_id {
                        2 => SorensonSparkDecoder::inspect_is_keyframe(payload)
                            .unwrap_or(frame_type == 1),
                        3 => is_screen_video_keyframe(payload, 0, 0).unwrap_or(frame_type == 1),
                        4 => Vp6StreamDecoder::inspect_is_keyframe(payload, false)
                            .unwrap_or(frame_type == 1),
                        5 => Vp6StreamDecoder::inspect_is_keyframe(payload, true)
                            .unwrap_or(frame_type == 1),
                        6 => is_screen_video_v2_keyframe(payload, 0, 0).unwrap_or(frame_type == 1),
                        _ => frame_type == 1,
                    };

                    if frames.len() >= MAX_FLV_INDEXED_FRAMES {
                        return Err(format!(
                            "FLV video exceeds the {MAX_FLV_INDEXED_FRAMES}-frame indexing budget."
                        ));
                    }
                    frames.push(FlvIndexedFrame {
                        timestamp_ms,
                        is_keyframe: is_keyframe || frames.is_empty(),
                        crop_xy,
                        payload_offset,
                        payload_len,
                    });
                }
            }
            _ => {}
        }

        pos = body_end.saturating_add(4); // advance past PreviousTagSizeN
    }

    let Some(codec_id) = stream_codec_id else {
        return Ok(None);
    };
    if frames.is_empty() {
        return Err("FLV stream contains 0 decodable video frames.".to_owned());
    }

    // Decode frame 0 once to validate the bitstream, resolve exact pixel dimensions, and seed
    // the sequential decode cursor so the first window read does zero duplicate work.
    let f0 = frames[0];
    let f0_payload = &bytes[f0.payload_offset..f0.payload_offset + f0.payload_len];
    let meta_dims = match (meta.width, meta.height) {
        (Some(w), Some(h)) => Some((w, h)),
        _ => None,
    };
    let (init_w, init_h) = if matches!(codec_id, 3 | 6) {
        inspect_screen_video_dims(codec_id, f0_payload)
            .or(meta_dims)
            .ok_or_else(|| "Invalid ScreenVideo dimensions in FLV frame 0.".to_owned())?
    } else {
        meta_dims.unwrap_or((16, 16))
    };

    let mut runner = FlvCodecRunner::new(codec_id, init_w, init_h)?;
    let first_img = runner.decode_step(f0_payload, f0.crop_xy, meta_dims)?;
    let width = first_img.width;
    let height = first_img.height;
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return Err(format!(
            "FLV decoded dimensions {width}x{height} are outside supported 1..=4096 bounds."
        ));
    }

    let fps = meta
        .framerate
        .or_else(|| {
            if frames.len() >= 2 {
                let span_ms = frames
                    .last()?
                    .timestamp_ms
                    .saturating_sub(frames.first()?.timestamp_ms);
                if span_ms > 0 {
                    let est = ((frames.len() - 1) as f64 * 1000.0) / f64::from(span_ms);
                    if est.is_finite() && est > 0.0 {
                        return Some((est as f32).clamp(1.0, 120.0));
                    }
                }
            }
            None
        })
        .unwrap_or(25.0);

    let frame_dur_ms = ((1000.0 / f64::from(fps)).round() as u32).max(1);
    let computed_dur_ms = frames.last().map_or(frame_dur_ms, |f| {
        f.timestamp_ms.saturating_add(frame_dur_ms)
    });
    let duration_ms = meta.duration_ms.unwrap_or(0).max(computed_dur_ms).max(1);

    Ok(Some(FlvIndexedContainer {
        codec_id,
        width,
        height,
        fps,
        duration_ms,
        has_audio,
        complete: pos == bytes.len(),
        frames,
        live: Mutex::new(Some(CachedFlvDecodeCursor {
            last_idx: 0,
            runner,
            last_image: Arc::new(first_img),
        })),
    }))
}

impl FlvIndexedContainer {
    /// Borrow the codec packet for lossless remuxing from the same buffer used
    /// to build this index. The FLV frame header and VP6 crop byte are excluded.
    /// Decoders may preview a truncated tail, but publishers need all packets.
    pub fn encoded_frame<'a>(&self, bytes: &'a [u8], index: usize) -> Option<&'a [u8]> {
        if !self.complete {
            return None;
        }
        let frame = self.frames.get(index)?;
        bytes.get(frame.payload_offset..frame.payload_offset.checked_add(frame.payload_len)?)
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn timestamp_ms_at(&self, index: usize) -> Option<u32> {
        self.frames.get(index).map(|f| f.timestamp_ms)
    }

    pub fn frame_index_at_ms(&self, target_ms: u32) -> Option<usize> {
        if self.frames.is_empty() {
            return None;
        }
        Some(
            self.frames
                .partition_point(|f| f.timestamp_ms <= target_ms)
                .saturating_sub(1),
        )
    }

    /// Decode `[start_idx .. start_idx + count)` into `(frame_index, timestamp_ms, Arc<DecodedImage>)`,
    /// reusing the live sequential decoder cursor on forward playback or replaying from the
    /// nearest preceding keyframe on random seeks.
    pub fn decode_window(
        &self,
        bytes: &[u8],
        start_idx: usize,
        count: usize,
    ) -> Result<Vec<(usize, u32, Arc<DecodedImage>)>, String> {
        if count == 0 || start_idx >= self.frames.len() {
            return Ok(Vec::new());
        }
        let end_idx = start_idx.saturating_add(count).min(self.frames.len());
        let display_dims = Some((self.width, self.height));

        let mut guard = self
            .live
            .lock()
            .map_err(|_| "FLV decoder mutex poisoned.".to_owned())?;

        let nearest_kf = self.frames[..=start_idx]
            .iter()
            .rposition(|f| f.is_keyframe)
            .unwrap_or(0);

        // Reuse the live sequential cursor when it is already positioned at or after `nearest_kf`
        // and no later than `start_idx`.
        let can_reuse = guard
            .as_ref()
            .is_some_and(|c| c.last_idx >= nearest_kf && c.last_idx <= start_idx);

        if !can_reuse {
            let mut fresh = FlvCodecRunner::new(self.codec_id, self.width, self.height)?;
            let kf = self.frames[nearest_kf];
            let kf_slice = bytes
                .get(kf.payload_offset..kf.payload_offset + kf.payload_len)
                .ok_or_else(|| "Truncated FLV keyframe slice.".to_owned())?;
            let kf_img = fresh.decode_step(kf_slice, kf.crop_xy, display_dims)?;
            *guard = Some(CachedFlvDecodeCursor {
                last_idx: nearest_kf,
                runner: fresh,
                last_image: Arc::new(kf_img),
            });
        }

        let cursor = guard.as_mut().unwrap();
        let mut out = Vec::with_capacity(end_idx - start_idx);

        if cursor.last_idx == start_idx {
            out.push((
                start_idx,
                self.frames[start_idx].timestamp_ms,
                cursor.last_image.clone(),
            ));
        }

        let decode_from = (cursor.last_idx + 1).max(nearest_kf + 1);
        for idx in decode_from..end_idx {
            let entry = self.frames[idx];
            let Some(slice) =
                bytes.get(entry.payload_offset..entry.payload_offset + entry.payload_len)
            else {
                *guard = None;
                return Err(format!("Truncated FLV video frame #{idx} payload."));
            };
            let img = match cursor
                .runner
                .decode_step(slice, entry.crop_xy, display_dims)
            {
                Ok(img) => Arc::new(img),
                Err(err) => {
                    *guard = None;
                    return Err(err);
                }
            };
            cursor.last_idx = idx;
            cursor.last_image = img.clone();
            if idx >= start_idx {
                out.push((idx, entry.timestamp_ms, img));
            }
        }

        Ok(out)
    }
}
