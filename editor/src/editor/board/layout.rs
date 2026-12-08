use engine::embedded::MAX_PREVIEW_DIMENSION;
use engine::surface::SurfaceSize;

use super::{Bounds, EDGE, MIN_TIMELINE_HEIGHT, Panel, Point, TITLE_HEIGHT};

#[derive(Clone, Copy)]
pub struct PanelMenu {
    pub button: Bounds,
    pub popup: Bounds,
}

impl PanelMenu {
    pub fn new(size: SurfaceSize) -> Self {
        let button = Bounds::new(16.0, f64::from(size.height) - 52.0, 36.0, 36.0);
        let height = Panel::ALL.len() as f64 * 30.0 + 10.0;
        Self {
            button,
            popup: Bounds::new(button.x, button.y - height - 7.0, 168.0, height),
        }
    }

    pub fn covers(self, open: bool) -> impl Iterator<Item = Bounds> {
        [Some(self.button), open.then_some(self.popup)]
            .into_iter()
            .flatten()
    }

    pub fn row(self, index: usize) -> Bounds {
        Bounds::new(
            self.popup.x + 4.0,
            self.popup.y + 5.0 + index as f64 * 30.0,
            self.popup.w - 8.0,
            30.0,
        )
    }

    pub fn panel_at(self, point: Point) -> Option<Panel> {
        Panel::ALL
            .into_iter()
            .enumerate()
            .find(|(index, _)| self.row(*index).contains(point))
            .map(|(_, panel)| panel)
    }
}

#[derive(Clone, Copy)]
pub struct Edges {
    pub horizontal: i8,
    pub vertical: i8,
}

impl Edges {
    pub fn within(bounds: Bounds, zoom: f64, point: Point) -> Option<Self> {
        if bounds.grip().contains(point) {
            return Some(Self {
                horizontal: 1,
                vertical: 1,
            });
        }
        let margin = (EDGE / zoom).min(bounds.w.min(bounds.h) / 5.0);
        let horizontal = if point.x < bounds.x + margin {
            -1
        } else if point.x >= bounds.right() - margin {
            1
        } else {
            0
        };
        let vertical = if point.y < bounds.y + margin {
            -1
        } else if point.y >= bounds.bottom() - margin {
            1
        } else {
            0
        };
        (horizontal != 0 || vertical != 0).then_some(Self {
            horizontal,
            vertical,
        })
    }

