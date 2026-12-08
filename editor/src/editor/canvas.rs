mod audio;
mod blit;
mod cables;
mod panels;
pub(super) mod ui;

use audio::{draw_clip2midi, draw_metronome, draw_midi, draw_recorder, draw_sampler, draw_tuner};
use blit::GameBlit;
use cables::{draw_cable_drag, draw_cables, draw_panel_ports};
use panels::{
    draw_asset_panel, draw_bookmark_popup, draw_explorer, draw_game, draw_grip, draw_level_editor,
    draw_panel_menu, draw_reset_prompt, draw_target_button, draw_target_drag, draw_target_menu,
    draw_timeline, fit_label, pixel_rect,
};

use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
    mpsc::{self, Receiver, Sender},
};

use engine::embedded::{PreviewFrame, TimelineStatus};
use engine::gpu_timer::{GpuTimer, TimestampReadback};
use engine::graphics::{Color, GpuRenderer2d, Image, ImageRect, Renderer2d};
use engine::surface::SurfaceSize;
use engine::tilesets::Tilesets;
use engine::ui::Rect;
use pixels::{Pixels, PixelsContext, wgpu};

use super::audio::AudioChrome;
use super::board::{
    Board, Bounds, Panel, PanelMenu, PanelWindow, Point, TITLE_HEIGHT, TimelineResetLayout,
    Transport, WindowId, fullscreen_exit_button, viewport,
};
use super::explorer::Explorer;
use super::profiler::{self, FrameKey, Histories, History};
use super::render::Preview;
use super::text::{Style, TextRenderer};
use super::Phase;
use super::{art, bookmarks, level, target};

pub(super) const CANVAS: Color = [235, 229, 216, 255];
pub(super) const GRID: Color = [210, 201, 183, 255];
pub(super) const PAPER: Color = [253, 249, 238, 255];
pub(super) const HEADER: Color = [242, 235, 220, 255];
pub(super) const INK: Color = [18, 24, 20, 255];
pub(super) const MUTED: Color = [49, 57, 45, 255];
pub(super) const BORDER: Color = [179, 172, 154, 255];
pub(super) const GREEN: Color = [18, 49, 33, 255];
pub(super) const GREEN_LIGHT: Color = [224, 234, 213, 255];
pub(super) const RED: Color = [110, 35, 25, 255];
pub(super) const BLACK: Color = [14, 19, 19, 255];
pub(super) const WHITE: Color = [251, 246, 230, 255];

#[derive(Clone, Copy)]
pub(super) struct PixelGrid {
    logical: SurfaceSize,
    surface: SurfaceSize,
    scale: Point,
}

impl PixelGrid {
    fn new(logical: SurfaceSize, surface: SurfaceSize) -> Self {
        Self {
            logical,
            surface,
            scale: Point::new(
                f64::from(surface.width) / f64::from(logical.width),
                f64::from(surface.height) / f64::from(logical.height),
            ),
        }
    }

    // Snap edges independently so adjacent fills share the same physical edge.
    pub(super) fn snap(self, bounds: Bounds) -> Bounds {
        let x = (bounds.x * self.scale.x).round();
        let y = (bounds.y * self.scale.y).round();
        Bounds::new(
            x,
            y,
            (bounds.right() * self.scale.x).round() - x,
            (bounds.bottom() * self.scale.y).round() - y,
        )
    }

    pub(super) fn horizontal_rule(self, bounds: Bounds) -> Bounds {
        let mut pixels = self.snap(bounds);
        pixels.w = pixels.w.max(1.0);
        pixels.h = stroke_pixels(bounds.h * self.scale.y);
        pixels
    }

    pub(super) fn vertical_rule(self, bounds: Bounds) -> Bounds {
        let mut pixels = self.snap(bounds);
        pixels.w = stroke_pixels(bounds.w * self.scale.x);
        pixels.h = pixels.h.max(1.0);
        pixels
    }

    fn logical_bounds(self, physical: Bounds) -> Bounds {
        Bounds::new(
            physical.x / self.scale.x,
            physical.y / self.scale.y,
            physical.w / self.scale.x,
            physical.h / self.scale.y,
        )
    }

