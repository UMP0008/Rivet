use gtk::gdk;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, DrawingArea, EventControllerKey,
    FileChooserAction, FileChooserNative, FileFilter, GestureClick, Label, Orientation, Overlay,
    PolicyType, ResponseType, ScrolledWindow,
};
use rivet_core::config::RivetConfig;
use rivet_core::fluid::{AnchorOrigin, FluidSpec};
use rivet_core::state::ThemeState;
use rivet_services::wallpaper::{
    WallpaperEntry, apply_wallpaper_on_output, discover_wallpapers, extract_palette_from_rgb,
    list_wallpaper_outputs, pretty_wallpaper_name, query_current_wallpaper,
};
use rivet_ui::fluid_surface::{
    BackdropCatcher, FluidWidget, LayerKeyboardPolicy, configure_layer_window, set_target_monitor,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const PANEL_W: f64 = 860.0;
const PANEL_H: f64 = 356.0;
const PANEL_RADIUS: f64 = 26.0;

#[derive(Clone)]
struct LoadedWallpaper {
    entry: WallpaperEntry,
    thumb: Option<Pixbuf>,
    palette: Vec<[u8; 3]>,
}

type AccentCallback = Rc<dyn Fn(Option<String>, [u8; 3])>;

struct SwitcherRuntime {
    items: Vec<LoadedWallpaper>,
    active_path: Option<PathBuf>,
    active_accent: [u8; 3],
    outputs: Vec<String>,
    selected_output: Option<String>,
    loaded_once: bool,
    on_accent: AccentCallback,
}

#[derive(Clone)]
pub struct WallpaperSwitcherSurface {
    window: ApplicationWindow,
    fluid: FluidWidget,
    backdrop: BackdropCatcher,
    featured_box: GtkBox,
    gallery_box: GtkBox,
    count_label: Label,
    output_btn: Button,
    runtime: Rc<RefCell<SwitcherRuntime>>,
    loading: Rc<Cell<bool>>,
    is_open: Rc<Cell<bool>>,
    generation: Rc<Cell<u64>>,
}

impl WallpaperSwitcherSurface {
    pub fn mount(
        app: &Application,
        config: Rc<RefCell<RivetConfig>>,
        backdrop: BackdropCatcher,
        initial_theme: ThemeState,
        on_accent: impl Fn(Option<String>, [u8; 3]) + 'static,
    ) -> Self {
        let win_w = PANEL_W as i32;
        let win_h = PANEL_H as i32;
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Wallpapers")
            .default_width(win_w)
            .default_height(win_h)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::TopCenter,
            LayerKeyboardPolicy::ExclusiveWhenOpen,
            "rivet-wallpaper-switcher",
        );

        let spec = FluidSpec {
            origin: AnchorOrigin::TopCenter,
            target_w: PANEL_W,
            target_h: PANEL_H,
            corner_radius: PANEL_RADIUS,
        };
        let fluid = FluidWidget::new(spec, win_w, win_h, config.borrow().animation_mode);

        let root = GtkBox::new(Orientation::Vertical, 12);
        root.set_margin_top(18);
        root.set_margin_bottom(16);
        root.set_margin_start(20);
        root.set_margin_end(20);
        root.set_opacity(0.0);

        // Top row: header + count + Add Custom Wallpaper button
        let header = GtkBox::new(Orientation::Horizontal, 10);
        let title = Label::new(Some("Wallpapers"));
        title.set_halign(Align::Start);
        title.set_hexpand(true);
        title.add_css_class("wall-title");
        let count_label = Label::new(Some(""));
        count_label.set_halign(Align::End);
        count_label.set_valign(Align::Center);
        count_label.add_css_class("wall-muted");
        let output_btn = Button::with_label("All Displays");
        output_btn.add_css_class("wall-add-btn");
        output_btn.set_cursor_from_name(Some("pointer"));
        output_btn.set_valign(Align::Center);
        output_btn.set_visible(false);
        let add_btn = Button::with_label("+ Custom");
        add_btn.add_css_class("wall-add-btn");
        add_btn.set_cursor_from_name(Some("pointer"));
        add_btn.set_valign(Align::Center);
        header.append(&title);
        header.append(&count_label);
        header.append(&output_btn);
        header.append(&add_btn);
        root.append(&header);

        // Featured selected wallpaper row
        let featured_box = GtkBox::new(Orientation::Horizontal, 16);
        featured_box.set_height_request(104);
        root.append(&featured_box);

        // Horizontal scrollable gallery of all other wallpapers + their color palettes below them
        let gallery_box = GtkBox::new(Orientation::Horizontal, 12);
        gallery_box.set_margin_top(2);
        gallery_box.set_margin_bottom(4);

        let scroller = ScrolledWindow::new();
        scroller.set_policy(PolicyType::Automatic, PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_hexpand(true);
        scroller.set_child(Some(&gallery_box));
        root.append(&scroller);

        let overlay = Overlay::new();
        overlay.set_child(Some(&fluid.area));
        overlay.add_overlay(&root);
        fluid.bind_content(&root);
        window.set_child(Some(&overlay));

        let active_path = initial_theme
            .active_wallpaper
            .as_deref()
            .map(PathBuf::from)
            .or_else(query_current_wallpaper);
        let active_accent = initial_theme.accent_rgb.unwrap_or([245, 245, 247]);

        let runtime = Rc::new(RefCell::new(SwitcherRuntime {
            items: Vec::new(),
            active_path,
            active_accent,
            outputs: Vec::new(),
            selected_output: None,
            loaded_once: false,
            on_accent: Rc::new(on_accent),
        }));

        let this = Self {
            window: window.clone(),
            fluid,
            backdrop,
            featured_box,
            gallery_box,
            count_label,
            output_btn: output_btn.clone(),
            runtime,
            loading: Rc::new(Cell::new(false)),
            is_open: Rc::new(Cell::new(false)),
            generation: Rc::new(Cell::new(0)),
        };

        // Monitor selector pill cycles: All Displays -> output 0 -> output 1 -> ...
        {
            let this_out = this.clone();
            output_btn.connect_clicked(move |_| {
                let next_label = {
                    let mut rt = this_out.runtime.borrow_mut();
                    if rt.outputs.len() <= 1 {
                        rt.selected_output = None;
                        "All Displays".to_string()
                    } else {
                        let next = match rt.selected_output.as_deref() {
                            None => Some(rt.outputs[0].clone()),
                            Some(cur) => {
                                let pos = rt.outputs.iter().position(|o| o == cur);
                                match pos {
                                    Some(i) if i + 1 < rt.outputs.len() => {
                                        Some(rt.outputs[i + 1].clone())
                                    }
                                    _ => None,
                                }
                            }
                        };
                        let lbl = match next {
                            Some(ref o) => format!("Display: {o}"),
                            None => "All Displays".to_string(),
                        };
                        rt.selected_output = next;
                        lbl
                    }
                };
                this_out.output_btn.set_label(&next_label);
            });
        }

        // "+ Custom" button opens a native portal image picker to set any custom wallpaper.
        {
            let this_add = this.clone();
            add_btn.connect_clicked(move |_| {
                this_add.open_custom_picker();
            });
        }

        // Escape key closes cleanly.
        let key_ctrl = EventControllerKey::new();
        let this_esc = this.clone();
        key_ctrl.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                this_esc.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(key_ctrl);

        install_switcher_css();
        this
    }

    pub fn is_open(&self) -> bool {
        self.is_open.get()
    }

    pub fn toggle(&self, monitor: Option<&gdk::Monitor>) {
        if self.is_open() {
            self.close();
        } else {
            self.open(monitor);
        }
    }

    pub fn open(&self, monitor: Option<&gdk::Monitor>) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.is_open.set(true);
        if let Some(m) = monitor {
            set_target_monitor(&self.window, Some(m));
        }
        let this_dismiss = self.clone();
        self.backdrop.show(
            monitor,
            Rc::new(move || {
                this_dismiss.close();
            }),
        );
        self.window.present();
        self.fluid.open();
        self.refresh_outputs();
        self.ensure_loaded();
    }

    fn refresh_outputs(&self) {
        let outputs = list_wallpaper_outputs();
        let (visible, label) = {
            let mut rt = self.runtime.borrow_mut();
            rt.outputs = outputs;
            if let Some(ref sel) = rt.selected_output
                && !rt.outputs.contains(sel)
            {
                rt.selected_output = None;
            }
            let lbl = match rt.selected_output {
                Some(ref o) => format!("Display: {o}"),
                None => "All Displays".to_string(),
            };
            (rt.outputs.len() > 1, lbl)
        };
        self.output_btn.set_visible(visible);
        self.output_btn.set_label(&label);
    }

    pub fn close(&self) {
        if !self.is_open.replace(false) {
            return;
        }
        self.backdrop.hide();
        let token = self.generation.get();
        let gen_ref = self.generation.clone();
        let win = self.window.clone();
        let this = self.clone();
        self.fluid.close(move || {
            if gen_ref.get() == token {
                let w = win.clone();
                let t = this.clone();
                glib::idle_add_local_once(move || {
                    w.set_visible(false);
                    // Free all decoded Pixbuf thumbnails & GTK child textures when closed to minimize idle RAM.
                    t.release_thumbnails();
                });
            }
        });
    }

    fn release_thumbnails(&self) {
        clear_box(&self.featured_box);
        clear_box(&self.gallery_box);
        let mut rt = self.runtime.borrow_mut();
        for item in &mut rt.items {
            item.thumb = None;
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.fluid.set_animation_mode(cfg.animation_mode);
    }

    #[allow(deprecated)]
    fn open_custom_picker(&self) {
        // Close the layer-shell overlay first so the xdg-desktop-portal file chooser
        // appears cleanly on top with keyboard focus.
        self.close();

        let dialog = FileChooserNative::new(
            Some("Choose Custom Wallpaper"),
            None::<&gtk::Window>,
            FileChooserAction::Open,
            Some("Set Wallpaper"),
            Some("Cancel"),
        );
        let filter = FileFilter::new();
        filter.set_name(Some("Images (PNG, JPG, WebP, GIF, AVIF)"));
        for pat in [
            "*.png", "*.PNG", "*.jpg", "*.JPG", "*.jpeg", "*.JPEG", "*.webp", "*.WEBP", "*.gif",
            "*.GIF", "*.bmp", "*.BMP", "*.avif", "*.AVIF",
        ] {
            filter.add_pattern(pat);
        }
        dialog.add_filter(&filter);

        let this = self.clone();
        dialog.connect_response(move |dlg, resp| {
            if resp == ResponseType::Accept
                && let Some(file) = dlg.file()
                && let Some(picked) = file.path()
            {
                let final_path = copy_into_custom_wallpapers(&picked).unwrap_or(picked);
                let accent = load_cached_thumbnail(&final_path)
                    .as_ref()
                    .and_then(|pb| {
                        let ch = pb.n_channels() as usize;
                        let px = unsafe { pb.pixels() };
                        extract_palette_from_rgb(px, ch, 1).into_iter().next()
                    })
                    .unwrap_or([102, 173, 255]);
                this.runtime.borrow_mut().loaded_once = false;
                this.select_wallpaper(final_path, accent);
            }
            dlg.destroy();
        });
        dialog.show();
    }

    fn ensure_loaded(&self) {
        if self.loading.replace(true) {
            return;
        }
        if !self.runtime.borrow().loaded_once {
            self.count_label.set_text("Scanning…");
        }

        let this = self.clone();
        let (tx, rx) = std::sync::mpsc::channel::<(Option<PathBuf>, Vec<WallpaperEntry>)>();
        std::thread::spawn(move || {
            let current = query_current_wallpaper();
            let mut entries = discover_wallpapers();
            if let Some(ref cur) = current
                && cur.is_file()
                && !entries.iter().any(|e| &e.path == cur)
            {
                entries.insert(
                    0,
                    WallpaperEntry {
                        path: cur.clone(),
                        name: pretty_wallpaper_name(cur),
                    },
                );
            }
            let _ = tx.send((current, entries));
        });

        glib::timeout_add_local(std::time::Duration::from_millis(30), move || {
            match rx.try_recv() {
                Ok((current, entries)) => {
                    let mut loaded = Vec::with_capacity(entries.len());
                    for entry in entries {
                        let thumb = load_cached_thumbnail(&entry.path);
                        let palette = thumb
                            .as_ref()
                            .map(|pb| {
                                let ch = pb.n_channels() as usize;
                                let px = unsafe { pb.pixels() };
                                extract_palette_from_rgb(px, ch, 5)
                            })
                            .unwrap_or_else(|| vec![[235, 235, 240]]);
                        loaded.push(LoadedWallpaper {
                            entry,
                            thumb,
                            palette,
                        });
                    }
                    {
                        let mut rt = this.runtime.borrow_mut();
                        if let Some(cur) = current {
                            rt.active_path = Some(cur);
                        } else if rt.active_path.is_none() {
                            rt.active_path = loaded.first().map(|w| w.entry.path.clone());
                        }
                        rt.items = loaded;
                        rt.loaded_once = true;
                    }
                    this.loading.set(false);
                    this.rebuild_ui();
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    this.loading.set(false);
                    glib::ControlFlow::Break
                }
            }
        });
    }

    fn rebuild_ui(&self) {
        clear_box(&self.featured_box);
        clear_box(&self.gallery_box);

        let (items, active_path, active_accent) = {
            let rt = self.runtime.borrow();
            (rt.items.clone(), rt.active_path.clone(), rt.active_accent)
        };

        self.count_label
            .set_text(&format!("{} wallpapers · Esc to close", items.len()));

        // 1. Featured Selected Wallpaper
        let selected = active_path
            .as_ref()
            .and_then(|p| items.iter().find(|w| &w.entry.path == p))
            .or_else(|| items.first());

        if let Some(sel) = selected {
            let preview = build_rounded_thumb(sel.thumb.clone(), 176, 99, 12.0);
            self.featured_box.append(&preview);

            let meta = GtkBox::new(Orientation::Vertical, 6);
            meta.set_valign(Align::Center);
            meta.set_hexpand(true);

            let eyebrow = Label::new(Some("SELECTED WALLPAPER"));
            eyebrow.set_halign(Align::Start);
            eyebrow.add_css_class("wall-eyebrow");
            meta.append(&eyebrow);

            let name_lbl = Label::new(Some(&sel.entry.name));
            name_lbl.set_halign(Align::Start);
            name_lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            name_lbl.set_max_width_chars(46);
            name_lbl.add_css_class("wall-selected-name");
            meta.append(&name_lbl);

            let swatch_row = GtkBox::new(Orientation::Horizontal, 8);
            swatch_row.set_margin_top(4);
            for &rgb in &sel.palette {
                let is_active = rgb == active_accent;
                let swatch = build_swatch_dot(rgb, 22, is_active);
                swatch.set_cursor_from_name(Some("pointer"));
                let click = GestureClick::new();
                let this = self.clone();
                let path = sel.entry.path.clone();
                click.connect_pressed(move |_, _, _, _| {
                    this.select_accent(Some(path.clone()), rgb);
                });
                swatch.add_controller(click);
                swatch_row.append(&swatch);
            }

            let hex_lbl = Label::new(Some(&format!(
                "Rivet Accent · #{:02X}{:02X}{:02X}",
                active_accent[0], active_accent[1], active_accent[2]
            )));
            hex_lbl.set_margin_start(8);
            hex_lbl.set_valign(Align::Center);
            hex_lbl.add_css_class("wall-muted");
            swatch_row.append(&hex_lbl);

            meta.append(&swatch_row);
            self.featured_box.append(&meta);
        }

        // 2. Other Wallpapers Gallery (with each wallpaper's extracted color palette right below it!)
        for item in &items {
            let is_selected = active_path.as_ref() == Some(&item.entry.path);
            let card = GtkBox::new(Orientation::Vertical, 6);
            card.add_css_class("wall-card");
            if is_selected {
                card.add_css_class("wall-card-active");
            }
            card.set_cursor_from_name(Some("pointer"));

            let thumb = build_rounded_thumb(item.thumb.clone(), 160, 90, 9.0);
            card.append(&thumb);

            // Color palette swatches directly below each wallpaper thumbnail.
            let dots = GtkBox::new(Orientation::Horizontal, 6);
            dots.set_halign(Align::Center);
            for &rgb in &item.palette {
                let dot = build_swatch_dot(rgb, 13, false);
                dots.append(&dot);
            }
            card.append(&dots);

            let lbl = Label::new(Some(&item.entry.name));
            lbl.set_ellipsize(gtk::pango::EllipsizeMode::End);
            lbl.set_max_width_chars(20);
            lbl.set_halign(Align::Center);
            lbl.add_css_class("wall-card-name");
            card.append(&lbl);

            let click = GestureClick::new();
            let this = self.clone();
            let path = item.entry.path.clone();
            let primary_rgb = item.palette.first().copied().unwrap_or([235, 235, 240]);
            click.connect_pressed(move |_, _, _, _| {
                this.select_wallpaper(path.clone(), primary_rgb);
            });
            card.add_controller(click);

            self.gallery_box.append(&card);
        }
    }

    fn select_wallpaper(&self, path: PathBuf, accent_rgb: [u8; 3]) {
        let output = self.runtime.borrow().selected_output.clone();
        apply_wallpaper_on_output(&path, output.as_deref());
        self.select_accent(Some(path), accent_rgb);
    }

    fn select_accent(&self, path: Option<PathBuf>, accent_rgb: [u8; 3]) {
        let cb = {
            let mut rt = self.runtime.borrow_mut();
            if let Some(ref p) = path {
                rt.active_path = Some(p.clone());
            }
            rt.active_accent = accent_rgb;
            rt.on_accent.clone()
        };
        cb(path.map(|p| p.to_string_lossy().into_owned()), accent_rgb);
        self.rebuild_ui();
    }
}

fn clear_box(container: &GtkBox) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}

