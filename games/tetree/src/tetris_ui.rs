use engine::graphics::Renderer2d;
use engine::ui::{self, clip_rect_to_viewport};

use crate::background::draw_tile_background_in_viewport;
use crate::board_render::{CELL_SIZE, draw_board_cells_in_rect_clipped_with_owners};
use crate::tetris_core::TetrisCore;

mod menus;
mod pieces;
mod skilltree_routing;
mod skilltree_view;

use pieces::{draw_ghost_and_active_piece, draw_hold_panel, draw_next_panel};
pub use skilltree_view::{SkillTreeLayout, draw_skilltree, draw_skilltree_runtime};
pub(crate) use skilltree_view::{draw_skilltree_in_layout, skilltree_layout};
pub use menus::{
    GameOverMenuLayout, GameOverMenuView, MainMenuLayout, MainMenuView, PauseMenuLayout,
    PauseMenuView, SettingsMenuLayout, SettingsMenuView, SettingsSlider, draw_game_over_menu,
    draw_main_menu, draw_pause_menu,
};

const COLOR_PANEL_BG: [u8; 4] = [16, 16, 22, 255];
const COLOR_PANEL_BORDER: [u8; 4] = [40, 40, 55, 255];
const COLOR_PANEL_BORDER_DISABLED: [u8; 4] = [28, 28, 38, 255];
const BUTTON_HOVER_BRIGHTEN: f32 = 0.12;

pub const MAIN_MENU_TITLE: &str = "UNTITLED";

const PAUSE_BUTTON_SIZE: u32 = 44;
const PAUSE_BUTTON_MARGIN: u32 = 12;
const COLOR_PAUSE_ICON: [u8; 4] = [235, 235, 245, 255];
const COLOR_DEPTH_LOCKED: [u8; 4] = [255, 188, 112, 255];
const COLOR_DEPTH_WALL_FILL: [u8; 4] = [24, 20, 16, 255];
const COLOR_DEPTH_WALL_BORDER: [u8; 4] = [120, 92, 62, 255];
const DEPTH_WALL_OVERLAY_ROWS: u32 = 2;

const COLOR_PAUSE_MENU_TEXT: [u8; 4] = [235, 235, 245, 255];
const COLOR_PAUSE_MENU_DIM: [u8; 4] = [0, 0, 0, 255];
const PAUSE_MENU_DIM_ALPHA: u8 = 170;
const COLOR_PAUSE_MENU_BG: [u8; 4] = [10, 10, 14, 255];
const COLOR_PAUSE_MENU_BORDER: [u8; 4] = [40, 40, 55, 255];

const PANEL_MARGIN: u32 = 16;
const PANEL_PADDING: u32 = 12;

const PREVIEW_GRID: u32 = 4;
const PREVIEW_CELL: u32 = 16;
const PREVIEW_SIZE: u32 = PREVIEW_GRID * PREVIEW_CELL;
const PREVIEW_GAP_Y: u32 = 10;

const LINE_CLEAR_FLASH_COLOR: [u8; 4] = [255, 255, 255, 255];

pub type Rect = ui::Rect;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiLayout {
    pub board: Rect,
    pub hold_panel: Rect,
    pub next_panel: Rect,
    pub pause_button: Rect,
}

