use std::collections::{HashSet, VecDeque};

use super::pieces::{
    ContactImpactProfile, Piece, Vec2i, piece_board_offset, piece_grid, piece_rotation_states,
};
use super::{
    BOARD_WIDTH, CELL_DIRT, CELL_EMPTY, CELL_GLASS, CELL_MOSS, CELL_MOSS_SEED, CELL_SAND,
    CELL_STONE, PieceId, TetrisCore,
};

impl TetrisCore {
    pub fn advance_material_turn(&mut self) {
        if self.is_line_clear_active() {
            return;
        }

        let mut seeds = Vec::new();
        for y in 0..self.board.len() {
            for x in 0..BOARD_WIDTH {
                if self.board[y][x] == CELL_MOSS_SEED {
                    seeds.push((x, y));
                }
            }
        }

        for (seed_x, seed_y) in seeds {
            let _ = self.grow_moss_from_seed(seed_x, seed_y);
        }
        let _ = self.settle_sand_cells();
        let _ = self.start_line_clear_phase_if_needed();
    }


    pub(super) fn apply_hard_drop_impact(&mut self, next_pos: Vec2i) -> bool {
        let Some(piece) = self.current_piece else {
            return false;
        };
        if matches!(piece, Piece::I) && self.apply_spear_tip_impact(next_pos) {
            return true;
        }
        self.apply_collision_crush_impact(
            piece,
            next_pos,
            Vec2i::new(0, -1),
            ContactImpactProfile {
                attack: 1,
                impetus: 1,
            },
        )
    }

    fn apply_spear_tip_impact(&mut self, next_pos: Vec2i) -> bool {
        let piece = Piece::I;
        let rotation = self.current_piece_rotation;
        let Some((tip_gx, tip_gy)) = Self::tip_grid_cell(piece, rotation) else {
            return false;
        };
        let grid = piece_grid(piece, rotation);
        if grid.cell(tip_gx, tip_gy) != 1 {
            return false;
        }
        let offset = piece_board_offset(piece);
        let target_x = next_pos.x + tip_gx as i32 - offset;
        let target_y = next_pos.y - tip_gy as i32 + offset;
        if target_x < 0
            || target_x >= BOARD_WIDTH as i32
            || target_y < 0
            || target_y >= self.board.len() as i32
        {
            return false;
        }
        let impact_profile = Self::spear_tip_impact_profile(rotation, Vec2i::new(0, -1));
        self.apply_contact_chain_crush(
            target_x as usize,
            target_y as usize,
            Vec2i::new(0, -1),
            impact_profile,
        )
    }

