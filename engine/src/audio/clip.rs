use std::io;
use std::path::Path;

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};

pub fn is_wav(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
}

/// Interleaved floating-point PCM audio clip in `[-1.0, 1.0]`.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioClip {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl AudioClip {
    pub fn from_mono(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            channels: 1,
            samples,
        }
    }

    pub fn frame_count(&self) -> usize {
        let ch = usize::from(self.channels.max(1));
        self.samples.len() / ch
    }

    pub fn is_empty(&self) -> bool {
        self.frame_count() == 0
    }

    pub fn duration_secs(&self) -> f64 {
        self.frame_count() as f64 / f64::from(self.sample_rate.max(1))
    }

    /// Mixes all channels down to mono `f32` samples.
    pub fn mono_samples(&self) -> Vec<f32> {
        let ch = usize::from(self.channels.max(1));
        if ch == 1 {
            return self.samples.clone();
        }
        let inv = 1.0 / ch as f32;
        self.samples
            .chunks_exact(ch)
            .map(|frame| frame.iter().copied().sum::<f32>() * inv)
            .collect()
    }

    pub fn peak(&self) -> f32 {
        self.samples
            .iter()
            .fold(0.0_f32, |acc, &s| acc.max(s.abs()))
    }

    pub fn remove_dc_offset(&mut self) {
        let ch = usize::from(self.channels.max(1));
        let frames = self.frame_count();
        if frames == 0 {
            return;
        }
        for c in 0..ch {
            let mut sum = 0.0_f64;
            for f in 0..frames {
                sum += f64::from(self.samples[f * ch + c]);
            }
            let mean = (sum / frames as f64) as f32;
            for f in 0..frames {
                self.samples[f * ch + c] -= mean;
            }
        }
    }

    pub fn normalize(&mut self, target_peak: f32) {
        let peak = self.peak();
        if peak <= 1e-6 || target_peak <= 0.0 {
            return;
        }
        let scale = target_peak.clamp(0.0, 1.0) / peak;
        for s in &mut self.samples {
            *s = (*s * scale).clamp(-1.0, 1.0);
        }
    }

    pub fn apply_fade(&mut self, fade_ms: f32) {
        let ch = usize::from(self.channels.max(1));
        let frames = self.frame_count();
        if frames < 2 || fade_ms <= 0.0 {
            return;
        }
        let fade_frames = ((fade_ms * 0.001 * self.sample_rate as f32).round() as usize)
            .min(frames / 2)
            .max(1);
        for i in 0..fade_frames {
            let gain = i as f32 / fade_frames as f32;
            let tail = frames - 1 - i;
            for c in 0..ch {
                self.samples[i * ch + c] *= gain;
                self.samples[tail * ch + c] *= gain;
            }
        }
    }

    pub fn trimmed(&self, start_frac: f32, end_frac: f32) -> Self {
        let ch = usize::from(self.channels.max(1));
        let frames = self.frame_count();
        let start = ((start_frac.clamp(0.0, 1.0) * frames as f32).floor() as usize).min(frames);
        let end = ((end_frac.clamp(0.0, 1.0) * frames as f32).ceil() as usize).clamp(start, frames);
        Self {
            sample_rate: self.sample_rate,
            channels: self.channels,
            samples: self.samples[start * ch..end * ch].to_vec(),
        }
    }

    /// Computes `(min, max)` peak envelopes across `buckets` columns for waveform rendering.
    pub fn peaks(&self, buckets: usize) -> Vec<(f32, f32)> {
        let ch = usize::from(self.channels.max(1));
        let frames = self.frame_count();
        if buckets == 0 || frames == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(buckets);
        for b in 0..buckets {
            let start = (b * frames) / buckets;
            let end = (((b + 1) * frames) / buckets).max(start + 1).min(frames);
            let mut min_v = 0.0_f32;
            let mut max_v = 0.0_f32;
            for f in start..end {
                let mut sum = 0.0_f32;
                for c in 0..ch {
                    sum += self.samples[f * ch + c];
                }
                let s = sum / ch as f32;
                min_v = min_v.min(s);
                max_v = max_v.max(s);
            }
            out.push((min_v, max_v));
        }
        out
    }

    pub fn read_wav(path: &Path) -> io::Result<Self> {
        let mut reader = WavReader::open(path).map_err(wav_err)?;
        let spec = reader.spec();
        let samples: Vec<f32> = match spec.sample_format {
            SampleFormat::Float => reader
                .samples::<f32>()
                .map(|s| s.map_err(wav_err))
                .collect::<io::Result<_>>()?,
            SampleFormat::Int => {
                let bits = spec.bits_per_sample.clamp(1, 32);
                let scale = 1.0 / ((1_i64 << (bits - 1)) as f32);
                reader
                    .samples::<i32>()
                    .map(|s| s.map(|v| (v as f32 * scale).clamp(-1.0, 1.0)).map_err(wav_err))
                    .collect::<io::Result<_>>()?
            }
        };
        Ok(Self {
            sample_rate: spec.sample_rate.max(1),
            channels: spec.channels.max(1),
            samples,
        })
    }

    pub fn write_wav(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let spec = WavSpec {
            channels: self.channels.max(1),
            sample_rate: self.sample_rate.max(1),
            bits_per_sample: 32,
            sample_format: SampleFormat::Float,
        };
        let mut writer = WavWriter::create(path, spec).map_err(wav_err)?;
        for &sample in &self.samples {
            writer
                .write_sample(sample.clamp(-1.0, 1.0))
                .map_err(wav_err)?;
        }
        writer.finalize().map_err(wav_err)
    }
}

fn wav_err(err: hound::Error) -> io::Error {
    match err {
        hound::Error::IoError(io_err) => io_err,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}
