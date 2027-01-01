//! System, Hardware & Hyprland backend for Rivet Settings.
//! Reads live OS/hardware state and persists Hyprland changes directly into
//! `~/.config/hypr/hyprland.lua` while applying them immediately via `/usr/bin/hyprctl`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct HyprState {
    pub monitor_output: String,
    pub monitor_mode: String,
    pub monitor_scale: f64,
    pub available_modes: Vec<String>,
    pub sensitivity: f64,
    pub natural_scroll: bool,
    pub tap_to_click: bool,
    pub follow_mouse: i32,
    pub kb_layout: String,
    pub kb_options: String,
    pub gaps_in: i32,
    pub gaps_out: i32,
    pub rounding: i32,
    pub blur_enabled: bool,
    pub shadow_enabled: bool,
    pub animations_enabled: bool,
}

impl Default for HyprState {
    fn default() -> Self {
        Self {
            monitor_output: "eDP-1".to_string(),
            monitor_mode: "1920x1080@60.02".to_string(),
            monitor_scale: 1.0,
            available_modes: vec![
                "1920x1080@60.02".to_string(),
                "1920x1080@60".to_string(),
                "1600x900@60".to_string(),
                "1280x720@60".to_string(),
            ],
            sensitivity: 0.0,
            natural_scroll: true,
            tap_to_click: true,
            follow_mouse: 2,
            kb_layout: "us".to_string(),
            kb_options: String::new(),
            gaps_in: 6,
            gaps_out: 16,
            rounding: 18,
            blur_enabled: true,
            shadow_enabled: true,
            animations_enabled: true,
        }
    }
}

pub fn hyprland_lua_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config/hypr/hyprland.lua"))
}

pub fn load_hypr_state() -> HyprState {
    let mut st = HyprState::default();

    if let Ok(out) = Command::new("/usr/bin/hyprctl")
        .args(["monitors", "-j"])
        .output()
        && out.status.success()
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        && let Some(first) = val.as_array().and_then(|a| a.first())
    {
        if let Some(name) = first.get("name").and_then(|v| v.as_str()) {
            st.monitor_output = name.to_string();
        }
        if let (Some(w), Some(h), Some(rr)) = (
            first.get("width").and_then(|v| v.as_i64()),
            first.get("height").and_then(|v| v.as_i64()),
            first.get("refreshRate").and_then(|v| v.as_f64()),
        ) {
            st.monitor_mode = format!("{w}x{h}@{rr:.2}");
        }
        if let Some(scale) = first.get("scale").and_then(|v| v.as_f64()) {
            st.monitor_scale = scale;
        }
        if let Some(modes) = first.get("availableModes").and_then(|v| v.as_array()) {
            let mut list: Vec<String> = modes
                .iter()
                .filter_map(|m| m.as_str())
                .map(|m| m.trim_end_matches("Hz").to_string())
                .collect();
            if !list.is_empty() {
                if !list.contains(&st.monitor_mode) {
                    list.insert(0, st.monitor_mode.clone());
                }
                st.available_modes = list;
            }
        }
    }

    if let Some(path) = hyprland_lua_path()
        && let Ok(raw) = fs::read_to_string(&path)
    {
        if let Some(v) = extract_lua_number(&raw, "sensitivity") {
            st.sensitivity = v;
        }
        if let Some(v) = extract_lua_bool(&raw, "natural_scroll") {
            st.natural_scroll = v;
        }
        if let Some(v) = extract_lua_bool(&raw, "tap_to_click") {
            st.tap_to_click = v;
        }
        if let Some(v) = extract_lua_number(&raw, "follow_mouse") {
            st.follow_mouse = v as i32;
        }
        if let Some(v) = extract_lua_string(&raw, "kb_layout") {
            st.kb_layout = v;
        }
        if let Some(v) = extract_lua_string(&raw, "kb_options") {
            st.kb_options = v;
        }
        if let Some(v) = extract_lua_number(&raw, "gaps_in") {
            st.gaps_in = v as i32;
        }
        if let Some(v) = extract_lua_number(&raw, "gaps_out") {
            st.gaps_out = v as i32;
        }
        if let Some(after_deco) = raw.find("decoration = {")
            && let Some(v) = extract_lua_number(&raw[after_deco..], "rounding")
        {
            st.rounding = v as i32;
        } else if let Some(v) = extract_lua_number(&raw, "rounding") {
            st.rounding = v as i32;
        }
    }

    st
}

fn extract_lua_number(src: &str, key: &str) -> Option<f64> {
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(val_part) = rest.strip_prefix('=') {
                let raw_val = val_part.trim().split(',').next().unwrap_or("").trim();
                let raw_val = raw_val.split("--").next().unwrap_or("").trim();
                if let Ok(n) = raw_val.parse::<f64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

fn extract_lua_bool(src: &str, key: &str) -> Option<bool> {
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(val_part) = rest.strip_prefix('=') {
                let raw_val = val_part.split([',', '-']).next().unwrap_or("").trim();
                if raw_val == "true" {
                    return Some(true);
                }
                if raw_val == "false" {
                    return Some(false);
                }
            }
        }
    }
    None
}

fn extract_lua_string(src: &str, key: &str) -> Option<String> {
    for line in src.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("--") {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(key) {
            let rest = rest.trim_start();
            if let Some(val_part) = rest.strip_prefix('=') {
                let v = val_part.trim();
                if let Some(start) = v.find('"') {
                    let after = &v[start + 1..];
                    if let Some(end) = after.find('"') {
                        return Some(after[..end].to_string());
                    }
                }
            }
        }
    }
    None
}