pub fn compute_layout(
    width: u32,
    height: u32,
    board_w: u32,
    board_h: u32,
    next_len: usize,
) -> UiLayout {
    let board_pixel_width = board_w.saturating_mul(CELL_SIZE);
    let board_pixel_height = board_h.saturating_mul(CELL_SIZE);
    let board_x = width.saturating_sub(board_pixel_width) / 2;
    let board_y = height.saturating_sub(board_pixel_height) / 2;

    let board = Rect {
        x: board_x,
        y: board_y,
        w: board_pixel_width,
        h: board_pixel_height,
    };

    let panel_w = (PREVIEW_SIZE + PANEL_PADDING * 2).min(width);
    let hold_h = (PREVIEW_SIZE + PANEL_PADDING * 2).min(height);

    // Next panel height depends on queue length.
    let next_h_content = (next_len as u32)
        .saturating_mul(PREVIEW_SIZE)
        .saturating_add(
            (next_len as u32)
                .saturating_sub(1)
                .saturating_mul(PREVIEW_GAP_Y),
        );
    let next_h = (next_h_content + PANEL_PADDING * 2).min(height);

    // Prefer hold on the left of the board, next on the right. If there isn't space,
    // fall back to the opposite side.
    let space_left = board_x;
    let space_right = width.saturating_sub(board_x.saturating_add(board_pixel_width));

    let mut hold_x = 0;
    if space_left >= panel_w.saturating_add(PANEL_MARGIN) {
        hold_x = board_x.saturating_sub(PANEL_MARGIN + panel_w);
    } else if space_right >= panel_w.saturating_add(PANEL_MARGIN) {
        hold_x = board_x.saturating_add(board_pixel_width + PANEL_MARGIN);
    }

    let mut next_x = 0;
    if space_right >= panel_w.saturating_add(PANEL_MARGIN) {
        next_x = board_x.saturating_add(board_pixel_width + PANEL_MARGIN);
    } else if space_left >= panel_w.saturating_add(PANEL_MARGIN) {
        next_x = board_x.saturating_sub(PANEL_MARGIN + panel_w);
    }

    let hold_panel = Rect {
        x: hold_x,
        y: board_y,
        w: panel_w,
        h: hold_h,
    };

    let next_panel = Rect {
        x: next_x,
        y: board_y,
        w: panel_w,
        h: next_h.min(board_pixel_height),
    };

    let pause_size = PAUSE_BUTTON_SIZE.min(width).min(height);
    let pause_button = Rect {
        x: width.saturating_sub(PAUSE_BUTTON_MARGIN.saturating_add(pause_size)),
        y: PAUSE_BUTTON_MARGIN.min(height.saturating_sub(pause_size)),
        w: pause_size,
        h: pause_size,
    };

    UiLayout {
        board,
        hold_panel,
        next_panel,
        pause_button,
    }
}

/// Draw the Tetris world layers in the correct compositing order:
///
/// 1. **Background** - tile background/clear pass.
/// 2. **Board cells** – outline, grid dots, and locked cells (no full-screen clear).
/// 4. **Active piece + ghost** – drawn on top of the board.
///
/// The HUD/UI layer (#5) is handled separately by `draw_tetris_hud` so callers can
/// insert additional overlays between the world and HUD if needed.
pub fn draw_tetris_world(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
) -> UiLayout {
    draw_tetris_world_with_camera_offset(frame, width, height, state, 0)
}

pub fn draw_tetris_world_with_camera_offset(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
    world_offset_y_px: i32,
) -> UiLayout {
    let layout = tetris_layout(width, height, state);
    draw_tetris_world_in_layout(frame, width, height, state, layout, world_offset_y_px);
    layout
}

pub(crate) fn tetris_layout(width: u32, height: u32, state: &TetrisCore) -> UiLayout {
    let board = state.board();
    let board_h = board.len() as u32;
    let board_w = board.first().map(|row| row.len()).unwrap_or(0) as u32;
    compute_layout(width, height, board_w, board_h, state.next_queue().len())
}

pub(crate) fn draw_tetris_world_in_layout(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
    layout: UiLayout,
    world_offset_y_px: i32,
) {
    let board = state.board();
    let board_h = board.len() as u32;
    let board_w = board.first().map(|row| row.len()).unwrap_or(0) as u32;
    let world_offset_y_px = clamp_world_offset_y(layout.board, height, world_offset_y_px);
    let world_board_rect = offset_rect_y(layout.board, world_offset_y_px);

    // --- Layer 1: background ---
    draw_tile_background_in_viewport(
        frame,
        width,
        height,
        layout.board,
        state.background_depth_rows(),
        state.background_seed(),
        world_offset_y_px,
    );

    // --- Layer 2: board cells ---
    draw_board_cells_in_rect_clipped_with_owners(
        frame,
        board,
        Some(state.board_piece_ids()),
        world_board_rect,
        layout.board,
    );

    draw_line_clear_overlay(
        frame,
        width,
        height,
        world_board_rect,
        layout.board,
        board_w,
        board_h,
        state,
    );

    draw_depth_wall_overlay(
        frame,
        width,
        height,
        world_board_rect,
        layout.board,
        board_w,
        board_h,
        state,
    );

    // --- Layer 4: active piece + ghost ---
    draw_ghost_and_active_piece(
        frame,
        width,
        height,
        world_board_rect,
        layout.board,
        board_w,
        board_h,
        state,
    );
}

