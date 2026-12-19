use crate::model::{IslandState, NotificationPhase, PrimaryActivity};
use rivet_core::config::AnimationMode;
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::osd::OsdKind;

const TIME_SCALE: f64 = 0.65;
/// Sleek, smaller app-colored droplet tearing off from bottom-middle of notch.
pub const DOT_DIAMETER: f64 = 24.0;
pub const NOTIF_CARD_W: f64 = 356.0;
pub const NOTIF_CARD_H: f64 = 58.0;
const NOTIF_STACK_GAP: f64 = 10.0;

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
    h: Spring,
    radius: Spring,
    content_scale: Spring,
    content_alpha: f64,
    surface_alpha: f64,
    /// `1.0` = pure app-icon-colored circular droplet, `0.0` = AMOLED black notification card.
    dot_fill: f64,
}

#[derive(Clone, Debug)]
pub struct NotifRenderItem {
    pub seq: u64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub radius: f64,
    pub content_scale: f64,
    pub content_alpha: f64,
    pub surface_alpha: f64,
    pub dot_fill: f64,
    pub phase: NotificationPhase,
}

#[derive(Clone, Debug)]
pub struct IslandRenderFrame {
    pub visible: bool,
    pub keep_ticking: bool,
    pub notch_w: f64,
    pub notch_h: f64,
    pub notch_alpha: f64,
    pub media_expand: f64,
    pub shake_x: f64,
    pub charge_fill: f64,
    pub osd_fill: f64,
    pub wave_amp: f64,
    pub wave_phase: f64,
    pub viz_bars: [f64; VIZ_BANDS],
    pub notif_items: Vec<NotifRenderItem>,
}

#[derive(Clone, Debug)]
pub struct IslandPhysics {
    notch_w: Spring,
    notch_h: Spring,
    notch_alpha: f64,
    media_expand: Spring,
    charge_fill: Spring,
    osd_fill: Spring,
    shake_time: Option<f64>,
    wave_phase: f64,
    viz_bars: [f64; VIZ_BANDS],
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
            notch_w: Spring::new(96.0),
            notch_h: Spring::new(0.0),
            notch_alpha: 0.0,
            media_expand: Spring::new(0.0),
            charge_fill: Spring::new(0.0),
            osd_fill: Spring::new(0.0),
            shake_time: None,
            wave_phase: 0.0,
            viz_bars: [0.0; VIZ_BANDS],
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
        let active = state.is_active();

        let (target_w, target_h) = target_notch_size(state);
        let target_notch_alpha = if active { 1.0 } else { 0.0 };
        let is_media_primary =
            state.persistent_media.is_some() && state.transient_primary.is_none();
        let target_media_expand = if is_media_primary && state.is_expanded_detail() {
            1.0
        } else {
            0.0
        };

        let target_charge = match state.transient_primary {
            Some(PrimaryActivity::Charging { percent, .. }) => percent as f64 / 100.0,
            _ => 0.0,
        };
        let target_osd = match state.transient_primary {
            Some(PrimaryActivity::Osd { percent, muted, .. }) => {
                if muted {
                    0.0
                } else {
                    (percent as f64 / 100.0).clamp(0.0, 1.0)
                }
            }
            _ => self.osd_fill.pos,
        };
        let is_charging = matches!(state.transient_primary, Some(PrimaryActivity::Charging { .. }));

        // Spawn every new notification tucked into the bottom-middle of the notch.
        let spawn_y = (self.notch_h.pos - DOT_DIAMETER * 0.72).max(-12.0);
        self.notif_anims
            .retain(|a| state.notifications.iter().any(|n| n.seq == a.seq));
        for notif in &state.notifications {
            if !self.notif_anims.iter().any(|a| a.seq == notif.seq) {
                self.notif_anims.push(NotifAnim {
                    seq: notif.seq,
                    y: Spring::new(spawn_y),
                    w: Spring::new(DOT_DIAMETER),
                    h: Spring::new(DOT_DIAMETER),
                    radius: Spring::new(DOT_DIAMETER * 0.5),
                    content_scale: Spring::new(0.82),
                    content_alpha: 0.0,
                    surface_alpha: 1.0,
                    dot_fill: 1.0,
                });
            }
        }

        // Smooth real PipeWire audio visualizer bars at 60 fps.
        let target_bars = state
            .persistent_media
            .as_ref()
            .filter(|m| m.playing)
            .map(|m| m.viz_bars)
            .unwrap_or([0.0; VIZ_BANDS]);
        for i in 0..VIZ_BANDS {
            let rate = if target_bars[i] > self.viz_bars[i] {
                22.0
            } else {
                10.0
            };
            self.viz_bars[i] += (target_bars[i] - self.viz_bars[i]) * (raw_dt * rate).min(1.0);
        }

