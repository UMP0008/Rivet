//! Interactive First-Time User Tutorial / Welcome Walkthrough for Rivet.
//!
//! Renders as a centered borderless AMOLED overlay (`Layer::Overlay`) with live
//! wallpaper accent, keyboard navigation (`←` / `→` / `Enter` / `Esc`), and
//! interactive "Try it" actions. Automatically launches once on first run and
//! can be replayed anytime via `rivetctl open welcome` or Settings → About.

use gtk::gdk;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, EventControllerKey,
    Image, Label, Orientation, Stack, StackTransitionType,
};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::rc::Rc;

const WELCOME_CSS: &str = r#"
window.rivet-welcome-win {
    background-color: rgba(0, 0, 0, 0.34);
}
.welcome-card {
    background-color: rgba(12, 13, 20, 0.78);
    border-radius: 26px;
    padding: 32px 36px 26px 36px;
    border: none;
}
.welcome-kicker {
    font-family: "Inter", sans-serif;
    font-size: 11px;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: @rivet_accent;
}
.welcome-title {
    font-family: "Inter", sans-serif;
    font-size: 27px;
    font-weight: 700;
    color: #f6f6fa;
    margin-top: 4px;
}
.welcome-lead {
    font-family: "Inter", sans-serif;
    font-size: 14px;
    color: #b6b8c8;
    margin-top: 6px;
}
.welcome-list {
    background-color: rgba(22, 23, 34, 0.58);
    border-radius: 18px;
    padding: 14px 18px;
    margin-top: 18px;
}
.welcome-item-title {
    font-family: "Inter", sans-serif;
    font-size: 13.5px;
    font-weight: 600;
    color: #f4f4fa;
}
.welcome-item-desc {
    font-family: "Inter", sans-serif;
    font-size: 12.2px;
    color: #a0a3b5;
}
.welcome-keycap {
    background-color: rgba(34, 36, 52, 0.78);
    color: #f6f6fc;
    font-family: "JetBrains Mono", "Inter", monospace;
    font-size: 11.5px;
    font-weight: 600;
    border-radius: 8px;
    padding: 4px 10px;
}
.welcome-try-btn {
    background-color: rgba(28, 30, 44, 0.75);
    color: @rivet_accent;
    font-family: "Inter", sans-serif;
    font-size: 12.5px;
    font-weight: 600;
    border-radius: 12px;
    padding: 8px 16px;
    border: none;
}
.welcome-try-btn:hover {
    background-color: rgba(38, 40, 58, 0.88);
}
.welcome-nav-btn {
    background-color: rgba(26, 28, 40, 0.75);
    color: #e8e8f2;
    font-family: "Inter", sans-serif;
    font-size: 13px;
    font-weight: 600;
    border-radius: 12px;
    padding: 10px 18px;
    border: none;
}
.welcome-nav-btn:hover {
    background-color: rgba(38, 40, 58, 0.90);
}
.welcome-nav-btn.primary {
    background-color: @rivet_accent;
    color: #ffffff;
}
.welcome-nav-btn.primary:hover {
    opacity: 0.92;
}
.welcome-ghost-btn {
    background-color: transparent;
    color: #9ca0b4;
    font-family: "Inter", sans-serif;
    font-size: 12.5px;
    font-weight: 500;
    border-radius: 10px;
    padding: 8px 12px;
    border: none;
}
.welcome-ghost-btn:hover {
    color: #f6f6fc;
}
.welcome-dot {
    background-color: rgba(255, 255, 255, 0.18);
    border-radius: 99px;
    min-width: 8px;
    min-height: 8px;
}
.welcome-dot.active {
    background-color: @rivet_accent;
    min-width: 24px;
    min-height: 8px;
}
"#;

struct TutorialRow {
    key: &'static str,
    title: &'static str,
    desc: &'static str,
}

struct TutorialSlide {
    kicker: &'static str,
    title: &'static str,
    lead: &'static str,
    rows: &'static [TutorialRow],
    try_label: Option<&'static str>,
    try_action: Option<TryAction>,
}

#[derive(Clone, Copy)]
enum TryAction {
    Wallpaper,
    WidgetMaker,
    Settings,
}

