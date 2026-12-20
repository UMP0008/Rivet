use crate::config::AnimationMode;
use std::f64::consts::{FRAC_PI_2, PI};

const TIME_SCALE: f64 = 0.82;
const REDUCED_DURATION_S: f64 = 0.12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorOrigin {
    BottomLeft,
    BottomCenter,
    BottomRight,
    TopCenter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContourMode {
    IdleHidden,
    Opening,
    IdleOpen,
    Closing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContourPoint {
    pub x: f64,
    pub y: f64,
}

impl ContourPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidSpec {
    pub origin: AnchorOrigin,
    pub target_w: f64,
    pub target_h: f64,
    pub corner_radius: f64,
}

impl FluidSpec {
    pub fn bottom_left(target_w: f64, target_h: f64, corner_radius: f64) -> Self {
        Self {
            origin: AnchorOrigin::BottomLeft,
            target_w,
            target_h,
            corner_radius,
        }
    }
}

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
        let sub_dt = dt * 0.25;
        for _ in 0..4 {
            let accel = stiffness * (target - self.pos) - damping * self.vel;
            self.vel += accel * sub_dt;
            self.pos += self.vel * sub_dt;
        }
    }

    fn is_settled(&self, target: f64) -> bool {
        (self.pos - target).abs() < 0.4 && self.vel.abs() < 2.5
    }
}

#[derive(Clone, Debug)]
pub struct FluidContour {
    spec: FluidSpec,
    mode: ContourMode,
    active_anim: AnimationMode,
    elapsed: f64,
    last_frame_us: Option<i64>,
    width: Spring,
    height: Spring,
    radius: Spring,
    wave_amp: f64,
    wave_phase: f64,
    ripple_bias: f64,
    reduced_alpha: f64,
}

impl FluidContour {
    pub fn new(spec: FluidSpec) -> Self {
        Self {
            spec,
            mode: ContourMode::IdleHidden,
            active_anim: AnimationMode::Full,
            elapsed: 0.0,
            last_frame_us: None,
            width: Spring::new(0.0),
            height: Spring::new(0.0),
            radius: Spring::new(140.0),
            wave_amp: 0.0,
            wave_phase: 0.0,
            ripple_bias: 0.0,
            reduced_alpha: 0.0,
        }
    }

    pub fn spec(&self) -> FluidSpec {
        self.spec
    }

    pub fn mode(&self) -> ContourMode {
        self.mode
    }

    pub fn current_size(&self) -> (f64, f64) {
        (self.width.pos, self.height.pos)
    }

    pub fn set_target_size(&mut self, target_w: f64, target_h: f64) {
        self.spec.target_w = target_w;
        self.spec.target_h = target_h;
        if self.mode == ContourMode::IdleOpen {
            self.width = Spring::new(target_w);
            self.height = Spring::new(target_h);
        }
    }

    pub fn start_open(&mut self, anim: AnimationMode) {
        self.active_anim = anim;
        self.elapsed = 0.0;
        self.last_frame_us = None;
        match anim {
            AnimationMode::Off => {
                self.width = Spring::new(self.spec.target_w);
                self.height = Spring::new(self.spec.target_h);
                self.radius = Spring::new(self.spec.corner_radius);
                self.wave_amp = 0.0;
                self.ripple_bias = 0.0;
                self.reduced_alpha = 1.0;
                self.mode = ContourMode::IdleOpen;
            }
            AnimationMode::Reduced => {
                self.width = Spring::new(self.spec.target_w);
                self.height = Spring::new(self.spec.target_h);
                self.radius = Spring::new(self.spec.corner_radius);
                self.wave_amp = 0.0;
                self.ripple_bias = 0.0;
                self.mode = ContourMode::Opening;
            }
            AnimationMode::Full => {
                // Keep position and velocity so reopening during a close reverses smoothly.
                self.mode = ContourMode::Opening;
            }
        }
    }

