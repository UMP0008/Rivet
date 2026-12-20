use crate::model::{PetCharacter, PetMood};
use gtk::cairo::{Context, LineCap, LineJoin};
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
    character: PetCharacter,
    mood: PetMood,
    t: f64,
    bass: f64,
    energy: f64,
    look_x: f64,
    look_y: f64,
    accent: (u8, u8, u8),
    speech: Option<&str>,
    heart_alpha: f64,
) {
    let ar = accent.0 as f64 / 255.0;
    let ag = accent.1 as f64 / 255.0;
    let ab = accent.2 as f64 / 255.0;

    let cx = w * 0.5;
    let base_y = h - 18.0;

    // Sound-reactive head bob + sway + happy hop
    let vibing = energy > 0.06 || mood == PetMood::Vibing;
    let beat_bob = if vibing {
        bass * 11.5 + (t * 8.2).sin().abs() * (2.5 + energy * 4.5)
    } else if mood == PetMood::Happy {
        (t * 9.5).sin().abs() * 7.0
    } else {
        (t * 2.1).sin() * 1.6
    };
    let head_tilt = if vibing {
        (t * 4.1).sin() * (0.06 + bass * 0.12)
    } else {
        (t * 1.4).sin() * 0.025 + look_x * 0.04
    };
    let body_sway = if vibing {
        (t * 4.1).sin() * (2.5 + bass * 4.5)
    } else {
        0.0
    };

    // Soft ground shadow
    cr.save().ok();
    cr.translate(cx + body_sway * 0.4, base_y + 2.0);
    cr.scale(1.0, 0.24);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.36);
    cr.arc(0.0, 0.0, 32.0, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    let blinking = mood != PetMood::Sleepy && ((t % 4.4) > 4.24);

    // 1. Torso / Chibi Shoulders (sways subtly with beat)
    let torso_x = cx + body_sway;
    let torso_y = base_y - 24.0 + beat_bob * 0.22;
    draw_chibi_body(cr, torso_x, torso_y, character, t, vibing);

    // 2. Chibi Head (bobs & tilts with bass!)
    let head_cx = cx + body_sway * 0.7;
    let head_cy = base_y - 76.0 + beat_bob;
    cr.save().ok();
    cr.translate(head_cx, head_cy);
    cr.rotate(head_tilt);

    // Back hair layer (flows slightly with beat)
    draw_back_hair(cr, character, t, bass, vibing);

    // Neck
    cr.set_source_rgb(0.97, 0.84, 0.77);
    rounded_rect(cr, -6.5, 24.0, 13.0, 14.0, 5.0);
    let _ = cr.fill();

    // Cute rounded anime face
    cr.set_source_rgb(0.99, 0.88, 0.82);
    cr.save().ok();
    cr.scale(1.0, 0.96);
    cr.arc(0.0, 2.0, 34.0, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    // Subtle face contour
    cr.set_source_rgba(0.32, 0.18, 0.16, 0.24);
    cr.set_line_width(1.2);
    cr.save().ok();
    cr.scale(1.0, 0.96);
    cr.arc(0.0, 2.0, 34.0, 0.0, TAU);
    let _ = cr.stroke();
    cr.restore().ok();

    // Soft anime cheek blush
    let blush_alpha = if mood == PetMood::Happy || vibing {
        0.38
    } else {
        0.24
    };
    cr.set_source_rgba(1.0, 0.48, 0.56, blush_alpha);
    for side in [-1.0, 1.0] {
        cr.save().ok();
        cr.translate(side * 19.0, 11.0);
        cr.scale(1.35, 0.75);
        cr.arc(0.0, 0.0, 5.5, 0.0, TAU);
        let _ = cr.fill();
        cr.restore().ok();
    }

    // Expressive cursor-tracking anime eyes!
    draw_anime_eyes(cr, character, mood, blinking, look_x, look_y);

    // Cute anime mouth (reacts to music beat & happy state!)
    draw_anime_mouth(cr, mood, vibing, bass);

    // Front bangs, side hair strands & accessories (Robin's sunglasses / Nami's wavy bangs)
    draw_front_hair_and_accessories(cr, character, t, bass, vibing);

    cr.restore().ok();

    // 3. Floating music notes when vibing to sound!
    if vibing {
        let lift1 = (t * 2.4 % 1.0) * 26.0;
        let a1 = (1.0 - (t * 2.4 % 1.0)) * (0.55 + energy * 0.45).min(1.0);
        draw_text(cr, "♪", head_cx + 40.0, head_cy - 18.0 - lift1, 15.0, (ar, ag, ab, a1));

        let lift2 = ((t * 2.4 + 0.5) % 1.0) * 24.0;
        let a2 = (1.0 - ((t * 2.4 + 0.5) % 1.0)) * (0.50 + bass * 0.50).min(1.0);
        draw_text(
            cr,
            "♫",
            head_cx - 52.0,
            head_cy - 12.0 - lift2,
            13.5,
            (1.0, 0.82, 0.45, a2),
        );
    }

    // 4. Floating hearts on headpat click
    if heart_alpha > 0.02 {
        let lift = (1.0 - heart_alpha) * 28.0;
        draw_heart(cr, head_cx + 32.0, head_cy - 34.0 - lift, 6.0, (1.0, 0.38, 0.54, heart_alpha));
        draw_heart(cr, head_cx - 30.0, head_cy - 26.0 - lift * 0.8, 4.5, (ar, ag, ab, heart_alpha * 0.9));
    }

    // 5. Speech bubble
    if let Some(msg) = speech
        && !msg.is_empty()
    {
        let bw = (msg.len() as f64 * 6.5 + 20.0).clamp(64.0, w - 10.0);
        let bh = 24.0;
        let bx = (head_cx - bw * 0.5).clamp(5.0, w - bw - 5.0);
        let by = (head_cy - 68.0).max(4.0);
        rounded_rect(cr, bx, by, bw, bh, 11.0);
        cr.set_source_rgba(0.05, 0.05, 0.08, 0.92);
        let _ = cr.fill();
        rounded_rect(cr, bx, by, bw, bh, 11.0);
        cr.set_source_rgba(ar, ag, ab, 0.65);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        draw_text(cr, msg, bx + 10.0, by + 4.5, 11.0, (0.97, 0.97, 1.0, 0.96));
    }
}

fn draw_chibi_body(cr: &Context, cx: f64, cy: f64, character: PetCharacter, t: f64, vibing: bool) {
    let arm_wave = if vibing { (t * 8.2).sin() * 5.0 } else { (t * 2.0).sin() * 1.2 };

    match character {
        PetCharacter::Robin => {
            // Elegant deep-violet dress/coat with gold trim
            rounded_rect(cr, cx - 22.0, cy - 22.0, 44.0, 42.0, 16.0);
            cr.set_source_rgb(0.24, 0.13, 0.36);
            let _ = cr.fill();

            // Gold collar V-trim
            cr.set_source_rgb(0.95, 0.78, 0.36);
            cr.set_line_width(2.0);
            cr.move_to(cx - 10.0, cy - 21.0);
            cr.line_to(cx, cy - 8.0);
            cr.line_to(cx + 10.0, cy - 21.0);
            let _ = cr.stroke();

            // Cute chibi arms
            for side in [-1.0, 1.0] {
                cr.set_source_rgb(0.99, 0.88, 0.82);
                cr.arc(cx + side * 23.0, cy - 2.0 + side * arm_wave, 6.2, 0.0, TAU);
                let _ = cr.fill();
            }
        }
        PetCharacter::Nami => {
            // Iconic blue & white striped top + denim skirt hint
            rounded_rect(cr, cx - 21.0, cy - 22.0, 42.0, 40.0, 15.0);
            cr.set_source_rgb(0.96, 0.97, 1.0);
            let _ = cr.fill();

            // Blue stripes
            cr.save().ok();
            rounded_rect(cr, cx - 21.0, cy - 22.0, 42.0, 40.0, 15.0);
            cr.clip();
            cr.set_source_rgb(0.16, 0.56, 0.92);
            for sy in [-14.0, -4.0, 6.0] {
                cr.rectangle(cx - 24.0, cy + sy, 48.0, 4.5);
                let _ = cr.fill();
            }
            cr.restore().ok();

            // Cute arms + gold Log Pose bracelet on left wrist
            for side in [-1.0, 1.0] {
                cr.set_source_rgb(0.99, 0.88, 0.82);
                cr.arc(cx + side * 22.5, cy - 2.0 + side * arm_wave, 6.2, 0.0, TAU);
                let _ = cr.fill();
            }
            cr.set_source_rgb(0.98, 0.80, 0.28);
            cr.set_line_width(2.2);
            cr.arc(cx - 22.5, cy - 2.0 - arm_wave, 5.2, 0.0, TAU);
            let _ = cr.stroke();
        }
    }
}

fn draw_back_hair(cr: &Context, character: PetCharacter, t: f64, bass: f64, vibing: bool) {
    let sway = if vibing {
        (t * 4.1).sin() * (3.5 + bass * 5.0)
    } else {
        (t * 1.8).sin() * 1.5
    };
    match character {
        PetCharacter::Robin => {
            // Long sleek raven-black flowing hair behind shoulders
            cr.set_source_rgb(0.08, 0.08, 0.14);
            rounded_rect(cr, -42.0 + sway * 0.3, -38.0, 84.0, 92.0, 32.0);
            let _ = cr.fill();
            // Subtle cool-indigo hair sheen
            cr.set_source_rgba(0.42, 0.36, 0.78, 0.20);
            cr.arc(-14.0, -24.0, 18.0, PI * 1.1, PI * 1.85);
            let _ = cr.fill();
        }
        PetCharacter::Nami => {
            // Vibrant wavy tangerine-orange long hair
            cr.set_source_rgb(0.92, 0.45, 0.14);
            rounded_rect(cr, -43.0 + sway * 0.35, -39.0, 86.0, 88.0, 36.0);
            let _ = cr.fill();
            // Wavy side curls
            for side in [-1.0, 1.0] {
                cr.arc(side * 34.0 + sway * 0.4, 24.0, 14.0, 0.0, TAU);
                let _ = cr.fill();
                cr.arc(side * 30.0 + sway * 0.5, 42.0, 11.5, 0.0, TAU);
                let _ = cr.fill();
            }
        }
    }
}

fn draw_anime_eyes(
    cr: &Context,
    character: PetCharacter,
    mood: PetMood,
    blinking: bool,
    look_x: f64,
    look_y: f64,
) {
    let (iris_r, iris_g, iris_b) = match character {
        PetCharacter::Robin => (0.20, 0.46, 0.88), // Ocean-indigo
        PetCharacter::Nami => (0.76, 0.42, 0.14),  // Warm hazel-amber
    };

    // Smooth cursor offset clamped inside the sclera
    let ox = look_x.clamp(-1.0, 1.0) * 3.4;
    let oy = look_y.clamp(-1.0, 1.0) * 2.4;

    for side in [-1.0, 1.0] {
        let ex = side * 13.5;
        let ey = 2.5;

        if mood == PetMood::Happy {
            // Joyful ^ ^ curved anime eyes
            cr.set_source_rgb(0.14, 0.10, 0.14);
            cr.set_line_width(2.6);
            cr.set_line_cap(LineCap::Round);
            cr.new_sub_path();
            cr.arc(ex, ey + 3.0, 6.5, PI * 1.12, PI * 1.88);
            let _ = cr.stroke();
            continue;
        }

        if blinking || mood == PetMood::Sleepy {
            cr.set_source_rgb(0.14, 0.10, 0.14);
            cr.set_line_width(2.4);
            cr.set_line_cap(LineCap::Round);
            cr.move_to(ex - 6.5, ey + 1.0);
            cr.curve_to(ex - 2.0, ey + 3.2, ex + 2.0, ey + 3.2, ex + 6.5, ey + 1.0);
            let _ = cr.stroke();
            continue;
        }

        // White sclera
        cr.save().ok();
        cr.translate(ex, ey);
        cr.scale(1.0, 1.12);
        cr.set_source_rgb(0.99, 0.99, 1.0);
        cr.arc(0.0, 0.0, 7.6, 0.0, TAU);
        let _ = cr.fill();

        // Clip iris & pupil inside sclera so cursor-tracking never leaks out!
        cr.arc(0.0, 0.0, 7.4, 0.0, TAU);
        cr.clip();

        // Colored iris following cursor
        cr.set_source_rgb(iris_r, iris_g, iris_b);
        cr.arc(ox, oy, 5.4, 0.0, TAU);
        let _ = cr.fill();

        // Deep pupil
        cr.set_source_rgb(0.07, 0.06, 0.10);
        cr.arc(ox * 1.1, oy * 1.1, 2.9, 0.0, TAU);
        let _ = cr.fill();

        // Bright lower iris glow
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.25);
        cr.arc(ox, oy + 2.5, 2.2, 0.0, TAU);
        let _ = cr.fill();

        // Twin anime specular catchlights!
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.arc(ox - 2.1, oy - 2.2, 1.85, 0.0, TAU);
        let _ = cr.fill();
        cr.arc(ox + 1.8, oy + 1.6, 0.95, 0.0, TAU);
        let _ = cr.fill();
        cr.restore().ok();

        // Crisp upper eyelash arc
        cr.set_source_rgb(0.11, 0.08, 0.12);
        cr.set_line_width(2.6);
        cr.set_line_cap(LineCap::Round);
        cr.new_sub_path();
        cr.arc(ex, ey + 0.5, 8.2, PI * 1.08, PI * 1.92);
        let _ = cr.stroke();
    }
}