const SLIDES: &[TutorialSlide] = &[
    TutorialSlide {
        kicker: "STEP 1 OF 7 · WELCOME",
        title: "Welcome to Rivet",
        lead: "A borderless AMOLED Wayland desktop shell built for Hyprland — fast, minimal, and tuned around your wallpaper.",
        rows: &[
            TutorialRow {
                key: "0% Idle",
                title: "Built for speed & low RAM",
                desc: "Every surface sleeps cleanly at 0% idle CPU with spring-driven motion.",
            },
            TutorialRow {
                key: "Live Tint",
                title: "Wallpaper-adaptive accents",
                desc: "Your active wallpaper drives Rivet's accent and syncs across GTK, Qt, Kitty, Foot, and btop.",
            },
            TutorialRow {
                key: "← / →",
                title: "Navigate this guide",
                desc: "Use arrow keys or Enter to step through, or press Esc anytime to jump right in.",
            },
        ],
        try_label: None,
        try_action: None,
    },
    TutorialSlide {
        kicker: "STEP 2 OF 7 · DYNAMIC ISLAND",
        title: "The Dynamic Island Notch",
        lead: "Your live status hub at top-center — weather, system vitals, music with lyrics, notifications, and power controls.",
        rows: &[
            TutorialRow {
                key: "Hover Top",
                title: "Idle Notch Hub",
                desc: "Shows clock, live weather, Wi-Fi/Bluetooth indicators, and CPU/RAM usage.",
            },
            TutorialRow {
                key: "Click Notch",
                title: "Expand Details & Media",
                desc: "Inspect active media with synced lyrics, audio visualizer, and quick playback controls.",
            },
            TutorialRow {
                key: "Droplets",
                title: "Notification Absorption",
                desc: "Incoming alerts expand smoothly, absorb into glowing droplets, and auto-clear after timeout.",
            },
        ],
        try_label: None,
        try_action: None,
    },
    TutorialSlide {
        kicker: "STEP 3 OF 7 · LAUNCH & SWITCH",
        title: "App Finder, Dock & Overview",
        lead: "Jump to any app or workspace instantly with keyboard, pointer, trackpad, or touchscreen.",
        rows: &[
            TutorialRow {
                key: "Tap Super",
                title: "Application Finder",
                desc: "Instant ranked search, pinned favourites, and Enter-to-launch.",
            },
            TutorialRow {
                key: "Bottom Edge",
                title: "Magnetic Dock",
                desc: "Hover bottom-center to reveal pinned & open apps with the active app centered.",
            },
            TutorialRow {
                key: "Super + Tab",
                title: "Live Overview (or 3-Finger Swipe Up)",
                desc: "Browse workspaces, focus or close windows, and drag-manage your session.",
            },
        ],
        try_label: None,
        try_action: None,
    },
    TutorialSlide {
        kicker: "STEP 4 OF 7 · WINDOWS & TILING",
        title: "Flexible Windows & Side-by-Side Tiling",
        lead: "Float and stack freely like a desktop OS — or snap everything side-by-side like native Hyprland in one keystroke.",
        rows: &[
            TutorialRow {
                key: "Super + Alt + Shift + T",
                title: "Tile Entire Workspace Side-by-Side",
                desc: "Unmaximizes covering windows and arranges all windows cleanly in a dwindle split.",
            },
            TutorialRow {
                key: "Super + V",
                title: "Toggle Window Tile / Float",
                desc: "Switch just the focused window between floating and tiled (also Super + Alt + T).",
            },
            TutorialRow {
                key: "Super + Alt + G",
                title: "Stack / Tab Windows",
                desc: "Group windows into tabs on one workspace; cycle tabs with Super + Alt + Tab.",
            },
            TutorialRow {
                key: "Super + H",
                title: "Minimize & Restore",
                desc: "Minimize to special tray (Super + Alt + Shift + M to restore) · 2-finger swipe right = Go Back.",
            },
        ],
        try_label: None,
        try_action: None,
    },
    TutorialSlide {
        kicker: "STEP 5 OF 7 · CONTROLS & THEMING",
        title: "System Controls, Wallpaper & Tablet Mode",
        lead: "Quick toggles, customizable control tiles, and instant wallpaper-driven theming across all your apps.",
        rows: &[
            TutorialRow {
                key: "Super + Alt + C",
                title: "System Controls (or Hover Bottom-Right)",
                desc: "Right-click Wi-Fi or Bluetooth for inline device lists, toggle Tablet Mode for Touch Keyboard, or resize tiles.",
            },
            TutorialRow {
                key: "Super + Alt + W",
                title: "Wallpaper Switcher in the Notch",
                desc: "Preview wallpapers & swatches, or right-click any image in your file manager → Set as Wallpaper.",
            },
            TutorialRow {
                key: "Auto-Sync",
                title: "System-Wide Accent & Glass Transparency",
                desc: "Tune app & terminal opacity (60–100%) in Settings → Theme & Wallpaper.",
            },
        ],
        try_label: Some("Try Wallpaper Switcher"),
        try_action: Some(TryAction::Wallpaper),
    },
    TutorialSlide {
        kicker: "STEP 6 OF 7 · DESKTOP WIDGETS",
        title: "Desktop Widgets & Custom Widget Maker",
        lead: "Place live Clock, Weather, Media, Calendar, Notes, System, or fully custom token widgets right on your wallpaper.",
        rows: &[
            TutorialRow {
                key: "Right-Click",
                title: "Free-Form Desktop Edit Mode",
                desc: "Drag widgets to reposition and pull the bottom-right corner grip to resize to any pixel dimensions.",
            },
            TutorialRow {
                key: "Widget Maker",
                title: "Fine-Tune Every Detail",
                desc: "Customize 1 px size, padding, gradients, borders, shadows, fonts, weights, and opacity live.",
            },
            TutorialRow {
                key: "{time} {temp}",
                title: "Custom Live Token Widgets",
                desc: "Build your own widgets using {time}, {date}, {temp}, {weather}, {cpu}, {ram}, {battery}, and {song}.",
            },
        ],
        try_label: Some("Open Widget Maker"),
        try_action: Some(TryAction::WidgetMaker),
    },
    TutorialSlide {
        kicker: "STEP 7 OF 7 · LOCK SCREEN & SETTINGS",
        title: "Lock Screen & Full Customization",
        lead: "You're ready to roll. Everything in Rivet is customizable — and you can replay this guide anytime from Settings → About.",
        rows: &[
            TutorialRow {
                key: "Super + L",
                title: "AMOLED Lock Screen & Always-On Display",
                desc: "Features a burn-in-safe AOD, media card with synced lyrics, and Kinetic Key-Rail password input.",
            },
            TutorialRow {
                key: "Settings",
                title: "Full Desktop & Hardware Control Center",
                desc: "Configure Display, Sound, Network, Touchscreen Calibration, Shortcuts, Widgets, and System Theming.",
            },
        ],
        try_label: Some("Open Rivet Settings"),
        try_action: Some(TryAction::Settings),
    },
];

