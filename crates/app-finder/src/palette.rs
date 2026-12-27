use rivet_services::clipboard::{ClipboardEntry, copy_to_clipboard};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteItem {
    Calc {
        expr: String,
        result: String,
    },
    Clipboard {
        preview: String,
        full_text: String,
        age_hint: String,
    },
    RivetCommand {
        title: String,
        subtitle: String,
        program: String,
        args: Vec<String>,
    },
    WebSearch {
        query: String,
        url: String,
    },
}

impl PaletteItem {
    pub fn title(&self) -> &str {
        match self {
            Self::Calc { result, .. } => result,
            Self::Clipboard { preview, .. } => preview,
            Self::RivetCommand { title, .. } => title,
            Self::WebSearch { query, .. } => query,
        }
    }

    pub fn subtitle(&self) -> String {
        match self {
            Self::Calc { expr, .. } => format!("Calculator · {expr}  (Enter to copy)"),
            Self::Clipboard { age_hint, .. } => format!("Clipboard · {age_hint}  (Enter to copy)"),
            Self::RivetCommand { subtitle, .. } => subtitle.clone(),
            Self::WebSearch { .. } => "Web Search · Open in browser".into(),
        }
    }

    pub fn badge(&self) -> &'static str {
        match self {
            Self::Calc { .. } => "Copy ↵",
            Self::Clipboard { .. } => "Copy ↵",
            Self::RivetCommand { .. } => "Run ↵",
            Self::WebSearch { .. } => "Search ↵",
        }
    }

    pub fn icon_glyph(&self) -> &'static str {
        match self {
            Self::Calc { .. } => "=",
            Self::Clipboard { .. } => "⎘",
            Self::RivetCommand { .. } => "⌘",
            Self::WebSearch { .. } => "?",
        }
    }

    pub fn accent_rgb(&self) -> (f64, f64, f64) {
        match self {
            Self::Calc { .. } => (0.20, 0.83, 0.60),
            Self::Clipboard { .. } => (0.48, 0.58, 1.0),
            Self::RivetCommand { .. } => (0.95, 0.65, 0.25),
            Self::WebSearch { .. } => (0.35, 0.72, 1.0),
        }
    }

    pub fn execute(&self) {
        match self {
            Self::Calc { result, .. } => {
                copy_to_clipboard(result);
            }
            Self::Clipboard { full_text, .. } => {
                copy_to_clipboard(full_text);
            }
            Self::RivetCommand { program, args, .. } => {
                let _ = Command::new(program)
                    .args(args)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
            Self::WebSearch { url, .. } => {
                let _ = Command::new("xdg-open")
                    .arg(url)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            }
        }
    }
}

pub fn build_palette_items(query: &str, clipboard: &[ClipboardEntry]) -> Vec<PaletteItem> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // 1. Clipboard history (`:clip`, `:c`, `:cb`, optionally followed by a filter).
    if let Some(rest) = trimmed.strip_prefix(':') {
        let lower = rest.trim().to_ascii_lowercase();
        let filter = lower
            .strip_prefix("clip")
            .or_else(|| lower.strip_prefix("cb"))
            .or_else(|| lower.strip_prefix('c'))
            .map(str::trim)
            .unwrap_or(&lower);
        let items: Vec<PaletteItem> = clipboard
            .iter()
            .filter(|e| filter.is_empty() || e.text.to_ascii_lowercase().contains(filter))
            .take(6)
            .enumerate()
            .map(|(i, e)| PaletteItem::Clipboard {
                preview: e.preview(48),
                full_text: e.text.clone(),
                age_hint: if i == 0 {
                    "Latest".into()
                } else {
                    format!("#{}", i + 1)
                },
            })
            .collect();
        return items;
    }

    // 2. Web search (`? <query>`).
    if let Some(rest) = trimmed.strip_prefix('?') {
        let q = rest.trim();
        if q.is_empty() {
            return Vec::new();
        }
        return vec![PaletteItem::WebSearch {
            query: q.to_string(),
            url: format!("https://duckduckgo.com/?q={}", url_encode(q)),
        }];
    }

    // 3. Rivet commands (`> <cmd>`).
    if let Some(rest) = trimmed.strip_prefix('>') {
        return build_rivet_commands(rest.trim());
    }

    // 4. Inline calculator (`= <expr>` or bare arithmetic expression).
    if let Some(rest) = trimmed.strip_prefix('=') {
        let expr = rest.trim();
        if let Some(val) = eval_math_expression(expr) {
            return vec![PaletteItem::Calc {
                expr: expr.to_string(),
                result: format_number(val),
            }];
        }
        return Vec::new();
    }

    if looks_like_math(trimmed)
        && let Some(val) = eval_math_expression(trimmed)
    {
        return vec![PaletteItem::Calc {
            expr: trimmed.to_string(),
            result: format_number(val),
        }];
    }

    Vec::new()
}

