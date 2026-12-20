//! Expressive, Pixel/Material-inspired AMOLED Lock Screen surface (`ext-session-lock-v1`).

use crate::model::{AuthPhase, LockScreenModel};
use crate::session_lock::SessionLockGuard;
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, EventControllerKey, GestureClick};
use rivet_services::auth::verify_password;
use rivet_services::connectivity::ConnectivityEvent;
use rivet_services::lyrics::LyricLine;
use rivet_services::media::{MediaCommand, MediaPlaybackStatus, MediaSnapshot};
use std::cell::RefCell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockHit {
    UnlockPrompt,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
}

type MediaCallback = Rc<dyn Fn(MediaCommand)>;

struct LockRuntime {
    app: Application,
    model: LockScreenModel,
    lock_guard: Option<SessionLockGuard>,
    windows: Vec<ApplicationWindow>,
    areas: Vec<DrawingArea>,
    wallpaper_pixbuf: Option<Pixbuf>,
    loaded_wallpaper_path: Option<PathBuf>,
    art_pixbuf: Option<Pixbuf>,
    loaded_art_url: Option<String>,
    hits: Vec<(LockHit, RectF)>,
    on_media: Option<MediaCallback>,
    clock_timer: Option<glib::SourceId>,
    shake_ticking: bool,
}

impl LockRuntime {
    fn queue_draw_all(&self) {
        for area in &self.areas {
            area.queue_draw();
        }
    }

    fn ensure_wallpaper_loaded(&mut self) {
        if self.loaded_wallpaper_path == self.model.wallpaper_path {
            return;
        }
        self.loaded_wallpaper_path = self.model.wallpaper_path.clone();
        self.wallpaper_pixbuf = self
            .model
            .wallpaper_path
            .as_deref()
            .and_then(|p| Pixbuf::from_file(p).ok());
    }

    fn ensure_art_loaded(&mut self) {
        let wanted = self.model.media.as_ref().and_then(|m| m.art_path.clone());
        if self.loaded_art_url == wanted {
            return;
        }
        self.loaded_art_url = wanted.clone();
        self.art_pixbuf = wanted.and_then(|u| load_art_pixbuf(&u));
    }
}

#[derive(Clone)]
pub struct LockScreenSurface {
    runtime: Rc<RefCell<LockRuntime>>,
}

impl LockScreenSurface {
    pub fn new(app: &Application) -> Self {
        Self {
            runtime: Rc::new(RefCell::new(LockRuntime {
                app: app.clone(),
                model: LockScreenModel::default(),
                lock_guard: None,
                windows: Vec::new(),
                areas: Vec::new(),
                wallpaper_pixbuf: None,
                loaded_wallpaper_path: None,
                art_pixbuf: None,
                loaded_art_url: None,
                hits: Vec::new(),
                on_media: None,
                clock_timer: None,
                shake_ticking: false,
            })),
        }
    }

    pub fn set_media_handler(&self, cb: impl Fn(MediaCommand) + 'static) {
        self.runtime.borrow_mut().on_media = Some(Rc::new(cb));
    }

