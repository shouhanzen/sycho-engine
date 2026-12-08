use std::time::Instant;

use engine::embedded::EditorEvent;
use engine::timeline::TimelineCommand;
use winit::event::{ElementState, MouseButton, MouseScrollDelta};

use super::super::board::{
    Board, Edges, GameHeader, Panel, PanelMenu, Point, TITLE_HEIGHT, TimelineLayout, Transport,
    WindowId, fullscreen_exit_button, viewport,
};
use super::super::connection::Snapshot;
use super::super::explorer::{self, Layout as ExplorerLayout, Mode as ExplorerMode};
use super::super::profiler::ProfileLayout;
use super::super::render::ProfileClick;
use super::super::workspace::{Display, Workspace};
use super::super::{art, bookmarks, level, target};
use super::{
    Gesture, Interaction, PANEL_DRAG_THRESHOLD, ResetPrompt, SEEK_INTERVAL, TargetDropdown,
    dock_command,
};

impl Interaction {
    pub(in super::super) fn pointer(&mut self, workspace: &mut Workspace, cursor: Option<Point>, display: Display) {
        let focus = self.focused.and_then(|id| {
            let game = workspace.games.get(&id)?;
            let snapshot = game.bridge.snapshot();
            let previous = self.game_point(workspace, id, &snapshot, display);
            Some((id, snapshot, previous))
        });
        self.cursor = cursor;
        let board = &mut workspace.board;
        match (self.gesture, cursor) {
            (Some(Gesture::Pan { origin, pan, .. }), Some(point)) => {
                board.pan = Point::new(pan.x + point.x - origin.x, pan.y + point.y - origin.y);
            }
            (
                Some(Gesture::PanAsset {
                    id, origin, pan, ..
                }),
                Some(point),
            ) => {
                if let Some(view) = self.assets.panels.get_mut(&id) {
                    let at = board.world_at(point);
                    view.camera.pan = Point::new(pan.x + at.x - origin.x, pan.y + at.y - origin.y);
                }
            }
            (
                Some(Gesture::Move {
                    id,
                    origin,
                    bounds,
                    undock,
                    ..
                }),
                Some(point),
            ) => {
                let at = board.world_at(point);
                let delta = Point::new(at.x - origin.x, at.y - origin.y);
                if undock {
                    if delta.x.hypot(delta.y) * board.zoom < PANEL_DRAG_THRESHOLD {
                        return;
                    }
                    board.undock(id);
                    board.raise(id);
                    self.gesture = Some(Gesture::Move {
                        id,
                        origin,
                        bounds,
                        undock: false,
                        allow_dock: false,
                    });
                }
                board.set_bounds(id, bounds.translated(delta));
            }
            (
                Some(Gesture::Resize {
                    id,
                    origin,
                    bounds,
                    edges,
                }),
                Some(point),
            ) => {
                if let Some(window) = board.window(id) {
                    let at = board.world_at(point);
                    board.set_bounds(
                        id,
                        edges.resize(
                            window.kind(),
                            bounds,
                            Point::new(at.x - origin.x, at.y - origin.y),
                            display.dpi,
                        ),
                    );
                }
            }
            (Some(Gesture::Zoom(id)), Some(point)) => {
                if let Some(window) = board.window(id) {
                    board.set_game_zoom(
                        id,
                        GameHeader::new(window.bounds).zoom_at(board.world_at(point).x),
                    );
                }
            }
            (Some(Gesture::Volume(id)), Some(point)) => {
                if let (Some(window), Some(game)) = (board.window(id), workspace.games.get_mut(&id))
                {
                    let percent = GameHeader::new(window.bounds).volume_at(board.world_at(point).x);
                    if game.pending_volume.is_none_or(|(_, old)| old != percent) {
                        game.set_volume(percent, false);
                    }
                }
            }
            (
                Some(Gesture::Target {
                    id,
                    start,
                    since: None,
                }),
                Some(point),
            ) if (point.x - start.x).hypot(point.y - start.y) >= PANEL_DRAG_THRESHOLD => {
                self.gesture = Some(Gesture::Target {
                    id,
                    start,
                    since: Some(Instant::now()),
                });
            }
            (Some(Gesture::PaintLevel(id)), point) => {
                if let Some(panel) = board.window(id)
                    && let Some(editor) = self.levels.get_mut(&id)
                {
                    let layout = editor.layout(panel);
                    let cell = point
                        .map(|point| board.world_at(point))
                        .filter(|point| board.panel_at(*point).is_none())
                        .and_then(|point| layout.cell_at(point));
                    editor.paint_to(cell, self.picked_tile.as_ref(), |candidate| {
                        let tile = layout.row(candidate.x, candidate.y, candidate.x + 1);
                        let center = Point::new(tile.x + tile.w / 2.0, tile.y + tile.h / 2.0);
                        Some(candidate) == cell || board.panel_at(center).is_none()
                    });
                }
            }
            (
                Some(Gesture::ResizeLevel {
                    id,
                    origin,
                    size,
                    edges,
                }),
                Some(point),
            ) => {
                let at = board.world_at(point);
                let delta = Point::new(at.x - origin.x, at.y - origin.y);
                if let Some(editor) = self.levels.get_mut(&id) {
                    editor.resize_to(level::snapped_size(size, edges, delta));
                    self.sync_assets(workspace);
                }
            }
            (Some(Gesture::Scrub { timeline, game }), _) => {
                self.seek_cursor(workspace, timeline, game)
            }
            (None, _) => {
                if let Some((id, snapshot, previous)) = focus {
                    let position = self.game_point(workspace, id, &snapshot, display);
                    if position.is_some() || previous.is_some() || !self.preview_buttons.is_empty()
                    {
                        let size = workspace
                            .game_display(id, display, self.fullscreen_game())
                            .render_size;
                        workspace.games[&id].bridge.send(EditorEvent::Pointer(
                            position.or(Some((size.width, size.height))),
                        ));
                    }
                }
            }
            _ => {}
        }
    }

