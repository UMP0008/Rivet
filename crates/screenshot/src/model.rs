use rivet_services::compositor::WindowRect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Region,
    Window,
    Screen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnnotationTool {
    Select,
    Pen,
    Highlighter,
    Arrow,
    Rect,
    Redact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrokeSize {
    Small,
    Medium,
    Large,
}

impl StrokeSize {
    pub fn next(self) -> Self {
        match self {
            Self::Small => Self::Medium,
            Self::Medium => Self::Large,
            Self::Large => Self::Small,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "S",
            Self::Medium => "M",
            Self::Large => "L",
        }
    }

    pub fn width(self) -> f64 {
        match self {
            Self::Small => 2.5,
            Self::Medium => 5.0,
            Self::Large => 9.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn from_points(x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        let min_x = x0.min(x1);
        let min_y = y0.min(y1);
        let max_x = x0.max(x1);
        let max_y = y0.max(y1);
        Self {
            x: min_x,
            y: min_y,
            w: (max_x - min_x).max(0.0),
            h: (max_y - min_y).max(0.0),
        }
    }

    pub fn clamp_to(self, max_w: f64, max_h: f64) -> Self {
        let x0 = self.x.clamp(0.0, max_w);
        let y0 = self.y.clamp(0.0, max_h);
        let x1 = (self.x + self.w).clamp(0.0, max_w);
        let y1 = (self.y + self.h).clamp(0.0, max_h);
        Self {
            x: x0.min(x1),
            y: y0.min(y1),
            w: (x1 - x0).abs(),
            h: (y1 - y0).abs(),
        }
    }

    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeHandle {
    TopLeft,
    Top,
    TopRight,
    Right,
    BottomRight,
    Bottom,
    BottomLeft,
    Left,
    Move,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Annotation {
    Pen {
        points: Vec<(f64, f64)>,
        color: (f64, f64, f64),
        width: f64,
        alpha: f64,
    },
    Arrow {
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
        color: (f64, f64, f64),
        width: f64,
    },
    Rect {
        rect: Rect,
        color: (f64, f64, f64),
        width: f64,
    },
    Redact {
        rect: Rect,
        block_size: u32,
    },
}

pub const SWATCH_COUNT: usize = 6;

pub fn swatch_color(index: usize, accent: (u8, u8, u8)) -> (f64, f64, f64) {
    match index {
        0 => (
            accent.0 as f64 / 255.0,
            accent.1 as f64 / 255.0,
            accent.2 as f64 / 255.0,
        ),
        1 => (0.98, 0.32, 0.36), // Coral Red
        2 => (0.99, 0.78, 0.22), // Amber Gold
        3 => (0.24, 0.86, 0.56), // Emerald
        4 => (0.98, 0.98, 1.00), // Pure White
        _ => (0.06, 0.06, 0.08), // Obsidian
    }
}

pub struct ScreenshotModel {
    pub screen_w: f64,
    pub screen_h: f64,
    pub mode: CaptureMode,
    pub tool: AnnotationTool,
    pub color_index: usize,
    pub stroke_size: StrokeSize,
    pub delay_secs: u8,
    pub selection: Option<Rect>,
    pub windows: Vec<WindowRect>,
    pub hovered_window: Option<WindowRect>,
    pub annotations: Vec<Annotation>,
    pub active_annotation: Option<Annotation>,
    pub show_annotations_bar: bool,
}

impl ScreenshotModel {
    pub fn new(screen_w: f64, screen_h: f64) -> Self {
        Self {
            screen_w,
            screen_h,
            mode: CaptureMode::Region,
            tool: AnnotationTool::Select,
            color_index: 0,
            stroke_size: StrokeSize::Medium,
            delay_secs: 0,
            selection: Some(Self::default_center_selection(screen_w, screen_h)),
            windows: Vec::new(),
            hovered_window: None,
            annotations: Vec::new(),
            active_annotation: None,
            show_annotations_bar: false,
        }
    }

    pub fn default_center_selection(screen_w: f64, screen_h: f64) -> Rect {
        let w = (screen_w * 0.52).clamp(260.0, screen_w - 80.0);
        let h = (screen_h * 0.48).clamp(180.0, screen_h - 240.0);
        Rect {
            x: ((screen_w - w) * 0.5).max(0.0),
            y: ((screen_h - h) * 0.42).max(24.0),
            w,
            h,
        }
    }

    pub fn reset(&mut self, screen_w: f64, screen_h: f64, windows: Vec<WindowRect>) {
        self.screen_w = screen_w;
        self.screen_h = screen_h;
        self.mode = CaptureMode::Region;
        self.tool = AnnotationTool::Select;
        self.selection = Some(Self::default_center_selection(screen_w, screen_h));
        self.windows = windows;
        self.hovered_window = None;
        self.annotations.clear();
        self.active_annotation = None;
        self.show_annotations_bar = false;
    }

    pub fn cycle_delay(&mut self) {
        self.delay_secs = match self.delay_secs {
            0 => 3,
            3 => 5,
            _ => 0,
        };
    }

    pub fn set_mode(&mut self, mode: CaptureMode) {
        self.mode = mode;
        match mode {
            CaptureMode::Screen => {
                self.selection = Some(Rect {
                    x: 0.0,
                    y: 0.0,
                    w: self.screen_w,
                    h: self.screen_h,
                });
                self.hovered_window = None;
            }
            CaptureMode::Window => {
                self.selection = None;
                self.tool = AnnotationTool::Select;
            }
            CaptureMode::Region => {
                self.hovered_window = None;
                if self.selection.is_none()
                    || self
                        .selection
                        .is_some_and(|s| s.w >= self.screen_w - 2.0 && s.h >= self.screen_h - 2.0)
                {
                    self.selection = Some(Self::default_center_selection(self.screen_w, self.screen_h));
                }
            }
        }
    }

    pub fn update_hovered_window(&mut self, px: f64, py: f64) {
        if self.mode != CaptureMode::Window {
            self.hovered_window = None;
            return;
        }
        let ix = px.round() as i32;
        let iy = py.round() as i32;
        self.hovered_window = self
            .windows
            .iter()
            .find(|w| ix >= w.x && ix <= w.x + w.width && iy >= w.y && iy <= w.y + w.height)
            .cloned();
    }

    pub fn hit_test_selection_handle(&self, px: f64, py: f64) -> Option<ResizeHandle> {
        let r = self.selection?;
        let pad = 11.0;
        let near_l = (px - r.x).abs() <= pad;
        let near_r = (px - r.right()).abs() <= pad;
        let near_t = (py - r.y).abs() <= pad;
        let near_b = (py - r.bottom()).abs() <= pad;
        let in_x = px >= r.x - pad && px <= r.right() + pad;
        let in_y = py >= r.y - pad && py <= r.bottom() + pad;

        if near_l && near_t {
            Some(ResizeHandle::TopLeft)
        } else if near_r && near_t {
            Some(ResizeHandle::TopRight)
        } else if near_l && near_b {
            Some(ResizeHandle::BottomLeft)
        } else if near_r && near_b {
            Some(ResizeHandle::BottomRight)
        } else if near_t && in_x {
            Some(ResizeHandle::Top)
        } else if near_b && in_x {
            Some(ResizeHandle::Bottom)
        } else if near_l && in_y {
            Some(ResizeHandle::Left)
        } else if near_r && in_y {
            Some(ResizeHandle::Right)
        } else if r.contains(px, py) {
            Some(ResizeHandle::Move)
        } else {
            None
        }
    }

    pub fn apply_resize(&mut self, base: Rect, handle: ResizeHandle, dx: f64, dy: f64) {
        let min_sz = 16.0;
        let mut x0 = base.x;
        let mut y0 = base.y;
        let mut x1 = base.right();
        let mut y1 = base.bottom();

        match handle {
            ResizeHandle::Move => {
                let nx = (base.x + dx).clamp(0.0, (self.screen_w - base.w).max(0.0));
                let ny = (base.y + dy).clamp(0.0, (self.screen_h - base.h).max(0.0));
                self.selection = Some(Rect {
                    x: nx,
                    y: ny,
                    w: base.w,
                    h: base.h,
                });
                return;
            }
            ResizeHandle::TopLeft => {
                x0 = (base.x + dx).clamp(0.0, x1 - min_sz);
                y0 = (base.y + dy).clamp(0.0, y1 - min_sz);
            }
            ResizeHandle::Top => {
                y0 = (base.y + dy).clamp(0.0, y1 - min_sz);
            }
            ResizeHandle::TopRight => {
                x1 = (base.right() + dx).clamp(x0 + min_sz, self.screen_w);
                y0 = (base.y + dy).clamp(0.0, y1 - min_sz);
            }
            ResizeHandle::Right => {
                x1 = (base.right() + dx).clamp(x0 + min_sz, self.screen_w);
            }
            ResizeHandle::BottomRight => {
                x1 = (base.right() + dx).clamp(x0 + min_sz, self.screen_w);
                y1 = (base.bottom() + dy).clamp(y0 + min_sz, self.screen_h);
            }
            ResizeHandle::Bottom => {
                y1 = (base.bottom() + dy).clamp(y0 + min_sz, self.screen_h);
            }
            ResizeHandle::BottomLeft => {
                x0 = (base.x + dx).clamp(0.0, x1 - min_sz);
                y1 = (base.bottom() + dy).clamp(y0 + min_sz, self.screen_h);
            }
            ResizeHandle::Left => {
                x0 = (base.x + dx).clamp(0.0, x1 - min_sz);
            }
        }
        self.selection = Some(Rect {
            x: x0,
            y: y0,
            w: (x1 - x0).max(min_sz),
            h: (y1 - y0).max(min_sz),
        });
    }

    pub fn undo(&mut self) {
        self.annotations.pop();
    }

    pub fn clear_annotations(&mut self) {
        self.annotations.clear();
        self.active_annotation = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalizes_and_clamps() {
        let r = Rect::from_points(200.0, 150.0, 50.0, 30.0);
        assert_eq!(r.x, 50.0);
        assert_eq!(r.y, 30.0);
        assert_eq!(r.w, 150.0);
        assert_eq!(r.h, 120.0);
        let c = Rect {
            x: -20.0,
            y: 10.0,
            w: 500.0,
            h: 300.0,
        }
        .clamp_to(400.0, 200.0);
        assert_eq!(c.x, 0.0);
        assert_eq!(c.w, 400.0);
        assert_eq!(c.h, 190.0);
    }

    #[test]
    fn handle_hit_testing_and_window_hover() {
        let mut m = ScreenshotModel::new(1920.0, 1080.0);
        m.selection = Some(Rect {
            x: 100.0,
            y: 100.0,
            w: 400.0,
            h: 300.0,
        });
        assert_eq!(
            m.hit_test_selection_handle(102.0, 102.0),
            Some(ResizeHandle::TopLeft)
        );
        assert_eq!(
            m.hit_test_selection_handle(500.0, 400.0),
            Some(ResizeHandle::BottomRight)
        );
        assert_eq!(
            m.hit_test_selection_handle(250.0, 250.0),
            Some(ResizeHandle::Move)
        );

        m.windows = vec![WindowRect {
            address: "0x1".into(),
            class: "kitty".into(),
            title: "Terminal".into(),
            x: 40,
            y: 50,
            width: 800,
            height: 600,
        }];
        m.set_mode(CaptureMode::Window);
        m.update_hovered_window(100.0, 100.0);
        assert_eq!(
            m.hovered_window.as_ref().map(|w| w.class.as_str()),
            Some("kitty")
        );
    }
}
