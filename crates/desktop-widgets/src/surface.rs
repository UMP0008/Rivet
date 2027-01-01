//! `Layer::Bottom` AMOLED Desktop Widgets canvas.
//! Sits cleanly on your wallpaper behind all application windows, masks its Wayland
//! input region strictly to placed widgets (100% pass-through everywhere else), and
//! supports smooth dragging, S/M/L sizing, live wallpaper accent, and Edit Mode.

use crate::model::{
    DesktopWidgetKind, DesktopWidgetsLayout, PlacedDesktopWidget, WidgetAlign, WidgetSize,
    WidgetStyle,
};
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerMotion, GestureClick, GestureDrag,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use rivet_core::config::parse_hex_rgb;
use rivet_services::media::{MediaCommand, MediaPlaybackStatus, MediaSnapshot};
use rivet_services::sysmon::SysResourceSampler;
use rivet_services::weather::{WeatherKind, WeatherSnapshot};
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::Path;
use std::rc::Rc;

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
enum WidgetHit {
    ResizeHandle(u64),
    Remove(u64),
    AddKind(DesktopWidgetKind),
    OpenMaker,
    DoneEdit,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    Body(u64),
}

#[derive(Clone, Copy, Debug)]
enum DragAction {
    Move { id: u64, start_x: f64, start_y: f64 },
    Resize { id: u64, start_w: f64, start_h: f64 },
}

type MediaCallback = Rc<dyn Fn(MediaCommand)>;
type SecondaryClickCallback = Rc<dyn Fn(f64, f64)>;

struct WidgetsRuntime {
    layout: DesktopWidgetsLayout,
    edit_mode: bool,
    accent_rgb: (f64, f64, f64),
    weather: Option<WeatherSnapshot>,
    media: Option<MediaSnapshot>,
    art_pixbuf: Option<Pixbuf>,
    loaded_art_url: Option<String>,
    battery_pct: u8,
    battery_charging: bool,
    sys_sampler: SysResourceSampler,
    pointer_xy: Option<(f64, f64)>,
    drag_action: Option<DragAction>,
    hits: Vec<(WidgetHit, RectF)>,
    input_rects: Vec<RectF>,
    input_region_applied: bool,
    mon_w: f64,
    mon_h: f64,
    on_media: Option<MediaCallback>,
    on_secondary_click: Option<SecondaryClickCallback>,
}

impl WidgetsRuntime {
    fn save(&self) {
        let _ = self.layout.save();
    }
}

#[derive(Clone)]
pub struct DesktopWidgetsSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<WidgetsRuntime>>,
}

impl DesktopWidgetsSurface {
    pub fn mount(app: &Application) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Desktop Widgets")
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("rivet-transparent");

