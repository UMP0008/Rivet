use crate::model::ControlsModel;
use gtk::cairo;
use gtk::gdk;
use gtk::glib;
use gtk::pango;
use gtk::prelude::*;
use gtk::{
    Application, ApplicationWindow, DrawingArea, EventControllerKey, EventControllerMotion,
    GestureClick, GestureDrag,
};
use rivet_core::config::{AnimationMode, RivetConfig};
use rivet_core::fluid::{AnchorOrigin, FluidContour, FluidSpec};
use rivet_core::state::{ControlTileId, ControlsLayoutState, SizePreset};
use rivet_services::system_controls::{PowerAction, SystemControlCommand, SystemControlSnapshot};
use rivet_ui::fluid_surface::{
    BackdropCatcher, LayerKeyboardPolicy, OpenTriggerSource, apply_settled_input_region,
    configure_layer_window, set_target_monitor,
};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Duration;

const SURFACE_W: i32 = 368;
const SURFACE_H: i32 = 640;
const PANEL_W: f64 = 340.0;
const PANEL_PAD: f64 = 14.0;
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
enum HitTarget {
    Tile(ControlTileId),
    RemoveTile(ControlTileId),
    AddTile(ControlTileId),
    IconSize(SizePreset),
    SliderSize(SizePreset),
    ToggleShowVolume,
    ToggleShowBrightness,
    VolumeMute,
    VolumeTrack,
    BrightnessTrack,
    EditToggle,
    PowerToggle,
    PowerAction(PowerAction),
    PowerCancel,
}

#[derive(Default)]
struct ControlsHitMap {
    targets: Vec<(HitTarget, RectF)>,
    tile_rects: Vec<(ControlTileId, RectF)>,
    vol_track: Option<RectF>,
    bright_track: Option<RectF>,
}

