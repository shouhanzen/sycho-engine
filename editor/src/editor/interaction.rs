mod keyboard;
mod panels;
mod pointer;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use engine::embedded::{EditorEvent, TimelineStatus};
use engine::timeline::TimelineCommand;
use winit::event::{ModifiersState, MouseButton, VirtualKeyCode};
use winit::event_loop::ControlFlow;
use winit::window::CursorIcon;

use super::audio::AudioStudio;
use super::board::{
    Board, Bounds, Edges, GameHeader, Panel, PanelMenu, Point, PortEndpoint, TITLE_HEIGHT,
    TimelineLayout, Transport, WindowId, fullscreen_exit_button, viewport,
};
use super::canvas::{Chrome, FullscreenChrome, GameChrome};
use super::connection::Snapshot;
use super::explorer::Explorer;
use super::panel::{EditorPanel, PortDirection, SignalKind};
use super::profiler::ProfilerPanel;
use super::render::{FrameRequest, Preview};
use super::workspace::{Display, Workspace};
use super::{art, bookmarks, level, target};

pub(super) const SEEK_INTERVAL: Duration = Duration::from_millis(55);
pub(super) const PANEL_DRAG_THRESHOLD: f64 = 6.0;
pub(super) const BLUR_DURATION: Duration = Duration::from_millis(240);
pub(super) const ANIMATION_INTERVAL: Duration = Duration::from_millis(16);
pub(super) const FULLSCREEN_EXIT_HINT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
pub(super) enum Gesture {
    Pan {
        button: MouseButton,
        origin: Point,
        pan: Point,
    },
    Move {
        id: WindowId,
        origin: Point,
        bounds: Bounds,
        undock: bool,
        allow_dock: bool,
    },
    Resize {
        id: WindowId,
        origin: Point,
        bounds: Bounds,
        edges: Edges,
    },
    Target {
        id: WindowId,
        start: Point,
        since: Option<Instant>,
    },
    Cable {
        window: WindowId,
        port: &'static str,
        direction: PortDirection,
        signal: SignalKind,
    },
    /// Opaque pointer capture owned by a panel; the Board Shell routes move/up directly to it.
    Panel {
        id: WindowId,
        button: MouseButton,
    },
}

impl Gesture {
    pub(super) fn button(self) -> MouseButton {
        match self {
            Self::Pan { button, .. } | Self::Panel { button, .. } => button,
            _ => MouseButton::Left,
        }
    }
}

/// Panel-internal pointer capture tag (panels own their drag state; Board Shell only routes events).
#[derive(Clone, Copy)]
pub(super) enum PanelCapture {
    /// Delegated to any `EditorPanel` controller (`AudioStudio`, `Assets`, `ProfilerPanel`, ...).
    Delegated,
    GameZoom,
    GameVolume,
    TimelineScrub { game: WindowId },
    Level,
}

pub(super) enum GameKeyRoute {
    Gameplay,
    Timeline,
}

pub(super) struct TargetDropdown {
    pub(super) id: WindowId,
    pub(super) offset: usize,
}

#[derive(Clone, Copy)]
pub(super) struct ResetPrompt {
    pub(super) timeline: WindowId,
    pub(super) game: WindowId,
}

pub(super) struct FullscreenGame {
    pub(super) id: WindowId,
    pub(super) previous_focus: Option<WindowId>,
    pub(super) hint_until: Instant,
}

#[derive(Default)]
pub(super) struct Interaction {
    pub(super) cursor: Option<Point>,
    pub(super) focused: Option<WindowId>,
    pub(super) profiler: ProfilerPanel,
    pub(super) preview_buttons: Vec<MouseButton>,
    pub(super) preview_keys: HashMap<VirtualKeyCode, GameKeyRoute>,
    pub(super) gesture: Option<Gesture>,
    pub(super) panel_capture: Option<(WindowId, PanelCapture)>,
    pub(super) drag_ms: Option<(WindowId, u64)>,
    pub(super) pending_seek: Option<(WindowId, u64)>,
    pub(super) last_seek: Option<Instant>,
    pub(super) modifiers: ModifiersState,
    pub(super) menu_open: bool,
    pub(super) target_menu: Option<TargetDropdown>,
    pub(super) header_menu: Option<target::HeaderMenu>,
    pub(super) duplicating: BTreeSet<WindowId>,
    pub(super) notice: Option<(String, Instant)>,
    pub(super) bookmark_popup: Option<bookmarks::Popup>,
    pub(super) reset_prompt: Option<ResetPrompt>,
    pub(super) fullscreen: Option<FullscreenGame>,
    pub(super) explorers: BTreeMap<WindowId, Explorer>,
    pub(super) active_explorer: Option<WindowId>,
    pub(super) levels: BTreeMap<WindowId, level::Editor>,
    pub(super) selected_level: Option<WindowId>,
    pub(super) last_level: Option<WindowId>,
    pub(super) picked_tile: Option<art::Pick>,
    pub(super) assets: art::Assets,
    pub(super) audio: AudioStudio,
    pub(super) last_asset_directory: Option<PathBuf>,
}


