use gtk::cairo;
use gtk::glib;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, GestureClick};
use rivet_core::config::AnimationMode;
use rivet_core::fluid::{AnchorOrigin, FluidContour, FluidSpec};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type CloseCallback = Box<dyn FnOnce()>;
type DismissSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenTriggerSource {
    Shortcut,
    EdgeDwell,
    Coordinated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerKeyboardPolicy {
    None,
    OnDemand,
    ExclusiveWhenOpen,
}

#[derive(Clone)]
pub struct FluidWidget {
    pub area: DrawingArea,
    contour: Rc<RefCell<FluidContour>>,
    anim_mode: Rc<Cell<AnimationMode>>,
    ticking: Rc<Cell<bool>>,
    content: Rc<RefCell<Option<gtk::Widget>>>,
    on_close_finished: Rc<RefCell<Option<CloseCallback>>>,
}

impl FluidWidget {
    pub fn new(spec: FluidSpec, view_w: i32, view_h: i32, anim_mode: AnimationMode) -> Self {
        let area = DrawingArea::new();
        area.set_content_width(view_w);
        area.set_content_height(view_h);
        area.set_hexpand(true);
        area.set_vexpand(true);

        let contour = Rc::new(RefCell::new(FluidContour::new(spec)));
        let anim = Rc::new(Cell::new(anim_mode));

        let contour_draw = contour.clone();
        let anim_draw = anim.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let st = contour_draw.borrow();
            let pts = st.sample_polygon(w as f64, h as f64);
            if pts.len() < 3 {
                return;
            }
            let alpha = st.surface_alpha(anim_draw.get());
            if alpha <= 0.0 {
                return;
            }
            cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
            cr.new_path();
            cr.move_to(pts[0].x, pts[0].y);
            for pt in &pts[1..] {
                cr.line_to(pt.x, pt.y);
            }
            cr.close_path();
            let _ = cr.fill();
        });

        Self {
            area,
            contour,
            anim_mode: anim,
            ticking: Rc::new(Cell::new(false)),
            content: Rc::new(RefCell::new(None)),
            on_close_finished: Rc::new(RefCell::new(None)),
        }
    }

    pub fn set_animation_mode(&self, mode: AnimationMode) {
        self.anim_mode.set(mode);
    }

    pub fn bind_content(&self, widget: &impl IsA<gtk::Widget>) {
        *self.content.borrow_mut() = Some(widget.clone().upcast());
    }

    pub fn open(&self) {
        self.on_close_finished.borrow_mut().take();
        let mode = self.anim_mode.get();
        self.contour.borrow_mut().start_open(mode);
        self.sync_content_opacity();
        self.area.queue_draw();
        if mode != AnimationMode::Off {
            self.ensure_ticking();
        }
    }

    pub fn close(&self, on_finished: impl FnOnce() + 'static) {
        let mode = self.anim_mode.get();
        self.contour.borrow_mut().start_close(mode);
        self.sync_content_opacity();
        self.area.queue_draw();
        if mode == AnimationMode::Off {
            on_finished();
            return;
        }
        *self.on_close_finished.borrow_mut() = Some(Box::new(on_finished));
        self.ensure_ticking();
    }

    fn sync_content_opacity(&self) {
        let opacity = self.contour.borrow().content_opacity();
        if let Some(widget) = self.content.borrow().as_ref() {
            widget.set_opacity(opacity);
        }
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let contour = self.contour.clone();
        let anim_mode = self.anim_mode.clone();
        let ticking = self.ticking.clone();
        let content = self.content.clone();
        let on_close_finished = self.on_close_finished.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (keep_going, opacity) = {
                let mut st = contour.borrow_mut();
                let keep = st.tick(frame_clock.frame_time(), anim_mode.get());
                (keep, st.content_opacity())
            };
            if let Some(c) = content.borrow().as_ref() {
                c.set_opacity(opacity);
            }
            widget.queue_draw();
            if keep_going {
                glib::ControlFlow::Continue
            } else {
                ticking.set(false);
                if let Some(on_finished) = on_close_finished.borrow_mut().take() {
                    on_finished();
                }
                glib::ControlFlow::Break
            }
        });
    }
}

/// Applies an input region matching the settled contour rect so transparent
/// headroom around the fluid surface passes pointer clicks through.
pub fn apply_settled_input_region(
    window: &ApplicationWindow,
    spec: FluidSpec,
    view_w: i32,
    view_h: i32,
) {
    let Some(surface) = window.surface() else {
        return;
    };
    let tw = spec.target_w.round() as i32;
    let th = spec.target_h.round() as i32;
    let (x, y) = match spec.origin {
        AnchorOrigin::BottomLeft => (0, (view_h - th).max(0)),
        AnchorOrigin::BottomRight => ((view_w - tw).max(0), (view_h - th).max(0)),
        AnchorOrigin::BottomCenter => (((view_w - tw) / 2).max(0), (view_h - th).max(0)),
        AnchorOrigin::TopCenter => (((view_w - tw) / 2).max(0), 0),
    };
    let rect = cairo::RectangleInt::new(x, y, tw, th);
    let region = cairo::Region::create_rectangle(&rect);
    surface.set_input_region(&region);
}