fn build_rounded_thumb(pb: Option<Pixbuf>, w: i32, h: i32, radius: f64) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(w);
    area.set_content_height(h);
    area.set_draw_func(move |_, cr, cw, ch| {
        let wf = cw as f64;
        let hf = ch as f64;
        rounded_rect(cr, 0.0, 0.0, wf, hf, radius);
        cr.clip();
        if let Some(ref pix) = pb {
            let sx = wf / pix.width().max(1) as f64;
            let sy = hf / pix.height().max(1) as f64;
            let scale = sx.max(sy);
            let dw = pix.width() as f64 * scale;
            let dh = pix.height() as f64 * scale;
            let ox = (wf - dw) * 0.5;
            let oy = (hf - dh) * 0.5;
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            use gtk::gdk::prelude::GdkCairoContextExt;
            cr.set_source_pixbuf(pix, 0.0, 0.0);
            let _ = cr.paint();
        } else {
            cr.set_source_rgb(0.10, 0.10, 0.12);
            let _ = cr.paint();
        }
    });
    area
}

fn build_swatch_dot(rgb: [u8; 3], size: i32, active: bool) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_width(size);
    area.set_content_height(size);
    area.set_draw_func(move |_, cr, cw, ch| {
        let cx = cw as f64 * 0.5;
        let cy = ch as f64 * 0.5;
        let r = (cw.min(ch) as f64 * 0.5) - if active { 2.5 } else { 0.8 };
        if active {
            cr.arc(cx, cy, r + 2.0, 0.0, 2.0 * PI);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(1.6);
            let _ = cr.stroke();
        }
        cr.arc(cx, cy, r.max(2.0), 0.0, 2.0 * PI);
        cr.set_source_rgb(
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        );
        let _ = cr.fill();
    });
    area
}

