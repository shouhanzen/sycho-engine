use engine::graphics::Renderer2d;
use engine::ui::clip_rect_to_viewport;

use crate::board_render::{CELL_SIZE, color_for_cell};
use crate::tetris_core::{Piece, TetrisCore, Vec2i, piece_board_offset, piece_grid, piece_type};

use super::{
    COLOR_PANEL_BG, COLOR_PANEL_BORDER, COLOR_PANEL_BORDER_DISABLED, PANEL_PADDING, PREVIEW_CELL,
    PREVIEW_GAP_Y, PREVIEW_GRID, PREVIEW_SIZE, Rect, blend_rect, dim_color, draw_rect_outline,
    fill_rect,
};

const GHOST_ALPHA: u8 = 80;
const COLOR_TIP_MARKER: [u8; 4] = [245, 235, 170, 255];

#[derive(Debug, Clone, Copy)]
enum PieceDrawStyle {
    Solid,
    Ghost,
}

#[derive(Clone, Copy)]
enum TipDirection {
    Right,
    Down,
}

pub(super) fn draw_ghost_and_active_piece(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    board_rect: Rect,
    viewport_rect: Rect,
    board_w: u32,
    board_h: u32,
    state: &TetrisCore,
) {
    let Some(piece) = state.current_piece() else {
        return;
    };

    let rotation = state.current_piece_rotation();

    // Ghost should render behind the active piece.
    if let Some(ghost_pos) = state.ghost_piece_pos() {
        draw_piece_on_board(
            frame,
            width,
            height,
            board_rect,
            viewport_rect,
            board_w,
            board_h,
            piece,
            ghost_pos,
            rotation,
            PieceDrawStyle::Ghost,
        );
    }

    draw_piece_on_board(
        frame,
        width,
        height,
        board_rect,
        viewport_rect,
        board_w,
        board_h,
        piece,
        state.current_piece_pos(),
        rotation,
        PieceDrawStyle::Solid,
    );
}

fn draw_piece_on_board(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    board_rect: Rect,
    viewport_rect: Rect,
    board_w: u32,
    board_h: u32,
    piece: Piece,
    pos: Vec2i,
    rotation: u8,
    style: PieceDrawStyle,
) {
    if board_w == 0 || board_h == 0 {
        return;
    }

    let grid = piece_grid(piece, rotation);
    let offset = piece_board_offset(piece);
    let color = color_for_cell(piece_type(piece));

    for gy in 0..grid.size() {
        for gx in 0..grid.size() {
            if grid.cell(gx, gy) != 1 {
                continue;
            }

            let board_x = pos.x + gx as i32 - offset;
            let board_y = pos.y - gy as i32 + offset;

            if board_x < 0 || board_x >= board_w as i32 {
                continue;
            }
            if board_y < 0 || board_y >= board_h as i32 {
                continue;
            }

            let pixel_x = board_rect.x + (board_x as u32) * CELL_SIZE;
            let inverted_y = (board_h - 1).saturating_sub(board_y as u32);
            let pixel_y = board_rect.y + inverted_y * CELL_SIZE;
            let cell_rect = Rect::new(pixel_x, pixel_y, CELL_SIZE, CELL_SIZE);
            let Some(clipped_cell_rect) = clip_rect_to_viewport(cell_rect, viewport_rect) else {
                continue;
            };

            match style {
                PieceDrawStyle::Solid => {
                    fill_rect(
                        frame,
                        width,
                        height,
                        clipped_cell_rect.x,
                        clipped_cell_rect.y,
                        clipped_cell_rect.w,
                        clipped_cell_rect.h,
                        color,
                    );
                    if let Some(direction) = tip_direction(piece, rotation, gx, gy) {
                        draw_tip_marker(
                            frame,
                            width,
                            height,
                            clipped_cell_rect,
                            direction,
                            COLOR_TIP_MARKER,
                        );
                    }
                }
                PieceDrawStyle::Ghost => {
                    blend_rect(
                        frame,
                        width,
                        height,
                        clipped_cell_rect.x,
                        clipped_cell_rect.y,
                        clipped_cell_rect.w,
                        clipped_cell_rect.h,
                        color,
                        GHOST_ALPHA,
                    );
                    if let Some(direction) = tip_direction(piece, rotation, gx, gy) {
                        draw_tip_marker(
                            frame,
                            width,
                            height,
                            clipped_cell_rect,
                            direction,
                            dim_color(COLOR_TIP_MARKER, 0.6),
                        );
                    }
                }
            }
        }
    }
}

