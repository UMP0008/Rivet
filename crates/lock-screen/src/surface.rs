//! Expressive, Pixel/Material-inspired AMOLED Lock Screen surface (`ext-session-lock-v1`)
//! with pre-rendered wallpaper blitting (< 0.5 ms/frame) and 60fps spring animations.

use crate::model::{AuthPhase, LockScreenModel};
use crate::session_lock::SessionLockGuard;
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureClick,
};
use rivet_core::config::{LockScreenConfig, RivetConfig, parse_hex_rgb};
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
    SubmitPassword,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
}

#[derive(Clone, Debug)]
struct DotSpring {
    scale: f64,
    vel: f64,
    removing: bool,
}

#[derive(Clone, Debug)]
struct LockAnim {
    open_t: f64,
    unlocking: bool,
    unlock_t: f64,
    /// Smooth spring-interpolated capsule expansion (`0.0` = ambient pill, `1.0` = password capsule).
    auth_t: f64,
    auth_vel: f64,
    /// Per-dot tactile spring pop-in / shrink-out.
    dots: Vec<DotSpring>,
    /// Verifying pulse phase (radians).
    verify_phase: f64,
    /// Pure-AMOLED Always-On Display crossfade (`0.0` = active lock screen, `1.0` = AOD).
    aod_t: f64,
    last_activity: Instant,
    last_frame: Option<Instant>,
}

impl Default for LockAnim {
    fn default() -> Self {
        let now = Instant::now();
        Self {
            open_t: 0.0,
            unlocking: false,
            unlock_t: 0.0,
            auth_t: 0.0,
            auth_vel: 0.0,
            dots: Vec::new(),
            verify_phase: 0.0,
            aod_t: 0.0,
            last_activity: now,
            last_frame: None,
        }
    }
}

impl LockAnim {
    fn reset_for_lock(&mut self) {
        let now = Instant::now();
        self.open_t = 0.0;
        self.unlocking = false;
        self.unlock_t = 0.0;
        self.auth_t = 0.0;
        self.auth_vel = 0.0;
        self.dots.clear();
        self.verify_phase = 0.0;
        self.aod_t = 0.0;
        self.last_activity = now;
        self.last_frame = Some(now);
    }

    fn note_activity(&mut self) {
        self.last_activity = Instant::now();
    }

    fn sync_dot_count(&mut self, target: usize) {
        let active = self.dots.iter().filter(|d| !d.removing).count();
        if target > active {
            for _ in 0..(target - active) {
                self.dots.push(DotSpring {
                    scale: 0.05,
                    vel: 9.5,
                    removing: false,
                });
            }
        } else if target < active {
            let mut to_mark = active - target;
            for d in self.dots.iter_mut().rev() {
                if !d.removing && to_mark > 0 {
                    d.removing = true;
                    to_mark -= 1;
                }
            }
        }
    }

    /// Advances all lock-screen springs by `dt`. Returns `true` if still animating.
    fn step(&mut self, model: &LockScreenModel, cfg: &LockScreenConfig, now: Instant) -> bool {
        let dt = self
            .last_frame
            .map(|p| now.duration_since(p).as_secs_f64().clamp(0.001, 0.04))
            .unwrap_or(1.0 / 60.0);
        self.last_frame = Some(now);

        let mut active = false;

        // 1. Entrance fade & glide
        if !self.unlocking && self.open_t < 1.0 {
            self.open_t = (self.open_t + dt / 0.24).min(1.0);
            active = true;
        }

        // 2. Unlock exit transition
        if self.unlocking {
            self.unlock_t = (self.unlock_t + dt / 0.16).min(1.0);
            active = true;
        }

        // 3. Password capsule spring morph (`0.0` <-> `1.0`) — 4-substepped for silky 60/120Hz
        let target_auth = if model.auth_phase == AuthPhase::Ambient {
            0.0
        } else {
            1.0
        };
        let stiffness = 320.0;
        let damping = 33.5;
        let sub_dt = dt * 0.25;
        for _ in 0..4 {
            let accel = stiffness * (target_auth - self.auth_t) - damping * self.auth_vel;
            self.auth_vel += accel * sub_dt;
            self.auth_t = (self.auth_t + self.auth_vel * sub_dt).clamp(0.0, 1.04);
        }
        if (target_auth - self.auth_t).abs() > 0.002 || self.auth_vel.abs() > 0.005 {
            active = true;
        } else {
            self.auth_t = target_auth;
            self.auth_vel = 0.0;
        }

        // 4. Individual password dot pop-in / shrink-out springs
        for dot in &mut self.dots {
            let target = if dot.removing { 0.0 } else { 1.0 };
            let a = 380.0 * (target - dot.scale) - 24.0 * dot.vel;
            dot.vel += a * dt;
            dot.scale = (dot.scale + dot.vel * dt).max(0.0);
            if (target - dot.scale).abs() > 0.004 || dot.vel.abs() > 0.01 {
                active = true;
            } else {
                dot.scale = target;
                dot.vel = 0.0;
            }
        }
        self.dots.retain(|d| !(d.removing && d.scale <= 0.02));

        // 5. Verifying breathing pulse
        if model.auth_phase == AuthPhase::Verifying {
            self.verify_phase = (self.verify_phase + dt * 5.5) % std::f64::consts::TAU;
            active = true;
        }

        // 6. Error damped horizontal shake
        if model
            .error_started_at
            .is_some_and(|t| now.duration_since(t).as_secs_f64() < 0.45)
        {
            active = true;
        }

        // 7. Always-On Display (AOD) smooth crossfade when idle
        let want_aod = cfg.aod_enabled
            && !self.unlocking
            && model.auth_phase == AuthPhase::Ambient
            && now.duration_since(self.last_activity).as_secs()
                >= cfg.aod_timeout_secs.clamp(5, 180);
        let aod_target = if want_aod { 1.0 } else { 0.0 };
        let aod_dur = if want_aod { 0.85 } else { 0.28 };
        if (self.aod_t - aod_target).abs() > 0.005 {
            if want_aod {
                self.aod_t = (self.aod_t + dt / aod_dur).min(1.0);
            } else {
                self.aod_t = (self.aod_t - dt / aod_dur).max(0.0);
            }
            active = true;
        } else {
            self.aod_t = aod_target;
        }

        active
    }
}

