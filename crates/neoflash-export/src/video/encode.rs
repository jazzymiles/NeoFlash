use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::ExportError;
use color_quant::NeuQuant;
use image::{RgbaImage, imageops::FilterType};
use neoflash_core::{
    AuthoredPlayback, DrawItem, ElementKind, Project, SoundCommand, TimelineVideoTracker,
    evaluate_scene, resolve_scene_video_placements,
};

use super::decoder::{StagedMediaFile, read_bounded_process_diagnostics};
use super::progressive::{
    insert_decoded_video_stream, placement_video_cache_key,
    preflight_and_decode_timeline_videos_in_range,
};
use super::*;

enum FrameSinkAbort {
    Io(std::io::Error),
    Export(ExportError),
}

fn apply_preroll_sound_commands(
    step: u32,
    cmds: Vec<SoundCommand>,
    active_streams: &mut BTreeMap<String, (u32, SoundCommand)>,
) {
    for cmd in cmds {
        match cmd {
            SoundCommand::StreamStart { ref channel, .. } => {
                active_streams.insert(channel.clone(), (step, cmd));
            }
            SoundCommand::StreamStop { channel } => {
                active_streams.remove(&channel);
            }
            SoundCommand::Stop { resource } => {
                active_streams.retain(|_, (_, sc)| {
                    !matches!(
                        sc,
                        SoundCommand::StreamStart { resource: r, .. } if *r == resource
                    )
                });
            }
            SoundCommand::StopAll => {
                active_streams.clear();
            }
            SoundCommand::Play { .. } => {}
        }
    }
}

fn preroll_playback_to_start_frame(
    project: &Project,
    root_id: &str,
    start_frame: u32,
    runtime_capture: bool,
    dt_ms: u32,
    fps: f32,
    video_tracker: &mut TimelineVideoTracker,
) -> (AuthoredPlayback, Vec<SoundCommand>) {
    let mut playback = AuthoredPlayback::with_live_scripts(project, root_id, 0, runtime_capture);
    video_tracker.clear();
    if start_frame == 0 {
        video_tracker.step_with_commands(playback.drain_video_commands(), 0);
        let cmds = playback.drain_sound_commands();
        return (playback, cmds);
    }

    let mut active_streams: BTreeMap<String, (u32, SoundCommand)> = BTreeMap::new();
    apply_preroll_sound_commands(0, playback.drain_sound_commands(), &mut active_streams);
    video_tracker.step_with_commands(playback.drain_video_commands(), 0);

    for step in 1..start_frame {
        playback.tick(project);
        apply_preroll_sound_commands(step, playback.drain_sound_commands(), &mut active_streams);
        video_tracker.step_with_commands(playback.drain_video_commands(), dt_ms);
    }

    // Step onto `start_frame` itself.
    playback.tick(project);
    video_tracker.step_with_commands(playback.drain_video_commands(), dt_ms);
    let start_frame_cmds = playback.drain_sound_commands();

    for cmd in &start_frame_cmds {
        match cmd {
            SoundCommand::StopAll => active_streams.clear(),
            SoundCommand::StreamStop { channel } | SoundCommand::StreamStart { channel, .. } => {
                active_streams.remove(channel);
            }
            SoundCommand::Stop { resource } => {
                active_streams.retain(|_, (_, sc)| {
                    !matches!(
                        sc,
                        SoundCommand::StreamStart { resource: r, .. } if *r == *resource
                    )
                });
            }
            SoundCommand::Play { .. } => {}
        }
    }

    let fps_f64 = f64::from(fps).max(1.0);
    let mut synthesized = Vec::with_capacity(active_streams.len() + start_frame_cmds.len());
    for (stream_start_step, stream_cmd) in active_streams.into_values() {
        if let SoundCommand::StreamStart {
            channel,
            resource,
            offset,
            loops,
            loop_forever,
            envelope,
            in_point,
            out_point,
        } = stream_cmd
        {
            let elapsed_frames = start_frame.saturating_sub(stream_start_step);
            let base_offset = if offset.is_finite() {
                offset.max(0.0)
            } else {
                0.0
            };
            synthesized.push(SoundCommand::StreamStart {
                channel,
                resource,
                offset: base_offset + f64::from(elapsed_frames) / fps_f64,
                loops,
                loop_forever,
                envelope,
                in_point,
                out_point,
            });
        }
    }
    synthesized.extend(start_frame_cmds);
    (playback, synthesized)
}

