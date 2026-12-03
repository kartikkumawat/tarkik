//! Python-accessible domain types, representations, and serializations.

use std::collections::HashMap;

use pyo3::prelude::*;
use serde::{Deserialize, Serialize};

/// Python representation of an authoritative symbol record.
#[pyclass(from_py_object, name = "SymbolRecord", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PySymbolRecord {
    /// 64-bit Symbol ID.
    #[pyo3(get)]
    pub symbol_id: u64,
    /// Identifier name.
    #[pyo3(get)]
    pub name: String,
    /// Hierarchical qualified name.
    #[pyo3(get)]
    pub qualified_name: String,
    /// Symbol kind (`Function`, `Method`, `Class`, etc.).
    #[pyo3(get)]
    pub kind: String,
    /// File ID where symbol is declared.
    #[pyo3(get)]
    pub file_id: u32,
    /// Source file path.
    #[pyo3(get)]
    pub file_path: String,
    /// 1-indexed starting line.
    #[pyo3(get)]
    pub start_line: usize,
    /// 1-indexed ending line.
    #[pyo3(get)]
    pub end_line: usize,
    /// Declaration signature.
    #[pyo3(get)]
    pub signature: Option<String>,
    /// Extracted documentation.
    #[pyo3(get)]
    pub docstring: Option<String>,
    /// Principle 5 confidence score (`CONFIRMED`, `INFERRED`, `UNRESOLVED`).
    #[pyo3(get)]
    pub confidence: String,
    /// Whether this symbol is asynchronous.
    #[pyo3(get)]
    pub is_async: bool,
    /// BM25 or multi-signal relevance score.
    #[pyo3(get)]
    pub relevance_score: f32,
}

#[pymethods]
impl PySymbolRecord {
    /// Serializes the symbol record to a Python dictionary.
    pub fn to_dict<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, pyo3::types::PyDict>> {
        let d = pyo3::types::PyDict::new(py);
        d.set_item("symbol_id", self.symbol_id)?;
        d.set_item("name", &self.name)?;
        d.set_item("qualified_name", &self.qualified_name)?;
        d.set_item("kind", &self.kind)?;
        d.set_item("file_id", self.file_id)?;
        d.set_item("file_path", &self.file_path)?;
        d.set_item("start_line", self.start_line)?;
        d.set_item("end_line", self.end_line)?;
        d.set_item("signature", &self.signature)?;
        d.set_item("docstring", &self.docstring)?;
        d.set_item("confidence", &self.confidence)?;
        d.set_item("is_async", self.is_async)?;
        d.set_item("relevance_score", self.relevance_score)?;
        Ok(d)
    }

    fn __repr__(&self) -> String {
        format!(
            "<SymbolRecord name='{}' kind='{}' file='{}:{}'>",
            self.name, self.kind, self.file_path, self.start_line
        )
    }
}

/// A directed relationship edge in the call graph.
#[pyclass(from_py_object, name = "CallEdge", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyCallEdge {
    /// Caller symbol ID.
    #[pyo3(get)]
    pub caller_id: u64,
    /// Caller symbol name.
    #[pyo3(get)]
    pub caller_name: String,
    /// Callee symbol ID.
    #[pyo3(get)]
    pub callee_id: u64,
    /// Callee symbol name.
    #[pyo3(get)]
    pub callee_name: String,
    /// Relationship kind (`CALLS`, `IMPORTS`, `DEPENDS_ON`).
    #[pyo3(get)]
    pub relationship: String,
    /// Principle 5 confidence.
    #[pyo3(get)]
    pub confidence: String,
    /// Traversal hop depth.
    #[pyo3(get)]
    pub depth: usize,
}

#[pymethods]
impl PyCallEdge {
    fn __repr__(&self) -> String {
        format!(
            "<CallEdge {} -[{}]-> {} (depth={})>",
            self.caller_name, self.relationship, self.callee_name, self.depth
        )
    }
}

/// Directed call graph query result.
#[pyclass(from_py_object, name = "CallGraph", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyCallGraph {
    /// Focus root symbol name.
    #[pyo3(get)]
    pub root_symbol: String,
    /// Directed relationship edges.
    #[pyo3(get)]
    pub edges: Vec<PyCallEdge>,
    /// Connected symbol nodes.
    #[pyo3(get)]
    pub node_names: Vec<String>,
    /// Whether this traversal encountered recursive SCC cycles.
    #[pyo3(get)]
    pub has_cycles: bool,
}