    fn seek_cursor(&mut self, workspace: &Workspace, timeline: WindowId, game: WindowId) {
        if let (Some(point), Some(window), Some(snapshot)) = (
            self.cursor,
            workspace.board.window(timeline),
            workspace
                .games
                .get(&game)
                .map(|game| game.bridge.snapshot()),
        ) && let Some(tip) = snapshot.timeline().tip
        {
            let track = TimelineLayout::new(window.bounds).track;
            let x = workspace.board.world_at(point).x;
            let fraction = ((x - track.x) / track.w).clamp(0.0, 1.0);
            let at = (tip.at_ms as f64 * fraction).round() as u64;
            self.drag_ms = Some((timeline, at));
            self.pending_seek = Some((game, if x >= track.right() { u64::MAX } else { at }));
        }
    }

    pub(in super::super) fn flush_seek(&mut self, workspace: &Workspace, force: bool) {
        if (force
            || self
                .last_seek
                .is_none_or(|last| last.elapsed() >= SEEK_INTERVAL))
            && let Some((id, at)) = self.pending_seek.take()
            && let Some(game) = workspace.games.get(&id)
        {
            game.bridge
                .send(EditorEvent::Timeline(TimelineCommand::Seek(at)));
            self.last_seek = Some(Instant::now());
        }
    }

