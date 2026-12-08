use std::f32::consts::TAU;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use engine::audio::{
    Adsr, AudioClip, Clip2MidiConfig, ConversionMode, Instrument, MidiClip, NoteEvent,
    PreviewSynth, SamplerInstrument, SamplerMode, SamplerPatch, convert_clip_to_midi,
    detect_onsets, detect_pitch_yin, hz_to_midi_f32, is_midi_clip, is_sampler_patch, is_wav,
    midi_to_hz, note_name,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("sycho-{tag}-{}-{now}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sine_segment(sample_rate: u32, hz: f32, secs: f32, amp: f32) -> Vec<f32> {
    let count = (sample_rate as f32 * secs).round() as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            (t * hz * TAU).sin() * amp
        })
        .collect()
}

#[test]
fn audio_clip_wav_roundtrip_and_dsp_cleanup() {
    let dir = TempDir::new("wav-rt");
    let path = dir.0.join("take.wav");
    assert!(is_wav(&path));

    let sr = 44_100;
    let mut raw: Vec<f32> = sine_segment(sr, 440.0, 0.25, 0.3)
        .into_iter()
        .map(|s| s + 0.15) // DC offset
        .collect();
    let mut clip = AudioClip::from_mono(sr, raw.clone())
        .with_tempo(Some(engine::audio::TempoMeta::new(112.0, 3)));
    clip.remove_dc_offset();
    let mean = clip.samples.iter().copied().sum::<f32>() / clip.samples.len() as f32;
    assert!(mean.abs() < 1e-3);

    clip.normalize(0.8);
    assert!((clip.peak() - 0.8).abs() < 1e-3);

    clip.apply_fade(5.0);
    assert!(clip.samples[0].abs() < 1e-4);
    assert!(clip.samples.last().unwrap().abs() < 1e-4);

    clip.write_wav(&path).unwrap();
    let loaded = AudioClip::read_wav(&path).unwrap();
    assert_eq!(loaded.sample_rate, sr);
    assert_eq!(loaded.channels, 1);
    assert_eq!(loaded.samples.len(), clip.samples.len());
    assert!((loaded.peak() - clip.peak()).abs() < 1e-4);
    assert_eq!(loaded.tempo, Some(engine::audio::TempoMeta::new(112.0, 3)));

    let trimmed = loaded.trimmed(0.25, 0.75);
    assert!(trimmed.frame_count() <= loaded.frame_count() / 2 + 2);
    assert_eq!(loaded.peaks(32).len(), 32);
    raw.clear();
}

#[test]
fn midi_clip_and_sampler_patch_json_roundtrip() {
    let dir = TempDir::new("midi-rt");
    let midi_path = dir.0.join("melody.midi.json");
    let patch_path = dir.0.join("lead.sampler.json");
    assert!(is_midi_clip(&midi_path));
    assert!(is_sampler_patch(&patch_path));
    assert_eq!(note_name(60), "C4");
    assert_eq!(note_name(69), "A4");
    assert!((midi_to_hz(69) - 440.0).abs() < 1e-3);
    assert!((hz_to_midi_f32(440.0) - 69.0).abs() < 1e-3);

    let mut midi = MidiClip::new(128.0, 4.0);
    midi.add_note(NoteEvent::new(64, 1.0, 0.5, 0.8));
    midi.add_note(NoteEvent::new(60, 0.0, 1.0, 0.9));
    midi.write_json(&midi_path).unwrap();
    let restored = MidiClip::read_json(&midi_path).unwrap();
    assert_eq!(restored.bpm, 128.0);
    assert_eq!(restored.notes.len(), 2);
    assert_eq!(restored.notes[0].pitch, 60);
    assert_eq!(restored.notes[1].pitch, 64);

    let patch = SamplerPatch {
        clip_path: Some(PathBuf::from("take.wav")),
        root_note: 62,
        trim_start: 0.05,
        trim_end: 0.95,
        mode: SamplerMode::Sliced,
        slices: vec![0.05, 0.4, 0.7],
        adsr: Adsr::default(),
        gain: 0.9,
    };
    patch.write_json(&patch_path).unwrap();
    let loaded_patch = SamplerPatch::read_json(&patch_path).unwrap();
    assert_eq!(loaded_patch, patch);
}

