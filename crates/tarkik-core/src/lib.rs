#![deny(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Core
//!
//! Fundamental data types, unique identifiers, context levels, confidence markers,
//! and domain relationships for the **Tarkik Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. Source code is authoritative.
//! 2. Analysis must be revision-aware.
//! 3. Analysis must be incremental.
//! 4. Derived data must be rebuildable.
//! 5. Unknown information remains unknown.
//! 6. Context retrieval must be progressive across 5 tiers.

/// Confidence levels for extracted entities and relationships.
pub mod confidence;
/// The 5-level hierarchical context representation schema.
pub mod context;
/// Core domain error types.
pub mod error;
/// Unique identifiers (SymbolId, FileId, RevisionId).
pub mod id;
/// Concurrent, zero-allocation string interner for identifiers.
pub mod interner;
/// Persistent system profiler and hardware resource detection.
pub mod profiler;
/// Directed graph relationship kinds.
pub mod relationship;
/// Centralized Tokio multi-threaded runtime builder (feature `async-runtime`).
#[cfg(feature = "async-runtime")]
pub mod runtime;
/// Source code position and span representations.
pub mod span;
/// Symbol classifications and visibility modifiers.
pub mod symbol;
/// Production observability, structured metrics, and health monitoring.
pub mod telemetry;
/// Offline cryptographic manifest and artifact verification (feature `verify`).
#[cfg(feature = "verify")]
pub mod verify;

// Re-exports for convenience
pub use confidence::{Confidence, EdgeProvenance};
pub use context::ContextLevel;
pub use error::CoreError;
pub use id::{FileId, RevisionId, SymbolId};
pub use interner::{ColdStringTable, InternedStr, StringId, StringInterner};
pub use profiler::{AdaptiveConfig, GpuKind, HardwareProfile, ResourceTier, SystemProfiler};
pub use relationship::RelationshipKind;
#[cfg(feature = "async-runtime")]
pub use runtime::build_runtime;
pub use span::{Position, Span};
pub use symbol::{SymbolKind, Visibility};
pub use telemetry::{
    read_telemetry_frames, read_telemetry_header, write_telemetry_header, ArrayQueue,
    BoundedRingQueue, EngineMetrics, HealthMonitor, HealthStatus, MetricsSnapshot,
    ObservabilityProfile, SecretRedactor, TelemetryCounters, TelemetryFrame, TelemetryRecorder,
    TELEMETRY_ENDIAN_LE, TELEMETRY_MAGIC, TELEMETRY_PHASE_COLD_INDEX, TELEMETRY_PHASE_HTTP_SERVE,
    TELEMETRY_PHASE_WATCH_REFRESH, TELEMETRY_VERSION,
};