    pub(in super::super) fn end_gesture(&mut self, workspace: &mut Workspace, display: Display, commit: bool) {
        let target = if commit {
            self.dock_target(&workspace.board)
        } else {
            None
        };
        match self.gesture.take() {
            Some(Gesture::Target { id, since, .. }) => {
                if commit {
                    if since.is_some() {
                        if let Some(game) = self.target_at(&workspace.board, display) {
                            workspace.board.attach_target(id, Some(game));
                        }
                    } else if let Some(point) = self.cursor
                        && viewport(display.logical()).contains(point)
                        && workspace
                            .board
                            .window(id)
                            .and_then(|window| window.target_button())
                            .is_some_and(|bounds| bounds.contains(workspace.board.world_at(point)))
                    {
                        self.target_menu = Some(TargetDropdown { id, offset: 0 });
                    }
                }
            }
            Some(Gesture::PaintLevel(id) | Gesture::ResizeLevel { id, .. }) => {
                if let Some(editor) = self.levels.get_mut(&id) {
                    if commit
                        && let Some(target) = workspace
                            .board
                            .window(id)
                            .and_then(|panel| panel.attached_game())
                        && let Some(game) = workspace.games.get(&target)
                    {
                        if editor.save(target, &game.project, self.picked_tile.as_ref()) {
                            let level = editor.level_id().map(str::to_owned);
                            for runtime in workspace
                                .games
                                .values()
                                .filter(|runtime| runtime.project == game.project)
                            {
                                runtime.bridge.send(EditorEvent::ReloadTiles);
                            }
                            if let Some(level) = level {
                                for (&other, editor) in &mut self.levels {
                                    if other != id {
                                        editor.reload_shared(&game.project, &level);
                                    }
                                }
                            }
                        }
                    } else {
                        editor.cancel();
                    }
                }
                self.sync_assets(workspace);
            }
            Some(Gesture::Scrub { .. }) => {
                self.flush_seek(workspace, true);
                self.drag_ms = None;
            }
            Some(Gesture::Volume(id)) => {
                if let Some(game) = workspace.games.get_mut(&id)
                    && let Some((_, percent)) = game.pending_volume
                {
                    game.set_volume(percent, true);
                }
            }
            Some(Gesture::Move { id, .. }) => {
                if let Some(target) = target {
                    workspace.board.dock(id, target);
                }
            }
            _ => {}
        }
    }

