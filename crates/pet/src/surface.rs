use crate::ai::{
    AiReply, ChatHistory, CompanionAiConfig, CompanionCommand, execute_command, query_groq,
    speak_kokoro,
};
use crate::assets::CompanionAssets;
use crate::model::{BlinkController, PetMood, PetState};
use crate::render::{character_draw_box, draw_pet};
use crate::voice::{VoiceController, VoiceEvent, VoicePhase};
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PET_W: i32 = 250;
const PET_H: i32 = 285;
const CHAT_BAR_CSS: &str = "
entry.rivet-pet-chat {
    background-color: rgba(10, 10, 15, 0.94);
    color: #f4f4f8;
    border: 1px solid rgba(154, 134, 255, 0.58);
    border-radius: 12px;
    padding: 4px 10px;
    font-size: 12px;
    min-height: 26px;
    caret-color: #c4b5fd;
    box-shadow: none;
}
entry.rivet-pet-chat:focus-within {
    border-color: rgba(188, 168, 255, 0.92);
}
";

type AiResponseMsg = (String, Result<AiReply, String>, CompanionAiConfig);

struct Runtime {
    window: gtk::ApplicationWindow,
    canvas: gtk::DrawingArea,
    chat_entry: gtk::Entry,
    chat_open: bool,
    state: PetState,
    assets: CompanionAssets,
    blink: BlinkController,
    accent: (u8, u8, u8),
    epoch: Instant,
    last_interaction: Instant,
    happy_until: Option<Instant>,
    ai_mood: Option<(PetMood, Instant)>,
    ai_busy: bool,
    ai_busy_flag: Arc<AtomicBool>,
    ai_speaking: Arc<AtomicBool>,
    ai_rx: Option<mpsc::Receiver<AiResponseMsg>>,
    voice: VoiceController,
    voice_rx: mpsc::Receiver<VoiceEvent>,
    voice_phase: VoicePhase,
    voice_level: f64,
    chat_history: ChatHistory,
    history_cursor: Option<usize>,
    preview_mood: Option<PetMood>,
    speech: Option<(String, Instant)>,
    music_playing: bool,
    bass: f64,
    energy: f64,
    look_x: f64,
    look_y: f64,
    smooth_bob: f64,
    smooth_sway: f64,
    smooth_tilt: f64,
    tick_count: u64,
    hypr_socket: Option<PathBuf>,
    drag_origin: Option<(i32, i32)>,
    drag_moved: bool,
    last_click_at: Option<Instant>,
}

#[derive(Clone)]
pub struct PetOverlay {
    rt: Rc<RefCell<Runtime>>,
    timer_running: Rc<Cell<bool>>,
}