impl Interaction {
    pub(super) fn capture_panel(
        &mut self,
        id: WindowId,
        button: MouseButton,
        capture: PanelCapture,
    ) {
        self.gesture = Some(Gesture::Panel { id, button });
        self.panel_capture = Some((id, capture));
    }

    pub(super) fn captured_level(&self) -> Option<WindowId> {
        match self.panel_capture {
            Some((id, PanelCapture::Level)) => Some(id),
            _ => None,
        }
    }

    pub(super) fn panel_controller(&self, kind: Panel) -> Option<&dyn EditorPanel> {
        match kind {
            Panel::AudioRecorder
            | Panel::Clip2Midi
            | Panel::Midi
            | Panel::Sampler
            | Panel::Metronome
            | Panel::Tuner => Some(&self.audio),
            Panel::TileAtlas | Panel::TextureInspector => Some(&self.assets),
            Panel::Profiler => Some(&self.profiler),
            _ => None,
        }
    }

    pub(super) fn panel_controller_mut(&mut self, kind: Panel) -> Option<&mut dyn EditorPanel> {
        match kind {
            Panel::AudioRecorder
            | Panel::Clip2Midi
            | Panel::Midi
            | Panel::Sampler
            | Panel::Metronome
            | Panel::Tuner => Some(&mut self.audio),
            Panel::TileAtlas | Panel::TextureInspector => Some(&mut self.assets),
            Panel::Profiler => Some(&mut self.profiler),
            _ => None,
        }
    }

    pub(super) fn fullscreen_game(&self) -> Option<WindowId> {
        self.fullscreen.as_ref().map(|fullscreen| fullscreen.id)
    }

    pub(super) fn fullscreen_exit_visible(&self, display: Display, now: Instant) -> bool {
        self.fullscreen.as_ref().is_some_and(|fullscreen| {
            let size = display.logical();
            let button = fullscreen_exit_button(size);
            let left = (button.x - 16.0).max(0.0);
            let top_corner = Bounds::new(
                left,
                0.0,
                f64::from(size.width) - left,
                button.bottom() + 10.0,
            );
            now < fullscreen.hint_until
                || self.cursor.is_some_and(|point| top_corner.contains(point))
        })
    }

    pub(super) fn enter_fullscreen(&mut self, workspace: &Workspace, id: WindowId, window_focused: bool) {
        self.fullscreen = Some(FullscreenGame {
            id,
            previous_focus: self.focused,
            hint_until: Instant::now() + FULLSCREEN_EXIT_HINT,
        });
        self.switch_playtest_focus(workspace, Some(id), window_focused);
    }

    pub(super) fn leave_fullscreen(&mut self, workspace: &Workspace, window_focused: bool) {
        if let Some(fullscreen) = self.fullscreen.take() {
            let focus = fullscreen
                .previous_focus
                .filter(|id| workspace.games.contains_key(id));
            self.switch_playtest_focus(workspace, focus, window_focused);
        }
    }

    pub(super) fn switch_playtest_focus(
        &mut self,
        workspace: &Workspace,
        focus: Option<WindowId>,
        window_focused: bool,
    ) {
        if self.focused == focus {
            if let Some(game) = focus.and_then(|id| workspace.games.get(&id)) {
                game.bridge.send(EditorEvent::ReleaseInput);
            }
            self.preview_buttons.clear();
            self.preview_keys.clear();
        } else {
            self.focus(workspace, focus, window_focused);
        }
    }

