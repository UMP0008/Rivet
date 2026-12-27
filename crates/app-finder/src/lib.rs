mod palette;

use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::gio;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, DrawingArea, Entry, EventControllerMotion,
    EventControllerScroll, EventControllerScrollFlags, GestureClick, Image, Label, Orientation,
    Overlay,
};
use palette::PaletteItem;
use rivet_core::config::RivetConfig;
use rivet_core::fluid::{AnchorOrigin, FluidSpec};
use rivet_core::state::FinderState;
use rivet_dynamic_island::accent::IconAccentCache;
use rivet_services::clipboard::{ClipboardEntry, ClipboardHistory};
use rivet_services::desktop::{self, AppRecord};
use rivet_ui::fluid_surface::{
    BackdropCatcher, FluidWidget, LayerKeyboardPolicy, OpenTriggerSource,
    apply_settled_input_region, configure_layer_window, set_target_monitor,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Duration;

const FINDER_CSS: &str = include_str!("style.css");
pub const WINDOW_WIDTH: i32 = 416;
pub const WINDOW_HEIGHT: i32 = 516;
const PANEL_WIDTH: i32 = 388;
const PANEL_HEIGHT: i32 = 480;
const DWELL_LEAVE_RETRACT_MS: u64 = 350;
const GRID_COLS: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayItem<'a> {
    pub app: &'a AppRecord,
    pub is_fav: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplaySection<'a> {
    pub title: Option<&'static str>,
    pub items: Vec<DisplayItem<'a>>,
}

pub fn build_display_sections<'a>(
    apps: &'a [AppRecord],
    state: &FinderState,
    query: &str,
) -> Vec<DisplaySection<'a>> {
    let trimmed = query.trim();
    if !trimmed.is_empty() {
        let items = desktop::search_apps(apps, trimmed)
            .into_iter()
            .map(|app| DisplayItem {
                is_fav: state.is_favourite(&app.id),
                app,
            })
            .collect();
        return vec![DisplaySection { title: None, items }];
    }

    let mut sections = Vec::new();
    let mut shown_above = HashSet::new();

    let favourites: Vec<DisplayItem<'a>> = state
        .favourites
        .iter()
        .filter_map(|id| apps.iter().find(|app| &app.id == id))
        .map(|app| {
            shown_above.insert(app.id.as_str());
            DisplayItem { app, is_fav: true }
        })
        .collect();
    if !favourites.is_empty() {
        sections.push(DisplaySection {
            title: Some("Favourites"),
            items: favourites,
        });
    }

    let recents: Vec<DisplayItem<'a>> = state
        .recent
        .iter()
        .filter(|id| !shown_above.contains(id.as_str()))
        .filter_map(|id| apps.iter().find(|app| &app.id == id))
        .map(|app| DisplayItem { app, is_fav: false })
        .collect();
    if !recents.is_empty() {
        sections.push(DisplaySection {
            title: Some("Recent"),
            items: recents,
        });
    }

    if !apps.is_empty() {
        let all_items = apps
            .iter()
            .map(|app| DisplayItem {
                is_fav: state.is_favourite(&app.id),
                app,
            })
            .collect();
        sections.push(DisplaySection {
            title: Some("All"),
            items: all_items,
        });
    }

    sections
}

#[derive(Clone, Copy, Debug, Default)]
struct LifecycleGuard {
    closing: bool,
    generation: u64,
}

impl LifecycleGuard {
    fn begin_open(&mut self) {
        self.closing = false;
        self.generation = self.generation.wrapping_add(1);
    }

    fn begin_close(&mut self) -> Option<u64> {
        if self.closing {
            return None;
        }
        self.closing = true;
        self.generation = self.generation.wrapping_add(1);
        Some(self.generation)
    }

    fn should_finish_close(&self, token: u64) -> bool {
        self.closing && self.generation == token
    }

    fn finish_close(&mut self, token: u64) -> bool {
        if self.should_finish_close(token) {
            self.closing = false;
            true
        } else {
            false
        }
    }

    fn is_closing(&self) -> bool {
        self.closing
    }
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

#[derive(Clone, Debug)]
struct VisibleEntry {
    app_idx: usize,
    is_fav: bool,
}

struct FinderRuntime {
    apps: Vec<AppRecord>,
    state: FinderState,
    query: String,
    /// Flat ordered list of apps currently shown (used for keyboard navigation).
    entries: Vec<VisibleEntry>,
    /// Active Command Palette / Calculator / Clipboard items when a palette query matches.
    palette_items: Vec<PaletteItem>,
    clipboard_cache: Vec<ClipboardEntry>,
    /// Section boundaries `(label, start_index, count)` for grid mode.
    sections: Vec<(&'static str, usize, usize)>,
    selected: usize,
    scroll_y: f64,
    target_scroll_y: f64,
    max_scroll: f64,
    scroll_ticking: bool,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    hit_rects: Vec<(usize, RectF)>,
    accent_cache: IconAccentCache,
}

impl FinderRuntime {
    fn new(apps: Vec<AppRecord>, state: FinderState) -> Self {
        let mut rt = Self {
            apps,
            state,
            query: String::new(),
            entries: Vec::new(),
            palette_items: Vec::new(),
            clipboard_cache: ClipboardHistory::load().entries,
            sections: Vec::new(),
            selected: 0,
            scroll_y: 0.0,
            target_scroll_y: 0.0,
            max_scroll: 0.0,
            scroll_ticking: false,
            pointer_xy: None,
            pointer_cursor: false,
            hit_rects: Vec::new(),
            accent_cache: IconAccentCache::default(),
        };
        rt.rebuild();
        rt
    }