        if anim == AnimationMode::Off {
            self.notch_w.snap(target_w);
            self.notch_h.snap(target_h);
            self.notch_alpha = target_notch_alpha;
            self.media_expand.snap(target_media_expand);
            self.charge_fill.snap(target_charge);
            self.osd_fill.snap(target_osd);
            self.shake_time = None;
            let notif_items = self.step_notifs(state, now_ms, dt, true, false);
            return IslandRenderFrame {
                visible: active,
                keep_ticking: active,
                notch_w: self.notch_w.pos,
                notch_h: self.notch_h.pos,
                notch_alpha: self.notch_alpha,
                media_expand: self.media_expand.pos,
                shake_x: 0.0,
                charge_fill: self.charge_fill.pos,
                osd_fill: self.osd_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                viz_bars: target_bars,
                notif_items,
            };
        }

        if anim == AnimationMode::Reduced {
            self.notch_w.snap(target_w);
            self.notch_h.snap(target_h);
            let step = raw_dt / 0.18;
            self.notch_alpha = move_toward(self.notch_alpha, target_notch_alpha, step);
            self.media_expand.snap(target_media_expand);
            self.charge_fill.snap(target_charge);
            self.osd_fill.snap(target_osd);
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
                media_expand: self.media_expand.pos,
                shake_x: 0.0,
                charge_fill: self.charge_fill.pos,
                osd_fill: self.osd_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                viz_bars: self.viz_bars,
                notif_items,
            };
        }

        // Smooth, critically-damped organic notch spring anchored dead-center at y = 0.
        // Closing mirrors opening: keep full opaque AMOLED black until the notch physically
        // retracts all the way into the top bezel (y = 0).
        self.notch_w.step(target_w, 165.0, 22.5, dt);
        self.notch_h.step(target_h, 170.0, 23.0, dt);
        self.notch_alpha = if active {
            1.0
        } else {
            (self.notch_h.pos / 3.0).clamp(0.0, 1.0)
        };
        self.media_expand.step(target_media_expand, 180.0, 24.0, dt);
        self.charge_fill.step(target_charge, 72.0, 15.0, dt);
        self.osd_fill.step(target_osd, 210.0, 24.0, dt);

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

        let notif_items = self.step_notifs(state, now_ms, dt, false, false);

        let settled_hidden = !active && self.notch_h.pos <= 1.2 && self.notch_alpha <= 0.02;
        if settled_hidden {
            self.notch_h.snap(0.0);
            self.notch_alpha = 0.0;
        }

        let still_animating = !self.notch_w.is_settled(target_w)
            || !self.notch_h.is_settled(target_h)
            || (self.media_expand.pos - target_media_expand).abs() > 0.01
            || self.shake_time.is_some();

        // Only keep ticking when actively animating, charging, notifications running, or music playing.
        let needs_continuous_tick = is_charging
            || !state.notifications.is_empty()
            || state.transient_primary.is_some()
            || state.persistent_media.as_ref().is_some_and(|m| m.playing);

        IslandRenderFrame {
            visible: !settled_hidden,
            keep_ticking: needs_continuous_tick || still_animating,
            notch_w: self.notch_w.pos.max(0.0),
            notch_h: self.notch_h.pos.max(0.0),
            notch_alpha: self.notch_alpha,
            media_expand: self.media_expand.pos.clamp(0.0, 1.0),
            shake_x,
            charge_fill: self.charge_fill.pos.clamp(0.0, 1.0),
            osd_fill: self.osd_fill.pos.clamp(0.0, 1.0),
            wave_amp,
            wave_phase: self.wave_phase,
            viz_bars: self.viz_bars,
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
        let notch_bottom = self.notch_h.pos.max(12.0);
        let first_card_y = notch_bottom + 14.0;
        let absorb_y = (notch_bottom - DOT_DIAMETER * 0.78).max(-14.0);
        let mut out = Vec::with_capacity(state.notifications.len());

        for (idx, notif) in state.notifications.iter().enumerate() {
            let phase = notif.phase(now_ms);
            let stack_y = first_card_y + idx as f64 * (NOTIF_CARD_H + NOTIF_STACK_GAP);

            let (
                target_w,
                target_h,
                target_r,
                target_y,
                target_scale,
                target_c_alpha,
                target_s_alpha,
                target_dot_fill,
            ) = match phase {
                NotificationPhase::TearingOff => (
                    DOT_DIAMETER,
                    DOT_DIAMETER,
                    DOT_DIAMETER * 0.5,
                    notch_bottom + 9.0,
                    0.82,
                    0.0,
                    1.0,
                    1.0,
                ),
                NotificationPhase::Expanded => (
                    NOTIF_CARD_W,
                    NOTIF_CARD_H,
                    18.0,
                    stack_y,
                    1.0,
                    1.0,
                    1.0,
                    0.0,
                ),
                NotificationPhase::CollapsingToDot => (
                    DOT_DIAMETER,
                    DOT_DIAMETER,
                    DOT_DIAMETER * 0.5,
                    stack_y,
                    0.82,
                    0.0,
                    1.0,
                    1.0,
                ),
                NotificationPhase::AbsorbingIntoNotch => (
                    DOT_DIAMETER,
                    DOT_DIAMETER,
                    DOT_DIAMETER * 0.5,
                    absorb_y,
                    0.82,
                    0.0,
                    1.0,
                    1.0,
                ),
            };

            if let Some(anim) = self.notif_anims.iter_mut().find(|a| a.seq == notif.seq) {
                if instant {
                    anim.y.snap(target_y);
                    anim.w.snap(target_w);
                    anim.h.snap(target_h);
                    anim.radius.snap(target_r);
                    anim.content_scale.snap(target_scale);
                    anim.content_alpha = target_c_alpha;
                    anim.surface_alpha = target_s_alpha;
                    anim.dot_fill = target_dot_fill;
                } else if reduced {
                    anim.y.snap(stack_y);
                    anim.w.snap(NOTIF_CARD_W);
                    anim.h.snap(NOTIF_CARD_H);
                    anim.radius.snap(18.0);
                    anim.content_scale.snap(1.0);
                    let a = if matches!(
                        phase,
                        NotificationPhase::CollapsingToDot | NotificationPhase::AbsorbingIntoNotch
                    ) {
                        0.0
                    } else {
                        1.0
                    };
                    anim.content_alpha = move_toward(anim.content_alpha, a, dt / 0.16);
                    anim.surface_alpha = anim.content_alpha;
                    anim.dot_fill = 0.0;
                } else {
                    anim.y.step(target_y, 175.0, 24.0, dt);
                    anim.w.step(target_w, 200.0, 25.5, dt);
                    anim.h.step(target_h, 200.0, 25.5, dt);
                    anim.radius.step(target_r, 190.0, 25.0, dt);
                    anim.content_scale.step(target_scale, 205.0, 25.5, dt);
                    let fade_rate = if target_c_alpha > anim.content_alpha {
                        7.2
                    } else {
                        10.5
                    };
                    anim.content_alpha =
                        move_toward(anim.content_alpha, target_c_alpha, dt * fade_rate);
                    anim.surface_alpha =
                        move_toward(anim.surface_alpha, target_s_alpha, dt * 6.0);
                    anim.dot_fill = move_toward(anim.dot_fill, target_dot_fill, dt * 6.8);
                }

                out.push(NotifRenderItem {
                    seq: notif.seq,
                    y: anim.y.pos,
                    w: anim.w.pos.max(0.0),
                    h: anim.h.pos.max(0.0),
                    radius: anim.radius.pos.max(2.0),
                    content_scale: anim.content_scale.pos.clamp(0.70, 1.05),
                    content_alpha: anim.content_alpha.clamp(0.0, 1.0),
                    surface_alpha: anim.surface_alpha.clamp(0.0, 1.0),
                    dot_fill: anim.dot_fill.clamp(0.0, 1.0),
                    phase,
                });
            }
        }
        out
    }
}