    pub fn resize(self, panel: Panel, initial: Bounds, delta: Point, dpi: f64) -> Bounds {
        let min = panel.minimum();
        let (max_w, max_h) = if panel == Panel::Game {
            let max_body = f64::from(MAX_PREVIEW_DIMENSION) / dpi;
            (
                (max_body + 2.0).max(min.x),
                (max_body + TITLE_HEIGHT + 1.0).max(min.y),
            )
        } else {
            (f64::INFINITY, f64::INFINITY)
        };
        let w = (initial.w + delta.x * f64::from(self.horizontal)).clamp(min.x, max_w);
        let h = (initial.h + delta.y * f64::from(self.vertical)).clamp(min.y, max_h);
        let x = if self.horizontal < 0 {
            initial.right() - w
        } else {
            initial.x
        };
        let y = if self.vertical < 0 {
            initial.bottom() - h
        } else {
            initial.y
        };
        Bounds::new(x, y, w, h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Back,
    Play,
    Next,
    TakeOver,
}

pub const TRANSPORT_CONTROLS: [Transport; 4] = [
    Transport::Back,
    Transport::Play,
    Transport::Next,
    Transport::TakeOver,
];

#[derive(Clone, Copy)]
pub struct GameHeader {
    pub zoom_track: Bounds,
    pub volume_track: Bounds,
    pub resolution: Bounds,
    pub lifecycle_button: Bounds,
    pub fullscreen_button: Bounds,
}

impl GameHeader {
    pub fn new(panel: Bounds) -> Self {
        let fullscreen_button = Bounds::new(
            panel.right() - 54.0,
            panel.y + 3.0,
            23.0,
            TITLE_HEIGHT - 6.0,
        );
        let lifecycle_width = if panel.w < 365.0 { 58.0 } else { 70.0 };
        let lifecycle_button = Bounds::new(
            fullscreen_button.x - lifecycle_width - 6.0,
            panel.y + 3.0,
            lifecycle_width,
            TITLE_HEIGHT - 6.0,
        );
        let resolution_width = if panel.w >= 365.0 {
            (panel.w * 0.22).clamp(72.0, 104.0)
        } else {
            0.0
        };
        let resolution = Bounds::new(
            lifecycle_button.x - resolution_width - 7.0,
            panel.y + 2.0,
            resolution_width,
            TITLE_HEIGHT - 4.0,
        );
        let zoom_width = (panel.w * 0.16).clamp(40.0, 116.0);
        let zoom_track = Bounds::new(
            resolution.x - zoom_width - 16.0,
            panel.y + 14.0,
            zoom_width,
            3.0,
        );
        let available_volume = (zoom_track.x - panel.x - 94.0).max(0.0);
        let volume_width = (panel.w * 0.11).clamp(28.0, 92.0).min(available_volume);
        let volume_width = if volume_width >= 18.0 {
            volume_width
        } else {
            0.0
        };
        let volume_track = Bounds::new(
            zoom_track.x - volume_width - 20.0,
            zoom_track.y,
            volume_width,
            zoom_track.h,
        );
        Self {
            zoom_track,
            volume_track,
            resolution,
            lifecycle_button,
            fullscreen_button,
        }
    }

    pub fn hit_volume(self, point: Point) -> bool {
        self.volume_track.w > 0.0
            && Bounds::new(
                self.volume_track.x - 20.0,
                self.volume_track.y - 7.0,
                self.volume_track.w + 26.0,
                self.volume_track.h + 14.0,
            )
            .contains(point)
    }

    pub fn volume_at(self, x: f64) -> u8 {
        (((x - self.volume_track.x) / self.volume_track.w).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    pub fn volume_thumb_x(self, percent: u8) -> f64 {
        self.volume_track.x + f64::from(percent.min(100)) / 100.0 * self.volume_track.w
    }

    pub fn hit_zoom(self, point: Point) -> bool {
        Bounds::new(
            self.zoom_track.x - 12.0,
            self.zoom_track.y - 7.0,
            self.zoom_track.w + 24.0,
            self.zoom_track.h + 14.0,
        )
        .contains(point)
    }

    pub fn zoom_at(self, x: f64) -> f64 {
        let fraction = ((x - self.zoom_track.x) / self.zoom_track.w).clamp(0.0, 1.0);
        if (fraction - 0.5).abs() < 0.015 {
            1.0
        } else {
            (fraction * 2.0 - 1.0).exp2()
        }
    }

    pub fn thumb_x(self, zoom: f64) -> f64 {
        self.zoom_track.x + (zoom.log2() + 1.0) / 2.0 * self.zoom_track.w
    }
}

#[derive(Clone, Copy)]
pub struct TimelineLayout {
    panel: Bounds,
    pub track: Bounds,
}

impl TimelineLayout {
    pub fn new(panel: Bounds) -> Self {
        Self {
            panel,
            track: Bounds::new(
                panel.x + 16.0,
                panel.y + TITLE_HEIGHT + 10.0 + (panel.h - MIN_TIMELINE_HEIGHT) / 2.0,
                panel.w - 32.0,
                8.0,
            ),
        }
    }

    pub fn button(self, control: Transport) -> Bounds {
        let height = 24.0;
        let y = self.panel.bottom() - height - 9.0;
        let takeover_width = (self.panel.w - 194.0).clamp(70.0, 104.0);
        let takeover_x = self.panel.right() - takeover_width - 16.0;
        let center = (self.panel.x + self.panel.w / 2.0).min(takeover_x - 67.0);
        let (offset, width) = match control {
            Transport::Back => (-57.0, 30.0),
            Transport::Play => (-19.0, 38.0),
            Transport::Next => (27.0, 30.0),
            Transport::TakeOver => return Bounds::new(takeover_x, y, takeover_width, height),
        };
        Bounds::new(center + offset, y, width, height)
    }

    pub fn bookmark_button(self) -> Bounds {
        Bounds::new(self.panel.x + 16.0, self.panel.bottom() - 33.0, 28.0, 24.0)
    }

    pub fn reset_button(self) -> Bounds {
        Bounds::new(self.panel.right() - 84.0, self.panel.y + 4.0, 54.0, 22.0)
    }

    pub fn hit_button(self, point: Point) -> Option<Transport> {
        TRANSPORT_CONTROLS
            .into_iter()
            .find(|&control| self.button(control).contains(point))
    }

    pub fn hit_track(self, point: Point) -> bool {
        Bounds::new(
            self.track.x - 6.0,
            self.track.y - 6.0,
            self.track.w + 12.0,
            self.track.h + 12.0,
        )
        .contains(point)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TimelineResetLayout {
    pub bounds: Bounds,
    pub cancel: Bounds,
    pub confirm: Bounds,
}

impl TimelineResetLayout {
    pub fn new(anchor: Bounds, surface: SurfaceSize) -> Self {
        let screen_width = f64::from(surface.width);
        let screen_height = f64::from(surface.height);
        let width = 318.0_f64.min((screen_width - 12.0).max(1.0));
        let height = 115.0;
        let x = (anchor.right() - width).clamp(6.0, (screen_width - width - 6.0).max(6.0));
        let below = anchor.bottom() + 4.0;
        let y = if below + height + 6.0 <= screen_height {
            below
        } else {
            anchor.y - height - 4.0
        };
        let y = y.clamp(6.0, (screen_height - height - 6.0).max(6.0));
        Self {
            bounds: Bounds::new(x, y, width, height),
            cancel: Bounds::new(x + width - 164.0, y + 78.0, 72.0, 26.0),
            confirm: Bounds::new(x + width - 83.0, y + 78.0, 72.0, 26.0),
        }
    }
}

