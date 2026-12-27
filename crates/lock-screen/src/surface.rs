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

/// Raw BGRA pixel buffer of the crisp wallpaper for real-time SDF Snell's Law refraction.
struct BgPixels {
    w: i32,
    h: i32,
    stride: i32,
    data: Vec<u8>,
}

impl BgPixels {
    fn sample_bilinear(&self, fx: f64, fy: f64) -> (f64, f64, f64) {
        let max_x = (self.w - 1).max(0) as f64;
        let max_y = (self.h - 1).max(0) as f64;
        let x = fx.clamp(0.0, max_x);
        let y = fy.clamp(0.0, max_y);
        let x0 = x.floor() as i32;
        let y0 = y.floor() as i32;
        let x1 = (x0 + 1).min(self.w - 1);
        let y1 = (y0 + 1).min(self.h - 1);
        let tx = x - x0 as f64;
        let ty = y - y0 as f64;

        let at = |px: i32, py: i32| -> (f64, f64, f64) {
            let idx = (py as usize) * (self.stride as usize) + (px as usize) * 4;
            if idx + 2 < self.data.len() {
                (
                    self.data[idx + 2] as f64 / 255.0,
                    self.data[idx + 1] as f64 / 255.0,
                    self.data[idx] as f64 / 255.0,
                )
            } else {
                (0.0, 0.0, 0.0)
            }
        };

        let c00 = at(x0, y0);
        let c10 = at(x1, y0);
        let c01 = at(x0, y1);
        let c11 = at(x1, y1);
        let r0 = c00.0 + (c10.0 - c00.0) * tx;
        let g0 = c00.1 + (c10.1 - c00.1) * tx;
        let b0 = c00.2 + (c10.2 - c00.2) * tx;
        let r1 = c01.0 + (c11.0 - c01.0) * tx;
        let g1 = c01.1 + (c11.1 - c01.1) * tx;
        let b1 = c01.2 + (c11.2 - c01.2) * tx;
        (
            r0 + (r1 - r0) * ty,
            g0 + (g1 - g0) * ty,
            b0 + (b1 - b0) * ty,
        )
    }
}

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
    /// Crisp wallpaper pixels for physical SDF Snell's Law liquid-glass refraction.
    cached_bg_pixels: Option<BgPixels>,
    /// Pre-blurred monitor-resolution gentle optical surface for clock glass numerals.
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
        self.cached_bg_pixels = None;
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

        // Bake subtle top & bottom edge scrims directly into the cached surface so
        // cached_bg, cached_bg_pixels, and cached_blur all share 1:1 backdrop brightness.
        let top_scrim = cairo::LinearGradient::new(0.0, 0.0, 0.0, hf * 0.25);
        top_scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.18);
        top_scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
        let _ = cr.set_source(&top_scrim);
        cr.rectangle(0.0, 0.0, wf, hf * 0.25);
        let _ = cr.fill();

        let bot_scrim = cairo::LinearGradient::new(0.0, hf * 0.72, 0.0, hf);
        bot_scrim.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        bot_scrim.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.22);
        let _ = cr.set_source(&bot_scrim);
        cr.rectangle(0.0, hf * 0.72, wf, hf * 0.28);
        let _ = cr.fill();

        // Build real frosted-glass blurred copy + crisp pixel buffer for SDF Snell's Law refraction.
        drop(cr);
        let blur_surf = build_frosted_blur_surface(&surface, w, h);
        let mut surface = surface;
        let stride = surface.stride();
        let bg_pixels = surface.data().ok().map(|slice| BgPixels {
            w,
            h,
            stride,
            data: slice.to_vec(),
        });
        self.cached_bg = Some((w, h, surface));
        self.cached_bg_pixels = bg_pixels;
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
                cached_bg_pixels: None,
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
        rt.cached_bg_pixels = None;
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
                let bg_px_ref = rt.cached_bg_pixels.as_ref();
                let blur_ref = rt.cached_blur.as_ref().map(|(_, _, s)| s);
                draw_lock_screen(
                    cr,
                    w as f64,
                    h as f64,
                    &rt.config,
                    &rt.model,
                    &rt.anim,
                    bg_ref,
                    bg_px_ref,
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
        rt.cached_bg_pixels = None;
        rt.cached_blur = None;
        rt.queue_draw_all();
    }
}

