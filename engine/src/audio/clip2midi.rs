use serde::{Deserialize, Serialize};

use super::clip::AudioClip;
use super::midi::{MidiClip, NoteEvent, hz_to_midi_f32};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversionMode {
    BasicPitch,
    Melody,
    Percussive,
}

/// Returns true when the crate was compiled with the Basic Pitch neural network backend.
pub const fn has_ml_pitch() -> bool {
    cfg!(feature = "ml-pitch")
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip2MidiConfig {
    pub mode: ConversionMode,
    pub bpm: f32,
    /// Relative energy threshold in `[0.02, 0.8]` controlling sensitivity.
    pub threshold: f32,
    /// Minimum note duration in milliseconds to suppress short glitches.
    pub min_note_ms: f32,
    /// Beat grid quantization step (0.0 disables quantization; e.g. 0.25 = 16th note).
    pub quantize_step_beats: f32,
    /// When true, suppresses simultaneous harmonic ghost notes (best for singing/humming/leads).
    #[serde(default = "default_monophonic")]
    pub monophonic: bool,
    pub min_hz: f32,
    pub max_hz: f32,
}

fn default_monophonic() -> bool {
    true
}

impl Default for Clip2MidiConfig {
    fn default() -> Self {
        Self {
            mode: if has_ml_pitch() {
                ConversionMode::BasicPitch
            } else {
                ConversionMode::Melody
            },
            bpm: 120.0,
            threshold: 0.14,
            min_note_ms: 65.0,
            quantize_step_beats: 0.0,
            monophonic: true,
            min_hz: 70.0,
            max_hz: 1200.0,
        }
    }
}

/// Estimates fundamental frequency `(hz, confidence)` in `[0, 1]` using the YIN algorithm.
pub fn detect_pitch_yin(
    window: &[f32],
    sample_rate: u32,
    min_hz: f32,
    max_hz: f32,
) -> Option<(f32, f32)> {
    let sr = sample_rate as f32;
    let half = window.len() / 2;
    if half < 16 || min_hz <= 0.0 || max_hz <= min_hz {
        return None;
    }
    let min_tau = ((sr / max_hz).floor() as usize).max(2);
    let max_tau = ((sr / min_hz).ceil() as usize).min(half - 1);
    if min_tau >= max_tau {
        return None;
    }

    let mut diff = vec![0.0_f32; max_tau + 1];
    for tau in 1..=max_tau {
        let mut sum = 0.0_f32;
        for i in 0..half {
            let delta = window[i] - window[i + tau];
            sum += delta * delta;
        }
        diff[tau] = sum;
    }

    // Cumulative mean normalized difference function (CMNDF).
    let mut cmndf = vec![1.0_f32; max_tau + 1];
    let mut running_sum = 0.0_f32;
    for tau in 1..=max_tau {
        running_sum += diff[tau];
        cmndf[tau] = if running_sum > 1e-9 {
            diff[tau] * tau as f32 / running_sum
        } else {
            1.0
        };
    }

    const YIN_THRESHOLD: f32 = 0.20;
    let mut best_tau = None;
    let mut tau = min_tau;
    while tau <= max_tau {
        if cmndf[tau] < YIN_THRESHOLD {
            while tau + 1 <= max_tau && cmndf[tau + 1] < cmndf[tau] {
                tau += 1;
            }
            best_tau = Some(tau);
            break;
        }
        tau += 1;
    }
    let tau = best_tau.or_else(|| {
        (min_tau..=max_tau)
            .min_by(|&a, &b| cmndf[a].total_cmp(&cmndf[b]))
            .filter(|&t| cmndf[t] < 0.35)
    })?;

    // Parabolic interpolation around the minimum for sub-sample precision.
    let refined_tau = if tau > min_tau && tau < max_tau {
        let s0 = cmndf[tau - 1];
        let s1 = cmndf[tau];
        let s2 = cmndf[tau + 1];
        let denom = 2.0 * (2.0 * s1 - s2 - s0);
        if denom.abs() > 1e-9 {
            tau as f32 + (s2 - s0) / denom
        } else {
            tau as f32
        }
    } else {
        tau as f32
    };
    if refined_tau <= 0.0 {
        return None;
    }
    let hz = sr / refined_tau;
    let confidence = (1.0 - cmndf[tau]).clamp(0.0, 1.0);
    (hz >= min_hz && hz <= max_hz).then_some((hz, confidence))
}

/// Detects transient onset sample indices in mono PCM audio using short-window RMS flux.
pub fn detect_onsets(
    mono: &[f32],
    sample_rate: u32,
    threshold: f32,
    min_gap_ms: f32,
) -> Vec<usize> {
    if mono.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let hop = ((sample_rate as f32 * 0.010).round() as usize).max(64);
    let win = (hop * 2).min(mono.len());
    if win < 32 {
        return Vec::new();
    }
    let mut rms = Vec::new();
    let mut pos = 0;
    while pos + win <= mono.len() {
        let energy = mono[pos..pos + win]
            .iter()
            .map(|&s| s * s)
            .sum::<f32>()
            / win as f32;
        rms.push(energy.sqrt());
        pos += hop;
    }
    if rms.is_empty() {
        return Vec::new();
    }
    let max_rms = rms.iter().copied().fold(0.0_f32, f32::max);
    if max_rms <= 1e-5 {
        return Vec::new();
    }

    let floor = max_rms * threshold.clamp(0.02, 0.9);
    let min_gap_frames = ((min_gap_ms.max(20.0) * 0.001 * sample_rate as f32) / hop as f32)
        .round()
        .max(1.0) as usize;

    let mut onsets = Vec::new();
    let mut last_onset: Option<usize> = None;
    for i in 0..rms.len() {
        let prev = if i == 0 { 0.0 } else { rms[i - 1] };
        let flux = rms[i] - prev;
        let rising_peak = flux > floor * 0.35 && rms[i] >= floor;
        let is_local_max = (i == 0 || rms[i] >= rms[i - 1])
            && (i + 1 >= rms.len() || rms[i] >= rms[i + 1] * 0.92);
        if rising_peak
            && is_local_max
            && last_onset.is_none_or(|prev_idx| i >= prev_idx + min_gap_frames)
        {
            onsets.push(i * hop);
            last_onset = Some(i);
        }
    }
    onsets
}

/// Converts a recorded `AudioClip` into a beat-based `MidiClip`.
pub fn convert_clip_to_midi(clip: &AudioClip, config: &Clip2MidiConfig) -> MidiClip {
    let bpm = config.bpm.clamp(30.0, 300.0);
    let beats_per_sec = bpm / 60.0;
    let raw_length = (clip.duration_secs() as f32 * beats_per_sec).max(1.0);
    let length_beats = (raw_length / 4.0).ceil().max(1.0) * 4.0;
    let mut out = MidiClip::new(bpm, length_beats);
    let mono = clip.mono_samples();
    if mono.is_empty() {
        return out;
    }

    match config.mode {
        ConversionMode::BasicPitch => {
            #[cfg(feature = "ml-pitch")]
            {
                if let Ok(midi) = super::basic_pitch::transcribe_basic_pitch(clip, config) {
                    return midi;
                }
            }
            return convert_clip_to_midi(
                clip,
                &Clip2MidiConfig {
                    mode: ConversionMode::Melody,
                    ..*config
                },
            );
        }
        ConversionMode::Percussive => {
            let onsets = detect_onsets(&mono, clip.sample_rate, config.threshold, config.min_note_ms);
            let peak = clip.peak().max(1e-5);
            let win = ((clip.sample_rate as f32 * 0.030) as usize).max(64);
            for sample_idx in onsets {
                let end = (sample_idx + win).min(mono.len());
                let local_peak = mono[sample_idx..end]
                    .iter()
                    .fold(0.0_f32, |a, &s| a.max(s.abs()));
                let velocity = (local_peak / peak).clamp(0.15, 1.0);
                let start_sec = sample_idx as f32 / clip.sample_rate as f32;
                let start_beat = quantize_beat(start_sec * beats_per_sec, config.quantize_step_beats);
                let duration_beats = config.quantize_step_beats.max(0.25);
                out.notes
                    .push(NoteEvent::new(48, start_beat, duration_beats, velocity));
            }
        }
        ConversionMode::Melody => {
            let sr = clip.sample_rate;
            let win = ((sr as f32 * 0.046).round() as usize).clamp(512, 4096);
            let hop = (win / 4).max(128);
            if mono.len() < win {
                return out;
            }
            let max_rms = {
                let mut m = 0.0_f32;
                let mut pos = 0;
                while pos + win <= mono.len() {
                    let r = window_rms(&mono[pos..pos + win]);
                    m = m.max(r);
                    pos += hop;
                }
                m
            };
            if max_rms <= 1e-5 {
                return out;
            }
            let rms_gate = max_rms * config.threshold.clamp(0.02, 0.9);
            let min_frames =
                ((config.min_note_ms.max(20.0) * 0.001 * sr as f32) / hop as f32).ceil() as usize;

            let mut active: Option<(u8, usize, usize, f32)> = None; // (pitch, start_frame, count, peak_rms)
            let mut raw_notes = Vec::new();
            let mut frame_idx = 0usize;
            let mut pos = 0usize;
            while pos + win <= mono.len() {
                let slice = &mono[pos..pos + win];
                let rms = window_rms(slice);
                let detected = if rms >= rms_gate {
                    detect_pitch_yin(slice, sr, config.min_hz, config.max_hz)
                        .map(|(hz, _)| hz_to_midi_f32(hz).round().clamp(21.0, 108.0) as u8)
                } else {
                    None
                };

                match (active, detected) {
                    (Some((cur_pitch, start_f, count, peak_r)), Some(next_pitch))
                        if cur_pitch == next_pitch =>
                    {
                        active = Some((cur_pitch, start_f, count + 1, peak_r.max(rms)));
                    }
                    (Some((cur_pitch, start_f, count, peak_r)), next) => {
                        if count >= min_frames.max(1) {
                            raw_notes.push((cur_pitch, start_f, frame_idx, peak_r));
                        }
                        active = next.map(|p| (p, frame_idx, 1, rms));
                    }
                    (None, Some(next_pitch)) => {
                        active = Some((next_pitch, frame_idx, 1, rms));
                    }
                    (None, None) => {}
                }
                pos += hop;
                frame_idx += 1;
            }
            if let Some((cur_pitch, start_f, count, peak_r)) = active
                && count >= min_frames.max(1)
            {
                raw_notes.push((cur_pitch, start_f, frame_idx, peak_r));
            }

            let step = config.quantize_step_beats;
            for (pitch, start_f, end_f, peak_r) in raw_notes {
                let start_sec = (start_f * hop) as f32 / sr as f32;
                let end_sec = (end_f * hop) as f32 / sr as f32;
                let start_beat = quantize_beat(start_sec * beats_per_sec, step);
                let raw_dur = ((end_sec - start_sec) * beats_per_sec).max(0.0625);
                let duration_beats = if step > 0.0 {
                    quantize_beat(raw_dur, step).max(step)
                } else {
                    raw_dur
                };
                let velocity = (peak_r / max_rms).clamp(0.15, 1.0);
                out.notes
                    .push(NoteEvent::new(pitch, start_beat, duration_beats, velocity));
            }
        }
    }

    out.sort_notes();
    if let Some(last_end) = out.notes.iter().map(NoteEvent::end_beat).reduce(f32::max)
        && last_end > out.length_beats
    {
        out.length_beats = (last_end / 4.0).ceil().max(1.0) * 4.0;
    }
    out
}

fn window_rms(slice: &[f32]) -> f32 {
    if slice.is_empty() {
        return 0.0;
    }
    (slice.iter().map(|&s| s * s).sum::<f32>() / slice.len() as f32).sqrt()
}

fn quantize_beat(beat: f32, step: f32) -> f32 {
    if step <= 0.0 {
        beat.max(0.0)
    } else {
        ((beat / step).round() * step).max(0.0)
    }
}