        window.init_layer_shell();
        window.set_namespace(Some("rivet-desktop-widgets"));
        window.set_layer(Layer::Bottom);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);

        let (mon_w, mon_h) = gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_then(|obj| obj.downcast::<gdk::Monitor>().ok())
            .map(|m| {
                let g = m.geometry();
                (g.width().max(640), g.height().max(480))
            })
            .unwrap_or((1920, 1080));
        window.set_default_size(mon_w, mon_h);

        let area = DrawingArea::new();
        area.set_content_width(mon_w);
        area.set_content_height(mon_h);
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let layout = DesktopWidgetsLayout::load();
        let enabled = layout.enabled;
        let runtime = Rc::new(RefCell::new(WidgetsRuntime {
            layout,
            edit_mode: false,
            accent_rgb: (0.85, 0.47, 0.27),
            weather: None,
            media: None,
            art_pixbuf: None,
            loaded_art_url: None,
            battery_pct: 100,
            battery_charging: false,
            sys_sampler: SysResourceSampler::default(),
            pointer_xy: None,
            drag_action: None,
            hits: Vec::new(),
            input_rects: Vec::new(),
            input_region_applied: false,
            mon_w: mon_w as f64,
            mon_h: mon_h as f64,
            on_media: None,
            on_secondary_click: None,
        }));

        let this = Self {
            window: window.clone(),
            area: area.clone(),
            runtime: runtime.clone(),
        };

        // Draw function
        let rt_draw = runtime.clone();
        let win_draw = window.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            rt.mon_w = w as f64;
            rt.mon_h = h as f64;
            let mut hits = Vec::new();
            let mut rects = Vec::new();
            draw_widgets_canvas(cr, w as f64, h as f64, &mut rt, &mut hits, &mut rects);
            rt.hits = hits;
            if !rt.input_region_applied
                || rects.len() != rt.input_rects.len()
                || rects.iter().zip(rt.input_rects.iter()).any(|(a, b)| {
                    (a.x - b.x).abs() > 1.0
                        || (a.y - b.y).abs() > 1.0
                        || (a.w - b.w).abs() > 1.0
                        || (a.h - b.h).abs() > 1.0
                })
            {
                rt.input_rects = rects.clone();
                if apply_input_regions(&win_draw, &rects) {
                    rt.input_region_applied = true;
                }
            }
        });

        // Motion hover
        let motion = EventControllerMotion::new();
        let rt_m = runtime.clone();
        let area_m = area.clone();
        motion.connect_motion(move |_, x, y| {
            let mut rt = rt_m.borrow_mut();
            rt.pointer_xy = Some((x, y));
            let over_resize = rt
                .hits
                .iter()
                .any(|(h, r)| matches!(h, WidgetHit::ResizeHandle(_)) && r.contains(x, y));
            let over_btn = rt.hits.iter().any(|(h, r)| {
                !matches!(h, WidgetHit::Body(_) | WidgetHit::ResizeHandle(_)) && r.contains(x, y)
            });
            if over_resize {
                area_m.set_cursor_from_name(Some("nwse-resize"));
            } else if over_btn {
                area_m.set_cursor_from_name(Some("pointer"));
            } else if rt.hits.iter().any(|(_, r)| r.contains(x, y)) {
                area_m.set_cursor_from_name(Some("grab"));
            } else {
                area_m.set_cursor_from_name(None);
            }
            if rt.edit_mode {
                area_m.queue_draw();
            }
        });
        area.add_controller(motion);

        // Left-clicks handle media/edit controls; right-clicks forward to the desktop context menu.
        let click = GestureClick::new();
        click.set_button(0);
        let rt_c = runtime.clone();
        let area_c = area.clone();
        click.connect_pressed(move |g, _, x, y| {
            let button = g.current_button();
            if button == gdk::BUTTON_SECONDARY {
                let cb = rt_c.borrow().on_secondary_click.clone();
                if let Some(cb) = cb {
                    cb(x, y);
                }
                return;
            }
            if button != gdk::BUTTON_PRIMARY {
                return;
            }
            let hit = {
                let rt = rt_c.borrow();
                rt.hits
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(h, _)| *h)
            };
            let Some(hit) = hit else {
                return;
            };
            match hit {
                WidgetHit::DoneEdit => {
                    rt_c.borrow_mut().edit_mode = false;
                    area_c.queue_draw();
                }
                WidgetHit::OpenMaker => {
                    let bin = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(|d| d.join("rivet-settings")))
                        .filter(|p| p.is_file())
                        .unwrap_or_else(|| std::path::PathBuf::from("rivet-settings"));
                    std::thread::spawn(move || {
                        let _ = std::process::Command::new(bin)
                            .env("RIVET_SETTINGS_PAGE", "widgets")
                            .status();
                    });
                }
                WidgetHit::AddKind(kind) => {
                    let mut rt = rt_c.borrow_mut();
                    let (mw, mh) = (rt.mon_w, rt.mon_h);
                    rt.layout.add_widget(kind, mw, mh);
                    rt.save();
                    drop(rt);
                    area_c.queue_draw();
                }
                WidgetHit::Remove(id) => {
                    let mut rt = rt_c.borrow_mut();
                    if rt.layout.remove_widget(id) {
                        rt.save();
                    }
                    drop(rt);
                    area_c.queue_draw();
                }
                WidgetHit::ResizeHandle(_) => {}
                WidgetHit::MediaPrev => {
                    if let Some(ref cb) = rt_c.borrow().on_media {
                        cb(MediaCommand::Previous);
                    }
                }
                WidgetHit::MediaPlayPause => {
                    if let Some(ref cb) = rt_c.borrow().on_media {
                        cb(MediaCommand::PlayPause);
                    }
                }
                WidgetHit::MediaNext => {
                    if let Some(ref cb) = rt_c.borrow().on_media {
                        cb(MediaCommand::Next);
                    }
                }
                WidgetHit::Body(_) => {}
            }
        });
        area.add_controller(click);

        // Smooth drag-to-reposition & free-form corner drag-to-resize
        let drag = GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let rt_d1 = runtime.clone();
        drag.connect_drag_begin(move |_, x, y| {
            let mut rt = rt_d1.borrow_mut();
            if let Some((WidgetHit::ResizeHandle(id), _)) = rt
                .hits
                .iter()
                .find(|(h, r)| matches!(h, WidgetHit::ResizeHandle(_)) && r.contains(x, y))
                && let Some(w) = rt.layout.widgets.iter().find(|w| w.id == *id)
            {
                let (cur_w, cur_h) = w.effective_dimensions();
                rt.drag_action = Some(DragAction::Resize {
                    id: *id,
                    start_w: cur_w,
                    start_h: cur_h,
                });
                return;
            }
            // Don't start dragging if pressing a control button
            let on_btn = rt
                .hits
                .iter()
                .any(|(h, r)| !matches!(h, WidgetHit::Body(_)) && r.contains(x, y));
            if on_btn {
                rt.drag_action = None;
                return;
            }
            if let Some((WidgetHit::Body(id), _)) = rt
                .hits
                .iter()
                .find(|(h, r)| matches!(h, WidgetHit::Body(_)) && r.contains(x, y))
                && let Some(w) = rt.layout.widgets.iter().find(|w| w.id == *id)
            {
                rt.drag_action = Some(DragAction::Move {
                    id: *id,
                    start_x: w.x,
                    start_y: w.y,
                });
            }
        });
        let rt_d2 = runtime.clone();
        let area_d2 = area.clone();
        drag.connect_drag_update(move |_, dx, dy| {
            let mut rt = rt_d2.borrow_mut();
            let Some(action) = rt.drag_action else {
                return;
            };
            let (mw, mh) = (rt.mon_w, rt.mon_h);
            match action {
                DragAction::Move {
                    id,
                    start_x,
                    start_y,
                } => {
                    if let Some(w) = rt.layout.widgets.iter_mut().find(|w| w.id == id) {
                        let (ww, wh) = w.effective_dimensions();
                        let nx = ((start_x + dx) / 12.0).round() * 12.0;
                        let ny = ((start_y + dy) / 12.0).round() * 12.0;
                        w.x = nx.clamp(16.0, (mw - ww - 16.0).max(16.0));
                        w.y = ny.clamp(56.0, (mh - wh - 24.0).max(56.0));
                        drop(rt);
                        area_d2.queue_draw();
                    }
                }
                DragAction::Resize {
                    id,
                    start_w,
                    start_h,
                } => {
                    if let Some(w) = rt.layout.widgets.iter_mut().find(|w| w.id == id) {
                        let nw = (((start_w + dx) / 4.0).round() * 4.0).clamp(140.0, 680.0);
                        let nh = (((start_h + dy) / 4.0).round() * 4.0).clamp(64.0, 520.0);
                        w.style.custom_w = Some(nw);
                        w.style.custom_h = Some(nh);
                        drop(rt);
                        area_d2.queue_draw();
                    }
                }
            }
        });
        let rt_d3 = runtime.clone();
        drag.connect_drag_end(move |_, _, _| {
            let mut rt = rt_d3.borrow_mut();
            if rt.drag_action.take().is_some() {
                rt.save();
            }
        });
        area.add_controller(drag);

        // Low-overhead 15s clock/telemetry refresh (0% idle CPU)
        let area_t = area.clone();
        let win_t = window.clone();
        glib::timeout_add_seconds_local(15, move || {
            if win_t.is_visible() {
                area_t.queue_draw();
            }
            glib::ControlFlow::Continue
        });

        window.set_visible(enabled);
        this
    }

    pub fn set_media_command_handler(&self, cb: impl Fn(MediaCommand) + 'static) {
        self.runtime.borrow_mut().on_media = Some(Rc::new(cb));
    }

    pub fn set_secondary_click_handler(&self, cb: impl Fn(f64, f64) + 'static) {
        self.runtime.borrow_mut().on_secondary_click = Some(Rc::new(cb));
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.runtime.borrow_mut().accent_rgb = (
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        );
        self.area.queue_draw();
    }

    pub fn set_weather(&self, snap: WeatherSnapshot) {
        self.runtime.borrow_mut().weather = Some(snap);
        self.area.queue_draw();
    }

    pub fn set_media(&self, snap: Option<MediaSnapshot>) {
        let mut rt = self.runtime.borrow_mut();
        let wanted_art = snap.as_ref().and_then(|m| m.art_path.clone());
        if rt.loaded_art_url != wanted_art {
            rt.loaded_art_url = wanted_art.clone();
            rt.art_pixbuf = wanted_art.and_then(|u| {
                let p = u.strip_prefix("file://").unwrap_or(&u);
                if Path::new(p).exists() {
                    Pixbuf::from_file_at_scale(p, 96, 96, true).ok()
                } else {
                    None
                }
            });
        }
        rt.media = snap;
        drop(rt);
        self.area.queue_draw();
    }

    pub fn set_battery(&self, pct: u8, charging: bool) {
        let mut rt = self.runtime.borrow_mut();
        rt.battery_pct = pct;
        rt.battery_charging = charging;
        drop(rt);
        self.area.queue_draw();
    }

    pub fn toggle_enabled(&self) {
        let mut rt = self.runtime.borrow_mut();
        rt.layout.enabled = !rt.layout.enabled;
        let show = rt.layout.enabled;
        if !show {
            rt.edit_mode = false;
        }
        rt.input_region_applied = false;
        rt.save();
        drop(rt);
        self.window.set_visible(show);
        if show {
            self.area.queue_draw();
        }
    }

    pub fn toggle_edit_mode(&self) {
        let mut rt = self.runtime.borrow_mut();
        if !rt.layout.enabled {
            rt.layout.enabled = true;
            rt.save();
            self.window.set_visible(true);
        }
        rt.edit_mode = !rt.edit_mode;
        rt.input_region_applied = false;
        drop(rt);
        self.area.queue_draw();
    }

    pub fn reload_layout(&self) {
        let fresh = DesktopWidgetsLayout::load();
        let show = fresh.enabled;
        {
            let mut rt = self.runtime.borrow_mut();
            rt.layout = fresh;
            rt.input_region_applied = false;
        }
        self.window.set_visible(show);
        if show {
            self.area.queue_draw();
        }
    }
}

