use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde_json::Value;

use super::delta::{Checkpoint, CheckpointLink, Payload};
use super::retention::{self, Archive, ArchivedCheckpoints};
use super::{FORMAT_VERSION, Frame, Head, Snapshot, StateSchema};

pub(super) fn read_head(directory: &Path, schema: StateSchema) -> io::Result<Head> {
    read_head_matching(directory, Some(schema))
}

pub(super) fn read_head_matching(
    directory: &Path,
    expected: Option<StateSchema>,
) -> io::Result<Head> {
    let file = File::open(directory.join("head.json"))?;
    let head: Head = serde_json::from_reader(BufReader::new(file)).map_err(|err| {
        invalid_data(format!(
            "cannot read timeline {}: {err}. Use --fresh to start a separate timeline",
            directory.display()
        ))
    })?;
    let (game, version) = expected.map_or((head.game.as_str(), head.schema), |schema| {
        (schema.game, schema.version)
    });
    if head.format != FORMAT_VERSION || head.game != game || head.schema != version {
        return Err(invalid_data(format!(
            "incompatible timeline {} ({} schema {}, format {}, expected {} schema {}, format {}). Start explicitly with --fresh or choose a new --timeline path",
            directory.display(),
            head.game,
            head.schema,
            head.format,
            game,
            version,
            FORMAT_VERSION,
        )));
    }
    if head.cursor > head.tip
        || head.tip >= head.next_id
        || (!head.paused && head.cursor != head.tip)
        || head.reset_at.is_some_and(|id| id > head.cursor)
        || head
            .preview_bookmark
            .is_some_and(|id| !head.paused || !head.detached_bookmarks.contains(&id))
        || head
            .retention_start
            .is_some_and(|start| start > head.next_id)
        || head.archive.is_some_and(|archive| {
            Some(archive.first) != head.retention_start
                || archive.first > archive.through
                || archive.through > head.tip
                || archive.through >= archive.generation
                || archive.generation > head.next_id
        })
    {
        return Err(invalid_data("invalid timeline cursor"));
    }
    Ok(head)
}

pub(super) fn previous_id(previous: Option<u64>, id: u64) -> io::Result<Option<u64>> {
    if previous.is_some_and(|previous| previous >= id) {
        return Err(invalid_data("invalid previous checkpoint ID"));
    }
    Ok(previous)
}

/// Batches are indexed by their first checkpoint ID. Single checkpoint files
/// are used by synchronous captures and exact pause and handoff states.
pub(super) struct Checkpoints {
    pub(super) directory: PathBuf,
    pub(super) batches: BTreeSet<u64>,
    pub(super) singles: BTreeSet<u64>,
    cached_batch: RefCell<Option<(u64, Vec<Checkpoint>)>>,
    cached_links: RefCell<Option<(u64, Vec<CheckpointLink>)>>,
    pub(super) archive: Option<ArchivedCheckpoints>,
}

