use gtk::Application;
use gtk::gdk;
use rivet_core::fluid::AnchorOrigin;
use std::rc::Rc;

#[cfg(feature = "layer-shell")]
use gtk::glib;
#[cfg(feature = "layer-shell")]
use gtk::prelude::*;
#[cfg(feature = "layer-shell")]
use gtk::{ApplicationWindow, EventControllerMotion};
#[cfg(feature = "layer-shell")]
use std::cell::RefCell;
#[cfg(feature = "layer-shell")]
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct DwellGate {
    dwell_ms: u32,
    generation: u64,
    active: bool,
}

impl DwellGate {
    pub fn new(dwell_ms: u32) -> Self {
        Self {
            dwell_ms,
            generation: 0,
            active: false,
        }
    }

    pub fn dwell_ms(&self) -> u32 {
        self.dwell_ms
    }

    pub fn on_enter(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.active = true;
        self.generation
    }

    pub fn on_leave(&mut self) {
        self.active = false;
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn should_fire(&self, token: u64) -> bool {
        self.active && self.generation == token
    }
}

pub fn spawn_edge_triggers_all_monitors(
    app: &Application,
    origin: AnchorOrigin,
    width: i32,
    height: i32,
    dwell_ms: u32,
    on_activate: Rc<dyn Fn(Option<gdk::Monitor>)>,
) {
    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = (app, origin, width, height, dwell_ms, on_activate);
    }

    #[cfg(feature = "layer-shell")]
    {
        if !gtk4_layer_shell::is_supported() {
            return;
        }
        let Some(display) = gdk::Display::default() else {
            return;
        };
        let monitors = display.monitors();
        let windows: Rc<RefCell<Vec<ApplicationWindow>>> = Rc::new(RefCell::new(Vec::new()));

        let rebuild = {
            let app = app.clone();
            let monitors = monitors.clone();
            let windows = windows.clone();
            let on_activate = on_activate.clone();
            move || {
                for win in windows.borrow_mut().drain(..) {
                    win.close();
                }
                for i in 0..monitors.n_items() {
                    if let Some(obj) = monitors.item(i)
                        && let Ok(monitor) = obj.downcast::<gdk::Monitor>()
                    {
                        let win = build_trigger_window(
                            &app,
                            origin,
                            width,
                            height,
                            dwell_ms,
                            monitor,
                            on_activate.clone(),
                        );
                        windows.borrow_mut().push(win);
                    }
                }
            }
        };

        rebuild();
        let rebuild_hotplug = rebuild;
        monitors.connect_items_changed(move |_, _, _, _| {
            rebuild_hotplug();
        });
    }
}

#[cfg(feature = "layer-shell")]
fn build_trigger_window(
    app: &Application,
    origin: AnchorOrigin,
    width: i32,
    height: i32,
    dwell_ms: u32,
    monitor: gdk::Monitor,
    on_activate: Rc<dyn Fn(Option<gdk::Monitor>)>,
) -> ApplicationWindow {
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

    let win = ApplicationWindow::builder()
        .application(app)
        .default_width(width)
        .default_height(height)
        .resizable(false)
        .decorated(false)
        .build();
    win.add_css_class("rivet-edge-trigger");

    let strip = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    strip.set_size_request(width, height);
    strip.add_css_class("rivet-edge-trigger");
    win.set_child(Some(&strip));

    win.init_layer_shell();
    win.set_layer(Layer::Overlay);
    // Ignore other bars' exclusive zones so triggers sit flush on the physical screen bezel.
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_monitor(Some(&monitor));
    win.set_namespace(Some("rivet-edge-trigger"));

    match origin {
        AnchorOrigin::BottomLeft => {
            win.set_anchor(Edge::Bottom, true);
            win.set_anchor(Edge::Left, true);
        }
        AnchorOrigin::BottomRight => {
            win.set_anchor(Edge::Bottom, true);
            win.set_anchor(Edge::Right, true);
        }
        AnchorOrigin::BottomCenter => {
            win.set_anchor(Edge::Bottom, true);
        }
        AnchorOrigin::TopCenter => {
            win.set_anchor(Edge::Top, true);
        }
    }

    let gate = Rc::new(RefCell::new(DwellGate::new(dwell_ms)));
    let motion = EventControllerMotion::new();

    let gate_enter = gate.clone();
    let monitor_enter = monitor.clone();
    motion.connect_enter(move |_, _, _| {
        let token = gate_enter.borrow_mut().on_enter();
        let gate_cb = gate_enter.clone();
        let cb = on_activate.clone();
        let mon = monitor_enter.clone();
        let delay = gate_enter.borrow().dwell_ms() as u64;
        glib::timeout_add_local_once(Duration::from_millis(delay), move || {
            if gate_cb.borrow().should_fire(token) {
                cb(Some(mon));
            }
        });
    });

    let gate_leave = gate;
    motion.connect_leave(move |_| {
        gate_leave.borrow_mut().on_leave();
    });

    win.add_controller(motion);
    win.present();
    win
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_leave_cancels_pending_dwell_generation() {
        let mut gate = DwellGate::new(140);
        let token = gate.on_enter();
        assert!(!gate.should_fire(token - 1));
        assert!(gate.should_fire(token));
        gate.on_leave();
        assert!(!gate.should_fire(token));
    }
}
