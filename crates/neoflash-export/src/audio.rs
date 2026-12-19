//! Audio export and publish-time audio compression (`Export audio` DL-06, `Sound properties` DL-08,
//! `Publish settings` DL-03, and `Preferences ▸ Publish` DL-01).
//!
//! Renders timeline sound mixes (`Event`, `Start`, `Stop`, and `Stream` sync modes, trim points,
//! repeat/loop counts, and stereo volume envelopes) or individual sound layers/resources, applies
//! resampling, channel conversion, silence trimming, peak normalization (−1 dB) and fade-out, and
//! encodes to WAV (8/16/24-bit PCM or 32-bit IEEE float), MP3 (CBR 64–320 kbps), OGG (Vorbis), or
//! AAC (M4A/ADTS) or FLAC.

use crate::ExportError;
use neoflash_core::{
    Id, MAX_WAVEFORM_BUCKETS, Player, Project, ResourceUnit, SoundCommand, SoundCompression,
    SoundExportQuality, SoundExportSettings, SoundSync, WaveformPeaks, envelope_gains,
    sample_waveform_peaks,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::process::{Command, Stdio};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Output container/codec for `File ▸ Export ▸ Export audio…` (`DL-06`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioFormat {
    Wav,
    #[default]
    Mp3,
    Ogg,
    Aac,
    Flac,
}

impl AudioFormat {
    /// Extensionless paths use the CLI default. Unknown suffixes must not
    /// silently turn an intended audio file into an MP3.
    pub fn from_output_path(path: &Path) -> Result<Self, String> {
        match path.extension() {
            Some(ext) => Self::parse(&ext.to_string_lossy()),
            None => Ok(Self::default()),
        }
    }

    pub const ALL: [Self; 5] = [Self::Wav, Self::Mp3, Self::Ogg, Self::Aac, Self::Flac];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Mp3 => "MP3",
            Self::Ogg => "OGG",
            Self::Aac => "AAC",
            Self::Flac => "FLAC",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Mp3 => "mp3",
            Self::Ogg => "ogg",
            Self::Aac => "m4a",
            Self::Flac => "flac",
        }
    }

    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Wav => "audio/wav",
            Self::Mp3 => "audio/mpeg",
            Self::Ogg => "audio/ogg",
            Self::Aac => "audio/mp4",
            Self::Flac => "audio/flac",
        }
    }

    pub const fn uses_bit_depth(self) -> bool {
        matches!(self, Self::Wav | Self::Flac)
    }

    pub const fn uses_bit_rate(self) -> bool {
        !matches!(self, Self::Wav | Self::Flac)
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Wav => 0,
            Self::Mp3 => 1,
            Self::Ogg => 2,
            Self::Aac => 3,
            Self::Flac => 4,
        }
    }

    pub const fn from_index(index: usize) -> Self {
        match index {
            0 => Self::Wav,
            1 => Self::Mp3,
            2 => Self::Ogg,
            4 => Self::Flac,
            _ => Self::Aac,
        }
    }

    pub fn parse(name: &str) -> Result<Self, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "wav" | "wave" => Ok(Self::Wav),
            "mp3" => Ok(Self::Mp3),
            "ogg" | "vorbis" => Ok(Self::Ogg),
            "flac" => Ok(Self::Flac),
            "aac" | "m4a" => Ok(Self::Aac),
            other => Err(format!(
                "Unknown audio format '{other}'. Use wav, mp3, ogg, flac or aac."
            )),
        }
    }
}

/// Output sample rate for `Export audio`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSampleRate {
    Hz8000,
    Hz11025,
    Hz22050,
    #[default]
    Hz44100,
    Hz48000,
}

impl AudioSampleRate {
    pub const ALL: [Self; 5] = [
        Self::Hz8000,
        Self::Hz11025,
        Self::Hz22050,
        Self::Hz44100,
        Self::Hz48000,
    ];

    pub const fn hz(self) -> u32 {
        match self {
            Self::Hz8000 => 8000,
            Self::Hz11025 => 11025,
            Self::Hz22050 => 22050,
            Self::Hz44100 => 44100,
            Self::Hz48000 => 48000,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hz8000 => "8 kHz",
            Self::Hz11025 => "11.025 kHz",
            Self::Hz22050 => "22.05 kHz",
            Self::Hz44100 => "44.1 kHz",
            Self::Hz48000 => "48 kHz",
        }
    }
}

/// PCM sample depth for WAV export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioBitDepth {
    Bit8,
    #[default]
    Bit16,
    Bit24,
    Float32,
}

impl AudioBitDepth {
    pub const ALL: [Self; 4] = [Self::Bit8, Self::Bit16, Self::Bit24, Self::Float32];

    pub const fn bits(self) -> u16 {
        match self {
            Self::Bit8 => 8,
            Self::Bit16 => 16,
            Self::Bit24 => 24,
            Self::Float32 => 32,
        }
    }

    pub const fn bytes_per_sample(self) -> usize {
        (self.bits() as usize) / 8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Bit8 => "8-bit",
            Self::Bit16 => "16-bit",
            Self::Bit24 => "24-bit",
            Self::Float32 => "32-bit float",
        }
    }
}

/// Output channel configuration (`Mono` or `Stereo`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioChannels {
    Mono,
    #[default]
    Stereo,
}

impl AudioChannels {
    pub const ALL: [Self; 2] = [Self::Stereo, Self::Mono];

    pub const fn count(self) -> u16 {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mono => "Mono",
            Self::Stereo => "Stereo",
        }
    }
}

/// Compressed CBR bit rate (`64`–`320 kbps`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioBitRate {
    Kbps64,
    Kbps96,
    Kbps128,
    Kbps160,
    #[default]
    Kbps192,
    Kbps256,
    Kbps320,
}

impl AudioBitRate {
    pub const ALL: [Self; 7] = [
        Self::Kbps64,
        Self::Kbps96,
        Self::Kbps128,
        Self::Kbps160,
        Self::Kbps192,
        Self::Kbps256,
        Self::Kbps320,
    ];

    pub const fn kbps(self) -> u32 {
        match self {
            Self::Kbps64 => 64,
            Self::Kbps96 => 96,
            Self::Kbps128 => 128,
            Self::Kbps160 => 160,
            Self::Kbps192 => 192,
            Self::Kbps256 => 256,
            Self::Kbps320 => 320,
        }
    }

    pub const fn from_kbps(kbps: u32) -> Self {
        match kbps {
            0..=80 => Self::Kbps64,
            81..=112 => Self::Kbps96,
            113..=144 => Self::Kbps128,
            145..=176 => Self::Kbps160,
            177..=224 => Self::Kbps192,
            225..=288 => Self::Kbps256,
            _ => Self::Kbps320,
        }
    }

    pub const fn cbr_label(self) -> &'static str {
        match self {
            Self::Kbps64 => "64 kbps CBR",
            Self::Kbps96 => "96 kbps CBR",
            Self::Kbps128 => "128 kbps CBR",
            Self::Kbps160 => "160 kbps CBR",
            Self::Kbps192 => "192 kbps CBR",
            Self::Kbps256 => "256 kbps CBR",
            Self::Kbps320 => "320 kbps CBR",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Kbps64 => "64 kbps",
            Self::Kbps96 => "96 kbps",
            Self::Kbps128 => "128 kbps",
            Self::Kbps160 => "160 kbps",
            Self::Kbps192 => "192 kbps",
            Self::Kbps256 => "256 kbps",
            Self::Kbps320 => "320 kbps",
        }
    }
}

/// Which audio source `Export audio` renders.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum AudioExportSource {
    /// Mixes all timeline sound layers in the selected range.
    #[default]
    TimelineMix,
    /// Renders only a single timeline layer's frame sounds.
    Layer(Id),
    /// Renders a single Library `audio/*` resource directly.
    Resource(Id),
}

/// Timeline range for `Export audio`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AudioExportRange {
    /// All scenes in playback order.
    #[default]
    WholeMovie,
    /// Only the specified scene symbol.
    CurrentScene { scene_id: Id },
    /// Inclusive 0-based frame range `[start..=end]` in the specified scene (or flattened movie).
    Frames {
        scene_id: Option<Id>,
        start: u32,
        end: u32,
    },
}

impl AudioExportRange {
    pub fn label(&self) -> String {
        match self {
            Self::WholeMovie => "Range: whole movie".to_owned(),
            Self::CurrentScene { .. } => "Range: current scene".to_owned(),
            Self::Frames { start, end, .. } => {
                format!("Range: frames {}–{}", start + 1, end + 1)
            }
        }
    }
}

/// Configuration for `export_project_audio`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioExportOptions {
    pub format: AudioFormat,
    pub source: AudioExportSource,
    pub range: AudioExportRange,
    pub sample_rate: AudioSampleRate,
    pub bit_depth: AudioBitDepth,
    pub channels: AudioChannels,
    pub bit_rate: AudioBitRate,
    pub normalize: bool,
    pub fade_out_seconds: f64,
    pub trim_silence: bool,
}

impl Default for AudioExportOptions {
    fn default() -> Self {
        Self {
            format: AudioFormat::Mp3,
            source: AudioExportSource::TimelineMix,
            range: AudioExportRange::WholeMovie,
            sample_rate: AudioSampleRate::Hz44100,
            bit_depth: AudioBitDepth::Bit16,
            channels: AudioChannels::Stereo,
            bit_rate: AudioBitRate::Kbps192,
            normalize: true,
            fade_out_seconds: 1.0,
            trim_silence: false,
        }
    }
}