    pub fn start_close(&mut self, anim: AnimationMode) {
        self.active_anim = anim;
        self.elapsed = 0.0;
        self.last_frame_us = None;
        match anim {
            AnimationMode::Off => {
                self.width = Spring::new(0.0);
                self.height = Spring::new(0.0);
                self.radius = Spring::new(140.0);
                self.wave_amp = 0.0;
                self.ripple_bias = 0.0;
                self.reduced_alpha = 0.0;
                self.mode = ContourMode::IdleHidden;
            }
            AnimationMode::Reduced => {
                self.wave_amp = 0.0;
                self.ripple_bias = 0.0;
                self.mode = ContourMode::Closing;
            }
            AnimationMode::Full => {
                self.mode = ContourMode::Closing;
                self.wave_amp = self.wave_amp.max(1.0);
            }
        }
    }

    pub fn surface_alpha(&self, anim: AnimationMode) -> f64 {
        match anim {
            AnimationMode::Reduced => self.reduced_alpha.clamp(0.0, 1.0),
            AnimationMode::Full | AnimationMode::Off => match self.mode {
                ContourMode::IdleHidden => 0.0,
                _ => 1.0,
            },
        }
    }

    pub fn content_opacity(&self) -> f64 {
        match self.mode {
            ContourMode::IdleOpen => 1.0,
            ContourMode::IdleHidden => 0.0,
            ContourMode::Opening => {
                if self.active_anim == AnimationMode::Reduced {
                    return self.reduced_alpha.clamp(0.0, 1.0);
                }
                let coverage =
                    (self.width.pos / self.spec.target_w).min(self.height.pos / self.spec.target_h);
                ((coverage - 0.55) / 0.45).clamp(0.0, 1.0)
            }
            ContourMode::Closing => {
                if self.active_anim == AnimationMode::Reduced {
                    return self.reduced_alpha.clamp(0.0, 1.0);
                }
                let coverage =
                    (self.width.pos / self.spec.target_w).min(self.height.pos / self.spec.target_h);
                ((coverage - 0.55) / 0.45).clamp(0.0, 1.0)
            }
        }
    }

