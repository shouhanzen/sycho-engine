use std::any::Any;
use std::f32::consts::TAU;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::persistence::{JsonWriteOptions, write_json_atomic};

use super::clip::AudioClip;
use super::clip2midi::detect_onsets;
use super::midi::midi_to_hz;

pub fn is_sampler_patch(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".sampler.json"))
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Adsr {
    pub attack_ms: f32,
    pub decay_ms: f32,
    pub sustain: f32,
    pub release_ms: f32,
}

impl Default for Adsr {
    fn default() -> Self {
        Self {
            attack_ms: 8.0,
            decay_ms: 120.0,
            sustain: 0.8,
            release_ms: 140.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EnvStage {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Clone, Copy, Debug)]
struct Envelope {
    stage: EnvStage,
    level: f32,
}

impl Default for Envelope {
    fn default() -> Self {
        Self {
            stage: EnvStage::Idle,
            level: 0.0,
        }
    }
}

impl Envelope {
    fn trigger(&mut self) {
        self.stage = EnvStage::Attack;
    }

    fn release(&mut self) {
        if self.stage != EnvStage::Idle {
            self.stage = EnvStage::Release;
        }
    }

    fn is_active(&self) -> bool {
        self.stage != EnvStage::Idle
    }

    fn next(&mut self, adsr: Adsr, sample_rate: u32) -> f32 {
        let sr = sample_rate.max(1) as f32;
        match self.stage {
            EnvStage::Idle => 0.0,
            EnvStage::Attack => {
                let samples = (adsr.attack_ms.max(0.5) * 0.001 * sr).max(1.0);
                self.level += 1.0 / samples;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = EnvStage::Decay;
                }
                self.level
            }
            EnvStage::Decay => {
                let sustain = adsr.sustain.clamp(0.0, 1.0);
                let samples = (adsr.decay_ms.max(1.0) * 0.001 * sr).max(1.0);
                self.level -= (1.0 - sustain) / samples;
                if self.level <= sustain {
                    self.level = sustain;
                    self.stage = EnvStage::Sustain;
                }
                self.level
            }
            EnvStage::Sustain => {
                self.level = adsr.sustain.clamp(0.0, 1.0);
                self.level
            }
            EnvStage::Release => {
                let samples = (adsr.release_ms.max(1.0) * 0.001 * sr).max(1.0);
                self.level -= 1.0 / samples;
                if self.level <= 0.0 {
                    self.level = 0.0;
                    self.stage = EnvStage::Idle;
                }
                self.level
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SamplerMode {
    Pitched,
    Sliced,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SamplerPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip_path: Option<PathBuf>,
    pub root_note: u8,
    pub trim_start: f32,
    pub trim_end: f32,
    pub mode: SamplerMode,
    #[serde(default)]
    pub slices: Vec<f32>,
    #[serde(default)]
    pub adsr: Adsr,
    pub gain: f32,
}

impl Default for SamplerPatch {
    fn default() -> Self {
        Self {
            clip_path: None,
            root_note: 60, // Middle C (C4)
            trim_start: 0.0,
            trim_end: 1.0,
            mode: SamplerMode::Pitched,
            slices: Vec::new(),
            adsr: Adsr::default(),
            gain: 0.85,
        }
    }
}

impl SamplerPatch {
    pub fn read_json(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut patch: Self = serde_json::from_reader(BufReader::new(file))?;
        patch.trim_start = patch.trim_start.clamp(0.0, 0.99);
        patch.trim_end = patch.trim_end.clamp(patch.trim_start + 0.01, 1.0);
        patch.root_note = patch.root_note.min(127);
        patch.gain = patch.gain.clamp(0.0, 2.0);
        Ok(patch)
    }

    pub fn write_json(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        write_json_atomic(path, self, JsonWriteOptions::PRETTY)
    }

    pub fn auto_slice(&mut self, clip: &AudioClip, threshold: f32) {
        let frames = clip.frame_count();
        if frames == 0 {
            self.slices.clear();
            return;
        }
        let mono = clip.mono_samples();
        let onsets = detect_onsets(&mono, clip.sample_rate, threshold, 60.0);
        let mut slices: Vec<f32> = onsets
            .into_iter()
            .map(|idx| (idx as f32 / frames as f32).clamp(self.trim_start, self.trim_end))
            .collect();
        if slices.is_empty() {
            slices.push(self.trim_start);
        }
        slices.sort_by(f32::total_cmp);
        slices.dedup_by(|a, b| (*a - *b).abs() < 0.01);
        slices.truncate(16);
        self.slices = slices;
    }
}

/// Common real-time instrument interface shared by synths and samplers.
pub trait Instrument: Send + 'static {
    fn note_on(&mut self, pitch: u8, velocity: f32);
    fn note_off(&mut self, pitch: u8);
    fn all_notes_off(&mut self);
    /// Adds mono output into `out` (summing with existing buffer contents).
    fn render(&mut self, out: &mut [f32], sample_rate: u32);
    /// Enables type-safe in-place parameter updates on registered host instruments.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

const MAX_VOICES: usize = 16;

#[derive(Clone, Copy, Default)]
struct SynthVoice {
    pitch: u8,
    velocity: f32,
    phase: f32,
    env: Envelope,
    age: u64,
}

/// Lightweight polyphonic preview synth used as the default target for unattached MIDI panels.
pub struct PreviewSynth {
    voices: [SynthVoice; MAX_VOICES],
    adsr: Adsr,
    gain: f32,
    counter: u64,
}

impl Default for PreviewSynth {
    fn default() -> Self {
        Self {
            voices: [SynthVoice::default(); MAX_VOICES],
            adsr: Adsr {
                attack_ms: 8.0,
                decay_ms: 160.0,
                sustain: 0.55,
                release_ms: 180.0,
            },
            gain: 0.32,
            counter: 0,
        }
    }
}

impl Instrument for PreviewSynth {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn note_on(&mut self, pitch: u8, velocity: f32) {
        self.counter = self.counter.wrapping_add(1);
        let slot = self
            .voices
            .iter()
            .position(|v| !v.env.is_active())
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        let voice = &mut self.voices[slot];
        voice.pitch = pitch;
        voice.velocity = velocity.clamp(0.05, 1.0);
        voice.phase = 0.0;
        voice.age = self.counter;
        voice.env.trigger();
    }

    fn note_off(&mut self, pitch: u8) {
        for voice in &mut self.voices {
            if voice.env.is_active() && voice.pitch == pitch {
                voice.env.release();
            }
        }
    }

    fn all_notes_off(&mut self) {
        for voice in &mut self.voices {
            voice.env.release();
        }
    }

    fn render(&mut self, out: &mut [f32], sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        for voice in &mut self.voices {
            if !voice.env.is_active() {
                continue;
            }
            let freq = midi_to_hz(voice.pitch);
            let step = freq / sr;
            for sample in out.iter_mut() {
                let env = voice.env.next(self.adsr, sample_rate);
                if env <= 0.0 && !voice.env.is_active() {
                    break;
                }
                let p = voice.phase;
                let tri = 1.0 - 4.0 * (p - 0.5).abs();
                let sine = (p * TAU).sin();
                let sig = 0.65 * tri + 0.35 * sine;
                *sample += sig * env * voice.velocity * self.gain;
                voice.phase = (p + step).fract();
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SamplerVoice {
    pitch: u8,
    velocity: f32,
    position: f64,
    end_frame: f64,
    rate: f64,
    env: Envelope,
    age: u64,
}

/// Polyphonic audio sampler supporting both pitched resampling and sliced playback.
pub struct SamplerInstrument {
    clip: Option<Arc<AudioClip>>,
    patch: SamplerPatch,
    voices: [SamplerVoice; MAX_VOICES],
    counter: u64,
}

impl Default for SamplerInstrument {
    fn default() -> Self {
        Self {
            clip: None,
            patch: SamplerPatch::default(),
            voices: [SamplerVoice::default(); MAX_VOICES],
            counter: 0,
        }
    }
}

impl SamplerInstrument {
    pub fn new(clip: Option<Arc<AudioClip>>, patch: SamplerPatch) -> Self {
        Self {
            clip,
            patch,
            ..Self::default()
        }
    }

    pub fn set_state(&mut self, clip: Option<Arc<AudioClip>>, patch: SamplerPatch) {
        let clip_changed = match (&self.clip, &clip) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        if clip_changed {
            self.voices = [SamplerVoice::default(); MAX_VOICES];
        }
        self.clip = clip;
        self.patch = patch;
    }

    pub fn patch(&self) -> &SamplerPatch {
        &self.patch
    }
}

impl Instrument for SamplerInstrument {
    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn note_on(&mut self, pitch: u8, velocity: f32) {
        let Some(clip) = &self.clip else { return };
        let frames = clip.frame_count();
        if frames < 2 {
            return;
        }
        let trim_start = (self.patch.trim_start.clamp(0.0, 0.99) * frames as f32) as f64;
        let trim_end = (self.patch.trim_end.clamp(0.01, 1.0) * frames as f32)
            .max(trim_start as f32 + 1.0)
            .min(frames as f32) as f64;

        let (start, end, semitone_offset) = match self.patch.mode {
            SamplerMode::Pitched => (
                trim_start,
                trim_end,
                f64::from(pitch) - f64::from(self.patch.root_note),
            ),
            SamplerMode::Sliced => {
                if self.patch.slices.is_empty() {
                    (trim_start, trim_end, 0.0)
                } else {
                    let index = usize::from(pitch.saturating_sub(48)) % self.patch.slices.len();
                    let s0 = (self.patch.slices[index].clamp(0.0, 0.99) * frames as f32) as f64;
                    let s1 = self
                        .patch
                        .slices
                        .get(index + 1)
                        .map(|&frac| (frac.clamp(0.01, 1.0) * frames as f32) as f64)
                        .unwrap_or(trim_end)
                        .max(s0 + 1.0)
                        .min(frames as f64);
                    (s0, s1, 0.0)
                }
            }
        };

        self.counter = self.counter.wrapping_add(1);
        let slot = self
            .voices
            .iter()
            .position(|v| !v.env.is_active())
            .or_else(|| {
                self.voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| v.age)
                    .map(|(i, _)| i)
            })
            .unwrap_or(0);
        let voice = &mut self.voices[slot];
        voice.pitch = pitch;
        voice.velocity = velocity.clamp(0.05, 1.0);
        voice.position = start;
        voice.end_frame = end;
        voice.rate = 2.0_f64.powf(semitone_offset / 12.0);
        voice.age = self.counter;
        voice.env.trigger();
    }

    fn note_off(&mut self, pitch: u8) {
        for voice in &mut self.voices {
            if voice.env.is_active() && voice.pitch == pitch {
                voice.env.release();
            }
        }
    }

    fn all_notes_off(&mut self) {
        for voice in &mut self.voices {
            voice.env.release();
        }
    }

    fn render(&mut self, out: &mut [f32], sample_rate: u32) {
        let Some(clip) = &self.clip else { return };
        let frames = clip.frame_count();
        let ch = usize::from(clip.channels.max(1));
        if frames < 2 {
            return;
        }
        let sr_ratio = f64::from(clip.sample_rate) / f64::from(sample_rate.max(1));
        for voice in &mut self.voices {
            if !voice.env.is_active() {
                continue;
            }
            let step = voice.rate * sr_ratio;
            for sample in out.iter_mut() {
                if voice.position >= voice.end_frame - 1.0 {
                    voice.env.stage = EnvStage::Idle;
                    voice.env.level = 0.0;
                    break;
                }
                let env = voice.env.next(self.patch.adsr, sample_rate);
                if env <= 0.0 && !voice.env.is_active() {
                    break;
                }
                let idx = voice.position.floor() as usize;
                let frac = (voice.position - idx as f64) as f32;
                let next_idx = (idx + 1).min(frames - 1);
                let s0 = sample_mono_at(&clip.samples, ch, idx);
                let s1 = sample_mono_at(&clip.samples, ch, next_idx);
                let interp = s0 + (s1 - s0) * frac;
                *sample += interp * env * voice.velocity * self.patch.gain;
                voice.position += step;
            }
        }
    }
}

fn sample_mono_at(samples: &[f32], channels: usize, frame: usize) -> f32 {
    let base = frame * channels;
    if channels == 1 {
        samples[base]
    } else {
        let mut sum = 0.0_f32;
        for c in 0..channels {
            sum += samples[base + c];
        }
        sum / channels as f32
    }
}
