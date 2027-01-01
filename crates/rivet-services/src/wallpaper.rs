use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WallpaperEntry {
    pub path: PathBuf,
    pub name: String,
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "avif"];

/// Recursively discovers wallpapers in `~/Pictures/Wallpapers`, `~/Wallpapers`,
/// and `~/.local/share/wallpapers`.
pub fn discover_wallpapers() -> Vec<WallpaperEntry> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        dirs.push(h.join("Pictures/Wallpapers"));
        dirs.push(h.join("Wallpapers"));
        dirs.push(h.join(".local/share/wallpapers"));
    }
    discover_wallpapers_in(&dirs)
}

pub fn discover_wallpapers_in(dirs: &[PathBuf]) -> Vec<WallpaperEntry> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        walk_images(dir, &mut seen, &mut out);
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn walk_images(dir: &Path, seen: &mut HashSet<PathBuf>, out: &mut Vec<WallpaperEntry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_images(&path, seen, out);
        } else if path.is_file() && is_image_file(&path) && seen.insert(path.clone()) {
            let name = pretty_wallpaper_name(&path);
            out.push(WallpaperEntry { path, name });
        }
    }
}

fn is_image_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|ext| IMAGE_EXTS.contains(&ext.as_str()))
}

pub fn pretty_wallpaper_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Wallpaper");
    stem.replace(['_', '-'], " ")
}

/// Parses `awww query` output for the currently displayed wallpaper path.
pub fn parse_awww_query(output: &str) -> Option<PathBuf> {
    for line in output.lines() {
        if let Some(idx) = line.find("image:") {
            let path_str = line[idx + "image:".len()..].trim();
            if !path_str.is_empty() {
                return Some(PathBuf::from(path_str));
            }
        }
    }
    None
}

pub fn query_current_wallpaper() -> Option<PathBuf> {
    let out = Command::new("awww").arg("query").output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_awww_query(&String::from_utf8_lossy(&out.stdout))
}

