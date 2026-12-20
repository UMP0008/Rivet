use rivet_core::config::RivetConfig;
use rivet_core::fluid::{AnchorOrigin, FluidSpec};
use rivet_core::state::FinderState;
use rivet_services::desktop::{self, AppRecord};
use rivet_ui::fluid_surface::{
    BackdropCatcher, FluidWidget, LayerKeyboardPolicy, OpenTriggerSource,
    apply_settled_input_region, configure_layer_window, set_target_monitor,
};
use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Button, Entry, EventControllerMotion, Image, Label,
    ListBox, ListBoxRow, Orientation, Overlay, ScrolledWindow,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

const FINDER_CSS: &str = include_str!("style.css");
pub const WINDOW_WIDTH: i32 = 424;
pub const WINDOW_HEIGHT: i32 = 568;
const PANEL_WIDTH: i32 = 396;
const PANEL_HEIGHT: i32 = 532;
const DWELL_LEAVE_RETRACT_MS: u64 = 350;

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

        let apps = Rc::new(desktop::load_applications());
        let state = Rc::new(RefCell::new(FinderState::load()));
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

        let inner = gtk::Box::new(Orientation::Vertical, 10);
        inner.add_css_class("finder-content");
        inner.set_opacity(0.0);
        inner.set_margin_top(18);
        inner.set_margin_bottom(14);
        inner.set_margin_start(16);
        inner.set_margin_end(16);
        inner.set_size_request(PANEL_WIDTH - 32, PANEL_HEIGHT - 32);
        inner.set_halign(Align::Start);
        inner.set_valign(Align::End);
        inner.set_vexpand(false);

        let search_wrap = gtk::Box::new(Orientation::Horizontal, 8);
        search_wrap.add_css_class("finder-search-wrap");
        search_wrap.set_hexpand(true);

        let search_icon = Image::from_icon_name("system-search-symbolic");
        search_icon.set_pixel_size(15);
        search_icon.set_valign(Align::Center);
        search_icon.add_css_class("finder-search-icon");
        search_wrap.append(&search_icon);

        let search = Entry::builder()
            .placeholder_text("Search apps…")
            .hexpand(true)
            .build();
        search.set_activates_default(false);
        search.add_css_class("finder-search");
        search.update_property(&[gtk::accessible::Property::Label("Search installed applications")]);
        search_wrap.append(&search);

        let enter_hint = Label::new(Some("↵"));
        enter_hint.set_valign(Align::Center);
        enter_hint.add_css_class("finder-enter-hint");
        search_wrap.append(&enter_hint);

        inner.append(&search_wrap);

        let list = ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.add_css_class("finder-list");
        list.update_property(&[gtk::accessible::Property::Label("Applications list")]);

        let scroller = ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&list)
            .build();
        inner.append(&scroller);

        fluid.bind_content(&inner);

        let overlay = Overlay::new();
        overlay.set_child(Some(&fluid.area));
        overlay.add_overlay(&inner);
        window.set_child(Some(&overlay));

        let refresh_ctx = RefreshContext {
            list: list.clone(),
            scroller: scroller.clone(),
            search: search.clone(),
            apps: apps.clone(),
            state: state.clone(),
        };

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
                if let Some(cb) = on_close_cb.borrow().clone() {
                    cb();
                }
                let win = window.clone();
                let lifecycle_done = lifecycle.clone();
                fluid.close(move || {
                    glib::idle_add_local_once(move || {
                        if lifecycle_done.borrow_mut().finish_close(close_token) {
                            win.set_visible(false);
                        }
                    });
                });
            })
        };

        let open_fn: OpenFn = {
            let window = window.clone();
            let fluid = fluid.clone();
            let inner = inner.clone();
            let search = search.clone();
            let refresh_ctx = refresh_ctx.clone();
            let lifecycle = lifecycle.clone();
            let needs_refresh = needs_refresh.clone();
            let backdrop = backdrop.clone();
            let close_for_backdrop = close_fn.clone();
            let auto_retract = auto_retract_on_leave.clone();
            let leave_gen = leave_generation.clone();
            Rc::new(move |source, monitor, use_backdrop| {
                lifecycle.borrow_mut().begin_open();
                auto_retract.set(source == OpenTriggerSource::EdgeDwell);
                leave_gen.set(leave_gen.get().wrapping_add(1));
                inner.set_opacity(0.0);

                if !window.is_visible() {
                    set_target_monitor(&window, monitor);
                }

                let cleared_search = if !search.text().is_empty() {
                    search.set_text("");
                    true
                } else {
                    false
                };
                if needs_refresh.replace(false) && !cleared_search {
                    refresh_ctx.populate();
                }

                if use_backdrop {
                    backdrop.show(monitor, close_for_backdrop.clone());
                }
                fluid.open();
                window.present();
                apply_settled_input_region(&window, spec, WINDOW_WIDTH, WINDOW_HEIGHT);
                search.grab_focus();
            })
        };

        // Hide instead of destroying on compositor close requests so re-open stays instant.
        let close_for_req = close_fn.clone();
        window.connect_close_request(move |_| {
            close_for_req();
            glib::Propagation::Stop
        });

        // Typing into search pins an edge-dwell session open so it doesn't auto-retract.
        let refresh_for_search = refresh_ctx.clone();
        let auto_retract_search = auto_retract_on_leave.clone();
        search.connect_changed(move |entry| {
            if !entry.text().is_empty() {
                auto_retract_search.set(false);
            }
            refresh_for_search.populate();
        });

        // Auto-retract dwell-opened sessions after pointer leaves for 350 ms.
        let motion = EventControllerMotion::new();
        let leave_gen_enter = leave_generation.clone();
        motion.connect_enter(move |_, _, _| {
            leave_gen_enter.set(leave_gen_enter.get().wrapping_add(1));
        });
        let leave_gen_exit = leave_generation;
        let auto_retract_exit = auto_retract_on_leave;
        let close_exit = close_fn.clone();
        motion.connect_leave(move |_| {
            if !auto_retract_exit.get() {
                return;
            }
            let token = leave_gen_exit.get().wrapping_add(1);
            leave_gen_exit.set(token);
            let gen_cb = leave_gen_exit.clone();
            let retract_cb = auto_retract_exit.clone();
            let close_cb = close_exit.clone();
            glib::timeout_add_local_once(Duration::from_millis(DWELL_LEAVE_RETRACT_MS), move || {
                if gen_cb.get() == token && retract_cb.get() {
                    close_cb();
                }
            });
        });
        window.add_controller(motion);

        let apps_for_activate = apps.clone();
        let state_for_activate = state.clone();
        let needs_refresh_activate = needs_refresh.clone();
        let close_for_activate = close_fn.clone();
        list.connect_row_activated(move |_, row| {
            if launch_row(&apps_for_activate, &state_for_activate, row) {
                needs_refresh_activate.set(true);
                close_for_activate();
            }
        });

        let keys = gtk::EventControllerKey::new();
        let close_for_keys = close_fn.clone();
        let list_for_keys = list.clone();
        let scroller_for_keys = scroller.clone();
        let apps_for_keys = apps;
        let state_for_keys = state;
        let needs_refresh_keys = needs_refresh;
        let refresh_for_keys = refresh_ctx;
        keys.connect_key_pressed(move |_, key, _, modifiers| match key {
            gdk::Key::Escape => {
                close_for_keys();
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if let Some(row) = list_for_keys.selected_row()
                    && launch_row(&apps_for_keys, &state_for_keys, &row)
                {
                    needs_refresh_keys.set(true);
                    close_for_keys();
                }
                glib::Propagation::Stop
            }
            gdk::Key::Down => {
                move_selection(&list_for_keys, &scroller_for_keys, 1);
                glib::Propagation::Stop
            }
            gdk::Key::Up => {
                move_selection(&list_for_keys, &scroller_for_keys, -1);
                glib::Propagation::Stop
            }
            gdk::Key::d | gdk::Key::D
                if modifiers.contains(gdk::ModifierType::CONTROL_MASK) =>
            {
                if let Some(row) = list_for_keys.selected_row() {
                    let app_id = row.widget_name();
                    if !app_id.is_empty() {
                        let mut st = state_for_keys.borrow_mut();
                        st.toggle_favourite(app_id.as_str());
                        if let Err(err) = st.save() {
                            eprintln!("Rivet: could not save finder state: {err}");
                        }
                        drop(st);
                        refresh_for_keys.populate_preserving_selection(app_id.as_str());
                    }
                }
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        // Capture phase: the search Entry would otherwise swallow Enter/Up/Down before the
        // window-level handler sees them, so Enter never launched the selected app.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        window.add_controller(keys);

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
        (self.open_fn)(source, monitor, true);
    }

    /// Opens the Finder alongside the Workspace Overview without claiming the shared backdrop.
    pub fn open_for_overview(&self, monitor: Option<&gdk::Monitor>) {
        (self.open_fn)(OpenTriggerSource::Shortcut, monitor, false);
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

#[derive(Clone)]
struct RefreshContext {
    list: ListBox,
    scroller: ScrolledWindow,
    search: Entry,
    apps: Rc<Vec<AppRecord>>,
    state: Rc<RefCell<FinderState>>,
}

impl RefreshContext {
    fn populate(&self) {
        self.populate_inner(None);
    }

    fn populate_preserving_selection(&self, app_id: &str) {
        self.populate_inner(Some(app_id));
    }

    fn populate_inner(&self, preferred_id: Option<&str>) {
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }

        let query = self.search.text();
        let state_snapshot = self.state.borrow().clone();
        let sections = build_display_sections(&self.apps, &state_snapshot, query.as_str());

        let mut first_selectable: Option<ListBoxRow> = None;
        let mut preferred_row: Option<ListBoxRow> = None;

        if sections.is_empty() || sections.iter().all(|s| s.items.is_empty()) {
            let msg = if query.trim().is_empty() {
                "No apps found"
            } else {
                "No matches"
            };
            self.append_empty(msg);
        } else {
            for section in sections {
                if let Some(title) = section.title {
                    self.append_section_header(title);
                }
                for item in section.items {
                    let row = self.append_app_row(item.app, item.is_fav);
                    if preferred_id == Some(item.app.id.as_str()) && preferred_row.is_none() {
                        preferred_row = Some(row.clone());
                    }
                    if first_selectable.is_none() {
                        first_selectable = Some(row);
                    }
                }
            }
        }

        if let Some(target) = preferred_row.or(first_selectable) {
            self.list.select_row(Some(&target));
            ensure_row_visible(&self.scroller, &target);
        }
    }

    fn append_section_header(&self, title: &str) {
        let row = ListBoxRow::new();
        row.set_selectable(false);
        row.set_activatable(false);
        row.add_css_class("finder-section-row");

        let label = Label::new(Some(title));
        label.set_xalign(0.0);
        label.add_css_class("finder-section-label");
        row.set_child(Some(&label));
        self.list.append(&row);
    }

    fn append_empty(&self, message: &str) {
        let row = ListBoxRow::new();
        row.set_selectable(false);
        row.set_activatable(false);

        let label = Label::new(Some(message));
        label.set_xalign(0.5);
        label.add_css_class("finder-empty");
        row.set_child(Some(&label));
        self.list.append(&row);
    }

    fn append_app_row(&self, app: &AppRecord, is_fav: bool) -> ListBoxRow {
        let row = ListBoxRow::new();
        row.set_widget_name(&app.id);
        row.add_css_class("finder-app-row");

        let hbox = gtk::Box::new(Orientation::Horizontal, 12);
        hbox.set_margin_top(5);
        hbox.set_margin_bottom(5);
        hbox.set_margin_start(4);
        hbox.set_margin_end(4);

        let icon_tile = gtk::Box::new(Orientation::Horizontal, 0);
        icon_tile.add_css_class("finder-icon-tile");
        icon_tile.set_halign(Align::Center);
        icon_tile.set_valign(Align::Center);

        let icon = match app.icon.as_deref() {
            Some(name) => Image::from_icon_name(name),
            None => Image::from_icon_name("application-x-executable"),
        };
        icon.set_pixel_size(28);
        icon.set_halign(Align::Center);
        icon.set_valign(Align::Center);
        icon.set_hexpand(true);
        icon.set_vexpand(true);
        icon_tile.append(&icon);
        hbox.append(&icon_tile);

        let text_col = gtk::Box::new(Orientation::Vertical, 1);
        text_col.set_hexpand(true);
        text_col.set_valign(Align::Center);

        let name_label = Label::new(Some(&app.name));
        name_label.set_xalign(0.0);
        name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name_label.add_css_class("finder-app-name");
        text_col.append(&name_label);

        if let Some(sub) = app.generic_name.as_deref() {
            let sub_label = Label::new(Some(sub));
            sub_label.set_xalign(0.0);
            sub_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            sub_label.add_css_class("finder-app-sub");
            text_col.append(&sub_label);
        }

        hbox.append(&text_col);

        let star_icon = Image::from_icon_name("starred-symbolic");
        star_icon.set_pixel_size(14);
        let fav_btn = Button::new();
        fav_btn.set_child(Some(&star_icon));
        fav_btn.set_valign(Align::Center);
        fav_btn.set_focusable(false);
        let action_label = if is_fav {
            format!("Remove {} from favourites", app.name)
        } else {
            format!("Add {} to favourites", app.name)
        };
        fav_btn.update_property(&[gtk::accessible::Property::Label(&action_label)]);
        fav_btn.set_tooltip_text(Some(if is_fav { "Unpin" } else { "Pin" }));
        fav_btn.add_css_class("finder-fav-btn");
        if is_fav {
            fav_btn.add_css_class("is-fav");
        }

        let state_for_btn = self.state.clone();
        let refresh_for_btn = self.clone();
        let app_id = app.id.clone();
        fav_btn.connect_clicked(move |_| {
            let mut st = state_for_btn.borrow_mut();
            st.toggle_favourite(&app_id);
            if let Err(err) = st.save() {
                eprintln!("Rivet: could not save finder state: {err}");
            }
            drop(st);
            refresh_for_btn.populate_preserving_selection(&app_id);
        });
        hbox.append(&fav_btn);

        row.set_child(Some(&hbox));
        self.list.append(&row);
        row
    }
}

fn move_selection(list: &ListBox, scroller: &ScrolledWindow, delta: i32) {
    let mut index = list
        .selected_row()
        .map_or(if delta > 0 { -1 } else { 0 }, |r| r.index());
    loop {
        index += delta;
        if index < 0 {
            return;
        }
        let Some(candidate) = list.row_at_index(index) else {
            return;
        };
        if candidate.is_selectable() {
            list.select_row(Some(&candidate));
            ensure_row_visible(scroller, &candidate);
            return;
        }
    }
}

fn ensure_row_visible(scroller: &ScrolledWindow, row: &ListBoxRow) {
    let vadj = scroller.vadjustment();
    if let Some(bounds) = row.compute_bounds(scroller) {
        let top = bounds.y() as f64 + vadj.value();
        let bottom = top + bounds.height() as f64;
        let view_top = vadj.value();
        let view_bottom = view_top + vadj.page_size();
        if top < view_top {
            vadj.set_value(top);
        } else if bottom > view_bottom {
            vadj.set_value(bottom - vadj.page_size());
        }
    }
}

fn launch_row(apps: &[AppRecord], state: &RefCell<FinderState>, row: &ListBoxRow) -> bool {
    let app_id = row.widget_name();
    let Some(app) = apps.iter().find(|app| app.id == app_id.as_str()) else {
        return false;
    };
    let Some(desktop_app) = gio::DesktopAppInfo::from_filename(&app.desktop_file) else {
        eprintln!(
            "Rivet: could not load desktop entry {}",
            app.desktop_file.display()
        );
        return false;
    };
    if let Err(error) = desktop_app.launch(&[], None::<&gio::AppLaunchContext>) {
        eprintln!("Rivet: could not launch {}: {error}", app.name);
        return false;
    }

    let mut st = state.borrow_mut();
    st.record_launch(&app.id);
    if let Err(error) = st.save() {
        eprintln!("Rivet: could not save finder state: {error}");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_apps() -> Vec<AppRecord> {
        vec![
            AppRecord {
                id: "alpha.desktop".into(),
                name: "Alpha".into(),
                generic_name: None,
                comment: None,
                icon: None,
                keywords: vec![],
                desktop_file: PathBuf::from("alpha.desktop"),
            },
            AppRecord {
                id: "beta.desktop".into(),
                name: "Beta".into(),
                generic_name: None,
                comment: None,
                icon: None,
                keywords: vec![],
                desktop_file: PathBuf::from("beta.desktop"),
            },
            AppRecord {
                id: "gamma.desktop".into(),
                name: "Gamma".into(),
                generic_name: None,
                comment: None,
                icon: None,
                keywords: vec![],
                desktop_file: PathBuf::from("gamma.desktop"),
            },
        ]
    }

    fn sample_state() -> FinderState {
        let mut st = FinderState::default();
        st.toggle_favourite("alpha.desktop");
        st.record_launch("alpha.desktop");
        st.record_launch("beta.desktop");
        st
    }

    #[test]
    fn empty_query_groups_favourites_then_unpinned_recents_then_all() {
        let apps = sample_apps();
        let state = sample_state();
        let sections = build_display_sections(&apps, &state, "");
        assert_eq!(sections[0].title, Some("Favourites"));
        assert_eq!(sections[1].title, Some("Recent"));
        assert!(!sections[1].items.iter().any(|i| i.is_fav));
        assert_eq!(sections[2].title, Some("All"));
    }

    #[test]
    fn stale_close_token_does_not_hide_reopened_window() {
        let mut lifecycle = LifecycleGuard::default();
        let close_token = lifecycle.begin_close().expect("first close allowed");
        assert!(lifecycle.begin_close().is_none());
        // Re-open arrives before idle callback fires.
        lifecycle.begin_open();
        assert!(!lifecycle.should_finish_close(close_token));
    }

    #[test]
    fn search_query_returns_single_unheaded_ranked_section() {
        let apps = sample_apps();
        let state = sample_state();
        let sections = build_display_sections(&apps, &state, "bet");
        assert_eq!(sections.len(), 1);
        assert_eq!(sections[0].title, None);
        assert_eq!(sections[0].items.len(), 1);
        assert_eq!(sections[0].items[0].app.id, "beta.desktop");
    }
}
