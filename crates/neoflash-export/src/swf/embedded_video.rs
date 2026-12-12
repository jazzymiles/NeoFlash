//! Rewrap compatible FLV packets as SWF dictionary data. Playback time is
//! selected separately by the video placement's zero-based Ratio (SWF 19,
//! chapter 14). Never discard inter-frame dependencies when trimming a span.
use super::*;
use neoflash_core::{TimelineVideoSpan, compute_trimmed_video_time_ms};

#[derive(Default)]
pub(super) struct VideoPlan {
    streams: BTreeMap<String, Stream>,
    pub errors: BTreeMap<String, String>,
}

struct Stream {
    width: u16,
    height: u16,
    codec: u8,
    duration_ms: u32,
    times: Vec<u32>,
    packets: Vec<Vec<u8>>,
    has_audio: bool,
}

impl Stream {
    fn read(bytes: &[u8]) -> Result<Option<Self>, String> {
        let Some(index) = neoflash_import::index_flv_container(bytes)? else {
            return Ok(None);
        };
        // SWF 8+ supports Spark, ScreenVideo, VP6 and VP6 with alpha.
        // ScreenVideo v2 and AVC remain on the existing decode path.
        if !matches!(index.codec_id, 2..=5) || index.frame_count() > usize::from(u16::MAX) {
            return Ok(None);
        }
        let (Ok(width), Ok(height)) = (u16::try_from(index.width), u16::try_from(index.height))
        else {
            return Ok(None);
        };
        let mut packets = Vec::with_capacity(index.frame_count());
        let mut times = Vec::with_capacity(index.frame_count());
        for i in 0..index.frame_count() {
            let time = index.timestamp_ms_at(i).ok_or("Missing video timestamp")?;
            if times.last().is_some_and(|t| *t > time) {
                return Err("FLV video timestamps are out of order".into());
            }
            times.push(time);
            let payload = index
                .encoded_frame(bytes, i)
                .ok_or("Truncated FLV packet")?;
            packets.push(payload.to_vec());
        }
        Ok(Some(Self {
            width,
            height,
            codec: index.codec_id,
            duration_ms: index.duration_ms,
            times,
            packets,
            has_audio: index.has_audio,
        }))
    }
}

impl VideoPlan {
    pub fn prepare(project: &Project) -> Self {
        let mut plan = Self::default();
        for resource in crate::video_frames::used_resources(project) {
            let Some(unit) = project.resource(resource) else {
                continue;
            };
            match unit
                .decoded_bundle_slice()
                .map_err(|e| e.to_string())
                .and_then(Stream::read)
            {
                Ok(Some(stream)) => {
                    plan.streams.insert(resource.to_owned(), stream);
                }
                Ok(None) => {}
                Err(issue) => {
                    plan.errors.insert(resource.to_owned(), issue);
                }
            }
        }
        plan
    }

    pub fn handles(&self, layer: &Layer) -> bool {
        layer.keyframes.iter().all(|key| {
            key.video.as_ref().is_none_or(|span| {
                self.streams
                    .get(&span.resource)
                    .is_some_and(|s| span.muted || !s.has_audio)
            })
        })
    }

    pub fn has_fallback(&self, project: &Project) -> bool {
        project
            .symbols
            .iter()
            .flat_map(|s| &s.timeline.layers)
            .any(|l| !self.handles(l) && crate::video_frames::bakeable(project, l))
    }

    pub fn emit(mut self, compiler: &mut SwfDictionaryCompiler<'_>) {
        // Only spans left after the fallback conversion need native video.
        for resource in crate::video_frames::used_resources(compiler.project) {
            let Some(stream) = self.streams.remove(resource) else {
                continue;
            };
            let id = compiler.alloc_char_id();
            let mut def = SwfBitWriter::new();
            def.u16(id);
            def.u16(stream.packets.len() as u16);
            def.u16(stream.width);
            def.u16(stream.height);
            def.u8(1); // use codec deblocking, smooth scaled video
            def.u8(stream.codec);
            compiler.root_tags.write_tag(60, &def.buf);
            for (i, packet) in stream.packets.into_iter().enumerate() {
                let mut tag = SwfBitWriter::new();
                tag.u16(id);
                tag.u16(i as u16);
                tag.bytes(&packet);
                compiler.root_tags.write_tag(61, &tag.buf);
            }
            compiler.embedded_video.insert(
                resource.to_owned(),
                VideoCharacter {
                    id,
                    width: stream.width,
                    height: stream.height,
                    times: stream.times,
                    duration_ms: stream.duration_ms,
                },
            );
        }
    }
}

pub(super) struct VideoCharacter {
    pub id: u16,
    width: u16,
    height: u16,
    times: Vec<u32>,
    duration_ms: u32,
}

impl VideoCharacter {
    pub fn placement(
        &self,
        el: &Element,
        span: &TimelineVideoSpan,
        age: u32,
        fps: u32,
    ) -> (u16, [f64; 6]) {
        let time_ms = compute_trimmed_video_time_ms(
            0,
            age,
            fps as f32,
            span.start_offset_ms,
            span.end_offset_ms,
            Some(self.duration_ms),
            span.loop_video,
        );
        let frame = self
            .times
            .partition_point(|t| *t <= time_ms)
            .saturating_sub(1);
        let mut matrix = transform_matrix(el.transform);
        if let ElementKind::Video { width, height } = el.kind {
            // Postmultiply in local space so pivot, translation, shear and rotation survive.
            for x in &mut matrix[..2] {
                *x *= width / f64::from(self.width);
            }
            for y in &mut matrix[2..4] {
                *y *= height / f64::from(self.height);
            }
        }
        (frame as u16, matrix)
    }
}