pub fn update_hyprland_lua_key(key: &str, formatted_value: &str) {
    let Some(path) = hyprland_lua_path() else {
        return;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let mut replaced = false;
    let mut out_lines = Vec::new();
    for line in raw.lines() {
        if !replaced {
            let trimmed = line.trim_start();
            if !trimmed.starts_with("--")
                && let Some(rest) = trimmed.strip_prefix(key)
                && rest.trim_start().starts_with('=')
            {
                let indent = &line[..line.len() - trimmed.len()];
                out_lines.push(format!("{indent}{key} = {formatted_value},"));
                replaced = true;
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    if replaced {
        let mut body = out_lines.join("\n");
        body.push('\n');
        let _ = fs::write(&path, body);
    }
}

pub fn update_hyprland_local_var(var_name: &str, value: &str) {
    let Some(path) = hyprland_lua_path() else {
        return;
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let prefix = format!("local {var_name}");
    let mut replaced = false;
    let mut out_lines = Vec::new();
    for line in raw.lines() {
        if !replaced && line.trim_start().starts_with(&prefix) && line.contains('=') {
            out_lines.push(format!("local {var_name} = \"{value}\""));
            replaced = true;
            continue;
        }
        out_lines.push(line.to_string());
    }
    if replaced {
        let mut body = out_lines.join("\n");
        body.push('\n');
        let _ = fs::write(&path, body);
    }
}

pub fn hyprctl_keyword(key: &str, value: &str) {
    if key == "monitor" || !key.contains(':') {
        let _ = Command::new("/usr/bin/hyprctl")
            .args(["reload", "config-only"])
            .spawn();
        return;
    }

    let lua_val = match value.trim() {
        "true" => "true".to_string(),
        "false" => "false".to_string(),
        v if v.parse::<f64>().is_ok() => v.to_string(),
        v => {
            let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{escaped}\"")
        }
    };

    let segments: Vec<String> = key
        .split(':')
        .map(|s| s.replace('-', "_"))
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty() {
        return;
    }

    let mut expr = lua_val;
    for seg in segments.into_iter().rev() {
        expr = format!("{{ {seg} = {expr} }}");
    }
    let lua_expr = format!("hl.config({expr})");
    let _ = Command::new("/usr/bin/hyprctl")
        .args(["eval", &lua_expr])
        .spawn();
}

pub fn apply_monitor(output: &str, mode: &str, scale: f64) {
    let spec = format!("{output},{mode},0x0,{scale:.2}");
    hyprctl_keyword("monitor", &spec);
    update_hyprland_lua_key("mode", &format!("\"{mode}\""));
    update_hyprland_lua_key("scale", &format!("{scale:.2}"));
}

pub fn apply_mouse_sensitivity(val: f64) {
    hyprctl_keyword("input:sensitivity", &format!("{val:.2}"));
    update_hyprland_lua_key("sensitivity", &format!("{val:.2}"));
}

pub fn apply_natural_scroll(enabled: bool) {
    hyprctl_keyword(
        "input:touchpad:natural_scroll",
        if enabled { "true" } else { "false" },
    );
    update_hyprland_lua_key("natural_scroll", if enabled { "true" } else { "false" });
}

pub fn apply_tap_to_click(enabled: bool) {
    hyprctl_keyword(
        "input:touchpad:tap-to-click",
        if enabled { "true" } else { "false" },
    );
    update_hyprland_lua_key("tap_to_click", if enabled { "true" } else { "false" });
}

pub fn apply_follow_mouse(mode: i32) {
    hyprctl_keyword("input:follow_mouse", &mode.to_string());
    update_hyprland_lua_key("follow_mouse", &mode.to_string());
}

pub fn apply_kb_layout(layout: &str) {
    hyprctl_keyword("input:kb_layout", layout);
    update_hyprland_lua_key("kb_layout", &format!("\"{layout}\""));
}

pub fn apply_kb_options(opts: &str) {
    hyprctl_keyword("input:kb_options", opts);
    update_hyprland_lua_key("kb_options", &format!("\"{opts}\""));
}

pub fn apply_kb_repeat(rate: i32, delay: i32) {
    hyprctl_keyword("input:repeat_rate", &rate.to_string());
    hyprctl_keyword("input:repeat_delay", &delay.to_string());
}

pub fn apply_gaps_in(v: i32) {
    hyprctl_keyword("general:gaps_in", &v.to_string());
    update_hyprland_lua_key("gaps_in", &v.to_string());
}

pub fn apply_gaps_out(v: i32) {
    hyprctl_keyword("general:gaps_out", &v.to_string());
    update_hyprland_lua_key("gaps_out", &v.to_string());
}

pub fn apply_rounding(v: i32) {
    hyprctl_keyword("decoration:rounding", &v.to_string());
    update_hyprland_lua_key("rounding", &v.to_string());
}

pub fn apply_blur(enabled: bool) {
    hyprctl_keyword(
        "decoration:blur:enabled",
        if enabled { "true" } else { "false" },
    );
}

pub fn apply_shadows(enabled: bool) {
    hyprctl_keyword(
        "decoration:shadow:enabled",
        if enabled { "true" } else { "false" },
    );
}

pub fn apply_hypr_animations(enabled: bool) {
    hyprctl_keyword("animations:enabled", if enabled { "true" } else { "false" });
}

/// Applies Hyprland 0.57.2 GPU border-only optical refraction (`BLUR_ACRYLIC`) live
/// and persists key lens parameters in `~/.config/hypr/hyprland.lua`.
pub fn apply_liquid_glass_compositor(
    preset: rivet_core::config::GlassMaterialPreset,
    refraction_scale: f64,
    specular_scale: f64,
    thickness_px: f64,
) {
    use rivet_core::config::GlassMaterialPreset;
    let refr_mul = refraction_scale.clamp(0.0, 1.6);
    let _spec_mul = specular_scale.clamp(0.2, 1.6);
    let (base_refr, base_clarity, blur_size, blur_passes, aberration, tint) = match preset {
        GlassMaterialPreset::Clear => (38.0, 0.99, 2, 1, 0.036, "rgba(ffffff00)"),
        GlassMaterialPreset::Balanced => (32.0, 0.84, 2, 1, 0.028, "rgba(ffffff04)"),
        GlassMaterialPreset::Frosted => (22.0, 0.45, 4, 2, 0.014, "rgba(ffffff08)"),
    };
    let refraction = (base_refr * refr_mul).clamp(0.0, 48.0);
    // Curved refraction border width depends directly on shell glass thickness.
    let bulb = thickness_px.clamp(6.0, 44.0);
    let clarity = base_clarity;

    // Hyprland 0.57.2 Lua mode accepts `hyprctl eval 'hl.config(...)'` for live updates.
    // Keep `new_optimizations = false` so popups refract parent window content cleanly,
    // and `popups_ignorealpha = 0.10` strictly below `Clear` menu alpha (`0.14`).
    let lua_expr = format!(
        "hl.config({{ decoration = {{ blur = {{ variant = 8, size = {blur_size}, passes = {blur_passes}, ignore_opacity = true, new_optimizations = false, contrast = 1.06, brightness = 1.04, vibrancy = 0.48, vibrancy_darkness = 0.0, popups = true, popups_ignorealpha = 0.10, acrylic = {{ refraction = {refraction:.1}, bulb = {bulb:.1}, clarity = {clarity:.2}, aberration = {aberration:.3}, tint = \"{tint}\" }} }} }} }})"
    );
    let _ = Command::new("/usr/bin/hyprctl")
        .args(["eval", &lua_expr])
        .spawn();

    update_hyprland_lua_key("size", &blur_size.to_string());
    update_hyprland_lua_key("passes", &blur_passes.to_string());
    update_hyprland_lua_key("popups_ignorealpha", "0.10");
    update_hyprland_lua_key("refraction", &format!("{refraction:.1}"));
    update_hyprland_lua_key("bulb", &format!("{bulb:.1}"));
    update_hyprland_lua_key("clarity", &format!("{clarity:.2}"));
    update_hyprland_lua_key("aberration", &format!("{aberration:.3}"));
}

pub fn apply_touch_transform(transform: u8) {
    hyprctl_keyword("input:touchdevice:transform", &transform.min(3).to_string());
}

/// Reads the raw uncalibrated pitch angle from `accel_3d` for one-click 90° calibration.
pub fn read_live_hinge_raw_deg() -> Option<f64> {
    let entries = fs::read_dir("/sys/bus/iio/devices").ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if fs::read_to_string(p.join("name")).ok()?.trim() == "accel_3d" {
            let scale: f64 = fs::read_to_string(p.join("in_accel_scale"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0.000009806);
            let y: f64 = fs::read_to_string(p.join("in_accel_y_raw"))
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()?
                * scale;
            let z: f64 = fs::read_to_string(p.join("in_accel_z_raw"))
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()?
                * scale;
            let mut deg = 90.0 + (-z).atan2(-y).to_degrees();
            if deg < 0.0 {
                deg += 360.0;
            }
            return Some(deg);
        }
    }
    None
}

/// Lists installed system font families via `fc-list`.
pub fn list_system_fonts() -> Vec<String> {
    let mut set = BTreeSet::new();
    for preferred in [
        "Inter",
        "Inter Display",
        "JetBrains Mono",
        "Noto Sans",
        "Cantarell",
        "IBM Plex Sans",
        "DejaVu Sans",
        "Monospace",
    ] {
        set.insert(preferred.to_string());
    }
    if let Ok(out) = Command::new("fc-list").args([":", "family"]).output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            for fam in line.split(',') {
                let clean = fam.trim();
                if !clean.is_empty() && clean.len() <= 40 && !clean.starts_with('.') {
                    set.insert(clean.to_string());
                }
            }
        }
    }
    set.into_iter().collect()
}

// ── AUDIO (PIPEWIRE / WPCTL) ──────────────────────────────────────────────
#[derive(Clone, Debug)]
pub struct AudioDevice {
    pub id: String,
    pub label: String,
    pub is_default: bool,
}

/// Parses `wpctl status` for Sinks (`is_sink = true`) or Sources (`is_sink = false`).
pub fn list_audio_devices(is_sink: bool) -> Vec<AudioDevice> {
    let mut devices = Vec::new();
    let Ok(out) = Command::new("wpctl").arg("status").output() else {
        return devices;
    };
    if !out.status.success() {
        return devices;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let target_header = if is_sink { "Sinks:" } else { "Sources:" };
    let mut in_audio = false;
    let mut in_section = false;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed == "Audio" {
            in_audio = true;
            continue;
        }
        if in_audio && (trimmed == "Video" || trimmed == "Settings") {
            break;
        }
        if !in_audio {
            continue;
        }
        if trimmed.contains(target_header) {
            in_section = true;
            continue;
        }
        if in_section {
            // Stop at next sub-header or blank tree separator
            if trimmed.ends_with(':') || trimmed == "│" || trimmed.is_empty() {
                break;
            }
            let cleaned = trimmed.trim_start_matches(['│', '├', '└', '─', ' ']);
            let is_default = cleaned.starts_with('*');
            let body = cleaned.trim_start_matches('*').trim();
            if let Some((id_part, rest)) = body.split_once('.') {
                let id = id_part.trim();
                if id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty() {
                    let label = rest.split('[').next().unwrap_or(rest).trim();
                    devices.push(AudioDevice {
                        id: id.to_string(),
                        label: label.to_string(),
                        is_default,
                    });
                }
            }
        }
    }
    devices
}

pub fn set_default_audio_device(id: &str) {
    let _ = Command::new("wpctl").args(["set-default", id]).spawn();
}

pub fn get_wpctl_volume(target: &str) -> (f64, bool) {
    if let Ok(out) = Command::new("wpctl").args(["get-volume", target]).output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout);
        let muted = s.contains("MUTED");
        let vol = s
            .split_whitespace()
            .nth(1)
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.5);
        return ((vol * 100.0).clamp(0.0, 150.0), muted);
    }
    (50.0, false)
}

