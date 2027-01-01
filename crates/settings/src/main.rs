mod hypr;

use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, ColorButton, CssProvider,
    DrawingArea, DropDown, Entry, EventControllerKey, GestureClick, Image, Label, Orientation,
    PasswordEntry, ProgressBar, Scale, ScrolledWindow, Separator, Stack, StackTransitionType,
    StringList, Switch,
};
use rivet_core::config::{
    AnimationMode, GlassMaterialPreset, LockScreenStyle, RivetConfig, parse_hex_rgb,
};
use rivet_core::state::{ClockStyle, ThemeState};
use rivet_desktop_widgets::model::{DesktopWidgetKind, DesktopWidgetsLayout, WidgetAlign};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

const APP_ID: &str = "dev.rivet.Settings";
const STYLE_CSS: &str = include_str!("style.css");

const PRESET_SWATCHES: &[(&str, &str)] = &[
    ("Copper", "#d97745"),
    ("Sand", "#c8a986"),
    ("Slate", "#7c96b8"),
    ("Sage", "#6fa88d"),
    ("Iris", "#9a89c9"),
    ("Coral", "#d96b6b"),
    ("Alabaster", "#e6e6ee"),
];

fn main() {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run();
}

type PendingHyprMap = std::collections::HashMap<&'static str, Box<dyn FnOnce()>>;

#[derive(Clone)]
struct AppCtx {
    app: Application,
    cfg: Rc<RefCell<RivetConfig>>,
    status: Label,
    fonts: Rc<Vec<String>>,
    accent_provider: CssProvider,
    save_gen: Rc<Cell<u64>>,
    pending_save_msg: Rc<RefCell<Option<String>>>,
    hypr_gen: Rc<Cell<u64>>,
    pending_hypr_persist: Rc<RefCell<PendingHyprMap>>,
    live_gen: Rc<Cell<u64>>,
    pending_hypr_live: Rc<RefCell<PendingHyprMap>>,
}

impl AppCtx {
    fn save_and_reload(&self, msg: &str) {
        self.save_gen.set(self.save_gen.get().wrapping_add(1));
        *self.pending_save_msg.borrow_mut() = None;
        let mut cfg = self.cfg.borrow_mut();
        cfg.clamp_values();
        match cfg.save() {
            Ok(()) => {
                let mut theme = ThemeState::load();
                theme.clock_style = ClockStyle::from_str_id(&cfg.notch.clock_style);
                let _ = theme.save();
                let effective_hex = resolve_effective_accent(&cfg, &theme);
                drop(cfg);
                apply_dynamic_accent_css(&self.accent_provider, &effective_hex);
                run_rivetctl(&["reload"]);
                self.status.set_text(msg);
            }
            Err(e) => self.status.set_text(&format!("Save failed: {e}")),
        }
    }

    fn save_and_reload_debounced(&self, msg: &str) {
        self.status.set_text(msg);
        let seq = self.save_gen.get().wrapping_add(1);
        self.save_gen.set(seq);
        *self.pending_save_msg.borrow_mut() = Some(msg.to_string());
        let ctx_c = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
            if ctx_c.save_gen.get() != seq {
                return;
            }
            let pending = ctx_c.pending_save_msg.borrow_mut().take();
            if let Some(m) = pending {
                ctx_c.save_and_reload(&m);
            }
        });
    }

    fn schedule_hypr_live(&self, key: &'static str, work: impl FnOnce() + 'static) {
        self.pending_hypr_live
            .borrow_mut()
            .insert(key, Box::new(work));
        let seq = self.live_gen.get().wrapping_add(1);
        self.live_gen.set(seq);
        let map = self.pending_hypr_live.clone();
        let gen_cell = self.live_gen.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(40), move || {
            if gen_cell.get() != seq {
                return;
            }
            let tasks: Vec<_> = map.borrow_mut().drain().collect();
            for (_, f) in tasks {
                f();
            }
        });
    }

    fn schedule_hypr_persist(&self, key: &'static str, work: impl FnOnce() + 'static) {
        self.pending_hypr_persist
            .borrow_mut()
            .insert(key, Box::new(work));
        let seq = self.hypr_gen.get().wrapping_add(1);
        self.hypr_gen.set(seq);
        let map = self.pending_hypr_persist.clone();
        let gen_cell = self.hypr_gen.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(180), move || {
            if gen_cell.get() != seq {
                return;
            }
            let tasks: Vec<_> = map.borrow_mut().drain().collect();
            for (_, f) in tasks {
                f();
            }
        });
    }

    fn flush_pending(&self) {
        let live_tasks: Vec<_> = self.pending_hypr_live.borrow_mut().drain().collect();
        for (_, f) in live_tasks {
            f();
        }
        let persist_tasks: Vec<_> = self.pending_hypr_persist.borrow_mut().drain().collect();
        for (_, f) in persist_tasks {
            f();
        }
        let pending = self.pending_save_msg.borrow_mut().take();
        if let Some(m) = pending {
            self.save_and_reload(&m);
        }
    }

    fn set_status(&self, msg: &str) {
        self.status.set_text(msg);
    }
}

/// Resolves the live accent color: uses the active wallpaper's extracted RGB when
/// `theme.use_wallpaper_accent` is enabled, otherwise falls back to `theme.accent_color`.
fn initial_accent_for_preview(ctx: &AppCtx) -> String {
    let theme = ThemeState::load();
    resolve_effective_accent(&ctx.cfg.borrow(), &theme)
}

fn resolve_effective_accent(cfg: &RivetConfig, theme: &ThemeState) -> String {
    if cfg.theme.use_wallpaper_accent
        && let Some([r, g, b]) = theme.accent_rgb
    {
        // Keep wallpaper accents refined and readable on pure OLED black (no muddy dark or harsh neon)
        let (cr, cg, cb) = calibrate_wallpaper_accent(r, g, b);
        return format!("#{cr:02x}{cg:02x}{cb:02x}");
    }
    cfg.theme.accent_color.clone()
}

