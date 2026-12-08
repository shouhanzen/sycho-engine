use super::super::board::{Bounds, Point};
use super::super::ui::{ButtonTone, UiTree, Widget};
use super::panels::fit_label;
use super::{BORDER, GREEN, GREEN_LIGHT, GRID, HEADER, INK, MUTED, Painter, RED, WHITE};

/// Renders any hierarchical `UiTree` (supporting nested groups / panels-in-panels).
pub(in super::super) fn draw_ui_tree(paint: &mut Painter<'_>, tree: &UiTree) {
    draw_slice(paint, &tree.children);
}

fn draw_slice(paint: &mut Painter<'_>, nodes: &[Widget]) {
    for node in nodes {
        match node {
            Widget::Group {
                bounds,
                background,
                border,
                children,
                ..
            } => {
                if let Some(bg) = *background {
                    paint.fill(*bounds, bg);
                }
                if let Some(color) = *border {
                    paint.horizontal_rule(Bounds::new(bounds.x, bounds.y, bounds.w, 1.0), color);
                    paint.horizontal_rule(
                        Bounds::new(bounds.x, bounds.bottom() - 1.0, bounds.w, 1.0),
                        color,
                    );
                    paint.vertical_rule(Bounds::new(bounds.x, bounds.y, 1.0, bounds.h), color);
                    paint.vertical_rule(
                        Bounds::new(bounds.right() - 1.0, bounds.y, 1.0, bounds.h),
                        color,
                    );
                }
                draw_slice(paint, children);
            }
            Widget::Button {
                bounds,
                label,
                tone,
                ..
            } => {
                let (bg, fg) = match tone {
                    ButtonTone::Neutral => (HEADER, INK),
                    ButtonTone::Primary => (GREEN, WHITE),
                    ButtonTone::Accent => (GREEN_LIGHT, GREEN),
                    ButtonTone::Danger => (RED, WHITE),
                    ButtonTone::Muted => (HEADER, MUTED),
                };
                paint.fill(*bounds, bg);
                paint.centered_text(*bounds, label, fg, super::super::text::Style::Label);
            }
            Widget::Slider {
                bounds,
                label,
                value,
                ..
            } => {
                if !label.is_empty() {
                    paint.text(
                        Point::new(bounds.x - 42.0, bounds.y - 6.0),
                        label,
                        MUTED,
                        super::super::text::Style::Number,
                    );
                }
                paint.fill(*bounds, BORDER);
                let x = bounds.x + f64::from(value.clamp(0.0, 1.0)) * bounds.w;
                paint.fill(
                    Bounds::new(bounds.x, bounds.y, x - bounds.x, bounds.h),
                    GREEN,
                );
                paint.fill(Bounds::new(x - 3.5, bounds.y - 4.0, 7.0, 12.0), GREEN);
            }
            Widget::Meter { bounds, level } => {
                paint.fill(*bounds, GRID);
                let frac = f64::from(level.clamp(0.0, 1.0));
                if frac > 0.005 {
                    let color = if frac > 0.92 { RED } else { GREEN };
                    paint.fill(
                        Bounds::new(bounds.x, bounds.y, bounds.w * frac, bounds.h),
                        color,
                    );
                }
            }
            Widget::Label {
                bounds,
                text,
                style,
                centered,
                muted,
            } => {
                let color = if *muted { MUTED } else { INK };
                if *centered {
                    paint.centered_text(*bounds, text, color, *style);
                } else {
                    let fitted = fit_label(paint, text, *style, bounds.w);
                    paint.text(Point::new(bounds.x, bounds.y + 1.0), &fitted, color, *style);
                }
            }
            Widget::Region {
                bounds, background, ..
            } => {
                if let Some(bg) = *background {
                    paint.fill(*bounds, bg);
                }
            }
        }
    }
}
