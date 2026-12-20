//! Zero-idle-CPU Linux `evdev` touchscreen & trackpad multi-touch monitor.
//!
//! - Opens the direct touchscreen (e.g. `ELAN Touchscreen`) in a blocking OS thread:
//!   emits exact normalized touch points for the ripple overlay + multi-finger/edge gestures.
//! - Opens the multi-touch touchpad (e.g. `DLL06FE Touchpad`) in a blocking OS thread:
//!   recognizes deliberate 3-finger and 4-finger swipes with cooldown protection so
//!   2-finger scrolling never triggers accidental gestures.
//!
//! Both threads block in `read(2)` and consume 0.0% CPU when idle.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;

const EV_SYN: u16 = 0x00;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0x00;

const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

/// `_IOR('E', 0x40 + 0x35, struct input_absinfo)` on Linux.
const EVIOCGABS_MT_X: u64 = 0x8018_4575;
/// `_IOR('E', 0x40 + 0x36, struct input_absinfo)` on Linux.
const EVIOCGABS_MT_Y: u64 = 0x8018_4576;

const GESTURE_COOLDOWN: Duration = Duration::from_millis(450);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct InputAbsInfo {
    value: i32,
    minimum: i32,
    maximum: i32,
    fuzz: i32,
    flat: i32,
    resolution: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RawInputEvent {
    tv_sec: isize,
    tv_usec: isize,
    type_: u16,
    code: u16,
    value: i32,
}

unsafe extern "C" {
    fn ioctl(fd: i32, request: u64, ...) -> i32;
}

/// Phase of a single finger contact point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchPhase {
    Down,
    Move,
    Up,
}

/// Normalized screen-space touch event (`x_norm`, `y_norm` in `0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchPointEvent {
    pub slot: i32,
    pub phase: TouchPhase,
    pub x_norm: f64,
    pub y_norm: f64,
}

/// Recognized multi-finger or edge gestures (from touchscreen or trackpad).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchGesture {
    TwoFingerRight,
    ThreeFingerUp,
    ThreeFingerDown,
    ThreeFingerLeft,
    ThreeFingerRight,
    FourFingerUp,
    FourFingerDown,
    TopEdgeDown,
    BottomEdgeUp,
}

/// Unified event emitted by the touchscreen & trackpad monitors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TouchSignal {
    Point(TouchPointEvent),
    Gesture(TouchGesture),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Touchscreen,
    Touchpad,
}

#[derive(Debug, Clone, Copy)]
struct ActiveSlot {
    tracking_id: i32,
    start_x: f64,
    start_y: f64,
    x: f64,
    y: f64,
    dirty_phase: Option<TouchPhase>,
}

/// Pure, testable multi-touch state machine & gesture recognizer.
#[derive(Debug)]
pub struct TouchTracker {
    kind: InputKind,
    current_slot: i32,
    slots: HashMap<i32, ActiveSlot>,
    last_slot_pos: HashMap<i32, (f64, f64)>,
    peak_fingers: usize,
    gesture_fired: bool,
    two_start_centroid: Option<(f64, f64)>,
    multi_start_centroid: Option<(f64, f64)>,
    multi_finger_count: usize,
    last_gesture_at: Option<Instant>,
}

impl Default for TouchTracker {
    fn default() -> Self {
        Self::new(InputKind::Touchscreen)
    }
}

impl TouchTracker {
    pub fn new(kind: InputKind) -> Self {
        Self {
            kind,
            current_slot: 0,
            slots: HashMap::new(),
            last_slot_pos: HashMap::new(),
            peak_fingers: 0,
            gesture_fired: false,
            two_start_centroid: None,
            multi_start_centroid: None,
            multi_finger_count: 0,
            last_gesture_at: None,
        }
    }

