use engine::audio::{SamplerMode, is_black_key, note_name};

use super::super::audio::{
    AudioChrome, PIANO_VISIBLE_NOTES, clip2midi_ui, ids, metronome_ui, midi_ui, recorder_ui,
    sampler_ui, tuner_ui,
};
use super::super::board::{Bounds, PanelWindow, Point};
use super::super::text::Style;
use super::ui::draw_ui_tree;
use super::{BORDER, GREEN, GREEN_LIGHT, GRID, HEADER, INK, MUTED, PAPER, Painter, RED, WHITE};

const AMBER: [u8; 4] = [166, 98, 22, 255];
const AMBER_LIGHT: [u8; 4] = [247, 231, 196, 255];

pub(super) fn draw_recorder(
    paint: &mut Painter<'_>,
    panel: &PanelWindow,
    audio: &AudioChrome,
) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.recorders.get(&panel.id);
    let tree = recorder_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    if let (Some(wave), Some(view)) = (tree.bounds_of(ids::REC_WAVE), view) {
        if let Some(remaining) = view.count_in_remaining {
            paint.fill(wave, GREEN_LIGHT);
            paint.centered_text(
                wave,
                &format!("Count-in: {remaining}"),
                GREEN,
                Style::Title,
            );
        } else {
            draw_waveform(paint, wave, &view.peaks, GREEN);
            let sx = wave.x + f64::from(view.trim_start) * wave.w;
            let ex = wave.x + f64::from(view.trim_end) * wave.w;
            if view.trim_start > 0.005 {
                paint.fill(Bounds::new(wave.x, wave.y, sx - wave.x, wave.h), GRID);
            }
            if view.trim_end < 0.995 {
                paint.fill(Bounds::new(ex, wave.y, wave.right() - ex, wave.h), GRID);
            }
            paint.vertical_rule(Bounds::new(sx, wave.y, 2.0, wave.h), RED);
            paint.vertical_rule(Bounds::new(ex, wave.y, 2.0, wave.h), RED);
            if let Some(head) = view.playhead {
                let hx = wave.x + f64::from(head.clamp(0.0, 1.0)) * wave.w;
                paint.vertical_rule(Bounds::new(hx, wave.y, 2.0, wave.h), INK);
            }
        }
    }
}

pub(super) fn draw_clip2midi(
    paint: &mut Painter<'_>,
    panel: &PanelWindow,
    audio: &AudioChrome,
) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.converters.get(&panel.id);
    let tree = clip2midi_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    if let (Some(wave), Some(view)) = (tree.bounds_of(ids::C2M_WAVE), view) {
        draw_waveform(paint, wave, &view.peaks, BORDER);
        let total_beats = view.preview.length_beats.max(1.0);
        let (min_p, max_p) = if let Some(map) = &view.heatmap {
            (map.min_pitch, map.max_pitch.max(map.min_pitch + 4))
        } else {
            let min_p = view
                .preview
                .notes
                .iter()
                .map(|n| n.pitch)
                .min()
                .unwrap_or(48)
                .saturating_sub(2);
            let max_p = view
                .preview
                .notes
                .iter()
                .map(|n| n.pitch)
                .max()
                .unwrap_or(72)
                .saturating_add(2)
                .max(min_p + 4);
            (min_p, max_p)
        };
        if let Some(map) = &view.heatmap
            && map.cols > 0
            && map.rows > 0
        {
            let cell_w = wave.w / map.cols as f64;
            let cell_h = wave.h / map.rows as f64;
            for r in 0..map.rows {
                let y = wave.bottom() - (r + 1) as f64 * cell_h;
                for c in 0..map.cols {
                    let v = map.values[r * map.cols + c];
                    if v < 0.14 {
                        continue;
                    }
                    let t = ((v - 0.14) / 0.86).clamp(0.0, 1.0);
                    // Blend from warm paper header toward ochre/amber as activation strengthens.
                    let color = [
                        (242.0 - t * 62.0) as u8,
                        (235.0 - t * 125.0) as u8,
                        (220.0 - t * 185.0) as u8,
                        255,
                    ];
                    paint.fill(
                        Bounds::new(
                            wave.x + c as f64 * cell_w,
                            y,
                            cell_w.max(1.0),
                            cell_h.max(1.5),
                        ),
                        color,
                    );
                }
            }
        }
        let span = f64::from(max_p - min_p);
        for note in &view.preview.notes {
            let nx = wave.x + f64::from(note.start_beat / total_beats) * wave.w;
            let nw = (f64::from(note.duration_beats / total_beats) * wave.w).max(4.0);
            let norm_p = f64::from(note.pitch.saturating_sub(min_p)) / span;
            let ny = (wave.bottom() - 8.0 - norm_p * (wave.h - 14.0))
                .clamp(wave.y + 1.0, wave.bottom() - 7.0);
            paint.fill(Bounds::new(nx, ny, nw, 6.0), GREEN);
        }
    }
}

