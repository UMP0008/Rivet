use crate::model::{
    IslandState, NotificationPresentation, PrimaryActivity, VANTA_DOT_PHASE_MS,
};
use rivet_core::config::AnimationMode;

pub const RESTING_Y: f64 = 10.0;
pub const HIDDEN_Y: f64 = -64.0;

#[derive(Clone, Copy, Debug)]
struct Spring {
    pos: f64,
    vel: f64,
}

impl Spring {
    fn new(pos: f64) -> Self {
        Self { pos, vel: 0.0 }
    }

    fn snap(&mut self, target: f64) {
        self.pos = target;
        self.vel = 0.0;
    }

    fn step(&mut self, target: f64, stiffness: f64, damping: f64, dt: f64) {
        let accel = stiffness * (target - self.pos) - damping * self.vel;
        self.vel += accel * dt;
        self.pos += self.vel * dt;
    }

    fn is_settled(&self, target: f64) -> bool {
        (self.pos - target).abs() < 0.35 && self.vel.abs() < 1.5
    }
}

#[derive(Clone, Copy, Debug)]
pub struct IslandRenderFrame {
    pub visible: bool,
    pub keep_ticking: bool,
    pub main_w: f64,
    pub main_h: f64,
    pub main_y: f64,
    pub main_alpha: f64,
    pub shake_x: f64,
    pub side_w: f64,
    pub side_h: f64,
    pub side_gap: f64,
    pub side_alpha: f64,
    pub charge_fill: f64,
    pub wave_amp: f64,
    pub wave_phase: f64,
    pub eq_phase: f64,
}

#[derive(Clone, Debug)]
pub struct IslandPhysics {
    main_w: Spring,
    main_h: Spring,
    main_y: Spring,
    main_alpha: f64,
    side_w: Spring,
    side_h: Spring,
    side_gap: Spring,
    side_alpha: f64,
    charge_fill: Spring,
    shake_time: Option<f64>,
    wave_phase: f64,
    eq_phase: f64,
}

impl Default for IslandPhysics {
    fn default() -> Self {
        Self::new()
    }
}

impl IslandPhysics {
    pub fn new() -> Self {
        Self {
            main_w: Spring::new(38.0),
            main_h: Spring::new(38.0),
            main_y: Spring::new(HIDDEN_Y),
            main_alpha: 0.0,
            side_w: Spring::new(0.0),
            side_h: Spring::new(40.0),
            side_gap: Spring::new(0.0),
            side_alpha: 0.0,
            charge_fill: Spring::new(0.0),
            shake_time: None,
            wave_phase: 0.0,
            eq_phase: 0.0,
        }
    }

    pub fn trigger_charge_shake(&mut self) {
        self.shake_time = Some(0.0);
        self.charge_fill = Spring::new(0.0);
    }

