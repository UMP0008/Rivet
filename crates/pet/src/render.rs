use crate::model::{PetMood, PetSpecies};
use gtk::cairo::{Context, LineCap};
use gtk::pango;
use std::f64::consts::{FRAC_PI_2, PI, TAU};

fn rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)]
pub fn draw_pet(
    cr: &Context,
    w: f64,
    h: f64,
    species: PetSpecies,
    mood: PetMood,
    t: f64,
    accent: (u8, u8, u8),
    speech: Option<&str>,
    heart_alpha: f64,
) {
    let ar = accent.0 as f64 / 255.0;
    let ag = accent.1 as f64 / 255.0;
    let ab = accent.2 as f64 / 255.0;

    let cx = w * 0.5;
    let base_y = h - 22.0;

    let bounce = match mood {
        PetMood::Happy => (t * 9.5).sin().abs() * -10.0,
        PetMood::Vibing => (t * 6.5).sin().abs() * -6.5,
        PetMood::Sleepy => (t * 1.4).sin() * 1.2,
        _ => (t * 2.4).sin() * 2.4,
    };
    let cy = base_y - 24.0 + bounce;

    // Ground shadow
    cr.save().ok();
    let shadow_scale = (1.0 + bounce * 0.02).clamp(0.75, 1.05);
    cr.translate(cx, base_y + 2.0);
    cr.scale(1.0 * shadow_scale, 0.28 * shadow_scale);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.42);
    cr.arc(0.0, 0.0, 22.0, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    let blinking = mood != PetMood::Sleepy && ((t % 4.3) > 4.14);

    match species {
        PetSpecies::Neko => draw_neko(cr, cx, cy, t, mood, blinking, (ar, ag, ab)),
        PetSpecies::Kitsune => draw_kitsune(cr, cx, cy, t, mood, blinking, (ar, ag, ab)),
        PetSpecies::Slime => draw_slime(cr, cx, cy, t, mood, blinking, (ar, ag, ab)),
        PetSpecies::Ghost => draw_ghost(cr, cx, cy, t, mood, blinking, (ar, ag, ab)),
    }

    // Floating hearts on click-to-pet
    if heart_alpha > 0.02 {
        let lift = (1.0 - heart_alpha) * 26.0;
        draw_heart(cr, cx + 22.0, cy - 22.0 - lift, 5.5, (ar, ag, ab, heart_alpha));
        draw_heart(cr, cx - 20.0, cy - 16.0 - lift * 0.8, 4.2, (1.0, 0.42, 0.56, heart_alpha * 0.9));
    }

    // Floating Zzz when sleepy
    if mood == PetMood::Sleepy {
        let z_lift = (t * 1.4 % 1.0) * 14.0;
        let z_alpha = 1.0 - (t * 1.4 % 1.0);
        draw_bubble_text(cr, "Zzz", cx + 16.0, cy - 28.0 - z_lift, 10.5, (0.85, 0.88, 1.0, z_alpha * 0.85));
    } else if mood == PetMood::Vibing {
        let note_lift = (t * 2.2 % 1.0) * 12.0;
        draw_bubble_text(cr, "♪", cx + 22.0, cy - 26.0 - note_lift, 13.0, (ar, ag, ab, 0.95));
    }

    // Speech bubble (for pet reactions & Phase 14 Pet AI Mode!)
    if let Some(msg) = speech
        && !msg.is_empty()
    {
        let bw = (msg.len() as f64 * 6.8 + 20.0).clamp(58.0, w - 12.0);
        let bh = 24.0;
        let bx = (cx - bw * 0.5).clamp(6.0, w - bw - 6.0);
        let by = (cy - 54.0).max(4.0);
        rounded_rect(cr, bx, by, bw, bh, 11.0);
        cr.set_source_rgba(0.05, 0.05, 0.08, 0.94);
        let _ = cr.fill();
        rounded_rect(cr, bx, by, bw, bh, 11.0);
        cr.set_source_rgba(ar, ag, ab, 0.65);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        draw_bubble_text(cr, msg, bx + 10.0, by + 5.0, 11.0, (0.97, 0.97, 1.0, 0.96));
    }
}

