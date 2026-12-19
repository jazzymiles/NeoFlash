//! Import video modal dialog and live floating body (NF2 `Dialog / Import video`, `DL-07`,
//! `W3.5`; reference `dialog-import-video.png`), opened from `File ▸ Import ▸ Import video…`
//! and `Window ▸ Panels ▸ Planned panels ▸ Import video`.

use super::dialog_helpers::{
    DialogShell, fixed_dialog_size, footer_note, form_row, group_caption, note, preview_box,
};
use crate::app::Editor;
use eframe::egui::{self, Ui};
use neoflash_core::{
    Element, ElementKind, Id, Keyframe, ResourceUnit, SymbolKind, TimelineVideoSpan, Transform,
    VideoDeploymentMode, VideoSyncMode, new_id, validate_external_video_path,
    validate_progressive_video_url,
};
use neoflash_ui::components as c;
use neoflash_ui::components::timeline as tl;
use neoflash_ui::metrics;
use neoflash_ui::tokens::space;
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

enum ProgressivePreviewFetch {
    Queued {
        mime_type: String,
    },
    Loading(mpsc::Receiver<Result<(), String>>),
    Failed {
        message: String,
        reported: bool,
        retry_at: Instant,
    },
}

const MAX_PROGRESSIVE_PREVIEW_BYTES: usize = 64 * 1024 * 1024;
const MAX_PROGRESSIVE_PREVIEW_FETCHES: usize = 4;
const MAX_PROGRESSIVE_PREVIEW_STATES: usize = 32;
const PROGRESSIVE_PREVIEW_RETRY_DELAY: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub(crate) struct PreparedVideoFile {
    pub stem: String,
    pub file_name: String,
    pub media_type: &'static str,
    pub raw_bytes: Vec<u8>,
    pub duration_sec: f64,
    pub width: f64,
    pub height: f64,
}

fn failed_progressive_preview(message: String) -> ProgressivePreviewFetch {
    ProgressivePreviewFetch::Failed {
        message,
        reported: false,
        retry_at: Instant::now() + PROGRESSIVE_PREVIEW_RETRY_DELAY,
    }
}

fn read_progressive_preview_file(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_PROGRESSIVE_PREVIEW_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_PROGRESSIVE_PREVIEW_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_PROGRESSIVE_PREVIEW_BYTES).then_some(bytes)
}

fn progressive_preview_fetches()
-> &'static Mutex<std::collections::HashMap<String, ProgressivePreviewFetch>> {
    static FETCHES: OnceLock<Mutex<std::collections::HashMap<String, ProgressivePreviewFetch>>> =
        OnceLock::new();
    FETCHES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn fetch_progressive_preview_bytes(url: &str) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    {
        neoflash_export::fetch_progressive_video_bytes_allowing_private_for_tests(url)
    }
    #[cfg(not(test))]
    {
        neoflash_export::fetch_progressive_video_bytes(url)
    }
}

fn start_progressive_preview_fetch(
    url: &str,
    mime_type: &str,
) -> Result<mpsc::Receiver<Result<(), String>>, String> {
    let (sender, receiver) = mpsc::channel();
    let worker_url = url.to_owned();
    let worker_mime = mime_type.to_owned();
    std::thread::Builder::new()
        .name("neoflash-progressive-preview".into())
        .spawn(move || {
            let result = fetch_progressive_preview_bytes(&worker_url).and_then(|bytes| {
                neoflash_export::decode_video_stream_bytes(
                    "downloaded Progressive preview",
                    &worker_mime,
                    &bytes,
                )
                .map(|_| {
                    neoflash_export::stage_downloaded_progressive_video_bytes(
                        worker_url.clone(),
                        bytes,
                    );
                })
                .map_err(|error| {
                    format!("Downloaded Progressive preview could not be decoded: {error}")
                })
            });
            let _ = sender.send(result);
        })
        .map_err(|error| format!("Could not start Progressive preview download: {error}"))?;
    Ok(receiver)
}

fn poll_or_start_progressive_preview_fetch(url: &str, mime_type: &str) -> bool {
    if neoflash_export::lookup_staged_progressive_video_bytes(url).is_some() {
        if let Ok(mut fetches) = progressive_preview_fetches().lock() {
            fetches.remove(url);
        }
        return false;
    }
    let Ok(mut fetches) = progressive_preview_fetches().lock() else {
        return false;
    };

    // Reap every completed worker before enforcing the process-wide concurrency limit. A dialog
    // can close or switch URLs while its worker is running; without this sweep those completed,
    // now-offscreen jobs would permanently consume all four download slots.
    let completed = fetches
        .iter_mut()
        .filter_map(|(key, state)| {
            let ProgressivePreviewFetch::Loading(receiver) = state else {
                return None;
            };
            match receiver.try_recv() {
                Ok(result) => Some((key.clone(), result)),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some((
                    key.clone(),
                    Err("Progressive preview worker stopped before returning a result.".to_owned()),
                )),
            }
        })
        .collect::<Vec<_>>();
    for (key, result) in completed {
        match result {
            Ok(()) => {
                fetches.remove(&key);
            }
            Err(message) => {
                fetches.insert(key, failed_progressive_preview(message));
            }
        }
    }
    // A worker may have staged its validated bytes after the lock-free check above but before the
    // completion sweep. Recheck here so that successful completion cannot start a duplicate GET.
    if neoflash_export::lookup_staged_progressive_video_bytes(url).is_some() {
        fetches.remove(url);
        return false;
    }
    let active_fetches = fetches
        .values()
        .filter(|state| matches!(state, ProgressivePreviewFetch::Loading(_)))
        .count();
    if matches!(
        fetches.get(url),
        Some(ProgressivePreviewFetch::Queued { .. })
    ) {
        if active_fetches >= MAX_PROGRESSIVE_PREVIEW_FETCHES {
            return true;
        }
        let queued_mime = match fetches.remove(url) {
            Some(ProgressivePreviewFetch::Queued { mime_type }) => mime_type,
            _ => mime_type.to_owned(),
        };
        match start_progressive_preview_fetch(url, &queued_mime) {
            Ok(receiver) => {
                fetches.insert(url.to_owned(), ProgressivePreviewFetch::Loading(receiver));
                return true;
            }
            Err(message) => {
                fetches.insert(url.to_owned(), failed_progressive_preview(message));
                return false;
            }
        }
    }
    let retry_failed = fetches.get(url).is_some_and(|state| {
        matches!(
            state,
            ProgressivePreviewFetch::Failed {
                reported: true,
                retry_at,
                ..
            } if Instant::now() >= *retry_at
        )
    });
    if retry_failed {
        // Keep a surfaced transient error from poisoning this URL for the rest of the process.
        // The delay prevents a fast failing endpoint from spawning a worker every UI frame.
        fetches.remove(url);
    }
    if let Some(state) = fetches.get_mut(url) {
        match state {
            ProgressivePreviewFetch::Loading(receiver) => match receiver.try_recv() {
                Ok(Ok(())) => {
                    fetches.remove(url);
                    return false;
                }
                Ok(Err(message)) => {
                    *state = failed_progressive_preview(message);
                    return false;
                }
                Err(mpsc::TryRecvError::Empty) => return true,
                Err(mpsc::TryRecvError::Disconnected) => {
                    *state = failed_progressive_preview(
                        "Progressive preview worker stopped before returning a result.".into(),
                    );
                    return false;
                }
            },
            ProgressivePreviewFetch::Queued { .. } => unreachable!("queued state handled above"),
            ProgressivePreviewFetch::Failed { .. } => return false,
        }
    }

    // Bound retained states while never discarding an active transfer. Queued entries preserve
    // eventual loading without spawning an unbounded thread per URL pasted into the dialog.
    if fetches.len() >= MAX_PROGRESSIVE_PREVIEW_STATES
        && let Some(evict) = fetches
            .iter()
            .find(|(_, state)| !matches!(state, ProgressivePreviewFetch::Loading(_)))
            .map(|(key, _)| key.clone())
    {
        fetches.remove(&evict);
    }
    let url_owned = url.to_owned();
    if active_fetches >= MAX_PROGRESSIVE_PREVIEW_FETCHES {
        fetches.insert(
            url_owned,
            ProgressivePreviewFetch::Queued {
                mime_type: mime_type.to_owned(),
            },
        );
        return true;
    }
    match start_progressive_preview_fetch(url, mime_type) {
        Ok(receiver) => {
            fetches.insert(url_owned, ProgressivePreviewFetch::Loading(receiver));
            true
        }
        Err(message) => {
            fetches.insert(url_owned, failed_progressive_preview(message));
            false
        }
    }
}

fn take_progressive_preview_error(url: &str) -> Option<String> {
    let mut fetches = progressive_preview_fetches().lock().ok()?;
    let ProgressivePreviewFetch::Failed {
        message, reported, ..
    } = fetches.get_mut(url)?
    else {
        return None;
    };
    if *reported {
        None
    } else {
        *reported = true;
        Some(message.clone())
    }
}

