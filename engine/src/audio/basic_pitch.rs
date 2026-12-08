use std::f32::consts::PI;
use std::io::Cursor;
use std::sync::{Arc, OnceLock};

use tract_onnx::prelude::*;

use super::clip::AudioClip;
use super::clip2midi::Clip2MidiConfig;
use super::midi::{MidiClip, NoteEvent, hz_to_midi_f32};

const MODEL_BYTES: &[u8] = include_bytes!("../../assets/models/basic_pitch.onnx");

const AUDIO_SAMPLE_RATE: u32 = 22_050;
const FFT_HOP: usize = 256;
const AUDIO_N_SAMPLES: usize = 43_844;
const OVERLAPPING_FRAMES: usize = 30;
const HALF_OVERLAP: usize = OVERLAPPING_FRAMES / 2;
const OVERLAP_LEN: usize = OVERLAPPING_FRAMES * FFT_HOP;
const HOP_SIZE: usize = AUDIO_N_SAMPLES - OVERLAP_LEN;
const ANNOTATIONS_FPS: f32 = AUDIO_SAMPLE_RATE as f32 / FFT_HOP as f32;
const MIDI_OFFSET: u8 = 21;
const N_PITCH_BINS: usize = 88;
const ENERGY_TOL: usize = 11;

type RunnableModel = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

struct BasicPitchModel {
    plan: RunnableModel,
    note_idx: usize,
    onset_idx: usize,
}

static MODEL: OnceLock<Result<BasicPitchModel, String>> = OnceLock::new();

fn model() -> Result<&'static BasicPitchModel, String> {
    MODEL
        .get_or_init(load_model)
        .as_ref()
        .map_err(Clone::clone)
}

fn load_model() -> Result<BasicPitchModel, String> {
    let mut cursor = Cursor::new(MODEL_BYTES);
    let mut model = tract_onnx::onnx()
        .model_for_read(&mut cursor)
        .map_err(|err| format!("Basic Pitch load failed: {err}"))?;
    model
        .set_input_fact(
            0,
            InferenceFact::dt_shape(f32::datum_type(), tvec!(1, AUDIO_N_SAMPLES, 1)),
        )
        .map_err(|err| format!("Basic Pitch input shape failed: {err}"))?;
    let typed = model
        .into_typed()
        .map_err(|err| format!("Basic Pitch type inference failed: {err}"))?;

    // Identify note & onset outputs from Spotify's nmp.onnx graph:
    // StatefulPartitionedCall:0 -> contour [1, 172, 264]
    // StatefulPartitionedCall:1 -> note    [1, 172, 88]
    // StatefulPartitionedCall:2 -> onset   [1, 172, 88]
    let mut note_idx = None;
    let mut onset_idx = None;
    let mut pitch_88_indices = Vec::new();
    for (idx, outlet) in typed.outputs.iter().enumerate() {
        let name = &typed.node(outlet.node).name;
        let shape = typed.outlet_fact(*outlet).ok().and_then(|f| {
            f.shape
                .as_concrete()
                .map(|dims| dims.to_vec())
        });
        let is_88 = shape.as_deref().is_some_and(|d| d.last() == Some(&N_PITCH_BINS));
        if is_88 {
            pitch_88_indices.push(idx);
            if name.contains("note") || name.contains(":1") {
                note_idx = Some(idx);
            } else if name.contains("onset") || name.contains(":2") {
                onset_idx = Some(idx);
            }
        }
    }
    let note_idx = note_idx
        .or_else(|| pitch_88_indices.get(1).copied())
        .ok_or_else(|| "Basic Pitch note output missing".to_owned())?;
    let onset_idx = onset_idx
        .or_else(|| pitch_88_indices.first().copied())
        .ok_or_else(|| "Basic Pitch onset output missing".to_owned())?;

    let plan = typed
        .into_decluttered()
        .map_err(|err| format!("Basic Pitch declutter failed: {err}"))?
        .into_runnable()
        .map_err(|err| format!("Basic Pitch runnable failed: {err}"))?;

    Ok(BasicPitchModel {
        plan,
        note_idx,
        onset_idx,
    })
}

