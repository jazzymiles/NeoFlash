//! SWF timeline `SoundStreamHead2` (tag 45) and per-frame `SoundStreamBlock` (tag 19) encoder.

use super::*;

#[derive(Clone, Debug)]
pub(super) struct PreparedSwfStreamSound {
    pub(super) info: SwfSoundInfo,
    pub(super) audio_bytes: Vec<u8>,
    pub(super) mp3_frames: Vec<Mp3Frame>,
}

#[derive(Default)]
pub(super) struct TimelineStreamPlan {
    pub(super) head_by_frame: BTreeMap<u32, Vec<u8>>,
    pub(super) block_by_frame: BTreeMap<u32, Vec<u8>>,
    pub(super) fallback_event_frames: BTreeSet<(usize, u32)>,
}

pub(super) fn build_sound_stream_head2_payload(info: &SwfSoundInfo, fps: u32) -> Vec<u8> {
    let mut w = SwfBitWriter::new();
    let playback_flags: u8 = (info.rate_code << 2) | 0x02 | u8::from(info.stereo);
    let stream_flags: u8 = (info.sound_format << 4)
        | (info.rate_code << 2)
        | (u8::from(info.is_16_bit) << 1)
        | u8::from(info.stereo);
    let avg_samples = (f64::from(info.sample_rate) / f64::from(fps.max(1)))
        .round()
        .clamp(1.0, 65535.0) as u16;
    w.u8(playback_flags);
    w.u8(stream_flags);
    w.u16(avg_samples);
    if info.mp3 {
        w.i16(info.seek_samples);
    }
    w.buf
}

/// SWF file format, “Frame subdivision for streaming sound”. Whole MPEG
/// packets trail the cumulative frame clock. SeekSamples describes the gap
/// at the start of the block. The last block also carries the encoder tail.
fn insert_mp3_blocks(
    blocks: &mut BTreeMap<u32, Vec<u8>>,
    span: std::ops::Range<u32>,
    fps: u64,
    stream: &PreparedSwfStreamSound,
) -> Result<(), ExportError> {
    let delay = stream.info.seek_samples as u64;
    let rate = u64::from(stream.info.sample_rate);
    let mut next = 0;
    let mut emitted = 0;
    for frame in span.clone() {
        let relative = u64::from(frame - span.start);
        let target = delay + (relative + 1) * rate / fps;
        let first = next;
        let previous = emitted;
        while let Some(packet) = stream.mp3_frames.get(next) {
            if frame + 1 < span.end && u64::from(packet.end_sample) > target {
                break;
            }
            emitted = u64::from(packet.end_sample);
            next += 1;
        }
        let count = u16::try_from(emitted - previous).map_err(|_| {
            ExportError::Options("SWF MP3 stream block exceeds 65535 samples.".into())
        })?;
        let mut block = SwfBitWriter::new();
        block.u16(count);
        if count == 0 {
            block.i16(0);
        } else {
            let seek = delay + relative * rate / fps - previous;
            block.i16(seek as i16);
            let bytes = stream.mp3_frames[first].start..stream.mp3_frames[next - 1].end;
            block.bytes(&stream.audio_bytes[bytes]);
        }
        blocks.insert(frame, block.buf);
    }
    Ok(())
}

/// Sample and timeline bounds used both for the preflight and the writer.
/// A short sound releases the stream even if its key exposure continues.
/// Native MP3 copies whole Layer III packets and may span several frames
/// between blocks at high movie frame rates.
pub(super) struct StreamExtent {
    pub(super) in_sample: usize,
    pub(super) out_sample: usize,
    pub(super) samples: u64,
    pub(super) frames: u32,
    pub(super) pcm_bytes: u64,
    pub(super) packet_rounding: bool,
}

