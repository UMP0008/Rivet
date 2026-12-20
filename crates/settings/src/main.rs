mod hypr;

use gtk::gdk;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, ColorButton, CssProvider,
    DropDown, Entry, Image, Label, Orientation, Scale, ScrolledWindow, Separator, Stack,
    StackTransitionType, StringList, Switch,
};
use rivet_core::config::{AnimationMode, RivetConfig, parse_hex_rgb};
use rivet_core::state::{ClockStyle, ThemeState};
use std::cell::RefCell;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

const APP_ID: &str = "dev.rivet.Settings";
const STYLE_CSS: &str = include_str!("style.css");

const PRESET_SWATCHES: &[(&str, &str)] = &[
    ("Copper", "#d97745"),
    ("Ice", "#f2f2f7"),
    ("Cobalt", "#5b9bf8"),
    ("Mint", "#34d399"),
    ("Amber", "#f59e0b"),
    ("Rose", "#f43f5e"),
    ("Violet", "#a78bfa"),
];

fn main() {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run();
}

#[derive(Clone)]
struct AppCtx {
    cfg: Rc<RefCell<RivetConfig>>,
    status: Label,
    fonts: Rc<Vec<String>>,
}

impl AppCtx {
    fn save_and_reload(&self, msg: &str) {
        let mut cfg = self.cfg.borrow_mut();
        cfg.clamp_values();
        match cfg.save() {
            Ok(()) => {
                // Also mirror clock style into ThemeState for compatibility
                let mut theme = ThemeState::load();
                theme.clock_style = ClockStyle::from_str_id(&cfg.notch.clock_style);
                let _ = theme.save();
                drop(cfg);
                run_rivetctl(&["reload"]);
                self.status.set_text(msg);
            }
            Err(e) => self.status.set_text(&format!("Save failed: {e}")),
        }
    }

    fn set_status(&self, msg: &str) {
        self.status.set_text(msg);
    }
}

