use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};

use engine::graphics::Renderer2d;

use crate::skilltree::{SkillTreeDef, skilltree_world_bounds};
use crate::tetris_core::Vec2i;

use super::fill_rect_i32;

const COLOR_SKILLTREE_LINK: [u8; 4] = [110, 110, 150, 255];
const SKILLTREE_LINK_THICKNESS: u32 = 2;
const SKILLTREE_ARROW_CAP_LENGTH: i32 = 8;
const SKILLTREE_ARROW_CAP_SPREAD: i32 = 4;
const SKILLTREE_ROUTE_BOUNDS_PAD_CELLS: i32 = 8;
const SKILLTREE_ROUTE_STEP_COST: i32 = 10;
const SKILLTREE_ROUTE_TURN_PENALTY: i32 = 8;
const SKILLTREE_ROUTE_OVERLAP_PENALTY: i32 = 2;

#[derive(Debug, Clone, Copy)]
pub(super) struct NodeScreenBox {
    pub(super) min_x: u32,
    pub(super) min_y: u32,
}

pub(super) fn node_screen_bbox(
    node: &crate::skilltree::SkillNodeDef,
    grid_cam_min_x: i32,
    grid_cam_min_y: i32,
    grid_rows: u32,
    grid_cell_i32: i32,
    _grid_cell: u32,
    grid_view_x0: i32,
    grid_view_y0: i32,
    grid_view_x1: i32,
    grid_view_y1: i32,
    grid_pan_px_x: i32,
    grid_pan_px_y: i32,
) -> Option<NodeScreenBox> {
    let mut bbox_min_x: Option<u32> = None;
    let mut bbox_min_y: Option<u32> = None;

    for rel in &node.shape {
        let wx = node.pos.x + rel.x;
        let wy = node.pos.y + rel.y;
        let col = wx - grid_cam_min_x;
        let row_from_bottom = wy - grid_cam_min_y;
        let row_from_top = grid_rows as i32 - 1 - row_from_bottom;

        let px = grid_view_x0
            .saturating_add(col.saturating_mul(grid_cell_i32))
            .saturating_add(grid_pan_px_x);
        let py = grid_view_y0
            .saturating_add(row_from_top.saturating_mul(grid_cell_i32))
            .saturating_add(grid_pan_px_y);

        let cell_x1 = px.saturating_add(grid_cell_i32);
        let cell_y1 = py.saturating_add(grid_cell_i32);
        let overlaps = cell_x1 > grid_view_x0
            && px < grid_view_x1
            && cell_y1 > grid_view_y0
            && py < grid_view_y1;
        if !overlaps {
            continue;
        }

        let px0 = px.max(0) as u32;
        let py0 = py.max(0) as u32;
        bbox_min_x = Some(bbox_min_x.map(|v| v.min(px0)).unwrap_or(px0));
        bbox_min_y = Some(bbox_min_y.map(|v| v.min(py0)).unwrap_or(py0));
    }

    Some(NodeScreenBox {
        min_x: bbox_min_x?,
        min_y: bbox_min_y?,
    })
}

#[derive(Debug, Clone, Copy)]
pub(super) struct SkilltreeGridTransform {
    pub(super) grid_cam_min_x: i32,
    pub(super) grid_cam_min_y: i32,
    pub(super) grid_rows: i32,
    pub(super) grid_cell_i32: i32,
    pub(super) grid_view_x0: i32,
    pub(super) grid_view_y0: i32,
    pub(super) grid_pan_px_x: i32,
    pub(super) grid_pan_px_y: i32,
}

impl SkilltreeGridTransform {
    fn world_cell_top_left_px(&self, world: Vec2i) -> (i32, i32) {
        let col = world.x.saturating_sub(self.grid_cam_min_x);
        let row_from_bottom = world.y.saturating_sub(self.grid_cam_min_y);
        let row_from_top = self
            .grid_rows
            .saturating_sub(1)
            .saturating_sub(row_from_bottom);
        let px = self
            .grid_view_x0
            .saturating_add(col.saturating_mul(self.grid_cell_i32))
            .saturating_add(self.grid_pan_px_x);
        let py = self
            .grid_view_y0
            .saturating_add(row_from_top.saturating_mul(self.grid_cell_i32))
            .saturating_add(self.grid_pan_px_y);
        (px, py)
    }

