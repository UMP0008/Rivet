use crate::accent::IconAccentCache;
use crate::model::{
    CollectedNotification, IdleHubTab, IslandState, MediaSummary, NotificationPhase,
    NotificationToast, SudoPromptState, battery_color_tier, format_relative_age, format_time_mm_ss,
};
use crate::physics::{
    IslandPhysics, IslandRenderFrame, SPLIT_BUBBLE_GAP, SPLIT_BUBBLE_H, SPLIT_BUBBLE_W,
    integrated_osd_width,
};
use gtk::cairo;
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, CssProvider, DrawingArea,
    EventControllerKey, EventControllerMotion, GestureClick, Orientation, Overlay, PasswordEntry,
};
use rivet_core::config::{AnimationMode, NotchConfig, RivetConfig, parse_hex_rgb};
use rivet_core::fluid::AnchorOrigin;
use rivet_core::state::ClockStyle;
use rivet_services::ai_usage::{AiProviderUsage, AiUsageSampler, AiUsageSnapshot};
use rivet_services::audio_viz::VIZ_BANDS;
use rivet_services::lyrics::SyncedLyrics;
use rivet_services::media::MediaCommand;
use rivet_services::notifications::{IncomingNotification, NotificationUrgency};
use rivet_services::osd::{HubCommand, OsdEvent, OsdKind};
use rivet_services::recorder::{RecordingKind, format_duration};
use rivet_services::sysmon::{SysResourceSampler, SysResourceSnapshot};
use rivet_services::system_controls::PowerAction;
use rivet_services::weather::WeatherSnapshot;
use rivet_ui::fluid_surface::{
    LayerKeyboardPolicy, configure_layer_window, set_layer_exclusive_zone, set_layer_keyboard_mode,
};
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
    notif_close_btns: Vec<(u64, RectF)>,
    notif_actions: Vec<(u64, Option<u32>, String, RectF)>,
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
    timer_pause_btn: Option<RectF>,
    timer_cancel_btn: Option<RectF>,
    secondary_activity: Option<(String, RectF)>,
    activity_ask_btns: Vec<(String, u64, String, RectF)>,
    hub_tab_btns: Vec<(IdleHubTab, RectF)>,
    hub_history_clear_btn: Option<RectF>,
    hub_history_items: Vec<(Option<String>, RectF)>,
}

impl HitRegions {
    fn is_clickable(&self, x: f64, y: f64) -> bool {
        self.collected_dots.iter().any(|(_, r)| r.contains(x, y))
            || self.clear_collected_btn.is_some_and(|r| r.contains(x, y))
            || self.notif_close_btns.iter().any(|(_, r)| r.contains(x, y))
            || self
                .notif_actions
                .iter()
                .any(|(_, _, _, r)| r.contains(x, y))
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
            || self.timer_pause_btn.is_some_and(|r| r.contains(x, y))
            || self.timer_cancel_btn.is_some_and(|r| r.contains(x, y))
            || self
                .secondary_activity
                .as_ref()
                .is_some_and(|(_, r)| r.contains(x, y))
            || self
                .activity_ask_btns
                .iter()
                .any(|(_, _, _, r)| r.contains(x, y))
            || self.hub_tab_btns.iter().any(|(_, r)| r.contains(x, y))
            || self.hub_history_clear_btn.is_some_and(|r| r.contains(x, y))
            || self.hub_history_items.iter().any(|(_, r)| r.contains(x, y))
    }
}

type NotifActionCallback = Rc<dyn Fn(u32, String)>;

type MediaCmdCallback = Rc<dyn Fn(MediaCommand)>;
type HubCmdCallback = Rc<dyn Fn(HubCommand)>;
type ClockStyleCallback = Rc<dyn Fn(ClockStyle)>;
type PowerActionCallback = Rc<dyn Fn(PowerAction)>;
type StopRecordingCallback = Rc<dyn Fn()>;
type SudoSubmitCallback = Rc<dyn Fn(String)>;
type ActivityAskResponder = Box<dyn FnOnce(String)>;

struct IslandRuntime {
    epoch: Instant,
    state: IslandState,
    physics: IslandPhysics,
    last_frame: IslandRenderFrame,
    last_tick_us: Option<i64>,
    anim_mode: AnimationMode,
    notch_cfg: NotchConfig,
    accent_cache: IconAccentCache,
    notif_icons: std::collections::HashMap<u64, Option<cairo::ImageSurface>>,
    activity_ask_responders: std::collections::HashMap<(String, u64), ActivityAskResponder>,
    sys_sampler: SysResourceSampler,
    ai_usage_sampler: AiUsageSampler,
    hits: HitRegions,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    last_input_rects: Vec<(i32, i32, i32, i32)>,
    on_media_cmd: Option<MediaCmdCallback>,
    on_hub_cmd: Option<HubCmdCallback>,
    on_clock_style: Option<ClockStyleCallback>,
    on_power_action: Option<PowerActionCallback>,
    on_stop_recording: Option<StopRecordingCallback>,
    on_notif_action: Option<NotifActionCallback>,
    on_sudo_submit: Option<SudoSubmitCallback>,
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
    sudo_box: GtkBox,
    sudo_entry: PasswordEntry,
    sudo_ok: Button,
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

        install_island_sudo_css();
        let sudo_box = GtkBox::new(Orientation::Horizontal, 6);
        sudo_box.set_visible(false);
        sudo_box.set_halign(Align::Center);
        sudo_box.set_valign(Align::Start);
        sudo_box.set_margin_top(48);
        sudo_box.set_width_request(332);
        sudo_box.add_css_class("island-sudo-row");

        let sudo_entry = PasswordEntry::new();
        sudo_entry.set_show_peek_icon(true);
        sudo_entry.set_placeholder_text(Some("Password"));
        sudo_entry.set_hexpand(true);
        sudo_entry.add_css_class("island-sudo-entry");

        let sudo_ok = Button::with_label("→");
        sudo_ok.set_width_request(32);
        sudo_ok.set_height_request(32);
        sudo_ok.set_valign(Align::Center);
        sudo_ok.set_tooltip_text(Some("Authenticate"));
        sudo_ok.add_css_class("island-sudo-ok");

        let sudo_cancel = Button::with_label("×");
        sudo_cancel.set_width_request(32);
        sudo_cancel.set_height_request(32);
        sudo_cancel.set_valign(Align::Center);
        sudo_cancel.set_tooltip_text(Some("Cancel (Esc)"));
        sudo_cancel.add_css_class("island-sudo-cancel");

        sudo_box.append(&sudo_entry);
        sudo_box.append(&sudo_ok);
        sudo_box.append(&sudo_cancel);

        let overlay = Overlay::new();
        overlay.set_child(Some(&area));
        overlay.add_overlay(&sudo_box);
        window.set_child(Some(&overlay));

