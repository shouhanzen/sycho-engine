use std::path::{Path, PathBuf};
use std::thread;

use engine::embedded::EditorEvent;
use engine::timeline::{BookmarkEdit, ForkState, TimelineCommand};
use winit::event::MouseButton;

use crate::project::{self, Project};
use crate::{engine_root, workspace_root};

use super::super::board::{
    self, Board, Bounds, Content, Panel, Point, TimelineLayout, TimelineResetLayout, WindowId,
    viewport,
};
use super::super::connection::{Lifecycle, Phase};
use super::super::explorer::{
    self, Action as ExplorerAction, Directory, Explorer, Field, Layout as ExplorerLayout,
    Mode as ExplorerMode,
};
use super::super::workspace::{Display, UiEvent, Workspace};
use super::super::{art, bookmarks, level, target};
use super::{Gesture, Interaction};

impl Interaction {
    pub(in super::super) fn reset_layout(&self, board: &Board, display: Display) -> Option<TimelineResetLayout> {
        let prompt = self.reset_prompt?;
        let panel = board.window(prompt.timeline)?;
        let button = TimelineLayout::new(panel.bounds).reset_button();
        Some(TimelineResetLayout::new(
            board.project(button),
            display.logical(),
        ))
    }

    pub(in super::super) fn confirm_reset(&mut self, workspace: &Workspace, window_focused: bool) {
        if let Some(prompt) = self.reset_prompt.take()
            && workspace
                .board
                .window(prompt.timeline)
                .and_then(|panel| panel.attached_game())
                == Some(prompt.game)
            && let Some(game) = workspace.games.get(&prompt.game)
        {
            let snapshot = game.bridge.snapshot();
            if snapshot.connected && snapshot.timeline().tip.is_some() {
                self.pending_seek = None;
                self.drag_ms = None;
                game.bridge.send(EditorEvent::ResetTimeline);
                self.focus(workspace, Some(prompt.game), window_focused);
            }
        }
    }

    pub(in super::super) fn target_menu(&self, workspace: &Workspace, display: Display) -> Option<target::Menu> {
        let menu = self.target_menu.as_ref()?;
        target::Menu::new(&workspace.board, menu.id, display.logical(), menu.offset)
    }

    pub(in super::super) fn bookmark_layout(
        &self,
        workspace: &Workspace,
        display: Display,
    ) -> Option<bookmarks::Layout> {
        let popup = self.bookmark_popup.as_ref()?;
        let panel = workspace.board.window(popup.window)?;
        let button = TimelineLayout::new(panel.bounds).bookmark_button();
        Some(bookmarks::Layout::new(
            workspace.board.project(button),
            display.logical(),
            popup.entries.len().max(usize::from(popup.error.is_some())),
        ))
    }

    pub(in super::super) fn sync_bookmarks(&mut self, workspace: &Workspace) {
        if let Some(popup) = &mut self.bookmark_popup {
            if workspace
                .board
                .window(popup.window)
                .and_then(|panel| panel.attached_game())
                == Some(popup.game)
                && let Some(game) = workspace.games.get(&popup.game)
            {
                let snapshot = game.bridge.snapshot();
                popup.sync(
                    &game.timeline_directory,
                    snapshot.timeline(),
                    snapshot.connected,
                );
            } else {
                self.bookmark_popup = None;
            }
        }
    }

    pub(in super::super) fn save_bookmark(&mut self, workspace: &Workspace) {
        if let Some(popup) = self.bookmark_popup.as_mut().filter(|popup| popup.can_save)
            && let Some(game) = workspace.games.get(&popup.game)
        {
            let name = std::mem::take(&mut popup.name);
            game.bridge
                .send(EditorEvent::Bookmark(BookmarkEdit::Save(name)));
            popup.offset = 0;
        }
    }

    pub(in super::super) fn bookmark_click(&mut self, workspace: &Workspace, display: Display, point: Point) {
        let Some(layout) = self.bookmark_layout(workspace, display) else {
            self.bookmark_popup = None;
            return;
        };
        if !layout.bounds.contains(point) {
            self.bookmark_popup = None;
            return;
        }
        if layout.save.contains(point) {
            self.save_bookmark(workspace);
            return;
        }
        let Some(popup) = self.bookmark_popup.as_ref().filter(|popup| popup.connected) else {
            return;
        };
        let Some(game) = workspace.games.get(&popup.game) else {
            return;
        };
        let offset = layout.offset(popup);
        for (index, bookmark) in popup
            .entries
            .iter()
            .skip(offset)
            .take(layout.visible)
            .enumerate()
        {
            if layout.remove(index).contains(point) {
                if popup.selected != Some(bookmark.id) {
                    game.bridge
                        .send(EditorEvent::Bookmark(BookmarkEdit::Remove(bookmark.id)));
                }
                break;
            }
            if layout.row(index).contains(point) {
                game.bridge
                    .send(EditorEvent::Timeline(TimelineCommand::OpenBookmark(
                        bookmark.id,
                    )));
                self.bookmark_popup = None;
                break;
            }
        }
    }

