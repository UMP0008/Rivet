use std::f64::consts::PI;
use std::process::Stdio;
use std::sync::LazyLock;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

pub const VIZ_BANDS: usize = 5;
const SAMPLE_RATE: f64 = 16_000.0;
const CHUNK_SAMPLES: usize = 512; // ~32 ms (~31 Hz update rate)
const BAND_FREQS_HZ: [f64; VIZ_BANDS] = [95.0, 240.0, 600.0, 1_500.0, 3_600.0];
const BAND_GAINS: [f64; VIZ_BANDS] = [1.0, 1.15, 1.45, 2.0, 2.6];

static HANN_WINDOW: LazyLock<[f64; CHUNK_SAMPLES]> = LazyLock::new(|| {
    let mut w = [0.0_f64; CHUNK_SAMPLES];
    let n = CHUNK_SAMPLES as f64;
    for (i, slot) in w.iter_mut().enumerate() {
        *slot = (0.5 * (1.0 - (2.0 * PI * i as f64 / n).cos())) / 32_768.0;
    }
    w
});

static GOERTZEL_COEFFS: LazyLock<[f64; VIZ_BANDS]> = LazyLock::new(|| {
    let mut c = [0.0_f64; VIZ_BANDS];
    for (i, &freq) in BAND_FREQS_HZ.iter().enumerate() {
        c[i] = 2.0 * (2.0 * PI * freq / SAMPLE_RATE).cos();
    }
    c
});

/// Computes normalized 5-band spectral energy (`0.0..=1.0`) from mono 16-bit PCM samples
/// using a precomputed-window Goertzel filter bank (zero heap allocations, zero per-sample trig).
pub fn analyze_pcm_bands(samples: &[i16]) -> [f64; VIZ_BANDS] {
    if samples.is_empty() {
        return [0.0; VIZ_BANDS];
    }
    let n = samples.len() as f64;
    let coeffs = &*GOERTZEL_COEFFS;
    let mut windowed = [0.0_f64; CHUNK_SAMPLES];
    let use_precomputed = samples.len() == CHUNK_SAMPLES;
    if use_precomputed {
        let hann = &*HANN_WINDOW;
        for (dst, (&raw, &w)) in windowed.iter_mut().zip(samples.iter().zip(hann.iter())) {
            *dst = raw as f64 * w;
        }
    }

    let mut out = [0.0_f64; VIZ_BANDS];
    let norm = n * 0.25;

    for band_idx in 0..VIZ_BANDS {
        let coeff = coeffs[band_idx];
        let mut s_prev = 0.0_f64;
        let mut s_prev2 = 0.0_f64;

        if use_precomputed {
            for &x in &windowed {
                let s = x + coeff * s_prev - s_prev2;
                s_prev2 = s_prev;
                s_prev = s;
            }
        } else {
            for (i, &raw) in samples.iter().enumerate() {
                let win = 0.5 * (1.0 - (2.0 * PI * i as f64 / n).cos());
                let x = (raw as f64 / 32_768.0) * win;
                let s = x + coeff * s_prev - s_prev2;
                s_prev2 = s_prev;
                s_prev = s;
            }
        }
        let power = (s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2).max(0.0);
        let mag = power.sqrt() / norm;
        let shaped = (mag * 14.0 * BAND_GAINS[band_idx])
            .powf(0.48)
            .clamp(0.0, 1.0);
        out[band_idx] = shaped;
    }
    out
}

/// Spawns an on-demand PipeWire/PulseAudio monitor stream that runs ONLY while `active_rx`
/// is `true` (music playing). Immediately kills `parec` when paused/idle -> 0.0% idle CPU.
pub fn spawn_audio_visualizer(
    mut active_rx: watch::Receiver<bool>,
    levels_tx: mpsc::Sender<[f64; VIZ_BANDS]>,
) {
    tokio::spawn(async move {
        loop {
            if !*active_rx.borrow() {
                let _ = levels_tx.send([0.0; VIZ_BANDS]).await;
                if active_rx.changed().await.is_err() {
                    break;
                }
                continue;
            }

            let monitor = resolve_default_monitor().await;
            let mut child = match Command::new("parec")
                .args([
                    "--raw",
                    "--format=s16le",
                    "--rate=16000",
                    "--channels=1",
                    "--latency-msec=30",
                    "-d",
                    &monitor,
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
            {
                Ok(c) => c,
                Err(_) => {
                    // Back off cleanly if parec is unavailable on a headless machine.
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    continue;
                }
            };

            let Some(mut stdout) = child.stdout.take() else {
                continue;
            };
            let mut buf = vec![0u8; CHUNK_SAMPLES * 2];
            let mut samples = [0i16; CHUNK_SAMPLES];
            let mut smoothed = [0.0_f64; VIZ_BANDS];
            let mut last_was_silent = true;

            loop {
                tokio::select! {
                    changed = active_rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                        if !*active_rx.borrow() {
                            break;
                        }
                    }
                    read_res = stdout.read_exact(&mut buf) => {
                        if read_res.is_err() {
                            break;
                        }
                        for (i, &chunk) in buf.as_chunks::<2>().0.iter().enumerate() {
                            samples[i] = i16::from_le_bytes(chunk);
                        }
                        let raw = analyze_pcm_bands(&samples);
                        let mut is_silent = true;
                        for i in 0..VIZ_BANDS {
                            // Snappy attack, smooth decay.
                            let alpha = if raw[i] > smoothed[i] { 0.78 } else { 0.28 };
                            smoothed[i] += (raw[i] - smoothed[i]) * alpha;
                            if smoothed[i] >= 0.004 {
                                is_silent = false;
                            }
                        }
                        if is_silent {
                            if last_was_silent {
                                continue;
                            }
                            smoothed = [0.0; VIZ_BANDS];
                            last_was_silent = true;
                        } else {
                            last_was_silent = false;
                        }
                        if levels_tx.try_send(smoothed).is_err() {
                            // UI busy; drop oldest frame cleanly.
                        }
                    }
                }
            }
            let _ = child.kill().await;
            let _ = levels_tx.send([0.0; VIZ_BANDS]).await;
        }
    });
}

async fn resolve_default_monitor() -> String {
    if let Ok(out) = Command::new("pactl")
        .arg("get-default-sink")
        .kill_on_drop(true)
        .output()
        .await
        && out.status.success()
    {
        let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !sink.is_empty() {
            return format!("{sink}.monitor");
        }
    }
    "@DEFAULT_MONITOR@".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_produces_zero_bars() {
        let samples = [0i16; CHUNK_SAMPLES];
        let bars = analyze_pcm_bands(&samples);
        assert!(bars.iter().all(|&v| v == 0.0));
    }

    #[test]
    fn bass_sine_wave_peaks_in_bass_band() {
        let mut samples = [0i16; CHUNK_SAMPLES];
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f64 / SAMPLE_RATE;
            *s = ((2.0 * PI * 240.0 * t).sin() * 20_000.0) as i16;
        }
        let bars = analyze_pcm_bands(&samples);
        assert!(bars[1] > 0.5, "expected strong 240Hz band, got {bars:?}");
        assert!(bars[1] > bars[4], "bass should dominate treble: {bars:?}");
    }
}
