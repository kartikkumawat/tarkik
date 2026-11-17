//! Unified, full-stack semantic ingestion pipeline.
//!
//! Unifies Phase 1 parallel filesystem discovery & BLAKE3 hashing,
//! Phase 2 multi-core Tree-sitter parsing & declaration extraction, and
//! Phase 3 lexical scope trees, symbol table indexing, and reference resolution.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use parking_lot::Mutex;
use rayon::prelude::*;
use tarkik_core::{Confidence, FileId, RevisionId, StringInterner};
use tarkik_filesystem::{DiscoveredFile, RepositoryScanner, ScannerConfig};
use tarkik_language::{ImportInfo, LanguageRegistry, SupportedLanguage};
use tarkik_parser::{count_source_lines, ParserPool};

use crate::analyzer::{SemanticAnalyzer, SemanticFileSummary};
use crate::error::{SemanticError, SemanticResult};
use crate::resolution::ReferenceResolver;
use crate::symbol_table::SymbolTable;

/// Summary metrics and artifacts from a single parsed and semantically analyzed file.
#[derive(Debug, Clone)]
pub struct ProcessedFileReport {
    /// Relative path within the repository root.
    pub relative_path: String,
    /// Cryptographic BLAKE3 revision hash.
    pub revision: RevisionId,
    /// Detected language.
    pub language: SupportedLanguage,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Total source lines.
    pub line_count: usize,
    /// Semantic analysis summary including scopes, symbols, and references.
    pub semantic: SemanticFileSummary,
    /// Discovered imports.
    pub imports: Vec<ImportInfo>,
    /// Syntax errors encountered during parsing.
    pub syntax_errors_count: usize,
}

/// Comprehensive report aggregating all scanned, parsed, and semantically resolved artifacts.
#[derive(Debug, Clone)]
pub struct SemanticIngestionSummary {
    /// Total files discovered and hashed in the repository.
    pub total_scanned_files: usize,
    /// Total recognized source code files parsed and analyzed.
    pub source_files_analyzed: usize,
    /// Total lines of source code analyzed.
    pub total_source_lines: usize,
    /// Total volume of analyzed source code in bytes.
    pub total_source_bytes: u64,
    /// Total authoritative symbols registered in the repository symbol table.
    pub total_symbols_indexed: usize,
    /// Total lexical scopes created across all scope trees.
    pub total_scopes_created: usize,
    /// Total syntactic references extracted across all files.
    pub total_references: usize,
    /// References resolved with strict certainty (`Confidence::Confirmed`).
    pub confirmed_references: usize,
    /// References resolved with single candidate heuristic (`Confidence::Inferred`).
    pub inferred_references: usize,
    /// References unresolved due to missing target or external library (`Confidence::Unresolved`).
    pub unresolved_references: usize,
    /// Total syntax errors encountered across all files.
    pub total_syntax_errors: usize,
    /// Per-file processed results.
    pub files: Vec<ProcessedFileReport>,
    /// Duration of the streaming discovery phase.
    pub scan_duration: Duration,
    /// Duration of concurrent AST parsing and symbol registration.
    pub parse_duration: Duration,
    /// Duration of concurrent cross-file reference resolution.
    pub resolution_duration: Duration,
    /// Total end-to-end execution time.
    pub total_duration: Duration,
}

impl SemanticIngestionSummary {
    /// Computes overall reference resolution rate (percentage of references resolved).
    pub fn resolution_rate(&self) -> f32 {
        if self.total_references == 0 {
            1.0
        } else {
            (self.confirmed_references + self.inferred_references) as f32
                / self.total_references as f32
        }
    }

    /// Computes aggregate line throughput across the full pipeline.
    pub fn lines_per_second(&self) -> f64 {
        let secs = self.total_duration.as_secs_f64();
        if secs > 0.0 {
            self.total_source_lines as f64 / secs
        } else {
            0.0
        }
    }

