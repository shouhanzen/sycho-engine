use engine::graphics::{Color, GpuRenderer2d, Renderer2d};

use super::super::board::{
    Bounds, PORT_NUB_RADIUS, PanelWindow, Point, PortEndpoint, viewport,
};
use super::super::panel::{PortDirection, SignalKind};
use super::super::target::CableDrag;
use super::super::text::Style;
use super::panels::pixel_rect;
use super::{BORDER, Chrome, GREEN, GREEN_LIGHT, PAPER, Painter, PixelGrid};

const MIDI_COLOR: Color = [166, 98, 22, 255];
const MIDI_LIGHT: Color = [247, 231, 196, 255];
const CLOCK_COLOR: Color = [58, 76, 122, 255];
const CLOCK_LIGHT: Color = [222, 228, 242, 255];
const CABLE_SHADOW: Color = [194, 186, 168, 255];
const CATENARY_A: f64 = 1.6;
const CABLE_SEGMENTS: usize = 36;

pub(super) fn signal_color(signal: SignalKind) -> Color {
    match signal {
        SignalKind::Audio => GREEN,
        SignalKind::Midi => MIDI_COLOR,
        SignalKind::Clock => CLOCK_COLOR,
    }
}

pub(super) fn signal_light(signal: SignalKind) -> Color {
    match signal {
        SignalKind::Audio => GREEN_LIGHT,
        SignalKind::Midi => MIDI_LIGHT,
        SignalKind::Clock => CLOCK_LIGHT,
    }
}

/// Draws all persistent board cables as catenary slack cords behind panels.
pub(super) fn draw_cables(paint: &mut Painter<'_>) {
    let board = paint.board;
    for cable in board.cables() {
        let Some(from_world) = board.port_position(&cable.from, PortDirection::Output) else {
            continue;
        };
        let Some(to_world) = board.port_position(&cable.to, PortDirection::Input) else {
            continue;
        };
        let Some(signal) = board.cable_signal(cable) else {
            continue;
        };
        let from = board.screen_at(from_world);
        let to = board.screen_at(to_world);
        draw_catenary_cable(
            paint.gfx,
            from,
            to,
            board.zoom,
            paint.grid,
            signal_color(signal),
            true,
        );
    }
}

/// Draws left/right I/O nub sockets and compact signal labels for a panel.
pub(super) fn draw_panel_ports(
    paint: &mut Painter<'_>,
    chrome: &Chrome,
    panel: &PanelWindow,
) {
    let board = paint.board;
    let spec = panel.kind().spec();
    if spec.inputs.is_empty() && spec.outputs.is_empty() {
        return;
    }
    let scale = paint.grid.scale.x.min(paint.grid.scale.y);
    let show_labels = board.zoom >= 0.55;
    let screen = viewport(paint.grid.surface);

    // Clip labels only against windows ABOVE this panel so labels outside the edge aren't cut off.
    let visible_screen = paint
        .grid
        .visible_regions(chrome, panel.id, screen, None);
    paint.text_clips = visible_screen
        .iter()
        .map(|bounds| paint.grid.logical_bounds(*bounds))
        .collect();

    for direction in [PortDirection::Input, PortDirection::Output] {
        for (def, world_pos) in panel.port_positions(direction) {
            let endpoint = PortEndpoint::new(panel.id, def.id);
            let connected = board.port_is_connected(&endpoint, direction);
            let screen_pos = board.screen_at(world_pos);
            let phys_pos = Point::new(
                screen_pos.x * paint.grid.scale.x,
                screen_pos.y * paint.grid.scale.y,
            );
            let radius = (PORT_NUB_RADIUS * board.zoom * scale).clamp(3.5, 11.0);
            let color = signal_color(def.signal);
            draw_nub_socket(paint.gfx, phys_pos, radius, color, connected, screen);

            if show_labels {
                let label_w = paint.text_width(def.label, Style::Caption);
                let pill_w = label_w + 8.0;
                let pill_h = 15.0;
                let gap = PORT_NUB_RADIUS + 4.0;
                let pill_x = match direction {
                    PortDirection::Input => world_pos.x - gap - pill_w,
                    PortDirection::Output => world_pos.x + gap,
                };
                let pill_y = world_pos.y - pill_h / 2.0;
                let pill = Bounds::new(pill_x, pill_y, pill_w, pill_h);
                let border = Bounds::new(pill.x - 1.0, pill.y - 1.0, pill.w + 2.0, pill.h + 2.0);
                paint.fill(border, if connected { color } else { BORDER });
                paint.fill(pill, if connected { signal_light(def.signal) } else { PAPER });
                paint.board_text(
                    Point::new(pill.x + 4.0, pill.y + 1.0),
                    def.label,
                    color,
                    Style::Caption,
                    Style::Caption.size(),
                );
            }
        }
    }
}