#[pymethods]
impl PyCallGraph {
    fn __repr__(&self) -> String {
        format!(
            "<CallGraph root='{}' edges={} nodes={}>",
            self.root_symbol,
            self.edges.len(),
            self.node_names.len()
        )
    }
}

/// Level 1: Project overview summary.
#[pyclass(from_py_object, name = "ProjectOverview", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyProjectOverview {
    /// Root path of the analyzed repository.
    #[pyo3(get)]
    pub root_directory: String,
    /// Total files discovered.
    #[pyo3(get)]
    pub total_files_discovered: usize,
    /// Total recognized source code files parsed.
    #[pyo3(get)]
    pub source_files_analyzed: usize,
    /// Total source code lines analyzed.
    #[pyo3(get)]
    pub total_lines_analyzed: usize,
    /// Total source code volume in bytes.
    #[pyo3(get)]
    pub total_source_bytes: u64,
    /// Total authoritative symbols indexed.
    #[pyo3(get)]
    pub total_symbols_indexed: usize,
    /// Total lexical scopes created.
    #[pyo3(get)]
    pub total_scopes_created: usize,
    /// Call graph node count.
    #[pyo3(get)]
    pub graph_nodes: usize,
    /// Call graph edge count.
    #[pyo3(get)]
    pub graph_edges: usize,
    /// Confirmed call graph edges.
    #[pyo3(get)]
    pub confirmed_edges: usize,
    /// Inferred call graph edges.
    #[pyo3(get)]
    pub inferred_edges: usize,
    /// Strongly connected components representing recursive cycles.
    #[pyo3(get)]
    pub recursive_cycles_count: usize,
    /// Zstandard storage space savings percent.
    #[pyo3(get)]
    pub space_savings_percent: f64,
}

#[pymethods]
impl PyProjectOverview {
    fn __repr__(&self) -> String {
        format!(
            "<ProjectOverview files={} lines={} symbols={} edges={}>",
            self.source_files_analyzed,
            self.total_lines_analyzed,
            self.total_symbols_indexed,
            self.graph_edges
        )
    }
}

/// Token budget breakdown and diagnostic report.
#[pyclass(from_py_object, name = "BudgetReport", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyBudgetReport {
    /// Maximum allowed token budget.
    #[pyo3(get)]
    pub max_tokens: usize,
    /// Total estimated tokens consumed.
    #[pyo3(get)]
    pub tokens_used: usize,
    /// Remaining unallocated token allowance.
    #[pyo3(get)]
    pub tokens_remaining: usize,
    /// Whether any context level had to be truncated.
    #[pyo3(get)]
    pub is_truncated: bool,
    /// Estimated tokens consumed by Level 1 Project Overview.
    #[pyo3(get)]
    pub level1_tokens: usize,
    /// Estimated tokens consumed by Level 2 Module Summaries.
    #[pyo3(get)]
    pub level2_tokens: usize,
    /// Estimated tokens consumed by Level 3 Top Declarations.
    #[pyo3(get)]
    pub level3_tokens: usize,
    /// Estimated tokens consumed by Level 4 Call Graph Relationships.
    #[pyo3(get)]
    pub level4_tokens: usize,
    /// Estimated tokens consumed by Level 5 Source Code Excerpts.
    #[pyo3(get)]
    pub level5_tokens: usize,
}

#[pymethods]
impl PyBudgetReport {
    fn __repr__(&self) -> String {
        format!(
            "<BudgetReport used={}/{} (truncated={})>",
            self.tokens_used, self.max_tokens, self.is_truncated
        )
    }
}

/// Level 5 authoritative source code excerpt.
#[pyclass(from_py_object, name = "EvidenceExcerpt", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyEvidenceExcerpt {
    /// Symbol ID associated with this excerpt.
    #[pyo3(get)]
    pub symbol_id: u64,
    /// Relative file path.
    #[pyo3(get)]
    pub file_path: String,
    /// Starting 1-indexed line.
    #[pyo3(get)]
    pub start_line: usize,
    /// Ending 1-indexed line.
    #[pyo3(get)]
    pub end_line: usize,
    /// Concrete source code text.
    #[pyo3(get)]
    pub snippet: String,
}