impl StreamExtent {
    fn mp3_pass<'a>(&self, frames: &'a [Mp3Frame]) -> &'a [Mp3Frame] {
        let first = frames.partition_point(|frame| frame.end_sample as usize <= self.in_sample);
        let end = frames.partition_point(|frame| {
            frame.end_sample - u32::from(frame.samples) < self.out_sample as u32
        });
        &frames[first..end]
    }

    /// MP3 packets have constant sample counts at a given rate, but their
    /// byte sizes can vary. Count complete passes and the trailing prefix
    /// without expanding a short repeating sample into millions of packets.
    pub(super) fn media_bytes(&self, frames: &[Mp3Frame]) -> u64 {
        let pass = self.mp3_pass(frames);
        let (Some(first), Some(last)) = (pass.first(), pass.last()) else {
            return self.pcm_bytes;
        };
        let packets = self.samples.div_ceil(u64::from(first.samples));
        let complete = packets / pass.len() as u64;
        let remaining = (packets % pass.len() as u64) as usize;
        let prefix = pass[..remaining].last().map_or(0, |p| p.end - first.start);
        complete * (last.end - first.start) as u64 + prefix as u64
    }

    pub(super) fn new(
        snd: &FrameSound,
        info: &SwfSoundInfo,
        frames: u32,
        fps: u32,
        encoding: SwfAudioEncoding,
    ) -> Self {
        let fps = u64::from(fps.max(1));
        let rate = u64::from(info.sample_rate);
        let sample = |seconds: f64| {
            ((seconds * rate as f64).round() as u64).min(u64::from(info.sample_count))
        };
        let start = snd.in_point.map_or(0, sample);
        let end = snd
            .out_point
            .map_or(u64::from(info.sample_count), sample)
            .max(start);
        let native_mp3 = info.mp3 && encoding == SwfAudioEncoding::Original;
        let pass = if native_mp3 && end > start {
            let packet = if rate == 44_100 { 1152 } else { 576 };
            (end.div_ceil(packet) - start / packet) * packet
        } else {
            end - start
        };
        let available = u64::from(frames) * rate / fps;
        let samples = if snd.loop_forever && pass > 0 {
            available
        } else {
            available.min(pass * u64::from(snd.loops.max(1)))
        };
        let stride = if native_mp3 {
            0
        } else if sound::mixes_envelope(snd) {
            4
        } else {
            (if info.is_16_bit { 2 } else { 1 }) * (if info.stereo { 2 } else { 1 })
        };
        Self {
            in_sample: start as usize,
            out_sample: end as usize,
            samples,
            frames: (samples * fps).div_ceil(rate) as u32,
            pcm_bytes: samples * stride,
            packet_rounding: pass != end - start,
        }
    }
}