fn build_ui(app: &Application) {
    install_css();

    let cfg = Rc::new(RefCell::new(RivetConfig::load()));
    let hypr_state = Rc::new(RefCell::new(hypr::load_hypr_state()));
    let fonts = Rc::new(hypr::list_system_fonts());

    let window = ApplicationWindow::builder()
        .application(app)
        .title("Rivet Settings")
        .default_width(1060)
        .default_height(740)
        .build();
    window.add_css_class("rivet-settings");

    let root = GtkBox::new(Orientation::Horizontal, 0);

    // ── LEFT SIDEBAR ──────────────────────────────────────────────────────
    let sidebar = GtkBox::new(Orientation::Vertical, 6);
    sidebar.add_css_class("settings-sidebar");
    sidebar.set_width_request(238);

    // Brand header
    let brand_row = GtkBox::new(Orientation::Horizontal, 10);
    brand_row.set_margin_bottom(10);
    if let Some(logo) = find_rivet_logo() {
        let img = Image::from_file(logo);
        img.set_pixel_size(34);
        brand_row.append(&img);
    }
    let brand_text = GtkBox::new(Orientation::Vertical, 1);
    let brand_title = Label::new(Some("Rivet Settings"));
    brand_title.set_halign(Align::Start);
    brand_title.add_css_class("sidebar-brand-title");
    let brand_sub = Label::new(Some("Full Shell & System Control"));
    brand_sub.set_halign(Align::Start);
    brand_sub.add_css_class("sidebar-brand-sub");
    brand_text.append(&brand_title);
    brand_text.append(&brand_sub);
    brand_row.append(&brand_text);
    sidebar.append(&brand_row);

    let status_lbl = Label::new(Some("Live sync active"));
    status_lbl.set_halign(Align::Start);
    status_lbl.add_css_class("status-pill");
    status_lbl.set_margin_bottom(8);
    sidebar.append(&status_lbl);

    let ctx = AppCtx {
        cfg: cfg.clone(),
        status: status_lbl.clone(),
        fonts: fonts.clone(),
    };

    let stack = Stack::new();
    stack.set_transition_type(StackTransitionType::Crossfade);
    stack.set_transition_duration(120);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    let pages: &[(&str, &str)] = &[
        ("appearance", "Appearance & Theme"),
        ("notch", "Dynamic Island (Notch)"),
        ("lock", "Lock Screen"),
        ("dock", "Dock & App Finder"),
        ("display", "Display & Wallpaper"),
        ("input", "Mouse, Touch & Gestures"),
        ("keyboard", "Keyboard"),
        ("audio", "Audio & Connectivity"),
        ("shortcuts", "Shortcuts & Gestures"),
        ("system", "General & System Info"),
    ];

    let nav_buttons: Rc<RefCell<Vec<(String, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let nav_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let nav_list = GtkBox::new(Orientation::Vertical, 3);
    for (i, (id, label)) in pages.iter().enumerate() {
        let btn = Button::builder().label(*label).build();
        btn.add_css_class("sidebar-nav-btn");
        if let Some(child) = btn.child().and_then(|c| c.downcast::<Label>().ok()) {
            child.set_halign(Align::Start);
            child.set_xalign(0.0);
        }
        if i == 0 {
            btn.add_css_class("active");
        }
        let stack_c = stack.clone();
        let id_owned = (*id).to_string();
        let nav_c = nav_buttons.clone();
        btn.connect_clicked(move |_| {
            stack_c.set_visible_child_name(&id_owned);
            for (k, b) in nav_c.borrow().iter() {
                if k == &id_owned {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
        });
        nav_buttons.borrow_mut().push(((*id).to_string(), btn.clone()));
        nav_list.append(&btn);
    }
    nav_scroll.set_child(Some(&nav_list));
    sidebar.append(&nav_scroll);

    // ── RIGHT CONTENT PAGES ───────────────────────────────────────────────
    stack.add_named(&wrap_page(build_appearance_page(&ctx, &hypr_state)), Some("appearance"));
    stack.add_named(&wrap_page(build_notch_page(&ctx)), Some("notch"));
    stack.add_named(&wrap_page(build_lock_page(&ctx)), Some("lock"));
    stack.add_named(&wrap_page(build_dock_page(&ctx)), Some("dock"));
    stack.add_named(&wrap_page(build_display_page(&ctx, &hypr_state)), Some("display"));
    stack.add_named(&wrap_page(build_input_page(&ctx, &hypr_state)), Some("input"));
    stack.add_named(&wrap_page(build_keyboard_page(&ctx, &hypr_state)), Some("keyboard"));
    stack.add_named(&wrap_page(build_audio_net_page(&ctx)), Some("audio"));
    stack.add_named(&wrap_page(build_shortcuts_page()), Some("shortcuts"));
    stack.add_named(&wrap_page(build_system_page(&ctx)), Some("system"));

    root.append(&sidebar);
    root.append(&stack);
    window.set_child(Some(&root));
    window.present();
}

fn wrap_page(content: GtkBox) -> ScrolledWindow {
    content.add_css_class("settings-content");
    ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&content)
        .build()
}

// ── PAGE 1: APPEARANCE & THEME ────────────────────────────────────────────
fn build_appearance_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Appearance & Theme",
        "Customize Rivet's global AMOLED palette, typography, fluid physics, and Hyprland window chrome.",
    );

    // Theme & Typography Card
    let c1 = card_box();
    let cur_accent = ctx.cfg.borrow().theme.accent_color.clone();
    let ctx_a = ctx.clone();
    c1.append(&color_row(
        "Global Accent Color",
        "Primary accent used across highlights, sliders, and active badges",
        &cur_accent,
        move |hex| {
            ctx_a.cfg.borrow_mut().theme.accent_color = hex;
            ctx_a.save_and_reload("Accent color updated");
        },
    ));
    c1.append(&row_sep());

    let cur_font = ctx.cfg.borrow().theme.font_family.clone();
    let ctx_f = ctx.clone();
    c1.append(&font_row(
        "Global UI Font",
        "Default font family across Rivet surfaces",
        &ctx.fonts,
        &cur_font,
        move |fam| {
            ctx_f.cfg.borrow_mut().theme.font_family = fam;
            ctx_f.save_and_reload("Global font updated");
        },
    ));
    c1.append(&row_sep());

    // Fluid Motion
    let mode_row = setting_row(
        "Fluid Motion",
        "Physics-driven edge welding and spring animations",
    );
    let mode_btns = GtkBox::new(Orientation::Horizontal, 6);
    let modes = [
        ("Full", AnimationMode::Full),
        ("Reduced", AnimationMode::Reduced),
        ("Off", AnimationMode::Off),
    ];
    let mode_widgets: Rc<RefCell<Vec<(AnimationMode, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let cur_mode = ctx.cfg.borrow().animation_mode;
    for (label, m) in modes {
        let b = Button::with_label(label);
        b.add_css_class("pill-btn");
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
            ctx_c.save_and_reload("Motion mode updated");
        });
        mode_widgets.borrow_mut().push((m, b.clone()));
        mode_btns.append(&b);
    }
    mode_row.append(&mode_btns);
    c1.append(&mode_row);
    c1.append(&row_sep());

    let cur_hc = ctx.cfg.borrow().high_contrast;
    let ctx_hc = ctx.clone();
    c1.append(&switch_row(
        "High-Contrast Hairlines",
        "Crisper 1px borders around AMOLED surfaces",
        cur_hc,
        move |v| {
            ctx_hc.cfg.borrow_mut().high_contrast = v;
            ctx_hc.save_and_reload("Contrast updated");
        },
    ));
    c1.append(&row_sep());

    let cur_r = ctx.cfg.borrow().theme.corner_radius;
    let ctx_r = ctx.clone();
    c1.append(&slider_row(
        "Panel Corner Radius",
        "Rounded corners for Rivet panels (px)",
        0.0,
        32.0,
        1.0,
        cur_r,
        "px",
        move |v| {
            ctx_r.cfg.borrow_mut().theme.corner_radius = v;
            ctx_r.save_and_reload("Corner radius updated");
        },
    ));
    c1.append(&row_sep());

    let cur_op = ctx.cfg.borrow().theme.panel_opacity * 100.0;
    let ctx_op = ctx.clone();
    c1.append(&slider_row(
        "Panel Opacity",
        "AMOLED surface opacity (50%–100%)",
        50.0,
        100.0,
        1.0,
        cur_op,
        "%",
        move |v| {
            ctx_op.cfg.borrow_mut().theme.panel_opacity = v / 100.0;
            ctx_op.save_and_reload("Panel opacity updated");
        },
    ));
    page.append(&section_title("RIVET SURFACE STYLE"));
    page.append(&c1);

    // Hyprland Window Chrome Card
    let c2 = card_box();
    let hs = hypr_st.borrow().clone();
    let ctx_g1 = ctx.clone();
    c2.append(&slider_row(
        "Window Gaps (Inner)",
        "Spacing between adjacent windows (Hyprland)",
        0.0,
        32.0,
        1.0,
        hs.gaps_in as f64,
        "px",
        move |v| {
            hypr::apply_gaps_in(v.round() as i32);
            ctx_g1.set_status("Inner gaps applied");
        },
    ));
    c2.append(&row_sep());

    let ctx_g2 = ctx.clone();
    c2.append(&slider_row(
        "Window Gaps (Outer)",
        "Spacing between windows and screen edge",
        0.0,
        48.0,
        1.0,
        hs.gaps_out as f64,
        "px",
        move |v| {
            hypr::apply_gaps_out(v.round() as i32);
            ctx_g2.set_status("Outer gaps applied");
        },
    ));
    c2.append(&row_sep());

    let ctx_rd = ctx.clone();
    c2.append(&slider_row(
        "Window Corner Rounding",
        "Hyprland window corner radius",
        0.0,
        32.0,
        1.0,
        hs.rounding as f64,
        "px",
        move |v| {
            hypr::apply_rounding(v.round() as i32);
            ctx_rd.set_status("Window rounding applied");
        },
    ));
    c2.append(&row_sep());

    let ctx_bl = ctx.clone();
    c2.append(&switch_row(
        "Compositor Blur",
        "Enable Hyprland background blur behind translucent windows",
        hs.blur_enabled,
        move |v| {
            hypr::apply_blur(v);
            ctx_bl.set_status("Blur toggled");
        },
    ));
    c2.append(&row_sep());

    let ctx_sh = ctx.clone();
    c2.append(&switch_row(
        "Window Drop Shadows",
        "Soft ambient shadows around floating windows",
        hs.shadow_enabled,
        move |v| {
            hypr::apply_shadows(v);
            ctx_sh.set_status("Shadows toggled");
        },
    ));
    c2.append(&row_sep());

    let ctx_an = ctx.clone();
    c2.append(&switch_row(
        "Hyprland Window Animations",
        "Smooth pop-in, slide, and spring window animations",
        hs.animations_enabled,
        move |v| {
            hypr::apply_hypr_animations(v);
            ctx_an.set_status("Hyprland animations toggled");
        },
    ));
    page.append(&section_title("HYPRLAND WINDOW CHROME"));
    page.append(&c2);
    page
}

