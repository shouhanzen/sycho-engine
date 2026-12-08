use std::collections::VecDeque;
use std::env;
use std::error::Error;
use std::sync::Arc;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::embedded::{
    DEFAULT_PREVIEW_SIZE, DISPLAY_ENV, EditorEvent, GPU_PREVIEW_EXIT_CODE, GameLink, MasterVolume,
    PreviewMetadata, valid_display_metrics,
};
use crate::input::InputFrame;
use crate::offscreen::PreviewWorker;
use crate::profiling::{PreviewProfile, Span, micros};
use crate::reload::{self, ProcessCommand};
use crate::surface::DisplayMetrics;
use crate::timeline::{ForkState, TimelineCommand};

use super::session::{TimelineInput, TimelineSession};
use super::{AppContext, FRAME_INTERVAL, TimelineGame, exit_for_command, sync_tiles, update_game};

pub(super) fn run_embedded<G: TimelineGame>(
    mut game: G,
    mut session: TimelineSession<G>,
    editor: GameLink,
    preview: PreviewWorker<G::PreviewSnapshot>,
) -> Result<(), Box<dyn Error>> {
    let display = env::var(DISPLAY_ENV)
        .ok()
        .and_then(|encoded| serde_json::from_str(&encoded).ok())
        .filter(|display| valid_display_metrics(*display))
        .unwrap_or_else(|| DisplayMetrics::at_1x(DEFAULT_PREVIEW_SIZE));
    let mut ctx = AppContext::new(display);
    let mut state = session.start(&mut game, &mut ctx)?;
    let mut tiles = None;
    sync_tiles(&mut game, &state, &mut tiles, false, true)?;
    let overseer = reload::listen_for_overseer();
    let mut input = InputFrame::default();
    let mut last_frame = Instant::now();
    let mut deadline = last_frame;
    let mut profile_enabled = false;
    let mut last_volume_request = None;
    // Keep the same snapshots the preview renders, including live states
    // that have not reached the timeline writer yet.
    const FORK_FRAMES: usize = 180;
    let first_stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let mut fork_frames = VecDeque::<(u64, bool, Arc<G::Snapshot>)>::with_capacity(FORK_FRAMES);
    let mut frame = 0;
    let mut tick = 0;
    let exit_code = 'game: loop {
        if let Some(command) = overseer
            .as_ref()
            .and_then(|commands| commands.try_recv().ok())
        {
            if let Some(status) = exit_for_command::<G>(Some(&mut session), &state, command) {
                break status;
            }
        }
        if game.exit_requested() {
            break exit_for_command::<G>(Some(&mut session), &state, ProcessCommand::Stop)
                .unwrap_or(0);
        }

        let now = Instant::now();
        let dt = now.saturating_duration_since(last_frame);
        last_frame = now;
        let mut commands = Vec::new();
        let mut volume_change = None;
        let mut commit_volume = false;
        let mut reload_tiles = false;
        loop {
            let event = match editor.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    break 'game exit_for_command::<G>(
                        Some(&mut session),
                        &state,
                        ProcessCommand::Stop,
                    )
                    .unwrap_or(0);
                }
            };
            match event {
                EditorEvent::Timeline(command) => {
                    if matches!(command, TimelineCommand::Seek(_))
                        && matches!(
                            commands.last(),
                            Some(TimelineInput::Control(TimelineCommand::Seek(_)))
                        )
                    {
                        commands.pop();
                    }
                    commands.push(TimelineInput::Control(command));
                }
                EditorEvent::Bookmark(edit) => commands.push(TimelineInput::Bookmark(edit)),
                EditorEvent::ResetTimeline => commands.push(TimelineInput::Reset),
                EditorEvent::Resize(display) if valid_display_metrics(display) => {
                    ctx.set_display(display, &mut input);
                }
                EditorEvent::Profile(enabled) => profile_enabled = enabled,
                EditorEvent::MasterVolume {
                    percent,
                    request,
                    commit,
                } => {
                    volume_change = Some((percent.min(100), request));
                    commit_volume |= commit;
                }
                EditorEvent::ReloadTiles => reload_tiles = true,
                EditorEvent::ForkPreview { stamp, reply } => {
                    let snapshot = fork_frames.iter().find(|(id, _, _)| *id == stamp).cloned();
                    std::thread::spawn(move || {
                        let result = snapshot
                            .ok_or_else(|| {
                                "That preview is no longer available. Try duplicating the current frame."
                                    .into()
                            })
                            .and_then(|(_, paused, state)| {
                                ForkState::capture(G::SCHEMA, paused, state.as_ref())
                                    .map_err(|err| err.to_string())
                            });
                        ForkState::reply(&reply, result);
                    });
                }
                _ => input.apply_editor_event(event),
            }
        }
        match preview.take_feedback() {
            Ok(Some((size, timings))) if size == ctx.surface_size => {
                game.on_frame_timings(timings);
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("could not draw the editor GPU preview: {err}");
                exit_for_command::<G>(Some(&mut session), &state, ProcessCommand::Stop);
                break GPU_PREVIEW_EXIT_CODE;
            }
        }
        let mut profile = profile_enabled.then(PreviewProfile::default);
        let mut update = Duration::ZERO;
        let should_update = if commands.is_empty() {
            session.advance_playback(&mut game, &mut state);
            session.is_live()
        } else {
            for command in commands {
                match command {
                    TimelineInput::Control(command) => {
                        session.apply_command(&mut game, &mut state, command)
                    }
                    TimelineInput::Bookmark(edit) => session.edit_bookmark(&state, edit),
                    TimelineInput::Reset => {
                        if session.reset(&mut game, &mut state, &mut ctx) {
                            input.apply_editor_event(EditorEvent::ReleaseInput);
                            tick = 0;
                        }
                    }
                }
            }
            false
        };
        if let Some((percent, request)) = volume_change {
            game.set_master_volume(&mut state, percent, commit_volume);
            last_volume_request = Some(request);
        }
        if let Err(err) = sync_tiles(&mut game, &state, &mut tiles, reload_tiles, true) {
            eprintln!("could not refresh tile level: {err}");
        }
        if should_update {
            let (_, span) =
                Span::measure(|| update_game(&mut game, &mut state, &mut input, dt, &mut ctx));
            update = span.elapsed;
            tick += 1;
            if let Err(err) = sync_tiles(&mut game, &state, &mut tiles, false, true) {
                eprintln!("could not load active tile level: {err}");
            }
        } else {
            last_frame = Instant::now();
        }

        let start = profile_enabled.then(Instant::now);
        let snapshot = Arc::new(G::snapshot(&state).clone());
        if let (Some(profile), Some(start)) = (&mut profile, start) {
            profile.snapshot_us = micros(start.elapsed());
        }
        if should_update {
            let start = profile_enabled.then(Instant::now);
            session.capture_frame(|| Arc::clone(&snapshot));
            if let (Some(profile), Some(start)) = (&mut profile, start) {
                profile.timeline_us = micros(start.elapsed());
            }
        }
        let stamp = first_stamp.wrapping_add(frame);
        if fork_frames.len() == FORK_FRAMES {
            fork_frames.pop_front();
        }
        fork_frames.push_back((stamp, session.paused, Arc::clone(&snapshot)));
        let metadata = PreviewMetadata {
            stamp: Some(stamp),
            tile_level: tiles.as_ref().and_then(|level| level.preview),
            display: Some(ctx.display()),
            status: session.status(),
            master_volume: game.master_volume(&state).map(|percent| MasterVolume {
                percent: percent.min(100),
                request: last_volume_request,
            }),
        };
        frame += 1;
        let start = profile_enabled.then(Instant::now);
        let snapshot = game.preview_snapshot(snapshot, metadata.status.paused);
        if let (Some(profile), Some(start)) = (&mut profile, start) {
            profile.frame = frame;
            profile.tick = tick;
            profile.snapshot_us += micros(start.elapsed());
        }
        preview.publish(ctx.surface_size, metadata, snapshot, update, profile);
        input.clear_frame_transients();
        // Keep oversleep from accumulating across frames, and skip missed deadlines.
        let finished = Instant::now();
        deadline = (deadline + FRAME_INTERVAL).max(finished);
        std::thread::sleep(deadline.saturating_duration_since(finished));
    };
    game.shutdown(&state);
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
    Ok(())
}
