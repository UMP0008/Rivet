use crate::model::{
    IslandState, NotificationPresentation, PrimaryActivity, VANTA_DOT_PHASE_MS,
};
use rivet_core::config::AnimationMode;

const TIME_SCALE: f64 = 0.62;
const NOTIF_CARD_H: f64 = 48.0;
const NOTIF_STACK_GAP: f64 = 8.0;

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
        (self.pos - target).abs() < 0.35 && self.vel.abs() < 1.2
    }
}

#[derive(Clone, Debug)]
struct NotifAnim {
    seq: u64,
    y: Spring,
    w: Spring,
    alpha: f64,
}

#[derive(Clone, Debug)]
pub struct NotifRenderItem {
    pub seq: u64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub alpha: f64,
    pub side_mode: bool,
}

#[derive(Clone, Debug)]
pub struct IslandRenderFrame {
    pub visible: bool,
    pub keep_ticking: bool,
    pub notch_w: f64,
    pub notch_h: f64,
    pub notch_alpha: f64,
    pub shake_x: f64,
    pub side_gap: f64,
    pub charge_fill: f64,
    pub wave_amp: f64,
    pub wave_phase: f64,
    pub eq_phase: f64,
    pub notif_items: Vec<NotifRenderItem>,
}

#[derive(Clone, Debug)]
pub struct IslandPhysics {
    notch_w: Spring,
    notch_h: Spring,
    notch_alpha: f64,
    side_gap: Spring,
    charge_fill: Spring,
    shake_time: Option<f64>,
    wave_phase: f64,
    eq_phase: f64,
    notif_anims: Vec<NotifAnim>,
}

impl Default for IslandPhysics {
    fn default() -> Self {
        Self::new()
    }
}

