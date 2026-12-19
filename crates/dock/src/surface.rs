use crate::model::DockModel;
use crate::physics::{DockPhysics, DockRenderFrame};
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, DropTarget, EventControllerMotion, GestureClick,
    GestureDrag,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::AnchorOrigin;
use rivet_dynamic_island::accent::IconAccentCache;
use rivet_services::compositor::WindowInfo;
use rivet_services::desktop::{AppRecord, load_applications};
use rivet_ui::fluid_surface::{LayerKeyboardPolicy, configure_layer_window};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

const SURFACE_WIDTH: i32 = 960;
const SURFACE_HEIGHT: i32 = 220;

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

#[derive(Default)]
struct DockHitRegions {
    dock_bar: Option<RectF>,
    preview_shelf: Option<RectF>,
    icons: Vec<(String, RectF)>,
    previews: Vec<(String, RectF)>, // (window_address, rect)
}

impl DockHitRegions {
    fn is_clickable(&self, x: f64, y: f64) -> bool {
        self.icons.iter().any(|(_, r)| r.contains(x, y))
            || self.previews.iter().any(|(_, r)| r.contains(x, y))
    }

    fn icon_at(&self, x: f64, y: f64) -> Option<String> {
        self.icons
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(k, _)| k.clone())
    }
}

type FocusWindowCallback = Rc<dyn Fn(String)>;

struct DockRuntime {
    model: DockModel,
    physics: DockPhysics,
    last_frame: DockRenderFrame,
    last_tick_us: Option<i64>,
    anim_mode: AnimationMode,
    accent_cache: IconAccentCache,
    desktop_apps: Vec<AppRecord>,
    hits: DockHitRegions,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    last_input_rects: Vec<(i32, i32, i32, i32)>,
    dragging_class: Option<String>,
    on_focus_window: Option<FocusWindowCallback>,
}

#[derive(Clone)]
pub struct DockSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<DockRuntime>>,
    ticking: Rc<Cell<bool>>,
}

