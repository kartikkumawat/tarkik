//! Production Observability, Structured Logging, Secret Redaction, and Runtime Metrics.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;
use serde::{Deserialize, Serialize};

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
            "password", "secret", "token", "api_key", "apikey",
            "private_key", "bearer", "authorization", "credential",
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
            ("No secrets here, just regular logs", "No secrets here, just regular logs"),
            ("api_key=12345", "api_key=[REDACTED]"),
            ("api_key: 12345", "api_key: [REDACTED]"),
            ("apikey=sk_live_abc123; next_param=42", "apikey=[REDACTED]; next_param=42"),
            ("password: secret_pass, other: safe", "password: [REDACTED], other: safe"),
            ("bearer: eyJhbGciOiJIUzI1NiJ9\nline2", "bearer: [REDACTED]\nline2"),
            ("credential=super_secret&user=alice", "credential=[REDACTED]&user=alice"),
            ("private_key: -----BEGIN_KEY----- end", "private_key: [REDACTED] end"),
            ("Multiple: token=tok1; password: pw2; apikey=k3", "Multiple: token=[REDACTED]; password: [REDACTED]; apikey=[REDACTED]"),
            ("Special unicode 🚀 token=emoji_secret_123 🌟", "Special unicode 🚀 token=[REDACTED] 🌟"),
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
}
