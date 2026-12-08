use engine::graphics::{GpuRenderer2d, Renderer2d};
use engine::tiles::Cell;
use engine::ui::Rect;

use super::super::board::{
    Board, Bounds, GameHeader, Panel, PanelMenu, PanelWindow, Point, TITLE_HEIGHT,
    TRANSPORT_CONTROLS, TimelineLayout, TimelineResetLayout, Transport, viewport,
};
use super::super::explorer::{
    self, EntryKind, Explorer, Field, Layout as ExplorerLayout, Mode as ExplorerMode,
};
use super::super::text::Style;
use super::super::{Phase, art, bookmarks, dock_command, level, target};
use super::{
    BLACK, BORDER, Chrome, GREEN, GREEN_LIGHT, GRID, GameChrome, HEADER, INK, MUTED, PAPER,
    Painter, PixelGrid, RED, WHITE,
};

pub(super) fn draw_panel_menu(paint: &mut Painter<'_>, chrome: &Chrome) {
    let menu = PanelMenu::new(chrome.size);
    let button = menu.button;
    paint.screen_fill(button, GREEN);
    paint.screen_fill(
        Bounds::new(button.x + 10.0, button.y + 17.0, 16.0, 2.0),
        WHITE,
    );
    paint.screen_fill(
        Bounds::new(button.x + 17.0, button.y + 10.0, 2.0, 16.0),
        WHITE,
    );
    if !chrome.menu_open {
        return;
    }
    paint.screen_fill(menu.popup, PAPER);
    for (index, panel) in Panel::ALL.into_iter().enumerate() {
        let label = match panel {
            Panel::Game => "Add Game",
            Panel::Timeline => "Add Timeline",
            _ => panel.title(),
        };
        let row = menu.row(index);
        paint.screen_fill(row, HEADER);
        paint.screen_text(
            Point::new(row.x + 9.0, row.y + 6.0),
            label,
            INK,
            Style::Label,
        );
    }
}

pub(super) fn draw_level_editor(
    paint: &mut Painter<'_>,
    panel: &PanelWindow,
    chrome: &Chrome,
    screen: Bounds,
) {
    let Some(view) = chrome.levels.get(&panel.id) else {
        return;
    };
    let layout = level::Layout::new(panel, view.grid.as_ref().map(|grid| grid.size()));
    let visible = paint.board.world_at(Point::new(screen.x, screen.y));
    let visible = Bounds::new(
        visible.x,
        visible.y,
        screen.w / paint.board.zoom,
        screen.h / paint.board.zoom,
    );
    if let (Some(grid), Some(palette), Some((columns, rows))) =
        (&view.grid, view.palette, layout.visible_tiles(visible))
    {
        let brush_solid = view.brush == level::Brush::Paint;
        for y in rows.clone() {
            let mut start = None;
            for x in columns.clone() {
                let cell = Cell::new(x, y);
                let (solid, sprite) = if view.draft.contains(&cell) {
                    (brush_solid, view.sprite.as_ref().filter(|_| brush_solid))
                } else {
                    (grid.solid(cell), grid.sprite(cell))
                };
                let sprite = sprite.and_then(|tile| {
                    chrome
                        .level_tilesets
                        .get(&panel.id)
                        .map(|sets| sets.sprite(tile))
                });
                if solid && sprite.is_none() {
                    start.get_or_insert(x);
                    continue;
                }
                if let Some(first) = start.take() {
                    paint.fill(layout.row(first, y, x), palette.solid);
                }
                if let Some((image, source)) = sprite {
                    paint.image(image, source, layout.row(x, y, x + 1), visible);
                }
            }
            if let Some(first) = start {
                paint.fill(layout.row(first, y, columns.end), palette.solid);
            }
        }
        let bounds = layout.grid;
        if view.selected && level::Layout::show_grid_lines(paint.board.zoom) {
            for x in columns {
                let x = layout.row(x, 0, x).x;
                paint.vertical_rule(Bounds::new(x, bounds.y, 1.0, bounds.h), GRID);
            }
            for y in rows {
                let y = layout.row(0, y, 0).y;
                paint.horizontal_rule(Bounds::new(bounds.x, y, bounds.w, 1.0), GRID);
            }
        }
        let border = if view.selected { GREEN } else { BORDER };
        for x in [bounds.x, bounds.right()] {
            paint.vertical_rule(Bounds::new(x, bounds.y, 1.0, bounds.h), border);
        }
        for y in [bounds.y, bounds.bottom()] {
            paint.horizontal_rule(Bounds::new(bounds.x, y, bounds.w, 1.0), border);
        }
        if view.selected {
            let handle = (7.0 / paint.board.zoom).min(14.0);
            for (x, y) in [
                (bounds.right(), bounds.y + bounds.h / 2.0),
                (bounds.x + bounds.w / 2.0, bounds.bottom()),
                (bounds.right(), bounds.bottom()),
            ] {
                paint.fill(
                    Bounds::new(x - handle / 2.0, y - handle / 2.0, handle, handle),
                    GREEN,
                );
            }
        }
    }

    let toolbar = paint.grid.panel(paint.board, panel);
    paint.pixel_fill(toolbar.outer, if view.selected { GREEN } else { BORDER });
    paint.pixel_fill(toolbar.interior, HEADER);
    paint.text_clips = paint
        .grid
        .visible_regions(chrome, panel.id, toolbar.outer, None)
        .into_iter()
        .map(|bounds| paint.grid.logical_bounds(bounds))
        .collect();
    let Some(button) = panel.target_button() else {
        return;
    };
    draw_target_button(paint, paint.board, panel, button);
    paint.centered_text(panel.close_button(), "×", MUTED, Style::Label);
    let Some(grid) = &view.grid else {
        let message = view
            .error
            .as_deref()
            .unwrap_or(if panel.attached_game().is_some() {
                "Waiting for a tile level"
            } else {
                "Choose a Game window"
            });
        let status = Bounds::new(
            layout.paint.x,
            layout.status.y,
            layout.status.right() - layout.paint.x,
            layout.status.h,
        );
        let message = fit_label(paint, message, Style::Caption, status.w - 8.0);
        paint.centered_text(status, &message, MUTED, Style::Caption);
        return;
    };
    for (button, mode, label) in [
        (
            layout.paint,
            level::Brush::Paint,
            if chrome.picked_tile.is_some() {
                "Plain"
            } else {
                "Paint"
            },
        ),
        (layout.erase, level::Brush::Erase, "Erase"),
    ] {
        let active =
            view.brush == mode && (mode == level::Brush::Erase || chrome.picked_tile.is_none());
        paint.fill(button, if active { GREEN_LIGHT } else { HEADER });
        paint.centered_text(
            button,
            label,
            if active { GREEN } else { INK },
            Style::Label,
        );
    }
    let size = format!("{} × {}", grid.width(), grid.height());
    let (status, color) = if view.error.is_some() {
        ("Save failed", RED)
    } else {
        (size.as_str(), MUTED)
    };
    paint.centered_text(layout.status, status, color, Style::Caption);
    if let Some(error) = chrome
        .level_tilesets
        .get(&panel.id)
        .and_then(|assets| assets.errors.first())
    {
        let warning = Bounds::new(
            layout.toolbar.x,
            layout.toolbar.bottom() + 5.0,
            layout.toolbar.w,
            23.0,
        );
        let pixels = paint.grid.snap(paint.board.project(warning));
        paint.text_clips = paint
            .grid
            .visible_regions(chrome, panel.id, pixels, None)
            .into_iter()
            .map(|bounds| paint.grid.logical_bounds(bounds))
            .collect();
        paint.fill(warning, PAPER);
        let label = fit_suffix(paint, error, Style::Caption, warning.w - 12.0);
        paint.text(
            Point::new(warning.x + 6.0, warning.y + 3.0),
            &label,
            RED,
            Style::Caption,
        );
    }
}

