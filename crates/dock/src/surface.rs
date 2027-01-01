use crate::model::{DockAppGroup, DockModel, classes_match, normalize_class};
use crate::physics::{ADD_BTN_SIZE, DockPhysics, DockRenderFrame};
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, DropTarget, EventControllerMotion,
    EventControllerScroll, EventControllerScrollFlags, GestureClick, GestureDrag,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::AnchorOrigin;
use rivet_core::state::{DockState, PinnedDockApp};
use rivet_dynamic_island::accent::IconAccentCache;
use rivet_services::compositor::WindowInfo;
use rivet_services::desktop::{AppRecord, load_applications};
use rivet_ui::fluid_surface::{
    LayerKeyboardPolicy, configure_layer_window, set_layer_exclusive_zone,
};
use rivet_ui::liquid_glass::{
    BgPixelBuffer, HollowGlassParams, InnerLight, draw_hollow_liquid_glass_pill_with_lights,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

const SURFACE_WIDTH: i32 = 960;
const SURFACE_HEIGHT: i32 = 340;
const PICKER_W: f64 = 472.0;
const PICKER_H: f64 = 236.0;
const PICKER_COLS: usize = 4;
const PICKER_CELL_H: f64 = 66.0;
const PICKER_HEADER_H: f64 = 36.0;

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
    picker_shelf: Option<RectF>,
    add_button: Option<RectF>,
    pin_button: Option<(String, RectF)>,
    icons: Vec<(String, RectF)>,
    previews: Vec<(String, RectF)>,    // (window_address, rect)
    picker_items: Vec<(usize, RectF)>, // (desktop_apps index, rect)
}

impl DockHitRegions {
    fn is_clickable(&self, x: f64, y: f64) -> bool {
        self.add_button.is_some_and(|r| r.contains(x, y))
            || self
                .pin_button
                .as_ref()
                .is_some_and(|(_, r)| r.contains(x, y))
            || self.icons.iter().any(|(_, r)| r.contains(x, y))
            || self.previews.iter().any(|(_, r)| r.contains(x, y))
            || self.picker_items.iter().any(|(_, r)| r.contains(x, y))
    }

    fn icon_at(&self, x: f64, y: f64) -> Option<String> {
        self.icons
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(k, _)| k.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DockAction {
    FocusOrRestore(String),
    Minimize(String),
}

type DockActionCallback = Rc<dyn Fn(DockAction)>;

struct DockRuntime {
    model: DockModel,
    physics: DockPhysics,
    last_frame: DockRenderFrame,
    last_tick_us: Option<i64>,
    anim_mode: AnimationMode,
    auto_hide: bool,
    fullscreen_active: bool,
    accent_cache: IconAccentCache,
    desktop_apps: Vec<AppRecord>,
    thumbnails: HashMap<String, cairo::ImageSurface>,
    wallpaper_path: Option<PathBuf>,
    cached_bg: Option<(i32, i32, BgPixelBuffer)>,
    hits: DockHitRegions,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    last_input_rects: Vec<(i32, i32, i32, i32)>,
    dragging_class: Option<String>,
    on_action: Option<DockActionCallback>,
}

impl DockRuntime {
    fn save_pinned(&self) {
        let state = DockState {
            pinned: self.model.pinned.clone(),
        };
        if let Err(err) = state.save() {
            eprintln!("Rivet Dock: failed to save pinned apps: {err}");
        }
    }

    fn toggle_pin_by_class(&mut self, class_key: &str) {
        let already_pinned = self.model.is_pinned(class_key);
        let DockRuntime {
            ref mut model,
            ref desktop_apps,
            ref mut accent_cache,
            ..
        } = *self;
        if already_pinned {
            model.unpin_app(class_key, |k, hint| {
                let h = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(k, desktop_apps));
                accent_cache.resolve(k, &h).accent_rgb
            });
        } else {
            let entry = build_pinned_from_class(class_key, &model.slots, desktop_apps);
            model.pin_app(entry, |k, hint| {
                let h = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(k, desktop_apps));
                accent_cache.resolve(k, &h).accent_rgb
            });
        }
        self.save_pinned();
    }

