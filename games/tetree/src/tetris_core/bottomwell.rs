use serde::{Deserialize, Serialize};

use super::{
    BOARD_WIDTH, CELL_COIN, CELL_DIRT, CELL_EMPTY, CELL_GARBAGE, CELL_GRASS, CELL_ORE, CELL_STONE,
    Rng, TetrisCore,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BottomwellRunMods {
    pub deep_shaft_rows: u32,
    pub ore_weight_points: u32,
    pub coin_weight_points: u32,
    pub ore_score_bonus: u32,
    pub coin_score_bonus: u32,
    pub ore_money_bonus: u32,
    pub coin_money_bonus: u32,
    pub hole_patch_chance_bp: u32,
    pub hole_align_chance_bp: u32,
}


#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DepthWallDef {
    pub id: String,
    pub depth_trigger: u64,
    pub hp: u32,
    pub biome_from: String,
    pub biome_to: String,
}

pub fn default_depth_wall_defs() -> Vec<DepthWallDef> {
    vec![DepthWallDef {
        id: "dirt_stone_wall".to_string(),
        depth_trigger: 5,
        hp: 24,
        biome_from: "dirt".to_string(),
        biome_to: "stone".to_string(),
    }]
}


impl TetrisCore {
    pub fn generate_earth_row(seed: u64, depth: u64) -> Vec<u8> {
        Self::generate_earth_row_with_tuning(seed, depth, 0, 0, 0, 0)
    }

    fn generate_earth_row_for_depth(&self, depth: u64) -> Vec<u8> {
        Self::generate_earth_row_with_tuning(
            self.background_seed,
            depth,
            self.ore_weight_points,
            self.coin_weight_points,
            self.hole_patch_chance_bp,
            self.hole_align_chance_bp,
        )
    }

    fn generate_earth_row_with_tuning(
        seed: u64,
        depth: u64,
        ore_weight_points: u32,
        coin_weight_points: u32,
        hole_patch_chance_bp: u32,
        hole_align_chance_bp: u32,
    ) -> Vec<u8> {
        let mixed = seed
            .wrapping_mul(0x5851_F42D_4C95_7F2D)
            .wrapping_add(depth.wrapping_mul(0x14057B7EF767814F));
        let mut rng = Rng::new(if mixed == 0 { 1 } else { mixed });

        // First-biome earth should match the Dirt piece material/appearance.
        let mut row = vec![CELL_DIRT; BOARD_WIDTH];

        // 1) base holes
        let mut hole_positions = vec![rng.next_u32() as usize % BOARD_WIDTH];
        let second_hole_roll = rng.next_u32() % 100;
        let wants_second_hole =
            (hole_patch_chance_bp > 0 || hole_align_chance_bp > 0) && second_hole_roll < 35;
        if wants_second_hole {
            let mut second = rng.next_u32() as usize % BOARD_WIDTH;
            if second == hole_positions[0] {
                second = (second + 1) % BOARD_WIDTH;
            }
            hole_positions.push(second);
        }

        // 2) patch pass
        if hole_positions.len() == 2 && (rng.next_u32() % 10_000) < hole_patch_chance_bp.min(10_000) {
            hole_positions.remove(1);
        }

        // 3) alignment pass
        if depth > 0
            && !hole_positions.is_empty()
            && (rng.next_u32() % 10_000) < hole_align_chance_bp.min(10_000)
        {
            let prev_mixed = seed
                .wrapping_mul(0x5851_F42D_4C95_7F2D)
                .wrapping_add((depth - 1).wrapping_mul(0x14057B7EF767814F));
            let mut prev_rng = Rng::new(if prev_mixed == 0 { 1 } else { prev_mixed });
            let prev_col = prev_rng.next_u32() as usize % BOARD_WIDTH;
            hole_positions[0] = prev_col;
            if hole_positions.len() > 1 && hole_positions[1] == prev_col {
                hole_positions.remove(1);
            }
        }

        for &pos in &hole_positions {
            row[pos] = CELL_EMPTY;
        }

        // 4) material fill pass
        let base_ore_threshold = if depth > 20 {
            15u32
        } else if depth > 10 {
            10u32
        } else {
            5u32
        };
        let base_coin_threshold = if depth > 30 {
            8u32
        } else if depth > 15 {
            4u32
        } else {
            2u32
        };
        let mut ore_threshold = base_ore_threshold.saturating_add(ore_weight_points).min(35);
        let coin_threshold = base_coin_threshold
            .saturating_add(coin_weight_points)
            .min(20);
        if ore_threshold.saturating_add(coin_threshold) > 60 {
            ore_threshold = 60u32.saturating_sub(coin_threshold.min(60));
        }

        for x in 0..BOARD_WIDTH {
            if row[x] == CELL_EMPTY {
                continue;
            }
            let roll = rng.next_u32() % 100;
            if roll < coin_threshold {
                row[x] = CELL_COIN;
            } else if roll < coin_threshold + ore_threshold {
                row[x] = CELL_ORE;
            } else if roll < coin_threshold + ore_threshold + 30 {
                row[x] = CELL_STONE;
            }
        }

        row
    }

