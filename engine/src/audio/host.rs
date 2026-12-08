use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

use super::clip::AudioClip;
use super::midi::MidiClip;
use super::synth::{Instrument, PreviewSynth};

/// Lock-free single-producer single-consumer f32 ring buffer (zero `unsafe`).
pub(crate) struct SampleRingBuffer {
    slots: Box<[AtomicU32]>,
    mask: usize,
    read: AtomicUsize,
    write: AtomicUsize,
}

impl SampleRingBuffer {
    pub(crate) fn with_power_of_two_capacity(capacity: usize) -> Self {
        let cap = capacity.max(64).next_power_of_two();
        let slots: Vec<AtomicU32> = (0..cap).map(|_| AtomicU32::new(0)).collect();
        Self {
            slots: slots.into_boxed_slice(),
            mask: cap - 1,
            read: AtomicUsize::new(0),
            write: AtomicUsize::new(0),
        }
    }

    pub(crate) fn push(&self, sample: f32) -> bool {
        let write = self.write.load(Ordering::Relaxed);
        let read = self.read.load(Ordering::Acquire);
        if write.wrapping_sub(read) > self.mask {
            return false;
        }
        self.slots[write & self.mask].store(sample.to_bits(), Ordering::Relaxed);
        self.write.store(write.wrapping_add(1), Ordering::Release);
        true
    }

    pub(crate) fn drain_into(&self, out: &mut Vec<f32>) -> usize {
        let mut read = self.read.load(Ordering::Relaxed);
        let write = self.write.load(Ordering::Acquire);
        let count = write.wrapping_sub(read);
        out.reserve(count);
        for _ in 0..count {
            let bits = self.slots[read & self.mask].load(Ordering::Relaxed);
            out.push(f32::from_bits(bits));
            read = read.wrapping_add(1);
        }
        self.read.store(read, Ordering::Release);
        count
    }
}

enum EngineCommand {
    PlayClip {
        clip: Arc<AudioClip>,
        start_frac: f32,
        end_frac: f32,
    },
    StopClip,
    SetInstrument {
        id: u64,
        instrument: Box<dyn Instrument>,
    },
    UpsertInstrument {
        id: u64,
        create: Box<dyn FnOnce() -> Box<dyn Instrument> + Send>,
        update: Box<dyn FnOnce(&mut dyn Instrument) + Send>,
    },
    RemoveInstrument(u64),
    NoteOn {
        targets: Vec<u64>,
        pitch: u8,
        velocity: f32,
    },
    NoteOff {
        targets: Vec<u64>,
        pitch: u8,
    },
    PlayMidi {
        panel_id: u64,
        clip: MidiClip,
        targets: Vec<u64>,
        looping: bool,
    },
    StopMidi,
}

struct ClipPlayback {
    clip: Arc<AudioClip>,
    position: f64,
    end_frame: f64,
}

struct MidiPlayback {
    panel_id: u64,
    clip: MidiClip,
    targets: Vec<u64>,
    looping: bool,
    beat: f64,
    active_notes: Vec<(u8, f64)>, // (pitch, end_beat)
}

struct AudioEngineState {
    sample_rate: u32,
    commands: Receiver<EngineCommand>,
    preview_synth: PreviewSynth,
    instruments: BTreeMap<u64, Box<dyn Instrument>>,
    clip_playback: Option<ClipPlayback>,
    midi_playback: Option<MidiPlayback>,
    clip_playhead_bits: Arc<AtomicU32>,
    midi_panel_id: Arc<AtomicU64>,
    midi_playhead_bits: Arc<AtomicU32>,
    mono_scratch: Vec<f32>,
}