/// Summary of a completed or previewed audio export.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioExportReport {
    pub bytes: usize,
    pub duration_seconds: f64,
    pub sample_rate: u32,
    pub channels: u16,
    pub format: AudioFormat,
    pub peaks: WaveformPeaks,
    pub source_summary: String,
}

/// Project-wide publish audio policy (`PublishOptions.audio` in `Publish settings` and
/// `Preferences ▸ Publish`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioExportPolicy {
    /// Keep original embedded `ResourceUnit` audio bytes unless overridden per resource.
    #[default]
    Original,
    Mp3_64,
    Mp3_96,
    Mp3_128,
    Mp3_160,
    Mp3_192,
    Mp3_256,
    Mp3_320,
    Wav16,
    /// Strip embedded `audio/*` resources from the published package.
    Disabled,
}

impl AudioExportPolicy {
    pub const ALL: [Self; 10] = [
        Self::Original,
        Self::Mp3_64,
        Self::Mp3_96,
        Self::Mp3_128,
        Self::Mp3_160,
        Self::Mp3_192,
        Self::Mp3_256,
        Self::Mp3_320,
        Self::Wav16,
        Self::Disabled,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Mp3_64 => "MP3 64 kbps",
            Self::Mp3_96 => "MP3 96 kbps",
            Self::Mp3_128 => "MP3 128 kbps",
            Self::Mp3_160 => "MP3 160 kbps",
            Self::Mp3_192 => "MP3 192 kbps",
            Self::Mp3_256 => "MP3 256 kbps",
            Self::Mp3_320 => "MP3 320 kbps",
            Self::Wav16 => "WAV 16-bit",
            Self::Disabled => "Disabled",
        }
    }

    pub fn publish_select_label(self) -> String {
        format!("Audio: {}", self.label())
    }

    pub const fn mp3_kbps(self) -> Option<u32> {
        match self {
            Self::Mp3_64 => Some(64),
            Self::Mp3_96 => Some(96),
            Self::Mp3_128 => Some(128),
            Self::Mp3_160 => Some(160),
            Self::Mp3_192 => Some(192),
            Self::Mp3_256 => Some(256),
            Self::Mp3_320 => Some(320),
            _ => None,
        }
    }
}

/// Decoded stereo frame buffer (`[left, right]` in `-1.0..=1.0`).
#[derive(Clone, Debug)]
pub struct DecodedAudio {
    pub sample_rate: u32,
    pub channels: u16,
    pub frames: Vec<[f32; 2]>,
}

impl DecodedAudio {
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames.len() as f64 / f64::from(self.sample_rate)
        }
    }
}

/// Rendered and processed PCM ready to encode.
#[derive(Clone, Debug)]
pub struct RenderedAudioMix {
    pub sample_rate: u32,
    pub channels: AudioChannels,
    pub frames: Vec<[f32; 2]>,
    pub peaks: WaveformPeaks,
    pub source_summary: String,
}

impl RenderedAudioMix {
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.frames.len() as f64 / f64::from(self.sample_rate)
        }
    }
}

/// Result summary for `Sound properties` (`DL-08`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundExportPreview {
    pub caption: String,
    pub is_reencoded: bool,
    pub estimated_bytes: usize,
}

/// Format an audio duration in seconds (`"14.2 s"`).
pub fn format_audio_duration_label(duration_seconds: f64) -> String {
    format!("{:.1} s", duration_seconds.max(0.0))
}

/// Format an audio byte count (`"340 kB"` or `"2.5 MB"`).
pub fn format_audio_bytes_label(bytes: usize) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} kB", ((bytes as f64 / 1_000.0).round() as usize).max(1))
    }
}

/// Decode `WAV`, `MP3`, `Ogg Vorbis`, `FLAC`, or `AAC/M4A` bytes into stereo `[f32; 2]` frames.
pub fn decode_audio_bytes(bytes: &[u8]) -> Result<DecodedAudio, String> {
    if bytes.len() >= 12
        && &bytes[0..4] == b"RIFF"
        && &bytes[8..12] == b"WAVE"
        && let Ok(wav) = decode_riff_wav(bytes)
    {
        return Ok(wav);
    }
    match decode_with_symphonia(bytes) {
        Ok(dec) => Ok(dec),
        Err(sym_err) => {
            if let Some(ffmpeg) = find_ffmpeg() {
                let (_scratch, in_bin, out_wav) =
                    temp_audio_pair("dec.wav").map_err(|e| e.to_string())?;
                if fs::write(&in_bin, bytes).is_ok() {
                    const MAX_DECODED_AUDIO_WAV_BYTES: u64 = 128 * 1024 * 1024;
                    let mut cmd = Command::new(&ffmpeg);
                    configure_audio_ffmpeg_command(&mut cmd, &ffmpeg);
                    let safe_in = crate::video::ffprobe_ffmpeg::safe_media_cli_path(&in_bin);
                    let safe_out = crate::video::ffprobe_ffmpeg::safe_media_cli_path(&out_wav);
                    let spawned = cmd
                        .args([
                            "-nostdin",
                            "-y",
                            "-loglevel",
                            "error",
                            "-protocol_whitelist",
                            "file",
                            "-i",
                        ])
                        .arg(&safe_in)
                        .args(["-vn", "-f", "wav", "-c:a", "pcm_s16le", "-fs"])
                        .arg(MAX_DECODED_AUDIO_WAV_BYTES.to_string())
                        .arg(&safe_out)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn();
                    let status_ok = if let Ok(mut child) = spawned {
                        crate::video::ffprobe_ffmpeg::wait_child_with_timeout(
                            &mut child,
                            std::time::Duration::from_secs(120),
                        )
                        .is_ok_and(|s| s.success())
                    } else {
                        false
                    };
                    let wav_res = if status_ok
                        && fs::metadata(&out_wav)
                            .is_ok_and(|m| m.len() > 0 && m.len() < MAX_DECODED_AUDIO_WAV_BYTES)
                    {
                        fs::read(&out_wav)
                            .ok()
                            .and_then(|b| decode_riff_wav(&b).ok())
                    } else {
                        None
                    };
                    let _ = fs::remove_file(&in_bin);
                    let _ = fs::remove_file(&out_wav);
                    if let Some(decoded) = wav_res {
                        return Ok(decoded);
                    }
                }
            }
            Err(sym_err)
        }
    }
}

/// Decode a project `ResourceUnit` (`audio/*`).
pub fn decode_audio_resource(unit: &ResourceUnit) -> Result<DecodedAudio, String> {
    if !unit.is_audio() {
        return Err(format!(
            "Resource '{}' is not an audio resource.",
            unit.path
        ));
    }
    let bytes = unit.decoded_bytes().map_err(|e| e.to_string())?;
    decode_audio_bytes(&bytes)
}

fn decode_riff_wav(bytes: &[u8]) -> Result<DecodedAudio, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("Invalid RIFF/WAVE header".into());
    }
    let riff_end = (u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize)
        .saturating_add(8)
        .min(bytes.len());
    let mut offset = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16, u16)> = None;
    let mut data_slice: Option<&[u8]> = None;
    while offset + 8 <= riff_end {
        let tag = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let end = start.saturating_add(size);
        if end > riff_end {
            break;
        }
        if tag == b"fmt " && size >= 16 {
            let kind = u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap());
            let channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
            let rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
            let align = u16::from_le_bytes(bytes[start + 12..start + 14].try_into().unwrap());
            let bits = u16::from_le_bytes(bytes[start + 14..start + 16].try_into().unwrap());
            fmt = Some((kind, channels, rate, align, bits));
        } else if tag == b"data" {
            data_slice = Some(&bytes[start..end]);
        }
        offset = end.saturating_add(size & 1);
    }
    let (kind, channels, rate, align, bits) =
        fmt.ok_or_else(|| "WAV is missing fmt chunk".to_owned())?;
    let data = data_slice.ok_or_else(|| "WAV is missing data chunk".to_owned())?;
    if !matches!(channels, 1 | 2) || rate == 0 || align == 0 {
        return Err("Unsupported WAV channel count or sample rate".into());
    }
    let step = usize::from(align);
    let sample_bytes = usize::from(bits / 8);
    if sample_bytes == 0 || step < sample_bytes * usize::from(channels) {
        return Err("Invalid WAV block align".into());
    }
    let frame_count = data.len() / step;
    let mut frames = Vec::with_capacity(frame_count);
    for chunk in data.chunks_exact(step) {
        let read_ch = |ch: usize| -> Result<f32, String> {
            let s = &chunk[ch * sample_bytes..(ch + 1) * sample_bytes];
            match (kind, bits) {
                (1, 8) => Ok(((f32::from(s[0]) - 128.0) / 128.0).clamp(-1.0, 1.0)),
                (1, 16) => {
                    let v = i16::from_le_bytes([s[0], s[1]]);
                    Ok((f32::from(v) / 32768.0).clamp(-1.0, 1.0))
                }
                (1, 24) => {
                    let raw = (i32::from(s[0]) | (i32::from(s[1]) << 8) | (i32::from(s[2]) << 16))
                        << 8
                        >> 8;
                    Ok((raw as f32 / 8_388_608.0).clamp(-1.0, 1.0))
                }
                (1, 32) => {
                    let v = i32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                    Ok((v as f64 / 2_147_483_648.0).clamp(-1.0, 1.0) as f32)
                }
                (3, 32) => {
                    let v = f32::from_le_bytes([s[0], s[1], s[2], s[3]]);
                    Ok(if v.is_finite() {
                        v.clamp(-1.0, 1.0)
                    } else {
                        0.0
                    })
                }
                _ => Err("Unsupported WAV sample format".into()),
            }
        };
        let l = read_ch(0)?;
        let r = if channels == 2 { read_ch(1)? } else { l };
        frames.push([l, r]);
    }
    if frames.is_empty() {
        return Err("WAV contains 0 audio samples".into());
    }
    Ok(DecodedAudio {
        sample_rate: rate,
        channels,
        frames,
    })
}