    pub(in super::super) fn scroll_bookmarks(&mut self, workspace: &Workspace, display: Display, step: isize) {
        if let Some(layout) = self.bookmark_layout(workspace, display)
            && let Some(popup) = &mut self.bookmark_popup
        {
            popup.offset = layout
                .offset(popup)
                .saturating_add_signed(step)
                .min(popup.entries.len().saturating_sub(layout.visible));
        }
    }

    pub(in super::super) fn start_explorer(
        &mut self,
        workspace: &Workspace,
        id: WindowId,
        mode: ExplorerMode,
        path: PathBuf,
    ) {
        self.explorers.insert(id, Explorer::new(mode));
        self.list_directory(workspace, id, path);
    }

    fn list_directory(&mut self, workspace: &Workspace, id: WindowId, path: PathBuf) {
        let Some(explorer) = self.explorers.get_mut(&id) else {
            return;
        };
        let request = explorer.start(&path);
        let mode = explorer.mode;
        let proxy = workspace.proxy.clone();
        thread::spawn(move || {
            let result = Directory::read(&path, mode).map_err(|err| err.to_string());
            let _ = proxy.send_event(UiEvent::ExplorerListed(id, request, result));
        });
    }

    pub(in super::super) fn directory_listed(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        request: u64,
        result: Result<Directory, String>,
    ) {
        if let Some(explorer) = self.explorers.get_mut(&id) {
            let path = result.as_ref().ok().map(|directory| directory.path.clone());
            if explorer.complete(request, result)
                && let Some(path) = path
            {
                workspace.board.set_explorer_directory(id, path);
            }
        }
    }

    pub(in super::super) fn close_explorer(&mut self, workspace: &mut Workspace, id: WindowId) {
        if self
            .explorers
            .get(&id)
            .is_some_and(|explorer| explorer.submitting)
        {
            return;
        }
        workspace.close(id);
        self.explorers.remove(&id);
        if self.active_explorer == Some(id) {
            self.active_explorer = None;
        }
    }

    pub(in super::super) fn explorer_action(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        display: Display,
        action: Option<ExplorerAction>,
    ) {
        match action {
            Some(ExplorerAction::List(path)) => self.list_directory(workspace, id, path),
            Some(ExplorerAction::Submit(path)) => {
                let Some(explorer) = self.explorers.get_mut(&id) else {
                    return;
                };
                let mode = explorer.mode;
                if mode.picks_asset() {
                    self.open_asset_file(workspace, id, mode, path);
                    return;
                }
                let proxy = workspace.proxy.clone();
                explorer.error = None;
                explorer.submitting = true;
                thread::spawn(move || {
                    let projects = match mode {
                        ExplorerMode::Create => {
                            project::scaffold(&path, engine_root()).map(|game| vec![game])
                        }
                        ExplorerMode::Open => project::discover(&path),
                        ExplorerMode::Browse | ExplorerMode::Atlas | ExplorerMode::Texture => {
                            return;
                        }
                    };
                    let _ = proxy.send_event(UiEvent::ProjectRead(
                        id,
                        projects.map_err(|err| err.to_string()),
                    ));
                });
            }
            Some(ExplorerAction::Choose(project)) => {
                self.attach_from_explorer(workspace, id, project, display)
            }
            None => {}
        }
    }

    fn open_asset_file(
        &mut self,
        workspace: &mut Workspace,
        picker: WindowId,
        mode: ExplorerMode,
        path: PathBuf,
    ) {
        let Some(owner) = workspace.board.window(picker).and_then(|panel| panel.owner) else {
            return;
        };
        let result = path.canonicalize().and_then(|path| {
            if mode.accepts_asset(&path) && path.is_file() {
                Ok(path)
            } else {
                Err(std::io::Error::other(if mode == ExplorerMode::Atlas {
                    "Choose an .atlas.json file"
                } else {
                    "Choose a PNG file"
                }))
            }
        });
        match result {
            Ok(path) => {
                self.last_asset_directory = path.parent().map(Path::to_path_buf);
                workspace.board.set_asset_source(owner, path);
                self.close_explorer(workspace, picker);
                self.sync_assets(workspace);
            }
            Err(err) => {
                if let Some(explorer) = self.explorers.get_mut(&picker) {
                    explorer.error = Some(err.to_string());
                }
            }
        }
    }

