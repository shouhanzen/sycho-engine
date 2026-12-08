use std::io;
use std::sync::Arc;
use std::time::Instant;

use crate::embedded::TimelineStatus;
use crate::timeline::{BookmarkEdit, Frame, TimelineCommand, TimelineWorker};

use super::{AppContext, TimelineGame};

pub(super) struct Playback {
    from_ms: u64,
    pub(super) started: Instant,
    next_ms: u64,
}

impl Playback {
    pub(super) fn new(from_ms: u64, next: Frame) -> Self {
        Self {
            from_ms,
            started: Instant::now(),
            next_ms: next.at_ms,
        }
    }
}

enum TimelineAction {
    Control(TimelineCommand),
    PlayUntil(u64),
}

pub(super) enum TimelineInput {
    Control(TimelineCommand),
    Bookmark(BookmarkEdit),
    Reset,
}

pub(super) struct TimelineSession<G: TimelineGame> {
    pub(super) writer: TimelineWorker<G::Snapshot>,
    pub(super) capture_failed: bool,
    pub(super) paused: bool,
    pub(super) cursor: Option<Frame>,
    pub(super) tip: Option<Frame>,
    pub(super) clock_position: u64,
    pub(super) clock_start: Instant,
    pub(super) playback: Option<Playback>,
    pub(super) bookmark_revision: u64,
    pub(super) detached_bookmark: Option<u64>,
    pub(super) snapshot: Option<G::Snapshot>,
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl<G: TimelineGame> TimelineSession<G> {
    fn live_time_ms(&self) -> u64 {
        self.clock_position
            .saturating_add(elapsed_ms(self.clock_start))
    }

    fn poll_capture(&mut self) {
        for result in self.writer.commits() {
            match result {
                Ok(frame) if !self.paused => {
                    self.cursor = Some(frame);
                    self.tip = Some(frame);
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!("could not record timeline checkpoint: {err}");
                    self.capture_failed = true;
                }
            }
        }
    }

    pub(super) fn start(&mut self, game: &mut G, ctx: &mut AppContext) -> io::Result<G::State> {
        let state = if let Some(snapshot) = self.snapshot.take() {
            game.restore_state(snapshot)
        } else {
            let state = game.init_state(ctx);
            let initial = G::snapshot(&state).clone();
            let position = self.writer.request(move |timeline| {
                timeline.checkpoint_at(&initial, 0)?;
                Ok(timeline.position())
            })?;
            self.cursor = position;
            self.tip = position;
            state
        };
        self.clock_start = Instant::now();
        if let Some(playback) = &mut self.playback {
            playback.started = self.clock_start;
        }
        Ok(state)
    }

    pub(super) fn reset(&mut self, game: &mut G, state: &mut G::State, ctx: &mut AppContext) -> bool {
        let initial = game.init_state(ctx);
        match self.writer.reset(G::snapshot(&initial).clone()) {
            Ok(position) => {
                self.poll_capture();
                *state = initial;
                self.capture_failed = false;
                self.paused = false;
                self.cursor = Some(position);
                self.tip = Some(position);
                self.clock_position = position.at_ms;
                self.clock_start = Instant::now();
                self.playback = None;
                self.detached_bookmark = None;
                true
            }
            Err(err) => {
                *state = game.restore_state(G::snapshot(state).clone());
                eprintln!("could not reset timeline: {err}");
                false
            }
        }
    }

    pub(super) fn apply_command(
        &mut self,
        game: &mut G,
        state: &mut G::State,
        command: TimelineCommand,
    ) {
        self.poll_capture();
        let command = match command {
            TimelineCommand::TogglePause | TimelineCommand::TogglePlayPause
                if self.detached_bookmark.is_some() =>
            {
                TimelineCommand::ReturnFromBookmark
            }
            TimelineCommand::TogglePlayPause if self.status().play_resumes_live() => {
                TimelineCommand::ResumeLive
            }
            TimelineCommand::TogglePlayPause => TimelineCommand::TogglePlayback,
            command => command,
        };
        let was_playing = self.playback.take().is_some();
        if command == TimelineCommand::TogglePlayback && was_playing {
            return;
        }
        self.apply_action(game, state, TimelineAction::Control(command));
    }

    pub(super) fn advance_playback(&mut self, game: &mut G, state: &mut G::State) {
        self.poll_capture();
        let Some(playback) = &self.playback else {
            return;
        };
        let target = playback
            .from_ms
            .saturating_add(elapsed_ms(playback.started));
        if target >= playback.next_ms {
            self.apply_action(game, state, TimelineAction::PlayUntil(target));
        }
    }

    pub(super) fn is_live(&self) -> bool {
        !self.paused
    }

    fn apply_action(&mut self, game: &mut G, state: &mut G::State, action: TimelineAction) {
        let was_paused = self.paused;
        let live_state = (!was_paused).then(|| G::snapshot(state).clone());
        let at_ms = self.live_time_ms();
        let result = self.writer.request(move |timeline| {
            let changed = match action {
                TimelineAction::Control(command) => {
                    let prepared = if command == TimelineCommand::ResumeLive {
                        timeline.resume()
                    } else if let Some(snapshot) = live_state {
                        timeline.pause_at(&snapshot, at_ms)
                    } else if command == TimelineCommand::TogglePause {
                        timeline.resume()
                    } else {
                        Ok(())
                    };
                    prepared.and_then(|()| match command {
                        TimelineCommand::Rewind => timeline.rewind(),
                        TimelineCommand::Forward => timeline.forward(),
                        TimelineCommand::Seek(time) => timeline.seek(time),
                        TimelineCommand::OpenBookmark(id) => timeline.open_bookmark(id).map(Some),
                        TimelineCommand::ReturnFromBookmark => timeline.return_from_bookmark(),
                        _ => Ok(None),
                    })
                }
                TimelineAction::PlayUntil(target) => timeline.play_until(target),
            };
            let next = if matches!(
                action,
                TimelineAction::PlayUntil(_)
                    | TimelineAction::Control(TimelineCommand::TogglePlayback)
            ) && changed.is_ok()
            {
                timeline.next_frame()
            } else {
                Ok(None)
            };
            Ok((
                timeline.is_paused(),
                timeline.position(),
                timeline.tip_position(),
                changed,
                next,
                timeline.detached_bookmark(),
            ))
        });
        match result {
            Ok((paused, cursor, tip, changed, next, detached_bookmark)) => {
                self.poll_capture();
                self.paused = paused;
                self.cursor = cursor;
                self.detached_bookmark = detached_bookmark;
                match tip {
                    Ok(tip) => self.tip = tip,
                    Err(err) => eprintln!("timeline tip unavailable: {err}"),
                }
                if was_paused && !paused {
                    self.clock_position = cursor.map_or(0, |frame| frame.at_ms);
                    self.clock_start = Instant::now();
                }
                match changed {
                    Ok(Some(snapshot)) => *state = game.restore_state(snapshot),
                    Ok(None) => {}
                    Err(err) => eprintln!("timeline control failed: {err}"),
                }
                match next {
                    Ok(Some(next)) => match &mut self.playback {
                        Some(playback) => playback.next_ms = next.at_ms,
                        None => {
                            let from_ms = cursor.expect("playing requires a checkpoint").at_ms;
                            self.playback = Some(Playback::new(from_ms, next));
                        }
                    },
                    Ok(None) => self.playback = None,
                    Err(err) => {
                        self.playback = None;
                        eprintln!("timeline playback failed: {err}");
                    }
                }
            }
            Err(err) => {
                self.playback = None;
                eprintln!("timeline control failed: {err}");
            }
        }
    }

    pub(super) fn status(&self) -> TimelineStatus {
        TimelineStatus {
            cursor: self.cursor,
            tip: self.tip,
            paused: self.paused,
            playing: self.playback.is_some(),
            bookmark_revision: self.bookmark_revision,
            detached_bookmark: self.detached_bookmark,
        }
    }

    pub(super) fn edit_bookmark(&mut self, state: &G::State, edit: BookmarkEdit) {
        let snapshot = (!self.paused && matches!(edit, BookmarkEdit::Save(_)))
            .then(|| G::snapshot(state).clone());
        let at_ms = self.live_time_ms();
        let result = self.writer.request(move |timeline| {
            let edit = match edit {
                BookmarkEdit::Save(name) => (|| {
                    if let Some(state) = snapshot {
                        timeline.checkpoint_at(&state, at_ms)?;
                    }
                    timeline.save_bookmark(&name).map(|_| ())
                })(),
                BookmarkEdit::Remove(id) => timeline.remove_bookmark(id),
            };
            Ok((edit, timeline.bookmark_revision(), timeline.position()))
        });
        match result {
            Ok((edit, revision, position)) => {
                self.poll_capture();
                self.bookmark_revision = revision;
                if !self.paused {
                    self.cursor = position;
                    self.tip = position;
                }
                if let Err(err) = edit {
                    eprintln!("could not edit bookmark: {err}");
                }
            }
            Err(err) => eprintln!("could not edit bookmark: {err}"),
        }
    }

    pub(super) fn capture_frame(&mut self, snapshot: impl FnOnce() -> Arc<G::Snapshot>) {
        if self.capture_failed {
            return;
        }
        let at_ms = self.live_time_ms();
        if let Err(err) = self.writer.capture(snapshot(), at_ms) {
            self.poll_capture();
            if !self.capture_failed {
                eprintln!("could not queue timeline checkpoint: {err}");
                self.capture_failed = true;
            }
        }
    }

    pub(super) fn save(&mut self, state: &G::State) -> io::Result<()> {
        let snapshot = G::snapshot(state).clone();
        let at_ms = self.live_time_ms();
        self.writer
            .request(move |timeline| timeline.checkpoint_at(&snapshot, at_ms))
    }
}