    fn rebuild(&mut self) {
        self.entries.clear();
        self.palette_items.clear();
        self.sections.clear();
        let trimmed = self.query.trim();

        if !trimmed.is_empty() {
            if trimmed.starts_with(':') {
                self.clipboard_cache = ClipboardHistory::load().entries;
            }
            self.palette_items = palette::build_palette_items(trimmed, &self.clipboard_cache);
            if !self.palette_items.is_empty() {
                self.selected = 0;
                self.scroll_y = 0.0;
                self.target_scroll_y = 0.0;
                return;
            }
            let matches = desktop::search_apps(&self.apps, trimmed);
            for app in matches {
                if let Some(idx) = self.apps.iter().position(|a| a.id == app.id) {
                    let is_fav = self.state.is_favourite(&app.id);
                    self.entries.push(VisibleEntry {
                        app_idx: idx,
                        is_fav,
                    });
                }
            }
            self.selected = 0;
            self.scroll_y = 0.0;
            self.target_scroll_y = 0.0;
            return;
        }

        // Grid mode: Pinned (Favourites) on top, then All Apps (deduplicated from Pinned).
        let mut seen = HashSet::new();
        let fav_start = self.entries.len();
        for id in &self.state.favourites {
            if let Some(idx) = self.apps.iter().position(|a| &a.id == id) {
                seen.insert(idx);
                self.entries.push(VisibleEntry {
                    app_idx: idx,
                    is_fav: true,
                });
            }
        }
        let fav_count = self.entries.len() - fav_start;
        if fav_count > 0 {
            self.sections.push(("Pinned", fav_start, fav_count));
        }

        let all_start = self.entries.len();
        for (idx, _) in self.apps.iter().enumerate() {
            if !seen.contains(&idx) {
                self.entries.push(VisibleEntry {
                    app_idx: idx,
                    is_fav: false,
                });
            }
        }
        let all_count = self.entries.len() - all_start;
        if all_count > 0 {
            self.sections.push(("Apps", all_start, all_count));
        }

        if self.selected >= self.entries.len() {
            self.selected = self.entries.len().saturating_sub(1);
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let total = if !self.palette_items.is_empty() {
            self.palette_items.len()
        } else {
            self.entries.len()
        };
        if total == 0 {
            return;
        }
        let len = total as isize;
        let next = (self.selected as isize + delta).clamp(0, len - 1) as usize;
        self.selected = next;
        self.ensure_selected_visible();
    }

    fn ensure_selected_visible(&mut self) {
        if !self.query.trim().is_empty() {
            return;
        }
        // Compute Y position of selected tile in grid mode and scroll smoothly into view.
        if let Some((_, rect)) = self.hit_rects.iter().find(|(i, _)| *i == self.selected) {
            let view_h = (PANEL_HEIGHT - 96) as f64;
            if rect.y < 8.0 {
                self.target_scroll_y = (self.target_scroll_y + rect.y - 12.0).max(0.0);
                self.scroll_y = self.target_scroll_y;
            } else if rect.y + rect.h > view_h - 8.0 {
                self.target_scroll_y = (self.target_scroll_y + (rect.y + rect.h - view_h + 12.0))
                    .clamp(0.0, self.max_scroll);
                self.scroll_y = self.target_scroll_y;
            }
        }
    }
}

type OpenFn = Rc<dyn Fn(OpenTriggerSource, Option<&gdk::Monitor>, bool)>;
type CloseHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[derive(Clone)]
pub struct AppFinderSurface {
    window: ApplicationWindow,
    fluid: FluidWidget,
    open_fn: OpenFn,
    close_fn: Rc<dyn Fn()>,
    lifecycle: Rc<RefCell<LifecycleGuard>>,
    on_close: CloseHook,
}

impl AppFinderSurface {
    pub fn mount(
        app: &Application,
        config: Rc<RefCell<RivetConfig>>,
        backdrop: BackdropCatcher,
    ) -> Self {
        install_finder_css();

        let runtime = Rc::new(RefCell::new(FinderRuntime::new(
            desktop::load_applications(),
            FinderState::load(),
        )));
        let lifecycle = Rc::new(RefCell::new(LifecycleGuard::default()));
        let needs_refresh = Rc::new(Cell::new(true));
        let auto_retract_on_leave = Rc::new(Cell::new(false));
        let leave_generation = Rc::new(Cell::new(0u64));

        let spec = FluidSpec::bottom_left(PANEL_WIDTH as f64, PANEL_HEIGHT as f64, 28.0);
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Application Finder")
            .default_width(WINDOW_WIDTH)
            .default_height(WINDOW_HEIGHT)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::BottomLeft,
            LayerKeyboardPolicy::ExclusiveWhenOpen,
            "rivet-app-finder",
        );

        let fluid = FluidWidget::new(
            spec,
            WINDOW_WIDTH,
            WINDOW_HEIGHT,
            config.borrow().animation_mode,
        );

        // Content container: custom Cairo spatial canvas on top, ergonomic thumb-anchored search capsule at bottom!
        let inner = gtk::Box::new(Orientation::Vertical, 10);
        inner.add_css_class("finder-content");
        inner.set_opacity(0.0);
        inner.set_margin_top(16);
        inner.set_margin_bottom(14);
        inner.set_margin_start(14);
        inner.set_margin_end(14);
        inner.set_size_request(PANEL_WIDTH - 28, PANEL_HEIGHT - 30);
        inner.set_halign(Align::Start);
        inner.set_valign(Align::End);
        inner.set_vexpand(false);