    /// Processes a single `EV_ABS` event; call [`Self::flush_syn`] on `SYN_REPORT`.
    pub fn handle_abs(
        &mut self,
        code: u16,
        value: i32,
        min_x: i32,
        max_x: i32,
        min_y: i32,
        max_y: i32,
    ) {
        match code {
            ABS_MT_SLOT => {
                self.current_slot = value;
            }
            ABS_MT_TRACKING_ID => {
                if value >= 0 {
                    let (lx, ly) = self
                        .last_slot_pos
                        .get(&self.current_slot)
                        .copied()
                        .unwrap_or((0.5, 0.5));
                    let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                        tracking_id: value,
                        start_x: lx,
                        start_y: ly,
                        x: lx,
                        y: ly,
                        dirty_phase: Some(TouchPhase::Down),
                    });
                    entry.tracking_id = value;
                    entry.dirty_phase = Some(TouchPhase::Down);
                } else if let Some(slot) = self.slots.get_mut(&self.current_slot) {
                    slot.tracking_id = -1;
                    slot.dirty_phase = Some(TouchPhase::Up);
                }
            }
            ABS_MT_POSITION_X => {
                let norm = normalize_axis(value, min_x, max_x);
                let pos = self.last_slot_pos.entry(self.current_slot).or_insert((norm, 0.5));
                pos.0 = norm;
                let ly = pos.1;
                let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                    tracking_id: 0,
                    start_x: norm,
                    start_y: ly,
                    x: norm,
                    y: ly,
                    dirty_phase: Some(TouchPhase::Down),
                });
                if entry.dirty_phase == Some(TouchPhase::Down) {
                    entry.start_x = norm;
                } else if entry.dirty_phase.is_none() {
                    entry.dirty_phase = Some(TouchPhase::Move);
                }
                entry.x = norm;
            }
            ABS_MT_POSITION_Y => {
                let norm = normalize_axis(value, min_y, max_y);
                let pos = self.last_slot_pos.entry(self.current_slot).or_insert((0.5, norm));
                pos.1 = norm;
                let lx = pos.0;
                let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                    tracking_id: 0,
                    start_x: lx,
                    start_y: norm,
                    x: lx,
                    y: norm,
                    dirty_phase: Some(TouchPhase::Down),
                });
                if entry.dirty_phase == Some(TouchPhase::Down) {
                    entry.start_y = norm;
                } else if entry.dirty_phase.is_none() {
                    entry.dirty_phase = Some(TouchPhase::Move);
                }
                entry.y = norm;
            }
            ABS_X => {
                let norm = normalize_axis(value, min_x, max_x);
                self.last_slot_pos.entry(0).or_insert((norm, 0.5)).0 = norm;
            }
            ABS_Y => {
                let norm = normalize_axis(value, min_y, max_y);
                self.last_slot_pos.entry(0).or_insert((0.5, norm)).1 = norm;
            }
            _ => {}
        }
    }

    /// Commits a `SYN_REPORT` frame, returning point events (touchscreen only) and any gesture.
    pub fn flush_syn(&mut self) -> Vec<TouchSignal> {
        let mut out = Vec::new();
        let mut to_remove = Vec::new();

        for (&slot_id, slot) in &mut self.slots {
            if let Some(phase) = slot.dirty_phase.take() {
                if self.kind == InputKind::Touchscreen {
                    out.push(TouchSignal::Point(TouchPointEvent {
                        slot: slot_id,
                        phase,
                        x_norm: slot.x,
                        y_norm: slot.y,
                    }));
                }
                if phase == TouchPhase::Up {
                    to_remove.push(slot_id);
                }
            }
        }

        for id in to_remove {
            self.slots.remove(&id);
        }

        let active_count = self.slots.len();
        if active_count == 0 {
            self.peak_fingers = 0;
            self.gesture_fired = false;
            self.two_start_centroid = None;
            self.multi_start_centroid = None;
            self.multi_finger_count = 0;
            return out;
        }

        if active_count > self.peak_fingers {
            self.peak_fingers = active_count;
        }

        let in_cooldown = self
            .last_gesture_at
            .is_some_and(|t| t.elapsed() < GESTURE_COOLDOWN);

        if !self.gesture_fired && !in_cooldown {
            if active_count >= 3 {
                let (cx, cy) = self.centroid();
                match self.multi_start_centroid {
                    None => {
                        self.multi_start_centroid = Some((cx, cy));
                        self.multi_finger_count = active_count;
                    }
                    Some((sx, sy)) => {
                        if active_count > self.multi_finger_count
                            && (cx - sx).hypot(cy - sy) < 0.05
                        {
                            self.multi_finger_count = active_count;
                            self.multi_start_centroid = Some((cx, cy));
                        } else {
                            // Deliberate swipe thresholds so 2-finger scrolling + palm brush
                            // never fires spurious workspace jumps.
                            let thresh = match self.kind {
                                InputKind::Touchpad => 0.20,
                                InputKind::Touchscreen => 0.13,
                            };
                            if let Some(g) = self.classify_multi_swipe(
                                active_count,
                                cx - sx,
                                cy - sy,
                                thresh,
                            ) {
                                self.gesture_fired = true;
                                self.last_gesture_at = Some(Instant::now());
                                out.push(TouchSignal::Gesture(g));
                            }
                        }
                    }
                }
            } else if active_count == 2 && self.peak_fingers == 2 {
                let (cx, cy) = self.centroid();
                match self.two_start_centroid {
                    None => {
                        self.two_start_centroid = Some((cx, cy));
                    }
                    Some((sx, sy)) => {
                        let dx = cx - sx;
                        let dy = (cy - sy).abs();
                        let thresh = match self.kind {
                            InputKind::Touchpad => 0.24,
                            InputKind::Touchscreen => 0.16,
                        };
                        // Strictly horizontal right swipe so vertical 2-finger scrolling never fires.
                        if dx >= thresh && dx > dy * 2.2 {
                            self.gesture_fired = true;
                            self.last_gesture_at = Some(Instant::now());
                            out.push(TouchSignal::Gesture(TouchGesture::TwoFingerRight));
                        }
                    }
                }
            } else if self.kind == InputKind::Touchscreen
                && active_count == 1
                && self.peak_fingers == 1
                && let Some(slot) = self.slots.values().next()
            {
                let dy = slot.y - slot.start_y;
                let dx = (slot.x - slot.start_x).abs();
                if slot.start_y <= 0.04
                    && (0.25..=0.75).contains(&slot.start_x)
                    && dy >= 0.09
                    && dy > dx * 1.3
                {
                    self.gesture_fired = true;
                    self.last_gesture_at = Some(Instant::now());
                    out.push(TouchSignal::Gesture(TouchGesture::TopEdgeDown));
                } else if slot.start_y >= 0.96
                    && (0.20..=0.80).contains(&slot.start_x)
                    && dy <= -0.09
                    && (-dy) > dx * 1.3
                {
                    self.gesture_fired = true;
                    self.last_gesture_at = Some(Instant::now());
                    out.push(TouchSignal::Gesture(TouchGesture::BottomEdgeUp));
                }
            }
        }

        out
    }

    fn classify_multi_swipe(
        &self,
        fingers: usize,
        dx: f64,
        dy: f64,
        threshold: f64,
    ) -> Option<TouchGesture> {
        if dy.abs() > dx.abs() * 1.35 && dy.abs() >= threshold {
            return Some(match (fingers >= 4, dy < 0.0) {
                (true, true) => TouchGesture::FourFingerUp,
                (true, false) => TouchGesture::FourFingerDown,
                (false, true) => TouchGesture::ThreeFingerUp,
                (false, false) => TouchGesture::ThreeFingerDown,
            });
        }
        if fingers == 3 && dx.abs() > dy.abs() * 1.35 && dx.abs() >= threshold {
            return Some(if dx < 0.0 {
                TouchGesture::ThreeFingerLeft
            } else {
                TouchGesture::ThreeFingerRight
            });
        }
        None
    }

    fn centroid(&self) -> (f64, f64) {
        let count = self.slots.len().max(1) as f64;
        let (sx, sy) = self
            .slots
            .values()
            .fold((0.0, 0.0), |(ax, ay), s| (ax + s.x, ay + s.y));
        (sx / count, sy / count)
    }
}