#[pymethods]
impl PyEvidenceExcerpt {
    fn __repr__(&self) -> String {
        format!(
            "<EvidenceExcerpt file='{}:{}..{}'>",
            self.file_path, self.start_line, self.end_line
        )
    }
}

/// Structured, token-bounded progressive context bundle for AI pairs.
#[pyclass(from_py_object, name = "ContextBundle", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyContextBundle {
    /// Input prompt or query.
    #[pyo3(get)]
    pub query: String,
    /// Level 1 summary string.
    #[pyo3(get)]
    pub level1_summary: Option<String>,
    /// Level 2 relevant file paths.
    #[pyo3(get)]
    pub level2_files: Vec<String>,
    /// Level 3 top symbols.
    #[pyo3(get)]
    pub level3_symbols: Vec<PySymbolRecord>,
    /// Level 4 relationships.
    #[pyo3(get)]
    pub level4_relationships: Vec<PyCallEdge>,
    /// Level 5 source excerpts.
    #[pyo3(get)]
    pub level5_evidence: Vec<PyEvidenceExcerpt>,
    /// Token budget metrics.
    #[pyo3(get)]
    pub budget: PyBudgetReport,
    /// Next expansion suggestions.
    #[pyo3(get)]
    pub expansion_suggestions: Vec<String>,
}

#[pymethods]
impl PyContextBundle {
    /// Returns the context bundle serialized as JSON text.
    ///
    /// Args:
    ///     pretty: Whether to format with indentation and newlines (default: False for high performance).
    #[pyo3(signature = (pretty = None))]
    pub fn to_json(&self, pretty: Option<bool>) -> PyResult<String> {
        let res = if pretty.unwrap_or(false) {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        res.map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!("JSON serialization error: {e}"))
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "<ContextBundle query='{}' symbols={} files={} tokens={}/{}>",
            self.query,
            self.level3_symbols.len(),
            self.level2_files.len(),
            self.budget.tokens_used,
            self.budget.max_tokens
        )
    }
}

/// Line-bounded authoritative source excerpt.
#[pyclass(from_py_object, name = "SourceExcerpt", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PySourceExcerpt {
    /// Relative file path.
    #[pyo3(get)]
    pub file_path: String,
    /// Starting 1-indexed line.
    #[pyo3(get)]
    pub start_line: usize,
    /// Ending 1-indexed line.
    #[pyo3(get)]
    pub end_line: usize,
    /// Authoritative source lines.
    #[pyo3(get)]
    pub source: String,
    /// BLAKE3 cryptographic verification hash.
    #[pyo3(get)]
    pub content_hash: String,
}

#[pymethods]
impl PySourceExcerpt {
    fn __repr__(&self) -> String {
        format!(
            "<SourceExcerpt file='{}:{}..{}' hash='{}'>",
            self.file_path,
            self.start_line,
            self.end_line,
            &self.content_hash[..8]
        )
    }
}

/// Level 2 module/file structure context.
#[pyclass(from_py_object, name = "FileContext", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyFileContext {
    /// Relative path to source file.
    #[pyo3(get)]
    pub file_path: String,
    /// Detected language.
    #[pyo3(get)]
    pub language: String,
    /// Total source lines.
    #[pyo3(get)]
    pub line_count: usize,
    /// Symbols declared in this file.
    #[pyo3(get)]
    pub symbols: Vec<PySymbolRecord>,
    /// Syntax error count.
    #[pyo3(get)]
    pub syntax_errors: usize,
}

#[pymethods]
impl PyFileContext {
    fn __repr__(&self) -> String {
        format!(
            "<FileContext file='{}' lang='{}' lines={} symbols={}>",
            self.file_path,
            self.language,
            self.line_count,
            self.symbols.len()
        )
    }
}