pub(super) fn draw_midi(paint: &mut Painter<'_>, panel: &PanelWindow, audio: &AudioChrome) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.midis.get(&panel.id);
    let tree = midi_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    let (Some(keys), Some(grid)) = (tree.bounds_of(ids::MIDI_KEYS), tree.bounds_of(ids::MIDI_GRID))
    else {
        return;
    };
    let rows = PIANO_VISIBLE_NOTES;
    let row_h = grid.h / f64::from(rows);
    let bottom_pitch = view.map_or(55, |v| v.bottom_pitch);
    let length_beats = view.map_or(8.0, |v| v.clip.length_beats.max(4.0));

    for row in 0..rows {
        let pitch = bottom_pitch.saturating_add(rows - 1 - row).min(127);
        let y = grid.y + f64::from(row) * row_h;
        let black = is_black_key(pitch);
        paint.fill(
            Bounds::new(keys.x, y, keys.w, (row_h - 1.0).max(1.0)),
            if black { INK } else { PAPER },
        );
        paint.horizontal_rule(Bounds::new(keys.x, y + row_h, keys.w, 1.0), BORDER);
        if pitch % 12 == 0 || row_h >= 13.0 {
            paint.text(
                Point::new(keys.x + 4.0, y + (row_h - 11.0).max(0.0) * 0.5),
                &note_name(pitch),
                if black { WHITE } else { INK },
                Style::Number,
            );
        }
        if black {
            paint.fill(Bounds::new(grid.x, y, grid.w, row_h), HEADER);
        }
        paint.horizontal_rule(Bounds::new(grid.x, y + row_h, grid.w, 1.0), GRID);
    }

    let total_beats = length_beats.ceil() as u32;
    for beat in 0..=total_beats {
        let bx = grid.x + (f64::from(beat) / f64::from(length_beats)) * grid.w;
        paint.vertical_rule(
            Bounds::new(bx, grid.y, 1.0, grid.h),
            if beat % 4 == 0 { BORDER } else { GRID },
        );
    }

    if let Some(view) = view {
        for note in &view.clip.notes {
            if note.pitch < bottom_pitch || note.pitch >= bottom_pitch.saturating_add(rows) {
                continue;
            }
            let row = rows - 1 - (note.pitch - bottom_pitch);
            let nx = grid.x + f64::from(note.start_beat / length_beats) * grid.w;
            let nw = (f64::from(note.duration_beats / length_beats) * grid.w).max(5.0);
            let ny = grid.y + f64::from(row) * row_h + 1.0;
            let nh = (row_h - 2.0).max(2.0);
            if let Some(rect) = Bounds::new(nx, ny, nw, nh).intersect(grid) {
                paint.fill(rect, GREEN);
            }
        }
        if let Some(head) = view.playhead {
            let hx = grid.x + f64::from((head / length_beats).clamp(0.0, 1.0)) * grid.w;
            paint.vertical_rule(Bounds::new(hx, grid.y, 2.0, grid.h), RED);
        }
    }
}

pub(super) fn draw_sampler(paint: &mut Painter<'_>, panel: &PanelWindow, audio: &AudioChrome) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.samplers.get(&panel.id);
    let tree = sampler_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    if let (Some(wave), Some(view)) = (tree.bounds_of(ids::SAMP_WAVE), view) {
        draw_waveform(paint, wave, &view.peaks, GREEN);
        if view.patch.mode == SamplerMode::Sliced {
            for &slice in &view.patch.slices {
                let sx = wave.x + f64::from(slice.clamp(0.0, 1.0)) * wave.w;
                paint.vertical_rule(Bounds::new(sx, wave.y, 1.5, wave.h), RED);
            }
        }
    }
}

