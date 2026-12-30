#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Main static analysis orchestrator coordinating parallel AST parsing and rule evaluation.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use rayon::prelude::*;
use tarkik_filesystem::{validate_repo_path, ContentHasher, RepositoryScanner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::ParserPool;

use crate::sql_analyzer::{DdlCatalog, SqlAnalyzer, SqlCallGraph, SqlFinding};
use crate::types::{AnalysisReport, OptimizationSuggestion};
use crate::visitor::AstOptimizationVisitor;

struct FileAnalysisInternal {
    lines: usize,
    suggestions: Vec<OptimizationSuggestion>,
    rules_applicable: bool,
}

/// Type alias for [`StaticAnalyzer`] exposed as `AnalyzerEngine`.
pub type AnalyzerEngine = StaticAnalyzer;

/// High-performance static code analysis engine implementing the 12 compiler optimization rules
/// and Schema-Aware Static SQL Analysis (`SQL-01..SQL-04`).
pub struct StaticAnalyzer {
    registry: Arc<LanguageRegistry>,
    pool: Arc<ParserPool>,
    recursive_cycle_symbols: HashSet<String>,
    sql_analyzer: SqlAnalyzer,
}

impl Default for StaticAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl StaticAnalyzer {
    /// Creates a new static analysis engine with default language grammars and parser pool.
    pub fn new() -> Self {
        Self::with_registry(Arc::new(LanguageRegistry::new()))
    }

    /// Creates a new static analysis engine using the provided [`LanguageRegistry`]
    /// so dynamically loaded grammars flow through parsing and AST analysis.
    pub fn with_registry(registry: Arc<LanguageRegistry>) -> Self {
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        Self {
            registry,
            pool,
            recursive_cycle_symbols: HashSet::new(),
            sql_analyzer: SqlAnalyzer::new(),
        }
    }

    /// Configures a pre-built [`DdlCatalog`] for schema-aware SQL analysis (`SQL-01`, `SQL-04`).
    pub fn with_ddl_catalog(mut self, catalog: DdlCatalog) -> Self {
        self.sql_analyzer = SqlAnalyzer::with_catalog(catalog);
        self
    }

    /// Returns a reference to the configured [`SqlAnalyzer`].
    pub fn sql_analyzer(&self) -> &SqlAnalyzer {
        &self.sql_analyzer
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

    /// Analyzes a single in-memory `.sql` file against the configured [`DdlCatalog`].
    pub fn analyze_sql_source(&self, relative_path: &str, sql_source: &str) -> Vec<SqlFinding> {
        self.sql_analyzer
            .analyze_sql_file(relative_path, sql_source)
    }

    /// Analyzes embedded SQL and 1-hop N+1 loop calls in a Rust or Python source file.
    pub fn analyze_sql_in_code(
        &self,
        relative_path: &str,
        source: &str,
        call_graph: Option<&SqlCallGraph<'_>>,
    ) -> Vec<SqlFinding> {
        self.sql_analyzer
            .analyze_code_file(&self.pool, relative_path, source, call_graph)
    }

    fn analyze_code_file_internal(
        &self,
        relative_path: &str,
        source: &str,
        lang: Option<SupportedLanguage>,
        sql_analyzer: Option<&SqlAnalyzer>,
    ) -> FileAnalysisInternal {
        let lines = source.lines().count();
        let Some(lang) = lang else {
            return FileAnalysisInternal {
                lines,
                suggestions: Vec::new(),
                rules_applicable: false,
            };
        };

        let rules_applicable = matches!(lang, SupportedLanguage::Rust | SupportedLanguage::Python);
        if !rules_applicable && sql_analyzer.is_none() {
            return FileAnalysisInternal {
                lines,
                suggestions: Vec::new(),
                rules_applicable: false,
            };
        }

        let mut suggestions = Vec::new();

        if rules_applicable {
            match self.pool.with_parser(lang, |parser| parser.parse(source)) {
                Ok(Ok(parse_result)) => {
                    let mut visitor = AstOptimizationVisitor::new(
                        relative_path,
                        source.as_bytes(),
                        &self.recursive_cycle_symbols,
                    );
                    visitor.visit_node(parse_result.tree.root_node());
                    suggestions = visitor.finish();
                }
                Ok(Err(err)) => {
                    tracing::warn!(
                        file = %relative_path,
                        error = %err,
                        "Failed to parse source file for optimization analysis"
                    );
                }
                Err(err) => {
                    tracing::warn!(
                        file = %relative_path,
                        error = %err,
                        "Failed to acquire parser for optimization analysis"
                    );
                }
            }
        }

        if let Some(active_sql) = sql_analyzer {
            for sql_finding in active_sql.analyze_code_file(&self.pool, relative_path, source, None)
            {
                suggestions.push(sql_finding.to_optimization_suggestion());
            }
        }

        FileAnalysisInternal {
            lines,
            suggestions,
            rules_applicable,
        }
    }

    /// Analyzes a single in-memory source string with parser reuse from the thread-safe pool.
    pub fn analyze_source(&self, relative_path: &str, source: &str) -> Vec<OptimizationSuggestion> {
        if relative_path.to_ascii_lowercase().ends_with(".sql") {
            return self
                .sql_analyzer
                .analyze_sql_file(relative_path, source)
                .into_iter()
                .map(|f| f.to_optimization_suggestion())
                .collect();
        }

        let lang = SupportedLanguage::from_path(Path::new(relative_path));
        let sql_opt = if lang
            .is_some_and(|l| matches!(l, SupportedLanguage::Rust | SupportedLanguage::Python))
            || !self.sql_analyzer.catalog().tables.is_empty()
        {
            Some(&self.sql_analyzer)
        } else {
            None
        };
        self.analyze_code_file_internal(relative_path, source, lang, sql_opt)
            .suggestions
    }

    /// Analyzes an entire repository directory on disk in parallel across CPU cores.
    pub fn analyze_repository(&self, repo_root: &Path) -> anyhow::Result<AnalysisReport> {
        let canonical_root = repo_root.canonicalize()?;
        validate_repo_path(&canonical_root, &canonical_root)?;

        let start = Instant::now();

        // Collect .sql files first when building the repository DDL catalog automatically.
        let scanner = RepositoryScanner::new();
        let sql_files_mutex = Mutex::new(Vec::<(String, String)>::new());
        let code_files_mutex = Mutex::new(Vec::<(String, String, SupportedLanguage)>::new());

        scanner.scan_and_process_streaming(&canonical_root, |file, bytes| {
            let is_sql = file.relative_path.to_ascii_lowercase().ends_with(".sql");
            let code_lang = if is_sql {
                None
            } else {
                SupportedLanguage::from_path(Path::new(&file.relative_path))
            };
            if !is_sql && code_lang.is_none() {
                return;
            }
            let Ok(source) = ContentHasher::validate_utf8(bytes) else {
                return;
            };
            if is_sql {
                if let Ok(mut guard) = sql_files_mutex.lock() {
                    guard.push((file.relative_path.clone(), source.to_string()));
                }
            } else if let Some(lang) = code_lang {
                if let Ok(mut guard) = code_files_mutex.lock() {
                    guard.push((file.relative_path.clone(), source.to_string(), lang));
                }
            }
        })?;

        let sql_files = sql_files_mutex.into_inner().unwrap_or_default();
        let code_files = code_files_mutex.into_inner().unwrap_or_default();

        let repo_sql_analyzer =
            if self.sql_analyzer.catalog().tables.is_empty() && !sql_files.is_empty() {
                Some(SqlAnalyzer::with_catalog(DdlCatalog::from_sql_files(
                    &sql_files,
                )))
            } else {
                None
            };
        let has_ddl_catalog =
            repo_sql_analyzer.is_some() || !self.sql_analyzer.catalog().tables.is_empty();
        let active_sql = repo_sql_analyzer.as_ref().unwrap_or(&self.sql_analyzer);

        let mut results: Vec<FileAnalysisInternal> =
            Vec::with_capacity(sql_files.len() + code_files.len());
        for (rel_path, source) in &sql_files {
            let line_count = source.lines().count();
            let suggestions = active_sql
                .analyze_sql_file(rel_path, source)
                .into_iter()
                .map(|f| f.to_optimization_suggestion())
                .collect();
            results.push(FileAnalysisInternal {
                lines: line_count,
                suggestions,
                rules_applicable: true,
            });
        }

        let code_results: Vec<FileAnalysisInternal> = code_files
            .par_iter()
            .map(|(rel_path, source, lang)| {
                let rules_applicable =
                    matches!(lang, SupportedLanguage::Rust | SupportedLanguage::Python);
                let sql_opt = if rules_applicable || has_ddl_catalog {
                    Some(active_sql)
                } else {
                    None
                };
                self.analyze_code_file_internal(rel_path, source, Some(*lang), sql_opt)
            })
            .collect();
        results.extend(code_results);

        let mut total_files = 0;
        let mut total_lines = 0;
        let mut optimization_applicable_files = 0;
        let mut all_suggestions = Vec::new();
        let mut category_counts = HashMap::new();

        for res in results {
            total_files += 1;
            total_lines += res.lines;
            if res.rules_applicable {
                optimization_applicable_files += 1;
            }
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
                .then_with(|| a.start_col.cmp(&b.start_col))
                .then_with(|| a.rule_id.cmp(&b.rule_id))
                .then_with(|| a.message.cmp(&b.message))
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
            optimization_applicable_files,
        })
    }
}