fn calibrate_wallpaper_accent(r: u8, g: u8, b: u8) -> (u8, u8, u8) {
    // Exact same HSL hue-preserving accent calibration as `rivet-system-controls`
    // so deep wallpaper hues (e.g. crimson red [132, 12, 11]) stay true to hue without washing out.
    let rf = r as f64 / 255.0;
    let gf = g as f64 / 255.0;
    let bf = b as f64 / 255.0;

    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let delta = max - min;
    let l = (max + min) * 0.5;

    let (h, s) = if delta < 1e-4 {
        (0.0, 0.0)
    } else {
        let s = delta / (1.0 - (2.0 * l - 1.0).abs());
        let h = if (max - rf).abs() < 1e-5 {
            ((gf - bf) / delta).rem_euclid(6.0) / 6.0
        } else if (max - gf).abs() < 1e-5 {
            ((bf - rf) / delta + 2.0) / 6.0
        } else {
            ((rf - gf) / delta + 4.0) / 6.0
        };
        (h, s)
    };

    let target_s = if s < 0.08 {
        0.0
    } else {
        (s * 1.35).clamp(0.54, 0.84)
    };
    let target_l = if s < 0.08 { 0.86 } else { l.clamp(0.46, 0.62) };

    let (fr, fg, fb) = hsl_to_rgb(h, target_s, target_l);
    (
        (fr * 255.0).round().clamp(0.0, 255.0) as u8,
        (fg * 255.0).round().clamp(0.0, 255.0) as u8,
        (fb * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s <= 1e-5 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue_to_rgb = |mut t: f64| -> f64 {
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
    (
        hue_to_rgb(h + 1.0 / 3.0),
        hue_to_rgb(h),
        hue_to_rgb(h - 1.0 / 3.0),
    )
}

fn apply_dynamic_accent_css(provider: &CssProvider, hex: &str) {
    let (r, g, b) = parse_hex_rgb(hex, (0.85, 0.47, 0.27));
    let ri = (r * 255.0).round() as u8;
    let gi = (g * 255.0).round() as u8;
    let bi = (b * 255.0).round() as u8;
    let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let ink = if lum > 0.46 { "#08080a" } else { "#f7f7fa" };
    let css = format!(
        "@define-color rivet_accent #{ri:02x}{gi:02x}{bi:02x};\n\
         @define-color rivet_accent_soft rgba({ri}, {gi}, {bi}, 0.14);\n\
         @define-color rivet_accent_ink {ink};\n"
    );
    provider.load_from_data(&css);
}

fn build_ui(app: &Application) {
    if let Some(existing) = app.active_window() {
        existing.present();
        return;
    }

    let cfg = Rc::new(RefCell::new(RivetConfig::load()));
    let theme_state = ThemeState::load();
    let initial_accent = resolve_effective_accent(&cfg.borrow(), &theme_state);

    let accent_provider = install_css(&initial_accent);
    let hypr_state = Rc::new(RefCell::new(hypr::load_hypr_state()));
    let fonts = Rc::new(hypr::list_system_fonts());

    let window = ApplicationWindow::builder()
        .application(app)
        .title("Rivet Settings")
        .default_width(1080)
        .default_height(760)
        .build();
    window.add_css_class("rivet-settings");

    let root = GtkBox::new(Orientation::Horizontal, 0);

    // ── LEFT NAVIGATION RAIL (Borderless Tonal Depth) ─────────────────────
    let sidebar = GtkBox::new(Orientation::Vertical, 4);
    sidebar.add_css_class("settings-sidebar");
    sidebar.set_width_request(242);

    let brand_row = GtkBox::new(Orientation::Horizontal, 10);
    brand_row.set_valign(Align::Center);
    brand_row.set_margin_start(6);
    brand_row.set_margin_bottom(10);
    if let Some(logo) = find_rivet_logo() {
        let img = Image::from_file(logo);
        img.set_pixel_size(30);
        brand_row.append(&img);
    }
    let brand_text = GtkBox::new(Orientation::Vertical, 1);
    brand_text.set_hexpand(true);
    let brand_title = Label::new(Some("Rivet"));
    brand_title.set_halign(Align::Start);
    brand_title.add_css_class("sidebar-brand-title");
    let brand_sub = Label::new(Some("Settings"));
    brand_sub.set_halign(Align::Start);
    brand_sub.add_css_class("sidebar-brand-sub");
    brand_text.append(&brand_title);
    brand_text.append(&brand_sub);
    brand_row.append(&brand_text);

    // Live wallpaper/active accent indicator dot (marks real active accent color, zero glow)
    let live_dot = GtkBox::new(Orientation::Horizontal, 0);
    live_dot.add_css_class("accent-preview-dot");
    live_dot.set_valign(Align::Center);
    live_dot.set_tooltip_text(Some("Active Rivet Accent"));
    brand_row.append(&live_dot);
    sidebar.append(&brand_row);

    let status_lbl = Label::new(Some(if cfg.borrow().theme.use_wallpaper_accent {
        "Synced with wallpaper"
    } else {
        "Custom accent active"
    }));
    status_lbl.set_halign(Align::Start);
    status_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status_lbl.set_max_width_chars(28);
    status_lbl.add_css_class("sidebar-footer-status");

    let ctx = AppCtx {
        app: app.clone(),
        cfg: cfg.clone(),
        status: status_lbl.clone(),
        fonts: fonts.clone(),
        accent_provider,
        save_gen: Rc::new(Cell::new(0)),
        pending_save_msg: Rc::new(RefCell::new(None)),
        hypr_gen: Rc::new(Cell::new(0)),
        pending_hypr_persist: Rc::new(RefCell::new(std::collections::HashMap::new())),
        live_gen: Rc::new(Cell::new(0)),
        pending_hypr_live: Rc::new(RefCell::new(std::collections::HashMap::new())),
    };

    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let nav_groups: &[(&str, &[(&str, &str)])] = &[
        (
            "Personalize",
            &[
                ("appearance", "Theme & Wallpaper"),
                ("notch", "Dynamic Island"),
                ("lock", "Lock Screen"),
                ("dock", "Dock & Launcher"),
                ("widgets", "Widget Maker"),
            ],
        ),
        (
            "Hardware",
            &[
                ("display", "Display"),
                ("sound", "Sound"),
                ("network", "Network & Bluetooth"),
                ("input", "Mouse & Touch"),
                ("keyboard", "Keyboard"),
                ("power", "Power & Battery"),
            ],
        ),
        (
            "System",
            &[
                ("datetime", "Date & Time"),
                ("apps", "Apps & Uninstall"),
                ("storage", "Storage & Account"),
                ("shortcuts", "Shortcuts"),
                ("system", "About & Reset"),
            ],
        ),
    ];

    let loaded_pages: Rc<RefCell<std::collections::HashSet<String>>> =
        Rc::new(RefCell::new(std::collections::HashSet::new()));
    let ensure_page = {
        let stack_p = stack.clone();
        let ctx_p = ctx.clone();
        let hypr_p = hypr_state.clone();
        let loaded_p = loaded_pages.clone();
        Rc::new(move |page_id: &str| {
            if loaded_p.borrow().contains(page_id) {
                return;
            }
            loaded_p.borrow_mut().insert(page_id.to_string());
            let built = match page_id {
                "appearance" => build_appearance_page(&ctx_p, &hypr_p),
                "notch" => build_notch_page(&ctx_p),
                "lock" => build_lock_page(&ctx_p),
                "dock" => build_dock_page(&ctx_p),
                "widgets" => build_widgets_page(&ctx_p),
                "display" => build_display_page(&ctx_p, &hypr_p),
                "sound" => build_sound_page(&ctx_p),
                "network" => build_network_page(&ctx_p),
                "input" => build_input_page(&ctx_p, &hypr_p),
                "keyboard" => build_keyboard_page(&ctx_p, &hypr_p),
                "power" => build_power_page(&ctx_p),
                "datetime" => build_datetime_page(&ctx_p),
                "apps" => build_default_apps_page(&ctx_p),
                "storage" => build_storage_account_page(&ctx_p),
                "shortcuts" => build_shortcuts_page(&ctx_p),
                "system" => build_system_page(&ctx_p),
                _ => return,
            };
            stack_p.add_named(&wrap_page(built), Some(page_id));
        })
    };

    let nav_buttons: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let nav_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let nav_list = GtkBox::new(Orientation::Vertical, 2);

    let initial_page = std::env::var("RIVET_SETTINGS_PAGE")
        .ok()
        .filter(|p| {
            nav_groups
                .iter()
                .any(|(_, items)| items.iter().any(|(id, _)| *id == p.as_str()))
        })
        .unwrap_or_else(|| "appearance".to_string());

    for (group_name, items) in nav_groups {
        let gl = Label::new(Some(*group_name));
        gl.set_halign(Align::Start);
        gl.add_css_class("nav-group-label");
        nav_list.append(&gl);

        for (id, label) in *items {
            let btn = Button::builder().label(*label).build();
            btn.add_css_class("sidebar-nav-btn");
            if let Some(child) = btn.child().and_then(|c| c.downcast::<Label>().ok()) {
                child.set_halign(Align::Start);
                child.set_xalign(0.0);
            }
            if *id == initial_page {
                btn.add_css_class("active");
            }
            let stack_c = stack.clone();
            let id_owned = (*id).to_string();
            let nav_c = nav_buttons.clone();
            let ensure_c = ensure_page.clone();
            btn.connect_clicked(move |_| {
                ensure_c(&id_owned);
                stack_c.set_visible_child_name(&id_owned);
                for (k, b) in nav_c.borrow().iter() {
                    if k == &id_owned {
                        b.add_css_class("active");
                    } else {
                        b.remove_css_class("active");
                    }
                }
            });
            nav_buttons
                .borrow_mut()
                .push(((*id).to_string(), btn.clone()));
            nav_list.append(&btn);
        }
    }
    nav_scroll.set_child(Some(&nav_list));
    sidebar.append(&nav_scroll);
    sidebar.append(&status_lbl);

    // ── RIGHT CONTENT PAGES (Built lazily on first visit for instant startup) ──
    ensure_page(&initial_page);
    stack.set_visible_child_name(&initial_page);

    root.append(&sidebar);
    root.append(&stack);
    window.set_child(Some(&root));
    let ctx_close = ctx.clone();
    window.connect_close_request(move |_| {
        ctx_close.flush_pending();
        glib::Propagation::Proceed
    });
    window.present();

    // Live wallpaper-accent watcher: if user switches wallpaper while Settings is open,
    // immediately update the accent CSS when `use_wallpaper_accent` is enabled.
    let last_accent = Rc::new(RefCell::new(initial_accent));
    let ctx_watch = ctx.clone();
    gtk::glib::timeout_add_local(std::time::Duration::from_secs(2), move || {
        let cfg = ctx_watch.cfg.borrow();
        if cfg.theme.use_wallpaper_accent {
            let theme = ThemeState::load();
            let next = resolve_effective_accent(&cfg, &theme);
            let mut prev = last_accent.borrow_mut();
            if *prev != next {
                *prev = next.clone();
                apply_dynamic_accent_css(&ctx_watch.accent_provider, &next);
            }
        }
        gtk::glib::ControlFlow::Continue
    });
}

fn wrap_page(content: GtkBox) -> ScrolledWindow {
    content.set_halign(Align::Center);
    content.set_width_request(700);
    let outer = GtkBox::new(Orientation::Vertical, 0);
    outer.add_css_class("settings-content-outer");
    outer.append(&content);
    ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&outer)
        .build()
}

// ── PAGE 1: THEME & WALLPAPER ─────────────────────────────────────────────
fn build_appearance_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Theme & Wallpaper",
        "Adapt Rivet's accent palette from your active wallpaper or pick a custom tone.",
    );

    // Hero Wallpaper-Accent Strip
    let theme_st = ThemeState::load();
    let wp_name = theme_st
        .active_wallpaper
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("Active Wallpaper");

    let hero = GtkBox::new(Orientation::Horizontal, 16);
    hero.add_css_class("wallpaper-hero");
    hero.set_valign(Align::Center);

    let swatch = GtkBox::new(Orientation::Horizontal, 0);
    swatch.add_css_class("accent-hero-swatch");
    swatch.set_valign(Align::Center);
    hero.append(&swatch);

    let hero_mid = GtkBox::new(Orientation::Vertical, 3);
    hero_mid.set_hexpand(true);
    let h_title = Label::new(Some("Accent Source"));
    h_title.set_halign(Align::Start);
    h_title.add_css_class("row-title");
    let h_sub = Label::new(Some(&format!("Wallpaper: {wp_name}")));
    h_sub.set_halign(Align::Start);
    h_sub.add_css_class("row-desc");
    hero_mid.append(&h_title);
    hero_mid.append(&h_sub);
    hero.append(&hero_mid);

    let use_wp = ctx.cfg.borrow().theme.use_wallpaper_accent;
    let custom_color_container = GtkBox::new(Orientation::Vertical, 0);
    custom_color_container.set_visible(!use_wp);

    let tray = GtkBox::new(Orientation::Horizontal, 2);
    tray.add_css_class("seg-tray");
    let b_wp = Button::with_label("Wallpaper");
    let b_cu = Button::with_label("Custom");
    b_wp.add_css_class("seg-btn");
    b_cu.add_css_class("seg-btn");
    if use_wp {
        b_wp.add_css_class("active");
    } else {
        b_cu.add_css_class("active");
    }
    let b_wp1 = b_wp.clone();
    let b_cu1 = b_cu.clone();
    let cc1 = custom_color_container.clone();
    let ctx_wp = ctx.clone();
    b_wp.connect_clicked(move |_| {
        ctx_wp.cfg.borrow_mut().theme.use_wallpaper_accent = true;
        b_wp1.add_css_class("active");
        b_cu1.remove_css_class("active");
        cc1.set_visible(false);
        ctx_wp.save_and_reload("Synced with wallpaper");
    });
    let b_wp2 = b_wp.clone();
    let b_cu2 = b_cu.clone();
    let cc2 = custom_color_container.clone();
    let ctx_cu = ctx.clone();
    b_cu.connect_clicked(move |_| {
        ctx_cu.cfg.borrow_mut().theme.use_wallpaper_accent = false;
        b_cu2.add_css_class("active");
        b_wp2.remove_css_class("active");
        cc2.set_visible(true);
        ctx_cu.save_and_reload("Custom accent active");
    });
    tray.append(&b_wp);
    tray.append(&b_cu);
    hero.append(&tray);

    let wp_open = Button::with_label("Wallpapers");
    wp_open.add_css_class("action-btn");
    wp_open.connect_clicked(|_| run_rivetctl(&["toggle", "wallpaper"]));
    hero.append(&wp_open);

    let wp_pick = Button::with_label("Choose Image…");
    wp_pick.add_css_class("action-btn");
    let h_sub_pick = h_sub.clone();
    let ctx_pick = ctx.clone();
    wp_pick.connect_clicked(move |btn| {
        #[allow(deprecated)]
        {
            let parent = btn.root().and_downcast::<gtk::Window>();
            let dialog = gtk::FileChooserNative::new(
                Some("Choose Custom Wallpaper"),
                parent.as_ref(),
                gtk::FileChooserAction::Open,
                Some("Set Wallpaper"),
                Some("Cancel"),
            );
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Images (PNG, JPG, WebP, GIF, AVIF)"));
            for pat in [
                "*.png", "*.PNG", "*.jpg", "*.JPG", "*.jpeg", "*.JPEG", "*.webp", "*.WEBP",
                "*.gif", "*.GIF", "*.bmp", "*.BMP", "*.avif", "*.AVIF",
            ] {
                filter.add_pattern(pat);
            }
            dialog.add_filter(&filter);

            let h_sub_c = h_sub_pick.clone();
            let ctx_c = ctx_pick.clone();
            dialog.connect_response(move |dlg, resp| {
                if resp == gtk::ResponseType::Accept
                    && let Some(file) = dlg.file()
                    && let Some(picked) = file.path()
                {
                    let target = if let Some(home) =
                        std::env::var_os("HOME").map(std::path::PathBuf::from)
                    {
                        let custom_dir = home.join("Pictures").join("Wallpapers").join("Custom");
                        let already_in = [
                            home.join("Pictures").join("Wallpapers"),
                            home.join("Wallpapers"),
                            home.join(".local/share/wallpapers"),
                        ]
                        .iter()
                        .any(|b| picked.starts_with(b));
                        if already_in {
                            picked.clone()
                        } else if let Some(fname) = picked.file_name()
                            && std::fs::create_dir_all(&custom_dir).is_ok()
                        {
                            let dest = custom_dir.join(fname);
                            if dest == picked || std::fs::copy(&picked, &dest).is_ok() {
                                dest
                            } else {
                                picked.clone()
                            }
                        } else {
                            picked.clone()
                        }
                    } else {
                        picked.clone()
                    };
                    let path_str = target.to_string_lossy().into_owned();
                    run_rivetctl(&["wallpaper", "set", &path_str]);
                    let name = target
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Custom Wallpaper");
                    h_sub_c.set_text(&format!("Wallpaper: {name}"));
                    ctx_c.set_status(&format!("Applied wallpaper: {name}"));
                }
                dlg.destroy();
            });
            dialog.show();
        }
    });
    hero.append(&wp_pick);

    page.append(&hero);

    // Custom Accent Color row (shown smoothly when Custom is selected)
    let cur_accent = ctx.cfg.borrow().theme.accent_color.clone();
    let ctx_a = ctx.clone();
    let custom_card = group_box();
    custom_card.set_margin_top(8);
    custom_card.append(&color_row(
        "Custom Accent Color",
        "Overrides the wallpaper-extracted accent across Settings and Rivet",
        &cur_accent,
        move |hex| {
            let mut c = ctx_a.cfg.borrow_mut();
            c.theme.use_wallpaper_accent = false;
            c.theme.accent_color = hex;
            drop(c);
            ctx_a.save_and_reload("Custom accent applied");
        },
    ));
    custom_color_container.append(&custom_card);
    page.append(&custom_color_container);

    // One-Click Theme Profiles (Built-in Presets + Export / Import .toml)
    page.append(&section_title("Theme Profiles"));
    let prof_card = group_box();
    let presets_row = setting_row(
        "Curated Presets",
        "Switch Rivet's accent, clock style, and corner geometry in one click",
    );
    let preset_tray = GtkBox::new(Orientation::Horizontal, 6);
    for preset in rivet_core::profile::RivetProfile::builtin_presets() {
        let btn = Button::with_label(&preset.name);
        btn.add_css_class("action-btn");
        btn.set_tooltip_text(Some(&preset.description));
        let ctx_p = ctx.clone();
        btn.connect_clicked(move |_| {
            {
                let mut c = ctx_p.cfg.borrow_mut();
                c.theme.use_wallpaper_accent = preset.config.theme.use_wallpaper_accent;
                c.theme.accent_color = preset.config.theme.accent_color.clone();
                c.theme.corner_radius = preset.config.theme.corner_radius;
                c.notch.clock_style = preset.config.notch.clock_style.clone();
                c.notch.clock_color = preset.config.notch.clock_color.clone();
            }
            if let Some(rgb) = preset.theme.accent_rgb {
                let mut st = ThemeState::load();
                st.accent_rgb = Some(rgb);
                let _ = st.save();
            }
            ctx_p.save_and_reload(&format!("Applied {} profile", preset.name));
        });
        preset_tray.append(&btn);
    }
    presets_row.append(&preset_tray);
    prof_card.append(&presets_row);
    prof_card.append(&row_sep());

    let io_row = setting_row(
        "Shareable Profile (.toml)",
        "Export or import your full Rivet theme, notch, dock, and keybinds",
    );
    let io_btns = GtkBox::new(Orientation::Horizontal, 8);
    let export_btn = Button::with_label("Export Profile…");
    export_btn.add_css_class("action-btn");
    let ctx_exp = ctx.clone();
    export_btn.connect_clicked(move |btn| {
        #[allow(deprecated)]
        {
            let parent = btn.root().and_downcast::<gtk::Window>();
            let dialog = gtk::FileChooserNative::new(
                Some("Export Rivet Profile"),
                parent.as_ref(),
                gtk::FileChooserAction::Save,
                Some("Export"),
                Some("Cancel"),
            );
            dialog.set_current_name("rivet-profile.toml");
            let ctx_c = ctx_exp.clone();
            dialog.connect_response(move |dlg, resp| {
                if resp == gtk::ResponseType::Accept
                    && let Some(file) = dlg.file()
                    && let Some(path) = file.path()
                {
                    let name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Rivet Profile")
                        .to_string();
                    let prof = rivet_core::profile::RivetProfile::capture_current(name);
                    match prof.save_to(&path) {
                        Ok(()) => ctx_c.set_status("Profile exported"),
                        Err(e) => ctx_c.set_status(&format!("Export failed: {e}")),
                    }
                }
                dlg.destroy();
            });
            dialog.show();
        }
    });

    let import_btn = Button::with_label("Import Profile…");
    import_btn.add_css_class("action-btn");
    let ctx_imp = ctx.clone();
    import_btn.connect_clicked(move |btn| {
        #[allow(deprecated)]
        {
            let parent = btn.root().and_downcast::<gtk::Window>();
            let dialog = gtk::FileChooserNative::new(
                Some("Import Rivet Profile"),
                parent.as_ref(),
                gtk::FileChooserAction::Open,
                Some("Import"),
                Some("Cancel"),
            );
            let filter = gtk::FileFilter::new();
            filter.set_name(Some("Rivet Profiles (*.toml)"));
            filter.add_pattern("*.toml");
            dialog.add_filter(&filter);
            let ctx_c = ctx_imp.clone();
            dialog.connect_response(move |dlg, resp| {
                if resp == gtk::ResponseType::Accept
                    && let Some(file) = dlg.file()
                    && let Some(path) = file.path()
                {
                    match rivet_core::profile::RivetProfile::load_from(&path) {
                        Ok(prof) => {
                            if let Err(e) = prof.apply() {
                                ctx_c.set_status(&format!("Import failed: {e}"));
                            } else {
                                *ctx_c.cfg.borrow_mut() = prof.config.clone();
                                ctx_c.save_and_reload(&format!("Imported {} profile", prof.name));
                            }
                        }
                        Err(e) => ctx_c.set_status(&format!("Invalid profile: {e}")),
                    }
                }
                dlg.destroy();
            });
            dialog.show();
        }
    });

    io_btns.append(&export_btn);
    io_btns.append(&import_btn);
    io_row.append(&io_btns);
    prof_card.append(&io_row);
    page.append(&prof_card);

    // Surface & Typography
    page.append(&section_title("Surfaces & Motion"));
    let g1 = group_box();

    let cur_font = ctx.cfg.borrow().theme.font_family.clone();
    let ctx_f = ctx.clone();
    g1.append(&font_row(
        "Interface Font",
        "Default font family across Rivet surfaces",
        &ctx.fonts,
        &cur_font,
        move |fam| {
            ctx_f.cfg.borrow_mut().theme.font_family = fam;
            ctx_f.save_and_reload("Interface font saved");
        },
    ));
    g1.append(&row_sep());

    let mode_row = setting_row(
        "Fluid Motion",
        "Physics-driven edge welding and spring animations",
    );
    let mode_tray = GtkBox::new(Orientation::Horizontal, 2);
    mode_tray.add_css_class("seg-tray");
    let modes = [
        ("Full", AnimationMode::Full),
        ("Reduced", AnimationMode::Reduced),
        ("Off", AnimationMode::Off),
    ];
    let mode_widgets: Rc<RefCell<Vec<(AnimationMode, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let cur_mode = ctx.cfg.borrow().animation_mode;
    for (label, m) in modes {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if cur_mode == m {
            b.add_css_class("active");
        }
        let ctx_c = ctx.clone();
        let mw = mode_widgets.clone();
        b.connect_clicked(move |_| {
            ctx_c.cfg.borrow_mut().animation_mode = m;
            for (k, btn) in mw.borrow().iter() {
                if *k == m {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_c.save_and_reload("Motion mode saved");
        });
        mode_widgets.borrow_mut().push((m, b.clone()));
        mode_tray.append(&b);
    }
    mode_row.append(&mode_tray);
    g1.append(&mode_row);
    g1.append(&row_sep());

    let cur_r = ctx.cfg.borrow().theme.corner_radius;
    let ctx_r = ctx.clone();
    g1.append(&slider_row(
        "Panel Corner Radius",
        "Rounding for Rivet shell panels",
        0.0,
        32.0,
        1.0,
        cur_r,
        "px",
        move |v| {
            ctx_r.cfg.borrow_mut().theme.corner_radius = v;
            ctx_r.save_and_reload_debounced("Corner radius saved");
        },
    ));
    g1.append(&row_sep());

    let cur_op = ctx.cfg.borrow().theme.panel_opacity * 100.0;
    let ctx_op = ctx.clone();
    g1.append(&slider_row(
        "Surface Opacity",
        "AMOLED panel opacity",
        50.0,
        100.0,
        1.0,
        cur_op,
        "%",
        move |v| {
            ctx_op.cfg.borrow_mut().theme.panel_opacity = v / 100.0;
            ctx_op.save_and_reload_debounced("Opacity saved");
        },
    ));
    g1.append(&row_sep());

    let cur_hc = ctx.cfg.borrow().high_contrast;
    let ctx_hc = ctx.clone();
    g1.append(&switch_row(
        "High Contrast",
        "Increase edge clarity for shell overlays",
        cur_hc,
        move |v| {
            ctx_hc.cfg.borrow_mut().high_contrast = v;
            ctx_hc.save_and_reload("Contrast saved");
        },
    ));
    g1.append(&row_sep());

    let dw_row = setting_row(
        "Desktop Widgets",
        "Borderless wallpaper widgets (Clock, Weather, Calendar, Music, Notes, System)",
    );
    let dw_box = GtkBox::new(Orientation::Horizontal, 8);
    let dw_tog = Button::with_label("Toggle On/Off");
    dw_tog.add_css_class("action-btn");
    dw_tog.connect_clicked(|_| run_rivetctl(&["toggle", "widgets"]));
    let dw_edit = Button::with_label("Edit / Add Widgets");
    dw_edit.add_css_class("action-btn");
    dw_edit.add_css_class("primary");
    dw_edit.connect_clicked(|_| run_rivetctl(&["open", "widgets"]));
    dw_box.append(&dw_tog);
    dw_box.append(&dw_edit);
    dw_row.append(&dw_box);
    g1.append(&dw_row);
    page.append(&g1);

    // Hyprland Window Chrome
    page.append(&section_title("Hyprland Windows"));
    let g2 = group_box();
    let hs = hypr_st.borrow().clone();
    let ctx_g1 = ctx.clone();
    g2.append(&slider_row(
        "Inner Gaps",
        "Space between adjacent windows",
        0.0,
        32.0,
        1.0,
        hs.gaps_in as f64,
        "px",
        move |v| {
            let iv = v.round() as i32;
            ctx_g1.schedule_hypr_live("gaps_in", move || hypr::apply_gaps_in_live(iv));
            ctx_g1.schedule_hypr_persist("gaps_in", move || hypr::persist_gaps_in(iv));
            ctx_g1.set_status("Inner gaps applied");
        },
    ));
    g2.append(&row_sep());

    let ctx_g2 = ctx.clone();
    g2.append(&slider_row(
        "Outer Gaps",
        "Margin around screen edges",
        0.0,
        48.0,
        1.0,
        hs.gaps_out as f64,
        "px",
        move |v| {
            let iv = v.round() as i32;
            ctx_g2.schedule_hypr_live("gaps_out", move || hypr::apply_gaps_out_live(iv));
            ctx_g2.schedule_hypr_persist("gaps_out", move || hypr::persist_gaps_out(iv));
            ctx_g2.set_status("Outer gaps applied");
        },
    ));
    g2.append(&row_sep());

    let ctx_rd = ctx.clone();
    g2.append(&slider_row(
        "Window Rounding",
        "Corner radius on application windows",
        0.0,
        32.0,
        1.0,
        hs.rounding as f64,
        "px",
        move |v| {
            let iv = v.round() as i32;
            ctx_rd.schedule_hypr_live("rounding", move || hypr::apply_rounding_live(iv));
            ctx_rd.schedule_hypr_persist("rounding", move || hypr::persist_rounding(iv));
            ctx_rd.set_status("Rounding applied");
        },
    ));
    g2.append(&row_sep());

    let ctx_bl = ctx.clone();
    g2.append(&switch_row(
        "Background Blur",
        "Compositor blur behind translucent windows",
        hs.blur_enabled,
        move |v| {
            hypr::apply_blur(v);
            ctx_bl.set_status("Blur updated");
        },
    ));
    g2.append(&row_sep());

    let ctx_sh = ctx.clone();
    g2.append(&switch_row(
        "Window Shadows",
        "Soft elevation shadows for floating windows",
        hs.shadow_enabled,
        move |v| {
            hypr::apply_shadows(v);
            ctx_sh.set_status("Shadows updated");
        },
    ));
    g2.append(&row_sep());

    let ctx_an = ctx.clone();
    g2.append(&switch_row(
        "Window Animations",
        "Smooth compositor transitions when opening and switching windows",
        hs.animations_enabled,
        move |v| {
            hypr::apply_hypr_animations(v);
            ctx_an.set_status("Animations updated");
        },
    ));
    page.append(&g2);

    // ── SYSTEM-WIDE THEMING ──
    page.append(&section_title("System-Wide Theming"));
    let g3 = group_box();

    let cur_sync = ctx.cfg.borrow().theme.system_theme_sync;
    let targets_box = GtkBox::new(Orientation::Vertical, 0);
    targets_box.set_visible(cur_sync);

    let ctx_ms = ctx.clone();
    let tb_c = targets_box.clone();
    g3.append(&switch_row(
        "Auto-Sync System Apps",
        "Push your live accent color and translucent tint to apps whenever wallpaper or accent changes",
        cur_sync,
        move |v| {
            tb_c.set_visible(v);
            ctx_ms.cfg.borrow_mut().theme.system_theme_sync = v;
            ctx_ms.save_and_reload(if v {
                "System-wide theme sync enabled"
            } else {
                "System-wide theme sync paused"
            });
        },
    ));

    targets_box.append(&row_sep());
    let snell_preview = DrawingArea::new();
    snell_preview.set_content_height(128);
    snell_preview.set_hexpand(true);
    snell_preview.set_margin_top(6);
    snell_preview.set_margin_bottom(6);
    let preview_cfg = ctx.cfg.clone();
    let preview_accent = initial_accent_for_preview(ctx);
    snell_preview.set_draw_func(move |_, cr, width, height| {
        let w = width.max(1);
        let h = height.max(1);
        let (thick, refr, spec) = {
            let c = preview_cfg.borrow();
            (
                c.theme.glass_thickness,
                c.theme.glass_refraction,
                c.theme.glass_specular,
            )
        };
        if let Ok(mut bg_surf) = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, w, h)
        {
            if let Ok(bcr) = gtk::cairo::Context::new(&bg_surf) {
                bcr.set_source_rgb(0.08, 0.085, 0.11);
                let _ = bcr.paint();

                // Crisp architectural grid lines make body shift and curved border refraction obvious.
                bcr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
                bcr.set_line_width(1.2);
                let mut gx = 0.0;
                while gx < w as f64 {
                    bcr.move_to(gx, 0.0);
                    bcr.line_to(gx, h as f64);
                    gx += 22.0;
                }
                let mut gy = 0.0;
                while gy < h as f64 {
                    bcr.move_to(0.0, gy);
                    bcr.line_to(w as f64, gy);
                    gy += 22.0;
                }
                let _ = bcr.stroke();

                // Diagonal accent ribbon to showcase Snell's Law bending and Cauchy dispersion.
                let (ar, ag, ab) = parse_hex_rgb(&preview_accent, (0.58, 0.48, 0.90));
                bcr.set_source_rgba(ar, ag, ab, 0.72);
                bcr.rectangle(0.0, h as f64 * 0.42, w as f64, 18.0);
                let _ = bcr.fill();
            }
            bg_surf.flush();
            let stride = bg_surf.stride();
            let buf = bg_surf
                .data()
                .ok()
                .map(|d| rivet_ui::liquid_glass::BgPixelBuffer {
                    w,
                    h,
                    stride,
                    data: d.to_vec(),
                });
            let _ = cr.set_source_surface(&bg_surf, 0.0, 0.0);
            let _ = cr.paint();
            let drop_w = (w as f64 * 0.62).clamp(180.0, 380.0);
            let drop_h = (h as f64 * 0.62).clamp(62.0, 82.0);
            let drop_x = (w as f64 - drop_w) * 0.5;
            let drop_y = (h as f64 - drop_h) * 0.5;
            let (ar, ag, ab) = parse_hex_rgb(&preview_accent, (0.58, 0.48, 0.90));
            // Two distinct colored inner lights (active accent left, warm amber right) show
            // local TIR light piping illuminating only the nearest curved glass borders.
            let inner_lights = [
                rivet_ui::liquid_glass::InnerLight {
                    x: drop_w * 0.22,
                    y: drop_h * 0.50,
                    radius: 26.0,
                    r: ar,
                    g: ag,
                    b: ab,
                    intensity: 1.20,
                },
                rivet_ui::liquid_glass::InnerLight {
                    x: drop_w * 0.78,
                    y: drop_h * 0.50,
                    radius: 26.0,
                    r: 0.96,
                    g: 0.58,
                    b: 0.26,
                    intensity: 1.15,
                },
            ];
            let params = rivet_ui::liquid_glass::HollowGlassParams {
                thickness_px: thick.clamp(6.0, 44.0),
                ior: 1.50,
                lift_px: 14.0,
                refraction_scale: refr.clamp(0.0, 1.6),
                fresnel_scale: spec.clamp(0.2, 1.6),
                inner_light_strength: 1.25,
            };
            rivet_ui::liquid_glass::draw_hollow_liquid_glass_pill_with_lights(
                cr,
                drop_x,
                drop_y,
                drop_w,
                drop_h,
                drop_h * 0.5,
                buf.as_ref(),
                1.0,
                false,
                &params,
                &inner_lights,
            );
            // Draw compact luminous dots inside the hollow cavity so users see the exact sources.
            cr.set_source_rgba(ar, ag, ab, 0.92);
            cr.arc(
                drop_x + drop_w * 0.22,
                drop_y + drop_h * 0.50,
                6.0,
                0.0,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
            cr.set_source_rgba(0.96, 0.58, 0.26, 0.92);
            cr.arc(
                drop_x + drop_w * 0.78,
                drop_y + drop_h * 0.50,
                6.0,
                0.0,
                std::f64::consts::TAU,
            );
            let _ = cr.fill();
        }
    });
    targets_box.append(&snell_preview);

    targets_box.append(&row_sep());
    let preset_row = setting_row(
        "Liquid Glass Style",
        "Controls optical clarity of right-click menus, selections, and glass controls",
    );
    let preset_tray = GtkBox::new(Orientation::Horizontal, 2);
    preset_tray.add_css_class("seg-tray");
    let glass_presets = [
        ("Clear", GlassMaterialPreset::Clear),
        ("Balanced", GlassMaterialPreset::Balanced),
        ("Frosted", GlassMaterialPreset::Frosted),
    ];
    let gp_widgets: Rc<RefCell<Vec<(GlassMaterialPreset, Button)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let cur_gp = ctx.cfg.borrow().theme.glass_preset;
    for (label, gp) in glass_presets {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if cur_gp == gp {
            b.add_css_class("active");
        }
        let ctx_gp = ctx.clone();
        let gpw = gp_widgets.clone();
        let prev_gp = snell_preview.clone();
        b.connect_clicked(move |_| {
            let (refr, spec, thick) = {
                let mut c = ctx_gp.cfg.borrow_mut();
                c.theme.glass_preset = gp;
                (
                    c.theme.glass_refraction,
                    c.theme.glass_specular,
                    c.theme.glass_thickness,
                )
            };
            for (k, btn) in gpw.borrow().iter() {
                if *k == gp {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            hypr::apply_liquid_glass_compositor(gp, refr, spec, thick);
            prev_gp.queue_draw();
            ctx_gp.save_and_reload("Liquid Glass style updated");
        });
        gp_widgets.borrow_mut().push((gp, b.clone()));
        preset_tray.append(&b);
    }
    preset_row.append(&preset_tray);
    targets_box.append(&preset_row);

    targets_box.append(&row_sep());
    let cur_thick = ctx.cfg.borrow().theme.glass_thickness.round();
    let ctx_thick = ctx.clone();
    let prev_thick = snell_preview.clone();
    targets_box.append(&slider_row(
        "Liquid Glass Thickness",
        "Shell thickness controls the width of curved border refraction",
        6.0,
        44.0,
        1.0,
        cur_thick,
        "px",
        move |v| {
            let thick = v.clamp(6.0, 44.0);
            let (gp, refr, spec) = {
                let mut c = ctx_thick.cfg.borrow_mut();
                c.theme.glass_thickness = thick;
                (
                    c.theme.glass_preset,
                    c.theme.glass_refraction,
                    c.theme.glass_specular,
                )
            };
            ctx_thick.schedule_hypr_live("liquid_glass", move || {
                hypr::apply_liquid_glass_compositor_live(gp, refr, spec, thick);
            });
            ctx_thick.schedule_hypr_persist("liquid_glass", move || {
                hypr::persist_liquid_glass_compositor(gp, refr, spec, thick);
            });
            prev_thick.queue_draw();
            ctx_thick.save_and_reload_debounced("Liquid Glass thickness updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_refr = (ctx.cfg.borrow().theme.glass_refraction * 100.0).round();
    let ctx_refr = ctx.clone();
    let prev_refr = snell_preview.clone();
    targets_box.append(&slider_row(
        "Optical Edge Refraction",
        "Snell's Law bending strength along curved liquid glass edges",
        0.0,
        150.0,
        5.0,
        cur_refr,
        "%",
        move |v| {
            let refr = (v / 100.0).clamp(0.0, 1.6);
            let (gp, spec, thick) = {
                let mut c = ctx_refr.cfg.borrow_mut();
                c.theme.glass_refraction = refr;
                (
                    c.theme.glass_preset,
                    c.theme.glass_specular,
                    c.theme.glass_thickness,
                )
            };
            ctx_refr.schedule_hypr_live("liquid_glass", move || {
                hypr::apply_liquid_glass_compositor_live(gp, refr, spec, thick);
            });
            ctx_refr.schedule_hypr_persist("liquid_glass", move || {
                hypr::persist_liquid_glass_compositor(gp, refr, spec, thick);
            });
            prev_refr.queue_draw();
            ctx_refr.save_and_reload_debounced("Optical refraction updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_spec = (ctx.cfg.borrow().theme.glass_specular * 100.0).round();
    let ctx_spec = ctx.clone();
    let prev_spec = snell_preview.clone();
    targets_box.append(&slider_row(
        "Fresnel Grazing Reflection",
        "Physical Schlick Fresnel sheen along steeply curved glass edges",
        20.0,
        150.0,
        5.0,
        cur_spec,
        "%",
        move |v| {
            let spec = (v / 100.0).clamp(0.2, 1.6);
            let (gp, refr, thick) = {
                let mut c = ctx_spec.cfg.borrow_mut();
                c.theme.glass_specular = spec;
                (
                    c.theme.glass_preset,
                    c.theme.glass_refraction,
                    c.theme.glass_thickness,
                )
            };
            ctx_spec.schedule_hypr_live("liquid_glass", move || {
                hypr::apply_liquid_glass_compositor_live(gp, refr, spec, thick);
            });
            ctx_spec.schedule_hypr_persist("liquid_glass", move || {
                hypr::persist_liquid_glass_compositor(gp, refr, spec, thick);
            });
            prev_spec.queue_draw();
            ctx_spec.save_and_reload_debounced("Fresnel reflection updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_sop = (ctx.cfg.borrow().theme.system_opacity * 100.0).round();
    let ctx_sop = ctx.clone();
    targets_box.append(&slider_row(
        "Terminal Background Opacity",
        "Adjusts terminal opacity while app windows and sidebars stay solid matte",
        65.0,
        96.0,
        1.0,
        cur_sop,
        "%",
        move |v| {
            ctx_sop.cfg.borrow_mut().theme.system_opacity = (v / 100.0).clamp(0.60, 0.98);
            ctx_sop.save_and_reload_debounced("Window base opacity updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_gtk = ctx.cfg.borrow().theme.sync_gtk;
    let ctx_gtk = ctx.clone();
    targets_box.append(&switch_row(
        "GTK3 & GTK4 / libadwaita",
        "Updates gtk-3.0, gtk-4.0 CSS, settings.ini, and dark portal preference",
        cur_gtk,
        move |v| {
            ctx_gtk.cfg.borrow_mut().theme.sync_gtk = v;
            ctx_gtk.save_and_reload("GTK theme sync updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_qt = ctx.cfg.borrow().theme.sync_qt;
    let ctx_qt = ctx.clone();
    targets_box.append(&switch_row(
        "Qt5 / Qt6 & KDE Apps",
        "Updates qt5ct, qt6ct Fusion AMOLED palette, and kdeglobals",
        cur_qt,
        move |v| {
            ctx_qt.cfg.borrow_mut().theme.sync_qt = v;
            ctx_qt.save_and_reload("Qt & KDE theme sync updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_term = ctx.cfg.borrow().theme.sync_terminals;
    let ctx_term = ctx.clone();
    targets_box.append(&switch_row(
        "Kitty & Foot Terminals",
        "Writes AMOLED terminal palettes and live-reloads open Kitty windows",
        cur_term,
        move |v| {
            ctx_term.cfg.borrow_mut().theme.sync_terminals = v;
            ctx_term.save_and_reload("Terminal theme sync updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_btop = ctx.cfg.borrow().theme.sync_btop;
    let ctx_btop = ctx.clone();
    targets_box.append(&switch_row(
        "btop System Monitor",
        "Generates pure-AMOLED btop theme with active accent meters",
        cur_btop,
        move |v| {
            ctx_btop.cfg.borrow_mut().theme.sync_btop = v;
            ctx_btop.save_and_reload("btop theme sync updated");
        },
    ));

    targets_box.append(&row_sep());
    let cur_hypr = ctx.cfg.borrow().theme.sync_hyprland;
    let ctx_hypr = ctx.clone();
    targets_box.append(&switch_row(
        "Hyprland Color Variables",
        "Exports $rivet_accent and surface tokens to ~/.config/hypr/rivet-colors.conf",
        cur_hypr,
        move |v| {
            ctx_hypr.cfg.borrow_mut().theme.sync_hyprland = v;
            ctx_hypr.save_and_reload("Hyprland colors sync updated");
        },
    ));

    targets_box.append(&row_sep());
    let sync_now_row = setting_row(
        "Push Palette Now",
        "Re-generate all enabled system theme files immediately",
    );
    let sync_btn = Button::with_label("Sync All Apps");
    sync_btn.add_css_class("action-btn");
    sync_btn.add_css_class("primary");
    sync_btn.set_valign(Align::Center);
    let ctx_sn = ctx.clone();
    sync_btn.connect_clicked(move |_| {
        ctx_sn.save_and_reload("System-wide AMOLED theme synced");
    });
    sync_now_row.append(&sync_btn);
    targets_box.append(&sync_now_row);

    g3.append(&targets_box);
    page.append(&g3);
    page
}

// ── PAGE 2: DYNAMIC ISLAND ────────────────────────────────────────────────
fn build_notch_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Dynamic Island",
        "Customize notch typography, clock appearance, audio visualizer, and notification droplets.",
    );

    page.append(&section_title("Clock & Typography"));
    let g1 = group_box();

    let cur_nfont = ctx.cfg.borrow().notch.font_family.clone();
    let ctx_nf = ctx.clone();
    g1.append(&font_row(
        "Notch Font",
        "Typeface for notifications, media titles, and OSDs",
        &ctx.fonts,
        &cur_nfont,
        move |fam| {
            ctx_nf.cfg.borrow_mut().notch.font_family = fam;
            ctx_nf.save_and_reload("Notch font saved");
        },
    ));
    g1.append(&row_sep());

    let cur_cfont = ctx.cfg.borrow().notch.clock_font_family.clone();
    let ctx_cf = ctx.clone();
    g1.append(&font_row(
        "Clock Font",
        "Dedicated typeface for the idle notch clock",
        &ctx.fonts,
        &cur_cfont,
        move |fam| {
            ctx_cf.cfg.borrow_mut().notch.clock_font_family = fam;
            ctx_cf.save_and_reload("Clock font saved");
        },
    ));
    g1.append(&row_sep());

    let style_row = setting_row(
        "Clock Style",
        "Visual layout in the idle and expanded notch",
    );
    let style_tray = GtkBox::new(Orientation::Horizontal, 2);
    style_tray.add_css_class("seg-tray");
    let styles = [
        ClockStyle::Modern,
        ClockStyle::DualTone,
        ClockStyle::Editorial,
        ClockStyle::Pro24,
    ];
    let style_btns: Rc<RefCell<Vec<(ClockStyle, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let cur_style = ClockStyle::from_str_id(&ctx.cfg.borrow().notch.clock_style);
    for st in styles {
        let b = Button::with_label(st.label());
        b.add_css_class("seg-btn");
        if st == cur_style {
            b.add_css_class("active");
        }
        let ctx_s = ctx.clone();
        let sb = style_btns.clone();
        b.connect_clicked(move |_| {
            ctx_s.cfg.borrow_mut().notch.clock_style = st.as_str_id().to_string();
            for (k, btn) in sb.borrow().iter() {
                if *k == st {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_s.save_and_reload("Clock style saved");
        });
        style_btns.borrow_mut().push((st, b.clone()));
        style_tray.append(&b);
    }
    style_row.append(&style_tray);
    g1.append(&style_row);
    g1.append(&row_sep());

    let cur_cc = ctx.cfg.borrow().notch.clock_color.clone();
    let ctx_cc = ctx.clone();
    g1.append(&color_row(
        "Clock Color",
        "Color of the notch clock digits",
        &cur_cc,
        move |hex| {
            ctx_cc.cfg.borrow_mut().notch.clock_color = hex;
            ctx_cc.save_and_reload("Notch clock color saved");
        },
    ));
    g1.append(&row_sep());

    let cur_cs = ctx.cfg.borrow().notch.clock_size_scale * 100.0;
    let ctx_cs = ctx.clone();
    g1.append(&slider_row(
        "Clock Size",
        "Scale idle notch clock typography",
        75.0,
        140.0,
        5.0,
        cur_cs,
        "%",
        move |v| {
            ctx_cs.cfg.borrow_mut().notch.clock_size_scale = v / 100.0;
            ctx_cs.save_and_reload_debounced("Clock scale saved");
        },
    ));
    page.append(&g1);

    page.append(&section_title("Audio Visualizer & Notifications"));
    let g2 = group_box();

    let cur_vc = ctx.cfg.borrow().notch.visualizer_color.clone();
    let ctx_vc = ctx.clone();
    g2.append(&color_row(
        "Visualizer Color",
        "Bar color for live music playback",
        &cur_vc,
        move |hex| {
            ctx_vc.cfg.borrow_mut().notch.visualizer_color = hex;
            ctx_vc.save_and_reload("Visualizer color saved");
        },
    ));
    g2.append(&row_sep());

    let cur_vs = ctx.cfg.borrow().notch.visualizer_sensitivity * 100.0;
    let ctx_vs = ctx.clone();
    g2.append(&slider_row(
        "Visualizer Sensitivity",
        "Responsiveness of the 5-band audio bars",
        40.0,
        250.0,
        5.0,
        cur_vs,
        "%",
        move |v| {
            ctx_vs.cfg.borrow_mut().notch.visualizer_sensitivity = v / 100.0;
            ctx_vs.save_and_reload_debounced("Sensitivity saved");
        },
    ));
    g2.append(&row_sep());

    let cur_dt = ctx.cfg.borrow().notch.notification_dot_timeout_secs as f64;
    let ctx_dt = ctx.clone();
    g2.append(&slider_row(
        "Notification Dot Timeout",
        "Clear collected dots automatically after this time",
        5.0,
        300.0,
        5.0,
        cur_dt,
        "s",
        move |v| {
            ctx_dt.cfg.borrow_mut().notch.notification_dot_timeout_secs = v.round() as u64;
            ctx_dt.save_and_reload_debounced("Timeout saved");
        },
    ));
    g2.append(&row_sep());

    let cur_res = ctx.cfg.borrow().notch.show_system_resources;
    let ctx_res = ctx.clone();
    g2.append(&switch_row(
        "Hub System Telemetry",
        "Show live CPU, RAM, and temperature in expanded idle notch",
        cur_res,
        move |v| {
            ctx_res.cfg.borrow_mut().notch.show_system_resources = v;
            ctx_res.save_and_reload("Telemetry updated");
        },
    ));
    g2.append(&row_sep());

    let cur_conn = ctx.cfg.borrow().notch.show_connectivity_icons;
    let ctx_conn = ctx.clone();
    g2.append(&switch_row(
        "Connectivity Badges",
        "Show Wi-Fi and Bluetooth state in the notch",
        cur_conn,
        move |v| {
            ctx_conn.cfg.borrow_mut().notch.show_connectivity_icons = v;
            ctx_conn.save_and_reload("Connectivity badges updated");
        },
    ));
    g2.append(&row_sep());

    let cur_lyr = ctx.cfg.borrow().notch.show_lyrics_on_hover;
    let ctx_lyr = ctx.clone();
    g2.append(&switch_row(
        "Hover Lyrics",
        "Show synced LRCLIB lyrics when hovering active music",
        cur_lyr,
        move |v| {
            ctx_lyr.cfg.borrow_mut().notch.show_lyrics_on_hover = v;
            ctx_lyr.save_and_reload("Hover lyrics updated");
        },
    ));
    g2.append(&row_sep());

    let cur_nah = ctx.cfg.borrow().notch.auto_hide;
    let ctx_nah = ctx.clone();
    g2.append(&switch_row(
        "Auto-Hide Dynamic Island",
        "Hide the notch when idle; turn off to always show it",
        cur_nah,
        move |v| {
            ctx_nah.cfg.borrow_mut().notch.auto_hide = v;
            ctx_nah.save_and_reload("Dynamic Island auto-hide updated");
        },
    ));
    page.append(&g2);
    page
}

// ── PAGE 3: LOCK SCREEN ───────────────────────────────────────────────────
fn build_lock_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Lock Screen",
        "Switch between Liquid Glass and Plain lock screen styles, and customize typography, colors, and widgets.",
    );

    page.append(&section_title("Style & Material"));
    let g_style = group_box();

    let cur_style = ctx.cfg.borrow().lock_screen.style;
    let liquid_group = GtkBox::new(Orientation::Vertical, 0);
    liquid_group.set_visible(cur_style == LockScreenStyle::LiquidGlass);
    let plain_group = GtkBox::new(Orientation::Vertical, 0);
    plain_group.set_visible(cur_style == LockScreenStyle::Plain);

    let style_row = setting_row(
        "Lock Screen Style",
        "Choose between refractive Liquid Glass or a clean Plain matte layout",
    );
    let style_tray = GtkBox::new(Orientation::Horizontal, 2);
    style_tray.add_css_class("seg-tray");
    let styles = [
        ("Liquid Glass", LockScreenStyle::LiquidGlass),
        ("Plain", LockScreenStyle::Plain),
    ];
    let style_btns: Rc<RefCell<Vec<(LockScreenStyle, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, st) in styles {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if cur_style == st {
            b.add_css_class("active");
        }
        let ctx_s = ctx.clone();
        let btns = style_btns.clone();
        let lg = liquid_group.clone();
        let pg = plain_group.clone();
        b.connect_clicked(move |_| {
            ctx_s.cfg.borrow_mut().lock_screen.style = st;
            for (kind, btn) in btns.borrow().iter() {
                if *kind == st {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            lg.set_visible(st == LockScreenStyle::LiquidGlass);
            pg.set_visible(st == LockScreenStyle::Plain);
            let msg = match st {
                LockScreenStyle::LiquidGlass => "Liquid Glass lock screen enabled",
                LockScreenStyle::Plain => "Plain lock screen enabled",
            };
            ctx_s.save_and_reload(msg);
        });
        style_btns.borrow_mut().push((st, b.clone()));
        style_tray.append(&b);
    }
    style_row.append(&style_tray);
    g_style.append(&style_row);
    g_style.append(&row_sep());

    let cur_rounded = ctx.cfg.borrow().lock_screen.clock_rounded;
    let ctx_rnd = ctx.clone();
    g_style.append(&switch_row(
        "Rounded Clock Corners",
        "Smooth rounded clock terminals for Liquid Glass and Plain styles",
        cur_rounded,
        move |v| {
            ctx_rnd.cfg.borrow_mut().lock_screen.clock_rounded = v;
            ctx_rnd.save_and_reload("Lock clock corners saved");
        },
    ));

    liquid_group.append(&row_sep());
    let cur_lthick = ctx.cfg.borrow().lock_screen.glass_thickness.round();
    let ctx_lthick = ctx.clone();
    liquid_group.append(&slider_row(
        "Glass Thickness",
        "Controls the width of curved border refraction on lock screen glass",
        6.0,
        32.0,
        1.0,
        cur_lthick,
        "px",
        move |v| {
            ctx_lthick.cfg.borrow_mut().lock_screen.glass_thickness = v.clamp(6.0, 32.0);
            ctx_lthick.save_and_reload_debounced("Glass thickness saved");
        },
    ));
    liquid_group.append(&row_sep());
    let cur_refr = ctx.cfg.borrow().lock_screen.glass_refraction * 100.0;
    let ctx_refr = ctx.clone();
    liquid_group.append(&slider_row(
        "Glass Refraction",
        "Optical bending strength along Liquid Glass edges",
        25.0,
        175.0,
        5.0,
        cur_refr,
        "%",
        move |v| {
            ctx_refr.cfg.borrow_mut().lock_screen.glass_refraction = v / 100.0;
            ctx_refr.save_and_reload_debounced("Glass refraction saved");
        },
    ));
    liquid_group.append(&row_sep());
    let cur_rim = ctx.cfg.borrow().lock_screen.glass_rim_opacity * 100.0;
    let ctx_rim = ctx.clone();
    liquid_group.append(&slider_row(
        "Glass Specular Rim",
        "Intensity of the soft Fresnel highlight along glass borders",
        0.0,
        150.0,
        5.0,
        cur_rim,
        "%",
        move |v| {
            ctx_rim.cfg.borrow_mut().lock_screen.glass_rim_opacity = v / 100.0;
            ctx_rim.save_and_reload_debounced("Glass rim saved");
        },
    ));
    g_style.append(&liquid_group);

    plain_group.append(&row_sep());
    let cur_plain_op = ctx.cfg.borrow().lock_screen.plain_card_opacity * 100.0;
    let ctx_po = ctx.clone();
    plain_group.append(&slider_row(
        "Card Opacity",
        "Matte capsule fill opacity for password, media, and notifications",
        10.0,
        85.0,
        5.0,
        cur_plain_op,
        "%",
        move |v| {
            ctx_po.cfg.borrow_mut().lock_screen.plain_card_opacity = v / 100.0;
            ctx_po.save_and_reload_debounced("Plain card opacity saved");
        },
    ));
    g_style.append(&plain_group);
    page.append(&g_style);

    page.append(&section_title("Typography & Colors"));
    let g1 = group_box();

    let cur_lf = ctx.cfg.borrow().lock_screen.font_family.clone();
    let ctx_lf = ctx.clone();
    g1.append(&font_row(
        "Interface Font",
        "Font for date, greeting, lyrics, and account pill",
        &ctx.fonts,
        &cur_lf,
        move |fam| {
            ctx_lf.cfg.borrow_mut().lock_screen.font_family = fam;
            ctx_lf.save_and_reload("Lock UI font saved");
        },
    ));
    g1.append(&row_sep());

    let cur_lcf = ctx.cfg.borrow().lock_screen.clock_font_family.clone();
    let ctx_lcf = ctx.clone();
    g1.append(&font_row(
        "Clock Font",
        "Display typeface for the lock screen clock",
        &ctx.fonts,
        &cur_lcf,
        move |fam| {
            ctx_lcf.cfg.borrow_mut().lock_screen.clock_font_family = fam;
            ctx_lcf.save_and_reload("Lock clock font saved");
        },
    ));
    g1.append(&row_sep());

    let cur_sz = ctx.cfg.borrow().lock_screen.clock_size;
    let ctx_sz = ctx.clone();
    g1.append(&slider_row(
        "Clock Size",
        "Height of the lock screen time digits",
        64.0,
        150.0,
        2.0,
        cur_sz,
        "pt",
        move |v| {
            ctx_sz.cfg.borrow_mut().lock_screen.clock_size = v;
            ctx_sz.save_and_reload_debounced("Lock clock size saved");
        },
    ));
    g1.append(&row_sep());

    let cur_cc = ctx.cfg.borrow().lock_screen.clock_color.clone();
    let ctx_cc = ctx.clone();
    g1.append(&color_row(
        "Clock Color",
        "Primary color for lock screen digits",
        &cur_cc,
        move |hex| {
            ctx_cc.cfg.borrow_mut().lock_screen.clock_color = hex;
            ctx_cc.save_and_reload("Lock clock color saved");
        },
    ));
    g1.append(&row_sep());

    let cur_dc = ctx.cfg.borrow().lock_screen.date_color.clone();
    let ctx_dc = ctx.clone();
    g1.append(&color_row(
        "Date & Greeting Color",
        "Color for the date line and optional personal greeting",
        &cur_dc,
        move |hex| {
            ctx_dc.cfg.borrow_mut().lock_screen.date_color = hex;
            ctx_dc.save_and_reload("Lock date color saved");
        },
    ));
    g1.append(&row_sep());

    let cur_ac = ctx.cfg.borrow().lock_screen.accent_color.clone();
    let ctx_ac = ctx.clone();
    g1.append(&color_row(
        "Password Capsule Accent",
        "Color for verifying pulse and account ring",
        &cur_ac,
        move |hex| {
            ctx_ac.cfg.borrow_mut().lock_screen.accent_color = hex;
            ctx_ac.save_and_reload("Lock accent saved");
        },
    ));
    page.append(&g1);

    page.append(&section_title("Elements & Atmosphere"));
    let g2 = group_box();

    let cur_scrim = ctx.cfg.borrow().lock_screen.scrim_opacity * 100.0;
    let ctx_sc = ctx.clone();
    g2.append(&slider_row(
        "Wallpaper Dim Scrim",
        "Subtle darkening over wallpaper for crisp legibility",
        0.0,
        85.0,
        1.0,
        cur_scrim,
        "%",
        move |v| {
            ctx_sc.cfg.borrow_mut().lock_screen.scrim_opacity = v / 100.0;
            ctx_sc.save_and_reload_debounced("Scrim saved");
        },
    ));
    g2.append(&row_sep());

    let greet_row = setting_row("Greeting Line", "Optional text shown under the date");
    let greet_entry = Entry::new();
    greet_entry.add_css_class("text-entry");
    greet_entry.set_placeholder_text(Some("Leave empty to hide"));
    greet_entry.set_text(&ctx.cfg.borrow().lock_screen.greeting);
    let ctx_gr = ctx.clone();
    greet_entry.connect_changed(move |e| {
        ctx_gr.cfg.borrow_mut().lock_screen.greeting = e.text().to_string();
        ctx_gr.save_and_reload_debounced("Greeting saved");
    });
    greet_row.append(&greet_entry);
    g2.append(&greet_row);
    g2.append(&row_sep());

    let cur_mp = ctx.cfg.borrow().lock_screen.show_media_player;
    let ctx_mp = ctx.clone();
    g2.append(&switch_row(
        "Media Player",
        "Show album art and playback controls while audio plays",
        cur_mp,
        move |v| {
            ctx_mp.cfg.borrow_mut().lock_screen.show_media_player = v;
            ctx_mp.save_and_reload("Lock media updated");
        },
    ));
    g2.append(&row_sep());

    let cur_ly = ctx.cfg.borrow().lock_screen.show_lyrics;
    let ctx_ly = ctx.clone();
    g2.append(&switch_row(
        "Synced Lyrics",
        "Display live synchronized lyrics above the media card",
        cur_ly,
        move |v| {
            ctx_ly.cfg.borrow_mut().lock_screen.show_lyrics = v;
            ctx_ly.save_and_reload("Lock lyrics updated");
        },
    ));
    g2.append(&row_sep());

    let cur_ap = ctx.cfg.borrow().lock_screen.show_account_pill;
    let ctx_ap = ctx.clone();
    g2.append(&switch_row(
        "Account Avatar Pill",
        "Show ~/.face avatar and user identity",
        cur_ap,
        move |v| {
            ctx_ap.cfg.borrow_mut().lock_screen.show_account_pill = v;
            ctx_ap.save_and_reload("Account pill updated");
        },
    ));
    g2.append(&row_sep());

    let cur_bm = ctx.cfg.borrow().lock_screen.show_brand_mark;
    let ctx_bm = ctx.clone();
    g2.append(&switch_row(
        "Rivet Emblem",
        "Subtle top-left brand mark on the lock screen",
        cur_bm,
        move |v| {
            ctx_bm.cfg.borrow_mut().lock_screen.show_brand_mark = v;
            ctx_bm.save_and_reload("Brand mark updated");
        },
    ));
    g2.append(&row_sep());

    let cur_aod = ctx.cfg.borrow().lock_screen.aod_enabled;
    let ctx_aod = ctx.clone();
    g2.append(&switch_row(
        "Always-On Display (AOD)",
        "Fade to pure AMOLED black with dim burn-in-safe clock when idle",
        cur_aod,
        move |v| {
            ctx_aod.cfg.borrow_mut().lock_screen.aod_enabled = v;
            ctx_aod.save_and_reload("AOD setting saved");
        },
    ));
    g2.append(&row_sep());

    let cur_aod_t = ctx.cfg.borrow().lock_screen.aod_timeout_secs as f64;
    let ctx_aod_t = ctx.clone();
    g2.append(&slider_row(
        "AOD Inactivity Delay",
        "Seconds of inactivity on lock screen before entering AOD",
        5.0,
        180.0,
        5.0,
        cur_aod_t,
        "s",
        move |v| {
            ctx_aod_t.cfg.borrow_mut().lock_screen.aod_timeout_secs = v.round() as u64;
            ctx_aod_t.save_and_reload_debounced("AOD delay saved");
        },
    ));
    g2.append(&row_sep());

    let preview_row = setting_row(
        "Preview Lock Screen",
        "Lock your session immediately to inspect your layout",
    );
    let preview_btn = Button::with_label("Lock Now");
    preview_btn.add_css_class("action-btn");
    preview_btn.add_css_class("primary");
    preview_btn.connect_clicked(|_| run_rivetctl(&["lock"]));
    preview_row.append(&preview_btn);
    g2.append(&preview_row);
    page.append(&g2);
    page
}

// ── PAGE 4: DOCK & LAUNCHER ───────────────────────────────────────────────
fn build_dock_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Dock & Launcher",
        "Adjust edge-trigger timing, dock icon proportions, and the Application Finder grid.",
    );

    page.append(&section_title("Dock"));
    let g1 = group_box();

    let cur_dwell = ctx.cfg.borrow().edge_dwell_ms as f64;
    let ctx_dw = ctx.clone();
    g1.append(&slider_row(
        "Edge Dwell Delay",
        "Hover duration before revealing Dock or edge panels",
        40.0,
        400.0,
        10.0,
        cur_dwell,
        "ms",
        move |v| {
            ctx_dw.cfg.borrow_mut().edge_dwell_ms = v.round() as u32;
            ctx_dw.save_and_reload_debounced("Edge dwell saved");
        },
    ));
    g1.append(&row_sep());

    let cur_di = ctx.cfg.borrow().dock.icon_size;
    let ctx_di = ctx.clone();
    g1.append(&slider_row(
        "Icon Size",
        "Base icon size in the bottom dock",
        32.0,
        64.0,
        2.0,
        cur_di,
        "px",
        move |v| {
            ctx_di.cfg.borrow_mut().dock.icon_size = v;
            ctx_di.save_and_reload_debounced("Dock icon size saved");
        },
    ));
    g1.append(&row_sep());

    let cur_ds = ctx.cfg.borrow().dock.active_scale * 100.0;
    let ctx_ds = ctx.clone();
    g1.append(&slider_row(
        "Active App Magnification",
        "Scale factor for the centered active app",
        100.0,
        145.0,
        2.0,
        cur_ds,
        "%",
        move |v| {
            ctx_ds.cfg.borrow_mut().dock.active_scale = v / 100.0;
            ctx_ds.save_and_reload_debounced("Magnification saved");
        },
    ));
    g1.append(&row_sep());

    let cur_ah = ctx.cfg.borrow().dock.auto_hide;
    let ctx_ah = ctx.clone();
    g1.append(&switch_row(
        "Auto-Hide Dock",
        "Hide dock until bottom-edge hover; turn off to always show it",
        cur_ah,
        move |v| {
            ctx_ah.cfg.borrow_mut().dock.auto_hide = v;
            ctx_ah.save_and_reload("Auto-hide updated");
        },
    ));
    g1.append(&row_sep());

    let cur_rd = ctx.cfg.borrow().dock.show_running_dots;
    let ctx_rd = ctx.clone();
    g1.append(&switch_row(
        "Running Indicators",
        "Show subtle status dots beneath open apps",
        cur_rd,
        move |v| {
            ctx_rd.cfg.borrow_mut().dock.show_running_dots = v;
            ctx_rd.save_and_reload("Running dots updated");
        },
    ));
    page.append(&g1);

    page.append(&section_title("Application Finder"));
    let g2 = group_box();

    let cur_af = ctx.cfg.borrow().app_finder.font_family.clone();
    let ctx_af = ctx.clone();
    g2.append(&font_row(
        "Launcher Font",
        "Typeface used inside the bottom-left Application Finder",
        &ctx.fonts,
        &cur_af,
        move |fam| {
            ctx_af.cfg.borrow_mut().app_finder.font_family = fam;
            ctx_af.save_and_reload("Launcher font saved");
        },
    ));
    g2.append(&row_sep());

    let cur_cols = ctx.cfg.borrow().app_finder.columns as f64;
    let ctx_cols = ctx.clone();
    g2.append(&slider_row(
        "Grid Columns",
        "Number of icon columns in the launcher",
        3.0,
        6.0,
        1.0,
        cur_cols,
        " cols",
        move |v| {
            ctx_cols.cfg.borrow_mut().app_finder.columns = v.round() as u32;
            ctx_cols.save_and_reload_debounced("Launcher columns saved");
        },
    ));
    g2.append(&row_sep());

    let cur_ag = ctx.cfg.borrow().app_finder.accent_glow;
    let ctx_ag = ctx.clone();
    g2.append(&switch_row(
        "Per-App Accent Tint",
        "Tint selected tiles with each icon's dominant color",
        cur_ag,
        move |v| {
            ctx_ag.cfg.borrow_mut().app_finder.accent_glow = v;
            ctx_ag.save_and_reload("App tint updated");
        },
    ));
    page.append(&g2);
    page
}

// ── PAGE 5: WIDGET MAKER ──────────────────────────────────────────────────
fn build_widgets_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Widget Maker",
        "Craft custom desktop widgets and fine-tune size, surface, typography, and colors live.",
    );

    let layout = Rc::new(RefCell::new(DesktopWidgetsLayout::load()));
    let selected_id: Rc<RefCell<Option<u64>>> =
        Rc::new(RefCell::new(layout.borrow().widgets.first().map(|w| w.id)));

    page.append(&section_title("Desktop Canvas"));
    let g1 = group_box();

    let lay_en = layout.clone();
    let ctx_en = ctx.clone();
    let cur_en = layout.borrow().enabled;
    g1.append(&switch_row(
        "Enable Desktop Widgets",
        "Show widgets behind all windows on your desktop wallpaper",
        cur_en,
        move |v| {
            lay_en.borrow_mut().enabled = v;
            let _ = lay_en.borrow().save();
            run_rivetctl(&["reload"]);
            ctx_en.set_status(if v {
                "Desktop widgets enabled"
            } else {
                "Desktop widgets hidden"
            });
        },
    ));
    g1.append(&row_sep());

    let edit_row = setting_row(
        "Interactive Desktop Edit",
        "Drag widgets directly on your wallpaper or snap them to the 12 px grid",
    );
    let edit_btn = Button::with_label("Edit on Desktop");
    edit_btn.add_css_class("action-btn");
    edit_btn.set_valign(Align::Center);
    let ctx_ed = ctx.clone();
    edit_btn.connect_clicked(move |_| {
        run_rivetctl(&["open", "widgets"]);
        ctx_ed.set_status("Desktop widget edit mode opened");
    });
    edit_row.append(&edit_btn);
    g1.append(&edit_row);
    g1.append(&row_sep());

    // Add widget strip
    let add_row = setting_row(
        "Add Widget",
        "Create a custom token widget or drop in a built-in module",
    );
    let add_wrap = GtkBox::new(Orientation::Vertical, 6);
    add_wrap.set_valign(Align::Center);
    let add_top = GtkBox::new(Orientation::Horizontal, 6);
    let add_bot = GtkBox::new(Orientation::Horizontal, 6);

    let selector_strip = GtkBox::new(Orientation::Horizontal, 6);
    let inspector_host = GtkBox::new(Orientation::Vertical, 0);

    let rebuild_slot: WidgetRebuildSlot = Rc::new(RefCell::new(None));

    let kinds_top = [
        ("+ Custom", DesktopWidgetKind::Custom, true),
        ("+ Clock", DesktopWidgetKind::Clock, false),
        ("+ Weather", DesktopWidgetKind::Weather, false),
        ("+ Media", DesktopWidgetKind::Media, false),
    ];
    let kinds_bot = [
        ("+ Calendar", DesktopWidgetKind::Calendar, false),
        ("+ Notes", DesktopWidgetKind::Notes, false),
        ("+ System", DesktopWidgetKind::Telemetry, false),
    ];

    for (label, kind, primary) in kinds_top.into_iter().chain(kinds_bot) {
        let btn = Button::with_label(label);
        btn.add_css_class("action-btn");
        if primary {
            btn.add_css_class("primary");
        }
        let lay_c = layout.clone();
        let sel_c = selected_id.clone();
        let ctx_c = ctx.clone();
        let rb_c = rebuild_slot.clone();
        btn.connect_clicked(move |_| {
            let new_id = lay_c.borrow_mut().add_widget(kind, 1920.0, 1080.0);
            *sel_c.borrow_mut() = Some(new_id);
            if lay_c.borrow().save().is_ok() {
                run_rivetctl(&["reload"]);
                ctx_c.set_status(&format!("Added {} widget", kind.label()));
            }
            if let Some(f) = rb_c.borrow().as_ref() {
                f();
            }
        });
        if matches!(
            kind,
            DesktopWidgetKind::Custom
                | DesktopWidgetKind::Clock
                | DesktopWidgetKind::Weather
                | DesktopWidgetKind::Media
        ) {
            add_top.append(&btn);
        } else {
            add_bot.append(&btn);
        }
    }
    add_wrap.append(&add_top);
    add_wrap.append(&add_bot);
    add_row.append(&add_wrap);
    g1.append(&add_row);
    page.append(&g1);

    // Active widgets selector
    page.append(&section_title("Placed Widgets"));
    let g_sel = group_box();
    let sel_row = GtkBox::new(Orientation::Vertical, 10);
    sel_row.add_css_class("setting-row");

    let sel_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .vscrollbar_policy(gtk::PolicyType::Never)
        .child(&selector_strip)
        .build();
    sel_row.append(&sel_scroll);

    let act_bar = GtkBox::new(Orientation::Horizontal, 8);
    let dup_btn = Button::with_label("Duplicate Selected");
    dup_btn.add_css_class("action-btn");
    let del_btn = Button::with_label("Delete Selected");
    del_btn.add_css_class("action-btn");
    del_btn.add_css_class("danger");

    {
        let lay_c = layout.clone();
        let sel_c = selected_id.clone();
        let ctx_c = ctx.clone();
        let rb_c = rebuild_slot.clone();
        dup_btn.connect_clicked(move |_| {
            let cur = *sel_c.borrow();
            if let Some(cid) = cur {
                let cloned = lay_c.borrow().widgets.iter().find(|w| w.id == cid).cloned();
                if let Some(src) = cloned {
                    let new_id = lay_c.borrow_mut().add_widget(src.kind, 1920.0, 1080.0);
                    if let Some(dst) = lay_c
                        .borrow_mut()
                        .widgets
                        .iter_mut()
                        .find(|w| w.id == new_id)
                    {
                        dst.size = src.size;
                        dst.style = src.style;
                        dst.x = src.x + 24.0;
                        dst.y = src.y + 24.0;
                    }
                    *sel_c.borrow_mut() = Some(new_id);
                    if lay_c.borrow().save().is_ok() {
                        run_rivetctl(&["reload"]);
                        ctx_c.set_status("Widget duplicated");
                    }
                    if let Some(f) = rb_c.borrow().as_ref() {
                        f();
                    }
                }
            }
        });
    }
    {
        let lay_c = layout.clone();
        let sel_c = selected_id.clone();
        let ctx_c = ctx.clone();
        let rb_c = rebuild_slot.clone();
        del_btn.connect_clicked(move |_| {
            let cur = *sel_c.borrow();
            if let Some(cid) = cur {
                {
                    let mut l = lay_c.borrow_mut();
                    l.widgets.retain(|w| w.id != cid);
                    *sel_c.borrow_mut() = l.widgets.first().map(|w| w.id);
                }
                if lay_c.borrow().save().is_ok() {
                    run_rivetctl(&["reload"]);
                    ctx_c.set_status("Widget removed");
                }
                if let Some(f) = rb_c.borrow().as_ref() {
                    f();
                }
            }
        });
    }

    act_bar.append(&dup_btn);
    act_bar.append(&del_btn);
    sel_row.append(&act_bar);
    g_sel.append(&sel_row);
    page.append(&g_sel);
    page.append(&inspector_host);

    // Master rebuilder for selector strip + detailed inspector
    let lay_rb = layout.clone();
    let sel_rb = selected_id.clone();
    let strip_rb = selector_strip.clone();
    let host_rb = inspector_host.clone();
    let ctx_rb = ctx.clone();
    let rb_self = rebuild_slot.clone();

    let rebuilder: Rc<dyn Fn()> = Rc::new(move || {
        while let Some(c) = strip_rb.first_child() {
            strip_rb.remove(&c);
        }
        while let Some(c) = host_rb.first_child() {
            host_rb.remove(&c);
        }

        let widgets_snapshot = lay_rb.borrow().widgets.clone();
        let cur_id = *sel_rb.borrow();
        let active_id = cur_id
            .filter(|id| widgets_snapshot.iter().any(|w| w.id == *id))
            .or_else(|| widgets_snapshot.first().map(|w| w.id));
        *sel_rb.borrow_mut() = active_id;

        if widgets_snapshot.is_empty() {
            let empty = Label::new(Some(
                "No widgets placed yet. Click + Custom or any module above to begin.",
            ));
            empty.add_css_class("row-desc");
            empty.set_halign(Align::Start);
            strip_rb.append(&empty);
            return;
        }

        for w in &widgets_snapshot {
            let tag =
                if w.kind == DesktopWidgetKind::Custom && !w.style.custom_title.trim().is_empty() {
                    format!("#{} {}", w.id, w.style.custom_title.trim())
                } else {
                    format!("#{} {}", w.id, w.kind.label())
                };
            let b = Button::with_label(&tag);
            b.add_css_class("seg-btn");
            if Some(w.id) == active_id {
                b.add_css_class("active");
            }
            let wid = w.id;
            let sel_c = sel_rb.clone();
            let rb_c = rb_self.clone();
            b.connect_clicked(move |_| {
                *sel_c.borrow_mut() = Some(wid);
                schedule_widget_rebuild(&rb_c);
            });
            strip_rb.append(&b);
        }

        let Some(wid) = active_id else {
            return;
        };
        let Some(w) = widgets_snapshot.into_iter().find(|x| x.id == wid) else {
            return;
        };

        populate_widget_inspector(&host_rb, &ctx_rb, &lay_rb, &w, &rb_self);
    });

    *rebuild_slot.borrow_mut() = Some(rebuilder.clone());
    rebuilder();

    page
}

type WidgetRebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

thread_local! {
    static WIDGET_SYNC_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn schedule_widget_rebuild(slot: &WidgetRebuildSlot) {
    let slot_c = slot.clone();
    gtk::glib::idle_add_local_once(move || {
        if let Some(f) = slot_c.borrow().as_ref() {
            f();
        }
    });
}

fn schedule_widget_save(lay: &Rc<RefCell<DesktopWidgetsLayout>>, c: &AppCtx, msg: &str) {
    let gen_id = WIDGET_SYNC_GEN.with(|g| {
        let next = g.get().wrapping_add(1);
        g.set(next);
        next
    });
    let lay_c = lay.clone();
    let ctx_c = c.clone();
    let msg_s = msg.to_string();
    gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(80), move || {
        let current = WIDGET_SYNC_GEN.with(std::cell::Cell::get);
        if current != gen_id {
            return;
        }
        if lay_c.borrow().save().is_ok() {
            run_rivetctl(&["reload"]);
            ctx_c.set_status(&msg_s);
        }
    });
}

fn mutate_widget(
    lay: &Rc<RefCell<DesktopWidgetsLayout>>,
    wid: u64,
    c: &AppCtx,
    msg: &str,
    f: impl FnOnce(&mut rivet_desktop_widgets::model::PlacedDesktopWidget),
) {
    {
        let mut guard = lay.borrow_mut();
        if let Some(target) = guard.widgets.iter_mut().find(|item| item.id == wid) {
            f(target);
        }
    }
    schedule_widget_save(lay, c, msg);
}

fn populate_widget_inspector(
    host: &GtkBox,
    ctx: &AppCtx,
    layout: &Rc<RefCell<DesktopWidgetsLayout>>,
    w: &rivet_desktop_widgets::model::PlacedDesktopWidget,
    rebuild_slot: &WidgetRebuildSlot,
) {
    let wid = w.id;

    // ── 1. CONTENT (Custom Widget or Notes) ──
    if w.kind == DesktopWidgetKind::Custom {
        host.append(&section_title("Custom Content & Live Tokens"));
        let gc = group_box();

        let title_row = setting_row("Widget Title", "Header displayed at the top of the widget");
        let title_entry = Entry::new();
        title_entry.set_text(&w.style.custom_title);
        title_entry.set_width_request(260);
        let lay_t = layout.clone();
        let ctx_t = ctx.clone();
        title_entry.connect_changed(move |e| {
            let txt = e.text().to_string();
            mutate_widget(&lay_t, wid, &ctx_t, "Widget title updated", |target| {
                target.style.custom_title = txt;
            });
        });
        title_row.append(&title_entry);
        gc.append(&title_row);
        gc.append(&row_sep());

        let body_row = setting_row(
            "Body Template",
            "Use \\n for line breaks and dynamic tokens below for live values",
        );
        let body_entry = Entry::new();
        body_entry.set_text(&w.style.custom_body.replace('\n', "\\n"));
        body_entry.set_width_request(300);
        let lay_b = layout.clone();
        let ctx_b = ctx.clone();
        body_entry.connect_changed(move |e| {
            let txt = e.text().to_string().replace("\\n", "\n");
            mutate_widget(&lay_b, wid, &ctx_b, "Widget template updated", |target| {
                target.style.custom_body = txt;
            });
        });
        body_row.append(&body_entry);
        gc.append(&body_row);
        gc.append(&row_sep());

        // Token helper chips
        let tok_box = GtkBox::new(Orientation::Vertical, 6);
        tok_box.add_css_class("setting-row");
        let tok_lbl = Label::new(Some("Insert Live Token"));
        tok_lbl.set_halign(Align::Start);
        tok_lbl.add_css_class("row-desc");
        tok_box.append(&tok_lbl);

        let tokens = [
            "{time}",
            "{time24}",
            "{date}",
            "{temp}",
            "{weather}",
            "{city}",
            "{cpu}",
            "{ram}",
            "{battery}",
            "{song}",
            "{artist}",
        ];
        let row1 = GtkBox::new(Orientation::Horizontal, 6);
        let row2 = GtkBox::new(Orientation::Horizontal, 6);
        for (idx, tok) in tokens.iter().enumerate() {
            let b = Button::with_label(tok);
            b.add_css_class("seg-btn");
            let be = body_entry.clone();
            let tok_s = (*tok).to_string();
            b.connect_clicked(move |_| {
                let cur = be.text().to_string();
                let next = if cur.is_empty() || cur.ends_with(' ') {
                    format!("{cur}{tok_s}")
                } else {
                    format!("{cur} {tok_s}")
                };
                be.set_text(&next);
            });
            if idx < 6 {
                row1.append(&b);
            } else {
                row2.append(&b);
            }
        }
        tok_box.append(&row1);
        tok_box.append(&row2);
        gc.append(&tok_box);
        host.append(&gc);
    } else if w.kind == DesktopWidgetKind::Notes {
        host.append(&section_title("Sticky Note"));
        let gn = group_box();
        let note_row = setting_row("Note Text", "Shown inside your desktop Notes widget");
        let note_entry = Entry::new();
        note_entry.set_text(&layout.borrow().note_text);
        note_entry.set_width_request(320);
        let lay_n = layout.clone();
        let ctx_n = ctx.clone();
        note_entry.connect_changed(move |e| {
            lay_n.borrow_mut().note_text = e.text().to_string();
            schedule_widget_save(&lay_n, &ctx_n, "Desktop note saved");
        });
        note_row.append(&note_entry);
        gn.append(&note_row);
        host.append(&gn);
    }

    // ── 2. GEOMETRY & POSITION (1 px Fine-Tuning) ──
    host.append(&section_title("Size, Padding & Placement"));
    let g_geo = group_box();
    let (eff_w, eff_h) = w.effective_dimensions();

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_geo.append(&slider_row(
            "Width",
            "Exact horizontal width (or drag the bottom-right corner on desktop)",
            140.0,
            680.0,
            1.0,
            eff_w,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget width updated", |t| {
                    t.style.custom_w = Some(v.round());
                });
            },
        ));
    }
    g_geo.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_geo.append(&slider_row(
            "Height",
            "Exact vertical height in pixels",
            64.0,
            520.0,
            1.0,
            eff_h,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget height updated", |t| {
                    t.style.custom_h = Some(v.round());
                });
            },
        ));
    }
    g_geo.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_geo.append(&slider_row(
            "Inner Padding",
            "Breathing room between card edge and content",
            6.0,
            40.0,
            1.0,
            w.style.padding,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget padding updated", |t| {
                    t.style.padding = v.round();
                });
            },
        ));
    }
    g_geo.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_geo.append(&slider_row(
            "X Position",
            "Exact horizontal offset from left screen edge",
            0.0,
            2400.0,
            1.0,
            w.x,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget X updated", |t| {
                    t.x = v.round();
                });
            },
        ));
    }
    g_geo.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_geo.append(&slider_row(
            "Y Position",
            "Exact vertical offset from top screen edge",
            48.0,
            1400.0,
            1.0,
            w.y,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget Y updated", |t| {
                    t.y = v.round();
                });
            },
        ));
    }
    g_geo.append(&row_sep());

    let rst_row = setting_row(
        "Reset Dimensions",
        "Revert width and height to default preset",
    );
    let rst_btn = Button::with_label("Reset Size");
    rst_btn.add_css_class("action-btn");
    rst_btn.set_valign(Align::Center);
    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let rb_c = rebuild_slot.clone();
        rst_btn.connect_clicked(move |_| {
            mutate_widget(&lay_c, wid, &ctx_c, "Widget size reset", |t| {
                t.style.custom_w = None;
                t.style.custom_h = None;
            });
            schedule_widget_rebuild(&rb_c);
        });
    }
    rst_row.append(&rst_btn);
    g_geo.append(&rst_row);
    host.append(&g_geo);

    // ── 3. SURFACE, GRADIENT, BORDER & SHADOW ──
    host.append(&section_title("Surface, Gradient & Depth"));
    let g_surf = group_box();

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&color_row(
            "Background Color",
            "Primary surface fill behind the widget",
            &w.style.bg_color,
            move |hex| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget background updated", |t| {
                    t.style.bg_color = hex;
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    let grad_box = GtkBox::new(Orientation::Vertical, 0);
    grad_box.set_visible(w.style.bg_gradient_enabled);
    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let gb_c = grad_box.clone();
        g_surf.append(&switch_row(
            "Two-Tone Gradient",
            "Blend background smoothly into a second color",
            w.style.bg_gradient_enabled,
            move |v| {
                gb_c.set_visible(v);
                mutate_widget(&lay_c, wid, &ctx_c, "Gradient toggled", |t| {
                    t.style.bg_gradient_enabled = v;
                });
            },
        ));
    }
    grad_box.append(&row_sep());
    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        grad_box.append(&color_row(
            "Second Gradient Color",
            "End color of the background gradient",
            &w.style.bg_color_2,
            move |hex| {
                mutate_widget(&lay_c, wid, &ctx_c, "Gradient color updated", |t| {
                    t.style.bg_color_2 = hex;
                });
            },
        ));
    }
    grad_box.append(&row_sep());
    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        grad_box.append(&slider_row(
            "Gradient Angle",
            "Direction of the background gradient in degrees",
            0.0,
            360.0,
            5.0,
            w.style.bg_gradient_angle,
            "°",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Gradient angle updated", |t| {
                    t.style.bg_gradient_angle = v.round();
                });
            },
        ));
    }
    g_surf.append(&grad_box);
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&slider_row(
            "Background Opacity",
            "0% for borderless floating text, 100% for solid OLED card",
            0.0,
            100.0,
            1.0,
            (w.style.bg_opacity * 100.0).round(),
            "%",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget opacity updated", |t| {
                    t.style.bg_opacity = (v / 100.0).clamp(0.0, 1.0);
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&slider_row(
            "Corner Radius",
            "Roundness of the widget corners",
            0.0,
            36.0,
            1.0,
            w.style.corner_radius,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Corner radius updated", |t| {
                    t.style.corner_radius = v.round();
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&slider_row(
            "Shadow Depth",
            "Subtle soft drop shadow behind the widget",
            0.0,
            100.0,
            5.0,
            (w.style.shadow_strength * 100.0).round(),
            "%",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Shadow depth updated", |t| {
                    t.style.shadow_strength = (v / 100.0).clamp(0.0, 1.0);
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&slider_row(
            "Border Thickness",
            "0 px for borderless OLED, up to 6 px crisp outline",
            0.0,
            6.0,
            0.5,
            w.style.border_width,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Border width updated", |t| {
                    t.style.border_width = v.clamp(0.0, 6.0);
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&color_row(
            "Border Color",
            "Stroke color when Border Thickness > 0",
            &w.style.border_color,
            move |hex| {
                mutate_widget(&lay_c, wid, &ctx_c, "Border color updated", |t| {
                    t.style.border_color = hex;
                });
            },
        ));
    }
    g_surf.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_surf.append(&slider_row(
            "Border Opacity",
            "Transparency of the optional border stroke",
            0.0,
            100.0,
            5.0,
            (w.style.border_opacity * 100.0).round(),
            "%",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Border opacity updated", |t| {
                    t.style.border_opacity = (v / 100.0).clamp(0.0, 1.0);
                });
            },
        ));
    }
    host.append(&g_surf);

    // ── 4. TYPOGRAPHY & COLORS ──
    host.append(&section_title("Typography & Colors"));
    let g_type = group_box();

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&font_row(
            "Font Family",
            "Typeface used for this widget",
            &ctx.fonts,
            &w.style.font_family,
            move |fam| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget font updated", |t| {
                    t.style.font_family = fam;
                });
            },
        ));
    }
    g_type.append(&row_sep());

    // Font Weight segmented control
    let wt_row = setting_row("Font Weight", "Stroke weight for custom text");
    let wt_tray = GtkBox::new(Orientation::Horizontal, 2);
    wt_tray.add_css_class("seg-tray");
    let weights = [
        ("Light", "Light"),
        ("Reg", "Normal"),
        ("Med", "Medium"),
        ("Semi", "SemiBold"),
        ("Bold", "Bold"),
    ];
    let wt_btns: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (lbl, val) in weights {
        let b = Button::with_label(lbl);
        b.add_css_class("seg-btn");
        if w.style.font_weight.eq_ignore_ascii_case(val) {
            b.add_css_class("active");
        }
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let wb_c = wt_btns.clone();
        let val_s = val.to_string();
        b.connect_clicked(move |_| {
            for (k, btn) in wb_c.borrow().iter() {
                if k == &val_s {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            let next = val_s.clone();
            mutate_widget(&lay_c, wid, &ctx_c, "Font weight updated", |t| {
                t.style.font_weight = next;
            });
        });
        wt_btns.borrow_mut().push((val.to_string(), b.clone()));
        wt_tray.append(&b);
    }
    wt_row.append(&wt_tray);
    g_type.append(&wt_row);
    g_type.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&slider_row(
            "Font Scale",
            "Scale typography up or down for this widget",
            70.0,
            180.0,
            2.0,
            (w.style.font_scale * 100.0).round(),
            "%",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Font scale updated", |t| {
                    t.style.font_scale = (v / 100.0).clamp(0.7, 1.8);
                });
            },
        ));
    }
    g_type.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&slider_row(
            "Letter Spacing",
            "Tracking between characters",
            -2.0,
            8.0,
            0.5,
            w.style.letter_spacing,
            " px",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Letter spacing updated", |t| {
                    t.style.letter_spacing = v.clamp(-2.0, 8.0);
                });
            },
        ));
    }
    g_type.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&slider_row(
            "Line Height",
            "Vertical spacing between lines of text",
            0.9,
            2.0,
            0.05,
            w.style.line_height,
            "x",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Line height updated", |t| {
                    t.style.line_height = v.clamp(0.9, 2.0);
                });
            },
        ));
    }
    g_type.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&slider_row(
            "Text Opacity",
            "Transparency of widget text",
            20.0,
            100.0,
            2.0,
            (w.style.text_opacity * 100.0).round(),
            "%",
            move |v| {
                mutate_widget(&lay_c, wid, &ctx_c, "Text opacity updated", |t| {
                    t.style.text_opacity = (v / 100.0).clamp(0.2, 1.0);
                });
            },
        ));
    }
    g_type.append(&row_sep());

    // Alignment segmented row
    let align_row = setting_row(
        "Text Alignment",
        "Horizontal text alignment inside the widget",
    );
    let align_tray = GtkBox::new(Orientation::Horizontal, 2);
    align_tray.add_css_class("seg-tray");
    let aligns = [
        ("Left", WidgetAlign::Left),
        ("Center", WidgetAlign::Center),
        ("Right", WidgetAlign::Right),
    ];
    let align_btns: Rc<RefCell<Vec<(WidgetAlign, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (lbl, al) in aligns {
        let b = Button::with_label(lbl);
        b.add_css_class("seg-btn");
        if w.style.align == al {
            b.add_css_class("active");
        }
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let ab_c = align_btns.clone();
        b.connect_clicked(move |_| {
            for (k, btn) in ab_c.borrow().iter() {
                if *k == al {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            mutate_widget(&lay_c, wid, &ctx_c, "Alignment updated", |t| {
                t.style.align = al;
            });
        });
        align_btns.borrow_mut().push((al, b.clone()));
        align_tray.append(&b);
    }
    align_row.append(&align_tray);
    g_type.append(&align_row);
    g_type.append(&row_sep());

    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        g_type.append(&color_row(
            "Text Color",
            "Primary text ink color",
            &w.style.text_color,
            move |hex| {
                mutate_widget(&lay_c, wid, &ctx_c, "Text color updated", |t| {
                    t.style.text_color = hex;
                });
            },
        ));
    }
    g_type.append(&row_sep());

    // Accent override toggle + custom picker
    let has_override = w.style.accent_override.is_some();
    let accent_picker_wrap = GtkBox::new(Orientation::Vertical, 0);
    accent_picker_wrap.set_visible(has_override);

    let acc_mode_row = setting_row(
        "Accent Source",
        "Follow active wallpaper accent or pick a dedicated accent for this widget",
    );
    let acc_tray = GtkBox::new(Orientation::Horizontal, 2);
    acc_tray.add_css_class("seg-tray");
    let b_wp = Button::with_label("Wallpaper");
    let b_cu = Button::with_label("Custom");
    b_wp.add_css_class("seg-btn");
    b_cu.add_css_class("seg-btn");
    if has_override {
        b_cu.add_css_class("active");
    } else {
        b_wp.add_css_class("active");
    }

    {
        let b_wp1 = b_wp.clone();
        let b_cu1 = b_cu.clone();
        let wrap1 = accent_picker_wrap.clone();
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        b_wp.connect_clicked(move |_| {
            b_wp1.add_css_class("active");
            b_cu1.remove_css_class("active");
            wrap1.set_visible(false);
            mutate_widget(
                &lay_c,
                wid,
                &ctx_c,
                "Widget follows wallpaper accent",
                |t| {
                    t.style.accent_override = None;
                },
            );
        });
    }
    {
        let b_wp2 = b_wp.clone();
        let b_cu2 = b_cu.clone();
        let wrap2 = accent_picker_wrap.clone();
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let fallback_hex = w
            .style
            .accent_override
            .clone()
            .unwrap_or_else(|| "#d97745".to_string());
        b_cu.connect_clicked(move |_| {
            b_cu2.add_css_class("active");
            b_wp2.remove_css_class("active");
            wrap2.set_visible(true);
            let hex = fallback_hex.clone();
            mutate_widget(&lay_c, wid, &ctx_c, "Custom widget accent enabled", |t| {
                if t.style.accent_override.is_none() {
                    t.style.accent_override = Some(hex);
                }
            });
        });
    }
    acc_tray.append(&b_wp);
    acc_tray.append(&b_cu);
    acc_mode_row.append(&acc_tray);
    g_type.append(&acc_mode_row);

    accent_picker_wrap.append(&row_sep());
    {
        let lay_c = layout.clone();
        let ctx_c = ctx.clone();
        let cur_acc = w.style.accent_override.as_deref().unwrap_or("#d97745");
        accent_picker_wrap.append(&color_row(
            "Custom Accent Color",
            "Accent tone for headers, highlights, and meters in this widget",
            cur_acc,
            move |hex| {
                mutate_widget(&lay_c, wid, &ctx_c, "Widget accent color updated", |t| {
                    t.style.accent_override = Some(hex);
                });
            },
        ));
    }
    g_type.append(&accent_picker_wrap);
    host.append(&g_type);
}

// ── PAGE 6: DISPLAY ───────────────────────────────────────────────────────
fn build_display_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Display",
        "Configure resolution, scaling, backlight brightness, and Night Light warmth.",
    );

    let hs = hypr_st.borrow().clone();
    page.append(&section_title("Monitor"));
    let g1 = group_box();

    let mode_row = setting_row(
        &format!("Resolution ({})", hs.monitor_output),
        "Applies live and persists to hyprland.lua",
    );
    let mode_refs: Vec<&str> = hs.available_modes.iter().map(String::as_str).collect();
    let mode_list = StringList::new(&mode_refs);
    let mode_dd = DropDown::new(Some(mode_list), gtk::Expression::NONE);
    if let Some(pos) = hs
        .available_modes
        .iter()
        .position(|m| m == &hs.monitor_mode)
    {
        mode_dd.set_selected(pos as u32);
    }
    let hypr_m = hypr_st.clone();
    let ctx_m = ctx.clone();
    let modes_clone = hs.available_modes.clone();
    mode_dd.connect_selected_notify(move |dd| {
        let idx = dd.selected() as usize;
        if let Some(mode) = modes_clone.get(idx) {
            let mut st = hypr_m.borrow_mut();
            st.monitor_mode = mode.clone();
            hypr::apply_monitor(&st.monitor_output, &st.monitor_mode, st.monitor_scale);
            ctx_m.set_status(&format!("Mode: {mode}"));
        }
    });
    mode_row.append(&mode_dd);
    g1.append(&mode_row);
    g1.append(&row_sep());

    let scale_row = setting_row("Scale", "Monitor scaling factor");
    let scale_tray = GtkBox::new(Orientation::Horizontal, 2);
    scale_tray.add_css_class("seg-tray");
    let scales = [1.0, 1.25, 1.5, 1.75, 2.0];
    let scale_btns: Rc<RefCell<Vec<(f64, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for sc in scales {
        let b = Button::with_label(&format!("{:.0}%", sc * 100.0));
        b.add_css_class("seg-btn");
        if (hs.monitor_scale - sc).abs() < 0.05 {
            b.add_css_class("active");
        }
        let hypr_s = hypr_st.clone();
        let ctx_s = ctx.clone();
        let sb = scale_btns.clone();
        b.connect_clicked(move |_| {
            let mut st = hypr_s.borrow_mut();
            st.monitor_scale = sc;
            hypr::apply_monitor(&st.monitor_output, &st.monitor_mode, st.monitor_scale);
            for (k, btn) in sb.borrow().iter() {
                if (*k - sc).abs() < 0.01 {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_s.set_status(&format!("Scale {:.0}%", sc * 100.0));
        });
        scale_btns.borrow_mut().push((sc, b.clone()));
        scale_tray.append(&b);
    }
    scale_row.append(&scale_tray);
    g1.append(&scale_row);
    g1.append(&row_sep());

    let br = hypr::get_brightness_pct();
    let ctx_br = ctx.clone();
    g1.append(&slider_row(
        "Brightness",
        "Display backlight level",
        1.0,
        100.0,
        1.0,
        br,
        "%",
        move |v| {
            hypr::set_brightness_pct(v);
            ctx_br.set_status(&format!("Brightness {}%", v.round() as i32));
        },
    ));
    page.append(&g1);

    page.append(&section_title("Night Light"));
    let g2 = group_box();
    let nl_kelvin = Rc::new(RefCell::new(4200u32));
    let nl_on = Rc::new(RefCell::new(false));
    let nl_k1 = nl_kelvin.clone();
    let nl_o1 = nl_on.clone();
    let ctx_nl1 = ctx.clone();
    g2.append(&switch_row(
        "Warm Color Filter",
        "Reduce blue light at night with hyprsunset",
        false,
        move |v| {
            *nl_o1.borrow_mut() = v;
            hypr::set_night_light(v, *nl_k1.borrow());
            ctx_nl1.set_status(if v {
                "Night Light on"
            } else {
                "Night Light off"
            });
        },
    ));
    g2.append(&row_sep());

    let nl_k2 = nl_kelvin.clone();
    let nl_o2 = nl_on.clone();
    let ctx_nl2 = ctx.clone();
    g2.append(&slider_row(
        "Color Temperature",
        "Warm amber (2200K) to neutral daylight (6000K)",
        2200.0,
        6000.0,
        100.0,
        4200.0,
        "K",
        move |v| {
            let k = v.round() as u32;
            *nl_k2.borrow_mut() = k;
            if *nl_o2.borrow() {
                hypr::set_night_light(true, k);
            }
            ctx_nl2.set_status(&format!("Night Light {k}K"));
        },
    ));
    page.append(&g2);
    page
}

// ── PAGE 6: MOUSE & TOUCH ─────────────────────────────────────────────────
fn build_input_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Mouse & Touch",
        "Tune pointer speed, trackpad feel, touchscreen ripples, and multi-finger gestures.",
    );

    let hs = hypr_st.borrow().clone();
    page.append(&section_title("Pointer & Trackpad"));
    let g1 = group_box();

    let ctx_ms = ctx.clone();
    g1.append(&slider_row(
        "Pointer Sensitivity",
        "Tracking speed from slow (-1.0) to fast (+1.0)",
        -1.0,
        1.0,
        0.05,
        hs.sensitivity,
        "",
        move |v| {
            ctx_ms.schedule_hypr_live("sensitivity", move || hypr::apply_mouse_sensitivity_live(v));
            ctx_ms.schedule_hypr_persist("sensitivity", move || hypr::persist_mouse_sensitivity(v));
            ctx_ms.set_status(&format!("Sensitivity {v:+.2}"));
        },
    ));
    g1.append(&row_sep());

    let fm_row = setting_row(
        "Window Focus",
        "Click-to-focus keeps stacked windows predictable",
    );
    let fm_tray = GtkBox::new(Orientation::Horizontal, 2);
    fm_tray.add_css_class("seg-tray");
    let b_click = Button::with_label("Click");
    let b_hover = Button::with_label("Hover");
    b_click.add_css_class("seg-btn");
    b_hover.add_css_class("seg-btn");
    if hs.follow_mouse == 2 {
        b_click.add_css_class("active");
    } else {
        b_hover.add_css_class("active");
    }
    let bc1 = b_click.clone();
    let bh1 = b_hover.clone();
    let ctx_fm1 = ctx.clone();
    b_click.connect_clicked(move |_| {
        hypr::apply_follow_mouse(2);
        bc1.add_css_class("active");
        bh1.remove_css_class("active");
        ctx_fm1.set_status("Focus: Click");
    });
    let bc2 = b_click.clone();
    let bh2 = b_hover.clone();
    let ctx_fm2 = ctx.clone();
    b_hover.connect_clicked(move |_| {
        hypr::apply_follow_mouse(1);
        bh2.add_css_class("active");
        bc2.remove_css_class("active");
        ctx_fm2.set_status("Focus: Hover");
    });
    fm_tray.append(&b_click);
    fm_tray.append(&b_hover);
    fm_row.append(&fm_tray);
    g1.append(&fm_row);
    g1.append(&row_sep());

    let ctx_ns = ctx.clone();
    g1.append(&switch_row(
        "Natural Scroll",
        "Content follows finger direction on trackpad",
        hs.natural_scroll,
        move |v| {
            hypr::apply_natural_scroll(v);
            ctx_ns.set_status("Natural scroll saved");
        },
    ));
    g1.append(&row_sep());

    let ctx_tc = ctx.clone();
    g1.append(&switch_row(
        "Tap-to-Click",
        "Single tap acts as left click",
        hs.tap_to_click,
        move |v| {
            hypr::apply_tap_to_click(v);
            ctx_tc.set_status("Tap-to-click saved");
        },
    ));
    page.append(&g1);

    page.append(&section_title("Touchscreen & Gestures"));
    let g2 = group_box();

    let cur_tr = ctx.cfg.borrow().input.touch_ripple_enabled;
    let ctx_tr = ctx.clone();
    g2.append(&switch_row(
        "Touch Ripple Feedback",
        "Expanding ring where your finger meets the screen",
        cur_tr,
        move |v| {
            ctx_tr.cfg.borrow_mut().input.touch_ripple_enabled = v;
            ctx_tr.save_and_reload("Touch ripple saved");
        },
    ));
    g2.append(&row_sep());

    let cur_trc = ctx.cfg.borrow().input.touch_ripple_color.clone();
    let ctx_trc = ctx.clone();
    g2.append(&color_row(
        "Ripple Ring Color",
        "Color of the touchscreen contact ripple",
        &cur_trc,
        move |hex| {
            ctx_trc.cfg.borrow_mut().input.touch_ripple_color = hex;
            ctx_trc.save_and_reload("Ripple color saved");
        },
    ));
    g2.append(&row_sep());

    let cur_ge = ctx.cfg.borrow().input.gestures_enabled;
    let ctx_ge = ctx.clone();
    g2.append(&switch_row(
        "Multi-Finger Gestures",
        "3-finger overview and workspaces, 4-finger launcher and controls",
        cur_ge,
        move |v| {
            ctx_ge.cfg.borrow_mut().input.gestures_enabled = v;
            ctx_ge.save_and_reload("Gestures saved");
        },
    ));
    g2.append(&row_sep());

    let cur_2b = ctx.cfg.borrow().input.two_finger_back;
    let ctx_2b = ctx.clone();
    g2.append(&switch_row(
        "Two-Finger Swipe Back",
        "Swipe right with two fingers to go back in browsers and files",
        cur_2b,
        move |v| {
            ctx_2b.cfg.borrow_mut().input.two_finger_back = v;
            ctx_2b.save_and_reload("Back gesture saved");
        },
    ));
    page.append(&g2);

    // Touchscreen & Hinge Calibration Module
    page.append(&section_title("Touchscreen & Hinge Calibration"));
    let g3 = group_box();

    let cal_desc = format!(
        "Current offset: X {:+.1}px, Y {:+.1}px · 4-point crosshair wizard",
        ctx.cfg.borrow().input.touch_offset_x,
        ctx.cfg.borrow().input.touch_offset_y
    );
    let cal_row = setting_row("Interactive Touchscreen Calibration", &cal_desc);
    let cal_btn = Button::with_label("Calibrate Touchscreen");
    cal_btn.add_css_class("action-btn");
    cal_btn.add_css_class("primary");
    let ctx_cal = ctx.clone();
    cal_btn.connect_clicked(move |_| {
        launch_touchscreen_calibration(&ctx_cal);
    });
    cal_row.append(&cal_btn);
    g3.append(&cal_row);
    g3.append(&row_sep());

    let tr_row = setting_row(
        "Touchscreen Orientation",
        "Rotate touch input matrix to match display orientation",
    );
    let tr_tray = GtkBox::new(Orientation::Horizontal, 2);
    tr_tray.add_css_class("seg-tray");
    let cur_tr_rot = ctx.cfg.borrow().input.touch_transform;
    let tr_btns: Rc<RefCell<Vec<(u8, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, rot) in [("0°", 0u8), ("90°", 1), ("180°", 2), ("270°", 3)] {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if cur_tr_rot == rot {
            b.add_css_class("active");
        }
        let tb = tr_btns.clone();
        let ctx_rot = ctx.clone();
        b.connect_clicked(move |_| {
            ctx_rot.cfg.borrow_mut().input.touch_transform = rot;
            hypr::apply_touch_transform(rot);
            for (k, btn) in tb.borrow().iter() {
                if *k == rot {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_rot.save_and_reload(&format!("Touch rotation: {label}"));
        });
        tr_btns.borrow_mut().push((rot, b.clone()));
        tr_tray.append(&b);
    }
    tr_row.append(&tr_tray);
    g3.append(&tr_row);
    g3.append(&row_sep());

    let cur_ox = ctx.cfg.borrow().input.touch_offset_x;
    let ctx_ox = ctx.clone();
    g3.append(&slider_row(
        "Touch Fine Offset X",
        "Horizontal touch point adjustment",
        -30.0,
        30.0,
        1.0,
        cur_ox,
        "px",
        move |v| {
            ctx_ox.cfg.borrow_mut().input.touch_offset_x = v;
            ctx_ox.save_and_reload_debounced("Touch X offset saved");
        },
    ));
    g3.append(&row_sep());

    let cur_oy = ctx.cfg.borrow().input.touch_offset_y;
    let ctx_oy = ctx.clone();
    g3.append(&slider_row(
        "Touch Fine Offset Y",
        "Vertical touch point adjustment",
        -30.0,
        30.0,
        1.0,
        cur_oy,
        "px",
        move |v| {
            ctx_oy.cfg.borrow_mut().input.touch_offset_y = v;
            ctx_oy.save_and_reload_debounced("Touch Y offset saved");
        },
    ));
    g3.append(&row_sep());

    let hinge_row = setting_row(
        "360° Hinge Angle Calibration",
        "Place lid upright at 90° and click to zero the hinge sensor",
    );
    let hinge_btn = Button::with_label("Set Current as 90°");
    hinge_btn.add_css_class("action-btn");
    let ctx_hg = ctx.clone();
    hinge_btn.connect_clicked(move |_| {
        if let Some(raw) = hypr::read_live_hinge_raw_deg() {
            let offset = (90.0 - raw).clamp(-25.0, 25.0);
            ctx_hg.cfg.borrow_mut().input.hinge_offset_deg = offset;
            ctx_hg.save_and_reload(&format!("Hinge zeroed ({offset:+.1}°)"));
        } else {
            ctx_hg.set_status("No hinge accelerometer detected");
        }
    });
    hinge_row.append(&hinge_btn);
    g3.append(&hinge_row);

    page.append(&g3);
    page
}

/// Fullscreen 4-corner interactive AMOLED touchscreen calibration wizard.
fn launch_touchscreen_calibration(ctx: &AppCtx) {
    let win = ApplicationWindow::builder()
        .application(&ctx.app)
        .title("Rivet · Touchscreen Calibration")
        .decorated(false)
        .fullscreened(true)
        .build();

    let area = DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    win.set_child(Some(&area));

    let targets: Rc<[(f64, f64); 4]> =
        Rc::new([(0.12, 0.12), (0.88, 0.12), (0.88, 0.88), (0.12, 0.88)]);
    let step: Rc<RefCell<usize>> = Rc::new(RefCell::new(0));
    let deltas: Rc<RefCell<Vec<(f64, f64)>>> = Rc::new(RefCell::new(Vec::new()));

    let step_draw = step.clone();
    let targets_draw = targets.clone();
    area.set_draw_func(move |_, cr, w, h| {
        let wf = w as f64;
        let hf = h as f64;
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();

        let idx = *step_draw.borrow();
        let Some(&(tx, ty)) = targets_draw.get(idx) else {
            return;
        };
        let cx = tx * wf;
        let cy = ty * hf;

        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
        cr.set_line_width(1.5);
        cr.arc(cx, cy, 26.0, 0.0, std::f64::consts::TAU);
        let _ = cr.stroke();

        cr.set_source_rgba(0.95, 0.96, 1.0, 0.95);
        cr.set_line_width(2.0);
        cr.move_to(cx - 18.0, cy);
        cr.line_to(cx + 18.0, cy);
        cr.move_to(cx, cy - 18.0);
        cr.line_to(cx, cy + 18.0);
        let _ = cr.stroke();

        cr.set_source_rgba(0.85, 0.47, 0.27, 1.0);
        cr.arc(cx, cy, 4.5, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();

        cr.set_source_rgba(0.90, 0.92, 0.96, 0.92);
        cr.select_font_face(
            "Inter",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Bold,
        );
        cr.set_font_size(20.0);
        let msg = format!("Touchscreen Calibration · Tap Target {} of 4", idx + 1);
        if let Ok(ext) = cr.text_extents(&msg) {
            cr.move_to((wf - ext.width()) * 0.5, hf * 0.49);
            let _ = cr.show_text(&msg);
        }
        cr.set_source_rgba(0.62, 0.64, 0.72, 0.85);
        cr.select_font_face(
            "Inter",
            gtk::cairo::FontSlant::Normal,
            gtk::cairo::FontWeight::Normal,
        );
        cr.set_font_size(14.0);
        let sub = "Press Esc at any time to cancel";
        if let Ok(ext) = cr.text_extents(sub) {
            cr.move_to((wf - ext.width()) * 0.5, hf * 0.53);
            let _ = cr.show_text(sub);
        }
    });

    let click = GestureClick::new();
    let area_c = area.clone();
    let win_c = win.clone();
    let step_c = step.clone();
    let deltas_c = deltas.clone();
    let targets_c = targets.clone();
    let ctx_c = ctx.clone();
    click.connect_pressed(move |_, _, x, y| {
        let wf = area_c.width().max(1) as f64;
        let hf = area_c.height().max(1) as f64;
        let mut s = step_c.borrow_mut();
        if let Some(&(tx, ty)) = targets_c.get(*s) {
            deltas_c.borrow_mut().push((tx * wf - x, ty * hf - y));
            *s += 1;
            if *s >= targets_c.len() {
                let list = deltas_c.borrow();
                let n = list.len().max(1) as f64;
                let mean_x: f64 = list.iter().map(|(dx, _)| *dx).sum::<f64>() / n;
                let mean_y: f64 = list.iter().map(|(_, dy)| *dy).sum::<f64>() / n;
                let rms = (list.iter().map(|(dx, dy)| dx * dx + dy * dy).sum::<f64>() / n).sqrt();
                {
                    let mut cfg = ctx_c.cfg.borrow_mut();
                    cfg.input.touch_offset_x = mean_x.clamp(-40.0, 40.0);
                    cfg.input.touch_offset_y = mean_y.clamp(-40.0, 40.0);
                }
                ctx_c.save_and_reload(&format!(
                    "Calibrated: X {mean_x:+.1}px, Y {mean_y:+.1}px (±{rms:.1}px)"
                ));
                win_c.close();
                return;
            }
            area_c.queue_draw();
        }
    });
    area.add_controller(click);

    let key = EventControllerKey::new();
    let win_k = win.clone();
    key.connect_key_pressed(move |_, k, _, _| {
        if k == gdk::Key::Escape {
            win_k.close();
            return gtk::glib::Propagation::Stop;
        }
        gtk::glib::Propagation::Proceed
    });
    win.add_controller(key);
    win.present();
}

// ── PAGE 7: KEYBOARD ──────────────────────────────────────────────────────
fn build_keyboard_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Keyboard",
        "Configure layout, Caps Lock mapping, and key repeat timing.",
    );

    let hs = hypr_st.borrow().clone();
    page.append(&section_title("Layout & Repeat"));
    let g1 = group_box();

    let layouts = [
        "us", "gb", "de", "fr", "es", "it", "pt", "pk", "in", "jp", "ru",
    ];
    let lay_row = setting_row("Keyboard Layout", "Active XKB layout in Hyprland");
    let lay_list = StringList::new(&layouts);
    let lay_dd = DropDown::new(Some(lay_list), gtk::Expression::NONE);
    if let Some(pos) = layouts.iter().position(|l| *l == hs.kb_layout) {
        lay_dd.set_selected(pos as u32);
    }
    let ctx_l = ctx.clone();
    lay_dd.connect_selected_notify(move |dd| {
        let idx = dd.selected() as usize;
        if let Some(lay) = layouts.get(idx) {
            hypr::apply_kb_layout(lay);
            ctx_l.set_status(&format!("Layout: {lay}"));
        }
    });
    lay_row.append(&lay_dd);
    g1.append(&lay_row);
    g1.append(&row_sep());

    let caps_row = setting_row("Caps Lock", "Optional remap for faster editing");
    let caps_tray = GtkBox::new(Orientation::Horizontal, 2);
    caps_tray.add_css_class("seg-tray");
    let caps_opts = [
        ("Default", ""),
        ("Ctrl", "ctrl:nocaps"),
        ("Escape", "caps:escape"),
        ("Swap Esc", "caps:swapescape"),
    ];
    let caps_btns: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, opt) in caps_opts {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if hs.kb_options == opt {
            b.add_css_class("active");
        }
        let cb = caps_btns.clone();
        let ctx_c = ctx.clone();
        b.connect_clicked(move |_| {
            hypr::apply_kb_options(opt);
            for (k, btn) in cb.borrow().iter() {
                if *k == opt {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_c.set_status(&format!("Caps Lock: {label}"));
        });
        caps_btns.borrow_mut().push((opt, b.clone()));
        caps_tray.append(&b);
    }
    caps_row.append(&caps_tray);
    g1.append(&caps_row);
    g1.append(&row_sep());

    let rate = Rc::new(RefCell::new(35i32));
    let delay = Rc::new(RefCell::new(300i32));
    let r1 = rate.clone();
    let d1 = delay.clone();
    let ctx_kr = ctx.clone();
    g1.append(&slider_row(
        "Repeat Rate",
        "Characters per second while holding a key",
        15.0,
        65.0,
        5.0,
        35.0,
        "/s",
        move |v| {
            *r1.borrow_mut() = v.round() as i32;
            hypr::apply_kb_repeat(*r1.borrow(), *d1.borrow());
            ctx_kr.set_status("Repeat rate applied");
        },
    ));
    g1.append(&row_sep());

    let r2 = rate.clone();
    let d2 = delay.clone();
    let ctx_kd = ctx.clone();
    g1.append(&slider_row(
        "Repeat Delay",
        "Delay before held key begins repeating",
        150.0,
        800.0,
        25.0,
        300.0,
        "ms",
        move |v| {
            *d2.borrow_mut() = v.round() as i32;
            hypr::apply_kb_repeat(*r2.borrow(), *d2.borrow());
            ctx_kd.set_status("Repeat delay applied");
        },
    ));
    page.append(&g1);
    page
}

// ── PAGE 6: SOUND ─────────────────────────────────────────────────────────
fn build_sound_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Sound",
        "Select PipeWire output and input devices, adjust volume, and toggle mute.",
    );

    page.append(&section_title("Output"));
    let g1 = group_box();

    let sinks = hypr::list_audio_devices(true);
    if !sinks.is_empty() {
        let sink_row = setting_row("Output Device", "Active PipeWire speaker or headphone sink");
        let labels: Vec<&str> = sinks.iter().map(|d| d.label.as_str()).collect();
        let list = StringList::new(&labels);
        let dd = DropDown::new(Some(list), gtk::Expression::NONE);
        dd.set_width_request(240);
        if let Some(pos) = sinks.iter().position(|d| d.is_default) {
            dd.set_selected(pos as u32);
        }
        let sinks_c = sinks.clone();
        let ctx_s = ctx.clone();
        dd.connect_selected_notify(move |d| {
            if let Some(dev) = sinks_c.get(d.selected() as usize) {
                hypr::set_default_audio_device(&dev.id);
                ctx_s.set_status(&format!("Output: {}", dev.label));
            }
        });
        sink_row.append(&dd);
        g1.append(&sink_row);
        g1.append(&row_sep());
    }

    let (spk_vol, _) = hypr::get_wpctl_volume("@DEFAULT_AUDIO_SINK@");
    let ctx_v = ctx.clone();
    g1.append(&slider_row(
        "Output Volume",
        "Master speaker or headphone level",
        0.0,
        150.0,
        1.0,
        spk_vol,
        "%",
        move |v| {
            hypr::set_wpctl_volume("@DEFAULT_AUDIO_SINK@", v);
            ctx_v.set_status(&format!("Volume {}%", v.round() as i32));
        },
    ));
    g1.append(&row_sep());

    let mute_out = setting_row("Output Mute", "Silence speakers or headphones immediately");
    let b_ms = Button::with_label("Toggle Mute");
    b_ms.add_css_class("action-btn");
    let ctx_mo = ctx.clone();
    b_ms.connect_clicked(move |_| {
        hypr::toggle_wpctl_mute("@DEFAULT_AUDIO_SINK@");
        ctx_mo.set_status("Toggled output mute");
    });
    mute_out.append(&b_ms);
    g1.append(&mute_out);
    page.append(&g1);

    page.append(&section_title("Input"));
    let g2 = group_box();

    let sources = hypr::list_audio_devices(false);
    if !sources.is_empty() {
        let src_row = setting_row("Input Device", "Active PipeWire microphone source");
        let labels: Vec<&str> = sources.iter().map(|d| d.label.as_str()).collect();
        let list = StringList::new(&labels);
        let dd = DropDown::new(Some(list), gtk::Expression::NONE);
        dd.set_width_request(240);
        if let Some(pos) = sources.iter().position(|d| d.is_default) {
            dd.set_selected(pos as u32);
        }
        let sources_c = sources.clone();
        let ctx_src = ctx.clone();
        dd.connect_selected_notify(move |d| {
            if let Some(dev) = sources_c.get(d.selected() as usize) {
                hypr::set_default_audio_device(&dev.id);
                ctx_src.set_status(&format!("Mic: {}", dev.label));
            }
        });
        src_row.append(&dd);
        g2.append(&src_row);
        g2.append(&row_sep());
    }

    let (mic_vol, _) = hypr::get_wpctl_volume("@DEFAULT_AUDIO_SOURCE@");
    let ctx_mv = ctx.clone();
    g2.append(&slider_row(
        "Microphone Gain",
        "Default input source sensitivity",
        0.0,
        120.0,
        1.0,
        mic_vol,
        "%",
        move |v| {
            hypr::set_wpctl_volume("@DEFAULT_AUDIO_SOURCE@", v);
            ctx_mv.set_status(&format!("Mic {}%", v.round() as i32));
        },
    ));
    g2.append(&row_sep());

    let mute_in = setting_row("Microphone Mute", "Mute or unmute default input");
    let b_mm = Button::with_label("Toggle Mic Mute");
    b_mm.add_css_class("action-btn");
    let ctx_mi = ctx.clone();
    b_mm.connect_clicked(move |_| {
        hypr::toggle_wpctl_mute("@DEFAULT_AUDIO_SOURCE@");
        ctx_mi.set_status("Toggled mic mute");
    });
    mute_in.append(&b_mm);
    g2.append(&mute_in);
    page.append(&g2);
    page
}

