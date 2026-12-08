use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::embedded::EditorEvent;
#[cfg(target_os = "macos")]
use engine::shared_surface;
use engine::surface::SurfaceSize;
use engine::tilesets::AssetWatch;
use pixels::{PixelsBuilder, SurfaceTexture, wgpu};
use winit::dpi::LogicalSize;
use winit::event::{Event, ModifiersState, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoopBuilder};
use winit::platform::run_return::EventLoopExtRunReturn;
use winit::window::WindowBuilder;

mod art;
mod board;
mod bookmarks;
mod canvas;
mod connection;
mod explorer;
mod interaction;
mod level;
mod profiler;
mod render;
mod target;
mod text;
mod workspace;

use board::{Board, Content, Point};
pub use connection::{Bridge, Lifecycle, Phase};
use explorer::Mode as ExplorerMode;
use interaction::{Gesture, Interaction, dock_command};
use render::RenderWorker;
use workspace::{Display, FullscreenWindow, UiEvent, Workspace, save_board};

use crate::{default_project, project};

const BOARD_PATH: &str = ".sycho-board.json";
const SAVE_DELAY: Duration = Duration::from_millis(350);

pub fn run(
    release: bool,
    initial_project: Option<PathBuf>,
    timeline: Option<PathBuf>,
) -> Result<(), Box<dyn Error>> {
    let mut events = EventLoopBuilder::<UiEvent>::with_user_event().build();
    let window = WindowBuilder::new()
        .with_title("Sycho Editor")
        .with_inner_size(LogicalSize::new(1120.0, 850.0))
        .with_maximized(true)
        .with_min_inner_size(LogicalSize::new(535.0, 390.0))
        .build(&events)?;
    let size = window.inner_size();
    let mut display = Display {
        surface: SurfaceSize::new(size.width, size.height),
        dpi: window.scale_factor(),
    };
    #[cfg(target_os = "macos")]
    let use_shared_surfaces = std::env::var("SYCHO_PREVIEW_TRANSPORT").as_deref() != Ok("rgba");
    let build_pixels = |timestamps| {
        let builder =
            PixelsBuilder::new(1, 1, SurfaceTexture::new(size.width, size.height, &window));
        #[cfg(target_os = "macos")]
        let builder = if use_shared_surfaces {
            builder.request_adapter_options(wgpu::RequestAdapterOptions {
                power_preference: wgpu::util::power_preference_from_env()
                    .unwrap_or(wgpu::PowerPreference::HighPerformance),
                compatible_surface: None,
                force_fallback_adapter: false,
            })
        } else {
            builder
        };
        let builder = if timestamps {
            let mut limits = wgpu::Limits::default();
            limits.max_texture_dimension_2d = limits
                .max_texture_dimension_2d
                .max(size.width)
                .max(size.height);
            builder.device_descriptor(wgpu::DeviceDescriptor {
                label: Some("editor profiler device"),
                features: wgpu::Features::TIMESTAMP_QUERY,
                limits,
            })
        } else {
            builder
        };
        builder.build()
    };
    // Winit creates the native window and its surface on the window thread.
    let pixels = build_pixels(true).or_else(|_| build_pixels(false))?;
    #[cfg(target_os = "macos")]
    let gpu_device = use_shared_surfaces
        .then(|| shared_surface::device_id(&pixels.context().device))
        .flatten();
    let render = RenderWorker::start(pixels, display.surface, events.create_proxy())?;
    let path = Path::new(BOARD_PATH);
    let example = initial_project
        .as_deref()
        .and_then(|path| project::discover(path).ok())
        .and_then(|mut projects| projects.drain(..).next())
        .or_else(default_project);
    let loaded = Board::load(path)?;
    let mut saved = loaded.clone();
    let board = loaded.unwrap_or_else(|| match &example {
        Some(project) if project.manifest.is_file() => Board::with_example(project.clone(), true),
        _ => Board::default(),
    });
    let initial: Vec<_> = board
        .windows()
        .filter_map(|panel| match &panel.content {
            Content::Game {
                project: Some(project),
                enabled,
                ..
            } => Some((panel.id, project.clone(), *enabled)),
            _ => None,
        })
        .collect();
    let mut workspace = Workspace {
        board,
        games: BTreeMap::new(),
        retired: Vec::new(),
        proxy: events.create_proxy(),
        presented: render.presented.clone(),
        release,
        #[cfg(target_os = "macos")]
        gpu_device,
    };
    for (id, project, enabled) in initial {
        let timeline = (example.as_ref() == Some(&project))
            .then(|| timeline.clone())
            .flatten();
        workspace.mount(id, project, enabled, display.dpi, timeline);
    }
    let mut save_at = None;
    let mut redraw_at = None;
    let mut input = Interaction::default();
    for panel in workspace.board.windows() {
        if let Content::Explorer { directory } = &panel.content {
            input.start_explorer(
                &workspace,
                panel.id,
                ExplorerMode::Browse,
                directory.clone().unwrap_or_else(explorer::games),
            );
        }
    }
    let mut window_focused = true;
    let mut occluded = false;
    let mut closing = false;
    let mut fullscreen_window = FullscreenWindow::default();
    let proxy = workspace.proxy.clone();
    input.assets.watch = AssetWatch::with_notify(move || {
        let _ = proxy.send_event(UiEvent::AssetsChanged);
    });
    input.sync_profiling(&workspace);
    input.sync_assets(&workspace);
    window.request_redraw();
    events.run_return(|event, _, control| {
        if closing {
            *control = if matches!(event, Event::UserEvent(UiEvent::RenderStopped)) {
                ControlFlow::Exit
            } else {
                ControlFlow::Wait
            };
            return;
        }
        *control = input.wait(save_at, redraw_at);
        let before_fullscreen = input.fullscreen_game();
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                closing = true;
                render.close();
            }
            Event::UserEvent(UiEvent::RenderStopped) => *control = ControlFlow::Exit,
            Event::WindowEvent { event, .. } => {
                let previous = workspace.board.clone();
                let previous_display = display;
                let exit_visible = input.fullscreen_exit_visible(display, Instant::now());
                let hovered = input.hovered_transport(&workspace.board);
                let pointer_only = matches!(
                    event,
                    WindowEvent::CursorMoved { .. } | WindowEvent::CursorLeft { .. }
                );
                match event {
                    WindowEvent::Resized(size) => display.resize(size),
                    WindowEvent::ScaleFactorChanged {
                        scale_factor,
                        new_inner_size,
                    } => {
                        display.dpi = scale_factor;
                        display.resize(*new_inner_size);
                    }
                    WindowEvent::Occluded(hidden) => occluded = hidden,
                    WindowEvent::CursorMoved { position, .. } => {
                        let position = position.to_logical::<f64>(display.dpi);
                        input.pointer(
                            &mut workspace,
                            Some(Point::new(position.x, position.y)),
                            display,
                        );
                    }
                    WindowEvent::CursorLeft { .. }
                        if input.gesture.is_none()
                            || matches!(
                                input.gesture,
                                Some(
                                    Gesture::Target { .. }
                                        | Gesture::PanAsset { .. }
                                        | Gesture::PaintLevel(_)
                                        | Gesture::ResizeLevel { .. }
                                )
                            ) =>
                    {
                        input.pointer(&mut workspace, None, display)
                    }
                    WindowEvent::MouseInput { button, state, .. } => {
                        input.mouse(&mut workspace, display, button, state, window_focused)
                    }
                    WindowEvent::MouseWheel { delta, .. } => {
                        input.wheel(&mut workspace, display, delta)
                    }
                    WindowEvent::TouchpadMagnify { delta, .. }
                        if input.fullscreen.is_none()
                            && input.target_menu.is_none()
                            && input.bookmark_popup.is_none()
                            && input.reset_prompt.is_none()
                            && !input.menu_open =>
                    {
                        if input.gesture.is_none()
                            && let Some(point) = input.cursor
                        {
                            workspace.board.zoom_at(point, delta.clamp(-0.9, 0.9).exp());
                        }
                    }
                    WindowEvent::ModifiersChanged(modifiers) => input.modifiers = modifiers,
                    WindowEvent::ReceivedCharacter(ch) => {
                        if input.fullscreen.is_none()
                            && !input.modifiers.logo()
                            && !input.modifiers.ctrl()
                            && !ch.is_control()
                        {
                            if let Some(popup) = input.bookmark_popup.as_mut() {
                                if popup.can_save && popup.name.chars().count() < 80 {
                                    popup.name.push(ch);
                                }
                            } else if let Some(explorer) = input
                                .active_explorer
                                .and_then(|id| input.explorers.get_mut(&id))
                            {
                                explorer.input(ch.encode_utf8(&mut [0; 4]));
                            }
                        }
                    }
                    WindowEvent::KeyboardInput { input: key, .. } => {
                        if let Some(code) = key.virtual_keycode {
                            input.key(&mut workspace, display, code, key.state, window_focused);
                        }
                    }
                    WindowEvent::Focused(focused) => {
                        window_focused = focused;
                        if let Some(game) = input.focused.and_then(|id| workspace.games.get(&id)) {
                            game.bridge.send(EditorEvent::Focus(focused));
                        }
                        if !focused {
                            input.reset_prompt = None;
                            input.end_gesture(&mut workspace, display, false);
                            input.preview_buttons.clear();
                            input.preview_keys.clear();
                            input.modifiers = ModifiersState::empty();
                        }
                    }
                    _ => return,
                }
                input.sync_profiling(&workspace);
                let board_changed = previous != workspace.board;
                if board_changed {
                    input.sync_assets(&workspace);
                    input.sync_level_editor(&workspace);
                    save_at = Some(Instant::now() + SAVE_DELAY);
                }
                if board_changed || previous_display != display {
                    workspace.sync_sizes(display, input.fullscreen_game());
                }
                window.set_cursor_icon(input.cursor_icon(&workspace, display));
                if !occluded
                    && (!pointer_only
                        || board_changed
                        || exit_visible != input.fullscreen_exit_visible(display, Instant::now())
                        || hovered != input.hovered_transport(&workspace.board)
                        || matches!(
                            input.gesture,
                            Some(
                                Gesture::Scrub { .. }
                                    | Gesture::Volume(_)
                                    | Gesture::Target { .. }
                                    | Gesture::PanAsset { .. }
                                    | Gesture::PaintLevel(_)
                                    | Gesture::ResizeLevel { .. }
                            )
                        ))
                {
                    window.request_redraw();
                }
            }
            Event::UserEvent(UiEvent::PreviewChanged(id)) => {
                let previous = workspace
                    .board
                    .window(id)
                    .map(|panel| panel.content.clone());
                input.preview_changed(&mut workspace, id, window_focused);
                input.sync_level_editor(&workspace);
                input.sync_bookmarks(&workspace);
                if previous.as_ref() != workspace.board.window(id).map(|panel| &panel.content) {
                    save_at = Some(Instant::now() + SAVE_DELAY);
                }
                window.request_redraw();
            }
            Event::UserEvent(UiEvent::DuplicateReady(panel, result)) => {
                input.duplicating.remove(&panel.id);
                if input
                    .header_menu
                    .is_some_and(|menu| menu.source == panel.id)
                {
                    input.header_menu = None;
                }
                match result {
                    Ok(instance) => {
                        input.finish_duplicate(&mut workspace, panel, Some(instance), display);
                        save_at = Some(Instant::now());
                    }
                    Err(err) => {
                        eprintln!("could not duplicate game: {err}");
                        input.notice = Some((
                            format!("Could not duplicate game. {err}"),
                            Instant::now() + Duration::from_secs(5),
                        ));
                    }
                }
                input.sync_profiling(&workspace);
                window.request_redraw();
            }
            Event::UserEvent(UiEvent::AssetsChanged) => {
                if input.assets.poll() {
                    window.request_redraw();
                }
            }
            Event::UserEvent(UiEvent::ExplorerListed(id, request, result)) => {
                input.directory_listed(&mut workspace, id, request, result);
                save_at = Some(Instant::now() + SAVE_DELAY);
                window.request_redraw();
            }
            Event::UserEvent(UiEvent::ProjectRead(id, projects)) => {
                input.project_read(&mut workspace, id, projects, display);
                input.sync_assets(&workspace);
                input.sync_level_editor(&workspace);
                input.sync_profiling(&workspace);
                save_at = Some(Instant::now() + SAVE_DELAY);
                window.request_redraw();
            }
            Event::MainEventsCleared => {
                if input.fullscreen.is_some() && fullscreen_window.exited(&window) {
                    input.leave_fullscreen(&workspace, window_focused);
                }
                input.flush_seek(&workspace, false);
                workspace.cleanup();
                if save_at.is_some_and(|at| Instant::now() >= at) {
                    save_board(path, &workspace.board, &mut saved);
                    save_at = None;
                }
                if redraw_at.is_some_and(|at| Instant::now() >= at) {
                    redraw_at = None;
                    window.request_redraw();
                }
                *control = input.wait(save_at, redraw_at);
            }
            Event::RedrawRequested(_) if !occluded => {
                let (frame, next) = input.frame(&workspace, display);
                redraw_at = next;
                render.submit(frame);
            }
            _ => {}
        }
        if before_fullscreen != input.fullscreen_game() {
            fullscreen_window.set_playtest(&window, input.fullscreen.is_some());
            workspace.sync_sizes(display, input.fullscreen_game());
            window.request_redraw();
        }
    });
    save_board(path, &workspace.board, &mut saved);
    workspace.finish();
    render.finish().map_err(|err| -> Box<dyn Error> { err })
}

