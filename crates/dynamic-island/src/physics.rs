use crate::model::{IslandState, NotificationPhase};
use rivet_core::config::AnimationMode;
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::osd::OsdKind;

const TIME_SCALE: f64 = 1.0;
pub const DOT_DIAMETER: f64 = 24.0;
pub const NOTIF_CARD_W: f64 = 368.0;
pub const NOTIF_CARD_H: f64 = 68.0;
pub const SPLIT_BUBBLE_W: f64 = 142.0;
pub const SPLIT_BUBBLE_H: f64 = 38.0;
pub const SPLIT_BUBBLE_GAP: f64 = 12.0;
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
        let sub_dt = dt * 0.25;
        for _ in 0..4 {
            let accel = stiffness * (target - self.pos) - damping * self.vel;
            self.vel += accel * sub_dt;
            self.pos += self.vel * sub_dt;
        }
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
    dot_fill: f64,
    hover: f64,
    collapse_start: Option<(f64, f64, f64, f64)>,
    absorb_start_y: Option<f64>,
    last_phase: NotificationPhase,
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
    pub hover: f64,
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
    pub activity_expand: f64,
    pub activity_progress: f64,
    pub split_presence: f64,
    pub secondary_activity_progress: f64,
    pub peek_expand: f64,
    pub ws_presence: f64,
    pub ws_slide: f64,
    pub charge_presence: f64,
    pub osd_presence: f64,
    pub shake_x: f64,
    pub charge_fill: f64,
    pub osd_fill: f64,
    pub wave_amp: f64,
    pub wave_phase: f64,
    pub clock_pulse: f64,
    pub viz_bars: [f64; VIZ_BANDS],
    pub notif_items: Vec<NotifRenderItem>,
}

#[derive(Clone, Debug)]
pub struct IslandPhysics {
    notch_w: Spring,
    notch_h: Spring,
    notch_alpha: f64,
    media_expand: Spring,
    activity_expand: Spring,
    activity_progress: Spring,
    split_presence: Spring,
    secondary_activity_progress: Spring,
    peek_expand: Spring,
    ws_presence: Spring,
    ws_slide: Spring,
    ws_initialized: bool,
    charge_presence: Spring,
    osd_presence: Spring,
    charge_fill: Spring,
    osd_fill: Spring,
    shake_time: Option<f64>,
    wave_phase: f64,
    clock_phase: f64,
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
            activity_expand: Spring::new(0.0),
            activity_progress: Spring::new(0.0),
            split_presence: Spring::new(0.0),
            secondary_activity_progress: Spring::new(0.0),
            peek_expand: Spring::new(0.0),
            ws_presence: Spring::new(0.0),
            ws_slide: Spring::new(1.0),
            ws_initialized: false,
            charge_presence: Spring::new(0.0),
            osd_presence: Spring::new(0.0),
            charge_fill: Spring::new(0.0),
            osd_fill: Spring::new(0.0),
            shake_time: None,
            wave_phase: 0.0,
            clock_phase: 0.0,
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
        let target_media_expand = if state.visible_media().is_some() && state.is_expanded_detail() {
            1.0
        } else {
            0.0
        };
        let target_activity_expand =
            if state.primary_activity().is_some() && state.is_expanded_detail() {
                1.0
            } else {
                0.0
            };
        let target_activity_progress = state
            .primary_activity()
            .and_then(|a| a.progress_ratio())
            .unwrap_or(0.0);
        let target_split = if state.has_split_activities()
            && state.active_question_activity().is_none()
            && state.sudo_prompt.is_none()
            && !state.power_menu_open
        {
            1.0
        } else {
            0.0
        };
        let target_sec_progress = state
            .secondary_activity()
            .and_then(|a| a.progress_ratio())
            .unwrap_or(0.0);
        let target_peek_expand =
            if state.peek_open && state.peek_expanded && !state.has_main_activity() {
                1.0
            } else {
                0.0
            };
        let target_ws = if state.workspace.is_some() { 1.0 } else { 0.0 };
        let target_ws_id = state
            .workspace
            .as_ref()
            .map(|w| w.id)
            .unwrap_or(state.ambient_workspace_id)
            .max(1) as f64;
        if !self.ws_initialized {
            self.ws_slide.snap(target_ws_id);
            self.ws_initialized = true;
        }
        let target_charge_pres = if state.charging.is_some() { 1.0 } else { 0.0 };
        let target_osd_pres = if state.osd.is_some() { 1.0 } else { 0.0 };