fn progressive_preview_mime(path: &str, codec: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".webm") || codec.contains("VP9") {
        "video/webm"
    } else if lower.ends_with(".ogv") || lower.ends_with(".ogg") {
        "video/ogg"
    } else {
        "video/mp4"
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImportVideoDraft {
    pub(crate) file_path: String,
    pub(crate) in_time: String,
    pub(crate) out_time: String,
    /// True once the user (or caller) explicitly edits the Out timecode or drags the out-handle
    /// (`ED-04`), so an explicit `"00:04.00"` trim is never mistaken for an automatic sentinel.
    pub(crate) out_time_custom: bool,
    /// 0 = Embed in timeline, 1 = Load external video, 2 = Progressive download
    pub(crate) deployment: usize,
    pub(crate) symbol_kind: SymbolKind,
    pub(crate) codec: String,
    pub(crate) place_on_stage: bool,
    pub(crate) expand_timeline: bool,
    pub(crate) include_audio: bool,
    pub(crate) match_fps: bool,
    pub(crate) source_fps: u32,
}

impl Default for ImportVideoDraft {
    fn default() -> Self {
        Self {
            file_path: String::new(),
            in_time: "00:00.00".to_owned(),
            out_time: "00:04.00".to_owned(),
            out_time_custom: false,
            deployment: 0,
            symbol_kind: SymbolKind::MovieClip,
            codec: "H.264".to_owned(),
            place_on_stage: true,
            expand_timeline: true,
            include_audio: true,
            match_fps: false,
            source_fps: 0,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct VideoSourceCacheKey {
    file_path: String,
    deployment: usize,
    codec: String,
    include_audio: bool,
    base_dir: Option<std::path::PathBuf>,
    staged_present: bool,
    file_len: Option<u64>,
    file_mtime: Option<std::time::SystemTime>,
}

#[derive(Clone)]
struct VideoSourceCache {
    key: VideoSourceCacheKey,
    local_file_name: Option<String>,
    local_media_type: Option<&'static str>,
    local_raw_bytes: Option<std::sync::Arc<Vec<u8>>>,
    local_error: Option<String>,
    stream: Option<std::sync::Arc<neoflash_export::DecodedVideoStream>>,
    probed_duration_sec: Option<f64>,
    dims: Option<(u32, u32)>,
    fps: Option<f32>,
}

#[derive(Clone, PartialEq, Eq)]
struct VideoPreviewCacheKey {
    source: VideoSourceCacheKey,
    in_ms: u32,
    out_ms: Option<u32>,
}

#[derive(Clone)]
struct VideoPreviewCache {
    key: VideoPreviewCacheKey,
    dims: Option<(u32, u32)>,
    fps: Option<f32>,
    probed_duration_sec: Option<f64>,
    tex: Option<egui::TextureHandle>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResolvedVideoTrim {
    pub strip_max_sec: f64,
    pub in_sec: f64,
    pub out_sec: f64,
    pub duration_sec: f64,
    pub start_offset_ms: u32,
    pub end_offset_ms: Option<u32>,
}

pub(crate) fn resolve_import_video_trim(
    draft: &ImportVideoDraft,
    probed_duration_sec: Option<f64>,
) -> ResolvedVideoTrim {
    let has_custom_out = draft.out_time_custom || draft.out_time.trim() != "00:04.00";
    let strip_max_sec = probed_duration_sec
        .unwrap_or_else(|| {
            if has_custom_out {
                parse_timecode_seconds(&draft.out_time)
                    .filter(|v| v.is_finite())
                    .unwrap_or(4.0)
                    .max(4.0)
            } else {
                4.0
            }
        })
        .max(0.2);
    let default_out_sec = probed_duration_sec.unwrap_or(4.0).max(0.1);
    let in_sec = parse_timecode_seconds(&draft.in_time)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0)
        .clamp(0.0, 36_000.0);
    let raw_out_sec = if has_custom_out {
        parse_timecode_seconds(&draft.out_time)
            .filter(|v| v.is_finite())
            .unwrap_or(default_out_sec)
    } else {
        default_out_sec
    };
    let out_sec = raw_out_sec.clamp(in_sec + 0.1, in_sec + 600.0);
    let duration_sec = (out_sec - in_sec).clamp(0.1, 600.0);
    let start_offset_ms = (in_sec * 1000.0).round().max(0.0) as u32;
    let explicit_trim = start_offset_ms > 0
        || has_custom_out
        || probed_duration_sec.is_some_and(|src| out_sec + 0.005 < src);
    let end_offset_ms = explicit_trim.then(|| {
        (out_sec * 1000.0)
            .round()
            .max(f64::from(start_offset_ms + 1)) as u32
    });
    ResolvedVideoTrim {
        strip_max_sec,
        in_sec,
        out_sec,
        duration_sec,
        start_offset_ms,
        end_offset_ms,
    }
}

#[cfg(test)]
static VIDEO_LOCAL_DISK_READS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn reset_video_local_disk_reads_for_test() {
    VIDEO_LOCAL_DISK_READS.store(0, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
pub(crate) fn video_local_disk_reads_for_test() -> usize {
    VIDEO_LOCAL_DISK_READS.load(std::sync::atomic::Ordering::SeqCst)
}

/// Height of the trim strip under the preview (artwork).
const TRIM_STRIP: f32 = 24.0;

/// `Import video` has one size per density before and after a file is probed.
pub(crate) fn import_video_dialog_size(ctx: &egui::Context) -> egui::Vec2 {
    fixed_dialog_size(ctx, metrics::dialog_l(), metrics::dialog_l_height())
}

fn source_cache_id() -> egui::Id {
    egui::Id::new("nf2-import-video-source-cache")
}

fn preview_cache_id() -> egui::Id {
    egui::Id::new("nf2-import-video-preview-cache")
}

fn draft_id() -> egui::Id {
    egui::Id::new("nf2-import-video-draft")
}

fn inline_draft_id() -> egui::Id {
    egui::Id::new("nf2-import-video-inline-draft")
}

pub(crate) fn has_import_video_dialog(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<ImportVideoDraft>(draft_id()))
        .is_some()
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn import_video_draft(ctx: &egui::Context) -> Option<ImportVideoDraft> {
    ctx.data(|d| d.get_temp::<ImportVideoDraft>(draft_id()))
        .or_else(|| ctx.data(|d| d.get_temp::<ImportVideoDraft>(inline_draft_id())))
}

#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn update_import_video_draft(
    ctx: &egui::Context,
    mut f: impl FnMut(&mut ImportVideoDraft),
) {
    for id in [draft_id(), inline_draft_id()] {
        if let Some(mut draft) = ctx.data(|d| d.get_temp::<ImportVideoDraft>(id)) {
            f(&mut draft);
            ctx.data_mut(|d| d.insert_temp(id, draft));
        }
    }
}

#[cfg(test)]
pub(crate) fn set_inline_import_video_draft(ctx: &egui::Context, draft: ImportVideoDraft) {
    ctx.data_mut(|data| data.insert_temp(inline_draft_id(), draft));
}

pub(crate) fn parse_timecode_seconds(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some((mins, secs)) = trimmed.split_once(':') {
        let m: f64 = mins.trim().parse().ok()?;
        let s: f64 = secs.trim().parse().ok()?;
        if m >= 0.0 && s >= 0.0 {
            return Some(m * 60.0 + s);
        }
    }
    trimmed.parse::<f64>().ok().filter(|v| *v >= 0.0)
}

pub(crate) fn format_timecode_seconds(seconds: f64) -> String {
    let clamped = seconds.max(0.0);
    let mins = (clamped / 60.0).floor() as u32;
    let rem = clamped - f64::from(mins) * 60.0;
    format!("{mins:02}:{rem:05.2}")
}

pub(crate) fn probe_video_bytes_duration_ms(bytes: &[u8]) -> Option<u32> {
    neoflash_core::probe_video_bytes_duration_ms(bytes)
}

fn probe_video_duration_seconds_with_base(
    raw_path: &str,
    deployment: usize,
    base_dir: Option<&Path>,
) -> Option<f64> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    if deployment == 2 {
        if let Some(staged) = neoflash_export::lookup_staged_progressive_video_bytes(trimmed) {
            return probe_video_bytes_duration_ms(&staged).map(|ms| f64::from(ms) / 1000.0);
        }
        if let Some(local_path) =
            neoflash_export::resolve_progressive_local_path(trimmed, None, base_dir)
            && let Ok(meta) = std::fs::metadata(&local_path)
            && meta.len() > 0
            && meta.len() <= neoflash_core::MAX_RESOURCE_BYTES as u64
            && let Ok(bytes) = std::fs::read(&local_path)
        {
            return probe_video_bytes_duration_ms(&bytes).map(|ms| f64::from(ms) / 1000.0);
        }
        return None;
    }
    let path = expand_import_path(trimmed);
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() == 0 || meta.len() > neoflash_core::MAX_RESOURCE_BYTES as u64 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    probe_video_bytes_duration_ms(&bytes).map(|ms| f64::from(ms) / 1000.0)
}

fn expand_import_path(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

pub(crate) struct LocalVideoFile {
    pub(crate) file_name: String,
    pub(crate) media_type: &'static str,
    pub(crate) raw_bytes: Vec<u8>,
}

pub(crate) enum VideoImportError {
    Io(String),
    Limit(String),
    Invalid(String),
}

impl LocalVideoFile {
    fn decode(&self) -> Option<neoflash_export::DecodedVideoStream> {
        neoflash_export::decode_video_stream_bytes(
            &self.file_name,
            self.media_type,
            &self.raw_bytes,
        )
        .ok()
    }

    fn duration_seconds(
        &self,
        stream: Option<&neoflash_export::DecodedVideoStream>,
    ) -> Option<f64> {
        probe_video_bytes_duration_ms(&self.raw_bytes)
            .map(|ms| f64::from(ms) / 1000.0)
            .or_else(|| decoded_video_duration_seconds(stream))
    }
}

fn decoded_video_duration_seconds(
    stream: Option<&neoflash_export::DecodedVideoStream>,
) -> Option<f64> {
    stream
        .filter(|s| s.duration_ms > 0)
        .map(|s| f64::from(s.duration_ms) / 1000.0)
}

fn decoded_video_dimensions(stream: Option<&neoflash_export::DecodedVideoStream>) -> (f64, f64) {
    stream
        .filter(|s| s.width > 0 && s.height > 0)
        .map(|s| (f64::from(s.width), f64::from(s.height)))
        .unwrap_or((320.0, 240.0))
}

fn read_local_video_file(path: &Path) -> Result<LocalVideoFile, String> {
    #[cfg(test)]
    VIDEO_LOCAL_DISK_READS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    read_video_for_import(path, neoflash_core::MAX_RESOURCE_BYTES)
        .map(|(source, _)| source)
        .map_err(|error| match error {
            VideoImportError::Io(message)
            | VideoImportError::Limit(message)
            | VideoImportError::Invalid(message) => message,
        })
}

/// Share the local file size checks, format detection and validation with headless import.
/// The editor checks the remaining project budget after looking for a reusable resource.
pub(crate) fn read_video_for_import(
    path: &Path,
    byte_limit: usize,
) -> Result<(LocalVideoFile, Vec<neoflash_core::VideoCodecDiagnostic>), VideoImportError> {
    let byte_limit = byte_limit.min(neoflash_core::MAX_RESOURCE_BYTES);
    let read_error = |error| {
        VideoImportError::Io(format!(
            "Could not read video '{}': {error}",
            path.display()
        ))
    };
    let check_size = |size: u64| {
        if size > neoflash_core::MAX_RESOURCE_BYTES as u64 {
            return Err(VideoImportError::Limit(format!(
                "Video '{}' exceeds the {} MiB resource limit. Compress or trim the file before importing.",
                path.display(),
                neoflash_core::MAX_RESOURCE_BYTES / (1024 * 1024)
            )));
        }
        if size > byte_limit as u64 {
            return Err(VideoImportError::Limit(format!(
                "Video '{}' exceeds the remaining project resource budget ({byte_limit} bytes available).",
                path.display()
            )));
        }
        Ok(())
    };
    let file = std::fs::File::open(path).map_err(read_error)?;
    let file_len = file.metadata().map_err(read_error)?.len();
    check_size(file_len)?;
    let mut raw_bytes = Vec::with_capacity(file_len as usize);
    file.take(byte_limit as u64 + 1)
        .read_to_end(&mut raw_bytes)
        .map_err(read_error)?;
    check_size(raw_bytes.len() as u64)?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp4")
        .to_ascii_lowercase();
    let media_type = if raw_bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        "video/webm"
    } else if raw_bytes.starts_with(b"OggS") {
        "video/ogg"
    } else if neoflash_core::is_avi_bytes(&raw_bytes) {
        "video/x-msvideo"
    } else if raw_bytes.len() >= 12 && &raw_bytes[4..8] == b"ftyp" {
        "video/mp4"
    } else if ext == "webm" {
        "video/webm"
    } else if ext == "ogv" || ext == "ogg" {
        "video/ogg"
    } else if ext == "avi" {
        "video/x-msvideo"
    } else {
        "video/mp4"
    };
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("video.mp4")
        .to_owned();
    let diagnostics =
        neoflash_core::inspect_video_resource(&file_name, media_type, &raw_bytes, None);
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.is_error)
        .map(|diagnostic| diagnostic.message.as_str())
        .collect();
    if !errors.is_empty() {
        return Err(VideoImportError::Invalid(errors.join(" ")));
    }
    Ok((
        LocalVideoFile {
            file_name,
            media_type,
            raw_bytes,
        },
        diagnostics,
    ))
}

fn find_identical_video_resource<'a>(
    resources: &'a [ResourceUnit],
    media_type: &str,
    raw_bytes: &[u8],
) -> Option<&'a ResourceUnit> {
    find_identical_video_resource_with_deployment(resources, media_type, raw_bytes, None)
}

fn find_identical_video_resource_with_deployment<'a>(
    resources: &'a [ResourceUnit],
    media_type: &str,
    raw_bytes: &[u8],
    expected_deployment: Option<VideoDeploymentMode>,
) -> Option<&'a ResourceUnit> {
    resources.iter().find(|resource| {
        resource.is_video()
            && resource.media_type.eq_ignore_ascii_case(media_type)
            && resource.video_source.as_ref().map(|vs| vs.deployment) == expected_deployment
            && resource
                .decoded_bytes()
                .is_ok_and(|existing| existing.as_slice() == raw_bytes)
    })
}