pub(super) fn draw_asset_panel(
    paint: &mut Painter<'_>,
    panel: &PanelWindow,
    view: &art::AssetView,
    chrome: &Chrome,
) {
    let kind = panel.kind();
    let atlas_panel = kind == Panel::TileAtlas;
    let layout = art::Layout::new(panel.bounds);
    let image = view.image.as_ref();
    let tree = art::asset_ui(panel.bounds, kind, image.is_some());
    super::ui::draw_ui_tree(paint, &tree);
    let title = panel.title();
    let origin = Point::new(panel.bounds.x + 12.0, panel.bounds.y + 6.0);
    paint.text(origin, title, INK, Style::Title);
    if let Some(path) = &view.source {
        let x = origin.x + paint.text_width(title, Style::Title) + 12.0;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = fit_label(paint, &name, Style::Label, panel.close_button().x - x - 8.0);
        paint.text(Point::new(x, origin.y + 1.0), &label, MUTED, Style::Label);
    }
    let image = view.image.as_ref();
    let status = if let Some(image) = image {
        let size = image.size();
        let image_bounds = view.camera.image(layout.image, size);
        if let Some(visible) = image_bounds.intersect(layout.image) {
            draw_checkerboard(paint, visible);
            paint.image(
                image,
                Rect::from_size(size.width, size.height),
                image_bounds,
                layout.image,
            );
        }
        if let Some(atlas) = &view.atlas {
            let tile_width = image_bounds.w / f64::from(atlas.dimensions().width);
            let tile_height = image_bounds.h / f64::from(atlas.dimensions().height);
            if tile_width.min(tile_height) * paint.board.zoom >= 9.0
                && let Some(visible) = image_bounds.intersect(layout.image)
            {
                let lines = |start: f64, end: f64, origin: f64, step: f64| {
                    let first = ((start - origin) / step).ceil() as u32;
                    let last = ((end - origin) / step).floor() as u32;
                    (first..=last).map(move |i| origin + f64::from(i) * step)
                };
                for x in lines(visible.x, visible.right(), image_bounds.x, tile_width) {
                    paint.vertical_rule(Bounds::new(x, visible.y, 1.0, visible.h), BORDER);
                }
                for y in lines(visible.y, visible.bottom(), image_bounds.y, tile_height) {
                    paint.horizontal_rule(Bounds::new(visible.x, y, visible.w, 1.0), BORDER);
                }
            }
            if let Some(tile) = chrome
                .picked_tile
                .as_ref()
                .filter(|pick| Some(&pick.definition) == view.source.as_ref())
                && atlas.region(tile.tile).is_some()
            {
                let x = image_bounds.x + f64::from(tile.tile.x) * tile_width;
                let y = image_bounds.y + f64::from(tile.tile.y) * tile_height;
                let thickness = 2.0_f64.min(tile_width).min(tile_height);
                for edge in [
                    Bounds::new(x, y, tile_width, thickness),
                    Bounds::new(x, y + tile_height - thickness, tile_width, thickness),
                    Bounds::new(x, y, thickness, tile_height),
                    Bounds::new(x + tile_width - thickness, y, thickness, tile_height),
                ] {
                    if let Some(edge) = edge.intersect(layout.image) {
                        paint.fill(edge, GREEN);
                    }
                }
            }
            format!(
                "{} × {} px per tile",
                atlas.tile_size.width, atlas.tile_size.height
            )
        } else {
            format!(
                "{} × {} px · {:.0}%",
                size.width,
                size.height,
                view.camera.scale(layout.image, size) * 100.0
            )
        }
    } else if view.source.is_some() {
        "Loading…".into()
    } else if atlas_panel {
        "Open an .atlas.json file".into()
    } else {
        "Open a PNG".into()
    };
    let (status, color) = view
        .error
        .as_deref()
        .map_or((status.as_str(), MUTED), |error| (error, RED));
    let label = fit_suffix(paint, status, Style::Caption, layout.status.w - 8.0);
    paint.text(
        Point::new(layout.status.x + 2.0, layout.status.y + 5.0),
        &label,
        color,
        Style::Caption,
    );
}

