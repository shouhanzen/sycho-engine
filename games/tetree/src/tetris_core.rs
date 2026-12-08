use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

mod bottomwell;
mod materials;
mod pieces;

pub use bottomwell::{BottomwellRunMods, DepthWallDef, default_depth_wall_defs};
use pieces::{PieceTileRole, piece_rotation_states};
pub(crate) use pieces::{piece_board_offset, piece_grid, piece_type};
pub use pieces::{Piece, RotationDir, Vec2i};

pub const BOARD_WIDTH: usize = 10;
pub const BOARD_HEIGHT: usize = 20;
pub const NEXT_QUEUE_LEN: usize = 5;
pub const LOCK_DELAY_MS_DEFAULT: u32 = 500;
pub const LOCK_DELAY_MAX_MS_DEFAULT: u32 = 2_000;
pub const LINE_CLEAR_DELAY_MS_DEFAULT: u32 = 180;

const HARD_DROP_POINTS_PER_ROW: u32 = 2;
const EMPTY_LINE_CLEAR_ROWS: [usize; 0] = [];
pub type PieceId = u32;

// Bottomwell cell-type constants (active piece IDs use 1-7).
pub const CELL_EMPTY: u8 = 0;
pub const CELL_GLASS: u8 = 3;
pub const CELL_DIRT: u8 = 4;
pub const CELL_GARBAGE: u8 = 8;
pub const CELL_STONE: u8 = 9;
pub const CELL_ORE: u8 = 10;
pub const CELL_COIN: u8 = 11;
pub const CELL_GRASS: u8 = 12;
pub const CELL_MOSS: u8 = 13;
pub const CELL_MOSS_SEED: u8 = 14;
pub const CELL_SAND: u8 = 15;
pub const BASE_ORE_SCORE_VALUE: u32 = 50;
pub const BASE_COIN_SCORE_VALUE: u32 = 200;

