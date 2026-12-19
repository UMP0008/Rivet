use crate::model::{IslandState, NotificationPhase, PrimaryActivity, battery_color_tier};
use crate::physics::{IslandPhysics, IslandRenderFrame};
use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, EventControllerMotion};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::AnchorOrigin;
use rivet_ui::fluid_surface::{LayerKeyboardPolicy, configure_layer_window};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Instant;

// Wide transparent canvas so a centered notch + right-side emerging notification never shifts the notch off-center.
const SURFACE_WIDTH: i32 = 880;
const SURFACE_HEIGHT: i32 = 300;

struct IslandRuntime {
    epoch: Instant,
    state: IslandState,
    physics: IslandPhysics,
    last_frame: IslandRenderFrame,
    last_tick_us: Option<i64>,
    anim_mode: AnimationMode,
}

impl IslandRuntime {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

#[derive(Clone)]
pub struct DynamicIslandSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<IslandRuntime>>,
    ticking: Rc<Cell<bool>>,
}

impl DynamicIslandSurface {
    pub fn mount(app: &Application, config: Rc<RefCell<RivetConfig>>) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Dynamic Island")
            .default_width(SURFACE_WIDTH)
            .default_height(SURFACE_HEIGHT)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::TopCenter,
            LayerKeyboardPolicy::None,
            "rivet-dynamic-island",
        );

        let area = DrawingArea::new();
        area.set_content_width(SURFACE_WIDTH);
        area.set_content_height(SURFACE_HEIGHT);
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let mut physics = IslandPhysics::new();
        let initial_state = IslandState::default();
        let last_frame = physics.step(&initial_state, 0, 1.0 / 60.0, anim_mode);

        let runtime = Rc::new(RefCell::new(IslandRuntime {
            epoch: Instant::now(),
            state: initial_state,
            physics,
            last_frame,
            last_tick_us: None,
            anim_mode,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let rt = rt_draw.borrow();
            draw_notch_and_stack(cr, w as f64, h as f64, &rt.state, &rt.last_frame);
        });

        let motion = EventControllerMotion::new();
        let rt_enter = runtime.clone();
        motion.connect_enter(move |_, _, _| {
            rt_enter.borrow_mut().state.hovered = true;
        });
        let rt_leave = runtime.clone();
        motion.connect_leave(move |_| {
            rt_leave.borrow_mut().state.hovered = false;
        });
        area.add_controller(motion);

        Self {
            window,
            area,
            runtime,
            ticking: Rc::new(Cell::new(false)),
        }
    }

    pub fn on_workspace_switch(&self, id: i32, name: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.on_workspace_switch(id, name, now);
        }
        self.wake();
    }

    pub fn on_notification(&self, app_name: String, summary: String, body: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.push_notification(app_name, summary, body, now);
        }
        self.wake();
    }

    pub fn on_charging(&self, percent: u8, plugged: bool) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let should_shake = rt.state.on_charging(percent, plugged, now);
            if should_shake {
                rt.physics.trigger_charge_shake();
            }
        }
        self.wake();
    }

    pub fn on_media(&self, title: String, artist: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.set_media(title, artist);
        }
        self.wake();
    }

    pub fn clear(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.clear_all();
        }
        self.wake();
    }

    pub fn is_active(&self) -> bool {
        self.runtime.borrow().state.is_active()
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.runtime.borrow_mut().anim_mode = cfg.animation_mode;
        self.area.queue_draw();
    }

    fn wake(&self) {
        if !self.window.is_visible() {
            self.window.present();
        }
        self.area.queue_draw();
        self.ensure_ticking();
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let runtime = self.runtime.clone();
        let ticking = self.ticking.clone();
        let window = self.window.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (visible, keep_ticking, input_h) = {
                let mut rt = runtime.borrow_mut();
                let now_us = frame_clock.frame_time();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let now_ms = rt.now_ms();
                rt.state.expire_at(now_ms);
                let anim = rt.anim_mode;
                let state_copy = rt.state.clone();
                let frame = rt.physics.step(&state_copy, now_ms, dt, anim);
                let max_notif_bottom = frame
                    .notif_items
                    .iter()
                    .map(|n| n.y + n.h)
                    .fold(0.0_f64, f64::max);
                let h = frame.notch_h.max(max_notif_bottom).ceil() as i32;
                rt.last_frame = frame;
                (rt.last_frame.visible, rt.last_frame.keep_ticking, h)
            };

            // Keep input region tight around active notch/notifications so clicks below pass through.
            if let Some(surface) = window.surface() {
                let rect = cairo::RectangleInt::new(0, 0, SURFACE_WIDTH, input_h.max(1));
                surface.set_input_region(&cairo::Region::create_rectangle(&rect));
            }

            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                runtime.borrow_mut().last_tick_us = None;
                ticking.set(false);
                if !visible {
                    let win = window.clone();
                    glib::idle_add_local_once(move || {
                        win.set_visible(false);
                    });
                }
                glib::ControlFlow::Break
            }
        });
    }
}

