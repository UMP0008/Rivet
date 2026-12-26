use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardEntry {
    pub text: String,
    pub timestamp_secs: u64,
}

impl ClipboardEntry {
    pub fn preview(&self, max_chars: usize) -> String {
        let single_line: String = self
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut chars = single_line.chars();
        let truncated: String = chars.by_ref().take(max_chars).collect();
        if chars.next().is_some() {
            format!("{truncated}…")
        } else {
            truncated
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardHistory {
    pub entries: Vec<ClipboardEntry>,
}

impl ClipboardHistory {
    const MAX_ENTRIES: usize = 30;

    pub fn default_path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("rivet").join("clipboard-history.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::default_path() else {
            return Self::default();
        };
        Self::load_from(&p)
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let Some(p) = Self::default_path() {
            let _ = self.save_to(&p);
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn push(&mut self, text: String) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.len() > 8_192 {
            return false;
        }
        if self.entries.first().is_some_and(|e| e.text == trimmed) {
            return false;
        }
        self.entries.retain(|e| e.text != trimmed);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.entries.insert(
            0,
            ClipboardEntry {
                text: trimmed.to_string(),
                timestamp_secs: now,
            },
        );
        if self.entries.len() > Self::MAX_ENTRIES {
            self.entries.truncate(Self::MAX_ENTRIES);
        }
        self.save();
        true
    }
}

/// Copies `text` to the Wayland clipboard via `wl-copy`.
pub fn copy_to_clipboard(text: &str) {
    if let Ok(mut child) = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        && let Some(mut stdin) = child.stdin.take()
    {
        use std::io::Write;
        let _ = stdin.write_all(text.as_bytes());
    }
}

/// Captures the current Wayland clipboard text once into `ClipboardHistory` if changed.
pub fn snapshot_current_clipboard() -> ClipboardHistory {
    let mut hist = ClipboardHistory::load();
    if let Ok(out) = Command::new("wl-paste")
        .args(["--no-newline"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        hist.push(text);
    }
    hist
}

/// Spawns an event-driven `wl-paste --watch` background listener (0% idle CPU) that records
/// every new clipboard copy into `~/.local/state/rivet/clipboard-history.json`.
pub fn spawn_clipboard_watcher() {
    std::thread::spawn(|| {
        let Ok(mut child) = Command::new("wl-paste")
            .args(["--type", "text", "--watch", "echo", "CHANGED"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        let Some(stdout) = child.stdout.take() else {
            return;
        };
        use std::io::{BufRead, BufReader};
        let reader = BufReader::new(stdout);
        for line in reader.lines() {
            if line.is_err() {
                break;
            }
            let _ = snapshot_current_clipboard();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_and_orders_most_recent_first() {
        let mut hist = ClipboardHistory::default();
        hist.entries.push(ClipboardEntry {
            text: "first".into(),
            timestamp_secs: 1,
        });
        assert!(hist.push("second".into()));
        assert_eq!(hist.entries[0].text, "second");
        assert!(!hist.push("second".into()));
        assert!(hist.push("first".into()));
        assert_eq!(hist.entries[0].text, "first");
        assert_eq!(hist.entries.len(), 2);
    }
}
