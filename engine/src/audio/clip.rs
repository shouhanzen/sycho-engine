use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use hound::{SampleFormat, WavReader, WavSpec, WavWriter};
use serde::{Deserialize, Serialize};

const TEMPO_CHUNK_ID: &[u8; 4] = b"syTM";

/// Musical timing metadata embedded in a recorded `.wav` clip (RIFF `syTM` chunk).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TempoMeta {
    pub bpm: f32,
    pub beats_per_bar: u8,
    #[serde(default)]
    pub beat_offset_secs: f32,
}

impl TempoMeta {
    pub fn new(bpm: f32, beats_per_bar: u8) -> Self {
        Self {
            bpm: bpm.clamp(30.0, 300.0),
            beats_per_bar: beats_per_bar.clamp(1, 12),
            beat_offset_secs: 0.0,
        }
    }
}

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
    pub tempo: Option<TempoMeta>,
}

impl AudioClip {
    pub fn from_mono(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self {
            sample_rate: sample_rate.max(1),
            channels: 1,
            samples,
            tempo: None,
        }
    }

    pub fn with_tempo(mut self, tempo: Option<TempoMeta>) -> Self {
        self.tempo = tempo;
        self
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
        let trimmed_secs = start as f32 / self.sample_rate.max(1) as f32;
        let tempo = self.tempo.map(|mut meta| {
            meta.beat_offset_secs = (meta.beat_offset_secs - trimmed_secs).max(0.0);
            meta
        });
        Self {
            sample_rate: self.sample_rate,
            channels: self.channels,
            samples: self.samples[start * ch..end * ch].to_vec(),
            tempo,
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
        let tempo = read_tempo_chunk(path).ok().flatten();
        Ok(Self {
            sample_rate: spec.sample_rate.max(1),
            channels: spec.channels.max(1),
            samples,
            tempo,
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
        writer.finalize().map_err(wav_err)?;
        if let Some(meta) = self.tempo {
            append_tempo_chunk(path, meta)?;
        }
        Ok(())
    }
}

/// Appends a standard RIFF subchunk (`syTM`) containing `TempoMeta` JSON to a WAV file
/// and updates the RIFF header length so standard players skip it cleanly.
fn append_tempo_chunk(path: &Path, meta: TempoMeta) -> io::Result<()> {
    let payload = serde_json::to_vec(&meta)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Ok(());
    }
    let file_len = file.seek(SeekFrom::End(0))?;
    let pad = (file_len & 1) as usize;
    if pad == 1 {
        file.write_all(&[0u8])?;
    }
    let payload_len = u32::try_from(payload.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "tempo metadata too large"))?;
    file.write_all(TEMPO_CHUNK_ID)?;
    file.write_all(&payload_len.to_le_bytes())?;
    file.write_all(&payload)?;
    if payload.len() % 2 == 1 {
        file.write_all(&[0u8])?;
    }
    let new_len = file.seek(SeekFrom::End(0))?;
    let riff_size = u32::try_from(new_len.saturating_sub(8))
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "wav file exceeds 4GB RIFF limit"))?;
    file.seek(SeekFrom::Start(4))?;
    file.write_all(&riff_size.to_le_bytes())?;
    Ok(())
}

/// Walks top-level RIFF chunks in a WAV file to read an embedded `syTM` tempo chunk if present.
fn read_tempo_chunk(path: &Path) -> io::Result<Option<TempoMeta>> {
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 12 {
        return Ok(None);
    }
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Ok(None);
    }
    let mut pos = 12u64;
    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk_hdr = [0u8; 8];
        if file.read_exact(&mut chunk_hdr).is_err() {
            break;
        }
        let chunk_size = u32::from_le_bytes([
            chunk_hdr[4],
            chunk_hdr[5],
            chunk_hdr[6],
            chunk_hdr[7],
        ]) as u64;
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(chunk_size);
        if data_end > file_len {
            break;
        }
        if &chunk_hdr[0..4] == TEMPO_CHUNK_ID {
            let mut buf = vec![0u8; chunk_size as usize];
            file.read_exact(&mut buf)?;
            if let Ok(meta) = serde_json::from_slice::<TempoMeta>(&buf) {
                return Ok(Some(meta));
            }
        }
        pos = data_end + (chunk_size & 1);
    }
    Ok(None)
}

fn wav_err(err: hound::Error) -> io::Error {
    match err {
        hound::Error::IoError(io_err) => io_err,
        other => io::Error::new(io::ErrorKind::InvalidData, other.to_string()),
    }
}
