//! Empty-desktop right-click context menu rendered with Rivet's borderless
//! Snell's Law hollow liquid glass + TIR inner-light engine.
//!
//! Uses two layer-shell surfaces so app windows and desktop widgets are untouched:
//! - `catcher` (`Layer::Background`): captures right-clicks on empty desktop only.
//! - `menu_win` (`Layer::Top`): hidden when closed (0% idle CPU); renders the floating
//!   liquid glass menu card when open.

use gtk::cairo;
use gtk::gdk;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureClick,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_ui::liquid_glass::{
    BgPixelBuffer, HollowGlassParams, InnerLight, draw_hollow_liquid_glass_pill_with_lights,
};
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

const MENU_WIDTH: f64 = 236.0;
const MENU_PAD: f64 = 8.0;
const ROW_HEIGHT: f64 = 34.0;
const SEP_SPACE: f64 = 9.0;
const MARGIN_PX: f64 = 14.0;
const OUTER_RADIUS: f64 = 18.0;
const ROW_RADIUS: f64 = 12.0;
const ANIM_DURATION_SECS: f64 = 0.19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopMenuAction {
    OpenTerminal,
    OpenFiles,
    OpenAppFinder,
    OpenWallpapers,
    EditWidgets,
    ToggleWorkspaceMode,
    OpenSettings,
    LockScreen,
}

#[derive(Clone, Copy, Debug)]
struct MenuItemSpec {
    action: DesktopMenuAction,
    label: &'static str,
    shortcut: &'static str,
    group: u8,
}

const MENU_ITEMS: &[MenuItemSpec] = &[
    MenuItemSpec {
        action: DesktopMenuAction::OpenTerminal,
        label: "Open Terminal",
        shortcut: "Super+Q",
        group: 0,
    },
    MenuItemSpec {
        action: DesktopMenuAction::OpenFiles,
        label: "Open Files",
        shortcut: "Super+E",
        group: 0,
    },
    MenuItemSpec {
        action: DesktopMenuAction::OpenAppFinder,
        label: "Applications",
        shortcut: "Super",
        group: 0,
    },
    MenuItemSpec {
        action: DesktopMenuAction::OpenWallpapers,
        label: "Wallpapers",
        shortcut: "Super+Alt+W",
        group: 1,
    },
    MenuItemSpec {
        action: DesktopMenuAction::EditWidgets,
        label: "Edit Widgets",
        shortcut: "",
        group: 1,
    },
    MenuItemSpec {
        action: DesktopMenuAction::ToggleWorkspaceMode,
        label: "Tile / Float",
        shortcut: "Super+Alt+Shift+T",
        group: 1,
    },
    MenuItemSpec {
        action: DesktopMenuAction::OpenSettings,
        label: "Settings",
        shortcut: "",
        group: 2,
    },
    MenuItemSpec {
        action: DesktopMenuAction::LockScreen,
        label: "Lock Screen",
        shortcut: "Super+L",
        group: 2,
    },
];

fn compute_menu_height() -> f64 {
    let mut h = MENU_PAD * 2.0;
    let mut prev_group = MENU_ITEMS[0].group;
    for item in MENU_ITEMS {
        if item.group != prev_group {
            h += SEP_SPACE;
            prev_group = item.group;
        }
        h += ROW_HEIGHT;
    }
    h
}

fn row_y_offset(target_idx: usize) -> f64 {
    let mut y = MENU_PAD;
    let mut prev_group = MENU_ITEMS[0].group;
    for (idx, item) in MENU_ITEMS.iter().enumerate() {
        if item.group != prev_group {
            y += SEP_SPACE;
            prev_group = item.group;
        }
        if idx == target_idx {
            return y;
        }
        y += ROW_HEIGHT;
    }
    y
}

pub fn clamp_menu_origin(
    px: f64,
    py: f64,
    menu_w: f64,
    menu_h: f64,
    mon_w: f64,
    mon_h: f64,
    margin: f64,
) -> (f64, f64) {
    let max_x = (mon_w - menu_w - margin).max(margin);
    let max_y = (mon_h - menu_h - margin).max(margin);
    (px.clamp(margin, max_x), py.clamp(margin, max_y))
}

