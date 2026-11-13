#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Main static analysis orchestrator coordinating parallel AST parsing and rule evaluation.

use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use tarkik_filesystem::{validate_repo_path, RepositoryScanner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::ParserPool;

use crate::types::{AnalysisReport, OptimizationSuggestion};
use crate::visitor::AstOptimizationVisitor;

/// High-performance static code analysis engine implementing the 12 compiler optimization rules.
pub struct StaticAnalyzer {
    registry: Arc<LanguageRegistry>,
    pool: Arc<ParserPool>,
    recursive_cycle_symbols: HashSet<String>,
}

impl Default for StaticAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticAnalyzer {
    /// Creates a new static analysis engine with default language grammars and parser pool.
    pub fn new() -> Self {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        Self {
            registry,
            pool,
            recursive_cycle_symbols: HashSet::new(),
        }
    }

    /// Returns a reference to the active language registry.
    pub fn registry(&self) -> &Arc<LanguageRegistry> {
        &self.registry
    }

    /// Configures known recursive cycle symbols (from Tarkik call graph Tarjan SCC).
    pub fn with_recursive_cycles(mut self, cycles: &[Vec<String>]) -> Self {
        for cycle in cycles {
            for sym in cycle {
                self.recursive_cycle_symbols.insert(sym.clone());
            }
        }
        self
    }

    /// Analyzes a single in-memory source string with parser reuse from the thread-safe pool.
    pub fn analyze_source(&self, relative_path: &str, source: &str) -> Vec<OptimizationSuggestion> {
        let path = Path::new(relative_path);
        let lang = match SupportedLanguage::from_path(path) {
            Some(l) => l,
            None => return Vec::new(),
        };

        let parse_result = match self.pool.with_parser(lang, |parser| parser.parse(source)) {
            Ok(Ok(res)) => res,
            _ => return Vec::new(),
        };

        let mut visitor = AstOptimizationVisitor::new(
            relative_path,
            source.as_bytes(),
            &self.recursive_cycle_symbols,
        );
        visitor.visit_node(parse_result.tree.root_node());
        visitor.finish()
    }

    /// Analyzes an entire repository directory on disk in parallel across CPU cores.
    pub fn analyze_repository(&self, repo_root: &Path) -> anyhow::Result<AnalysisReport> {
        let canonical_root = repo_root.canonicalize()?;
        validate_repo_path(&canonical_root, &canonical_root)?;

        let start = Instant::now();

        // Use Tarkik's parallel repository scanner (respects .gitignore, .tarkikignore, and exclusions)
        let scanner = RepositoryScanner::new();
        let discovered_files = scanner.scan_repository(&canonical_root)?;

        // Filter to supported files only
        let supported_files: Vec<_> = discovered_files
            .into_iter()
            .filter(|f| SupportedLanguage::from_path(Path::new(&f.relative_path)).is_some())
            .collect();

        struct FileAnalysis {
            lines: usize,
            suggestions: Vec<OptimizationSuggestion>,
        }

        // Rayon multi-threaded parallel parsing and AST analysis across all CPU cores
        let results: Vec<FileAnalysis> = supported_files
            .par_iter()
            .filter_map(|file| {
                let source = fs::read_to_string(&file.absolute_path).ok()?;
                let line_count = source.lines().count();
                let suggestions = self.analyze_source(&file.relative_path, &source);
                Some(FileAnalysis {
                    lines: line_count,
                    suggestions,
                })
            })
            .collect();

        let mut total_files = 0;
        let mut total_lines = 0;
        let mut all_suggestions = Vec::new();
        let mut category_counts = HashMap::new();

        for res in results {
            total_files += 1;
            total_lines += res.lines;
            for s in &res.suggestions {
                let cat_key = s.category.to_string();
                *category_counts.entry(cat_key).or_insert(0) += 1;
            }
            all_suggestions.extend(res.suggestions);
        }

        all_suggestions.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| a.file_path.cmp(&b.file_path))
                .then_with(|| a.start_line.cmp(&b.start_line))
        });

        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
        let health_score = AnalysisReport::compute_health_score(&all_suggestions, total_lines);

        Ok(AnalysisReport {
            target_path: canonical_root.display().to_string(),
            files_analyzed: total_files,
            lines_analyzed: total_lines,
            suggestions: all_suggestions,
            health_score,
            category_counts,
            elapsed_ms: elapsed,
        })
    }
}
