//! # Tarkik Storage
//!
//! Persistent storage, Write-Ahead Log (WAL) SQLite metadata indexing, Zstandard snapshots,
//! Content-Addressed Storage (CAS) for source code deduplication, and revision deltas
//! for Tarkik Engine.
//!
//! ## Core Architecture Principles Enforced:
//! - **Source Code is Authoritative**: Authoritative symbol records and source blobs are indexed with immutable BLAKE3 hashes.
//! - **Revision-Aware Analysis**: Full graph snapshots and incremental deltas are indexed by revision IDs.
//! - **Durable Checkpoints & Fast Deltas**: Dense Zstandard level 7 for snapshots, fast Zstandard level 3 for incremental deltas.
//! - **Deduplicated Content-Addressed Storage**: Source blobs are stored once and reference-counted across branches and commits.
//! - **Safe Multi-Threading**: `StorageEngine` utilizes `Arc<parking_lot::Mutex<Connection>>` conforming to PEP 703 free-threaded execution.

#![deny(unsafe_code)]
#![warn(missing_docs)]

pub mod blob_pack;
pub mod cas;
pub mod compression;
pub mod db;
pub mod delta;
pub mod error;
pub mod git_churn;
pub mod quota;
pub mod schema;
pub mod search_fst;
pub mod slab;
pub mod snapshot;
pub mod spec_gate;

pub use blob_pack::{
    append_relocatable_blobs, compute_blob_cache_key, current_unix_ns, normalize_rel_path_posix,
    BlobPackReader, MaterializedSymbol, RelocatableFileSummary, RelocatableSymbol, StatCache,
    StatFingerprint, EXTRACTOR_SCHEMA_VERSION, RACY_GIT_WINDOW_NS,
};
pub use cas::ContentAddressedStore;
pub use db::{
    nocase_upper_bound, CompilerEdgeInput, DeltaEdgeRow, DeltaSymbolRow, FtsSymbolHit,
    IncrementalDbDelta, PersistedFileMeta, PersistedSymbolRef, RuntimeCoverageRow, StorageEngine,
};
pub use delta::{DeltaEdge, GraphDelta};
pub use error::{StorageError, StorageResult};
pub use git_churn::{sync_git_history_incremental, CoChangeHit, GitChurnSyncReport};
pub use quota::{
    EvictionReport, StorageAccounting, StorageQuotaConfig, StorageQuotaManager,
    DEFAULT_SESSION_TTL_SECS,
};
pub use search_fst::{
    write_search_fst_segment, MmapSlice, SearchSegmentHeader, SearchSegmentReader, NS_TOKEN,
    NS_TRIGRAM,
};
pub use slab::{
    append_delta_frame, assign_stable_symbol_ids, lazy_gc_old_revisions, read_delta_frames,
    should_compact_delta, write_graph_slab, write_graph_slab_from_edges, AlignedBlock,
    CurrentManifest, GraphSlabHeader, GraphSlabReader, SlabDeltaFrame, SlabWriteLock,
    TempFileGuard,
};
pub use snapshot::{
    DerivedSnapshotCache, DerivedSnapshotHeader, MappedSnapshot, SnapshotEngine, SnapshotMetadata,
    DERIVED_SCHEMA_HASH,
};
pub use spec_gate::{
    compute_workspace_diff_hash, normalize_rel_path, SpecBoundaryViolation, SpecCheck,
    SpecCheckRun, SpecConfig, SpecViolationKind,
};
