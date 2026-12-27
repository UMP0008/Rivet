use crate::model::DockModel;
use rivet_core::config::AnimationMode;
use std::collections::HashMap;

const TIME_SCALE: f64 = 0.85;
pub const ACTIVE_ICON_SIZE: f64 = 44.0;
pub const FLANK_ICON_SIZE: f64 = 32.0;
pub const ICON_GAP: f64 = 12.0;
pub const ADD_BTN_SIZE: f64 = 26.0;
pub const ADD_BTN_GAP: f64 = 14.0;
pub const DOCK_H_OPEN: f64 = 62.0;
pub const DOCK_PAD_X: f64 = 20.0;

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
struct IconAnim {
    cx: Spring,
    size: Spring,
}

#[derive(Clone, Debug)]
pub struct DockIconFrame {
    pub class_key: String,
    pub cx: f64,
    pub size: f64,
    pub is_active: bool,
}

#[derive(Clone, Debug)]
pub struct DockRenderFrame {
    pub visible: bool,
    pub keep_ticking: bool,
    pub dock_w: f64,
    pub dock_h: f64,
    pub dock_alpha: f64,
    pub accent_rgb: (f64, f64, f64),
    pub preview_alpha: f64,
    pub picker_alpha: f64,
    pub add_btn_cx: Option<f64>,
    pub icons: Vec<DockIconFrame>,
}

#[derive(Clone, Debug)]
pub struct DockPhysics {
    dock_w: Spring,
    dock_h: Spring,
    dock_alpha: f64,
    accent_r: Spring,
    accent_g: Spring,
    accent_b: Spring,
    preview_alpha: f64,
    picker_alpha: f64,
    icon_anims: HashMap<String, IconAnim>,
}

impl Default for DockPhysics {
    fn default() -> Self {
        Self::new()
    }
}

impl DockPhysics {
    pub fn new() -> Self {
        Self {
            dock_w: Spring::new(140.0),
            dock_h: Spring::new(0.0),
            dock_alpha: 0.0,
            accent_r: Spring::new(0.92),
            accent_g: Spring::new(0.92),
            accent_b: Spring::new(0.96),
            preview_alpha: 0.0,
            picker_alpha: 0.0,
            icon_anims: HashMap::new(),
        }
    }

