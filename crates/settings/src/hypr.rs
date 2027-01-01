//! System, Hardware & Hyprland backend for Rivet Settings.
//! Reads live OS/hardware state and persists Hyprland changes directly into
//! `~/.config/hypr/hyprland.lua` while applying them immediately via `/usr/bin/hyprctl`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

static HYPR_LUA_LOCK: Mutex<()> = Mutex::new(());

fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("hyprland.lua");
    let tmp = path.with_file_name(format!(".{fname}.{}.{seq}.tmp", std::process::id()));
    if let Err(e) = fs::write(&tmp, content) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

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
        if let Some(v) = extract_lua_number_scoped(&raw, &["input"], "sensitivity") {
            st.sensitivity = v;
        }
        if let Some(v) = extract_lua_bool_scoped(&raw, &["input", "touchpad"], "natural_scroll") {
            st.natural_scroll = v;
        }
        if let Some(v) = extract_lua_bool_scoped(&raw, &["input", "touchpad"], "tap_to_click") {
            st.tap_to_click = v;
        }
        if let Some(v) = extract_lua_number_scoped(&raw, &["input"], "follow_mouse") {
            st.follow_mouse = v as i32;
        }
        if let Some(v) = extract_lua_string_scoped(&raw, &["input"], "kb_layout") {
            st.kb_layout = v;
        }
        if let Some(v) = extract_lua_string_scoped(&raw, &["input"], "kb_options") {
            st.kb_options = v;
        }
        if let Some(v) = extract_lua_number_scoped(&raw, &["general"], "gaps_in") {
            st.gaps_in = v as i32;
        }
        if let Some(v) = extract_lua_number_scoped(&raw, &["general"], "gaps_out") {
            st.gaps_out = v as i32;
        }
        if let Some(v) = extract_lua_number_scoped(&raw, &["decoration"], "rounding") {
            st.rounding = v as i32;
        }
        if let Some(v) = extract_lua_bool_scoped(&raw, &["decoration", "blur"], "enabled") {
            st.blur_enabled = v;
        }
        if let Some(v) = extract_lua_bool_scoped(&raw, &["decoration", "shadow"], "enabled") {
            st.shadow_enabled = v;
        }
        if let Some(v) = extract_lua_bool_scoped(&raw, &["animations"], "enabled") {
            st.animations_enabled = v;
        }
    }

    st
}

/// Returns the non-comment portion of a Lua line, ignoring `--` inside quoted strings.
fn strip_lua_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

fn is_lua_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Extracts the named section label immediately preceding an opening `{`.
fn table_name_before_brace(prefix: &str) -> Option<String> {
    let t = prefix.trim_end();
    if let Some(lhs) = t.strip_suffix('=') {
        let lhs = lhs.trim_end();
        let end = lhs.len();
        let start = lhs
            .bytes()
            .rposition(|b| !is_lua_ident_byte(b))
            .map(|p| p + 1)
            .unwrap_or(0);
        let ident = &lhs[start..end];
        if !ident.is_empty() {
            return Some(ident.to_string());
        }
        return None;
    }
    if let Some(call) = t.strip_suffix('(') {
        let call = call.trim_end();
        for special in ["hl.monitor", "hl.device"] {
            if let Some(before) = call.strip_suffix(special)
                && (before.is_empty()
                    || !is_lua_ident_byte(before.as_bytes()[before.len() - 1])
                        && before.as_bytes()[before.len() - 1] != b'.')
            {
                return Some(special.to_string());
            }
        }
    }
    None
}

/// Advances the brace section stack across one comment-stripped Lua line.
fn advance_lua_stack(code: &str, stack: &mut Vec<Option<String>>) -> bool {
    let bytes = code.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'{' => {
                let name = table_name_before_brace(&code[..i]);
                stack.push(name);
            }
            b'}' if stack.pop().is_none() => {
                return false;
            }
            b'}' => {}
            _ => {}
        }
        i += 1;
    }
    true
}

fn lua_braces_balanced(src: &str) -> bool {
    let mut stack: Vec<Option<String>> = Vec::new();
    for line in src.lines() {
        let code = strip_lua_comment(line);
        if !advance_lua_stack(code, &mut stack) {
            return false;
        }
    }
    stack.is_empty()
}

fn section_matches(stack: &[Option<String>], target: &[&str]) -> bool {
    let mut ti = 0;
    for name in stack.iter().flatten() {
        if ti >= target.len() || target[ti] != name.as_str() {
            return false;
        }
        ti += 1;
    }
    ti == target.len()
}

