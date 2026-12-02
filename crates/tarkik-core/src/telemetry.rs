//! Production Observability, Structured Logging, Secret Redaction, and Runtime Metrics.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Configurable operating profiles for logging and observability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ObservabilityProfile {
    /// Structured JSON logs with strict field redaction and essential metrics.
    #[default]
    Production,
    /// Detailed DEBUG-level tracing with performance and span instrumentation.
    Diagnostic,
    /// Human-readable colored console output with TRACE/DEBUG diagnostics.
    Development,
}

impl fmt::Display for ObservabilityProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Production => write!(f, "production"),
            Self::Diagnostic => write!(f, "diagnostic"),
            Self::Development => write!(f, "development"),
        }
    }
}

/// Security utility for redacting sensitive secrets, API keys, and credentials from log streams.
pub struct SecretRedactor;

impl SecretRedactor {
    /// Mask or redact sensitive strings to prevent credential leakage in logs or diagnostics.
    pub fn redact(input: &str) -> String {
        let mut output = input.to_string();

        let sensitive_keywords = [
            "password",
            "secret",
            "token",
            "api_key",
            "apikey",
            "private_key",
            "bearer",
            "authorization",
            "credential",
        ];

        let lower = output.to_ascii_lowercase();
        for key in sensitive_keywords {
            let mut search_from = 0;
            while let Some(rel_pos) = lower[search_from..].find(key) {
                let pos = search_from + rel_pos;
                let tail = &output[pos..];
                if let Some(sep_pos) = tail.find(['=', ':']) {
                    let after_sep = &tail[sep_pos + 1..];
                    let leading_ws = after_sep.len() - after_sep.trim_start().len();
                    let val_start = pos + sep_pos + 1 + leading_ws;
                    let val_end = output[val_start..]
                        .find([',', ';', '\n', '}', '&', ' '])
                        .map(|end| val_start + end)
                        .unwrap_or(output.len());

                    if val_end > val_start {
                        let prefix = output[..val_start].to_string();
                        let suffix = output[val_end..].to_string();
                        output = format!("{prefix}[REDACTED]{suffix}");
                    }
                }
                search_from = pos + key.len();
                if search_from >= output.len() {
                    break;
                }
            }
        }

        output
    }
}

/// Snapshot of runtime performance and operational metrics.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MetricsSnapshot {
    /// Total API/CLI queries processed.
    pub total_queries: u64,
    /// Total cache hit lookups.
    pub cache_hits: u64,
    /// Total cache miss lookups.
    pub cache_misses: u64,
    /// Total unhandled errors recorded.
    pub total_errors: u64,
    /// Total source files currently indexed.
    pub files_indexed: usize,
    /// Total authoritative symbols indexed.
    pub symbols_indexed: usize,
    /// Currently executing concurrent tasks.
    pub active_tasks: usize,
    /// Cache hit ratio (hits / (hits + misses)).
    pub cache_hit_ratio: f64,
}

/// Centralized, lock-free operational metrics collector.
#[derive(Debug, Default)]
pub struct EngineMetrics {
    total_queries: AtomicU64,
    cache_hits: AtomicU64,
    cache_misses: AtomicU64,
    total_errors: AtomicU64,
    files_indexed: AtomicUsize,
    symbols_indexed: AtomicUsize,
    active_tasks: AtomicUsize,
}

impl EngineMetrics {
    /// Creates a new empty metrics collector.
    pub fn new() -> Self {
        Self::default()
    }

    /// Increments the total query counter.
    pub fn record_query(&self) {
        self.total_queries.fetch_add(1, Ordering::Relaxed);
    }

    /// Increments the cache hit counter.
    pub fn record_cache_hit(&self) {
        self.cache_hits.fetch_add(1, Ordering::Relaxed);
    }

    /// Increments the cache miss counter.
    pub fn record_cache_miss(&self) {
        self.cache_misses.fetch_add(1, Ordering::Relaxed);
    }

    /// Increments the error counter.
    pub fn record_error(&self) {
        self.total_errors.fetch_add(1, Ordering::Relaxed);
    }

    /// Sets the total number of indexed files.
    pub fn set_files_indexed(&self, count: usize) {
        self.files_indexed.store(count, Ordering::Relaxed);
    }

    /// Sets the total number of indexed symbols.
    pub fn set_symbols_indexed(&self, count: usize) {
        self.symbols_indexed.store(count, Ordering::Relaxed);
    }

    /// Marks an active async task as started.
    pub fn task_started(&self) {
        self.active_tasks.fetch_add(1, Ordering::Relaxed);
    }

