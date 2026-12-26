#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Impact
//!
//! Phase 10 Change Impact Analysis, Transitive Blast Radius Calculation,
//! and Test Case Linkage for the **Tarkik Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. **Source Code is Authoritative:** Traversal derives from verified AST declarations and call sites.
//! 2. **Analysis Must Be Revision-Aware:** Every impact evaluation links to current file revisions.
//! 3. **Analysis Must Be Incremental:** Evaluates specific modified symbols and dirty subtrees in sub-millisecond time.
//! 4. **Derived Data Must Be Rebuildable:** Blast radius caches are completely rebuildable from graph adjacency.
//! 5. **Unknown Information Remains Unknown:** Strict confidence tagging (`Confirmed`, `Inferred`, `Unresolved`) distinguishes static proof from heuristic callers.
//! 6. **Progressive Context Retrieval:** Hierarchically maps blast radius from local intra-file impacts to public breaking API changes.

/// Core Change Impact Analysis and Blast Radius calculation engine.
pub mod analyzer;
/// Error definitions for impact analysis.
pub mod error;
/// Pre-PR review compression, 2-hop P2P regression discovery, and escalation policy.
pub mod review_pack;
/// Self-contained review proof bundle superseding bare review packs for CI and humans.
pub mod review_proof;
/// Test linkage, detection heuristics, and CLI runner command formatting.
pub mod test_linkage;
/// Data models, severity levels, and report schemas.
pub mod types;

// Re-exports
pub use analyzer::ImpactAnalyzer;
pub use error::{ImpactError, ImpactResult};
pub use review_pack::{
    build_review_pack, collect_p2p_regression_tests, evaluate_escalation, ControlPlanePolicy,
    P2pRegressionTest, ReviewBucket, ReviewFileSummary, ReviewPack,
};
pub use review_proof::{ProofFinding, ReviewProofBundle, SpecCheckEvidence};
pub use test_linkage::{
    detect_cargo_package_name, detect_framework, format_batch_command, format_run_command,
    format_workspace_batch_command, format_workspace_run_command, is_test_symbol,
    normalize_lcov_source_path, parse_lcov_to_runtime_coverage, LcovImportSummary, SymbolLineSpan,
    MAX_TEST_BATCH_TARGETS,
};
pub use types::{
    AffectedTest, DownstreamFile, FileImpactReport, ImpactReport, ImpactSeverity, ImpactedCaller,
    RuntimeCoverageLink, SuggestedEditLocation, TestFramework, TestSliceConfidence,
};
