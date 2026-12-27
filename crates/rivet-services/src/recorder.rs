use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingKind {
    Screen,
    ScreenRegion,
    Voice,
}

impl RecordingKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::ScreenRegion => "Region",
            Self::Voice => "Voice",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordingCommand {
    ToggleScreen { region: bool, with_audio: bool },
    ToggleVoice,
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RecordingEvent {
    Started {
        kind: RecordingKind,
        audio_enabled: bool,
        path: PathBuf,
    },
    Tick {
        kind: RecordingKind,
        elapsed_secs: u64,
        level: f64,
    },
    Stopped {
        kind: RecordingKind,
        path: PathBuf,
        duration_secs: u64,
    },
    Error(String),
}

struct ActiveRecording {
    kind: RecordingKind,
    child: Child,
    started: Instant,
    output_path: PathBuf,
}

pub fn format_duration(secs: u64) -> String {
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins:02}:{rem:02}")
}

fn timestamp_slug() -> String {
    // Use `date` if available for human-friendly local timestamps; fall back to unix epoch.
    if let Ok(out) = std::process::Command::new("date")
        .arg("+%Y%m%d-%H%M%S")
        .output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}

pub fn build_output_path(kind: RecordingKind) -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME environment variable is not set".to_string())?;
    let stamp = timestamp_slug();
    let (dir, name) = match kind {
        RecordingKind::Screen | RecordingKind::ScreenRegion => (
            home.join("Videos").join("Recordings"),
            format!("rivet-screen-{stamp}.mp4"),
        ),
        RecordingKind::Voice => (
            home.join("Music").join("Recordings"),
            format!("rivet-voice-{stamp}.wav"),
        ),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("failed to create {}: {e}", dir.display()))?;
    Ok(dir.join(name))
}

async fn default_pipewire_monitor_source() -> Option<String> {
    let out = Command::new("pactl")
        .arg("get-default-sink")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if sink.is_empty() {
        None
    } else {
        Some(format!("{sink}.monitor"))
    }
}

async fn pick_region_geometry() -> Result<Option<String>, String> {
    let out = Command::new("slurp")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("failed to launch slurp: {e}"))?;
    if !out.status.success() {
        // User pressed Escape / cancelled region selection.
        return Ok(None);
    }
    let geom = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if geom.is_empty() {
        Ok(None)
    } else {
        Ok(Some(geom))
    }
}