        let target_charge = state
            .charging
            .as_ref()
            .map(|c| c.percent as f64 / 100.0)
            .unwrap_or(0.0);
        let target_osd = state
            .osd
            .as_ref()
            .map(|o| {
                if o.muted {
                    0.0
                } else {
                    (o.percent as f64 / 100.0).clamp(0.0, 1.0)
                }
            })
            .unwrap_or(self.osd_fill.pos);
        let is_charging_wave = state
            .charging
            .as_ref()
            .is_some_and(|c| c.plugged && now_ms < c.wave_until_ms);

        let anchor_y = if self.notch_h.pos >= 4.0 {
            self.notch_h.pos
        } else {
            0.0
        };
        let spawn_y = anchor_y - DOT_DIAMETER * 0.55;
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
                    content_scale: Spring::new(0.86),
                    content_alpha: 0.0,
                    surface_alpha: 1.0,
                    dot_fill: 1.0,
                    hover: 0.0,
                    collapse_start: None,
                    absorb_start_y: None,
                    last_phase: NotificationPhase::TearingOff,
                });
            }
        }

        let target_bars = state
            .visible_media()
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
            self.activity_expand.snap(target_activity_expand);
            self.activity_progress.snap(target_activity_progress);
            self.split_presence.snap(target_split);
            self.secondary_activity_progress.snap(target_sec_progress);
            self.peek_expand.snap(target_peek_expand);
            self.ws_presence.snap(target_ws);
            self.ws_slide.snap(target_ws_id);
            self.charge_presence.snap(target_charge_pres);
            self.osd_presence.snap(target_osd_pres);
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
                activity_expand: self.activity_expand.pos,
                activity_progress: self.activity_progress.pos,
                split_presence: self.split_presence.pos,
                secondary_activity_progress: self.secondary_activity_progress.pos,
                peek_expand: self.peek_expand.pos,
                ws_presence: self.ws_presence.pos,
                ws_slide: self.ws_slide.pos,
                charge_presence: self.charge_presence.pos,
                osd_presence: self.osd_presence.pos,
                shake_x: 0.0,
                charge_fill: self.charge_fill.pos,
                osd_fill: self.osd_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                clock_pulse: 1.0,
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
            self.peek_expand.snap(target_peek_expand);
            self.ws_presence.snap(target_ws);
            self.ws_slide.snap(target_ws_id);
            self.charge_presence.snap(target_charge_pres);
            self.osd_presence.snap(target_osd_pres);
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
                activity_expand: self.activity_expand.pos,
                activity_progress: self.activity_progress.pos,
                split_presence: self.split_presence.pos,
                secondary_activity_progress: self.secondary_activity_progress.pos,
                peek_expand: self.peek_expand.pos,
                ws_presence: self.ws_presence.pos,
                ws_slide: self.ws_slide.pos,
                charge_presence: self.charge_presence.pos,
                osd_presence: self.osd_presence.pos,
                shake_x: 0.0,
                charge_fill: self.charge_fill.pos,
                osd_fill: self.osd_fill.pos,
                wave_amp: 0.0,
                wave_phase: 0.0,
                clock_pulse: 1.0,
                viz_bars: self.viz_bars,
                notif_items,
            };
        }

        // Crisp organic notch springs anchored dead-center at y = 0.
        // Closing mirrors opening symmetrically (full opaque black until retracted into bezel).
        self.notch_w.step(target_w, 330.0, 33.5, dt);
        self.notch_h.step(target_h, 340.0, 34.0, dt);
        self.notch_alpha = if active {
            1.0
        } else {
            (self.notch_h.pos / 3.0).clamp(0.0, 1.0)
        };
        self.media_expand.step(target_media_expand, 330.0, 34.0, dt);
        self.activity_expand
            .step(target_activity_expand, 330.0, 34.0, dt);
        self.activity_progress
            .step(target_activity_progress, 180.0, 24.0, dt);
        self.split_presence.step(target_split, 320.0, 31.0, dt);
        self.secondary_activity_progress
            .step(target_sec_progress, 180.0, 24.0, dt);
        self.peek_expand.step(target_peek_expand, 340.0, 31.5, dt);
        self.ws_presence.step(target_ws, 350.0, 34.5, dt);
        self.ws_slide.step(target_ws_id, 380.0, 29.5, dt);
        self.charge_presence
            .step(target_charge_pres, 330.0, 34.0, dt);
        self.osd_presence.step(target_osd_pres, 340.0, 34.5, dt);
        self.charge_fill.step(target_charge, 130.0, 21.0, dt);
        self.osd_fill.step(target_osd, 340.0, 34.5, dt);

        if state.peek_open {
            self.clock_phase =
                (self.clock_phase + raw_dt * std::f64::consts::PI) % (2.0 * std::f64::consts::PI);
        }
        let clock_pulse = if state.peek_open {
            0.52 + 0.48 * self.clock_phase.cos().abs()
        } else {
            1.0
        };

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

        let wave_amp = if is_charging_wave {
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
            || (self.activity_expand.pos - target_activity_expand).abs() > 0.01
            || (self.activity_progress.pos - target_activity_progress).abs() > 0.005
            || (self.split_presence.pos - target_split).abs() > 0.01
            || (self.secondary_activity_progress.pos - target_sec_progress).abs() > 0.005
            || (self.peek_expand.pos - target_peek_expand).abs() > 0.01
            || (self.ws_presence.pos - target_ws).abs() > 0.01
            || (self.ws_slide.pos - target_ws_id).abs() > 0.01
            || (self.charge_presence.pos - target_charge_pres).abs() > 0.01
            || (self.osd_presence.pos - target_osd_pres).abs() > 0.01
            || self.shake_time.is_some();

        let needs_continuous_tick = is_charging_wave
            || state.workspace.is_some()
            || state.osd.is_some()
            || state.timer.is_some()
            || !state.activities.is_empty()
            || state.peek_open
            || !state.notifications.is_empty()
            || state.visible_media().is_some_and(|m| m.playing);

        IslandRenderFrame {
            visible: !settled_hidden,
            keep_ticking: needs_continuous_tick || still_animating,
            notch_w: self.notch_w.pos.max(0.0),
            notch_h: self.notch_h.pos.max(0.0),
            notch_alpha: self.notch_alpha,
            media_expand: self.media_expand.pos.clamp(0.0, 1.0),
            activity_expand: self.activity_expand.pos.clamp(0.0, 1.0),
            activity_progress: self.activity_progress.pos.clamp(0.0, 1.0),
            split_presence: self.split_presence.pos.clamp(0.0, 1.0),
            secondary_activity_progress: self.secondary_activity_progress.pos.clamp(0.0, 1.0),
            peek_expand: self.peek_expand.pos.clamp(0.0, 1.0),
            ws_presence: self.ws_presence.pos.clamp(0.0, 1.0),
            ws_slide: self.ws_slide.pos,
            charge_presence: self.charge_presence.pos.clamp(0.0, 1.0),
            osd_presence: self.osd_presence.pos.clamp(0.0, 1.0),
            shake_x,
            charge_fill: self.charge_fill.pos.clamp(0.0, 1.0),
            osd_fill: self.osd_fill.pos.clamp(0.0, 1.0),
            wave_amp,
            wave_phase: self.wave_phase,
            clock_pulse,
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
        let notch_active = self.notch_h.pos >= 4.0;
        let anchor_y = if notch_active { self.notch_h.pos } else { 0.0 };
        let spawn_y = anchor_y - DOT_DIAMETER * 0.55;
        let first_card_y = if notch_active {
            self.notch_h.pos + 16.0
        } else {
            18.0
        };
        let absorb_y = anchor_y - DOT_DIAMETER * 0.58;
        let mut out = Vec::with_capacity(state.notifications.len());
        let mut cursor_y = first_card_y;

        for notif in &state.notifications {
            let phase = notif.phase(now_ms);
            let u = notif.phase_progress(now_ms);
            let card_h = notif.card_height();
            let stack_y = cursor_y;
            let circle_rest_y = stack_y + (card_h - DOT_DIAMETER) * 0.5;
            if phase != NotificationPhase::AbsorbingIntoNotch {
                cursor_y += card_h + NOTIF_STACK_GAP;
            }

            let target_hover = if state.hovered_card_seq == Some(notif.seq)
                && phase == NotificationPhase::Expanded
            {
                1.0
            } else {
                0.0
            };

            if let Some(anim) = self.notif_anims.iter_mut().find(|a| a.seq == notif.seq) {
                if instant {
                    let (tw, th, tr, ty, tca, tsa, tdf) = match phase {
                        NotificationPhase::TearingOff | NotificationPhase::ExpandResist => (
                            DOT_DIAMETER,
                            DOT_DIAMETER,
                            DOT_DIAMETER * 0.5,
                            circle_rest_y,
                            0.0,
                            1.0,
                            1.0,
                        ),
                        NotificationPhase::Expanded => {
                            (NOTIF_CARD_W, card_h, 18.0, stack_y, 1.0, 1.0, 0.0)
                        }
                        NotificationPhase::CollapsingToDot => (
                            DOT_DIAMETER,
                            DOT_DIAMETER,
                            DOT_DIAMETER * 0.5,
                            circle_rest_y,
                            0.0,
                            1.0,
                            1.0,
                        ),
                        NotificationPhase::AbsorbingIntoNotch => (
                            DOT_DIAMETER,
                            DOT_DIAMETER,
                            DOT_DIAMETER * 0.5,
                            absorb_y,
                            0.0,
                            0.0,
                            1.0,
                        ),
                    };
                    anim.y.snap(ty);
                    anim.w.snap(tw);
                    anim.h.snap(th);
                    anim.radius.snap(tr);
                    anim.content_scale.snap(1.0);
                    anim.content_alpha = tca;
                    anim.surface_alpha = tsa;
                    anim.dot_fill = tdf;
                    anim.hover = target_hover;
                } else if reduced {
                    anim.y.snap(stack_y);
                    anim.w.snap(NOTIF_CARD_W);
                    anim.h.snap(card_h);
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
                    anim.content_alpha = move_toward(anim.content_alpha, a, dt / 0.14);
                    anim.surface_alpha = anim.content_alpha;
                    anim.dot_fill = 0.0;
                    anim.hover = target_hover;
                } else {
                    // Track exact phase transitions for crisp impulses & seamless handoffs.
                    if phase != anim.last_phase {
                        if phase == NotificationPhase::Expanded
                            && anim.last_phase == NotificationPhase::ExpandResist
                        {
                            // Snap-release outward momentum after elastic resistance builds up.
                            anim.w.vel = 780.0;
                            anim.h.vel = 210.0;
                        } else if phase == NotificationPhase::CollapsingToDot {
                            anim.collapse_start =
                                Some((anim.w.pos, anim.h.pos, anim.radius.pos, anim.y.pos));
                        } else if phase == NotificationPhase::AbsorbingIntoNotch {
                            anim.absorb_start_y = Some(anim.y.pos);
                        }
                        anim.last_phase = phase;
                    }

                    match phase {
                        NotificationPhase::TearingOff => {
                            // Viscous pull-down from top bezel or active notch with surface-tension
                            // resistance, followed by a crisp snap-free release.
                            let drop_target_y = (anchor_y + 18.0).min(circle_rest_y);
                            let resist_pull = if u < 0.72 {
                                let t = u / 0.72;
                                0.64 * t.powf(2.25)
                            } else {
                                let t = (u - 0.72) / 0.28;
                                let release = 1.0 - (1.0 - t).powf(2.6);
                                0.64 + 0.36 * release + 0.07 * (t * std::f64::consts::PI).sin()
                            };
                            let py = spawn_y + (drop_target_y - spawn_y) * resist_pull;
                            anim.y.snap(py);
                            // Strictly a perfect circle during tear-off.
                            anim.w.snap(DOT_DIAMETER);
                            anim.h.snap(DOT_DIAMETER);
                            anim.radius.snap(DOT_DIAMETER * 0.5);
                            anim.content_scale.snap(0.84);
                            anim.content_alpha = 0.0;
                            anim.surface_alpha = smoothstep(0.0, 0.14, u);
                            anim.dot_fill = 1.0;
                            anim.hover = 0.0;
                        }
                        NotificationPhase::ExpandResist => {
                            // Brief tactile resistance: the perfect circle swells slightly under
                            // internal tension before snapping open into the notification card.
                            let swell = 1.0 + 0.14 * (u * std::f64::consts::PI * 0.85).sin();
                            let d = DOT_DIAMETER * swell;
                            let target_cy = stack_y + card_h * 0.5;
                            let target_y = target_cy - d * 0.5;
                            anim.y.step(target_y, 260.0, 26.0, dt);
                            anim.w.snap(d);
                            anim.h.snap(d);
                            anim.radius.snap(d * 0.5);
                            anim.content_scale.snap(0.86);
                            anim.content_alpha = 0.0;
                            anim.surface_alpha = 1.0;
                            anim.dot_fill = 1.0;
                            anim.hover = 0.0;
                        }
                        NotificationPhase::Expanded => {
                            // Snappy elastic expansion with crisp organic recoil/overshoot.
                            anim.y.step(stack_y, 380.0, 31.0, dt);
                            anim.w.step(NOTIF_CARD_W, 420.0, 27.0, dt);
                            anim.h.step(card_h, 420.0, 28.0, dt);
                            anim.radius.step(18.0, 420.0, 32.0, dt);
                            anim.content_scale.snap(1.0);

                            let exp_t = ((anim.w.pos - DOT_DIAMETER)
                                / (NOTIF_CARD_W - DOT_DIAMETER).max(1.0))
                            .clamp(0.0, 1.0);
                            anim.dot_fill = (1.0 - smoothstep(0.05, 0.50, exp_t)).clamp(0.0, 1.0);
                            let c_target = if exp_t >= 0.45 { 1.0 } else { 0.0 };
                            anim.content_alpha = exp_lerp(anim.content_alpha, c_target, 20.0, dt);
                            anim.surface_alpha = exp_lerp(anim.surface_alpha, 1.0, 20.0, dt);
                            anim.hover = exp_lerp(anim.hover, target_hover, 18.0, dt);
                        }
                        NotificationPhase::CollapsingToDot => {
                            // Single continuous silky contraction curve directly into a perfect
                            // 24x24 circle (zero spring tail, zero mid-animation hitch).
                            let (sw, sh, sr, sy) = anim.collapse_start.unwrap_or((
                                NOTIF_CARD_W,
                                card_h,
                                18.0,
                                stack_y,
                            ));
                            // Ease-in-out cubic: slight initial resistance, silky glide into sphere.
                            let ease = if u < 0.5 {
                                4.0 * u * u * u
                            } else {
                                1.0 - (-2.0 * u + 2.0).powi(3) * 0.5
                            };
                            let w = sw + (DOT_DIAMETER - sw) * ease;
                            let h = sh + (DOT_DIAMETER - sh) * ease;
                            let r = sr + (DOT_DIAMETER * 0.5 - sr) * ease;
                            let y = sy + (circle_rest_y - sy) * ease;
                            anim.w.snap(w);
                            anim.h.snap(h);
                            anim.radius.snap(r);
                            anim.y.snap(y);
                            anim.content_scale.snap(1.0);

                            let exp_t = ((w - DOT_DIAMETER)
                                / (NOTIF_CARD_W - DOT_DIAMETER).max(1.0))
                            .clamp(0.0, 1.0);
                            anim.dot_fill = (1.0 - smoothstep(0.04, 0.54, exp_t)).clamp(0.0, 1.0);
                            // Text fades out cleanly in the first 35% before card narrows.
                            anim.content_alpha = (1.0 - smoothstep(0.0, 0.35, u)).clamp(0.0, 1.0);
                            anim.surface_alpha = 1.0;
                            anim.hover = exp_lerp(anim.hover, 0.0, 24.0, dt);
                        }
                        NotificationPhase::AbsorbingIntoNotch => {
                            // Perfect circle glides smoothly back up into the active notch or top bezel.
                            let start_y = anim.absorb_start_y.unwrap_or(circle_rest_y);
                            let pull_in = u.powf(1.85);
                            let py = start_y + (absorb_y - start_y) * pull_in;
                            anim.y.snap(py);
                            anim.w.snap(DOT_DIAMETER);
                            anim.h.snap(DOT_DIAMETER);
                            anim.radius.snap(DOT_DIAMETER * 0.5);
                            anim.content_scale.snap(0.84);
                            anim.content_alpha = 0.0;
                            anim.surface_alpha = 1.0 - smoothstep(0.86, 1.0, u);
                            anim.dot_fill = 1.0;
                            anim.hover = 0.0;
                        }
                    }
                }

                out.push(NotifRenderItem {
                    seq: notif.seq,
                    y: anim.y.pos,
                    w: anim.w.pos.max(0.0),
                    h: anim.h.pos.max(0.0),
                    radius: anim.radius.pos.max(2.0),
                    content_scale: anim.content_scale.pos.clamp(0.75, 1.05),
                    content_alpha: anim.content_alpha.clamp(0.0, 1.0),
                    surface_alpha: anim.surface_alpha.clamp(0.0, 1.0),
                    dot_fill: anim.dot_fill.clamp(0.0, 1.0),
                    hover: anim.hover.clamp(0.0, 1.0),
                    phase,
                });
            }
        }
        out
    }
}