#[test]
fn clip2midi_detects_monophonic_melody_and_percussive_onsets() {
    let sr = 44_100;
    // 1. Melody: A4 (69, 440Hz) for 0.4s, brief silence, then C5 (72, 523.25Hz) for 0.4s.
    let mut melody_samples = sine_segment(sr, 440.0, 0.40, 0.7);
    melody_samples.extend(vec![0.0; (sr as f32 * 0.10) as usize]);
    melody_samples.extend(sine_segment(sr, midi_to_hz(72), 0.40, 0.7));
    let melody_clip = AudioClip::from_mono(sr, melody_samples);

    let (hz, conf) = detect_pitch_yin(&melody_clip.samples[1000..3048], sr, 70.0, 1200.0).unwrap();
    assert!((hz - 440.0).abs() < 3.0, "expected ~440Hz, got {hz}");
    assert!(conf > 0.9);

    let midi = convert_clip_to_midi(
        &melody_clip,
        &Clip2MidiConfig {
            mode: ConversionMode::Melody,
            bpm: 120.0,
            threshold: 0.15,
            min_note_ms: 80.0,
            quantize_step_beats: 0.0,
            ..Clip2MidiConfig::default()
        },
    );
    assert_eq!(midi.notes.len(), 2, "notes: {:?}", midi.notes);
    assert_eq!(midi.notes[0].pitch, 69);
    assert_eq!(midi.notes[1].pitch, 72);

    // 2. Percussive: 3 decaying bursts separated by 0.25s.
    let mut drums = vec![0.0_f32; sr as usize];
    for hit in 0..3 {
        let start = (hit * sr as usize) / 4 + 1000;
        for i in 0..1500 {
            let env = (-(i as f32) / 300.0).exp();
            drums[start + i] = ((i as f32 * 0.35).sin()) * env;
        }
    }
    let onsets = detect_onsets(&drums, sr, 0.15, 80.0);
    assert_eq!(onsets.len(), 3, "onsets: {onsets:?}");
    let drum_clip = AudioClip::from_mono(sr, drums);
    let drum_midi = convert_clip_to_midi(
        &drum_clip,
        &Clip2MidiConfig {
            mode: ConversionMode::Percussive,
            bpm: 120.0,
            threshold: 0.15,
            min_note_ms: 80.0,
            quantize_step_beats: 0.25,
            ..Clip2MidiConfig::default()
        },
    );
    assert_eq!(drum_midi.notes.len(), 3);
}

#[test]
fn preview_synth_and_sampler_render_audio_and_release() {
    let sr = 44_100;
    let mut synth = PreviewSynth::default();
    synth.note_on(60, 0.8);
    let mut buf = vec![0.0_f32; 1024];
    synth.render(&mut buf, sr);
    let active_peak = buf.iter().fold(0.0_f32, |a, &s| a.max(s.abs()));
    assert!(active_peak > 0.05);

    synth.note_off(60);
    for _ in 0..20 {
        buf.fill(0.0);
        synth.render(&mut buf, sr);
    }
    let tail_peak = buf.iter().fold(0.0_f32, |a, &s| a.max(s.abs()));
    assert!(tail_peak < 1e-3);

    // Sampler pitched + auto-sliced modes
    let clip = Arc::new(AudioClip::from_mono(sr, sine_segment(sr, 261.63, 0.3, 0.8)));
    let mut patch = SamplerPatch::default();
    patch.root_note = 60;
    let mut sampler = SamplerInstrument::new(Some(Arc::clone(&clip)), patch.clone());
    sampler.note_on(72, 0.9); // +1 octave
    buf.fill(0.0);
    sampler.render(&mut buf, sr);
    let sampler_peak = buf.iter().fold(0.0_f32, |a, &s| a.max(s.abs()));
    assert!(sampler_peak > 0.1);

    patch.mode = SamplerMode::Sliced;
    patch.slices = vec![0.0, 0.5];
    sampler.set_state(Some(clip), patch);
    sampler.note_on(49, 0.9); // triggers second slice
    buf.fill(0.0);
    sampler.render(&mut buf, sr);
    assert!(buf.iter().fold(0.0_f32, |a, &s| a.max(s.abs())) > 0.1);
}

