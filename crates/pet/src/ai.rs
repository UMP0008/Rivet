//! Lightweight Groq Agentic LLM + Kokoro TTS + Desktop Tool Engine for Rivet's companion.
//! Uses `curl`, Hyprland (`hyprctl`), PipeWire (`wpctl`, `pw-play`), `playerctl`, `rivetctl`,
//! and standard Wayland CLI tools on background threads (zero extra Rust crate bloat).

use crate::model::PetMood;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

const AGENT_RULES: &str = "\
Keep your final reply concise, natural, and expressive (1-2 short sentences, under 200 characters) so it fits cleanly in a desktop speech bubble and sounds natural when spoken aloud. \
Avoid markdown formatting, asterisks, or stage directions. \
ALWAYS begin your final reply with exactly one emotion tag in square brackets chosen from: \
[happy], [curious], [shy], [surprised], [angry], [sleepy], [vibing], [idle]. \
Use [angry] when teased, insulted, or annoyed; [shy] when complimented or flustered; [surprised] when shocked or amazed; [happy] when chatting warmly; [curious] when asked a question; [vibing] when talking about music; [sleepy] when tired or late at night; [idle] otherwise. \
\
You are a full desktop agent with TWO kinds of tags: \
1) OBSERVATION TOOLS (if you need live info before answering, emit ONLY one [tool:...] tag and wait for its result): \
[tool:sysinfo] (CPU, RAM, battery, time, active workspace/window), \
[tool:windows] (list open Hyprland windows), \
[tool:nowplaying] (current playing song/artist), \
[tool:weather] (current local weather), \
[tool:clipboard] (read Wayland clipboard text), \
[tool:ls:<dir>] (list files in a directory, supports ~), \
[tool:read:<file>] (read text file snippet, supports ~), \
[tool:git:<dir>] (git branch, status, and latest commit in a repo), \
[tool:shell:<command>] (run a shell command if enabled in config). \
\
2) DESKTOP ACTIONS (append one or more [cmd:...] tags at the end of your final reply when the user asks you to do something): \
[cmd:open:<app_name>] (launch app), \
[cmd:focus:<window_class>] (focus an open Hyprland window), \
[cmd:close:<window_class>] (close Hyprland window by class), \
[cmd:workspace:<1-10|next|prev>] (switch Hyprland workspace), \
[cmd:fullscreen] (toggle fullscreen on active window), \
[cmd:float] (toggle floating on active window), \
[cmd:volume:<up|down|mute|0-100>] (control audio volume), \
[cmd:brightness:<up|down|0-100>] (control screen brightness), \
[cmd:screenshot:<full|region>] (capture screenshot), \
[cmd:copy:<text>] (copy text to clipboard), \
[cmd:notify:<title>|<message>] (send desktop notification), \
[cmd:timer:<seconds>|<message>] (set reminder timer), \
[cmd:write:<~/path>|<text>] (write a text note inside home dir), \
[cmd:play:<song or artist>] (search/play music), \
[cmd:media:<toggle|next|prev|pause|play>] (control active media), \
[cmd:search:<query>] (web search), \
[cmd:url:<https://...>] (open website), \
[cmd:power:<lock|suspend>] (lock screen or suspend PC), \
[cmd:rivet:<overview|finder|dock|controls|wallpaper|island|lock>] (control Rivet shell). \
Only emit [tool:...] or [cmd:...] tags when genuinely needed.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CompanionAiConfig {
    /// Groq API key. If empty, falls back to the `GROQ_API_KEY` environment variable.
    pub groq_api_key: String,
    /// Groq chat model (fast, expressive default).
    pub groq_model: String,
    /// Companion display name used in her persona.
    pub name: String,
    /// Optional name she calls you by.
    pub user_name: String,
    /// Built-in personality preset: `"cozy"`, `"tsundere"`, `"energetic"`, `"calm"`, or `"custom"`.
    pub personality_preset: String,
    /// Custom personality description. Appends to the preset (or replaces it when `personality_preset = "custom"`).
    pub personality: String,
    /// Opt-in flag allowing `[tool:shell:<cmd>]` execution for full terminal agent capabilities.
    pub allow_shell_commands: bool,
    /// Kokoro TTS mode: `"http"` (Kokoro-FastAPI), `"script"` (local CLI/Python), or `"off"`.
    pub tts_mode: String,
    /// OpenAI-compatible Kokoro TTS endpoint (used when `tts_mode = "http"`).
    pub kokoro_url: String,
    /// Kokoro voice fitting Rivet: `"af_sky"` (cute/bright), `"af_sky+af_heart"` (blended), `"af_nicole"` (soft).
    pub kokoro_voice: String,
    /// Speech playback speed (0.8 .. 1.3).
    pub kokoro_speed: f32,
    /// Pitch shift in semitones for local script mode (e.g. `2.5` for a cute higher-pitched anime tone).
    pub kokoro_pitch: f32,
    /// Optional custom command for `tts_mode = "script"` (receives text on stdin, args: voice, out.wav, speed, pitch).
    pub tts_script: String,
    /// Enable continuous low-CPU PipeWire wake-word & voice listening for Mira.
    pub voice_enabled: bool,
    /// Case-insensitive wake phrases that activate Mira (e.g. `["hey mira", "mira"]`).
    pub wake_words: Vec<String>,
    /// Groq Whisper STT model used for voice recognition.
    pub stt_model: String,
    /// Minimum RMS microphone energy floor for voice activity detection (`0.005..0.15`).
    pub vad_threshold: f32,
    /// Seconds Mira stays actively listening after hearing a standalone wake word.
    pub listen_timeout_secs: u64,
}

