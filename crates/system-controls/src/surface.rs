use crate::model::{
    ControlsModel, DetailDrawer, GRID_COLS, NIGHT_LIGHT_MAX_K, NIGHT_LIGHT_MIN_K, pack_widgets,
};
use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Align, Application, ApplicationWindow, Box as GtkBox, Button, DrawingArea, EventControllerKey,
    EventControllerMotion, GestureClick, GestureDrag, Label, Orientation, Overlay, PasswordEntry,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::{AnchorOrigin, FluidContour, FluidSpec};
use rivet_core::state::{ControlTileId, ControlWidget, ControlsLayoutState};
use rivet_services::osd::{OsdEvent, OsdKind};
use rivet_services::system_controls::{PowerAction, SystemControlCommand, SystemControlSnapshot};
use rivet_ui::fluid_surface::{
    BackdropCatcher, LayerKeyboardPolicy, OpenTriggerSource, apply_settled_input_region,
    configure_layer_window, set_target_monitor,
};
use rivet_ui::liquid_glass::{
    HollowGlassParams, InnerLight, draw_hollow_liquid_glass_pill_with_lights,
    draw_tinted_liquid_glass_pill,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::{Duration, Instant};

const SURFACE_W: i32 = 368;
const SURFACE_H: i32 = 680;
const PANEL_W: f64 = 340.0;
const PANEL_PAD: f64 = 14.0;
const GRID_GAP: f64 = 8.0;
const CELL_W: f64 = 72.0; // 4 * 72 + 3 * 8 = 312 = PANEL_W - 2*PANEL_PAD
const CELL_H: f64 = 60.0;
const DWELL_LEAVE_RETRACT_MS: u64 = 350;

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
enum SliderOrientation {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HitTarget {
    Widget(ControlTileId),
    RemoveWidget(ControlTileId),
    ResizeWidget(ControlTileId),
    AddWidget(ControlTileId),
    VolumeMute,
    VolumeTrack(SliderOrientation),
    BrightnessTrack(SliderOrientation),
    NightLightTrack(SliderOrientation),
    EditToggle,
    OpenSettings,
    PowerToggle,
    PowerAction(PowerAction),
    PowerCancel,
    DrawerClose,
    DrawerRefresh,
    ConnectWifi(usize),
    ToggleBt(usize),
    AppStreamMute(u32),
    AppStreamBar(u32),
}

#[derive(Default)]
struct ControlsHitMap {
    targets: Vec<(HitTarget, RectF)>,
    widget_rects: Vec<(ControlWidget, RectF)>,
    vol_track: Option<RectF>,
    bright_track: Option<RectF>,
    night_track: Option<RectF>,
}

impl ControlsHitMap {
    fn at(&self, x: f64, y: f64) -> Option<HitTarget> {
        // Priority 1: Edit mode corner badges (`RemoveWidget`, `ResizeWidget`)
        if let Some((t, _)) = self.targets.iter().find(|(t, r)| {
            matches!(t, HitTarget::RemoveWidget(_) | HitTarget::ResizeWidget(_)) && r.contains(x, y)
        }) {
            return Some(*t);
        }
        self.targets
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(t, _)| *t)
    }

    fn widget_at(&self, x: f64, y: f64) -> Option<ControlWidget> {
        self.widget_rects
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(w, _)| *w)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ActiveDrag {
    Volume(SliderOrientation),
    Brightness(SliderOrientation),
    NightLight(SliderOrientation),
    ReorderWidget(ControlTileId),
    ResizeWidget {
        id: ControlTileId,
        orig_w: f64,
        orig_h: f64,
        orig_panel_h: f64,
    },
}

type CommandCallback = Rc<dyn Fn(SystemControlCommand)>;
type OsdCallback = Rc<dyn Fn(OsdEvent)>;

struct ControlsRuntime {
    model: ControlsModel,
    contour: FluidContour,
    anim_mode: AnimationMode,
    anim_panel_h: f64,
    anim_panel_h_vel: f64,
    target_panel_h: f64,
    drawer_t: f64,
    last_tick_us: Option<i64>,
    open: bool,
    closing: bool,
    generation: u64,
    opened_by: OpenTriggerSource,
    pointer_inside: bool,
    pointer_xy: Option<(f64, f64)>,
    cursor_name: Option<&'static str>,
    active_drag: Option<ActiveDrag>,
    last_slider_emit: Option<Instant>,
    hits: ControlsHitMap,
    on_command: Option<CommandCallback>,
    on_osd: Option<OsdCallback>,
}

impl ControlsRuntime {
    fn emit(&self, cmd: SystemControlCommand) {
        if let Some(ref cb) = self.on_command {
            cb(cmd);
        }
    }

    fn emit_osd(&self, kind: OsdKind, percent: u8, muted: bool, label: impl Into<String>) {
        if let Some(ref cb) = self.on_osd {
            cb(OsdEvent {
                kind,
                percent,
                muted,
                label: label.into(),
            });
        }
    }

    fn save_layout(&self) {
        if let Err(err) = self.model.layout.save() {
            eprintln!("Rivet Controls: failed to save layout: {err}");
        }
    }

    fn sync_panel_height(&mut self, window: &ApplicationWindow) {
        let target_h = compute_panel_height(&self.model).clamp(180.0, SURFACE_H as f64 - 20.0);
        self.target_panel_h = target_h;
        if self.anim_mode == AnimationMode::Off {
            self.anim_panel_h = target_h;
            self.anim_panel_h_vel = 0.0;
            self.drawer_t = if self.model.active_drawer.is_some() && !self.model.edit_mode {
                1.0
            } else {
                0.0
            };
            self.contour.set_target_size(PANEL_W, target_h);
        } else if self.model.active_drawer.is_some() && !self.model.edit_mode {
            // Start drawer reveal smoothly from 0 on fresh open.
            if self.drawer_t > 0.95 {
                self.drawer_t = 0.0;
            }
        }
        if self.open && !self.closing {
            apply_settled_input_region(
                window,
                FluidSpec {
                    origin: AnchorOrigin::BottomRight,
                    target_w: PANEL_W,
                    target_h: target_h.max(self.anim_panel_h),
                    corner_radius: 24.0,
                },
                SURFACE_W,
                SURFACE_H,
            );
        }
    }
}

#[derive(Clone)]
pub struct SystemControlsSurface {
    window: ApplicationWindow,
    area: DrawingArea,
    wifi_pw_box: GtkBox,
    wifi_pw_title: Label,
    wifi_pw_entry: PasswordEntry,
    backdrop: BackdropCatcher,
    runtime: Rc<RefCell<ControlsRuntime>>,
    ticking: Rc<Cell<bool>>,
    leave_token: Rc<Cell<u64>>,
}

impl SystemControlsSurface {
    pub fn mount(
        app: &Application,
        config: Rc<RefCell<RivetConfig>>,
        backdrop: BackdropCatcher,
    ) -> Self {
        let window = ApplicationWindow::builder()
            .application(app)
            .title("Rivet · System Controls")
            .default_width(SURFACE_W)
            .default_height(SURFACE_H)
            .resizable(false)
            .decorated(false)
            .build();
        configure_layer_window(
            &window,
            AnchorOrigin::BottomRight,
            LayerKeyboardPolicy::OnDemand,
            "rivet-system-controls",
        );

        let area = DrawingArea::new();
        area.set_content_width(SURFACE_W);
        area.set_content_height(SURFACE_H);
        area.set_hexpand(true);
        area.set_vexpand(true);

        // Inline AMOLED Wi-Fi password overlay shown when connecting to an unsaved secured network.
        install_wifi_pw_css();
        let wifi_pw_box = GtkBox::new(Orientation::Vertical, 8);
        wifi_pw_box.add_css_class("ctrl-wifi-pw-box");
        wifi_pw_box.set_visible(false);
        wifi_pw_box.set_halign(Align::End);
        wifi_pw_box.set_valign(Align::End);
        wifi_pw_box.set_margin_end(PANEL_PAD as i32 + 8);
        wifi_pw_box.set_margin_bottom(PANEL_PAD as i32 + 12);
        wifi_pw_box.set_width_request((PANEL_W - PANEL_PAD * 2.0 - 16.0) as i32);

        let wifi_pw_title = Label::new(Some("Wi-Fi Password"));
        wifi_pw_title.add_css_class("ctrl-wifi-pw-title");
        wifi_pw_title.set_halign(Align::Start);
        wifi_pw_title.set_ellipsize(pango::EllipsizeMode::End);
        wifi_pw_box.append(&wifi_pw_title);

        let wifi_pw_entry = PasswordEntry::new();
        wifi_pw_entry.add_css_class("ctrl-wifi-pw-entry");
        wifi_pw_entry.set_show_peek_icon(true);
        wifi_pw_entry.set_placeholder_text(Some("Enter password…"));
        wifi_pw_box.append(&wifi_pw_entry);

        let pw_actions = GtkBox::new(Orientation::Horizontal, 8);
        pw_actions.set_halign(Align::End);
        let pw_cancel = Button::with_label("Cancel");
        pw_cancel.add_css_class("ctrl-wifi-pw-cancel");
        let pw_join = Button::with_label("Join");
        pw_join.add_css_class("ctrl-wifi-pw-join");
        pw_actions.append(&pw_cancel);
        pw_actions.append(&pw_join);
        wifi_pw_box.append(&pw_actions);

        let overlay = Overlay::new();
        overlay.set_child(Some(&area));
        overlay.add_overlay(&wifi_pw_box);
        window.set_child(Some(&overlay));

        let anim_mode = config.borrow().animation_mode;
        let mut model = ControlsModel::default();
        model.layout = ControlsLayoutState::load();
        let initial_h = compute_panel_height(&model).clamp(180.0, SURFACE_H as f64 - 20.0);
        let spec = FluidSpec {
            origin: AnchorOrigin::BottomRight,
            target_w: PANEL_W,
            target_h: initial_h,
            corner_radius: 24.0,
        };

        let runtime = Rc::new(RefCell::new(ControlsRuntime {
            model,
            contour: FluidContour::new(spec),
            anim_mode,
            anim_panel_h: initial_h,
            anim_panel_h_vel: 0.0,
            target_panel_h: initial_h,
            drawer_t: 0.0,
            last_tick_us: None,
            open: false,
            closing: false,
            generation: 0,
            opened_by: OpenTriggerSource::Shortcut,
            pointer_inside: false,
            pointer_xy: None,
            cursor_name: None,
            active_drag: None,
            last_slider_emit: None,
            hits: ControlsHitMap::default(),
            on_command: None,
            on_osd: None,
        }));

        let rt_draw = runtime.clone();
        area.set_draw_func(move |_, cr, w, h| {
            let mut rt = rt_draw.borrow_mut();
            let mut hits = ControlsHitMap::default();
            draw_system_controls(
                cr,
                w as f64,
                h as f64,
                &rt.contour,
                rt.anim_mode,
                rt.anim_panel_h,
                rt.drawer_t,
                &rt.model,
                rt.pointer_xy,
                &mut hits,
            );
            rt.hits = hits;
        });

        let handle = Self {
            window: window.clone(),
            area: area.clone(),
            wifi_pw_box: wifi_pw_box.clone(),
            wifi_pw_title: wifi_pw_title.clone(),
            wifi_pw_entry: wifi_pw_entry.clone(),
            backdrop,
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
            leave_token: Rc::new(Cell::new(0)),
        };

        // Wire inline Wi-Fi password overlay buttons (Join / Enter / Cancel).
        {
            let h_cancel = handle.clone();
            pw_cancel.connect_clicked(move |_| {
                h_cancel.hide_wifi_password();
            });

            let submit_pw: Rc<dyn Fn()> = {
                let h_sub = handle.clone();
                Rc::new(move || {
                    let pw = h_sub.wifi_pw_entry.text().to_string();
                    if pw.is_empty() {
                        return;
                    }
                    let ssid = {
                        let mut rt = h_sub.runtime.borrow_mut();
                        let Some(ssid) = rt.model.wifi_password_ssid.take() else {
                            return;
                        };
                        rt.model.drawer_loading = true;
                        rt.model.wifi_status = Some(format!("Connecting to {ssid}…"));
                        rt.emit(SystemControlCommand::ConnectWifi {
                            ssid: ssid.clone(),
                            password: Some(pw),
                        });
                        rt.emit_osd(OsdKind::Wifi, 50, false, format!("Connecting · {ssid}"));
                        ssid
                    };
                    let _ = ssid;
                    h_sub.wifi_pw_entry.set_text("");
                    h_sub.wifi_pw_box.set_visible(false);
                    h_sub.area.queue_draw();
                })
            };
            {
                let sub = submit_pw.clone();
                pw_join.connect_clicked(move |_| sub());
            }
            {
                let sub = submit_pw.clone();
                wifi_pw_entry.connect_activate(move |_| sub());
            }
        }

        // 1. Escape closes Wi-Fi password prompt or exits Edit Mode first, or closes the panel.
        let key = EventControllerKey::new();
        {
            let h = handle.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk::Key::Escape {
                    if h.wifi_pw_box.is_visible() {
                        h.hide_wifi_password();
                        return glib::Propagation::Stop;
                    }
                    let was_editing = {
                        let mut rt = h.runtime.borrow_mut();
                        if rt.model.edit_mode {
                            rt.model.edit_mode = false;
                            rt.sync_panel_height(&h.window);
                            true
                        } else {
                            false
                        }
                    };
                    if was_editing {
                        h.area.queue_draw();
                    } else {
                        h.close();
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
        }
        window.add_controller(key);

        // 2. Pointer hover + adaptive cursor (`nwse-resize` on resize grips, `grab` on edit widgets, `pointer` on buttons).
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_enter(move |_, x, y| {
                h.leave_token.set(h.leave_token.get().wrapping_add(1));
                let next_cursor = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_inside = true;
                    rt.pointer_xy = Some((x, y));
                    let c = cursor_for_hit(rt.hits.at(x, y), rt.model.edit_mode);
                    let changed = rt.cursor_name != c;
                    rt.cursor_name = c;
                    changed.then_some(c)
                };
                if let Some(c) = next_cursor {
                    h.area.set_cursor_from_name(c);
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_motion(move |_, x, y| {
                let next_cursor = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_xy = Some((x, y));
                    let c = cursor_for_hit(rt.hits.at(x, y), rt.model.edit_mode);
                    let changed = rt.cursor_name != c;
                    rt.cursor_name = c;
                    changed.then_some(c)
                };
                if let Some(c) = next_cursor {
                    h.area.set_cursor_from_name(c);
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_leave(move |_| {
                let (should_schedule_close, reset_cursor) = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_inside = false;
                    rt.pointer_xy = None;
                    let had = rt.cursor_name.is_some();
                    rt.cursor_name = None;
                    (
                        rt.open
                            && !rt.closing
                            && !rt.model.edit_mode
                            && rt.opened_by == OpenTriggerSource::EdgeDwell,
                        had,
                    )
                };
                if reset_cursor {
                    h.area.set_cursor_from_name(None);
                }
                h.area.queue_draw();

                if should_schedule_close {
                    let token = h.leave_token.get().wrapping_add(1);
                    h.leave_token.set(token);
                    let h_close = h.clone();
                    glib::timeout_add_local_once(
                        Duration::from_millis(DWELL_LEAVE_RETRACT_MS),
                        move || {
                            if h_close.leave_token.get() == token
                                && !h_close.runtime.borrow().pointer_inside
                                && !h_close.runtime.borrow().model.edit_mode
                            {
                                h_close.close();
                            }
                        },
                    );
                }
            });
        }
        area.add_controller(motion);

        // 3. Click handling (left-click: toggle/scrub/edit; right-click on Night Light: cycle warmth preset).
        let click = GestureClick::new();
        click.set_button(0);
        {
            let h = handle.clone();
            click.connect_pressed(move |gesture, _, x, y| {
                let button = gesture.current_button();
                if button == gdk::BUTTON_SECONDARY {
                    let mut rt = h.runtime.borrow_mut();
                    if !rt.model.edit_mode {
                        match rt.hits.at(x, y) {
                            Some(HitTarget::Widget(ControlTileId::NightLight)) => {
                                let next_k = rt.model.cycle_night_light_temp();
                                rt.save_layout();
                                rt.model.hold_tile(ControlTileId::NightLight, 1500);
                                if rt.model.night_light {
                                    rt.emit(SystemControlCommand::SetNightLightTemp(next_k));
                                }
                                rt.emit_osd(
                                    OsdKind::NightLight,
                                    100,
                                    !rt.model.night_light,
                                    format!("Night Light · {next_k}K"),
                                );
                            }
                            Some(HitTarget::Widget(ControlTileId::Wifi)) => {
                                if rt.model.active_drawer == Some(DetailDrawer::Wifi) {
                                    rt.model.active_drawer = None;
                                    rt.model.wifi_password_ssid = None;
                                    h.wifi_pw_box.set_visible(false);
                                } else {
                                    rt.model.active_drawer = Some(DetailDrawer::Wifi);
                                    rt.model.wifi_status = None;
                                    rt.model.drawer_loading = true;
                                    rt.emit(SystemControlCommand::ScanWifi { rescan: false });
                                }
                                rt.sync_panel_height(&h.window);
                            }
                            Some(HitTarget::Widget(ControlTileId::Bluetooth)) => {
                                if rt.model.active_drawer == Some(DetailDrawer::Bluetooth) {
                                    rt.model.active_drawer = None;
                                } else {
                                    rt.model.active_drawer = Some(DetailDrawer::Bluetooth);
                                    rt.model.drawer_loading = true;
                                    rt.emit(SystemControlCommand::ScanBluetooth);
                                }
                                rt.sync_panel_height(&h.window);
                            }
                            Some(
                                HitTarget::VolumeTrack(_)
                                | HitTarget::VolumeMute
                                | HitTarget::Widget(ControlTileId::VolumeSlider)
                                | HitTarget::Widget(ControlTileId::MuteAudio),
                            ) => {
                                if rt.model.active_drawer == Some(DetailDrawer::AudioMixer) {
                                    rt.model.active_drawer = None;
                                } else {
                                    rt.model.active_drawer = Some(DetailDrawer::AudioMixer);
                                    rt.model.drawer_loading = true;
                                    rt.emit(SystemControlCommand::ScanAudioStreams);
                                }
                                rt.sync_panel_height(&h.window);
                            }
                            _ => {}
                        }
                        drop(rt);
                        h.ensure_ticking();
                        h.area.queue_draw();
                    }
                    return;
                }
                if button != gdk::BUTTON_PRIMARY {
                    return;
                }
                let mut should_close = false;
                let mut open_wallpapers_after_close = false;
                {
                    let mut rt = h.runtime.borrow_mut();
                    let Some(target) = rt.hits.at(x, y) else {
                        return;
                    };
                    match target {
                        HitTarget::EditToggle => {
                            rt.model.edit_mode = !rt.model.edit_mode;
                            rt.model.power_expanded = false;
                            rt.model.confirm_power = None;
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::RemoveWidget(id) => {
                            if rt.model.remove_widget(id) {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                            }
                        }
                        HitTarget::AddWidget(id) => {
                            if rt.model.add_widget(id) {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                            }
                        }
                        HitTarget::ResizeWidget(_) => {}
                        HitTarget::Widget(id) => {
                            if rt.model.edit_mode {
                                return;
                            }
                            match id {
                                ControlTileId::Wifi => {
                                    let next = !rt.model.wifi_enabled;
                                    rt.model.wifi_enabled = next;
                                    if !next {
                                        rt.model.wifi_ssid = None;
                                    }
                                    rt.model.hold_tile(id, 1500);
                                    rt.emit(SystemControlCommand::ToggleWifi(next));
                                    rt.emit_osd(
                                        OsdKind::Wifi,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next { "Wi-Fi On" } else { "Wi-Fi Off" },
                                    );
                                }
                                ControlTileId::Bluetooth => {
                                    let next = !rt.model.bt_enabled;
                                    rt.model.bt_enabled = next;
                                    if !next {
                                        rt.model.bt_device = None;
                                    }
                                    rt.model.hold_tile(id, 1500);
                                    rt.emit(SystemControlCommand::ToggleBluetooth(next));
                                    rt.emit_osd(
                                        OsdKind::Bluetooth,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next {
                                            "Bluetooth On"
                                        } else {
                                            "Bluetooth Off"
                                        },
                                    );
                                }
                                ControlTileId::NightLight => {
                                    let next = !rt.model.night_light;
                                    let temp_k = rt.model.night_light_temp();
                                    rt.model.night_light = next;
                                    rt.model.hold_tile(id, 1500);
                                    rt.emit(SystemControlCommand::ToggleNightLight(next, temp_k));
                                    rt.emit_osd(
                                        OsdKind::NightLight,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next {
                                            format!("Night Light · {temp_k}K")
                                        } else {
                                            "Night Light Off".into()
                                        },
                                    );
                                }
                                ControlTileId::WindowMode => {
                                    let next = !rt.model.active_floating;
                                    rt.model.active_floating = next;
                                    rt.model.hold_tile(id, 1500);
                                    rt.emit(SystemControlCommand::ToggleFloating);
                                    rt.emit_osd(
                                        OsdKind::WindowMode,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next {
                                            "Workspace · Floating"
                                        } else {
                                            "Workspace · Tiled"
                                        },
                                    );
                                }
                                ControlTileId::MuteAudio => {
                                    let next = !rt.model.volume_muted;
                                    rt.model.volume_muted = next;
                                    let pct = rt.model.volume_percent;
                                    rt.model.hold_tile(id, 1200);
                                    rt.model.hold_volume(1200);
                                    rt.emit(SystemControlCommand::ToggleMute);
                                    rt.emit_osd(
                                        OsdKind::Volume,
                                        pct,
                                        next,
                                        if next {
                                            "Muted".into()
                                        } else {
                                            format!("{pct}%")
                                        },
                                    );
                                }
                                ControlTileId::MicMute => {
                                    let next = !rt.model.mic_muted;
                                    rt.model.mic_muted = next;
                                    rt.model.hold_tile(id, 1200);
                                    rt.emit(SystemControlCommand::ToggleMicMute);
                                    rt.emit_osd(
                                        OsdKind::MicMute,
                                        if next { 0 } else { 100 },
                                        next,
                                        if next { "Mic Muted" } else { "Mic Live" },
                                    );
                                }
                                ControlTileId::PowerProfile => {
                                    let next = match rt.model.power_profile.as_str() {
                                        "balanced" => "performance",
                                        "performance" => "power-saver",
                                        _ => "balanced",
                                    };
                                    rt.model.power_profile = next.into();
                                    rt.model.hold_tile(id, 1500);
                                    rt.emit(SystemControlCommand::CyclePowerProfile);
                                    let label = match next {
                                        "performance" => "Performance",
                                        "power-saver" => "Power Saver",
                                        _ => "Balanced",
                                    };
                                    rt.emit_osd(
                                        OsdKind::PowerProfile,
                                        100,
                                        next != "performance",
                                        label,
                                    );
                                }
                                ControlTileId::Caffeine => {
                                    let next = !rt.model.caffeine;
                                    rt.model.caffeine = next;
                                    rt.emit_osd(
                                        OsdKind::Caffeine,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next {
                                            "Keep Awake On"
                                        } else {
                                            "Keep Awake Off"
                                        },
                                    );
                                }
                                ControlTileId::DoNotDisturb => {
                                    let next = !rt.model.dnd;
                                    rt.model.dnd = next;
                                    rt.emit_osd(
                                        OsdKind::DoNotDisturb,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next { "DND On" } else { "DND Off" },
                                    );
                                }
                                ControlTileId::TabletMode => {
                                    let next = !rt.model.tablet_mode;
                                    rt.model.tablet_mode = next;
                                    rt.emit(SystemControlCommand::ToggleTabletMode(next));
                                    rt.emit_osd(
                                        OsdKind::WindowMode,
                                        if next { 100 } else { 0 },
                                        !next,
                                        if next { "Tablet Mode" } else { "Laptop Mode" },
                                    );
                                }
                                ControlTileId::Screenshot => {
                                    rt.emit(SystemControlCommand::TakeScreenshot);
                                    should_close = true;
                                }
                                ControlTileId::ScreenRecord => {
                                    rt.emit(SystemControlCommand::ToggleScreenRecord);
                                    should_close = true;
                                }
                                ControlTileId::VoiceRecord => {
                                    rt.emit(SystemControlCommand::ToggleVoiceRecord);
                                    should_close = true;
                                }
                                ControlTileId::Wallpapers => {
                                    open_wallpapers_after_close = true;
                                    should_close = true;
                                }
                                ControlTileId::VolumeSlider
                                | ControlTileId::BrightnessSlider
                                | ControlTileId::NightLightSlider => {}
                            }
                        }
                        HitTarget::VolumeMute => {
                            if !rt.model.edit_mode {
                                let next = !rt.model.volume_muted;
                                rt.model.volume_muted = next;
                                let pct = rt.model.volume_percent;
                                rt.model.hold_volume(800);
                                rt.emit(SystemControlCommand::ToggleMute);
                                rt.emit_osd(
                                    OsdKind::Volume,
                                    pct,
                                    next,
                                    if next {
                                        "Muted".into()
                                    } else {
                                        format!("{pct}%")
                                    },
                                );
                            }
                        }
                        HitTarget::VolumeTrack(orient) => {
                            if !rt.model.edit_mode
                                && let Some(rect) = rt.hits.vol_track
                            {
                                let pct = slider_percent(x, y, rect, orient, 0, 100);
                                rt.model.volume_percent = pct;
                                rt.model.volume_muted = false;
                                rt.model.hold_volume(700);
                                rt.emit(SystemControlCommand::SetVolume(pct));
                                rt.emit_osd(OsdKind::Volume, pct, false, format!("{pct}%"));
                            }
                        }
                        HitTarget::BrightnessTrack(orient) => {
                            if !rt.model.edit_mode
                                && let Some(rect) = rt.hits.bright_track
                            {
                                let pct = slider_percent(x, y, rect, orient, 2, 100);
                                rt.model.brightness_percent = pct;
                                rt.model.hold_brightness(700);
                                rt.emit(SystemControlCommand::SetBrightness(pct));
                                rt.emit_osd(OsdKind::Brightness, pct, false, format!("{pct}%"));
                            }
                        }
                        HitTarget::NightLightTrack(orient) => {
                            if !rt.model.edit_mode
                                && let Some(rect) = rt.hits.night_track
                            {
                                let temp_k = slider_temp_k(x, y, rect, orient);
                                rt.model.set_night_light_temp(temp_k);
                                rt.model.night_light = true;
                                rt.model.hold_tile(ControlTileId::NightLight, 1500);
                                rt.save_layout();
                                rt.emit(SystemControlCommand::SetNightLightTemp(temp_k));
                                rt.emit_osd(
                                    OsdKind::NightLight,
                                    100,
                                    false,
                                    format!("Night Light · {temp_k}K"),
                                );
                            }
                        }
                        HitTarget::OpenSettings => {
                            rt.emit(SystemControlCommand::OpenSettings);
                            should_close = true;
                        }
                        HitTarget::PowerToggle => {
                            rt.emit(SystemControlCommand::OpenPowerMenu);
                            should_close = true;
                        }
                        HitTarget::PowerCancel => {
                            rt.model.power_expanded = false;
                            rt.model.confirm_power = None;
                        }
                        HitTarget::PowerAction(action) => {
                            if let Some(confirmed) = rt.model.request_power_action(action) {
                                rt.emit(SystemControlCommand::Power(confirmed));
                                should_close = true;
                            }
                        }
                        HitTarget::DrawerClose => {
                            rt.model.active_drawer = None;
                            rt.model.wifi_password_ssid = None;
                            h.wifi_pw_box.set_visible(false);
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::DrawerRefresh => {
                            if let Some(drawer) = rt.model.active_drawer {
                                rt.model.drawer_loading = true;
                                match drawer {
                                    DetailDrawer::Wifi => {
                                        rt.model.wifi_status = Some("Scanning…".into());
                                        rt.emit(SystemControlCommand::ScanWifi { rescan: true });
                                    }
                                    DetailDrawer::Bluetooth => {
                                        rt.emit(SystemControlCommand::ScanBluetooth)
                                    }
                                    DetailDrawer::AudioMixer => {
                                        rt.emit(SystemControlCommand::ScanAudioStreams)
                                    }
                                }
                            }
                        }
                        HitTarget::ConnectWifi(idx) => {
                            if let Some(net) = rt.model.wifi_networks.get(idx).cloned() {
                                if net.active {
                                    rt.model.drawer_loading = true;
                                    rt.model.wifi_status =
                                        Some(format!("Disconnecting {}…", net.ssid));
                                    rt.emit(SystemControlCommand::DisconnectWifi(net.ssid.clone()));
                                    rt.emit_osd(
                                        OsdKind::Wifi,
                                        0,
                                        true,
                                        format!("Disconnecting · {}", net.ssid),
                                    );
                                } else if net.secured && !net.saved {
                                    rt.model.wifi_password_ssid = Some(net.ssid.clone());
                                    h.wifi_pw_title
                                        .set_text(&format!("Password for {}", net.ssid));
                                    h.wifi_pw_entry.set_text("");
                                    h.wifi_pw_box.set_visible(true);
                                    h.wifi_pw_entry.grab_focus();
                                } else {
                                    rt.model.drawer_loading = true;
                                    rt.model.wifi_status =
                                        Some(format!("Connecting to {}…", net.ssid));
                                    rt.emit(SystemControlCommand::ConnectWifi {
                                        ssid: net.ssid.clone(),
                                        password: None,
                                    });
                                    rt.emit_osd(
                                        OsdKind::Wifi,
                                        net.signal,
                                        false,
                                        format!("Connecting · {}", net.ssid),
                                    );
                                }
                            }
                        }
                        HitTarget::ToggleBt(idx) => {
                            if let Some(dev) = rt.model.bt_devices.get(idx).cloned() {
                                let connect = !dev.connected;
                                rt.model.drawer_loading = true;
                                rt.emit(SystemControlCommand::ToggleBtDevice {
                                    mac: dev.mac,
                                    connect,
                                });
                                rt.emit_osd(
                                    OsdKind::Bluetooth,
                                    if connect { 100 } else { 0 },
                                    !connect,
                                    format!(
                                        "{} · {}",
                                        if connect {
                                            "Connecting"
                                        } else {
                                            "Disconnecting"
                                        },
                                        dev.name
                                    ),
                                );
                            }
                        }
                        HitTarget::AppStreamMute(id) => {
                            if let Some(st) = rt.model.audio_streams.iter_mut().find(|s| s.id == id)
                            {
                                st.muted = !st.muted;
                            }
                            rt.emit(SystemControlCommand::ToggleAppStreamMute(id));
                        }
                        HitTarget::AppStreamBar(id) => {
                            if let Some((_, rect)) = rt
                                .hits
                                .targets
                                .iter()
                                .find(|(t, _)| *t == HitTarget::AppStreamBar(id))
                                .copied()
                            {
                                let pct = (((x - rect.x) / rect.w.max(1.0)).clamp(0.0, 1.0) * 100.0)
                                    .round() as u8;
                                if let Some(st) =
                                    rt.model.audio_streams.iter_mut().find(|s| s.id == id)
                                {
                                    st.volume = pct;
                                    st.muted = false;
                                }
                                rt.emit(SystemControlCommand::SetAppStreamVolume {
                                    id,
                                    percent: pct,
                                });
                            }
                        }
                    }
                }
                h.ensure_ticking();
                h.area.queue_draw();
                if should_close {
                    h.close();
                }
                if open_wallpapers_after_close {
                    h.runtime
                        .borrow()
                        .emit(SystemControlCommand::OpenWallpapers);
                }
            });
        }
        area.add_controller(click);

        // 4. Drag:
        //    - In Edit Mode: drag bottom-right corner grip to dynamically resize ANY widget (col_span × row_span),
        //      or drag widget body to reorder!
        //    - In Normal Mode: smooth horizontal or vertical scrub on Volume & Brightness sliders!
        let drag = GestureDrag::new();
        {
            let h = handle.clone();
            drag.connect_drag_begin(move |_, start_x, start_y| {
                let mut rt = h.runtime.borrow_mut();
                if rt.model.edit_mode {
                    if let Some(HitTarget::ResizeWidget(id)) = rt.hits.at(start_x, start_y) {
                        if let Some((_, r)) = rt.hits.widget_rects.iter().find(|(w, _)| w.id == id)
                        {
                            let orig_panel_h = rt.contour.spec().target_h;
                            rt.active_drag = Some(ActiveDrag::ResizeWidget {
                                id,
                                orig_w: r.w,
                                orig_h: r.h,
                                orig_panel_h,
                            });
                        }
                    } else if let Some(w) = rt.hits.widget_at(start_x, start_y) {
                        rt.active_drag = Some(ActiveDrag::ReorderWidget(w.id));
                    } else {
                        rt.active_drag = None;
                    }
                } else {
                    rt.active_drag = match rt.hits.at(start_x, start_y) {
                        Some(HitTarget::VolumeTrack(o)) => {
                            rt.model.hold_volume(2000);
                            Some(ActiveDrag::Volume(o))
                        }
                        Some(HitTarget::BrightnessTrack(o)) => {
                            rt.model.hold_brightness(2000);
                            Some(ActiveDrag::Brightness(o))
                        }
                        Some(HitTarget::NightLightTrack(o)) => {
                            rt.model.hold_tile(ControlTileId::NightLight, 2000);
                            Some(ActiveDrag::NightLight(o))
                        }
                        _ => None,
                    };
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_update(move |gesture, off_x, off_y| {
                let Some((sx, sy)) = gesture.start_point() else {
                    return;
                };
                let cur_x = sx + off_x;
                let cur_y = sy + off_y;
                let mut changed = false;
                {
                    let mut rt = h.runtime.borrow_mut();
                    let now = Instant::now();
                    let throttle_ok = rt
                        .last_slider_emit
                        .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(35));
                    match rt.active_drag {
                        Some(ActiveDrag::Volume(orient)) => {
                            if let Some(rect) = rt.hits.vol_track {
                                let pct = slider_percent(cur_x, cur_y, rect, orient, 0, 100);
                                rt.model.hold_volume(1500);
                                if pct != rt.model.volume_percent || rt.model.volume_muted {
                                    rt.model.volume_percent = pct;
                                    rt.model.volume_muted = false;
                                    rt.emit_osd(OsdKind::Volume, pct, false, format!("{pct}%"));
                                    if throttle_ok {
                                        rt.last_slider_emit = Some(now);
                                        rt.emit(SystemControlCommand::SetVolume(pct));
                                    }
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveDrag::Brightness(orient)) => {
                            if let Some(rect) = rt.hits.bright_track {
                                let pct = slider_percent(cur_x, cur_y, rect, orient, 2, 100);
                                rt.model.hold_brightness(1500);
                                if pct != rt.model.brightness_percent {
                                    rt.model.brightness_percent = pct;
                                    rt.emit_osd(OsdKind::Brightness, pct, false, format!("{pct}%"));
                                    if throttle_ok {
                                        rt.last_slider_emit = Some(now);
                                        rt.emit(SystemControlCommand::SetBrightness(pct));
                                    }
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveDrag::NightLight(orient)) => {
                            if let Some(rect) = rt.hits.night_track {
                                let temp_k = slider_temp_k(cur_x, cur_y, rect, orient);
                                rt.model.hold_tile(ControlTileId::NightLight, 1500);
                                if temp_k != rt.model.night_light_temp() || !rt.model.night_light {
                                    rt.model.set_night_light_temp(temp_k);
                                    rt.model.night_light = true;
                                    rt.emit_osd(
                                        OsdKind::NightLight,
                                        100,
                                        false,
                                        format!("Night Light · {temp_k}K"),
                                    );
                                    if throttle_ok {
                                        rt.last_slider_emit = Some(now);
                                        rt.emit(SystemControlCommand::SetNightLightTemp(temp_k));
                                    }
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveDrag::ResizeWidget {
                            id,
                            orig_w,
                            orig_h,
                            orig_panel_h,
                        }) => {
                            let cur_panel_h = rt.contour.spec().target_h;
                            let adjusted_off_y = off_y + (cur_panel_h - orig_panel_h);
                            let new_w = (orig_w + off_x).max(CELL_W * 0.6);
                            let new_h = (orig_h + adjusted_off_y).max(CELL_H * 0.6);
                            let cw = ((new_w + GRID_GAP) / (CELL_W + GRID_GAP))
                                .round()
                                .clamp(1.0, GRID_COLS as f64)
                                as u8;
                            let rh = ((new_h + GRID_GAP) / (CELL_H + GRID_GAP))
                                .round()
                                .clamp(1.0, 3.0) as u8;
                            if rt.model.resize_widget(id, cw, rh) {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                                changed = true;
                            }
                        }
                        Some(ActiveDrag::ReorderWidget(dragged)) => {
                            if let Some(target) = rt.hits.widget_at(cur_x, cur_y)
                                && rt.model.reorder_widget(dragged, target.id)
                            {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                                changed = true;
                            }
                        }
                        None => {}
                    }
                }
                if changed {
                    h.area.queue_draw();
                }
            });
        }
        {
            let h = handle.clone();
            drag.connect_drag_end(move |_, _, _| {
                let mut rt = h.runtime.borrow_mut();
                match rt.active_drag.take() {
                    Some(ActiveDrag::Volume(_)) => {
                        let pct = rt.model.volume_percent;
                        rt.model.hold_volume(700);
                        rt.emit(SystemControlCommand::SetVolume(pct));
                    }
                    Some(ActiveDrag::Brightness(_)) => {
                        let pct = rt.model.brightness_percent;
                        rt.model.hold_brightness(700);
                        rt.emit(SystemControlCommand::SetBrightness(pct));
                    }
                    Some(ActiveDrag::NightLight(_)) => {
                        let temp_k = rt.model.night_light_temp();
                        rt.model.hold_tile(ControlTileId::NightLight, 1500);
                        rt.save_layout();
                        rt.emit(SystemControlCommand::SetNightLightTemp(temp_k));
                    }
                    _ => {}
                }
                rt.last_slider_emit = None;
            });
        }
        area.add_controller(drag);

        handle
    }

    pub fn set_command_handler(&self, handler: impl Fn(SystemControlCommand) + 'static) {
        self.runtime.borrow_mut().on_command = Some(Rc::new(handler));
    }

    pub fn set_osd_handler(&self, handler: impl Fn(OsdEvent) + 'static) {
        self.runtime.borrow_mut().on_osd = Some(Rc::new(handler));
    }

    pub fn set_recording_state(&self, screen: bool, voice: bool) {
        let mut rt = self.runtime.borrow_mut();
        rt.model.screen_recording = screen;
        rt.model.voice_recording = voice;
        if self.window.is_visible() {
            self.area.queue_draw();
        }
    }

    pub fn set_accent_rgb(&self, rgb: [u8; 3]) {
        self.runtime.borrow_mut().model.set_accent_rgb(rgb);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn apply_snapshot(&self, snap: SystemControlSnapshot) {
        self.runtime.borrow_mut().model.apply_snapshot(snap);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_battery(&self, percent: u8, charging: bool) {
        self.runtime
            .borrow_mut()
            .model
            .set_battery(percent, charging);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_volume(&self, percent: u8, muted: bool) {
        let mut rt = self.runtime.borrow_mut();
        if rt.model.is_volume_held() || matches!(rt.active_drag, Some(ActiveDrag::Volume(_))) {
            return;
        }
        rt.model.volume_percent = percent.min(100);
        rt.model.volume_muted = muted;
        let open = rt.open;
        drop(rt);
        if open {
            self.area.queue_draw();
        }
    }

    pub fn set_brightness(&self, percent: u8) {
        let mut rt = self.runtime.borrow_mut();
        if rt.model.is_brightness_held()
            || matches!(rt.active_drag, Some(ActiveDrag::Brightness(_)))
        {
            return;
        }
        rt.model.brightness_percent = percent.clamp(2, 100);
        let open = rt.open;
        drop(rt);
        if open {
            self.area.queue_draw();
        }
    }

    pub fn is_open(&self) -> bool {
        let rt = self.runtime.borrow();
        rt.open && !rt.closing
    }

    fn hide_wifi_password(&self) {
        self.runtime.borrow_mut().model.wifi_password_ssid = None;
        self.wifi_pw_entry.set_text("");
        self.wifi_pw_box.set_visible(false);
        self.area.queue_draw();
    }

    pub fn open(&self, source: OpenTriggerSource, monitor: Option<&gdk::Monitor>) {
        set_target_monitor(&self.window, monitor);
        self.leave_token.set(self.leave_token.get().wrapping_add(1));
        self.wifi_pw_box.set_visible(false);

        let (anim, target_h) = {
            let mut rt = self.runtime.borrow_mut();
            rt.open = true;
            rt.closing = false;
            rt.generation = rt.generation.wrapping_add(1);
            rt.opened_by = source;
            rt.model.reset_transient();
            let h = compute_panel_height(&rt.model).clamp(180.0, SURFACE_H as f64 - 20.0);
            rt.anim_panel_h = h;
            rt.anim_panel_h_vel = 0.0;
            rt.target_panel_h = h;
            rt.drawer_t = 0.0;
            rt.last_tick_us = None;
            rt.contour.set_target_size(PANEL_W, h);
            let mode = rt.anim_mode;
            rt.contour.start_open(mode);
            rt.emit(SystemControlCommand::Refresh);
            (mode, h)
        };

        let h_dismiss = self.clone();
        self.backdrop.show(
            monitor,
            Rc::new(move || {
                h_dismiss.close();
            }),
        );

        self.window.present();
        apply_settled_input_region(
            &self.window,
            FluidSpec {
                origin: AnchorOrigin::BottomRight,
                target_w: PANEL_W,
                target_h,
                corner_radius: 24.0,
            },
            SURFACE_W,
            SURFACE_H,
        );
        self.area.queue_draw();
        if anim != AnimationMode::Off {
            self.ensure_ticking();
        }
    }

    pub fn close(&self) {
        self.wifi_pw_box.set_visible(false);
        let (should_close, anim, generation) = {
            let mut rt = self.runtime.borrow_mut();
            if !rt.open || rt.closing {
                return;
            }
            rt.closing = true;
            rt.model.reset_transient();
            let mode = rt.anim_mode;
            rt.contour.start_close(mode);
            (true, mode, rt.generation)
        };
        if !should_close {
            return;
        }

        self.backdrop.hide();
        self.area.queue_draw();
        if anim == AnimationMode::Off {
            self.finish_close(generation);
        } else {
            self.ensure_ticking();
        }
    }

    pub fn toggle(&self, monitor: Option<&gdk::Monitor>) {
        if self.is_open() {
            self.close();
        } else {
            self.open(OpenTriggerSource::Shortcut, monitor);
        }
    }

    pub fn reload_config(&self, cfg: &RivetConfig) {
        self.runtime.borrow_mut().anim_mode = cfg.animation_mode;
        self.area.queue_draw();
    }

    fn finish_close(&self, generation: u64) {
        let mut rt = self.runtime.borrow_mut();
        if rt.generation != generation {
            return;
        }
        rt.open = false;
        rt.closing = false;
        drop(rt);
        let win = self.window.clone();
        glib::idle_add_local_once(move || {
            win.set_visible(false);
        });
    }

    fn ensure_ticking(&self) {
        if self.ticking.replace(true) {
            return;
        }
        let h = self.clone();
        self.area.add_tick_callback(move |widget, frame_clock| {
            let now_us = frame_clock.frame_time();
            let (keep_ticking, finished_close_gen, settled_input_h) = {
                let mut rt = h.runtime.borrow_mut();
                let dt = match rt.last_tick_us {
                    Some(prev) => ((now_us - prev) as f64 / 1_000_000.0).clamp(0.001, 0.032),
                    None => 1.0 / 60.0,
                };
                rt.last_tick_us = Some(now_us);
                let mode = rt.anim_mode;
                let mut keep = rt.contour.tick(now_us, mode);

                // Smooth damped spring for panel height transitions (grid <-> Wi-Fi/BT drawer <-> edit mode).
                let target_h = rt.target_panel_h;
                let drawer_target = if rt.model.active_drawer.is_some() && !rt.model.edit_mode {
                    1.0
                } else {
                    0.0
                };
                if mode == AnimationMode::Off {
                    rt.anim_panel_h = target_h;
                    rt.anim_panel_h_vel = 0.0;
                    rt.drawer_t = drawer_target;
                } else {
                    let sub_dt = dt * 0.25;
                    for _ in 0..4 {
                        let accel =
                            380.0 * (target_h - rt.anim_panel_h) - 33.5 * rt.anim_panel_h_vel;
                        rt.anim_panel_h_vel += accel * sub_dt;
                        rt.anim_panel_h += rt.anim_panel_h_vel * sub_dt;
                    }
                    let rate = 1.0 - (-16.0 * dt).exp();
                    rt.drawer_t += (drawer_target - rt.drawer_t) * rate;
                    if (rt.drawer_t - drawer_target).abs() < 0.004 {
                        rt.drawer_t = drawer_target;
                    }
                }
                let cur_h = rt.anim_panel_h;
                rt.contour.set_target_size(PANEL_W, cur_h);

                let height_moving =
                    (rt.anim_panel_h - target_h).abs() > 0.4 || rt.anim_panel_h_vel.abs() > 1.5;
                let drawer_moving = (rt.drawer_t - drawer_target).abs() > 0.004;
                if !height_moving {
                    rt.anim_panel_h = target_h;
                    rt.anim_panel_h_vel = 0.0;
                    rt.contour.set_target_size(PANEL_W, target_h);
                }
                keep = keep || height_moving || drawer_moving;

                let finished_gen = if !keep && rt.closing {
                    Some(rt.generation)
                } else {
                    None
                };
                let settled_h = if !keep && rt.open && !rt.closing {
                    Some(target_h)
                } else {
                    None
                };
                (keep, finished_gen, settled_h)
            };
            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                h.runtime.borrow_mut().last_tick_us = None;
                h.ticking.set(false);
                if let Some(sh) = settled_input_h {
                    apply_settled_input_region(
                        &h.window,
                        FluidSpec {
                            origin: AnchorOrigin::BottomRight,
                            target_w: PANEL_W,
                            target_h: sh,
                            corner_radius: 24.0,
                        },
                        SURFACE_W,
                        SURFACE_H,
                    );
                }
                if let Some(gen_id) = finished_close_gen {
                    h.finish_close(gen_id);
                }
                glib::ControlFlow::Break
            }
        });
    }
}

fn cursor_for_hit(hit: Option<HitTarget>, edit_mode: bool) -> Option<&'static str> {
    match hit? {
        HitTarget::ResizeWidget(_) => Some("nwse-resize"),
        HitTarget::Widget(_) if edit_mode => Some("grab"),
        _ => Some("pointer"),
    }
}

fn compute_panel_height(model: &ControlsModel) -> f64 {
    if model.active_drawer.is_some() && !model.edit_mode {
        return (PANEL_PAD * 2.0 + 36.0 + 10.0 + 244.0).min(SURFACE_H as f64 - 20.0);
    }
    let mut h = PANEL_PAD * 2.0 + 36.0; // header
    let (_, rows) = pack_widgets(&model.layout.widgets);
    if rows > 0 {
        h += 10.0 + rows as f64 * CELL_H + (rows.saturating_sub(1)) as f64 * GRID_GAP;
    }
    if model.edit_mode {
        let avail = model.available_widgets().len();
        if avail > 0 {
            let a_rows = avail.div_ceil(4);
            h += 10.0 + 28.0 + a_rows as f64 * 32.0 + 10.0;
        } else {
            h += 10.0 + 30.0;
        }
    }
    h
}

fn slider_percent(
    x: f64,
    y: f64,
    track: RectF,
    orient: SliderOrientation,
    min_pct: u8,
    max_pct: u8,
) -> u8 {
    let frac = match orient {
        SliderOrientation::Horizontal => ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0),
        SliderOrientation::Vertical => (1.0 - (y - track.y) / track.h.max(1.0)).clamp(0.0, 1.0),
    };
    let raw = min_pct as f64 + frac * (max_pct - min_pct) as f64;
    raw.round().clamp(min_pct as f64, max_pct as f64) as u8
}

/// Maps slider position to Night Light color temperature (0 = cool 6000K, 1 = warm 2200K),
/// rounded to crisp 100K increments.
fn slider_temp_k(x: f64, y: f64, track: RectF, orient: SliderOrientation) -> u16 {
    let frac = match orient {
        SliderOrientation::Horizontal => ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0),
        SliderOrientation::Vertical => (1.0 - (y - track.y) / track.h.max(1.0)).clamp(0.0, 1.0),
    };
    let span = (NIGHT_LIGHT_MAX_K - NIGHT_LIGHT_MIN_K) as f64;
    let raw = NIGHT_LIGHT_MAX_K as f64 - frac * span;
    let rounded = (raw / 100.0).round() * 100.0;
    rounded.clamp(NIGHT_LIGHT_MIN_K as f64, NIGHT_LIGHT_MAX_K as f64) as u16
}

/// Converts the wallpaper RGB into a solid, vivid One UI / Material You accent color
/// while strictly preserving the wallpaper's hue.
fn resolve_solid_wallpaper_accent(rgb: (f64, f64, f64)) -> ((f64, f64, f64), bool) {
    let r = rgb.0.clamp(0.0, 1.0);
    let g = rgb.1.clamp(0.0, 1.0);
    let b = rgb.2.clamp(0.0, 1.0);

    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let l = (max + min) * 0.5;

    let (h, s) = if delta < 1e-4 {
        (0.0, 0.0)
    } else {
        let s = delta / (1.0 - (2.0 * l - 1.0).abs());
        let h = if (max - r).abs() < 1e-5 {
            ((g - b) / delta).rem_euclid(6.0) / 6.0
        } else if (max - g).abs() < 1e-5 {
            ((b - r) / delta + 2.0) / 6.0
        } else {
            ((r - g) / delta + 4.0) / 6.0
        };
        (h, s)
    };

    let target_s = if s < 0.08 {
        0.0
    } else {
        (s * 1.35).clamp(0.54, 0.84)
    };
    let target_l = if s < 0.08 { 0.86 } else { l.clamp(0.46, 0.62) };

    let (fr, fg, fb) = hsl_to_rgb(h, target_s, target_l);
    let final_luma = 0.2126 * fr + 0.7152 * fg + 0.0722 * fb;
    ((fr, fg, fb), final_luma > 0.58)
}

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (f64, f64, f64) {
    if s <= 1e-4 {
        return (l, l, l);
    }
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let hue2rgb = |mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (hue2rgb(h + 1.0 / 3.0), hue2rgb(h), hue2rgb(h - 1.0 / 3.0))
}

#[allow(clippy::too_many_arguments)]
fn draw_system_controls(
    cr: &cairo::Context,
    view_w: f64,
    view_h: f64,
    contour: &FluidContour,
    anim_mode: AnimationMode,
    anim_panel_h: f64,
    drawer_t: f64,
    model: &ControlsModel,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    let pts = contour.sample_polygon(view_w, view_h);
    if pts.len() < 3 {
        return;
    }
    let bg_alpha = contour.surface_alpha(anim_mode);
    if bg_alpha <= 0.01 {
        return;
    }

    // 1. Bottom-right fluid AMOLED black membrane welded to bottom + right edges.
    cr.save().ok();
    cr.new_path();
    cr.move_to(pts[0].x, pts[0].y);
    for pt in &pts[1..] {
        cr.line_to(pt.x, pt.y);
    }
    cr.close_path();
    cr.set_source_rgba(0.0, 0.0, 0.0, bg_alpha);
    let _ = cr.fill_preserve();
    cr.clip();

    let alpha = contour.content_opacity() * bg_alpha;
    if alpha <= 0.02 {
        cr.restore().ok();
        return;
    }

    let (accent, dark_ink) = resolve_solid_wallpaper_accent(model.accent_rgb);
    let card_bg = (
        0.055 + accent.0 * 0.022,
        0.055 + accent.1 * 0.022,
        0.064 + accent.2 * 0.026,
    );
    let item_hover = (
        0.118 + accent.0 * 0.048,
        0.118 + accent.1 * 0.048,
        0.130 + accent.2 * 0.054,
    );
    let header_glass = HollowGlassParams {
        thickness_px: 8.5,
        lift_px: 8.0,
        fresnel_scale: 1.20,
        inner_light_strength: 1.15,
        ..HollowGlassParams::default()
    };

    let panel_h = anim_panel_h.clamp(180.0, view_h - 20.0);
    let px = (view_w - PANEL_W).round();
    let py = (view_h - panel_h).round();
    let inner_x = px + PANEL_PAD;
    let inner_w = PANEL_W - PANEL_PAD * 2.0; // 312 px
    let mut cur_y = py + PANEL_PAD;

    // ── Header Bar ──
    let header_h = 36.0;
    if model.edit_mode {
        draw_pango_text(
            cr,
            "Drag corner to resize · Drag to move",
            inner_x + 2.0,
            cur_y + 10.0,
            inner_w - 72.0,
            "Inter Medium 8.2",
            pango::Alignment::Left,
            (0.76, 0.78, 0.84, alpha),
        );
        let done_w = 62.0;
        let done_rect = RectF {
            x: inner_x + inner_w - done_w,
            y: cur_y + 2.0,
            w: done_w,
            h: 32.0,
        };
        hits.targets.push((HitTarget::EditToggle, done_rect));
        let done_hov = pointer_xy.is_some_and(|(mx, my)| done_rect.contains(mx, my));
        let boost = if done_hov { 0.92 } else { 0.80 };
        let done_light = InnerLight {
            x: done_rect.w * 0.5,
            y: done_rect.h * 0.5,
            radius: 28.0,
            r: (accent.0 * 1.15).min(1.0),
            g: (accent.1 * 1.15).min(1.0),
            b: (accent.2 * 1.15).min(1.0),
            intensity: (if done_hov { 1.35 } else { 0.95 }) * alpha,
        };
        draw_tinted_liquid_glass_pill(
            cr,
            done_rect.x,
            done_rect.y,
            done_rect.w,
            done_rect.h,
            16.0,
            (
                (accent.0 * boost).min(1.0),
                (accent.1 * boost).min(1.0),
                (accent.2 * boost).min(1.0),
            ),
            alpha,
            &header_glass,
            &[done_light],
        );
        draw_pango_text(
            cr,
            "Done",
            done_rect.x,
            done_rect.y + 8.0,
            done_rect.w,
            "Inter SemiBold 9",
            pango::Alignment::Center,
            ink_color(dark_ink, alpha),
        );
    } else if model.power_expanded {
        let cancel_w = 32.0;
        let btn_gap = 5.0;
        let action_w = ((inner_w - cancel_w - btn_gap * 5.0) / 5.0).floor();
        let actions = [
            (PowerAction::Lock, "Lock"),
            (PowerAction::Logout, "Logout"),
            (PowerAction::Suspend, "Sleep"),
            (PowerAction::Reboot, "Reboot"),
            (PowerAction::PowerOff, "Off"),
        ];
        for (idx, (act, label)) in actions.iter().enumerate() {
            let bx = inner_x + idx as f64 * (action_w + btn_gap);
            let rect = RectF {
                x: bx,
                y: cur_y + 1.0,
                w: action_w,
                h: 34.0,
            };
            hits.targets.push((HitTarget::PowerAction(*act), rect));
            let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
            let armed = model.confirm_power == Some(*act);
            let base = if armed {
                (0.86, 0.22, 0.19)
            } else if hov {
                item_hover
            } else {
                card_bg
            };
            let p_light = InnerLight {
                x: rect.w * 0.5,
                y: rect.h * 0.5,
                radius: 26.0,
                r: if armed {
                    1.0
                } else if hov {
                    accent.0
                } else {
                    0.82
                },
                g: if armed {
                    0.35
                } else if hov {
                    accent.1
                } else {
                    0.86
                },
                b: if armed {
                    0.32
                } else if hov {
                    accent.2
                } else {
                    0.95
                },
                intensity: (if armed || hov { 1.15 } else { 0.35 }) * alpha,
            };
            draw_tinted_liquid_glass_pill(
                cr,
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                17.0,
                base,
                alpha,
                &header_glass,
                &[p_light],
            );
            draw_pango_text(
                cr,
                if armed { "Confirm" } else { label },
                rect.x + 2.0,
                rect.y + 9.5,
                rect.w - 4.0,
                "Inter SemiBold 8.5",
                pango::Alignment::Center,
                (0.97, 0.97, 0.99, alpha),
            );
        }
        let cancel_rect = RectF {
            x: inner_x + inner_w - cancel_w,
            y: cur_y + 1.0,
            w: cancel_w,
            h: 34.0,
        };
        hits.targets.push((HitTarget::PowerCancel, cancel_rect));
        let cancel_hov = pointer_xy.is_some_and(|(mx, my)| cancel_rect.contains(mx, my));
        let bg = if cancel_hov { item_hover } else { card_bg };
        draw_tinted_liquid_glass_pill(
            cr,
            cancel_rect.x,
            cancel_rect.y,
            cancel_rect.w,
            cancel_rect.h,
            17.0,
            bg,
            alpha,
            &header_glass,
            &[InnerLight {
                x: cancel_rect.w * 0.5,
                y: cancel_rect.h * 0.5,
                radius: 20.0,
                r: 0.85,
                g: 0.88,
                b: 0.96,
                intensity: (if cancel_hov { 0.95 } else { 0.35 }) * alpha,
            }],
        );
        draw_pango_text(
            cr,
            "×",
            cancel_rect.x,
            cancel_rect.y + 5.0,
            cancel_rect.w,
            "Inter Medium 13",
            pango::Alignment::Center,
            (0.88, 0.88, 0.92, alpha),
        );
    } else {
        let bat_w = 148.0;
        let bat_rect = RectF {
            x: inner_x,
            y: cur_y + 1.0,
            w: bat_w,
            h: 34.0,
        };
        let bat_col = model.battery_color();
        draw_tinted_liquid_glass_pill(
            cr,
            bat_rect.x,
            bat_rect.y,
            bat_rect.w,
            bat_rect.h,
            17.0,
            card_bg,
            alpha,
            &header_glass,
            &[InnerLight {
                x: 24.0,
                y: bat_rect.h * 0.5,
                radius: 26.0,
                r: bat_col.0,
                g: bat_col.1,
                b: bat_col.2,
                intensity: 0.55 * alpha,
            }],
        );
        draw_battery_glyph(
            cr,
            bat_rect.x + 12.0,
            bat_rect.y + 17.0,
            model.battery_percent,
            model.battery_color(),
            alpha,
        );
        let bat_txt = if model.battery_charging {
            format!("{}% · Charging", model.battery_percent)
        } else {
            format!("{}%", model.battery_percent)
        };
        draw_pango_text(
            cr,
            &bat_txt,
            bat_rect.x + 42.0,
            bat_rect.y + 9.5,
            bat_rect.w - 48.0,
            "Inter SemiBold 8.8",
            pango::Alignment::Left,
            (0.94, 0.94, 0.97, alpha),
        );

        let btn_sz = 34.0;
        let pwr_rect = RectF {
            x: inner_x + inner_w - btn_sz,
            y: cur_y + 1.0,
            w: btn_sz,
            h: btn_sz,
        };
        let edit_rect = RectF {
            x: pwr_rect.x - btn_sz - 8.0,
            y: cur_y + 1.0,
            w: btn_sz,
            h: btn_sz,
        };
        let settings_rect = RectF {
            x: edit_rect.x - btn_sz - 8.0,
            y: cur_y + 1.0,
            w: btn_sz,
            h: btn_sz,
        };
        hits.targets.push((HitTarget::OpenSettings, settings_rect));
        hits.targets.push((HitTarget::EditToggle, edit_rect));
        hits.targets.push((HitTarget::PowerToggle, pwr_rect));

        let set_hov = pointer_xy.is_some_and(|(mx, my)| settings_rect.contains(mx, my));
        let sbg = if set_hov { item_hover } else { card_bg };
        draw_tinted_liquid_glass_pill(
            cr,
            settings_rect.x,
            settings_rect.y,
            settings_rect.w,
            settings_rect.h,
            17.0,
            sbg,
            alpha,
            &header_glass,
            &[InnerLight {
                x: 17.0,
                y: 17.0,
                radius: 20.0,
                r: if set_hov { accent.0 } else { 0.85 },
                g: if set_hov { accent.1 } else { 0.88 },
                b: if set_hov { accent.2 } else { 0.96 },
                intensity: (if set_hov { 1.05 } else { 0.35 }) * alpha,
            }],
        );
        draw_settings_icon(
            cr,
            settings_rect.x + 17.0,
            settings_rect.y + 17.0,
            (0.90, 0.90, 0.95, alpha),
        );

        let edit_hov = pointer_xy.is_some_and(|(mx, my)| edit_rect.contains(mx, my));
        let ebg = if edit_hov { item_hover } else { card_bg };
        draw_tinted_liquid_glass_pill(
            cr,
            edit_rect.x,
            edit_rect.y,
            edit_rect.w,
            edit_rect.h,
            17.0,
            ebg,
            alpha,
            &header_glass,
            &[InnerLight {
                x: 17.0,
                y: 17.0,
                radius: 20.0,
                r: if edit_hov { accent.0 } else { 0.85 },
                g: if edit_hov { accent.1 } else { 0.88 },
                b: if edit_hov { accent.2 } else { 0.96 },
                intensity: (if edit_hov { 1.05 } else { 0.35 }) * alpha,
            }],
        );
        draw_edit_icon(
            cr,
            edit_rect.x + 17.0,
            edit_rect.y + 17.0,
            (0.90, 0.90, 0.95, alpha),
        );

        let pwr_hov = pointer_xy.is_some_and(|(mx, my)| pwr_rect.contains(mx, my));
        let pbg = if pwr_hov { item_hover } else { card_bg };
        draw_tinted_liquid_glass_pill(
            cr,
            pwr_rect.x,
            pwr_rect.y,
            pwr_rect.w,
            pwr_rect.h,
            17.0,
            pbg,
            alpha,
            &header_glass,
            &[InnerLight {
                x: 17.0,
                y: 17.0,
                radius: 20.0,
                r: if pwr_hov { 1.0 } else { 0.85 },
                g: if pwr_hov { 0.42 } else { 0.88 },
                b: if pwr_hov { 0.38 } else { 0.96 },
                intensity: (if pwr_hov { 1.05 } else { 0.35 }) * alpha,
            }],
        );
        draw_power_icon(
            cr,
            pwr_rect.x + 17.0,
            pwr_rect.y + 17.0,
            (0.90, 0.90, 0.95, alpha),
        );
    }
    cur_y += header_h;

    // ── Unified Freeform 4-Column Resizable Widget Grid (hidden while in-place detail view is open) ──
    let (placed, rows) = pack_widgets(&model.layout.widgets);
    if rows > 0 && (model.active_drawer.is_none() || model.edit_mode) {
        cur_y += 10.0;
        let grid_top = cur_y;
        for item in &placed {
            let w = item.widget;
            let rect = RectF {
                x: (inner_x + item.col as f64 * (CELL_W + GRID_GAP)).round(),
                y: (grid_top + item.row as f64 * (CELL_H + GRID_GAP)).round(),
                w: (w.col_span as f64 * CELL_W + (w.col_span as f64 - 1.0) * GRID_GAP).round(),
                h: (w.row_span as f64 * CELL_H + (w.row_span as f64 - 1.0) * GRID_GAP).round(),
            };
            hits.widget_rects.push((w, rect));

            if w.id.is_slider() {
                draw_adaptive_slider_widget(
                    cr, rect, w, model, accent, dark_ink, card_bg, item_hover, alpha, pointer_xy,
                    hits,
                );
            } else {
                draw_adaptive_tile_widget(
                    cr, rect, w, model, accent, dark_ink, card_bg, item_hover, alpha, pointer_xy,
                    hits,
                );
            }

            if model.edit_mode {
                draw_edit_widget_chrome(cr, rect, w, alpha, pointer_xy, hits);
            }
        }
        cur_y += rows as f64 * CELL_H + (rows.saturating_sub(1)) as f64 * GRID_GAP;
    }

    // ── Right-Click In-Place Detail View: Wi-Fi Networks / Bluetooth Devices ──
    if let Some(drawer) = model.active_drawer
        && !model.edit_mode
    {
        let slide_y = (1.0 - drawer_t) * 16.0;
        let alpha = alpha * drawer_t.clamp(0.0, 1.0);
        cur_y += 10.0 + slide_y;
        let drawer_h = 244.0;
        let drect = RectF {
            x: inner_x,
            y: cur_y,
            w: inner_w,
            h: drawer_h,
        };
        let drawer_glass = HollowGlassParams {
            thickness_px: 11.0,
            lift_px: 10.0,
            fresnel_scale: 1.15,
            inner_light_strength: 1.0,
            ..HollowGlassParams::default()
        };
        draw_tinted_liquid_glass_pill(
            cr,
            drect.x,
            drect.y,
            drect.w,
            drect.h,
            18.0,
            card_bg,
            alpha,
            &drawer_glass,
            &[InnerLight {
                x: drect.w * 0.5,
                y: 24.0,
                radius: 72.0,
                r: accent.0,
                g: accent.1,
                b: accent.2,
                intensity: 0.45 * alpha,
            }],
        );

        let title = match drawer {
            DetailDrawer::Wifi => "← Wi-Fi Networks",
            DetailDrawer::Bluetooth => "← Bluetooth Devices",
            DetailDrawer::AudioMixer => "← App Volume Mixer",
        };
        let back_r = RectF {
            x: drect.x + 8.0,
            y: drect.y + 6.0,
            w: 168.0,
            h: 24.0,
        };
        hits.targets.push((HitTarget::DrawerClose, back_r));
        draw_pango_text(
            cr,
            title,
            drect.x + 14.0,
            drect.y + 11.0,
            170.0,
            "Inter SemiBold 9.5",
            pango::Alignment::Left,
            (0.95, 0.95, 0.98, alpha),
        );

        let close_r = RectF {
            x: drect.x + drect.w - 30.0,
            y: drect.y + 7.0,
            w: 22.0,
            h: 22.0,
        };
        let ref_r = RectF {
            x: close_r.x - 56.0,
            y: drect.y + 7.0,
            w: 50.0,
            h: 22.0,
        };
        hits.targets.push((HitTarget::DrawerClose, close_r));
        hits.targets.push((HitTarget::DrawerRefresh, ref_r));

        let ref_hov = pointer_xy.is_some_and(|(mx, my)| ref_r.contains(mx, my));
        rounded_rect_path(cr, ref_r.x, ref_r.y, ref_r.w, ref_r.h, 11.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, (if ref_hov { 0.14 } else { 0.07 }) * alpha);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            if model.drawer_loading { "..." } else { "Scan" },
            ref_r.x,
            ref_r.y + 4.0,
            ref_r.w,
            "Inter Medium 8",
            pango::Alignment::Center,
            (0.86, 0.88, 0.93, alpha),
        );

        let cls_hov = pointer_xy.is_some_and(|(mx, my)| close_r.contains(mx, my));
        rounded_rect_path(cr, close_r.x, close_r.y, close_r.w, close_r.h, 11.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, (if cls_hov { 0.14 } else { 0.07 }) * alpha);
        let _ = cr.fill();
        draw_pango_text(
            cr,
            "×",
            close_r.x,
            close_r.y + 2.5,
            close_r.w,
            "Inter SemiBold 10",
            pango::Alignment::Center,
            (0.86, 0.88, 0.93, alpha),
        );

        let list_y = drect.y + 36.0;
        let row_h = 30.0;
        match drawer {
            DetailDrawer::Wifi => {
                if !model.wifi_enabled {
                    draw_pango_text(
                        cr,
                        "Wi-Fi is turned off",
                        drect.x + 14.0,
                        list_y + 22.0,
                        drect.w - 28.0,
                        "Inter Medium 8.8",
                        pango::Alignment::Center,
                        (0.62, 0.64, 0.70, alpha),
                    );
                } else if model.wifi_networks.is_empty() {
                    let msg = if model.drawer_loading {
                        "Scanning nearby Wi-Fi networks..."
                    } else {
                        "No Wi-Fi networks found"
                    };
                    draw_pango_text(
                        cr,
                        msg,
                        drect.x + 14.0,
                        list_y + 18.0,
                        drect.w - 28.0,
                        "Inter Medium 8.8",
                        pango::Alignment::Center,
                        (0.62, 0.64, 0.70, alpha),
                    );
                } else {
                    for (i, net) in model.wifi_networks.iter().take(5).enumerate() {
                        let ry = list_y + i as f64 * row_h;
                        let r = RectF {
                            x: drect.x + 8.0,
                            y: ry,
                            w: drect.w - 16.0,
                            h: row_h - 3.0,
                        };
                        hits.targets.push((HitTarget::ConnectWifi(i), r));
                        let hov = pointer_xy.is_some_and(|(mx, my)| r.contains(mx, my));
                        if net.active || hov {
                            rounded_rect_path(cr, r.x, r.y, r.w, r.h, 9.0);
                            if net.active {
                                cr.set_source_rgba(accent.0, accent.1, accent.2, 0.18 * alpha);
                            } else {
                                cr.set_source_rgba(1.0, 1.0, 1.0, 0.07 * alpha);
                            }
                            let _ = cr.fill();
                        }
                        let fg = if net.active {
                            (accent.0, accent.1, accent.2, alpha)
                        } else {
                            (0.92, 0.93, 0.97, alpha)
                        };
                        draw_pango_text(
                            cr,
                            &net.ssid,
                            r.x + 10.0,
                            r.y + 6.0,
                            r.w - 104.0,
                            if net.active {
                                "Inter SemiBold 8.8"
                            } else {
                                "Inter Medium 8.8"
                            },
                            pango::Alignment::Left,
                            fg,
                        );
                        let sig_txt = if net.active {
                            if hov {
                                "Disconnect".to_string()
                            } else {
                                format!("{}% · On", net.signal)
                            }
                        } else if net.saved {
                            format!("{}% · Saved", net.signal)
                        } else if net.secured {
                            format!("{}% · Lock", net.signal)
                        } else {
                            format!("{}% · Open", net.signal)
                        };
                        draw_pango_text(
                            cr,
                            &sig_txt,
                            r.x + r.w - 96.0,
                            r.y + 6.5,
                            66.0,
                            "Inter Medium 7.8",
                            pango::Alignment::Right,
                            (0.66, 0.68, 0.74, alpha),
                        );
                        draw_signal_bars(
                            cr,
                            r.x + r.w - 22.0,
                            r.y + r.h * 0.5 + 5.0,
                            net.signal,
                            if net.active {
                                (accent.0, accent.1, accent.2, alpha)
                            } else {
                                (0.86, 0.88, 0.94, alpha)
                            },
                        );
                    }
                }
                if let Some(ref status) = model.wifi_status {
                    draw_pango_text(
                        cr,
                        status,
                        drect.x + 14.0,
                        drect.y + drect.h - 20.0,
                        drect.w - 28.0,
                        "Inter Medium 7.8",
                        pango::Alignment::Center,
                        (0.70, 0.72, 0.80, alpha),
                    );
                }
            }
            DetailDrawer::Bluetooth => {
                if model.bt_devices.is_empty() {
                    let msg = if model.drawer_loading {
                        "Checking paired Bluetooth devices..."
                    } else {
                        "No paired Bluetooth devices"
                    };
                    draw_pango_text(
                        cr,
                        msg,
                        drect.x + 14.0,
                        list_y + 18.0,
                        drect.w - 28.0,
                        "Inter Medium 8.8",
                        pango::Alignment::Center,
                        (0.62, 0.64, 0.70, alpha),
                    );
                } else {
                    for (i, dev) in model.bt_devices.iter().take(5).enumerate() {
                        let ry = list_y + i as f64 * row_h;
                        let r = RectF {
                            x: drect.x + 8.0,
                            y: ry,
                            w: drect.w - 16.0,
                            h: row_h - 3.0,
                        };
                        hits.targets.push((HitTarget::ToggleBt(i), r));
                        let hov = pointer_xy.is_some_and(|(mx, my)| r.contains(mx, my));
                        if dev.connected || hov {
                            rounded_rect_path(cr, r.x, r.y, r.w, r.h, 9.0);
                            if dev.connected {
                                cr.set_source_rgba(accent.0, accent.1, accent.2, 0.18 * alpha);
                            } else {
                                cr.set_source_rgba(1.0, 1.0, 1.0, 0.07 * alpha);
                            }
                            let _ = cr.fill();
                        }
                        let fg = if dev.connected {
                            (accent.0, accent.1, accent.2, alpha)
                        } else {
                            (0.92, 0.93, 0.97, alpha)
                        };
                        draw_pango_text(
                            cr,
                            &dev.name,
                            r.x + 10.0,
                            r.y + 6.0,
                            r.w - 100.0,
                            if dev.connected {
                                "Inter SemiBold 8.8"
                            } else {
                                "Inter Medium 8.8"
                            },
                            pango::Alignment::Left,
                            fg,
                        );
                        let st = match (dev.connected, dev.battery) {
                            (true, Some(b)) => format!("Connected · {b}%"),
                            (true, None) => "Connected".to_string(),
                            (false, _) => "Paired".to_string(),
                        };
                        draw_pango_text(
                            cr,
                            &st,
                            r.x + r.w - 96.0,
                            r.y + 6.5,
                            86.0,
                            "Inter Medium 7.8",
                            pango::Alignment::Right,
                            if dev.connected {
                                (accent.0, accent.1, accent.2, alpha)
                            } else {
                                (0.62, 0.64, 0.70, alpha)
                            },
                        );
                    }
                }
            }
            DetailDrawer::AudioMixer => {
                if model.audio_streams.is_empty() {
                    let msg = if model.drawer_loading {
                        "Checking active audio apps..."
                    } else {
                        "No apps currently playing audio"
                    };
                    draw_pango_text(
                        cr,
                        msg,
                        drect.x + 14.0,
                        list_y + 22.0,
                        drect.w - 28.0,
                        "Inter Medium 8.8",
                        pango::Alignment::Center,
                        (0.62, 0.64, 0.70, alpha),
                    );
                } else {
                    let stream_row_h = 38.0;
                    for (i, st) in model.audio_streams.iter().take(5).enumerate() {
                        let ry = list_y + i as f64 * stream_row_h;
                        let mute_r = RectF {
                            x: drect.x + 10.0,
                            y: ry + 4.0,
                            w: 24.0,
                            h: 24.0,
                        };
                        hits.targets.push((HitTarget::AppStreamMute(st.id), mute_r));
                        let m_hov = pointer_xy.is_some_and(|(mx, my)| mute_r.contains(mx, my));
                        rounded_rect_path(cr, mute_r.x, mute_r.y, mute_r.w, mute_r.h, 8.0);
                        if st.muted {
                            cr.set_source_rgba(
                                0.95,
                                0.30,
                                0.28,
                                (if m_hov { 0.32 } else { 0.20 }) * alpha,
                            );
                        } else {
                            cr.set_source_rgba(
                                1.0,
                                1.0,
                                1.0,
                                (if m_hov { 0.14 } else { 0.07 }) * alpha,
                            );
                        }
                        let _ = cr.fill();
                        draw_pango_text(
                            cr,
                            if st.muted { "×" } else { "♪" },
                            mute_r.x,
                            mute_r.y + 4.0,
                            mute_r.w,
                            "Inter SemiBold 9",
                            pango::Alignment::Center,
                            if st.muted {
                                (0.98, 0.45, 0.42, alpha)
                            } else {
                                (0.90, 0.92, 0.96, alpha)
                            },
                        );

                        let label_x = mute_r.x + mute_r.w + 8.0;
                        let bar_w = (drect.w - (label_x - drect.x) - 12.0).max(80.0);
                        draw_pango_text(
                            cr,
                            &st.name,
                            label_x,
                            ry + 1.0,
                            bar_w - 36.0,
                            "Inter SemiBold 8.4",
                            pango::Alignment::Left,
                            (0.93, 0.94, 0.98, alpha),
                        );
                        let pct_lbl = if st.muted {
                            "Muted".into()
                        } else {
                            format!("{}%", st.volume)
                        };
                        draw_pango_text(
                            cr,
                            &pct_lbl,
                            label_x + bar_w - 38.0,
                            ry + 1.5,
                            38.0,
                            "Inter Medium 7.8",
                            pango::Alignment::Right,
                            (0.64, 0.66, 0.72, alpha),
                        );

                        let bar_r = RectF {
                            x: label_x,
                            y: ry + 18.0,
                            w: bar_w,
                            h: 10.0,
                        };
                        hits.targets.push((HitTarget::AppStreamBar(st.id), bar_r));
                        rounded_rect_path(cr, bar_r.x, bar_r.y + 2.0, bar_r.w, 6.0, 3.0);
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.10 * alpha);
                        let _ = cr.fill();

                        let fill_w = (bar_r.w * (st.volume as f64 / 100.0)).clamp(4.0, bar_r.w);
                        rounded_rect_path(cr, bar_r.x, bar_r.y + 2.0, fill_w, 6.0, 3.0);
                        if st.muted {
                            cr.set_source_rgba(0.55, 0.56, 0.62, 0.55 * alpha);
                        } else {
                            cr.set_source_rgba(accent.0, accent.1, accent.2, 0.92 * alpha);
                        }
                        let _ = cr.fill();
                    }
                }
            }
        }
        cur_y += drawer_h;
    }

    // ── Edit Mode Drawer: Add Widgets ──
    if model.edit_mode {
        cur_y += 10.0;
        let avail = model.available_widgets();
        if avail.is_empty() {
            draw_pango_text(
                cr,
                "All widgets added · Drag any corner handle to resize",
                inner_x + 4.0,
                cur_y + 6.0,
                inner_w - 8.0,
                "Inter Medium 8",
                pango::Alignment::Center,
                (0.56, 0.58, 0.64, alpha),
            );
        } else {
            let a_rows = avail.len().div_ceil(4);
            let box_h = 28.0 + a_rows as f64 * 32.0 + 10.0;
            let chip_gap = 6.0;
            let chip_w = ((inner_w - 20.0 - chip_gap * 3.0) / 4.0).floor();

            // Subtle inner light inside the customization tray tracking the hovered chip.
            let mut tray_light = InnerLight {
                x: inner_w * 0.5,
                y: box_h * 0.5,
                radius: 64.0,
                r: accent.0,
                g: accent.1,
                b: accent.2,
                intensity: 0.55 * alpha,
            };
            for (idx, _) in avail.iter().enumerate() {
                let row = idx / 4;
                let col = idx % 4;
                let rect = RectF {
                    x: inner_x + 10.0 + col as f64 * (chip_w + chip_gap),
                    y: cur_y + 28.0 + row as f64 * 32.0,
                    w: chip_w,
                    h: 26.0,
                };
                if pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my)) {
                    tray_light.x = (rect.x - inner_x) + rect.w * 0.5;
                    tray_light.y = (rect.y - cur_y) + rect.h * 0.5;
                    tray_light.radius = 44.0;
                    tray_light.intensity = 1.15 * alpha;
                    break;
                }
            }
            let tray_params = HollowGlassParams {
                thickness_px: 11.0,
                lift_px: 10.0,
                inner_light_strength: 1.05,
                ..HollowGlassParams::default()
            };
            draw_hollow_liquid_glass_pill_with_lights(
                cr,
                inner_x,
                cur_y,
                inner_w,
                box_h,
                20.0,
                None,
                alpha,
                false,
                &tray_params,
                &[tray_light],
            );

            draw_pango_text(
                cr,
                "Add Widgets",
                inner_x + 12.0,
                cur_y + 8.0,
                inner_w - 24.0,
                "Inter SemiBold 8",
                pango::Alignment::Left,
                (0.76, 0.78, 0.84, alpha),
            );

            let chip_params = HollowGlassParams {
                thickness_px: 7.5,
                lift_px: 8.0,
                inner_light_strength: 1.25,
                ..HollowGlassParams::default()
            };
            for (idx, &tile_id) in avail.iter().enumerate() {
                let row = idx / 4;
                let col = idx % 4;
                let cx = inner_x + 10.0 + col as f64 * (chip_w + chip_gap);
                let cy = cur_y + 28.0 + row as f64 * 32.0;
                let rect = RectF {
                    x: cx,
                    y: cy,
                    w: chip_w,
                    h: 26.0,
                };
                hits.targets.push((HitTarget::AddWidget(tile_id), rect));
                let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
                let chip_light = InnerLight {
                    x: rect.w * 0.5,
                    y: rect.h * 0.5,
                    radius: 26.0,
                    r: if hov { accent.0 } else { 0.85 },
                    g: if hov { accent.1 } else { 0.88 },
                    b: if hov { accent.2 } else { 0.96 },
                    intensity: (if hov { 1.35 } else { 0.45 }) * alpha,
                };
                draw_hollow_liquid_glass_pill_with_lights(
                    cr,
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    13.0,
                    None,
                    alpha,
                    false,
                    &chip_params,
                    &[chip_light],
                );
                let label = format!("+ {}", model.tile_title(tile_id));
                draw_pango_text(
                    cr,
                    &label,
                    rect.x + 3.0,
                    rect.y + 6.0,
                    rect.w - 6.0,
                    "Inter Medium 7.6",
                    pango::Alignment::Center,
                    (0.95, 0.96, 0.99, alpha),
                );
            }
        }
    }

    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_adaptive_tile_widget(
    cr: &cairo::Context,
    rect: RectF,
    widget: ControlWidget,
    model: &ControlsModel,
    accent: (f64, f64, f64),
    dark_ink: bool,
    card_bg: (f64, f64, f64),
    item_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    hits.targets.push((HitTarget::Widget(widget.id), rect));
    let active = model.tile_is_active(widget.id);
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
    let radius = if widget.col_span == 1 && widget.row_span == 1 {
        20.0
    } else {
        22.0
    };

    if active {
        let boost = if hovered { 0.88 } else { 0.78 };
        let base_rgb = (
            (accent.0 * boost).min(1.0),
            (accent.1 * boost).min(1.0),
            (accent.2 * boost).min(1.0),
        );
        let tile_params = HollowGlassParams {
            thickness_px: 11.0,
            lift_px: 10.0,
            fresnel_scale: 1.28,
            inner_light_strength: 1.32,
            ..HollowGlassParams::default()
        };
        let (lx, ly) = match (widget.col_span, widget.row_span) {
            (1, 1) => (rect.w * 0.5, 22.0),
            (_, 1) => (28.0, rect.h * 0.5),
            _ => (30.0, 30.0),
        };
        let lights = [
            InnerLight {
                x: lx,
                y: ly,
                radius: (rect.w.min(rect.h) * 0.55).max(24.0),
                r: (accent.0 * 1.18 + 0.14).min(1.0),
                g: (accent.1 * 1.18 + 0.14).min(1.0),
                b: (accent.2 * 1.18 + 0.14).min(1.0),
                intensity: (if hovered { 1.45 } else { 1.05 }) * alpha,
            },
            InnerLight {
                x: rect.w * 0.5,
                y: rect.h * 0.5,
                radius: (rect.w.max(rect.h) * 0.45).max(28.0),
                r: accent.0,
                g: accent.1,
                b: accent.2,
                intensity: (if hovered { 0.85 } else { 0.55 }) * alpha,
            },
        ];
        draw_tinted_liquid_glass_pill(
            cr,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            radius,
            base_rgb,
            alpha,
            &tile_params,
            &lights,
        );
    } else {
        let base_rgb = if hovered { item_hover } else { card_bg };
        let tile_params = HollowGlassParams {
            thickness_px: 10.0,
            lift_px: 9.0,
            fresnel_scale: 1.22,
            inner_light_strength: 1.15,
            ..HollowGlassParams::default()
        };
        let light = InnerLight {
            x: rect.w * 0.5,
            y: rect.h * 0.45,
            radius: (rect.w.min(rect.h) * 0.55).max(24.0),
            r: if hovered { accent.0 } else { 0.86 },
            g: if hovered { accent.1 } else { 0.90 },
            b: if hovered { accent.2 } else { 0.98 },
            intensity: (if hovered { 1.15 } else { 0.42 }) * alpha,
        };
        draw_tinted_liquid_glass_pill(
            cr,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            radius,
            base_rgb,
            alpha,
            &tile_params,
            &[light],
        );
    }

    let fg = if active {
        ink_color(dark_ink, alpha)
    } else {
        (0.95, 0.95, 0.98, alpha)
    };
    let sub_fg = if active {
        if dark_ink {
            (0.16, 0.16, 0.20, alpha)
        } else {
            (0.90, 0.92, 0.96, 0.85 * alpha)
        }
    } else {
        (0.56, 0.58, 0.64, alpha)
    };
    let medallion_rgba = if active {
        if dark_ink {
            (0.0, 0.0, 0.0, 0.10 * alpha)
        } else {
            (1.0, 1.0, 1.0, 0.16 * alpha)
        }
    } else {
        (1.0, 1.0, 1.0, 0.07 * alpha)
    };

    match (widget.col_span, widget.row_span) {
        // 1×1 Compact Squircle Widget
        (1, 1) => {
            let cx = (rect.x + rect.w * 0.5).round();
            let cy = (rect.y + 22.0).round();
            draw_tile_icon(cr, widget.id, cx, cy, fg);
            draw_pango_text(
                cr,
                model.tile_title(widget.id),
                rect.x + 4.0,
                rect.y + 39.0,
                rect.w - 8.0,
                "Inter Medium 7.6",
                pango::Alignment::Center,
                fg,
            );
        }
        // Wide Horizontal Pill (2×1, 3×1, 4×1)
        (_, 1) => {
            let badge_r = 16.0;
            let badge_cx = (rect.x + badge_r + 12.0).round();
            let badge_cy = (rect.y + rect.h * 0.5).round();
            cr.arc(badge_cx, badge_cy, badge_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(
                medallion_rgba.0,
                medallion_rgba.1,
                medallion_rgba.2,
                medallion_rgba.3,
            );
            let _ = cr.fill();
            draw_tile_icon(cr, widget.id, badge_cx, badge_cy, fg);

            let text_x = badge_cx + badge_r + 10.0;
            let text_w = rect.x + rect.w - text_x - 10.0;
            let mid_y = rect.y + rect.h * 0.5;
            draw_pango_text(
                cr,
                model.tile_title(widget.id),
                text_x,
                mid_y - 15.0,
                text_w,
                "Inter SemiBold 9.2",
                pango::Alignment::Left,
                fg,
            );
            let sub = model.tile_subtitle(widget.id);
            draw_pango_text(
                cr,
                &sub,
                text_x,
                mid_y + 1.0,
                text_w,
                "Inter Medium 8",
                pango::Alignment::Left,
                sub_fg,
            );
        }
        // Tall Vertical Card (1×2, 1×3)
        (1, _) => {
            let cx = (rect.x + rect.w * 0.5).round();
            let badge_cy = (rect.y + 30.0).round();
            cr.arc(cx, badge_cy, 17.0, 0.0, 2.0 * PI);
            cr.set_source_rgba(
                medallion_rgba.0,
                medallion_rgba.1,
                medallion_rgba.2,
                medallion_rgba.3,
            );
            let _ = cr.fill();
            draw_tile_icon(cr, widget.id, cx, badge_cy, fg);

            draw_pango_text(
                cr,
                model.tile_title(widget.id),
                rect.x + 4.0,
                rect.y + rect.h - 38.0,
                rect.w - 8.0,
                "Inter SemiBold 8.5",
                pango::Alignment::Center,
                fg,
            );
            let sub = model.tile_subtitle(widget.id);
            draw_pango_text(
                cr,
                &sub,
                rect.x + 4.0,
                rect.y + rect.h - 22.0,
                rect.w - 8.0,
                "Inter Medium 7.6",
                pango::Alignment::Center,
                sub_fg,
            );
        }
        // Big Expressive Hero Widget (2×2, 3×2, 4×2, etc.)
        (_, _) => {
            let badge_r = 20.0;
            let badge_cx = (rect.x + badge_r + 14.0).round();
            let badge_cy = (rect.y + badge_r + 14.0).round();
            cr.arc(badge_cx, badge_cy, badge_r, 0.0, 2.0 * PI);
            cr.set_source_rgba(
                medallion_rgba.0,
                medallion_rgba.1,
                medallion_rgba.2,
                medallion_rgba.3,
            );
            let _ = cr.fill();
            cr.save().ok();
            cr.translate(badge_cx, badge_cy);
            cr.scale(1.18, 1.18);
            draw_tile_icon(cr, widget.id, 0.0, 0.0, fg);
            cr.restore().ok();

            draw_pango_text(
                cr,
                model.tile_title(widget.id),
                rect.x + 16.0,
                rect.y + rect.h - 46.0,
                rect.w - 32.0,
                "Inter SemiBold 11",
                pango::Alignment::Left,
                fg,
            );
            let sub = model.tile_subtitle(widget.id);
            draw_pango_text(
                cr,
                &sub,
                rect.x + 16.0,
                rect.y + rect.h - 26.0,
                rect.w - 32.0,
                "Inter Medium 8.8",
                pango::Alignment::Left,
                sub_fg,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_adaptive_slider_widget(
    cr: &cairo::Context,
    rect: RectF,
    widget: ControlWidget,
    model: &ControlsModel,
    accent: (f64, f64, f64),
    dark_ink: bool,
    card_bg: (f64, f64, f64),
    item_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    let is_vol = widget.id == ControlTileId::VolumeSlider;
    let is_night = widget.id == ControlTileId::NightLightSlider;
    let orient = if widget.row_span > widget.col_span {
        SliderOrientation::Vertical
    } else {
        SliderOrientation::Horizontal
    };
    let frac = if is_vol {
        if model.volume_muted {
            0.0
        } else {
            model.volume_percent as f64 / 100.0
        }
    } else if is_night {
        let span = (NIGHT_LIGHT_MAX_K - NIGHT_LIGHT_MIN_K) as f64;
        ((NIGHT_LIGHT_MAX_K - model.night_light_temp()) as f64 / span).clamp(0.0, 1.0)
    } else {
        model.brightness_percent as f64 / 100.0
    };
    let (fill_accent, fill_dark_ink) = if is_night {
        // Warm amber-gold capsule fill for the Night Light warmth slider.
        ((1.0, 0.64, 0.14), true)
    } else {
        (accent, dark_ink)
    };
    let value_text = model.tile_subtitle(widget.id);

    // Register hit targets (in edit mode, widget body is for dragging/reordering).
    if model.edit_mode {
        hits.targets.push((HitTarget::Widget(widget.id), rect));
    } else {
        match orient {
            SliderOrientation::Horizontal => {
                let icon_w = rect.h.min(46.0);
                let track_rect = RectF {
                    x: rect.x + if is_vol { icon_w } else { 0.0 },
                    y: rect.y,
                    w: rect.w - if is_vol { icon_w } else { 0.0 },
                    h: rect.h,
                };
                if is_vol {
                    hits.targets.push((
                        HitTarget::VolumeMute,
                        RectF {
                            x: rect.x,
                            y: rect.y,
                            w: icon_w,
                            h: rect.h,
                        },
                    ));
                }
                let t = if is_vol {
                    HitTarget::VolumeTrack(orient)
                } else if is_night {
                    HitTarget::NightLightTrack(orient)
                } else {
                    HitTarget::BrightnessTrack(orient)
                };
                hits.targets.push((t, track_rect));
                if is_vol {
                    hits.vol_track = Some(track_rect);
                } else if is_night {
                    hits.night_track = Some(track_rect);
                } else {
                    hits.bright_track = Some(track_rect);
                }
            }
            SliderOrientation::Vertical => {
                let icon_h = 38.0;
                let track_rect = RectF {
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h - if is_vol { icon_h } else { 0.0 },
                };
                if is_vol {
                    hits.targets.push((
                        HitTarget::VolumeMute,
                        RectF {
                            x: rect.x,
                            y: rect.y + rect.h - icon_h,
                            w: rect.w,
                            h: icon_h,
                        },
                    ));
                }
                let t = if is_vol {
                    HitTarget::VolumeTrack(orient)
                } else if is_night {
                    HitTarget::NightLightTrack(orient)
                } else {
                    HitTarget::BrightnessTrack(orient)
                };
                hits.targets.push((t, track_rect));
                if is_vol {
                    hits.vol_track = Some(track_rect);
                } else if is_night {
                    hits.night_track = Some(track_rect);
                } else {
                    hits.bright_track = Some(track_rect);
                }
            }
        }
    }

    let radius = (rect.w.min(rect.h) * 0.42).clamp(18.0, 26.0);
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
    let track_params = HollowGlassParams {
        thickness_px: 10.0,
        lift_px: 9.0,
        fresnel_scale: 1.18,
        inner_light_strength: 1.05,
        ..HollowGlassParams::default()
    };
    let fill_params = HollowGlassParams {
        thickness_px: 10.5,
        lift_px: 10.0,
        fresnel_scale: 1.28,
        inner_light_strength: 1.30,
        ..HollowGlassParams::default()
    };
    let track_bg = if hovered { item_hover } else { card_bg };
    draw_tinted_liquid_glass_pill(
        cr,
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        radius,
        track_bg,
        alpha,
        &track_params,
        &[InnerLight {
            x: rect.w * 0.5,
            y: rect.h * 0.5,
            radius: 36.0,
            r: if hovered { fill_accent.0 } else { 0.85 },
            g: if hovered { fill_accent.1 } else { 0.89 },
            b: if hovered { fill_accent.2 } else { 0.96 },
            intensity: (if hovered { 0.75 } else { 0.35 }) * alpha,
        }],
    );

    cr.save().ok();
    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, radius);
    cr.clip();

    let fill_boost = if hovered { 0.88 } else { 0.78 };
    let fill_base = (
        (fill_accent.0 * fill_boost).min(1.0),
        (fill_accent.1 * fill_boost).min(1.0),
        (fill_accent.2 * fill_boost).min(1.0),
    );

    match orient {
        SliderOrientation::Horizontal => {
            let fill_w = if frac > 0.005 {
                let min_cap = rect.h.min(44.0);
                (min_cap + (rect.w - min_cap) * frac).round()
            } else {
                0.0
            };
            if fill_w > 1.0 {
                let fill_lights = [
                    InnerLight {
                        x: (fill_w - rect.h * 0.45).max(16.0),
                        y: rect.h * 0.5,
                        radius: 26.0,
                        r: (fill_accent.0 * 1.18 + 0.16).min(1.0),
                        g: (fill_accent.1 * 1.18 + 0.16).min(1.0),
                        b: (fill_accent.2 * 1.18 + 0.16).min(1.0),
                        intensity: (if hovered { 1.45 } else { 1.10 }) * alpha,
                    },
                    InnerLight {
                        x: 24.0,
                        y: rect.h * 0.5,
                        radius: 24.0,
                        r: fill_accent.0,
                        g: fill_accent.1,
                        b: fill_accent.2,
                        intensity: 0.75 * alpha,
                    },
                ];
                draw_tinted_liquid_glass_pill(
                    cr,
                    rect.x,
                    rect.y,
                    fill_w,
                    rect.h,
                    radius,
                    fill_base,
                    alpha,
                    &fill_params,
                    &fill_lights,
                );
            }

            let icon_cx = (rect.x + 24.0).round();
            let icon_cy = (rect.y + rect.h * 0.5).round();
            let icon_rgba = if fill_w >= 32.0 {
                ink_color(fill_dark_ink, alpha)
            } else {
                (0.92, 0.92, 0.96, alpha)
            };
            if is_vol {
                draw_speaker_icon(cr, icon_cx, icon_cy, model.volume_muted, icon_rgba);
            } else if is_night {
                draw_night_light_icon(cr, icon_cx, icon_cy, icon_rgba);
            } else {
                draw_sun_icon(cr, icon_cx, icon_cy, icon_rgba);
            }

            let val_rgba = if fill_w >= rect.w - 40.0 {
                ink_color(fill_dark_ink, alpha)
            } else {
                (0.80, 0.82, 0.88, alpha)
            };
            if rect.w >= 120.0 {
                draw_pango_text(
                    cr,
                    &value_text,
                    rect.x + rect.w - 68.0,
                    rect.y + (rect.h - 15.0) * 0.5,
                    54.0,
                    "Inter SemiBold 8.8",
                    pango::Alignment::Right,
                    val_rgba,
                );
            }
        }
        SliderOrientation::Vertical => {
            let fill_h = if frac > 0.005 {
                let min_cap = 36.0_f64.min(rect.h);
                (min_cap + (rect.h - min_cap) * frac).round()
            } else {
                0.0
            };
            if fill_h > 1.0 {
                let fill_y = rect.y + rect.h - fill_h;
                let fill_lights = [
                    InnerLight {
                        x: rect.w * 0.5,
                        y: (rect.w * 0.45).min(fill_h * 0.5),
                        radius: 26.0,
                        r: (fill_accent.0 * 1.18 + 0.16).min(1.0),
                        g: (fill_accent.1 * 1.18 + 0.16).min(1.0),
                        b: (fill_accent.2 * 1.18 + 0.16).min(1.0),
                        intensity: (if hovered { 1.45 } else { 1.10 }) * alpha,
                    },
                    InnerLight {
                        x: rect.w * 0.5,
                        y: (fill_h - 22.0).max(16.0),
                        radius: 24.0,
                        r: fill_accent.0,
                        g: fill_accent.1,
                        b: fill_accent.2,
                        intensity: 0.75 * alpha,
                    },
                ];
                draw_tinted_liquid_glass_pill(
                    cr,
                    rect.x,
                    fill_y,
                    rect.w,
                    fill_h,
                    radius,
                    fill_base,
                    alpha,
                    &fill_params,
                    &fill_lights,
                );
            }

            let icon_cx = (rect.x + rect.w * 0.5).round();
            let icon_cy = (rect.y + rect.h - 22.0).round();
            let icon_rgba = if fill_h >= 30.0 {
                ink_color(fill_dark_ink, alpha)
            } else {
                (0.92, 0.92, 0.96, alpha)
            };
            if is_vol {
                draw_speaker_icon(cr, icon_cx, icon_cy, model.volume_muted, icon_rgba);
            } else if is_night {
                draw_night_light_icon(cr, icon_cx, icon_cy, icon_rgba);
            } else {
                draw_sun_icon(cr, icon_cx, icon_cy, icon_rgba);
            }

            let val_rgba = if fill_h >= rect.h - 28.0 {
                ink_color(fill_dark_ink, alpha)
            } else {
                (0.80, 0.82, 0.88, alpha)
            };
            draw_pango_text(
                cr,
                &value_text,
                rect.x + 4.0,
                rect.y + 12.0,
                rect.w - 8.0,
                "Inter SemiBold 8.4",
                pango::Alignment::Center,
                val_rgba,
            );
        }
    }
    cr.restore().ok();
}

/// Draws the Edit Mode overlay on a widget: subtle outline, top-right `−` remove button,
/// and bottom-right L-shaped corner resize grip (Android 16 / One UI 9 style).
fn draw_edit_widget_chrome(
    cr: &cairo::Context,
    rect: RectF,
    widget: ControlWidget,
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    let radius = if widget.col_span == 1 && widget.row_span == 1 {
        20.0
    } else {
        22.0
    };
    cr.save().ok();
    rounded_rect_path(
        cr,
        rect.x + 0.75,
        rect.y + 0.75,
        rect.w - 1.5,
        rect.h - 1.5,
        radius,
    );
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.28 * alpha);
    cr.set_line_width(1.2);
    let _ = cr.stroke();

    // Top-right `−` remove button
    let rx = rect.x + rect.w - 7.0;
    let ry = rect.y + 7.0;
    hits.targets.push((
        HitTarget::RemoveWidget(widget.id),
        RectF {
            x: rx - 10.0,
            y: ry - 10.0,
            w: 20.0,
            h: 20.0,
        },
    ));
    cr.arc(rx, ry, 7.5, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.95, 0.28, 0.25, alpha);
    let _ = cr.fill();
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    cr.set_line_width(1.6);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(rx - 3.2, ry);
    cr.line_to(rx + 3.2, ry);
    let _ = cr.stroke();

    // Bottom-right L-shaped corner resize grip
    let grip_rect = RectF {
        x: rect.x + rect.w - 22.0,
        y: rect.y + rect.h - 22.0,
        w: 22.0,
        h: 22.0,
    };
    hits.targets
        .push((HitTarget::ResizeWidget(widget.id), grip_rect));
    let grip_hov = pointer_xy.is_some_and(|(mx, my)| grip_rect.contains(mx, my));
    let gx = rect.x + rect.w - 6.0;
    let gy = rect.y + rect.h - 6.0;
    cr.set_source_rgba(1.0, 1.0, 1.0, (if grip_hov { 1.0 } else { 0.78 }) * alpha);
    cr.set_line_width(if grip_hov { 2.8 } else { 2.2 });
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_sub_path();
    cr.arc(gx - 7.0, gy - 7.0, 7.0, 0.0, FRAC_PI_2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn ink_color(dark_ink: bool, alpha: f64) -> (f64, f64, f64, f64) {
    if dark_ink {
        (0.04, 0.04, 0.05, alpha)
    } else {
        (0.98, 0.98, 1.0, alpha)
    }
}

// ── Crisp Cairo Vector Icons ────────────────────────────────────────────────

fn draw_tile_icon(
    cr: &cairo::Context,
    tile: ControlTileId,
    cx: f64,
    cy: f64,
    rgba: (f64, f64, f64, f64),
) {
    match tile {
        ControlTileId::Wifi => draw_wifi_icon(cr, cx, cy, rgba),
        ControlTileId::Bluetooth => draw_bluetooth_icon(cr, cx, cy, rgba),
        ControlTileId::NightLight => draw_night_light_icon(cr, cx, cy, rgba),
        ControlTileId::WindowMode => draw_layout_icon(cr, cx, cy, rgba),
        ControlTileId::MuteAudio => draw_speaker_icon(cr, cx, cy, true, rgba),
        ControlTileId::MicMute => draw_mic_icon(cr, cx, cy, rgba),
        ControlTileId::PowerProfile => draw_bolt_icon(cr, cx, cy, rgba),
        ControlTileId::Caffeine => draw_coffee_icon(cr, cx, cy, rgba),
        ControlTileId::DoNotDisturb => draw_dnd_icon(cr, cx, cy, rgba),
        ControlTileId::TabletMode => draw_tablet_icon(cr, cx, cy, rgba),
        ControlTileId::Screenshot => draw_camera_icon(cr, cx, cy, rgba),
        ControlTileId::ScreenRecord => draw_record_icon(cr, cx, cy, rgba),
        ControlTileId::VoiceRecord => draw_mic_icon(cr, cx, cy, rgba),
        ControlTileId::Wallpapers => draw_wallpaper_icon(cr, cx, cy, rgba),
        ControlTileId::VolumeSlider => draw_speaker_icon(cr, cx, cy, false, rgba),
        ControlTileId::BrightnessSlider => draw_sun_icon(cr, cx, cy, rgba),
        ControlTileId::NightLightSlider => draw_night_light_icon(cr, cx, cy, rgba),
    }
}

fn draw_record_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    cr.arc(cx, cy, 7.6, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.set_source_rgba(1.0, 0.271, 0.227, rgba.3);
    cr.arc(cx, cy, 3.8, 0.0, 2.0 * PI);
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_tablet_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    rounded_rect_path(cr, cx - 8.5, cy - 6.0, 17.0, 12.0, 2.4);
    let _ = cr.stroke();
    cr.arc(cx + 5.6, cy, 1.0, 0.0, 2.0 * PI);
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_wifi_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.85);
    cr.set_line_cap(cairo::LineCap::Round);
    let base_y = cy + 5.0;
    cr.arc(cx, base_y, 1.5, 0.0, 2.0 * PI);
    let _ = cr.fill();
    for r in [4.8, 8.2, 11.6] {
        cr.new_sub_path();
        cr.arc(cx, base_y, r, -PI * 0.77, -PI * 0.23);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

fn draw_bluetooth_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.75);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 3.6, cy - 3.2);
    cr.line_to(cx + 3.8, cy + 3.2);
    cr.line_to(cx, cy + 6.6);
    cr.line_to(cx, cy - 6.6);
    cr.line_to(cx + 3.8, cy - 3.2);
    cr.line_to(cx - 3.6, cy + 3.2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_night_light_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.arc(cx, cy, 6.2, 0.35 * PI, 1.65 * PI);
    cr.arc_negative(cx + 2.8, cy - 1.4, 5.0, 1.45 * PI, 0.55 * PI);
    cr.close_path();
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_layout_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.75);
    rounded_rect_path(cr, cx - 6.5, cy - 5.5, 13.0, 11.0, 2.5);
    let _ = cr.stroke();
    cr.move_to(cx, cy - 5.5);
    cr.line_to(cx, cy + 5.5);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_mic_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    cr.set_line_cap(cairo::LineCap::Round);
    rounded_rect_path(cr, cx - 2.6, cy - 6.5, 5.2, 8.2, 2.6);
    let _ = cr.fill();
    cr.new_sub_path();
    cr.arc(cx, cy - 0.5, 5.0, 0.15 * PI, 0.85 * PI);
    let _ = cr.stroke();
    cr.move_to(cx, cy + 4.5);
    cr.line_to(cx, cy + 7.0);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_bolt_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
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

fn draw_coffee_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    cr.set_line_cap(cairo::LineCap::Round);
    rounded_rect_path(cr, cx - 5.5, cy - 3.0, 9.0, 8.5, 2.5);
    let _ = cr.stroke();
    cr.new_sub_path();
    cr.arc(cx + 3.5, cy + 0.8, 2.6, -FRAC_PI_2, FRAC_PI_2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_dnd_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.8);
    cr.arc(cx, cy, 6.2, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(cx - 3.4, cy);
    cr.line_to(cx + 3.4, cy);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_camera_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    rounded_rect_path(cr, cx - 6.8, cy - 4.2, 13.6, 9.2, 2.4);
    let _ = cr.stroke();
    cr.arc(cx, cy + 0.4, 2.5, 0.0, 2.0 * PI);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_wallpaper_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.7);
    rounded_rect_path(cr, cx - 6.5, cy - 5.2, 13.0, 10.4, 2.2);
    let _ = cr.stroke();
    cr.move_to(cx - 5.0, cy + 3.6);
    cr.line_to(cx - 1.5, cy - 0.5);
    cr.line_to(cx + 1.5, cy + 2.0);
    cr.line_to(cx + 4.8, cy - 1.2);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_edit_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.75);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 5.2, cy + 5.2);
    cr.line_to(cx - 4.0, cy + 1.0);
    cr.line_to(cx + 2.6, cy - 5.6);
    cr.line_to(cx + 5.6, cy - 2.6);
    cr.line_to(cx - 1.0, cy + 4.0);
    cr.close_path();
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_speaker_icon(
    cr: &cairo::Context,
    cx: f64,
    cy: f64,
    muted: bool,
    rgba: (f64, f64, f64, f64),
) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.65);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    cr.move_to(cx - 6.5, cy - 2.4);
    cr.line_to(cx - 3.2, cy - 2.4);
    cr.line_to(cx + 0.5, cy - 5.6);
    cr.line_to(cx + 0.5, cy + 5.6);
    cr.line_to(cx - 3.2, cy + 2.4);
    cr.line_to(cx - 6.5, cy + 2.4);
    cr.close_path();
    let _ = cr.fill();

    if muted {
        cr.move_to(cx + 3.2, cy - 2.8);
        cr.line_to(cx + 8.0, cy + 2.8);
        cr.move_to(cx + 8.0, cy - 2.8);
        cr.line_to(cx + 3.2, cy + 2.8);
        let _ = cr.stroke();
    } else {
        cr.new_sub_path();
        cr.arc(cx + 1.0, cy, 4.0, -0.35 * PI, 0.35 * PI);
        let _ = cr.stroke();
        cr.new_sub_path();
        cr.arc(cx + 1.0, cy, 6.8, -0.35 * PI, 0.35 * PI);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

fn draw_sun_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.65);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.arc(cx, cy, 3.6, 0.0, 2.0 * PI);
    let _ = cr.fill();
    for i in 0..8 {
        let ang = i as f64 * PI / 4.0;
        cr.move_to(cx + ang.cos() * 5.8, cy + ang.sin() * 5.8);
        cr.line_to(cx + ang.cos() * 7.8, cy + ang.sin() * 7.8);
    }
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_battery_glyph(
    cr: &cairo::Context,
    x: f64,
    cy: f64,
    percent: u8,
    rgb: (f64, f64, f64),
    alpha: f64,
) {
    let w = 20.0;
    let h = 11.0;
    let y = (cy - h * 0.5).round();
    cr.save().ok();
    rounded_rect_path(cr, x, y, w, h, 3.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * alpha);
    cr.set_line_width(1.4);
    let _ = cr.stroke();

    cr.rectangle(x + w + 1.5, cy - 2.2, 2.0, 4.4);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 * alpha);
    let _ = cr.fill();

    let inner_w = ((w - 4.0) * (percent.min(100) as f64 / 100.0)).max(2.0);
    rounded_rect_path(cr, x + 2.0, y + 2.0, inner_w, h - 4.0, 1.5);
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.96 * alpha);
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_power_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.8);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.new_sub_path();
    cr.arc(cx, cy + 0.5, 5.8, -0.32 * PI, 1.32 * PI);
    let _ = cr.stroke();
    cr.move_to(cx, cy - 6.6);
    cr.line_to(cx, cy - 1.0);
    let _ = cr.stroke();
    cr.restore().ok();
}

fn draw_settings_icon(cr: &cairo::Context, cx: f64, cy: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(1.65);
    cr.set_line_cap(cairo::LineCap::Round);
    // Outer ring
    cr.arc(cx, cy, 4.4, 0.0, std::f64::consts::TAU);
    let _ = cr.stroke();
    // 6 clean radial gear teeth
    for i in 0..6 {
        let ang = (i as f64) * (std::f64::consts::TAU / 6.0);
        let x1 = cx + ang.cos() * 5.0;
        let y1 = cy + ang.sin() * 5.0;
        let x2 = cx + ang.cos() * 7.1;
        let y2 = cy + ang.sin() * 7.1;
        cr.move_to(x1, y1);
        cr.line_to(x2, y2);
        let _ = cr.stroke();
    }
    cr.restore().ok();
}

fn draw_signal_bars(
    cr: &cairo::Context,
    x: f64,
    baseline_y: f64,
    signal: u8,
    rgba: (f64, f64, f64, f64),
) {
    let active_bars = if signal >= 75 {
        4
    } else if signal >= 50 {
        3
    } else if signal >= 25 {
        2
    } else {
        1
    };
    for i in 0..4 {
        let bh = 3.5 + i as f64 * 2.4;
        let bx = x + i as f64 * 3.8;
        let a = if i < active_bars {
            rgba.3
        } else {
            rgba.3 * 0.22
        };
        cr.set_source_rgba(rgba.0, rgba.1, rgba.2, a);
        rounded_rect_path(cr, bx, baseline_y - bh, 2.4, bh, 1.0);
        let _ = cr.fill();
    }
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

thread_local! {
    static CRISP_FONT_OPTS: cairo::FontOptions = {
        let mut opts = cairo::FontOptions::new().expect("cairo font options");
        opts.set_antialias(cairo::Antialias::Gray);
        opts.set_hint_style(cairo::HintStyle::Full);
        opts.set_hint_metrics(cairo::HintMetrics::On);
        opts
    };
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
    CRISP_FONT_OPTS.with(|opts| {
        pangocairo::functions::context_set_font_options(&layout.context(), Some(opts));
    });
    layout.set_font_description(Some(&pango::FontDescription::from_string(font_desc)));
    layout.set_text(text);
    layout.set_width((max_w.round() * pango::SCALE as f64) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_single_paragraph_mode(true);
    layout.set_alignment(align);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x.round(), y.round());
    pangocairo::functions::show_layout(cr, &layout);
}

fn install_wifi_pw_css() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_data(
        "
        .ctrl-wifi-pw-box {
            background-color: rgba(14, 14, 20, 0.98);
            border: 1px solid rgba(255, 255, 255, 0.14);
            border-radius: 14px;
            padding: 12px;
            box-shadow: 0 8px 24px rgba(0, 0, 0, 0.55);
        }
        .ctrl-wifi-pw-title {
            font-family: 'Inter', sans-serif;
            font-size: 11px;
            font-weight: 600;
            color: #f4f4f8;
        }
        .ctrl-wifi-pw-entry {
            background-color: rgba(255, 255, 255, 0.08);
            color: #ffffff;
            border: 1px solid rgba(255, 255, 255, 0.16);
            border-radius: 9px;
            padding: 4px 8px;
            min-height: 28px;
            font-size: 12px;
        }
        .ctrl-wifi-pw-cancel {
            font-size: 11px;
            font-weight: 600;
            color: #c8cad4;
            background: rgba(255, 255, 255, 0.08);
            border: none;
            border-radius: 999px;
            padding: 4px 12px;
            min-height: 26px;
        }
        .ctrl-wifi-pw-cancel:hover { background: rgba(255, 255, 255, 0.15); }
        .ctrl-wifi-pw-join {
            font-size: 11px;
            font-weight: 600;
            color: #ffffff;
            background: #5b4fe8;
            border: none;
            border-radius: 999px;
            padding: 4px 14px;
            min-height: 26px;
        }
        .ctrl-wifi-pw-join:hover { background: #6d62f5; }
        ",
    );
    gtk::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
    );
}