    fn panel(self, board: &Board, panel: &PanelWindow) -> PanelPixels {
        let bounds = panel.chrome_bounds();
        let outer = self.snap(board.project(bounds));
        let border_x = stroke_pixels(board.zoom * self.scale.x);
        let border_y = stroke_pixels(board.zoom * self.scale.y);
        let interior = Bounds::new(
            outer.x + border_x,
            outer.y + border_y,
            (outer.w - border_x * 2.0).max(0.0),
            (outer.h - border_y * 2.0).max(0.0),
        );
        let body_y = (board
            .screen_at(Point::new(bounds.x, bounds.y + TITLE_HEIGHT))
            .y
            * self.scale.y)
            .round()
            .clamp(interior.y, interior.bottom());
        PanelPixels {
            outer,
            interior,
            header: Bounds::new(interior.x, interior.y, interior.w, body_y - interior.y),
            body: Bounds::new(interior.x, body_y, interior.w, interior.bottom() - body_y),
        }
    }

    fn visible_regions(
        self,
        chrome: &Chrome,
        panel: WindowId,
        area: Bounds,
        extra_cover: Option<Bounds>,
    ) -> Vec<Bounds> {
        let Some(region) = area.intersect(viewport(self.surface)) else {
            return Vec::new();
        };
        let covers = chrome
            .board
            .windows()
            .skip_while(|window| window.id != panel)
            .skip(1)
            .map(|window| chrome.board.project(window.chrome_bounds()))
            .chain(PanelMenu::new(self.logical).covers(chrome.menu_open))
            .chain(chrome.target_menu.as_ref().map(|menu| menu.bounds))
            .chain(chrome.header_menu.map(|menu| menu.bounds))
            .chain(
                chrome
                    .bookmark_popup
                    .as_ref()
                    .map(|(layout, _)| layout.bounds),
            )
            .chain(chrome.reset_prompt.map(|layout| layout.bounds))
            .chain(extra_cover);
        covers
            .map(|cover| self.snap(cover))
            .fold(vec![region], |regions, cover| {
                if regions
                    .iter()
                    .any(|region| region.intersect(cover).is_some())
                {
                    regions
                        .into_iter()
                        .flat_map(|region| region.excluding(cover))
                        .collect()
                } else {
                    regions
                }
            })
    }
}

fn stroke_pixels(thickness: f64) -> f64 {
    thickness.round().max(1.0)
}

struct PanelPixels {
    outer: Bounds,
    interior: Bounds,
    header: Bounds,
    body: Bounds,
}

