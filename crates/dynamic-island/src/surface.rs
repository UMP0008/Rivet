use crate::accent::IconAccentCache;
use crate::model::{
    CollectedNotification, IslandState, MediaSummary, NotificationPhase, battery_color_tier,
    format_time_mm_ss,
};
use crate::physics::{IslandPhysics, IslandRenderFrame, integrated_osd_width};
use gtk::cairo;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, DrawingArea, EventControllerMotion, GestureClick};
use rivet_core::config::{AnimationMode, NotchConfig, RivetConfig, parse_hex_rgb};
use rivet_core::fluid::AnchorOrigin;
use rivet_core::state::ClockStyle;
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::lyrics::SyncedLyrics;
use rivet_services::media::MediaCommand;
use rivet_services::osd::{HubCommand, OsdEvent, OsdKind};
use rivet_services::recorder::{RecordingKind, format_duration};
use rivet_services::sysmon::{SysResourceSampler, SysResourceSnapshot};
use rivet_services::system_controls::PowerAction;
use rivet_services::weather::{WeatherKind, WeatherSnapshot};
use rivet_ui::fluid_surface::{LayerKeyboardPolicy, configure_layer_window};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Instant;

const SURFACE_WIDTH: i32 = 680;
const SURFACE_HEIGHT: i32 = 520;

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

#[derive(Default)]
struct HitRegions {
    notch: Option<RectF>,
    collected_dots: Vec<(u64, RectF)>,
    clear_collected_btn: Option<RectF>,
    notif_cards: Vec<(u64, RectF)>,
    media_prev: Option<RectF>,
    media_play_pause: Option<RectF>,
    media_next: Option<RectF>,
    media_progress: Option<RectF>,
    hub_peek_toggle: Option<RectF>,
    hub_clock_style_btn: Option<RectF>,
    hub_mute_btn: Option<RectF>,
    hub_vol_bar: Option<RectF>,
    hub_bl_bar: Option<RectF>,
    hub_dnd_btn: Option<RectF>,
    hub_night_btn: Option<RectF>,
    hub_apps_btn: Option<RectF>,
    power_btns: Vec<(PowerAction, RectF)>,
    power_close_btn: Option<RectF>,
    recording_stop_btn: Option<RectF>,
}

impl HitRegions {
    fn is_clickable(&self, x: f64, y: f64) -> bool {
        self.collected_dots.iter().any(|(_, r)| r.contains(x, y))
            || self.clear_collected_btn.is_some_and(|r| r.contains(x, y))
            || self.notif_cards.iter().any(|(_, r)| r.contains(x, y))
            || self.media_prev.is_some_and(|r| r.contains(x, y))
            || self.media_play_pause.is_some_and(|r| r.contains(x, y))
            || self.media_next.is_some_and(|r| r.contains(x, y))
            || self.media_progress.is_some_and(|r| r.contains(x, y))
            || self.hub_mute_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_vol_bar.is_some_and(|r| r.contains(x, y))
            || self.hub_bl_bar.is_some_and(|r| r.contains(x, y))
            || self.hub_dnd_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_night_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_apps_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_clock_style_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_peek_toggle.is_some_and(|r| r.contains(x, y))
            || self.power_close_btn.is_some_and(|r| r.contains(x, y))
            || self.power_btns.iter().any(|(_, r)| r.contains(x, y))
            || self.recording_stop_btn.is_some_and(|r| r.contains(x, y))
    }
}

type MediaCmdCallback = Rc<dyn Fn(MediaCommand)>;
type HubCmdCallback = Rc<dyn Fn(HubCommand)>;
type ClockStyleCallback = Rc<dyn Fn(ClockStyle)>;
type PowerActionCallback = Rc<dyn Fn(PowerAction)>;
type StopRecordingCallback = Rc<dyn Fn()>;

struct IslandRuntime {
    epoch: Instant,
    state: IslandState,
    physics: IslandPhysics,
    last_frame: IslandRenderFrame,
    last_tick_us: Option<i64>,
    anim_mode: AnimationMode,
    notch_cfg: NotchConfig,
    accent_cache: IconAccentCache,
    notif_icons: std::collections::HashMap<u64, Option<Pixbuf>>,
    sys_sampler: SysResourceSampler,
    hits: HitRegions,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    last_input_rects: Vec<(i32, i32, i32, i32)>,
    on_media_cmd: Option<MediaCmdCallback>,
    on_hub_cmd: Option<HubCmdCallback>,
    on_clock_style: Option<ClockStyleCallback>,
    on_power_action: Option<PowerActionCallback>,
    on_stop_recording: Option<StopRecordingCallback>,
}

impl IslandRuntime {
    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
}

#[derive(Clone)]
pub struct DynamicIslandSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    runtime: Rc<RefCell<IslandRuntime>>,
    ticking: Rc<Cell<bool>>,
    collect_timer_gen: Rc<Cell<u64>>,
}