impl PetOverlay {
    pub fn mount(app: &gtk::Application, accent: (u8, u8, u8)) -> Self {
        install_chat_css();
        let state = PetState::load();
        let assets = CompanionAssets::load();
        let ai_cfg = CompanionAiConfig::load_or_create();
        let ai_speaking = Arc::new(AtomicBool::new(false));
        let ai_busy_flag = Arc::new(AtomicBool::new(false));
        let (voice, voice_rx) = VoiceController::start(
            state.enabled && ai_cfg.voice_enabled,
            ai_speaking.clone(),
            ai_busy_flag.clone(),
        );

        let window = gtk::ApplicationWindow::builder()
            .application(app)
            .title("Mira — Rivet Companion")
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

        let overlay_box = gtk::Overlay::new();

        let canvas = gtk::DrawingArea::new();
        canvas.set_content_width(PET_W);
        canvas.set_content_height(PET_H);
        canvas.set_cursor_from_name(Some("grab"));
        overlay_box.set_child(Some(&canvas));

        let chat_entry = gtk::Entry::new();
        chat_entry.add_css_class("rivet-pet-chat");
        chat_entry.set_placeholder_text(Some("Talk to Mira... (/help, Esc)"));
        chat_entry.set_visible(false);
        chat_entry.set_halign(gtk::Align::Fill);
        chat_entry.set_valign(gtk::Align::End);
        chat_entry.set_margin_start(10);
        chat_entry.set_margin_end(10);
        chat_entry.set_margin_bottom(8);
        overlay_box.add_overlay(&chat_entry);

        window.set_child(Some(&overlay_box));

        let now = Instant::now();
        let rt = Rc::new(RefCell::new(Runtime {
            window: window.clone(),
            canvas: canvas.clone(),
            chat_entry: chat_entry.clone(),
            chat_open: false,
            state: state.clone(),
            assets,
            blink: BlinkController::new(),
            accent,
            epoch: now,
            last_interaction: now,
            happy_until: None,
            ai_mood: None,
            ai_busy: false,
            ai_busy_flag,
            ai_speaking,
            ai_rx: None,
            voice,
            voice_rx,
            voice_phase: VoicePhase::Off,
            voice_level: 0.0,
            chat_history: ChatHistory::load(),
            history_cursor: None,
            preview_mood: None,
            speech: None,
            music_playing: false,
            bass: 0.0,
            energy: 0.0,
            look_x: 0.0,
            look_y: 0.0,
            smooth_bob: 0.0,
            smooth_sway: 0.0,
            smooth_tilt: 0.0,
            tick_count: 0,
            hypr_socket: detect_hypr_socket(),
            drag_origin: None,
            drag_moved: false,
            last_click_at: None,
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
                if r.ai_mood.as_ref().is_some_and(|(_, exp)| now >= *exp) {
                    r.ai_mood = None;
                }
                let heart_alpha = r
                    .happy_until
                    .map(|until| {
                        let rem = until.saturating_duration_since(now).as_secs_f64();
                        (rem / 2.4).clamp(0.0, 1.0)
                    })
                    .unwrap_or(0.0);
                if heart_alpha <= 0.0 {
                    r.happy_until = None;
                }

                let speaking = r.ai_speaking.load(Ordering::Relaxed);
                let mood = if r.happy_until.is_some() {
                    PetMood::Happy
                } else if let Some((m, _)) = r.ai_mood {
                    m
                } else if let Some(override_mood) = r.preview_mood {
                    override_mood
                } else if r.energy > 0.06 || r.music_playing || speaking {
                    PetMood::Vibing
                } else if r.last_interaction.elapsed().as_secs() > 75 {
                    PetMood::Sleepy
                } else {
                    PetMood::Idle
                };

                let suppress_blink = matches!(mood, PetMood::Happy | PetMood::Sleepy);
                let blink = r.blink.update(t, suppress_blink);

                let speech = r.speech.as_ref().map(|(s, _)| s.as_str());
                let listening_level = if r.voice_phase == VoicePhase::Listening && !r.chat_open {
                    Some(r.voice_level)
                } else {
                    None
                };
                draw_pet(
                    cr,
                    w as f64,
                    h as f64,
                    &r.assets,
                    mood,
                    blink,
                    t,
                    r.bass,
                    r.energy,
                    r.look_x,
                    r.look_y,
                    r.smooth_bob,
                    r.smooth_sway,
                    r.smooth_tilt,
                    r.accent,
                    speech,
                    heart_alpha,
                    listening_level,
                );
            });
        }

        // Chat entry: Enter sends to Groq + Kokoro TTS; Up/Down recalls history; Escape closes
        {
            let rt_send = rt.clone();
            chat_entry.connect_activate(move |entry| {
                let text = entry.text().trim().to_string();
                entry.set_text("");
                rt_send.borrow_mut().history_cursor = None;
                set_chat_open(&rt_send, false);
                if text.is_empty() {
                    return;
                }
                if text.starts_with('/') && handle_slash_command(&rt_send, &text) {
                    return;
                }
                send_ai_prompt(rt_send.clone(), text);
            });

            let key_ctrl = gtk::EventControllerKey::new();
            let rt_key = rt.clone();
            let entry_key = chat_entry.clone();
            key_ctrl.connect_key_pressed(move |_, key, _, _| {
                if key == gtk::gdk::Key::Escape {
                    rt_key.borrow_mut().history_cursor = None;
                    set_chat_open(&rt_key, false);
                    glib::Propagation::Stop
                } else if key == gtk::gdk::Key::Up {
                    let mut r = rt_key.borrow_mut();
                    let prompts: Vec<String> = r
                        .chat_history
                        .user_prompts()
                        .into_iter()
                        .map(str::to_string)
                        .collect();
                    if !prompts.is_empty() {
                        let next_idx = match r.history_cursor {
                            None => prompts.len() - 1,
                            Some(0) => 0,
                            Some(i) => i - 1,
                        };
                        r.history_cursor = Some(next_idx);
                        entry_key.set_text(&prompts[next_idx]);
                        entry_key.set_position(-1);
                    }
                    glib::Propagation::Stop
                } else if key == gtk::gdk::Key::Down {
                    let mut r = rt_key.borrow_mut();
                    let prompts: Vec<String> = r
                        .chat_history
                        .user_prompts()
                        .into_iter()
                        .map(str::to_string)
                        .collect();
                    if let Some(i) = r.history_cursor {
                        if i + 1 < prompts.len() {
                            r.history_cursor = Some(i + 1);
                            entry_key.set_text(&prompts[i + 1]);
                            entry_key.set_position(-1);
                        } else {
                            r.history_cursor = None;
                            entry_key.set_text("");
                        }
                    }
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            chat_entry.add_controller(key_ctrl);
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
                let mut open_chat = false;
                {
                    let mut r = rt_e.borrow_mut();
                    r.canvas.set_cursor_from_name(Some("grab"));
                    r.drag_origin = None;
                    if r.drag_moved {
                        r.state.save();
                        r.last_click_at = None;
                    } else {
                        let now = Instant::now();
                        r.last_interaction = now;
                        let is_double_click = r.last_click_at.is_some_and(|prev| {
                            now.duration_since(prev) <= Duration::from_millis(420)
                        });
                        if is_double_click {
                            r.last_click_at = None;
                            open_chat = !r.chat_open;
                        } else {
                            r.last_click_at = Some(now);
                            if !r.chat_open {
                                // Short single click = headpat!
                                r.happy_until = Some(now + Duration::from_millis(2400));
                                let lines = [
                                    "Hey there~",
                                    "Nice to see you again~",
                                    "Vibing nicely~",
                                    "Double-click to talk to me~",
                                ];
                                let idx = (r.epoch.elapsed().as_millis() as usize) % lines.len();
                                r.speech = Some((lines[idx].into(), now + Duration::from_secs(3)));
                                r.canvas.queue_draw();
                            }
                        }
                    }
                    r.drag_moved = false;
                }
                if open_chat {
                    set_chat_open(&rt_e, true);
                }
            });

            canvas.add_controller(drag);
        }

        // Middle-click: instant 1-click toggle for AI chat input pill
        {
            let mclick = gtk::GestureClick::new();
            mclick.set_button(2);
            let rt_mid = rt.clone();
            mclick.connect_pressed(move |_, _, _, _| {
                let open = !rt_mid.borrow().chat_open;
                set_chat_open(&rt_mid, open);
            });
            canvas.add_controller(mclick);
        }

        // Right-click: cycle companion expression preview (Auto -> Happy -> Curious -> Angry -> Sleepy -> Vibing)
        {
            let rclick = gtk::GestureClick::new();
            rclick.set_button(3);
            let rt_r = rt.clone();
            rclick.connect_pressed(move |_, _, _, _| {
                let mut r = rt_r.borrow_mut();
                let now = Instant::now();
                r.last_interaction = now;
                r.happy_until = None;
                r.ai_mood = None;
                r.preview_mood = PetMood::next_preview(r.preview_mood);
                let msg = r
                    .preview_mood
                    .map(PetMood::preview_line)
                    .unwrap_or("Back to auto~");
                r.speech = Some((msg.into(), now + Duration::from_secs(3)));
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
            let voice_on = CompanionAiConfig::load_or_create().voice_enabled;
            r.voice.set_enabled(voice_on);
            r.canvas.queue_draw();
        }
        self.ensure_timer();
    }

    pub fn hide(&self) {
        set_chat_open(&self.rt, false);
        let mut r = self.rt.borrow_mut();
        r.state.enabled = false;
        r.state.save();
        r.voice.set_enabled(false);
        r.voice_phase = VoicePhase::Off;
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
        let last_cursor = Rc::new(Cell::new((f64::NAN, f64::NAN)));
        let cursor_active_ticks = Rc::new(Cell::new(0u8));
        // Adaptive animation loop: 30 fps when active/vibing/cursor-moving, ~10 fps when idle-breathing.
        glib::timeout_add_local(Duration::from_millis(33), move || {
            let mut voice_prompt: Option<String> = None;
            let enabled = {
                let mut r = rt.borrow_mut();
                if r.state.enabled {
                    r.tick_count = r.tick_count.wrapping_add(1);

                    // Drain wake-word & listening voice events
                    while let Ok(ev) = r.voice_rx.try_recv() {
                        let now = Instant::now();
                        match ev {
                            VoiceEvent::Phase(p) => {
                                r.voice_phase = p;
                                match p {
                                    VoicePhase::Listening => {
                                        r.last_interaction = now;
                                        r.ai_mood =
                                            Some((PetMood::Curious, now + Duration::from_secs(10)));
                                        r.speech = Some((
                                            "Listening...".into(),
                                            now + Duration::from_secs(10),
                                        ));
                                    }
                                    VoicePhase::Transcribing => {
                                        r.last_interaction = now;
                                        r.speech =
                                            Some(("...".into(), now + Duration::from_secs(6)));
                                    }
                                    VoicePhase::Standby | VoicePhase::Off => {
                                        r.voice_level = 0.0;
                                        if r.speech
                                            .as_ref()
                                            .is_some_and(|(s, _)| s == "Listening..." || s == "...")
                                        {
                                            r.speech = None;
                                        }
                                    }
                                }
                            }
                            VoiceEvent::Level(lvl) => {
                                r.voice_level = r.voice_level * 0.50 + (lvl as f64) * 0.50;
                            }
                            VoiceEvent::WakeHeard => {
                                r.last_interaction = now;
                                r.ai_mood =
                                    Some((PetMood::Surprised, now + Duration::from_millis(1200)));
                                r.speech =
                                    Some(("Hm? Listening~".into(), now + Duration::from_secs(9)));
                            }
                            VoiceEvent::Transcript(text) => {
                                if !r.ai_busy && !text.trim().is_empty() {
                                    voice_prompt = Some(text);
                                }
                            }
                            VoiceEvent::Error(err) => {
                                r.speech = Some((err, now + Duration::from_secs(4)));
                            }
                        }
                    }

                    // Smooth audio energy decay calibrated for 30 fps
                    r.bass *= 0.893;
                    r.energy *= 0.912;

                    // Global cursor-tracking eyes via Hyprland Unix socket read (~10 Hz)
                    if r.tick_count.is_multiple_of(3)
                        && let Some(ref sock) = r.hypr_socket
                        && let Some((cx, cy)) = query_hypr_cursor(sock)
                    {
                        let (prev_x, prev_y) = last_cursor.get();
                        if !prev_x.is_finite() || (cx - prev_x).abs() + (cy - prev_y).abs() > 1.5 {
                            last_cursor.set((cx, cy));
                            cursor_active_ticks.set(18);
                        }
                        let (ox, oy, draw_w, draw_h) =
                            character_draw_box(PET_W as f64, PET_H as f64, &r.assets.rig);
                        let eye_x = r.state.x as f64 + ox + r.assets.rig.look_anchor_x * draw_w;
                        let eye_y = r.state.y as f64 + oy + r.assets.rig.look_anchor_y * draw_h;
                        let dx = cx - eye_x;
                        let dy = cy - eye_y;
                        let dist = dx.hypot(dy).max(1.0);
                        let norm = (dist / 260.0).min(1.0);
                        let target_x = (dx / dist) * norm;
                        let target_y = (dy / dist) * norm;
                        r.look_x += (target_x - r.look_x) * 0.32;
                        r.look_y += (target_y - r.look_y) * 0.32;
                    }

                    let rem_cursor = cursor_active_ticks.get();
                    if rem_cursor > 0 {
                        cursor_active_ticks.set(rem_cursor - 1);
                    }

                    // Check for completed background Groq AI reply
                    if let Some(rx) = r.ai_rx.take() {
                        match rx.try_recv() {
                            Ok((user_msg, result, cfg)) => {
                                r.ai_busy = false;
                                r.ai_busy_flag.store(false, Ordering::Relaxed);
                                let now = Instant::now();
                                r.last_interaction = now;
                                match result {
                                    Ok(reply) => {
                                        r.chat_history.push("user", user_msg);
                                        r.chat_history.push("assistant", reply.text.clone());
                                        r.ai_mood =
                                            Some((reply.mood, now + Duration::from_secs(8)));
                                        r.speech = Some((
                                            reply.text.clone(),
                                            now + Duration::from_secs(8),
                                        ));

                                        // Execute all desktop commands requested by the agent
                                        for cmd in &reply.commands {
                                            execute_command(cmd);
                                        }

                                        // Speak via Kokoro TTS in background thread
                                        let speaking_flag = r.ai_speaking.clone();
                                        speaking_flag.store(true, Ordering::Relaxed);
                                        std::thread::spawn(move || {
                                            let _ = speak_kokoro(&cfg, &reply.text);
                                            speaking_flag.store(false, Ordering::Relaxed);
                                        });
                                    }
                                    Err(err) => {
                                        r.ai_mood =
                                            Some((PetMood::Curious, now + Duration::from_secs(5)));
                                        r.speech = Some((err, now + Duration::from_secs(6)));
                                    }
                                }
                            }
                            Err(mpsc::TryRecvError::Empty) => {
                                r.ai_rx = Some(rx);
                            }
                            Err(mpsc::TryRecvError::Disconnected) => {
                                r.ai_busy = false;
                                r.ai_busy_flag.store(false, Ordering::Relaxed);
                            }
                        }
                    }

                    // Smoothly damp mood/beat transitions so state switches never snap
                    let t = r.epoch.elapsed().as_secs_f64();
                    let active_mood = r.ai_mood.map(|(m, _)| m).or(r.preview_mood);
                    let speaking = r.ai_speaking.load(Ordering::Relaxed);
                    let vibing = r.energy > 0.06
                        || r.music_playing
                        || speaking
                        || active_mood == Some(PetMood::Vibing);
                    let breath = (t * 1.65).sin();
                    let target_bob = if active_mood == Some(PetMood::Angry) {
                        (t * 18.0).sin() * 1.4
                    } else if vibing {
                        r.bass * 7.5 + (t * 7.8).sin().abs() * (1.8 + r.energy * 3.4)
                    } else if r.happy_until.is_some() || active_mood == Some(PetMood::Happy) {
                        (t * 8.4).sin().abs() * 4.0
                    } else {
                        breath * 1.35
                    };
                    let target_sway = if active_mood == Some(PetMood::Angry) {
                        (t * 22.0).sin() * 1.2
                    } else if vibing {
                        (t * 3.9).sin() * (2.2 + r.bass * 3.6)
                    } else {
                        (t * 1.1).sin() * 0.65
                    };
                    let target_tilt = if active_mood == Some(PetMood::Angry) {
                        -0.032 + (t * 16.0).sin() * 0.012
                    } else if vibing {
                        (t * 3.9).sin() * (0.042 + r.bass * 0.065) + r.look_x * 0.018
                    } else if active_mood == Some(PetMood::Curious) {
                        0.055 + r.look_x * 0.022
                    } else if active_mood == Some(PetMood::Sleepy) {
                        -0.028 + (t * 0.9).sin() * 0.014
                    } else {
                        (t * 1.25).sin() * 0.014 + r.look_x * 0.026
                    };
                    r.smooth_bob += (target_bob - r.smooth_bob) * 0.36;
                    r.smooth_sway += (target_sway - r.smooth_sway) * 0.33;
                    r.smooth_tilt += (target_tilt - r.smooth_tilt) * 0.30;

                    let high_rate = vibing
                        || active_mood.is_some()
                        || r.happy_until.is_some()
                        || r.speech.is_some()
                        || r.voice_phase == VoicePhase::Listening
                        || cursor_active_ticks.get() > 0;
                    if high_rate || r.tick_count.is_multiple_of(3) {
                        r.canvas.queue_draw();
                    }
                    true
                } else {
                    false
                }
            };
            if let Some(prompt) = voice_prompt {
                send_ai_prompt(rt.clone(), prompt);
            }
            if !enabled {
                running.set(false);
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }
}

fn set_chat_open(rt: &Rc<RefCell<Runtime>>, open: bool) {
    let mut r = rt.borrow_mut();
    r.chat_open = open;
    r.last_interaction = Instant::now();
    r.chat_entry.set_visible(open);
    #[cfg(feature = "layer-shell")]
    {
        use gtk4_layer_shell::{KeyboardMode, LayerShell};
        r.window.set_keyboard_mode(if open {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        });
    }
    if open {
        r.chat_entry.grab_focus();
    }
}

fn handle_slash_command(rt: &Rc<RefCell<Runtime>>, input: &str) -> bool {
    let mut parts = input.splitn(2, ' ');
    let cmd = parts.next().unwrap_or("").to_ascii_lowercase();
    let arg = parts.next().unwrap_or("").trim();
    let now = Instant::now();

    let mut r = rt.borrow_mut();
    r.last_interaction = now;

    match cmd.as_str() {
        "/clear" | "/reset" => {
            r.chat_history.clear();
            r.speech = Some(("Memory cleared~".into(), now + Duration::from_secs(3)));
        }
        "/help" => {
            r.speech = Some((
                "/listen /voice /open /play /search /ws /vol /shot /mood /clear".into(),
                now + Duration::from_secs(6),
            ));
        }
        "/listen" => {
            r.voice.trigger_listen();
            r.ai_mood = Some((PetMood::Curious, now + Duration::from_secs(10)));
            r.speech = Some(("Listening...".into(), now + Duration::from_secs(10)));
        }
        "/voice" => {
            let next = if arg.eq_ignore_ascii_case("on") {
                true
            } else if arg.eq_ignore_ascii_case("off") {
                false
            } else {
                !r.voice.is_enabled()
            };
            r.voice.set_enabled(next);
            let msg = if next {
                "Wake word on, say \"Hey Mira\"~"
            } else {
                "Voice listening paused~"
            };
            r.speech = Some((msg.into(), now + Duration::from_secs(4)));
        }
        "/mood" => {
            if arg.is_empty() || arg.eq_ignore_ascii_case("auto") {
                r.preview_mood = None;
                r.ai_mood = None;
                r.speech = Some(("Back to auto~".into(), now + Duration::from_secs(3)));
            } else if let Some(m) = PetMood::from_name(arg) {
                r.preview_mood = Some(m);
                r.ai_mood = None;
                r.speech = Some((m.preview_line().into(), now + Duration::from_secs(4)));
            } else {
                r.speech = Some((
                    "Moods: happy, curious, shy, surprised, angry, sleepy, vibing, auto".into(),
                    now + Duration::from_secs(5),
                ));
            }
        }
        "/open" if !arg.is_empty() => {
            execute_command(&CompanionCommand::OpenApp(arg.to_string()));
            r.ai_mood = Some((PetMood::Happy, now + Duration::from_secs(3)));
            r.speech = Some((format!("Opening {arg}~"), now + Duration::from_secs(3)));
        }
        "/play" if !arg.is_empty() => {
            execute_command(&CompanionCommand::PlayQuery(arg.to_string()));
            r.ai_mood = Some((PetMood::Vibing, now + Duration::from_secs(4)));
            r.speech = Some((format!("Playing {arg}~"), now + Duration::from_secs(3)));
        }
        "/search" if !arg.is_empty() => {
            execute_command(&CompanionCommand::WebSearch(arg.to_string()));
            r.ai_mood = Some((PetMood::Curious, now + Duration::from_secs(3)));
            r.speech = Some((format!("Searching {arg}~"), now + Duration::from_secs(3)));
        }
        "/ws" if !arg.is_empty() => {
            execute_command(&CompanionCommand::SwitchWorkspace(arg.to_ascii_lowercase()));
            r.speech = Some((format!("Workspace {arg}~"), now + Duration::from_secs(2)));
        }
        "/vol" if !arg.is_empty() => {
            execute_command(&CompanionCommand::Volume(arg.to_ascii_lowercase()));
            r.speech = Some((format!("Volume {arg}~"), now + Duration::from_secs(2)));
        }
        "/shot" => {
            let mode = if arg.eq_ignore_ascii_case("region") {
                "region"
            } else {
                "full"
            };
            execute_command(&CompanionCommand::Screenshot(mode.into()));
            r.speech = Some(("Snapping screenshot~".into(), now + Duration::from_secs(2)));
        }
        _ => return false,
    }
    r.canvas.queue_draw();
    true
}

fn send_ai_prompt(rt: Rc<RefCell<Runtime>>, user_message: String) {
    let (tx, rx) = mpsc::channel();
    let history = {
        let mut r = rt.borrow_mut();
        if r.ai_busy {
            return;
        }
        r.ai_busy = true;
        r.ai_busy_flag.store(true, Ordering::Relaxed);
        r.ai_rx = Some(rx);
        r.last_interaction = Instant::now();
        r.ai_mood = Some((PetMood::Curious, Instant::now() + Duration::from_secs(12)));
        r.speech = Some((
            "Thinking...".into(),
            Instant::now() + Duration::from_secs(15),
        ));
        r.canvas.queue_draw();
        r.chat_history.turns.clone()
    };

    let cfg = CompanionAiConfig::load_or_create();
    std::thread::spawn(move || {
        let result = query_groq(&cfg, &history, &user_message);
        let _ = tx.send((user_message, result, cfg));
    });
}

fn install_chat_css() {
    if let Some(display) = gtk::gdk::Display::default() {
        let provider = gtk::CssProvider::new();
        provider.load_from_data(CHAT_BAR_CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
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
