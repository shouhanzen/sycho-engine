use std::collections::HashMap;

use engine::graphics::Renderer2d;
use engine::ui;

use crate::board_render::color_for_cell;
use crate::skilltree::{
    NodeState, SkillTreeDef, SkillTreeEditorTool, SkillTreeProgress, SkillTreeRuntime,
};

use super::skilltree_routing::{
    NodeScreenBox, SkilltreeGridTransform, draw_skilltree_links, node_screen_bbox,
};
use super::{
    COLOR_PANEL_BORDER, COLOR_PAUSE_MENU_TEXT, Rect, brighten_color, button_colors, dim_color,
    draw_button, draw_rect_outline, draw_text, fill_rect, fill_rect_i32,
};

const COLOR_SKILLTREE_CURSOR: [u8; 4] = [255, 220, 120, 255];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SkillTreeLayout {
    pub panel: Rect,
    pub start_new_game_button: Rect,
    pub tool_select_button: Rect,
    pub tool_move_button: Rect,
    pub tool_add_cell_button: Rect,
    pub tool_remove_cell_button: Rect,
    pub tool_connect_button: Rect,

    // Grid viewport + mapping (for hit-testing / editor interactions).
    pub grid: Rect,
    pub grid_origin_x: u32,
    pub grid_origin_y: u32,
    pub grid_cell: u32,
    pub grid_cols: u32,
    pub grid_rows: u32,
    pub grid_cam_min_x: i32,
    pub grid_cam_min_y: i32,
    pub grid_pan_px_x: i32,
    pub grid_pan_px_y: i32,
}


pub fn draw_skilltree(frame: &mut dyn Renderer2d, width: u32, height: u32) -> SkillTreeLayout {
    let layout = skilltree_layout(width, height, None);
    paint_skilltree(
        frame,
        width,
        height,
        layout,
        None,
        &SkillTreeDef::default(),
        &SkillTreeProgress::default(),
        None,
    );
    layout
}

pub fn draw_skilltree_runtime(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    runtime: &SkillTreeRuntime,
) -> SkillTreeLayout {
    let layout = skilltree_layout(width, height, Some(runtime));
    draw_skilltree_in_layout(frame, width, height, layout, runtime, None);
    layout
}

pub(crate) fn draw_skilltree_in_layout(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    layout: SkillTreeLayout,
    runtime: &SkillTreeRuntime,
    pointer: Option<(u32, u32)>,
) {
    paint_skilltree(
        frame,
        width,
        height,
        layout,
        Some(runtime),
        &runtime.def,
        &runtime.progress,
        pointer,
    );
}