fn normalize_axis(value: i32, min: i32, max: i32) -> f64 {
    let span = (max - min).max(1) as f64;
    ((value - min) as f64 / span).clamp(0.0, 1.0)
}

struct DiscoveredDevice {
    kind: InputKind,
    path: PathBuf,
    min_x: i32,
    max_x: i32,
    min_y: i32,
    max_y: i32,
}

fn query_abs_info(file: &File, req: u64) -> Option<InputAbsInfo> {
    let mut info = InputAbsInfo::default();
    let rc = unsafe { ioctl(file.as_raw_fd(), req, &mut info as *mut InputAbsInfo) };
    if rc == 0 && info.maximum > info.minimum {
        Some(info)
    } else {
        None
    }
}

fn discover_devices() -> Vec<DiscoveredDevice> {
    let mut found = Vec::new();
    let mut has_touchscreen = false;
    let mut has_touchpad = false;

    let Ok(entries) = fs::read_dir("/sys/class/input") else {
        return found;
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("event"))
        .collect();
    names.sort();

    for name in names {
        let dev_name_path = Path::new("/sys/class/input").join(&name).join("device/name");
        let Ok(dev_name) = fs::read_to_string(&dev_name_path) else {
            continue;
        };
        let lower = dev_name.trim().to_ascii_lowercase();
        if lower.contains("unknown") {
            continue;
        }

        let kind = if !has_touchpad && lower.contains("touchpad") {
            InputKind::Touchpad
        } else if !has_touchscreen
            && (lower.contains("touchscreen")
                || lower.contains("touch screen")
                || (lower.contains("elan") && !lower.contains("touchpad"))
                || (lower.contains("goodix") && !lower.contains("touchpad"))
                || (lower.contains("wacom") && lower.contains("finger")))
        {
            InputKind::Touchscreen
        } else {
            continue;
        };

        let dev_path = Path::new("/dev/input").join(&name);
        let Ok(file) = File::open(&dev_path) else {
            continue;
        };
        if let (Some(ax), Some(ay)) = (
            query_abs_info(&file, EVIOCGABS_MT_X),
            query_abs_info(&file, EVIOCGABS_MT_Y),
        ) {
            match kind {
                InputKind::Touchscreen => has_touchscreen = true,
                InputKind::Touchpad => has_touchpad = true,
            }
            found.push(DiscoveredDevice {
                kind,
                path: dev_path,
                min_x: ax.minimum,
                max_x: ax.maximum,
                min_y: ay.minimum,
                max_y: ay.maximum,
            });
        }
    }
    found
}

