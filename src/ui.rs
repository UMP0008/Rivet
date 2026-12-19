use crate::desktop::{self, AppRecord};
use crate::fluid::{FluidSurface, WINDOW_HEIGHT, WINDOW_WIDTH};
use crate::state::FinderState;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Button, Entry, Image, Label, ListBox, ListBoxRow,
    Orientation, Overlay, ScrolledWindow,
};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

const CSS: &str = include_str!("style.css");
// Matches the settled resting dimensions inside FluidSurface.
const PANEL_WIDTH: i32 = 372;
const PANEL_HEIGHT: i32 = 504;

struct FinderHandle {
    window: ApplicationWindow,
    open: Rc<dyn Fn()>,
    close: Rc<dyn Fn()>,
    closing: Rc<Cell<bool>>,
}

thread_local! {
    static HANDLE: RefCell<Option<FinderHandle>> = const { RefCell::new(None) };
}

pub fn build_ui(application: &Application) {
    // Keep the Finder pre-warmed in memory so toggling is instant and frame-paced.
    let existing = HANDLE.with(|cell| {
        cell.borrow().as_ref().map(|h| {
            (
                h.window.is_visible(),
                h.closing.get(),
                h.open.clone(),
                h.close.clone(),
            )
        })
    });
    if let Some((is_visible, is_closing, open_fn, close_fn)) = existing {
        if is_visible && !is_closing {
            close_fn();
        } else {
            open_fn();
        }
        return;
    }

    // Hold the application alive while the window is hidden between invocations.
    let _hold = Box::leak(Box::new(application.hold()));

    let apps = Rc::new(desktop::load_applications());
    let state = Rc::new(RefCell::new(FinderState::load()));
    let closing = Rc::new(Cell::new(false));
    let needs_refresh = Rc::new(Cell::new(true));

    let window = ApplicationWindow::builder()
        .application(application)
        .title("Dots · Application Finder")
        .default_width(WINDOW_WIDTH)
        .default_height(WINDOW_HEIGHT)
        .resizable(false)
        .decorated(false)
        .build();

    let css = gtk::CssProvider::new();
    css.load_from_data(CSS);
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let fluid = FluidSurface::new();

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

    let search = Entry::builder()
        .placeholder_text("Search")
        .hexpand(true)
        .build();
    search.set_activates_default(false);
    search.add_css_class("finder-search");
    inner.append(&search);

    let list = ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Single);
    list.add_css_class("finder-list");

    let scroller = ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .build();
    inner.append(&scroller);

    fluid.bind_content(&inner);

    // Layer content directly over the Cairo physics-driven fluid surface.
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

    let open_with_animation: Rc<dyn Fn()> = {
        let window = window.clone();
        let fluid = fluid.clone();
        let inner = inner.clone();
        let search = search.clone();
        let refresh_ctx = refresh_ctx.clone();
        let closing = closing.clone();
        let needs_refresh = needs_refresh.clone();
        Rc::new(move || {
            closing.set(false);
            inner.set_opacity(0.0);

            let cleared_search = if !search.text().is_empty() {
                search.set_text("");
                true
            } else {
                false
            };
            if needs_refresh.replace(false) && !cleared_search {
                refresh_ctx.populate();
            }

            fluid.open();
            window.present();
            search.grab_focus();
        })
    };

    let close_with_animation: Rc<dyn Fn()> = {
        let fluid = fluid.clone();
        let window = window.clone();
        let closing = closing.clone();
        Rc::new(move || {
            if closing.replace(true) {
                return;
            }
            let win = window.clone();
            let closing = closing.clone();
            fluid.close(move || {
                // Hiding the window from inside a frame-tick callback can stop
                // GDK's frame clock before it finishes accounting for that frame.
                glib::idle_add_local_once(move || {
                    win.set_visible(false);
                    closing.set(false);
                });
            });
        })
    };

    // Hide instead of destroying on compositor close requests so re-open stays instant.
    let close_for_req = close_with_animation.clone();
    window.connect_close_request(move |_| {
        close_for_req();
        glib::Propagation::Stop
    });

    HANDLE.with(|cell| {
        *cell.borrow_mut() = Some(FinderHandle {
            window: window.clone(),
            open: open_with_animation.clone(),
            close: close_with_animation.clone(),
            closing: closing.clone(),
        });
    });

    let refresh_for_search = refresh_ctx.clone();
    search.connect_changed(move |_| {
        refresh_for_search.populate();
    });

    let apps_for_activate = apps.clone();
    let state_for_activate = state.clone();
    let needs_refresh_activate = needs_refresh.clone();
    let close_for_activate = close_with_animation.clone();
    list.connect_row_activated(move |_, row| {
        if launch_row(&apps_for_activate, &state_for_activate, row) {
            needs_refresh_activate.set(true);
            close_for_activate();
        }
    });

    let keys = gtk::EventControllerKey::new();
    let close_for_keys = close_with_animation.clone();
    let list_for_keys = list.clone();
    let scroller_for_keys = scroller.clone();
    let apps_for_keys = apps.clone();
    let state_for_keys = state.clone();
    let needs_refresh_keys = needs_refresh.clone();
    let refresh_for_keys = refresh_ctx.clone();
    keys.connect_key_pressed(move |_, key, _, modifiers| match key {
        gtk::gdk::Key::Escape => {
            close_for_keys();
            glib::Propagation::Stop
        }
        gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
            if let Some(row) = list_for_keys.selected_row()
                && launch_row(&apps_for_keys, &state_for_keys, &row)
            {
                needs_refresh_keys.set(true);
                close_for_keys();
            }
            glib::Propagation::Stop
        }
        gtk::gdk::Key::Down => {
            move_selection(&list_for_keys, &scroller_for_keys, 1);
            glib::Propagation::Stop
        }
        gtk::gdk::Key::Up => {
            move_selection(&list_for_keys, &scroller_for_keys, -1);
            glib::Propagation::Stop
        }
        gtk::gdk::Key::d | gtk::gdk::Key::D
            if modifiers.contains(gtk::gdk::ModifierType::CONTROL_MASK) =>
        {
            if let Some(row) = list_for_keys.selected_row() {
                let app_id = row.widget_name();
                if !app_id.is_empty() {
                    let mut st = state_for_keys.borrow_mut();
                    st.toggle_favourite(app_id.as_str());
                    if let Err(err) = st.save() {
                        eprintln!("Dots: could not save finder state: {err}");
                    }
                    drop(st);
                    refresh_for_keys.populate_preserving_selection(app_id.as_str());
                }
            }
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    window.add_controller(keys);

    open_with_animation();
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
        let trimmed = query.trim();
        let state_snapshot = self.state.borrow().clone();
        let mut first_selectable: Option<ListBoxRow> = None;
        let mut preferred_row: Option<ListBoxRow> = None;

        if !trimmed.is_empty() {
            let matches = desktop::search_apps(&self.apps, trimmed);
            if matches.is_empty() {
                self.append_empty("No matches");
            } else {
                for app in matches {
                    let is_fav = state_snapshot.is_favourite(&app.id);
                    let row = self.append_app_row(app, is_fav);
                    if preferred_id == Some(app.id.as_str()) && preferred_row.is_none() {
                        preferred_row = Some(row.clone());
                    }
                    if first_selectable.is_none() {
                        first_selectable = Some(row);
                    }
                }
            }
        } else {
            let mut shown_above = HashSet::new();

            let favourites: Vec<&AppRecord> = state_snapshot
                .favourites
                .iter()
                .filter_map(|id| self.apps.iter().find(|app| &app.id == id))
                .collect();
            if !favourites.is_empty() {
                self.append_section_header("Favourites");
                for app in favourites {
                    shown_above.insert(app.id.as_str());
                    let row = self.append_app_row(app, true);
                    if preferred_id == Some(app.id.as_str()) && preferred_row.is_none() {
                        preferred_row = Some(row.clone());
                    }
                    if first_selectable.is_none() {
                        first_selectable = Some(row);
                    }
                }
            }

            let recents: Vec<&AppRecord> = state_snapshot
                .recent
                .iter()
                .filter(|id| !shown_above.contains(id.as_str()))
                .filter_map(|id| self.apps.iter().find(|app| &app.id == id))
                .collect();
            if !recents.is_empty() {
                self.append_section_header("Recent");
                for app in recents {
                    let row = self.append_app_row(app, false);
                    if preferred_id == Some(app.id.as_str()) && preferred_row.is_none() {
                        preferred_row = Some(row.clone());
                    }
                    if first_selectable.is_none() {
                        first_selectable = Some(row);
                    }
                }
            }

            if self.apps.is_empty() {
                self.append_empty("No apps found");
            } else {
                self.append_section_header("All");
                for app in self.apps.iter() {
                    let is_fav = state_snapshot.is_favourite(&app.id);
                    let row = self.append_app_row(app, is_fav);
                    if preferred_id == Some(app.id.as_str()) && preferred_row.is_none() {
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
        hbox.set_margin_top(6);
        hbox.set_margin_bottom(6);
        hbox.set_margin_start(8);
        hbox.set_margin_end(6);

        let icon = match app.icon.as_deref() {
            Some(name) => Image::from_icon_name(name),
            None => Image::from_icon_name("application-x-executable"),
        };
        icon.set_pixel_size(24);
        hbox.append(&icon);

        let text_col = gtk::Box::new(Orientation::Vertical, 1);
        text_col.set_hexpand(true);
        text_col.set_valign(gtk::Align::Center);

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
        fav_btn.set_valign(gtk::Align::Center);
        fav_btn.set_focusable(false);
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
                eprintln!("Dots: could not save finder state: {err}");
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
            "Dots: could not load desktop entry {}",
            app.desktop_file.display()
        );
        return false;
    };
    if let Err(error) = desktop_app.launch(&[], None::<&gio::AppLaunchContext>) {
        eprintln!("Dots: could not launch {}: {error}", app.name);
        return false;
    }

    let mut st = state.borrow_mut();
    st.record_launch(&app.id);
    if let Err(error) = st.save() {
        eprintln!("Dots: could not save finder state: {error}");
    }
    true
}
