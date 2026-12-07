//! Persistent system resource sampler for the Tarkik Engine.
//!
//! Detects hardware and cgroup v2/v1 container limits at startup without
//! spawning external subprocesses, and samples process resource usage in O(1)
//! via `/proc/self/statm` and `mimalloc`'s `mi_process_info`.

use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, OnceLock},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// ── ResourceTier ──────────────────────────────────────────────────────────────

/// Broad classification of the host or container's available resources.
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
    /// Classify resource tier according to installed/cgroup RAM and CPU core count.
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

    /// Returns the process-wide [`ResourceTier`], detected once at startup.
    pub fn global() -> Self {
        HardwareProfile::global().resource_tier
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
    /// Logical CPU cores available to this process (respecting cgroup v2/v1 quotas).
    pub cpu_cores: usize,
    /// Total RAM in MiB (minimum of host `/proc/meminfo` and finite cgroup limit; 0 if unavailable).
    pub total_ram_mb: u64,
    /// Broad GPU classification.
    pub gpu_kind: GpuKind,
    /// Coarse resource tier derived from RAM and core count.
    pub resource_tier: ResourceTier,
}

static HARDWARE_PROFILE: OnceLock<HardwareProfile> = OnceLock::new();

impl HardwareProfile {
    /// Returns the process-wide hardware profile, detected once at startup.
    pub fn global() -> &'static Self {
        HARDWARE_PROFILE.get_or_init(Self::detect)
    }

    /// Detect hardware and cgroup limits using direct `/proc` and `/sys` reads.
    ///
    /// Never spawns subprocesses and never panics — falls back to safe defaults on any failure.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdaptiveConfig {
    /// The resource tier this configuration was derived from.
    pub tier: ResourceTier,
    /// Recommended thread pool size for foreground Rayon compute tasks.
    pub rayon_threads: usize,
    /// Recommended thread pool size for background Rayon tasks.
    pub rayon_bg_threads: usize,
    /// Recommended worker thread count for Tokio runtime (hard-capped at 2 for I/O).
    pub tokio_workers: usize,
    /// SQLite page cache size in KiB.
    pub sqlite_cache_kib: usize,
    /// Default page size for paginated API responses.
    pub page_size: usize,
    /// Maximum cache capacity for in-memory graph caches.
    pub cache_cap: usize,
    /// Whether file system watchers should be enabled.
    pub enable_watcher: bool,
}

impl AdaptiveConfig {
    /// Derive adaptive configuration parameters from a [`ResourceTier`] using the
    /// startup-detected core count.
    pub fn from_tier(tier: ResourceTier) -> Self {
        Self::from_tier_with_cores(tier, HardwareProfile::global().cpu_cores)
    }

    /// Derive adaptive configuration parameters from a [`ResourceTier`] and explicit core count.
    pub fn from_tier_with_cores(tier: ResourceTier, physical_cores: usize) -> Self {
        let rayon_threads = physical_cores.saturating_sub(1).max(1);
        let rayon_bg_threads = (physical_cores / 3).max(1);
        let tokio_workers = 2;

        match tier {
            ResourceTier::Constrained => Self {
                tier,
                rayon_threads,
                rayon_bg_threads,
                tokio_workers,
                sqlite_cache_kib: 8192,
                page_size: 30,
                cache_cap: 64,
                enable_watcher: false,
            },
            ResourceTier::Standard => Self {
                tier,
                rayon_threads,
                rayon_bg_threads,
                tokio_workers,
                sqlite_cache_kib: 16384,
                page_size: 60,
                cache_cap: 256,
                enable_watcher: true,
            },
            ResourceTier::High => Self {
                tier,
                rayon_threads,
                rayon_bg_threads,
                tokio_workers,
                sqlite_cache_kib: 32768,
                page_size: 120,
                cache_cap: 512,
                enable_watcher: true,
            },
        }
    }
}

// ── Cgroup v2 & v1 + /proc Parsers ────────────────────────────────────────────

