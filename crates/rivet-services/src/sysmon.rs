use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SysResourceSnapshot {
    pub cpu_percent: u8,
    pub ram_used_gb: f64,
    pub ram_total_gb: f64,
    pub ram_percent: u8,
    pub temp_c: Option<u8>,
}

/// Parses the first `cpu ...` aggregate line from `/proc/stat`.
pub fn parse_proc_stat_cpu(raw: &str) -> Option<CpuTimes> {
    let line = raw.lines().find(|l| l.starts_with("cpu "))?;
    let mut vals = line
        .split_whitespace()
        .skip(1)
        .filter_map(|s| s.parse::<u64>().ok());
    let user = vals.next()?;
    let nice = vals.next()?;
    let system = vals.next()?;
    let idle = vals.next()?;
    let iowait = vals.next().unwrap_or(0);
    let irq = vals.next().unwrap_or(0);
    let softirq = vals.next().unwrap_or(0);
    let steal = vals.next().unwrap_or(0);
    let total = user + nice + system + idle + iowait + irq + softirq + steal;
    Some(CpuTimes {
        total,
        idle: idle + iowait,
    })
}

pub fn cpu_percent_delta(prev: CpuTimes, curr: CpuTimes) -> u8 {
    let dt = curr.total.saturating_sub(prev.total);
    if dt == 0 {
        return 0;
    }
    let di = curr.idle.saturating_sub(prev.idle);
    let busy = dt.saturating_sub(di);
    ((busy as f64 / dt as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8
}

/// Parses `MemTotal` and `MemAvailable` (in kB) from `/proc/meminfo`.
pub fn parse_proc_meminfo(raw: &str) -> Option<(f64, f64, u8)> {
    let mut total_kb: Option<u64> = None;
    let mut avail_kb: Option<u64> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|s| s.parse().ok());
        }
        if total_kb.is_some() && avail_kb.is_some() {
            break;
        }
    }
    let total = total_kb?;
    if total == 0 {
        return None;
    }
    let avail = avail_kb.unwrap_or(0).min(total);
    let used = total.saturating_sub(avail);
    let used_gb = used as f64 / 1_048_576.0;
    let total_gb = total as f64 / 1_048_576.0;
    let pct = ((used as f64 / total as f64) * 100.0)
        .round()
        .clamp(0.0, 100.0) as u8;
    Some((used_gb, total_gb, pct))
}

fn read_cpu_temp_c() -> Option<u8> {
    let thermal = Path::new("/sys/class/thermal");
    let entries = std::fs::read_dir(thermal).ok()?;
    let mut fallback: Option<u8> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("thermal_zone") {
            continue;
        }
        let Ok(raw_temp) = std::fs::read_to_string(p.join("temp")) else {
            continue;
        };
        let Ok(milli_c) = raw_temp.trim().parse::<i64>() else {
            continue;
        };
        if !(5_000..=125_000).contains(&milli_c) {
            continue;
        }
        let c = (milli_c / 1_000).clamp(0, 125) as u8;
        let zone_type = std::fs::read_to_string(p.join("type")).unwrap_or_default();
        if zone_type.contains("x86_pkg_temp") || zone_type.contains("TCPU") {
            return Some(c);
        }
        fallback.get_or_insert(c);
    }
    fallback
}

/// On-demand system resource sampler (0% idle CPU — only called while the expanded Hub is open).
#[derive(Default)]
pub struct SysResourceSampler {
    prev_cpu: Option<CpuTimes>,
    last_sampled: Option<std::time::Instant>,
    cached: SysResourceSnapshot,
}

impl SysResourceSampler {
    pub fn sample_if_stale(&mut self) -> SysResourceSnapshot {
        let now = std::time::Instant::now();
        if let Some(last) = self.last_sampled
            && now.duration_since(last) < std::time::Duration::from_millis(900)
        {
            return self.cached;
        }
        self.last_sampled = Some(now);

        if let Ok(stat) = std::fs::read_to_string("/proc/stat")
            && let Some(curr) = parse_proc_stat_cpu(&stat)
        {
            if let Some(prev) = self.prev_cpu {
                self.cached.cpu_percent = cpu_percent_delta(prev, curr);
            }
            self.prev_cpu = Some(curr);
        }

        if let Ok(mem) = std::fs::read_to_string("/proc/meminfo")
            && let Some((used_gb, total_gb, pct)) = parse_proc_meminfo(&mem)
        {
            self.cached.ram_used_gb = used_gb;
            self.cached.ram_total_gb = total_gb;
            self.cached.ram_percent = pct;
        }

        self.cached.temp_c = read_cpu_temp_c();
        self.cached
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_computes_cpu_delta() {
        let s1 = "cpu  100 0 50 850 0 0 0 0 0 0\ncpu0 50 0 25 425\n";
        let s2 = "cpu  140 0 60 900 0 0 0 0 0 0\n";
        let t1 = parse_proc_stat_cpu(s1).unwrap();
        let t2 = parse_proc_stat_cpu(s2).unwrap();
        // total delta = 100, idle delta = 50 -> 50% busy
        assert_eq!(cpu_percent_delta(t1, t2), 50);
    }

    #[test]
    fn parses_proc_meminfo_gb_and_percent() {
        let raw = "MemTotal:        8388608 kB\nMemFree:         1000000 kB\nMemAvailable:    4194304 kB\n";
        let (used, total, pct) = parse_proc_meminfo(raw).unwrap();
        assert!((total - 8.0).abs() < 0.01);
        assert!((used - 4.0).abs() < 0.01);
        assert_eq!(pct, 50);
    }
}