#[derive(Clone)]
pub struct WelcomeSurface {
    window: ApplicationWindow,
    step: Rc<RefCell<usize>>,
    stack: Stack,
    dots: Rc<RefCell<Vec<GtkBox>>>,
    back_btn: Button,
    next_btn: Button,
}

impl WelcomeSurface {
    pub fn mount(app: &Application) -> Self {
        install_welcome_css();

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Welcome")
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("rivet-welcome-win");

        window.init_layer_shell();
        window.set_namespace(Some("rivet-welcome"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::Exclusive);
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
                (g.width().max(1280), g.height().max(720))
            })
            .unwrap_or((1920, 1080));
        window.set_default_size(mon_w, mon_h);

        let backdrop = GtkBox::new(Orientation::Vertical, 0);
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);
        backdrop.set_halign(Align::Fill);
        backdrop.set_valign(Align::Fill);

        let card = GtkBox::new(Orientation::Vertical, 0);
        card.add_css_class("welcome-card");
        card.set_width_request(680);
        card.set_hexpand(true);
        card.set_vexpand(true);
        card.set_halign(Align::Center);
        card.set_valign(Align::Center);

        let stack = Stack::new();
        stack.set_transition_type(StackTransitionType::SlideLeftRight);
        stack.set_transition_duration(220);
        stack.set_vexpand(true);

        let win_for_try = window.clone();
        for (idx, slide) in SLIDES.iter().enumerate() {
            let page = build_slide_widget(slide, idx == 0, &win_for_try);
            stack.add_named(&page, Some(&idx.to_string()));
        }
        card.append(&stack);

        // Footer: Skip · Progress Dots · Back / Next
        let footer = GtkBox::new(Orientation::Horizontal, 12);
        footer.set_margin_top(24);
        footer.set_valign(Align::Center);

        let skip_btn = Button::with_label("Skip");
        skip_btn.add_css_class("welcome-ghost-btn");
        footer.append(&skip_btn);

        let dots_box = GtkBox::new(Orientation::Horizontal, 6);
        dots_box.set_hexpand(true);
        dots_box.set_halign(Align::Center);
        dots_box.set_valign(Align::Center);
        let dots: Rc<RefCell<Vec<GtkBox>>> = Rc::new(RefCell::new(Vec::new()));
        for i in 0..SLIDES.len() {
            let d = GtkBox::new(Orientation::Horizontal, 0);
            d.add_css_class("welcome-dot");
            if i == 0 {
                d.add_css_class("active");
            }
            dots_box.append(&d);
            dots.borrow_mut().push(d);
        }
        footer.append(&dots_box);

        let back_btn = Button::with_label("Back");
        back_btn.add_css_class("welcome-nav-btn");
        back_btn.set_visible(false);
        footer.append(&back_btn);

        let next_btn = Button::with_label("Next");
        next_btn.add_css_class("welcome-nav-btn");
        next_btn.add_css_class("primary");
        footer.append(&next_btn);

        card.append(&footer);
        backdrop.append(&card);
        window.set_child(Some(&backdrop));

        let this = Self {
            window: window.clone(),
            step: Rc::new(RefCell::new(0)),
            stack,
            dots,
            back_btn: back_btn.clone(),
            next_btn: next_btn.clone(),
        };

        // Wire buttons
        {
            let me = this.clone();
            skip_btn.connect_clicked(move |_| me.finish());
        }
        {
            let me = this.clone();
            back_btn.connect_clicked(move |_| me.prev());
        }
        {
            let me = this.clone();
            next_btn.connect_clicked(move |_| me.next());
        }

        // Keyboard shortcuts: Left / Right / Enter / Esc
        let key_ctrl = EventControllerKey::new();
        let me_k = this.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                me_k.finish();
                gtk::glib::Propagation::Stop
            }
            gdk::Key::Right | gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space => {
                me_k.next();
                gtk::glib::Propagation::Stop
            }
            gdk::Key::Left | gdk::Key::BackSpace => {
                me_k.prev();
                gtk::glib::Propagation::Stop
            }
            _ => gtk::glib::Propagation::Proceed,
        });
        window.add_controller(key_ctrl);

        window.set_visible(false);
        this
    }

    pub fn open(&self) {
        self.go_to(0);
        self.window.set_visible(true);
        self.window.present();
    }

    pub fn close(&self) {
        self.window.set_visible(false);
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible()
    }

    pub fn toggle(&self) {
        if self.is_open() {
            self.close();
        } else {
            self.open();
        }
    }

    fn finish(&self) {
        mark_onboarding_completed();
        self.close();
    }

    fn next(&self) {
        let cur = *self.step.borrow();
        if cur + 1 >= SLIDES.len() {
            self.finish();
        } else {
            self.go_to(cur + 1);
        }
    }

    fn prev(&self) {
        let cur = *self.step.borrow();
        if cur > 0 {
            self.go_to(cur - 1);
        }
    }

    fn go_to(&self, idx: usize) {
        let clamped = idx.min(SLIDES.len().saturating_sub(1));
        *self.step.borrow_mut() = clamped;
        self.stack.set_visible_child_name(&clamped.to_string());
        for (i, dot) in self.dots.borrow().iter().enumerate() {
            if i == clamped {
                dot.add_css_class("active");
            } else {
                dot.remove_css_class("active");
            }
        }
        self.back_btn.set_visible(clamped > 0);
        self.next_btn.set_label(if clamped + 1 >= SLIDES.len() {
            "Start Using Rivet"
        } else {
            "Next"
        });
    }
}