/// Downsampled time × pitch activation heatmap for visualizing what Basic Pitch heard.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivationHeatmap {
    pub cols: usize,
    pub rows: usize,
    pub min_pitch: u8,
    pub max_pitch: u8,
    /// Row-major (`row * cols + col`), where `row = 0` is `min_pitch` and values are in `[0, 1]`.
    pub values: Arc<[f32]>,
}

/// Cached neural network posteriorgrams produced by Basic Pitch for an audio clip.
/// Re-decoding with new threshold / quantization / mono / min-note settings is sub-millisecond.
#[derive(Clone, Debug)]
pub struct BasicPitchActivations {
    frames: Vec<f32>,
    onsets: Vec<f32>,
    n_times: usize,
    duration_secs: f64,
}

impl BasicPitchActivations {
    /// Downsamples raw frame activations into a compact `(rows × cols)` heatmap for UI inspection.
    pub fn heatmap(&self, cols: usize, min_pitch: u8, max_pitch: u8) -> ActivationHeatmap {
        let min_p = min_pitch.clamp(MIDI_OFFSET, MIDI_OFFSET + N_PITCH_BINS as u8 - 1);
        let max_p = max_pitch
            .clamp(min_p, MIDI_OFFSET + N_PITCH_BINS as u8 - 1);
        let rows = usize::from(max_p - min_p) + 1;
        if cols == 0 || self.n_times == 0 {
            return ActivationHeatmap {
                cols: 0,
                rows,
                min_pitch: min_p,
                max_pitch: max_p,
                values: Arc::from([]),
            };
        }
        let mut values = vec![0.0_f32; rows * cols];
        for c in 0..cols {
            let t0 = (c * self.n_times) / cols;
            let t1 = (((c + 1) * self.n_times) / cols).max(t0 + 1).min(self.n_times);
            for r in 0..rows {
                let f = usize::from(min_p - MIDI_OFFSET) + r;
                let mut peak = 0.0_f32;
                for t in t0..t1 {
                    peak = peak.max(self.frames[t * N_PITCH_BINS + f]);
                }
                values[r * cols + c] = peak.clamp(0.0, 1.0);
            }
        }
        ActivationHeatmap {
            cols,
            rows,
            min_pitch: min_p,
            max_pitch: max_p,
            values: Arc::from(values),
        }
    }
}

/// Runs Spotify's Basic Pitch ONNX neural network on `clip` and returns raw activations.
pub fn analyze_basic_pitch(clip: &AudioClip) -> Result<BasicPitchActivations, String> {
    let duration_secs = clip.duration_secs();
    let mono = clip.mono_samples();
    if mono.is_empty() || clip.sample_rate == 0 {
        return Ok(BasicPitchActivations {
            frames: Vec::new(),
            onsets: Vec::new(),
            n_times: 0,
            duration_secs,
        });
    }
    let mut resampled = resample_mono(&mono, clip.sample_rate, AUDIO_SAMPLE_RATE);
    if resampled.is_empty() {
        return Ok(BasicPitchActivations {
            frames: Vec::new(),
            onsets: Vec::new(),
            n_times: 0,
            duration_secs,
        });
    }
    precondition_mic_audio(&mut resampled, AUDIO_SAMPLE_RATE);
    let bp = model()?;
    let (frames, onsets, n_times) = run_windowed_inference(bp, &resampled)?;
    Ok(BasicPitchActivations {
        frames,
        onsets,
        n_times,
        duration_secs,
    })
}