// ── PAGE 2: DYNAMIC ISLAND (NOTCH) ────────────────────────────────────────
fn build_notch_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Dynamic Island (Notch)",
        "Customize every font, clock style, clock color, audio visualizer, and notification behavior in the top notch.",
    );

    let c1 = card_box();
    let cur_nfont = ctx.cfg.borrow().notch.font_family.clone();
    let ctx_nf = ctx.clone();
    c1.append(&font_row(
        "Notch UI Font",
        "Font used for notifications, media titles, OSDs, and Hub labels",
        &ctx.fonts,
        &cur_nfont,
        move |fam| {
            ctx_nf.cfg.borrow_mut().notch.font_family = fam;
            ctx_nf.save_and_reload("Notch font updated");
        },
    ));
    c1.append(&row_sep());

    let cur_cfont = ctx.cfg.borrow().notch.clock_font_family.clone();
    let ctx_cf = ctx.clone();
    c1.append(&font_row(
        "Notch Clock Font",
        "Dedicated typeface for the idle notch clock",
        &ctx.fonts,
        &cur_cfont,
        move |fam| {
            ctx_cf.cfg.borrow_mut().notch.clock_font_family = fam;
            ctx_cf.save_and_reload("Notch clock font updated");
        },
    ));
    c1.append(&row_sep());

    // Clock Style buttons
    let style_row = setting_row(
        "Idle Notch Clock Style",
        "Choose the visual typography layout of the notch clock",
    );
    let style_box = GtkBox::new(Orientation::Horizontal, 6);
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
        b.add_css_class("pill-btn");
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
            ctx_s.save_and_reload("Notch clock style updated");
        });
        style_btns.borrow_mut().push((st, b.clone()));
        style_box.append(&b);
    }
    style_row.append(&style_box);
    c1.append(&style_row);
    c1.append(&row_sep());

    let cur_cc = ctx.cfg.borrow().notch.clock_color.clone();
    let ctx_cc = ctx.clone();
    c1.append(&color_row(
        "Notch Clock Color",
        "Primary color for the idle & expanded notch clock digits",
        &cur_cc,
        move |hex| {
            ctx_cc.cfg.borrow_mut().notch.clock_color = hex;
            ctx_cc.save_and_reload("Notch clock color updated");
        },
    ));
    c1.append(&row_sep());

    let cur_cs = ctx.cfg.borrow().notch.clock_size_scale * 100.0;
    let ctx_cs = ctx.clone();
    c1.append(&slider_row(
        "Notch Clock Size Scale",
        "Scale the idle notch clock typography (75%–140%)",
        75.0,
        140.0,
        5.0,
        cur_cs,
        "%",
        move |v| {
            ctx_cs.cfg.borrow_mut().notch.clock_size_scale = v / 100.0;
            ctx_cs.save_and_reload("Clock scale updated");
        },
    ));
    page.append(&section_title("TYPOGRAPHY & CLOCK"));
    page.append(&c1);

    // Visualizer & Notifications Card
    let c2 = card_box();
    let cur_vc = ctx.cfg.borrow().notch.visualizer_color.clone();
    let ctx_vc = ctx.clone();
    c2.append(&color_row(
        "Audio Visualizer Color",
        "Color of the 5-band live music visualizer bars",
        &cur_vc,
        move |hex| {
            ctx_vc.cfg.borrow_mut().notch.visualizer_color = hex;
            ctx_vc.save_and_reload("Visualizer color updated");
        },
    ));
    c2.append(&row_sep());

    let cur_vs = ctx.cfg.borrow().notch.visualizer_sensitivity * 100.0;
    let ctx_vs = ctx.clone();
    c2.append(&slider_row(
        "Visualizer Sensitivity",
        "Responsiveness of the 5-band audio bars (40%–250%)",
        40.0,
        250.0,
        5.0,
        cur_vs,
        "%",
        move |v| {
            ctx_vs.cfg.borrow_mut().notch.visualizer_sensitivity = v / 100.0;
            ctx_vs.save_and_reload("Visualizer sensitivity updated");
        },
    ));
    c2.append(&row_sep());

    let cur_dt = ctx.cfg.borrow().notch.notification_dot_timeout_secs as f64;
    let ctx_dt = ctx.clone();
    c2.append(&slider_row(
        "Notification Dot Timeout",
        "Auto-clear collected notification dots after this duration",
        5.0,
        300.0,
        5.0,
        cur_dt,
        "s",
        move |v| {
            ctx_dt.cfg.borrow_mut().notch.notification_dot_timeout_secs = v.round() as u64;
            ctx_dt.save_and_reload("Notification timeout updated");
        },
    ));
    c2.append(&row_sep());

    let cur_res = ctx.cfg.borrow().notch.show_system_resources;
    let ctx_res = ctx.clone();
    c2.append(&switch_row(
        "Show System Resources in Hub",
        "Display live CPU, RAM, and temperature telemetry in expanded idle notch",
        cur_res,
        move |v| {
            ctx_res.cfg.borrow_mut().notch.show_system_resources = v;
            ctx_res.save_and_reload("Hub telemetry updated");
        },
    ));
    c2.append(&row_sep());

    let cur_conn = ctx.cfg.borrow().notch.show_connectivity_icons;
    let ctx_conn = ctx.clone();
    c2.append(&switch_row(
        "Show Wi-Fi & Bluetooth Indicators",
        "Display live connectivity status badges in the notch",
        cur_conn,
        move |v| {
            ctx_conn.cfg.borrow_mut().notch.show_connectivity_icons = v;
            ctx_conn.save_and_reload("Connectivity indicators updated");
        },
    ));
    c2.append(&row_sep());

    let cur_lyr = ctx.cfg.borrow().notch.show_lyrics_on_hover;
    let ctx_lyr = ctx.clone();
    c2.append(&switch_row(
        "Show Synced Lyrics on Hover",
        "Reveal live LRCLIB lyrics when hovering the music notch",
        cur_lyr,
        move |v| {
            ctx_lyr.cfg.borrow_mut().notch.show_lyrics_on_hover = v;
            ctx_lyr.save_and_reload("Notch lyrics setting updated");
        },
    ));
    page.append(&section_title("VISUALIZER, HUB & NOTIFICATIONS"));
    page.append(&c2);
    page
}