pub fn set_wpctl_volume(target: &str, pct: f64) {
    let arg = format!("{}%", pct.round() as i32);
    let _ = Command::new("wpctl")
        .args(["set-volume", "-l", "1.5", target, &arg])
        .spawn();
}

pub fn toggle_wpctl_mute(target: &str) {
    let _ = Command::new("wpctl")
        .args(["set-mute", target, "toggle"])
        .spawn();
}

pub fn get_brightness_pct() -> f64 {
    if let Ok(out) = Command::new("brightnessctl").args(["-m"]).output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout);
        if let Some(pct) = s.split(',').nth(3)
            && let Ok(v) = pct.trim_end_matches('%').parse::<f64>()
        {
            return v.clamp(1.0, 100.0);
        }
    }
    65.0
}

pub fn set_brightness_pct(pct: f64) {
    let arg = format!("{}%", pct.round().clamp(1.0, 100.0) as i32);
    let _ = Command::new("brightnessctl").args(["set", &arg]).spawn();
}

pub fn set_night_light(enabled: bool, kelvin: u32) {
    let _ = Command::new("pkill").args(["-x", "hyprsunset"]).status();
    if enabled {
        let _ = Command::new("hyprsunset")
            .args(["-t", &kelvin.clamp(2200, 6000).to_string()])
            .spawn();
    }
}