fn apply_input_regions(win: &ApplicationWindow, rects: &[RectF]) -> bool {
    let Some(surface) = win.surface() else {
        return false;
    };
    let region = cairo::Region::create();
    for r in rects {
        let _ = region.union_rectangle(&cairo::RectangleInt::new(
            r.x.floor() as i32,
            r.y.floor() as i32,
            r.w.ceil().max(1.0) as i32,
            r.h.ceil().max(1.0) as i32,
        ));
    }
    surface.set_input_region(&region);
    true
}

fn draw_widgets_canvas(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    rt: &mut WidgetsRuntime,
    hits: &mut Vec<(WidgetHit, RectF)>,
    input_rects: &mut Vec<RectF>,
) {
    let accent = calibrate_accent(rt.accent_rgb);
    let edit_mode = rt.edit_mode;
    let pointer = rt.pointer_xy;
    let widgets: Vec<PlacedDesktopWidget> = rt.layout.widgets.clone();

    let sys_snap = if widgets.iter().any(|w| {
        matches!(
            w.kind,
            DesktopWidgetKind::Telemetry | DesktopWidgetKind::Custom
        )
    }) {
        Some(rt.sys_sampler.sample_if_stale())
    } else {
        None
    };

    for widget in &widgets {
        let (ww, wh) = widget.effective_dimensions();
        let rect = RectF {
            x: widget.x,
            y: widget.y,
            w: ww,
            h: wh,
        };
        input_rects.push(rect);

        let st = &widget.style;
        let w_accent = st
            .accent_override
            .as_deref()
            .map(|h| parse_hex_rgb(h, accent))
            .unwrap_or(accent);
        let text_rgb = parse_hex_rgb(&st.text_color, (0.97, 0.97, 1.0));
        let bg_rgb = parse_hex_rgb(&st.bg_color, (0.035, 0.035, 0.045));
        let bg_a = st.bg_opacity.clamp(0.0, 1.0);
        let radius = st.corner_radius.clamp(0.0, 36.0);

        // Optional soft drop shadow
        let shadow = st.shadow_strength.clamp(0.0, 1.0);
        if shadow > 0.01 && bg_a > 0.02 {
            for step in (1..=4).rev() {
                let spread = step as f64 * 3.5;
                let alpha = (shadow * 0.14) / (step as f64 * 0.75);
                rounded_rect_path(
                    cr,
                    rect.x - spread * 0.35,
                    rect.y + spread * 0.65,
                    rect.w + spread * 0.7,
                    rect.h + spread * 0.7,
                    radius + spread * 0.3,
                );
                cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
                let _ = cr.fill();
            }
        }

        // Solid or two-tone gradient background
        if bg_a > 0.005 {
            rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, radius);
            if st.bg_gradient_enabled {
                let bg2 = parse_hex_rgb(&st.bg_color_2, (0.085, 0.085, 0.13));
                let rad = st.bg_gradient_angle.to_radians();
                let cx = rect.x + rect.w * 0.5;
                let cy = rect.y + rect.h * 0.5;
                let half_diag = (rect.w * rect.w + rect.h * rect.h).sqrt() * 0.5;
                let dx = rad.cos() * half_diag;
                let dy = rad.sin() * half_diag;
                let grad = cairo::LinearGradient::new(cx - dx, cy - dy, cx + dx, cy + dy);
                grad.add_color_stop_rgba(0.0, bg_rgb.0, bg_rgb.1, bg_rgb.2, bg_a);
                grad.add_color_stop_rgba(1.0, bg2.0, bg2.1, bg2.2, bg_a);
                let _ = cr.set_source(&grad);
            } else {
                cr.set_source_rgba(bg_rgb.0, bg_rgb.1, bg_rgb.2, bg_a);
            }
            let _ = cr.fill();
        }

        // Optional crisp border stroke
        let bw = st.border_width.clamp(0.0, 6.0);
        let ba = st.border_opacity.clamp(0.0, 1.0);
        if bw > 0.05 && ba > 0.01 {
            let brgb = parse_hex_rgb(&st.border_color, (1.0, 1.0, 1.0));
            let inset = bw * 0.5;
            rounded_rect_path(
                cr,
                rect.x + inset,
                rect.y + inset,
                (rect.w - bw).max(4.0),
                (rect.h - bw).max(4.0),
                (radius - inset).max(0.0),
            );
            cr.set_source_rgba(brgb.0, brgb.1, brgb.2, ba);
            cr.set_line_width(bw);
            let _ = cr.stroke();
        }

        match widget.kind {
            DesktopWidgetKind::Clock => {
                draw_clock_widget(cr, rect, widget.size, st, text_rgb, w_accent)
            }
            DesktopWidgetKind::Weather => {
                draw_weather_widget(cr, rect, rt.weather.as_ref(), st, text_rgb, w_accent)
            }
            DesktopWidgetKind::Media => draw_media_widget(
                cr,
                rect,
                rt.media.as_ref(),
                rt.art_pixbuf.as_ref(),
                w_accent,
                hits,
            ),
            DesktopWidgetKind::Calendar => draw_calendar_widget(cr, rect, w_accent),
            DesktopWidgetKind::Notes => {
                draw_notes_widget(cr, rect, &rt.layout.note_text, st, text_rgb, w_accent)
            }
            DesktopWidgetKind::Telemetry => draw_telemetry_widget(
                cr,
                rect,
                sys_snap,
                rt.battery_pct,
                rt.battery_charging,
                w_accent,
            ),
            DesktopWidgetKind::Custom => draw_custom_widget(
                cr,
                rect,
                st,
                text_rgb,
                w_accent,
                rt.weather.as_ref(),
                rt.media.as_ref(),
                sys_snap,
                rt.battery_pct,
                rt.battery_charging,
            ),
        }

        if edit_mode {
            // Subtle accent outline in Edit Mode + live WxH badge + Remove + free-form corner resize grip
            rounded_rect_path(
                cr,
                rect.x + 1.0,
                rect.y + 1.0,
                rect.w - 2.0,
                rect.h - 2.0,
                radius.max(4.0),
            );
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.55);
            cr.set_line_width(1.5);
            let _ = cr.stroke();

            // Live pixel dimension readout badge (top-left)
            let dim_lbl = format!("{}×{}", rect.w.round() as i32, rect.h.round() as i32);
            rounded_rect_path(cr, rect.x + 8.0, rect.y + 8.0, 62.0, 18.0, 6.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.72);
            let _ = cr.fill();
            draw_text(
                cr,
                &dim_lbl,
                rect.x + 8.0,
                rect.y + 10.0,
                62.0,
                "Inter SemiBold 7.8",
                pango::Alignment::Center,
                (0.95, 0.96, 1.0, 0.92),
            );

            let rm_r = RectF {
                x: rect.x + rect.w - 28.0,
                y: rect.y + 8.0,
                w: 20.0,
                h: 20.0,
            };
            let grip_r = RectF {
                x: rect.x + rect.w - 24.0,
                y: rect.y + rect.h - 24.0,
                w: 24.0,
                h: 24.0,
            };
            hits.push((WidgetHit::Remove(widget.id), rm_r));
            hits.push((WidgetHit::ResizeHandle(widget.id), grip_r));

            rounded_rect_path(cr, rm_r.x, rm_r.y, rm_r.w, rm_r.h, 10.0);
            cr.set_source_rgba(0.95, 0.30, 0.28, 0.85);
            let _ = cr.fill();
            draw_text(
                cr,
                "×",
                rm_r.x,
                rm_r.y + 1.5,
                rm_r.w,
                "Inter Bold 10",
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.98),
            );

            // Bottom-right free-form corner drag-resize handle
            cr.save().ok();
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_width(2.0);
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.92);
            let gx = rect.x + rect.w - 7.0;
            let gy = rect.y + rect.h - 7.0;
            cr.move_to(gx - 10.0, gy);
            cr.line_to(gx, gy - 10.0);
            cr.move_to(gx - 5.0, gy);
            cr.line_to(gx, gy - 5.0);
            let _ = cr.stroke();
            cr.restore().ok();
        }

        hits.push((WidgetHit::Body(widget.id), rect));
    }

    // Floating Edit Mode Add-Widget Bar at bottom-center
    if edit_mode {
        let bar_w = 720.0_f64.min(w - 40.0);
        let bar_h = 46.0;
        let bar_x = ((w - bar_w) * 0.5).round();
        let bar_y = (h - bar_h - 32.0).round();
        let bar_r = RectF {
            x: bar_x,
            y: bar_y,
            w: bar_w,
            h: bar_h,
        };
        input_rects.push(bar_r);

        rounded_rect_path(cr, bar_x, bar_y, bar_w, bar_h, 23.0);
        cr.set_source_rgba(0.04, 0.04, 0.055, 0.94);
        let _ = cr.fill();

        let mut cx = bar_x + 10.0;
        let btn_h = 30.0;
        let by = bar_y + (bar_h - btn_h) * 0.5;
        for &kind in DesktopWidgetKind::ALL {
            let bw = 74.0;
            let r = RectF {
                x: cx,
                y: by,
                w: bw,
                h: btn_h,
            };
            hits.push((WidgetHit::AddKind(kind), r));
            let hov = pointer.is_some_and(|(mx, my)| r.contains(mx, my));
            rounded_rect_path(cr, r.x, r.y, r.w, r.h, 15.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, if hov { 0.16 } else { 0.08 });
            let _ = cr.fill();
            draw_text(
                cr,
                &format!("+ {}", kind.label()),
                r.x,
                r.y + 7.5,
                r.w,
                "Inter Medium 8",
                pango::Alignment::Center,
                (0.94, 0.95, 0.98, 0.95),
            );
            cx += bw + 5.0;
        }

        let maker_r = RectF {
            x: bar_x + bar_w - 142.0,
            y: by,
            w: 66.0,
            h: btn_h,
        };
        hits.push((WidgetHit::OpenMaker, maker_r));
        rounded_rect_path(cr, maker_r.x, maker_r.y, maker_r.w, maker_r.h, 15.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
        let _ = cr.fill();
        draw_text(
            cr,
            "Maker",
            maker_r.x,
            maker_r.y + 7.5,
            maker_r.w,
            "Inter SemiBold 8.2",
            pango::Alignment::Center,
            (0.95, 0.96, 0.99, 0.96),
        );

        let done_r = RectF {
            x: bar_x + bar_w - 70.0,
            y: by,
            w: 60.0,
            h: btn_h,
        };
        hits.push((WidgetHit::DoneEdit, done_r));
        rounded_rect_path(cr, done_r.x, done_r.y, done_r.w, done_r.h, 15.0);
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95);
        let _ = cr.fill();
        draw_text(
            cr,
            "Done",
            done_r.x,
            done_r.y + 7.5,
            done_r.w,
            "Inter SemiBold 8.5",
            pango::Alignment::Center,
            (0.05, 0.05, 0.06, 0.98),
        );
    }
}