    fn world_cell_center_px(&self, world: Vec2i) -> (i32, i32) {
        let (px, py) = self.world_cell_top_left_px(world);
        (
            px.saturating_add(self.grid_cell_i32 / 2),
            py.saturating_add(self.grid_cell_i32 / 2),
        )
    }

    fn world_cell_edge_mid_px(&self, world: Vec2i, dir: CardinalDir) -> (i32, i32) {
        let (px, py) = self.world_cell_top_left_px(world);
        let mid = self.grid_cell_i32 / 2;
        match dir {
            CardinalDir::Right => (
                px.saturating_add(self.grid_cell_i32.saturating_sub(1)),
                py.saturating_add(mid),
            ),
            CardinalDir::Left => (px, py.saturating_add(mid)),
            CardinalDir::Up => (px.saturating_add(mid), py),
            CardinalDir::Down => (
                px.saturating_add(mid),
                py.saturating_add(self.grid_cell_i32.saturating_sub(1)),
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum CardinalDir {
    Right,
    Up,
    Left,
    Down,
}

impl CardinalDir {
    const ORDER: [CardinalDir; 4] = [
        CardinalDir::Right,
        CardinalDir::Up,
        CardinalDir::Left,
        CardinalDir::Down,
    ];

    fn delta(self) -> Vec2i {
        match self {
            CardinalDir::Right => Vec2i::new(1, 0),
            CardinalDir::Up => Vec2i::new(0, 1),
            CardinalDir::Left => Vec2i::new(-1, 0),
            CardinalDir::Down => Vec2i::new(0, -1),
        }
    }

    fn opposite(self) -> Self {
        match self {
            CardinalDir::Right => CardinalDir::Left,
            CardinalDir::Up => CardinalDir::Down,
            CardinalDir::Left => CardinalDir::Right,
            CardinalDir::Down => CardinalDir::Up,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RouteBounds {
    min: Vec2i,
    max: Vec2i,
}

impl RouteBounds {
    fn contains(self, p: Vec2i) -> bool {
        p.x >= self.min.x && p.y >= self.min.y && p.x <= self.max.x && p.y <= self.max.y
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SkilltreeBoundaryPort {
    /// Outside world cell where routing starts/ends.
    route_cell: Vec2i,
    /// Node world cell that owns this boundary port.
    touch_cell: Vec2i,
    /// Direction from `touch_cell` toward `route_cell`.
    outward_dir: CardinalDir,
}

#[derive(Debug, Clone)]
struct SkilltreeNodeLinkData {
    anchor: Vec2i,
    ports: Vec<SkilltreeBoundaryPort>,
}

#[derive(Debug, Clone)]
struct SkilltreeLinkGeometry {
    occupancy: HashSet<(i32, i32)>,
    nodes: HashMap<String, SkilltreeNodeLinkData>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OpenRouteNode {
    key: RouteNodeKey,
    g: i32,
    f: i32,
    serial: usize,
}

impl Ord for OpenRouteNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .cmp(&self.f)
            .then_with(|| other.g.cmp(&self.g))
            .then_with(|| other.serial.cmp(&self.serial))
            .then_with(|| other.key.cmp(&self.key))
    }
}

impl PartialOrd for OpenRouteNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

type RouteNodeKey = ((i32, i32), Option<CardinalDir>);

fn world_key(cell: Vec2i) -> (i32, i32) {
    (cell.x, cell.y)
}

fn manhattan_distance(a: Vec2i, b: Vec2i) -> i32 {
    a.x.saturating_sub(b.x)
        .abs()
        .saturating_add(a.y.saturating_sub(b.y).abs())
}

fn skilltree_route_bounds(def: &SkillTreeDef) -> RouteBounds {
    if let Some(bounds) = skilltree_world_bounds(def) {
        return RouteBounds {
            min: Vec2i::new(
                bounds
                    .min
                    .x
                    .saturating_sub(SKILLTREE_ROUTE_BOUNDS_PAD_CELLS),
                bounds
                    .min
                    .y
                    .saturating_sub(SKILLTREE_ROUTE_BOUNDS_PAD_CELLS),
            ),
            max: Vec2i::new(
                bounds
                    .max
                    .x
                    .saturating_add(SKILLTREE_ROUTE_BOUNDS_PAD_CELLS),
                bounds
                    .max
                    .y
                    .saturating_add(SKILLTREE_ROUTE_BOUNDS_PAD_CELLS),
            ),
        };
    }

    RouteBounds {
        min: Vec2i::new(
            -SKILLTREE_ROUTE_BOUNDS_PAD_CELLS,
            -SKILLTREE_ROUTE_BOUNDS_PAD_CELLS,
        ),
        max: Vec2i::new(
            SKILLTREE_ROUTE_BOUNDS_PAD_CELLS,
            SKILLTREE_ROUTE_BOUNDS_PAD_CELLS,
        ),
    }
}

fn build_node_boundary_ports(
    cells: &[Vec2i],
    occupancy: &HashSet<(i32, i32)>,
) -> Vec<SkilltreeBoundaryPort> {
    let mut ports = Vec::new();
    let mut seen = HashSet::new();
    let node_cells: HashSet<(i32, i32)> = cells.iter().copied().map(world_key).collect();

    for cell in cells {
        for dir in CardinalDir::ORDER {
            let delta = dir.delta();
            let route_cell = Vec2i::new(
                cell.x.saturating_add(delta.x),
                cell.y.saturating_add(delta.y),
            );
            let key = world_key(route_cell);
            if node_cells.contains(&key) || occupancy.contains(&key) {
                continue;
            }
            if seen.insert(key) {
                ports.push(SkilltreeBoundaryPort {
                    route_cell,
                    touch_cell: *cell,
                    outward_dir: dir,
                });
            }
        }
    }

    // If every boundary candidate is occupied by another node, keep a deterministic fallback
    // set so links still render.
    if ports.is_empty() {
        for cell in cells {
            for dir in CardinalDir::ORDER {
                let delta = dir.delta();
                let route_cell = Vec2i::new(
                    cell.x.saturating_add(delta.x),
                    cell.y.saturating_add(delta.y),
                );
                let key = world_key(route_cell);
                if node_cells.contains(&key) {
                    continue;
                }
                if seen.insert(key) {
                    ports.push(SkilltreeBoundaryPort {
                        route_cell,
                        touch_cell: *cell,
                        outward_dir: dir,
                    });
                }
            }
        }
    }

    if ports.is_empty() {
        let fallback = *cells.first().unwrap_or(&Vec2i::ZERO);
        ports.push(SkilltreeBoundaryPort {
            route_cell: fallback,
            touch_cell: fallback,
            outward_dir: CardinalDir::Right,
        });
    }
    ports.sort_by_key(|p| {
        (
            p.route_cell.x,
            p.route_cell.y,
            p.touch_cell.x,
            p.touch_cell.y,
            p.outward_dir,
        )
    });
    ports
}

fn build_skilltree_link_geometry(def: &SkillTreeDef) -> SkilltreeLinkGeometry {
    let mut occupancy = HashSet::new();
    let mut cells_by_node = HashMap::new();
    for node in &def.nodes {
        let mut cells = Vec::new();
        for rel in &node.shape {
            let world = Vec2i::new(
                node.pos.x.saturating_add(rel.x),
                node.pos.y.saturating_add(rel.y),
            );
            cells.push(world);
            occupancy.insert(world_key(world));
        }
        cells.sort_by_key(|p| (p.x, p.y));
        if cells.is_empty() {
            cells.push(node.pos);
            occupancy.insert(world_key(node.pos));
        }
        cells_by_node.insert(node.id.clone(), cells);
    }

    let mut nodes = HashMap::new();
    for node in &def.nodes {
        let cells = cells_by_node
            .get(node.id.as_str())
            .cloned()
            .unwrap_or_else(|| vec![node.pos]);
        let ports = build_node_boundary_ports(&cells, &occupancy);
        nodes.insert(
            node.id.clone(),
            SkilltreeNodeLinkData {
                anchor: node.pos,
                ports,
            },
        );
    }

    SkilltreeLinkGeometry { occupancy, nodes }
}

fn ordered_ports_for_target(
    ports: &[SkilltreeBoundaryPort],
    target_anchor: Vec2i,
) -> Vec<SkilltreeBoundaryPort> {
    let mut ordered = ports.to_vec();
    ordered.sort_by_key(|port| {
        (
            manhattan_distance(port.route_cell, target_anchor),
            port.route_cell.x,
            port.route_cell.y,
            port.touch_cell.x,
            port.touch_cell.y,
            port.outward_dir,
        )
    });
    ordered
}

fn choose_link_ports(
    source: &SkilltreeNodeLinkData,
    target: &SkilltreeNodeLinkData,
) -> Option<(SkilltreeBoundaryPort, SkilltreeBoundaryPort)> {
    let source_ports = ordered_ports_for_target(&source.ports, target.anchor);
    let target_ports = ordered_ports_for_target(&target.ports, source.anchor);
    let mut best: Option<(
        (
            i32,
            usize,
            usize,
            i32,
            i32,
            i32,
            i32,
            i32,
            i32,
            CardinalDir,
            CardinalDir,
        ),
        SkilltreeBoundaryPort,
        SkilltreeBoundaryPort,
    )> = None;
    for (source_idx, source_port) in source_ports.iter().copied().enumerate() {
        for (target_idx, target_port) in target_ports.iter().copied().enumerate() {
            let score = (
                manhattan_distance(source_port.route_cell, target_port.route_cell),
                source_idx,
                target_idx,
                source_port.route_cell.x,
                source_port.route_cell.y,
                target_port.route_cell.x,
                target_port.route_cell.y,
                source_port.touch_cell.x,
                source_port.touch_cell.y,
                source_port.outward_dir,
                target_port.outward_dir,
            );
            let replace = best
                .as_ref()
                .map(|(best_score, _, _)| score < *best_score)
                .unwrap_or(true);
            if replace {
                best = Some((score, source_port, target_port));
            }
        }
    }
    best.map(|(_, source_port, target_port)| (source_port, target_port))
}

fn ordered_skilltree_edge_indices(def: &SkillTreeDef) -> Vec<(usize, usize)> {
    let mut id_to_index = HashMap::new();
    for (idx, node) in def.nodes.iter().enumerate() {
        id_to_index.insert(node.id.as_str(), idx);
    }

    let mut edges = Vec::new();
    for (target_idx, node) in def.nodes.iter().enumerate() {
        let mut source_indices: Vec<usize> = node
            .requires
            .iter()
            .filter_map(|req| id_to_index.get(req.as_str()).copied())
            .collect();
        source_indices.sort_unstable_by(|a, b| def.nodes[*a].id.cmp(&def.nodes[*b].id));
        for source_idx in source_indices {
            edges.push((source_idx, target_idx));
        }
    }
    edges
}

fn route_key_pos(key: RouteNodeKey) -> Vec2i {
    Vec2i::new((key.0).0, (key.0).1)
}

fn reconstruct_route_path(
    start_key: RouteNodeKey,
    end_key: RouteNodeKey,
    came_from: &HashMap<RouteNodeKey, RouteNodeKey>,
) -> Vec<Vec2i> {
    let mut current = end_key;
    let mut path = vec![route_key_pos(current)];
    while current != start_key {
        let Some(prev) = came_from.get(&current).copied() else {
            return Vec::new();
        };
        current = prev;
        path.push(route_key_pos(current));
    }
    path.reverse();
    path
}

fn append_axis_steps(path: &mut Vec<Vec2i>, to: Vec2i) {
    let Some(mut current) = path.last().copied() else {
        return;
    };
    let dx = to.x.saturating_sub(current.x);
    let dy = to.y.saturating_sub(current.y);
    let step_x = dx.signum();
    let step_y = dy.signum();
    if step_x != 0 && step_y != 0 {
        return;
    }
    while current != to {
        current = Vec2i::new(
            current.x.saturating_add(step_x),
            current.y.saturating_add(step_y),
        );
        path.push(current);
    }
}

fn orthogonal_path_via_corner(start: Vec2i, corner: Vec2i, end: Vec2i) -> Vec<Vec2i> {
    let mut path = vec![start];
    append_axis_steps(&mut path, corner);
    append_axis_steps(&mut path, end);
    path
}

fn fallback_skill_link_route(
    start: Vec2i,
    end: Vec2i,
    occupancy: &HashSet<(i32, i32)>,
    bounds: RouteBounds,
    existing_routes: &HashMap<(i32, i32), u32>,
) -> Vec<Vec2i> {
    if start == end {
        return vec![start];
    }

    let mut corners = vec![Vec2i::new(end.x, start.y), Vec2i::new(start.x, end.y)];
    corners.dedup();
    let mut best: Option<((i32, i32, i32, usize), Vec<Vec2i>)> = None;
    for (candidate_idx, corner) in corners.into_iter().enumerate() {
        let candidate = orthogonal_path_via_corner(start, corner, end);
        if candidate.is_empty() {
            continue;
        }
        let mut out_of_bounds_count = 0i32;
        let mut blocked_count = 0i32;
        let mut overlap_cost = 0i32;
        for (idx, cell) in candidate.iter().copied().enumerate() {
            if !bounds.contains(cell) {
                out_of_bounds_count = out_of_bounds_count.saturating_add(1);
            }
            if idx > 0 && idx + 1 < candidate.len() && occupancy.contains(&world_key(cell)) {
                blocked_count = blocked_count.saturating_add(1);
            }
            overlap_cost = overlap_cost.saturating_add(
                existing_routes
                    .get(&world_key(cell))
                    .copied()
                    .unwrap_or_default() as i32,
            );
        }
        let score = (
            out_of_bounds_count,
            blocked_count,
            overlap_cost,
            candidate_idx,
        );
        let replace = best
            .as_ref()
            .map(|(best_score, _)| score < *best_score)
            .unwrap_or(true);
        if replace {
            best = Some((score, candidate));
        }
    }

    best.map(|(_, route)| route)
        .unwrap_or_else(|| orthogonal_path_via_corner(start, Vec2i::new(end.x, start.y), end))
}

fn route_skill_link(
    world_start_port: Vec2i,
    world_end_port: Vec2i,
    occupancy: &HashSet<(i32, i32)>,
    bounds: RouteBounds,
    existing_routes: &HashMap<(i32, i32), u32>,
) -> Vec<Vec2i> {
    if world_start_port == world_end_port {
        return vec![world_start_port];
    }

    let start_key: RouteNodeKey = ((world_start_port.x, world_start_port.y), None);
    let mut open = BinaryHeap::new();
    let mut g_score: HashMap<RouteNodeKey, i32> = HashMap::new();
    let mut came_from: HashMap<RouteNodeKey, RouteNodeKey> = HashMap::new();
    g_score.insert(start_key, 0);
    let mut serial_counter = 1usize;
    open.push(OpenRouteNode {
        key: start_key,
        g: 0,
        f: manhattan_distance(world_start_port, world_end_port)
            .saturating_mul(SKILLTREE_ROUTE_STEP_COST),
        serial: 0,
    });

    let width = bounds
        .max
        .x
        .saturating_sub(bounds.min.x)
        .saturating_add(1)
        .max(1) as usize;
    let height = bounds
        .max
        .y
        .saturating_sub(bounds.min.y)
        .saturating_add(1)
        .max(1) as usize;
    let max_expansions = width.saturating_mul(height).saturating_mul(8).max(256);
    let mut expansions = 0usize;

    while let Some(current) = open.pop() {
        expansions = expansions.saturating_add(1);
        if expansions > max_expansions {
            break;
        }

        let Some(best_seen_g) = g_score.get(&current.key).copied() else {
            continue;
        };
        if current.g > best_seen_g {
            continue;
        }

        let current_pos = route_key_pos(current.key);
        if current_pos == world_end_port {
            let route = reconstruct_route_path(start_key, current.key, &came_from);
            if route.len() >= 2 {
                return route;
            }
            break;
        }

        for dir in CardinalDir::ORDER {
            let delta = dir.delta();
            let next_pos = Vec2i::new(
                current_pos.x.saturating_add(delta.x),
                current_pos.y.saturating_add(delta.y),
            );
            if !bounds.contains(next_pos) {
                continue;
            }
            if next_pos != world_start_port
                && next_pos != world_end_port
                && occupancy.contains(&world_key(next_pos))
            {
                continue;
            }

            let mut step_cost = SKILLTREE_ROUTE_STEP_COST;
            if let Some(prev_dir) = current.key.1 {
                if prev_dir != dir {
                    step_cost = step_cost.saturating_add(SKILLTREE_ROUTE_TURN_PENALTY);
                }
            }
            let overlap_penalty = existing_routes
                .get(&world_key(next_pos))
                .copied()
                .unwrap_or_default() as i32;
            step_cost = step_cost
                .saturating_add(overlap_penalty.saturating_mul(SKILLTREE_ROUTE_OVERLAP_PENALTY));
            let next_g = current.g.saturating_add(step_cost);
            let next_key: RouteNodeKey = ((next_pos.x, next_pos.y), Some(dir));
            if next_g >= g_score.get(&next_key).copied().unwrap_or(i32::MAX) {
                continue;
            }
            g_score.insert(next_key, next_g);
            came_from.insert(next_key, current.key);
            let heuristic = manhattan_distance(next_pos, world_end_port)
                .saturating_mul(SKILLTREE_ROUTE_STEP_COST);
            open.push(OpenRouteNode {
                key: next_key,
                g: next_g,
                f: next_g.saturating_add(heuristic),
                serial: serial_counter,
            });
            serial_counter = serial_counter.saturating_add(1);
        }
    }

    fallback_skill_link_route(
        world_start_port,
        world_end_port,
        occupancy,
        bounds,
        existing_routes,
    )
}

fn step_direction(from: Vec2i, to: Vec2i) -> Option<CardinalDir> {
    let dx = to.x.saturating_sub(from.x);
    let dy = to.y.saturating_sub(from.y);
    if dy == 0 && dx > 0 {
        Some(CardinalDir::Right)
    } else if dy == 0 && dx < 0 {
        Some(CardinalDir::Left)
    } else if dx == 0 && dy > 0 {
        Some(CardinalDir::Up)
    } else if dx == 0 && dy < 0 {
        Some(CardinalDir::Down)
    } else {
        None
    }
}

fn compress_route_corners(route: &[Vec2i]) -> Vec<Vec2i> {
    if route.len() <= 2 {
        return route.to_vec();
    }
    let mut corners = vec![route[0]];
    let mut prev_dir = step_direction(route[0], route[1]);
    for idx in 1..route.len().saturating_sub(1) {
        let curr_dir = step_direction(route[idx], route[idx + 1]);
        if curr_dir != prev_dir {
            corners.push(route[idx]);
            prev_dir = curr_dir;
        }
    }
    if let Some(last) = route.last().copied() {
        corners.push(last);
    }
    corners.dedup();
    corners
}

fn draw_axis_segment_i32(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    from: (i32, i32),
    to: (i32, i32),
    color: [u8; 4],
    thickness: u32,
) {
    let t = thickness.max(1);
    let half = (t / 2) as i32;
    if from.0 == to.0 {
        let y0 = from.1.min(to.1);
        let y1 = from.1.max(to.1);
        let h = y1.saturating_sub(y0).saturating_add(1) as u32;
        fill_rect_i32(
            frame,
            width,
            height,
            from.0.saturating_sub(half),
            y0,
            t,
            h,
            color,
        );
    } else if from.1 == to.1 {
        let x0 = from.0.min(to.0);
        let x1 = from.0.max(to.0);
        let w = x1.saturating_sub(x0).saturating_add(1) as u32;
        fill_rect_i32(
            frame,
            width,
            height,
            x0,
            from.1.saturating_sub(half),
            w,
            t,
            color,
        );
    }
}

fn draw_orth_arrow_cap(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    tip: (i32, i32),
    dir: CardinalDir,
    color: [u8; 4],
    thickness: u32,
) {
    let length = SKILLTREE_ARROW_CAP_LENGTH.max(thickness as i32 + 1);
    let spread = SKILLTREE_ARROW_CAP_SPREAD.max((thickness as i32 / 2).saturating_add(1));
    match dir {
        CardinalDir::Right => {
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_sub(length), tip.1.saturating_sub(spread)),
                (tip.0, tip.1.saturating_sub(spread)),
                color,
                thickness,
            );
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_sub(length), tip.1.saturating_add(spread)),
                (tip.0, tip.1.saturating_add(spread)),
                color,
                thickness,
            );
        }
        CardinalDir::Left => {
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_add(length), tip.1.saturating_sub(spread)),
                (tip.0, tip.1.saturating_sub(spread)),
                color,
                thickness,
            );
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_add(length), tip.1.saturating_add(spread)),
                (tip.0, tip.1.saturating_add(spread)),
                color,
                thickness,
            );
        }
        CardinalDir::Up => {
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_sub(spread), tip.1.saturating_add(length)),
                (tip.0.saturating_sub(spread), tip.1),
                color,
                thickness,
            );
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_add(spread), tip.1.saturating_add(length)),
                (tip.0.saturating_add(spread), tip.1),
                color,
                thickness,
            );
        }
        CardinalDir::Down => {
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_sub(spread), tip.1.saturating_sub(length)),
                (tip.0.saturating_sub(spread), tip.1),
                color,
                thickness,
            );
            draw_axis_segment_i32(
                frame,
                width,
                height,
                (tip.0.saturating_add(spread), tip.1.saturating_sub(length)),
                (tip.0.saturating_add(spread), tip.1),
                color,
                thickness,
            );
        }
    }
}