/// Parses connected monitor output names (e.g. `eDP-1`, `DP-1`) from `awww query`.
pub fn parse_awww_outputs(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        let Some((head, _)) = trimmed.split_once(':') else {
            continue;
        };
        let name = head
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim()
            .to_string();
        if !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// Lists active Wayland monitor output names for per-monitor wallpaper targeting.
pub fn list_wallpaper_outputs() -> Vec<String> {
    if let Ok(out) = Command::new("awww").arg("query").output()
        && out.status.success()
    {
        let parsed = parse_awww_outputs(&String::from_utf8_lossy(&out.stdout));
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Ok(out) = Command::new("hyprctl").args(["monitors", "-j"]).output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(arr) = val.as_array()
    {
        let mut names = Vec::new();
        for m in arr {
            if let Some(name) = m.get("name").and_then(|v| v.as_str())
                && !name.is_empty()
                && !names.contains(&name.to_string())
            {
                names.push(name.to_string());
            }
        }
        return names;
    }
    Vec::new()
}

/// Applies the selected wallpaper asynchronously via `awww img` (falling back to `hyprpaper`).
pub fn apply_wallpaper(path: &Path) {
    apply_wallpaper_on_output(path, None);
}

/// Applies the selected wallpaper on all displays (`output = None`) or a specific monitor (`Some("DP-1")`).
pub fn apply_wallpaper_on_output(path: &Path, output: Option<&str>) {
    let path_str = path.to_string_lossy().into_owned();
    let target_output = output.map(str::to_string);
    std::thread::spawn(move || {
        // Clear any legacy static wallpaper layer (e.g. `skwd-wall-still`) stacked above `awww-daemon`.
        let _ = Command::new("pkill")
            .args(["-x", "skwd-wall-still"])
            .status();
        let run_awww = || {
            let mut cmd = Command::new("awww");
            cmd.arg("img");
            if let Some(ref out_name) = target_output {
                cmd.args(["-o", out_name]);
            }
            cmd.args([
                &path_str,
                "--transition-type",
                "grow",
                "--transition-fps",
                "60",
                "--transition-duration",
                "0.55",
            ])
            .status()
            .is_ok_and(|s| s.success())
        };
        let mut ok = run_awww();
        if !ok {
            // Auto-start `awww-daemon` if it isn't running yet, then retry once.
            let _ = Command::new("awww-daemon")
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            std::thread::sleep(std::time::Duration::from_millis(350));
            ok = run_awww();
        }
        if !ok {
            let _ = Command::new("/usr/bin/hyprctl")
                .args(["hyprpaper", "preload", &path_str])
                .status();
            let spec = match target_output {
                Some(ref out_name) => format!("{out_name},{path_str}"),
                None => format!(",{path_str}"),
            };
            let _ = Command::new("/usr/bin/hyprctl")
                .args(["hyprpaper", "wallpaper", &spec])
                .status();
        }
        sync_sddm_wallpaper(Path::new(&path_str));
    });
}

/// Best-effort atomic sync of the active wallpaper into `/usr/share/sddm/themes/rivet`
/// (when writable by the current user) so the SDDM login screen always matches the desktop.
pub fn sync_sddm_wallpaper(src: &Path) {
    let theme_dir = Path::new("/usr/share/sddm/themes/rivet");
    let _ = sync_sddm_wallpaper_in_dir(src, theme_dir);
}

fn sync_sddm_wallpaper_in_dir(src: &Path, theme_dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SDDM_SYNC_LOCK: Mutex<()> = Mutex::new(());
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    if !src.is_file() || !theme_dir.is_dir() {
        return Ok(());
    }
    let _guard = SDDM_SYNC_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp"))
        .unwrap_or_else(|| "png".to_string());
    let bg_filename = format!("background.{ext}");
    let bg_dest = theme_dir.join(&bg_filename);

    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let bg_tmp = theme_dir.join(format!(".{bg_filename}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = std::fs::copy(src, &bg_tmp) {
        let _ = std::fs::remove_file(&bg_tmp);
        return Err(e);
    }
    let _ = std::fs::set_permissions(&bg_tmp, std::fs::Permissions::from_mode(0o644));
    if let Err(e) = std::fs::rename(&bg_tmp, &bg_dest) {
        let _ = std::fs::remove_file(&bg_tmp);
        return Err(e);
    }

    let conf_path = theme_dir.join("theme.conf");
    let existing = std::fs::read_to_string(&conf_path).unwrap_or_default();
    let mut found = false;
    let mut out_lines: Vec<String> = existing
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("background=") {
                found = true;
                format!("background={bg_filename}")
            } else {
                line.to_string()
            }
        })
        .collect();
    if !found {
        if out_lines.is_empty() {
            out_lines.push("[General]".to_string());
        }
        out_lines.push(format!("background={bg_filename}"));
    }
    let mut conf_body = out_lines.join("\n");
    conf_body.push('\n');

    let conf_tmp = theme_dir.join(format!(".theme.conf.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = std::fs::write(&conf_tmp, conf_body) {
        let _ = std::fs::remove_file(&conf_tmp);
        return Err(e);
    }
    let _ = std::fs::set_permissions(&conf_tmp, std::fs::Permissions::from_mode(0o644));
    if let Err(e) = std::fs::rename(&conf_tmp, &conf_path) {
        let _ = std::fs::remove_file(&conf_tmp);
        return Err(e);
    }
    Ok(())
}

/// Restores the persisted wallpaper on shell startup, retrying until `awww-daemon` is ready.
/// Skips re-applying if `awww` is already displaying the exact same wallpaper.
pub fn restore_wallpaper_on_startup(path: &Path) {
    if !path.exists() {
        return;
    }
    let path_buf = path.to_path_buf();
    let path_str = path.to_string_lossy().into_owned();
    std::thread::spawn(move || {
        let _ = Command::new("pkill")
            .args(["-x", "skwd-wall-still"])
            .status();

        // Wait up to ~5s for `awww-daemon` to initialize its Wayland socket on cold boot.
        for attempt in 0..16 {
            if let Some(current) = query_current_wallpaper()
                && current == path_buf
            {
                return;
            }
            let ok = Command::new("awww")
                .args([
                    "img",
                    &path_str,
                    "--transition-type",
                    "fade",
                    "--transition-fps",
                    "60",
                    "--transition-duration",
                    "0.35",
                ])
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                return;
            }
            if attempt == 2 {
                // Ensure `awww-daemon` is running if Hyprland hasn't spawned it yet.
                let _ = Command::new("awww-daemon")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }

        // Final fallback to hyprpaper if `awww` is unavailable.
        let _ = Command::new("/usr/bin/hyprctl")
            .args(["hyprpaper", "preload", &path_str])
            .status();
        let _ = Command::new("/usr/bin/hyprctl")
            .args(["hyprpaper", "wallpaper", &format!(",{path_str}")])
            .status();
    });
}

/// Extracts up to `count` distinct, vibrant representative RGB colors from raw image bytes.
/// Uses 18 hue buckets weighted by saturation & luminance, ensuring visually distinct swatches.
pub fn extract_palette_from_rgb(pixels: &[u8], channels: usize, count: usize) -> Vec<[u8; 3]> {
    if channels < 3 || pixels.len() < channels || count == 0 {
        return Vec::new();
    }

    // 18 hue buckets (20 deg each): (sum_r, sum_g, sum_b, total_weight)
    let mut buckets = [(0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64); 18];
    let mut neutral = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

    // Sample stride keeps palette extraction < 0.3 ms even on unscaled buffers.
    let stride = (pixels.len() / channels / 2048).max(1);
    for (i, px) in pixels.chunks_exact(channels).enumerate() {
        if !i.is_multiple_of(stride) {
            continue;
        }
        if channels >= 4 && px[3] < 96 {
            continue;
        }
        let r = px[0] as f64 / 255.0;
        let g = px[1] as f64 / 255.0;
        let b = px[2] as f64 / 255.0;
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let delta = max - min;

        if max < 0.12 {
            continue;
        }
        let sat = if max > 0.0 { delta / max } else { 0.0 };
        if sat < 0.16 || delta < 0.10 {
            let w = 0.25 + 0.5 * max;
            neutral.0 += r * w;
            neutral.1 += g * w;
            neutral.2 += b * w;
            neutral.3 += w;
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
        let weight = sat.powf(1.4) * (0.35 + 0.65 * max);
        buckets[idx].0 += r * weight;
        buckets[idx].1 += g * weight;
        buckets[idx].2 += b * weight;
        buckets[idx].3 += weight;
    }

    let mut ranked: Vec<(usize, [u8; 3], f64)> = buckets
        .iter()
        .enumerate()
        .filter(|(_, b)| b.3 > 0.0)
        .map(|(idx, b)| {
            let rgb = [
                ((b.0 / b.3) * 255.0).round().clamp(0.0, 255.0) as u8,
                ((b.1 / b.3) * 255.0).round().clamp(0.0, 255.0) as u8,
                ((b.2 / b.3) * 255.0).round().clamp(0.0, 255.0) as u8,
            ];
            (idx, rgb, b.3)
        })
        .collect();
    ranked.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

    // Pick hue-separated buckets first so swatches are visually diverse.
    let mut chosen_buckets: Vec<usize> = Vec::with_capacity(count);
    let mut palette: Vec<[u8; 3]> = Vec::with_capacity(count);
    for &(idx, rgb, _) in &ranked {
        if palette.len() >= count {
            break;
        }
        let too_close = chosen_buckets.iter().any(|&c| {
            let diff = idx.abs_diff(c);
            diff.min(18 - diff) <= 1
        });
        if !too_close {
            chosen_buckets.push(idx);
            palette.push(rgb);
        }
    }
    // Fill remaining slots from next-best buckets if needed.
    for &(idx, rgb, _) in &ranked {
        if palette.len() >= count {
            break;
        }
        if !chosen_buckets.contains(&idx) {
            chosen_buckets.push(idx);
            palette.push(rgb);
        }
    }
    if palette.len() < count && neutral.3 > 0.0 {
        palette.push([
            ((neutral.0 / neutral.3) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((neutral.1 / neutral.3) * 255.0).round().clamp(0.0, 255.0) as u8,
            ((neutral.2 / neutral.3) * 255.0).round().clamp(0.0, 255.0) as u8,
        ]);
    }
    if palette.is_empty() {
        palette.push([235, 235, 240]);
    }
    palette
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_awww_query_output() {
        let raw = ": eDP-1: 1920x1080, scale: 1, currently displaying: image: /home/u/wall.jpeg\n";
        assert_eq!(
            parse_awww_query(raw),
            Some(PathBuf::from("/home/u/wall.jpeg"))
        );
    }

    #[test]
    fn extracts_multiple_distinct_vibrant_swatches() {
        // Synthetic image with strong emerald, electric blue, and amber regions.
        let mut pixels = Vec::new();
        for _ in 0..40 {
            pixels.extend_from_slice(&[30, 210, 90, 255]);
        }
        for _ in 0..30 {
            pixels.extend_from_slice(&[20, 120, 245, 255]);
        }
        for _ in 0..20 {
            pixels.extend_from_slice(&[245, 160, 20, 255]);
        }
        let pal = extract_palette_from_rgb(&pixels, 4, 5);
        assert_eq!(pal.len(), 3);
        // Dominant swatch is emerald (green channel highest).
        assert!(pal[0][1] > pal[0][0] && pal[0][1] > pal[0][2]);
    }

    #[test]
    fn sync_sddm_wallpaper_in_dir_updates_image_and_theme_conf() {
        let base =
            std::env::temp_dir().join(format!("rivet-sddm-sync-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let src = base.join("sample.webp");
        std::fs::write(&src, b"fake-webp-bytes").unwrap();
        let theme_dir = base.join("theme");
        std::fs::create_dir_all(&theme_dir).unwrap();
        std::fs::write(
            theme_dir.join("theme.conf"),
            "[General]\nbackground=background.jpg\navatar=avatar.png\n",
        )
        .unwrap();

        sync_sddm_wallpaper_in_dir(&src, &theme_dir).unwrap();

        assert_eq!(
            std::fs::read(theme_dir.join("background.webp")).unwrap(),
            b"fake-webp-bytes"
        );
        let conf = std::fs::read_to_string(theme_dir.join("theme.conf")).unwrap();
        assert!(conf.contains("background=background.webp"));
        assert!(conf.contains("avatar=avatar.png"));

        let _ = std::fs::remove_dir_all(&base);
    }
}
