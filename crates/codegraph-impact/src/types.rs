//! Data types and schemas for Change Impact Analysis and Test Linkage.

use std::fmt;
use codegraph_core::{Confidence, RelationshipKind, SymbolId, SymbolKind, Visibility};
use serde::{Deserialize, Serialize};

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
    /// Custom or user-specified test runner.
    Custom(String),
}

impl TestFramework {
    /// Friendly string display.
    pub fn as_str(&self) -> &str {
        match self {
            Self::CargoTest => "cargo_test",
            Self::PyTest => "pytest",
            Self::Custom(name) => name.as_str(),
        }
    }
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
    /// Concise human- and AI-readable summary.
    pub summary: String,
}