fn rounded_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, radius: f64) {
    let r = radius.min(w * 0.5).min(h * 0.5).max(1.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * FRAC_PI_2);
    cr.close_path();
}

fn load_cached_thumbnail(path: &Path) -> Option<Pixbuf> {
    let cache_dir = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("rivet/wall-thumbs");

    let hash = path
        .to_string_lossy()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3)
        });
    let cached = cache_dir.join(format!("{hash:016x}.png"));
    if let Ok(pb) = Pixbuf::from_file(&cached) {
        return Some(pb);
    }

    let pb = Pixbuf::from_file_at_scale(path, 176, 99, true).ok()?;
    let _ = std::fs::create_dir_all(&cache_dir);
    let _ = pb.savev(&cached, "png", &[]);
    Some(pb)
}

fn copy_into_custom_wallpapers(src: &Path) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let custom_dir = home.join("Pictures").join("Wallpapers").join("Custom");
    // If the file already lives inside a discovered wallpaper directory, use it directly.
    for base in [
        home.join("Pictures").join("Wallpapers"),
        home.join("Wallpapers"),
        home.join(".local/share/wallpapers"),
    ] {
        if src.starts_with(&base) {
            return Some(src.to_path_buf());
        }
    }
    let file_name = src.file_name()?;
    std::fs::create_dir_all(&custom_dir).ok()?;
    let dest = custom_dir.join(file_name);
    if dest != src {
        std::fs::copy(src, &dest).ok()?;
    }
    Some(dest)
}