// ── PAGE 3: LOCK SCREEN ───────────────────────────────────────────────────
fn build_lock_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Lock Screen",
        "Customize lock screen fonts, giant clock size & color, wallpaper scrim, greeting, media player, and identity pill.",
    );

    let c1 = card_box();
    let cur_lf = ctx.cfg.borrow().lock_screen.font_family.clone();
    let ctx_lf = ctx.clone();
    c1.append(&font_row(
        "Lock Screen UI Font",
        "Font for date, greeting, lyrics, and account pill",
        &ctx.fonts,
        &cur_lf,
        move |fam| {
            ctx_lf.cfg.borrow_mut().lock_screen.font_family = fam;
            ctx_lf.save_and_reload("Lock Screen UI font updated");
        },
    ));
    c1.append(&row_sep());

    let cur_lcf = ctx.cfg.borrow().lock_screen.clock_font_family.clone();
    let ctx_lcf = ctx.clone();
    c1.append(&font_row(
        "Lock Screen Clock Font",
        "Display typeface for the monumental lock screen clock",
        &ctx.fonts,
        &cur_lcf,
        move |fam| {
            ctx_lcf.cfg.borrow_mut().lock_screen.clock_font_family = fam;
            ctx_lcf.save_and_reload("Lock clock font updated");
        },
    ));
    c1.append(&row_sep());

    let cur_sz = ctx.cfg.borrow().lock_screen.clock_size;
    let ctx_sz = ctx.clone();
    c1.append(&slider_row(
        "Lock Clock Font Size",
        "Monumental clock height in points (64–150 pt)",
        64.0,
        150.0,
        2.0,
        cur_sz,
        "pt",
        move |v| {
            ctx_sz.cfg.borrow_mut().lock_screen.clock_size = v;
            ctx_sz.save_and_reload("Lock clock size updated");
        },
    ));
    c1.append(&row_sep());

    let cur_cc = ctx.cfg.borrow().lock_screen.clock_color.clone();
    let ctx_cc = ctx.clone();
    c1.append(&color_row(
        "Lock Clock Color",
        "Color of the giant lock screen time digits",
        &cur_cc,
        move |hex| {
            ctx_cc.cfg.borrow_mut().lock_screen.clock_color = hex;
            ctx_cc.save_and_reload("Lock clock color updated");
        },
    ));
    c1.append(&row_sep());

    let cur_dc = ctx.cfg.borrow().lock_screen.date_color.clone();
    let ctx_dc = ctx.clone();
    c1.append(&color_row(
        "Date & Greeting Color",
        "Color of the date line and custom lock screen greeting",
        &cur_dc,
        move |hex| {
            ctx_dc.cfg.borrow_mut().lock_screen.date_color = hex;
            ctx_dc.save_and_reload("Lock date color updated");
        },
    ));
    c1.append(&row_sep());

    let cur_ac = ctx.cfg.borrow().lock_screen.accent_color.clone();
    let ctx_ac = ctx.clone();
    c1.append(&color_row(
        "Capsule & Ring Accent",
        "Accent color for password capsule verifying pulse and avatar ring",
        &cur_ac,
        move |hex| {
            ctx_ac.cfg.borrow_mut().lock_screen.accent_color = hex;
            ctx_ac.save_and_reload("Lock accent color updated");
        },
    ));
    page.append(&section_title("LOCK SCREEN TYPOGRAPHY & COLORS"));
    page.append(&c1);

    // Elements & Scrim Card
    let c2 = card_box();
    let cur_scrim = ctx.cfg.borrow().lock_screen.scrim_opacity * 100.0;
    let ctx_sc = ctx.clone();
    c2.append(&slider_row(
        "Wallpaper Dim Scrim",
        "Darkening gradient over your wallpaper for readability",
        0.0,
        85.0,
        1.0,
        cur_scrim,
        "%",
        move |v| {
            ctx_sc.cfg.borrow_mut().lock_screen.scrim_opacity = v / 100.0;
            ctx_sc.save_and_reload("Lock scrim opacity updated");
        },
    ));
    c2.append(&row_sep());

    // Custom Greeting Entry
    let greet_row = setting_row(
        "Custom Greeting",
        "Optional personal message shown beneath the date (leave blank to hide)",
    );
    let greet_entry = Entry::new();
    greet_entry.add_css_class("text-entry");
    greet_entry.set_placeholder_text(Some("e.g. Stay focused."));
    greet_entry.set_text(&ctx.cfg.borrow().lock_screen.greeting);
    let ctx_gr = ctx.clone();
    greet_entry.connect_changed(move |e| {
        ctx_gr.cfg.borrow_mut().lock_screen.greeting = e.text().to_string();
        ctx_gr.save_and_reload("Lock greeting updated");
    });
    greet_row.append(&greet_entry);
    c2.append(&greet_row);
    c2.append(&row_sep());

    let cur_mp = ctx.cfg.borrow().lock_screen.show_media_player;
    let ctx_mp = ctx.clone();
    c2.append(&switch_row(
        "Show Media Player Card",
        "Display album artwork and playback controls while music plays",
        cur_mp,
        move |v| {
            ctx_mp.cfg.borrow_mut().lock_screen.show_media_player = v;
            ctx_mp.save_and_reload("Lock media player updated");
        },
    ));
    c2.append(&row_sep());

    let cur_ly = ctx.cfg.borrow().lock_screen.show_lyrics;
    let ctx_ly = ctx.clone();
    c2.append(&switch_row(
        "Show Live Synced Lyrics",
        "Display synchronized lyrics on the lock screen",
        cur_ly,
        move |v| {
            ctx_ly.cfg.borrow_mut().lock_screen.show_lyrics = v;
            ctx_ly.save_and_reload("Lock lyrics updated");
        },
    ));
    c2.append(&row_sep());

    let cur_ap = ctx.cfg.borrow().lock_screen.show_account_pill;
    let ctx_ap = ctx.clone();
    c2.append(&switch_row(
        "Show Account Avatar Pill",
        "Display ~/.face avatar, display name, and user@host pill",
        cur_ap,
        move |v| {
            ctx_ap.cfg.borrow_mut().lock_screen.show_account_pill = v;
            ctx_ap.save_and_reload("Lock account pill updated");
        },
    ));
    c2.append(&row_sep());

    let cur_bm = ctx.cfg.borrow().lock_screen.show_brand_mark;
    let ctx_bm = ctx.clone();
    c2.append(&switch_row(
        "Show Rivet Brand Mark",
        "Subtle top-left Rivet emblem on the lock screen",
        cur_bm,
        move |v| {
            ctx_bm.cfg.borrow_mut().lock_screen.show_brand_mark = v;
            ctx_bm.save_and_reload("Lock brand mark updated");
        },
    ));
    c2.append(&row_sep());

    let preview_row = setting_row(
        "Test Lock Screen Now",
        "Lock your session immediately to preview your new fonts and colors",
    );
    let preview_btn = Button::with_label("Lock & Preview");
    preview_btn.add_css_class("pill-btn");
    preview_btn.add_css_class("active");
    preview_btn.connect_clicked(|_| run_rivetctl(&["lock"]));
    preview_row.append(&preview_btn);
    c2.append(&preview_row);

    page.append(&section_title("COMPONENTS & PREVIEW"));
    page.append(&c2);
    page
}