    fn attach_from_explorer(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        project: Project,
        display: Display,
    ) {
        let Some(owner) = workspace.board.window(id).and_then(|panel| panel.owner) else {
            return;
        };
        let directory = project.root().to_path_buf();
        match workspace.attach(owner, project, display.dpi) {
            Ok(()) => {
                workspace.board.note_project(directory);
                self.close_explorer(workspace, id);
            }
            Err(err) => {
                if let Some(explorer) = self.explorers.get_mut(&id) {
                    explorer.error = Some(err.to_string());
                }
            }
        }
    }

    pub(in super::super) fn project_read(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        projects: Result<Vec<Project>, String>,
        display: Display,
    ) {
        let Some(explorer) = self.explorers.get_mut(&id) else {
            return;
        };
        explorer.submitting = false;
        match projects {
            Ok(mut projects) if projects.len() == 1 => {
                self.attach_from_explorer(workspace, id, projects.pop().unwrap(), display);
            }
            Ok(projects) => explorer.targets(projects),
            Err(message) => explorer.error = Some(message),
        }
    }

    pub(in super::super) fn explorer_click(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        bounds: Bounds,
        display: Display,
        point: Point,
    ) {
        let Some(explorer) = self.explorers.get_mut(&id) else {
            return;
        };
        if explorer.busy() {
            return;
        }
        let layout = ExplorerLayout::new(bounds);
        let action = if !explorer.targets.is_empty() {
            if layout.up.contains(point) {
                explorer.back();
                None
            } else if let Some(row) = layout.row_at(point) {
                explorer.activate(explorer.current_offset(layout.visible()) + row)
            } else {
                None
            }
        } else if layout.up.contains(point) {
            explorer.parent()
        } else if layout.path.contains(point) {
            explorer.select_field(Field::Path);
            None
        } else if explorer.mode == ExplorerMode::Create && layout.name.contains(point) {
            explorer.select_field(Field::Name);
            None
        } else if layout.confirm.contains(point) {
            explorer.confirm()
        } else if let Some(row) = layout.row_at(point) {
            explorer.activate(explorer.current_offset(layout.visible()) + row)
        } else {
            explorer::shortcuts(workspace.board.recent_projects())
                .into_iter()
                .enumerate()
                .find(|(index, _)| layout.shortcut(*index).contains(point))
                .map(|(_, shortcut)| ExplorerAction::List(shortcut.path))
        };
        self.explorer_action(workspace, id, display, action);
    }

    pub(in super::super) fn asset_click(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        panel: &board::PanelWindow,
        point: Point,
    ) {
        let id = panel.id;
        let kind = panel.kind();
        let layout = art::Layout::new(panel.bounds);
        if layout.open.contains(point) {
            let directory = panel
                .asset_source()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .or_else(|| self.last_asset_directory.clone())
                .unwrap_or_else(|| workspace_root().to_path_buf());
            let mode = if kind == Panel::TileAtlas {
                ExplorerMode::Atlas
            } else {
                ExplorerMode::Texture
            };
            if let Some(picker) = workspace.board.open_picker(id) {
                self.start_explorer(workspace, picker, mode, directory);
                self.active_explorer = Some(picker);
            }
            return;
        }
        let view = self.assets.panels.get_mut(&id).unwrap();
        if layout.action.contains(point) {
            if kind == Panel::TileAtlas {
                if let Some(atlas) = &view.atlas {
                    let texture = atlas.texture.clone();
                    let existing = workspace
                        .board
                        .windows()
                        .find(|window| {
                            window.kind() == Panel::TextureInspector
                                && window.asset_source() == Some(texture.as_path())
                        })
                        .map(|window| window.id);
                    let inspector = existing.unwrap_or_else(|| {
                        workspace
                            .board
                            .add(Panel::TextureInspector, viewport(display.logical()))
                    });
                    workspace.board.set_asset_source(inspector, texture);
                    workspace.board.raise(inspector);
                    self.sync_assets(workspace);
                }
            } else {
                view.camera = art::Camera::default();
            }
        } else if layout.image.contains(point) {
            if kind == Panel::TileAtlas {
                if let Some(sprite) = view.tile_at(layout.image, point) {
                    self.picked_tile = Some(sprite);
                    for editor in self.levels.values_mut() {
                        editor.select_brush(level::Brush::Paint);
                    }
                    let selected = self
                        .last_level
                        .filter(|id| self.levels.contains_key(id))
                        .or_else(|| {
                            (self.levels.len() == 1).then(|| *self.levels.keys().next().unwrap())
                        });
                    self.select_level(selected);
                    self.sync_assets(workspace);
                }
            } else if view.image.is_some() {
                self.gesture = Some(Gesture::PanAsset {
                    id,
                    button: MouseButton::Left,
                    origin: point,
                    pan: view.camera.pan,
                });
            }
        }
    }