impl Checkpoints {
    pub(super) fn open(directory: PathBuf, head: Option<&Head>, writer: bool) -> io::Result<Self> {
        let mut batches = BTreeSet::new();
        let mut singles = BTreeSet::new();
        let next_id = head.map_or(0, |head| head.next_id);
        let first_id = head.and_then(|head| head.reset_at).unwrap_or(0);
        let range = head.and_then(|head| head.archive);
        let archive = range
            .map(|range| ArchivedCheckpoints::read(&directory, range))
            .transpose()?;
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(first) = file_id(&name, "batch-") {
                if first < first_id {
                    if writer {
                        let _ = remove_if_present(&entry.path());
                    }
                } else if first < next_id {
                    batches.insert(first);
                } else if writer {
                    // An interrupted publish can leave this ID free for a future checkpoint.
                    fs::remove_file(entry.path())?;
                }
            } else if writer {
                if let Some(id) = file_id(&name, "") {
                    if (first_id..next_id).contains(&id) {
                        singles.insert(id);
                    } else {
                        let _ = remove_if_present(&entry.path());
                    }
                } else if file_id(&name, "archive-").is_some_and(|generation| {
                    range.is_none_or(|archive| archive.generation != generation)
                }) {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let mut checkpoints = Self {
            directory,
            batches,
            singles,
            cached_batch: RefCell::new(None),
            cached_links: RefCell::new(None),
            archive,
        };
        if writer {
            checkpoints.retire_archived();
        }
        Ok(checkpoints)
    }

    pub(super) fn remember_batch(&mut self, first: u64, frames: Vec<Checkpoint>) {
        self.batches.insert(first);
        self.cached_batch.replace(Some((first, frames)));
    }

    pub(super) fn clear_caches(&mut self) {
        self.cached_batch.replace(None);
        self.cached_links.replace(None);
    }

    pub(super) fn background_view(&self) -> Self {
        Self {
            directory: self.directory.clone(),
            batches: self.batches.clone(),
            singles: BTreeSet::new(),
            cached_batch: RefCell::new(None),
            cached_links: RefCell::new(None),
            archive: self.archive.clone(),
        }
    }

    pub(super) fn remove_archive(&self, archive: Archive) {
        let _ = fs::remove_file(retention::path(&self.directory, archive.generation));
    }

    pub(super) fn retire_archived(&mut self) {
        if let Some(archive) = self.archive.as_ref().map(|archive| archive.range) {
            self.discard_regular(archive.first, archive.through, true);
        }
    }

    pub(super) fn discard_regular(&mut self, first: u64, last: u64, preserve_batch_tail: bool) {
        if first > last {
            return;
        }
        let mut removed: Vec<_> = self.batches.range(first..=last).copied().collect();
        if preserve_batch_tail && let Some(&boundary) = removed.last() {
            let fully_covered = self.from_batch(boundary, |_| ()).ok().flatten().is_some()
                && self
                    .cached_batch
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, frames)| frames.len() as u64 <= last - boundary + 1);
            if !fully_covered {
                removed.pop();
            }
        }
        self.cached_batch.replace(None);
        self.cached_links.replace(None);
        for first in removed {
            if remove_if_present(&batch_path(&self.directory, first)) {
                self.batches.remove(&first);
            }
        }
        let singles: Vec<_> = self.singles.range(first..=last).copied().collect();
        for id in singles {
            if remove_if_present(&checkpoint_path(&self.directory, id)) {
                self.singles.remove(&id);
            }
        }
    }

    fn from_batch<T>(&self, id: u64, read: impl FnOnce(&Checkpoint) -> T) -> io::Result<Option<T>> {
        let Some(&first) = self.batches.range(..=id).next_back() else {
            return Ok(None);
        };
        let mut cache = self.cached_batch.borrow_mut();
        if cache.as_ref().is_none_or(|(cached, _)| *cached != first) {
            let file = File::open(batch_path(&self.directory, first))?;
            let frames = serde_json::from_reader(BufReader::new(file))?;
            *cache = Some((first, frames));
        }
        Ok(cached_entry(&cache, id).map(read))
    }

    pub(super) fn checkpoint(&self, id: u64) -> io::Result<Checkpoint> {
        if let Some(archive) = self
            .archive
            .as_ref()
            .filter(|archive| (archive.range.first..=archive.range.through).contains(&id))
        {
            return archive.get(id).cloned();
        }
        match self.from_batch(id, Checkpoint::clone)? {
            Some(checkpoint) => Ok(checkpoint),
            None => read_checkpoint(&self.directory, id),
        }
    }

    pub(super) fn link(&self, id: u64) -> io::Result<CheckpointLink> {
        if let Some(archive) = self
            .archive
            .as_ref()
            .filter(|archive| (archive.range.first..=archive.range.through).contains(&id))
        {
            return Ok(archive.get(id)?.into());
        }
        let mut links = self.cached_links.borrow_mut();
        if let Some(link) = cached_entry(&links, id) {
            return Ok(*link);
        }
        if let Some(&first) = self.batches.range(..=id).next_back() {
            if let Some(checkpoint) = cached_entry(&self.cached_batch.borrow(), id) {
                return Ok(checkpoint.into());
            }
            if links.as_ref().is_none_or(|(cached, _)| *cached != first) {
                // Deserialize just the links. Parsing full game states in every
                // batch makes the first seek grow with the whole recording.
                let bytes = fs::read(batch_path(&self.directory, first))?;
                *links = Some((first, serde_json::from_slice(&bytes)?));
            }
            if let Some(link) = cached_entry(&links, id) {
                return Ok(*link);
            }
        }
        read_checkpoint(&self.directory, id)
    }