    pub(super) fn target_at(
        &self,
        board: &Board,
        source: WindowId,
        display: Display,
    ) -> Option<WindowId> {
        let point = self.cursor?;
        if !viewport(display.logical()).contains(point)
            || PanelMenu::new(display.logical()).button.contains(point)
        {
            return None;
        }
        let expected = board.window(source)?.kind().ref_target()?;
        board.target_at(expected, board.world_at(point))
    }

    pub(super) fn focus(&mut self, workspace: &Workspace, id: Option<WindowId>, window_focused: bool) {
        if self.focused == id {
            return;
        }
        if let Some(old) = self.focused.and_then(|old| workspace.games.get(&old)) {
            old.bridge.send(EditorEvent::ReleaseInput);
            old.bridge.send(EditorEvent::Focus(false));
        }
        self.focused = id;
        self.preview_buttons.clear();
        self.preview_keys.clear();
        if let Some(game) = id.and_then(|id| workspace.games.get(&id)) {
            game.bridge.send(EditorEvent::Focus(window_focused));
        }
    }

    pub(super) fn sync_profiling(&mut self, workspace: &Workspace) {
        let targets: BTreeSet<_> = workspace
            .board
            .windows()
            .filter(|panel| panel.kind() == Panel::Profiler)
            .filter_map(|panel| panel.attached_game())
            .collect();
        for (&id, game) in &workspace.games {
            game.bridge.set_profiling(targets.contains(&id));
        }
    }

    pub(super) fn sync_level_editor(&mut self, workspace: &Workspace) {
        let mut changed = false;
        self.levels.retain(|id, _| {
            let keep = workspace.board.window(*id).is_some();
            changed |= !keep;
            keep
        });
        for panel in workspace
            .board
            .windows()
            .filter(|panel| panel.kind() == Panel::LevelEditor)
        {
            let target = panel.attached_game().and_then(|id| {
                let game = workspace.games.get(&id)?;
                let stamp = game.bridge.snapshot().frame?.tile_level?;
                Some((id, &game.project, stamp))
            });
            let editor = self.levels.entry(panel.id).or_default();
            if let Some(replaced) = editor.sync(target) {
                if replaced
                    && matches!(self.panel_capture, Some((id, PanelCapture::Level)) if id == panel.id)
                {
                    self.gesture = None;
                    self.panel_capture = None;
                }
                changed = true;
            }
            editor.set_selected(self.selected_level == Some(panel.id));
        }
        if changed {
            self.sync_assets(workspace);
        }
    }

    pub(super) fn sync_assets(&mut self, workspace: &Workspace) {
        self.assets
            .sync(&workspace.board, &self.levels, self.picked_tile.as_ref());
    }

    pub(super) fn select_level(&mut self, selected: Option<WindowId>) {
        if let Some(previous) = self.selected_level.and_then(|id| self.levels.get_mut(&id)) {
            previous.set_selected(false);
        }
        self.selected_level = selected;
        if let Some(id) = selected {
            self.last_level = Some(id);
            self.levels.entry(id).or_default().set_selected(true);
        }
    }

    pub(super) fn panel_at(&self, board: &Board, point: Point) -> Option<WindowId> {
        board.panel_at(point).or_else(|| {
            board
                .windows()
                .rev()
                .find(|panel| {
                    self.levels
                        .get(&panel.id)
                        .is_some_and(|editor| editor.hits_grid(panel, point, board.zoom))
                })
                .map(|panel| panel.id)
        })
    }

