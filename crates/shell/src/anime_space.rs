use gtk::gdk;
use gtk::glib;
use gtk::prelude::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WatchStatus {
    Watching,
    PlanToWatch,
    Completed,
}

impl WatchStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Watching => "Watching",
            Self::PlanToWatch => "Plan to Watch",
            Self::Completed => "Completed",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Watching => Self::Completed,
            Self::Completed => Self::PlanToWatch,
            Self::PlanToWatch => Self::Watching,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnimeEntry {
    pub title: String,
    pub watched_eps: u32,
    pub total_eps: u32,
    pub status: WatchStatus,
    pub score: u8,
}

#[derive(Clone, Debug)]
struct TrendingAnime {
    title: String,
    episodes: u32,
    score: u32,
    site_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimeSpaceState {
    pub entries: Vec<AnimeEntry>,
}

impl Default for AnimeSpaceState {
    fn default() -> Self {
        Self {
            entries: vec![
                AnimeEntry {
                    title: "Solo Leveling".into(),
                    watched_eps: 8,
                    total_eps: 12,
                    status: WatchStatus::Watching,
                    score: 9,
                },
                AnimeEntry {
                    title: "Frieren: Beyond Journey's End".into(),
                    watched_eps: 28,
                    total_eps: 28,
                    status: WatchStatus::Completed,
                    score: 10,
                },
                AnimeEntry {
                    title: "Jujutsu Kaisen".into(),
                    watched_eps: 0,
                    total_eps: 24,
                    status: WatchStatus::PlanToWatch,
                    score: 9,
                },
            ],
        }
    }
}

impl AnimeSpaceState {
    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("rivet").join("anime-space.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else {
            return Self::default();
        };
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else {
            return;
        };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveTab {
    Watching,
    PlanToWatch,
    Completed,
    Discover,
}

#[derive(Clone)]
pub struct AnimeSpaceSurface {
    window: gtk::ApplicationWindow,
    open: Rc<Cell<bool>>,
    state: Rc<RefCell<AnimeSpaceState>>,
    trending: Rc<RefCell<Vec<TrendingAnime>>>,
    tab: Rc<Cell<ActiveTab>>,
    list_box: gtk::Box,
    stats_lbl: gtk::Label,
    tab_btns: Rc<Vec<(ActiveTab, gtk::Button)>>,
}

impl AnimeSpaceSurface {
    pub fn mount(app: &gtk::Application) -> Self {
        install_anime_css();

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Rivet Anime Space")
            .decorated(false)
            .resizable(false)
            .default_width(760)
            .default_height(560)
            .build();
        window.add_css_class("rivet-transparent");

        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
            window.init_layer_shell();
            window.set_namespace(Some("rivet-anime"));
            window.set_layer(Layer::Overlay);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::OnDemand);
        }

        let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
        card.add_css_class("anime-card");
        card.set_size_request(760, 560);

        // Header
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let title_col = gtk::Box::new(gtk::Orientation::Vertical, 2);
        title_col.set_hexpand(true);
        let title = gtk::Label::new(Some("Anime Space"));
        title.set_halign(gtk::Align::Start);
        title.add_css_class("anime-title");
        let stats_lbl = gtk::Label::new(None);
        stats_lbl.set_halign(gtk::Align::Start);
        stats_lbl.add_css_class("anime-sub");
        title_col.append(&title);
        title_col.append(&stats_lbl);

        let refresh_btn = gtk::Button::with_label("↻ Trending");
        refresh_btn.add_css_class("anime-pill-btn");
        let close_btn = gtk::Button::with_label("✕");
        close_btn.add_css_class("anime-pill-btn");
        header.append(&title_col);
        header.append(&refresh_btn);
        header.append(&close_btn);
        card.append(&header);

        // Tabs row
        let tabs_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let mut tab_btns = Vec::new();
        for (t, label) in [
            (ActiveTab::Watching, "Watching"),
            (ActiveTab::PlanToWatch, "Plan to Watch"),
            (ActiveTab::Completed, "Completed"),
            (ActiveTab::Discover, "Discover"),
        ] {
            let b = gtk::Button::with_label(label);
            b.add_css_class("anime-tab");
            tabs_row.append(&b);
            tab_btns.push((t, b));
        }
        card.append(&tabs_row);

        // Quick-add row
        let add_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let title_entry = gtk::Entry::new();
        title_entry.set_placeholder_text(Some("Add anime title (e.g. Dandadan, One Piece)…"));
        title_entry.set_hexpand(true);
        title_entry.add_css_class("anime-entry");
        let eps_entry = gtk::Entry::new();
        eps_entry.set_placeholder_text(Some("Eps (12)"));
        eps_entry.set_width_chars(8);
        eps_entry.add_css_class("anime-entry");
        let add_btn = gtk::Button::with_label("+ Add");
        add_btn.add_css_class("anime-accent-btn");
        add_row.append(&title_entry);
        add_row.append(&eps_entry);
        add_row.append(&add_btn);
        card.append(&add_row);