fn draw_checkerboard(paint: &mut Painter<'_>, bounds: Bounds) {
    let area = paint.grid.snap(paint.board.project(bounds));
    let Some(visible) = area.intersect(viewport(paint.grid.surface)) else {
        return;
    };
    paint.pixel_fill(visible, PAPER);
    let step = (10.0 * paint.grid.scale.x).round().max(1.0);
    let first_x = ((visible.x - area.x) / step).floor() as u32;
    let first_y = ((visible.y - area.y) / step).floor() as u32;
    let mut y = area.y + f64::from(first_y) * step;
    let mut row = first_y;
    while y < visible.bottom() {
        let mut x = area.x + f64::from(first_x) * step;
        let mut column = first_x;
        while x < visible.right() {
            if (row + column) % 2 == 0
                && let Some(square) = Bounds::new(x, y, step, step).intersect(visible)
            {
                paint.pixel_fill(square, GRID);
            }
            x += step;
            column += 1;
        }
        y += step;
        row += 1;
    }
}

pub(super) fn draw_target_button(
    paint: &mut Painter<'_>,
    board: &Board,
    source: &PanelWindow,
    button: Bounds,
) {
    let panel = source.bounds;
    paint.text(
        Point::new(panel.x + 12.0, panel.y + 6.0),
        source.title(),
        INK,
        Style::Title,
    );
    let target = source.attached_target().and_then(|id| board.window(id));
    let label = target.map_or_else(
        || {
            let port = source
                .kind()
                .ref_target()
                .map_or("Target", super::super::panel::RefKind::label);
            format!("Attach to {port}")
        },
        |target| board.window_label(target),
    );
    let label = fit_game_label(paint, &label, Style::Label, button.w - 32.0);
    paint.fill(button, if target.is_some() { GREEN_LIGHT } else { PAPER });
    paint.text(
        Point::new(button.x + 8.0, button.y + 3.0),
        &label,
        GREEN,
        Style::Label,
    );
    let arrow_x = button.right() - 17.0;
    let arrow_y = button.y + button.h / 2.0 - 1.0;
    for (inset, width) in [(0.0, 7.0), (1.0, 5.0), (2.0, 3.0), (3.0, 1.0)] {
        paint.horizontal_rule(
            Bounds::new(arrow_x + inset, arrow_y + inset, width, 1.0),
            GREEN,
        );
    }
}

pub(super) fn draw_target_menu(paint: &mut Painter<'_>, menu: &target::Menu) {
    let bounds = menu.bounds;
    paint.screen_fill(bounds, BORDER);
    paint.screen_fill(
        Bounds::new(
            bounds.x + 1.0,
            bounds.y + 1.0,
            bounds.w - 2.0,
            bounds.h - 2.0,
        ),
        PAPER,
    );
    for (index, choice) in menu
        .rows
        .iter()
        .skip(menu.offset)
        .take(menu.visible)
        .enumerate()
    {
        let row = menu.row(index);
        let selected = choice.target == menu.selected;
        if selected {
            paint.screen_fill(row, GREEN_LIGHT);
        }
        let label = fit_game_label(paint, &choice.label, Style::Label, row.w - 20.0);
        paint.screen_text(
            Point::new(row.x + 9.0, row.y + 5.0),
            &label,
            if selected { GREEN } else { INK },
            Style::Label,
        );
    }
    if menu.max_offset() > 0 {
        let scale = (bounds.h - 8.0) / menu.rows.len() as f64;
        paint.screen_fill(
            Bounds::new(
                bounds.right() - 4.0,
                bounds.y + 4.0 + menu.offset as f64 * scale,
                2.0,
                menu.visible as f64 * scale,
            ),
            BORDER,
        );
    }
}