fn decode_with_symphonia(bytes: &[u8]) -> Result<DecodedAudio, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    let probed = symphonia::default::get_probe()
        .format(
            &Hint::new(),
            mss,
            &FormatOptions {
                enable_gapless: true,
                ..FormatOptions::default()
            },
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported audio container: {e}"))?;
    let mut format = probed.format;
    let track = format
        .default_track()
        .ok_or_else(|| "Audio stream has no default track".to_owned())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let mut sample_rate = codec_params.sample_rate.unwrap_or(44100);
    let mut channel_count = codec_params
        .channels
        .map(|c| c.count().clamp(1, 2) as u16)
        .unwrap_or(2);
    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Unsupported audio codec: {e}"))?;

    let mut frames = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => break,
            Err(_) => break,
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        };
        let spec = *decoded.spec();
        if spec.rate > 0 {
            sample_rate = spec.rate;
        }
        let ch = spec.channels.count().max(1);
        channel_count = ch.clamp(1, 2) as u16;
        let mut buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();
        for frame in samples.chunks_exact(ch) {
            let l = frame[0].clamp(-1.0, 1.0);
            let r = if ch >= 2 {
                frame[1].clamp(-1.0, 1.0)
            } else {
                l
            };
            frames.push([l, r]);
        }
    }
    if frames.is_empty() {
        return Err("Audio stream decoded 0 samples".into());
    }
    Ok(DecodedAudio {
        sample_rate,
        channels: channel_count,
        frames,
    })
}

/// Resample stereo frames from `in_rate` to `out_rate` using linear interpolation.
pub fn resample_frames(frames: &[[f32; 2]], in_rate: u32, out_rate: u32) -> Vec<[f32; 2]> {
    if frames.is_empty() || in_rate == 0 || out_rate == 0 || in_rate == out_rate {
        return frames.to_vec();
    }
    let out_len =
        ((frames.len() as u64 * u64::from(out_rate)).div_ceil(u64::from(in_rate))).max(1) as usize;
    let ratio = f64::from(in_rate) / f64::from(out_rate);
    let last = frames.len() - 1;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src = (i as f64) * ratio;
        let idx = (src.floor() as usize).min(last);
        let next = (idx + 1).min(last);
        let frac = (src - idx as f64) as f32;
        let a = frames[idx];
        let b = frames[next];
        out.push([a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac]);
    }
    out
}

#[derive(Clone)]
struct ActiveVoice {
    resource: Id,
    stream_channel: Option<String>,
    /// Start frame in the output sample timeline.
    start_sample: usize,
    /// Offset into the trimmed clip at `start_sample`, in samples.
    initial_clip_offset: usize,
    /// Trimmed clip start sample in `DecodedAudio.frames`.
    clip_start: usize,
    /// Trimmed clip length in samples (`>= 1`).
    clip_len: usize,
    loops: u32,
    loop_forever: bool,
    envelope: Vec<[f64; 3]>,
    end_sample: Option<usize>,
}

impl ActiveVoice {
    fn total_play_samples(&self) -> Option<usize> {
        if self.loop_forever {
            None
        } else {
            Some(self.clip_len.saturating_mul(self.loops.max(1) as usize))
        }
    }

    fn is_playing_at(&self, sample_idx: usize) -> bool {
        if sample_idx < self.start_sample {
            return false;
        }
        if let Some(end) = self.end_sample
            && sample_idx >= end
        {
            return false;
        }
        let elapsed = sample_idx - self.start_sample + self.initial_clip_offset;
        if let Some(total) = self.total_play_samples() {
            elapsed < total
        } else {
            true
        }
    }

    fn sample_at(&self, sample_idx: usize, clip_frames: &[[f32; 2]]) -> Option<[f32; 2]> {
        if !self.is_playing_at(sample_idx) || self.clip_len == 0 {
            return None;
        }
        let elapsed = sample_idx - self.start_sample + self.initial_clip_offset;
        let total_for_env = self.total_play_samples().unwrap_or(self.clip_len).max(1);
        let env_pos = (elapsed as f64 / total_for_env as f64).clamp(0.0, 1.0);
        let (gain_l, gain_r) = envelope_gains(&self.envelope, env_pos);
        let within_clip = elapsed % self.clip_len;
        let frame_idx = (self.clip_start + within_clip).min(clip_frames.len().saturating_sub(1));
        let [l, r] = clip_frames[frame_idx];
        Some([
            (f64::from(l) * gain_l) as f32,
            (f64::from(r) * gain_r) as f32,
        ])
    }
}

/// Render and process the project's audio mix according to `options`.
pub fn render_project_audio_mix(
    project: &Project,
    options: &AudioExportOptions,
) -> Result<RenderedAudioMix, ExportError> {
    let out_rate = options.sample_rate.hz();
    let mut decoded_cache: HashMap<Id, Vec<[f32; 2]>> = HashMap::new();
    let mut resource_names: HashMap<Id, String> = HashMap::new();
    for unit in &project.resources {
        if unit.is_audio() || unit.is_video() {
            resource_names.insert(unit.id.clone(), short_resource_name(&unit.path));
        }
        if unit.is_audio()
            && let Ok(decoded) = decode_audio_resource(unit)
        {
            let resampled = resample_frames(&decoded.frames, decoded.sample_rate, out_rate);
            decoded_cache.insert(unit.id.clone(), resampled);
        }
    }

    let (mut mixed_frames, source_summary) = match &options.source {
        AudioExportSource::Resource(resource_id) => {
            let frames = decoded_cache.get(resource_id).cloned().ok_or_else(|| {
                ExportError::Options(format!(
                    "Audio resource '{resource_id}' was not found or could not be decoded."
                ))
            })?;
            let name = resource_names
                .get(resource_id)
                .cloned()
                .unwrap_or_else(|| resource_id.clone());
            (frames, name)
        }
        AudioExportSource::TimelineMix | AudioExportSource::Layer(_) => render_timeline_voices(
            project,
            options,
            out_rate,
            &mut decoded_cache,
            &resource_names,
        )?,
    };

    if options.channels == AudioChannels::Mono {
        for frame in &mut mixed_frames {
            let mono = 0.5 * (frame[0] + frame[1]);
            *frame = [mono, mono];
        }
    }

    if options.trim_silence {
        trim_silence_frames(&mut mixed_frames, 1e-3);
    }

    if options.normalize {
        normalize_frames_to_minus_1db(&mut mixed_frames);
    }

    if options.fade_out_seconds > 0.0 {
        apply_fade_out(&mut mixed_frames, out_rate, options.fade_out_seconds);
    }

    let peaks = compute_peaks(&mixed_frames, out_rate, options.channels);
    Ok(RenderedAudioMix {
        sample_rate: out_rate,
        channels: options.channels,
        frames: mixed_frames,
        peaks,
        source_summary,
    })
}