#[derive(Clone, PartialEq)]
pub(super) struct GameChrome {
    pub phase: Phase,
    pub connected: bool,
    pub frame_size: Option<SurfaceSize>,
    pub master_volume: Option<u8>,
    pub timeline: TimelineStatus,
    pub error: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct FullscreenChrome {
    pub game: WindowId,
    pub show_exit: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Chrome {
    pub board: Board,
    pub size: SurfaceSize,
    pub games: BTreeMap<WindowId, GameChrome>,
    pub focus: Option<WindowId>,
    pub hovered: Option<(WindowId, Transport)>,
    pub drag_ms: Option<(WindowId, u64)>,
    pub dock_target: Option<WindowId>,
    pub menu_open: bool,
    pub target_menu: Option<target::Menu>,
    pub header_menu: Option<target::HeaderMenu>,
    pub notice: Option<String>,
    pub bookmark_popup: Option<(bookmarks::Layout, bookmarks::Popup)>,
    pub reset_prompt: Option<TimelineResetLayout>,
    pub levels: BTreeMap<WindowId, level::View>,
    pub picked_tile: Option<art::Pick>,
    pub level_tilesets: BTreeMap<WindowId, Arc<Tilesets>>,
    pub assets: BTreeMap<WindowId, art::AssetView>,
    pub audio: AudioChrome,
    pub explorers: BTreeMap<WindowId, Explorer>,
    pub active_explorer: Option<WindowId>,
    pub fullscreen: Option<FullscreenChrome>,
}

pub(super) struct Submission {
    pub presented: BTreeMap<WindowId, u64>,
    #[cfg(target_os = "macos")]
    shared_previews: Vec<Arc<PreviewFrame>>,
    timestamps: Option<(Vec<FrameKey>, TimestampReadback)>,
}

pub struct Canvas {
    ui: GpuRenderer2d,
    feedback: GpuRenderer2d,
    text: TextRenderer,
    previews: BTreeMap<WindowId, GameBlit>,
    format: wgpu::TextureFormat,
    drawn: Option<(Chrome, SurfaceSize, Vec<(WindowId, u64)>)>,
    pending_gpu: Arc<AtomicUsize>,
    gpu_timer: Option<GpuTimer>,
    gpu_results: Receiver<(FrameKey, Option<u64>)>,
    gpu_sender: Sender<(FrameKey, Option<u64>)>,
}

impl Canvas {
    pub fn new(pixels: &Pixels) -> Self {
        let format = pixels.surface_texture_format();
        let context = pixels.context();
        let device = &context.device;
        let (gpu_sender, gpu_results) = mpsc::channel();
        Self {
            ui: GpuRenderer2d::new(device, format),
            feedback: GpuRenderer2d::new(device, format),
            text: TextRenderer::new(device, format),
            previews: BTreeMap::new(),
            format,
            drawn: None,
            pending_gpu: Arc::new(AtomicUsize::new(0)),
            gpu_timer: GpuTimer::new(device, &context.queue),
            gpu_results,
            gpu_sender,
        }
    }

    pub fn encode(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        context: &PixelsContext,
        chrome: &Chrome,
        surface: SurfaceSize,
        drag: Option<target::Drag>,
        cable_drag: Option<&target::CableDrag>,
        frames: &BTreeMap<WindowId, Preview>,
        histories: &Histories,
        profile_keys: Vec<FrameKey>,
    ) -> Submission {
        let grid = PixelGrid::new(chrome.size, surface);
        let revisions: Vec<_> = histories
            .iter()
            .map(|(&id, (_, history))| (id, history.revision))
            .collect();
        if self
            .drawn
            .as_ref()
            .is_none_or(|(previous, size, revision)| {
                previous != chrome || *size != surface || *revision != revisions
            })
        {
            self.ui.begin_frame(surface);
            self.text.begin_frame(chrome.size, surface);
            draw_board(&mut self.ui, &mut self.text, chrome, grid, histories);
            self.drawn = Some((chrome.clone(), surface, revisions));
        }
        self.previews.retain(|id, _| frames.contains_key(id));
        let mut visible_previews = Vec::new();
        for (&id, frame) in frames {
            let (area, visible) = if let Some(fullscreen) = chrome.fullscreen {
                if fullscreen.game != id {
                    continue;
                }
                let area = viewport(surface);
                let visible = if fullscreen.show_exit {
                    area.excluding(grid.snap(fullscreen_exit_button(chrome.size)))
                } else {
                    vec![area]
                };
                (area, visible)
            } else {
                let Some(window) = chrome.board.window(id) else {
                    continue;
                };
                let area = grid.panel(&chrome.board, window).body;
                let grip = chrome
                    .board
                    .dock_group(id)
                    .is_none()
                    .then(|| chrome.board.project(window.bounds.grip()));
                (area, grid.visible_regions(chrome, id, area, grip))
            };
            if visible.is_empty() {
                if let Some(preview) = self.previews.get_mut(&id) {
                    preview.clear();
                }
                continue;
            }
            let preview = self
                .previews
                .entry(id)
                .or_insert_with(|| GameBlit::new(&context.device, self.format));
            preview.upload(context, &frame.frame);
            preview.place(&context.queue, area, surface, frame.blur);
            visible_previews.push((id, visible));
        }
        let timestamps = (!profile_keys.is_empty())
            .then(|| {
                self.gpu_timer
                    .as_ref()?
                    .begin(encoder)
                    .map(|readback| (profile_keys, readback))
            })
            .flatten();
        self.ui
            .render(encoder, target, &context.device, &context.queue);
        self.text
            .render(encoder, target, &context.device, &context.queue);
        let mut presented = BTreeMap::new();
        #[cfg(target_os = "macos")]
        let mut shared_previews = Vec::new();
        for (id, visible) in visible_previews {
            let preview = &self.previews[&id];
            preview.draw(encoder, target, &visible);
            if let Some(stamp) = preview.frame().and_then(|frame| frame.stamp) {
                presented.insert(id, stamp);
            }
            #[cfg(target_os = "macos")]
            if let Some(frame) = preview.frame()
                && frame.surface.is_some()
            {
                shared_previews.push(frame.clone());
            }
        }
        if drag.is_some() || cable_drag.is_some() {
            self.feedback.begin_frame(surface);
            if let Some(drag) = drag {
                draw_target_drag(&mut self.feedback, chrome, grid, drag);
            }
            if let Some(cable_drag) = cable_drag {
                draw_cable_drag(&mut self.feedback, chrome, grid, cable_drag);
            }
            self.feedback
                .render_overlay(encoder, target, &context.device, &context.queue);
        }
        if let Some((timer, (_, readback))) = self.gpu_timer.as_ref().zip(timestamps.as_ref()) {
            timer.end(encoder, readback);
        }
        Submission {
            presented,
            #[cfg(target_os = "macos")]
            shared_previews,
            timestamps,
        }
    }

    pub fn after_submit(&self, _context: &PixelsContext, submission: Submission) {
        if let Some((keys, timestamps)) = submission.timestamps {
            let pending = self.pending_gpu.clone();
            let sender = self.gpu_sender.clone();
            pending.fetch_add(1, Ordering::Relaxed);
            timestamps.map(move |elapsed| {
                for key in keys {
                    let _ = sender.send((key, elapsed));
                }
                pending.fetch_sub(1, Ordering::Relaxed);
            });
        }
        #[cfg(target_os = "macos")]
        if !submission.shared_previews.is_empty() {
            let frames = submission.shared_previews;
            let pending = self.pending_gpu.clone();
            pending.fetch_add(1, Ordering::Relaxed);
            // Retain the IOSurface until the editor has finished sampling it.
            _context.queue.on_submitted_work_done(move || {
                drop(frames);
                pending.fetch_sub(1, Ordering::Relaxed);
            });
        }
    }

    pub fn take_gpu_profiles(&self) -> impl Iterator<Item = (FrameKey, Option<u64>)> + '_ {
        self.gpu_results.try_iter()
    }

    pub fn poll_gpu(&self, pixels: &Pixels) -> bool {
        if self.pending_gpu.load(Ordering::Relaxed) != 0 {
            pixels.context().device.poll(wgpu::Maintain::Poll);
        }
        self.pending_gpu.load(Ordering::Relaxed) != 0
    }
}

pub(super) struct Painter<'a> {
    pub(super) gfx: &'a mut dyn Renderer2d,
    pub(super) text: &'a mut TextRenderer,
    pub(super) text_clips: Vec<Bounds>,
    pub(super) grid: PixelGrid,
    pub(super) board: &'a Board,
}

