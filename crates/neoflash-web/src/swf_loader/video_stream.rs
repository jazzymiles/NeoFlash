//! On-demand decoding for a mounted SWF. Keep the original packets (including
//! VP6 alpha) in one resource and share that Arc across placements. Each
//! placement needs its own reference pictures and one current RGBA surface.
use super::{MAX_BITMAP_RAW_BYTES, MAX_SWF_FRAMES, media::apply_screen_video_packet};
use crate::{WebPlayer, display_error};
use neoflash_core::{
    ResourcePayload, ResourceUnit,
    swf_video::{SorensonSparkDecoder, SwfVideoStreamDef, Vp6StreamDecoder},
};
use std::ops::Range;
use wasm_bindgen::prelude::*;

pub(super) const MIME: &str = "video/x-neoflash-swf";

// Internal, never a Flash download. The header stores the DefineVideoStream
// data required by our decoders. Packets retain their original frame numbers
// (including gaps), unlike a re-timed external movie.
pub(super) fn packet_resource(
    def: &SwfVideoStreamDef,
    id: &str,
    path: &str,
) -> Result<ResourceUnit, String> {
    let len = def.frames.values().try_fold(11usize, |n, packet| {
        n.checked_add(6)?.checked_add(packet.len())
    });
    let len = len
        .filter(|&n| n <= neoflash_core::MAX_RESOURCE_BYTES)
        .ok_or("compressed packets exceed the 16 MiB resource limit")?;
    check_header(def.codec_id, def.width, def.height)?;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(b"NFV1");
    out.push(def.codec_id);
    for value in [def.stream_id, def.width, def.height] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for (number, packet) in &def.frames {
        if u32::from(*number) >= MAX_SWF_FRAMES {
            return Err("packet number exceeds the SWF frame limit".into());
        }
        out.extend_from_slice(&number.to_le_bytes());
        out.extend_from_slice(&(packet.len() as u32).to_le_bytes());
        out.extend_from_slice(packet);
    }
    ResourceUnit::from_bytes(id, format!("{path}.nfsv"), MIME, &out).map_err(|e| e.to_string())
}

fn check_header(codec: u8, width: u16, height: u16) -> Result<(), String> {
    if !matches!(codec, 2..=5) {
        return Err(format!("unsupported runtime codec {codec}"));
    }
    if width.min(height) == 0 || width.max(height) > 1920 || width.min(height) > 1080 {
        return Err(format!(
            "{width}×{height} exceeds the 1920×1080 decoder limit"
        ));
    }
    Ok(())
}

struct Packet {
    frame: u16,
    data: Range<usize>,
    restart: usize,
}

enum Decoder {
    Screen,
    Spark(Box<SorensonSparkDecoder>),
    Vp6(Box<Vp6StreamDecoder>),
}

fn keyframe(codec: u8, data: &[u8]) -> bool {
    match codec {
        2 => SorensonSparkDecoder::inspect_is_keyframe(data) == Some(true),
        4 => Vp6StreamDecoder::inspect_is_keyframe(data, false) == Some(true),
        5 if data.len() > 3 => {
            // A colour keyframe alone does not reset a dependent alpha plane.
            let offset = u32::from_be_bytes([0, data[0], data[1], data[2]]) as usize;
            Vp6StreamDecoder::inspect_is_keyframe(data, true) == Some(true)
                && data.get(3 + offset).is_some_and(|b| b & 0x80 == 0)
        }
        // ScreenVideo packets can reuse any block of the previous picture.
        _ => false,
    }
}

pub(crate) struct Stream {
    id: u16,
    codec: u8,
    width: u16,
    height: u16,
    packets: Vec<Packet>,
    payload: ResourcePayload,
    next: usize,
    decoder: Decoder,
    rgba: Vec<u8>,
}

impl Stream {
    fn open(resource: &ResourceUnit) -> Result<Self, String> {
        let bytes = resource.decoded_slice().map_err(|e| e.to_string())?;
        if resource.media_type != MIME || bytes.len() < 11 || !bytes.starts_with(b"NFV1") {
            return Err("invalid mounted SWF video resource".into());
        }
        let codec = bytes[4];
        let id = u16::from_le_bytes([bytes[5], bytes[6]]);
        let width = u16::from_le_bytes([bytes[7], bytes[8]]);
        let height = u16::from_le_bytes([bytes[9], bytes[10]]);
        check_header(codec, width, height)?;
        let mut packets: Vec<Packet> = Vec::new();
        let mut start = 11usize;
        let mut restart = 0;
        while start < bytes.len() {
            let header = bytes
                .get(start..start + 6)
                .ok_or("truncated packet header")?;
            let frame = u16::from_le_bytes([header[0], header[1]]);
            if u32::from(frame) >= MAX_SWF_FRAMES
                || packets.last().is_some_and(|p| p.frame >= frame)
            {
                return Err("invalid SWF video packet order".into());
            }
            let len = u32::from_le_bytes([header[2], header[3], header[4], header[5]]) as usize;
            start += 6;
            if len > bytes.len() - start {
                return Err(format!("truncated video packet {frame}"));
            }
            let data = start..start + len;
            if keyframe(codec, &bytes[data.clone()]) {
                restart = packets.len();
            }
            packets.push(Packet {
                frame,
                data,
                restart,
            });
            start += len;
        }
        if packets.is_empty() {
            return Err("missing SWF video packets".into());
        }
        let decoder = match codec {
            2 => Decoder::Spark(Box::default()),
            3 => Decoder::Screen,
            _ => Decoder::Vp6(Box::new(Vp6StreamDecoder::new(codec == 5))),
        };
        Ok(Self {
            id,
            codec,
            width,
            height,
            packets,
            payload: resource.data_base64.clone(),
            next: 0,
            decoder,
            rgba: Vec::new(),
        })
    }

