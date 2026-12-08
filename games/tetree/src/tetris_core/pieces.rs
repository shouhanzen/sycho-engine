use std::ops::Add;

use serde::{Deserialize, Serialize};

use super::{CELL_DIRT, CELL_GLASS, CELL_MOSS_SEED, CELL_SAND};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum Piece {
    I,
    O,
    Glass,
    T,
    S,
    MossSeed,
    Z,
    J,
    L,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PieceTileRole {
    Body,
    Tip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ContactImpactProfile {
    pub(super) attack: u8,
    pub(super) impetus: u8,
}

impl Piece {
    pub const ALL: [Piece; 6] = [
        Piece::O, // Stone O
        Piece::I, // Wood I4
        Piece::Glass, // Glass I3
        Piece::T, // Sand T
        Piece::S, // Dirt I2
        Piece::MossSeed, // Moss seed 1x1
    ];

    pub fn all() -> Vec<Piece> {
        Self::ALL.to_vec()
    }

    pub(super) fn default_weight(self) -> u32 {
        match self {
            Piece::O => 30,
            Piece::I => 25,
            Piece::Glass => 25,
            Piece::T => 25,
            Piece::S => 20,
            Piece::MossSeed => 15,
            // Legacy piece IDs are retained for compatibility but not part of the
            // default elemental pool.
            Piece::Z | Piece::J | Piece::L => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Vec2i {
    pub x: i32,
    pub y: i32,
}

impl Vec2i {
    pub const ZERO: Vec2i = Vec2i { x: 0, y: 0 };

    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

impl Add for Vec2i {
    type Output = Vec2i;

    fn add(self, rhs: Vec2i) -> Self::Output {
        Vec2i::new(self.x + rhs.x, self.y + rhs.y)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum RotationDir {
    Cw,
    Ccw,
    Half,
}

impl RotationDir {
    pub(super) fn apply(self, rotation: u8, states: u8) -> u8 {
        let states = states.max(1);
        match self {
            RotationDir::Cw => (rotation + 1) % states,
            RotationDir::Ccw => (rotation + states - 1) % states,
            RotationDir::Half => (rotation + 2) % states,
        }
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PieceGrid {
    size: usize,
    cells: [u8; 16],
}

impl PieceGrid {
    pub(crate) fn size(&self) -> usize {
        self.size
    }

    pub(crate) fn cell(&self, x: usize, y: usize) -> u8 {
        debug_assert!(x < self.size && y < self.size);
        self.cells[y * self.size + x]
    }
}

pub(crate) const fn piece_board_offset(piece: Piece) -> i32 {
    match piece {
        Piece::O | Piece::S | Piece::MossSeed => 0,
        Piece::I | Piece::Glass | Piece::T | Piece::Z | Piece::J | Piece::L => 1,
    }
}

fn piece_grid_size(piece: Piece) -> usize {
    match piece {
        Piece::MossSeed => 1,
        Piece::I => 4,
        Piece::O => 2,
        Piece::S => 2,
        Piece::Glass | Piece::T | Piece::Z | Piece::J | Piece::L => 3,
    }
}

pub(crate) fn piece_grid(piece: Piece, rotation: u8) -> PieceGrid {
    let mut grid = base_piece_grid(piece);
    let steps = rotation % piece_rotation_states(piece);
    for _ in 0..steps {
        grid = rotate_grid_90(&grid);
    }
    grid
}

pub(super) const fn piece_rotation_states(piece: Piece) -> u8 {
    match piece {
        Piece::O | Piece::MossSeed => 1,
        Piece::I | Piece::Glass | Piece::S => 2,
        Piece::T | Piece::Z | Piece::J | Piece::L => 4,
    }
}

fn rotate_grid_90(grid: &PieceGrid) -> PieceGrid {
    let size = grid.size;
    let mut rotated = PieceGrid {
        size,
        cells: [0u8; 16],
    };

    for y in 0..size {
        for x in 0..size {
            // Rotate clockwise: rotated[x][size-1-y] = grid[y][x]
            let src = grid.cells[y * size + x];
            let dst_row = x;
            let dst_col = size - 1 - y;
            rotated.cells[dst_row * size + dst_col] = src;
        }
    }

    rotated
}

fn base_piece_grid(piece: Piece) -> PieceGrid {
    let size = piece_grid_size(piece);
    match piece {
        Piece::MossSeed => PieceGrid {
            size,
            cells: [
                1, //
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::I => PieceGrid {
            size,
            cells: [
                0, 0, 0, 0, //
                1, 1, 1, 1, //
                0, 0, 0, 0, //
                0, 0, 0, 0, //
            ],
        },
        Piece::Glass => PieceGrid {
            size,
            cells: [
                0, 0, 0, //
                1, 1, 1, //
                0, 0, 0, //
                0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::O => PieceGrid {
            size,
            cells: [
                1, 1, //
                1, 1, //
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::T => PieceGrid {
            size,
            cells: [
                0, 1, 0, //
                1, 1, 1, //
                0, 0, 0, //
                0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::S => PieceGrid {
            size,
            cells: [
                1, 1, //
                0, 0, //
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::Z => PieceGrid {
            size,
            cells: [
                1, 1, 0, //
                0, 1, 1, //
                0, 0, 0, //
                0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::J => PieceGrid {
            size,
            cells: [
                1, 0, 0, //
                1, 1, 1, //
                0, 0, 0, //
                0, 0, 0, 0, 0, 0, 0,
            ],
        },
        Piece::L => PieceGrid {
            size,
            cells: [
                0, 0, 1, //
                1, 1, 1, //
                0, 0, 0, //
                0, 0, 0, 0, 0, 0, 0,
            ],
        },
    }
}

pub(crate) const fn piece_type(piece: Piece) -> u8 {
    match piece {
        Piece::I => 1,
        Piece::O => 2,
        Piece::Glass => CELL_GLASS,
        Piece::T => CELL_SAND,
        Piece::S => CELL_DIRT,
        Piece::MossSeed => CELL_MOSS_SEED,
        Piece::Z => 5,
        Piece::J => 6,
        Piece::L => 7,
    }
}

#[cfg(test)]
mod piece_grid_tests {
    use super::*;

    #[test]
    fn o_piece_grid_is_invariant_under_rotation() {
        for rot in 0..4 {
            let g = piece_grid(Piece::O, rot);
            assert_eq!(g.size(), 2);
            for y in 0..g.size() {
                for x in 0..g.size() {
                    assert_eq!(g.cell(x, y), 1);
                }
            }
        }
    }

    #[test]
    fn i_piece_rotation_1_is_vertical_in_column_2() {
        let g = piece_grid(Piece::I, 1);
        assert_eq!(g.size(), 4);

        for y in 0..g.size() {
            for x in 0..g.size() {
                let expected = if x == 2 { 1 } else { 0 };
                assert_eq!(g.cell(x, y), expected, "unexpected cell at x={x} y={y}");
            }
        }
    }

    #[test]
    fn piece_board_offset_matches_piece_sizes() {
        assert_eq!(piece_board_offset(Piece::O), 0);
        assert_eq!(piece_board_offset(Piece::S), 0);
        assert_eq!(piece_board_offset(Piece::MossSeed), 0);
        for p in [
            Piece::I,
            Piece::Glass,
            Piece::T,
            Piece::Z,
            Piece::J,
            Piece::L,
        ] {
            assert_eq!(piece_board_offset(p), 1);
        }
    }

    #[test]
    fn moss_seed_piece_is_single_cell_invariant_under_rotation() {
        for rot in 0..4 {
            let g = piece_grid(Piece::MossSeed, rot);
            assert_eq!(g.size(), 1);
            assert_eq!(g.cell(0, 0), 1);
        }
    }
}