fn collect_timeline_sound_events(
    prepared: &PreparedTimeline,
    options: &VideoOptions,
    fps: f32,
) -> (Vec<(u32, Vec<SoundCommand>)>, Option<String>) {
    let dt_ms = ((1000.0 / f64::from(fps)).round() as u32).max(1);
    let mut video_tracker = TimelineVideoTracker::new();
    let (mut playback, mut pending_start_cmds) = preroll_playback_to_start_frame(
        &prepared.eval_project,
        &prepared.root_id,
        prepared.start_frame,
        options.runtime_capture,
        dt_ms,
        fps,
        &mut video_tracker,
    );
    let _ = playback.drain_diagnostics();
    let mut sound_events: Vec<(u32, Vec<SoundCommand>)> = Vec::new();
    let mut video_audio = crate::video_audio::VideoSoundChannels::default();

    for idx in 0..prepared.frame_count {
        let mut cmds = if idx == 0 {
            std::mem::take(&mut pending_start_cmds)
        } else if prepared.is_subrange && idx % prepared.authored_span == 0 {
            let (reseek_playback, reseek_cmds) = preroll_playback_to_start_frame(
                &prepared.eval_project,
                &prepared.root_id,
                prepared.start_frame,
                options.runtime_capture,
                dt_ms,
                fps,
                &mut video_tracker,
            );
            playback = reseek_playback;
            let _ = playback.drain_diagnostics();
            reseek_cmds
        } else {
            playback.tick(&prepared.eval_project);
            video_tracker.step_with_commands(playback.drain_video_commands(), dt_ms);
            let _ = playback.drain_diagnostics();
            playback.drain_sound_commands()
        };
        cmds.extend(video_audio.sync(video_tracker.channels.values(), f64::from(fps)));
        if !cmds.is_empty() {
            sound_events.push((idx, cmds));
        }
    }

    let ext_warn = video_audio.external_audio_warning().map(str::to_owned);
    (sound_events, ext_warn)
}

fn reserve_video_stage_path(output_path: &Path, extension: &str) -> Result<PathBuf, ExportError> {
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let stem = output_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    static VIDEO_STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let seq = VIDEO_STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(parent.join(format!(
        ".{stem}.neoflash-video-tmp-{}-{seq}.{extension}",
        std::process::id(),
    )))
}

#[allow(clippy::too_many_arguments)]
fn stream_rendered_frames<S, P>(
    prepared: &PreparedTimeline,
    options: &VideoOptions,
    width: u32,
    height: u32,
    fps: f32,
    transparent_bg: bool,
    base_dir: Option<&Path>,
    video_cache: &mut HashMap<String, Option<std::sync::Arc<DecodedVideoStream>>>,
    reported_up_to: &mut u32,
    on_progress: &mut P,
    mut sink_frame: S,
) -> Result<Vec<String>, FrameSinkAbort>
where
    S: FnMut(u32, &[u8]) -> Result<(), FrameSinkAbort>,
    P: FnMut(VideoProgress) -> bool,
{
    let dt_ms = ((1000.0 / f64::from(fps)).round() as u32).max(1);
    let mut video_tracker = TimelineVideoTracker::new();
    let (mut playback, _) = preroll_playback_to_start_frame(
        &prepared.eval_project,
        &prepared.root_id,
        prepared.start_frame,
        options.runtime_capture,
        dt_ms,
        fps,
        &mut video_tracker,
    );
    let mut bitmap_cache = HashMap::new();
    let mut warnings: Vec<String> = playback.drain_diagnostics();

    for idx in 0..prepared.frame_count {
        if idx > 0 {
            if prepared.is_subrange && idx % prepared.authored_span == 0 {
                // Re-seek to start_frame when looping a sub-range under StopMode::AfterSeconds (`IO-57`).
                let (reseek_playback, _) = preroll_playback_to_start_frame(
                    &prepared.eval_project,
                    &prepared.root_id,
                    prepared.start_frame,
                    options.runtime_capture,
                    dt_ms,
                    fps,
                    &mut video_tracker,
                );
                playback = reseek_playback;
            } else {
                playback.tick(&prepared.eval_project);
                video_tracker.step_with_commands(playback.drain_video_commands(), dt_ms);
                let _ = playback.drain_sound_commands();
            }
        }
        warnings.extend(playback.drain_diagnostics());

        let (scene, placements) = if options.runtime_capture {
            let scene = playback.scene(&prepared.eval_project, false, true);
            let mut map = HashMap::new();
            for draw in &scene.draws {
                if matches!(draw.item.kind, ElementKind::Video { .. })
                    && let Some(p) = video_tracker.placement_for_target(&draw.item.instance_path)
                {
                    map.insert(draw.item.instance_path.clone(), p.clone());
                }
            }
            (scene, map)
        } else {
            let f = prepared.start_frame + (idx % prepared.authored_span.max(1));
            let scene = evaluate_scene(&prepared.eval_project, &prepared.root_id, f, false, true);
            let items: Vec<DrawItem> = scene.draws.iter().map(|d| d.item.clone()).collect();
            let map = resolve_scene_video_placements(
                &prepared.eval_project,
                &prepared.root_id,
                f,
                &HashMap::new(),
                &items,
            );
            (scene, map)
        };

        for placement in placements.values() {
            let cache_key = placement_video_cache_key(placement);
            if !video_cache.contains_key(&cache_key) {
                let stream = resolve_and_decode_project_video(
                    &prepared.eval_project,
                    &placement.resource,
                    placement.source.as_ref(),
                    base_dir,
                )
                .map_err(|e| FrameSinkAbort::Export(ExportError::Options(e)))?;
                insert_decoded_video_stream(video_cache, cache_key, stream)
                    .map_err(|e| FrameSinkAbort::Export(ExportError::Options(e)))?;
            }
        }

        let rgba = render_authored_scene_with_video_rgba(
            &prepared.eval_project,
            &scene,
            width,
            height,
            transparent_bg,
            &mut bitmap_cache,
            video_cache,
            &placements,
        );

        let sink_res = sink_frame(idx, &rgba);

        if idx >= *reported_up_to {
            *reported_up_to = idx + 1;
            let keep_going = on_progress(VideoProgress {
                frame_index: idx + 1,
                frame_count: prepared.frame_count,
                width,
                height,
                rgba,
            });
            if !keep_going {
                return Err(FrameSinkAbort::Export(ExportError::Options(
                    "Video export cancelled".into(),
                )));
            }
        }

        sink_res?;
    }

    Ok(warnings)
}

