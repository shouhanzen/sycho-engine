use std::path::{Path, PathBuf};

use winit::event::MouseButton;
use winit::window::CursorIcon;

use super::board::{Board, Bounds, Point, WindowId};
use super::explorer::Mode as ExplorerMode;

/// Reference binding type selected via a window's header dropdown (inspector/target link).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum RefKind {
    Game,
}

impl RefKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Game => "Game",
        }
    }
}

/// Signal type carried across left/right graph node I/O nubs and slack cables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SignalKind {
    Audio,
    Midi,
    Clock,
}

/// Side of a panel where an I/O nub sits (left = input, right = output).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum PortDirection {
    Input,
    Output,
}

/// Declarative definition of one signal I/O nub on a panel edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PortDef {
    pub id: &'static str,
    pub label: &'static str,
    pub signal: SignalKind,
    /// For inputs: whether multiple incoming cables can plug into this nub simultaneously.
    pub multi: bool,
}

/// Declarative specification for a panel type — single source of truth for the Board Shell.
#[derive(Clone, Copy, Debug)]
pub(super) struct PanelSpec {
    pub title: &'static str,
    pub min_size: Point,
    pub default_size: (f64, f64),
    pub singleton: bool,
    pub supports_picker: bool,
    pub ref_target: Option<RefKind>,
    pub ref_provider: Option<RefKind>,
    pub ref_button_offset: Option<f64>,
    pub inputs: &'static [PortDef],
    pub outputs: &'static [PortDef],
}

/// Request returned by a panel asking the Board Shell to open a child Explorer picker.
#[derive(Clone, Debug)]
pub(super) struct PickerRequest {
    pub mode: ExplorerMode,
    pub directory: PathBuf,
}

/// Pure response returned by `EditorPanel` event handlers — panels never mutate `Gesture` directly.
#[derive(Clone, Debug, Default)]
pub(super) struct PanelResponse {
    pub capture: Option<MouseButton>,
    pub open_picker: Option<PickerRequest>,
    pub picked_tile: Option<super::art::Pick>,
    pub notice: Option<String>,
}

impl PanelResponse {
    pub fn capture(button: MouseButton) -> Self {
        Self {
            capture: Some(button),
            ..Self::default()
        }
    }

    pub fn open_picker(mode: ExplorerMode, directory: PathBuf) -> Self {
        Self {
            open_picker: Some(PickerRequest { mode, directory }),
            ..Self::default()
        }
    }
}

/// Context passed into `EditorPanel` interactions so panels stay decoupled from window-manager state.
pub(super) struct PanelActionCtx<'a> {
    pub board: &'a mut Board,
    pub view: Bounds,
    pub default_asset_dir: &'a Path,
}

/// Unified panel boundary separating domain-specific panel logic from the generic Board Shell.
#[allow(dead_code)]
pub(super) trait EditorPanel {
    fn sync(&mut self, board: &Board);

    fn on_pointer_down(
        &mut self,
        id: WindowId,
        bounds: Bounds,
        world: Point,
        button: MouseButton,
        ctx: &mut PanelActionCtx<'_>,
    ) -> PanelResponse;

    fn on_pointer_move(&mut self, id: WindowId, board: &Board, world: Point);

    fn on_pointer_up(&mut self, id: WindowId, commit: bool);

    fn on_scroll(&mut self, id: WindowId, bounds: Bounds, world: Point, delta_y: f32) -> bool {
        let _ = (id, bounds, world, delta_y);
        false
    }

    fn cursor(&self, id: WindowId, bounds: Bounds, world: Point) -> Option<CursorIcon> {
        let _ = (id, bounds, world);
        None
    }

    fn is_animating(&self) -> bool {
        false
    }
}