fn unique_video_resource_path(resources: &[ResourceUnit], preferred: &str, bytes: &[u8]) -> String {
    if !resources
        .iter()
        .any(|resource| resource.path.eq_ignore_ascii_case(preferred))
    {
        return preferred.to_owned();
    }
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    let (stem, extension) = preferred
        .rsplit_once('.')
        .filter(|(stem, _)| stem.rsplit('/').next().is_some_and(|name| !name.is_empty()))
        .map_or((preferred, ""), |(stem, extension)| (stem, extension));
    for sequence in 0_u32.. {
        let suffix = if sequence == 0 {
            format!("-{hash:016x}")
        } else {
            format!("-{hash:016x}-{sequence}")
        };
        let candidate = if extension.is_empty() {
            format!("{stem}{suffix}")
        } else {
            format!("{stem}{suffix}.{extension}")
        };
        if !resources
            .iter()
            .any(|resource| resource.path.eq_ignore_ascii_case(&candidate))
        {
            return candidate;
        }
    }
    unreachable!("the finite resource list always leaves a unique path")
}

impl Editor {
    /// Open the `Import video` modal dialog (`DL-07`).
    pub(crate) fn open_import_video(&mut self, ctx: &egui::Context) {
        self.finish_edits();
        ctx.data_mut(|d| d.insert_temp(draft_id(), ImportVideoDraft::default()));
    }

    pub(crate) fn cancel_import_video(&mut self, ctx: &egui::Context) {
        ctx.data_mut(|data| {
            data.remove::<ImportVideoDraft>(draft_id());
            data.remove::<ImportVideoDraft>(inline_draft_id());
        });
    }

    /// Validate and decode a local video file before mutating editor or project state (`T-474`).
    pub(crate) fn prepare_video_file_for_import(
        &self,
        path: &Path,
        remaining: &mut usize,
    ) -> Result<PreparedVideoFile, String> {
        let source = read_local_video_file(path)?;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Video")
            .to_owned();
        let already_in_project = find_identical_video_resource(
            &self.project.resources,
            source.media_type,
            &source.raw_bytes,
        )
        .is_some();
        if !already_in_project && source.raw_bytes.len() > *remaining {
            return Err(format!(
                "Video '{}' exceeds the project's remaining resource budget.",
                path.display()
            ));
        }
        let stream = source.decode();
        let duration_sec = source
            .duration_seconds(stream.as_ref())
            .unwrap_or(4.0)
            .clamp(0.1, 600.0);
        let (width, height) = decoded_video_dimensions(stream.as_ref());
        if !already_in_project {
            *remaining -= source.raw_bytes.len();
        }
        let LocalVideoFile {
            file_name,
            media_type,
            raw_bytes,
        } = source;
        Ok(PreparedVideoFile {
            stem,
            file_name,
            media_type,
            raw_bytes,
            duration_sec,
            width,
            height,
        })
    }

    /// Ensure a `PreparedVideoFile` exists as a `video/*` `ResourceUnit` in `candidate.resources`,
    /// deduplicating byte-identical videos.
    pub(crate) fn upsert_prepared_video_resource(
        candidate: &mut neoflash_core::Project,
        video: &PreparedVideoFile,
    ) -> Result<(Id, String), String> {
        if let Some(existing) =
            find_identical_video_resource(&candidate.resources, video.media_type, &video.raw_bytes)
        {
            return Ok((existing.id.clone(), existing.path.clone()));
        }
        if candidate.resources.len() >= neoflash_core::MAX_RESOURCES {
            return Err("The project supports at most 1024 resource files.".into());
        }
        let preferred_path = format!("video/{}", video.file_name);
        let rel_path =
            unique_video_resource_path(&candidate.resources, &preferred_path, &video.raw_bytes);
        let res_id = new_id("res");
        let resource = ResourceUnit::from_bytes(
            res_id.clone(),
            rel_path.clone(),
            video.media_type,
            &video.raw_bytes,
        )
        .map_err(|e| e.to_string())?;
        candidate.format_version = candidate.format_version.max(3);
        candidate.resources.push(resource);
        Ok((res_id, rel_path))
    }

    /// Probe duration and dimensions of an existing `video/*` `ResourceUnit` in the Library.
    pub(crate) fn inspect_existing_video_unit(
        &self,
        unit: &ResourceUnit,
    ) -> (f64, f64, f64, TimelineVideoSpan) {
        let base_dir = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let bytes = unit.decoded_bytes().unwrap_or_default();
        let source = if bytes.is_empty() || unit.video_source.is_some() {
            neoflash_core::timeline_video::resolve_video_resource_source(&self.project, &unit.id)
        } else {
            None
        };
        use neoflash_core::timeline_video::VideoSourceSpec;
        let (deployment, sync, external_path, stream_url) = match source {
            Some(VideoSourceSpec {
                mode: VideoDeploymentMode::Progressive,
                url_or_path,
                ..
            }) => (
                VideoDeploymentMode::Progressive,
                VideoSyncMode::Event,
                None,
                Some(url_or_path),
            ),
            Some(VideoSourceSpec {
                mode: VideoDeploymentMode::External,
                url_or_path,
                ..
            }) => (
                VideoDeploymentMode::External,
                VideoSyncMode::Event,
                Some(url_or_path),
                None,
            ),
            _ => (
                VideoDeploymentMode::Embedded,
                VideoSyncMode::Stream,
                None,
                None,
            ),
        };
        let stream = if bytes.is_empty() {
            None
        } else {
            neoflash_export::decode_video_stream_bytes(&unit.path, &unit.media_type, &bytes).ok()
        };
        let duration_sec = decoded_video_duration_seconds(stream.as_ref())
            .or_else(|| probe_video_bytes_duration_ms(&bytes).map(|ms| f64::from(ms) / 1000.0))
            .or_else(|| {
                let (path, deployment) = if let Some(url) = &stream_url {
                    (url.as_str(), 2)
                } else if let Some(path) = &external_path {
                    (path.as_str(), 1)
                } else {
                    return None;
                };
                probe_video_duration_seconds_with_base(path, deployment, base_dir.as_deref())
            })
            .unwrap_or(4.0)
            .clamp(0.1, 600.0);
        let (width, height) = decoded_video_dimensions(stream.as_ref());
        let span = TimelineVideoSpan {
            resource: unit.id.clone(),
            sync,
            deployment,
            external_path,
            stream_url,
            start_offset_ms: 0,
            end_offset_ms: None,
            loop_video: false,
            muted: false,
            cue_points: Vec::new(),
        };
        (duration_sec, width, height, span)
    }