    /// Pre-fill the bottom rows of the board with earth during init.
    pub(super) fn prefill_bottomwell(&mut self) {
        let count = self.initial_bottomwell_fill_rows().min(self.board.len());
        for i in 0..count {
            let row = if i + 1 == count {
                Self::generate_grass_surface_row(self.background_seed)
            } else {
                self.generate_earth_row_for_depth(self.earth_depth)
            };
            self.board[i] = row;
            self.board_owner[i] = vec![None; BOARD_WIDTH];
            self.earth_depth += 1;
        }
    }

    /// Generate the initial top bottomwell row as grass with one hole.
    fn generate_grass_surface_row(seed: u64) -> Vec<u8> {
        let mixed = seed ^ 0x9E37_79B9_7F4A_7C15;
        let mut rng = Rng::new(if mixed == 0 { 1 } else { mixed });
        let mut row = vec![CELL_GRASS; BOARD_WIDTH];
        let hole_pos = rng.next_u32() as usize % BOARD_WIDTH;
        row[hole_pos] = CELL_EMPTY;
        row
    }

    /// After clearing `n` lines, reveal `n` new earth rows from below
    /// and keep board height constant at the effective runtime height.
    pub(super) fn reveal_earth_lines(&mut self, n: usize) -> usize {
        let mut revealed = 0usize;
        for _ in 0..n {
            if self.try_activate_wall_for_next_depth() {
                break;
            }
            let row = self.generate_earth_row_for_depth(self.earth_depth);
            self.earth_depth += 1;
            // Insert at the bottom of the board.
            self.board.insert(0, row);
            self.board_owner.insert(0, vec![None; BOARD_WIDTH]);
            // Remove from the top to keep height constant.
            if self.board.len() > self.effective_board_height() {
                self.board.pop();
                self.board_owner.pop();
            }
            revealed += 1;
        }
        revealed
    }

    pub(super) fn active_wall_def(&self) -> Option<&DepthWallDef> {
        let id = self.active_wall_id.as_deref()?;
        self.depth_walls.iter().find(|def| def.id == id)
    }

    fn pending_wall_for_depth(&self, depth: u64) -> Option<&DepthWallDef> {
        self.depth_walls.iter().find(|def| {
            def.depth_trigger <= depth
                && !self.broken_walls.contains(&def.id)
                && self.active_wall_id.as_deref() != Some(def.id.as_str())
        })
    }

    pub(super) fn try_activate_wall_for_next_depth(&mut self) -> bool {
        if self.depth_progress_paused || self.active_wall_id.is_some() {
            return false;
        }

        let trigger_depth = self.earth_depth.saturating_add(1);
        let Some(def) = self.pending_wall_for_depth(trigger_depth).cloned() else {
            return false;
        };

        self.active_wall_id = Some(def.id);
        self.active_wall_hp_remaining = def.hp.max(1);
        self.depth_progress_paused = true;
        true
    }

    fn wall_damage_for_lines(&self, lines_cleared: usize) -> u32 {
        if lines_cleared == 0 {
            return 0;
        }
        let lines = lines_cleared as u32;
        let base = self.depth_wall_damage_per_line.saturating_mul(lines);
        if lines >= 2 {
            base.saturating_mul(self.depth_wall_multi_clear_bonus_percent) / 100
        } else {
            base
        }
    }

    pub(super) fn apply_active_wall_damage(&mut self, lines_cleared: usize) {
        if !self.depth_progress_paused || self.active_wall_id.is_none() || lines_cleared == 0 {
            return;
        }
        let damage = self.wall_damage_for_lines(lines_cleared);
        if damage == 0 {
            return;
        }

        self.active_wall_hp_remaining = self.active_wall_hp_remaining.saturating_sub(damage);
        if self.active_wall_hp_remaining > 0 {
            return;
        }

        let Some(wall_id) = self.active_wall_id.take() else {
            return;
        };
        self.active_wall_hp_remaining = 0;
        self.depth_progress_paused = false;
        self.broken_walls.insert(wall_id);
    }