// ── NETWORK & BLUETOOTH ───────────────────────────────────────────────────
pub fn get_wifi_enabled() -> bool {
    Command::new("nmcli")
        .args(["radio", "wifi"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "enabled")
        .unwrap_or(false)
}

pub fn set_wifi_enabled(on: bool) {
    let _ = Command::new("nmcli")
        .args(["radio", "wifi", if on { "on" } else { "off" }])
        .spawn();
}

pub fn get_active_wifi_info() -> (String, String) {
    let ssid = Command::new("nmcli")
        .args(["-t", "-f", "ACTIVE,SSID", "dev", "wifi"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.starts_with("yes:"))
                .map(|l| l.trim_start_matches("yes:").to_string())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Not connected".to_string());

    let ip = Command::new("nmcli")
        .args(["-t", "-f", "IP4.ADDRESS", "dev", "show"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.starts_with("IP4.ADDRESS") && !l.contains("127.0.0.1"))
                .and_then(|l| l.split(':').nth(1))
                .map(|v| v.split('/').next().unwrap_or(v).trim().to_string())
        })
        .unwrap_or_else(|| "—".to_string());

    (ssid, ip)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: u8,
    pub security: String,
    pub active: bool,
    pub saved: bool,
}

impl WifiNetwork {
    pub fn is_secured(&self) -> bool {
        let s = self.security.trim();
        !s.is_empty() && s != "--"
    }
}

fn split_nmcli_terse(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek()
                && (next == ':' || next == '\\')
            {
                cur.push(chars.next().unwrap());
                continue;
            }
            cur.push(c);
        } else if c == ':' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

pub fn list_saved_wifi_ssids() -> std::collections::HashSet<String> {
    let mut saved = std::collections::HashSet::new();
    let Ok(out) = Command::new("nmcli")
        .args(["-t", "-f", "NAME,TYPE", "connection", "show"])
        .output()
    else {
        return saved;
    };
    if !out.status.success() {
        return saved;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let fields = split_nmcli_terse(line);
        if fields.len() >= 2 && fields[1] == "802-11-wireless" && !fields[0].is_empty() {
            saved.insert(fields[0].clone());
        }
    }
    saved
}

pub fn scan_wifi_networks(rescan: bool) -> Vec<WifiNetwork> {
    if rescan {
        let _ = Command::new("nmcli")
            .args(["dev", "wifi", "rescan"])
            .output();
    }
    let saved = list_saved_wifi_ssids();
    let Ok(out) = Command::new("nmcli")
        .args([
            "-t",
            "-f",
            "ACTIVE,SSID,SIGNAL,SECURITY",
            "dev",
            "wifi",
            "list",
        ])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let mut by_ssid: std::collections::HashMap<String, WifiNetwork> =
        std::collections::HashMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let fields = split_nmcli_terse(line);
        if fields.len() < 4 {
            continue;
        }
        let active = fields[0] == "yes";
        let ssid = fields[1].trim().to_string();
        if ssid.is_empty() {
            continue;
        }
        let signal = fields[2].trim().parse::<u8>().unwrap_or(0).min(100);
        let security = fields[3].trim().to_string();
        let is_saved = saved.contains(&ssid);

        by_ssid
            .entry(ssid.clone())
            .and_modify(|existing| {
                existing.active |= active;
                existing.saved |= is_saved;
                if signal > existing.signal {
                    existing.signal = signal;
                    existing.security = security.clone();
                }
            })
            .or_insert(WifiNetwork {
                ssid,
                signal,
                security,
                active,
                saved: is_saved,
            });
    }

    let mut nets: Vec<WifiNetwork> = by_ssid.into_values().collect();
    nets.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then_with(|| b.saved.cmp(&a.saved))
            .then_with(|| b.signal.cmp(&a.signal))
            .then_with(|| a.ssid.to_lowercase().cmp(&b.ssid.to_lowercase()))
    });
    nets
}