    fn frame_bytes(&self) -> usize {
        usize::from(self.width) * usize::from(self.height) * 4
    }

    // One bounded turn. An empty result asks the host to resume after yielding
    // to input. A newer seek can replace the goal between turns.
    fn seek(&mut self, frame: u32) -> Result<Vec<u8>, String> {
        let end = self
            .packets
            .partition_point(|p| u32::from(p.frame) <= frame);
        if end == 0 {
            return Ok(vec![0; self.frame_bytes()]);
        }
        let restart = self.packets[end - 1].restart;
        if self.next > end || self.next < restart {
            self.next = restart;
            match &mut self.decoder {
                Decoder::Spark(d) => d.reset(),
                Decoder::Vp6(d) => d.reset(),
                Decoder::Screen => self.rgba.clear(),
            }
        }
        let frame_bytes = self.frame_bytes();
        let limit = (4 * 1024 * 1024 / frame_bytes).clamp(1, 8);
        let bytes = self.payload.as_decoded_slice().map_err(|e| e.to_string())?;
        for packet in &self.packets[self.next..end.min(self.next + limit)] {
            let raw = &bytes[packet.data.clone()];
            let dims = (u32::from(self.width), u32::from(self.height));
            let decoded = match &mut self.decoder {
                Decoder::Spark(d) => d.decode_frame(raw, None),
                Decoder::Vp6(d) => d.decode_frame(raw, (0, 0), Some(dims)),
                Decoder::Screen => {
                    if self.rgba.is_empty() {
                        self.rgba.resize(frame_bytes, 0);
                        for px in self.rgba.as_chunks_mut::<4>().0 {
                            px[3] = 255;
                        }
                    }
                    if !apply_screen_video_packet(raw, self.width, self.height, &mut self.rgba) {
                        return Err(format!("invalid ScreenVideo packet {}", packet.frame));
                    }
                    self.next += 1;
                    continue;
                }
            }
            .map_err(|e| format!("packet {}: {e}", packet.frame))?;
            if (decoded.width, decoded.height) != dims || decoded.rgba.len() != frame_bytes {
                return Err(format!(
                    "packet {} has inconsistent dimensions",
                    packet.frame
                ));
            }
            self.rgba.clear();
            self.rgba.extend_from_slice(&decoded.rgba);
            self.next += 1;
        }
        Ok(if self.next == end {
            self.rgba.clone()
        } else {
            Vec::new()
        })
    }
}

#[wasm_bindgen]
impl WebPlayer {
    pub fn swf_video_open_stream(&mut self, resource_id: &str) -> Result<String, JsValue> {
        let resource = self
            .project
            .resources
            .iter()
            .find(|r| r.id == resource_id)
            .ok_or_else(|| display_error("SWF video resource was unloaded"))?;
        let stream = Stream::open(resource).map_err(display_error)?;
        let total = self
            .swf_video_streams
            .values()
            .map(Stream::frame_bytes)
            .sum::<usize>();
        if self.swf_video_streams.len() >= 32 || total + stream.frame_bytes() > MAX_BITMAP_RAW_BYTES
        {
            return Err(display_error(
                "SWF video exceeds the 16 MiB active RGBA / 32 stream limit",
            ));
        }
        let handle = self.next_swf_video_stream;
        self.next_swf_video_stream = handle.wrapping_add(1).max(1);
        let info = serde_json::json!({"handle":handle,"id":stream.id,"codec":stream.codec,"width":stream.width,"height":stream.height});
        self.swf_video_streams.insert(handle, stream);
        Ok(info.to_string())
    }

    pub fn swf_video_frame_rgba(
        &mut self,
        handle: u32,
        milliseconds: u32,
    ) -> Result<Vec<u8>, JsValue> {
        // VideoCommand encodes placement ratios using the parent project's fps.
        let frame = (f64::from(milliseconds) * f64::from(self.project.fps) / 1000.0).round() as u32;
        self.swf_video_streams
            .get_mut(&handle)
            .ok_or_else(|| display_error("SWF video decoder was closed"))?
            .seek(frame)
            .map_err(display_error)
    }

    pub fn swf_video_close_stream(&mut self, handle: u32) {
        self.swf_video_streams.remove(&handle);
    }
}