impl Default for CompanionAiConfig {
    fn default() -> Self {
        Self {
            groq_api_key: String::new(),
            groq_model: "openai/gpt-oss-120b".into(),
            name: "Mira".into(),
            user_name: String::new(),
            personality_preset: "cozy".into(),
            personality: String::new(),
            allow_shell_commands: false,
            tts_mode: "http".into(),
            kokoro_url: "http://127.0.0.1:8880/v1/audio/speech".into(),
            kokoro_voice: "af_sky".into(),
            kokoro_speed: 1.05,
            kokoro_pitch: 2.5,
            tts_script: String::new(),
            voice_enabled: true,
            wake_words: vec!["hey mira".into(), "mira".into()],
            stt_model: "whisper-large-v3-turbo".into(),
            vad_threshold: 0.010,
            listen_timeout_secs: 9,
        }
    }
}

impl CompanionAiConfig {
    pub fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("rivet").join("companion-ai.toml"))
    }

    pub fn load_or_create() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(cfg) = toml::from_str::<Self>(&raw)
        {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            return cfg;
        }
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let template = "\
# Rivet Companion AI (Groq) + Agent Tools + Voice (Kokoro TTS) Configuration
# Changes here apply live on your next message (no restart needed).

groq_api_key = \"\"
groq_model = \"openai/gpt-oss-120b\"

# --- Personality ---
name = \"Mira\"
user_name = \"\"
# Presets: \"cozy\" (warm & chill), \"tsundere\" (playfully sassy), \"energetic\" (upbeat), \"calm\" (dry wit), or \"custom\"
personality_preset = \"cozy\"
# Optional custom personality traits (appends to preset, or fully defines her when preset = \"custom\")
personality = \"\"

# --- Agent Permissions ---
# Set true to allow Rivet to run arbitrary shell commands via [tool:shell:...]
allow_shell_commands = false

# --- Kokoro TTS Voice ---
# Backend: \"http\" (Kokoro-FastAPI), \"script\" (local script), or \"off\"
tts_mode = \"http\"
kokoro_url = \"http://127.0.0.1:8880/v1/audio/speech\"
# Voices fitting Rivet: \"af_sky\" (cute & bright), \"af_sky+af_heart\" (blended), \"af_nicole\" (soft)
kokoro_voice = \"af_sky\"
kokoro_speed = 1.05
# Pitch lift in semitones (0.0 = natural, 2.0..4.0 = cute higher-pitched anime tone)
kokoro_pitch = 2.5
# Optional executable script when tts_mode = \"script\" (args: <voice> <output.wav>, text on stdin)
tts_script = \"\"