pub fn connect_wifi(ssid: &str, password: Option<&str>, hidden: bool) -> Result<String, String> {
    let ssid = ssid.trim();
    if ssid.is_empty() {
        return Err("Network name cannot be empty".into());
    }

    if password.is_none() && !hidden {
        let saved = list_saved_wifi_ssids();
        if saved.contains(ssid) {
            let out = Command::new("nmcli")
                .args(["connection", "up", "id", ssid])
                .output()
                .map_err(|e| format!("Failed to run nmcli: {e}"))?;
            if out.status.success() {
                return Ok(format!("Connected to {ssid}"));
            }
        }
    }

    let mut cmd = Command::new("nmcli");
    cmd.args(["dev", "wifi", "connect", ssid]);
    if let Some(pw) = password.filter(|p| !p.is_empty()) {
        cmd.args(["password", pw]);
    }
    if hidden {
        cmd.args(["hidden", "yes"]);
    }

    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run nmcli: {e}"))?;
    if out.status.success() {
        Ok(format!("Connected to {ssid}"))
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        Err(if detail.is_empty() {
            format!("Could not connect to {ssid}")
        } else {
            detail
        })
    }
}

pub fn disconnect_wifi(ssid: &str) -> Result<String, String> {
    let out = Command::new("nmcli")
        .args(["connection", "down", "id", ssid])
        .output()
        .map_err(|e| format!("Failed to run nmcli: {e}"))?;
    if out.status.success() {
        Ok(format!("Disconnected from {ssid}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("Could not disconnect {ssid}")
        } else {
            err
        })
    }
}

pub fn forget_wifi(ssid: &str) -> Result<String, String> {
    let out = Command::new("nmcli")
        .args(["connection", "delete", "id", ssid])
        .output()
        .map_err(|e| format!("Failed to run nmcli: {e}"))?;
    if out.status.success() {
        Ok(format!("Forgot {ssid}"))
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() {
            format!("Could not forget {ssid}")
        } else {
            err
        })
    }
}

pub fn get_bluetooth_enabled() -> bool {
    Command::new("bluetoothctl")
        .args(["show"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("Powered: yes"))
        .unwrap_or(false)
}

pub fn set_bluetooth_enabled(on: bool) {
    let _ = Command::new("bluetoothctl")
        .args(["power", if on { "on" } else { "off" }])
        .spawn();
}

#[derive(Clone, Debug)]
pub struct BtDevice {
    pub mac: String,
    pub name: String,
    pub connected: bool,
}

pub fn list_paired_bt_devices() -> Vec<BtDevice> {
    let mut list = Vec::new();
    let Ok(out) = Command::new("bluetoothctl")
        .args(["devices", "Paired"])
        .output()
    else {
        return list;
    };
    if !out.status.success() {
        return list;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(rest) = line.strip_prefix("Device ") {
            let mut parts = rest.splitn(2, ' ');
            if let (Some(mac), Some(name)) = (parts.next(), parts.next()) {
                let connected = Command::new("bluetoothctl")
                    .args(["info", mac])
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).contains("Connected: yes"))
                    .unwrap_or(false);
                list.push(BtDevice {
                    mac: mac.to_string(),
                    name: name.trim().to_string(),
                    connected,
                });
            }
        }
    }
    list
}

pub fn set_bt_device_connected(mac: &str, connect: bool) {
    let verb = if connect { "connect" } else { "disconnect" };
    let _ = Command::new("bluetoothctl").args([verb, mac]).spawn();
}

// ── POWER & BATTERY ───────────────────────────────────────────────────────
pub struct BatteryDetails {
    pub present: bool,
    pub percent: u8,
    pub status: String,
    pub health_pct: Option<u8>,
    pub power_watts: Option<f64>,
    pub cycles: Option<String>,
}