/// Cleans up raw microphone captures before neural inference:
/// DC removal, 65 Hz rumble high-pass filter, quiet noise-floor suppression, and peak normalization.
fn precondition_mic_audio(samples: &mut [f32], sample_rate: u32) {
    if samples.is_empty() || sample_rate == 0 {
        return;
    }
    // 1. Remove DC offset.
    let mean = samples.iter().copied().sum::<f32>() / samples.len() as f32;
    for s in samples.iter_mut() {
        *s -= mean;
    }

    // 2. First-order high-pass filter (~65 Hz) to strip mic rumble and breath plosives.
    let rc = 1.0 / (2.0 * PI * 65.0);
    let dt = 1.0 / sample_rate as f32;
    let alpha = rc / (rc + dt);
    let mut prev_x = samples[0];
    let mut prev_y = 0.0_f32;
    for s in samples.iter_mut() {
        let x = *s;
        let y = alpha * (prev_y + x - prev_x);
        *s = y;
        prev_x = x;
        prev_y = y;
    }

    // 3. Peak normalize quiet mic recordings into Basic Pitch's sweet spot (skip near-silence).
    let peak = samples.iter().fold(0.0_f32, |a, &s| a.max(s.abs()));
    if peak < 1e-4 {
        samples.fill(0.0);
        return;
    }
    let gain = (0.85 / peak).min(24.0);
    for s in samples.iter_mut() {
        *s = (*s * gain).clamp(-1.0, 1.0);
    }

    // 4. Soft noise-floor gate on quiet background hum so room noise doesn't trigger phantom notes.
    let win = ((sample_rate as usize) / 50).max(64); // 20 ms
    let mut frame_rms = Vec::with_capacity(samples.len() / win + 1);
    for chunk in samples.chunks(win) {
        let e = (chunk.iter().map(|&s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
        frame_rms.push(e);
    }
    let max_rms = frame_rms.iter().copied().fold(0.0_f32, f32::max);
    if max_rms > 1e-4 {
        let mut sorted = frame_rms.clone();
        sorted.sort_by(f32::total_cmp);
        let p15 = sorted[(sorted.len() * 15) / 100];
        let floor = (p15 * 1.4).min(max_rms * 0.08);
        if floor > 1e-4 {
            for (chunk, &rms) in samples.chunks_mut(win).zip(&frame_rms) {
                if rms < floor {
                    let atten = (rms / floor).powi(2);
                    for s in chunk.iter_mut() {
                        *s *= atten;
                    }
                }
            }
        }
    }
}

/// Decodes cached Basic Pitch neural activations into a quantized polyphonic or monophonic `MidiClip`.
pub fn decode_basic_pitch(activations: &BasicPitchActivations, config: &Clip2MidiConfig) -> MidiClip {
    let bpm = config.bpm.clamp(30.0, 300.0);
    let beats_per_sec = bpm / 60.0;
    let raw_length = (activations.duration_secs as f32 * beats_per_sec).max(1.0);
    let length_beats = (raw_length / 4.0).ceil().max(1.0) * 4.0;
    let mut out = MidiClip::new(bpm, length_beats);
    if activations.n_times < 3 {
        return out;
    }

    // Map config.threshold ([0.03, 0.60], default 0.14) around Spotify's golden defaults
    // (onset_thresh = 0.50, frame_thresh = 0.30).
    let norm = ((config.threshold - 0.03) / 0.57).clamp(0.0, 1.0);
    let onset_thresh = (0.34 + norm * 0.48).clamp(0.20, 0.90);
    let frame_thresh = (0.18 + norm * 0.38).clamp(0.10, 0.75);
    let min_note_frames = ((config.min_note_ms.max(30.0) * 0.001) * ANNOTATIONS_FPS)
        .round()
        .max(2.0) as usize;

    let mut frames_buf;
    let mut onsets_buf;
    let (frames_ref, onsets_ref) = if config.monophonic {
        frames_buf = activations.frames.clone();
        onsets_buf = activations.onsets.clone();
        suppress_non_dominant_pitches(&mut frames_buf, &mut onsets_buf, activations.n_times);
        (frames_buf.as_slice(), onsets_buf.as_slice())
    } else {
        (activations.frames.as_slice(), activations.onsets.as_slice())
    };

    let mut decoded = output_to_notes_polyphonic(
        frames_ref,
        onsets_ref,
        activations.n_times,
        onset_thresh,
        frame_thresh,
        min_note_frames,
        config.min_hz,
        config.max_hz,
    );
    if config.monophonic {
        decoded = enforce_monophonic_notes(decoded, min_note_frames);
    }

    let step = config.quantize_step_beats;
    for (start_f, end_f, pitch, amplitude) in decoded {
        let start_sec = start_f as f32 / ANNOTATIONS_FPS;
        let end_sec = end_f as f32 / ANNOTATIONS_FPS;
        let start_beat = quantize_beat(start_sec * beats_per_sec, step);
        let raw_dur = ((end_sec - start_sec) * beats_per_sec).max(0.0625);
        let duration_beats = if step > 0.0 {
            quantize_beat(raw_dur, step).max(step)
        } else {
            raw_dur
        };
        let velocity = (0.25 + amplitude * 0.75).clamp(0.15, 1.0);
        out.notes
            .push(NoteEvent::new(pitch, start_beat, duration_beats, velocity));
    }

    out.sort_notes();
    if let Some(last_end) = out.notes.iter().map(NoteEvent::end_beat).reduce(f32::max)
        && last_end > out.length_beats
    {
        out.length_beats = (last_end / 4.0).ceil().max(1.0) * 4.0;
    }
    out
}

/// Suppresses weaker harmonic/overtone bins in each time frame for clean monophonic vocal/lead tracking.
fn suppress_non_dominant_pitches(frames: &mut [f32], onsets: &mut [f32], n_times: usize) {
    for t in 0..n_times {
        let row = t * N_PITCH_BINS;
        let mut best_f = 0usize;
        let mut best_v = 0.0_f32;
        for f in 0..N_PITCH_BINS {
            let v = frames[row + f];
            if v > best_v {
                best_v = v;
                best_f = f;
            }
        }
        if best_v <= 0.05 {
            continue;
        }
        for f in 0..N_PITCH_BINS {
            if f.abs_diff(best_f) > 1 && frames[row + f] < best_v * 0.90 {
                frames[row + f] = 0.0;
                onsets[row + f] *= 0.25;
            }
        }
    }
}

/// Ensures no two decoded notes overlap in time when monophonic mode is active.
fn enforce_monophonic_notes(
    mut notes: Vec<(usize, usize, u8, f32)>,
    min_note_frames: usize,
) -> Vec<(usize, usize, u8, f32)> {
    notes.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.3.total_cmp(&a.3)));
    let mut kept: Vec<(usize, usize, u8, f32)> = Vec::with_capacity(notes.len());
    for (start, end, pitch, amp) in notes {
        if let Some(prev) = kept.last_mut()
            && start < prev.1
        {
            // If this note is clearly a weaker harmonic ghost fully nested inside the stronger note, skip it.
            if end <= prev.1 && amp <= prev.3 * 1.05 {
                continue;
            }
            if amp > prev.3 * 1.15 && start <= prev.0 + min_note_frames {
                *prev = (start, end, pitch, amp);
            } else {
                prev.1 = start;
                if prev.1.saturating_sub(prev.0) < min_note_frames {
                    kept.pop();
                }
                kept.push((start, end, pitch, amp));
            }
        } else {
            kept.push((start, end, pitch, amp));
        }
    }
    kept
}

