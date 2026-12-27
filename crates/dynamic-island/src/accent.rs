use gtk::cairo::{Context, Format, ImageSurface, Operator};
use gtk::gdk;
use gtk::gdk::prelude::GdkCairoContextExt;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;
use std::collections::HashMap;
use std::path::Path;

/// Extracts the most vibrant dominant RGB color `(0.0..=1.0)` from raw pixel bytes.
/// Ignores transparent, near-black, near-white, and desaturated gray pixels.
pub fn dominant_vibrant_rgb(pixels: &[u8], channels: usize) -> Option<(f64, f64, f64)> {
    if channels < 3 || pixels.len() < channels {
        return None;
    }

    // 18 hue buckets (20 deg each) weighted by saturation & luminance vibrancy.
    let mut buckets = [(0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64); 18];
    for px in pixels.chunks_exact(channels) {
        if channels >= 4 && px[3] < 96 {
            continue;
        }
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;

        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;
        if max < 0.14 || min > 0.90 || delta < 0.16 {
            continue;
        }
        let sat = delta / max;
        if sat < 0.25 {
            continue;
        }

        let hue = if (max - r).abs() < 1e-6 {
            60.0 * (((g - b) / delta).rem_euclid(6.0))
        } else if (max - g).abs() < 1e-6 {
            60.0 * (((b - r) / delta) + 2.0)
        } else {
            60.0 * (((r - g) / delta) + 4.0)
        };
        let idx = ((hue / 20.0).floor() as usize).min(17);
        let weight = sat * sat * (0.4 + 0.6 * max);
        buckets[idx].0 += r * weight;
        buckets[idx].1 += g * weight;
        buckets[idx].2 += b * weight;
        buckets[idx].3 += weight;
    }

    let best = buckets
        .iter()
        .max_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))?;
    if best.3 <= 0.0 {
        return None;
    }
    Some((
        (best.0 / best.3).clamp(0.0, 1.0),
        (best.1 / best.3).clamp(0.0, 1.0),
        (best.2 / best.3).clamp(0.0, 1.0),
    ))
}

#[derive(Clone)]
pub struct ResolvedAppIcon {
    pub accent_rgb: (f64, f64, f64),
    pub pixbuf: Option<Pixbuf>,
    pub surface: Option<ImageSurface>,
}

fn pixbuf_to_surface(pb: &Pixbuf) -> Option<ImageSurface> {
    let surf = ImageSurface::create(Format::ARgb32, pb.width().max(1), pb.height().max(1)).ok()?;
    let cr = Context::new(&surf).ok()?;
    cr.set_operator(Operator::Source);
    cr.set_source_pixbuf(pb, 0.0, 0.0);
    cr.paint().ok()?;
    Some(surf)
}

#[derive(Default)]
pub struct IconAccentCache {
    cache: HashMap<String, ResolvedAppIcon>,
    art_cache: HashMap<String, Option<Pixbuf>>,
}

impl IconAccentCache {
    pub fn resolve(&mut self, app_name: &str, app_icon: &str) -> ResolvedAppIcon {
        self.resolve_rich(app_name, app_icon, None, None)
    }

    pub fn resolve_rich(
        &mut self,
        app_name: &str,
        app_icon: &str,
        desktop_entry: Option<&str>,
        image_path: Option<&str>,
    ) -> ResolvedAppIcon {
        let key = format!(
            "{}|{}|{}|{}",
            image_path.unwrap_or("").trim().to_lowercase(),
            app_icon.trim().to_lowercase(),
            desktop_entry.unwrap_or("").trim().to_lowercase(),
            app_name.trim().to_lowercase()
        );
        if let Some(entry) = self.cache.get(&key) {
            return entry.clone();
        }

        let pixbuf = image_path
            .and_then(|p| load_image_file(p, 44))
            .or_else(|| load_app_icon_pixbuf(app_icon, desktop_entry, app_name, 44));
        let accent_rgb = pixbuf
            .as_ref()
            .and_then(sample_pixbuf_rgb)
            .unwrap_or_else(|| fallback_palette_rgb(app_name));
        let surface = pixbuf.as_ref().and_then(pixbuf_to_surface);

        let resolved = ResolvedAppIcon {
            accent_rgb,
            pixbuf,
            surface,
        };
        if self.cache.len() >= 256 {
            self.cache.clear();
        }
        self.cache.insert(key, resolved.clone());
        resolved
    }

    pub fn load_art(&mut self, path: &str) -> Option<Pixbuf> {
        if let Some(cached) = self.art_cache.get(path) {
            return cached.clone();
        }
        let raw = path.strip_prefix("file://").unwrap_or(path);
        let pb = Pixbuf::from_file_at_scale(raw, 64, 64, true).ok();
        if self.art_cache.len() >= 4 {
            self.art_cache.clear();
        }
        self.art_cache.insert(path.to_string(), pb.clone());
        pb
    }
}

