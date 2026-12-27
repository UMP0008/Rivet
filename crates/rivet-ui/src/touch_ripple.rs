//! Click-through Wayland Layer-Shell overlay that renders pure expanding AMOLED
//! ripples at the exact screen coordinates touched on a touchscreen.
//!
//! Hidden (`set_visible(false)`) whenever idle so it uses 0% CPU and 0 GPU frames.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};

const RIPPLE_DURATION_SECS: f64 = 0.28;
const TRAIL_DISTANCE_PX: f64 = 38.0;

#[derive(Debug, Clone)]
struct Ripple {
    x_norm: f64,
    y_norm: f64,
    born: Instant,
    max_radius: f64,
    is_trail: bool,
}

#[derive(Debug, Clone, Copy)]
struct TrailAnchor {
    last_x: f64,
    last_y: f64,
}

struct RippleInner {
    ripples: Vec<Ripple>,
    trails: HashMap<i32, TrailAnchor>,
    accent_rgb: [u8; 3],
    ticking: bool,
}

/// Click-through fullscreen overlay rendering pure expanding touch-point ripples.
#[derive(Clone)]
pub struct TouchRippleOverlay {
    window: gtk::ApplicationWindow,
    drawing_area: gtk::DrawingArea,
    inner: Rc<RefCell<RippleInner>>,
}

