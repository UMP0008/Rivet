//! Zero-idle-CPU Linux `evdev` multi-touchscreen monitor and gesture recognizer.
//!
//! Opens the system's direct multi-touch screen (e.g. `ELAN Touchscreen`) in a dedicated
//! blocking OS thread so it consumes 0% CPU when untouched. Emits normalized touch points
//! for live ripple animations and recognizes multi-finger / edge gestures cleanly.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use tokio::sync::mpsc;

const EV_SYN: u16 = 0x00;
const EV_ABS: u16 = 0x03;
const SYN_REPORT: u16 = 0x00;

const ABS_MT_SLOT: u16 = 0x2f;
const ABS_MT_POSITION_X: u16 = 0x35;
const ABS_MT_POSITION_Y: u16 = 0x36;
const ABS_MT_TRACKING_ID: u16 = 0x39;

/// `_IOR('E', 0x40 + 0x35, struct input_absinfo)` on Linux.
const EVIOCGABS_MT_X: u64 = 0x8018_4575;
/// `_IOR('E', 0x40 + 0x36, struct input_absinfo)` on Linux.
const EVIOCGABS_MT_Y: u64 = 0x8018_4576;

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

/// Recognized multi-finger or edge touchscreen gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchGesture {
    ThreeFingerUp,
    ThreeFingerDown,
    ThreeFingerLeft,
    ThreeFingerRight,
    FourFingerUp,
    FourFingerDown,
    TopEdgeDown,
    BottomEdgeUp,
}

/// Unified event emitted by the touchscreen monitor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TouchSignal {
    Point(TouchPointEvent),
    Gesture(TouchGesture),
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
#[derive(Debug, Default)]
pub struct TouchTracker {
    current_slot: i32,
    slots: HashMap<i32, ActiveSlot>,
    peak_fingers: usize,
    gesture_fired: bool,
    multi_start_centroid: Option<(f64, f64)>,
    multi_finger_count: usize,
}