        let canvas = DrawingArea::new();
        canvas.set_hexpand(true);
        canvas.set_vexpand(true);
        inner.append(&canvas);

        let search_wrap = gtk::Box::new(Orientation::Horizontal, 8);
        search_wrap.add_css_class("finder-search-wrap");
        search_wrap.set_hexpand(true);

        let search_icon = Image::from_icon_name("system-search-symbolic");
        search_icon.set_pixel_size(15);
        search_icon.set_valign(Align::Center);
        search_icon.add_css_class("finder-search-icon");
        search_wrap.append(&search_icon);

        let search = Entry::builder()
            .placeholder_text("Apps · =calc · :clip · >cmd · ?web")
            .hexpand(true)
            .build();
        search.set_activates_default(false);
        search.add_css_class("finder-search");
        search.update_property(&[gtk::accessible::Property::Label(
            "Search installed applications",
        )]);
        search_wrap.append(&search);

        let enter_hint = Label::new(Some("↵"));
        enter_hint.set_valign(Align::Center);
        enter_hint.add_css_class("finder-enter-hint");
        search_wrap.append(&enter_hint);

        inner.append(&search_wrap);

        fluid.bind_content(&inner);

        let overlay = Overlay::new();
        overlay.set_child(Some(&fluid.area));
        overlay.add_overlay(&inner);
        window.set_child(Some(&overlay));

        // Draw custom Cairo spatial grid / ranked Hero search view
        {
            let rt_draw = runtime.clone();
            canvas.set_draw_func(move |_, cr, w, h| {
                let mut rt = rt_draw.borrow_mut();
                draw_finder_canvas(cr, w as f64, h as f64, &mut rt);
            });
        }

        let on_close: CloseHook = Rc::new(RefCell::new(None));
        let close_fn: Rc<dyn Fn()> = {
            let fluid = fluid.clone();
            let window = window.clone();
            let lifecycle = lifecycle.clone();
            let backdrop = backdrop.clone();
            let auto_retract = auto_retract_on_leave.clone();
            let leave_gen = leave_generation.clone();
            let on_close_cb = on_close.clone();
            Rc::new(move || {
                let Some(close_token) = lifecycle.borrow_mut().begin_close() else {
                    return;
                };
                auto_retract.set(false);
                leave_gen.set(leave_gen.get().wrapping_add(1));
                backdrop.hide();
                let window_hide = window.clone();
                let lifecycle_hide = lifecycle.clone();
                fluid.close(move || {
                    if lifecycle_hide.borrow_mut().finish_close(close_token) {
                        window_hide.set_visible(false);
                    }
                });
                if let Some(cb) = on_close_cb.borrow().as_ref() {
                    cb();
                }
            })
        };

        let launch_entry: Rc<dyn Fn(usize)> = {
            let rt_launch = runtime.clone();
            let close_fn = close_fn.clone();
            let needs_refresh = needs_refresh.clone();
            Rc::new(move |entry_idx: usize| {
                let palette_opt = {
                    let rt = rt_launch.borrow();
                    rt.palette_items.get(entry_idx).cloned()
                };
                if let Some(item) = palette_opt {
                    item.execute();
                    close_fn();
                    return;
                }
                let app_opt = {
                    let rt = rt_launch.borrow();
                    rt.entries
                        .get(entry_idx)
                        .and_then(|e| rt.apps.get(e.app_idx))
                        .cloned()
                };
                let Some(app) = app_opt else {
                    return;
                };
                if let Some(desktop_app) = gio::DesktopAppInfo::from_filename(&app.desktop_file) {
                    if let Err(err) = desktop_app.launch(&[], gio::AppLaunchContext::NONE) {
                        eprintln!("Rivet: failed to launch {}: {err}", app.name);
                        return;
                    }
                } else {
                    eprintln!(
                        "Rivet: could not load desktop entry {}",
                        app.desktop_file.display()
                    );
                    return;
                }
                {
                    let mut rt = rt_launch.borrow_mut();
                    rt.state.record_launch(&app.id);
                    if let Err(err) = rt.state.save() {
                        eprintln!("Rivet: could not save finder state: {err}");
                    }
                }
                needs_refresh.set(true);
                close_fn();
            })
        };

        // Pointer motion & hover selection
        let motion = EventControllerMotion::new();
        {
            let rt_m = runtime.clone();
            let canvas_m = canvas.clone();
            motion.connect_motion(move |_, x, y| {
                let cursor_changed = {
                    let mut rt = rt_m.borrow_mut();
                    rt.pointer_xy = Some((x, y));
                    let hit = rt
                        .hit_rects
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .map(|(i, _)| *i);
                    if let Some(idx) = hit {
                        rt.selected = idx;
                    }
                    let clickable = hit.is_some();
                    let ch = rt.pointer_cursor != clickable;
                    rt.pointer_cursor = clickable;
                    ch.then_some(clickable)
                };
                if let Some(clickable) = cursor_changed {
                    canvas_m.set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                canvas_m.queue_draw();
            });
        }
        {
            let rt_l = runtime.clone();
            let canvas_l = canvas.clone();
            motion.connect_leave(move |_| {
                let mut rt = rt_l.borrow_mut();
                rt.pointer_xy = None;
                let had = rt.pointer_cursor;
                rt.pointer_cursor = false;
                drop(rt);
                if had {
                    canvas_l.set_cursor_from_name(None);
                }
                canvas_l.queue_draw();
            });
        }
        canvas.add_controller(motion);

        // Left-click launches app
        let left_click = GestureClick::new();
        left_click.set_button(1);
        {
            let rt_c = runtime.clone();
            let launch = launch_entry.clone();
            left_click.connect_pressed(move |_, _, x, y| {
                let hit = rt_c
                    .borrow()
                    .hit_rects
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(i, _)| *i);
                if let Some(idx) = hit {
                    launch(idx);
                }
            });
        }
        canvas.add_controller(left_click);