pub(super) fn draw_metronome(paint: &mut Painter<'_>, panel: &PanelWindow, audio: &AudioChrome) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.metronomes.get(&panel.id);
    let tree = metronome_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    let Some(lamps) = tree.bounds_of(ids::METRO_LAMPS) else {
        return;
    };
    let beats = view.map_or(4, |v| v.beats_per_bar.max(1));
    let running = view.is_some_and(|v| v.running);
    let active_beat = view.map_or(0, |v| v.beat_in_bar);
    let phase = view.map_or(0.0, |v| v.beat_phase);

    let pad = 6.0;
    let gap = 6.0;
    let bar_h = 4.0;
    let lamp_h = (lamps.h - pad * 2.0 - bar_h - 4.0).max(12.0);
    let total_w = (lamps.w - pad * 2.0 - gap * f64::from(beats.saturating_sub(1))).max(1.0);
    let lamp_w = total_w / f64::from(beats);

    for b in 0..beats {
        let rect = Bounds::new(
            lamps.x + pad + f64::from(b) * (lamp_w + gap),
            lamps.y + pad,
            lamp_w,
            lamp_h,
        );
        let lit = running && b == active_beat;
        let is_downbeat = b == 0;
        let bg = if lit {
            if is_downbeat { GREEN } else { AMBER }
        } else if is_downbeat {
            GREEN_LIGHT
        } else {
            PAPER
        };
        let fg = if lit { WHITE } else { INK };
        paint.fill(rect, bg);
        paint.centered_text(rect, &(b + 1).to_string(), fg, Style::Title);
    }

    // Visual beat-phase progress sweep so Visual Only mode is easy to play against.
    let progress_bg = Bounds::new(
        lamps.x + pad,
        lamps.bottom() - pad - bar_h,
        (lamps.w - pad * 2.0).max(1.0),
        bar_h,
    );
    paint.fill(progress_bg, GRID);
    if running {
        let bar_frac = (f64::from(active_beat) + f64::from(phase)) / f64::from(beats);
        paint.fill(
            Bounds::new(
                progress_bg.x,
                progress_bg.y,
                (progress_bg.w * bar_frac.clamp(0.0, 1.0)).max(2.0),
                progress_bg.h,
            ),
            if active_beat == 0 { GREEN } else { AMBER },
        );
    }
}

