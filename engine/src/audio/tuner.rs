use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::clip2midi::detect_pitch_yin;
use super::midi::{hz_to_midi_f32, midi_to_hz, note_name};

/// Target string reference set for instrument tuning helpers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuningPreset {
    Chromatic,
    UkuleleGcea,
    GuitarStandard,
}

impl TuningPreset {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Chromatic => "Chromatic",
            Self::UkuleleGcea => "Ukulele",
            Self::GuitarStandard => "Guitar",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Chromatic => Self::UkuleleGcea,
            Self::UkuleleGcea => Self::GuitarStandard,
            Self::GuitarStandard => Self::Chromatic,
        }
    }

    /// Returns the MIDI pitches for each open string in this preset (empty for Chromatic).
    pub const fn strings(self) -> &'static [u8] {
        match self {
            Self::Chromatic => &[],
            // Standard re-entrant G4-C4-E4-A4 ukulele tuning.
            Self::UkuleleGcea => &[67, 60, 64, 69],
            // Standard E2-A2-D3-G3-B3-E4 guitar tuning.
            Self::GuitarStandard => &[40, 45, 50, 55, 59, 64],
        }
    }

    /// Returns `(string_index, target_midi_pitch, cents_from_target)` for the closest open string.
    pub fn nearest_string(self, hz: f32) -> Option<(usize, u8, f32)> {
        let strings = self.strings();
        if strings.is_empty() || hz <= 0.0 {
            return None;
        }
        let midi_f = hz_to_midi_f32(hz);
        strings
            .iter()
            .enumerate()
            .map(|(idx, &pitch)| (idx, pitch, (midi_f - f32::from(pitch)) * 100.0))
            .min_by(|a, b| a.2.abs().total_cmp(&b.2.abs()))
    }
}

/// Real-time chromatic tuner reading from a short live audio window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TunerReading {
    pub hz: f32,
    pub midi_note: u8,
    /// Deviation from the closest equal-temperament note in cents (`[-50, +50]`).
    pub cents: f32,
    pub confidence: f32,
    pub level: f32,
}

impl TunerReading {
    pub fn note_label(&self) -> String {
        note_name(self.midi_note)
    }

    pub fn target_hz(&self) -> f32 {
        midi_to_hz(self.midi_note)
    }

    pub fn in_tune(&self) -> bool {
        self.cents.abs() <= 5.0
    }
}

/// Estimates pitch & cent deviation from a short mono audio window (~40-70ms).
pub fn analyze_tuner_frame(samples: &[f32], sample_rate: u32) -> Option<TunerReading> {
    if samples.len() < 512 || sample_rate == 0 {
        return None;
    }
    let mean = samples.iter().copied().sum::<f32>() / samples.len() as f32;
    let mut centered = Vec::with_capacity(samples.len());
    let mut sq_sum = 0.0_f32;
    for &s in samples {
        let v = s - mean;
        sq_sum += v * v;
        centered.push(v);
    }
    let rms = (sq_sum / centered.len() as f32).sqrt();
    if rms < 0.008 {
        return None;
    }
    let (hz, confidence) = detect_pitch_yin(&centered, sample_rate, 60.0, 1400.0)?;
    if confidence < 0.72 {
        return None;
    }
    let midi_f = hz_to_midi_f32(hz);
    let midi_note = midi_f.round().clamp(21.0, 108.0) as u8;
    let cents = ((midi_f - f32::from(midi_note)) * 100.0).clamp(-50.0, 50.0);
    Some(TunerReading {
        hz,
        midi_note,
        cents,
        confidence,
        level: rms.min(1.0),
    })
}

/// Smooths noisy real-time pitch frames into a steady, readable tuner needle.
pub struct TunerSmoother {
    history: VecDeque<f32>,
    smoothed_hz: Option<f32>,
    last_reading: Option<TunerReading>,
    last_seen: Option<Instant>,
    hold_duration: Duration,
}

impl Default for TunerSmoother {
    fn default() -> Self {
        Self {
            history: VecDeque::with_capacity(5),
            smoothed_hz: None,
            last_reading: None,
            last_seen: None,
            hold_duration: Duration::from_millis(450),
        }
    }
}

impl TunerSmoother {
    pub fn reset(&mut self) {
        self.history.clear();
        self.smoothed_hz = None;
        self.last_reading = None;
        self.last_seen = None;
    }

    pub fn update(&mut self, raw: Option<TunerReading>) -> Option<TunerReading> {
        let now = Instant::now();
        let Some(reading) = raw else {
            if let Some(seen) = self.last_seen
                && now.duration_since(seen) <= self.hold_duration
            {
                return self.last_reading;
            }
            self.history.clear();
            self.smoothed_hz = None;
            self.last_reading = None;
            return None;
        };

        if self.history.len() == 5 {
            self.history.pop_front();
        }
        self.history.push_back(reading.hz);

        let mut sorted: Vec<f32> = self.history.iter().copied().collect();
        sorted.sort_by(f32::total_cmp);
        let median_hz = sorted[sorted.len() / 2];

        let hz = match self.smoothed_hz {
            Some(prev) if (median_hz - prev).abs() / prev.max(1.0) < 0.04 => {
                prev * 0.65 + median_hz * 0.35
            }
            _ => median_hz,
        };
        self.smoothed_hz = Some(hz);

        let midi_f = hz_to_midi_f32(hz);
        let midi_note = midi_f.round().clamp(21.0, 108.0) as u8;
        let cents = ((midi_f - f32::from(midi_note)) * 100.0).clamp(-50.0, 50.0);
        let out = TunerReading {
            hz,
            midi_note,
            cents,
            confidence: reading.confidence,
            level: reading.level,
        };
        self.last_reading = Some(out);
        self.last_seen = Some(now);
        Some(out)
    }
}