// ── PAGE 4: DOCK & APP FINDER ─────────────────────────────────────────────
fn build_dock_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Dock & App Finder",
        "Tune edge-dwell responsiveness, dock icon sizing, and the spatial OLED Application Finder.",
    );

    let c1 = card_box();
    let cur_dwell = ctx.cfg.borrow().edge_dwell_ms as f64;
    let ctx_dw = ctx.clone();
    c1.append(&slider_row(
        "Edge Dwell Trigger Delay",
        "Hover time at screen edge before revealing Dock or Panels",
        40.0,
        400.0,
        10.0,
        cur_dwell,
        "ms",
        move |v| {
            ctx_dw.cfg.borrow_mut().edge_dwell_ms = v.round() as u32;
            ctx_dw.save_and_reload("Edge dwell updated");
        },
    ));
    c1.append(&row_sep());

    let cur_di = ctx.cfg.borrow().dock.icon_size;
    let ctx_di = ctx.clone();
    c1.append(&slider_row(
        "Dock Icon Size",
        "Base size of application icons in the bottom dock",
        32.0,
        64.0,
        2.0,
        cur_di,
        "px",
        move |v| {
            ctx_di.cfg.borrow_mut().dock.icon_size = v;
            ctx_di.save_and_reload("Dock icon size updated");
        },
    ));
    c1.append(&row_sep());

    let cur_ds = ctx.cfg.borrow().dock.active_scale * 100.0;
    let ctx_ds = ctx.clone();
    c1.append(&slider_row(
        "Active App Magnification",
        "Scale factor for the focused center app in the dock",
        100.0,
        145.0,
        2.0,
        cur_ds,
        "%",
        move |v| {
            ctx_ds.cfg.borrow_mut().dock.active_scale = v / 100.0;
            ctx_ds.save_and_reload("Active magnification updated");
        },
    ));
    c1.append(&row_sep());

    let cur_ah = ctx.cfg.borrow().dock.auto_hide;
    let ctx_ah = ctx.clone();
    c1.append(&switch_row(
        "Auto-Hide Dock",
        "Hide the dock automatically until bottom-center edge hover",
        cur_ah,
        move |v| {
            ctx_ah.cfg.borrow_mut().dock.auto_hide = v;
            ctx_ah.save_and_reload("Dock auto-hide updated");
        },
    ));
    c1.append(&row_sep());

    let cur_rd = ctx.cfg.borrow().dock.show_running_dots;
    let ctx_rd = ctx.clone();
    c1.append(&switch_row(
        "Running Window Indicators",
        "Show colored dots below active and running applications",
        cur_rd,
        move |v| {
            ctx_rd.cfg.borrow_mut().dock.show_running_dots = v;
            ctx_rd.save_and_reload("Running dots updated");
        },
    ));
    page.append(&section_title("CONTEXT-AWARE DOCK"));
    page.append(&c1);

    let c2 = card_box();
    let cur_af = ctx.cfg.borrow().app_finder.font_family.clone();
    let ctx_af = ctx.clone();
    c2.append(&font_row(
        "App Finder Font",
        "Font used inside the bottom-left Application Finder",
        &ctx.fonts,
        &cur_af,
        move |fam| {
            ctx_af.cfg.borrow_mut().app_finder.font_family = fam;
            ctx_af.save_and_reload("App Finder font updated");
        },
    ));
    c2.append(&row_sep());

    let cur_cols = ctx.cfg.borrow().app_finder.columns as f64;
    let ctx_cols = ctx.clone();
    c2.append(&slider_row(
        "App Finder Grid Columns",
        "Number of icon columns in the visual grid (3–6)",
        3.0,
        6.0,
        1.0,
        cur_cols,
        " cols",
        move |v| {
            ctx_cols.cfg.borrow_mut().app_finder.columns = v.round() as u32;
            ctx_cols.save_and_reload("App Finder columns updated");
        },
    ));
    c2.append(&row_sep());

    let cur_ag = ctx.cfg.borrow().app_finder.accent_glow;
    let ctx_ag = ctx.clone();
    c2.append(&switch_row(
        "Per-App Accent Highlight",
        "Tint selected tiles with each app icon's dominant color",
        cur_ag,
        move |v| {
            ctx_ag.cfg.borrow_mut().app_finder.accent_glow = v;
            ctx_ag.save_and_reload("App accent glow updated");
        },
    ));
    page.append(&section_title("APPLICATION FINDER"));
    page.append(&c2);
    page
}