// ── PAGE 7: NETWORK & BLUETOOTH ───────────────────────────────────────────
fn build_network_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Network & Bluetooth",
        "Scan and join Wi-Fi networks with password authentication, manage saved connections, and toggle Bluetooth devices.",
    );

    let (ssid, ip) = hypr::get_active_wifi_info();
    page.append(&section_title("Wi-Fi"));
    let g1 = group_box();

    let ssid_val = Label::new(Some(&ssid));
    ssid_val.add_css_class("value-readout");
    let ip_val = Label::new(Some(&ip));
    ip_val.add_css_class("kbd-text");

    let nets_container = GtkBox::new(Orientation::Vertical, 0);
    let wifi_feedback = Label::new(None);
    wifi_feedback.set_halign(Align::Start);
    wifi_feedback.set_wrap(true);
    wifi_feedback.add_css_class("setting-desc");
    wifi_feedback.set_margin_start(4);
    wifi_feedback.set_margin_top(4);

    // Helper to refresh active SSID/IP + scanned Wi-Fi list asynchronously without blocking GTK.
    #[allow(clippy::type_complexity)]
    let refresh_wifi: Rc<dyn Fn(bool)> = {
        let nets_box = nets_container.clone();
        let ssid_lbl = ssid_val.clone();
        let ip_lbl = ip_val.clone();
        let fb_lbl = wifi_feedback.clone();
        let ctx_r = ctx.clone();
        Rc::new(move |rescan: bool| {
            fb_lbl.set_text(if rescan {
                "Scanning nearby Wi-Fi networks..."
            } else {
                "Refreshing Wi-Fi list..."
            });
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let nets = hypr::scan_wifi_networks(rescan);
                let info = hypr::get_active_wifi_info();
                let _ = tx.send((nets, info));
            });

            let nets_b = nets_box.clone();
            let s_l = ssid_lbl.clone();
            let i_l = ip_lbl.clone();
            let f_l = fb_lbl.clone();
            let ctx_cb = ctx_r.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
                match rx.try_recv() {
                    Ok((nets, (cur_ssid, cur_ip))) => {
                        s_l.set_text(&cur_ssid);
                        i_l.set_text(&cur_ip);
                        f_l.set_text("");
                        populate_wifi_list(&nets_b, &nets, &s_l, &i_l, &f_l, &ctx_cb);
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        f_l.set_text("");
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        })
    };

    let ctx_wf = ctx.clone();
    let refresh_on_toggle = refresh_wifi.clone();
    g1.append(&switch_row(
        "Wi-Fi Radio",
        "Enable or disable wireless networking",
        hypr::get_wifi_enabled(),
        move |v| {
            hypr::set_wifi_enabled(v);
            ctx_wf.set_status(if v { "Wi-Fi on" } else { "Wi-Fi off" });
            let r_cb = refresh_on_toggle.clone();
            gtk::glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
                r_cb(v);
            });
        },
    ));
    g1.append(&row_sep());

    let ssid_row = setting_row("Connected Network", "Current active SSID");
    ssid_row.append(&ssid_val);
    g1.append(&ssid_row);
    g1.append(&row_sep());

    let ip_row = setting_row("IPv4 Address", "Local address assigned to this device");
    ip_row.append(&ip_val);
    g1.append(&ip_row);
    page.append(&g1);

    // Available Networks section header + Rescan button
    let net_hdr = GtkBox::new(Orientation::Horizontal, 8);
    net_hdr.set_margin_top(18);
    net_hdr.set_margin_bottom(6);
    let net_title = Label::new(Some("Available Networks"));
    net_title.set_halign(Align::Start);
    net_title.set_hexpand(true);
    net_title.add_css_class("section-label");
    net_title.set_margin_top(0);
    net_title.set_margin_bottom(0);
    net_hdr.append(&net_title);

    let rescan_btn = Button::with_label("Rescan");
    rescan_btn.add_css_class("action-btn");
    let refresh_click = refresh_wifi.clone();
    rescan_btn.connect_clicked(move |_| {
        refresh_click(true);
    });
    net_hdr.append(&rescan_btn);
    page.append(&net_hdr);

    let g_nets = group_box();
    g_nets.append(&nets_container);
    page.append(&g_nets);
    page.append(&wifi_feedback);

    // Initial non-blocking load of nearby networks
    refresh_wifi(false);

    // Join Hidden Network card
    page.append(&section_title("Join Hidden Network"));
    let g_hidden = group_box();

    let hidden_ssid_row = setting_row(
        "Network Name (SSID)",
        "Exact name of the hidden Wi-Fi network",
    );
    let hidden_ssid_entry = Entry::new();
    hidden_ssid_entry.set_placeholder_text(Some("Enter SSID"));
    hidden_ssid_entry.add_css_class("text-entry");
    hidden_ssid_row.append(&hidden_ssid_entry);
    g_hidden.append(&hidden_ssid_row);
    g_hidden.append(&row_sep());

    let hidden_pw_row = setting_row("Password", "Leave blank for an open hidden network");
    let hidden_pw_entry = PasswordEntry::new();
    hidden_pw_entry.set_show_peek_icon(true);
    hidden_pw_entry.set_placeholder_text(Some("Wi-Fi password"));
    hidden_pw_entry.add_css_class("text-entry");
    hidden_pw_row.append(&hidden_pw_entry);
    g_hidden.append(&hidden_pw_row);
    g_hidden.append(&row_sep());

    let hidden_btn_row = setting_row(
        "Connect",
        "Join and save this hidden network in NetworkManager",
    );
    let join_hidden_btn = Button::with_label("Join Network");
    join_hidden_btn.add_css_class("action-btn");
    join_hidden_btn.add_css_class("primary");
    {
        let h_ssid = hidden_ssid_entry.clone();
        let h_pw = hidden_pw_entry.clone();
        let fb = wifi_feedback.clone();
        let ctx_h = ctx.clone();
        let r_cb = refresh_wifi.clone();
        join_hidden_btn.connect_clicked(move |btn| {
            let ssid_s = h_ssid.text().trim().to_string();
            let pw_s = h_pw.text().to_string();
            if ssid_s.is_empty() {
                fb.set_text("Enter a hidden network SSID first.");
                return;
            }
            btn.set_sensitive(false);
            fb.set_text(&format!("Joining hidden network {ssid_s}..."));
            let pw_opt = (!pw_s.is_empty()).then_some(pw_s);
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let res = hypr::connect_wifi(&ssid_s, pw_opt.as_deref(), true);
                let _ = tx.send(res);
            });
            let btn_c = btn.clone();
            let fb_c = fb.clone();
            let ctx_c = ctx_h.clone();
            let r_c = r_cb.clone();
            let h_pw_c = h_pw.clone();
            gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                match rx.try_recv() {
                    Ok(Ok(msg)) => {
                        btn_c.set_sensitive(true);
                        h_pw_c.set_text("");
                        fb_c.set_text(&msg);
                        ctx_c.set_status(&msg);
                        r_c(false);
                        gtk::glib::ControlFlow::Break
                    }
                    Ok(Err(err)) => {
                        btn_c.set_sensitive(true);
                        fb_c.set_text(&err);
                        ctx_c.set_status("Wi-Fi connection failed");
                        gtk::glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        btn_c.set_sensitive(true);
                        gtk::glib::ControlFlow::Break
                    }
                }
            });
        });
    }
    hidden_btn_row.append(&join_hidden_btn);
    g_hidden.append(&hidden_btn_row);
    page.append(&g_hidden);

    page.append(&section_title("Bluetooth"));
    let g2 = group_box();

    let ctx_bt = ctx.clone();
    g2.append(&switch_row(
        "Bluetooth Radio",
        "Power Bluetooth adapter on or off",
        hypr::get_bluetooth_enabled(),
        move |v| {
            hypr::set_bluetooth_enabled(v);
            ctx_bt.set_status(if v { "Bluetooth on" } else { "Bluetooth off" });
        },
    ));

    let paired = hypr::list_paired_bt_devices();
    if paired.is_empty() {
        g2.append(&row_sep());
        let empty = setting_row(
            "Paired Devices",
            "No paired Bluetooth devices found via bluetoothctl",
        );
        g2.append(&empty);
    } else {
        for dev in paired {
            g2.append(&row_sep());
            let r = setting_row(&dev.name, &dev.mac);
            let btn = Button::with_label(if dev.connected {
                "Disconnect"
            } else {
                "Connect"
            });
            btn.add_css_class("action-btn");
            if dev.connected {
                btn.add_css_class("primary");
            }
            let mac = dev.mac.clone();
            let name = dev.name.clone();
            let connected = Rc::new(RefCell::new(dev.connected));
            let ctx_d = ctx.clone();
            btn.connect_clicked(move |b| {
                let mut cur = connected.borrow_mut();
                let next = !*cur;
                *cur = next;
                hypr::set_bt_device_connected(&mac, next);
                if next {
                    b.set_label("Disconnect");
                    b.add_css_class("primary");
                    ctx_d.set_status(&format!("Connecting {name}..."));
                } else {
                    b.set_label("Connect");
                    b.remove_css_class("primary");
                    ctx_d.set_status(&format!("Disconnected {name}"));
                }
            });
            r.append(&btn);
            g2.append(&r);
        }
    }
    page.append(&g2);
    page
}

