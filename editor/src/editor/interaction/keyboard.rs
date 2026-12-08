use std::collections::hash_map::Entry;

use engine::embedded::EditorEvent;
use engine::timeline::TimelineCommand;
use winit::event::{ElementState, VirtualKeyCode};

use super::super::board::{Panel, WindowId, viewport};
use super::super::connection::Bridge;
use super::super::explorer::{Field, Layout as ExplorerLayout, Mode as ExplorerMode};
use super::super::workspace::{Display, Workspace};
use super::{GameKeyRoute, Gesture, Interaction};

impl Interaction {
    pub(in super::super) fn key(
        &mut self,
        workspace: &mut Workspace,
        display: Display,
        key: VirtualKeyCode,
        state: ElementState,
        window_focused: bool,
    ) {
        use VirtualKeyCode::{Escape, Key0, Tab};
        if let Some(id) = self.fullscreen_game() {
            if key == Escape && self.modifiers.shift() {
                if state == ElementState::Pressed {
                    self.leave_fullscreen(workspace, window_focused);
                }
            } else if let Some(game) = workspace.games.get(&id) {
                self.game_key(&game.bridge, key, state);
            }
            return;
        }
        if self.reset_prompt.is_some() {
            if key == Escape && state == ElementState::Pressed {
                self.reset_prompt = None;
            }
            return;
        }
        if self.bookmark_popup.is_some() {
            if state == ElementState::Pressed {
                match key {
                    Escape => self.bookmark_popup = None,
                    VirtualKeyCode::Return => self.save_bookmark(workspace),
                    VirtualKeyCode::Back => {
                        self.bookmark_popup.as_mut().unwrap().name.pop();
                    }
                    VirtualKeyCode::Up => self.scroll_bookmarks(workspace, display, -1),
                    VirtualKeyCode::Down => self.scroll_bookmarks(workspace, display, 1),
                    _ => {}
                }
            }
            return;
        }
        if self.header_menu.is_some() {
            if key == Escape && state == ElementState::Pressed {
                self.header_menu = None;
            }
            return;
        }
        if self.target_menu.is_some() {
            if state == ElementState::Pressed {
                match key {
                    Escape => self.target_menu = None,
                    VirtualKeyCode::Up => self.scroll_targets(workspace, display, 1.0),
                    VirtualKeyCode::Down => self.scroll_targets(workspace, display, -1.0),
                    _ => {}
                }
            }
            return;
        }
        if self
            .gesture
            .is_some_and(|gesture| matches!(gesture, Gesture::Target { .. }))
            || self.captured_level().is_some()
        {
            if key == Escape && state == ElementState::Pressed {
                self.end_gesture(workspace, display, false);
            }
            return;
        }
        if self.menu_open && key == Escape {
            if state == ElementState::Pressed {
                self.menu_open = false;
            }
            return;
        }
        if key == Key0 && (self.modifiers.logo() || self.modifiers.ctrl()) {
            if state == ElementState::Pressed {
                self.focus(workspace, None, window_focused);
                let levels = workspace
                    .board
                    .windows()
                    .filter_map(|panel| {
                        let editor = self.levels.get(&panel.id)?;
                        editor.size()?;
                        Some(editor.layout(panel).grid)
                    })
                    .collect::<Vec<_>>();
                workspace.board.fit(viewport(display.logical()), levels);
            }
            return;
        }
        if let Some(id) = self.active_explorer {
            if state == ElementState::Pressed {
                self.explorer_key(workspace, id, display, key);
            }
            return;
        }
        if key == Tab {
            if state == ElementState::Pressed {
                let mut ids = workspace
                    .games
                    .iter()
                    .filter(|(_, game)| game.bridge.snapshot().connected)
                    .map(|(&id, _)| id);
                let next = match self.focused {
                    Some(current) => ids.find(|&id| id > current),
                    None => ids.next(),
                };
                self.focus(workspace, next, window_focused);
                if let Some(next) = next {
                    workspace.board.raise(next);
                } else {
                    let timeline = workspace
                        .board
                        .windows()
                        .rev()
                        .find(|window| window.kind() == Panel::Timeline)
                        .map(|window| window.id);
                    if let Some(timeline) = timeline {
                        workspace.board.raise(timeline);
                    }
                }
            }
            return;
        }
        if let Some(game) = self.focused.and_then(|id| workspace.games.get(&id)) {
            self.game_key(&game.bridge, key, state);
        }
    }