// ── PAGE 5: DISPLAY & WALLPAPER ───────────────────────────────────────────
fn build_display_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Display & Wallpaper",
        "Configure live monitor resolution, scaling, brightness, Night Light color temperature, and wallpapers.",
    );

    let hs = hypr_st.borrow().clone();
    let c1 = card_box();

    // Resolution & Refresh Rate dropdown
    let mode_row = setting_row(
        &format!("Resolution & Refresh ({})", hs.monitor_output),
        "Applies live via Hyprland and persists to hyprland.lua",
    );
    let mode_refs: Vec<&str> = hs.available_modes.iter().map(String::as_str).collect();
    let mode_list = StringList::new(&mode_refs);
    let mode_dd = DropDown::new(Some(mode_list), gtk::Expression::NONE);
    if let Some(pos) = hs.available_modes.iter().position(|m| m == &hs.monitor_mode) {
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
            ctx_m.set_status(&format!("Display mode set to {mode}"));
        }
    });
    mode_row.append(&mode_dd);
    c1.append(&mode_row);
    c1.append(&row_sep());

    // Scale selector
    let scale_row = setting_row(
        "Display Scale",
        "UI scaling factor for your monitor (1.00 = 100%)",
    );
    let scale_box = GtkBox::new(Orientation::Horizontal, 6);
    let scales = [1.0, 1.25, 1.5, 1.75, 2.0];
    let scale_btns: Rc<RefCell<Vec<(f64, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for sc in scales {
        let b = Button::with_label(&format!("{:.0}%", sc * 100.0));
        b.add_css_class("pill-btn");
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
            ctx_s.set_status(&format!("Display scale set to {:.0}%", sc * 100.0));
        });
        scale_btns.borrow_mut().push((sc, b.clone()));
        scale_box.append(&b);
    }
    scale_row.append(&scale_box);
    c1.append(&scale_row);
    c1.append(&row_sep());

    // Brightness slider
    let br = hypr::get_brightness_pct();
    let ctx_br = ctx.clone();
    c1.append(&slider_row(
        "Display Brightness",
        "Live backlight brightness via brightnessctl",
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
    page.append(&section_title("MONITOR & BRIGHTNESS"));
    page.append(&c1);

    // Night Light & Wallpaper Card
    let c2 = card_box();
    let nl_kelvin = Rc::new(RefCell::new(4200u32));
    let nl_on = Rc::new(RefCell::new(false));
    let nl_k1 = nl_kelvin.clone();
    let nl_o1 = nl_on.clone();
    let ctx_nl1 = ctx.clone();
    c2.append(&switch_row(
        "Night Light (Warm Color Filter)",
        "Reduce blue light at night using hyprsunset",
        false,
        move |v| {
            *nl_o1.borrow_mut() = v;
            hypr::set_night_light(v, *nl_k1.borrow());
            ctx_nl1.set_status(if v {
                "Night Light enabled"
            } else {
                "Night Light disabled"
            });
        },
    ));
    c2.append(&row_sep());

    let nl_k2 = nl_kelvin.clone();
    let nl_o2 = nl_on.clone();
    let ctx_nl2 = ctx.clone();
    c2.append(&slider_row(
        "Night Light Color Temperature",
        "Warmer amber (2200K) to crisp daylight (6000K)",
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
    c2.append(&row_sep());

    let wp_row = setting_row(
        "Wallpaper & Color Sync",
        "Open the Notch Wallpaper Switcher or right-click any image in Dolphin/Nautilus",
    );
    let wp_btn = Button::with_label("Open Wallpaper Switcher");
    wp_btn.add_css_class("pill-btn");
    wp_btn.add_css_class("active");
    wp_btn.connect_clicked(|_| run_rivetctl(&["toggle", "wallpaper"]));
    wp_row.append(&wp_btn);
    c2.append(&wp_row);

    page.append(&section_title("NIGHT LIGHT & WALLPAPER"));
    page.append(&c2);
    page
}

// ── PAGE 6: MOUSE, TOUCHPAD & GESTURES ────────────────────────────────────
fn build_input_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Mouse, Touchpad & Gestures",
        "Fine-tune pointer speed, touchpad feel, touchscreen ripples, and multi-finger gestures.",
    );

    let hs = hypr_st.borrow().clone();
    let c1 = card_box();
    let ctx_ms = ctx.clone();
    c1.append(&slider_row(
        "Pointer Sensitivity",
        "Mouse & touchpad speed (-1.0 slow to +1.0 fast)",
        -1.0,
        1.0,
        0.05,
        hs.sensitivity,
        "",
        move |v| {
            hypr::apply_mouse_sensitivity(v);
            ctx_ms.set_status(&format!("Sensitivity {v:+.2}"));
        },
    ));
    c1.append(&row_sep());

    let fm_row = setting_row(
        "Window Focus Policy",
        "Click-to-focus keeps stacked floating windows rock solid",
    );
    let fm_box = GtkBox::new(Orientation::Horizontal, 6);
    let b_click = Button::with_label("Click to Focus");
    let b_hover = Button::with_label("Follow Hover");
    b_click.add_css_class("pill-btn");
    b_hover.add_css_class("pill-btn");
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
        ctx_fm1.set_status("Focus: Click to Focus");
    });
    let bc2 = b_click.clone();
    let bh2 = b_hover.clone();
    let ctx_fm2 = ctx.clone();
    b_hover.connect_clicked(move |_| {
        hypr::apply_follow_mouse(1);
        bh2.add_css_class("active");
        bc2.remove_css_class("active");
        ctx_fm2.set_status("Focus: Follow Hover");
    });
    fm_box.append(&b_click);
    fm_box.append(&b_hover);
    fm_row.append(&fm_box);
    c1.append(&fm_row);
    c1.append(&row_sep());

    let ctx_ns = ctx.clone();
    c1.append(&switch_row(
        "Touchpad Natural Scroll",
        "Scroll content in the direction your fingers move",
        hs.natural_scroll,
        move |v| {
            hypr::apply_natural_scroll(v);
            ctx_ns.set_status("Natural scroll updated");
        },
    ));
    c1.append(&row_sep());

    let ctx_tc = ctx.clone();
    c1.append(&switch_row(
        "Tap-to-Click",
        "Single tap on the trackpad acts as a left click",
        hs.tap_to_click,
        move |v| {
            hypr::apply_tap_to_click(v);
            ctx_tc.set_status("Tap-to-click updated");
        },
    ));
    page.append(&section_title("MOUSE & TOUCHPAD"));
    page.append(&c1);

    // Touchscreen & Gestures Card
    let c2 = card_box();
    let cur_tr = ctx.cfg.borrow().input.touch_ripple_enabled;
    let ctx_tr = ctx.clone();
    c2.append(&switch_row(
        "Touchscreen Ripple Feedback",
        "Show an expanding click-through ripple where you touch the screen",
        cur_tr,
        move |v| {
            ctx_tr.cfg.borrow_mut().input.touch_ripple_enabled = v;
            ctx_tr.save_and_reload("Touch ripple updated");
        },
    ));
    c2.append(&row_sep());

    let cur_trc = ctx.cfg.borrow().input.touch_ripple_color.clone();
    let ctx_trc = ctx.clone();
    c2.append(&color_row(
        "Touch Ripple Color",
        "Ring color of the touchscreen contact ripple",
        &cur_trc,
        move |hex| {
            ctx_trc.cfg.borrow_mut().input.touch_ripple_color = hex;
            ctx_trc.save_and_reload("Touch ripple color updated");
        },
    ));
    c2.append(&row_sep());

    let cur_ge = ctx.cfg.borrow().input.gestures_enabled;
    let ctx_ge = ctx.clone();
    c2.append(&switch_row(
        "Multi-Finger Trackpad & Touch Gestures",
        "Enable 3-finger overview/workspaces and 4-finger app finder/controls",
        cur_ge,
        move |v| {
            ctx_ge.cfg.borrow_mut().input.gestures_enabled = v;
            ctx_ge.save_and_reload("Gestures setting updated");
        },
    ));
    c2.append(&row_sep());

    let cur_2b = ctx.cfg.borrow().input.two_finger_back;
    let ctx_2b = ctx.clone();
    c2.append(&switch_row(
        "2-Finger Swipe Right → Go Back",
        "Swipe right with two fingers to navigate back in browsers & file managers",
        cur_2b,
        move |v| {
            ctx_2b.cfg.borrow_mut().input.two_finger_back = v;
            ctx_2b.save_and_reload("2-finger back gesture updated");
        },
    ));
    page.append(&section_title("TOUCHSCREEN & GESTURES"));
    page.append(&c2);
    page
}