    pub(super) fn game_point(
        &self,
        workspace: &Workspace,
        id: WindowId,
        snapshot: &Snapshot,
        display: Display,
    ) -> Option<(u32, u32)> {
        let cursor = self.cursor?;
        let frame = snapshot.frame.as_ref()?;
        let size = frame.size;
        let fullscreen = self.fullscreen_game();
        let requested = workspace.game_display(id, display, fullscreen);
        if size != requested.render_size
            || frame.display.is_some_and(|display| display != requested)
        {
            return None;
        }
        if let Some(active) = fullscreen {
            if id != active
                || (self.fullscreen_exit_visible(display, Instant::now())
                    && fullscreen_exit_button(display.logical()).contains(cursor))
            {
                return None;
            }
            let physical = Point::new(cursor.x * display.dpi, cursor.y * display.dpi);
            return viewport(display.surface).pixel(physical, size);
        }
        if !viewport(display.logical()).contains(cursor)
            || self.target_menu.is_some()
            || self.header_menu.is_some()
            || self.menu_open
            || PanelMenu::new(display.logical()).button.contains(cursor)
        {
            return None;
        }
        let world = workspace.board.world_at(cursor);
        let panel = workspace.board.window(id)?;
        if workspace.board.panel_at(world) != Some(id)
            || (workspace.board.dock_group(id).is_none() && panel.bounds.grip().contains(world))
        {
            return None;
        }
        panel.game_body().pixel(world, size)
    }

    pub(super) fn dock_target(&self, board: &Board) -> Option<WindowId> {
        let Some(Gesture::Move {
            id,
            bounds,
            allow_dock: true,
            ..
        }) = self.gesture
        else {
            return None;
        };
        let window = board.window(id)?;
        if window.kind() != Panel::Timeline
            || (window.bounds.x - bounds.x).hypot(window.bounds.y - bounds.y) * board.zoom
                < PANEL_DRAG_THRESHOLD
        {
            return None;
        }
        board.dock_candidate(id)
    }

    pub(super) fn wait(&self, save_at: Option<Instant>, redraw_at: Option<Instant>) -> ControlFlow {
        let seek = self
            .pending_seek
            .and(self.last_seek)
            .map(|last| last + SEEK_INTERVAL);
        seek.into_iter()
            .chain(save_at)
            .chain(redraw_at)
            .min()
            .map_or(ControlFlow::Wait, ControlFlow::WaitUntil)
    }

    pub(super) fn cursor_icon(&self, workspace: &Workspace, display: Display) -> CursorIcon {
        if self.fullscreen.is_some() {
            return if self.fullscreen_exit_visible(display, Instant::now())
                && self
                    .cursor
                    .is_some_and(|point| fullscreen_exit_button(display.logical()).contains(point))
            {
                CursorIcon::Hand
            } else {
                CursorIcon::Default
            };
        }
        let edges = match self.gesture {
            Some(Gesture::Resize { edges, .. }) => Some(edges),
            Some(Gesture::Panel { id, .. }) => match self.panel_capture {
                Some((_, PanelCapture::Level)) => {
                    return self
                        .levels
                        .get(&id)
                        .and_then(level::Editor::active_cursor)
                        .unwrap_or(CursorIcon::Grabbing);
                }
                _ => return CursorIcon::Grabbing,
            },
            Some(_) => return CursorIcon::Grabbing,
            None => {
                let Some(point) = self.cursor else {
                    return CursorIcon::Default;
                };
                if let Some(layout) = self.reset_layout(&workspace.board, display) {
                    return if layout.confirm.contains(point) || layout.cancel.contains(point) {
                        CursorIcon::Hand
                    } else {
                        CursorIcon::Default
                    };
                }
                if let Some(menu) = self.header_menu {
                    return if !menu.pending && menu.bounds.contains(point) {
                        CursorIcon::Hand
                    } else {
                        CursorIcon::Default
                    };
                }
                if self.target_menu.is_some() {
                    return CursorIcon::Default;
                }
                if PanelMenu::new(display.logical())
                    .covers(self.menu_open)
                    .any(|bounds| bounds.contains(point))
                {
                    return CursorIcon::Hand;
                }
                let world = workspace.board.world_at(point);
                if workspace.board.port_at(world).is_some() {
                    return CursorIcon::Hand;
                }
                let Some(panel) = self
                    .panel_at(&workspace.board, world)
                    .and_then(|id| workspace.board.window(id))
                else {
                    return CursorIcon::Grab;
                };
                let has_picker = workspace.board.picker(panel.id).is_some();
                if (panel.owner.is_some() || has_picker) && panel.stack_drag_at(world) {
                    return CursorIcon::Grab;
                }
                if has_picker {
                    return CursorIcon::Hand;
                }
                if panel.kind() == Panel::Explorer
                    && let Some(cursor) = self
                        .explorers
                        .get(&panel.id)
                        .and_then(|explorer| explorer.cursor(panel, world))
                {
                    return cursor;
                }
                if panel.close_button().contains(world)
                    || panel
                        .target_button()
                        .is_some_and(|button| button.contains(world))
                    || panel.kind() == Panel::Timeline
                        && TimelineLayout::new(panel.bounds)
                            .reset_button()
                            .contains(world)
                        && panel.attached_game().is_some()
                {
                    return CursorIcon::Hand;
                }
                if panel.kind() == Panel::Game {
                    if let Some(game) = workspace.games.get(&panel.id) {
                        let header = GameHeader::new(panel.bounds);
                        if header.lifecycle_button.contains(world)
                            || header.hit_zoom(world)
                            || (header.fullscreen_button.contains(world)
                                && game.bridge.snapshot().connected)
                            || (header.hit_volume(world)
                                && game.volume(&game.bridge.snapshot()).is_some())
                        {
                            return CursorIcon::Hand;
                        }
                    } else {
                        let (new, open) = panel.project_buttons();
                        if new.contains(world) || open.contains(world) {
                            return CursorIcon::Hand;
                        }
                    }
                }
                if let Some(editor) = self.levels.get(&panel.id) {
                    return editor.cursor(panel, world, workspace.board.zoom);
                }
                if let Some(cursor) = self
                    .panel_controller(panel.kind())
                    .and_then(|ctrl| ctrl.cursor(panel.id, panel.bounds, world))
                {
                    return cursor;
                }
                let outer = workspace
                    .board
                    .dock_bounds(panel.id)
                    .unwrap_or(panel.bounds);
                let docked_to_blocked_game = workspace
                    .board
                    .dock_group(panel.id)
                    .is_some_and(|(game, _)| workspace.board.picker(game).is_some());
                let edges = (!docked_to_blocked_game)
                    .then(|| Edges::within(outer, workspace.board.zoom, world))
                    .flatten();
                if edges.is_none() && world.y < panel.bounds.y + TITLE_HEIGHT {
                    return CursorIcon::Grab;
                }
                edges
            }
        };
        edges.map_or(CursorIcon::Default, resize_cursor)
    }