fn draw_routed_skilltree_link(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    route: &[Vec2i],
    source_port: SkilltreeBoundaryPort,
    target_port: SkilltreeBoundaryPort,
    transform: SkilltreeGridTransform,
    color: [u8; 4],
    thickness: u32,
) {
    if route.len() < 2 {
        return;
    }
    let corners = compress_route_corners(route);
    if corners.len() < 2 {
        return;
    }

    // Draw a short stub from source node edge to the routed port center so links
    // visually terminate on node geometry.
    let source_tip =
        transform.world_cell_edge_mid_px(source_port.touch_cell, source_port.outward_dir);
    let route_start_px = transform.world_cell_center_px(route[0]);
    draw_axis_segment_i32(
        frame,
        width,
        height,
        source_tip,
        route_start_px,
        color,
        thickness,
    );

    for segment in corners.windows(2) {
        let from_px = transform.world_cell_center_px(segment[0]);
        let to_px = transform.world_cell_center_px(segment[1]);
        draw_axis_segment_i32(frame, width, height, from_px, to_px, color, thickness);
    }

    let route_end_px = transform.world_cell_center_px(*route.last().unwrap_or(&route[0]));
    let target_tip =
        transform.world_cell_edge_mid_px(target_port.touch_cell, target_port.outward_dir);
    draw_axis_segment_i32(
        frame,
        width,
        height,
        route_end_px,
        target_tip,
        color,
        thickness,
    );
    draw_orth_arrow_cap(
        frame,
        width,
        height,
        target_tip,
        target_port.outward_dir.opposite(),
        color,
        thickness,
    );
}