    pub(super) fn frame(&self, id: u64) -> io::Result<Frame> {
        Ok(Frame {
            id,
            at_ms: self.link(id)?.at_ms,
        })
    }

    pub(super) fn backward_frames(&self, tip: u64, stop: Option<u64>) -> io::Result<Vec<Frame>> {
        let mut frames = Vec::new();
        let mut next = Some(tip);
        while let Some(id) = next {
            if Some(id) == stop {
                return Ok(frames);
            }
            let link: CheckpointLink = self.link(id)?;
            let frame = Frame {
                id,
                at_ms: link.at_ms,
            };
            if frames
                .last()
                .is_some_and(|next: &Frame| next.at_ms < frame.at_ms)
            {
                return Err(invalid_data("timeline timestamps run backwards"));
            }
            frames.push(frame);
            next = previous_id(link.previous, id)?;
        }
        if stop.is_some() {
            return Err(invalid_data("timeline cursor is outside committed history"));
        }
        Ok(frames)
    }

    pub(super) fn forward_frames(&self, tip: u64) -> io::Result<Vec<Frame>> {
        let mut frames = self.backward_frames(tip, None)?;
        frames.reverse();
        Ok(frames)
    }

    pub(super) fn snapshot<S: DeserializeOwned>(&self, id: u64) -> io::Result<Snapshot<S>> {
        let (frame, value) = self.snapshot_value(id)?;
        Ok(Snapshot {
            frame,
            state: serde_json::from_value(value)?,
        })
    }

    pub(super) fn snapshot_value(&self, id: u64) -> io::Result<(Frame, Value)> {
        let mut checkpoint: Checkpoint = self.checkpoint(id)?;
        let frame = Frame {
            id,
            at_ms: checkpoint.at_ms,
        };
        let mut deltas = Vec::new();
        let mut current = id;
        let mut value = loop {
            match checkpoint.payload {
                Payload::Full { state } => break state,
                Payload::Delta { delta } => {
                    deltas.push(delta);
                    current = previous_id(checkpoint.previous, current)?
                        .ok_or_else(|| invalid_data("delta has no previous checkpoint"))?;
                    checkpoint = self.checkpoint(current)?;
                }
            }
        };
        for delta in deltas.into_iter().rev() {
            delta.apply(&mut value)?;
        }
        Ok((frame, value))
    }
}

fn cached_entry<T>(cache: &Option<(u64, Vec<T>)>, id: u64) -> Option<&T> {
    let (first, items) = cache.as_ref()?;
    items.get(usize::try_from(id.checked_sub(*first)?).ok()?)
}

fn file_id(name: &std::ffi::OsStr, prefix: &str) -> Option<u64> {
    let id = name.to_str()?.strip_prefix(prefix)?.strip_suffix(".json")?;
    (id.len() == 20).then(|| id.parse().ok()).flatten()
}

pub(super) fn remove_if_present(path: &Path) -> bool {
    match fs::remove_file(path) {
        Ok(()) => true,
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

pub(super) fn batch_path(directory: &Path, first: u64) -> PathBuf {
    directory.join(format!("batch-{first:020}.json"))
}

pub(super) fn checkpoint_path(directory: &Path, id: u64) -> PathBuf {
    directory.join(format!("{id:020}.json"))
}

fn read_checkpoint<S: DeserializeOwned>(directory: &Path, id: u64) -> io::Result<S> {
    let file = File::open(checkpoint_path(directory, id))?;
    Ok(serde_json::from_reader(BufReader::new(file))?)
}

pub(super) fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(unix)]
pub(super) fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
pub(super) fn sync_directory(_path: &Path) -> io::Result<()> {
    Ok(())
}
