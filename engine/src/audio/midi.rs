use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::persistence::{JsonWriteOptions, write_json_atomic};

pub fn is_midi_clip(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.to_ascii_lowercase().ends_with(".midi.json"))
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoteEvent {
    pub pitch: u8,
    pub start_beat: f32,
    pub duration_beats: f32,
    pub velocity: f32,
}

impl NoteEvent {
    pub fn new(pitch: u8, start_beat: f32, duration_beats: f32, velocity: f32) -> Self {
        Self {
            pitch: pitch.min(127),
            start_beat: start_beat.max(0.0),
            duration_beats: duration_beats.max(0.0625),
            velocity: velocity.clamp(0.05, 1.0),
        }
    }

    pub fn end_beat(&self) -> f32 {
        self.start_beat + self.duration_beats
    }
}

/// A beat-based note sequence stored as `.midi.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MidiClip {
    pub bpm: f32,
    pub length_beats: f32,
    pub notes: Vec<NoteEvent>,
}

impl Default for MidiClip {
    fn default() -> Self {
        Self {
            bpm: 120.0,
            length_beats: 8.0,
            notes: Vec::new(),
        }
    }
}

impl MidiClip {
    pub fn new(bpm: f32, length_beats: f32) -> Self {
        Self {
            bpm: bpm.clamp(30.0, 300.0),
            length_beats: length_beats.max(1.0),
            notes: Vec::new(),
        }
    }

    pub fn sort_notes(&mut self) {
        self.notes.sort_by(|a, b| {
            a.start_beat
                .total_cmp(&b.start_beat)
                .then_with(|| a.pitch.cmp(&b.pitch))
        });
    }

    pub fn add_note(&mut self, note: NoteEvent) {
        if note.end_beat() > self.length_beats {
            self.length_beats = (note.end_beat() / 4.0).ceil().max(1.0) * 4.0;
        }
        self.notes.push(note);
        self.sort_notes();
    }

    pub fn read_json(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let mut clip: Self = serde_json::from_reader(BufReader::new(file))?;
        clip.bpm = clip.bpm.clamp(30.0, 300.0);
        clip.length_beats = clip.length_beats.max(1.0);
        clip.sort_notes();
        Ok(clip)
    }

    pub fn write_json(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        write_json_atomic(path, self, JsonWriteOptions::PRETTY)
    }
}

pub fn midi_to_hz(midi: u8) -> f32 {
    440.0 * 2.0_f32.powf((f32::from(midi) - 69.0) / 12.0)
}

pub fn hz_to_midi_f32(hz: f32) -> f32 {
    69.0 + 12.0 * (hz.max(1e-3) / 440.0).log2()
}

pub fn note_name(midi: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let octave = i32::from(midi / 12) - 1;
    format!("{}{octave}", NAMES[usize::from(midi % 12)])
}

pub fn is_black_key(midi: u8) -> bool {
    matches!(midi % 12, 1 | 3 | 6 | 8 | 10)
}