impl DynamicIslandSurface {
    pub fn mount(app: &Application, config: Rc<RefCell<RivetConfig>>) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · Dynamic Island")
            .default_width(SURFACE_WIDTH)
            .default_height(SURFACE_HEIGHT)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::TopCenter,
            LayerKeyboardPolicy::None,
            "rivet-dynamic-island",
        );

        let area = DrawingArea::new();
        area.set_content_width(SURFACE_WIDTH);
        area.set_content_height(SURFACE_HEIGHT);
        area.set_hexpand(true);
        area.set_vexpand(true);
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let notch_cfg = config.borrow().notch.clone();
        let mut physics = IslandPhysics::new();
        let mut initial_state = IslandState::default();
        initial_state.clock_style = ClockStyle::from_str_id(&notch_cfg.clock_style);
        let last_frame = physics.step(&initial_state, 0, 1.0 / 60.0, anim_mode);

        let runtime = Rc::new(RefCell::new(IslandRuntime {
            epoch: Instant::now(),
            state: initial_state,
            physics,
            last_frame,
            last_tick_us: None,
            anim_mode,
            notch_cfg,
            accent_cache: IconAccentCache::default(),
            notif_icons: std::collections::HashMap::new(),
            sys_sampler: SysResourceSampler::default(),
            hits: HitRegions::default(),
            pointer_xy: None,
            pointer_cursor: false,
            last_input_rects: Vec::new(),
            on_media_cmd: None,
            on_hub_cmd: None,
            on_clock_style: None,
            on_power_action: None,
            on_stop_recording: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            ACTIVE_NOTCH_CFG.with(|c| *c.borrow_mut() = rt.notch_cfg.clone());
            let now_ms = rt.now_ms();
            let state = rt.state.clone();
            let frame = rt.last_frame.clone();
            let pointer_xy = rt.pointer_xy;
            let sys_res = if state.peek_open && state.peek_expanded {
                Some(rt.sys_sampler.sample_if_stale())
            } else {
                None
            };
            let mut hits = HitRegions::default();
            let notif_icons = rt.notif_icons.clone();
            draw_notch_and_stack(
                cr,
                w as f64,
                h as f64,
                now_ms,
                &state,
                &frame,
                pointer_xy,
                sys_res,
                &notif_icons,
                &mut rt.accent_cache,
                &mut hits,
            );
            rt.hits = hits;
        });

        let surface_handle = Self {
            window,
            area: area.clone(),
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
            collect_timer_gen: Rc::new(Cell::new(0)),
        };

        // Interactive hover: smoothly expands details only while hovering the notch itself,
        // and immediately collapses back to the smaller pill on unhover.
        let motion = EventControllerMotion::new();
        {
            let handle = surface_handle.clone();
            motion.connect_enter(move |_, x, y| {
                let mut rt = handle.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let on_notch = rt.hits.notch.is_some_and(|r| r.contains(x, y));
                let on_card = rt.hits.notif_cards.iter().any(|(_, r)| r.contains(x, y));
                rt.state.hovered = on_notch || on_card;
                rt.state.hovered_dot_seq = rt
                    .hits
                    .collected_dots
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(seq, _)| *seq);
                let clickable = rt.hits.is_clickable(x, y);
                let cursor_changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if cursor_changed {
                    handle
                        .area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                handle.wake();
            });
        }
        {
            let handle = surface_handle.clone();
            motion.connect_motion(move |_, x, y| {
                let mut rt = handle.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let on_notch = rt.hits.notch.is_some_and(|r| r.contains(x, y));
                let on_card = rt.hits.notif_cards.iter().any(|(_, r)| r.contains(x, y));
                let next_hovered = on_notch || on_card;
                let hover_changed = rt.state.hovered != next_hovered;
                rt.state.hovered = next_hovered;
                if !next_hovered && rt.state.peek_open {
                    rt.state.peek_open = false;
                    rt.state.peek_expanded = false;
                }
                let next_dot = rt
                    .hits
                    .collected_dots
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(seq, _)| *seq);
                let dot_changed = rt.state.hovered_dot_seq != next_dot;
                rt.state.hovered_dot_seq = next_dot;
                let clickable = rt.hits.is_clickable(x, y);
                let cursor_changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                let needs_hover_redraw = (rt.state.persistent_media.is_some()
                    && rt.state.is_expanded_detail())
                    || (rt.state.peek_open && rt.state.peek_expanded);
                drop(rt);
                if cursor_changed {
                    handle
                        .area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                if hover_changed {
                    handle.wake();
                } else if dot_changed || cursor_changed || needs_hover_redraw {
                    handle.area.queue_draw();
                }
            });
        }
        {
            let handle = surface_handle.clone();
            motion.connect_leave(move |_| {
                let mut rt = handle.runtime.borrow_mut();
                rt.pointer_xy = None;
                rt.state.hovered = false;
                rt.state.peek_open = false;
                rt.state.peek_expanded = false;
                rt.state.pinned_expanded = false;
                rt.state.hovered_dot_seq = None;
                let cursor_changed = rt.pointer_cursor;
                rt.pointer_cursor = false;
                drop(rt);
                if cursor_changed {
                    handle.area.set_cursor_from_name(None);
                }
                handle.wake();
            });
        }
        area.add_controller(motion);

        // Interactive click: collected dots, media controls, seek bar, hub controls, notification cards.
        let click = GestureClick::new();
        {
            let handle = surface_handle.clone();
            click.connect_pressed(move |_, _, x, y| {
                let mut media_action: Option<(MediaCmdCallback, MediaCommand)> = None;
                let mut hub_action: Option<(HubCmdCallback, HubCommand)> = None;
                let mut power_action: Option<(PowerActionCallback, PowerAction)> = None;
                let mut stop_rec_action: Option<StopRecordingCallback> = None;
                {
                    let mut rt = handle.runtime.borrow_mut();
                    let now_ms = rt.now_ms();

                    // 0a. Active Recording Stop button in notch
                    if rt.hits.recording_stop_btn.is_some_and(|r| r.contains(x, y)) {
                        stop_rec_action = rt.on_stop_recording.clone();
                    }
                    // 0b. Notch Power Menu buttons (Lock / Sleep / Reboot / Shut Down)
                    else if rt.state.power_menu_open {
                        if rt.hits.power_close_btn.is_some_and(|r| r.contains(x, y)) {
                            rt.state.power_menu_open = false;
                            rt.state.power_confirm = None;
                        } else if let Some((act, _)) = rt
                            .hits
                            .power_btns
                            .iter()
                            .find(|(_, r)| r.contains(x, y))
                            .copied()
                        {
                            let needs_confirm =
                                matches!(act, PowerAction::Reboot | PowerAction::PowerOff);
                            if !needs_confirm || rt.state.power_confirm == Some(act) {
                                rt.state.power_menu_open = false;
                                rt.state.power_confirm = None;
                                if let Some(cb) = rt.on_power_action.clone() {
                                    power_action = Some((cb, act));
                                }
                            } else {
                                rt.state.power_confirm = Some(act);
                            }
                        } else if !rt.hits.notch.is_some_and(|r| r.contains(x, y)) {
                            rt.state.power_menu_open = false;
                            rt.state.power_confirm = None;
                        }
                    }
                    // 1. Collected notification dot on right side of notch -> recall with full tear-off animation!
                    else if let Some((seq, _)) = rt
                        .hits
                        .collected_dots
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .copied()
                    {
                        if rt.state.recall_collected(seq, now_ms)
                            && let Some((new_seq, app_name, app_icon)) = rt
                                .state
                                .notifications
                                .first()
                                .map(|n| (n.seq, n.app_name.clone(), n.app_icon.clone()))
                        {
                            let pb = rt.accent_cache.resolve(&app_name, &app_icon).pixbuf;
                            rt.notif_icons.insert(new_seq, pb);
                        }
                    }
                    // 2. Clear all collected dots button
                    else if rt
                        .hits
                        .clear_collected_btn
                        .is_some_and(|r| r.contains(x, y))
                    {
                        rt.state.clear_collected();
                    }
                    // 3. Active notification card -> open attached file/folder (if any) & smooth dismiss
                    else if let Some((seq, _)) = rt
                        .hits
                        .notif_cards
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .copied()
                    {
                        let open_target = rt
                            .state
                            .notifications
                            .iter()
                            .find(|n| n.seq == seq)
                            .and_then(|n| n.action_path.clone());
                        if let Some(target) = open_target {
                            open_notification_path(&target);
                        }
                        rt.state.dismiss_notification(seq, now_ms);
                    }
                    // 4. Expanded Idle Control Hub interactive controls
                    else if rt.hits.hub_mute_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.ambient_volume_muted = !rt.state.ambient_volume_muted;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::ToggleMute));
                        }
                    } else if let Some(bar) = rt.hits.hub_vol_bar
                        && bar.contains(x, y)
                    {
                        let pct = (((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u8;
                        rt.state.ambient_volume_percent = pct;
                        rt.state.ambient_volume_muted = false;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetVolume(pct)));
                        }
                    } else if let Some(bar) = rt.hits.hub_bl_bar
                        && bar.contains(x, y)
                    {
                        let pct = (((x - bar.x) / bar.w.max(1.0)).clamp(0.02, 1.0) * 100.0).round() as u8;
                        rt.state.ambient_brightness_percent = pct;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetBrightness(pct)));
                        }
                    } else if rt.hits.hub_dnd_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.dnd_enabled = !rt.state.dnd_enabled;
                    } else if rt.hits.hub_night_btn.is_some_and(|r| r.contains(x, y)) {
                        let next = !rt.state.night_light_enabled;
                        rt.state.night_light_enabled = next;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetNightLight(next)));
                        }
                    } else if rt.hits.hub_apps_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.peek_open = false;
                        rt.state.peek_expanded = false;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::OpenAppFinder));
                        }
                    }
                    // 5. Media controls & seekable progress bar
                    else if rt.hits.media_prev.is_some_and(|r| r.contains(x, y)) {
                        if let Some(cb) = rt.on_media_cmd.clone() {
                            media_action = Some((cb, MediaCommand::Previous));
                        }
                    } else if rt.hits.media_play_pause.is_some_and(|r| r.contains(x, y)) {
                        if let Some(cb) = rt.on_media_cmd.clone() {
                            media_action = Some((cb, MediaCommand::PlayPause));
                        }
                    } else if rt.hits.media_next.is_some_and(|r| r.contains(x, y)) {
                        if let Some(cb) = rt.on_media_cmd.clone() {
                            media_action = Some((cb, MediaCommand::Next));
                        }
                    } else if let Some(bar) = rt.hits.media_progress
                        && bar.contains(x, y)
                    {
                        let ratio = ((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0);
                        if let Some(ref mut media) = rt.state.persistent_media
                            && media.duration_ms > 0
                        {
                            media.position_ms = (ratio * media.duration_ms as f64) as u64;
                            media.position_updated_at_ms = now_ms;
                        }
                        if let Some(cb) = rt.on_media_cmd.clone() {
                            media_action = Some((cb, MediaCommand::SeekRatio(ratio)));
                        }
                    }
                    // 5b. Clicking the clock or style pill in the expanded idle hub cycles modern clock styles!
                    else if rt.state.peek_open
                        && rt.state.peek_expanded
                        && rt.hits.hub_clock_style_btn.is_some_and(|r| r.contains(x, y))
                    {
                        let next = rt.state.clock_style.next();
                        rt.state.clock_style = next;
                        if let Some(cb) = rt.on_clock_style.clone() {
                            drop(rt);
                            cb(next);
                            handle.wake();
                            return;
                        }
                    }
                    // 6. Clicking idle peek notch expands/collapses the full Control & Activity Hub!
                    else if rt.state.peek_open && rt.hits.notch.is_some_and(|r| r.contains(x, y)) {
                        rt.state.peek_expanded = !rt.state.peek_expanded;
                        if rt.state.peek_expanded {
                            // Prime CPU baseline immediately so first 1s refresh has an accurate delta.
                            rt.sys_sampler.sample_if_stale();
                            let h_poll = handle.clone();
                            glib::timeout_add_seconds_local(1, move || {
                                let still_open = {
                                    let rt = h_poll.runtime.borrow();
                                    rt.state.peek_open && rt.state.peek_expanded
                                };
                                if still_open {
                                    h_poll.area.queue_draw();
                                    glib::ControlFlow::Continue
                                } else {
                                    glib::ControlFlow::Break
                                }
                            });
                        }
                    }
                }

                if let Some((cb, cmd)) = media_action {
                    cb(cmd);
                }
                if let Some((cb, cmd)) = hub_action {
                    cb(cmd);
                }
                if let Some((cb, act)) = power_action {
                    cb(act);
                }
                if let Some(cb) = stop_rec_action {
                    cb();
                }
                handle.wake();
            });
        }
        area.add_controller(click);

        surface_handle
    }

    pub fn set_media_command_handler(&self, handler: impl Fn(MediaCommand) + 'static) {
        self.runtime.borrow_mut().on_media_cmd = Some(Rc::new(handler));
    }

    pub fn set_hub_command_handler(&self, handler: impl Fn(HubCommand) + 'static) {
        self.runtime.borrow_mut().on_hub_cmd = Some(Rc::new(handler));
    }

    pub fn set_clock_style(&self, style: ClockStyle) {
        self.runtime.borrow_mut().state.clock_style = style;
        if self.window.is_visible() {
            self.area.queue_draw();
        }
    }

    pub fn set_weather(&self, snap: WeatherSnapshot) {
        self.runtime.borrow_mut().state.weather = Some(snap);
        if self.window.is_visible() {
            self.area.queue_draw();
        }
    }

    pub fn set_clock_style_handler(&self, handler: impl Fn(ClockStyle) + 'static) {
        self.runtime.borrow_mut().on_clock_style = Some(Rc::new(handler));
    }

    pub fn set_power_action_handler(&self, handler: impl Fn(PowerAction) + 'static) {
        self.runtime.borrow_mut().on_power_action = Some(Rc::new(handler));
    }

    pub fn set_stop_recording_handler(&self, handler: impl Fn() + 'static) {
        self.runtime.borrow_mut().on_stop_recording = Some(Rc::new(handler));
    }

    pub fn on_recording_started(&self, kind: RecordingKind, audio_enabled: bool) {
        self.runtime
            .borrow_mut()
            .state
            .set_recording(kind, audio_enabled);
        self.wake();
    }

    pub fn on_recording_tick(&self, kind: RecordingKind, elapsed_secs: u64, level: f64) {
        self.runtime
            .borrow_mut()
            .state
            .update_recording_tick(kind, elapsed_secs, level);
        self.wake();
    }

    pub fn on_recording_stopped(&self) {
        self.runtime.borrow_mut().state.clear_recording();
        self.wake();
    }

    /// Expands the top-center notch into the interactive AMOLED Power Menu.
    pub fn open_power_menu(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.power_menu_open = true;
            rt.state.power_confirm = None;
            rt.state.peek_open = false;
            rt.state.peek_expanded = false;
        }
        self.wake();
    }

    pub fn close_power_menu(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.power_menu_open = false;
            rt.state.power_confirm = None;
        }
        self.wake();
    }

    pub fn on_peek_open(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            if !rt.state.has_main_activity() {
                rt.state.peek_open = true;
                rt.state.hovered = true;
            }
        }
        self.wake();
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.runtime.borrow_mut().state.theme_accent_rgb = Some((
            rgb[0] as f64 / 255.0,
            rgb[1] as f64 / 255.0,
            rgb[2] as f64 / 255.0,
        ));
        self.area.queue_draw();
    }

    pub fn set_ambient_battery(&self, percent: u8, plugged: bool) {
        self.runtime
            .borrow_mut()
            .state
            .set_ambient_battery(percent, plugged);
        if self.window.is_visible() {
            self.area.queue_draw();
        }
    }

    pub fn set_ambient_audio(&self, percent: u8, muted: bool) {
        self.runtime
            .borrow_mut()
            .state
            .set_ambient_audio(percent, muted);
    }

    pub fn set_ambient_brightness(&self, percent: u8) {
        self.runtime
            .borrow_mut()
            .state
            .set_ambient_brightness(percent);
    }

    pub fn on_workspace_switch(&self, id: i32, name: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.on_workspace_switch(id, name, now);
        }
        self.wake();
    }

    pub fn on_osd(&self, ev: OsdEvent) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.on_osd(ev, now);
        }
        self.wake();
    }

    pub fn on_notification(
        &self,
        app_name: String,
        app_icon: String,
        summary: String,
        body: String,
    ) {
        self.on_notification_with_path(app_name, app_icon, summary, body, None);
    }

    pub fn on_notification_with_path(
        &self,
        app_name: String,
        app_icon: String,
        summary: String,
        body: String,
        action_path: Option<String>,
    ) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let resolved = rt.accent_cache.resolve(&app_name, &app_icon);
            rt.state.push_notification_with_path(
                app_name,
                app_icon,
                summary,
                body,
                action_path,
                resolved.accent_rgb,
                now,
            );
            if let Some(n) = rt.state.notifications.first() {
                let seq = n.seq;
                rt.notif_icons.insert(seq, resolved.pixbuf);
            }
        }
        self.wake();
    }

    pub fn on_charging(&self, percent: u8, plugged: bool) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let should_shake = rt.state.on_charging(percent, plugged, now);
            if should_shake {
                rt.physics.trigger_charge_shake();
            }
        }
        self.wake();
    }

    pub fn on_media(&self, title: String, artist: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.set_media_simple(title, artist, now);
        }
        self.wake();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn on_media_snapshot(
        &self,
        title: String,
        artist: String,
        art_path: Option<String>,
        duration_ms: u64,
        position_ms: u64,
        playing: bool,
    ) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.update_media_full(
                title,
                artist,
                art_path,
                duration_ms,
                position_ms,
                playing,
                now,
            );
        }
        self.wake();
    }

    pub fn on_media_cleared(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.clear_media();
        }
        self.wake();
    }

    pub fn on_media_lyrics(&self, title: &str, artist: &str, lyrics: Option<SyncedLyrics>) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.set_media_lyrics(title, artist, lyrics);
        }
        self.wake();
    }

    pub fn on_viz_bars(&self, bars: [f64; VIZ_BANDS]) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.set_viz_bars(bars);
        }
        if self.window.is_visible() {
            self.ensure_ticking();
        }
    }

    pub fn clear(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.clear_all();
        }
        self.wake();
    }

    pub fn is_active(&self) -> bool {
        self.runtime.borrow().state.is_active()
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        let mut rt = self.runtime.borrow_mut();
        rt.anim_mode = cfg.animation_mode;
        rt.notch_cfg = cfg.notch.clone();
        rt.state.clock_style = ClockStyle::from_str_id(&cfg.notch.clock_style);
        drop(rt);
        self.area.queue_draw();
    }

    fn wake(&self) {
        if !self.window.is_visible() {
            self.window.present();
        }
        self.area.queue_draw();
        self.ensure_ticking();
    }

    fn schedule_collected_expiry(&self) {
        let delay_ms = {
            let rt = self.runtime.borrow();
            let now_ms = rt.now_ms();
            rt.state
                .next_collected_expiry_ms()
                .map(|exp| exp.saturating_sub(now_ms).max(50))
        };
        let token = self.collect_timer_gen.get().wrapping_add(1);
        self.collect_timer_gen.set(token);
        let Some(delay_ms) = delay_ms else {
            return;
        };
        let gen_ref = self.collect_timer_gen.clone();
        let this = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(delay_ms), move || {
            if gen_ref.get() == token {
                this.wake();
            }
        });
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let runtime = self.runtime.clone();
        let ticking = self.ticking.clone();
        let window = self.window.clone();
        let this = self.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let (visible, keep_ticking, region_rects) = {
                let mut rt = runtime.borrow_mut();
                let now_us = frame_clock.frame_time();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let now_ms = rt.now_ms();
                rt.state.expire_at(now_ms);
                if !rt.notif_icons.is_empty() {
                    let active_seqs: Vec<u64> =
                        rt.state.notifications.iter().map(|n| n.seq).collect();
                    rt.notif_icons.retain(|seq, _| active_seqs.contains(seq));
                }
                let anim = rt.anim_mode;
                let state_copy = rt.state.clone();
                let frame = rt.physics.step(&state_copy, now_ms, dt, anim);

                // Compute exact tight input region rects (notch + visible notification cards).
                let cx = SURFACE_WIDTH as f64 * 0.5;
                let mut raw_rects: Vec<(i32, i32, i32, i32)> = Vec::new();
                if frame.notch_h >= 2.0 {
                    let nx = (cx - frame.notch_w * 0.5 - 14.0).floor().max(0.0) as i32;
                    let nw = (frame.notch_w + 28.0).ceil() as i32;
                    let nh = (frame.notch_h + 6.0).ceil() as i32;
                    raw_rects.push((nx, 0, nw, nh));
                }
                for item in &frame.notif_items {
                    if item.w >= 8.0 && item.h >= 8.0 && item.surface_alpha > 0.05 {
                        let ix = (cx - item.w * 0.5).floor().max(0.0) as i32;
                        let iy = item.y.floor().max(0.0) as i32;
                        raw_rects.push((ix, iy, item.w.ceil() as i32, item.h.ceil() as i32));
                    }
                }
                let input_changed = rt.last_input_rects != raw_rects;
                if input_changed {
                    rt.last_input_rects = raw_rects.clone();
                }
                rt.last_frame = frame;
                (
                    rt.last_frame.visible,
                    rt.last_frame.keep_ticking,
                    input_changed.then_some(raw_rects),
                )
            };

            if let Some(raw_rects) = region_rects
                && let Some(surface) = window.surface()
            {
                let region = cairo::Region::create();
                for (rx, ry, rw, rh) in raw_rects {
                    let _ = region.union_rectangle(&cairo::RectangleInt::new(rx, ry, rw, rh));
                }
                surface.set_input_region(&region);
            }

            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                runtime.borrow_mut().last_tick_us = None;
                ticking.set(false);
                if !visible {
                    let win = window.clone();
                    glib::idle_add_local_once(move || {
                        win.set_visible(false);
                    });
                } else {
                    this.schedule_collected_expiry();
                }
                glib::ControlFlow::Break
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_notch_and_stack(
    cr: &cairo::Context,
    view_w: f64,
    _view_h: f64,
    now_ms: u64,
    state: &IslandState,
    frame: &IslandRenderFrame,
    pointer_xy: Option<(f64, f64)>,
    sys_res: Option<SysResourceSnapshot>,
    notif_icons: &std::collections::HashMap<u64, Option<Pixbuf>>,
    cache: &mut IconAccentCache,
    hits: &mut HitRegions,
) {
    if !frame.visible || frame.notch_alpha <= 0.01 {
        return;
    }

    let cx = view_w * 0.5;
    let notch_w = frame.notch_w;
    let notch_h = frame.notch_h;
    let notch_x = (cx - notch_w * 0.5 + frame.shake_x).round();

    // 1. Dead-centered bottom-middle viscous droplet neck separating from & returning to the notch.
    for item in &frame.notif_items {
        let Some(notif) = state.notifications.iter().find(|n| n.seq == item.seq) else {
            continue;
        };
        if item.w < 5.0 || item.h < 5.0 || item.surface_alpha <= 0.02 {
            continue;
        }
        let is_droplet_near_notch = item.dot_fill > 0.35
            || matches!(
                item.phase,
                NotificationPhase::TearingOff | NotificationPhase::AbsorbingIntoNotch
            );
        if is_droplet_near_notch && notch_h >= 4.0 {
            let dot_cy = item.y + item.h * 0.5;
            let dist = (dot_cy - notch_h).max(0.0);
            if dist < 46.0 {
                draw_vertical_metaball(
                    cr,
                    cx,
                    (notch_h - 3.0).max(0.0),
                    dot_cy,
                    item.w * 0.48,
                    notif.accent_rgb,
                    item.surface_alpha * frame.notch_alpha,
                );
            }
        }
    }

    // 2. Top-bezel welded AMOLED black notch at y = 0.
    if notch_h >= 2.0 {
        hits.notch = Some(RectF {
            x: notch_x - 10.0,
            y: 0.0,
            w: notch_w + 20.0,
            h: notch_h,
        });

        cr.save().ok();
        notch_path(cr, notch_x, notch_w, notch_h);
        cr.set_source_rgba(0.0, 0.0, 0.0, frame.notch_alpha);
        let _ = cr.fill();

        notch_path(cr, notch_x, notch_w, notch_h);
        cr.clip();

        let dots_reserved_w = if !state.collected_notifications.is_empty() {
            14.0 + state.collected_notifications.len() as f64 * 14.0
        } else {
            0.0
        };
        let content_alpha = ((notch_h - 14.0) / 22.0).clamp(0.0, 1.0) * frame.notch_alpha;
        let slots = state.active_slot_count();

        if state.power_menu_open {
            draw_power_menu_content(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                state,
                content_alpha,
                pointer_xy,
                hits,
            );
        } else if slots >= 2 {
            draw_integrated_notch_slots(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                now_ms,
                state,
                frame,
                dots_reserved_w,
                content_alpha,
                pointer_xy,
                cache,
                hits,
            );
        } else if let Some(ref rec) = state.recording {
            draw_recording_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                rec.kind,
                rec.elapsed_secs,
                rec.level,
                content_alpha,
                pointer_xy,
                hits,
            );
        } else if let Some(ref media) = state.persistent_media {
            draw_media_content(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                now_ms,
                media,
                frame,
                dots_reserved_w,
                pointer_xy,
                cache,
                hits,
            );
        } else if let Some(ref charging) = state.charging {
            draw_charging_content(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                charging.percent,
                &charging.message,
                frame,
            );
        } else if let Some(ref osd) = state.osd {
            draw_osd_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                osd.kind,
                osd.percent,
                osd.muted,
                &osd.label,
                frame.osd_fill,
                content_alpha,
            );
        } else if let Some(ref ws) = state.workspace {
            draw_workspace_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                ws.id,
                &ws.name,
                state.is_expanded_detail(),
                content_alpha,
            );
        } else if state.peek_open {
            draw_peek_hub_notch(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                state,
                frame.peek_expand,
                dots_reserved_w,
                content_alpha,
                pointer_xy,
                sys_res,
                hits,
            );
        } else if !state.collected_notifications.is_empty() {
            draw_collected_idle_notch(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                state,
                frame.notch_alpha,
                hits,
            );
        }

        // Draw collected unread notification dots neatly on the right side of the notch.
        let standalone_charging = slots == 1 && state.charging.is_some();
        if !state.collected_notifications.is_empty() && !standalone_charging {
            let dots_cy = if (state.persistent_media.is_some() && frame.media_expand > 0.35)
                || (state.peek_open && frame.peek_expand > 0.35)
            {
                24.0
            } else {
                notch_h * 0.5
            };
            draw_collected_dots_right(
                cr,
                notch_x + notch_w - 14.0,
                dots_cy,
                &state.collected_notifications,
                state.hovered_dot_seq,
                frame.notch_alpha,
                hits,
            );
        }

        cr.restore().ok();
    }

    // 3. Dead-centered FIFO notification cards below the notch.
    for item in &frame.notif_items {
        let Some(notif) = state.notifications.iter().find(|n| n.seq == item.seq) else {
            continue;
        };
        if item.w < 5.0 || item.h < 5.0 || item.surface_alpha <= 0.02 {
            continue;
        }

        let card_x = (cx - item.w * 0.5).round();
        let card_y = item.y.round();
        let (ar, ag, ab) = notif.accent_rgb;

        if item.w > 90.0 {
            hits.notif_cards.push((
                notif.seq,
                RectF {
                    x: card_x,
                    y: card_y,
                    w: item.w,
                    h: item.h,
                },
            ));
        }

        cr.save().ok();
        rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
        let bg_r = ar * item.dot_fill;
        let bg_g = ag * item.dot_fill;
        let bg_b = ab * item.dot_fill;
        cr.set_source_rgba(bg_r, bg_g, bg_b, item.surface_alpha);
        let _ = cr.fill();

        if item.content_alpha > 0.03 && item.w > 130.0 && item.h > 40.0 {
            rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
            cr.clip();

            let card_cx = card_x + item.w * 0.5;
            let card_cy = card_y + item.h * 0.5;
            cr.translate(card_cx, card_cy);
            cr.scale(item.content_scale, item.content_scale);
            cr.translate(-card_cx, -card_cy);

            let icon_pb = notif_icons.get(&notif.seq).and_then(|o| o.as_ref());
            draw_notification_content(
                cr,
                card_x,
                card_y,
                item.w,
                item.h,
                &notif.app_name,
                &notif.summary,
                &notif.body,
                notif.accent_rgb,
                icon_pb,
                item.content_alpha * item.surface_alpha,
            );
        }
        cr.restore().ok();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_collected_idle_notch(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    state: &IslandState,
    alpha: f64,
    hits: &mut HitRegions,
) {
    let count = state.collected_notifications.len();
    if state.is_expanded_detail() && w > 170.0 {
        let preview = state
            .hovered_dot_seq
            .and_then(|seq| state.collected_notifications.iter().find(|c| c.seq == seq))
            .map(|c| format!("{} · {}", c.app_name, c.summary))
            .unwrap_or_else(|| {
                if count == 1 {
                    "1 unread · click dot".into()
                } else {
                    format!("{count} unread · click dot")
                }
            });

        // Subtle clear button on far left when hovered.
        let btn_x = x + 12.0;
        let btn_y = y + (h - 20.0) * 0.5;
        let btn_rect = RectF {
            x: btn_x,
            y: btn_y,
            w: 20.0,
            h: 20.0,
        };
        hits.clear_collected_btn = Some(btn_rect);
        pill_path(cr, btn_x, btn_y, 20.0, 20.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * alpha);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "×",
            btn_x,
            btn_y + 1.0,
            20.0,
            "Inter Medium 11",
            pango::Alignment::Center,
            (0.82, 0.82, 0.86, alpha),
        );

        let dots_w = 16.0 + count as f64 * 14.0;
        draw_pango_text(
            cr,
            &preview,
            x + 38.0,
            y + (h - 15.0) * 0.5,
            (w - 46.0 - dots_w).max(20.0),
            "Inter Medium 9.5",
            pango::Alignment::Left,
            (0.92, 0.92, 0.95, alpha),
        );
    } else {
        // Minimal count label on left when compact.
        draw_pango_text(
            cr,
            &count.to_string(),
            x + 14.0,
            y + (h - 14.0) * 0.5,
            24.0,
            "Inter SemiBold 9",
            pango::Alignment::Left,
            (0.76, 0.76, 0.80, alpha),
        );
    }
}