    pub fn set_wallpaper(&self, path: Option<PathBuf>) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.wallpaper_path = path;
        if rt.model.locked {
            rt.ensure_wallpaper_loaded();
            rt.queue_draw_all();
        }
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.set_accent_rgb(rgb);
        if rt.model.locked {
            rt.queue_draw_all();
        }
    }

    pub fn set_battery(&self, percent: u8, charging: bool) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.set_battery(percent, charging);
        if rt.model.locked {
            rt.queue_draw_all();
        }
    }

    pub fn on_connectivity(&self, ev: &ConnectivityEvent) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.on_connectivity(ev);
        if rt.model.locked {
            rt.queue_draw_all();
        }
    }

    pub fn on_media_update(&self, snap: Option<MediaSnapshot>) {
        let mut rt = self.runtime.borrow_mut();
        let track_changed = match (&rt.model.media, &snap) {
            (Some(a), Some(b)) => a.title != b.title || a.artist != b.artist,
            (None, None) => false,
            _ => true,
        };
        if track_changed {
            rt.model.lyrics.clear();
        }
        rt.model.media = snap;
        rt.model.media_updated_at = Some(Instant::now());
        if rt.model.locked {
            rt.ensure_art_loaded();
            rt.queue_draw_all();
        }
    }

    pub fn set_lyrics(&self, lines: Vec<LyricLine>) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.lyrics = lines;
        if rt.model.locked {
            rt.queue_draw_all();
        }
    }

    pub fn on_notification_dot(&self, accent: (f64, f64, f64)) {
        let mut rt = self.runtime.borrow_mut();
        if rt.model.locked {
            rt.model.push_notification_dot(accent);
            rt.queue_draw_all();
        }
    }

    pub fn is_locked(&self) -> bool {
        self.runtime.borrow().model.locked
    }

    /// Acquires `ext-session-lock-v1` and presents the fullscreen lock surface on every monitor.
    pub fn lock(&self) {
        {
            let rt = self.runtime.borrow();
            if rt.model.locked {
                return;
            }
        }

        let Some(guard) = SessionLockGuard::acquire() else {
            eprintln!("Rivet: ext-session-lock-v1 unavailable; cannot acquire session lock.");
            return;
        };

        let Some(display) = gdk::Display::default() else {
            guard.unlock();
            return;
        };

        let monitors = display.monitors();
        let mon_count = monitors.n_items();
        if mon_count == 0 {
            guard.unlock();
            return;
        }

        let app = self.runtime.borrow().app.clone();
        let mut windows = Vec::with_capacity(mon_count as usize);
        let mut areas = Vec::with_capacity(mon_count as usize);

        {
            let mut rt = self.runtime.borrow_mut();
            rt.model.on_lock_opened();
            rt.model.clear_notifications();
            rt.ensure_wallpaper_loaded();
            rt.ensure_art_loaded();
        }

        for i in 0..mon_count {
            let Some(obj) = monitors.item(i) else {
                continue;
            };
            let Ok(monitor) = obj.downcast::<gdk::Monitor>() else {
                continue;
            };

            let win = ApplicationWindow::builder()
                .application(&app)
                .title("Rivet · Lock Screen")
                .decorated(false)
                .build();

            let area = DrawingArea::new();
            area.set_hexpand(true);
            area.set_vexpand(true);
            win.set_child(Some(&area));

            let is_primary = i == 0;
            let rt_draw = self.runtime.clone();
            area.set_draw_func(move |_, cr, w, h| {
                let mut rt = rt_draw.borrow_mut();
                let mut hits = Vec::new();
                draw_lock_screen(
                    cr,
                    w as f64,
                    h as f64,
                    &rt.model,
                    rt.wallpaper_pixbuf.as_ref(),
                    rt.art_pixbuf.as_ref(),
                    is_primary,
                    &mut hits,
                );
                if is_primary {
                    rt.hits = hits;
                }
            });

            // Keyboard controller: typing immediately enters password; Enter verifies via PAM.
            let key = EventControllerKey::new();
            let this_key = self.clone();
            key.connect_key_pressed(move |_, keyval, _, _| match keyval {
                gdk::Key::Return | gdk::Key::KP_Enter => {
                    this_key.submit_or_reveal_password();
                    glib::Propagation::Stop
                }
                gdk::Key::BackSpace => {
                    let mut rt = this_key.runtime.borrow_mut();
                    rt.model.backspace();
                    rt.queue_draw_all();
                    glib::Propagation::Stop
                }
                gdk::Key::Escape => {
                    let mut rt = this_key.runtime.borrow_mut();
                    rt.model.clear_password();
                    rt.model.auth_phase = AuthPhase::Ambient;
                    rt.queue_draw_all();
                    glib::Propagation::Stop
                }
                _ => {
                    if let Some(ch) = keyval.to_unicode()
                        && !ch.is_control()
                    {
                        let mut rt = this_key.runtime.borrow_mut();
                        rt.model.push_char(ch);
                        rt.queue_draw_all();
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                }
            });
            win.add_controller(key);

            // Click controller: unlock prompt or media controls.
            if is_primary {
                let click = GestureClick::new();
                let this_click = self.clone();
                click.connect_pressed(move |_, _, x, y| {
                    let hit = this_click
                        .runtime
                        .borrow()
                        .hits
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .map(|(h, _)| *h);
                    match hit {
                        Some(LockHit::UnlockPrompt) => {
                            let mut rt = this_click.runtime.borrow_mut();
                            if rt.model.auth_phase == AuthPhase::Ambient {
                                rt.model.auth_phase = AuthPhase::Entering;
                                rt.queue_draw_all();
                            }
                        }
                        Some(LockHit::MediaPrev) => {
                            if let Some(ref cb) = this_click.runtime.borrow().on_media {
                                cb(MediaCommand::Previous);
                            }
                        }
                        Some(LockHit::MediaPlayPause) => {
                            if let Some(ref cb) = this_click.runtime.borrow().on_media {
                                cb(MediaCommand::PlayPause);
                            }
                        }
                        Some(LockHit::MediaNext) => {
                            if let Some(ref cb) = this_click.runtime.borrow().on_media {
                                cb(MediaCommand::Next);
                            }
                        }
                        None => {}
                    }
                });
                area.add_controller(click);
            }

            guard.assign_window(&win, &monitor);
            win.present();
            windows.push(win);
            areas.push(area);
        }

        // 1 Hz timer while locked for crisp clock & live synced lyrics updates.
        let rt_timer = self.runtime.clone();
        let timer_id = glib::timeout_add_seconds_local(1, move || {
            let rt = rt_timer.borrow();
            if !rt.model.locked {
                return glib::ControlFlow::Break;
            }
            rt.queue_draw_all();
            glib::ControlFlow::Continue
        });

        let mut rt = self.runtime.borrow_mut();
        rt.lock_guard = Some(guard);
        rt.windows = windows;
        rt.areas = areas;
        rt.clock_timer = Some(timer_id);
        rt.queue_draw_all();
    }

    fn submit_or_reveal_password(&self) {
        let (username, password) = {
            let mut rt = self.runtime.borrow_mut();
            match rt.model.auth_phase {
                AuthPhase::Verifying => return,
                AuthPhase::Ambient => {
                    rt.model.auth_phase = AuthPhase::Entering;
                    rt.queue_draw_all();
                    return;
                }
                AuthPhase::Entering | AuthPhase::Error => {
                    if rt.model.password.is_empty() {
                        return;
                    }
                    rt.model.auth_phase = AuthPhase::Verifying;
                    rt.model.error_message = None;
                    let u = rt.model.username.clone();
                    let p = std::mem::take(&mut rt.model.password);
                    rt.queue_draw_all();
                    (u, p)
                }
            }
        };

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = verify_password(&username, password);
            let _ = tx.send(result);
        });

        let this = self.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || match rx.try_recv() {
            Ok(Ok(())) => {
                this.unlock();
                glib::ControlFlow::Break
            }
            Ok(Err(msg)) => {
                this.on_auth_failed(msg);
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                this.on_auth_failed("Authentication worker exited".to_string());
                glib::ControlFlow::Break
            }
        });
    }

    fn on_auth_failed(&self, msg: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            if !rt.model.locked {
                return;
            }
            rt.model.set_auth_error(msg);
            rt.queue_draw_all();
            if rt.shake_ticking {
                return;
            }
            rt.shake_ticking = true;
        }

        let Some(area) = self.runtime.borrow().areas.first().cloned() else {
            return;
        };
        let rt_tick = self.runtime.clone();
        area.add_tick_callback(move |_, _| {
            let mut rt = rt_tick.borrow_mut();
            if !rt.model.locked {
                rt.shake_ticking = false;
                return glib::ControlFlow::Break;
            }
            rt.queue_draw_all();
            let active = rt
                .model
                .error_started_at
                .is_some_and(|t| t.elapsed().as_secs_f64() < 0.45);
            if !active {
                rt.shake_ticking = false;
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// Unlocks the `ext-session-lock-v1` session and cleans up lock windows cleanly.
    pub fn unlock(&self) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.on_unlocked();
        if let Some(id) = rt.clock_timer.take() {
            id.remove();
        }
        if let Some(guard) = rt.lock_guard.take() {
            guard.unlock();
        }
        for win in rt.windows.drain(..) {
            win.close();
        }
        rt.areas.clear();
        rt.hits.clear();
        rt.shake_ticking = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lock_screen(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    model: &LockScreenModel,
    wallpaper: Option<&Pixbuf>,
    art: Option<&Pixbuf>,
    is_primary: bool,
    hits: &mut Vec<(LockHit, RectF)>,
) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }

    let (ar, ag, ab) = model.accent_rgb;

    // 1. Full-bleed Wallpaper (cover-crop) with AMOLED fallback
    if let Some(pb) = wallpaper {
        let pw = pb.width().max(1) as f64;
        let ph = pb.height().max(1) as f64;
        let scale = (w / pw).max(h / ph);
        let dw = pw * scale;
        let dh = ph * scale;
        let ox = (w - dw) * 0.5;
        let oy = (h - dh) * 0.5;
        cr.save().ok();
        cr.translate(ox, oy);
        cr.scale(scale, scale);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint();
        cr.restore().ok();
    } else {
        // Bold geometric AMOLED composition fallback
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
        let bg = cairo::RadialGradient::new(w * 0.5, h * 0.35, 20.0, w * 0.5, h * 0.35, w * 0.72);
        bg.add_color_stop_rgba(0.0, ar, ag, ab, 0.34);
        bg.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
        let _ = cr.set_source(&bg);
        let _ = cr.paint();
    }

    // Subtle vertical contrast scrim so typography is effortlessly readable without hiding wallpaper
    let scrim = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
    scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.34);
    scrim.add_color_stop_rgba(0.45, 0.0, 0.0, 0.0, 0.20);
    scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.58);
    let _ = cr.set_source(&scrim);
    cr.rectangle(0.0, 0.0, w, h);
    let _ = cr.fill();

    // 2. Minimal Top-Right Status Strip (Wi-Fi dot, Bluetooth dot, clean Battery bar)
    draw_status_strip(cr, w, model);

    // 3. Monumental Expressive Clock + Date
    let now_dt = glib::DateTime::now_local().ok();
    let time_str = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00:00".to_string());
    let date_str = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%A, %B %-d").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    let has_media = is_primary && model.has_active_media();
    let clock_y = if has_media { h * 0.11 } else { h * 0.22 };
    let clock_font = if has_media {
        "Inter Display Black 76"
    } else {
        "Inter Display Black 116"
    };

    // Subtle soft shadow behind display numerals
    draw_pango_text(
        cr,
        &time_str,
        0.0,
        clock_y + 4.0,
        w,
        clock_font,
        pango::Alignment::Center,
        (0.0, 0.0, 0.0, 0.38),
    );
    // Light wallpaper-harmonic tint on numerals
    let tr = (ar * 0.22 + 0.78).clamp(0.0, 1.0);
    let tg = (ag * 0.22 + 0.78).clamp(0.0, 1.0);
    let tb = (ab * 0.22 + 0.78).clamp(0.0, 1.0);
    draw_pango_text(
        cr,
        &time_str,
        0.0,
        clock_y,
        w,
        clock_font,
        pango::Alignment::Center,
        (tr, tg, tb, 0.98),
    );

    let date_y = clock_y + if has_media { 112.0 } else { 166.0 };
    draw_pango_text(
        cr,
        &date_str,
        0.0,
        date_y,
        w,
        "Inter SemiBold 15.5",
        pango::Alignment::Center,
        (0.95, 0.96, 0.99, 0.88),
    );

    // 4. Privacy-Safe Notification Indicators (dots + count only; NEVER private content)
    if !model.notification_dots.is_empty() {
        let count = model.notification_dots.len();
        let pill_w = 156.0 + (count.min(4) as f64) * 10.0;
        let pill_h = 28.0;
        let px = ((w - pill_w) * 0.5).round();
        let py = date_y + 36.0;
        rounded_rect_path(cr, px, py, pill_w, pill_h, 14.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.62);
        let _ = cr.fill();

        let mut dx = px + 16.0;
        for &(dr, dg, db) in model.notification_dots.iter().take(4) {
            cr.set_source_rgba(dr, dg, db, 0.96);
            cr.arc(dx, py + pill_h * 0.5, 4.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            dx += 11.0;
        }
        let label = if count == 1 {
            "1 notification".to_string()
        } else {
            format!("{count} notifications")
        };
        draw_pango_text(
            cr,
            &label,
            dx + 4.0,
            py + 6.0,
            pill_w - (dx - px) - 12.0,
            "Inter Medium 9",
            pango::Alignment::Left,
            (0.92, 0.93, 0.97, 0.90),
        );
    }

    if !is_primary {
        return;
    }

    // 5. Music State: Live Synced Lyrics (between clock/date and media player) + Media Card
    if let Some(ref media) = model.media
        && has_media
    {
        let lyrics_y = date_y + if model.notification_dots.is_empty() { 48.0 } else { 80.0 };
        let (prev_l, curr_l, next_l) = model.active_lyric_window();
        if curr_l.is_some() {
            if let Some(prev) = prev_l {
                draw_pango_text(
                    cr,
                    prev,
                    w * 0.15,
                    lyrics_y,
                    w * 0.70,
                    "Inter Medium 12",
                    pango::Alignment::Center,
                    (0.92, 0.94, 0.98, 0.42),
                );
            }
            if let Some(curr) = curr_l {
                draw_pango_text(
                    cr,
                    curr,
                    w * 0.12,
                    lyrics_y + 28.0,
                    w * 0.76,
                    "Inter Bold 16",
                    pango::Alignment::Center,
                    (1.0, 1.0, 1.0, 0.98),
                );
            }
            if let Some(next) = next_l {
                draw_pango_text(
                    cr,
                    next,
                    w * 0.15,
                    lyrics_y + 62.0,
                    w * 0.70,
                    "Inter Medium 12",
                    pango::Alignment::Center,
                    (0.92, 0.94, 0.98, 0.42),
                );
            }
        }

        // Compact AMOLED Media Player Card
        let card_w = 420.0_f64.min(w - 64.0);
        let card_h = 96.0;
        let card_x = ((w - card_w) * 0.5).round();
        let card_y = (h - 230.0).max(lyrics_y + 104.0);
        draw_media_card(cr, card_x, card_y, card_w, card_h, media, model, art, hits);
    }

    // 6. Bottom Authentication Capsule / Ambient Unlock Prompt
    let auth_w = 320.0;
    let auth_h = 52.0;
    let shake_x = model.error_shake_offset_px(Instant::now());
    let auth_x = ((w - auth_w) * 0.5 + shake_x).round();
    let auth_y = (h - 108.0).round();
    let auth_rect = RectF {
        x: auth_x,
        y: auth_y,
        w: auth_w,
        h: auth_h,
    };
    hits.push((LockHit::UnlockPrompt, auth_rect));

    match model.auth_phase {
        AuthPhase::Ambient => {
            rounded_rect_path(cr, auth_x + 36.0, auth_y + 8.0, auth_w - 72.0, 36.0, 18.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.58);
            let _ = cr.fill();
            rounded_rect_path(
                cr,
                auth_x + 36.5,
                auth_y + 8.5,
                auth_w - 73.0,
                35.0,
                17.5,
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
            draw_pango_text(
                cr,
                "Type password to unlock",
                auth_x,
                auth_y + 17.5,
                auth_w,
                "Inter Medium 9.5",
                pango::Alignment::Center,
                (0.94, 0.95, 0.98, 0.85),
            );
        }
        AuthPhase::Entering | AuthPhase::Verifying | AuthPhase::Error => {
            rounded_rect_path(cr, auth_x, auth_y, auth_w, auth_h, 26.0);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.88);
            let _ = cr.fill();

            rounded_rect_path(cr, auth_x + 0.75, auth_y + 0.75, auth_w - 1.5, auth_h - 1.5, 25.25);
            match model.auth_phase {
                AuthPhase::Error => cr.set_source_rgba(1.0, 0.27, 0.23, 0.92),
                AuthPhase::Verifying => cr.set_source_rgba(tr, tg, tb, 0.85),
                _ => cr.set_source_rgba(1.0, 1.0, 1.0, 0.26),
            }
            cr.set_line_width(1.5);
            let _ = cr.stroke();

            if model.auth_phase == AuthPhase::Verifying {
                draw_pango_text(
                    cr,
                    "Unlocking…",
                    auth_x,
                    auth_y + 16.0,
                    auth_w,
                    "Inter SemiBold 10.5",
                    pango::Alignment::Center,
                    (0.95, 0.96, 0.99, 0.92),
                );
            } else if model.password.is_empty() {
                draw_pango_text(
                    cr,
                    &format!("Password for {}", model.username),
                    auth_x,
                    auth_y + 16.5,
                    auth_w,
                    "Inter Medium 10",
                    pango::Alignment::Center,
                    (0.62, 0.65, 0.72, 0.88),
                );
            } else {
                // Masked password dots (capped visually at 20 dots for clean layout)
                let dot_count = model.password.chars().count().min(20);
                let step = 12.0;
                let total_w = (dot_count as f64 - 1.0).max(0.0) * step;
                let start_x = auth_x + (auth_w - total_w) * 0.5;
                let cy = auth_y + auth_h * 0.5;
                cr.set_source_rgba(0.98, 0.98, 1.0, 0.96);
                for i in 0..dot_count {
                    cr.arc(start_x + i as f64 * step, cy, 3.8, 0.0, std::f64::consts::TAU);
                    let _ = cr.fill();
                }
            }

            if let Some(ref err) = model.error_message {
                draw_pango_text(
                    cr,
                    err,
                    auth_x,
                    auth_y + auth_h + 10.0,
                    auth_w,
                    "Inter SemiBold 9.2",
                    pango::Alignment::Center,
                    (1.0, 0.40, 0.36, 0.96),
                );
            }
        }
    }
}