    fn apply_collision_crush_impact(
        &mut self,
        piece: Piece,
        next_pos: Vec2i,
        impact_dir: Vec2i,
        impact_profile: ContactImpactProfile,
    ) -> bool {
        if impact_profile.attack == 0 || impact_profile.impetus == 0 {
            return false;
        }
        let grid = piece_grid(piece, self.current_piece_rotation);
        let offset = piece_board_offset(piece);
        let mut collided_cells = Vec::new();
        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }
                let target_x = next_pos.x + gx as i32 - offset;
                let target_y = next_pos.y - gy as i32 + offset;
                if target_x < 0
                    || target_x >= BOARD_WIDTH as i32
                    || target_y < 0
                    || target_y >= self.board.len() as i32
                {
                    // Board bounds are always non-crushable supports.
                    return false;
                }
                let tx = target_x as usize;
                let ty = target_y as usize;
                if self.board[ty][tx] == CELL_EMPTY {
                    continue;
                }
                if !collided_cells.contains(&(tx, ty)) {
                    collided_cells.push((tx, ty));
                }
            }
        }
        if collided_cells.is_empty() {
            return false;
        }
        let mut crushed_any = false;
        for (x, y) in collided_cells {
            crushed_any |= self.apply_contact_chain_crush(x, y, impact_dir, impact_profile);
        }
        crushed_any
    }

    fn apply_contact_chain_crush(
        &mut self,
        start_x: usize,
        start_y: usize,
        impact_dir: Vec2i,
        impact_profile: ContactImpactProfile,
    ) -> bool {
        if impact_profile.attack == 0 || impact_profile.impetus == 0 {
            return false;
        }

        let mut x = start_x as i32;
        let mut y = start_y as i32;
        let mut remaining_impetus = impact_profile.impetus;
        let mut crushed_any = false;

        loop {
            if x < 0 || x >= BOARD_WIDTH as i32 || y < 0 || y >= self.board.len() as i32 {
                break;
            }
            let tx = x as usize;
            let ty = y as usize;
            let cell = self.board[ty][tx];
            if cell == CELL_EMPTY {
                break;
            }
            let defense = Self::cell_contact_defense(cell);
            if impact_profile.attack <= defense {
                break;
            }
            if !self.apply_tile_damage(tx, ty, impact_profile.attack) {
                break;
            }
            crushed_any = true;
            remaining_impetus = remaining_impetus.saturating_sub(defense);
            if remaining_impetus == 0 {
                break;
            }
            x += impact_dir.x;
            y += impact_dir.y;
        }

        crushed_any
    }

    fn cell_contact_defense(cell: u8) -> u8 {
        match cell {
            CELL_EMPTY => 0,
            CELL_MOSS => 0,
            CELL_DIRT | CELL_GLASS | CELL_SAND => 1,
            CELL_STONE => 2,
            CELL_MOSS_SEED => 1,
            // Keep unknown cells at least minimally resistive.
            _ => 1,
        }
    }

    fn spear_tip_impact_profile(rotation: u8, impact_dir: Vec2i) -> ContactImpactProfile {
        if impact_dir == Vec2i::new(0, -1) && Self::is_i_piece_facing_down(rotation) {
            ContactImpactProfile {
                attack: 2,
                impetus: 2,
            }
        } else {
            ContactImpactProfile {
                attack: 1,
                impetus: 1,
            }
        }
    }

    fn is_i_piece_facing_down(rotation: u8) -> bool {
        rotation % piece_rotation_states(Piece::I) == 1
    }

    fn apply_tile_damage(&mut self, x: usize, y: usize, damage: u8) -> bool {
        if damage == 0 || y >= self.board.len() || x >= BOARD_WIDTH {
            return false;
        }
        let cell = self.board[y][x];
        if cell == CELL_EMPTY {
            return false;
        }

        match cell {
            // Dirt I2: break one tile.
            CELL_DIRT => {
                self.clear_board_cell(x, y);
                true
            }
            // Glass I3: break entire placed piece if possible.
            CELL_GLASS => {
                if let Some(piece_id) = self.board_owner[y][x] {
                    if self.placed_piece_kind.get(&piece_id) == Some(&Piece::Glass) {
                        self.shatter_piece(piece_id);
                        return true;
                    }
                }
                self.clear_board_cell(x, y);
                true
            }
            CELL_SAND => {
                self.clear_board_cell(x, y);
                true
            }
            CELL_MOSS => {
                self.clear_board_cell(x, y);
                true
            }
            _ => false,
        }
    }

    fn grow_moss_from_seed(&mut self, seed_x: usize, seed_y: usize) -> bool {
        const MAX_MOSS_BFS_DISTANCE: usize = 3;

        if seed_y >= self.board.len() || seed_x >= BOARD_WIDTH {
            return false;
        }

        let mut visited = vec![vec![false; BOARD_WIDTH]; self.board.len()];
        let mut queue = VecDeque::new();
        visited[seed_y][seed_x] = true;
        queue.push_back((seed_x, seed_y, 0usize));

        while let Some((x, y, dist)) = queue.pop_front() {
            if dist > 0 && self.board[y][x] == CELL_DIRT {
                self.board[y][x] = CELL_MOSS;
                self.board_owner[y][x] = None;
                return true;
            }
            if dist == MAX_MOSS_BFS_DISTANCE {
                continue;
            }

            // Stable neighbor ordering keeps growth deterministic.
            let neighbors = [
                (x.wrapping_sub(1), y, x > 0),
                (x + 1, y, x + 1 < BOARD_WIDTH),
                (x, y.wrapping_sub(1), y > 0),
                (x, y + 1, y + 1 < self.board.len()),
            ];
            for (nx, ny, in_bounds) in neighbors {
                if !in_bounds || visited[ny][nx] {
                    continue;
                }
                let cell = self.board[ny][nx];
                if !matches!(cell, CELL_DIRT | CELL_MOSS | CELL_MOSS_SEED) {
                    continue;
                }
                visited[ny][nx] = true;
                queue.push_back((nx, ny, dist + 1));
            }
        }

        false
    }

    fn settle_sand_cells(&mut self) -> bool {
        if self.board.len() < 2 {
            return false;
        }

        let mut moved = false;
        for y in 1..self.board.len() {
            for x in 0..BOARD_WIDTH {
                if self.board[y][x] != CELL_SAND {
                    continue;
                }

                let below_y = y - 1;
                if self.board[below_y][x] == CELL_EMPTY {
                    self.board[below_y][x] = CELL_SAND;
                    self.board_owner[below_y][x] = None;
                    self.board[y][x] = CELL_EMPTY;
                    self.board_owner[y][x] = None;
                    moved = true;
                    continue;
                }

                continue;
            }
        }

        moved
    }

    fn shatter_piece(&mut self, piece_id: PieceId) {
        for y in 0..self.board.len() {
            for x in 0..BOARD_WIDTH {
                if self.board_owner[y][x] == Some(piece_id) {
                    self.board[y][x] = CELL_EMPTY;
                    self.board_owner[y][x] = None;
                }
            }
        }
        self.placed_piece_kind.remove(&piece_id);
        self.glass_shatter_count = self.glass_shatter_count.saturating_add(1);
    }

    fn clear_board_cell(&mut self, x: usize, y: usize) {
        if y >= self.board.len() || x >= BOARD_WIDTH {
            return;
        }
        let owner = self.board_owner[y][x];
        self.board[y][x] = CELL_EMPTY;
        self.board_owner[y][x] = None;
        if let Some(piece_id) = owner {
            let still_exists = self
                .board_owner
                .iter()
                .flat_map(|row| row.iter())
                .any(|&id| id == Some(piece_id));
            if !still_exists {
                self.placed_piece_kind.remove(&piece_id);
            }
        }
    }

    pub(super) fn cleanup_piece_owners(&mut self) {
        let mut still_present = HashSet::new();
        for row in &self.board_owner {
            for &owner in row {
                if let Some(id) = owner {
                    still_present.insert(id);
                }
            }
        }
        self.placed_piece_kind
            .retain(|piece_id, _| still_present.contains(piece_id));
    }
}