fn draw_line_clear_overlay(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    board_rect: Rect,
    viewport_rect: Rect,
    board_w: u32,
    board_h: u32,
    state: &TetrisCore,
) {
    if !state.is_line_clear_active() || board_w == 0 || board_h == 0 {
        return;
    }
    let rows = state.line_clear_rows();
    if rows.is_empty() {
        return;
    }

    let progress = state.line_clear_progress().clamp(0.0, 1.0);
    // Pulse to white and back during the clear-delay window.
    let pulse = 1.0 - (progress * 2.0 - 1.0).abs();
    let alpha = (70.0 + pulse * 160.0).round().clamp(0.0, 255.0) as u8;

    for &row in rows {
        if row >= board_h as usize {
            continue;
        }
        let inverted_y = board_h - 1 - row as u32;
        let pixel_y = board_rect.y + inverted_y * CELL_SIZE;
        for x in 0..board_w {
            let pixel_x = board_rect.x + x * CELL_SIZE;
            let cell_rect = Rect::new(pixel_x, pixel_y, CELL_SIZE, CELL_SIZE);
            let Some(clipped) = clip_rect_to_viewport(cell_rect, viewport_rect) else {
                continue;
            };
            blend_rect(
                frame,
                width,
                height,
                clipped.x,
                clipped.y,
                clipped.w,
                clipped.h,
                LINE_CLEAR_FLASH_COLOR,
                alpha,
            );
        }
    }
}

fn draw_depth_wall_overlay(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    board_rect: Rect,
    viewport_rect: Rect,
    board_w: u32,
    board_h: u32,
    state: &TetrisCore,
) {
    if !state.depth_progress_paused() || board_w == 0 || board_h == 0 {
        return;
    }

    let wall_rows = DEPTH_WALL_OVERLAY_ROWS.min(board_h);
    if wall_rows == 0 {
        return;
    }

    let wall_h = wall_rows.saturating_mul(CELL_SIZE);
    let wall_y = board_rect
        .y
        .saturating_add(board_h.saturating_sub(wall_rows).saturating_mul(CELL_SIZE));
    let wall_rect = Rect::new(
        board_rect.x,
        wall_y,
        board_w.saturating_mul(CELL_SIZE),
        wall_h,
    );
    let Some(clipped) = clip_rect_to_viewport(wall_rect, viewport_rect) else {
        return;
    };

    blend_rect(
        frame,
        width,
        height,
        clipped.x,
        clipped.y,
        clipped.w,
        clipped.h,
        COLOR_DEPTH_WALL_FILL,
        230,
    );
    draw_rect_outline(
        frame,
        width,
        height,
        clipped.x,
        clipped.y,
        clipped.w,
        clipped.h,
        COLOR_DEPTH_WALL_BORDER,
    );

    let hp_text = format!("WALL HP {}", state.active_wall_hp_remaining());
    let text_w = (hp_text.len() as u32).saturating_mul(8);
    let text_x = clipped
        .x
        .saturating_add(clipped.w.saturating_sub(text_w) / 2);
    let text_y = clipped.y.saturating_add(clipped.h.saturating_sub(8) / 2);
    draw_text(
        frame,
        width,
        height,
        text_x,
        text_y,
        &hp_text,
        COLOR_DEPTH_LOCKED,
    );
}

pub fn draw_tetris_hud(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
    layout: UiLayout,
) {
    draw_tetris_hud_view(frame, width, height, state, layout, None);
}