fn draw_status_strip(cr: &cairo::Context, w: f64, model: &LockScreenModel) {
    let mut rx = w - 28.0;
    let cy = 28.0;

    // Clean battery pill bar (no inline digit or lightning icon)
    if let Some(pct) = model.battery_percent {
        let bw = 34.0;
        let bh = 12.0;
        let bx = rx - bw;
        let by = cy - bh * 0.5;
        rounded_rect_path(cr, bx, by, bw, bh, 6.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
        let _ = cr.fill();

        let fill_w = (bw * (pct.clamp(0, 100) as f64 / 100.0)).max(4.0);
        let (br, bg, bb) = if model.battery_charging {
            (0.20, 0.85, 0.45)
        } else if pct <= 20 {
            (1.0, 0.27, 0.23)
        } else if pct <= 50 {
            (1.0, 0.68, 0.14)
        } else {
            (0.92, 0.94, 0.98)
        };
        rounded_rect_path(cr, bx, by, fill_w, bh, 6.0);
        cr.set_source_rgba(br, bg, bb, 0.92);
        let _ = cr.fill();
        rx = bx - 16.0;
    }

    if model.bluetooth_connected {
        cr.set_source_rgba(0.24, 0.62, 1.0, 0.95);
        cr.arc(rx - 4.0, cy, 4.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        rx -= 16.0;
    }

    if model.wifi_connected {
        cr.set_source_rgba(0.25, 0.86, 0.50, 0.95);
        cr.arc(rx - 4.0, cy, 4.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_media_card(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    media: &MediaSnapshot,
    model: &LockScreenModel,
    art: Option<&Pixbuf>,
    hits: &mut Vec<(LockHit, RectF)>,
) {
    rounded_rect_path(cr, x, y, w, h, 24.0);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.86);
    let _ = cr.fill();
    rounded_rect_path(cr, x + 0.5, y + 0.5, w - 1.0, h - 1.0, 23.5);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Album art
    let art_sz = 64.0;
    let ax = x + 16.0;
    let ay = y + (h - art_sz) * 0.5;
    cr.save().ok();
    rounded_rect_path(cr, ax, ay, art_sz, art_sz, 14.0);
    cr.clip();
    if let Some(pb) = art {
        let sx = art_sz / pb.width().max(1) as f64;
        let sy = art_sz / pb.height().max(1) as f64;
        cr.translate(ax, ay);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint();
    } else {
        let (ar, ag, ab) = model.accent_rgb;
        cr.set_source_rgba(ar, ag, ab, 0.32);
        cr.rectangle(ax, ay, art_sz, art_sz);
        let _ = cr.fill();
    }
    cr.restore().ok();

    // Title & Artist
    let tx = ax + art_sz + 14.0;
    let tw = w - art_sz - 144.0;
    draw_pango_text(
        cr,
        &media.title,
        tx,
        y + 18.0,
        tw,
        "Inter SemiBold 10.5",
        pango::Alignment::Left,
        (0.97, 0.97, 1.0, 0.98),
    );
    draw_pango_text(
        cr,
        &media.artist,
        tx,
        y + 40.0,
        tw,
        "Inter Medium 8.8",
        pango::Alignment::Left,
        (0.68, 0.70, 0.76, 0.92),
    );

    // Progress bar
    let bar_y = y + h - 18.0;
    let bar_w = w - art_sz - 46.0;
    rounded_rect_path(cr, tx, bar_y, bar_w, 3.5, 1.75);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
    let _ = cr.fill();
    if media.duration_ms > 0 {
        let frac = (model.current_media_position_ms() as f64 / media.duration_ms as f64).clamp(0.0, 1.0);
        rounded_rect_path(cr, tx, bar_y, (bar_w * frac).max(3.5), 3.5, 1.75);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.92);
        let _ = cr.fill();
    }

    // Media Controls (Prev / Play-Pause / Next)
    let cy = y + 38.0;
    let prev_r = RectF { x: x + w - 108.0, y: cy - 16.0, w: 30.0, h: 32.0 };
    let play_r = RectF { x: x + w - 74.0, y: cy - 16.0, w: 32.0, h: 32.0 };
    let next_r = RectF { x: x + w - 38.0, y: cy - 16.0, w: 30.0, h: 32.0 };
    hits.push((LockHit::MediaPrev, prev_r));
    hits.push((LockHit::MediaPlayPause, play_r));
    hits.push((LockHit::MediaNext, next_r));

    draw_pango_text(
        cr,
        "⏮",
        prev_r.x,
        prev_r.y + 6.0,
        prev_r.w,
        "Inter Medium 11",
        pango::Alignment::Center,
        (0.86, 0.88, 0.92, 0.90),
    );
    let play_glyph = if media.status == MediaPlaybackStatus::Playing {
        "⏸"
    } else {
        "▶"
    };
    draw_pango_text(
        cr,
        play_glyph,
        play_r.x,
        play_r.y + 5.0,
        play_r.w,
        "Inter Bold 12.5",
        pango::Alignment::Center,
        (1.0, 1.0, 1.0, 0.98),
    );
    draw_pango_text(
        cr,
        "⏭",
        next_r.x,
        next_r.y + 6.0,
        next_r.w,
        "Inter Medium 11",
        pango::Alignment::Center,
        (0.86, 0.88, 0.92, 0.90),
    );
}

fn load_art_pixbuf(url: &str) -> Option<Pixbuf> {
    let path_str = url.strip_prefix("file://").unwrap_or(url);
    let path = Path::new(path_str);
    if path.exists() {
        Pixbuf::from_file_at_scale(path, 128, 128, true).ok()
    } else {
        None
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