impl Painter<'_> {
    pub(super) fn pixel_fill(&mut self, bounds: Bounds, color: Color) {
        if let Some(rect) = bounds.intersect(viewport(self.grid.surface)) {
            self.gfx.fill_rect(
                Rect::new(rect.x as u32, rect.y as u32, rect.w as u32, rect.h as u32),
                color,
            );
        }
    }

    pub(super) fn screen_fill(&mut self, bounds: Bounds, color: Color) {
        self.pixel_fill(self.grid.snap(bounds), color);
    }

    pub(super) fn fill(&mut self, bounds: Bounds, color: Color) {
        self.screen_fill(self.board.project(bounds), color);
    }

    pub(super) fn image(&mut self, image: &Arc<Image>, source: Rect, dest: Bounds, clip: Bounds) {
        let dest = self.grid.snap(self.board.project(dest));
        let clip = self.grid.snap(self.board.project(clip));
        if let Some(clip) = clip.intersect(viewport(self.grid.surface)) {
            self.gfx.draw_image(
                image,
                source,
                ImageRect::new(dest.x as i32, dest.y as i32, dest.w as u32, dest.h as u32),
                pixel_rect(clip),
            );
        }
    }

    pub(super) fn horizontal_rule(&mut self, bounds: Bounds, color: Color) {
        self.pixel_fill(self.grid.horizontal_rule(self.board.project(bounds)), color);
    }

    pub(super) fn vertical_rule(&mut self, bounds: Bounds, color: Color) {
        self.pixel_fill(self.grid.vertical_rule(self.board.project(bounds)), color);
    }

    pub(super) fn screen_text(&mut self, point: Point, text: &str, color: Color, style: Style) {
        self.text
            .draw(point, text, style, style.size(), color, &self.text_clips);
    }

    pub(super) fn text(&mut self, point: Point, text: &str, color: Color, style: Style) {
        self.board_text(point, text, color, style, style.size());
    }

    pub(super) fn text_width(&self, text: &str, style: Style) -> f64 {
        self.text.measure(text, style, style.size()).x
    }

    pub(super) fn board_text(&mut self, point: Point, label: &str, color: Color, style: Style, size: f64) {
        self.text.draw(
            self.board.screen_at(point),
            label,
            style,
            size * self.board.zoom,
            color,
            &self.text_clips,
        );
    }

    pub(super) fn centered_text(
        &mut self,
        bounds: Bounds,
        label: &str,
        color: Color,
        style: Style,
    ) {
        if bounds.w <= 6.0 || bounds.h <= 2.0 || label.is_empty() {
            return;
        }
        let metrics = self.text.measure(label, style, style.size());
        let fit = ((bounds.w - 6.0) / metrics.x)
            .min((bounds.h - 2.0) / metrics.y)
            .min(1.0);
        let point = Point::new(
            bounds.x + (bounds.w - metrics.x * fit) / 2.0,
            bounds.y + (bounds.h - metrics.y * fit) / 2.0,
        );
        self.board_text(point, label, color, style, style.size() * fit);
    }

    pub(super) fn icon(&mut self, bounds: Bounds, rows: [u8; 7], color: Color) {
        let x = bounds.x + (bounds.w - 14.0) / 2.0;
        let y = bounds.y + (bounds.h - 14.0) / 2.0;
        for (row, bits) in rows.into_iter().enumerate() {
            for column in 0..7 {
                if bits & (1 << (6 - column)) != 0 {
                    self.fill(
                        Bounds::new(x + f64::from(column) * 2.0, y + row as f64 * 2.0, 2.0, 2.0),
                        color,
                    );
                }
            }
        }
    }
}