    /// Execute video import from the active `Import video` draft in one `"Import video"` Undo step.
    pub(crate) fn confirm_import_video(&mut self, ctx: &egui::Context) -> Result<Id, String> {
        let draft = ctx
            .data(|d| d.get_temp::<ImportVideoDraft>(draft_id()))
            .or_else(|| ctx.data(|d| d.get_temp::<ImportVideoDraft>(inline_draft_id())))
            .unwrap_or_default();
        self.import_video_draft_with_options(ctx, draft, None, false)
    }

    #[cfg(test)]
    pub(crate) fn import_video_path_at(
        &mut self,
        ctx: &egui::Context,
        path: &Path,
        point: [f64; 2],
    ) -> Result<Id, String> {
        let draft = ImportVideoDraft {
            file_path: path.display().to_string(),
            ..ImportVideoDraft::default()
        };
        self.import_video_draft_with_options(ctx, draft, Some(point), true)
    }

    pub(crate) fn import_video_draft_with_options(
        &mut self,
        ctx: &egui::Context,
        draft: ImportVideoDraft,
        placement: Option<[f64; 2]>,
        auto_create_layer: bool,
    ) -> Result<Id, String> {
        if !auto_create_layer && !self.layer_editable() {
            return Err("Select an unlocked, visible layer before importing video.".into());
        }

        let raw_input = draft.file_path.trim();
        if raw_input.is_empty() {
            return Err("Choose a video file or URL to import.".into());
        }

        let base_dir = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let (local, probed_stream, probed_duration_sec) = if draft.deployment == 2 {
            validate_progressive_video_url(raw_input)?;
            let source_cache = self.resolve_cached_video_source(ctx, &draft, false);
            let duration = source_cache.probed_duration_sec.or_else(|| {
                probe_video_duration_seconds_with_base(
                    raw_input,
                    draft.deployment,
                    base_dir.as_deref(),
                )
            });
            (None, source_cache.stream, duration)
        } else {
            let source_key = self.build_video_source_cache_key(&draft, base_dir.clone());
            let cached = ctx
                .data(|d| d.get_temp::<VideoSourceCache>(source_cache_id()))
                .filter(|c| c.key == source_key);
            if let Some(cached) = cached {
                if let Some(err) = cached.local_error {
                    return Err(err);
                }
                if let (Some(file_name), Some(media_type), Some(raw_bytes)) = (
                    cached.local_file_name,
                    cached.local_media_type,
                    cached.local_raw_bytes,
                ) {
                    (
                        Some((file_name, media_type, raw_bytes)),
                        cached.stream,
                        cached.probed_duration_sec,
                    )
                } else {
                    let local = read_local_video_file(&expand_import_path(raw_input))?;
                    let stream = local.decode().map(std::sync::Arc::new);
                    let duration = local.duration_seconds(stream.as_deref());
                    (
                        Some((
                            local.file_name,
                            local.media_type,
                            std::sync::Arc::new(local.raw_bytes),
                        )),
                        stream,
                        duration,
                    )
                }
            } else {
                let local = read_local_video_file(&expand_import_path(raw_input))?;
                let stream = local.decode().map(std::sync::Arc::new);
                let duration = local.duration_seconds(stream.as_deref());
                (
                    Some((
                        local.file_name,
                        local.media_type,
                        std::sync::Arc::new(local.raw_bytes),
                    )),
                    stream,
                    duration,
                )
            }
        };
        let resolved_trim = resolve_import_video_trim(&draft, probed_duration_sec);
        let duration_sec = resolved_trim.duration_sec;
        let start_offset_ms = resolved_trim.start_offset_ms;
        let end_offset_ms = resolved_trim.end_offset_ms;

        let mut candidate = self.project.clone();
        let (res_id, rel_path, file_name, resource, video_span) = if draft.deployment == 2 {
            let url_no_query = raw_input.split(['?', '#']).next().unwrap_or(raw_input);
            let url_file_name = url_no_query
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty() && name.contains('.'))
                .unwrap_or("stream.mp4");
            let ext = Path::new(url_file_name)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("mp4")
                .to_ascii_lowercase();
            let media_type = if ext == "webm" || draft.codec.contains("VP9") {
                "video/webm"
            } else if ext == "ogv" || ext == "ogg" {
                "video/ogg"
            } else {
                "video/mp4"
            };
            let preferred_path = format!("video/{url_file_name}");
            let rel_path = unique_video_resource_path(
                &candidate.resources,
                &preferred_path,
                raw_input.as_bytes(),
            );
            let res_id = new_id("res");
            let resource = ResourceUnit::new_video_source(
                res_id.clone(),
                rel_path.clone(),
                media_type,
                VideoDeploymentMode::Progressive,
                raw_input.to_owned(),
            )
            .map_err(|e| e.to_string())?;
            let span = TimelineVideoSpan {
                resource: res_id.clone(),
                sync: VideoSyncMode::Event,
                deployment: VideoDeploymentMode::Progressive,
                external_path: None,
                stream_url: Some(raw_input.to_owned()),
                start_offset_ms,
                end_offset_ms,
                loop_video: false,
                muted: !draft.include_audio,
                cue_points: Vec::new(),
            };
            (
                res_id,
                rel_path,
                url_file_name.to_owned(),
                Some(resource),
                span,
            )
        } else {
            let (file_name, media_type, raw_bytes) =
                local.expect("local video was read before probing");
            let raw_slice = raw_bytes.as_slice();
            let preferred_path = format!("video/{file_name}");
            let expected_vs_mode = (draft.deployment == 1).then_some(VideoDeploymentMode::External);
            let identical = find_identical_video_resource_with_deployment(
                &candidate.resources,
                media_type,
                raw_slice,
                expected_vs_mode,
            );
            let (res_id, rel_path, resource) = if let Some(existing) = identical {
                if draft.deployment == 1 {
                    validate_external_video_path(&existing.path)?;
                }
                (existing.id.clone(), existing.path.clone(), None)
            } else {
                let rel_path =
                    unique_video_resource_path(&candidate.resources, &preferred_path, raw_slice);
                if draft.deployment == 1 {
                    validate_external_video_path(&rel_path)?;
                }
                let res_id = new_id("res");
                let mut resource = ResourceUnit::from_bytes(
                    res_id.clone(),
                    rel_path.clone(),
                    media_type,
                    raw_slice,
                )
                .map_err(|e| e.to_string())?;
                if draft.deployment == 1 {
                    resource.video_source = Some(neoflash_core::ResourceVideoSource {
                        deployment: VideoDeploymentMode::External,
                        source_url_or_path: rel_path.clone(),
                    });
                }
                (res_id, rel_path, Some(resource))
            };
            let (deployment, sync, external_path) = if draft.deployment == 1 {
                validate_external_video_path(&rel_path)?;
                (
                    VideoDeploymentMode::External,
                    VideoSyncMode::Event,
                    Some(rel_path.clone()),
                )
            } else {
                (VideoDeploymentMode::Embedded, VideoSyncMode::Stream, None)
            };
            let span = TimelineVideoSpan {
                resource: res_id.clone(),
                sync,
                deployment,
                external_path,
                stream_url: None,
                start_offset_ms,
                end_offset_ms,
                loop_video: false,
                muted: !draft.include_audio,
                cue_points: Vec::new(),
            };
            (res_id, rel_path, file_name, resource, span)
        };

