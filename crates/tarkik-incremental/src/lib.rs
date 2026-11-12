//! # Tarkik Incremental
//!
//! Phase 7 Incremental Computation, Invalidation Runtime, Tree-sitter incremental re-parsing,
//! Salsa early-cutoff change classification, and live editor synchronization for the **Tarkik Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. Source code is authoritative.
//! 2. Analysis is revision-aware.
//! 3. **Analysis is incremental** (edits update only affected components).
//! 4. Derived data is rebuildable.
//! 5. Unknown information remains unknown.
//! 6. Progressive context retrieval across 5 tiers.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod delta;
pub mod edit;
pub mod runtime;
pub mod status;
pub mod watcher;

pub use delta::{
    diff_symbols, diff_symbols_with_ranges, FileDelta, SymbolChangeKind, SymbolDeltaRecord,
};
pub use edit::{parse_incremental, DocumentEdit};
pub use runtime::{CachedFile, IncrementalRuntime};
pub use status::AnalysisFreshness;
pub use watcher::RepoWatcher;
