use std::fs::File;
use std::io;
use std::path::PathBuf;

use serde::de::DeserializeOwned;

use super::delta::Checkpoint;
use super::storage::{Checkpoints, read_head};
use super::{Frame, Snapshot, StateSchema};

/// A stable, read-only view of a committed timeline, shared by tests and export.
pub struct TimelineReader {
    checkpoints: Checkpoints,
    _reader_lock: File,
    frames: Vec<Frame>,
}

impl TimelineReader {
    pub fn open(directory: impl Into<PathBuf>, schema: StateSchema) -> io::Result<Self> {
        let directory = directory.into();
        let lock = File::open(directory.join("writer.lock"))?;
        lock.try_lock_shared().map_err(|err| {
            io::Error::other(format!(
                "cannot read timeline {} while it is open for writing: {err}",
                directory.display()
            ))
        })?;
        let head = read_head(&directory, schema)?;
        let checkpoints = Checkpoints::open(directory, Some(&head), false)?;
        let frames = checkpoints.forward_frames(head.tip)?;
        Ok(Self {
            checkpoints,
            _reader_lock: lock,
            frames,
        })
    }

    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }

    pub fn load<S: DeserializeOwned>(&self, id: u64) -> io::Result<Snapshot<S>> {
        self.frames
            .binary_search_by_key(&id, |frame| frame.id)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "checkpoint is outside the committed history",
                )
            })?;
        self.checkpoints.snapshot(id)
    }

    pub fn snapshots<S: DeserializeOwned>(
        &self,
    ) -> impl Iterator<Item = io::Result<Snapshot<S>>> + '_ {
        let mut value = None;
        self.frames.iter().map(move |&frame| {
            let checkpoint: Checkpoint = self.checkpoints.checkpoint(frame.id)?;
            value = Some(checkpoint.payload.restore(value.take())?);
            let state = S::deserialize(value.as_ref().expect("snapshot reconstructed"))?;
            Ok(Snapshot { frame, state })
        })
    }
}