# --- Wake Word & Voice Listening (PipeWire + Groq Whisper) ---
voice_enabled = true
wake_words = [\"hey mira\", \"mira\"]
stt_model = \"whisper-large-v3-turbo\"
vad_threshold = 0.010
listen_timeout_secs = 9
";
            let _ = std::fs::write(&path, template);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
        Self::default()
    }

    pub fn resolved_api_key(&self) -> Option<String> {
        let trimmed = self.groq_api_key.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
        std::env::var("GROQ_API_KEY")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatTurn {
    pub role: String,
    pub content: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatHistory {
    pub turns: Vec<ChatTurn>,
}

impl ChatHistory {
    const MAX_TURNS: usize = 24;

    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
        Some(base.join("rivet").join("pet-chat-history.json"))
    }

    pub fn load() -> Self {
        let Some(p) = Self::path() else {
            return Self::default();
        };
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = Self::path() else {
            return;
        };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = p.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, p);
            }
        }
    }

    pub fn push(&mut self, role: &str, content: String) {
        self.turns.push(ChatTurn {
            role: role.to_string(),
            content,
        });
        if self.turns.len() > Self::MAX_TURNS {
            let excess = self.turns.len() - Self::MAX_TURNS;
            self.turns.drain(0..excess);
        }
        self.save();
    }

    pub fn clear(&mut self) {
        self.turns.clear();
        self.save();
    }

    /// Returns user-sent prompts in chronological order for Up/Down arrow recall.
    pub fn user_prompts(&self) -> Vec<&str> {
        self.turns
            .iter()
            .filter(|t| t.role == "user")
            .map(|t| t.content.as_str())
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentTool {
    SysInfo,
    ListWindows,
    NowPlaying,
    Weather,
    ReadClipboard,
    ListDir(String),
    ReadFile(String),
    GitStatus(String),
    Shell(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompanionCommand {
    OpenApp(String),
    FocusWindow(String),
    CloseWindow(String),
    SwitchWorkspace(String),
    ToggleFullscreen,
    ToggleFloat,
    Volume(String),
    Brightness(String),
    Screenshot(String),
    CopyClipboard(String),
    Notify(String, String),
    Timer(u64, String),
    WriteFile(String, String),
    PlayQuery(String),
    MediaControl(String),
    WebSearch(String),
    OpenUrl(String),
    Power(String),
    RivetRegion(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiReply {
    pub mood: PetMood,
    pub text: String,
    pub commands: Vec<CompanionCommand>,
}

/// Parses an emotion-prefixed reply and any `[cmd:...]` tags, stripping tags from spoken text.
pub fn parse_emotion_reply(raw: &str) -> AiReply {
    let mut s = raw.trim().to_string();
    let mut mood = PetMood::Idle;

    if let Some(rest) = s.strip_prefix('[')
        && let Some((tag, body)) = rest.split_once(']')
    {
        let lower = tag.trim().to_ascii_lowercase();
        if !lower.starts_with("cmd:") && !lower.starts_with("tool:") {
            mood = match lower.as_str() {
                "happy" | "joy" | "smile" => PetMood::Happy,
                "curious" | "thinking" | "question" => PetMood::Curious,
                "shy" | "blush" | "flustered" => PetMood::Shy,
                "surprised" | "shocked" | "wow" => PetMood::Surprised,
                "angry" | "annoyed" | "mad" | "pout" => PetMood::Angry,
                "sleepy" | "tired" => PetMood::Sleepy,
                "vibing" | "excited" | "music" => PetMood::Vibing,
                _ => PetMood::Idle,
            };
            s = body.trim().to_string();
        }
    }

    let mut commands = Vec::new();
    while let Some(start) = s.find("[cmd:") {
        let Some(rel_end) = s[start..].find(']') else {
            break;
        };
        let end = start + rel_end;
        let cmd_inner = s[start + 5..end].trim();
        if let Some(cmd) = parse_command_tag(cmd_inner) {
            commands.push(cmd);
        }
        let mut cleaned = String::with_capacity(s.len());
        cleaned.push_str(s[..start].trim_end());
        let tail = s[end + 1..].trim_start();
        if !tail.is_empty() {
            if !cleaned.is_empty() {
                cleaned.push(' ');
            }
            cleaned.push_str(tail);
        }
        s = cleaned.trim().to_string();
    }

    // Strip any stray [tool:...] tag if the model echoed one in a final turn
    while let Some(start) = s.find("[tool:") {
        let Some(rel_end) = s[start..].find(']') else {
            break;
        };
        let end = start + rel_end;
        let mut cleaned = String::with_capacity(s.len());
        cleaned.push_str(s[..start].trim_end());
        let tail = s[end + 1..].trim_start();
        if !tail.is_empty() {
            if !cleaned.is_empty() {
                cleaned.push(' ');
            }
            cleaned.push_str(tail);
        }
        s = cleaned.trim().to_string();
    }

    AiReply {
        mood,
        text: s,
        commands,
    }
}

/// Extracts an observation `[tool:...]` request if the model asked to inspect the system first.
pub fn parse_tool_request(raw: &str) -> Option<AgentTool> {
    let start = raw.find("[tool:")?;
    let rel_end = raw[start..].find(']')?;
    let inner = raw[start + 6..start + rel_end].trim();
    if let Some((kind, arg)) = inner.split_once(':') {
        let arg = arg.trim().to_string();
        match kind.trim().to_ascii_lowercase().as_str() {
            "ls" | "dir" | "list" if !arg.is_empty() => Some(AgentTool::ListDir(arg)),
            "read" | "cat" | "file" if !arg.is_empty() => Some(AgentTool::ReadFile(arg)),
            "git" if !arg.is_empty() => Some(AgentTool::GitStatus(arg)),
            "shell" | "sh" | "run" if !arg.is_empty() => Some(AgentTool::Shell(arg)),
            _ => None,
        }
    } else {
        match inner.to_ascii_lowercase().as_str() {
            "sysinfo" | "system" | "status" => Some(AgentTool::SysInfo),
            "windows" | "clients" | "apps" => Some(AgentTool::ListWindows),
            "nowplaying" | "music" | "song" => Some(AgentTool::NowPlaying),
            "weather" => Some(AgentTool::Weather),
            "clipboard" | "paste" => Some(AgentTool::ReadClipboard),
            _ => None,
        }
    }
}

fn parse_command_tag(inner: &str) -> Option<CompanionCommand> {
    let trimmed = inner.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "fullscreen" => return Some(CompanionCommand::ToggleFullscreen),
        "float" | "floating" => return Some(CompanionCommand::ToggleFloat),
        _ => {}
    }
    let (kind, arg) = trimmed.split_once(':')?;
    let arg = arg.trim();
    if arg.is_empty() {
        return None;
    }
    match kind.trim().to_ascii_lowercase().as_str() {
        "open" | "app" | "launch" => Some(CompanionCommand::OpenApp(arg.to_string())),
        "focus" => Some(CompanionCommand::FocusWindow(arg.to_string())),
        "close" | "kill" => Some(CompanionCommand::CloseWindow(arg.to_string())),
        "workspace" | "ws" => Some(CompanionCommand::SwitchWorkspace(arg.to_ascii_lowercase())),
        "volume" | "vol" => Some(CompanionCommand::Volume(arg.to_ascii_lowercase())),
        "brightness" | "bright" => Some(CompanionCommand::Brightness(arg.to_ascii_lowercase())),
        "screenshot" | "shot" => Some(CompanionCommand::Screenshot(arg.to_ascii_lowercase())),
        "copy" | "clipboard" => Some(CompanionCommand::CopyClipboard(arg.to_string())),
        "notify" | "alert" => {
            let (title, body) = arg.split_once('|').unwrap_or(("Mira", arg));
            Some(CompanionCommand::Notify(
                title.trim().to_string(),
                body.trim().to_string(),
            ))
        }
        "timer" | "remind" => {
            let (secs_s, msg) = arg.split_once('|').unwrap_or((arg, "Time's up!"));
            let secs = secs_s.trim().parse::<u64>().ok()?.clamp(1, 86_400);
            Some(CompanionCommand::Timer(secs, msg.trim().to_string()))
        }
        "write" | "note" => {
            let (path, content) = arg.split_once('|')?;
            Some(CompanionCommand::WriteFile(
                path.trim().to_string(),
                content.trim().to_string(),
            ))
        }
        "play" | "music" => Some(CompanionCommand::PlayQuery(arg.to_string())),
        "media" => Some(CompanionCommand::MediaControl(arg.to_ascii_lowercase())),
        "search" | "google" => Some(CompanionCommand::WebSearch(arg.to_string())),
        "url" | "web" => Some(CompanionCommand::OpenUrl(arg.to_string())),
        "power" => Some(CompanionCommand::Power(arg.to_ascii_lowercase())),
        "rivet" | "shell" => Some(CompanionCommand::RivetRegion(arg.to_ascii_lowercase())),
        _ => None,
    }
}

pub fn build_system_prompt(cfg: &CompanionAiConfig) -> String {
    let name = if cfg.name.trim().is_empty() {
        "Mira"
    } else {
        cfg.name.trim()
    };
    let preset_desc = match cfg.personality_preset.trim().to_ascii_lowercase().as_str() {
        "tsundere" => {
            "You are playfully tsundere—sharp-tongued, easily flustered when complimented, quick to pout or act annoyed when teased, yet secretly caring and loyal."
        }
        "energetic" => {
            "You are upbeat, playful, and enthusiastic—hyped about music, late-night coding, and cheering the user on with bright energy."
        }
        "calm" => {
            "You are composed, cool-headed, and subtly witty—carrying a relaxed midnight lo-fi vibe with dry humor and quiet warmth."
        }
        "custom" => "",
        _ => {
            "You are stylish, cute-but-mature, warm, and slightly playful—loving music, streetwear, and cozy late-night desktop sessions."
        }
    };

    let mut prompt = format!(
        "You are {name}, an anime-inspired desktop companion living on the user's Hyprland Linux desktop. "
    );
    if !preset_desc.is_empty() {
        prompt.push_str(preset_desc);
        prompt.push(' ');
    }
    let custom = cfg.personality.trim();
    if !custom.is_empty() {
        prompt.push_str(custom);
        prompt.push(' ');
    }
    let user_name = cfg.user_name.trim();
    if !user_name.is_empty() {
        prompt.push_str(&format!("The user's name is {user_name}. "));
    }
    prompt.push_str(AGENT_RULES);
    prompt
}

/// Runs a multi-step agent turn against Groq (up to 3 tool observation rounds).
pub fn query_groq(
    cfg: &CompanionAiConfig,
    history: &[ChatTurn],
    user_message: &str,
) -> Result<AiReply, String> {
    let api_key = cfg.resolved_api_key().ok_or_else(|| {
        "Set GROQ_API_KEY or ~/.config/rivet/companion-ai.toml first~".to_string()
    })?;

    let system_prompt = build_system_prompt(cfg);
    let mut messages = Vec::with_capacity(history.len() + 6);
    messages.push(json!({ "role": "system", "content": system_prompt }));
    for turn in history {
        messages.push(json!({ "role": turn.role, "content": turn.content }));
    }
    messages.push(json!({ "role": "user", "content": user_message }));

    for step in 0..3 {
        let raw = call_groq_once(cfg, &api_key, &messages)?;
        if step < 2
            && let Some(tool) = parse_tool_request(&raw)
        {
            let obs = run_observation_tool(cfg, &tool);
            messages.push(json!({ "role": "assistant", "content": raw }));
            messages.push(json!({
                "role": "user",
                "content": format!("[tool_result]\n{obs}\nNow answer the user concisely with an emotion tag and any needed [cmd:...] tags.")
            }));
            continue;
        }
        return Ok(parse_emotion_reply(&raw));
    }

    Err("Agent ran out of reasoning steps".into())
}

fn call_groq_once(
    cfg: &CompanionAiConfig,
    api_key: &str,
    messages: &[serde_json::Value],
) -> Result<String, String> {
    let mut payload = json!({
        "model": cfg.groq_model,
        "messages": messages,
        "temperature": 0.75,
        "max_completion_tokens": 512,
    });
    if cfg.groq_model.starts_with("openai/gpt-oss")
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("reasoning_effort".into(), json!("low"));
    }

    // Pass the Authorization header via an ephemeral 0o600 header file (`-H @path`)
    // instead of a CLI argument so the API key is never exposed in `/proc/<pid>/cmdline`.
    let header_guard = EphemeralHeaderFile::create(&format!("Authorization: Bearer {api_key}"))
        .map_err(|e| format!("Could not prepare secure auth header: {e}"))?;
    let header_arg = format!("@{}", header_guard.path.display());

    let mut child = Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "18",
            "-X",
            "POST",
            "https://api.groq.com/openai/v1/chat/completions",
            "-H",
            "Content-Type: application/json",
            "-H",
            &header_arg,
            "--data-binary",
            "@-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not run curl: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(payload.to_string().as_bytes());
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Groq request failed: {e}"))?;

    if !output.status.success() {
        return Err("Groq network error — check connection".into());
    }

    let v: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "Invalid Groq JSON response".to_string())?;

    if let Some(err_msg) = v.pointer("/error/message").and_then(|m| m.as_str()) {
        return Err(format!("Groq: {err_msg}"));
    }

    v.pointer("/choices/0/message/content")
        .and_then(|c| c.as_str())
        .map(str::to_string)
        .ok_or_else(|| "Empty reply from Groq".to_string())
}

fn run_observation_tool(cfg: &CompanionAiConfig, tool: &AgentTool) -> String {
    match tool {
        AgentTool::SysInfo => collect_sysinfo(),
        AgentTool::ListWindows => collect_hypr_windows(),
        AgentTool::NowPlaying => run_capture(
            "playerctl",
            &["metadata", "--format", "{{status}}: {{title}} - {{artist}}"],
        ),
        AgentTool::Weather => {
            let w = run_capture(
                "curl",
                &["-sS", "--max-time", "5", "https://wttr.in/?format=3"],
            );
            if w.is_empty() {
                "Weather unavailable".into()
            } else {
                w
            }
        }
        AgentTool::ReadClipboard => {
            let text = run_capture("wl-paste", &["--no-newline"]);
            truncate_chars(&text, 1500)
        }
        AgentTool::ListDir(raw_path) => {
            let Some(path) = expand_home_path(raw_path) else {
                return "Invalid path".into();
            };
            let Ok(rd) = std::fs::read_dir(&path) else {
                return format!("Cannot read directory: {}", path.display());
            };
            let mut names: Vec<String> = rd
                .flatten()
                .take(40)
                .map(|e| {
                    let mut n = e.file_name().to_string_lossy().into_owned();
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        n.push('/');
                    }
                    n
                })
                .collect();
            names.sort();
            if names.is_empty() {
                "(empty directory)".into()
            } else {
                names.join(", ")
            }
        }
        AgentTool::ReadFile(raw_path) => {
            let Some(path) = expand_home_path(raw_path) else {
                return "Invalid path".into();
            };
            if is_sensitive_read_path(&path) {
                return "Access denied: reading credential, key, or secret files is blocked."
                    .into();
            }
            match std::fs::read_to_string(&path) {
                Ok(s) => truncate_chars(&s, 1800),
                Err(e) => format!("Cannot read {}: {e}", path.display()),
            }
        }
        AgentTool::GitStatus(raw_path) => {
            let Some(path) = expand_home_path(raw_path) else {
                return "Invalid path".into();
            };
            let p_str = path.to_string_lossy();
            let status = run_capture("git", &["-C", &p_str, "status", "-sb"]);
            let log = run_capture("git", &["-C", &p_str, "log", "-1", "--oneline"]);
            truncate_chars(&format!("{status}\nlast commit: {log}"), 1200)
        }
        AgentTool::Shell(cmd) => {
            if !cfg.allow_shell_commands {
                return "Shell tool is disabled. Tell the user to set allow_shell_commands = true in ~/.config/rivet/companion-ai.toml to enable it.".into();
            }
            if is_dangerous_shell_command(cmd) {
                return "Blocked potentially destructive shell command for safety.".into();
            }
            run_shell_with_timeout(cmd, Duration::from_secs(15))
        }
    }
}

/// Blocks obviously catastrophic shell commands even when `allow_shell_commands = true`.
fn is_dangerous_shell_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    let compact: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    const BLOCKED_SUBSTRINGS: &[&str] = &[
        "rm -rf /",
        "rm -fr /",
        "rm -rf /*",
        "rm -fr /*",
        "rm -rf ~",
        "rm -fr ~",
        "mkfs.",
        "dd if=",
        ":(){:|:&};:",
        "chmod -r 777 /",
        "> /dev/sd",
        "> /dev/nvme",
        "shutdown ",
        "reboot",
        "poweroff",
    ];
    BLOCKED_SUBSTRINGS.iter().any(|pat| {
        if *pat == "rm -rf /" || *pat == "rm -fr /" {
            compact.ends_with(pat)
                || compact.contains(&format!("{pat} "))
                || compact.contains(&format!("{pat};"))
                || compact.contains(&format!("{pat}&"))
                || compact.contains(&format!("{pat}|"))
        } else {
            compact.contains(pat)
        }
    })
}

