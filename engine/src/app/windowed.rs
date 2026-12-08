use std::env;
use std::error::Error;
use std::sync::Arc;
use std::time::{Duration, Instant};

use pixels::{Pixels, PixelsBuilder, SurfaceTexture, wgpu::PresentMode};
use winit::dpi::{LogicalSize, PhysicalSize, Size};
use winit::event::{Event, WindowEvent};
use winit::event_loop::{ControlFlow, EventLoop};
use winit::window::{Window, WindowBuilder};

use crate::embedded::TimelineStatus;
use crate::input::InputFrame;
use crate::pixels_renderer::{PixelsRenderer2d, env_bool};
use crate::profiling::{FrameOutput, FrameTimings, Span, TraceCapture};
use crate::reload::{self, ProcessCommand};
use crate::surface::{DisplayMetrics, SurfaceSize};

use super::session::TimelineSession;
use super::{
    AppConfig, AppContext, FRAME_INTERVAL, TimelineGame, exit_for_command, sync_tiles, update_game,
};

/// Native window and presentation state for host-level applications.
struct WindowContext {
    window: Window,
    renderer: PixelsRenderer2d,
    app: AppContext,
}

impl WindowContext {
    fn resize(&mut self, size: PhysicalSize<u32>, scale_factor: f64, input: &mut InputFrame) {
        if size.width == 0 || size.height == 0 {
            return;
        }
        let size = SurfaceSize::new(size.width, size.height);
        self.app
            .set_display(DisplayMetrics::for_surface(size, scale_factor), input);
        if size != self.renderer.size()
            && let Err(err) = self.renderer.resize(size)
        {
            eprintln!("resize failed: {err}");
        }
        self.window.request_redraw();
    }
}

fn parse_present_mode(value: &str) -> Option<PresentMode> {
    match value.to_ascii_lowercase().as_str() {
        "auto" | "auto_vsync" | "vsync" => Some(PresentMode::AutoVsync),
        "auto_no_vsync" | "auto_novsync" | "no_vsync" | "novsync" => Some(PresentMode::AutoNoVsync),
        "fifo" => Some(PresentMode::Fifo),
        "mailbox" => Some(PresentMode::Mailbox),
        "immediate" => Some(PresentMode::Immediate),
        _ => None,
    }
}

fn create_app_context(
    config: &AppConfig,
    event_loop: &EventLoop<()>,
    logical_window: bool,
) -> Result<WindowContext, Box<dyn Error>> {
    let mut initial_size = config.desired_size;
    if config.clamp_to_monitor
        && let Some(monitor) = event_loop.primary_monitor()
    {
        let mut limit = SurfaceSize::new(monitor.size().width, monitor.size().height);
        if logical_window {
            limit = limit.to_logical(monitor.scale_factor());
        }
        initial_size.width = initial_size.width.min(limit.width);
        initial_size.height = initial_size.height.min(limit.height);
    }
    let initial_size = if logical_window {
        Size::Logical(LogicalSize::new(
            f64::from(initial_size.width),
            f64::from(initial_size.height),
        ))
    } else {
        Size::Physical(PhysicalSize::new(initial_size.width, initial_size.height))
    };
    let window = WindowBuilder::new()
        .with_title(config.title.clone())
        .with_inner_size(initial_size)
        .build(event_loop)?;

    let window_size = window.inner_size();
    let surface_size = SurfaceSize::new(window_size.width, window_size.height);

    let vsync = env_bool("ROLLOUT_HEADFUL_VSYNC");
    let present_mode = env::var("ROLLOUT_HEADFUL_PRESENT_MODE")
        .ok()
        .as_deref()
        .and_then(parse_present_mode);
    let build_pixels = |present_mode: Option<PresentMode>| -> Result<Pixels, pixels::Error> {
        let surface_texture = SurfaceTexture::new(surface_size.width, surface_size.height, &window);
        let mut pixels_builder =
            PixelsBuilder::new(surface_size.width, surface_size.height, surface_texture);
        if let Some(vsync) = vsync {
            pixels_builder = pixels_builder.enable_vsync(vsync);
        }
        if let Some(mode) = present_mode {
            pixels_builder = pixels_builder.present_mode(mode);
        }
        pixels_builder.build()
    };

    let pixels = if let Some(mode) = present_mode {
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_pixels(Some(mode)))) {
            Ok(res) => res?,
            Err(_) => {
                eprintln!(
                    "warning: requested present mode {:?} was not supported; falling back",
                    mode
                );
                build_pixels(None)?
            }
        }
    } else {
        build_pixels(None)?
    };

    let renderer = PixelsRenderer2d::new_auto(pixels, surface_size)?;
    let display = DisplayMetrics::for_surface(surface_size, window.scale_factor());
    Ok(WindowContext {
        window,
        renderer,
        app: AppContext::new(display),
    })
}

fn update_timeline_title(window: &Window, title: &str, status: TimelineStatus) {
    if let Some(cursor) = status.cursor.filter(|_| status.paused) {
        let mode = if status.playing { "playing" } else { "paused" };
        window.set_title(&format!(
            "{title} — timeline {mode} at {:.1}s (checkpoint {})",
            cursor.at_ms as f64 / 1000.0,
            cursor.id,
        ));
    } else {
        window.set_title(title);
    }
}

