//! Data types and schemas for Change Impact Analysis and Test Linkage.

use serde::{Deserialize, Serialize};
use std::fmt;
use tarkik_core::{Confidence, RelationshipKind, SymbolId, SymbolKind, Visibility};

/// Classification of change impact severity and blast radius scope.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImpactSeverity {
    /// Changes are strictly confined within the same file (intra-file private helpers).
    Local,
    /// Changes affect other files within the same crate/module, but not public exported APIs.
    Subsystem,
    /// Changes affect public APIs, exported interfaces, cross-boundary callers, or API endpoints.
    Breaking,
}

impl ImpactSeverity {
    /// String identifier for display and serialization.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Subsystem => "subsystem",
            Self::Breaking => "breaking",
        }
    }
}

impl fmt::Display for ImpactSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// Supported testing framework for executing affected test cases.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestFramework {
    /// Rust Cargo test harness (`cargo test`).
    CargoTest,
    /// Python Pytest test runner (`pytest`).
    PyTest,
    /// JavaScript/TypeScript Vitest test runner (`vitest run`).
    Vitest,
    /// Custom or user-specified test runner.
    Custom(String),
}

impl TestFramework {
    /// Friendly string display.
    pub fn as_str(&self) -> &str {
        match self {
            Self::CargoTest => "cargo_test",
            Self::PyTest => "pytest",
            Self::Vitest => "vitest",
            Self::Custom(name) => name.as_str(),
        }
    }
}

/// Explicit confidence contract for predictive test slicing (`TRACE_BACKED` vs `STATIC_ONLY_PARTIAL`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TestSliceConfidence {
    /// Backed by persisted runtime LCOV coverage links (`TN:` / `--test`).
    TraceBacked,
    /// Derived purely from static call-graph linkage without runtime coverage traces.
    #[default]
    StaticOnlyPartial,
}

impl TestSliceConfidence {
    /// Wire/display string (`TRACE_BACKED` or `STATIC_ONLY_PARTIAL`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TraceBacked => "TRACE_BACKED",
            Self::StaticOnlyPartial => "STATIC_ONLY_PARTIAL",
        }
    }
}

impl fmt::Display for TestSliceConfidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// Runtime test-to-symbol link derived from persisted LCOV traces (`RuntimeObserved`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCoverageLink {
    /// Logical test identifier (`TN:` or `--test`).
    pub test_id: String,
    /// Workspace-relative POSIX file path.
    pub rel_path: String,
    /// Covered target symbol name.
    pub symbol_name: String,
    /// Executed hit count recorded by LCOV `DA:`.
    pub hit_count: u64,
}

impl fmt::Display for TestFramework {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// A specific caller function or method directly or transitively affected by a code modification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactedCaller {
    /// Unique SymbolId of the caller.
    pub symbol_id: SymbolId,
    /// Unqualified identifier name (e.g. `validate_session`).
    pub name: String,
    /// Fully qualified hierarchical identifier name (e.g. `auth::session::validate_session`).
    pub qualified_name: String,
    /// Relative repository path containing this caller.
    pub file_path: String,
    /// Graph hop distance from the modified symbol (1 = direct caller, >=2 = transitive).
    pub depth: usize,
    /// Principle 5 confidence score along the caller chain.
    pub confidence: Confidence,
    /// Relationship kind (e.g. `Calls`, `Imports`, `TestedBy`).
    pub relationship: RelationshipKind,
    /// Whether this caller is classified as a test function.
    pub is_test: bool,
    /// Declared access visibility of this caller.
    pub visibility: Visibility,
}

/// A test function that exercises the target symbol directly or transitively.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AffectedTest {
    /// Unique SymbolId of the test function.
    pub symbol_id: SymbolId,
    /// Unqualified test function name (e.g. `test_login_success`).
    pub test_name: String,
    /// Relative file path containing this test.
    pub file_path: String,
    /// Detected test framework.
    pub framework: TestFramework,
    /// CLI command string to execute specifically this test.
    pub run_command: String,
    /// Call graph hop distance to target (1 = directly tests target, >1 = tests through intermediate callee).
    pub hop_distance: usize,
    /// Confidence of the link from test to modified target.
    pub confidence: Confidence,
}

/// Summary of a downstream file dependent on the analyzed symbol or file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownstreamFile {
    /// Relative file path.
    pub file_path: String,
    /// Total count of impacted symbols in this file.
    pub impacted_symbols_count: usize,
    /// Whether this file is classified as a test file.
    pub is_test_file: bool,
}