/// Runs Spotify's Basic Pitch neural network on `clip` and decodes polyphonic MIDI notes.
pub fn transcribe_basic_pitch(clip: &AudioClip, config: &Clip2MidiConfig) -> Result<MidiClip, String> {
    let activations = analyze_basic_pitch(clip)?;
    Ok(decode_basic_pitch(&activations, config))
}

fn run_windowed_inference(
    bp: &BasicPitchModel,
    audio: &[f32],
) -> Result<(Vec<f32>, Vec<f32>, usize), String> {
    let orig_len = audio.len();
    let pad_front = OVERLAP_LEN / 2;
    let mut padded = Vec::with_capacity(pad_front + orig_len + AUDIO_N_SAMPLES);
    padded.resize(pad_front, 0.0);
    padded.extend_from_slice(audio);

    let mut all_frames: Vec<f32> = Vec::new();
    let mut all_onsets: Vec<f32> = Vec::new();
    let mut total_times = 0usize;

    let mut start = 0usize;
    let mut window_buf = vec![0.0_f32; AUDIO_N_SAMPLES];
    while start < padded.len() {
        window_buf.fill(0.0);
        let copy_len = (padded.len() - start).min(AUDIO_N_SAMPLES);
        window_buf[..copy_len].copy_from_slice(&padded[start..start + copy_len]);

        let input = Tensor::from_shape(&[1, AUDIO_N_SAMPLES, 1], &window_buf)
            .map_err(|err| format!("Basic Pitch tensor error: {err}"))?;
        let outputs = bp
            .plan
            .run(tvec!(input.into()))
            .map_err(|err| format!("Basic Pitch inference error: {err}"))?;

        let note_view = outputs[bp.note_idx]
            .to_array_view::<f32>()
            .map_err(|err| format!("Basic Pitch note extract error: {err}"))?;
        let onset_view = outputs[bp.onset_idx]
            .to_array_view::<f32>()
            .map_err(|err| format!("Basic Pitch onset extract error: {err}"))?;

        let shape = note_view.shape();
        if shape.len() != 3 || shape[2] != N_PITCH_BINS {
            return Err(format!("Unexpected Basic Pitch output shape: {shape:?}"));
        }
        let n_chunk_frames = shape[1];
        let keep_start = HALF_OVERLAP.min(n_chunk_frames);
        let keep_end = n_chunk_frames.saturating_sub(HALF_OVERLAP).max(keep_start);

        let note_slice = note_view
            .as_slice()
            .ok_or_else(|| "Non-contiguous Basic Pitch note tensor".to_owned())?;
        let onset_slice = onset_view
            .as_slice()
            .ok_or_else(|| "Non-contiguous Basic Pitch onset tensor".to_owned())?;

        all_frames.extend_from_slice(&note_slice[keep_start * N_PITCH_BINS..keep_end * N_PITCH_BINS]);
        all_onsets
            .extend_from_slice(&onset_slice[keep_start * N_PITCH_BINS..keep_end * N_PITCH_BINS]);
        total_times += keep_end - keep_start;

        if start + AUDIO_N_SAMPLES >= padded.len() {
            break;
        }
        start += HOP_SIZE;
    }

    let expected_times = ((orig_len as f64) * (f64::from(ANNOTATIONS_FPS) / f64::from(AUDIO_SAMPLE_RATE)))
        .floor()
        .max(1.0) as usize;
    let final_times = total_times.min(expected_times);
    all_frames.truncate(final_times * N_PITCH_BINS);
    all_onsets.truncate(final_times * N_PITCH_BINS);
    Ok((all_frames, all_onsets, final_times))
}