/// Parse the cgroup v2 relative path (`0::<rel_path>`) from `/proc/self/cgroup` content.
pub fn parse_cgroup_v2_rel_path(proc_cgroup: &str) -> Option<&str> {
    for line in proc_cgroup.lines() {
        if let Some(rest) = line.strip_prefix("0::") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

/// Parse a cgroup v1 controller relative path (e.g. `4:memory:/docker/...`).
pub fn parse_cgroup_v1_rel_path<'a>(proc_cgroup: &'a str, controller: &str) -> Option<&'a str> {
    for line in proc_cgroup.lines() {
        let mut parts = line.splitn(3, ':');
        let _id = parts.next()?;
        let controllers = parts.next()?;
        let path = parts.next()?;
        if controllers.split(',').any(|c| c == controller) {
            let trimmed = path.trim();
            if !trimmed.is_empty() {
                return Some(trimmed);
            }
        }
    }
    None
}

/// Parse a cgroup `memory.max` or `memory.limit_in_bytes` value (`"max"` -> `None`).
pub fn parse_memory_max(content: &str) -> Option<u64> {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("max") {
        return None;
    }
    trimmed.parse::<u64>().ok().filter(|&v| v > 0)
}

/// Parse cgroup v2 `cpu.max` (`"<quota> <period>"`), returning effective core count via
/// `quota.div_ceil(period).max(1)`. Returns `None` when quota is `"max"`.
pub fn parse_cpu_max(content: &str) -> Option<usize> {
    let mut parts = content.split_whitespace();
    let quota_str = parts.next()?;
    let period_str = parts.next()?;
    if quota_str.eq_ignore_ascii_case("max") {
        return None;
    }
    let quota = quota_str.parse::<u64>().ok()?;
    let period = period_str.parse::<u64>().ok()?;
    if period == 0 {
        return None;
    }
    Some(quota.div_ceil(period).max(1) as usize)
}

/// Walk upward from `<cgroup_root>/<rel_path>` to `<cgroup_root>`, collecting the
/// minimum finite `memory.max` (bytes) across all ancestor cgroup v2 directories.
pub fn resolve_cgroup_v2_memory_max(cgroup_root: &Path, rel_path: &str) -> Option<u64> {
    let rel = rel_path.trim_start_matches('/');
    let mut current = if rel.is_empty() {
        cgroup_root.to_path_buf()
    } else {
        cgroup_root.join(rel)
    };

    let mut min_limit: Option<u64> = None;
    loop {
        if let Ok(content) = fs::read_to_string(current.join("memory.max")) {
            if let Some(limit) = parse_memory_max(&content) {
                min_limit = Some(match min_limit {
                    Some(prev) => prev.min(limit),
                    None => limit,
                });
            }
        }
        if current == cgroup_root {
            break;
        }
        if !current.pop() || !current.starts_with(cgroup_root) {
            break;
        }
    }
    min_limit
}

/// Walk upward from `<cgroup_root>/<rel_path>` to `<cgroup_root>`, collecting the
/// minimum finite `cpu.max` core limit across all ancestor cgroup v2 directories.
pub fn resolve_cgroup_v2_cpu_max(cgroup_root: &Path, rel_path: &str) -> Option<usize> {
    let rel = rel_path.trim_start_matches('/');
    let mut current = if rel.is_empty() {
        cgroup_root.to_path_buf()
    } else {
        cgroup_root.join(rel)
    };

    let mut min_cores: Option<usize> = None;
    loop {
        if let Ok(content) = fs::read_to_string(current.join("cpu.max")) {
            if let Some(cores) = parse_cpu_max(&content) {
                min_cores = Some(match min_cores {
                    Some(prev) => prev.min(cores),
                    None => cores,
                });
            }
        }
        if current == cgroup_root {
            break;
        }
        if !current.pop() || !current.starts_with(cgroup_root) {
            break;
        }
    }
    min_cores
}

/// Parse `MemTotal:` in bytes from `/proc/meminfo` content.
pub fn parse_meminfo_total_bytes(meminfo: &str) -> Option<u64> {
    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb = rest
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())?;
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

fn detect_cpu_cores() -> usize {
    let host_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1);

    #[cfg(target_os = "linux")]
    {
        if let Ok(proc_cgroup) = fs::read_to_string("/proc/self/cgroup") {
            let cgroup_root = Path::new("/sys/fs/cgroup");
            if let Some(rel) = parse_cgroup_v2_rel_path(&proc_cgroup) {
                if let Some(cg_cores) = resolve_cgroup_v2_cpu_max(cgroup_root, rel) {
                    return host_cores.min(cg_cores).max(1);
                }
            } else if let Some(rel) = parse_cgroup_v1_rel_path(&proc_cgroup, "cpu") {
                let cpu_dir = cgroup_root.join("cpu").join(rel.trim_start_matches('/'));
                if let (Ok(q_str), Ok(p_str)) = (
                    fs::read_to_string(cpu_dir.join("cpu.cfs_quota_us")),
                    fs::read_to_string(cpu_dir.join("cpu.cfs_period_us")),
                ) {
                    if let (Ok(q), Ok(p)) =
                        (q_str.trim().parse::<i64>(), p_str.trim().parse::<i64>())
                    {
                        if q > 0 && p > 0 {
                            let cg_cores = (q as u64).div_ceil(p as u64).max(1) as usize;
                            return host_cores.min(cg_cores).max(1);
                        }
                    }
                }
            }
        }
    }

    host_cores
}