    /// Computes aggregate file throughput across the full pipeline.
    pub fn files_per_second(&self) -> f64 {
        let secs = self.total_duration.as_secs_f64();
        if secs > 0.0 {
            self.source_files_analyzed as f64 / secs
        } else {
            0.0
        }
    }
}

/// Unified, three-phase semantic ingestion pipeline.
pub struct SemanticPipeline {
    scanner: RepositoryScanner,
    registry: Arc<LanguageRegistry>,
    pool: Arc<ParserPool>,
    interner: Arc<StringInterner>,
    symbol_table: Arc<SymbolTable>,
    analyzer: Arc<SemanticAnalyzer>,
    file_id_counter: AtomicU32,
}

impl SemanticPipeline {
    /// Initializes a new `SemanticPipeline` with default configurations.
    pub fn new(registry: Arc<LanguageRegistry>) -> Self {
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        let analyzer = Arc::new(SemanticAnalyzer::new(
            Arc::clone(&symbol_table),
            Arc::clone(&interner),
        ));

        Self {
            scanner: RepositoryScanner::new(),
            registry,
            pool,
            interner,
            symbol_table,
            analyzer,
            file_id_counter: AtomicU32::new(1),
        }
    }

    /// Initializes a `SemanticPipeline` with custom scanner configurations.
    pub fn with_config(config: ScannerConfig, registry: Arc<LanguageRegistry>) -> Self {
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        let analyzer = Arc::new(SemanticAnalyzer::new(
            Arc::clone(&symbol_table),
            Arc::clone(&interner),
        ));

        Self {
            scanner: RepositoryScanner::with_config(config),
            registry,
            pool,
            interner,
            symbol_table,
            analyzer,
            file_id_counter: AtomicU32::new(1),
        }
    }

    /// Returns a reference to the global `SymbolTable`.
    pub fn symbol_table(&self) -> &SymbolTable {
        &self.symbol_table
    }

    /// Returns a reference to the global `StringInterner`.
    pub fn interner(&self) -> &StringInterner {
        &self.interner
    }

    fn next_file_id(&self) -> FileId {
        FileId::new(self.file_id_counter.fetch_add(1, Ordering::Relaxed))
    }

