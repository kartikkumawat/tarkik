#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # CodeGraph Core
//!
//! Fundamental data types, unique identifiers, context levels, confidence markers,
//! and domain relationships for the **CodeGraph Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. Source code is authoritative.
//! 2. Analysis must be revision-aware.
//! 3. Analysis must be incremental.
//! 4. Derived data must be rebuildable.
//! 5. Unknown information remains unknown.
//! 6. Context retrieval must be progressive across 5 tiers.

pub mod confidence;
pub mod context;
pub mod error;
pub mod id;
pub mod relationship;
pub mod span;
pub mod symbol;

// Re-exports for convenience
pub use confidence::Confidence;
pub use context::ContextLevel;
pub use error::CoreError;
pub use id::{FileId, RevisionId, SymbolId};
pub use relationship::RelationshipKind;
pub use span::{Position, Span};
pub use symbol::{SymbolKind, Visibility};