fn short_resource_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn render_timeline_voices(
    project: &Project,
    options: &AudioExportOptions,
    out_rate: u32,
    decoded_cache: &mut HashMap<Id, Vec<[f32; 2]>>,
    resource_names: &HashMap<Id, String>,
) -> Result<(Vec<[f32; 2]>, String), ExportError> {
    // Isolate a single selected layer strictly by resolved layer identity BEFORE scene flattening
    // so two layers sharing the same display name never cross-contaminate (`IO-76`).
    let isolated_source: Option<Project> =
        if let AudioExportSource::Layer(layer_id) = &options.source {
            let resolved_id = project
                .symbols
                .iter()
                .flat_map(|s| &s.timeline.layers)
                .find(|l| &l.id == layer_id)
                .or_else(|| {
                    project
                        .symbols
                        .iter()
                        .flat_map(|s| &s.timeline.layers)
                        .find(|l| &l.name == layer_id)
                })
                .map(|l| l.id.clone());
            let mut scoped = project.clone();
            for symbol in &mut scoped.symbols {
                for layer in &mut symbol.timeline.layers {
                    if resolved_id.as_deref() != Some(layer.id.as_str()) {
                        for key in &mut layer.keyframes {
                            key.sound = None;
                            key.video = None;
                        }
                    }
                }
            }
            Some(scoped)
        } else {
            None
        };
    let source_proj = isolated_source.as_ref().unwrap_or(project);

    let mut working = match &options.range {
        AudioExportRange::WholeMovie => {
            let (flattened, _) = neoflash_core::flatten_scenes_with_ranges(source_proj);
            flattened
        }
        AudioExportRange::CurrentScene { scene_id } => {
            let mut copy = source_proj.clone();
            copy.scenes.clear();
            if copy.symbol(scene_id).is_some() {
                copy.root = scene_id.clone();
            }
            copy
        }
        AudioExportRange::Frames { scene_id, .. } => {
            if let Some(id) = scene_id {
                let mut copy = source_proj.clone();
                copy.scenes.clear();
                if copy.symbol(id).is_some() {
                    copy.root = id.clone();
                }
                copy
            } else {
                let (flattened, _) = neoflash_core::flatten_scenes_with_ranges(source_proj);
                flattened
            }
        }
    };

    // Strip timeline/element scripts on the temporary mix copy so `Player::step` advances
    // linearly across the timeline range without pausing on interactive `stop()` actions.
    for symbol in &mut working.symbols {
        symbol.timeline.scripts.clear();
        for layer in &mut symbol.timeline.layers {
            for key in &mut layer.keyframes {
                for element in &mut key.elements {
                    element.scripts.clear();
                }
            }
        }
    }

    let root_frames = working
        .symbol(&working.root)
        .map(|s| s.timeline.frame_count.max(1))
        .unwrap_or(1);
    let (range_start_frame, range_end_frame) = match &options.range {
        AudioExportRange::WholeMovie | AudioExportRange::CurrentScene { .. } => {
            (0u32, root_frames.saturating_sub(1))
        }
        AudioExportRange::Frames { start, end, .. } => {
            let s = (*start).min(root_frames.saturating_sub(1));
            let e = (*end).max(s).min(root_frames.saturating_sub(1));
            (s, e)
        }
    };

    let fps = f64::from(working.fps.max(1));
    let mut tracker = neoflash_core::TimelineVideoTracker::new();
    let mut video_audio = crate::video_audio::VideoSoundChannels::default();
    let mut player = Player::new(&working);
    let events = (0..=range_end_frame).map(|frame| {
        if frame > 0 {
            player.tick(&working);
        }
        let mut commands = player.drain_sound_commands();
        tracker.step_with_commands(player.drain_video_commands(), (1000.0 / fps).round() as u32);
        commands.extend(video_audio.sync(tracker.channels.values(), fps));
        (frame, commands)
    });
    let (mix, used) = mix_sound_commands(
        project,
        events,
        out_rate,
        fps,
        range_start_frame..=range_end_frame,
        true,
        decoded_cache,
    )?;
    let mut summary = format_source_summary(&used, resource_names);
    if let Some(warning) = video_audio.external_audio_warning() {
        if used.is_empty() {
            return Err(ExportError::Options(warning.to_owned()));
        }
        summary.push(' ');
        summary.push_str(warning);
    }
    Ok((mix, summary))
}

/// Mix the actual commands of the chosen playback (including runtime-captured movie exports).
pub(crate) fn mix_sound_commands(
    project: &Project,
    events: impl IntoIterator<Item = (u32, Vec<SoundCommand>)>,
    out_rate: u32,
    fps: f64,
    range: std::ops::RangeInclusive<u32>,
    include_event_tails: bool,
    decoded_cache: &mut HashMap<Id, Vec<[f32; 2]>>,
) -> Result<(Vec<[f32; 2]>, Vec<Id>), ExportError> {
    let sample_at_frame = |f: u32| (f64::from(f) * f64::from(out_rate) / fps).round() as usize;
    let mut voices: Vec<ActiveVoice> = Vec::new();
    let mut used_resources = Vec::new();
    for (frame, commands) in events {
        let frame_start_sample = sample_at_frame(frame);
        for cmd in commands {
            if let SoundCommand::Play { resource, .. } | SoundCommand::StreamStart { resource, .. } =
                &cmd
                && !decoded_cache.contains_key(resource)
                && let Some(unit) = project.resource(resource)
            {
                let audio = if unit.is_video() {
                    let bytes = unit
                        .decoded_bytes()
                        .map_err(|e| ExportError::Options(e.to_string()))?;
                    crate::video_audio::embedded_soundtrack(&bytes).and_then(|track| {
                        track
                            .map(|(bytes, _)| decode_audio_bytes(&bytes))
                            .transpose()
                    })
                } else {
                    decode_audio_resource(unit).map(Some)
                }
                .map_err(|e| ExportError::Options(format!("{}: {e}", unit.path)))?;
                let frames = audio.map_or_else(Vec::new, |a| {
                    resample_frames(&a.frames, a.sample_rate, out_rate)
                });
                decoded_cache.insert(resource.clone(), frames);
            }
            match cmd {
                SoundCommand::Play {
                    resource,
                    sync,
                    loops,
                    loop_forever,
                    envelope,
                    in_point,
                    out_point,
                } => {
                    let Some(clip) = decoded_cache
                        .get(&resource)
                        .filter(|frames| !frames.is_empty())
                    else {
                        continue;
                    };
                    if sync == SoundSync::Start
                        && voices.iter().any(|v| {
                            v.resource == resource
                                && v.stream_channel.is_none()
                                && v.is_playing_at(frame_start_sample)
                        })
                    {
                        continue;
                    }
                    let (clip_start, clip_len) =
                        resolve_clip_bounds(clip.len(), out_rate, in_point, out_point);
                    if !used_resources.contains(&resource) {
                        used_resources.push(resource.clone());
                    }
                    voices.push(ActiveVoice {
                        resource,
                        stream_channel: None,
                        start_sample: frame_start_sample,
                        initial_clip_offset: 0,
                        clip_start,
                        clip_len,
                        loops: loops.max(1),
                        loop_forever,
                        envelope,
                        end_sample: None,
                    });
                }
                SoundCommand::Stop { resource } => {
                    for v in &mut voices {
                        if v.resource == resource
                            && v.stream_channel.is_none()
                            && v.end_sample.is_none()
                        {
                            v.end_sample = Some(frame_start_sample);
                        }
                    }
                }
                SoundCommand::StreamStart {
                    channel,
                    resource,
                    offset,
                    loops,
                    loop_forever,
                    envelope,
                    in_point,
                    out_point,
                } => {
                    let Some(clip) = decoded_cache
                        .get(&resource)
                        .filter(|frames| !frames.is_empty())
                    else {
                        continue;
                    };
                    for v in &mut voices {
                        if v.stream_channel.as_deref() == Some(channel.as_str())
                            && v.end_sample.is_none()
                        {
                            v.end_sample = Some(frame_start_sample);
                        }
                    }
                    let (clip_start, clip_len) =
                        resolve_clip_bounds(clip.len(), out_rate, in_point, out_point);
                    let safe_offset = if offset.is_finite() {
                        offset.max(0.0)
                    } else {
                        0.0
                    };
                    let offset_samples = (safe_offset * f64::from(out_rate)).round() as usize;
                    if !used_resources.contains(&resource) {
                        used_resources.push(resource.clone());
                    }
                    voices.push(ActiveVoice {
                        resource,
                        stream_channel: Some(channel),
                        start_sample: frame_start_sample,
                        initial_clip_offset: offset_samples,
                        clip_start,
                        clip_len,
                        loops: loops.max(1),
                        loop_forever,
                        envelope,
                        end_sample: None,
                    });
                }
                SoundCommand::StreamStop { channel } => {
                    for v in &mut voices {
                        if v.stream_channel.as_deref() == Some(channel.as_str())
                            && v.end_sample.is_none()
                        {
                            v.end_sample = Some(frame_start_sample);
                        }
                    }
                }
                SoundCommand::StopAll => {
                    for v in &mut voices {
                        if v.end_sample.is_none() {
                            v.end_sample = Some(frame_start_sample);
                        }
                    }
                }
            }
        }
    }

    let range_start_sample = sample_at_frame(*range.start());
    let timeline_end_sample = sample_at_frame(range.end().saturating_add(1));
    // Stop stream voices at the end of the timeline range; let finite Event/Start voices
    // started within the range finish naturally (bounded to 10 minutes).
    for v in &mut voices {
        if v.stream_channel.is_some() && v.end_sample.is_none() {
            v.end_sample = Some(timeline_end_sample);
        }
    }
    let max_event_end = voices
        .iter()
        .filter(|v| v.stream_channel.is_none())
        .filter_map(|v| {
            let total = v.total_play_samples()?;
            let natural = v
                .start_sample
                .saturating_add(total.saturating_sub(v.initial_clip_offset));
            Some(v.end_sample.map_or(natural, |e| e.min(natural)))
        })
        .max()
        .unwrap_or(timeline_end_sample);
    let max_allowed = if include_event_tails {
        range_start_sample + (out_rate as usize) * 600
    } else {
        timeline_end_sample
    };
    let end_sample = timeline_end_sample
        .max(if include_event_tails {
            max_event_end
        } else {
            0
        })
        .min(max_allowed)
        .max(range_start_sample + 1);

    let total_samples = end_sample - range_start_sample;
    let mut mix = vec![[0.0f32; 2]; total_samples];
    for voice in &voices {
        let Some(clip) = decoded_cache.get(&voice.resource) else {
            continue;
        };
        let v_start = voice.start_sample.max(range_start_sample);
        let v_end = voice.end_sample.unwrap_or(end_sample).min(end_sample);
        if v_start >= v_end {
            continue;
        }
        for sample_idx in v_start..v_end {
            if let Some([l, r]) = voice.sample_at(sample_idx, clip) {
                let dst = &mut mix[sample_idx - range_start_sample];
                dst[0] = (dst[0] + l).clamp(-1.0, 1.0);
                dst[1] = (dst[1] + r).clamp(-1.0, 1.0);
            }
        }
    }

    Ok((mix, used_resources))
}