/// Export a project (or symbol) to MP4, WebM, MOV, GIF, or PNG sequence.
pub fn export_project_video(
    project: &Project,
    output_path: &Path,
    options: &VideoOptions,
) -> Result<VideoExportReport, ExportError> {
    export_project_video_with_progress(project, output_path, options, |_| true)
}

/// Export a project (or symbol) to MP4, WebM, MOV, GIF, or PNG sequence while reporting frame-by-frame
/// rendering progress (including the rendered RGBA frame for live preview).
pub fn export_project_video_with_progress<F>(
    project: &Project,
    output_path: &Path,
    options: &VideoOptions,
    mut on_progress: F,
) -> Result<VideoExportReport, ExportError>
where
    F: FnMut(VideoProgress) -> bool,
{
    let prepared = prepare_timeline(project, options)?;
    let (width, height) = options.resolved_dimensions(project);
    let fps = options.resolved_fps(project);
    let transparent_bg = options.transparent_bg && options.format.supports_transparent_bg();
    let base_dir = options
        .base_dir
        .as_deref()
        .or_else(|| output_path.parent().filter(|p| !p.as_os_str().is_empty()));

    // Fail fast on missing FFmpeg before rendering frames when exporting container video.
    let resolved_ffmpeg = if matches!(
        options.format,
        VideoFormat::Mp4 | VideoFormat::WebM | VideoFormat::Mov
    ) {
        Some(detect_ffmpeg().ok_or_else(|| {
            ExportError::Options(
                "FFmpeg was not found. Install ffmpeg (e.g. `brew install ffmpeg`), set NEOFLASH_FFMPEG, or export as GIF / PNG seq."
                    .into(),
            )
        })?)
    } else {
        None
    };

    // Preflight and decode reachable timeline video streams before creating output files (`T-201`),
    // scoping authored-only (`!runtime_capture`) exports strictly to the selected frame range (`IO-66`).
    let preflight_range = (!options.runtime_capture).then_some((
        prepared.start_frame,
        prepared
            .start_frame
            .saturating_add(prepared.authored_span.saturating_sub(1)),
    ));
    let mut video_cache = preflight_and_decode_timeline_videos_in_range(
        &prepared.eval_project,
        &prepared.root_id,
        preflight_range,
        base_dir,
    )?;

    // Lightweight audio-only pre-pass (zero RGBA rasterization) so WAV audio is known upfront
    // for streaming FFmpeg / PNG-sequence preflight (`IO-58`, `IO-60`).
    let mut pre_warnings: Vec<String> = Vec::new();
    let wav_audio = if options.include_audio {
        let (sound_events, ext_warn) = collect_timeline_sound_events(&prepared, options, fps);
        if let Some(w) = ext_warn {
            pre_warnings.push(w);
        }
        if options.format.supports_audio() {
            if !sound_events.is_empty() {
                let (frames, used) = crate::audio::mix_sound_commands(
                    &prepared.eval_project,
                    sound_events,
                    44_100,
                    f64::from(fps),
                    0..=prepared.frame_count.saturating_sub(1),
                    false,
                    &mut HashMap::new(),
                )?;
                (!used.is_empty()).then(|| {
                    crate::audio::encode_wav(
                        &frames,
                        44_100,
                        crate::AudioChannels::Stereo,
                        crate::AudioBitDepth::Bit16,
                    )
                })
            } else {
                None
            }
        } else {
            if !sound_events.is_empty() && options.format == VideoFormat::Gif {
                pre_warnings.push("GIF does not support audio; sound tracks were omitted.".into());
            }
            None
        }
    } else {
        None
    };

    let mut reported_up_to = 0u32;

    match options.format {
        VideoFormat::PngSequence => {
            let (parent, stem, planned_png_names) =
                png_sequence_plan(output_path, prepared.frame_count)?;
            let mut tx = crate::SequenceSetTransaction::begin_for_family(parent, &stem, "png")?;
            let mut preflight_names = planned_png_names.clone();
            if wav_audio.is_some() {
                preflight_names.push(format!("{stem}.wav"));
            }
            tx.preflight(&preflight_names)?;
            let mut total_png_bytes = 0u64;

            let render_warnings = stream_rendered_frames(
                &prepared,
                options,
                width,
                height,
                fps,
                transparent_bg,
                base_dir,
                &mut video_cache,
                &mut reported_up_to,
                &mut on_progress,
                |idx, rgba| {
                    let png_bytes = encode_rgba_png_frame(rgba, width, height)
                        .map_err(FrameSinkAbort::Export)?;
                    tx.stage_file(&planned_png_names[idx as usize], &png_bytes)
                        .map_err(FrameSinkAbort::Export)?;
                    total_png_bytes = total_png_bytes.saturating_add(png_bytes.len() as u64);
                    Ok(())
                },
            )
            .map_err(|abort| match abort {
                FrameSinkAbort::Io(e) => ExportError::Io(e),
                FrameSinkAbort::Export(e) => e,
            })?;

            let mut warnings = render_warnings;
            warnings.extend(pre_warnings);
            finalize_staged_png_sequence(
                tx,
                &stem,
                total_png_bytes,
                prepared.frame_count,
                width,
                height,
                wav_audio.as_deref(),
                warnings,
            )
        }
        VideoFormat::Gif => {
            let w = u16::try_from(width)
                .map_err(|_| ExportError::Options("GIF width exceeds 65535 pixels".into()))?;
            let h = u16::try_from(height)
                .map_err(|_| ExportError::Options("GIF height exceeds 65535 pixels".into()))?;
            let staged_gif = reserve_video_stage_path(output_path, "gif")?;
            let _stage_guard = crate::TemporaryPathGuard::new(staged_gif.clone());
            if fps > 100.0 {
                pre_warnings.push(format!(
                    "GIF timing resolution is 10 ms (100 fps max); {fps} fps exceeds GIF resolution and will play at 100 fps."
                ));
            }
            let render_warnings = {
                let file = fs::File::create(&staged_gif)?;
                let mut encoder = gif::Encoder::new(BufWriter::new(file), w, h, &[])
                    .map_err(|e| ExportError::Options(format!("GIF encoder error: {e}")))?;
                encoder
                    .set_repeat(gif::Repeat::Infinite)
                    .map_err(|e| ExportError::Options(format!("GIF repeat error: {e}")))?;
                let fps_f64 = f64::from(fps).max(0.01);
                let sample_fac =
                    (30 - i32::from(options.quality.clamp(1, 100)) * 29 / 100).clamp(1, 30);

                stream_rendered_frames(
                    &prepared,
                    options,
                    width,
                    height,
                    fps,
                    transparent_bg,
                    base_dir,
                    &mut video_cache,
                    &mut reported_up_to,
                    &mut on_progress,
                    |idx, rgba| {
                        let t0_cs = ((f64::from(idx) * 100.0) / fps_f64).round() as u64;
                        let t1_cs = ((f64::from(idx + 1) * 100.0) / fps_f64).round() as u64;
                        let delay_cs = u16::try_from(t1_cs.saturating_sub(t0_cs).clamp(1, 65_535))
                            .unwrap_or(1);
                        write_single_gif_frame(
                            &mut encoder,
                            rgba,
                            w,
                            h,
                            delay_cs,
                            sample_fac,
                            transparent_bg,
                        )
                        .map_err(FrameSinkAbort::Export)
                    },
                )
                .map_err(|abort| match abort {
                    FrameSinkAbort::Io(e) => ExportError::Io(e),
                    FrameSinkAbort::Export(e) => e,
                })?
            };

            crate::commit_staged_files_atomically(&[(
                staged_gif.clone(),
                output_path.to_path_buf(),
            )])?;
            let bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
            let mut warnings = render_warnings;
            warnings.extend(pre_warnings);
            Ok(VideoExportReport {
                output_path: output_path.to_path_buf(),
                additional_files: Vec::new(),
                bytes,
                frame_count: prepared.frame_count,
                width,
                height,
                audio_included: false,
                warnings,
            })
        }
        VideoFormat::Mp4 | VideoFormat::WebM | VideoFormat::Mov => {
            let ffmpeg = resolved_ffmpeg.expect("checked above");
            encode_with_ffmpeg_streaming(
                &ffmpeg,
                &prepared,
                output_path,
                options,
                width,
                height,
                fps,
                transparent_bg,
                base_dir,
                &mut video_cache,
                &mut reported_up_to,
                &mut on_progress,
                wav_audio.as_deref(),
                pre_warnings,
            )
        }
    }
}