pub fn read_battery_details() -> BatteryDetails {
    let base = Path::new("/sys/class/power_supply");
    let mut bats: Vec<std::path::PathBuf> = fs::read_dir(base)
        .ok()
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("BAT"))
                })
                .collect()
        })
        .unwrap_or_default();
    bats.sort();
    let bat_dir = bats.into_iter().next();

    let Some(dir) = bat_dir else {
        return BatteryDetails {
            present: false,
            percent: 100,
            status: "AC Power".to_string(),
            health_pct: None,
            power_watts: None,
            cycles: None,
        };
    };

    let read_str = |f: &str| {
        fs::read_to_string(dir.join(f))
            .ok()
            .map(|s| s.trim().to_string())
    };
    let read_f64 = |f: &str| read_str(f).and_then(|s| s.parse::<f64>().ok());

    let percent = read_str("capacity")
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(100);
    let status = read_str("status").unwrap_or_else(|| "Unknown".to_string());

    let health_pct = match (
        read_f64("energy_full").or_else(|| read_f64("charge_full")),
        read_f64("energy_full_design").or_else(|| read_f64("charge_full_design")),
    ) {
        (Some(full), Some(design)) if design > 0.0 => {
            Some(((full / design) * 100.0).round().clamp(1.0, 100.0) as u8)
        }
        _ => None,
    };

    let power_watts = read_f64("power_now")
        .map(|uw| uw / 1_000_000.0)
        .or_else(|| {
            let cur = read_f64("current_now")?;
            let volt = read_f64("voltage_now")?;
            Some((cur * volt) / 1e12)
        });

    let cycles = read_str("cycle_count").filter(|c| c != "0");

    BatteryDetails {
        present: true,
        percent,
        status,
        health_pct,
        power_watts,
        cycles,
    }
}

pub fn get_power_profile() -> String {
    Command::new("powerprofilesctl")
        .arg("get")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "balanced".to_string())
}

pub fn set_power_profile(profile: &str) {
    let _ = Command::new("powerprofilesctl")
        .args(["set", profile])
        .spawn();
}

pub fn run_power_action(action: &str) {
    let _ = Command::new("systemctl").arg(action).spawn();
}

// ── DATE & TIME ───────────────────────────────────────────────────────────
pub struct TimeInfo {
    pub timezone: String,
    pub ntp_active: bool,
    pub local_time: String,
}

pub fn read_time_info() -> TimeInfo {
    let mut timezone = "UTC".to_string();
    let mut ntp_active = true;
    let mut local_time = String::new();
    if let Ok(out) = Command::new("timedatectl").arg("status").output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("Time zone:") {
                timezone = v.split_whitespace().next().unwrap_or("UTC").to_string();
            } else if let Some(v) = t.strip_prefix("NTP service:") {
                ntp_active = v.trim() == "active";
            } else if let Some(v) = t.strip_prefix("Local time:") {
                local_time = v.trim().to_string();
            }
        }
    }
    TimeInfo {
        timezone,
        ntp_active,
        local_time,
    }
}

// ── DEFAULT APPS ──────────────────────────────────────────────────────────
pub fn get_default_mime_app(mime: &str) -> String {
    Command::new("xdg-mime")
        .args(["query", "default", mime])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Not set".to_string())
}

pub fn set_default_mime_app(desktop: &str, mimes: &[&str]) {
    for mime in mimes {
        let _ = Command::new("xdg-mime")
            .args(["default", desktop, mime])
            .spawn();
    }
}

pub fn get_hypr_program(var_name: &str, fallback: &str) -> String {
    let Some(path) = hyprland_lua_path() else {
        return fallback.to_string();
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return fallback.to_string();
    };
    let prefix = format!("local {var_name}");
    for line in raw.lines() {
        let t = line.trim();
        if t.starts_with(&prefix)
            && let Some(start) = t.find('"')
        {
            let rest = &t[start + 1..];
            if let Some(end) = rest.find('"') {
                return rest[..end].to_string();
            }
        }
    }
    fallback.to_string()
}

// ── STORAGE & ACCOUNT ─────────────────────────────────────────────────────
pub struct DiskMount {
    pub mount: String,
    pub used: String,
    pub total: String,
    pub avail: String,
    pub pct: f64,
}

pub fn read_disk_mounts() -> Vec<DiskMount> {
    let mut mounts = Vec::new();
    let Ok(out) = Command::new("df")
        .args(["-h", "--output=target,used,size,avail,pcent", "/", "/home"])
        .output()
    else {
        return mounts;
    };
    if !out.status.success() {
        return mounts;
    }
    let mut seen = BTreeSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 5 && seen.insert(cols[0].to_string()) {
            let pct = cols[4]
                .trim_end_matches('%')
                .parse::<f64>()
                .unwrap_or(0.0)
                .clamp(0.0, 100.0);
            mounts.push(DiskMount {
                mount: cols[0].to_string(),
                used: cols[1].to_string(),
                total: cols[2].to_string(),
                avail: cols[3].to_string(),
                pct,
            });
        }
    }
    mounts
}

pub fn user_face_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".face"))
}

// ── SYSTEM INFO ───────────────────────────────────────────────────────────
pub struct SystemInfo {
    pub hostname: String,
    pub username: String,
    pub shell: String,
    pub os_name: String,
    pub kernel: String,
    pub cpu: String,
    pub memory: String,
    pub uptime: String,
}