        // Right-click toggles Pin/Unpin cleanly
        let right_click = GestureClick::new();
        right_click.set_button(3);
        {
            let rt_rc = runtime.clone();
            let canvas_rc = canvas.clone();
            right_click.connect_pressed(move |_, _, x, y| {
                let mut rt = rt_rc.borrow_mut();
                let hit = rt
                    .hit_rects
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(i, _)| *i);
                if let Some(idx) = hit
                    && let Some(app_id) = rt
                        .entries
                        .get(idx)
                        .and_then(|e| rt.apps.get(e.app_idx))
                        .map(|a| a.id.clone())
                {
                    rt.state.toggle_favourite(&app_id);
                    let _ = rt.state.save();
                    rt.rebuild();
                }
                drop(rt);
                canvas_rc.queue_draw();
            });
        }
        canvas.add_controller(right_click);

        // Smooth 60fps damped wheel scroll (0% CPU when settled)
        let scroll = EventControllerScroll::new(EventControllerScrollFlags::VERTICAL);
        {
            let rt_s = runtime.clone();
            let canvas_s = canvas.clone();
            scroll.connect_scroll(move |_, _, dy| {
                let start_tick = {
                    let mut rt = rt_s.borrow_mut();
                    rt.target_scroll_y = (rt.target_scroll_y + dy * 54.0).clamp(0.0, rt.max_scroll);
                    if !rt.scroll_ticking {
                        rt.scroll_ticking = true;
                        true
                    } else {
                        false
                    }
                };
                if start_tick {
                    let rt_t = rt_s.clone();
                    canvas_s.add_tick_callback(move |area, _| {
                        let done = {
                            let mut rt = rt_t.borrow_mut();
                            let diff = rt.target_scroll_y - rt.scroll_y;
                            if diff.abs() < 0.4 {
                                rt.scroll_y = rt.target_scroll_y;
                                rt.scroll_ticking = false;
                                true
                            } else {
                                rt.scroll_y += diff * 0.28;
                                false
                            }
                        };
                        area.queue_draw();
                        if done {
                            glib::ControlFlow::Break
                        } else {
                            glib::ControlFlow::Continue
                        }
                    });
                }
                glib::Propagation::Stop
            });
        }
        canvas.add_controller(scroll);

        // Search typing updates canvas live
        {
            let rt_q = runtime.clone();
            let canvas_q = canvas.clone();
            let hint_q = enter_hint.clone();
            let auto_retract = auto_retract_on_leave.clone();
            search.connect_changed(move |entry| {
                auto_retract.set(false);
                let text = entry.text().to_string();
                let mut rt = rt_q.borrow_mut();
                rt.query = text;
                rt.rebuild();
                let count = if !rt.palette_items.is_empty() {
                    rt.palette_items.len()
                } else {
                    rt.entries.len()
                };
                let searching = !rt.query.trim().is_empty();
                drop(rt);
                if searching {
                    hint_q.set_text(&format!("{count} · ↵"));
                } else {
                    hint_q.set_text("↵");
                }
                canvas_q.queue_draw();
            });
        }

