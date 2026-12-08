use std::time::Instant;

use engine::embedded::EditorEvent;
use engine::timeline::TimelineCommand;
use winit::event::{ElementState, MouseButton, MouseScrollDelta};

use super::super::board::{
    Board, Edges, GameHeader, Panel, PanelMenu, PanelWindow, Point, PortEndpoint, TITLE_HEIGHT,
    TimelineLayout, Transport, WindowId, fullscreen_exit_button, viewport,
};
use super::super::connection::Snapshot;
use super::super::explorer::{self, Layout as ExplorerLayout, Mode as ExplorerMode};
use super::super::panel::{PanelActionCtx, PortDirection};
use super::super::profiler::ProfileLayout;
use super::super::workspace::{Display, Workspace};
use super::super::{bookmarks, level, target};
use super::{
    Gesture, Interaction, PANEL_DRAG_THRESHOLD, PanelCapture, ResetPrompt, SEEK_INTERVAL,
    TargetDropdown, dock_command,
};

impl Interaction {
    pub(in super::super) fn pointer(
        &mut self,
        workspace: &mut Workspace,
        cursor: Option<Point>,
        display: Display,
    ) {
        let focus = self.focused.and_then(|id| {
            let game = workspace.games.get(&id)?;
            let snapshot = game.bridge.snapshot();
            let previous = self.game_point(workspace, id, &snapshot, display);
            Some((id, snapshot, previous))
        });
        self.cursor = cursor;
        match (self.gesture, cursor) {
            (Some(Gesture::Pan { origin, pan, .. }), Some(point)) => {
                workspace.board.pan =
                    Point::new(pan.x + point.x - origin.x, pan.y + point.y - origin.y);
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
                let board = &mut workspace.board;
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
                let board = &mut workspace.board;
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
            (Some(Gesture::Panel { id, .. }), point) => {
                self.panel_pointer_move(workspace, id, point);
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

    fn panel_pointer_move(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        cursor: Option<Point>,
    ) {
        let Some((captured_id, capture)) = self.panel_capture else {
            return;
        };
        if captured_id != id {
            return;
        }
        let board = &mut workspace.board;
        match (capture, cursor) {
            (PanelCapture::Delegated, Some(point)) => {
                if let Some(kind) = board.window(id).map(|w| w.kind()) {
                    let world = board.world_at(point);
                    if let Some(ctrl) = self.panel_controller_mut(kind) {
                        ctrl.on_pointer_move(id, board, world);
                    }
                }
            }
            (PanelCapture::GameZoom, Some(point)) => {
                if let Some(window) = board.window(id) {
                    board.set_game_zoom(
                        id,
                        GameHeader::new(window.bounds).zoom_at(board.world_at(point).x),
                    );
                }
            }
            (PanelCapture::GameVolume, Some(point)) => {
                if let (Some(window), Some(game)) =
                    (board.window(id), workspace.games.get_mut(&id))
                {
                    let percent = GameHeader::new(window.bounds).volume_at(board.world_at(point).x);
                    if game.pending_volume.is_none_or(|(_, old)| old != percent) {
                        game.set_volume(percent, false);
                    }
                }
            }
            (PanelCapture::TimelineScrub { game }, _) => {
                self.seek_cursor(workspace, id, game);
            }
            (PanelCapture::Level, point) => {
                let mut resized = false;
                if let Some(panel) = board.window(id)
                    && let Some(editor) = self.levels.get_mut(&id)
                {
                    resized = editor.drag_move(board, panel, point, self.picked_tile.as_ref());
                }
                if resized {
                    self.sync_assets(workspace);
                }
            }
            _ => {}
        }
    }

    fn panel_pointer_up(&mut self, workspace: &mut Workspace, id: WindowId, commit: bool) {
        let Some((captured_id, capture)) = self.panel_capture.take() else {
            return;
        };
        if captured_id != id {
            return;
        }
        match capture {
            PanelCapture::Delegated => {
                if let Some(kind) = workspace.board.window(id).map(|w| w.kind())
                    && let Some(ctrl) = self.panel_controller_mut(kind)
                {
                    ctrl.on_pointer_up(id, commit);
                }
            }
            PanelCapture::Level => {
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
            PanelCapture::TimelineScrub { .. } => {
                self.flush_seek(workspace, true);
                self.drag_ms = None;
            }
            PanelCapture::GameVolume => {
                if let Some(game) = workspace.games.get_mut(&id)
                    && let Some((_, percent)) = game.pending_volume
                {
                    game.set_volume(percent, true);
                }
            }
            PanelCapture::GameZoom => {}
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

    pub(in super::super) fn end_gesture(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        commit: bool,
    ) {
        let target = if commit {
            self.dock_target(&workspace.board)
        } else {
            None
        };
        match self.gesture.take() {
            Some(Gesture::Target { id, since, .. }) => {
                if commit {
                    if since.is_some() {
                        if let Some(target) = self.target_at(&workspace.board, id, display) {
                            workspace.board.attach_target(id, Some(target));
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
            Some(Gesture::Cable {
                window,
                port,
                direction,
                ..
            }) => {
                if commit
                    && let Some(point) = self.cursor
                    && viewport(display.logical()).contains(point)
                    && let Some(hit) = workspace.board.port_at(workspace.board.world_at(point))
                {
                    workspace.board.connect_cable(
                        PortEndpoint::new(window, port),
                        direction,
                        PortEndpoint::new(hit.window, hit.port),
                        hit.direction,
                    );
                }
            }
            Some(Gesture::Panel { id, .. }) => self.panel_pointer_up(workspace, id, commit),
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

        // Stage 1: Fullscreen, modal popups, panel add menu, and board panning.
        if self.handle_overlays(workspace, display, button, point, window_focused) {
            return;
        }

        let world = workspace.board.world_at(point);

        // Stage 1.5: Graph Node I/O nubs (checked before panel borders/resize so nubs are always easy to grab).
        if let Some(port_hit) = workspace.board.port_at(world) {
            let endpoint = PortEndpoint::new(port_hit.window, port_hit.port);
            if button == MouseButton::Right {
                workspace
                    .board
                    .disconnect_port(&endpoint, port_hit.direction);
                return;
            }
            if button == MouseButton::Left {
                self.focus(workspace, None, window_focused);
                self.active_explorer = None;
                // Clicking an already-wired input nub unplugs its cable so you can reroute or drop it.
                if port_hit.direction == PortDirection::Input {
                    let removed = workspace
                        .board
                        .disconnect_port(&endpoint, PortDirection::Input);
                    if let Some(last) = removed.last()
                        && let Some(from_def) = workspace
                            .board
                            .window(last.from.window)
                            .and_then(|w| w.port_def(PortDirection::Output, &last.from.port))
                    {
                        self.gesture = Some(Gesture::Cable {
                            window: last.from.window,
                            port: from_def.id,
                            direction: PortDirection::Output,
                            signal: from_def.signal,
                        });
                        return;
                    }
                }
                self.gesture = Some(Gesture::Cable {
                    window: port_hit.window,
                    port: port_hit.port,
                    direction: port_hit.direction,
                    signal: port_hit.signal,
                });
                return;
            }
        }

        let hit = self.panel_at(&workspace.board, world);
        let was_level_selected = hit.is_some() && hit == self.selected_level;
        if button == MouseButton::Left {
            let selected = hit.filter(|&id| {
                workspace
                    .board
                    .window(id)
                    .is_some_and(|window| window.kind() == Panel::LevelEditor)
            });
            self.select_level(selected);
        }

        // Middle-click delegates to EditorPanel if it captures (e.g. asset image pan), otherwise pans the board.
        if button == MouseButton::Middle
            && let Some(id) = hit
            && workspace.board.picker(id).is_none()
            && let Some(panel) = workspace.board.window(id).cloned()
            && self.panel_controller(panel.kind()).is_some()
            && self.dispatch_editor_panel(workspace, &panel, world, display, button)
        {
            return;
        }
        if button == MouseButton::Middle || (hit.is_none() && button == MouseButton::Left) {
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

        let Some(id) = hit else { return };
        let panel = workspace.board.window(id).unwrap().clone();

        // Stage 2: Generic window chrome (always runs before any panel body).
        if self.handle_window_chrome(
            workspace,
            &panel,
            point,
            world,
            display,
            button,
            window_focused,
            was_level_selected,
        ) {
            return;
        }

        // Stage 3: Panel body dispatch (guaranteed below title bar and outside resize edges).
        self.handle_panel_body(workspace, &panel, world, display, button, window_focused);
    }

    fn handle_overlays(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        button: MouseButton,
        point: Point,
        window_focused: bool,
    ) -> bool {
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
            return true;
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
            return true;
        }
        if self.bookmark_popup.is_some() {
            if button == MouseButton::Left {
                self.bookmark_click(workspace, display, point);
            }
            return true;
        }
        if self.target_menu.is_some() {
            if button == MouseButton::Left {
                self.select_target_from_menu(workspace, display, point);
            }
            return true;
        }
        if let Some(menu) = self.header_menu.take() {
            if button == MouseButton::Left && !menu.pending && menu.bounds.contains(point) {
                self.duplicate_panel(workspace, menu.source, display);
            }
            return true;
        }
        self.notice = None;
        let menu = PanelMenu::new(display.logical());
        if button == MouseButton::Left && menu.button.contains(point) {
            self.focus(workspace, None, window_focused);
            self.active_explorer = None;
            self.menu_open = !self.menu_open;
            return true;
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
            return true;
        }
        false
    }

    /// Stage 2: Generic Board Shell chrome — header context menu, owned pickers, close button,
    /// typed Port/Attach button, panel header widgets, edge resize, and title-bar dragging.
    #[allow(clippy::too_many_arguments)]
    fn handle_window_chrome(
        &mut self,
        workspace: &mut Workspace,
        panel: &PanelWindow,
        point: Point,
        world: Point,
        display: Display,
        button: MouseButton,
        window_focused: bool,
        was_level_selected: bool,
    ) -> bool {
        let id = panel.id;

        // Right-click or Ctrl+click on any window header opens the duplicate context menu.
        if (button == MouseButton::Right || button == MouseButton::Left && self.modifiers.ctrl())
            && panel.chrome_bounds().contains(world)
            && world.y < panel.bounds.y + TITLE_HEIGHT
            && workspace.board.picker(id).is_none()
        {
            self.focus(workspace, None, window_focused);
            let mut menu = target::HeaderMenu::new(id, point, display.logical());
            menu.pending = self.duplicating.contains(&id);
            self.header_menu = Some(menu);
            return true;
        }

        // Owned child picker stack moves together with its owner and blocks owner body clicks.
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
            return true;
        }

        if panel.kind() != Panel::Explorer {
            self.active_explorer = None;
        }
        if button != MouseButton::Left {
            return false;
        }

        workspace.board.raise(id);

        // Close button (generic across all windows).
        if panel.close_button().contains(world) {
            self.focus(workspace, None, window_focused);
            if panel.kind() == Panel::Explorer {
                self.close_explorer(workspace, id);
            } else {
                if self.selected_level == Some(id) {
                    self.select_level(None);
                }
                workspace.close(id);
            }
            return true;
        }

        // Generic typed Port / Attach button.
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
            return true;
        }

        // Panel-specific header controls (live inside the title bar).
        if panel.kind() == Panel::Game
            && let Some(game) = workspace.games.get(&id)
        {
            let header = GameHeader::new(panel.bounds);
            if header.fullscreen_button.contains(world) {
                if game.bridge.snapshot().connected {
                    self.enter_fullscreen(workspace, id, window_focused);
                }
                return true;
            }
            if header.lifecycle_button.contains(world) {
                let bridge = game.bridge.clone();
                self.focus(workspace, None, window_focused);
                bridge.toggle_lifecycle();
                return true;
            }
            if header.hit_zoom(world) {
                workspace.board.set_game_zoom(id, header.zoom_at(world.x));
                self.capture_panel(id, MouseButton::Left, PanelCapture::GameZoom);
                return true;
            }
            if header.hit_volume(world) && game.volume(&game.bridge.snapshot()).is_some() {
                workspace
                    .games
                    .get_mut(&id)
                    .unwrap()
                    .set_volume(header.volume_at(world.x), false);
                self.capture_panel(id, MouseButton::Left, PanelCapture::GameVolume);
                return true;
            }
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
            return true;
        }

        // LevelEditor uses a floating toolbar + full-canvas grid instead of a framed box.
        if panel.kind() == Panel::LevelEditor {
            self.focus(workspace, None, window_focused);
            let editor = self.levels.entry(id).or_default();
            let layout = editor.layout(panel);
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
                    editor.begin_resize(world, size, edges);
                    self.capture_panel(id, MouseButton::Left, PanelCapture::Level);
                } else if let Some(cell) = layout.cell_at(world) {
                    editor.begin_paint(cell, self.picked_tile.as_ref());
                    self.capture_panel(id, MouseButton::Left, PanelCapture::Level);
                }
            }
            return true;
        }

        // Generic edge resizing for all framed windows.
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
            return true;
        }

        // Generic title-bar dragging for all framed windows.
        if world.y < panel.bounds.y + TITLE_HEIGHT {
            self.focus(workspace, None, window_focused);
            if panel.kind() == Panel::Profiler
                && ProfileLayout::new(panel.bounds).live.contains(world)
            {
                self.dispatch_editor_panel(workspace, panel, world, display, button);
                return true;
            }
            self.gesture = Some(Gesture::Move {
                id,
                origin: world,
                bounds: panel.bounds,
                undock: dock.is_some_and(|(_, timeline)| timeline == id),
                allow_dock: dock.is_none(),
            });
            return true;
        }

        false
    }

    fn dispatch_editor_panel(
        &mut self,
        workspace: &mut Workspace,
        panel: &PanelWindow,
        world: Point,
        display: Display,
        button: MouseButton,
    ) -> bool {
        let id = panel.id;
        let kind = panel.kind();
        let default_dir = self
            .last_asset_directory
            .clone()
            .unwrap_or_else(|| crate::workspace_root().to_path_buf());
        let view = viewport(display.logical());
        let response = {
            let mut ctx = PanelActionCtx {
                board: &mut workspace.board,
                view,
                default_asset_dir: &default_dir,
            };
            let Some(ctrl) = self.panel_controller_mut(kind) else {
                return false;
            };
            ctrl.on_pointer_down(id, panel.bounds, world, button, &mut ctx)
        };
        let mut handled = false;
        if let Some(btn) = response.capture {
            self.capture_panel(id, btn, PanelCapture::Delegated);
            handled = true;
        }
        if let Some(req) = response.open_picker
            && let Some(picker) = workspace.board.open_picker(id)
        {
            self.start_explorer(workspace, picker, req.mode, req.directory);
            self.active_explorer = Some(picker);
            handled = true;
        }
        if let Some(sprite) = response.picked_tile {
            self.picked_tile = Some(sprite);
            for editor in self.levels.values_mut() {
                editor.select_brush(level::Brush::Paint);
            }
            let selected = self
                .last_level
                .filter(|id| self.levels.contains_key(id))
                .or_else(|| (self.levels.len() == 1).then(|| *self.levels.keys().next().unwrap()));
            self.select_level(selected);
            handled = true;
        }
        if matches!(kind, Panel::TileAtlas | Panel::TextureInspector) {
            self.sync_assets(workspace);
        }
        if let Some(msg) = response.notice {
            self.notice = Some((msg, Instant::now() + std::time::Duration::from_secs(4)));
            handled = true;
        }
        handled
    }

    /// Stage 3: Panel body dispatch (clicks strictly inside panel interior).
    fn handle_panel_body(
        &mut self,
        workspace: &mut Workspace,
        panel: &PanelWindow,
        world: Point,
        display: Display,
        button: MouseButton,
        window_focused: bool,
    ) {
        let id = panel.id;
        if self.panel_controller(panel.kind()).is_some() {
            self.focus(workspace, None, window_focused);
            self.dispatch_editor_panel(workspace, panel, world, display, button);
            return;
        }
        match panel.kind() {
            Panel::Explorer => {
                if button == MouseButton::Left {
                    self.focus(workspace, None, window_focused);
                    self.active_explorer = Some(id);
                    self.explorer_click(workspace, id, panel.bounds, display, world);
                }
            }
            Panel::Game => {
                if let Some(snapshot) = workspace.games.get(&id).map(|g| g.bridge.snapshot())
                    && snapshot.connected
                {
                    self.focus(workspace, Some(id), window_focused);
                    self.send_game_press(workspace, id, &snapshot, display, button);
                } else if button == MouseButton::Left && !workspace.games.contains_key(&id) {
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
                    }
                }
            }
            Panel::Timeline => {
                if button == MouseButton::Left {
                    let mut focus = None;
                    if let Some(game) = panel.attached_game()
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
                        } else if snapshot.connected
                            && layout.hit_track(world)
                            && timeline.tip.is_some()
                        {
                            self.capture_panel(
                                id,
                                MouseButton::Left,
                                PanelCapture::TimelineScrub { game },
                            );
                            self.seek_cursor(workspace, id, game);
                            self.flush_seek(workspace, true);
                        }
                    }
                    self.focus(workspace, focus, window_focused);
                }
            }
            _ => {}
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
            && let Some(dropdown) = &mut self.target_menu
        {
            let step = if amount < 0.0 { 1isize } else { -1 };
            dropdown.offset = dropdown
                .offset
                .saturating_add_signed(step)
                .min(menu.max_offset());
        }
    }

    pub(in super::super) fn wheel(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        delta: MouseScrollDelta,
    ) {
        if self.fullscreen.is_some() {
            return;
        }
        let (x, y) = match delta {
            MouseScrollDelta::LineDelta(x, y) => (x, y),
            MouseScrollDelta::PixelDelta(value) => (value.x as f32 / 30.0, value.y as f32 / 30.0),
        };
        if self.reset_prompt.is_some() {
            return;
        }
        if self.bookmark_popup.is_some() {
            if y != 0.0 {
                self.scroll_bookmarks(workspace, display, if y < 0.0 { 1 } else { -1 });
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
        {
            if let Some(ctrl) = self.panel_controller_mut(window.kind())
                && ctrl.on_scroll(window.id, window.bounds, point, y)
            {
                return;
            }
            if let Some(explorer) = self.explorers.get_mut(&window.id) {
                let amount = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(value) => {
                        value.to_logical::<f32>(display.dpi).y / 25.0
                    }
                };
                explorer.scroll(amount, ExplorerLayout::new(window.bounds).visible());
                return;
            }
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
        let point = self.cursor?;
        let world = board.world_at(point);
        let id = board.panel_at(world)?;
        let panel = board.window(id)?;
        (panel.kind() == Panel::Timeline)
            .then(|| TimelineLayout::new(panel.bounds).hit_button(world))
            .flatten()
            .map(|control| (id, control))
    }
}