#[test]
fn tuner_detects_ukulele_strings_and_cent_deviation() {
    let sr = 44_100;
    // Exact A4 (440 Hz) -> string 3 in GCEA ukulele tuning, within ±2 cents.
    let a4 = sine_segment(sr, 440.0, 0.08, 0.5);
    let reading = engine::audio::analyze_tuner_frame(&a4, sr).expect("A4 detected");
    assert_eq!(reading.midi_note, 69);
    assert!(reading.in_tune(), "expected A4 in tune, got {}c", reading.cents);
    let (idx, target, cents) = engine::audio::TuningPreset::UkuleleGcea
        .nearest_string(reading.hz)
        .unwrap();
    assert_eq!(idx, 3);
    assert_eq!(target, 69);
    assert!(cents.abs() < 3.0);

    // Slightly flat G4 (~389.5 Hz, ~-11 cents from 392.0 Hz) -> string 0 in GCEA.
    let flat_g4 = sine_segment(sr, 389.5, 0.08, 0.5);
    let reading = engine::audio::analyze_tuner_frame(&flat_g4, sr).expect("G4 detected");
    assert_eq!(reading.midi_note, 67);
    assert!(reading.cents < -5.0 && reading.cents > -20.0);
    let (idx, target, _) = engine::audio::TuningPreset::UkuleleGcea
        .nearest_string(reading.hz)
        .unwrap();
    assert_eq!(idx, 0);
    assert_eq!(target, 67);
}

#[cfg(feature = "ml-pitch")]
#[test]
fn basic_pitch_ml_transcribes_melody_and_polyphonic_chords() {
    let sr = 44_100;
    // Synthesize a harmonic-rich (piano-like) C-major chord: C4 (60), E4 (64), G4 (67)
    // followed by a brief gap and A4 (69).
    let synth_tone = |pitches: &[u8], secs: f32| -> Vec<f32> {
        let count = (sr as f32 * secs).round() as usize;
        (0..count)
            .map(|i| {
                let t = i as f32 / sr as f32;
                let env = (t / 0.015).min(1.0) * (-t * 2.2).exp().max(0.25);
                let mut sum = 0.0_f32;
                for &p in pitches {
                    let f = midi_to_hz(p);
                    sum += (t * f * TAU).sin()
                        + 0.45 * (t * f * 2.0 * TAU).sin()
                        + 0.2 * (t * f * 3.0 * TAU).sin();
                }
                (sum / pitches.len() as f32) * 0.45 * env
            })
            .collect()
    };

    let mut samples = vec![0.0_f32; sr as usize / 10];
    samples.extend(synth_tone(&[60, 64, 67], 0.7));
    samples.extend(vec![0.0_f32; sr as usize / 5]);
    samples.extend(synth_tone(&[69], 0.6));
    samples.extend(vec![0.0_f32; sr as usize / 5]);

    let clip = AudioClip::from_mono(sr, samples);
    let activations = engine::audio::analyze_basic_pitch(&clip)
        .expect("Basic Pitch ONNX inference should succeed");

    // Polyphonic decode detects all 3 notes of the C-major triad + A4.
    let poly_midi = engine::audio::decode_basic_pitch(
        &activations,
        &Clip2MidiConfig {
            mode: ConversionMode::BasicPitch,
            bpm: 120.0,
            threshold: 0.14,
            min_note_ms: 80.0,
            quantize_step_beats: 0.0,
            monophonic: false,
            ..Clip2MidiConfig::default()
        },
    );
    let pitches: std::collections::BTreeSet<u8> = poly_midi.notes.iter().map(|n| n.pitch).collect();
    assert!(
        pitches.contains(&60) && pitches.contains(&64) && pitches.contains(&67),
        "expected C-major triad (60, 64, 67), got pitches: {pitches:?}, notes: {:?}",
        poly_midi.notes
    );
    assert!(
        pitches.contains(&69),
        "expected A4 (69), got pitches: {pitches:?}, notes: {:?}",
        poly_midi.notes
    );

    // Monophonic decode enforces strictly non-overlapping notes.
    let mono_midi = engine::audio::decode_basic_pitch(
        &activations,
        &Clip2MidiConfig {
            monophonic: true,
            quantize_step_beats: 0.0,
            ..Clip2MidiConfig::default()
        },
    );
    assert!(!mono_midi.notes.is_empty());
    for pair in mono_midi.notes.windows(2) {
        assert!(
            pair[0].end_beat() <= pair[1].start_beat + 1e-3,
            "monophonic notes should not overlap: {:?}",
            mono_midi.notes
        );
    }

    // Heatmap downsamples activations cleanly for Clip2MIDI observability.
    let map = activations.heatmap(64, 48, 84);
    assert_eq!(map.cols, 64);
    assert_eq!(map.rows, 37);
    assert!(map.values.iter().copied().fold(0.0_f32, f32::max) > 0.5);
}
