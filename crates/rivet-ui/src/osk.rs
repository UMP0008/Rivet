//! Native AMOLED Wayland On-Screen Keyboard for 360° Tablet Mode.
//! Uses `Layer::Overlay` + `KeyboardMode::None` so tapping keys NEVER steals focus
//! from the active input field, and injects keystrokes via `ydotool` (or `wtype`).

use gtk::gdk;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, Orientation};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::process::Command;
use std::rc::Rc;

const OSK_CSS: &str = r#"
window.rivet-osk {
    background-color: #000000;
    border-top: 1px solid rgba(255, 255, 255, 0.08);
}
.osk-wrap {
    padding: 10px 16px 14px 16px;
}
.osk-key {
    background-color: #14141a;
    border: none;
    box-shadow: none;
    border-radius: 10px;
    color: #f4f4f8;
    font-family: "Inter", sans-serif;
    font-size: 16px;
    font-weight: 500;
    min-height: 46px;
    min-width: 48px;
}
.osk-key:hover, .osk-key:active {
    background-color: #262632;
}
.osk-key.mod {
    background-color: #1c1c26;
    font-size: 13px;
    font-weight: 600;
    color: #c8c8d4;
}
.osk-key.mod.active {
    background-color: #f4f4f8;
    color: #000000;
}
"#;

#[derive(Clone)]
pub struct OnScreenKeyboard {
    window: ApplicationWindow,
    tablet_mode: Rc<Cell<bool>>,
    dismissed: Rc<Cell<bool>>,
}

impl OnScreenKeyboard {
    pub fn mount(app: &Application) -> Self {
        let provider = CssProvider::new();
        provider.load_from_data(OSK_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Touch Keyboard")
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("rivet-osk");

        window.init_layer_shell();
        window.set_namespace(Some("rivet-osk"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);
        window.set_exclusive_zone(230);

        let shifted = Rc::new(Cell::new(false));
        let tablet_mode = Rc::new(Cell::new(false));
        let dismissed = Rc::new(Cell::new(false));
        let root = GtkBox::new(Orientation::Vertical, 6);
        root.add_css_class("osk-wrap");

        let rows: &[&[&str]] = &[
            &["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "Bksp"],
            &["q", "w", "e", "r", "t", "y", "u", "i", "o", "p"],
            &["a", "s", "d", "f", "g", "h", "j", "k", "l", "Enter"],
            &["Shift", "z", "x", "c", "v", "b", "n", "m", ",", ".", "?"],
            &["Esc", "Tab", "Space", "Left", "Right", "Exit Tab", "Hide"],
        ];

        for row_keys in rows {
            let row = GtkBox::new(Orientation::Horizontal, 6);
            row.set_homogeneous(false);
            for &key in *row_keys {
                let btn = Button::with_label(key);
                btn.add_css_class("osk-key");
                btn.set_hexpand(true);
                if matches!(key, "Space") {
                    btn.set_width_request(240);
                } else if matches!(
                    key,
                    "Shift"
                        | "Enter"
                        | "Bksp"
                        | "Hide"
                        | "Exit Tab"
                        | "Esc"
                        | "Tab"
                        | "Left"
                        | "Right"
                ) {
                    btn.add_css_class("mod");
                }
                let sh = shifted.clone();
                let win_c = window.clone();
                let tm_c = tablet_mode.clone();
                let dm_c = dismissed.clone();
                btn.connect_clicked(move |b| match key {
                    "Hide" => {
                        dm_c.set(true);
                        win_c.set_visible(false);
                    }
                    "Exit Tab" => {
                        tm_c.set(false);
                        dm_c.set(true);
                        win_c.set_visible(false);
                    }
                    "Shift" => {
                        let next = !sh.get();
                        sh.set(next);
                        if next {
                            b.add_css_class("active");
                        } else {
                            b.remove_css_class("active");
                        }
                    }
                    "Bksp" => inject_special_key("14:1", "14:0"),
                    "Enter" => inject_special_key("28:1", "28:0"),
                    "Space" => inject_text(" "),
                    "Tab" => inject_special_key("15:1", "15:0"),
                    "Esc" => inject_special_key("1:1", "1:0"),
                    "Left" => inject_special_key("105:1", "105:0"),
                    "Right" => inject_special_key("106:1", "106:0"),
                    ch => {
                        let out = if sh.get() {
                            sh.set(false);
                            ch.to_ascii_uppercase()
                        } else {
                            ch.to_string()
                        };
                        inject_text(&out);
                    }
                });
                row.append(&btn);
            }
            root.append(&row);
        }

        window.set_child(Some(&root));
        window.set_visible(false);

        Self {
            window,
            tablet_mode,
            dismissed,
        }
    }

    pub fn set_tablet_mode(&self, active: bool) {
        self.tablet_mode.set(active);
        if active {
            self.dismissed.set(false);
            self.window.present();
        } else {
            self.window.set_visible(false);
        }
    }

    pub fn is_tablet_mode(&self) -> bool {
        self.tablet_mode.get()
    }

    pub fn show_if_tablet_mode(&self) {
        if self.tablet_mode.get() && !self.dismissed.get() && !self.window.is_visible() {
            self.window.present();
        }
    }
}

fn inject_text(text: &str) {
    let _ = Command::new("ydotool").args(["type", "--", text]).spawn();
}

fn inject_special_key(down: &str, up: &str) {
    let _ = Command::new("ydotool").args(["key", down, up]).spawn();
}