/// Parses `<indent><key><ws>=<ws><rhs>` where `<rhs>` does not open a Lua table `{`.
/// Returns `(indent, rhs_trimmed)` on match.
fn match_scalar_lua_assignment<'a>(code: &'a str, key: &str) -> Option<(&'a str, &'a str)> {
    let trimmed = code.trim_start();
    let indent = &code[..code.len() - trimmed.len()];
    let rest = trimmed.strip_prefix(key)?;
    let rest = rest.trim_start();
    let val_part = rest.strip_prefix('=')?;
    // Ignore `==` comparisons
    if val_part.starts_with('=') {
        return None;
    }
    let rhs = val_part.trim();
    if rhs.starts_with('{') {
        return None;
    }
    Some((indent, rhs))
}

/// Extracts the raw value string (without trailing comma/comment) for the first matching
/// non-comment `<key> = <val>` assignment inside the exact named Lua section path.
pub fn extract_lua_value_scoped(src: &str, section: &[&str], key: &str) -> Option<String> {
    let mut stack: Vec<Option<String>> = Vec::new();
    for line in src.lines() {
        let code = strip_lua_comment(line);
        if section_matches(&stack, section)
            && let Some((_, rhs)) = match_scalar_lua_assignment(code, key)
        {
            let val = rhs.trim_end_matches(',').trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
        if !advance_lua_stack(code, &mut stack) {
            return None;
        }
    }
    None
}

fn extract_lua_number_scoped(src: &str, section: &[&str], key: &str) -> Option<f64> {
    extract_lua_value_scoped(src, section, key)?
        .trim()
        .parse::<f64>()
        .ok()
}

fn extract_lua_bool_scoped(src: &str, section: &[&str], key: &str) -> Option<bool> {
    match extract_lua_value_scoped(src, section, key)?.as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn extract_lua_string_scoped(src: &str, section: &[&str], key: &str) -> Option<String> {
    let val = extract_lua_value_scoped(src, section, key)?;
    let s = val.trim();
    let inner = s
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))?;
    Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"))
}

fn escape_lua_string(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\0', "")
}

/// Applies multiple `(section_path, key, formatted_lua_value)` replacements in a single pass.
/// Each entry updates at most once, preserves indentation and inline comments, and refuses to
/// return modified output if Lua brace balance would be broken.
pub fn patch_hyprland_lua_scoped(
    raw: &str,
    updates: &[(&[&str], &str, String)],
) -> (String, usize) {
    if updates.is_empty() || !lua_braces_balanced(raw) {
        return (raw.to_string(), 0);
    }

    let mut applied = vec![false; updates.len()];
    let mut stack: Vec<Option<String>> = Vec::new();
    let mut out_lines: Vec<String> = Vec::with_capacity(raw.lines().count() + 1);
    let mut changed = 0usize;

    for line in raw.lines() {
        let code = strip_lua_comment(line);
        let comment = &line[code.len()..];
        let mut replacement: Option<String> = None;

        for (idx, (section, key, formatted_value)) in updates.iter().enumerate() {
            if applied[idx] || !section_matches(&stack, section) {
                continue;
            }
            if let Some((indent, _)) = match_scalar_lua_assignment(code, key) {
                let new_line = if comment.is_empty() {
                    format!("{indent}{key} = {formatted_value},")
                } else {
                    format!("{indent}{key} = {formatted_value}, {comment}")
                };
                if new_line != line {
                    changed += 1;
                }
                applied[idx] = true;
                replacement = Some(new_line);
                break;
            }
        }

        if let Some(new_line) = replacement {
            out_lines.push(new_line);
        } else {
            out_lines.push(line.to_string());
        }

        if !advance_lua_stack(code, &mut stack) {
            return (raw.to_string(), 0);
        }
    }

    if changed == 0 {
        return (raw.to_string(), 0);
    }

    let mut body = out_lines.join("\n");
    if raw.ends_with('\n') {
        body.push('\n');
    }

    if !lua_braces_balanced(&body) {
        return (raw.to_string(), 0);
    }

    (body, changed)
}

/// Reads `~/.config/hypr/hyprland.lua` once, applies all scoped updates in memory,
/// and atomically writes the file once if anything changed.
pub fn update_hyprland_lua_batch(updates: &[(&[&str], &str, String)]) {
    if updates.is_empty() {
        return;
    }
    let Some(path) = hyprland_lua_path() else {
        return;
    };
    let _guard = HYPR_LUA_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let (patched, changed) = patch_hyprland_lua_scoped(&raw, updates);
    if changed > 0 {
        let _ = atomic_write_file(&path, &patched);
    }
}

