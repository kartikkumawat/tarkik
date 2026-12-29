#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Domain types, categorization models, and diagnostic reports for Tarkik Static Analysis.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use tarkik_core::Confidence;

/// The 12 core static analysis and compiler optimization categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OptimizationCategory {
    /// Unnecessary memory allocation: buffer reuse across iterations.
    MemoryAllocation,
    /// Excessive cloning: prefer borrowing (&T) or Cow<'a, T>.
    ExcessiveCloning,
    /// Unnecessary heap allocation: consider stack storage or SmallVec.
    HeapAllocation,
    /// Slow loops: evaluate iterator optimizations & bounds check elimination.
    SlowLoops,
    /// Repeated calculations: consider caching, memoization or hoisting.
    RepeatedCalculations,
    /// Excessive copying: use references or slices instead of pass-by-value.
    ExcessiveCopying,
    /// Poor cache locality: improve data layout (flatten linked pointers).
    CacheLocality,
    /// Unnecessary dynamic dispatch: consider static dispatch (generics / impl Trait).
    DynamicDispatch,
    /// Excessive synchronization: review concurrency design (RwLock / ArcSwap).
    Synchronization,
    /// Memory leaks: investigate ownership, cycles, and resource lifetimes.
    MemoryLeaks,
    /// Slow functions: high complexity or recursive call chains.
    SlowFunctions,
    /// Large binary: inspect dependencies and monomorphization overhead.
    CodeGeneration,
}

impl OptimizationCategory {
    /// Returns the canonical human-readable category name.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::MemoryAllocation => "Memory Allocation",
            Self::ExcessiveCloning => "Excessive Cloning",
            Self::HeapAllocation => "Heap Allocation",
            Self::SlowLoops => "Slow Loops",
            Self::RepeatedCalculations => "Repeated Calculations",
            Self::ExcessiveCopying => "Excessive Copying",
            Self::CacheLocality => "Cache Locality",
            Self::DynamicDispatch => "Dynamic Dispatch",
            Self::Synchronization => "Excessive Synchronization",
            Self::MemoryLeaks => "Memory Leaks",
            Self::SlowFunctions => "Slow Functions",
            Self::CodeGeneration => "Code Generation",
        }
    }
}

impl fmt::Display for OptimizationCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Severity classification of a detected optimization candidate or error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    /// Actionable optimization suggestion to achieve C-like speed.
    Suggestion,
    /// Performance warning or suboptimal idiom that may cause bottlenecks.
    Warning,
    /// High-risk issue (safety violation, leak, severe inefficiency).
    Error,
}

impl DiagnosticSeverity {
    /// Returns the canonical string representation of the severity.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Suggestion => "SUGGESTION",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }
}

impl fmt::Display for DiagnosticSeverity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Individual diagnostic finding with actionable compiler optimization advice.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OptimizationSuggestion {
    /// Unique rule identifier (e.g., "OPT001-CLONE", "OPT002-ALLOC-IN-LOOP").
    pub rule_id: String,
    /// Category according to the 12 optimization preferences.
    pub category: OptimizationCategory,
    /// Severity level.
    pub severity: DiagnosticSeverity,
    /// Source file path relative to repository root.
    pub file_path: String,
    /// 1-indexed starting line.
    pub start_line: usize,
    /// 1-indexed starting column.
    pub start_col: usize,
    /// 1-indexed ending line.
    pub end_line: usize,
    /// 1-indexed ending column.
    pub end_col: usize,
    /// Name of enclosing function or symbol (if resolved).
    pub enclosing_symbol: Option<String>,
    /// Explanation of the detected inefficiency.
    pub message: String,
    /// Concrete recommendation following Rust zero-cost abstraction standards.
    pub recommended_fix: String,
    /// Principle 5 confidence score.
    pub confidence: Confidence,
    /// Extracted code snippet showing the offending expression.
    pub snippet: Option<String>,
    /// Whether the finding is located inside test code (test file, test module, or test function).
    #[serde(default)]
    pub is_test: bool,
}

/// Comprehensive static analysis and code quality report across an entire repository or file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalysisReport {
    /// Target path analyzed.
    pub target_path: String,
    /// Total source files parsed.
    pub files_analyzed: usize,
    /// Total source code lines analyzed.
    pub lines_analyzed: usize,
    /// All detected suggestions, sorted by severity and file location.
    pub suggestions: Vec<OptimizationSuggestion>,
    /// Overall code health and efficiency score from 0.0 to 100.0.
    pub health_score: f64,
    /// Breakdown counts by optimization category.
    pub category_counts: HashMap<String, usize>,
    /// Execution duration in milliseconds.
    pub elapsed_ms: f64,
    /// Number of analyzed files covered by the analyzer's optimization or SQL rules
    /// (currently Rust, Python, and SQL). Zero indicates parsed files had no applicable
    /// optimization rules (e.g., JS/TS/TSX/Go-only repositories).
    #[serde(default)]
    pub optimization_applicable_files: usize,
}

impl AnalysisReport {
    /// Returns `true` when at least one analyzed file was covered by the analyzer's
    /// optimization or SQL rules (Rust, Python, or SQL), or when suggestions were emitted.
    pub fn has_applicable_optimization_rules(&self) -> bool {
        self.optimization_applicable_files > 0 || !self.suggestions.is_empty()
    }

    /// Computes the overall health score from the detected findings.
    pub fn compute_health_score(suggestions: &[OptimizationSuggestion], lines: usize) -> f64 {
        if lines == 0 {
            return 100.0;
        }

        let mut penalty = 0.0;
        for s in suggestions {
            let weight = if s.is_test { 0.1 } else { 1.0 };
            match s.severity {
                DiagnosticSeverity::Error => penalty += 5.0 * weight,
                DiagnosticSeverity::Warning => penalty += 1.5 * weight,
                DiagnosticSeverity::Suggestion => penalty += 0.5 * weight,
            }
        }

        // Normalize against codebase size (penalty scaled per 1,000 lines)
        let normalized_penalty = (penalty / (lines as f64 / 1000.0).max(1.0)) * 2.0;
        (100.0 - normalized_penalty).clamp(0.0, 100.0)
    }
}