pub const DEFAULT_BOTTOMWELL_ROWS: usize = 3;
pub const MAX_DEEP_SHAFT_ROWS: usize = 3;
pub const DEFAULT_DEPTH_WALL_DAMAGE_PER_LINE: u32 = 4;
pub const DEFAULT_DEPTH_WALL_MULTI_CLEAR_BONUS_PERCENT: u32 = 125;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TetrisSnapshot {
    pub board: Vec<Vec<u8>>,
    pub current_piece: Option<Piece>,
    pub next_piece: Option<Piece>,
    pub next_queue: Vec<Piece>,
    pub held_piece: Option<Piece>,
    pub can_hold: bool,
    pub current_piece_pos: Vec2i,
    pub current_piece_rotation: u8,
    pub lines_cleared: u32,
    pub score: u32,
    pub game_over: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GravityAdvanceResult {
    Moved,
    Grounded,
    LineClearAnimating,
    Locked,
    NoActivePiece,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
enum LineClearPhase {
    #[default]
    Idle,
    Delay {
        rows: Vec<usize>,
        elapsed_ms: u32,
        duration_ms: u32,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TetrisCore {
    board: Vec<Vec<u8>>,
    #[serde(default)]
    board_owner: Vec<Vec<Option<PieceId>>>,
    #[serde(default)]
    next_piece_id: PieceId,
    #[serde(default)]
    placed_piece_kind: HashMap<PieceId, Piece>,
    current_piece: Option<Piece>,
    next_queue: Vec<Piece>,
    held_piece: Option<Piece>,
    can_hold: bool,
    current_piece_pos: Vec2i,
    current_piece_rotation: u8,
    available_pieces: Vec<Piece>,
    piece_bag: Vec<Piece>,
    #[serde(default)]
    background_seed: u64,
    rng: Rng,
    lines_cleared: u32,
    score: u32,
    game_over: bool,
    #[serde(default = "default_lock_delay_ms")]
    lock_delay_ms: u32,
    #[serde(default = "default_lock_delay_max_ms")]
    lock_delay_max_ms: u32,
    #[serde(default = "default_line_clear_delay_ms")]
    line_clear_delay_ms: u32,
    #[serde(default)]
    grounded_lock_ms: u32,
    #[serde(default)]
    grounded_total_lock_ms: u32,
    #[serde(default)]
    grounded_for_lock: bool,
    #[serde(default)]
    line_clear_phase: LineClearPhase,
    last_kick_offset: Vec2i,
    #[serde(default)]
    bottomwell_enabled: bool,
    #[serde(default = "default_bottomwell_rows")]
    bottomwell_rows: usize,
    #[serde(default)]
    earth_depth: u64,
    #[serde(default)]
    ore_collected: u32,
    #[serde(default)]
    coins_collected: u32,
    #[serde(default)]
    deep_shaft_rows: usize,
    #[serde(default = "default_ore_score_value")]
    ore_score_value: u32,
    #[serde(default = "default_coin_score_value")]
    coin_score_value: u32,
    #[serde(default)]
    ore_money_value: u32,
    #[serde(default)]
    coin_money_value: u32,
    #[serde(default)]
    ore_weight_points: u32,
    #[serde(default)]
    coin_weight_points: u32,
    #[serde(default)]
    hole_patch_chance_bp: u32,
    #[serde(default)]
    hole_align_chance_bp: u32,
    #[serde(default = "default_depth_wall_defs")]
    depth_walls: Vec<DepthWallDef>,
    #[serde(default)]
    active_wall_id: Option<String>,
    #[serde(default)]
    active_wall_hp_remaining: u32,
    #[serde(default)]
    depth_progress_paused: bool,
    #[serde(default = "default_depth_wall_damage_per_line")]
    depth_wall_damage_per_line: u32,
    #[serde(default = "default_depth_wall_multi_clear_bonus_percent")]
    depth_wall_multi_clear_bonus_percent: u32,
    #[serde(default)]
    broken_walls: HashSet<String>,
    #[serde(default)]
    glass_shatter_count: u32,
}

fn default_bottomwell_rows() -> usize {
    DEFAULT_BOTTOMWELL_ROWS
}

fn default_ore_score_value() -> u32 {
    BASE_ORE_SCORE_VALUE
}

fn default_coin_score_value() -> u32 {
    BASE_COIN_SCORE_VALUE
}

fn default_lock_delay_ms() -> u32 {
    LOCK_DELAY_MS_DEFAULT
}

fn default_lock_delay_max_ms() -> u32 {
    LOCK_DELAY_MAX_MS_DEFAULT
}

fn default_line_clear_delay_ms() -> u32 {
    LINE_CLEAR_DELAY_MS_DEFAULT
}

fn default_depth_wall_damage_per_line() -> u32 {
    DEFAULT_DEPTH_WALL_DAMAGE_PER_LINE
}

fn default_depth_wall_multi_clear_bonus_percent() -> u32 {
    DEFAULT_DEPTH_WALL_MULTI_CLEAR_BONUS_PERCENT
}

impl TetrisCore {
    pub fn new(seed: u64) -> Self {
        Self {
            board: vec![vec![0; BOARD_WIDTH]; BOARD_HEIGHT],
            board_owner: vec![vec![None; BOARD_WIDTH]; BOARD_HEIGHT],
            next_piece_id: 1,
            placed_piece_kind: HashMap::new(),
            current_piece: None,
            next_queue: Vec::new(),
            held_piece: None,
            can_hold: true,
            current_piece_pos: Vec2i::new(4, BOARD_HEIGHT as i32),
            current_piece_rotation: 0,
            available_pieces: vec![Piece::O],
            piece_bag: Vec::new(),
            background_seed: seed,
            rng: Rng::new(seed),
            lines_cleared: 0,
            score: 0,
            game_over: false,
            lock_delay_ms: LOCK_DELAY_MS_DEFAULT,
            lock_delay_max_ms: LOCK_DELAY_MAX_MS_DEFAULT,
            line_clear_delay_ms: LINE_CLEAR_DELAY_MS_DEFAULT,
            grounded_lock_ms: 0,
            grounded_total_lock_ms: 0,
            grounded_for_lock: false,
            line_clear_phase: LineClearPhase::Idle,
            last_kick_offset: Vec2i::ZERO,
            bottomwell_enabled: false,
            bottomwell_rows: DEFAULT_BOTTOMWELL_ROWS,
            earth_depth: 0,
            ore_collected: 0,
            coins_collected: 0,
            deep_shaft_rows: 0,
            ore_score_value: BASE_ORE_SCORE_VALUE,
            coin_score_value: BASE_COIN_SCORE_VALUE,
            ore_money_value: 0,
            coin_money_value: 0,
            ore_weight_points: 0,
            coin_weight_points: 0,
            hole_patch_chance_bp: 0,
            hole_align_chance_bp: 0,
            depth_walls: default_depth_wall_defs(),
            active_wall_id: None,
            active_wall_hp_remaining: 0,
            depth_progress_paused: false,
            depth_wall_damage_per_line: DEFAULT_DEPTH_WALL_DAMAGE_PER_LINE,
            depth_wall_multi_clear_bonus_percent: DEFAULT_DEPTH_WALL_MULTI_CLEAR_BONUS_PERCENT,
            broken_walls: HashSet::new(),
            glass_shatter_count: 0,
        }
    }

    pub fn set_bottomwell_enabled(&mut self, enabled: bool) {
        self.bottomwell_enabled = enabled;
        self.resize_board_to_effective_height();
    }

    pub fn bottomwell_enabled(&self) -> bool {
        self.bottomwell_enabled
    }

    pub fn set_bottomwell_run_mods(&mut self, mods: BottomwellRunMods) {
        self.deep_shaft_rows = (mods.deep_shaft_rows as usize).min(MAX_DEEP_SHAFT_ROWS);
        self.ore_weight_points = mods.ore_weight_points;
        self.coin_weight_points = mods.coin_weight_points;
        self.ore_score_value = BASE_ORE_SCORE_VALUE.saturating_add(mods.ore_score_bonus);
        self.coin_score_value = BASE_COIN_SCORE_VALUE.saturating_add(mods.coin_score_bonus);
        self.ore_money_value = mods.ore_money_bonus;
        self.coin_money_value = mods.coin_money_bonus;
        self.hole_patch_chance_bp = mods.hole_patch_chance_bp.min(10_000);
        self.hole_align_chance_bp = mods.hole_align_chance_bp.min(10_000);
        self.resize_board_to_effective_height();
    }

    pub fn deep_shaft_rows(&self) -> usize {
        self.deep_shaft_rows
    }

    pub fn effective_board_height(&self) -> usize {
        if self.bottomwell_enabled {
            BOARD_HEIGHT
                .saturating_add(self.bottomwell_rows)
                .saturating_add(self.deep_shaft_rows)
        } else {
            BOARD_HEIGHT
        }
    }

    pub fn refinery_money_from_collected_resources(&self) -> u32 {
        self.ore_collected
            .saturating_mul(self.ore_money_value)
            .saturating_add(self.coins_collected.saturating_mul(self.coin_money_value))
    }

    pub fn earth_depth(&self) -> u64 {
        self.earth_depth
    }

    /// Render-facing depth signal used by background/camera systems.
    ///
    /// This intentionally maps to canonical revealed-earth depth instead of
    /// gameplay line-count metrics so world-motion effects stay in sync with
    /// bottomwell reveal progression.
    ///
    /// When bottomwell is enabled, the initial prefill rows are treated as the
    /// zero point so run-start visuals begin at surface depth.
    pub fn background_depth_rows(&self) -> u32 {
        let prefill_rows = self.initial_bottomwell_fill_rows() as u64;
        self.earth_depth
            .saturating_sub(prefill_rows)
            .min(u32::MAX as u64) as u32
    }

    pub fn ore_collected(&self) -> u32 {
        self.ore_collected
    }

    pub fn coins_collected(&self) -> u32 {
        self.coins_collected
    }

    pub fn active_wall_id(&self) -> Option<&str> {
        self.active_wall_id.as_deref()
    }

    pub fn active_wall_hp_remaining(&self) -> u32 {
        self.active_wall_hp_remaining
    }

    pub fn depth_progress_paused(&self) -> bool {
        self.depth_progress_paused
    }

    pub fn active_wall_label(&self) -> Option<String> {
        let wall = self.active_wall_def()?;
        Some(format!(
            "{} TO {} WALL",
            wall.biome_from.to_ascii_uppercase(),
            wall.biome_to.to_ascii_uppercase()
        ))
    }

    pub fn set_depth_wall_defs(&mut self, mut defs: Vec<DepthWallDef>) {
        for def in &mut defs {
            if def.id.trim().is_empty() {
                def.id = "depth_wall".to_string();
            }
            if def.hp == 0 {
                def.hp = 1;
            }
        }
        defs.sort_unstable_by_key(|def| def.depth_trigger);
        self.depth_walls = defs;
    }

    pub fn set_depth_wall_damage_tuning(&mut self, per_line_damage: u32, multi_bonus_percent: u32) {
        self.depth_wall_damage_per_line = per_line_damage.max(1);
        self.depth_wall_multi_clear_bonus_percent = multi_bonus_percent.max(100);
    }

    pub fn inherit_depth_wall_progress(&mut self, previous: &Self) {
        self.broken_walls.clone_from(&previous.broken_walls);
    }

    pub fn set_available_pieces(&mut self, pieces: Vec<Piece>) {
        if pieces.is_empty() {
            self.available_pieces = vec![Piece::O];
        } else {
            self.available_pieces = pieces;
        }
    }

    fn initial_bottomwell_fill_rows(&self) -> usize {
        if !self.bottomwell_enabled {
            return 0;
        }
        self.bottomwell_rows.saturating_add(self.deep_shaft_rows)
    }

    fn resize_board_to_effective_height(&mut self) {
        let target = self.effective_board_height();
        if self.board.len() > target {
            self.board.truncate(target);
            self.board_owner.truncate(target);
        } else {
            while self.board.len() < target {
                self.board.push(vec![0; BOARD_WIDTH]);
                self.board_owner.push(vec![None; BOARD_WIDTH]);
            }
        }
        self.current_piece_pos = Vec2i::new(4, self.board.len() as i32);
    }

    pub fn initialize_game(&mut self) {
        self.board = vec![vec![0; BOARD_WIDTH]; self.effective_board_height()];
        self.board_owner = vec![vec![None; BOARD_WIDTH]; self.effective_board_height()];
        self.next_piece_id = 1;
        self.placed_piece_kind.clear();
        self.current_piece = None;
        self.next_queue.clear();
        self.held_piece = None;
        self.can_hold = true;
        self.current_piece_pos = Vec2i::new(4, self.board.len() as i32);
        self.current_piece_rotation = 0;
        self.piece_bag.clear();
        self.lines_cleared = 0;
        self.score = 0;
        self.game_over = false;
        self.clear_lock_delay_state();
        self.line_clear_phase = LineClearPhase::Idle;
        self.last_kick_offset = Vec2i::ZERO;
        self.earth_depth = 0;
        self.ore_collected = 0;
        self.coins_collected = 0;
        self.active_wall_id = None;
        self.active_wall_hp_remaining = 0;
        self.depth_progress_paused = false;
        self.glass_shatter_count = 0;

        if self.bottomwell_enabled {
            self.prefill_bottomwell();
        }

        self.spawn_new_piece();
    }

    pub fn board(&self) -> &[Vec<u8>] {
        &self.board
    }

    pub fn board_piece_ids(&self) -> &[Vec<Option<PieceId>>] {
        &self.board_owner
    }

    pub fn placed_piece_kind(&self, piece_id: PieceId) -> Option<Piece> {
        self.placed_piece_kind.get(&piece_id).copied()
    }

    pub fn board_with_active_piece(&self) -> Vec<Vec<u8>> {
        let mut board = self.board.clone();
        let piece = match self.current_piece {
            Some(piece) => piece,
            None => return board,
        };

        let grid = piece_grid(piece, self.current_piece_rotation);
        let offset = piece_board_offset(piece);
        let piece_type = piece_type(piece);

        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }

                let board_x = self.current_piece_pos.x + gx as i32 - offset;
                let board_y = self.current_piece_pos.y - gy as i32 + offset;

                if board_x >= 0
                    && board_x < BOARD_WIDTH as i32
                    && board_y >= 0
                    && board_y < self.board.len() as i32
                {
                    board[board_y as usize][board_x as usize] = piece_type;
                }
            }
        }

        board
    }

    pub fn current_piece(&self) -> Option<Piece> {
        self.current_piece
    }

    pub fn next_piece(&self) -> Option<Piece> {
        self.next_queue.first().copied()
    }

    pub fn next_queue(&self) -> &[Piece] {
        &self.next_queue
    }

    pub fn held_piece(&self) -> Option<Piece> {
        self.held_piece
    }

    pub fn can_hold(&self) -> bool {
        self.can_hold
    }

    pub fn current_piece_pos(&self) -> Vec2i {
        self.current_piece_pos
    }

    pub fn current_piece_rotation(&self) -> u8 {
        self.current_piece_rotation
    }

    pub fn active_piece_tip_cell(&self) -> Option<(i32, i32)> {
        let piece = self.current_piece?;
        let (gx, gy) = Self::tip_grid_cell(piece, self.current_piece_rotation)?;
        let offset = piece_board_offset(piece);
        Some((
            self.current_piece_pos.x + gx as i32 - offset,
            self.current_piece_pos.y - gy as i32 + offset,
        ))
    }

    /// Returns the position the current piece would occupy after a hard drop,
    /// without mutating the game state.
    pub fn ghost_piece_pos(&self) -> Option<Vec2i> {
        if self.current_piece.is_none() {
            return None;
        }

        let rotation = self.current_piece_rotation;
        let mut pos = self.current_piece_pos;

        // If the current position is invalid (e.g. game-over spawn overlap), don't
        // attempt to compute a ghost.
        if !self.is_valid_position(pos, rotation) {
            return None;
        }

        while self.is_valid_position(pos + Vec2i::new(0, -1), rotation) {
            pos = pos + Vec2i::new(0, -1);
        }

        Some(pos)
    }

    pub fn lines_cleared(&self) -> u32 {
        self.lines_cleared
    }

    pub fn background_seed(&self) -> u64 {
        self.background_seed
    }

    pub fn score(&self) -> u32 {
        self.score
    }

    pub fn glass_shatter_count(&self) -> u32 {
        self.glass_shatter_count
    }

    pub fn lock_delay_ms(&self) -> u32 {
        self.lock_delay_ms
    }

    pub fn set_lock_delay_ms(&mut self, lock_delay_ms: u32) {
        self.lock_delay_ms = lock_delay_ms;
        self.lock_delay_max_ms = self.lock_delay_max_ms.max(self.lock_delay_ms);
    }

    pub fn lock_delay_max_ms(&self) -> u32 {
        self.lock_delay_max_ms
    }

    pub fn line_clear_delay_ms(&self) -> u32 {
        self.line_clear_delay_ms
    }

    pub fn set_line_clear_delay_ms(&mut self, line_clear_delay_ms: u32) {
        self.line_clear_delay_ms = line_clear_delay_ms;
    }

    pub fn set_lock_delay_max_ms(&mut self, lock_delay_max_ms: u32) {
        self.lock_delay_max_ms = lock_delay_max_ms.max(self.lock_delay_ms);
    }

    pub fn grounded_lock_ms(&self) -> u32 {
        self.grounded_lock_ms
    }

    pub fn grounded_total_lock_ms(&self) -> u32 {
        self.grounded_total_lock_ms
    }

    pub fn is_grounded_for_lock_delay(&self) -> bool {
        self.grounded_for_lock
    }

    pub fn is_line_clear_active(&self) -> bool {
        !matches!(self.line_clear_phase, LineClearPhase::Idle)
    }

    pub fn line_clear_rows(&self) -> &[usize] {
        match &self.line_clear_phase {
            LineClearPhase::Delay { rows, .. } => rows,
            LineClearPhase::Idle => &EMPTY_LINE_CLEAR_ROWS,
        }
    }

    pub fn line_clear_progress(&self) -> f32 {
        match self.line_clear_phase {
            LineClearPhase::Delay {
                elapsed_ms,
                duration_ms,
                ..
            } => {
                if duration_ms == 0 {
                    1.0
                } else {
                    (elapsed_ms as f32 / duration_ms as f32).clamp(0.0, 1.0)
                }
            }
            LineClearPhase::Idle => 0.0,
        }
    }

    pub fn add_score(&mut self, bonus: u32) {
        self.score = self.score.saturating_add(bonus);
    }

    pub fn is_game_over(&self) -> bool {
        self.game_over
    }

    pub fn snapshot(&self) -> TetrisSnapshot {
        TetrisSnapshot {
            board: self.board.clone(),
            current_piece: self.current_piece,
            next_piece: self.next_piece(),
            next_queue: self.next_queue.clone(),
            held_piece: self.held_piece,
            can_hold: self.can_hold,
            current_piece_pos: self.current_piece_pos,
            current_piece_rotation: self.current_piece_rotation,
            lines_cleared: self.lines_cleared,
            score: self.score,
            game_over: self.game_over,
        }
    }

    pub fn set_current_piece_for_test(&mut self, piece: Piece, pos: Vec2i, rotation: u8) {
        self.current_piece = Some(piece);
        self.current_piece_pos = pos;
        self.current_piece_rotation = rotation % 4;
        self.clear_lock_delay_state();
        self.line_clear_phase = LineClearPhase::Idle;
    }

    pub fn set_cell(&mut self, x: usize, y: usize, value: u8) {
        if y < self.board.len() && x < BOARD_WIDTH {
            self.board[y][x] = value;
            self.board_owner[y][x] = None;
        }
    }

    /// Advance board-level material simulation once per game turn.
    ///
    /// Each seed grows at most one dirt tile into moss per turn, with growth
    /// restricted to BFS distance <= 3 from that seed.
    pub fn draw_piece(&mut self) -> Piece {
        if self.available_pieces.is_empty() {
            self.available_pieces = vec![Piece::O];
        }
        let total_weight = self
            .available_pieces
            .iter()
            .map(|piece| piece.default_weight())
            .sum::<u32>()
            .max(1);
        let mut pick = self.rng.next_u32() % total_weight;
        for &piece in &self.available_pieces {
            let w = piece.default_weight();
            if pick < w {
                return piece;
            }
            pick -= w;
        }
        Piece::O
    }

    fn fill_next_queue(&mut self) {
        while self.next_queue.len() < NEXT_QUEUE_LEN {
            let piece = self.draw_piece();
            self.next_queue.push(piece);
        }
    }

    pub fn spawn_new_piece(&mut self) -> bool {
        self.fill_next_queue();
        let piece = if self.next_queue.is_empty() {
            self.draw_piece()
        } else {
            self.next_queue.remove(0)
        };
        self.current_piece = Some(piece);
        self.current_piece_pos = Vec2i::new(4, self.board.len() as i32);
        self.current_piece_rotation = 0;
        self.clear_lock_delay_state();
        self.line_clear_phase = LineClearPhase::Idle;
        self.fill_next_queue();
        self.can_hold = true;
        self.last_kick_offset = Vec2i::ZERO;

        if !self.is_valid_position(self.current_piece_pos, self.current_piece_rotation) {
            self.game_over = true;
            return false;
        }

        true
    }

    pub fn hold_piece(&mut self) -> bool {
        if self.game_over || !self.can_hold || self.is_line_clear_active() {
            return false;
        }

        let Some(current) = self.current_piece else {
            return false;
        };

        if let Some(held) = self.held_piece {
            self.held_piece = Some(current);
            self.current_piece = Some(held);
            self.current_piece_pos = Vec2i::new(4, self.board.len() as i32);
            self.current_piece_rotation = 0;
            self.clear_lock_delay_state();
            self.last_kick_offset = Vec2i::ZERO;
            self.can_hold = false;

            if !self.is_valid_position(self.current_piece_pos, self.current_piece_rotation) {
                self.game_over = true;
                return false;
            }

            return true;
        }

        // Empty hold: store the current piece and consume the next piece from the queue.
        self.held_piece = Some(current);
        let ok = self.spawn_new_piece();
        self.can_hold = false;
        ok
    }

    pub fn is_valid_position(&self, pos: Vec2i, rotation: u8) -> bool {
        let piece = match self.current_piece {
            Some(piece) => piece,
            None => return false,
        };
        let grid = piece_grid(piece, rotation);
        let offset = piece_board_offset(piece);

        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }

                let board_x = pos.x + gx as i32 - offset;
                let board_y = pos.y - gy as i32 + offset;

                if board_x < 0 || board_x >= BOARD_WIDTH as i32 {
                    return false;
                }
                if board_y < 0 {
                    return false;
                }
                if board_y < self.board.len() as i32 {
                    let cell_value = self.board[board_y as usize][board_x as usize];
                    if cell_value != 0 {
                        return false;
                    }
                }
            }
        }

        true
    }

    pub fn move_piece(&mut self, dir: Vec2i) -> bool {
        if self.is_line_clear_active() {
            return false;
        }
        let old_pos = self.current_piece_pos;
        let new_pos = self.current_piece_pos + dir;
        if self.is_valid_position(new_pos, self.current_piece_rotation) {
            self.current_piece_pos = new_pos;
            self.handle_successful_adjustment(new_pos != old_pos);
            return true;
        }
        false
    }

    pub fn move_piece_down(&mut self) -> bool {
        if self.is_line_clear_active() {
            return false;
        }
        self.move_piece(Vec2i::new(0, -1))
    }

    pub fn advance_with_gravity(&mut self, dt_ms: u32) -> GravityAdvanceResult {
        if self.advance_line_clear_phase(dt_ms) {
            return GravityAdvanceResult::Locked;
        }
        if self.is_line_clear_active() {
            return GravityAdvanceResult::LineClearAnimating;
        }
        if self.game_over || self.current_piece.is_none() {
            return GravityAdvanceResult::NoActivePiece;
        }

        if self.move_piece_down() {
            return GravityAdvanceResult::Moved;
        }

        if !self.grounded_for_lock {
            self.grounded_for_lock = true;
            self.grounded_total_lock_ms = self.grounded_total_lock_ms.saturating_add(dt_ms);
            if self.grounded_total_lock_ms >= self.lock_delay_max_ms {
                self.lock_active_piece();
                return GravityAdvanceResult::Locked;
            }
            return GravityAdvanceResult::Grounded;
        }

        self.grounded_lock_ms = self.grounded_lock_ms.saturating_add(dt_ms);
        self.grounded_total_lock_ms = self.grounded_total_lock_ms.saturating_add(dt_ms);
        if self.grounded_lock_ms >= self.lock_delay_ms
            || self.grounded_total_lock_ms >= self.lock_delay_max_ms
        {
            self.lock_active_piece();
            return GravityAdvanceResult::Locked;
        }

        GravityAdvanceResult::Grounded
    }

    pub fn rotate_piece(&mut self, dir: RotationDir) -> bool {
        if self.is_line_clear_active() {
            return false;
        }
        let piece = match self.current_piece {
            Some(piece) => piece,
            None => return false,
        };
        let before_cells =
            Self::occupied_cells(piece, self.current_piece_pos, self.current_piece_rotation);
        let new_rotation = dir.apply(self.current_piece_rotation, piece_rotation_states(piece));
        if self.try_rotation_with_kicks(new_rotation) {
            self.current_piece_rotation = new_rotation;
            let after_cells =
                Self::occupied_cells(piece, self.current_piece_pos, self.current_piece_rotation);
            self.handle_successful_adjustment(after_cells != before_cells);
            return true;
        }
        false
    }

    pub fn hard_drop(&mut self) -> i32 {
        if self.is_line_clear_active() || self.current_piece.is_none() {
            return 0;
        }

        let mut drop_distance = 0u32;
        loop {
            let next_pos = self.current_piece_pos + Vec2i::new(0, -1);
            if self.is_valid_position(next_pos, self.current_piece_rotation) {
                self.current_piece_pos = next_pos;
                drop_distance = drop_distance.saturating_add(1);
                continue;
            }
            if self.apply_hard_drop_impact(next_pos) {
                continue;
            }
            break;
        }

        self.score = self
            .score
            .saturating_add(drop_distance.saturating_mul(HARD_DROP_POINTS_PER_ROW));

        self.clear_lock_delay_state();
        self.lock_active_piece();
        drop_distance as i32
    }

    pub fn clear_lines(&mut self) -> usize {
        let lines_to_clear = self.detect_full_rows();
        self.clear_specific_lines(lines_to_clear)
    }

    fn place_piece(&mut self) {
        let piece = match self.current_piece {
            Some(piece) => piece,
            None => return,
        };
        let piece_id = self.next_piece_id;
        self.next_piece_id = self.next_piece_id.saturating_add(1);
        self.placed_piece_kind.insert(piece_id, piece);
        let grid = piece_grid(piece, self.current_piece_rotation);
        let offset = piece_board_offset(piece);
        let piece_type = piece_type(piece);

        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }

                let board_x = self.current_piece_pos.x + gx as i32 - offset;
                let board_y = self.current_piece_pos.y - gy as i32 + offset;

                if board_x >= 0
                    && board_x < BOARD_WIDTH as i32
                    && board_y >= 0
                    && board_y < self.board.len() as i32
                {
                    self.board[board_y as usize][board_x as usize] = piece_type;
                    self.board_owner[board_y as usize][board_x as usize] = Some(piece_id);
                }
            }
        }
    }

    fn clear_lock_delay_state(&mut self) {
        self.grounded_lock_ms = 0;
        self.grounded_total_lock_ms = 0;
        self.grounded_for_lock = false;
    }

    fn handle_successful_adjustment(&mut self, piece_changed_location: bool) {
        if !piece_changed_location {
            return;
        }

        if self.grounded_for_lock && self.is_active_piece_grounded() {
            self.grounded_lock_ms = 0;
            self.grounded_for_lock = false;
            return;
        }

        self.clear_lock_delay_state();
    }

    fn is_active_piece_grounded(&self) -> bool {
        self.current_piece.is_some()
            && !self.is_valid_position(
                self.current_piece_pos + Vec2i::new(0, -1),
                self.current_piece_rotation,
            )
    }

    fn occupied_cells(piece: Piece, pos: Vec2i, rotation: u8) -> Vec<(i32, i32)> {
        let grid = piece_grid(piece, rotation);
        let offset = piece_board_offset(piece);
        let mut cells = Vec::new();

        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }

                cells.push((pos.x + gx as i32 - offset, pos.y - gy as i32 + offset));
            }
        }

        cells.sort_unstable();
        cells
    }

    fn piece_tile_role(piece: Piece, rotation: u8, gx: usize, gy: usize) -> PieceTileRole {
        match piece {
            Piece::I => {
                let grid = piece_grid(piece, rotation);
                if grid.cell(gx, gy) != 1 {
                    return PieceTileRole::Body;
                }
                let tip = if rotation % 2 == 0 {
                    (0..grid.size())
                        .rev()
                        .find(|&x| grid.cell(x, gy) == 1)
                        .map(|x| (x, gy))
                } else {
                    (0..grid.size())
                        .rev()
                        .find(|&y| grid.cell(gx, y) == 1)
                        .map(|y| (gx, y))
                };
                if tip == Some((gx, gy)) {
                    PieceTileRole::Tip
                } else {
                    PieceTileRole::Body
                }
            }
            _ => PieceTileRole::Body,
        }
    }

    fn tip_grid_cell(piece: Piece, rotation: u8) -> Option<(usize, usize)> {
        let grid = piece_grid(piece, rotation);
        for gy in 0..grid.size() {
            for gx in 0..grid.size() {
                if grid.cell(gx, gy) != 1 {
                    continue;
                }
                if Self::piece_tile_role(piece, rotation, gx, gy) == PieceTileRole::Tip {
                    return Some((gx, gy));
                }
            }
        }
        None
    }

    fn lock_active_piece(&mut self) {
        self.place_piece();
        self.clear_lock_delay_state();
        if !self.start_line_clear_phase_if_needed() {
            self.spawn_new_piece();
            return;
        }
        self.current_piece = None;
    }

    fn advance_line_clear_phase(&mut self, dt_ms: u32) -> bool {
        let (rows_to_clear, should_commit_now) = match &mut self.line_clear_phase {
            LineClearPhase::Idle => return false,
            LineClearPhase::Delay {
                rows,
                elapsed_ms,
                duration_ms,
            } => {
                let commit_now = if *duration_ms == 0 {
                    true
                } else {
                    *elapsed_ms = elapsed_ms.saturating_add(dt_ms);
                    *elapsed_ms >= *duration_ms
                };
                (rows.clone(), commit_now)
            }
        };

        if !should_commit_now {
            return false;
        }

        self.line_clear_phase = LineClearPhase::Idle;
        self.clear_specific_lines(rows_to_clear);
        if self.current_piece.is_none() {
            self.spawn_new_piece();
        }
        true
    }

    fn start_line_clear_phase_if_needed(&mut self) -> bool {
        let lines_to_clear = self.detect_full_rows();
        if lines_to_clear.is_empty() {
            return false;
        }
        self.line_clear_phase = LineClearPhase::Delay {
            rows: lines_to_clear,
            elapsed_ms: 0,
            duration_ms: self.line_clear_delay_ms,
        };
        true
    }

    fn detect_full_rows(&self) -> Vec<usize> {
        let mut lines_to_clear = Vec::new();
        for y in 0..self.board.len() {
            if self.board[y].iter().all(|&cell| cell != 0) {
                lines_to_clear.push(y);
            }
        }
        lines_to_clear
    }

    fn clear_specific_lines(&mut self, mut lines_to_clear: Vec<usize>) -> usize {
        if lines_to_clear.is_empty() {
            return 0;
        }

        // Collect cleared rows for reward counting before removing them.
        let cleared_rows: Vec<Vec<u8>> = lines_to_clear
            .iter()
            .map(|&y| self.board[y].clone())
            .collect();

        lines_to_clear.sort_unstable_by(|a, b| b.cmp(a));
        for line_y in &lines_to_clear {
            self.board.remove(*line_y);
            self.board_owner.remove(*line_y);
            self.board.push(vec![0; BOARD_WIDTH]);
            self.board_owner.push(vec![None; BOARD_WIDTH]);
        }
        self.cleanup_piece_owners();

        let cleared = lines_to_clear.len() as u32;
        self.lines_cleared = self.lines_cleared.saturating_add(cleared);
        self.score = self.score.saturating_add(line_clear_points(cleared));

        // Bottomwell: collect rewards from cleared rows, then only advance
        // depth for clears that actually include bottomwell earth cells.
        if self.bottomwell_enabled {
            let (ore, coins) = Self::count_rewards_in_rows(&cleared_rows);
            let bottomwell_clears = Self::count_bottomwell_clears(&cleared_rows);
            self.ore_collected = self.ore_collected.saturating_add(ore);
            self.coins_collected = self.coins_collected.saturating_add(coins);

            let reward_score = ore
                .saturating_mul(self.ore_score_value)
                .saturating_add(coins.saturating_mul(self.coin_score_value));
            self.score = self.score.saturating_add(reward_score);

            if self.depth_progress_paused {
                self.apply_active_wall_damage(lines_to_clear.len());
            } else {
                let revealed = self.reveal_earth_lines(bottomwell_clears);
                if revealed > 0 {
                    self.ensure_bottomwell_floor();
                }
            }
        }

        lines_to_clear.len()
    }

    fn try_rotation_with_kicks(&mut self, new_rotation: u8) -> bool {
        if self.current_piece.is_none() {
            return false;
        }

        for (dx, dy) in &GENERIC_KICK_OFFSETS {
            let test_pos = self.current_piece_pos + Vec2i::new(*dx, *dy);
            if self.is_valid_position(test_pos, new_rotation) {
                self.last_kick_offset = Vec2i::new(*dx, *dy);
                self.current_piece_pos = test_pos;
                return true;
            }
        }

        self.last_kick_offset = Vec2i::ZERO;
        false
    }
}

fn line_clear_points(lines: u32) -> u32 {
    // Minimal, deterministic scoring:
    // - 1/2/3/4 line clears: 100/300/500/800
    // - For >4 (only possible via tests / manual board edits), treat as multiple tetrises + remainder.
    let tetrises = lines / 4;
    let rem = lines % 4;

    let base = tetrises.saturating_mul(800);
    let rem_points = match rem {
        0 => 0,
        1 => 100,
        2 => 300,
        3 => 500,
        _ => 0,
    };

    base.saturating_add(rem_points)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Rng {
    state: u64,
}

impl Rng {
    fn new(seed: u64) -> Self {
        let seed = if seed == 0 {
            0x9E37_79B9_7F4A_7C15
        } else {
            seed
        };
        Self { state: seed }
    }

    fn next_u32(&mut self) -> u32 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }

}

const GENERIC_KICK_OFFSETS: [(i32, i32); 7] =
    [(0, 0), (-1, 0), (1, 0), (0, 1), (-2, 0), (2, 0), (0, 2)];