impl SkillTreeLayout {
    pub(crate) fn toolbar(self) -> [(SkillTreeEditorTool, &'static str, Rect); 5] {
        use SkillTreeEditorTool::*;
        [
            (Select, "SELECT", self.tool_select_button),
            (Move, "MOVE", self.tool_move_button),
            (AddCell, "ADD CELL", self.tool_add_cell_button),
            (RemoveCell, "REMOVE CELL", self.tool_remove_cell_button),
            (ConnectPrereqs, "LINK", self.tool_connect_button),
        ]
    }
}

pub(crate) fn skilltree_layout(
    width: u32,
    height: u32,
    runtime: Option<&SkillTreeRuntime>,
) -> SkillTreeLayout {
    let pad = 18u32;

    let safe = Rect::from_size(width, height);
    if safe.w == 0 || safe.h == 0 {
        return SkillTreeLayout::default();
    }

    // Use the safe region as our "world bounds" for this scene (not a floating modal panel).
    let panel = Rect {
        x: safe.x,
        y: safe.y,
        w: safe.w,
        h: safe.h,
    };

    let content = safe.inset(ui::Insets::all(pad));
    let grid = panel;

    let editor_enabled = runtime.is_some_and(|runtime| runtime.editor.enabled);
    let [
        tool_select_button,
        tool_move_button,
        tool_add_cell_button,
        tool_remove_cell_button,
        tool_connect_button,
    ] = if editor_enabled {
        let header_h = 120u32.min(safe.h);
        let tool_gap = 8u32;
        let tool_button_h = 30u32.min(header_h.saturating_sub(pad));
        let tool_button_w = 120u32.min(content.w);
        let tool_count = 5u32;
        let total_w = tool_button_w
            .saturating_mul(tool_count)
            .saturating_add(tool_gap.saturating_mul(tool_count.saturating_sub(1)));
        let toolbar_x = safe
            .x
            .saturating_add(safe.w.saturating_sub(pad))
            .saturating_sub(total_w);
        let toolbar_y = safe.y.saturating_add(pad);

        std::array::from_fn(|index| {
            let x =
                toolbar_x.saturating_add((tool_button_w + tool_gap).saturating_mul(index as u32));
            Rect::new(x, toolbar_y, tool_button_w, tool_button_h)
        })
    } else {
        [Rect::default(); 5]
    };
    let start_new_game_button = if editor_enabled {
        Rect::default()
    } else {
        let size = ui::Size::new(240, 44).clamp_max(content.size());
        content.place(size, ui::Anchor::BottomCenter)
    };

    let grid_cell = runtime
        .map(|rt| rt.camera.cell_px.round().clamp(8.0, 64.0) as u32)
        .unwrap_or(20u32);
    let grid_cols = if grid_cell > 0 { grid.w / grid_cell } else { 0 };
    let grid_rows = if grid_cell > 0 { grid.h / grid_cell } else { 0 };

    let grid_pixel_w = grid_cols.saturating_mul(grid_cell).min(grid.w);
    let grid_pixel_h = grid_rows.saturating_mul(grid_cell).min(grid.h);
    let grid_origin_x = grid
        .x
        .saturating_add(grid.w.saturating_sub(grid_pixel_w) / 2);
    let grid_origin_y = grid
        .y
        .saturating_add(grid.h.saturating_sub(grid_pixel_h) / 2);

    let default_cam_min_x = -(grid_cols as i32) / 2;
    let default_cam_min_y = 0i32;

    let mut cam_min_x = default_cam_min_x as f32;
    let mut cam_min_y = default_cam_min_y as f32;
    if let Some(rt) = runtime {
        cam_min_x += rt.camera.pan.x;
        cam_min_y += rt.camera.pan.y;
    }

    let grid_cam_min_x = cam_min_x.floor() as i32;
    let grid_cam_min_y = cam_min_y.floor() as i32;

    let frac_x = cam_min_x - grid_cam_min_x as f32;
    let frac_y = cam_min_y - grid_cam_min_y as f32;

    let grid_pan_px_x = -((frac_x * grid_cell as f32).round() as i32);
    let grid_pan_px_y = (frac_y * grid_cell as f32).round() as i32;

    SkillTreeLayout {
        panel,
        start_new_game_button,
        tool_select_button,
        tool_move_button,
        tool_add_cell_button,
        tool_remove_cell_button,
        tool_connect_button,
        grid,
        grid_origin_x,
        grid_origin_y,
        grid_cell,
        grid_cols,
        grid_rows,
        grid_cam_min_x,
        grid_cam_min_y,
        grid_pan_px_x,
        grid_pan_px_y,
    }
}

fn paint_skilltree(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    layout: SkillTreeLayout,
    runtime: Option<&SkillTreeRuntime>,
    def: &SkillTreeDef,
    progress: &SkillTreeProgress,
    pointer: Option<(u32, u32)>,
) {
    let hovered = |rect: Rect| pointer.is_some_and(|(x, y)| rect.contains(x, y));
    fill_rect(frame, width, height, 0, 0, width, height, color_for_cell(0));
    let safe = layout.panel;
    if safe.w == 0 || safe.h == 0 {
        return;
    }
    let pad = 18u32;
    draw_text(
        frame,
        width,
        height,
        safe.x.saturating_add(pad),
        safe.y.saturating_add(pad),
        "SKILL TREE",
        COLOR_PAUSE_MENU_TEXT,
    );

    let money_text = format!("MONEY {}", progress.money);
    draw_text(
        frame,
        width,
        height,
        safe.x.saturating_add(pad),
        safe.y.saturating_add(pad + 24),
        &money_text,
        COLOR_PAUSE_MENU_TEXT,
    );

    let editor_enabled = runtime.is_some_and(|runtime| runtime.editor.enabled);
    let mut tip_y;
    if editor_enabled {
        let tool = runtime
            .map(|rt| rt.editor.tool)
            .unwrap_or(SkillTreeEditorTool::Select);
        let mut context = format!(
            "TOOL {}  SEL NONE  SAVED  LINK -",
            skilltree_tool_label(tool)
        );
        let mut help_expanded = false;
        let mut search_line: Option<String> = None;
        if let Some(rt) = runtime {
            let selected_text = rt
                .editor
                .selected
                .as_deref()
                .map(|id| {
                    if let Some(idx) = rt.node_index(id) {
                        format!("{id}/{}", rt.def.nodes[idx].name)
                    } else {
                        id.to_string()
                    }
                })
                .unwrap_or_else(|| "NONE".to_string());
            let dirty = if rt.editor.dirty { "UNSAVED*" } else { "SAVED" };
            let link = rt.editor.connect_from.as_deref().unwrap_or("-");
            context = format!(
                "TOOL {}  SEL {}  {}  LINK {}",
                skilltree_tool_label(tool),
                selected_text,
                dirty,
                link
            );
            if let Some(pending) = rt.editor.pending_delete_id.as_deref() {
                context.push_str(&format!("  DEL? {pending}"));
            }
            help_expanded = rt.editor.help_expanded;
            if rt.editor.search_open {
                search_line = Some(format!("SEARCH: {}", rt.editor.search_query));
            }
        }
        draw_text(
            frame,
            width,
            height,
            safe.x.saturating_add(pad),
            safe.y.saturating_add(pad + 48),
            &context,
            COLOR_PAUSE_MENU_TEXT,
        );
        draw_text(
            frame,
            width,
            height,
            safe.x.saturating_add(pad),
            safe.y.saturating_add(pad + 72),
            "1..5 TOOL TAB CYCLE ? HELP / SEARCH | ARROWS PAN SHIFT+ARROWS FAST 0 RESET F FOCUS",
            COLOR_PAUSE_MENU_TEXT,
        );
        if help_expanded {
            draw_text(
                frame,
                width,
                height,
                safe.x.saturating_add(pad),
                safe.y.saturating_add(pad + 96),
                "IJKL CURSOR ENTER APPLY | N NEW DEL(confirm) CTRL+Z/Y UNDO/REDO CTRL+D DUP",
                COLOR_PAUSE_MENU_TEXT,
            );
            draw_text(
                frame,
                width,
                height,
                safe.x.saturating_add(pad),
                safe.y.saturating_add(pad + 120),
                "SHIFT+IJKL NUDGE SELECTED | S SAVE R RELOAD ESC EXIT",
                COLOR_PAUSE_MENU_TEXT,
            );
            tip_y = safe.y.saturating_add(pad + 144);
        } else {
            draw_text(
                frame,
                width,
                height,
                safe.x.saturating_add(pad),
                safe.y.saturating_add(pad + 96),
                "IJKL CURSOR ENTER APPLY | N NEW DEL(confirm) CTRL+Z/Y UNDO/REDO CTRL+D DUP",
                COLOR_PAUSE_MENU_TEXT,
            );
            tip_y = safe.y.saturating_add(pad + 120);
        }
        if let Some(search_line) = search_line.as_deref() {
            draw_text(
                frame,
                width,
                height,
                safe.x.saturating_add(pad),
                tip_y,
                search_line,
                COLOR_PAUSE_MENU_TEXT,
            );
            tip_y = tip_y.saturating_add(24);
        }

        for (kind, label, rect) in layout.toolbar() {
            draw_tool_button(
                frame,
                width,
                height,
                rect,
                label,
                hovered(rect),
                tool == kind,
            );
        }
    } else {
        draw_text(
            frame,
            width,
            height,
            safe.x.saturating_add(pad),
            safe.y.saturating_add(pad + 48),
            "CLICK: BUY  (F4: TOGGLE EDITOR)",
            COLOR_PAUSE_MENU_TEXT,
        );
        draw_text(
            frame,
            width,
            height,
            safe.x.saturating_add(pad),
            safe.y.saturating_add(pad + 72),
            "ENTER: START NEW RUN   ESC: MAIN MENU",
            COLOR_PAUSE_MENU_TEXT,
        );
        tip_y = safe.y.saturating_add(pad + 96);
    }
    draw_text(
        frame,
        width,
        height,
        safe.x.saturating_add(pad),
        tip_y,
        "TIP: EDITOR CHANGES SAVE TO games/tetree/assets/skilltree.json",
        COLOR_PAUSE_MENU_TEXT,
    );

    let SkillTreeLayout {
        grid,
        grid_origin_x,
        grid_origin_y,
        grid_cols,
        grid_rows,
        grid_cell,
        grid_cam_min_x,
        grid_cam_min_y,
        grid_pan_px_x,
        grid_pan_px_y,
        ..
    } = layout;
    let grid_pixel_w = grid_cols.saturating_mul(grid_cell).min(grid.w);
    let grid_pixel_h = grid_rows.saturating_mul(grid_cell).min(grid.h);
    let grid_cell_i32 = grid_cell as i32;
    let grid_pixel_w_i32 = grid_pixel_w as i32;
    let grid_pixel_h_i32 = grid_pixel_h as i32;
    let grid_view_x0 = grid_origin_x as i32;
    let grid_view_y0 = grid_origin_y as i32;
    let grid_view_x1 = grid_view_x0.saturating_add(grid_pixel_w_i32);
    let grid_view_y1 = grid_view_y0.saturating_add(grid_pixel_h_i32);

    // Subtle dot grid (scrolls with the camera).
    if grid_cols > 0 && grid_rows > 0 {
        let dot = 2u32;
        let dot_color = [18, 18, 24, 255];
        for row in 0..grid_rows {
            for col in 0..grid_cols {
                let x0 = grid_view_x0
                    .saturating_add(col as i32 * grid_cell_i32)
                    .saturating_add(grid_pan_px_x);
                let y0 = grid_view_y0
                    .saturating_add(row as i32 * grid_cell_i32)
                    .saturating_add(grid_pan_px_y);
                let cx = x0 + grid_cell_i32 / 2 - dot as i32 / 2;
                let cy = y0 + grid_cell_i32 / 2 - dot as i32 / 2;

                if cx >= grid_view_x0
                    && cy >= grid_view_y0
                    && cx < grid_view_x1
                    && cy < grid_view_y1
                {
                    fill_rect_i32(frame, width, height, cx, cy, dot, dot, dot_color);
                }
            }
        }
    }

    let mut node_boxes: HashMap<&str, NodeScreenBox> = HashMap::new();
    for node in &def.nodes {
        if let Some(bbox) = node_screen_bbox(
            node,
            grid_cam_min_x,
            grid_cam_min_y,
            grid_rows,
            grid_cell_i32,
            grid_cell,
            grid_view_x0,
            grid_view_y0,
            grid_view_x1,
            grid_view_y1,
            grid_pan_px_x,
            grid_pan_px_y,
        ) {
            node_boxes.insert(node.id.as_str(), bbox);
        }
    }

    let link_transform = SkilltreeGridTransform {
        grid_cam_min_x,
        grid_cam_min_y,
        grid_rows: grid_rows as i32,
        grid_cell_i32,
        grid_view_x0,
        grid_view_y0,
        grid_pan_px_x,
        grid_pan_px_y,
    };
    draw_skilltree_links(frame, width, height, def, link_transform);

    // Draw nodes as polyblocks.
    let unlocked: std::collections::HashSet<&str> =
        progress.unlocked.iter().map(|s| s.as_str()).collect();
    let selected = runtime.and_then(|rt| rt.editor.selected.as_deref());
    let connect_from = runtime.and_then(|rt| rt.editor.connect_from.as_deref());
    for node in &def.nodes {
        let (state, can_buy) = if let Some(rt) = runtime {
            (rt.node_state(node), rt.can_buy(node))
        } else if unlocked.contains(node.id.as_str()) {
            (NodeState::Unlocked, false)
        } else if node.requires.iter().all(|r| unlocked.contains(r.as_str())) {
            (NodeState::Available, progress.money >= node.cost)
        } else {
            (NodeState::Locked, false)
        };

        let mut fill = color_for_cell(node.color);
        let mut border = COLOR_PANEL_BORDER;
        let is_selected = selected == Some(node.id.as_str());
        let is_connect_from = connect_from == Some(node.id.as_str());
        match state {
            NodeState::Unlocked => {
                border = COLOR_PANEL_BORDER;
            }
            NodeState::Available => {
                if can_buy {
                    fill = brighten_color(fill, 0.12);
                    border = brighten_color(border, 0.12);
                } else {
                    fill = dim_color(fill, 0.55);
                    border = dim_color(border, 0.65);
                }
            }
            NodeState::Locked => {
                fill = dim_color(fill, 0.25);
                border = dim_color(border, 0.55);
            }
        }
        if is_connect_from {
            border = brighten_color(border, 0.22);
        }
        if is_selected {
            border = [245, 245, 255, 255];
        }

        for rel in &node.shape {
            let wx = node.pos.x + rel.x;
            let wy = node.pos.y + rel.y;
            let col = wx - grid_cam_min_x;
            let row_from_bottom = wy - grid_cam_min_y;
            let row_from_top = grid_rows as i32 - 1 - row_from_bottom;

            // Convert to pixel coords (allowing an extra col/row for fractional panning).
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

            fill_rect_i32(frame, width, height, px, py, grid_cell, grid_cell, fill);
            if px >= 0
                && py >= 0
                && (px as u32).saturating_add(grid_cell) <= width
                && (py as u32).saturating_add(grid_cell) <= height
            {
                draw_rect_outline(
                    frame, width, height, px as u32, py as u32, grid_cell, grid_cell, border,
                );
            }
        }

        // Label + cost.
        if let Some(bbox) = node_boxes.get(node.id.as_str()) {
            let label_x = bbox.min_x.saturating_add(6);
            let label_y = bbox.min_y.saturating_add(6);
            draw_text(
                frame,
                width,
                height,
                label_x,
                label_y,
                &node.name,
                COLOR_PAUSE_MENU_TEXT,
            );
            if node.cost > 0 {
                let cost = format!("${}", node.cost);
                draw_text(
                    frame,
                    width,
                    height,
                    label_x,
                    label_y.saturating_add(18),
                    &cost,
                    COLOR_PAUSE_MENU_TEXT,
                );
            }
        }
    }

    if let Some(rt) = runtime {
        if rt.editor.enabled {
            let wx = rt.editor.cursor_world.x;
            let wy = rt.editor.cursor_world.y;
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
            if overlaps {
                if px >= 0
                    && py >= 0
                    && (px as u32).saturating_add(grid_cell) <= width
                    && (py as u32).saturating_add(grid_cell) <= height
                {
                    draw_rect_outline(
                        frame,
                        width,
                        height,
                        px as u32,
                        py as u32,
                        grid_cell,
                        grid_cell,
                        COLOR_SKILLTREE_CURSOR,
                    );
                }
                let center_x = px.saturating_add(grid_cell_i32 / 2);
                let center_y = py.saturating_add(grid_cell_i32 / 2);
                fill_rect_i32(
                    frame,
                    width,
                    height,
                    center_x.saturating_sub(2),
                    center_y.saturating_sub(2),
                    4,
                    4,
                    COLOR_SKILLTREE_CURSOR,
                );
            }
        }
    }

    if let Some(rt) = runtime {
        if let Some(status) = rt.editor.status.as_deref() {
            draw_text(
                frame,
                width,
                height,
                safe.x.saturating_add(pad),
                safe.y.saturating_add(safe.h.saturating_sub(pad + 16)),
                status,
                COLOR_PAUSE_MENU_TEXT,
            );
        }
    }

    if !editor_enabled {
        let rect = layout.start_new_game_button;
        draw_button(frame, width, height, rect, "START NEW RUN", hovered(rect));
    }
}


fn draw_tool_button(
    frame: &mut dyn Renderer2d,
    width: u32,
    height: u32,
    rect: Rect,
    label: &str,
    hovered: bool,
    active: bool,
) {
    let (mut fill, mut border) = button_colors(hovered);
    if active {
        fill = brighten_color(fill, 0.18);
        border = [245, 245, 255, 255];
    }
    fill_rect(frame, width, height, rect.x, rect.y, rect.w, rect.h, fill);
    draw_rect_outline(frame, width, height, rect.x, rect.y, rect.w, rect.h, border);
    draw_text(
        frame,
        width,
        height,
        rect.x.saturating_add(12),
        rect.y.saturating_add(rect.h / 2).saturating_sub(6),
        label,
        COLOR_PAUSE_MENU_TEXT,
    );
}

fn skilltree_tool_label(tool: SkillTreeEditorTool) -> &'static str {
    match tool {
        SkillTreeEditorTool::Select => "SELECT",
        SkillTreeEditorTool::Move => "MOVE",
        SkillTreeEditorTool::AddCell => "ADD CELL",
        SkillTreeEditorTool::RemoveCell => "REMOVE CELL",
        SkillTreeEditorTool::ConnectPrereqs => "LINK",
    }
}