fn draw_neko(
    cr: &Context,
    cx: f64,
    cy: f64,
    t: f64,
    mood: PetMood,
    blinking: bool,
    accent: (f64, f64, f64),
) {
    // Animated wagging tail
    let wag = (t * 3.8).sin() * 7.0;
    cr.save().ok();
    cr.set_source_rgba(0.07, 0.07, 0.10, 0.98);
    cr.set_line_width(5.5);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx + 15.0, cy + 12.0);
    cr.curve_to(cx + 28.0, cy + 10.0, cx + 30.0 + wag, cy - 6.0, cx + 22.0 + wag, cy - 14.0);
    let _ = cr.stroke();
    cr.restore().ok();

    // Ears
    for side in [-1.0, 1.0] {
        cr.move_to(cx + side * 6.0, cy - 16.0);
        cr.line_to(cx + side * 17.0, cy - 30.0);
        cr.line_to(cx + side * 20.0, cy - 10.0);
        cr.close_path();
        cr.set_source_rgba(0.07, 0.07, 0.10, 0.98);
        let _ = cr.fill();

        // Inner ear accent
        cr.move_to(cx + side * 9.0, cy - 16.0);
        cr.line_to(cx + side * 15.5, cy - 25.0);
        cr.line_to(cx + side * 17.0, cy - 12.5);
        cr.close_path();
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.72);
        let _ = cr.fill();
    }

    // Body/Head AMOLED pill
    rounded_rect(cr, cx - 21.0, cy - 19.0, 42.0, 38.0, 19.0);
    cr.set_source_rgba(0.06, 0.06, 0.09, 0.98);
    let _ = cr.fill();
    rounded_rect(cr, cx - 21.0, cy - 19.0, 42.0, 38.0, 19.0);
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14);
    cr.set_line_width(1.1);
    let _ = cr.stroke();

    // Accent collar
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.90);
    cr.set_line_width(2.6);
    cr.set_line_cap(LineCap::Round);
    cr.move_to(cx - 12.0, cy + 14.0);
    cr.line_to(cx + 12.0, cy + 14.0);
    let _ = cr.stroke();

    draw_cute_face(cr, cx, cy - 2.0, mood, blinking, accent);
}

fn draw_kitsune(
    cr: &Context,
    cx: f64,
    cy: f64,
    t: f64,
    mood: PetMood,
    blinking: bool,
    accent: (f64, f64, f64),
) {
    // Fluffy accent-tipped tail
    let sway = (t * 3.0).sin() * 5.0;
    cr.save().ok();
    cr.set_source_rgba(0.95, 0.93, 0.96, 0.95);
    cr.arc(cx + 22.0 + sway * 0.5, cy + 4.0, 12.0, 0.0, TAU);
    let _ = cr.fill();
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.92);
    cr.arc(cx + 26.0 + sway, cy - 2.0, 6.5, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    // Tall fox ears
    for side in [-1.0, 1.0] {
        cr.move_to(cx + side * 5.0, cy - 16.0);
        cr.line_to(cx + side * 19.0, cy - 35.0);
        cr.line_to(cx + side * 21.0, cy - 10.0);
        cr.close_path();
        cr.set_source_rgba(0.95, 0.94, 0.97, 0.98);
        let _ = cr.fill();

        cr.move_to(cx + side * 9.0, cy - 16.0);
        cr.line_to(cx + side * 16.5, cy - 28.0);
        cr.line_to(cx + side * 18.0, cy - 12.0);
        cr.close_path();
        cr.set_source_rgba(accent.0, accent.1, accent.2, 0.85);
        let _ = cr.fill();
    }

    rounded_rect(cr, cx - 21.0, cy - 18.0, 42.0, 36.0, 18.0);
    cr.set_source_rgba(0.96, 0.95, 0.98, 0.98);
    let _ = cr.fill();
    draw_cute_face(cr, cx, cy - 1.0, mood, blinking, (0.08, 0.08, 0.12));
}