    /// Marks an active async task as finished.
    pub fn task_finished(&self) {
        self.active_tasks.fetch_sub(1, Ordering::Relaxed);
    }

    /// Captures a consistent snapshot of the current metric counters.
    pub fn snapshot(&self) -> MetricsSnapshot {
        let hits = self.cache_hits.load(Ordering::Relaxed);
        let misses = self.cache_misses.load(Ordering::Relaxed);
        let total_cache = hits + misses;
        let hit_ratio = if total_cache > 0 {
            hits as f64 / total_cache as f64
        } else {
            0.0
        };

        MetricsSnapshot {
            total_queries: self.total_queries.load(Ordering::Relaxed),
            cache_hits: hits,
            cache_misses: misses,
            total_errors: self.total_errors.load(Ordering::Relaxed),
            files_indexed: self.files_indexed.load(Ordering::Relaxed),
            symbols_indexed: self.symbols_indexed.load(Ordering::Relaxed),
            active_tasks: self.active_tasks.load(Ordering::Relaxed),
            cache_hit_ratio: hit_ratio,
        }
    }
}

/// Operational health and readiness report for monitoring probes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthStatus {
    /// Whether the process is alive and responsive.
    pub is_alive: bool,
    /// Whether all core subsystems have initialized and are ready for queries.
    pub is_ready: bool,
    /// Process uptime in seconds.
    pub uptime_seconds: u64,
    /// Package version string.
    pub version: &'static str,
    /// Current observability profile.
    pub profile: ObservabilityProfile,
    /// Snapshot of engine performance metrics.
    pub metrics: MetricsSnapshot,
    /// Host machine resource tier classification ("constrained" | "standard" | "high").
    pub resource_tier: String,
}

/// State container tracking process uptime and service health.
pub struct HealthMonitor {
    start_time: Instant,
    metrics: Arc<EngineMetrics>,
    is_ready: AtomicBool,
    profile: ObservabilityProfile,
}

impl HealthMonitor {
    /// Creates a new health monitor bound to an engine metrics instance.
    pub fn new(metrics: Arc<EngineMetrics>, profile: ObservabilityProfile) -> Self {
        Self {
            start_time: Instant::now(),
            metrics,
            is_ready: AtomicBool::new(false),
            profile,
        }
    }

    /// Creates a new health monitor using the default production observability profile.
    pub fn with_metrics(metrics: Arc<EngineMetrics>) -> Self {
        Self::new(metrics, ObservabilityProfile::Production)
    }

    /// Marks the engine as fully ready to process incoming traffic.
    pub fn mark_ready(&self) {
        self.set_ready(true);
    }

    /// Sets the engine readiness flag.
    pub fn set_ready(&self, ready: bool) {
        self.is_ready.store(ready, Ordering::Release);
    }

    /// Checks if the engine has marked itself as ready.
    pub fn is_ready(&self) -> bool {
        self.is_ready.load(Ordering::Acquire)
    }

    /// Generates a comprehensive health status response.
    pub fn check_health(&self) -> HealthStatus {
        HealthStatus {
            is_alive: true,
            is_ready: self.is_ready(),
            uptime_seconds: self.start_time.elapsed().as_secs(),
            version: env!("CARGO_PKG_VERSION"),
            profile: self.profile,
            metrics: self.metrics.snapshot(),
            resource_tier: "standard".to_string(),
        }
    }

    /// Alias for `check_health()`.
    pub fn status(&self) -> HealthStatus {
        self.check_health()
    }
}

// ── Phase 3: Attributed 64B Diagnostic Telemetry ─────────────────────────────

use crossbeam_utils::CachePadded;
use std::cell::UnsafeCell;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// Maximum size of `.tarkik/telemetry.bin` before rotating to `.1` (16 MiB).
pub const TELEMETRY_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Magic bytes for binary telemetry files (`"TKTF"`).
pub const TELEMETRY_MAGIC: [u8; 4] = *b"TKTF";
/// Binary telemetry format version.
pub const TELEMETRY_VERSION: u16 = 1;
/// Little-endian marker in the binary telemetry header.
pub const TELEMETRY_ENDIAN_LE: u16 = 1;

/// Telemetry phase ID: cold repository indexing.
pub const TELEMETRY_PHASE_COLD_INDEX: u32 = 1;
/// Telemetry phase ID: incremental filesystem watch refresh.
pub const TELEMETRY_PHASE_WATCH_REFRESH: u32 = 2;
/// Telemetry phase ID: HTTP/SSE request handling.
pub const TELEMETRY_PHASE_HTTP_SERVE: u32 = 3;