        // Scrollable list
        let scroll = gtk::ScrolledWindow::builder()
            .vexpand(true)
            .hexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let list_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        list_box.set_margin_end(4);
        scroll.set_child(Some(&list_box));
        card.append(&scroll);

        window.set_child(Some(&card));

        let surface = Self {
            window: window.clone(),
            open: Rc::new(Cell::new(false)),
            state: Rc::new(RefCell::new(AnimeSpaceState::load())),
            trending: Rc::new(RefCell::new(Vec::new())),
            tab: Rc::new(Cell::new(ActiveTab::Watching)),
            list_box,
            stats_lbl,
            tab_btns: Rc::new(tab_btns),
        };

        // Close button & Escape key
        {
            let s = surface.clone();
            close_btn.connect_clicked(move |_| s.close());
        }
        {
            let key = gtk::EventControllerKey::new();
            let s = surface.clone();
            key.connect_key_pressed(move |_, k, _, _| {
                if k == gdk::Key::Escape {
                    s.close();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            window.add_controller(key);
        }

        // Tab switching
        for (t, btn) in surface.tab_btns.iter() {
            let s = surface.clone();
            let tab_val = *t;
            btn.connect_clicked(move |_| {
                s.tab.set(tab_val);
                if tab_val == ActiveTab::Discover && s.trending.borrow().is_empty() {
                    s.fetch_trending();
                }
                s.rebuild_list();
            });
        }

        // Refresh trending
        {
            let s = surface.clone();
            refresh_btn.connect_clicked(move |_| {
                s.tab.set(ActiveTab::Discover);
                s.fetch_trending();
                s.rebuild_list();
            });
        }

        // Add anime action
        {
            let s = surface.clone();
            let te = title_entry.clone();
            let ee = eps_entry.clone();
            let do_add = move || {
                let name = te.text().trim().to_string();
                if name.is_empty() {
                    return;
                }
                let total = ee.text().trim().parse::<u32>().unwrap_or(12).max(1);
                {
                    let mut st = s.state.borrow_mut();
                    st.entries.insert(
                        0,
                        AnimeEntry {
                            title: name,
                            watched_eps: 0,
                            total_eps: total,
                            status: WatchStatus::Watching,
                            score: 8,
                        },
                    );
                    st.save();
                }
                te.set_text("");
                ee.set_text("");
                s.tab.set(ActiveTab::Watching);
                s.rebuild_list();
            };
            let do_add_c = do_add.clone();
            add_btn.connect_clicked(move |_| do_add_c());
            title_entry.connect_activate(move |_| do_add());
        }

        surface.rebuild_list();
        surface
    }

    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    pub fn open(&self) {
        self.open.set(true);
        self.rebuild_list();
        self.window.set_visible(true);
        self.window.present();
    }

    pub fn close(&self) {
        self.open.set(false);
        self.window.set_visible(false);
    }

    pub fn toggle(&self) {
        if self.is_open() {
            self.close();
        } else {
            self.open();
        }
    }

    fn fetch_trending(&self) {
        let s = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let items = gtk::gio::spawn_blocking(fetch_anilist_trending)
                .await
                .unwrap_or_default();
            *s.trending.borrow_mut() = items;
            s.rebuild_list();
        });
    }