fn draw_slime(
    cr: &Context,
    cx: f64,
    cy: f64,
    t: f64,
    mood: PetMood,
    blinking: bool,
    accent: (f64, f64, f64),
) {
    let squish = 1.0 + (t * 4.2).sin() * 0.06;
    cr.save().ok();
    cr.translate(cx, cy + 6.0);
    cr.scale(squish, 2.0 - squish);
    rounded_rect(cr, -23.0, -22.0, 46.0, 34.0, 18.0);
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.88);
    let _ = cr.fill();
    // Gloss highlight
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
    cr.arc(-9.0, -11.0, 5.0, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    draw_cute_face(cr, cx, cy + 2.0, mood, blinking, (0.04, 0.04, 0.07));
}

fn draw_ghost(
    cr: &Context,
    cx: f64,
    cy: f64,
    t: f64,
    mood: PetMood,
    blinking: bool,
    accent: (f64, f64, f64),
) {
    let drift = (t * 2.8).sin() * 3.0;
    let gy = cy + drift;
    rounded_rect(cr, cx - 20.0, gy - 22.0, 40.0, 40.0, 19.0);
    cr.set_source_rgba(0.95, 0.96, 1.0, 0.92);
    let _ = cr.fill();
    // Subtle accent aura ring
    rounded_rect(cr, cx - 20.0, gy - 22.0, 40.0, 40.0, 19.0);
    cr.set_source_rgba(accent.0, accent.1, accent.2, 0.55);
    cr.set_line_width(1.5);
    let _ = cr.stroke();
    draw_cute_face(cr, cx, gy - 3.0, mood, blinking, (0.06, 0.06, 0.10));
}

fn draw_cute_face(
    cr: &Context,
    cx: f64,
    cy: f64,
    mood: PetMood,
    blinking: bool,
    eye_color: (f64, f64, f64),
) {
    cr.set_source_rgba(eye_color.0, eye_color.1, eye_color.2, 0.96);
    cr.set_line_width(2.0);
    cr.set_line_cap(LineCap::Round);

    for side in [-1.0, 1.0] {
        let ex = cx + side * 8.0;
        if mood == PetMood::Happy {
            // Happy ^ ^ eyes
            cr.move_to(ex - 3.5, cy + 1.0);
            cr.line_to(ex, cy - 2.5);
            cr.line_to(ex + 3.5, cy + 1.0);
            let _ = cr.stroke();
        } else if mood == PetMood::Sleepy || blinking {
            cr.move_to(ex - 3.5, cy);
            cr.line_to(ex + 3.5, cy);
            let _ = cr.stroke();
        } else {
            cr.arc(ex, cy, 3.0, 0.0, TAU);
            let _ = cr.fill();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.85);
            cr.arc(ex - 1.0, cy - 1.0, 1.0, 0.0, TAU);
            let _ = cr.fill();
            cr.set_source_rgba(eye_color.0, eye_color.1, eye_color.2, 0.96);
        }
    }

    // Tiny smile
    cr.new_sub_path();
    cr.arc(cx, cy + 4.5, 3.0, 0.15 * PI, 0.85 * PI);
    let _ = cr.stroke();
}

fn draw_heart(cr: &Context, cx: f64, cy: f64, size: f64, rgba: (f64, f64, f64, f64)) {
    cr.save().ok();
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.arc(cx - size * 0.45, cy - size * 0.2, size * 0.55, 0.0, TAU);
    cr.arc(cx + size * 0.45, cy - size * 0.2, size * 0.55, 0.0, TAU);
    let _ = cr.fill();
    cr.move_to(cx - size * 0.95, cy);
    cr.line_to(cx, cy + size * 1.1);
    cr.line_to(cx + size * 0.95, cy);
    cr.close_path();
    let _ = cr.fill();
    cr.restore().ok();
}

fn draw_bubble_text(
    cr: &Context,
    text: &str,
    x: f64,
    y: f64,
    size_px: f64,
    rgba: (f64, f64, f64, f64),
) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = pango::FontDescription::from_string("Inter SemiBold");
    desc.set_absolute_size(size_px * pango::SCALE as f64);
    layout.set_font_description(Some(&desc));
    layout.set_text(text);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}