    pub(in super::super) fn mouse(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        button: MouseButton,
        state: ElementState,
        window_focused: bool,
    ) {
        if state == ElementState::Released {
            if self
                .gesture
                .is_some_and(|gesture| gesture.button() == button)
            {
                self.end_gesture(workspace, display, true);
            }
            if self.preview_buttons.contains(&button) {
                self.preview_buttons.retain(|held| *held != button);
                if let Some(game) = self.focused.and_then(|id| workspace.games.get(&id)) {
                    game.bridge.send(EditorEvent::Button(button, state));
                }
            }
            return;
        }
        if self.gesture.is_some() {
            return;
        }
        let Some(point) = self.cursor else { return };
        if let Some(id) = self.fullscreen_game() {
            if button == MouseButton::Left
                && self.fullscreen_exit_visible(display, Instant::now())
                && fullscreen_exit_button(display.logical()).contains(point)
            {
                self.leave_fullscreen(workspace, window_focused);
            } else if let Some(game) = workspace.games.get(&id) {
                let snapshot = game.bridge.snapshot();
                if snapshot.connected {
                    self.send_game_press(workspace, id, &snapshot, display, button);
                }
            }
            return;
        }
        if self.reset_prompt.is_some() {
            if button == MouseButton::Left {
                if self
                    .reset_layout(&workspace.board, display)
                    .is_some_and(|layout| layout.confirm.contains(point))
                {
                    self.confirm_reset(workspace, window_focused);
                } else {
                    self.reset_prompt = None;
                }
            }
            return;
        }
        if self.bookmark_popup.is_some() {
            if button == MouseButton::Left {
                self.bookmark_click(workspace, display, point);
            }
            return;
        }
        if self.target_menu.is_some() {
            if button == MouseButton::Left {
                self.select_target_from_menu(workspace, display, point);
            }
            return;
        }
        if let Some(menu) = self.header_menu.take() {
            if button == MouseButton::Left && !menu.pending && menu.bounds.contains(point) {
                self.duplicate_panel(workspace, menu.source, display);
            }
            return;
        }
        self.notice = None;
        let menu = PanelMenu::new(display.logical());
        if button == MouseButton::Left && menu.button.contains(point) {
            self.focus(workspace, None, window_focused);
            self.active_explorer = None;
            self.menu_open = !self.menu_open;
            return;
        }
        if self.menu_open {
            if button == MouseButton::Left
                && let Some(kind) = menu.panel_at(point)
            {
                let id = workspace.board.add(kind, viewport(display.logical()));
                if kind == Panel::Explorer {
                    self.start_explorer(workspace, id, ExplorerMode::Browse, explorer::games());
                    self.active_explorer = Some(id);
                }
                self.select_level((kind == Panel::LevelEditor).then_some(id));
            }
            self.menu_open = false;
            return;
        }

        let world = workspace.board.world_at(point);
        let panel = self.panel_at(&workspace.board, world);
        if (button == MouseButton::Right || button == MouseButton::Left && self.modifiers.ctrl())
            && let Some(id) = panel
            && let Some(window) = workspace.board.window(id)
            && window.chrome_bounds().contains(world)
            && world.y < window.bounds.y + TITLE_HEIGHT
            && workspace.board.picker(id).is_none()
        {
            self.focus(workspace, None, window_focused);
            let mut menu = target::HeaderMenu::new(id, point, display.logical());
            menu.pending = self.duplicating.contains(&id);
            self.header_menu = Some(menu);
            return;
        }

        if button == MouseButton::Left
            && let Some(id) = panel
            && let Some(game) = workspace.games.get(&id)
            && let Some(window) = workspace.board.window(id)
            && GameHeader::new(window.bounds)
                .fullscreen_button
                .contains(world)
        {
            if game.bridge.snapshot().connected {
                self.enter_fullscreen(workspace, id, window_focused);
            }
            return;
        }
        let was_level_selected = panel.is_some() && panel == self.selected_level;
        if button == MouseButton::Left {
            let selected = panel.filter(|&id| {
                workspace
                    .board
                    .window(id)
                    .is_some_and(|window| window.kind() == Panel::LevelEditor)
            });
            self.select_level(selected);
        }
        if button == MouseButton::Middle
            && let Some(id) = panel
            && let Some(window) = workspace.board.window(id)
            && workspace.board.picker(id).is_none()
            && let Some(view) = self.assets.panels.get(&id)
            && view.image.is_some()
            && art::Layout::new(window.bounds).image.contains(world)
        {
            self.gesture = Some(Gesture::PanAsset {
                id,
                button,
                origin: world,
                pan: view.camera.pan,
            });
            return;
        }
        if button == MouseButton::Middle || (panel.is_none() && button == MouseButton::Left) {
            self.focus(workspace, None, window_focused);
            if button == MouseButton::Left {
                self.active_explorer = None;
            }
            self.gesture = Some(Gesture::Pan {
                button,
                origin: point,
                pan: workspace.board.pan,
            });
            return;
        }
        let Some(id) = panel else { return };
        let panel = workspace.board.window(id).unwrap().clone();
        let picker = workspace.board.picker(id);
        if let Some(owner) = panel.owner.or(picker.map(|_| id)) {
            if button == MouseButton::Left {
                workspace.board.raise(owner);
                self.focus(workspace, None, window_focused);
                self.active_explorer = Some(picker.unwrap_or(id));
                if panel.stack_drag_at(world) {
                    self.gesture = Some(Gesture::Move {
                        id: owner,
                        origin: world,
                        bounds: workspace.board.window(owner).unwrap().bounds,
                        undock: false,
                        allow_dock: false,
                    });
                } else if panel.owner.is_some() {
                    if panel.close_button().contains(world) {
                        self.close_explorer(workspace, id);
                    } else {
                        self.explorer_click(workspace, id, panel.bounds, display, world);
                    }
                }
            }
            return;
        }
        if panel.kind() == Panel::Explorer {
            if button == MouseButton::Left {
                workspace.board.raise(id);
                self.focus(workspace, None, window_focused);
                self.active_explorer = Some(id);
                if panel.close_button().contains(world) {
                    self.close_explorer(workspace, id);
                    return;
                }
                if world.y >= panel.bounds.y + TITLE_HEIGHT
                    && Edges::within(panel.bounds, workspace.board.zoom, world).is_none()
                {
                    self.explorer_click(workspace, id, panel.bounds, display, world);
                    return;
                }
            } else {
                return;
            }
        } else {
            self.active_explorer = None;
        }
        if button == MouseButton::Left {
            workspace.board.raise(id);
            if panel.close_button().contains(world) {
                self.focus(workspace, None, window_focused);
                if self.selected_level == Some(id) {
                    self.select_level(None);
                }
                workspace.close(id);
                return;
            }
            if panel
                .target_button()
                .is_some_and(|button| button.contains(world))
            {
                self.focus(workspace, None, window_focused);
                self.gesture = Some(Gesture::Target {
                    id,
                    start: point,
                    since: None,
                });
                return;
            }
            if panel.kind() == Panel::Timeline
                && TimelineLayout::new(panel.bounds)
                    .reset_button()
                    .contains(world)
                && let Some(game) = panel.attached_game()
                && let Some(runtime) = workspace.games.get(&game)
            {
                let snapshot = runtime.bridge.snapshot();
                if snapshot.connected && snapshot.timeline().tip.is_some() {
                    self.focus(workspace, None, window_focused);
                    self.reset_prompt = Some(ResetPrompt { timeline: id, game });
                }
                return;
            }
            if panel.kind() == Panel::Game {
                if let Some(game) = workspace.games.get(&id) {
                    let header = GameHeader::new(panel.bounds);
                    if header.lifecycle_button.contains(world) {
                        let bridge = game.bridge.clone();
                        self.focus(workspace, None, window_focused);
                        bridge.toggle_lifecycle();
                        return;
                    }
                    if header.hit_zoom(world) {
                        workspace.board.set_game_zoom(id, header.zoom_at(world.x));
                        self.gesture = Some(Gesture::Zoom(id));
                        return;
                    }
                    if header.hit_volume(world) && game.volume(&game.bridge.snapshot()).is_some() {
                        workspace
                            .games
                            .get_mut(&id)
                            .unwrap()
                            .set_volume(header.volume_at(world.x), false);
                        self.gesture = Some(Gesture::Volume(id));
                        return;
                    }
                } else {
                    let (new, open) = panel.project_buttons();
                    if new.contains(world) || open.contains(world) {
                        self.focus(workspace, None, window_focused);
                        let mode = if new.contains(world) {
                            ExplorerMode::Create
                        } else {
                            ExplorerMode::Open
                        };
                        if let Some(picker) = workspace.board.open_picker(id) {
                            let directory = workspace
                                .board
                                .recent_projects()
                                .first()
                                .cloned()
                                .unwrap_or_else(explorer::games);
                            self.start_explorer(workspace, picker, mode, directory);
                            self.active_explorer = Some(picker);
                        }
                        return;
                    }
                }
            }
            if panel.kind() == Panel::LevelEditor {
                self.focus(workspace, None, window_focused);
                let editor = self.levels.entry(id).or_default();
                let layout = editor.layout(&panel);
                if editor.size().is_some() && layout.paint.contains(world) {
                    editor.select_brush(level::Brush::Paint);
                    self.picked_tile = None;
                    self.sync_assets(workspace);
                } else if editor.size().is_some() && layout.erase.contains(world) {
                    editor.select_brush(level::Brush::Erase);
                } else if layout.toolbar.contains(world) {
                    self.gesture = Some(Gesture::Move {
                        id,
                        origin: world,
                        bounds: panel.bounds,
                        undock: false,
                        allow_dock: false,
                    });
                } else if was_level_selected {
                    if let Some(edges) = layout.resize_edges(world, workspace.board.zoom)
                        && let Some(size) = editor.size()
                    {
                        self.gesture = Some(Gesture::ResizeLevel {
                            id,
                            origin: world,
                            size,
                            edges,
                        });
                    } else if let Some(cell) = layout.cell_at(world) {
                        editor.paint_to(Some(cell), self.picked_tile.as_ref(), |_| true);
                        self.gesture = Some(Gesture::PaintLevel(id));
                    }
                }
                return;
            }
            let dock = workspace.board.dock_group(id);
            let outer = workspace.board.dock_bounds(id).unwrap_or(panel.bounds);
            let resize_id = dock.map_or(id, |(game, _)| game);
            if let Some(edges) = Edges::within(outer, workspace.board.zoom, world)
                && workspace.board.picker(resize_id).is_none()
            {
                self.focus(workspace, None, window_focused);
                self.gesture = Some(Gesture::Resize {
                    id: resize_id,
                    origin: world,
                    bounds: workspace.board.window(resize_id).unwrap().bounds,
                    edges,
                });
                return;
            }
            if world.y < panel.bounds.y + TITLE_HEIGHT {
                self.focus(workspace, None, window_focused);
                if panel.kind() == Panel::Profiler
                    && ProfileLayout::new(panel.bounds).live.contains(world)
                {
                    self.profile_clicks.insert(
                        id,
                        ProfileClick {
                            game: panel.attached_game(),
                            bounds: panel.bounds,
                            point: world,
                        },
                    );
                    return;
                }
                self.gesture = Some(Gesture::Move {
                    id,
                    origin: world,
                    bounds: panel.bounds,
                    undock: dock.is_some_and(|(_, timeline)| timeline == id),
                    allow_dock: dock.is_none(),
                });
                return;
            }
        }

        if self.assets.panels.contains_key(&id) {
            if button == MouseButton::Left {
                self.focus(workspace, None, window_focused);
                self.asset_click(workspace, display, &panel, world);
            }
            return;
        }

        if panel.kind() == Panel::LevelEditor {
            return;
        }

        if let Some(snapshot) = workspace.games.get(&id).map(|game| game.bridge.snapshot())
            && snapshot.connected
        {
            self.focus(workspace, Some(id), window_focused);
            self.send_game_press(workspace, id, &snapshot, display, button);
        } else if button == MouseButton::Left {
            let mut focus = None;
            if panel.kind() == Panel::Profiler {
                self.profile_clicks.insert(
                    id,
                    ProfileClick {
                        game: panel.attached_game(),
                        bounds: panel.bounds,
                        point: world,
                    },
                );
            } else if let Some(game) = panel.attached_game()
                && let Some(runtime) = workspace.games.get(&game)
            {
                let snapshot = runtime.bridge.snapshot();
                let layout = TimelineLayout::new(panel.bounds);
                let timeline = snapshot.timeline();
                if layout.bookmark_button().contains(world) {
                    self.bookmark_popup = Some(bookmarks::Popup::new(id, game));
                    self.sync_bookmarks(workspace);
                } else if snapshot.connected
                    && let Some(command) = layout
                        .hit_button(world)
                        .and_then(|control| dock_command(control, timeline))
                {
                    if command == TimelineCommand::ResumeLive
                        || command == TimelineCommand::TogglePlayPause
                            && timeline.play_resumes_live()
                    {
                        focus = Some(game);
                    }
                    runtime.bridge.send(EditorEvent::Timeline(command));
                } else if snapshot.connected && layout.hit_track(world) && timeline.tip.is_some() {
                    self.gesture = Some(Gesture::Scrub { timeline: id, game });
                    self.seek_cursor(workspace, id, game);
                    self.flush_seek(workspace, true);
                }
            }
            self.focus(workspace, focus, window_focused);
        }
    }