fn write_single_gif_frame<W: Write>(
    encoder: &mut gif::Encoder<W>,
    rgba: &[u8],
    w: u16,
    h: u16,
    delay_cs: u16,
    sample_fac: i32,
    transparent_bg: bool,
) -> Result<(), ExportError> {
    let nq = NeuQuant::new(sample_fac, 255, rgba);
    let mut palette = nq.color_map_rgb();
    // Reserve index 255 for transparent pixels when transparent_bg is enabled.
    while palette.len() < 256 * 3 {
        palette.push(0);
    }
    let mut indexed = Vec::with_capacity(usize::from(w) * usize::from(h));
    for px in rgba.as_chunks::<4>().0 {
        if transparent_bg && px[3] < 128 {
            indexed.push(255u8);
        } else {
            let idx = (nq.index_of(px) as u8).min(254);
            indexed.push(idx);
        }
    }
    let mut frame =
        gif::Frame::from_palette_pixels(w, h, indexed, palette, transparent_bg.then_some(255));
    frame.delay = delay_cs;
    frame.dispose = if transparent_bg {
        gif::DisposalMethod::Background
    } else {
        gif::DisposalMethod::Any
    };
    encoder
        .write_frame(&frame)
        .map_err(|e| ExportError::Options(format!("GIF frame write error: {e}")))
}