/// Incremental code update report.
#[pyclass(from_py_object, name = "IncrementalReport", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyIncrementalReport {
    /// Target file updated.
    #[pyo3(get)]
    pub file_path: String,
    /// Count of newly declared symbols.
    #[pyo3(get)]
    pub symbols_added: usize,
    /// Count of modified symbols.
    #[pyo3(get)]
    pub symbols_modified: usize,
    /// Count of deleted symbols.
    #[pyo3(get)]
    pub symbols_removed: usize,
    /// Whether this edit broke signatures requiring cross-file invalidation.
    #[pyo3(get)]
    pub requires_cross_file_invalidation: bool,
    /// Elapsed update latency in microseconds.
    #[pyo3(get)]
    pub elapsed_us: u64,
}

#[pymethods]
impl PyIncrementalReport {
    fn __repr__(&self) -> String {
        format!(
            "<IncrementalReport file='{}' added={} mod={} rem={} early_cutoff={} elapsed={}us>",
            self.file_path,
            self.symbols_added,
            self.symbols_modified,
            self.symbols_removed,
            !self.requires_cross_file_invalidation,
            self.elapsed_us
        )
    }
}

/// A specific caller function directly or transitively affected by a code modification.
#[pyclass(from_py_object, name = "ImpactedCaller", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyImpactedCaller {
    /// Symbol ID of the caller.
    #[pyo3(get)]
    pub symbol_id: u64,
    /// Unqualified identifier name.
    #[pyo3(get)]
    pub name: String,
    /// Fully qualified hierarchical identifier name.
    #[pyo3(get)]
    pub qualified_name: String,
    /// Relative repository path containing this caller.
    #[pyo3(get)]
    pub file_path: String,
    /// Call graph hop distance from the modified symbol (1 = direct caller).
    #[pyo3(get)]
    pub depth: usize,
    /// Confidence along the caller chain ("confirmed", "inferred", "unresolved").
    #[pyo3(get)]
    pub confidence: String,
    /// Relationship kind (e.g. "CALLS", "IMPORTS").
    #[pyo3(get)]
    pub relationship: String,
    /// Whether this caller is classified as a test function.
    #[pyo3(get)]
    pub is_test: bool,
    /// Declared access visibility of this caller.
    #[pyo3(get)]
    pub visibility: String,
}

#[pymethods]
impl PyImpactedCaller {
    fn __repr__(&self) -> String {
        format!(
            "<ImpactedCaller '{}' depth={} file='{}' test={}>",
            self.name, self.depth, self.file_path, self.is_test
        )
    }
}

/// A test function that exercises the target symbol directly or transitively.
#[pyclass(from_py_object, name = "AffectedTest", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyAffectedTest {
    /// Symbol ID of the test function.
    #[pyo3(get)]
    pub symbol_id: u64,
    /// Test function name.
    #[pyo3(get)]
    pub test_name: String,
    /// Relative file path containing this test.
    #[pyo3(get)]
    pub file_path: String,
    /// Testing framework name ("cargo_test", "pytest").
    #[pyo3(get)]
    pub framework: String,
    /// Runnable CLI execution command.
    #[pyo3(get)]
    pub run_command: String,
    /// Graph hop distance to target (1 = direct test).
    #[pyo3(get)]
    pub hop_distance: usize,
    /// Confidence of the link from test to target.
    #[pyo3(get)]
    pub confidence: String,
}

#[pymethods]
impl PyAffectedTest {
    fn __repr__(&self) -> String {
        format!(
            "<AffectedTest '{}' hops={} cmd='{}'>",
            self.test_name, self.hop_distance, self.run_command
        )
    }
}

/// A downstream file dependent on the analyzed symbol or file.
#[pyclass(from_py_object, name = "DownstreamFile", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyDownstreamFile {
    /// Relative file path.
    #[pyo3(get)]
    pub file_path: String,
    /// Total count of impacted symbols in this file.
    #[pyo3(get)]
    pub impacted_symbols_count: usize,
    /// Whether this file is classified as a test file.
    #[pyo3(get)]
    pub is_test_file: bool,
}

#[pymethods]
impl PyDownstreamFile {
    fn __repr__(&self) -> String {
        format!(
            "<DownstreamFile '{}' symbols={} test={}>",
            self.file_path, self.impacted_symbols_count, self.is_test_file
        )
    }
}