fn draw_notch_and_stack(
    cr: &cairo::Context,
    view_w: f64,
    _view_h: f64,
    state: &IslandState,
    frame: &IslandRenderFrame,
) {
    if !frame.visible || frame.notch_alpha <= 0.01 {
        return;
    }

    let has_main = state.has_main_activity();
    // ALWAYS keep the notch dead-centered on the monitor (never pushed sideways!).
    let notch_w = frame.notch_w;
    let notch_h = frame.notch_h;
    let notch_x = (view_w - notch_w) * 0.5 + frame.shake_x;

    // 1. Draw gooey metaball tear-off / re-absorption bridges first (behind cards and notch).
    for (idx, item) in frame.notif_items.iter().enumerate() {
        if item.w < 6.0 || item.h < 6.0 || item.surface_alpha <= 0.02 {
            continue;
        }
        let card_x = if item.side_mode {
            notch_x + notch_w + item.x_offset
        } else {
            (view_w - item.w) * 0.5
        };
        let card_y = item.y;
        let is_bridging = matches!(
            item.phase,
            NotificationPhase::TearingOff | NotificationPhase::AbsorbingIntoNotch
        );

        if item.side_mode && idx == 0 && is_bridging && item.x_offset < 18.0 {
            draw_horizontal_metaball(
                cr,
                notch_x + notch_w,
                card_x,
                card_y + item.h * 0.5,
                item.h * 0.44,
                item.surface_alpha * frame.notch_alpha,
            );
        } else if !item.side_mode && is_bridging && card_y < 32.0 {
            draw_vertical_metaball(
                cr,
                view_w * 0.5,
                notch_h.max(4.0) - 4.0,
                card_y + item.h * 0.5,
                item.w * 0.36,
                item.surface_alpha * frame.notch_alpha,
            );
        }
    }

    // 2. Draw AMOLED black notch welded flush to y = 0 with inverted concave top bezel shoulders.
    if notch_h >= 2.0 {
        cr.save().ok();
        notch_path(cr, notch_x, notch_w, notch_h);
        cr.set_source_rgba(0.0, 0.0, 0.0, frame.notch_alpha);
        let _ = cr.fill();

        if has_main {
            notch_path(cr, notch_x, notch_w, notch_h);
            cr.clip();

            if let Some(ref primary) = state.transient_primary {
                match primary {
                    PrimaryActivity::WorkspaceSwitch { id, name, .. } => {
                        draw_workspace_content(
                            cr,
                            notch_x,
                            0.0,
                            notch_w,
                            notch_h,
                            *id,
                            name,
                            frame.notch_alpha,
                        );
                    }
                    PrimaryActivity::Charging {
                        percent, message, ..
                    } => {
                        draw_charging_content(
                            cr,
                            notch_x,
                            0.0,
                            notch_w,
                            notch_h,
                            *percent,
                            message,
                            frame,
                        );
                    }
                }
            } else if let Some(ref media) = state.persistent_media {
                draw_media_content(
                    cr,
                    notch_x,
                    0.0,
                    notch_w,
                    notch_h,
                    &media.title,
                    &media.artist,
                    frame,
                );
            }
        }
        cr.restore().ok();
    }

    // 3. Draw each notification with Apple iOS app-open / app-close squircle morph + centered content zoom.
    for item in &frame.notif_items {
        let Some(notif) = state.notifications.iter().find(|n| n.seq == item.seq) else {
            continue;
        };
        if item.w < 6.0 || item.h < 6.0 || item.surface_alpha <= 0.02 {
            continue;
        }

        let card_x = if item.side_mode {
            notch_x + notch_w + item.x_offset
        } else {
            (view_w - item.w) * 0.5
        };
        let card_y = item.y;

        cr.save().ok();
        rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
        cr.set_source_rgba(0.0, 0.0, 0.0, item.surface_alpha);
        let _ = cr.fill();

        if item.content_alpha > 0.02 && item.w > 76.0 {
            rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
            cr.clip();

            // iOS app-open / app-close subtle content scale from card center.
            let cx = card_x + item.w * 0.5;
            let cy = card_y + item.h * 0.5;
            cr.translate(cx, cy);
            cr.scale(item.content_scale, item.content_scale);
            cr.translate(-cx, -cy);

            draw_notification_content(
                cr,
                card_x,
                card_y,
                item.w,
                item.h,
                &notif.summary,
                &notif.body,
                item.content_alpha * item.surface_alpha,
            );
        } else {
            // Subtle white pulse dot inside the torn-off circular Vanta droplet.
            let dot_alpha = (1.0 - item.content_alpha) * item.surface_alpha;
            if dot_alpha > 0.02 {
                cr.arc(
                    card_x + item.w * 0.5,
                    card_y + item.h * 0.5,
                    4.0,
                    0.0,
                    2.0 * PI,
                );
                cr.set_source_rgba(0.95, 0.95, 0.97, dot_alpha);
                let _ = cr.fill();
            }
        }
        cr.restore().ok();
    }
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(1.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// Smooth concave cubic-Bézier liquid bridge tearing horizontally from the notch's right edge.
fn draw_horizontal_metaball(
    cr: &cairo::Context,
    notch_right_x: f64,
    dot_left_x: f64,
    mid_y: f64,
    half_h: f64,
    alpha: f64,
) {
    let gap = (dot_left_x - notch_right_x).max(0.0);
    let tension = (1.0 - (gap / 18.0)).clamp(0.0, 1.0);
    if tension <= 0.02 {
        return;
    }
    let x0 = notch_right_x - 8.0;
    let x1 = dot_left_x + 12.0;
    let mx = (x0 + x1) * 0.5;
    let waist = half_h * (0.22 + 0.58 * tension);

    cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
    cr.new_path();
    cr.move_to(x0, mid_y - half_h);
    cr.curve_to(mx, mid_y - waist, mx, mid_y - waist, x1, mid_y - half_h * 0.85);
    cr.line_to(x1, mid_y + half_h * 0.85);
    cr.curve_to(mx, mid_y + waist, mx, mid_y + waist, x0, mid_y + half_h);
    cr.close_path();
    let _ = cr.fill();
}

/// Smooth concave cubic-Bézier liquid bridge tearing downward from the top bezel notch.
fn draw_vertical_metaball(
    cr: &cairo::Context,
    cx: f64,
    top_y: f64,
    dot_cy: f64,
    half_w: f64,
    alpha: f64,
) {
    let dist = (dot_cy - top_y).max(0.0);
    let tension = (1.0 - (dist / 42.0)).clamp(0.0, 1.0);
    if tension <= 0.02 {
        return;
    }
    let my = (top_y + dot_cy) * 0.5;
    let waist = half_w * (0.20 + 0.55 * tension);

    cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
    cr.new_path();
    cr.move_to(cx - half_w * 1.15, top_y);
    cr.curve_to(cx - waist, my, cx - waist, my, cx - half_w * 0.85, dot_cy);
    cr.line_to(cx + half_w * 0.85, dot_cy);
    cr.curve_to(cx + waist, my, cx + waist, my, cx + half_w * 1.15, top_y);
    cr.close_path();
    let _ = cr.fill();
}

/// Top-edge screen-welded AMOLED notch with smooth concave top shoulders and rounded bottom corners.
fn notch_path(cr: &cairo::Context, x: f64, w: f64, h: f64) {
    let br = (h * 0.48).min(w * 0.45).clamp(2.0, 22.0);
    let sr = (h * 0.34).clamp(0.0, 14.0);

    cr.new_sub_path();
    // Start on the physical top bezel (y = 0) slightly left of the notch for the concave shoulder.
    cr.move_to(x - sr, 0.0);
    // Top-left concave fillet curving smoothly down into the left wall.
    cr.curve_to(x, 0.0, x, sr * 0.4, x, sr);
    // Left wall down to bottom-left corner.
    cr.line_to(x, (h - br).max(sr));
    // Bottom-left rounded corner.
    cr.arc_negative(x + br, h - br, br, PI, FRAC_PI_2);
    // Bottom edge.
    cr.line_to((x + w - br).max(x + br), h);
    // Bottom-right rounded corner.
    cr.arc_negative(x + w - br, h - br, br, FRAC_PI_2, 0.0);
    // Right wall up to top-right shoulder.
    cr.line_to(x + w, sr);
    // Top-right concave fillet flaring smoothly back into the physical top bezel (y = 0).
    cr.curve_to(x + w, sr * 0.4, x + w, 0.0, x + w + sr, 0.0);
    cr.close_path();
}

fn pill_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = (h * 0.5).min(w * 0.5);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, FRAC_PI_2);
    cr.arc(x + r, y + r, r, FRAC_PI_2, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// Crisp custom vector lightning bolt (avoids missing Unicode glyph boxes in Cairo).
fn draw_lightning_bolt(cr: &cairo::Context, cx: f64, cy: f64, size: f64, rgba: (f64, f64, f64, f64)) {
    let s = size * 0.5;
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.new_path();
    cr.move_to(cx + s * 0.18, cy - s);
    cr.line_to(cx - s * 0.62, cy + s * 0.10);
    cr.line_to(cx - s * 0.04, cy + s * 0.10);
    cr.line_to(cx - s * 0.18, cy + s);
    cr.line_to(cx + s * 0.62, cy - s * 0.10);
    cr.line_to(cx + s * 0.04, cy - s * 0.10);
    cr.close_path();
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn draw_workspace_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    id: i32,
    name: &str,
    alpha: f64,
) {
    let badge = (h - 14.0).max(16.0);
    let bx = x + 12.0;
    let by = y + (h - badge) * 0.5;
    pill_path(cr, bx, by, badge, badge);
    cr.set_source_rgba(0.95, 0.95, 0.97, alpha);
    let _ = cr.fill();

    let badge_text = if id > 0 {
        id.to_string()
    } else {
        name.chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "·".into())
    };
    draw_text_centered(
        cr,
        &badge_text,
        bx,
        by,
        badge,
        badge,
        13.0,
        cairo::FontWeight::Bold,
        (0.0, 0.0, 0.0, alpha),
    );

    let title = if name == badge_text {
        format!("Workspace {name}")
    } else {
        name.to_string()
    };
    draw_text_left(
        cr,
        &title,
        bx + badge + 12.0,
        y + h * 0.5 + 4.5,
        (w - badge - 36.0).max(20.0),
        13.5,
        cairo::FontWeight::Bold,
        (0.95, 0.95, 0.97, alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_charging_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    percent: u8,
    message: &str,
    frame: &IslandRenderFrame,
) {
    let (r, g, b) = battery_color_tier(percent).rgb();
    let fill_x = x + w * frame.charge_fill;

    // Continuous sinusoidal liquid wave boundary clipped inside the AMOLED notch.
    cr.set_source_rgba(r, g, b, frame.notch_alpha);
    cr.new_path();
    cr.move_to(x - 16.0, y);
    let steps = 20;
    for i in 0..=steps {
        let u = i as f64 / steps as f64;
        let py = y + u * h;
        let wave = if frame.charge_fill > 0.02 && frame.charge_fill < 0.99 {
            frame.wave_amp * (u * 2.0 * PI + frame.wave_phase).sin()
        } else {
            0.0
        };
        let px = (fill_x + wave).clamp(x - 16.0, x + w + 16.0);
        cr.line_to(px, py);
    }
    cr.line_to(x - 16.0, y + h);
    cr.close_path();
    let _ = cr.fill();

    // Dark readable pill scrim + vector lightning bolt + status text.
    let pill_w = (w * 0.64).min(216.0);
    let pill_h = 26.0;
    let px = x + (w - pill_w) * 0.5;
    let py = y + (h - pill_h) * 0.5;
    pill_path(cr, px, py, pill_w, pill_h);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.62 * frame.notch_alpha);
    let _ = cr.fill();

    draw_lightning_bolt(cr, px + 18.0, py + pill_h * 0.5, 13.0, (r, g, b, frame.notch_alpha));
    draw_text_left(
        cr,
        message,
        px + 30.0,
        py + pill_h * 0.5 + 4.5,
        (pill_w - 40.0).max(20.0),
        13.0,
        cairo::FontWeight::Bold,
        (0.98, 0.98, 0.99, frame.notch_alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_media_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    title: &str,
    artist: &str,
    frame: &IslandRenderFrame,
) {
    let art = (h - 14.0).max(16.0);
    let ax = x + 12.0;
    let ay = y + (h - art) * 0.5;
    pill_path(cr, ax, ay, art, art);
    cr.set_source_rgba(0.18, 0.18, 0.22, frame.notch_alpha);
    let _ = cr.fill();

    draw_text_left(
        cr,
        title,
        ax + art + 10.0,
        y + h * 0.44,
        (w - art - 70.0).max(20.0),
        12.5,
        cairo::FontWeight::Bold,
        (0.96, 0.96, 0.98, frame.notch_alpha),
    );
    draw_text_left(
        cr,
        artist,
        ax + art + 10.0,
        y + h * 0.78,
        (w - art - 70.0).max(20.0),
        11.0,
        cairo::FontWeight::Normal,
        (0.62, 0.62, 0.67, frame.notch_alpha),
    );

    let eq_x = x + w - 36.0;
    let mid_y = y + h * 0.5;
    cr.set_source_rgba(0.94, 0.94, 0.96, 0.85 * frame.notch_alpha);
    for i in 0..4 {
        let bar_h = 6.0 + 9.0 * ((frame.eq_phase + i as f64 * 1.15).sin() * 0.5 + 0.5);
        pill_path(cr, eq_x + i as f64 * 5.5, mid_y - bar_h * 0.5, 3.0, bar_h);
        let _ = cr.fill();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_notification_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    summary: &str,
    body: &str,
    alpha: f64,
) {
    cr.arc(x + 18.0, y + h * 0.5, 4.0, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.95, 0.95, 0.97, alpha);
    let _ = cr.fill();

    let text_x = x + 30.0;
    let max_w = (w - 44.0).max(20.0);
    if body.trim().is_empty() {
        draw_text_left(
            cr,
            summary,
            text_x,
            y + h * 0.5 + 4.5,
            max_w,
            13.0,
            cairo::FontWeight::Bold,
            (0.96, 0.96, 0.98, alpha),
        );
    } else {
        draw_text_left(
            cr,
            summary,
            text_x,
            y + h * 0.43,
            max_w,
            12.5,
            cairo::FontWeight::Bold,
            (0.96, 0.96, 0.98, alpha),
        );
        draw_text_left(
            cr,
            body,
            text_x,
            y + h * 0.77,
            max_w,
            11.0,
            cairo::FontWeight::Normal,
            (0.66, 0.66, 0.72, alpha),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_text_left(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    baseline_y: f64,
    max_w: f64,
    size: f64,
    weight: cairo::FontWeight,
    rgba: (f64, f64, f64, f64),
) {
    cr.select_font_face("Sans", cairo::FontSlant::Normal, weight);
    cr.set_font_size(size);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    let clipped = truncate_to_width(cr, text, max_w);
    cr.move_to(x, baseline_y);
    let _ = cr.show_text(&clipped);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_centered(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    size: f64,
    weight: cairo::FontWeight,
    rgba: (f64, f64, f64, f64),
) {
    cr.select_font_face("Sans", cairo::FontSlant::Normal, weight);
    cr.set_font_size(size);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    let clipped = truncate_to_width(cr, text, (w - 16.0).max(16.0));
    if let Ok(ext) = cr.text_extents(&clipped) {
        let tx = x + (w - ext.width()) * 0.5 - ext.x_bearing();
        let ty = y + (h - ext.height()) * 0.5 - ext.y_bearing();
        cr.move_to(tx, ty);
        let _ = cr.show_text(&clipped);
    }
}

fn truncate_to_width(cr: &cairo::Context, text: &str, max_w: f64) -> String {
    if let Ok(ext) = cr.text_extents(text)
        && ext.width() <= max_w
    {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars() {
        let mut candidate = out.clone();
        candidate.push(ch);
        candidate.push('…');
        if let Ok(ext) = cr.text_extents(&candidate)
            && ext.width() > max_w
        {
            break;
        }
        out.push(ch);
    }
    out.push('…');
    out
}
