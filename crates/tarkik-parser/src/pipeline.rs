//! Parallel streaming repository ingestion and parsing pipeline.
//!
//! Unifies Phase 1 parallel filesystem traversal and BLAKE3 revision hashing
//! with Phase 2 multi-core Tree-sitter parsing and AST declaration extraction.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::bounded;
use parking_lot::Mutex;
use tarkik_core::RevisionId;
use tarkik_filesystem::{DiscoveredFile, RepositoryScanner, ScannerConfig};
use tarkik_language::{ImportInfo, LanguageRegistry, SupportedLanguage};

use crate::declaration::ParsedDeclaration;
use crate::error::{ParserError, ParserResult};
use crate::pool::ParserPool;
use crate::reader::{read_and_process_bounded, MAX_FILE_BYTES};

/// Computes exact source line counts via fast byte-level newline scanning.
#[inline]
pub fn count_source_lines(source: &str) -> usize {
    count_source_lines_bytes(source.as_bytes())
}

/// Computes exact source line counts on raw source bytes via fast newline scanning.
#[inline]
pub fn count_source_lines_bytes(bytes: &[u8]) -> usize {
    if bytes.is_empty() {
        return 0;
    }
    let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
    if bytes.ends_with(b"\n") {
        newlines
    } else {
        newlines + 1
    }
}

/// Summary metadata and declarations extracted from a single parsed source file.
#[derive(Debug, Clone)]
pub struct ParsedFileSummary {
    /// Relative path within the repository root.
    pub relative_path: String,
    /// Cryptographic BLAKE3 revision hash.
    pub revision: RevisionId,
    /// Detected programming language.
    pub language: SupportedLanguage,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Total line count.
    pub line_count: usize,
    /// Declarations extracted from this file.
    pub declarations: Vec<ParsedDeclaration>,
    /// Imports discovered in this file.
    pub imports: Vec<ImportInfo>,
    /// Number of syntax errors or missing tokens.
    pub syntax_errors_count: usize,
}

/// Comprehensive report aggregating all scanned, parsed, and extracted artifacts.
#[derive(Debug, Clone)]
pub struct IngestionSummary {
    /// Total files discovered and hashed in the repository.
    pub total_scanned_files: usize,
    /// Number of source code files recognized and parsed.
    pub source_files_parsed: usize,
    /// Total declarations extracted across all files.
    pub total_declarations: usize,
    /// Total imports extracted across all files.
    pub total_imports: usize,
    /// Total syntax errors encountered.
    pub total_syntax_errors: usize,
    /// Total lines of source code analyzed.
    pub total_source_lines: usize,
    /// Total volume of parsed source code in bytes.
    pub total_source_bytes: u64,
    /// Per-file extraction results.
    pub files: Vec<ParsedFileSummary>,
    /// Duration of the streaming discovery phase.
    pub scan_duration: Duration,
    /// Duration of the concurrent parsing phase.
    pub parse_duration: Duration,
    /// Total end-to-end pipeline execution time.
    pub total_duration: Duration,
}

impl IngestionSummary {
    /// Calculates aggregate parsing throughput in lines of code per second.
    pub fn lines_per_second(&self) -> f64 {
        let secs = self.parse_duration.as_secs_f64();
        if secs > 0.0 {
            self.total_source_lines as f64 / secs
        } else {
            0.0
        }
    }

    /// Calculates aggregate parsing throughput in source files per second.
    pub fn files_per_second(&self) -> f64 {
        let secs = self.parse_duration.as_secs_f64();
        if secs > 0.0 {
            self.source_files_parsed as f64 / secs
        } else {
            0.0
        }
    }
}

/// High-performance ingestion pipeline coordinating scanning, hashing, and parsing.
pub struct IngestionPipeline {
    scanner: RepositoryScanner,
    registry: Arc<LanguageRegistry>,
    pool: Arc<ParserPool>,
}

impl IngestionPipeline {
    /// Initializes an ingestion pipeline with default scanner configurations and given language registry.
    pub fn new(registry: Arc<LanguageRegistry>) -> Self {
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        Self {
            scanner: RepositoryScanner::new(),
            registry,
            pool,
        }
    }