pub fn read_system_info() -> SystemInfo {
    let hostname = fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "rivet-host".to_string());

    let username = std::env::var("USER").unwrap_or_else(|_| "user".to_string());
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());

    let os_name = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| {
            s.lines().find(|l| l.starts_with("PRETTY_NAME=")).map(|l| {
                l.trim_start_matches("PRETTY_NAME=")
                    .trim_matches('"')
                    .to_string()
            })
        })
        .unwrap_or_else(|| "Arch Linux".to_string());

    let kernel = Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "Linux".to_string());

    let cpu = fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split(':').nth(1))
                .map(|v| v.trim().to_string())
        })
        .unwrap_or_else(|| "Unknown CPU".to_string());

    let memory = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            let total_kb: f64 = s
                .lines()
                .find(|l| l.starts_with("MemTotal:"))?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()?;
            let avail_kb: f64 = s
                .lines()
                .find(|l| l.starts_with("MemAvailable:"))?
                .split_whitespace()
                .nth(1)?
                .parse()
                .ok()?;
            let total_gb = total_kb / 1_048_576.0;
            let used_gb = (total_kb - avail_kb) / 1_048_576.0;
            Some(format!("{used_gb:.1} GiB / {total_gb:.1} GiB"))
        })
        .unwrap_or_else(|| "Unknown".to_string());

    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .map(|secs| {
            let mins = (secs / 60.0) as u64;
            let hrs = mins / 60;
            let rem = mins % 60;
            if hrs > 0 {
                format!("{hrs}h {rem}m")
            } else {
                format!("{rem}m")
            }
        })
        .unwrap_or_else(|| "—".to_string());

    SystemInfo {
        hostname,
        username,
        shell,
        os_name,
        kernel,
        cpu,
        memory,
        uptime,
    }
}

