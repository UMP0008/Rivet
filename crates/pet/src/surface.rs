use crate::model::{PetAnchor, PetMood, PetState};
use crate::render::draw_pet;
use gtk::glib;
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

const PET_W: i32 = 160;
const PET_H: i32 = 124;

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
    charging: bool,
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
            .title("Rivet Pet")
            .decorated(false)
            .resizable(false)
            .default_width(PET_W)
            .default_height(PET_H)
            .build();
        window.add_css_class("rivet-transparent");

        #[cfg(feature = "layer-shell")]
        {
            use gtk4_layer_shell::{KeyboardMode, Layer, LayerShell};
            window.init_layer_shell();
            window.set_namespace(Some("rivet-pet"));
            window.set_layer(Layer::Top);
            window.set_exclusive_zone(-1);
            window.set_keyboard_mode(KeyboardMode::None);
            apply_anchor(&window, state.anchor);
        }

        let canvas = gtk::DrawingArea::new();
        canvas.set_content_width(PET_W);
        canvas.set_content_height(PET_H);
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
            charging: false,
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
                } else if r.music_playing {
                    PetMood::Vibing
                } else if r.charging {
                    PetMood::Charging
                } else if r.last_interaction.elapsed().as_secs() > 45 {
                    PetMood::Sleepy
                } else {
                    PetMood::Idle
                };

                let speech = r.speech.as_ref().map(|(s, _)| s.as_str());
                draw_pet(
                    cr,
                    w as f64,
                    h as f64,
                    r.state.species,
                    mood,
                    t,
                    r.accent,
                    speech,
                    heart_alpha,
                );
            });
        }

        // Left-click: pet the companion (hearts + reaction bubble)
        {
            let click = gtk::GestureClick::new();
            click.set_button(1);
            let rt_c = rt.clone();
            click.connect_pressed(move |_, _, _, _| {
                let mut r = rt_c.borrow_mut();
                let now = Instant::now();
                r.last_interaction = now;
                r.happy_until = Some(now + Duration::from_millis(2200));
                let lines = match r.state.species {
                    crate::model::PetSpecies::Neko => ["Purr~", "Nya!", "Headpats!"],
                    crate::model::PetSpecies::Kitsune => ["Kon~", "Cozy!", "Ready!"],
                    crate::model::PetSpecies::Slime => ["Boing!", "Squish~", "Happy!"],
                    crate::model::PetSpecies::Ghost => ["Boo~", "Floaty!", "Hehe~"],
                };
                let pick = lines[(now.elapsed().subsec_nanos() as usize + r.epoch.elapsed().as_secs() as usize) % lines.len()];
                r.speech = Some((pick.into(), now + Duration::from_secs(3)));
                r.canvas.queue_draw();
            });
            canvas.add_controller(click);
        }

        // Right-click: cycle pet species (Neko -> Kitsune -> Slime -> Ghost)
        {
            let rclick = gtk::GestureClick::new();
            rclick.set_button(3);
            let rt_r = rt.clone();
            rclick.connect_pressed(move |_, _, _, _| {
                let mut r = rt_r.borrow_mut();
                let now = Instant::now();
                r.last_interaction = now;
                r.state.species = r.state.species.next();
                r.state.save();
                let label = format!("Switched to {}", r.state.species.label());
                r.speech = Some((label, now + Duration::from_secs(3)));
                r.canvas.queue_draw();
            });
            canvas.add_controller(rclick);
        }

        // Middle-click: toggle perch between Desktop bottom-right & Top Notch
        {
            let mclick = gtk::GestureClick::new();
            mclick.set_button(2);
            let rt_m = rt.clone();
            mclick.connect_pressed(move |_, _, _, _| {
                let mut r = rt_m.borrow_mut();
                let now = Instant::now();
                r.last_interaction = now;
                r.state.anchor = r.state.anchor.toggle();
                r.state.save();
                #[cfg(feature = "layer-shell")]
                apply_anchor(&r.window, r.state.anchor);
                let msg = match r.state.anchor {
                    PetAnchor::Notch => "Perched on Notch!",
                    PetAnchor::Desktop => "Back on Desktop!",
                };
                r.speech = Some((msg.into(), now + Duration::from_secs(3)));
                r.canvas.queue_draw();
            });
            canvas.add_controller(mclick);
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

    pub fn set_charging(&self, charging: bool) {
        self.rt.borrow_mut().charging = charging;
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
                let r = rt.borrow();
                if r.state.enabled {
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

#[cfg(feature = "layer-shell")]
fn apply_anchor(window: &gtk::ApplicationWindow, anchor: PetAnchor) {
    use gtk4_layer_shell::{Edge, LayerShell};
    match anchor {
        PetAnchor::Desktop => {
            window.set_anchor(Edge::Top, false);
            window.set_anchor(Edge::Bottom, true);
            window.set_anchor(Edge::Left, false);
            window.set_anchor(Edge::Right, true);
            window.set_margin(Edge::Bottom, 18);
            window.set_margin(Edge::Right, 26);
        }
        PetAnchor::Notch => {
            window.set_anchor(Edge::Top, true);
            window.set_anchor(Edge::Bottom, false);
            window.set_anchor(Edge::Left, false);
            window.set_anchor(Edge::Right, false);
            window.set_margin(Edge::Top, 4);
            window.set_margin(Edge::Right, 0);
        }
    }
}