fn build_rivet_commands(input: &str) -> Vec<PaletteItem> {
    let lower = input.to_ascii_lowercase();
    let mut out = Vec::new();

    // Dynamic timer command: `> timer 25m Pomodoro`
    if let Some(rest) = input
        .strip_prefix("timer")
        .or_else(|| input.strip_prefix("Timer"))
    {
        let args_str = rest.trim();
        if args_str.eq_ignore_ascii_case("cancel") || args_str.eq_ignore_ascii_case("stop") {
            out.push(PaletteItem::RivetCommand {
                title: "Cancel Active Timer".into(),
                subtitle: "Dynamic Island · Stop running countdown".into(),
                program: "rivetctl".into(),
                args: vec!["timer".into(), "cancel".into()],
            });
            return out;
        }
        if !args_str.is_empty() {
            let mut parts = args_str.splitn(2, ' ');
            let dur = parts.next().unwrap_or("5m").to_string();
            let label = parts.next().unwrap_or("Timer").trim().to_string();
            let mut args = vec!["timer".into(), dur.clone()];
            if !label.is_empty() {
                args.push(label.clone());
            }
            out.push(PaletteItem::RivetCommand {
                title: format!("Start Timer · {dur}"),
                subtitle: format!("Dynamic Island · {label}"),
                program: "rivetctl".into(),
                args,
            });
            return out;
        }
    }

    let builtins: [(&str, &str, &str, &[&str]); 8] = [
        (
            "Start 25m Pomodoro Timer",
            "Dynamic Island · Live focus countdown",
            "rivetctl",
            &["timer", "25m", "Focus"],
        ),
        (
            "Cancel Timer",
            "Dynamic Island · Stop running countdown",
            "rivetctl",
            &["timer", "cancel"],
        ),
        (
            "Lock Screen",
            "Rivet · Lock session immediately",
            "rivetctl",
            &["lock"],
        ),
        (
            "Wallpaper Switcher",
            "Rivet · Browse & apply wallpapers",
            "rivetctl",
            &["wallpaper"],
        ),
        (
            "System Controls",
            "Rivet · Quick toggles, Wi-Fi & Audio Mixer",
            "rivetctl",
            &["controls"],
        ),
        (
            "Desktop Overview",
            "Rivet · Open workspace overview",
            "rivetctl",
            &["overview"],
        ),
        (
            "Power Menu",
            "Dynamic Island · Lock, Sleep, Restart, Shut Down",
            "rivetctl",
            &["power"],
        ),
        (
            "Rivet Settings",
            "Rivet · Theme profiles, notch & keybinds",
            "rivet-settings",
            &[],
        ),
    ];

    for (title, sub, prog, args) in builtins {
        if lower.is_empty()
            || title.to_ascii_lowercase().contains(&lower)
            || sub.to_ascii_lowercase().contains(&lower)
        {
            out.push(PaletteItem::RivetCommand {
                title: title.into(),
                subtitle: sub.into(),
                program: prog.into(),
                args: args.iter().map(|s| (*s).into()).collect(),
            });
        }
    }
    out.truncate(6);
    out
}

fn looks_like_math(s: &str) -> bool {
    let has_digit = s.chars().any(|c| c.is_ascii_digit());
    let has_op = s
        .chars()
        .any(|c| matches!(c, '+' | '-' | '*' | '/' | '^' | '%'));
    let valid_chars = s.chars().all(|c| {
        c.is_ascii_digit()
            || c.is_ascii_whitespace()
            || matches!(c, '+' | '-' | '*' | '/' | '^' | '%' | '.' | '(' | ')')
    });
    has_digit && has_op && valid_chars
}

fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 && v.abs() < 1e15 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.6}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Safe recursive-descent arithmetic evaluator (`+ - * / % ^` and parentheses).
pub fn eval_math_expression(input: &str) -> Option<f64> {
    let tokens = tokenize(input)?;
    if tokens.is_empty() {
        return None;
    }
    let mut pos = 0;
    let val = parse_add_sub(&tokens, &mut pos)?;
    if pos == tokens.len() && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    LParen,
    RParen,
}