        let symbol_id = self.symbol_id().to_owned();
        let is_button = self.symbol().kind == SymbolKind::Button;
        let frame = if is_button {
            self.frame.min(3)
        } else {
            self.frame
        };
        if let Some(resource) = resource {
            candidate.resources.push(resource);
        }
        candidate.format_version = candidate.format_version.max(3);
        if draft.match_fps {
            let resolved_fps = if draft.source_fps > 0 {
                draft.source_fps
            } else {
                probed_stream
                    .as_ref()
                    .filter(|s| s.fps.is_finite() && s.fps > 0.0)
                    .map(|s| s.fps.round() as u32)
                    .unwrap_or(0)
            };
            if resolved_fps > 0 {
                candidate.fps = resolved_fps.clamp(1, 120);
            }
        }
        let fps = candidate.fps.max(1);
        let video_frames = ((duration_sec * f64::from(fps)).ceil() as u32).max(1);
        let symbol = candidate
            .symbol_mut(&symbol_id)
            .ok_or_else(|| "Active symbol not found.".to_string())?;
        let can_reuse_layer =
            symbol.timeline.layers.get(self.layer).is_some_and(|l| {
                l.properties.role == neoflash_core::LayerRole::Normal
                    && l.properties.mask.is_none()
                    && neoflash_core::layer_effective_outline_color(&symbol.timeline, l).is_none()
                    && neoflash_core::layer_effectively_visible(&symbol.timeline, l)
                    && !neoflash_core::layer_effectively_locked(&symbol.timeline, l)
                    && (!auto_create_layer
                        || (!crate::graphic_import::layer_is_dedicated_script_layer(
                            &symbol.timeline,
                            self.layer,
                        ) && l
                            .keyframes
                            .iter()
                            .all(|k| k.sound.is_none() && k.video.is_none())
                            && !l.keyframes.iter().flat_map(|k| &k.elements).any(|e| {
                                matches!(e.kind, neoflash_core::ElementKind::Video { .. })
                            })))
            });
        let reusing_existing_layer = can_reuse_layer || !auto_create_layer;
        let effective_frame = if reusing_existing_layer { frame } else { 0 };
        let min_key_frames = if is_button {
            (effective_frame + 1).min(4)
        } else {
            effective_frame + 1
        };
        let raw_needed_frames = effective_frame.saturating_add(video_frames);
        let needed_frames = if is_button {
            symbol.timeline.frame_count.max(min_key_frames).min(4)
        } else if draft.expand_timeline {
            raw_needed_frames
        } else {
            symbol.timeline.frame_count.max(min_key_frames)
        };
        if symbol.timeline.frame_count < needed_frames {
            symbol.timeline.frame_count = needed_frames;
        }
        let max_tl_frames = symbol.timeline.frame_count;
        let layer_idx = if reusing_existing_layer {
            self.layer
        } else {
            let stem = Path::new(&file_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("Video")
                .to_owned();
            symbol.timeline.layers.push(neoflash_core::Layer {
                id: new_id("layer"),
                name: stem,
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: Vec::new(),
            });
            symbol.timeline.layers.len() - 1
        };
        let layer = symbol
            .timeline
            .layers
            .get_mut(layer_idx)
            .ok_or_else(|| "Selected layer was not found.".to_string())?;
        let required_layer_end = if draft.expand_timeline || is_button {
            needed_frames.min(max_tl_frames)
        } else {
            min_key_frames.min(max_tl_frames)
        };
        if let Some(end) = &mut layer.properties.end_frame
            && *end < required_layer_end
        {
            *end = required_layer_end;
        }
        if !layer
            .keyframes
            .iter()
            .any(|key| key.frame == effective_frame)
        {
            let previous_elements = neoflash_core::sample_layer_authored_pose_at_fps(
                layer,
                effective_frame,
                f64::from(fps),
            );
            layer.keyframes.push(Keyframe {
                frame: effective_frame,
                elements: previous_elements,
                ..Keyframe::default()
            });
            layer.keyframes.sort_by_key(|key| key.frame);
        }
        let key = layer
            .keyframes
            .iter_mut()
            .find(|key| key.frame == effective_frame)
            .ok_or_else(|| "Could not create the destination video keyframe.".to_string())?;
        // A motion-span property keyframe (◆) cannot carry a timeline video span; convert it to an
        // ordinary keyframe so validation and motion normalization stay consistent.
        key.keyed_properties = None;
        key.motion_keys = None;
        key.roving = false;
        key.video = Some(video_span);
        let mut new_video_el_id = None;
        if draft.place_on_stage {
            let (vid_w, vid_h) = probed_stream
                .as_ref()
                .filter(|s| s.width > 0 && s.height > 0)
                .map(|s| (f64::from(s.width), f64::from(s.height)))
                .unwrap_or((320.0, 240.0));
            let center = placement.unwrap_or([240.0, 180.0]);
            let el_id = new_id("video");
            new_video_el_id = Some((layer.id.clone(), el_id.clone()));
            key.elements.push(Element {
                id: el_id,
                name: file_name.to_owned(),
                transform: Transform {
                    x: center[0] - vid_w * 0.5,
                    y: center[1] - vid_h * 0.5,
                    ..Transform::default()
                },
                kind: ElementKind::Video {
                    width: vid_w,
                    height: vid_h,
                },
                ..Element::default()
            });
        }
        layer.normalize_motion_keys();
        candidate.pin_displaced_frame_script_layers(&self.project);
        crate::timeline_commands::upgrade_all_format_versions(&mut candidate);
        candidate.validate().map_err(|error| error.to_string())?;

        self.finish_edits();
        let prev_layer = self.layer;
        let prev_frame = self.frame;
        self.transact_named("Import video", |editor| {
            editor.project = candidate;
            editor.layer = layer_idx;
            editor.frame = effective_frame;
            let stale_range = editor.timeline_edit.range.as_ref().is_some_and(|r| {
                let lid = editor
                    .symbol()
                    .timeline
                    .layers
                    .get(editor.layer)
                    .map(|l| l.id.as_str());
                r.layers.len() != 1
                    || Some(r.layers[0].as_str()) != lid
                    || r.start != editor.frame
                    || r.end != editor.frame
            });
            if editor.layer != prev_layer
                || editor.frame != prev_frame
                || auto_create_layer
                || stale_range
            {
                editor.clear_timeline_frame_selection();
            }
            if auto_create_layer && let Some((lid, eid)) = new_video_el_id {
                editor.selection = crate::selection::Selection {
                    symbol: symbol_id,
                    targets: vec![crate::selection::SelectionTarget {
                        layer: lid,
                        element: eid,
                    }],
                };
            }
        });

        ctx.data_mut(|data| {
            data.remove::<ImportVideoDraft>(draft_id());
            data.remove::<ImportVideoDraft>(inline_draft_id());
        });
        self.message(format!("Imported video {rel_path}."));
        Ok(res_id)
    }

    fn resolve_import_video_stream(
        &mut self,
        draft: &ImportVideoDraft,
        allow_network_fetch: bool,
    ) -> Option<neoflash_export::DecodedVideoStream> {
        let raw_input = draft.file_path.trim();
        if raw_input.is_empty() {
            return None;
        }
        let base_dir = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let mime_type = progressive_preview_mime(raw_input, &draft.codec);

        if draft.deployment == 2 {
            if let Some(staged) = neoflash_export::lookup_staged_progressive_video_bytes(raw_input)
            {
                match neoflash_export::decode_video_stream_bytes(
                    "staged Progressive preview",
                    mime_type,
                    &staged,
                ) {
                    Ok(stream) => Some(stream),
                    Err(error) => {
                        neoflash_export::discard_staged_progressive_video_bytes(raw_input);
                        self.message(format!(
                            "Staged Progressive preview could not be decoded and was discarded: {error}"
                        ));
                        None
                    }
                }
            } else if let Some(local_path) = neoflash_export::resolve_progressive_local_path(
                raw_input,
                None,
                base_dir.as_deref(),
            ) {
                let bytes = read_progressive_preview_file(&local_path)?;
                match neoflash_export::decode_video_stream_bytes(
                    &local_path.to_string_lossy(),
                    mime_type,
                    &bytes,
                ) {
                    Ok(stream) => Some(stream),
                    Err(error) => {
                        self.message(format!(
                            "Progressive preview file '{}' could not be decoded: {error}",
                            local_path.display()
                        ));
                        None
                    }
                }
            } else if allow_network_fetch && validate_progressive_video_url(raw_input).is_ok() {
                poll_or_start_progressive_preview_fetch(raw_input, mime_type);
                None
            } else {
                None
            }
        } else {
            let expanded = expand_import_path(raw_input);
            let candidate = if expanded.is_file() {
                Some(expanded)
            } else {
                base_dir
                    .as_deref()
                    .map(|dir| dir.join(raw_input))
                    .filter(|p| p.is_file())
            };
            if let Some(path) = candidate {
                let bytes = std::fs::read(&path).ok()?;
                neoflash_export::decode_video_stream_bytes(raw_input, mime_type, &bytes).ok()
            } else {
                let staged = neoflash_export::lookup_staged_progressive_video_bytes(raw_input)?;
                neoflash_export::decode_video_stream_bytes(raw_input, mime_type, &staged).ok()
            }
        }
    }

    /// Decode the active `Import video` preview frame at `scrub_time_ms` (or `draft.in_time` when
    /// `None`) for `Embedded`, `External`, and `Progressive` video sources (`T-274`).
    #[cfg(test)]
    pub(crate) fn decode_import_video_preview_frame(
        &mut self,
        draft: &ImportVideoDraft,
        scrub_time_ms: Option<u32>,
    ) -> Option<neoflash_export::DecodedVideoFrame> {
        let stream = self.resolve_import_video_stream(draft, true)?;
        let in_ms = (parse_timecode_seconds(&draft.in_time).unwrap_or(0.0) * 1000.0)
            .round()
            .max(0.0) as u32;
        let out_ms = parse_timecode_seconds(&draft.out_time)
            .map(|s| (s * 1000.0).round().max(f64::from(in_ms + 1)) as u32);
        let time_ms = scrub_time_ms.unwrap_or(in_ms);
        let placement = neoflash_core::ResolvedVideoPlacement {
            channel: "import-preview".into(),
            target_path: vec!["preview".into()],
            layer_id: "preview".into(),
            resource: "preview".into(),
            source: None,
            sync: VideoSyncMode::Stream,
            time_ms,
            in_point_ms: in_ms,
            out_point_ms: out_ms,
            playing: false,
            loop_video: false,
            muted: !draft.include_audio,
            stopped: false,
        };
        stream.frame_at_placement(&placement).map(|(_, f)| f)
    }