fn install_switcher_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "
        .wall-title { font-family: 'Inter', sans-serif; font-size: 14px; font-weight: 700; color: #f5f5f7; }
        .wall-eyebrow { font-family: 'Inter', sans-serif; font-size: 9px; font-weight: 600; letter-spacing: 0.08em; color: #8e8e98; }
        .wall-selected-name { font-family: 'Inter', sans-serif; font-size: 15px; font-weight: 600; color: #ffffff; }
        .wall-muted { font-family: 'Inter', sans-serif; font-size: 11px; font-weight: 500; color: #8e8e98; }
        .wall-add-btn { font-family: 'Inter', sans-serif; font-size: 11px; font-weight: 600; color: #f5f5f7; background: rgba(255,255,255,0.10); border: 1px solid rgba(255,255,255,0.14); border-radius: 999px; padding: 4px 12px; min-height: 24px; }
        .wall-add-btn:hover { background: rgba(255,255,255,0.18); }
        .wall-card { padding: 7px; border-radius: 13px; background-color: rgba(255,255,255,0.05); border: 2px solid transparent; }
        .wall-card:hover { background-color: rgba(255,255,255,0.10); }
        .wall-card-name { font-family: 'Inter', sans-serif; font-size: 11px; font-weight: 500; color: #d4d4dc; }
        ",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