fn populate_wifi_list(
    container: &GtkBox,
    nets: &[hypr::WifiNetwork],
    ssid_lbl: &Label,
    ip_lbl: &Label,
    feedback: &Label,
    ctx: &AppCtx,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }

    if nets.is_empty() {
        let empty = setting_row(
            "No Wi-Fi networks found",
            "Make sure Wi-Fi Radio is enabled and click Rescan",
        );
        container.append(&empty);
        return;
    }

    for (idx, net) in nets.iter().enumerate() {
        if idx > 0 {
            container.append(&row_sep());
        }

        let sec_label = if net.is_secured() {
            net.security.as_str()
        } else {
            "Open"
        };
        let state_tag = if net.active {
            " · Connected"
        } else if net.saved {
            " · Saved"
        } else {
            ""
        };
        let subtitle = format!("Signal {}% · {}{}", net.signal, sec_label, state_tag);
        let row = setting_row(&net.ssid, &subtitle);

        let actions = GtkBox::new(Orientation::Horizontal, 6);
        actions.set_valign(Align::Center);

        if net.active {
            let disc_btn = Button::with_label("Disconnect");
            disc_btn.add_css_class("action-btn");
            let ssid_d = net.ssid.clone();
            let c_d = container.clone();
            let s_d = ssid_lbl.clone();
            let i_d = ip_lbl.clone();
            let f_d = feedback.clone();
            let ctx_d = ctx.clone();
            disc_btn.connect_clicked(move |b| {
                b.set_sensitive(false);
                f_d.set_text(&format!("Disconnecting from {ssid_d}..."));
                let ssid_run = ssid_d.clone();
                run_wifi_action(
                    move || hypr::disconnect_wifi(&ssid_run),
                    c_d.clone(),
                    s_d.clone(),
                    i_d.clone(),
                    f_d.clone(),
                    ctx_d.clone(),
                );
            });
            actions.append(&disc_btn);
        } else if net.saved || !net.is_secured() {
            let conn_btn = Button::with_label("Connect");
            conn_btn.add_css_class("action-btn");
            conn_btn.add_css_class("primary");
            let ssid_c = net.ssid.clone();
            let c_c = container.clone();
            let s_c = ssid_lbl.clone();
            let i_c = ip_lbl.clone();
            let f_c = feedback.clone();
            let ctx_c = ctx.clone();
            conn_btn.connect_clicked(move |b| {
                b.set_sensitive(false);
                f_c.set_text(&format!("Connecting to {ssid_c}..."));
                let ssid_run = ssid_c.clone();
                run_wifi_action(
                    move || hypr::connect_wifi(&ssid_run, None, false),
                    c_c.clone(),
                    s_c.clone(),
                    i_c.clone(),
                    f_c.clone(),
                    ctx_c.clone(),
                );
            });
            actions.append(&conn_btn);
        }

        if net.saved || net.active {
            let forget_btn = Button::with_label("Forget");
            forget_btn.add_css_class("action-btn");
            forget_btn.add_css_class("danger");
            let ssid_f = net.ssid.clone();
            let c_f = container.clone();
            let s_f = ssid_lbl.clone();
            let i_f = ip_lbl.clone();
            let f_f = feedback.clone();
            let ctx_f = ctx.clone();
            forget_btn.connect_clicked(move |b| {
                b.set_sensitive(false);
                f_f.set_text(&format!("Forgetting {ssid_f}..."));
                let ssid_run = ssid_f.clone();
                run_wifi_action(
                    move || hypr::forget_wifi(&ssid_run),
                    c_f.clone(),
                    s_f.clone(),
                    i_f.clone(),
                    f_f.clone(),
                    ctx_f.clone(),
                );
            });
            actions.append(&forget_btn);
        }

        // Inline password prompt row for secured, unsaved networks
        if !net.active && !net.saved && net.is_secured() {
            let pw_box = GtkBox::new(Orientation::Horizontal, 8);
            pw_box.set_margin_bottom(10);
            pw_box.set_visible(false);

            let pw_entry = PasswordEntry::new();
            pw_entry.set_show_peek_icon(true);
            pw_entry.set_hexpand(true);
            pw_entry.set_placeholder_text(Some(&format!("Password for {}", net.ssid)));
            pw_entry.add_css_class("text-entry");

            let join_btn = Button::with_label("Join");
            join_btn.add_css_class("action-btn");
            join_btn.add_css_class("primary");

            let cancel_btn = Button::with_label("Cancel");
            cancel_btn.add_css_class("action-btn");

            pw_box.append(&pw_entry);
            pw_box.append(&join_btn);
            pw_box.append(&cancel_btn);

            let ask_btn = Button::with_label("Connect");
            ask_btn.add_css_class("action-btn");
            {
                let pw_b = pw_box.clone();
                let pw_e = pw_entry.clone();
                ask_btn.connect_clicked(move |_| {
                    let next = !pw_b.is_visible();
                    pw_b.set_visible(next);
                    if next {
                        pw_e.grab_focus();
                    }
                });
            }
            {
                let pw_b = pw_box.clone();
                let pw_e = pw_entry.clone();
                cancel_btn.connect_clicked(move |_| {
                    pw_e.set_text("");
                    pw_b.set_visible(false);
                });
            }

            let trigger_join: Rc<dyn Fn()> = {
                let ssid_j = net.ssid.clone();
                let pw_e = pw_entry.clone();
                let j_b = join_btn.clone();
                let c_j = container.clone();
                let s_j = ssid_lbl.clone();
                let i_j = ip_lbl.clone();
                let f_j = feedback.clone();
                let ctx_j = ctx.clone();
                Rc::new(move || {
                    let pw = pw_e.text().to_string();
                    if pw.is_empty() {
                        f_j.set_text(&format!("Enter the password for {ssid_j}."));
                        return;
                    }
                    j_b.set_sensitive(false);
                    f_j.set_text(&format!("Connecting to {ssid_j}..."));
                    let ssid_run = ssid_j.clone();
                    run_wifi_action(
                        move || hypr::connect_wifi(&ssid_run, Some(&pw), false),
                        c_j.clone(),
                        s_j.clone(),
                        i_j.clone(),
                        f_j.clone(),
                        ctx_j.clone(),
                    );
                })
            };

            {
                let tj = trigger_join.clone();
                join_btn.connect_clicked(move |_| tj());
            }
            {
                let tj = trigger_join.clone();
                pw_entry.connect_activate(move |_| tj());
            }

            actions.append(&ask_btn);
            row.append(&actions);
            container.append(&row);
            container.append(&pw_box);
        } else {
            row.append(&actions);
            container.append(&row);
        }
    }
}