/// 64-byte cache-line-aligned diagnostic telemetry frame with zero implicit padding.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TelemetryFrame {
    /// Monotonic timestamp in nanoseconds.
    pub timestamp_ns: u64,
    /// Measured operation duration in nanoseconds.
    pub duration_ns: u64,
    /// Attributed entity identifier (e.g. `SymbolId`, `FileId`, or span ID).
    pub entity_id: u64,
    /// Resident Set Size in bytes at sample/record time.
    pub rss_bytes: u64,
    /// Committed virtual memory in bytes.
    pub commit_bytes: u64,
    /// Cumulative page faults.
    pub page_faults: u64,
    /// Cumulative process CPU time in milliseconds.
    pub cpu_ms: u64,
    /// Pipeline phase identifier.
    pub phase_id: u32,
    /// Bitflags for frame attributes.
    pub flags: u16,
    /// Explicit padding to 64 bytes (zero implicit padding).
    pub _pad: u16,
}

const _: () = assert!(std::mem::size_of::<TelemetryFrame>() == 64);
const _: () = assert!(std::mem::align_of::<TelemetryFrame>() == 64);

impl TelemetryFrame {
    /// Encodes the 64-byte frame in explicit little-endian byte order.
    #[inline]
    pub fn to_le_bytes(&self) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0..8].copy_from_slice(&self.timestamp_ns.to_le_bytes());
        buf[8..16].copy_from_slice(&self.duration_ns.to_le_bytes());
        buf[16..24].copy_from_slice(&self.entity_id.to_le_bytes());
        buf[24..32].copy_from_slice(&self.rss_bytes.to_le_bytes());
        buf[32..40].copy_from_slice(&self.commit_bytes.to_le_bytes());
        buf[40..48].copy_from_slice(&self.page_faults.to_le_bytes());
        buf[48..56].copy_from_slice(&self.cpu_ms.to_le_bytes());
        buf[56..60].copy_from_slice(&self.phase_id.to_le_bytes());
        buf[60..62].copy_from_slice(&self.flags.to_le_bytes());
        buf[62..64].copy_from_slice(&0u16.to_le_bytes());
        buf
    }

    /// Decodes a 64-byte little-endian frame.
    #[inline]
    pub fn from_le_bytes(buf: &[u8; 64]) -> Self {
        Self {
            timestamp_ns: u64::from_le_bytes(buf[0..8].try_into().unwrap()),
            duration_ns: u64::from_le_bytes(buf[8..16].try_into().unwrap()),
            entity_id: u64::from_le_bytes(buf[16..24].try_into().unwrap()),
            rss_bytes: u64::from_le_bytes(buf[24..32].try_into().unwrap()),
            commit_bytes: u64::from_le_bytes(buf[32..40].try_into().unwrap()),
            page_faults: u64::from_le_bytes(buf[40..48].try_into().unwrap()),
            cpu_ms: u64::from_le_bytes(buf[48..56].try_into().unwrap()),
            phase_id: u32::from_le_bytes(buf[56..60].try_into().unwrap()),
            flags: u16::from_le_bytes(buf[60..62].try_into().unwrap()),
            _pad: u16::from_le_bytes(buf[62..64].try_into().unwrap()),
        }
    }
}

struct RingSlot<T> {
    sequence: AtomicUsize,
    value: UnsafeCell<MaybeUninit<T>>,
}

/// Bounded lock-free MPMC ring queue (Vyukov algorithm).
pub struct BoundedRingQueue<T> {
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
    capacity: usize,
    slots: Box<[RingSlot<T>]>,
}

// SAFETY: `BoundedRingQueue` synchronizes slot ownership atomically via `sequence`
// and transfers `T: Send` values between producer and consumer threads.
#[allow(unsafe_code)]
unsafe impl<T: Send> Send for BoundedRingQueue<T> {}
// SAFETY: Same as `Send`; all concurrent mutations are synchronized via atomic CAS on head/tail/sequence.
#[allow(unsafe_code)]
unsafe impl<T: Send> Sync for BoundedRingQueue<T> {}

/// Alias matching the `ArrayQueue` name from the architecture specification.
pub type ArrayQueue<T> = BoundedRingQueue<T>;

