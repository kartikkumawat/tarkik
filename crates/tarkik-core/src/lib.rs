#![forbid(unsafe_code)]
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
/// Directed graph relationship kinds.
pub mod relationship;
/// Source code position and span representations.
pub mod span;
/// Symbol classifications and visibility modifiers.
pub mod symbol;
/// Production observability, structured metrics, and health monitoring.
pub mod telemetry;
/// Persistent system profiler and hardware resource detection.
pub mod profiler;

// Re-exports for convenience
pub use confidence::Confidence;
pub use context::ContextLevel;
pub use error::CoreError;
pub use id::{FileId, RevisionId, SymbolId};
pub use interner::{StringId, StringInterner};
pub use profiler::{AdaptiveConfig, GpuKind, HardwareProfile, ResourceTier, SystemProfiler};
pub use relationship::RelationshipKind;
pub use span::{Position, Span};
pub use symbol::{SymbolKind, Visibility};
pub use telemetry::{EngineMetrics, HealthMonitor, HealthStatus, MetricsSnapshot, ObservabilityProfile, SecretRedactor};