/// Reads `local <var_name> = "<value>"` from Hyprland's Lua config, falling back if absent.
pub fn read_hypr_program_var(raw: &str, var_name: &str, fallback: &str) -> String {
    let prefix = format!("local {var_name}");
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(&prefix)
            && rest.trim_start().starts_with('=')
            && let Some(eq_pos) = rest.find('=')
        {
            let rhs = rest[eq_pos + 1..].trim();
            if let Some(inner) = rhs
                .strip_prefix('"')
                .and_then(|s| s.split('"').next())
                .or_else(|| rhs.strip_prefix('\'').and_then(|s| s.split('\'').next()))
            {
                let clean = inner.trim();
                if !clean.is_empty() {
                    return clean.to_string();
                }
            }
        }
    }
    fallback.to_string()
}

pub fn load_hypr_program(var_name: &str, fallback: &str) -> String {
    let Some(home) = std::env::var_os("HOME") else {
        return fallback.to_string();
    };
    let path = PathBuf::from(home).join(".config/hypr/hyprland.lua");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return fallback.to_string();
    };
    read_hypr_program_var(&raw, var_name, fallback)
}

type ActionCallback = Rc<dyn Fn(DesktopMenuAction)>;

struct MenuRuntime {
    open: bool,
    menu_x: f64,
    menu_y: f64,
    origin_x: f64,
    origin_y: f64,
    menu_w: f64,
    menu_h: f64,
    mon_w: i32,
    mon_h: i32,
    hovered_idx: Option<usize>,
    hover_y: f64,
    hover_alpha: f64,
    last_tick: Instant,
    open_started: Instant,
    anim_progress: f64,
    tick_active: bool,
    animation_mode: AnimationMode,
    accent_rgb: (f64, f64, f64),
    glass_thickness: f64,
    glass_refraction: f64,
    glass_specular: f64,
    wallpaper_path: Option<PathBuf>,
    cached_bg: Option<(i32, i32, BgPixelBuffer)>,
    on_action: ActionCallback,
}

impl MenuRuntime {
    fn sync_from_config(&mut self, cfg: &RivetConfig) {
        self.animation_mode = cfg.animation_mode;
        self.glass_thickness = cfg.theme.glass_thickness;
        self.glass_refraction = cfg.theme.glass_refraction;
        self.glass_specular = cfg.theme.glass_specular;
    }

    fn ensure_bg_buffer(&mut self) {
        let target_w = self.mon_w.max(1);
        let target_h = self.mon_h.max(1);
        if self
            .cached_bg
            .as_ref()
            .is_some_and(|(w, h, _)| *w == target_w && *h == target_h)
        {
            return;
        }
        let Some(ref path) = self.wallpaper_path else {
            self.cached_bg = None;
            return;
        };
        self.cached_bg =
            build_bg_pixel_buffer(path, target_w, target_h).map(|buf| (target_w, target_h, buf));
    }

    fn hit_test_row(&self, x: f64, y: f64) -> Option<usize> {
        if x < self.menu_x + MENU_PAD || x > self.menu_x + self.menu_w - MENU_PAD {
            return None;
        }
        for idx in 0..MENU_ITEMS.len() {
            let ry = self.menu_y + row_y_offset(idx);
            if y >= ry && y <= ry + ROW_HEIGHT {
                return Some(idx);
            }
        }
        None
    }

    fn in_card(&self, x: f64, y: f64) -> bool {
        x >= self.menu_x
            && x <= self.menu_x + self.menu_w
            && y >= self.menu_y
            && y <= self.menu_y + self.menu_h
    }
}

fn build_bg_pixel_buffer(path: &Path, target_w: i32, target_h: i32) -> Option<BgPixelBuffer> {
    if !path.is_file() || target_w <= 0 || target_h <= 0 {
        return None;
    }
    let pb = Pixbuf::from_file(path).ok()?;
    let src_w = pb.width().max(1) as f64;
    let src_h = pb.height().max(1) as f64;
    let dst_w = target_w as f64;
    let dst_h = target_h as f64;
    let scale = (dst_w / src_w).max(dst_h / src_h);
    let draw_w = (src_w * scale).round().max(1.0) as i32;
    let draw_h = (src_h * scale).round().max(1.0) as i32;
    let scaled = pb.scale_simple(draw_w, draw_h, gtk::gdk_pixbuf::InterpType::Bilinear)?;

    let mut surf = cairo::ImageSurface::create(cairo::Format::ARgb32, target_w, target_h).ok()?;
    {
        let cr = cairo::Context::new(&surf).ok()?;
        let ox = ((dst_w - draw_w as f64) * 0.5).floor();
        let oy = ((dst_h - draw_h as f64) * 0.5).floor();
        gtk::gdk::prelude::GdkCairoContextExt::set_source_pixbuf(&cr, &scaled, ox, oy);
        let _ = cr.paint();
    }
    surf.flush();
    let stride = surf.stride();
    let data = surf.data().ok()?.to_vec();
    Some(BgPixelBuffer {
        w: target_w,
        h: target_h,
        stride,
        data,
    })
}