pub fn draw_tetris_hud_view(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
    layout: UiLayout,
    mouse_pos: Option<(u32, u32)>,
) {
    let pause_hovered = mouse_pos
        .map(|(mx, my)| layout.pause_button.contains(mx, my))
        .unwrap_or(false);
    draw_hold_panel(
        frame,
        width,
        height,
        layout.hold_panel,
        state.held_piece(),
        state.can_hold(),
    );
    draw_next_panel(frame, width, height, layout.next_panel, state.next_queue());
    draw_pause_button(frame, width, height, layout.pause_button, pause_hovered);

    draw_tetris_status_text(frame, width, height, state, layout);
}

pub fn draw_tetris(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
) -> UiLayout {
    let layout = draw_tetris_world(frame, width, height, state);
    draw_tetris_hud(frame, width, height, state, layout);
    layout
}

fn draw_tetris_status_text(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    state: &TetrisCore,
    layout: UiLayout,
) {
    let hud_x = layout.pause_button.x.saturating_sub(220);
    let mut y = layout.pause_button.y.saturating_add(6);
    let score_text = format!("SCORE {}", state.score());
    let lines_text = format!("LINES {}", state.lines_cleared());
    let depth_text = format!("DEPTH {}", state.background_depth_rows());

    draw_text(
        frame,
        width,
        height,
        hud_x,
        y,
        &score_text,
        COLOR_PAUSE_ICON,
    );
    y = y.saturating_add(14);
    draw_text(
        frame,
        width,
        height,
        hud_x,
        y,
        &lines_text,
        COLOR_PAUSE_ICON,
    );
    y = y.saturating_add(14);
    draw_text(
        frame,
        width,
        height,
        hud_x,
        y,
        &depth_text,
        COLOR_PAUSE_ICON,
    );

    if state.depth_progress_paused() {
        let lock_text = "DEPTH LOCKED";
        let wall_text = state
            .active_wall_label()
            .unwrap_or_else(|| "MILESTONE WALL".to_string());
        let hp_text = format!("WALL HP {}", state.active_wall_hp_remaining());
        y = y.saturating_add(14);
        draw_text(
            frame,
            width,
            height,
            hud_x,
            y,
            lock_text,
            COLOR_DEPTH_LOCKED,
        );
        y = y.saturating_add(14);
        draw_text(
            frame,
            width,
            height,
            hud_x,
            y,
            &wall_text,
            COLOR_DEPTH_LOCKED,
        );
        y = y.saturating_add(14);
        draw_text(frame, width, height, hud_x, y, &hp_text, COLOR_DEPTH_LOCKED);
    }
}

fn offset_rect_y(rect: Rect, delta_y_px: i32) -> Rect {
    let y = if delta_y_px >= 0 {
        rect.y.saturating_add(delta_y_px as u32)
    } else {
        rect.y.saturating_sub(delta_y_px.saturating_abs() as u32)
    };
    Rect { y, ..rect }
}

fn clamp_world_offset_y(board: Rect, frame_height: u32, requested_offset_y_px: i32) -> i32 {
    let max_up = -(board.y.min(i32::MAX as u32) as i32);
    let max_down = frame_height
        .saturating_sub(board.y.saturating_add(board.h))
        .min(i32::MAX as u32) as i32;
    requested_offset_y_px.clamp(max_up, max_down)
}

fn draw_pause_button(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    rect: Rect,
    hovered: bool,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }
    if rect.x >= width || rect.y >= height {
        return;
    }

    let (fill, border) = button_colors(hovered);
    fill_rect(frame, width, height, rect.x, rect.y, rect.w, rect.h, fill);
    draw_rect_outline(frame, width, height, rect.x, rect.y, rect.w, rect.h, border);

    // Draw a simple pause icon: two vertical bars.
    let bar_w = (rect.w / 6).max(3).min(rect.w);
    let bar_h = (rect.h * 2 / 3).max(6).min(rect.h);
    let gap = (rect.w / 5).max(4);

    let icon_total_w = bar_w.saturating_mul(2).saturating_add(gap);
    let icon_x0 = rect.x + rect.w.saturating_sub(icon_total_w) / 2;
    let icon_y0 = rect.y + rect.h.saturating_sub(bar_h) / 2;

    fill_rect(
        frame,
        width,
        height,
        icon_x0,
        icon_y0,
        bar_w,
        bar_h,
        COLOR_PAUSE_ICON,
    );
    fill_rect(
        frame,
        width,
        height,
        icon_x0.saturating_add(bar_w + gap),
        icon_y0,
        bar_w,
        bar_h,
        COLOR_PAUSE_ICON,
    );
}

