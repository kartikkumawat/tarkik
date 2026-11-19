//! Persistent system resource sampler for the Tarkik Engine.
//!
//! Detects hardware capabilities at startup and continuously samples process
//! resource usage, appending NDJSON records to a log file so the data survives
//! power-off.

use serde::{Deserialize, Serialize};
use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// ── ResourceTier ──────────────────────────────────────────────────────────────

/// Broad classification of the host machine's available resources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResourceTier {
    /// `total_ram_mb < 4096` OR `cpu_cores <= 2`
    Constrained,
    /// `total_ram_mb` in `4096..=8192` AND `cpu_cores` in `3..=4`
    Standard,
    /// `total_ram_mb > 8192` OR `cpu_cores > 4`
    High,
}

impl ResourceTier {
    /// Classify resource tier according to installed RAM and CPU core count.
    pub fn classify(total_ram_mb: u64, cpu_cores: usize) -> Self {
        if total_ram_mb < 4096 || cpu_cores <= 2 {
            ResourceTier::Constrained
        } else if total_ram_mb > 8192 || cpu_cores > 4 {
            ResourceTier::High
        } else {
            ResourceTier::Standard
        }
    }

    /// Return lowercase string representation (`"constrained"`, `"standard"`, `"high"`).
    pub fn as_str(self) -> &'static str {
        match self {
            ResourceTier::Constrained => "constrained",
            ResourceTier::Standard => "standard",
            ResourceTier::High => "high",
        }
    }
}

impl std::fmt::Display for ResourceTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

// ── GpuKind ──────────────────────────────────────────────────────────────────

/// Broad GPU classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GpuKind {
    /// Integrated GPU (e.g. Intel HD / Iris, AMD APU).
    Integrated,
    /// Discrete / dedicated GPU.
    Discrete,
    /// No GPU detected.
    None,
}

impl GpuKind {
    /// Return lowercase string representation (`"integrated"`, `"discrete"`, `"none"`).
    pub fn as_str(self) -> &'static str {
        match self {
            GpuKind::Integrated => "integrated",
            GpuKind::Discrete => "discrete",
            GpuKind::None => "none",
        }
    }
}

// ── HardwareProfile ───────────────────────────────────────────────────────────

/// Static hardware description derived once at engine startup.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareProfile {
    /// Logical CPU cores available to this process.
    pub cpu_cores: usize,
    /// Total installed RAM in MiB (best-effort; 0 if detection fails).
    pub total_ram_mb: u64,
    /// Broad GPU classification.
    pub gpu_kind: GpuKind,
    /// Coarse resource tier derived from RAM and core count.
    pub resource_tier: ResourceTier,
}

impl HardwareProfile {
    /// Detect hardware by running lightweight OS commands.
    ///
    /// Never panics — falls back to safe defaults on any failure.
    pub fn detect() -> Self {
        let cpu_cores = detect_cpu_cores();
        let total_ram_mb = detect_total_ram_mb();
        let gpu_kind = detect_gpu_kind();
        let resource_tier = ResourceTier::classify(total_ram_mb, cpu_cores);
        Self {
            cpu_cores,
            total_ram_mb,
            gpu_kind,
            resource_tier,
        }
    }
}

// ── AdaptiveConfig ────────────────────────────────────────────────────────────

/// Adaptive configuration derived from a [`ResourceTier`].
///
/// Automatically tunes Rayon worker count, Tokio thread count, API page sizes,
/// in-memory cache capacity, and file watcher activation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveConfig {
    /// The resource tier this configuration was derived from.
    pub tier: ResourceTier,
    /// Recommended thread pool size for Rayon compute tasks.
    pub rayon_threads: usize,
    /// Recommended worker thread count for Tokio runtime.
    pub tokio_workers: usize,
    /// Default page size for paginated API responses.
    pub page_size: usize,
    /// Maximum cache capacity for in-memory graph caches.
    pub cache_cap: usize,
    /// Whether file system watchers should be enabled.
    pub enable_watcher: bool,
}

impl AdaptiveConfig {
    /// Derive adaptive configuration parameters from a [`ResourceTier`].
    pub fn from_tier(tier: ResourceTier) -> Self {
        match tier {
            ResourceTier::Constrained => Self {
                tier,
                rayon_threads: 2,
                tokio_workers: 2,
                page_size: 30,
                cache_cap: 64,
                enable_watcher: false,
            },
            ResourceTier::Standard => Self {
                tier,
                rayon_threads: 4,
                tokio_workers: 4,
                page_size: 60,
                cache_cap: 256,
                enable_watcher: true,
            },
            ResourceTier::High => Self {
                tier,
                rayon_threads: 8,
                tokio_workers: 6,
                page_size: 120,
                cache_cap: 512,
                enable_watcher: true,
            },
        }
    }
}

// ── Hardware detection helpers (Windows) ─────────────────────────────────────

fn detect_cpu_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