        // Capture-phase keyboard navigation (Enter launches, arrows move grid/list, Escape clears/closes)
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let rt_k = runtime.clone();
            let canvas_k = canvas.clone();
            let search_k = search.clone();
            let close_fn_k = close_fn.clone();
            let launch_k = launch_entry.clone();
            keys.connect_key_pressed(move |_, keyval, _, _| {
                let searching = !rt_k.borrow().query.trim().is_empty();
                match keyval {
                    gdk::Key::Escape => {
                        if searching {
                            search_k.set_text("");
                        } else {
                            close_fn_k();
                        }
                        glib::Propagation::Stop
                    }
                    gdk::Key::Return | gdk::Key::KP_Enter => {
                        let sel = rt_k.borrow().selected;
                        launch_k(sel);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Down => {
                        let step = if searching { -1 } else { GRID_COLS as isize };
                        rt_k.borrow_mut().move_selection(step);
                        canvas_k.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Up => {
                        let step = if searching { 1 } else { -(GRID_COLS as isize) };
                        rt_k.borrow_mut().move_selection(step);
                        canvas_k.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Right if !searching => {
                        rt_k.borrow_mut().move_selection(1);
                        canvas_k.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Left if !searching => {
                        rt_k.borrow_mut().move_selection(-1);
                        canvas_k.queue_draw();
                        glib::Propagation::Stop
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        window.add_controller(keys);

        // Edge-dwell auto-retract when pointer leaves the finder panel without typing
        let panel_motion = EventControllerMotion::new();
        {
            let leave_gen = leave_generation.clone();
            panel_motion.connect_enter(move |_, _, _| {
                leave_gen.set(leave_gen.get().wrapping_add(1));
            });
        }
        {
            let auto_retract = auto_retract_on_leave.clone();
            let leave_gen = leave_generation.clone();
            let close_fn_leave = close_fn.clone();
            panel_motion.connect_leave(move |_| {
                if !auto_retract.get() {
                    return;
                }
                let token = leave_gen.get().wrapping_add(1);
                leave_gen.set(token);
                let leave_gen_inner = leave_gen.clone();
                let auto_inner = auto_retract.clone();
                let close_inner = close_fn_leave.clone();
                glib::timeout_add_local_once(
                    Duration::from_millis(DWELL_LEAVE_RETRACT_MS),
                    move || {
                        if auto_inner.get() && leave_gen_inner.get() == token {
                            close_inner();
                        }
                    },
                );
            });
        }
        window.add_controller(panel_motion);

        let open_fn: OpenFn = {
            let window = window.clone();
            let fluid = fluid.clone();
            let search = search.clone();
            let canvas = canvas.clone();
            let rt_open = runtime.clone();
            let lifecycle = lifecycle.clone();
            let needs_refresh = needs_refresh.clone();
            let backdrop = backdrop.clone();
            let close_for_backdrop = close_fn.clone();
            let auto_retract = auto_retract_on_leave.clone();
            let leave_gen = leave_generation.clone();
            Rc::new(
                move |source: OpenTriggerSource,
                      monitor: Option<&gdk::Monitor>,
                      skip_backdrop: bool| {
                    lifecycle.borrow_mut().begin_open();
                    auto_retract.set(source == OpenTriggerSource::EdgeDwell);
                    leave_gen.set(leave_gen.get().wrapping_add(1));

                    set_target_monitor(&window, monitor);
                    if !skip_backdrop {
                        backdrop.show(monitor, close_for_backdrop.clone());
                    }
                    if needs_refresh.replace(false) {
                        let mut rt = rt_open.borrow_mut();
                        rt.state = FinderState::load();
                        rt.query.clear();
                        rt.scroll_y = 0.0;
                        rt.target_scroll_y = 0.0;
                        rt.selected = 0;
                        rt.rebuild();
                    }
                    if !search.text().is_empty() {
                        search.set_text("");
                    }
                    window.present();
                    apply_settled_input_region(&window, spec, WINDOW_WIDTH, WINDOW_HEIGHT);
                    fluid.open();
                    search.grab_focus();
                    canvas.queue_draw();
                },
            )
        };

        Self {
            window,
            fluid,
            open_fn,
            close_fn,
            lifecycle,
            on_close,
        }
    }

    pub fn set_on_close_handler(&self, handler: impl Fn() + 'static) {
        *self.on_close.borrow_mut() = Some(Rc::new(handler));
    }

    pub fn open(&self, source: OpenTriggerSource, monitor: Option<&gdk::Monitor>) {
        (self.open_fn)(source, monitor, false);
    }

    pub fn open_for_overview(&self, monitor: Option<&gdk::Monitor>) {
        (self.open_fn)(OpenTriggerSource::Shortcut, monitor, true);
    }

    pub fn close(&self) {
        (self.close_fn)();
    }

    pub fn toggle(&self, monitor: Option<&gdk::Monitor>) {
        if self.is_open() {
            self.close();
        } else {
            self.open(OpenTriggerSource::Shortcut, monitor);
        }
    }

    pub fn is_open(&self) -> bool {
        self.window.is_visible() && !self.lifecycle.borrow().is_closing()
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.fluid.set_animation_mode(cfg.animation_mode);
    }
}

fn draw_finder_canvas(cr: &cairo::Context, w: f64, h: f64, rt: &mut FinderRuntime) {
    rt.hit_rects.clear();
    if w <= 1.0 || h <= 1.0 {
        return;
    }

    let searching = !rt.query.trim().is_empty();
    if !rt.palette_items.is_empty() {
        draw_palette_results(cr, w, h, rt);
        return;
    }
    if rt.entries.is_empty() {
        let empty_msg = if rt.query.trim().starts_with(':') {
            "Clipboard history is empty"
        } else if searching {
            "No matching apps or commands"
        } else {
            "No applications found"
        };
        draw_pango_text(
            cr,
            empty_msg,
            0.0,
            h * 0.45,
            w,
            "Inter Medium 10.5",
            pango::Alignment::Center,
            (0.48, 0.50, 0.56, 1.0),
        );
        rt.max_scroll = 0.0;
        return;
    }

    if searching {
        draw_search_results(cr, w, h, rt);
    } else {
        draw_spatial_grid(cr, w, h, rt);
    }
}

fn draw_palette_results(cr: &cairo::Context, w: f64, h: f64, rt: &mut FinderRuntime) {
    rt.max_scroll = 0.0;
    rt.scroll_y = 0.0;

    let hero_h = 74.0;
    let row_h = 54.0;
    let gap = 8.0;
    let hero_y = (h - hero_h - 4.0).max(4.0);

    if let Some(item) = rt.palette_items.first().cloned() {
        let rect = RectF {
            x: 0.0,
            y: hero_y,
            w,
            h: hero_h,
        };
        rt.hit_rects.push((0, rect));
        let selected = rt.selected == 0;
        let (ar, ag, ab) = item.accent_rgb();

        rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 20.0);
        if selected {
            cr.set_source_rgba(ar, ag, ab, 0.16);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
        }
        let _ = cr.fill();

        rounded_rect_path(
            cr,
            rect.x + 0.5,
            rect.y + 0.5,
            rect.w - 1.0,
            rect.h - 1.0,
            19.5,
        );
        cr.set_source_rgba(ar, ag, ab, if selected { 0.52 } else { 0.16 });
        cr.set_line_width(1.2);
        let _ = cr.stroke();

        // Squircle icon glyph
        rounded_rect_path(cr, rect.x + 16.0, rect.y + 17.0, 40.0, 40.0, 12.0);
        cr.set_source_rgba(ar, ag, ab, 0.22);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            item.icon_glyph(),
            rect.x + 16.0,
            rect.y + 25.0,
            40.0,
            "Inter Bold 14",
            pango::Alignment::Center,
            (ar, ag, ab, 1.0),
        );

        let tx = rect.x + 68.0;
        let tw = rect.w - 154.0;
        draw_pango_text(
            cr,
            item.title(),
            tx,
            rect.y + 16.0,
            tw,
            "Inter Bold 12.5",
            pango::Alignment::Left,
            (0.98, 0.99, 1.0, 1.0),
        );
        draw_pango_text(
            cr,
            &item.subtitle(),
            tx,
            rect.y + 41.0,
            tw,
            "Inter Medium 8.4",
            pango::Alignment::Left,
            (0.66, 0.68, 0.75, 0.94),
        );

        let pill_w = 72.0;
        let pill_h = 26.0;
        let px = rect.x + rect.w - pill_w - 14.0;
        let py = rect.y + (rect.h - pill_h) * 0.5;
        rounded_rect_path(cr, px, py, pill_w, pill_h, 13.0);
        cr.set_source_rgba(ar, ag, ab, if selected { 0.30 } else { 0.14 });
        let _ = cr.fill();
        draw_pango_text(
            cr,
            item.badge(),
            px,
            py + 5.5,
            pill_w,
            "Inter SemiBold 8.2",
            pango::Alignment::Center,
            (0.98, 0.98, 1.0, 0.96),
        );
    }

    let mut cur_y = hero_y - gap - row_h;
    for idx in 1..rt.palette_items.len() {
        if cur_y < 4.0 {
            break;
        }
        let item = rt.palette_items[idx].clone();
        let rect = RectF {
            x: 0.0,
            y: cur_y,
            w,
            h: row_h,
        };
        rt.hit_rects.push((idx, rect));
        let selected = rt.selected == idx;
        let (ar, ag, ab) = item.accent_rgb();

        rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 15.0);
        if selected {
            cr.set_source_rgba(ar, ag, ab, 0.16);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.035);
        }
        let _ = cr.fill();
        if selected {
            rounded_rect_path(
                cr,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                14.5,
            );
            cr.set_source_rgba(ar, ag, ab, 0.45);
            cr.set_line_width(1.1);
            let _ = cr.stroke();
        }

        rounded_rect_path(cr, rect.x + 12.0, rect.y + 12.0, 30.0, 30.0, 9.0);
        cr.set_source_rgba(ar, ag, ab, 0.18);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            item.icon_glyph(),
            rect.x + 12.0,
            rect.y + 18.0,
            30.0,
            "Inter Bold 10.5",
            pango::Alignment::Center,
            (ar, ag, ab, 0.96),
        );

        let tx = rect.x + 52.0;
        let tw = rect.w - 68.0;
        draw_pango_text(
            cr,
            item.title(),
            tx,
            rect.y + 9.0,
            tw,
            "Inter SemiBold 9.5",
            pango::Alignment::Left,
            (0.95, 0.96, 0.99, 0.98),
        );
        draw_pango_text(
            cr,
            &item.subtitle(),
            tx,
            rect.y + 28.0,
            tw,
            "Inter Medium 8.0",
            pango::Alignment::Left,
            (0.60, 0.62, 0.68, 0.90),
        );

        cur_y -= row_h + gap;
    }
}

/// Bottom-anchored spatial search view:
/// #1 Top Match sits as a Hero Quick-Launch card directly above the search bar,
/// with runner-up matches stacked cleanly above it!
fn draw_search_results(cr: &cairo::Context, w: f64, h: f64, rt: &mut FinderRuntime) {
    rt.max_scroll = 0.0;
    rt.scroll_y = 0.0;

    let hero_h = 74.0;
    let row_h = 52.0;
    let gap = 8.0;

    // Draw #1 Top Match as Hero Card right at the bottom (closest to the search capsule!)
    let hero_y = (h - hero_h - 4.0).max(4.0);
    if let Some(entry) = rt.entries.first().cloned()
        && let Some(app) = rt.apps.get(entry.app_idx).cloned()
    {
        let rect = RectF {
            x: 0.0,
            y: hero_y,
            w,
            h: hero_h,
        };
        rt.hit_rects.push((0, rect));
        let selected = rt.selected == 0;
        let icon_hint = app.icon.as_deref().unwrap_or("");
        let resolved = rt.accent_cache.resolve(&app.name, icon_hint);
        let (ar, ag, ab) = resolved.accent_rgb;

        rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 20.0);
        if selected {
            cr.set_source_rgba(ar, ag, ab, 0.16);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.06);
        }
        let _ = cr.fill();

        rounded_rect_path(
            cr,
            rect.x + 0.5,
            rect.y + 0.5,
            rect.w - 1.0,
            rect.h - 1.0,
            19.5,
        );
        if selected {
            cr.set_source_rgba(ar, ag, ab, 0.52);
            cr.set_line_width(1.25);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
            cr.set_line_width(1.0);
        }
        let _ = cr.stroke();

        draw_centered_icon(
            cr,
            resolved.pixbuf.as_ref(),
            &app.name,
            rect.x + 38.0,
            rect.y + rect.h * 0.5,
            40.0,
            resolved.accent_rgb,
        );

        let tx = rect.x + 70.0;
        let tw = rect.w - 154.0;
        draw_pango_text(
            cr,
            &app.name,
            tx,
            rect.y + 18.0,
            tw,
            "Inter SemiBold 11.5",
            pango::Alignment::Left,
            (0.98, 0.98, 1.0, 1.0),
        );
        if let Some(sub) = app.generic_name.as_deref() {
            draw_pango_text(
                cr,
                sub,
                tx,
                rect.y + 40.0,
                tw,
                "Inter Medium 8.8",
                pango::Alignment::Left,
                (0.68, 0.70, 0.76, 0.92),
            );
        }

        // Crisp "Launch" pill on the right of the Hero Card
        let pill_w = 68.0;
        let pill_h = 26.0;
        let px = rect.x + rect.w - pill_w - 14.0;
        let py = rect.y + (rect.h - pill_h) * 0.5;
        rounded_rect_path(cr, px, py, pill_w, pill_h, 13.0);
        cr.set_source_rgba(ar, ag, ab, if selected { 0.30 } else { 0.14 });
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "Open ↵",
            px,
            py + 5.5,
            pill_w,
            "Inter SemiBold 8.2",
            pango::Alignment::Center,
            (0.98, 0.98, 1.0, 0.96),
        );
    }

