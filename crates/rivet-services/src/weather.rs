//! Lightweight asynchronous weather fetcher for Rivet's Idle Notch.
//! Queries `wttr.in` once on startup and every 20 minutes via background Tokio task
//! (zero blocking on GTK, 0% idle CPU, graceful offline fallback).

use tokio::process::Command;
use tokio::sync::mpsc;
use tokio::time::{Duration, sleep};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WeatherKind {
    #[default]
    Clear,
    PartlyCloudy,
    Cloudy,
    Rain,
    Storm,
    Snow,
    Fog,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WeatherSnapshot {
    pub temp: String,
    pub condition: String,
    pub location: String,
    pub kind: WeatherKind,
}

pub fn spawn_weather_monitor(tx: mpsc::UnboundedSender<WeatherSnapshot>) {
    tokio::spawn(async move {
        // Brief startup delay so network is ready after login
        sleep(Duration::from_secs(3)).await;
        loop {
            if let Some(snap) = fetch_weather().await
                && tx.send(snap).is_err()
            {
                break;
            }
            sleep(Duration::from_secs(20 * 60)).await;
        }
    });
}

async fn fetch_weather() -> Option<WeatherSnapshot> {
    let out = Command::new("curl")
        .args(["-sS", "--max-time", "6", "https://wttr.in/?format=%t|%C|%l"])
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let body = String::from_utf8_lossy(&out.stdout);
    parse_wttr_line(&body)
}

pub fn parse_wttr_line(raw: &str) -> Option<WeatherSnapshot> {
    let line = raw.trim();
    if line.is_empty() || line.contains("Unknown location") || line.contains('<') {
        return None;
    }
    let mut parts = line.split('|');
    let temp_raw = parts.next()?.trim();
    let cond_raw = parts.next()?.trim();
    let loc_raw = parts.next().unwrap_or("").trim();

    // Normalize "+24°C" -> "24°"
    let temp_clean = temp_raw
        .trim_start_matches('+')
        .trim_end_matches('C')
        .trim_end_matches('F')
        .trim()
        .to_string();
    if temp_clean.is_empty() {
        return None;
    }

    let kind = classify_condition(cond_raw);
    let location = loc_raw
        .split(',')
        .next()
        .unwrap_or(loc_raw)
        .trim()
        .to_string();

    Some(WeatherSnapshot {
        temp: temp_clean,
        condition: cond_raw.to_string(),
        location,
        kind,
    })
}

fn classify_condition(cond: &str) -> WeatherKind {
    let c = cond.to_ascii_lowercase();
    if c.contains("thunder") || c.contains("storm") {
        WeatherKind::Storm
    } else if c.contains("snow")
        || c.contains("sleet")
        || c.contains("blizzard")
        || c.contains("ice")
    {
        WeatherKind::Snow
    } else if c.contains("rain") || c.contains("drizzle") || c.contains("shower") {
        WeatherKind::Rain
    } else if c.contains("fog") || c.contains("mist") || c.contains("haze") || c.contains("smoke") {
        WeatherKind::Fog
    } else if c.contains("partly") {
        WeatherKind::PartlyCloudy
    } else if c.contains("cloud") || c.contains("overcast") {
        WeatherKind::Cloudy
    } else {
        WeatherKind::Clear
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wttr_single_line() {
        let snap = parse_wttr_line("+24°C|Partly cloudy|Lahore, Pakistan").unwrap();
        assert_eq!(snap.temp, "24°");
        assert_eq!(snap.condition, "Partly cloudy");
        assert_eq!(snap.location, "Lahore");
        assert_eq!(snap.kind, WeatherKind::PartlyCloudy);
    }
}