fn draw_collected_dots_right(
    cr: &cairo::Context,
    right_anchor_x: f64,
    cy: f64,
    dots: &[CollectedNotification],
    hovered_seq: Option<u64>,
    alpha: f64,
    hits: &mut HitRegions,
) {
    let spacing = 14.0;
    for (idx, dot) in dots.iter().enumerate() {
        let cx = right_anchor_x - idx as f64 * spacing;
        let is_hovered = hovered_seq == Some(dot.seq);
        let r = if is_hovered { 5.4 } else { 4.3 };

        hits.collected_dots.push((
            dot.seq,
            RectF {
                x: cx - 7.5,
                y: cy - 9.0,
                w: 15.0,
                h: 18.0,
            },
        ));

        if is_hovered {
            cr.arc(cx, cy, r + 2.2, 0.0, 2.0 * PI);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.25 * alpha);
            let _ = cr.fill();
        }
        cr.arc(cx, cy, r, 0.0, 2.0 * PI);
        cr.set_source_rgba(dot.accent_rgb.0, dot.accent_rgb.1, dot.accent_rgb.2, alpha);
        let _ = cr.fill();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_power_menu_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    state: &IslandState,
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 || h < 44.0 {
        return;
    }

    // Single-row sleek monochrome Rivet power bar:
    // [ Lock ] [ Sleep ] [ Restart ] [ Shut Down ]  (×)
    let pad_x = 14.0;
    let pad_top = 12.0;
    let pad_bot = 14.0;
    let close_sz = 26.0;
    let close_gap = 10.0;
    let gap = 8.0;

    let btn_y = y + pad_top;
    let btn_h = (h - pad_top - pad_bot).clamp(42.0, 60.0);
    let actions_w = (w - pad_x * 2.0 - close_sz - close_gap).max(160.0);
    let btn_w = ((actions_w - gap * 3.0) / 4.0).floor();

    let items: [(PowerAction, &str); 4] = [
        (PowerAction::Lock, "Lock"),
        (PowerAction::Suspend, "Sleep"),
        (PowerAction::Reboot, "Restart"),
        (PowerAction::PowerOff, "Shut Down"),
    ];

    for (idx, (action, label)) in items.iter().enumerate() {
        let bx = (x + pad_x + idx as f64 * (btn_w + gap)).round();
        let rect = RectF {
            x: bx,
            y: btn_y,
            w: btn_w,
            h: btn_h,
        };
        hits.power_btns.push((*action, rect));
        let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
        let armed = state.power_confirm == Some(*action);
        let is_shutdown = *action == PowerAction::PowerOff;

        rounded_rect_path(cr, bx, btn_y, btn_w, btn_h, 15.0);
        if armed && is_shutdown {
            // Matte crimson fill ONLY when armed for Shut Down
            cr.set_source_rgba(0.79, 0.20, 0.18, 0.96 * alpha);
        } else if armed {
            // Solid crisp off-white fill when armed for Restart
            cr.set_source_rgba(0.95, 0.95, 0.97, 0.96 * alpha);
        } else if hov {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * alpha);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.06 * alpha);
        }
        let _ = cr.fill();

        let (fg_r, fg_g, fg_b, fg_a) = if armed && !is_shutdown {
            (0.04, 0.04, 0.05, alpha)
        } else if armed || hov {
            (0.98, 0.98, 1.0, alpha)
        } else {
            (0.88, 0.89, 0.92, 0.90 * alpha)
        };

        let icx = bx + btn_w * 0.5;
        let icy = btn_y + btn_h * 0.36;
        draw_power_option_icon(cr, *action, icx, icy, (fg_r, fg_g, fg_b, fg_a));

        let text = if armed { "Confirm" } else { *label };
        draw_pango_text(
            cr,
            text,
            bx + 2.0,
            btn_y + btn_h - 19.5,
            btn_w - 4.0,
            if armed {
                "Inter SemiBold 8.2"
            } else {
                "Inter Medium 8.2"
            },
            pango::Alignment::Center,
            (fg_r, fg_g, fg_b, if armed || hov { fg_a } else { 0.72 * alpha }),
        );
    }

    // Minimalist circular dismiss button aligned vertically with the power pills
    let close_r = RectF {
        x: (x + w - pad_x - close_sz).round(),
        y: (btn_y + (btn_h - close_sz) * 0.5).round(),
        w: close_sz,
        h: close_sz,
    };
    hits.power_close_btn = Some(close_r);
    let close_hov = pointer_xy.is_some_and(|(mx, my)| close_r.contains(mx, my));
    rounded_rect_path(
        cr,
        close_r.x,
        close_r.y,
        close_r.w,
        close_r.h,
        close_sz * 0.5,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, (if close_hov { 0.16 } else { 0.06 }) * alpha);
    let _ = cr.fill();
    draw_pango_text(
        cr,
        "×",
        close_r.x,
        close_r.y + 3.0,
        close_r.w,
        "Inter Medium 11",
        pango::Alignment::Center,
        (0.86, 0.87, 0.90, (if close_hov { 1.0 } else { 0.75 }) * alpha),
    );
}

