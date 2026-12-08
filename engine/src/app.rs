mod embedded;
mod session;
mod windowed;

use std::env;
use std::error::Error;
use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Serialize, de::DeserializeOwned};

use crate::embedded::{ADDRESS_ENV, GPU_PREVIEW_EXIT_CODE, GameLink};
use crate::graphics::Renderer2d;
pub use crate::input::InputFrame;
pub use crate::launch::{
    RecordingOptions, RunConfig, TimelineCli, TimelineConfig, parse_timeline_cli,
};
use crate::offscreen::GpuPreview;
use crate::profiling::{FrameTimings, ProfileConfig, TraceCapture};
use crate::reload::{self, ProcessCommand, RELOAD_EXIT_CODE};
use crate::surface::{DisplayMetrics, SurfaceSize};
use crate::tiles::{LoadedLevel, TileGrid, TileLevel};
use crate::tilesets::Tilesets;
use crate::timeline::{StateSchema, Timeline, TimelineWorker};

use self::embedded::run_embedded;
use self::session::{Playback, TimelineSession};
use self::windowed::run_windowed;

const FRAME_INTERVAL: Duration = Duration::from_nanos(16_666_667);

pub struct AppConfig {
    pub title: String,
    pub desired_size: SurfaceSize,
    pub clamp_to_monitor: bool,
}

/// The game-facing context shared by windowed and embedded rendering.
pub struct AppContext {
    /// The size in render pixels, kept for games that use pixel coordinates.
    pub surface_size: SurfaceSize,
    display: DisplayMetrics,
}

impl AppContext {
    pub fn new(display: DisplayMetrics) -> Self {
        Self {
            surface_size: display.render_size,
            display,
        }
    }

    pub fn for_pixels(size: SurfaceSize) -> Self {
        Self::new(DisplayMetrics::at_1x(size))
    }

    pub fn display(&self) -> DisplayMetrics {
        self.display
    }

    fn set_display(&mut self, display: DisplayMetrics, input: &mut InputFrame) {
        if self.display != display {
            input.mouse_pos = None;
        }
        *self = Self::new(display);
    }
}

pub trait GameApp {
    type State;

    /// Use logical points for pointer input and the requested standalone window size.
    const LOGICAL_DISPLAY: bool = false;

    fn init_state(&mut self, _ctx: &mut AppContext) -> Self::State;

    fn update_state(
        &mut self,
        state: &mut Self::State,
        input: &InputFrame,
        dt: Duration,
        _ctx: &mut AppContext,
    );

    fn render(&mut self, state: &Self::State, timeline_paused: bool, renderer: &mut dyn Renderer2d);

    /// Receives the engine's timings once the frame's CPU render work has completed.
    fn on_frame_timings(&mut self, _timings: FrameTimings) {}

    /// Live master volume advertised to the editor in percent.
    fn master_volume(&self, _state: &Self::State) -> Option<u8> {
        None
    }

    /// Apply a master volume adjustment, saving it when the user releases the slider.
    fn set_master_volume(&mut self, _state: &mut Self::State, _percent: u8, _commit: bool) {}

    fn exit_requested(&self) -> bool {
        false
    }

    fn shutdown(&mut self, _state: &Self::State) {}
}

/// Hooks for a game whose simulation can continue from a recorded snapshot.
pub trait TimelineGame: GameApp {
    type Snapshot: Clone + Send + Sync + Serialize + DeserializeOwned + 'static;
    type PreviewSnapshot: Send + 'static;
    const SCHEMA: StateSchema;

    fn snapshot(state: &Self::State) -> &Self::Snapshot;
    fn restore_state(&mut self, snapshot: Self::Snapshot) -> Self::State;

    fn tile_level(_state: &Self::State) -> Option<TileLevel> {
        None
    }

    fn set_tile_grid(&mut self, _grid: Option<Arc<TileGrid>>) {}

    fn set_tilesets(&mut self, _tilesets: Arc<Tilesets>) {}

    /// Attach any presentation data to the shared game snapshot for the editor renderer.
    fn preview_snapshot(
        &self,
        state: Arc<Self::Snapshot>,
        timeline_paused: bool,
    ) -> Self::PreviewSnapshot;

    fn draw_preview(snapshot: Self::PreviewSnapshot, renderer: &mut dyn Renderer2d);
}