/// Draws the live dragged catenary cable and highlights compatible target nubs on the feedback layer.
pub(super) fn draw_cable_drag(
    gfx: &mut GpuRenderer2d,
    chrome: &Chrome,
    grid: PixelGrid,
    drag: &CableDrag,
) {
    let board = &chrome.board;
    let Some(anchor_world) = board.port_position(&drag.anchor, drag.direction) else {
        return;
    };
    let anchor_screen = board.screen_at(anchor_world);
    let target_screen = drag
        .hovered
        .as_ref()
        .and_then(|(ep, dir)| board.port_position(ep, *dir))
        .map(|world| board.screen_at(world))
        .unwrap_or(drag.pointer);

    let (from, to) = match drag.direction {
        PortDirection::Output => (anchor_screen, target_screen),
        PortDirection::Input => (target_screen, anchor_screen),
    };

    let color = signal_color(drag.signal);
    let light = signal_light(drag.signal);
    let scale = grid.scale.x.min(grid.scale.y);
    let screen = viewport(grid.surface);
    let target_dir = match drag.direction {
        PortDirection::Output => PortDirection::Input,
        PortDirection::Input => PortDirection::Output,
    };

    // Highlight every compatible destination nub on the board.
    for window in board.windows() {
        if window.id == drag.anchor.window || board.picker(window.id).is_some() {
            continue;
        }
        for (def, world_pos) in window.port_positions(target_dir) {
            if def.signal != drag.signal {
                continue;
            }
            let ep = PortEndpoint::new(window.id, def.id);
            let is_hovered = drag
                .hovered
                .as_ref()
                .is_some_and(|(h_ep, h_dir)| *h_ep == ep && *h_dir == target_dir);
            let s = board.screen_at(world_pos);
            let phys = Point::new(s.x * grid.scale.x, s.y * grid.scale.y);
            let outer_r = ((PORT_NUB_RADIUS + if is_hovered { 4.5 } else { 2.5 })
                * board.zoom
                * scale)
                .clamp(5.0, 16.0);
            draw_disc(gfx, phys, outer_r, if is_hovered { color } else { light }, screen);
            let inner_r = (PORT_NUB_RADIUS * board.zoom * scale).clamp(3.5, 11.0);
            draw_nub_socket(gfx, phys, inner_r, color, is_hovered, screen);
        }
    }

    draw_catenary_cable(gfx, from, to, board.zoom, grid, color, false);
}

fn draw_nub_socket(
    gfx: &mut dyn Renderer2d,
    center: Point,
    radius: f64,
    color: Color,
    connected: bool,
    clip: Bounds,
) {
    // Subtle paper halo so the socket pops against panel borders and dark wires.
    draw_disc(gfx, center, radius + 1.5, PAPER, clip);
    draw_disc(gfx, center, radius, color, clip);
    if !connected {
        draw_disc(gfx, center, (radius * 0.56).max(1.5), PAPER, clip);
        draw_disc(gfx, center, (radius * 0.22).max(1.0), color, clip);
    }
}

/// Draws a crisp rounded dot using three overlapping axis-aligned rectangles.
fn draw_disc(gfx: &mut dyn Renderer2d, center: Point, radius: f64, color: Color, clip: Bounds) {
    let r = radius.round().max(1.0);
    let inner = (r * 0.65).round().max(1.0);
    let rects = [
        Bounds::new(center.x - r, center.y - inner, r * 2.0, inner * 2.0),
        Bounds::new(center.x - inner, center.y - r, inner * 2.0, r * 2.0),
    ];
    for rect in rects {
        if let Some(vis) = rect.intersect(clip) {
            gfx.fill_rect(pixel_rect(vis), color);
        }
    }
}