fn draw_power_option_icon(
    cr: &cairo::Context,
    action: PowerAction,
    cx: f64,
    cy: f64,
    rgba: (f64, f64, f64, f64),
) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    match action {
        PowerAction::Lock => {
            rounded_rect_path(cr, cx - 5.5, cy - 1.5, 11.0, 8.5, 2.5);
            let _ = cr.stroke();
            cr.new_sub_path();
            cr.arc(cx, cy - 2.0, 3.6, PI, 0.0);
            let _ = cr.stroke();
        }
        PowerAction::Suspend => {
            // Crescent moon
            cr.new_sub_path();
            cr.arc(cx, cy, 6.2, 0.45, 5.2);
            let _ = cr.stroke();
            cr.new_sub_path();
            cr.arc(cx + 2.5, cy - 1.5, 4.4, 0.8, 4.8);
            let _ = cr.stroke();
        }
        PowerAction::Reboot => {
            cr.new_sub_path();
            cr.arc(cx, cy, 6.0, -0.5, 4.4);
            let _ = cr.stroke();
            cr.move_to(cx + 2.5, cy - 6.8);
            cr.line_to(cx + 5.8, cy - 4.2);
            cr.line_to(cx + 2.2, cy - 2.6);
            let _ = cr.stroke();
        }
        PowerAction::PowerOff => {
            cr.new_sub_path();
            cr.arc(cx, cy + 0.5, 6.0, -1.05, 4.18);
            let _ = cr.stroke();
            cr.move_to(cx, cy - 7.0);
            cr.line_to(cx, cy - 0.5);
            let _ = cr.stroke();
        }
    }
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_integrated_notch_slots(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    state: &IslandState,
    frame: &IslandRenderFrame,
    dots_reserved_w: f64,
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    cache: &mut IconAccentCache,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 {
        return;
    }
    let avail_w = (w - dots_reserved_w).max(60.0);
    let expanded_media = state.persistent_media.is_some() && frame.media_expand > 0.35;
    let row_h = if expanded_media { 56.0 } else { h };

    // Calculate proportional slot widths so every active slot fits cleanly inside `avail_w`.
    let want_ws = if state.workspace.is_some() { 46.0 } else { 0.0 };
    let want_charge = if state.charging.is_some() { 108.0 } else { 0.0 };
    let want_osd = state
        .osd
        .as_ref()
        .map(|o| integrated_osd_width(o.kind))
        .unwrap_or(0.0);
    let want_rec = if state.recording.is_some() {
        148.0
    } else {
        0.0
    };
    let want_media = if state.persistent_media.is_some() {
        (avail_w - want_ws - want_charge - want_osd - want_rec).max(160.0)
    } else {
        0.0
    };
    let want_sum = (want_ws + want_media + want_charge + want_osd + want_rec).max(1.0);
    let scale = (avail_w / want_sum).min(1.0);

    let ws_w = want_ws * scale;
    let media_w = want_media * scale;
    let charge_w = want_charge * scale;
    let osd_w = want_osd * scale;
    let rec_w = want_rec * scale;

    let mut cur_x = x;
    let mut drew_any = false;

    if let Some(ref rec) = state.recording {
        draw_recording_content(
            cr,
            cur_x,
            y,
            rec_w,
            row_h,
            rec.kind,
            rec.elapsed_secs,
            rec.level,
            alpha,
            pointer_xy,
            hits,
        );
        cur_x += rec_w;
        drew_any = true;
    }

    if let Some(ref ws) = state.workspace {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        let a = alpha * frame.ws_presence.max(0.15);
        draw_compact_workspace_slot(cr, cur_x, y, ws_w, row_h, ws.id, &ws.name, a);
        cur_x += ws_w;
        drew_any = true;
    }

    if let Some(ref media) = state.persistent_media {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        draw_media_header_row(
            cr,
            cur_x,
            y,
            media_w,
            row_h,
            media,
            frame,
            0.0,
            cache,
        );
        cur_x += media_w;
        drew_any = true;
    }

    if let Some(ref charging) = state.charging {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        let a = alpha * frame.charge_presence.max(0.15);
        draw_compact_charging_slot(
            cr,
            cur_x,
            y,
            charge_w,
            row_h,
            charging.percent,
            frame.charge_fill,
            a,
        );
        cur_x += charge_w;
        drew_any = true;
    }

    if let Some(ref osd) = state.osd {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        let a = alpha * frame.osd_presence.max(0.15);
        draw_osd_content(
            cr,
            cur_x,
            y,
            osd_w,
            row_h,
            osd.kind,
            osd.percent,
            osd.muted,
            &osd.label,
            frame.osd_fill,
            a,
        );
    }

    // If media is hover-expanded while integrated with other slots, show lyrics + controls below.
    if let Some(ref media) = state.persistent_media
        && frame.media_expand > 0.35
    {
        draw_media_expanded_drawer(
            cr,
            x,
            y + row_h,
            w,
            h,
            now_ms,
            media,
            frame.media_expand,
            frame.notch_alpha,
            pointer_xy,
            hits,
        );
    }
}

