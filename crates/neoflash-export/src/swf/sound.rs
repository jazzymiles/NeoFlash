//! PCM conversion for SWF event sounds and timeline streams. The preflight
//! plan contains only counts and sizes, never a second copy of the samples.

use super::*;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PcmSource {
    pub(super) rate: u32,
    pub(super) bits: u16,
    frames: u32,
}

impl PcmSource {
    pub(super) fn plan(
        rate: u32,
        bits: u16,
        stereo: bool,
        frames: u32,
        data: std::ops::Range<usize>,
    ) -> Result<SwfSoundInfo, String> {
        if !(1..=384_000).contains(&rate) {
            return Err(format!(
                "PCM sample rate {rate} Hz is outside 1..=384000 Hz"
            ));
        }
        // PCM which already fits SWF stays byte-identical. Use the same
        // 44.1 kHz clock as SOUNDINFO in/out points for other sample rates.
        let sample_rate = if swf_sound_rate_code(rate).is_some() {
            rate
        } else {
            44_100
        };
        let converted = rate != sample_rate || bits > 16;
        let count =
            (u64::from(frames) * u64::from(sample_rate) + u64::from(rate / 2)) / u64::from(rate);
        let sample_count = u32::try_from(count.max(1))
            .map_err(|_| "Converted PCM exceeds the SWF sample count field")?;
        let info = SwfSoundInfo {
            sound_format: 3,
            sample_rate,
            rate_code: swf_sound_rate_code(sample_rate).expect("native SWF sample rate"),
            is_16_bit: converted || bits == 16,
            stereo,
            sample_count,
            data_start: data.start,
            data_end: data.end,
            mp3: false,
            seek_samples: 0,
            conversion: converted.then_some(Self { rate, bits, frames }),
        };
        if info.converted_bytes() > neoflash_core::MAX_RESOURCE_TOTAL_BYTES as u64 {
            return Err("Converted PCM exceeds the 64 MiB SWF media budget. Shorten the sound or supply a native-rate WAV.".into());
        }
        Ok(info)
    }

    fn render(self, data: &[u8], info: &SwfSoundInfo) -> Vec<u8> {
        let channels = 1 + usize::from(info.stereo);
        let stride = usize::from(self.bits / 8) * channels;
        let mut output = Vec::with_capacity(info.converted_bytes() as usize);
        if self.rate == info.sample_rate {
            for sample in data.chunks_exact(stride / channels) {
                output.extend_from_slice(&quantize(read_pcm(sample)).to_le_bytes());
            }
            return output;
        }

        // A short windowed-sinc filter suppresses images on interpolation
        // and folds the cutoff down to the output Nyquist limit on decimation.
        // Tabulate fractional delays once. Derive each source position from
        // the absolute output index so no rounding error accumulates.
        let cutoff = (f64::from(info.sample_rate) / f64::from(self.rate)).min(1.0);
        let radius = (8.0 / cutoff).ceil() as i64;
        let filters = phase_filters(cutoff, radius);
        let rate = u64::from(info.sample_rate);
        let depth = stride / channels;
        for i in 0..info.sample_count {
            let time = u64::from(i) * u64::from(self.rate);
            let first = (time / rate) as i64 - radius + 1;
            let phase = ((time % rate) * PHASES + rate / 2) / rate;
            let mut values = [0.0; 2];
            for (tap, weight) in filters[phase as usize].iter().enumerate() {
                let frame = (first + tap as i64).clamp(0, i64::from(self.frames) - 1) as usize;
                let start = frame * stride;
                for (value, sample) in values
                    .iter_mut()
                    .zip(data[start..start + stride].chunks_exact(depth))
                {
                    *value += read_pcm(sample) * weight;
                }
            }
            for value in &values[..channels] {
                output.extend_from_slice(&quantize(*value).to_le_bytes());
            }
        }
        output
    }
}

impl SwfSoundInfo {
    pub(super) fn converted_bytes(&self) -> u64 {
        if self.conversion.is_some() {
            u64::from(self.sample_count) * if self.stereo { 4 } else { 2 }
        } else {
            0
        }
    }

    pub(super) fn audio_bytes<'a>(&self, raw: &'a [u8]) -> Cow<'a, [u8]> {
        let data = &raw[self.data_start..self.data_end];
        match self.conversion {
            None => Cow::Borrowed(data),
            Some(source) => Cow::Owned(source.render(data, self)),
        }
    }
}

const PHASES: u64 = 256;

fn phase_filters(cutoff: f64, radius: i64) -> Vec<Vec<f64>> {
    (0..=PHASES)
        .map(|phase| {
            let delay = phase as f64 / PHASES as f64;
            let mut filter = (1 - radius..=radius)
                .map(|i| {
                    let distance = std::f64::consts::PI * (i as f64 - delay);
                    let angle = distance * cutoff;
                    let sinc = if angle == 0.0 {
                        1.0
                    } else {
                        angle.sin() / angle
                    };
                    sinc * (0.5 + 0.5 * (distance / radius as f64).cos())
                })
                .collect::<Vec<_>>();
            let sum = filter.iter().sum::<f64>();
            for weight in &mut filter {
                *weight /= sum;
            }
            filter
        })
        .collect()
}

// WAV PCM is unsigned at 8 bits and signed little-endian at higher depths.
// Keep fractional bits through filtering and round once at the output.
fn read_pcm(sample: &[u8]) -> f64 {
    match sample {
        [a] => (f64::from(*a) - 128.) * 256.,
        [a, b] => f64::from(i16::from_le_bytes([*a, *b])),
        [a, b, c] => f64::from(i32::from_le_bytes([0, *a, *b, *c])) / 65536.,
        [a, b, c, d] => f64::from(i32::from_le_bytes([*a, *b, *c, *d])) / 65536.,
        _ => unreachable!("validated PCM layout"),
    }
}

fn quantize(value: f64) -> i16 {
    value
        .round()
        .clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

pub(super) fn mixes_envelope(sound: &FrameSound) -> bool {
    sound
        .envelope_points()
        .iter()
        .any(|point| point[1] != 1.0 || point[2] != 1.0)
}

/// SoundStreamBlock has no SOUNDINFO record. Apply the authored envelope
/// across the entire trimmed playback, preserving separate mono-source pans.
pub(super) fn apply_envelope(
    data: &[u8],
    info: &SwfSoundInfo,
    envelope: &[[f64; 3]],
    start: usize,
    duration: u64,
) -> Vec<u8> {
    let depth = if info.is_16_bit { 2 } else { 1 };
    let stride = depth * if info.stereo { 2 } else { 1 };
    let mut output = Vec::with_capacity(data.len() / stride * 4);
    for (i, frame) in data.chunks_exact(stride).enumerate() {
        let position = (start + i) as f64 / duration as f64;
        let (left, right) = neoflash_core::envelope_gains(envelope, position);
        let l = read_pcm(&frame[..depth]);
        let r = if info.stereo {
            read_pcm(&frame[depth..])
        } else {
            l
        };
        output.extend_from_slice(&quantize(l * left).to_le_bytes());
        output.extend_from_slice(&quantize(r * right).to_le_bytes());
    }
    output
}

#[cfg(test)]
mod tests;