pub(super) fn draw_tuner(paint: &mut Painter<'_>, panel: &PanelWindow, audio: &AudioChrome) {
    let title = paint.board.window_label(panel);
    paint.text(
        Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0),
        &title,
        INK,
        Style::Title,
    );
    let view = audio.tuners.get(&panel.id);
    let tree = tuner_ui(panel.bounds, view);
    draw_ui_tree(paint, &tree);

    let Some(meter) = tree.bounds_of(ids::TUNER_METER) else {
        return;
    };
    let reading = view.and_then(|v| v.reading);
    let preset = view.map(|v| v.preset);

    // Top section: Note name, frequency, and cents deviation readout.
    let readout_h = (meter.h * 0.52).max(28.0);
    let readout = Bounds::new(meter.x + 8.0, meter.y + 4.0, meter.w - 16.0, readout_h);
    if let Some(r) = reading {
        let in_tune = r.in_tune();
        let color = if in_tune {
            GREEN
        } else if r.cents.abs() <= 18.0 {
            AMBER
        } else {
            RED
        };
        let note_box = Bounds::new(readout.x, readout.y, readout.w * 0.42, readout.h);
        paint.centered_text(note_box, &r.note_label(), color, Style::Title);

        let info_x = note_box.right() + 6.0;
        let info_w = (readout.right() - info_x).max(1.0);
        let hz_box = Bounds::new(info_x, readout.y + 2.0, info_w, readout.h * 0.48);
        paint.centered_text(hz_box, &format!("{:.1} Hz", r.hz), INK, Style::Number);

        let cents_label = if in_tune {
            "In Tune".to_owned()
        } else if r.cents > 0.0 {
            format!("+{:.0}¢  (Sharp ↓)", r.cents)
        } else {
            format!("{:.0}¢  (Flat ↑)", r.cents)
        };
        let cents_box = Bounds::new(info_x, hz_box.bottom(), info_w, readout.h * 0.48);
        paint.centered_text(cents_box, &cents_label, color, Style::Label);
    } else {
        let msg = if view.is_some_and(|v| v.listening) {
            "Listening…"
        } else {
            "--"
        };
        paint.centered_text(readout, msg, MUTED, Style::Title);
    }

    // Bottom section: -50¢ .. 0¢ .. +50¢ needle meter.
    let track_y = meter.y + readout_h + 12.0;
    let track_h = (meter.bottom() - track_y - 16.0).clamp(12.0, 26.0);
    let track = Bounds::new(meter.x + 14.0, track_y, (meter.w - 28.0).max(20.0), track_h);
    paint.fill(track, PAPER);

    // ±5¢ in-tune green sweet spot.
    let sweet_w = track.w * 0.10;
    let center_x = track.x + track.w * 0.5;
    paint.fill(
        Bounds::new(center_x - sweet_w * 0.5, track.y, sweet_w, track.h),
        GREEN_LIGHT,
    );
    // Tick marks at -50, -25, 0, +25, +50 cents.
    for frac in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let tx = track.x + track.w * frac;
        let is_center = (frac - 0.5).abs() < 0.01;
        paint.vertical_rule(
            Bounds::new(tx, track.y, if is_center { 2.0 } else { 1.0 }, track.h),
            if is_center { GREEN } else { BORDER },
        );
    }
    if let Some(r) = reading {
        let norm = ((r.cents + 50.0) / 100.0).clamp(0.0, 1.0);
        let nx = track.x + track.w * f64::from(norm);
        let needle_color = if r.in_tune() {
            GREEN
        } else if r.cents.abs() <= 18.0 {
            AMBER
        } else {
            RED
        };
        paint.fill(
            Bounds::new(nx - 2.0, track.y - 3.0, 4.0, track.h + 6.0),
            needle_color,
        );
    }
    let scale_y = track.bottom() + 2.0;
    paint.text(Point::new(track.x, scale_y), "-50¢", MUTED, Style::Caption);
    paint.centered_text(
        Bounds::new(center_x - 16.0, scale_y, 32.0, 14.0),
        "0¢",
        GREEN,
        Style::Caption,
    );
    let right_lbl = "+50¢";
    paint.text(
        Point::new(
            track.right() - paint.text_width(right_lbl, Style::Caption),
            scale_y,
        ),
        right_lbl,
        MUTED,
        Style::Caption,
    );

    // Optional instrument string badges (e.g. Ukulele G4 C4 E4 A4).
    if let (Some(strings_area), Some(preset)) = (tree.bounds_of(ids::TUNER_STRINGS), preset) {
        let strings = preset.strings();
        if !strings.is_empty() {
            let nearest = reading.and_then(|r| preset.nearest_string(r.hz));
            let gap = 6.0;
            let w = (strings_area.w - gap * (strings.len().saturating_sub(1)) as f64)
                / strings.len() as f64;
            for (idx, &pitch) in strings.iter().enumerate() {
                let rect = Bounds::new(
                    strings_area.x + idx as f64 * (w + gap),
                    strings_area.y,
                    w.max(1.0),
                    strings_area.h,
                );
                let is_nearest = nearest.is_some_and(|(i, _, _)| i == idx);
                let in_tune = nearest.is_some_and(|(i, _, c)| i == idx && c.abs() <= 5.0);
                let (bg, fg) = if in_tune {
                    (GREEN, WHITE)
                } else if is_nearest {
                    (AMBER_LIGHT, AMBER)
                } else {
                    (HEADER, INK)
                };
                paint.fill(rect, bg);
                paint.centered_text(rect, &note_name(pitch), fg, Style::Label);
            }
        }
    }
}

fn draw_waveform(
    paint: &mut Painter<'_>,
    bounds: Bounds,
    peaks: &[(f32, f32)],
    color: [u8; 4],
) {
    let mid = bounds.y + bounds.h * 0.5;
    paint.horizontal_rule(Bounds::new(bounds.x, mid, bounds.w, 1.0), GRID);
    if peaks.is_empty() {
        paint.centered_text(bounds, "No audio loaded", MUTED, Style::Label);
        return;
    }
    let half_h = (bounds.h * 0.45).max(1.0);
    let step = bounds.w / peaks.len() as f64;
    for (i, &(min_v, max_v)) in peaks.iter().enumerate() {
        let x = bounds.x + i as f64 * step;
        let top = mid - f64::from(max_v.clamp(-1.0, 1.0)) * half_h;
        let bottom = mid - f64::from(min_v.clamp(-1.0, 1.0)) * half_h;
        let h = (bottom - top).max(1.5);
        paint.fill(Bounds::new(x, top, step.max(1.0), h), color);
    }
}