pub(super) fn plan_timeline_stream_sounds(
    timeline: &Timeline,
    total_frames: u32,
    fps: u32,
    prepared: &BTreeMap<String, PreparedSwfStreamSound>,
    encoding: SwfAudioEncoding,
) -> Result<TimelineStreamPlan, ExportError> {
    let mut head_by_frame = BTreeMap::new();
    let mut block_by_frame = BTreeMap::new();
    let mut fallback_event_frames = BTreeSet::new();
    let mut occupied_frames: HashSet<u32> = HashSet::new();
    let eff_fps = u64::from(fps.max(1));
    let mut stream_bytes = 0u64;

    for (l_idx, layer) in timeline.layers.iter().enumerate() {
        if !layer_emitted(layer) {
            continue;
        }
        let effective_end = layer
            .properties
            .end_frame
            .unwrap_or(total_frames)
            .min(total_frames);
        for (k_idx, kf) in layer.keyframes.iter().enumerate() {
            if kf.frame >= effective_end {
                break;
            }
            let Some(snd) = &kf.sound else {
                continue;
            };
            if snd.sync != SoundSync::Stream {
                continue;
            }
            let Some(stream_res) = prepared.get(&snd.resource) else {
                continue;
            };
            let span_end = layer.keyframes[k_idx + 1..]
                .iter()
                .find(|nk| nk.sound.is_some())
                .map_or(effective_end, |nk| nk.frame.min(effective_end));
            if span_end <= kf.frame {
                continue;
            }
            let info = &stream_res.info;
            let extent = StreamExtent::new(snd, info, span_end - kf.frame, fps, encoding);
            let span_end = kf.frame + extent.frames;
            if (kf.frame..span_end).any(|f| occupied_frames.contains(&f)) {
                fallback_event_frames.insert((l_idx, kf.frame));
                continue;
            }
            occupied_frames.extend(kf.frame..span_end);
            stream_bytes = stream_bytes.saturating_add(extent.media_bytes(&stream_res.mp3_frames));
            if stream_bytes > neoflash_core::MAX_RESOURCE_TOTAL_BYTES as u64 {
                return Err(ExportError::Options(format!(
                    "Stream '{}' exceeds the 64 MiB SWF media budget. Shorten the span or reduce its repeats.",
                    snd.resource
                )));
            }
            let mut head = *info;
            let rate = u64::from(info.sample_rate);
            let in_sample = extent.in_sample;
            let out_sample = extent.out_sample;
            let repeats = u64::from(snd.loops.max(1));

            let mut produced_any = false;
            if info.mp3 {
                // MPEG frames are indivisible. Select the frames intersecting the trim once,
                // then cycle their descriptors on demand until the sound or timeline ends.
                let pass = extent.mp3_pass(&stream_res.mp3_frames);
                if !pass.is_empty() && in_sample < out_sample {
                    let frame_limit = if snd.loop_forever {
                        u64::MAX
                    } else {
                        repeats * pass.len() as u64
                    };
                    let mut cursor = 0u64;
                    let mut emitted_samples = 0u64;
                    for f in kf.frame..span_end {
                        if cursor >= frame_limit {
                            break;
                        }
                        let offset = u64::from(f - kf.frame + 1);
                        let target_samples = (offset * rate) / eff_fps;
                        let mut block_samples: u32 = 0;
                        let mut block_mp3 = Vec::new();
                        while cursor < frame_limit
                            && (emitted_samples < target_samples
                                || block_samples == 0 && offset == 1)
                        {
                            let frame = pass[(cursor % pass.len() as u64) as usize];
                            if block_samples.saturating_add(u32::from(frame.samples))
                                > u32::from(u16::MAX)
                            {
                                break;
                            }
                            block_samples += u32::from(frame.samples);
                            emitted_samples += u64::from(frame.samples);
                            block_mp3
                                .extend_from_slice(&stream_res.audio_bytes[frame.start..frame.end]);
                            cursor += 1;
                        }
                        if block_samples > 0 && !block_mp3.is_empty() {
                            let mut bw = SwfBitWriter::new();
                            bw.u16(block_samples as u16);
                            bw.i16(0); // SeekSamples = 0
                            bw.bytes(&block_mp3);
                            block_by_frame.insert(f, bw.buf);
                            produced_any = true;
                        }
                    }
                }
            } else {
                let bps = (if info.is_16_bit { 2usize } else { 1 })
                    * (if info.stereo { 2usize } else { 1 });
                let total_avail_samples = stream_res.audio_bytes.len() / bps.max(1);
                let s_start = in_sample.min(total_avail_samples);
                let s_end = out_sample.min(total_avail_samples).max(s_start);
                let pass_samples = s_end - s_start;
                if pass_samples > 0 {
                    let envelope = sound::mixes_envelope(snd).then(|| snd.envelope_points());
                    let envelope_samples =
                        pass_samples as u64 * if snd.loop_forever { 1 } else { repeats };
                    if envelope.is_some() {
                        head.stereo = true;
                        head.is_16_bit = true;
                    }
                    let total_virtual_samples = extent.samples as usize;
                    let mut rendered = Vec::new();
                    let mut rendered_end = kf.frame;
                    for f in kf.frame..span_end {
                        let off0 = u64::from(f - kf.frame);
                        let off1 = off0 + 1;
                        let p0 = ((off0 * rate) / eff_fps) as usize;
                        let p1 = (((off1 * rate) / eff_fps) as usize).min(total_virtual_samples);
                        if p1 <= p0 {
                            if p0 >= total_virtual_samples {
                                break;
                            }
                            continue;
                        }
                        let mut pcm_chunk = Vec::with_capacity((p1 - p0) * bps);
                        let mut cur = p0;
                        while cur < p1 {
                            let in_pass = cur % pass_samples;
                            let take = (pass_samples - in_pass).min(p1 - cur);
                            let byte_s = (s_start + in_pass) * bps;
                            let byte_e = byte_s + take * bps;
                            pcm_chunk.extend_from_slice(&stream_res.audio_bytes[byte_s..byte_e]);
                            cur += take;
                        }
                        if !pcm_chunk.is_empty() {
                            if let Some(points) = &envelope {
                                pcm_chunk = sound::apply_envelope(
                                    &pcm_chunk,
                                    info,
                                    points,
                                    p0,
                                    envelope_samples,
                                );
                            }
                            if encoding == SwfAudioEncoding::Original {
                                block_by_frame.insert(f, pcm_chunk);
                            } else {
                                rendered.extend_from_slice(&pcm_chunk);
                                rendered_end = f + 1;
                            }
                            produced_any = true;
                        }
                    }
                    if let SwfAudioEncoding::Mp3 { kbps, stereo } = encoding
                        && produced_any
                    {
                        let encoded = audio_settings::encode(&head, &rendered, kbps, stereo)?;
                        insert_mp3_blocks(
                            &mut block_by_frame,
                            kf.frame..rendered_end,
                            eff_fps,
                            &encoded,
                        )?;
                        head = encoded.info;
                    }
                }
            }

            if produced_any {
                head_by_frame.insert(kf.frame, build_sound_stream_head2_payload(&head, fps));
            }
        }
    }

    Ok(TimelineStreamPlan {
        head_by_frame,
        block_by_frame,
        fallback_event_frames,
    })
}
