#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Static Analyzer
//!
//! Static Code Analysis, Memory Optimization, and Compiler Diagnostics Subsystem for **Tarkik Engine**.
//! Implements the 12 core static analysis and compiler optimization preferences:
//! 1. **Memory Allocation:** Detects repeated buffer allocations in loops.
//! 2. **Excessive Cloning:** Recommends borrowing `&T` or `Cow<'a, T>`.
//! 3. **Heap Allocation:** Recommends stack arrays or `SmallVec`.
//! 4. **Slow Loops:** Recommends iterators to avoid bounds checking and enable autovectorization.
//! 5. **Repeated Calculations:** Recommends hoisting and memoization.
//! 6. **Excessive Copying:** Recommends references and slices over pass-by-value.
//! 7. **Cache Locality:** Identifies nested pointer indirection.
//! 8. **Dynamic Dispatch:** Recommends static dispatch via generics and `impl Trait`.
//! 9. **Excessive Synchronization:** Recommends `RwLock` or `ArcSwap` for read-heavy workloads.
//! 10. **Memory Leaks:** Flags `Box::leak` and `mem::forget`.
//! 11. **Slow Functions:** Highlights high-complexity monolithic functions and recursive cycles.
//! 12. **Large Binary:** Flags heavy monomorphization bloat across generic functions.

pub mod clone_gate;
pub mod context_lint;
pub mod dead_code;
pub mod dep_guard;
pub mod engine;
pub mod guardrails;
pub mod rules;
pub mod security_rules;
pub mod sql_analyzer;
pub mod symbol_occ;
pub mod taint_security;
pub mod types;
pub mod visitor;

// Re-exports
pub use clone_gate::{
    decode_clones_cache, evaluate_clone_gate, exact_minhash_jaccard, extract_file_clone_entries,
    find_reusable, load_clones_cache, sync_clones_cache_for_workspace, CachedFileClones,
    CloneFunctionEntry, CloneGateWarning, CloneLang, CloneMatch, FindReusableReport,
    CLONE_SCHEMA_VERSION, FIND_REUSABLE_JACCARD_THRESHOLD, FIND_REUSABLE_MIN_AST_NODES,
    MIN_UNIQUE_4GRAMS, VERIFY_DIFF_JACCARD_THRESHOLD, VERIFY_DIFF_MIN_AST_NODES,
};
pub use context_lint::{
    discover_instruction_files, evaluate_context_lint_on_diff, lint_context_files,
    ContextLintFinding, ContextLintKind, ContextLintReport, CONTEXT_BLOAT_MIN_LINES,
    FOSSILIZATION_MIN_SUBSEQUENT_COMMITS,
};
pub use dead_code::{
    analyze_dead_code_sccs, DeadCodeFinding, DeadCodeGraphView, DeadCodeReason, DeadCodeReport,
};
pub use dep_guard::{
    audit_workspace_dependencies, evaluate_manifest_diff, normalize_package_name, DeclaredDep,
    DepFinding, DepGuardReport, DepVerdict, Ecosystem, WorkspaceDepIndex,
};
pub use engine::{AnalyzerEngine, StaticAnalyzer};
pub use guardrails::{
    check_config_and_feature_parity, check_schema_migration_drift, evaluate_order4_guardrails,
    scan_generated_file_edits, GuardrailFinding, GuardrailKind,
};
pub use security_rules::{scan_security_rules, SecurityFinding, SecuritySeverity};
pub use sql_analyzer::{
    DdlCatalog, IndexDef, SqlAnalyzer, SqlCallGraph, SqlFinding, SqlSeverity, TableSchema,
    SQL_TOUCHES_KIND_BITS,
};
pub use symbol_occ::{
    extract_symbol_occ_digests, extract_symbol_occ_digests_with_language,
    extract_symbol_occ_digests_with_registry, verify_symbol_preconditions, with_edit_lock,
    OccVerificationOutcome, SymbolOccDigest, SymbolOccPrecondition,
};
pub use taint_security::{analyze_taint_security_for_files, TaintSecurityFinding};
pub use types::{AnalysisReport, DiagnosticSeverity, OptimizationCategory, OptimizationSuggestion};