pub(super) fn draw_target_drag(gfx: &mut GpuRenderer2d, chrome: &Chrome, grid: PixelGrid, drag: target::Drag) {
    let board = &chrome.board;
    let Some(source) = board.window(drag.source) else {
        return;
    };
    let Some(button) = source.target_button() else {
        return;
    };
    let Some(expected) = source.kind().ref_target() else {
        return;
    };
    for window in board
        .windows()
        .filter(|window| !window.kind().provides_ref(expected))
    {
        let outer = grid.panel(board, window).outer;
        for rect in grid.visible_regions(chrome, window.id, outer, None) {
            gfx.blend_rect(pixel_rect(rect), [130, 131, 127, 255], 112);
        }
    }
    if let Some(window) = drag.hovered.and_then(|id| board.window(id)) {
        let outer = grid.panel(board, window).outer;
        let scale = grid.scale.x.min(grid.scale.y);
        for region in grid.visible_regions(chrome, window.id, outer, None) {
            draw_target_outline(gfx, outer, region, scale, drag.phase);
        }
    }
    let button = board.project(button);
    let from = Point::new(button.x + button.w / 2.0, button.bottom());
    let physical = |point: Point| Point::new(point.x * grid.scale.x, point.y * grid.scale.y);
    draw_target_wire(gfx, physical(from), physical(drag.pointer), grid);
}

pub(super) fn pixel_rect(bounds: Bounds) -> Rect {
    Rect::new(
        bounds.x as u32,
        bounds.y as u32,
        bounds.w as u32,
        bounds.h as u32,
    )
}

fn draw_target_outline(
    gfx: &mut dyn Renderer2d,
    outer: Bounds,
    clip: Bounds,
    scale: f64,
    phase: u8,
) {
    let thickness = (2.0 * scale).round().max(1.0).min(outer.w).min(outer.h);
    let pitch = (9.0 * scale).round().max(1.0);
    let dot = (2.5 * scale).round().max(1.0);
    let travel = f64::from(phase) * pitch / 9.0;
    let left = outer.x;
    let right = outer.right();
    let top = outer.y;
    let bottom = outer.bottom();
    let edges = [
        (Bounds::new(left, top, outer.w, thickness), true, false, 0.0),
        (
            Bounds::new(right - thickness, top, thickness, outer.h),
            false,
            false,
            outer.w,
        ),
        (
            Bounds::new(left, bottom - thickness, outer.w, thickness),
            true,
            true,
            outer.w + outer.h,
        ),
        (
            Bounds::new(left, top, thickness, outer.h),
            false,
            true,
            2.0 * outer.w + outer.h,
        ),
    ];
    for (edge, horizontal, reverse, distance) in edges {
        let Some(visible) = edge.intersect(clip) else {
            continue;
        };
        let (origin, length, lower, upper) = if horizontal {
            (edge.x, edge.w, visible.x, visible.right())
        } else {
            (edge.y, edge.h, visible.y, visible.bottom())
        };
        let shift = if reverse {
            distance + length - travel - dot
        } else {
            travel - distance
        };
        let first = origin + shift.rem_euclid(pitch).round();
        let mut at = first + ((lower - first) / pitch).floor() * pitch;
        while at < upper {
            let mark = if horizontal {
                Bounds::new(at, edge.y, dot, edge.h)
            } else {
                Bounds::new(edge.x, at, edge.w, dot)
            };
            if let Some(mark) = mark.intersect(visible) {
                gfx.fill_rect(pixel_rect(mark), GREEN);
            }
            at += pitch;
        }
    }
}

fn draw_target_wire(gfx: &mut dyn Renderer2d, from: Point, to: Point, grid: PixelGrid) {
    let screen = viewport(grid.surface);
    let thickness = (1.5 * grid.scale.x.min(grid.scale.y)).round().max(2.0);
    // Trace the segment at device-pixel spacing and clip each sample to the surface.
    let from = Point::new(from.x.clamp(0.0, screen.w), from.y.clamp(0.0, screen.h));
    let to = Point::new(to.x.clamp(0.0, screen.w), to.y.clamp(0.0, screen.h));
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let fraction = f64::from(step) / f64::from(steps);
        let x = (from.x + dx * fraction - thickness / 2.0).round();
        let y = (from.y + dy * fraction - thickness / 2.0).round();
        if let Some(rect) = Bounds::new(x, y, thickness, thickness).intersect(screen) {
            gfx.fill_rect(pixel_rect(rect), GREEN);
        }
    }
}