    pub(super) fn frame(
        &mut self,
        workspace: &Workspace,
        display: Display,
    ) -> (FrameRequest, Option<Instant>) {
        let mut games = BTreeMap::new();
        let mut previews = BTreeMap::new();
        let mut redraw_at = None;
        let now = Instant::now();
        let fullscreen = self.fullscreen.as_ref().map(|mode| {
            if mode.hint_until > now {
                redraw_at = Some(mode.hint_until);
            }
            FullscreenChrome {
                game: mode.id,
                show_exit: self.fullscreen_exit_visible(display, now),
            }
        });
        for (&id, game) in &workspace.games {
            if fullscreen.is_some_and(|mode| mode.game != id) {
                continue;
            }
            let snapshot = game.bridge.snapshot();
            let progress = snapshot.frozen_since.map_or(0.0, |start| {
                (now.saturating_duration_since(start).as_secs_f32() / BLUR_DURATION.as_secs_f32())
                    .min(1.0)
            });
            if snapshot.frozen_since.is_some() && progress < 1.0 {
                redraw_at = redraw_at
                    .into_iter()
                    .chain(Some(now + ANIMATION_INTERVAL))
                    .min();
            }
            games.insert(
                id,
                GameChrome {
                    phase: snapshot.phase,
                    connected: snapshot.connected,
                    frame_size: snapshot.frame.as_ref().map(|frame| frame.size),
                    master_volume: game.volume(&snapshot),
                    timeline: snapshot.timeline(),
                    error: snapshot.error,
                },
            );
            if let Some(frame) = snapshot.frame {
                previews.insert(
                    id,
                    Preview {
                        frame,
                        blur: 1.0 - (1.0 - progress).powi(3),
                        arrival: snapshot.arrival,
                    },
                );
            }
        }
        let hovered = self.hovered_transport(&workspace.board);
        let target_drag = match (self.gesture, self.cursor) {
            (
                Some(Gesture::Target {
                    id,
                    since: Some(start),
                    ..
                }),
                Some(pointer),
            ) => {
                let hovered = self.target_at(&workspace.board, id, display);
                if hovered.is_some() {
                    redraw_at = redraw_at
                        .into_iter()
                        .chain(Some(now + ANIMATION_INTERVAL))
                        .min();
                }
                Some(target::Drag {
                    source: id,
                    pointer,
                    hovered,
                    phase: ((now.saturating_duration_since(start).as_millis() / 24) % 36) as u8,
                })
            }
            _ => None,
        };
        let cable_drag = match (self.gesture, self.cursor) {
            (
                Some(Gesture::Cable {
                    window,
                    port,
                    direction,
                    signal,
                }),
                Some(pointer),
            ) => {
                let hovered = workspace
                    .board
                    .port_at(workspace.board.world_at(pointer))
                    .filter(|hit| {
                        hit.window != window && hit.direction != direction && hit.signal == signal
                    })
                    .map(|hit| (PortEndpoint::new(hit.window, hit.port), hit.direction));
                Some(target::CableDrag {
                    anchor: PortEndpoint::new(window, port),
                    direction,
                    signal,
                    pointer,
                    hovered,
                })
            }
            _ => None,
        };
        self.audio.sync(&workspace.board);
        self.profiler.sync(&workspace.board);
        if self.audio.is_animating() {
            redraw_at = redraw_at
                .into_iter()
                .chain(Some(now + ANIMATION_INTERVAL))
                .min();
        }
        let audio = self.audio.chrome(&workspace.board);
        let chrome = Chrome {
            board: workspace.board.clone(),
            size: display.logical(),
            games,
            focus: self.focused,
            hovered,
            drag_ms: self.drag_ms,
            dock_target: self.dock_target(&workspace.board),
            menu_open: self.menu_open,
            target_menu: self.target_menu(workspace, display),
            header_menu: self.header_menu,
            notice: self
                .notice
                .as_ref()
                .filter(|(_, expires)| *expires > now)
                .map(|(message, expires)| {
                    redraw_at = Some(redraw_at.map_or(*expires, |at| at.min(*expires)));
                    message.clone()
                }),
            bookmark_popup: self
                .bookmark_layout(workspace, display)
                .zip(self.bookmark_popup.clone()),
            reset_prompt: self.reset_layout(&workspace.board, display),
            levels: self
                .levels
                .iter()
                .map(|(&id, editor)| (id, editor.view(self.picked_tile.as_ref())))
                .collect(),
            picked_tile: self.picked_tile.clone(),
            level_tilesets: self.assets.level_tilesets.clone(),
            assets: self.assets.panels.clone(),
            audio,
            explorers: self.explorers.clone(),
            active_explorer: self.active_explorer,
            fullscreen,
        };
        (
            FrameRequest {
                chrome,
                target_drag,
                cable_drag,
                surface: display.surface,
                previews,
                profile_clicks: self.profiler.take_clicks(),
            },
            redraw_at,
        )
    }
}