    /// Ensure the bottomwell floor is maintained — bottom `bottomwell_rows`
    /// rows should be non-empty earth. If any are all-empty (shouldn't happen
    /// normally), regenerate them.
    pub(super) fn ensure_bottomwell_floor(&mut self) {
        let count = self.initial_bottomwell_fill_rows().min(self.board.len());
        for y in 0..count {
            let all_empty = self.board[y].iter().all(|&c| c == CELL_EMPTY);
            if all_empty {
                self.board[y] = self.generate_earth_row_for_depth(self.earth_depth);
                self.board_owner[y] = vec![None; BOARD_WIDTH];
                self.earth_depth += 1;
            }
        }
    }

    /// Count ore and coin cells in a set of rows (used for reward tracking).
    pub(super) fn count_rewards_in_rows(rows: &[Vec<u8>]) -> (u32, u32) {
        let mut ore = 0u32;
        let mut coins = 0u32;
        for row in rows {
            for &cell in row {
                if cell == CELL_ORE {
                    ore += 1;
                } else if cell == CELL_COIN {
                    coins += 1;
                }
            }
        }
        (ore, coins)
    }

    pub(super) fn count_bottomwell_clears(rows: &[Vec<u8>]) -> usize {
        rows.iter()
            .filter(|row| row.iter().any(|&cell| Self::is_bottomwell_cell(cell)))
            .count()
    }

    pub(super) fn is_bottomwell_cell(cell: u8) -> bool {
        matches!(
            cell,
            CELL_DIRT | CELL_GARBAGE | CELL_STONE | CELL_ORE | CELL_COIN | CELL_GRASS
        )
    }

}

#[cfg(test)]
mod bottomwell_tests {
    use super::super::{BOARD_HEIGHT, DEFAULT_BOTTOMWELL_ROWS, Piece};
    use super::*;

    fn make_bottomwell_core(seed: u64) -> TetrisCore {
        let mut core = TetrisCore::new(seed);
        core.set_available_pieces(Piece::all());
        core.set_bottomwell_enabled(true);
        core.initialize_game();
        core
    }

    fn default_bottomwell_height() -> usize {
        BOARD_HEIGHT + DEFAULT_BOTTOMWELL_ROWS
    }

    #[test]
    fn default_first_depth_wall_triggers_at_5() {
        let defs = default_depth_wall_defs();
        assert_eq!(defs.first().map(|def| def.depth_trigger), Some(5));
    }