fn draw_clock_widget(
    cr: &cairo::Context,
    r: RectF,
    size: WidgetSize,
    st: &WidgetStyle,
    text_rgb: (f64, f64, f64),
    accent: (f64, f64, f64),
) {
    let now = glib::DateTime::now_local().ok();
    let time_s = now
        .as_ref()
        .and_then(|d| d.format("%I:%M").ok())
        .map(|s| s.trim_start_matches('0').to_string())
        .unwrap_or_else(|| "12:00".into());
    let ampm = now
        .as_ref()
        .and_then(|d| d.format("%p").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let date_s = now
        .as_ref()
        .and_then(|d| d.format("%A, %b %-d").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let fam = if st.font_family.trim().is_empty() {
        "Inter Display"
    } else {
        st.font_family.trim()
    };
    let sc = st.font_scale.clamp(0.7, 1.8);
    let base_pt = match size {
        WidgetSize::Small => 26.0,
        WidgetSize::Medium => 36.0,
        WidgetSize::Large => 48.0,
    };
    let font = format!("{fam} Bold {:.0}", (base_pt * sc).round());
    let date_font = format!("{fam} Medium {:.1}", (9.5 * sc).clamp(7.5, 18.0));
    let y_off = match size {
        WidgetSize::Small => 14.0,
        WidgetSize::Medium => 18.0,
        WidgetSize::Large => 20.0,
    };
    let align = to_pango_align(st.align);
    draw_text(
        cr,
        &time_s,
        r.x + 20.0,
        r.y + y_off,
        r.w - 40.0,
        &font,
        align,
        (text_rgb.0, text_rgb.1, text_rgb.2, 0.98),
    );
    if st.align == WidgetAlign::Left {
        draw_text(
            cr,
            &ampm,
            r.x + r.w - 58.0,
            r.y + y_off + 14.0,
            40.0,
            "Inter SemiBold 10",
            pango::Alignment::Right,
            (accent.0, accent.1, accent.2, 0.95),
        );
    }
    draw_text(
        cr,
        &date_s,
        r.x + 20.0,
        r.y + r.h - 28.0,
        r.w - 40.0,
        &date_font,
        align,
        (
            text_rgb.0 * 0.72,
            text_rgb.1 * 0.72,
            text_rgb.2 * 0.76,
            0.92,
        ),
    );
}

fn draw_weather_widget(
    cr: &cairo::Context,
    r: RectF,
    wx: Option<&WeatherSnapshot>,
    st: &WidgetStyle,
    text_rgb: (f64, f64, f64),
    accent: (f64, f64, f64),
) {
    let fam = if st.font_family.trim().is_empty() {
        "Inter"
    } else {
        st.font_family.trim()
    };
    let sc = st.font_scale.clamp(0.7, 1.8);
    if let Some(wx) = wx {
        draw_weather_glyph(cr, r.x + 36.0, r.y + r.h * 0.5, 16.0, wx.kind);
        draw_text(
            cr,
            &wx.temp,
            r.x + 66.0,
            r.y + 18.0,
            r.w - 82.0,
            &format!("{fam} Bold {:.0}", (24.0 * sc).round()),
            pango::Alignment::Left,
            (text_rgb.0, text_rgb.1, text_rgb.2, 0.98),
        );
        let sub = if wx.location.is_empty() {
            wx.condition.clone()
        } else {
            format!("{} · {}", wx.condition, wx.location)
        };
        draw_text(
            cr,
            &sub,
            r.x + 66.0,
            r.y + r.h - 32.0,
            r.w - 82.0,
            &format!("{fam} Medium {:.1}", (9.0 * sc).clamp(7.5, 16.0)),
            pango::Alignment::Left,
            (
                text_rgb.0 * 0.72,
                text_rgb.1 * 0.74,
                text_rgb.2 * 0.78,
                0.90,
            ),
        );
    } else {
        draw_text(
            cr,
            "Weather",
            r.x + 20.0,
            r.y + 24.0,
            r.w - 40.0,
            &format!("{fam} SemiBold 12"),
            pango::Alignment::Left,
            (accent.0, accent.1, accent.2, 0.95),
        );
        draw_text(
            cr,
            "Syncing local forecast...",
            r.x + 20.0,
            r.y + 48.0,
            r.w - 40.0,
            &format!("{fam} Medium 9"),
            pango::Alignment::Left,
            (0.66, 0.68, 0.74, 0.85),
        );
    }
}

fn draw_media_widget(
    cr: &cairo::Context,
    r: RectF,
    media: Option<&MediaSnapshot>,
    art: Option<&Pixbuf>,
    accent: (f64, f64, f64),
    hits: &mut Vec<(WidgetHit, RectF)>,
) {
    let art_sz = (r.h - 24.0).clamp(48.0, 76.0);
    let ax = r.x + 14.0;
    let ay = r.y + (r.h - art_sz) * 0.5;
    cr.save().ok();
    rounded_rect_path(cr, ax, ay, art_sz, art_sz, 12.0);
    cr.clip();
    if let Some(pb) = art {
        cr.translate(ax, ay);
        cr.scale(
            art_sz / pb.width().max(1) as f64,
            art_sz / pb.height().max(1) as f64,
        );
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint();
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.24);
        cr.rectangle(ax, ay, art_sz, art_sz);
        let _ = cr.fill();
    }
    cr.restore().ok();

    let tx = ax + art_sz + 14.0;
    let tw = (r.w - art_sz - 40.0).max(60.0);
    if let Some(m) = media {
        draw_text(
            cr,
            &m.title,
            tx,
            r.y + 14.0,
            tw,
            "Inter SemiBold 10.5",
            pango::Alignment::Left,
            (0.97, 0.97, 1.0, 0.98),
        );
        draw_text(
            cr,
            &m.artist,
            tx,
            r.y + 34.0,
            tw,
            "Inter Medium 8.5",
            pango::Alignment::Left,
            (0.66, 0.68, 0.74, 0.90),
        );

        let cy = r.y + r.h - 22.0;
        let prev_r = RectF {
            x: tx,
            y: cy - 12.0,
            w: 26.0,
            h: 24.0,
        };
        let play_r = RectF {
            x: tx + 32.0,
            y: cy - 12.0,
            w: 28.0,
            h: 24.0,
        };
        let next_r = RectF {
            x: tx + 66.0,
            y: cy - 12.0,
            w: 26.0,
            h: 24.0,
        };
        hits.push((WidgetHit::MediaPrev, prev_r));
        hits.push((WidgetHit::MediaPlayPause, play_r));
        hits.push((WidgetHit::MediaNext, next_r));

        draw_text(
            cr,
            "Prev",
            prev_r.x,
            cy - 7.0,
            prev_r.w,
            "Inter Medium 8",
            pango::Alignment::Left,
            (0.76, 0.78, 0.84, 0.90),
        );
        draw_text(
            cr,
            if m.status == MediaPlaybackStatus::Playing {
                "Pause"
            } else {
                "Play"
            },
            play_r.x,
            cy - 7.0,
            play_r.w + 8.0,
            "Inter SemiBold 8.2",
            pango::Alignment::Left,
            (accent.0, accent.1, accent.2, 0.98),
        );
        draw_text(
            cr,
            "Next",
            next_r.x + 6.0,
            cy - 7.0,
            next_r.w,
            "Inter Medium 8",
            pango::Alignment::Left,
            (0.76, 0.78, 0.84, 0.90),
        );
    } else {
        draw_text(
            cr,
            "Now Playing",
            tx,
            r.y + 22.0,
            tw,
            "Inter SemiBold 10.5",
            pango::Alignment::Left,
            (0.86, 0.88, 0.92, 0.90),
        );
        draw_text(
            cr,
            "Nothing playing",
            tx,
            r.y + 42.0,
            tw,
            "Inter Medium 8.5",
            pango::Alignment::Left,
            (0.56, 0.58, 0.64, 0.85),
        );
    }
}

fn draw_calendar_widget(cr: &cairo::Context, r: RectF, accent: (f64, f64, f64)) {
    let Some(now) = glib::DateTime::now_local().ok() else {
        return;
    };
    let month_title = now
        .format("%B %Y")
        .map(|s| s.to_string())
        .unwrap_or_default();
    let today = now.day_of_month();
    let year = now.year();
    let month = now.month();

    draw_text(
        cr,
        &month_title,
        r.x + 18.0,
        r.y + 16.0,
        r.w - 36.0,
        "Inter SemiBold 11",
        pango::Alignment::Left,
        (0.97, 0.97, 1.0, 0.96),
    );

    let cell_w = (r.w - 32.0) / 7.0;
    let headers = ["M", "T", "W", "T", "F", "S", "S"];
    for (i, d) in headers.iter().enumerate() {
        draw_text(
            cr,
            d,
            r.x + 16.0 + i as f64 * cell_w,
            r.y + 44.0,
            cell_w,
            "Inter SemiBold 8",
            pango::Alignment::Center,
            (0.54, 0.56, 0.62, 0.90),
        );
    }

    let first_dow = glib::DateTime::from_local(year, month, 1, 12, 0, 0.0)
        .map(|d| (d.day_of_week() - 1).max(0) as usize)
        .unwrap_or(0);
    let days_in_month = days_in_ym(year, month);
    let row_h = (r.h - 74.0) / 6.0;

    for day in 1..=days_in_month {
        let idx = first_dow + (day - 1) as usize;
        let col = idx % 7;
        let row = idx / 7;
        let cx = r.x + 16.0 + col as f64 * cell_w;
        let cy = r.y + 66.0 + row as f64 * row_h;
        if day == today {
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95);
            cr.new_sub_path();
            cr.arc(cx + cell_w * 0.5, cy + 8.0, 11.0, 0.0, 2.0 * PI);
            let _ = cr.fill();
            draw_text(
                cr,
                &day.to_string(),
                cx,
                cy + 1.0,
                cell_w,
                "Inter Bold 8.5",
                pango::Alignment::Center,
                (0.05, 0.05, 0.07, 0.98),
            );
        } else {
            draw_text(
                cr,
                &day.to_string(),
                cx,
                cy + 1.0,
                cell_w,
                "Inter Medium 8.5",
                pango::Alignment::Center,
                (0.84, 0.86, 0.90, 0.88),
            );
        }
    }
}