    pub(in super::super) fn duplicate_panel(&mut self, workspace: &mut Workspace, id: WindowId, display: Display) {
        let Some(mut panel) = workspace.board.window(id).cloned() else {
            return;
        };
        if let Content::Explorer { directory } = &mut panel.content
            && let Some(open) = self
                .explorers
                .get(&id)
                .and_then(|explorer| explorer.directory.as_ref())
        {
            *directory = Some(open.path.clone());
        }
        let Some(game) = workspace.games.get(&id) else {
            self.finish_duplicate(workspace, panel, None, display);
            return;
        };
        if !self.duplicating.insert(id) {
            return;
        }
        let snapshot = game.bridge.snapshot();
        let stamp = workspace
            .presented
            .lock()
            .expect("presented game frames")
            .get(&id)
            .copied()
            .or(snapshot.frame.as_ref().and_then(|frame| frame.stamp));
        let connected = snapshot.connected;
        let has_preview = snapshot.frame.is_some();
        let frozen_state = snapshot.frozen_state;
        let project = game.project.clone();
        let bridge = game.bridge.clone();
        let source = game.timeline_directory.clone();
        let proxy = workspace.proxy.clone();
        thread::spawn(move || {
            let result = (|| -> std::io::Result<String> {
                let state = if let Some(seed) = frozen_state {
                    Some(seed)
                } else if connected && let Some(stamp) = stamp {
                    Some(std::sync::Arc::new(bridge.capture_state(stamp)?))
                } else if has_preview {
                    return Err(std::io::Error::other(
                        "the displayed game state is unavailable",
                    ));
                } else {
                    ForkState::from_closed(&source)?.map(std::sync::Arc::new)
                };
                let instance = project.reserve_instance()?;
                let directory = project.instance_root(&instance);
                let prepared = std::fs::create_dir(directory.join("runtime")).and_then(|()| {
                    state.map_or(Ok(()), |state| state.store(&directory.join("timeline")))
                });
                if let Err(err) = prepared {
                    let _ = std::fs::remove_dir_all(directory);
                    return Err(err);
                }
                Ok(instance)
            })();
            let _ = proxy.send_event(UiEvent::DuplicateReady(
                panel,
                result.map_err(|err| err.to_string()),
            ));
        });
    }

    pub(in super::super) fn finish_duplicate(
        &mut self,
        workspace: &mut Workspace,
        panel: board::PanelWindow,
        instance: Option<String>,
        display: Display,
    ) {
        self.duplicating.remove(&panel.id);
        let content = panel.content.clone();
        let id = workspace.board.duplicate(panel, instance);
        match content {
            Content::Game {
                project: Some(project),
                enabled,
                ..
            } => workspace.mount(id, project, enabled, display.dpi, None),
            Content::Explorer { directory } => self.start_explorer(
                workspace,
                id,
                ExplorerMode::Browse,
                directory.unwrap_or_else(explorer::games),
            ),
            _ => {}
        }
        self.sync_level_editor(workspace);
        self.sync_assets(workspace);
    }

    pub(in super::super) fn select_target_from_menu(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        point: Point,
    ) {
        let menu = self.target_menu(workspace, display);
        if let Some(dropdown) = self.target_menu.take()
            && let Some(target) = menu.and_then(|menu| menu.choice_at(point))
        {
            workspace.board.attach_target(dropdown.id, target);
        }
    }

    pub(in super::super) fn preview_changed(&mut self, workspace: &mut Workspace, id: WindowId, window_focused: bool) {
        let Some(game) = workspace.games.get_mut(&id) else {
            return;
        };
        game.bridge.acknowledge_redraw();
        let snapshot = game.bridge.snapshot();
        match snapshot.phase {
            Phase::Disabled => workspace.board.set_enabled(id, false),
            Phase::Enabling => workspace.board.set_enabled(id, true),
            _ if game.bridge.lifecycle() == Lifecycle::Enabled => {
                workspace.board.set_enabled(id, true)
            }
            _ => {}
        }
        if self.fullscreen_game() == Some(id)
            && matches!(
                snapshot.phase,
                Phase::Exited | Phase::Disabled | Phase::Failed | Phase::GpuFailed
            )
        {
            self.leave_fullscreen(workspace, window_focused);
            return;
        }
        let generation = snapshot.generation.filter(|_| snapshot.connected);
        if game.generation == generation {
            return;
        }
        game.generation = generation;
        game.pending_volume = None;
        if self.focused == Some(id) {
            self.preview_buttons.clear();
            self.preview_keys.clear();
        }
        if self.pending_seek.is_some_and(|(target, _)| target == id) {
            self.pending_seek = None;
        }
        if matches!(self.gesture, Some(Gesture::Volume(target) | Gesture::Scrub { game: target, .. }) if target == id)
        {
            self.gesture = None;
            self.drag_ms = None;
        }
        if generation.is_some() {
            game.bridge.send(EditorEvent::Focus(
                window_focused && self.focused == Some(id),
            ));
        }
    }

}