impl ControlsHitMap {
    fn at(&self, x: f64, y: f64) -> Option<HitTarget> {
        // Check higher-priority small badges (`RemoveTile`) before their underlying `Tile`.
        if let Some((t, _)) = self
            .targets
            .iter()
            .find(|(t, r)| matches!(t, HitTarget::RemoveTile(_)) && r.contains(x, y))
        {
            return Some(*t);
        }
        self.targets
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(t, _)| *t)
    }

    fn tile_at(&self, x: f64, y: f64) -> Option<ControlTileId> {
        self.tile_rects
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(id, _)| *id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActiveDrag {
    Volume,
    Brightness,
    ReorderTile(ControlTileId),
}

type CommandCallback = Rc<dyn Fn(SystemControlCommand)>;

struct ControlsRuntime {
    model: ControlsModel,
    contour: FluidContour,
    anim_mode: AnimationMode,
    open: bool,
    closing: bool,
    generation: u64,
    opened_by: OpenTriggerSource,
    pointer_inside: bool,
    pointer_xy: Option<(f64, f64)>,
    pointer_cursor: bool,
    active_drag: Option<ActiveDrag>,
    hits: ControlsHitMap,
    on_command: Option<CommandCallback>,
}

impl ControlsRuntime {
    fn emit(&self, cmd: SystemControlCommand) {
        if let Some(ref cb) = self.on_command {
            cb(cmd);
        }
    }

    fn save_layout(&self) {
        if let Err(err) = self.model.layout.save() {
            eprintln!("Rivet Controls: failed to save layout: {err}");
        }
    }

    fn sync_panel_height(&mut self, window: &ApplicationWindow) {
        let target_h = compute_panel_height(&self.model).clamp(220.0, SURFACE_H as f64 - 24.0);
        self.contour.set_target_size(PANEL_W, target_h);
        if self.open && !self.closing {
            apply_settled_input_region(
                window,
                FluidSpec {
                    origin: AnchorOrigin::BottomRight,
                    target_w: PANEL_W,
                    target_h,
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
        window.set_child(Some(&area));

        let anim_mode = config.borrow().animation_mode;
        let model = ControlsModel {
            layout: ControlsLayoutState::load(),
            ..Default::default()
        };
        let initial_h = compute_panel_height(&model).clamp(220.0, SURFACE_H as f64 - 24.0);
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
            open: false,
            closing: false,
            generation: 0,
            opened_by: OpenTriggerSource::Shortcut,
            pointer_inside: false,
            pointer_xy: None,
            pointer_cursor: false,
            active_drag: None,
            hits: ControlsHitMap::default(),
            on_command: None,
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
                &rt.model,
                rt.pointer_xy,
                &mut hits,
            );
            rt.hits = hits;
        });

        let handle = Self {
            window: window.clone(),
            area: area.clone(),
            backdrop,
            runtime: runtime.clone(),
            ticking: Rc::new(Cell::new(false)),
            leave_token: Rc::new(Cell::new(0)),
        };

        // 1. Escape exits Edit Mode first, or closes the panel.
        let key = EventControllerKey::new();
        {
            let h = handle.clone();
            key.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gdk::Key::Escape {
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

        // 2. Pointer hover & gentle auto-retract when opened via edge dwell (paused in Edit Mode).
        let motion = EventControllerMotion::new();
        {
            let h = handle.clone();
            motion.connect_enter(move |_, x, y| {
                h.leave_token.set(h.leave_token.get().wrapping_add(1));
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_inside = true;
                rt.pointer_xy = Some((x, y));
                let clickable = rt.hits.at(x, y).is_some();
                let changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_motion(move |_, x, y| {
                let mut rt = h.runtime.borrow_mut();
                rt.pointer_xy = Some((x, y));
                let clickable = rt.hits.at(x, y).is_some();
                let changed = rt.pointer_cursor != clickable;
                rt.pointer_cursor = clickable;
                drop(rt);
                if changed {
                    h.area
                        .set_cursor_from_name(if clickable { Some("pointer") } else { None });
                }
                h.area.queue_draw();
            });
        }
        {
            let h = handle.clone();
            motion.connect_leave(move |_| {
                let (should_schedule_close, cursor_was_pointer) = {
                    let mut rt = h.runtime.borrow_mut();
                    rt.pointer_inside = false;
                    rt.pointer_xy = None;
                    let c = rt.pointer_cursor;
                    rt.pointer_cursor = false;
                    (
                        rt.open
                            && !rt.closing
                            && !rt.model.edit_mode
                            && rt.opened_by == OpenTriggerSource::EdgeDwell,
                        c,
                    )
                };
                if cursor_was_pointer {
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

        // 3. Click handling for tiles, customization controls, sliders, and inline power actions.
        let click = GestureClick::new();
        {
            let h = handle.clone();
            click.connect_pressed(move |_, _, x, y| {
                let mut should_close = false;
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
                        HitTarget::RemoveTile(id) => {
                            if rt.model.remove_tile(id) {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                            }
                        }
                        HitTarget::AddTile(id) => {
                            if rt.model.add_tile(id) {
                                rt.save_layout();
                                rt.sync_panel_height(&h.window);
                            }
                        }
                        HitTarget::IconSize(preset) => {
                            rt.model.set_icon_size(preset);
                            rt.save_layout();
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::SliderSize(preset) => {
                            rt.model.set_slider_size(preset);
                            rt.save_layout();
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::ToggleShowVolume => {
                            rt.model.layout.show_volume = !rt.model.layout.show_volume;
                            rt.save_layout();
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::ToggleShowBrightness => {
                            rt.model.layout.show_brightness = !rt.model.layout.show_brightness;
                            rt.save_layout();
                            rt.sync_panel_height(&h.window);
                        }
                        HitTarget::Tile(id) => {
                            if rt.model.edit_mode {
                                // In edit mode, clicking the tile itself does nothing (drag reorders, `-` removes).
                                return;
                            }
                            match id {
                                ControlTileId::Wifi => {
                                    let next = !rt.model.wifi_enabled;
                                    rt.model.wifi_enabled = next;
                                    if !next {
                                        rt.model.wifi_ssid = None;
                                    }
                                    rt.emit(SystemControlCommand::ToggleWifi(next));
                                }
                                ControlTileId::Bluetooth => {
                                    let next = !rt.model.bt_enabled;
                                    rt.model.bt_enabled = next;
                                    if !next {
                                        rt.model.bt_device = None;
                                    }
                                    rt.emit(SystemControlCommand::ToggleBluetooth(next));
                                }
                                ControlTileId::NightLight => {
                                    let next = !rt.model.night_light;
                                    rt.model.night_light = next;
                                    rt.emit(SystemControlCommand::ToggleNightLight(next));
                                }
                                ControlTileId::WindowMode => {
                                    rt.model.active_floating = !rt.model.active_floating;
                                    rt.emit(SystemControlCommand::ToggleFloating);
                                }
                                ControlTileId::MuteAudio => {
                                    rt.model.volume_muted = !rt.model.volume_muted;
                                    rt.emit(SystemControlCommand::ToggleMute);
                                }
                                ControlTileId::MicMute => {
                                    rt.model.mic_muted = !rt.model.mic_muted;
                                    rt.emit(SystemControlCommand::ToggleMicMute);
                                }
                                ControlTileId::PowerProfile => {
                                    rt.model.power_profile = match rt.model.power_profile.as_str() {
                                        "balanced" => "performance".into(),
                                        "performance" => "power-saver".into(),
                                        _ => "balanced".into(),
                                    };
                                    rt.emit(SystemControlCommand::CyclePowerProfile);
                                }
                                ControlTileId::Caffeine => {
                                    rt.model.caffeine = !rt.model.caffeine;
                                }
                                ControlTileId::DoNotDisturb => {
                                    rt.model.dnd = !rt.model.dnd;
                                }
                                ControlTileId::Screenshot => {
                                    rt.emit(SystemControlCommand::TakeScreenshot);
                                    should_close = true;
                                }
                                ControlTileId::Wallpapers => {
                                    rt.emit(SystemControlCommand::OpenWallpapers);
                                    should_close = true;
                                }
                            }
                        }
                        HitTarget::VolumeMute => {
                            rt.model.volume_muted = !rt.model.volume_muted;
                            rt.emit(SystemControlCommand::ToggleMute);
                        }
                        HitTarget::VolumeTrack => {
                            if let Some(track) = rt.hits.vol_track {
                                let pct = slider_percent(x, track, 0, 100);
                                rt.model.volume_percent = pct;
                                rt.model.volume_muted = false;
                                rt.emit(SystemControlCommand::SetVolume(pct));
                            }
                        }
                        HitTarget::BrightnessTrack => {
                            if let Some(track) = rt.hits.bright_track {
                                let pct = slider_percent(x, track, 2, 100);
                                rt.model.brightness_percent = pct;
                                rt.emit(SystemControlCommand::SetBrightness(pct));
                            }
                        }
                        HitTarget::PowerToggle => {
                            rt.model.power_expanded = true;
                            rt.model.confirm_power = None;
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
                    }
                }
                h.area.queue_draw();
                if should_close {
                    h.close();
                }
            });
        }
        area.add_controller(click);

        // 4. Drag: smooth slider scrub OR drag-to-reorder active tiles in Edit Mode.
        let drag = GestureDrag::new();
        {
            let h = handle.clone();
            drag.connect_drag_begin(move |_, start_x, start_y| {
                let mut rt = h.runtime.borrow_mut();
                if rt.model.edit_mode {
                    rt.active_drag = rt.hits.tile_at(start_x, start_y).map(ActiveDrag::ReorderTile);
                } else {
                    rt.active_drag = match rt.hits.at(start_x, start_y) {
                        Some(HitTarget::VolumeTrack) => Some(ActiveDrag::Volume),
                        Some(HitTarget::BrightnessTrack) => Some(ActiveDrag::Brightness),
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
                    match rt.active_drag {
                        Some(ActiveDrag::Volume) => {
                            if let Some(track) = rt.hits.vol_track {
                                let pct = slider_percent(cur_x, track, 0, 100);
                                if pct != rt.model.volume_percent || rt.model.volume_muted {
                                    rt.model.volume_percent = pct;
                                    rt.model.volume_muted = false;
                                    rt.emit(SystemControlCommand::SetVolume(pct));
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveDrag::Brightness) => {
                            if let Some(track) = rt.hits.bright_track {
                                let pct = slider_percent(cur_x, track, 2, 100);
                                if pct != rt.model.brightness_percent {
                                    rt.model.brightness_percent = pct;
                                    rt.emit(SystemControlCommand::SetBrightness(pct));
                                    changed = true;
                                }
                            }
                        }
                        Some(ActiveDrag::ReorderTile(dragged)) => {
                            if let Some(target) = rt.hits.tile_at(cur_x, cur_y)
                                && rt.model.reorder_tile(dragged, target)
                            {
                                rt.save_layout();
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
                h.runtime.borrow_mut().active_drag = None;
            });
        }
        area.add_controller(drag);

        handle
    }

    pub fn set_command_handler(&self, handler: impl Fn(SystemControlCommand) + 'static) {
        self.runtime.borrow_mut().on_command = Some(Rc::new(handler));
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
        self.runtime.borrow_mut().model.set_battery(percent, charging);
        if self.is_open() {
            self.area.queue_draw();
        }
    }

    pub fn set_volume(&self, percent: u8, muted: bool) {
        let mut rt = self.runtime.borrow_mut();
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

    pub fn open(&self, source: OpenTriggerSource, monitor: Option<&gdk::Monitor>) {
        set_target_monitor(&self.window, monitor);
        self.leave_token.set(self.leave_token.get().wrapping_add(1));

        let (anim, target_h) = {
            let mut rt = self.runtime.borrow_mut();
            rt.open = true;
            rt.closing = false;
            rt.generation = rt.generation.wrapping_add(1);
            rt.opened_by = source;
            rt.model.reset_transient();
            let h = compute_panel_height(&rt.model).clamp(220.0, SURFACE_H as f64 - 24.0);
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
            let (keep_ticking, finished_close_gen) = {
                let mut rt = h.runtime.borrow_mut();
                let mode = rt.anim_mode;
                let keep = rt.contour.tick(now_us, mode);
                let finished_gen = if !keep && rt.closing {
                    Some(rt.generation)
                } else {
                    None
                };
                (keep, finished_gen)
            };
            widget.queue_draw();
            if keep_ticking {
                glib::ControlFlow::Continue
            } else {
                h.ticking.set(false);
                if let Some(gen_id) = finished_close_gen {
                    h.finish_close(gen_id);
                }
                glib::ControlFlow::Break
            }
        });
    }
}

fn featured_tile_height(preset: SizePreset) -> f64 {
    match preset {
        SizePreset::Small => 48.0,
        SizePreset::Medium => 56.0,
        SizePreset::Large => 64.0,
    }
}

fn grid_circle_diameter(preset: SizePreset) -> f64 {
    match preset {
        SizePreset::Small => 38.0,
        SizePreset::Medium => 44.0,
        SizePreset::Large => 52.0,
    }
}

fn slider_height(preset: SizePreset) -> f64 {
    match preset {
        SizePreset::Small => 30.0,
        SizePreset::Medium => 38.0,
        SizePreset::Large => 46.0,
    }
}

fn compute_panel_height(model: &ControlsModel) -> f64 {
    let mut h = PANEL_PAD * 2.0 + 36.0; // header
    let tiles = &model.layout.tiles;

    // Top 2 featured One UI pills
    if !tiles.is_empty() {
        h += 10.0 + featured_tile_height(model.layout.icon_size);
    }

    // Modular Quick-Toggle grid container for remaining tiles
    let grid_count = tiles.len().saturating_sub(2);
    if grid_count > 0 {
        let rows = grid_count.div_ceil(4);
        let row_h = grid_circle_diameter(model.layout.icon_size) + 22.0;
        let container_h = 20.0 + rows as f64 * row_h + (rows.saturating_sub(1)) as f64 * 8.0;
        h += 10.0 + container_h;
    }

    // Sliders module
    let slider_count = usize::from(model.layout.show_volume) + usize::from(model.layout.show_brightness);
    if slider_count > 0 {
        let sh = slider_height(model.layout.slider_size);
        let block_h = 16.0 + slider_count as f64 * sh + (slider_count.saturating_sub(1)) as f64 * 8.0;
        h += 10.0 + block_h;
    }

    // Edit Mode customization drawer (Available tiles + Icon/Slider size pills)
    if model.edit_mode {
        let avail = model.available_tiles().len();
        if avail > 0 {
            let rows = avail.div_ceil(4);
            h += 10.0 + 26.0 + rows as f64 * 32.0 + 10.0;
        }
        h += 10.0 + 96.0; // Sizing + Slider toggles card
    }

    h
}

fn slider_percent(x: f64, track: RectF, min_pct: u8, max_pct: u8) -> u8 {
    let frac = ((x - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
    let raw = min_pct as f64 + frac * (max_pct - min_pct) as f64;
    raw.round().clamp(min_pct as f64, max_pct as f64) as u8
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

    // Make the wallpaper accent rich & solid (never muddy/washed out on AMOLED #000000).
    let target_s = if s < 0.08 {
        0.0
    } else {
        (s * 1.35).clamp(0.54, 0.84)
    };
    let target_l = if s < 0.08 {
        0.86
    } else {
        l.clamp(0.46, 0.62)
    };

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
        0.072 + accent.0 * 0.032,
        0.072 + accent.1 * 0.032,
        0.080 + accent.2 * 0.036,
    );
    let item_bg = (
        0.115 + accent.0 * 0.045,
        0.115 + accent.1 * 0.045,
        0.125 + accent.2 * 0.050,
    );
    let item_hover = (
        0.165 + accent.0 * 0.060,
        0.165 + accent.1 * 0.060,
        0.175 + accent.2 * 0.065,
    );

    let panel_h = contour.spec().target_h;
    let px = (view_w - PANEL_W).round();
    let py = (view_h - panel_h).round();
    let inner_x = px + PANEL_PAD;
    let inner_w = PANEL_W - PANEL_PAD * 2.0; // 312 px
    let mut cur_y = py + PANEL_PAD;

    // ── Header Bar (One UI 9 style: Battery status left, Edit & Power right) ──
    let header_h = 36.0;
    if model.edit_mode {
        draw_pango_text(
            cr,
            "Customize Panel",
            inner_x + 4.0,
            cur_y + 9.0,
            190.0,
            "Inter SemiBold 10",
            pango::Alignment::Left,
            (0.96, 0.96, 0.99, alpha),
        );
        let done_w = 64.0;
        let done_rect = RectF {
            x: inner_x + inner_w - done_w,
            y: cur_y + 2.0,
            w: done_w,
            h: 32.0,
        };
        hits.targets.push((HitTarget::EditToggle, done_rect));
        let done_hov = pointer_xy.is_some_and(|(mx, my)| done_rect.contains(mx, my));
        let boost = if done_hov { 1.08 } else { 1.0 };
        rounded_rect_path(cr, done_rect.x, done_rect.y, done_rect.w, done_rect.h, 16.0);
        cr.set_source_rgba(
            (accent.0 * boost).min(1.0),
            (accent.1 * boost).min(1.0),
            (accent.2 * boost).min(1.0),
            alpha,
        );
        let _ = cr.fill();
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
        // Inline 4 power actions + cancel button inside header row.
        let cancel_w = 34.0;
        let btn_gap = 6.0;
        let action_w = ((inner_w - cancel_w - btn_gap * 4.0) / 4.0).floor();
        let actions = [
            (PowerAction::Lock, "Lock"),
            (PowerAction::Suspend, "Sleep"),
            (PowerAction::Reboot, "Reboot"),
            (PowerAction::PowerOff, "Off"),
        ];
        for (idx, (act, label)) in actions.iter().enumerate() {
            let bx = inner_x + idx as f64 * (action_w + btn_gap);
            let rect = RectF { x: bx, y: cur_y + 1.0, w: action_w, h: 34.0 };
            hits.targets.push((HitTarget::PowerAction(*act), rect));
            let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
            let armed = model.confirm_power == Some(*act);
            rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 17.0);
            if armed {
                cr.set_source_rgba(1.0, 0.27, 0.23, (if hov { 1.0 } else { 0.90 }) * alpha);
            } else {
                let bg = if hov { item_hover } else { card_bg };
                cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
            }
            let _ = cr.fill();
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
        rounded_rect_path(
            cr,
            cancel_rect.x,
            cancel_rect.y,
            cancel_rect.w,
            cancel_rect.h,
            17.0,
        );
        let bg = if cancel_hov { item_hover } else { card_bg };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
        let _ = cr.fill();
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
        // Battery pill on left
        let bat_w = 148.0;
        let bat_rect = RectF { x: inner_x, y: cur_y + 1.0, w: bat_w, h: 34.0 };
        rounded_rect_path(cr, bat_rect.x, bat_rect.y, bat_rect.w, bat_rect.h, 17.0);
        cr.set_source_rgba(card_bg.0, card_bg.1, card_bg.2, alpha);
        let _ = cr.fill();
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

        // Edit (`✎`) & Power (`⏻`) circular buttons on right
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
        hits.targets.push((HitTarget::EditToggle, edit_rect));
        hits.targets.push((HitTarget::PowerToggle, pwr_rect));

        let edit_hov = pointer_xy.is_some_and(|(mx, my)| edit_rect.contains(mx, my));
        let ebg = if edit_hov { item_hover } else { card_bg };
        rounded_rect_path(cr, edit_rect.x, edit_rect.y, edit_rect.w, edit_rect.h, 17.0);
        cr.set_source_rgba(ebg.0, ebg.1, ebg.2, alpha);
        let _ = cr.fill();
        draw_edit_icon(
            cr,
            edit_rect.x + 17.0,
            edit_rect.y + 17.0,
            (0.90, 0.90, 0.95, alpha),
        );

        let pwr_hov = pointer_xy.is_some_and(|(mx, my)| pwr_rect.contains(mx, my));
        let pbg = if pwr_hov { item_hover } else { card_bg };
        rounded_rect_path(cr, pwr_rect.x, pwr_rect.y, pwr_rect.w, pwr_rect.h, 17.0);
        cr.set_source_rgba(pbg.0, pbg.1, pbg.2, alpha);
        let _ = cr.fill();
        draw_power_icon(
            cr,
            pwr_rect.x + 17.0,
            pwr_rect.y + 17.0,
            (0.90, 0.90, 0.95, alpha),
        );
    }
    cur_y += header_h;

    // ── Module 1: Top 2 Featured One UI Pill Tiles ──
    let tiles = &model.layout.tiles;
    if !tiles.is_empty() {
        cur_y += 10.0;
        let feat_h = featured_tile_height(model.layout.icon_size);
        let top_tiles = &tiles[..tiles.len().min(2)];
        let gap = 8.0;
        let feat_w = if top_tiles.len() == 1 {
            inner_w
        } else {
            ((inner_w - gap) * 0.5).floor()
        };
        for (idx, &tile_id) in top_tiles.iter().enumerate() {
            let tx = inner_x + idx as f64 * (feat_w + gap);
            let rect = RectF { x: tx, y: cur_y, w: feat_w, h: feat_h };
            draw_featured_pill(
                cr,
                rect,
                tile_id,
                model,
                accent,
                dark_ink,
                card_bg,
                item_hover,
                alpha,
                pointer_xy,
                hits,
            );
        }
        cur_y += feat_h;
    }

    // ── Module 2: Modular Quick-Toggle Grid Bento Block (tiles[2..]) ──
    let grid_tiles = if tiles.len() > 2 { &tiles[2..] } else { &[] };
    if !grid_tiles.is_empty() {
        cur_y += 10.0;
        let cols = 4usize;
        let rows = grid_tiles.len().div_ceil(cols);
        let circle_d = grid_circle_diameter(model.layout.icon_size);
        let row_h = circle_d + 22.0;
        let block_h = 20.0 + rows as f64 * row_h + (rows.saturating_sub(1)) as f64 * 8.0;

        rounded_rect_path(cr, inner_x, cur_y, inner_w, block_h, 22.0);
        cr.set_source_rgba(card_bg.0, card_bg.1, card_bg.2, alpha);
        let _ = cr.fill();

        let cell_w = (inner_w - 20.0) / cols as f64;
        for (idx, &tile_id) in grid_tiles.iter().enumerate() {
            let row = idx / cols;
            let col = idx % cols;
            let cx = inner_x + 10.0 + col as f64 * cell_w + cell_w * 0.5;
            let top_y = cur_y + 10.0 + row as f64 * (row_h + 8.0);
            let circle_rect = RectF {
                x: (cx - circle_d * 0.5).round(),
                y: top_y.round(),
                w: circle_d,
                h: circle_d,
            };
            hits.targets.push((HitTarget::Tile(tile_id), circle_rect));
            hits.tile_rects.push((tile_id, circle_rect));

            let active = model.tile_is_active(tile_id);
            let hov = pointer_xy.is_some_and(|(mx, my)| circle_rect.contains(mx, my));

            cr.arc(cx.round(), (top_y + circle_d * 0.5).round(), circle_d * 0.5, 0.0, 2.0 * PI);
            if active {
                let boost = if hov { 1.08 } else { 1.0 };
                cr.set_source_rgba(
                    (accent.0 * boost).min(1.0),
                    (accent.1 * boost).min(1.0),
                    (accent.2 * boost).min(1.0),
                    alpha,
                );
            } else {
                let bg = if hov { item_hover } else { item_bg };
                cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
            }
            let _ = cr.fill();

            let icon_rgba = if active {
                ink_color(dark_ink, alpha)
            } else {
                (0.90, 0.90, 0.94, alpha)
            };
            draw_tile_icon(cr, tile_id, cx.round(), (top_y + circle_d * 0.5).round(), icon_rgba);

            draw_pango_text(
                cr,
                model.tile_title(tile_id),
                cx - cell_w * 0.5 + 2.0,
                top_y + circle_d + 4.0,
                cell_w - 4.0,
                "Inter Medium 7.8",
                pango::Alignment::Center,
                (0.78, 0.80, 0.85, alpha),
            );

            // In Edit Mode, draw crisp `−` remove badge at top-right of each circle.
            if model.edit_mode {
                draw_remove_badge(
                    cr,
                    tile_id,
                    circle_rect.x + circle_rect.w - 4.0,
                    circle_rect.y + 4.0,
                    alpha,
                    hits,
                );
            }
        }
        cur_y += block_h;
    }

    // ── Module 3: Stacked Solid Wallpaper-Accent Capsule Sliders ──
    let slider_count =
        usize::from(model.layout.show_volume) + usize::from(model.layout.show_brightness);
    if slider_count > 0 {
        cur_y += 10.0;
        let sh = slider_height(model.layout.slider_size);
        let block_h =
            16.0 + slider_count as f64 * sh + (slider_count.saturating_sub(1)) as f64 * 8.0;
        rounded_rect_path(cr, inner_x, cur_y, inner_w, block_h, 22.0);
        cr.set_source_rgba(card_bg.0, card_bg.1, card_bg.2, alpha);
        let _ = cr.fill();

        let mut sy = cur_y + 8.0;
        let sx = inner_x + 8.0;
        let sw = inner_w - 16.0;
        if model.layout.show_volume {
            draw_slider_pill(
                cr,
                RectF { x: sx, y: sy, w: sw, h: sh },
                if model.volume_muted {
                    "Muted".into()
                } else {
                    format!("{}%", model.volume_percent)
                },
                if model.volume_muted {
                    0.0
                } else {
                    model.volume_percent as f64 / 100.0
                },
                accent,
                dark_ink,
                item_bg,
                item_hover,
                alpha,
                pointer_xy,
                Some(HitTarget::VolumeMute),
                HitTarget::VolumeTrack,
                hits,
                |cr, cx, cy, rgba| draw_speaker_icon(cr, cx, cy, model.volume_muted, rgba),
            );
            sy += sh + 8.0;
        }
        if model.layout.show_brightness {
            draw_slider_pill(
                cr,
                RectF { x: sx, y: sy, w: sw, h: sh },
                format!("{}%", model.brightness_percent),
                model.brightness_percent as f64 / 100.0,
                accent,
                dark_ink,
                item_bg,
                item_hover,
                alpha,
                pointer_xy,
                None,
                HitTarget::BrightnessTrack,
                hits,
                draw_sun_icon,
            );
        }
        cur_y += block_h;
    }

    // ── Edit Mode Drawer: Add Controls + Live Icon/Slider Size & Module Toggles ──
    if model.edit_mode {
        let avail = model.available_tiles();
        if !avail.is_empty() {
            cur_y += 10.0;
            let rows = avail.len().div_ceil(4);
            let box_h = 26.0 + rows as f64 * 32.0 + 10.0;
            rounded_rect_path(cr, inner_x, cur_y, inner_w, box_h, 20.0);
            cr.set_source_rgba(card_bg.0, card_bg.1, card_bg.2, alpha);
            let _ = cr.fill();

            draw_pango_text(
                cr,
                "Add Controls (drag active tiles to reorder)",
                inner_x + 12.0,
                cur_y + 8.0,
                inner_w - 24.0,
                "Inter Medium 7.8",
                pango::Alignment::Left,
                (0.60, 0.62, 0.68, alpha),
            );

            let chip_gap = 6.0;
            let chip_w = ((inner_w - 20.0 - chip_gap * 3.0) / 4.0).floor();
            for (idx, &tile_id) in avail.iter().enumerate() {
                let row = idx / 4;
                let col = idx % 4;
                let cx = inner_x + 10.0 + col as f64 * (chip_w + chip_gap);
                let cy = cur_y + 28.0 + row as f64 * 32.0;
                let rect = RectF { x: cx, y: cy, w: chip_w, h: 26.0 };
                hits.targets.push((HitTarget::AddTile(tile_id), rect));
                let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
                rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 13.0);
                let bg = if hov { item_hover } else { item_bg };
                cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
                let _ = cr.fill();
                let label = format!("+ {}", model.tile_title(tile_id));
                draw_pango_text(
                    cr,
                    &label,
                    rect.x + 3.0,
                    rect.y + 6.0,
                    rect.w - 6.0,
                    "Inter Medium 7.8",
                    pango::Alignment::Center,
                    (0.92, 0.92, 0.96, alpha),
                );
            }
            cur_y += box_h;
        }

        // Sizing & Slider Visibility Card
        cur_y += 10.0;
        let cfg_h = 96.0;
        rounded_rect_path(cr, inner_x, cur_y, inner_w, cfg_h, 20.0);
        cr.set_source_rgba(card_bg.0, card_bg.1, card_bg.2, alpha);
        let _ = cr.fill();

        draw_size_row(
            cr,
            inner_x + 12.0,
            cur_y + 10.0,
            inner_w - 24.0,
            "Icon Size",
            model.layout.icon_size,
            accent,
            dark_ink,
            item_bg,
            item_hover,
            alpha,
            pointer_xy,
            HitTarget::IconSize,
            hits,
        );
        draw_size_row(
            cr,
            inner_x + 12.0,
            cur_y + 39.0,
            inner_w - 24.0,
            "Slider Size",
            model.layout.slider_size,
            accent,
            dark_ink,
            item_bg,
            item_hover,
            alpha,
            pointer_xy,
            HitTarget::SliderSize,
            hits,
        );

        // Show Volume / Show Brightness pill toggles
        let row3_y = cur_y + 68.0;
        draw_pango_text(
            cr,
            "Sliders",
            inner_x + 12.0,
            row3_y + 4.0,
            90.0,
            "Inter Medium 8.2",
            pango::Alignment::Left,
            (0.76, 0.78, 0.84, alpha),
        );
        let toggle_w = 84.0;
        let vol_r = RectF {
            x: inner_x + inner_w - 12.0 - toggle_w * 2.0 - 6.0,
            y: row3_y,
            w: toggle_w,
            h: 22.0,
        };
        let br_r = RectF {
            x: inner_x + inner_w - 12.0 - toggle_w,
            y: row3_y,
            w: toggle_w,
            h: 22.0,
        };
        draw_mini_toggle(
            cr,
            vol_r,
            "Volume",
            model.layout.show_volume,
            accent,
            dark_ink,
            item_bg,
            item_hover,
            alpha,
            pointer_xy,
            HitTarget::ToggleShowVolume,
            hits,
        );
        draw_mini_toggle(
            cr,
            br_r,
            "Brightness",
            model.layout.show_brightness,
            accent,
            dark_ink,
            item_bg,
            item_hover,
            alpha,
            pointer_xy,
            HitTarget::ToggleShowBrightness,
            hits,
        );
    }

    cr.restore().ok();
}

#[allow(clippy::too_many_arguments)]
fn draw_featured_pill(
    cr: &cairo::Context,
    rect: RectF,
    tile_id: ControlTileId,
    model: &ControlsModel,
    accent: (f64, f64, f64),
    dark_ink: bool,
    card_bg: (f64, f64, f64),
    item_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    hits: &mut ControlsHitMap,
) {
    hits.targets.push((HitTarget::Tile(tile_id), rect));
    hits.tile_rects.push((tile_id, rect));
    let active = model.tile_is_active(tile_id);
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));

    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, 22.0);
    if active {
        let boost = if hovered { 1.08 } else { 1.0 };
        cr.set_source_rgba(
            (accent.0 * boost).min(1.0),
            (accent.1 * boost).min(1.0),
            (accent.2 * boost).min(1.0),
            alpha,
        );
    } else {
        let bg = if hovered { item_hover } else { card_bg };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
    }
    let _ = cr.fill();

    let badge_r = (rect.h * 0.28).clamp(13.0, 17.0);
    let badge_cx = (rect.x + badge_r + 10.0).round();
    let badge_cy = (rect.y + rect.h * 0.5).round();
    cr.arc(badge_cx, badge_cy, badge_r, 0.0, 2.0 * PI);
    if active {
        if dark_ink {
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.10 * alpha);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 * alpha);
        }
    } else {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.07 * alpha);
    }
    let _ = cr.fill();

    let icon_rgba = if active {
        ink_color(dark_ink, alpha)
    } else {
        (0.90, 0.90, 0.94, alpha)
    };
    draw_tile_icon(cr, tile_id, badge_cx, badge_cy, icon_rgba);

    let text_x = badge_cx + badge_r + 9.0;
    let text_w = rect.x + rect.w - text_x - 10.0;
    let mid_y = rect.y + rect.h * 0.5;
    draw_pango_text(
        cr,
        model.tile_title(tile_id),
        text_x,
        mid_y - 15.0,
        text_w,
        "Inter SemiBold 9",
        pango::Alignment::Left,
        if active {
            ink_color(dark_ink, alpha)
        } else {
            (0.95, 0.95, 0.98, alpha)
        },
    );
    let sub = model.tile_subtitle(tile_id);
    draw_pango_text(
        cr,
        &sub,
        text_x,
        mid_y + 1.0,
        text_w,
        "Inter Medium 7.8",
        pango::Alignment::Left,
        if active {
            if dark_ink {
                (0.16, 0.16, 0.20, alpha)
            } else {
                (0.90, 0.92, 0.96, 0.85 * alpha)
            }
        } else {
            (0.56, 0.58, 0.64, alpha)
        },
    );

    if model.edit_mode {
        draw_remove_badge(cr, tile_id, rect.x + rect.w - 6.0, rect.y + 6.0, alpha, hits);
    }
}

fn draw_remove_badge(
    cr: &cairo::Context,
    tile_id: ControlTileId,
    cx: f64,
    cy: f64,
    alpha: f64,
    hits: &mut ControlsHitMap,
) {
    let r = 8.0;
    hits.targets.push((
        HitTarget::RemoveTile(tile_id),
        RectF {
            x: cx - r - 2.0,
            y: cy - r - 2.0,
            w: (r + 2.0) * 2.0,
            h: (r + 2.0) * 2.0,
        },
    ));
    cr.arc(cx, cy, r, 0.0, 2.0 * PI);
    cr.set_source_rgba(0.96, 0.28, 0.25, alpha);
    let _ = cr.fill();
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    cr.set_line_width(1.7);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(cx - 3.5, cy);
    cr.line_to(cx + 3.5, cy);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_size_row(
    cr: &cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    label: &str,
    current: SizePreset,
    accent: (f64, f64, f64),
    dark_ink: bool,
    item_bg: (f64, f64, f64),
    item_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    make_target: fn(SizePreset) -> HitTarget,
    hits: &mut ControlsHitMap,
) {
    draw_pango_text(
        cr,
        label,
        x,
        y + 4.0,
        100.0,
        "Inter Medium 8.2",
        pango::Alignment::Left,
        (0.76, 0.78, 0.84, alpha),
    );
    let presets = [
        (SizePreset::Small, "S"),
        (SizePreset::Medium, "M"),
        (SizePreset::Large, "L"),
    ];
    let btn_w = 42.0;
    let gap = 5.0;
    let start_x = x + w - (btn_w * 3.0 + gap * 2.0);
    for (idx, (p, txt)) in presets.iter().enumerate() {
        let rect = RectF {
            x: start_x + idx as f64 * (btn_w + gap),
            y,
            w: btn_w,
            h: 22.0,
        };
        draw_mini_toggle(
            cr,
            rect,
            txt,
            current == *p,
            accent,
            dark_ink,
            item_bg,
            item_hover,
            alpha,
            pointer_xy,
            make_target(*p),
            hits,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_mini_toggle(
    cr: &cairo::Context,
    rect: RectF,
    label: &str,
    active: bool,
    accent: (f64, f64, f64),
    dark_ink: bool,
    item_bg: (f64, f64, f64),
    item_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    target: HitTarget,
    hits: &mut ControlsHitMap,
) {
    hits.targets.push((target, rect));
    let hov = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, rect.h * 0.5);
    if active {
        cr.set_source_rgba(accent.0, accent.1, accent.2, alpha);
    } else {
        let bg = if hov { item_hover } else { item_bg };
        cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
    }
    let _ = cr.fill();
    draw_pango_text(
        cr,
        label,
        rect.x,
        rect.y + 4.0,
        rect.w,
        "Inter SemiBold 8",
        pango::Alignment::Center,
        if active {
            ink_color(dark_ink, alpha)
        } else {
            (0.84, 0.86, 0.90, alpha)
        },
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_slider_pill<F>(
    cr: &cairo::Context,
    rect: RectF,
    value_text: String,
    fraction: f64,
    accent: (f64, f64, f64),
    dark_ink: bool,
    surface_base: (f64, f64, f64),
    surface_hover: (f64, f64, f64),
    alpha: f64,
    pointer_xy: Option<(f64, f64)>,
    icon_target: Option<HitTarget>,
    track_target: HitTarget,
    hits: &mut ControlsHitMap,
    draw_icon: F,
) where
    F: FnOnce(&cairo::Context, f64, f64, (f64, f64, f64, f64)),
{
    let icon_zone_w = rect.h;
    let track_rect = RectF {
        x: rect.x + if icon_target.is_some() { icon_zone_w } else { 0.0 },
        y: rect.y,
        w: rect.w - if icon_target.is_some() { icon_zone_w } else { 0.0 },
        h: rect.h,
    };
    if let Some(it) = icon_target {
        hits.targets.push((
            it,
            RectF {
                x: rect.x,
                y: rect.y,
                w: icon_zone_w,
                h: rect.h,
            },
        ));
    }
    hits.targets.push((track_target, track_rect));
    match track_target {
        HitTarget::VolumeTrack => hits.vol_track = Some(track_rect),
        HitTarget::BrightnessTrack => hits.bright_track = Some(track_rect),
        _ => {}
    }

    let radius = rect.h * 0.5;
    let hovered = pointer_xy.is_some_and(|(mx, my)| rect.contains(mx, my));
    cr.save().ok();
    rounded_rect_path(cr, rect.x, rect.y, rect.w, rect.h, radius);
    let bg = if hovered { surface_hover } else { surface_base };
    cr.set_source_rgba(bg.0, bg.1, bg.2, alpha);
    let _ = cr.fill_preserve();
    cr.clip();

    // Solid wallpaper accent capsule fill.
    let frac = fraction.clamp(0.0, 1.0);
    let fill_w = if frac > 0.005 {
        (rect.h + (rect.w - rect.h) * frac).round()
    } else {
        0.0
    };
    if fill_w > 1.0 {
        rounded_rect_path(cr, rect.x, rect.y, fill_w, rect.h, radius);
        cr.set_source_rgba(accent.0, accent.1, accent.2, alpha);
        let _ = cr.fill();
    }

    let icon_on_fill = fill_w >= rect.h * 0.7;
    let icon_rgba = if icon_on_fill {
        ink_color(dark_ink, alpha)
    } else {
        (0.90, 0.90, 0.94, alpha)
    };
    draw_icon(cr, rect.x + radius, rect.y + radius, icon_rgba);

    let val_on_fill = fill_w >= rect.w - 38.0;
    let val_rgba = if val_on_fill {
        ink_color(dark_ink, alpha)
    } else {
        (0.76, 0.78, 0.84, alpha)
    };
    draw_pango_text(
        cr,
        &value_text,
        rect.x + rect.w - 64.0,
        rect.y + (rect.h - 15.0) * 0.5,
        50.0,
        "Inter SemiBold 8.6",
        pango::Alignment::Right,
        val_rgba,
    );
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
        ControlTileId::Screenshot => draw_camera_icon(cr, cx, cy, rgba),
        ControlTileId::Wallpapers => draw_wallpaper_icon(cr, cx, cy, rgba),
    }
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
