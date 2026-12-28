//! Continuous low-CPU PipeWire mic capture, adaptive energy VAD, wake-word detection,
//! and fast Groq Whisper (`whisper-large-v3-turbo`) speech-to-text for Mira.

use crate::ai::CompanionAiConfig;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SAMPLE_RATE: u32 = 16_000;
const FRAME_SAMPLES: usize = 800; // 50 ms at 16 kHz mono
const FRAME_BYTES: usize = FRAME_SAMPLES * 2; // s16le
const PRE_BUFFER_FRAMES: usize = 8; // 400 ms pre-roll so wake word onset is never clipped
const SPEECH_START_FRAMES: usize = 2; // 100 ms above threshold to trigger capture
const STANDBY_SILENCE_END_FRAMES: usize = 10; // 500 ms silence snaps wake-word detection fast
const LISTENING_SILENCE_END_FRAMES: usize = 14; // 700 ms silence ends spoken command
const MIN_UTTERANCE_SAMPLES: usize = (SAMPLE_RATE as usize * 220) / 1000; // 220 ms
const MAX_STANDBY_SAMPLES: usize = SAMPLE_RATE as usize * 6; // 6 s
const MAX_LISTENING_SAMPLES: usize = SAMPLE_RATE as usize * 10; // 10 s

static WAV_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicePhase {
    Off,
    Standby,
    Listening,
    Transcribing,
}

#[derive(Clone, Debug)]
pub enum VoiceEvent {
    Phase(VoicePhase),
    Level(f32),
    WakeHeard,
    Transcript(String),
    Error(String),
}

pub struct VoiceController {
    running: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    force_listen: Arc<AtomicBool>,
}

impl VoiceController {
    pub fn start(
        enabled_initially: bool,
        ai_speaking: Arc<AtomicBool>,
        ai_busy: Arc<AtomicBool>,
    ) -> (Self, mpsc::Receiver<VoiceEvent>) {
        let running = Arc::new(AtomicBool::new(true));
        let enabled = Arc::new(AtomicBool::new(enabled_initially));
        let force_listen = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel();

        let r_flag = running.clone();
        let e_flag = enabled.clone();
        let f_flag = force_listen.clone();

        std::thread::Builder::new()
            .name("mira-voice".into())
            .spawn(move || {
                voice_worker_loop(r_flag, e_flag, f_flag, ai_speaking, ai_busy, tx);
            })
            .ok();

        (
            Self {
                running,
                enabled,
                force_listen,
            },
            rx,
        )
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn trigger_listen(&self) {
        self.enabled.store(true, Ordering::Relaxed);
        self.force_listen.store(true, Ordering::Relaxed);
    }
}

impl Drop for VoiceController {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        self.enabled.store(false, Ordering::Relaxed);
    }
}