fn build_slide_widget(
    slide: &TutorialSlide,
    show_logo: bool,
    win_for_try: &ApplicationWindow,
) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, 4);

    let header = GtkBox::new(Orientation::Horizontal, 14);
    header.set_valign(Align::Center);
    if show_logo && let Some(logo) = find_rivet_logo() {
        let img = Image::from_file(logo);
        img.set_pixel_size(44);
        header.append(&img);
    }
    let h_text = GtkBox::new(Orientation::Vertical, 2);
    let kicker = Label::new(Some(slide.kicker));
    kicker.set_halign(Align::Start);
    kicker.add_css_class("welcome-kicker");
    let title = Label::new(Some(slide.title));
    title.set_halign(Align::Start);
    title.add_css_class("welcome-title");
    h_text.append(&kicker);
    h_text.append(&title);
    header.append(&h_text);
    page.append(&header);

    let lead = Label::new(Some(slide.lead));
    lead.set_halign(Align::Start);
    lead.set_wrap(true);
    lead.add_css_class("welcome-lead");
    page.append(&lead);

    let list = GtkBox::new(Orientation::Vertical, 12);
    list.add_css_class("welcome-list");
    for row in slide.rows {
        let r = GtkBox::new(Orientation::Horizontal, 14);
        r.set_valign(Align::Center);

        let key = Label::new(Some(row.key));
        key.add_css_class("welcome-keycap");
        key.set_valign(Align::Center);
        key.set_width_request(132);

        let text = GtkBox::new(Orientation::Vertical, 2);
        text.set_hexpand(true);
        let t = Label::new(Some(row.title));
        t.set_halign(Align::Start);
        t.add_css_class("welcome-item-title");
        let d = Label::new(Some(row.desc));
        d.set_halign(Align::Start);
        d.set_wrap(true);
        d.add_css_class("welcome-item-desc");
        text.append(&t);
        text.append(&d);

        r.append(&key);
        r.append(&text);
        list.append(&r);
    }
    page.append(&list);

    if let (Some(label), Some(action)) = (slide.try_label, slide.try_action) {
        let bar = GtkBox::new(Orientation::Horizontal, 8);
        bar.set_margin_top(14);
        bar.set_halign(Align::Start);
        let btn = Button::with_label(label);
        btn.add_css_class("welcome-try-btn");
        let win_c = win_for_try.clone();
        btn.connect_clicked(move |_| {
            mark_onboarding_completed();
            win_c.set_visible(false);
            trigger_try_action(action);
        });
        bar.append(&btn);
        page.append(&bar);
    }

    page
}