fn resolve_clip_bounds(
    total_frames: usize,
    sample_rate: u32,
    in_point: Option<f64>,
    out_point: Option<f64>,
) -> (usize, usize) {
    if total_frames == 0 {
        return (0, 0);
    }
    let start = in_point
        .filter(|s| s.is_finite())
        .map(|s| (s.max(0.0) * f64::from(sample_rate)).round() as usize)
        .unwrap_or(0)
        .min(total_frames.saturating_sub(1));
    let end = out_point
        .filter(|s| s.is_finite())
        .map(|s| (s.max(0.0) * f64::from(sample_rate)).round() as usize)
        .unwrap_or(total_frames)
        .clamp(start + 1, total_frames);
    (start, (end - start).max(1))
}

fn format_source_summary(used: &[Id], names: &HashMap<Id, String>) -> String {
    if used.is_empty() {
        return "No sounds".into();
    }
    let first = names
        .get(&used[0])
        .cloned()
        .unwrap_or_else(|| used[0].clone());
    if used.len() == 1 {
        first
    } else if used.len() == 2 {
        let second = names
            .get(&used[1])
            .cloned()
            .unwrap_or_else(|| used[1].clone());
        format!("{first} + {second}")
    } else {
        format!("{first} + {} sounds", used.len() - 1)
    }
}

fn trim_silence_frames(frames: &mut Vec<[f32; 2]>, threshold: f32) {
    let first_non_silent = frames
        .iter()
        .position(|f| f[0].abs() > threshold || f[1].abs() > threshold);
    let last_non_silent = frames
        .iter()
        .rposition(|f| f[0].abs() > threshold || f[1].abs() > threshold);
    if let (Some(start), Some(end)) = (first_non_silent, last_non_silent)
        && start <= end
    {
        *frames = frames[start..=end].to_vec();
    } else if frames.len() > 64 {
        frames.truncate(64);
    }
}

fn normalize_frames_to_minus_1db(frames: &mut [[f32; 2]]) {
    // −1.0 dBFS = 10^(−1/20) ≈ 0.89125094
    const TARGET_PEAK: f32 = 0.891_250_94;
    let peak = frames
        .iter()
        .fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
    if peak > 1e-5 {
        let gain = TARGET_PEAK / peak;
        for f in frames.iter_mut() {
            f[0] = (f[0] * gain).clamp(-1.0, 1.0);
            f[1] = (f[1] * gain).clamp(-1.0, 1.0);
        }
    }
}

fn apply_fade_out(frames: &mut [[f32; 2]], sample_rate: u32, fade_seconds: f64) {
    if frames.is_empty() || sample_rate == 0 || !fade_seconds.is_finite() || fade_seconds <= 0.0 {
        return;
    }
    let fade_samples = ((fade_seconds * f64::from(sample_rate)).round() as usize)
        .min(frames.len())
        .max(1);
    let start = frames.len() - fade_samples;
    for (i, frame) in frames[start..].iter_mut().enumerate() {
        let gain = 1.0 - (i as f32 / fade_samples as f32);
        frame[0] *= gain;
        frame[1] *= gain;
    }
}

fn compute_peaks(frames: &[[f32; 2]], sample_rate: u32, channels: AudioChannels) -> WaveformPeaks {
    let ch = channels.count() as usize;
    let mut flat = Vec::with_capacity(frames.len() * ch);
    for &[l, r] in frames {
        flat.push(l);
        if ch == 2 {
            flat.push(r);
        }
    }
    if flat.is_empty() {
        flat.resize(ch, 0.0);
    }
    sample_waveform_peaks(&flat, channels.count(), sample_rate, MAX_WAVEFORM_BUCKETS).unwrap_or(
        WaveformPeaks {
            channels: channels.count(),
            sample_rate: sample_rate.max(1),
            frames: frames.len(),
            duration: frames.len() as f64 / f64::from(sample_rate.max(1)),
            left: vec![[0.0, 0.0]],
            right: if ch == 2 {
                vec![[0.0, 0.0]]
            } else {
                Vec::new()
            },
        },
    )
}

/// Estimate output byte size for the footer summary in `Export audio`.
pub fn estimate_audio_export_bytes(duration_seconds: f64, options: &AudioExportOptions) -> usize {
    let dur = if duration_seconds.is_finite() {
        duration_seconds.clamp(0.05, 86_400.0)
    } else {
        0.05
    };
    match options.format {
        AudioFormat::Wav | AudioFormat::Flac => {
            let bytes_per_sec = (options.sample_rate.hz() as usize)
                * (options.channels.count() as usize)
                * options.bit_depth.bytes_per_sample();
            44 + (dur * bytes_per_sec as f64).round() as usize
        }
        AudioFormat::Mp3 | AudioFormat::Ogg | AudioFormat::Aac => {
            let bytes_per_sec = (options.bit_rate.kbps() as f64 * 1000.0) / 8.0;
            (dur * bytes_per_sec).round().max(256.0) as usize
        }
    }
}

/// Encode `RenderedAudioMix` into the container/codec requested by `options`.
pub fn encode_rendered_audio(
    mix: &RenderedAudioMix,
    options: &AudioExportOptions,
) -> Result<Vec<u8>, ExportError> {
    match options.format {
        AudioFormat::Wav => Ok(encode_wav(
            &mix.frames,
            mix.sample_rate,
            options.channels,
            options.bit_depth,
        )),
        AudioFormat::Flac => encode_flac(mix, options.bit_depth),
        AudioFormat::Mp3 => encode_mp3(
            &mix.frames,
            mix.sample_rate,
            options.channels,
            options.bit_rate.kbps(),
            SoundExportQuality::Best,
        ),
        AudioFormat::Ogg => encode_ogg(
            &mix.frames,
            mix.sample_rate,
            options.channels,
            options.bit_rate.kbps(),
        ),
        AudioFormat::Aac => encode_aac(
            &mix.frames,
            mix.sample_rate,
            options.channels,
            options.bit_rate.kbps(),
        ),
    }
}

/// Render and encode project audio in memory, returning the encoded bytes and report.
pub fn export_project_audio_bytes(
    project: &Project,
    options: &AudioExportOptions,
) -> Result<(Vec<u8>, AudioExportReport), ExportError> {
    export_audio_container(project, options, false)
}

fn export_audio_container(
    project: &Project,
    options: &AudioExportOptions,
    adts: bool,
) -> Result<(Vec<u8>, AudioExportReport), ExportError> {
    let mix = render_project_audio_mix(project, options)?;
    let duration_seconds = mix.duration_seconds();
    let bytes = if adts {
        encode_aac_container(
            &mix.frames,
            mix.sample_rate,
            options.channels,
            options.bit_rate.kbps(),
            true,
        )?
    } else {
        encode_rendered_audio(&mix, options)?
    };
    let report = AudioExportReport {
        bytes: bytes.len(),
        duration_seconds,
        sample_rate: mix.sample_rate,
        channels: options.channels.count(),
        format: options.format,
        peaks: mix.peaks,
        source_summary: mix.source_summary,
    };
    Ok((bytes, report))
}

/// Render and write project audio atomically to `path`.
pub fn export_project_audio(
    project: &Project,
    path: &Path,
    options: &AudioExportOptions,
) -> Result<AudioExportReport, ExportError> {
    let adts = options.format == AudioFormat::Aac
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("aac"));
    let (bytes, report) = export_audio_container(project, options, adts)?;
    crate::atomic_write(path, &bytes)?;
    Ok(report)
}

/// Pure-Rust RIFF/WAVE encoder (`8-bit`, `16-bit`, `24-bit` PCM, and `32-bit float`).
pub fn encode_wav(
    frames: &[[f32; 2]],
    sample_rate: u32,
    channels: AudioChannels,
    bit_depth: AudioBitDepth,
) -> Vec<u8> {
    let ch = channels.count();
    let bits = bit_depth.bits();
    let bytes_per_sample = bit_depth.bytes_per_sample() as u16;
    let block_align = ch * bytes_per_sample;
    let byte_rate = sample_rate * u32::from(block_align);
    let frame_count = frames.len().max(1);
    let data_bytes = frame_count * usize::from(block_align);
    let padding = data_bytes % 2;
    let riff_size = (36 + data_bytes + padding) as u32;
    let format_tag: u16 = if bit_depth == AudioBitDepth::Float32 {
        3
    } else {
        1
    };

    let mut out = Vec::with_capacity(44 + data_bytes + padding);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&format_tag.to_le_bytes());
    out.extend_from_slice(&ch.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_bytes as u32).to_le_bytes());

    let fallback = [[0.0f32; 2]; 1];
    let slice = if frames.is_empty() { &fallback } else { frames };
    for &[l, r] in slice {
        let write_sample = |out: &mut Vec<u8>, s: f32| {
            let clamped = if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            match bit_depth {
                AudioBitDepth::Bit8 => {
                    let u = ((clamped * 127.0) + 128.0).round().clamp(0.0, 255.0) as u8;
                    out.push(u);
                }
                AudioBitDepth::Bit16 => {
                    let i = (clamped * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
                    out.extend_from_slice(&i.to_le_bytes());
                }
                AudioBitDepth::Bit24 => {
                    let i = (clamped * 8_388_607.0)
                        .round()
                        .clamp(-8_388_608.0, 8_388_607.0) as i32;
                    let b = i.to_le_bytes();
                    out.extend_from_slice(&[b[0], b[1], b[2]]);
                }
                AudioBitDepth::Float32 => {
                    out.extend_from_slice(&clamped.to_le_bytes());
                }
            }
        };
        write_sample(&mut out, l);
        if ch == 2 {
            write_sample(&mut out, r);
        }
    }
    if padding != 0 {
        out.push(0);
    }
    out
}