/// Actionable source location derived from authoritative AST/graph spans for an impacted change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuggestedEditLocation {
    /// Repository-relative POSIX file path.
    pub file_path: String,
    /// 1-based starting line number.
    pub start_line: u32,
    /// 1-based ending line number.
    pub end_line: u32,
    /// Symbol name at this location.
    pub symbol_name: String,
    /// Location role (`target_definition`, `direct_call_site`, or `caller_definition`).
    pub reason: String,
    /// Static analysis confidence (never `Unresolved`).
    pub confidence: Confidence,
    /// Exact source snippet from disk if available (never invented).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

/// Complete Change Impact Analysis and Blast Radius report for a single symbol.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImpactReport {
    /// Unique SymbolId of the analyzed target, if available.
    pub target_symbol_id: Option<SymbolId>,
    /// Unqualified name of the target.
    pub target_name: String,
    /// Fully qualified name of the target.
    pub target_qualified_name: String,
    /// Relative path containing the target declaration.
    pub target_file: String,
    /// Semantic classification of the target.
    pub target_kind: SymbolKind,
    /// Declared visibility of the target.
    pub target_visibility: Visibility,
    /// Impact severity tier (`Local`, `Subsystem`, `Breaking`).
    pub severity: ImpactSeverity,
    /// Quantitative risk score from 0.0 (negligible) to 100.0 (critical).
    pub risk_score: f64,
    /// Direct callers calling the target directly (depth = 1).
    pub direct_callers: Vec<ImpactedCaller>,
    /// Transitive callers calling the target through intermediate functions (depth >= 2).
    pub transitive_callers: Vec<ImpactedCaller>,
    /// Tests that exercise the target directly or transitively.
    pub affected_tests: Vec<AffectedTest>,
    /// Downstream files containing impacted callers.
    pub downstream_files: Vec<DownstreamFile>,
    /// Recommended unified CLI command to execute all affected tests.
    pub recommended_test_command: Option<String>,
    /// Whether the target is involved in a recursive or cyclic call dependency.
    pub has_cycles: bool,
    /// Overall confidence score for the analysis (Principle 5).
    pub confidence: Confidence,
    /// Explicit test slice confidence tag (`TRACE_BACKED` vs `STATIC_ONLY_PARTIAL`).
    pub test_confidence: TestSliceConfidence,
    /// Runtime trace-observed coverage links attached for this symbol (if imported).
    pub runtime_trace_links: Vec<RuntimeCoverageLink>,
    /// Up to 10 deterministic edit locations derived from target and confirmed/inferred direct callers.
    #[serde(default)]
    pub suggested_edit_locations: Vec<SuggestedEditLocation>,
    /// Deterministic evidence-based edit guidance (advisory, not a safety guarantee).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_edit_pattern: Option<String>,
    /// Concise human- and AI-readable assessment summary.
    pub summary: String,
}

/// Change Impact Analysis report aggregating all symbols across an entire file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileImpactReport {
    /// Relative repository path of the analyzed file.
    pub file_path: String,
    /// Total count of declared symbols analyzed within the file.
    pub symbols_analyzed: usize,
    /// Highest severity tier encountered across all analyzed symbols in the file.
    pub severity: ImpactSeverity,
    /// Maximum risk score across all symbols in the file.
    pub risk_score: f64,
    /// Deduplicated set of all direct and transitive callers across all file symbols.
    pub all_callers: Vec<ImpactedCaller>,
    /// Deduplicated set of all affected tests exercising any symbol in this file.
    pub affected_tests: Vec<AffectedTest>,
    /// Deduplicated downstream files dependent on this file.
    pub downstream_files: Vec<DownstreamFile>,
    /// Recommended unified CLI command to execute all affected tests for this file.
    pub recommended_test_command: Option<String>,
    /// Per-symbol detailed impact reports for each symbol declared in the file.
    pub symbol_reports: Vec<ImpactReport>,
    /// Explicit test slice confidence tag (`TRACE_BACKED` vs `STATIC_ONLY_PARTIAL`).
    pub test_confidence: TestSliceConfidence,
    /// Runtime trace-observed coverage links attached for this file (if imported).
    pub runtime_trace_links: Vec<RuntimeCoverageLink>,
    /// Concise human- and AI-readable summary.
    pub summary: String,
}