    /// Initializes an ingestion pipeline with custom scanner configuration.
    pub fn with_config(config: ScannerConfig, registry: Arc<LanguageRegistry>) -> Self {
        let pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        Self {
            scanner: RepositoryScanner::with_config(config),
            registry,
            pool,
        }
    }

    /// Executes end-to-end ingestion on a target repository path.
    ///
    /// Pipelined execution: starts background parallel scanning through a bounded channel
    /// while Rayon worker threads concurrently parse source files as they are discovered.
    pub fn ingest_repository(&self, repo_root: &Path) -> ParserResult<IngestionSummary> {
        if !repo_root.is_dir() {
            return Err(ParserError::ParseFailed(format!(
                "Repository root '{}' is not a valid directory",
                repo_root.display()
            )));
        }

        let total_start = Instant::now();
        let (tx, rx) = bounded::<DiscoveredFile>(512);

        let scanner = self.scanner.clone();
        let root_buf = repo_root.to_path_buf();

        let scan_start = Instant::now();
        let scan_handle =
            std::thread::spawn(move || scanner.scan_repository_streaming(&root_buf, tx));

        // Concurrently parse discovered source files as they stream from the channel
        let parse_start = Instant::now();
        let shared_results = Mutex::new(Vec::new());
        let num_workers = rayon::current_num_threads().max(1);

        rayon::scope(|s| {
            for _ in 0..num_workers {
                let rx = rx.clone();
                let shared_results = &shared_results;
                let registry = &self.registry;
                let pool = &self.pool;

                s.spawn(move |_| {
                    let mut local_batch = Vec::with_capacity(64);
                    let mut read_buf = Vec::with_capacity(64 * 1024);

                    while let Ok(discovered) = rx.recv() {
                        let full_path = repo_root.join(&discovered.relative_path);
                        if let Some(adapter) = registry.get_for_path(&full_path) {
                            let lang = adapter.language();
                            let _ = read_and_process_bounded(
                                &full_path,
                                &mut read_buf,
                                MAX_FILE_BYTES,
                                |bytes| {
                                    if let Ok(parsed) = pool.parse_bytes(lang, bytes) {
                                        let line_count = count_source_lines_bytes(bytes);
                                        let summary = ParsedFileSummary {
                                            relative_path: discovered.relative_path,
                                            revision: discovered.revision,
                                            language: lang,
                                            size_bytes: discovered.size_bytes,
                                            line_count,
                                            declarations: parsed.declarations,
                                            imports: parsed.imports,
                                            syntax_errors_count: parsed.syntax_errors.len(),
                                        };

                                        local_batch.push(summary);
                                        if local_batch.len() >= 64 {
                                            let mut guard = shared_results.lock();
                                            guard.append(&mut local_batch);
                                        }
                                    }
                                },
                            );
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
            .map_err(|_| ParserError::ParseFailed("Scanner thread panicked".to_string()))?
            .map_err(|e| ParserError::ParseFailed(e.to_string()))?;

        let scan_duration = scan_start.elapsed();
        let parse_duration = parse_start.elapsed();
        let mut parsed_files = shared_results.into_inner();

        // Sort parsed files deterministically by relative path
        parsed_files.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

        let source_files_parsed = parsed_files.len();
        let mut total_declarations = 0;
        let mut total_imports = 0;
        let mut total_syntax_errors = 0;
        let mut total_source_lines = 0;
        let mut total_source_bytes = 0;

        for f in &parsed_files {
            total_declarations += f.declarations.len();
            total_imports += f.imports.len();
            total_syntax_errors += f.syntax_errors_count;
            total_source_lines += f.line_count;
            total_source_bytes += f.size_bytes;
        }

        Ok(IngestionSummary {
            total_scanned_files: total_scanned,
            source_files_parsed,
            total_declarations,
            total_imports,
            total_syntax_errors,
            total_source_lines,
            total_source_bytes,
            files: parsed_files,
            scan_duration,
            parse_duration,
            total_duration: total_start.elapsed(),
        })
    }
}