fn tokenize(s: &str) -> Option<Vec<Tok>> {
    let mut toks = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_digit() || b == b'.' {
            let start = i;
            let mut seen_dot = b == b'.';
            i += 1;
            while i < bytes.len() {
                if bytes[i].is_ascii_digit() {
                    i += 1;
                } else if bytes[i] == b'.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let n = s[start..i].parse::<f64>().ok()?;
            toks.push(Tok::Num(n));
            continue;
        }
        let tok = match b {
            b'+' => Tok::Plus,
            b'-' => Tok::Minus,
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'%' => Tok::Percent,
            b'^' => Tok::Caret,
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            _ => return None,
        };
        toks.push(tok);
        i += 1;
    }
    Some(toks)
}

fn parse_add_sub(toks: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_mul_div(toks, pos)?;
    while *pos < toks.len() {
        match toks[*pos] {
            Tok::Plus => {
                *pos += 1;
                lhs += parse_mul_div(toks, pos)?;
            }
            Tok::Minus => {
                *pos += 1;
                lhs -= parse_mul_div(toks, pos)?;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_mul_div(toks: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut lhs = parse_pow(toks, pos)?;
    while *pos < toks.len() {
        match toks[*pos] {
            Tok::Star => {
                *pos += 1;
                lhs *= parse_pow(toks, pos)?;
            }
            Tok::Slash => {
                *pos += 1;
                let rhs = parse_pow(toks, pos)?;
                if rhs.abs() < f64::EPSILON {
                    return None;
                }
                lhs /= rhs;
            }
            Tok::Percent => {
                *pos += 1;
                let rhs = parse_pow(toks, pos)?;
                if rhs.abs() < f64::EPSILON {
                    return None;
                }
                lhs %= rhs;
            }
            _ => break,
        }
    }
    Some(lhs)
}

fn parse_pow(toks: &[Tok], pos: &mut usize) -> Option<f64> {
    let base = parse_unary(toks, pos)?;
    if *pos < toks.len() && toks[*pos] == Tok::Caret {
        *pos += 1;
        let exp = parse_pow(toks, pos)?;
        Some(base.powf(exp))
    } else {
        Some(base)
    }
}

fn parse_unary(toks: &[Tok], pos: &mut usize) -> Option<f64> {
    if *pos < toks.len() {
        match toks[*pos] {
            Tok::Minus => {
                *pos += 1;
                return Some(-parse_unary(toks, pos)?);
            }
            Tok::Plus => {
                *pos += 1;
                return parse_unary(toks, pos);
            }
            _ => {}
        }
    }
    parse_primary(toks, pos)
}

fn parse_primary(toks: &[Tok], pos: &mut usize) -> Option<f64> {
    let tok = *toks.get(*pos)?;
    match tok {
        Tok::Num(n) => {
            *pos += 1;
            Some(n)
        }
        Tok::LParen => {
            *pos += 1;
            let v = parse_add_sub(toks, pos)?;
            if toks.get(*pos) != Some(&Tok::RParen) {
                return None;
            }
            *pos += 1;
            Some(v)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evaluates_arithmetic_with_precedence() {
        assert_eq!(eval_math_expression("2 + 3 * 4"), Some(14.0));
        assert_eq!(eval_math_expression("(100 + 25) / 2"), Some(62.5));
        assert_eq!(eval_math_expression("2 ^ 10"), Some(1024.0));
        assert_eq!(eval_math_expression("-5 * (3 - 7)"), Some(20.0));
        assert_eq!(eval_math_expression("10 / 0"), None);
    }

    #[test]
    fn palette_handles_calc_clip_cmd_and_web() {
        let clips = vec![ClipboardEntry {
            text: "ssh://git@ssh.github.com".into(),
            timestamp_secs: 1,
        }];
        let c = build_palette_items("= 24 * 60", &clips);
        assert!(matches!(&c[0], PaletteItem::Calc { result, .. } if result == "1440"));

        let cb = build_palette_items(":clip github", &clips);
        assert_eq!(cb.len(), 1);

        let web = build_palette_items("? rust wayland", &clips);
        assert!(
            matches!(&web[0], PaletteItem::WebSearch { url, .. } if url.contains("rust+wayland"))
        );

        let cmd = build_palette_items("> timer 15m Tea", &clips);
        assert!(
            matches!(&cmd[0], PaletteItem::RivetCommand { args, .. } if args == &["timer", "15m", "Tea"])
        );
    }
}