pub fn update_hyprland_local_var(var_name: &str, value: &str) {
    let Some(path) = hyprland_lua_path() else {
        return;
    };
    let _guard = HYPR_LUA_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    let prefix = format!("local {var_name}");
    let escaped = escape_lua_string(value);
    let mut replaced = false;
    let mut out_lines = Vec::new();
    for line in raw.lines() {
        if !replaced {
            let trimmed = line.trim_start();
            if let Some(rest) = trimmed.strip_prefix(&prefix)
                && rest.trim_start().starts_with('=')
            {
                let indent = &line[..line.len() - trimmed.len()];
                out_lines.push(format!("{indent}local {var_name} = \"{escaped}\""));
                replaced = true;
                continue;
            }
        }
        out_lines.push(line.to_string());
    }
    if replaced {
        let mut body = out_lines.join("\n");
        body.push('\n');
        let _ = atomic_write_file(&path, &body);
    }
}

/// Builds a safe `hl.config({ ... })` Lua expression for a colon-separated Hyprland key.
/// Returns `None` if any key segment contains non-identifier characters.
fn build_hyprctl_lua_config_expr(key: &str, value: &str) -> Option<String> {
    let segments: Vec<String> = key
        .split(':')
        .map(|s| s.replace('-', "_"))
        .filter(|s| !s.is_empty())
        .collect();
    if segments.is_empty()
        || segments
            .iter()
            .any(|s| !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return None;
    }

    let trimmed = value.trim();
    let lua_val = match trimmed {
        "true" => "true".to_string(),
        "false" => "false".to_string(),
        v if v.parse::<f64>().is_ok_and(|n| n.is_finite()) => v.to_string(),
        v => format!("\"{}\"", escape_lua_string(v)),
    };

    let mut expr = lua_val;
    for seg in segments.into_iter().rev() {
        expr = format!("{{ {seg} = {expr} }}");
    }
    Some(format!("hl.config({expr})"))
}

pub fn hyprctl_keyword(key: &str, value: &str) {
    if key == "monitor" || !key.contains(':') {
        let _ = Command::new("/usr/bin/hyprctl")
            .args(["reload", "config-only"])
            .spawn();
        return;
    }

    let Some(lua_expr) = build_hyprctl_lua_config_expr(key, value) else {
        return;
    };
    let _ = Command::new("/usr/bin/hyprctl")
        .args(["eval", &lua_expr])
        .spawn();
}

pub fn apply_monitor(output: &str, mode: &str, scale: f64) {
    let escaped_mode = escape_lua_string(mode);
    let clamped_scale = scale.clamp(0.5, 4.0);
    update_hyprland_lua_batch(&[
        (&["hl.monitor"], "mode", format!("\"{escaped_mode}\"")),
        (&["hl.monitor"], "scale", format!("{clamped_scale:.2}")),
    ]);
    let spec = format!("{output},{mode},0x0,{clamped_scale:.2}");
    hyprctl_keyword("monitor", &spec);
}

pub fn apply_mouse_sensitivity_live(val: f64) {
    let clamped = val.clamp(-1.0, 1.0);
    hyprctl_keyword("input:sensitivity", &format!("{clamped:.2}"));
}

pub fn persist_mouse_sensitivity(val: f64) {
    let clamped = val.clamp(-1.0, 1.0);
    update_hyprland_lua_batch(&[(&["input"], "sensitivity", format!("{clamped:.2}"))]);
}

pub fn apply_natural_scroll(enabled: bool) {
    let b = if enabled { "true" } else { "false" };
    hyprctl_keyword("input:touchpad:natural_scroll", b);
    update_hyprland_lua_batch(&[(&["input", "touchpad"], "natural_scroll", b.to_string())]);
}

pub fn apply_tap_to_click(enabled: bool) {
    let b = if enabled { "true" } else { "false" };
    hyprctl_keyword("input:touchpad:tap-to-click", b);
    update_hyprland_lua_batch(&[(&["input", "touchpad"], "tap_to_click", b.to_string())]);
}

pub fn apply_follow_mouse(mode: i32) {
    let clamped = mode.clamp(0, 3);
    hyprctl_keyword("input:follow_mouse", &clamped.to_string());
    update_hyprland_lua_batch(&[(&["input"], "follow_mouse", clamped.to_string())]);
}

pub fn apply_kb_layout(layout: &str) {
    let escaped = escape_lua_string(layout);
    hyprctl_keyword("input:kb_layout", layout);
    update_hyprland_lua_batch(&[(&["input"], "kb_layout", format!("\"{escaped}\""))]);
}

pub fn apply_kb_options(opts: &str) {
    let escaped = escape_lua_string(opts);
    hyprctl_keyword("input:kb_options", opts);
    update_hyprland_lua_batch(&[(&["input"], "kb_options", format!("\"{escaped}\""))]);
}

pub fn apply_kb_repeat(rate: i32, delay: i32) {
    let rate = rate.clamp(1, 200);
    let delay = delay.clamp(50, 2000);
    hyprctl_keyword("input:repeat_rate", &rate.to_string());
    hyprctl_keyword("input:repeat_delay", &delay.to_string());
}

