//! Optional SWF MP3 publishing. Original audio never goes through FFmpeg.
use super::*;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

impl SwfAudioEncoding {
    /// Constant bitrates representable at SWF-compatible MP3 sample rates.
    pub const BITRATES: &'static [u16] = &[
        16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
}

// libmp3lame's encoder delay (576) plus the Layer III decoder delay (528 + 1).
// The raw MP3 muxer below omits the Xing frame, so this is the initial skip
// reported by FFmpeg's libmp3lame wrapper, in output-rate samples.
const LAME_LATENCY: i16 = 1105;
const MAX_AUDIO_BYTES: usize = neoflash_core::MAX_RESOURCE_TOTAL_BYTES;
const NEED_ENCODER: &str = "SWF MP3 encoding requires FFmpeg with libmp3lame. Use the bundled helper, set NEOFLASH_FFMPEG or select Original audio.";

pub(super) fn all_transcoded(usage: &SwfSoundUsage, movie: &SwfMovieOptions) -> bool {
    (!usage.event || movie.audio_event != SwfAudioEncoding::Original)
        && (!usage.stream || movie.audio_stream != SwfAudioEncoding::Original)
}

pub(super) fn preflight(
    report: &mut FlaCompatibilityReport,
    usage: &SwfSoundUsage,
    movie: &SwfMovieOptions,
    location: &str,
    strict: bool,
) {
    for (role, encoding, used) in [
        ("Event", movie.audio_event, usage.event),
        ("Stream", movie.audio_stream, usage.stream),
    ] {
        let SwfAudioEncoding::Mp3 { kbps, stereo } = encoding else {
            continue;
        };
        if !used {
            continue;
        }
        let channels = if stereo { "stereo" } else { "mono" };
        let issue = if !SwfAudioEncoding::BITRATES.contains(&kbps) {
            Some("Choose an available MP3 constant bitrate.")
        } else if crate::video::detect_ffmpeg().is_none() {
            Some(NEED_ENCODER)
        } else if strict {
            Some(
                "Strict export does not permit lossy audio conversion. Select Original or disable strict mode.",
            )
        } else {
            None
        };
        report.push(
            "swf_sound_mp3_conversion",
            FlaCompatibilityCategory::MediaAndSound,
            if issue.is_some() {
                FlaCompatibilityStatus::Blocking
            } else {
                FlaCompatibilityStatus::Converted
            },
            location.to_owned(),
            format!(
                "{role} audio: MP3 {kbps} kbps {channels}. {}",
                issue.unwrap_or("The source resource is unchanged.")
            ),
        );
    }
}

/// Non-native MP3 rates are safe only if no placement will copy them to SWF.
pub(super) fn inspect_source(
    media_type: &str,
    raw: &[u8],
    transcode: bool,
    on_frame: impl FnMut(Mp3Frame),
) -> Result<SwfSoundInfo, String> {
    if transcode
        && (media_type.eq_ignore_ascii_case("audio/mpeg")
            || media_type.eq_ignore_ascii_case("audio/mp3"))
    {
        analyze_swf_mp3(raw, true, on_frame)
    } else {
        inspect_swf_sound_resource(media_type, raw, on_frame)
    }
}