fn run_wifi_action<F>(
    action: F,
    container: GtkBox,
    ssid_lbl: Label,
    ip_lbl: Label,
    feedback: Label,
    ctx: AppCtx,
) where
    F: FnOnce() -> Result<String, String> + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let res = action();
        let nets = hypr::scan_wifi_networks(false);
        let info = hypr::get_active_wifi_info();
        let _ = tx.send((res, nets, info));
    });

    gtk::glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
        match rx.try_recv() {
            Ok((res, nets, (cur_ssid, cur_ip))) => {
                ssid_lbl.set_text(&cur_ssid);
                ip_lbl.set_text(&cur_ip);
                match res {
                    Ok(msg) => {
                        feedback.set_text(&msg);
                        ctx.set_status(&msg);
                    }
                    Err(err) => {
                        feedback.set_text(&err);
                        ctx.set_status("Wi-Fi action failed");
                    }
                }
                populate_wifi_list(&container, &nets, &ssid_lbl, &ip_lbl, &feedback, &ctx);
                gtk::glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => gtk::glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => gtk::glib::ControlFlow::Break,
        }
    });
}

// ── PAGE 8: POWER & BATTERY ───────────────────────────────────────────────
fn build_power_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Power & Battery",
        "Monitor battery health, switch CPU power profiles, and trigger session power states.",
    );

    let bat = hypr::read_battery_details();
    page.append(&section_title("Battery Health"));
    let g1 = group_box();

    let charge_row = setting_row(
        "Current Charge",
        if bat.present {
            &bat.status
        } else {
            "Running on AC power"
        },
    );
    let charge_val = Label::new(Some(&format!("{}%", bat.percent)));
    charge_val.add_css_class("value-readout");
    charge_row.append(&charge_val);
    g1.append(&charge_row);

    if bat.present {
        let bar = ProgressBar::new();
        bar.set_fraction(bat.percent as f64 / 100.0);
        bar.set_margin_bottom(10);
        g1.append(&bar);
    }

    if let Some(health) = bat.health_pct {
        g1.append(&row_sep());
        let hr = setting_row(
            "Battery Capacity Health",
            "Full charge vs factory design capacity",
        );
        let hv = Label::new(Some(&format!("{health}%")));
        hv.add_css_class("value-readout");
        hr.append(&hv);
        g1.append(&hr);
    }
    if let Some(w) = bat.power_watts {
        g1.append(&row_sep());
        let wr = setting_row("Live Power Draw", "Current energy rate");
        let wv = Label::new(Some(&format!("{w:.1} W")));
        wv.add_css_class("value-readout");
        wr.append(&wv);
        g1.append(&wr);
    }
    if let Some(cycles) = bat.cycles {
        g1.append(&row_sep());
        let cr = setting_row("Charge Cycles", "Lifetime battery cycles");
        let cv = Label::new(Some(&cycles));
        cv.add_css_class("value-readout");
        cr.append(&cv);
        g1.append(&cr);
    }
    page.append(&g1);

    page.append(&section_title("Performance & Session"));
    let g2 = group_box();

    let pp_row = setting_row("Power Profile", "Balance battery life and CPU turbo");
    let pp_tray = GtkBox::new(Orientation::Horizontal, 2);
    pp_tray.add_css_class("seg-tray");
    let cur_pp = hypr::get_power_profile();
    let pp_btns: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, id) in [
        ("Saver", "power-saver"),
        ("Balanced", "balanced"),
        ("Performance", "performance"),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("seg-btn");
        if cur_pp == id {
            b.add_css_class("active");
        }
        let pb = pp_btns.clone();
        let ctx_p = ctx.clone();
        b.connect_clicked(move |_| {
            hypr::set_power_profile(id);
            for (k, btn) in pb.borrow().iter() {
                if *k == id {
                    btn.add_css_class("active");
                } else {
                    btn.remove_css_class("active");
                }
            }
            ctx_p.set_status(&format!("Profile: {label}"));
        });
        pp_btns.borrow_mut().push((id, b.clone()));
        pp_tray.append(&b);
    }
    pp_row.append(&pp_tray);
    g2.append(&pp_row);
    g2.append(&row_sep());

    let sess_row = setting_row("Quick Power Actions", "Lock, sleep, or restart this PC");
    let sess_box = GtkBox::new(Orientation::Horizontal, 8);
    let b_lock = Button::with_label("Lock");
    b_lock.add_css_class("action-btn");
    b_lock.connect_clicked(|_| run_rivetctl(&["lock"]));
    let b_sleep = Button::with_label("Sleep");
    b_sleep.add_css_class("action-btn");
    b_sleep.connect_clicked(|_| hypr::run_power_action("suspend"));
    let b_reboot = Button::with_label("Reboot");
    b_reboot.add_css_class("action-btn");
    b_reboot.add_css_class("danger");
    b_reboot.connect_clicked(|_| hypr::run_power_action("reboot"));
    sess_box.append(&b_lock);
    sess_box.append(&b_sleep);
    sess_box.append(&b_reboot);
    sess_row.append(&sess_box);
    g2.append(&sess_row);
    page.append(&g2);
    page
}

