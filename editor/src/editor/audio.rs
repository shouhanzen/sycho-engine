mod ui;

pub(super) use ui::{
    AudioChrome, Clip2MidiView, MetronomeView, MidiView, PIANO_VISIBLE_NOTES, RecorderView,
    SAMPLER_PAD_COUNT, SamplerView, TunerView, clip2midi_ui, ids, metronome_ui, midi_pitch_at,
    midi_ui, pad_pitch, recorder_ui, sampler_ui, tuner_ui,
};
use ui::file_label;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use engine::audio::{
    ActivationHeatmap, AudioClip, AudioHost, BasicPitchActivations, Clip2MidiConfig,
    ConversionMode, MetronomeConfig, MidiClip, NoteEvent, SamplerInstrument, SamplerMode,
    SamplerPatch, TempoMeta, TunerReading, TunerSmoother, TuningPreset, analyze_basic_pitch,
    analyze_tuner_frame, convert_clip_to_midi, decode_basic_pitch, is_midi_clip, is_sampler_patch,
    is_wav,
};
use winit::event::MouseButton;

use super::board::{
    Board, Bounds, ClockSignal, Content, GraphBus, Panel, Point, PortEndpoint, SignalPayload,
    WindowId,
};
use super::explorer::Mode as ExplorerMode;
use super::panel::{EditorPanel, PanelActionCtx, PanelResponse, PortDirection};
use super::ui::WidgetId;

const PEAK_BUCKETS: usize = 160;
const HEATMAP_COLS: usize = 96;
const HEATMAP_MIN_PITCH: u8 = 36; // C2
const HEATMAP_MAX_PITCH: u8 = 84; // C6

#[derive(Clone, Debug, PartialEq, Eq)]
enum AudioDrag {
    RecorderTrimStart,
    RecorderTrimEnd,
    Clip2MidiThreshold,
    SamplerAttack,
    SamplerRelease,
    SamplerPad { pitch: u8 },
    MidiKey { targets: Vec<WindowId>, pitch: u8 },
}

struct RecorderState {
    clip: Option<Arc<AudioClip>>,
    peaks: Arc<[(f32, f32)]>,
    trim_start: f32,
    trim_end: f32,
    path: Option<PathBuf>,
    active_tempo: Option<TempoMeta>,
    auto_stop_metro: Option<WindowId>,
    revision: u64,
    status: Option<String>,
}

impl Default for RecorderState {
    fn default() -> Self {
        Self {
            clip: None,
            peaks: Arc::from([]),
            trim_start: 0.0,
            trim_end: 1.0,
            path: None,
            active_tempo: None,
            auto_stop_metro: None,
            revision: 0,
            status: None,
        }
    }
}

struct MetronomeState {
    bpm: f32,
    beats_per_bar: u8,
    count_in_bars: u8,
    audible: bool,
    running: bool,
    taps: Vec<Instant>,
    revision: u64,
    status: Option<String>,
}

impl Default for MetronomeState {
    fn default() -> Self {
        Self {
            bpm: 100.0,
            beats_per_bar: 4,
            count_in_bars: 1,
            audible: true,
            running: false,
            taps: Vec::new(),
            revision: 1,
            status: None,
        }
    }
}

impl MetronomeState {
    fn host_config(&self) -> MetronomeConfig {
        MetronomeConfig {
            bpm: self.bpm,
            beats_per_bar: self.beats_per_bar,
            audible: self.audible,
            running: self.running,
            volume: 0.55,
        }
    }

    fn signal(&self) -> ClockSignal {
        ClockSignal {
            bpm: self.bpm,
            beats_per_bar: self.beats_per_bar,
            count_in_bars: self.count_in_bars,
            running: self.running,
            audible: self.audible,
        }
    }
}

struct TunerState {
    listening: bool,
    preset: TuningPreset,
    smoother: TunerSmoother,
    reading: Option<TunerReading>,
    linked_source: Option<(WindowId, u64)>,
    status: Option<String>,
}

impl Default for TunerState {
    fn default() -> Self {
        Self {
            listening: false,
            preset: TuningPreset::UkuleleGcea,
            smoother: TunerSmoother::default(),
            reading: None,
            linked_source: None,
            status: None,
        }
    }
}

struct PendingCountIn {
    recorder_id: WindowId,
    metro_id: WindowId,
    target_beat_index: u32,
    tempo: TempoMeta,
    auto_started_metro: bool,
}

struct Clip2MidiState {
    file_clip: Option<Arc<AudioClip>>,
    file_path: Option<PathBuf>,
    linked_source: Option<(WindowId, u64)>,
    peaks: Arc<[(f32, f32)]>,
    heatmap: Option<ActivationHeatmap>,
    duration_secs: f64,
    config: Clip2MidiConfig,
    preview: MidiClip,
    ml_cache: Option<Arc<BasicPitchActivations>>,
    ml_job_gen: u64,
    ml_busy: bool,
    revision: u64,
    status: Option<String>,
}

impl Default for Clip2MidiState {
    fn default() -> Self {
        Self {
            file_clip: None,
            file_path: None,
            linked_source: None,
            peaks: Arc::from([]),
            heatmap: None,
            duration_secs: 0.0,
            config: Clip2MidiConfig::default(),
            preview: MidiClip::default(),
            ml_cache: None,
            ml_job_gen: 0,
            ml_busy: false,
            revision: 0,
            status: None,
        }
    }
}

struct MidiState {
    clip: MidiClip,
    linked_source: Option<(WindowId, u64)>,
    looping: bool,
    bottom_pitch: u8,
    path: Option<PathBuf>,
    revision: u64,
    status: Option<String>,
}

impl Default for MidiState {
    fn default() -> Self {
        Self {
            clip: MidiClip::default(),
            linked_source: None,
            looping: true,
            bottom_pitch: 55,
            path: None,
            revision: 0,
            status: None,
        }
    }
}

struct SamplerState {
    file_clip: Option<Arc<AudioClip>>,
    file_path: Option<PathBuf>,
    linked_source: Option<(WindowId, u64)>,
    active_clip: Option<Arc<AudioClip>>,
    peaks: Arc<[(f32, f32)]>,
    patch: SamplerPatch,
    active_pitch: Option<u8>,
    status: Option<String>,
}

impl Default for SamplerState {
    fn default() -> Self {
        Self {
            file_clip: None,
            file_path: None,
            linked_source: None,
            active_clip: None,
            peaks: Arc::from([]),
            patch: SamplerPatch::default(),
            active_pitch: None,
            status: None,
        }
    }
}

struct MlResult {
    panel_id: WindowId,
    job_gen: u64,
    result: Result<Arc<BasicPitchActivations>, String>,
}

pub(super) struct AudioStudio {
    host: Option<AudioHost>,
    bus: GraphBus,
    recorders: BTreeMap<WindowId, RecorderState>,
    converters: BTreeMap<WindowId, Clip2MidiState>,
    midis: BTreeMap<WindowId, MidiState>,
    samplers: BTreeMap<WindowId, SamplerState>,
    metronomes: BTreeMap<WindowId, MetronomeState>,
    tuners: BTreeMap<WindowId, TunerState>,
    active_recorder: Option<WindowId>,
    active_metronome: Option<WindowId>,
    pending_count_in: Option<PendingCountIn>,
    active_clip_panel: Option<WindowId>,
    active_drag: Option<(WindowId, AudioDrag)>,
    live_peaks: Arc<[(f32, f32)]>,
    ml_tx: Sender<MlResult>,
    ml_rx: Receiver<MlResult>,
}

impl Default for AudioStudio {
    fn default() -> Self {
        let (ml_tx, ml_rx) = mpsc::channel();
        Self {
            host: None,
            bus: GraphBus::default(),
            recorders: BTreeMap::new(),
            converters: BTreeMap::new(),
            midis: BTreeMap::new(),
            samplers: BTreeMap::new(),
            metronomes: BTreeMap::new(),
            tuners: BTreeMap::new(),
            active_recorder: None,
            active_metronome: None,
            pending_count_in: None,
            active_clip_panel: None,
            active_drag: None,
            live_peaks: Arc::from([]),
            ml_tx,
            ml_rx,
        }
    }
}

impl AudioStudio {
    fn host(&mut self) -> &mut AudioHost {
        self.host.get_or_insert_with(AudioHost::new)
    }

    fn sync_sampler_host(&mut self, id: WindowId, clip: Option<Arc<AudioClip>>, patch: SamplerPatch) {
        self.host()
            .upsert_instrument::<SamplerInstrument>(id, move |inst| {
                inst.set_state(clip, patch);
            });
    }