fn calibrate_accent(rgb: [u8; 3]) -> (f64, f64, f64) {
    let rf = rgb[0] as f64 / 255.0;
    let gf = rgb[1] as f64 / 255.0;
    let bf = rgb[2] as f64 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;
    if delta < 0.04 {
        return (0.76, 0.78, 0.86);
    }
    let s = delta / (1.0 - (2.0 * l - 1.0).abs()).max(1e-6);
    let mut h = if (max - rf).abs() < 1e-6 {
        ((gf - bf) / delta) % 6.0
    } else if (max - gf).abs() < 1e-6 {
        (bf - rf) / delta + 2.0
    } else {
        (rf - gf) / delta + 4.0
    };
    if h < 0.0 {
        h += 6.0;
    }
    let ts = (s * 1.35).clamp(0.54, 0.84);
    let tl = l.clamp(0.50, 0.68);
    let c = (1.0 - (2.0 * tl - 1.0).abs()) * ts;
    let x = c * (1.0 - ((h) % 2.0 - 1.0).abs());
    let m = tl - c * 0.5;
    let (r1, g1, b1) = match (h * 60.0) as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (
        (r1 + m).clamp(0.0, 1.0),
        (g1 + m).clamp(0.0, 1.0),
        (b1 + m).clamp(0.0, 1.0),
    )
}

#[derive(Clone)]
pub struct DesktopMenuSurface {
    _catcher: ApplicationWindow,
    menu_win: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<MenuRuntime>>,
}