// ── PAGE 9: DATE & TIME ───────────────────────────────────────────────────
fn build_datetime_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Date & Time",
        "Inspect system timezone, network time synchronization, and clock format.",
    );

    let ti = hypr::read_time_info();
    page.append(&section_title("System Clock"));
    let g1 = group_box();

    let r_tz = setting_row("Timezone", "Active system region from timedatectl");
    let v_tz = Label::new(Some(&ti.timezone));
    v_tz.add_css_class("value-readout");
    r_tz.append(&v_tz);
    g1.append(&r_tz);
    g1.append(&row_sep());

    let r_ntp = setting_row(
        "Automatic Network Time (NTP)",
        "Synchronize clock with internet servers",
    );
    let v_ntp = Label::new(Some(if ti.ntp_active { "Active" } else { "Inactive" }));
    v_ntp.add_css_class("value-readout");
    r_ntp.append(&v_ntp);
    g1.append(&r_ntp);
    g1.append(&row_sep());

    if !ti.local_time.is_empty() {
        let r_lt = setting_row("Local Time", "Current system timestamp");
        let v_lt = Label::new(Some(&ti.local_time));
        v_lt.add_css_class("row-desc");
        r_lt.append(&v_lt);
        g1.append(&r_lt);
        g1.append(&row_sep());
    }

    let fmt_row = setting_row(
        "Clock Format",
        "Switch Notch clock between 12-hour and 24-hour",
    );
    let fmt_tray = GtkBox::new(Orientation::Horizontal, 2);
    fmt_tray.add_css_class("seg-tray");
    let is_24 = ctx.cfg.borrow().notch.clock_style == "pro24";
    let b12 = Button::with_label("12-Hour");
    let b24 = Button::with_label("24-Hour");
    b12.add_css_class("seg-btn");
    b24.add_css_class("seg-btn");
    if is_24 {
        b24.add_css_class("active");
    } else {
        b12.add_css_class("active");
    }
    let b12_c = b12.clone();
    let b24_c = b24.clone();
    let ctx_12 = ctx.clone();
    b12.connect_clicked(move |_| {
        ctx_12.cfg.borrow_mut().notch.clock_style = "modern".to_string();
        b12_c.add_css_class("active");
        b24_c.remove_css_class("active");
        ctx_12.save_and_reload("12-hour clock active");
    });
    let b12_d = b12.clone();
    let b24_d = b24.clone();
    let ctx_24 = ctx.clone();
    b24.connect_clicked(move |_| {
        ctx_24.cfg.borrow_mut().notch.clock_style = "pro24".to_string();
        b24_d.add_css_class("active");
        b12_d.remove_css_class("active");
        ctx_24.save_and_reload("24-hour clock active");
    });
    fmt_tray.append(&b12);
    fmt_tray.append(&b24);
    fmt_row.append(&fmt_tray);
    g1.append(&fmt_row);

    page.append(&g1);
    page
}