fn days_in_ym(year: i32, month: i32) -> i32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

fn draw_notes_widget(
    cr: &cairo::Context,
    r: RectF,
    fallback_text: &str,
    st: &WidgetStyle,
    text_rgb: (f64, f64, f64),
    accent: (f64, f64, f64),
) {
    let fam = if st.font_family.trim().is_empty() {
        "Inter"
    } else {
        st.font_family.trim()
    };
    let sc = st.font_scale.clamp(0.7, 1.8);
    let title = if st.custom_title.trim().is_empty() || st.custom_title == "Custom Widget" {
        "Quick Note"
    } else {
        st.custom_title.trim()
    };
    let body = if st.custom_body.trim().is_empty() || st.custom_body.starts_with("{time} · {temp}")
    {
        fallback_text
    } else {
        st.custom_body.trim()
    };
    let align = to_pango_align(st.align);
    draw_text(
        cr,
        title,
        r.x + 18.0,
        r.y + 16.0,
        r.w - 36.0,
        &format!("{fam} SemiBold {:.1}", (10.0 * sc).clamp(8.0, 20.0)),
        align,
        (accent.0, accent.1, accent.2, 0.95),
    );
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&pango::FontDescription::from_string(&format!(
        "{fam} Regular {:.1}",
        (9.5 * sc).clamp(8.0, 22.0)
    ))));
    layout.set_text(body);
    layout.set_width(((r.w - 36.0) * pango::SCALE as f64) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_alignment(align);
    cr.set_source_rgba(text_rgb.0, text_rgb.1, text_rgb.2, 0.90);
    cr.move_to(r.x + 18.0, r.y + 42.0);
    pangocairo::functions::show_layout(cr, &layout);
}