    pub fn step(
        &mut self,
        model: &DockModel,
        view_w: f64,
        raw_dt: f64,
        anim: AnimationMode,
    ) -> DockRenderFrame {
        let raw_dt = raw_dt.clamp(0.001, 0.032);
        let dt = raw_dt * TIME_SCALE;
        let active = model.open;

        let (target_w, target_h, add_btn_cx, targets) = compute_targets(model, view_w);
        let target_alpha = if active { 1.0 } else { 0.0 };
        let (tr, tg, tb) = model.active_accent();
        let target_picker = if active && model.picker_open {
            1.0
        } else {
            0.0
        };
        let target_preview = if active && !model.picker_open && model.hovered_class.is_some() {
            1.0
        } else {
            0.0
        };

        // Prune closed apps and spawn newly opened apps at their target positions.
        self.icon_anims
            .retain(|k, _| model.slots.iter().any(|s| &s.class_key == k));
        for &(ref key, tx, tsize, _) in &targets {
            self.icon_anims
                .entry(key.clone())
                .or_insert_with(|| IconAnim {
                    cx: Spring::new(tx),
                    size: Spring::new(tsize),
                });
        }

        if anim == AnimationMode::Off {
            self.dock_w.snap(target_w);
            self.dock_h.snap(target_h);
            self.dock_alpha = target_alpha;
            self.accent_r.snap(tr);
            self.accent_g.snap(tg);
            self.accent_b.snap(tb);
            self.preview_alpha = target_preview;
            self.picker_alpha = target_picker;
            let icons = targets
                .into_iter()
                .map(|(k, tx, tsize, is_active)| {
                    if let Some(a) = self.icon_anims.get_mut(&k) {
                        a.cx.snap(tx);
                        a.size.snap(tsize);
                    }
                    DockIconFrame {
                        class_key: k,
                        cx: tx,
                        size: tsize,
                        is_active,
                    }
                })
                .collect();
            return DockRenderFrame {
                visible: active,
                keep_ticking: false,
                dock_w: self.dock_w.pos,
                dock_h: self.dock_h.pos,
                dock_alpha: self.dock_alpha,
                accent_rgb: (tr, tg, tb),
                preview_alpha: self.preview_alpha,
                picker_alpha: self.picker_alpha,
                add_btn_cx,
                icons,
            };
        }

        if anim == AnimationMode::Reduced {
            self.dock_w.snap(target_w);
            self.dock_h.snap(target_h);
            let step = raw_dt / 0.16;
            self.dock_alpha = move_toward(self.dock_alpha, target_alpha, step);
            self.preview_alpha = move_toward(self.preview_alpha, target_preview, step);
            self.picker_alpha = move_toward(self.picker_alpha, target_picker, step);
            self.accent_r.snap(tr);
            self.accent_g.snap(tg);
            self.accent_b.snap(tb);
            let icons = targets
                .into_iter()
                .map(|(k, tx, tsize, is_active)| {
                    if let Some(a) = self.icon_anims.get_mut(&k) {
                        a.cx.snap(tx);
                        a.size.snap(tsize);
                    }
                    DockIconFrame {
                        class_key: k,
                        cx: tx,
                        size: tsize,
                        is_active,
                    }
                })
                .collect();
            let visible = active || self.dock_alpha > 0.01;
            let settling = (self.dock_alpha - target_alpha).abs() > 0.01
                || (self.preview_alpha - target_preview).abs() > 0.01
                || (self.picker_alpha - target_picker).abs() > 0.01;
            return DockRenderFrame {
                visible,
                keep_ticking: settling,
                dock_w: self.dock_w.pos,
                dock_h: self.dock_h.pos,
                dock_alpha: self.dock_alpha,
                accent_rgb: (tr, tg, tb),
                preview_alpha: self.preview_alpha,
                picker_alpha: self.picker_alpha,
                add_btn_cx,
                icons,
            };
        }

        // Smooth symmetric spring open/close welded to the bottom screen bezel.
        self.dock_w.step(target_w, 260.0, 30.5, dt);
        self.dock_h.step(target_h, 265.0, 31.0, dt);
        self.dock_alpha = if active {
            1.0
        } else {
            (self.dock_h.pos / 3.0).clamp(0.0, 1.0)
        };
        self.accent_r.step(tr, 120.0, 21.0, dt);
        self.accent_g.step(tg, 120.0, 21.0, dt);
        self.accent_b.step(tb, 120.0, 21.0, dt);
        self.preview_alpha = move_toward(self.preview_alpha, target_preview, raw_dt * 10.0);
        self.picker_alpha = move_toward(self.picker_alpha, target_picker, raw_dt * 10.0);

        let mut icons_moving = false;
        let mut icons = Vec::with_capacity(targets.len());
        for (key, tx, tsize, is_active) in targets {
            if let Some(a) = self.icon_anims.get_mut(&key) {
                a.cx.step(tx, 290.0, 32.0, dt);
                a.size.step(tsize, 290.0, 32.0, dt);
                if !a.cx.is_settled(tx) || !a.size.is_settled(tsize) {
                    icons_moving = true;
                }
                icons.push(DockIconFrame {
                    class_key: key,
                    cx: a.cx.pos,
                    size: a.size.pos.max(8.0),
                    is_active,
                });
            }
        }

        let settled_hidden = !active && self.dock_h.pos <= 1.2 && self.dock_alpha <= 0.02;
        if settled_hidden {
            self.dock_h.snap(0.0);
            self.dock_alpha = 0.0;
        }

        let still_animating = !self.dock_w.is_settled(target_w)
            || !self.dock_h.is_settled(target_h)
            || (self.preview_alpha - target_preview).abs() > 0.01
            || (self.picker_alpha - target_picker).abs() > 0.01
            || (self.accent_r.pos - tr).abs() > 0.008
            || (self.accent_g.pos - tg).abs() > 0.008
            || (self.accent_b.pos - tb).abs() > 0.008
            || icons_moving;

        DockRenderFrame {
            visible: !settled_hidden,
            keep_ticking: still_animating,
            dock_w: self.dock_w.pos.max(0.0),
            dock_h: self.dock_h.pos.max(0.0),
            dock_alpha: self.dock_alpha,
            accent_rgb: (
                self.accent_r.pos.clamp(0.0, 1.0),
                self.accent_g.pos.clamp(0.0, 1.0),
                self.accent_b.pos.clamp(0.0, 1.0),
            ),
            preview_alpha: self.preview_alpha,
            picker_alpha: self.picker_alpha,
            add_btn_cx,
            icons,
        }
    }
}