// ── PAGE 10: APPS & UNINSTALLER ───────────────────────────────────────────
fn build_default_apps_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Apps & Uninstall",
        "Set your preferred apps or cleanly uninstall installed desktop applications.",
    );

    page.append(&section_title("Preferred Applications"));
    let g1 = group_box();

    // Terminal (hyprland.lua `local terminal`)
    let cur_term = hypr::get_hypr_program("terminal", "kitty");
    let terms = [
        "kitty",
        "alacritty",
        "foot",
        "wezterm",
        "ghostty",
        "konsole",
    ];
    let term_row = setting_row("Terminal Emulator", "Launched by Super + Q");
    let term_list = StringList::new(&terms);
    let term_dd = DropDown::new(Some(term_list), gtk::Expression::NONE);
    if let Some(pos) = terms.iter().position(|t| *t == cur_term) {
        term_dd.set_selected(pos as u32);
    }
    let ctx_t = ctx.clone();
    term_dd.connect_selected_notify(move |dd| {
        if let Some(t) = terms.get(dd.selected() as usize) {
            hypr::update_hyprland_local_var("terminal", t);
            ctx_t.set_status(&format!("Default terminal: {t}"));
        }
    });
    term_row.append(&term_dd);
    g1.append(&term_row);
    g1.append(&row_sep());

    // File Manager (hyprland.lua `local fileManager` + xdg-mime)
    let cur_fm = hypr::get_hypr_program("fileManager", "dolphin");
    let fms = [
        ("Dolphin", "dolphin", "org.kde.dolphin.desktop"),
        ("Nautilus", "nautilus", "org.gnome.Nautilus.desktop"),
        ("Thunar", "thunar", "thunar.desktop"),
        ("PCManFM", "pcmanfm", "pcmanfm.desktop"),
    ];
    let fm_labels: Vec<&str> = fms.iter().map(|(l, _, _)| *l).collect();
    let fm_row = setting_row("File Manager", "Launched by Super + E and directory links");
    let fm_list = StringList::new(&fm_labels);
    let fm_dd = DropDown::new(Some(fm_list), gtk::Expression::NONE);
    if let Some(pos) = fms.iter().position(|(_, cmd, _)| *cmd == cur_fm) {
        fm_dd.set_selected(pos as u32);
    }
    let ctx_fm = ctx.clone();
    fm_dd.connect_selected_notify(move |dd| {
        if let Some((label, cmd, desk)) = fms.get(dd.selected() as usize) {
            hypr::update_hyprland_local_var("fileManager", cmd);
            hypr::set_default_mime_app(desk, &["inode/directory"]);
            ctx_fm.set_status(&format!("File manager: {label}"));
        }
    });
    fm_row.append(&fm_dd);
    g1.append(&fm_row);
    g1.append(&row_sep());

    // Web Browser (xdg-mime)
    let cur_br = hypr::get_default_mime_app("x-scheme-handler/https");
    let browsers = [
        ("Firefox", "firefox.desktop"),
        ("Chromium", "chromium.desktop"),
        ("Google Chrome", "google-chrome.desktop"),
        ("Brave", "brave-browser.desktop"),
        ("Zen Browser", "zen.desktop"),
    ];
    let br_labels: Vec<&str> = browsers.iter().map(|(l, _)| *l).collect();
    let br_row = setting_row("Web Browser", &format!("Current handler: {cur_br}"));
    let br_list = StringList::new(&br_labels);
    let br_dd = DropDown::new(Some(br_list), gtk::Expression::NONE);
    if let Some(pos) = browsers.iter().position(|(_, d)| *d == cur_br) {
        br_dd.set_selected(pos as u32);
    }
    let ctx_br = ctx.clone();
    br_dd.connect_selected_notify(move |dd| {
        if let Some((label, desk)) = browsers.get(dd.selected() as usize) {
            hypr::set_default_mime_app(
                desk,
                &[
                    "x-scheme-handler/http",
                    "x-scheme-handler/https",
                    "text/html",
                ],
            );
            ctx_br.set_status(&format!("Web browser: {label}"));
        }
    });
    br_row.append(&br_dd);
    g1.append(&br_row);

    page.append(&g1);

    // Installed Apps & Uninstaller
    page.append(&section_title("Installed Applications"));
    let filter_bar = GtkBox::new(Orientation::Horizontal, 8);
    let search_entry = gtk::Entry::new();
    search_entry.set_placeholder_text(Some("Search installed apps or packages…"));
    search_entry.set_hexpand(true);
    let count_lbl = Label::new(Some("Loading…"));
    count_lbl.add_css_class("row-desc");
    let refresh_btn = Button::with_label("Refresh");
    refresh_btn.add_css_class("action-btn");
    filter_bar.append(&search_entry);
    filter_bar.append(&count_lbl);
    filter_bar.append(&refresh_btn);
    page.append(&filter_bar);

    let apps_card = group_box();
    apps_card.set_margin_top(6);
    page.append(&apps_card);

    let installed_cache: Rc<RefCell<Vec<hypr::InstalledAppPkg>>> =
        Rc::new(RefCell::new(Vec::new()));

    let render_list: Rc<dyn Fn(&str)> = {
        let apps_card_r = apps_card.clone();
        let cache_r = installed_cache.clone();
        let count_r = count_lbl.clone();
        let ctx_r = ctx.clone();
        Rc::new(move |query: &str| {
            while let Some(child) = apps_card_r.first_child() {
                apps_card_r.remove(&child);
            }
            let q = query.trim().to_ascii_lowercase();
            let items: Vec<hypr::InstalledAppPkg> = cache_r
                .borrow()
                .iter()
                .filter(|a| {
                    q.is_empty()
                        || a.name.to_ascii_lowercase().contains(&q)
                        || a.pkg.to_ascii_lowercase().contains(&q)
                })
                .cloned()
                .collect();
            count_r.set_text(&format!("{} apps", items.len()));

            if items.is_empty() {
                let empty = Label::new(Some("No matching installed applications."));
                empty.add_css_class("row-desc");
                empty.set_margin_top(14);
                empty.set_margin_bottom(14);
                apps_card_r.append(&empty);
                return;
            }

            for (idx, app) in items.into_iter().enumerate() {
                if idx > 0 {
                    apps_card_r.append(&row_sep());
                }
                let meta = if app.size.is_empty() {
                    format!("{} · {}", app.pkg, app.version)
                } else {
                    format!("{} · {} · {}", app.pkg, app.version, app.size)
                };
                let row = setting_row(&app.name, &meta);
                let btn = Button::with_label("Uninstall");
                btn.add_css_class("action-btn");
                btn.set_width_request(96);
                let armed = Rc::new(std::cell::Cell::new(false));
                let pkg_name = app.pkg.clone();
                let ctx_u = ctx_r.clone();
                let cache_u = cache_r.clone();
                let row_u = row.clone();
                let count_u = count_r.clone();
                btn.connect_clicked(move |b| {
                    if !armed.get() {
                        armed.set(true);
                        b.set_label("Confirm");
                        b.add_css_class("danger-btn");
                        return;
                    }
                    b.set_sensitive(false);
                    b.set_label("Auth…");
                    match hypr::uninstall_package(&pkg_name) {
                        Ok(msg) => {
                            ctx_u.set_status(&msg);
                            let b_c = b.clone();
                            let ctx_c = ctx_u.clone();
                            let cache_c = cache_u.clone();
                            let row_c = row_u.clone();
                            let count_c = count_u.clone();
                            let pkg_c = pkg_name.clone();
                            let armed_c = armed.clone();
                            let ticks = Rc::new(std::cell::Cell::new(0u32));
                            glib::timeout_add_local(
                                std::time::Duration::from_millis(700),
                                move || {
                                    let t = ticks.get() + 1;
                                    ticks.set(t);
                                    if !hypr::is_package_installed(&pkg_c) {
                                        cache_c.borrow_mut().retain(|a| a.pkg != pkg_c);
                                        row_c.set_visible(false);
                                        count_c
                                            .set_text(&format!("{} apps", cache_c.borrow().len()));
                                        ctx_c.set_status(&format!("Uninstalled {pkg_c}"));
                                        glib::ControlFlow::Break
                                    } else if t >= 65 {
                                        armed_c.set(false);
                                        b_c.remove_css_class("danger-btn");
                                        b_c.set_label("Uninstall");
                                        b_c.set_sensitive(true);
                                        glib::ControlFlow::Break
                                    } else {
                                        glib::ControlFlow::Continue
                                    }
                                },
                            );
                        }
                        Err(err) => {
                            armed.set(false);
                            b.remove_css_class("danger-btn");
                            b.set_label("Uninstall");
                            b.set_sensitive(true);
                            ctx_u.set_status(&err);
                        }
                    }
                });
                row.append(&btn);
                apps_card_r.append(&row);
            }
        })
    };

    let load_apps: Rc<dyn Fn()> = {
        let cache_l = installed_cache.clone();
        let render_l = render_list.clone();
        let search_l = search_entry.clone();
        let count_l = count_lbl.clone();
        Rc::new(move || {
            count_l.set_text("Scanning…");
            let (tx, rx) = std::sync::mpsc::channel::<Vec<hypr::InstalledAppPkg>>();
            std::thread::spawn(move || {
                let _ = tx.send(hypr::list_installed_gui_apps());
            });
            let cache_c = cache_l.clone();
            let render_c = render_l.clone();
            let search_c = search_l.clone();
            glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
                match rx.try_recv() {
                    Ok(list) => {
                        *cache_c.borrow_mut() = list;
                        render_c(&search_c.text());
                        glib::ControlFlow::Break
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
                }
            });
        })
    };

    {
        let render_s = render_list.clone();
        search_entry.connect_changed(move |e| render_s(&e.text()));
    }
    {
        let load_r = load_apps.clone();
        refresh_btn.connect_clicked(move |_| load_r());
    }
    load_apps();

    page
}

// ── PAGE 11: STORAGE & ACCOUNT ────────────────────────────────────────────
fn build_storage_account_page(_ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Storage & Account",
        "Inspect live disk capacity and your Rivet user identity.",
    );

    let info = hypr::read_system_info();
    page.append(&section_title("Account"));
    let g1 = group_box();

    let acct_row = setting_row(
        &info.username,
        &format!("{} · Shell: {}", info.hostname, info.shell),
    );
    if let Some(face) = hypr::user_face_path()
        && face.is_file()
    {
        let av = Image::from_file(face);
        av.set_pixel_size(40);
        acct_row.prepend(&av);
    }
    g1.append(&acct_row);
    page.append(&g1);

    page.append(&section_title("Storage"));
    let g2 = group_box();
    let mounts = hypr::read_disk_mounts();
    for (i, m) in mounts.iter().enumerate() {
        let r = setting_row(
            &format!("Volume {}", m.mount),
            &format!("{} used of {} ({} free)", m.used, m.total, m.avail),
        );
        let pct_lbl = Label::new(Some(&format!("{:.0}%", m.pct)));
        pct_lbl.add_css_class("value-readout");
        r.append(&pct_lbl);
        g2.append(&r);

        let bar = ProgressBar::new();
        bar.set_fraction(m.pct / 100.0);
        bar.set_margin_bottom(10);
        g2.append(&bar);

        if i + 1 < mounts.len() {
            g2.append(&row_sep());
        }
    }
    page.append(&g2);
    page
}

type RebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

// ── PAGE 9: SHORTCUTS & KEYBINDS ──────────────────────────────────────────
fn gdk_mods_to_hypr(state: gtk::gdk::ModifierType) -> Vec<String> {
    let mut mods = Vec::new();
    if state.contains(gtk::gdk::ModifierType::SUPER_MASK)
        || state.contains(gtk::gdk::ModifierType::META_MASK)
    {
        mods.push("SUPER".into());
    }
    if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        mods.push("CTRL".into());
    }
    if state.contains(gtk::gdk::ModifierType::ALT_MASK) {
        mods.push("ALT".into());
    }
    if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
        mods.push("SHIFT".into());
    }
    mods
}

fn is_modifier_only_key(key: gtk::gdk::Key) -> bool {
    matches!(
        key,
        gtk::gdk::Key::Shift_L
            | gtk::gdk::Key::Shift_R
            | gtk::gdk::Key::Control_L
            | gtk::gdk::Key::Control_R
            | gtk::gdk::Key::Alt_L
            | gtk::gdk::Key::Alt_R
            | gtk::gdk::Key::Super_L
            | gtk::gdk::Key::Super_R
            | gtk::gdk::Key::Meta_L
            | gtk::gdk::Key::Meta_R
            | gtk::gdk::Key::ISO_Level3_Shift
            | gtk::gdk::Key::Caps_Lock
    )
}

fn gdk_key_to_hypr(key: gtk::gdk::Key) -> Option<String> {
    if is_modifier_only_key(key) {
        return None;
    }
    let name = key.name()?;
    let s = name.as_str();
    if s.len() == 1 {
        Some(s.to_ascii_uppercase())
    } else {
        Some(s.to_string())
    }
}