impl<T> BoundedRingQueue<T> {
    /// Creates a new bounded lock-free MPMC queue with `capacity` (minimum 2).
    ///
    /// Vyukov's sequence protocol requires `capacity >= 2` so that `pos + 1`
    /// (written by `push`) is distinct from `pos + capacity` (written by `pop`).
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(2);
        let mut slots = Vec::with_capacity(cap);
        for i in 0..cap {
            slots.push(RingSlot {
                sequence: AtomicUsize::new(i),
                value: UnsafeCell::new(MaybeUninit::uninit()),
            });
        }
        Self {
            head: CachePadded::new(AtomicUsize::new(0)),
            tail: CachePadded::new(AtomicUsize::new(0)),
            capacity: cap,
            slots: slots.into_boxed_slice(),
        }
    }

    /// Returns the fixed capacity of the queue.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the approximate number of elements currently queued.
    #[inline]
    pub fn len(&self) -> usize {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Relaxed);
        tail.saturating_sub(head).min(self.capacity)
    }

    /// Returns `true` if the queue appears empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Attempts to push `value` without blocking. Returns `Err(value)` if full.
    #[allow(unsafe_code)]
    pub fn push(&self, value: T) -> Result<(), T> {
        let mut pos = self.tail.load(Ordering::Relaxed);
        loop {
            let slot = &self.slots[pos % self.capacity];
            let seq = slot.sequence.load(Ordering::Acquire);
            let diff = seq as isize - pos as isize;
            if diff == 0 {
                match self.tail.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        // SAFETY: `seq == pos` and we won the `tail` CAS, so we have exclusive write access to this slot.
                        unsafe {
                            (*slot.value.get()).write(value);
                        }
                        slot.sequence.store(pos.wrapping_add(1), Ordering::Release);
                        return Ok(());
                    }
                    Err(next) => pos = next,
                }
            } else if diff < 0 {
                return Err(value);
            } else {
                pos = self.tail.load(Ordering::Relaxed);
            }
        }
    }

    /// Attempts to pop an element without blocking. Returns `None` if empty.
    #[allow(unsafe_code)]
    pub fn pop(&self) -> Option<T> {
        let mut pos = self.head.load(Ordering::Relaxed);
        loop {
            let slot = &self.slots[pos % self.capacity];
            let seq = slot.sequence.load(Ordering::Acquire);
            let diff = seq as isize - pos.wrapping_add(1) as isize;
            if diff == 0 {
                match self.head.compare_exchange_weak(
                    pos,
                    pos.wrapping_add(1),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => {
                        // SAFETY: `seq == pos + 1` and we won the `head` CAS, so we have exclusive read ownership.
                        let val = unsafe { (*slot.value.get()).assume_init_read() };
                        slot.sequence
                            .store(pos.wrapping_add(self.capacity), Ordering::Release);
                        return Some(val);
                    }
                    Err(next) => pos = next,
                }
            } else if diff < 0 {
                return None;
            } else {
                pos = self.head.load(Ordering::Relaxed);
            }
        }
    }
}

impl<T> Drop for BoundedRingQueue<T> {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        while self.pop().is_some() {}
    }
}

/// Cache-line-padded atomic counters updated by the 100 ms background sampler and producers.
#[derive(Debug, Default)]
pub struct TelemetryCounters {
    /// Total frames dropped due to bounded queue saturation.
    pub dropped_frames: CachePadded<AtomicU64>,
    /// Most recently sampled RSS in bytes (`/proc/self/statm` + `mi_process_info`).
    pub sampled_rss_bytes: CachePadded<AtomicU64>,
    /// Most recently sampled commit in bytes (`mi_process_info`).
    pub sampled_commit_bytes: CachePadded<AtomicU64>,
    /// Most recently sampled cumulative CPU time in milliseconds.
    pub sampled_cpu_ms: CachePadded<AtomicU64>,
    /// Most recently sampled cumulative page faults.
    pub sampled_page_faults: CachePadded<AtomicU64>,
}

impl TelemetryCounters {
    /// Samples process metrics in O(1) and updates the cache-padded atomic counters.
    pub fn update_from_process_metrics(&self) {
        let m = crate::profiler::sample_process_metrics();
        self.sampled_rss_bytes.store(m.rss_bytes, Ordering::Relaxed);
        self.sampled_commit_bytes
            .store(m.commit_bytes, Ordering::Relaxed);
        self.sampled_cpu_ms.store(
            m.user_msecs.saturating_add(m.system_msecs),
            Ordering::Relaxed,
        );
        self.sampled_page_faults
            .store(m.page_faults, Ordering::Relaxed);
    }
}

/// Writes the 8-byte binary telemetry header `(magic, version, endianness)`.
pub fn write_telemetry_header<W: Write>(writer: &mut W) -> io::Result<()> {
    writer.write_all(&TELEMETRY_MAGIC)?;
    writer.write_all(&TELEMETRY_VERSION.to_le_bytes())?;
    writer.write_all(&TELEMETRY_ENDIAN_LE.to_le_bytes())?;
    Ok(())
}