    // Stack runner-up matches cleanly above the Hero Card
    let mut cur_y = hero_y - gap - row_h;
    for idx in 1..rt.entries.len() {
        if cur_y < 4.0 {
            break;
        }
        let entry = rt.entries[idx].clone();
        let Some(app) = rt.apps.get(entry.app_idx).cloned() else {
            continue;
        };
        let rect = RectF {
            x: 0.0,
            y: cur_y,
            w,
            h: row_h,
        };
        rt.hit_rects.push((idx, rect));
        let selected = rt.selected == idx;
        let icon_hint = app.icon.as_deref().unwrap_or("");
        let resolved = rt.accent_cache.resolve(&app.name, icon_hint);
        let (ar, ag, ab) = resolved.accent_rgb;

        rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 15.0);
        if selected {
            cr.set_source_rgba(ar, ag, ab, 0.16);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.03);
        }
        let _ = cr.fill();
        if selected {
            rounded_rect_path(
                cr,
                rect.x + 0.5,
                rect.y + 0.5,
                rect.w - 1.0,
                rect.h - 1.0,
                14.5,
            );
            cr.set_source_rgba(ar, ag, ab, 0.45);
            cr.set_line_width(1.1);
            let _ = cr.stroke();
        }

        draw_centered_icon(
            cr,
            resolved.pixbuf.as_ref(),
            &app.name,
            rect.x + 28.0,
            rect.y + rect.h * 0.5,
            28.0,
            resolved.accent_rgb,
        );

