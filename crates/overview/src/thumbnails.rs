use rivet_services::compositor::WindowInfo;
use std::process::{Command, Stdio};

const MAX_THUMB_W: usize = 360;
const MAX_THUMB_H: usize = 216;

/// Pre-scaled BGRA (`cairo::Format::ARgb32`) thumbnail buffer ready for zero-copy Cairo blitting.
#[derive(Clone, Debug)]
pub struct ThumbnailData {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub bgra: Vec<u8>,
}

/// Captures a single fast uncompressed PPM frame via `grim -t ppm -` and crops/downscales
/// thumbnails for every visible window on the active workspace in memory (~65ms total).
pub fn capture_workspace_thumbnails(windows: &[WindowInfo]) -> Vec<(String, ThumbnailData)> {
    let valid: Vec<&WindowInfo> = windows
        .iter()
        .filter(|w| !w.is_minimized() && w.size[0] >= 40 && w.size[1] >= 40)
        .collect();
    if valid.is_empty() {
        return Vec::new();
    }

    let Ok(out) = Command::new("grim")
        .args(["-t", "ppm", "-"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() || out.stdout.is_empty() {
        return Vec::new();
    }

    let Some((img_w, img_h, rgb)) = parse_ppm_p6(&out.stdout) else {
        return Vec::new();
    };

    let mut results = Vec::with_capacity(valid.len());
    for win in valid {
        if let Some(thumb) = crop_and_scale_window(
            rgb,
            img_w,
            img_h,
            win.at[0],
            win.at[1],
            win.size[0],
            win.size[1],
        ) {
            results.push((win.address.clone(), thumb));
        }
    }
    results
}

/// Parses a binary P6 PPM image (`P6 <width> <height> <maxval>\n<RGB bytes>`).
pub fn parse_ppm_p6(bytes: &[u8]) -> Option<(usize, usize, &[u8])> {
    if bytes.len() < 11 || &bytes[0..2] != b"P6" {
        return None;
    }
    let mut idx = 2;
    let mut nums = [0usize; 3];
    for slot in &mut nums {
        // Skip whitespace and optional '#' comments.
        while idx < bytes.len() {
            if bytes[idx] == b'#' {
                while idx < bytes.len() && bytes[idx] != b'\n' {
                    idx += 1;
                }
            } else if bytes[idx].is_ascii_whitespace() {
                idx += 1;
            } else {
                break;
            }
        }
        let start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx == start {
            return None;
        }
        *slot = std::str::from_utf8(&bytes[start..idx]).ok()?.parse().ok()?;
    }
    // Exactly one whitespace byte separates maxval from raw pixel data.
    if idx >= bytes.len() || !bytes[idx].is_ascii_whitespace() {
        return None;
    }
    idx += 1;

    let (w, h, maxval) = (nums[0], nums[1], nums[2]);
    if w == 0 || h == 0 || maxval != 255 {
        return None;
    }
    let expected = w.checked_mul(h)?.checked_mul(3)?;
    let pixel_bytes = bytes.get(idx..idx.checked_add(expected)?)?;
    Some((w, h, pixel_bytes))
}

/// Crops `[x, y, w, h]` from an RGB24 frame and bilinear-downscales into Cairo ARgb32 (BGRA) bytes.
pub fn crop_and_scale_window(
    rgb: &[u8],
    img_w: usize,
    img_h: usize,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
) -> Option<ThumbnailData> {
    if img_w == 0 || img_h == 0 || win_w <= 0 || win_h <= 0 {
        return None;
    }
    let x0 = win_x.clamp(0, img_w as i32) as usize;
    let y0 = win_y.clamp(0, img_h as i32) as usize;
    let x1 = win_x.saturating_add(win_w).clamp(0, img_w as i32) as usize;
    let y1 = win_y.saturating_add(win_h).clamp(0, img_h as i32) as usize;
    let src_w = x1.saturating_sub(x0);
    let src_h = y1.saturating_sub(y0);
    if src_w < 16 || src_h < 16 {
        return None;
    }

    let scale = (MAX_THUMB_W as f64 / src_w as f64)
        .min(MAX_THUMB_H as f64 / src_h as f64)
        .min(1.0);
    let dst_w = ((src_w as f64 * scale).round() as usize).clamp(1, MAX_THUMB_W);
    let dst_h = ((src_h as f64 * scale).round() as usize).clamp(1, MAX_THUMB_H);
    let stride = dst_w * 4;
    let mut bgra = vec![0u8; stride * dst_h];

    let step_x = src_w as f64 / dst_w as f64;
    let step_y = src_h as f64 / dst_h as f64;

    for dy in 0..dst_h {
        let sy_f = y0 as f64 + (dy as f64 + 0.5) * step_y;
        let sy0 = (sy_f.floor() as usize).min(img_h - 1);
        let sy1 = (sy0 + 1).min(img_h - 1);
        let row0 = sy0 * img_w * 3;
        let row1 = sy1 * img_w * 3;
        let dst_row = dy * stride;

        for dx in 0..dst_w {
            let sx_f = x0 as f64 + (dx as f64 + 0.5) * step_x;
            let sx0 = (sx_f.floor() as usize).min(img_w - 1);
            let sx1 = (sx0 + 1).min(img_w - 1);

            // Fast 2x2 box average eliminates aliasing on thin text/UI lines while staying <1.5ms.
            let p00 = row0 + sx0 * 3;
            let p10 = row0 + sx1 * 3;
            let p01 = row1 + sx0 * 3;
            let p11 = row1 + sx1 * 3;

            let r = ((rgb[p00] as u16 + rgb[p10] as u16 + rgb[p01] as u16 + rgb[p11] as u16) >> 2)
                as u8;
            let g = ((rgb[p00 + 1] as u16
                + rgb[p10 + 1] as u16
                + rgb[p01 + 1] as u16
                + rgb[p11 + 1] as u16)
                >> 2) as u8;
            let b = ((rgb[p00 + 2] as u16
                + rgb[p10 + 2] as u16
                + rgb[p01 + 2] as u16
                + rgb[p11 + 2] as u16)
                >> 2) as u8;

            // Cairo Format::ARgb32 on little-endian is [B, G, R, A].
            let di = dst_row + dx * 4;
            bgra[di] = b;
            bgra[di + 1] = g;
            bgra[di + 2] = r;
            bgra[di + 3] = 255;
        }
    }

    Some(ThumbnailData {
        width: dst_w as i32,
        height: dst_h as i32,
        stride: stride as i32,
        bgra,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ppm_and_crops_window_thumbnail() {
        let mut ppm = b"P6\n32 32\n255\n".to_vec();
        for _ in 0..(32 * 32) {
            ppm.extend_from_slice(&[10, 120, 240]);
        }
        let (w, h, rgb) = parse_ppm_p6(&ppm).expect("valid ppm");
        assert_eq!((w, h), (32, 32));
        let thumb = crop_and_scale_window(rgb, w, h, 4, 4, 24, 24).expect("crop");
        assert_eq!(thumb.width, 24);
        assert_eq!(thumb.height, 24);
        // Little-endian ARgb32 -> [B, G, R, A]
        assert_eq!(&thumb.bgra[0..4], &[240, 120, 10, 255]);
    }
}