fn detect_total_ram_mb() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let host_bytes = fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|s| parse_meminfo_total_bytes(&s));

        let cg_bytes = fs::read_to_string("/proc/self/cgroup")
            .ok()
            .and_then(|proc_cgroup| {
                let cgroup_root = Path::new("/sys/fs/cgroup");
                if let Some(rel) = parse_cgroup_v2_rel_path(&proc_cgroup) {
                    resolve_cgroup_v2_memory_max(cgroup_root, rel)
                } else if let Some(rel) = parse_cgroup_v1_rel_path(&proc_cgroup, "memory") {
                    let mem_path = cgroup_root
                        .join("memory")
                        .join(rel.trim_start_matches('/'))
                        .join("memory.limit_in_bytes");
                    fs::read_to_string(mem_path)
                        .ok()
                        .and_then(|s| parse_memory_max(&s))
                } else {
                    None
                }
            });

        let effective_bytes = match (host_bytes, cg_bytes) {
            (Some(h), Some(c)) => h.min(c),
            (Some(h), None) => h,
            (None, Some(c)) => c,
            (None, None) => 0,
        };
        effective_bytes / (1024 * 1024)
    }

    #[cfg(target_os = "windows")]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            dw_length: u32,
            dw_memory_load: u32,
            ull_total_phys: u64,
            ull_avail_phys: u64,
            ull_total_page_file: u64,
            ull_avail_page_file: u64,
            ull_total_virtual: u64,
            ull_avail_virtual: u64,
            ull_avail_extended_virtual: u64,
        }
        extern "system" {
            fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
        }
        let mut status = MemoryStatusEx {
            dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
            dw_memory_load: 0,
            ull_total_phys: 0,
            ull_avail_phys: 0,
            ull_total_page_file: 0,
            ull_avail_page_file: 0,
            ull_total_virtual: 0,
            ull_avail_virtual: 0,
            ull_avail_extended_virtual: 0,
        };
        // SAFETY: `status.dw_length` is initialized to `size_of::<MemoryStatusEx>()`
        // and `GlobalMemoryStatusEx` writes only to the valid stack struct.
        #[allow(unsafe_code)]
        let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
        if ok != 0 {
            return status.ull_total_phys / (1024 * 1024);
        }
        0
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::{c_char, c_int, c_void};
        extern "C" {
            fn sysctlbyname(
                name: *const c_char,
                oldp: *mut c_void,
                oldlenp: *mut usize,
                newp: *mut c_void,
                newlen: usize,
            ) -> c_int;
        }
        let mut memsize: u64 = 0;
        let mut len: usize = std::mem::size_of::<u64>();
        let name = b"hw.memsize\0";
        // SAFETY: `name` is NUL-terminated, `memsize` is a stack `u64`, and `len` is initialized
        // to `size_of::<u64>()` so `sysctlbyname` writes at most 8 bytes into `memsize`.
        #[allow(unsafe_code)]
        let rc = unsafe {
            sysctlbyname(
                name.as_ptr().cast::<c_char>(),
                (&mut memsize as *mut u64).cast::<c_void>(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && len == std::mem::size_of::<u64>() {
            return memsize / (1024 * 1024);
        }
        0
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        0
    }
}

fn detect_gpu_kind() -> GpuKind {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = fs::read_dir("/sys/class/drm") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if !name_str.starts_with("card") || name_str.contains('-') {
                    continue;
                }
                let vendor_path = entry.path().join("device/vendor");
                if let Ok(vendor) = fs::read_to_string(vendor_path) {
                    let v = vendor.trim();
                    if v.eq_ignore_ascii_case("0x10de") {
                        return GpuKind::Discrete; // NVIDIA
                    }
                    if v.eq_ignore_ascii_case("0x8086") {
                        return GpuKind::Integrated; // Intel
                    }
                    if v.eq_ignore_ascii_case("0x1002") {
                        return GpuKind::Discrete; // AMD
                    }
                }
            }
        }
    }
    GpuKind::None
}