#[cfg(test)]
mod tests {
    use super::board::Transport;
    use super::*;
    use engine::embedded::{EditorEvent, TimelineStatus};
    use engine::timeline::{Frame, TimelineCommand};
    use winit::event::{ElementState, ModifiersState, VirtualKeyCode};

    #[test]
    fn game_shortcuts_route_to_one_bridge_without_leaking_into_gameplay() {
        let (first, first_events) = Bridge::with_test_input();
        let (second, second_events) = Bridge::with_test_input();
        let mut input = Interaction {
            modifiers: ModifiersState::ALT,
            ..Interaction::default()
        };
        input.game_key(&first, VirtualKeyCode::P, ElementState::Pressed);
        input.game_key(&first, VirtualKeyCode::P, ElementState::Pressed);
        input.game_key(&first, VirtualKeyCode::P, ElementState::Released);
        assert!(matches!(
            first_events.try_recv(),
            Ok(EditorEvent::Timeline(TimelineCommand::TogglePause))
        ));
        assert!(first_events.try_recv().is_err());
        assert!(second_events.try_recv().is_err());
        input.modifiers = ModifiersState::empty();
        input.game_key(&second, VirtualKeyCode::A, ElementState::Pressed);
        input.game_key(&second, VirtualKeyCode::A, ElementState::Released);
        assert!(matches!(
            second_events.try_recv(),
            Ok(EditorEvent::Key(VirtualKeyCode::A, ElementState::Pressed))
        ));
        assert!(matches!(
            second_events.try_recv(),
            Ok(EditorEvent::Key(VirtualKeyCode::A, ElementState::Released))
        ));
        assert!(first_events.try_recv().is_err());
    }

