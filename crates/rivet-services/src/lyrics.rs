use serde::Deserialize;
use std::path::PathBuf;
use tokio::process::Command;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncedLyrics {
    pub lines: Vec<LyricLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LyricWindow<'a> {
    pub index: usize,
    pub prev: Option<&'a str>,
    pub current: Option<&'a str>,
    pub next: Option<&'a str>,
    /// Normalized progress `0.0..=1.0` through the active lyric line.
    pub line_progress: f64,
}

impl SyncedLyrics {
    pub fn parse_lrc(raw: &str) -> Self {
        let mut lines = Vec::new();
        for raw_line in raw.lines() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let mut rest = trimmed;
            let mut timestamps = Vec::new();
            while rest.starts_with('[') {
                let Some(end) = rest.find(']') else {
                    break;
                };
                let tag = &rest[1..end];
                if let Some(ms) = parse_lrc_timestamp(tag) {
                    timestamps.push(ms);
                    rest = &rest[end + 1..];
                } else {
                    // Metadata tag such as [ar:...] or [ti:...]
                    timestamps.clear();
                    break;
                }
            }
            let text = rest.trim();
            if !timestamps.is_empty() && !text.is_empty() {
                for time_ms in timestamps {
                    lines.push(LyricLine {
                        time_ms,
                        text: text.to_string(),
                    });
                }
            }
        }
        lines.sort_by_key(|l| l.time_ms);
        Self { lines }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Returns the previous, active, and next lyric lines for a playback timestamp in milliseconds.
    pub fn window_at(&self, pos_ms: u64) -> Option<LyricWindow<'_>> {
        if self.lines.is_empty() {
            return None;
        }
        // Find the last line whose timestamp <= pos_ms.
        let idx = match self.lines.binary_search_by_key(&pos_ms, |l| l.time_ms) {
            Ok(i) => i,
            Err(0) => {
                // Before the first lyric line starts: show upcoming first line gently.
                return Some(LyricWindow {
                    index: 0,
                    prev: None,
                    current: None,
                    next: Some(self.lines[0].text.as_str()),
                    line_progress: 0.0,
                });
            }
            Err(i) => i - 1,
        };

        let start = self.lines[idx].time_ms;
        let end = self
            .lines
            .get(idx + 1)
            .map(|l| l.time_ms)
            .unwrap_or_else(|| start.saturating_add(4_000));
        let span = end.saturating_sub(start).max(250) as f64;
        let line_progress = (pos_ms.saturating_sub(start) as f64 / span).clamp(0.0, 1.0);

        Some(LyricWindow {
            index: idx,
            prev: idx.checked_sub(1).map(|i| self.lines[i].text.as_str()),
            current: Some(self.lines[idx].text.as_str()),
            next: self.lines.get(idx + 1).map(|l| l.text.as_str()),
            line_progress,
        })
    }
}

fn parse_lrc_timestamp(tag: &str) -> Option<u64> {
    let (min_str, sec_str) = tag.split_once(':')?;
    let mins: u64 = min_str.trim().parse().ok()?;
    let (sec_whole, frac_ms) = if let Some((s, f)) = sec_str.split_once('.') {
        let secs: u64 = s.trim().parse().ok()?;
        let f_trim = f.trim();
        let ms = match f_trim.len() {
            0 => 0,
            1 => f_trim.parse::<u64>().ok()? * 100,
            2 => f_trim.parse::<u64>().ok()? * 10,
            _ => f_trim[..3].parse::<u64>().ok()?,
        };
        (secs, ms)
    } else {
        (sec_str.trim().parse::<u64>().ok()?, 0)
    };
    Some(mins.saturating_mul(60_000) + sec_whole.saturating_mul(1_000) + frac_ms)
}

#[derive(Deserialize)]
struct LrcLibResponse {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
}

fn lyrics_cache_path(title: &str, artist: &str) -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("rivet")
        .join("lyrics");
    let slug = format!(
        "{}__{}",
        sanitize_slug(artist),
        sanitize_slug(title)
    );
    base.join(format!("{slug}.lrc"))
}

fn sanitize_slug(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(64));
    for ch in s.chars().take(64) {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    out.trim_matches('_').to_string()
}

/// Loads synced `.lrc` lyrics from disk cache or fetches them non-blockingly from LRCLIB.
pub async fn fetch_synced_lyrics(title: &str, artist: &str, duration_ms: u64) -> Option<SyncedLyrics> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let cache_path = lyrics_cache_path(title, artist);
    if let Ok(cached) = tokio::fs::read_to_string(&cache_path).await {
        let parsed = SyncedLyrics::parse_lrc(&cached);
        return (!parsed.is_empty()).then_some(parsed);
    }

    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--max-time", "4", "-G", "https://lrclib.net/api/get"])
        .arg("--data-urlencode")
        .arg(format!("track_name={title}"));
    if !artist.trim().is_empty() {
        cmd.arg("--data-urlencode")
            .arg(format!("artist_name={}", artist.trim()));
    }
    if duration_ms >= 1_000 {
        cmd.arg("--data-urlencode")
            .arg(format!("duration={}", duration_ms / 1_000));
    }
    cmd.kill_on_drop(true);

    let output = cmd.output().await.ok()?;
    if !output.status.success() {
        return None;
    }
    let resp: LrcLibResponse = serde_json::from_slice(&output.stdout).ok()?;
    let raw_lrc = resp.synced_lyrics?;
    let parsed = SyncedLyrics::parse_lrc(&raw_lrc);
    if parsed.is_empty() {
        return None;
    }

    if let Some(parent) = cache_path.parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let _ = tokio::fs::write(&cache_path, &raw_lrc).await;
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_multi_timestamp_lrc_lines() {
        let raw = r#"
[ar:Karan Aujla]
[ti:Softly]
[00:10.50] First line here
[00:15.00][00:30.250] Repeated hook
[00:20.00] Second line
"#;
        let lyrics = SyncedLyrics::parse_lrc(raw);
        assert_eq!(lyrics.lines.len(), 4);
        assert_eq!(lyrics.lines[0].time_ms, 10_500);
        assert_eq!(lyrics.lines[1].time_ms, 15_000);
        assert_eq!(lyrics.lines[2].time_ms, 20_000);
        assert_eq!(lyrics.lines[3].time_ms, 30_250);
        assert_eq!(lyrics.lines[3].text, "Repeated hook");
    }

    #[test]
    fn window_at_returns_prev_current_next_and_progress() {
        let raw = "[00:05.00] Alpha\n[00:10.00] Beta\n[00:15.00] Gamma\n";
        let lyrics = SyncedLyrics::parse_lrc(raw);

        let before = lyrics.window_at(2_000).unwrap();
        assert_eq!(before.current, None);
        assert_eq!(before.next, Some("Alpha"));

        let mid = lyrics.window_at(12_500).unwrap();
        assert_eq!(mid.prev, Some("Alpha"));
        assert_eq!(mid.current, Some("Beta"));
        assert_eq!(mid.next, Some("Gamma"));
        assert!((mid.line_progress - 0.5).abs() < 0.01);
    }
}
