use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use engine::embedded::EditorEvent;
use engine::surface::{DisplayMetrics, SurfaceSize};
use winit::event_loop::EventLoopProxy;
use winit::window::{Fullscreen, Window};

use crate::Supervisor;
use crate::project::Project;

use super::board::{self, Board, WindowId};
use super::connection::{Bridge, Snapshot};
use super::explorer::Directory;
use super::render;

pub(super) enum UiEvent {
    AssetsChanged,
    DuplicateReady(board::PanelWindow, Result<String, String>),
    PreviewChanged(WindowId),
    ProjectRead(WindowId, Result<Vec<Project>, String>),
    ExplorerListed(WindowId, u64, Result<Directory, String>),
    RenderStopped,
}

pub(super) struct Game {
    pub(super) project: Project,
    pub(super) timeline_directory: PathBuf,
    pub(super) bridge: Bridge,
    pub(super) supervisor: Supervisor,
    pub(super) generation: Option<u64>,
    pub(super) pending_volume: Option<(u64, u8)>,
    pub(super) volume_request: u64,
}

impl Game {
    pub(super) fn volume(&self, snapshot: &Snapshot) -> Option<u8> {
        let volume = snapshot
            .frame
            .as_ref()?
            .master_volume
            .filter(|_| snapshot.connected)?;
        Some(
            self.pending_volume
                .filter(|&(request, _)| volume.request.is_none_or(|applied| applied < request))
                .map_or(volume.percent, |(_, percent)| percent),
        )
    }

    pub(super) fn set_volume(&mut self, percent: u8, commit: bool) {
        self.volume_request += 1;
        let request = self.volume_request;
        self.pending_volume = Some((request, percent));
        self.bridge.send(EditorEvent::MasterVolume {
            percent,
            request,
            commit,
        });
    }
}

pub(super) struct Workspace {
    pub(super) board: Board,
    pub(super) games: BTreeMap<WindowId, Game>,
    pub(super) retired: Vec<(Project, Supervisor)>,
    pub(super) proxy: EventLoopProxy<UiEvent>,
    pub(super) presented: render::Presented,
    pub(super) release: bool,
    #[cfg(target_os = "macos")]
    pub(super) gpu_device: Option<u64>,
}

impl Workspace {
    pub(super) fn mount(
        &mut self,
        id: WindowId,
        project: Project,
        enabled: bool,
        dpi: f64,
        timeline: Option<PathBuf>,
    ) {
        let bridge = Bridge::new();
        if !enabled {
            bridge.finish_disable(None, None);
        }
        bridge.attach_window(
            id,
            self.proxy.clone(),
            #[cfg(target_os = "macos")]
            self.gpu_device,
        );
        bridge.resize_game(self.board.window(id).unwrap().game_display(dpi));
        let runtime = self
            .board
            .window(id)
            .unwrap()
            .instance()
            .map(|instance| project.instance_root(instance));
        let timeline = runtime
            .as_ref()
            .map(|root| root.join("timeline"))
            .or(timeline);
        let timeline_directory = timeline
            .clone()
            .unwrap_or_else(|| engine::launch::project_timeline(project.root(), &project.binary));
        let supervisor = Supervisor::start(
            project.clone(),
            bridge.clone(),
            self.release,
            timeline,
            runtime.map(|root| root.join("runtime")),
        );
        self.games.insert(
            id,
            Game {
                project,
                timeline_directory,
                bridge,
                supervisor,
                generation: None,
                pending_volume: None,
                volume_request: 0,
            },
        );
    }

    pub(super) fn attach(&mut self, id: WindowId, project: Project, dpi: f64) -> std::io::Result<()> {
        if self
            .retired
            .iter()
            .any(|(other, worker)| other == &project && !worker.is_finished())
        {
            return Err(std::io::Error::other(
                "The game is still closing. Try again in a moment.",
            ));
        }
        self.board.attach_project(id, project.clone())?;
        self.mount(id, project, true, dpi, None);
        Ok(())
    }

    pub(super) fn close(&mut self, id: WindowId) {
        if let Some(game) = self.games.remove(&id) {
            game.supervisor.request_stop();
            self.retired.push((game.project, game.supervisor));
        }
        self.board.close(id);
    }

    pub(super) fn game_display(
        &self,
        id: WindowId,
        display: Display,
        fullscreen: Option<WindowId>,
    ) -> DisplayMetrics {
        let panel = self.board.window(id).unwrap();
        if fullscreen == Some(id) {
            panel.fullscreen_display(display.surface, display.dpi)
        } else {
            panel.game_display(display.dpi)
        }
    }

    pub(super) fn sync_sizes(&self, display: Display, fullscreen: Option<WindowId>) {
        for (&id, game) in &self.games {
            game.bridge
                .resize_game(self.game_display(id, display, fullscreen));
        }
    }

    pub(super) fn cleanup(&mut self) {
        let mut retired = std::mem::take(&mut self.retired);
        while let Some((project, worker)) = retired.pop() {
            if worker.is_finished() {
                worker.finish();
            } else {
                self.retired.push((project, worker));
            }
        }
    }

    pub(super) fn finish(self) {
        for game in self.games.values() {
            game.supervisor.request_stop();
        }
        for (_, game) in self.games {
            game.supervisor.finish();
        }
        for (_, game) in self.retired {
            game.finish();
        }
    }
}


#[derive(Clone, Copy, PartialEq)]
pub(super) struct Display {
    pub(super) surface: SurfaceSize,
    pub(super) dpi: f64,
}

#[derive(Default)]
pub(super) struct FullscreenWindow {
    restore_on_exit: bool,
    observed: bool,
}

impl FullscreenWindow {
    pub(super) fn set_playtest(&mut self, window: &Window, active: bool) {
        if active {
            self.restore_on_exit = window.fullscreen().is_none();
            if self.restore_on_exit {
                window.set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            self.observed = window.fullscreen().is_some();
        } else {
            if self.restore_on_exit {
                window.set_fullscreen(None);
            }
            *self = Self::default();
        }
    }

    pub(super) fn exited(&mut self, window: &Window) -> bool {
        let fullscreen = window.fullscreen().is_some();
        self.observed |= fullscreen;
        self.observed && !fullscreen
    }
}

impl Display {
    pub(super) fn logical(self) -> SurfaceSize {
        self.surface.to_logical(self.dpi)
    }

    pub(super) fn resize(&mut self, size: winit::dpi::PhysicalSize<u32>) {
        if size.width != 0 && size.height != 0 {
            self.surface = SurfaceSize::new(size.width, size.height);
        }
    }
}

pub(super) fn save_board(path: &Path, board: &Board, saved: &mut Option<Board>) {
    let board = board.persisted();
    if saved.as_ref() != Some(&board) {
        match board.save(path) {
            Ok(()) => *saved = Some(board),
            Err(err) => eprintln!("could not save the editor board: {err}"),
        }
    }
}