#[allow(clippy::too_many_arguments)]
fn draw_custom_widget(
    cr: &cairo::Context,
    r: RectF,
    st: &WidgetStyle,
    text_rgb: (f64, f64, f64),
    accent: (f64, f64, f64),
    wx: Option<&WeatherSnapshot>,
    media: Option<&MediaSnapshot>,
    sys: Option<rivet_services::sysmon::SysResourceSnapshot>,
    bat_pct: u8,
    charging: bool,
) {
    let fam = if st.font_family.trim().is_empty() {
        "Inter"
    } else {
        st.font_family.trim()
    };
    let sc = st.font_scale.clamp(0.7, 1.8);
    let align = to_pango_align(st.align);

    let expanded_title = expand_widget_tokens(&st.custom_title, wx, media, sys, bat_pct, charging);
    let expanded_body = expand_widget_tokens(&st.custom_body, wx, media, sys, bat_pct, charging);

    let pad = st.padding.clamp(6.0, 40.0);
    let weight = if st.font_weight.trim().is_empty() {
        "Medium"
    } else {
        st.font_weight.trim()
    };
    let text_alpha = st.text_opacity.clamp(0.2, 1.0);
    let mut body_y = r.y + pad;
    if !expanded_title.trim().is_empty() {
        draw_text(
            cr,
            &expanded_title,
            r.x + pad,
            r.y + pad - 2.0,
            (r.w - pad * 2.0).max(20.0),
            &format!("{fam} SemiBold {:.1}", (10.5 * sc).clamp(8.0, 24.0)),
            align,
            (accent.0, accent.1, accent.2, text_alpha),
        );
        body_y = r.y + pad + (24.0 * sc).min(40.0);
    }

    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&pango::FontDescription::from_string(&format!(
        "{fam} {weight} {:.1}",
        (12.5 * sc).clamp(8.5, 36.0)
    ))));
    if st.letter_spacing.abs() > 0.05 {
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrInt::new_letter_spacing(
            (st.letter_spacing * pango::SCALE as f64).round() as i32,
        ));
        layout.set_attributes(Some(&attrs));
    }
    let spacing_px = ((st.line_height.clamp(0.9, 2.0) - 1.0) * 14.0 * sc).max(0.0);
    layout.set_spacing((spacing_px * pango::SCALE as f64) as i32);
    layout.set_text(&expanded_body);
    layout.set_width(((r.w - pad * 2.0).max(20.0) * pango::SCALE as f64) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_alignment(align);
    cr.set_source_rgba(text_rgb.0, text_rgb.1, text_rgb.2, text_alpha);
    cr.move_to(r.x + pad, body_y);
    pangocairo::functions::show_layout(cr, &layout);
}

