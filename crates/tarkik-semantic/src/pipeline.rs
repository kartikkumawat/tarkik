//! Unified, full-stack semantic ingestion pipeline.
//!
//! Unifies Phase 1 parallel filesystem discovery & BLAKE3 hashing,
//! Phase 2 multi-core Tree-sitter parsing & declaration extraction, and
//! Phase 3 lexical scope trees, symbol table indexing, and reference resolution.

use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rayon::prelude::*;
use tarkik_core::{ColdStringTable, Confidence, FileId, RevisionId, StringInterner};
use tarkik_filesystem::{ContentHasher, RepositoryScanner, ScannerConfig};
use tarkik_language::{ImportInfo, LanguageRegistry, SupportedLanguage};
use tarkik_parser::{count_source_lines, ParserPool};

use crate::analyzer::{
    collect_ecmascript_reexports, is_ecmascript_language, SemanticAnalyzer, SemanticFileSummary,
};
use crate::error::{SemanticError, SemanticResult};
use crate::js_paths::JsPathAliasConfig;
use crate::oop::{extract_oop_relations, OopRelation};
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
    /// Extracted OOP, trait, interface, and embedding relationships.
    pub oop_relations: Vec<OopRelation>,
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
    /// Subset of `unresolved_references` attributed to explicit external bare-package imports.
    pub external_references: usize,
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

    /// In-repo applicable references (`total_references - external_references`).
    #[inline]
    pub fn internal_applicable_references(&self) -> usize {
        self.total_references
            .saturating_sub(self.external_references)
    }

    /// In-repo unresolved references excluding explicit external bare-package imports.
    #[inline]
    pub fn internal_unresolved_references(&self) -> usize {
        self.unresolved_references
            .saturating_sub(self.external_references)
    }

    /// Strict in-repo resolution rate (`confirmed / internal_applicable`).
    pub fn internal_strict_resolution_rate(&self) -> f32 {
        let denom = self.internal_applicable_references();
        if denom == 0 {
            1.0
        } else {
            self.confirmed_references as f32 / denom as f32
        }
    }

    /// Inclusive in-repo resolution rate (`(confirmed + inferred) / internal_applicable`).
    pub fn internal_resolution_rate(&self) -> f32 {
        let denom = self.internal_applicable_references();
        if denom == 0 {
            1.0
        } else {
            (self.confirmed_references + self.inferred_references) as f32 / denom as f32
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

/// Raw changed/added source file collected during incremental repository discovery.
#[derive(Debug)]
pub struct DirtySourceFile {
    /// Normalized repository-relative path.
    pub relative_path: String,
    /// BLAKE3 revision hash.
    pub revision: RevisionId,
    /// Detected language.
    pub language: SupportedLanguage,
    /// File size in bytes.
    pub size_bytes: u64,
    /// Raw UTF-8 validated source bytes.
    pub bytes: Vec<u8>,
}

/// Output of fast hash-based incremental repository discovery against persisted hashes.
#[derive(Debug)]
pub struct IncrementalDiscovery {
    /// Total files visited by the scanner.
    pub total_scanned_files: usize,
    /// All active supported-language relative paths currently present on disk.
    pub active_supported_paths: Vec<String>,
    /// Files whose content hash differs from persisted state or that are newly added.
    pub dirty_files: Vec<DirtySourceFile>,
    /// Number of supported-language files whose content hash matched persisted state.
    pub unchanged_files: usize,
    /// Elapsed wall time for discovery + hashing.
    pub scan_duration: Duration,
}

/// Output of parsing and cross-file resolving dirty files during an incremental delta sync.
#[derive(Debug)]
pub struct DirtyProcessResult {
    /// Processed dirty file reports.
    pub reports: Vec<ProcessedFileReport>,
    /// Symbol IDs from modified files that were removed during re-analysis.
    pub deleted_symbol_ids: Vec<tarkik_core::SymbolId>,
    /// Time spent parsing dirty files.
    pub parse_duration: Duration,
    /// Time spent resolving references in dirty files.
    pub resolution_duration: Duration,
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

    /// Ensures newly allocated `FileId`s start at least at `next_min`.
    pub fn ensure_file_id_at_least(&self, next_min: u32) {
        let _ = self.file_id_counter.fetch_max(next_min, Ordering::Relaxed);
    }

    /// Allocates the next monotonic `FileId`.
    pub fn allocate_file_id(&self) -> FileId {
        FileId::new(self.file_id_counter.fetch_add(1, Ordering::Relaxed))
    }

    fn next_file_id(&self) -> FileId {
        self.allocate_file_id()
    }

    /// Discovers supported files on disk and compares BLAKE3 content hashes against
    /// `existing_hashes`, buffering raw bytes ONLY for added or modified files.
    pub fn discover_incremental_changes(
        &self,
        repo_root: &Path,
        existing_hashes: &std::collections::HashMap<String, String>,
    ) -> SemanticResult<IncrementalDiscovery> {
        if !repo_root.is_dir() {
            return Err(SemanticError::ResolutionError(format!(
                "Repository root '{}' is not a valid directory",
                repo_root.display()
            )));
        }

        let scan_start = Instant::now();
        let active_paths = Mutex::new(Vec::new());
        let dirty_files = Mutex::new(Vec::new());
        let unchanged = std::sync::atomic::AtomicUsize::new(0);

        let total_scanned = self
            .scanner
            .scan_and_process_streaming_with_arena(repo_root, |discovered, bytes, _arena| {
                let Some(adapter) = self.registry.get_for_path(&discovered.absolute_path) else {
                    return;
                };
                if ContentHasher::validate_utf8(bytes).is_err() {
                    return;
                }
                let hash_hex = discovered.revision.as_str();
                active_paths.lock().push(discovered.relative_path.clone());

                if existing_hashes
                    .get(&discovered.relative_path)
                    .map(String::as_str)
                    == Some(hash_hex)
                {
                    unchanged.fetch_add(1, Ordering::Relaxed);
                } else {
                    dirty_files.lock().push(DirtySourceFile {
                        relative_path: discovered.relative_path,
                        revision: discovered.revision,
                        language: adapter.language(),
                        size_bytes: discovered.size_bytes,
                        bytes: bytes.to_vec(),
                    });
                }
            })
            .map_err(|e| SemanticError::ResolutionError(e.to_string()))?;

        Ok(IncrementalDiscovery {
            total_scanned_files: total_scanned,
            active_supported_paths: active_paths.into_inner(),
            dirty_files: dirty_files.into_inner(),
            unchanged_files: unchanged.load(Ordering::Relaxed),
            scan_duration: scan_start.elapsed(),
        })
    }

    /// Parses and analyzes a batch of dirty source files against a seeded [`SymbolTable`],
    /// preserving matched `SymbolId`s and resolving references across the repository.
    pub fn process_dirty_files(
        &self,
        dirty: Vec<(FileId, DirtySourceFile, Vec<crate::SymbolRecord>)>,
    ) -> DirtyProcessResult {
        let parse_start = Instant::now();
        let reports_mutex = Mutex::new(Vec::with_capacity(dirty.len()));
        let deleted_syms_mutex = Mutex::new(Vec::new());

        dirty
            .into_par_iter()
            .for_each(|(file_id, src, existing_syms)| {
                let Ok(source_str) = std::str::from_utf8(&src.bytes) else {
                    return;
                };
                let Ok(parsed) = self.pool.parse_source(src.language, source_str) else {
                    return;
                };
                let line_count = count_source_lines(source_str);
                if let Ok(semantic) = self.analyzer.analyze_file_incremental_symbols_only(
                    file_id,
                    &parsed,
                    &src.bytes,
                    &existing_syms,
                ) {
                    let mut kept = std::collections::HashSet::with_capacity(semantic.symbols.len());
                    for s in &semantic.symbols {
                        kept.insert(s.id);
                    }
                    {
                        let mut del_guard = deleted_syms_mutex.lock();
                        for old in &existing_syms {
                            if !kept.contains(&old.id) {
                                del_guard.push(old.id);
                            }
                        }
                    }
                    let mut imports = parsed.imports;
                    if is_ecmascript_language(src.language) {
                        imports.extend(collect_ecmascript_reexports(
                            &parsed.tree.root_node(),
                            &src.bytes,
                        ));
                    }
                    let oop_relations = extract_oop_relations(
                        src.language,
                        parsed.tree.root_node(),
                        source_str.as_bytes(),
                    );
                    reports_mutex.lock().push(ProcessedFileReport {
                        relative_path: src.relative_path,
                        revision: src.revision,
                        language: src.language,
                        size_bytes: src.size_bytes,
                        line_count,
                        semantic,
                        imports,
                        oop_relations,
                        syntax_errors_count: parsed.syntax_errors.len(),
                    });
                }
            });

        let parse_duration = parse_start.elapsed();
        let mut reports = reports_mutex.into_inner();
        reports.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

        let res_start = Instant::now();
        let name_index = self.symbol_table.build_name_index();
        let resolver = ReferenceResolver::with_index(&self.symbol_table, &name_index);
        let interner = &self.interner;

        reports.par_iter_mut().for_each(|file_report| {
            resolver.resolve_all(
                &mut file_report.semantic.references,
                &file_report.semantic.scope_tree,
                &file_report.imports,
                interner,
            );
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
            file_report.semantic.scope_tree = Default::default();
        });
        let resolution_duration = res_start.elapsed();

        DirtyProcessResult {
            reports,
            deleted_symbol_ids: deleted_syms_mutex.into_inner(),
            parse_duration,
            resolution_duration,
        }
    }

    /// Freezes all interned strings into a versioned `cold_<rev>.bin` table in `cold_dir`,
    /// memory-maps it, remaps `SymbolTable` string IDs to the cold tier, swaps the new
    /// `ColdStringTable` into `StringInterner` (marking any prior generation superseded),
    /// and evicts cold symbol metadata (`signature`, `docstring`, full `Span`).
    pub fn freeze_and_evict_cold(
        &mut self,
        cold_dir: &Path,
        revision: impl fmt::Display,
    ) -> std::io::Result<Arc<ColdStringTable>> {
        let cold_bytes = self.interner.freeze_cold_bytes();
        let cold_path = ColdStringTable::write_versioned_file(cold_dir, revision, &cold_bytes)?;
        let cold_table = Arc::new(ColdStringTable::from_file(&cold_path)?);
        let new_interner = Arc::new(StringInterner::with_cold_table(Arc::clone(&cold_table)));

        // Remap hot/old StringIds in SymbolTable to the new lexicographical ColdStringTable IDs
        // before dropping/swapping the old interner.
        self.symbol_table.remap_string_ids(|old_id| {
            let s = self.interner.resolve_cow(old_id)?;
            new_interner.lookup(s.as_ref())
        });

        // Swap the cold table into the active interner, marking any prior generation superseded.
        if let Some(old_cold) = self.interner.cold_table() {
            old_cold.mark_superseded();
        }
        if let Some(interner_mut) = Arc::get_mut(&mut self.interner) {
            interner_mut.swap_cold_table(Arc::clone(&cold_table));
        } else {
            self.interner = Arc::clone(&new_interner);
            self.analyzer = Arc::new(SemanticAnalyzer::new(
                Arc::clone(&self.symbol_table),
                new_interner,
            ));
        }

        self.symbol_table.evict_cold_metadata();
        Ok(cold_table)
    }

    /// Executes end-to-end multi-phase ingestion on a target repository root path.
    ///
    /// Pipeline Flow:
    /// 1. Phase 1 + Phase 2 + Phase 3.1: `scan_and_process_streaming_with_arena` reads each file
    ///    once into a thread-local `Vec<u8>`, hashes with BLAKE3, and streams `(DiscoveredFile, &[u8], &Bump)`
    ///    directly to Tree-sitter parsing and `SymbolTable` registration (peak RAM `O(workers)`).
    /// 2. Phase 3.2: Parallel Rayon workers resolve all cross-file references across the repository.
    pub fn ingest_repository(&self, repo_root: &Path) -> SemanticResult<SemanticIngestionSummary> {
        if !repo_root.is_dir() {
            return Err(SemanticError::ResolutionError(format!(
                "Repository root '{}' is not a valid directory",
                repo_root.display()
            )));
        }

        let total_start = Instant::now();
        let parse_start = Instant::now();
        let shared_results = Mutex::new(Vec::new());
        let shared_default_exports: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

        let total_scanned = self
            .scanner
            .scan_and_process_streaming_with_arena(repo_root, |discovered, bytes, _arena| {
                let Some(adapter) = self.registry.get_for_path(&discovered.absolute_path) else {
                    return;
                };
                let lang = adapter.language();
                let Ok(source) = ContentHasher::validate_utf8(bytes) else {
                    return;
                };
                let Ok(parsed) = self.pool.parse_source(lang, source) else {
                    return;
                };

                let line_count = count_source_lines(source);
                let file_id = self.next_file_id();

                if let Ok(semantic) = self
                    .analyzer
                    .analyze_file_symbols_only(file_id, &parsed, bytes)
                {
                    let mut imports = parsed.imports;
                    if is_ecmascript_language(lang) {
                        let root_node = parsed.tree.root_node();
                        imports.extend(collect_ecmascript_reexports(&root_node, bytes));
                        if let Some(def_name) = find_js_default_export_name(&root_node, bytes) {
                            shared_default_exports
                                .lock()
                                .push((discovered.relative_path.clone(), def_name));
                        }
                    }
                    let oop_relations =
                        extract_oop_relations(lang, parsed.tree.root_node(), source.as_bytes());
                    let report = ProcessedFileReport {
                        relative_path: discovered.relative_path,
                        revision: discovered.revision,
                        language: lang,
                        size_bytes: discovered.size_bytes,
                        line_count,
                        semantic,
                        imports,
                        oop_relations,
                        syntax_errors_count: parsed.syntax_errors.len(),
                    };
                    shared_results.lock().push(report);
                }
            })
            .map_err(|e| SemanticError::ResolutionError(e.to_string()))?;

        let scan_parse_duration = parse_start.elapsed();
        let scan_duration = scan_parse_duration;
        let parse_duration = scan_parse_duration;
        let mut processed_files = shared_results.into_inner();
        let default_exports = shared_default_exports.into_inner();

        // Sort deterministically by relative path
        let sort_start = Instant::now();
        processed_files.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

        // Load tsconfig/jsconfig aliases once and normalize ECMAScript import specifiers
        // (named, default, namespace, `#imports`, conditional `exports`, extension sub)
        // so downstream resolution, graphs, impact, and dead-code all share resolved paths.
        let js_paths = JsPathAliasConfig::load(repo_root);
        let has_ecmascript = processed_files
            .iter()
            .any(|r| is_ecmascript_language(r.language));
        if has_ecmascript {
            let mut known_norm_paths: std::collections::HashMap<String, String> =
                std::collections::HashMap::with_capacity(processed_files.len());
            for report in &processed_files {
                if !report.relative_path.is_empty() {
                    known_norm_paths.insert(
                        report.relative_path.replace('\\', "/").to_ascii_lowercase(),
                        report.relative_path.clone(),
                    );
                }
            }
            for report in &mut processed_files {
                if !is_ecmascript_language(report.language) {
                    continue;
                }
                for imp in &mut report.imports {
                    if let Some(resolved_rel) = js_paths.resolve_module_specifier(
                        &report.relative_path,
                        &imp.module_path,
                        &known_norm_paths,
                    ) {
                        imp.module_path = resolved_rel;
                    }
                }
            }
        }

        if !default_exports.is_empty() {
            let mut by_stem: std::collections::HashMap<String, String> =
                std::collections::HashMap::with_capacity(default_exports.len() * 2);
            for (rel, name) in default_exports {
                let stem = strip_js_extension(&rel);
                if let Some(dir_stem) = stem.strip_suffix("/index") {
                    by_stem
                        .entry(dir_stem.to_string())
                        .or_insert_with(|| name.clone());
                }
                by_stem.insert(stem, name);
            }
            for report in &mut processed_files {
                if !is_ecmascript_language(report.language) {
                    continue;
                }
                for imp in &mut report.imports {
                    if imp.is_glob || imp.imported_symbols.len() != 1 {
                        continue;
                    }
                    let target_stems = if imp.module_path.starts_with("./")
                        || imp.module_path.starts_with("../")
                    {
                        vec![resolve_relative_js_stem(
                            &report.relative_path,
                            &imp.module_path,
                        )]
                    } else {
                        let norm = strip_js_extension(&imp.module_path);
                        let mut stems = vec![norm];
                        if !js_paths.is_empty() {
                            stems.extend(
                                js_paths.resolve_to_stem(&report.relative_path, &imp.module_path),
                            );
                        }
                        stems
                    };
                    if let Some(orig_name) = target_stems.iter().find_map(|s| by_stem.get(s)) {
                        let local = &imp.imported_symbols[0];
                        if local != orig_name && !imp.symbol_aliases.iter().any(|(l, _)| l == local)
                        {
                            imp.symbol_aliases.push((local.clone(), orig_name.clone()));
                        }
                    }
                }
            }
        }
        let sort_duration = sort_start.elapsed();

        // Phase 3.2: Parallel Cross-File Reference Resolution using ephemeral sorted name index
        let idx_start = Instant::now();
        let file_ranks: std::collections::HashMap<u32, usize> = processed_files
            .iter()
            .enumerate()
            .map(|(rank, report)| (report.semantic.file_id.as_u32(), rank))
            .collect();
        let name_index = self
            .symbol_table
            .build_name_index_with_file_ranks(&file_ranks);
        let name_index_duration = idx_start.elapsed();

        let res_start = Instant::now();
        let resolver = ReferenceResolver::with_index(&self.symbol_table, &name_index);
        let interner = &self.interner;

        processed_files.par_iter_mut().for_each(|file_report| {
            resolver.resolve_all(
                &mut file_report.semantic.references,
                &file_report.semantic.scope_tree,
                &file_report.imports,
                interner,
            );

            let external_names =
                collect_external_import_names(file_report.language, &file_report.imports);

            // Re-tabulate metrics post-resolution
            let mut conf = 0;
            let mut inf = 0;
            let mut unres = 0;
            let mut ext = 0;

            for r in &file_report.semantic.references {
                match r.confidence {
                    Confidence::Confirmed => conf += 1,
                    Confidence::Inferred => inf += 1,
                    Confidence::Unresolved => {
                        unres += 1;
                        if !external_names.is_empty() {
                            if let Some(name) = interner.resolve_cow(r.name) {
                                if external_names.contains(name.as_ref()) {
                                    ext += 1;
                                }
                            }
                        }
                    }
                }
            }

            file_report.semantic.confirmed_references = conf;
            file_report.semantic.inferred_references = inf;
            file_report.semantic.unresolved_references = unres;
            file_report.semantic.external_references = ext;
        });

        let resolution_duration = res_start.elapsed();

        // Compute aggregate metrics
        let agg_start = Instant::now();
        let source_files_analyzed = processed_files.len();
        let mut total_source_lines = 0;
        let mut total_source_bytes = 0;
        let mut total_scopes_created = 0;
        let mut total_references = 0;
        let mut confirmed_references = 0;
        let mut inferred_references = 0;
        let mut unresolved_references = 0;
        let mut external_references = 0;
        let mut total_syntax_errors = 0;

        for f in &processed_files {
            total_source_lines += f.line_count;
            total_source_bytes += f.size_bytes;
            total_scopes_created += f.semantic.scope_tree.len();
            total_references += f.semantic.references.len();
            confirmed_references += f.semantic.confirmed_references;
            inferred_references += f.semantic.inferred_references;
            unresolved_references += f.semantic.unresolved_references;
            external_references += f.semantic.external_references;
            total_syntax_errors += f.syntax_errors_count;
        }

        // Drop ephemeral scope tree structures across all processed files now that
        // references are resolved and aggregated metrics have been computed.
        // This frees massive heap memory on large projects.
        for f in &mut processed_files {
            f.semantic.scope_tree = Default::default();
        }
        let aggregate_duration = agg_start.elapsed();
        let total_duration = total_start.elapsed();

        if std::env::var_os("TARKIK_PHASE_TIMINGS").is_some_and(|v| v == "1") {
            eprintln!(
                "[tarkik-ingest] files={} scan_parse={:.2}ms sort={:.2}ms name_index={:.2}ms resolution={:.2}ms aggregate={:.2}ms total={:.2}ms",
                source_files_analyzed,
                scan_parse_duration.as_secs_f64() * 1000.0,
                sort_duration.as_secs_f64() * 1000.0,
                name_index_duration.as_secs_f64() * 1000.0,
                resolution_duration.as_secs_f64() * 1000.0,
                aggregate_duration.as_secs_f64() * 1000.0,
                total_duration.as_secs_f64() * 1000.0,
            );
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
            external_references,
            total_syntax_errors,
            files: processed_files,
            scan_duration,
            parse_duration,
            resolution_duration,
            total_duration,
        })
    }
}

/// Collects local symbol names explicitly imported from external bare packages in JS/TS/TSX.
///
/// Relative paths (`./`, `../`), root-absolute paths (`/`), and common in-repo alias prefixes
/// (`@/`, `~/`) are intentionally excluded so only genuine external package imports are tagged.
fn collect_external_import_names(
    lang: tarkik_language::SupportedLanguage,
    imports: &[tarkik_language::ImportInfo],
) -> std::collections::HashSet<&str> {
    let mut out = std::collections::HashSet::new();
    if !is_ecmascript_language(lang) {
        return out;
    }
    for imp in imports {
        let p = imp.module_path.as_str();
        let is_internal = p.is_empty()
            || p.starts_with("./")
            || p.starts_with("../")
            || p.starts_with('/')
            || p.starts_with("@/")
            || p.starts_with("~/")
            || p == "."
            || p == "..";
        if is_internal {
            continue;
        }
        if let Some(ref alias) = imp.alias {
            out.insert(alias.as_str());
        }
        for sym in &imp.imported_symbols {
            out.insert(sym.as_str());
        }
        for (local, _) in &imp.symbol_aliases {
            out.insert(local.as_str());
        }
    }
    out
}

/// Finds the identifier name of a top-level JS/TS default export:
/// `export default config;`, `export default function App() {}`, or `export default class Client {}`.
fn find_js_default_export_name(root: &tree_sitter::Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        let mut has_default = false;
        let mut cc = child.walk();
        for ch in child.children(&mut cc) {
            if ch.kind() == "default" {
                has_default = true;
                break;
            }
        }
        if !has_default {
            continue;
        }
        if let Some(value) = child.child_by_field_name("value") {
            if value.kind() == "identifier" {
                if let Ok(text) = value.utf8_text(source) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
        if let Some(decl) = child.child_by_field_name("declaration") {
            if let Some(name_node) = decl.child_by_field_name("name") {
                if let Ok(text) = name_node.utf8_text(source) {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

fn strip_js_extension(path: &str) -> String {
    let norm = path.replace('\\', "/");
    for ext in [".tsx", ".ts", ".jsx", ".js", ".mjs", ".cjs", ".mts", ".cts"] {
        if let Some(stripped) = norm.strip_suffix(ext) {
            return stripped.to_string();
        }
    }
    norm
}

fn resolve_relative_js_stem(from_rel: &str, import_spec: &str) -> String {
    let norm_from = from_rel.replace('\\', "/");
    let mut parts: Vec<&str> = match norm_from.rsplit_once('/') {
        Some((dir, _)) => dir.split('/').filter(|s| !s.is_empty()).collect(),
        None => Vec::new(),
    };
    let norm_spec = import_spec.replace('\\', "/");
    for seg in norm_spec.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    strip_js_extension(&parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_pipeline_streaming_ingest_and_cold_freeze_evict() {
        let dir = tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("lib.rs"),
            "/// Computes sum.\npub fn compute_sum(a: i32, b: i32) -> i32 { a + b }\n",
        )
        .expect("write");

        let registry = Arc::new(LanguageRegistry::new());
        let mut pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(dir.path()).expect("ingest");
        assert_eq!(summary.source_files_analyzed, 1);
        assert!(!pipeline.symbol_table().is_empty());
        assert!(pipeline.symbol_table().cold_extras_len() >= 1);

        let cold_dir = dir.path().join(".tarkik");
        let cold_v1 = pipeline
            .freeze_and_evict_cold(&cold_dir, 1)
            .expect("freeze v1");
        assert!(cold_dir.join("cold_1.bin").exists());
        assert_eq!(pipeline.symbol_table().cold_extras_len(), 0);

        // Verify SymbolHotRecord string IDs were remapped to the cold table
        let mut found = false;
        pipeline.symbol_table().for_each_hot(|hot| {
            assert!(hot.name_id().is_cold());
            if pipeline.interner().resolve_cow(hot.name_id()).as_deref() == Some("compute_sum") {
                found = true;
            }
        });
        assert!(found);
        assert!(cold_v1.binary_search("compute_sum").is_some());

        // Freeze a second generation and verify the first is marked superseded
        let _cold_v2 = pipeline
            .freeze_and_evict_cold(&cold_dir, 2)
            .expect("freeze v2");
        assert!(cold_v1.is_superseded());
        assert!(cold_dir.join("cold_2.bin").exists());
    }

    #[test]
    fn test_external_ref_classification_and_denominator_reconciliation() {
        let registry = Arc::new(LanguageRegistry::new());
        if registry
            .get(tarkik_language::SupportedLanguage::Tsx)
            .is_none()
        {
            return;
        }
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("src")).expect("mkdir");
        std::fs::write(
            dir.path().join("src/Button.tsx"),
            "export function Button() { return <button />; }\n",
        )
        .expect("write Button");
        std::fs::write(
            dir.path().join("src/App.tsx"),
            r#"import React, { useState as useLocalState } from 'react';
import { createBrowserRouter } from 'react-router-dom';
import { Button } from './Button';

export function App() {
    const [count] = useLocalState(0);
    createBrowserRouter([]);
    missingLocalHelper();
    return <div>{React && <Button />}</div>;
}
"#,
        )
        .expect("write App");

        let pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(dir.path()).expect("ingest");

        // External bare-package refs (React, useLocalState, createBrowserRouter) are separated.
        assert!(
            summary.external_references >= 3,
            "expected >= 3 external refs, got {}",
            summary.external_references
        );
        // Exact reconciliation invariants.
        assert_eq!(
            summary.internal_applicable_references() + summary.external_references,
            summary.total_references
        );
        assert_eq!(
            summary.confirmed_references
                + summary.inferred_references
                + summary.internal_unresolved_references()
                + summary.external_references,
            summary.total_references
        );
        // missingLocalHelper remains internally unresolved.
        assert!(summary.internal_unresolved_references() >= 1);
        // Removing external bare-package refs raises internal resolution rate above raw rate.
        assert!(summary.internal_resolution_rate() >= summary.resolution_rate());
    }

    #[test]
    fn test_issue_11_default_exported_config_and_renamed_default_import() {
        let registry = Arc::new(LanguageRegistry::new());
        if registry
            .get(tarkik_language::SupportedLanguage::JavaScript)
            .is_none()
        {
            return;
        }
        let dir = tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("src/pages")).expect("mkdir");
        std::fs::write(
            dir.path().join("src/config.js"),
            r#"const BASE_URL = "https://api.example.com";
const config = {
    API: {
        BASE_URL,
    },
};
export default config;
"#,
        )
        .expect("write config.js");
        std::fs::write(
            dir.path().join("src/apiClient.js"),
            r#"const apiClient = { get: () => {} };
export default apiClient;
"#,
        )
        .expect("write apiClient.js");
        std::fs::write(
            dir.path().join("src/pages/Home.jsx"),
            r#"import appConfig from '../config';
import http from '../apiClient';

export function Home() {
    http.get(appConfig.API.BASE_URL);
    return null;
}
"#,
        )
        .expect("write Home.jsx");

        let pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(dir.path()).expect("ingest");

        // config and apiClient are both indexed as top-level Public symbols.
        let sym_names: Vec<String> = {
            let mut v = Vec::new();
            pipeline.symbol_table().for_each_record(|r| {
                if let Some(n) = pipeline.interner().resolve(r.name) {
                    v.push(n.to_string());
                }
            });
            v
        };
        assert!(
            sym_names.iter().any(|n| n == "config"),
            "config missing: {sym_names:?}"
        );
        assert!(
            sym_names.iter().any(|n| n == "apiClient"),
            "apiClient missing: {sym_names:?}"
        );

        let home = summary
            .files
            .iter()
            .find(|f| f.relative_path.ends_with("Home.jsx"))
            .expect("Home.jsx");
        let app_config_ref = home
            .semantic
            .references
            .iter()
            .find(|r| pipeline.interner().resolve(r.name).as_deref() == Some("appConfig"))
            .expect("appConfig ref");
        assert_eq!(app_config_ref.confidence, Confidence::Confirmed);

        let http_ref = home
            .semantic
            .references
            .iter()
            .find(|r| pipeline.interner().resolve(r.name).as_deref() == Some("http"))
            .expect("http ref");
        assert_eq!(http_ref.confidence, Confidence::Confirmed);
    }

    #[test]
    fn test_full_and_incremental_ingestion_emit_identical_oop_relations() {
        let dir = tempdir().expect("tempdir");
        let src = r#"pub trait Greeter {
    fn greet(&self);
}

pub struct Bot;

impl Greeter for Bot {
    fn greet(&self) {}
}
"#;
        std::fs::write(dir.path().join("lib.rs"), src).expect("write lib.rs");

        let full_pipeline = SemanticPipeline::new(Arc::new(LanguageRegistry::new()));
        let full_summary = full_pipeline
            .ingest_repository(dir.path())
            .expect("full ingest");
        let full_oop = &full_summary.files[0].oop_relations;
        assert_eq!(full_oop.len(), 1);
        assert_eq!(full_oop[0].source_type, "Bot");
        assert_eq!(full_oop[0].target_type, "Greeter");

        let inc_pipeline = SemanticPipeline::new(Arc::new(LanguageRegistry::new()));
        let discovery = inc_pipeline
            .discover_incremental_changes(dir.path(), &std::collections::HashMap::new())
            .expect("discover");
        assert_eq!(discovery.dirty_files.len(), 1);
        let dirty_batch = discovery
            .dirty_files
            .into_iter()
            .map(|d| (inc_pipeline.allocate_file_id(), d, Vec::new()))
            .collect();
        let inc_result = inc_pipeline.process_dirty_files(dirty_batch);
        assert_eq!(inc_result.reports.len(), 1);
        assert_eq!(&inc_result.reports[0].oop_relations, full_oop);
    }
}