impl AudioEngineState {
    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.commands.try_recv() {
            match cmd {
                EngineCommand::PlayClip {
                    clip,
                    start_frac,
                    end_frac,
                } => {
                    let frames = clip.frame_count();
                    if frames >= 2 {
                        let start = (start_frac.clamp(0.0, 0.99) * frames as f32) as f64;
                        let end = (end_frac.clamp(0.01, 1.0) * frames as f32)
                            .max(start as f32 + 1.0)
                            .min(frames as f32) as f64;
                        self.clip_playback = Some(ClipPlayback {
                            clip,
                            position: start,
                            end_frame: end,
                        });
                    }
                }
                EngineCommand::StopClip => {
                    self.clip_playback = None;
                    self.clip_playhead_bits
                        .store(f32::NAN.to_bits(), Ordering::Relaxed);
                }
                EngineCommand::SetInstrument { id, instrument } => {
                    self.instruments.insert(id, instrument);
                }
                EngineCommand::UpsertInstrument { id, create, update } => {
                    let inst = self.instruments.entry(id).or_insert_with(create);
                    update(inst.as_mut());
                }
                EngineCommand::RemoveInstrument(id) => {
                    self.instruments.remove(&id);
                }
                EngineCommand::NoteOn {
                    targets,
                    pitch,
                    velocity,
                } => self.trigger_note(&targets, pitch, velocity),
                EngineCommand::NoteOff { targets, pitch } => self.release_note(&targets, pitch),
                EngineCommand::PlayMidi {
                    panel_id,
                    clip,
                    targets,
                    looping,
                } => {
                    self.stop_midi();
                    self.midi_panel_id.store(panel_id, Ordering::Relaxed);
                    self.midi_playhead_bits
                        .store(0.0_f32.to_bits(), Ordering::Relaxed);
                    self.midi_playback = Some(MidiPlayback {
                        panel_id,
                        clip,
                        targets,
                        looping,
                        beat: 0.0,
                        active_notes: Vec::new(),
                    });
                }
                EngineCommand::StopMidi => self.stop_midi(),
            }
        }
    }

    fn trigger_note(&mut self, targets: &[u64], pitch: u8, velocity: f32) {
        let mut routed = false;
        for id in targets {
            if let Some(inst) = self.instruments.get_mut(id) {
                inst.note_on(pitch, velocity);
                routed = true;
            }
        }
        if !routed {
            self.preview_synth.note_on(pitch, velocity);
        }
    }

    fn release_note(&mut self, targets: &[u64], pitch: u8) {
        let mut routed = false;
        for id in targets {
            if let Some(inst) = self.instruments.get_mut(id) {
                inst.note_off(pitch);
                routed = true;
            }
        }
        if !routed {
            self.preview_synth.note_off(pitch);
        }
    }

    fn stop_midi(&mut self) {
        if let Some(active) = self.midi_playback.take() {
            for (pitch, _) in active.active_notes {
                self.release_note(&active.targets, pitch);
            }
        }
        self.midi_panel_id.store(0, Ordering::Relaxed);
        self.midi_playhead_bits
            .store(f32::NAN.to_bits(), Ordering::Relaxed);
    }

    fn render_frames(&mut self, out: &mut [f32], channels: usize) {
        self.drain_commands();
        let frames = out.len() / channels.max(1);
        if self.mono_scratch.len() < frames {
            self.mono_scratch.resize(frames, 0.0);
        }
        self.mono_scratch[..frames].fill(0.0);

        // 1. Advance MIDI sequencer in small sub-blocks (~64 samples = ~1.3ms precision).
        if self.midi_playback.is_some() {
            let mut offset = 0;
            while offset < frames {
                let block = (frames - offset).min(64);
                self.step_midi(block);
                let slice = &mut self.mono_scratch[offset..offset + block];
                self.preview_synth.render(slice, self.sample_rate);
                for inst in self.instruments.values_mut() {
                    inst.render(slice, self.sample_rate);
                }
                offset += block;
            }
        } else {
            let mono = &mut self.mono_scratch[..frames];
            self.preview_synth.render(mono, self.sample_rate);
            for inst in self.instruments.values_mut() {
                inst.render(mono, self.sample_rate);
            }
        }

        // 2. Mix active one-shot clip preview.
        let mono = &mut self.mono_scratch[..frames];
        if let Some(preview) = &mut self.clip_playback {
            let clip_frames = preview.clip.frame_count();
            let clip_ch = usize::from(preview.clip.channels.max(1));
            let step = f64::from(preview.clip.sample_rate) / f64::from(self.sample_rate.max(1));
            let mut finished = false;
            for sample in mono.iter_mut() {
                if preview.position >= preview.end_frame - 1.0 || clip_frames < 2 {
                    finished = true;
                    break;
                }
                let idx = preview.position.floor() as usize;
                let frac = (preview.position - idx as f64) as f32;
                let next_idx = (idx + 1).min(clip_frames - 1);
                let s0 = clip_mono_at(&preview.clip.samples, clip_ch, idx);
                let s1 = clip_mono_at(&preview.clip.samples, clip_ch, next_idx);
                *sample += (s0 + (s1 - s0) * frac) * 0.9;
                preview.position += step;
            }
            if finished {
                self.clip_playback = None;
                self.clip_playhead_bits
                    .store(f32::NAN.to_bits(), Ordering::Relaxed);
            } else {
                let frac = (preview.position / clip_frames.max(1) as f64) as f32;
                self.clip_playhead_bits
                    .store(frac.to_bits(), Ordering::Relaxed);
            }
        }

        // 3. Soft master limiter & fan-out to output channels.
        for (i, &s) in mono.iter().enumerate() {
            let limited = (s * 0.85).tanh();
            let base = i * channels;
            for c in 0..channels {
                out[base + c] = limited;
            }
        }
    }

    fn step_midi(&mut self, block_frames: usize) {
        let Some(mut pb) = self.midi_playback.take() else {
            return;
        };
        let bpm = pb.clip.bpm.clamp(30.0, 300.0);
        let beats_per_sample = f64::from(bpm) / (60.0 * f64::from(self.sample_rate.max(1)));
        let prev_beat = pb.beat;
        let next_beat = prev_beat + block_frames as f64 * beats_per_sample;
        let length = f64::from(pb.clip.length_beats.max(1.0));

        // Release notes whose end_beat fell in [prev_beat, next_beat).
        let mut remaining = Vec::with_capacity(pb.active_notes.len());
        for (pitch, end_beat) in pb.active_notes.drain(..) {
            if end_beat <= next_beat {
                self.release_note(&pb.targets, pitch);
            } else {
                remaining.push((pitch, end_beat));
            }
        }
        pb.active_notes = remaining;

        // Trigger notes whose start_beat fell in [prev_beat, next_beat).
        for note in &pb.clip.notes {
            let start = f64::from(note.start_beat);
            let triggered = if prev_beat == 0.0 {
                start >= 0.0 && start < next_beat
            } else {
                start >= prev_beat && start < next_beat
            };
            if triggered {
                self.trigger_note(&pb.targets, note.pitch, note.velocity);
                pb.active_notes.push((note.pitch, f64::from(note.end_beat())));
            }
        }

        if next_beat >= length {
            if pb.looping {
                for (pitch, _) in pb.active_notes.drain(..) {
                    self.release_note(&pb.targets, pitch);
                }
                pb.beat = 0.0;
                self.midi_playhead_bits
                    .store(0.0_f32.to_bits(), Ordering::Relaxed);
                self.midi_playback = Some(pb);
            } else {
                for (pitch, _) in pb.active_notes.drain(..) {
                    self.release_note(&pb.targets, pitch);
                }
                self.midi_panel_id.store(0, Ordering::Relaxed);
                self.midi_playhead_bits
                    .store(f32::NAN.to_bits(), Ordering::Relaxed);
            }
        } else {
            pb.beat = next_beat;
            self.midi_panel_id.store(pb.panel_id, Ordering::Relaxed);
            self.midi_playhead_bits
                .store((next_beat as f32).to_bits(), Ordering::Relaxed);
            self.midi_playback = Some(pb);
        }
    }
}