pub(super) fn draw_explorer(
    paint: &mut Painter<'_>,
    bounds: Bounds,
    explorer: &Explorer,
    recent: &[std::path::PathBuf],
    active: bool,
) {
    let layout = ExplorerLayout::new(bounds);
    let browsing = explorer.targets.is_empty();
    let title = if browsing {
        explorer.mode.title()
    } else {
        "Choose a Cargo binary"
    };
    paint.text(
        Point::new(bounds.x + 12.0, bounds.y + 6.0),
        title,
        if active { GREEN } else { INK },
        Style::Title,
    );
    paint.fill(layout.up, HEADER);
    paint.centered_text(
        layout.up,
        if browsing { "↑" } else { "←" },
        GREEN,
        Style::Title,
    );
    let path_focused = active && browsing && explorer.field == Some(Field::Path);
    paint.fill(layout.path, if path_focused { GREEN_LIGHT } else { HEADER });
    let path = fit_suffix(paint, &explorer.path, Style::Number, layout.path.w - 16.0);
    paint.text(
        Point::new(layout.path.x + 8.0, layout.path.y + 6.0),
        &path,
        INK,
        Style::Number,
    );
    if path_focused && !explorer.all_selected() {
        let x = layout.path.x + 9.0 + paint.text_width(&path, Style::Number);
        paint.vertical_rule(Bounds::new(x, layout.path.y + 5.0, 1.0, 17.0), GREEN);
    }

    paint.fill(layout.sidebar, HEADER);
    paint.fill(layout.list, HEADER);
    if browsing {
        for (index, shortcut) in explorer::shortcuts(recent).iter().enumerate() {
            if index == 2 {
                let y = layout.shortcut(index).y;
                paint.text(
                    Point::new(layout.sidebar.x + 7.0, y - 18.0),
                    "Recent projects",
                    MUTED,
                    Style::Caption,
                );
            }
            let row = layout.shortcut(index);
            if explorer
                .directory
                .as_ref()
                .is_some_and(|directory| directory.path == shortcut.path)
            {
                paint.fill(row, GREEN_LIGHT);
            }
            let label = fit_label(paint, &shortcut.name, Style::Label, row.w - 15.0);
            paint.text(
                Point::new(row.x + 7.0, row.y + 4.0),
                &label,
                INK,
                Style::Label,
            );
        }
    }
    let visible = layout.visible();
    let offset = explorer.current_offset(visible);
    for index in offset..(offset + visible).min(explorer.rows()) {
        let row = layout.row(index - offset);
        let (label, detail) = if let Some(target) = explorer.targets.get(index) {
            (format!("{} / {}", target.package, target.binary), "")
        } else if let Some(entry) = explorer
            .directory
            .as_ref()
            .and_then(|directory| directory.entries.get(index))
        {
            let kind = match entry.kind {
                EntryKind::Project => "Cargo project",
                EntryKind::Folder => "Folder",
                EntryKind::Manifest if explorer.mode == ExplorerMode::Open => "Open",
                _ => "",
            };
            (entry.name.clone(), kind)
        } else {
            continue;
        };
        paint.fill(
            row,
            if explorer.selected == Some(index) {
                GREEN_LIGHT
            } else if index % 2 == 0 {
                PAPER
            } else {
                HEADER
            },
        );
        let detail_width = paint.text_width(detail, Style::Caption);
        let label = fit_label(paint, &label, Style::Label, row.w - detail_width - 25.0);
        paint.text(
            Point::new(row.x + 8.0, row.y + 4.0),
            &label,
            INK,
            Style::Label,
        );
        paint.text(
            Point::new(row.right() - detail_width - 11.0, row.y + 5.0),
            detail,
            MUTED,
            Style::Caption,
        );
    }
    if explorer.rows() > visible {
        let count = explorer.rows() as f64;
        paint.fill(
            Bounds::new(
                layout.list.right() - 3.0,
                layout.list.y + layout.list.h * offset as f64 / count,
                3.0,
                layout.list.h * visible as f64 / count,
            ),
            BORDER,
        );
    }
    let message = if let Some(error) = &explorer.error {
        (error.lines().next().unwrap_or_default(), RED)
    } else if explorer.submitting {
        (
            if explorer.mode == ExplorerMode::Create {
                "Creating project…"
            } else {
                "Reading Cargo targets…"
            },
            MUTED,
        )
    } else if explorer.busy() {
        ("Reading folder…", MUTED)
    } else if !browsing {
        ("Choose the binary to run in this Game window", MUTED)
    } else if explorer.mode == ExplorerMode::Open
        && !explorer
            .directory
            .as_ref()
            .is_some_and(|directory| directory.is_project)
    {
        ("Choose a folder with a Cargo.toml", MUTED)
    } else if explorer.rows() == 0 {
        ("No items in this folder", MUTED)
    } else {
        ("", MUTED)
    };
    let text = fit_label(paint, message.0, Style::Caption, layout.message.w);
    paint.text(
        Point::new(layout.message.x, layout.message.y + 2.0),
        &text,
        message.1,
        Style::Caption,
    );
    if !browsing {
        return;
    }

    if explorer.mode == ExplorerMode::Create {
        let name_focused = active && explorer.field == Some(Field::Name);
        paint.fill(layout.name, if name_focused { GREEN_LIGHT } else { HEADER });
        let placeholder = explorer.name.is_empty() && !name_focused;
        let name = fit_suffix(
            paint,
            if placeholder {
                "Game folder name"
            } else {
                &explorer.name
            },
            Style::Label,
            layout.name.w - 16.0,
        );
        paint.text(
            Point::new(layout.name.x + 8.0, layout.name.y + 5.0),
            &name,
            if placeholder { MUTED } else { INK },
            Style::Label,
        );
        if name_focused && !explorer.all_selected() {
            let x = layout.name.x + 9.0 + paint.text_width(&name, Style::Label);
            paint.vertical_rule(Bounds::new(x, layout.name.y + 5.0, 1.0, 17.0), GREEN);
        }
    }
    if explorer.mode != ExplorerMode::Browse {
        paint.fill(
            layout.confirm,
            if explorer.busy() { HEADER } else { GREEN_LIGHT },
        );
        paint.centered_text(
            layout.confirm,
            explorer.mode.title(),
            if explorer.busy() { MUTED } else { GREEN },
            Style::Label,
        );
    }
}

fn fit_suffix(paint: &Painter<'_>, label: &str, style: Style, width: f64) -> String {
    if paint.text_width(label, style) <= width {
        return label.to_owned();
    }
    let allowance = width - paint.text_width("…", style);
    let mut start = label.len();
    for (index, _) in label.char_indices().rev() {
        if paint.text_width(&label[index..], style) > allowance {
            break;
        }
        start = index;
    }
    format!("…{}", &label[start..])
}