async fn stop_active(active: &mut ActiveRecording) -> (RecordingKind, PathBuf, u64) {
    if let Some(pid) = active.child.id() {
        // Send SIGINT so wf-recorder writes the MP4 moov atom & pw-record finalizes the WAV header.
        let _ = Command::new("kill")
            .args(["-INT", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
    }
    let _ = tokio::time::timeout(Duration::from_secs(4), active.child.wait()).await;
    let _ = active.child.kill().await;
    let dur = active.started.elapsed().as_secs();
    (active.kind, active.output_path.clone(), dur)
}

pub fn spawn_recorder_worker(
    mut cmd_rx: mpsc::Receiver<RecordingCommand>,
    event_tx: mpsc::Sender<RecordingEvent>,
) {
    tokio::spawn(async move {
        let mut active: Option<ActiveRecording> = None;
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                Some(cmd) = cmd_rx.recv() => {
                    match cmd {
                        RecordingCommand::Stop => {
                            if let Some(mut rec) = active.take() {
                                let (kind, path, duration_secs) = stop_active(&mut rec).await;
                                let _ = event_tx.send(RecordingEvent::Stopped { kind, path, duration_secs }).await;
                            }
                        }
                        RecordingCommand::ToggleScreen { region, with_audio } => {
                            if let Some(mut rec) = active.take() {
                                let (kind, path, duration_secs) = stop_active(&mut rec).await;
                                let _ = event_tx.send(RecordingEvent::Stopped { kind, path, duration_secs }).await;
                                continue;
                            }

                            let geom = if region {
                                match pick_region_geometry().await {
                                    Ok(Some(g)) => Some(g),
                                    Ok(None) => continue,
                                    Err(e) => {
                                        let _ = event_tx.send(RecordingEvent::Error(e)).await;
                                        continue;
                                    }
                                }
                            } else {
                                None
                            };

                            let kind = if region {
                                RecordingKind::ScreenRegion
                            } else {
                                RecordingKind::Screen
                            };
                            let path = match build_output_path(kind) {
                                Ok(p) => p,
                                Err(e) => {
                                    let _ = event_tx.send(RecordingEvent::Error(e)).await;
                                    continue;
                                }
                            };

                            let mut proc = Command::new("wf-recorder");
                            if let Some(ref g) = geom {
                                proc.args(["-g", g]);
                            }
                            let mut audio_ok = false;
                            if with_audio {
                                if let Some(mon) = default_pipewire_monitor_source().await {
                                    proc.arg(format!("--audio={mon}"));
                                    audio_ok = true;
                                } else {
                                    proc.arg("--audio");
                                    audio_ok = true;
                                }
                            }
                            proc.arg("-f").arg(&path);
                            proc.stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null());

                            match proc.spawn() {
                                Ok(child) => {
                                    let _ = event_tx.send(RecordingEvent::Started {
                                        kind,
                                        audio_enabled: audio_ok,
                                        path: path.clone(),
                                    }).await;
                                    active = Some(ActiveRecording {
                                        kind,
                                        child,
                                        started: Instant::now(),
                                        output_path: path,
                                    });
                                }
                                Err(e) => {
                                    let _ = event_tx.send(RecordingEvent::Error(format!(
                                        "failed to launch wf-recorder: {e}"
                                    ))).await;
                                }
                            }
                        }
                        RecordingCommand::ToggleVoice => {
                            if let Some(mut rec) = active.take() {
                                let (kind, path, duration_secs) = stop_active(&mut rec).await;
                                let _ = event_tx.send(RecordingEvent::Stopped { kind, path, duration_secs }).await;
                                continue;
                            }

                            let path = match build_output_path(RecordingKind::Voice) {
                                Ok(p) => p,
                                Err(e) => {
                                    let _ = event_tx.send(RecordingEvent::Error(e)).await;
                                    continue;
                                }
                            };

                            let mut proc = Command::new("pw-record");
                            proc.args(["--rate", "48000", "--channels", "1"])
                                .arg(&path)
                                .stdin(Stdio::null())
                                .stdout(Stdio::null())
                                .stderr(Stdio::null());

                            match proc.spawn() {
                                Ok(child) => {
                                    let _ = event_tx.send(RecordingEvent::Started {
                                        kind: RecordingKind::Voice,
                                        audio_enabled: true,
                                        path: path.clone(),
                                    }).await;
                                    active = Some(ActiveRecording {
                                        kind: RecordingKind::Voice,
                                        child,
                                        started: Instant::now(),
                                        output_path: path,
                                    });
                                }
                                Err(e) => {
                                    let _ = event_tx.send(RecordingEvent::Error(format!(
                                        "failed to launch pw-record: {e}"
                                    ))).await;
                                }
                            }
                        }
                    }
                }
                _ = tick.tick(), if active.is_some() => {
                    if let Some(ref mut rec) = active {
                        match rec.child.try_wait() {
                            Ok(Some(_status)) => {
                                let finished = active.take().unwrap();
                                let dur = finished.started.elapsed().as_secs();
                                let _ = event_tx.send(RecordingEvent::Stopped {
                                    kind: finished.kind,
                                    path: finished.output_path,
                                    duration_secs: dur,
                                }).await;
                            }
                            Ok(None) => {
                                let secs = rec.started.elapsed().as_secs();
                                let phase = rec.started.elapsed().as_secs_f64();
                                // Organic breathing pulse for the notch indicator / waveform.
                                let level = 0.35 + 0.55 * (phase * 4.2).sin().abs();
                                let _ = event_tx.send(RecordingEvent::Tick {
                                    kind: rec.kind,
                                    elapsed_secs: secs,
                                    level,
                                }).await;
                            }
                            Err(_) => {}
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_recording_duration_mm_ss() {
        assert_eq!(format_duration(0), "00:00");
        assert_eq!(format_duration(9), "00:09");
        assert_eq!(format_duration(65), "01:05");
        assert_eq!(format_duration(3661), "61:01");
    }

    #[test]
    fn recording_kind_labels() {
        assert_eq!(RecordingKind::Screen.label(), "Screen");
        assert_eq!(RecordingKind::ScreenRegion.label(), "Region");
        assert_eq!(RecordingKind::Voice.label(), "Voice");
    }
}
