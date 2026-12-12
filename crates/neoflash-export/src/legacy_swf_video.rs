//! HTML5 companions for embedded SWF video. The SWF and its byte identity stay
//! intact, including scripts, audio, LoaderInfo.bytes and dynamic video slots.
use crate::video;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use neoflash_core::{
    MAX_RESOURCE_BYTES, MAX_RESOURCE_TOTAL_BYTES, ResourcePayload, ResourceUnit, sha256_hex,
    swf_video::{
        MAX_SWF_DECOMPRESSED_BYTES, MAX_SWF_FRAMES, SwfVideoStreamDef, VideoProxies,
        build_flv_from_video_frames, embedded_video_streams,
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_CONVERSIONS: usize = 64;

/// Deduplicate SWFs by content, including aliases in a selected assets folder.
/// Exact size estimates and subsequent publishes reuse the same immutable output.
pub fn prepare_swf_video_proxies(
    resources: &[ResourceUnit],
    local_files: &BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> BTreeMap<String, VideoProxies> {
    let mut result = BTreeMap::new();
    let mut remaining = MAX_RESOURCE_TOTAL_BYTES;
    let mut attempts = MAX_CONVERSIONS;
    let mut seen = BTreeSet::new();
    let mut accept = |path: &str, bytes: &[u8], warnings: &mut Vec<String>| {
        if !matches!(bytes.get(..3), Some(b"FWS" | b"CWS" | b"ZWS")) {
            return;
        }
        let hash = sha256_hex(bytes);
        if !seen.insert(hash.clone()) {
            return;
        }
        let mut warn = |error: String| {
            warnings.push(format!("SWF '{path}': {error}. Original movie retained."))
        };
        match cached_conversions(&hash, bytes, &mut attempts, &mut warn) {
            Ok(mut proxies) => {
                proxies.retain(|id, payload| {
                    let size = payload.decoded_len().unwrap_or_default();
                    if size > remaining {
                        warn(format!("DefineVideoStream {id} exceeds the 64 MiB total browser video conversion budget. Publish fewer local movies together"));
                        return false;
                    }
                    remaining -= size;
                    true
                });
                if !proxies.is_empty() {
                    result.insert(hash, proxies);
                }
            }
            Err(error) => warn(error),
        }
    };
    for res in resources {
        if let Ok(bytes) = res.decoded_bundle_slice() {
            accept(&res.path, bytes, warnings);
        }
    }
    for (path, encoded) in local_files {
        // Only decode candidates with the base64 signature of FWS/CWS/ZWS.
        if !matches!(
            encoded.as_bytes().get(..4),
            Some(b"RldT" | b"Q1dT" | b"WldT")
        ) {
            continue;
        }
        if encoded.len() > MAX_SWF_DECOMPRESSED_BYTES.div_ceil(3) * 4 {
            warnings.push(format!("SWF '{path}' exceeds the 64 MiB Loader limit."));
            continue;
        }
        match STANDARD.decode(encoded) {
            Ok(bytes) => accept(path, &bytes, warnings),
            Err(_) => warnings.push(format!("SWF '{path}' has invalid base64 data.")),
        }
    }
    result
}

/// Prepare one movie opened by the preview server after its mount and SHA-256
/// have been verified. Reuse the publication cache without scanning any folder.
pub fn prepare_preview_swf_video(
    bytes: &[u8],
    expected_hash: &str,
) -> Result<VideoProxies, String> {
    if bytes.len() > MAX_SWF_DECOMPRESSED_BYTES || sha256_hex(bytes) != expected_hash {
        return Err("Preview SWF has changed or exceeds the size limit".into());
    }
    let mut attempts = MAX_CONVERSIONS;
    // The preview loader reports any unsupported streams on their original tags.
    cached_conversions(expected_hash, bytes, &mut attempts, |_| {})
}

fn proxy_bytes(map: &VideoProxies) -> usize {
    map.values().filter_map(ResourcePayload::decoded_len).sum()
}

fn cached_conversions(
    hash: &str,
    bytes: &[u8],
    attempts: &mut usize,
    mut warn: impl FnMut(String),
) -> Result<VideoProxies, String> {
    // Successful conversions only. Installing a missing encoder should work
    // immediately on retry, without restarting the editor.
    static CACHE: Mutex<VecDeque<(String, VideoProxies)>> = Mutex::new(VecDeque::new());
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, found)) = cache.iter().find(|(digest, _)| digest == hash) {
        return Ok(found.clone());
    }
    let (fps, streams) = embedded_video_streams(bytes)?;
    let mut proxies = VideoProxies::new();
    let mut size = 0;
    let mut incomplete = false;
    for stream in streams.values() {
        // The WASM loader decodes ScreenVideo directly. Empty streams are
        // dynamic NetStream/attachVideo viewports with no offline frames.
        if stream.frames.is_empty() || stream.codec_id == 3 {
            continue;
        }
        if *attempts == 0 {
            warn(format!(
                "More than {MAX_CONVERSIONS} embedded video conversions requested"
            ));
            return Ok(proxies);
        }
        *attempts -= 1;
        let Some(encoder) = video::detect_ffmpeg() else {
            warn("Embedded SWF video requires FFmpeg for HTML5 playback. Install FFmpeg and republish".into());
            return Ok(proxies);
        };
        let converted = match convert(&encoder, stream, fps) {
            Ok(bytes) => bytes,
            Err(error) => {
                incomplete = true;
                warn(format!(
                    "cannot prepare DefineVideoStream {} (codec {}) for browser playback: {error}",
                    stream.stream_id, stream.codec_id
                ));
                continue;
            }
        };
        if size + converted.len() > MAX_RESOURCE_TOTAL_BYTES {
            incomplete = true;
            warn(format!(
                "DefineVideoStream {} exceeds the 64 MiB Loader resource limit",
                stream.stream_id
            ));
            continue;
        }
        size += converted.len();
        proxies.insert(stream.stream_id, ResourcePayload::from_bytes(converted));
    }
    if incomplete {
        return Ok(proxies);
    }
    let mut retained: usize = cache.iter().map(|(_, map)| proxy_bytes(map)).sum();
    while cache.len() >= 256 || retained + size > MAX_RESOURCE_TOTAL_BYTES {
        let Some((_, removed)) = cache.pop_front() else {
            break;
        };
        retained -= proxy_bytes(&removed);
    }
    cache.push_back((hash.to_owned(), proxies.clone()));
    Ok(proxies)
}

fn convert(encoder: &Path, stream: &SwfVideoStreamDef, fps: f64) -> Result<Vec<u8>, String> {
    if !matches!(stream.codec_id, 2 | 4..=7) {
        return Err("unsupported embedded video codec".into());
    }
    if stream.frames.iter().any(|(&n, bytes)| {
        u32::from(n) >= MAX_SWF_FRAMES || bytes.is_empty() || bytes.len() > 0xff_ffff - 5
    }) {
        return Err("invalid or oversized SWF VideoFrame".into());
    }
    let alpha = stream.codec_id == 5;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let input = dir.path().join("input.flv");
    let output = dir
        .path()
        .join(if alpha { "video.webm" } else { "video.mp4" });
    fs::write(&input, build_flv_from_video_frames(stream, fps)).map_err(|e| e.to_string())?;
    let mut command = Command::new(encoder);
    video::configure_media_subprocess_command(&mut command, encoder);
    // Fixed local demuxer and paths. No document paths, URLs or options are
    // forwarded. Timing comes from the SWF FIXED8 rate, not FLV autodetection.
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-xerror",
            "-max_pixels",
            "16777216",
            "-threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-f",
            "flv",
            "-i",
        ])
        .arg(&input)
        .args([
            "-map",
            "0:v:0",
            "-map_metadata",
            "-1",
            "-an",
            "-threads",
            "2",
            "-r",
        ])
        .arg(format!("{}/256", (fps * 256.0).round() as u32))
        .args(["-g", "12"]);
    if alpha {
        command.args([
            "-c:v",
            "libvpx-vp9",
            "-b:v",
            "0",
            "-crf",
            "25",
            "-pix_fmt",
            "yuva420p",
        ]);
    } else {
        command.args([
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-crf",
            "18",
            "-vf",
            "scale=ceil(iw/2)*2:ceil(ih/2)*2",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ]);
    }
    let mut process = command
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    loop {
        if let Some(status) = process.try_wait().map_err(|e| e.to_string())? {
            if !status.success() {
                let codec = if alpha { "VP9 with alpha" } else { "H.264" };
                return Err(format!(
                    "FFmpeg could not decode the video or encode {codec}"
                ));
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(120)
            || fs::metadata(&output).is_ok_and(|m| m.len() > MAX_RESOURCE_BYTES as u64)
        {
            let _ = process.kill();
            let _ = process.wait();
            return Err("conversion exceeded 120 seconds or 16 MiB".into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let data = video::read_bounded_video_file_with_limit(&output, "SWF video", MAX_RESOURCE_BYTES)?;
    if (alpha && !data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]))
        || (!alpha && data.get(4..8) != Some(b"ftyp"))
    {
        return Err("FFmpeg produced an invalid video container".into());
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn movie(codec: u8, frames: &[Vec<u8>]) -> Vec<u8> {
        fn tag(bytes: &mut Vec<u8>, code: u16, data: &[u8]) {
            bytes.extend_from_slice(&((code << 6) | 63).to_le_bytes());
            bytes.extend_from_slice(&(data.len() as u32).to_le_bytes());
            bytes.extend_from_slice(data);
        }
        let mut bytes = b"FWS\x08\0\0\0\0\0\0\x19\x02\0".to_vec();
        tag(
            &mut bytes,
            60,
            &[7, 0, frames.len() as u8, 0, 64, 0, 64, 0, 0, codec],
        );
        for (frame, data) in frames.iter().enumerate() {
            let mut payload = vec![7, 0, frame as u8, 0];
            payload.extend_from_slice(data);
            tag(&mut bytes, 61, &payload);
            tag(&mut bytes, 1, &[]);
        }
        tag(&mut bytes, 0, &[]);
        let len = bytes.len() as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        bytes
    }

    #[test]
    fn swf_video_skips_empty_and_native_streams_and_reports_bad_movies() {
        let mut warnings = Vec::new();
        let files = BTreeMap::from([
            ("dynamic.swf".into(), STANDARD.encode(movie(0, &[]))),
            (
                "native.swf".into(),
                STANDARD.encode(movie(3, &[vec![1, 2]])),
            ),
            (
                "broken.swf".into(),
                STANDARD.encode(b"CWS\x08\x11\0\0\0broken"),
            ),
            ("asset.txt".into(), STANDARD.encode(b"ordinary data")),
        ]);
        assert!(prepare_swf_video_proxies(&[], &files, &mut warnings).is_empty());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("broken.swf"));
    }

    #[test]
    fn swf_video_reuses_one_playable_conversion_for_local_and_project_aliases() {
        let Some(ffmpeg) = video::detect_ffmpeg() else {
            return;
        };
        let encoders = video::probe_ffmpeg_encoders(&ffmpeg);
        if !encoders.contains("flv") || !encoders.contains("libx264") {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let input = temp.path().join("input.rgb");
        let output = temp.path().join("clip.flv");
        let mut rgb = vec![0u8; 64 * 64 * 3];
        rgb.resize(2 * 64 * 64 * 3, 255);
        fs::write(&input, rgb).unwrap();
        let mut cmd = Command::new(&ffmpeg);
        video::configure_media_subprocess_command(&mut cmd, &ffmpeg);
        assert!(
            cmd.args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-s",
                "64x64",
                "-r",
                "25",
                "-i"
            ])
            .arg(input)
            .args(["-c:v", "flv", "-f", "flv"])
            .arg(&output)
            .status()
            .unwrap()
            .success()
        );
        let flv = fs::read(output).unwrap();
        let index = neoflash_import::index_flv_container(&flv).unwrap().unwrap();
        let packets: Vec<_> = (0..index.frame_count())
            .map(|i| index.encoded_frame(&flv, i).unwrap().to_vec())
            .collect();
        let bytes = movie(index.codec_id, &packets);
        let files = BTreeMap::from([("nested/child.swf".into(), STANDARD.encode(&bytes))]);
        let unit =
            ResourceUnit::from_bytes("swf", "child.swf", "application/x-shockwave-flash", &bytes)
                .unwrap();
        let mut warnings = Vec::new();
        let first = prepare_swf_video_proxies(&[unit], &files, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(first.len(), 1);
        let hash = sha256_hex(&bytes);
        let converted = &first[&hash][&7];
        let cached = prepare_swf_video_proxies(&[], &files, &mut warnings);
        assert!(ResourcePayload::ptr_eq(converted, &cached[&hash][&7]));
        let clip = video::decode_video_stream_bytes(
            "video.mp4",
            "video/mp4",
            converted.as_decoded_slice().unwrap(),
        )
        .unwrap();
        assert_eq!((clip.width, clip.height, clip.frames.len()), (64, 64, 2));
        assert_eq!(clip.frames[1].timestamp_ms, 40);
        assert_ne!(clip.frames[0].image.rgba, clip.frames[1].image.rgba);
        let preview = prepare_preview_swf_video(&bytes, &hash).unwrap();
        assert!(ResourcePayload::ptr_eq(converted, &preview[&7]));
        assert!(prepare_preview_swf_video(&bytes, &"0".repeat(64)).is_err());

        // The second stream cannot be converted. Its diagnostic must not
        // discard the first stream or repeat for an alias of the same movie.
        let mut multiple = bytes[..bytes.len() - 6].to_vec();
        let mut other = movie(99, &[vec![1, 2]]);
        other[19] = 8; // DefineVideoStream.character_id
        other[35] = 8; // VideoFrame.stream_id
        multiple.extend_from_slice(&other[13..]);
        let len = multiple.len() as u32;
        multiple[4..8].copy_from_slice(&len.to_le_bytes());
        let files = BTreeMap::from([
            ("a.swf".into(), STANDARD.encode(&multiple)),
            ("b.swf".into(), STANDARD.encode(&multiple)),
        ]);
        let partial = prepare_swf_video_proxies(&[], &files, &mut warnings);
        assert!(partial[&sha256_hex(&multiple)].contains_key(&7));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("DefineVideoStream 8"));
    }
}