fn target_notch_size(state: &IslandState) -> (f64, f64) {
    let dots = state.collected_notifications.len();
    let dots_w = if dots > 0 {
        12.0 + dots as f64 * 14.0
    } else {
        0.0
    };

    if let Some(ref primary) = state.transient_primary {
        return match primary {
            PrimaryActivity::WorkspaceSwitch { .. } => {
                if state.is_expanded_detail() {
                    (256.0 + dots_w, 50.0)
                } else {
                    (220.0 + dots_w, 44.0)
                }
            }
            PrimaryActivity::Charging { .. } => {
                if state.is_expanded_detail() {
                    (364.0, 60.0)
                } else {
                    (340.0, 52.0)
                }
            }
            PrimaryActivity::Osd { kind, .. } => match kind {
                OsdKind::Volume | OsdKind::Brightness | OsdKind::KeyboardBacklight => {
                    (268.0 + dots_w, 46.0)
                }
                OsdKind::MicMute
                | OsdKind::CapsLock
                | OsdKind::NumLock
                | OsdKind::FnLock
                | OsdKind::MediaPlay
                | OsdKind::MediaPause
                | OsdKind::MediaNext
                | OsdKind::MediaPrev
                | OsdKind::MediaForward
                | OsdKind::MediaRewind => (216.0 + dots_w, 44.0),
            },
        };
    }

    if let Some(ref media) = state.persistent_media {
        if state.is_expanded_detail() {
            let has_lyrics = media.lyrics.as_ref().is_some_and(|l| !l.is_empty());
            return if has_lyrics {
                (428.0, 184.0)
            } else {
                (416.0, 134.0)
            };
        }
        return (306.0 + dots_w, 46.0);
    }

    if dots > 0 {
        if state.is_expanded_detail() {
            return ((218.0 + dots_w).min(340.0), 42.0);
        }
        return (68.0 + dots_w, 28.0);
    }

    if !state.notifications.is_empty() {
        return (104.0, 16.0);
    }

    (96.0, 0.0)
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
    fn media_hover_expands_notch_height_for_controls_and_lyrics() {
        let mut state = IslandState::default();
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
        let (cw, ch) = target_notch_size(&state);
        state.hovered = true;
        let (ew, eh) = target_notch_size(&state);
        assert!(ew > cw && eh > ch + 70.0);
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