pub fn integrated_osd_width(kind: OsdKind) -> f64 {
    match kind {
        OsdKind::Volume | OsdKind::Brightness | OsdKind::KeyboardBacklight => 168.0,
        _ => 122.0,
    }
}

fn target_notch_size(state: &IslandState) -> (f64, f64) {
    if let Some(ref sudo) = state.sudo_prompt {
        let h = if sudo.busy || sudo.error.is_some() {
            116.0
        } else {
            98.0
        };
        return (368.0, h);
    }
    if state.power_menu_open {
        return (412.0, 86.0);
    }

    let dots = state.collected_notifications.len();
    let dots_w = if dots > 0 {
        14.0 + dots as f64 * 14.0
    } else {
        0.0
    };

    let slots = state.active_slot_count();

    // Top-priority interactive Live Activity question prompt (above timers, progress & media).
    if state.active_question_activity().is_some() {
        return (356.0, 96.0);
    }

    // Split-bubble Live Activities mode (2+ activities): priority over media.
    // Primary activity owns the main notch; secondary activity floats in its detached bubble.
    if state.has_split_activities()
        && let Some(act) = state.primary_activity()
    {
        if state.is_expanded_detail() {
            let has_detail = !act.detail.is_empty();
            let h = if has_detail { 96.0 } else { 78.0 };
            return (368.0, h);
        }
        return (248.0 + dots_w, 44.0);
    }

    // Multi-slot integrated mode: compose ALL active triggers seamlessly inside one unified notch!
    if slots >= 2 {
        let mut total_w = 0.0;
        if state.workspace.is_some() {
            total_w += 46.0;
        }
        if state.visible_media().is_some() {
            total_w += 252.0;
        }
        if state.charging.is_some() {
            total_w += 108.0;
        }
        if let Some(ref osd) = state.osd {
            total_w += integrated_osd_width(osd.kind);
        }
        if state.recording.is_some() {
            total_w += 148.0;
        }
        if state.timer.is_some() {
            total_w += 136.0;
        }
        if !state.activities.is_empty() {
            total_w += 168.0;
        }
        total_w += dots_w;

        if let Some(media) = state.visible_media()
            && state.is_expanded_detail()
        {
            let has_lyrics = media.lyrics.as_ref().is_some_and(|l| !l.is_empty());
            let h = if has_lyrics { 184.0 } else { 134.0 };
            return (total_w.clamp(428.0, 648.0), h);
        }
        return (total_w.min(648.0), 48.0);
    }

    // Single-slot standalone modes
    if state.recording.is_some() {
        return (236.0 + dots_w, 46.0);
    }

    if state.timer.is_some() {
        return (248.0 + dots_w, 46.0);
    }

    if let Some(act) = state.primary_activity() {
        if state.is_expanded_detail() {
            let has_detail = !act.detail.is_empty();
            let h = if has_detail { 96.0 } else { 78.0 };
            return (368.0, h);
        }
        return (268.0 + dots_w, 44.0);
    }

    if let Some(media) = state.visible_media() {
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

    if state.charging.is_some() {
        return if state.is_expanded_detail() {
            (364.0, 60.0)
        } else {
            (340.0, 52.0)
        };
    }

    if let Some(ref osd) = state.osd {
        return match osd.kind {
            OsdKind::Volume | OsdKind::Brightness | OsdKind::KeyboardBacklight => {
                (268.0 + dots_w, 46.0)
            }
            _ => (216.0 + dots_w, 44.0),
        };
    }

    if state.workspace.is_some() {
        return if state.is_expanded_detail() {
            (182.0 + dots_w, 36.0)
        } else {
            (148.0 + dots_w, 34.0)
        };
    }

    if state.peek_open {
        if state.peek_expanded {
            return (440.0, 326.0);
        }
        return ((384.0 + dots_w).min(488.0), 66.0);
    }

    if dots > 0 {
        if state.is_expanded_detail() {
            return ((218.0 + dots_w).min(340.0), 42.0);
        }
        return (68.0 + dots_w, 28.0);
    }

    (96.0, 0.0)
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn exp_lerp(current: f64, target: f64, rate: f64, dt: f64) -> f64 {
    let t = 1.0 - (-rate * dt).exp();
    let next = current + (target - current) * t;
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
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
    use rivet_services::osd::OsdEvent;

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
    fn integrating_osd_into_media_widens_notch_seamlessly() {
        let mut state = IslandState::default();
        state.set_media_simple("Softly".into(), "Karan Aujla".into(), 0);
        let (media_w, _) = target_notch_size(&state);

        state.on_osd(
            OsdEvent {
                kind: OsdKind::Brightness,
                percent: 60,
                muted: false,
                label: "60%".into(),
            },
            100,
        );
        let (integrated_w, _) = target_notch_size(&state);
        assert!(integrated_w > media_w + 80.0);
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

    #[test]
    fn live_activity_expands_on_hover() {
        let mut state = IslandState::default();
        state
            .start_activity(
                Some("build".into()),
                "Building".into(),
                Some("Compiling crates".into()),
                Some(40),
                None,
                1_000,
            )
            .unwrap();
        let (cw, ch) = target_notch_size(&state);
        state.hovered = true;
        let (ew, eh) = target_notch_size(&state);
        assert!(ew > cw && eh > ch + 30.0);
    }

    #[test]
    fn split_bubble_springs_open_for_two_activities_and_collapses_for_one() {
        let mut state = IslandState::default();
        state
            .start_activity(
                Some("a".into()),
                "Build".into(),
                None,
                Some(25),
                None,
                1_000,
            )
            .unwrap();
        state
            .start_activity(
                Some("b".into()),
                "Tests".into(),
                None,
                Some(75),
                None,
                2_000,
            )
            .unwrap();

        let mut phys = IslandPhysics::new();
        let mut frame = phys.step(&state, 2_016, 1.0 / 60.0, AnimationMode::Full);
        for step in 1..40 {
            frame = phys.step(&state, 2_016 + step * 16, 1.0 / 60.0, AnimationMode::Full);
        }
        assert!(frame.split_presence > 0.9);
        assert!(frame.secondary_activity_progress > 0.15);

        // Remove second activity -> split bubble collapses back to 0.
        state.activities.retain(|a| a.id == "b");
        for step in 0..45 {
            frame = phys.step(&state, 3_000 + step * 16, 1.0 / 60.0, AnimationMode::Full);
        }
        assert!(frame.split_presence < 0.05);
    }
}
