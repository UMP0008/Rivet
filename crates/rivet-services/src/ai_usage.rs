use serde::Deserialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub struct AiProviderUsage {
    pub name: &'static str,
    /// Remaining quota percentage (`0..=100`), or `None` if unavailable locally.
    pub remaining_pct: Option<u8>,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AiUsageSnapshot {
    pub antigravity: AiProviderUsage,
    pub claude: AiProviderUsage,
    pub codex: AiProviderUsage,
}

impl Default for AiUsageSnapshot {
    fn default() -> Self {
        Self {
            antigravity: AiProviderUsage {
                name: "Antigravity",
                remaining_pct: None,
                detail: "Unconfigured".into(),
            },
            claude: AiProviderUsage {
                name: "Claude",
                remaining_pct: None,
                detail: "Not installed".into(),
            },
            codex: AiProviderUsage {
                name: "Codex",
                remaining_pct: None,
                detail: "No sessions".into(),
            },
        }
    }
}

pub struct AiUsageSampler {
    last_sample: Option<Instant>,
    cached: AiUsageSnapshot,
}

impl Default for AiUsageSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl AiUsageSampler {
    pub fn new() -> Self {
        Self {
            last_sample: None,
            cached: AiUsageSnapshot::default(),
        }
    }

    /// Samples local AI usage at most once every 15 seconds (0% idle CPU when closed).
    pub fn sample_if_stale(&mut self) -> &AiUsageSnapshot {
        let stale = self
            .last_sample
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(15));
        if stale {
            self.cached = sample_ai_usage();
            self.last_sample = Some(Instant::now());
        }
        &self.cached
    }
}

#[derive(Deserialize, Default)]
struct OverrideEntry {
    remaining: Option<f64>,
    detail: Option<String>,
}

#[derive(Deserialize, Default)]
struct OverrideFile {
    antigravity: Option<OverrideEntry>,
    claude: Option<OverrideEntry>,
    codex: Option<OverrideEntry>,
}

pub fn sample_ai_usage() -> AiUsageSnapshot {
    let mut snap = AiUsageSnapshot::default();
    let home = std::env::var_os("HOME").map(PathBuf::from);

    // 1. Codex: read latest session JSONL rate_limits from ~/.codex/sessions/
    if let Some(ref h) = home
        && let Some((rem, detail)) = read_codex_remaining(&h.join(".codex").join("sessions"))
    {
        snap.codex.remaining_pct = Some(rem);
        snap.codex.detail = detail;
    }

    // 2. Claude Code: check ~/.claude/stats-cache.json if installed
    if let Some(ref h) = home
        && let Some((rem, detail)) = read_claude_local(&h.join(".claude"))
    {
        snap.claude.remaining_pct = rem;
        snap.claude.detail = detail;
    }

    // 3. Optional local override file: ~/.config/rivet/ai-usage.json
    // Allows feeding exact live remaining % for Antigravity, Claude Code, or Codex.
    if let Some(cfg_path) = override_config_path()
        && let Ok(raw) = std::fs::read_to_string(cfg_path)
        && let Ok(ov) = serde_json::from_str::<OverrideFile>(&raw)
    {
        apply_override(&mut snap.antigravity, ov.antigravity);
        apply_override(&mut snap.claude, ov.claude);
        apply_override(&mut snap.codex, ov.codex);
    }

    snap
}

fn override_config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rivet").join("ai-usage.json"))
}

fn apply_override(target: &mut AiProviderUsage, entry: Option<OverrideEntry>) {
    let Some(e) = entry else {
        return;
    };
    if let Some(rem) = e.remaining {
        target.remaining_pct = Some(rem.round().clamp(0.0, 100.0) as u8);
    }
    if let Some(detail) = e.detail
        && !detail.trim().is_empty()
    {
        target.detail = detail.trim().to_string();
    }
}

/// Parses a Codex `token_count` JSONL line's `rate_limits` into `(remaining_pct, detail)`.
pub fn parse_codex_rate_limits_line(line: &str) -> Option<(u8, String)> {
    if !line.contains("\"rate_limits\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let rl = v.pointer("/payload/rate_limits")?;
    let primary = rl.get("primary")?;
    let used = primary.get("used_percent").and_then(|u| u.as_f64())?;
    let remaining = (100.0 - used).round().clamp(0.0, 100.0) as u8;

    let window_label = primary
        .get("window_minutes")
        .and_then(|m| m.as_u64())
        .map(|mins| {
            if mins >= 40_000 {
                "Monthly".to_string()
            } else if mins >= 1_440 {
                format!("{}d window", mins / 1_440)
            } else if mins >= 60 {
                format!("{}h window", mins / 60)
            } else {
                format!("{mins}m")
            }
        })
        .or_else(|| {
            rl.get("plan_type")
                .and_then(|p| p.as_str())
                .map(|p| p.to_string())
        })
        .unwrap_or_else(|| "Remaining".into());

    Some((remaining, window_label))
}

fn read_codex_remaining(sessions_dir: &Path) -> Option<(u8, String)> {
    let latest = find_latest_jsonl(sessions_dir)?;
    let mut file = File::open(latest).ok()?;
    let len = file.metadata().ok()?.len();
    let read_len = len.min(131_072);
    if len > read_len {
        file.seek(SeekFrom::End(-(read_len as i64))).ok()?;
    }
    let mut buf = String::with_capacity(read_len as usize);
    let _ = file.read_to_string(&mut buf);
    for line in buf.lines().rev() {
        if let Some(parsed) = parse_codex_rate_limits_line(line) {
            return Some(parsed);
        }
    }
    None
}

fn find_latest_jsonl(dir: &Path) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    let mut best: Option<(SystemTime, PathBuf)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("jsonl")
                && let Ok(meta) = entry.metadata()
                && let Ok(mtime) = meta.modified()
                && best.as_ref().is_none_or(|(bt, _)| mtime > *bt)
            {
                best = Some((mtime, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn read_claude_local(claude_dir: &Path) -> Option<(Option<u8>, String)> {
    if !claude_dir.is_dir() {
        return None;
    }
    let stats_path = claude_dir.join("stats-cache.json");
    if let Ok(raw) = std::fs::read_to_string(stats_path)
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(arr) = v.get("dailyActivity").and_then(|a| a.as_array())
        && let Some(last) = arr.last()
        && let Some(msgs) = last.get("messageCount").and_then(|m| m.as_u64())
    {
        return Some((None, format!("{msgs} msgs today")));
    }
    Some((None, "Installed".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codex_rate_limits_remaining_percentage() {
        let line = r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":27.0,"window_minutes":43200},"plan_type":"free"}}}"#;
        let (rem, detail) = parse_codex_rate_limits_line(line).expect("should parse rate_limits");
        assert_eq!(rem, 73);
        assert_eq!(detail, "Monthly");
    }
}