    /// Executes end-to-end multi-phase ingestion on a target repository root path.
    ///
    /// Pipeline Flow:
    /// 1. Phase 1 background file scanner streams discovered files into a bounded channel.
    /// 2. Phase 2 & 3.1: Rayon workers concurrently parse ASTs and register symbols in `SymbolTable`.
    /// 3. Phase 3.2: Parallel Rayon workers resolve all cross-file references across the repository.
    pub fn ingest_repository(&self, repo_root: &Path) -> SemanticResult<SemanticIngestionSummary> {
        if !repo_root.is_dir() {
            return Err(SemanticError::ResolutionError(format!(
                "Repository root '{}' is not a valid directory",
                repo_root.display()
            )));
        }

        let total_start = Instant::now();
        let (tx, rx) = bounded::<DiscoveredFile>(512);

        let scanner = self.scanner.clone();
        let root_buf = repo_root.to_path_buf();

        // Phase 1: Background streaming scanner
        let scan_start = Instant::now();
        let scan_handle =
            std::thread::spawn(move || scanner.scan_repository_streaming(&root_buf, tx));

        // Phase 2 + Phase 3.1: Concurrent Streaming Parse & Symbol Registration
        let parse_start = Instant::now();
        let shared_results = Mutex::new(Vec::new());
        let num_workers = rayon::current_num_threads().max(1);

        rayon::scope(|s| {
            for _ in 0..num_workers {
                let rx = rx.clone();
                let shared_results = &shared_results;
                let registry = &self.registry;
                let pool = &self.pool;
                let analyzer = &self.analyzer;

                s.spawn(move |_| {
                    let mut local_batch = Vec::with_capacity(64);

                    while let Ok(discovered) = rx.recv() {
                        let full_path = repo_root.join(&discovered.relative_path);
                        if let Some(adapter) = registry.get_for_path(&full_path) {
                            let lang = adapter.language();

                            // Read source with pre-allocated capacity
                            if let Ok(source) = fs::read_to_string(&full_path) {
                                if let Ok(parsed) = pool.parse_source(lang, &source) {
                                    let line_count = count_source_lines(&source);
                                    let file_id = self.next_file_id();

                                    // Build scope tree, register symbols, and extract AST references
                                    if let Ok(semantic) =
                                        analyzer.analyze_file(file_id, &parsed, source.as_bytes())
                                    {
                                        let report = ProcessedFileReport {
                                            relative_path: discovered.relative_path,
                                            revision: discovered.revision,
                                            language: lang,
                                            size_bytes: discovered.size_bytes,
                                            line_count,
                                            semantic,
                                            imports: parsed.imports,
                                            syntax_errors_count: parsed.syntax_errors.len(),
                                        };

                                        local_batch.push(report);
                                        if local_batch.len() >= 64 {
                                            let mut guard = shared_results.lock();
                                            guard.append(&mut local_batch);
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if !local_batch.is_empty() {
                        let mut guard = shared_results.lock();
                        guard.append(&mut local_batch);
                    }
                });
            }
        });

        let total_scanned = scan_handle
            .join()
            .map_err(|_| SemanticError::ResolutionError("Scanner thread panicked".to_string()))?
            .map_err(|e| SemanticError::ResolutionError(e.to_string()))?;

        let scan_duration = scan_start.elapsed();
        let parse_duration = parse_start.elapsed();
        let mut processed_files = shared_results.into_inner();

        // Sort deterministically by relative path
        processed_files.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

        // Phase 3.2: Parallel Cross-File Reference Resolution
        let res_start = Instant::now();
        let resolver = ReferenceResolver::new(&self.symbol_table);
        let interner = &self.interner;

        processed_files.par_iter_mut().for_each(|file_report| {
            resolver.resolve_all(
                &mut file_report.semantic.references,
                &file_report.semantic.scope_tree,
                &file_report.imports,
                interner,
            );

            // Re-tabulate metrics post-resolution
            let mut conf = 0;
            let mut inf = 0;
            let mut unres = 0;

            for r in &file_report.semantic.references {
                match r.confidence {
                    Confidence::Confirmed => conf += 1,
                    Confidence::Inferred => inf += 1,
                    Confidence::Unresolved => unres += 1,
                }
            }

            file_report.semantic.confirmed_references = conf;
            file_report.semantic.inferred_references = inf;
            file_report.semantic.unresolved_references = unres;
        });

        let resolution_duration = res_start.elapsed();

        // Compute aggregate metrics
        let source_files_analyzed = processed_files.len();
        let mut total_source_lines = 0;
        let mut total_source_bytes = 0;
        let mut total_scopes_created = 0;
        let mut total_references = 0;
        let mut confirmed_references = 0;
        let mut inferred_references = 0;
        let mut unresolved_references = 0;
        let mut total_syntax_errors = 0;

        for f in &processed_files {
            total_source_lines += f.line_count;
            total_source_bytes += f.size_bytes;
            total_scopes_created += f.semantic.scope_tree.len();
            total_references += f.semantic.references.len();
            confirmed_references += f.semantic.confirmed_references;
            inferred_references += f.semantic.inferred_references;
            unresolved_references += f.semantic.unresolved_references;
            total_syntax_errors += f.syntax_errors_count;
        }

        // Drop ephemeral scope tree structures across all processed files now that
        // references are resolved and aggregated metrics have been computed.
        // This frees massive heap memory on large projects.
        for f in &mut processed_files {
            f.semantic.scope_tree = Default::default();
        }

        Ok(SemanticIngestionSummary {
            total_scanned_files: total_scanned,
            source_files_analyzed,
            total_source_lines,
            total_source_bytes,
            total_symbols_indexed: self.symbol_table.len(),
            total_scopes_created,
            total_references,
            confirmed_references,
            inferred_references,
            unresolved_references,
            total_syntax_errors,
            files: processed_files,
            scan_duration,
            parse_duration,
            resolution_duration,
            total_duration: total_start.elapsed(),
        })
    }
}
