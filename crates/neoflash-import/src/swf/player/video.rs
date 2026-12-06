//! Stateful embedded SWF video decoder (`Sorenson Spark` `codec_id == 2`, `ScreenVideo` `3`,
//! `On2 VP6` `4`, `On2 VP6A` `5`, and `ScreenVideo v2` `6`) and Stage projector for
//! `SwfBytecodePlayer`.

use super::*;
use crate::swf::media::{
    apply_screen_video_packet, collect_swf_video_streams, encode_rgba_png,
    is_screen_video_keyframe, is_screen_video_v2_keyframe,
};
use crate::swf::video_sorenson::SorensonSparkDecoder;
use crate::swf::video_vp6::Vp6StreamDecoder;
use neoflash_core::ResourceUnit;
use std::ops::Bound::{Excluded, Included};

const MAX_SCANLINE_VIDEO_PIXELS: usize = 16_384;
const MAX_LIVE_VIDEO_RASTER_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(super) struct PlayerVideoStreamDef {
    pub width: u16,
    pub height: u16,
    pub deblocking: u8,
    pub smoothing: bool,
    pub codec_id: u8,
    pub packets: BTreeMap<u16, Vec<u8>>,
    pub keyframes: Vec<u16>,
}

#[derive(Debug)]
enum LiveVideoDecoder {
    ScreenVideo,
    Sorenson(SorensonSparkDecoder),
    Vp6(Vp6StreamDecoder),
}

impl LiveVideoDecoder {
    fn new(codec_id: u8) -> Self {
        match codec_id {
            2 => Self::Sorenson(SorensonSparkDecoder::new()),
            4 => Self::Vp6(Vp6StreamDecoder::new(false)),
            5 => Self::Vp6(Vp6StreamDecoder::new(true)),
            _ => Self::ScreenVideo,
        }
    }

    fn reset(&mut self) {
        match self {
            Self::ScreenVideo => {}
            Self::Sorenson(dec) => dec.reset(),
            Self::Vp6(dec) => dec.reset(),
        }
    }
}

#[derive(Debug)]
pub(super) struct LiveVideoStreamState {
    pub decoded_frame: Option<u16>,
    pub width: u16,
    pub height: u16,
    pub rgba: Vec<u8>,
    decoder: LiveVideoDecoder,
}

impl LiveVideoStreamState {
    fn new(def: &PlayerVideoStreamDef) -> Self {
        Self {
            decoded_frame: None,
            width: def.width,
            height: def.height,
            rgba: Vec::new(),
            decoder: LiveVideoDecoder::new(def.codec_id),
        }
    }

    fn invalidate(&mut self) {
        self.decoded_frame = None;
        self.rgba.clear();
        self.decoder.reset();
    }
}

pub(super) fn collect_player_video_streams(
    tag_stream: &[u8],
) -> BTreeMap<u16, PlayerVideoStreamDef> {
    let raw_streams = collect_swf_video_streams(tag_stream);
    let mut out = BTreeMap::new();
    for (cid, def) in raw_streams {
        if def.budget_exceeded || def.frames.is_empty() || !matches!(def.codec_id, 2..=6) {
            continue;
        }
        let width = def.raw_width.clamp(1, 4096);
        let height = def.raw_height.clamp(1, 4096);
        let raster_bytes = usize::from(width)
            .saturating_mul(usize::from(height))
            .saturating_mul(4);
        if raster_bytes == 0 || raster_bytes > MAX_LIVE_VIDEO_RASTER_BYTES {
            continue;
        }
        let mut keyframes = Vec::new();
        for (&fnum, pkt) in &def.frames {
            let is_kf = match def.codec_id {
                2 => SorensonSparkDecoder::inspect_is_keyframe(pkt),
                3 => is_screen_video_keyframe(pkt, width, height),
                4 => Vp6StreamDecoder::inspect_is_keyframe(pkt, false),
                5 => Vp6StreamDecoder::inspect_is_keyframe(pkt, true),
                6 => is_screen_video_v2_keyframe(pkt, width, height),
                _ => None,
            };
            if is_kf == Some(true) {
                keyframes.push(fnum);
            }
        }
        out.insert(
            cid,
            PlayerVideoStreamDef {
                width,
                height,
                deblocking: def.deblocking,
                smoothing: def.smoothing,
                codec_id: def.codec_id,
                packets: def.frames,
                keyframes,
            },
        );
    }
    out
}

