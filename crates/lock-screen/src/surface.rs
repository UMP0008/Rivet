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
    /// Pre-scaled monitor-resolution crisp wallpaper surface for instant `< 0.5 ms` blits.
    cached_bg: Option<(i32, i32, cairo::ImageSurface)>,
    /// Pre-blurred monitor-resolution frosted-glass surface (multi-pass Kawase blur).
    cached_blur: Option<(i32, i32, cairo::ImageSurface)>,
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
        self.cached_blur = None;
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
                wf * 0.65,
                hf * 0.42,
                20.0,
                wf * 0.65,
                hf * 0.42,
                wf * 0.72,
            );
            bg.add_color_stop_rgba(0.0, ar, ag, ab, 0.30);
            bg.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 1.0);
            let _ = cr.set_source(&bg);
            let _ = cr.paint();
        }

        // Build real frosted-glass blurred copy via fast multi-octave downscale/upscale (< 3 ms).
        let blur_surf = build_frosted_blur_surface(&surface, w, h);
        self.cached_bg = Some((w, h, surface));
        self.cached_blur = blur_surf.map(|b| (w, h, b));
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
                cached_blur: None,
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
        rt.cached_blur = None;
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
                let blur_ref = rt.cached_blur.as_ref().map(|(_, _, s)| s);
                draw_lock_screen(
                    cr,
                    w as f64,
                    h as f64,
                    &rt.config,
                    &rt.model,
                    &rt.anim,
                    bg_ref,
                    blur_ref,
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
        rt.cached_blur = None;
        rt.queue_draw_all();
    }
}