// ── O(1) Process Metrics (/proc/self/statm + mi_process_info) ─────────────────

/// O(1) process memory and CPU snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessMetricsSnapshot {
    /// Resident Set Size in bytes.
    pub rss_bytes: u64,
    /// Committed virtual memory in bytes (from `mi_process_info`).
    pub commit_bytes: u64,
    /// Cumulative page faults (from `mi_process_info`).
    pub page_faults: u64,
    /// User-mode CPU time in milliseconds.
    pub user_msecs: u64,
    /// Kernel-mode CPU time in milliseconds.
    pub system_msecs: u64,
    /// Process elapsed wall time in milliseconds.
    pub elapsed_msecs: u64,
}

/// Parse resident bytes from `/proc/self/statm` given `page_size` (typically 4096).
pub fn parse_statm_rss_bytes(statm: &str, page_size: u64) -> Option<u64> {
    let resident_pages = statm.split_whitespace().nth(1)?.parse::<u64>().ok()?;
    Some(resident_pages.saturating_mul(page_size))
}

/// Sample O(1) process metrics via `/proc/self/statm` and `libmimalloc_sys::mi_process_info`.
#[allow(unsafe_code)]
pub fn sample_process_metrics() -> ProcessMetricsSnapshot {
    let mut elapsed_msecs: usize = 0;
    let mut user_msecs: usize = 0;
    let mut system_msecs: usize = 0;
    let mut current_rss: usize = 0;
    let mut peak_rss: usize = 0;
    let mut current_commit: usize = 0;
    let mut peak_commit: usize = 0;
    let mut page_faults: usize = 0;

    // SAFETY: All pointers point to initialized stack `usize` locals.
    unsafe {
        libmimalloc_sys::mi_process_info(
            &mut elapsed_msecs,
            &mut user_msecs,
            &mut system_msecs,
            &mut current_rss,
            &mut peak_rss,
            &mut current_commit,
            &mut peak_commit,
            &mut page_faults,
        );
    }

    #[cfg(target_os = "linux")]
    let rss_bytes = fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| parse_statm_rss_bytes(&s, 4096))
        .unwrap_or(current_rss as u64);
    #[cfg(not(target_os = "linux"))]
    let rss_bytes = current_rss as u64;

    ProcessMetricsSnapshot {
        rss_bytes,
        commit_bytes: current_commit as u64,
        page_faults: page_faults as u64,
        user_msecs: user_msecs as u64,
        system_msecs: system_msecs as u64,
        elapsed_msecs: elapsed_msecs as u64,
    }
}