fn png_sequence_plan(
    output_path: &Path,
    frame_count: u32,
) -> Result<(&Path, String, Vec<String>), ExportError> {
    let parent = output_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let raw_stem = output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("frame");
    let stem = raw_stem
        .strip_suffix("_0001")
        .filter(|s| !s.is_empty())
        .unwrap_or(raw_stem);

    let count = frame_count.max(1);
    let mut names = Vec::with_capacity(count as usize);
    for idx in 0..count {
        if count == 1 && raw_stem == stem && output_path.extension().is_some() {
            let name = output_path
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| {
                    ExportError::Options(format!(
                        "Invalid PNG sequence output path '{}'.",
                        output_path.display()
                    ))
                })?;
            names.push(name.to_owned());
        } else {
            names.push(format!("{stem}_{:04}.png", idx + 1));
        }
    }
    Ok((parent, stem.to_owned(), names))
}

pub(super) fn encode_rgba_png_frame(
    rgba: &[u8],
    width: u32,
    height: u32,
) -> Result<Vec<u8>, ExportError> {
    let img = RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| ExportError::Options("PNG sequence buffer size mismatch".into()))?;
    let mut png_bytes = Vec::new();
    img.write_to(
        &mut std::io::Cursor::new(&mut png_bytes),
        image::ImageFormat::Png,
    )
    .map_err(|e| ExportError::Options(format!("Could not encode PNG frame: {e}")))?;
    Ok(png_bytes)
}

#[allow(clippy::too_many_arguments)]
fn finalize_staged_png_sequence(
    mut tx: crate::SequenceSetTransaction,
    stem: &str,
    mut total_bytes: u64,
    frame_count: u32,
    width: u32,
    height: u32,
    wav_audio: Option<&[u8]>,
    warnings: Vec<String>,
) -> Result<VideoExportReport, ExportError> {
    let mut audio_included = false;
    if let Some(wav) = wav_audio {
        let wav_name = format!("{stem}.wav");
        tx.stage_file(&wav_name, wav)?;
        total_bytes = total_bytes.saturating_add(wav.len() as u64);
        audio_included = true;
    }

    let committed = tx.commit()?;
    let mut iter = committed.into_iter();
    let first_path = iter.next().ok_or_else(|| {
        ExportError::Options("PNG sequence transaction committed zero files.".into())
    })?;
    let additional_files: Vec<PathBuf> = iter.collect();

    Ok(VideoExportReport {
        output_path: first_path,
        additional_files,
        bytes: total_bytes,
        frame_count,
        width,
        height,
        audio_included,
        warnings,
    })
}

enum FfmpegAttemptFailure {
    Aborted(ExportError),
    Encoder(ExportError),
}