fn draw_slot_divider(cr: &cairo::Context, x: f64, y: f64, h: f64, alpha: f64) {
    let pad = (h * 0.24).clamp(6.0, 12.0).round();
    let px = x.round() + 0.5;
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * alpha);
    cr.set_line_width(1.0);
    cr.move_to(px, y.round() + pad);
    cr.line_to(px, (y + h).round() - pad);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_workspace_slot(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    id: i32,
    name: &str,
    alpha: f64,
) {
    let badge = (h - 20.0).clamp(20.0, 26.0);
    let bx = x + (w - badge) * 0.5;
    let by = y + (h - badge) * 0.5;
    pill_path(cr, bx, by, badge, badge);
    cr.set_source_rgba(0.95, 0.95, 0.97, alpha);
    let _ = cr.fill();

    let badge_text = if id > 0 {
        id.to_string()
    } else {
        name.chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "·".into())
    };
    draw_pango_label_centered_y(
        cr,
        &badge_text,
        bx,
        by + badge * 0.5,
        badge,
        "Inter Bold 9",
        pango::Alignment::Center,
        (0.0, 0.0, 0.0, alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_compact_charging_slot(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    percent: u8,
    charge_fill: f64,
    alpha: f64,
) {
    let (r, g, b) = battery_color_tier(percent).rgb();
    let cy = y + h * 0.5;
    let pill_w = (w - 16.0).max(52.0);
    let pill_h = 24.0;
    let px = x + (w - pill_w) * 0.5;
    let py = cy - pill_h * 0.5;

    // Subtle tinted battery capsule with live fill bar + gentle color rim glow.
    cr.save().ok();
    pill_path(cr, px, py, pill_w, pill_h);
    cr.set_source_rgba(r, g, b, 0.18 * alpha);
    let _ = cr.fill();
    pill_path(cr, px, py, pill_w, pill_h);
    cr.clip();
    let fill_w = pill_w * charge_fill.clamp(0.0, 1.0);
    cr.rectangle(px, py, fill_w, pill_h);
    cr.set_source_rgba(r, g, b, 0.36 * alpha);
    let _ = cr.fill();
    cr.restore().ok();

    pill_path(cr, px, py, pill_w, pill_h);
    cr.set_source_rgba(r, g, b, 0.32 * alpha);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    draw_pango_label_centered_y(
        cr,
        &format!("{percent}%"),
        px + 6.0,
        cy,
        (pill_w - 12.0).max(24.0),
        "Inter SemiBold 8.5",
        pango::Alignment::Center,
        (0.98, 0.98, 0.99, alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_media_header_row(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    media: &MediaSummary,
    frame: &IslandRenderFrame,
    dots_reserved_w: f64,
    cache: &mut IconAccentCache,
) {
    let expand = frame.media_expand;
    let alpha = frame.notch_alpha;
    let art_pb = media.art_path.as_deref().and_then(|p| cache.load_art(p));

    let art_size = (30.0 + 10.0 * expand).min(h - 14.0).max(22.0);
    let art_x = x + 12.0;
    let art_y = y + (h - art_size) * 0.5;
    draw_rounded_pixbuf_or_placeholder(
        cr,
        art_pb.as_ref(),
        art_x,
        art_y,
        art_size,
        art_size,
        8.0,
        (0.16, 0.16, 0.20),
        alpha,
    );

    let text_x = art_x + art_size + 10.0;
    let viz_w = 30.0;
    let text_w = (w - (text_x - x) - viz_w - dots_reserved_w - 16.0).max(36.0);
    draw_pango_text(
        cr,
        &media.title,
        text_x,
        art_y + 1.0,
        text_w,
        "Inter SemiBold 9.5",
        pango::Alignment::Left,
        (0.97, 0.97, 0.99, alpha),
    );
    draw_pango_text(
        cr,
        &media.artist,
        text_x,
        art_y + 16.0,
        text_w,
        "Inter Regular 8.5",
        pango::Alignment::Left,
        (0.60, 0.60, 0.66, alpha),
    );

    let viz_right = x + w - 12.0 - dots_reserved_w;
    let viz_x = viz_right - 26.0;
    let viz_cy = art_y + art_size * 0.5;
    draw_real_visualizer(cr, viz_x, viz_cy, &frame.viz_bars, media.playing, alpha);
}

#[allow(clippy::too_many_arguments)]
fn draw_media_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    media: &MediaSummary,
    frame: &IslandRenderFrame,
    dots_reserved_w: f64,
    pointer_xy: Option<(f64, f64)>,
    cache: &mut IconAccentCache,
    hits: &mut HitRegions,
) {
    let expand = frame.media_expand;
    let alpha = frame.notch_alpha;
    let art_pb = media.art_path.as_deref().and_then(|p| cache.load_art(p));

    // Smoothly interpolate artwork size & position from compact (30x30) to expanded (44x44).
    let art_size = 30.0 + 14.0 * expand;
    let art_x = x + 12.0 + 4.0 * expand;
    let art_y = y + (46.0 - 30.0) * 0.5 * (1.0 - expand) + 12.0 * expand;
    draw_rounded_pixbuf_or_placeholder(
        cr,
        art_pb.as_ref(),
        art_x,
        art_y,
        art_size,
        art_size,
        8.0 + 2.0 * expand,
        (0.16, 0.16, 0.20),
        alpha,
    );

    // Track title + artist beside artwork.
    let text_x = art_x + art_size + 11.0;
    let viz_w = 34.0;
    let text_w = (w - (text_x - x) - viz_w - dots_reserved_w - 18.0).max(40.0);
    let title_y = art_y + 1.0 + 3.0 * expand;
    let artist_y = art_y + 16.0 + 6.0 * expand;

    draw_pango_text(
        cr,
        &media.title,
        text_x,
        title_y,
        text_w,
        if expand > 0.5 {
            "Inter SemiBold 10.5"
        } else {
            "Inter SemiBold 9.5"
        },
        pango::Alignment::Left,
        (0.97, 0.97, 0.99, alpha),
    );
    draw_pango_text(
        cr,
        &media.artist,
        text_x,
        artist_y,
        text_w,
        if expand > 0.5 {
            "Inter Regular 9"
        } else {
            "Inter Regular 8.5"
        },
        pango::Alignment::Left,
        (0.60, 0.60, 0.66, alpha),
    );

    // Real 5-band audio-reactive visualizer on right (left of any collected dots).
    let viz_right = x + w - 14.0 - dots_reserved_w;
    let viz_x = viz_right - 26.0;
    let viz_cy = art_y + art_size * 0.5;
    draw_real_visualizer(cr, viz_x, viz_cy, &frame.viz_bars, media.playing, alpha);

    // Expanded detail drawer: ONLY visible while hovering (fades out cleanly as pill shrinks).
    if expand > 0.35 {
        draw_media_expanded_drawer(
            cr,
            x,
            art_y + art_size + 8.0,
            w,
            h,
            now_ms,
            media,
            expand,
            alpha,
            pointer_xy,
            hits,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_media_expanded_drawer(
    cr: &cairo::Context,
    x: f64,
    start_y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    media: &MediaSummary,
    expand: f64,
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    let detail_alpha = ((expand - 0.35) / 0.65).clamp(0.0, 1.0) * alpha;
    let inner_x = x + 16.0;
    let inner_w = (w - 32.0).max(80.0);
    let pos_ms = media.estimated_position_ms(now_ms);

    let mut cursor_y = start_y;
    if let Some(ref lyrics) = media.lyrics
        && let Some(win) = lyrics.window_at(pos_ms)
    {
        let lyrics_h = 46.0;
        let lift = (1.0 - (win.line_progress * 6.0).min(1.0)) * 3.5;

        if let Some(prev) = win.prev {
            draw_pango_text(
                cr,
                prev,
                inner_x,
                cursor_y - 1.0,
                inner_w,
                "Inter Regular 8",
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.34 * detail_alpha),
            );
        }
        if let Some(curr) = win.current {
            draw_pango_text(
                cr,
                curr,
                inner_x,
                cursor_y + 13.0 + lift,
                inner_w,
                "Inter SemiBold 9.5",
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.98 * detail_alpha),
            );
        }
        if let Some(next) = win.next {
            draw_pango_text(
                cr,
                next,
                inner_x,
                cursor_y + 30.0,
                inner_w,
                "Inter Regular 8",
                pango::Alignment::Center,
                (1.0, 1.0, 1.0, 0.36 * detail_alpha),
            );
        }
        cursor_y += lyrics_h + 4.0;
    } else {
        cursor_y += 6.0;
    }

    let time_w = 46.0;
    let bar_x = inner_x + time_w + 8.0;
    let bar_w = (inner_w - time_w * 2.0 - 16.0).max(40.0);
    let bar_cy = cursor_y + 9.0;

    let bar_hit = RectF {
        x: bar_x,
        y: bar_cy - 11.0,
        w: bar_w,
        h: 22.0,
    };
    hits.media_progress = Some(bar_hit);
    let bar_hovered = pointer_xy.is_some_and(|(px, py)| bar_hit.contains(px, py));
    let bar_h = if bar_hovered { 5.5 } else { 4.0 };

    draw_pango_label_centered_y(
        cr,
        &format_time_mm_ss(pos_ms),
        inner_x,
        bar_cy,
        time_w,
        "Inter Medium 8.5",
        pango::Alignment::Left,
        (0.72, 0.72, 0.78, detail_alpha),
    );
    draw_pango_label_centered_y(
        cr,
        &format_time_mm_ss(media.duration_ms),
        inner_x + inner_w - time_w,
        bar_cy,
        time_w,
        "Inter Medium 8.5",
        pango::Alignment::Right,
        (0.72, 0.72, 0.78, detail_alpha),
    );

    pill_path(cr, bar_x, bar_cy - bar_h * 0.5, bar_w, bar_h);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 * detail_alpha);
    let _ = cr.fill();

    let ratio = media.progress_ratio(now_ms);
    let fill_w = (bar_w * ratio).max(bar_h);
    pill_path(cr, bar_x, bar_cy - bar_h * 0.5, fill_w, bar_h);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.94 * detail_alpha);
    let _ = cr.fill();

    let ctrl_cy = (h - 24.0).max(bar_cy + 24.0);
    let mid_x = x + w * 0.5;
    let btn_size = 32.0;

    let prev_rect = RectF {
        x: mid_x - 62.0 - btn_size * 0.5,
        y: ctrl_cy - btn_size * 0.5,
        w: btn_size,
        h: btn_size,
    };
    let play_rect = RectF {
        x: mid_x - 18.0,
        y: ctrl_cy - 18.0,
        w: 36.0,
        h: 36.0,
    };
    let next_rect = RectF {
        x: mid_x + 62.0 - btn_size * 0.5,
        y: ctrl_cy - btn_size * 0.5,
        w: btn_size,
        h: btn_size,
    };
    hits.media_prev = Some(prev_rect);
    hits.media_play_pause = Some(play_rect);
    hits.media_next = Some(next_rect);

    let prev_hov = pointer_xy.is_some_and(|(px, py)| prev_rect.contains(px, py));
    let play_hov = pointer_xy.is_some_and(|(px, py)| play_rect.contains(px, py));
    let next_hov = pointer_xy.is_some_and(|(px, py)| next_rect.contains(px, py));

    if prev_hov {
        pill_path(cr, prev_rect.x, prev_rect.y, prev_rect.w, prev_rect.h);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * detail_alpha);
        let _ = cr.fill();
    }
    draw_skip_icon(cr, mid_x - 62.0, ctrl_cy, false, detail_alpha);

    pill_path(cr, play_rect.x, play_rect.y, play_rect.w, play_rect.h);
    cr.set_source_rgba(
        1.0,
        1.0,
        1.0,
        (if play_hov { 0.22 } else { 0.14 }) * detail_alpha,
    );
    let _ = cr.fill();
    draw_play_pause_icon(cr, mid_x, ctrl_cy, media.playing, detail_alpha);

    if next_hov {
        pill_path(cr, next_rect.x, next_rect.y, next_rect.w, next_rect.h);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * detail_alpha);
        let _ = cr.fill();
    }
    draw_skip_icon(cr, mid_x + 62.0, ctrl_cy, true, detail_alpha);
}

fn draw_real_visualizer(
    cr: &cairo::Context,
    x: f64,
    cy: f64,
    bars: &[f64; VIZ_BANDS],
    playing: bool,
    alpha: f64,
) {
    let (vr, vg, vb, sens) = ACTIVE_NOTCH_CFG.with(|c| {
        let cfg = c.borrow();
        let (r, g, b) = parse_hex_rgb(&cfg.visualizer_color, (1.0, 1.0, 1.0));
        (r, g, b, cfg.visualizer_sensitivity.clamp(0.4, 2.5))
    });
    cr.set_source_rgba(vr, vg, vb, alpha);
    for (i, &level) in bars.iter().enumerate() {
        let min_h = 3.5;
        let max_h = 18.0;
        let h = if playing {
            min_h + (max_h - min_h) * (level * sens).clamp(0.0, 1.0)
        } else {
            min_h
        };
        pill_path(cr, x + i as f64 * 5.2, cy - h * 0.5, 2.8, h);
        let _ = cr.fill();
    }
}

fn draw_play_pause_icon(cr: &cairo::Context, cx: f64, cy: f64, playing: bool, alpha: f64) {
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    if playing {
        // Clean pause bars
        rounded_rect_path(cr, cx - 5.2, cy - 6.5, 3.4, 13.0, 1.2);
        let _ = cr.fill();
        rounded_rect_path(cr, cx + 1.8, cy - 6.5, 3.4, 13.0, 1.2);
        let _ = cr.fill();
    } else {
        // Crisp play triangle (optically centered +1px right)
        cr.new_path();
        cr.move_to(cx - 4.2, cy - 7.0);
        cr.line_to(cx + 6.8, cy);
        cr.line_to(cx - 4.2, cy + 7.0);
        cr.close_path();
        let _ = cr.fill();
    }
}

fn draw_skip_icon(cr: &cairo::Context, cx: f64, cy: f64, forward: bool, alpha: f64) {
    cr.set_source_rgba(0.94, 0.94, 0.97, alpha);
    let dir = if forward { 1.0 } else { -1.0 };
    cr.new_path();
    cr.move_to(cx - 5.5 * dir, cy - 5.5);
    cr.line_to(cx + 2.5 * dir, cy);
    cr.line_to(cx - 5.5 * dir, cy + 5.5);
    cr.close_path();
    let _ = cr.fill();

    let bar_x = if forward { cx + 3.2 } else { cx - 5.4 };
    rounded_rect_path(cr, bar_x, cy - 5.5, 2.2, 11.0, 1.0);
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn draw_workspace_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    id: i32,
    name: &str,
    expanded: bool,
    alpha: f64,
) {
    let badge = (h - 16.0).clamp(18.0, 30.0);
    let bx = x + 12.0;
    let by = y + (h - badge) * 0.5;
    pill_path(cr, bx, by, badge, badge);
    cr.set_source_rgba(0.95, 0.95, 0.97, alpha);
    let _ = cr.fill();

    let badge_text = if id > 0 {
        id.to_string()
    } else {
        name.chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "·".into())
    };
    draw_pango_text(
        cr,
        &badge_text,
        bx,
        by + (badge - 15.0) * 0.5,
        badge,
        "Inter Bold 9.5",
        pango::Alignment::Center,
        (0.0, 0.0, 0.0, alpha),
    );

    let title = if name == badge_text {
        format!("Workspace {name}")
    } else {
        name.to_string()
    };
    let text_x = bx + badge + 11.0;
    let text_w = (w - badge - 32.0).max(20.0);
    if expanded {
        draw_pango_text(
            cr,
            &title,
            text_x,
            y + 9.0,
            text_w,
            "Inter SemiBold 10",
            pango::Alignment::Left,
            (0.97, 0.97, 0.99, alpha),
        );
        draw_pango_text(
            cr,
            "Active workspace",
            text_x,
            y + 26.0,
            text_w,
            "Inter Regular 8",
            pango::Alignment::Left,
            (0.56, 0.56, 0.62, alpha),
        );
    } else {
        draw_pango_text(
            cr,
            &title,
            text_x,
            y + (h - 16.0) * 0.5,
            text_w,
            "Inter SemiBold 10",
            pango::Alignment::Left,
            (0.96, 0.96, 0.98, alpha),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_charging_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    percent: u8,
    message: &str,
    frame: &IslandRenderFrame,
) {
    let (r, g, b) = battery_color_tier(percent).rgb();
    let fill_x = x + w * frame.charge_fill;

    cr.set_source_rgba(r, g, b, frame.notch_alpha);
    cr.new_path();
    cr.move_to(x - 16.0, y);
    let steps = 20;
    for i in 0..=steps {
        let u = i as f64 / steps as f64;
        let py = y + u * h;
        let wave = if frame.charge_fill > 0.02 && frame.charge_fill < 0.99 {
            frame.wave_amp * (u * 2.0 * PI + frame.wave_phase).sin()
        } else {
            0.0
        };
        let px = (fill_x + wave).clamp(x - 16.0, x + w + 16.0);
        cr.line_to(px, py);
    }
    cr.line_to(x - 16.0, y + h);
    cr.close_path();
    let _ = cr.fill();

    // Subtle luminous glow along the liquid wave crest.
    if frame.charge_fill > 0.02 && frame.charge_fill < 0.99 {
        cr.new_path();
        for i in 0..=steps {
            let u = i as f64 / steps as f64;
            let py = y + u * h;
            let wave = frame.wave_amp * (u * 2.0 * PI + frame.wave_phase).sin();
            let px = (fill_x + wave).clamp(x - 16.0, x + w + 16.0);
            if i == 0 {
                cr.move_to(px, py);
            } else {
                cr.line_to(px, py);
            }
        }
        cr.set_source_rgba(r, g, b, 0.30 * frame.notch_alpha);
        cr.set_line_width(6.0);
        let _ = cr.stroke_preserve();
        cr.set_source_rgba(
            (r + 0.35).min(1.0),
            (g + 0.35).min(1.0),
            (b + 0.35).min(1.0),
            0.55 * frame.notch_alpha,
        );
        cr.set_line_width(1.8);
        let _ = cr.stroke();
    }

    let pill_w = (w * 0.62).min(216.0);
    let pill_h = 28.0;
    let px = x + (w - pill_w) * 0.5;
    let py = y + (h - pill_h) * 0.5;
    pill_path(cr, px, py, pill_w, pill_h);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.66 * frame.notch_alpha);
    let _ = cr.fill();

    draw_pango_label_centered_y(
        cr,
        message,
        px + 10.0,
        py + pill_h * 0.5,
        (pill_w - 20.0).max(20.0),
        "Inter SemiBold 9.5",
        pango::Alignment::Center,
        (0.98, 0.98, 0.99, frame.notch_alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_notification_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    app_name: &str,
    summary: &str,
    body: &str,
    accent_rgb: (f64, f64, f64),
    icon_pixbuf: Option<&Pixbuf>,
    alpha: f64,
) {
    // Subtle vertical app-accent bar on the far left for instant visual identity.
    pill_path(cr, x + 5.0, y + 12.0, 2.8, (h - 24.0).max(12.0));
    cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0.85 * alpha);
    let _ = cr.fill();

    // Real app icon rendered cleanly in a rounded squircle on the left.
    let icon_size = 38.0;
    let ix = x + 14.0;
    let iy = y + (h - icon_size) * 0.5;
    if let Some(pb) = icon_pixbuf {
        draw_rounded_pixbuf_or_placeholder(
            cr,
            Some(pb),
            ix,
            iy,
            icon_size,
            icon_size,
            10.0,
            accent_rgb,
            alpha,
        );
    } else {
        rounded_rect_path(cr, ix, iy, icon_size, icon_size, 10.0);
        cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0.92 * alpha);
        let _ = cr.fill();
        let initial = app_name
            .trim()
            .chars()
            .next()
            .unwrap_or('•')
            .to_ascii_uppercase()
            .to_string();
        draw_pango_text(
            cr,
            &initial,
            ix,
            iy + 8.5,
            icon_size,
            "Inter Bold 12",
            pango::Alignment::Center,
            (0.0, 0.0, 0.0, alpha),
        );
    }

    let text_x = ix + icon_size + 12.0;
    let max_w = (w - (text_x - x) - 16.0).max(20.0);
    let clean_app = app_name.trim();
    let has_app = !clean_app.is_empty() && !clean_app.eq_ignore_ascii_case(summary.trim());

    if body.trim().is_empty() {
        if has_app {
            draw_pango_text(
                cr,
                clean_app,
                text_x,
                y + 13.0,
                max_w - 34.0,
                "Inter SemiBold 7.8",
                pango::Alignment::Left,
                (
                    (accent_rgb.0 * 0.7 + 0.3).min(1.0),
                    (accent_rgb.1 * 0.7 + 0.3).min(1.0),
                    (accent_rgb.2 * 0.7 + 0.3).min(1.0),
                    0.92 * alpha,
                ),
            );
            draw_pango_text(
                cr,
                "now",
                text_x + max_w - 32.0,
                y + 13.0,
                32.0,
                "Inter Medium 7.5",
                pango::Alignment::Right,
                (0.50, 0.50, 0.56, alpha),
            );
            draw_pango_text(
                cr,
                summary,
                text_x,
                y + 29.0,
                max_w,
                "Inter SemiBold 9.8",
                pango::Alignment::Left,
                (0.97, 0.97, 0.99, alpha),
            );
        } else {
            draw_pango_label_centered_y(
                cr,
                summary,
                text_x,
                y + h * 0.5,
                max_w,
                "Inter SemiBold 10",
                pango::Alignment::Left,
                (0.97, 0.97, 0.99, alpha),
            );
        }
    } else if has_app {
        draw_pango_text(
            cr,
            clean_app,
            text_x,
            y + 8.0,
            max_w - 34.0,
            "Inter SemiBold 7.5",
            pango::Alignment::Left,
            (
                (accent_rgb.0 * 0.7 + 0.3).min(1.0),
                (accent_rgb.1 * 0.7 + 0.3).min(1.0),
                (accent_rgb.2 * 0.7 + 0.3).min(1.0),
                0.92 * alpha,
            ),
        );
        draw_pango_text(
            cr,
            "now",
            text_x + max_w - 32.0,
            y + 8.0,
            32.0,
            "Inter Medium 7.3",
            pango::Alignment::Right,
            (0.50, 0.50, 0.56, alpha),
        );
        draw_pango_text(
            cr,
            summary,
            text_x,
            y + 21.5,
            max_w,
            "Inter SemiBold 9.5",
            pango::Alignment::Left,
            (0.97, 0.97, 0.99, alpha),
        );
        draw_pango_text(
            cr,
            body,
            text_x,
            y + 39.5,
            max_w,
            "Inter Regular 8.6",
            pango::Alignment::Left,
            (0.68, 0.68, 0.74, alpha),
        );
    } else {
        draw_pango_text(
            cr,
            summary,
            text_x,
            y + 13.0,
            max_w,
            "Inter SemiBold 9.8",
            pango::Alignment::Left,
            (0.97, 0.97, 0.99, alpha),
        );
        draw_pango_text(
            cr,
            body,
            text_x,
            y + 34.0,
            max_w,
            "Inter Regular 8.8",
            pango::Alignment::Left,
            (0.68, 0.68, 0.74, alpha),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_pixbuf_or_placeholder(
    cr: &cairo::Context,
    pixbuf: Option<&Pixbuf>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    fallback_rgb: (f64, f64, f64),
    alpha: f64,
) {
    cr.save().ok();
    rounded_rect_path(cr, x, y, w, h, radius);
    cr.clip();
    if let Some(pb) = pixbuf {
        let sx = w / pb.width().max(1) as f64;
        let sy = h / pb.height().max(1) as f64;
        cr.translate(x, y);
        cr.scale(sx, sy);
        cr.set_source_pixbuf(pb, 0.0, 0.0);
        let _ = cr.paint_with_alpha(alpha);
    } else {
        cr.set_source_rgba(fallback_rgb.0, fallback_rgb.1, fallback_rgb.2, alpha);
        let _ = cr.paint();
    }
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_peek_hub_notch(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    state: &IslandState,
    expand: f64,
    dots_reserved_w: f64,
    alpha: f64,
    _pointer_xy: Option<(f64, f64)>,
    sys_res: Option<SysResourceSnapshot>,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 {
        return;
    }
    let header_h = if state.peek_expanded { 46.0_f64.min(h) } else { 54.0_f64.min(h) };
    let cy = y + header_h * 0.5;
    if !state.peek_expanded {
        hits.hub_peek_toggle = Some(RectF { x, y, w, h: header_h });
    }
    let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
    let mut cursor_x = x + 12.0;

    // 1. Active workspace badge on far left.
    let ws_id = if state.ambient_workspace_id > 0 {
        state.ambient_workspace_id
    } else {
        1
    };
    let ws_name = if state.ambient_workspace_name.is_empty() {
        ws_id.to_string()
    } else {
        state.ambient_workspace_name.clone()
    };
    draw_compact_workspace_slot(cr, cursor_x - 4.0, y, 34.0, header_h, ws_id, &ws_name, alpha);
    cursor_x += 36.0;

    // 2. Live local clock parts for all 4 customizable modern styles.
    let now_dt = glib::DateTime::now_local().ok();
    let hour_12 = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%I").ok())
        .map(|s| s.trim_start_matches('0').to_string())
        .unwrap_or_else(|| "12".into());
    let hour_24 = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%H").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00".into());
    let minute = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00".into());
    let second = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%S").ok())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "00".into());
    let ampm = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%p").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let date_short = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%a, %d %b").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let date_full = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%A, %d %B").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    // Compact header clock (bigger & modern!) when collapsed; clean header title when expanded.
    let clock_rgb = ACTIVE_NOTCH_CFG.with(|c| {
        parse_hex_rgb(&c.borrow().clock_color, (0.99, 0.99, 1.0))
    });
    if expand < 0.35 {
        let compact_w = 136.0;
        match state.clock_style {
            ClockStyle::Modern => {
                draw_pango_text(
                    cr,
                    &format!("{hour_12}:{minute}"),
                    cursor_x,
                    y + 7.0,
                    66.0,
                    "Inter Bold 14",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
                );
                draw_pango_text(
                    cr,
                    &ampm,
                    cursor_x + 62.0,
                    y + 12.0,
                    28.0,
                    "Inter SemiBold 8",
                    pango::Alignment::Left,
                    (accent.0, accent.1, accent.2, alpha),
                );
                draw_pango_text(
                    cr,
                    &date_short,
                    cursor_x,
                    y + 30.0,
                    compact_w,
                    "Inter Medium 8",
                    pango::Alignment::Left,
                    (0.60, 0.62, 0.68, alpha),
                );
            }
            ClockStyle::DualTone => {
                draw_pango_text(
                    cr,
                    &hour_12,
                    cursor_x,
                    y + 7.0,
                    32.0,
                    "Inter ExtraBold 14.5",
                    pango::Alignment::Left,
                    (0.99, 0.99, 1.0, alpha),
                );
                draw_pango_text(
                    cr,
                    ":",
                    cursor_x + 27.0,
                    y + 6.5,
                    10.0,
                    "Inter Bold 13.5",
                    pango::Alignment::Center,
                    (0.55, 0.56, 0.62, alpha),
                );
                draw_pango_text(
                    cr,
                    &minute,
                    cursor_x + 36.0,
                    y + 7.0,
                    36.0,
                    "Inter ExtraBold 14.5",
                    pango::Alignment::Left,
                    (accent.0, accent.1, accent.2, alpha),
                );
                draw_pango_text(
                    cr,
                    &date_short,
                    cursor_x,
                    y + 30.5,
                    compact_w,
                    "Inter Medium 8",
                    pango::Alignment::Left,
                    (0.60, 0.62, 0.68, alpha),
                );
            }
            ClockStyle::Editorial => {
                draw_pango_text(
                    cr,
                    &format!("{hour_12} · {minute}"),
                    cursor_x,
                    y + 7.0,
                    86.0,
                    "Inter Light 14",
                    pango::Alignment::Left,
                    (0.98, 0.98, 1.0, alpha),
                );
                draw_pango_text(
                    cr,
                    &date_short.to_uppercase(),
                    cursor_x,
                    y + 30.5,
                    compact_w,
                    "Inter Medium 7.5",
                    pango::Alignment::Left,
                    (0.60, 0.62, 0.68, alpha),
                );
            }
            ClockStyle::Pro24 => {
                draw_pango_text(
                    cr,
                    &format!("{hour_24}:{minute}:{second}"),
                    cursor_x,
                    y + 8.0,
                    118.0,
                    "Inter Bold 13",
                    pango::Alignment::Left,
                    (0.99, 0.99, 1.0, alpha),
                );
                draw_pango_text(
                    cr,
                    &date_short,
                    cursor_x,
                    y + 30.5,
                    compact_w,
                    "Inter Medium 8",
                    pango::Alignment::Left,
                    (0.60, 0.62, 0.68, alpha),
                );
            }
        }
        cursor_x += compact_w;
    } else {
        draw_pango_text(
            cr,
            &date_full,
            cursor_x,
            cy - 7.5,
            190.0,
            "Inter Medium 8.8",
            pango::Alignment::Left,
            (0.72, 0.74, 0.80, alpha),
        );
        cursor_x += 188.0;
    }

    // 3. Live weather or calm status summary (right side before clickable collected dots).
    let right_limit = x + w - dots_reserved_w - 14.0;
    let rem_w = (right_limit - cursor_x).max(0.0);
    if rem_w >= 54.0 {
        if let Some(ref wx) = state.weather {
            let wx_x = (right_limit - 74.0).max(cursor_x + 8.0);
            draw_weather_icon(cr, wx_x + 9.0, cy, 8.0, wx.kind, alpha);
            draw_pango_label_centered_y(
                cr,
                &wx.temp,
                wx_x + 22.0,
                cy,
                52.0,
                "Inter SemiBold 10",
                pango::Alignment::Left,
                (0.95, 0.96, 0.99, alpha),
            );
        } else {
            let status_label = state
                .hovered_dot_seq
                .and_then(|seq| state.collected_notifications.iter().find(|c| c.seq == seq))
                .map(|c| format!("{} · {}", c.app_name, c.summary))
                .unwrap_or_else(|| {
                    let n = state.collected_notifications.len();
                    match n {
                        0 => {
                            if state.dnd_enabled {
                                "Do Not Disturb".into()
                            } else {
                                "Calm".into()
                            }
                        }
                        1 => "1 unread".into(),
                        _ => format!("{n} unread"),
                    }
                });
            draw_pango_text(
                cr,
                &status_label,
                cursor_x + 8.0,
                cy - 7.5,
                (rem_w - 10.0).max(20.0),
                "Inter Medium 8.8",
                pango::Alignment::Right,
                (0.68, 0.70, 0.76, alpha),
            );
        }
    }

    // 4. Click-expanded Hero Clock + Glowing Battery + System Resources drawer.
    if expand > 0.30 {
        let d_alpha = ((expand - 0.30) / 0.70).clamp(0.0, 1.0) * alpha;
        let inner_x = x + 16.0;
        let inner_w = (w - 32.0).max(120.0);

        // Subtle hairline divider between header and editorial hub body
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.06 * d_alpha);
        cr.set_line_width(1.0);
        cr.move_to(inner_x, (y + header_h).round() + 0.5);
        cr.line_to(inner_x + inner_w, (y + header_h).round() + 0.5);
        let _ = cr.stroke();

        // Hero Row: Expressive Clock (left, click to cycle style) + Live Weather (right)
        let clock_y = y + header_h + 12.0;
        let clock_h = 58.0;
        let clock_w = inner_w * 0.54;
        let clock_rect = RectF {
            x: inner_x,
            y: clock_y,
            w: clock_w,
            h: clock_h,
        };
        hits.hub_clock_style_btn = Some(clock_rect);

        match state.clock_style {
            ClockStyle::Modern => {
                draw_pango_text(
                    cr,
                    &format!("{hour_12}:{minute}"),
                    inner_x,
                    clock_y + 2.0,
                    150.0,
                    "Inter Bold 27",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, d_alpha),
                );
                draw_pango_text(
                    cr,
                    &ampm,
                    inner_x + 114.0,
                    clock_y + 19.0,
                    44.0,
                    "Inter Medium 9.5",
                    pango::Alignment::Left,
                    (accent.0, accent.1, accent.2, 0.90 * d_alpha),
                );
            }
            ClockStyle::DualTone => {
                draw_pango_text(
                    cr,
                    &hour_12,
                    inner_x,
                    clock_y + 1.0,
                    66.0,
                    "Inter ExtraBold 27",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, d_alpha),
                );
                draw_pango_text(
                    cr,
                    ":",
                    inner_x + 52.0,
                    clock_y + 1.0,
                    16.0,
                    "Inter Bold 25",
                    pango::Alignment::Center,
                    (0.45, 0.46, 0.52, d_alpha),
                );
                draw_pango_text(
                    cr,
                    &minute,
                    inner_x + 68.0,
                    clock_y + 1.0,
                    72.0,
                    "Inter ExtraBold 27",
                    pango::Alignment::Left,
                    (accent.0, accent.1, accent.2, d_alpha),
                );
                draw_pango_text(
                    cr,
                    &ampm,
                    inner_x + 132.0,
                    clock_y + 19.0,
                    40.0,
                    "Inter Medium 9",
                    pango::Alignment::Left,
                    (0.62, 0.64, 0.70, d_alpha),
                );
            }
            ClockStyle::Editorial => {
                draw_pango_text(
                    cr,
                    &hour_12,
                    inner_x,
                    clock_y + 2.0,
                    58.0,
                    "Inter Light 27",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, d_alpha),
                );
                cr.arc(inner_x + 58.0, clock_y + 25.0, 3.2, 0.0, 2.0 * PI);
                cr.set_source_rgba(accent.0, accent.1, accent.2, d_alpha);
                let _ = cr.fill();
                draw_pango_text(
                    cr,
                    &minute,
                    inner_x + 68.0,
                    clock_y + 2.0,
                    66.0,
                    "Inter Light 27",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, d_alpha),
                );
                draw_pango_text(
                    cr,
                    &ampm.to_uppercase(),
                    inner_x + 128.0,
                    clock_y + 19.0,
                    40.0,
                    "Inter Medium 8.5",
                    pango::Alignment::Left,
                    (0.62, 0.64, 0.70, d_alpha),
                );
            }
            ClockStyle::Pro24 => {
                draw_pango_text(
                    cr,
                    &format!("{hour_24}:{minute}"),
                    inner_x,
                    clock_y + 3.0,
                    126.0,
                    "Inter Bold 26",
                    pango::Alignment::Left,
                    (clock_rgb.0, clock_rgb.1, clock_rgb.2, d_alpha),
                );
                draw_pango_text(
                    cr,
                    &format!(":{second}"),
                    inner_x + 114.0,
                    clock_y + 15.0,
                    54.0,
                    "Inter Medium 12.5",
                    pango::Alignment::Left,
                    (accent.0, accent.1, accent.2, 0.88 * d_alpha),
                );
            }
        }

        // Right Hero Block: Premium Live Weather Panel (borderless tonal recess)
        let wx_w = (inner_w - clock_w - 10.0).max(128.0);
        let wx_x = inner_x + inner_w - wx_w;
        let wx_y = clock_y + 2.0;
        let wx_h = 54.0;
        rounded_rect_path(cr, wx_x, wx_y, wx_w, wx_h, 14.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.055 * d_alpha);
        let _ = cr.fill();

        if let Some(ref wx) = state.weather {
            draw_weather_icon(cr, wx_x + 24.0, wx_y + wx_h * 0.5, 11.0, wx.kind, d_alpha);
            draw_pango_text(
                cr,
                &wx.temp,
                wx_x + 44.0,
                wx_y + 8.0,
                wx_w - 52.0,
                "Inter Bold 15",
                pango::Alignment::Left,
                (0.98, 0.98, 1.0, d_alpha),
            );
            let sub = if wx.location.is_empty() {
                wx.condition.clone()
            } else {
                format!("{} · {}", wx.condition, wx.location)
            };
            draw_pango_text(
                cr,
                &sub,
                wx_x + 44.0,
                wx_y + 32.0,
                wx_w - 52.0,
                "Inter Medium 8",
                pango::Alignment::Left,
                (0.64, 0.66, 0.72, d_alpha),
            );
        } else {
            draw_weather_icon(
                cr,
                wx_x + 24.0,
                wx_y + wx_h * 0.5,
                10.5,
                WeatherKind::PartlyCloudy,
                0.7 * d_alpha,
            );
            draw_pango_text(
                cr,
                "Weather",
                wx_x + 44.0,
                wx_y + 11.0,
                wx_w - 52.0,
                "Inter SemiBold 10",
                pango::Alignment::Left,
                (0.86, 0.88, 0.92, d_alpha),
            );
            draw_pango_text(
                cr,
                "Syncing...",
                wx_x + 44.0,
                wx_y + 28.0,
                wx_w - 52.0,
                "Inter Medium 8",
                pango::Alignment::Left,
                (0.56, 0.58, 0.64, d_alpha),
            );
        }

        // Calm Editorial Ambient Footer Strip (no technical htop gauges or neon battery bars)
        let foot_y = clock_y + clock_h + 14.0;
        let foot_h = 34.0;
        let foot_cy = foot_y + foot_h * 0.5;
        rounded_rect_path(cr, inner_x, foot_y, inner_w, foot_h, 12.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.045 * d_alpha);
        let _ = cr.fill();

        let bat_pct = state.ambient_battery_percent.unwrap_or(100);
        let (br, bg, bb) = battery_color_tier(bat_pct).rgb();
        cr.arc(inner_x + 14.0, foot_cy, 3.6, 0.0, 2.0 * PI);
        cr.set_source_rgba(br, bg, bb, 0.95 * d_alpha);
        let _ = cr.fill();

        let bat_label = if state.ambient_battery_plugged {
            if bat_pct >= 100 {
                "Fully Charged".into()
            } else {
                format!("Charging · {bat_pct}%")
            }
        } else {
            format!("{bat_pct}% Battery")
        };
        draw_pango_label_centered_y(
            cr,
            &bat_label,
            inner_x + 24.0,
            foot_cy,
            132.0,
            "Inter Medium 8.6",
            pango::Alignment::Left,
            (0.88, 0.90, 0.94, d_alpha),
        );

        let show_res = ACTIVE_NOTCH_CFG.with(|c| c.borrow().show_system_resources);
        if show_res && let Some(sys) = sys_res {
            let subtle = format!("CPU {}% · RAM {:.0}%", sys.cpu_percent, sys.ram_percent);
            draw_pango_label_centered_y(
                cr,
                &subtle,
                inner_x + inner_w - 150.0,
                foot_cy,
                138.0,
                "Inter Medium 8.2",
                pango::Alignment::Right,
                (0.56, 0.58, 0.65, d_alpha),
            );
        } else {
            let n = state.collected_notifications.len();
            let note = match n {
                0 => "All caught up".to_string(),
                1 => "1 notification".to_string(),
                _ => format!("{n} notifications"),
            };
            draw_pango_label_centered_y(
                cr,
                &note,
                inner_x + inner_w - 140.0,
                foot_cy,
                128.0,
                "Inter Medium 8.2",
                pango::Alignment::Right,
                (0.58, 0.60, 0.66, d_alpha),
            );
        }
    }
}