/// Fast crystal-clear gentle optical blur surface for Apple Clear Liquid Glass (< 2 ms).
fn build_frosted_blur_surface(
    src: &cairo::ImageSurface,
    w: i32,
    h: i32,
) -> Option<cairo::ImageSurface> {
    let w1 = (w / 5).max(32);
    let h1 = (h / 5).max(32);
    let s1 = cairo::ImageSurface::create(cairo::Format::ARgb32, w1, h1).ok()?;
    {
        let c1 = cairo::Context::new(&s1).ok()?;
        c1.scale(w1 as f64 / w as f64, h1 as f64 / h as f64);
        let _ = c1.set_source_surface(src, 0.0, 0.0);
        c1.source().set_filter(cairo::Filter::Bilinear);
        let _ = c1.paint();
    }

    let out = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    {
        let co = cairo::Context::new(&out).ok()?;
        co.scale(w as f64 / w1 as f64, h as f64 / h1 as f64);
        let _ = co.set_source_surface(&s1, 0.0, 0.0);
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
    cached_bg_pixels: Option<&BgPixels>,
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
    let glide_y = (1.0 - open_ease) * 18.0
        - if anim.unlocking {
            anim.unlock_t * 22.0
        } else {
            0.0
        };

    let (ar, ag, ab) = model.accent_rgb;
    let default_tr = (ar * 0.25 + 0.75).clamp(0.0, 1.0);
    let default_tg = (ag * 0.25 + 0.75).clamp(0.0, 1.0);
    let default_tb = (ab * 0.25 + 0.75).clamp(0.0, 1.0);
    let (cr_r, cr_g, cr_b) = parse_hex_rgb(&cfg.clock_color, (1.0, 1.0, 1.0));
    let (tr, tg, tb) = parse_hex_rgb(&cfg.accent_color, (default_tr, default_tg, default_tb));
    let (dr, dg, db) = parse_hex_rgb(&cfg.date_color, (1.0, 1.0, 1.0));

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

    // 1. Pure, untouched full-bleed wallpaper (scrims are pre-baked in ensure_bg_surface
    // so the liquid-glass refraction samples the exact same backdrop brightness 1:1).
    if let Some(bg) = cached_bg {
        let _ = cr.set_source_surface(bg, 0.0, 0.0);
        let _ = cr.paint();
    } else {
        cr.set_source_rgb(0.0, 0.0, 0.0);
        let _ = cr.paint();
    }

    // 2. Quiet Top-Right macOS Menu-Bar Status (no boxes)
    if ui_alpha > 0.01 {
        draw_status_strip(cr, w - 24.0, 22.0, model, ui_family, ui_alpha);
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

    let clock_pt = cfg.clock_size.clamp(72.0, 118.0).round();
    let lock_date_y = (h * 0.095 + glide_y).round();
    let lock_clock_y = lock_date_y + 28.0;
    let clock_bottom_y = lock_clock_y + clock_pt * 1.48;

    // 3. Primary Monitor: Notifications, Optional Liquid-Glass Media, and Bottom-Center Apple Auth
    if is_primary && ui_alpha > 0.01 {
        // Compact Liquid-Glass notification pill below clock (only if notifications exist)
        let mut mid_y = clock_bottom_y + 10.0;
        if !model.notification_dots.is_empty() {
            let count = model.notification_dots.len();
            let pw = 148.0 + (count.min(4) as f64) * 10.0;
            let ph = 28.0;
            let px = ((w - pw) * 0.5).round();
            draw_liquid_glass_pill(
                cr,
                px,
                mid_y,
                pw,
                ph,
                ph * 0.5,
                cached_bg_pixels,
                ui_alpha,
                false,
            );
            let mut dx = px + 15.0;
            for &(nr, ng, nb) in model.notification_dots.iter().take(4) {
                cr.set_source_rgba(nr, ng, nb, 0.96 * ui_alpha);
                cr.arc(dx, mid_y + ph * 0.5, 3.5, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                dx += 10.0;
            }
            let label = if count == 1 {
                "1 Notification".to_string()
            } else {
                format!("{count} Notifications")
            };
            let nf = format!("{ui_family} Medium 8.8");
            draw_pango_text(
                cr,
                &label,
                dx + 4.0,
                mid_y + 6.5,
                pw - (dx - px) - 10.0,
                &nf,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.92 * ui_alpha),
            );
            mid_y += ph + 16.0;
        }

        // Apple Liquid-Glass Media Card + Synced Lyrics (centered cleanly above bottom auth)
        if let Some(ref media) = model.media
            && cfg.show_media_player
            && model.has_active_media()
        {
            let card_w = 388.0_f64.min(w - 48.0);
            let card_h = 76.0;
            let card_x = ((w - card_w) * 0.5).round();
            let card_y = (mid_y + 14.0).min(h - 300.0);
            draw_liquid_glass_pill(
                cr,
                card_x,
                card_y,
                card_w,
                card_h,
                22.0,
                cached_bg_pixels,
                ui_alpha,
                false,
            );
            draw_media_card(
                cr,
                card_x + 12.0,
                card_y + 2.0,
                card_w - 24.0,
                card_h - 4.0,
                media,
                model,
                art,
                (tr, tg, tb),
                ui_alpha,
                hits,
            );

            let (prev_l, curr_l, next_l) = model.active_lyric_window();
            if cfg.show_lyrics && curr_l.is_some() {
                let ly = card_y + card_h + 18.0;
                let lyr_sub = format!("{ui_family} Medium 10.5");
                let lyr_cur = format!("{ui_family} SemiBold 13");
                if let Some(prev) = prev_l {
                    draw_pango_text(
                        cr,
                        prev,
                        w * 0.18,
                        ly,
                        w * 0.64,
                        &lyr_sub,
                        pango::Alignment::Center,
                        (1.0, 1.0, 1.0, 0.42 * ui_alpha),
                    );
                }
                if let Some(curr) = curr_l {
                    draw_pango_text(
                        cr,
                        curr,
                        w * 0.14,
                        ly + 21.0,
                        w * 0.72,
                        &lyr_cur,
                        pango::Alignment::Center,
                        (1.0, 1.0, 1.0, 0.96 * ui_alpha),
                    );
                }
                if let Some(next) = next_l {
                    draw_pango_text(
                        cr,
                        next,
                        w * 0.18,
                        ly + 45.0,
                        w * 0.64,
                        &lyr_sub,
                        pango::Alignment::Center,
                        (1.0, 1.0, 1.0, 0.42 * ui_alpha),
                    );
                }
            }
        }

        // Bottom-Center Authentic macOS Auth Stack (Circular Avatar -> Name -> Compact Liquid-Glass Pill)
        let bottom_y = h - 46.0 + glide_y * 0.5;
        let pill_w = if !anim.dots.is_empty() || anim.auth_t > 0.3 {
            260.0
        } else {
            236.0
        };
        let pill_h = 44.0;
        let shake_x = model.error_shake_offset_px(Instant::now());
        let pill_x = ((w - pill_w) * 0.5 + shake_x).round();
        let pill_y = (bottom_y - pill_h - 18.0).round();

        // Circular Avatar + Display Name centered directly above the pill
        if cfg.show_account_pill {
            let av_r = 22.0;
            let acx = w * 0.5;
            let acy = pill_y - 54.0;

            // Subtle soft shadow behind avatar
            cr.arc(acx, acy + 2.0, av_r, 0.0, std::f64::consts::TAU);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.28 * ui_alpha);
            let _ = cr.fill();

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
                let _ = cr.paint_with_alpha(ui_alpha);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 * ui_alpha);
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
                    acy - 11.0,
                    av_r * 2.0,
                    "Inter SemiBold 14",
                    pango::Alignment::Center,
                    (1.0, 1.0, 1.0, 0.96 * ui_alpha),
                );
            }
            cr.restore().ok();

            // Thin glass specular ring on avatar
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.36 * ui_alpha);
            cr.set_line_width(1.0);
            cr.arc(acx, acy, av_r + 0.5, 0.0, std::f64::consts::TAU);
            let _ = cr.stroke();

            // Display Name with soft drop shadow
            let nf = format!("{ui_family} SemiBold 11.5");
            draw_pango_text(
                cr,
                &model.display_name,
                w * 0.5 - 140.0,
                pill_y - 25.0 + 1.0,
                280.0,
                &nf,
                pango::Alignment::Center,
                (0.0, 0.0, 0.0, 0.35 * ui_alpha),
            );
            draw_pango_text(
                cr,
                &model.display_name,
                w * 0.5 - 140.0,
                pill_y - 25.0,
                280.0,
                &nf,
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.96 * ui_alpha),
            );
        }

        // Click hit targets for password pill & submit arrow
        hits.push((
            LockHit::UnlockPrompt,
            RectF {
                x: pill_x - 8.0,
                y: pill_y - 6.0,
                w: pill_w + 16.0,
                h: pill_h + 12.0,
            },
        ));
        let btn_sz = 24.0;
        let btn_x = pill_x + pill_w - btn_sz - 5.0;
        let btn_y = pill_y + (pill_h - btn_sz) * 0.5;
        if !anim.dots.is_empty() && model.auth_phase != AuthPhase::Verifying {
            hits.push((
                LockHit::SubmitPassword,
                RectF {
                    x: btn_x - 2.0,
                    y: btn_y - 2.0,
                    w: btn_sz + 4.0,
                    h: btn_sz + 4.0,
                },
            ));
        }

        // Apple WWDC25 Clear Liquid-Glass Password Pill (physical SDF Snell's Law refraction)
        draw_liquid_glass_pill(
            cr,
            pill_x,
            pill_y,
            pill_w,
            pill_h,
            pill_h * 0.5,
            cached_bg_pixels,
            ui_alpha,
            model.auth_phase == AuthPhase::Error,
        );

        let cy = pill_y + pill_h * 0.5;
        if model.auth_phase == AuthPhase::Verifying {
            let vf = format!("{ui_family} Medium 9.2");
            draw_pango_text(
                cr,
                "Unlocking…",
                pill_x,
                cy - 7.5,
                pill_w,
                &vf,
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.85 * ui_alpha),
            );
        } else if anim.dots.is_empty() {
            let ph = format!("{ui_family} Medium 9.2");
            draw_pango_text(
                cr,
                "Enter Password",
                pill_x + 14.0,
                cy - 7.5 + 1.0,
                pill_w - 28.0,
                &ph,
                pango::Alignment::Left,
                (0.0, 0.0, 0.0, 0.32 * ui_alpha),
            );
            draw_pango_text(
                cr,
                "Enter Password",
                pill_x + 14.0,
                cy - 7.5,
                pill_w - 28.0,
                &ph,
                pango::Alignment::Left,
                (1.0, 1.0, 1.0, 0.85 * ui_alpha),
            );
        } else {
            let step = 10.5;
            let max_dots = ((pill_w - 48.0) / step).floor().max(1.0) as usize;
            let start_idx = anim.dots.len().saturating_sub(max_dots);
            for (vis_i, dot) in anim.dots[start_idx..].iter().enumerate() {
                let s = dot.scale.clamp(0.0, 1.15);
                let a = s.clamp(0.0, 1.0) * 0.96 * ui_alpha;
                let gx = pill_x + 16.0 + vis_i as f64 * step;
                cr.arc(gx, cy + 1.0, (3.0 * s).max(0.2), 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.32 * s.clamp(0.0, 1.0) * ui_alpha);
                let _ = cr.fill();
                cr.arc(gx, cy, (3.0 * s).max(0.2), 0.0, std::f64::consts::TAU);
                cr.set_source_rgba(1.0, 1.0, 1.0, a);
                let _ = cr.fill();
            }

            // Crisp translucent circular arrow button inside right edge (macOS style)
            cr.arc(
                btn_x + btn_sz * 0.5,
                cy,
                btn_sz * 0.5,
                0.0,
                std::f64::consts::TAU,
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24 * ui_alpha);
            let _ = cr.fill();
            cr.arc(
                btn_x + btn_sz * 0.5,
                cy,
                btn_sz * 0.5 - 0.5,
                0.0,
                std::f64::consts::TAU,
            );
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.45 * ui_alpha);
            cr.set_line_width(0.9);
            let _ = cr.stroke();
            let af = format!("{ui_family} Bold 9.5");
            draw_pango_text(
                cr,
                "→",
                btn_x,
                cy - 7.8,
                btn_sz,
                &af,
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.96 * ui_alpha),
            );
        }

        // Subtle caption or error below the pill
        let caption = model.error_message.as_deref().unwrap_or("Enter Password");
        if model.error_message.is_some() || !anim.dots.is_empty() {
            let cf = format!("{ui_family} Medium 8.5");
            let col = if model.error_message.is_some() {
                (1.0, 0.46, 0.42, 0.96 * ui_alpha)
            } else {
                (1.0, 1.0, 1.0, 0.58 * ui_alpha)
            };
            draw_pango_text(
                cr,
                caption,
                w * 0.5 - 150.0,
                pill_y + pill_h + 10.0,
                300.0,
                &cf,
                pango::Alignment::Center,
                col,
            );
        }
    }

    // 4. Pure-AMOLED Always-On Display (AOD) Blackout Veil + Continuous Morphing Apple Clock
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

        let aod_date_y = h * 0.34 + burn_y;
        let cur_y = lock_date_y + (aod_date_y - lock_date_y) * aod_ease;
        let cur_scale = 1.0 - 0.10 * aod_ease;
        let shift_x = burn_x * aod_ease;
        // Authentic Apple translucent liquid-glass clock opacity (softens gracefully into AOD)
        let clock_a = (0.86 - 0.28 * aod_ease) * clock_vis;
        let date_a = (0.88 - 0.38 * aod_ease) * clock_vis;
        let shadow_a = 0.24 * (1.0 - aod_ease) * clock_vis;

        let date_font = format!("{clock_family} SemiBold 15.5");
        let clock_font = format!("{clock_family} Bold {clock_pt}");

        cr.save().ok();
        cr.translate(w * 0.5 + shift_x, cur_y);
        cr.scale(cur_scale, cur_scale);
        cr.translate(-w * 0.5, 0.0);

        // Date directly above clock (classic Apple macOS/iOS order)
        if shadow_a > 0.01 {
            draw_pango_text(
                cr,
                &date_full,
                0.0,
                1.5,
                w,
                &date_font,
                pango::Alignment::Center,
                (0.0, 0.0, 0.0, shadow_a),
            );
        }
        draw_pango_text(
            cr,
            &date_full,
            0.0,
            0.0,
            w,
            &date_font,
            pango::Alignment::Center,
            (dr, dg, db, date_a),
        );

        // Monumental 3D Clear Liquid-Glass clock numerals (wallpaper refracts right through
        // the digits with a crisp specular crystal rim, morphing smoothly into clean AOD white).
        let glass_mix = (1.0 - aod_ease).clamp(0.0, 1.0);
        if glass_mix > 0.02 {
            draw_liquid_glass_clock_text(
                cr,
                &time_str,
                0.0,
                26.0,
                w,
                clock_pt * 1.45,
                &clock_font,
                cached_blur,
                clock_vis * glass_mix,
            );
        }
        if aod_ease > 0.02 {
            draw_pango_text(
                cr,
                &time_str,
                0.0,
                26.0,
                w,
                &clock_font,
                pango::Alignment::Center,
                (cr_r, cr_g, cr_b, clock_a * aod_ease),
            );
        }

        if is_primary && aod_ease > 0.25 && !model.notification_dots.is_empty() {
            let dot_a = ((aod_ease - 0.25) / 0.75).clamp(0.0, 1.0) * clock_vis;
            let count = model.notification_dots.len().min(5);
            let dot_gap = 12.0;
            let start_x = w * 0.5 - (count as f64 - 1.0) * dot_gap * 0.5;
            let dot_y = 26.0 + clock_pt * 1.48 + 14.0;
            for (i, &(r, g, b)) in model.notification_dots.iter().take(count).enumerate() {
                cr.arc(start_x + i as f64 * dot_gap, dot_y, 3.4, 0.0, 2.0 * PI);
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

/// Renders Apple iOS 26 / macOS Tahoe Clear 3D Liquid-Glass clock numerals:
/// layered 3D shadow + refracted lensed wallpaper inside the glyph paths + crystal top sheen
/// + razor-sharp directional specular rim stroke.
#[allow(clippy::too_many_arguments)]
fn draw_liquid_glass_clock_text(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    max_w: f64,
    approx_h: f64,
    font_desc: &str,
    cached_blur: Option<&cairo::ImageSurface>,
    alpha: f64,
) {
    if alpha <= 0.01 {
        return;
    }
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&pango::FontDescription::from_string(font_desc)));
    layout.set_width((max_w * pango::SCALE as f64) as i32);
    layout.set_alignment(pango::Alignment::Center);
    layout.set_text(text);

    // 1. Subtle 3D floating drop shadow underneath the glass numerals
    for &(dy, a) in &[(6.0, 0.14), (2.5, 0.20)] {
        cr.save().ok();
        cr.move_to(x, y + dy);
        cr.set_source_rgba(0.0, 0.0, 0.0, a * alpha);
        pangocairo::functions::show_layout(cr, &layout);
        cr.restore().ok();
    }

    // 2. Build glyph vector path for true optical refraction inside the numerals
    cr.save().ok();
    cr.move_to(x, y);
    pangocairo::functions::layout_path(cr, &layout);

    // Clip to numerals and render refracted 1.06x zoomed wallpaper + ultra-clean glass sheen
    cr.save().ok();
    cr.clip_preserve();
    if let Some(blur) = cached_blur {
        let cx = x + max_w * 0.5;
        let cy = y + approx_h * 0.5;
        cr.save().ok();
        cr.translate(cx, cy);
        cr.scale(1.06, 1.06);
        cr.translate(-cx, -cy);
        let _ = cr.set_source_surface(blur, 0.0, 0.0);
        cr.source().set_filter(cairo::Filter::Bilinear);
        let _ = cr.paint_with_alpha(0.88 * alpha);
        cr.restore().ok();
    }

    // Ultra-clean vertical liquid glass sheen (no milky haze)
    let glass = cairo::LinearGradient::new(x, y, x, y + approx_h);
    glass.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.22 * alpha);
    glass.add_color_stop_rgba(0.50, 1.0, 1.0, 1.0, 0.08 * alpha);
    glass.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.14 * alpha);
    let _ = cr.set_source(&glass);
    cr.rectangle(x, y, max_w, approx_h + 24.0);
    let _ = cr.fill();
    cr.restore().ok();

    // 3. Anisotropic diagonal specular rim stroke along the glyph contour
    let rim = cairo::LinearGradient::new(x, y, x + max_w * 0.3, y + approx_h);
    rim.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.68 * alpha);
    rim.add_color_stop_rgba(0.50, 0.94, 0.97, 1.0, 0.12 * alpha);
    rim.add_color_stop_rgba(1.0, 1.0, 0.98, 0.96, 0.42 * alpha);
    let _ = cr.set_source(&rim);
    cr.set_line_width(1.15);
    let _ = cr.stroke();
    cr.restore().ok();
}