    fn rebuild_list(&self) {
        while let Some(child) = self.list_box.first_child() {
            self.list_box.remove(&child);
        }

        let current_tab = self.tab.get();
        for (t, btn) in self.tab_btns.iter() {
            if *t == current_tab {
                btn.add_css_class("anime-tab-active");
            } else {
                btn.remove_css_class("anime-tab-active");
            }
        }

        // Update header stats
        {
            let st = self.state.borrow();
            let watching = st
                .entries
                .iter()
                .filter(|e| e.status == WatchStatus::Watching)
                .count();
            let completed = st
                .entries
                .iter()
                .filter(|e| e.status == WatchStatus::Completed)
                .count();
            let total_eps: u32 = st.entries.iter().map(|e| e.watched_eps).sum();
            self.stats_lbl.set_text(&format!(
                "{watching} Watching · {completed} Completed · {total_eps} Episodes Watched"
            ));
        }

        if current_tab == ActiveTab::Discover {
            let items = self.trending.borrow().clone();
            if items.is_empty() {
                let lbl =
                    gtk::Label::new(Some("Loading live seasonal trending anime from AniList…"));
                lbl.add_css_class("anime-sub");
                lbl.set_margin_top(24);
                self.list_box.append(&lbl);
                return;
            }
            for item in items {
                let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                row.add_css_class("anime-row");

                let info = gtk::Box::new(gtk::Orientation::Vertical, 2);
                info.set_hexpand(true);
                let t = gtk::Label::new(Some(&item.title));
                t.set_halign(gtk::Align::Start);
                t.set_ellipsize(gtk::pango::EllipsizeMode::End);
                t.add_css_class("anime-row-title");
                let meta = gtk::Label::new(Some(&format!(
                    "★ {}% · {} eps",
                    item.score,
                    if item.episodes > 0 {
                        item.episodes.to_string()
                    } else {
                        "Airing".into()
                    }
                )));
                meta.set_halign(gtk::Align::Start);
                meta.add_css_class("anime-sub");
                info.append(&t);
                info.append(&meta);

                let open_btn = gtk::Button::with_label("Info");
                open_btn.add_css_class("anime-pill-btn");
                let url = item.site_url.clone();
                open_btn.connect_clicked(move |_| open_url(&url));

                let add_b = gtk::Button::with_label("+ Watchlist");
                add_b.add_css_class("anime-accent-btn");
                let s = self.clone();
                let title_c = item.title.clone();
                let eps_c = item.episodes.max(12);
                add_b.connect_clicked(move |_| {
                    {
                        let mut st = s.state.borrow_mut();
                        if !st.entries.iter().any(|e| e.title == title_c) {
                            st.entries.insert(
                                0,
                                AnimeEntry {
                                    title: title_c.clone(),
                                    watched_eps: 0,
                                    total_eps: eps_c,
                                    status: WatchStatus::Watching,
                                    score: 8,
                                },
                            );
                            st.save();
                        }
                    }
                    s.tab.set(ActiveTab::Watching);
                    s.rebuild_list();
                });

                row.append(&info);
                row.append(&open_btn);
                row.append(&add_b);
                self.list_box.append(&row);
            }
            return;
        }

        let target_status = match current_tab {
            ActiveTab::Watching => WatchStatus::Watching,
            ActiveTab::PlanToWatch => WatchStatus::PlanToWatch,
            ActiveTab::Completed => WatchStatus::Completed,
            ActiveTab::Discover => unreachable!(),
        };

        let entries: Vec<(usize, AnimeEntry)> = self
            .state
            .borrow()
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.status == target_status)
            .map(|(i, e)| (i, e.clone()))
            .collect();

        if entries.is_empty() {
            let lbl = gtk::Label::new(Some(
                "No anime in this list yet — add one above or check Discover!",
            ));
            lbl.add_css_class("anime-sub");
            lbl.set_margin_top(24);
            self.list_box.append(&lbl);
            return;
        }

        for (idx, entry) in entries {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.add_css_class("anime-row");

            let info = gtk::Box::new(gtk::Orientation::Vertical, 4);
            info.set_hexpand(true);
            let t = gtk::Label::new(Some(&entry.title));
            t.set_halign(gtk::Align::Start);
            t.set_ellipsize(gtk::pango::EllipsizeMode::End);
            t.add_css_class("anime-row-title");

            let prog = gtk::ProgressBar::new();
            prog.set_fraction(
                (entry.watched_eps as f64 / entry.total_eps.max(1) as f64).clamp(0.0, 1.0),
            );
            prog.add_css_class("anime-progress");

            let meta = gtk::Label::new(Some(&format!(
                "Ep {} / {} · ★ {}/10",
                entry.watched_eps, entry.total_eps, entry.score
            )));
            meta.set_halign(gtk::Align::Start);
            meta.add_css_class("anime-sub");

            info.append(&t);
            info.append(&prog);
            info.append(&meta);

            let minus_btn = gtk::Button::with_label("−");
            minus_btn.add_css_class("anime-pill-btn");
            {
                let s = self.clone();
                minus_btn.connect_clicked(move |_| {
                    let mut st = s.state.borrow_mut();
                    if let Some(e) = st.entries.get_mut(idx) {
                        e.watched_eps = e.watched_eps.saturating_sub(1);
                        if e.status == WatchStatus::Completed && e.watched_eps < e.total_eps {
                            e.status = WatchStatus::Watching;
                        }
                        st.save();
                    }
                    drop(st);
                    s.rebuild_list();
                });
            }

            let plus_btn = gtk::Button::with_label("+1");
            plus_btn.add_css_class("anime-accent-btn");
            {
                let s = self.clone();
                plus_btn.connect_clicked(move |_| {
                    let mut st = s.state.borrow_mut();
                    if let Some(e) = st.entries.get_mut(idx) {
                        e.watched_eps = (e.watched_eps + 1).min(e.total_eps.max(1));
                        if e.watched_eps >= e.total_eps {
                            e.status = WatchStatus::Completed;
                        } else if e.status == WatchStatus::PlanToWatch {
                            e.status = WatchStatus::Watching;
                        }
                        st.save();
                    }
                    drop(st);
                    s.rebuild_list();
                });
            }

            let status_btn = gtk::Button::with_label(entry.status.label());
            status_btn.add_css_class("anime-pill-btn");
            {
                let s = self.clone();
                status_btn.connect_clicked(move |_| {
                    let mut st = s.state.borrow_mut();
                    if let Some(e) = st.entries.get_mut(idx) {
                        e.status = e.status.next();
                        st.save();
                    }
                    drop(st);
                    s.rebuild_list();
                });
            }

            let watch_btn = gtk::Button::with_label("Watch");
            watch_btn.add_css_class("anime-pill-btn");
            let q = entry.title.replace(' ', "+");
            watch_btn.connect_clicked(move |_| {
                open_url(&format!("https://anilist.co/search/anime?search={q}"));
            });

            let del_btn = gtk::Button::with_label("✕");
            del_btn.add_css_class("anime-pill-btn");
            {
                let s = self.clone();
                del_btn.connect_clicked(move |_| {
                    let mut st = s.state.borrow_mut();
                    if idx < st.entries.len() {
                        st.entries.remove(idx);
                        st.save();
                    }
                    drop(st);
                    s.rebuild_list();
                });
            }

            row.append(&info);
            row.append(&minus_btn);
            row.append(&plus_btn);
            row.append(&status_btn);
            row.append(&watch_btn);
            row.append(&del_btn);
            self.list_box.append(&row);
        }
    }
}