        let anim_mode = config.borrow().animation_mode;
        let notch_cfg = config.borrow().notch.clone();
        ACTIVE_NOTCH_CFG.with(|c| *c.borrow_mut() = notch_cfg.clone());
        let mut physics = IslandPhysics::new();
        let mut initial_state = IslandState::default();
        initial_state.clock_style = ClockStyle::from_str_id(&notch_cfg.clock_style);
        let always_show_init = !notch_cfg.auto_hide;
        set_layer_exclusive_zone(&window, if always_show_init { 48 } else { -1 });
        if always_show_init {
            initial_state.peek_open = true;
        }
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
            activity_ask_responders: std::collections::HashMap::new(),
            sys_sampler: SysResourceSampler::default(),
            ai_usage_sampler: AiUsageSampler::default(),
            hits: HitRegions::default(),
            pointer_xy: None,
            pointer_cursor: false,
            last_input_rects: Vec::new(),
            on_media_cmd: None,
            on_hub_cmd: None,
            on_clock_style: None,
            on_power_action: None,
            on_stop_recording: None,
            on_notif_action: None,
            on_sudo_submit: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt_guard = rt_draw.borrow_mut();
            let rt = &mut *rt_guard;
            let now_ms = rt.epoch.elapsed().as_millis() as u64;
            let (sys_res, ai_usage) = if rt.state.peek_open
                && rt.state.peek_expanded
                && rt.state.idle_tab == IdleHubTab::Usage
            {
                (
                    Some(rt.sys_sampler.sample_if_stale()),
                    Some(rt.ai_usage_sampler.sample_if_stale()),
                )
            } else {
                (None, None)
            };
            rt.hits = HitRegions::default();
            draw_notch_and_stack(
                cr,
                w as f64,
                h as f64,
                now_ms,
                &rt.state,
                &rt.last_frame,
                rt.pointer_xy,
                sys_res,
                ai_usage,
                &rt.notif_icons,
                &mut rt.accent_cache,
                &mut rt.hits,
            );
        });

        let surface_handle = Self {
            window: window.clone(),
            area: area.clone(),
            sudo_box: sudo_box.clone(),
            sudo_entry: sudo_entry.clone(),
            sudo_ok: sudo_ok.clone(),
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
            collect_timer_gen: Rc::new(Cell::new(0)),
        };

        // Wire Dynamic Island sudo password prompt controls (Enter / Unlock / Cancel / Escape).
        {
            let h_cancel = surface_handle.clone();
            sudo_cancel.connect_clicked(move |_| h_cancel.close_sudo_prompt());

            let submit_sudo: Rc<dyn Fn()> = {
                let h_sub = surface_handle.clone();
                Rc::new(move || {
                    let pw = h_sub.sudo_entry.text().to_string();
                    if pw.is_empty() {
                        return;
                    }
                    h_sub.sudo_entry.set_text("");
                    h_sub.sudo_entry.set_sensitive(false);
                    h_sub.sudo_ok.set_sensitive(false);
                    let cb = {
                        let mut rt = h_sub.runtime.borrow_mut();
                        if let Some(ref mut p) = rt.state.sudo_prompt {
                            p.busy = true;
                            p.error = None;
                        }
                        rt.on_sudo_submit.clone()
                    };
                    h_sub.area.queue_draw();
                    if let Some(cb) = cb {
                        cb(pw);
                    }
                })
            };
            {
                let sub = submit_sudo.clone();
                sudo_ok.connect_clicked(move |_| sub());
            }
            {
                let sub = submit_sudo.clone();
                sudo_entry.connect_activate(move |_| sub());
            }

            let key = EventControllerKey::new();
            let h_esc = surface_handle.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk::Key::Escape && h_esc.runtime.borrow().state.sudo_prompt.is_some()
                {
                    h_esc.close_sudo_prompt();
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            window.add_controller(key);
        }

        // Interactive hover: smoothly expands details only while hovering the notch or cards,
        // with a seamless vertical hover bridge across card gaps so hover never flickers.
        let motion = EventControllerMotion::new();
        {
            let handle = surface_handle.clone();
            motion.connect_enter(move |_, x, y| {
                let mut rt = handle.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let on_notch = rt.hits.notch.is_some_and(|r| r.contains(x, y));
                let hovered_card = rt
                    .hits
                    .notif_cards
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(seq, _)| *seq);
                let on_bridge = in_notif_hover_bridge(&rt.hits, x, y);
                rt.state.hovered = on_notch || hovered_card.is_some() || on_bridge;
                rt.state.hovered_card_seq = hovered_card;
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
                    handle.area.set_cursor_from_name(if clickable {
                        Some("pointer")
                    } else {
                        None
                    });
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
                let next_card = rt
                    .hits
                    .notif_cards
                    .iter()
                    .find(|(_, r)| r.contains(x, y))
                    .map(|(seq, _)| *seq);
                let on_bridge = in_notif_hover_bridge(&rt.hits, x, y);
                let next_hovered = on_notch || next_card.is_some() || on_bridge;
                let hover_changed = rt.state.hovered != next_hovered;
                let card_changed = rt.state.hovered_card_seq != next_card;
                rt.state.hovered = next_hovered;
                rt.state.hovered_card_seq = next_card;
                if !next_hovered && rt.state.peek_open {
                    if rt.notch_cfg.auto_hide {
                        rt.state.peek_open = false;
                    }
                    rt.state.peek_expanded = false;
                    rt.state.idle_tab = IdleHubTab::Now;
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
                let needs_hover_redraw = (rt.state.visible_media().is_some()
                    && rt.state.is_expanded_detail())
                    || (rt.state.peek_open && rt.state.peek_expanded);
                drop(rt);
                if cursor_changed {
                    handle.area.set_cursor_from_name(if clickable {
                        Some("pointer")
                    } else {
                        None
                    });
                }
                if hover_changed || card_changed {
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
                rt.state.peek_open = !rt.notch_cfg.auto_hide;
                rt.state.peek_expanded = false;
                rt.state.idle_tab = IdleHubTab::Now;
                rt.state.pinned_expanded = false;
                rt.state.hovered_dot_seq = None;
                rt.state.hovered_card_seq = None;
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

        // Right-click on any notification card dismisses it cleanly without opening attachments.
        let rclick = GestureClick::new();
        rclick.set_button(3);
        {
            let handle = surface_handle.clone();
            rclick.connect_pressed(move |_, _, x, y| {
                let dismissed = {
                    let mut rt = handle.runtime.borrow_mut();
                    let now_ms = rt.now_ms();
                    if let Some((seq, _)) = rt
                        .hits
                        .notif_cards
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .copied()
                    {
                        rt.state.dismiss_notification(seq, now_ms);
                        true
                    } else {
                        false
                    }
                };
                if dismissed {
                    handle.wake();
                }
            });
        }
        area.add_controller(rclick);

        // Interactive click: collected dots, media controls, seek bar, hub controls, notification cards.
        let click = GestureClick::new();
        {
            let handle = surface_handle.clone();
            click.connect_pressed(move |_, _, x, y| {
                let mut media_action: Option<(MediaCmdCallback, MediaCommand)> = None;
                let mut hub_action: Option<(HubCmdCallback, HubCommand)> = None;
                let mut power_action: Option<(PowerActionCallback, PowerAction)> = None;
                let mut stop_rec_action: Option<StopRecordingCallback> = None;
                let mut ask_answer: Option<(ActivityAskResponder, String)> = None;
                let mut notif_action: Option<(NotifActionCallback, u32, String)> = None;
                {
                    let mut rt = handle.runtime.borrow_mut();
                    let now_ms = rt.now_ms();

                    // 0a. Active Recording Stop / Live Timer / Activity Ask controls in notch
                    if let Some((act_id, q_seq, action_id)) = rt
                        .hits
                        .activity_ask_btns
                        .iter()
                        .find(|(_, _, _, r)| r.contains(x, y))
                        .map(|(id, seq, act, _)| (id.clone(), *seq, act.clone()))
                    {
                        if rt.state.resolve_activity_question(&act_id, q_seq, now_ms)
                            && let Some(responder) =
                                rt.activity_ask_responders.remove(&(act_id, q_seq))
                        {
                            ask_answer = Some((responder, action_id));
                        }
                    } else if rt.hits.recording_stop_btn.is_some_and(|r| r.contains(x, y)) {
                        stop_rec_action = rt.on_stop_recording.clone();
                    } else if rt.hits.timer_pause_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.toggle_timer_pause(now_ms);
                    } else if rt.hits.timer_cancel_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.cancel_timer();
                    } else if let Some((act_id, _)) = rt
                        .hits
                        .secondary_activity
                        .as_ref()
                        .filter(|(_, r)| r.contains(x, y))
                        .cloned()
                    {
                        rt.state.promote_activity(&act_id, now_ms);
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
                            let needs_confirm = matches!(
                                act,
                                PowerAction::Logout | PowerAction::Reboot | PowerAction::PowerOff
                            );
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
                            let surf = rt.accent_cache.resolve(&app_name, &app_icon).surface;
                            rt.notif_icons.insert(new_seq, surf);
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
                    // 2b. Dedicated close (×) button on a notification card -> dismiss only
                    else if let Some((seq, _)) = rt
                        .hits
                        .notif_close_btns
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .copied()
                    {
                        rt.state.dismiss_notification(seq, now_ms);
                    }
                    // 2c. Interactive D-Bus action pill on a notification card
                    else if let Some((seq, dbus_id, key, _)) = rt
                        .hits
                        .notif_actions
                        .iter()
                        .find(|(_, _, _, r)| r.contains(x, y))
                        .cloned()
                    {
                        if let Some(id) = dbus_id
                            && let Some(cb) = rt.on_notif_action.clone()
                        {
                            notif_action = Some((cb, id, key));
                        }
                        rt.state.dismiss_notification(seq, now_ms);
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
                        let pct =
                            (((x - bar.x) / bar.w.max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u8;
                        rt.state.ambient_volume_percent = pct;
                        rt.state.ambient_volume_muted = false;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetVolume(pct)));
                        }
                    } else if let Some(bar) = rt.hits.hub_bl_bar
                        && bar.contains(x, y)
                    {
                        let pct =
                            (((x - bar.x) / bar.w.max(1.0)).clamp(0.02, 1.0) * 100.0).round() as u8;
                        rt.state.ambient_brightness_percent = pct;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetBrightness(pct)));
                        }
                    } else if rt.hits.hub_dnd_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.dnd_enabled = !rt.state.dnd_enabled;
                    } else if let Some((tab, _)) = rt
                        .hits
                        .hub_tab_btns
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .copied()
                    {
                        rt.state.idle_tab = tab;
                        if tab == IdleHubTab::Usage {
                            rt.sys_sampler.sample_if_stale();
                            rt.ai_usage_sampler.sample_if_stale();
                        }
                    } else if rt
                        .hits
                        .hub_history_clear_btn
                        .is_some_and(|r| r.contains(x, y))
                    {
                        rt.state.notification_history.clear();
                        rt.state.clear_collected();
                    } else if let Some((path, _)) = rt
                        .hits
                        .hub_history_items
                        .iter()
                        .find(|(_, r)| r.contains(x, y))
                        .cloned()
                    {
                        if let Some(p) = path {
                            open_notification_path(&p);
                        }
                    } else if rt.hits.hub_night_btn.is_some_and(|r| r.contains(x, y)) {
                        let next = !rt.state.night_light_enabled;
                        rt.state.night_light_enabled = next;
                        if let Some(cb) = rt.on_hub_cmd.clone() {
                            hub_action = Some((cb, HubCommand::SetNightLight(next)));
                        }
                    } else if rt.hits.hub_apps_btn.is_some_and(|r| r.contains(x, y)) {
                        rt.state.peek_open = false;
                        rt.state.peek_expanded = false;
                        rt.state.idle_tab = IdleHubTab::Now;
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
                        && rt
                            .hits
                            .hub_clock_style_btn
                            .is_some_and(|r| r.contains(x, y))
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
                    else if rt.state.peek_open && rt.hits.notch.is_some_and(|r| r.contains(x, y))
                    {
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
                if let Some((responder, action_id)) = ask_answer {
                    responder(action_id);
                }
                if let Some(cb) = stop_rec_action {
                    cb();
                }
                if let Some((cb, id, key)) = notif_action {
                    cb(id, key);
                }
                handle.wake();
            });
        }
        area.add_controller(click);

        // Keep the idle clock fresh when Dynamic Island is pinned always-visible (auto_hide = false).
        {
            let rt_clk = runtime.clone();
            let area_clk = area.clone();
            let win_clk = window.clone();
            glib::timeout_add_seconds_local(15, move || {
                let mut rt = rt_clk.borrow_mut();
                if !rt.notch_cfg.auto_hide && !rt.state.fullscreen_active {
                    if !rt.state.peek_open {
                        rt.state.peek_open = true;
                    }
                    drop(rt);
                    if win_clk.is_visible() {
                        area_clk.queue_draw();
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        if always_show_init {
            surface_handle.wake();
        }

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

    pub fn set_notification_action_handler(&self, handler: impl Fn(u32, String) + 'static) {
        self.runtime.borrow_mut().on_notif_action = Some(Rc::new(handler));
    }

    pub fn on_start_timer(&self, secs: u64, label: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.start_timer(secs, label, now);
        }
        self.wake();
    }

    pub fn set_fullscreen_active(&self, active: bool) {
        let (changed, auto_hide) = {
            let mut rt = self.runtime.borrow_mut();
            let prev = rt.state.fullscreen_active;
            rt.state.fullscreen_active = active;
            if active {
                rt.state.peek_open = false;
                rt.state.peek_expanded = false;
            } else if !rt.notch_cfg.auto_hide {
                rt.state.peek_open = true;
            }
            (prev != active, rt.notch_cfg.auto_hide)
        };
        if changed {
            set_layer_exclusive_zone(&self.window, if auto_hide || active { -1 } else { 48 });
            self.wake();
        }
    }

    pub fn on_cancel_timer(&self) {
        self.runtime.borrow_mut().state.cancel_timer();
        self.wake();
    }

    pub fn on_activity_start(
        &self,
        id: Option<String>,
        title: String,
        detail: Option<String>,
        progress: Option<u8>,
        ttl_secs: Option<u64>,
    ) -> Result<String, String> {
        let res = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state
                .start_activity(id, title, detail, progress, ttl_secs, now)
        };
        if res.is_ok() {
            self.wake();
        }
        res
    }

    pub fn on_activity_update(
        &self,
        id: &str,
        title: Option<String>,
        detail: Option<String>,
        progress: Option<u8>,
        ttl_secs: Option<u64>,
    ) -> Result<(), String> {
        let res = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state
                .update_activity(id, title, detail, progress, ttl_secs, now)
        };
        if res.is_ok() {
            self.wake();
        }
        res
    }

    pub fn on_activity_end(
        &self,
        id: &str,
        status: crate::model::LiveActivityStatus,
        detail: Option<String>,
    ) -> Result<(), String> {
        let res = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.end_activity(id, status, detail, now)
        };
        if res.is_ok() {
            self.wake();
        }
        res
    }

    pub fn on_activity_ask(
        &self,
        id: &str,
        question: String,
        actions: Vec<String>,
        timeout_secs: Option<u64>,
        on_answer: impl FnOnce(String) + 'static,
    ) -> Result<(String, u64, u64), String> {
        let res = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let out = rt
                .state
                .ask_activity(id, question, actions, timeout_secs, now);
            if let Ok((ref clean_id, q_seq, _)) = out {
                rt.activity_ask_responders
                    .retain(|(k_id, _), _| k_id != clean_id);
                rt.activity_ask_responders
                    .insert((clean_id.clone(), q_seq), Box::new(on_answer));
            }
            out
        };
        if res.is_ok() {
            self.wake();
        }
        res
    }

    pub fn cancel_activity_question(&self, id: &str, q_seq: u64) {
        let changed = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.activity_ask_responders.remove(&(id.to_string(), q_seq));
            rt.state.resolve_activity_question(id, q_seq, now)
        };
        if changed {
            self.wake();
        }
    }

    /// Expands the Dynamic Island into a secure AMOLED sudo password prompt.
    pub fn open_sudo_prompt(
        &self,
        title: String,
        command_preview: String,
        on_submit: impl Fn(String) + 'static,
    ) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.sudo_prompt = Some(SudoPromptState {
                title,
                command_preview,
                error: None,
                busy: false,
            });
            rt.state.power_menu_open = false;
            rt.state.peek_open = false;
            rt.state.peek_expanded = false;
            rt.state.idle_tab = IdleHubTab::Now;
            rt.on_sudo_submit = Some(Rc::new(on_submit));
        }
        set_layer_keyboard_mode(&self.window, LayerKeyboardPolicy::ExclusiveWhenOpen);
        self.sudo_entry.set_text("");
        self.sudo_entry.set_sensitive(true);
        self.sudo_ok.set_sensitive(true);
        self.sudo_box.set_visible(true);
        self.wake();
        let entry = self.sudo_entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    }

    /// Displays an authentication error, shakes the notch, and re-focuses the password field.
    pub fn set_sudo_error(&self, msg: String) {
        {
            let mut rt = self.runtime.borrow_mut();
            if let Some(ref mut p) = rt.state.sudo_prompt {
                p.busy = false;
                p.error = Some(msg);
            }
            rt.physics.trigger_charge_shake();
        }
        self.sudo_entry.set_text("");
        self.sudo_entry.set_sensitive(true);
        self.sudo_ok.set_sensitive(true);
        self.sudo_entry.grab_focus();
        self.wake();
    }

    /// Closes the sudo prompt cleanly and restores non-blocking keyboard mode.
    pub fn close_sudo_prompt(&self) {
        {
            let mut rt = self.runtime.borrow_mut();
            rt.state.sudo_prompt = None;
            rt.on_sudo_submit = None;
        }
        self.sudo_entry.set_text("");
        self.sudo_box.set_visible(false);
        set_layer_keyboard_mode(&self.window, LayerKeyboardPolicy::None);
        self.wake();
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
            rt.state.idle_tab = IdleHubTab::Now;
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
            if let Some(seq) = rt.state.push_notification_full(
                None,
                app_name,
                app_icon,
                summary,
                body,
                action_path,
                NotificationUrgency::Normal,
                -1,
                resolved.accent_rgb,
                now,
            ) {
                rt.notif_icons.insert(seq, resolved.surface);
            }
        }
        self.wake();
    }

    /// Handles a full freedesktop D-Bus notification (with `id`, `urgency`, `timeout_ms`,
    /// `desktop_entry`, and `image_path`), returning the resolved app accent RGB.
    pub fn on_incoming_notification(&self, n: IncomingNotification) -> (f64, f64, f64) {
        let accent = {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let resolved = rt.accent_cache.resolve_rich(
                &n.app_name,
                &n.app_icon,
                n.desktop_entry.as_deref(),
                n.image_path.as_deref(),
            );
            let accent = resolved.accent_rgb;
            if let Some(seq) = rt.state.push_notification_full(
                Some(n.id),
                n.app_name,
                n.app_icon,
                n.summary,
                n.body,
                None,
                n.urgency,
                n.timeout_ms,
                accent,
                now,
            ) {
                if let Some(toast) = rt.state.notifications.iter_mut().find(|t| t.seq == seq) {
                    toast.actions = n.actions;
                }
                rt.notif_icons.insert(seq, resolved.surface);
            }
            accent
        };
        self.wake();
        accent
    }

    /// Closes an active or collected notification by its D-Bus ID (`CloseNotification`).
    pub fn on_close_notification(&self, dbus_id: u32) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            rt.state.close_notification_by_dbus_id(dbus_id, now);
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

    /// Plays a simulated charging wave without altering the real ambient battery reading.
    pub fn preview_charging(&self, percent: u8, plugged: bool) {
        {
            let mut rt = self.runtime.borrow_mut();
            let now = rt.now_ms();
            let should_shake = rt.state.preview_charging(percent, plugged, now);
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
            rt.activity_ask_responders.clear();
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
        ACTIVE_NOTCH_CFG.with(|c| *c.borrow_mut() = cfg.notch.clone());
        rt.state.clock_style = ClockStyle::from_str_id(&cfg.notch.clock_style);
        if !cfg.notch.auto_hide {
            rt.state.peek_open = true;
        } else if !rt.state.hovered {
            rt.state.peek_open = false;
            rt.state.peek_expanded = false;
        }
        drop(rt);
        set_layer_exclusive_zone(&self.window, if cfg.notch.auto_hide { -1 } else { 48 });
        self.wake();
    }

    fn wake(&self) {
        let (should_show, auto_hide, fullscreen) = {
            let rt = self.runtime.borrow();
            (
                rt.state.is_active(),
                rt.notch_cfg.auto_hide,
                rt.state.fullscreen_active,
            )
        };
        if !self.window.is_visible() {
            if !should_show {
                // Never map/unmap the overlay when nothing is active (e.g. background MPRIS
                // updates during fullscreen video) or Wayland fires spurious pointer events.
                return;
            }
            self.window.present();
        }
        set_layer_exclusive_zone(&self.window, if auto_hide || fullscreen { -1 } else { 48 });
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
                let mut rt_guard = runtime.borrow_mut();
                let rt = &mut *rt_guard;
                let now_us = frame_clock.frame_time();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let now_ms = rt.epoch.elapsed().as_millis() as u64;
                rt.state.expire_at(now_ms);
                if !rt.activity_ask_responders.is_empty() {
                    let active_acts = &rt.state.activities;
                    rt.activity_ask_responders.retain(|(id, seq), _| {
                        active_acts.iter().any(|a| {
                            a.id == *id && a.question.as_ref().is_some_and(|q| q.seq == *seq)
                        })
                    });
                }
                if !rt.notif_icons.is_empty() {
                    let active_notifs = &rt.state.notifications;
                    rt.notif_icons
                        .retain(|seq, _| active_notifs.iter().any(|n| n.seq == *seq));
                }
                let anim = rt.anim_mode;
                let frame = rt.physics.step(&rt.state, now_ms, dt, anim);

                // Compute exact tight input region rects (notch + expanded notification cards).
                // Use target card width while expanded so wl_surface.set_input_region doesn't
                // churn 60-120x/sec during spring expand/contract animations!
                let cx = SURFACE_WIDTH as f64 * 0.5;
                let mut raw_rects: Vec<(i32, i32, i32, i32)> = Vec::with_capacity(6);
                if frame.notch_h >= 2.0 {
                    let nx = (cx - frame.notch_w * 0.5 - 14.0).floor().max(0.0) as i32;
                    let nw = (frame.notch_w + 28.0).ceil() as i32;
                    let nh = (frame.notch_h + 6.0).ceil() as i32;
                    raw_rects.push((nx, 0, nw, nh));
                    if frame.split_presence > 0.05 {
                        let notch_right = cx + frame.notch_w * 0.5;
                        let sx = (notch_right + SPLIT_BUBBLE_GAP * frame.split_presence - 4.0)
                            .floor()
                            .max(0.0) as i32;
                        let sw = (SPLIT_BUBBLE_W + 8.0).ceil() as i32;
                        let sh = (SPLIT_BUBBLE_H + 10.0).ceil() as i32;
                        raw_rects.push((sx, 0, sw, sh));
                    }
                }
                let mut hit_y = if frame.notch_h >= 4.0 {
                    frame.notch_h + 16.0
                } else {
                    18.0
                };
                for notif in &rt.state.notifications {
                    let phase = notif.phase(now_ms);
                    let card_h = notif.card_height();
                    if phase == NotificationPhase::Expanded {
                        let ix = (cx - crate::physics::NOTIF_CARD_W * 0.5).floor().max(0.0) as i32;
                        let iy = (hit_y - 6.0).floor().max(0.0) as i32;
                        let iw = crate::physics::NOTIF_CARD_W.ceil() as i32;
                        let ih = (card_h + 12.0).ceil() as i32;
                        raw_rects.push((ix, iy, iw, ih));
                    }
                    if phase != NotificationPhase::AbsorbingIntoNotch {
                        hit_y += card_h + 10.0;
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

fn in_notif_hover_bridge(hits: &HitRegions, x: f64, y: f64) -> bool {
    let Some(first) = hits.notif_cards.first().map(|(_, r)| *r) else {
        return false;
    };
    let top_y = hits.notch.map(|n| n.y + n.h).unwrap_or(first.y);
    let bottom_y = hits
        .notif_cards
        .iter()
        .map(|(_, r)| r.y + r.h)
        .fold(first.y + first.h, f64::max);
    x >= first.x && x <= first.x + first.w && y >= top_y && y <= bottom_y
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
    ai_usage: Option<&AiUsageSnapshot>,
    notif_icons: &std::collections::HashMap<u64, Option<cairo::ImageSurface>>,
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

    // 1. Dead-centered viscous droplet neck separating from & returning to either the active
    // notch (when active) or directly from the top screen bezel (when notch is idle).
    let anchor_top_y = if notch_h >= 4.0 {
        (notch_h - 2.5).max(0.0)
    } else {
        0.0
    };
    for item in &frame.notif_items {
        let Some(notif) = state.notifications.iter().find(|n| n.seq == item.seq) else {
            continue;
        };
        if item.w < 5.0 || item.h < 5.0 || item.surface_alpha <= 0.02 {
            continue;
        }
        let is_droplet_near_anchor = item.dot_fill > 0.45
            || matches!(
                item.phase,
                NotificationPhase::TearingOff
                    | NotificationPhase::ExpandResist
                    | NotificationPhase::AbsorbingIntoNotch
            );
        if is_droplet_near_anchor {
            let dot_cy = item.y + item.h * 0.5;
            let dist = (dot_cy - anchor_top_y).max(0.0);
            if dist < 44.0 {
                let neck_rgb = if notif.urgency == NotificationUrgency::Critical {
                    (1.0, 0.271, 0.227)
                } else {
                    notif.accent_rgb
                };
                draw_vertical_metaball(
                    cr,
                    cx,
                    anchor_top_y,
                    dot_cy,
                    item.w * 0.49,
                    neck_rgb,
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

        if let Some(ref sudo) = state.sudo_prompt {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_sudo_prompt_content(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                sudo,
                accent,
                content_alpha,
            );
        } else if state.power_menu_open {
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
        } else if let Some(activity) = state.active_question_activity()
            && let Some(ref question) = activity.question
        {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_activity_question_content(
                cr,
                notch_x,
                0.0,
                notch_w,
                notch_h,
                now_ms,
                activity,
                question,
                accent,
                content_alpha,
                pointer_xy,
                hits,
            );
        } else if state.has_split_activities()
            && let Some(activity) = state.primary_activity()
        {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_activity_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                now_ms,
                activity,
                frame.activity_expand,
                frame.activity_progress,
                accent,
                content_alpha,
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
        } else if let Some(ref timer) = state.timer {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_timer_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                now_ms,
                timer,
                accent,
                content_alpha,
                pointer_xy,
                hits,
            );
        } else if let Some(activity) = state.primary_activity() {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_activity_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                now_ms,
                activity,
                frame.activity_expand,
                frame.activity_progress,
                accent,
                content_alpha,
            );
        } else if let Some(media) = state.visible_media() {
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
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            draw_workspace_content(
                cr,
                notch_x,
                0.0,
                notch_w - dots_reserved_w,
                notch_h,
                ws.id,
                &ws.name,
                frame.ws_slide,
                accent,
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
                ai_usage,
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
            let dots_cy = if (state.visible_media().is_some() && frame.media_expand > 0.35)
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

        // 2b. Detached secondary split bubble when 2+ Live Activities are active.
        if frame.split_presence > 0.02
            && let Some(sec) = state.secondary_activity()
        {
            let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
            let extra_count = state.activities.len().saturating_sub(2);
            draw_split_activity_bubble(
                cr,
                notch_x + notch_w,
                notch_h,
                now_ms,
                sec,
                extra_count,
                frame.split_presence,
                frame.secondary_activity_progress,
                accent,
                frame.notch_alpha,
                pointer_xy,
                hits,
            );
        }
    }

    // 3. Dead-centered FIFO notification cards below the notch.
    for item in &frame.notif_items {
        let Some(notif) = state.notifications.iter().find(|n| n.seq == item.seq) else {
            continue;
        };
        if item.w < 5.0 || item.h < 5.0 || item.surface_alpha <= 0.02 {
            continue;
        }

        // Subpixel-smooth coordinates during spring motion; subtle 1.5px hover lift.
        let card_x = cx - item.w * 0.5;
        let card_y = item.y - item.hover * 1.5;
        let (ar, ag, ab) = if notif.urgency == NotificationUrgency::Critical {
            (1.0, 0.271, 0.227)
        } else {
            notif.accent_rgb
        };
        let sa = item.surface_alpha;
        let card_progress = (1.0 - item.dot_fill).clamp(0.0, 1.0);

        if item.w > 90.0 && item.phase == NotificationPhase::Expanded {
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

        let is_perfect_circle = (item.w - item.h).abs() < 0.75 && item.dot_fill > 0.85;
        if is_perfect_circle {
            // Render a mathematically perfect luminous bead with subtle depth & specular sheen.
            let r = item.w.min(item.h) * 0.5;
            let cy = card_y + item.h * 0.5;

            let halo = cairo::RadialGradient::new(cx, cy, r * 0.5, cx, cy, r * 1.9);
            halo.add_color_stop_rgba(0.0, ar, ag, ab, 0.28 * sa);
            halo.add_color_stop_rgba(1.0, ar, ag, ab, 0.0);
            let _ = cr.set_source(&halo);
            cr.arc(cx, cy, r * 1.9, 0.0, 2.0 * PI);
            let _ = cr.fill();

            cr.arc(cx, cy, r, 0.0, 2.0 * PI);
            cr.set_source_rgba(ar, ag, ab, sa);
            let _ = cr.fill();

            // Subtle top-left glass specular highlight on the sphere.
            let spec = cairo::RadialGradient::new(cx - r * 0.28, cy - r * 0.30, 0.5, cx, cy, r);
            spec.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.36 * sa);
            spec.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.0);
            spec.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.16 * sa);
            let _ = cr.set_source(&spec);
            cr.arc(cx, cy, r, 0.0, 2.0 * PI);
            let _ = cr.fill();

            cr.restore().ok();
            continue;
        }

        // Single lightweight drop shadow pass (avoids double full-card alpha blend on CPU Cairo).
        if card_progress > 0.20 {
            let sh_a = card_progress * sa;
            rounded_rect_path(
                cr,
                card_x - 1.5,
                card_y + 4.5,
                item.w + 3.0,
                item.h + 2.5,
                item.radius + 2.0,
            );
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.30 * sh_a);
            let _ = cr.fill();
        }

        // Smooth blend from vibrant droplet color to deep OLED obsidian glass.
        let base_r = 0.042 + 0.015 * item.hover;
        let base_g = 0.042 + 0.015 * item.hover;
        let base_b = 0.056 + 0.018 * item.hover;
        let bg_r = base_r * card_progress + ar * item.dot_fill;
        let bg_g = base_g * card_progress + ag * item.dot_fill;
        let bg_b = base_b * card_progress + ab * item.dot_fill;

        rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
        cr.set_source_rgba(bg_r, bg_g, bg_b, 0.96 * sa);
        let _ = cr.fill();

        // Fast, crisp OLED glass accents (zero per-pixel CPU gradients during 120fps morphs).
        if card_progress > 0.15 {
            cr.save().ok();
            rounded_rect_path(cr, card_x, card_y, item.w, item.h, item.radius);
            cr.clip();

            // Subtle top glass specular strip + soft icon backing tint.
            cr.rectangle(card_x, card_y, item.w, 1.5);
            cr.set_source_rgba(
                1.0,
                1.0,
                1.0,
                (0.065 + 0.03 * item.hover) * card_progress * sa,
            );
            let _ = cr.fill();

            if item.content_alpha > 0.03 && item.w > 150.0 && item.h > 42.0 {
                // Use pure integer-friendly vertical slide instead of fractional cr.scale()
                // so Cairo hits its cached glyph atlas at 100% speed on every frame!
                let slide_y = (1.0 - item.content_alpha) * 3.5;
                let icon_surf = notif_icons.get(&notif.seq).and_then(|o| o.as_ref());
                draw_notification_content(
                    cr,
                    card_x,
                    card_y + slide_y,
                    item.w,
                    item.h,
                    now_ms,
                    notif,
                    (ar, ag, ab),
                    icon_surf,
                    item.hover,
                    pointer_xy,
                    item.content_alpha * sa,
                    hits,
                );
            }

            // Sleek slim expiry progress bar along the bottom inner edge.
            let rem = notif.remaining_ratio(now_ms);
            if rem > 0.005 && item.content_alpha > 0.25 {
                let bar_inset = 16.0;
                let bar_full_w = (item.w - bar_inset * 2.0).max(0.0);
                let bar_w = bar_full_w * rem;
                let bar_y = card_y + item.h - 2.6;
                pill_path(cr, card_x + bar_inset, bar_y, bar_w.max(2.0), 2.0);
                let bar_alpha = if notif.paused_remaining_ms.is_some() {
                    0.55
                } else {
                    0.38
                };
                cr.set_source_rgba(ar, ag, ab, bar_alpha * item.content_alpha * sa);
                let _ = cr.fill();
            }

            cr.restore().ok();

            // Crisp 1px inner glass rim border (brightens smoothly on hover; crimson for critical).
            rounded_rect_path(
                cr,
                card_x + 0.5,
                card_y + 0.5,
                item.w - 1.0,
                item.h - 1.0,
                (item.radius - 0.5).max(1.0),
            );
            if notif.urgency == NotificationUrgency::Critical {
                cr.set_source_rgba(
                    1.0,
                    0.32,
                    0.28,
                    (0.48 + 0.28 * item.hover) * card_progress * sa,
                );
            } else {
                let rim_r = 1.0 - (1.0 - ar) * (0.28 * item.hover);
                let rim_g = 1.0 - (1.0 - ag) * (0.28 * item.hover);
                let rim_b = 1.0 - (1.0 - ab) * (0.28 * item.hover);
                cr.set_source_rgba(
                    rim_r,
                    rim_g,
                    rim_b,
                    (0.11 + 0.14 * item.hover) * card_progress * sa,
                );
            }
            cr.set_line_width(1.0);
            let _ = cr.stroke();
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
    let actions_w = (w - pad_x * 2.0 - close_sz - close_gap).max(200.0);
    let btn_w = ((actions_w - gap * 4.0) / 5.0).floor();

    let items: [(PowerAction, &str); 5] = [
        (PowerAction::Lock, "Lock"),
        (PowerAction::Logout, "Log Out"),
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
            (
                fg_r,
                fg_g,
                fg_b,
                if armed || hov { fg_a } else { 0.72 * alpha },
            ),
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
        (
            0.86,
            0.87,
            0.90,
            (if close_hov { 1.0 } else { 0.75 }) * alpha,
        ),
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
        PowerAction::Logout => {
            // Minimal door bracket on left + exit arrow pointing right
            cr.move_to(cx - 1.0, cy - 5.8);
            cr.line_to(cx - 5.5, cy - 5.8);
            cr.line_to(cx - 5.5, cy + 5.8);
            cr.line_to(cx - 1.0, cy + 5.8);
            let _ = cr.stroke();
            cr.move_to(cx - 1.2, cy);
            cr.line_to(cx + 6.0, cy);
            cr.move_to(cx + 3.0, cy - 3.2);
            cr.line_to(cx + 6.2, cy);
            cr.line_to(cx + 3.0, cy + 3.2);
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
    let expanded_media = state.visible_media().is_some() && frame.media_expand > 0.35;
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
    let want_timer = if state.timer.is_some() { 136.0 } else { 0.0 };
    let want_activity = if state.primary_activity().is_some() {
        168.0
    } else {
        0.0
    };
    let want_media = if state.visible_media().is_some() {
        (avail_w - want_ws - want_charge - want_osd - want_rec - want_timer - want_activity)
            .max(160.0)
    } else {
        0.0
    };
    let want_sum =
        (want_ws + want_media + want_charge + want_osd + want_rec + want_timer + want_activity)
            .max(1.0);
    let scale = (avail_w / want_sum).min(1.0);

    let ws_w = want_ws * scale;
    let media_w = want_media * scale;
    let charge_w = want_charge * scale;
    let osd_w = want_osd * scale;
    let rec_w = want_rec * scale;
    let timer_w = want_timer * scale;
    let activity_w = want_activity * scale;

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

    if let Some(ref timer) = state.timer {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
        draw_timer_content(
            cr, cur_x, y, timer_w, row_h, now_ms, timer, accent, alpha, pointer_xy, hits,
        );
        cur_x += timer_w;
        drew_any = true;
    }

    if let Some(activity) = state.primary_activity() {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
        draw_activity_content(
            cr,
            cur_x,
            y,
            activity_w,
            row_h,
            now_ms,
            activity,
            0.0,
            frame.activity_progress,
            accent,
            alpha,
        );
        cur_x += activity_w;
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

    if let Some(media) = state.visible_media() {
        if drew_any {
            draw_slot_divider(cr, cur_x, y, row_h, alpha);
        }
        draw_media_header_row(cr, cur_x, y, media_w, row_h, media, frame, 0.0, cache);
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
    if let Some(media) = state.visible_media()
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
    let badge = (h - 18.0).clamp(22.0, 28.0);
    let bx = x + (w - badge) * 0.5;
    let by = y + (h - badge) * 0.5;
    rounded_rect_path(cr, bx, by, badge, badge, 9.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12 * alpha);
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
        "Inter Bold 9.5",
        pango::Alignment::Center,
        (0.96, 0.96, 0.99, alpha),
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
    ws_slide: f64,
    _accent: (f64, f64, f64),
    expanded: bool,
    alpha: f64,
) {
    let cy = y + h * 0.5;
    let badge_text = if id > 0 {
        id.to_string()
    } else {
        name.chars()
            .next()
            .map(|c| c.to_string())
            .unwrap_or_else(|| "·".into())
    };

    // Minimal Apple monochrome numeral on the left (no colored box, no border clutter).
    draw_pango_label_centered_y(
        cr,
        &badge_text,
        x + 15.0,
        cy,
        18.0,
        "Inter SemiBold 9.5",
        pango::Alignment::Left,
        (0.95, 0.95, 0.97, 0.94 * alpha),
    );

    // Subtle vertical hairline separator.
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * alpha);
    cr.set_line_width(1.0);
    cr.move_to(x + 34.5, cy - 6.0);
    cr.line_to(x + 34.5, cy + 6.0);
    let _ = cr.stroke();

    // iOS-style minimal monochrome page-control dots: 5px inactive dots, 16px pure-white active capsule.
    let count = id.clamp(4, 6) as usize;
    let dot_d = 5.0;
    let active_w = 16.0;
    let gap = 5.5;
    let mut widths = [dot_d; 6];
    let mut total_dots_w = 0.0;
    for (i, slot_w) in widths.iter_mut().enumerate().take(count) {
        let dist = ((i as f64 + 1.0) - ws_slide).abs();
        let active_t = (1.0 - dist).clamp(0.0, 1.0);
        let smooth_t = active_t * active_t * (3.0 - 2.0 * active_t);
        *slot_w = dot_d + (active_w - dot_d) * smooth_t;
        total_dots_w += *slot_w;
        if i + 1 < count {
            total_dots_w += gap;
        }
    }

    let has_custom_name = !name.trim().is_empty() && name.trim() != badge_text;
    let right_area_x = x + 44.0;
    let right_area_w = (x + w - 16.0 - right_area_x).max(20.0);

    if (expanded || has_custom_name) && right_area_w > total_dots_w + 42.0 {
        let label = if has_custom_name {
            name.trim().to_string()
        } else {
            format!("Desktop {badge_text}")
        };
        let label_w = (right_area_w - total_dots_w - 8.0).max(32.0);
        draw_pango_label_centered_y(
            cr,
            &label,
            right_area_x,
            cy,
            label_w,
            "Inter Medium 8.8",
            pango::Alignment::Left,
            (0.72, 0.73, 0.77, alpha),
        );
        let mut dx = x + w - 16.0 - total_dots_w;
        for (i, &pw) in widths.iter().enumerate().take(count) {
            let dist = ((i as f64 + 1.0) - ws_slide).abs();
            let active_t = (1.0 - dist).clamp(0.0, 1.0);
            pill_path(cr, dx, cy - dot_d * 0.5, pw, dot_d);
            let a = (0.22 + 0.74 * active_t) * alpha;
            cr.set_source_rgba(1.0, 1.0, 1.0, a);
            let _ = cr.fill();
            dx += pw + gap;
        }
    } else {
        let mut dx = right_area_x + ((right_area_w - total_dots_w) * 0.5).max(0.0);
        for (i, &pw) in widths.iter().enumerate().take(count) {
            let dist = ((i as f64 + 1.0) - ws_slide).abs();
            let active_t = (1.0 - dist).clamp(0.0, 1.0);
            pill_path(cr, dx, cy - dot_d * 0.5, pw, dot_d);
            let a = (0.22 + 0.74 * active_t) * alpha;
            cr.set_source_rgba(1.0, 1.0, 1.0, a);
            let _ = cr.fill();
            dx += pw + gap;
        }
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
    let alpha = frame.notch_alpha;

    // Soft ambient glow radiating slightly ahead of the liquid wave into the dark side.
    if frame.charge_fill > 0.02 && frame.charge_fill < 0.99 {
        let bloom_r = (w * 0.34).max(52.0);
        let bloom = cairo::RadialGradient::new(
            fill_x.clamp(x + 8.0, x + w - 8.0),
            y + h * 0.5,
            1.0,
            fill_x.clamp(x + 8.0, x + w - 8.0),
            y + h * 0.5,
            bloom_r,
        );
        bloom.add_color_stop_rgba(0.0, r, g, b, 0.34 * alpha);
        bloom.add_color_stop_rgba(0.6, r, g, b, 0.10 * alpha);
        bloom.add_color_stop_rgba(1.0, r, g, b, 0.0);
        let _ = cr.set_source(&bloom);
        cr.rectangle(x, y, w, h);
        let _ = cr.fill();
    }

    // Pure liquid wave fill.
    cr.set_source_rgba(r, g, b, alpha);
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

    // Soft luminous glow along the liquid wave crest.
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
        cr.set_source_rgba(r, g, b, 0.34 * alpha);
        cr.set_line_width(9.0);
        let _ = cr.stroke_preserve();
        cr.set_source_rgba(
            (r + 0.35).min(1.0),
            (g + 0.35).min(1.0),
            (b + 0.35).min(1.0),
            0.62 * alpha,
        );
        cr.set_line_width(1.8);
        let _ = cr.stroke();
    }

    // Direct clean label with subtle drop shadow (no inner black bar).
    let cy = y + h * 0.5;
    draw_pango_label_centered_y(
        cr,
        message,
        x + 12.0,
        cy + 1.0,
        (w - 24.0).max(20.0),
        "Inter SemiBold 9.5",
        pango::Alignment::Center,
        (0.0, 0.0, 0.0, 0.45 * alpha),
    );
    draw_pango_label_centered_y(
        cr,
        message,
        x + 12.0,
        cy,
        (w - 24.0).max(20.0),
        "Inter SemiBold 9.5",
        pango::Alignment::Center,
        (0.99, 0.99, 1.0, alpha),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_notification_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    notif: &NotificationToast,
    accent_rgb: (f64, f64, f64),
    icon_surface: Option<&cairo::ImageSurface>,
    hover: f64,
    pointer_xy: Option<(f64, f64)>,
    alpha: f64,
    hits: &mut HitRegions,
) {
    // Sleek vertical app-accent bar on the far left for instant visual identity.
    let bar_h = (h - 24.0).max(16.0);
    pill_path(cr, x + 5.5, y + (h - bar_h) * 0.5, 2.8, bar_h);
    cr.set_source_rgba(
        accent_rgb.0,
        accent_rgb.1,
        accent_rgb.2,
        (0.82 + 0.18 * hover) * alpha,
    );
    let _ = cr.fill();

    // Real app icon rendered from pre-cached Cairo ImageSurface in a rounded squircle.
    let actions_h = if notif.actions.is_empty() { 0.0 } else { 28.0 };
    let body_h = (h - actions_h).max(46.0);
    let icon_size = 40.0;
    let ix = x + 15.0;
    let iy = y + (body_h - icon_size) * 0.5;
    if let Some(surf) = icon_surface {
        draw_rounded_surface(cr, surf, ix, iy, icon_size, icon_size, 11.0, alpha);
    } else {
        rounded_rect_path(cr, ix, iy, icon_size, icon_size, 11.0);
        cr.set_source_rgba(accent_rgb.0, accent_rgb.1, accent_rgb.2, 0.90 * alpha);
        let _ = cr.fill();
        let initial = notif
            .app_name
            .trim()
            .chars()
            .next()
            .or_else(|| notif.summary.trim().chars().next())
            .unwrap_or('•')
            .to_ascii_uppercase()
            .to_string();
        draw_pango_label_centered_y(
            cr,
            &initial,
            ix,
            iy + icon_size * 0.5,
            icon_size,
            "Inter Bold 12.5",
            pango::Alignment::Center,
            (0.02, 0.02, 0.04, alpha),
        );
    }

    let text_x = ix + icon_size + 12.0;
    let right_pad = 14.0;
    let max_w = (w - (text_x - x) - right_pad).max(20.0);
    let clean_app = notif.app_name.trim();
    let summary = notif.summary.trim();
    let body = notif.body.trim();
    let has_app = !clean_app.is_empty() && !clean_app.eq_ignore_ascii_case(summary);
    let age_label = format_relative_age(now_ms.saturating_sub(notif.received_at_ms));
    let is_critical = notif.urgency == NotificationUrgency::Critical;

    // Top-right zone: live relative timestamp crossfades smoothly into a circular × close button on hover.
    let close_sz = 19.0;
    let close_x = x + w - right_pad - close_sz;
    let close_y = y + 8.5;
    if hover > 0.15 {
        let close_rect = RectF {
            x: close_x - 3.0,
            y: close_y - 3.0,
            w: close_sz + 6.0,
            h: close_sz + 6.0,
        };
        let close_hov = pointer_xy.is_some_and(|(px, py)| close_rect.contains(px, py));
        hits.notif_close_btns.push((notif.seq, close_rect));
        pill_path(cr, close_x, close_y, close_sz, close_sz);
        cr.set_source_rgba(
            1.0,
            1.0,
            1.0,
            (if close_hov { 0.24 } else { 0.12 }) * hover * alpha,
        );
        let _ = cr.fill();
        draw_pango_label_centered_y(
            cr,
            "×",
            close_x,
            close_y + close_sz * 0.5 - 0.5,
            close_sz,
            "Inter SemiBold 10",
            pango::Alignment::Center,
            (0.92, 0.92, 0.96, hover * alpha),
        );
    }

    let age_alpha = (1.0 - hover * 1.15).clamp(0.0, 1.0) * alpha;
    let app_rgba = (
        (accent_rgb.0 * 0.65 + 0.35).min(1.0),
        (accent_rgb.1 * 0.65 + 0.35).min(1.0),
        (accent_rgb.2 * 0.65 + 0.35).min(1.0),
        0.92 * alpha,
    );

    if body.is_empty() {
        if has_app {
            let header_label = if is_critical {
                format!("{clean_app} · URGENT")
            } else {
                clean_app.to_string()
            };
            draw_pango_text(
                cr,
                &header_label,
                text_x,
                y + 13.0,
                max_w - 36.0,
                "Inter SemiBold 7.8",
                pango::Alignment::Left,
                app_rgba,
            );
            if age_alpha > 0.02 {
                draw_pango_text(
                    cr,
                    &age_label,
                    text_x + max_w - 34.0,
                    y + 13.0,
                    34.0,
                    "Inter Medium 7.5",
                    pango::Alignment::Right,
                    (0.54, 0.54, 0.60, age_alpha),
                );
            }
            draw_pango_text(
                cr,
                summary,
                text_x,
                y + 30.0,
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
                max_w - 28.0,
                "Inter SemiBold 10",
                pango::Alignment::Left,
                (0.97, 0.97, 0.99, alpha),
            );
            if age_alpha > 0.02 {
                draw_pango_text(
                    cr,
                    &age_label,
                    text_x + max_w - 34.0,
                    y + 11.0,
                    34.0,
                    "Inter Medium 7.5",
                    pango::Alignment::Right,
                    (0.54, 0.54, 0.60, age_alpha),
                );
            }
        }
    } else if has_app {
        let header_label = if is_critical {
            format!("{clean_app} · URGENT")
        } else {
            clean_app.to_string()
        };
        draw_pango_text(
            cr,
            &header_label,
            text_x,
            y + 8.5,
            max_w - 36.0,
            "Inter SemiBold 7.5",
            pango::Alignment::Left,
            app_rgba,
        );
        if age_alpha > 0.02 {
            draw_pango_text(
                cr,
                &age_label,
                text_x + max_w - 34.0,
                y + 8.5,
                34.0,
                "Inter Medium 7.3",
                pango::Alignment::Right,
                (0.54, 0.54, 0.60, age_alpha),
            );
        }
        draw_pango_text(
            cr,
            summary,
            text_x,
            y + 22.0,
            max_w - if hover > 0.15 { 18.0 } else { 0.0 },
            "Inter SemiBold 9.5",
            pango::Alignment::Left,
            (0.97, 0.97, 0.99, alpha),
        );
        let max_lines = if body_h >= 76.0 { 2 } else { 1 };
        draw_pango_body_wrapped(
            cr,
            body,
            text_x,
            y + 39.5,
            max_w,
            max_lines,
            "Inter Regular 8.5",
            (0.72, 0.72, 0.78, alpha),
        );
    } else {
        draw_pango_text(
            cr,
            summary,
            text_x,
            y + 11.5,
            max_w - 36.0,
            "Inter SemiBold 9.8",
            pango::Alignment::Left,
            (0.97, 0.97, 0.99, alpha),
        );
        if age_alpha > 0.02 {
            draw_pango_text(
                cr,
                &age_label,
                text_x + max_w - 34.0,
                y + 12.0,
                34.0,
                "Inter Medium 7.4",
                pango::Alignment::Right,
                (0.54, 0.54, 0.60, age_alpha),
            );
        }
        let max_lines = if body_h >= 76.0 { 2 } else { 1 };
        draw_pango_body_wrapped(
            cr,
            body,
            text_x,
            y + 32.0,
            max_w,
            max_lines,
            "Inter Regular 8.6",
            (0.72, 0.72, 0.78, alpha),
        );
    }

    // Interactive D-Bus notification action buttons along the bottom of the card.
    if !notif.actions.is_empty() {
        let count = notif.actions.len().min(3);
        let btn_h = 22.0;
        let btn_y = y + h - btn_h - 8.0;
        let btn_gap = 6.0;
        let row_x = text_x;
        let row_w = max_w;
        let btn_w = ((row_w - btn_gap * (count as f64 - 1.0)) / count as f64).max(44.0);
        for (idx, (key, label)) in notif.actions.iter().take(count).enumerate() {
            let bx = row_x + idx as f64 * (btn_w + btn_gap);
            let rect = RectF {
                x: bx,
                y: btn_y,
                w: btn_w,
                h: btn_h,
            };
            let hov = pointer_xy.is_some_and(|(px, py)| rect.contains(px, py));
            if let Some(dbus_id) = notif.dbus_id {
                hits.notif_actions
                    .push((notif.seq, Some(dbus_id), key.clone(), rect));
            }
            pill_path(cr, bx, btn_y, btn_w, btn_h);
            if idx == 0 {
                cr.set_source_rgba(
                    accent_rgb.0,
                    accent_rgb.1,
                    accent_rgb.2,
                    (if hov { 0.36 } else { 0.22 }) * alpha,
                );
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, (if hov { 0.18 } else { 0.09 }) * alpha);
            }
            let _ = cr.fill();
            draw_pango_label_centered_y(
                cr,
                label,
                bx + 6.0,
                btn_y + btn_h * 0.5,
                (btn_w - 12.0).max(16.0),
                "Inter SemiBold 8.2",
                pango::Alignment::Center,
                (0.96, 0.97, 1.0, alpha),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_activity_question_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    activity: &crate::model::LiveActivity,
    question: &crate::model::ActivityQuestion,
    _accent: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 || w < 120.0 || h < 68.0 {
        return;
    }

    let pad_x = 18.0;
    let inner_w = (w - pad_x * 2.0).max(80.0);

    // Header row: minimal monochrome source label + subtle countdown.
    let header_cy = y + 17.0;
    let rem_str = format!("{}s", question.remaining_secs(now_ms));
    let rem_w = 38.0;
    draw_pango_label_centered_y(
        cr,
        &activity.title,
        x + pad_x,
        header_cy,
        (inner_w - rem_w - 8.0).max(40.0),
        "Inter Medium 8.8",
        pango::Alignment::Left,
        (1.0, 1.0, 1.0, 0.46 * alpha),
    );
    draw_pango_label_centered_y(
        cr,
        &rem_str,
        x + w - pad_x - rem_w,
        header_cy,
        rem_w,
        "Inter Medium 8.5",
        pango::Alignment::Right,
        (1.0, 1.0, 1.0, 0.34 * alpha),
    );

    // Plain-text question prompt (never parsed as markup).
    draw_pango_text(
        cr,
        &question.prompt,
        x + pad_x,
        y + 28.0,
        inner_w,
        "Inter Medium 11",
        pango::Alignment::Left,
        (0.98, 0.98, 0.99, alpha),
    );

    // Compact right-aligned Apple-minimal pill buttons (secondary left, primary right).
    let n = question.actions.len().max(1);
    let gap = 7.0;
    let btn_h = 27.0;
    let btn_y = y + h - btn_h - 11.0;

    let max_each = ((inner_w - gap * (n.saturating_sub(1) as f64)) / (n as f64)).max(54.0);
    let widths: Vec<f64> = question
        .actions
        .iter()
        .map(|a| {
            let est = 28.0 + (a.chars().count() as f64) * 6.8;
            est.clamp(68.0, max_each.min(116.0))
        })
        .collect();
    let total_w: f64 = widths.iter().sum::<f64>() + gap * (n.saturating_sub(1) as f64);
    let mut cur_x = x + w - pad_x - total_w;

    // Primary (index 0) sits on the right in standard macOS/iOS order; secondary/cancel to its left.
    for (idx, (action_id, &btn_w)) in question.actions.iter().zip(widths.iter()).enumerate().rev() {
        let rect = RectF {
            x: cur_x,
            y: btn_y,
            w: btn_w,
            h: btn_h,
        };
        hits.activity_ask_btns
            .push((activity.id.clone(), question.seq, action_id.clone(), rect));

        let hovered = pointer_xy.is_some_and(|(px, py)| rect.contains(px, py));
        let lower = action_id.to_ascii_lowercase();
        let is_destructive = matches!(
            lower.as_str(),
            "deny" | "reject" | "cancel" | "no" | "abort" | "delete" | "stop"
        );
        let is_primary = idx == 0 && !is_destructive;

        let mut chars = action_id.chars();
        let display_label = match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            None => action_id.clone(),
        };

        cr.save().ok();
        pill_path(cr, cur_x, btn_y, btn_w, btn_h);
        if is_primary {
            let v = if hovered { 0.88 } else { 0.97 };
            cr.set_source_rgba(v, v, v, alpha);
            let _ = cr.fill();
        } else {
            let fill_a = if hovered { 0.20 } else { 0.11 };
            cr.set_source_rgba(1.0, 1.0, 1.0, fill_a * alpha);
            let _ = cr.fill();
        }
        cr.restore().ok();

        let label_rgba = if is_primary {
            (0.03, 0.03, 0.04, alpha)
        } else if is_destructive && hovered {
            (1.0, 0.36, 0.32, alpha)
        } else {
            (0.92, 0.92, 0.94, alpha)
        };
        draw_pango_label_centered_y(
            cr,
            &display_label,
            cur_x + 6.0,
            btn_y + btn_h * 0.5,
            (btn_w - 12.0).max(24.0),
            "Inter SemiBold 9.5",
            pango::Alignment::Center,
            label_rgba,
        );

        cur_x += btn_w + gap;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_split_activity_bubble(
    cr: &cairo::Context,
    notch_right_x: f64,
    notch_h: f64,
    now_ms: u64,
    activity: &crate::model::LiveActivity,
    extra_count: usize,
    split_presence: f64,
    smooth_progress: f64,
    accent: (f64, f64, f64),
    notch_alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    let p = split_presence.clamp(0.0, 1.0);
    let alpha = p * notch_alpha;
    if alpha <= 0.02 {
        return;
    }

    let bw = SPLIT_BUBBLE_W * (0.45 + 0.55 * p);
    let bh = SPLIT_BUBBLE_H.min(notch_h.max(34.0));
    let by = ((notch_h.min(46.0) - bh) * 0.5).max(3.0);
    let bx = (notch_right_x - bw * (1.0 - p) + SPLIT_BUBBLE_GAP * p).round();

    let rect = RectF {
        x: bx,
        y: by,
        w: bw,
        h: bh,
    };
    let hovered = pointer_xy.is_some_and(|(px, py)| rect.contains(px, py));
    if p > 0.35 {
        hits.secondary_activity = Some((activity.id.clone(), rect));
    }

    // Subtle horizontal metaball neck while separating from / merging back into the main notch.
    if p > 0.05 && p < 0.88 {
        let bridge_strength = (1.0 - ((p - 0.35).abs() / 0.53).min(1.0)).max(0.0);
        if bridge_strength > 0.02 {
            let cy = by + bh * 0.5;
            let neck_h = (bh * 0.42 * bridge_strength).max(4.0);
            let x0 = notch_right_x - 8.0;
            let x1 = bx + 10.0;
            if x1 > x0 {
                cr.save().ok();
                cr.move_to(x0, cy - neck_h);
                cr.curve_to(
                    (x0 + x1) * 0.5,
                    cy - neck_h * 0.45,
                    (x0 + x1) * 0.5,
                    cy - neck_h * 0.45,
                    x1,
                    cy - neck_h,
                );
                cr.line_to(x1, cy + neck_h);
                cr.curve_to(
                    (x0 + x1) * 0.5,
                    cy + neck_h * 0.45,
                    (x0 + x1) * 0.5,
                    cy + neck_h * 0.45,
                    x0,
                    cy + neck_h,
                );
                cr.close_path();
                cr.set_source_rgba(0.0, 0.0, 0.0, notch_alpha);
                let _ = cr.fill();
                cr.restore().ok();
            }
        }
    }

    // Detached AMOLED black pill bubble.
    cr.save().ok();
    pill_path(cr, bx, by, bw, bh);
    cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
    let _ = cr.fill();

    // Crisp hairline border (brightens slightly on hover to invite click-to-swap).
    pill_path(cr, bx + 0.5, by + 0.5, bw - 1.0, bh - 1.0);
    cr.set_line_width(1.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, (if hovered { 0.24 } else { 0.10 }) * alpha);
    let _ = cr.stroke();

    pill_path(cr, bx, by, bw, bh);
    cr.clip();

    let status_rgb = match activity.status {
        crate::model::LiveActivityStatus::Running => accent,
        crate::model::LiveActivityStatus::Success => (0.196, 0.843, 0.294),
        crate::model::LiveActivityStatus::Failure => (1.0, 0.271, 0.227),
    };

    let cy = by + bh * 0.5;
    let ring_r = 7.5;
    let ring_cx = bx + 18.0;

    // Progress ring / status icon.
    cr.save().ok();
    match activity.status {
        crate::model::LiveActivityStatus::Running => {
            cr.set_line_width(2.0);
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 * alpha);
            let _ = cr.stroke();
            cr.set_line_cap(cairo::LineCap::Round);
            if activity.progress.is_some() {
                let start_a = -PI * 0.5;
                let sweep = 2.0 * PI * smooth_progress.clamp(0.0, 1.0);
                cr.arc(ring_cx, cy, ring_r, start_a, start_a + sweep.max(0.12));
            } else {
                let spin = (now_ms as f64 / 1000.0) * 3.4;
                cr.arc(ring_cx, cy, ring_r, spin, spin + PI * 0.85);
            }
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            let _ = cr.stroke();
        }
        crate::model::LiveActivityStatus::Success => {
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.22 * alpha);
            let _ = cr.fill();
            cr.set_line_width(1.8);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            cr.move_to(ring_cx - 3.0, cy + 0.2);
            cr.line_to(ring_cx - 0.8, cy + 2.5);
            cr.line_to(ring_cx + 3.4, cy - 2.4);
            let _ = cr.stroke();
        }
        crate::model::LiveActivityStatus::Failure => {
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.22 * alpha);
            let _ = cr.fill();
            cr.set_line_width(1.8);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            cr.move_to(ring_cx - 2.6, cy - 2.6);
            cr.line_to(ring_cx + 2.6, cy + 2.6);
            cr.move_to(ring_cx + 2.6, cy - 2.6);
            cr.line_to(ring_cx - 2.6, cy + 2.6);
            let _ = cr.stroke();
        }
    }
    cr.restore().ok();

    let content_alpha = ((p - 0.30) / 0.70).clamp(0.0, 1.0) * notch_alpha;
    if content_alpha > 0.02 {
        let right_txt = if extra_count > 0 {
            format!("+{extra_count}")
        } else if let Some(pct) = activity.progress {
            format!("{pct}%")
        } else {
            match activity.status {
                crate::model::LiveActivityStatus::Success => "✓".into(),
                crate::model::LiveActivityStatus::Failure => "×".into(),
                crate::model::LiveActivityStatus::Running => {
                    format!("{}s", activity.elapsed_secs(now_ms))
                }
            }
        };
        let badge_w = 34.0;
        let text_x = ring_cx + ring_r + 8.0;
        let title_w = (bw - (text_x - bx) - badge_w - 10.0).max(20.0);
        draw_pango_label_centered_y(
            cr,
            &activity.title,
            text_x,
            cy,
            title_w,
            "Inter Medium 9.2",
            pango::Alignment::Left,
            (0.95, 0.97, 1.0, content_alpha),
        );
        draw_pango_label_centered_y(
            cr,
            &right_txt,
            bx + bw - badge_w - 10.0,
            cy,
            badge_w,
            "Inter Bold 8.8",
            pango::Alignment::Right,
            (0.74, 0.78, 0.86, content_alpha),
        );
    }

    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_activity_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    activity: &crate::model::LiveActivity,
    expand: f64,
    smooth_progress: f64,
    accent: (f64, f64, f64),
    alpha: f64,
) {
    if alpha <= 0.02 || w < 64.0 {
        return;
    }

    let status_rgb = match activity.status {
        crate::model::LiveActivityStatus::Running => accent,
        crate::model::LiveActivityStatus::Success => (0.196, 0.843, 0.294), // #32D74B
        crate::model::LiveActivityStatus::Failure => (1.0, 0.271, 0.227),   // #FF453A
    };

    let elapsed_secs = activity.elapsed_secs(now_ms);
    let right_badge = match activity.status {
        crate::model::LiveActivityStatus::Success => "Done".to_string(),
        crate::model::LiveActivityStatus::Failure => "Failed".to_string(),
        crate::model::LiveActivityStatus::Running => {
            if let Some(pct) = activity.progress {
                format!("{pct}%")
            } else if elapsed_secs >= 60 {
                format!("{}m {:02}s", elapsed_secs / 60, elapsed_secs % 60)
            } else {
                format!("{elapsed_secs}s")
            }
        }
    };

    let header_h = if expand > 0.25 { 42.0 } else { h };
    let cy = y + header_h * 0.5;
    let ring_r = 8.5;
    let ring_cx = x + 21.0;

    // Left status ring / icon.
    cr.save().ok();
    match activity.status {
        crate::model::LiveActivityStatus::Running => {
            cr.set_line_width(2.2);
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 * alpha);
            let _ = cr.stroke();
            cr.set_line_cap(cairo::LineCap::Round);
            if activity.progress.is_some() {
                let start_a = -PI * 0.5;
                let sweep = 2.0 * PI * smooth_progress.clamp(0.0, 1.0);
                cr.arc(ring_cx, cy, ring_r, start_a, start_a + sweep.max(0.12));
            } else {
                let spin = (now_ms as f64 / 1000.0) * 3.4;
                cr.arc(ring_cx, cy, ring_r, spin, spin + PI * 0.85);
            }
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            let _ = cr.stroke();
        }
        crate::model::LiveActivityStatus::Success => {
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.22 * alpha);
            let _ = cr.fill();
            cr.set_line_width(2.0);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            cr.move_to(ring_cx - 3.6, cy + 0.3);
            cr.line_to(ring_cx - 1.0, cy + 3.0);
            cr.line_to(ring_cx + 4.0, cy - 2.8);
            let _ = cr.stroke();
        }
        crate::model::LiveActivityStatus::Failure => {
            cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.22 * alpha);
            let _ = cr.fill();
            cr.set_line_width(2.0);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.98 * alpha);
            cr.move_to(ring_cx - 3.2, cy - 3.2);
            cr.line_to(ring_cx + 3.2, cy + 3.2);
            cr.move_to(ring_cx + 3.2, cy - 3.2);
            cr.line_to(ring_cx - 3.2, cy + 3.2);
            let _ = cr.stroke();
        }
    }
    cr.restore().ok();

    let badge_w = 54.0;
    let text_x = ring_cx + ring_r + 10.0;
    let title_w = (w - (text_x - x) - badge_w - 14.0).max(32.0);

    // Header title (strictly plain text via Pango set_text).
    draw_pango_label_centered_y(
        cr,
        &activity.title,
        text_x,
        cy,
        title_w,
        "Inter SemiBold 10.5",
        pango::Alignment::Left,
        (0.98, 0.99, 1.0, alpha),
    );

    // Right status / percentage readout.
    let badge_rgba = match activity.status {
        crate::model::LiveActivityStatus::Running => (0.76, 0.80, 0.88, alpha),
        _ => (status_rgb.0, status_rgb.1, status_rgb.2, alpha),
    };
    draw_pango_label_centered_y(
        cr,
        &right_badge,
        x + w - badge_w - 14.0,
        cy,
        badge_w,
        "Inter Bold 10",
        pango::Alignment::Right,
        badge_rgba,
    );

    // Expanded hover detail + smooth progress bar.
    if expand > 0.20 && h >= 64.0 {
        let exp_alpha = ((expand - 0.20) / 0.80).clamp(0.0, 1.0) * alpha;
        let pad_x = 16.0;
        let inner_w = (w - pad_x * 2.0).max(40.0);

        if !activity.detail.is_empty() {
            draw_pango_text(
                cr,
                &activity.detail,
                x + pad_x,
                y + 42.0,
                inner_w,
                "Inter Medium 9",
                pango::Alignment::Left,
                (0.68, 0.71, 0.78, exp_alpha),
            );
        }

        let bar_h = 5.5;
        let bar_y = y + h - 18.0;
        let bar_x = x + pad_x;

        // Track
        cr.save().ok();
        rounded_rect_path(cr, bar_x, bar_y, inner_w, bar_h, bar_h * 0.5);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * exp_alpha);
        let _ = cr.fill();

        // Fill (determinate progress or smooth indeterminate glider)
        if activity.progress.is_some()
            || activity.status != crate::model::LiveActivityStatus::Running
        {
            let ratio = match activity.status {
                crate::model::LiveActivityStatus::Success => 1.0,
                crate::model::LiveActivityStatus::Failure => smooth_progress.clamp(0.08, 1.0),
                crate::model::LiveActivityStatus::Running => smooth_progress.clamp(0.0, 1.0),
            };
            let fill_w = (inner_w * ratio).max(if ratio > 0.0 { bar_h } else { 0.0 });
            if fill_w > 0.5 {
                rounded_rect_path(cr, bar_x, bar_y, fill_w, bar_h, bar_h * 0.5);
                cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.95 * exp_alpha);
                let _ = cr.fill();
            }
        } else {
            let phase = ((now_ms as f64 / 1400.0) % 1.0).clamp(0.0, 1.0);
            let seg_w = inner_w * 0.34;
            let travel = inner_w - seg_w;
            let eased = 0.5 - 0.5 * (phase * 2.0 * PI).cos();
            let seg_x = bar_x + travel * eased;
            rounded_rect_path(cr, seg_x, bar_y, seg_w, bar_h, bar_h * 0.5);
            cr.set_source_rgba(status_rgb.0, status_rgb.1, status_rgb.2, 0.90 * exp_alpha);
            let _ = cr.fill();
        }
        cr.restore().ok();
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_timer_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    now_ms: u64,
    timer: &crate::model::TimerSlot,
    accent: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 || w < 60.0 {
        return;
    }
    let cy = y + h * 0.5;
    let rem_secs = timer.remaining_ms(now_ms).div_ceil(1000);
    let time_str = if rem_secs >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            rem_secs / 3600,
            (rem_secs % 3600) / 60,
            rem_secs % 60
        )
    } else {
        format!("{:02}:{:02}", rem_secs / 60, rem_secs % 60)
    };
    let ratio = timer.progress_ratio(now_ms);
    let paused = timer.paused_remaining_ms.is_some();

    // Circular countdown progress ring on the left.
    let ring_r = 9.0;
    let ring_cx = x + 22.0;
    cr.save().ok();
    cr.set_line_width(2.2);
    cr.arc(ring_cx, cy, ring_r, 0.0, 2.0 * PI);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 * alpha);
    let _ = cr.stroke();
    let start_a = -PI * 0.5;
    cr.set_line_cap(cairo::LineCap::Round);
    cr.arc(ring_cx, cy, ring_r, start_a, start_a + 2.0 * PI * ratio);
    if paused {
        cr.set_source_rgba(0.95, 0.72, 0.25, 0.95 * alpha);
    } else {
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.98 * alpha);
    }
    let _ = cr.stroke();
    cr.restore().ok();

    let btn_sz = 20.0;
    let show_controls = w >= 165.0;
    let right_reserved = if show_controls { 56.0 } else { 12.0 };
    let text_x = ring_cx + ring_r + 10.0;
    let text_w = (w - (text_x - x) - right_reserved).max(32.0);

    if show_controls && !timer.label.is_empty() {
        draw_pango_text(
            cr,
            &time_str,
            text_x,
            y + 7.5,
            text_w,
            "Inter Bold 11",
            pango::Alignment::Left,
            (0.98, 0.99, 1.0, alpha),
        );
        draw_pango_text(
            cr,
            &timer.label,
            text_x,
            y + 24.5,
            text_w,
            "Inter Medium 7.8",
            pango::Alignment::Left,
            (0.68, 0.70, 0.76, alpha),
        );
    } else {
        draw_pango_label_centered_y(
            cr,
            &time_str,
            text_x,
            cy,
            text_w,
            "Inter Bold 10.5",
            pango::Alignment::Left,
            (0.98, 0.99, 1.0, alpha),
        );
    }

    if show_controls {
        let cancel_x = x + w - 12.0 - btn_sz;
        let pause_x = cancel_x - 6.0 - btn_sz;
        let btn_y = cy - btn_sz * 0.5;

        let pause_rect = RectF {
            x: pause_x,
            y: btn_y,
            w: btn_sz,
            h: btn_sz,
        };
        let cancel_rect = RectF {
            x: cancel_x,
            y: btn_y,
            w: btn_sz,
            h: btn_sz,
        };
        hits.timer_pause_btn = Some(pause_rect);
        hits.timer_cancel_btn = Some(cancel_rect);

        let p_hov = pointer_xy.is_some_and(|(px, py)| pause_rect.contains(px, py));
        pill_path(cr, pause_x, btn_y, btn_sz, btn_sz);
        cr.set_source_rgba(1.0, 1.0, 1.0, (if p_hov { 0.22 } else { 0.11 }) * alpha);
        let _ = cr.fill();
        draw_pango_label_centered_y(
            cr,
            if paused { "▶" } else { "⏸" },
            pause_x,
            cy,
            btn_sz,
            "Inter SemiBold 8",
            pango::Alignment::Center,
            (0.96, 0.97, 1.0, alpha),
        );

        let c_hov = pointer_xy.is_some_and(|(px, py)| cancel_rect.contains(px, py));
        pill_path(cr, cancel_x, btn_y, btn_sz, btn_sz);
        cr.set_source_rgba(1.0, 0.34, 0.30, (if c_hov { 0.35 } else { 0.16 }) * alpha);
        let _ = cr.fill();
        draw_pango_label_centered_y(
            cr,
            "×",
            cancel_x,
            cy - 0.5,
            btn_sz,
            "Inter Bold 10",
            pango::Alignment::Center,
            (0.98, 0.85, 0.85, alpha),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_surface(
    cr: &cairo::Context,
    surf: &cairo::ImageSurface,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
    alpha: f64,
) {
    cr.save().ok();
    rounded_rect_path(cr, x, y, w, h, radius);
    cr.clip();
    let sx = w / surf.width().max(1) as f64;
    let sy = h / surf.height().max(1) as f64;
    cr.translate(x, y);
    cr.scale(sx, sy);
    let _ = cr.set_source_surface(surf, 0.0, 0.0);
    cr.source().set_filter(cairo::Filter::Good);
    let _ = cr.paint_with_alpha(alpha);
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_pango_body_wrapped(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    max_w: f64,
    max_lines: i32,
    font_desc: &str,
    rgba: (f64, f64, f64, f64),
) {
    let layout = create_crisp_layout(cr, font_desc);
    layout.set_text(text);
    layout.set_width((max_w.round() * pango::SCALE as f64) as i32);
    layout.set_wrap(pango::WrapMode::WordChar);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    if max_lines <= 1 {
        layout.set_single_paragraph_mode(true);
    } else {
        layout.set_height(-max_lines);
    }
    layout.set_alignment(pango::Alignment::Left);

    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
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
    pointer_xy: Option<(f64, f64)>,
    sys_res: Option<SysResourceSnapshot>,
    ai_usage: Option<&AiUsageSnapshot>,
    hits: &mut HitRegions,
) {
    if alpha <= 0.02 {
        return;
    }
    let accent = state.theme_accent_rgb.unwrap_or((0.40, 0.68, 1.0));
    let clock_rgb =
        ACTIVE_NOTCH_CFG.with(|c| parse_hex_rgb(&c.borrow().clock_color, (0.96, 0.96, 0.97)));

    // Calm OLED palette (WCAG AA contrast on #000000).
    let ink_primary = (0.961, 0.961, 0.969); // #F5F5F7
    let ink_soft = (0.820, 0.820, 0.839); // #D1D1D6
    let ink_secondary = (0.596, 0.596, 0.616); // #98989D
    let ink_inactive = (0.580, 0.580, 0.600); // #949499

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
        .and_then(|dt| dt.format("%a %d %b").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    let date_full = now_dt
        .as_ref()
        .and_then(|dt| dt.format("%A, %d %B").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();

    // --- COLLAPSED WHISPER-MINIMAL PEEK (284 x 40, plain text + battery, zero pills) ---
    let compact_alpha = (1.0 - expand * 2.2).clamp(0.0, 1.0) * alpha;
    if compact_alpha > 0.02 {
        hits.hub_peek_toggle = Some(RectF { x, y, w, h });
        let cy = y + h * 0.5;
        let lift = -expand * 4.0;
        let left_x = x + 18.0;

        let clock_w = draw_hardware_clock_inline(
            cr,
            left_x,
            cy - 10.5 + lift,
            13.5,
            state.clock_style,
            &hour_12,
            &hour_24,
            &minute,
            &second,
            &ampm,
            clock_rgb,
            accent,
            compact_alpha,
        );

        draw_pango_label_centered_y(
            cr,
            &date_short,
            left_x + clock_w + 10.0,
            cy + 0.5 + lift,
            92.0,
            "Inter Regular 8.8",
            pango::Alignment::Left,
            (
                ink_secondary.0,
                ink_secondary.1,
                ink_secondary.2,
                compact_alpha,
            ),
        );

        // Right-aligned quiet readout (no boxes, no weather icon).
        let mut cursor_r = x + w - dots_reserved_w - 18.0;
        if let Some(pct) = state.ambient_battery_percent {
            let bat_w = 22.5;
            draw_hardware_battery_icon(
                cr,
                cursor_r - bat_w,
                cy + lift,
                pct,
                state.ambient_battery_plugged,
                compact_alpha,
            );
            cursor_r -= bat_w;
        }
        if state.dnd_enabled {
            cursor_r -= 9.0;
            draw_crescent_icon(cr, cursor_r - 4.2, cy + lift, 4.2, accent, compact_alpha);
            cursor_r -= 8.5;
        }
        if let Some(ref wx) = state.weather {
            let temp_w = measure_pango_width(cr, &wx.temp, "Inter Medium 9.2");
            cursor_r -= 10.0;
            draw_pango_label_centered_y(
                cr,
                &wx.temp,
                cursor_r - temp_w,
                cy + 0.5 + lift,
                temp_w + 4.0,
                "Inter Medium 9.2",
                pango::Alignment::Left,
                (ink_soft.0, ink_soft.1, ink_soft.2, compact_alpha),
            );
        }
    }

    // --- EXPANDED CALM TABBED NOTCH (360 x 148, zero bars, zero rules, zero boxes) ---
    if expand > 0.25 {
        let d_alpha = ((expand - 0.25) / 0.75).clamp(0.0, 1.0) * alpha;
        let pad_x = 22.0;
        let inner_x = x + pad_x;
        let inner_w = (w - pad_x * 2.0).max(200.0);
        let right_edge = inner_x + inner_w;
        let action_right = right_edge
            - if dots_reserved_w > 0.0 {
                dots_reserved_w
            } else {
                0.0
            };
        let slide = (1.0 - d_alpha) * 4.0;

        // 1. Quiet Top Tab Strip: Now / Usage / Alerts (left), Focus or Clear (right).
        let tab_y = y + 14.0 + slide;
        let tab_h = 22.0;
        let tab_cy = tab_y + tab_h * 0.5;
        let hist_count = state.notification_history.len();
        let alerts_label = if hist_count > 0 {
            format!("Alerts {hist_count}")
        } else {
            "Alerts".to_string()
        };

        let tabs: [(IdleHubTab, &str); 3] = [
            (IdleHubTab::Now, "Now"),
            (IdleHubTab::Usage, "Usage"),
            (IdleHubTab::Alerts, &alerts_label),
        ];

        let mut tx = inner_x;
        for (tab, label) in tabs {
            let is_active = state.idle_tab == tab;
            let font = if is_active {
                "Inter Medium 8.8"
            } else {
                "Inter Regular 8.8"
            };
            let tw = measure_pango_width(cr, label, font);
            let hit_rect = RectF {
                x: tx - 4.0,
                y: tab_y - 2.0,
                w: tw + 8.0,
                h: tab_h + 4.0,
            };
            hits.hub_tab_btns.push((tab, hit_rect));
            let hov = pointer_xy.is_some_and(|(px, py)| hit_rect.contains(px, py));
            let col = if is_active {
                ink_primary
            } else if hov {
                ink_soft
            } else {
                ink_inactive
            };
            draw_pango_label_centered_y(
                cr,
                label,
                tx,
                tab_cy,
                tw + 4.0,
                font,
                pango::Alignment::Left,
                (col.0, col.1, col.2, d_alpha),
            );
            if is_active {
                cr.save().ok();
                cr.set_source_rgba(ink_primary.0, ink_primary.1, ink_primary.2, 0.85 * d_alpha);
                cr.set_line_width(1.4);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.move_to(tx + 1.0, tab_y + tab_h - 1.5);
                cr.line_to(tx + tw - 1.0, tab_y + tab_h - 1.5);
                let _ = cr.stroke();
                cr.restore().ok();
            }
            tx += tw + 16.0;
        }

        // Right edge of tab strip: Clear (when Alerts has items) or Focus toggle.
        if state.idle_tab == IdleHubTab::Alerts && !state.notification_history.is_empty() {
            let clr_w = measure_pango_width(cr, "Clear", "Inter Regular 8.8");
            let clr_rect = RectF {
                x: action_right - clr_w - 8.0,
                y: tab_y - 2.0,
                w: clr_w + 12.0,
                h: tab_h + 4.0,
            };
            hits.hub_history_clear_btn = Some(clr_rect);
            let clr_hov = pointer_xy.is_some_and(|(px, py)| clr_rect.contains(px, py));
            let col = if clr_hov { ink_primary } else { ink_secondary };
            draw_pango_label_centered_y(
                cr,
                "Clear",
                action_right - clr_w,
                tab_cy,
                clr_w + 4.0,
                "Inter Regular 8.8",
                pango::Alignment::Left,
                (col.0, col.1, col.2, d_alpha),
            );
        } else {
            let dnd_lbl = if state.dnd_enabled { "On" } else { "Focus" };
            let lw = measure_pango_width(cr, dnd_lbl, "Inter Regular 8.8");
            let total_w = 13.0 + lw;
            let dx = action_right - total_w;
            let dnd_rect = RectF {
                x: dx - 6.0,
                y: tab_y - 2.0,
                w: total_w + 10.0,
                h: tab_h + 4.0,
            };
            hits.hub_dnd_btn = Some(dnd_rect);
            let dnd_hov = pointer_xy.is_some_and(|(px, py)| dnd_rect.contains(px, py));
            let icon_col = if state.dnd_enabled {
                accent
            } else if dnd_hov {
                ink_soft
            } else {
                ink_secondary
            };
            let text_col = if state.dnd_enabled || dnd_hov {
                ink_primary
            } else {
                ink_secondary
            };
            draw_crescent_icon(cr, dx + 4.0, tab_cy, 3.8, icon_col, d_alpha);
            draw_pango_label_centered_y(
                cr,
                dnd_lbl,
                dx + 13.0,
                tab_cy,
                lw + 4.0,
                if state.dnd_enabled {
                    "Inter Medium 8.8"
                } else {
                    "Inter Regular 8.8"
                },
                pango::Alignment::Left,
                (text_col.0, text_col.1, text_col.2, d_alpha),
            );
            if state.dnd_enabled {
                cr.save().ok();
                cr.set_source_rgba(accent.0, accent.1, accent.2, 0.90 * d_alpha);
                cr.set_line_width(1.4);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.move_to(dx + 1.0, tab_y + tab_h - 1.5);
                cr.line_to(action_right - 1.0, tab_y + tab_h - 1.5);
                let _ = cr.stroke();
                cr.restore().ok();
            }
        }

        // 2. Calm Tab Body (y = 46..136, pure whitespace hierarchy).
        let body_y = y + 46.0 + slide;
        match state.idle_tab {
            IdleHubTab::Now => {
                let clock_w = draw_hardware_clock_inline(
                    cr,
                    inner_x,
                    body_y - 2.0,
                    34.0,
                    state.clock_style,
                    &hour_12,
                    &hour_24,
                    &minute,
                    &second,
                    &ampm,
                    clock_rgb,
                    accent,
                    d_alpha,
                );
                hits.hub_clock_style_btn = Some(RectF {
                    x: inner_x,
                    y: body_y,
                    w: clock_w.max(120.0),
                    h: 52.0,
                });

                draw_pango_label_centered_y(
                    cr,
                    &date_full,
                    inner_x + 1.0,
                    body_y + 68.0,
                    inner_w * 0.68,
                    "Inter Regular 9.4",
                    pango::Alignment::Left,
                    (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                );

                if let Some(ref wx) = state.weather {
                    draw_pango_text(
                        cr,
                        &wx.temp,
                        right_edge - 110.0,
                        body_y + 6.0,
                        110.0,
                        "Inter Display Medium 17",
                        pango::Alignment::Right,
                        (ink_soft.0, ink_soft.1, ink_soft.2, d_alpha),
                    );
                    if !wx.condition.is_empty() {
                        draw_pango_text(
                            cr,
                            &wx.condition,
                            right_edge - 120.0,
                            body_y + 32.0,
                            120.0,
                            "Inter Regular 8.8",
                            pango::Alignment::Right,
                            (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                        );
                    }
                }

                if let Some(pct) = state.ambient_battery_percent {
                    let pct_txt = format!("{pct}%");
                    let pct_w = measure_pango_width(cr, &pct_txt, "Inter Regular 9.2");
                    let bat_w = 22.5;
                    let bat_x = right_edge - bat_w;
                    draw_hardware_battery_icon(
                        cr,
                        bat_x,
                        body_y + 68.0,
                        pct,
                        state.ambient_battery_plugged,
                        d_alpha,
                    );
                    draw_pango_label_centered_y(
                        cr,
                        &pct_txt,
                        bat_x - 7.0 - pct_w,
                        body_y + 68.0,
                        pct_w + 4.0,
                        "Inter Regular 9.2",
                        pango::Alignment::Left,
                        (ink_soft.0, ink_soft.1, ink_soft.2, d_alpha),
                    );
                }
            }
            IdleHubTab::Usage => {
                // Pure calm typography: zero gauge bars, zero divider lines.
                let sys = sys_res.unwrap_or_default();
                let col1_x = inner_x;
                let col2_x = inner_x + inner_w * 0.48;

                // CPU
                let cpu_pct = sys.cpu_percent.min(100);
                let cpu_col = if cpu_pct >= 90 {
                    (1.0, 0.27, 0.23)
                } else if cpu_pct >= 75 {
                    (1.0, 0.62, 0.04)
                } else {
                    ink_primary
                };
                draw_pango_text(
                    cr,
                    "CPU",
                    col1_x,
                    body_y + 3.0,
                    80.0,
                    "Inter Regular 8.4",
                    pango::Alignment::Left,
                    (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                );
                let cw = draw_pango_inline(
                    cr,
                    &format!("{cpu_pct}%"),
                    col1_x,
                    body_y + 17.0,
                    "Inter Display Medium 14.5",
                    (cpu_col.0, cpu_col.1, cpu_col.2, d_alpha),
                );
                if let Some(t) = sys.temp_c {
                    draw_pango_inline(
                        cr,
                        &format!("{t}°C"),
                        col1_x + cw + 7.0,
                        body_y + 23.0,
                        "Inter Regular 8.6",
                        (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                    );
                }

                // Memory
                let ram_pct = sys.ram_percent.min(100);
                let ram_col = if ram_pct >= 90 {
                    (1.0, 0.27, 0.23)
                } else if ram_pct >= 75 {
                    (1.0, 0.62, 0.04)
                } else {
                    ink_primary
                };
                draw_pango_text(
                    cr,
                    "Memory",
                    col2_x,
                    body_y + 3.0,
                    80.0,
                    "Inter Regular 8.4",
                    pango::Alignment::Left,
                    (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                );
                let mw = draw_pango_inline(
                    cr,
                    &format!("{ram_pct}%"),
                    col2_x,
                    body_y + 17.0,
                    "Inter Display Medium 14.5",
                    (ram_col.0, ram_col.1, ram_col.2, d_alpha),
                );
                if sys.ram_total_gb > 0.1 {
                    draw_pango_inline(
                        cr,
                        &format!("{:.1} / {:.0} GB", sys.ram_used_gb, sys.ram_total_gb),
                        col2_x + mw + 7.0,
                        body_y + 23.0,
                        "Inter Regular 8.6",
                        (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                    );
                }

                // AI Quotas (3 clean typographic columns).
                let default_ai = AiUsageSnapshot::default();
                let ai = ai_usage.unwrap_or(&default_ai);
                let providers: [&AiProviderUsage; 3] = [&ai.antigravity, &ai.claude, &ai.codex];
                let q_col_w = inner_w / 3.0;
                for (i, prov) in providers.iter().enumerate() {
                    let qx = inner_x + i as f64 * q_col_w;
                    draw_pango_text(
                        cr,
                        prov.name,
                        qx,
                        body_y + 52.0,
                        q_col_w - 8.0,
                        "Inter Regular 8.4",
                        pango::Alignment::Left,
                        (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                    );
                    let (val_str, val_col) = match prov.remaining_pct {
                        Some(p) if p <= 10 => (format!("{p}%"), (1.0, 0.27, 0.23)),
                        Some(p) if p <= 25 => (format!("{p}%"), (1.0, 0.62, 0.04)),
                        Some(p) => (format!("{p}%"), ink_primary),
                        None => ("--".to_string(), ink_secondary),
                    };
                    draw_pango_text(
                        cr,
                        &val_str,
                        qx,
                        body_y + 66.0,
                        q_col_w - 8.0,
                        "Inter Display Medium 13.5",
                        pango::Alignment::Left,
                        (val_col.0, val_col.1, val_col.2, d_alpha),
                    );
                }
            }
            IdleHubTab::Alerts => {
                if state.notification_history.is_empty() {
                    draw_pango_label_centered_y(
                        cr,
                        "No recent notifications",
                        inner_x,
                        body_y + 38.0,
                        inner_w,
                        "Inter Regular 9.0",
                        pango::Alignment::Center,
                        (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                    );
                } else {
                    let row_h = 26.0;
                    let start_y = body_y + 4.0;
                    for (idx, item) in state.notification_history.iter().take(3).enumerate() {
                        let ry = start_y + idx as f64 * (row_h + 1.0);
                        let r_rect = RectF {
                            x: inner_x - 6.0,
                            y: ry,
                            w: inner_w + 12.0,
                            h: row_h,
                        };
                        hits.hub_history_items
                            .push((item.action_path.clone(), r_rect));
                        let r_hov = pointer_xy.is_some_and(|(px, py)| r_rect.contains(px, py));
                        if r_hov {
                            rounded_rect_path(cr, r_rect.x, r_rect.y, r_rect.w, r_rect.h, 6.0);
                            cr.set_source_rgba(1.0, 1.0, 1.0, 0.06 * d_alpha);
                            let _ = cr.fill();
                        }
                        cr.arc(inner_x + 3.0, ry + row_h * 0.5, 2.8, 0.0, 2.0 * PI);
                        cr.set_source_rgba(
                            item.accent_rgb.0,
                            item.accent_rgb.1,
                            item.accent_rgb.2,
                            0.92 * d_alpha,
                        );
                        let _ = cr.fill();

                        let mut tx = inner_x + 13.0;
                        if !item.app_name.is_empty() {
                            let aw = measure_pango_width(cr, &item.app_name, "Inter Medium 8.8")
                                .min(inner_w * 0.32);
                            draw_pango_label_centered_y(
                                cr,
                                &item.app_name,
                                tx,
                                ry + row_h * 0.5,
                                aw + 2.0,
                                "Inter Medium 8.8",
                                pango::Alignment::Left,
                                (ink_primary.0, ink_primary.1, ink_primary.2, d_alpha),
                            );
                            tx += aw + 8.0;
                        }
                        let sum_w = (right_edge - tx).max(24.0);
                        draw_pango_label_centered_y(
                            cr,
                            &item.summary,
                            tx,
                            ry + row_h * 0.5,
                            sum_w,
                            "Inter Regular 8.8",
                            pango::Alignment::Left,
                            (ink_secondary.0, ink_secondary.1, ink_secondary.2, d_alpha),
                        );
                    }
                }
            }
        }
    }
}

fn draw_crescent_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    r: f64,
    rgb: (f64, f64, f64),
    alpha: f64,
) {
    cr.save().ok();
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
    cr.set_line_width(1.4);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_sub_path();
    cr.arc(cx, cy, r, 0.5, 5.15);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_hardware_battery_icon(
    cr: &cairo::Context,
    x: f64,
    cy: f64,
    pct: u8,
    charging: bool,
    alpha: f64,
) {
    let body_w = 20.0;
    let body_h = 10.0;
    let body_r = 2.6;
    let body_y = cy - body_h * 0.5;

    cr.save().ok();
    // Crisp outer capsule
    rounded_rect_path(
        cr,
        x + 0.5,
        body_y + 0.5,
        body_w - 1.0,
        body_h - 1.0,
        body_r,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.45 * alpha);
    cr.set_line_width(1.1);
    let _ = cr.stroke();

    // Positive terminal nub
    rounded_rect_path(cr, x + body_w + 0.9, cy - 2.0, 1.6, 4.0, 0.8);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * alpha);
    let _ = cr.fill();

    // Inner charge bar with semantic color thresholds only when meaningful
    let max_w = body_w - 4.0;
    let fill_w = if pct == 0 {
        0.0
    } else {
        (max_w * (pct.min(100) as f64 / 100.0)).clamp(1.6, max_w)
    };
    if fill_w > 0.0 {
        let (fr, fg, fb) = if charging {
            (0.19, 0.82, 0.35)
        } else if pct <= 10 {
            (1.0, 0.27, 0.23)
        } else if pct <= 20 {
            (1.0, 0.62, 0.04)
        } else {
            (0.92, 0.92, 0.94)
        };
        let ir = 1.2_f64.min(fill_w * 0.5);
        rounded_rect_path(cr, x + 2.0, body_y + 2.0, fill_w, body_h - 4.0, ir);
        cr.set_source_rgba(fr, fg, fb, 0.94 * alpha);
        let _ = cr.fill();
    }

    // Miniature vector lightning bolt when charging (no emoji)
    if charging {
        let bx = x + body_w * 0.5;
        cr.new_path();
        cr.move_to(bx + 0.7, cy - 3.9);
        cr.line_to(bx - 2.3, cy + 0.3);
        cr.line_to(bx - 0.1, cy + 0.3);
        cr.line_to(bx - 0.7, cy + 3.9);
        cr.line_to(bx + 2.3, cy - 0.3);
        cr.line_to(bx + 0.1, cy - 0.3);
        cr.close_path();
        cr.set_line_join(cairo::LineJoin::Round);
        cr.set_line_width(1.1);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.65 * alpha);
        let _ = cr.stroke_preserve();
        cr.set_source_rgba(0.98, 0.98, 1.0, alpha);
        let _ = cr.fill();
    }
    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_hardware_clock_inline(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    size_pt: f64,
    style: ClockStyle,
    hour_12: &str,
    hour_24: &str,
    minute: &str,
    second: &str,
    ampm: &str,
    clock_rgb: (f64, f64, f64),
    accent: (f64, f64, f64),
    alpha: f64,
) -> f64 {
    let is_hero = size_pt >= 20.0;
    let fam = "Inter Display";
    let main_font = match style {
        ClockStyle::Modern => format!("{fam} SemiBold {size_pt}"),
        ClockStyle::DualTone => format!("{fam} Bold {size_pt}"),
        ClockStyle::Editorial => format!("{fam} Light {size_pt}"),
        ClockStyle::Pro24 => format!("{fam} SemiBold {size_pt}"),
    };
    let sep_font = format!("{fam} Medium {:.1}", (size_pt * 0.92).max(11.0));
    let sub_pt = if is_hero {
        (size_pt * 0.36).max(9.5)
    } else {
        (size_pt * 0.56).max(7.6)
    };
    let sub_font = format!("Inter Medium {sub_pt:.1}");
    let sub_y = if is_hero {
        y + size_pt * 0.72
    } else {
        y + size_pt * 0.42
    };

    match style {
        ClockStyle::Modern => {
            let hw = draw_pango_inline(
                cr,
                hour_12,
                x,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            let cw = draw_pango_inline(
                cr,
                ":",
                x + hw + 1.0,
                y - (size_pt * 0.05),
                &sep_font,
                (0.56, 0.56, 0.58, alpha),
            );
            let mw = draw_pango_inline(
                cr,
                minute,
                x + hw + cw + 2.0,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            if is_hero {
                let aw = draw_pango_inline(
                    cr,
                    ampm,
                    x + hw + cw + mw + 7.0,
                    sub_y,
                    &sub_font,
                    (0.60, 0.60, 0.62, alpha),
                );
                hw + cw + mw + 7.0 + aw
            } else {
                hw + cw + mw + 2.0
            }
        }
        ClockStyle::DualTone => {
            let hw = draw_pango_inline(
                cr,
                hour_12,
                x,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            let cw = draw_pango_inline(
                cr,
                ":",
                x + hw + 1.0,
                y - (size_pt * 0.05),
                &sep_font,
                (0.50, 0.50, 0.54, alpha),
            );
            let mw = draw_pango_inline(
                cr,
                minute,
                x + hw + cw + 2.0,
                y,
                &main_font,
                (accent.0, accent.1, accent.2, alpha),
            );
            hw + cw + mw + 2.0
        }
        ClockStyle::Editorial => {
            let hw = draw_pango_inline(
                cr,
                hour_12,
                x,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            let cw = draw_pango_inline(
                cr,
                ":",
                x + hw + 1.5,
                y - (size_pt * 0.04),
                &main_font,
                (0.56, 0.56, 0.58, alpha),
            );
            let mw = draw_pango_inline(
                cr,
                minute,
                x + hw + cw + 3.0,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            hw + cw + mw + 3.0
        }
        ClockStyle::Pro24 => {
            let tw = draw_pango_inline(
                cr,
                &format!("{hour_24}:{minute}"),
                x,
                y,
                &main_font,
                (clock_rgb.0, clock_rgb.1, clock_rgb.2, alpha),
            );
            let sw = draw_pango_inline(
                cr,
                &format!(":{second}"),
                x + tw + 2.0,
                sub_y,
                &sub_font,
                (0.60, 0.60, 0.62, alpha),
            );
            tw + 2.0 + sw
        }
    }
}

fn measure_pango_width(cr: &cairo::Context, text: &str, font_desc: &str) -> f64 {
    let layout = create_crisp_layout(cr, font_desc);
    layout.set_text(text);
    layout.set_single_paragraph_mode(true);
    layout.pixel_size().0 as f64
}

fn draw_pango_inline(
    cr: &cairo::Context,
    text: &str,
    x: f64,
    y: f64,
    font_desc: &str,
    rgba: (f64, f64, f64, f64),
) -> f64 {
    let layout = create_crisp_layout(cr, font_desc);
    layout.set_text(text);
    layout.set_single_paragraph_mode(true);
    let (w_px, _) = layout.pixel_size();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
    w_px as f64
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

/// Viscous concave liquid neck joining the top bezel or active notch to the
/// perfect app-colored notification droplet as it pulls away and returns.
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
    let raw_tension = (1.0 - (dist / 42.0)).clamp(0.0, 1.0);
    if raw_tension <= 0.02 {
        return;
    }
    // Non-linear surface tension: holds thick early, then pinches thinly before snapping.
    let tension = raw_tension.powf(1.45);
    let my = top_y + (dot_cy - top_y) * 0.54;
    let waist = half_w * (0.08 + 0.68 * tension);
    let top_flare = half_w * (1.25 + 0.45 * tension);

    let grad = cairo::LinearGradient::new(cx, top_y, cx, dot_cy);
    grad.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, alpha);
    grad.add_color_stop_rgba(
        0.48,
        accent_rgb.0 * 0.60,
        accent_rgb.1 * 0.60,
        accent_rgb.2 * 0.60,
        alpha,
    );
    grad.add_color_stop_rgba(1.0, accent_rgb.0, accent_rgb.1, accent_rgb.2, alpha);
    let _ = cr.set_source(&grad);

    cr.new_path();
    cr.move_to(cx - top_flare, top_y);
    cr.curve_to(cx - waist, my, cx - waist, my, cx - half_w * 0.94, dot_cy);
    cr.line_to(cx + half_w * 0.94, dot_cy);
    cr.curve_to(cx + waist, my, cx + waist, my, cx + top_flare, top_y);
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
fn draw_lightning_bolt(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    size: f64,
    rgba: (f64, f64, f64, f64),
) {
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
        OsdKind::Volume
        | OsdKind::Brightness
        | OsdKind::KeyboardBacklight
        | OsdKind::HingeAngle => {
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

fn draw_speaker_icon(cr: &cairo::Context, cx: f64, cy: f64, muted: bool, percent: u8, alpha: f64) {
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

#[allow(clippy::too_many_arguments)]
fn draw_sudo_prompt_content(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    sudo: &SudoPromptState,
    _accent: (f64, f64, f64),
    alpha: f64,
) {
    if alpha <= 0.02 || h < 64.0 {
        return;
    }
    let pad_x = 20.0;
    let is_err = sudo.error.is_some();

    // Pure vector minimal padlock silhouette (SF Symbols aesthetic, zero emoji).
    let lock_cx = x + pad_x + 7.0;
    let lock_top = y + 17.0;
    cr.save().ok();
    if is_err {
        cr.set_source_rgba(1.0, 0.27, 0.23, 0.95 * alpha);
    } else {
        cr.set_source_rgba(0.95, 0.95, 0.97, 0.86 * alpha);
    }
    cr.set_line_width(1.5);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.arc(lock_cx, lock_top + 4.0, 3.4, PI, 2.0 * PI);
    cr.move_to(lock_cx - 3.4, lock_top + 4.0);
    cr.line_to(lock_cx - 3.4, lock_top + 6.8);
    cr.move_to(lock_cx + 3.4, lock_top + 4.0);
    cr.line_to(lock_cx + 3.4, lock_top + 6.8);
    let _ = cr.stroke();
    rounded_rect_path(cr, lock_cx - 5.2, lock_top + 6.5, 10.4, 8.2, 2.4);
    let _ = cr.fill();
    cr.restore().ok();

    draw_pango_label_centered_y(
        cr,
        &sudo.title,
        x + pad_x + 22.0,
        y + 24.5,
        (w - pad_x * 2.0 - 26.0).max(80.0),
        "Inter Medium 9.8",
        pango::Alignment::Left,
        (0.96, 0.96, 0.98, 0.95 * alpha),
    );

    // Quiet single-line status ONLY when verifying or on wrong password.
    let footer_y = y + h - 22.0;
    if sudo.busy {
        draw_pango_text(
            cr,
            "Verifying…",
            x + pad_x,
            footer_y,
            w - pad_x * 2.0,
            "Inter Medium 8.2",
            pango::Alignment::Center,
            (0.68, 0.70, 0.76, alpha),
        );
    } else if let Some(ref err) = sudo.error {
        draw_pango_text(
            cr,
            err,
            x + pad_x,
            footer_y,
            w - pad_x * 2.0,
            "Inter Medium 8.2",
            pango::Alignment::Center,
            (1.0, 0.34, 0.30, 0.95 * alpha),
        );
    }
}

fn install_island_sudo_css() {
    let provider = CssProvider::new();
    provider.load_from_data(
        "
        .island-sudo-entry {
            background: rgba(255, 255, 255, 0.09);
            color: #f5f5f7;
            border: 1px solid rgba(255, 255, 255, 0.12);
            border-radius: 17px;
            padding: 0 12px;
            min-height: 32px;
            font-size: 13px;
            box-shadow: none;
        }
        .island-sudo-entry:focus-within {
            background: rgba(255, 255, 255, 0.12);
            border-color: rgba(255, 255, 255, 0.28);
        }
        .island-sudo-ok {
            background: #f5f5f7;
            color: #000000;
            border: none;
            border-radius: 999px;
            padding: 0;
            min-width: 32px;
            min-height: 32px;
            font-size: 14px;
            font-weight: 700;
        }
        .island-sudo-ok:hover {
            background: #ffffff;
        }
        .island-sudo-cancel {
            background: rgba(255, 255, 255, 0.10);
            color: rgba(245, 245, 247, 0.80);
            border: none;
            border-radius: 999px;
            padding: 0;
            min-width: 32px;
            min-height: 32px;
            font-size: 15px;
            font-weight: 500;
        }
        .island-sudo-cancel:hover {
            background: rgba(255, 255, 255, 0.18);
            color: #ffffff;
        }
        ",
    );
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