    fn build_video_source_cache_key(
        &self,
        draft: &ImportVideoDraft,
        base_dir: Option<PathBuf>,
    ) -> VideoSourceCacheKey {
        let raw_input = draft.file_path.trim().to_owned();
        let staged_present = !raw_input.is_empty()
            && neoflash_export::lookup_staged_progressive_video_bytes(&raw_input).is_some();
        let (file_len, file_mtime) = if raw_input.is_empty() {
            (None, None)
        } else {
            let expanded = expand_import_path(&raw_input);
            let candidate = if expanded.is_file() {
                Some(expanded)
            } else if draft.deployment == 2 {
                neoflash_export::resolve_progressive_local_path(
                    &raw_input,
                    None,
                    base_dir.as_deref(),
                )
            } else {
                base_dir
                    .as_deref()
                    .map(|dir| dir.join(&raw_input))
                    .filter(|p| p.is_file())
            };
            candidate
                .and_then(|p| std::fs::metadata(p).ok())
                .map_or((None, None), |m| (Some(m.len()), m.modified().ok()))
        };
        VideoSourceCacheKey {
            file_path: raw_input,
            deployment: draft.deployment,
            codec: draft.codec.clone(),
            include_audio: draft.include_audio,
            base_dir,
            staged_present,
            file_len,
            file_mtime,
        }
    }

    fn resolve_cached_video_source(
        &mut self,
        ctx: &egui::Context,
        draft: &ImportVideoDraft,
        allow_network_fetch: bool,
    ) -> VideoSourceCache {
        let base_dir = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let key = self.build_video_source_cache_key(draft, base_dir.clone());
        if let Some(existing) = ctx.data(|d| d.get_temp::<VideoSourceCache>(source_cache_id()))
            && existing.key == key
        {
            return existing;
        }

        let raw_input = key.file_path.as_str();
        let mut local_file_name = None;
        let mut local_media_type = None;
        let mut local_raw_bytes = None;
        let mut local_error = None;
        let mut stream = None;
        let mut probed_duration_sec = None;

        if !raw_input.is_empty() {
            if draft.deployment == 2 {
                stream = self
                    .resolve_import_video_stream(draft, allow_network_fetch)
                    .map(std::sync::Arc::new);
                probed_duration_sec = probe_video_duration_seconds_with_base(
                    raw_input,
                    draft.deployment,
                    base_dir.as_deref(),
                )
                .or_else(|| decoded_video_duration_seconds(stream.as_deref()));
            } else {
                let expanded = expand_import_path(raw_input);
                let resolved_path = if expanded.is_file() {
                    Some(expanded)
                } else {
                    base_dir
                        .as_deref()
                        .map(|dir| dir.join(raw_input))
                        .filter(|p| p.is_file())
                };
                if let Some(path) = resolved_path {
                    match read_local_video_file(&path) {
                        Ok(local) => {
                            let decoded = local.decode().map(std::sync::Arc::new);
                            probed_duration_sec = local.duration_seconds(decoded.as_deref());
                            local_file_name = Some(local.file_name);
                            local_media_type = Some(local.media_type);
                            local_raw_bytes = Some(std::sync::Arc::new(local.raw_bytes));
                            stream = decoded;
                        }
                        Err(err) => {
                            local_error = Some(err);
                        }
                    }
                } else if let Some(staged) =
                    neoflash_export::lookup_staged_progressive_video_bytes(raw_input)
                {
                    let mime_type = progressive_preview_mime(raw_input, &draft.codec);
                    stream =
                        neoflash_export::decode_video_stream_bytes(raw_input, mime_type, &staged)
                            .ok()
                            .map(std::sync::Arc::new);
                    probed_duration_sec = probe_video_bytes_duration_ms(&staged)
                        .map(|ms| f64::from(ms) / 1000.0)
                        .or_else(|| decoded_video_duration_seconds(stream.as_deref()));
                }
            }
        }

        let dims = stream
            .as_deref()
            .filter(|s| s.width > 0 && s.height > 0)
            .map(|s| (s.width, s.height));
        let fps = stream
            .as_deref()
            .filter(|s| s.fps.is_finite() && s.fps > 0.0)
            .map(|s| s.fps);
        let cache = VideoSourceCache {
            key,
            local_file_name,
            local_media_type,
            local_raw_bytes,
            local_error,
            stream,
            probed_duration_sec,
            dims,
            fps,
        };
        ctx.data_mut(|d| d.insert_temp(source_cache_id(), cache.clone()));
        cache
    }

    fn resolve_cached_video_preview(
        &mut self,
        ctx: &egui::Context,
        draft: &ImportVideoDraft,
    ) -> VideoPreviewCache {
        let source = self.resolve_cached_video_source(ctx, draft, true);
        let trim = resolve_import_video_trim(draft, source.probed_duration_sec);
        let in_ms = trim.start_offset_ms;
        let out_ms = trim.end_offset_ms;
        let key = VideoPreviewCacheKey {
            source: source.key.clone(),
            in_ms,
            out_ms,
        };
        if let Some(existing) = ctx.data(|d| d.get_temp::<VideoPreviewCache>(preview_cache_id()))
            && existing.key == key
        {
            return existing;
        }
        let tex = source.stream.as_deref().and_then(|stream| {
            let placement = neoflash_core::ResolvedVideoPlacement {
                channel: "import-preview".into(),
                target_path: vec!["preview".into()],
                layer_id: "preview".into(),
                resource: "preview".into(),
                source: None,
                sync: VideoSyncMode::Stream,
                time_ms: in_ms,
                in_point_ms: in_ms,
                out_point_ms: out_ms,
                playing: false,
                loop_video: false,
                muted: !draft.include_audio,
                stopped: false,
            };
            stream
                .frame_at_placement(&placement)
                .and_then(|(_, decoded_frame)| {
                    let w = decoded_frame.image.width.max(1) as usize;
                    let h = decoded_frame.image.height.max(1) as usize;
                    (decoded_frame.image.rgba.len() >= w * h * 4).then(|| {
                        let color_img = egui::ColorImage::from_rgba_unmultiplied(
                            [w, h],
                            &decoded_frame.image.rgba[..w * h * 4],
                        );
                        ctx.load_texture(
                            "import-video-live-preview",
                            color_img,
                            egui::TextureOptions::LINEAR,
                        )
                    })
                })
        });
        let cache = VideoPreviewCache {
            key,
            dims: source.dims,
            fps: source.fps,
            probed_duration_sec: source.probed_duration_sec,
            tex,
        };
        ctx.data_mut(|d| d.insert_temp(preview_cache_id(), cache.clone()));
        cache
    }