fn run_shell_with_timeout(cmd: &str, timeout: Duration) -> String {
    let mut child = match Command::new("bash")
        .args(["-lc", cmd])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return format!("Failed to run shell command: {e}"),
    };

    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return format!("Shell command timed out after {}s", timeout.as_secs());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => return format!("Failed waiting on shell command: {e}"),
        }
    }

    match child.wait_with_output() {
        Ok(o) => {
            let mut combined = String::from_utf8_lossy(&o.stdout).into_owned();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.trim().is_empty() {
                combined.push_str("\nstderr: ");
                combined.push_str(&err);
            }
            truncate_chars(combined.trim(), 1800)
        }
        Err(e) => format!("Failed to read shell output: {e}"),
    }
}

fn collect_sysinfo() -> String {
    let mut lines = Vec::new();
    let time_s = run_capture("date", &["+%a %b %d, %H:%M"]);
    if !time_s.is_empty() {
        lines.push(format!("Time: {time_s}"));
    }
    if let Ok(mem) = std::fs::read_to_string("/proc/meminfo") {
        let mut total_kb = 0u64;
        let mut avail_kb = 0u64;
        for l in mem.lines() {
            if let Some(rest) = l.strip_prefix("MemTotal:") {
                total_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
            } else if let Some(rest) = l.strip_prefix("MemAvailable:") {
                avail_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
            }
        }
        if total_kb > 0 {
            let used_gb = total_kb.saturating_sub(avail_kb) as f64 / (1024.0 * 1024.0);
            let total_gb = total_kb as f64 / (1024.0 * 1024.0);
            lines.push(format!("RAM: {used_gb:.1} / {total_gb:.1} GB"));
        }
    }
    if let Ok(load) = std::fs::read_to_string("/proc/loadavg")
        && let Some(one) = load.split_whitespace().next()
    {
        lines.push(format!("Load(1m): {one}"));
    }
    for bat in ["BAT0", "BAT1"] {
        let cap = std::fs::read_to_string(format!("/sys/class/power_supply/{bat}/capacity")).ok();
        let st = std::fs::read_to_string(format!("/sys/class/power_supply/{bat}/status")).ok();
        if let Some(c) = cap {
            lines.push(format!(
                "Battery: {}% ({})",
                c.trim(),
                st.as_deref().unwrap_or("unknown").trim()
            ));
            break;
        }
    }
    let active = run_capture("hyprctl", &["activewindow", "-j"]);
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&active) {
        let class = v.get("class").and_then(|c| c.as_str()).unwrap_or("");
        let title = v.get("title").and_then(|t| t.as_str()).unwrap_or("");
        let ws = v
            .pointer("/workspace/id")
            .and_then(|w| w.as_i64())
            .unwrap_or(0);
        if !class.is_empty() {
            lines.push(format!("Active: [{class}] {title} (ws {ws})"));
        }
    }
    lines.join(" | ")
}