    pub fn step(
        &mut self,
        state: &IslandState,
        now_ms: u64,
        dt: f64,
        anim: AnimationMode,
    ) -> IslandRenderFrame {
        let dt = dt.clamp(0.001, 0.032);
        let active = state.is_active();

        // Compute target dimensions for main capsule and side Vanta compartment.
        let (target_w, target_h) = target_main_size(state, now_ms);
        let (target_side_w, target_side_h, target_side_gap, side_active) =
            target_side_size(state, now_ms);
        let target_charge = match state.transient_primary {
            Some(PrimaryActivity::Charging { percent, .. }) => percent as f64 / 100.0,
            _ => 0.0,
        };
        let is_charging = matches!(state.transient_primary, Some(PrimaryActivity::Charging { .. }));
        let is_media = state.persistent_media.is_some() && state.transient_primary.is_none();

        let target_y = if active { RESTING_Y } else { HIDDEN_Y };
        let target_alpha = if active { 1.0 } else { 0.0 };
        let target_side_alpha = if side_active { 1.0 } else { 0.0 };

        if anim == AnimationMode::Off {
            self.main_w.snap(target_w);
            self.main_h.snap(target_h);
            self.main_y.snap(target_y);
            self.main_alpha = target_alpha;
            self.side_w.snap(target_side_w);
            self.side_h.snap(target_side_h);
            self.side_gap.snap(target_side_gap);
            self.side_alpha = target_side_alpha;
            self.charge_fill.snap(target_charge);
            self.shake_time = None;
            return IslandRenderFrame {
                visible: active,
                keep_ticking: active && (is_charging || is_media || state.side_notification.is_some() || state.transient_primary.is_some()),
                main_w: self.main_w.pos,
                main_h: self.main_h.pos,
                main_y: self.main_y.pos,
                main_alpha: self.main_alpha,
                shake_x: 0.0,
                side_w: self.side_w.pos,
                side_h: self.side_h.pos,
                side_gap: self.side_gap.pos,
                side_alpha: self.side_alpha,
                charge_fill: self.charge_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                eq_phase: 0.0,
            };
        }

        if anim == AnimationMode::Reduced {
            self.main_w.snap(target_w);
            self.main_h.snap(target_h);
            self.main_y.snap(RESTING_Y);
            let step = dt / 0.14;
            self.main_alpha = move_toward(self.main_alpha, target_alpha, step);
            self.side_w.snap(target_side_w);
            self.side_h.snap(target_side_h);
            self.side_gap.snap(target_side_gap);
            self.side_alpha = move_toward(self.side_alpha, target_side_alpha, step);
            self.charge_fill.snap(target_charge);
            self.shake_time = None;
            let visible = active || self.main_alpha > 0.01;
            let settling = (self.main_alpha - target_alpha).abs() > 0.01
                || (self.side_alpha - target_side_alpha).abs() > 0.01;
            return IslandRenderFrame {
                visible,
                keep_ticking: active || settling,
                main_w: self.main_w.pos,
                main_h: self.main_h.pos,
                main_y: self.main_y.pos,
                main_alpha: self.main_alpha,
                shake_x: 0.0,
                side_w: self.side_w.pos,
                side_h: self.side_h.pos,
                side_gap: self.side_gap.pos,
                side_alpha: self.side_alpha,
                charge_fill: self.charge_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                eq_phase: 0.0,
            };
        }

        // Full physics mode: smooth damped springs + horizontal charger shake + liquid wave.
        self.main_w.step(target_w, 260.0, 25.0, dt);
        self.main_h.step(target_h, 260.0, 25.0, dt);
        self.main_y.step(target_y, 280.0, 26.0, dt);
        self.main_alpha = move_toward(self.main_alpha, target_alpha, dt * 8.0);

        self.side_w.step(target_side_w, 250.0, 24.0, dt);
        self.side_h.step(target_side_h, 250.0, 24.0, dt);
        self.side_gap.step(target_side_gap, 240.0, 24.0, dt);
        self.side_alpha = move_toward(self.side_alpha, target_side_alpha, dt * 7.5);

        self.charge_fill.step(target_charge, 110.0, 18.0, dt);

        let shake_x = if let Some(t) = self.shake_time {
            let next_t = t + dt;
            if next_t > 0.36 {
                self.shake_time = None;
                0.0
            } else {
                self.shake_time = Some(next_t);
                13.0 * (-7.5 * next_t).exp() * (36.0 * next_t).sin()
            }
        } else {
            0.0
        };

        let wave_amp = if is_charging {
            self.wave_phase += 4.2 * dt;
            4.5
        } else {
            0.0
        };

        if is_media {
            self.eq_phase += 5.5 * dt;
        }

        let settled_hidden = !active && self.main_y.pos <= HIDDEN_Y + 8.0 && self.main_alpha <= 0.02;
        if settled_hidden {
            self.main_y.snap(HIDDEN_Y);
            self.main_alpha = 0.0;
            self.side_w.snap(0.0);
            self.side_gap.snap(0.0);
            self.side_alpha = 0.0;
        }

        let still_animating = !self.main_w.is_settled(target_w)
            || !self.main_h.is_settled(target_h)
            || !self.main_y.is_settled(target_y)
            || !self.side_w.is_settled(target_side_w)
            || !self.side_gap.is_settled(target_side_gap)
            || self.shake_time.is_some();

        IslandRenderFrame {
            visible: !settled_hidden,
            keep_ticking: active || still_animating,
            main_w: self.main_w.pos.max(0.0),
            main_h: self.main_h.pos.max(0.0),
            main_y: self.main_y.pos,
            main_alpha: self.main_alpha,
            shake_x,
            side_w: self.side_w.pos.max(0.0),
            side_h: self.side_h.pos.max(0.0),
            side_gap: self.side_gap.pos.max(0.0),
            side_alpha: self.side_alpha,
            charge_fill: self.charge_fill.pos.clamp(0.0, 1.0),
            wave_amp,
            wave_phase: self.wave_phase,
            eq_phase: self.eq_phase,
        }
    }
}

