use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use engine::audio::{
    ActivationHeatmap, Clip2MidiConfig, ConversionMode, MidiClip, SamplerMode, SamplerPatch,
    TempoMeta, TunerReading, TuningPreset, note_name,
};

use super::super::board::{Bounds, TITLE_HEIGHT, WindowId};
use super::super::text::Style;
use super::super::ui::{ButtonTone, UiTree, WidgetId};

pub(in super::super) const PIANO_VISIBLE_NOTES: u8 = 16;
pub(in super::super) const SAMPLER_PAD_COUNT: usize = 12;

/// Widget IDs shared between single-source UiTree builders and event handlers.
pub(in super::super) mod ids {
    use super::WidgetId;

    // Recorder
    pub const REC_RECORD: WidgetId = WidgetId(101);
    pub const REC_PLAY: WidgetId = WidgetId(102);
    pub const REC_NORM: WidgetId = WidgetId(103);
    pub const REC_TRIM: WidgetId = WidgetId(104);
    pub const REC_OPEN: WidgetId = WidgetId(105);
    pub const REC_SAVE: WidgetId = WidgetId(106);
    pub const REC_WAVE: WidgetId = WidgetId(107);

    // Clip2Midi
    pub const C2M_MODE: WidgetId = WidgetId(201);
    pub const C2M_VOICE: WidgetId = WidgetId(209);
    pub const C2M_QUANT: WidgetId = WidgetId(202);
    pub const C2M_CONVERT: WidgetId = WidgetId(203);
    pub const C2M_PUSH: WidgetId = WidgetId(204);
    pub const C2M_OPEN: WidgetId = WidgetId(205);
    pub const C2M_SAVE: WidgetId = WidgetId(206);
    pub const C2M_THRESH: WidgetId = WidgetId(207);
    pub const C2M_WAVE: WidgetId = WidgetId(208);

    // Midi
    pub const MIDI_PLAY: WidgetId = WidgetId(301);
    pub const MIDI_LOOP: WidgetId = WidgetId(302);
    pub const MIDI_BPM_DOWN: WidgetId = WidgetId(303);
    pub const MIDI_BPM_UP: WidgetId = WidgetId(304);
    pub const MIDI_CLEAR: WidgetId = WidgetId(305);
    pub const MIDI_OPEN: WidgetId = WidgetId(306);
    pub const MIDI_SAVE: WidgetId = WidgetId(307);
    pub const MIDI_KEYS: WidgetId = WidgetId(308);
    pub const MIDI_GRID: WidgetId = WidgetId(309);

    // Sampler
    pub const SAMP_MODE: WidgetId = WidgetId(401);
    pub const SAMP_SLICE: WidgetId = WidgetId(402);
    pub const SAMP_ROOT_DOWN: WidgetId = WidgetId(403);
    pub const SAMP_ROOT_UP: WidgetId = WidgetId(404);
    pub const SAMP_OPEN: WidgetId = WidgetId(405);
    pub const SAMP_SAVE: WidgetId = WidgetId(406);
    pub const SAMP_ATK: WidgetId = WidgetId(407);
    pub const SAMP_REL: WidgetId = WidgetId(408);
    pub const SAMP_WAVE: WidgetId = WidgetId(409);
    pub const SAMP_PAD_BASE: u32 = 420;

    // Metronome
    pub const METRO_PLAY: WidgetId = WidgetId(501);
    pub const METRO_BPM_DOWN: WidgetId = WidgetId(502);
    pub const METRO_BPM_UP: WidgetId = WidgetId(503);
    pub const METRO_TAP: WidgetId = WidgetId(504);
    pub const METRO_SIG: WidgetId = WidgetId(505);
    pub const METRO_COUNTIN: WidgetId = WidgetId(506);
    pub const METRO_SOUND: WidgetId = WidgetId(507);
    pub const METRO_LAMPS: WidgetId = WidgetId(508);