/// Evaluates a drooping catenary slack cord from `from` (right output) to `to` (left input)
/// in screen space and strokes it cleanly on `gfx`.
fn draw_catenary_cable(
    gfx: &mut dyn Renderer2d,
    from: Point,
    to: Point,
    zoom: f64,
    grid: PixelGrid,
    color: Color,
    with_shadow: bool,
) {
    let scale = grid.scale.x.min(grid.scale.y);
    let thickness = (2.6 * zoom * scale).clamp(2.0, 6.0);
    let screen = viewport(grid.surface);
    let points = sample_catenary_points(from, to, zoom, grid);

    if with_shadow {
        let shadow_offset = (2.2 * scale).round().max(1.0);
        stroke_polyline(
            gfx,
            &points,
            Point::new(0.0, shadow_offset),
            thickness,
            CABLE_SHADOW,
            screen,
        );
    }
    stroke_polyline(gfx, &points, Point::new(0.0, 0.0), thickness, color, screen);
}

fn sample_catenary_points(
    from: Point,
    to: Point,
    zoom: f64,
    grid: PixelGrid,
) -> [Point; CABLE_SEGMENTS + 1] {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dist = dx.hypot(dy);
    // Natural slack: hangs looser when panels are close, pulls tauter as they stretch apart.
    let rest = (180.0 * zoom).max(1.0);
    let slack = (1.0 - (dist / (rest * 2.4)).min(1.0)).powi(2) * 52.0 * zoom;
    let gravity = (dist * 0.14).clamp(12.0 * zoom, 92.0 * zoom);
    let sag = slack + gravity;

    // Gentle rightward exit from outputs and leftward entry into inputs so cables never kink.
    let tangent = (28.0 * zoom).min(dist * 0.35 + 16.0 * zoom);
    let c0_x = from.x + tangent;
    let c1_x = to.x - tangent;
    let cosh_a = CATENARY_A.cosh();
    let denom = cosh_a - 1.0;

    let mut out = [Point::default(); CABLE_SEGMENTS + 1];
    for (i, slot) in out.iter_mut().enumerate() {
        let t = i as f64 / CABLE_SEGMENTS as f64;
        let inv = 1.0 - t;
        let x = inv * inv * inv * from.x
            + 3.0 * inv * inv * t * c0_x
            + 3.0 * inv * t * t * c1_x
            + t * t * t * to.x;
        let u = 2.0 * t - 1.0;
        let droop = (cosh_a - (CATENARY_A * u).cosh()) / denom;
        let y = inv * from.y + t * to.y + sag * droop;
        *slot = Point::new(x * grid.scale.x, y * grid.scale.y);
    }
    out
}

fn stroke_polyline(
    gfx: &mut dyn Renderer2d,
    points: &[Point],
    offset: Point,
    thickness: f64,
    color: Color,
    screen: Bounds,
) {
    let half = thickness * 0.5;
    let stride = (thickness * 0.45).max(1.0);
    for seg in points.windows(2) {
        let a = Point::new(seg[0].x + offset.x, seg[0].y + offset.y);
        let b = Point::new(seg[1].x + offset.x, seg[1].y + offset.y);
        let min_x = a.x.min(b.x) - half;
        let max_x = a.x.max(b.x) + half;
        let min_y = a.y.min(b.y) - half;
        let max_y = a.y.max(b.y) + half;
        if max_x < 0.0 || min_x > screen.w || max_y < 0.0 || min_y > screen.h {
            continue;
        }
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let len = dx.hypot(dy);
        let steps = (len / stride).ceil().max(1.0) as u32;
        for step in 0..=steps {
            let f = f64::from(step) / f64::from(steps);
            let x = (a.x + dx * f - half).round();
            let y = (a.y + dy * f - half).round();
            if let Some(rect) = Bounds::new(x, y, thickness, thickness).intersect(screen) {
                gfx.fill_rect(pixel_rect(rect), color);
            }
        }
    }
}
