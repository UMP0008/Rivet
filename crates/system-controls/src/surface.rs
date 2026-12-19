use crate::model::ControlsModel;
use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureClick, GestureDrag,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::{AnchorOrigin, FluidContour, FluidSpec};
use rivet_services::system_controls::{PowerAction, SystemControlCommand, SystemControlSnapshot};
use rivet_ui::fluid_surface::{
    BackdropCatcher, LayerKeyboardPolicy, OpenTriggerSource, apply_settled_input_region,
    configure_layer_window, set_target_monitor,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Duration;

const SURFACE_W: i32 = 344;
const SURFACE_H: i32 = 316;
const PANEL_W: f64 = 316.0;
const PANEL_H: f64 = 288.0;
const DWELL_LEAVE_RETRACT_MS: u64 = 350;

#[derive(Clone, Copy, Debug)]
struct RectF {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl RectF {
    fn contains(self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HitTarget {
    Wifi,
    Bluetooth,
    NightLight,
    Floating,
    VolumeMute,
    VolumeTrack,
    BrightnessTrack,
    PowerToggle,
    PowerAction(PowerAction),
    PowerCancel,
}

#[derive(Default)]
struct ControlsHitMap {
    targets: Vec<(HitTarget, RectF)>,
    vol_track: Option<RectF>,
    bright_track: Option<RectF>,
}

impl ControlsHitMap {
    fn at(&self, x: f64, y: f64) -> Option<HitTarget> {
        self.targets
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(t, _)| *t)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveSlider {
    Volume,
    Brightness,
}

type CommandCallback = Rc<dyn Fn(SystemControlCommand)>;

struct ControlsRuntime {
    model: ControlsModel,
    contour: FluidContour,
    anim_mode: AnimationMode,
    open: bool,
    closing: bool,
    generation: u64,
    opened_by: OpenTriggerSource,
    pointer_inside: bool,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    active_slider: Option<ActiveSlider>,
    hits: ControlsHitMap,
    on_command: Option<CommandCallback>,
}

impl ControlsRuntime {
    fn emit(&self, cmd: SystemControlCommand) {
        if let Some(ref cb) = self.on_command {
            cb(cmd);
        }
    }
}

#[derive(Clone)]
pub struct SystemControlsSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    backdrop: BackdropCatcher,
    runtime: Rc<RefCell<ControlsRuntime>>,
    ticking: Rc<Cell<bool>>,
    leave_token: Rc<Cell<u64>>,
}

impl SystemControlsSurface {
    pub fn mount(
        app: &Application,
        config: Rc<RefCell<RivetConfig>>,
        backdrop: BackdropCatcher,
    ) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · System Controls")
            .default_width(SURFACE_W)
            .default_height(SURFACE_H)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::BottomRight,
            LayerKeyboardPolicy::OnDemand,
            "rivet-system-controls",
        );

        let area = DrawingArea::new();
        area.set_content_width(SURFACE_W);
        area.set_content_height(SURFACE_H);
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let spec = FluidSpec {
            origin: AnchorOrigin::BottomRight,
            target_w: PANEL_W,
            target_h: PANEL_H,
            corner_radius: 22.0,
        };

        let runtime = Rc::new(RefCell::new(ControlsRuntime {
            model: ControlsModel::default(),
            contour: FluidContour::new(spec),
            anim_mode,
            open: false,
            closing: false,
            generation: 0,
            opened_by: OpenTriggerSource::Shortcut,
            pointer_inside: false,
            pointer_xy: None,
            pointer_cursor: false,
            active_slider: None,
            hits: ControlsHitMap::default(),
            on_command: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            let mut hits = ControlsHitMap::default();
            draw_system_controls(
                cr,
                w as f64,
                h as f64,
                &rt.contour,
                rt.anim_mode,
                &rt.model,
                rt.pointer_xy,
                &mut hits,
            );
            rt.hits = hits;
        });

        let handle = Self {
            window: window.clone(),
            area: area.clone(),
            backdrop,
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
            leave_token: Rc::new(Cell::new(0)),
        };

        // 1. Escape closes the panel.
        let key = EventControllerKey::new();
        {
            let h = handle.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk::Key::Escape {
                    h.close();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(key);

        // 2. Pointer hover & gentle auto-retract when opened via edge dwell.
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_enter(move |_, x, y| {
                h.leave_token.set(h.leave_token.get().wrapping_add(1));
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_inside = true;
                rt.pointer_xy = Some((x, y));
                let clickable = rt.hits.at(x, y).is_some();
                let changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_motion(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let clickable = rt.hits.at(x, y).is_some();
                let changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_leave(move |_| {
                let (should_schedule_close, cursor_was_pointer) = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_inside = false;
                    rt.pointer_xy = None;
                    let c = rt.pointer_cursor;
                    rt.pointer_cursor = false;
                    (
                        rt.open && !rt.closing && rt.opened_by == OpenTriggerSource::EdgeDwell,
                        c,
                    )
                };
                if cursor_was_pointer {
                    h.area.set_cursor_from_name(None);
                }
                h.area.queue_draw();

                if should_schedule_close {
                    let token = h.leave_token.get().wrapping_add(1);
                    h.leave_token.set(token);
                    let h_close = h.clone();
                    glib::timeout_add_local_once(
                        Duration::from_millis(DWELL_LEAVE_RETRACT_MS),
                        move || {
                            if h_close.leave_token.get() == token
                                && !h_close.runtime.borrow().pointer_inside
                            {
                                h_close.close();
                            }
                        },
                    );
                }
            });
        }
        area.add_controller(motion);

        // 3. Click handling for tiles, mute icon, sliders, and inline power controls.
        let click = GestureClick::new();
        {
            let h = handle.clone();
            click.connect_pressed(move |_, _, x, y| {
                let mut should_close = false;
                {
                    let mut rt = h.runtime.borrow_mut();
                    let Some(target) = rt.hits.at(x, y) else {
                        return;
                    };
                    match target {
                        HitTarget::Wifi => {
                            let next = !rt.model.wifi_enabled;
                            rt.model.wifi_enabled = next;
                            if !next {
                                rt.model.wifi_ssid = None;
                            }
                            rt.emit(SystemControlCommand::ToggleWifi(next));
                        }
                        HitTarget::Bluetooth => {
                            let next = !rt.model.bt_enabled;
                            rt.model.bt_enabled = next;
                            if !next {
                                rt.model.bt_device = None;
                            }
                            rt.emit(SystemControlCommand::ToggleBluetooth(next));
                        }
                        HitTarget::NightLight => {
                            let next = !rt.model.night_light;
                            rt.model.night_light = next;
                            rt.emit(SystemControlCommand::ToggleNightLight(next));
                        }
                        HitTarget::Floating => {
                            rt.model.active_floating = !rt.model.active_floating;
                            rt.emit(SystemControlCommand::ToggleFloating);
                        }
                        HitTarget::VolumeMute => {
                            rt.model.volume_muted = !rt.model.volume_muted;
                            rt.emit(SystemControlCommand::ToggleMute);
                        }
                        HitTarget::VolumeTrack => {
                            if let Some(track) = rt.hits.vol_track {
                                let pct = slider_percent(x, track, 0, 100);
                                rt.model.volume_percent = pct;
                                rt.model.volume_muted = false;
                                rt.emit(SystemControlCommand::SetVolume(pct));
                            }
                        }
                        HitTarget::BrightnessTrack => {
                            if let Some(track) = rt.hits.bright_track {
                                let pct = slider_percent(x, track, 2, 100);
                                rt.model.brightness_percent = pct;
                                rt.emit(SystemControlCommand::SetBrightness(pct));
                            }
                        }
                        HitTarget::PowerToggle => {
                            rt.model.power_expanded = true;
                            rt.model.confirm_power = None;
                        }
                        HitTarget::PowerCancel => {
                            rt.model.power_expanded = false;
                            rt.model.confirm_power = None;
                        }
                        HitTarget::PowerAction(action) => {
                            if let Some(confirmed) = rt.model.request_power_action(action) {
                                rt.emit(SystemControlCommand::Power(confirmed));
                                should_close = true;
                            }
                        }
                    }
                }
                h.area.queue_draw();
                if should_close {
                    h.close();
                }
            });
        }
        area.add_controller(click);

        // 4. Smooth tactile drag on Volume & Brightness pill sliders.
        let drag = GestureDrag::new();
        {
            let h = handle.clone();
            drag.connect_drag_begin(move |_, start_x, start_y| {
                let mut rt = h.runtime.borrow_mut();
                rt.active_slider = match rt.hits.at(start_x, start_y) {
                    Some(HitTarget::VolumeTrack) => Some(ActiveSlider::Volume),
                    Some(HitTarget::BrightnessTrack) => Some(ActiveSlider::Brightness),
                    _ => None,
                };
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_update(move |gesture, off_x, _| {
                let Some((sx, _)) = gesture.start_point() else {
                    return;
                };
                let cur_x = sx + off_x;
                let mut changed = false;
                {
                    let mut rt = h.runtime.borrow_mut();
                    match rt.active_slider {
                        Some(ActiveSlider::Volume) => {
                            if let Some(track) = rt.hits.vol_track {
                                let pct = slider_percent(cur_x, track, 0, 100);
                                if pct != rt.model.volume_percent || rt.model.volume_muted {
                                    rt.model.volume_percent = pct;
                                    rt.model.volume_muted = false;
                                    rt.emit(SystemControlCommand::SetVolume(pct));
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveSlider::Brightness) => {
                            if let Some(track) = rt.hits.bright_track {
                                let pct = slider_percent(cur_x, track, 2, 100);
                                if pct != rt.model.brightness_percent {
                                    rt.model.brightness_percent = pct;
                                    rt.emit(SystemControlCommand::SetBrightness(pct));
                                    changed = true;
                                }
                            }
                        }
                        None => {}
                    }
                }
                if changed {
                    h.area.queue_draw();
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_end(move |_, _, _| {
                h.runtime.borrow_mut().active_slider = None;
            });
        }
        area.add_controller(drag);

        handle
    }

    pub fn set_command_handler(&self, handler: impl Fn(SystemControlCommand) + 'static) {
        self.runtime.borrow_mut().on_command = Some(Rc::new(handler));
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.runtime.borrow_mut().model.set_accent_rgb(rgb);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn apply_snapshot(&self, snap: SystemControlSnapshot) {
        self.runtime.borrow_mut().model.apply_snapshot(snap);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_battery(&self, percent: u8, charging: bool) {
        self.runtime.borrow_mut().model.set_battery(percent, charging);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_volume(&self, percent: u8, muted: bool) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.volume_percent = percent.min(100);
        rt.model.volume_muted = muted;
        let open = rt.open;
        drop(rt);
        if open {
            self.area.queue_draw();
        }
    }

    pub fn set_brightness(&self, percent: u8) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.brightness_percent = percent.clamp(2, 100);
        let open = rt.open;
        drop(rt);
        if open {
            self.area.queue_draw();
        }
    }

    pub fn is_open(&self) -> bool {
        let rt = self.runtime.borrow();
        rt.open && !rt.closing
    }

    pub fn open(&self, source: OpenTriggerSource, monitor: Option<&gdk::Monitor>) {
        set_target_monitor(&self.window, monitor);
        self.leave_token.set(self.leave_token.get().wrapping_add(1));

        let anim = {
            let mut rt = self.runtime.borrow_mut();
            rt.open = true;
            rt.closing = false;
            rt.generation = rt.generation.wrapping_add(1);
            rt.opened_by = source;
            rt.model.reset_transient();
            let mode = rt.anim_mode;
            rt.contour.start_open(mode);
            rt.emit(SystemControlCommand::Refresh);
            mode
        };

        let h_dismiss = self.clone();
        self.backdrop.show(
            monitor,
            Rc::new(move || {
                h_dismiss.close();
            }),
        );

        self.window.present();
        apply_settled_input_region(
            &self.window,
            FluidSpec {
                origin: AnchorOrigin::BottomRight,
                target_w: PANEL_W,
                target_h: PANEL_H,
                corner_radius: 22.0,
            },
            SURFACE_W,
            SURFACE_H,
        );
        self.area.queue_draw();
        if anim != AnimationMode::Off {
            self.ensure_ticking();
        }
    }

    pub fn close(&self) {
        let (should_close, anim, generation) = {
            let mut rt = self.runtime.borrow_mut();
            if !rt.open || rt.closing {
                return;
            }
            rt.closing = true;
            rt.model.reset_transient();
            let mode = rt.anim_mode;
            rt.contour.start_close(mode);
            (true, mode, rt.generation)
        };
        if !should_close {
            return;
        }

        self.backdrop.hide();
        self.area.queue_draw();
        if anim == AnimationMode::Off {
            self.finish_close(generation);
        } else {
            self.ensure_ticking();
        }
    }

    pub fn toggle(&self, monitor: Option<&gdk::Monitor>) {
        if self.is_open() {
            self.close();
        } else {
            self.open(OpenTriggerSource::Shortcut, monitor);
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.runtime.borrow_mut().anim_mode = cfg.animation_mode;
        self.area.queue_draw();
    }

    fn finish_close(&self, generation: u64) {
        let mut rt = self.runtime.borrow_mut();
        if rt.generation != generation {
            return;
        }
        rt.open = false;
        rt.closing = false;
        drop(rt);
        let win = self.window.clone();
        glib::idle_add_local_once(move || {
            win.set_visible(false);
        });
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let h = self.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let now_us = frame_clock.frame_time();
            let (keep_ticking, finished_close_gen) = {
                let mut rt = h.runtime.borrow_mut();
                let mode = rt.anim_mode;
                let keep = rt.contour.tick(now_us, mode);
                let finished_gen = if !keep && rt.closing {
                    Some(rt.generation)
                } else {
                    None
                };
                (keep, finished_gen)
            };
            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                h.ticking.set(false);
                if let Some(gen_id) = finished_close_gen {
                    h.finish_close(gen_id);
                }
                glib::ControlFlow::Break
            }
        });
    }
}

fn slider_percent(x: f64, track: RectF, min_pct: u8, max_pct: u8) -> u8 {
    let frac = ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
    let raw = min_pct as f64 + frac * (max_pct - min_pct) as f64;
    raw.round().clamp(min_pct as f64, max_pct as f64) as u8
}

#[allow(clippy::too_many_arguments)]
fn draw_system_controls(
    cr: &cairo::Context,
    view_w: f64,
    view_h: f64,
    contour: &FluidContour,
    anim_mode: AnimationMode,
    model: &ControlsModel,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    let pts = contour.sample_polygon(view_w, view_h);
    if pts.len() < 3 {
        return;
    }
    let bg_alpha = contour.surface_alpha(anim_mode);
    if bg_alpha <= 0.01 {
        return;
    }

    // 1. Bottom-right fluid AMOLED black membrane welded to bottom + right edges.
    cr.save().ok();
    cr.new_path();
    cr.move_to(pts[0].x, pts[0].y);
    for pt in &pts[1..] {
        cr.line_to(pt.x, pt.y);
    }
    cr.close_path();
    cr.set_source_rgba(0.0, 0.0, 0.0, bg_alpha);
    let _ = cr.fill_preserve();
    cr.clip();

    let alpha = contour.content_opacity() * bg_alpha;
    if alpha <= 0.02 {
        cr.restore().ok();
        return;
    }

    let (accent, dark_ink) = resolve_wallpaper_accent(model.accent_rgb);
    let surface_base = (
        0.075 + accent.0 * 0.045,
        0.075 + accent.1 * 0.045,
        0.085 + accent.2 * 0.045,
    );
    let surface_hover = (
        0.125 + accent.0 * 0.065,
        0.125 + accent.1 * 0.065,
        0.135 + accent.2 * 0.065,
    );

    let px = (view_w - PANEL_W).round();
    let py = (view_h - PANEL_H).round();
    let pad = 14.0;
    let inner_x = px + pad;
    let inner_w = PANEL_W - pad * 2.0; // 288 px

    // 2. 2×2 Quick Toggle Grid (Matte wallpaper-tinted dark -> Solid wallpaper accent when active).
    let gap = 8.0;
    let tile_w = ((inner_w - gap) * 0.5).floor(); // 140 px
    let tile_h = 56.0;
    let row1_y = py + pad;
    let row2_y = row1_y + tile_h + gap;

    let wifi_sub = if !model.wifi_enabled {
        "Off"
    } else {
        model.wifi_ssid.as_deref().unwrap_or("Disconnected")
    };
    draw_toggle_tile(
        cr,
        RectF { x: inner_x, y: row1_y, w: tile_w, h: tile_h },
        "Wi-Fi",
        wifi_sub,
        model.wifi_enabled,
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        HitTarget::Wifi,
        hits,
        draw_wifi_icon,
    );

    let bt_sub = if !model.bt_enabled {
        "Off"
    } else {
        model.bt_device.as_deref().unwrap_or("On")
    };
    draw_toggle_tile(
        cr,
        RectF { x: inner_x + tile_w + gap, y: row1_y, w: tile_w, h: tile_h },
        "Bluetooth",
        bt_sub,
        model.bt_enabled,
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        HitTarget::Bluetooth,
        hits,
        draw_bluetooth_icon,
    );

    draw_toggle_tile(
        cr,
        RectF { x: inner_x, y: row2_y, w: tile_w, h: tile_h },
        "Night Light",
        if model.night_light { "4200K" } else { "Off" },
        model.night_light,
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        HitTarget::NightLight,
        hits,
        draw_night_light_icon,
    );

    draw_toggle_tile(
        cr,
        RectF { x: inner_x + tile_w + gap, y: row2_y, w: tile_w, h: tile_h },
        "Window",
        if model.active_floating { "Floating" } else { "Tiled" },
        model.active_floating,
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        HitTarget::Floating,
        hits,
        draw_layout_icon,
    );

    // 3. Two Tactile Full-Capsule Sliders filled with the active wallpaper accent.
    let slider_h = 38.0;
    let vol_y = row2_y + tile_h + 12.0;
    let bright_y = vol_y + slider_h + 8.0;

    draw_slider_pill(
        cr,
        RectF { x: inner_x, y: vol_y, w: inner_w, h: slider_h },
        if model.volume_muted {
            "Muted".into()
        } else {
            format!("{}%", model.volume_percent)
        },
        if model.volume_muted {
            0.0
        } else {
            model.volume_percent as f64 / 100.0
        },
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        Some(HitTarget::VolumeMute),
        HitTarget::VolumeTrack,
        hits,
        |cr, cx, cy, rgba| draw_speaker_icon(cr, cx, cy, model.volume_muted, rgba),
    );

    draw_slider_pill(
        cr,
        RectF { x: inner_x, y: bright_y, w: inner_w, h: slider_h },
        format!("{}%", model.brightness_percent),
        model.brightness_percent as f64 / 100.0,
        accent,
        dark_ink,
        surface_base,
        surface_hover,
        alpha,
        pointer_xy,
        None,
        HitTarget::BrightnessTrack,
        hits,
        draw_sun_icon,
    );

    // 4. Compact Battery & Inline Power Footer.
    let footer_y = bright_y + slider_h + 12.0;
    let footer_h = 38.0;
    if !model.power_expanded {
        let pwr_w = 38.0;
        let bat_w = inner_w - pwr_w - 8.0;
        let bat_rect = RectF { x: inner_x, y: footer_y, w: bat_w, h: footer_h };
        rounded_rect_path(cr, bat_rect.x, bat_rect.y, bat_rect.w, bat_rect.h, 19.0);
        cr.set_source_rgba(surface_base.0, surface_base.1, surface_base.2, alpha);
        let _ = cr.fill();

        let bat_rgb = model.battery_color();
        draw_battery_glyph(
            cr,
            bat_rect.x + 15.0,
            bat_rect.y + bat_rect.h * 0.5,
            model.battery_percent,
            bat_rgb,
            alpha,
        );
        let pct_text = format!("{}%", model.battery_percent);
        draw_pango_text(
            cr,
            &pct_text,
            bat_rect.x + 47.0,
            bat_rect.y + 11.0,
            44.0,
            "Inter SemiBold 9.5",
            pango::Alignment::Left,
            (0.95, 0.95, 0.97, alpha),
        );
        if model.battery_charging {
            draw_pango_text(
                cr,
                "Charging",
                bat_rect.x + 88.0,
                bat_rect.y + 11.5,
                110.0,
                "Inter Medium 8.5",
                pango::Alignment::Left,
                (0.58, 0.60, 0.66, alpha),
            );
        }

        let pwr_rect = RectF {
            x: inner_x + bat_w + 8.0,
            y: footer_y,
            w: pwr_w,
            h: footer_h,
        };
        hits.targets.push((HitTarget::PowerToggle, pwr_rect));
        let pwr_hov = pointer_xy.is_some_and(|(mx, my)| pwr_rect.contains(mx, my));
        rounded_rect_path(cr, pwr_rect.x, pwr_rect.y, pwr_rect.w, pwr_rect.h, 19.0);
        let bg = if pwr_hov { surface_hover } else { surface_base };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
        let _ = cr.fill();
        draw_power_icon(
            cr,
            pwr_rect.x + pwr_rect.w * 0.5,
            pwr_rect.y + pwr_rect.h * 0.5,
            (0.92, 0.92, 0.95, alpha),
        );
    } else {
        // Inline 4 power actions + circular cancel button.
        let cancel_w = 38.0;
        let btn_gap = 6.0;
        let action_w = ((inner_w - cancel_w - btn_gap * 4.0) / 4.0).floor();
        let actions = [
            (PowerAction::Lock, "Lock"),
            (PowerAction::Suspend, "Sleep"),
            (PowerAction::Reboot, "Reboot"),
            (PowerAction::PowerOff, "Off"),
        ];
        for (idx, (act, label)) in actions.iter().enumerate() {
            let bx = inner_x + idx as f64 * (action_w + btn_gap);
            let rect = RectF { x: bx, y: footer_y, w: action_w, h: footer_h };
            hits.targets.push((HitTarget::PowerAction(*act), rect));
            let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
            let armed = model.confirm_power == Some(*act);
            rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 19.0);
            if armed {
                cr.set_source_rgba(1.0, 0.27, 0.23, (if hov { 1.0 } else { 0.90 }) * alpha);
            } else {
                let bg = if hov { surface_hover } else { surface_base };
                cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
            }
            let _ = cr.fill();
            draw_pango_text(
                cr,
                if armed { "Confirm" } else { label },
                rect.x + 2.0,
                rect.y + 12.0,
                rect.w - 4.0,
                "Inter SemiBold 8.5",
                pango::Alignment::Center,
                (0.97, 0.97, 0.99, alpha),
            );
        }

        let cancel_x = inner_x + inner_w - cancel_w;
        let cancel_rect = RectF { x: cancel_x, y: footer_y, w: cancel_w, h: footer_h };
        hits.targets.push((HitTarget::PowerCancel, cancel_rect));
        let cancel_hov = pointer_xy.is_some_and(|(mx, my)| cancel_rect.contains(mx, my));
        rounded_rect_path(
            cr,
            cancel_rect.x,
            cancel_rect.y,
            cancel_rect.w,
            cancel_rect.h,
            19.0,
        );
        let bg = if cancel_hov { surface_hover } else { surface_base };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "×",
            cancel_rect.x,
            cancel_rect.y + 7.0,
            cancel_rect.w,
            "Inter Medium 13",
            pango::Alignment::Center,
            (0.85, 0.85, 0.90, alpha),
        );
    }

    cr.restore().ok();
}

fn resolve_wallpaper_accent(rgb: (f64, f64, f64)) -> ((f64, f64, f64), bool) {
    let (mut r, mut g, mut b) = (
        rgb.0.clamp(0.0, 1.0),
        rgb.1.clamp(0.0, 1.0),
        rgb.2.clamp(0.0, 1.0),
    );
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    // Gently lift very dark wallpaper colors so solid pills pop cleanly on #000000 AMOLED
    // while preserving the exact wallpaper hue.
    if luma < 0.34 {
        let lift = (0.36 / luma.max(0.08)).min(1.85);
        r = (r * lift).min(1.0);
        g = (g * lift).min(1.0);
        b = (b * lift).min(1.0);
    }
    let final_luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    ((r, g, b), final_luma > 0.58)
}

type IconDrawer = fn(&cairo::Context, f64, f64, (f64, f64, f64, f64));

#[allow(clippy::too_many_arguments)]
fn draw_toggle_tile(
    cr: &cairo::Context,
    rect: RectF,
    title: &str,
    subtitle: &str,
    active: bool,
    accent: (f64, f64, f64),
    dark_ink: bool,
    surface_base: (f64, f64, f64),
    surface_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    target: HitTarget,
    hits: &mut ControlsHitMap,
    draw_icon: IconDrawer,
) {
    hits.targets.push((target, rect));
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));

    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 16.0);
    if active {
        let boost = if hovered { 1.08 } else { 1.0 };
        cr.set_source_rgba(
            (accent.0 * boost).min(1.0),
            (accent.1 * boost).min(1.0),
            (accent.2 * boost).min(1.0),
            alpha,
        );
    } else {
        let bg = if hovered { surface_hover } else { surface_base };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
    }
    let _ = cr.fill();

    // Subtle circular icon medallion for crisp optical anchoring.
    let badge_cx = (rect.x + 24.0).round();
    let badge_cy = (rect.y + rect.h * 0.5).round();
    cr.arc(badge_cx, badge_cy, 15.0, 0.0, 2.0 * PI);
    if active {
        if dark_ink {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.10 * alpha);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * alpha);
        }
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.06 * alpha);
    }
    let _ = cr.fill();

    let icon_rgba = if active {
        if dark_ink {
            (0.04, 0.04, 0.05, alpha)
        } else {
            (0.98, 0.98, 1.0, alpha)
        }
    } else {
        (0.88, 0.88, 0.92, alpha)
    };
    draw_icon(cr, badge_cx, badge_cy, icon_rgba);

    draw_pango_text(
        cr,
        title,
        rect.x + 46.0,
        rect.y + 12.0,
        rect.w - 54.0,
        "Inter SemiBold 9",
        pango::Alignment::Left,
        if active {
            if dark_ink {
                (0.04, 0.04, 0.05, alpha)
            } else {
                (0.98, 0.98, 1.0, alpha)
            }
        } else {
            (0.95, 0.95, 0.97, alpha)
        },
    );
    draw_pango_text(
        cr,
        subtitle,
        rect.x + 46.0,
        rect.y + 29.0,
        rect.w - 54.0,
        "Inter Medium 8",
        pango::Alignment::Left,
        if active {
            if dark_ink {
                (0.18, 0.18, 0.22, alpha)
            } else {
                (0.86, 0.88, 0.92, 0.85 * alpha)
            }
        } else {
            (0.54, 0.54, 0.60, alpha)
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_slider_pill<F>(
    cr: &cairo::Context,
    rect: RectF,
    value_text: String,
    fraction: f64,
    accent: (f64, f64, f64),
    dark_ink: bool,
    surface_base: (f64, f64, f64),
    surface_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    icon_target: Option<HitTarget>,
    track_target: HitTarget,
    hits: &mut ControlsHitMap,
    draw_icon: F,
) where
    F: FnOnce(&cairo::Context, f64, f64, (f64, f64, f64, f64)),
{
    let icon_zone_w = rect.h;
    let track_rect = RectF {
        x: rect.x + if icon_target.is_some() { icon_zone_w } else { 0.0 },
        y: rect.y,
        w: rect.w - if icon_target.is_some() { icon_zone_w } else { 0.0 },
        h: rect.h,
    };
    if let Some(it) = icon_target {
        hits.targets.push((
            it,
            RectF {
                x: rect.x,
                y: rect.y,
                w: icon_zone_w,
                h: rect.h,
            },
        ));
    }
    hits.targets.push((track_target, track_rect));
    match track_target {
        HitTarget::VolumeTrack => hits.vol_track = Some(track_rect),
        HitTarget::BrightnessTrack => hits.bright_track = Some(track_rect),
        _ => {}
    }

    let radius = rect.h * 0.5;
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
    cr.save().ok();
    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, radius);
    let bg = if hovered { surface_hover } else { surface_base };
    cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
    let _ = cr.fill_preserve();
    cr.clip();

    // Solid wallpaper accent capsule fill.
    let frac = fraction.clamp(0.0, 1.0);
    let fill_w = if frac > 0.005 {
        (rect.h + (rect.w - rect.h) * frac).round()
    } else {
        0.0
    };
    if fill_w > 1.0 {
        rounded_rect_path(cr, rect.x, rect.y, fill_w, rect.h, radius);
        cr.set_source_rgba(accent.0, accent.1, accent.2, alpha);
        let _ = cr.fill();
    }

    let icon_on_fill = fill_w >= rect.h * 0.7;
    let icon_rgba = if icon_on_fill && dark_ink {
        (0.04, 0.04, 0.05, alpha)
    } else if icon_on_fill {
        (0.98, 0.98, 1.0, alpha)
    } else {
        (0.90, 0.90, 0.94, alpha)
    };
    draw_icon(cr, rect.x + radius, rect.y + radius, icon_rgba);

    let val_on_fill = fill_w >= rect.w - 38.0;
    let val_rgba = if val_on_fill && dark_ink {
        (0.06, 0.06, 0.08, alpha)
    } else if val_on_fill {
        (0.98, 0.98, 1.0, alpha)
    } else {
        (0.74, 0.76, 0.82, alpha)
    };
    draw_pango_text(
        cr,
        &value_text,
        rect.x + rect.w - 64.0,
        rect.y + 11.0,
        50.0,
        "Inter SemiBold 8.8",
        pango::Alignment::Right,
        val_rgba,
    );
    cr.restore().ok();
}

// ── Crisp Cairo Vector Icons (zero emoji / missing-glyph boxes) ──────────────

fn draw_wifi_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.85);
    cr.set_line_cap(cairo::LineCap::Round);
    let base_y = cy + 5.0;
    cr.arc(cx, base_y, 1.5, 0.0, 2.0 * PI);
    let _ = cr.fill();
    for r in [4.8, 8.2, 11.6] {
        cr.new_sub_path();
        cr.arc(cx, base_y, r, -PI * 0.77, -PI * 0.23);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

fn draw_bluetooth_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.75);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 3.6, cy - 3.2);
    cr.line_to(cx + 3.8, cy + 3.2);
    cr.line_to(cx, cy + 6.6);
    cr.line_to(cx, cy - 6.6);
    cr.line_to(cx + 3.8, cy - 3.2);
    cr.line_to(cx - 3.6, cy + 3.2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_night_light_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.arc(cx, cy, 6.2, 0.35 * PI, 1.65 * PI);
    cr.arc_negative(cx + 2.8, cy - 1.4, 5.0, 1.45 * PI, 0.55 * PI);
    cr.close_path();
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_layout_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.75);
    rounded_rect_path(cr, cx - 6.5, cy - 5.5, 13.0, 11.0, 2.5);
    let _ = cr.stroke();
    cr.move_to(cx, cy - 5.5);
    cr.line_to(cx, cy + 5.5);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_speaker_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    muted: bool,
    rgba: (f64, f64, f64, f64),
) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 7.0, cy - 2.5);
    cr.line_to(cx - 3.5, cy - 2.5);
    cr.line_to(cx + 0.5, cy - 6.0);
    cr.line_to(cx + 0.5, cy + 6.0);
    cr.line_to(cx - 3.5, cy + 2.5);
    cr.line_to(cx - 7.0, cy + 2.5);
    cr.close_path();
    let _ = cr.fill();

    if muted {
        cr.move_to(cx + 3.5, cy - 3.0);
        cr.line_to(cx + 8.5, cy + 3.0);
        cr.move_to(cx + 8.5, cy - 3.0);
        cr.line_to(cx + 3.5, cy + 3.0);
        let _ = cr.stroke();
    } else {
        cr.new_sub_path();
        cr.arc(cx + 1.0, cy, 4.2, -0.35 * PI, 0.35 * PI);
        let _ = cr.stroke();
        cr.new_sub_path();
        cr.arc(cx + 1.0, cy, 7.2, -0.35 * PI, 0.35 * PI);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

fn draw_sun_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.arc(cx, cy, 3.8, 0.0, 2.0 * PI);
    let _ = cr.fill();
    for i in 0..8 {
        let ang = i as f64 * PI / 4.0;
        cr.move_to(cx + ang.cos() * 6.0, cy + ang.sin() * 6.0);
        cr.line_to(cx + ang.cos() * 8.2, cy + ang.sin() * 8.2);
    }
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_battery_glyph(
    cr: &cairo::Context,
    x: f64,
    cy: f64,
    percent: u8,
    rgb: (f64, f64, f64),
    alpha: f64,
) {
    let w = 22.0;
    let h = 12.0;
    let y = (cy - h * 0.5).round();
    cr.save().ok();
    rounded_rect_path(cr, x, y, w, h, 3.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * alpha);
    cr.set_line_width(1.4);
    let _ = cr.stroke();

    // Terminal nub
    cr.rectangle(x + w + 1.5, cy - 2.5, 2.0, 5.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * alpha);
    let _ = cr.fill();

    // Fill proportional to percentage
    let inner_w = ((w - 4.0) * (percent.min(100) as f64 / 100.0)).max(2.0);
    rounded_rect_path(cr, x + 2.0, y + 2.0, inner_w, h - 4.0, 1.5);
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.95 * alpha);
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_power_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.8);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_sub_path();
    cr.arc(cx, cy + 0.5, 6.2, -0.32 * PI, 1.32 * PI);
    let _ = cr.stroke();
    cr.move_to(cx, cy - 7.0);
    cr.line_to(cx, cy - 1.0);
    let _ = cr.stroke();
    cr.restore().ok();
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

thread_local! {
    static CRISP_FONT_OPTS: cairo::FontOptions = {
        let mut opts = cairo::FontOptions::new().expect("cairo font options");
        opts.set_antialias(cairo::Antialias::Gray);
        opts.set_hint_style(cairo::HintStyle::Full);
        opts.set_hint_metrics(cairo::HintMetrics::On);
        opts
    };
}

#[allow(clippy::too_many_arguments)]
fn draw_pango_text(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    max_w: f64,
    font_desc: &str,
    align: pango::Alignment,
    rgba: (f64, f64, f64, f64),
) {
    let layout = pangocairo::functions::create_layout(cr);
    CRISP_FONT_OPTS.with(|opts| {
        pangocairo::functions::context_set_font_options(&layout.context(), Some(opts));
    });
    layout.set_font_description(Some(&pango::FontDescription::from_string(font_desc)));
    layout.set_text(text);
    layout.set_width((max_w.round() * pango::SCALE as f64) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_single_paragraph_mode(true);
    layout.set_alignment(align);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
}