pub(super) fn dim_color(mut c: [u8; 4], factor: f32) -> [u8; 4] {
    let f = factor.clamp(0.0, 1.0);
    c[0] = ((c[0] as f32) * f) as u8;
    c[1] = ((c[1] as f32) * f) as u8;
    c[2] = ((c[2] as f32) * f) as u8;
    c
}

pub(super) fn brighten_color(mut c: [u8; 4], amount: f32) -> [u8; 4] {
    let t = amount.clamp(0.0, 1.0);
    for i in 0..3 {
        let v = c[i] as f32;
        c[i] = (v + (255.0 - v) * t).round().clamp(0.0, 255.0) as u8;
    }
    c
}

pub(super) fn button_colors(hovered: bool) -> ([u8; 4], [u8; 4]) {
    if hovered {
        (
            brighten_color(COLOR_PANEL_BG, BUTTON_HOVER_BRIGHTEN),
            brighten_color(COLOR_PANEL_BORDER, BUTTON_HOVER_BRIGHTEN),
        )
    } else {
        (COLOR_PANEL_BG, COLOR_PANEL_BORDER)
    }
}

pub(super) fn draw_button(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    rect: Rect,
    label: &str,
    hovered: bool,
) {
    let (fill, border) = button_colors(hovered);
    fill_rect(frame, width, height, rect.x, rect.y, rect.w, rect.h, fill);
    draw_rect_outline(frame, width, height, rect.x, rect.y, rect.w, rect.h, border);
    draw_text(
        frame,
        width,
        height,
        rect.x.saturating_add(16),
        rect.y.saturating_add(rect.h / 2).saturating_sub(6),
        label,
        COLOR_PAUSE_MENU_TEXT,
    );
}

pub(super) fn fill_rect(
    frame: &mut dyn Renderer2d,
    _width: u32,
    _height: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: [u8; 4],
) {
    frame.fill_rect(Rect::new(x, y, w, h), color);
}

pub(super) fn fill_rect_i32(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    x: i32,
    y: i32,
    w: u32,
    h: u32,
    color: [u8; 4],
) {
    if w == 0 || h == 0 {
        return;
    }

    let x0 = x.max(0) as u32;
    let y0 = y.max(0) as u32;
    let x1 = (x.saturating_add(w as i32)).clamp(0, width as i32) as u32;
    let y1 = (y.saturating_add(h as i32)).clamp(0, height as i32) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    fill_rect(frame, width, height, x0, y0, x1 - x0, y1 - y0, color);
}

pub(super) fn blend_rect(
    frame: &mut dyn Renderer2d,
    _width: u32,
    _height: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: [u8; 4],
    alpha: u8,
) {
    frame.blend_rect(Rect::new(x, y, w, h), color, alpha);
}

pub(super) fn draw_rect_outline(
    frame: &mut dyn Renderer2d,
    _width: u32,
    _height: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    color: [u8; 4],
) {
    frame.rect_outline(Rect::new(x, y, w, h), color);
}

pub(super) fn draw_text(
    frame: &mut dyn Renderer2d,
    _width: u32,
    _height: u32,
    x: u32,
    y: u32,
    text: &str,
    color: [u8; 4],
) {
    frame.draw_text(x, y, text, color);
}

pub(super) fn draw_text_scaled(
    frame: &mut dyn Renderer2d,
    _width: u32,
    _height: u32,
    x: u32,
    y: u32,
    text: &str,
    color: [u8; 4],
    scale: u32,
) {
    frame.draw_text_scaled(x, y, text, color, scale);
}