#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_encode_attempt_streaming<G>(
    ffmpeg: &Path,
    output_path: &Path,
    options: &VideoOptions,
    width: u32,
    height: u32,
    fps: f32,
    transparent_bg: bool,
    staged_audio_path: Option<&Path>,
    video_encoder: &str,
    produce_frames: G,
) -> Result<Vec<String>, FfmpegAttemptFailure>
where
    G: FnOnce(&mut dyn Write) -> Result<Vec<String>, FrameSinkAbort>,
{
    let mut cmd = Command::new(ffmpeg);
    configure_media_subprocess_command(&mut cmd, ffmpeg);
    cmd.arg("-y")
        .arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-f")
        .arg("rawvideo")
        .arg("-pixel_format")
        .arg("rgba")
        .arg("-video_size")
        .arg(format!("{width}x{height}"))
        .arg("-framerate")
        .arg(format!("{fps:.3}"))
        .arg("-i")
        .arg("pipe:0");

    if let Some(wav_path) = staged_audio_path {
        cmd.arg("-i").arg(wav_path);
    }

    let codec = options.resolved_codec();
    let q = i32::from(options.quality.clamp(1, 100));
    let crf_h264 = (51 - (q * 35) / 100).clamp(14, 45);
    let crf_vp9 = (63 - (q * 48) / 100).clamp(15, 55);
    let target_kbps = ((options.target_bitrate_mbps(width, height, fps) * 1000.0).round() as u32)
        .clamp(200, 80_000);

    let is_videotoolbox = video_encoder.ends_with("_videotoolbox");
    match (options.format, codec) {
        (VideoFormat::Mp4, VideoCodec::H265) | (VideoFormat::Mov, VideoCodec::H265) => {
            cmd.arg("-c:v").arg(video_encoder);
            if is_videotoolbox {
                // Allow VideoToolbox's built-in software encoder on Intel Macs without a dedicated
                // HEVC ASIC (e.g. Haswell/Broadwell on macOS 12 Monterey) and feed CoreVideo's
                // native bi-planar `nv12` surface (encoded as 4:2:0 `yuv420p` `hvc1`) so Monterey
                // never rejects planar I420 with `-12908` / `-12905` (`T-507`).
                cmd.arg("-allow_sw").arg("1");
            }
            if video_encoder == "libx265" {
                cmd.arg("-crf").arg(crf_h264.to_string());
            } else {
                cmd.arg("-b:v").arg(format!("{target_kbps}k"));
            }
            cmd.arg("-pix_fmt")
                .arg(if is_videotoolbox { "nv12" } else { "yuv420p" })
                .arg("-tag:v")
                .arg("hvc1");
        }
        (VideoFormat::Mp4, _) | (VideoFormat::Mov, VideoCodec::H264) => {
            cmd.arg("-c:v").arg(video_encoder);
            if is_videotoolbox {
                cmd.arg("-allow_sw").arg("1");
            }
            if video_encoder == "libx264" {
                cmd.arg("-preset")
                    .arg("medium")
                    .arg("-crf")
                    .arg(crf_h264.to_string());
            } else {
                cmd.arg("-b:v").arg(format!("{target_kbps}k"));
            }
            cmd.arg("-pix_fmt")
                .arg(if is_videotoolbox { "nv12" } else { "yuv420p" });
            if options.format == VideoFormat::Mp4 {
                cmd.arg("-movflags").arg("+faststart");
            }
        }
        (VideoFormat::Mov, VideoCodec::ProRes) => {
            cmd.arg("-c:v").arg(video_encoder);
            if is_videotoolbox {
                cmd.arg("-allow_sw").arg("1");
            }
            cmd.arg("-profile:v")
                .arg(if transparent_bg { "4" } else { "3" })
                .arg("-pix_fmt")
                .arg(if transparent_bg {
                    "yuva444p10le"
                } else {
                    "yuv422p10le"
                });
        }
        (VideoFormat::WebM, VideoCodec::Av1) => {
            cmd.arg("-c:v")
                .arg(video_encoder)
                .arg("-crf")
                .arg(crf_vp9.to_string())
                .arg("-pix_fmt")
                .arg("yuv420p");
        }
        (VideoFormat::WebM, _) => {
            cmd.arg("-c:v")
                .arg(video_encoder)
                .arg("-b:v")
                .arg("0")
                .arg("-crf")
                .arg(crf_vp9.to_string())
                .arg("-pix_fmt")
                .arg(if transparent_bg {
                    "yuva420p"
                } else {
                    "yuv420p"
                });
        }
        _ => {}
    }

    if staged_audio_path.is_some() {
        match (options.format, options.audio_bitrate) {
            (VideoFormat::WebM, _) | (_, VideoAudioBitrate::Opus160) => {
                cmd.arg("-c:a").arg("libopus").arg("-b:a").arg("160k");
            }
            (VideoFormat::Mov, VideoAudioBitrate::Pcm16) => {
                cmd.arg("-c:a").arg("pcm_s16le");
            }
            (_, bitrate) => {
                let kbps = bitrate.kbps().clamp(96, 320);
                cmd.arg("-c:a")
                    .arg("aac")
                    .arg("-b:a")
                    .arg(format!("{kbps}k"));
            }
        }
        cmd.arg("-shortest");
    } else {
        cmd.arg("-an");
    }

    cmd.arg(output_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn().map_err(|e| {
        FfmpegAttemptFailure::Encoder(ExportError::Options(format!(
            "Failed to launch ffmpeg: {e}"
        )))
    })?;

    let stderr_reader = match child.stderr.take() {
        Some(stderr) => std::thread::spawn(move || read_bounded_process_diagnostics(stderr)),
        None => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(output_path);
            return Err(FfmpegAttemptFailure::Encoder(ExportError::Options(
                "Failed to capture ffmpeg diagnostics.".into(),
            )));
        }
    };

    let mut write_err = None;
    let mut render_warnings = Vec::new();
    if let Some(mut stdin) = child.stdin.take() {
        match produce_frames(&mut stdin) {
            Ok(w) => {
                render_warnings = w;
            }
            Err(FrameSinkAbort::Io(e)) => {
                write_err = Some(e);
            }
            Err(FrameSinkAbort::Export(err)) => {
                drop(stdin);
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                let _ = fs::remove_file(output_path);
                return Err(FfmpegAttemptFailure::Aborted(err));
            }
        }
        drop(stdin);
    }

    let status = match child.wait() {
        Ok(status) => status,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = stderr_reader.join();
            let _ = fs::remove_file(output_path);
            return Err(FfmpegAttemptFailure::Encoder(ExportError::Options(
                format!("Failed waiting for ffmpeg: {e}"),
            )));
        }
    };
    let stderr_diag = match stderr_reader.join() {
        Ok(Ok(diag)) => diag,
        Ok(Err(e)) => {
            let _ = fs::remove_file(output_path);
            return Err(FfmpegAttemptFailure::Encoder(ExportError::Options(
                format!("Failed reading ffmpeg diagnostics: {e}"),
            )));
        }
        Err(_) => {
            let _ = fs::remove_file(output_path);
            return Err(FfmpegAttemptFailure::Encoder(ExportError::Options(
                "ffmpeg diagnostics reader panicked.".into(),
            )));
        }
    };

    if !status.success() {
        let _ = fs::remove_file(output_path);
        let stderr = String::from_utf8_lossy(&stderr_diag.tail);
        return Err(FfmpegAttemptFailure::Encoder(ExportError::Options(
            format!(
                "ffmpeg encoding failed ({video_encoder}): {}",
                stderr.trim()
            ),
        )));
    }
    if let Some(e) = write_err {
        let _ = fs::remove_file(output_path);
        return Err(FfmpegAttemptFailure::Encoder(ExportError::Io(e)));
    }
    Ok(render_warnings)
}