fn draw_weather_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    r: f64,
    kind: WeatherKind,
    alpha: f64,
) {
    cr.save().ok();
    cr.set_line_cap(cairo::LineCap::Round);
    match kind {
        WeatherKind::Clear => {
            cr.set_source_rgba(1.0, 0.80, 0.36, alpha);
            cr.arc(cx, cy, r * 0.54, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_line_width(1.4);
            for i in 0..8 {
                let a = (i as f64) * (PI / 4.0);
                cr.move_to(cx + a.cos() * (r * 0.78), cy + a.sin() * (r * 0.78));
                cr.line_to(cx + a.cos() * (r * 1.05), cy + a.sin() * (r * 1.05));
                let _ = cr.stroke();
            }
        }
        WeatherKind::PartlyCloudy => {
            cr.set_source_rgba(1.0, 0.78, 0.34, alpha);
            cr.new_sub_path();
            cr.arc(cx - r * 0.28, cy - r * 0.25, r * 0.42, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(0.92, 0.94, 0.98, 0.95 * alpha);
            cr.new_sub_path();
            cr.arc(cx + r * 0.05, cy + r * 0.14, r * 0.40, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.46, cy + r * 0.24, r * 0.30, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.32, cy + r * 0.24, r * 0.28, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        WeatherKind::Cloudy | WeatherKind::Fog => {
            cr.set_source_rgba(0.86, 0.88, 0.94, 0.92 * alpha);
            cr.new_sub_path();
            cr.arc(cx - r * 0.15, cy - r * 0.05, r * 0.44, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.34, cy + r * 0.08, r * 0.34, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.52, cy + r * 0.10, r * 0.30, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        WeatherKind::Rain | WeatherKind::Storm => {
            cr.set_source_rgba(0.84, 0.88, 0.95, 0.92 * alpha);
            cr.new_sub_path();
            cr.arc(cx - r * 0.12, cy - r * 0.24, r * 0.38, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx + r * 0.32, cy - r * 0.14, r * 0.30, 0.0, 2.0 * PI);
            cr.new_sub_path();
            cr.arc(cx - r * 0.46, cy - r * 0.12, r * 0.26, 0.0, 2.0 * PI);
            let _ = cr.fill();
            cr.set_source_rgba(0.45, 0.74, 1.0, alpha);
            cr.set_line_width(1.5);
            for dx in [-0.32, 0.04, 0.38] {
                cr.move_to(cx + r * dx, cy + r * 0.28);
                cr.line_to(cx + r * (dx - 0.12), cy + r * 0.68);
                let _ = cr.stroke();
            }
        }
        WeatherKind::Snow => {
            cr.set_source_rgba(0.90, 0.95, 1.0, alpha);
            cr.set_line_width(1.4);
            for i in 0..3 {
                let a = (i as f64) * (PI / 3.0);
                cr.move_to(cx - a.cos() * r * 0.85, cy - a.sin() * r * 0.85);
                cr.line_to(cx + a.cos() * r * 0.85, cy + a.sin() * r * 0.85);
                let _ = cr.stroke();
            }
        }
    }
    cr.restore().ok();
}

#[allow(dead_code)]
fn draw_radial_glow(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    radius: f64,
    rgb: (f64, f64, f64),
    peak_alpha: f64,
) {
    if peak_alpha <= 0.01 {
        return;
    }
    let grad = cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, radius);
    grad.add_color_stop_rgba(0.0, rgb.0, rgb.1, rgb.2, peak_alpha);
    grad.add_color_stop_rgba(0.55, rgb.0, rgb.1, rgb.2, peak_alpha * 0.38);
    grad.add_color_stop_rgba(1.0, rgb.0, rgb.1, rgb.2, 0.0);
    let _ = cr.set_source(&grad);
    cr.arc(cx, cy, radius, 0.0, 2.0 * PI);
    let _ = cr.fill();
}

thread_local! {
    static TABULAR_ATTRS: pango::AttrList = {
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrFontFeatures::new("tnum=1, cv01=1"));
        attrs
    };
    static CRISP_FONT_OPTS: cairo::FontOptions = {
        let mut opts = cairo::FontOptions::new().expect("cairo font options");
        opts.set_antialias(cairo::Antialias::Gray);
        opts.set_hint_style(cairo::HintStyle::Full);
        opts.set_hint_metrics(cairo::HintMetrics::On);
        opts
    };
    static FONT_CACHE: RefCell<std::collections::HashMap<String, pango::FontDescription>> =
        RefCell::new(std::collections::HashMap::new());
    static ACTIVE_NOTCH_CFG: RefCell<NotchConfig> = RefCell::new(NotchConfig::default());
}

fn with_cached_font<R>(font_desc: &str, f: impl FnOnce(&pango::FontDescription) -> R) -> R {
    let resolved = ACTIVE_NOTCH_CFG.with(|c| {
        let cfg = c.borrow();
        let fam = cfg.font_family.trim();
        if !fam.is_empty() && fam != "Inter" && font_desc.starts_with("Inter ") {
            format!("{fam}{}", &font_desc["Inter".len()..])
        } else {
            font_desc.to_string()
        }
    });
    FONT_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        let desc = map
            .entry(resolved)
            .or_insert_with_key(|k| pango::FontDescription::from_string(k));
        f(desc)
    })
}

fn create_crisp_layout(cr: &cairo::Context, font_desc: &str) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    CRISP_FONT_OPTS.with(|opts| {
        pangocairo::functions::context_set_font_options(&layout.context(), Some(opts));
    });
    with_cached_font(font_desc, |d| layout.set_font_description(Some(d)));
    TABULAR_ATTRS.with(|attrs| layout.set_attributes(Some(attrs)));
    layout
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
    let layout = create_crisp_layout(cr, font_desc);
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
fn draw_pango_label_centered_y(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    cy: f64,
    max_w: f64,
    font_desc: &'static str,
    align: pango::Alignment,
    rgba: (f64, f64, f64, f64),
) {
    let layout = create_crisp_layout(cr, font_desc);
    layout.set_text(text);
    layout.set_width((max_w.round() * pango::SCALE as f64) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::None);
    layout.set_single_paragraph_mode(true);
    layout.set_alignment(align);

    let (_, h_px) = layout.pixel_size();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), (cy - h_px as f64 * 0.5).round());
    pangocairo::functions::show_layout(cr, &layout);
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

/// Viscous concave liquid neck joining the bottom-middle of the black notch to the
/// app-colored notification droplet as it separates and returns.
fn draw_vertical_metaball(
    cr: &cairo::Context,
    cx: f64,
    top_y: f64,
    dot_cy: f64,
    half_w: f64,
    accent_rgb: (f64, f64, f64),
    alpha: f64,
) {
    let dist = (dot_cy - top_y).max(0.0);
    let tension = (1.0 - (dist / 46.0)).clamp(0.0, 1.0);
    if tension <= 0.02 {
        return;
    }
    let my = (top_y + dot_cy) * 0.5;
    let waist = half_w * (0.14 + 0.62 * tension);

    let grad = cairo::LinearGradient::new(cx, top_y, cx, dot_cy);
    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, alpha);
    grad.add_color_stop_rgba(
        0.55,
        accent_rgb.0 * 0.55,
        accent_rgb.1 * 0.55,
        accent_rgb.2 * 0.55,
        alpha,
    );
    grad.add_color_stop_rgba(1.0, accent_rgb.0, accent_rgb.1, accent_rgb.2, alpha);
    let _ = cr.set_source(&grad);

    cr.new_path();
    cr.move_to(cx - half_w * 1.40, top_y);
    cr.curve_to(cx - waist, my, cx - waist, my, cx - half_w * 0.92, dot_cy);
    cr.line_to(cx + half_w * 0.92, dot_cy);
    cr.curve_to(cx + waist, my, cx + waist, my, cx + half_w * 1.40, top_y);
    cr.close_path();
    let _ = cr.fill();
}