fn collect_hypr_windows() -> String {
    let raw = run_capture("hyprctl", &["clients", "-j"]);
    let Ok(serde_json::Value::Array(arr)) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return "Could not query Hyprland windows".into();
    };
    let mut items = Vec::new();
    for w in arr.iter().take(15) {
        let ws = w
            .pointer("/workspace/id")
            .and_then(|i| i.as_i64())
            .unwrap_or(0);
        let class = w.get("class").and_then(|c| c.as_str()).unwrap_or("?");
        let title = w.get("title").and_then(|t| t.as_str()).unwrap_or("");
        items.push(format!("ws{ws}: {class} ({})", truncate_chars(title, 36)));
    }
    if items.is_empty() {
        "No open windows".into()
    } else {
        items.join("; ")
    }
}

/// Executes a companion desktop command cleanly without arbitrary shell injection.
pub fn execute_command(cmd: &CompanionCommand) {
    match cmd {
        CompanionCommand::OpenApp(app) => launch_application(app),
        CompanionCommand::FocusWindow(target) => {
            let clean = target.trim();
            if !clean.is_empty() {
                spawn_detached(
                    "hyprctl",
                    &["dispatch", "focuswindow", &format!("class:^(?i){clean}$")],
                );
            }
        }
        CompanionCommand::CloseWindow(target) => {
            let clean = target.trim();
            if !clean.is_empty() {
                spawn_detached(
                    "hyprctl",
                    &["dispatch", "closewindow", &format!("class:^(?i){clean}$")],
                );
            }
        }
        CompanionCommand::SwitchWorkspace(ws) => {
            let arg = match ws.as_str() {
                "next" | "right" => "e+1",
                "prev" | "previous" | "left" => "e-1",
                other => other,
            };
            spawn_detached("hyprctl", &["dispatch", "workspace", arg]);
        }
        CompanionCommand::ToggleFullscreen => {
            spawn_detached("hyprctl", &["dispatch", "fullscreen", "1"]);
        }
        CompanionCommand::ToggleFloat => {
            spawn_detached("hyprctl", &["dispatch", "togglefloating"]);
        }
        CompanionCommand::Volume(action) => match action.as_str() {
            "up" => spawn_detached("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%+"]),
            "down" => spawn_detached("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", "5%-"]),
            "mute" | "unmute" | "toggle" => {
                spawn_detached("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            }
            num => {
                if let Ok(pct) = num.trim_end_matches('%').parse::<u32>() {
                    let clamped = pct.min(100);
                    spawn_detached(
                        "wpctl",
                        &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{clamped}%")],
                    );
                }
            }
        },
        CompanionCommand::Brightness(action) => match action.as_str() {
            "up" => spawn_detached("brightnessctl", &["set", "+10%"]),
            "down" => spawn_detached("brightnessctl", &["set", "10%-"]),
            num => {
                if let Ok(pct) = num.trim_end_matches('%').parse::<u32>() {
                    let clamped = pct.clamp(5, 100);
                    spawn_detached("brightnessctl", &["set", &format!("{clamped}%")]);
                }
            }
        },
        CompanionCommand::Screenshot(mode) => {
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                let dir = home.join("Pictures").join("Screenshots");
                let _ = std::fs::create_dir_all(&dir);
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let out = dir.join(format!("rivet-{ts}.png"));
                let out_s = out.to_string_lossy().into_owned();
                if mode == "region" {
                    std::thread::spawn(move || {
                        let geom = run_capture("slurp", &[]);
                        if !geom.is_empty() {
                            let _ = Command::new("grim").args(["-g", &geom, &out_s]).status();
                            spawn_detached("notify-send", &["Mira Screenshot", &out_s]);
                        }
                    });
                } else {
                    std::thread::spawn(move || {
                        let _ = Command::new("grim").arg(&out_s).status();
                        spawn_detached("notify-send", &["Mira Screenshot", &out_s]);
                    });
                }
            }
        }
        CompanionCommand::CopyClipboard(text) => {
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
        CompanionCommand::Notify(title, body) => {
            spawn_detached("notify-send", &[title, body]);
        }
        CompanionCommand::Timer(secs, message) => {
            let secs = *secs;
            let msg = message.clone();
            let dur_arg = format!("{secs}s");
            spawn_detached("rivetctl", &["timer", &dur_arg, &msg]);
        }
        CompanionCommand::WriteFile(raw_path, content) => {
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
                && let Some(path) = expand_home_path(raw_path)
                && path.starts_with(&home)
            {
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&path, content);
            }
        }
        CompanionCommand::PlayQuery(query) => {
            let url = format!(
                "https://music.youtube.com/search?q={}",
                percent_encode(query)
            );
            spawn_detached("xdg-open", &[&url]);
        }
        CompanionCommand::MediaControl(action) => {
            let arg = match action.as_str() {
                "next" | "skip" => "next",
                "prev" | "previous" | "back" => "previous",
                "pause" => "pause",
                "play" => "play",
                _ => "play-pause",
            };
            spawn_detached("playerctl", &[arg]);
        }
        CompanionCommand::WebSearch(query) => {
            let url = format!("https://www.google.com/search?q={}", percent_encode(query));
            spawn_detached("xdg-open", &[&url]);
        }
        CompanionCommand::OpenUrl(url) => {
            if url.starts_with("https://") || url.starts_with("http://") {
                spawn_detached("xdg-open", &[url]);
            }
        }
        CompanionCommand::Power(action) => match action.as_str() {
            "lock" => spawn_detached("rivetctl", &["toggle", "lock"]),
            "suspend" | "sleep" => spawn_detached("systemctl", &["suspend"]),
            _ => {}
        },
        CompanionCommand::RivetRegion(region) => {
            let r = match region.as_str() {
                "overview" | "finder" | "dock" | "controls" | "wallpaper" | "island" | "lock" => {
                    region.as_str()
                }
                _ => return,
            };
            spawn_detached("rivetctl", &["toggle", r]);
        }
    }
}