#[cfg(all(test, unix))]
#[allow(clippy::too_many_arguments)]
fn run_ffmpeg_encode_attempt(
    ffmpeg: &Path,
    output_path: &Path,
    options: &VideoOptions,
    frames: &[Vec<u8>],
    width: u32,
    height: u32,
    fps: f32,
    transparent_bg: bool,
    staged_audio_path: Option<&Path>,
    video_encoder: &str,
) -> Result<(), ExportError> {
    run_ffmpeg_encode_attempt_streaming(
        ffmpeg,
        output_path,
        options,
        width,
        height,
        fps,
        transparent_bg,
        staged_audio_path,
        video_encoder,
        |stdin| {
            for frame in frames {
                stdin.write_all(frame).map_err(FrameSinkAbort::Io)?;
            }
            Ok(Vec::new())
        },
    )
    .map(|_| ())
    .map_err(|failure| match failure {
        FfmpegAttemptFailure::Aborted(e) | FfmpegAttemptFailure::Encoder(e) => e,
    })
}

#[allow(clippy::too_many_arguments)]
fn encode_with_ffmpeg_streaming<P>(
    ffmpeg: &Path,
    prepared: &PreparedTimeline,
    output_path: &Path,
    options: &VideoOptions,
    width: u32,
    height: u32,
    fps: f32,
    transparent_bg: bool,
    base_dir: Option<&Path>,
    video_cache: &mut HashMap<String, Option<std::sync::Arc<DecodedVideoStream>>>,
    reported_up_to: &mut u32,
    on_progress: &mut P,
    wav_audio: Option<&[u8]>,
    pre_warnings: Vec<String>,
) -> Result<VideoExportReport, ExportError>
where
    P: FnMut(VideoProgress) -> bool,
{
    let staged_audio = wav_audio
        .map(|wav| StagedMediaFile::create("timeline audio", "wav", wav))
        .transpose()
        .map_err(ExportError::Options)?;
    let staged_audio_path = staged_audio.as_ref().map(|s| s.path());

    let codec = options.resolved_codec();
    let prefer_hardware = match env::var("NEOFLASH_VIDEO_ENCODER_MODE")
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("hardware") => true,
        Some("software") => false,
        // On Intel macOS (`x86_64`), cross-compiled static `libx264` runs without x86 NASM SIMD,
        // whereas Apple `VideoToolbox` (`h264_videotoolbox`) leverages Intel QuickSync / native
        // media frameworks at ~2.7x higher FPS and ~3.7x lower CPU with automatic fallback (`T-507`).
        _ => cfg!(all(target_os = "macos", target_arch = "x86_64")),
    };
    let (primary_encoder, is_hw) = select_video_encoder(ffmpeg, codec, prefer_hardware);

    let staged_output = reserve_video_stage_path(output_path, options.format.extension())?;
    let _stage_guard = crate::TemporaryPathGuard::new(staged_output.clone());

    let mut fallback_warnings = Vec::new();
    let render_warnings = match run_ffmpeg_encode_attempt_streaming(
        ffmpeg,
        &staged_output,
        options,
        width,
        height,
        fps,
        transparent_bg,
        staged_audio_path,
        primary_encoder,
        |stdin| {
            stream_rendered_frames(
                prepared,
                options,
                width,
                height,
                fps,
                transparent_bg,
                base_dir,
                video_cache,
                reported_up_to,
                on_progress,
                |_idx, rgba| stdin.write_all(rgba).map_err(FrameSinkAbort::Io),
            )
        },
    ) {
        Ok(w) => w,
        Err(FfmpegAttemptFailure::Aborted(err)) => return Err(err),
        Err(FfmpegAttemptFailure::Encoder(primary_err)) => {
            let _ = fs::remove_file(&staged_output);
            if is_hw {
                let (sw_encoder, _) = select_video_encoder(ffmpeg, codec, false);
                if sw_encoder != primary_encoder
                    && probe_ffmpeg_encoders(ffmpeg).contains(sw_encoder)
                {
                    fallback_warnings.push(format!(
                        "Hardware video encoder '{primary_encoder}' was unavailable for this configuration; fell back to software encoder '{sw_encoder}'."
                    ));
                    match run_ffmpeg_encode_attempt_streaming(
                        ffmpeg,
                        &staged_output,
                        options,
                        width,
                        height,
                        fps,
                        transparent_bg,
                        staged_audio_path,
                        sw_encoder,
                        |stdin| {
                            stream_rendered_frames(
                                prepared,
                                options,
                                width,
                                height,
                                fps,
                                transparent_bg,
                                base_dir,
                                video_cache,
                                reported_up_to,
                                on_progress,
                                |_idx, rgba| stdin.write_all(rgba).map_err(FrameSinkAbort::Io),
                            )
                        },
                    ) {
                        Ok(w) => w,
                        Err(FfmpegAttemptFailure::Aborted(err))
                        | Err(FfmpegAttemptFailure::Encoder(err)) => {
                            let _ = fs::remove_file(&staged_output);
                            return Err(err);
                        }
                    }
                } else {
                    return Err(primary_err);
                }
            } else {
                return Err(primary_err);
            }
        }
    };

    crate::commit_staged_files_atomically(&[(staged_output.clone(), output_path.to_path_buf())])?;

    let bytes = fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    // Unused imageops import guard if resizing thumbnails is used by tests/callers.
    let _ = FilterType::Triangle;

    let mut warnings = render_warnings;
    warnings.extend(pre_warnings);
    warnings.extend(fallback_warnings);

    Ok(VideoExportReport {
        output_path: output_path.to_path_buf(),
        additional_files: Vec::new(),
        bytes,
        frame_count: prepared.frame_count,
        width,
        height,
        audio_included: wav_audio.is_some(),
        warnings,
    })
}

