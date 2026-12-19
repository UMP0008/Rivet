use gtk::DrawingArea;
use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;

pub const WINDOW_WIDTH: i32 = 400;
pub const WINDOW_HEIGHT: i32 = 540;
// Headroom on top and right so spring overshoot and fluid waves never clip.
const TARGET_W: f64 = 372.0;
// Keeps the movement measured while the stronger damping limits overshoot.
const TIME_SCALE: f64 = 0.52;
const TARGET_H: f64 = 504.0;
type CloseCallback = Box<dyn FnOnce()>;

#[derive(Clone, Copy, Debug)]
struct Spring {
    pos: f64,
    vel: f64,
}

impl Spring {
    fn new(pos: f64) -> Self {
        Self { pos, vel: 0.0 }
    }

    fn step(&mut self, target: f64, stiffness: f64, damping: f64, dt: f64) {
        let accel = stiffness * (target - self.pos) - damping * self.vel;
        self.vel += accel * dt;
        self.pos += self.vel * dt;
    }

    fn is_settled(&self, target: f64) -> bool {
        (self.pos - target).abs() < 0.4 && self.vel.abs() < 2.5
    }
}

#[derive(Clone, Copy, Debug)]
enum Mode {
    IdleHidden,
    Opening,
    IdleOpen,
    Closing,
}

#[derive(Debug)]
struct FluidState {
    mode: Mode,
    elapsed: f64,
    last_frame_us: Option<i64>,
    width: Spring,
    height: Spring,
    radius: Spring,
    wave_amp: f64,
    wave_phase: f64,
    ripple_bias: f64,
}

impl FluidState {
    fn new() -> Self {
        Self {
            mode: Mode::IdleHidden,
            elapsed: 0.0,
            last_frame_us: None,
            width: Spring::new(0.0),
            height: Spring::new(0.0),
            radius: Spring::new(140.0),
            wave_amp: 0.0,
            wave_phase: 0.0,
            ripple_bias: 0.0,
        }
    }

    fn start_open(&mut self) {
        self.mode = Mode::Opening;
        self.elapsed = 0.0;
        self.last_frame_us = None;
        // Keep position and velocity so reopening during a close reverses
        // from the current shape instead of snapping back to the origin.
    }

    fn start_close(&mut self) {
        self.mode = Mode::Closing;
        self.elapsed = 0.0;
        self.last_frame_us = None;
        self.wave_amp = self.wave_amp.max(1.0);
    }

    /// Opacity for inner content locked directly to the actual bg coverage.
    fn content_opacity(&self) -> f64 {
        match self.mode {
            Mode::IdleOpen => 1.0,
            Mode::IdleHidden => 0.0,
            Mode::Opening => {
                let coverage = (self.width.pos / TARGET_W).min(self.height.pos / TARGET_H);
                ((coverage - 0.72) / 0.28).clamp(0.0, 1.0)
            }
            Mode::Closing => {
                let coverage = (self.width.pos / TARGET_W).min(self.height.pos / TARGET_H);
                ((coverage - 0.55) / 0.35).clamp(0.0, 1.0)
            }
        }
    }