fn trigger_try_action(action: TryAction) {
    std::thread::spawn(move || match action {
        TryAction::Wallpaper => {
            let _ = Command::new(find_sibling_bin("rivetctl"))
                .args(["open", "wallpaper"])
                .status();
        }
        TryAction::WidgetMaker => {
            let _ = Command::new(find_sibling_bin("rivet-settings"))
                .env("RIVET_SETTINGS_PAGE", "widgets")
                .status();
        }
        TryAction::Settings => {
            let _ = Command::new(find_sibling_bin("rivet-settings")).status();
        }
    });
}

fn find_sibling_bin(name: &str) -> PathBuf {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(name)
}

fn find_rivet_logo() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let candidates = [
        home.join(".local/share/icons/hicolor/scalable/apps/rivet.png"),
        home.join("DOTS/assets/logo.png"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn install_welcome_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = CssProvider::new();
    provider.load_from_data(WELCOME_CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
    );
}

fn onboarding_path() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_STATE_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("rivet/onboarding.json"));
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".local/state/rivet/onboarding.json"))
}

pub fn is_first_run() -> bool {
    let Some(path) = onboarding_path() else {
        return false;
    };
    let Ok(raw) = fs::read_to_string(path) else {
        return true;
    };
    !raw.contains("\"completed\": true") && !raw.contains("\"completed\":true")
}

pub fn mark_onboarding_completed() {
    let Some(path) = onboarding_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, "{\n  \"completed\": true\n}\n").is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}