// ── PAGE 7: KEYBOARD ──────────────────────────────────────────────────────
fn build_keyboard_page(ctx: &AppCtx, hypr_st: &Rc<RefCell<hypr::HyprState>>) -> GtkBox {
    let page = page_shell(
        "Keyboard",
        "Configure keyboard layout, Caps Lock remapping, and key repeat speed (persists to hyprland.lua).",
    );

    let hs = hypr_st.borrow().clone();
    let c1 = card_box();

    let layouts = ["us", "gb", "de", "fr", "es", "it", "pt", "pk", "in", "jp", "ru"];
    let lay_row = setting_row("Keyboard Layout", "Active XKB layout applied live to Hyprland");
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
            ctx_l.set_status(&format!("Keyboard layout: {lay}"));
        }
    });
    lay_row.append(&lay_dd);
    c1.append(&lay_row);
    c1.append(&row_sep());

    // Caps Lock Remap
    let caps_row = setting_row(
        "Caps Lock Behavior",
        "Remap Caps Lock for faster coding or terminal ergonomics",
    );
    let caps_box = GtkBox::new(Orientation::Horizontal, 6);
    let caps_opts = [
        ("Default", ""),
        ("Ctrl", "ctrl:nocaps"),
        ("Escape", "caps:escape"),
        ("Swap Esc", "caps:swapescape"),
    ];
    let caps_btns: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, opt) in caps_opts {
        let b = Button::with_label(label);
        b.add_css_class("pill-btn");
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
        caps_box.append(&b);
    }
    caps_row.append(&caps_box);
    c1.append(&caps_row);
    c1.append(&row_sep());

    let rate = Rc::new(RefCell::new(35i32));
    let delay = Rc::new(RefCell::new(300i32));
    let r1 = rate.clone();
    let d1 = delay.clone();
    let ctx_kr = ctx.clone();
    c1.append(&slider_row(
        "Key Repeat Rate",
        "Characters repeated per second when holding a key",
        15.0,
        65.0,
        5.0,
        35.0,
        "/s",
        move |v| {
            *r1.borrow_mut() = v.round() as i32;
            hypr::apply_kb_repeat(*r1.borrow(), *d1.borrow());
            ctx_kr.set_status("Repeat rate updated");
        },
    ));
    c1.append(&row_sep());

    let r2 = rate.clone();
    let d2 = delay.clone();
    let ctx_kd = ctx.clone();
    c1.append(&slider_row(
        "Key Repeat Delay",
        "Milliseconds before a held key starts repeating",
        150.0,
        800.0,
        25.0,
        300.0,
        "ms",
        move |v| {
            *d2.borrow_mut() = v.round() as i32;
            hypr::apply_kb_repeat(*r2.borrow(), *d2.borrow());
            ctx_kd.set_status("Repeat delay updated");
        },
    ));
    page.append(&section_title("LAYOUT & TYPING"));
    page.append(&c1);
    page
}