fn load_image_file(raw: &str, size: i32) -> Option<Pixbuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path = trimmed.strip_prefix("file://").unwrap_or(trimmed);
    if Path::new(path).is_file() {
        Pixbuf::from_file_at_scale(path, size, size, true).ok()
    } else {
        None
    }
}

fn load_app_icon_pixbuf(
    app_icon: &str,
    desktop_entry: Option<&str>,
    app_name: &str,
    size: i32,
) -> Option<Pixbuf> {
    let mut candidates = Vec::new();
    let icon_trim = app_icon.trim();
    if !icon_trim.is_empty() {
        candidates.push(icon_trim.to_string());
        candidates.push(icon_trim.to_lowercase());
    }
    if let Some(de) = desktop_entry {
        let de_trim = de.trim();
        if !de_trim.is_empty() {
            candidates.push(de_trim.to_string());
            candidates.push(de_trim.to_lowercase());
        }
    }
    let name_lower = app_name.trim().to_lowercase();
    if !name_lower.is_empty() {
        candidates.push(name_lower.clone());
        candidates.push(name_lower.replace(' ', "-"));
        candidates.push(format!("{name_lower}-client"));
    }

    let theme = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));

    for cand in candidates {
        let raw_path = cand.strip_prefix("file://").unwrap_or(&cand);
        if Path::new(raw_path).is_file()
            && let Ok(pb) = Pixbuf::from_file_at_scale(raw_path, size, size, true)
        {
            return Some(pb);
        }
        if let Some(ref icon_theme) = theme
            && icon_theme.has_icon(&cand)
        {
            let paintable = icon_theme.lookup_icon(
                &cand,
                &[],
                size,
                1,
                gtk::TextDirection::None,
                gtk::IconLookupFlags::empty(),
            );
            if let Some(file) = paintable.file()
                && let Some(path) = file.path()
                && let Ok(pb) = Pixbuf::from_file_at_scale(&path, size, size, true)
            {
                return Some(pb);
            }
        }
        // Fallback across installed icon themes (Papirus, WhiteSur, hicolor, pixmaps)
        // when the active GTK theme doesn't ship an icon for the app (e.g. Antigravity).
        if let Some(pb) = load_fallback_theme_icon(&cand, size) {
            return Some(pb);
        }
    }
    None
}

fn load_fallback_theme_icon(name: &str, size: i32) -> Option<Pixbuf> {
    if name.contains('/') || name.is_empty() {
        return None;
    }
    let home = std::env::var("HOME").ok();
    let mut paths = Vec::with_capacity(10);
    if let Some(ref h) = home {
        paths.push(format!(
            "{h}/.local/share/icons/hicolor/256x256/apps/{name}.png"
        ));
        paths.push(format!(
            "{h}/.local/share/icons/WhiteSur/apps/scalable/{name}.svg"
        ));
        paths.push(format!(
            "{h}/.local/share/icons/hicolor/scalable/apps/{name}.svg"
        ));
    }
    paths.push(format!("/usr/share/icons/Papirus/64x64/apps/{name}.svg"));
    paths.push(format!(
        "/usr/share/icons/WhiteSur/apps/scalable/{name}.svg"
    ));
    paths.push(format!("/usr/share/icons/hicolor/scalable/apps/{name}.svg"));
    paths.push(format!("/usr/share/icons/hicolor/128x128/apps/{name}.png"));
    paths.push(format!("/usr/share/icons/hicolor/64x64/apps/{name}.png"));
    paths.push(format!("/usr/share/pixmaps/{name}.svg"));
    paths.push(format!("/usr/share/pixmaps/{name}.png"));

    for p in paths {
        if Path::new(&p).is_file()
            && let Ok(pb) = Pixbuf::from_file_at_scale(&p, size, size, true)
        {
            return Some(pb);
        }
    }
    None
}

fn sample_pixbuf_rgb(pixbuf: &Pixbuf) -> Option<(f64, f64, f64)> {
    let channels = pixbuf.n_channels() as usize;
    let pixels = unsafe { pixbuf.pixels() };
    dominant_vibrant_rgb(pixels, channels)
}

fn fallback_palette_rgb(name: &str) -> (f64, f64, f64) {
    const PALETTE: [(f64, f64, f64); 6] = [
        (0.196, 0.843, 0.294), // Emerald
        (0.039, 0.518, 1.000), // Electric Blue
        (1.000, 0.624, 0.039), // Amber
        (1.000, 0.271, 0.227), // Coral Red
        (0.749, 0.353, 0.949), // Violet
        (0.251, 0.784, 0.878), // Cyan
    ];
    let hash = name.bytes().fold(0usize, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(b as usize)
    });
    PALETTE[hash % PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_vibrant_app_color_and_ignores_black_white_background() {
        let pixels: [u8; 16] = [
            0, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0x1d, 0xb9, 0x54, 255,
        ];
        let (r, g, b) = dominant_vibrant_rgb(&pixels, 4).expect("color extracted");
        assert!(g > r && g > b);
        assert!((g - (0xb9 as f64 / 255.0)).abs() < 0.02);
    }
}