/// Anti-aliased windowed-sinc resampler converting mono audio to 22,050 Hz.
fn resample_mono(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    if src_rate == dst_rate {
        return input.to_vec();
    }
    let ratio = f64::from(dst_rate) / f64::from(src_rate);
    let out_len = ((input.len() as f64) * ratio).round().max(1.0) as usize;
    let cutoff = ratio.min(1.0) * 0.92;
    let taps = if ratio < 1.0 {
        ((6.0 / ratio).ceil() as isize).clamp(6, 24)
    } else {
        6
    };

    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 / ratio;
        let center = src_pos.floor() as isize;
        let mut acc = 0.0_f64;
        let mut weight_sum = 0.0_f64;
        for k in -taps..=taps {
            let idx = center + k;
            if idx < 0 || idx >= input.len() as isize {
                continue;
            }
            let x = src_pos - idx as f64;
            let sinc = if x.abs() < 1e-8 {
                cutoff
            } else {
                let px = f64::from(PI) * x;
                (px * cutoff).sin() / px
            };
            // Hann window over [-taps, taps]
            let w_arg = (x / taps as f64).clamp(-1.0, 1.0);
            let window = 0.5 * (1.0 + (f64::from(PI) * w_arg).cos());
            let w = sinc * window;
            acc += f64::from(input[idx as usize]) * w;
            weight_sum += w;
        }
        out.push(if weight_sum.abs() > 1e-9 {
            (acc / weight_sum) as f32
        } else {
            0.0
        });
    }
    out
}