pub fn run_game<G>(mut config: AppConfig, game: G, run: RunConfig) -> Result<(), Box<dyn Error>>
where
    G: TimelineGame + 'static,
{
    let embedded = env::var_os(ADDRESS_ENV).is_some();
    let (timeline, trace) = match run {
        RunConfig::Live { timeline } => (timeline, None),
        RunConfig::Profile => {
            let profile = ProfileConfig::from_env(config.desired_size);
            config.desired_size = profile.window_size;
            (None, Some(TraceCapture::new(profile)))
        }
    };
    let Some(options) = timeline else {
        if embedded {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the editor requires timeline recording",
            )
            .into());
        }
        return run_windowed(config, game, None, trace);
    };
    let (mut timeline, mut snapshot) = Timeline::open(&options.directory, G::SCHEMA)?;
    if !options.playback {
        timeline.warm_seek_index();
    }
    let playback = if options.playback {
        snapshot = Some(timeline.pause_at_start()?);
        let from_ms = timeline
            .position()
            .expect("playback starts at a checkpoint")
            .at_ms;
        timeline
            .next_frame()?
            .map(|next| Playback::new(from_ms, next))
    } else {
        if !embedded && let Some(latest) = timeline.resume_tip()? {
            snapshot = Some(latest);
        }
        None
    };
    println!("timeline: {}", options.directory.display());
    if let Some(cursor) = timeline.cursor() {
        println!("restored checkpoint {cursor}");
    }
    let editor = match GameLink::connect()? {
        Some((link, publisher)) => {
            match GpuPreview::new(publisher).and_then(|gpu| Ok(gpu.spawn(G::draw_preview)?)) {
                Ok(preview) => Some((link, preview)),
                Err(err) => {
                    eprintln!("could not initialize the editor GPU preview: {err}");
                    drop(link);
                    drop(timeline);
                    std::process::exit(GPU_PREVIEW_EXIT_CODE);
                }
            }
        }
        None => None,
    };
    if !options.playback {
        timeline.enable_retention()?;
    }
    let session = TimelineSession {
        paused: timeline.is_paused(),
        cursor: timeline.position(),
        tip: timeline.tip_position()?,
        clock_position: timeline.position().map_or(0, |frame| frame.at_ms),
        clock_start: Instant::now(),
        playback,
        bookmark_revision: timeline.bookmark_revision(),
        detached_bookmark: timeline.detached_bookmark(),
        writer: TimelineWorker::start(timeline)?,
        snapshot,
        capture_failed: false,
    };
    if let Some((editor, preview)) = editor {
        run_embedded(game, session, editor, preview)
    } else {
        run_windowed(config, game, Some(session), None)
    }
}

fn update_game<G: GameApp>(
    game: &mut G,
    state: &mut G::State,
    input: &mut InputFrame,
    dt: Duration,
    ctx: &mut AppContext,
) {
    let pointer = input.mouse_pos;
    if G::LOGICAL_DISPLAY {
        input.mouse_pos = pointer.and_then(|point| ctx.display().logical_pointer(point));
    }
    game.update_state(state, input, dt, ctx);
    input.mouse_pos = pointer;
}

fn exit_for_command<G: TimelineGame>(
    session: Option<&mut TimelineSession<G>>,
    state: &G::State,
    command: ProcessCommand,
) -> Option<i32> {
    match (
        command,
        session.map_or(Ok(()), |session| session.save(state)),
    ) {
        (ProcessCommand::Reload, Ok(())) => Some(RELOAD_EXIT_CODE),
        (ProcessCommand::Reload, Err(err)) => {
            reload::reject_reload(&err);
            None
        }
        (ProcessCommand::Stop, result) => {
            if let Err(err) = result {
                eprintln!("could not save final state: {err}");
            }
            Some(0)
        }
    }
}

fn sync_tiles<G: TimelineGame>(
    game: &mut G,
    state: &G::State,
    loaded: &mut Option<LoadedLevel>,
    reload: bool,
    embedded: bool,
) -> io::Result<()> {
    if let Some(spec) = G::tile_level(state) {
        if let Some(level) = loaded.as_mut().filter(|level| level.matches(spec)) {
            if reload {
                level.refresh()?;
                game.set_tile_grid(Some(level.grid()));
            }
            if level.poll_assets() {
                game.set_tilesets(Arc::clone(&level.tilesets));
            }
        } else {
            let level = LoadedLevel::load(spec, embedded)?;
            game.set_tilesets(Arc::clone(&level.tilesets));
            game.set_tile_grid(Some(level.grid()));
            *loaded = Some(level);
        }
    } else if loaded.take().is_some() {
        game.set_tile_grid(None);
        game.set_tilesets(Arc::default());
    }
    Ok(())
}
