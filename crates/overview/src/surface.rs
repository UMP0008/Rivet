use crate::model::OverviewModel;
use crate::thumbnails::ThumbnailData;
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureClick, GestureDrag,
};
#[cfg(feature = "layer-shell")]
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_dynamic_island::accent::IconAccentCache;
use rivet_services::compositor::{WindowInfo, WorkspaceInfo};
use rivet_services::desktop::{AppRecord, load_applications};
use rivet_ui::liquid_glass::{
    BgPixelBuffer, HollowGlassParams, InnerLight, draw_hollow_liquid_glass_pill_with_lights,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverviewAction {
    Refresh,
    FocusWindow(String),
    MinimizeWindow(String),
    CloseWindow(String),
    ToggleWindowFloating(String),
    SwitchWorkspace(i32),
    MoveWindowToWorkspace { address: String, workspace_id: i32 },
    ToggleWorkspaceTiling,
    Closed,
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
enum HitTarget {
    Workspace(i32),
    AddWorkspace(i32),
    ToggleWorkspaceTile,
    FocusWindow(String),
    MinimizeWindow(String),
    CloseWindow(String),
    ToggleWindowFloat(String),
}

#[derive(Default)]
struct OverviewHitMap {
    targets: Vec<(HitTarget, RectF)>,
}

impl OverviewHitMap {
    fn at(&self, x: f64, y: f64) -> Option<HitTarget> {
        // Priority: small action buttons before parent card.
        if let Some((t, _)) = self.targets.iter().find(|(t, r)| {
            matches!(
                t,
                HitTarget::CloseWindow(_)
                    | HitTarget::MinimizeWindow(_)
                    | HitTarget::ToggleWindowFloat(_)
            ) && r.contains(x, y)
        }) {
            return Some(t.clone());
        }
        self.targets
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(t, _)| t.clone())
    }
}

type ActionCallback = Rc<dyn Fn(OverviewAction)>;

#[derive(Clone, Debug)]
struct DragWindowState {
    address: String,
    app_name: String,
    start_x: f64,
    start_y: f64,
    cur_x: f64,
    cur_y: f64,
    active: bool,
}

struct OverviewRuntime {
    model: OverviewModel,
    anim_mode: AnimationMode,
    progress: f64,
    target_open: bool,
    last_tick_us: Option<i64>,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    selected_win_idx: Option<usize>,
    drag: Option<DragWindowState>,
    desktop_apps: Vec<AppRecord>,
    accent_cache: IconAccentCache,
    thumbnails: HashMap<String, cairo::ImageSurface>,
    wallpaper_path: Option<PathBuf>,
    cached_top_bg: Option<(i32, i32, BgPixelBuffer)>,
    hits: OverviewHitMap,
    on_action: Option<ActionCallback>,
}

impl OverviewRuntime {
    fn emit(&self, action: OverviewAction) {
        if let Some(ref cb) = self.on_action {
            cb(action);
        }
    }
}

#[derive(Clone)]
pub struct OverviewSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<OverviewRuntime>>,
    ticking: Rc<Cell<bool>>,
}

impl OverviewSurface {
    pub fn mount(app: &Application, config: Rc<RefCell<RivetConfig>>) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Workspace Overview")
            .decorated(false)
            .build();