fn draw_board(
    gfx: &mut dyn Renderer2d,
    text: &mut TextRenderer,
    chrome: &Chrome,
    grid: PixelGrid,
    histories: &Histories,
) {
    let board = &chrome.board;
    let width = f64::from(chrome.size.width);
    let height = f64::from(chrome.size.height);
    let screen = viewport(chrome.size);
    let mut paint = Painter {
        gfx,
        text,
        text_clips: Vec::new(),
        grid,
        board,
    };
    if let Some(fullscreen) = chrome.fullscreen {
        paint.screen_fill(screen, BLACK);
        if fullscreen.show_exit {
            let button = fullscreen_exit_button(chrome.size);
            paint.screen_fill(button, HEADER);
            paint.text_clips.push(screen);
            let label = "Exit fullscreen";
            let x = button.x + (button.w - paint.text_width(label, Style::Label)) / 2.0;
            paint.screen_text(Point::new(x, button.y + 6.0), label, INK, Style::Label);
        }
        return;
    }
    paint.screen_fill(screen, CANVAS);
    let spacing = (24.0 * board.zoom).max(10.0);
    let mut y = board.pan.y.rem_euclid(spacing);
    while y < height {
        let mut x = board.pan.x.rem_euclid(spacing);
        while x < width {
            paint.screen_fill(Bounds::new(x, y, 1.6, 1.6), GRID);
            x += spacing;
        }
        y += spacing;
    }

    draw_cables(&mut paint);

    for panel in board.windows() {
        if panel.kind() == Panel::LevelEditor {
            draw_level_editor(&mut paint, panel, chrome, screen);
            continue;
        }
        let bounds = panel.bounds;
        let dock = board.dock_group(panel.id);
        let shadow = match dock {
            Some((game, _)) if game == panel.id => board.dock_bounds(game),
            Some(_) => None,
            None => Some(bounds),
        };
        if let Some(shadow) = shadow {
            paint.fill(shadow.translated(super::board::PANEL_SHADOW), GRID);
        }
        let pixels = grid.panel(board, panel);
        paint.pixel_fill(
            pixels.outer,
            if dock.is_some()
                || board
                    .windows()
                    .next_back()
                    .is_some_and(|front| front.id == panel.id)
            {
                GREEN
            } else {
                BORDER
            },
        );
        paint.pixel_fill(pixels.interior, PAPER);
        paint.pixel_fill(pixels.header, HEADER);
        paint.text_clips = grid
            .visible_regions(chrome, panel.id, pixels.outer, None)
            .into_iter()
            .map(|bounds| grid.logical_bounds(bounds))
            .collect();
        match panel.kind() {
            Panel::Game => draw_game(
                &mut paint,
                panel,
                chrome.games.get(&panel.id),
                chrome.focus == Some(panel.id),
                pixels.body,
                board.picker(panel.id).is_some(),
            ),
            Panel::Timeline => draw_timeline(&mut paint, chrome, panel),
            Panel::Profiler => {
                let empty = History::default();
                let history = histories
                    .get(&panel.id)
                    .map_or(&empty, |(_, history)| history);
                profiler::draw(&mut paint, bounds, history, panel.attached_game().is_some())
            }
            Panel::LevelEditor => unreachable!(),
            Panel::TileAtlas | Panel::TextureInspector => {
                if let Some(view) = chrome.assets.get(&panel.id) {
                    draw_asset_panel(&mut paint, panel, view, chrome);
                }
            }
            Panel::Explorer => {
                if let Some(explorer) = chrome.explorers.get(&panel.id) {
                    draw_explorer(
                        &mut paint,
                        bounds,
                        explorer,
                        board.recent_projects(),
                        chrome.active_explorer == Some(panel.id),
                    );
                }
            }
            Panel::AudioRecorder => draw_recorder(&mut paint, panel, &chrome.audio),
            Panel::Clip2Midi => draw_clip2midi(&mut paint, panel, &chrome.audio),
            Panel::Midi => draw_midi(&mut paint, panel, &chrome.audio),
            Panel::Sampler => draw_sampler(&mut paint, panel, &chrome.audio),
            Panel::Metronome => draw_metronome(&mut paint, panel, &chrome.audio),
            Panel::Tuner => draw_tuner(&mut paint, panel, &chrome.audio),
        }
        if let Some(button) = panel.target_button() {
            draw_target_button(&mut paint, board, panel, button);
        }
        paint.centered_text(
            panel.close_button(),
            "×",
            if board.picker(panel.id).is_some()
                || chrome
                    .explorers
                    .get(&panel.id)
                    .is_some_and(|explorer| explorer.submitting)
            {
                BORDER
            } else {
                MUTED
            },
            Style::Label,
        );
        if panel.owner.is_none()
            && board.picker(panel.id).is_none()
            && (dock.is_none() || panel.kind() == Panel::Timeline)
        {
            draw_grip(&mut paint, bounds);
        }
        draw_panel_ports(&mut paint, chrome, panel);
    }
    if let Some(panel) = chrome.dock_target.and_then(|id| board.window(id)) {
        let bounds = panel.bounds;
        paint.horizontal_rule(
            Bounds::new(bounds.x, bounds.bottom() - 1.0, bounds.w, 4.0),
            GREEN,
        );
    }
    paint.text_clips = vec![screen];
    draw_panel_menu(&mut paint, chrome);
    if let Some(menu) = &chrome.target_menu {
        draw_target_menu(&mut paint, menu);
    }
    if let Some((layout, popup)) = &chrome.bookmark_popup {
        draw_bookmark_popup(&mut paint, *layout, popup);
    }
    if let Some(layout) = chrome.reset_prompt {
        draw_reset_prompt(&mut paint, layout);
    }
    if let Some(menu) = chrome.header_menu {
        paint.screen_fill(menu.bounds, BORDER);
        let bounds = Bounds::new(
            menu.bounds.x + 1.0,
            menu.bounds.y + 1.0,
            menu.bounds.w - 2.0,
            menu.bounds.h - 2.0,
        );
        paint.screen_fill(bounds, PAPER);
        paint.screen_text(
            Point::new(bounds.x + 10.0, bounds.y + 6.0),
            if menu.pending {
                "Duplicating…"
            } else {
                "Duplicate"
            },
            if menu.pending { MUTED } else { INK },
            Style::Label,
        );
    }
    if let Some(notice) = &chrome.notice {
        let width = screen.w.min(520.0).max(1.0);
        let bounds = Bounds::new((screen.w - width) / 2.0, 14.0, width, 30.0);
        paint.screen_fill(bounds, PAPER);
        let label = fit_label(&paint, notice, Style::Label, width - 22.0);
        paint.screen_text(
            Point::new(bounds.x + 10.0, bounds.y + 5.0),
            &label,
            RED,
            Style::Label,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_keep_their_physical_thickness_during_fractional_panning() {
        let logical = SurfaceSize::new(800, 600);
        for surface in [
            logical,
            SurfaceSize::new(1201, 901),
            SurfaceSize::new(1600, 1200),
        ] {
            let grid = PixelGrid::new(logical, surface);
            for pan in [0.1, 0.35, 0.6, 0.85] {
                let mut board = Board::default();
                board.pan = Point::new(pan, pan);
                board.zoom = 0.4;
                let horizontal = Bounds::new(40.0, 40.0, 20.0, 1.0);
                let vertical = Bounds::new(40.0, 40.0, 1.0, 20.0);
                assert_eq!(grid.horizontal_rule(board.project(horizontal)).h, 1.0);
                assert_eq!(grid.vertical_rule(board.project(vertical)).w, 1.0);
                board.zoom = 2.0;
                assert_eq!(
                    grid.horizontal_rule(board.project(horizontal)).h,
                    (2.0 * grid.scale.y).round()
                );
                assert_eq!(
                    grid.vertical_rule(board.project(vertical)).w,
                    (2.0 * grid.scale.x).round()
                );
            }
        }
    }

    #[test]
    fn a_higher_game_window_occludes_only_the_overlapping_preview() {
        let logical = SurfaceSize::new(800, 600);
        let grid = PixelGrid::new(logical, SurfaceSize::new(1600, 1200));
        let mut board = Board::default();
        board.pan = Point::new(0.6, 0.3);
        board.zoom = 0.6;
        let lower = board.add(Panel::Game, viewport(logical));
        let upper = board.add(Panel::Game, viewport(logical));
        board.set_bounds(lower, Bounds::new(50.0, 50.0, 600.0, 480.0));
        board.set_bounds(upper, Bounds::new(375.0, 100.0, 470.0, 370.0));
        let chrome = Chrome {
            board,
            size: logical,
            games: BTreeMap::new(),
            focus: None,
            hovered: None,
            drag_ms: None,
            dock_target: None,
            menu_open: false,
            target_menu: None,
            header_menu: None,
            notice: None,
            bookmark_popup: None,
            reset_prompt: None,
            levels: BTreeMap::new(),
            picked_tile: None,
            level_tilesets: BTreeMap::new(),
            assets: BTreeMap::new(),
            audio: AudioChrome::default(),
            explorers: BTreeMap::new(),
            active_explorer: None,
            fullscreen: None,
        };
        let panel = grid.panel(&chrome.board, chrome.board.window(lower).unwrap());
        let cover = grid.panel(&chrome.board, chrome.board.window(upper).unwrap());
        let visible = grid.visible_regions(&chrome, lower, panel.body, None);
        let draws_at = |x, y| visible.iter().any(|rect| rect.contains(Point::new(x, y)));
        assert_eq!(panel.body.y, panel.header.bottom());
        assert!(draws_at(panel.body.x, panel.body.y));
        assert!(!draws_at(panel.body.x - 1.0, panel.body.y));
        assert!(draws_at(cover.outer.x - 1.0, cover.outer.y + 1.0));
        assert!(!draws_at(cover.outer.x, cover.outer.y + 1.0));
    }
}