pub(super) fn run_windowed<G: TimelineGame + 'static>(
    config: AppConfig,
    mut game: G,
    mut session: Option<TimelineSession<G>>,
    mut trace: Option<TraceCapture>,
) -> Result<(), Box<dyn Error>> {
    let event_loop = EventLoop::new();
    let mut ctx = create_app_context(&config, &event_loop, G::LOGICAL_DISPLAY && trace.is_none())?;
    let mut state = match &mut session {
        Some(session) => session.start(&mut game, &mut ctx.app)?,
        None => game.init_state(&mut ctx.app),
    };
    let mut tiles = None;
    sync_tiles(&mut game, &state, &mut tiles, false, false)?;
    let overseer = reload::listen_for_overseer();
    let mut input = InputFrame::default();
    let mut last_frame = Instant::now();
    let mut next_redraw = last_frame;
    let mut exiting = false;
    let mut previous_status = None;

    event_loop.run(move |event, _, control_flow| {
        if matches!(event, Event::LoopDestroyed) {
            if !exiting {
                exit_for_command(session.as_mut(), &state, ProcessCommand::Stop);
            }
            game.shutdown(&state);
            if let Some(trace) = trace.take() {
                trace.finish(ctx.renderer.size());
            }
            return;
        }
        if exiting {
            return;
        }
        *control_flow = ControlFlow::WaitUntil(next_redraw);
        if let Event::WindowEvent { event, .. } = &event {
            let scroll_scale = if G::LOGICAL_DISPLAY {
                ctx.app.display().scale_factor
            } else {
                1.0
            };
            input.apply_window_event(event, scroll_scale);
        }

        if let Some(command) = overseer
            .as_ref()
            .and_then(|commands| commands.try_recv().ok())
        {
            if let Some(code) = exit_for_command(session.as_mut(), &state, command) {
                *control_flow = ControlFlow::ExitWithCode(code);
                exiting = true;
            }
            return;
        }

        if game.exit_requested()
            || matches!(
                event,
                Event::WindowEvent {
                    event: WindowEvent::CloseRequested,
                    ..
                }
            )
        {
            exit_for_command(session.as_mut(), &state, ProcessCommand::Stop);
            exiting = true;
            *control_flow = ControlFlow::Exit;
            return;
        }

        match &event {
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                ctx.resize(*size, ctx.window.scale_factor(), &mut input);
            }
            Event::WindowEvent {
                event:
                    WindowEvent::ScaleFactorChanged {
                        scale_factor,
                        new_inner_size,
                    },
                ..
            } => {
                ctx.resize(**new_inner_size, *scale_factor, &mut input);
            }
            Event::RedrawRequested(_) => {
                let now = Instant::now();
                if now < next_redraw {
                    return;
                }
                next_redraw = now + FRAME_INTERVAL;
                *control_flow = ControlFlow::WaitUntil(next_redraw);
                let dt = now.saturating_duration_since(last_frame);
                last_frame = now;
                if let Some(session) = &mut session {
                    session.advance_playback(&mut game, &mut state);
                }
                if let Err(err) = sync_tiles(&mut game, &state, &mut tiles, false, false) {
                    eprintln!("could not load active tile level: {err}");
                }
                let update = if session.as_ref().is_none_or(TimelineSession::is_live) {
                    let (_, update) = Span::measure(|| {
                        update_game(&mut game, &mut state, &mut input, dt, &mut ctx.app)
                    });
                    if let Some(session) = &mut session {
                        session.capture_frame(|| Arc::new(G::snapshot(&state).clone()));
                    }
                    Some(update)
                } else {
                    last_frame = Instant::now();
                    None
                };
                if update.is_some()
                    && let Err(err) = sync_tiles(&mut game, &state, &mut tiles, false, false)
                {
                    eprintln!("could not load active tile level: {err}");
                }
                let status = session.as_ref().map(TimelineSession::status);
                if let Some(status) = status {
                    if previous_status != Some(status) {
                        if status.paused || previous_status.is_none_or(|previous| previous.paused) {
                            update_timeline_title(&ctx.window, &config.title, status);
                        }
                        previous_status = Some(status);
                    }
                }
                let timeline_paused = status.is_some_and(|status| status.paused);
                let draw = match ctx
                    .renderer
                    .draw_frame(|gfx| Span::measure(|| game.render(&state, timeline_paused, gfx)).1)
                {
                    Ok(draw) => Some(draw),
                    Err(err) => {
                        eprintln!("draw failed: {err}");
                        None
                    }
                };
                let (result, present) = Span::measure(|| ctx.renderer.present());
                if let Err(err) = result {
                    eprintln!("present failed: {err}");
                }
                let timings = FrameTimings {
                    interval: dt,
                    update: update.map_or(Duration::ZERO, |span| span.elapsed),
                    draw: draw.map_or(Duration::ZERO, |span| span.elapsed),
                    output: FrameOutput::Present(present.elapsed),
                };
                if let Some(capture) = &mut trace
                    && capture.record_frame(now, update, draw, present, timings)
                {
                    let completed = trace
                        .take()
                        .expect("completed trace")
                        .finish(ctx.renderer.size());
                    *control_flow = ControlFlow::ExitWithCode(if completed { 0 } else { 1 });
                    exiting = true;
                }
                game.on_frame_timings(timings);
                input.clear_frame_transients();
            }
            Event::MainEventsCleared if Instant::now() >= next_redraw => {
                ctx.window.request_redraw()
            }
            _ => {}
        }
    });
}