fn draw_anime_mouth(cr: &Context, mood: PetMood, vibing: bool, bass: f64) {
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    if mood == PetMood::Happy || (vibing && bass > 0.22) {
        // Cheerful open singing/vibing smile
        cr.set_source_rgb(0.92, 0.36, 0.44);
        cr.new_sub_path();
        cr.arc(0.0, 15.0, 4.6, 0.05 * PI, 0.95 * PI);
        cr.close_path();
        let _ = cr.fill();
        cr.set_source_rgb(0.30, 0.14, 0.16);
        cr.set_line_width(1.3);
        cr.new_sub_path();
        cr.arc(0.0, 15.0, 4.6, 0.05 * PI, 0.95 * PI);
        let _ = cr.stroke();
    } else {
        // Gentle cute anime smile
        cr.set_source_rgb(0.32, 0.16, 0.18);
        cr.set_line_width(1.6);
        cr.new_sub_path();
        cr.arc(0.0, 14.5, 4.0, 0.18 * PI, 0.82 * PI);
        let _ = cr.stroke();
    }
}

fn draw_front_hair_and_accessories(
    cr: &Context,
    character: PetCharacter,
    t: f64,
    bass: f64,
    vibing: bool,
) {
    let strand_sway = if vibing { (t * 8.2).sin() * (1.2 + bass * 2.4) } else { 0.0 };
    match character {
        PetCharacter::Robin => {
            // Sleek raven-black parted bangs + side locks
            cr.set_source_rgb(0.09, 0.09, 0.16);
            cr.move_to(-35.0, -6.0);
            cr.curve_to(-32.0, -38.0, 32.0, -38.0, 35.0, -6.0);
            cr.curve_to(26.0, -14.0, 14.0, -12.0, 6.0, -6.0);
            cr.line_to(2.0, -18.0);
            cr.line_to(-4.0, -7.0);
            cr.curve_to(-14.0, -13.0, -26.0, -14.0, -35.0, -6.0);
            cr.close_path();
            let _ = cr.fill();

            // Framing cheek locks
            for side in [-1.0, 1.0] {
                cr.move_to(side * 28.0, -14.0);
                cr.curve_to(
                    side * 36.0,
                    6.0,
                    side * 35.0 + strand_sway,
                    24.0,
                    side * 26.0 + strand_sway,
                    38.0,
                );
                cr.curve_to(side * 24.0, 20.0, side * 26.0, 4.0, side * 24.0, -12.0);
                cr.close_path();
                let _ = cr.fill();
            }

            // Robin's signature purple/rose sunglasses resting on top of her head!
            for side in [-1.0, 1.0] {
                rounded_rect(cr, side * 14.0 - 9.5, -34.0, 19.0, 11.0, 5.0);
                cr.set_source_rgba(0.62, 0.28, 0.78, 0.92);
                let _ = cr.fill();
                rounded_rect(cr, side * 14.0 - 9.5, -34.0, 19.0, 11.0, 5.0);
                cr.set_source_rgb(0.96, 0.84, 0.48);
                cr.set_line_width(1.6);
                let _ = cr.stroke();
            }
            cr.set_source_rgb(0.96, 0.84, 0.48);
            cr.set_line_width(1.8);
            cr.move_to(-4.5, -28.5);
            cr.line_to(4.5, -28.5);
            let _ = cr.stroke();
        }
        PetCharacter::Nami => {
            // Vibrant tangerine-orange swept bangs + warm golden highlight
            cr.set_source_rgb(0.95, 0.49, 0.16);
            cr.move_to(-35.0, -4.0);
            cr.curve_to(-32.0, -39.0, 32.0, -39.0, 35.0, -4.0);
            cr.curve_to(25.0, -16.0, 10.0, -10.0, -2.0, -4.0);
            cr.curve_to(-12.0, -12.0, -24.0, -14.0, -35.0, -4.0);
            cr.close_path();
            let _ = cr.fill();

            // Golden anime hair highlight halo
            cr.set_source_rgba(1.0, 0.86, 0.56, 0.42);
            cr.set_line_width(3.0);
            cr.set_line_cap(LineCap::Round);
            cr.new_sub_path();
            cr.arc(0.0, -8.0, 22.0, PI * 1.22, PI * 1.78);
            let _ = cr.stroke();

            // Bouncy side framing strands
            cr.set_source_rgb(0.95, 0.49, 0.16);
            for side in [-1.0, 1.0] {
                cr.move_to(side * 28.0, -12.0);
                cr.curve_to(
                    side * 37.0,
                    6.0,
                    side * 35.0 + strand_sway,
                    22.0,
                    side * 27.0 + strand_sway,
                    34.0,
                );
                cr.curve_to(side * 24.0, 18.0, side * 26.0, 4.0, side * 24.0, -10.0);
                cr.close_path();
                let _ = cr.fill();
            }
        }
    }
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

fn draw_text(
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