    /// Advances physics by one display frame. Returns `true` while animation should keep ticking.
    pub fn tick(&mut self, frame_time_us: i64, anim: AnimationMode) -> bool {
        if anim == AnimationMode::Off {
            return false;
        }

        let raw_dt = match self.last_frame_us {
            Some(prev) => ((frame_time_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
            None => 1.0 / 60.0,
        };
        self.last_frame_us = Some(frame_time_us);

        if anim == AnimationMode::Reduced {
            self.elapsed += raw_dt;
            let step = raw_dt / REDUCED_DURATION_S;
            return match self.mode {
                ContourMode::Opening => {
                    self.reduced_alpha = (self.reduced_alpha + step).min(1.0);
                    if self.reduced_alpha >= 1.0 {
                        self.mode = ContourMode::IdleOpen;
                        false
                    } else {
                        true
                    }
                }
                ContourMode::Closing => {
                    self.reduced_alpha = (self.reduced_alpha - step).max(0.0);
                    if self.reduced_alpha <= 0.0 {
                        self.width = Spring::new(0.0);
                        self.height = Spring::new(0.0);
                        self.mode = ContourMode::IdleHidden;
                        false
                    } else {
                        true
                    }
                }
                ContourMode::IdleHidden | ContourMode::IdleOpen => false,
            };
        }

        let dt = raw_dt * TIME_SCALE;
        self.elapsed += dt;
        let target_w = self.spec.target_w;
        let target_h = self.spec.target_h;
        let target_r = self.spec.corner_radius;

        match self.mode {
            ContourMode::Opening => {
                let (tw, th, tr, kw, kh, damp) = if self.elapsed < 0.042 {
                    (target_w * 0.70, target_h * 0.30, 110.0, 280.0, 190.0, 29.0)
                } else if self.elapsed < 0.085 {
                    (target_w * 0.92, target_h * 0.66, 76.0, 350.0, 290.0, 34.0)
                } else {
                    (target_w, target_h, target_r, 430.0, 390.0, 39.5)
                };

                let prev_vw = self.width.vel;
                let prev_vh = self.height.vel;
                self.width.step(tw, kw, damp, dt);
                self.height.step(th, kh, damp, dt);
                self.radius.step(tr, 340.0, 35.0, dt);

                let accel_mag = ((self.width.vel - prev_vw).abs()
                    + (self.height.vel - prev_vh).abs())
                    * 0.00018;
                if self.elapsed >= 0.06 {
                    self.wave_amp = (self.wave_amp + accel_mag).min(1.4);
                }
                self.wave_amp *= (-11.0 * dt).exp();
                self.wave_phase += 12.0 * dt;
                self.ripple_bias = (self.width.pos - target_w).clamp(-14.0, 14.0) * 0.018;

                if self.elapsed > 0.18
                    && self.width.is_settled(target_w)
                    && self.height.is_settled(target_h)
                    && self.radius.is_settled(target_r)
                    && self.wave_amp < 0.22
                {
                    self.width = Spring::new(target_w);
                    self.height = Spring::new(target_h);
                    self.radius = Spring::new(target_r);
                    self.wave_amp = 0.0;
                    self.ripple_bias = 0.0;
                    self.reduced_alpha = 1.0;
                    self.mode = ContourMode::IdleOpen;
                    return false;
                }
                true
            }
            ContourMode::Closing => {
                // Exact staged mirror of Opening: pull back fluidly into the screen corner
                // without cutting off mid-flight.
                let (tw, th, tr, kw, kh, damp) = if self.elapsed < 0.042 {
                    (target_w * 0.90, target_h * 0.60, 82.0, 350.0, 290.0, 34.0)
                } else if self.elapsed < 0.085 {
                    (target_w * 0.65, target_h * 0.26, 115.0, 280.0, 190.0, 29.0)
                } else {
                    (0.0, 0.0, 140.0, 410.0, 380.0, 38.0)
                };

                let prev_vw = self.width.vel;
                let prev_vh = self.height.vel;
                self.width.step(tw, kw, damp, dt);
                self.height.step(th, kh, damp, dt);
                self.radius.step(tr, 290.0, 30.0, dt);

                let accel_mag = ((self.width.vel - prev_vw).abs()
                    + (self.height.vel - prev_vh).abs())
                    * 0.00022;
                self.wave_amp = (self.wave_amp + accel_mag).min(1.6);
                self.wave_amp *= (-8.5 * dt).exp();
                self.wave_phase += 11.0 * dt;
                self.ripple_bias = self.width.pos.clamp(0.0, 18.0) * 0.015;

                if (self.width.pos < 1.5 && self.height.pos < 1.5) || self.elapsed > 0.72 {
                    self.width = Spring::new(0.0);
                    self.height = Spring::new(0.0);
                    self.wave_amp = 0.0;
                    self.ripple_bias = 0.0;
                    self.reduced_alpha = 0.0;
                    self.mode = ContourMode::IdleHidden;
                    return false;
                }
                true
            }
            ContourMode::IdleHidden | ContourMode::IdleOpen => false,
        }
    }

    /// Samples a closed polygon welded cleanly to the configured screen border.
    pub fn sample_polygon(&self, view_w: f64, view_h: f64) -> Vec<ContourPoint> {
        if view_w <= 1.0 || view_h <= 1.0 {
            return Vec::new();
        }
        let w = self.width.pos.clamp(0.0, view_w - 1.0);
        let h = self.height.pos.clamp(0.0, view_h - 1.0);
        if w < 1.0 || h < 1.0 {
            return Vec::new();
        }

        match self.spec.origin {
            AnchorOrigin::BottomLeft => self.sample_bottom_left(w, h, view_w, view_h),
            AnchorOrigin::BottomRight => self
                .sample_bottom_left(w, h, view_w, view_h)
                .into_iter()
                .map(|p| ContourPoint::new(view_w - p.x, p.y))
                .collect(),
            AnchorOrigin::BottomCenter => self.sample_bottom_center(w, h, view_w, view_h),
            AnchorOrigin::TopCenter => self
                .sample_bottom_center(w, h, view_w, view_h)
                .into_iter()
                .map(|p| ContourPoint::new(p.x, view_h - p.y))
                .collect(),
        }
    }

    fn sample_bottom_left(&self, w: f64, h: f64, view_w: f64, view_h: f64) -> Vec<ContourPoint> {
        let top_y = view_h - h;
        let r = bounded_radius(self.radius.pos, w, h);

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

        let mut pts = Vec::with_capacity(64);
        pts.push(ContourPoint::new(0.0, view_h));
        pts.push(ContourPoint::new(0.0, top_y));

        let top_steps = 22;
        for i in 1..=top_steps {
            let dist = (i as f64 / top_steps as f64) * top_span;
            let y = (top_y - wave_at(dist)).clamp(0.0, view_h - 2.0);
            pts.push(ContourPoint::new(dist, y));
        }

        let arc_steps = 12;
        let cx = w - r;
        let cy = top_y + r;
        for i in 1..=arc_steps {
            let frac = i as f64 / arc_steps as f64;
            let angle = -FRAC_PI_2 + frac * FRAC_PI_2;
            let dist = top_span + frac * arc_len;
            let disp = wave_at(dist);
            let x = (cx + (r + disp) * angle.cos()).clamp(1.0, view_w);
            let y = (cy + (r + disp) * angle.sin()).clamp(0.0, view_h - 1.0);
            pts.push(ContourPoint::new(x, y));
        }

        let right_steps = 26;
        for i in 1..=right_steps {
            let frac = i as f64 / right_steps as f64;
            let dist = top_span + arc_len + frac * right_span;
            let y = right_start + frac * right_span;
            let x = (w + wave_at(dist)).clamp(1.0, view_w);
            pts.push(ContourPoint::new(x, y));
        }

        pts.push(ContourPoint::new(0.0, view_h));
        pts
    }

    fn sample_bottom_center(&self, w: f64, h: f64, view_w: f64, view_h: f64) -> Vec<ContourPoint> {
        let left_x = ((view_w - w) * 0.5).max(0.0);
        let right_x = (left_x + w).min(view_w);
        let top_y = view_h - h;
        let r = bounded_radius(self.radius.pos, w * 0.5, h);

        let side_span = (h - r).max(0.0);
        let top_span = (w - 2.0 * r).max(0.0);
        let arc_len = r * FRAC_PI_2;
        let total_len = (2.0 * side_span + 2.0 * arc_len + top_span).max(1.0);

        let wave_at = |dist: f64| -> f64 {
            let s = (dist / total_len).clamp(0.0, 1.0);
            let env = (PI * s).sin();
            self.wave_amp * env * (s * 2.2 * PI - self.wave_phase).sin()
                + self.ripple_bias * env * 0.45
        };

        let mut pts = Vec::with_capacity(80);
        pts.push(ContourPoint::new(left_x, view_h));

        let side_steps = 16;
        for i in 1..=side_steps {
            let frac = i as f64 / side_steps as f64;
            let dist = frac * side_span;
            let y = view_h - dist;
            let x = (left_x - wave_at(dist)).clamp(0.0, view_w - 1.0);
            pts.push(ContourPoint::new(x, y));
        }

        let arc_steps = 10;
        let lcx = left_x + r;
        let cy = top_y + r;
        for i in 1..=arc_steps {
            let frac = i as f64 / arc_steps as f64;
            let angle = PI + frac * FRAC_PI_2;
            let dist = side_span + frac * arc_len;
            let disp = wave_at(dist);
            let x = (lcx + (r + disp) * angle.cos()).clamp(0.0, view_w - 1.0);
            let y = (cy + (r + disp) * angle.sin()).clamp(0.0, view_h - 1.0);
            pts.push(ContourPoint::new(x, y));
        }

        let top_steps = 20;
        for i in 1..=top_steps {
            let frac = i as f64 / top_steps as f64;
            let dist = side_span + arc_len + frac * top_span;
            let x = lcx + frac * top_span;
            let y = (top_y - wave_at(dist)).clamp(0.0, view_h - 2.0);
            pts.push(ContourPoint::new(x, y));
        }

        let rcx = right_x - r;
        for i in 1..=arc_steps {
            let frac = i as f64 / arc_steps as f64;
            let angle = -FRAC_PI_2 + frac * FRAC_PI_2;
            let dist = side_span + arc_len + top_span + frac * arc_len;
            let disp = wave_at(dist);
            let x = (rcx + (r + disp) * angle.cos()).clamp(1.0, view_w);
            let y = (cy + (r + disp) * angle.sin()).clamp(0.0, view_h - 1.0);
            pts.push(ContourPoint::new(x, y));
        }

        for i in 1..=side_steps {
            let frac = i as f64 / side_steps as f64;
            let dist = side_span + 2.0 * arc_len + top_span + frac * side_span;
            let y = cy + frac * side_span;
            let x = (right_x + wave_at(dist)).clamp(1.0, view_w);
            pts.push(ContourPoint::new(x, y));
        }

        pts.push(ContourPoint::new(left_x, view_h));
        pts
    }
}

pub fn bounded_radius(radius: f64, width: f64, height: f64) -> f64 {
    let max_radius = (width.min(height) * 0.92).max(1.0);
    radius.clamp(0.0, max_radius)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_is_valid_for_tiny_opening_frames() {
        assert!((bounded_radius(140.0, 1.2, 1.1) - 1.012).abs() < 1e-12);
        assert!((bounded_radius(140.0, 8.0, 6.0) - 5.52).abs() < 1e-12);
    }

    #[test]
    fn off_mode_snaps_open_and_closed_without_extra_ticks() {
        let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
        c.start_open(AnimationMode::Off);
        assert!(!c.tick(16_667, AnimationMode::Off));
        assert_eq!(c.mode(), ContourMode::IdleOpen);
        assert!((c.content_opacity() - 1.0).abs() < 1e-9);

        c.start_close(AnimationMode::Off);
        assert!(!c.tick(33_334, AnimationMode::Off));
        assert_eq!(c.mode(), ContourMode::IdleHidden);
        assert_eq!(c.content_opacity(), 0.0);
    }

    #[test]
    fn reduced_mode_fades_smoothly_without_wave_deformation() {
        let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
        c.start_open(AnimationMode::Reduced);
        assert!(c.tick(0, AnimationMode::Reduced));
        assert!(c.surface_alpha(AnimationMode::Reduced) > 0.0);
        assert!(c.surface_alpha(AnimationMode::Reduced) < 1.0);
        // Advance past 140 ms in small steps
        let mut t = 0;
        let mut running = true;
        for _ in 0..20 {
            t += 16_000;
            running = c.tick(t, AnimationMode::Reduced);
            if !running {
                break;
            }
        }
        assert!(!running);
        assert_eq!(c.mode(), ContourMode::IdleOpen);
        assert!((c.surface_alpha(AnimationMode::Reduced) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn reopening_mid_close_preserves_nonzero_dimensions_and_reverses() {
        let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
        c.start_open(AnimationMode::Off);
        c.start_close(AnimationMode::Full);
        assert!(c.tick(1_000_000, AnimationMode::Full));
        assert!(c.tick(1_050_000, AnimationMode::Full));
        let (w_mid, h_mid) = c.current_size();
        assert!(w_mid > 50.0 && w_mid < 372.0);
        assert!(h_mid > 50.0 && h_mid < 504.0);

        c.start_open(AnimationMode::Full);
        c.tick(1_066_667, AnimationMode::Full);
        let (w_after, h_after) = c.current_size();
        assert!(w_after > 10.0 && h_after > 10.0);
    }

    #[test]
    fn reduced_mode_frame_zero_content_opacity_is_zero_and_wave_is_zero() {
        let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
        c.start_open(AnimationMode::Reduced);
        assert_eq!(c.surface_alpha(AnimationMode::Reduced), 0.0);
        assert_eq!(c.content_opacity(), 0.0);
    }

    #[test]
    fn full_to_reduced_reload_keeps_open_background_visible() {
        let mut c = FluidContour::new(FluidSpec::bottom_left(372.0, 504.0, 24.0));
        c.start_open(AnimationMode::Full);
        let mut t = 0;
        for _ in 0..200 {
            t += 16_000;
            if !c.tick(t, AnimationMode::Full) {
                break;
            }
        }
        assert_eq!(c.mode(), ContourMode::IdleOpen);
        assert!((c.surface_alpha(AnimationMode::Reduced) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn all_four_anchors_weld_cleanly_to_their_screen_edges() {
        for (origin, expected_edge_y) in [
            (AnchorOrigin::BottomLeft, 540.0),
            (AnchorOrigin::BottomCenter, 540.0),
            (AnchorOrigin::BottomRight, 540.0),
            (AnchorOrigin::TopCenter, 0.0),
        ] {
            let mut c = FluidContour::new(FluidSpec {
                origin,
                target_w: 280.0,
                target_h: 120.0,
                corner_radius: 24.0,
            });
            c.start_open(AnimationMode::Off);
            let pts = c.sample_polygon(400.0, 540.0);
            assert!(pts.len() > 16);
            assert!((pts[0].y - expected_edge_y).abs() < 1e-6);
        }
    }
}