        let tx = rect.x + 54.0;
        let tw = rect.w - 70.0;
        draw_pango_text(
            cr,
            &app.name,
            tx,
            rect.y + 9.0,
            tw,
            "Inter SemiBold 9.8",
            pango::Alignment::Left,
            (0.95, 0.96, 0.99, 0.98),
        );
        if let Some(sub) = app.generic_name.as_deref() {
            draw_pango_text(
                cr,
                sub,
                tx,
                rect.y + 27.5,
                tw,
                "Inter Medium 8.2",
                pango::Alignment::Left,
                (0.60, 0.62, 0.68, 0.90),
            );
        }

        cur_y -= row_h + gap;
    }
}

/// 4-column visual OLED app grid with exact pixel-centered icons & per-app accent selection.
fn draw_spatial_grid(cr: &cairo::Context, w: f64, h: f64, rt: &mut FinderRuntime) {
    let scrollbar_pad = 8.0;
    let usable_w = (w - scrollbar_pad).max(200.0);
    let gap_x = 6.0;
    let gap_y = 6.0;
    let tile_w = ((usable_w - gap_x * (GRID_COLS as f64 - 1.0)) / GRID_COLS as f64).floor();
    let tile_h = 82.0;

    cr.save().ok();
    cr.rectangle(0.0, 0.0, w, h);
    cr.clip();

    let sections = rt.sections.clone();
    let mut y = 2.0 - rt.scroll_y;

    for (sec_idx, (title, start, count)) in sections.iter().enumerate() {
        if sec_idx > 0 {
            y += 8.0;
        }
        if y + 20.0 >= -10.0 && y <= h + 10.0 {
            draw_pango_text(
                cr,
                title,
                6.0,
                y,
                usable_w - 12.0,
                "Inter SemiBold 8.2",
                pango::Alignment::Left,
                (0.45, 0.47, 0.53, 0.90),
            );
        }
        y += 20.0;

        let rows = (*count).div_ceil(GRID_COLS);
        for local_i in 0..*count {
            let entry_idx = start + local_i;
            let r = local_i / GRID_COLS;
            let c = local_i % GRID_COLS;
            let tx = (c as f64 * (tile_w + gap_x)).round();
            let ty = (y + r as f64 * (tile_h + gap_y)).round();

            if ty + tile_h < -8.0 || ty > h + 8.0 {
                continue;
            }

            let entry = rt.entries[entry_idx].clone();
            let Some(app) = rt.apps.get(entry.app_idx).cloned() else {
                continue;
            };

            let rect = RectF {
                x: tx,
                y: ty,
                w: tile_w,
                h: tile_h,
            };
            rt.hit_rects.push((entry_idx, rect));

            let selected = rt.selected == entry_idx;
            let hovered = rt.pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
            let icon_hint = app.icon.as_deref().unwrap_or("");
            let resolved = rt.accent_cache.resolve(&app.name, icon_hint);
            let (ar, ag, ab) = resolved.accent_rgb;

            // Weightless AMOLED design: resting icons sit directly on #000000 with zero box clutter;
            // only hovered/selected tiles show a clean soft pill highlight.
            if selected || hovered {
                rounded_rect_path(cr, tx, ty, tile_w, tile_h, 16.0);
                if selected {
                    cr.set_source_rgba(ar, ag, ab, 0.16);
                } else {
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.08);
                }
                let _ = cr.fill();
            }

            if entry.is_fav {
                cr.set_source_rgba(0.92, 0.58, 0.34, 0.90);
                cr.arc(
                    tx + tile_w - 10.0,
                    ty + 10.0,
                    2.4,
                    0.0,
                    std::f64::consts::TAU,
                );
                let _ = cr.fill();
            }

            draw_centered_icon(
                cr,
                resolved.pixbuf.as_ref(),
                &app.name,
                tx + tile_w * 0.5,
                ty + 30.0,
                36.0,
                resolved.accent_rgb,
            );

            draw_pango_text(
                cr,
                &app.name,
                tx + 4.0,
                ty + 56.0,
                tile_w - 8.0,
                if selected {
                    "Inter SemiBold 8.0"
                } else {
                    "Inter Medium 7.9"
                },
                pango::Alignment::Center,
                if selected || hovered {
                    (0.98, 0.98, 1.0, 1.0)
                } else {
                    (0.76, 0.78, 0.84, 0.90)
                },
            );
        }

        y += rows as f64 * (tile_h + gap_y);
    }

    let total_content_h = y + rt.scroll_y;
    rt.max_scroll = (total_content_h - h + 6.0).max(0.0);
    if rt.scroll_y > rt.max_scroll {
        rt.scroll_y = rt.max_scroll;
        rt.target_scroll_y = rt.max_scroll;
    }

    cr.restore().ok();

    // Slim 3px custom overlay scroll pill on the right edge
    if rt.max_scroll > 1.0 {
        let ratio = (h / total_content_h.max(1.0)).clamp(0.12, 1.0);
        let thumb_h = (h * ratio).max(28.0);
        let frac = (rt.scroll_y / rt.max_scroll).clamp(0.0, 1.0);
        let thumb_y = frac * (h - thumb_h);
        rounded_rect_path(cr, w - 3.5, thumb_y, 3.0, thumb_h, 1.5);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22);
        let _ = cr.fill();
    }
}