/// Comprehensive Change Impact Analysis and Blast Radius report for a single symbol.
#[pyclass(from_py_object, name = "ImpactReport", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyImpactReport {
    /// Symbol ID of the target.
    #[pyo3(get)]
    pub target_symbol_id: Option<u64>,
    /// Unqualified target name.
    #[pyo3(get)]
    pub target_name: String,
    /// Fully qualified target name.
    #[pyo3(get)]
    pub target_qualified_name: String,
    /// Relative path containing the target declaration.
    #[pyo3(get)]
    pub target_file: String,
    /// Semantic classification of target.
    #[pyo3(get)]
    pub target_kind: String,
    /// Declared visibility.
    #[pyo3(get)]
    pub target_visibility: String,
    /// Impact severity tier ("local", "subsystem", "breaking").
    #[pyo3(get)]
    pub severity: String,
    /// Quantitative risk score from 0.0 to 100.0.
    #[pyo3(get)]
    pub risk_score: f64,
    /// Direct callers (depth = 1).
    #[pyo3(get)]
    pub direct_callers: Vec<PyImpactedCaller>,
    /// Transitive callers (depth >= 2).
    #[pyo3(get)]
    pub transitive_callers: Vec<PyImpactedCaller>,
    /// Tests that exercise the target directly or transitively.
    #[pyo3(get)]
    pub affected_tests: Vec<PyAffectedTest>,
    /// Downstream files containing impacted callers.
    #[pyo3(get)]
    pub downstream_files: Vec<PyDownstreamFile>,
    /// Recommended unified CLI command to execute all affected tests.
    #[pyo3(get)]
    pub recommended_test_command: Option<String>,
    /// Whether the target is involved in a recursive or cyclic dependency.
    #[pyo3(get)]
    pub has_cycles: bool,
    /// Overall confidence score.
    #[pyo3(get)]
    pub confidence: String,
    /// Concise human- and AI-readable summary.
    #[pyo3(get)]
    pub summary: String,
}

#[pymethods]
impl PyImpactReport {
    /// Returns the impact report serialized as JSON text.
    ///
    /// Args:
    ///     pretty: Whether to format with indentation and newlines (default: False for high performance).
    #[pyo3(signature = (pretty = None))]
    pub fn to_json(&self, pretty: Option<bool>) -> PyResult<String> {
        let res = if pretty.unwrap_or(false) {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        res.map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!("JSON serialization error: {e}"))
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "<ImpactReport target='{}' severity='{}' risk={:.1} callers={} tests={}>",
            self.target_name,
            self.severity,
            self.risk_score,
            self.direct_callers.len() + self.transitive_callers.len(),
            self.affected_tests.len()
        )
    }
}

/// Change Impact Analysis report aggregating all symbols across an entire file.
#[pyclass(from_py_object, name = "FileImpactReport", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyFileImpactReport {
    /// Relative repository path of the analyzed file.
    #[pyo3(get)]
    pub file_path: String,
    /// Total count of declared symbols analyzed.
    #[pyo3(get)]
    pub symbols_analyzed: usize,
    /// Highest severity tier encountered.
    #[pyo3(get)]
    pub severity: String,
    /// Maximum risk score across all symbols.
    #[pyo3(get)]
    pub risk_score: f64,
    /// Deduplicated set of all direct and transitive callers.
    #[pyo3(get)]
    pub all_callers: Vec<PyImpactedCaller>,
    /// Deduplicated set of all affected tests.
    #[pyo3(get)]
    pub affected_tests: Vec<PyAffectedTest>,
    /// Deduplicated downstream files dependent on this file.
    #[pyo3(get)]
    pub downstream_files: Vec<PyDownstreamFile>,
    /// Recommended unified CLI command to execute all affected tests for this file.
    #[pyo3(get)]
    pub recommended_test_command: Option<String>,
    /// Per-symbol detailed impact reports.
    #[pyo3(get)]
    pub symbol_reports: Vec<PyImpactReport>,
    /// Concise human- and AI-readable summary.
    #[pyo3(get)]
    pub summary: String,
}