fn build_shortcuts_page(ctx: &AppCtx) -> GtkBox {
    use rivet_core::keybinds::{KeybindCategory, KeybindEntry, KeybindsConfig};

    let page = page_shell(
        "Shortcuts & Keybinds",
        "Click any keybind pill to record a new combo, toggle bindings on/off, or add custom commands. Changes sync live to Hyprland.",
    );

    let kb_cfg = Rc::new(RefCell::new(KeybindsConfig::load()));
    let filter_text = Rc::new(RefCell::new(String::new()));
    let recording_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    // Top search + action bar
    let top_bar = GtkBox::new(Orientation::Horizontal, 8);
    top_bar.set_margin_bottom(8);
    let search = Entry::new();
    search.set_placeholder_text(Some("Filter shortcuts or commands…"));
    search.set_hexpand(true);
    let sync_btn = Button::with_label("Sync Hyprland");
    sync_btn.add_css_class("action-btn");
    let reset_btn = Button::with_label("Reset Defaults");
    reset_btn.add_css_class("action-btn");
    top_bar.append(&search);
    top_bar.append(&sync_btn);
    top_bar.append(&reset_btn);
    page.append(&top_bar);

    let list_host = GtkBox::new(Orientation::Vertical, 0);
    page.append(&list_host);

    // Use a stable recursive rebuild closure so inner row buttons can re-render cleanly.
    let rebuild_slot: RebuildSlot = Rc::new(RefCell::new(None));
    {
        let host = list_host.clone();
        let kb_c = kb_cfg.clone();
        let filt_c = filter_text.clone();
        let rec_c = recording_id.clone();
        let ctx_c = ctx.clone();
        let slot_c = rebuild_slot.clone();
        let cb: Rc<dyn Fn()> = Rc::new(move || {
            populate_keybinds_ui(&host, &kb_c, &filt_c, &rec_c, &ctx_c, &slot_c);
        });
        *rebuild_slot.borrow_mut() = Some(cb.clone());
        cb();
    }

    // Live search filtering
    {
        let filt_c = filter_text.clone();
        let slot_c = rebuild_slot.clone();
        search.connect_changed(move |e| {
            *filt_c.borrow_mut() = e.text().to_string();
            if let Some(ref f) = *slot_c.borrow() {
                f();
            }
        });
    }

    // Sync button
    {
        let kb_c = kb_cfg.clone();
        let ctx_c = ctx.clone();
        sync_btn.connect_clicked(move |_| match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
            Ok(msg) => ctx_c.set_status(&msg),
            Err(err) => ctx_c.set_status(&err),
        });
    }

    // Reset Defaults button
    {
        let kb_c = kb_cfg.clone();
        let rec_c = recording_id.clone();
        let ctx_c = ctx.clone();
        let slot_c = rebuild_slot.clone();
        reset_btn.connect_clicked(move |_| {
            *rec_c.borrow_mut() = None;
            let def = KeybindsConfig::default();
            *kb_c.borrow_mut() = def;
            match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
                Ok(_) => ctx_c.set_status("Keybinds reset to defaults"),
                Err(err) => ctx_c.set_status(&err),
            }
            if let Some(ref f) = *slot_c.borrow() {
                f();
            }
        });
    }

    // ── Add Custom Shortcut Card ──
    page.append(&section_title("Add Custom Shortcut"));
    let add_card = group_box();
    let add_row1 = GtkBox::new(Orientation::Horizontal, 8);
    add_row1.set_margin_top(10);
    add_row1.set_margin_bottom(6);
    add_row1.set_margin_start(14);
    add_row1.set_margin_end(14);

    let name_entry = Entry::new();
    name_entry.set_placeholder_text(Some("Label (e.g. Open Terminal)"));
    name_entry.set_hexpand(true);
    let cmd_entry = Entry::new();
    cmd_entry.set_placeholder_text(Some("Command (e.g. kitty)"));
    cmd_entry.set_hexpand(true);
    add_row1.append(&name_entry);
    add_row1.append(&cmd_entry);
    add_card.append(&add_row1);

    let add_row2 = GtkBox::new(Orientation::Horizontal, 8);
    add_row2.set_margin_top(2);
    add_row2.set_margin_bottom(12);
    add_row2.set_margin_start(14);
    add_row2.set_margin_end(14);

    let new_mods: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec!["SUPER".into()]));
    let new_key: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let new_recording = Rc::new(Cell::new(false));

    let rec_new_btn = Button::with_label("Record Key Combo…");
    rec_new_btn.add_css_class("action-btn");
    rec_new_btn.set_hexpand(true);

    let add_btn = Button::with_label("Add Shortcut");
    add_btn.add_css_class("action-btn");

    {
        let rec_flag = new_recording.clone();
        let btn_c = rec_new_btn.clone();
        rec_new_btn.connect_clicked(move |_| {
            let next = !rec_flag.get();
            rec_flag.set(next);
            if next {
                btn_c.set_label("Press key combo… (Esc to cancel)");
                btn_c.grab_focus();
            } else {
                btn_c.set_label("Record Key Combo…");
            }
        });

        let key_ctrl = gtk::EventControllerKey::new();
        let rec_flag2 = new_recording.clone();
        let nm = new_mods.clone();
        let nk = new_key.clone();
        let btn_c2 = rec_new_btn.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, state| {
            if !rec_flag2.get() {
                return glib::Propagation::Proceed;
            }
            if key == gtk::gdk::Key::Escape {
                rec_flag2.set(false);
                btn_c2.set_label("Record Key Combo…");
                return glib::Propagation::Stop;
            }
            if let Some(kname) = gdk_key_to_hypr(key) {
                let mods = gdk_mods_to_hypr(state);
                let preview = KeybindEntry {
                    mods: mods.clone(),
                    key: kname.clone(),
                    ..Default::default()
                }
                .display_combo();
                *nm.borrow_mut() = mods;
                *nk.borrow_mut() = kname;
                rec_flag2.set(false);
                btn_c2.set_label(&preview);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Stop
        });
        rec_new_btn.add_controller(key_ctrl);
    }

    {
        let kb_c = kb_cfg.clone();
        let ne = name_entry.clone();
        let ce = cmd_entry.clone();
        let nm = new_mods.clone();
        let nk = new_key.clone();
        let rb = rec_new_btn.clone();
        let ctx_c = ctx.clone();
        let slot_c = rebuild_slot.clone();
        add_btn.connect_clicked(move |_| {
            let label = ne.text().trim().to_string();
            let command = ce.text().trim().to_string();
            let key = nk.borrow().trim().to_string();
            if label.is_empty() || command.is_empty() || key.is_empty() {
                ctx_c.set_status("Enter a label, command, and record a key combo first");
                return;
            }
            let id = format!(
                "custom-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            kb_c.borrow_mut().binds.push(KeybindEntry {
                id,
                label: label.clone(),
                category: KeybindCategory::Custom,
                mods: nm.borrow().clone(),
                key,
                command,
                enabled: true,
                release: false,
            });
            ne.set_text("");
            ce.set_text("");
            nk.borrow_mut().clear();
            rb.set_label("Record Key Combo…");
            match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
                Ok(_) => ctx_c.set_status(&format!("Added shortcut: {label}")),
                Err(err) => ctx_c.set_status(&err),
            }
            if let Some(ref f) = *slot_c.borrow() {
                f();
            }
        });
    }

    add_row2.append(&rec_new_btn);
    add_row2.append(&add_btn);
    add_card.append(&add_row2);
    page.append(&add_card);

    // ── Trackpad & Touch Gestures Reference ──
    page.append(&section_title("Trackpad & Touch Gestures"));
    let g_gest = group_box();
    let gestures = [
        ("2-Finger Swipe Right", "Go Back"),
        ("3-Finger Swipe Up / Down", "Overview / Minimize"),
        ("3-Finger Swipe Left / Right", "Switch Workspace"),
        ("4-Finger Swipe Up / Down", "App Finder / System Controls"),
    ];
    for (i, (k, desc)) in gestures.iter().enumerate() {
        let r = setting_row(desc, "");
        let badge = Label::new(Some(k));
        badge.add_css_class("kbd-text");
        r.append(&badge);
        g_gest.append(&r);
        if i + 1 < gestures.len() {
            g_gest.append(&row_sep());
        }
    }
    page.append(&g_gest);

    page
}

fn populate_keybinds_ui(
    host: &GtkBox,
    kb_cfg: &Rc<RefCell<rivet_core::keybinds::KeybindsConfig>>,
    filter_text: &Rc<RefCell<String>>,
    recording_id: &Rc<RefCell<Option<String>>>,
    ctx: &AppCtx,
    rebuild_slot: &RebuildSlot,
) {
    use rivet_core::keybinds::KeybindCategory;

    while let Some(child) = host.first_child() {
        host.remove(&child);
    }

    let query = filter_text.borrow().trim().to_ascii_lowercase();
    let cfg_snap = kb_cfg.borrow().clone();
    let conflicts = cfg_snap.find_conflicts();
    let active_rec = recording_id.borrow().clone();

    for cat in [
        KeybindCategory::RivetShell,
        KeybindCategory::Capture,
        KeybindCategory::Custom,
    ] {
        let items: Vec<_> = cfg_snap
            .binds
            .iter()
            .filter(|b| b.category == cat)
            .filter(|b| {
                query.is_empty()
                    || b.label.to_ascii_lowercase().contains(&query)
                    || b.command.to_ascii_lowercase().contains(&query)
                    || b.display_combo().to_ascii_lowercase().contains(&query)
            })
            .collect();
        if items.is_empty() {
            continue;
        }

        host.append(&section_title(cat.title()));
        let g = group_box();

        for (i, bind) in items.iter().enumerate() {
            let sub = if let Some(other) = conflicts.get(&bind.id) {
                format!("Conflict with \"{other}\" · {}", bind.command)
            } else {
                bind.command.clone()
            };
            let r = setting_row(&bind.label, &sub);

            let is_rec = active_rec.as_deref() == Some(bind.id.as_str());
            let btn_label = if is_rec {
                "Press keys… (Esc)".to_string()
            } else {
                bind.display_combo()
            };
            let kbd_btn = Button::with_label(&btn_label);
            kbd_btn.add_css_class("action-btn");
            if is_rec {
                kbd_btn.add_css_class("active");
            }

            {
                let id_c = bind.id.clone();
                let rec_c = recording_id.clone();
                let slot_c = rebuild_slot.clone();
                kbd_btn.connect_clicked(move |_| {
                    let mut rmut = rec_c.borrow_mut();
                    if rmut.as_deref() == Some(id_c.as_str()) {
                        *rmut = None;
                    } else {
                        *rmut = Some(id_c.clone());
                    }
                    drop(rmut);
                    if let Some(ref f) = *slot_c.borrow() {
                        f();
                    }
                });
            }

            if is_rec {
                let key_ctrl = gtk::EventControllerKey::new();
                let id_c = bind.id.clone();
                let kb_c = kb_cfg.clone();
                let rec_c = recording_id.clone();
                let ctx_c = ctx.clone();
                let slot_c = rebuild_slot.clone();
                key_ctrl.connect_key_pressed(move |_, key, _, state| {
                    if key == gtk::gdk::Key::Escape {
                        *rec_c.borrow_mut() = None;
                        if let Some(ref f) = *slot_c.borrow() {
                            f();
                        }
                        return glib::Propagation::Stop;
                    }
                    if let Some(kname) = gdk_key_to_hypr(key) {
                        let mods = gdk_mods_to_hypr(state);
                        if let Some(entry) =
                            kb_c.borrow_mut().binds.iter_mut().find(|b| b.id == id_c)
                        {
                            entry.mods = mods;
                            entry.key = kname;
                            entry.release = false;
                        }
                        *rec_c.borrow_mut() = None;
                        match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
                            Ok(msg) => ctx_c.set_status(&msg),
                            Err(err) => ctx_c.set_status(&err),
                        }
                        if let Some(ref f) = *slot_c.borrow() {
                            f();
                        }
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Stop
                });
                kbd_btn.add_controller(key_ctrl);
                let focus_btn = kbd_btn.clone();
                glib::idle_add_local_once(move || {
                    focus_btn.grab_focus();
                });
            }

            let sw = Switch::new();
            sw.set_active(bind.enabled);
            sw.set_valign(Align::Center);
            {
                let id_c = bind.id.clone();
                let kb_c = kb_cfg.clone();
                let ctx_c = ctx.clone();
                let slot_c = rebuild_slot.clone();
                sw.connect_state_set(move |_, active| {
                    if let Some(entry) = kb_c.borrow_mut().binds.iter_mut().find(|b| b.id == id_c) {
                        entry.enabled = active;
                    }
                    match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
                        Ok(msg) => ctx_c.set_status(&msg),
                        Err(err) => ctx_c.set_status(&err),
                    }
                    if let Some(ref f) = *slot_c.borrow() {
                        f();
                    }
                    glib::Propagation::Proceed
                });
            }

            r.append(&kbd_btn);
            r.append(&sw);

            if bind.category == KeybindCategory::Custom {
                let del_btn = Button::with_label("×");
                del_btn.add_css_class("action-btn");
                let id_c = bind.id.clone();
                let kb_c = kb_cfg.clone();
                let ctx_c = ctx.clone();
                let slot_c = rebuild_slot.clone();
                del_btn.connect_clicked(move |_| {
                    kb_c.borrow_mut().binds.retain(|b| b.id != id_c);
                    match hypr::sync_rivet_keybinds(&kb_c.borrow()) {
                        Ok(_) => ctx_c.set_status("Removed custom shortcut"),
                        Err(err) => ctx_c.set_status(&err),
                    }
                    if let Some(ref f) = *slot_c.borrow() {
                        f();
                    }
                });
                r.append(&del_btn);
            }

            g.append(&r);
            if i + 1 < items.len() {
                g.append(&row_sep());
            }
        }
        host.append(&g);
    }
}

// ── PAGE 10: ABOUT & RESET ────────────────────────────────────────────────
fn build_system_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "About & Reset",
        "Hardware details, shell actions, and configuration recovery.",
    );

    let info = hypr::read_system_info();
    page.append(&section_title("This Device"));
    let g1 = group_box();
    let rows = [
        ("Hostname", info.hostname),
        ("Operating System", info.os_name),
        ("Kernel", info.kernel),
        ("Processor", info.cpu),
        ("Memory", info.memory),
        ("Uptime", info.uptime),
        ("Shell", "Rivet AMOLED Shell v0.1.0".to_string()),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        let r = setting_row(k, "");
        let val = Label::new(Some(v));
        val.add_css_class("row-desc");
        r.append(&val);
        g1.append(&r);
        if i + 1 < rows.len() {
            g1.append(&row_sep());
        }
    }
    page.append(&g1);

    page.append(&section_title("Shell & Recovery"));
    let g2 = group_box();

    let actions = setting_row("Quick Surfaces", "Reload config or open Rivet overlays");
    let act_box = GtkBox::new(Orientation::Horizontal, 8);
    for (label, args) in [
        ("Reload", vec!["reload"]),
        ("Overview", vec!["toggle", "overview"]),
        ("Controls", vec!["toggle", "controls"]),
        ("Tutorial", vec!["open", "welcome"]),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("action-btn");
        let ctx_a = ctx.clone();
        b.connect_clicked(move |_| {
            run_rivetctl(&args);
            ctx_a.set_status(&format!("Triggered {label}"));
        });
        act_box.append(&b);
    }
    actions.append(&act_box);
    g2.append(&actions);
    g2.append(&row_sep());

    let reset_row = setting_row(
        "Reset Rivet Settings",
        "Restore default fonts, colors, sizes, and wallpaper accent sync",
    );
    let reset_btn = Button::with_label("Reset Defaults");
    reset_btn.add_css_class("action-btn");
    reset_btn.add_css_class("danger");
    let ctx_r = ctx.clone();
    reset_btn.connect_clicked(move |_| {
        *ctx_r.cfg.borrow_mut() = RivetConfig::default();
        ctx_r.save_and_reload("Defaults restored");
    });
    reset_row.append(&reset_btn);
    g2.append(&reset_row);
    page.append(&g2);
    page
}

// ── REUSABLE BUILDERS ─────────────────────────────────────────────────────
fn page_shell(title: &str, subtitle: &str) -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 6);
    let t = Label::new(Some(title));
    t.set_halign(Align::Start);
    t.add_css_class("page-title");
    let s = Label::new(Some(subtitle));
    s.set_halign(Align::Start);
    s.set_wrap(true);
    s.add_css_class("page-subtitle");
    b.append(&t);
    b.append(&s);
    b
}

fn section_title(text: &str) -> Label {
    let l = Label::new(Some(text));
    l.set_halign(Align::Start);
    l.add_css_class("section-label");
    l
}

fn group_box() -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 0);
    b.add_css_class("settings-group");
    b
}

fn row_sep() -> Separator {
    let s = Separator::new(Orientation::Horizontal);
    s.add_css_class("row-sep");
    s
}

fn setting_row(title: &str, desc: &str) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 16);
    row.add_css_class("setting-row");
    row.set_valign(Align::Center);
    let left = GtkBox::new(Orientation::Vertical, 2);
    left.set_hexpand(true);
    let t = Label::new(Some(title));
    t.set_halign(Align::Start);
    t.add_css_class("row-title");
    left.append(&t);
    if !desc.is_empty() {
        let d = Label::new(Some(desc));
        d.set_halign(Align::Start);
        d.set_wrap(true);
        d.add_css_class("row-desc");
        left.append(&d);
    }
    row.append(&left);
    row
}

fn switch_row(
    title: &str,
    desc: &str,
    initial: bool,
    on_change: impl Fn(bool) + 'static,
) -> GtkBox {
    let row = setting_row(title, desc);
    let sw = Switch::new();
    sw.set_active(initial);
    sw.set_valign(Align::Center);
    sw.connect_state_set(move |_, state| {
        on_change(state);
        gtk::glib::Propagation::Proceed
    });
    row.append(&sw);
    row
}

#[allow(clippy::too_many_arguments)]
fn slider_row(
    title: &str,
    desc: &str,
    min: f64,
    max: f64,
    step: f64,
    initial: f64,
    unit: &'static str,
    on_change: impl Fn(f64) + 'static,
) -> GtkBox {
    let row = setting_row(title, desc);
    let right = GtkBox::new(Orientation::Horizontal, 10);
    right.set_valign(Align::Center);

    let val_lbl = Label::new(Some(&format_slider_val(initial, step, unit)));
    val_lbl.add_css_class("value-readout");
    val_lbl.set_width_request(54);
    val_lbl.set_xalign(1.0);

    let scale = Scale::with_range(Orientation::Horizontal, min, max, step);
    scale.set_value(initial.clamp(min, max));
    scale.set_draw_value(false);
    scale.set_width_request(186);

    let vl = val_lbl.clone();
    scale.connect_value_changed(move |s| {
        let v = s.value();
        vl.set_text(&format_slider_val(v, step, unit));
        on_change(v);
    });

    right.append(&scale);
    right.append(&val_lbl);
    row.append(&right);
    row
}

fn format_slider_val(v: f64, step: f64, unit: &str) -> String {
    if step < 1.0 {
        format!("{v:+.2}{unit}")
    } else {
        format!("{}{unit}", v.round() as i64)
    }
}

fn font_row(
    title: &str,
    desc: &str,
    fonts: &[String],
    current: &str,
    on_change: impl Fn(String) + 'static,
) -> GtkBox {
    let row = setting_row(title, desc);
    let mut list_vec: Vec<String> = fonts.to_vec();
    if !current.is_empty() && !list_vec.iter().any(|f| f == current) {
        list_vec.insert(0, current.to_string());
    }
    let refs: Vec<&str> = list_vec.iter().map(String::as_str).collect();
    let model = StringList::new(&refs);
    let dd = DropDown::new(Some(model), gtk::Expression::NONE);
    dd.set_enable_search(true);
    dd.set_width_request(210);
    if let Some(pos) = list_vec.iter().position(|f| f == current) {
        dd.set_selected(pos as u32);
    }
    dd.connect_selected_notify(move |d| {
        let idx = d.selected() as usize;
        if let Some(fam) = list_vec.get(idx) {
            on_change(fam.clone());
        }
    });
    row.append(&dd);
    row
}

#[allow(deprecated)]
fn color_row(
    title: &str,
    desc: &str,
    current_hex: &str,
    on_change: impl Fn(String) + 'static,
) -> GtkBox {
    let row = setting_row(title, desc);
    let controls = GtkBox::new(Orientation::Horizontal, 6);
    controls.set_valign(Align::Center);

    let on_change = Rc::new(on_change);
    let entry = Entry::new();
    entry.add_css_class("hex-entry");
    entry.set_text(current_hex);
    entry.set_max_length(7);

    let (r, g, b) = parse_hex_rgb(current_hex, (0.85, 0.47, 0.27));
    let color_btn = ColorButton::with_rgba(&gdk::RGBA::new(r as f32, g as f32, b as f32, 1.0));
    color_btn.set_use_alpha(false);

    for (_, hex) in PRESET_SWATCHES {
        let sw = Button::new();
        sw.add_css_class("swatch-btn");
        let css = CssProvider::new();
        css.load_from_data(&format!("button {{ background-color: {hex}; }}"));
        sw.style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let e_c = entry.clone();
        let cb_c = color_btn.clone();
        let oc = on_change.clone();
        let hex_s = (*hex).to_string();
        sw.connect_clicked(move |_| {
            e_c.set_text(&hex_s);
            let (sr, sg, sb) = parse_hex_rgb(&hex_s, (1.0, 1.0, 1.0));
            cb_c.set_rgba(&gdk::RGBA::new(sr as f32, sg as f32, sb as f32, 1.0));
            oc(hex_s.clone());
        });
        controls.append(&sw);
    }

    let e_cb = entry.clone();
    let oc_cb = on_change.clone();
    color_btn.connect_color_set(move |btn| {
        let rgba = btn.rgba();
        let hex = format!(
            "#{:02x}{:02x}{:02x}",
            (rgba.red() * 255.0).round() as u8,
            (rgba.green() * 255.0).round() as u8,
            (rgba.blue() * 255.0).round() as u8
        );
        if e_cb.text().as_str() != hex {
            e_cb.set_text(&hex);
            oc_cb(hex);
        }
    });

    let cb_e = color_btn.clone();
    let oc_e = on_change.clone();
    entry.connect_activate(move |e| {
        let raw = e.text().to_string();
        let clean = raw.trim();
        let with_hash = if clean.starts_with('#') {
            clean.to_string()
        } else {
            format!("#{clean}")
        };
        if with_hash.len() == 7 {
            let (sr, sg, sb) = parse_hex_rgb(&with_hash, (1.0, 1.0, 1.0));
            cb_e.set_rgba(&gdk::RGBA::new(sr as f32, sg as f32, sb as f32, 1.0));
            oc_e(with_hash);
        }
    });

    controls.append(&color_btn);
    controls.append(&entry);
    row.append(&controls);
    row
}

fn run_rivetctl(args: &[&str]) {
    let bin = find_rivetctl();
    let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    std::thread::spawn(move || {
        let _ = Command::new(bin).args(&owned).status();
    });
}

fn find_rivetctl() -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("rivetctl");
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from("rivetctl")
}

fn find_rivet_logo() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        candidates.push(h.join(".local/share/icons/hicolor/256x256/apps/rivet.png"));
        candidates.push(h.join("DOTS/assets/logo.png"));
    }
    candidates.push(PathBuf::from(
        "/usr/share/icons/hicolor/256x256/apps/rivet.png",
    ));
    candidates.into_iter().find(|p| p.is_file())
}

fn install_css(initial_accent: &str) -> CssProvider {
    let accent_provider = CssProvider::new();
    apply_dynamic_accent_css(&accent_provider, initial_accent);

    let base_provider = CssProvider::new();
    base_provider.load_from_data(STYLE_CSS);

    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &accent_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        gtk::style_context_add_provider_for_display(
            &display,
            &base_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
    }
    accent_provider
}