    /// Render the `Import video` body into the fixed dialog shell: artwork column (preview, trim
    /// strip, In / Out), form and footer. Returns `(cancel, import)`.
    fn import_video_body(
        &mut self,
        ui: &mut Ui,
        shell: &DialogShell,
        aside_width: f32,
        draft: &mut ImportVideoDraft,
    ) -> (bool, bool) {
        let mut close_cancel = false;
        let mut do_import = false;
        let cached_preview = self.resolve_cached_video_preview(ui.ctx(), draft);
        if let Some(fps) = cached_preview.fps {
            draft.source_fps = (fps.round() as u32).clamp(1, 120);
        }

        // The preview keeps 16:9 and the strip its height whatever file was probed.
        let preview = egui::vec2(aside_width, (aside_width * 9.0 / 16.0).round());
        shell.aside(ui, aside_width, |ui| {
            if let Some(tex) = &cached_preview.tex {
                let p = neoflash_ui::palette(ui.ctx());
                let (rect, _) = ui.allocate_exact_size(preview, egui::Sense::hover());
                ui.painter().rect(
                    rect,
                    neoflash_ui::tokens::radius::sm(),
                    p.bg_canvas,
                    egui::Stroke::new(1.0_f32, p.border_subtle),
                    egui::StrokeKind::Inside,
                );
                let tex_size = tex.size_vec2();
                let inner = rect.shrink(2.0);
                let scale = (inner.width() / tex_size.x.max(1.0))
                    .min(inner.height() / tex_size.y.max(1.0))
                    .max(0.01);
                let draw_size = tex_size * scale;
                let draw_rect = egui::Rect::from_center_size(inner.center(), draw_size);
                ui.painter().image(
                    tex.id(),
                    draw_rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            } else {
                let empty_lbl = if draft.file_path.trim().is_empty() {
                    "No video selected"
                } else {
                    "Preview unavailable"
                };
                preview_box(ui, preview.x, preview.y, empty_lbl);
                if draft.deployment == 2
                    && validate_progressive_video_url(draft.file_path.trim()).is_ok()
                {
                    let preview_mime =
                        progressive_preview_mime(draft.file_path.trim(), &draft.codec);
                    if poll_or_start_progressive_preview_fetch(draft.file_path.trim(), preview_mime)
                    {
                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    }
                    if let Some(error) = take_progressive_preview_error(draft.file_path.trim()) {
                        self.message(error);
                    }
                }
            }
            let trim = resolve_import_video_trim(draft, cached_preview.probed_duration_sec);
            let strip_max_sec = trim.strip_max_sec;
            let cur_in = trim.in_sec.clamp(0.0, (strip_max_sec - 0.1).max(0.0));
            let cur_out = trim
                .out_sec
                .clamp((cur_in + 0.1).min(strip_max_sec), strip_max_sec);
            let (span, strip_resp) = ui.allocate_exact_size(
                egui::vec2(aside_width, TRIM_STRIP),
                egui::Sense::click_and_drag(),
            );
            tl::paint_span(ui.painter(), ui.ctx(), span, tl::SpanType::Video, false);
            let in_frac = (cur_in / strip_max_sec).clamp(0.0, 1.0) as f32;
            let out_frac = (cur_out / strip_max_sec).clamp(f64::from(in_frac), 1.0) as f32;
            let x_in = egui::lerp(span.left()..=span.right(), in_frac);
            let x_out = egui::lerp(span.left()..=span.right(), out_frac).max(x_in + 4.0);
            let active_span = egui::Rect::from_min_max(
                egui::pos2(x_in, span.top()),
                egui::pos2(x_out.min(span.right()), span.bottom()),
            );
            tl::paint_span(
                ui.painter(),
                ui.ctx(),
                active_span,
                tl::SpanType::Video,
                true,
            );
            let pal = neoflash_ui::palette(ui.ctx());
            for hx in [x_in, x_out.min(span.right())] {
                let hrect = egui::Rect::from_center_size(
                    egui::pos2(
                        hx.clamp(span.left() + 2.0, span.right() - 2.0),
                        span.center().y,
                    ),
                    egui::vec2(4.0, span.height() - 4.0),
                );
                ui.painter().rect_filled(hrect, 1.5, pal.accent_default);
            }
            let trim_drag_id = ui.id().with("import-video-trim-drag");
            if strip_resp.hovered() || strip_resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
            if (strip_resp.drag_started() || strip_resp.clicked())
                && let Some(pos) = strip_resp.interact_pointer_pos()
            {
                let pick_in = (pos.x - x_in).abs() <= (pos.x - x_out).abs();
                ui.ctx().data_mut(|d| d.insert_temp(trim_drag_id, pick_in));
            }
            if (strip_resp.dragged() || strip_resp.clicked())
                && let Some(pos) = strip_resp.interact_pointer_pos()
            {
                let pick_in = ui
                    .ctx()
                    .data(|d| d.get_temp::<bool>(trim_drag_id))
                    .unwrap_or(true);
                let frac = ((pos.x - span.left()) / span.width().max(1.0)).clamp(0.0, 1.0);
                let sec = f64::from(frac) * strip_max_sec;
                if pick_in {
                    let next_in = sec.clamp(0.0, (cur_out - 0.1).max(0.0));
                    draft.in_time = format_timecode_seconds(next_in);
                } else {
                    let next_out = sec.clamp((cur_in + 0.1).min(strip_max_sec), strip_max_sec);
                    draft.out_time = format_timecode_seconds(next_out);
                    draft.out_time_custom = true;
                }
            }
            if strip_resp.drag_stopped() {
                ui.ctx().data_mut(|d| d.remove::<bool>(trim_drag_id));
            }
            ui.horizontal(|ui| {
                let half = ((aside_width - space::s2()) / 2.0).floor();
                ui.add(
                    c::TextField::new(&mut draft.in_time, "In")
                        .prefix("In")
                        .width(half),
                );
                let out_resp = ui.add(
                    c::TextField::new(&mut draft.out_time, "Out")
                        .prefix("Out")
                        .width(half),
                );
                if out_resp.changed() {
                    draft.out_time_custom = true;
                } else if !draft.out_time_custom
                    && !ui.memory(|m| m.has_focus(c::TextField::edit_id(out_resp.id)))
                    && let Some(probed) = cached_preview.probed_duration_sec
                {
                    let formatted = format_timecode_seconds(probed);
                    if draft.out_time != formatted {
                        draft.out_time = formatted;
                    }
                }
            });
            note(ui, "Drag the in / out handles on the strip to trim.");
        });
        let prev_file_path = draft.file_path.clone();
        shell.form(ui, "import-video-form", aside_width, |ui, _| {
            form_row(ui, "File", |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(c::Button::new("Browse…")).clicked()
                        && let Some(picked) = rfd::FileDialog::new()
                            .set_title("Import video")
                            .add_filter("Video", &["mp4", "webm", "mov", "m4v", "avi", "ogv"])
                            .pick_file()
                    {
                        draft.file_path = picked.display().to_string();
                    }
                    ui.add(
                        c::TextField::new(&mut draft.file_path, "File").width(ui.available_width()),
                    );
                });
            });
            group_caption(ui, "Deployment");
            for (idx, label, hint) in [
                (
                    0usize,
                    "Embed in timeline",
                    "Frames sync with the timeline; best for short clips",
                ),
                (
                    1,
                    "Load external video",
                    "Streams with a player component; keeps the .nflash file small",
                ),
                (
                    2,
                    "Progressive download",
                    "Plays while downloading from a URL",
                ),
            ] {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    if ui
                        .add(c::Radio::new(draft.deployment == idx, label))
                        .clicked()
                    {
                        draft.deployment = idx;
                    }
                    note(ui, hint);
                });
            }
            group_caption(ui, "Embedding");
            form_row(ui, "Symbol", |ui| {
                let sym_lbl = match draft.symbol_kind {
                    SymbolKind::Graphic => "Graphic",
                    _ => "Movie clip",
                };
                c::Select::new(ui.id().with("import-video-symbol"), sym_lbl)
                    .width(metrics::field_m())
                    .show(ui, |ui| {
                        for (kind, lbl) in [
                            (SymbolKind::MovieClip, "Movie clip"),
                            (SymbolKind::Graphic, "Graphic"),
                        ] {
                            if ui
                                .add(c::MenuItem::new(lbl).checked(draft.symbol_kind == kind))
                                .clicked()
                            {
                                draft.symbol_kind = kind;
                                ui.close();
                            }
                        }
                    });
            });
            form_row(ui, "Codec", |ui| {
                let codec_lbl = draft.codec.clone();
                c::Select::new(ui.id().with("import-video-codec"), &codec_lbl)
                    .width(metrics::field_m())
                    .show(ui, |ui| {
                        for codec in ["H.264", "WebM VP9"] {
                            if ui
                                .add(c::MenuItem::new(codec).checked(draft.codec == codec))
                                .clicked()
                            {
                                draft.codec = codec.to_owned();
                                ui.close();
                            }
                        }
                    });
            });
            form_row(ui, "Placement", |ui| {
                ui.add(c::Checkbox::new(
                    &mut draft.place_on_stage,
                    "Place on stage",
                ));
            });
            form_row(ui, "", |ui| {
                ui.add(c::Checkbox::new(
                    &mut draft.expand_timeline,
                    "Expand timeline if needed",
                ));
            });
            form_row(ui, "Audio", |ui| {
                ui.add(c::Checkbox::new(&mut draft.include_audio, "Include audio"));
            });
            form_row(ui, "Frame rate", |ui| {
                ui.add(c::Checkbox::new(
                    &mut draft.match_fps,
                    "Match document frame rate",
                ));
            });
        });

        if draft.file_path != prev_file_path {
            draft.in_time = "00:00.00".to_owned();
            draft.out_time = "00:04.00".to_owned();
            draft.out_time_custom = false;
        }
        let footer_trim = resolve_import_video_trim(draft, cached_preview.probed_duration_sec);
        let dur = footer_trim.duration_sec;
        let has_path = !draft.file_path.trim().is_empty();
        let summary = if !has_path {
            "Select a video file or stream URL".to_owned()
        } else {
            let mut parts = Vec::new();
            if let Some((w, h)) = cached_preview.dims {
                parts.push(format!("{w}×{h}"));
            }
            if draft.source_fps > 0 {
                parts.push(format!(
                    "{} fps → {} fps",
                    draft.source_fps, self.project.fps
                ));
            } else {
                parts.push(format!("Target {} fps", self.project.fps));
            }
            parts.push(format!("{dur:.1} s"));
            parts.push(draft.codec.clone());
            parts.join(" · ")
        };
        shell.footer(
            ui,
            |ui| {
                footer_note(ui, &summary);
            },
            |ui| {
                do_import |= ui
                    .add_enabled(has_path, c::Button::primary("Import"))
                    .clicked();
                close_cancel |= ui.add(c::Button::new("Cancel")).clicked();
            },
        );
        (close_cancel, do_import)
    }

    pub(crate) fn import_video_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = ctx.data(|d| d.get_temp::<ImportVideoDraft>(draft_id())) else {
            return;
        };
        let p = neoflash_ui::palette(ctx);
        let mut close_cancel = false;
        let mut do_import = false;
        let kb = super::dialog_helpers::DialogKeyboardState::capture(ctx);

        // v3: one size before and after a file is probed.
        let size = import_video_dialog_size(ctx);
        let aside_width = (240.0 * size.x / metrics::DIALOG_L).round();
        let modal = egui::Modal::new(egui::Id::new("import-video"))
            .frame(c::Surface::Dialog.frame(ctx))
            .backdrop_color(p.overlay)
            .show(ctx, |ui| {
                let shell = DialogShell::single(ui, "Import video", size);
                close_cancel |= shell.close;
                let (c, imp) = self.import_video_body(ui, &shell, aside_width, &mut draft);
                close_cancel |= c;
                do_import |= imp;
            });

        if !close_cancel && !do_import {
            match kb.resolve(ctx, &modal, !draft.file_path.trim().is_empty()) {
                super::dialog_helpers::DialogKeyboardOutcome::Cancel => close_cancel = true,
                super::dialog_helpers::DialogKeyboardOutcome::Confirm => do_import = true,
                super::dialog_helpers::DialogKeyboardOutcome::None => {}
            }
        }

        ctx.data_mut(|d| d.insert_temp(draft_id(), draft));

        if close_cancel {
            self.cancel_import_video(ctx);
            return;
        }
        if do_import && let Err(err) = self.confirm_import_video(ctx) {
            self.message(err);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::Project;
    use neoflash_export::encode_deterministic_mp4_rgba_frames;
    use std::io::Write as _;
    use std::net::TcpListener;

    fn drain_http_request(socket: &std::net::TcpStream) {
        use std::io::{BufRead as _, BufReader, Read as _};
        // Consume the complete request headers (and any body) before writing or closing so
        // Windows loopback does not turn short responses into WSAECONNABORTED.
        let mut reader = BufReader::new(socket.try_clone().unwrap());
        let mut content_length = 0usize;
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                content_length = value.trim().parse().unwrap();
            }
        }
        let mut body = vec![0u8; content_length];
        reader.read_exact(&mut body).unwrap();
    }

    #[test]
    fn video_import_distinguishes_file_and_project_limits() {
        let path = std::env::temp_dir().join(format!(
            "neoflash-import-video-limit-{}.mov",
            std::process::id()
        ));
        let file = std::fs::File::create(&path).unwrap();
        let limit = neoflash_core::MAX_RESOURCE_BYTES;
        file.set_len(limit as u64 + 1).unwrap();
        let Err(VideoImportError::Limit(message)) = read_video_for_import(&path, limit) else {
            panic!("an oversized video should be rejected before decoding");
        };
        assert!(message.contains(&format!("{} MiB resource limit", limit / (1024 * 1024))));
        assert!(!message.contains("remaining project resource budget"));
        file.set_len(11).unwrap();
        let Err(VideoImportError::Limit(message)) = read_video_for_import(&path, 10) else {
            panic!("a smaller video should still respect the remaining project budget");
        };
        assert!(message.contains("10 bytes available"));
        drop(file);
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn t475_video_import_reads_exact_native_path() {
        let dir = std::env::temp_dir().join(format!(
            "neoflash-import-video-t475-native-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clip.mp4 ");
        let pixels = [255, 0, 0, 255].repeat(16);
        let bytes = encode_deterministic_mp4_rgba_frames(4, 4, 10, &[&pixels]);
        std::fs::write(&path, &bytes).unwrap();
        let ctx = egui::Context::default();
        let editor = Editor::from_project(&ctx, Project::blank());
        let mut remaining = neoflash_core::MAX_RESOURCE_TOTAL_BYTES;
        let prepared = editor
            .prepare_video_file_for_import(&path, &mut remaining)
            .expect("the native path must be preserved, including trailing whitespace");
        assert_eq!(prepared.raw_bytes, bytes);
        assert_eq!(prepared.file_name, "clip.mp4 ");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_progressive_preview_retries_after_error_is_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/transient-preview.mp4",
            listener.local_addr().unwrap()
        );
        progressive_preview_fetches().lock().unwrap().insert(
            url.clone(),
            ProgressivePreviewFetch::Failed {
                message: "first transient failure".into(),
                reported: false,
                retry_at: Instant::now() - Duration::from_millis(1),
            },
        );

        assert_eq!(
            take_progressive_preview_error(&url).as_deref(),
            Some("first transient failure")
        );
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            drain_http_request(&socket);
            socket
                .write_all(
                    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 9\r\nConnection: close\r\n\r\ntry later",
                )
                .unwrap();
            socket.flush().unwrap();
        });
        assert!(
            poll_or_start_progressive_preview_fetch(&url, "video/mp4"),
            "a surfaced transient failure whose backoff elapsed must start a retry"
        );
        server.join().unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let retry_error = loop {
            poll_or_start_progressive_preview_fetch(&url, "video/mp4");
            if let Some(error) = take_progressive_preview_error(&url) {
                break error;
            }
            assert!(
                Instant::now() < deadline,
                "retried Progressive preview did not report its result"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(retry_error.contains("503"), "{retry_error}");
        progressive_preview_fetches().lock().unwrap().remove(&url);
    }

    #[test]
    fn t274_import_video_progressive_preview_decodes_and_scrubs_frames_and_imports_span() {
        let dir = std::env::temp_dir().join(format!(
            "neoflash-import-video-t274-prog-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("media")).unwrap();

        let f0 = [255u8, 0, 0, 255].repeat(16);
        let f1 = [0u8, 255, 0, 255].repeat(16);
        let f2 = [0u8, 0, 255, 255].repeat(16);
        let f3 = [255u8, 255, 0, 255].repeat(16);
        let mp4_bytes = encode_deterministic_mp4_rgba_frames(4, 4, 10, &[&f0, &f1, &f2, &f3]);
        std::fs::write(dir.join("media/prog_preview.mp4"), &mp4_bytes).unwrap();

        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, Project::blank());
        editor.path = Some(dir.join("scene.nflash"));

        let mut draft = ImportVideoDraft {
            file_path: "https://cdn.example.com/media/prog_preview.mp4".into(),
            deployment: 2, // Progressive download
            in_time: "00:00.00".into(),
            out_time: "00:00.40".into(),
            ..ImportVideoDraft::default()
        };

        // 1. Progressive preview resolves local/staged file under project base_dir and scrubs frames
        let frame_0 = editor
            .decode_import_video_preview_frame(&draft, Some(0))
            .expect("decode progressive preview at 0ms");
        let frame_1 = editor
            .decode_import_video_preview_frame(&draft, Some(100))
            .expect("decode progressive preview at 100ms");
        let frame_2 = editor
            .decode_import_video_preview_frame(&draft, Some(200))
            .expect("decode progressive preview at 200ms");
        let frame_3 = editor
            .decode_import_video_preview_frame(&draft, Some(300))
            .expect("decode progressive preview at 300ms");
        assert_eq!(&frame_0.image.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&frame_1.image.rgba[..4], &[0, 255, 0, 255]);
        assert_eq!(&frame_2.image.rgba[..4], &[0, 0, 255, 255]);
        assert_eq!(&frame_3.image.rgba[..4], &[255, 255, 0, 255]);

        // Changing draft.in_time scrubs the default preview frame to the trimmed in-point
        draft.in_time = "00:00.20".into();
        let trimmed_preview = editor
            .decode_import_video_preview_frame(&draft, None)
            .expect("decode progressive preview at in_time 200ms");
        assert_eq!(&trimmed_preview.image.rgba[..4], &[0, 0, 255, 255]);

        // 2. Remote-only progressive preview downloads real bounded bytes off the UI thread.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let remote_addr = listener.local_addr().unwrap();
        let remote_bytes = mp4_bytes.clone();
        let remote_server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            drain_http_request(&socket);
            let response_header = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                remote_bytes.len()
            );
            socket.write_all(response_header.as_bytes()).unwrap();
            socket.write_all(&remote_bytes).unwrap();
            socket.flush().unwrap();
        });
        let remote_draft = ImportVideoDraft {
            file_path: format!("http://{remote_addr}/streams/remote_only.mp4"),
            deployment: 2,
            in_time: "00:00.00".into(),
            out_time: "00:01.00".into(),
            ..ImportVideoDraft::default()
        };
        assert!(
            editor
                .decode_import_video_preview_frame(&remote_draft, Some(0))
                .is_none(),
            "the first call must schedule rather than block on network I/O"
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let remote_0 = loop {
            if let Some(frame) = editor.decode_import_video_preview_frame(&remote_draft, Some(0)) {
                break frame;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "real Progressive preview did not finish within the test deadline"
            );
            std::thread::sleep(Duration::from_millis(10));
        };
        let remote_2 = editor
            .decode_import_video_preview_frame(&remote_draft, Some(200))
            .expect("cached Progressive preview frame at 200ms");
        remote_server.join().unwrap();
        assert_eq!(&remote_0.image.rgba[..4], &[255, 0, 0, 255]);
        assert_eq!(&remote_2.image.rgba[..4], &[0, 0, 255, 255]);

        // 3. Confirming progressive import creates a valid Progressive video span that decodes on Stage
        let ctx = egui::Context::default();
        ctx.data_mut(|d| d.insert_temp(draft_id(), draft));
        let res_id = editor
            .confirm_import_video(&ctx)
            .expect("confirm progressive video import");
        editor
            .project
            .validate()
            .expect("project validates cleanly");

        let scene =
            neoflash_core::evaluate_scene(&editor.project, &editor.project.root, 0, false, true);
        let items: Vec<_> = scene.draws.iter().map(|d| d.item.clone()).collect();
        let placements = neoflash_core::resolve_scene_video_placements(
            &editor.project,
            &editor.project.root,
            0,
            &std::collections::HashMap::new(),
            &items,
        );
        assert_eq!(placements.len(), 1);
        let placement = placements.values().next().unwrap();
        assert_eq!(placement.resource, res_id);
        assert_eq!(
            placement.source.as_ref().map(|s| s.mode),
            Some(VideoDeploymentMode::Progressive)
        );
        let (_, stage_frame) = editor
            .video_textures
            .frame_for_placement(&editor.project, Some(&dir), placement)
            .expect("native stage decodes imported progressive span");
        assert_eq!(&stage_frame.image.rgba[..4], &[0, 0, 255, 255]);

        let before_drop = editor.project.clone();
        editor
            .place_graphic_resource(&res_id, Some([200.0, 100.0]))
            .expect("drop the same Progressive video from the Library onto Stage");
        let dropped = editor.symbol().timeline.layers[editor.layer]
            .keyframes
            .iter()
            .find_map(|key| key.video.as_ref())
            .expect("the Library drop creates a video span");
        assert_eq!(dropped.resource, res_id);
        assert_eq!(dropped.deployment, VideoDeploymentMode::Progressive);
        assert_eq!(
            dropped.stream_url.as_deref(),
            Some("https://cdn.example.com/media/prog_preview.mp4")
        );
        assert_eq!(dropped.external_path, None);
        assert_eq!(dropped.start_offset_ms, 0);
        assert_eq!(dropped.end_offset_ms, None);
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, before_drop);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