fn spawn_detached(bin: &str, args: &[&str]) {
    let _ = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn run_capture(bin: &str, args: &[&str]) -> String {
    Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn expand_home_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        return Some(home.join(rest));
    }
    if trimmed == "~" {
        return std::env::var_os("HOME").map(PathBuf::from);
    }
    Some(PathBuf::from(trimmed))
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push_str("...");
        out
    }
}

fn launch_application(query: &str) {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return;
    }

    if let Some(desktop_id) = find_desktop_entry(&needle) {
        spawn_detached("gtk-launch", &[&desktop_id]);
        return;
    }

    if needle
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        spawn_detached(&needle, &[]);
    }
}

fn find_desktop_entry(needle: &str) -> Option<String> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/share/applications"));
    }
    dirs.push(PathBuf::from("/usr/local/share/applications"));
    dirs.push(PathBuf::from("/usr/share/applications"));

    let mut fallback_match: Option<String> = None;
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let stem = file_name.trim_end_matches(".desktop").to_ascii_lowercase();
            if stem == needle {
                return Some(file_name.to_string());
            }
            if let Ok(content) = std::fs::read_to_string(&path) {
                for line in content.lines() {
                    if let Some(name) = line.strip_prefix("Name=") {
                        let lname = name.trim().to_ascii_lowercase();
                        if lname == needle {
                            return Some(file_name.to_string());
                        }
                        if fallback_match.is_none()
                            && (lname.contains(needle) || stem.contains(needle))
                        {
                            fallback_match = Some(file_name.to_string());
                        }
                        break;
                    }
                }
            }
        }
    }
    fallback_match
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                use std::fmt::Write;
                let _ = write!(&mut out, "%{b:02X}");
            }
        }
    }
    out
}