/// Sum capacities reported by `wmic memorychip get capacity`.
fn detect_total_ram_mb() -> u64 {
    let output = std::process::Command::new("wmic")
        .args(["memorychip", "get", "capacity"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return 0,
    };

    let text = String::from_utf8_lossy(&output.stdout);
    let total_bytes: u64 = text
        .lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Capacity") {
                return None;
            }
            trimmed.parse::<u64>().ok()
        })
        .sum();

    total_bytes / (1024 * 1024)
}

/// Detect GPU kind via `wmic path win32_VideoController get name`.
fn detect_gpu_kind() -> GpuKind {
    let output = std::process::Command::new("wmic")
        .args(["path", "win32_VideoController", "get", "name"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return GpuKind::None,
    };

    let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();

    // Keywords that indicate an integrated (non-discrete) GPU
    let integrated_keywords = [
        "intel hd",
        "intel iris",
        "intel uhd",
        "intel(r) hd",
        "intel(r) iris",
        "intel(r) uhd",
        "amd radeon(tm)",     // AMD APU (Ryzen integrated)
        "amd radeon graphics",
        "vega",               // AMD Vega-based APU
    ];

    for kw in &integrated_keywords {
        if text.contains(kw) {
            return GpuKind::Integrated;
        }
    }

    // If we see any GPU name at all, classify as Discrete
    if text.lines().any(|l| {
        let t = l.trim();
        !t.is_empty() && !t.eq_ignore_ascii_case("name")
    }) {
        GpuKind::Discrete
    } else {
        GpuKind::None
    }
}

// ── Timestamp helper ──────────────────────────────────────────────────────────

/// Returns an RFC-3339-ish UTC timestamp string (`YYYY-MM-DDTHH:MM:SSZ`).
fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();

    // Manual decomposition — no chrono dependency.
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    let days = secs / 86400; // days since 1970-01-01

    // Gregorian calendar decomposition
    let (year, month, day) = days_to_ymd(days);

    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Convert days-since-epoch to `(year, month, day)`.
fn days_to_ymd(mut z: u64) -> (u32, u32, u32) {
    // Algorithm from http://howardhinnant.github.io/date_algorithms.html
    z += 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as u32, m as u32, d as u32)
}

// ── Process metric helpers ────────────────────────────────────────────────────

/// Sample RSS (Working-Set) in MiB for the current process via `tasklist`.
fn sample_rss_mb(pid: u32) -> f64 {
    // tasklist output (CSV, no header):
    // "Image Name","PID","Session Name","Session#","Mem Usage"
    // "tarkik.exe","1234","Console","1","56,432 K"
    let output = std::process::Command::new("tasklist")
        .args(["/fi", &format!("pid eq {pid}"), "/fo", "csv", "/nh"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return 0.0,
    };

    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let fields: Vec<&str> = line.split(',').collect();
        if fields.len() >= 5 {
            // Field 4 is the memory column, e.g. `"56,432 K"`
            let raw = fields[4].trim().trim_matches('"');
            // Strip " K" and remove thousands separators
            let digits: String = raw
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if let Ok(kb) = digits.parse::<u64>() {
                return kb as f64 / 1024.0;
            }
        }
    }
    0.0
}

