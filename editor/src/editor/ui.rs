use engine::graphics::Color;

use super::board::{Bounds, Point};
use super::text::Style;

/// Identifier for interactive widgets within a panel's hierarchical `UiTree`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct WidgetId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ButtonTone {
    Neutral,
    Primary,
    Accent,
    Danger,
    Muted,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hit {
    pub id: WidgetId,
    pub bounds: Bounds,
    /// Normalized `(x, y)` inside `bounds`, each in `[0.0, 1.0]`.
    pub frac: Point,
}

/// Hierarchical UI node supporting nested containers (panels-in-panels) and interactive widgets.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Widget {
    Group {
        id: Option<WidgetId>,
        bounds: Bounds,
        background: Option<Color>,
        border: Option<Color>,
        children: Vec<Widget>,
    },
    Button {
        id: WidgetId,
        bounds: Bounds,
        label: String,
        tone: ButtonTone,
    },
    Slider {
        id: WidgetId,
        bounds: Bounds,
        label: String,
        /// Value normalized to `[0.0, 1.0]`.
        value: f32,
    },
    Meter {
        bounds: Bounds,
        level: f32,
    },
    Label {
        bounds: Bounds,
        text: String,
        style: Style,
        centered: bool,
        muted: bool,
    },
    Region {
        id: WidgetId,
        bounds: Bounds,
        background: Option<Color>,
    },
}

/// Single-source hierarchical UI tree shared by both hit-testing and rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct UiTree {
    pub root: Bounds,
    pub children: Vec<Widget>,
}

impl UiTree {
    pub fn new(root: Bounds) -> Self {
        Self {
            root,
            children: Vec::new(),
        }
    }

    pub fn build(root: Bounds, f: impl FnOnce(&mut UiBuilder<'_>)) -> Self {
        let mut tree = Self::new(root);
        let mut builder = UiBuilder {
            nodes: &mut tree.children,
        };
        f(&mut builder);
        tree
    }

    /// Deepest-first hit-test across the widget hierarchy (supports nested groups/panels).
    pub fn hit(&self, point: Point) -> Option<Hit> {
        if !self.root.contains(point) {
            return None;
        }
        hit_slice(&self.children, point)
    }

    pub fn bounds_of(&self, target: WidgetId) -> Option<Bounds> {
        find_bounds(&self.children, target)
    }
}

pub(super) struct UiBuilder<'a> {
    nodes: &'a mut Vec<Widget>,
}

impl UiBuilder<'_> {
    pub fn group(
        &mut self,
        id: Option<WidgetId>,
        bounds: Bounds,
        background: Option<Color>,
        border: Option<Color>,
        f: impl FnOnce(&mut UiBuilder<'_>),
    ) {
        let mut children = Vec::new();
        let mut nested = UiBuilder {
            nodes: &mut children,
        };
        f(&mut nested);
        self.nodes.push(Widget::Group {
            id,
            bounds,
            background,
            border,
            children,
        });
    }

    pub fn button(&mut self, id: WidgetId, bounds: Bounds, label: impl Into<String>, tone: ButtonTone) {
        self.nodes.push(Widget::Button {
            id,
            bounds,
            label: label.into(),
            tone,
        });
    }

    pub fn slider(&mut self, id: WidgetId, bounds: Bounds, label: impl Into<String>, value: f32) {
        self.nodes.push(Widget::Slider {
            id,
            bounds,
            label: label.into(),
            value: value.clamp(0.0, 1.0),
        });
    }

    pub fn meter(&mut self, bounds: Bounds, level: f32) {
        self.nodes.push(Widget::Meter {
            bounds,
            level: level.clamp(0.0, 1.0),
        });
    }

    pub fn label(
        &mut self,
        bounds: Bounds,
        text: impl Into<String>,
        style: Style,
        centered: bool,
        muted: bool,
    ) {
        self.nodes.push(Widget::Label {
            bounds,
            text: text.into(),
            style,
            centered,
            muted,
        });
    }

    pub fn region(&mut self, id: WidgetId, bounds: Bounds, background: Option<Color>) {
        self.nodes.push(Widget::Region {
            id,
            bounds,
            background,
        });
    }
}

fn hit_slice(nodes: &[Widget], point: Point) -> Option<Hit> {
    // Reverse order respects paint z-order (last painted is topmost).
    for node in nodes.iter().rev() {
        if let Some(hit) = hit_widget(node, point) {
            return Some(hit);
        }
    }
    None
}

fn hit_widget(node: &Widget, point: Point) -> Option<Hit> {
    match node {
        Widget::Group {
            id,
            bounds,
            children,
            ..
        } => {
            if !bounds.contains(point) {
                return None;
            }
            if let Some(child_hit) = hit_slice(children, point) {
                return Some(child_hit);
            }
            id.map(|id| make_hit(id, *bounds, point))
        }
        Widget::Button { id, bounds, .. } | Widget::Region { id, bounds, .. } => {
            bounds.contains(point).then(|| make_hit(*id, *bounds, point))
        }
        Widget::Slider { id, bounds, .. } => {
            let expanded = Bounds::new(bounds.x - 6.0, bounds.y - 6.0, bounds.w + 12.0, bounds.h + 12.0);
            expanded.contains(point).then(|| make_hit(*id, *bounds, point))
        }
        Widget::Meter { .. } | Widget::Label { .. } => None,
    }
}

fn make_hit(id: WidgetId, bounds: Bounds, point: Point) -> Hit {
    let fx = if bounds.w > 0.0 {
        ((point.x - bounds.x) / bounds.w).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let fy = if bounds.h > 0.0 {
        ((point.y - bounds.y) / bounds.h).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Hit {
        id,
        bounds,
        frac: Point::new(fx, fy),
    }
}

fn find_bounds(nodes: &[Widget], target: WidgetId) -> Option<Bounds> {
    for node in nodes {
        match node {
            Widget::Group {
                id,
                bounds,
                children,
                ..
            } => {
                if *id == Some(target) {
                    return Some(*bounds);
                }
                if let Some(found) = find_bounds(children, target) {
                    return Some(found);
                }
            }
            Widget::Button { id, bounds, .. }
            | Widget::Slider { id, bounds, .. }
            | Widget::Region { id, bounds, .. } => {
                if *id == target {
                    return Some(*bounds);
                }
            }
            Widget::Meter { .. } | Widget::Label { .. } => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_groups_hit_test_deepest_child_first() {
        let root = Bounds::new(0.0, 0.0, 400.0, 300.0);
        let outer = WidgetId(1);
        let inner = WidgetId(2);
        let btn = WidgetId(3);
        let tree = UiTree::build(root, |ui| {
            ui.group(Some(outer), Bounds::new(10.0, 10.0, 300.0, 200.0), None, None, |ui| {
                ui.group(Some(inner), Bounds::new(20.0, 20.0, 200.0, 120.0), None, None, |ui| {
                    ui.button(btn, Bounds::new(30.0, 30.0, 80.0, 24.0), "Play", ButtonTone::Primary);
                });
            });
        });

        let hit_btn = tree.hit(Point::new(70.0, 42.0)).unwrap();
        assert_eq!(hit_btn.id, btn);
        assert!((hit_btn.frac.x - 0.5).abs() < 1e-6);

        let hit_inner = tree.hit(Point::new(180.0, 100.0)).unwrap();
        assert_eq!(hit_inner.id, inner);

        let hit_outer = tree.hit(Point::new(260.0, 180.0)).unwrap();
        assert_eq!(hit_outer.id, outer);

        assert!(tree.hit(Point::new(350.0, 250.0)).is_none());
    }
}