impl DockSurface {
    pub fn mount(app: &Application, config: Rc<RefCell<RivetConfig>>) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Dock")
            .default_width(SURFACE_WIDTH)
            .default_height(SURFACE_HEIGHT)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::BottomCenter,
            LayerKeyboardPolicy::None,
            "rivet-dock",
        );

        let area = DrawingArea::new();
        area.set_content_width(SURFACE_WIDTH);
        area.set_content_height(SURFACE_HEIGHT);
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let mut physics = DockPhysics::new();
        let initial_model = DockModel::default();
        let last_frame = physics.step(&initial_model, SURFACE_WIDTH as f64, 1.0 / 60.0, anim_mode);

        let runtime = Rc::new(RefCell::new(DockRuntime {
            model: initial_model,
            physics,
            last_frame,
            last_tick_us: None,
            anim_mode,
            accent_cache: IconAccentCache::default(),
            desktop_apps: load_applications(),
            hits: DockHitRegions::default(),
            pointer_xy: None,
            pointer_cursor: false,
            last_input_rects: Vec::new(),
            dragging_class: None,
            on_focus_window: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            let mut hits = DockHitRegions::default();
            let DockRuntime {
                ref model,
                ref last_frame,
                pointer_xy,
                ref desktop_apps,
                ref mut accent_cache,
                ..
            } = *rt;
            draw_dock_and_previews(
                cr,
                w as f64,
                h as f64,
                model,
                last_frame,
                pointer_xy,
                desktop_apps,
                accent_cache,
                &mut hits,
            );
            rt.hits = hits;
        });

        let handle = Self {
            window,
            area: area.clone(),
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
        };

        // 1. Hover: show window previews above hovered app icon & auto-hide on leave.
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_enter(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                rt.model.hovered_surface = true;
                if let Some(icon) = rt.hits.icon_at(x, y) {
                    rt.model.hovered_class = Some(icon);
                }
                let clickable = rt.hits.is_clickable(x, y);
                let cursor_changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if cursor_changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.wake();
            });
        }
        {
            let h = handle.clone();
            motion.connect_motion(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let on_bar = rt.hits.dock_bar.is_some_and(|r| r.contains(x, y));
                let on_preview = rt.hits.preview_shelf.is_some_and(|r| r.contains(x, y));
                let hovered_icon = rt.hits.icon_at(x, y);

                let prev_hov = rt.model.hovered_class.clone();
                if let Some(icon) = hovered_icon {
                    rt.model.hovered_class = Some(icon);
                } else if !on_preview && on_bar {
                    rt.model.hovered_class = None;
                }
                let hov_changed = rt.model.hovered_class != prev_hov;

                let clickable = rt.hits.is_clickable(x, y);
                let cursor_changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);

                if cursor_changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                if hov_changed {
                    h.wake();
                } else if on_preview || cursor_changed {
                    h.area.queue_draw();
                }
            });
        }
        {
            let h = handle.clone();
            motion.connect_leave(move |_| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = None;
                rt.model.hovered_surface = false;
                rt.model.hovered_class = None;
                rt.model.open = false;
                rt.dragging_class = None;
                let cursor_changed = rt.pointer_cursor;
                rt.pointer_cursor = false;
                drop(rt);
                if cursor_changed {
                    h.area.set_cursor_from_name(None);
                }
                h.wake();
            });
        }
        area.add_controller(motion);

        // 2. Click: focus preview window or focus app's most-recent window.
        let click = GestureClick::new();
        {
            let h = handle.clone();
            click.connect_pressed(move |_, _, x, y| {
                let (target_addr, clicked_preview) = {
                    let rt = h.runtime.borrow();
                    if let Some((addr, _)) = rt
                        .hits
                        .previews
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                    {
                        (Some(addr.clone()), true)
                    } else if let Some(class_key) = rt.hits.icon_at(x, y) {
                        let addr = rt
                            .model
                            .slots
                            .iter()
                            .find(|s| s.class_key == class_key)
                            .and_then(|s| s.windows.first())
                            .map(|w| w.address.clone());
                        (addr, false)
                    } else {
                        (None, false)
                    }
                };
                if let Some(addr) = target_addr {
                    let cb = h.runtime.borrow().on_focus_window.clone();
                    if let Some(f) = cb {
                        f(addr);
                    }
                    if clicked_preview {
                        h.close();
                    }
                }
            });
        }
        area.add_controller(click);

        // 3. Drag-to-reorder running application icons.
        let drag = GestureDrag::new();
        {
            let h = handle.clone();
            drag.connect_drag_begin(move |_, start_x, start_y| {
                let mut rt = h.runtime.borrow_mut();
                rt.dragging_class = rt.hits.icon_at(start_x, start_y);
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_update(move |gesture, off_x, off_y| {
                if let Some((sx, sy)) = gesture.start_point() {
                    let cur_x = sx + off_x;
                    let cur_y = sy + off_y;
                    let mut rt = h.runtime.borrow_mut();
                    if let Some(dragged) = rt.dragging_class.clone()
                        && let Some(target) = rt.hits.icon_at(cur_x, cur_y)
                        && rt.model.reorder_app(&dragged, &target)
                    {
                        drop(rt);
                        h.wake();
                    }
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_end(move |_, _, _| {
                h.runtime.borrow_mut().dragging_class = None;
            });
        }
        area.add_controller(drag);

        // 4. Wayland External File Drag-and-Drop onto any app icon (PRD §8).
        let drop_target = DropTarget::new(gtk::gio::File::static_type(), gdk::DragAction::COPY);
        {
            let h = handle.clone();
            drop_target.connect_motion(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                let icon = rt.hits.icon_at(x, y);
                let changed = rt.model.drop_target_class != icon;
                rt.model.drop_target_class = icon.clone();
                drop(rt);
                if changed {
                    h.area.queue_draw();
                }
                if icon.is_some() {
                    gdk::DragAction::COPY
                } else {
                    gdk::DragAction::empty()
                }
            });
        }
        {
            let h = handle.clone();
            drop_target.connect_leave(move |_| {
                h.runtime.borrow_mut().model.drop_target_class = None;
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            drop_target.connect_drop(move |_, value, x, y| {
                let Ok(file) = value.get::<gtk::gio::File>() else {
                    return false;
                };
                let (target_class, apps) = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.model.drop_target_class = None;
                    (rt.hits.icon_at(x, y), rt.desktop_apps.clone())
                };
                if let Some(class_key) = target_class {
                    open_files_with_app(&class_key, &apps, &[file]);
                    h.close();
                    true
                } else {
                    false
                }
            });
        }
        area.add_controller(drop_target);

        handle
    }

    pub fn set_focus_window_handler(&self, handler: impl Fn(String) + 'static) {
        self.runtime.borrow_mut().on_focus_window = Some(Rc::new(handler));
    }

    pub fn update_windows(&self, windows: Vec<WindowInfo>) {
        let should_wake = {
            let mut rt = self.runtime.borrow_mut();
            let DockRuntime {
                ref mut model,
                ref desktop_apps,
                ref mut accent_cache,
                ..
            } = *rt;
            model.update_windows(windows, |class_key| {
                let icon_hint = resolve_icon_hint(class_key, desktop_apps);
                accent_cache.resolve(class_key, &icon_hint).accent_rgb
            });
            model.open || self.window.is_visible()
        };
        if should_wake {
            self.wake();
        }
    }

    pub fn is_open(&self) -> bool {
        self.runtime.borrow().model.open
    }

    pub fn open(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            if rt.model.slots.is_empty() {
                return;
            }
            rt.model.open = true;
        }
        self.wake();
    }

    pub fn close(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.model.open = false;
            rt.model.hovered_class = None;
            rt.model.drop_target_class = None;
        }
        self.wake();
    }

    pub fn toggle(&self) {
        if self.is_open() {
            self.close();
        } else {
            self.open();
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.runtime.borrow_mut().anim_mode = cfg.animation_mode;
        self.area.queue_draw();
    }

    fn wake(&self) {
        if !self.window.is_visible() {
            self.window.present();
        }
        self.area.queue_draw();
        self.ensure_ticking();
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let runtime = self.runtime.clone();
        let ticking = self.ticking.clone();
        let window = self.window.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (visible, keep_ticking, region_rects) = {
                let mut rt = runtime.borrow_mut();
                let now_us = frame_clock.frame_time();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let anim = rt.anim_mode;
                let model_copy = rt.model.clone();
                let frame = rt
                    .physics
                    .step(&model_copy, SURFACE_WIDTH as f64, dt, anim);

                // Tight dynamic input region (dock bar + preview shelf if hovered).
                let cx = SURFACE_WIDTH as f64 * 0.5;
                let vh = SURFACE_HEIGHT as f64;
                let mut raw_rects: Vec<(i32, i32, i32, i32)> = Vec::new();
                if frame.dock_h >= 2.0 {
                    let dx = (cx - frame.dock_w * 0.5 - 16.0).floor().max(0.0) as i32;
                    let dy = (vh - frame.dock_h - 6.0).floor().max(0.0) as i32;
                    let dw = (frame.dock_w + 32.0).ceil() as i32;
                    let dh = (frame.dock_h + 6.0).ceil() as i32;
                    raw_rects.push((dx, dy, dw, dh));
                }
                if frame.preview_alpha > 0.05
                    && let Some(shelf) = rt.hits.preview_shelf
                {
                    raw_rects.push((
                        shelf.x.floor().max(0.0) as i32,
                        shelf.y.floor().max(0.0) as i32,
                        shelf.w.ceil() as i32,
                        (shelf.h + 18.0).ceil() as i32, // bridge pointer gap smoothly to dock bar
                    ));
                }
                let changed = rt.last_input_rects != raw_rects;
                if changed {
                    rt.last_input_rects = raw_rects.clone();
                }
                rt.last_frame = frame;
                (
                    rt.last_frame.visible,
                    rt.last_frame.keep_ticking,
                    changed.then_some(raw_rects),
                )
            };

            if let Some(raw_rects) = region_rects
                && let Some(surface) = window.surface()
            {
                let region = cairo::Region::create();
                for (rx, ry, rw, rh) in raw_rects {
                    let _ = region.union_rectangle(&cairo::RectangleInt::new(rx, ry, rw, rh));
                }
                surface.set_input_region(&region);
            }

            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                runtime.borrow_mut().last_tick_us = None;
                ticking.set(false);
                if !visible {
                    let win = window.clone();
                    glib::idle_add_local_once(move || {
                        win.set_visible(false);
                    });
                }
                glib::ControlFlow::Break
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dock_and_previews(
    cr: &cairo::Context,
    view_w: f64,
    view_h: f64,
    model: &DockModel,
    frame: &DockRenderFrame,
    pointer_xy: Option<(f64, f64)>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    hits: &mut DockHitRegions,
) {
    if !frame.visible || frame.dock_alpha <= 0.01 {
        return;
    }

    let cx = view_w * 0.5;
    let dock_w = frame.dock_w;
    let dock_h = frame.dock_h;
    let dock_x = (cx - dock_w * 0.5).round();
    let dock_y = (view_h - dock_h).round();
    let (ar, ag, ab) = frame.accent_rgb;

    // 1. Bottom-bezel welded AMOLED black dock membrane with concave bottom shoulders.
    if dock_h >= 2.0 {
        hits.dock_bar = Some(RectF {
            x: dock_x - 14.0,
            y: dock_y - 6.0,
            w: dock_w + 28.0,
            h: dock_h + 6.0,
        });

        cr.save().ok();
        bottom_dock_path(cr, dock_x, view_h, dock_w, dock_h);
        cr.set_source_rgba(0.0, 0.0, 0.0, frame.dock_alpha);
        let _ = cr.fill();

        // Subtle dominant active-app accent top rim inside the AMOLED dock.
        bottom_dock_path(cr, dock_x, view_h, dock_w, dock_h);
        cr.clip();
        let top_glow = cairo::LinearGradient::new(cx, dock_y, cx, dock_y + 24.0);
        top_glow.add_color_stop_rgba(0.0, ar, ag, ab, 0.16 * frame.dock_alpha);
        top_glow.add_color_stop_rgba(1.0, ar, ag, ab, 0.0);
        let _ = cr.set_source(&top_glow);
        cr.rectangle(dock_x, dock_y, dock_w, 24.0);
        let _ = cr.fill();

        // Draw every running app icon (active app centered & enlarged).
        let content_alpha = ((dock_h - 18.0) / 36.0).clamp(0.0, 1.0) * frame.dock_alpha;
        if content_alpha > 0.02 {
            for icon in &frame.icons {
                let ix = (icon.cx - icon.size * 0.5).round();
                let iy = (dock_y + (dock_h - icon.size) * 0.5 - if icon.is_active { 2.0 } else { 0.0 })
                    .round();
                let rect = RectF {
                    x: ix - 4.0,
                    y: iy - 4.0,
                    w: icon.size + 8.0,
                    h: icon.size + 8.0,
                };
                hits.icons.push((icon.class_key.clone(), rect));

                let is_drop = model.drop_target_class.as_deref() == Some(icon.class_key.as_str());
                let is_hov = model.hovered_class.as_deref() == Some(icon.class_key.as_str());

                // Accent highlight ring for drop target or hovered icon.
                if is_drop || is_hov {
                    let r = (icon.size * 0.24).clamp(8.0, 14.0);
                    rounded_rect_path(cr, ix - 3.0, iy - 3.0, icon.size + 6.0, icon.size + 6.0, r);
                    cr.set_source_rgba(
                        ar,
                        ag,
                        ab,
                        (if is_drop { 0.55 } else { 0.22 }) * content_alpha,
                    );
                    let _ = cr.fill();
                }

                let icon_hint = resolve_icon_hint(&icon.class_key, desktop_apps);
                let resolved = cache.resolve(&icon.class_key, &icon_hint);
                draw_app_icon(
                    cr,
                    resolved.pixbuf.as_ref(),
                    &icon.class_key,
                    ix,
                    iy,
                    icon.size,
                    resolved.accent_rgb,
                    content_alpha,
                );

                // Dominant accent indicator pill directly under the enlarged active center app.
                if icon.is_active {
                    let pill_w = 22.0;
                    let pill_h = 3.2;
                    let px = (icon.cx - pill_w * 0.5).round();
                    let py = (view_h - 7.0).round();
                    pill_path(cr, px, py, pill_w, pill_h);
                    cr.set_source_rgba(ar, ag, ab, 0.96 * content_alpha);
                    let _ = cr.fill();
                } else {
                    // Subtle dot under flanking running apps (2 dots if multi-window).
                    let win_count = model
                        .slots
                        .iter()
                        .find(|s| s.class_key == icon.class_key)
                        .map(|s| s.windows.len())
                        .unwrap_or(1);
                    let py = (view_h - 6.0).round();
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * content_alpha);
                    if win_count > 1 {
                        cr.arc(icon.cx - 3.2, py, 1.7, 0.0, 2.0 * PI);
                        let _ = cr.fill();
                        cr.arc(icon.cx + 3.2, py, 1.7, 0.0, 2.0 * PI);
                        let _ = cr.fill();
                    } else {
                        cr.arc(icon.cx, py, 1.7, 0.0, 2.0 * PI);
                        let _ = cr.fill();
                    }
                }
            }
        }
        cr.restore().ok();
    }

    // 2. Hover Window Previews shelf directly above the hovered app icon (PRD §8).
    if frame.preview_alpha > 0.03
        && let Some(ref hov_class) = model.hovered_class
        && let Some(group) = model.slots.iter().find(|s| &s.class_key == hov_class)
        && let Some(icon_frame) = frame.icons.iter().find(|i| &i.class_key == hov_class)
    {
        let p_alpha = frame.preview_alpha * frame.dock_alpha;
        let card_w = 188.0;
        let card_h = 84.0;
        let gap = 10.0;
        let max_cards = group.windows.len().min(4);
        let shelf_w = max_cards as f64 * card_w + (max_cards.saturating_sub(1)) as f64 * gap + 20.0;
        let shelf_h = card_h + 20.0;
        let shelf_x = (icon_frame.cx - shelf_w * 0.5)
            .clamp(12.0, view_w - shelf_w - 12.0)
            .round();
        let shelf_y = (dock_y - shelf_h - 12.0).max(8.0).round();

        hits.preview_shelf = Some(RectF {
            x: shelf_x,
            y: shelf_y,
            w: shelf_w,
            h: shelf_h,
        });

        cr.save().ok();
        rounded_rect_path(cr, shelf_x, shelf_y, shelf_w, shelf_h, 16.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.98 * p_alpha);
        let _ = cr.fill();

        rounded_rect_path(cr, shelf_x + 0.5, shelf_y + 0.5, shelf_w - 1.0, shelf_h - 1.0, 16.0);
        cr.set_source_rgba(
            group.accent_rgb.0,
            group.accent_rgb.1,
            group.accent_rgb.2,
            0.30 * p_alpha,
        );
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        let icon_hint = resolve_icon_hint(&group.class_key, desktop_apps);
        let resolved = cache.resolve(&group.class_key, &icon_hint);
        for (idx, win) in group.windows.iter().take(max_cards).enumerate() {
            let cx_card = (shelf_x + 10.0 + idx as f64 * (card_w + gap)).round();
            let cy_card = (shelf_y + 10.0).round();
            let card_rect = RectF {
                x: cx_card,
                y: cy_card,
                w: card_w,
                h: card_h,
            };
            hits.previews.push((win.address.clone(), card_rect));
            let hovered = pointer_xy.is_some_and(|(px, py)| card_rect.contains(px, py));

            rounded_rect_path(cr, cx_card, cy_card, card_w, card_h, 11.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, (if hovered { 0.14 } else { 0.07 }) * p_alpha);
            let _ = cr.fill();

            if win.focus_history_id == 0 {
                rounded_rect_path(
                    cr,
                    cx_card + 0.5,
                    cy_card + 0.5,
                    card_w - 1.0,
                    card_h - 1.0,
                    11.0,
                );
                cr.set_source_rgba(
                    group.accent_rgb.0,
                    group.accent_rgb.1,
                    group.accent_rgb.2,
                    0.75 * p_alpha,
                );
                cr.set_line_width(1.2);
                let _ = cr.stroke();
            }

            // App icon + Workspace badge + Window title inside preview card.
            draw_app_icon(
                cr,
                resolved.pixbuf.as_ref(),
                &group.class_key,
                cx_card + 10.0,
                cy_card + 10.0,
                22.0,
                resolved.accent_rgb,
                p_alpha,
            );
            draw_pango_text(
                cr,
                &group.display_name,
                cx_card + 38.0,
                cy_card + 13.0,
                card_w - 78.0,
                "Inter SemiBold 8.5",
                pango::Alignment::Left,
                (0.70, 0.70, 0.76, p_alpha),
            );
            // Workspace badge pill in top-right of preview card.
            let ws_x = cx_card + card_w - 30.0;
            let ws_y = cy_card + 11.0;
            pill_path(cr, ws_x, ws_y, 20.0, 18.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * p_alpha);
            let _ = cr.fill();
            draw_pango_text(
                cr,
                &win.workspace_name,
                ws_x,
                ws_y + 2.0,
                20.0,
                "Inter SemiBold 8",
                pango::Alignment::Center,
                (0.92, 0.92, 0.96, p_alpha),
            );

            // Crisp window title (up to 2 lines).
            let title_text = if win.title.trim().is_empty() {
                group.display_name.as_str()
            } else {
                win.title.as_str()
            };
            draw_pango_multiline(
                cr,
                title_text,
                cx_card + 10.0,
                cy_card + 40.0,
                card_w - 20.0,
                "Inter Medium 9",
                (0.97, 0.97, 0.99, p_alpha),
            );
        }
        cr.restore().ok();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_app_icon(
    cr: &cairo::Context,
    pixbuf: Option<&Pixbuf>,
    class_key: &str,
    x: f64,
    y: f64,
    size: f64,
    accent: (f64, f64, f64),
    alpha: f64,
) {
    let r = (size * 0.24).clamp(6.0, 13.0);
    cr.save().ok();
    rounded_rect_path(cr, x, y, size, size, r);
    cr.clip();
    if let Some(pb) = pixbuf {
        let sx = size / pb.width().max(1) as f64;
        let sy = size / pb.height().max(1) as f64;
        cr.translate(x, y);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(alpha);
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.92 * alpha);
        let _ = cr.paint();
        let initial = class_key
            .chars()
            .next()
            .unwrap_or('•')
            .to_ascii_uppercase()
            .to_string();
        draw_pango_text(
            cr,
            &initial,
            x,
            y + (size - 18.0) * 0.5,
            size,
            "Inter Bold 12",
            pango::Alignment::Center,
            (0.0, 0.0, 0.0, alpha),
        );
    }
    cr.restore().ok();
}

/// Bottom-edge screen-welded AMOLED dock with smooth concave bottom shoulders and rounded top corners.
fn bottom_dock_path(cr: &cairo::Context, x: f64, bottom_y: f64, w: f64, h: f64) {
    let top_y = bottom_y - h;
    let tr = (h * 0.34).min(w * 0.35).clamp(2.0, 24.0);
    let sr = (h * 0.26).clamp(0.0, 14.0);

    cr.new_sub_path();
    cr.move_to(x - sr, bottom_y);
    cr.curve_to(x, bottom_y, x, bottom_y - sr * 0.4, x, bottom_y - sr);
    cr.line_to(x, (top_y + tr).min(bottom_y - sr));
    cr.arc(x + tr, top_y + tr, tr, PI, 3.0 * FRAC_PI_2);
    cr.line_to((x + w - tr).max(x + tr), top_y);
    cr.arc(x + w - tr, top_y + tr, tr, -FRAC_PI_2, 0.0);
    cr.line_to(x + w, bottom_y - sr);
    cr.curve_to(x + w, bottom_y - sr * 0.4, x + w, bottom_y, x + w + sr, bottom_y);
    cr.close_path();
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(1.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn pill_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = (h * 0.5).min(w * 0.5);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, FRAC_PI_2);
    cr.arc(x + r, y + r, r, FRAC_PI_2, 3.0 * FRAC_PI_2);
    cr.close_path();
}

thread_local! {
    static CRISP_FONT_OPTS: cairo::FontOptions = {
        let mut opts = cairo::FontOptions::new().expect("cairo font options");
        opts.set_antialias(cairo::Antialias::Gray);
        opts.set_hint_style(cairo::HintStyle::Full);
        opts.set_hint_metrics(cairo::HintMetrics::On);
        opts
    };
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
    CRISP_FONT_OPTS.with(|opts| {
        pangocairo::functions::context_set_font_options(&layout.context(), Some(opts));
    });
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

#[allow(clippy::too_many_arguments)]
fn draw_pango_multiline(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    max_w: f64,
    font_desc: &str,
    rgba: (f64, f64, f64, f64),
) {
    let layout = pangocairo::functions::create_layout(cr);
    CRISP_FONT_OPTS.with(|opts| {
        pangocairo::functions::context_set_font_options(&layout.context(), Some(opts));
    });
    layout.set_font_description(Some(&pango::FontDescription::from_string(font_desc)));
    layout.set_text(text);
    layout.set_width((max_w.round() * pango::SCALE as f64) as i32);
    layout.set_height(-2); // Up to 2 wrapped lines with clean ellipsis
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_wrap(pango::WrapMode::WordChar);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
}

fn resolve_icon_hint(class_key: &str, apps: &[AppRecord]) -> String {
    let lower = class_key.trim().to_ascii_lowercase();
    let short = lower.rsplit('.').next().unwrap_or(&lower);

    // 1. Direct match against installed .desktop records (id, icon name, or app name).
    for app in apps {
        let id = app
            .id
            .trim_end_matches(".desktop")
            .to_ascii_lowercase();
        let name_compact: String = app
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let icon_lower = app
            .icon
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase();

        let matched = id == lower
            || id == short
            || name_compact == short
            || icon_lower == lower
            || icon_lower == short
            || (short == "vscode" && (id.contains("code") || icon_lower.contains("vscode") || icon_lower.contains("visual-studio-code")))
            || (lower.starts_with("brave") && (id.contains("brave") || icon_lower.contains("brave")));
        if matched && let Some(ref ic) = app.icon && !ic.trim().is_empty() {
            return ic.clone();
        }
    }

    // 2. Fallback common reverse-DNS aliases.
    match short {
        "vscode" | "code-oss" | "code" => "visual-studio-code".into(),
        _ if lower.starts_with("brave") => "brave-browser".into(),
        _ => short.to_string(),
    }
}

fn open_files_with_app(class_key: &str, apps: &[AppRecord], files: &[gtk::gio::File]) {
    if let Some(app) = apps.iter().find(|a| {
        let id = a.id.trim_end_matches(".desktop").to_ascii_lowercase();
        let name = a.name.to_ascii_lowercase();
        id == class_key || id.contains(class_key) || name == class_key
    }) && let Some(info) = gtk::gio::DesktopAppInfo::from_filename(&app.desktop_file)
    {
        let _ = info.launch(files, None::<&gtk::gio::AppLaunchContext>);
        return;
    }

    let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.path()).collect();
    if paths.is_empty() {
        return;
    }
    let mut cmd = Command::new(class_key);
    for path in paths {
        cmd.arg(path);
    }
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}