    fn explorer_key(
        &mut self,
        workspace: &mut Workspace,
        id: WindowId,
        display: Display,
        key: VirtualKeyCode,
    ) {
        use VirtualKeyCode::{A, Back, Down, Escape, Return, Tab, Up};
        let Some(panel) = workspace.board.window(id) else {
            return;
        };
        let Some(explorer) = self.explorers.get_mut(&id) else {
            return;
        };
        if key == Escape {
            if panel.owner.is_some() {
                self.close_explorer(workspace, id);
            } else {
                self.active_explorer = None;
            }
            return;
        }
        if explorer.busy() {
            return;
        }
        let layout = ExplorerLayout::new(panel.bounds);
        let command = self.modifiers.logo() || self.modifiers.ctrl();
        let action = match key {
            Return => explorer.enter(),
            Back if explorer.field.is_some() => {
                explorer.backspace();
                None
            }
            Back if !explorer.targets.is_empty() => {
                explorer.back();
                None
            }
            Back => explorer.parent(),
            Tab if explorer.targets.is_empty() => {
                let next = match (explorer.mode, explorer.field) {
                    (ExplorerMode::Create, Some(Field::Path)) => Field::Name,
                    _ => Field::Path,
                };
                explorer.select_field(next);
                None
            }
            Up | Down => {
                explorer.field = None;
                explorer.select_step(if key == Up { -1 } else { 1 }, layout.visible());
                None
            }
            A if command => {
                explorer.mark_all();
                None
            }
            #[cfg(target_os = "macos")]
            VirtualKeyCode::V if command => {
                if let Some(text) = mac_clipboard::read() {
                    explorer.input(text.trim());
                }
                None
            }
            _ => None,
        };
        self.explorer_action(workspace, id, display, action);
    }

    pub(in super::super) fn game_key(&mut self, bridge: &Bridge, key: VirtualKeyCode, state: ElementState) {
        use VirtualKeyCode::{F5, F6, F7, F8, Left, P, Right, Space};
        match state {
            ElementState::Pressed => {
                let Entry::Vacant(held) = self.preview_keys.entry(key) else {
                    return;
                };
                let command = match (key, self.modifiers.alt()) {
                    (F5, _) | (P, true) => Some(TimelineCommand::TogglePause),
                    (F6, _) | (Left, true) => Some(TimelineCommand::Rewind),
                    (F7, _) | (Right, true) => Some(TimelineCommand::Forward),
                    (F8, _) | (Space, true) => Some(TimelineCommand::TogglePlayback),
                    _ => None,
                };
                if let Some(command) = command {
                    held.insert(GameKeyRoute::Timeline);
                    bridge.send(EditorEvent::Timeline(command));
                } else {
                    held.insert(GameKeyRoute::Gameplay);
                    bridge.send(EditorEvent::Key(key, state));
                }
            }
            ElementState::Released => {
                if matches!(self.preview_keys.remove(&key), Some(GameKeyRoute::Gameplay)) {
                    bridge.send(EditorEvent::Key(key, state));
                }
            }
        }
    }

}

#[cfg(target_os = "macos")]
mod mac_clipboard {
    use objc::runtime::Object;
    use objc::{class, msg_send, sel, sel_impl};
    use std::ffi::{CStr, c_char};

    unsafe fn string(value: *mut Object) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let bytes: *const c_char = unsafe { msg_send![value, UTF8String] };
        if bytes.is_null() {
            return None;
        }
        unsafe { CStr::from_ptr(bytes) }
            .to_str()
            .ok()
            .map(str::to_owned)
    }

    pub fn read() -> Option<String> {
        unsafe {
            let pasteboard: *mut Object = msg_send![class!(NSPasteboard), generalPasteboard];
            let kind: *mut Object = msg_send![class!(NSString), stringWithUTF8String: c"public.utf8-plain-text".as_ptr()];
            let text: *mut Object = msg_send![pasteboard, stringForType: kind];
            string(text)
        }
    }
}