impl TouchTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Processes a single normalized `evdev` field update; call [`Self::flush_syn`] on `SYN_REPORT`.
    pub fn handle_abs(&mut self, code: u16, value: i32, min_x: i32, max_x: i32, min_y: i32, max_y: i32) {
        match code {
            ABS_MT_SLOT => {
                self.current_slot = value;
            }
            ABS_MT_TRACKING_ID => {
                if value >= 0 {
                    let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                        tracking_id: value,
                        start_x: 0.5,
                        start_y: 0.5,
                        x: 0.5,
                        y: 0.5,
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
                let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                    tracking_id: 0,
                    start_x: norm,
                    start_y: 0.5,
                    x: norm,
                    y: 0.5,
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
                let entry = self.slots.entry(self.current_slot).or_insert(ActiveSlot {
                    tracking_id: 0,
                    start_x: 0.5,
                    start_y: norm,
                    x: 0.5,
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
            _ => {}
        }
    }

    /// Commits a `SYN_REPORT` frame, returning all point events and any recognized gesture.
    pub fn flush_syn(&mut self) -> Vec<TouchSignal> {
        let mut out = Vec::new();
        let mut to_remove = Vec::new();

        for (&slot_id, slot) in &mut self.slots {
            if let Some(phase) = slot.dirty_phase.take() {
                out.push(TouchSignal::Point(TouchPointEvent {
                    slot: slot_id,
                    phase,
                    x_norm: slot.x,
                    y_norm: slot.y,
                }));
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
            self.multi_start_centroid = None;
            self.multi_finger_count = 0;
            return out;
        }

        if active_count > self.peak_fingers {
            self.peak_fingers = active_count;
        }

        if !self.gesture_fired {
            if active_count >= 3 {
                let (cx, cy) = self.centroid();
                if self.multi_finger_count != active_count {
                    // Anchor centroid when the 3rd or 4th finger lands.
                    self.multi_finger_count = active_count;
                    self.multi_start_centroid = Some((cx, cy));
                } else if let Some((sx, sy)) = self.multi_start_centroid {
                    let dx = cx - sx;
                    let dy = cy - sy;
                    let threshold = if active_count >= 4 { 0.11 } else { 0.13 };
                    if dy.abs() > dx.abs() * 1.25 && dy.abs() >= threshold {
                        let gesture = match (active_count >= 4, dy < 0.0) {
                            (true, true) => TouchGesture::FourFingerUp,
                            (true, false) => TouchGesture::FourFingerDown,
                            (false, true) => TouchGesture::ThreeFingerUp,
                            (false, false) => TouchGesture::ThreeFingerDown,
                        };
                        self.gesture_fired = true;
                        out.push(TouchSignal::Gesture(gesture));
                    } else if active_count == 3 && dx.abs() > dy.abs() * 1.25 && dx.abs() >= threshold
                    {
                        let gesture = if dx < 0.0 {
                            TouchGesture::ThreeFingerLeft
                        } else {
                            TouchGesture::ThreeFingerRight
                        };
                        self.gesture_fired = true;
                        out.push(TouchSignal::Gesture(gesture));
                    }
                }
            } else if active_count == 1
                && self.peak_fingers == 1
                && let Some(slot) = self.slots.values().next()
            {
                let dy = slot.y - slot.start_y;
                let dx = (slot.x - slot.start_x).abs();
                // Top-center edge swipe down -> Dynamic Island Hub
                if slot.start_y <= 0.035
                    && (0.28..=0.72).contains(&slot.start_x)
                    && dy >= 0.085
                    && dy > dx * 1.3
                {
                    self.gesture_fired = true;
                    out.push(TouchSignal::Gesture(TouchGesture::TopEdgeDown));
                } else if slot.start_y >= 0.965
                    && (0.22..=0.78).contains(&slot.start_x)
                    && dy <= -0.085
                    && (-dy) > dx * 1.3
                {
                    self.gesture_fired = true;
                    out.push(TouchSignal::Gesture(TouchGesture::BottomEdgeUp));
                }
            }
        }

        out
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

struct DiscoveredTouchscreen {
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

fn discover_touchscreen() -> Option<DiscoveredTouchscreen> {
    let entries = fs::read_dir("/sys/class/input").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with("event") {
            continue;
        }
        let dev_name_path = entry.path().join("device/name");
        let Ok(dev_name) = fs::read_to_string(&dev_name_path) else {
            continue;
        };
        let lower = dev_name.trim().to_ascii_lowercase();
        let looks_like_touchscreen = lower.contains("touchscreen")
            || lower.contains("touch screen")
            || (lower.contains("elan") && !lower.contains("touchpad") && !lower.contains("unknown"))
            || (lower.contains("goodix") && !lower.contains("touchpad"))
            || (lower.contains("wacom") && lower.contains("finger"));
        if !looks_like_touchscreen || lower.contains("unknown") {
            continue;
        }

        let dev_path = Path::new("/dev/input").join(&name);
        let Ok(file) = File::open(&dev_path) else {
            continue;
        };
        if let (Some(ax), Some(ay)) = (
            query_abs_info(&file, EVIOCGABS_MT_X),
            query_abs_info(&file, EVIOCGABS_MT_Y),
        ) {
            return Some(DiscoveredTouchscreen {
                path: dev_path,
                min_x: ax.minimum,
                max_x: ax.maximum,
                min_y: ay.minimum,
                max_y: ay.maximum,
            });
        }
    }
    None
}

/// Spawns a blocking OS thread reading the system touchscreen (if present & readable).
/// Returns a receiver for live touch points and recognized touchscreen gestures.
pub fn spawn_touch_monitor() -> mpsc::Receiver<TouchSignal> {
    let (tx, rx) = mpsc::channel(256);

    std::thread::Builder::new()
        .name("rivet-touch".to_string())
        .spawn(move || {
            let Some(dev) = discover_touchscreen() else {
                return;
            };
            let Ok(mut file) = File::open(&dev.path) else {
                return;
            };

            let mut tracker = TouchTracker::new();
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
                            tracker.handle_abs(code, ev.value, dev.min_x, dev.max_x, dev.min_y, dev.max_y);
                        }
                        (EV_SYN, SYN_REPORT) => {
                            for sig in tracker.flush_syn() {
                                if tx.blocking_send(sig).is_err() {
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
        let mut t = TouchTracker::new();
        push_finger(&mut t, 0, 10, 400, 600);
        push_finger(&mut t, 1, 11, 500, 600);
        push_finger(&mut t, 2, 12, 600, 600);
        let s1 = t.flush_syn();
        assert!(!s1.iter().any(|s| matches!(s, TouchSignal::Gesture(_))));

        move_finger(&mut t, 0, 400, 400);
        move_finger(&mut t, 1, 500, 400);
        move_finger(&mut t, 2, 600, 400);
        let s2 = t.flush_syn();
        assert!(s2.contains(&TouchSignal::Gesture(TouchGesture::ThreeFingerUp)));

        // Continuing upward should not re-trigger until fingers lift.
        move_finger(&mut t, 0, 400, 200);
        move_finger(&mut t, 1, 500, 200);
        move_finger(&mut t, 2, 600, 200);
        let s3 = t.flush_syn();
        assert!(!s3.iter().any(|s| matches!(s, TouchSignal::Gesture(_))));
    }

    #[test]
    fn recognizes_top_edge_swipe_down() {
        let mut t = TouchTracker::new();
        push_finger(&mut t, 0, 1, 500, 10);
        let _ = t.flush_syn();

        move_finger(&mut t, 0, 505, 140);
        let sigs = t.flush_syn();
        assert!(sigs.contains(&TouchSignal::Gesture(TouchGesture::TopEdgeDown)));
    }
}