type MediaCallback = Rc<dyn Fn(MediaCommand)>;

struct LockRuntime {
    app: Application,
    config: LockScreenConfig,
    model: LockScreenModel,
    anim: LockAnim,
    lock_guard: Option<SessionLockGuard>,
    windows: Vec<ApplicationWindow>,
    areas: Vec<DrawingArea>,
    wallpaper_pixbuf: Option<Pixbuf>,
    loaded_wallpaper_path: Option<PathBuf>,
    /// Pre-scaled monitor-resolution wallpaper + scrim surface for instant `< 0.5 ms` blits!
    cached_bg: Option<(i32, i32, cairo::ImageSurface)>,
    avatar_pixbuf: Option<Pixbuf>,
    avatar_loaded: bool,
    logo_pixbuf: Option<Pixbuf>,
    logo_loaded: bool,
    art_pixbuf: Option<Pixbuf>,
    loaded_art_url: Option<String>,
    hits: Vec<(LockHit, RectF)>,
    on_media: Option<MediaCallback>,
    clock_timer: Option<glib::SourceId>,
    anim_ticking: bool,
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
        self.cached_bg = None;
    }

    fn ensure_bg_surface(&mut self, w: i32, h: i32) {
        if w <= 1 || h <= 1 {
            return;
        }
        if let Some((cw, ch, _)) = self.cached_bg
            && cw == w
            && ch == h
        {
            return;
        }
        let Ok(surface) = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h) else {
            return;
        };
        let Ok(cr) = cairo::Context::new(&surface) else {
            return;
        };
        let wf = w as f64;
        let hf = h as f64;
        let (ar, ag, ab) = self.model.accent_rgb;

        if let Some(ref pb) = self.wallpaper_pixbuf {
            let pw = pb.width().max(1) as f64;
            let ph = pb.height().max(1) as f64;
            let scale = (wf / pw).max(hf / ph);
            let dw = pw * scale;
            let dh = ph * scale;
            let ox = (wf - dw) * 0.5;
            let oy = (hf - dh) * 0.5;
            cr.save().ok();
            cr.translate(ox, oy);
            cr.scale(scale, scale);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint();
            cr.restore().ok();
        } else {
            cr.set_source_rgb(0.0, 0.0, 0.0);
            let _ = cr.paint();
            let bg = cairo::RadialGradient::new(
                wf * 0.5,
                hf * 0.35,
                20.0,
                wf * 0.5,
                hf * 0.35,
                wf * 0.72,
            );
            bg.add_color_stop_rgba(0.0, ar, ag, ab, 0.34);
            bg.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
            let _ = cr.set_source(&bg);
            let _ = cr.paint();
        }

        // Bake vertical contrast scrim directly into cached surface (zero per-frame gradient work)
        let scrim_a = self.config.scrim_opacity.clamp(0.0, 0.85);
        let scrim = cairo::LinearGradient::new(0.0, 0.0, 0.0, hf);
        scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, (scrim_a * 0.82).min(0.85));
        scrim.add_color_stop_rgba(0.45, 0.0, 0.0, 0.0, (scrim_a * 0.50).min(0.80));
        scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, (scrim_a * 1.38).min(0.92));
        let _ = cr.set_source(&scrim);
        cr.rectangle(0.0, 0.0, wf, hf);
        let _ = cr.fill();

        self.cached_bg = Some((w, h, surface));
    }

    fn ensure_avatar_loaded(&mut self) {
        if self.avatar_loaded {
            return;
        }
        self.avatar_loaded = true;
        self.avatar_pixbuf = self
            .model
            .avatar_path
            .as_deref()
            .and_then(|p| Pixbuf::from_file_at_scale(p, 96, 96, true).ok());
    }

    fn ensure_logo_loaded(&mut self) {
        if self.logo_loaded {
            return;
        }
        self.logo_loaded = true;
        self.logo_pixbuf = load_rivet_logo_pixbuf(48);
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
        let cfg = RivetConfig::load().lock_screen;
        Self {
            runtime: Rc::new(RefCell::new(LockRuntime {
                app: app.clone(),
                config: cfg,
                model: LockScreenModel::default(),
                anim: LockAnim::default(),
                lock_guard: None,
                windows: Vec::new(),
                areas: Vec::new(),
                wallpaper_pixbuf: None,
                loaded_wallpaper_path: None,
                cached_bg: None,
                avatar_pixbuf: None,
                avatar_loaded: false,
                logo_pixbuf: None,
                logo_loaded: false,
                art_pixbuf: None,
                loaded_art_url: None,
                hits: Vec::new(),
                on_media: None,
                clock_timer: None,
                anim_ticking: false,
            })),
        }
    }

    pub fn set_media_handler(&self, cb: impl Fn(MediaCommand) + 'static) {
        self.runtime.borrow_mut().on_media = Some(Rc::new(cb));
    }

    pub fn set_wallpaper(&self, path: Option<PathBuf>) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.wallpaper_path = path;
        rt.cached_bg = None;
        if rt.model.locked {
            rt.ensure_wallpaper_loaded();
            rt.queue_draw_all();
        }
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.set_accent_rgb(rgb);
        if rt.wallpaper_pixbuf.is_none() {
            rt.cached_bg = None;
        }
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

    fn ensure_animating(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            if !rt.model.locked {
                return;
            }
            rt.anim.last_frame = Some(Instant::now());
            if rt.anim_ticking {
                rt.queue_draw_all();
                return;
            }
            rt.anim_ticking = true;
        }

        let Some(area) = self.runtime.borrow().areas.first().cloned() else {
            return;
        };
        let this = self.clone();
        area.add_tick_callback(move |_, _| {
            let (still_active, finish_unlock) = {
                let mut rt = this.runtime.borrow_mut();
                if !rt.model.locked {
                    rt.anim_ticking = false;
                    return glib::ControlFlow::Break;
                }
                let (active, done_unlock) = {
                    let LockRuntime {
                        ref mut anim,
                        ref model,
                        ref config,
                        ..
                    } = *rt;
                    let a = anim.step(model, config, Instant::now());
                    let d = anim.unlocking && anim.unlock_t >= 1.0;
                    (a, d)
                };
                rt.queue_draw_all();
                if !active || done_unlock {
                    rt.anim_ticking = false;
                }
                (active && !done_unlock, done_unlock)
            };

            if finish_unlock {
                this.finalize_unlock();
                return glib::ControlFlow::Break;
            }

            if still_active {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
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
            rt.anim.reset_for_lock();
            rt.ensure_wallpaper_loaded();
            rt.ensure_avatar_loaded();
            rt.ensure_logo_loaded();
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
                rt.ensure_bg_surface(w, h);
                let mut hits = Vec::new();
                let bg_ref = rt.cached_bg.as_ref().map(|(_, _, s)| s);
                draw_lock_screen(
                    cr,
                    w as f64,
                    h as f64,
                    &rt.config,
                    &rt.model,
                    &rt.anim,
                    bg_ref,
                    rt.avatar_pixbuf.as_ref(),
                    rt.logo_pixbuf.as_ref(),
                    rt.art_pixbuf.as_ref(),
                    is_primary,
                    &mut hits,
                );
                if is_primary {
                    rt.hits = hits;
                }
            });

            // Keyboard controller: instant spring-animated typing, AOD wake & PAM verification.
            let key = EventControllerKey::new();
            let this_key = self.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                {
                    let mut rt = this_key.runtime.borrow_mut();
                    let was_aod = rt.anim.aod_t > 0.25;
                    rt.anim.note_activity();
                    if was_aod {
                        drop(rt);
                        this_key.ensure_animating();
                        if matches!(
                            keyval,
                            gdk::Key::Shift_L
                                | gdk::Key::Shift_R
                                | gdk::Key::Control_L
                                | gdk::Key::Control_R
                        ) {
                            return glib::Propagation::Stop;
                        }
                    }
                }
                match keyval {
                    gdk::Key::Return | gdk::Key::KP_Enter => {
                        this_key.submit_or_reveal_password();
                        glib::Propagation::Stop
                    }
                    gdk::Key::BackSpace => {
                        {
                            let mut rt = this_key.runtime.borrow_mut();
                            rt.model.backspace();
                            let len = rt.model.password.chars().count().min(20);
                            rt.anim.sync_dot_count(len);
                        }
                        this_key.ensure_animating();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Escape => {
                        {
                            let mut rt = this_key.runtime.borrow_mut();
                            rt.model.clear_password();
                            rt.model.auth_phase = AuthPhase::Ambient;
                            rt.anim.sync_dot_count(0);
                        }
                        this_key.ensure_animating();
                        glib::Propagation::Stop
                    }
                    _ => {
                        if let Some(ch) = keyval.to_unicode()
                            && !ch.is_control()
                        {
                            {
                                let mut rt = this_key.runtime.borrow_mut();
                                rt.model.push_char(ch);
                                let len = rt.model.password.chars().count().min(20);
                                rt.anim.sync_dot_count(len);
                            }
                            this_key.ensure_animating();
                            return glib::Propagation::Stop;
                        }
                        glib::Propagation::Proceed
                    }
                }
            });
            win.add_controller(key);

            if is_primary {
                let motion = EventControllerMotion::new();
                let this_motion = self.clone();
                motion.connect_motion(move |_, _, _| {
                    let needs_wake = {
                        let mut rt = this_motion.runtime.borrow_mut();
                        rt.anim.note_activity();
                        rt.anim.aod_t > 0.01
                    };
                    if needs_wake {
                        this_motion.ensure_animating();
                    }
                });
                area.add_controller(motion);

                let click = GestureClick::new();
                let this_click = self.clone();
                click.connect_pressed(move |_, _, x, y| {
                    let woke_from_aod = {
                        let mut rt = this_click.runtime.borrow_mut();
                        rt.anim.note_activity();
                        rt.anim.aod_t > 0.35
                    };
                    if woke_from_aod {
                        this_click.ensure_animating();
                        return;
                    }
                    let hit = this_click
                        .runtime
                        .borrow()
                        .hits
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .map(|(h, _)| *h);
                    match hit {
                        Some(LockHit::UnlockPrompt) => {
                            {
                                let mut rt = this_click.runtime.borrow_mut();
                                if rt.model.auth_phase == AuthPhase::Ambient {
                                    rt.model.auth_phase = AuthPhase::Entering;
                                }
                            }
                            this_click.ensure_animating();
                        }
                        Some(LockHit::SubmitPassword) => {
                            this_click.submit_or_reveal_password();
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

        let rt_timer = self.runtime.clone();
        let this_timer = self.clone();
        let timer_id = glib::timeout_add_seconds_local(1, move || {
            let rt = rt_timer.borrow();
            if !rt.model.locked {
                return glib::ControlFlow::Break;
            }
            let should_trigger_aod = rt.config.aod_enabled
                && rt.model.auth_phase == AuthPhase::Ambient
                && rt.anim.aod_t < 0.99
                && Instant::now()
                    .duration_since(rt.anim.last_activity)
                    .as_secs()
                    >= rt.config.aod_timeout_secs.clamp(5, 180);
            rt.queue_draw_all();
            drop(rt);
            if should_trigger_aod {
                this_timer.ensure_animating();
            }
            glib::ControlFlow::Continue
        });

        {
            let mut rt = self.runtime.borrow_mut();
            rt.lock_guard = Some(guard);
            rt.windows = windows;
            rt.areas = areas;
            rt.clock_timer = Some(timer_id);
        }
        self.ensure_animating();
    }

    fn submit_or_reveal_password(&self) {
        let (username, password) = {
            let mut rt = self.runtime.borrow_mut();
            match rt.model.auth_phase {
                AuthPhase::Verifying => return,
                AuthPhase::Ambient => {
                    rt.model.auth_phase = AuthPhase::Entering;
                    drop(rt);
                    self.ensure_animating();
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
                    (u, p)
                }
            }
        };
        self.ensure_animating();

        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = verify_password(&username, password);
            let _ = tx.send(result);
        });

        let this = self.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    this.start_unlock_animation();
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
            rt.anim.sync_dot_count(0);
        }
        self.ensure_animating();
    }

    fn start_unlock_animation(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            if !rt.model.locked {
                return;
            }
            rt.anim.unlocking = true;
            rt.anim.unlock_t = 0.0;
        }
        self.ensure_animating();
    }

    fn finalize_unlock(&self) {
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
        rt.anim_ticking = false;
        rt.anim.dots.clear();
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        let mut rt = self.runtime.borrow_mut();
        rt.config = cfg.lock_screen.clone();
        rt.cached_bg = None;
        rt.queue_draw_all();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_lock_screen(
    cr: &cairo::Context,
    w: f64,
    h: f64,
    cfg: &LockScreenConfig,
    model: &LockScreenModel,
    anim: &LockAnim,
    cached_bg: Option<&cairo::ImageSurface>,
    avatar: Option<&Pixbuf>,
    logo: Option<&Pixbuf>,
    art: Option<&Pixbuf>,
    is_primary: bool,
    hits: &mut Vec<(LockHit, RectF)>,
) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }

    let open_ease = 1.0 - (1.0 - anim.open_t.clamp(0.0, 1.0)).powi(4);
    let exit_alpha = if anim.unlocking {
        (1.0 - anim.unlock_t.clamp(0.0, 1.0)).powi(2)
    } else {
        1.0
    };
    let master_alpha = open_ease * exit_alpha;
    let aod_raw = anim.aod_t.clamp(0.0, 1.0);
    // Smooth cubic-in-out ease for the continuous Lock Screen <-> AOD morph.
    let aod_ease = aod_raw * aod_raw * (3.0 - 2.0 * aod_raw);
    let ui_alpha = master_alpha * (1.0 - aod_ease * 1.35).clamp(0.0, 1.0);
    let glide_y = (1.0 - open_ease) * 24.0
        - if anim.unlocking {
            anim.unlock_t * 28.0
        } else {
            0.0
        };

    let (ar, ag, ab) = model.accent_rgb;

    // 1. Instant `< 0.5 ms` blit of pre-scaled wallpaper + vignette surface
    if let Some(bg) = cached_bg {
        let _ = cr.set_source_surface(bg, 0.0, 0.0);
        let _ = cr.paint();
    } else {
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
    }

    // 2. Subtle Top-Left Rivet Brand Mark + Minimal Top-Right Status Strip (fade out into AOD)
    if ui_alpha > 0.01 {
        if cfg.show_brand_mark {
            draw_brand_mark(cr, logo, ui_alpha);
        }
        draw_status_strip(cr, w, model, ui_alpha);
    }

    // Compute shared Clock & Date layout (rendered AFTER the AOD blackout veil so the exact same
    // lockscreen clock smoothly morphs in place into Always-On Display!).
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

    let has_media = is_primary && cfg.show_media_player && model.has_active_media();
    let lock_clock_y = (if has_media { h * 0.085 } else { h * 0.19 }) + glide_y;
    let base_clock_size = cfg.clock_size.clamp(64.0, 150.0);
    let active_clock_size = if has_media {
        (base_clock_size * 0.64).round()
    } else {
        base_clock_size.round()
    };
    let clock_family = if cfg.clock_font_family.trim().is_empty() {
        "Inter Display"
    } else {
        cfg.clock_font_family.trim()
    };
    let ui_family = if cfg.font_family.trim().is_empty() {
        "Inter"
    } else {
        cfg.font_family.trim()
    };
    let clock_font = format!("{clock_family} Black {active_clock_size}");
    let default_tr = (ar * 0.22 + 0.78).clamp(0.0, 1.0);
    let default_tg = (ag * 0.22 + 0.78).clamp(0.0, 1.0);
    let default_tb = (ab * 0.22 + 0.78).clamp(0.0, 1.0);
    let (cr_r, cr_g, cr_b) = parse_hex_rgb(&cfg.clock_color, (default_tr, default_tg, default_tb));
    let (tr, tg, tb) = parse_hex_rgb(&cfg.accent_color, (default_tr, default_tg, default_tb));
    // Pango points at 96 DPI render ~1.333 px per pt; give generous vertical breathing room.
    let clock_block_h = active_clock_size * 1.58;
    let date_y = lock_clock_y + clock_block_h + 6.0;
    let date_font = format!("{ui_family} SemiBold 15.5");
    let (dr, dg, db) = parse_hex_rgb(&cfg.date_color, (0.95, 0.96, 0.99));

    let has_greeting = !cfg.greeting.trim().is_empty();
    if ui_alpha > 0.01 && has_greeting {
        let greet_font = format!("{ui_family} Medium 11.5");
        draw_pango_text(
            cr,
            cfg.greeting.trim(),
            0.0,
            date_y + 32.0,
            w,
            &greet_font,
            pango::Alignment::Center,
            (dr, dg, db, 0.68 * ui_alpha),
        );
    }

    let below_header_y = date_y + if has_greeting { 68.0 } else { 42.0 };

    // 4. Privacy-Safe Notification Indicators (dots + count only; NEVER private content)
    if ui_alpha > 0.01 && !model.notification_dots.is_empty() {
        let count = model.notification_dots.len();
        let pill_w = 160.0 + (count.min(4) as f64) * 10.0;
        let pill_h = 30.0;
        let px = ((w - pill_w) * 0.5).round();
        let py = below_header_y + 12.0;
        rounded_rect_path(cr, px, py, pill_w, pill_h, 15.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.64 * ui_alpha);
        let _ = cr.fill();
        rounded_rect_path(cr, px + 0.5, py + 0.5, pill_w - 1.0, pill_h - 1.0, 14.5);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * ui_alpha);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        let mut dx = px + 16.0;
        for &(dr, dg, db) in model.notification_dots.iter().take(4) {
            cr.set_source_rgba(dr, dg, db, 0.96 * ui_alpha);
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
            py + 7.0,
            pill_w - (dx - px) - 12.0,
            "Inter Medium 9",
            pango::Alignment::Left,
            (0.92, 0.93, 0.97, 0.90 * ui_alpha),
        );
    }

    if !is_primary {
        return;
    }

    // 5. Music State: Editorial Media Card + Synced Lyrics BELOW Card (generous gap below clock/notifications)
    if let Some(ref media) = model.media
        && has_media
        && ui_alpha > 0.01
    {
        let card_w = 448.0_f64.min(w - 64.0);
        let card_h = 86.0;
        let card_x = ((w - card_w) * 0.5).round();
        let card_y = (below_header_y
            + if model.notification_dots.is_empty() {
                26.0
            } else {
                64.0
            })
            + glide_y * 0.45;
        draw_media_card(
            cr,
            card_x,
            card_y,
            card_w,
            card_h,
            media,
            model,
            art,
            (tr, tg, tb),
            ui_alpha,
            hits,
        );

        let (prev_l, curr_l, next_l) = model.active_lyric_window();
        if cfg.show_lyrics && curr_l.is_some() {
            let lyrics_y = card_y + card_h + 24.0;
            let lyr_font_sub = format!("{ui_family} Medium 11.5");
            let lyr_font_cur = format!("{ui_family} SemiBold 14.5");
            if let Some(prev) = prev_l {
                draw_pango_text(
                    cr,
                    prev,
                    w * 0.16,
                    lyrics_y,
                    w * 0.68,
                    &lyr_font_sub,
                    pango::Alignment::Center,
                    (0.90, 0.92, 0.96, 0.36 * ui_alpha),
                );
            }
            if let Some(curr) = curr_l {
                draw_pango_text(
                    cr,
                    curr,
                    w * 0.12,
                    lyrics_y + 24.0,
                    w * 0.76,
                    &lyr_font_cur,
                    pango::Alignment::Center,
                    (0.99, 0.99, 1.0, 0.96 * ui_alpha),
                );
            }
            if let Some(next) = next_l {
                draw_pango_text(
                    cr,
                    next,
                    w * 0.16,
                    lyrics_y + 52.0,
                    w * 0.68,
                    &lyr_font_sub,
                    pango::Alignment::Center,
                    (0.90, 0.92, 0.96, 0.36 * ui_alpha),
                );
            }
        }
    }

    // 6. Account Identity Pill (Avatar + Display Name + user@host)
    let auth_t = anim.auth_t.clamp(0.0, 1.05);
    let rail_w = 48.0 + (304.0 - 48.0) * auth_t.min(1.0);
    let shake_x = model.error_shake_offset_px(Instant::now());
    let rail_cx = w * 0.5 + shake_x;
    let rail_y = (h - 68.0 + glide_y * 0.6).round();

    if cfg.show_account_pill {
        let acct_w = 244.0;
        let acct_h = 50.0;
        let acct_x = ((w - acct_w) * 0.5).round();
        let acct_y = (rail_y - 46.0 - acct_h - auth_t * 10.0).round();
        draw_account_pill(
            cr,
            acct_x,
            acct_y,
            acct_w,
            acct_h,
            model,
            avatar,
            (tr, tg, tb),
            master_alpha,
        );
    }

    // 7. Unique Architectural Password Input ("Kinetic Key-Rail")
    // Zero generic black pill box — precision baseline rail + kinetic diamond glyphs!
    let hit_w = rail_w.max(240.0);
    hits.push((
        LockHit::UnlockPrompt,
        RectF {
            x: rail_cx - hit_w * 0.5,
            y: rail_y - 40.0,
            w: hit_w,
            h: 56.0,
        },
    ));
    if auth_t > 0.5 && !anim.dots.is_empty() && model.auth_phase != AuthPhase::Verifying {
        hits.push((
            LockHit::SubmitPassword,
            RectF {
                x: rail_cx + rail_w * 0.5 - 28.0,
                y: rail_y - 36.0,
                w: 36.0,
                h: 36.0,
            },
        ));
    }

    let rail_x = rail_cx - rail_w * 0.5;
    let rail_h = 2.0;
    rounded_rect_path(cr, rail_x, rail_y, rail_w, rail_h, 1.0);
    match model.auth_phase {
        AuthPhase::Error => cr.set_source_rgba(1.0, 0.30, 0.26, 0.92 * master_alpha),
        _ => cr.set_source_rgba(
            1.0,
            1.0,
            1.0,
            (0.24 + 0.12 * auth_t.min(1.0)) * master_alpha,
        ),
    }
    let _ = cr.fill();

    // Active energy fill / verifying light-bar sweep along the Key-Rail
    if model.auth_phase == AuthPhase::Verifying {
        let sweep = (anim.verify_phase.sin() * 0.5 + 0.5) * (rail_w - 72.0).max(10.0);
        rounded_rect_path(cr, rail_x + sweep, rail_y - 0.5, 72.0, 3.0, 1.5);
        cr.set_source_rgba(tr, tg, tb, 0.96 * master_alpha);
        let _ = cr.fill();
    } else if !anim.dots.is_empty() && auth_t > 0.2 {
        let fill_frac = (anim.dots.len() as f64 / 12.0).clamp(0.08, 1.0);
        let fw = rail_w * fill_frac;
        rounded_rect_path(cr, rail_cx - fw * 0.5, rail_y - 0.4, fw, 2.8, 1.4);
        cr.set_source_rgba(tr, tg, tb, 0.92 * master_alpha);
        let _ = cr.fill();
    } else if auth_t < 0.2 {
        rounded_rect_path(cr, rail_x, rail_y, rail_w, rail_h, 1.0);
        cr.set_source_rgba(tr, tg, tb, 0.65 * master_alpha);
        let _ = cr.fill();
    }

    if auth_t < 0.80 {
        let prompt_a = (1.0 - auth_t / 0.80).clamp(0.0, 1.0) * 0.82 * master_alpha;
        let prompt_font = format!("{ui_family} Medium 9.5");
        draw_pango_text(
            cr,
            "Type or tap to unlock",
            rail_cx - 140.0,
            rail_y - 26.0,
            280.0,
            &prompt_font,
            pango::Alignment::Center,
            (0.94, 0.95, 0.98, prompt_a),
        );
    }

    if auth_t > 0.15 {
        let enter_a = ((auth_t - 0.15) / 0.85).clamp(0.0, 1.0) * master_alpha;
        let glyph_cy = rail_y - 18.0;
        if model.auth_phase == AuthPhase::Verifying {
            let ver_font = format!("{ui_family} Medium 9.5");
            draw_pango_text(
                cr,
                "Verifying",
                rail_cx - 120.0,
                glyph_cy - 8.5,
                240.0,
                &ver_font,
                pango::Alignment::Center,
                (tr, tg, tb, 0.92 * enter_a),
            );
        } else if anim.dots.is_empty() {
            let ph_font = format!("{ui_family} Medium 9.8");
            draw_pango_text(
                cr,
                "Enter password",
                rail_cx - 120.0,
                glyph_cy - 8.5,
                240.0,
                &ph_font,
                pango::Alignment::Center,
                (0.76, 0.78, 0.84, 0.72 * enter_a),
            );
        } else {
            let step = 14.0;
            let count = anim.dots.len();
            let total_w = (count as f64 - 1.0).max(0.0) * step;
            let start_x = rail_cx - total_w * 0.5;
            for (i, dot) in anim.dots.iter().enumerate() {
                let s = dot.scale.clamp(0.0, 1.2);
                let a = s.clamp(0.0, 1.0) * 0.96 * enter_a;
                let gx = start_x + i as f64 * step;
                let sz = (7.2 * s).max(0.2);
                let rot = std::f64::consts::FRAC_PI_4 + (1.0 - s.min(1.0)) * 0.65;
                cr.save().ok();
                cr.translate(gx, glyph_cy);
                cr.rotate(rot);
                rounded_rect_path(cr, -sz * 0.5, -sz * 0.5, sz, sz, 1.8);
                if i + 1 == count {
                    cr.set_source_rgba(tr, tg, tb, a);
                } else {
                    cr.set_source_rgba(0.97, 0.97, 1.0, a);
                }
                let _ = cr.fill();
                cr.restore().ok();
            }
        }
    }

    if let Some(ref err) = model.error_message {
        let err_font = format!("{ui_family} SemiBold 9.2");
        draw_pango_text(
            cr,
            err,
            rail_cx - 150.0,
            rail_y + 12.0,
            300.0,
            &err_font,
            pango::Alignment::Center,
            (1.0, 0.40, 0.36, 0.96 * master_alpha),
        );
    }

    // 8. Pure-AMOLED Always-On Display (AOD) Blackout Veil + Continuous Morphing Clock
    if aod_ease > 0.002 {
        cr.set_source_rgba(0.0, 0.0, 0.0, aod_ease);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();
    }

    // Keep the exact same lockscreen clock continuously on-screen as it glides, scales, and dims
    // smoothly into pure-AMOLED Always-On Display (and morphs right back on wake).
    let clock_vis = if is_primary {
        master_alpha
    } else {
        master_alpha * (1.0 - aod_ease)
    };
    if clock_vis > 0.01 {
        let min_num = now_dt.as_ref().map(|dt| dt.minute() as f64).unwrap_or(0.0);
        let burn_x = (min_num * 0.5).sin() * 6.0;
        let burn_y = (min_num * 0.35).cos() * 6.0;
        let shift_x = burn_x * aod_ease;
        let aod_target_y = h * 0.32 + burn_y;
        let morphed_y = lock_clock_y + (aod_target_y - lock_clock_y) * aod_ease;
        let morphed_scale = 1.0 - 0.14 * aod_ease;
        let shadow_a = 0.36 * (1.0 - aod_ease) * clock_vis;
        let clock_a = (0.98 - 0.38 * aod_ease) * clock_vis;
        let date_a = (0.88 - 0.42 * aod_ease) * clock_vis;
        let block_h = clock_block_h + 6.0;

        cr.save().ok();
        cr.translate(w * 0.5 + shift_x, morphed_y + block_h * 0.5);
        cr.scale(morphed_scale, morphed_scale);
        cr.translate(-w * 0.5, -block_h * 0.5);

        if shadow_a > 0.01 {
            draw_pango_text(
                cr,
                &time_str,
                0.0,
                4.0,
                w,
                &clock_font,
                pango::Alignment::Center,
                (0.0, 0.0, 0.0, shadow_a),
            );
        }
        draw_pango_text(
            cr,
            &time_str,
            0.0,
            0.0,
            w,
            &clock_font,
            pango::Alignment::Center,
            (cr_r, cr_g, cr_b, clock_a),
        );
        draw_pango_text(
            cr,
            &date_str,
            0.0,
            block_h,
            w,
            &date_font,
            pango::Alignment::Center,
            (dr, dg, db, date_a),
        );

        // Subtle AOD unread notification dots right below the morphed date.
        if is_primary && aod_ease > 0.20 && !model.notification_dots.is_empty() {
            let dot_a = ((aod_ease - 0.20) / 0.80).clamp(0.0, 1.0) * clock_vis;
            let count = model.notification_dots.len().min(5);
            let dot_gap = 12.0;
            let start_x = w * 0.5 - (count as f64 - 1.0) * dot_gap * 0.5;
            let dot_y = block_h + 36.0;
            for (i, &(r, g, b)) in model.notification_dots.iter().take(count).enumerate() {
                cr.arc(start_x + i as f64 * dot_gap, dot_y, 3.6, 0.0, 2.0 * PI);
                cr.set_source_rgba(r, g, b, 0.72 * dot_a);
                let _ = cr.fill();
            }
        }
        cr.restore().ok();

        if is_primary
            && aod_ease > 0.25
            && let Some(pct) = model.battery_percent
        {
            let bat_a = ((aod_ease - 0.25) / 0.75).clamp(0.0, 1.0) * clock_vis;
            let bat_str = if model.battery_charging {
                format!("Charging · {pct}%")
            } else {
                format!("{pct}%")
            };
            let bat_font = format!("{ui_family} Medium 9.5");
            draw_pango_text(
                cr,
                &bat_str,
                shift_x,
                h - 54.0 + burn_y * 0.5 * aod_ease,
                w,
                &bat_font,
                pango::Alignment::Center,
                (0.70, 0.72, 0.78, 0.44 * bat_a),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_account_pill(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    model: &LockScreenModel,
    avatar: Option<&Pixbuf>,
    accent: (f64, f64, f64),
    alpha: f64,
) {
    rounded_rect_path(cr, x, y, w, h, h * 0.5);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.68 * alpha);
    let _ = cr.fill();
    rounded_rect_path(cr, x + 0.5, y + 0.5, w - 1.0, h - 1.0, h * 0.5 - 0.5);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    // Circular Avatar (scaled ~/.face or clean accent monogram)
    let av_r = 19.0;
    let acx = x + 28.0;
    let acy = y + h * 0.5;
    cr.save().ok();
    cr.arc(acx, acy, av_r, 0.0, std::f64::consts::TAU);
    cr.clip();
    if let Some(pb) = avatar {
        let pw = pb.width().max(1) as f64;
        let ph = pb.height().max(1) as f64;
        let scale = (av_r * 2.0 / pw).max(av_r * 2.0 / ph);
        let dw = pw * scale;
        let dh = ph * scale;
        cr.translate(acx - dw * 0.5, acy - dh * 0.5);
        cr.scale(scale, scale);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(alpha);
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.34 * alpha);
        cr.rectangle(acx - av_r, acy - av_r, av_r * 2.0, av_r * 2.0);
        let _ = cr.fill();
        let initial: String = model
            .display_name
            .chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_else(|| "U".to_string());
        draw_pango_text(
            cr,
            &initial,
            acx - av_r,
            acy - 10.5,
            av_r * 2.0,
            "Inter Bold 13",
            pango::Alignment::Center,
            (0.98, 0.98, 1.0, 0.95 * alpha),
        );
    }
    cr.restore().ok();

    // Crisp subtle accent rim around avatar
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.65 * alpha);
    cr.set_line_width(1.4);
    cr.arc(acx, acy, av_r + 0.5, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();

    // Full display name + user@hostname
    let tx = x + 58.0;
    let tw = w - 72.0;
    draw_pango_text(
        cr,
        &model.display_name,
        tx,
        y + 9.5,
        tw,
        "Inter SemiBold 10.2",
        pango::Alignment::Left,
        (0.97, 0.97, 1.0, 0.96 * alpha),
    );
    let sub = format!("{}@{}", model.username, model.hostname);
    draw_pango_text(
        cr,
        &sub,
        tx,
        y + 28.5,
        tw,
        "Inter Medium 8.2",
        pango::Alignment::Left,
        (0.68, 0.70, 0.76, 0.88 * alpha),
    );
}

fn draw_brand_mark(cr: &cairo::Context, logo: Option<&Pixbuf>, alpha: f64) {
    let x = 24.0;
    let y = 17.0;
    let sz = 22.0;
    if let Some(pb) = logo {
        cr.save().ok();
        let sx = sz / pb.width().max(1) as f64;
        let sy = sz / pb.height().max(1) as f64;
        cr.translate(x, y);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(0.84 * alpha);
        cr.restore().ok();
    }
    draw_pango_text(
        cr,
        "Rivet",
        x + sz + 6.0,
        y + 3.5,
        80.0,
        "Inter SemiBold 9.5",
        pango::Alignment::Left,
        (0.95, 0.96, 0.99, 0.68 * alpha),
    );
}

fn load_rivet_logo_pixbuf(size: i32) -> Option<Pixbuf> {
    let mut candidates = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(format!(
            "{home}/.local/share/icons/hicolor/256x256/apps/rivet.png"
        ));
    }
    candidates.push("/usr/share/icons/hicolor/256x256/apps/rivet.png".to_string());
    candidates.push("assets/rivet-logo.png".to_string());
    for p in candidates {
        if Path::new(&p).is_file()
            && let Ok(pb) = Pixbuf::from_file_at_scale(&p, size, size, true)
        {
            return Some(pb);
        }
    }
    None
}