    /// Returns `true` while animation should keep ticking.
    fn tick(&mut self, frame_time_us: i64) -> bool {
        let raw_dt = match self.last_frame_us {
            Some(prev) => ((frame_time_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
            None => 1.0 / 60.0,
        };
        let dt = raw_dt * TIME_SCALE;
        self.last_frame_us = Some(frame_time_us);
        self.elapsed += dt;

        match self.mode {
            Mode::Opening => {
                // Fast, crisp tension-release-recoil with subtle traveling edge waves.
                let (tw, th, tr, kw, kh, damp) = if self.elapsed < 0.055 {
                    (TARGET_W * 0.65, TARGET_H * 0.22, 120.0, 220.0, 130.0, 25.0)
                } else if self.elapsed < 0.105 {
                    (TARGET_W * 0.88, TARGET_H * 0.55, 90.0, 290.0, 220.0, 28.0)
                } else {
                    (TARGET_W, TARGET_H, 24.0, 380.0, 340.0, 34.0)
                };

                let prev_vw = self.width.vel;
                let prev_vh = self.height.vel;
                self.width.step(tw, kw, damp, dt);
                self.height.step(th, kh, damp, dt);
                self.radius.step(tr, 290.0, 30.0, dt);

                let accel_mag = ((self.width.vel - prev_vw).abs()
                    + (self.height.vel - prev_vh).abs())
                    * 0.00025;
                if self.elapsed >= 0.08 {
                    self.wave_amp = (self.wave_amp + accel_mag).min(1.8);
                }
                self.wave_amp *= (-8.5 * dt).exp();
                self.wave_phase += 11.0 * dt;
                self.ripple_bias = (self.width.pos - TARGET_W).clamp(-18.0, 18.0) * 0.02;

                if self.elapsed > 0.22
                    && self.width.is_settled(TARGET_W)
                    && self.height.is_settled(TARGET_H)
                    && self.radius.is_settled(24.0)
                    && self.wave_amp < 0.25
                {
                    self.width = Spring::new(TARGET_W);
                    self.height = Spring::new(TARGET_H);
                    self.radius = Spring::new(24.0);
                    self.wave_amp = 0.0;
                    self.mode = Mode::IdleOpen;
                    return false;
                }
                true
            }
            Mode::Closing => {
                self.width.step(0.0, 290.0, 30.0, dt);
                self.height.step(0.0, 320.0, 34.0, dt);
                self.radius.step(140.0, 240.0, 28.0, dt);
                self.wave_amp *= (-10.0 * dt).exp();
                self.wave_phase += 12.0 * dt;

                if self.elapsed > 0.22 || (self.width.pos < 2.0 && self.height.pos < 2.0) {
                    self.width = Spring::new(0.0);
                    self.height = Spring::new(0.0);
                    self.wave_amp = 0.0;
                    self.ripple_bias = 0.0;
                    self.mode = Mode::IdleHidden;
                    return false;
                }
                true
            }
            Mode::IdleHidden | Mode::IdleOpen => false,
        }
    }

    fn draw(&self, cr: &cairo::Context, view_w: f64, view_h: f64) {
        if view_w <= 1.0 || view_h <= 1.0 {
            return;
        }
        let w = self.width.pos.clamp(0.0, view_w - 1.0);
        let h = self.height.pos.clamp(0.0, view_h - 1.0);
        if w < 1.0 || h < 1.0 {
            return;
        }

        let top_y = view_h - h;
        let r = bounded_radius(self.radius.pos, w, h);

        cr.set_source_rgb(0.0, 0.0, 0.0);
        cr.new_path();

        cr.move_to(0.0, view_h);
        cr.line_to(0.0, top_y);

        // One continuous traveling wave around the entire free boundary:
        // s = 0 (left border) -> 0.45 (top-right corner) -> 1.0 (bottom border).
        let top_span = (w - r).max(0.0);
        let right_start = (top_y + r).min(view_h);
        let right_span = (view_h - right_start).max(0.0);
        let arc_len = r * FRAC_PI_2;
        let total_len = (top_span + arc_len + right_span).max(1.0);

        let wave_at = |dist: f64| -> f64 {
            let s = (dist / total_len).clamp(0.0, 1.0);
            let env = (PI * s).sin();
            self.wave_amp * env * (s * 2.2 * PI - self.wave_phase).sin()
                + self.ripple_bias * env * 0.45
        };

        // Top edge (left border -> top-right corner start).
        let top_steps = 22;
        for i in 1..=top_steps {
            let dist = (i as f64 / top_steps as f64) * top_span;
            let x = dist;
            let y = (top_y - wave_at(dist)).clamp(0.0, view_h - 2.0);
            cr.line_to(x, y);
        }

        // Top-right corner: fluid wave flows right through the arc.
        let arc_steps = 12;
        let cx = w - r;
        let cy = top_y + r;
        for i in 1..=arc_steps {
            let frac = i as f64 / arc_steps as f64;
            let angle = -PI * 0.5 + frac * (PI * 0.5);
            let dist = top_span + frac * arc_len;
            let disp = wave_at(dist);
            let x = (cx + (r + disp) * angle.cos()).clamp(1.0, view_w);
            let y = (cy + (r + disp) * angle.sin()).clamp(0.0, view_h - 1.0);
            cr.line_to(x, y);
        }

        // Right edge (corner end -> bottom border).
        let right_steps = 26;
        for i in 1..=right_steps {
            let frac = i as f64 / right_steps as f64;
            let dist = top_span + arc_len + frac * right_span;
            let y = right_start + frac * right_span;
            let x = (w + wave_at(dist)).clamp(1.0, view_w);
            cr.line_to(x, y);
        }

        cr.line_to(0.0, view_h);
        cr.close_path();
        let _ = cr.fill();
    }
}

fn bounded_radius(radius: f64, width: f64, height: f64) -> f64 {
    let max_radius = (width.min(height) * 0.92).max(1.0);
    radius.clamp(0.0, max_radius)
}

#[cfg(test)]
mod tests {
    use super::bounded_radius;

    #[test]
    fn radius_is_valid_for_tiny_opening_frames() {
        assert!((bounded_radius(140.0, 1.2, 1.1) - 1.012).abs() < 1e-12);
        assert!((bounded_radius(140.0, 8.0, 6.0) - 5.52).abs() < 1e-12);
    }
}

#[derive(Clone)]
pub struct FluidSurface {
    pub area: DrawingArea,
    state: Rc<RefCell<FluidState>>,
    ticking: Rc<Cell<bool>>,
    content: Rc<RefCell<Option<gtk::Widget>>>,
    on_close_finished: Rc<RefCell<Option<CloseCallback>>>,
}

impl FluidSurface {
    pub fn new() -> Self {
        let area = DrawingArea::new();
        area.set_content_width(WINDOW_WIDTH);
        area.set_content_height(WINDOW_HEIGHT);
        area.set_hexpand(true);
        area.set_vexpand(true);

        let state = Rc::new(RefCell::new(FluidState::new()));
        let state_draw = state.clone();
        area.set_draw_func(move |_, cr, w, h| {
            state_draw.borrow().draw(cr, w as f64, h as f64);
        });

        Self {
            area,
            state,
            ticking: Rc::new(Cell::new(false)),
            content: Rc::new(RefCell::new(None)),
            on_close_finished: Rc::new(RefCell::new(None)),
        }
    }

    /// Binds content widget so its opacity stays strictly locked to bg coverage.
    pub fn bind_content(&self, widget: &impl IsA<gtk::Widget>) {
        *self.content.borrow_mut() = Some(widget.clone().upcast());
    }

    pub fn open(&self) {
        self.on_close_finished.borrow_mut().take();
        self.state.borrow_mut().start_open();
        self.sync_content_opacity();
        self.area.queue_draw();
        self.ensure_ticking();
    }

    pub fn close(&self, on_finished: impl FnOnce() + 'static) {
        *self.on_close_finished.borrow_mut() = Some(Box::new(on_finished));
        self.state.borrow_mut().start_close();
        self.sync_content_opacity();
        self.area.queue_draw();
        self.ensure_ticking();
    }

    fn sync_content_opacity(&self) {
        let opacity = self.state.borrow().content_opacity();
        if let Some(widget) = self.content.borrow().as_ref() {
            widget.set_opacity(opacity);
        }
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let state = self.state.clone();
        let ticking = self.ticking.clone();
        let content = self.content.clone();
        let on_close_finished = self.on_close_finished.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (keep_going, opacity) = {
                let mut st = state.borrow_mut();
                let keep = st.tick(frame_clock.frame_time());
                (keep, st.content_opacity())
            };
            if let Some(c) = content.borrow().as_ref() {
                c.set_opacity(opacity);
            }
            widget.queue_draw();
            if keep_going {
                glib::ControlFlow::Continue
            } else {
                ticking.set(false);
                if let Some(on_finished) = on_close_finished.borrow_mut().take() {
                    on_finished();
                }
                glib::ControlFlow::Break
            }
        });
    }
}