/// FFmpeg sees a seekable input (required to remove MP3 padding). No project
/// path, script text, codec name or URL is supplied by the source document.
fn process(
    input: &[u8],
    pcm: Option<&SwfSoundInfo>,
    output: &[&str],
) -> Result<Vec<u8>, ExportError> {
    let binary =
        crate::video::detect_ffmpeg().ok_or_else(|| ExportError::Options(NEED_ENCODER.into()))?;
    let mut file = tempfile::NamedTempFile::new()
        .map_err(|e| ExportError::Options(format!("Cannot prepare SWF audio input: {e}")))?;
    file.write_all(input)
        .map_err(|e| ExportError::Options(format!("Cannot write SWF audio input: {e}")))?;
    let mut cmd = Command::new(&binary);
    crate::video::configure_media_subprocess_command(&mut cmd, &binary);
    cmd.args([
        "-nostdin",
        "-v",
        "error",
        "-xerror",
        "-protocol_whitelist",
        "file",
        "-f",
    ]);
    if let Some(info) = pcm {
        cmd.arg(if info.is_16_bit { "s16le" } else { "u8" }).args([
            "-ar",
            &info.sample_rate.to_string(),
            "-ac",
            if info.stereo { "2" } else { "1" },
        ]);
    } else {
        cmd.arg("mp3");
    }
    let mut child = cmd
        .arg("-i")
        .arg(file.path())
        .args(["-map", "0:a:0"])
        .args(output)
        .arg("pipe:1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ExportError::Options(format!("{NEED_ENCODER} {e}")))?;
    let mut bytes = vec![];
    let result = child
        .stdout
        .take()
        .expect("piped audio")
        .take(MAX_AUDIO_BYTES as u64 + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() > MAX_AUDIO_BYTES {
        let _ = child.kill();
        let _ = child.wait();
        return Err(ExportError::Options(
            "SWF audio processing failed or exceeded the 64 MiB media budget. Shorten the audio."
                .into(),
        ));
    }
    let status = child
        .wait()
        .map_err(|e| ExportError::Options(format!("Cannot finish SWF audio encoding: {e}")))?;
    if !status.success() || bytes.is_empty() {
        return Err(ExportError::Options(format!(
            "FFmpeg could not {} SWF audio ({status}). Check the source. {NEED_ENCODER}",
            if pcm.is_some() { "encode" } else { "decode" }
        )));
    }
    Ok(bytes)
}

fn decode_rate(source: &SwfSoundInfo) -> u32 {
    if swf_sound_rate_code(source.sample_rate).is_some() {
        source.sample_rate
    } else {
        44_100
    }
}

pub(super) fn decoded_mp3_bytes(source: &SwfSoundInfo) -> u64 {
    let stride = if source.stereo { 4 } else { 2 };
    (u64::from(source.sample_count) * u64::from(decode_rate(source)))
        .div_ceil(u64::from(source.sample_rate))
        * stride
}

pub(super) fn decode_mp3(
    source: &SwfSoundInfo,
    data: &[u8],
) -> Result<PreparedSwfStreamSound, ExportError> {
    if decoded_mp3_bytes(source) > MAX_AUDIO_BYTES as u64 {
        return Err(ExportError::Options("Decoded MP3 exceeds the 64 MiB SWF media budget. Shorten the sound or select Original.".into()));
    }
    let rate = decode_rate(source);
    let audio_bytes = process(
        data,
        None,
        &[
            "-ar",
            &rate.to_string(),
            "-ac",
            if source.stereo { "2" } else { "1" },
            "-f",
            "s16le",
        ],
    )?;
    let count = audio_bytes.len() / if source.stereo { 4 } else { 2 };
    let info = sound::PcmSource::plan(rate, 16, source.stereo, count as u32, 0..audio_bytes.len())
        .map_err(ExportError::Options)?;
    Ok(PreparedSwfStreamSound {
        info,
        audio_bytes,
        mp3_frames: vec![],
    })
}

/// Encode the full rendered span once. MPEG packet boundaries and channel
/// layout are checked before any SWF tag is written.
pub(super) fn encode(
    info: &SwfSoundInfo,
    pcm: &[u8],
    kbps: u16,
    stereo: bool,
) -> Result<PreparedSwfStreamSound, ExportError> {
    if !SwfAudioEncoding::BITRATES.contains(&kbps) || info.mp3 {
        return Err(ExportError::Options(format!(
            "Invalid SWF MP3 input or bitrate {kbps} kbps."
        )));
    }
    // MPEG-1 Layer III starts at 32 kbps. Lower bitrates need MPEG-2.
    let rate = if kbps < 32 { 22_050u32 } else { 44_100 };
    let stride = (1 + usize::from(info.is_16_bit)) * (1 + usize::from(info.stereo));
    let samples = ((pcm.len() / stride) as u64 * u64::from(rate) + u64::from(info.sample_rate / 2))
        / u64::from(info.sample_rate);
    let count = u32::try_from(samples.max(1))
        .map_err(|_| ExportError::Options("MP3 sample count exceeds the SWF limit.".into()))?;
    let pan = match (info.stereo, stereo) {
        (true, false) => "pan=mono|c0=0.5*c0+0.5*c1,",
        (false, true) => "pan=stereo|c0=c0|c1=c0,",
        _ => "",
    };
    // Supply enough tail for the resampler even on very short clips. Trim
    // it back at the desired output sample, before the MP3 encoder flush.
    let filter = format!("{pan}apad=pad_len=128,aresample={rate},atrim=end_sample={count}");
    let audio_bytes = process(
        pcm,
        Some(info),
        &[
            "-af",
            &filter,
            "-ar",
            &rate.to_string(),
            "-ac",
            if stereo { "2" } else { "1" },
            "-c:a",
            "libmp3lame",
            "-b:a",
            &format!("{kbps}k"),
            "-reservoir",
            "0",
            "-write_xing",
            "0",
            "-id3v2_version",
            "0",
            "-f",
            "mp3",
        ],
    )?;
    let mut mp3_frames = vec![];
    let mut encoded = analyze_swf_mp3(&audio_bytes, false, |frame| mp3_frames.push(frame))
        .map_err(|e| ExportError::Options(format!("Invalid MP3 encoder output: {e}")))?;
    if encoded.sample_rate != rate
        || encoded.stereo != stereo
        || encoded.data_start != 0
        || encoded.data_end != audio_bytes.len()
        || encoded.sample_count < count.saturating_add(LAME_LATENCY as u32)
        || mp3_frames.iter().any(|frame| frame.bitrate_kbps != kbps)
    {
        return Err(ExportError::Options(format!(
            "FFmpeg did not produce the requested {kbps} kbps SWF MP3 layout."
        )));
    }
    encoded.sample_count = count;
    encoded.seek_samples = LAME_LATENCY;
    Ok(PreparedSwfStreamSound {
        info: encoded,
        audio_bytes,
        mp3_frames,
    })
}

pub(super) fn event(
    sid: u16,
    info: &SwfSoundInfo,
    bytes: &[u8],
    encoding: SwfAudioEncoding,
) -> Result<(Vec<u8>, u64), ExportError> {
    let encoded;
    let (info, bytes) = match encoding {
        SwfAudioEncoding::Original => (info, bytes),
        SwfAudioEncoding::Mp3 { kbps, stereo } => {
            encoded = encode(info, bytes, kbps, stereo)?;
            (&encoded.info, encoded.audio_bytes.as_slice())
        }
    };
    let duration = u64::from(info.sample_count) * 44_100 / u64::from(info.sample_rate);
    Ok((
        build_define_sound_payload(sid, info, bytes),
        duration.max(1),
    ))
}
