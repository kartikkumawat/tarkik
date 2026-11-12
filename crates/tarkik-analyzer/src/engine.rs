#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Main static analysis orchestrator coordinating AST parsing and rule evaluation.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::Instant;

use tarkik_filesystem::{validate_repo_path, RepositoryScanner};
use tarkik_language::LanguageRegistry;
use tarkik_parser::TarkikParser;

use crate::types::{AnalysisReport, OptimizationSuggestion};
use crate::visitor::AstOptimizationVisitor;

/// High-performance static code analysis engine implementing the 12 compiler optimization rules.
pub struct StaticAnalyzer {
    registry: LanguageRegistry,
    recursive_cycle_symbols: HashSet<String>,
}

impl Default for StaticAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticAnalyzer {
    /// Creates a new static analysis engine with default language grammars.
    pub fn new() -> Self {
        Self {
            registry: LanguageRegistry::new(),
            recursive_cycle_symbols: HashSet::new(),
        }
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

    /// Analyzes a single in-memory source string.
    pub fn analyze_source(&self, relative_path: &str, source: &str) -> Vec<OptimizationSuggestion> {
        let path = Path::new(relative_path);
        let adapter = match self.registry.get_for_path(path) {
            Some(a) => a,
            None => return Vec::new(),
        };

        let mut parser = match TarkikParser::new(adapter) {
            Ok(p) => p,
            Err(_) => return Vec::new(),
        };

        let parse_result = match parser.parse(source) {
            Ok(res) => res,
            Err(_) => return Vec::new(),
        };

        let mut visitor = AstOptimizationVisitor::new(
            relative_path,
            source.as_bytes(),
            &self.recursive_cycle_symbols,
        );
        visitor.visit_node(parse_result.tree.root_node());
        visitor.finish()
    }

    /// Analyzes an entire repository directory on disk and produces a unified report.
    pub fn analyze_repository(&self, repo_root: &Path) -> anyhow::Result<AnalysisReport> {
        let canonical_root = repo_root.canonicalize()?;
        validate_repo_path(&canonical_root, &canonical_root)?;

        let start = Instant::now();
        let mut total_files = 0;
        let mut total_lines = 0;
        let mut all_suggestions = Vec::new();
        let mut category_counts = HashMap::new();

        // Use Tarkik's parallel repository scanner (respects .gitignore and exclusions)
        let scanner = RepositoryScanner::new();
        let discovered_files = scanner.scan_repository(&canonical_root)?;

        for file in discovered_files {
            let path = Path::new(&file.relative_path);
            if self.registry.get_for_path(path).is_none() {
                continue;
            }

            if let Ok(source) = fs::read_to_string(&file.absolute_path) {
                total_files += 1;
                total_lines += source.lines().count();

                let suggestions = self.analyze_source(&file.relative_path, &source);
                for s in &suggestions {
                    let cat_key = s.category.to_string();
                    *category_counts.entry(cat_key).or_insert(0) += 1;
                }
                all_suggestions.extend(suggestions);
            }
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
