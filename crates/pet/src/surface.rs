use crate::model::{PetCharacter, PetMood, PetState};
use crate::render::draw_pet;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const PET_W: i32 = 180;
const PET_H: i32 = 190;

struct Runtime {
    window: gtk::ApplicationWindow,
    canvas: gtk::DrawingArea,
    state: PetState,
    accent: (u8, u8, u8),
    epoch: Instant,
    last_interaction: Instant,
    happy_until: Option<Instant>,
    speech: Option<(String, Instant)>,
    music_playing: bool,
    bass: f64,
    energy: f64,
    look_x: f64,
    look_y: f64,
    hypr_socket: Option<PathBuf>,
    drag_origin: Option<(i32, i32)>,
    drag_moved: bool,
}

#[derive(Clone)]
pub struct PetOverlay {
    rt: Rc<RefCell<Runtime>>,
    timer_running: Rc<Cell<bool>>,
}

impl PetOverlay {
    pub fn mount(app: &gtk::Application, accent: (u8, u8, u8)) -> Self {
        let state = PetState::load();
        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Rivet Companion")
            .decorated(false)
            .resizable(false)
            .default_width(PET_W)
            .default_height(PET_H)
            .build();
        window.add_css_class("rivet-transparent");

        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
            window.init_layer_shell();
            window.set_namespace(Some("rivet-pet"));
            window.set_layer(Layer::Top);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Left, true);
            apply_position(&window, state.x, state.y);
        }

        let canvas = gtk::DrawingArea::new();
        canvas.set_content_width(PET_W);
        canvas.set_content_height(PET_H);
        canvas.set_cursor_from_name(Some("grab"));
        window.set_child(Some(&canvas));

        let now = Instant::now();
        let rt = Rc::new(RefCell::new(Runtime {
            window: window.clone(),
            canvas: canvas.clone(),
            state: state.clone(),
            accent,
            epoch: now,
            last_interaction: now,
            happy_until: None,
            speech: None,
            music_playing: false,
            bass: 0.0,
            energy: 0.0,
            look_x: 0.0,
            look_y: 0.0,
            hypr_socket: detect_hypr_socket(),
            drag_origin: None,
            drag_moved: false,
        }));

        let overlay = Self {
            rt: rt.clone(),
            timer_running: Rc::new(Cell::new(false)),
        };

        // Draw callback
        {
            let rt_d = rt.clone();
            canvas.set_draw_func(move |_, cr, w, h| {
                let mut r = rt_d.borrow_mut();
                let now = Instant::now();
                let t = r.epoch.elapsed().as_secs_f64();

                if r.speech.as_ref().is_some_and(|(_, exp)| now >= *exp) {
                    r.speech = None;
                }
                let heart_alpha = r
                    .happy_until
                    .map(|until| {
                        let rem = until.saturating_duration_since(now).as_secs_f64();
                        (rem / 2.2).clamp(0.0, 1.0)
                    })
                    .unwrap_or(0.0);
                if heart_alpha <= 0.0 {
                    r.happy_until = None;
                }

                let mood = if r.happy_until.is_some() {
                    PetMood::Happy
                } else if r.energy > 0.06 || r.music_playing {
                    PetMood::Vibing
                } else if r.last_interaction.elapsed().as_secs() > 75 {
                    PetMood::Sleepy
                } else {
                    PetMood::Idle
                };

                let speech = r.speech.as_ref().map(|(s, _)| s.as_str());
                draw_pet(
                    cr,
                    w as f64,
                    h as f64,
                    r.state.character,
                    mood,
                    t,
                    r.bass,
                    r.energy,
                    r.look_x,
                    r.look_y,
                    r.accent,
                    speech,
                    heart_alpha,
                );
            });
        }

        // Left-button drag anywhere on screen (or short click to pet!)
        {
            let drag = gtk::GestureDrag::new();
            drag.set_button(1);

            let rt_b = rt.clone();
            drag.connect_drag_begin(move |_, _, _| {
                let mut r = rt_b.borrow_mut();
                r.drag_origin = Some((r.state.x, r.state.y));
                r.drag_moved = false;
                r.last_interaction = Instant::now();
                r.canvas.set_cursor_from_name(Some("grabbing"));
            });

            let rt_u = rt.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                let mut r = rt_u.borrow_mut();
                if dx.hypot(dy) >= 6.0 {
                    r.drag_moved = true;
                }
                if r.drag_moved
                    && let Some((ox, oy)) = r.drag_origin
                {
                    let (max_x, max_y) = monitor_bounds(&r.window);
                    let nx = (ox + dx.round() as i32).clamp(0, (max_x - PET_W).max(0));
                    let ny = (oy + dy.round() as i32).clamp(0, (max_y - PET_H).max(0));
                    r.state.x = nx;
                    r.state.y = ny;
                    #[cfg(feature = "layer-shell")]
                    apply_position(&r.window, nx, ny);
                }
            });

            let rt_e = rt.clone();
            drag.connect_drag_end(move |_, _, _| {
                let mut r = rt_e.borrow_mut();
                r.canvas.set_cursor_from_name(Some("grab"));
                r.drag_origin = None;
                if r.drag_moved {
                    r.state.save();
                } else {
                    // Short click = headpat!
                    let now = Instant::now();
                    r.last_interaction = now;
                    r.happy_until = Some(now + Duration::from_millis(2200));
                    let lines = match r.state.character {
                        PetCharacter::Robin => ["Fufufu~", "Nice to see you~", "Vibing nicely~"],
                        PetCharacter::Nami => ["Hey there!", "Got any berries?", "Let's vibe!"],
                    };
                    let idx = (r.epoch.elapsed().as_millis() as usize) % lines.len();
                    r.speech = Some((lines[idx].into(), now + Duration::from_secs(3)));
                    r.canvas.queue_draw();
                }
                r.drag_moved = false;
            });

            canvas.add_controller(drag);
        }

        // Right-click: switch between Nico Robin & Nami!
        {
            let rclick = gtk::GestureClick::new();
            rclick.set_button(3);
            let rt_r = rt.clone();
            rclick.connect_pressed(move |_, _, _, _| {
                let mut r = rt_r.borrow_mut();
                let now = Instant::now();
                r.last_interaction = now;
                r.state.character = r.state.character.next();
                r.state.save();
                let msg = format!("Hi, I'm {}!", r.state.character.label());
                r.speech = Some((msg, now + Duration::from_secs(3)));
                r.canvas.queue_draw();
            });
            canvas.add_controller(rclick);
        }

        if state.enabled {
            overlay.show();
        }

        overlay
    }

    pub fn is_open(&self) -> bool {
        self.rt.borrow().state.enabled
    }

    pub fn show(&self) {
        {
            let mut r = self.rt.borrow_mut();
            r.state.enabled = true;
            r.state.save();
            r.window.set_visible(true);
            r.canvas.queue_draw();
        }
        self.ensure_timer();
    }

    pub fn hide(&self) {
        let mut r = self.rt.borrow_mut();
        r.state.enabled = false;
        r.state.save();
        r.window.set_visible(false);
    }

    pub fn toggle(&self) {
        if self.is_open() {
            self.hide();
        } else {
            self.show();
        }
    }

    pub fn set_accent(&self, rgb: [u8; 3]) {
        let mut r = self.rt.borrow_mut();
        r.accent = (rgb[0], rgb[1], rgb[2]);
        if r.state.enabled {
            r.canvas.queue_draw();
        }
    }

    pub fn set_music_playing(&self, playing: bool) {
        self.rt.borrow_mut().music_playing = playing;
    }

    /// Feeds live PipeWire FFT spectrum bars into her head-bobbing & vibing physics.
    pub fn on_audio_bars(&self, bars: &[f64]) {
        let mut r = self.rt.borrow_mut();
        if bars.is_empty() {
            return;
        }
        let low_n = (bars.len() / 3).max(1);
        let bass_raw: f64 = bars[..low_n].iter().sum::<f64>() / low_n as f64;
        let energy_raw: f64 = bars.iter().sum::<f64>() / bars.len() as f64;
        // Snappy attack, smooth release
        r.bass = if bass_raw > r.bass {
            r.bass * 0.35 + bass_raw * 0.65
        } else {
            r.bass * 0.80 + bass_raw * 0.20
        };
        r.energy = r.energy * 0.65 + energy_raw * 0.35;
    }

    pub fn say(&self, text: impl Into<String>, secs: u64) {
        let mut r = self.rt.borrow_mut();
        r.last_interaction = Instant::now();
        r.speech = Some((text.into(), Instant::now() + Duration::from_secs(secs)));
        if r.state.enabled {
            r.canvas.queue_draw();
        }
    }

    fn ensure_timer(&self) {
        if self.timer_running.replace(true) {
            return;
        }
        let rt = self.rt.clone();
        let running = self.timer_running.clone();
        glib::timeout_add_local(Duration::from_millis(33), move || {
            let enabled = {
                let mut r = rt.borrow_mut();
                if r.state.enabled {
                    // Decay audio energy smoothly when quiet
                    r.bass *= 0.90;
                    r.energy *= 0.92;

                    // Global cursor-tracking eyes via ultra-fast Hyprland Unix socket read
                    if let Some(ref sock) = r.hypr_socket
                        && let Some((cx, cy)) = query_hypr_cursor(sock)
                    {
                        let eye_x = r.state.x as f64 + (PET_W as f64 * 0.5);
                        let eye_y = r.state.y as f64 + (PET_H as f64 - 94.0);
                        let dx = cx - eye_x;
                        let dy = cy - eye_y;
                        let dist = dx.hypot(dy).max(1.0);
                        let norm = (dist / 260.0).min(1.0);
                        let target_x = (dx / dist) * norm;
                        let target_y = (dy / dist) * norm;
                        r.look_x += (target_x - r.look_x) * 0.28;
                        r.look_y += (target_y - r.look_y) * 0.28;
                    }

                    r.canvas.queue_draw();
                    true
                } else {
                    false
                }
            };
            if !enabled {
                running.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

fn detect_hypr_socket() -> Option<PathBuf> {
    let sig = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    if sig.is_empty() {
        return None;
    }
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    Some(runtime_dir.join("hypr").join(sig).join(".socket.sock"))
}

fn query_hypr_cursor(socket: &PathBuf) -> Option<(f64, f64)> {
    let mut stream = UnixStream::connect(socket).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(8)));
    stream.write_all(b"cursorpos").ok()?;
    let mut buf = [0u8; 64];
    let n = stream.read(&mut buf).ok()?;
    let s = std::str::from_utf8(&buf[..n]).ok()?;
    let (xs, ys) = s.trim().split_once(',')?;
    let x = xs.trim().parse::<f64>().ok()?;
    let y = ys.trim().parse::<f64>().ok()?;
    Some((x, y))
}

fn monitor_bounds(window: &gtk::ApplicationWindow) -> (i32, i32) {
    if let Some(display) = gtk::gdk::Display::default()
        && let Some(surf) = window.surface()
        && let Some(mon) = display.monitor_at_surface(&surf)
    {
        let g = mon.geometry();
        return (g.width(), g.height());
    }
    (1920, 1080)
}

#[cfg(feature = "layer-shell")]
fn apply_position(window: &gtk::ApplicationWindow, x: i32, y: i32) {
    use gtk4_layer_shell::{Edge, LayerShell};
    window.set_margin(Edge::Left, x);
    window.set_margin(Edge::Top, y);
}
