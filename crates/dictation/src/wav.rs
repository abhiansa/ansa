//! PCM helpers shared by the microphone backends and dictation orchestration.

/// Sample rate Ansa uses for captured speech and the local ASR model.
pub const SAMPLE_RATE: u32 = 16_000;
/// Shortest clip Ansa accepts before sending it to the recognizer.
pub const MIN_RECORDING_MS: u64 = 400;
/// Longest single dictation Ansa records, bounding memory to about 19 MB.
pub const MAX_RECORDING_MS: u64 = 10 * 60 * 1000;
pub const MAX_SAMPLES: usize = SAMPLE_RATE as usize * 60 * 10;

/// Outcome of checking a recorded clip before finalizing its transcript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipQuality {
    Ok,
    TooShort,
    Silent,
}

/// Peak and RMS of a 16-bit mono clip.
pub fn levels(samples: &[i16]) -> (u32, f64) {
    let mut peak = 0u32;
    let mut sum = 0.0f64;
    for &sample in samples {
        let value = i32::from(sample);
        let magnitude = value.unsigned_abs();
        peak = peak.max(magnitude);
        sum += f64::from(value) * f64::from(value);
    }
    let rms = if samples.is_empty() {
        0.0
    } else {
        (sum / samples.len() as f64).sqrt()
    };
    (peak, rms)
}

/// Whether a clip is worth transcribing, without looking at any audio data
/// beyond amplitude statistics.
pub fn classify_clip(samples: &[i16]) -> ClipQuality {
    let duration_ms = (samples.len() as u64 * 1000) / u64::from(SAMPLE_RATE);
    if duration_ms < MIN_RECORDING_MS {
        return ClipQuality::TooShort;
    }
    let (peak, rms) = levels(samples);
    if peak < 240 && rms < 80.0 {
        ClipQuality::Silent
    } else {
        ClipQuality::Ok
    }
}

/// Encode 16 kHz mono signed 16-bit PCM as a canonical RIFF/WAVE file.
pub fn encode_wav(samples: &[i16]) -> Vec<u8> {
    let data_len = samples.len().saturating_mul(2);
    let data_len_u32 = u32::try_from(data_len).unwrap_or(u32::MAX - 1);
    let riff_len = data_len_u32.saturating_add(36);
    let mut bytes = Vec::with_capacity(44 + data_len);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_len.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len_u32.to_le_bytes());
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

/// Stateful mono downmix and linear resampler to 16 kHz.
#[derive(Debug, Clone)]
pub struct Downsampler {
    source_rate: u32,
    phase: f64,
    last: f32,
    started: bool,
}

impl Downsampler {
    pub fn new(source_rate: u32) -> Self {
        Self {
            source_rate: source_rate.max(1),
            phase: 0.0,
            last: 0.0,
            started: false,
        }
    }

    pub fn source_rate(&self) -> u32 {
        self.source_rate
    }

    /// Convert mono float samples at the source rate into 16 kHz PCM16
    /// samples, appending them to `out`.
    pub fn push_mono(&mut self, input: &[f32], out: &mut Vec<i16>) {
        if input.is_empty() {
            return;
        }
        if self.source_rate == SAMPLE_RATE {
            out.extend(
                input
                    .iter()
                    .map(|&value| (value.clamp(-1.0, 1.0) * 32767.0).round() as i16),
            );
            return;
        }
        if !self.started {
            self.started = true;
            self.last = input[0];
        }
        let step = f64::from(self.source_rate) / f64::from(SAMPLE_RATE);
        let n = input.len();
        let at = |index: usize| -> f32 {
            if index == 0 {
                self.last
            } else {
                input[index - 1]
            }
        };
        while self.phase <= n as f64 {
            let index = self.phase.floor() as usize;
            let frac = (self.phase - index as f64) as f32;
            let value = if index >= n {
                at(n)
            } else {
                let a = at(index);
                let b = at(index + 1);
                a + (b - a) * frac
            };
            out.push((value.clamp(-1.0, 1.0) * 32767.0).round() as i16);
            self.phase += step;
        }
        self.phase -= n as f64;
        self.last = input[n - 1];
    }

    /// Average interleaved float frames down to mono before resampling.
    pub fn push_interleaved(&mut self, frames: &[f32], channels: usize, out: &mut Vec<i16>) {
        if channels <= 1 {
            self.push_mono(frames, out);
            return;
        }
        let mut mono = Vec::with_capacity(frames.len() / channels);
        for frame in frames.chunks_exact(channels) {
            let sum: f32 = frame.iter().copied().sum();
            mono.push(sum / channels as f32);
        }
        self.push_mono(&mono, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_round_trips_expected_pcm_layout() {
        let samples = [0i16, 100, -100, 32767, -32768];
        let wav = encode_wav(&samples);
        assert_eq!(&wav[..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(i16::from_le_bytes([wav[44], wav[45]]), 0);
        assert_eq!(i16::from_le_bytes([wav[46], wav[47]]), 100);
    }

    #[test]
    fn silent_and_short_clips_are_classified_without_inspecting_text() {
        assert_eq!(classify_clip(&[]), ClipQuality::TooShort);
        assert_eq!(classify_clip(&vec![0i16; 4000]), ClipQuality::TooShort);
        assert_eq!(classify_clip(&vec![0i16; 16_000]), ClipQuality::Silent);
        let mut tone = vec![0i16; 16_000];
        for (i, sample) in tone.iter_mut().enumerate() {
            *sample = ((i as f32 * 0.2).sin() * 6000.0) as i16;
        }
        assert_eq!(classify_clip(&tone), ClipQuality::Ok);
    }

    #[test]
    fn downsampler_preserves_rate_and_bounds() {
        let mut resampler = Downsampler::new(48_000);
        let mut out = Vec::new();
        let input = vec![0.25f32; 4_800];
        resampler.push_mono(&input, &mut out);
        assert!((out.len() as i64 - 1_600).abs() <= 2, "{}", out.len());
        assert!(out.iter().all(|sample| *sample > 8_000));
        let mut same = Downsampler::new(16_000);
        let mut direct = Vec::new();
        same.push_mono(&[0.0, 1.0, -1.0], &mut direct);
        assert_eq!(direct, vec![0, 32767, -32767]);
    }

    #[test]
    fn interleaved_stereo_is_averaged_to_mono() {
        let mut resampler = Downsampler::new(16_000);
        let mut out = Vec::new();
        resampler.push_interleaved(&[1.0, -1.0, 0.25, 0.25], 2, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], 0);
        assert!(out[1] > 8000);
    }
}