fn notch_path(cr: &cairo::Context, x: f64, w: f64, h: f64) {
    let br = (h * 0.44).min(w * 0.42).clamp(2.0, 26.0);
    let sr = (h * 0.30).clamp(0.0, 14.0);

    cr.new_sub_path();
    cr.move_to(x - sr, 0.0);
    cr.curve_to(x, 0.0, x, sr * 0.4, x, sr);
    cr.line_to(x, (h - br).max(sr));
    cr.arc_negative(x + br, h - br, br, PI, FRAC_PI_2);
    cr.line_to((x + w - br).max(x + br), h);
    cr.arc_negative(x + w - br, h - br, br, FRAC_PI_2, 0.0);
    cr.line_to(x + w, sr);
    cr.curve_to(x + w, sr * 0.4, x + w, 0.0, x + w + sr, 0.0);
    cr.close_path();
}

fn pill_path(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = (h * 0.5).min(w * 0.5);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, FRAC_PI_2);
    cr.arc(x + r, y + r, r, FRAC_PI_2, 3.0 * FRAC_PI_2);
    cr.close_path();
}

#[allow(dead_code)]
fn draw_lightning_bolt(cr: &cairo::Context, cx: f64, cy: f64, size: f64, rgba: (f64, f64, f64, f64)) {
    let s = size * 0.5;
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.new_path();
    cr.move_to(cx + s * 0.18, cy - s);
    cr.line_to(cx - s * 0.62, cy + s * 0.10);
    cr.line_to(cx - s * 0.04, cy + s * 0.10);
    cr.line_to(cx - s * 0.18, cy + s);
    cr.line_to(cx + s * 0.62, cy - s * 0.10);
    cr.line_to(cx + s * 0.04, cy - s * 0.10);
    cr.close_path();
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn draw_osd_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    kind: OsdKind,
    percent: u8,
    muted: bool,
    label: &str,
    osd_fill: f64,
    alpha: f64,
) {
    if alpha <= 0.02 {
        return;
    }
    let cy = y + h * 0.5;
    let icon_cx = x + 22.0;

    match kind {
        OsdKind::Volume => draw_speaker_icon(cr, icon_cx, cy, muted, percent, alpha),
        OsdKind::MicMute => draw_mic_icon(cr, icon_cx, cy, muted, alpha),
        OsdKind::Brightness => draw_sun_icon(cr, icon_cx, cy, alpha),
        OsdKind::KeyboardBacklight => draw_kbd_light_icon(cr, icon_cx, cy, muted, alpha),
        OsdKind::CapsLock => draw_capslock_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::NumLock | OsdKind::FnLock => draw_lock_badge_icon(
            cr,
            icon_cx,
            cy,
            if kind == OsdKind::NumLock { "1" } else { "Fn" },
            !muted,
            alpha,
        ),
        OsdKind::MediaPlay => draw_play_pause_icon(cr, icon_cx, cy, false, alpha),
        OsdKind::MediaPause => draw_play_pause_icon(cr, icon_cx, cy, true, alpha),
        OsdKind::MediaNext => draw_skip_icon(cr, icon_cx, cy, true, alpha),
        OsdKind::MediaPrev => draw_skip_icon(cr, icon_cx, cy, false, alpha),
        OsdKind::MediaForward => draw_seek_icon(cr, icon_cx, cy, true, alpha),
        OsdKind::MediaRewind => draw_seek_icon(cr, icon_cx, cy, false, alpha),
        OsdKind::Wifi => draw_wifi_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::Bluetooth => draw_bluetooth_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::NightLight => draw_night_light_osd_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::WindowMode => draw_window_mode_osd_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::PowerProfile => draw_power_profile_osd_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::Caffeine => draw_caffeine_osd_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::DoNotDisturb => draw_dnd_osd_icon(cr, icon_cx, cy, !muted, alpha),
        OsdKind::HingeAngle => draw_window_mode_osd_icon(cr, icon_cx, cy, !muted, alpha),
    }

    match kind {
        OsdKind::Volume | OsdKind::Brightness | OsdKind::KeyboardBacklight | OsdKind::HingeAngle => {
            let label_w = if kind == OsdKind::HingeAngle {
                86.0
            } else {
                46.0
            };
            let bar_x = x + 40.0;
            let bar_w = (w - 40.0 - label_w - 18.0).max(40.0);
            let bar_h = 5.0;

            pill_path(cr, bar_x, cy - bar_h * 0.5, bar_w, bar_h);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 * alpha);
            let _ = cr.fill();

            if !muted && osd_fill > 0.005 {
                let fill_w = (bar_w * osd_fill.clamp(0.0, 1.0)).max(bar_h);
                pill_path(cr, bar_x, cy - bar_h * 0.5, fill_w, bar_h);
                if kind == OsdKind::Volume && percent > 100 {
                    cr.set_source_rgba(1.0, 0.624, 0.039, alpha);
                } else {
                    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
                }
                let _ = cr.fill();
            }

            let text_rgba = if muted {
                (1.0, 0.271, 0.227, alpha)
            } else {
                (0.95, 0.95, 0.97, alpha)
            };
            draw_pango_label_centered_y(
                cr,
                label,
                x + w - label_w - 14.0,
                cy,
                label_w,
                "Inter SemiBold 9",
                pango::Alignment::Right,
                text_rgba,
            );
        }
        OsdKind::MicMute
        | OsdKind::CapsLock
        | OsdKind::NumLock
        | OsdKind::FnLock
        | OsdKind::MediaPlay
        | OsdKind::MediaPause
        | OsdKind::MediaNext
        | OsdKind::MediaPrev
        | OsdKind::MediaForward
        | OsdKind::MediaRewind
        | OsdKind::Wifi
        | OsdKind::Bluetooth
        | OsdKind::NightLight
        | OsdKind::WindowMode
        | OsdKind::PowerProfile
        | OsdKind::Caffeine
        | OsdKind::DoNotDisturb => {
            let text_rgba = if muted && kind == OsdKind::MicMute {
                (1.0, 0.271, 0.227, alpha)
            } else {
                (0.96, 0.96, 0.98, alpha)
            };
            draw_pango_text(
                cr,
                label,
                x + 40.0,
                cy - 8.0,
                (w - 54.0).max(40.0),
                "Inter SemiBold 9.5",
                pango::Alignment::Left,
                text_rgba,
            );
        }
    }
}