impl DesktopMenuSurface {
    pub fn mount(
        app: &Application,
        config: Rc<RefCell<RivetConfig>>,
        on_action: impl Fn(DesktopMenuAction) + 'static,
    ) -> Self {
        let (mon_w, mon_h) = gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_then(|obj| obj.downcast::<gdk::Monitor>().ok())
            .map(|m| {
                let g = m.geometry();
                (g.width().max(640), g.height().max(480))
            })
            .unwrap_or((1920, 1080));

        // 1. Background catcher sits below all apps and below `rivet-desktop-widgets` (`Layer::Bottom`).
        let catcher = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Desktop Catcher")
            .decorated(false)
            .resizable(false)
            .build();
        catcher.add_css_class("rivet-backdrop");
        catcher.set_can_focus(false);
        catcher.init_layer_shell();
        catcher.set_namespace(Some("rivet-desktop-catcher"));
        catcher.set_layer(Layer::Background);
        catcher.set_keyboard_mode(KeyboardMode::None);
        catcher.set_exclusive_zone(-1);
        catcher.set_anchor(Edge::Top, true);
        catcher.set_anchor(Edge::Bottom, true);
        catcher.set_anchor(Edge::Left, true);
        catcher.set_anchor(Edge::Right, true);
        catcher.set_default_size(mon_w, mon_h);

        let catcher_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        catcher_box.set_hexpand(true);
        catcher_box.set_vexpand(true);
        catcher_box.set_size_request(mon_w, mon_h);
        catcher_box.set_can_focus(false);
        catcher_box.add_css_class("rivet-backdrop");
        catcher.set_child(Some(&catcher_box));

        // 2. Menu overlay sits on `Layer::Top`, hidden when closed (0% idle CPU).
        let menu_win = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Desktop Menu")
            .decorated(false)
            .resizable(false)
            .build();
        menu_win.add_css_class("rivet-backdrop");
        menu_win.init_layer_shell();
        menu_win.set_namespace(Some("rivet-desktop-menu"));
        menu_win.set_layer(Layer::Top);
        menu_win.set_keyboard_mode(KeyboardMode::OnDemand);
        menu_win.set_exclusive_zone(-1);
        menu_win.set_anchor(Edge::Top, true);
        menu_win.set_anchor(Edge::Bottom, true);
        menu_win.set_anchor(Edge::Left, true);
        menu_win.set_anchor(Edge::Right, true);
        menu_win.set_default_size(mon_w, mon_h);
        menu_win.set_visible(false);

        let area = DrawingArea::new();
        area.set_content_width(mon_w);
        area.set_content_height(mon_h);
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_focusable(true);
        menu_win.set_child(Some(&area));

        let init_cfg = config.borrow();
        let runtime = Rc::new(RefCell::new(MenuRuntime {
            open: false,
            menu_x: 0.0,
            menu_y: 0.0,
            origin_x: 0.0,
            origin_y: 0.0,
            menu_w: MENU_WIDTH,
            menu_h: compute_menu_height(),
            mon_w,
            mon_h,
            hovered_idx: None,
            hover_y: MENU_PAD,
            hover_alpha: 0.0,
            last_tick: Instant::now(),
            open_started: Instant::now(),
            anim_progress: 1.0,
            tick_active: false,
            animation_mode: init_cfg.animation_mode,
            accent_rgb: (0.85, 0.47, 0.27),
            glass_thickness: init_cfg.theme.glass_thickness,
            glass_refraction: init_cfg.theme.glass_refraction,
            glass_specular: init_cfg.theme.glass_specular,
            wallpaper_path: None,
            cached_bg: None,
            on_action: Rc::new(on_action),
        }));
        drop(init_cfg);

        let this = Self {
            _catcher: catcher.clone(),
            menu_win: menu_win.clone(),
            area: area.clone(),
            runtime: runtime.clone(),
        };

        // Draw menu overlay
        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            if !rt.open {
                return;
            }
            rt.mon_w = w.max(1);
            rt.mon_h = h.max(1);
            draw_desktop_menu(cr, &mut rt);
        });

        // Catcher clicks: right-click opens menu; left-click closes menu if open.
        let catcher_click = GestureClick::new();
        catcher_click.set_button(0);
        let this_catch = this.clone();
        catcher_click.connect_pressed(move |g, _, x, y| {
            let btn = g.current_button();
            if btn == gdk::BUTTON_SECONDARY {
                this_catch.open_at(x, y);
            } else if btn == gdk::BUTTON_PRIMARY {
                this_catch.close();
            }
        });
        catcher_box.add_controller(catcher_click);

        // Motion hover inside menu (smooth gliding liquid-glass pill + flowing TIR inner light)
        let motion = EventControllerMotion::new();
        let this_m = this.clone();
        motion.connect_motion(move |_, x, y| {
            let changed = {
                let mut rt = this_m.runtime.borrow_mut();
                if !rt.open {
                    return;
                }
                let next = rt.hit_test_row(x, y);
                if next != rt.hovered_idx {
                    if rt.hovered_idx.is_none()
                        && let Some(idx) = next
                    {
                        rt.hover_y = row_y_offset(idx);
                    }
                    rt.hovered_idx = next;
                    if next.is_some() {
                        this_m.area.set_cursor_from_name(Some("pointer"));
                    } else {
                        this_m.area.set_cursor_from_name(None);
                    }
                    true
                } else {
                    false
                }
            };
            if changed {
                this_m.ensure_ticking();
                this_m.area.queue_draw();
            }
        });
        let this_leave = this.clone();
        motion.connect_leave(move |_| {
            let changed = this_leave.runtime.borrow_mut().hovered_idx.take().is_some();
            if changed {
                this_leave.area.set_cursor_from_name(None);
                this_leave.ensure_ticking();
                this_leave.area.queue_draw();
            }
        });
        area.add_controller(motion);

        // Clicks inside menu overlay
        let menu_click = GestureClick::new();
        menu_click.set_button(0);
        let this_mc = this.clone();
        menu_click.connect_pressed(move |g, _, x, y| {
            let btn = g.current_button();
            if btn == gdk::BUTTON_PRIMARY {
                let (hit_action, in_card) = {
                    let rt = this_mc.runtime.borrow();
                    let action = rt.hit_test_row(x, y).map(|i| MENU_ITEMS[i].action);
                    (action, rt.in_card(x, y))
                };
                if let Some(action) = hit_action {
                    let cb = this_mc.runtime.borrow().on_action.clone();
                    this_mc.close();
                    cb(action);
                } else if !in_card {
                    this_mc.close();
                }
            } else if btn == gdk::BUTTON_SECONDARY {
                let in_card = this_mc.runtime.borrow().in_card(x, y);
                if !in_card {
                    this_mc.open_at(x, y);
                }
            }
        });
        area.add_controller(menu_click);

        // Keyboard navigation inside menu
        let key_ctrl = EventControllerKey::new();
        let this_k = this.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                this_k.close();
                glib::Propagation::Stop
            }
            gdk::Key::Down | gdk::Key::j => {
                {
                    let mut rt = this_k.runtime.borrow_mut();
                    let next = match rt.hovered_idx {
                        Some(i) => (i + 1) % MENU_ITEMS.len(),
                        None => 0,
                    };
                    if rt.hovered_idx.is_none() {
                        rt.hover_y = row_y_offset(next);
                    }
                    rt.hovered_idx = Some(next);
                }
                this_k.ensure_ticking();
                this_k.area.queue_draw();
                glib::Propagation::Stop
            }
            gdk::Key::Up | gdk::Key::k => {
                {
                    let mut rt = this_k.runtime.borrow_mut();
                    let next = match rt.hovered_idx {
                        Some(0) | None => MENU_ITEMS.len() - 1,
                        Some(i) => i - 1,
                    };
                    if rt.hovered_idx.is_none() {
                        rt.hover_y = row_y_offset(next);
                    }
                    rt.hovered_idx = Some(next);
                }
                this_k.ensure_ticking();
                this_k.area.queue_draw();
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                let action = this_k
                    .runtime
                    .borrow()
                    .hovered_idx
                    .map(|i| MENU_ITEMS[i].action);
                if let Some(action) = action {
                    let cb = this_k.runtime.borrow().on_action.clone();
                    this_k.close();
                    cb(action);
                } else {
                    this_k.close();
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        menu_win.add_controller(key_ctrl);

        catcher.present();
        this
    }

    fn ensure_ticking(&self) {
        let should_start = {
            let mut rt = self.runtime.borrow_mut();
            if rt.animation_mode == AnimationMode::Off {
                rt.anim_progress = 1.0;
                if let Some(idx) = rt.hovered_idx {
                    rt.hover_y = row_y_offset(idx);
                    rt.hover_alpha = 1.0;
                } else {
                    rt.hover_alpha = 0.0;
                }
                false
            } else if rt.tick_active {
                false
            } else {
                rt.tick_active = true;
                rt.last_tick = Instant::now();
                true
            }
        };
        if !should_start {
            return;
        }
        let rt_t = self.runtime.clone();
        let area_t = self.area.clone();
        self.area.add_tick_callback(move |_, _| {
            let mut rt = rt_t.borrow_mut();
            if !rt.open {
                rt.tick_active = false;
                return glib::ControlFlow::Break;
            }
            let now = Instant::now();
            let dt = now
                .saturating_duration_since(rt.last_tick)
                .as_secs_f64()
                .clamp(0.001, 0.05);
            rt.last_tick = now;

            let p = (rt.open_started.elapsed().as_secs_f64() / ANIM_DURATION_SECS).clamp(0.0, 1.0);
            rt.anim_progress = p;

            let target_alpha = if rt.hovered_idx.is_some() { 1.0 } else { 0.0 };
            let alpha_k = 1.0 - (-dt * 24.0).exp();
            rt.hover_alpha += (target_alpha - rt.hover_alpha) * alpha_k;
            if (target_alpha - rt.hover_alpha).abs() < 0.005 {
                rt.hover_alpha = target_alpha;
            }

            let mut hover_settled = (target_alpha - rt.hover_alpha).abs() < 0.005;
            if let Some(idx) = rt.hovered_idx {
                let target_y = row_y_offset(idx);
                let y_k = 1.0 - (-dt * 26.0).exp();
                rt.hover_y += (target_y - rt.hover_y) * y_k;
                if (target_y - rt.hover_y).abs() < 0.25 {
                    rt.hover_y = target_y;
                } else {
                    hover_settled = false;
                }
            }

            area_t.queue_draw();
            if p >= 1.0 && hover_settled {
                rt.tick_active = false;
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    pub fn open_at(&self, px: f64, py: f64) {
        {
            let mut rt = self.runtime.borrow_mut();
            let (mx, my) = clamp_menu_origin(
                px,
                py,
                rt.menu_w,
                rt.menu_h,
                rt.mon_w as f64,
                rt.mon_h as f64,
                MARGIN_PX,
            );
            rt.open = true;
            rt.menu_x = mx;
            rt.menu_y = my;
            // Anchor droplet bloom near the cursor click point inside the card bounds.
            rt.origin_x = px.clamp(mx + 18.0, mx + rt.menu_w - 18.0);
            rt.origin_y = py.clamp(my + 18.0, my + rt.menu_h - 18.0);
            rt.hovered_idx = None;
            rt.hover_alpha = 0.0;
            rt.open_started = Instant::now();
            rt.last_tick = Instant::now();
            rt.anim_progress = if rt.animation_mode == AnimationMode::Off {
                1.0
            } else {
                0.0
            };
        }

        self.menu_win.set_visible(true);
        self.menu_win.present();
        self.area.grab_focus();
        self.ensure_ticking();
        self.area.queue_draw();
    }

    pub fn close(&self) {
        let was_open = {
            let mut rt = self.runtime.borrow_mut();
            let prev = rt.open;
            rt.open = false;
            rt.hovered_idx = None;
            prev
        };
        if was_open {
            self.area.set_cursor_from_name(None);
            self.menu_win.set_visible(false);
        }
    }

    pub fn set_wallpaper(&self, path: Option<PathBuf>) {
        let mut rt = self.runtime.borrow_mut();
        if rt.wallpaper_path != path {
            rt.wallpaper_path = path;
            rt.cached_bg = None;
        }
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        let mut rt = self.runtime.borrow_mut();
        rt.accent_rgb = calibrate_accent(rgb);
        if rt.open {
            self.area.queue_draw();
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        let mut rt = self.runtime.borrow_mut();
        rt.sync_from_config(cfg);
        if rt.open {
            self.area.queue_draw();
        }
    }
}

fn draw_desktop_menu(cr: &cairo::Context, rt: &mut MenuRuntime) {
    rt.ensure_bg_buffer();
    let p = rt.anim_progress.clamp(0.0, 1.0);
    // Viscous liquid-drop spring bloom: gentle 1.2% overshoot settling smoothly into 1.0.
    let spring = if p >= 1.0 {
        1.0
    } else {
        1.0 - (-7.8 * p).exp() * (p * 4.4).cos()
    };
    let scale = 0.90 + 0.10 * spring;
    let alpha = (1.0 - (1.0 - p).powi(3)).clamp(0.0, 1.0);

    let (mx, my, mw, mh) = (rt.menu_x, rt.menu_y, rt.menu_w, rt.menu_h);
    let ox = rt.origin_x;
    let oy = rt.origin_y;

    cr.save().ok();
    cr.translate(ox, oy);
    cr.scale(scale, scale);
    cr.translate(-ox, -oy);

    // Subtle dark backing scrim inside the hollow drop for crisp legibility on bright wallpapers.
    rounded_rect_path(cr, mx, my, mw, mh, OUTER_RADIUS);
    cr.set_source_rgba(0.035, 0.04, 0.065, 0.28 * alpha);
    let _ = cr.fill();

    // Gliding inner light follows `hover_y` smoothly so TIR light flows along the curved border.
    let (ar, ag, ab) = rt.accent_rgb;
    let mut inner_lights = Vec::new();
    if rt.hover_alpha > 0.01 {
        let hy = rt.hover_y + ROW_HEIGHT * 0.5;
        inner_lights.push(InnerLight {
            x: mw * 0.36,
            y: hy,
            radius: 34.0,
            r: ar,
            g: ag,
            b: ab,
            intensity: 0.95 * rt.hover_alpha,
        });
    }

    let params = HollowGlassParams {
        thickness_px: (rt.glass_thickness * 0.65).clamp(8.0, 26.0),
        ior: 1.50,
        lift_px: 16.0,
        refraction_scale: rt.glass_refraction.clamp(0.0, 1.6),
        fresnel_scale: rt.glass_specular.clamp(0.2, 1.6),
        inner_light_strength: 1.15,
    };

    let bg_ref = rt.cached_bg.as_ref().map(|(_, _, b)| b);
    draw_hollow_liquid_glass_pill_with_lights(
        cr,
        mx,
        my,
        mw,
        mh,
        OUTER_RADIUS,
        bg_ref,
        alpha,
        false,
        &params,
        &inner_lights,
    );

    // Gliding lifted clear liquid-glass selection pill drawn behind the active row.
    if rt.hover_alpha > 0.01 {
        let rx = mx + MENU_PAD;
        let rw = mw - MENU_PAD * 2.0;
        let gy = my + rt.hover_y;
        let ha = alpha * rt.hover_alpha;
        rounded_rect_path(cr, rx, gy, rw, ROW_HEIGHT, ROW_RADIUS);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.085 * ha);
        let _ = cr.fill();

        let pat = cairo::LinearGradient::new(rx, gy, rx, gy + ROW_HEIGHT);
        pat.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.14 * ha);
        pat.add_color_stop_rgba(0.45, ar, ag, ab, 0.10 * ha);
        pat.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.12 * ha);
        rounded_rect_path(cr, rx, gy, rw, ROW_HEIGHT, ROW_RADIUS);
        let _ = cr.set_source(&pat);
        let _ = cr.fill();
    }

    // Rows & hairline group separators
    let mut y = my + MENU_PAD;
    let mut prev_group = MENU_ITEMS[0].group;
    for (idx, item) in MENU_ITEMS.iter().enumerate() {
        if item.group != prev_group {
            let sep_y = y + (SEP_SPACE * 0.5).floor();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08 * alpha);
            cr.set_line_width(1.0);
            cr.move_to(mx + 14.0, sep_y + 0.5);
            cr.line_to(mx + mw - 14.0, sep_y + 0.5);
            let _ = cr.stroke();
            y += SEP_SPACE;
            prev_group = item.group;
        }

        let rx = mx + MENU_PAD;
        let rw = mw - MENU_PAD * 2.0;
        let is_hovered = rt.hovered_idx == Some(idx);

        let icon_color = if is_hovered {
            (1.0, 1.0, 1.0, 0.98 * alpha)
        } else {
            (0.92, 0.93, 0.97, 0.78 * alpha)
        };
        draw_menu_icon(cr, item.action, rx + 18.0, y + ROW_HEIGHT * 0.5, icon_color);

        let label_rgba = if is_hovered {
            (1.0, 1.0, 1.0, 0.99 * alpha)
        } else {
            (0.96, 0.965, 0.98, 0.92 * alpha)
        };
        draw_pango_text(
            cr,
            item.label,
            rx + 36.0,
            y + (ROW_HEIGHT - 16.0) * 0.5,
            if item.shortcut.is_empty() {
                rw - 46.0
            } else {
                rw - 118.0
            },
            "Inter Medium 9.6",
            pango::Alignment::Left,
            label_rgba,
        );

        if !item.shortcut.is_empty() {
            let hint_rgba = if is_hovered {
                (1.0, 1.0, 1.0, 0.62 * alpha)
            } else {
                (1.0, 1.0, 1.0, 0.42 * alpha)
            };
            draw_pango_text(
                cr,
                item.shortcut,
                rx + rw - 98.0,
                y + (ROW_HEIGHT - 14.0) * 0.5,
                88.0,
                "Inter 8",
                pango::Alignment::Right,
                hint_rgba,
            );
        }

        y += ROW_HEIGHT;
    }

    cr.restore().ok();
}

fn draw_menu_icon(
    cr: &cairo::Context,
    action: DesktopMenuAction,
    cx: f64,
    cy: f64,
    rgba: (f64, f64, f64, f64),
) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.35);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);

    match action {
        DesktopMenuAction::OpenTerminal => {
            // `>_` prompt inside clean rounded frame
            rounded_rect_path(cr, cx - 6.5, cy - 5.5, 13.0, 11.0, 2.5);
            let _ = cr.stroke();
            cr.move_to(cx - 3.6, cy - 2.0);
            cr.line_to(cx - 1.2, cy);
            cr.line_to(cx - 3.6, cy + 2.0);
            let _ = cr.stroke();
            cr.move_to(cx + 0.4, cy + 2.2);
            cr.line_to(cx + 3.4, cy + 2.2);
            let _ = cr.stroke();
        }
        DesktopMenuAction::OpenFiles => {
            // Minimal folder silhouette
            cr.move_to(cx - 6.5, cy - 3.8);
            cr.line_to(cx - 2.0, cy - 3.8);
            cr.line_to(cx - 0.5, cy - 2.2);
            cr.line_to(cx + 6.5, cy - 2.2);
            cr.line_to(cx + 6.5, cy + 5.0);
            cr.line_to(cx - 6.5, cy + 5.0);
            cr.close_path();
            let _ = cr.stroke();
        }
        DesktopMenuAction::OpenAppFinder => {
            // 2x2 rounded grid
            for (ox, oy) in [(-4.8, -4.8), (1.0, -4.8), (-4.8, 1.0), (1.0, 1.0)] {
                rounded_rect_path(cr, cx + ox, cy + oy, 4.0, 4.0, 1.1);
                let _ = cr.stroke();
            }
        }
        DesktopMenuAction::OpenWallpapers => {
            // Framed mountain + sun
            rounded_rect_path(cr, cx - 6.5, cy - 5.2, 13.0, 10.4, 2.4);
            let _ = cr.stroke();
            cr.move_to(cx - 5.0, cy + 3.4);
            cr.line_to(cx - 1.4, cy - 0.8);
            cr.line_to(cx + 1.4, cy + 2.2);
            cr.line_to(cx + 3.3, cy + 0.2);
            cr.line_to(cx + 5.2, cy + 3.4);
            let _ = cr.stroke();
            cr.arc(cx + 3.0, cy - 2.4, 1.1, 0.0, PI * 2.0);
            let _ = cr.fill();
        }
        DesktopMenuAction::EditWidgets => {
            // Asymmetric bento widget blocks
            rounded_rect_path(cr, cx - 6.0, cy - 5.2, 5.4, 5.4, 1.4);
            let _ = cr.stroke();
            rounded_rect_path(cr, cx + 1.0, cy - 5.2, 5.0, 10.4, 1.4);
            let _ = cr.stroke();
            rounded_rect_path(cr, cx - 6.0, cy + 1.8, 5.4, 3.4, 1.2);
            let _ = cr.stroke();
        }
        DesktopMenuAction::ToggleWorkspaceMode => {
            // Split panes icon
            rounded_rect_path(cr, cx - 6.5, cy - 5.2, 13.0, 10.4, 2.2);
            let _ = cr.stroke();
            cr.move_to(cx, cy - 5.0);
            cr.line_to(cx, cy + 5.0);
            let _ = cr.stroke();
            cr.move_to(cx, cy);
            cr.line_to(cx + 6.3, cy);
            let _ = cr.stroke();
        }
        DesktopMenuAction::OpenSettings => {
            // Two minimal horizontal slider tracks + knobs
            for (dy, kx) in [(-2.7, cx + 2.2), (2.7, cx - 2.0)] {
                cr.move_to(cx - 6.0, cy + dy);
                cr.line_to(cx + 6.0, cy + dy);
                let _ = cr.stroke();
                cr.arc(kx, cy + dy, 2.1, 0.0, PI * 2.0);
                let _ = cr.fill();
            }
        }
        DesktopMenuAction::LockScreen => {
            // Clean padlock
            rounded_rect_path(cr, cx - 4.8, cy - 0.6, 9.6, 6.4, 1.8);
            let _ = cr.stroke();
            cr.arc(cx, cy - 1.6, 3.1, PI, 0.0);
            let _ = cr.stroke();
            cr.arc(cx, cy + 2.6, 1.0, 0.0, PI * 2.0);
            let _ = cr.fill();
        }
    }

    cr.restore().ok();
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let rad = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - rad, y + rad, rad, -FRAC_PI_2, 0.0);
    cr.arc(x + w - rad, y + h - rad, rad, 0.0, FRAC_PI_2);
    cr.arc(x + rad, y + h - rad, rad, FRAC_PI_2, PI);
    cr.arc(x + rad, y + rad, rad, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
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
    layout.set_text(text);
    let desc = pango::FontDescription::from_string(font_desc);
    layout.set_font_description(Some(&desc));
    layout.set_width((max_w * pango::SCALE as f64) as i32);
    layout.set_alignment(align);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamps_menu_origin_inside_monitor_margins() {
        assert_eq!(
            clamp_menu_origin(1900.0, 1060.0, 236.0, 300.0, 1920.0, 1080.0, 14.0),
            (1670.0, 766.0)
        );
        assert_eq!(
            clamp_menu_origin(2.0, 4.0, 236.0, 300.0, 1920.0, 1080.0, 14.0),
            (14.0, 14.0)
        );
        assert_eq!(
            clamp_menu_origin(500.0, 300.0, 236.0, 300.0, 1920.0, 1080.0, 14.0),
            (500.0, 300.0)
        );
    }

    #[test]
    fn reads_hypr_program_local_vars() {
        let sample = r#"
-- local terminal = "xterm"
local terminal    = "kitty"
local fileManager = 'nautilus'
"#;
        assert_eq!(read_hypr_program_var(sample, "terminal", "foot"), "kitty");
        assert_eq!(
            read_hypr_program_var(sample, "fileManager", "dolphin"),
            "nautilus"
        );
        assert_eq!(
            read_hypr_program_var(sample, "missing", "alacritty"),
            "alacritty"
        );
    }
}