fn draw_status_strip(cr: &cairo::Context, w: f64, model: &LockScreenModel, alpha: f64) {
    let mut rx = w - 28.0;
    let cy = 28.0;

    if let Some(pct) = model.battery_percent {
        let bw = 34.0;
        let bh = 12.0;
        let bx = rx - bw;
        let by = cy - bh * 0.5;
        rounded_rect_path(cr, bx, by, bw, bh, 6.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.55 * alpha);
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
        cr.set_source_rgba(br, bg, bb, 0.92 * alpha);
        let _ = cr.fill();
        rx = bx - 16.0;
    }

    if model.bluetooth_connected {
        cr.set_source_rgba(0.24, 0.62, 1.0, 0.95 * alpha);
        cr.arc(rx - 4.0, cy, 4.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        rx -= 16.0;
    }

    if model.wifi_connected {
        cr.set_source_rgba(0.25, 0.86, 0.50, 0.95 * alpha);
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
    accent: (f64, f64, f64),
    alpha: f64,
    hits: &mut Vec<(LockHit, RectF)>,
) {
    // Borderless tonal OLED media strip with integrated bottom edge progress hairline
    cr.save().ok();
    rounded_rect_path(cr, x, y, w, h, 20.0);
    cr.set_source_rgba(0.055, 0.055, 0.075, 0.88 * alpha);
    let _ = cr.fill_preserve();
    cr.clip();

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.08 * alpha);
    cr.rectangle(x, y + h - 3.0, w, 3.0);
    let _ = cr.fill();
    if media.duration_ms > 0 {
        let frac =
            (model.current_media_position_ms() as f64 / media.duration_ms as f64).clamp(0.0, 1.0);
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.95 * alpha);
        cr.rectangle(x, y + h - 3.0, (w * frac).max(3.0), 3.0);
        let _ = cr.fill();
    }
    cr.restore().ok();

    let art_sz = 58.0;
    let ax = x + 14.0;
    let ay = y + (h - art_sz) * 0.5 - 1.0;
    cr.save().ok();
    rounded_rect_path(cr, ax, ay, art_sz, art_sz, 13.0);
    cr.clip();
    if let Some(pb) = art {
        let sx = art_sz / pb.width().max(1) as f64;
        let sy = art_sz / pb.height().max(1) as f64;
        cr.translate(ax, ay);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(alpha);
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.28 * alpha);
        cr.rectangle(ax, ay, art_sz, art_sz);
        let _ = cr.fill();
    }
    cr.restore().ok();

    let tx = ax + art_sz + 14.0;
    let tw = (w - art_sz - 148.0).max(80.0);
    draw_pango_text(
        cr,
        &media.title,
        tx,
        y + 20.0,
        tw,
        "Inter SemiBold 10.5",
        pango::Alignment::Left,
        (0.97, 0.97, 1.0, 0.98 * alpha),
    );
    draw_pango_text(
        cr,
        &media.artist,
        tx,
        y + 42.0,
        tw,
        "Inter Medium 8.8",
        pango::Alignment::Left,
        (0.66, 0.68, 0.74, 0.90 * alpha),
    );

    let cy = y + h * 0.5 - 1.0;
    let prev_r = RectF {
        x: x + w - 110.0,
        y: cy - 16.0,
        w: 30.0,
        h: 32.0,
    };
    let play_r = RectF {
        x: x + w - 76.0,
        y: cy - 18.0,
        w: 36.0,
        h: 36.0,
    };
    let next_r = RectF {
        x: x + w - 36.0,
        y: cy - 16.0,
        w: 30.0,
        h: 32.0,
    };
    hits.push((LockHit::MediaPrev, prev_r));
    hits.push((LockHit::MediaPlayPause, play_r));
    hits.push((LockHit::MediaNext, next_r));

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * alpha);
    cr.arc(
        play_r.x + play_r.w * 0.5,
        cy,
        16.0,
        0.0,
        std::f64::consts::TAU,
    );
    let _ = cr.fill();

    let pcx = prev_r.x + prev_r.w * 0.5;
    cr.set_source_rgba(0.90, 0.92, 0.96, 0.88 * alpha);
    cr.rectangle(pcx - 5.5, cy - 5.0, 1.8, 10.0);
    let _ = cr.fill();
    cr.move_to(pcx + 5.0, cy - 5.0);
    cr.line_to(pcx - 3.0, cy);
    cr.line_to(pcx + 5.0, cy + 5.0);
    cr.close_path();
    let _ = cr.fill();

    let mcx = play_r.x + play_r.w * 0.5;
    cr.set_source_rgba(0.98, 0.98, 1.0, 0.98 * alpha);
    if media.status == MediaPlaybackStatus::Playing {
        rounded_rect_path(cr, mcx - 4.5, cy - 5.5, 3.0, 11.0, 1.0);
        let _ = cr.fill();
        rounded_rect_path(cr, mcx + 1.5, cy - 5.5, 3.0, 11.0, 1.0);
        let _ = cr.fill();
    } else {
        cr.move_to(mcx - 3.5, cy - 6.0);
        cr.line_to(mcx + 6.0, cy);
        cr.line_to(mcx - 3.5, cy + 6.0);
        cr.close_path();
        let _ = cr.fill();
    }

    let ncx = next_r.x + next_r.w * 0.5;
    cr.set_source_rgba(0.90, 0.92, 0.96, 0.88 * alpha);
    cr.move_to(ncx - 5.0, cy - 5.0);
    cr.line_to(ncx + 3.0, cy);
    cr.line_to(ncx - 5.0, cy + 5.0);
    cr.close_path();
    let _ = cr.fill();
    cr.rectangle(ncx + 3.7, cy - 5.0, 1.8, 10.0);
    let _ = cr.fill();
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