/// Persists Rivet keybinds to `~/.config/rivet/keybinds.toml`, generates both
/// `~/.config/hypr/rivet-keybinds.lua` and `~/.config/hypr/rivet-keybinds.conf`,
/// wires the include into `hyprland.lua` or `hyprland.conf`, and reloads Hyprland live.
pub fn sync_rivet_keybinds(cfg: &rivet_core::keybinds::KeybindsConfig) -> Result<String, String> {
    cfg.save()?;

    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME not set".to_string())?;
    let hypr_dir = home.join(".config").join("hypr");
    let _ = fs::create_dir_all(&hypr_dir);

    let lua_out = hypr_dir.join("rivet-keybinds.lua");
    let conf_out = hypr_dir.join("rivet-keybinds.conf");
    fs::write(&lua_out, cfg.render_hyprland_lua())
        .map_err(|e| format!("Failed writing rivet-keybinds.lua: {e}"))?;
    fs::write(&conf_out, cfg.render_hyprland_conf())
        .map_err(|e| format!("Failed writing rivet-keybinds.conf: {e}"))?;

    let hypr_lua = hypr_dir.join("hyprland.lua");
    let hypr_conf = hypr_dir.join("hyprland.conf");
    if hypr_lua.is_file() {
        let marker = "rivet-keybinds.lua";
        if let Ok(raw) = fs::read_to_string(&hypr_lua) {
            let managed_combos: Vec<String> = cfg
                .binds
                .iter()
                .filter(|b| b.enabled && !b.key.trim().is_empty())
                .map(|b| format!("\"{}\"", b.hypr_lua_combo()))
                .collect();
            let mut changed = false;
            let mut out_lines = Vec::new();
            for line in raw.lines() {
                let trimmed = line.trim();
                let is_dup = trimmed.starts_with("hl.bind(")
                    && managed_combos.iter().any(|c| trimmed.contains(c.as_str()));
                if is_dup {
                    out_lines.push(format!("-- [managed by rivet-keybinds.lua] {line}"));
                    changed = true;
                } else {
                    out_lines.push(line.to_string());
                }
            }
            let mut updated = out_lines.join("\n");
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            if !updated.contains(marker) {
                updated.push_str(
                    "\n-- Rivet Managed Keybinds (auto-synced by Rivet Settings)\npcall(dofile, os.getenv(\"HOME\") .. \"/.config/hypr/rivet-keybinds.lua\")\n",
                );
                changed = true;
            }
            if changed {
                let _ = fs::write(&hypr_lua, updated);
            }
        }
    } else if hypr_conf.is_file() {
        let marker = "rivet-keybinds.conf";
        if let Ok(raw) = fs::read_to_string(&hypr_conf)
            && !raw.contains(marker)
        {
            let mut updated = raw;
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            updated.push_str(
                "\n# Rivet Managed Keybinds (auto-synced by Rivet Settings)\nsource = ~/.config/hypr/rivet-keybinds.conf\n",
            );
            let _ = fs::write(&hypr_conf, updated);
        }
    }

    std::thread::spawn(|| {
        let _ = Command::new("/usr/bin/hyprctl").arg("reload").output();
    });

    Ok("Keybinds synced to Hyprland".into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledAppPkg {
    pub name: String,
    pub pkg: String,
    pub version: String,
    pub size: String,
}

const PROTECTED_PKGS: &[&str] = &[
    "base",
    "base-devel",
    "linux",
    "linux-firmware",
    "systemd",
    "glibc",
    "pacman",
    "sudo",
    "hyprland",
    "gtk4",
    "gtk4-layer-shell",
    "pipewire",
    "wireplumber",
    "sddm",
    "plymouth",
    "networkmanager",
    "polkit-gnome",
    "hyprpolkitagent",
    "xdg-desktop-portal-gtk",
    "xdg-desktop-portal-hyprland",
];

/// Lists installed GUI desktop apps mapped to their owning Arch packages (with version & size),
/// excluding core system/compositor packages so users cannot accidentally break their desktop.
pub fn list_installed_gui_apps() -> Vec<InstalledAppPkg> {
    let mut desktop_files: Vec<(String, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir("/usr/share/applications") {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            let mut in_entry = false;
            let mut name: Option<String> = None;
            let mut hidden = false;
            let mut is_app = true;
            for line in raw.lines() {
                let t = line.trim();
                if t.starts_with('[') {
                    in_entry = t == "[Desktop Entry]";
                    continue;
                }
                if !in_entry {
                    continue;
                }
                if let Some(v) = t.strip_prefix("Name=")
                    && name.is_none()
                {
                    name = Some(v.trim().to_string());
                } else if t.eq_ignore_ascii_case("NoDisplay=true")
                    || t.eq_ignore_ascii_case("Hidden=true")
                {
                    hidden = true;
                } else if let Some(v) = t.strip_prefix("Type=")
                    && v.trim() != "Application"
                {
                    is_app = false;
                }
            }
            if !hidden
                && is_app
                && let Some(app_name) = name.filter(|n| !n.is_empty())
            {
                desktop_files.push((path.to_string_lossy().into_owned(), app_name));
            }
        }
    }
    if desktop_files.is_empty() {
        return Vec::new();
    }

    // Batch-resolve owning packages in one single `pacman -Qo` call (~20ms).
    let mut cmd = Command::new("pacman");
    cmd.arg("-Qo");
    for (path, _) in &desktop_files {
        cmd.arg(path);
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut pkg_to_name: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    for line in stdout.lines() {
        // Format: `/usr/share/applications/foo.desktop is owned by pkgname 1.2.3-1`
        let Some((left, right)) = line.split_once(" is owned by ") else {
            continue;
        };
        let path = left.trim();
        let Some(pkg) = right.split_whitespace().next() else {
            continue;
        };
        if PROTECTED_PKGS.contains(&pkg) {
            continue;
        }
        if let Some((_, app_name)) = desktop_files.iter().find(|(p, _)| p == path) {
            pkg_to_name
                .entry(pkg.to_string())
                .or_insert_with(|| app_name.clone());
        }
    }
    if pkg_to_name.is_empty() {
        return Vec::new();
    }

    // Batch-query version & installed size in one single `pacman -Qi` call (~25ms).
    let mut qi = Command::new("pacman");
    qi.arg("-Qi");
    for pkg in pkg_to_name.keys() {
        qi.arg(pkg);
    }
    let mut meta: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    if let Ok(qi_out) = qi.output() {
        let text = String::from_utf8_lossy(&qi_out.stdout);
        let mut cur_name = String::new();
        let mut cur_ver = String::new();
        let mut cur_size = String::new();
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("Name")
                && let Some((_, val)) = v.split_once(':')
            {
                if !cur_name.is_empty() {
                    meta.insert(cur_name.clone(), (cur_ver.clone(), cur_size.clone()));
                }
                cur_name = val.trim().to_string();
                cur_ver.clear();
                cur_size.clear();
            } else if let Some(v) = line.strip_prefix("Version")
                && let Some((_, val)) = v.split_once(':')
            {
                cur_ver = val.trim().to_string();
            } else if let Some(v) = line.strip_prefix("Installed Size")
                && let Some((_, val)) = v.split_once(':')
            {
                cur_size = val.trim().to_string();
            }
        }
        if !cur_name.is_empty() {
            meta.insert(cur_name, (cur_ver, cur_size));
        }
    }

    let mut result: Vec<InstalledAppPkg> = pkg_to_name
        .into_iter()
        .map(|(pkg, name)| {
            let (version, size) = meta.remove(&pkg).unwrap_or_default();
            InstalledAppPkg {
                name,
                pkg,
                version,
                size,
            }
        })
        .collect();
    result.sort_by_key(|a| a.name.to_lowercase());
    result
}

/// Returns `true` if the given Arch package is currently installed.
pub fn is_package_installed(pkg: &str) -> bool {
    Command::new("pacman")
        .args(["-Q", pkg.trim()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Triggers the Dynamic Island AMOLED sudo password prompt to uninstall an Arch package.
pub fn uninstall_package(pkg: &str) -> Result<String, String> {
    let clean = pkg.trim();
    if clean.is_empty()
        || PROTECTED_PKGS.contains(&clean)
        || !clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '@'))
    {
        return Err("Protected or invalid package".into());
    }
    let rivetctl = std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join(".local/bin/rivetctl"))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("rivetctl"));
    let title = format!("Uninstall {clean}");
    let out = Command::new(rivetctl)
        .args(["sudo", &title, "pacman", "-R", "--noconfirm", clean])
        .output()
        .map_err(|e| format!("Failed to reach Dynamic Island: {e}"))?;
    if out.status.success() {
        Ok(format!("Authenticate in Dynamic Island to remove {clean}"))
    } else {
        Err("Could not open Dynamic Island prompt".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escaped_nmcli_terse_fields() {
        let fields = split_nmcli_terse(r"yes:Home\:5G:82:WPA2");
        assert_eq!(fields, vec!["yes", "Home:5G", "82", "WPA2"]);
    }
}