pub(super) fn draw_grip(paint: &mut Painter<'_>, bounds: Bounds) {
    paint.fill(bounds.grip(), HEADER);
    for i in 0..3 {
        let offset = f64::from(i) * 3.0;
        paint.fill(
            Bounds::new(
                bounds.right() - 6.0 - offset,
                bounds.bottom() - 5.0,
                2.0,
                2.0,
            ),
            BORDER,
        );
        paint.fill(
            Bounds::new(
                bounds.right() - 6.0,
                bounds.bottom() - 5.0 - offset,
                2.0,
                2.0,
            ),
            BORDER,
        );
    }
}

pub(super) fn draw_game(
    paint: &mut Painter<'_>,
    panel: &PanelWindow,
    game: Option<&GameChrome>,
    focused: bool,
    body_pixels: Bounds,
    blocked: bool,
) {
    let bounds = panel.bounds;
    let body = panel.game_body();
    let Some(game) = game else {
        paint.text(
            Point::new(bounds.x + 12.0, bounds.y + 6.0),
            "Game",
            INK,
            Style::Title,
        );
        if blocked {
            return;
        }
        paint.text(
            Point::new(body.x + 17.0, body.y + 18.0),
            "Start with a Rust project",
            MUTED,
            Style::Label,
        );
        let (new, open) = panel.project_buttons();
        paint.fill(new, GREEN_LIGHT);
        paint.fill(open, HEADER);
        paint.centered_text(new, "New Game", GREEN, Style::Label);
        paint.centered_text(open, "Open Game", INK, Style::Label);
        return;
    };
    let header = GameHeader::new(bounds);
    let phase = match game.phase {
        Phase::Building => Some(("Building", MUTED)),
        Phase::Reconnecting => Some(("Connecting", MUTED)),
        Phase::Running => None,
        Phase::Failed => Some(("Build failed", RED)),
        Phase::GpuFailed => Some(("GPU unavailable", RED)),
        Phase::ReloadFailed => Some(("Reload failed", RED)),
        Phase::Exited => Some(("Game exited", RED)),
        Phase::Disabling => Some(("Stopping", MUTED)),
        Phase::Disabled => Some(("Disabled", MUTED)),
        Phase::Enabling => Some(("Starting", MUTED)),
        Phase::DisableFailed => Some(("Disable failed", RED)),
    };
    let title_color = phase
        .filter(|(_, color)| *color == RED)
        .map_or(if focused { GREEN } else { INK }, |(_, color)| color);
    let volume = game.master_volume.filter(|_| header.volume_track.w > 0.0);
    let left_control = if volume.is_some() {
        header.volume_track.x - 20.0
    } else {
        header.zoom_track.x - 12.0
    };
    let title_at = Point::new(bounds.x + 12.0, bounds.y + 6.0);
    let title = fit_game_label(
        paint,
        &paint.board.window_label(panel),
        Style::Title,
        left_control - title_at.x - 6.0,
    );
    paint.text(title_at, &title, title_color, Style::Title);
    let status_x = title_at.x + paint.text_width(&title, Style::Title) + 12.0;
    if let Some((label, color)) = phase
        && left_control - status_x >= paint.text_width(label, Style::Caption)
    {
        paint.text(
            Point::new(status_x, bounds.y + 7.0),
            label,
            color,
            Style::Caption,
        );
    }

    if let Some(percent) = volume {
        let track = header.volume_track;
        let thumb = header.volume_thumb_x(percent);
        let speaker = [
            0b0001000, 0b0011000, 0b1111010, 0b1111001, 0b1111010, 0b0011000, 0b0001000,
        ];
        paint.icon(
            Bounds::new(track.x - 19.0, track.y - 5.5, 14.0, 14.0),
            speaker,
            MUTED,
        );
        paint.horizontal_rule(track, BORDER);
        if percent > 0 {
            paint.horizontal_rule(
                Bounds::new(track.x, track.y, thumb - track.x, track.h),
                GREEN,
            );
        }
        paint.fill(Bounds::new(thumb - 3.0, track.y - 3.0, 6.0, 9.0), GREEN);
    }
    let track = header.zoom_track;
    paint.horizontal_rule(track, BORDER);
    paint.vertical_rule(
        Bounds::new(track.x + track.w / 2.0 - 0.5, track.y - 2.0, 1.0, 7.0),
        MUTED,
    );
    let thumb = header.thumb_x(panel.game_zoom());
    paint.fill(Bounds::new(thumb - 3.0, track.y - 3.0, 6.0, 9.0), GREEN);
    paint.horizontal_rule(Bounds::new(track.x - 10.0, track.y + 1.0, 6.0, 1.0), MUTED);
    paint.horizontal_rule(
        Bounds::new(track.right() + 5.0, track.y + 1.0, 6.0, 1.0),
        MUTED,
    );
    paint.vertical_rule(
        Bounds::new(track.right() + 7.5, track.y - 1.5, 1.0, 6.0),
        MUTED,
    );
    if let Some(size) = game.frame_size.filter(|_| header.resolution.w > 0.0) {
        paint.centered_text(
            header.resolution,
            &format!("{} × {}", size.width, size.height),
            MUTED,
            Style::Number,
        );
    }
    let (label, color) = match game.phase {
        Phase::Disabled => ("Enable", GREEN),
        Phase::Disabling => ("Stopping", MUTED),
        Phase::Enabling => ("Starting", MUTED),
        Phase::DisableFailed => ("Retry", RED),
        _ => ("Disable", INK),
    };
    paint.fill(
        header.lifecycle_button,
        if game.phase == Phase::Disabled {
            GREEN_LIGHT
        } else {
            PAPER
        },
    );
    paint.centered_text(header.lifecycle_button, label, color, Style::Caption);
    paint.fill(
        header.fullscreen_button,
        if game.connected { PAPER } else { HEADER },
    );
    paint.icon(
        header.fullscreen_button,
        [
            0b1110111, 0b1000001, 0b1000001, 0, 0b1000001, 0b1000001, 0b1110111,
        ],
        if game.connected { INK } else { BORDER },
    );
    paint.pixel_fill(body_pixels, BLACK);
    if game.frame_size.is_none() {
        let message = game
            .error
            .as_deref()
            .and_then(|message| message.lines().next())
            .unwrap_or_else(|| phase.map_or("Waiting for game", |(label, _)| label));
        let message = fit_label(paint, message, Style::Label, body.w - 40.0);
        paint.text(
            Point::new(body.x + 20.0, body.y + 20.0),
            &message,
            WHITE,
            Style::Label,
        );
    }
}