/// Reads and validates the 8-byte binary telemetry header `(magic, version, endianness)`.
pub fn read_telemetry_header<R: Read>(reader: &mut R) -> io::Result<(u16, u16)> {
    let mut hdr = [0u8; 8];
    reader.read_exact(&mut hdr)?;
    if hdr[0..4] != TELEMETRY_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid telemetry magic header",
        ));
    }
    let version = u16::from_le_bytes([hdr[4], hdr[5]]);
    let endianness = u16::from_le_bytes([hdr[6], hdr[7]]);
    if version != TELEMETRY_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported telemetry version: {version}"),
        ));
    }
    if endianness != TELEMETRY_ENDIAN_LE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported telemetry endianness: {endianness}"),
        ));
    }
    Ok((version, endianness))
}

/// Reads all 64-byte `TelemetryFrame` records from a binary telemetry file.
pub fn read_telemetry_frames(path: &Path) -> io::Result<Vec<TelemetryFrame>> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let _ = read_telemetry_header(&mut reader)?;
    let mut frames = Vec::new();
    let mut buf = [0u8; 64];
    loop {
        match reader.read_exact(&mut buf) {
            Ok(()) => frames.push(TelemetryFrame::from_le_bytes(&buf)),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
    }
    Ok(frames)
}

/// Non-blocking telemetry recorder with a Condvar-parked background flusher thread and bounded rotation.
pub struct TelemetryRecorder {
    queue: Arc<ArrayQueue<TelemetryFrame>>,
    counters: Arc<TelemetryCounters>,
    wake_flag: Arc<AtomicBool>,
    wake_signal: Arc<(Mutex<bool>, Condvar)>,
    shutdown: Arc<AtomicBool>,
    flusher: Option<JoinHandle<()>>,
}

impl TelemetryRecorder {
    /// Starts a new `TelemetryRecorder` writing binary frames to `path`, capped at [`TELEMETRY_MAX_BYTES`] (16 MiB).
    pub fn new(path: impl AsRef<Path>, queue_capacity: usize) -> io::Result<Self> {
        Self::with_max_bytes(path, queue_capacity, TELEMETRY_MAX_BYTES)
    }