/// Draws an app icon with exact aspect-preserving pixel centering around `(cx, cy)`.
fn draw_centered_icon(
    cr: &cairo::Context,
    pixbuf: Option<&Pixbuf>,
    name: &str,
    cx: f64,
    cy: f64,
    size: f64,
    accent: (f64, f64, f64),
) {
    if let Some(pb) = pixbuf {
        let pw = pb.width().max(1) as f64;
        let ph = pb.height().max(1) as f64;
        let scale = (size / pw).min(size / ph);
        let dw = pw * scale;
        let dh = ph * scale;
        let ox = (cx - dw * 0.5).round();
        let oy = (cy - dh * 0.5).round();
        cr.save().ok();
        cr.translate(ox, oy);
        cr.scale(scale, scale);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();
    } else {
        let r = (size * 0.28).clamp(8.0, 12.0);
        let x = (cx - size * 0.5).round();
        let y = (cy - size * 0.5).round();
        rounded_rect_path(cr, x, y, size, size, r);
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.24);
        let _ = cr.fill();
        let initial = name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "A".to_string());
        draw_pango_text(
            cr,
            &initial,
            x,
            y + size * 0.24,
            size,
            "Inter Bold 13",
            pango::Alignment::Center,
            (0.96, 0.97, 1.0, 0.95),
        );
    }
}

fn rounded_rect_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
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
    layout.set_font_description(Some(&pango::FontDescription::from_string(font_desc)));
    layout.set_width((max_w * pango::SCALE as f64) as i32);
    layout.set_alignment(align);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_text(text);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}

fn install_finder_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let css = gtk::CssProvider::new();
    css.load_from_data(FINDER_CSS);
    gtk::style_context_add_provider_for_display(
        &display,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_app(id: &str, name: &str) -> AppRecord {
        AppRecord {
            id: id.into(),
            name: name.into(),
            generic_name: None,
            comment: None,
            keywords: vec![],
            icon: None,
            desktop_file: PathBuf::from(format!("/usr/share/applications/{id}.desktop")),
        }
    }

    #[test]
    fn empty_query_groups_favourites_then_unpinned_recents_then_all() {
        let apps = vec![
            sample_app("alpha", "Alpha"),
            sample_app("beta", "Beta"),
            sample_app("gamma", "Gamma"),
        ];
        let mut state = FinderState::default();
        state.toggle_favourite("gamma");
        state.record_launch("gamma");
        state.record_launch("beta");

        let sections = build_display_sections(&apps, &state, "");
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].title, Some("Favourites"));
        assert_eq!(sections[0].items.len(), 1);
        assert_eq!(sections[0].items[0].app.id, "gamma");
        assert_eq!(sections[1].title, Some("Recent"));
        assert_eq!(sections[1].items.len(), 1);
        assert_eq!(sections[1].items[0].app.id, "beta");
        assert_eq!(sections[2].title, Some("All"));
        assert_eq!(sections[2].items.len(), 3);
    }

    #[test]
    fn search_query_returns_single_unheaded_ranked_section() {
        let apps = vec![
            sample_app("firefox", "Firefox"),
            sample_app("files", "Files"),
            sample_app("kitty", "Kitty"),
        ];
        let sections = build_display_sections(&apps, &FinderState::default(), "fi");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, None);
        assert_eq!(sections[0].items.len(), 2);
    }

    #[test]
    fn stale_close_token_does_not_hide_reopened_window() {
        let mut guard = LifecycleGuard::default();
        guard.begin_open();
        let close_token = guard.begin_close().expect("close starts");
        assert!(guard.should_finish_close(close_token));

        guard.begin_open();
        assert!(!guard.should_finish_close(close_token));
        assert!(!guard.finish_close(close_token));
        assert!(!guard.is_closing());
    }
}