fn fit_game_label(paint: &Painter<'_>, label: &str, style: Style, width: f64) -> String {
    if label.contains(" · ") && width > paint.text_width("…", style) {
        fit_suffix(paint, label, style, width)
    } else {
        fit_label(paint, label, style, width)
    }
}

pub(super) fn fit_label(paint: &Painter<'_>, label: &str, style: Style, width: f64) -> String {
    if paint.text_width(label, style) <= width {
        return label.to_owned();
    }
    let mut label = label.to_owned();
    let width = width - paint.text_width("…", style);
    if width <= 0.0 {
        return String::new();
    }
    while paint.text_width(&label, style) > width {
        label.pop();
    }
    label.push('…');
    label
}

pub(super) fn draw_timeline(paint: &mut Painter<'_>, chrome: &Chrome, window: &PanelWindow) {
    let panel = window.bounds;
    let target = window.attached_game();
    let Some(game) = target.and_then(|id| chrome.games.get(&id)) else {
        paint.text(
            Point::new(panel.x + 16.0, panel.y + TITLE_HEIGHT + 16.0),
            if target.is_some() {
                "Waiting for a project"
            } else {
                "Choose a Game window"
            },
            MUTED,
            Style::Label,
        );
        return;
    };
    let layout = TimelineLayout::new(panel);
    let timeline = game.timeline;
    let cursor = chrome
        .drag_ms
        .filter(|(id, _)| *id == window.id)
        .map(|(_, at)| at)
        .or(timeline.cursor.map(|frame| frame.at_ms))
        .unwrap_or(0);
    let tip = timeline.tip.map_or(0, |frame| frame.at_ms);
    let reset = layout.reset_button();
    paint.fill(reset, GREEN_LIGHT);
    paint.centered_text(
        reset,
        "Reset",
        if game.connected && timeline.tip.is_some() {
            INK
        } else {
            MUTED
        },
        Style::Label,
    );
    let time_label = Bounds::new(reset.x - 151.0, panel.y + 2.0, 145.0, TITLE_HEIGHT - 4.0);
    if window
        .target_button()
        .is_some_and(|button| button.right() + 6.0 < time_label.x)
    {
        let time = if timeline.detached_bookmark.is_some() && chrome.drag_ms.is_none() {
            format!("Bookmark · {}", timestamp(cursor))
        } else {
            format!("{} / {}", timestamp(cursor), timestamp(tip))
        };
        paint.centered_text(time_label, &time, MUTED, Style::Number);
    }
    let track = layout.track;
    paint.fill(track, HEADER);
    let fraction = if tip == 0 {
        0.0
    } else {
        cursor.min(tip) as f64 / tip as f64
    };
    let progress = track.w * fraction;
    paint.fill(Bounds::new(track.x, track.y + 2.0, progress, 4.0), GREEN);
    for i in 0..=10 {
        let x = track.x + track.w * f64::from(i) / 10.0;
        paint.vertical_rule(Bounds::new(x, track.bottom(), 1.0, 5.0), BORDER);
    }
    if timeline.detached_bookmark.is_none() || chrome.drag_ms.is_some() {
        paint.fill(
            Bounds::new(track.x + progress - 3.0, track.y - 4.0, 6.0, track.h + 8.0),
            GREEN,
        );
    }
    let bookmark = layout.bookmark_button();
    let bookmark_open = chrome
        .bookmark_popup
        .as_ref()
        .is_some_and(|(_, popup)| popup.window == window.id);
    paint.fill(bookmark, if bookmark_open { GREEN_LIGHT } else { HEADER });
    paint.icon(
        bookmark,
        [
            0b0111110, 0b0100010, 0b0100010, 0b0100010, 0b0101010, 0b0110110, 0b0100010,
        ],
        if bookmark_open { GREEN } else { INK },
    );
    for control in TRANSPORT_CONTROLS {
        let icon = match control {
            Transport::Back => Some([
                0b0001000, 0b0010000, 0b0100000, 0b1111110, 0b0100000, 0b0010000, 0b0001000,
            ]),
            Transport::Play if timeline.playing || !timeline.paused => Some([0b0110110; 7]),
            Transport::Play => Some([
                0b0100000, 0b0110000, 0b0111100, 0b0111110, 0b0111100, 0b0110000, 0b0100000,
            ]),
            Transport::Next => Some([
                0b0001000, 0b0000100, 0b0000010, 0b0111111, 0b0000010, 0b0000100, 0b0001000,
            ]),
            Transport::TakeOver => None,
        };
        let active = game.connected && dock_command(control, timeline).is_some();
        let button = layout.button(control);
        let primary = active && control == Transport::Play;
        let color = if primary {
            GREEN
        } else if active
            && (control == Transport::TakeOver || chrome.hovered == Some((window.id, control)))
        {
            GREEN_LIGHT
        } else {
            HEADER
        };
        let icon_color = if primary {
            WHITE
        } else if active {
            INK
        } else {
            BORDER
        };
        paint.fill(button, color);
        if let Some(icon) = icon {
            paint.icon(button, icon, icon_color);
        } else {
            paint.centered_text(
                button,
                "Take over",
                if active { GREEN } else { MUTED },
                Style::Label,
            );
        }
    }
}