pub(super) fn resize_cursor(edges: Edges) -> CursorIcon {
    match edges {
        Edges { horizontal: 0, .. } => CursorIcon::NsResize,
        Edges { vertical: 0, .. } => CursorIcon::EwResize,
        Edges {
            horizontal,
            vertical,
        } if horizontal == vertical => CursorIcon::NwseResize,
        _ => CursorIcon::NeswResize,
    }
}

pub(super) fn dock_command(control: Transport, timeline: TimelineStatus) -> Option<TimelineCommand> {
    if timeline.detached_bookmark.is_some() {
        return match control {
            Transport::Back => Some(TimelineCommand::ReturnFromBookmark),
            Transport::TakeOver => Some(TimelineCommand::ResumeLive),
            Transport::Play | Transport::Next => None,
        };
    }
    match control {
        Transport::Back if timeline.cursor.is_some_and(|frame| frame.id > 0) => {
            Some(TimelineCommand::Rewind)
        }
        Transport::Play if timeline.tip.is_some() => Some(TimelineCommand::TogglePlayPause),
        Transport::Next if timeline.cursor != timeline.tip => Some(TimelineCommand::Forward),
        Transport::TakeOver
            if timeline.paused
                && !timeline.playing
                && timeline
                    .cursor
                    .zip(timeline.tip)
                    .is_some_and(|(cursor, tip)| cursor.id < tip.id) =>
        {
            Some(TimelineCommand::ResumeLive)
        }
        _ => None,
    }
}