    #[test]
    fn the_play_button_resumes_live_only_at_the_paused_tip() {
        let frame = Some(Frame { id: 2, at_ms: 100 });
        let paused_at_tip = TimelineStatus {
            cursor: frame,
            tip: frame,
            paused: true,
            ..TimelineStatus::default()
        };
        assert!(paused_at_tip.play_resumes_live());
        for status in [
            TimelineStatus {
                paused: false,
                ..paused_at_tip
            },
            TimelineStatus {
                playing: true,
                ..paused_at_tip
            },
            TimelineStatus {
                cursor: Some(Frame { id: 1, at_ms: 50 }),
                ..paused_at_tip
            },
            TimelineStatus {
                detached_bookmark: Some(1),
                ..paused_at_tip
            },
            TimelineStatus {
                cursor: None,
                tip: None,
                ..paused_at_tip
            },
        ] {
            assert!(!status.play_resumes_live());
        }
    }

    #[test]
    fn take_over_enables_only_for_a_paused_checkpoint_behind_the_tip() {
        let first = Frame { id: 1, at_ms: 0 };
        let last = Frame { id: 2, at_ms: 100 };
        let history = TimelineStatus {
            cursor: Some(first),
            tip: Some(last),
            paused: true,
            ..TimelineStatus::default()
        };
        assert_eq!(
            dock_command(Transport::TakeOver, history),
            Some(TimelineCommand::ResumeLive)
        );
        assert_eq!(
            dock_command(
                Transport::TakeOver,
                TimelineStatus {
                    cursor: Some(last),
                    ..history
                }
            ),
            None
        );
        assert_eq!(
            dock_command(
                Transport::TakeOver,
                TimelineStatus {
                    paused: false,
                    ..history
                }
            ),
            None
        );
    }

    #[test]
    fn disabling_one_bridge_leaves_another_bridge_receiving_controls() {
        let (first, first_events) = Bridge::with_test_input();
        let (second, second_events) = Bridge::with_test_input();
        first.toggle_lifecycle();
        first.send(EditorEvent::Timeline(TimelineCommand::TogglePause));
        second.send(EditorEvent::Timeline(TimelineCommand::TogglePause));
        assert_eq!(first.lifecycle(), Lifecycle::Disabling);
        assert_eq!(second.lifecycle(), Lifecycle::Enabled);
        assert!(first_events.try_recv().is_err());
        assert!(matches!(
            second_events.try_recv(),
            Ok(EditorEvent::Timeline(TimelineCommand::TogglePause))
        ));
        first.finish_disable(None, None);
        assert_eq!(first.snapshot().phase, Phase::Disabled);
        assert!(second.snapshot().connected);
    }
}