/// Sample CPU % for the current process via `typeperf`.
///
/// Returns `0.0` on any failure (typeperf may not be available in all envs).
fn sample_cpu_pct(process_name: &str) -> f64 {
    // typeperf "\Process(name)\% Processor Time" -sc 1
    // Output lines:
    //   "(PDH-CSV 4.0)","\\HOST\Process(name)\% Processor Time"
    //   "timestamp","value"
    let counter = format!(r#"\Process({})\% Processor Time"#, process_name);
    let output = std::process::Command::new("typeperf")
        .args([&counter, "-sc", "1"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        _ => return 0.0,
    };

    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        // Skip header lines (they don't start with a quote followed by a date)
        if !line.starts_with('"') {
            continue;
        }
        let fields: Vec<&str> = line.splitn(3, ',').collect();
        if fields.len() >= 2 {
            let val_raw = fields[1].trim().trim_matches('"');
            if let Ok(v) = val_raw.parse::<f64>() {
                if v >= 0.0 {
                    // Clamp to 0–100 and account for multi-core over-reporting
                    return v.clamp(0.0, 100.0);
                }
            }
        }
    }
    0.0
}

// ── SystemProfiler ────────────────────────────────────────────────────────────

/// Runs a background thread that samples process resources every 5 seconds
/// and appends NDJSON records to a log file.
pub struct SystemProfiler {
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SystemProfiler {
    /// Create and start the profiler.
    ///
    /// * `log_path` — path to the append-only NDJSON log file.
    /// * `hw`       — hardware profile detected at startup.
    pub fn new(log_path: PathBuf, hw: HardwareProfile) -> Self {
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_clone = Arc::clone(&shutdown);

        let handle = thread::Builder::new()
            .name("tarkik-profiler".into())
            .spawn(move || profiler_loop(log_path, hw, shutdown_clone))
            .expect("failed to spawn tarkik-profiler thread");

        Self {
            shutdown,
            handle: Some(handle),
        }
    }

    /// Signal the background thread to stop and wait for it to exit.
    pub fn stop(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for SystemProfiler {
    fn drop(&mut self) {
        // If the caller didn't call stop(), do a best-effort shutdown.
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// ── Background loop ───────────────────────────────────────────────────────────

fn open_log(path: &Path) -> Option<File> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

fn write_line(file: &mut File, line: &str) {
    let _ = writeln!(file, "{line}");
    let _ = file.flush();
}

fn profiler_loop(log_path: PathBuf, hw: HardwareProfile, shutdown: Arc<AtomicBool>) {
    let mut file = match open_log(&log_path) {
        Some(f) => f,
        None => return, // Can't open log — exit silently
    };

    let pid = std::process::id();
    let tier_str = hw.resource_tier.as_str();
    let gpu_str = hw.gpu_kind.as_str();

    // Startup event
    let start_event = serde_json::json!({
        "event": "start",
        "ts": utc_now(),
        "tier": tier_str,
        "cpu_cores": hw.cpu_cores,
        "total_ram_mb": hw.total_ram_mb,
    });
    write_line(&mut file, &start_event.to_string());

    // Derive a process name for typeperf (strip path, strip extension).
    let process_name = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "tarkik".to_string());

    const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);
    const SLEEP_TICK: Duration = Duration::from_millis(500);

    let mut elapsed = Duration::ZERO;

    loop {
        thread::sleep(SLEEP_TICK);
        elapsed += SLEEP_TICK;

        if shutdown.load(Ordering::Relaxed) {
            break;
        }

        if elapsed >= SAMPLE_INTERVAL {
            elapsed = Duration::ZERO;

            let rss_mb = sample_rss_mb(pid);
            let cpu_pct = sample_cpu_pct(&process_name);

            // Sample JSON line format:
            // {"ts":"2026-11-18T22:00:00Z","cpu_pct":5.2,"rss_mb":56.4,"total_ram_mb":7876,"cpu_cores":4,"gpu":"integrated","tier":"standard","pid":1234}
            let sample = serde_json::json!({
                "ts": utc_now(),
                "cpu_pct": (cpu_pct * 10.0).round() / 10.0,
                "rss_mb": (rss_mb * 10.0).round() / 10.0,
                "total_ram_mb": hw.total_ram_mb,
                "cpu_cores": hw.cpu_cores,
                "gpu": gpu_str,
                "tier": tier_str,
                "pid": pid,
            });
            write_line(&mut file, &sample.to_string());
        }
    }

    // Shutdown event
    let stop_event = serde_json::json!({
        "event": "stop",
        "ts": utc_now(),
    });
    write_line(&mut file, &stop_event.to_string());
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_tier_constrained_low_ram() {
        assert_eq!(ResourceTier::classify(2048, 4), ResourceTier::Constrained);
    }

    #[test]
    fn resource_tier_constrained_low_cores() {
        assert_eq!(ResourceTier::classify(8192, 2), ResourceTier::Constrained);
    }

    #[test]
    fn resource_tier_standard() {
        assert_eq!(ResourceTier::classify(8192, 4), ResourceTier::Standard);
        assert_eq!(ResourceTier::classify(4096, 3), ResourceTier::Standard);
    }

    #[test]
    fn resource_tier_high_ram() {
        assert_eq!(ResourceTier::classify(16384, 4), ResourceTier::High);
    }

    #[test]
    fn resource_tier_high_cores() {
        assert_eq!(ResourceTier::classify(8192, 8), ResourceTier::High);
    }

    #[test]
    fn adaptive_config_from_tier() {
        let constrained = AdaptiveConfig::from_tier(ResourceTier::Constrained);
        assert_eq!(constrained.tier, ResourceTier::Constrained);
        assert_eq!(constrained.rayon_threads, 2);
        assert_eq!(constrained.tokio_workers, 2);
        assert_eq!(constrained.page_size, 30);
        assert_eq!(constrained.cache_cap, 64);
        assert!(!constrained.enable_watcher);

        let standard = AdaptiveConfig::from_tier(ResourceTier::Standard);
        assert_eq!(standard.tier, ResourceTier::Standard);
        assert_eq!(standard.rayon_threads, 4);
        assert_eq!(standard.tokio_workers, 4);
        assert_eq!(standard.page_size, 60);
        assert_eq!(standard.cache_cap, 256);
        assert!(standard.enable_watcher);

        let high = AdaptiveConfig::from_tier(ResourceTier::High);
        assert_eq!(high.tier, ResourceTier::High);
        assert_eq!(high.rayon_threads, 8);
        assert_eq!(high.tokio_workers, 6);
        assert_eq!(high.page_size, 120);
        assert_eq!(high.cache_cap, 512);
        assert!(high.enable_watcher);
    }

    #[test]
    fn utc_now_format() {
        let ts = utc_now();
        assert_eq!(ts.len(), 20);
        assert!(ts.ends_with('Z'));
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[7..8], "-");
        assert_eq!(&ts[10..11], "T");
    }

    #[test]
    fn detect_cpu_cores_nonzero() {
        assert!(detect_cpu_cores() >= 1);
    }
}
