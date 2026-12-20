use crate::model::{
    Annotation, AnnotationTool, CaptureMode, Rect, SWATCH_COUNT, ScreenshotModel, swatch_color,
};
use gtk::cairo::{Context, FillRule, Format, ImageSurface, LineCap, LineJoin};
use gtk::gdk_pixbuf::{Colorspace, Pixbuf};
use gtk::glib;
use gtk::pango;
use std::f64::consts::{FRAC_PI_2, PI};

fn rounded_rect_path(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn fill_rounded_rect(cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64, rgba: (f64, f64, f64, f64)) {
    rounded_rect_path(cr, x, y, w, h, r);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    let _ = cr.fill();
}

#[allow(clippy::too_many_arguments)]
fn stroke_rounded_rect(
    cr: &Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
    line_width: f64,
    rgba: (f64, f64, f64, f64),
) {
    rounded_rect_path(cr, x, y, w, h, r);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.set_line_width(line_width);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_text(
    cr: &Context,
    text: &str,
    x: f64,
    y: f64,
    max_w: f64,
    size_px: f64,
    rgba: (f64, f64, f64, f64),
    bold: bool,
) {
    let layout = pangocairo::functions::create_layout(cr);
    let mut desc = pango::FontDescription::from_string(if bold {
        "Inter SemiBold"
    } else {
        "Inter"
    });
    desc.set_absolute_size(size_px * pango::SCALE as f64);
    layout.set_font_description(Some(&desc));
    layout.set_width((max_w.max(1.0) * pango::SCALE as f64) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_text(text);
    cr.set_source_rgba(rgba.0, rgba.1, rgba.2, rgba.3);
    cr.move_to(x, y);
    pangocairo::functions::show_layout(cr, &layout);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarHit {
    Mode(CaptureMode),
    CycleDelay,
    Copy,
    Save,
    CopyAndSave,
    Cancel,
    Tool(AnnotationTool),
    Color(usize),
    CycleStroke,
    Undo,
    ClearAnnotations,
}

#[derive(Clone, Debug)]
pub struct ToolbarButton {
    pub rect: Rect,
    pub hit: ToolbarHit,
    pub label: String,
    pub active: bool,
    pub primary: bool,
    pub danger: bool,
}

pub struct ToolbarLayout {
    pub panel_rect: Rect,
    pub buttons: Vec<ToolbarButton>,
}

pub fn layout_toolbar(screen_w: f64, screen_h: f64, model: &ScreenshotModel) -> ToolbarLayout {
    let has_sel = model.selection.is_some();
    let row_h = 34.0;
    let pad_x = 12.0;
    let pad_y = 9.0;
    let row_gap = 8.0;
    let btn_gap = 6.0;

    // Row 1 items: Mode pills + Delay + (Actions if selection) + Cancel
    let mut row1_specs: Vec<(f64, ToolbarHit, String, bool, bool, bool)> = vec![
        (
            58.0,
            ToolbarHit::Mode(CaptureMode::Region),
            "Area".into(),
            model.mode == CaptureMode::Region,
            false,
            false,
        ),
        (
            70.0,
            ToolbarHit::Mode(CaptureMode::Window),
            "Window".into(),
            model.mode == CaptureMode::Window,
            false,
            false,
        ),
        (
            92.0,
            ToolbarHit::Mode(CaptureMode::Screen),
            "Full Screen".into(),
            model.mode == CaptureMode::Screen,
            false,
            false,
        ),
        (
            48.0,
            ToolbarHit::CycleDelay,
            if model.delay_secs == 0 {
                "0s".into()
            } else {
                format!("{}s", model.delay_secs)
            },
            model.delay_secs > 0,
            false,
            false,
        ),
    ];

    if has_sel {
        row1_specs.push((64.0, ToolbarHit::Copy, "Copy".into(), false, true, false));
        row1_specs.push((58.0, ToolbarHit::Save, "Save".into(), false, false, false));
        row1_specs.push((
            84.0,
            ToolbarHit::CopyAndSave,
            "Copy+Save".into(),
            false,
            false,
            false,
        ));
    }
    row1_specs.push((34.0, ToolbarHit::Cancel, "✕".into(), false, false, true));

    let row1_w: f64 = row1_specs.iter().map(|s| s.0).sum::<f64>()
        + btn_gap * (row1_specs.len().saturating_sub(1) as f64);

    // Row 2 items (when selection exists): Annotation tools + swatches + stroke + undo/clear
    let mut row2_specs: Vec<(f64, ToolbarHit, String, bool, bool, bool)> = Vec::new();
    if has_sel {
        let tools = [
            (AnnotationTool::Select, "Adjust", 58.0),
            (AnnotationTool::Pen, "Pen", 46.0),
            (AnnotationTool::Highlighter, "Mark", 50.0),
            (AnnotationTool::Arrow, "Arrow", 54.0),
            (AnnotationTool::Rect, "Box", 44.0),
            (AnnotationTool::Redact, "Blur", 48.0),
        ];
        for (tool, label, w) in tools {
            row2_specs.push((
                w,
                ToolbarHit::Tool(tool),
                label.into(),
                model.tool == tool,
                false,
                false,
            ));
        }
        for i in 0..SWATCH_COUNT {
            row2_specs.push((
                24.0,
                ToolbarHit::Color(i),
                String::new(),
                model.color_index == i,
                false,
                false,
            ));
        }
        row2_specs.push((
            32.0,
            ToolbarHit::CycleStroke,
            model.stroke_size.label().into(),
            false,
            false,
            false,
        ));
        row2_specs.push((50.0, ToolbarHit::Undo, "Undo".into(), false, false, false));
        row2_specs.push((
            50.0,
            ToolbarHit::ClearAnnotations,
            "Clear".into(),
            false,
            false,
            false,
        ));
    }

    let row2_w: f64 = if row2_specs.is_empty() {
        0.0
    } else {
        row2_specs.iter().map(|s| s.0).sum::<f64>()
            + btn_gap * (row2_specs.len().saturating_sub(1) as f64)
    };

    let panel_w = row1_w.max(row2_w) + pad_x * 2.0;
    let panel_h = if has_sel {
        pad_y * 2.0 + row_h * 2.0 + row_gap
    } else {
        pad_y * 2.0 + row_h
    };
    let panel_x = ((screen_w - panel_w) * 0.5).max(12.0);
    let panel_y = (screen_h - panel_h - 24.0).max(12.0);

    let mut buttons = Vec::with_capacity(row1_specs.len() + row2_specs.len());

    let mut x = panel_x + (panel_w - row1_w) * 0.5;
    let y1 = panel_y + pad_y;
    for (w, hit, label, active, primary, danger) in row1_specs {
        buttons.push(ToolbarButton {
            rect: Rect {
                x,
                y: y1,
                w,
                h: row_h,
            },
            hit,
            label,
            active,
            primary,
            danger,
        });
        x += w + btn_gap;
    }

    if !row2_specs.is_empty() {
        let mut x2 = panel_x + (panel_w - row2_w) * 0.5;
        let y2 = y1 + row_h + row_gap;
        for (w, hit, label, active, primary, danger) in row2_specs {
            buttons.push(ToolbarButton {
                rect: Rect {
                    x: x2,
                    y: y2,
                    w,
                    h: row_h,
                },
                hit,
                label,
                active,
                primary,
                danger,
            });
            x2 += w + btn_gap;
        }
    }

    ToolbarLayout {
        panel_rect: Rect {
            x: panel_x,
            y: panel_y,
            w: panel_w,
            h: panel_h,
        },
        buttons,
    }
}

pub fn draw_annotations(
    cr: &Context,
    source: &mut ImageSurface,
    annotations: &[Annotation],
    offset_x: f64,
    offset_y: f64,
    scale_x: f64,
    scale_y: f64,
) {
    for ann in annotations {
        match ann {
            Annotation::Pen {
                points,
                color,
                width,
                alpha,
            } => {
                if points.is_empty() {
                    continue;
                }
                let _ = cr.save();
                cr.set_source_rgba(color.0, color.1, color.2, *alpha);
                cr.set_line_width(*width);
                cr.set_line_cap(LineCap::Round);
                cr.set_line_join(LineJoin::Round);
                if points.len() == 1 {
                    let (px, py) = points[0];
                    cr.arc(
                        px - offset_x,
                        py - offset_y,
                        (*width * 0.5).max(1.5),
                        0.0,
                        std::f64::consts::TAU,
                    );
                    let _ = cr.fill();
                } else {
                    cr.move_to(points[0].0 - offset_x, points[0].1 - offset_y);
                    for &(px, py) in &points[1..] {
                        cr.line_to(px - offset_x, py - offset_y);
                    }
                    let _ = cr.stroke();
                }
                let _ = cr.restore();
            }
            Annotation::Arrow {
                x0,
                y0,
                x1,
                y1,
                color,
                width,
            } => {
                let sx0 = *x0 - offset_x;
                let sy0 = *y0 - offset_y;
                let sx1 = *x1 - offset_x;
                let sy1 = *y1 - offset_y;
                let dx = sx1 - sx0;
                let dy = sy1 - sy0;
                let len = dx.hypot(dy);
                if len < 2.0 {
                    continue;
                }
                let angle = dy.atan2(dx);
                let head_len = (*width * 3.4).clamp(12.0, 26.0);
                let head_angle = 0.46;

                let _ = cr.save();
                cr.set_source_rgba(color.0, color.1, color.2, 1.0);
                cr.set_line_width(*width);
                cr.set_line_cap(LineCap::Round);
                cr.move_to(sx0, sy0);
                cr.line_to(sx1 - angle.cos() * (head_len * 0.55), sy1 - angle.sin() * (head_len * 0.55));
                let _ = cr.stroke();

                cr.move_to(sx1, sy1);
                cr.line_to(
                    sx1 - head_len * (angle - head_angle).cos(),
                    sy1 - head_len * (angle - head_angle).sin(),
                );
                cr.line_to(
                    sx1 - head_len * (angle + head_angle).cos(),
                    sy1 - head_len * (angle + head_angle).sin(),
                );
                cr.close_path();
                let _ = cr.fill();
                let _ = cr.restore();
            }
            Annotation::Rect { rect, color, width } => {
                if rect.w < 2.0 || rect.h < 2.0 {
                    continue;
                }
                stroke_rounded_rect(
                    cr,
                    rect.x - offset_x,
                    rect.y - offset_y,
                    rect.w,
                    rect.h,
                    6.0,
                    *width,
                    (color.0, color.1, color.2, 1.0),
                );
            }
            Annotation::Redact { rect, block_size } => {
                draw_pixelate_redact(cr, source, *rect, *block_size, offset_x, offset_y, scale_x, scale_y);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pixelate_redact(
    cr: &Context,
    source: &mut ImageSurface,
    rect: Rect,
    block_size: u32,
    offset_x: f64,
    offset_y: f64,
    scale_x: f64,
    scale_y: f64,
) {
    if rect.w < 4.0 || rect.h < 4.0 {
        return;
    }
    source.flush();
    let img_w = source.width();
    let img_h = source.height();
    let stride = source.stride() as usize;
    let Ok(data) = source.data() else {
        return;
    };

    let step = (block_size.max(8)) as f64;
    let _ = cr.save();
    cr.rectangle(rect.x - offset_x, rect.y - offset_y, rect.w, rect.h);
    cr.clip();

    let mut y = rect.y;
    while y < rect.bottom() {
        let mut x = rect.x;
        while x < rect.right() {
            let bw = (rect.right() - x).min(step);
            let bh = (rect.bottom() - y).min(step);

            let sx0 = ((x * scale_x).floor() as i32).clamp(0, img_w - 1);
            let sy0 = ((y * scale_y).floor() as i32).clamp(0, img_h - 1);
            let sx1 = (((x + bw) * scale_x).ceil() as i32).clamp(sx0 + 1, img_w);
            let sy1 = (((y + bh) * scale_y).ceil() as i32).clamp(sy0 + 1, img_h);

            let mut sum_r: u64 = 0;
            let mut sum_g: u64 = 0;
            let mut sum_b: u64 = 0;
            let mut count: u64 = 0;

            let stride_step = (((sx1 - sx0) / 4).max(1)) as usize;
            let mut py = sy0;
            while py < sy1 {
                let row = (py as usize) * stride;
                let mut px = sx0;
                while px < sx1 {
                    let idx = row + (px as usize) * 4;
                    if idx + 2 < data.len() {
                        // Cairo ARGB32 on little-endian is BGRA in memory
                        sum_b += data[idx] as u64;
                        sum_g += data[idx + 1] as u64;
                        sum_r += data[idx + 2] as u64;
                        count += 1;
                    }
                    px += stride_step as i32;
                }
                py += stride_step as i32;
            }

            if count > 0 {
                let r = (sum_r as f64 / count as f64) / 255.0;
                let g = (sum_g as f64 / count as f64) / 255.0;
                let b = (sum_b as f64 / count as f64) / 255.0;
                cr.set_source_rgb(r, g, b);
                cr.rectangle(x - offset_x, y - offset_y, bw + 0.5, bh + 0.5);
                let _ = cr.fill();
            }
            x += step;
        }
        y += step;
    }

    let _ = cr.restore();
}

pub fn export_annotated_png(
    source: &mut ImageSurface,
    screen_w: f64,
    screen_h: f64,
    crop: Rect,
    annotations: &[Annotation],
) -> Result<(Vec<u8>, i32, i32), String> {
    let scale_x = source.width() as f64 / screen_w.max(1.0);
    let scale_y = source.height() as f64 / screen_h.max(1.0);
    let clamped = crop.clamp_to(screen_w, screen_h);
    let out_w = ((clamped.w * scale_x).round() as i32).max(1);
    let out_h = ((clamped.h * scale_y).round() as i32).max(1);

    let mut out = ImageSurface::create(Format::ARgb32, out_w, out_h)
        .map_err(|e| format!("failed to allocate export surface: {e}"))?;
    {
        let cr =
            Context::new(&out).map_err(|e| format!("failed to create export context: {e}"))?;

        // Paint cropped base screenshot at native physical resolution
        let src_x = -(clamped.x * scale_x).round();
        let src_y = -(clamped.y * scale_y).round();
        let _ = cr.set_source_surface(&*source, src_x, src_y);
        cr.paint()
            .map_err(|e| format!("failed to paint cropped image: {e}"))?;

        // Draw annotations scaled into physical pixel space
        let _ = cr.save();
        cr.scale(scale_x, scale_y);
        draw_annotations(
            &cr,
            source,
            annotations,
            clamped.x,
            clamped.y,
            scale_x,
            scale_y,
        );
        let _ = cr.restore();
    }

    out.flush();
    let stride = out.stride() as usize;
    let data = out
        .data()
        .map_err(|e| format!("failed to read export surface pixels: {e}"))?;
    let mut rgba = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
    for y in 0..(out_h as usize) {
        let src_row = y * stride;
        let dst_row = y * (out_w as usize) * 4;
        for x in 0..(out_w as usize) {
            let si = src_row + x * 4;
            let di = dst_row + x * 4;
            let b = data[si];
            let g = data[si + 1];
            let r = data[si + 2];
            let a = data[si + 3];
            // Un-premultiply if semi-transparent
            if a == 255 || a == 0 {
                rgba[di] = r;
                rgba[di + 1] = g;
                rgba[di + 2] = b;
                rgba[di + 3] = a;
            } else {
                let af = a as u16;
                rgba[di] = (((r as u16) * 255 + af / 2) / af).min(255) as u8;
                rgba[di + 1] = (((g as u16) * 255 + af / 2) / af).min(255) as u8;
                rgba[di + 2] = (((b as u16) * 255 + af / 2) / af).min(255) as u8;
                rgba[di + 3] = a;
            }
        }
    }
    let pixbuf = Pixbuf::from_bytes(
        &glib::Bytes::from_owned(rgba),
        Colorspace::Rgb,
        true,
        8,
        out_w,
        out_h,
        out_w * 4,
    );
    let png = pixbuf
        .save_to_bufferv("png", &[])
        .map_err(|e| format!("failed to encode PNG: {e}"))?;
    Ok((png, out_w, out_h))
}

#[allow(clippy::too_many_arguments)]
pub fn draw_overlay(
    cr: &Context,
    width: f64,
    height: f64,
    source: &mut ImageSurface,
    model: &ScreenshotModel,
    accent: (u8, u8, u8),
    hovered_btn: Option<ToolbarHit>,
    pointer: Option<(f64, f64)>,
) {
    let scale_x = source.width() as f64 / width.max(1.0);
    let scale_y = source.height() as f64 / height.max(1.0);
    let ar = accent.0 as f64 / 255.0;
    let ag = accent.1 as f64 / 255.0;
    let ab = accent.2 as f64 / 255.0;

    // 1. Frozen screenshot background scaled smoothly to logical surface size
    let _ = cr.save();
    cr.scale(1.0 / scale_x, 1.0 / scale_y);
    let _ = cr.set_source_surface(&*source, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();

    // 2. Render live annotations
    draw_annotations(cr, source, &model.annotations, 0.0, 0.0, scale_x, scale_y);
    if let Some(ref active) = model.active_annotation {
        draw_annotations(
            cr,
            source,
            std::slice::from_ref(active),
            0.0,
            0.0,
            scale_x,
            scale_y,
        );
    }

    // 3. Determine spotlight cutout (selection or hovered window)
    let active_rect = model.selection.or_else(|| {
        model.hovered_window.as_ref().map(|w| Rect {
            x: w.x as f64,
            y: w.y as f64,
            w: w.width as f64,
            h: w.height as f64,
        })
    });

    // Dim everything outside the spotlight
    let _ = cr.save();
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.52);
    cr.set_fill_rule(FillRule::EvenOdd);
    cr.rectangle(0.0, 0.0, width, height);
    if let Some(r) = active_rect
        && r.w >= 2.0
        && r.h >= 2.0
    {
        cr.rectangle(r.x, r.y, r.w, r.h);
    }
    let _ = cr.fill();
    let _ = cr.restore();

    // 4. Selection / window hover frame + handles + live dimensions badge
    if let Some(r) = active_rect
        && r.w >= 2.0
        && r.h >= 2.0
    {
        stroke_rounded_rect(cr, r.x, r.y, r.w, r.h, 3.0, 2.0, (ar, ag, ab, 0.96));

        if model.selection.is_some() && model.tool == AnnotationTool::Select {
            let pts = [
                (r.x, r.y),
                (r.x + r.w * 0.5, r.y),
                (r.right(), r.y),
                (r.right(), r.y + r.h * 0.5),
                (r.right(), r.bottom()),
                (r.x + r.w * 0.5, r.bottom()),
                (r.x, r.bottom()),
                (r.x, r.y + r.h * 0.5),
            ];
            for (hx, hy) in pts {
                cr.set_source_rgba(0.03, 0.03, 0.05, 0.95);
                cr.arc(hx, hy, 5.2, 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
                cr.set_source_rgba(ar, ag, ab, 1.0);
                cr.set_line_width(1.8);
                cr.arc(hx, hy, 5.2, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
        }

        // Dimensions or Window title pill above top-left of selection
        let badge_text = if model.selection.is_none() {
            if let Some(ref hw) = model.hovered_window {
                let title = if hw.title.is_empty() {
                    hw.class.as_str()
                } else {
                    hw.title.as_str()
                };
                let short: String = title.chars().take(34).collect();
                format!("{short} · {} × {}", hw.width, hw.height)
            } else {
                format!("{} × {}", r.w.round() as i32, r.h.round() as i32)
            }
        } else {
            format!(
                "{} × {}",
                (r.w * scale_x).round() as i32,
                (r.h * scale_y).round() as i32
            )
        };

        let badge_w = (badge_text.len() as f64 * 7.2 + 20.0).clamp(84.0, 320.0);
        let badge_h = 24.0;
        let bx = r.x.clamp(12.0, (width - badge_w - 12.0).max(12.0));
        let by = if r.y >= badge_h + 14.0 {
            r.y - badge_h - 8.0
        } else {
            (r.y + 8.0).min(height - badge_h - 12.0)
        };
        fill_rounded_rect(cr, bx, by, badge_w, badge_h, 8.0, (0.04, 0.04, 0.06, 0.92));
        stroke_rounded_rect(cr, bx, by, badge_w, badge_h, 8.0, 1.0, (1.0, 1.0, 1.0, 0.14));
        draw_text(
            cr,
            &badge_text,
            bx + 10.0,
            by + 4.5,
            badge_w - 20.0,
            11.5,
            (0.96, 0.96, 0.98, 0.95),
            true,
        );
    } else {
        // Live crosshair alignment guides when in Area mode before dragging
        if model.mode == CaptureMode::Region
            && hovered_btn.is_none()
            && let Some((px, py)) = pointer
        {
            let _ = cr.save();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
            cr.set_line_width(1.0);
            cr.move_to(0.0, py.floor() + 0.5);
            cr.line_to(width, py.floor() + 0.5);
            cr.move_to(px.floor() + 0.5, 0.0);
            cr.line_to(px.floor() + 0.5, height);
            let _ = cr.stroke();
            cr.set_source_rgba(ar, ag, ab, 0.95);
            cr.arc(px, py, 3.0, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            let _ = cr.restore();
        }

        // Subtle top hint pill before user drags
        let hint = match model.mode {
            CaptureMode::Region => "Drag anywhere to select an area · Click Full Screen below · Esc to cancel",
            CaptureMode::Window => "Hover and click any window to capture · Esc to cancel",
            CaptureMode::Screen => "Full screen selected · Enter to copy · Esc to cancel",
        };
        let hw = 460.0;
        let hh = 32.0;
        let hx = (width - hw) * 0.5;
        let hy = 28.0;
        fill_rounded_rect(cr, hx, hy, hw, hh, 16.0, (0.04, 0.04, 0.06, 0.92));
        stroke_rounded_rect(cr, hx, hy, hw, hh, 16.0, 1.0, (1.0, 1.0, 1.0, 0.14));
        draw_text(
            cr,
            hint,
            hx + 16.0,
            hy + 8.0,
            hw - 32.0,
            12.0,
            (0.95, 0.95, 0.98, 0.94),
            false,
        );
    }

    // 5. Floating AMOLED Bottom Control Dock
    let layout = layout_toolbar(width, height, model);
    let pr = layout.panel_rect;
    fill_rounded_rect(cr, pr.x, pr.y, pr.w, pr.h, 16.0, (0.03, 0.03, 0.05, 0.94));
    stroke_rounded_rect(cr, pr.x, pr.y, pr.w, pr.h, 16.0, 1.0, (1.0, 1.0, 1.0, 0.13));

    for btn in &layout.buttons {
        let is_hovered = hovered_btn == Some(btn.hit);
        if let ToolbarHit::Color(idx) = btn.hit {
            let (sr, sg, sb) = swatch_color(idx, accent);
            let cx = btn.rect.x + btn.rect.w * 0.5;
            let cy = btn.rect.y + btn.rect.h * 0.5;
            if btn.active {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
                cr.set_line_width(2.0);
                cr.arc(cx, cy, 10.5, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            } else if is_hovered {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.45);
                cr.set_line_width(1.5);
                cr.arc(cx, cy, 10.0, 0.0, std::f64::consts::TAU);
                let _ = cr.stroke();
            }
            cr.set_source_rgb(sr, sg, sb);
            cr.arc(cx, cy, 7.6, 0.0, std::f64::consts::TAU);
            let _ = cr.fill();
            continue;
        }

        let bg = if btn.primary {
            if is_hovered {
                (ar, ag, ab, 1.0)
            } else {
                (ar, ag, ab, 0.88)
            }
        } else if btn.active {
            (ar, ag, ab, 0.28)
        } else if btn.danger {
            if is_hovered {
                (0.92, 0.26, 0.30, 0.42)
            } else {
                (1.0, 1.0, 1.0, 0.07)
            }
        } else if is_hovered {
            (1.0, 1.0, 1.0, 0.14)
        } else {
            (1.0, 1.0, 1.0, 0.06)
        };

        fill_rounded_rect(cr, btn.rect.x, btn.rect.y, btn.rect.w, btn.rect.h, 10.0, bg);
        if btn.active && !btn.primary {
            stroke_rounded_rect(
                cr,
                btn.rect.x,
                btn.rect.y,
                btn.rect.w,
                btn.rect.h,
                10.0,
                1.0,
                (ar, ag, ab, 0.72),
            );
        }

        let fg = if btn.primary {
            let luma = 0.2126 * ar + 0.7152 * ag + 0.0722 * ab;
            if luma > 0.56 {
                (0.04, 0.04, 0.06, 1.0)
            } else {
                (0.98, 0.98, 1.0, 1.0)
            }
        } else if btn.active {
            (0.98, 0.98, 1.0, 1.0)
        } else {
            (0.88, 0.88, 0.92, 0.92)
        };

        let text_w = (btn.label.len() as f64 * 6.8).min(btn.rect.w - 8.0);
        let tx = btn.rect.x + ((btn.rect.w - text_w) * 0.5).max(4.0);
        let ty = btn.rect.y + 9.0;
        draw_text(cr, &btn.label, tx, ty, btn.rect.w - 8.0, 12.0, fg, btn.primary || btn.active);
    }
}