pub(super) fn draw_bookmark_popup(
    paint: &mut Painter<'_>,
    layout: bookmarks::Layout,
    popup: &bookmarks::Popup,
) {
    let bounds = layout.bounds;
    paint.screen_fill(bounds, BORDER);
    paint.screen_fill(
        Bounds::new(
            bounds.x + 1.0,
            bounds.y + 1.0,
            bounds.w - 2.0,
            bounds.h - 2.0,
        ),
        PAPER,
    );
    paint.screen_fill(layout.name, HEADER);
    paint.screen_fill(layout.save, if popup.can_save { GREEN } else { HEADER });
    let label = if popup.name.is_empty() {
        "Bookmark name"
    } else {
        &popup.name
    };
    let label = fit_label(paint, label, Style::Label, layout.name.w - 17.0);
    paint.screen_text(
        Point::new(layout.name.x + 8.0, layout.name.y + 5.0),
        &label,
        if popup.can_save && !popup.name.is_empty() {
            INK
        } else {
            MUTED
        },
        Style::Label,
    );
    paint.screen_text(
        Point::new(layout.save.x + 11.0, layout.save.y + 5.0),
        "Save",
        if popup.can_save { WHITE } else { MUTED },
        Style::Label,
    );

    if let Some(message) = popup
        .error
        .as_deref()
        .or_else(|| popup.entries.is_empty().then_some("No bookmarks yet"))
    {
        let row = layout.row(0);
        let message = fit_label(paint, message, Style::Label, row.w - 12.0);
        paint.screen_text(
            Point::new(row.x + 3.0, row.y + 5.0),
            &message,
            MUTED,
            Style::Label,
        );
        return;
    }
    for (index, bookmark) in popup
        .entries
        .iter()
        .skip(layout.offset(popup))
        .take(layout.visible)
        .enumerate()
    {
        let row = layout.row(index);
        let selected = popup.selected == Some(bookmark.id);
        let time = timestamp(bookmark.frame.at_ms);
        let remove = layout.remove(index);
        let time_x = remove.x - 10.0 - paint.text_width(&time, Style::Number);
        let label = fit_label(paint, &bookmark.name, Style::Label, time_x - row.x - 14.0);
        if selected {
            paint.screen_fill(row, GREEN_LIGHT);
        }
        paint.screen_text(
            Point::new(row.x + 4.0, row.y + 5.0),
            &label,
            if selected { GREEN } else { INK },
            Style::Label,
        );
        paint.screen_text(Point::new(time_x, row.y + 5.0), &time, MUTED, Style::Number);
        if popup.connected && !selected {
            paint.screen_text(
                Point::new(remove.x + 7.0, row.y + 5.0),
                "×",
                MUTED,
                Style::Label,
            );
        }
    }
}

pub(super) fn draw_reset_prompt(paint: &mut Painter<'_>, layout: TimelineResetLayout) {
    let bounds = layout.bounds;
    paint.screen_fill(bounds, BORDER);
    paint.screen_fill(
        Bounds::new(
            bounds.x + 1.0,
            bounds.y + 1.0,
            bounds.w - 2.0,
            bounds.h - 2.0,
        ),
        PAPER,
    );
    let lines = [
        (11.0, "Reset timeline?", Style::Title, INK),
        (
            35.0,
            "Clear recorded history and restart the game.",
            Style::Label,
            INK,
        ),
        (54.0, "Saved bookmarks will stay.", Style::Label, MUTED),
    ];
    for (y, text, style, color) in lines {
        let text = fit_label(paint, text, style, bounds.w - 28.0);
        paint.screen_text(
            Point::new(bounds.x + 14.0, bounds.y + y),
            &text,
            color,
            style,
        );
    }
    for (button, text, background, ink) in [
        (layout.cancel, "Cancel", HEADER, INK),
        (layout.confirm, "Reset", RED, WHITE),
    ] {
        paint.screen_fill(button, background);
        let x = button.x + (button.w - paint.text_width(text, Style::Label)) / 2.0;
        paint.screen_text(Point::new(x, button.y + 5.0), text, ink, Style::Label);
    }
}

fn timestamp(ms: u64) -> String {
    format!(
        "{}:{:02}.{}",
        ms / 60_000,
        (ms / 1_000) % 60,
        (ms / 100) % 10
    )
}