    fn fill_clearable_row(core: &mut TetrisCore) {
        let target_y = 0;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, CELL_GARBAGE);
        }
    }

    fn fill_clearable_non_bottomwell_row(core: &mut TetrisCore) {
        let target_y = DEFAULT_BOTTOMWELL_ROWS;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, 1);
        }
    }

    fn make_wall_test_core(hp: u32) -> TetrisCore {
        let mut core = TetrisCore::new(7);
        core.set_available_pieces(Piece::all());
        core.set_bottomwell_enabled(true);
        core.set_depth_wall_defs(vec![DepthWallDef {
            id: "test_wall".to_string(),
            depth_trigger: (DEFAULT_BOTTOMWELL_ROWS as u64).saturating_add(1),
            hp,
            biome_from: "dirt".to_string(),
            biome_to: "stone".to_string(),
        }]);
        core.set_depth_wall_damage_tuning(4, 100);
        core.initialize_game();
        core
    }

    #[test]
    fn bottom_3_rows_exist_after_init() {
        let core = make_bottomwell_core(42);
        assert_eq!(core.board.len(), default_bottomwell_height());

        // Bottom 3 rows should have at least some non-empty cells.
        for y in 0..DEFAULT_BOTTOMWELL_ROWS {
            let non_empty = core.board[y].iter().filter(|&&c| c != CELL_EMPTY).count();
            assert!(
                non_empty > 0,
                "bottomwell row y={y} should have non-empty cells, got all empty"
            );
        }
    }

    #[test]
    fn bottom_rows_have_single_hole_for_playability() {
        let core = make_bottomwell_core(42);

        for y in 0..DEFAULT_BOTTOMWELL_ROWS {
            let holes = core.board[y].iter().filter(|&&c| c == CELL_EMPTY).count();
            assert_eq!(
                holes, 1,
                "bottomwell row y={y} should have 1 hole, got {holes}"
            );
        }
    }

    #[test]
    fn top_bottomwell_row_is_grass_with_single_hole() {
        let core = make_bottomwell_core(42);
        let top = DEFAULT_BOTTOMWELL_ROWS - 1;
        let row = &core.board[top];
        let holes = row.iter().filter(|&&c| c == CELL_EMPTY).count();
        assert_eq!(holes, 1, "top bottomwell row should keep exactly one hole");
        for &cell in row {
            assert!(
                cell == CELL_EMPTY || cell == CELL_GRASS,
                "top bottomwell row should contain only grass + one hole"
            );
        }
    }

    #[test]
    fn earth_depth_equals_bottomwell_rows_after_init() {
        let core = make_bottomwell_core(42);
        assert_eq!(core.earth_depth, DEFAULT_BOTTOMWELL_ROWS as u64);
    }

    #[test]
    fn board_height_constant_after_init() {
        let core = make_bottomwell_core(42);
        assert_eq!(core.board.len(), default_bottomwell_height());
    }

    #[test]
    fn generation_is_deterministic_by_seed_depth() {
        let row_a = TetrisCore::generate_earth_row(42, 0);
        let row_b = TetrisCore::generate_earth_row(42, 0);
        assert_eq!(row_a, row_b, "same seed+depth must produce identical rows");

        let row_c = TetrisCore::generate_earth_row(42, 1);
        assert_ne!(
            row_a, row_c,
            "different depths should (usually) produce different rows"
        );

        let row_d = TetrisCore::generate_earth_row(99, 0);
        assert_ne!(
            row_a, row_d,
            "different seeds should (usually) produce different rows"
        );
    }

    #[test]
    fn clearing_1_line_reveals_1_earth_line() {
        let mut core = make_bottomwell_core(42);
        let depth_before = core.earth_depth;

        // Clearing an earth row should reveal exactly one new earth row.
        let target_y = 0;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, CELL_GARBAGE);
        }

        let cleared = core.clear_lines();
        assert_eq!(cleared, 1, "should clear exactly 1 line");
        assert_eq!(
            core.earth_depth,
            depth_before + 1,
            "earth_depth should advance by 1"
        );
        assert_eq!(
            core.board.len(),
            default_bottomwell_height(),
            "board height must stay constant"
        );
    }

    #[test]
    fn clearing_the_grass_row_removes_grass_property() {
        let mut core = make_bottomwell_core(42);
        let top = DEFAULT_BOTTOMWELL_ROWS - 1;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, top, CELL_GRASS);
        }

        let cleared = core.clear_lines();
        assert_eq!(cleared, 1, "expected the full grass row to clear");
        let grass_cells = core
            .board
            .iter()
            .flat_map(|row| row.iter())
            .filter(|&&cell| cell == CELL_GRASS)
            .count();
        assert_eq!(
            grass_cells, 0,
            "cleared grass row should not be regenerated"
        );
    }

    #[test]
    fn clearing_non_bottomwell_line_does_not_reveal_earth_line() {
        let mut core = make_bottomwell_core(42);
        let depth_before = core.earth_depth;

        let target_y = DEFAULT_BOTTOMWELL_ROWS;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, 1);
        }

        let cleared = core.clear_lines();
        assert_eq!(cleared, 1, "should clear exactly 1 line");
        assert_eq!(
            core.earth_depth, depth_before,
            "non-bottomwell clears should not reveal new earth rows"
        );
    }

    #[test]
    fn clearing_n_lines_reveals_n_earth_lines() {
        let mut core = make_bottomwell_core(42);
        let depth_before = core.earth_depth;

        // Fill 2 bottomwell rows so both clears count as digging clears.
        for n in 0..2 {
            let target_y = n;
            for x in 0..BOARD_WIDTH {
                core.set_cell(x, target_y, CELL_GARBAGE);
            }
        }

        let cleared = core.clear_lines();
        assert_eq!(cleared, 2, "should clear 2 lines");
        assert_eq!(
            core.earth_depth,
            depth_before + 2,
            "earth_depth should advance by 2"
        );
        assert_eq!(
            core.board.len(),
            default_bottomwell_height(),
            "board height must stay constant"
        );
    }

    #[test]
    fn board_height_always_stays_constant_after_clears() {
        let mut core = make_bottomwell_core(123);

        // Simulate several clears.
        for round in 0..5 {
            let target_y = DEFAULT_BOTTOMWELL_ROWS;
            for x in 0..BOARD_WIDTH {
                core.set_cell(x, target_y, 1);
            }
            let cleared = core.clear_lines();
            assert!(cleared >= 1, "round {round}: should clear at least 1 line");
            assert_eq!(
                core.board.len(),
                default_bottomwell_height(),
                "round {round}: board height must remain {}",
                default_bottomwell_height()
            );
        }
    }

    #[test]
    fn deep_shaft_rows_expand_effective_board_height() {
        let mut core = TetrisCore::new(42);
        core.set_available_pieces(Piece::all());
        core.set_bottomwell_enabled(true);
        core.set_bottomwell_run_mods(BottomwellRunMods {
            deep_shaft_rows: 2,
            ..BottomwellRunMods::default()
        });
        core.initialize_game();
        assert_eq!(
            core.board.len(),
            BOARD_HEIGHT + DEFAULT_BOTTOMWELL_ROWS + 2,
            "deep shaft rows should extend runtime board height"
        );
        assert_eq!(
            core.earth_depth,
            (DEFAULT_BOTTOMWELL_ROWS + 2) as u64,
            "deep shaft visibility should also prefill matching bottomwell rows"
        );
    }

    #[test]
    fn bottomwell_disabled_does_not_prefill() {
        let mut core = TetrisCore::new(42);
        core.set_available_pieces(Piece::all());
        // bottomwell_enabled is false by default.
        core.initialize_game();

        // All rows should be empty (except active piece doesn't write to board until locked).
        for y in 0..BOARD_HEIGHT {
            let non_empty = core.board[y].iter().filter(|&&c| c != CELL_EMPTY).count();
            assert_eq!(
                non_empty, 0,
                "row y={y} should be empty when bottomwell is disabled"
            );
        }
        assert_eq!(core.earth_depth, 0);
    }

    #[test]
    fn ore_and_coin_rewards_tracked_on_clear() {
        let mut core = make_bottomwell_core(42);

        // Manually place ore and coin cells in a clearable row.
        let target_y = DEFAULT_BOTTOMWELL_ROWS;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, 1);
        }
        // Put some ore/coin in that row.
        core.set_cell(0, target_y, CELL_ORE);
        core.set_cell(1, target_y, CELL_COIN);

        let ore_before = core.ore_collected;
        let coins_before = core.coins_collected;

        let cleared = core.clear_lines();
        assert_eq!(cleared, 1);
        assert_eq!(core.ore_collected, ore_before + 1);
        assert_eq!(core.coins_collected, coins_before + 1);
    }

    #[test]
    fn refinery_bonus_increases_score_and_meta_money() {
        let mut core = make_bottomwell_core(42);
        core.set_bottomwell_run_mods(BottomwellRunMods {
            ore_score_bonus: 25,
            coin_score_bonus: 60,
            ore_money_bonus: 1,
            coin_money_bonus: 3,
            ..BottomwellRunMods::default()
        });

        let target_y = DEFAULT_BOTTOMWELL_ROWS;
        for x in 0..BOARD_WIDTH {
            core.set_cell(x, target_y, 1);
        }
        core.set_cell(0, target_y, CELL_ORE);
        core.set_cell(1, target_y, CELL_COIN);

        let score_before = core.score();
        assert_eq!(core.clear_lines(), 1);
        let score_gain = core.score().saturating_sub(score_before);
        assert_eq!(score_gain, 100 + 75 + 260);
        assert_eq!(core.refinery_money_from_collected_resources(), 4);
    }

    #[test]
    fn weighting_mods_increase_ore_and_coin_generation() {
        let mut base_ore = 0u32;
        let mut base_coin = 0u32;
        let mut mod_ore = 0u32;
        let mut mod_coin = 0u32;
        for depth in 20..120 {
            let base = TetrisCore::generate_earth_row_with_tuning(42, depth, 0, 0, 0, 0);
            let tuned = TetrisCore::generate_earth_row_with_tuning(42, depth, 6, 3, 0, 0);
            for cell in base {
                if cell == CELL_ORE {
                    base_ore += 1;
                } else if cell == CELL_COIN {
                    base_coin += 1;
                }
            }
            for cell in tuned {
                if cell == CELL_ORE {
                    mod_ore += 1;
                } else if cell == CELL_COIN {
                    mod_coin += 1;
                }
            }
        }
        assert!(mod_ore > base_ore, "ore weighting should increase ore frequency");
        assert!(mod_coin > base_coin, "coin weighting should increase coin frequency");
    }

    #[test]
    fn generate_earth_row_has_correct_width() {
        let row = TetrisCore::generate_earth_row(42, 0);
        assert_eq!(row.len(), BOARD_WIDTH);
    }

    #[test]
    fn generate_earth_row_contains_only_valid_cell_types() {
        for depth in 0..50 {
            let row = TetrisCore::generate_earth_row(42, depth);
            for &cell in &row {
                assert!(
                    cell == CELL_EMPTY
                        || cell == CELL_DIRT
                        || cell == CELL_GARBAGE
                        || cell == CELL_STONE
                        || cell == CELL_ORE
                        || cell == CELL_COIN,
                    "unexpected cell type {cell} at depth {depth}"
                );
            }
        }
    }

    #[test]
    fn generate_earth_row_does_not_emit_grass_cells() {
        for depth in 0..50 {
            let row = TetrisCore::generate_earth_row(42, depth);
            assert!(
                row.iter().all(|&cell| cell != CELL_GRASS),
                "earth generation should not include grass at depth {depth}"
            );
        }
    }

    #[test]
    fn wall_activates_at_trigger_depth_and_pauses_reveal() {
        let mut core = make_wall_test_core(8);
        let depth_before = core.earth_depth();

        fill_clearable_row(&mut core);
        assert_eq!(core.clear_lines(), 1);
        assert_eq!(core.active_wall_id(), Some("test_wall"));
        assert_eq!(core.active_wall_hp_remaining(), 8);
        assert!(core.depth_progress_paused());
        assert_eq!(
            core.earth_depth(),
            depth_before,
            "depth should stop advancing as soon as the wall activates"
        );
    }

    #[test]
    fn active_wall_damage_breaks_and_unpauses_depth_progression() {
        let mut core = make_wall_test_core(8);

        // Activate wall using a bottomwell clear.
        fill_clearable_row(&mut core);
        assert_eq!(core.clear_lines(), 1);
        let depth_at_activation = core.earth_depth();

        // While paused, non-bottomwell clears still damage the wall.
        fill_clearable_non_bottomwell_row(&mut core);
        assert_eq!(core.clear_lines(), 1);
        assert_eq!(core.active_wall_hp_remaining(), 4);
        assert!(core.depth_progress_paused());
        assert_eq!(
            core.earth_depth(),
            depth_at_activation,
            "depth remains frozen while a wall is active"
        );

        fill_clearable_non_bottomwell_row(&mut core);
        assert_eq!(core.clear_lines(), 1);
        assert_eq!(core.active_wall_id(), None);
        assert_eq!(core.active_wall_hp_remaining(), 0);
        assert!(!core.depth_progress_paused());

        // Depth only resumes when we clear another bottomwell row.
        fill_clearable_row(&mut core);
        assert_eq!(core.clear_lines(), 1);
        assert!(
            core.earth_depth() >= depth_at_activation + 1,
            "depth progression should resume on the clear after the break"
        );
    }

    #[test]
    fn broken_walls_carry_forward_from_a_restored_state() {
        let mut first_run = make_wall_test_core(4);
        fill_clearable_row(&mut first_run);
        assert_eq!(first_run.clear_lines(), 1);
        fill_clearable_non_bottomwell_row(&mut first_run);
        assert_eq!(first_run.clear_lines(), 1);
        assert!(first_run.broken_walls.contains("test_wall"));

        let snapshot = serde_json::to_value(&first_run).unwrap();
        let restored = serde_json::from_value(snapshot).unwrap();
        let mut second_run = make_wall_test_core(4);
        assert!(second_run.broken_walls.is_empty());
        second_run.inherit_depth_wall_progress(&restored);
        let depth_before = second_run.earth_depth();
        fill_clearable_row(&mut second_run);
        assert_eq!(second_run.clear_lines(), 1);
        assert_eq!(second_run.active_wall_id(), None);
        assert!(!second_run.depth_progress_paused());
        assert_eq!(
            second_run.earth_depth(),
            depth_before + 1,
            "a previously broken wall should no longer block progression"
        );
    }
}