fn clip_mono_at(samples: &[f32], channels: usize, frame: usize) -> f32 {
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

struct ActiveRecording {
    _stream: Stream,
    ring: Arc<SampleRingBuffer>,
    sample_rate: u32,
    samples: Vec<f32>,
    peak_bits: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
}

/// Shared real-time audio engine hosting one output stream and one optional mic capture stream.
pub struct AudioHost {
    _output_stream: Option<Stream>,
    commands: Option<Sender<EngineCommand>>,
    recording: Option<ActiveRecording>,
    clip_playhead_bits: Arc<AtomicU32>,
    midi_panel_id: Arc<AtomicU64>,
    midi_playhead_bits: Arc<AtomicU32>,
    output_error: Option<String>,
}

impl Default for AudioHost {
    fn default() -> Self {
        Self::new()
    }
}

impl AudioHost {
    pub fn new() -> Self {
        let clip_playhead_bits = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        let midi_panel_id = Arc::new(AtomicU64::new(0));
        let midi_playhead_bits = Arc::new(AtomicU32::new(f32::NAN.to_bits()));
        match start_output_stream(
            Arc::clone(&clip_playhead_bits),
            Arc::clone(&midi_panel_id),
            Arc::clone(&midi_playhead_bits),
        ) {
            Ok((stream, commands)) => Self {
                _output_stream: Some(stream),
                commands: Some(commands),
                recording: None,
                clip_playhead_bits,
                midi_panel_id,
                midi_playhead_bits,
                output_error: None,
            },
            Err(err) => Self {
                _output_stream: None,
                commands: None,
                recording: None,
                clip_playhead_bits,
                midi_panel_id,
                midi_playhead_bits,
                output_error: Some(err),
            },
        }
    }

    pub fn output_error(&self) -> Option<&str> {
        self.output_error.as_deref()
    }

    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }

    pub fn start_recording(&mut self) -> Result<(), String> {
        if self.recording.is_some() {
            return Ok(());
        }
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "No microphone input device found".to_owned())?;
        let supported = device
            .default_input_config()
            .map_err(|err| format!("Could not read microphone format: {err}"))?;
        let sample_rate = supported.sample_rate().0.max(1);
        let channels = usize::from(supported.channels().max(1));
        let config: StreamConfig = supported.clone().into();
        let ring = Arc::new(SampleRingBuffer::with_power_of_two_capacity(
            sample_rate as usize * 4,
        ));
        let peak_bits = Arc::new(AtomicU32::new(0.0_f32.to_bits()));
        let active = Arc::new(AtomicBool::new(true));

        let stream = build_input_stream(
            &device,
            &config,
            supported.sample_format(),
            channels,
            Arc::clone(&ring),
            Arc::clone(&peak_bits),
            Arc::clone(&active),
        )?;
        stream
            .play()
            .map_err(|err| format!("Could not start microphone capture: {err}"))?;
        self.recording = Some(ActiveRecording {
            _stream: stream,
            ring,
            sample_rate,
            samples: Vec::with_capacity(sample_rate as usize * 4),
            peak_bits,
            active,
        });
        Ok(())
    }

    /// Drains newly recorded audio from the lock-free capture ring buffer.
    pub fn poll_recording(&mut self) -> bool {
        let Some(rec) = &mut self.recording else {
            return false;
        };
        rec.ring.drain_into(&mut rec.samples) > 0
    }

    pub fn input_level(&self) -> f32 {
        self.recording
            .as_ref()
            .map_or(0.0, |rec| f32::from_bits(rec.peak_bits.load(Ordering::Relaxed)))
    }

    pub fn recording_duration_secs(&self) -> f64 {
        self.recording
            .as_ref()
            .map_or(0.0, |rec| rec.samples.len() as f64 / f64::from(rec.sample_rate))
    }

    pub fn recording_peaks(&self, buckets: usize) -> Vec<(f32, f32)> {
        let Some(rec) = &self.recording else {
            return Vec::new();
        };
        if buckets == 0 || rec.samples.is_empty() {
            return Vec::new();
        }
        AudioClip::from_mono(rec.sample_rate, rec.samples.clone()).peaks(buckets)
    }

    pub fn stop_recording(&mut self) -> Option<AudioClip> {
        let mut rec = self.recording.take()?;
        rec.active.store(false, Ordering::Relaxed);
        rec.ring.drain_into(&mut rec.samples);
        let mut clip = AudioClip::from_mono(rec.sample_rate, rec.samples);
        clip.remove_dc_offset();
        clip.apply_fade(4.0);
        Some(clip)
    }

    pub fn play_clip(&self, clip: Arc<AudioClip>, start_frac: f32, end_frac: f32) {
        self.send(EngineCommand::PlayClip {
            clip,
            start_frac,
            end_frac,
        });
    }

    pub fn stop_clip(&self) {
        self.send(EngineCommand::StopClip);
    }

    pub fn clip_playhead(&self) -> Option<f32> {
        let v = f32::from_bits(self.clip_playhead_bits.load(Ordering::Relaxed));
        v.is_finite().then_some(v)
    }

    pub fn set_instrument(&self, id: u64, instrument: Box<dyn Instrument>) {
        self.send(EngineCommand::SetInstrument { id, instrument });
    }

    /// Registers an instrument of type `T` if absent, then applies an in-place update without cutting off active voices.
    pub fn upsert_instrument<T: Instrument + Default>(
        &self,
        id: u64,
        update: impl FnOnce(&mut T) + Send + 'static,
    ) {
        self.send(EngineCommand::UpsertInstrument {
            id,
            create: Box::new(|| Box::new(T::default())),
            update: Box::new(move |inst| {
                if let Some(typed) = inst.as_any_mut().downcast_mut::<T>() {
                    update(typed);
                }
            }),
        });
    }

    pub fn remove_instrument(&self, id: u64) {
        self.send(EngineCommand::RemoveInstrument(id));
    }

    pub fn note_on(&self, targets: &[u64], pitch: u8, velocity: f32) {
        self.send(EngineCommand::NoteOn {
            targets: targets.to_vec(),
            pitch,
            velocity,
        });
    }

    pub fn note_off(&self, targets: &[u64], pitch: u8) {
        self.send(EngineCommand::NoteOff {
            targets: targets.to_vec(),
            pitch,
        });
    }

    pub fn play_midi(&self, panel_id: u64, clip: MidiClip, targets: &[u64], looping: bool) {
        self.send(EngineCommand::PlayMidi {
            panel_id,
            clip,
            targets: targets.to_vec(),
            looping,
        });
    }

    pub fn stop_midi(&self) {
        self.send(EngineCommand::StopMidi);
    }

    pub fn midi_playhead(&self, panel_id: u64) -> Option<f32> {
        if self.midi_panel_id.load(Ordering::Relaxed) != panel_id {
            return None;
        }
        let v = f32::from_bits(self.midi_playhead_bits.load(Ordering::Relaxed));
        v.is_finite().then_some(v)
    }

    fn send(&self, cmd: EngineCommand) {
        if let Some(tx) = &self.commands {
            let _ = tx.send(cmd);
        }
    }
}