fn target_main_size(state: &IslandState, now_ms: u64) -> (f64, f64) {
    if let Some(ref primary) = state.transient_primary {
        return match primary {
            PrimaryActivity::WorkspaceSwitch { .. } => (212.0, 44.0),
            PrimaryActivity::Charging { .. } => (336.0, 52.0),
        };
    }
    if state.persistent_media.is_some() {
        return (280.0, 46.0);
    }
    if let Some(ref notif) = state.side_notification
        && notif.presentation == NotificationPresentation::StandaloneDotToPill
    {
        let age = now_ms.saturating_sub(notif.started_at_ms);
        let remaining = notif.expires_at_ms.saturating_sub(now_ms);
        if age < VANTA_DOT_PHASE_MS || (!state.hovered && remaining < VANTA_DOT_PHASE_MS) {
            return (38.0, 38.0);
        }
        return (344.0, 50.0);
    }
    (38.0, 38.0)
}

fn target_side_size(state: &IslandState, now_ms: u64) -> (f64, f64, f64, bool) {
    if let Some(ref notif) = state.side_notification
        && notif.presentation == NotificationPresentation::SideEmergence
    {
        let age = now_ms.saturating_sub(notif.started_at_ms);
        let remaining = notif.expires_at_ms.saturating_sub(now_ms);
        if age < VANTA_DOT_PHASE_MS || (!state.hovered && remaining < VANTA_DOT_PHASE_MS) {
            return (42.0, 42.0, 10.0, true);
        }
        return (224.0, 46.0, 10.0, true);
    }
    (0.0, 40.0, 0.0, false)
}

fn move_toward(current: f64, target: f64, max_delta: f64) -> f64 {
    if (target - current).abs() <= max_delta {
        target
    } else if target > current {
        current + max_delta
    } else {
        current - max_delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::IslandState;
    use rivet_core::config::AnimationMode;

    #[test]
    fn charging_shake_runs_in_full_mode_and_is_zero_in_reduced_and_off() {
        let mut state = IslandState::default();
        state.on_charging(65, true, 1_000);

        let mut full = IslandPhysics::new();
        full.trigger_charge_shake();
        let frame_full = full.step(&state, 1_040, 0.04, AnimationMode::Full);
        assert!(frame_full.shake_x.abs() > 0.5);

        let mut reduced = IslandPhysics::new();
        reduced.trigger_charge_shake();
        let frame_reduced = reduced.step(&state, 1_040, 0.04, AnimationMode::Reduced);
        assert_eq!(frame_reduced.shake_x, 0.0);
        assert_eq!(frame_reduced.wave_amp, 0.0);

        let mut off = IslandPhysics::new();
        off.trigger_charge_shake();
        let frame_off = off.step(&state, 1_040, 0.04, AnimationMode::Off);
        assert_eq!(frame_off.shake_x, 0.0);
    }

    #[test]
    fn idle_island_settles_to_zero_cpu() {
        let state = IslandState::default();
        let mut phys = IslandPhysics::new();
        let frame = phys.step(&state, 0, 1.0 / 60.0, AnimationMode::Off);
        assert!(!frame.visible);
        assert!(!frame.keep_ticking);
    }
}