    fn drain_ml_results(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.ml_rx.try_recv() {
            if let Some(conv) = self.converters.get_mut(&msg.panel_id)
                && conv.ml_job_gen == msg.job_gen
            {
                conv.ml_busy = false;
                match msg.result {
                    Ok(activations) => {
                        conv.heatmap = Some(activations.heatmap(
                            HEATMAP_COLS,
                            HEATMAP_MIN_PITCH,
                            HEATMAP_MAX_PITCH,
                        ));
                        conv.ml_cache = Some(Arc::clone(&activations));
                        if conv.config.mode == ConversionMode::BasicPitch {
                            conv.preview = decode_basic_pitch(&activations, &conv.config);
                            conv.revision += 1;
                            conv.status = Some(format!(
                                "Basic Pitch ({}) · {} notes",
                                if conv.config.monophonic { "Mono" } else { "Poly" },
                                conv.preview.notes.len()
                            ));
                        }
                    }
                    Err(err) => {
                        conv.status = Some(err);
                    }
                }
                changed = true;
            }
        }
        changed
    }

    fn run_converter(&mut self, id: WindowId, force_reanalyze: bool) {
        let Some(conv) = self.converters.get_mut(&id) else {
            return;
        };
        let Some(audio) = conv.file_clip.clone() else {
            conv.ml_cache = None;
            conv.heatmap = None;
            conv.ml_busy = false;
            return;
        };
        match conv.config.mode {
            ConversionMode::BasicPitch => {
                if !force_reanalyze
                    && let Some(act) = &conv.ml_cache
                {
                    conv.preview = decode_basic_pitch(act, &conv.config);
                    conv.revision += 1;
                    conv.status = Some(format!(
                        "Basic Pitch ({}) · {} notes",
                        if conv.config.monophonic { "Mono" } else { "Poly" },
                        conv.preview.notes.len()
                    ));
                } else {
                    conv.ml_cache = None;
                    conv.heatmap = None;
                    conv.ml_job_gen += 1;
                    let job_gen = conv.ml_job_gen;
                    conv.ml_busy = true;
                    conv.status = Some("Analyzing (Basic Pitch)...".into());
                    let tx = self.ml_tx.clone();
                    let _ = std::thread::Builder::new()
                        .name("basic-pitch".into())
                        .spawn(move || {
                            let res = analyze_basic_pitch(&audio).map(Arc::new);
                            let _ = tx.send(MlResult {
                                panel_id: id,
                                job_gen,
                                result: res,
                            });
                        });
                }
            }
            ConversionMode::Melody | ConversionMode::Percussive => {
                conv.ml_busy = false;
                conv.preview = convert_clip_to_midi(&audio, &conv.config);
                conv.revision += 1;
                conv.status = Some(format!("{} notes detected", conv.preview.notes.len()));
            }
        }
    }