impl TouchRippleOverlay {
    pub fn mount(app: &gtk::Application) -> Self {
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .decorated(false)
            .resizable(false)
            .build();
        window.add_css_class("rivet-transparent");

        window.init_layer_shell();
        window.set_namespace(Some("rivet-touch-ripple"));
        window.set_layer(Layer::Overlay);
        window.set_keyboard_mode(KeyboardMode::None);
        window.set_exclusive_zone(-1);
        window.set_anchor(Edge::Top, true);
        window.set_anchor(Edge::Bottom, true);
        window.set_anchor(Edge::Left, true);
        window.set_anchor(Edge::Right, true);

        // Query primary monitor geometry so the overlay is exact fullscreen (e.g. 1920x1080)
        // on frame 1 instead of defaulting to a small top-left allocation.
        let (mon_w, mon_h) = gtk::gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_then(|obj| obj.downcast::<gtk::gdk::Monitor>().ok())
            .map(|m| {
                let g = m.geometry();
                (g.width().max(640), g.height().max(480))
            })
            .unwrap_or((1920, 1080));
        window.set_default_size(mon_w, mon_h);

        let drawing_area = gtk::DrawingArea::new();
        drawing_area.set_content_width(mon_w);
        drawing_area.set_content_height(mon_h);
        drawing_area.set_hexpand(true);
        drawing_area.set_vexpand(true);
        drawing_area.set_can_target(false);
        window.set_child(Some(&drawing_area));

        // Permanently empty input region so the overlay is 100% click-through and touch-through.
        window.connect_map(|win| {
            if let Some(surface) = win.surface() {
                surface.set_input_region(&cairo::Region::create());
            }
        });
        window.connect_realize(|win| {
            if let Some(surface) = win.surface() {
                surface.set_input_region(&cairo::Region::create());
            }
        });

        let inner = Rc::new(RefCell::new(RippleInner {
            ripples: Vec::with_capacity(24),
            trails: HashMap::new(),
            accent_rgb: [235, 240, 255],
            ticking: false,
        }));

        let inner_draw = Rc::clone(&inner);
        drawing_area.set_draw_func(move |_, cr, width, height| {
            let w = width as f64;
            let h = height as f64;
            if w <= 1.0 || h <= 1.0 {
                return;
            }
            let now = Instant::now();
            let st = inner_draw.borrow();
            let (ar, ag, ab) = (
                st.accent_rgb[0] as f64 / 255.0,
                st.accent_rgb[1] as f64 / 255.0,
                st.accent_rgb[2] as f64 / 255.0,
            );
            let rr = (ar * 0.68 + 0.32).clamp(0.0, 1.0);
            let rg = (ag * 0.68 + 0.32).clamp(0.0, 1.0);
            let rb = (ab * 0.68 + 0.32).clamp(0.0, 1.0);

            for r in &st.ripples {
                let t = (now.duration_since(r.born).as_secs_f64() / RIPPLE_DURATION_SECS)
                    .clamp(0.0, 1.0);
                if t >= 1.0 {
                    continue;
                }
                let ease = 1.0 - (1.0 - t).powi(4);
                let fade = (1.0 - t).powi(2);
                let cx = r.x_norm * w;
                let cy = r.y_norm * h;
                let rad = 5.0 + r.max_radius * ease;

                // Soft radial inner wash
                let wash_alpha = if r.is_trail { 0.07 * fade } else { 0.16 * fade };
                let grad = cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, rad);
                grad.add_color_stop_rgba(0.0, rr, rg, rb, wash_alpha * 0.25);
                grad.add_color_stop_rgba(0.74, rr, rg, rb, wash_alpha);
                grad.add_color_stop_rgba(1.0, rr, rg, rb, 0.0);
                let _ = cr.set_source(&grad);
                cr.arc(cx, cy, rad, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();

                // Crisp expanding outer ripple ring (no central pointer dot)
                let ring_alpha = if r.is_trail { 0.36 * fade } else { 0.78 * fade };
                let ring_w = if r.is_trail {
                    1.25
                } else {
                    2.0 * (1.0 - 0.35 * t)
                };
                cr.set_source_rgba(rr, rg, rb, ring_alpha);
                cr.set_line_width(ring_w);
                cr.arc(cx, cy, rad, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
        });

        window.set_visible(false);

        Self {
            window,
            drawing_area,
            inner,
        }
    }

    /// Updates the ripple tint to match the active wallpaper accent color.
    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.inner.borrow_mut().accent_rgb = rgb;
    }

    /// Feeds a finger-down event at normalized `(x_norm, y_norm)`.
    pub fn on_touch_down(&self, slot: i32, x_norm: f64, y_norm: f64) {
        {
            let mut st = self.inner.borrow_mut();
            st.trails.insert(
                slot,
                TrailAnchor {
                    last_x: x_norm,
                    last_y: y_norm,
                },
            );
            st.ripples.push(Ripple {
                x_norm,
                y_norm,
                born: Instant::now(),
                max_radius: 40.0,
                is_trail: false,
            });
            if st.ripples.len() > 36 {
                let excess = st.ripples.len() - 36;
                st.ripples.drain(0..excess);
            }
        }
        self.ensure_animating();
    }

    /// Feeds a finger-move event at normalized `(x_norm, y_norm)`.
    pub fn on_touch_move(&self, slot: i32, x_norm: f64, y_norm: f64) {
        let w = self.drawing_area.width().max(1) as f64;
        let h = self.drawing_area.height().max(1) as f64;
        let spawned = {
            let mut st = self.inner.borrow_mut();
            let should_spawn = if let Some(anchor) = st.trails.get_mut(&slot) {
                let dist = ((x_norm - anchor.last_x) * w).hypot((y_norm - anchor.last_y) * h);
                if dist >= TRAIL_DISTANCE_PX {
                    anchor.last_x = x_norm;
                    anchor.last_y = y_norm;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if should_spawn {
                st.ripples.push(Ripple {
                    x_norm,
                    y_norm,
                    born: Instant::now(),
                    max_radius: 22.0,
                    is_trail: true,
                });
            }
            should_spawn
        };
        if spawned {
            self.ensure_animating();
        }
    }

    /// Feeds a finger-up event at normalized `(x_norm, y_norm)`.
    pub fn on_touch_up(&self, slot: i32, _x_norm: f64, _y_norm: f64) {
        self.inner.borrow_mut().trails.remove(&slot);
    }

    fn ensure_animating(&self) {
        if !self.window.is_visible() {
            self.window.set_visible(true);
            if let Some(surface) = self.window.surface() {
                surface.set_input_region(&cairo::Region::create());
            }
        }
        let mut st = self.inner.borrow_mut();
        if st.ticking {
            self.drawing_area.queue_draw();
            return;
        }
        st.ticking = true;
        drop(st);

        let inner_tick = Rc::clone(&self.inner);
        let win_tick = self.window.clone();
        self.drawing_area.add_tick_callback(move |area, _| {
            let now = Instant::now();
            let done = {
                let mut st = inner_tick.borrow_mut();
                st.ripples
                    .retain(|r| now.duration_since(r.born).as_secs_f64() < RIPPLE_DURATION_SECS);
                let empty = st.ripples.is_empty();
                if empty {
                    st.ticking = false;
                }
                empty
            };
            area.queue_draw();
            if done {
                win_tick.set_visible(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}