pub fn apply_gaps_in_live(v: i32) {
    let clamped = v.clamp(0, 64);
    hyprctl_keyword("general:gaps_in", &clamped.to_string());
}

pub fn persist_gaps_in(v: i32) {
    let clamped = v.clamp(0, 64);
    update_hyprland_lua_batch(&[(&["general"], "gaps_in", clamped.to_string())]);
}

pub fn apply_gaps_out_live(v: i32) {
    let clamped = v.clamp(0, 64);
    hyprctl_keyword("general:gaps_out", &clamped.to_string());
}

pub fn persist_gaps_out(v: i32) {
    let clamped = v.clamp(0, 64);
    update_hyprland_lua_batch(&[(&["general"], "gaps_out", clamped.to_string())]);
}

pub fn apply_rounding_live(v: i32) {
    let clamped = v.clamp(0, 100);
    hyprctl_keyword("decoration:rounding", &clamped.to_string());
}

pub fn persist_rounding(v: i32) {
    let clamped = v.clamp(0, 100);
    update_hyprland_lua_batch(&[(&["decoration"], "rounding", clamped.to_string())]);
}

pub fn apply_blur(enabled: bool) {
    let b = if enabled { "true" } else { "false" };
    hyprctl_keyword("decoration:blur:enabled", b);
    update_hyprland_lua_batch(&[(&["decoration", "blur"], "enabled", b.to_string())]);
}

pub fn apply_shadows(enabled: bool) {
    let b = if enabled { "true" } else { "false" };
    hyprctl_keyword("decoration:shadow:enabled", b);
    update_hyprland_lua_batch(&[(&["decoration", "shadow"], "enabled", b.to_string())]);
}

pub fn apply_hypr_animations(enabled: bool) {
    let b = if enabled { "true" } else { "false" };
    hyprctl_keyword("animations:enabled", b);
    update_hyprland_lua_batch(&[(&["animations"], "enabled", b.to_string())]);
}

fn liquid_glass_params(
    preset: rivet_core::config::GlassMaterialPreset,
    refraction_scale: f64,
    specular_scale: f64,
    thickness_px: f64,
) -> (f64, f64, f64, i32, i32, f64, &'static str) {
    use rivet_core::config::GlassMaterialPreset;
    let refr_mul = refraction_scale.clamp(0.0, 1.6);
    let _spec_mul = specular_scale.clamp(0.2, 1.6);
    let (base_refr, base_clarity, blur_size, blur_passes, aberration, tint): (
        f64,
        f64,
        i32,
        i32,
        f64,
        &'static str,
    ) = match preset {
        GlassMaterialPreset::Clear => (16.0, 0.95, 1, 1, 0.018, "rgba(ffffff00)"),
        GlassMaterialPreset::Balanced => (14.0, 0.84, 3, 1, 0.015, "rgba(ffffff04)"),
        GlassMaterialPreset::Frosted => (11.0, 0.48, 8, 2, 0.010, "rgba(ffffff08)"),
    };
    // Curved refraction border width scales smoothly with glass thickness.
    // Cap refraction strictly below 58% of bulb width so rays never fold over and tear edges.
    let bulb = (thickness_px * 1.15).clamp(14.0, 48.0);
    let max_safe_refr = (bulb * 0.58).min(28.0);
    let refraction = (base_refr * refr_mul).clamp(0.0, max_safe_refr);
    let clarity = base_clarity.clamp(0.0, 1.0);
    let size = blur_size.clamp(0, 100);
    let passes = blur_passes.clamp(0, 10);
    let aberration = aberration.clamp(0.0, 0.25);
    (refraction, bulb, clarity, size, passes, aberration, tint)
}

/// Applies Hyprland 0.57.2 GPU border-only optical refraction (`BLUR_ACRYLIC`) live without
/// touching `hyprland.lua` on disk (safe to call while dragging sliders).
pub fn apply_liquid_glass_compositor_live(
    preset: rivet_core::config::GlassMaterialPreset,
    refraction_scale: f64,
    specular_scale: f64,
    thickness_px: f64,
) {
    let (refraction, bulb, clarity, blur_size, blur_passes, aberration, tint) =
        liquid_glass_params(preset, refraction_scale, specular_scale, thickness_px);

    // Hyprland 0.57.2 Lua mode accepts `hyprctl eval 'hl.config(...)'` for live updates.
    // Use smooth Kawase (`variant = 0`) for compositor backdrop blur so xdg_popup menus
    // never suffer from `BLUR_ACRYLIC`'s misaligned square-bounding-box edge tearing, while
    // keeping `popups_ignorealpha = 0.05` smoothly below `Clear` menu alpha (`0.14`).
    let lua_expr = format!(
        "hl.config({{ decoration = {{ blur = {{ variant = 0, size = {blur_size}, passes = {blur_passes}, ignore_opacity = true, new_optimizations = false, contrast = 1.06, brightness = 1.05, vibrancy = 0.42, vibrancy_darkness = 0.0, popups = true, popups_ignorealpha = 0.05, acrylic = {{ refraction = {refraction:.1}, bulb = {bulb:.1}, clarity = {clarity:.2}, aberration = {aberration:.3}, tint = \"{tint}\" }} }} }} }})"
    );
    let _ = Command::new("/usr/bin/hyprctl")
        .args(["eval", &lua_expr])
        .spawn();
}