// ── PAGE 8: AUDIO & CONNECTIVITY ──────────────────────────────────────────
fn build_audio_net_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "Audio & Connectivity",
        "Live PipeWire volume, microphone gain, Wi-Fi, Bluetooth, and CPU power profile controls.",
    );

    let c1 = card_box();
    let (spk_vol, _) = hypr::get_wpctl_volume("@DEFAULT_AUDIO_SINK@");
    let ctx_v = ctx.clone();
    c1.append(&slider_row(
        "Output Volume (Speakers / Headphones)",
        "Master PipeWire audio sink volume (0%–150%)",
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
    c1.append(&row_sep());

    let (mic_vol, _) = hypr::get_wpctl_volume("@DEFAULT_AUDIO_SOURCE@");
    let ctx_mv = ctx.clone();
    c1.append(&slider_row(
        "Input Volume (Microphone)",
        "Default PipeWire microphone gain",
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
    c1.append(&row_sep());

    let mute_row = setting_row("Quick Mute Controls", "Toggle output or microphone mute");
    let mute_box = GtkBox::new(Orientation::Horizontal, 6);
    let b_ms = Button::with_label("Toggle Speaker Mute");
    b_ms.add_css_class("pill-btn");
    b_ms.connect_clicked(|_| hypr::toggle_wpctl_mute("@DEFAULT_AUDIO_SINK@"));
    let b_mm = Button::with_label("Toggle Mic Mute");
    b_mm.add_css_class("pill-btn");
    b_mm.connect_clicked(|_| hypr::toggle_wpctl_mute("@DEFAULT_AUDIO_SOURCE@"));
    mute_box.append(&b_ms);
    mute_box.append(&b_mm);
    mute_row.append(&mute_box);
    c1.append(&mute_row);
    page.append(&section_title("PIPEWIRE AUDIO"));
    page.append(&c1);

    // Network, Bluetooth & Power Profile Card
    let c2 = card_box();
    let ctx_wf = ctx.clone();
    c2.append(&switch_row(
        "Wi-Fi Radio",
        "Enable or disable wireless networking (NetworkManager)",
        hypr::get_wifi_enabled(),
        move |v| {
            hypr::set_wifi_enabled(v);
            ctx_wf.set_status(if v { "Wi-Fi enabled" } else { "Wi-Fi disabled" });
        },
    ));
    c2.append(&row_sep());

    let ctx_bt = ctx.clone();
    c2.append(&switch_row(
        "Bluetooth Radio",
        "Power Bluetooth adapter on or off (BlueZ)",
        hypr::get_bluetooth_enabled(),
        move |v| {
            hypr::set_bluetooth_enabled(v);
            ctx_bt.set_status(if v {
                "Bluetooth enabled"
            } else {
                "Bluetooth disabled"
            });
        },
    ));
    c2.append(&row_sep());

    let pp_row = setting_row(
        "Power Profile",
        "Balance battery life and CPU performance",
    );
    let pp_box = GtkBox::new(Orientation::Horizontal, 6);
    let cur_pp = hypr::get_power_profile();
    let pp_btns: Rc<RefCell<Vec<(&'static str, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (label, id) in [
        ("Power Saver", "power-saver"),
        ("Balanced", "balanced"),
        ("Performance", "performance"),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("pill-btn");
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
            ctx_p.set_status(&format!("Power profile: {label}"));
        });
        pp_btns.borrow_mut().push((id, b.clone()));
        pp_box.append(&b);
    }
    pp_row.append(&pp_box);
    c2.append(&pp_row);

    page.append(&section_title("WIRELESS & POWER"));
    page.append(&c2);
    page
}

// ── PAGE 9: SHORTCUTS & GESTURES ──────────────────────────────────────────
fn build_shortcuts_page() -> GtkBox {
    let page = page_shell(
        "Shortcuts & Gestures",
        "Every Rivet desktop keybinding, window management hotkey, and trackpad/touch gesture.",
    );

    let c1 = card_box();
    let items = [
        ("Super (tap)", "Toggle Spatial Application Finder"),
        ("Super + Tab", "Toggle Workspace Overview & Minimized Row"),
        ("Super + Alt + W", "Toggle Notch Wallpaper Switcher"),
        ("Super + Alt + C", "Toggle System Controls"),
        ("Super + L", "Lock Screen (ext-session-lock-v1)"),
        ("Super + H / Super + Alt + M", "Minimize Active Window"),
        ("Super + F / Super + Shift + F", "Maximize / Fullscreen Window"),
        ("Super + Alt + G", "Toggle Stacked Window Group"),
        ("Alt + Tab", "Cycle & Raise Windows on Active Workspace"),
        ("2-Finger Swipe Right", "Go Back (Browser / File Manager)"),
        ("3-Finger Swipe Up / Down", "Open Workspace Overview / Minimize"),
        ("3-Finger Swipe Left / Right", "Switch Workspace Prev / Next"),
        ("4-Finger Swipe Up / Down", "Toggle App Finder / System Controls"),
    ];
    for (i, (k, desc)) in items.iter().enumerate() {
        let r = setting_row(desc, "");
        let badge = Label::new(Some(k));
        badge.add_css_class("kbd-badge");
        r.append(&badge);
        c1.append(&r);
        if i + 1 < items.len() {
            c1.append(&row_sep());
        }
    }
    page.append(&c1);
    page
}

// ── PAGE 10: GENERAL & SYSTEM INFO ────────────────────────────────────────
fn build_system_page(ctx: &AppCtx) -> GtkBox {
    let page = page_shell(
        "General & System Info",
        "Hardware overview, Rivet daemon health, quick surface triggers, and configuration reset.",
    );

    let info = hypr::read_system_info();
    let c1 = card_box();
    let rows = [
        ("Device Hostname", info.hostname),
        ("Operating System", info.os_name),
        ("Linux Kernel", info.kernel),
        ("Processor", info.cpu),
        ("Memory Usage", info.memory),
        ("System Uptime", info.uptime),
        ("Desktop Shell", "Rivet AMOLED Shell v0.1.0 (Hyprland)".to_string()),
    ];
    for (i, (k, v)) in rows.iter().enumerate() {
        let r = setting_row(k, "");
        let val = Label::new(Some(v));
        val.add_css_class("row-desc");
        r.append(&val);
        c1.append(&r);
        if i + 1 < rows.len() {
            c1.append(&row_sep());
        }
    }
    page.append(&section_title("ABOUT THIS PC"));
    page.append(&c1);

    let c2 = card_box();
    let actions = setting_row(
        "Rivet Shell Actions",
        "Reload live configuration or jump straight into any Rivet surface",
    );
    let act_box = GtkBox::new(Orientation::Horizontal, 6);
    for (label, args) in [
        ("Reload Shell", vec!["reload"]),
        ("Overview", vec!["toggle", "overview"]),
        ("Controls", vec!["toggle", "controls"]),
        ("Wallpapers", vec!["toggle", "wallpaper"]),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("pill-btn");
        let ctx_a = ctx.clone();
        b.connect_clicked(move |_| {
            run_rivetctl(&args);
            ctx_a.set_status(&format!("Triggered {label}"));
        });
        act_box.append(&b);
    }
    actions.append(&act_box);
    c2.append(&actions);
    c2.append(&row_sep());

    let reset_row = setting_row(
        "Reset All Rivet Customizations",
        "Restore default AMOLED fonts, colors, sizes, and notch settings",
    );
    let reset_btn = Button::with_label("Reset to Defaults");
    reset_btn.add_css_class("pill-btn");
    reset_btn.add_css_class("danger");
    let ctx_r = ctx.clone();
    reset_btn.connect_clicked(move |_| {
        *ctx_r.cfg.borrow_mut() = RivetConfig::default();
        ctx_r.save_and_reload("Restored defaults (reopen Settings to refresh sliders)");
    });
    reset_row.append(&reset_btn);
    c2.append(&reset_row);

    page.append(&section_title("MAINTENANCE"));
    page.append(&c2);
    page
}

// ── REUSABLE SETTING ROW BUILDERS ─────────────────────────────────────────
fn page_shell(title: &str, subtitle: &str) -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 10);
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

fn card_box() -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 8);
    b.add_css_class("settings-card");
    b
}

fn row_sep() -> Separator {
    let s = Separator::new(Orientation::Horizontal);
    s.add_css_class("row-sep");
    s
}

fn setting_row(title: &str, desc: &str) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 14);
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
    let right = GtkBox::new(Orientation::Horizontal, 8);
    right.set_valign(Align::Center);

    let val_lbl = Label::new(Some(&format_slider_val(initial, step, unit)));
    val_lbl.add_css_class("kbd-badge");
    val_lbl.set_width_request(62);

    let scale = Scale::with_range(Orientation::Horizontal, min, max, step);
    scale.set_value(initial.clamp(min, max));
    scale.set_draw_value(false);
    scale.set_width_request(180);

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

    // Quick preset swatches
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

    // Native GTK4 ColorButton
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

    // Direct Hex entry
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
    let _ = Command::new(bin).args(args).spawn();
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
    candidates.push(PathBuf::from("/usr/share/icons/hicolor/256x256/apps/rivet.png"));
    candidates.into_iter().find(|p| p.is_file())
}

fn install_css() {
    let provider = CssProvider::new();
    provider.load_from_data(STYLE_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