    fn send_game_press(
        &mut self,
        workspace: &Workspace,
        id: WindowId,
        snapshot: &Snapshot,
        display: Display,
        button: MouseButton,
    ) {
        if let Some(position) = self.game_point(workspace, id, snapshot, display) {
            let bridge = &workspace.games[&id].bridge;
            bridge.send(EditorEvent::Pointer(Some(position)));
            bridge.send(EditorEvent::Button(button, ElementState::Pressed));
            self.preview_buttons.push(button);
        }
    }

    pub(super) fn scroll_targets(&mut self, workspace: &Workspace, display: Display, amount: f32) {
        if amount != 0.0
            && let Some(menu) = self.target_menu(workspace, display)
            && let Some(dropdown) = self.target_menu.as_mut()
        {
            let step = if amount > 0.0 { -1 } else { 1 };
            dropdown.offset = menu
                .offset
                .saturating_add_signed(step)
                .min(menu.max_offset());
        }
    }

    pub(in super::super) fn wheel(&mut self, workspace: &mut Workspace, display: Display, delta: MouseScrollDelta) {
        if self.gesture.is_some() || self.reset_prompt.is_some() {
            return;
        }
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x, y),
            MouseScrollDelta::PixelDelta(value) => {
                let logical = value.to_logical::<f32>(display.dpi);
                (logical.x / 100.0, logical.y / 100.0)
            }
        };
        if let Some(id) = self.fullscreen_game() {
            if let Some(game) = workspace.games.get(&id)
                && self
                    .game_point(workspace, id, &game.bridge.snapshot(), display)
                    .is_some()
            {
                game.bridge.send(EditorEvent::Scroll(x, y));
            }
            return;
        }
        if self.bookmark_popup.is_some() {
            if y != 0.0 {
                self.scroll_bookmarks(workspace, display, if y > 0.0 { -1 } else { 1 });
            }
            return;
        }
        if self.target_menu.is_some() {
            self.scroll_targets(workspace, display, y);
            return;
        }
        if self.menu_open || self.header_menu.is_some() {
            return;
        }
        if !self.modifiers.logo()
            && !self.modifiers.ctrl()
            && let Some(point) = self.cursor.map(|point| workspace.board.world_at(point))
            && let Some(window) = workspace
                .board
                .panel_at(point)
                .and_then(|id| workspace.board.window(id))
            && workspace.board.picker(window.id).is_none()
            && let Some(view) = self.assets.panels.get_mut(&window.id)
        {
            let layout = art::Layout::new(window.bounds);
            if layout.image.contains(point) && view.image.is_some() {
                view.camera.zoom_at(layout.image, point, y);
            }
            return;
        }
        if !self.modifiers.logo()
            && !self.modifiers.ctrl()
            && let Some(point) = self.cursor
            && let Some(panel) = workspace
                .board
                .panel_at(workspace.board.world_at(point))
                .and_then(|id| workspace.board.window(id))
            && let Some(explorer) = self.explorers.get_mut(&panel.id)
        {
            let amount = match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                MouseScrollDelta::PixelDelta(value) => {
                    value.to_logical::<f32>(display.dpi).y / 25.0
                }
            };
            explorer.scroll(amount, ExplorerLayout::new(panel.bounds).visible());
            return;
        }
        if !self.modifiers.logo()
            && !self.modifiers.ctrl()
            && let Some(id) = self.focused
            && let Some(game) = workspace.games.get(&id)
            && self
                .game_point(workspace, id, &game.bridge.snapshot(), display)
                .is_some()
        {
            game.bridge.send(EditorEvent::Scroll(x, y));
        } else if let Some(point) = self.cursor {
            workspace
                .board
                .zoom_at(point, (f64::from(y) * 0.16).clamp(-0.9, 0.9).exp());
        }
    }

    pub(in super::super) fn hovered_transport(&self, board: &Board) -> Option<(WindowId, Transport)> {
        if self.target_menu.is_some()
            || self.bookmark_popup.is_some()
            || self.reset_prompt.is_some()
            || self.menu_open
        {
            return None;
        }
        let world = board.world_at(self.cursor?);
        let panel = board.window(board.panel_at(world)?)?;
        if panel.kind() != Panel::Timeline {
            return None;
        }
        TimelineLayout::new(panel.bounds)
            .hit_button(world)
            .map(|control| (panel.id, control))
    }

}