    fn push_metronome_to_host(&mut self, id: WindowId) {
        if let Some(metro) = self.metronomes.get(&id) {
            let cfg = metro.host_config();
            if cfg.running {
                if let Some(prev) = self.active_metronome
                    && prev != id
                    && let Some(other) = self.metronomes.get_mut(&prev)
                {
                    other.running = false;
                    other.revision += 1;
                }
                self.active_metronome = Some(id);
            } else if self.active_metronome == Some(id) {
                self.active_metronome = None;
            }
            self.host().set_metronome(cfg);
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = self.drain_ml_results();
        if let Some(host) = &mut self.host {
            if host.poll_mic() {
                if self.active_recorder.is_some() {
                    self.live_peaks = Arc::from(host.recording_peaks(PEAK_BUCKETS));
                }
                if let Some((window, sr)) = host.latest_mic_window() {
                    let raw = analyze_tuner_frame(window, sr);
                    for tuner in self.tuners.values_mut() {
                        if tuner.listening {
                            tuner.reading = tuner.smoother.update(raw);
                        }
                    }
                }
                changed = true;
            } else if self.tuners.values().any(|t| t.listening) {
                for tuner in self.tuners.values_mut() {
                    if tuner.listening {
                        tuner.reading = tuner.smoother.update(None);
                    }
                }
            }
            if self.active_clip_panel.is_some() && host.clip_playhead().is_none() {
                self.active_clip_panel = None;
                changed = true;
            }
        }
        // Transition count-in into live recording cleanly on the target downbeat.
        if let Some(pending) = &self.pending_count_in
            && let Some(host) = &self.host
        {
            let snap = host.metronome_snapshot();
            if !snap.running {
                let cancelled = self.pending_count_in.take().unwrap();
                if let Some(rec) = self.recorders.get_mut(&cancelled.recorder_id) {
                    rec.status = Some("Count-in cancelled".into());
                }
                changed = true;
            } else if snap.beat_index >= pending.target_beat_index {
                let ready = self.pending_count_in.take().unwrap();
                match self.host().start_recording() {
                    Ok(()) => {
                        self.active_recorder = Some(ready.recorder_id);
                        self.live_peaks = Arc::from([]);
                        let rec = self.recorders.entry(ready.recorder_id).or_default();
                        rec.active_tempo = Some(ready.tempo);
                        rec.auto_stop_metro = ready.auto_started_metro.then_some(ready.metro_id);
                        rec.status = Some("Recording...".into());
                    }
                    Err(err) => {
                        self.recorders.entry(ready.recorder_id).or_default().status = Some(err);
                    }
                }
                changed = true;
            }
        }
        changed || self.is_animating()
    }

    fn midi_targets(board: &Board, id: WindowId) -> Vec<WindowId> {
        board
            .connected_targets(id, "out")
            .into_iter()
            .filter(|ep| {
                ep.port == "midi"
                    && board
                        .window(ep.window)
                        .is_some_and(|w| w.kind() == Panel::Sampler)
            })
            .map(|ep| ep.window)
            .collect()
    }

    pub fn open_file(&mut self, board: &mut Board, id: WindowId, path: PathBuf) {
        let Some(kind) = board.window(id).map(|w| w.kind()) else {
            return;
        };
        let valid = match kind {
            Panel::AudioRecorder | Panel::Clip2Midi => is_wav(&path),
            Panel::Midi => is_midi_clip(&path),
            Panel::Sampler => is_wav(&path) || is_sampler_patch(&path),
            _ => false,
        };
        if !valid {
            return;
        }
        match kind {
            Panel::Clip2Midi | Panel::Midi => {
                board.disconnect_port(&PortEndpoint::new(id, "in"), PortDirection::Input);
            }
            Panel::Sampler => {
                board.disconnect_port(&PortEndpoint::new(id, "audio"), PortDirection::Input);
            }
            _ => {}
        }
        board.set_asset_source(id, path);
        self.sync(board);
    }

    pub fn chrome(&self, board: &Board) -> AudioChrome {
        let mut out = AudioChrome::default();
        let clip_playhead = self.host.as_ref().and_then(AudioHost::clip_playhead);
        let input_level = self.host.as_ref().map_or(0.0, AudioHost::input_level);
        let rec_duration = self
            .host
            .as_ref()
            .map_or(0.0, AudioHost::recording_duration_secs);
        let metro_snap = self
            .host
            .as_ref()
            .map_or_else(Default::default, AudioHost::metronome_snapshot);

        for window in board.windows() {
            match &window.content {
                Content::AudioRecorder { .. } => {
                    if let Some(rec) = self.recorders.get(&window.id) {
                        let recording = self.active_recorder == Some(window.id);
                        let count_in_remaining = self
                            .pending_count_in
                            .as_ref()
                            .filter(|p| p.recorder_id == window.id)
                            .map(|p| {
                                p.target_beat_index
                                    .saturating_sub(metro_snap.beat_index)
                                    .max(1) as u8
                            });
                        let playing = self.active_clip_panel == Some(window.id)
                            && clip_playhead.is_some();
                        let clock_label = self
                            .bus
                            .clock_input(board, window.id, "clock")
                            .map(|(_, _, c)| format!("Clock {:.0} BPM {}/4", c.bpm, c.beats_per_bar));
                        out.recorders.insert(
                            window.id,
                            RecorderView {
                                recording,
                                count_in_remaining,
                                playing,
                                input_level: if recording { input_level } else { 0.0 },
                                duration_secs: if recording {
                                    rec_duration
                                } else {
                                    rec.clip.as_ref().map_or(0.0, |c| c.duration_secs())
                                },
                                trim_start: rec.trim_start,
                                trim_end: rec.trim_end,
                                playhead: playing.then_some(clip_playhead).flatten(),
                                peaks: if recording {
                                    Arc::clone(&self.live_peaks)
                                } else {
                                    Arc::clone(&rec.peaks)
                                },
                                tempo: rec
                                    .active_tempo
                                    .or_else(|| rec.clip.as_ref().and_then(|c| c.tempo)),
                                clock_label,
                                path: rec.path.clone(),
                                status: rec.status.clone(),
                            },
                        );
                    }
                }
                Content::Clip2Midi { .. } => {
                    if let Some(conv) = self.converters.get(&window.id) {
                        let audio_src = board
                            .connected_sources(window.id, "in")
                            .into_iter()
                            .next()
                            .map(|ep| ep.window);
                        let source_label = if let Some(src_id) = audio_src {
                            board
                                .window(src_id)
                                .map(|w| board.window_label(w))
                                .unwrap_or_else(|| "Audio In".into())
                        } else if let Some(path) = &conv.file_path {
                            file_label(path)
                        } else {
                            "No clip".into()
                        };
                        out.converters.insert(
                            window.id,
                            Clip2MidiView {
                                config: conv.config,
                                peaks: Arc::clone(&conv.peaks),
                                heatmap: conv.heatmap.clone(),
                                preview: conv.preview.clone(),
                                duration_secs: conv.duration_secs,
                                source_label,
                                status: conv.status.clone(),
                            },
                        );
                    }
                }
                Content::Midi { .. } => {
                    if let Some(midi) = self.midis.get(&window.id) {
                        let playhead = self
                            .host
                            .as_ref()
                            .and_then(|h| h.midi_playhead(window.id));
                        let targets = Self::midi_targets(board, window.id);
                        let out_label = match targets.as_slice() {
                            [] => "Triangle Synth".to_owned(),
                            [single] => board
                                .window(*single)
                                .map(|w| board.window_label(w))
                                .unwrap_or_else(|| "Sampler".into()),
                            many => format!("{} Samplers", many.len()),
                        };
                        out.midis.insert(
                            window.id,
                            MidiView {
                                clip: midi.clip.clone(),
                                looping: midi.looping,
                                playhead,
                                bottom_pitch: midi.bottom_pitch,
                                path: midi.path.clone(),
                                status: midi.status.clone(),
                                out_label,
                            },
                        );
                    }
                }
                Content::Sampler { .. } => {
                    if let Some(samp) = self.samplers.get(&window.id) {
                        let audio_src = board
                            .connected_sources(window.id, "audio")
                            .into_iter()
                            .next()
                            .map(|ep| ep.window);
                        let source_label = if let Some(src_id) = audio_src {
                            board
                                .window(src_id)
                                .map(|w| board.window_label(w))
                                .unwrap_or_else(|| "Audio In".into())
                        } else if let Some(path) = &samp.file_path {
                            file_label(path)
                        } else {
                            "No sample".into()
                        };
                        out.samplers.insert(
                            window.id,
                            SamplerView {
                                patch: samp.patch.clone(),
                                peaks: Arc::clone(&samp.peaks),
                                active_pitch: samp.active_pitch,
                                source_label,
                                status: samp.status.clone(),
                            },
                        );
                    }
                }
                Content::Metronome { .. } => {
                    if let Some(metro) = self.metronomes.get(&window.id) {
                        let is_active = self.active_metronome == Some(window.id) && metro_snap.running;
                        out.metronomes.insert(
                            window.id,
                            MetronomeView {
                                bpm: metro.bpm,
                                beats_per_bar: metro.beats_per_bar,
                                count_in_bars: metro.count_in_bars,
                                audible: metro.audible,
                                running: is_active,
                                beat_in_bar: if is_active { metro_snap.beat_in_bar } else { 0 },
                                beat_phase: if is_active { metro_snap.beat_phase } else { 0.0 },
                                status: metro.status.clone(),
                            },
                        );
                    }
                }
                Content::Tuner => {
                    if let Some(tuner) = self.tuners.get(&window.id) {
                        let from_wire = !board.connected_sources(window.id, "in").is_empty();
                        out.tuners.insert(
                            window.id,
                            TunerView {
                                listening: tuner.listening,
                                preset: tuner.preset,
                                reading: tuner.reading,
                                input_level: if tuner.listening { input_level } else { 0.0 },
                                from_wire,
                                status: tuner.status.clone(),
                            },
                        );
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn apply_drag(&mut self, board: &Board, id: WindowId, drag: &AudioDrag, world: Point) {
        let Some(window) = board.window(id) else {
            return;
        };
        match drag {
            AudioDrag::RecorderTrimStart => {
                if let Some(wave) = recorder_ui(window.bounds, None).bounds_of(ids::REC_WAVE)
                    && let Some(rec) = self.recorders.get_mut(&id)
                {
                    let frac = frac_in(wave, world.x);
                    rec.trim_start = frac.min(rec.trim_end - 0.02).clamp(0.0, 0.98);
                    rec.revision += 1;
                }
            }
            AudioDrag::RecorderTrimEnd => {
                if let Some(wave) = recorder_ui(window.bounds, None).bounds_of(ids::REC_WAVE)
                    && let Some(rec) = self.recorders.get_mut(&id)
                {
                    let frac = frac_in(wave, world.x);
                    rec.trim_end = frac.max(rec.trim_start + 0.02).clamp(0.02, 1.0);
                    rec.revision += 1;
                }
            }
            AudioDrag::Clip2MidiThreshold => {
                if let Some(track) = clip2midi_ui(window.bounds, None).bounds_of(ids::C2M_THRESH) {
                    if let Some(conv) = self.converters.get_mut(&id) {
                        conv.config.threshold = 0.03 + frac_in(track, world.x) * 0.57;
                    }
                    self.run_converter(id, false);
                }
            }
            AudioDrag::SamplerAttack => {
                if let Some(track) = sampler_ui(window.bounds, None).bounds_of(ids::SAMP_ATK)
                    && let Some(samp) = self.samplers.get_mut(&id)
                {
                    samp.patch.adsr.attack_ms = 1.0 + frac_in(track, world.x) * 400.0;
                    let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                    self.sync_sampler_host(id, clip, patch);
                }
            }
            AudioDrag::SamplerRelease => {
                if let Some(track) = sampler_ui(window.bounds, None).bounds_of(ids::SAMP_REL)
                    && let Some(samp) = self.samplers.get_mut(&id)
                {
                    samp.patch.adsr.release_ms = 10.0 + frac_in(track, world.x) * 990.0;
                    let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                    self.sync_sampler_host(id, clip, patch);
                }
            }
            AudioDrag::SamplerPad { .. } | AudioDrag::MidiKey { .. } => {}
        }
    }

    fn picker_dir(window: &super::board::PanelWindow, default_dir: &Path) -> PathBuf {
        window
            .asset_source()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| default_dir.to_path_buf())
    }
}

impl EditorPanel for AudioStudio {
    fn is_animating(&self) -> bool {
        if self.converters.values().any(|c| c.ml_busy)
            || self.pending_count_in.is_some()
            || self.tuners.values().any(|t| t.listening)
        {
            return true;
        }
        let Some(host) = &self.host else {
            return false;
        };
        host.is_recording()
            || host.is_monitoring()
            || host.metronome_snapshot().running
            || host.clip_playhead().is_some()
            || self
                .midis
                .keys()
                .any(|&id| host.midi_playhead(id).is_some())
    }

    fn sync(&mut self, board: &Board) {
        self.drain_ml_results();
        self.bus.retain_windows(board);
        self.recorders.retain(|&id, _| board.window(id).is_some());
        self.converters.retain(|&id, _| board.window(id).is_some());
        self.midis.retain(|&id, _| board.window(id).is_some());
        self.metronomes.retain(|&id, _| board.window(id).is_some());
        let removed_tuners = self.tuners.len();
        self.tuners.retain(|&id, _| board.window(id).is_some());
        if self.tuners.len() != removed_tuners
            && !self.tuners.values().any(|t| t.listening)
            && let Some(host) = &mut self.host
        {
            host.stop_monitoring();
        }
        if let Some(active) = self.active_metronome
            && board.window(active).is_none()
        {
            self.active_metronome = None;
            if let Some(host) = &self.host {
                host.set_metronome(MetronomeConfig {
                    running: false,
                    ..MetronomeConfig::default()
                });
            }
        }
        if let Some(pending) = &self.pending_count_in
            && (board.window(pending.recorder_id).is_none()
                || board.window(pending.metro_id).is_none())
        {
            self.pending_count_in = None;
        }
        let removed_samplers: Vec<_> = self
            .samplers
            .keys()
            .copied()
            .filter(|&id| board.window(id).is_none())
            .collect();
        for id in removed_samplers {
            self.samplers.remove(&id);
            if let Some(host) = &self.host {
                host.remove_instrument(id);
            }
        }
        if let Some(id) = self.active_recorder
            && board.window(id).is_none()
        {
            if let Some(host) = &mut self.host {
                let _ = host.stop_recording();
            }
            self.active_recorder = None;
            self.live_peaks = Arc::from([]);
        }

        // Unified topological dataflow evaluation: every node pulls upstream inputs from GraphBus
        // and publishes its own typed output before any downstream consumer runs.
        let mut sampler_updates = Vec::new();
        for id in board.topological_order() {
            let Some(window) = board.window(id) else {
                continue;
            };
            match &window.content {
                Content::Metronome { bpm, beats_per_bar } => {
                    let metro = self.metronomes.entry(id).or_insert_with(|| MetronomeState {
                        bpm: *bpm,
                        beats_per_bar: *beats_per_bar,
                        ..MetronomeState::default()
                    });
                    self.bus.publish(
                        PortEndpoint::new(id, "clock"),
                        metro.revision,
                        SignalPayload::Clock(metro.signal()),
                    );
                }
                Content::Tuner => {
                    let incoming = self.bus.audio_input(board, id, "in");
                    let tuner = self.tuners.entry(id).or_default();
                    if !tuner.listening {
                        if let Some((src_id, rev, audio)) = incoming {
                            if tuner.linked_source != Some((src_id, rev)) {
                                tuner.linked_source = Some((src_id, rev));
                                let mono = audio.mono_samples();
                                let win = mono.len().min(3072);
                                let start = mono.len().saturating_sub(win) / 2;
                                tuner.reading = if win >= 512 {
                                    analyze_tuner_frame(&mono[start..start + win], audio.sample_rate)
                                } else {
                                    None
                                };
                            }
                        } else if tuner.linked_source.is_some() {
                            tuner.linked_source = None;
                            tuner.reading = None;
                        }
                    }
                }
                Content::AudioRecorder { clip } => {
                    let rec = self.recorders.entry(id).or_default();
                    if clip.is_some() && rec.path != *clip {
                        let path = clip.clone().unwrap();
                        rec.path = Some(path.clone());
                        match AudioClip::read_wav(&path) {
                            Ok(loaded) => {
                                let arc = Arc::new(loaded);
                                rec.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                                rec.clip = Some(arc);
                                rec.trim_start = 0.0;
                                rec.trim_end = 1.0;
                                rec.revision += 1;
                                rec.status = None;
                            }
                            Err(err) => rec.status = Some(format!("Load failed: {err}")),
                        }
                    }
                    let out_port = PortEndpoint::new(id, "out");
                    if let Some(audio) = &rec.clip {
                        let published = if rec.trim_start <= 0.001 && rec.trim_end >= 0.999 {
                            Arc::clone(audio)
                        } else {
                            Arc::new(audio.trimmed(rec.trim_start, rec.trim_end))
                        };
                        self.bus
                            .publish(out_port, rec.revision, SignalPayload::Audio(published));
                    } else {
                        self.bus.unpublish(&out_port);
                    }
                }
                Content::Clip2Midi { clip } => {
                    let wired_sources = board.connected_sources(id, "in");
                    let incoming = self.bus.audio_input(board, id, "in");
                    let mut needs_convert = false;
                    {
                        let conv = self.converters.entry(id).or_default();
                        if !wired_sources.is_empty() {
                            if let Some((src_id, rev, audio)) = incoming {
                                if conv.linked_source != Some((src_id, rev)) {
                                    conv.linked_source = Some((src_id, rev));
                                    conv.ml_cache = None;
                                    conv.heatmap = None;
                                    if let Some(meta) = audio.tempo {
                                        conv.config.bpm = meta.bpm;
                                    }
                                    conv.peaks = Arc::from(audio.peaks(PEAK_BUCKETS));
                                    conv.duration_secs = audio.duration_secs();
                                    conv.file_clip = Some(audio);
                                    needs_convert = true;
                                }
                            } else if conv.linked_source.is_some() || conv.file_clip.is_some() {
                                conv.linked_source = None;
                                conv.ml_cache = None;
                                conv.heatmap = None;
                                conv.peaks = Arc::from([]);
                                conv.duration_secs = 0.0;
                                conv.file_clip = None;
                                conv.preview = MidiClip::default();
                                conv.revision += 1;
                            }
                        } else {
                            conv.linked_source = None;
                            if clip.is_some() && conv.file_path != *clip {
                                let path = clip.clone().unwrap();
                                conv.file_path = Some(path.clone());
                                conv.ml_cache = None;
                                conv.heatmap = None;
                                match AudioClip::read_wav(&path) {
                                    Ok(loaded) => {
                                        if let Some(meta) = loaded.tempo {
                                            conv.config.bpm = meta.bpm;
                                        }
                                        let arc = Arc::new(loaded);
                                        conv.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                                        conv.duration_secs = arc.duration_secs();
                                        conv.file_clip = Some(arc);
                                        conv.status = None;
                                        needs_convert = true;
                                    }
                                    Err(err) => conv.status = Some(format!("Load failed: {err}")),
                                }
                            }
                        }
                    }
                    if needs_convert {
                        self.run_converter(id, true);
                    }
                    if let Some(conv) = self.converters.get(&id) {
                        self.bus.publish(
                            PortEndpoint::new(id, "out"),
                            conv.revision,
                            SignalPayload::Midi(Arc::new(conv.preview.clone())),
                        );
                    }
                }
                Content::Midi { clip } => {
                    let incoming = self.bus.midi_input(board, id, "in");
                    let incoming_clock = self.bus.clock_input(board, id, "clock");
                    let state = self.midis.entry(id).or_default();
                    if let Some((src_id, rev, incoming_clip)) = incoming {
                        if state.linked_source != Some((src_id, rev)) {
                            state.linked_source = Some((src_id, rev));
                            state.clip = (*incoming_clip).clone();
                            state.revision += 1;
                        }
                    } else {
                        state.linked_source = None;
                        if clip.is_some() && state.path != *clip {
                            let path = clip.clone().unwrap();
                            state.path = Some(path.clone());
                            match MidiClip::read_json(&path) {
                                Ok(loaded) => {
                                    state.clip = loaded;
                                    state.revision += 1;
                                    state.status = None;
                                }
                                Err(err) => state.status = Some(format!("Load failed: {err}")),
                            }
                        }
                    }
                    if let Some((_, _, clock)) = incoming_clock
                        && (state.clip.bpm - clock.bpm).abs() > 0.01
                    {
                        state.clip.bpm = clock.bpm;
                        state.revision += 1;
                    }
                    self.bus.publish(
                        PortEndpoint::new(id, "out"),
                        state.revision,
                        SignalPayload::Midi(Arc::new(state.clip.clone())),
                    );
                }
                Content::Sampler { clip } => {
                    let wired_sources = board.connected_sources(id, "audio");
                    let incoming = self.bus.audio_input(board, id, "audio");
                    let samp = self.samplers.entry(id).or_default();
                    let mut changed = false;
                    if !wired_sources.is_empty() {
                        if let Some((src_id, rev, audio)) = incoming {
                            if samp.linked_source != Some((src_id, rev)) {
                                samp.linked_source = Some((src_id, rev));
                                samp.peaks = Arc::from(audio.peaks(PEAK_BUCKETS));
                                samp.active_clip = Some(audio);
                                samp.patch.trim_start = 0.0;
                                samp.patch.trim_end = 1.0;
                                samp.status = None;
                                changed = true;
                            }
                        } else if samp.linked_source.is_some() || samp.active_clip.is_some() {
                            samp.linked_source = None;
                            samp.peaks = Arc::from([]);
                            samp.active_clip = None;
                            changed = true;
                        }
                    } else {
                        samp.linked_source = None;
                        if clip.is_some() && samp.file_path != *clip {
                            let path = clip.clone().unwrap();
                            samp.file_path = Some(path.clone());
                            if is_sampler_patch(&path) {
                                match SamplerPatch::read_json(&path) {
                                    Ok(patch) => {
                                        let wav_path = patch.clip_path.as_ref().map(|rel| {
                                            if rel.is_absolute() {
                                                rel.clone()
                                            } else {
                                                path.parent()
                                                    .unwrap_or_else(|| Path::new("."))
                                                    .join(rel)
                                            }
                                        });
                                        samp.patch = patch;
                                        if let Some(wav_path) = wav_path {
                                            match AudioClip::read_wav(&wav_path) {
                                                Ok(loaded) => {
                                                    let arc = Arc::new(loaded);
                                                    samp.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                                                    samp.file_clip = Some(Arc::clone(&arc));
                                                    samp.active_clip = Some(arc);
                                                    samp.status = None;
                                                }
                                                Err(err) => {
                                                    samp.status =
                                                        Some(format!("WAV load failed: {err}"));
                                                }
                                            }
                                        }
                                        changed = true;
                                    }
                                    Err(err) => {
                                        samp.status = Some(format!("Patch load failed: {err}"));
                                    }
                                }
                            } else if is_wav(&path) {
                                match AudioClip::read_wav(&path) {
                                    Ok(loaded) => {
                                        let arc = Arc::new(loaded);
                                        samp.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                                        samp.file_clip = Some(Arc::clone(&arc));
                                        samp.active_clip = Some(arc);
                                        samp.patch.clip_path = Some(path);
                                        samp.status = None;
                                        changed = true;
                                    }
                                    Err(err) => {
                                        samp.status = Some(format!("WAV load failed: {err}"));
                                    }
                                }
                            }
                        }
                    }
                    if changed {
                        sampler_updates.push((id, samp.active_clip.clone(), samp.patch.clone()));
                    }
                }
                _ => {}
            }
        }
        for (id, clip, patch) in sampler_updates {
            self.sync_sampler_host(id, clip, patch);
        }
    }

    fn on_pointer_down(
        &mut self,
        id: WindowId,
        bounds: Bounds,
        world: Point,
        button: MouseButton,
        ctx: &mut PanelActionCtx<'_>,
    ) -> PanelResponse {
        if !matches!(button, MouseButton::Left | MouseButton::Right) {
            return PanelResponse::default();
        }
        let Some(window) = ctx.board.window(id).cloned() else {
            return PanelResponse::default();
        };
        let audio_dir = ctx.default_asset_dir.join("assets/audio");
        let secondary = button == MouseButton::Right;

        match window.kind() {
            Panel::AudioRecorder => {
                let tree = recorder_ui(bounds, None);
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::REC_OPEN => {
                        return PanelResponse::open_picker(
                            ExplorerMode::Wav,
                            Self::picker_dir(&window, ctx.default_asset_dir),
                        );
                    }
                    ids::REC_RECORD => {
                        if self
                            .pending_count_in
                            .as_ref()
                            .is_some_and(|p| p.recorder_id == id)
                        {
                            let cancelled = self.pending_count_in.take().unwrap();
                            if cancelled.auto_started_metro
                                && let Some(metro) = self.metronomes.get_mut(&cancelled.metro_id)
                            {
                                metro.running = false;
                                metro.revision += 1;
                                self.push_metronome_to_host(cancelled.metro_id);
                            }
                            self.recorders.entry(id).or_default().status =
                                Some("Count-in cancelled".into());
                        } else if self.active_recorder == Some(id) {
                            let clip = self.host().stop_recording();
                            self.active_recorder = None;
                            self.live_peaks = Arc::from([]);
                            let auto_stop = self
                                .recorders
                                .get_mut(&id)
                                .and_then(|r| r.auto_stop_metro.take());
                            if let Some(metro_id) = auto_stop
                                && let Some(metro) = self.metronomes.get_mut(&metro_id)
                            {
                                metro.running = false;
                                metro.revision += 1;
                                self.push_metronome_to_host(metro_id);
                            }
                            if let Some(mut clip) = clip {
                                let rec = self.recorders.entry(id).or_default();
                                clip.tempo = rec.active_tempo.take();
                                let arc = Arc::new(clip);
                                rec.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                                rec.clip = Some(arc);
                                rec.trim_start = 0.0;
                                rec.trim_end = 1.0;
                                rec.revision += 1;
                                rec.status = Some("Recorded clip".into());
                            }
                        } else {
                            if self.active_recorder.is_some() {
                                let _ = self.host().stop_recording();
                                self.active_recorder = None;
                            }
                            self.pending_count_in = None;
                            let wired_clock = self.bus.clock_input(ctx.board, id, "clock");
                            if let Some((metro_id, _, clock)) = wired_clock {
                                let tempo = TempoMeta::new(clock.bpm, clock.beats_per_bar);
                                let auto_started = !clock.running;
                                if let Some(metro) = self.metronomes.get_mut(&metro_id) {
                                    metro.running = true;
                                    metro.revision += 1;
                                }
                                self.push_metronome_to_host(metro_id);
                                self.host().reset_metronome();
                                if clock.count_in_bars > 0 {
                                    let target_beats = u32::from(clock.beats_per_bar)
                                        * u32::from(clock.count_in_bars);
                                    self.pending_count_in = Some(PendingCountIn {
                                        recorder_id: id,
                                        metro_id,
                                        target_beat_index: target_beats,
                                        tempo,
                                        auto_started_metro: auto_started,
                                    });
                                    self.recorders.entry(id).or_default().status =
                                        Some(format!("Count-in ({target_beats} beats)..."));
                                } else {
                                    match self.host().start_recording() {
                                        Ok(()) => {
                                            self.active_recorder = Some(id);
                                            self.live_peaks = Arc::from([]);
                                            let rec = self.recorders.entry(id).or_default();
                                            rec.active_tempo = Some(tempo);
                                            rec.auto_stop_metro =
                                                auto_started.then_some(metro_id);
                                            rec.status = Some("Recording...".into());
                                        }
                                        Err(err) => {
                                            self.recorders.entry(id).or_default().status =
                                                Some(err);
                                        }
                                    }
                                }
                            } else {
                                match self.host().start_recording() {
                                    Ok(()) => {
                                        self.active_recorder = Some(id);
                                        self.live_peaks = Arc::from([]);
                                        let rec = self.recorders.entry(id).or_default();
                                        rec.active_tempo = None;
                                        rec.auto_stop_metro = None;
                                        rec.status = Some("Recording...".into());
                                    }
                                    Err(err) => {
                                        self.recorders.entry(id).or_default().status = Some(err);
                                    }
                                }
                            }
                        }
                    }
                    ids::REC_PLAY => {
                        let playing = self.active_clip_panel == Some(id)
                            && self.host.as_ref().and_then(AudioHost::clip_playhead).is_some();
                        if playing {
                            self.host().stop_clip();
                            self.active_clip_panel = None;
                        } else if let Some(rec) = self.recorders.get(&id)
                            && let Some(clip) = &rec.clip
                        {
                            let (c, s, e) = (Arc::clone(clip), rec.trim_start, rec.trim_end);
                            self.host().play_clip(c, s, e);
                            self.active_clip_panel = Some(id);
                        }
                    }
                    ids::REC_NORM => {
                        if let Some(rec) = self.recorders.get_mut(&id)
                            && let Some(clip) = &rec.clip
                        {
                            let mut updated = (**clip).clone();
                            updated.remove_dc_offset();
                            updated.normalize(0.9);
                            let arc = Arc::new(updated);
                            rec.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                            rec.clip = Some(arc);
                            rec.revision += 1;
                            rec.status = Some("Normalized".into());
                        }
                    }
                    ids::REC_TRIM => {
                        if let Some(rec) = self.recorders.get_mut(&id)
                            && let Some(clip) = &rec.clip
                        {
                            let mut trimmed = clip.trimmed(rec.trim_start, rec.trim_end);
                            trimmed.apply_fade(4.0);
                            let arc = Arc::new(trimmed);
                            rec.peaks = Arc::from(arc.peaks(PEAK_BUCKETS));
                            rec.clip = Some(arc);
                            rec.trim_start = 0.0;
                            rec.trim_end = 1.0;
                            rec.revision += 1;
                            rec.status = Some("Trimmed clip".into());
                        }
                    }
                    ids::REC_SAVE => {
                        if let Some(rec) = self.recorders.get_mut(&id)
                            && let Some(clip) = &rec.clip
                        {
                            let path = rec
                                .path
                                .clone()
                                .unwrap_or_else(|| default_audio_path(&audio_dir, "clip", "wav"));
                            match clip.trimmed(rec.trim_start, rec.trim_end).write_wav(&path) {
                                Ok(()) => {
                                    rec.path = Some(path.clone());
                                    rec.status = Some(format!("Saved {}", file_label(&path)));
                                    ctx.board.set_asset_source(id, path);
                                }
                                Err(err) => rec.status = Some(format!("Save failed: {err}")),
                            }
                        }
                    }
                    ids::REC_WAVE => {
                        if let Some(rec) = self.recorders.get(&id) {
                            let f = hit.frac.x as f32;
                            let drag = if (f - rec.trim_start).abs() <= (f - rec.trim_end).abs() {
                                AudioDrag::RecorderTrimStart
                            } else {
                                AudioDrag::RecorderTrimEnd
                            };
                            self.apply_drag(ctx.board, id, &drag, world);
                            self.active_drag = Some((id, drag));
                            return PanelResponse::capture(button);
                        }
                    }
                    _ => {}
                }
            }
            Panel::Clip2Midi => {
                let tree = clip2midi_ui(bounds, None);
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::C2M_OPEN => {
                        return PanelResponse::open_picker(
                            ExplorerMode::Wav,
                            Self::picker_dir(&window, ctx.default_asset_dir),
                        );
                    }
                    ids::C2M_MODE => {
                        if let Some(conv) = self.converters.get_mut(&id) {
                            conv.config.mode = match conv.config.mode {
                                ConversionMode::BasicPitch => ConversionMode::Melody,
                                ConversionMode::Melody => ConversionMode::Percussive,
                                ConversionMode::Percussive => ConversionMode::BasicPitch,
                            };
                        }
                        self.run_converter(id, false);
                    }
                    ids::C2M_VOICE => {
                        if let Some(conv) = self.converters.get_mut(&id) {
                            conv.config.monophonic = !conv.config.monophonic;
                        }
                        self.run_converter(id, false);
                    }
                    ids::C2M_QUANT => {
                        if let Some(conv) = self.converters.get_mut(&id) {
                            conv.config.quantize_step_beats = match conv.config.quantize_step_beats {
                                q if q <= 0.01 => 1.0,
                                q if q >= 0.75 => 0.5,
                                q if q >= 0.35 => 0.25,
                                _ => 0.0,
                            };
                        }
                        self.run_converter(id, false);
                    }
                    ids::C2M_CONVERT => {
                        let has_clip = self
                            .converters
                            .get(&id)
                            .is_some_and(|c| c.file_clip.is_some());
                        if has_clip {
                            self.run_converter(id, true);
                        } else if let Some(conv) = self.converters.get_mut(&id) {
                            conv.status =
                                Some("Wire an Audio input or open a .wav first".into());
                        }
                    }
                    ids::C2M_PUSH => {
                        let preview = self
                            .converters
                            .get(&id)
                            .map(|c| c.preview.clone())
                            .unwrap_or_default();
                        let wired = ctx
                            .board
                            .connected_targets(id, "out")
                            .into_iter()
                            .find(|ep| {
                                ctx.board
                                    .window(ep.window)
                                    .is_some_and(|w| w.kind() == Panel::Midi)
                            })
                            .map(|ep| ep.window);
                        let target_midi = wired.unwrap_or_else(|| {
                            let existing = ctx
                                .board
                                .windows()
                                .rev()
                                .find(|w| w.kind() == Panel::Midi)
                                .map(|w| w.id);
                            let dest = existing.unwrap_or_else(|| {
                                let rect =
                                    Bounds::new(bounds.right() + 40.0, bounds.y, 640.0, 380.0);
                                let new_id = ctx.board.add(Panel::Midi, rect);
                                ctx.board.set_bounds(new_id, rect);
                                new_id
                            });
                            ctx.board.connect_cable(
                                PortEndpoint::new(id, "out"),
                                PortDirection::Output,
                                PortEndpoint::new(dest, "in"),
                                PortDirection::Input,
                            );
                            dest
                        });
                        let rev = self.converters.get(&id).map_or(0, |c| c.revision);
                        let midi_state = self.midis.entry(target_midi).or_default();
                        midi_state.clip = preview.clone();
                        midi_state.linked_source = Some((id, rev));
                        midi_state.revision += 1;
                        midi_state.status = Some(format!("Imported {} notes", preview.notes.len()));
                        if let Some(conv) = self.converters.get_mut(&id) {
                            conv.status =
                                Some(format!("Wired {} notes to MIDI", preview.notes.len()));
                        }
                        ctx.board.raise(target_midi);
                    }
                    ids::C2M_SAVE => {
                        if let Some(conv) = self.converters.get_mut(&id) {
                            let path = default_audio_path(&audio_dir, "converted", "midi.json");
                            match conv.preview.write_json(&path) {
                                Ok(()) => conv.status = Some(format!("Saved {}", file_label(&path))),
                                Err(err) => conv.status = Some(format!("Save failed: {err}")),
                            }
                        }
                    }
                    ids::C2M_THRESH => {
                        self.apply_drag(ctx.board, id, &AudioDrag::Clip2MidiThreshold, world);
                        self.active_drag = Some((id, AudioDrag::Clip2MidiThreshold));
                        return PanelResponse::capture(button);
                    }
                    _ => {}
                }
            }
            Panel::Midi => {
                let targets = Self::midi_targets(ctx.board, id);
                let tree = midi_ui(bounds, None);
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::MIDI_OPEN => {
                        return PanelResponse::open_picker(
                            ExplorerMode::Midi,
                            Self::picker_dir(&window, ctx.default_asset_dir),
                        );
                    }
                    ids::MIDI_PLAY => {
                        let playing = self
                            .host
                            .as_ref()
                            .and_then(|h| h.midi_playhead(id))
                            .is_some();
                        if playing {
                            self.host().stop_midi();
                        } else if let Some(midi) = self.midis.get(&id) {
                            let (clip, looping) = (midi.clip.clone(), midi.looping);
                            self.host().play_midi(id, clip, &targets, looping);
                        }
                    }
                    ids::MIDI_LOOP => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            midi.looping = !midi.looping;
                        }
                    }
                    ids::MIDI_BPM_DOWN => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            midi.clip.bpm = (midi.clip.bpm - 5.0).clamp(40.0, 240.0);
                            midi.revision += 1;
                        }
                    }
                    ids::MIDI_BPM_UP => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            midi.clip.bpm = (midi.clip.bpm + 5.0).clamp(40.0, 240.0);
                            midi.revision += 1;
                        }
                    }
                    ids::MIDI_CLEAR => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            midi.clip.notes.clear();
                            midi.revision += 1;
                            midi.status = Some("Cleared notes".into());
                        }
                    }
                    ids::MIDI_SAVE => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            let path = midi.path.clone().unwrap_or_else(|| {
                                default_audio_path(&audio_dir, "pattern", "midi.json")
                            });
                            match midi.clip.write_json(&path) {
                                Ok(()) => {
                                    midi.path = Some(path.clone());
                                    midi.status = Some(format!("Saved {}", file_label(&path)));
                                    ctx.board.set_asset_source(id, path);
                                }
                                Err(err) => midi.status = Some(format!("Save failed: {err}")),
                            }
                        }
                    }
                    ids::MIDI_KEYS => {
                        let bottom_pitch = self.midis.get(&id).map_or(55, |m| m.bottom_pitch);
                        if let Some(pitch) = midi_pitch_at(hit.bounds, world.y, bottom_pitch) {
                            self.host().note_on(&targets, pitch, 0.85);
                            self.active_drag = Some((id, AudioDrag::MidiKey { targets, pitch }));
                            return PanelResponse::capture(button);
                        }
                    }
                    ids::MIDI_GRID => {
                        if let Some(midi) = self.midis.get_mut(&id) {
                            let bottom_pitch = midi.bottom_pitch;
                            let length = midi.clip.length_beats.max(4.0);
                            if let Some(pitch) = midi_pitch_at(hit.bounds, world.y, bottom_pitch) {
                                let beat = (hit.frac.x as f32 * length).max(0.0);
                                let existing = midi.clip.notes.iter().position(|n| {
                                    n.pitch == pitch && beat >= n.start_beat && beat <= n.end_beat()
                                });
                                if let Some(index) = existing {
                                    midi.clip.notes.remove(index);
                                    midi.revision += 1;
                                } else if !secondary {
                                    let snapped = (beat * 4.0).floor() / 4.0;
                                    midi.clip.add_note(NoteEvent::new(pitch, snapped, 0.5, 0.85));
                                    midi.revision += 1;
                                    self.host().note_on(&targets, pitch, 0.85);
                                    self.active_drag =
                                        Some((id, AudioDrag::MidiKey { targets, pitch }));
                                    return PanelResponse::capture(button);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            Panel::Sampler => {
                let tree = sampler_ui(bounds, None);
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::SAMP_OPEN => {
                        return PanelResponse::open_picker(
                            ExplorerMode::Sampler,
                            Self::picker_dir(&window, ctx.default_asset_dir),
                        );
                    }
                    ids::SAMP_MODE => {
                        if let Some(samp) = self.samplers.get_mut(&id) {
                            samp.patch.mode = match samp.patch.mode {
                                SamplerMode::Pitched => SamplerMode::Sliced,
                                SamplerMode::Sliced => SamplerMode::Pitched,
                            };
                            if samp.patch.mode == SamplerMode::Sliced
                                && samp.patch.slices.is_empty()
                                && let Some(clip) = &samp.active_clip
                            {
                                samp.patch.auto_slice(clip, 0.16);
                            }
                            let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                            self.sync_sampler_host(id, clip, patch);
                        }
                    }
                    ids::SAMP_SLICE => {
                        if let Some(samp) = self.samplers.get_mut(&id)
                            && let Some(clip) = &samp.active_clip
                        {
                            samp.patch.auto_slice(clip, 0.16);
                            samp.patch.mode = SamplerMode::Sliced;
                            samp.status =
                                Some(format!("{} slices detected", samp.patch.slices.len()));
                            let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                            self.sync_sampler_host(id, clip, patch);
                        }
                    }
                    ids::SAMP_ROOT_DOWN => {
                        if let Some(samp) = self.samplers.get_mut(&id) {
                            samp.patch.root_note = samp.patch.root_note.saturating_sub(1).max(24);
                            let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                            self.sync_sampler_host(id, clip, patch);
                        }
                    }
                    ids::SAMP_ROOT_UP => {
                        if let Some(samp) = self.samplers.get_mut(&id) {
                            samp.patch.root_note = (samp.patch.root_note + 1).min(96);
                            let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                            self.sync_sampler_host(id, clip, patch);
                        }
                    }
                    ids::SAMP_SAVE => {
                        if let Some(samp) = self.samplers.get_mut(&id) {
                            let path = default_audio_path(&audio_dir, "sampler", "sampler.json");
                            match samp.patch.write_json(&path) {
                                Ok(()) => {
                                    samp.status = Some(format!("Saved {}", file_label(&path)));
                                    ctx.board.set_asset_source(id, path);
                                }
                                Err(err) => samp.status = Some(format!("Save failed: {err}")),
                            }
                        }
                    }
                    ids::SAMP_ATK => {
                        self.apply_drag(ctx.board, id, &AudioDrag::SamplerAttack, world);
                        self.active_drag = Some((id, AudioDrag::SamplerAttack));
                        return PanelResponse::capture(button);
                    }
                    ids::SAMP_REL => {
                        self.apply_drag(ctx.board, id, &AudioDrag::SamplerRelease, world);
                        self.active_drag = Some((id, AudioDrag::SamplerRelease));
                        return PanelResponse::capture(button);
                    }
                    WidgetId(code)
                        if (ids::SAMP_PAD_BASE..ids::SAMP_PAD_BASE + SAMPLER_PAD_COUNT as u32)
                            .contains(&code) =>
                    {
                        let pad = (code - ids::SAMP_PAD_BASE) as usize;
                        if let Some(samp) = self.samplers.get_mut(&id) {
                            let pitch = pad_pitch(&samp.patch, pad);
                            samp.active_pitch = Some(pitch);
                            let (clip, patch) = (samp.active_clip.clone(), samp.patch.clone());
                            self.sync_sampler_host(id, clip, patch);
                            self.host().note_on(&[id], pitch, 0.9);
                            self.active_drag = Some((id, AudioDrag::SamplerPad { pitch }));
                            return PanelResponse::capture(button);
                        }
                    }
                    _ => {}
                }
            }
            Panel::Metronome => {
                let tree = metronome_ui(bounds, None);
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::METRO_PLAY => {
                        let metro = self.metronomes.entry(id).or_default();
                        metro.running = !metro.running;
                        metro.revision += 1;
                        self.push_metronome_to_host(id);
                    }
                    ids::METRO_BPM_DOWN => {
                        let (bpm, bar, running) = {
                            let metro = self.metronomes.entry(id).or_default();
                            metro.bpm = (metro.bpm - 2.0).clamp(40.0, 240.0);
                            metro.revision += 1;
                            (metro.bpm, metro.beats_per_bar, metro.running)
                        };
                        ctx.board.set_metronome_meta(id, bpm, bar);
                        if running {
                            self.push_metronome_to_host(id);
                        }
                    }
                    ids::METRO_BPM_UP => {
                        let (bpm, bar, running) = {
                            let metro = self.metronomes.entry(id).or_default();
                            metro.bpm = (metro.bpm + 2.0).clamp(40.0, 240.0);
                            metro.revision += 1;
                            (metro.bpm, metro.beats_per_bar, metro.running)
                        };
                        ctx.board.set_metronome_meta(id, bpm, bar);
                        if running {
                            self.push_metronome_to_host(id);
                        }
                    }
                    ids::METRO_TAP => {
                        let now = Instant::now();
                        let updated = {
                            let metro = self.metronomes.entry(id).or_default();
                            if metro
                                .taps
                                .last()
                                .is_some_and(|last| now.duration_since(*last).as_secs_f32() > 2.5)
                            {
                                metro.taps.clear();
                            }
                            metro.taps.push(now);
                            if metro.taps.len() > 5 {
                                metro.taps.remove(0);
                            }
                            if metro.taps.len() >= 2 {
                                let intervals: f32 = metro
                                    .taps
                                    .windows(2)
                                    .map(|pair| pair[1].duration_since(pair[0]).as_secs_f32())
                                    .sum();
                                let avg = intervals / (metro.taps.len() - 1) as f32;
                                if avg > 0.15 {
                                    metro.bpm = (60.0 / avg).round().clamp(40.0, 240.0);
                                    metro.revision += 1;
                                    Some((metro.bpm, metro.beats_per_bar, metro.running))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        };
                        if let Some((bpm, bar, running)) = updated {
                            ctx.board.set_metronome_meta(id, bpm, bar);
                            if running {
                                self.push_metronome_to_host(id);
                            }
                        }
                    }
                    ids::METRO_SIG => {
                        let (bpm, bar, running) = {
                            let metro = self.metronomes.entry(id).or_default();
                            metro.beats_per_bar = match metro.beats_per_bar {
                                4 => 3,
                                3 => 6,
                                6 => 2,
                                _ => 4,
                            };
                            metro.revision += 1;
                            (metro.bpm, metro.beats_per_bar, metro.running)
                        };
                        ctx.board.set_metronome_meta(id, bpm, bar);
                        if running {
                            self.push_metronome_to_host(id);
                        }
                    }
                    ids::METRO_COUNTIN => {
                        let metro = self.metronomes.entry(id).or_default();
                        metro.count_in_bars = if metro.count_in_bars == 0 { 1 } else { 0 };
                        metro.revision += 1;
                    }
                    ids::METRO_SOUND => {
                        let running = {
                            let metro = self.metronomes.entry(id).or_default();
                            metro.audible = !metro.audible;
                            metro.revision += 1;
                            metro.running
                        };
                        if running {
                            self.push_metronome_to_host(id);
                        }
                    }
                    _ => {}
                }
            }
            Panel::Tuner => {
                let preset = self
                    .tuners
                    .get(&id)
                    .map_or(TuningPreset::UkuleleGcea, |t| t.preset);
                let view = TunerView {
                    listening: self.tuners.get(&id).is_some_and(|t| t.listening),
                    preset,
                    reading: None,
                    input_level: 0.0,
                    from_wire: false,
                    status: None,
                };
                let tree = tuner_ui(bounds, Some(&view));
                let Some(hit) = tree.hit(world) else {
                    return PanelResponse::default();
                };
                match hit.id {
                    ids::TUNER_LISTEN => {
                        let currently = self.tuners.get(&id).is_some_and(|t| t.listening);
                        if currently {
                            if let Some(tuner) = self.tuners.get_mut(&id) {
                                tuner.listening = false;
                                tuner.smoother.reset();
                                tuner.reading = None;
                                tuner.status = None;
                            }
                            if !self.tuners.values().any(|t| t.listening) {
                                self.host().stop_monitoring();
                            }
                        } else {
                            match self.host().start_monitoring() {
                                Ok(()) => {
                                    let tuner = self.tuners.entry(id).or_default();
                                    tuner.listening = true;
                                    tuner.smoother.reset();
                                    tuner.status = None;
                                }
                                Err(err) => {
                                    self.tuners.entry(id).or_default().status = Some(err);
                                }
                            }
                        }
                    }
                    ids::TUNER_PRESET => {
                        let tuner = self.tuners.entry(id).or_default();
                        tuner.preset = tuner.preset.next();
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        PanelResponse::default()
    }

    fn on_pointer_move(&mut self, id: WindowId, board: &Board, world: Point) {
        if let Some((active_id, drag)) = self.active_drag.clone()
            && active_id == id
        {
            self.apply_drag(board, id, &drag, world);
        }
    }

    fn on_pointer_up(&mut self, id: WindowId, _commit: bool) {
        if let Some((active_id, drag)) = self.active_drag.take()
            && active_id == id
        {
            match drag {
                AudioDrag::SamplerPad { pitch } => {
                    if let Some(samp) = self.samplers.get_mut(&id) {
                        samp.active_pitch = None;
                    }
                    self.host().note_off(&[id], pitch);
                }
                AudioDrag::MidiKey { targets, pitch } => {
                    self.host().note_off(&targets, pitch);
                }
                _ => {}
            }
        }
    }

    fn on_scroll(&mut self, id: WindowId, _bounds: Bounds, _world: Point, delta_y: f32) -> bool {
        if let Some(midi) = self.midis.get_mut(&id) {
            let step = if delta_y > 0.0 {
                2
            } else if delta_y < 0.0 {
                -2
            } else {
                0
            };
            if step != 0 {
                let next = i32::from(midi.bottom_pitch) + step;
                midi.bottom_pitch = next.clamp(24, 96) as u8;
            }
            return true;
        }
        false
    }
}

fn default_audio_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    dir.join(format!("{stem}-{stamp}.{ext}"))
}

fn frac_in(bounds: Bounds, x: f64) -> f32 {
    if bounds.w <= 1.0 {
        0.0
    } else {
        ((x - bounds.x) / bounds.w).clamp(0.0, 1.0) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::board::viewport;
    use engine::surface::SurfaceSize;

    #[test]
    fn audio_panels_build_single_source_ui_trees_and_dispatch_through_editor_panel() {
        let mut board = Board::default();
        let view = viewport(SurfaceSize::new(1400, 900));
        let recorder = board.add(Panel::AudioRecorder, view);
        let midi = board.add(Panel::Midi, view);
        let mut studio = AudioStudio::default();
        studio.sync(&board);

        let rec_bounds = board.window(recorder).unwrap().bounds;
        let rec_tree = recorder_ui(rec_bounds, None);
        let open_rect = rec_tree.bounds_of(ids::REC_OPEN).unwrap();
        let center = Point::new(open_rect.x + open_rect.w / 2.0, open_rect.y + open_rect.h / 2.0);
        let resp = {
            let mut ctx = PanelActionCtx {
                board: &mut board,
                view,
                default_asset_dir: Path::new("."),
            };
            studio.on_pointer_down(recorder, rec_bounds, center, MouseButton::Left, &mut ctx)
        };
        assert_eq!(resp.open_picker.unwrap().mode, ExplorerMode::Wav);
        assert!(resp.capture.is_none());

        let midi_bounds = board.window(midi).unwrap().bounds;
        let midi_tree = midi_ui(midi_bounds, None);
        let up_rect = midi_tree.bounds_of(ids::MIDI_BPM_UP).unwrap();
        let up_pt = Point::new(up_rect.x + up_rect.w / 2.0, up_rect.y + up_rect.h / 2.0);
        {
            let mut ctx = PanelActionCtx {
                board: &mut board,
                view,
                default_asset_dir: Path::new("."),
            };
            studio.on_pointer_down(midi, midi_bounds, up_pt, MouseButton::Left, &mut ctx);
        }
        let chrome = studio.chrome(&board);
        assert_eq!(chrome.midis[&midi].clip.bpm, 125.0);
        assert_eq!(chrome.midis[&midi].out_label, "Triangle Synth");
    }

    #[test]
    fn audio_graph_cables_propagate_clip_to_midi_and_resolve_sampler_fanout() {
        let mut board = Board::default();
        let view = viewport(SurfaceSize::new(1400, 900));
        let recorder = board.add(Panel::AudioRecorder, view);
        let converter = board.add(Panel::Clip2Midi, view);
        let midi = board.add(Panel::Midi, view);
        let sampler_a = board.add(Panel::Sampler, view);
        let sampler_b = board.add(Panel::Sampler, view);

        board.connect_cable(
            PortEndpoint::new(recorder, "out"),
            PortDirection::Output,
            PortEndpoint::new(converter, "in"),
            PortDirection::Input,
        );
        board.connect_cable(
            PortEndpoint::new(converter, "out"),
            PortDirection::Output,
            PortEndpoint::new(midi, "in"),
            PortDirection::Input,
        );
        board.connect_cable(
            PortEndpoint::new(midi, "out"),
            PortDirection::Output,
            PortEndpoint::new(sampler_a, "midi"),
            PortDirection::Input,
        );
        board.connect_cable(
            PortEndpoint::new(midi, "out"),
            PortDirection::Output,
            PortEndpoint::new(sampler_b, "midi"),
            PortDirection::Input,
        );

        let mut studio = AudioStudio::default();
        studio.sync(&board);

        let sr = 44_100;
        let samples: Vec<f32> = (0..(sr / 2))
            .map(|i| (i as f32 / sr as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.7)
            .collect();
        let rec = studio.recorders.get_mut(&recorder).unwrap();
        rec.clip = Some(Arc::new(AudioClip::from_mono(sr, samples)));
        rec.revision += 1;

        studio.sync(&board);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while studio.is_animating() && std::time::Instant::now() < deadline {
            studio.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        studio.sync(&board);
        let chrome = studio.chrome(&board);
        assert!(
            !chrome.converters[&converter].preview.notes.is_empty(),
            "Clip2Midi should analyze audio from wired Recorder via Basic Pitch"
        );
        assert!(
            chrome.converters[&converter].heatmap.is_some(),
            "Clip2Midi should expose neural activation heatmap"
        );
        assert_eq!(
            chrome.midis[&midi].clip.notes,
            chrome.converters[&converter].preview.notes,
            "MIDI panel should auto-sync notes from wired Clip2Midi"
        );
        assert_eq!(chrome.midis[&midi].out_label, "2 Samplers");
    }

    #[test]
    fn clock_cable_syncs_midi_bpm_and_clip_tempo_meta_flows_into_clip2midi_and_tuner() {
        let mut board = Board::default();
        let view = viewport(SurfaceSize::new(1400, 900));
        let metro = board.add(Panel::Metronome, view);
        let recorder = board.add(Panel::AudioRecorder, view);
        let converter = board.add(Panel::Clip2Midi, view);
        let midi = board.add(Panel::Midi, view);
        let tuner = board.add(Panel::Tuner, view);

        assert!(board.connect_cable(
            PortEndpoint::new(metro, "clock"),
            PortDirection::Output,
            PortEndpoint::new(recorder, "clock"),
            PortDirection::Input,
        ));
        assert!(board.connect_cable(
            PortEndpoint::new(metro, "clock"),
            PortDirection::Output,
            PortEndpoint::new(midi, "clock"),
            PortDirection::Input,
        ));
        assert!(board.connect_cable(
            PortEndpoint::new(recorder, "out"),
            PortDirection::Output,
            PortEndpoint::new(converter, "in"),
            PortDirection::Input,
        ));
        assert!(board.connect_cable(
            PortEndpoint::new(recorder, "out"),
            PortDirection::Output,
            PortEndpoint::new(tuner, "in"),
            PortDirection::Input,
        ));
        // Signal mismatch (Clock -> Audio) must be rejected.
        assert!(!board.connect_cable(
            PortEndpoint::new(metro, "clock"),
            PortDirection::Output,
            PortEndpoint::new(converter, "in"),
            PortDirection::Input,
        ));

        board.set_metronome_meta(metro, 96.0, 3);
        let mut studio = AudioStudio::default();
        studio.sync(&board);

        // MIDI panel wired to Metronome Clock inherits 96 BPM automatically.
        assert_eq!(studio.chrome(&board).midis[&midi].clip.bpm, 96.0);

        // Tempo-stamped clip from Recorder propagates its BPM to Clip2MIDI and pitch to Tuner.
        let sr = 44_100;
        let samples: Vec<f32> = (0..(sr / 2))
            .map(|i| (i as f32 / sr as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.6)
            .collect();
        let clip = AudioClip::from_mono(sr, samples).with_tempo(Some(TempoMeta::new(96.0, 3)));
        let rec = studio.recorders.get_mut(&recorder).unwrap();
        rec.clip = Some(Arc::new(clip));
        rec.revision += 1;

        studio.sync(&board);
        let chrome = studio.chrome(&board);
        assert_eq!(chrome.converters[&converter].config.bpm, 96.0);
        assert_eq!(chrome.tuners[&tuner].reading.unwrap().midi_note, 69);
    }
}