fn collect_active_video_targets(
    display_list: &BTreeMap<u16, LiveSlot>,
    parent_frame: u32,
    defs: &BTreeMap<u16, PlayerVideoStreamDef>,
    active: &mut BTreeMap<u16, u16>,
) {
    for slot in display_list.values() {
        if let Some(def) = defs.get(&slot.character_id) {
            let max_pkt = def.packets.keys().next_back().copied().unwrap_or(0);
            let target = slot
                .ratio
                .unwrap_or_else(|| (parent_frame.min(u32::from(u16::MAX)) as u16).min(max_pkt));
            active.entry(slot.character_id).or_insert(target);
        }
        if !slot.children.is_empty() {
            collect_active_video_targets(&slot.children, slot.current_frame, defs, active);
        }
    }
}

fn apply_video_packet_step(
    def: &PlayerVideoStreamDef,
    state: &mut LiveVideoStreamState,
    pkt: &[u8],
) -> bool {
    match &mut state.decoder {
        LiveVideoDecoder::ScreenVideo => {
            apply_screen_video_packet(def.codec_id, pkt, def.width, def.height, &mut state.rgba)
        }
        LiveVideoDecoder::Sorenson(dec) => {
            let force_deblock = match def.deblocking {
                1 => Some(false),
                2..=5 => Some(true),
                _ => None,
            };
            let Ok(img) = dec.decode_frame(pkt, force_deblock) else {
                return false;
            };
            let Ok(w) = u16::try_from(img.width) else {
                return false;
            };
            let Ok(h) = u16::try_from(img.height) else {
                return false;
            };
            let raster_len = usize::from(w) * usize::from(h) * 4;
            if raster_len == 0 || raster_len > MAX_LIVE_VIDEO_RASTER_BYTES {
                return false;
            }
            state.width = w;
            state.height = h;
            state.rgba.clear();
            state.rgba.extend_from_slice(&img.rgba);
            true
        }
        LiveVideoDecoder::Vp6(dec) => {
            let dims = Some((u32::from(def.width), u32::from(def.height)));
            let Ok(img) = dec.decode_frame(pkt, (0, 0), dims) else {
                return false;
            };
            let Ok(w) = u16::try_from(img.width) else {
                return false;
            };
            let Ok(h) = u16::try_from(img.height) else {
                return false;
            };
            let raster_len = usize::from(w) * usize::from(h) * 4;
            if raster_len == 0 || raster_len > MAX_LIVE_VIDEO_RASTER_BYTES {
                return false;
            }
            state.width = w;
            state.height = h;
            state.rgba.clear();
            state.rgba.extend_from_slice(&img.rgba);
            true
        }
    }
}

fn decode_stream_to_target(
    def: &PlayerVideoStreamDef,
    state: &mut LiveVideoStreamState,
    target_frame: u16,
) {
    let Some((&effective_frame, _)) = def.packets.range(..=target_frame).next_back() else {
        state.invalidate();
        return;
    };
    let cur_expected_len = usize::from(state.width) * usize::from(state.height) * 4;
    if state.decoded_frame == Some(effective_frame)
        && cur_expected_len > 0
        && state.rgba.len() == cur_expected_len
    {
        return;
    }

    let nearest_kf = def
        .keyframes
        .iter()
        .copied()
        .rfind(|&kf| kf <= effective_frame);

    if let Some(cur) = state.decoded_frame
        && cur < effective_frame
        && cur_expected_len > 0
        && state.rgba.len() == cur_expected_len
        && nearest_kf.is_none_or(|kf| kf <= cur)
    {
        for (_, pkt) in def
            .packets
            .range((Excluded(cur), Included(effective_frame)))
        {
            if !apply_video_packet_step(def, state, pkt) {
                state.invalidate();
                return;
            }
        }
        state.decoded_frame = Some(effective_frame);
        return;
    }

    state.decoder.reset();
    state.width = def.width;
    state.height = def.height;
    let init_len = usize::from(def.width) * usize::from(def.height) * 4;
    state.rgba.resize(init_len, 0);
    for px in state.rgba.as_chunks_mut::<4>().0 {
        *px = [0, 0, 0, 255];
    }
    let replay_start = nearest_kf.unwrap_or(0);
    let mut any_applied = false;
    for (_, pkt) in def.packets.range(replay_start..=effective_frame) {
        if !apply_video_packet_step(def, state, pkt) {
            state.invalidate();
            return;
        }
        any_applied = true;
    }
    if any_applied {
        state.decoded_frame = Some(effective_frame);
    } else {
        state.invalidate();
    }
}