#[pymethods]
impl PyFileImpactReport {
    /// Returns the file impact report serialized as JSON text.
    ///
    /// Args:
    ///     pretty: Whether to format with indentation and newlines (default: False for high performance).
    #[pyo3(signature = (pretty = None))]
    pub fn to_json(&self, pretty: Option<bool>) -> PyResult<String> {
        let res = if pretty.unwrap_or(false) {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        res.map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!("JSON serialization error: {e}"))
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "<FileImpactReport file='{}' symbols={} severity='{}' risk={:.1} tests={}>",
            self.file_path,
            self.symbols_analyzed,
            self.severity,
            self.risk_score,
            self.affected_tests.len()
        )
    }
}

/// Python representation of an optimization suggestion or diagnostic issue.
#[pyclass(from_py_object, name = "OptimizationSuggestion", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyOptimizationSuggestion {
    /// Optimization category.
    #[pyo3(get)]
    pub category: String,
    /// Unique rule identifier (e.g., OPT001-ALLOC-IN-LOOP).
    #[pyo3(get)]
    pub rule_id: String,
    /// Diagnostic severity (Error, Warning, Suggestion).
    #[pyo3(get)]
    pub severity: String,
    /// Source file path where detected.
    #[pyo3(get)]
    pub file_path: String,
    /// 1-based starting line.
    #[pyo3(get)]
    pub start_line: usize,
    /// 1-based starting column.
    #[pyo3(get)]
    pub start_col: usize,
    /// 1-based ending line.
    #[pyo3(get)]
    pub end_line: usize,
    /// 1-based ending column.
    #[pyo3(get)]
    pub end_col: usize,
    /// Containing function name, if detected.
    #[pyo3(get)]
    pub enclosing_symbol: Option<String>,
    /// Description of the issue detected.
    #[pyo3(get)]
    pub message: String,
    /// Actionable recommendation.
    #[pyo3(get)]
    pub recommended_fix: String,
    /// Principle 5 confidence score.
    #[pyo3(get)]
    pub confidence: String,
    /// Relevant code snippet.
    #[pyo3(get)]
    pub snippet: Option<String>,
}

#[pymethods]
impl PyOptimizationSuggestion {
    /// Returns the suggestion serialized as JSON text.
    #[pyo3(signature = (pretty = None))]
    pub fn to_json(&self, pretty: Option<bool>) -> PyResult<String> {
        let res = if pretty.unwrap_or(false) {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        res.map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!("JSON serialization error: {e}"))
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "<OptimizationSuggestion rule='{}' severity='{}' file='{}:{}'>",
            self.rule_id, self.severity, self.file_path, self.start_line
        )
    }
}

/// Python representation of a repository-wide static code and memory audit report.
#[pyclass(from_py_object, name = "AnalysisReport", module = "tarkik")]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PyAnalysisReport {
    /// Canonical repository path analyzed.
    #[pyo3(get)]
    pub target_path: String,
    /// Total number of source files scanned.
    #[pyo3(get)]
    pub files_analyzed: usize,
    /// Total source code lines analyzed.
    #[pyo3(get)]
    pub lines_analyzed: usize,
    /// Execution time in milliseconds.
    #[pyo3(get)]
    pub elapsed_ms: f64,
    /// Calculated code health score (0.0 to 100.0).
    #[pyo3(get)]
    pub health_score: f64,
    /// Detected suggestions and diagnostic issues.
    #[pyo3(get)]
    pub suggestions: Vec<PyOptimizationSuggestion>,
    /// Suggestion counts grouped by optimization category.
    #[pyo3(get)]
    pub category_counts: HashMap<String, usize>,
}

#[pymethods]
impl PyAnalysisReport {
    /// Returns the analysis report serialized as JSON text.
    #[pyo3(signature = (pretty = None))]
    pub fn to_json(&self, pretty: Option<bool>) -> PyResult<String> {
        let res = if pretty.unwrap_or(false) {
            serde_json::to_string_pretty(self)
        } else {
            serde_json::to_string(self)
        };
        res.map_err(|e| {
            pyo3::exceptions::PyValueError::new_err(format!("JSON serialization error: {e}"))
        })
    }

    fn __repr__(&self) -> String {
        format!(
            "<AnalysisReport files={} lines={} score={:.1} suggestions={}>",
            self.files_analyzed,
            self.lines_analyzed,
            self.health_score,
            self.suggestions.len()
        )
    }
}