fn find_ffmpeg() -> Option<std::path::PathBuf> {
    crate::video::detect_ffmpeg()
}

fn configure_audio_ffmpeg_command(cmd: &mut Command, binary: &Path) {
    if crate::video::is_bundled_media_binary(binary)
        || std::env::var("NEOFLASH_DISABLE_SYSTEM_FFMPEG")
            .ok()
            .as_deref()
            == Some("1")
    {
        cmd.env("PATH", "");
    }
}

fn temp_audio_pair(
    ext: &str,
) -> std::io::Result<(tempfile::TempDir, std::path::PathBuf, std::path::PathBuf)> {
    let dir = tempfile::Builder::new()
        .prefix("neoflash-audio-")
        .tempdir()?;
    let input = dir.path().join("input.wav");
    let output = dir.path().join(format!("output.{ext}"));
    Ok((dir, input, output))
}

fn encode_flac(mix: &RenderedAudioMix, depth: AudioBitDepth) -> Result<Vec<u8>, ExportError> {
    if depth == AudioBitDepth::Float32 {
        return Err(ExportError::Options(
            "FLAC requires integer PCM. Choose a 16-bit or 24-bit depth.".into(),
        ));
    }
    let ffmpeg = find_ffmpeg().ok_or_else(|| {
        ExportError::Options(
            "FLAC encoding requires the bundled FFmpeg helper, NEOFLASH_FFMPEG or ffmpeg on PATH."
                .into(),
        )
    })?;
    let dir = tempfile::Builder::new()
        .prefix("neoflash-flac-")
        .tempdir()?;
    let wav = dir.path().join("mix.wav");
    let flac = dir.path().join("mix.flac");
    fs::write(
        &wav,
        encode_wav(&mix.frames, mix.sample_rate, mix.channels, depth),
    )?;
    let mut cmd = Command::new(&ffmpeg);
    crate::configure_media_subprocess_command(&mut cmd, &ffmpeg);
    let output = cmd
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(wav)
        .args(["-c:a", "flac"])
        .arg(&flac)
        .output()?;
    if !output.status.success() {
        return Err(ExportError::Options(format!(
            "FFmpeg could not encode FLAC: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(fs::read(flac)?)
}

/// Encode stereo frames to standard CBR MPEG-1/2/2.5 Layer III (`audio/mpeg`).
pub fn encode_mp3(
    frames: &[[f32; 2]],
    sample_rate: u32,
    channels: AudioChannels,
    bit_rate_kbps: u32,
    quality: SoundExportQuality,
) -> Result<Vec<u8>, ExportError> {
    let mp3_rate = nearest_mp3_sample_rate(sample_rate);
    let resampled = resample_frames(frames, sample_rate, mp3_rate);
    if let Some(ffmpeg) = find_ffmpeg() {
        let (_scratch, in_wav, out_mp3) = temp_audio_pair("mp3")?;
        let wav_bytes = encode_wav(&resampled, mp3_rate, channels, AudioBitDepth::Bit16);
        if fs::write(&in_wav, &wav_bytes).is_ok() {
            let q_level = match quality {
                SoundExportQuality::Best => "0",
                SoundExportQuality::Medium => "5",
                SoundExportQuality::Fast => "9",
            };
            let mut cmd = Command::new(&ffmpeg);
            configure_audio_ffmpeg_command(&mut cmd, &ffmpeg);
            let status = cmd
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-i",
                    in_wav.to_str().unwrap_or_default(),
                    "-vn",
                    "-c:a",
                    "libmp3lame",
                    "-b:a",
                    &format!("{}k", bit_rate_kbps.clamp(64, 320)),
                    "-compression_level",
                    q_level,
                    "-ar",
                    &mp3_rate.to_string(),
                    "-ac",
                    &channels.count().to_string(),
                    "-write_xing",
                    "0",
                    "-id3v2_version",
                    "0",
                    out_mp3.to_str().unwrap_or_default(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let result = if status.is_ok_and(|s| s.success()) {
                fs::read(&out_mp3).ok()
            } else {
                None
            };
            let _ = fs::remove_file(&in_wav);
            let _ = fs::remove_file(&out_mp3);
            if let Some(bytes) = result
                && !bytes.is_empty()
            {
                return Ok(bytes);
            }
        }
    }
    Err(ExportError::Options(
        "MP3 encoding requires FFmpeg with libmp3lame (set NEOFLASH_FFMPEG or install ffmpeg)."
            .into(),
    ))
}

fn nearest_mp3_sample_rate(rate: u32) -> u32 {
    match rate {
        0..=9500 => 8000,
        9501..=13500 => 11025,
        13501..=19000 => 16000,
        19001..=23000 => 22050,
        23001..=28000 => 24000,
        28001..=38000 => 32000,
        38001..=46000 => 44100,
        _ => 48000,
    }
}

/// Encode stereo frames to Ogg Vorbis (`.ogg`).
pub fn encode_ogg(
    frames: &[[f32; 2]],
    sample_rate: u32,
    channels: AudioChannels,
    bit_rate_kbps: u32,
) -> Result<Vec<u8>, ExportError> {
    if let Some(ffmpeg) = find_ffmpeg() {
        let vorbis_q = match bit_rate_kbps {
            0..=72 => "1",
            73..=104 => "2",
            105..=144 => "4",
            145..=176 => "5",
            177..=224 => "6",
            225..=288 => "8",
            _ => "10",
        };
        let (_scratch, in_wav, out_ogg) = temp_audio_pair("ogg")?;
        let wav_bytes = encode_wav(frames, sample_rate, channels, AudioBitDepth::Bit16);
        if fs::write(&in_wav, &wav_bytes).is_ok() {
            let mut cmd = Command::new(&ffmpeg);
            configure_audio_ffmpeg_command(&mut cmd, &ffmpeg);
            let status = cmd
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-i",
                    in_wav.to_str().unwrap_or_default(),
                    "-vn",
                    "-c:a",
                    "libvorbis",
                    "-qscale:a",
                    vorbis_q,
                    "-ar",
                    &sample_rate.to_string(),
                    "-ac",
                    &channels.count().to_string(),
                    out_ogg.to_str().unwrap_or_default(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let result = if status.is_ok_and(|s| s.success()) {
                fs::read(&out_ogg).ok()
            } else {
                None
            };
            let _ = fs::remove_file(&out_ogg);
            if let Some(bytes) = result
                && bytes.starts_with(b"OggS")
            {
                let _ = fs::remove_file(&in_wav);
                return Ok(bytes);
            }
            let _ = fs::remove_file(&in_wav);
        }

        // Fallback to FFmpeg's built-in Vorbis encoder (`-c:a vorbis -strict -2`), which requires
        // stereo (`-ac 2`) and is compiled into bundled macOS/Windows/Linux helpers without external libvorbis (`IO-75`).
        let (_scratch, in_wav2, out_ogg2) = temp_audio_pair("ogg")?;
        let stereo_frames: std::borrow::Cow<'_, [[f32; 2]]> = if channels == AudioChannels::Mono {
            std::borrow::Cow::Owned(
                frames
                    .iter()
                    .map(|&[l, r]| {
                        let m = 0.5 * (l + r);
                        [m, m]
                    })
                    .collect(),
            )
        } else {
            std::borrow::Cow::Borrowed(frames)
        };
        let wav_stereo = encode_wav(
            &stereo_frames,
            sample_rate,
            AudioChannels::Stereo,
            AudioBitDepth::Bit16,
        );
        if fs::write(&in_wav2, &wav_stereo).is_ok() {
            let mut cmd = Command::new(&ffmpeg);
            configure_audio_ffmpeg_command(&mut cmd, &ffmpeg);
            let status = cmd
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-i",
                    in_wav2.to_str().unwrap_or_default(),
                    "-vn",
                    "-c:a",
                    "vorbis",
                    "-strict",
                    "-2",
                    "-qscale:a",
                    vorbis_q,
                    "-ar",
                    &sample_rate.to_string(),
                    "-ac",
                    "2",
                    out_ogg2.to_str().unwrap_or_default(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let result = if status.is_ok_and(|s| s.success()) {
                fs::read(&out_ogg2).ok()
            } else {
                None
            };
            let _ = fs::remove_file(&in_wav2);
            let _ = fs::remove_file(&out_ogg2);
            if let Some(bytes) = result
                && bytes.starts_with(b"OggS")
            {
                return Ok(bytes);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let (_scratch, in_wav, out_ogg) = temp_audio_pair("ogg")?;
        let wav_bytes = encode_wav(frames, sample_rate, channels, AudioBitDepth::Bit16);
        if fs::write(&in_wav, &wav_bytes).is_ok() {
            let status = Command::new("/usr/bin/afconvert")
                .args([
                    "-f",
                    "Oggf",
                    "-d",
                    "vorb",
                    "-b",
                    &(bit_rate_kbps.clamp(64, 320) * 1000).to_string(),
                    in_wav.to_str().unwrap_or_default(),
                    out_ogg.to_str().unwrap_or_default(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let result = if status.is_ok_and(|s| s.success()) {
                fs::read(&out_ogg).ok()
            } else {
                None
            };
            let _ = fs::remove_file(&in_wav);
            let _ = fs::remove_file(&out_ogg);
            if let Some(bytes) = result
                && bytes.starts_with(b"OggS")
            {
                return Ok(bytes);
            }
        }
    }
    Err(ExportError::Options(
        "Ogg Vorbis encoding requires FFmpeg with libvorbis or native vorbis support (set NEOFLASH_FFMPEG or install ffmpeg)."
            .into(),
    ))
}

/// Encode stereo frames to AAC (`.m4a` MPEG-4 AAC-LC).
pub fn encode_aac(
    frames: &[[f32; 2]],
    sample_rate: u32,
    channels: AudioChannels,
    bit_rate_kbps: u32,
) -> Result<Vec<u8>, ExportError> {
    encode_aac_container(frames, sample_rate, channels, bit_rate_kbps, false)
}

fn encode_aac_container(
    frames: &[[f32; 2]],
    sample_rate: u32,
    channels: AudioChannels,
    bit_rate_kbps: u32,
    adts: bool,
) -> Result<Vec<u8>, ExportError> {
    let extension = if adts { "aac" } else { "m4a" };
    let wav_bytes = encode_wav(frames, sample_rate, channels, AudioBitDepth::Bit16);
    if let Some(ffmpeg) = find_ffmpeg() {
        let (_scratch, in_wav, out_m4a) = temp_audio_pair(extension)?;
        if fs::write(&in_wav, &wav_bytes).is_ok() {
            let mut cmd = Command::new(&ffmpeg);
            configure_audio_ffmpeg_command(&mut cmd, &ffmpeg);
            let status = cmd
                .args([
                    "-y",
                    "-loglevel",
                    "error",
                    "-i",
                    in_wav.to_str().unwrap_or_default(),
                    "-vn",
                    "-c:a",
                    "aac",
                    "-b:a",
                    &format!("{}k", bit_rate_kbps.clamp(64, 320)),
                    "-ar",
                    &sample_rate.to_string(),
                    "-ac",
                    &channels.count().to_string(),
                    out_m4a.to_str().unwrap_or_default(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let result = if status.is_ok_and(|s| s.success()) {
                fs::read(&out_m4a).ok()
            } else {
                None
            };
            let _ = fs::remove_file(&in_wav);
            let _ = fs::remove_file(&out_m4a);
            if let Some(bytes) = result
                && !bytes.is_empty()
            {
                return Ok(bytes);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        let (_scratch, in_wav, out_m4a) = temp_audio_pair(extension)?;
        if fs::write(&in_wav, &wav_bytes).is_ok() {
            let in_str = in_wav.to_str().unwrap_or_default();
            let out_str = out_m4a.to_str().unwrap_or_default();
            let target_bps = (bit_rate_kbps.clamp(64, 320) * 1000).to_string();
            let run_afconvert = |with_bitrate: bool| {
                let mut cmd = Command::new("/usr/bin/afconvert");
                cmd.args(["-f", if adts { "adts" } else { "m4af" }, "-d", "aac"]);
                if with_bitrate {
                    cmd.args(["-b", &target_bps]);
                }
                cmd.args([in_str, out_str])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            };
            // AudioToolbox rejects high target bitrates (e.g. 128 kbps) on low-rate mono inputs;
            // fall back to afconvert's highest valid rate for the stream layout when `-b` fails.
            let ok = run_afconvert(true) || {
                let _ = fs::remove_file(&out_m4a);
                run_afconvert(false)
            };
            let result = if ok { fs::read(&out_m4a).ok() } else { None };
            let _ = fs::remove_file(&in_wav);
            let _ = fs::remove_file(&out_m4a);
            if let Some(bytes) = result
                && !bytes.is_empty()
            {
                return Ok(bytes);
            }
        }
    }
    Err(ExportError::Options(
        "AAC encoding requires FFmpeg with AAC support or macOS afconvert.".into(),
    ))
}

/// Resolve the effective export settings for a single `ResourceUnit` given its per-resource
/// `audio_export` and the project-wide `PublishOptions.audio` policy.
fn resolve_effective_settings(
    unit: &ResourceUnit,
    publish_policy: AudioExportPolicy,
) -> Option<(SoundCompression, u32, SoundExportQuality, bool)> {
    let explicit = unit.audio_export;
    let mono = explicit.is_some_and(|e| e.convert_to_mono);
    let quality = explicit.map_or(SoundExportQuality::Best, |e| e.quality);
    if let Some(exp) = explicit {
        match exp.compression {
            SoundCompression::Original => {
                return Some((SoundCompression::Original, exp.bit_rate_kbps, quality, mono));
            }
            SoundCompression::Mp3 => {
                return Some((SoundCompression::Mp3, exp.bit_rate_kbps, quality, mono));
            }
            SoundCompression::Wav => {
                return Some((SoundCompression::Wav, exp.bit_rate_kbps, quality, mono));
            }
            SoundCompression::Default => {}
        }
    }
    match publish_policy {
        AudioExportPolicy::Disabled => None,
        AudioExportPolicy::Original => Some((
            SoundCompression::Original,
            explicit.map_or(128, |e| e.bit_rate_kbps),
            quality,
            mono,
        )),
        AudioExportPolicy::Wav16 => Some((
            SoundCompression::Wav,
            explicit.map_or(128, |e| e.bit_rate_kbps),
            quality,
            mono,
        )),
        policy => {
            let kbps = policy.mp3_kbps().unwrap_or(128);
            Some((SoundCompression::Mp3, kbps, quality, mono))
        }
    }
}

/// Transcode a single `audio/*` `ResourceUnit` according to explicit `SoundExportSettings` and
/// the fallback `publish_policy`.
pub fn transcode_unit_with_settings(
    unit: &ResourceUnit,
    settings: Option<SoundExportSettings>,
    publish_policy: AudioExportPolicy,
) -> Result<Option<ResourceUnit>, ExportError> {
    if !unit.is_audio() {
        return Ok(Some(unit.clone()));
    }
    let mut temp_unit = unit.clone();
    temp_unit.audio_export = settings;
    let Some((compression, kbps, quality, convert_to_mono)) =
        resolve_effective_settings(&temp_unit, publish_policy)
    else {
        return Ok(None);
    };
    if compression == SoundCompression::Original && !convert_to_mono {
        let mut kept = unit.clone();
        kept.audio_export = None;
        return Ok(Some(kept));
    }
    let is_mp3_mime = unit.media_type.eq_ignore_ascii_case("audio/mpeg")
        || unit.media_type.eq_ignore_ascii_case("audio/mp3");
    if compression == SoundCompression::Mp3 && !convert_to_mono && settings.is_none() && is_mp3_mime
    {
        let mut kept = unit.clone();
        kept.audio_export = None;
        return Ok(Some(kept));
    }

    let decoded = match decode_audio_resource(unit) {
        Ok(d) => d,
        Err(_) => {
            // Preserve undecodable custom payloads rather than failing whole-project publish.
            let mut kept = unit.clone();
            kept.audio_export = None;
            return Ok(Some(kept));
        }
    };
    let target_channels = if convert_to_mono || decoded.channels == 1 {
        AudioChannels::Mono
    } else {
        AudioChannels::Stereo
    };
    let mut frames = decoded.frames;
    if target_channels == AudioChannels::Mono {
        for f in &mut frames {
            let m = 0.5 * (f[0] + f[1]);
            *f = [m, m];
        }
    }

    let (new_media_type, new_bytes) = match compression {
        SoundCompression::Wav => (
            "audio/wav",
            encode_wav(
                &frames,
                decoded.sample_rate,
                target_channels,
                AudioBitDepth::Bit16,
            ),
        ),
        SoundCompression::Mp3 => (
            "audio/mpeg",
            encode_mp3(&frames, decoded.sample_rate, target_channels, kbps, quality)?,
        ),
        SoundCompression::Original | SoundCompression::Default => {
            if is_mp3_mime {
                (
                    "audio/mpeg",
                    encode_mp3(&frames, decoded.sample_rate, target_channels, kbps, quality)?,
                )
            } else {
                (
                    "audio/wav",
                    encode_wav(
                        &frames,
                        decoded.sample_rate,
                        target_channels,
                        AudioBitDepth::Bit16,
                    ),
                )
            }
        }
    };

    let transcoded = ResourceUnit::from_bytes(
        unit.id.clone(),
        unit.path.clone(),
        new_media_type,
        &new_bytes,
    )
    .map_err(|e| ExportError::InvalidProject(e.to_string()))?;
    Ok(Some(transcoded))
}

/// Apply per-resource `audio_export` settings and the project-wide `PublishOptions.audio` policy
/// to a published `Project` copy.
pub fn apply_audio_policy(
    project: &mut Project,
    policy: AudioExportPolicy,
) -> Result<(), ExportError> {
    let any_work = policy != AudioExportPolicy::Original
        || project
            .resources
            .iter()
            .any(|r| r.is_audio() && r.audio_export.is_some());
    if !any_work {
        return Ok(());
    }
    let mut updated = Vec::with_capacity(project.resources.len());
    for unit in &project.resources {
        if !unit.is_audio() {
            updated.push(unit.clone());
            continue;
        }
        if let Some(transcoded) = transcode_unit_with_settings(unit, unit.audio_export, policy)? {
            updated.push(transcoded);
        }
    }
    project.resources = updated;
    if policy == AudioExportPolicy::Disabled {
        for symbol in &mut project.symbols {
            for layer in &mut symbol.timeline.layers {
                for key in &mut layer.keyframes {
                    key.sound = None;
                }
            }
        }
    }
    Ok(())
}

/// Compute the live `"Result: ..."` preview line for `Sound properties` (`DL-08`).
pub fn preview_sound_export_result(
    unit: &ResourceUnit,
    settings: &SoundExportSettings,
    publish_policy: AudioExportPolicy,
) -> SoundExportPreview {
    let original_bytes = unit.byte_len().max(1);
    let mut temp = unit.clone();
    temp.audio_export = Some(*settings);
    let Some((compression, kbps, _quality, convert_to_mono)) =
        resolve_effective_settings(&temp, publish_policy)
    else {
        return SoundExportPreview {
            caption: "Result: Audio disabled in Publish settings".into(),
            is_reencoded: false,
            estimated_bytes: 0,
        };
    };

    if compression == SoundCompression::Original && !convert_to_mono {
        return SoundExportPreview {
            caption: "Source audio bytes are published without re-encoding".into(),
            is_reencoded: false,
            estimated_bytes: original_bytes,
        };
    }

    let Ok(decoded) = decode_audio_resource(unit) else {
        return SoundExportPreview {
            caption: "Source audio bytes are published without re-encoding".into(),
            is_reencoded: false,
            estimated_bytes: original_bytes,
        };
    };

    let dur = decoded.duration_seconds().max(0.05);
    let out_ch = if convert_to_mono || decoded.channels == 1 {
        1usize
    } else {
        2usize
    };
    let ch_word = if out_ch == 1 { "mono" } else { "stereo" };

    let (est_bytes, mode_desc) = match compression {
        SoundCompression::Wav => {
            let b = 44
                + (dur * f64::from(decoded.sample_rate) * (out_ch as f64) * 2.0).round() as usize;
            (b, format!("16-bit PCM {ch_word}"))
        }
        SoundCompression::Mp3 | SoundCompression::Default | SoundCompression::Original => {
            let b = ((dur * (f64::from(kbps) * 1000.0 / 8.0)).round() as usize).max(128);
            (b, format!("{kbps} kbps {ch_word}"))
        }
    };
    let size_text = if est_bytes >= 1_000_000 {
        format!("{:.1} MB", est_bytes as f64 / 1_000_000.0)
    } else {
        format!("{:.1} kB", est_bytes as f64 / 1_000.0)
    };
    let pct = ((est_bytes as f64 / original_bytes as f64) * 100.0)
        .round()
        .max(1.0) as usize;
    SoundExportPreview {
        caption: format!("Result: {mode_desc}, {size_text} — {pct} % of original"),
        is_reencoded: true,
        estimated_bytes: est_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::FrameSound;

    fn sine_wav(sample_rate: u32, samples: usize, stereo: bool) -> Vec<u8> {
        let mut frames = Vec::with_capacity(samples);
        for i in 0..samples {
            let t = i as f32 / sample_rate as f32;
            let l = (t * 440.0 * std::f32::consts::TAU).sin() * 0.5;
            let r = if stereo {
                (t * 660.0 * std::f32::consts::TAU).sin() * 0.4
            } else {
                l
            };
            frames.push([l, r]);
        }
        encode_wav(
            &frames,
            sample_rate,
            if stereo {
                AudioChannels::Stereo
            } else {
                AudioChannels::Mono
            },
            AudioBitDepth::Bit16,
        )
    }

    #[test]
    fn wav_bit_depths_roundtrip_and_dsp_pipeline_processes_samples() {
        let raw = sine_wav(44100, 4410, true);
        let decoded = decode_audio_bytes(&raw).unwrap();
        assert_eq!(decoded.sample_rate, 44100);
        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.frames.len(), 4410);

        for depth in AudioBitDepth::ALL {
            let encoded = encode_wav(&decoded.frames, 44100, AudioChannels::Stereo, depth);
            let roundtrip = decode_audio_bytes(&encoded).unwrap();
            assert_eq!(roundtrip.frames.len(), 4410);
            assert_eq!(roundtrip.channels, 2);
        }

        // Test normalize (-1 dB ≈ 0.89125) and fade out
        let mut frames = decoded.frames.clone();
        normalize_frames_to_minus_1db(&mut frames);
        let peak = frames
            .iter()
            .fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
        assert!((peak - 0.891_25).abs() < 0.01, "peak was {peak}");
        apply_fade_out(&mut frames, 44100, 0.05);
        assert!(frames.last().unwrap()[0].abs() < 0.01);
    }

    #[test]
    fn export_project_audio_supports_wav_mp3_ogg_aac_and_timeline_mix() {
        let mut project = Project::blank();
        let wav_bytes = sine_wav(22050, 5512, true);
        project.resources.push(
            ResourceUnit::from_bytes("sfx", "audio/sfx.wav", "audio/wav", &wav_bytes).unwrap(),
        );
        project.symbols[0].timeline.frame_count = 6;
        project.symbols[0].timeline.layers[0].keyframes[0].sound = Some(FrameSound::new("sfx"));
        project.format_version = 6;
        project.validate().unwrap();

        for format in AudioFormat::ALL {
            let needs_ffmpeg = matches!(
                format,
                AudioFormat::Flac | AudioFormat::Mp3 | AudioFormat::Ogg
            ) || (!cfg!(target_os = "macos") && format == AudioFormat::Aac);
            if needs_ffmpeg && find_ffmpeg().is_none() {
                continue;
            }
            let options = AudioExportOptions {
                format,
                sample_rate: AudioSampleRate::Hz44100,
                bit_depth: AudioBitDepth::Bit16,
                channels: AudioChannels::Stereo,
                bit_rate: AudioBitRate::Kbps128,
                normalize: true,
                fade_out_seconds: 0.1,
                trim_silence: false,
                ..AudioExportOptions::default()
            };
            let (bytes, report) = export_project_audio_bytes(&project, &options).unwrap();
            assert!(!bytes.is_empty(), "{format:?} produced empty output");
            assert_eq!(report.bytes, bytes.len());
            assert!(report.duration_seconds > 0.2);
            assert_eq!(report.source_summary, "sfx.wav");
            match format {
                AudioFormat::Wav => {
                    assert!(bytes.starts_with(b"RIFF"));
                    let dec = decode_audio_bytes(&bytes).unwrap();
                    assert_eq!(dec.sample_rate, 44100);
                }
                AudioFormat::Mp3 => {
                    let dec = decode_audio_bytes(&bytes).unwrap();
                    assert_eq!(dec.sample_rate, 44100);
                    let rms = (dec.frames.iter().map(|f| f[0] * f[0]).sum::<f32>()
                        / dec.frames.len().max(1) as f32)
                        .sqrt();
                    assert!(rms > 0.05, "MP3 output must be audible, got rms={rms}");
                }
                AudioFormat::Flac => assert!(bytes.starts_with(b"fLaC")),
                AudioFormat::Ogg => {
                    assert!(bytes.starts_with(b"OggS"));
                    let dec = decode_audio_bytes(&bytes).unwrap();
                    let rms = (dec.frames.iter().map(|f| f[0] * f[0]).sum::<f32>()
                        / dec.frames.len().max(1) as f32)
                        .sqrt();
                    assert!(rms > 0.05, "Ogg output must be audible, got rms={rms}");
                }
                AudioFormat::Aac => {
                    assert!(bytes.len() > 32 && &bytes[4..8] == b"ftyp");
                }
            }
        }
    }

    #[test]
    fn publish_audio_policy_and_per_resource_export_settings_transcode_cleanly() {
        let mut project = Project::blank();
        let wav_bytes = sine_wav(44100, 22050, true);
        let mut unit =
            ResourceUnit::from_bytes("music", "audio/music.wav", "audio/wav", &wav_bytes).unwrap();
        unit.audio_export = Some(SoundExportSettings {
            compression: SoundCompression::Mp3,
            bit_rate_kbps: 128,
            quality: SoundExportQuality::Best,
            convert_to_mono: true,
        });
        project.resources.push(unit);
        project.format_version = 9;
        project.validate().unwrap();

        let preview = preview_sound_export_result(
            &project.resources[0],
            project.resources[0].audio_export.as_ref().unwrap(),
            AudioExportPolicy::Original,
        );
        assert!(preview.is_reencoded);
        assert!(preview.caption.contains("Result: 128 kbps mono"));

        let mut published = project.clone();
        if find_ffmpeg().is_none() {
            assert!(apply_audio_policy(&mut published, AudioExportPolicy::Original).is_err());
            return;
        }
        apply_audio_policy(&mut published, AudioExportPolicy::Original).unwrap();
        assert_eq!(published.resources[0].media_type, "audio/mpeg");
        assert!(published.resources[0].byte_len() < wav_bytes.len());
        let decoded = decode_audio_resource(&published.resources[0]).unwrap();
        assert_eq!(decoded.channels, 1);
    }
}