fn spawn_mic_recorder() -> Option<Child> {
    Command::new("pw-record")
        .args([
            "--format=s16",
            "--rate=16000",
            "--channels=1",
            "--media-role=Communication",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn stop_child(child: &mut Option<Child>) {
    if let Some(mut c) = child.take() {
        let _ = c.kill();
        let _ = c.wait();
    }
}

fn voice_worker_loop(
    running: Arc<AtomicBool>,
    enabled: Arc<AtomicBool>,
    force_listen: Arc<AtomicBool>,
    ai_speaking: Arc<AtomicBool>,
    ai_busy: Arc<AtomicBool>,
    tx: mpsc::Sender<VoiceEvent>,
) {
    let mut recorder: Option<Child> = None;
    let mut phase = VoicePhase::Off;
    let mut active_listen_until: Option<Instant> = None;
    let mut suppress_until: Option<Instant> = None;

    let mut noise_floor: f32 = 0.006;
    let mut pre_ring: Vec<Vec<i16>> = Vec::with_capacity(PRE_BUFFER_FRAMES);
    let mut speech_buf: Vec<i16> = Vec::new();
    let mut in_speech = false;
    let mut above_streak: usize = 0;
    let mut quiet_streak: usize = 0;
    let mut frame_buf = [0u8; FRAME_BYTES];

    let set_phase = |tx: &mpsc::Sender<VoiceEvent>, cur: &mut VoicePhase, next: VoicePhase| {
        if *cur != next {
            *cur = next;
            let _ = tx.send(VoiceEvent::Phase(next));
        }
    };

    while running.load(Ordering::Relaxed) {
        if !enabled.load(Ordering::Relaxed) {
            stop_child(&mut recorder);
            active_listen_until = None;
            in_speech = false;
            speech_buf.clear();
            pre_ring.clear();
            set_phase(&tx, &mut phase, VoicePhase::Off);
            std::thread::sleep(Duration::from_millis(180));
            continue;
        }

        let cfg = CompanionAiConfig::load_or_create();
        if !cfg.voice_enabled && !force_listen.load(Ordering::Relaxed) {
            stop_child(&mut recorder);
            set_phase(&tx, &mut phase, VoicePhase::Off);
            std::thread::sleep(Duration::from_millis(500));
            continue;
        }

        if recorder.is_none() {
            match spawn_mic_recorder() {
                Some(child) => {
                    recorder = Some(child);
                    set_phase(&tx, &mut phase, VoicePhase::Standby);
                }
                None => {
                    let _ = tx.send(VoiceEvent::Error("pw-record unavailable".into()));
                    std::thread::sleep(Duration::from_secs(3));
                    continue;
                }
            }
        }

        if force_listen.swap(false, Ordering::Relaxed) {
            let secs = cfg.listen_timeout_secs.clamp(3, 30);
            active_listen_until = Some(Instant::now() + Duration::from_secs(secs));
            in_speech = false;
            speech_buf.clear();
            above_streak = 0;
            quiet_streak = 0;
            set_phase(&tx, &mut phase, VoicePhase::Listening);
        }

        if let Some(deadline) = active_listen_until
            && Instant::now() >= deadline
            && !in_speech
        {
            active_listen_until = None;
            set_phase(&tx, &mut phase, VoicePhase::Standby);
        }

        let read_ok = if let Some(ref mut child) = recorder {
            if let Some(ref mut stdout) = child.stdout {
                stdout.read_exact(&mut frame_buf).is_ok()
            } else {
                false
            }
        } else {
            false
        };

        if !read_ok {
            stop_child(&mut recorder);
            in_speech = false;
            speech_buf.clear();
            std::thread::sleep(Duration::from_millis(400));
            continue;
        }

        // Suppress self-echo while Mira is speaking or processing a reply (+450 ms tail).
        if ai_speaking.load(Ordering::Relaxed) || ai_busy.load(Ordering::Relaxed) {
            suppress_until = Some(Instant::now() + Duration::from_millis(450));
            in_speech = false;
            speech_buf.clear();
            above_streak = 0;
            quiet_streak = 0;
            continue;
        }
        if let Some(until) = suppress_until {
            if Instant::now() < until {
                continue;
            }
            suppress_until = None;
        }

        let mut samples = Vec::with_capacity(FRAME_SAMPLES);
        let mut sum_sq: f64 = 0.0;
        for &chunk in frame_buf.as_chunks::<2>().0 {
            let s = i16::from_le_bytes(chunk);
            samples.push(s);
            let n = s as f64 / 32768.0;
            sum_sq += n * n;
        }
        let rms = (sum_sq / FRAME_SAMPLES as f64).sqrt() as f32;

        let base_thresh = cfg.vad_threshold.clamp(0.004, 0.15);
        let eff_thresh = base_thresh.max(noise_floor * 2.0).clamp(0.005, 0.20);

        if active_listen_until.is_some() {
            let norm_level = ((rms / (eff_thresh * 3.2)).clamp(0.0, 1.0)).powf(0.75);
            let _ = tx.send(VoiceEvent::Level(norm_level));
        }

        if !in_speech {
            if rms >= eff_thresh {
                above_streak += 1;
                pre_ring.push(samples);
                if pre_ring.len() > PRE_BUFFER_FRAMES {
                    pre_ring.remove(0);
                }
                if above_streak >= SPEECH_START_FRAMES {
                    in_speech = true;
                    quiet_streak = 0;
                    speech_buf.clear();
                    for f in pre_ring.drain(..) {
                        speech_buf.extend_from_slice(&f);
                    }
                }
            } else {
                above_streak = 0;
                noise_floor = (noise_floor * 0.96 + rms * 0.04).clamp(0.0015, 0.025);
                pre_ring.push(samples);
                if pre_ring.len() > PRE_BUFFER_FRAMES {
                    pre_ring.remove(0);
                }
            }
        } else {
            speech_buf.extend_from_slice(&samples);
            if rms < eff_thresh * 0.72 {
                quiet_streak += 1;
            } else {
                quiet_streak = 0;
            }

            let is_listening = active_listen_until.is_some();
            let silence_end = if is_listening {
                LISTENING_SILENCE_END_FRAMES
            } else {
                STANDBY_SILENCE_END_FRAMES
            };
            let max_samples = if is_listening {
                MAX_LISTENING_SAMPLES
            } else {
                MAX_STANDBY_SAMPLES
            };

            if quiet_streak >= silence_end || speech_buf.len() >= max_samples {
                in_speech = false;
                above_streak = 0;
                quiet_streak = 0;

                if speech_buf.len() < MIN_UTTERANCE_SAMPLES {
                    speech_buf.clear();
                    continue;
                }

                let utterance = std::mem::take(&mut speech_buf);
                let live_cfg = CompanionAiConfig::load_or_create();
                let Some(api_key) = live_cfg.resolved_api_key() else {
                    if is_listening {
                        let _ = tx.send(VoiceEvent::Error(
                            "Set groq_api_key in companion-ai.toml for voice~".into(),
                        ));
                        active_listen_until = None;
                        set_phase(&tx, &mut phase, VoicePhase::Standby);
                    }
                    continue;
                };

                if is_listening {
                    set_phase(&tx, &mut phase, VoicePhase::Transcribing);
                }

                match transcribe_groq_whisper(&api_key, &live_cfg, &utterance) {
                    Ok(raw_text) => {
                        let cleaned = raw_text.trim();
                        if cleaned.is_empty() || is_whisper_hallucination(cleaned) {
                            if is_listening {
                                set_phase(&tx, &mut phase, VoicePhase::Listening);
                            }
                            continue;
                        }

                        if is_listening {
                            // If the user repeated just the wake word while already listening,
                            // extend the listening window instead of sending "mira" to the LLM.
                            match extract_wake_command(cleaned, &live_cfg.wake_words) {
                                Some(rest) if rest.is_empty() => {
                                    let secs = live_cfg.listen_timeout_secs.clamp(3, 30);
                                    active_listen_until =
                                        Some(Instant::now() + Duration::from_secs(secs));
                                    set_phase(&tx, &mut phase, VoicePhase::Listening);
                                }
                                Some(rest) => {
                                    active_listen_until = None;
                                    set_phase(&tx, &mut phase, VoicePhase::Standby);
                                    let _ = tx.send(VoiceEvent::Transcript(rest));
                                }
                                None => {
                                    active_listen_until = None;
                                    set_phase(&tx, &mut phase, VoicePhase::Standby);
                                    let _ = tx.send(VoiceEvent::Transcript(cleaned.to_string()));
                                }
                            }
                        } else if let Some(rest) =
                            extract_wake_command(cleaned, &live_cfg.wake_words)
                        {
                            if rest.is_empty() {
                                let secs = live_cfg.listen_timeout_secs.clamp(3, 30);
                                active_listen_until =
                                    Some(Instant::now() + Duration::from_secs(secs));
                                let _ = tx.send(VoiceEvent::WakeHeard);
                                set_phase(&tx, &mut phase, VoicePhase::Listening);
                            } else {
                                let _ = tx.send(VoiceEvent::WakeHeard);
                                let _ = tx.send(VoiceEvent::Transcript(rest));
                            }
                        }
                    }
                    Err(e) => {
                        if is_listening {
                            let _ = tx.send(VoiceEvent::Error(e));
                            active_listen_until = None;
                            set_phase(&tx, &mut phase, VoicePhase::Standby);
                        }
                    }
                }
            }
        }
    }

    stop_child(&mut recorder);
}

fn encode_wav_s16_mono(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let file_size = 36 + data_bytes;
    let byte_rate = sample_rate * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

fn transcribe_groq_whisper(
    api_key: &str,
    cfg: &CompanionAiConfig,
    samples: &[i16],
) -> Result<String, String> {
    let wav = encode_wav_s16_mono(samples, SAMPLE_RATE);
    let seq = WAV_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = PathBuf::from(format!(
        "/tmp/rivet-mira-stt-{}-{seq}.wav",
        std::process::id()
    ));

    std::fs::write(&tmp_path, &wav).map_err(|e| format!("WAV write failed: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }

    let model = if cfg.stt_model.trim().is_empty() {
        "whisper-large-v3-turbo"
    } else {
        cfg.stt_model.trim()
    };
    // Single non-repeating hint prevents Whisper from echoing "mira, mira, mira".
    let hint = cfg
        .wake_words
        .first()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Mira")
        .to_string();
    let file_arg = format!("file=@{}", tmp_path.display());

    let output = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "12",
            "-X",
            "POST",
            "https://api.groq.com/openai/v1/audio/transcriptions",
            "-H",
            &format!("Authorization: Bearer {api_key}"),
            "-F",
            &file_arg,
            "-F",
            &format!("model={model}"),
            "-F",
            "language=en",
            "-F",
            "response_format=json",
            "-F",
            &format!("prompt={hint}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();

    let _ = std::fs::remove_file(&tmp_path);

    let out = output.map_err(|e| format!("STT curl failed: {e}"))?;
    if !out.status.success() {
        return Err("Voice transcription failed".into());
    }
    let body = String::from_utf8_lossy(&out.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&body).map_err(|_| "Invalid STT response".to_string())?;
    if let Some(err) = parsed.pointer("/error/message").and_then(|v| v.as_str()) {
        return Err(format!("STT: {err}"));
    }
    Ok(parsed
        .get("text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string())
}

fn is_whisper_hallucination(text: &str) -> bool {
    let norm: String = text
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let trimmed = norm.trim();
    matches!(
        trimmed,
        "" | "you"
            | "thank you"
            | "thanks"
            | "thanks for watching"
            | "thank you for watching"
            | "bye"
            | "subtitles by"
            | "amaraorg"
    )
}

/// Checks whether `transcript` contains any configured wake word (with phonetic aliases for
/// `"mira"`). Returns `Some(remainder)` where `remainder` is empty if only the wake word was
/// spoken, or the follow-up command spoken in the same breath.
pub fn extract_wake_command(transcript: &str, wake_words: &[String]) -> Option<String> {
    let mut candidates: Vec<String> = wake_words
        .iter()
        .map(|w| normalize_phrase(w))
        .filter(|w| !w.is_empty())
        .collect();
    if candidates.is_empty() {
        candidates.push("hey mira".into());
        candidates.push("mira".into());
    }
    // Add common Whisper phonetic variants when "mira" is among the wake words.
    let has_mira = candidates.iter().any(|c| c.contains("mira"));
    if has_mira {
        for alias in [
            "hey meera",
            "hey myra",
            "hey mirra",
            "hey mirror",
            "ok mira",
            "okay mira",
            "meera",
            "myra",
            "mirra",
        ] {
            if !candidates.iter().any(|c| c == alias) {
                candidates.push(alias.into());
            }
        }
    }
    // Longest phrase first so "hey mira" matches before "mira".
    candidates.sort_by_key(|c| std::cmp::Reverse(c.len()));

    let mut current = transcript;
    let mut matched_any = false;

    // Repeatedly strip wake words at the start so "Hey Mira, mira, mira" yields "" (enter Listening)
    // instead of forwarding "mira, mira" to the LLM as a command.
    loop {
        let tokens = tokenize_with_spans(current);
        if tokens.is_empty() {
            break;
        }
        let max_start = if matched_any { 0 } else { 2 };
        let mut found_end: Option<usize> = None;

        'search: for cand in &candidates {
            let cand_words: Vec<&str> = cand.split_whitespace().collect();
            if cand_words.is_empty() || cand_words.len() > tokens.len() {
                continue;
            }
            let limit = (tokens.len() - cand_words.len()).min(max_start);
            for start in 0..=limit {
                let matched = cand_words
                    .iter()
                    .enumerate()
                    .all(|(i, w)| tokens[start + i].0 == *w);
                if matched {
                    found_end = Some(tokens[start + cand_words.len() - 1].2);
                    break 'search;
                }
            }
        }

        if let Some(end_byte) = found_end {
            matched_any = true;
            current = current[end_byte..]
                .trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ':' | ';')
                })
                .trim();
        } else {
            break;
        }
    }

    if !matched_any {
        return None;
    }

    // Treat tiny filler-only remainders after a wake word as standalone wake (enter Listening).
    let norm_rest = normalize_phrase(current);
    if norm_rest.is_empty()
        || matches!(
            norm_rest.as_str(),
            "hey" | "hi" | "uh" | "um" | "ok" | "okay"
        )
    {
        Some(String::new())
    } else {
        Some(current.to_string())
    }
}

fn normalize_phrase(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c.to_ascii_lowercase()
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn tokenize_with_spans(s: &str) -> Vec<(String, usize, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, ch) in s.char_indices() {
        if ch.is_alphanumeric() {
            if start.is_none() {
                start = Some(idx);
            }
        } else if let Some(st) = start.take() {
            out.push((s[st..idx].to_ascii_lowercase(), st, idx));
        }
    }
    if let Some(st) = start {
        out.push((s[st..].to_ascii_lowercase(), st, s.len()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_encoding_writes_valid_riff_header() {
        let wav = encode_wav_s16_mono(&[0, 1000, -1000, 500], 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(wav.len(), 44 + 8);
    }

    #[test]
    fn wake_word_matches_one_shot_and_standalone_utterances() {
        let words = vec!["hey mira".into(), "mira".into()];
        assert_eq!(
            extract_wake_command("Hey Mira, open Firefox", &words),
            Some("open Firefox".into())
        );
        assert_eq!(extract_wake_command("Hey Mira!", &words), Some("".into()));
        assert_eq!(
            extract_wake_command("Mira what's the weather?", &words),
            Some("what's the weather?".into())
        );
        assert_eq!(
            extract_wake_command("Hey Meera, play some jazz", &words),
            Some("play some jazz".into())
        );
        assert_eq!(
            extract_wake_command("Hey Mira, mira, mira", &words),
            Some("".into())
        );
        assert_eq!(extract_wake_command("mira, mira", &words), Some("".into()));
        assert_eq!(
            extract_wake_command("Hey Mira, Mira, open terminal", &words),
            Some("open terminal".into())
        );
    }

    #[test]
    fn wake_word_ignores_unrelated_speech_and_hallucinations() {
        let words = vec!["hey mira".into(), "mira".into()];
        assert_eq!(extract_wake_command("open firefox please", &words), None);
        assert!(is_whisper_hallucination("Thank you."));
        assert!(is_whisper_hallucination("Thanks for watching!"));
        assert!(!is_whisper_hallucination("Hey Mira"));
    }
}