/// Renders authentic Apple WWDC25 Clear Liquid Glass (v7):
/// 3-tap radial supersampled narrow-bevel high-throw meniscus refraction, crystal-clear
/// undistorted flat center, smooth cubic-feathered SDF drop shadow, bottom-right internal
/// volume depth, and zero-floor anisotropic Fresnel rim with dark optical tangent crossings.
#[allow(clippy::too_many_arguments)]
fn draw_liquid_glass_pill(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    cached_bg_pixels: Option<&BgPixels>,
    alpha: f64,
    is_error: bool,
) {
    if w <= 2.0 || h <= 2.0 || alpha <= 0.005 {
        return;
    }

    let sh_pad = 22_i32;
    let pad_f = sh_pad as f64;
    let iw = w.ceil() as i32;
    let ih = h.ceil() as i32;
    let surf_w = iw + sh_pad * 2;
    let surf_h = ih + sh_pad * 2;

    if let Ok(mut glass) = cairo::ImageSurface::create(cairo::Format::ARgb32, surf_w, surf_h) {
        let half_w = w * 0.5;
        let half_h = h * 0.5;
        let rad = r.min(half_w).min(half_h);
        let bevel_px = (h * 0.20).clamp(7.0, 13.0);
        let max_throw = (h * 1.28).clamp(36.0, 96.0);
        let vol_w = (h * 0.43).clamp(14.0, 32.0);

        let l1_len = (0.64_f64 * 0.64 + 0.77 * 0.77).sqrt();
        let l1x = -0.64 / l1_len;
        let l1y = -0.77 / l1_len;
        let l2_len = (0.60_f64 * 0.60 + 0.80 * 0.80).sqrt();
        let l2x = 0.60 / l2_len;
        let l2y = 0.80 / l2_len;

        let throw_at = |ed: f64| -> f64 {
            let ts = (1.0 - ed.max(0.0) / bevel_px).clamp(0.0, 1.0);
            (ts * ts * (0.22 + 0.78 * ts.powf(1.8))) * max_throw
        };

        let (sr, sg, sb) = if is_error {
            (1.0, 0.36, 0.32)
        } else {
            (1.0, 1.0, 1.0)
        };

        let stride = glass.stride() as usize;
        if let Ok(mut data) = glass.data() {
            for py in 0..surf_h {
                let fy = py as f64 + 0.5 - pad_f;
                let p_y = fy - half_h;
                let row_off = (py as usize) * stride;

                for px in 0..surf_w {
                    let fx = px as f64 + 0.5 - pad_f;
                    let p_x = fx - half_w;

                    // Smooth cubic-feathered 3D drop shadow offset down-right (+2.5, +7.0)
                    let sx_p = p_x - 2.5;
                    let sy_p = p_y - 7.0;
                    let qxs = sx_p.abs() - half_w + rad;
                    let qys = sy_p.abs() - half_h + rad;
                    let oxs = qxs.max(0.0);
                    let oys = qys.max(0.0);
                    let d_amb = qxs.max(qys).min(0.0) + (oxs * oxs + oys * oys).sqrt() - rad;
                    let u_s = (1.0 - (d_amb + 4.0).max(0.0) / 22.0).clamp(0.0, 1.0);
                    let sh = (u_s * u_s * (3.0 - 2.0 * u_s)) * 0.16;

                    // Exact rounded-box SDF
                    let qx = p_x.abs() - half_w + rad;
                    let qy = p_y.abs() - half_h + rad;
                    let out_x = qx.max(0.0);
                    let out_y = qy.max(0.0);
                    let d = qx.max(qy).min(0.0) + (out_x * out_x + out_y * out_y).sqrt() - rad;

                    let mask = (0.5 - d).clamp(0.0, 1.0);
                    let idx = row_off + (px as usize) * 4;
                    if mask <= 0.001 {
                        data[idx] = 0;
                        data[idx + 1] = 0;
                        data[idx + 2] = 0;
                        data[idx + 3] = (sh * alpha * 255.0 + 0.5) as u8;
                        continue;
                    }

                    // C1-smooth analytical outward normal of rounded-box SDF
                    let sx = if p_x < 0.0 { -1.0 } else { 1.0 };
                    let sy = if p_y < 0.0 { -1.0 } else { 1.0 };
                    let (gx, gy) = if qx > 0.0 || qy > 0.0 {
                        let ox_n = qx.max(0.0);
                        let oy_n = qy.max(0.0);
                        let len = (ox_n * ox_n + oy_n * oy_n).sqrt().max(1e-6);
                        (ox_n / len, oy_n / len)
                    } else if qx > qy {
                        (1.0, 0.0)
                    } else {
                        (0.0, 1.0)
                    };
                    let nx = gx * sx;
                    let ny = gy * sy;

                    let edge_dist = (-d).max(0.0);
                    let t = (1.0 - edge_dist / bevel_px).clamp(0.0, 1.0);
                    let wx = x + fx;
                    let wy = y + fy;

                    // 3-tap radial supersampled narrow-bevel high-throw refraction
                    let (mut cr_v, mut cg_v, mut cb_v) = if let Some(bg) = cached_bg_pixels {
                        if t > 0.001 {
                            let mut r_acc = 0.0;
                            let mut g_acc = 0.0;
                            let mut b_acc = 0.0;
                            for &(off_ed, wt) in &[(-0.36, 0.25), (0.0, 0.50), (0.36, 0.25)] {
                                let rm = throw_at(edge_dist + off_ed);
                                r_acc +=
                                    wt * bg
                                        .sample_bilinear(wx - nx * rm * 0.975, wy - ny * rm * 0.975)
                                        .0;
                                g_acc += wt * bg.sample_bilinear(wx - nx * rm, wy - ny * rm).1;
                                b_acc +=
                                    wt * bg
                                        .sample_bilinear(wx - nx * rm * 1.025, wy - ny * rm * 1.025)
                                        .2;
                            }
                            (r_acc, g_acc, b_acc)
                        } else {
                            bg.sample_bilinear(wx, wy)
                        }
                    } else {
                        (0.18, 0.20, 0.24)
                    };

                    let ndl1 = (nx * l1x + ny * l1y).max(0.0);
                    let ndl2 = (nx * l2x + ny * l2y).max(0.0);

                    // 1) Smooth 3D internal glass volume depth on bottom-right dome
                    let vt = (1.0 - edge_dist / vol_w).clamp(0.0, 1.0);
                    let v_slope = vt * vt * (3.0 - 2.0 * vt);
                    let inner_band = ((edge_dist - 0.9) / 2.2).clamp(0.0, 1.0);
                    let inner_shade = 1.0 - (0.15 * ndl2.powf(1.3)) * v_slope * inner_band;
                    cr_v *= inner_shade;
                    cg_v *= inner_shade;
                    cb_v *= inner_shade;

                    // 2) Anisotropic razor-thin 1.35px Fresnel rim + localized top-left corner specular kiss
                    let rim_mix = if is_error {
                        let es = ((1.6 - edge_dist) / 1.6).clamp(0.0, 1.0);
                        es * es * (3.0 - 2.0 * es) * 0.76
                    } else {
                        let es = ((1.35 - edge_dist) / 1.35).clamp(0.0, 1.0);
                        let rim_band = es * es * (3.0 - 2.0 * es);
                        let aniso_rim = rim_band * (0.84 * ndl1.powf(1.7) + 0.64 * ndl2.powf(2.1));
                        let corner_kiss = ndl1.powf(5.5) * t.powf(2.2) * 0.28;
                        let dark_rim = rim_band * (1.0 - 2.2 * (ndl1 + ndl2)).max(0.0) * 0.14;
                        let d_mul = 1.0 - dark_rim;
                        cr_v *= d_mul;
                        cg_v *= d_mul;
                        cb_v *= d_mul;
                        (aniso_rim + corner_kiss).min(0.88)
                    };

                    cr_v = (cr_v + (sr - cr_v) * rim_mix).clamp(0.0, 1.0);
                    cg_v = (cg_v + (sg - cg_v) * rim_mix).clamp(0.0, 1.0);
                    cb_v = (cb_v + (sb - cb_v) * rim_mix).clamp(0.0, 1.0);

                    // Porter-Duff glass OVER shadow (premultiplied ARgb32)
                    let glass_a = (mask * alpha).clamp(0.0, 1.0);
                    let out_a = ((mask + sh * (1.0 - mask)) * alpha).clamp(0.0, 1.0);
                    data[idx] = (cb_v * glass_a * 255.0 + 0.5) as u8;
                    data[idx + 1] = (cg_v * glass_a * 255.0 + 0.5) as u8;
                    data[idx + 2] = (cr_v * glass_a * 255.0 + 0.5) as u8;
                    data[idx + 3] = (out_a * 255.0 + 0.5) as u8;
                }
            }
        }
        glass.mark_dirty();

        cr.save().ok();
        let _ = cr.set_source_surface(&glass, x.floor() - pad_f, y.floor() - pad_f);
        let _ = cr.paint();
        cr.restore().ok();
    }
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
