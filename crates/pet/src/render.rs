use crate::assets::CompanionAssets;
use crate::model::{BlinkPhase, PetMood};
use crate::rig::{CharacterRig, EyeSocket, LayerRect};
use gtk::cairo::{Context, Filter, ImageSurface, LineCap, LineJoin};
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

/// Computes the character draw box inside the widget canvas, reserving top margin for speech bubbles.
pub fn character_draw_box(w: f64, h: f64, rig: &CharacterRig) -> (f64, f64, f64, f64) {
    let top_pad = 26.0;
    let bottom_pad = 6.0;
    let avail_w = (w - 12.0).max(64.0);
    let avail_h = (h - top_pad - bottom_pad).max(64.0);
    let aspect = (rig.source_w / rig.source_h).max(0.1);

    let (draw_w, draw_h) = if avail_w / avail_h > aspect {
        (avail_h * aspect, avail_h)
    } else {
        (avail_w, avail_w / aspect)
    };
    let ox = (w - draw_w) * 0.5;
    let oy = h - bottom_pad - draw_h;
    (ox, oy, draw_w, draw_h)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_pet(
    cr: &Context,
    w: f64,
    h: f64,
    assets: &CompanionAssets,
    mood: PetMood,
    blink: BlinkPhase,
    t: f64,
    bass: f64,
    energy: f64,
    look_x: f64,
    look_y: f64,
    beat_bob: f64,
    body_sway: f64,
    head_tilt: f64,
    accent: (u8, u8, u8),
    speech: Option<&str>,
    heart_alpha: f64,
    listening_level: Option<f64>,
) {
    let ar = accent.0 as f64 / 255.0;
    let ag = accent.1 as f64 / 255.0;
    let ab = accent.2 as f64 / 255.0;

    let rig = &assets.rig;
    let (ox, oy, draw_w, draw_h) = character_draw_box(w, h, rig);

    let vibing = energy > 0.06 || mood == PetMood::Vibing;

    // Gentle idle breathing (~0.26 Hz)
    let breath = (t * 1.65).sin();
    let breath_scale_y = 1.0 + breath * 0.011;
    let breath_scale_x = 1.0 - breath * 0.004;

    // Subtle phase-lagged hair sway (idle breeze + music swing)
    let back_hair_sway = if vibing {
        (t * 3.9 - 0.55).sin() * (0.055 + bass * 0.068)
    } else {
        (t * 1.45 - 0.5).sin() * 0.022
    };
    let front_hair_sway = if vibing {
        (t * 3.9 - 0.35).sin() * (0.024 + bass * 0.032)
    } else {
        (t * 1.45 - 0.3).sin() * 0.010
    };

    // Soft grounded shadow beneath the seated silhouette
    let seat_px_x = ox + rig.seat_x * draw_w;
    let seat_px_y = oy + rig.seat_y * draw_h;
    cr.save().ok();
    cr.translate(seat_px_x + body_sway * 0.35, seat_px_y + 2.0);
    cr.scale(1.0, 0.22);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.34);
    cr.arc(0.0, 0.0, draw_w * 0.34, 0.0, TAU);
    let _ = cr.fill();
    cr.restore().ok();

    if assets.has_raster_character() {
        draw_layered_raster(
            cr,
            assets,
            ox,
            oy,
            draw_w,
            draw_h,
            mood,
            blink,
            beat_bob,
            body_sway,
            breath_scale_x,
            breath_scale_y,
            head_tilt,
            back_hair_sway,
            front_hair_sway,
            look_x,
            look_y,
            vibing,
            bass,
        );
    } else {
        draw_procedural_fallback(
            cr, ox, oy, draw_w, draw_h, mood, blink, beat_bob, body_sway, head_tilt, look_x,
            look_y, vibing, bass,
        );
    }

    let head_anchor_x = ox + rig.head_pivot_x * draw_w + body_sway * 0.7;
    let head_anchor_y = oy + rig.head_pivot_y * draw_h + beat_bob;

    // Floating music notes when vibing to audio
    if vibing {
        let lift1 = (t * 2.2 % 1.0) * 28.0;
        let a1 = (1.0 - (t * 2.2 % 1.0)) * (0.55 + energy * 0.45).min(1.0);
        draw_text(
            cr,
            "♪",
            (head_anchor_x + draw_w * 0.28).min(w - 18.0),
            (head_anchor_y - 24.0 - lift1).max(6.0),
            15.0,
            (ar, ag, ab, a1),
        );

        let lift2 = ((t * 2.2 + 0.5) % 1.0) * 24.0;
        let a2 = (1.0 - ((t * 2.2 + 0.5) % 1.0)) * (0.50 + bass * 0.50).min(1.0);
        draw_text(
            cr,
            "♫",
            (head_anchor_x - draw_w * 0.34).max(6.0),
            (head_anchor_y - 16.0 - lift2).max(6.0),
            13.5,
            (0.76, 0.64, 1.0, a2),
        );
    }

    // Floating hearts on headpat click
    if heart_alpha > 0.02 {
        let lift = (1.0 - heart_alpha) * 28.0;
        draw_heart(
            cr,
            (head_anchor_x + draw_w * 0.24).min(w - 14.0),
            (head_anchor_y - 32.0 - lift).max(10.0),
            5.8,
            (0.95, 0.45, 0.68, heart_alpha),
        );
        draw_heart(
            cr,
            (head_anchor_x - draw_w * 0.24).max(12.0),
            (head_anchor_y - 24.0 - lift * 0.8).max(10.0),
            4.2,
            (ar, ag, ab, heart_alpha * 0.9),
        );
    }

    // Rivet AMOLED speech bubble (word-wrapped for AI replies, kept outside character artwork)
    if let Some(msg) = speech
        && !msg.is_empty()
    {
        let max_text_w = (w - 30.0).max(120.0);
        let layout = pangocairo::functions::create_layout(cr);
        let mut desc = pango::FontDescription::from_string("Inter Medium");
        desc.set_absolute_size(11.0 * pango::SCALE as f64);
        layout.set_font_description(Some(&desc));
        layout.set_width((max_text_w * pango::SCALE as f64) as i32);
        layout.set_wrap(pango::WrapMode::WordChar);
        layout.set_alignment(pango::Alignment::Center);
        layout.set_text(msg);

        let (ink_w, ink_h) = layout.pixel_size();
        let bw = (ink_w as f64 + 22.0).clamp(74.0, w - 8.0);
        let bh = (ink_h as f64 + 12.0).clamp(25.0, 84.0);
        let bx = (ox + rig.speech_anchor_x * draw_w - bw * 0.5).clamp(4.0, w - bw - 4.0);
        let by = 4.0;

        rounded_rect(cr, bx, by, bw, bh, 11.5);
        cr.set_source_rgba(0.05, 0.05, 0.08, 0.94);
        let _ = cr.fill();

        rounded_rect(cr, bx, by, bw, bh, 11.5);
        let border_rgba = match mood {
            PetMood::Angry => (0.95, 0.36, 0.44, 0.80),
            PetMood::Shy => (0.98, 0.56, 0.74, 0.78),
            PetMood::Surprised => (0.98, 0.80, 0.42, 0.78),
            _ => (ar, ag, ab, 0.68),
        };
        cr.set_source_rgba(border_rgba.0, border_rgba.1, border_rgba.2, border_rgba.3);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        cr.set_source_rgba(0.96, 0.96, 0.99, 0.96);
        let text_x = bx + (bw - max_text_w) * 0.5;
        let text_y = by + (bh - ink_h as f64) * 0.5;
        cr.move_to(text_x, text_y);
        pangocairo::functions::show_layout(cr, &layout);
    }

    // Compact live voice-listening waveform pill at bottom center when Mira is actively listening
    if let Some(level) = listening_level {
        let pill_w = 84.0;
        let pill_h = 22.0;
        let px = (w - pill_w) * 0.5;
        let py = h - pill_h - 8.0;

        rounded_rect(cr, px, py, pill_w, pill_h, pill_h * 0.5);
        cr.set_source_rgba(0.04, 0.04, 0.07, 0.92);
        let _ = cr.fill();

        rounded_rect(
            cr,
            px + 0.5,
            py + 0.5,
            pill_w - 1.0,
            pill_h - 1.0,
            (pill_h - 1.0) * 0.5,
        );
        cr.set_source_rgba(ar, ag, ab, 0.72);
        cr.set_line_width(1.0);
        let _ = cr.stroke();

        // 5 smooth reactive equalizer bars
        let bar_w = 2.6;
        let bar_gap = 4.2;
        let total_bars_w = 5.0 * bar_w + 4.0 * bar_gap;
        let start_x = px + (pill_w - total_bars_w) * 0.5;
        let cy = py + pill_h * 0.5;
        let amp = level.clamp(0.08, 1.0);
        let phases = [0.0_f64, 1.1, 2.2, 3.3, 4.4];
        let weights = [0.55_f64, 0.85, 1.0, 0.85, 0.55];
        for i in 0..5 {
            let wave = 0.55 + 0.45 * (t * 8.5 + phases[i]).sin();
            let bh = (3.0 + 10.5 * amp * weights[i] * wave).clamp(3.0, 14.0);
            let bx = start_x + i as f64 * (bar_w + bar_gap);
            rounded_rect(cr, bx, cy - bh * 0.5, bar_w, bh, bar_w * 0.5);
            cr.set_source_rgba(ar, ag, ab, 0.95);
            let _ = cr.fill();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_layered_raster(
    cr: &Context,
    assets: &CompanionAssets,
    ox: f64,
    oy: f64,
    draw_w: f64,
    draw_h: f64,
    mood: PetMood,
    blink: BlinkPhase,
    beat_bob: f64,
    body_sway: f64,
    breath_scale_x: f64,
    breath_scale_y: f64,
    head_tilt: f64,
    back_hair_sway: f64,
    front_hair_sway: f64,
    look_x: f64,
    look_y: f64,
    vibing: bool,
    bass: f64,
) {
    let rig = &assets.rig;
    let seat_x = ox + rig.seat_x * draw_w;
    let seat_y = oy + rig.seat_y * draw_h;

    // 1. Back hair layer (pivoted near crown/nape, gentle wind/beat swing behind shoulders)
    if let Some(ref back_hair) = assets.back_hair {
        let px = ox + rig.back_hair_pivot_x * draw_w + body_sway * 0.55;
        let py = oy + rig.back_hair_pivot_y * draw_h + beat_bob * 0.45;
        cr.save().ok();
        cr.translate(px, py);
        cr.rotate(back_hair_sway);
        cr.translate(-px, -py);
        cr.translate(body_sway * 0.5, beat_bob * 0.45);
        blit_surface(cr, back_hair, ox, oy, draw_w, draw_h, 1.0);
        cr.restore().ok();
    }

    let draw_face_layers = |cr: &Context| {
        let active_expr = select_expression_surface(assets, mood, blink, vibing, bass);

        if let Some(expr_surf) = active_expr {
            blit_layer_rect(
                cr,
                expr_surf,
                ox,
                oy,
                draw_w,
                draw_h,
                &rig.face_overlay,
                1.0,
            );
        } else {
            draw_tracked_eye(
                cr,
                assets.iris_left.as_ref(),
                &rig.left_eye,
                rig.source_w,
                rig.source_h,
                ox,
                oy,
                draw_w,
                draw_h,
                look_x,
                look_y,
            );
            draw_tracked_eye(
                cr,
                assets.iris_right.as_ref(),
                &rig.right_eye,
                rig.source_w,
                rig.source_h,
                ox,
                oy,
                draw_w,
                draw_h,
                look_x,
                look_y,
            );

            if blink == BlinkPhase::Half {
                draw_half_blink_shade(cr, &rig.left_eye, ox, oy, draw_w, draw_h);
                draw_half_blink_shade(cr, &rig.right_eye, ox, oy, draw_w, draw_h);
            }
        }

        if let Some(ref front_hair) = assets.front_hair {
            let hp_x = ox + rig.head_pivot_x * draw_w;
            let hp_y = oy + rig.head_pivot_y * draw_h;
            cr.save().ok();
            cr.translate(hp_x, hp_y - draw_h * 0.14);
            cr.rotate(front_hair_sway);
            cr.translate(-hp_x, -(hp_y - draw_h * 0.14));
            blit_surface(cr, front_hair, ox, oy, draw_w, draw_h, 1.0);
            cr.restore().ok();
        }
    };

    if let Some(ref head) = assets.head {
        // Split body + head rig (custom packs)
        if let Some(ref body) = assets.body {
            cr.save().ok();
            cr.translate(seat_x + body_sway * 0.5, seat_y);
            cr.scale(breath_scale_x, breath_scale_y);
            cr.translate(-seat_x, -seat_y);
            cr.translate(0.0, beat_bob * 0.30);
            blit_surface(cr, body, ox, oy, draw_w, draw_h, 1.0);
            cr.restore().ok();
        }

        let hp_x = ox + rig.head_pivot_x * draw_w + body_sway * 0.65;
        let hp_y = oy + rig.head_pivot_y * draw_h + beat_bob * 0.65;
        cr.save().ok();
        cr.translate(hp_x, hp_y);
        cr.rotate(head_tilt);
        cr.translate(-hp_x, -hp_y);
        cr.translate(body_sway * 0.65, beat_bob * 0.65);
        blit_surface(cr, head, ox, oy, draw_w, draw_h, 1.0);
        draw_face_layers(cr);
        cr.restore().ok();
    } else if let Some(ref body) = assets.body {
        // Unified seated character rig: body, tracked eyes, and expression overlays share
        // one transform matrix so facial overlays stay 100% pixel-locked during breathing & beat bob.
        cr.save().ok();
        cr.translate(seat_x + body_sway * 0.6, seat_y);
        cr.rotate(head_tilt * 0.55);
        cr.scale(breath_scale_x, breath_scale_y);
        cr.translate(-seat_x, -seat_y);
        cr.translate(0.0, beat_bob * 0.55);
        blit_surface(cr, body, ox, oy, draw_w, draw_h, 1.0);
        draw_face_layers(cr);
        cr.restore().ok();
    }
}

fn select_expression_surface(
    assets: &CompanionAssets,
    mood: PetMood,
    blink: BlinkPhase,
    vibing: bool,
    bass: f64,
) -> Option<&ImageSurface> {
    match mood {
        PetMood::Happy => assets.expr_happy.as_ref(),
        PetMood::Sleepy => assets
            .expr_sleepy
            .as_ref()
            .or(assets.expr_blink_closed.as_ref()),
        PetMood::Angry => {
            if blink == BlinkPhase::Closed {
                assets.expr_blink_closed.as_ref()
            } else {
                assets.expr_angry.as_ref()
            }
        }
        PetMood::Shy => {
            if blink == BlinkPhase::Closed {
                assets.expr_blink_closed.as_ref()
            } else {
                assets.expr_shy.as_ref()
            }
        }
        PetMood::Surprised => {
            if blink == BlinkPhase::Closed {
                assets.expr_blink_closed.as_ref()
            } else {
                assets.expr_surprised.as_ref()
            }
        }
        PetMood::Curious => {
            if blink == BlinkPhase::Closed {
                assets.expr_blink_closed.as_ref()
            } else if blink == BlinkPhase::Half {
                assets
                    .expr_blink_half
                    .as_ref()
                    .or(assets.expr_curious.as_ref())
            } else {
                assets.expr_curious.as_ref()
            }
        }
        PetMood::Vibing => {
            if blink == BlinkPhase::Closed {
                assets.expr_blink_closed.as_ref()
            } else if bass > 0.18 || vibing {
                assets.expr_vibing.as_ref()
            } else {
                None
            }
        }
        PetMood::Idle => match blink {
            BlinkPhase::Closed => assets.expr_blink_closed.as_ref(),
            BlinkPhase::Half => assets.expr_blink_half.as_ref(),
            BlinkPhase::Open => None,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_tracked_eye(
    cr: &Context,
    iris_surf: Option<&ImageSurface>,
    socket: &EyeSocket,
    source_w: f64,
    source_h: f64,
    ox: f64,
    oy: f64,
    draw_w: f64,
    draw_h: f64,
    look_x: f64,
    look_y: f64,
) {
    let Some(iris) = iris_surf else {
        return;
    };
    let cx = ox + socket.cx * draw_w;
    let cy = oy + socket.cy * draw_h;
    let rx = socket.rx * draw_w;
    let ry = socket.ry * draw_h;
    let (dx, dy) = CharacterRig::eye_offset_px(socket, look_x, look_y, draw_w, draw_h);

    cr.save().ok();
    // Clip to the slightly tilted eye socket ellipse so the moving iris stays strictly inside the sclera
    cr.save().ok();
    cr.translate(cx, cy);
    cr.rotate(-0.42);
    cr.scale(rx, ry);
    cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
    cr.restore().ok();
    cr.clip();

    // Blit the extracted iris sprite at exact 1:1 scale relative to the base character
    let iris_w = (iris.width() as f64 / source_w.max(1.0)) * draw_w;
    let iris_h = (iris.height() as f64 / source_h.max(1.0)) * draw_h;
    blit_surface(
        cr,
        iris,
        cx - iris_w * 0.5 + dx,
        cy - iris_h * 0.5 + dy,
        iris_w,
        iris_h,
        1.0,
    );
    cr.restore().ok();
}

fn draw_half_blink_shade(
    cr: &Context,
    socket: &EyeSocket,
    ox: f64,
    oy: f64,
    draw_w: f64,
    draw_h: f64,
) {
    let cx = ox + socket.cx * draw_w;
    let cy = oy + socket.cy * draw_h;
    let rx = socket.rx * draw_w * 1.1;
    let ry = socket.ry * draw_h * 1.1;

    cr.save().ok();
    cr.translate(cx, cy);
    cr.scale(rx, ry);
    cr.arc(0.0, 0.0, 1.0, 0.0, TAU);
    cr.restore().ok();
    cr.clip();

    cr.set_source_rgba(0.95, 0.85, 0.82, 0.85);
    cr.rectangle(cx - rx, cy - ry, rx * 2.0, ry * 1.05);
    let _ = cr.fill();

    cr.set_source_rgba(0.11, 0.09, 0.14, 0.92);
    cr.set_line_width(1.6);
    cr.move_to(cx - rx * 0.9, cy + ry * 0.05);
    cr.line_to(cx + rx * 0.9, cy + ry * 0.05);
    let _ = cr.stroke();
    cr.reset_clip();
}

#[allow(clippy::too_many_arguments)]
fn blit_layer_rect(
    cr: &Context,
    surf: &ImageSurface,
    ox: f64,
    oy: f64,
    draw_w: f64,
    draw_h: f64,
    rect: &LayerRect,
    alpha: f64,
) {
    blit_surface(
        cr,
        surf,
        ox + rect.x * draw_w,
        oy + rect.y * draw_h,
        rect.w * draw_w,
        rect.h * draw_h,
        alpha,
    );
}

fn blit_surface(
    cr: &Context,
    surf: &ImageSurface,
    x: f64,
    y: f64,
    target_w: f64,
    target_h: f64,
    alpha: f64,
) {
    let sw = surf.width() as f64;
    let sh = surf.height() as f64;
    if sw <= 0.0 || sh <= 0.0 || target_w <= 0.0 || target_h <= 0.0 {
        return;
    }
    cr.save().ok();
    cr.translate(x, y);
    cr.scale(target_w / sw, target_h / sh);
    let _ = cr.set_source_surface(surf, 0.0, 0.0);
    cr.source().set_filter(Filter::Bilinear);
    let _ = cr.paint_with_alpha(alpha);
    cr.restore().ok();
}

/// Clean procedural fallback rendered only if raster PNG assets are unavailable.
#[allow(clippy::too_many_arguments)]
fn draw_procedural_fallback(
    cr: &Context,
    ox: f64,
    oy: f64,
    draw_w: f64,
    draw_h: f64,
    mood: PetMood,
    blink: BlinkPhase,
    beat_bob: f64,
    body_sway: f64,
    head_tilt: f64,
    look_x: f64,
    look_y: f64,
    vibing: bool,
    bass: f64,
) {
    let cx = ox + draw_w * 0.5 + body_sway;
    let base_y = oy + draw_h * 0.90;

    // Dark streetwear oversized hoodie silhouette
    cr.set_source_rgb(0.09, 0.09, 0.12);
    rounded_rect(
        cr,
        cx - 34.0,
        base_y - 68.0 + beat_bob * 0.25,
        68.0,
        62.0,
        20.0,
    );
    let _ = cr.fill();

    // Head
    let head_cy = base_y - 102.0 + beat_bob;
    cr.save().ok();
    cr.translate(cx, head_cy);
    cr.rotate(head_tilt);

    // Long dark-violet hair
    cr.set_source_rgb(0.09, 0.07, 0.14);
    rounded_rect(cr, -40.0, -36.0, 80.0, 96.0, 32.0);
    let _ = cr.fill();

    // Face
    cr.set_source_rgb(0.99, 0.89, 0.84);
    cr.arc(0.0, 2.0, 30.0, 0.0, TAU);
    let _ = cr.fill();

    // Eyes
    let ox_eye = look_x.clamp(-1.0, 1.0) * 3.0;
    let oy_eye = look_y.clamp(-1.0, 1.0) * 2.0;
    for side in [-1.0, 1.0] {
        let ex = side * 12.0;
        let ey = 2.0;
        if mood == PetMood::Happy {
            cr.set_source_rgb(0.14, 0.10, 0.16);
            cr.set_line_width(2.4);
            cr.set_line_cap(LineCap::Round);
            cr.arc(ex, ey + 3.0, 5.5, PI * 1.12, PI * 1.88);
            let _ = cr.stroke();
        } else if blink == BlinkPhase::Closed || mood == PetMood::Sleepy {
            cr.set_source_rgb(0.14, 0.10, 0.16);
            cr.set_line_width(2.2);
            cr.move_to(ex - 5.5, ey + 1.0);
            cr.line_to(ex + 5.5, ey + 1.0);
            let _ = cr.stroke();
        } else {
            cr.set_source_rgb(0.99, 0.99, 1.0);
            cr.arc(ex, ey, 6.2, 0.0, TAU);
            let _ = cr.fill();
            cr.set_source_rgb(0.42, 0.34, 0.68);
            cr.arc(ex + ox_eye, ey + oy_eye, 4.0, 0.0, TAU);
            let _ = cr.fill();
            cr.set_source_rgb(0.08, 0.07, 0.12);
            cr.arc(ex + ox_eye, ey + oy_eye, 2.0, 0.0, TAU);
            let _ = cr.fill();
        }
    }

    // Mouth
    cr.set_line_cap(LineCap::Round);
    cr.set_line_join(LineJoin::Round);
    cr.set_source_rgb(0.32, 0.16, 0.18);
    cr.set_line_width(1.6);
    if mood == PetMood::Happy || (vibing && bass > 0.22) {
        cr.arc(0.0, 13.5, 4.0, 0.08 * PI, 0.92 * PI);
    } else {
        cr.arc(0.0, 13.0, 3.5, 0.20 * PI, 0.80 * PI);
    }
    let _ = cr.stroke();
    cr.restore().ok();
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

fn draw_text(cr: &Context, text: &str, x: f64, y: f64, size_px: f64, rgba: (f64, f64, f64, f64)) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = pango::FontDescription::from_string("Inter SemiBold");
    desc.set_absolute_size(size_px * pango::SCALE as f64);
    layout.set_font_description(Some(&desc));
    layout.set_text(text);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}