/// Persists all Liquid Glass blur & acrylic parameters into `~/.config/hypr/hyprland.lua`
/// in a single section-scoped atomic write.
pub fn persist_liquid_glass_compositor(
    preset: rivet_core::config::GlassMaterialPreset,
    refraction_scale: f64,
    specular_scale: f64,
    thickness_px: f64,
) {
    let (refraction, bulb, clarity, blur_size, blur_passes, aberration, tint) =
        liquid_glass_params(preset, refraction_scale, specular_scale, thickness_px);

    update_hyprland_lua_batch(&[
        (&["decoration", "blur"], "variant", "0".to_string()),
        (&["decoration", "blur"], "size", blur_size.to_string()),
        (&["decoration", "blur"], "passes", blur_passes.to_string()),
        (
            &["decoration", "blur"],
            "popups_ignorealpha",
            "0.05".to_string(),
        ),
        (
            &["decoration", "blur", "acrylic"],
            "refraction",
            format!("{refraction:.1}"),
        ),
        (
            &["decoration", "blur", "acrylic"],
            "bulb",
            format!("{bulb:.1}"),
        ),
        (
            &["decoration", "blur", "acrylic"],
            "clarity",
            format!("{clarity:.2}"),
        ),
        (
            &["decoration", "blur", "acrylic"],
            "aberration",
            format!("{aberration:.3}"),
        ),
        (
            &["decoration", "blur", "acrylic"],
            "tint",
            format!("\"{tint}\""),
        ),
    ]);
}

/// Applies Hyprland 0.57.2 GPU border-only optical refraction (`BLUR_ACRYLIC`) live
/// and persists key lens parameters in `~/.config/hypr/hyprland.lua` in one atomic write.
pub fn apply_liquid_glass_compositor(
    preset: rivet_core::config::GlassMaterialPreset,
    refraction_scale: f64,
    specular_scale: f64,
    thickness_px: f64,
) {
    apply_liquid_glass_compositor_live(preset, refraction_scale, specular_scale, thickness_px);
    persist_liquid_glass_compositor(preset, refraction_scale, specular_scale, thickness_px);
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
        .args([
            "--wait",
            "5",
            "radio",
            "wifi",
            if on { "on" } else { "off" },
        ])
        .status();
}