fn open_url(url: &str) {
    let _ = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn fetch_anilist_trending() -> Vec<TrendingAnime> {
    let payload = r#"{"query":"{ Page(perPage: 12) { media(type: ANIME, sort: TRENDING_DESC) { title { english romaji } episodes averageScore siteUrl } } }"}"#;
    let Ok(out) = Command::new("curl")
        .args([
            "-fsS",
            "--max-time",
            "6",
            "-X",
            "POST",
            "https://graphql.anilist.co",
            "-H",
            "Content-Type: application/json",
            "-d",
            payload,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return Vec::new();
    };
    let Some(arr) = val["data"]["Page"]["media"].as_array() else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|m| {
            let title = m["title"]["english"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| m["title"]["romaji"].as_str())?
                .to_string();
            let episodes = m["episodes"].as_u64().unwrap_or(0) as u32;
            let score = m["averageScore"].as_u64().unwrap_or(0) as u32;
            let site_url = m["siteUrl"]
                .as_str()
                .unwrap_or("https://anilist.co")
                .to_string();
            Some(TrendingAnime {
                title,
                episodes,
                score,
                site_url,
            })
        })
        .collect()
}

fn install_anime_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        r#"
        .anime-card {
            background-color: rgba(10, 10, 16, 0.78);
            border: 1px solid rgba(255, 255, 255, 0.14);
            border-radius: 22px;
            padding: 20px;
            color: #F4F4FA;
        }
        .anime-title {
            font-size: 20px;
            font-weight: 700;
            color: #FFFFFF;
        }
        .anime-sub {
            font-size: 12px;
            color: rgba(232, 232, 242, 0.68);
        }
        .anime-tab {
            background: rgba(255, 255, 255, 0.06);
            border: 1px solid rgba(255, 255, 255, 0.08);
            border-radius: 10px;
            padding: 6px 14px;
            color: rgba(240, 240, 248, 0.85);
            font-weight: 600;
        }
        .anime-tab-active {
            background: alpha(@accent_color, 0.28);
            border-color: alpha(@accent_color, 0.75);
            color: #FFFFFF;
        }
        .anime-entry {
            background: rgba(255, 255, 255, 0.07);
            border: 1px solid rgba(255, 255, 255, 0.12);
            border-radius: 10px;
            padding: 6px 10px;
            color: #FFFFFF;
        }
        .anime-pill-btn {
            background: rgba(255, 255, 255, 0.08);
            border: 1px solid rgba(255, 255, 255, 0.10);
            border-radius: 10px;
            padding: 5px 11px;
            color: #F2F2F8;
            font-weight: 600;
        }
        .anime-accent-btn {
            background: @accent_color;
            border: none;
            border-radius: 10px;
            padding: 5px 12px;
            color: #08080C;
            font-weight: 700;
        }
        .anime-row {
            background: rgba(255, 255, 255, 0.05);
            border: 1px solid rgba(255, 255, 255, 0.08);
            border-radius: 14px;
            padding: 10px 12px;
        }
        .anime-row-title {
            font-size: 14px;
            font-weight: 650;
            color: #FFFFFF;
        }
        .anime-progress trough {
            min-height: 5px;
            border-radius: 4px;
            background: rgba(255, 255, 255, 0.10);
        }
        .anime-progress progress {
            min-height: 5px;
            border-radius: 4px;
            background: @accent_color;
        }
        "#,
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