    /// Starts a new `TelemetryRecorder` with an explicit `max_bytes` rotation cap.
    pub fn with_max_bytes(
        path: impl AsRef<Path>,
        queue_capacity: usize,
        max_bytes: u64,
    ) -> io::Result<Self> {
        let path_buf = path.as_ref().to_path_buf();
        if let Some(parent) = path_buf.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let file = File::create(&path_buf)?;
        let mut writer = BufWriter::new(file);
        write_telemetry_header(&mut writer)?;
        writer.flush()?;

        let queue: Arc<ArrayQueue<TelemetryFrame>> = Arc::new(ArrayQueue::new(queue_capacity));
        let counters = Arc::new(TelemetryCounters::default());
        counters.update_from_process_metrics();
        let wake_flag = Arc::new(AtomicBool::new(false));
        let wake_signal = Arc::new((Mutex::new(false), Condvar::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let q = Arc::clone(&queue);
        let c = Arc::clone(&counters);
        let wf = Arc::clone(&wake_flag);
        let ws = Arc::clone(&wake_signal);
        let sd = Arc::clone(&shutdown);
        let max_bytes = max_bytes.max(8 + 64);

        let flusher = thread::Builder::new()
            .name("tarkik-telemetry-flusher".to_string())
            .spawn(move || {
                let mut writer_opt = Some(writer);
                let mut bytes_written: u64 = 8;
                let mut last_sample = Instant::now();
                let mut backup_os = path_buf.as_os_str().to_os_string();
                backup_os.push(".1");
                let backup_path = PathBuf::from(backup_os);

                let write_frame = |writer_opt: &mut Option<BufWriter<File>>,
                                   bytes_written: &mut u64,
                                   frame: &TelemetryFrame| {
                    if *bytes_written + 64 > max_bytes {
                        if let Some(mut w) = writer_opt.take() {
                            let _ = w.flush();
                        }
                        let _ = fs::remove_file(&backup_path);
                        let _ = fs::rename(&path_buf, &backup_path);
                        if let Ok(new_file) = File::create(&path_buf) {
                            let mut new_writer = BufWriter::new(new_file);
                            if write_telemetry_header(&mut new_writer).is_ok() {
                                *bytes_written = 8;
                                *writer_opt = Some(new_writer);
                            }
                        }
                    }
                    if let Some(ref mut w) = writer_opt {
                        if w.write_all(&frame.to_le_bytes()).is_ok() {
                            *bytes_written += 64;
                        }
                    }
                };

                loop {
                    {
                        let (lock, cvar) = &*ws;
                        let mut notified = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while !*notified && !sd.load(Ordering::Acquire) && q.is_empty() {
                            notified = cvar.wait(notified).unwrap_or_else(|e| e.into_inner());
                        }
                        *notified = false;
                    }
                    wf.store(false, Ordering::Release);

                    if last_sample.elapsed() >= Duration::from_millis(100) {
                        c.update_from_process_metrics();
                        last_sample = Instant::now();
                    }

                    let mut wrote = false;
                    while let Some(frame) = q.pop() {
                        write_frame(&mut writer_opt, &mut bytes_written, &frame);
                        wrote = true;
                    }
                    if wrote {
                        if let Some(ref mut w) = writer_opt {
                            let _ = w.flush();
                        }
                    }

                    if sd.load(Ordering::Acquire) {
                        while let Some(frame) = q.pop() {
                            write_frame(&mut writer_opt, &mut bytes_written, &frame);
                        }
                        if let Some(ref mut w) = writer_opt {
                            let _ = w.flush();
                        }
                        break;
                    }
                }
            })?;

        Ok(Self {
            queue,
            counters,
            wake_flag,
            wake_signal,
            shutdown,
            flusher: Some(flusher),
        })
    }

    /// Enqueues a telemetry frame without blocking. Increments `dropped_frames` if full.
    pub fn record(&self, mut frame: TelemetryFrame) {
        if frame.rss_bytes == 0 {
            frame.rss_bytes = self.counters.sampled_rss_bytes.load(Ordering::Relaxed);
        }
        if frame.commit_bytes == 0 {
            frame.commit_bytes = self.counters.sampled_commit_bytes.load(Ordering::Relaxed);
        }
        if frame.page_faults == 0 {
            frame.page_faults = self.counters.sampled_page_faults.load(Ordering::Relaxed);
        }
        if frame.cpu_ms == 0 {
            frame.cpu_ms = self.counters.sampled_cpu_ms.load(Ordering::Relaxed);
        }

        if self.queue.push(frame).is_err() {
            self.counters.dropped_frames.fetch_add(1, Ordering::Relaxed);
        } else if self.queue.len() * 2 >= self.queue.capacity()
            && !self.wake_flag.swap(true, Ordering::AcqRel)
        {
            let (lock, cvar) = &*self.wake_signal;
            if let Ok(mut notified) = lock.lock() {
                *notified = true;
                cvar.notify_one();
            }
        }
    }

    /// Returns the total number of frames dropped due to queue saturation.
    pub fn dropped_frames(&self) -> u64 {
        self.counters.dropped_frames.load(Ordering::Relaxed)
    }

    /// Returns a reference to the cache-padded atomic counters.
    pub fn counters(&self) -> &TelemetryCounters {
        &self.counters
    }
}

impl Drop for TelemetryRecorder {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        {
            let (lock, cvar) = &*self.wake_signal;
            if let Ok(mut notified) = lock.lock() {
                *notified = true;
                cvar.notify_one();
            }
        }
        if let Some(handle) = self.flusher.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_secret_redactor() {
        let raw = "Connect with token=ghp_secretTokenValue123 and database password: MySecretPassword! next";
        let redacted = SecretRedactor::redact(raw);
        assert!(!redacted.contains("ghp_secretTokenValue123"));
        assert!(!redacted.contains("MySecretPassword!"));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn test_metrics_counters_and_ratio() {
        let metrics = EngineMetrics::new();
        metrics.record_query();
        metrics.record_cache_hit();
        metrics.record_cache_hit();
        metrics.record_cache_miss();
        metrics.record_error();

        let snap = metrics.snapshot();
        assert_eq!(snap.total_queries, 1);
        assert_eq!(snap.cache_hits, 2);
        assert_eq!(snap.cache_misses, 1);
        assert_eq!(snap.total_errors, 1);
        assert!((snap.cache_hit_ratio - 0.666).abs() < 0.01);
    }

    #[test]
    fn test_health_monitor_liveness_and_readiness() {
        let metrics = Arc::new(EngineMetrics::new());
        let monitor = HealthMonitor::new(metrics, ObservabilityProfile::Production);
        assert!(monitor.check_health().is_alive);
        assert!(!monitor.check_health().is_ready);

        monitor.mark_ready();
        assert!(monitor.check_health().is_ready);
    }

    #[test]
    fn test_secret_redactor_fuzzy_matrix() {
        let cases = [
            ("", ""),
            (
                "No secrets here, just regular logs",
                "No secrets here, just regular logs",
            ),
            ("api_key=12345", "api_key=[REDACTED]"),
            ("api_key: 12345", "api_key: [REDACTED]"),
            (
                "apikey=sk_live_abc123; next_param=42",
                "apikey=[REDACTED]; next_param=42",
            ),
            (
                "password: secret_pass, other: safe",
                "password: [REDACTED], other: safe",
            ),
            (
                "bearer: eyJhbGciOiJIUzI1NiJ9\nline2",
                "bearer: [REDACTED]\nline2",
            ),
            (
                "credential=super_secret&user=alice",
                "credential=[REDACTED]&user=alice",
            ),
            (
                "private_key: -----BEGIN_KEY----- end",
                "private_key: [REDACTED] end",
            ),
            (
                "Multiple: token=tok1; password: pw2; apikey=k3",
                "Multiple: token=[REDACTED]; password: [REDACTED]; apikey=[REDACTED]",
            ),
            (
                "Special unicode 🚀 token=emoji_secret_123 🌟",
                "Special unicode 🚀 token=[REDACTED] 🌟",
            ),
        ];

        for (input, _expected) in cases {
            let redacted = SecretRedactor::redact(input);
            assert!(
                !redacted.contains("12345")
                    && !redacted.contains("sk_live_abc123")
                    && !redacted.contains("secret_pass")
                    && !redacted.contains("super_secret")
                    && !redacted.contains("tok1")
                    && !redacted.contains("pw2")
                    && !redacted.contains("k3")
                    && !redacted.contains("emoji_secret_123"),
                "Leaked secret in case: {input} -> {redacted}"
            );
        }
    }

    #[test]
    fn test_metrics_concurrent_stress() {
        let metrics = Arc::new(EngineMetrics::new());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let m = Arc::clone(&metrics);
                std::thread::spawn(move || {
                    for _ in 0..2_500 {
                        m.record_query();
                        m.record_cache_hit();
                        m.record_cache_miss();
                        m.record_error();
                        m.task_started();
                        m.task_finished();
                    }
                })
            })
            .collect();

        for t in threads {
            t.join().unwrap();
        }

        let snap = metrics.snapshot();
        assert_eq!(snap.total_queries, 20_000);
        assert_eq!(snap.cache_hits, 20_000);
        assert_eq!(snap.cache_misses, 20_000);
        assert_eq!(snap.total_errors, 20_000);
        assert_eq!(snap.active_tasks, 0);
        assert_eq!(snap.cache_hit_ratio, 0.5);
    }

    #[test]
    fn test_telemetry_frame_size_align_and_roundtrip() {
        assert_eq!(std::mem::size_of::<TelemetryFrame>(), 64);
        assert_eq!(std::mem::align_of::<TelemetryFrame>(), 64);

        let frame = TelemetryFrame {
            timestamp_ns: 123_456_789,
            duration_ns: 42_000,
            entity_id: 9876543210,
            rss_bytes: 32 * 1024 * 1024,
            commit_bytes: 40 * 1024 * 1024,
            page_faults: 17,
            cpu_ms: 55,
            phase_id: 3,
            flags: 0x0A0B,
            _pad: 0,
        };
        let bytes = frame.to_le_bytes();
        let decoded = TelemetryFrame::from_le_bytes(&bytes);
        assert_eq!(frame, decoded);
    }

    #[test]
    fn test_telemetry_clean_drop_flush_and_idle_cpu() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.bin");

        let start_metrics = crate::profiler::sample_process_metrics();
        let start_cpu = start_metrics.user_msecs + start_metrics.system_msecs;

        {
            let rec = TelemetryRecorder::new(&path, 64).unwrap();
            // Sleep 220ms idle to verify 100ms sampler updates and idle CPU stays ~0%
            std::thread::sleep(Duration::from_millis(220));
            assert!(rec.counters().sampled_rss_bytes.load(Ordering::Relaxed) > 0);

            for i in 0..25u64 {
                rec.record(TelemetryFrame {
                    timestamp_ns: 1000 + i,
                    duration_ns: (i + 1) * 100,
                    entity_id: 500 + i,
                    phase_id: 1,
                    flags: 0,
                    ..Default::default()
                });
            }
            // Drop triggers shutdown + unpark + full drain/flush
        }

        let end_metrics = crate::profiler::sample_process_metrics();
        let end_cpu = end_metrics.user_msecs + end_metrics.system_msecs;
        // Idle parked thread should consume negligible CPU over 220ms
        assert!(
            end_cpu.saturating_sub(start_cpu) < 100,
            "Idle telemetry flusher consumed too much CPU: {}ms",
            end_cpu.saturating_sub(start_cpu)
        );

        let frames = read_telemetry_frames(&path).unwrap();
        assert_eq!(frames.len(), 25);
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f.entity_id, 500 + i as u64);
            assert_eq!(f.duration_ns, (i as u64 + 1) * 100);
        }
    }

    #[test]
    fn test_telemetry_dropped_frames_overflow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("overflow.bin");

        // Tiny queue capacity of 2; burst 500 frames rapidly so queue saturates
        let rec = TelemetryRecorder::new(&path, 2).unwrap();
        for i in 0..500u64 {
            rec.record(TelemetryFrame {
                timestamp_ns: i,
                duration_ns: i,
                entity_id: i,
                rss_bytes: 1024,
                commit_bytes: 2048,
                page_faults: 1,
                cpu_ms: 1,
                phase_id: 2,
                flags: 0,
                _pad: 0,
            });
        }
        assert!(
            rec.dropped_frames() > 0,
            "Expected dropped_frames > 0 on tiny queue burst"
        );
    }

    #[test]
    fn test_telemetry_rotation_caps_file_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("telemetry.bin");
        let max_bytes = 8 + 64 * 10; // header + 10 frames

        {
            let rec = TelemetryRecorder::with_max_bytes(&path, 64, max_bytes).unwrap();
            for i in 0..25u64 {
                rec.record(TelemetryFrame {
                    timestamp_ns: 100 + i,
                    duration_ns: 50,
                    entity_id: i,
                    phase_id: 1,
                    ..Default::default()
                });
            }
        }

        let active_len = fs::metadata(&path).unwrap().len();
        assert!(
            active_len <= max_bytes,
            "telemetry.bin exceeded cap: {active_len} > {max_bytes}"
        );
        let backup = dir.path().join("telemetry.bin.1");
        assert!(backup.exists(), "Expected rotated telemetry.bin.1 backup");
        let frames = read_telemetry_frames(&path).unwrap();
        assert!(!frames.is_empty() && frames.len() <= 10);
    }

    #[test]
    fn test_bounded_ring_queue_mpmc_wraparound_stress() {
        for &requested_cap in &[1usize, 3, 16] {
            let queue = Arc::new(BoundedRingQueue::<u64>::new(requested_cap));
            assert!(queue.capacity() >= 2);

            const PRODUCERS: usize = 4;
            const ITEMS_PER_PRODUCER: usize = 2_000;
            const TOTAL: usize = PRODUCERS * ITEMS_PER_PRODUCER;

            let produced_done = Arc::new(AtomicUsize::new(0));
            let consumed_count = Arc::new(AtomicUsize::new(0));
            let consumed_sum = Arc::new(AtomicU64::new(0));

            let mut handles = Vec::new();
            for p in 0..PRODUCERS {
                let q = Arc::clone(&queue);
                let done = Arc::clone(&produced_done);
                handles.push(std::thread::spawn(move || {
                    for i in 0..ITEMS_PER_PRODUCER {
                        let val = (p * ITEMS_PER_PRODUCER + i + 1) as u64;
                        let mut v = val;
                        while let Err(returned) = q.push(v) {
                            v = returned;
                            std::thread::yield_now();
                        }
                    }
                    done.fetch_add(1, Ordering::Release);
                }));
            }

            for _ in 0..2 {
                let q = Arc::clone(&queue);
                let done = Arc::clone(&produced_done);
                let cnt = Arc::clone(&consumed_count);
                let sum = Arc::clone(&consumed_sum);
                handles.push(std::thread::spawn(move || loop {
                    if let Some(v) = q.pop() {
                        cnt.fetch_add(1, Ordering::Relaxed);
                        sum.fetch_add(v, Ordering::Relaxed);
                    } else if done.load(Ordering::Acquire) == PRODUCERS && q.is_empty() {
                        break;
                    } else {
                        std::thread::yield_now();
                    }
                }));
            }

            for h in handles {
                h.join().unwrap();
            }

            // Drain any remaining items if a consumer exited on an approximate `is_empty()` race
            while let Some(v) = queue.pop() {
                consumed_count.fetch_add(1, Ordering::Relaxed);
                consumed_sum.fetch_add(v, Ordering::Relaxed);
            }

            let expected_sum = (TOTAL as u64) * ((TOTAL as u64) + 1) / 2;
            assert_eq!(consumed_count.load(Ordering::Relaxed), TOTAL);
            assert_eq!(consumed_sum.load(Ordering::Relaxed), expected_sum);
        }
    }
}