impl IslandPhysics {
    pub fn new() -> Self {
        Self {
            notch_w: Spring::new(64.0),
            notch_h: Spring::new(0.0),
            notch_alpha: 0.0,
            side_gap: Spring::new(0.0),
            charge_fill: Spring::new(0.0),
            shake_time: None,
            wave_phase: 0.0,
            eq_phase: 0.0,
            notif_anims: Vec::new(),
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
        raw_dt: f64,
        anim: AnimationMode,
    ) -> IslandRenderFrame {
        let raw_dt = raw_dt.clamp(0.001, 0.032);
        let dt = raw_dt * TIME_SCALE;
        let has_main = state.has_main_activity();
        let has_notifs = !state.notifications.is_empty();
        let active = has_main || has_notifs;

        let (target_w, target_h) = target_notch_size(state, now_ms);
        let target_notch_alpha = if active { 1.0 } else { 0.0 };
        let side_mode = has_main && has_notifs;
        let target_side_gap = if side_mode { 10.0 } else { 0.0 };

        let target_charge = match state.transient_primary {
            Some(PrimaryActivity::Charging { percent, .. }) => percent as f64 / 100.0,
            _ => 0.0,
        };
        let is_charging = matches!(state.transient_primary, Some(PrimaryActivity::Charging { .. }));
        let is_media = state.persistent_media.is_some() && state.transient_primary.is_none();

        // Sync per-notification spring entries (newest at index 0 pushes older ones down).
        self.notif_anims
            .retain(|a| state.notifications.iter().any(|n| n.seq == a.seq));
        for (idx, notif) in state.notifications.iter().enumerate() {
            if !self.notif_anims.iter().any(|a| a.seq == notif.seq) {
                let start_y = if idx == 0 { 0.0 } else { 12.0 };
                let start_w = 40.0;
                self.notif_anims.push(NotifAnim {
                    seq: notif.seq,
                    y: Spring::new(start_y),
                    w: Spring::new(start_w),
                    alpha: 0.0,
                });
            }
        }

        if anim == AnimationMode::Off {
            self.notch_w.snap(target_w);
            self.notch_h.snap(target_h);
            self.notch_alpha = target_notch_alpha;
            self.side_gap.snap(target_side_gap);
            self.charge_fill.snap(target_charge);
            self.shake_time = None;
            let notif_items = self.step_notifs(state, now_ms, dt, true, false);
            return IslandRenderFrame {
                visible: active,
                keep_ticking: active,
                notch_w: self.notch_w.pos,
                notch_h: self.notch_h.pos,
                notch_alpha: self.notch_alpha,
                shake_x: 0.0,
                side_gap: self.side_gap.pos,
                charge_fill: self.charge_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                eq_phase: 0.0,
                notif_items,
            };
        }

        if anim == AnimationMode::Reduced {
            self.notch_w.snap(target_w);
            self.notch_h.snap(target_h);
            let step = raw_dt / 0.18;
            self.notch_alpha = move_toward(self.notch_alpha, target_notch_alpha, step);
            self.side_gap.snap(target_side_gap);
            self.charge_fill.snap(target_charge);
            self.shake_time = None;
            let notif_items = self.step_notifs(state, now_ms, raw_dt, false, true);
            let visible = active || self.notch_alpha > 0.01;
            let settling = (self.notch_alpha - target_notch_alpha).abs() > 0.01;
            return IslandRenderFrame {
                visible,
                keep_ticking: active || settling,
                notch_w: self.notch_w.pos,
                notch_h: self.notch_h.pos,
                notch_alpha: self.notch_alpha,
                shake_x: 0.0,
                side_gap: self.side_gap.pos,
                charge_fill: self.charge_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                eq_phase: 0.0,
                notif_items,
            };
        }

        // Measured, fluid spring motion welded to y = 0 top bezel.
        self.notch_w.step(target_w, 150.0, 21.0, dt);
        self.notch_h.step(target_h, 155.0, 21.5, dt);
        self.notch_alpha = move_toward(self.notch_alpha, target_notch_alpha, raw_dt * 4.5);
        self.side_gap.step(target_side_gap, 145.0, 20.5, dt);
        self.charge_fill.step(target_charge, 72.0, 15.0, dt);

        let shake_x = if let Some(t) = self.shake_time {
            let next_t = t + raw_dt;
            if next_t > 0.52 {
                self.shake_time = None;
                0.0
            } else {
                self.shake_time = Some(next_t);
                11.0 * (-5.2 * next_t).exp() * (24.0 * next_t).sin()
            }
        } else {
            0.0
        };

        let wave_amp = if is_charging {
            self.wave_phase += 2.8 * raw_dt;
            4.2
        } else {
            0.0
        };

        if is_media {
            self.eq_phase += 3.8 * raw_dt;
        }

        let notif_items = self.step_notifs(state, now_ms, dt, false, false);

        let settled_hidden = !active && self.notch_h.pos <= 1.2 && self.notch_alpha <= 0.02;
        if settled_hidden {
            self.notch_h.snap(0.0);
            self.notch_alpha = 0.0;
            self.side_gap.snap(0.0);
        }

        let still_animating = !self.notch_w.is_settled(target_w)
            || !self.notch_h.is_settled(target_h)
            || !self.side_gap.is_settled(target_side_gap)
            || self.shake_time.is_some();

        IslandRenderFrame {
            visible: !settled_hidden,
            keep_ticking: active || still_animating,
            notch_w: self.notch_w.pos.max(0.0),
            notch_h: self.notch_h.pos.max(0.0),
            notch_alpha: self.notch_alpha,
            shake_x,
            side_gap: self.side_gap.pos.max(0.0),
            charge_fill: self.charge_fill.pos.clamp(0.0, 1.0),
            wave_amp,
            wave_phase: self.wave_phase,
            eq_phase: self.eq_phase,
            notif_items,
        }
    }

    fn step_notifs(
        &mut self,
        state: &IslandState,
        now_ms: u64,
        dt: f64,
        instant: bool,
        reduced: bool,
    ) -> Vec<NotifRenderItem> {
        let has_main = state.has_main_activity();
        let mut out = Vec::with_capacity(state.notifications.len());

        for (idx, notif) in state.notifications.iter().enumerate() {
            let side_mode = has_main;
            let age = now_ms.saturating_sub(notif.started_at_ms);
            let remaining = notif.expires_at_ms.saturating_sub(now_ms);
            let in_dot_phase = !instant
                && !reduced
                && (age < VANTA_DOT_PHASE_MS || (!state.hovered && remaining < VANTA_DOT_PHASE_MS));

            let target_w = if in_dot_phase {
                44.0
            } else if side_mode {
                232.0
            } else {
                348.0
            };

            // Index 0 sits at the top (inside the notch when standalone, or beside the notch when side_mode).
            // Older notifications (idx >= 1) stack vertically downward, pushed smoothly as new ones arrive.
            let target_y = if side_mode {
                6.0 + idx as f64 * (NOTIF_CARD_H + NOTIF_STACK_GAP)
            } else if idx == 0 {
                0.0
            } else {
                54.0 + (idx - 1) as f64 * (NOTIF_CARD_H + NOTIF_STACK_GAP) + NOTIF_STACK_GAP
            };

            if let Some(anim) = self.notif_anims.iter_mut().find(|a| a.seq == notif.seq) {
                if instant {
                    anim.y.snap(target_y);
                    anim.w.snap(target_w);
                    anim.alpha = 1.0;
                } else if reduced {
                    anim.y.snap(target_y);
                    anim.w.snap(target_w);
                    anim.alpha = move_toward(anim.alpha, 1.0, dt / 0.16);
                } else {
                    anim.y.step(target_y, 145.0, 21.0, dt);
                    anim.w.step(target_w, 150.0, 21.5, dt);
                    anim.alpha = move_toward(anim.alpha, 1.0, dt * 6.0);
                }

                out.push(NotifRenderItem {
                    seq: notif.seq,
                    y: anim.y.pos,
                    w: anim.w.pos.max(0.0),
                    h: NOTIF_CARD_H,
                    alpha: anim.alpha,
                    side_mode,
                });
            }
        }
        out
    }
}

fn target_notch_size(state: &IslandState, now_ms: u64) -> (f64, f64) {
    if let Some(ref primary) = state.transient_primary {
        return match primary {
            PrimaryActivity::WorkspaceSwitch { .. } => (216.0, 44.0),
            PrimaryActivity::Charging { .. } => (340.0, 52.0),
        };
    }
    if state.persistent_media.is_some() {
        return (284.0, 48.0);
    }
    if let Some(top) = state.notifications.first()
        && top.presentation == NotificationPresentation::StandaloneDotToPill
    {
        let age = now_ms.saturating_sub(top.started_at_ms);
        let remaining = top.expires_at_ms.saturating_sub(now_ms);
        if age < VANTA_DOT_PHASE_MS || (!state.hovered && remaining < VANTA_DOT_PHASE_MS) {
            return (54.0, 40.0);
        }
        return (352.0, 52.0);
    }
    (64.0, 0.0)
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