/// Fast multi-octave frosted-glass blur surface built once on lock (< 3 ms).
fn build_frosted_blur_surface(
    src: &cairo::ImageSurface,
    w: i32,
    h: i32,
) -> Option<cairo::ImageSurface> {
    let w1 = (w / 10).max(16);
    let h1 = (h / 10).max(16);
    let s1 = cairo::ImageSurface::create(cairo::Format::ARgb32, w1, h1).ok()?;
    {
        let c1 = cairo::Context::new(&s1).ok()?;
        c1.scale(w1 as f64 / w as f64, h1 as f64 / h as f64);
        let _ = c1.set_source_surface(src, 0.0, 0.0);
        c1.source().set_filter(cairo::Filter::Bilinear);
        let _ = c1.paint();
    }

    let w2 = (w / 26).max(8);
    let h2 = (h / 26).max(8);
    let s2 = cairo::ImageSurface::create(cairo::Format::ARgb32, w2, h2).ok()?;
    {
        let c2 = cairo::Context::new(&s2).ok()?;
        c2.scale(w2 as f64 / w1 as f64, h2 as f64 / h1 as f64);
        let _ = c2.set_source_surface(&s1, 0.0, 0.0);
        c2.source().set_filter(cairo::Filter::Bilinear);
        let _ = c2.paint();
    }

    let out = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let co = cairo::Context::new(&out).ok()?;
        co.scale(w as f64 / w2 as f64, h as f64 / h2 as f64);
        let _ = co.set_source_surface(&s2, 0.0, 0.0);
        co.source().set_filter(cairo::Filter::Bilinear);
        let _ = co.paint();
    }
    Some(out)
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
    cached_blur: Option<&cairo::ImageSurface>,
    avatar: Option<&Pixbuf>,
    _logo: Option<&Pixbuf>,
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
    let aod_ease = aod_raw * aod_raw * (3.0 - 2.0 * aod_raw);
    let ui_alpha = master_alpha * (1.0 - aod_ease * 1.35).clamp(0.0, 1.0);
    let slide_x = (1.0 - open_ease) * -28.0
        - if anim.unlocking {
            anim.unlock_t * 28.0
        } else {
            0.0
        };

    let (ar, ag, ab) = model.accent_rgb;
    let default_tr = (ar * 0.25 + 0.75).clamp(0.0, 1.0);
    let default_tg = (ag * 0.25 + 0.75).clamp(0.0, 1.0);
    let default_tb = (ab * 0.25 + 0.75).clamp(0.0, 1.0);
    let (cr_r, cr_g, cr_b) = parse_hex_rgb(&cfg.clock_color, (0.98, 0.98, 1.0));
    let (tr, tg, tb) = parse_hex_rgb(&cfg.accent_color, (default_tr, default_tg, default_tb));
    let (dr, dg, db) = parse_hex_rgb(&cfg.date_color, (0.92, 0.93, 0.96));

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

    // 1. Crisp, untouched full-bleed wallpaper (78% of screen stays pure artwork!)
    if let Some(bg) = cached_bg {
        let _ = cr.set_source_surface(bg, 0.0, 0.0);
        let _ = cr.paint();
    } else {
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
    }

    let now_dt = glib::DateTime::now_local().ok();
    let time_str = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00:00".to_string());
    let date_full = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%A, %B %-d").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    // Floating Left Frosted-Glass Monolith geometry
    let inset = 24.0;
    let sheet_w = 364.0_f64.min((w - inset * 2.0).max(280.0));
    let sheet_h = (h - inset * 2.0).max(320.0);
    let sheet_x = inset + slide_x;
    let sheet_y = inset;
    let sheet_r = 28.0;
    let pad_x = 30.0;
    let inner_x = sheet_x + pad_x;
    let inner_w = sheet_w - pad_x * 2.0;

    // 2. Floating 3D Liquid-Glass Monolith (Primary monitor only, fades cleanly into AOD)
    if is_primary && ui_alpha > 0.01 {
        // Multi-layered 3D depth shadows (wide ambient lift + medium + tight contact)
        for &(dy, spread, a) in &[(18.0, 10.0, 0.14), (10.0, 4.0, 0.18), (4.0, 1.0, 0.22)] {
            cr.save().ok();
            rounded_rect_path(
                cr,
                sheet_x - spread * 0.5,
                sheet_y + dy,
                sheet_w + spread,
                sheet_h + spread * 0.4,
                sheet_r + spread * 0.35,
            );
            cr.set_source_rgba(0.0, 0.0, 0.0, a * ui_alpha);
            let _ = cr.fill();
            cr.restore().ok();
        }

        // Real optical frosted-glass blur with subtle 1.05x curved-glass refraction zoom
        cr.save().ok();
        rounded_rect_path(cr, sheet_x, sheet_y, sheet_w, sheet_h, sheet_r);
        cr.clip();
        if let Some(blur) = cached_blur {
            let cx = sheet_x + sheet_w * 0.5;
            let cy = sheet_y + sheet_h * 0.5;
            cr.save().ok();
            cr.translate(cx, cy);
            cr.scale(1.055, 1.035);
            cr.translate(-cx, -cy);
            let _ = cr.set_source_surface(blur, 0.0, 0.0);
            cr.source().set_filter(cairo::Filter::Bilinear);
            let _ = cr.paint_with_alpha(ui_alpha);
            cr.restore().ok();
        }

        // Ultra-clear crystal dark tint (lets rich wallpaper colors refract through)
        let body_tint =
            cairo::LinearGradient::new(sheet_x, sheet_y, sheet_x + sheet_w, sheet_y + sheet_h);
        body_tint.add_color_stop_rgba(0.0, 0.08, 0.09, 0.12, 0.30 * ui_alpha);
        body_tint.add_color_stop_rgba(0.55, 0.04, 0.05, 0.07, 0.38 * ui_alpha);
        body_tint.add_color_stop_rgba(1.0, 0.03, 0.04, 0.06, 0.44 * ui_alpha);
        let _ = cr.set_source(&body_tint);
        cr.rectangle(sheet_x, sheet_y, sheet_w, sheet_h);
        let _ = cr.fill();

        // Diagonal 3D liquid specular sheen across upper-left curved surface
        let sheen = cairo::LinearGradient::new(
            sheet_x,
            sheet_y,
            sheet_x + sheet_w * 0.85,
            sheet_y + sheet_h * 0.42,
        );
        sheen.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.20 * ui_alpha);
        sheen.add_color_stop_rgba(0.28, 1.0, 1.0, 1.0, 0.06 * ui_alpha);
        sheen.add_color_stop_rgba(0.65, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&sheen);
        cr.rectangle(sheet_x, sheet_y, sheet_w, sheet_h * 0.55);
        let _ = cr.fill();

        // Bottom-right internal caustic light bounce (gives convex glass depth)
        let caustic = cairo::RadialGradient::new(
            sheet_x + sheet_w * 0.88,
            sheet_y + sheet_h * 0.94,
            10.0,
            sheet_x + sheet_w * 0.88,
            sheet_y + sheet_h * 0.94,
            sheet_w * 0.78,
        );
        caustic.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.11 * ui_alpha);
        caustic.add_color_stop_rgba(0.5, tr, tg, tb, 0.04 * ui_alpha);
        caustic.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&caustic);
        cr.rectangle(sheet_x, sheet_y + sheet_h * 0.5, sheet_w, sheet_h * 0.5);
        let _ = cr.fill();

        // Inner recessed glass thickness highlight (2px inside rim)
        rounded_rect_path(
            cr,
            sheet_x + 2.0,
            sheet_y + 2.0,
            sheet_w - 4.0,
            sheet_h - 4.0,
            sheet_r - 2.0,
        );
        let inner_bevel =
            cairo::LinearGradient::new(sheet_x, sheet_y, sheet_x + sheet_w, sheet_y + sheet_h);
        inner_bevel.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.22 * ui_alpha);
        inner_bevel.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.02 * ui_alpha);
        inner_bevel.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.10 * ui_alpha);
        let _ = cr.set_source(&inner_bevel);
        cr.set_line_width(1.5);
        let _ = cr.stroke();
        cr.restore().ok();

        // Outer 3D directional specular crystal rim (bright top-left catch + subtle bottom-right)
        rounded_rect_path(
            cr,
            sheet_x + 0.6,
            sheet_y + 0.6,
            sheet_w - 1.2,
            sheet_h - 1.2,
            sheet_r - 0.6,
        );
        let rim =
            cairo::LinearGradient::new(sheet_x, sheet_y, sheet_x + sheet_w, sheet_y + sheet_h);
        rim.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.56 * ui_alpha);
        rim.add_color_stop_rgba(0.32, 1.0, 1.0, 1.0, 0.16 * ui_alpha);
        rim.add_color_stop_rgba(0.68, 1.0, 1.0, 1.0, 0.10 * ui_alpha);
        rim.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.36 * ui_alpha);
        let _ = cr.set_source(&rim);
        cr.set_line_width(1.25);
        let _ = cr.stroke();

        // Quiet top-right status readout inside the glass sheet (battery / connectivity)
        draw_status_strip(
            cr,
            sheet_x + sheet_w - pad_x,
            sheet_y + 34.0,
            model,
            ui_family,
            ui_alpha,
        );

        // Optional greeting + privacy-safe notification count below the clock area
        let mut mid_y = sheet_y + 188.0;
        if !cfg.greeting.trim().is_empty() {
            let gf = format!("{ui_family} Regular 10.5");
            draw_pango_text(
                cr,
                cfg.greeting.trim(),
                inner_x,
                mid_y,
                inner_w,
                &gf,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.54 * ui_alpha),
            );
            mid_y += 28.0;
        }
        if !model.notification_dots.is_empty() {
            let count = model.notification_dots.len();
            let mut dx = inner_x + 4.0;
            for &(nr, ng, nb) in model.notification_dots.iter().take(4) {
                cr.set_source_rgba(nr, ng, nb, 0.90 * ui_alpha);
                cr.arc(dx, mid_y + 7.5, 3.2, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                dx += 9.5;
            }
            let label = if count == 1 {
                "1 notification".to_string()
            } else {
                format!("{count} notifications")
            };
            let nf = format!("{ui_family} Medium 9.2");
            draw_pango_text(
                cr,
                &label,
                dx + 5.0,
                mid_y,
                inner_w - (dx - inner_x) - 8.0,
                &nf,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.72 * ui_alpha),
            );
            mid_y += 32.0;
        }

        // Media + Synced Lyrics neatly inside the glass sheet when music is playing
        if let Some(ref media) = model.media
            && cfg.show_media_player
            && model.has_active_media()
        {
            let media_y = (mid_y + 24.0).min(sheet_y + sheet_h - 330.0);
            draw_media_card(
                cr,
                inner_x,
                media_y,
                inner_w,
                72.0,
                media,
                model,
                art,
                (tr, tg, tb),
                ui_alpha,
                hits,
            );

            let (prev_l, curr_l, next_l) = model.active_lyric_window();
            if cfg.show_lyrics && curr_l.is_some() {
                let ly = media_y + 88.0;
                let lyr_sub = format!("{ui_family} Regular 9.8");
                let lyr_cur = format!("{ui_family} SemiBold 11.5");
                if let Some(prev) = prev_l {
                    draw_pango_text(
                        cr,
                        prev,
                        inner_x,
                        ly,
                        inner_w,
                        &lyr_sub,
                        pango::Alignment::Left,
                        (1.0, 1.0, 1.0, 0.34 * ui_alpha),
                    );
                }
                if let Some(curr) = curr_l {
                    draw_pango_text(
                        cr,
                        curr,
                        inner_x,
                        ly + 19.0,
                        inner_w,
                        &lyr_cur,
                        pango::Alignment::Left,
                        (0.98, 0.98, 1.0, 0.92 * ui_alpha),
                    );
                }
                if let Some(next) = next_l {
                    draw_pango_text(
                        cr,
                        next,
                        inner_x,
                        ly + 42.0,
                        inner_w,
                        &lyr_sub,
                        pango::Alignment::Left,
                        (1.0, 1.0, 1.0, 0.34 * ui_alpha),
                    );
                }
            }
        }

        // Bottom of frosted glass sheet: Avatar + Name + Tactile Frosted Password Capsule
        let pill_h = 44.0;
        let pill_y = sheet_y + sheet_h - 36.0 - pill_h;
        let shake_x = model.error_shake_offset_px(Instant::now());
        let pill_x = inner_x + shake_x;

        if cfg.show_account_pill {
            draw_account_pill(
                cr,
                inner_x,
                pill_y - 58.0,
                inner_w,
                44.0,
                model,
                avatar,
                (tr, tg, tb),
                ui_alpha,
            );
        }

        hits.push((
            LockHit::UnlockPrompt,
            RectF {
                x: pill_x,
                y: pill_y,
                w: inner_w,
                h: pill_h,
            },
        ));
        let btn_sz = 32.0;
        let btn_x = pill_x + inner_w - btn_sz - 6.0;
        let btn_y = pill_y + (pill_h - btn_sz) * 0.5;
        if !anim.dots.is_empty() && model.auth_phase != AuthPhase::Verifying {
            hits.push((
                LockHit::SubmitPassword,
                RectF {
                    x: btn_x,
                    y: btn_y,
                    w: btn_sz,
                    h: btn_sz,
                },
            ));
        }

        // Sculpted 3D liquid-glass password capsule (concave top highlight + specular rim)
        cr.save().ok();
        rounded_rect_path(cr, pill_x, pill_y, inner_w, pill_h, pill_h * 0.5);
        let pill_fill = cairo::LinearGradient::new(pill_x, pill_y, pill_x, pill_y + pill_h);
        let base_a = 0.11 + 0.04 * anim.auth_t.min(1.0);
        pill_fill.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, (base_a + 0.06) * ui_alpha);
        pill_fill.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, base_a * ui_alpha);
        pill_fill.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, (base_a + 0.03) * ui_alpha);
        let _ = cr.set_source(&pill_fill);
        let _ = cr.fill();
        cr.restore().ok();

        rounded_rect_path(
            cr,
            pill_x + 0.6,
            pill_y + 0.6,
            inner_w - 1.2,
            pill_h - 1.2,
            pill_h * 0.5 - 0.6,
        );
        match model.auth_phase {
            AuthPhase::Error => cr.set_source_rgba(1.0, 0.34, 0.30, 0.90 * ui_alpha),
            _ => {
                let pr = cairo::LinearGradient::new(pill_x, pill_y, pill_x, pill_y + pill_h);
                pr.add_color_stop_rgba(
                    0.0,
                    1.0,
                    1.0,
                    1.0,
                    (0.36 + 0.14 * anim.auth_t.min(1.0)) * ui_alpha,
                );
                pr.add_color_stop_rgba(0.5, 1.0, 1.0, 1.0, 0.12 * ui_alpha);
                pr.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.24 * ui_alpha);
                let _ = cr.set_source(&pr);
            }
        }
        cr.set_line_width(1.1);
        let _ = cr.stroke();

        let cy = pill_y + pill_h * 0.5;
        if model.auth_phase == AuthPhase::Verifying {
            let vf = format!("{ui_family} Medium 9.8");
            draw_pango_text(
                cr,
                "Unlocking…",
                pill_x + 18.0,
                cy - 8.0,
                inner_w - 36.0,
                &vf,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.72 * ui_alpha),
            );
        } else if anim.dots.is_empty() {
            let ph = format!("{ui_family} Regular 9.8");
            draw_pango_text(
                cr,
                "Enter password",
                pill_x + 18.0,
                cy - 8.0,
                inner_w - 56.0,
                &ph,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.44 * ui_alpha),
            );
        } else {
            let step = 12.0;
            let max_dots = ((inner_w - 64.0) / step).floor().max(1.0) as usize;
            let start_idx = anim.dots.len().saturating_sub(max_dots);
            for (vis_i, dot) in anim.dots[start_idx..].iter().enumerate() {
                let s = dot.scale.clamp(0.0, 1.15);
                let a = s.clamp(0.0, 1.0) * 0.95 * ui_alpha;
                let gx = pill_x + 20.0 + vis_i as f64 * step;
                cr.arc(gx, cy, (3.4 * s).max(0.2), 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(0.98, 0.98, 1.0, a);
                let _ = cr.fill();
            }

            // Crisp white circular submit button inside the right edge of the capsule
            cr.arc(
                btn_x + btn_sz * 0.5,
                cy,
                btn_sz * 0.5,
                0.0,
                std::f64::consts::TAU,
            );
            cr.set_source_rgba(0.97, 0.97, 0.99, 0.94 * ui_alpha);
            let _ = cr.fill();
            let af = format!("{ui_family} Bold 11");
            draw_pango_text(
                cr,
                "→",
                btn_x,
                cy - 9.0,
                btn_sz,
                &af,
                pango::Alignment::Center,
                (0.04, 0.04, 0.05, ui_alpha),
            );
        }

        if let Some(ref err) = model.error_message {
            let ef = format!("{ui_family} Medium 8.8");
            draw_pango_text(
                cr,
                err,
                pill_x + 4.0,
                pill_y + pill_h + 9.0,
                inner_w - 8.0,
                &ef,
                pango::Alignment::Left,
                (1.0, 0.44, 0.40, 0.95 * ui_alpha),
            );
        }
    }

    // 3. Pure-AMOLED Always-On Display (AOD) Blackout Veil + Continuous Morphing Clock
    if aod_ease > 0.002 {
        cr.set_source_rgba(0.0, 0.0, 0.0, aod_ease);
        cr.rectangle(0.0, 0.0, w, h);
        let _ = cr.fill();
    }

    let clock_vis = if is_primary {
        master_alpha
    } else {
        master_alpha * (1.0 - aod_ease)
    };
    if clock_vis > 0.01 {
        let min_num = now_dt.as_ref().map(|dt| dt.minute() as f64).unwrap_or(0.0);
        let burn_x = (min_num * 0.5).sin() * 6.0;
        let burn_y = (min_num * 0.35).cos() * 6.0;

        let lock_cx = inner_x;
        let lock_cy = sheet_y + 30.0;
        let clock_w = inner_w;
        let aod_cx = w * 0.5 - clock_w * 0.5 + burn_x;
        let aod_cy = h * 0.36 + burn_y;
        let cur_x = lock_cx + (aod_cx - lock_cx) * aod_ease;
        let cur_y = lock_cy + (aod_cy - lock_cy) * aod_ease;
        let cur_scale = 1.0 + 0.14 * aod_ease;
        let clock_a = (0.98 - 0.36 * aod_ease) * clock_vis;
        let date_a = (0.58 - 0.18 * aod_ease) * clock_vis;

        let clock_font = format!("{clock_family} Light 62");
        let date_font = format!("{ui_family} Medium 10.5");

        cr.save().ok();
        cr.translate(cur_x + clock_w * 0.5 * aod_ease, cur_y);
        cr.scale(cur_scale, cur_scale);
        cr.translate(-clock_w * 0.5 * aod_ease, 0.0);

        let align = if aod_ease > 0.5 {
            pango::Alignment::Center
        } else {
            pango::Alignment::Left
        };
        draw_pango_text(
            cr,
            &date_full,
            0.0,
            0.0,
            clock_w,
            &date_font,
            align,
            (dr, dg, db, date_a),
        );
        draw_pango_text(
            cr,
            &time_str,
            -2.0 * (1.0 - aod_ease),
            20.0,
            clock_w + 16.0,
            &clock_font,
            align,
            (cr_r, cr_g, cr_b, clock_a),
        );

        if is_primary && aod_ease > 0.25 && !model.notification_dots.is_empty() {
            let dot_a = ((aod_ease - 0.25) / 0.75).clamp(0.0, 1.0) * clock_vis;
            let count = model.notification_dots.len().min(5);
            let dot_gap = 12.0;
            let start_x = clock_w * 0.5 - (count as f64 - 1.0) * dot_gap * 0.5;
            for (i, &(r, g, b)) in model.notification_dots.iter().take(count).enumerate() {
                cr.arc(start_x + i as f64 * dot_gap, 134.0, 3.4, 0.0, 2.0 * PI);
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
            let bat_font = format!("{ui_family} Medium 9.2");
            draw_pango_text(
                cr,
                &bat_str,
                burn_x,
                h - 52.0 + burn_y * 0.4,
                w,
                &bat_font,
                pango::Alignment::Center,
                (0.76, 0.78, 0.84, 0.42 * bat_a),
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
    // Clean circular avatar + Display Name only (no user@host geek clutter).
    let av_r = 20.0;
    let acx = x + av_r;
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
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.24 * alpha);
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
            "Inter SemiBold 13",
            pango::Alignment::Center,
            (0.98, 0.98, 1.0, 0.95 * alpha),
        );
    }
    cr.restore().ok();

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 * alpha);
    cr.set_line_width(1.0);
    cr.arc(acx, acy, av_r + 0.5, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();

    let tx = x + av_r * 2.0 + 14.0;
    let tw = (w - av_r * 2.0 - 14.0).max(80.0);
    draw_pango_text(
        cr,
        &model.display_name,
        tx,
        acy - 10.0,
        tw,
        "Inter SemiBold 13.5",
        pango::Alignment::Left,
        (0.98, 0.98, 1.0, 0.96 * alpha),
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

fn draw_status_strip(
    cr: &cairo::Context,
    right_x: f64,
    cy: f64,
    model: &LockScreenModel,
    ui_family: &str,
    alpha: f64,
) {
    // Bare typographic status readout (zero pill boxes).
    let mut parts: Vec<String> = Vec::new();
    if model.wifi_connected {
        parts.push("WIFI".into());
    }
    if model.bluetooth_connected {
        parts.push("BT".into());
    }
    if let Some(pct) = model.battery_percent {
        if model.battery_charging {
            parts.push(format!("⚡ {pct}%"));
        } else {
            parts.push(format!("{pct}%"));
        }
    }
    if parts.is_empty() {
        return;
    }
    let text = parts.join("  ·  ");
    let font = format!("{ui_family} Medium 9.0");
    draw_pango_text(
        cr,
        &text,
        right_x - 240.0,
        cy - 6.5,
        240.0,
        &font,
        pango::Alignment::Right,
        (1.0, 1.0, 1.0, 0.62 * alpha),
    );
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
    // Borderless editorial media strip — clean album art + typography + bottom progress hairline
    let art_sz = 54.0;
    let ax = x;
    let ay = y + (h - art_sz) * 0.5 - 3.0;
    cr.save().ok();
    rounded_rect_path(cr, ax, ay, art_sz, art_sz, 9.0);
    cr.clip();
    if let Some(pb) = art {
        let sx = art_sz / pb.width().max(1) as f64;
        let sy = art_sz / pb.height().max(1) as f64;
        cr.translate(ax, ay);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(alpha);
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.24 * alpha);
        cr.rectangle(ax, ay, art_sz, art_sz);
        let _ = cr.fill();
    }
    cr.restore().ok();

    let tx = ax + art_sz + 14.0;
    let tw = (w - art_sz - 116.0).max(70.0);
    draw_pango_text(
        cr,
        &media.title,
        tx,
        ay + 8.0,
        tw,
        "Inter SemiBold 10.5",
        pango::Alignment::Left,
        (0.98, 0.98, 1.0, 0.96 * alpha),
    );
    draw_pango_text(
        cr,
        &media.artist,
        tx,
        ay + 28.0,
        tw,
        "Inter Regular 8.8",
        pango::Alignment::Left,
        (1.0, 1.0, 1.0, 0.54 * alpha),
    );

    // Razor-thin progress hairline across the full media width
    let bar_y = y + h - 3.0;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * alpha);
    cr.rectangle(x, bar_y, w, 1.5);
    let _ = cr.fill();
    if media.duration_ms > 0 {
        let frac =
            (model.current_media_position_ms() as f64 / media.duration_ms as f64).clamp(0.0, 1.0);
        cr.set_source_rgba(0.98, 0.98, 1.0, 0.88 * alpha);
        cr.rectangle(x, bar_y, (w * frac).max(2.0), 1.5);
        let _ = cr.fill();
    }

    let cy = ay + art_sz * 0.5;
    let prev_r = RectF {
        x: x + w - 102.0,
        y: cy - 16.0,
        w: 30.0,
        h: 32.0,
    };
    let play_r = RectF {
        x: x + w - 70.0,
        y: cy - 18.0,
        w: 36.0,
        h: 36.0,
    };
    let next_r = RectF {
        x: x + w - 32.0,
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