/// Return the OS-native process peak resident set size (high-water mark) in bytes.
///
/// - macOS / iOS: `getrusage(RUSAGE_SELF).ru_maxrss` (already bytes)
/// - Other Unix (Linux, BSD, etc.): `getrusage(RUSAGE_SELF).ru_maxrss * 1024` (KiB -> bytes)
/// - Windows: `PROCESS_MEMORY_COUNTERS::PeakWorkingSetSize` via `K32GetProcessMemoryInfo`
pub fn peak_rss_bytes() -> u64 {
    #[cfg(unix)]
    {
        use std::ffi::{c_int, c_long};
        #[repr(C)]
        #[derive(Default)]
        struct TimeVal {
            tv_sec: c_long,
            tv_usec: c_long,
        }
        #[repr(C)]
        #[derive(Default)]
        struct Rusage {
            ru_utime: TimeVal,
            ru_stime: TimeVal,
            ru_maxrss: c_long,
            _rest: [c_long; 13],
        }
        const RUSAGE_SELF: c_int = 0;
        extern "C" {
            fn getrusage(who: c_int, usage: *mut Rusage) -> c_int;
        }
        let mut usage = Rusage::default();
        // SAFETY: `usage` is a zero-initialized stack `Rusage` struct matching the platform
        // `struct rusage` ABI, and `getrusage(RUSAGE_SELF, &mut usage)` writes only within it.
        #[allow(unsafe_code)]
        let rc = unsafe { getrusage(RUSAGE_SELF, &mut usage) };
        if rc == 0 && usage.ru_maxrss > 0 {
            #[cfg(any(target_os = "macos", target_os = "ios"))]
            {
                return usage.ru_maxrss as u64;
            }
            #[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
            {
                return (usage.ru_maxrss as u64).saturating_mul(1024);
            }
        }
        0
    }

    #[cfg(windows)]
    {
        use std::ffi::c_void;
        #[repr(C)]
        #[allow(non_snake_case)]
        struct PROCESS_MEMORY_COUNTERS {
            cb: u32,
            PageFaultCount: u32,
            PeakWorkingSetSize: usize,
            WorkingSetSize: usize,
            QuotaPeakPagedPoolUsage: usize,
            QuotaPagedPoolUsage: usize,
            QuotaPeakNonPagedPoolUsage: usize,
            QuotaNonPagedPoolUsage: usize,
            PagefileUsage: usize,
            PeakPagefileUsage: usize,
        }
        extern "system" {
            fn GetCurrentProcess() -> *mut c_void;
            fn K32GetProcessMemoryInfo(
                process: *mut c_void,
                ppsmem_counters: *mut PROCESS_MEMORY_COUNTERS,
                cb: u32,
            ) -> i32;
        }
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb,
            PageFaultCount: 0,
            PeakWorkingSetSize: 0,
            WorkingSetSize: 0,
            QuotaPeakPagedPoolUsage: 0,
            QuotaPagedPoolUsage: 0,
            QuotaPeakNonPagedPoolUsage: 0,
            QuotaNonPagedPoolUsage: 0,
            PagefileUsage: 0,
            PeakPagefileUsage: 0,
        };
        // SAFETY: `counters.cb` is initialized to `size_of::<PROCESS_MEMORY_COUNTERS>()`,
        // `GetCurrentProcess()` returns the current process pseudo-handle, and
        // `K32GetProcessMemoryInfo` writes only to `counters`.
        #[allow(unsafe_code)]
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, cb) };
        if ok != 0 {
            return counters.PeakWorkingSetSize as u64;
        }
        0
    }

    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

/// Detailed memory rollup parsed from `/proc/self/smaps_rollup` (phase-end summaries & benchmarks only).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmapsRollup {
    /// Total Resident Set Size in bytes.
    pub rss_bytes: u64,
    /// Proportional Set Size in bytes.
    pub pss_bytes: u64,
    /// Private clean pages in bytes (e.g. `mmap`'d `.rkyv` read-cache).
    pub private_clean_bytes: u64,
    /// Private dirty pages in bytes.
    pub private_dirty_bytes: u64,
}

impl SmapsRollup {
    /// Total Unique Set Size (`Private_Clean + Private_Dirty`).
    pub fn uss_bytes(self) -> u64 {
        self.private_clean_bytes
            .saturating_add(self.private_dirty_bytes)
    }
}

/// Parse `/proc/self/smaps_rollup` text into [`SmapsRollup`].
pub fn parse_smaps_rollup(content: &str) -> Option<SmapsRollup> {
    let mut rollup = SmapsRollup::default();
    let mut found_any = false;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(kb_str) = parts.next() else {
            continue;
        };
        let Ok(kb) = kb_str.parse::<u64>() else {
            continue;
        };
        let bytes = kb.saturating_mul(1024);
        match key {
            "Rss:" => {
                rollup.rss_bytes = bytes;
                found_any = true;
            }
            "Pss:" => {
                rollup.pss_bytes = bytes;
                found_any = true;
            }
            "Private_Clean:" => {
                rollup.private_clean_bytes = bytes;
                found_any = true;
            }
            "Private_Dirty:" => {
                rollup.private_dirty_bytes = bytes;
                found_any = true;
            }
            _ => {}
        }
    }

    found_any.then_some(rollup)
}