pub fn get_active_wifi_info() -> (String, String) {
    // Use `dev status` (instant <15ms, never triggers a blocking hardware Wi-Fi radio scan).
    let ssid = Command::new("nmcli")
        .args(["-t", "-f", "TYPE,STATE,CONNECTION", "dev", "status"])
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout).lines().find_map(|l| {
                let fields = split_nmcli_terse(l);
                if fields.len() >= 3
                    && fields[0] == "wifi"
                    && fields[1] == "connected"
                    && !fields[2].is_empty()
                {
                    Some(fields[2].clone())
                } else {
                    None
                }
            })
        })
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
    let saved = list_saved_wifi_ssids();
    // Explicit `--rescan no` for instant (<25ms) cached list; single-pass `--rescan yes`
    // with automatic fallback to `--rescan no` if NetworkManager rate-limits rapid rescans.
    let rescan_flag = if rescan { "yes" } else { "no" };
    let mut out = Command::new("nmcli")
        .args([
            "--wait",
            if rescan { "8" } else { "4" },
            "-t",
            "-f",
            "ACTIVE,SSID,SIGNAL,SECURITY",
            "dev",
            "wifi",
            "list",
            "--rescan",
            rescan_flag,
        ])
        .output();
    if rescan && !out.as_ref().is_ok_and(|o| o.status.success()) {
        out = Command::new("nmcli")
            .args([
                "--wait",
                "4",
                "-t",
                "-f",
                "ACTIVE,SSID,SIGNAL,SECURITY",
                "dev",
                "wifi",
                "list",
                "--rescan",
                "no",
            ])
            .output();
    }
    let Ok(out) = out else {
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
    if ssid.is_empty() || ssid.starts_with('-') || ssid.chars().any(|c| c.is_control()) {
        return Err("Invalid network name".into());
    }

    let saved = list_saved_wifi_ssids();
    if password.is_none() && !hidden && saved.contains(ssid) {
        let out = Command::new("nmcli")
            .args(["--wait", "15", "connection", "up", "id", ssid])
            .output()
            .map_err(|e| format!("Failed to run nmcli: {e}"))?;
        if out.status.success() {
            return Ok(format!("Connected to {ssid}"));
        }
    }

    // Remove stale profile when supplying a new password so retries/password changes work cleanly.
    if password.is_some_and(|p| !p.is_empty()) && saved.contains(ssid) {
        let _ = Command::new("nmcli")
            .args(["connection", "delete", "id", ssid])
            .output();
    }

    let build_args = || {
        let mut a: Vec<&str> = vec!["--wait", "15", "dev", "wifi", "connect", ssid];
        if let Some(pw) = password.filter(|p| !p.is_empty()) {
            a.push("password");
            a.push(pw);
        }
        if hidden {
            a.push("hidden");
            a.push("yes");
        }
        a
    };

    let mut out = Command::new("nmcli")
        .args(build_args())
        .output()
        .map_err(|e| format!("Failed to run nmcli: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("No network with SSID") && !hidden {
            let _ = Command::new("nmcli")
                .args(["--wait", "6", "dev", "wifi", "rescan"])
                .output();
            if let Ok(retry) = Command::new("nmcli").args(build_args()).output() {
                out = retry;
            }
        }
    }

    if out.status.success() {
        Ok(format!("Connected to {ssid}"))
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        if detail.contains("Secrets were required")
            || detail.contains("802-11-wireless-security")
            || detail.contains("No secrets were provided")
        {
            Err("Incorrect or missing password".into())
        } else if detail.contains("No network with SSID") {
            Err(format!("Network '{ssid}' not in range"))
        } else {
            Err(if detail.is_empty() {
                format!("Could not connect to {ssid}")
            } else {
                detail
            })
        }
    }
}