    fn toggle_pin_by_desktop_idx(&mut self, idx: usize) {
        let Some(app) = self.desktop_apps.get(idx).cloned() else {
            return;
        };
        let key = desktop_app_class_key(&app);
        let already_pinned = self.model.pinned.iter().any(|p| {
            p.desktop_id.as_deref() == Some(app.id.as_str()) || classes_match(&p.class_key, &key)
        });
        let DockRuntime {
            ref mut model,
            ref desktop_apps,
            ref mut accent_cache,
            ..
        } = *self;
        if already_pinned {
            let match_key = model
                .pinned
                .iter()
                .find(|p| {
                    p.desktop_id.as_deref() == Some(app.id.as_str())
                        || classes_match(&p.class_key, &key)
                })
                .map(|p| p.class_key.clone())
                .unwrap_or(key);
            model.unpin_app(&match_key, |k, hint| {
                let h = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(k, desktop_apps));
                accent_cache.resolve(k, &h).accent_rgb
            });
        } else {
            let entry = PinnedDockApp {
                class_key: key.clone(),
                desktop_id: Some(app.id.clone()),
                display_name: app.name.clone(),
                icon_hint: app.icon.clone().unwrap_or(key),
            };
            model.pin_app(entry, |k, hint| {
                let h = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(k, desktop_apps));
                accent_cache.resolve(k, &h).accent_rgb
            });
        }
        self.save_pinned();
    }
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

        let (anim_mode, auto_hide) = {
            let cfg = config.borrow();
            (cfg.animation_mode, cfg.dock.auto_hide)
        };
        set_layer_exclusive_zone(&window, if auto_hide { -1 } else { 74 });
        let desktop_apps = load_applications();
        let mut accent_cache = IconAccentCache::default();
        let mut initial_model = DockModel::default();
        if !auto_hide {
            initial_model.open = true;
        }
        let saved = DockState::load();
        if !saved.pinned.is_empty() {
            initial_model.set_pinned(saved.pinned, |k, hint| {
                let h = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(k, &desktop_apps));
                accent_cache.resolve(k, &h).accent_rgb
            });
        }

        let mut physics = DockPhysics::new();
        let last_frame = physics.step(&initial_model, SURFACE_WIDTH as f64, 1.0 / 60.0, anim_mode);

        let runtime = Rc::new(RefCell::new(DockRuntime {
            model: initial_model,
            physics,
            last_frame,
            last_tick_us: None,
            anim_mode,
            auto_hide,
            fullscreen_active: false,
            accent_cache,
            desktop_apps,
            thumbnails: HashMap::new(),
            wallpaper_path: None,
            cached_bg: None,
            hits: DockHitRegions::default(),
            pointer_xy: None,
            pointer_cursor: false,
            last_input_rects: Vec::new(),
            dragging_class: None,
            on_action: None,
        }));

        let rt_draw = runtime.clone();
        let win_draw = window.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            let needs_glass_bg =
                rt.last_frame.preview_alpha > 0.03 || rt.last_frame.picker_alpha > 0.03;
            if needs_glass_bg && let Some(ref wall_path) = rt.wallpaper_path {
                let (mon_w, mon_h) = win_draw
                    .surface()
                    .and_then(|s| s.display().monitor_at_surface(&s))
                    .map(|m| {
                        let g = m.geometry();
                        (g.width().max(w), g.height().max(h))
                    })
                    .unwrap_or((1920.max(w), 1080.max(h)));
                let needs_rebuild = match rt.cached_bg {
                    Some((cw, ch, _)) => cw != mon_w || ch != mon_h,
                    None => true,
                };
                if needs_rebuild {
                    let rx = (mon_w - w) / 2;
                    let ry = mon_h - h;
                    rt.cached_bg =
                        BgPixelBuffer::from_wallpaper_region(wall_path, mon_w, mon_h, rx, ry, w, h)
                            .map(|buf| (mon_w, mon_h, buf));
                }
            }
            let mut hits = DockHitRegions::default();
            let DockRuntime {
                ref model,
                ref last_frame,
                pointer_xy,
                ref desktop_apps,
                ref mut accent_cache,
                ref thumbnails,
                ref cached_bg,
                ..
            } = *rt;
            let dock_bg = cached_bg.as_ref().map(|(_, _, b)| b);
            draw_dock_and_shelves(
                cr,
                w as f64,
                h as f64,
                model,
                last_frame,
                pointer_xy,
                desktop_apps,
                accent_cache,
                thumbnails,
                dock_bg,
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

        // 1. Hover: show window previews / favourite tooltip above icon & auto-hide on leave.
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_enter(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                rt.model.hovered_surface = true;
                if !rt.model.picker_open
                    && let Some(icon) = rt.hits.icon_at(x, y)
                {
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
                let on_picker = rt.hits.picker_shelf.is_some_and(|r| r.contains(x, y));
                let hovered_icon = rt.hits.icon_at(x, y);

                let prev_hov = rt.model.hovered_class.clone();
                if !rt.model.picker_open {
                    if let Some(icon) = hovered_icon {
                        rt.model.hovered_class = Some(icon);
                    } else if !on_preview && on_bar {
                        rt.model.hovered_class = None;
                    }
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
                } else if on_preview || on_picker || cursor_changed {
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
                rt.model.picker_open = false;
                rt.model.open = !rt.auto_hide;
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

        // 2. Scroll wheel for the Add Favourite Apps picker shelf.
        let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        {
            let h = handle.clone();
            scroll.connect_scroll(move |_, _, dy| {
                let mut rt = h.runtime.borrow_mut();
                if !rt.model.picker_open {
                    return glib::Propagation::Proceed;
                }
                let max_scroll = picker_max_scroll(rt.desktop_apps.len());
                rt.model.picker_scroll =
                    (rt.model.picker_scroll + dy * 46.0).clamp(0.0, max_scroll);
                drop(rt);
                h.area.queue_draw();
                glib::Propagation::Stop
            });
        }
        area.add_controller(scroll);

        // 3. Click (left-click: focus/launch/picker/pin-pill; right-click on icon: toggle pin).
        let click = GestureClick::new();
        click.set_button(0);
        {
            let h = handle.clone();
            click.connect_pressed(move |gesture, _, x, y| {
                let button = gesture.current_button();
                if button == gdk::BUTTON_SECONDARY {
                    let target_class = h.runtime.borrow().hits.icon_at(x, y);
                    if let Some(class_key) = target_class {
                        h.runtime.borrow_mut().toggle_pin_by_class(&class_key);
                        h.wake();
                    }
                    return;
                }
                if button != gdk::BUTTON_PRIMARY {
                    return;
                }

                // Check `+` button.
                let hit_add = h
                    .runtime
                    .borrow()
                    .hits
                    .add_button
                    .is_some_and(|r| r.contains(x, y));
                if hit_add {
                    {
                        let mut rt = h.runtime.borrow_mut();
                        rt.model.picker_open = !rt.model.picker_open;
                        if rt.model.picker_open {
                            rt.model.hovered_class = None;
                            rt.model.picker_scroll = 0.0;
                        }
                    }
                    h.wake();
                    return;
                }

                // Check Add Favourite picker item click.
                let hit_picker_idx = h
                    .runtime
                    .borrow()
                    .hits
                    .picker_items
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(idx, _)| *idx);
                if let Some(idx) = hit_picker_idx {
                    h.runtime.borrow_mut().toggle_pin_by_desktop_idx(idx);
                    h.wake();
                    return;
                }

                // Check Pin / Unpin pill inside hover shelf.
                let hit_pin = h
                    .runtime
                    .borrow()
                    .hits
                    .pin_button
                    .as_ref()
                    .filter(|(_, r)| r.contains(x, y))
                    .map(|(k, _)| k.clone());
                if let Some(class_key) = hit_pin {
                    h.runtime.borrow_mut().toggle_pin_by_class(&class_key);
                    h.wake();
                    return;
                }

                // Check preview card or dock app icon.
                enum IconAction {
                    Focus {
                        addr: String,
                        close_dock: bool,
                    },
                    Minimize {
                        addr: String,
                    },
                    Launch {
                        group: DockAppGroup,
                        apps: Vec<AppRecord>,
                    },
                    None,
                }
                let action = {
                    let rt = h.runtime.borrow();
                    if let Some((addr, _)) = rt.hits.previews.iter().find(|(_, r)| r.contains(x, y))
                    {
                        IconAction::Focus {
                            addr: addr.clone(),
                            close_dock: true,
                        }
                    } else if let Some(class_key) = rt.hits.icon_at(x, y) {
                        if let Some(group) =
                            rt.model.slots.iter().find(|s| s.class_key == class_key)
                        {
                            if let Some(win) = group.windows.first() {
                                let on_active_ws = rt
                                    .model
                                    .active_workspace_id
                                    .is_none_or(|ws| win.workspace_id == ws);
                                // Only minimize if the app is actively focused on the CURRENT
                                // workspace; clicking any app on another workspace or in the
                                // background switches to and focuses it.
                                if group.is_active && on_active_ws && !win.is_minimized() {
                                    IconAction::Minimize {
                                        addr: win.address.clone(),
                                    }
                                } else {
                                    IconAction::Focus {
                                        addr: win.address.clone(),
                                        close_dock: false,
                                    }
                                }
                            } else {
                                IconAction::Launch {
                                    group: group.clone(),
                                    apps: rt.desktop_apps.clone(),
                                }
                            }
                        } else {
                            IconAction::None
                        }
                    } else {
                        IconAction::None
                    }
                };

                match action {
                    IconAction::Focus { addr, close_dock } => {
                        let cb = h.runtime.borrow().on_action.clone();
                        if let Some(f) = cb {
                            f(DockAction::FocusOrRestore(addr));
                        }
                        if close_dock {
                            h.close();
                        }
                    }
                    IconAction::Minimize { addr } => {
                        let cb = h.runtime.borrow().on_action.clone();
                        if let Some(f) = cb {
                            f(DockAction::Minimize(addr));
                        }
                    }
                    IconAction::Launch { group, apps } => {
                        launch_dock_app(&group, &apps);
                        h.close();
                    }
                    IconAction::None => {}
                }
            });
        }
        area.add_controller(click);

        // 4. Drag-to-reorder application icons (persists pinned order).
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
                        rt.save_pinned();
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

        // 5. Wayland External File Drag-and-Drop onto any app icon.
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

        if !auto_hide {
            handle.wake();
        }

        handle
    }

    pub fn set_action_handler(&self, handler: impl Fn(DockAction) + 'static) {
        self.runtime.borrow_mut().on_action = Some(Rc::new(handler));
    }

    pub fn set_wallpaper(&self, path: Option<PathBuf>) {
        let mut rt = self.runtime.borrow_mut();
        if rt.wallpaper_path != path {
            rt.wallpaper_path = path;
            rt.cached_bg = None;
        }
        drop(rt);
        self.area.queue_draw();
    }

    pub fn update_windows(&self, windows: Vec<WindowInfo>, active_workspace_id: Option<i32>) {
        let should_wake = {
            let mut rt = self.runtime.borrow_mut();
            rt.thumbnails
                .retain(|addr, _| windows.iter().any(|w| &w.address == addr));
            let DockRuntime {
                ref mut model,
                ref desktop_apps,
                ref mut accent_cache,
                ..
            } = *rt;
            if active_workspace_id.is_some() {
                model.active_workspace_id = active_workspace_id;
            }
            model.update_windows(windows, |class_key, hint| {
                let icon_hint = hint
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| resolve_icon_hint(class_key, desktop_apps));
                accent_cache.resolve(class_key, &icon_hint).accent_rgb
            });
            model.open || self.window.is_visible()
        };
        if should_wake {
            self.wake();
        }
    }

    pub fn update_thumbnails(&self, thumbs: Vec<(String, i32, i32, i32, Vec<u8>)>) {
        if thumbs.is_empty() {
            return;
        }
        let redraw = {
            let mut rt = self.runtime.borrow_mut();
            for (addr, width, height, stride, bgra) in thumbs {
                if let Ok(surf) = cairo::ImageSurface::create_for_data(
                    bgra,
                    cairo::Format::ARgb32,
                    width,
                    height,
                    stride,
                ) {
                    rt.thumbnails.insert(addr, surf);
                }
            }
            rt.model.open && rt.model.hovered_class.is_some()
        };
        if redraw {
            self.area.queue_draw();
        }
    }

    pub fn is_open(&self) -> bool {
        self.runtime.borrow().model.open
    }

    pub fn open(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.model.open = true;
        }
        self.wake();
    }

    pub fn close(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.model.open = !rt.auto_hide;
            rt.model.hovered_class = None;
            rt.model.picker_open = false;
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

    pub fn set_fullscreen_active(&self, active: bool) {
        let (changed, auto_hide) = {
            let mut rt = self.runtime.borrow_mut();
            let prev = rt.fullscreen_active;
            rt.fullscreen_active = active;
            if active {
                rt.model.open = false;
                rt.model.hovered_class = None;
                rt.model.picker_open = false;
            } else if !rt.auto_hide {
                rt.model.open = true;
            }
            (prev != active, rt.auto_hide)
        };
        if changed {
            set_layer_exclusive_zone(&self.window, if auto_hide || active { -1 } else { 74 });
            self.wake();
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        let fs = {
            let mut rt = self.runtime.borrow_mut();
            rt.anim_mode = cfg.animation_mode;
            rt.auto_hide = cfg.dock.auto_hide;
            if !rt.auto_hide && !rt.fullscreen_active {
                rt.model.open = true;
            } else if !rt.model.hovered_surface {
                rt.model.open = false;
                rt.model.hovered_class = None;
                rt.model.picker_open = false;
            }
            rt.fullscreen_active
        };
        set_layer_exclusive_zone(&self.window, if cfg.dock.auto_hide || fs { -1 } else { 74 });
        self.wake();
    }

    fn wake(&self) {
        let (should_show, auto_hide, fs) = {
            let rt = self.runtime.borrow();
            (rt.model.open, rt.auto_hide, rt.fullscreen_active)
        };
        if !self.window.is_visible() {
            if !should_show {
                return;
            }
            self.window.present();
        }
        set_layer_exclusive_zone(&self.window, if auto_hide || fs { -1 } else { 74 });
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
                let frame = rt.physics.step(&model_copy, SURFACE_WIDTH as f64, dt, anim);

                // Tight dynamic input region (dock bar + preview or picker shelf if open).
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
                        (shelf.h + 18.0).ceil() as i32,
                    ));
                }
                if frame.picker_alpha > 0.05
                    && let Some(shelf) = rt.hits.picker_shelf
                {
                    raw_rects.push((
                        shelf.x.floor().max(0.0) as i32,
                        shelf.y.floor().max(0.0) as i32,
                        shelf.w.ceil() as i32,
                        (shelf.h + 18.0).ceil() as i32,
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
fn draw_dock_and_shelves(
    cr: &cairo::Context,
    view_w: f64,
    view_h: f64,
    model: &DockModel,
    frame: &DockRenderFrame,
    pointer_xy: Option<(f64, f64)>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    thumbnails: &HashMap<String, cairo::ImageSurface>,
    dock_bg: Option<&BgPixelBuffer>,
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

        let content_alpha = ((dock_h - 18.0) / 36.0).clamp(0.0, 1.0) * frame.dock_alpha;
        if content_alpha > 0.02 {
            // Draw every running + pinned app icon.
            for icon in &frame.icons {
                let group = model.slots.iter().find(|s| s.class_key == icon.class_key);
                let is_running = group.is_some_and(DockAppGroup::is_running);
                let ix = (icon.cx - icon.size * 0.5).round();
                let iy = (dock_y + (dock_h - icon.size) * 0.5
                    - if icon.is_active { 2.0 } else { 0.0 })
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

                let icon_hint = group
                    .and_then(|g| g.icon_hint.clone())
                    .unwrap_or_else(|| resolve_icon_hint(&icon.class_key, desktop_apps));
                let resolved = cache.resolve(&icon.class_key, &icon_hint);
                let icon_alpha = if is_running || is_hov {
                    content_alpha
                } else {
                    0.86 * content_alpha
                };
                draw_app_icon(
                    cr,
                    resolved.pixbuf.as_ref(),
                    &icon.class_key,
                    ix,
                    iy,
                    icon.size,
                    resolved.accent_rgb,
                    icon_alpha,
                );

                // Status indicator underneath icon:
                // - Active running app: dominant accent pill bar
                // - Other running app: 1 dot (or 2 dots if multi-window)
                // - Closed pinned favourite: no dot
                if icon.is_active {
                    let pill_w = 22.0;
                    let pill_h = 3.2;
                    let px = (icon.cx - pill_w * 0.5).round();
                    let py = (view_h - 7.0).round();
                    pill_path(cr, px, py, pill_w, pill_h);
                    cr.set_source_rgba(ar, ag, ab, 0.96 * content_alpha);
                    let _ = cr.fill();
                } else if is_running {
                    let all_minimized =
                        group.is_some_and(|g| g.windows.iter().all(|w| w.is_minimized()));
                    let py = (view_h - 6.0).round();
                    if all_minimized {
                        // Subtle amber dash under minimized apps so you know clicking restores them.
                        pill_path(cr, (icon.cx - 6.0).round(), (py - 1.2).round(), 12.0, 2.4);
                        cr.set_source_rgba(1.0, 0.62, 0.04, 0.78 * content_alpha);
                        let _ = cr.fill();
                    } else {
                        let win_count = group.map(|g| g.windows.len()).unwrap_or(1);
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.45 * content_alpha);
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

            // Subtle divider + `+` Add Favourite button at the right end of the dock bar.
            if let Some(add_cx) = frame.add_btn_cx {
                let add_cy = (dock_y + dock_h * 0.5).round();
                if !frame.icons.is_empty() {
                    let div_x = (add_cx - ADD_BTN_SIZE * 0.5 - 7.5).round() + 0.5;
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * content_alpha);
                    cr.set_line_width(1.0);
                    cr.move_to(div_x, add_cy - 10.0);
                    cr.line_to(div_x, add_cy + 10.0);
                    let _ = cr.stroke();
                }

                let btn_rect = RectF {
                    x: (add_cx - ADD_BTN_SIZE * 0.5).round(),
                    y: (add_cy - ADD_BTN_SIZE * 0.5).round(),
                    w: ADD_BTN_SIZE,
                    h: ADD_BTN_SIZE,
                };
                hits.add_button = Some(btn_rect);
                let btn_hov = pointer_xy.is_some_and(|(px, py)| btn_rect.contains(px, py));

                cr.arc(add_cx.round(), add_cy, ADD_BTN_SIZE * 0.5, 0.0, 2.0 * PI);
                if model.picker_open {
                    cr.set_source_rgba(ar, ag, ab, 0.28 * content_alpha);
                } else {
                    cr.set_source_rgba(
                        1.0,
                        1.0,
                        1.0,
                        (if btn_hov { 0.16 } else { 0.08 }) * content_alpha,
                    );
                }
                let _ = cr.fill();

                // Crisp `+` (rotates 45° into `×` when picker is open).
                cr.save().ok();
                cr.translate(add_cx.round(), add_cy);
                if model.picker_open {
                    cr.rotate(std::f64::consts::FRAC_PI_4);
                }
                cr.set_source_rgba(
                    1.0,
                    1.0,
                    1.0,
                    (if model.picker_open || btn_hov {
                        0.96
                    } else {
                        0.70
                    }) * content_alpha,
                );
                cr.set_line_width(1.6);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.move_to(-5.0, 0.0);
                cr.line_to(5.0, 0.0);
                cr.move_to(0.0, -5.0);
                cr.line_to(0.0, 5.0);
                let _ = cr.stroke();
                cr.restore().ok();
            }
        }
        cr.restore().ok();
    }

    // 2. Hover Window Previews (for running apps) OR Favourite Tooltip (for closed pinned apps).
    if frame.preview_alpha > 0.03
        && let Some(ref hov_class) = model.hovered_class
        && let Some(group) = model.slots.iter().find(|s| &s.class_key == hov_class)
        && let Some(icon_frame) = frame.icons.iter().find(|i| &i.class_key == hov_class)
    {
        let p_alpha = frame.preview_alpha * frame.dock_alpha;
        if group.is_running() {
            draw_running_preview_shelf(
                cr,
                view_w,
                dock_y,
                group,
                icon_frame.cx,
                p_alpha,
                pointer_xy,
                desktop_apps,
                cache,
                thumbnails,
                dock_bg,
                hits,
            );
        } else {
            draw_pinned_tooltip_shelf(
                cr,
                view_w,
                dock_y,
                group,
                icon_frame.cx,
                p_alpha,
                pointer_xy,
                dock_bg,
                hits,
            );
        }
    }

    // 3. `+` Add Favourite Apps Picker Shelf.
    if frame.picker_alpha > 0.03 {
        let p_alpha = frame.picker_alpha * frame.dock_alpha;
        draw_favourite_picker_shelf(
            cr,
            view_w,
            dock_y,
            model,
            (ar, ag, ab),
            p_alpha,
            pointer_xy,
            desktop_apps,
            cache,
            dock_bg,
            hits,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_running_preview_shelf(
    cr: &cairo::Context,
    view_w: f64,
    dock_y: f64,
    group: &DockAppGroup,
    icon_cx: f64,
    p_alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    thumbnails: &HashMap<String, cairo::ImageSurface>,
    dock_bg: Option<&BgPixelBuffer>,
    hits: &mut DockHitRegions,
) {
    let has_any_thumb = group
        .windows
        .iter()
        .take(4)
        .any(|w| thumbnails.contains_key(&w.address));
    let card_w = if has_any_thumb { 212.0 } else { 188.0 };
    let card_h = if has_any_thumb { 154.0 } else { 84.0 };
    let gap = 10.0;
    let header_h = 28.0;
    let max_cards = group.windows.len().min(4);
    let shelf_w =
        (max_cards as f64 * card_w + (max_cards.saturating_sub(1)) as f64 * gap + 20.0).max(216.0);
    let shelf_h = header_h + card_h + 16.0;
    let shelf_x = (icon_cx - shelf_w * 0.5)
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
    let shelf_lights = [InnerLight {
        x: shelf_w * 0.5,
        y: shelf_h * 0.45,
        radius: (shelf_w * 0.36).max(48.0),
        r: group.accent_rgb.0,
        g: group.accent_rgb.1,
        b: group.accent_rgb.2,
        intensity: 0.92 * p_alpha,
    }];
    let glass_params = HollowGlassParams {
        thickness_px: 14.0,
        lift_px: 12.0,
        inner_light_strength: 1.10,
        ..HollowGlassParams::default()
    };
    draw_hollow_liquid_glass_pill_with_lights(
        cr,
        shelf_x,
        shelf_y,
        shelf_w,
        shelf_h,
        18.0,
        dock_bg,
        p_alpha,
        false,
        &glass_params,
        &shelf_lights,
    );
    rounded_rect_path(cr, shelf_x, shelf_y, shelf_w, shelf_h, 18.0);
    cr.set_source_rgba(0.02, 0.025, 0.04, 0.46 * p_alpha);
    let _ = cr.fill();

    // Compact shelf header: App Name + Pin/Unpin pill button.
    draw_pango_text(
        cr,
        &group.display_name,
        shelf_x + 12.0,
        shelf_y + 8.0,
        shelf_w - 86.0,
        "Inter SemiBold 9",
        pango::Alignment::Left,
        (0.90, 0.90, 0.95, p_alpha),
    );
    let pin_w = 56.0;
    let pin_h = 20.0;
    let pin_x = (shelf_x + shelf_w - pin_w - 10.0).round();
    let pin_y = (shelf_y + 6.0).round();
    let pin_rect = RectF {
        x: pin_x,
        y: pin_y,
        w: pin_w,
        h: pin_h,
    };
    hits.pin_button = Some((group.class_key.clone(), pin_rect));
    let pin_hov = pointer_xy.is_some_and(|(px, py)| pin_rect.contains(px, py));
    pill_path(cr, pin_x, pin_y, pin_w, pin_h);
    if group.is_pinned {
        cr.set_source_rgba(
            group.accent_rgb.0,
            group.accent_rgb.1,
            group.accent_rgb.2,
            (if pin_hov { 0.34 } else { 0.22 }) * p_alpha,
        );
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, (if pin_hov { 0.16 } else { 0.08 }) * p_alpha);
    }
    let _ = cr.fill();
    draw_pango_text(
        cr,
        if group.is_pinned { "Unpin" } else { "Pin" },
        pin_x,
        pin_y + 3.0,
        pin_w,
        "Inter SemiBold 8",
        pango::Alignment::Center,
        (0.96, 0.96, 0.99, p_alpha),
    );

    let icon_hint = group
        .icon_hint
        .clone()
        .unwrap_or_else(|| resolve_icon_hint(&group.class_key, desktop_apps));
    let resolved = cache.resolve(&group.class_key, &icon_hint);
    for (idx, win) in group.windows.iter().take(max_cards).enumerate() {
        let cx_card = (shelf_x + 10.0 + idx as f64 * (card_w + gap)).round();
        let cy_card = (shelf_y + header_h + 6.0).round();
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

        let title_text = if win.title.trim().is_empty() {
            group.display_name.as_str()
        } else {
            win.title.as_str()
        };
        if has_any_thumb {
            let tx = cx_card + 8.0;
            let ty = cy_card + 36.0;
            let tw = card_w - 16.0;
            let th = 90.0;
            cr.save().ok();
            rounded_rect_path(cr, tx, ty, tw, th, 8.0);
            cr.clip();
            if let Some(surf) = thumbnails.get(&win.address) {
                let sw = surf.width() as f64;
                let sh = surf.height() as f64;
                if sw > 0.0 && sh > 0.0 {
                    let scale = (tw / sw).max(th / sh);
                    let dw = sw * scale;
                    let dh = sh * scale;
                    cr.translate(tx + (tw - dw) * 0.5, ty + (th - dh) * 0.5);
                    cr.scale(scale, scale);
                    let _ = cr.set_source_surface(surf, 0.0, 0.0);
                    cr.source().set_filter(cairo::Filter::Bilinear);
                    let _ = cr.paint_with_alpha(p_alpha);
                }
            } else {
                cr.set_source_rgba(0.08, 0.08, 0.11, 0.90 * p_alpha);
                cr.rectangle(tx, ty, tw, th);
                let _ = cr.fill();
            }
            cr.restore().ok();
            rounded_rect_path(cr, tx + 0.5, ty + 0.5, tw - 1.0, th - 1.0, 7.5);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * p_alpha);
            cr.set_line_width(1.0);
            let _ = cr.stroke();

            draw_pango_text(
                cr,
                title_text,
                cx_card + 10.0,
                cy_card + card_h - 22.0,
                card_w - 20.0,
                "Inter Medium 8.2",
                pango::Alignment::Left,
                (0.90, 0.91, 0.95, p_alpha),
            );
        } else {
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
    }
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_pinned_tooltip_shelf(
    cr: &cairo::Context,
    view_w: f64,
    dock_y: f64,
    group: &DockAppGroup,
    icon_cx: f64,
    p_alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    dock_bg: Option<&BgPixelBuffer>,
    hits: &mut DockHitRegions,
) {
    let shelf_w = 186.0;
    let shelf_h = 34.0;
    let shelf_x = (icon_cx - shelf_w * 0.5)
        .clamp(12.0, view_w - shelf_w - 12.0)
        .round();
    let shelf_y = (dock_y - shelf_h - 10.0).max(8.0).round();

    hits.preview_shelf = Some(RectF {
        x: shelf_x,
        y: shelf_y,
        w: shelf_w,
        h: shelf_h,
    });

    cr.save().ok();
    let pill_lights = [InnerLight {
        x: shelf_w * 0.35,
        y: shelf_h * 0.5,
        radius: 36.0,
        r: group.accent_rgb.0,
        g: group.accent_rgb.1,
        b: group.accent_rgb.2,
        intensity: 0.90 * p_alpha,
    }];
    let glass_params = HollowGlassParams {
        thickness_px: 10.0,
        lift_px: 10.0,
        inner_light_strength: 1.08,
        ..HollowGlassParams::default()
    };
    draw_hollow_liquid_glass_pill_with_lights(
        cr,
        shelf_x,
        shelf_y,
        shelf_w,
        shelf_h,
        shelf_h * 0.5,
        dock_bg,
        p_alpha,
        false,
        &glass_params,
        &pill_lights,
    );
    pill_path(cr, shelf_x, shelf_y, shelf_w, shelf_h);
    cr.set_source_rgba(0.02, 0.025, 0.04, 0.42 * p_alpha);
    let _ = cr.fill();

    draw_pango_text(
        cr,
        &group.display_name,
        shelf_x + 14.0,
        shelf_y + 9.0,
        shelf_w - 78.0,
        "Inter SemiBold 9",
        pango::Alignment::Left,
        (0.95, 0.95, 0.98, p_alpha),
    );

    let pin_w = 52.0;
    let pin_h = 20.0;
    let pin_x = (shelf_x + shelf_w - pin_w - 7.0).round();
    let pin_y = (shelf_y + 7.0).round();
    let pin_rect = RectF {
        x: pin_x,
        y: pin_y,
        w: pin_w,
        h: pin_h,
    };
    hits.pin_button = Some((group.class_key.clone(), pin_rect));
    let pin_hov = pointer_xy.is_some_and(|(px, py)| pin_rect.contains(px, py));
    pill_path(cr, pin_x, pin_y, pin_w, pin_h);
    cr.set_source_rgba(1.0, 1.0, 1.0, (if pin_hov { 0.18 } else { 0.09 }) * p_alpha);
    let _ = cr.fill();
    draw_pango_text(
        cr,
        "Unpin",
        pin_x,
        pin_y + 3.0,
        pin_w,
        "Inter SemiBold 8",
        pango::Alignment::Center,
        (0.92, 0.92, 0.96, p_alpha),
    );
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_favourite_picker_shelf(
    cr: &cairo::Context,
    view_w: f64,
    dock_y: f64,
    model: &DockModel,
    accent: (f64, f64, f64),
    p_alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    dock_bg: Option<&BgPixelBuffer>,
    hits: &mut DockHitRegions,
) {
    let shelf_x = ((view_w - PICKER_W) * 0.5).round();
    let shelf_y = (dock_y - PICKER_H - 12.0).max(8.0).round();
    hits.picker_shelf = Some(RectF {
        x: shelf_x,
        y: shelf_y,
        w: PICKER_W,
        h: PICKER_H,
    });

    cr.save().ok();
    let picker_lights = [InnerLight {
        x: PICKER_W * 0.5,
        y: PICKER_H * 0.42,
        radius: 90.0,
        r: accent.0,
        g: accent.1,
        b: accent.2,
        intensity: 0.85 * p_alpha,
    }];
    let glass_params = HollowGlassParams {
        thickness_px: 15.0,
        lift_px: 12.0,
        inner_light_strength: 1.05,
        ..HollowGlassParams::default()
    };
    draw_hollow_liquid_glass_pill_with_lights(
        cr,
        shelf_x,
        shelf_y,
        PICKER_W,
        PICKER_H,
        18.0,
        dock_bg,
        p_alpha,
        false,
        &glass_params,
        &picker_lights,
    );
    rounded_rect_path(cr, shelf_x, shelf_y, PICKER_W, PICKER_H, 18.0);
    cr.set_source_rgba(0.02, 0.025, 0.04, 0.50 * p_alpha);
    let _ = cr.fill();

    // Header
    draw_pango_text(
        cr,
        "Favourite Apps",
        shelf_x + 16.0,
        shelf_y + 11.0,
        200.0,
        "Inter SemiBold 9.5",
        pango::Alignment::Left,
        (0.96, 0.96, 0.99, p_alpha),
    );
    draw_pango_text(
        cr,
        "Click to pin · Scroll for more",
        shelf_x + PICKER_W - 216.0,
        shelf_y + 12.0,
        200.0,
        "Inter Medium 8",
        pango::Alignment::Right,
        (0.56, 0.56, 0.62, p_alpha),
    );

    // Subtle divider under header
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.08 * p_alpha);
    cr.set_line_width(1.0);
    cr.move_to(shelf_x + 12.0, shelf_y + PICKER_HEADER_H + 0.5);
    cr.line_to(shelf_x + PICKER_W - 12.0, shelf_y + PICKER_HEADER_H + 0.5);
    let _ = cr.stroke();

    // Scrollable 4-column app grid (only resolves icons for visible rows to keep RAM minimal).
    let grid_x = shelf_x + 12.0;
    let grid_y = shelf_y + PICKER_HEADER_H + 6.0;
    let grid_w = PICKER_W - 28.0;
    let grid_h = PICKER_H - PICKER_HEADER_H - 14.0;
    let gap = 6.0;
    let cell_w = ((grid_w - gap * (PICKER_COLS as f64 - 1.0)) / PICKER_COLS as f64).floor();

    cr.save().ok();
    cr.rectangle(grid_x, grid_y, grid_w, grid_h);
    cr.clip();

    let scroll = model.picker_scroll;
    for (idx, app) in desktop_apps.iter().enumerate() {
        let row = idx / PICKER_COLS;
        let col = idx % PICKER_COLS;
        let tx = (grid_x + col as f64 * (cell_w + gap)).round();
        let ty = (grid_y + row as f64 * (PICKER_CELL_H + gap) - scroll).round();
        if ty + PICKER_CELL_H < grid_y || ty > grid_y + grid_h {
            continue;
        }

        let cell_rect = RectF {
            x: tx,
            y: ty.max(grid_y),
            w: cell_w,
            h: (ty + PICKER_CELL_H).min(grid_y + grid_h) - ty.max(grid_y),
        };
        if cell_rect.h > 8.0 {
            hits.picker_items.push((idx, cell_rect));
        }

        let key = desktop_app_class_key(app);
        let is_pinned = model.pinned.iter().any(|p| {
            p.desktop_id.as_deref() == Some(app.id.as_str()) || classes_match(&p.class_key, &key)
        });
        let hovered = pointer_xy.is_some_and(|(px, py)| cell_rect.contains(px, py));

        rounded_rect_path(cr, tx, ty, cell_w, PICKER_CELL_H, 10.0);
        if is_pinned {
            cr.set_source_rgba(
                accent.0,
                accent.1,
                accent.2,
                (if hovered { 0.24 } else { 0.14 }) * p_alpha,
            );
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, (if hovered { 0.12 } else { 0.04 }) * p_alpha);
        }
        let _ = cr.fill();

        if is_pinned {
            rounded_rect_path(
                cr,
                tx + 0.5,
                ty + 0.5,
                cell_w - 1.0,
                PICKER_CELL_H - 1.0,
                10.0,
            );
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.55 * p_alpha);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }

        let icon_hint = app.icon.as_deref().unwrap_or(&key);
        let resolved = cache.resolve(&key, icon_hint);
        let icon_sz = 28.0;
        draw_app_icon(
            cr,
            resolved.pixbuf.as_ref(),
            &key,
            (tx + (cell_w - icon_sz) * 0.5).round(),
            (ty + 9.0).round(),
            icon_sz,
            resolved.accent_rgb,
            p_alpha,
        );

        draw_pango_text(
            cr,
            &app.name,
            tx + 5.0,
            ty + 43.0,
            cell_w - 10.0,
            "Inter Medium 8",
            pango::Alignment::Center,
            (0.92, 0.92, 0.96, p_alpha),
        );

        // Small accent indicator dot in top-right of pinned tiles.
        if is_pinned {
            cr.arc(tx + cell_w - 9.0, ty + 9.0, 3.0, 0.0, 2.0 * PI);
            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95 * p_alpha);
            let _ = cr.fill();
        }
    }
    cr.restore().ok();

    // Minimal vertical scrollbar track when content overflows.
    let max_scroll = picker_max_scroll(desktop_apps.len());
    if max_scroll > 1.0 {
        let track_x = (shelf_x + PICKER_W - 9.0).round();
        let total_h = grid_h + max_scroll;
        let thumb_h = (grid_h * (grid_h / total_h)).clamp(24.0, grid_h);
        let frac = (model.picker_scroll / max_scroll).clamp(0.0, 1.0);
        let thumb_y = grid_y + frac * (grid_h - thumb_h);
        pill_path(cr, track_x, thumb_y, 3.5, thumb_h);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.28 * p_alpha);
        let _ = cr.fill();
    }

    cr.restore().ok();
}

fn picker_max_scroll(app_count: usize) -> f64 {
    let rows = app_count.div_ceil(PICKER_COLS);
    let content_h = rows as f64 * (PICKER_CELL_H + 6.0);
    let visible_h = PICKER_H - PICKER_HEADER_H - 14.0;
    (content_h - visible_h).max(0.0)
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
    cr.curve_to(
        x + w,
        bottom_y - sr * 0.4,
        x + w,
        bottom_y,
        x + w + sr,
        bottom_y,
    );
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
    layout.set_height(-2);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_wrap(pango::WrapMode::WordChar);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
}

fn desktop_app_class_key(app: &AppRecord) -> String {
    normalize_class(app.id.trim_end_matches(".desktop"))
}

fn find_desktop_app<'a>(class_key: &str, apps: &'a [AppRecord]) -> Option<&'a AppRecord> {
    let lower = normalize_class(class_key);
    let short = lower.rsplit('.').next().unwrap_or(&lower);
    apps.iter().find(|app| {
        let id = app.id.trim_end_matches(".desktop").to_ascii_lowercase();
        let name_compact: String = app
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        let icon_lower = app.icon.as_deref().unwrap_or_default().to_ascii_lowercase();
        id == lower
            || id == short
            || name_compact == short
            || icon_lower == lower
            || icon_lower == short
            || classes_match(&id, &lower)
    })
}