fn draw_speaker_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    muted: bool,
    percent: u8,
    alpha: f64,
) {
    let color = if muted {
        (1.0, 0.271, 0.227, alpha)
    } else {
        (1.0, 1.0, 1.0, alpha)
    };
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    // Speaker body + cone
    cr.new_path();
    cr.move_to(cx - 7.5, cy - 2.6);
    cr.line_to(cx - 4.0, cy - 2.6);
    cr.line_to(cx + 0.5, cy - 6.2);
    cr.line_to(cx + 0.5, cy + 6.2);
    cr.line_to(cx - 4.0, cy + 2.6);
    cr.line_to(cx - 7.5, cy + 2.6);
    cr.close_path();
    let _ = cr.fill();

    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    if muted {
        cr.move_to(cx + 3.0, cy - 3.2);
        cr.line_to(cx + 8.0, cy + 3.2);
        cr.move_to(cx + 8.0, cy - 3.2);
        cr.line_to(cx + 3.0, cy + 3.2);
        let _ = cr.stroke();
    } else {
        if percent > 0 {
            cr.new_path();
            cr.arc(cx + 1.0, cy, 4.2, -0.7, 0.7);
            let _ = cr.stroke();
        }
        if percent > 45 {
            cr.new_path();
            cr.arc(cx + 1.0, cy, 7.2, -0.72, 0.72);
            let _ = cr.stroke();
        }
    }
}

fn draw_mic_icon(cr: &cairo::Context, cx: f64, cy: f64, muted: bool, alpha: f64) {
    let color = if muted {
        (1.0, 0.271, 0.227, alpha)
    } else {
        (1.0, 1.0, 1.0, alpha)
    };
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    pill_path(cr, cx - 2.8, cy - 7.0, 5.6, 9.2);
    let _ = cr.fill();

    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_path();
    cr.arc(cx, cy - 1.5, 5.4, 0.15, PI - 0.15);
    let _ = cr.stroke();
    cr.move_to(cx, cy + 3.9);
    cr.line_to(cx, cy + 7.2);
    cr.move_to(cx - 3.0, cy + 7.2);
    cr.line_to(cx + 3.0, cy + 7.2);
    let _ = cr.stroke();

    if muted {
        cr.move_to(cx - 6.5, cy - 6.5);
        cr.line_to(cx + 6.5, cy + 6.5);
        let _ = cr.stroke();
    }
}

fn draw_sun_icon(cr: &cairo::Context, cx: f64, cy: f64, alpha: f64) {
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    cr.arc(cx, cy, 3.6, 0.0, 2.0 * PI);
    let _ = cr.fill();

    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    for i in 0..8 {
        let ang = i as f64 * (PI / 4.0);
        let (s, c) = ang.sin_cos();
        cr.move_to(cx + c * 5.6, cy + s * 5.6);
        cr.line_to(cx + c * 7.8, cy + s * 7.8);
    }
    let _ = cr.stroke();
}

fn draw_kbd_light_icon(cr: &cairo::Context, cx: f64, cy: f64, off: bool, alpha: f64) {
    let a = if off { 0.45 * alpha } else { alpha };
    cr.set_source_rgba(1.0, 1.0, 1.0, a);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    // Horizontal base bar + 3 upward light rays
    cr.move_to(cx - 6.5, cy + 3.5);
    cr.line_to(cx + 6.5, cy + 3.5);
    let _ = cr.stroke();
    if !off {
        for &(dx, dy) in &[(-4.5, -2.5), (0.0, -4.5), (4.5, -2.5)] {
            cr.move_to(cx + dx * 0.55, cy + 0.5);
            cr.line_to(cx + dx, cy + dy);
        }
        let _ = cr.stroke();
    }
}

fn draw_capslock_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let a = if active { alpha } else { 0.55 * alpha };
    cr.set_source_rgba(1.0, 1.0, 1.0, a);
    cr.set_line_width(1.6);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.new_path();
    cr.move_to(cx, cy - 6.8);
    cr.line_to(cx + 6.0, cy + 0.5);
    cr.line_to(cx + 2.6, cy + 0.5);
    cr.line_to(cx + 2.6, cy + 4.0);
    cr.line_to(cx - 2.6, cy + 4.0);
    cr.line_to(cx - 2.6, cy + 0.5);
    cr.line_to(cx - 6.0, cy + 0.5);
    cr.close_path();
    if active {
        let _ = cr.fill();
    } else {
        let _ = cr.stroke();
    }
    rounded_rect_path(cr, cx - 3.2, cy + 5.6, 6.4, 2.0, 0.8);
    let _ = cr.fill();
}

fn draw_lock_badge_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    text: &str,
    active: bool,
    alpha: f64,
) {
    rounded_rect_path(cr, cx - 8.5, cy - 7.5, 17.0, 15.0, 4.0);
    if active {
        cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
        let _ = cr.fill();
        draw_pango_label_centered_y(
            cr,
            text,
            cx - 8.5,
            cy,
            17.0,
            "Inter Bold 7.5",
            pango::Alignment::Center,
            (0.0, 0.0, 0.0, alpha),
        );
    } else {
        cr.set_line_width(1.4);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.65 * alpha);
        let _ = cr.stroke();
        draw_pango_label_centered_y(
            cr,
            text,
            cx - 8.5,
            cy,
            17.0,
            "Inter Bold 7.5",
            pango::Alignment::Center,
            (0.85, 0.85, 0.90, alpha),
        );
    }
}

fn draw_seek_icon(cr: &cairo::Context, cx: f64, cy: f64, forward: bool, alpha: f64) {
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    let dir = if forward { 1.0 } else { -1.0 };
    for offset in [-3.4, 2.4] {
        let ox = cx + offset * dir;
        cr.new_path();
        cr.move_to(ox - 2.6 * dir, cy - 4.8);
        cr.line_to(ox + 3.4 * dir, cy);
        cr.line_to(ox - 2.6 * dir, cy + 4.8);
        cr.close_path();
        let _ = cr.fill();
    }
}

fn draw_wifi_icon(cr: &cairo::Context, cx: f64, cy: f64, connected: bool, alpha: f64) {
    let color = if connected {
        (0.196, 0.843, 0.294, alpha)
    } else {
        (0.62, 0.62, 0.68, alpha)
    };
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    let base_y = cy + 5.2;
    cr.arc(cx, base_y, 1.7, 0.0, 2.0 * PI);
    let _ = cr.fill();

    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    for r in [4.8, 8.2, 11.4] {
        cr.new_path();
        cr.arc(cx, base_y, r, -2.35, -0.79);
        let _ = cr.stroke();
    }
    if !connected {
        cr.set_source_rgba(1.0, 0.271, 0.227, alpha);
        cr.move_to(cx - 7.0, cy - 6.0);
        cr.line_to(cx + 7.0, cy + 6.0);
        let _ = cr.stroke();
    }
}

fn draw_bluetooth_icon(cr: &cairo::Context, cx: f64, cy: f64, connected: bool, alpha: f64) {
    let color = if connected {
        (0.039, 0.518, 1.0, alpha)
    } else {
        (0.62, 0.62, 0.68, alpha)
    };
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.new_path();
    cr.move_to(cx - 4.0, cy - 3.6);
    cr.line_to(cx + 4.0, cy + 3.4);
    cr.line_to(cx, cy + 6.8);
    cr.line_to(cx, cy - 6.8);
    cr.line_to(cx + 4.0, cy - 3.4);
    cr.line_to(cx - 4.0, cy + 3.6);
    let _ = cr.stroke();
}

fn draw_night_light_osd_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let color = if active {
        (1.0, 0.624, 0.039, alpha)
    } else {
        (0.62, 0.62, 0.68, alpha)
    };
    cr.save().ok();
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.new_path();
    cr.arc(cx, cy, 6.2, 0.35 * PI, 1.65 * PI);
    cr.arc_negative(cx + 2.8, cy - 1.4, 5.0, 1.45 * PI, 0.55 * PI);
    cr.close_path();
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_window_mode_osd_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let color = if active {
        (0.96, 0.96, 0.99, alpha)
    } else {
        (0.75, 0.75, 0.80, alpha)
    };
    cr.save().ok();
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.set_line_width(1.6);
    rounded_rect_path(cr, cx - 6.5, cy - 5.2, 13.0, 10.4, 2.4);
    let _ = cr.stroke();
    cr.move_to(cx, cy - 5.2);
    cr.line_to(cx, cy + 5.2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_power_profile_osd_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let color = if active {
        (1.0, 0.624, 0.039, alpha)
    } else {
        (0.20, 0.84, 0.29, alpha)
    };
    cr.save().ok();
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.new_path();
    cr.move_to(cx + 1.0, cy - 7.0);
    cr.line_to(cx - 5.0, cy + 0.8);
    cr.line_to(cx - 0.5, cy + 0.8);
    cr.line_to(cx - 1.5, cy + 7.0);
    cr.line_to(cx + 5.0, cy - 0.8);
    cr.line_to(cx + 0.5, cy - 0.8);
    cr.close_path();
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_caffeine_osd_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let color = if active {
        (0.98, 0.98, 1.0, alpha)
    } else {
        (0.62, 0.62, 0.68, alpha)
    };
    cr.save().ok();
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    rounded_rect_path(cr, cx - 5.5, cy - 3.0, 9.0, 8.2, 2.4);
    let _ = cr.stroke();
    cr.new_sub_path();
    cr.arc(cx + 3.5, cy + 0.8, 2.5, -FRAC_PI_2, FRAC_PI_2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_dnd_osd_icon(cr: &cairo::Context, cx: f64, cy: f64, active: bool, alpha: f64) {
    let color = if active {
        (0.75, 0.45, 1.0, alpha)
    } else {
        (0.62, 0.62, 0.68, alpha)
    };
    cr.save().ok();
    cr.set_source_rgba(color.0, color.1, color.2, color.3);
    cr.set_line_width(1.7);
    cr.new_path();
    cr.arc(cx, cy, 6.0, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(cx - 3.2, cy);
    cr.line_to(cx + 3.2, cy);
    let _ = cr.stroke();
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_recording_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    kind: RecordingKind,
    elapsed_secs: u64,
    level: f64,
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    if alpha < 0.03 || w < 60.0 {
        return;
    }
    let cy = y + h * 0.5;
    let pulse = 0.55 + 0.45 * level.clamp(0.0, 1.0);

    // Pulsing coral-red REC dot on the left
    let dot_x = x + 18.0;
    cr.set_source_rgba(1.0, 0.271, 0.227, 0.24 * pulse * alpha);
    cr.arc(dot_x, cy, 8.5, 0.0, 2.0 * PI);
    let _ = cr.fill();
    cr.set_source_rgba(1.0, 0.271, 0.227, (0.72 + 0.28 * pulse) * alpha);
    cr.arc(dot_x, cy, 4.4, 0.0, 2.0 * PI);
    let _ = cr.fill();

    // Mini animated waveform bars for Voice or crisp REC label for Screen/Region
    let mut text_x = dot_x + 12.0;
    if kind == RecordingKind::Voice {
        let bar_offsets = [0.65, 1.0, 0.80, 0.55];
        for (i, mult) in bar_offsets.iter().enumerate() {
            let bh = (4.0 + 11.0 * level * mult).clamp(3.0, 16.0);
            let bx = text_x + i as f64 * 4.5;
            rounded_rect_path(cr, bx, cy - bh * 0.5, 2.6, bh, 1.3);
            cr.set_source_rgba(1.0, 0.36, 0.32, 0.90 * alpha);
            let _ = cr.fill();
        }
        text_x += 22.0;
    } else if w >= 180.0 {
        let tag = kind.label();
        draw_pango_text(
            cr,
            tag,
            text_x,
            cy - 7.5,
            54.0,
            "Inter SemiBold 11px",
            pango::Alignment::Left,
            (0.92, 0.92, 0.96, 0.86 * alpha),
        );
        text_x += 48.0;
    }

    // Live MM:SS timer
    let timer = format_duration(elapsed_secs);
    let stop_sz = 24.0;
    let stop_x = x + w - stop_sz - 12.0;
    let stop_y = cy - stop_sz * 0.5;
    let timer_w = (stop_x - text_x - 6.0).max(36.0);
    draw_pango_text(
        cr,
        &timer,
        text_x,
        cy - 8.5,
        timer_w,
        "Inter Bold 13px",
        pango::Alignment::Left,
        (1.0, 0.97, 0.97, 0.98 * alpha),
    );

    // Clickable red Stop button (■)
    let stop_rect = RectF {
        x: stop_x,
        y: stop_y,
        w: stop_sz,
        h: stop_sz,
    };
    let hovered = pointer_xy.is_some_and(|(px, py)| stop_rect.contains(px, py));
    hits.recording_stop_btn = Some(stop_rect);
    rounded_rect_path(cr, stop_x, stop_y, stop_sz, stop_sz, 8.0);
    cr.set_source_rgba(
        1.0,
        0.271,
        0.227,
        (if hovered { 0.95 } else { 0.28 }) * alpha,
    );
    let _ = cr.fill();
    rounded_rect_path(cr, stop_x + 7.5, stop_y + 7.5, 9.0, 9.0, 2.0);
    cr.set_source_rgba(
        1.0,
        if hovered { 1.0 } else { 0.36 },
        if hovered { 1.0 } else { 0.32 },
        0.96 * alpha,
    );
    let _ = cr.fill();
}

fn open_notification_path(path_str: &str) {
    let path = std::path::Path::new(path_str);
    if path.is_file() {
        // Prefer `dolphin --select <file>` so the containing folder opens with the file highlighted.
        if std::process::Command::new("dolphin")
            .args(["--select", path_str])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .is_ok()
        {
            return;
        }
        let target = path
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_str.to_string());
        let _ = std::process::Command::new("xdg-open")
            .arg(target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    } else if path.exists() {
        let _ = std::process::Command::new("xdg-open")
            .arg(path_str)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}