pub fn configure_layer_window(
    window: &ApplicationWindow,
    origin: AnchorOrigin,
    keyboard_policy: LayerKeyboardPolicy,
    namespace: &str,
) {
    window.set_decorated(false);
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
        if gtk4_layer_shell::is_supported() {
            window.init_layer_shell();
            window.set_layer(Layer::Overlay);
            // All corner/edge overlays weld to the physical monitor bezel by default (-1) so
            // App Finder and System Controls never float above a pinned Dock's exclusive zone.
            // Dock and Dynamic Island explicitly set a positive exclusive zone when pinned.
            window.set_exclusive_zone(-1);
            window.set_namespace(Some(namespace));
            match origin {
                AnchorOrigin::BottomLeft => {
                    window.set_anchor(Edge::Bottom, true);
                    window.set_anchor(Edge::Left, true);
                }
                AnchorOrigin::BottomRight => {
                    window.set_anchor(Edge::Bottom, true);
                    window.set_anchor(Edge::Right, true);
                }
                AnchorOrigin::BottomCenter => {
                    window.set_anchor(Edge::Bottom, true);
                }
                AnchorOrigin::TopCenter => {
                    window.set_anchor(Edge::Top, true);
                }
            }
            let mode = match keyboard_policy {
                LayerKeyboardPolicy::None => KeyboardMode::None,
                LayerKeyboardPolicy::OnDemand => KeyboardMode::OnDemand,
                LayerKeyboardPolicy::ExclusiveWhenOpen => KeyboardMode::Exclusive,
            };
            window.set_keyboard_mode(mode);
        }
    }
    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = (origin, keyboard_policy, namespace);
    }
}

/// Updates the Wayland layer-shell exclusive zone so Hyprland automatically resizes
/// tiled and maximized windows around pinned (non-auto-hiding) surfaces.
pub fn set_layer_exclusive_zone(window: &ApplicationWindow, zone: i32) {
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::LayerShell;
        if gtk4_layer_shell::is_supported() {
            window.set_exclusive_zone(zone);
        }
    }
    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = (window, zone);
    }
}

/// Dynamically updates a layer-shell window's keyboard interactivity (e.g. Dynamic Island sudo prompt).
pub fn set_layer_keyboard_mode(window: &ApplicationWindow, policy: LayerKeyboardPolicy) {
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{KeyboardMode, LayerShell};
        if gtk4_layer_shell::is_supported() {
            window.set_keyboard_mode(match policy {
                LayerKeyboardPolicy::None => KeyboardMode::None,
                LayerKeyboardPolicy::OnDemand => KeyboardMode::OnDemand,
                LayerKeyboardPolicy::ExclusiveWhenOpen => KeyboardMode::Exclusive,
            });
        }
    }
    #[cfg(not(feature = "layer-shell"))]
    let _ = (window, policy);
}

pub fn set_target_monitor(window: &ApplicationWindow, monitor: Option<&gtk::gdk::Monitor>) {
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::LayerShell;
        if gtk4_layer_shell::is_supported() && window.is_layer_window() {
            window.set_monitor(monitor);
        }
    }
    #[cfg(not(feature = "layer-shell"))]
    {
        let _ = (window, monitor);
    }
}

#[derive(Clone)]
pub struct BackdropCatcher {
    window: ApplicationWindow,
    on_dismiss: DismissSlot,
}

impl BackdropCatcher {
    pub fn new(app: &Application) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Backdrop")
            .decorated(false)
            .build();
        window.add_css_class("rivet-backdrop");

        let filler = gtk::Box::new(gtk::Orientation::Vertical, 0);
        filler.set_hexpand(true);
        filler.set_vexpand(true);
        filler.add_css_class("rivet-backdrop");
        window.set_child(Some(&filler));

        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
            if gtk4_layer_shell::is_supported() {
                window.init_layer_shell();
                window.set_layer(Layer::Top);
                window.set_exclusive_zone(-1);
                window.set_namespace(Some("rivet-backdrop"));
                window.set_anchor(Edge::Top, true);
                window.set_anchor(Edge::Bottom, true);
                window.set_anchor(Edge::Left, true);
                window.set_anchor(Edge::Right, true);
                window.set_keyboard_mode(KeyboardMode::None);
            }
        }

        let on_dismiss: DismissSlot = Rc::new(RefCell::new(None));
        let click = GestureClick::new();
        let cb_slot = on_dismiss.clone();
        click.connect_pressed(move |_, _, _, _| {
            let cb = cb_slot.borrow().clone();
            if let Some(dismiss) = cb {
                dismiss();
            }
        });
        window.add_controller(click);

        Self { window, on_dismiss }
    }

    pub fn show(&self, monitor: Option<&gtk::gdk::Monitor>, on_dismiss: Rc<dyn Fn()>) {
        *self.on_dismiss.borrow_mut() = Some(on_dismiss);
        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::LayerShell;
            if gtk4_layer_shell::is_supported() && self.window.is_layer_window() {
                self.window.set_monitor(monitor);
                self.window.present();
            }
        }
        #[cfg(not(feature = "layer-shell"))]
        {
            let _ = monitor;
        }
    }

    pub fn hide(&self) {
        self.on_dismiss.borrow_mut().take();
        if self.window.is_visible() {
            self.window.set_visible(false);
        }
    }
}