fn start_output_stream(
    clip_playhead_bits: Arc<AtomicU32>,
    midi_panel_id: Arc<AtomicU64>,
    midi_playhead_bits: Arc<AtomicU32>,
) -> Result<(Stream, Sender<EngineCommand>), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "No audio output device found".to_owned())?;
    let supported = device
        .default_output_config()
        .map_err(|err| format!("Could not read audio output format: {err}"))?;
    let sample_rate = supported.sample_rate().0.max(1);
    let channels = usize::from(supported.channels().max(1));
    let config: StreamConfig = supported.clone().into();
    let (tx, rx) = mpsc::channel();
    let mut state = AudioEngineState {
        sample_rate,
        commands: rx,
        preview_synth: PreviewSynth::default(),
        instruments: BTreeMap::new(),
        clip_playback: None,
        midi_playback: None,
        clip_playhead_bits,
        midi_panel_id,
        midi_playhead_bits,
        mono_scratch: Vec::with_capacity(2048),
    };
    let err_fn = |err| eprintln!("audio output stream error: {err}");
    let stream = match supported.sample_format() {
        SampleFormat::F32 => device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| state.render_frames(data, channels),
                err_fn,
                None,
            )
            .map_err(|err| format!("Could not build f32 output stream: {err}"))?,
        SampleFormat::I16 => {
            let mut scratch = Vec::new();
            device
                .build_output_stream(
                    &config,
                    move |data: &mut [i16], _| {
                        scratch.resize(data.len(), 0.0);
                        state.render_frames(&mut scratch, channels);
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|err| format!("Could not build i16 output stream: {err}"))?
        }
        SampleFormat::U16 => {
            let mut scratch = Vec::new();
            device
                .build_output_stream(
                    &config,
                    move |data: &mut [u16], _| {
                        scratch.resize(data.len(), 0.0);
                        state.render_frames(&mut scratch, channels);
                        for (dst, &src) in data.iter_mut().zip(&scratch) {
                            *dst = ((src.clamp(-1.0, 1.0) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                        }
                    },
                    err_fn,
                    None,
                )
                .map_err(|err| format!("Could not build u16 output stream: {err}"))?
        }
        other => return Err(format!("Unsupported output sample format: {other:?}")),
    };
    stream
        .play()
        .map_err(|err| format!("Could not start audio output: {err}"))?;
    Ok((stream, tx))
}

fn build_input_stream(
    device: &cpal::Device,
    config: &StreamConfig,
    format: SampleFormat,
    channels: usize,
    ring: Arc<SampleRingBuffer>,
    peak_bits: Arc<AtomicU32>,
    active: Arc<AtomicBool>,
) -> Result<Stream, String> {
    let err_fn = |err| eprintln!("microphone stream error: {err}");
    let push_mono = move |iter: &mut dyn Iterator<Item = f32>| {
        if !active.load(Ordering::Relaxed) {
            return;
        }
        let mut peak = 0.0_f32;
        let mut ch_sum = 0.0_f32;
        let mut ch_idx = 0usize;
        for sample in iter {
            ch_sum += sample;
            ch_idx += 1;
            if ch_idx == channels {
                let mono = (ch_sum / channels as f32).clamp(-1.0, 1.0);
                peak = peak.max(mono.abs());
                let _ = ring.push(mono);
                ch_sum = 0.0;
                ch_idx = 0;
            }
        }
        peak_bits.store(peak.to_bits(), Ordering::Relaxed);
    };

    match format {
        SampleFormat::F32 => {
            let push = push_mono;
            device
                .build_input_stream(
                    config,
                    move |data: &[f32], _| {
                        let mut iter = data.iter().copied();
                        push(&mut iter);
                    },
                    err_fn,
                    None,
                )
                .map_err(|err| format!("Could not open f32 microphone stream: {err}"))
        }
        SampleFormat::I16 => {
            let push = push_mono;
            device
                .build_input_stream(
                    config,
                    move |data: &[i16], _| {
                        let mut iter = data.iter().map(|&s| f32::from(s) / f32::from(i16::MAX));
                        push(&mut iter);
                    },
                    err_fn,
                    None,
                )
                .map_err(|err| format!("Could not open i16 microphone stream: {err}"))
        }
        SampleFormat::U16 => {
            let push = push_mono;
            device
                .build_input_stream(
                    config,
                    move |data: &[u16], _| {
                        let mut iter =
                            data.iter().map(|&s| (f32::from(s) / f32::from(u16::MAX)) * 2.0 - 1.0);
                        push(&mut iter);
                    },
                    err_fn,
                    None,
                )
                .map_err(|err| format!("Could not open u16 microphone stream: {err}"))
        }
        other => Err(format!("Unsupported microphone sample format: {other:?}")),
    }
}