/// Read `/proc/self/smaps_rollup` on Linux. Reserved for phase-end summaries and benchmark gates.
pub fn read_smaps_rollup() -> Option<SmapsRollup> {
    #[cfg(target_os = "linux")]
    {
        fs::read_to_string("/proc/self/smaps_rollup")
            .ok()
            .and_then(|s| parse_smaps_rollup(&s))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

// ── Timestamp helper ──────────────────────────────────────────────────────────

/// Returns an RFC-3339-ish UTC timestamp string (`YYYY-MM-DDTHH:MM:SSZ`).
fn utc_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();

    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    let days = secs / 86400;

    let (year, month, day) = days_to_ymd(days);

    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Convert days-since-epoch to `(year, month, day)`.
fn days_to_ymd(mut z: u64) -> (u32, u32, u32) {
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

// ── SystemProfiler ────────────────────────────────────────────────────────────

/// Maximum size of `tarkik-profile.jsonl` before rotating to `.1` (10 MiB).
pub const PROFILE_MAX_BYTES: u64 = 10 * 1024 * 1024;

/// Returns `true` if `tarkik-profile.jsonl` disk writes are enabled via `--profile` or `TARKIK_PROFILE=1`.
pub fn is_profiling_enabled() -> bool {
    if std::env::var_os("TARKIK_PROFILE")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    {
        return true;
    }
    std::env::args_os().any(|arg| arg == "--profile")
}

/// Runs a background thread that samples process resources every 5 seconds
/// and appends NDJSON records to a log file (disabled by default unless `--profile` or `TARKIK_PROFILE=1` is set).
pub struct SystemProfiler {
    shutdown: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl SystemProfiler {
    /// Create and start the profiler if `--profile` or `TARKIK_PROFILE=1` is active; otherwise no-op.
    pub fn new(log_path: PathBuf, hw: HardwareProfile) -> Self {
        if !is_profiling_enabled() {
            return Self {
                shutdown: Arc::new((Mutex::new(false), Condvar::new())),
                handle: None,
            };
        }
        Self::with_max_bytes(log_path, hw, PROFILE_MAX_BYTES)
    }

    /// Create and start the profiler unconditionally with an explicit rotation cap in bytes.
    pub fn with_max_bytes(log_path: PathBuf, hw: HardwareProfile, max_bytes: u64) -> Self {
        let shutdown = Arc::new((Mutex::new(false), Condvar::new()));
        let shutdown_clone = Arc::clone(&shutdown);

        let handle = thread::Builder::new()
            .name("tarkik-profiler".into())
            .spawn(move || profiler_loop(log_path, hw, shutdown_clone, max_bytes.max(128)))
            .expect("failed to spawn tarkik-profiler thread");

        Self {
            shutdown,
            handle: Some(handle),
        }
    }

    fn shutdown_and_join(&mut self) {
        if let Some(h) = self.handle.take() {
            if let Ok(mut stopped) = self.shutdown.0.lock() {
                *stopped = true;
                self.shutdown.1.notify_all();
            }
            let _ = h.join();
        }
    }

    /// Signal the background thread to stop and wait for it to exit.
    pub fn stop(mut self) {
        self.shutdown_and_join();
    }
}

impl Drop for SystemProfiler {
    fn drop(&mut self) {
        self.shutdown_and_join();
    }
}

// ── Background loop ───────────────────────────────────────────────────────────

fn open_log(path: &Path) -> Option<(File, u64)> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()?;
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    Some((file, len))
}

fn write_line_bounded(
    file_opt: &mut Option<File>,
    log_path: &Path,
    backup_path: &Path,
    bytes_written: &mut u64,
    max_bytes: u64,
    line: &str,
) {
    let needed = line.len() as u64 + 1;
    if *bytes_written + needed > max_bytes {
        if let Some(mut f) = file_opt.take() {
            let _ = f.flush();
        }
        let _ = fs::remove_file(backup_path);
        let _ = fs::rename(log_path, backup_path);
        if let Some((new_file, new_len)) = open_log(log_path) {
            *file_opt = Some(new_file);
            *bytes_written = new_len;
        }
    }
    if let Some(ref mut file) = file_opt {
        if writeln!(file, "{line}").is_ok() {
            let _ = file.flush();
            *bytes_written += needed;
        }
    }
}

fn profiler_loop(
    log_path: PathBuf,
    hw: HardwareProfile,
    shutdown: Arc<(Mutex<bool>, Condvar)>,
    max_bytes: u64,
) {
    let (file, mut bytes_written) = match open_log(&log_path) {
        Some(pair) => pair,
        None => return,
    };
    let mut file_opt = Some(file);
    let mut backup_os = log_path.as_os_str().to_os_string();
    backup_os.push(".1");
    let backup_path = PathBuf::from(backup_os);

    let pid = std::process::id();
    let tier_str = hw.resource_tier.as_str();
    let gpu_str = hw.gpu_kind.as_str();

    let start_event = serde_json::json!({
        "event": "start",
        "ts": utc_now(),
        "tier": tier_str,
        "cpu_cores": hw.cpu_cores,
        "total_ram_mb": hw.total_ram_mb,
    });
    write_line_bounded(
        &mut file_opt,
        &log_path,
        &backup_path,
        &mut bytes_written,
        max_bytes,
        &start_event.to_string(),
    );

    const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);

    let mut prev_metrics = sample_process_metrics();
    let mut has_sampled = false;

    let mut record_sample = |prev: &mut ProcessMetricsSnapshot| {
        let cur = sample_process_metrics();
        let rss_mb = cur.rss_bytes as f64 / (1024.0 * 1024.0);
        let cpu_delta_ms = cur
            .user_msecs
            .saturating_add(cur.system_msecs)
            .saturating_sub(prev.user_msecs.saturating_add(prev.system_msecs));
        let wall_delta_ms = cur.elapsed_msecs.saturating_sub(prev.elapsed_msecs);
        let cpu_pct = if wall_delta_ms > 0 {
            ((cpu_delta_ms as f64 / wall_delta_ms as f64) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        *prev = cur;

        let sample = serde_json::json!({
            "ts": utc_now(),
            "cpu_pct": (cpu_pct * 10.0).round() / 10.0,
            "rss_mb": (rss_mb * 10.0).round() / 10.0,
            "commit_mb": ((cur.commit_bytes as f64 / (1024.0 * 1024.0)) * 10.0).round() / 10.0,
            "page_faults": cur.page_faults,
            "total_ram_mb": hw.total_ram_mb,
            "cpu_cores": hw.cpu_cores,
            "gpu": gpu_str,
            "tier": tier_str,
            "pid": pid,
        });
        write_line_bounded(
            &mut file_opt,
            &log_path,
            &backup_path,
            &mut bytes_written,
            max_bytes,
            &sample.to_string(),
        );
    };

    let (lock, cvar) = &*shutdown;
    let mut guard = match lock.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };
    while !*guard {
        let (next_guard, wait_res) =
            match cvar.wait_timeout_while(guard, SAMPLE_INTERVAL, |stopped| !*stopped) {
                Ok(pair) => pair,
                Err(poisoned) => poisoned.into_inner(),
            };
        guard = next_guard;
        if *guard {
            drop(guard);
            if !has_sampled {
                record_sample(&mut prev_metrics);
            }
            break;
        }
        if wait_res.timed_out() {
            drop(guard);
            record_sample(&mut prev_metrics);
            has_sampled = true;
            guard = match lock.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
        }
    }

    let stop_event = serde_json::json!({
        "event": "stop",
        "ts": utc_now(),
    });
    write_line_bounded(
        &mut file_opt,
        &log_path,
        &backup_path,
        &mut bytes_written,
        max_bytes,
        &stop_event.to_string(),
    );
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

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
        let constrained = AdaptiveConfig::from_tier_with_cores(ResourceTier::Constrained, 2);
        assert_eq!(constrained.tier, ResourceTier::Constrained);
        assert_eq!(constrained.rayon_threads, 1);
        assert_eq!(constrained.rayon_bg_threads, 1);
        assert_eq!(constrained.tokio_workers, 2);
        assert_eq!(constrained.sqlite_cache_kib, 8192);
        assert_eq!(constrained.page_size, 30);
        assert_eq!(constrained.cache_cap, 64);
        assert!(!constrained.enable_watcher);

        let standard = AdaptiveConfig::from_tier_with_cores(ResourceTier::Standard, 4);
        assert_eq!(standard.tier, ResourceTier::Standard);
        assert_eq!(standard.rayon_threads, 3);
        assert_eq!(standard.rayon_bg_threads, 1);
        assert_eq!(standard.tokio_workers, 2);
        assert_eq!(standard.sqlite_cache_kib, 16384);
        assert_eq!(standard.page_size, 60);
        assert_eq!(standard.cache_cap, 256);
        assert!(standard.enable_watcher);

        let high = AdaptiveConfig::from_tier_with_cores(ResourceTier::High, 12);
        assert_eq!(high.tier, ResourceTier::High);
        assert_eq!(high.rayon_threads, 11);
        assert_eq!(high.rayon_bg_threads, 4);
        assert_eq!(high.tokio_workers, 2);
        assert_eq!(high.sqlite_cache_kib, 32768);
        assert_eq!(high.page_size, 120);
        assert_eq!(high.cache_cap, 512);
        assert!(high.enable_watcher);

        // Ensure global detection and from_tier work cleanly
        let global_cfg = AdaptiveConfig::from_tier(ResourceTier::global());
        assert_eq!(global_cfg.tokio_workers, 2);
        assert!(global_cfg.rayon_threads >= 1);
        assert!(global_cfg.rayon_bg_threads >= 1);
    }

    #[test]
    fn system_profiler_disabled_by_default_and_rotation() {
        let dir = tempdir().expect("tempdir");
        let disabled_path = dir.path().join("tarkik-profile.jsonl");
        if !is_profiling_enabled() {
            let p = SystemProfiler::new(disabled_path.clone(), HardwareProfile::detect());
            p.stop();
            assert!(!disabled_path.exists());
        }

        let rotated_path = dir.path().join("tarkik-profile-rot.jsonl");
        let p =
            SystemProfiler::with_max_bytes(rotated_path.clone(), HardwareProfile::detect(), 128);
        p.stop();
        assert!(rotated_path.exists());
        let backup = dir.path().join("tarkik-profile-rot.jsonl.1");
        assert!(backup.exists(), "Expected rotated .1 profile backup");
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

    #[test]
    fn cgroup_v2_nested_walk_and_fractional_cpu_max() {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        let parent = root.join("user.slice");
        let child = parent.join("session-1.scope");
        fs::create_dir_all(&child).expect("mkdir");

        // Parent has 4 GiB memory.max and 200000/100000 (2 cores) cpu.max
        fs::write(parent.join("memory.max"), "4294967296\n").unwrap();
        fs::write(parent.join("cpu.max"), "200000 100000\n").unwrap();

        // Child has "max" memory.max (inherits parent 4 GiB) and fractional 50000/100000 -> 1 thread
        fs::write(child.join("memory.max"), "max\n").unwrap();
        fs::write(child.join("cpu.max"), "50000 100000\n").unwrap();

        let proc_cg = "0::/user.slice/session-1.scope\n";
        let rel = parse_cgroup_v2_rel_path(proc_cg).expect("v2 rel path");
        assert_eq!(rel, "/user.slice/session-1.scope");

        assert_eq!(resolve_cgroup_v2_memory_max(root, rel), Some(4_294_967_296));
        assert_eq!(resolve_cgroup_v2_cpu_max(root, rel), Some(1));

        // 150000 / 100000 -> div_ceil = 2
        assert_eq!(parse_cpu_max("150000 100000"), Some(2));
        assert_eq!(parse_cpu_max("max 100000"), None);
    }

    #[test]
    fn parse_statm_and_smaps_rollup_and_meminfo() {
        assert_eq!(
            parse_statm_rss_bytes("10000 2500 1000 500 0 1200 0", 4096),
            Some(2500 * 4096)
        );
        assert_eq!(
            parse_meminfo_total_bytes("MemTotal:       16384000 kB\nMemFree: 1000 kB\n"),
            Some(16_384_000 * 1024)
        );
        let rollup = parse_smaps_rollup(
            "Rss:               40960 kB\nPss:               30720 kB\nPrivate_Clean:      2048 kB\nPrivate_Dirty:     10240 kB\n",
        )
        .expect("smaps_rollup");
        assert_eq!(rollup.rss_bytes, 40960 * 1024);
        assert_eq!(rollup.pss_bytes, 30720 * 1024);
        assert_eq!(rollup.uss_bytes(), 12288 * 1024);
    }

    #[test]
    fn sample_process_metrics_and_smaps_rollup_live() {
        let m = sample_process_metrics();
        assert!(m.rss_bytes > 0);
        #[cfg(target_os = "linux")]
        {
            let rollup = read_smaps_rollup().expect("linux /proc/self/smaps_rollup");
            assert!(rollup.rss_bytes > 0);
            assert!(rollup.private_dirty_bytes > 0);
        }
    }

    #[test]
    fn peak_rss_bytes_live_nonzero() {
        let peak = peak_rss_bytes();
        assert!(
            peak > 0,
            "expected OS-native peak_rss_bytes > 0, got {peak}"
        );
        // Sanity check: peak RSS should be at least 64 KiB for a running Rust test binary
        assert!(
            peak >= 64 * 1024,
            "expected peak_rss_bytes >= 64 KiB, got {peak}"
        );
    }
}