#[cfg(all(test, unix))]
mod io06_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn diagnostic_heavy_failing_encoder_drains_stderr_without_deadlocking_stdin() {
        let tmp = env::temp_dir().join(format!(
            "neoflash-io06-stderr-drain-{}-{}",
            std::process::id(),
            neoflash_core::new_id("io06")
        ));
        fs::create_dir_all(&tmp).unwrap();
        let mock_ffmpeg = tmp.join("mock_ffmpeg.sh");
        // Write >320 KiB to stderr using shell builtins only (safe even if PATH="") without reading
        // stdin, then exit non-zero. Without concurrent stderr draining, child blocks on stderr pipe
        // while parent blocks writing >512 KiB of raw RGBA frames to stdin.
        let line_256 = "X".repeat(255);
        let script = format!(
            "#!/bin/sh\ni=0\nwhile [ \"$i\" -lt 1400 ]; do\n  printf '%s\\n' '{line_256}' >&2\n  i=$((i + 1))\ndone\nprintf 'FINAL_HARDWARE_ENCODER_FAILURE_SENTINEL\\n' >&2\nexit 1\n"
        );
        fs::write(&mock_ffmpeg, script).unwrap();
        let mut perms = fs::metadata(&mock_ffmpeg).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&mock_ffmpeg, perms).unwrap();

        let width = 128u32;
        let height = 128u32;
        // 16 frames * 128 * 128 * 4 = 1 MiB of raw RGBA frames pushed into stdin.
        let frames = vec![vec![0xABu8; (width * height * 4) as usize]; 16];
        let staged_out = tmp.join("staged.mp4");
        let opts = VideoOptions::default();

        let (tx, rx) = std::sync::mpsc::channel();
        let mock_clone = mock_ffmpeg.clone();
        let out_clone = staged_out.clone();
        std::thread::spawn(move || {
            let res = run_ffmpeg_encode_attempt(
                &mock_clone,
                &out_clone,
                &opts,
                &frames,
                width,
                height,
                24.0,
                false,
                None,
                "h264_videotoolbox",
            );
            let _ = tx.send(res);
        });

        let result = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("run_ffmpeg_encode_attempt must not deadlock when stderr exceeds 256 KiB");
        let err = result.expect_err("mock encoder exited non-zero");
        let msg = err.to_string();
        assert!(
            msg.contains("ffmpeg encoding failed (h264_videotoolbox)"),
            "expected ffmpeg failure diagnostic, got: {msg}"
        );
        assert!(
            msg.contains("FINAL_HARDWARE_ENCODER_FAILURE_SENTINEL"),
            "expected tail of bounded stderr diagnostics, got: {msg}"
        );
        assert!(!staged_out.exists());
        let _ = fs::remove_dir_all(&tmp);
    }
}