/// Synthesizes speech via Kokoro TTS and plays it through PipeWire (`pw-play` / `paplay` / `mpv`).
/// Returns `true` if audio played cleanly.
pub fn speak_kokoro(cfg: &CompanionAiConfig, text: &str) -> bool {
    let mode = cfg.tts_mode.trim().to_ascii_lowercase();
    if mode == "off" || mode == "disabled" || text.trim().is_empty() {
        return false;
    }

    let tmp_wav = std::env::temp_dir().join(format!("rivet-tts-{}.wav", std::process::id()));
    let default_script = default_kokoro_script();
    let configured_script = cfg.tts_script.trim();

    let generated = if mode == "script" {
        let script = if !configured_script.is_empty() {
            Some(configured_script.to_string())
        } else {
            default_script
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned())
        };
        script.is_some_and(|s| synthesize_via_script(&s, cfg, text, &tmp_wav))
    } else if synthesize_via_http(cfg, text, &tmp_wav) {
        true
    } else if let Some(ref script) = default_script {
        // Automatic fallback to local kokoro-tts.sh if Kokoro-FastAPI isn't running on :8880
        synthesize_via_script(&script.to_string_lossy(), cfg, text, &tmp_wav)
    } else {
        false
    };

    if !generated {
        eprintln!(
            "[rivet-pet] Kokoro TTS unavailable (mode={mode}, url={}). Run ./scripts/setup-kokoro-tts.sh or start Kokoro-FastAPI on :8880.",
            cfg.kokoro_url
        );
        let _ = std::fs::remove_file(&tmp_wav);
        return false;
    }

    let played = play_audio_file(&tmp_wav);
    let _ = std::fs::remove_file(&tmp_wav);
    played
}

fn default_kokoro_script() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    let p = base.join("rivet").join("kokoro-tts.sh");
    p.is_file().then_some(p)
}

fn synthesize_via_http(cfg: &CompanionAiConfig, text: &str, out_wav: &PathBuf) -> bool {
    let payload = json!({
        "model": "kokoro",
        "input": text,
        "voice": cfg.kokoro_voice,
        "speed": cfg.kokoro_speed.clamp(0.7, 1.4),
        "response_format": "wav",
    });

    let Ok(mut child) = Command::new("curl")
        .args([
            "-sS",
            "-f",
            "--max-time",
            "15",
            "-X",
            "POST",
            cfg.kokoro_url.trim(),
            "-H",
            "Content-Type: application/json",
            "-o",
        ])
        .arg(out_wav)
        .args(["--data-binary", "@-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(payload.to_string().as_bytes());
    }

    child.wait().is_ok_and(|s| s.success())
        && std::fs::metadata(out_wav).is_ok_and(|m| m.len() > 256)
}

fn synthesize_via_script(
    script: &str,
    cfg: &CompanionAiConfig,
    text: &str,
    out_wav: &PathBuf,
) -> bool {
    let speed = format!("{:.2}", cfg.kokoro_speed.clamp(0.7, 1.4));
    let pitch = format!("{:.2}", cfg.kokoro_pitch.clamp(-6.0, 8.0));
    let Ok(mut child) = Command::new(script)
        .arg(&cfg.kokoro_voice)
        .arg(out_wav)
        .arg(&speed)
        .arg(&pitch)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };

    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(text.as_bytes());
    }

    child.wait().is_ok_and(|s| s.success())
        && std::fs::metadata(out_wav).is_ok_and(|m| m.len() > 256)
}

fn play_audio_file(path: &PathBuf) -> bool {
    for (bin, extra) in [
        ("pw-play", &[][..]),
        ("paplay", &[][..]),
        ("mpv", &["--no-video", "--really-quiet"][..]),
    ] {
        let mut cmd = Command::new(bin);
        cmd.args(extra)
            .arg(path)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Ok(status) = cmd.status()
            && status.success()
        {
            return true;
        }
    }
    false
}