/// Port of Spotify `basic_pitch/note_creation.py::output_to_notes_polyphonic`
/// including `get_infered_onsets` and `melodia_trick`.
#[allow(clippy::too_many_arguments)]
fn output_to_notes_polyphonic(
    frames_in: &[f32],
    onsets_in: &[f32],
    n_times: usize,
    onset_thresh: f32,
    frame_thresh: f32,
    min_note_len: usize,
    min_hz: f32,
    max_hz: f32,
) -> Vec<(usize, usize, u8, f32)> {
    let mut frames = frames_in.to_vec();
    let mut onsets = onsets_in.to_vec();

    // Frequency range mask.
    let min_idx = if min_hz > 0.0 {
        (hz_to_midi_f32(min_hz).floor() as i32 - i32::from(MIDI_OFFSET)).clamp(0, N_PITCH_BINS as i32)
            as usize
    } else {
        0
    };
    let max_idx = if max_hz > 0.0 {
        (hz_to_midi_f32(max_hz).ceil() as i32 - i32::from(MIDI_OFFSET) + 1)
            .clamp(0, N_PITCH_BINS as i32) as usize
    } else {
        N_PITCH_BINS
    };
    for t in 0..n_times {
        let row = t * N_PITCH_BINS;
        for f in 0..min_idx {
            frames[row + f] = 0.0;
            onsets[row + f] = 0.0;
        }
        for f in max_idx..N_PITCH_BINS {
            frames[row + f] = 0.0;
            onsets[row + f] = 0.0;
        }
    }

    // Infer additional onsets from sharp frame activation rises (n_diff = 2).
    let onsets = get_inferred_onsets(&onsets, &frames, n_times);

    let mut remaining_energy = frames.clone();
    let mut notes: Vec<(usize, usize, u8, f32)> = Vec::new();

    // Pass 1: Local time maxima in onset activations, processed latest-first.
    let mut peaks = Vec::new();
    for t in 1..n_times.saturating_sub(1) {
        let prev_row = (t - 1) * N_PITCH_BINS;
        let cur_row = t * N_PITCH_BINS;
        let next_row = (t + 1) * N_PITCH_BINS;
        for f in 0..N_PITCH_BINS {
            let v = onsets[cur_row + f];
            if v >= onset_thresh && v >= onsets[prev_row + f] && v >= onsets[next_row + f] {
                peaks.push((t, f));
            }
        }
    }
    peaks.reverse();

    for (note_start_idx, freq_idx) in peaks {
        if note_start_idx >= n_times.saturating_sub(1) {
            continue;
        }
        let mut i = note_start_idx + 1;
        let mut below = 0usize;
        while i < n_times.saturating_sub(1) && below < ENERGY_TOL {
            if remaining_energy[i * N_PITCH_BINS + freq_idx] < frame_thresh {
                below += 1;
            } else {
                below = 0;
            }
            i += 1;
        }
        i = i.saturating_sub(below);
        if i <= note_start_idx + min_note_len {
            continue;
        }

        let mut amp_sum = 0.0_f32;
        for t in note_start_idx..i {
            let row = t * N_PITCH_BINS;
            amp_sum += frames[row + freq_idx];
            remaining_energy[row + freq_idx] = 0.0;
            if freq_idx > 0 {
                remaining_energy[row + freq_idx - 1] = 0.0;
            }
            if freq_idx + 1 < N_PITCH_BINS {
                remaining_energy[row + freq_idx + 1] = 0.0;
            }
        }
        let amplitude = amp_sum / (i - note_start_idx) as f32;
        notes.push((note_start_idx, i, freq_idx as u8 + MIDI_OFFSET, amplitude));
    }

    // Pass 2: Melodia trick — extract sustained notes without crisp onsets (e.g. legato humming).
    loop {
        let mut best_val = 0.0_f32;
        let mut best_t = 0usize;
        let mut best_f = 0usize;
        for t in 0..n_times {
            let row = t * N_PITCH_BINS;
            for f in 0..N_PITCH_BINS {
                let v = remaining_energy[row + f];
                if v > best_val {
                    best_val = v;
                    best_t = t;
                    best_f = f;
                }
            }
        }
        if best_val <= frame_thresh {
            break;
        }
        remaining_energy[best_t * N_PITCH_BINS + best_f] = 0.0;

        // Forward pass
        let mut i = best_t + 1;
        let mut below = 0usize;
        while i < n_times.saturating_sub(1) && below < ENERGY_TOL {
            let row = i * N_PITCH_BINS;
            let v = remaining_energy[row + best_f];
            if v < frame_thresh {
                below += 1;
            } else {
                below = 0;
            }
            remaining_energy[row + best_f] = 0.0;
            if best_f + 1 < N_PITCH_BINS && remaining_energy[row + best_f + 1] < v {
                remaining_energy[row + best_f + 1] = 0.0;
            }
            if best_f > 0 && remaining_energy[row + best_f - 1] < v {
                remaining_energy[row + best_f - 1] = 0.0;
            }
            i += 1;
        }
        let end_idx = i.saturating_sub(below);

        // Backward pass
        let mut j = best_t;
        let mut back_below = 0usize;
        while j > 0 && back_below < ENERGY_TOL {
            j -= 1;
            let row = j * N_PITCH_BINS;
            let v = remaining_energy[row + best_f];
            if v < frame_thresh {
                back_below += 1;
            } else {
                back_below = 0;
            }
            remaining_energy[row + best_f] = 0.0;
            if best_f + 1 < N_PITCH_BINS && remaining_energy[row + best_f + 1] < v {
                remaining_energy[row + best_f + 1] = 0.0;
            }
            if best_f > 0 && remaining_energy[row + best_f - 1] < v {
                remaining_energy[row + best_f - 1] = 0.0;
            }
        }
        let start_idx = (j + back_below).min(best_t);

        if end_idx <= start_idx + min_note_len {
            continue;
        }
        let mut amp_sum = 0.0_f32;
        for t in start_idx..end_idx {
            amp_sum += frames[t * N_PITCH_BINS + best_f];
        }
        let amplitude = amp_sum / (end_idx - start_idx) as f32;
        notes.push((start_idx, end_idx, best_f as u8 + MIDI_OFFSET, amplitude));
    }

    notes
}