        #[cfg(feature = "layer-shell")]
        if gtk4_layer_shell::is_supported() {
            window.init_layer_shell();
            window.set_namespace(Some("rivet-overview"));
            window.set_layer(Layer::Top);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, true);
            window.set_anchor(Edge::Right, true);
        }

        let area = DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let runtime = Rc::new(RefCell::new(OverviewRuntime {
            model: OverviewModel::default(),
            anim_mode,
            progress: 0.0,
            target_open: false,
            last_tick_us: None,
            pointer_xy: None,
            pointer_cursor: false,
            selected_win_idx: None,
            drag: None,
            desktop_apps: load_applications(),
            accent_cache: IconAccentCache::default(),
            thumbnails: HashMap::new(),
            wallpaper_path: None,
            cached_top_bg: None,
            hits: OverviewHitMap::default(),
            on_action: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            if rt.progress > 0.005
                && let Some(ref wall_path) = rt.wallpaper_path
            {
                let needs_rebuild = match rt.cached_top_bg {
                    Some((cw, ch, _)) => cw != w || ch != h,
                    None => true,
                };
                if needs_rebuild {
                    let strip_h = 120.min(h).max(1);
                    rt.cached_top_bg =
                        BgPixelBuffer::from_wallpaper_region(wall_path, w, h, 0, 0, w, strip_h)
                            .map(|buf| (w, h, buf));
                }
            }
            let mut hits = OverviewHitMap::default();
            let OverviewRuntime {
                ref model,
                progress,
                pointer_xy,
                selected_win_idx,
                ref drag,
                ref desktop_apps,
                ref mut accent_cache,
                ref thumbnails,
                ref cached_top_bg,
                ..
            } = *rt;
            let top_bg = cached_top_bg.as_ref().map(|(_, _, b)| b);
            draw_overview(
                cr,
                w as f64,
                h as f64,
                model,
                progress,
                pointer_xy,
                selected_win_idx,
                drag.as_ref().filter(|d| d.active),
                desktop_apps,
                accent_cache,
                thumbnails,
                top_bg,
                &mut hits,
            );
            rt.hits = hits;
        });

        let handle = Self {
            window: window.clone(),
            area: area.clone(),
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
        };

        // 1. Keyboard: Escape closes, Enter focuses selected window (or closes),
        //    Up/Down select windows, F/M/Del act on selected window, Left/Right/Tab/1-9 switch workspaces.
        let key = EventControllerKey::new();
        {
            let h = handle.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                match keyval {
                    gdk::Key::Escape => {
                        h.close();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter => {
                        let sel_addr = {
                            let rt = h.runtime.borrow();
                            rt.selected_win_idx.and_then(|i| {
                                rt.model
                                    .active_workspace_windows()
                                    .get(i)
                                    .map(|w| w.address.clone())
                            })
                        };
                        if let Some(addr) = sel_addr {
                            h.runtime.borrow().emit(OverviewAction::FocusWindow(addr));
                        }
                        h.close();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Down => {
                        let mut rt = h.runtime.borrow_mut();
                        let count = rt.model.active_workspace_windows().len();
                        if count > 0 {
                            rt.selected_win_idx = Some(match rt.selected_win_idx {
                                None => 0,
                                Some(i) => (i + 1) % count,
                            });
                        }
                        drop(rt);
                        h.area.queue_draw();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Up => {
                        let mut rt = h.runtime.borrow_mut();
                        let count = rt.model.active_workspace_windows().len();
                        if count > 0 {
                            rt.selected_win_idx = Some(match rt.selected_win_idx {
                                None | Some(0) => count - 1,
                                Some(i) => i - 1,
                            });
                        }
                        drop(rt);
                        h.area.queue_draw();
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::f | gdk::Key::F => {
                        let addr = {
                            let rt = h.runtime.borrow();
                            let wins = rt.model.active_workspace_windows();
                            let idx = rt.selected_win_idx.unwrap_or(0);
                            wins.get(idx).map(|w| w.address.clone())
                        };
                        if let Some(addr) = addr {
                            h.runtime
                                .borrow()
                                .emit(OverviewAction::ToggleWindowFloating(addr));
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::m | gdk::Key::M => {
                        let addr = {
                            let rt = h.runtime.borrow();
                            let wins = rt.model.active_workspace_windows();
                            let idx = rt.selected_win_idx.unwrap_or(0);
                            wins.get(idx).map(|w| w.address.clone())
                        };
                        if let Some(addr) = addr {
                            h.runtime
                                .borrow()
                                .emit(OverviewAction::MinimizeWindow(addr));
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::Delete | gdk::Key::BackSpace => {
                        let addr = {
                            let rt = h.runtime.borrow();
                            let wins = rt.model.active_workspace_windows();
                            let idx = rt.selected_win_idx.unwrap_or(0);
                            wins.get(idx).map(|w| w.address.clone())
                        };
                        if let Some(addr) = addr {
                            h.runtime.borrow().emit(OverviewAction::CloseWindow(addr));
                        }
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }

                let jump = match keyval {
                    gdk::Key::Left | gdk::Key::ISO_Left_Tab => {
                        Some(h.runtime.borrow().model.adjacent_workspace_id(-1))
                    }
                    gdk::Key::Right | gdk::Key::Tab => {
                        Some(h.runtime.borrow().model.adjacent_workspace_id(1))
                    }
                    gdk::Key::_1 | gdk::Key::KP_1 => Some(1),
                    gdk::Key::_2 | gdk::Key::KP_2 => Some(2),
                    gdk::Key::_3 | gdk::Key::KP_3 => Some(3),
                    gdk::Key::_4 | gdk::Key::KP_4 => Some(4),
                    gdk::Key::_5 | gdk::Key::KP_5 => Some(5),
                    gdk::Key::_6 | gdk::Key::KP_6 => Some(6),
                    gdk::Key::_7 | gdk::Key::KP_7 => Some(7),
                    gdk::Key::_8 | gdk::Key::KP_8 => Some(8),
                    gdk::Key::_9 | gdk::Key::KP_9 => Some(9),
                    _ => None,
                };
                if let Some(target) = jump {
                    {
                        let mut rt = h.runtime.borrow_mut();
                        rt.model.active_workspace_id = target;
                        rt.selected_win_idx = None;
                    }
                    h.area.queue_draw();
                    h.runtime
                        .borrow()
                        .emit(OverviewAction::SwitchWorkspace(target));
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(key);

        // 2. Pointer hover cursor & highlight updates.
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_motion(move |_, x, y| {
                let cursor_changed = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_xy = Some((x, y));
                    let clickable = rt.hits.at(x, y).is_some();
                    let ch = rt.pointer_cursor != clickable;
                    rt.pointer_cursor = clickable;
                    ch.then_some(clickable)
                };
                if let Some(clickable) = cursor_changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_leave(move |_| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = None;
                let had = rt.pointer_cursor;
                rt.pointer_cursor = false;
                drop(rt);
                if had {
                    h.area.set_cursor_from_name(None);
                }
                h.area.queue_draw();
            });
        }
        area.add_controller(motion);

        // 3. Click (on release so drags don't accidentally focus/close): workspace pill, window card, actions, or backdrop.
        let click = GestureClick::new();
        {
            let h = handle.clone();
            click.connect_released(move |_, _, x, y| {
                let was_dragging = h.runtime.borrow().drag.as_ref().is_some_and(|d| d.active);
                if was_dragging {
                    return;
                }
                let hit = h.runtime.borrow().hits.at(x, y);
                match hit {
                    Some(HitTarget::Workspace(id)) | Some(HitTarget::AddWorkspace(id)) => {
                        {
                            let mut rt = h.runtime.borrow_mut();
                            rt.model.active_workspace_id = id;
                            rt.selected_win_idx = None;
                        }
                        h.area.queue_draw();
                        h.runtime.borrow().emit(OverviewAction::SwitchWorkspace(id));
                    }
                    Some(HitTarget::ToggleWorkspaceTile) => {
                        h.runtime
                            .borrow()
                            .emit(OverviewAction::ToggleWorkspaceTiling);
                    }
                    Some(HitTarget::FocusWindow(addr)) => {
                        h.runtime.borrow().emit(OverviewAction::FocusWindow(addr));
                        h.close();
                    }
                    Some(HitTarget::MinimizeWindow(addr)) => {
                        h.runtime
                            .borrow()
                            .emit(OverviewAction::MinimizeWindow(addr));
                    }
                    Some(HitTarget::CloseWindow(addr)) => {
                        h.runtime.borrow().emit(OverviewAction::CloseWindow(addr));
                    }
                    Some(HitTarget::ToggleWindowFloat(addr)) => {
                        h.runtime
                            .borrow()
                            .emit(OverviewAction::ToggleWindowFloating(addr));
                    }
                    None => {
                        // Clicking empty backdrop dismisses the Overview cleanly.
                        h.close();
                    }
                }
            });
        }
        area.add_controller(click);

        // 4. Drag-and-Drop: grab any window card and drop onto a workspace pill (1..N or +) to move it.
        let drag = GestureDrag::new();
        {
            let h = handle.clone();
            drag.connect_drag_begin(move |_, sx, sy| {
                let mut rt = h.runtime.borrow_mut();
                if let Some(HitTarget::FocusWindow(addr)) = rt.hits.at(sx, sy) {
                    let app_name = rt
                        .model
                        .all_windows
                        .iter()
                        .find(|w| w.address == addr)
                        .map(|w| pretty_class_name(&w.class))
                        .unwrap_or_else(|| "Window".into());
                    rt.drag = Some(DragWindowState {
                        address: addr,
                        app_name,
                        start_x: sx,
                        start_y: sy,
                        cur_x: sx,
                        cur_y: sy,
                        active: false,
                    });
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                let mut rt = h.runtime.borrow_mut();
                let mut became_active = false;
                if let Some(ref mut d) = rt.drag {
                    d.cur_x = d.start_x + dx;
                    d.cur_y = d.start_y + dy;
                    if !d.active && (dx * dx + dy * dy).sqrt() > 10.0 {
                        d.active = true;
                        became_active = true;
                    }
                    rt.pointer_xy = Some((d.cur_x, d.cur_y));
                }
                let redraw = rt.drag.as_ref().is_some_and(|d| d.active);
                drop(rt);
                if became_active {
                    h.area.set_cursor_from_name(Some("grabbing"));
                }
                if redraw {
                    h.area.queue_draw();
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_end(move |_, dx, dy| {
                let drop_action = {
                    let mut rt = h.runtime.borrow_mut();
                    let drag_st = rt.drag.take();
                    if let Some(d) = drag_st
                        && d.active
                    {
                        let fx = d.start_x + dx;
                        let fy = d.start_y + dy;
                        match rt.hits.at(fx, fy) {
                            Some(HitTarget::Workspace(ws_id))
                            | Some(HitTarget::AddWorkspace(ws_id)) => Some((d.address, ws_id)),
                            _ => None,
                        }
                    } else {
                        None
                    }
                };
                h.area.set_cursor_from_name(None);
                if let Some((address, workspace_id)) = drop_action {
                    h.runtime
                        .borrow()
                        .emit(OverviewAction::MoveWindowToWorkspace {
                            address,
                            workspace_id,
                        });
                }
                h.area.queue_draw();
            });
        }
        area.add_controller(drag);

        handle
    }

    pub fn set_action_handler(&self, handler: impl Fn(OverviewAction) + 'static) {
        self.runtime.borrow_mut().on_action = Some(Rc::new(handler));
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.runtime.borrow_mut().model.set_accent_rgb(rgb);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_wallpaper(&self, path: Option<PathBuf>) {
        let mut rt = self.runtime.borrow_mut();
        if rt.wallpaper_path != path {
            rt.wallpaper_path = path;
            rt.cached_top_bg = None;
        }
        drop(rt);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn update_state(
        &self,
        active_ws: i32,
        workspaces: Vec<WorkspaceInfo>,
        windows: Vec<WindowInfo>,
    ) {
        let mut rt = self.runtime.borrow_mut();
        rt.thumbnails
            .retain(|addr, _| windows.iter().any(|w| &w.address == addr));
        rt.model.update_state(active_ws, workspaces, windows);
        let open = rt.target_open;
        drop(rt);
        if open {
            self.area.queue_draw();
        }
    }

    pub fn update_thumbnails(&self, thumbs: Vec<(String, ThumbnailData)>) {
        if thumbs.is_empty() {
            return;
        }
        let open = {
            let mut rt = self.runtime.borrow_mut();
            for (addr, t) in thumbs {
                if let Ok(surf) = cairo::ImageSurface::create_for_data(
                    t.bgra,
                    cairo::Format::ARgb32,
                    t.width,
                    t.height,
                    t.stride,
                ) {
                    rt.thumbnails.insert(addr, surf);
                }
            }
            rt.target_open
        };
        if open {
            self.area.queue_draw();
        }
    }

    pub fn is_open(&self) -> bool {
        self.runtime.borrow().target_open
    }

    pub fn open(&self) {
        let mode = {
            let mut rt = self.runtime.borrow_mut();
            rt.target_open = true;
            rt.model.open = true;
            if rt.anim_mode == AnimationMode::Off {
                rt.progress = 1.0;
            }
            rt.anim_mode
        };
        // Immediately sync fresh live state from Hyprland every time Overview opens.
        self.runtime.borrow().emit(OverviewAction::Refresh);
        #[cfg(feature = "layer-shell")]
        if gtk4_layer_shell::is_supported() {
            self.window.set_keyboard_mode(KeyboardMode::Exclusive);
        }
        if !self.window.is_visible() {
            self.window.present();
        }
        self.area.queue_draw();
        if mode != AnimationMode::Off {
            self.ensure_ticking();
        }
    }

    pub fn close(&self) {
        let (was_open, mode) = {
            let mut rt = self.runtime.borrow_mut();
            let was = rt.target_open;
            rt.target_open = false;
            rt.model.open = false;
            if rt.anim_mode == AnimationMode::Off {
                rt.progress = 0.0;
            }
            (was, rt.anim_mode)
        };
        #[cfg(feature = "layer-shell")]
        if gtk4_layer_shell::is_supported() {
            self.window.set_keyboard_mode(KeyboardMode::None);
        }
        if was_open {
            self.runtime.borrow().emit(OverviewAction::Closed);
        }
        if mode == AnimationMode::Off {
            let win = self.window.clone();
            glib::idle_add_local_once(move || win.set_visible(false));
        } else {
            self.area.queue_draw();
            self.ensure_ticking();
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.runtime.borrow_mut().anim_mode = cfg.animation_mode;
        self.area.queue_draw();
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let runtime = self.runtime.clone();
        let ticking = self.ticking.clone();
        let window = self.window.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (keep_ticking, hide_now) = {
                let mut rt = runtime.borrow_mut();
                let now_us = frame_clock.frame_time();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let target = if rt.target_open { 1.0 } else { 0.0 };
                let speed = if rt.anim_mode == AnimationMode::Reduced {
                    11.0
                } else {
                    9.5
                };
                if (target - rt.progress).abs() <= dt * speed {
                    rt.progress = target;
                } else if target > rt.progress {
                    rt.progress += dt * speed;
                } else {
                    rt.progress -= dt * speed;
                }
                let done = (rt.progress - target).abs() < 0.005;
                if done {
                    rt.progress = target;
                }
                (!done, done && !rt.target_open)
            };

            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                runtime.borrow_mut().last_tick_us = None;
                ticking.set(false);
                if hide_now {
                    let win = window.clone();
                    glib::idle_add_local_once(move || win.set_visible(false));
                }
                glib::ControlFlow::Break
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_overview(
    cr: &cairo::Context,
    view_w: f64,
    view_h: f64,
    model: &OverviewModel,
    raw_progress: f64,
    pointer_xy: Option<(f64, f64)>,
    selected_win_idx: Option<usize>,
    active_drag: Option<&DragWindowState>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    thumbnails: &HashMap<String, cairo::ImageSurface>,
    top_bg: Option<&BgPixelBuffer>,
    hits: &mut OverviewHitMap,
) {
    if raw_progress <= 0.005 {
        return;
    }
    // Smooth ease-out cubic
    let t = 1.0 - (1.0 - raw_progress.clamp(0.0, 1.0)).powi(3);
    let (ar, ag, ab) = model.accent_rgb;

    // 1. Crisp, zero-cost AMOLED backdrop scrim (flat fill = <0.2ms on 1080p vs ~50ms CPU RadialGradient).
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.78 * t);
    cr.rectangle(0.0, 0.0, view_w, view_h);
    let _ = cr.fill();

    // 2. Top-Center Floating Workspace Switcher Strip (Borderless Liquid Glass)
    let ws_pill_w = 48.0;
    let ws_pill_h = 34.0;
    let ws_gap = 8.0;
    let ws_count = model.workspaces.len();
    let strip_w = (ws_count + 1) as f64 * ws_pill_w + ws_count as f64 * ws_gap + 20.0;
    let strip_h = 48.0;
    let strip_x = ((view_w - strip_w) * 0.5).round();
    let strip_y = (28.0 - (1.0 - t) * 16.0).round();

    let active_idx = model
        .workspaces
        .iter()
        .position(|ws| ws.id == model.active_workspace_id)
        .unwrap_or(0);
    let active_light_x = 10.0 + active_idx as f64 * (ws_pill_w + ws_gap) + ws_pill_w * 0.5;
    let strip_lights = [InnerLight {
        x: active_light_x,
        y: strip_h * 0.5,
        radius: 30.0,
        r: ar,
        g: ag,
        b: ab,
        intensity: 1.05 * t,
    }];
    let strip_glass_params = HollowGlassParams {
        thickness_px: 13.0,
        lift_px: 12.0,
        inner_light_strength: 1.15,
        ..HollowGlassParams::default()
    };
    draw_hollow_liquid_glass_pill_with_lights(
        cr,
        strip_x,
        strip_y,
        strip_w,
        strip_h,
        24.0,
        top_bg,
        t,
        false,
        &strip_glass_params,
        &strip_lights,
    );
    // Whisper-light dark optical cavity tint inside the glass so pills stay crisp on bright wallpapers
    cr.save().ok();
    rounded_rect_path(cr, strip_x, strip_y, strip_w, strip_h, 24.0);
    cr.set_source_rgba(0.02, 0.025, 0.04, 0.34 * t);
    let _ = cr.fill();
    cr.restore().ok();

    let mut hovered_ws_peek: Option<(i32, f64)> = None;
    for (idx, ws) in model.workspaces.iter().enumerate() {
        let px = (strip_x + 10.0 + idx as f64 * (ws_pill_w + ws_gap)).round();
        let py = (strip_y + 7.0).round();
        let rect = RectF {
            x: px,
            y: py,
            w: ws_pill_w,
            h: ws_pill_h,
        };
        hits.targets.push((HitTarget::Workspace(ws.id), rect));
        let active = ws.id == model.active_workspace_id;
        let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
        let is_drop_target = active_drag.is_some() && hov;
        if hov {
            hovered_ws_peek = Some((ws.id, px + ws_pill_w * 0.5));
        }

        rounded_rect_path(cr, px, py, ws_pill_w, ws_pill_h, 17.0);
        if is_drop_target {
            cr.set_source_rgba(ar, ag, ab, 0.92 * t);
        } else if active {
            cr.set_source_rgba(ar, ag, ab, t);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, (if hov { 0.18 } else { 0.07 }) * t);
        }
        let _ = cr.fill();
        if is_drop_target {
            rounded_rect_path(
                cr,
                px - 1.5,
                py - 1.5,
                ws_pill_w + 3.0,
                ws_pill_h + 3.0,
                18.5,
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.75 * t);
            cr.set_line_width(1.5);
            let _ = cr.stroke();
        }

        let luma = 0.2126 * ar + 0.7152 * ag + 0.0722 * ab;
        let fg = if (active || is_drop_target) && luma > 0.55 {
            (0.04, 0.04, 0.05, t)
        } else {
            (0.96, 0.96, 0.99, t)
        };
        draw_pango_text(
            cr,
            &ws.name,
            px,
            py + 7.0,
            ws_pill_w,
            "Inter SemiBold 9.5",
            pango::Alignment::Center,
            fg,
        );
        if ws.window_count > 0 {
            let dots = ws.window_count.min(3);
            let dot_gap = 4.5;
            let start_dx = px + ws_pill_w * 0.5 - (dots as f64 - 1.0) * dot_gap * 0.5;
            cr.set_source_rgba(fg.0, fg.1, fg.2, 0.65 * t);
            for d in 0..dots {
                cr.arc(
                    start_dx + d as f64 * dot_gap,
                    py + ws_pill_h - 5.5,
                    1.4,
                    0.0,
                    2.0 * PI,
                );
                let _ = cr.fill();
            }
        }
    }

    // `+` Add / Jump to Next Empty Workspace pill
    let next_ws = model.next_empty_workspace_id();
    let plus_x = (strip_x + 10.0 + ws_count as f64 * (ws_pill_w + ws_gap)).round();
    let plus_y = (strip_y + 7.0).round();
    let plus_rect = RectF {
        x: plus_x,
        y: plus_y,
        w: ws_pill_w,
        h: ws_pill_h,
    };
    hits.targets
        .push((HitTarget::AddWorkspace(next_ws), plus_rect));
    let plus_hov = pointer_xy.is_some_and(|(mx, my)| plus_rect.contains(mx, my));
    let plus_drop = active_drag.is_some() && plus_hov;
    if plus_hov {
        hovered_ws_peek = Some((next_ws, plus_x + ws_pill_w * 0.5));
    }
    rounded_rect_path(cr, plus_x, plus_y, ws_pill_w, ws_pill_h, 17.0);
    if plus_drop {
        cr.set_source_rgba(ar, ag, ab, 0.90 * t);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, (if plus_hov { 0.18 } else { 0.06 }) * t);
    }
    let _ = cr.fill();
    draw_pango_text(
        cr,
        "+",
        plus_x,
        plus_y + 4.5,
        ws_pill_w,
        "Inter Medium 13",
        pango::Alignment::Center,
        (0.90, 0.92, 0.96, t),
    );

    // Workspace Pill App-Name Peek tooltip directly under the strip when hovering a pill.
    if let Some((peek_ws, peek_cx)) = hovered_ws_peek {
        let peek_text = if active_drag.is_some() {
            format!("Drop to move to Workspace {peek_ws}")
        } else {
            let names: Vec<String> = model
                .all_windows
                .iter()
                .filter(|w| !w.is_minimized() && w.workspace_id == peek_ws)
                .map(|w| pretty_class_name(&w.class))
                .take(3)
                .collect();
            if names.is_empty() {
                format!("Workspace {peek_ws} · Empty")
            } else {
                format!("Workspace {peek_ws} · {}", names.join(" · "))
            }
        };
        let tip_w = (peek_text.len() as f64 * 6.6 + 26.0).clamp(132.0, 340.0);
        let tip_h = 26.0;
        let tip_x = (peek_cx - tip_w * 0.5).clamp(16.0, view_w - tip_w - 16.0);
        let tip_y = strip_y + strip_h + 8.0;
        rounded_rect_path(cr, tip_x, tip_y, tip_w, tip_h, 13.0);
        cr.set_source_rgba(0.05, 0.05, 0.07, 0.94 * t);
        let _ = cr.fill();
        rounded_rect_path(cr, tip_x + 0.5, tip_y + 0.5, tip_w - 1.0, tip_h - 1.0, 12.5);
        cr.set_source_rgba(ar, ag, ab, 0.35 * t);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        draw_pango_text(
            cr,
            &peek_text,
            tip_x + 8.0,
            tip_y + 5.5,
            tip_w - 16.0,
            "Inter Medium 8.4",
            pango::Alignment::Center,
            (0.92, 0.93, 0.97, t),
        );
    }

    // 3. Current-Workspace Window Grid (adaptive hero sizing & horizontally centered!)
    let max_grid_w = 1180.0_f64.min(view_w - 112.0).max(320.0);
    let grid_w = max_grid_w;
    let grid_x = ((view_w - grid_w) * 0.5).round();
    let header_y = (122.0 + (1.0 - t) * 18.0).round();

    let wins = model.active_workspace_windows();
    let win_header = format!(
        "Workspace {} · {} {}",
        model.active_workspace_id,
        wins.len(),
        if wins.len() == 1 { "window" } else { "windows" }
    );
    draw_pango_text(
        cr,
        &win_header,
        grid_x,
        header_y + 6.0,
        grid_w - 130.0,
        "Inter SemiBold 11.5",
        pango::Alignment::Left,
        (0.95, 0.95, 0.98, t),
    );

    // Workspace-wide Tile / Float toggle pill in top-right of the window grid
    if !wins.is_empty() {
        let btn_w = 104.0;
        let btn_h = 30.0;
        let btn_x = (grid_x + grid_w - btn_w).round();
        let btn_rect = RectF {
            x: btn_x,
            y: header_y,
            w: btn_w,
            h: btn_h,
        };
        hits.targets
            .push((HitTarget::ToggleWorkspaceTile, btn_rect));
        let btn_hov = pointer_xy.is_some_and(|(mx, my)| btn_rect.contains(mx, my));
        rounded_rect_path(cr, btn_x, header_y, btn_w, btn_h, 15.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, (if btn_hov { 0.18 } else { 0.10 }) * t);
        let _ = cr.fill();
        let label = if model.active_workspace_has_floating() {
            "Tile All"
        } else {
            "Float All"
        };
        draw_pango_text(
            cr,
            label,
            btn_x,
            header_y + 7.0,
            btn_w,
            "Inter SemiBold 8.8",
            pango::Alignment::Center,
            (0.96, 0.96, 0.99, t),
        );
    }

    let cards_y = header_y + 50.0;
    let minimized = model.minimized_windows();
    let mut next_section_y = cards_y;

    if wins.is_empty() {
        let empty_w = grid_w.min(460.0);
        let empty_x = ((view_w - empty_w) * 0.5).round();
        rounded_rect_path(cr, empty_x, cards_y + 24.0, empty_w, 96.0, 22.0);
        cr.set_source_rgba(0.05, 0.05, 0.07, 0.90 * t);
        let _ = cr.fill();
        rounded_rect_path(cr, empty_x + 0.5, cards_y + 24.5, empty_w - 1.0, 95.0, 21.5);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * t);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        draw_pango_text(
            cr,
            "No active windows on this workspace",
            empty_x + 22.0,
            cards_y + 52.0,
            empty_w - 44.0,
            "Inter SemiBold 10.5",
            pango::Alignment::Center,
            (0.92, 0.93, 0.97, t),
        );
        draw_pango_text(
            cr,
            if minimized.is_empty() {
                "Pick another workspace above or drag a window onto a pill."
            } else {
                "Click a minimized window below to restore it onto this workspace."
            },
            empty_x + 22.0,
            cards_y + 78.0,
            empty_w - 44.0,
            "Inter Medium 8.8",
            pango::Alignment::Center,
            (0.60, 0.62, 0.68, t),
        );
        next_section_y = cards_y + 150.0;
    } else {
        let (cols, card_w, card_h, gap) = if wins.len() == 1 {
            (1usize, grid_w.min(540.0).floor(), 340.0, 20.0)
        } else if wins.len() == 2 {
            let g = 22.0;
            let cw = ((grid_w - g) * 0.5).min(480.0).floor();
            (2usize, cw, 310.0, g)
        } else {
            let c = if wins.len() <= 4 || grid_w < 860.0 {
                2
            } else {
                3
            };
            let g = 18.0;
            let cw = ((grid_w - g * (c as f64 - 1.0)) / c as f64)
                .min(380.0)
                .floor();
            (c, cw, 256.0, g)
        };

        let row_total_w = cols as f64 * card_w + (cols.saturating_sub(1)) as f64 * gap;
        let row_start_x = ((view_w - row_total_w) * 0.5).round();

        for (idx, win) in wins.iter().enumerate() {
            let row = idx / cols;
            let col = idx % cols;
            let cx = (row_start_x + col as f64 * (card_w + gap)).round();
            let cy = (cards_y + row as f64 * (card_h + gap)).round();
            if cy + card_h > view_h - 32.0 {
                break;
            }
            next_section_y = next_section_y.max(cy + card_h + 28.0);
            let is_kb_selected = selected_win_idx == Some(idx);
            let is_being_dragged = active_drag.is_some_and(|d| d.address == win.address);
            draw_window_card(
                cr,
                win,
                cx,
                cy,
                card_w,
                card_h,
                false,
                is_kb_selected,
                if is_being_dragged { 0.35 * t } else { t },
                pointer_xy,
                desktop_apps,
                cache,
                thumbnails.get(&win.address),
                hits,
            );
        }
    }

    // 4. Minimized Windows Row (`special:minimized`) — always accessible to restore or close!
    if !minimized.is_empty() && next_section_y + 150.0 <= view_h - 16.0 {
        let min_header = format!(
            "Minimized · {} {} (click to restore)",
            minimized.len(),
            if minimized.len() == 1 {
                "window"
            } else {
                "windows"
            }
        );
        draw_pango_text(
            cr,
            &min_header,
            grid_x,
            next_section_y,
            grid_w,
            "Inter SemiBold 10.5",
            pango::Alignment::Left,
            (1.0, 0.72, 0.22, 0.95 * t),
        );
        let min_cards_y = next_section_y + 32.0;
        let cols = 3.min(minimized.len().max(1));
        let gap = 16.0;
        let card_w = ((grid_w - gap * (cols as f64 - 1.0)) / cols as f64)
            .min(340.0)
            .floor();
        let card_h = 132.0;

        for (idx, win) in minimized.iter().enumerate() {
            let row = idx / 3;
            let col = idx % 3;
            let cx = (grid_x + col as f64 * (card_w + gap)).round();
            let cy = (min_cards_y + row as f64 * (card_h + gap)).round();
            if cy + card_h > view_h - 20.0 {
                break;
            }
            draw_window_card(
                cr,
                win,
                cx,
                cy,
                card_w,
                card_h,
                true,
                false,
                t,
                pointer_xy,
                desktop_apps,
                cache,
                thumbnails.get(&win.address),
                hits,
            );
        }
    }

    // 5. Floating Drag Ghost Pill when dragging a window card onto a workspace pill.
    if let Some(d) = active_drag {
        let gw = 164.0;
        let gh = 36.0;
        let gx = (d.cur_x - gw * 0.5).round();
        let gy = (d.cur_y - gh * 0.5 - 10.0).round();
        rounded_rect_path(cr, gx - 2.0, gy + 5.0, gw + 4.0, gh + 2.0, 18.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.42 * t);
        let _ = cr.fill();
        rounded_rect_path(cr, gx, gy, gw, gh, 18.0);
        cr.set_source_rgba(0.08, 0.09, 0.12, 0.96 * t);
        let _ = cr.fill();
        rounded_rect_path(cr, gx + 0.5, gy + 0.5, gw - 1.0, gh - 1.0, 17.5);
        cr.set_source_rgba(ar, ag, ab, 0.85 * t);
        cr.set_line_width(1.3);
        let _ = cr.stroke();
        draw_pango_text(
            cr,
            &format!("Move · {}", d.app_name),
            gx + 10.0,
            gy + 9.0,
            gw - 20.0,
            "Inter SemiBold 8.8",
            pango::Alignment::Center,
            (0.97, 0.98, 1.0, t),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_window_card(
    cr: &cairo::Context,
    win: &WindowInfo,
    cx: f64,
    cy: f64,
    card_w: f64,
    card_h: f64,
    is_minimized_card: bool,
    is_kb_selected: bool,
    t: f64,
    pointer_xy: Option<(f64, f64)>,
    desktop_apps: &[AppRecord],
    cache: &mut IconAccentCache,
    thumbnail: Option<&cairo::ImageSurface>,
    hits: &mut OverviewHitMap,
) {
    let base_rect = RectF {
        x: cx,
        y: cy,
        w: card_w,
        h: card_h,
    };
    hits.targets
        .push((HitTarget::FocusWindow(win.address.clone()), base_rect));
    let card_hov = pointer_xy.is_some_and(|(mx, my)| base_rect.contains(mx, my)) || is_kb_selected;
    let cy = if card_hov { cy - 4.0 } else { cy };

    let class_lower = win.class.trim().to_ascii_lowercase();
    let icon_hint = resolve_icon_hint(&class_lower, desktop_apps);
    let resolved = cache.resolve(&class_lower, &icon_hint);
    let (cr_a, cg_a, cb_a) = resolved.accent_rgb;

    // Soft elevated shadow under hovered/selected cards.
    if card_hov {
        rounded_rect_path(cr, cx - 2.0, cy + 8.0, card_w + 4.0, card_h + 2.0, 22.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.42 * t);
        let _ = cr.fill();
    }

    rounded_rect_path(cr, cx, cy, card_w, card_h, 20.0);
    if card_hov {
        cr.set_source_rgba(0.08, 0.08, 0.10, 0.98 * t);
    } else {
        cr.set_source_rgba(0.04, 0.04, 0.05, 0.96 * t);
    }
    let _ = cr.fill();

    cr.save().ok();
    rounded_rect_path(cr, cx, cy, card_w, card_h, 20.0);
    cr.clip();
    let grad = cairo::LinearGradient::new(cx, cy, cx, cy + 54.0);
    grad.add_color_stop_rgba(
        0.0,
        cr_a,
        cg_a,
        cb_a,
        (if card_hov { 0.24 } else { 0.14 }) * t,
    );
    grad.add_color_stop_rgba(1.0, cr_a, cg_a, cb_a, 0.0);
    let _ = cr.set_source(&grad);
    cr.rectangle(cx, cy, card_w, 54.0);
    let _ = cr.fill();
    cr.restore().ok();

    rounded_rect_path(cr, cx + 0.5, cy + 0.5, card_w - 1.0, card_h - 1.0, 20.0);
    if is_minimized_card {
        cr.set_source_rgba(1.0, 0.68, 0.14, (if card_hov { 0.85 } else { 0.42 }) * t);
        cr.set_line_width(1.2);
    } else if win.focus_history_id == 0 || card_hov {
        cr.set_source_rgba(cr_a, cg_a, cb_a, (if card_hov { 0.85 } else { 0.55 }) * t);
        cr.set_line_width(1.4);
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * t);
        cr.set_line_width(1.0);
    }
    let _ = cr.stroke();

    draw_app_icon(
        cr,
        resolved.pixbuf.as_ref(),
        &class_lower,
        cx + 16.0,
        cy + 16.0,
        34.0,
        resolved.accent_rgb,
        t,
    );
    let app_name = pretty_class_name(&win.class);
    draw_pango_text(
        cr,
        &app_name,
        cx + 60.0,
        cy + 24.0,
        card_w - 104.0,
        "Inter SemiBold 10",
        pango::Alignment::Left,
        (0.96, 0.96, 0.99, t),
    );

    let close_r = RectF {
        x: cx + card_w - 36.0,
        y: cy + 14.0,
        w: 24.0,
        h: 24.0,
    };
    hits.targets
        .push((HitTarget::CloseWindow(win.address.clone()), close_r));
    let close_hov = pointer_xy.is_some_and(|(mx, my)| close_r.contains(mx, my));

    let min_hov = if !is_minimized_card {
        let min_r = RectF {
            x: cx + card_w - 66.0,
            y: cy + 14.0,
            w: 24.0,
            h: 24.0,
        };
        hits.targets
            .push((HitTarget::MinimizeWindow(win.address.clone()), min_r));
        let mh = pointer_xy.is_some_and(|(mx, my)| min_r.contains(mx, my));
        if card_hov || close_hov || mh {
            rounded_rect_path(cr, min_r.x, min_r.y, min_r.w, min_r.h, 12.0);
            if mh {
                cr.set_source_rgba(1.0, 0.62, 0.04, 0.85 * t);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * t);
            }
            let _ = cr.fill();
            cr.set_source_rgba(0.96, 0.96, 0.99, t);
            cr.set_line_width(1.6);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.move_to(min_r.x + 7.5, min_r.y + 12.0);
            cr.line_to(min_r.x + 16.5, min_r.y + 12.0);
            let _ = cr.stroke();
        }
        mh
    } else {
        false
    };

    if card_hov || close_hov || min_hov {
        rounded_rect_path(cr, close_r.x, close_r.y, close_r.w, close_r.h, 12.0);
        if close_hov {
            cr.set_source_rgba(1.0, 0.27, 0.23, 0.90 * t);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * t);
        }
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "×",
            close_r.x,
            close_r.y + 1.5,
            close_r.w,
            "Inter Medium 11",
            pango::Alignment::Center,
            (0.96, 0.96, 0.99, t),
        );
    }

    let title_txt = if win.title.trim().is_empty() {
        app_name.as_str()
    } else {
        win.title.as_str()
    };

    if is_minimized_card {
        draw_pango_multiline(
            cr,
            title_txt,
            cx + 16.0,
            cy + 60.0,
            card_w - 32.0,
            "Inter Medium 9.2",
            (0.84, 0.86, 0.90, t),
        );
        let badge_w = 76.0;
        let badge_h = 22.0;
        let bx = cx + 16.0;
        let by = cy + card_h - badge_h - 12.0;
        rounded_rect_path(cr, bx, by, badge_w, badge_h, 11.0);
        cr.set_source_rgba(1.0, 0.65, 0.10, 0.22 * t);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "Minimized",
            bx,
            by + 4.0,
            badge_w,
            "Inter SemiBold 7.8",
            pango::Alignment::Center,
            (1.0, 0.80, 0.35, t),
        );
    } else {
        // Live window thumbnail preview (concentric rounded rect inside card).
        let thumb_x = cx + 12.0;
        let thumb_y = cy + 56.0;
        let thumb_w = (card_w - 24.0).max(40.0);
        let thumb_h = (card_h - 102.0).max(60.0);
        let thumb_r = 12.0;

        cr.save().ok();
        rounded_rect_path(cr, thumb_x, thumb_y, thumb_w, thumb_h, thumb_r);
        cr.clip();
        if let Some(surf) = thumbnail {
            let sw = surf.width() as f64;
            let sh = surf.height() as f64;
            if sw > 0.0 && sh > 0.0 {
                let scale = (thumb_w / sw).max(thumb_h / sh);
                let draw_w = sw * scale;
                let draw_h = sh * scale;
                let ox = thumb_x + (thumb_w - draw_w) * 0.5;
                let oy = thumb_y + (thumb_h - draw_h) * 0.5;
                cr.translate(ox, oy);
                cr.scale(scale, scale);
                let _ = cr.set_source_surface(surf, 0.0, 0.0);
                cr.source().set_filter(cairo::Filter::Bilinear);
                let _ = cr.paint_with_alpha(t);
            }
        } else {
            cr.set_source_rgba(0.08, 0.08, 0.11, 0.95 * t);
            cr.rectangle(thumb_x, thumb_y, thumb_w, thumb_h);
            let _ = cr.fill();
            draw_app_icon(
                cr,
                resolved.pixbuf.as_ref(),
                &class_lower,
                thumb_x + (thumb_w - 42.0) * 0.5,
                thumb_y + (thumb_h - 42.0) * 0.5,
                42.0,
                resolved.accent_rgb,
                0.78 * t,
            );
        }
        cr.restore().ok();

        rounded_rect_path(
            cr,
            thumb_x + 0.5,
            thumb_y + 0.5,
            thumb_w - 1.0,
            thumb_h - 1.0,
            thumb_r,
        );
        cr.set_source_rgba(1.0, 1.0, 1.0, (if card_hov { 0.18 } else { 0.10 }) * t);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        // Bottom bar: Float/Tile toggle pill on left + single-line window title on right.
        let mode_w = 64.0;
        let mode_h = 22.0;
        let mode_rect = RectF {
            x: cx + 14.0,
            y: cy + card_h - mode_h - 12.0,
            w: mode_w,
            h: mode_h,
        };
        hits.targets
            .push((HitTarget::ToggleWindowFloat(win.address.clone()), mode_rect));
        let mode_hov = pointer_xy.is_some_and(|(mx, my)| mode_rect.contains(mx, my));
        rounded_rect_path(cr, mode_rect.x, mode_rect.y, mode_w, mode_h, 11.0);
        if win.floating {
            cr.set_source_rgba(cr_a, cg_a, cb_a, (if mode_hov { 0.36 } else { 0.24 }) * t);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, (if mode_hov { 0.18 } else { 0.08 }) * t);
        }
        let _ = cr.fill();
        draw_pango_text(
            cr,
            if win.floating { "Floating" } else { "Tiled" },
            mode_rect.x,
            mode_rect.y + 4.0,
            mode_w,
            "Inter SemiBold 7.8",
            pango::Alignment::Center,
            (0.94, 0.95, 0.98, t),
        );

        draw_pango_text(
            cr,
            title_txt,
            mode_rect.x + mode_w + 10.0,
            mode_rect.y + 3.0,
            (card_w - mode_w - 38.0).max(40.0),
            "Inter Medium 8.6",
            pango::Alignment::Left,
            (0.76, 0.78, 0.84, t),
        );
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
    let r = (size * 0.24).clamp(6.0, 12.0);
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
            y + (size - 16.0) * 0.5,
            size,
            "Inter Bold 11",
            pango::Alignment::Center,
            (0.0, 0.0, 0.0, alpha),
        );
    }
    cr.restore().ok();
}

fn pretty_class_name(raw: &str) -> String {
    let base = raw.trim().rsplit('.').next().unwrap_or(raw).trim();
    let mut chars = base.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => "App".into(),
    }
}

fn resolve_icon_hint(class_key: &str, apps: &[AppRecord]) -> String {
    let lower = class_key.trim().to_ascii_lowercase();
    let short = lower.rsplit('.').next().unwrap_or(&lower);
    for app in apps {
        let id = app.id.trim_end_matches(".desktop").to_ascii_lowercase();
        let icon_lower = app.icon.as_deref().unwrap_or_default().to_ascii_lowercase();
        let matched = id == lower
            || id == short
            || icon_lower == lower
            || icon_lower == short
            || (short == "vscode" && (id.contains("code") || icon_lower.contains("vscode")))
            || (lower.starts_with("brave")
                && (id.contains("brave") || icon_lower.contains("brave")));
        if matched
            && let Some(ref ic) = app.icon
            && !ic.trim().is_empty()
        {
            return ic.clone();
        }
    }
    match short {
        "vscode" | "code-oss" | "code" => "visual-studio-code".into(),
        _ if lower.starts_with("brave") => "brave-browser".into(),
        _ => short.to_string(),
    }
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