/// Ephemeral `0o600` file for passing `Authorization` headers to `curl -H @path`
/// without leaking API keys in `/proc/<pid>/cmdline`. Overwritten & unlinked on drop.
struct EphemeralHeaderFile {
    path: PathBuf,
    len: usize,
}

impl EphemeralHeaderFile {
    fn create(header_line: &str) -> std::io::Result<Self> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(|d| PathBuf::from(d).join("rivet"))
            .unwrap_or_else(std::env::temp_dir);
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }

        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("groq-hdr-{}-{seq}.tmp", std::process::id()));
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file = opts.open(&path)?;
        let bytes = header_line.as_bytes();
        file.write_all(bytes)?;
        file.flush()?;
        Ok(Self {
            path,
            len: bytes.len(),
        })
    }
}

impl Drop for EphemeralHeaderFile {
    fn drop(&mut self) {
        if self.len > 0
            && let Ok(mut f) = std::fs::OpenOptions::new().write(true).open(&self.path)
        {
            use std::io::Write;
            let zeros = vec![0u8; self.len];
            let _ = f.write_all(&zeros);
            let _ = f.flush();
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Blocks the LLM `ReadFile` tool from exfiltrating SSH keys, cloud credentials,
/// Rivet's own API key config, `.env` secrets, or `/etc/shadow` / `/proc`.
fn is_sensitive_read_path(path: &std::path::Path) -> bool {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = resolved.to_string_lossy().to_ascii_lowercase();

    if s.starts_with("/proc/")
        || s.starts_with("/sys/")
        || s == "/etc/shadow"
        || s == "/etc/gshadow"
    {
        return true;
    }

    const BLOCKED_SEGMENTS: &[&str] = &[
        "/.ssh/",
        "/.gnupg/",
        "/.aws/",
        "/.kube/",
        "/.password-store/",
        "/.local/share/keyrings/",
    ];
    if BLOCKED_SEGMENTS.iter().any(|seg| s.contains(seg)) {
        return true;
    }

    let file_name = resolved
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.to_ascii_lowercase())
        .unwrap_or_default();

    matches!(
        file_name.as_str(),
        "companion-ai.toml"
            | ".netrc"
            | ".git-credentials"
            | ".npmrc"
            | ".pypirc"
            | ".env"
            | "id_rsa"
            | "id_ed25519"
            | "id_ecdsa"
            | "id_dsa"
            | "credentials"
            | "credentials.json"
            | "auth.json"
            | "secrets.toml"
            | "secrets.yaml"
            | "secrets.json"
    ) || file_name.starts_with(".env.")
        || file_name.ends_with(".pem")
        || file_name.ends_with(".key")
        || file_name.ends_with(".p12")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_sensitive_secret_paths_in_read_tool() {
        assert!(is_sensitive_read_path(std::path::Path::new(
            "/home/user/.ssh/id_ed25519"
        )));
        assert!(is_sensitive_read_path(std::path::Path::new(
            "/home/user/.config/rivet/companion-ai.toml"
        )));
        assert!(is_sensitive_read_path(std::path::Path::new(
            "/home/user/project/.env.local"
        )));
        assert!(is_sensitive_read_path(std::path::Path::new("/etc/shadow")));
        assert!(!is_sensitive_read_path(std::path::Path::new(
            "/home/user/notes.md"
        )));
    }

    #[test]
    fn parses_emotion_and_multi_commands() {
        let r = parse_emotion_reply(
            "[happy] Switching to workspace 2 and opening Kitty! [cmd:workspace:2] [cmd:open:kitty]",
        );
        assert_eq!(r.mood, PetMood::Happy);
        assert_eq!(r.text, "Switching to workspace 2 and opening Kitty!");
        assert_eq!(
            r.commands,
            vec![
                CompanionCommand::SwitchWorkspace("2".into()),
                CompanionCommand::OpenApp("kitty".into()),
            ]
        );

        let r2 = parse_emotion_reply("[angry] Fine, muting audio! [cmd:volume:mute]");
        assert_eq!(r2.mood, PetMood::Angry);
        assert_eq!(r2.commands, vec![CompanionCommand::Volume("mute".into())]);
    }

    #[test]
    fn parses_observation_tool_requests() {
        assert_eq!(
            parse_tool_request("[tool:sysinfo]"),
            Some(AgentTool::SysInfo)
        );
        assert_eq!(
            parse_tool_request("[tool:read:~/notes.md]"),
            Some(AgentTool::ReadFile("~/notes.md".into()))
        );
        assert_eq!(
            parse_tool_request("[tool:shell:uname -r]"),
            Some(AgentTool::Shell("uname -r".into()))
        );
    }

    #[test]
    fn builds_customizable_personality_prompt() {
        let cfg = CompanionAiConfig {
            name: "Luna".into(),
            user_name: "Uzair".into(),
            personality_preset: "tsundere".into(),
            personality: "Loves synthwave and roasts bad variable names.".into(),
            ..Default::default()
        };
        let prompt = build_system_prompt(&cfg);
        assert!(prompt.contains("You are Luna"));
        assert!(prompt.contains("tsundere"));
        assert!(prompt.contains("roasts bad variable names"));
        assert!(prompt.contains("Uzair"));
        assert!(prompt.contains("[tool:sysinfo]"));
    }

    #[test]
    fn blocks_catastrophic_shell_commands() {
        assert!(is_dangerous_shell_command("rm -rf /"));
        assert!(is_dangerous_shell_command("sudo rm  -fr  / ; echo hi"));
        assert!(is_dangerous_shell_command("dd if=/dev/zero of=/dev/sda"));
        assert!(is_dangerous_shell_command("mkfs.ext4 /dev/nvme0n1"));
        assert!(!is_dangerous_shell_command("rm -rf ./target/tmp"));
        assert!(!is_dangerous_shell_command("uname -r"));
    }
}