pub(super) fn draw_skilltree_links(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    def: &SkillTreeDef,
    transform: SkilltreeGridTransform,
) {
    let geometry = build_skilltree_link_geometry(def);
    let route_bounds = skilltree_route_bounds(def);
    let mut existing_routes: HashMap<(i32, i32), u32> = HashMap::new();
    for (source_idx, target_idx) in ordered_skilltree_edge_indices(def) {
        let source_node = &def.nodes[source_idx];
        let target_node = &def.nodes[target_idx];
        let Some(source_data) = geometry.nodes.get(source_node.id.as_str()) else {
            continue;
        };
        let Some(target_data) = geometry.nodes.get(target_node.id.as_str()) else {
            continue;
        };
        let Some((source_port, target_port)) = choose_link_ports(source_data, target_data) else {
            continue;
        };
        let route = route_skill_link(
            source_port.route_cell,
            target_port.route_cell,
            &geometry.occupancy,
            route_bounds,
            &existing_routes,
        );
        if route.len() < 2 {
            continue;
        }
        draw_routed_skilltree_link(
            frame,
            width,
            height,
            &route,
            source_port,
            target_port,
            transform,
            COLOR_SKILLTREE_LINK,
            SKILLTREE_LINK_THICKNESS,
        );
        for cell in route {
            let entry = existing_routes.entry(world_key(cell)).or_insert(0);
            *entry = entry.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod routing_tests {
    use super::*;

    fn assert_path_is_orthogonal_adjacent(path: &[Vec2i]) {
        assert!(
            path.len() >= 2,
            "expected path with at least start/end points"
        );
        for step in path.windows(2) {
            let dx = step[1].x.saturating_sub(step[0].x).abs();
            let dy = step[1].y.saturating_sub(step[0].y).abs();
            assert_eq!(
                dx.saturating_add(dy),
                1,
                "expected unit cardinal step between {:?} and {:?}",
                step[0],
                step[1]
            );
        }
    }

    #[test]
    fn route_skill_link_returns_orthogonal_adjacent_steps() {
        let occupancy = HashSet::new();
        let existing_routes = HashMap::new();
        let bounds = RouteBounds {
            min: Vec2i::new(-8, -8),
            max: Vec2i::new(8, 8),
        };
        let start = Vec2i::new(0, 0);
        let end = Vec2i::new(4, 3);
        let route = route_skill_link(start, end, &occupancy, bounds, &existing_routes);
        assert_eq!(route.first(), Some(&start));
        assert_eq!(route.last(), Some(&end));
        assert_path_is_orthogonal_adjacent(&route);
    }

    #[test]
    fn route_skill_link_avoids_occupied_cells() {
        let mut occupancy = HashSet::new();
        occupancy.insert((2, 0));
        occupancy.insert((3, 0));
        let existing_routes = HashMap::new();
        let bounds = RouteBounds {
            min: Vec2i::new(-8, -8),
            max: Vec2i::new(8, 8),
        };
        let start = Vec2i::new(1, 0);
        let end = Vec2i::new(5, 0);
        let route = route_skill_link(start, end, &occupancy, bounds, &existing_routes);
        assert_eq!(route.first(), Some(&start));
        assert_eq!(route.last(), Some(&end));
        for cell in route
            .iter()
            .copied()
            .skip(1)
            .take(route.len().saturating_sub(2))
        {
            assert!(
                !occupancy.contains(&world_key(cell)),
                "route should avoid occupied interior cells, found {:?}",
                cell
            );
        }
        assert_path_is_orthogonal_adjacent(&route);
    }

    #[test]
    fn route_skill_link_is_deterministic() {
        let mut occupancy = HashSet::new();
        occupancy.insert((2, 0));
        let mut existing_routes = HashMap::new();
        existing_routes.insert((1, 1), 1);
        let bounds = RouteBounds {
            min: Vec2i::new(-8, -8),
            max: Vec2i::new(8, 8),
        };
        let start = Vec2i::new(0, 0);
        let end = Vec2i::new(4, 0);
        let first = route_skill_link(start, end, &occupancy, bounds, &existing_routes);
        let second = route_skill_link(start, end, &occupancy, bounds, &existing_routes);
        assert_eq!(first, second, "router should be deterministic");
    }

    #[test]
    fn route_skill_link_falls_back_to_dogleg_when_no_route_exists() {
        let mut occupancy = HashSet::new();
        for x in 0..=4 {
            occupancy.insert((x, 2));
        }
        let existing_routes = HashMap::new();
        let bounds = RouteBounds {
            min: Vec2i::new(0, 0),
            max: Vec2i::new(4, 4),
        };
        let start = Vec2i::new(0, 0);
        let end = Vec2i::new(4, 4);
        let route = route_skill_link(start, end, &occupancy, bounds, &existing_routes);
        assert_eq!(route.first(), Some(&start));
        assert_eq!(route.last(), Some(&end));
        assert_path_is_orthogonal_adjacent(&route);
        assert!(
            route
                .iter()
                .any(|cell| occupancy.contains(&world_key(*cell))),
            "fallback path should still return an orthogonal route under full blockage"
        );
    }
}