fn expand_widget_tokens(
    template: &str,
    wx: Option<&WeatherSnapshot>,
    media: Option<&MediaSnapshot>,
    sys: Option<rivet_services::sysmon::SysResourceSnapshot>,
    bat_pct: u8,
    charging: bool,
) -> String {
    let now = glib::DateTime::now_local().ok();
    let time12 = now
        .as_ref()
        .and_then(|d| d.format("%I:%M %p").ok())
        .map(|s| s.trim_start_matches('0').to_string())
        .unwrap_or_else(|| "12:00".into());
    let time24 = now
        .as_ref()
        .and_then(|d| d.format("%H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00:00".into());
    let date = now
        .as_ref()
        .and_then(|d| d.format("%A, %b %-d").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let temp = wx.map(|w| w.temp.as_str()).unwrap_or("--°");
    let weather = wx.map(|w| w.condition.as_str()).unwrap_or("Offline");
    let city = wx.map(|w| w.location.as_str()).unwrap_or("");
    let cpu = sys
        .map(|s| format!("{}%", s.cpu_percent))
        .unwrap_or_else(|| "0%".into());
    let ram = sys
        .map(|s| format!("{:.0}%", s.ram_percent))
        .unwrap_or_else(|| "0%".into());
    let battery = if charging {
        format!("{bat_pct}%+")
    } else {
        format!("{bat_pct}%")
    };
    let song = media.map(|m| m.title.as_str()).unwrap_or("Nothing playing");
    let artist = media.map(|m| m.artist.as_str()).unwrap_or("");

    template
        .replace("{time}", &time12)
        .replace("{time24}", &time24)
        .replace("{date}", &date)
        .replace("{temp}", temp)
        .replace("{weather}", weather)
        .replace("{city}", city)
        .replace("{cpu}", &cpu)
        .replace("{ram}", &ram)
        .replace("{battery}", &battery)
        .replace("{song}", song)
        .replace("{artist}", artist)
}

fn to_pango_align(a: WidgetAlign) -> pango::Alignment {
    match a {
        WidgetAlign::Left => pango::Alignment::Left,
        WidgetAlign::Center => pango::Alignment::Center,
        WidgetAlign::Right => pango::Alignment::Right,
    }
}

fn draw_telemetry_widget(
    cr: &cairo::Context,
    r: RectF,
    sys: Option<rivet_services::sysmon::SysResourceSnapshot>,
    bat_pct: u8,
    charging: bool,
    accent: (f64, f64, f64),
) {
    draw_text(
        cr,
        "System",
        r.x + 18.0,
        r.y + 14.0,
        r.w - 36.0,
        "Inter SemiBold 10",
        pango::Alignment::Left,
        (accent.0, accent.1, accent.2, 0.95),
    );
    let (cpu, ram) = sys
        .map(|s| {
            (
                format!("{}%", s.cpu_percent),
                format!("{:.0}%", s.ram_percent),
            )
        })
        .unwrap_or_else(|| ("—".into(), "—".into()));
    let bat = if charging {
        format!("{bat_pct}%+")
    } else {
        format!("{bat_pct}%")
    };

    let col_w = (r.w - 36.0) / 3.0;
    for (i, (lbl, val)) in [("CPU", cpu), ("RAM", ram), ("Battery", bat)]
        .iter()
        .enumerate()
    {
        let cx = r.x + 18.0 + i as f64 * col_w;
        draw_text(
            cr,
            val,
            cx,
            r.y + 40.0,
            col_w,
            "Inter Bold 14",
            pango::Alignment::Left,
            (0.96, 0.97, 1.0, 0.96),
        );
        draw_text(
            cr,
            lbl,
            cx,
            r.y + 66.0,
            col_w,
            "Inter Medium 8.2",
            pango::Alignment::Left,
            (0.60, 0.62, 0.68, 0.90),
        );
    }
}

fn draw_weather_glyph(cr: &cairo::Context, cx: f64, cy: f64, r: f64, kind: WeatherKind) {
    cr.save().ok();
    cr.set_line_cap(cairo::LineCap::Round);
    match kind {
        WeatherKind::Clear => {
            cr.set_source_rgba(1.0, 0.80, 0.36, 0.98);
            cr.new_sub_path();
            cr.arc(cx, cy, r * 0.54, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        WeatherKind::PartlyCloudy => {
            cr.set_source_rgba(1.0, 0.78, 0.34, 0.95);
            cr.new_sub_path();
            cr.arc(cx - r * 0.25, cy - r * 0.22, r * 0.40, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(0.92, 0.94, 0.98, 0.96);
            cr.new_sub_path();
            cr.arc(cx + r * 0.05, cy + r * 0.14, r * 0.38, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.42, cy + r * 0.22, r * 0.28, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.30, cy + r * 0.22, r * 0.26, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        WeatherKind::Cloudy | WeatherKind::Fog => {
            cr.set_source_rgba(0.86, 0.88, 0.94, 0.94);
            cr.new_sub_path();
            cr.arc(cx - r * 0.12, cy - r * 0.04, r * 0.42, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.32, cy + r * 0.08, r * 0.32, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.48, cy + r * 0.10, r * 0.28, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        WeatherKind::Rain | WeatherKind::Storm | WeatherKind::Snow => {
            cr.set_source_rgba(0.84, 0.88, 0.95, 0.94);
            cr.new_sub_path();
            cr.arc(cx - r * 0.10, cy - r * 0.22, r * 0.36, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.30, cy - r * 0.12, r * 0.28, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.42, cy - r * 0.10, r * 0.24, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(0.45, 0.74, 1.0, 0.95);
            cr.set_line_width(1.6);
            for dx in [-0.28, 0.04, 0.34] {
                cr.move_to(cx + r * dx, cy + r * 0.24);
                cr.line_to(cx + r * (dx - 0.10), cy + r * 0.62);
                let _ = cr.stroke();
            }
        }
    }
    cr.restore().ok();
}

fn calibrate_accent(rgb: (f64, f64, f64)) -> (f64, f64, f64) {
    let (r, g, b) = (
        rgb.0.clamp(0.0, 1.0),
        rgb.1.clamp(0.0, 1.0),
        rgb.2.clamp(0.0, 1.0),
    );
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta < 1e-4 {
        return (0.90, 0.90, 0.94);
    }
    let s = (delta / (1.0 - (2.0 * l - 1.0).abs()) * 1.3).clamp(0.54, 0.84);
    let tl = l.clamp(0.48, 0.64);
    let h = if (max - r).abs() < 1e-5 {
        ((g - b) / delta).rem_euclid(6.0) / 6.0
    } else if (max - g).abs() < 1e-5 {
        ((b - r) / delta + 2.0) / 6.0
    } else {
        ((r - g) / delta + 4.0) / 6.0
    };
    let q = if tl < 0.5 {
        tl * (1.0 + s)
    } else {
        tl + s - tl * s
    };
    let p = 2.0 * tl - q;
    let f = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(1.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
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