fn get_inferred_onsets(onsets: &[f32], frames: &[f32], n_times: usize) -> Vec<f32> {
    let mut min_diff = vec![f32::INFINITY; frames.len()];
    for n in 1..=2usize {
        for t in 0..n_times {
            let row = t * N_PITCH_BINS;
            let start_prev = t.saturating_sub(n);
            for f in 0..N_PITCH_BINS {
                let mut prev_max = 0.0_f32;
                for pt in start_prev..t {
                    prev_max = prev_max.max(frames[pt * N_PITCH_BINS + f]);
                }
                let diff = if t < n {
                    0.0
                } else {
                    (frames[row + f] - prev_max).max(0.0)
                };
                min_diff[row + f] = min_diff[row + f].min(diff);
            }
        }
    }

    let max_onset = onsets.iter().copied().fold(0.0_f32, f32::max);
    let max_diff = min_diff
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(0.0_f32, f32::max);
    let scale = if max_diff > 1e-7 {
        max_onset / max_diff
    } else {
        0.0
    };

    onsets
        .iter()
        .zip(&min_diff)
        .map(|(&o, &d)| o.max(if d.is_finite() { d * scale } else { 0.0 }))
        .collect()
}

fn quantize_beat(beat: f32, step: f32) -> f32 {
    if step <= 0.0 {
        beat.max(0.0)
    } else {
        ((beat / step).round() * step).max(0.0)
    }
}