    // Tuner
    pub const TUNER_LISTEN: WidgetId = WidgetId(551);
    pub const TUNER_PRESET: WidgetId = WidgetId(552);
    pub const TUNER_METER: WidgetId = WidgetId(553);
    pub const TUNER_STRINGS: WidgetId = WidgetId(554);
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct RecorderView {
    pub recording: bool,
    pub count_in_remaining: Option<u8>,
    pub playing: bool,
    pub input_level: f32,
    pub duration_secs: f64,
    pub trim_start: f32,
    pub trim_end: f32,
    pub playhead: Option<f32>,
    pub peaks: Arc<[(f32, f32)]>,
    pub tempo: Option<TempoMeta>,
    pub clock_label: Option<String>,
    pub path: Option<PathBuf>,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct Clip2MidiView {
    pub config: Clip2MidiConfig,
    pub peaks: Arc<[(f32, f32)]>,
    pub heatmap: Option<ActivationHeatmap>,
    pub preview: MidiClip,
    pub duration_secs: f64,
    pub source_label: String,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct MidiView {
    pub clip: MidiClip,
    pub looping: bool,
    pub playhead: Option<f32>,
    pub bottom_pitch: u8,
    pub path: Option<PathBuf>,
    pub status: Option<String>,
    pub out_label: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct SamplerView {
    pub patch: SamplerPatch,
    pub peaks: Arc<[(f32, f32)]>,
    pub active_pitch: Option<u8>,
    pub source_label: String,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct MetronomeView {
    pub bpm: f32,
    pub beats_per_bar: u8,
    pub count_in_bars: u8,
    pub audible: bool,
    pub running: bool,
    pub beat_in_bar: u8,
    pub beat_phase: f32,
    pub status: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(in super::super) struct TunerView {
    pub listening: bool,
    pub preset: TuningPreset,
    pub reading: Option<TunerReading>,
    pub input_level: f32,
    pub from_wire: bool,
    pub status: Option<String>,
}

#[derive(Clone, Default, PartialEq)]
pub(in super::super) struct AudioChrome {
    pub recorders: BTreeMap<WindowId, RecorderView>,
    pub converters: BTreeMap<WindowId, Clip2MidiView>,
    pub midis: BTreeMap<WindowId, MidiView>,
    pub samplers: BTreeMap<WindowId, SamplerView>,
    pub metronomes: BTreeMap<WindowId, MetronomeView>,
    pub tuners: BTreeMap<WindowId, TunerView>,
}

pub(in super::super) fn recorder_ui(panel: Bounds, view: Option<&RecorderView>) -> UiTree {
    let recording = view.is_some_and(|v| v.recording || v.count_in_remaining.is_some());
    let playing = view.is_some_and(|v| v.playing);
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 26.0, panel.w - 24.0, 20.0);
    let meter = Bounds::new(panel.x + 12.0, footer.y - 14.0, panel.w - 24.0, 8.0);
    let wave_top = y + h + 10.0;
    let wave = Bounds::new(
        panel.x + 12.0,
        wave_top,
        (panel.w - 24.0).max(1.0),
        (meter.y - wave_top - 8.0).max(32.0),
    );
    let summary = if let Some(view) = view {
        let name = view.path.as_deref().map_or("Unsaved clip", file_stem_name);
        let tempo_tag = view
            .tempo
            .map(|t| format!(" · {:.0} BPM {}/4", t.bpm, t.beats_per_bar))
            .or_else(|| view.clock_label.as_ref().map(|c| format!(" · {c}")))
            .unwrap_or_default();
        let extra = view.status.as_deref().unwrap_or("");
        if extra.is_empty() {
            format!("{name} · {:.2}s{tempo_tag}", view.duration_secs)
        } else {
            format!("{name} · {:.2}s{tempo_tag} · {extra}", view.duration_secs)
        }
    } else {
        "Click Record to capture microphone input".into()
    };

    UiTree::build(panel, |ui| {
        let toolbar = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, toolbar, None, None, |ui| {
            let mut x = toolbar.x;
            ui.button(
                ids::REC_RECORD,
                Bounds::new(x, y, 66.0, h),
                if recording { "Stop" } else { "Record" },
                if recording {
                    ButtonTone::Danger
                } else {
                    ButtonTone::Primary
                },
            );
            x += 72.0;
            ui.button(
                ids::REC_PLAY,
                Bounds::new(x, y, 52.0, h),
                if playing { "Stop" } else { "Play" },
                if playing {
                    ButtonTone::Accent
                } else {
                    ButtonTone::Neutral
                },
            );
            x += 58.0;
            ui.button(ids::REC_NORM, Bounds::new(x, y, 52.0, h), "Norm", ButtonTone::Neutral);
            x += 58.0;
            ui.button(ids::REC_TRIM, Bounds::new(x, y, 48.0, h), "Trim", ButtonTone::Neutral);
            let save_x = toolbar.right() - 50.0;
            ui.button(
                ids::REC_OPEN,
                Bounds::new(save_x - 56.0, y, 50.0, h),
                "Open",
                ButtonTone::Neutral,
            );
            ui.button(
                ids::REC_SAVE,
                Bounds::new(save_x, y, 50.0, h),
                "Save",
                ButtonTone::Accent,
            );
        });
        ui.region(ids::REC_WAVE, wave, Some([242, 235, 220, 255]));
        ui.meter(meter, view.map_or(0.0, |v| v.input_level));
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn clip2midi_ui(panel: Bounds, view: Option<&Clip2MidiView>) -> UiTree {
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let mode_label = match view.map(|v| v.config.mode) {
        Some(ConversionMode::BasicPitch) | None => "ML Pitch",
        Some(ConversionMode::Melody) => "Fast YIN",
        Some(ConversionMode::Percussive) => "Drums",
    };
    let voice_mono = view.map_or(true, |v| v.config.monophonic);
    let quant_label = match view.map(|v| v.config.quantize_step_beats).unwrap_or(0.0) {
        q if q <= 0.01 => "Q: Off",
        q if q >= 0.75 => "Q: 1/4",
        q if q >= 0.35 => "Q: 1/8",
        _ => "Q: 1/16",
    };
    let thresh_frac = view.map_or(0.2, |v| ((v.config.threshold - 0.03) / 0.57).clamp(0.0, 1.0));
    let slider_y = y + h + 14.0;
    let slider = Bounds::new(panel.x + 68.0, slider_y, (panel.w - 86.0).max(40.0), 4.0);
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 26.0, panel.w - 24.0, 20.0);
    let wave_top = slider_y + 14.0;
    let wave = Bounds::new(
        panel.x + 12.0,
        wave_top,
        (panel.w - 24.0).max(1.0),
        (footer.y - wave_top - 8.0).max(40.0),
    );
    let summary = if let Some(view) = view {
        let extra = view.status.as_deref().unwrap_or("");
        if extra.is_empty() {
            format!(
                "{} · {:.0} BPM · {} notes · {:.2}s",
                view.source_label,
                view.config.bpm,
                view.preview.notes.len(),
                view.duration_secs
            )
        } else {
            format!("{} · {:.0} BPM · {extra}", view.source_label, view.config.bpm)
        }
    } else {
        "Wire an Audio output to the left nub or open a .wav clip".into()
    };

    UiTree::build(panel, |ui| {
        let toolbar = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, toolbar, None, None, |ui| {
            let mut x = toolbar.x;
            ui.button(ids::C2M_MODE, Bounds::new(x, y, 70.0, h), mode_label, ButtonTone::Accent);
            x += 75.0;
            ui.button(
                ids::C2M_VOICE,
                Bounds::new(x, y, 48.0, h),
                if voice_mono { "Mono" } else { "Poly" },
                if voice_mono {
                    ButtonTone::Accent
                } else {
                    ButtonTone::Neutral
                },
            );
            x += 53.0;
            ui.button(ids::C2M_QUANT, Bounds::new(x, y, 58.0, h), quant_label, ButtonTone::Neutral);
            x += 63.0;
            ui.button(ids::C2M_CONVERT, Bounds::new(x, y, 60.0, h), "Analyze", ButtonTone::Neutral);
            x += 65.0;
            ui.button(ids::C2M_PUSH, Bounds::new(x, y, 58.0, h), "-> MIDI", ButtonTone::Primary);
            let save_x = toolbar.right() - 42.0;
            ui.button(ids::C2M_OPEN, Bounds::new(save_x - 46.0, y, 42.0, h), "Open", ButtonTone::Neutral);
            ui.button(ids::C2M_SAVE, Bounds::new(save_x, y, 42.0, h), "Save", ButtonTone::Accent);
        });
        ui.slider(ids::C2M_THRESH, slider, "Thresh", thresh_frac);
        ui.region(ids::C2M_WAVE, wave, Some([242, 235, 220, 255]));
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn midi_ui(panel: Bounds, view: Option<&MidiView>) -> UiTree {
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let playing = view.and_then(|v| v.playhead).is_some();
    let looping = view.is_some_and(|v| v.looping);
    let bpm = view.map_or(120.0, |v| v.clip.bpm);
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 24.0, panel.w - 24.0, 18.0);
    let roll_top = y + h + 8.0;
    let roll_h = (footer.y - roll_top - 6.0).max(64.0);
    let key_w = 42.0;
    let keys = Bounds::new(panel.x + 12.0, roll_top, key_w, roll_h);
    let grid = Bounds::new(
        keys.right() + 2.0,
        roll_top,
        (panel.w - 26.0 - key_w).max(40.0),
        roll_h,
    );
    let summary = if let Some(view) = view {
        let extra = view.status.as_deref().unwrap_or("");
        if extra.is_empty() {
            format!(
                "{} notes · Out: {} · Click grid to add/remove, scroll for octaves",
                view.clip.notes.len(),
                view.out_label
            )
        } else {
            format!(
                "{} notes · Out: {} · {extra}",
                view.clip.notes.len(),
                view.out_label
            )
        }
    } else {
        "Click grid to add notes".into()
    };

    UiTree::build(panel, |ui| {
        let toolbar = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, toolbar, None, None, |ui| {
            let mut x = toolbar.x;
            ui.button(
                ids::MIDI_PLAY,
                Bounds::new(x, y, 52.0, h),
                if playing { "Stop" } else { "Play" },
                if playing {
                    ButtonTone::Primary
                } else {
                    ButtonTone::Neutral
                },
            );
            x += 58.0;
            ui.button(
                ids::MIDI_LOOP,
                Bounds::new(x, y, 50.0, h),
                "Loop",
                if looping {
                    ButtonTone::Accent
                } else {
                    ButtonTone::Muted
                },
            );
            x += 58.0;
            ui.button(ids::MIDI_BPM_DOWN, Bounds::new(x, y, 22.0, h), "-", ButtonTone::Neutral);
            x += 24.0;
            ui.label(
                Bounds::new(x, y, 64.0, h),
                format!("{} BPM", bpm.round() as u32),
                Style::Number,
                true,
                false,
            );
            x += 66.0;
            ui.button(ids::MIDI_BPM_UP, Bounds::new(x, y, 22.0, h), "+", ButtonTone::Neutral);
            x += 30.0;
            ui.button(ids::MIDI_CLEAR, Bounds::new(x, y, 48.0, h), "Clear", ButtonTone::Neutral);
            let save_x = toolbar.right() - 44.0;
            ui.button(ids::MIDI_OPEN, Bounds::new(save_x - 50.0, y, 44.0, h), "Open", ButtonTone::Neutral);
            ui.button(ids::MIDI_SAVE, Bounds::new(save_x, y, 44.0, h), "Save", ButtonTone::Accent);
        });
        ui.region(ids::MIDI_KEYS, keys, None);
        ui.region(ids::MIDI_GRID, grid, Some([253, 249, 238, 255]));
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn sampler_ui(panel: Bounds, view: Option<&SamplerView>) -> UiTree {
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let mode_label = match view.map(|v| v.patch.mode) {
        Some(SamplerMode::Sliced) => "Sliced",
        _ => "Pitched",
    };
    let root_label = note_name(view.map_or(60, |v| v.patch.root_note));
    let atk = view.map_or(0.02, |v| ((v.patch.adsr.attack_ms - 1.0) / 400.0).clamp(0.0, 1.0));
    let rel = view.map_or(0.14, |v| ((v.patch.adsr.release_ms - 10.0) / 990.0).clamp(0.0, 1.0));
    let slider_y = y + h + 14.0;
    let half = ((panel.w - 36.0) / 2.0).max(60.0);
    let atk_track = Bounds::new(panel.x + 54.0, slider_y, (half - 46.0).max(24.0), 4.0);
    let rel_track = Bounds::new(
        panel.x + 12.0 + half + 48.0,
        slider_y,
        (half - 48.0).max(24.0),
        4.0,
    );
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 24.0, panel.w - 24.0, 18.0);
    let pads = Bounds::new(panel.x + 12.0, footer.y - 42.0, panel.w - 24.0, 36.0);
    let wave_top = slider_y + 14.0;
    let wave = Bounds::new(
        panel.x + 12.0,
        wave_top,
        (panel.w - 24.0).max(1.0),
        (pads.y - wave_top - 8.0).max(36.0),
    );
    let summary = if let Some(view) = view {
        let extra = view.status.as_deref().unwrap_or("");
        if extra.is_empty() {
            format!(
                "{} · Atk {:.0}ms · Rel {:.0}ms",
                view.source_label, view.patch.adsr.attack_ms, view.patch.adsr.release_ms
            )
        } else {
            format!("{} · {extra}", view.source_label)
        }
    } else {
        "Wire Audio/MIDI inputs on the left edge or open a .wav clip".into()
    };

    UiTree::build(panel, |ui| {
        let toolbar = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, toolbar, None, None, |ui| {
            let mut x = toolbar.x;
            ui.button(ids::SAMP_MODE, Bounds::new(x, y, 70.0, h), mode_label, ButtonTone::Accent);
            x += 76.0;
            ui.button(ids::SAMP_SLICE, Bounds::new(x, y, 52.0, h), "Slice", ButtonTone::Neutral);
            x += 58.0;
            ui.button(ids::SAMP_ROOT_DOWN, Bounds::new(x, y, 22.0, h), "-", ButtonTone::Neutral);
            x += 24.0;
            ui.label(Bounds::new(x, y, 42.0, h), root_label, Style::Number, true, false);
            x += 44.0;
            ui.button(ids::SAMP_ROOT_UP, Bounds::new(x, y, 22.0, h), "+", ButtonTone::Neutral);
            let save_x = toolbar.right() - 44.0;
            ui.button(ids::SAMP_OPEN, Bounds::new(save_x - 50.0, y, 44.0, h), "Open", ButtonTone::Neutral);
            ui.button(ids::SAMP_SAVE, Bounds::new(save_x, y, 44.0, h), "Save", ButtonTone::Accent);
        });
        ui.slider(ids::SAMP_ATK, atk_track, "Atk", atk);
        ui.slider(ids::SAMP_REL, rel_track, "Rel", rel);
        ui.region(ids::SAMP_WAVE, wave, Some([242, 235, 220, 255]));

        ui.group(None, pads, None, None, |ui| {
            let gap = 3.0;
            let w = (pads.w - gap * (SAMPLER_PAD_COUNT - 1) as f64) / SAMPLER_PAD_COUNT as f64;
            for i in 0..SAMPLER_PAD_COUNT {
                let rect = Bounds::new(pads.x + i as f64 * (w + gap), pads.y, w.max(1.0), pads.h);
                let (label, active) = if let Some(view) = view {
                    let pitch = pad_pitch(&view.patch, i);
                    let label = match view.patch.mode {
                        SamplerMode::Pitched => note_name(pitch),
                        SamplerMode::Sliced => format!("S{}", i + 1),
                    };
                    (label, view.active_pitch == Some(pitch))
                } else {
                    (format!("P{}", i + 1), false)
                };
                ui.button(
                    WidgetId(ids::SAMP_PAD_BASE + i as u32),
                    rect,
                    label,
                    if active {
                        ButtonTone::Primary
                    } else {
                        ButtonTone::Neutral
                    },
                );
            }
        });
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn metronome_ui(panel: Bounds, view: Option<&MetronomeView>) -> UiTree {
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let running = view.is_some_and(|v| v.running);
    let bpm = view.map_or(100.0, |v| v.bpm);
    let beats_per_bar = view.map_or(4, |v| v.beats_per_bar);
    let count_in = view.map_or(1, |v| v.count_in_bars);
    let audible = view.map_or(true, |v| v.audible);

    let row2_y = y + h + 8.0;
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 24.0, panel.w - 24.0, 18.0);
    let lamps_top = row2_y + h + 10.0;
    let lamps = Bounds::new(
        panel.x + 12.0,
        lamps_top,
        (panel.w - 24.0).max(40.0),
        (footer.y - lamps_top - 6.0).max(28.0),
    );
    let summary = view
        .and_then(|v| v.status.clone())
        .unwrap_or_else(|| {
            if audible {
                "Wire Clock out to Audio Recorder or MIDI".into()
            } else {
                "Visual mode (click muted for mic recording)".into()
            }
        });

    UiTree::build(panel, |ui| {
        let row1 = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, row1, None, None, |ui| {
            let mut x = row1.x;
            ui.button(
                ids::METRO_PLAY,
                Bounds::new(x, y, 58.0, h),
                if running { "Stop" } else { "Start" },
                if running {
                    ButtonTone::Danger
                } else {
                    ButtonTone::Primary
                },
            );
            x += 64.0;
            ui.button(ids::METRO_BPM_DOWN, Bounds::new(x, y, 24.0, h), "-", ButtonTone::Neutral);
            x += 26.0;
            ui.label(
                Bounds::new(x, y, 74.0, h),
                format!("{} BPM", bpm.round() as u32),
                Style::Number,
                true,
                false,
            );
            x += 76.0;
            ui.button(ids::METRO_BPM_UP, Bounds::new(x, y, 24.0, h), "+", ButtonTone::Neutral);
            x += 30.0;
            ui.button(ids::METRO_TAP, Bounds::new(x, y, 48.0, h), "Tap", ButtonTone::Accent);
        });
        let row2 = Bounds::new(panel.x + 12.0, row2_y, panel.w - 24.0, h);
        ui.group(None, row2, None, None, |ui| {
            let mut x = row2.x;
            ui.button(
                ids::METRO_SIG,
                Bounds::new(x, row2_y, 56.0, h),
                format!("{beats_per_bar}/4"),
                ButtonTone::Neutral,
            );
            x += 62.0;
            ui.button(
                ids::METRO_COUNTIN,
                Bounds::new(x, row2_y, 92.0, h),
                if count_in == 0 {
                    "Count-in: Off"
                } else {
                    "Count-in: 1 Bar"
                },
                if count_in > 0 {
                    ButtonTone::Accent
                } else {
                    ButtonTone::Muted
                },
            );
            x += 98.0;
            ui.button(
                ids::METRO_SOUND,
                Bounds::new(x, row2_y, 82.0, h),
                if audible { "Click: On" } else { "Visual Only" },
                if audible {
                    ButtonTone::Accent
                } else {
                    ButtonTone::Neutral
                },
            );
        });
        ui.region(ids::METRO_LAMPS, lamps, Some([242, 235, 220, 255]));
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn tuner_ui(panel: Bounds, view: Option<&TunerView>) -> UiTree {
    let y = panel.y + TITLE_HEIGHT + 8.0;
    let h = 24.0;
    let listening = view.is_some_and(|v| v.listening);
    let preset = view.map_or(TuningPreset::UkuleleGcea, |v| v.preset);
    let footer = Bounds::new(panel.x + 12.0, panel.bottom() - 24.0, panel.w - 24.0, 18.0);
    let strings_h = if preset.strings().is_empty() { 0.0 } else { 30.0 };
    let strings = Bounds::new(
        panel.x + 12.0,
        footer.y - strings_h - if strings_h > 0.0 { 6.0 } else { 0.0 },
        (panel.w - 24.0).max(40.0),
        strings_h,
    );
    let meter_top = y + h + 10.0;
    let meter_bottom = if strings_h > 0.0 {
        strings.y - 8.0
    } else {
        footer.y - 8.0
    };
    let meter = Bounds::new(
        panel.x + 12.0,
        meter_top,
        (panel.w - 24.0).max(40.0),
        (meter_bottom - meter_top).max(60.0),
    );
    let summary = if let Some(view) = view {
        if let Some(status) = &view.status {
            status.clone()
        } else if view.from_wire && !view.listening {
            "Showing pitch from wired Audio input".into()
        } else if view.listening {
            "Pluck a string — green zone is ±5 cents".into()
        } else {
            "Click Mic On to tune your instrument".into()
        }
    } else {
        "Click Mic On to tune your instrument".into()
    };

    UiTree::build(panel, |ui| {
        let toolbar = Bounds::new(panel.x + 12.0, y, panel.w - 24.0, h);
        ui.group(None, toolbar, None, None, |ui| {
            ui.button(
                ids::TUNER_LISTEN,
                Bounds::new(toolbar.x, y, 76.0, h),
                if listening { "Mic: On" } else { "Mic: Off" },
                if listening {
                    ButtonTone::Primary
                } else {
                    ButtonTone::Neutral
                },
            );
            ui.button(
                ids::TUNER_PRESET,
                Bounds::new(toolbar.x + 82.0, y, 86.0, h),
                preset.label(),
                ButtonTone::Accent,
            );
        });
        ui.region(ids::TUNER_METER, meter, Some([242, 235, 220, 255]));
        if strings_h > 0.0 {
            ui.region(ids::TUNER_STRINGS, strings, None);
        }
        ui.label(footer, summary, Style::Number, false, true);
    })
}

pub(in super::super) fn pad_pitch(patch: &SamplerPatch, index: usize) -> u8 {
    match patch.mode {
        SamplerMode::Pitched => patch.root_note.saturating_add(index as u8).min(127),
        SamplerMode::Sliced => 48 + index as u8,
    }
}

pub(in super::super) fn midi_pitch_at(grid: Bounds, y: f64, bottom_pitch: u8) -> Option<u8> {
    if y < grid.y || y >= grid.bottom() {
        return None;
    }
    let row_h = grid.h / f64::from(PIANO_VISIBLE_NOTES);
    let row_from_top = ((y - grid.y) / row_h).floor() as u8;
    let row_from_bottom = PIANO_VISIBLE_NOTES
        .saturating_sub(1)
        .saturating_sub(row_from_top);
    Some(bottom_pitch.saturating_add(row_from_bottom).min(127))
}

pub(super) fn file_label(path: &Path) -> String {
    file_stem_name(path).to_owned()
}

pub(super) fn file_stem_name(path: &Path) -> &str {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
}
