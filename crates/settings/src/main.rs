use gtk::gdk;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, Image, Label, Orientation, Scale,
    ScrolledWindow, Switch,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::state::{ClockStyle, ThemeState};
use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

const APP_ID: &str = "dev.rivet.Settings";
const CSS: &str = include_str!("style.css");

fn run_rivetctl(args: &[&str]) {
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("rivetctl")));
    let bin = sibling
        .filter(|p| p.exists())
        .unwrap_or_else(|| std::path::PathBuf::from("rivetctl"));
    let _ = Command::new(bin).args(args).spawn();
}

fn main() -> gtk::glib::ExitCode {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run()
}

fn build_ui(app: &Application) {
    if let Some(display) = gdk::Display::default() {
        let provider = gtk::CssProvider::new();
        provider.load_from_data(CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let config = Rc::new(RefCell::new(RivetConfig::load()));
    let theme_state = Rc::new(RefCell::new(ThemeState::load()));

    let win = ApplicationWindow::builder()
        .application(app)
        .title("Rivet Settings")
        .default_width(640)
        .default_height(680)
        .build();
    win.add_css_class("rivet-settings-win");

    let root = GtkBox::new(Orientation::Vertical, 14);
    root.set_margin_top(22);
    root.set_margin_bottom(24);
    root.set_margin_start(24);
    root.set_margin_end(24);

    // Header with Polished Copper Rivet logo
    let header = GtkBox::new(Orientation::Horizontal, 14);
    let logo = Image::from_icon_name("rivet");
    logo.set_pixel_size(40);
    header.append(&logo);

    let title_col = GtkBox::new(Orientation::Vertical, 2);
    let title = Label::new(Some("Rivet Settings"));
    title.set_xalign(0.0);
    title.add_css_class("settings-title");
    let sub = Label::new(Some("Appear with purpose. Disappear with grace."));
    sub.set_xalign(0.0);
    sub.add_css_class("settings-sub");
    title_col.append(&title);
    title_col.append(&sub);
    header.append(&title_col);
    root.append(&header);

    // Section 1: Motion & Accessibility
    root.append(&section_label("MOTION & ACCESSIBILITY"));
    let motion_card = card_box();

    // Animation Mode segmented buttons
    let anim_row = row_box("Fluid Motion", "Choose spring & wave physics intensity across all surfaces.");
    let anim_btns = GtkBox::new(Orientation::Horizontal, 6);
    let modes = [
        (AnimationMode::Full, "Full"),
        (AnimationMode::Reduced, "Reduced"),
        (AnimationMode::Off, "Off"),
    ];
    let btn_handles: Rc<RefCell<Vec<(AnimationMode, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let current_mode = config.borrow().animation_mode;
    for (mode, label) in modes {
        let btn = Button::with_label(label);
        btn.add_css_class("settings-pill");
        if mode == current_mode {
            btn.add_css_class("active");
        }
        btn_handles.borrow_mut().push((mode, btn.clone()));
        anim_btns.append(&btn);
    }
    for (mode, btn) in btn_handles.borrow().iter() {
        let m = *mode;
        let cfg = config.clone();
        let all = btn_handles.clone();
        btn.connect_clicked(move |_| {
            {
                let mut c = cfg.borrow_mut();
                c.animation_mode = m;
                let _ = c.save();
            }
            for (bm, b) in all.borrow().iter() {
                if *bm == m {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
            run_rivetctl(&["reload"]);
        });
    }
    anim_row.append(&anim_btns);
    motion_card.append(&anim_row);

    // High-Contrast toggle
    let hc_row = row_box(
        "High-Contrast Mode",
        "Stronger focus outlines and pure monochrome contrast for accessibility.",
    );
    let hc_switch = Switch::new();
    hc_switch.set_valign(Align::Center);
    hc_switch.set_active(config.borrow().high_contrast);
    {
        let cfg = config.clone();
        hc_switch.connect_active_notify(move |sw| {
            let mut c = cfg.borrow_mut();
            c.high_contrast = sw.is_active();
            let _ = c.save();
            run_rivetctl(&["reload"]);
        });
    }
    hc_row.append(&hc_switch);
    motion_card.append(&hc_row);

    // Edge Dwell sensitivity slider
    let dwell_row = row_box(
        "Edge Dwell Delay",
        "Milliseconds to hold pointer at a screen edge before revealing a surface.",
    );
    let dwell_val = Label::new(Some(&format!("{} ms", config.borrow().edge_dwell_ms)));
    dwell_val.add_css_class("settings-kbd");
    dwell_val.set_valign(Align::Center);
    let dwell_scale = Scale::with_range(Orientation::Horizontal, 40.0, 400.0, 10.0);
    dwell_scale.set_size_request(150, -1);
    dwell_scale.set_draw_value(false);
    dwell_scale.set_value(config.borrow().edge_dwell_ms as f64);
    {
        let cfg = config.clone();
        let lbl = dwell_val.clone();
        dwell_scale.connect_value_changed(move |sc| {
            let ms = sc.value().round() as u32;
            lbl.set_text(&format!("{ms} ms"));
            let mut c = cfg.borrow_mut();
            c.edge_dwell_ms = ms;
            let _ = c.save();
            run_rivetctl(&["reload"]);
        });
    }
    dwell_row.append(&dwell_scale);
    dwell_row.append(&dwell_val);
    motion_card.append(&dwell_row);
    root.append(&motion_card);

    // Section 2: Notch Clock & Quick Surfaces
    root.append(&section_label("DYNAMIC ISLAND & SURFACES"));
    let surface_card = card_box();

    let clock_row = row_box("Idle Notch Clock Style", "Typography style shown in the top-center idle notch.");
    let clock_btns = GtkBox::new(Orientation::Horizontal, 6);
    let styles = [
        (ClockStyle::Modern, "Modern"),
        (ClockStyle::DualTone, "Dual Tone"),
        (ClockStyle::Editorial, "Editorial"),
        (ClockStyle::Pro24, "24H"),
    ];
    let clock_handles: Rc<RefCell<Vec<(ClockStyle, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let cur_clock = theme_state.borrow().clock_style;
    for (st, label) in styles {
        let btn = Button::with_label(label);
        btn.add_css_class("settings-pill");
        if st == cur_clock {
            btn.add_css_class("active");
        }
        clock_handles.borrow_mut().push((st, btn.clone()));
        clock_btns.append(&btn);
    }
    for (st, btn) in clock_handles.borrow().iter() {
        let s = *st;
        let ts = theme_state.clone();
        let all = clock_handles.clone();
        btn.connect_clicked(move |_| {
            {
                let mut t = ts.borrow_mut();
                t.clock_style = s;
                let _ = t.save();
            }
            for (bs, b) in all.borrow().iter() {
                if *bs == s {
                    b.add_css_class("active");
                } else {
                    b.remove_css_class("active");
                }
            }
        });
    }
    clock_row.append(&clock_btns);
    surface_card.append(&clock_row);

    let actions_row = row_box("Quick Open", "Jump directly into Rivet's live shell surfaces.");
    let quick_btns = GtkBox::new(Orientation::Horizontal, 8);
    for (label, args) in [
        ("Wallpapers", &["toggle", "wallpaper"][..]),
        ("Controls", &["toggle", "controls"][..]),
        ("Overview", &["toggle", "overview"][..]),
        ("Lock", &["lock"][..]),
    ] {
        let b = Button::with_label(label);
        b.add_css_class("settings-pill");
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        b.connect_clicked(move |_| {
            let refs: Vec<&str> = owned.iter().map(|s| s.as_str()).collect();
            run_rivetctl(&refs);
        });
        quick_btns.append(&b);
    }
    actions_row.append(&quick_btns);
    surface_card.append(&actions_row);
    root.append(&surface_card);

    // Section 3: Shortcuts & Gestures Quick Reference
    root.append(&section_label("SHORTCUTS & GESTURES"));
    let kbd_card = card_box();
    for (title, bind) in [
        ("Application Finder", "Super  /  4-Finger Up"),
        ("Workspace Overview", "Super + Tab  /  3-Finger Up"),
        ("Switch Workspace", "Super + 1..9  /  3-Finger Left & Right"),
        ("Go Back (Apps & Browser)", "2-Finger Swipe Right"),
        ("Lock Screen", "Super + L"),
        ("Wallpaper Switcher", "Super + Alt + W"),
        ("System Controls", "Super + Alt + C  /  4-Finger Down"),
        ("Minimize / Restore Window", "Super + H  /  Click Dock Icon"),
    ] {
        let r = GtkBox::new(Orientation::Horizontal, 12);
        let l = Label::new(Some(title));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        l.add_css_class("settings-row-title");
        let k = Label::new(Some(bind));
        k.add_css_class("settings-kbd");
        r.append(&l);
        r.append(&k);
        kbd_card.append(&r);
    }
    root.append(&kbd_card);

    let scroller = ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&root)
        .build();
    win.set_child(Some(&scroller));
    win.present();
}

fn section_label(text: &str) -> Label {
    let lbl = Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.add_css_class("settings-section");
    lbl
}

fn card_box() -> GtkBox {
    let b = GtkBox::new(Orientation::Vertical, 14);
    b.add_css_class("settings-card");
    b
}

fn row_box(title: &str, desc: &str) -> GtkBox {
    let row = GtkBox::new(Orientation::Horizontal, 12);
    let col = GtkBox::new(Orientation::Vertical, 2);
    col.set_hexpand(true);
    let t = Label::new(Some(title));
    t.set_xalign(0.0);
    t.add_css_class("settings-row-title");
    let d = Label::new(Some(desc));
    d.set_xalign(0.0);
    d.set_wrap(true);
    d.add_css_class("settings-row-desc");
    col.append(&t);
    col.append(&d);
    row.append(&col);
    row
}