type IconTarget = (String, f64, f64, bool);

fn compute_targets(model: &DockModel, view_w: f64) -> (f64, f64, Option<f64>, Vec<IconTarget>) {
    if !model.open {
        return (140.0, 0.0, None, Vec::new());
    }

    if model.slots.is_empty() {
        return (84.0, DOCK_H_OPEN, Some(view_w * 0.5), Vec::new());
    }

    let mut icons_w = 0.0;
    for (idx, slot) in model.slots.iter().enumerate() {
        if idx > 0 {
            icons_w += ICON_GAP;
        }
        icons_w += if slot.is_active {
            ACTIVE_ICON_SIZE
        } else {
            FLANK_ICON_SIZE
        };
    }

    let extra_w = ADD_BTN_GAP + ADD_BTN_SIZE;
    let total_w = icons_w + extra_w;
    let target_w = (total_w + DOCK_PAD_X * 2.0).clamp(132.0, view_w - 40.0);
    let mut cur_x = (view_w - total_w) * 0.5;
    let mut targets = Vec::with_capacity(model.slots.len());
    for slot in &model.slots {
        let size = if slot.is_active {
            ACTIVE_ICON_SIZE
        } else {
            FLANK_ICON_SIZE
        };
        targets.push((
            slot.class_key.clone(),
            cur_x + size * 0.5,
            size,
            slot.is_active,
        ));
        cur_x += size + ICON_GAP;
    }

    let add_cx = (view_w - total_w) * 0.5 + icons_w + ADD_BTN_GAP + ADD_BTN_SIZE * 0.5;
    (target_w, DOCK_H_OPEN, Some(add_cx), targets)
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
    use rivet_services::compositor::WindowInfo;

    #[test]
    fn active_icon_is_larger_and_centered() {
        let mut model = DockModel::default();
        model.open = true;
        model.update_windows(
            vec![
                WindowInfo {
                    address: "0x1".into(),
                    class: "kitty".into(),
                    title: "term".into(),
                    workspace_id: 1,
                    workspace_name: "1".into(),
                    focus_history_id: 1,
                    mapped: true,
                    floating: false,
                    fullscreen: 0,
                    at: [0, 0],
                    size: [1280, 720],
                },
                WindowInfo {
                    address: "0x2".into(),
                    class: "spotify".into(),
                    title: "music".into(),
                    workspace_id: 1,
                    workspace_name: "1".into(),
                    focus_history_id: 0,
                    mapped: true,
                    floating: false,
                    fullscreen: 0,
                    at: [0, 0],
                    size: [1280, 720],
                },
                WindowInfo {
                    address: "0x3".into(),
                    class: "firefox".into(),
                    title: "web".into(),
                    workspace_id: 2,
                    workspace_name: "2".into(),
                    focus_history_id: 2,
                    mapped: true,
                    floating: false,
                    fullscreen: 0,
                    at: [0, 0],
                    size: [1280, 720],
                },
            ],
            |_, _| (0.11, 0.72, 0.33),
        );

        let mut phys = DockPhysics::new();
        let frame = phys.step(&model, 920.0, 1.0 / 60.0, AnimationMode::Off);
        assert!(frame.visible);
        assert_eq!(frame.icons.len(), 3);
        let center = &frame.icons[1];
        assert!(center.is_active);
        assert_eq!(center.size, ACTIVE_ICON_SIZE);
        assert_eq!(frame.icons[0].size, FLANK_ICON_SIZE);
        assert!(frame.add_btn_cx.is_some());
    }

    #[test]
    fn closed_dock_settles_to_zero_cpu() {
        let model = DockModel::default();
        let mut phys = DockPhysics::new();
        let frame = phys.step(&model, 920.0, 1.0 / 60.0, AnimationMode::Off);
        assert!(!frame.visible);
        assert!(!frame.keep_ticking);
    }
}