/// Spawns blocking OS threads reading the system touchscreen & touchpad (if present & readable).
/// Returns a unified receiver for live touchscreen points and recognized gestures.
pub fn spawn_touch_monitor() -> mpsc::Receiver<TouchSignal> {
    let (tx, rx) = mpsc::channel(256);

    for dev in discover_devices() {
        let tx_dev = tx.clone();
        let thread_name = match dev.kind {
            InputKind::Touchscreen => "rivet-touch",
            InputKind::Touchpad => "rivet-pad",
        };
        std::thread::Builder::new()
            .name(thread_name.to_string())
            .spawn(move || {
                let Ok(mut file) = File::open(&dev.path) else {
                    return;
                };
                let mut tracker = TouchTracker::new(dev.kind);
                let ev_size = std::mem::size_of::<RawInputEvent>();
                let mut buf = vec![0u8; ev_size * 32];

                while let Ok(n) = file.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let count = n / ev_size;
                    for i in 0..count {
                        let offset = i * ev_size;
                        // Safety: `RawInputEvent` is `#[repr(C)]` plain integers and `offset + ev_size <= n`.
                        let ev = unsafe {
                            std::ptr::read_unaligned(buf.as_ptr().add(offset).cast::<RawInputEvent>())
                        };
                        match (ev.type_, ev.code) {
                            (EV_ABS, code) => {
                                tracker.handle_abs(
                                    code,
                                    ev.value,
                                    dev.min_x,
                                    dev.max_x,
                                    dev.min_y,
                                    dev.max_y,
                                );
                            }
                            (EV_SYN, SYN_REPORT) => {
                                for sig in tracker.flush_syn() {
                                    if tx_dev.blocking_send(sig).is_err() {
                                        return;
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            })
            .ok();
    }

    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_finger(t: &mut TouchTracker, slot: i32, id: i32, x: i32, y: i32) {
        t.handle_abs(ABS_MT_SLOT, slot, 0, 1000, 0, 1000);
        t.handle_abs(ABS_MT_TRACKING_ID, id, 0, 1000, 0, 1000);
        if id >= 0 {
            t.handle_abs(ABS_MT_POSITION_X, x, 0, 1000, 0, 1000);
            t.handle_abs(ABS_MT_POSITION_Y, y, 0, 1000, 0, 1000);
        }
    }

    fn move_finger(t: &mut TouchTracker, slot: i32, x: i32, y: i32) {
        t.handle_abs(ABS_MT_SLOT, slot, 0, 1000, 0, 1000);
        t.handle_abs(ABS_MT_POSITION_X, x, 0, 1000, 0, 1000);
        t.handle_abs(ABS_MT_POSITION_Y, y, 0, 1000, 0, 1000);
    }

    #[test]
    fn recognizes_three_finger_swipe_up_once_per_gesture() {
        let mut t = TouchTracker::new(InputKind::Touchpad);
        push_finger(&mut t, 0, 10, 400, 700);
        push_finger(&mut t, 1, 11, 500, 700);
        push_finger(&mut t, 2, 12, 600, 700);
        let s1 = t.flush_syn();
        assert!(!s1.iter().any(|s| matches!(s, TouchSignal::Gesture(_))));

        // Tiny 5% jitter must NOT trigger
        move_finger(&mut t, 0, 400, 650);
        move_finger(&mut t, 1, 500, 650);
        move_finger(&mut t, 2, 600, 650);
        let s_small = t.flush_syn();
        assert!(!s_small.iter().any(|s| matches!(s, TouchSignal::Gesture(_))));

        // Deliberate 25% swipe triggers ThreeFingerUp once
        move_finger(&mut t, 0, 400, 450);
        move_finger(&mut t, 1, 500, 450);
        move_finger(&mut t, 2, 600, 450);
        let s2 = t.flush_syn();
        assert!(s2.contains(&TouchSignal::Gesture(TouchGesture::ThreeFingerUp)));

        move_finger(&mut t, 0, 400, 250);
        move_finger(&mut t, 1, 500, 250);
        move_finger(&mut t, 2, 600, 250);
        let s3 = t.flush_syn();
        assert!(!s3.iter().any(|s| matches!(s, TouchSignal::Gesture(_))));
    }

    #[test]
    fn preserves_last_slot_position_when_evdev_deduplicates_axis() {
        let mut t = TouchTracker::new(InputKind::Touchscreen);
        push_finger(&mut t, 0, 1, 200, 800);
        let _ = t.flush_syn();
        push_finger(&mut t, 0, -1, 0, 0);
        let _ = t.flush_syn();

        t.handle_abs(ABS_MT_SLOT, 0, 0, 1000, 0, 1000);
        t.handle_abs(ABS_MT_TRACKING_ID, 2, 0, 1000, 0, 1000);
        t.handle_abs(ABS_MT_POSITION_Y, 820, 0, 1000, 0, 1000);
        let sigs = t.flush_syn();
        assert_eq!(
            sigs,
            vec![TouchSignal::Point(TouchPointEvent {
                slot: 0,
                phase: TouchPhase::Down,
                x_norm: 0.2,
                y_norm: 0.82,
            })]
        );
    }

    #[test]
    fn recognizes_two_finger_swipe_right_and_ignores_vertical_scroll() {
        let mut t = TouchTracker::new(InputKind::Touchpad);
        push_finger(&mut t, 0, 1, 300, 500);
        push_finger(&mut t, 1, 2, 350, 500);
        let _ = t.flush_syn();

        // Vertical scroll must NOT trigger TwoFingerRight
        move_finger(&mut t, 0, 320, 200);
        move_finger(&mut t, 1, 370, 200);
        let s_scroll = t.flush_syn();
        assert!(!s_scroll.contains(&TouchSignal::Gesture(TouchGesture::TwoFingerRight)));

        // Lift & deliberate horizontal right swipe MUST trigger TwoFingerRight
        push_finger(&mut t, 0, -1, 0, 0);
        push_finger(&mut t, 1, -1, 0, 0);
        let _ = t.flush_syn();

        push_finger(&mut t, 0, 3, 200, 500);
        push_finger(&mut t, 1, 4, 250, 500);
        let _ = t.flush_syn();

        move_finger(&mut t, 0, 480, 510);
        move_finger(&mut t, 1, 530, 510);
        let s_back = t.flush_syn();
        assert!(s_back.contains(&TouchSignal::Gesture(TouchGesture::TwoFingerRight)));
    }

    #[test]
    fn recognizes_top_edge_swipe_down() {
        let mut t = TouchTracker::new(InputKind::Touchscreen);
        push_finger(&mut t, 0, 1, 500, 10);
        let _ = t.flush_syn();

        move_finger(&mut t, 0, 505, 130);
        let sigs = t.flush_syn();
        assert!(sigs.contains(&TouchSignal::Gesture(TouchGesture::TopEdgeDown)));
    }
}