pub(super) fn draw_hold_panel(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    rect: Rect,
    held_piece: Option<Piece>,
    can_hold: bool,
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    fill_rect(
        frame,
        width,
        height,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        COLOR_PANEL_BG,
    );
    let border = if can_hold {
        COLOR_PANEL_BORDER
    } else {
        COLOR_PANEL_BORDER_DISABLED
    };
    draw_rect_outline(frame, width, height, rect.x, rect.y, rect.w, rect.h, border);

    let preview_x = rect.x + PANEL_PADDING;
    let preview_y = rect.y + PANEL_PADDING;
    draw_piece_preview(
        frame, width, height, preview_x, preview_y, held_piece, can_hold,
    );
}

pub(super) fn draw_next_panel(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    rect: Rect,
    next_queue: &[Piece],
) {
    if rect.w == 0 || rect.h == 0 {
        return;
    }

    fill_rect(
        frame,
        width,
        height,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        COLOR_PANEL_BG,
    );
    draw_rect_outline(
        frame,
        width,
        height,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        COLOR_PANEL_BORDER,
    );

    let mut y = rect.y + PANEL_PADDING;
    let x = rect.x + PANEL_PADDING;

    for &piece in next_queue {
        if y.saturating_add(PREVIEW_SIZE) > rect.y.saturating_add(rect.h) {
            break;
        }
        draw_piece_preview(frame, width, height, x, y, Some(piece), true);
        y = y.saturating_add(PREVIEW_SIZE + PREVIEW_GAP_Y);
    }
}

fn draw_piece_preview(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
    piece: Option<Piece>,
    enabled: bool,
) {
    if x >= width || y >= height {
        return;
    }

    // Preview background area.
    fill_rect(
        frame,
        width,
        height,
        x,
        y,
        PREVIEW_SIZE,
        PREVIEW_SIZE,
        [10, 10, 14, 255],
    );

    let Some(piece) = piece else {
        return;
    };

    let grid = piece_grid(piece, 0);
    let grid_h = grid.size() as u32;
    let grid_w = grid.size() as u32;

    let offset_x = (PREVIEW_GRID.saturating_sub(grid_w)) / 2;
    let offset_y = (PREVIEW_GRID.saturating_sub(grid_h)) / 2;

    let mut color = color_for_cell(piece_type(piece));
    if !enabled {
        color = dim_color(color, 0.55);
    }

    for gy in 0..grid.size() {
        for gx in 0..grid.size() {
            if grid.cell(gx, gy) != 1 {
                continue;
            }

            let px = x + (offset_x + gx as u32) * PREVIEW_CELL;
            let py = y + (offset_y + gy as u32) * PREVIEW_CELL;
            fill_rect(
                frame,
                width,
                height,
                px,
                py,
                PREVIEW_CELL,
                PREVIEW_CELL,
                color,
            );
            if let Some(direction) = tip_direction(piece, 0, gx, gy) {
                let tip_rect = Rect::new(px, py, PREVIEW_CELL, PREVIEW_CELL);
                draw_tip_marker(frame, width, height, tip_rect, direction, COLOR_TIP_MARKER);
            }
        }
    }
}

fn tip_direction(piece: Piece, rotation: u8, gx: usize, gy: usize) -> Option<TipDirection> {
    let grid = piece_grid(piece, rotation);
    if grid.cell(gx, gy) != 1 {
        return None;
    }
    match piece {
        Piece::I => {
            if rotation % 2 == 0 {
                let tip_x = (0..grid.size()).rev().find(|&x| grid.cell(x, gy) == 1)?;
                if gx == tip_x {
                    Some(TipDirection::Right)
                } else {
                    None
                }
            } else {
                let tip_y = (0..grid.size()).rev().find(|&y| grid.cell(gx, y) == 1)?;
                if gy == tip_y {
                    Some(TipDirection::Down)
                } else {
                    None
                }
            }
        }
        _ => None,
    }
}

fn draw_tip_marker(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    cell_rect: Rect,
    direction: TipDirection,
    color: [u8; 4],
) {
    if cell_rect.w < 4 || cell_rect.h < 4 {
        return;
    }
    let marker_w = (cell_rect.w / 3).max(2).min(cell_rect.w);
    let marker_h = (cell_rect.h / 3).max(2).min(cell_rect.h);
    let (x, y) = match direction {
        TipDirection::Right => (
            cell_rect
                .x
                .saturating_add(cell_rect.w.saturating_sub(marker_w)),
            cell_rect
                .y
                .saturating_add((cell_rect.h.saturating_sub(marker_h)) / 2),
        ),
        TipDirection::Down => (
            cell_rect
                .x
                .saturating_add((cell_rect.w.saturating_sub(marker_w)) / 2),
            cell_rect
                .y
                .saturating_add(cell_rect.h.saturating_sub(marker_h)),
        ),
    };
    fill_rect(frame, width, height, x, y, marker_w, marker_h, color);
}