fn build_pinned_from_class(
    class_key: &str,
    slots: &[DockAppGroup],
    apps: &[AppRecord],
) -> PinnedDockApp {
    if let Some(app) = find_desktop_app(class_key, apps) {
        return PinnedDockApp {
            class_key: normalize_class(class_key),
            desktop_id: Some(app.id.clone()),
            display_name: app.name.clone(),
            icon_hint: app
                .icon
                .clone()
                .unwrap_or_else(|| resolve_icon_hint(class_key, apps)),
        };
    }
    let display_name = slots
        .iter()
        .find(|s| s.class_key == class_key)
        .map(|s| s.display_name.clone())
        .unwrap_or_else(|| class_key.to_string());
    PinnedDockApp {
        class_key: normalize_class(class_key),
        desktop_id: None,
        display_name,
        icon_hint: resolve_icon_hint(class_key, apps),
    }
}

fn resolve_icon_hint(class_key: &str, apps: &[AppRecord]) -> String {
    let lower = class_key.trim().to_ascii_lowercase();
    let short = lower.rsplit('.').next().unwrap_or(&lower);

    if let Some(app) = find_desktop_app(&lower, apps)
        && let Some(ref ic) = app.icon
        && !ic.trim().is_empty()
    {
        return ic.clone();
    }

    match short {
        "vscode" | "code-oss" | "code" => "visual-studio-code".into(),
        _ if lower.starts_with("brave") => "brave-browser".into(),
        _ => short.to_string(),
    }
}

fn launch_dock_app(group: &DockAppGroup, apps: &[AppRecord]) {
    let app = group
        .desktop_id
        .as_deref()
        .and_then(|id| apps.iter().find(|a| a.id == id))
        .or_else(|| find_desktop_app(&group.class_key, apps));
    if let Some(app) = app
        && let Some(info) = gtk::gio::DesktopAppInfo::from_filename(&app.desktop_file)
    {
        let _ = info.launch(&[], None::<&gtk::gio::AppLaunchContext>);
        return;
    }

    let _ = Command::new(&group.class_key)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn open_files_with_app(class_key: &str, apps: &[AppRecord], files: &[gtk::gio::File]) {
    if let Some(app) = find_desktop_app(class_key, apps)
        && let Some(info) = gtk::gio::DesktopAppInfo::from_filename(&app.desktop_file)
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