fn rgba_to_scanline_rectangles(sym_id: &str, width: u16, height: u16, rgba: &[u8]) -> Vec<Element> {
    let w = usize::from(width);
    let h = usize::from(height);
    let total_px = w.saturating_mul(h);
    if w == 0 || h == 0 || rgba.len() < total_px.saturating_mul(4) {
        return Vec::new();
    }
    let mut step = if total_px <= MAX_SCANLINE_VIDEO_PIXELS {
        1usize
    } else {
        total_px.div_ceil(MAX_SCANLINE_VIDEO_PIXELS).isqrt().max(1)
    };
    while w.div_ceil(step).saturating_mul(h.div_ceil(step)) > MAX_SCANLINE_VIDEO_PIXELS {
        step += 1;
    }

    let grid_cols = w.div_ceil(step);
    let grid_rows = h.div_ceil(step);
    let sample_cell = |col: usize, row: usize| -> [u8; 4] {
        let x = col * step;
        let y = row * step;
        let cw = (w - x).min(step);
        let ch = (h - y).min(step);
        let sx = x + cw / 2;
        let sy = y + ch / 2;
        let base = (sy * w + sx) * 4;
        [rgba[base], rgba[base + 1], rgba[base + 2], rgba[base + 3]]
    };

    let mut elements = Vec::new();
    let mut seq = 0usize;
    for row in 0..grid_rows {
        let y = row * step;
        let row_h = (h - y).min(step);
        let mut col = 0usize;
        while col < grid_cols {
            let color = sample_cell(col, row);
            let mut end_col = col + 1;
            while end_col < grid_cols && sample_cell(end_col, row) == color {
                end_col += 1;
            }
            let x = col * step;
            let end_x = (end_col * step).min(w);
            seq += 1;
            let tf = Transform {
                x: x as f64,
                y: y as f64,
                ..Transform::default()
            };
            elements.push(Element {
                id: format!("{sym_id}-svpx-{seq}"),
                name: String::new(),
                transform: tf,
                kind: ElementKind::Rectangle {
                    width: (end_x - x) as f64,
                    height: row_h as f64,
                    fill: color,
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Element::default()
            });
            col = end_col;
        }
    }
    elements
}

impl SwfBytecodePlayer {
    /// Return the decoded straight-RGBA pixels `(width, height, rgba)` of a currently displayed
    /// embedded SWF video (`codec_id` `2` Sorenson Spark, `3` ScreenVideo, `4` On2 VP6,
    /// `5` On2 VP6A, or `6` ScreenVideo v2) character on Stage.
    pub fn video_frame_rgba(&self, character_id: u16) -> Option<(u32, u32, &[u8])> {
        let _def = self.video_streams.get(&character_id)?;
        let state = self.live_videos.get(&character_id)?;
        state.decoded_frame?;
        let expected = usize::from(state.width) * usize::from(state.height) * 4;
        if expected == 0 || state.rgba.len() != expected {
            return None;
        }
        Some((u32::from(state.width), u32::from(state.height), &state.rgba))
    }

    pub(super) fn sync_live_video_streams(&mut self, root_displayed_frame: u32) {
        if self.video_streams.is_empty() {
            return;
        }
        let mut active_targets = BTreeMap::new();
        collect_active_video_targets(
            &self.display_list,
            root_displayed_frame,
            &self.video_streams,
            &mut active_targets,
        );
        self.live_videos
            .retain(|cid, _| active_targets.contains_key(cid));
        for (cid, target_frame) in active_targets {
            if let Some(def) = self.video_streams.get(&cid) {
                let state = self
                    .live_videos
                    .entry(cid)
                    .or_insert_with(|| LiveVideoStreamState::new(def));
                decode_stream_to_target(def, state, target_frame);
            }
        }
    }

    pub(super) fn build_video_scanline_symbol_overrides(
        &self,
        project: &Project,
        overrides: &mut HashMap<String, Symbol>,
    ) {
        for (&cid, state) in &self.live_videos {
            if state.decoded_frame.is_none() || state.rgba.is_empty() {
                continue;
            }
            if !self.video_streams.contains_key(&cid) {
                continue;
            }
            let sym_id = format!("swf-sym-{cid}");
            if project.symbol(&sym_id).is_none() && !overrides.contains_key(&sym_id) {
                continue;
            }
            let rects =
                rgba_to_scanline_rectangles(&sym_id, state.width, state.height, &state.rgba);
            if rects.is_empty() {
                continue;
            }
            overrides.insert(
                sym_id.clone(),
                Symbol {
                    id: sym_id.clone(),
                    name: format!("Video {cid}"),
                    folder: "Media".into(),
                    kind: SymbolKind::MovieClip,
                    class_name: None,
                    linkage_id: None,
                    timeline: Timeline {
                        frame_count: 1,
                        layers: vec![Layer {
                            id: format!("{sym_id}-rt-video"),
                            name: "Video".into(),
                            visible: true,
                            locked: false,
                            keyframes: vec![Keyframe {
                                frame: 0,
                                elements: rects,
                                ..Default::default()
                            }],
                            properties: LayerProperties::default(),
                        }],
                        scripts: Vec::new(),
                        guides: Vec::new(),
                    },
                },
            );
        }
    }

    pub(super) fn inject_video_png_resources(&self, overlay: &mut Project) {
        for (&cid, state) in &self.live_videos {
            if state.decoded_frame.is_none() || state.rgba.is_empty() {
                continue;
            }
            let Some(def) = self.video_streams.get(&cid) else {
                continue;
            };
            let w = u32::from(state.width);
            let h = u32::from(state.height);
            let Some(png) = encode_rgba_png(&state.rgba, w, h) else {
                continue;
            };
            let res_id = format!("swf-rt-video-bmp-{cid}");
            let Ok(unit) = ResourceUnit::from_bytes(
                res_id.clone(),
                format!("videos/rt-video-{cid}.png"),
                "image/png",
                &png,
            ) else {
                continue;
            };
            overlay.resources.retain(|r| r.id != res_id);
            overlay.resources.push(unit);
            let sym_id = format!("swf-sym-{cid}");
            let bmp_el = Element {
                id: format!("{sym_id}-rt-bmp"),
                name: String::new(),
                transform: Transform::default(),
                kind: ElementKind::Bitmap {
                    resource_id: res_id,
                    width: w,
                    height: h,
                    smoothing: def.smoothing,
                },
                ..Element::default()
            };
            let video_tl = Timeline {
                frame_count: 1,
                layers: vec![Layer {
                    id: format!("{sym_id}-rt-video"),
                    name: "Video".into(),
                    visible: true,
                    locked: false,
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: vec![bmp_el],
                        ..Default::default()
                    }],
                    properties: LayerProperties::default(),
                }],
                scripts: Vec::new(),
                guides: Vec::new(),
            };
            if let Some(sym) = overlay.symbol_mut(&sym_id) {
                sym.timeline = video_tl;
            } else {
                overlay.symbols.push(Symbol {
                    id: sym_id,
                    name: format!("Video {cid}"),
                    folder: "Media".into(),
                    kind: SymbolKind::MovieClip,
                    class_name: None,
                    linkage_id: None,
                    timeline: video_tl,
                });
            }
        }
    }
}