pub fn disconnect_wifi(ssid: &str) -> Result<String, String> {
    let out = Command::new("nmcli")
        .args(["--wait", "6", "connection", "down", "id", ssid])
        .output()
        .map_err(|e| format!("Failed to run nmcli: {e}"))?;
    if out.status.success() {
        return Ok(format!("Disconnected from {ssid}"));
    }
    // Fallback to disconnecting active wireless connection UUID if profile name differs from SSID.
    if let Ok(active) = Command::new("nmcli")
        .args(["-t", "-f", "UUID,TYPE", "connection", "show", "--active"])
        .output()
        && active.status.success()
    {
        for line in String::from_utf8_lossy(&active.stdout).lines() {
            let fields = split_nmcli_terse(line);
            if fields.len() >= 2
                && fields[1] == "802-11-wireless"
                && !fields[0].is_empty()
                && let Ok(down) = Command::new("nmcli")
                    .args(["--wait", "6", "connection", "down", "uuid", &fields[0]])
                    .output()
                && down.status.success()
            {
                return Ok(format!("Disconnected from {ssid}"));
            }
        }
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() {
        format!("Could not disconnect {ssid}")
    } else {
        err
    })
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

fn parens_balanced_on_line(code: &str) -> bool {
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    for b in code.bytes() {
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn sync_hyprland_lua_keybinds_content(raw: &str, managed_combos: &[String]) -> (String, bool) {
    let marker = "rivet-keybinds.lua";
    let mut changed = false;
    let mut out_lines = Vec::new();
    for line in raw.lines() {
        let trimmed = strip_lua_comment(line).trim();
        let is_single_line_bind = trimmed.starts_with("hl.bind(")
            && trimmed.ends_with(')')
            && !trimmed.contains("function")
            && parens_balanced_on_line(trimmed);
        let is_dup =
            is_single_line_bind && managed_combos.iter().any(|c| trimmed.contains(c.as_str()));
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
    (updated, changed)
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
    atomic_write_file(&lua_out, &cfg.render_hyprland_lua())
        .map_err(|e| format!("Failed writing rivet-keybinds.lua: {e}"))?;
    atomic_write_file(&conf_out, &cfg.render_hyprland_conf())
        .map_err(|e| format!("Failed writing rivet-keybinds.conf: {e}"))?;

    let hypr_lua = hypr_dir.join("hyprland.lua");
    let hypr_conf = hypr_dir.join("hyprland.conf");
    if hypr_lua.is_file() {
        let _guard = HYPR_LUA_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        if let Ok(raw) = fs::read_to_string(&hypr_lua) {
            let managed_combos: Vec<String> = cfg
                .binds
                .iter()
                .filter(|b| b.enabled && !b.key.trim().is_empty())
                .map(|b| format!("\"{}\"", b.hypr_lua_combo()))
                .collect();
            let (updated, changed) = sync_hyprland_lua_keybinds_content(&raw, &managed_combos);
            if changed {
                let _ = atomic_write_file(&hypr_lua, &updated);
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
            let _ = atomic_write_file(&hypr_conf, &updated);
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

    const SAMPLE_LUA: &str = r#"hl.monitor({
    output   = "eDP-1",
    mode = "1920x1080@60.02",
    position = "0x0",
    scale = 1.00,
})

hl.config({
    general = {
        gaps_in  = 6,
        gaps_out = 16,
        col = {
            active_border = { colors = { "rgba(ffffff10)", "rgba(ffffff06)" }, angle = 45 },
        },
    },
    group = {
        groupbar = {
            enabled = true,
            rounding = 10,
            gaps_in = 6,
            gaps_out = 6,
        },
    },
    decoration = {
        rounding = 18,
        rounding_power = 3.0,
        shadow = {
            enabled = true,
            offset = { 0, 8 },
        },
        blur = {
            enabled = true,
            variant = 8,
            size = 2,
            passes = 1,
            popups_ignorealpha = 0.10,
            acrylic = {
                refraction = 35.5,
                bulb = 24.0,
                clarity = 0.99,
                aberration = 0.036,
                tint = "rgba(ffffff00)",
            },
        },
    },
    animations = {
        enabled = false,
    },
})

hl.config({
    input = {
        kb_layout = "us",
        kb_options = "",
        sensitivity = 0, -- -1.0 - 1.0, 0 means no modification.
        touchpad = {
            natural_scroll = true,
            tap_to_click = true,
        },
    },
})

hl.device({
    name = "epic-mouse-v1",
    sensitivity = -0.5,
})

hl.bind("SUPER + V", function()
    hl.dispatch(hl.dsp.window.fullscreen({ mode = 1 }))
end)
hl.bind("SUPER + W", hl.dsp.exec_cmd("brave-origin"))
"#;

    #[test]
    fn parses_escaped_nmcli_terse_fields() {
        let fields = split_nmcli_terse(r"yes:Home\:5G:82:WPA2");
        assert_eq!(fields, vec!["yes", "Home:5G", "82", "WPA2"]);
    }

    #[test]
    fn scoped_patch_updates_decoration_rounding_without_touching_groupbar() {
        let (patched, changed) =
            patch_hyprland_lua_scoped(SAMPLE_LUA, &[(&["decoration"], "rounding", "24".into())]);
        assert_eq!(changed, 1);
        assert_eq!(
            extract_lua_number_scoped(&patched, &["group", "groupbar"], "rounding"),
            Some(10.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["decoration"], "rounding"),
            Some(24.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["decoration"], "rounding_power"),
            Some(3.0)
        );
    }

    #[test]
    fn scoped_patch_updates_general_gaps_without_touching_groupbar() {
        let (patched, changed) = patch_hyprland_lua_scoped(
            SAMPLE_LUA,
            &[
                (&["general"], "gaps_in", "12".into()),
                (&["general"], "gaps_out", "20".into()),
            ],
        );
        assert_eq!(changed, 2);
        assert_eq!(
            extract_lua_number_scoped(&patched, &["general"], "gaps_in"),
            Some(12.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["general"], "gaps_out"),
            Some(20.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["group", "groupbar"], "gaps_in"),
            Some(6.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["group", "groupbar"], "gaps_out"),
            Some(6.0)
        );
    }

    #[test]
    fn scoped_patch_updates_input_sensitivity_preserves_comment_and_device() {
        let (patched, changed) =
            patch_hyprland_lua_scoped(SAMPLE_LUA, &[(&["input"], "sensitivity", "0.35".into())]);
        assert_eq!(changed, 1);
        assert!(patched.contains("sensitivity = 0.35, -- -1.0 - 1.0, 0 means no modification."));
        assert_eq!(
            extract_lua_number_scoped(&patched, &["input"], "sensitivity"),
            Some(0.35)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["hl.device"], "sensitivity"),
            Some(-0.5)
        );
    }

    #[test]
    fn scoped_patch_batches_liquid_glass_keys_cleanly() {
        let (patched, changed) = patch_hyprland_lua_scoped(
            SAMPLE_LUA,
            &[
                (&["decoration", "blur"], "size", "4".into()),
                (&["decoration", "blur"], "passes", "2".into()),
                (&["decoration", "blur"], "popups_ignorealpha", "0.10".into()),
                (
                    &["decoration", "blur", "acrylic"],
                    "refraction",
                    "22.0".into(),
                ),
                (&["decoration", "blur", "acrylic"], "bulb", "18.0".into()),
                (&["decoration", "blur", "acrylic"], "clarity", "0.45".into()),
                (
                    &["decoration", "blur", "acrylic"],
                    "aberration",
                    "0.014".into(),
                ),
                (
                    &["decoration", "blur", "acrylic"],
                    "tint",
                    "\"rgba(ffffff08)\"".into(),
                ),
            ],
        );
        assert_eq!(changed, 7);
        assert!(lua_braces_balanced(&patched));
        assert_eq!(
            extract_lua_number_scoped(&patched, &["decoration", "blur"], "size"),
            Some(4.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["decoration", "blur"], "passes"),
            Some(2.0)
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["decoration", "blur", "acrylic"], "refraction"),
            Some(22.0)
        );
        assert_eq!(
            extract_lua_string_scoped(&patched, &["decoration", "blur", "acrylic"], "tint"),
            Some("rgba(ffffff08)".to_string())
        );
    }

    #[test]
    fn scoped_patch_updates_monitor_without_touching_fullscreen_mode() {
        let (patched, changed) = patch_hyprland_lua_scoped(
            SAMPLE_LUA,
            &[
                (&["hl.monitor"], "mode", "\"1600x900@60\"".into()),
                (&["hl.monitor"], "scale", "1.25".into()),
            ],
        );
        assert_eq!(changed, 2);
        assert_eq!(
            extract_lua_string_scoped(&patched, &["hl.monitor"], "mode"),
            Some("1600x900@60".to_string())
        );
        assert_eq!(
            extract_lua_number_scoped(&patched, &["hl.monitor"], "scale"),
            Some(1.25)
        );
        assert!(patched.contains("hl.dsp.window.fullscreen({ mode = 1 })"));
    }

    #[test]
    fn extracts_enabled_booleans_from_exact_sections() {
        assert_eq!(
            extract_lua_bool_scoped(SAMPLE_LUA, &["decoration", "blur"], "enabled"),
            Some(true)
        );
        assert_eq!(
            extract_lua_bool_scoped(SAMPLE_LUA, &["decoration", "shadow"], "enabled"),
            Some(true)
        );
        assert_eq!(
            extract_lua_bool_scoped(SAMPLE_LUA, &["animations"], "enabled"),
            Some(false)
        );
    }

    #[test]
    fn sync_keybinds_skips_multiline_function_bind() {
        let managed = vec!["\"SUPER + V\"".to_string(), "\"SUPER + W\"".to_string()];
        let (updated, changed) = sync_hyprland_lua_keybinds_content(SAMPLE_LUA, &managed);
        assert!(changed);
        assert!(updated.contains("hl.bind(\"SUPER + V\", function()"));
        assert!(!updated.contains("-- [managed by rivet-keybinds.lua] hl.bind(\"SUPER + V\""));
        assert!(
            updated.contains(
                "-- [managed by rivet-keybinds.lua] hl.bind(\"SUPER + W\", hl.dsp.exec_cmd(\"brave-origin\"))"
            )
        );
        assert!(updated.contains("rivet-keybinds.lua"));
    }

    #[test]
    fn liquid_glass_refraction_never_exceeds_bulb_fold_limit() {
        use rivet_core::config::GlassMaterialPreset;
        for preset in [
            GlassMaterialPreset::Clear,
            GlassMaterialPreset::Balanced,
            GlassMaterialPreset::Frosted,
        ] {
            for thick in [6.0, 14.7, 24.0, 44.0] {
                for refr_scale in [0.0, 1.0, 1.6] {
                    let (refraction, bulb, clarity, _, _, aberration, _) =
                        liquid_glass_params(preset, refr_scale, 1.0, thick);
                    assert!(
                        refraction <= bulb * 0.58 + 1e-6,
                        "refraction {refraction} exceeded safe fold limit for bulb {bulb}"
                    );
                    assert!((14.0..=48.0).contains(&bulb));
                    assert!((0.0..=1.0).contains(&clarity));
                    assert!((0.0..=0.25).contains(&aberration));
                }
            }
        }
    }

    #[test]
    fn hyprctl_lua_config_expr_rejects_injection_and_escapes_strings() {
        assert_eq!(
            build_hyprctl_lua_config_expr("input:kb_layout", "us\"\n; os.execute('id')"),
            Some("hl.config({ input = { kb_layout = \"us\\\"\\n; os.execute('id')\" } })".into())
        );
        assert_eq!(
            build_hyprctl_lua_config_expr("input:kb_layout}; os.execute('id')--", "us"),
            None
        );
        assert_eq!(
            build_hyprctl_lua_config_expr("decoration:blur:enabled", "true"),
            Some("hl.config({ decoration = { blur = { enabled = true } } })".into())
        );
    }
}
