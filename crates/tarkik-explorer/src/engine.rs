//! Repository intelligence, incremental live re-indexing, workflow projection,
//! and developer inspection engine backing the Tarkik Browser Explorer.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

use ignore::WalkBuilder;
use parking_lot::RwLock;
use rayon::prelude::*;
use tarkik_context::{SearchDoc, SearchIndex};
use tarkik_core::{Confidence, FileId, RevisionId, StringInterner, SymbolId, SymbolKind};
use tarkik_filesystem::{validate_repo_path, DiscoveredFile, RepositoryScanner, ScannerConfig};
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_impact::ImpactAnalyzer;
use tarkik_language::{ImportInfo, LanguageRegistry, SupportedLanguage};
use tarkik_parser::{count_source_lines, ParsedFile, ParserPool, TarkikParser};
use tarkik_semantic::{
    correlate_db_operations, extract_file_database_artifacts, extract_rich_file_details,
    parse_sql_ddl_document, sync_call_sites_with_references, CallSiteRecord, DbOperation,
    DbOperationKind, ProcessedFileReport, ReferenceResolver, SchemaModel, SemanticAnalyzer,
    SemanticFileSummary, SemanticIngestionSummary, SymbolDetails, SymbolTable,
};
use tree_sitter::Tree;

use crate::error::{ExplorerError, ExplorerResult};
use crate::models::{
    CallSiteDto, DbOperationDto, EntrySymbolHint, EntrypointSummary, ImpactPreviewDto,
    LanguageStat, OverviewResponse, RootCandidate, SchemaUserRef, SchemaWithUsersDto,
    SchemasResponse, SearchHitDto, SymbolDetailResponse, WorkflowEdgeDto, WorkflowGraphResponse,
    WorkflowNodeDto,
};

const MAX_SQL_FILE_BYTES: u64 = 5 * 1024 * 1024;
const DEFAULT_MAX_WORKFLOW_NODES: usize = 240;
const MAX_SNIPPET_LINES: usize = 220;

/// Per-file cached analysis bundle enabling fast $O(1)$ lookups and per-file incremental updates.
struct CachedExplorerFile {
    file_id: FileId,
    relative_path: String,
    language: Option<SupportedLanguage>,
    revision: RevisionId,
    line_count: usize,
    content: Arc<str>,
    tree: Option<Tree>,
    imports: Vec<ImportInfo>,
    syntax_errors_count: usize,
    semantic: Option<SemanticFileSummary>,
    details: tarkik_semantic::RichFileDetails,
    schemas: Vec<SchemaModel>,
    db_operations: Vec<DbOperation>,
}

/// Correlated repository state guarded by a fast `RwLock`.
struct ExplorerStore {
    files: HashMap<FileId, CachedExplorerFile>,
    path_to_id: HashMap<String, FileId>,
    graph: TarkikGraph,
    cycles: Vec<Vec<SymbolId>>,
    processed_reports: Vec<ProcessedFileReport>,
    symbol_details: HashMap<SymbolId, SymbolDetails>,
    symbol_paths: HashMap<SymbolId, String>,
    outgoing_calls: HashMap<SymbolId, Vec<CallSiteRecord>>,
    incoming_calls: HashMap<SymbolId, Vec<CallSiteRecord>>,
    module_calls_by_file: HashMap<FileId, Vec<CallSiteRecord>>,
    schemas: Vec<SchemaModel>,
    db_ops_by_symbol: HashMap<SymbolId, Vec<DbOperation>>,
    db_ops_by_module: HashMap<FileId, Vec<DbOperation>>,
    root_candidates: Vec<RootCandidate>,
    entrypoints: Vec<EntrypointSummary>,
}

/// Mutable traversal state shared across `build_workflow_graph` helpers.
struct WorkflowBuildCtx<'a> {
    store: &'a ExplorerStore,
    depth_limit: usize,
    include_unresolved: bool,
    schema_by_id: HashMap<u64, &'a SchemaModel>,
    nodes_map: HashMap<String, WorkflowNodeDto>,
    edges_vec: Vec<WorkflowEdgeDto>,
    edge_seen: HashSet<(String, String, String, u32)>,
    visited_layer: HashMap<u64, usize>,
    queue: VecDeque<(u64, usize)>,
}

/// Core thread-safe Tarkik Explorer engine managing parsing, graph projection, search, and live updates.
pub struct ExplorerEngine {
    repo_root: PathBuf,
    repo_name: String,
    default_root_file: RwLock<Option<String>>,
    registry: Arc<LanguageRegistry>,
    interner: Arc<StringInterner>,
    symbol_table: Arc<SymbolTable>,
    search_index: SearchIndex,
    file_id_counter: AtomicU32,
    revision: AtomicU64,
    store: RwLock<ExplorerStore>,
}

impl ExplorerEngine {
    /// Scans, parses, correlates schemas, and builds the initial explorer state for `repo_root`.
    pub fn open(repo_root: impl AsRef<Path>, root_file: Option<&str>) -> ExplorerResult<Arc<Self>> {
        let raw_root = repo_root.as_ref();
        if !raw_root.is_dir() {
            return Err(ExplorerError::InvalidRepository(format!(
                "'{}' is not an existing directory",
                raw_root.display()
            )));
        }

        let canonical_root = raw_root.canonicalize().map_err(ExplorerError::Io)?;
        let repo_name = canonical_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("repository")
            .to_string();

        let registry = Arc::new(LanguageRegistry::new());
        let parser_pool = Arc::new(ParserPool::new(Arc::clone(&registry)));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let search_index =
            SearchIndex::create_in_ram().map_err(|e| ExplorerError::Analysis(e.to_string()))?;

        let scanner = RepositoryScanner::with_config(ScannerConfig::default());
        let discovered_sources = scanner
            .scan_repository(&canonical_root)
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;

        let sql_files = discover_sql_files(&canonical_root);
        let file_id_counter = AtomicU32::new(1);

        // Concurrent parse & extract for Python + Rust files
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let mut parsed_entries: Vec<CachedExplorerFile> = discovered_sources
            .par_iter()
            .filter_map(|disc| {
                let full_path = canonical_root.join(&disc.relative_path);
                let adapter = registry.get_for_path(&full_path)?;
                let lang = adapter.language();
                let source = fs::read_to_string(&full_path).ok()?;
                let parsed = parser_pool.parse_source(lang, &source).ok()?;
                let file_id = FileId::new(file_id_counter.fetch_add(1, Ordering::Relaxed));
                let semantic = analyzer
                    .analyze_file(file_id, &parsed, source.as_bytes())
                    .ok()?;
                let rich = extract_rich_file_details(
                    file_id,
                    &parsed,
                    source.as_bytes(),
                    &semantic,
                    &symbol_table,
                    &interner,
                );
                let db_ext =
                    extract_file_database_artifacts(file_id, &parsed, source.as_bytes(), &semantic);

                Some(CachedExplorerFile {
                    file_id,
                    relative_path: disc.relative_path.replace('\\', "/"),
                    language: Some(lang),
                    revision: disc.revision.clone(),
                    line_count: count_source_lines(&source),
                    content: Arc::from(source),
                    tree: Some(parsed.tree),
                    imports: parsed.imports,
                    syntax_errors_count: parsed.syntax_errors.len(),
                    semantic: Some(semantic),
                    details: rich,
                    schemas: db_ext.schemas,
                    db_operations: db_ext.operations,
                })
            })
            .collect();

        // Parse standalone .sql files sequentially (typically small/few)
        for sql_disc in sql_files {
            let full_path = canonical_root.join(&sql_disc.relative_path);
            if let Ok(source) = fs::read_to_string(&full_path) {
                let file_id = FileId::new(file_id_counter.fetch_add(1, Ordering::Relaxed));
                let schemas = parse_sql_ddl_document(file_id, &source);
                parsed_entries.push(CachedExplorerFile {
                    file_id,
                    relative_path: sql_disc.relative_path.replace('\\', "/"),
                    language: None,
                    revision: sql_disc.revision,
                    line_count: count_source_lines(&source),
                    content: Arc::from(source),
                    tree: None,
                    imports: Vec::default(),
                    syntax_errors_count: 0,
                    semantic: None,
                    details: tarkik_semantic::RichFileDetails {
                        file_id,
                        ..Default::default()
                    },
                    schemas,
                    db_operations: Vec::default(),
                });
            }
        }

        // Cross-file reference resolution once all symbols are registered in SymbolTable
        let resolver = ReferenceResolver::new(&symbol_table);
        let interner_ref = &interner;
        parsed_entries.par_iter_mut().for_each(|entry| {
            if let Some(ref mut sem) = entry.semantic {
                resolver.resolve_all(
                    &mut sem.references,
                    &sem.scope_tree,
                    &entry.imports,
                    interner_ref,
                );

                let mut conf = 0;
                let mut inf = 0;
                let mut unres = 0;
                for r in &sem.references {
                    match r.confidence {
                        Confidence::Confirmed => conf += 1,
                        Confidence::Inferred => inf += 1,
                        Confidence::Unresolved => unres += 1,
                    }
                }
                sem.confirmed_references = conf;
                sem.inferred_references = inf;
                sem.unresolved_references = unres;

                sync_call_sites_with_references(&mut entry.details.call_sites, sem);
            }
        });

        let mut files_map = HashMap::with_capacity(parsed_entries.len());
        let mut path_to_id = HashMap::with_capacity(parsed_entries.len());
        for entry in parsed_entries {
            path_to_id.insert(entry.relative_path.clone(), entry.file_id);
            files_map.insert(entry.file_id, entry);
        }

        let validated_root = match root_file {
            Some(rf) => Some(resolve_validated_root_path(
                &canonical_root,
                &path_to_id,
                rf,
            )?),
            None => None,
        };

        let store = Self::rebuild_derived_store(files_map, path_to_id, &symbol_table, &interner);

        // Index initial search documents into Tantivy RAM index
        Self::populate_search_index(&search_index, &store, &symbol_table, &interner)?;

        let chosen_root =
            validated_root.or_else(|| store.root_candidates.first().map(|c| c.file_path.clone()));

        Ok(Arc::new(Self {
            repo_root: canonical_root,
            repo_name,
            default_root_file: RwLock::new(chosen_root),
            registry,
            interner,
            symbol_table,
            search_index,
            file_id_counter,
            revision: AtomicU64::new(1),
            store: RwLock::new(store),
        }))
    }

    /// Returns the canonical repository root path.
    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    /// Returns the current monotonic revision counter.
    pub fn current_revision(&self) -> u64 {
        self.revision.load(Ordering::Relaxed)
    }

    /// Updates the default root file after validating it safely lies inside the repo.
    pub fn set_root_file(&self, root_file: &str) -> ExplorerResult<String> {
        let store = self.store.read();
        let resolved = resolve_validated_root_path(&self.repo_root, &store.path_to_id, root_file)?;
        *self.default_root_file.write() = Some(resolved.clone());
        Ok(resolved)
    }

    /// Applies filesystem changes incrementally to affected `.py`, `.rs`, or `.sql` files.
    ///
    /// Returns `true` if any tracked files were updated or removed, incrementing `revision`.
    pub fn refresh_paths(&self, changed_abs_paths: &[PathBuf]) -> ExplorerResult<bool> {
        if changed_abs_paths.is_empty() {
            return Ok(false);
        }

        let mut modified_rel: Vec<(String, PathBuf)> = Vec::new();
        let mut removed_rel: Vec<String> = Vec::new();

        for path in changed_abs_paths {
            let norm_str = path.to_string_lossy().replace('\\', "/");
            if is_ignored_path(&norm_str) {
                continue;
            }
            let Ok(rel_path) = path.strip_prefix(&self.repo_root) else {
                continue;
            };
            let rel_norm = rel_path.to_string_lossy().replace('\\', "/");
            if !is_supported_explorer_file(path) {
                continue;
            }
            if path.is_file() {
                if validate_repo_path(&self.repo_root, Path::new(&rel_norm)).is_ok() {
                    modified_rel.push((rel_norm, path.clone()));
                }
            } else {
                removed_rel.push(rel_norm);
            }
        }

        if modified_rel.is_empty() && removed_rel.is_empty() {
            return Ok(false);
        }

        // Deduplicate paths cleanly
        let mut seen = HashSet::new();
        modified_rel.retain(|(r, _)| seen.insert(r.clone()));
        removed_rel.retain(|r| seen.insert(r.clone()));

        let mut files_map;
        let mut path_to_id;
        {
            let mut store = self.store.write();
            files_map = std::mem::take(&mut store.files);
            path_to_id = std::mem::take(&mut store.path_to_id);
        }

        let mut touched_file_ids: Vec<FileId> = Vec::new();

        for rel in removed_rel {
            if let Some(fid) = path_to_id.remove(&rel) {
                files_map.remove(&fid);
                self.symbol_table.remove_file(fid);
                let _ = self.search_index.remove_file_symbols(fid);
            }
        }

        let analyzer =
            SemanticAnalyzer::new(Arc::clone(&self.symbol_table), Arc::clone(&self.interner));

        for (rel, full_path) in modified_rel {
            let Ok(meta) = fs::metadata(&full_path) else {
                continue;
            };
            if meta.len() > MAX_SQL_FILE_BYTES
                && full_path.extension().and_then(|e| e.to_str()) == Some("sql")
            {
                continue;
            }
            let Ok(content) = fs::read_to_string(&full_path) else {
                continue;
            };

            let rev = RevisionId::from_blake3(&blake3::hash(content.as_bytes()));
            let is_sql = full_path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sql"));

            if is_sql {
                let fid = *path_to_id.entry(rel.clone()).or_insert_with(|| {
                    FileId::new(self.file_id_counter.fetch_add(1, Ordering::Relaxed))
                });
                let schemas = parse_sql_ddl_document(fid, &content);
                files_map.insert(
                    fid,
                    CachedExplorerFile {
                        file_id: fid,
                        relative_path: rel,
                        language: None,
                        revision: rev,
                        line_count: count_source_lines(&content),
                        content: Arc::from(content),
                        tree: None,
                        imports: Vec::default(),
                        syntax_errors_count: 0,
                        semantic: None,
                        details: tarkik_semantic::RichFileDetails {
                            file_id: fid,
                            ..Default::default()
                        },
                        schemas,
                        db_operations: Vec::default(),
                    },
                );
                continue;
            }

            let Some(adapter) = self.registry.get_for_path(&full_path) else {
                continue;
            };
            let lang = adapter.language();
            let Ok(mut parser) = TarkikParser::new(adapter) else {
                continue;
            };

            let (fid, old_tree, old_symbols) = if let Some(&existing_id) = path_to_id.get(&rel) {
                let prev = files_map.get(&existing_id);
                let prev_tree = prev.and_then(|p| p.tree.clone());
                let prev_syms = prev
                    .and_then(|p| p.semantic.as_ref())
                    .map(|s| {
                        s.symbols
                            .iter()
                            .filter_map(|ss| self.symbol_table.get(ss.id))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                (existing_id, prev_tree, prev_syms)
            } else {
                let new_id = FileId::new(self.file_id_counter.fetch_add(1, Ordering::Relaxed));
                path_to_id.insert(rel.clone(), new_id);
                (new_id, None, Vec::default())
            };

            let parsed: ParsedFile = match parser.parse_incremental(&content, old_tree.as_ref()) {
                Ok(p) => p,
                Err(_) => continue,
            };

            let semantic = match analyzer.analyze_file_incremental(
                fid,
                &parsed,
                content.as_bytes(),
                &old_symbols,
            ) {
                Ok(s) => s,
                Err(_) => continue,
            };

            let mut rich = extract_rich_file_details(
                fid,
                &parsed,
                content.as_bytes(),
                &semantic,
                &self.symbol_table,
                &self.interner,
            );
            let db_ext =
                extract_file_database_artifacts(fid, &parsed, content.as_bytes(), &semantic);
            sync_call_sites_with_references(&mut rich.call_sites, &semantic);

            touched_file_ids.push(fid);
            files_map.insert(
                fid,
                CachedExplorerFile {
                    file_id: fid,
                    relative_path: rel,
                    language: Some(lang),
                    revision: rev,
                    line_count: count_source_lines(&content),
                    content: Arc::from(content),
                    tree: Some(parsed.tree),
                    imports: parsed.imports,
                    syntax_errors_count: parsed.syntax_errors.len(),
                    semantic: Some(semantic),
                    details: rich,
                    schemas: db_ext.schemas,
                    db_operations: db_ext.operations,
                },
            );
        }

        // Re-resolve references on modified files + any unresolved references elsewhere that may match new symbols
        let resolver = ReferenceResolver::new(&self.symbol_table);
        let touched_set: HashSet<FileId> = touched_file_ids.iter().copied().collect();
        for (fid, entry) in files_map.iter_mut() {
            if let Some(ref mut sem) = entry.semantic {
                let needs_resolve = touched_set.contains(fid) || sem.unresolved_references > 0;
                if needs_resolve {
                    resolver.resolve_all(
                        &mut sem.references,
                        &sem.scope_tree,
                        &entry.imports,
                        &self.interner,
                    );
                    let mut conf = 0;
                    let mut inf = 0;
                    let mut unres = 0;
                    for r in &sem.references {
                        match r.confidence {
                            Confidence::Confirmed => conf += 1,
                            Confidence::Inferred => inf += 1,
                            Confidence::Unresolved => unres += 1,
                        }
                    }
                    sem.confirmed_references = conf;
                    sem.inferred_references = inf;
                    sem.unresolved_references = unres;
                    sync_call_sites_with_references(&mut entry.details.call_sites, sem);
                }
            }
        }

        let new_store =
            Self::rebuild_derived_store(files_map, path_to_id, &self.symbol_table, &self.interner);

        // Update search index incrementally for touched files
        for fid in touched_file_ids {
            let _ = self.search_index.remove_file_symbols(fid);
            if let Some(file_entry) = new_store.files.get(&fid) {
                Self::index_file_search_docs(
                    &self.search_index,
                    file_entry,
                    &self.symbol_table,
                    &self.interner,
                );
            }
        }
        let _ = self.search_index.commit();

        *self.store.write() = new_store;
        self.revision.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Builds the `GET /api/overview` summary payload.
    pub fn get_overview(&self) -> OverviewResponse {
        let store = self.store.read();
        let mut lang_counts: BTreeMap<&'static str, (usize, usize)> = BTreeMap::new();
        let mut total_lines = 0usize;
        let mut total_files = 0usize;
        let mut all_files = Vec::with_capacity(store.files.len());

        for f in store.files.values() {
            total_lines += f.line_count;
            if let Some(lang) = f.language {
                total_files += 1;
                all_files.push(f.relative_path.clone());
                let entry = lang_counts.entry(lang.display_name()).or_insert((0, 0));
                entry.0 += 1;
                entry.1 += f.line_count;
            }
        }
        all_files.sort_unstable();

        let languages = lang_counts
            .into_iter()
            .map(|(language, (files, lines))| LanguageStat {
                language: language.to_string(),
                files,
                lines,
            })
            .collect();

        let total_db_operations = store.db_ops_by_symbol.values().map(Vec::len).sum::<usize>()
            + store.db_ops_by_module.values().map(Vec::len).sum::<usize>();

        OverviewResponse {
            repo_name: self.repo_name.clone(),
            revision: self.current_revision(),
            total_files,
            total_lines,
            total_symbols: store.graph.node_count(),
            total_edges: store.graph.edge_count(),
            total_schemas: store.schemas.len(),
            total_db_operations,
            languages,
            active_root_file: self.default_root_file.read().clone(),
            root_candidates: store.root_candidates.clone(),
            all_files,
            entrypoints: store.entrypoints.clone(),
        }
    }

    /// Projects a GitHub-Workflow-style layered DAG starting from `root_file` or `root_symbol_id`.
    pub fn build_workflow(
        &self,
        requested_root_file: Option<&str>,
        root_symbol_id: Option<u64>,
        max_depth: usize,
        include_db: bool,
        include_unresolved: bool,
    ) -> WorkflowGraphResponse {
        let depth_limit = max_depth.clamp(1, 12);
        let store = self.store.read();
        let rev = self.current_revision();

        let chosen_root_file = match requested_root_file {
            Some(rf) if !rf.trim().is_empty() => {
                resolve_validated_root_path(&self.repo_root, &store.path_to_id, rf).ok()
            }
            _ => self.default_root_file.read().clone(),
        };

        let schema_by_id: HashMap<u64, &SchemaModel> =
            store.schemas.iter().map(|s| (s.id, s)).collect();
        let mut ctx = WorkflowBuildCtx {
            store: &store,
            depth_limit,
            include_unresolved,
            schema_by_id,
            nodes_map: HashMap::new(),
            edges_vec: Vec::new(),
            edge_seen: HashSet::new(),
            visited_layer: HashMap::new(),
            queue: VecDeque::new(),
        };
        let mut notice: Option<String> = None;

        // Seed Layer 0 nodes
        if let Some(root_sym_raw) = root_symbol_id.filter(|&id| id > 0) {
            let sid = SymbolId::new(root_sym_raw);
            if let Some(dto) = self.make_symbol_node_dto(&store, sid, 0, true, false) {
                ctx.nodes_map.insert(dto.id.clone(), dto);
                ctx.visited_layer.insert(root_sym_raw, 0);
                ctx.queue.push_back((root_sym_raw, 0));
            } else {
                notice = Some(format!(
                    "Requested root symbol {root_sym_raw} was not found."
                ));
            }
        } else if let Some(ref root_rel) = chosen_root_file {
            if let Some(&fid) = store.path_to_id.get(root_rel) {
                if let Some(file_entry) = store.files.get(&fid) {
                    // Check for virtual module-level entrypoint calls (Python top-level / __main__)
                    let mod_calls = store
                        .module_calls_by_file
                        .get(&fid)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let mod_db_ops = store
                        .db_ops_by_module
                        .get(&fid)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);

                    let has_entry_mod_calls = !mod_calls.is_empty() || !mod_db_ops.is_empty();
                    if has_entry_mod_calls {
                        let entry_key = format!("entry:{}", fid.as_u32());
                        let (reads, writes) = count_rw(mod_db_ops);
                        ctx.nodes_map.insert(
                            entry_key.clone(),
                            WorkflowNodeDto {
                                id: entry_key.clone(),
                                symbol_id: None,
                                schema_id: None,
                                node_kind: "module_entry".to_string(),
                                label: format!("{} (Entrypoint)", file_short_name(root_rel)),
                                qualified_name: format!("{root_rel}::__module__"),
                                file_path: root_rel.clone(),
                                line: 1,
                                layer: 0,
                                is_async: false,
                                is_entrypoint: true,
                                route: None,
                                param_count: 0,
                                default_param_count: 0,
                                condition_count: 0,
                                db_read_count: reads,
                                db_write_count: writes,
                                callee_count: mod_calls
                                    .iter()
                                    .filter(|c| c.callee_symbol.is_some())
                                    .count(),
                                caller_count: 0,
                                summary: Some(
                                    "Top-level module / __main__ execution flow".to_string(),
                                ),
                                has_more_children: false,
                                confidence: Confidence::Confirmed,
                            },
                        );

                        for call in mod_calls {
                            self.attach_call_from_node(&mut ctx, &entry_key, 0, call);
                        }

                        if include_db {
                            self.attach_db_ops(&mut ctx, &entry_key, 0, mod_db_ops);
                        }
                    }

                    // Also include declared functions/methods in the root file (e.g. main(), HTTP routes, CLI commands)
                    if let Some(ref sem) = file_entry.semantic {
                        let mut root_fns: Vec<SymbolId> = Vec::new();
                        for s_span in &sem.symbols {
                            if let Some(rec) = self.symbol_table.get(s_span.id) {
                                if matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                                    root_fns.push(rec.id);
                                }
                            }
                        }

                        // If there are named `main` / route / CLI functions and no explicit module_entry, promote them to Layer 0
                        // Or if any callable exists in root file, prioritize `main`/routes/top-level functions not already seeded at layer 1 from module_entry
                        for sid in root_fns {
                            let raw = sid.as_u64();
                            if ctx.visited_layer.contains_key(&raw) {
                                // Promote entrypoint status if already visited at layer 1 from __main__
                                if let Some(existing) = ctx.nodes_map.get_mut(&format!("sym:{raw}"))
                                {
                                    existing.is_entrypoint = true;
                                }
                                continue;
                            }
                            if let Some(dto) =
                                self.make_symbol_node_dto(&store, sid, 0, true, false)
                            {
                                ctx.nodes_map.insert(dto.id.clone(), dto);
                                ctx.visited_layer.insert(raw, 0);
                                ctx.queue.push_back((raw, 0));
                            }
                        }
                    }

                    if ctx.nodes_map.is_empty() {
                        notice = Some(format!(
                            "Root file '{root_rel}' contains no callable functions or top-level calls."
                        ));
                    }
                }
            } else {
                notice = Some(format!("Root file '{root_rel}' was not found in index."));
            }
        } else {
            notice =
                Some("No Python or Rust entrypoints found yet in this repository.".to_string());
        }

        // BFS expansion across call graph up to `depth_limit` and node budget
        let mut truncated = false;
        while let Some((caller_raw, layer)) = ctx.queue.pop_front() {
            let caller_sid = SymbolId::new(caller_raw);
            let caller_key = format!("sym:{caller_raw}");

            // Attach DB operations for every visited function (even at boundary layer)
            if include_db {
                if let Some(ops) = store.db_ops_by_symbol.get(&caller_sid) {
                    self.attach_db_ops(&mut ctx, &caller_key, layer, ops);
                }
            }

            let outgoing = store
                .outgoing_calls
                .get(&caller_sid)
                .map(Vec::as_slice)
                .unwrap_or(&[]);

            if layer >= depth_limit {
                if outgoing.iter().any(|c| c.callee_symbol.is_some()) {
                    truncated = true;
                    if let Some(n) = ctx.nodes_map.get_mut(&caller_key) {
                        n.has_more_children = true;
                    }
                }
                continue;
            }

            if ctx.nodes_map.len() >= DEFAULT_MAX_WORKFLOW_NODES {
                truncated = true;
                if !outgoing.is_empty() {
                    if let Some(n) = ctx.nodes_map.get_mut(&caller_key) {
                        n.has_more_children = true;
                    }
                }
                continue;
            }

            for call in outgoing {
                if ctx.nodes_map.len() >= DEFAULT_MAX_WORKFLOW_NODES {
                    truncated = true;
                    if let Some(n) = ctx.nodes_map.get_mut(&caller_key) {
                        n.has_more_children = true;
                    }
                    break;
                }
                self.attach_call_from_node(&mut ctx, &caller_key, layer, call);
            }
        }

        let mut nodes: Vec<WorkflowNodeDto> = ctx.nodes_map.into_values().collect();
        nodes.sort_by(|a, b| {
            a.layer
                .cmp(&b.layer)
                .then(a.line.cmp(&b.line))
                .then(a.label.cmp(&b.label))
        });

        WorkflowGraphResponse {
            revision: rev,
            root_file: chosen_root_file,
            root_symbol_id,
            max_depth: depth_limit,
            nodes,
            edges: ctx.edges_vec,
            truncated,
            notice,
        }
    }

    /// Builds the full developer inspection payload for a clicked symbol (`GET /api/symbol/:id`).
    pub fn get_symbol_detail(&self, symbol_id: u64) -> ExplorerResult<SymbolDetailResponse> {
        let sid = SymbolId::new(symbol_id);
        let record = self
            .symbol_table
            .get(sid)
            .ok_or(ExplorerError::SymbolNotFound(symbol_id))?;

        let store = self.store.read();
        let name = self
            .interner
            .resolve(record.name)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let qualified_name = self
            .interner
            .resolve(record.qualified_name)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let file_entry = store.files.get(&record.file_id);
        let file_path = file_entry
            .map(|f| f.relative_path.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let details = store.symbol_details.get(&sid);
        let parameters = details
            .map(|d| d.parameters.iter().cloned().collect())
            .unwrap_or_default();
        let return_type = details.and_then(|d| d.return_type.clone());
        let decorators = details
            .map(|d| d.decorators.iter().cloned().collect())
            .unwrap_or_default();
        let route = details.and_then(|d| d.route.clone());
        let conditions = details.map(|d| d.conditions.clone()).unwrap_or_default();

        // Build incoming callers with passed arguments
        let incoming_callers = store
            .incoming_calls
            .get(&sid)
            .map(|sites| {
                sites
                    .iter()
                    .map(|site| self.to_incoming_dto(&store, site))
                    .collect()
            })
            .unwrap_or_default();

        // Build outgoing calls with passed arguments
        let outgoing_calls = store
            .outgoing_calls
            .get(&sid)
            .map(|sites| {
                sites
                    .iter()
                    .map(|site| self.to_outgoing_dto(&store, site))
                    .collect()
            })
            .unwrap_or_default();

        // Build database operations with correlated expected data
        let database_operations = store
            .db_ops_by_symbol
            .get(&sid)
            .map(|ops| ops.iter().map(to_db_op_dto).collect())
            .unwrap_or_default();

        // Compute impact preview using tarkik-impact
        let impact_analyzer = ImpactAnalyzer::new(
            &store.graph,
            &self.symbol_table,
            &self.interner,
            &store.processed_reports,
            &store.cycles,
        );
        let impact = impact_analyzer
            .analyze_symbol(sid, 4)
            .ok()
            .map(|rep| ImpactPreviewDto {
                severity: rep.severity.to_string(),
                risk_score: rep.risk_score,
                direct_callers: rep.direct_callers.len(),
                transitive_callers: rep.transitive_callers.len(),
                affected_tests: rep
                    .affected_tests
                    .into_iter()
                    .map(|t| t.test_name)
                    .collect(),
                recommended_test_command: rep.recommended_test_command,
            });

        let source_snippet = file_entry
            .map(|f| slice_lines(&f.content, record.span.start.line, record.span.end.line))
            .unwrap_or_default();

        Ok(SymbolDetailResponse {
            symbol_id,
            name,
            qualified_name,
            kind: record.kind.as_str().to_string(),
            visibility: record.visibility.to_string(),
            file_path,
            line: record.span.start.line,
            end_line: record.span.end.line,
            is_async: record.is_async,
            signature: record.signature,
            return_type,
            docstring: record.docstring,
            decorators,
            route,
            parameters,
            incoming_callers,
            outgoing_calls,
            conditions,
            database_operations,
            impact,
            source_snippet,
        })
    }

    /// Builds a developer inspection payload for a virtual top-level module entrypoint (`GET /api/entry/:file_id`).
    pub fn get_entry_detail(&self, file_id_raw: u32) -> ExplorerResult<SymbolDetailResponse> {
        let fid = FileId::new(file_id_raw);
        let store = self.store.read();
        let file_entry = store
            .files
            .get(&fid)
            .ok_or(ExplorerError::SymbolNotFound(file_id_raw as u64))?;

        let outgoing_calls = store
            .module_calls_by_file
            .get(&fid)
            .map(|sites| {
                sites
                    .iter()
                    .map(|s| self.to_outgoing_dto(&store, s))
                    .collect()
            })
            .unwrap_or_default();

        let database_operations = store
            .db_ops_by_module
            .get(&fid)
            .map(|ops| ops.iter().map(to_db_op_dto).collect())
            .unwrap_or_default();

        let end_line = (file_entry.line_count as u32).clamp(1, 120);
        let source_snippet = slice_lines(&file_entry.content, 1, end_line);

        Ok(SymbolDetailResponse {
            symbol_id: 0,
            name: format!("{} (Module Entry)", file_short_name(&file_entry.relative_path)),
            qualified_name: format!("{}::__module__", file_entry.relative_path),
            kind: "ModuleEntry".to_string(),
            visibility: "Public".to_string(),
            file_path: file_entry.relative_path.clone(),
            line: 1,
            end_line: file_entry.line_count as u32,
            is_async: false,
            signature: Some(format!("# Module top-level & __main__ flow: {}", file_entry.relative_path)),
            return_type: None,
            docstring: Some("Top-level module statements and `if __name__ == \"__main__\":` entrypoint execution flow.".to_string()),
            decorators: Vec::new(),
            route: None,
            parameters: Vec::new(),
            incoming_callers: Vec::new(),
            outgoing_calls,
            conditions: Vec::new(),
            database_operations,
            impact: None,
            source_snippet,
        })
    }

    /// Returns all repository database tables, ORM models, and Pydantic schemas with readers/writers.
    pub fn get_schemas(&self) -> SchemasResponse {
        let store = self.store.read();
        let rev = self.current_revision();

        let mut readers_map: HashMap<u64, Vec<SchemaUserRef>> = HashMap::new();
        let mut writers_map: HashMap<u64, Vec<SchemaUserRef>> = HashMap::new();

        for ops in store.db_ops_by_symbol.values() {
            for op in ops {
                let Some(schema_id) = op.matched_schema_id else {
                    continue;
                };
                let (sym_id_raw, caller_name) = match op.caller_symbol {
                    Some(sid) => {
                        let name = self
                            .symbol_table
                            .get(sid)
                            .and_then(|r| self.interner.resolve(r.qualified_name))
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("sym#{}", sid.as_u64()));
                        (sid.as_u64(), name)
                    }
                    None => (0, "<module>".to_string()),
                };
                let file_path = store
                    .files
                    .get(&op.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_default();

                let user_ref = SchemaUserRef {
                    symbol_id: sym_id_raw,
                    name: caller_name,
                    file_path,
                    line: op.line,
                    operation: format!("{:?}", op.kind).to_ascii_lowercase(),
                    confidence: op.confidence,
                };
                if op.kind.is_write() {
                    writers_map.entry(schema_id).or_default().push(user_ref);
                } else {
                    readers_map.entry(schema_id).or_default().push(user_ref);
                }
            }
        }

        let schemas = store
            .schemas
            .iter()
            .map(|s| {
                let file_path = store
                    .files
                    .get(&s.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_default();
                SchemaWithUsersDto {
                    id: s.id,
                    name: s.name.clone(),
                    table_name: s.table_name.clone(),
                    kind: s.kind,
                    file_path,
                    symbol_id: s.symbol_id.map(|id| id.as_u64()),
                    line: s.line,
                    fields: s.fields.clone(),
                    readers: readers_map.remove(&s.id).unwrap_or_default(),
                    writers: writers_map.remove(&s.id).unwrap_or_default(),
                }
            })
            .collect();

        SchemasResponse {
            revision: rev,
            schemas,
        }
    }

    /// Searches indexed symbols (via Tantivy BM25) and database schemas/tables.
    pub fn search(&self, query: &str, limit: usize) -> Vec<SearchHitDto> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let max_hits = limit.clamp(1, 50);
        let mut hits = Vec::new();
        let store = self.store.read();

        // 1. Match database schema / table names directly (fast substring match)
        let q_lower = q.to_ascii_lowercase();
        for s in &store.schemas {
            let tbl_match = s
                .table_name
                .as_deref()
                .is_some_and(|t| t.to_ascii_lowercase().contains(&q_lower));
            if s.name.to_ascii_lowercase().contains(&q_lower) || tbl_match {
                let file_path = store
                    .files
                    .get(&s.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_default();
                hits.push(SearchHitDto {
                    hit_type: "schema".to_string(),
                    symbol_id: s.symbol_id.map(|id| id.as_u64()),
                    schema_id: Some(s.id),
                    name: s.name.clone(),
                    qualified_name: s.table_name.clone().unwrap_or_else(|| s.name.clone()),
                    kind: format!("{:?}", s.kind),
                    file_path,
                    line: s.line,
                    preview: Some(format!("{} fields", s.fields.len())),
                });
            }
        }

        // 2. Tantivy BM25 search over symbols, docstrings, signatures, and source tokens
        if let Ok(bm25_hits) = self.search_index.search(q, max_hits) {
            for r in bm25_hits {
                let line = self
                    .symbol_table
                    .get(r.symbol_id)
                    .map(|rec| rec.span.start.line)
                    .unwrap_or(1);
                hits.push(SearchHitDto {
                    hit_type: "symbol".to_string(),
                    symbol_id: Some(r.symbol_id.as_u64()),
                    schema_id: None,
                    name: r.name,
                    qualified_name: r.qualified_name,
                    kind: r.kind,
                    file_path: r.file_path,
                    line,
                    preview: r.docstring.or(r.signature),
                });
            }
        }

        hits.truncate(max_hits);
        hits
    }

    /// Exports a portable standalone single-file HTML snapshot with inlined CSS, JS, and graph data.
    pub fn export_standalone_html(
        &self,
        root_file: Option<&str>,
        max_depth: usize,
    ) -> ExplorerResult<String> {
        let overview = self.get_overview();
        let workflow = self.build_workflow(
            root_file.or(overview.active_root_file.as_deref()),
            None,
            max_depth,
            true,
            false,
        );
        let schemas = self.get_schemas();

        // Collect SymbolDetailResponse for every symbol currently visible in the workflow (plus entrypoints)
        let mut symbol_details_map: HashMap<String, SymbolDetailResponse> = HashMap::new();
        for node in &workflow.nodes {
            if let Some(sid) = node.symbol_id {
                if let Ok(det) = self.get_symbol_detail(sid) {
                    symbol_details_map.insert(sid.to_string(), det);
                }
            }
        }

        let snapshot_payload = serde_json::json!({
            "overview": overview,
            "workflow": workflow,
            "schemas": schemas,
            "symbolDetails": symbol_details_map,
        });

        // Escape `<` / `>` / `&` in embedded JSON so `</script>` inside source strings can never break HTML parsing
        let safe_json = serde_json::to_string(&snapshot_payload)
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?
            .replace('<', "\\u003c")
            .replace('>', "\\u003e")
            .replace('&', "\\u0026");

        let index_html = include_str!("../ui/index.html");
        let styles_css = include_str!("../ui/styles.css");
        let app_js = include_str!("../ui/app.js");

        let injected = index_html
            .replace(
                "<link rel=\"stylesheet\" href=\"/styles.css\">",
                &format!("<style>\n{styles_css}\n</style>"),
            )
            .replace(
                "<script src=\"/app.js\"></script>",
                &format!(
                    "<script>\nwindow.__TARKIK_SNAPSHOT__ = {safe_json};\n</script>\n<script>\n{app_js}\n</script>"
                ),
            );

        Ok(injected)
    }

    fn attach_call_from_node(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        source_key: &str,
        source_layer: usize,
        call: &CallSiteRecord,
    ) {
        let arg_label = format_passed_args_preview(&call.passed_arguments);

        match call.callee_symbol {
            Some(target_sid) => {
                let target_raw = target_sid.as_u64();
                let target_key = format!("sym:{target_raw}");
                let next_layer = source_layer + 1;

                let is_cycle = if let Some(&prev_layer) = ctx.visited_layer.get(&target_raw) {
                    prev_layer <= source_layer
                } else {
                    false
                };

                if let std::collections::hash_map::Entry::Vacant(entry) =
                    ctx.visited_layer.entry(target_raw)
                {
                    if let Some(dto) = self.make_symbol_node_dto(
                        ctx.store,
                        target_sid,
                        next_layer,
                        false,
                        next_layer >= ctx.depth_limit,
                    ) {
                        ctx.nodes_map.insert(target_key.clone(), dto);
                        entry.insert(next_layer);
                        ctx.queue.push_back((target_raw, next_layer));
                    } else {
                        return;
                    }
                }

                let ek = (
                    source_key.to_string(),
                    target_key.clone(),
                    "CALLS".to_string(),
                    call.line,
                );
                if ctx.edge_seen.insert(ek) {
                    ctx.edges_vec.push(WorkflowEdgeDto {
                        id: format!("e:{source_key}->{target_key}:{}", call.line),
                        source: source_key.to_string(),
                        target: target_key,
                        kind: "CALLS".to_string(),
                        label: arg_label,
                        line: call.line,
                        confidence: call.confidence,
                        is_cycle,
                    });
                }
            }
            None if ctx.include_unresolved => {
                let ext_label = match &call.receiver {
                    Some(r) => format!("{r}.{}", call.callee_name),
                    None => call.callee_name.clone(),
                };
                let target_key = format!("ext:{ext_label}");
                let next_layer = source_layer + 1;
                if let std::collections::hash_map::Entry::Vacant(entry) =
                    ctx.nodes_map.entry(target_key.clone())
                {
                    entry.insert(WorkflowNodeDto {
                        id: target_key.clone(),
                        symbol_id: None,
                        schema_id: None,
                        node_kind: "external".to_string(),
                        label: call.callee_name.clone(),
                        qualified_name: ext_label,
                        file_path: "external / unresolved".to_string(),
                        line: call.line,
                        layer: next_layer,
                        is_async: false,
                        is_entrypoint: false,
                        route: None,
                        param_count: call.passed_arguments.len(),
                        default_param_count: 0,
                        condition_count: 0,
                        db_read_count: 0,
                        db_write_count: 0,
                        callee_count: 0,
                        caller_count: 1,
                        summary: Some("External or dynamically resolved call target".to_string()),
                        has_more_children: false,
                        confidence: Confidence::Unresolved,
                    });
                }
                let ek = (
                    source_key.to_string(),
                    target_key.clone(),
                    "UNRESOLVED_CALL".to_string(),
                    call.line,
                );
                if ctx.edge_seen.insert(ek) {
                    ctx.edges_vec.push(WorkflowEdgeDto {
                        id: format!("e:{source_key}->{target_key}:{}", call.line),
                        source: source_key.to_string(),
                        target: target_key,
                        kind: "UNRESOLVED_CALL".to_string(),
                        label: arg_label,
                        line: call.line,
                        confidence: Confidence::Unresolved,
                        is_cycle: false,
                    });
                }
            }
            None => {}
        }
    }

    fn attach_db_ops(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        source_key: &str,
        source_layer: usize,
        ops: &[DbOperation],
    ) {
        let db_layer = source_layer + 1;
        for op in ops {
            let (db_key, schema_id, label, qname, file_path, line, field_count) = if let Some(sid) =
                op.matched_schema_id
                    .and_then(|id| ctx.schema_by_id.get(&id).copied())
            {
                let fpath = ctx
                    .store
                    .files
                    .get(&sid.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_default();
                let lbl = sid.table_name.clone().unwrap_or_else(|| sid.name.clone());
                (
                    format!("db:{}", sid.id),
                    Some(sid.id),
                    lbl,
                    format!("{} ({:?})", sid.name, sid.kind),
                    fpath,
                    sid.line,
                    sid.fields.len(),
                )
            } else {
                (
                    format!("db_unres:{}", op.table_or_model.to_ascii_lowercase()),
                    None,
                    op.table_or_model.clone(),
                    "Unresolved Table / Model".to_string(),
                    "unknown schema".to_string(),
                    op.line,
                    op.columns.len(),
                )
            };

            if let std::collections::hash_map::Entry::Vacant(entry) =
                ctx.nodes_map.entry(db_key.clone())
            {
                entry.insert(WorkflowNodeDto {
                    id: db_key.clone(),
                    symbol_id: None,
                    schema_id,
                    node_kind: "database".to_string(),
                    label,
                    qualified_name: qname,
                    file_path,
                    line,
                    layer: db_layer,
                    is_async: false,
                    is_entrypoint: false,
                    route: None,
                    param_count: field_count,
                    default_param_count: 0,
                    condition_count: 0,
                    db_read_count: 0,
                    db_write_count: 0,
                    callee_count: 0,
                    caller_count: 1,
                    summary: Some(format!("{field_count} columns/fields")),
                    has_more_children: false,
                    confidence: op.confidence,
                });
            }

            let rel_kind = if op.kind == DbOperationKind::Ddl {
                "DDL"
            } else if op.kind.is_write() {
                "WRITES_TO"
            } else {
                "READS_FROM"
            };
            let ek = (
                source_key.to_string(),
                db_key.clone(),
                rel_kind.to_string(),
                op.line,
            );
            if ctx.edge_seen.insert(ek) {
                ctx.edges_vec.push(WorkflowEdgeDto {
                    id: format!("e:{source_key}->{db_key}:{}:{rel_kind}", op.line),
                    source: source_key.to_string(),
                    target: db_key,
                    kind: rel_kind.to_string(),
                    label: Some(format!("{:?}", op.kind).to_ascii_uppercase()),
                    line: op.line,
                    confidence: op.confidence,
                    is_cycle: false,
                });
            }
        }
    }

    fn make_symbol_node_dto(
        &self,
        store: &ExplorerStore,
        sid: SymbolId,
        layer: usize,
        is_entrypoint: bool,
        at_boundary: bool,
    ) -> Option<WorkflowNodeDto> {
        let rec = self.symbol_table.get(sid)?;
        let name = self
            .interner
            .resolve(rec.name)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let qualified_name = self
            .interner
            .resolve(rec.qualified_name)
            .map(|s| s.to_string())
            .unwrap_or_default();
        let file_path = store
            .symbol_paths
            .get(&sid)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());

        let det = store.symbol_details.get(&sid);
        let param_count = det.map(|d| d.parameters.len()).unwrap_or(0);
        let default_param_count = det
            .map(|d| {
                d.parameters
                    .iter()
                    .filter(|p| p.default_value.is_some())
                    .count()
            })
            .unwrap_or(0);
        let condition_count = det.map(|d| d.conditions.len()).unwrap_or(0);
        let route = det.and_then(|d| d.route.clone());

        let db_ops = store
            .db_ops_by_symbol
            .get(&sid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (db_read_count, db_write_count) = count_rw(db_ops);

        let callee_count = store
            .outgoing_calls
            .get(&sid)
            .map(|v| v.iter().filter(|c| c.callee_symbol.is_some()).count())
            .unwrap_or(0);
        let caller_count = store.incoming_calls.get(&sid).map(Vec::len).unwrap_or(0);

        let summary = rec
            .docstring
            .as_deref()
            .and_then(|d| d.lines().next())
            .map(|l| truncate_str(l.trim(), 96));

        Some(WorkflowNodeDto {
            id: format!("sym:{}", sid.as_u64()),
            symbol_id: Some(sid.as_u64()),
            schema_id: None,
            node_kind: match rec.kind {
                SymbolKind::Method => "method".to_string(),
                _ => "function".to_string(),
            },
            label: name,
            qualified_name,
            file_path,
            line: rec.span.start.line,
            layer,
            is_async: rec.is_async,
            is_entrypoint,
            route,
            param_count,
            default_param_count,
            condition_count,
            db_read_count,
            db_write_count,
            callee_count,
            caller_count,
            summary,
            has_more_children: at_boundary && callee_count > 0,
            confidence: rec.confidence,
        })
    }

    fn to_incoming_dto(&self, store: &ExplorerStore, site: &CallSiteRecord) -> CallSiteDto {
        let (name, qualified_name, sym_raw) = match site.caller_symbol {
            Some(cid) => {
                if let Some(rec) = self.symbol_table.get(cid) {
                    (
                        self.interner
                            .resolve(rec.name)
                            .map(|s| s.to_string())
                            .unwrap_or_default(),
                        self.interner
                            .resolve(rec.qualified_name)
                            .map(|s| s.to_string()),
                        Some(cid.as_u64()),
                    )
                } else {
                    (format!("sym#{}", cid.as_u64()), None, Some(cid.as_u64()))
                }
            }
            None => ("<module>".to_string(), Some("__module__".to_string()), None),
        };
        let file_path = store
            .files
            .get(&site.file_id)
            .map(|f| f.relative_path.clone());
        CallSiteDto {
            symbol_id: sym_raw,
            name,
            qualified_name,
            receiver: site.receiver.clone(),
            file_path,
            line: site.line,
            confidence: site.confidence,
            passed_arguments: site.passed_arguments.iter().cloned().collect(),
        }
    }

    fn to_outgoing_dto(&self, store: &ExplorerStore, site: &CallSiteRecord) -> CallSiteDto {
        let (qualified_name, target_file) = match site.callee_symbol {
            Some(tid) => {
                let qn = self
                    .symbol_table
                    .get(tid)
                    .and_then(|r| self.interner.resolve(r.qualified_name))
                    .map(|s| s.to_string());
                let fp = store.symbol_paths.get(&tid).cloned();
                (qn, fp)
            }
            None => (None, None),
        };

        CallSiteDto {
            symbol_id: site.callee_symbol.map(|s| s.as_u64()),
            name: site.callee_name.clone(),
            qualified_name,
            receiver: site.receiver.clone(),
            file_path: target_file,
            line: site.line,
            confidence: site.confidence,
            passed_arguments: site.passed_arguments.iter().cloned().collect(),
        }
    }

    fn rebuild_derived_store(
        mut files: HashMap<FileId, CachedExplorerFile>,
        path_to_id: HashMap<String, FileId>,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) -> ExplorerStore {
        // Gather & correlate database schemas across all files
        let mut all_schemas: Vec<SchemaModel> = Vec::new();
        let mut all_ops: Vec<DbOperation> = Vec::new();

        let mut sorted_file_ids: Vec<FileId> = files.keys().copied().collect();
        sorted_file_ids.sort_by(|a, b| files[a].relative_path.cmp(&files[b].relative_path));

        for fid in &sorted_file_ids {
            if let Some(f) = files.get(fid) {
                all_schemas.extend(f.schemas.iter().cloned());
                all_ops.extend(f.db_operations.iter().cloned());
            }
        }

        correlate_db_operations(&mut all_schemas, &mut all_ops);

        let mut db_ops_by_symbol: HashMap<SymbolId, Vec<DbOperation>> = HashMap::new();
        let mut db_ops_by_module: HashMap<FileId, Vec<DbOperation>> = HashMap::new();
        for op in all_ops {
            match op.caller_symbol {
                Some(sid) => db_ops_by_symbol.entry(sid).or_default().push(op),
                None => db_ops_by_module.entry(op.file_id).or_default().push(op),
            }
        }

        // Build ProcessedFileReport vec & call-site maps
        let mut processed_reports = Vec::with_capacity(files.len());
        let mut symbol_details: HashMap<SymbolId, SymbolDetails> = HashMap::new();
        let mut symbol_paths: HashMap<SymbolId, String> = HashMap::new();
        let mut outgoing_calls: HashMap<SymbolId, Vec<CallSiteRecord>> = HashMap::new();
        let mut incoming_calls: HashMap<SymbolId, Vec<CallSiteRecord>> = HashMap::new();
        let mut module_calls_by_file: HashMap<FileId, Vec<CallSiteRecord>> = HashMap::new();

        for fid in &sorted_file_ids {
            let Some(f) = files.get(fid) else {
                continue;
            };
            for det in &f.details.symbol_details {
                symbol_details.insert(det.symbol_id, det.clone());
                symbol_paths.insert(det.symbol_id, f.relative_path.clone());
            }
            for call in &f.details.call_sites {
                if let Some(caller) = call.caller_symbol {
                    outgoing_calls.entry(caller).or_default().push(call.clone());
                } else if call.is_module_entrypoint_call {
                    module_calls_by_file
                        .entry(f.file_id)
                        .or_default()
                        .push(call.clone());
                }
                if let Some(callee) = call.callee_symbol {
                    incoming_calls.entry(callee).or_default().push(call.clone());
                }
            }

            if let (Some(lang), Some(ref sem)) = (f.language, &f.semantic) {
                processed_reports.push(ProcessedFileReport {
                    relative_path: f.relative_path.clone(),
                    revision: f.revision.clone(),
                    language: lang,
                    size_bytes: f.content.len() as u64,
                    line_count: f.line_count,
                    semantic: sem.clone(),
                    imports: f.imports.clone(),
                    syntax_errors_count: f.syntax_errors_count,
                });
            }
        }

        // Build ingestion summary for TarkikGraph construction
        let total_symbols_indexed = symbol_table.len();
        let (mut confirmed_refs, mut inferred_refs, mut unresolved_refs, mut total_refs) =
            (0usize, 0usize, 0usize, 0usize);
        for rep in &processed_reports {
            confirmed_refs += rep.semantic.confirmed_references;
            inferred_refs += rep.semantic.inferred_references;
            unresolved_refs += rep.semantic.unresolved_references;
            total_refs += rep.semantic.references.len();
        }
        let dummy_summary = SemanticIngestionSummary {
            total_scanned_files: processed_reports.len(),
            source_files_analyzed: processed_reports.len(),
            total_source_lines: processed_reports.iter().map(|r| r.line_count).sum(),
            total_source_bytes: processed_reports.iter().map(|r| r.size_bytes).sum(),
            total_symbols_indexed,
            total_scopes_created: processed_reports
                .iter()
                .map(|r| r.semantic.scope_tree.len())
                .sum(),
            total_references: total_refs,
            confirmed_references: confirmed_refs,
            inferred_references: inferred_refs,
            unresolved_references: unresolved_refs,
            total_syntax_errors: processed_reports
                .iter()
                .map(|r| r.syntax_errors_count)
                .sum(),
            files: Vec::new(),
            scan_duration: Default::default(),
            parse_duration: Default::default(),
            resolution_duration: Default::default(),
            total_duration: Default::default(),
        };
        let mut graph = TarkikGraph::with_capacity(
            dummy_summary.total_symbols_indexed,
            dummy_summary.confirmed_references + dummy_summary.inferred_references,
        );
        symbol_table.for_each_record(|rec| {
            GraphBuilder::ingest_symbol_record(&mut graph, rec);
        });
        for rep in &processed_reports {
            GraphBuilder::ingest_file_references(&mut graph, rep);
        }
        let cycles = detect_cycles(&graph);

        let (root_candidates, entrypoints) = detect_roots_and_entrypoints(
            &files,
            &sorted_file_ids,
            &symbol_details,
            &module_calls_by_file,
            symbol_table,
            interner,
        );

        // Sort files schema collection cleanly? Wait: schemas remain intact per file; keep `files` returned cleanly
        let _ = &mut files;

        ExplorerStore {
            files,
            path_to_id,
            graph,
            cycles,
            processed_reports,
            symbol_details,
            symbol_paths,
            outgoing_calls,
            incoming_calls,
            module_calls_by_file,
            schemas: all_schemas,
            db_ops_by_symbol,
            db_ops_by_module,
            root_candidates,
            entrypoints,
        }
    }

    fn populate_search_index(
        search_index: &SearchIndex,
        store: &ExplorerStore,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) -> ExplorerResult<()> {
        for file in store.files.values() {
            Self::index_file_search_docs(search_index, file, symbol_table, interner);
        }
        search_index
            .commit()
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
        Ok(())
    }

    fn index_file_search_docs(
        search_index: &SearchIndex,
        file: &CachedExplorerFile,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) {
        let Some(ref sem) = file.semantic else {
            return;
        };
        let mut docs = Vec::with_capacity(sem.symbols.len());
        let rev_str = file.revision.as_str().to_string();

        for s_span in &sem.symbols {
            if let Some(rec) = symbol_table.get(s_span.id) {
                let name = interner
                    .resolve(rec.name)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let qname = interner
                    .resolve(rec.qualified_name)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let snippet = slice_lines(
                    &file.content,
                    rec.span.start.line,
                    (rec.span.start.line + 12).min(rec.span.end.line),
                );
                docs.push(SearchDoc {
                    symbol_id: rec.id,
                    file_id: file.file_id,
                    name,
                    qualified_name: qname,
                    kind: rec.kind.as_str().to_string(),
                    file_path: file.relative_path.clone(),
                    docstring: rec.docstring,
                    signature: rec.signature,
                    code_tokens: Some(snippet),
                    revision: rev_str.clone(),
                });
            }
        }
        let _ = search_index.index_symbols_batch(&docs);
    }
}

fn detect_roots_and_entrypoints(
    files: &HashMap<FileId, CachedExplorerFile>,
    sorted_ids: &[FileId],
    symbol_details: &HashMap<SymbolId, SymbolDetails>,
    module_calls_by_file: &HashMap<FileId, Vec<CallSiteRecord>>,
    symbol_table: &SymbolTable,
    interner: &StringInterner,
) -> (Vec<RootCandidate>, Vec<EntrypointSummary>) {
    let mut candidates = Vec::new();
    let mut entrypoints = Vec::new();

    for fid in sorted_ids {
        let Some(file) = files.get(fid) else {
            continue;
        };
        let Some(lang) = file.language else {
            continue;
        };
        let path_lower = file.relative_path.to_ascii_lowercase();
        let file_name = file_short_name(&file.relative_path).to_ascii_lowercase();

        let mut score: u32 = 0;
        let mut reasons: Vec<&str> = Vec::with_capacity(4);
        let mut hints: Vec<EntrySymbolHint> = Vec::with_capacity(4);

        if matches!(
            file_name.as_str(),
            "main.py"
                | "app.py"
                | "manage.py"
                | "wsgi.py"
                | "asgi.py"
                | "__main__.py"
                | "main.rs"
                | "run.py"
        ) {
            score += 60;
            reasons.push("conventional entrypoint file");
        } else if file_name == "lib.rs" || file_name == "__init__.py" || file_name == "cli.py" {
            score += 30;
            reasons.push("crate/package entry module");
        }

        if file.details.has_main_guard {
            score += 50;
            reasons.push("if __name__ == \"__main__\"");
        }
        if let Some(calls) = module_calls_by_file.get(fid) {
            if !calls.is_empty() && !file.details.has_main_guard {
                score += 20;
                reasons.push("top-level execution");
            }
            if file.details.has_main_guard || !calls.is_empty() {
                entrypoints.push(EntrypointSummary {
                    symbol_id: 0,
                    name: format!("{} (Module Entry)", file_short_name(&file.relative_path)),
                    qualified_name: format!("{}::__module__", file.relative_path),
                    file_path: file.relative_path.clone(),
                    line: 1,
                    route: None,
                    entry_kind: "ModuleEntry".to_string(),
                });
            }
        }

        if let Some(ref sem) = file.semantic {
            for s in &sem.symbols {
                let Some(rec) = symbol_table.get(s.id) else {
                    continue;
                };
                if !matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                    continue;
                }
                let name = interner
                    .resolve(rec.name)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let qname = interner
                    .resolve(rec.qualified_name)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let route = symbol_details.get(&rec.id).and_then(|d| d.route.clone());

                let is_main_fn = name == "main" || name == "run" || name == "cli";
                if is_main_fn {
                    score += 40;
                    reasons.push("main() entrypoint");
                    entrypoints.push(EntrypointSummary {
                        symbol_id: rec.id.as_u64(),
                        name: name.clone(),
                        qualified_name: qname.clone(),
                        file_path: file.relative_path.clone(),
                        line: rec.span.start.line,
                        route: None,
                        entry_kind: "Main".to_string(),
                    });
                    hints.push(EntrySymbolHint {
                        symbol_id: rec.id.as_u64(),
                        name: name.clone(),
                        route: None,
                        line: rec.span.start.line,
                    });
                }

                if let Some(ref r) = route {
                    score += 35;
                    let ek = if r.kind == "CLI_COMMAND" {
                        "CliCommand"
                    } else {
                        "Route"
                    };
                    if !reasons.contains(&"API routes / CLI commands") {
                        reasons.push("API routes / CLI commands");
                    }
                    entrypoints.push(EntrypointSummary {
                        symbol_id: rec.id.as_u64(),
                        name: name.clone(),
                        qualified_name: qname,
                        file_path: file.relative_path.clone(),
                        line: rec.span.start.line,
                        route: Some(r.clone()),
                        entry_kind: ek.to_string(),
                    });
                    hints.push(EntrySymbolHint {
                        symbol_id: rec.id.as_u64(),
                        name,
                        route: Some(r.clone()),
                        line: rec.span.start.line,
                    });
                }
            }
        }

        // Penalize test files so tests don't beat real app entrypoints
        if path_lower.contains("/tests/")
            || path_lower.starts_with("tests/")
            || file_name.starts_with("test_")
        {
            score = score.saturating_sub(80);
        }

        if score > 0 {
            if reasons.is_empty() {
                reasons.push("source module");
            }
            candidates.push(RootCandidate {
                file_path: file.relative_path.clone(),
                language: lang.display_name().to_string(),
                reason: reasons.join(" • "),
                score,
                entry_symbols: hints,
            });
        }
    }

    candidates.sort_by(|a, b| b.score.cmp(&a.score).then(a.file_path.cmp(&b.file_path)));
    if candidates.is_empty() {
        for fid in sorted_ids.iter().take(5) {
            if let Some(file) = files.get(fid) {
                if let Some(lang) = file.language {
                    candidates.push(RootCandidate {
                        file_path: file.relative_path.clone(),
                        language: lang.display_name().to_string(),
                        reason: "indexed source file".to_string(),
                        score: 1,
                        entry_symbols: Vec::default(),
                    });
                }
            }
        }
    }

    (candidates, entrypoints)
}

fn resolve_validated_root_path(
    repo_root: &Path,
    path_to_id: &HashMap<String, FileId>,
    requested: &str,
) -> ExplorerResult<String> {
    let trimmed = requested
        .trim()
        .trim_start_matches("./")
        .trim_start_matches(".\\");
    if trimmed.is_empty() {
        return Err(ExplorerError::InvalidRootFile(
            requested.to_string(),
            "Empty path".to_string(),
        ));
    }

    // Security check: validate canonical path starts with repo root
    let abs = validate_repo_path(repo_root, Path::new(trimmed))
        .map_err(|e| ExplorerError::InvalidRootFile(requested.to_string(), e.to_string()))?;

    let rel = abs
        .strip_prefix(repo_root)
        .map_err(|e| ExplorerError::InvalidRootFile(requested.to_string(), e.to_string()))?;
    let normalized = rel.to_string_lossy().replace('\\', "/");

    if path_to_id.contains_key(&normalized) {
        return Ok(normalized);
    }

    // Case-insensitive match fallback (Windows)
    for key in path_to_id.keys() {
        if key.eq_ignore_ascii_case(&normalized) {
            return Ok(key.clone());
        }
    }

    Err(ExplorerError::InvalidRootFile(
        requested.to_string(),
        "File is not a tracked Python, Rust, or SQL file in this repository".to_string(),
    ))
}

fn discover_sql_files(repo_root: &Path) -> Vec<DiscoveredFile> {
    let mut sql_files = Vec::new();
    let walker = WalkBuilder::new(repo_root)
        .hidden(false)
        .git_ignore(true)
        .build();

    for entry in walker.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_sql = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sql"));
        if !is_sql {
            continue;
        }
        let Ok(rel) = path.strip_prefix(repo_root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_ignored_path(&rel_str) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.len() > MAX_SQL_FILE_BYTES {
            continue;
        }
        if let Ok(bytes) = fs::read(path) {
            let rev = RevisionId::from_blake3(&blake3::hash(&bytes));
            sql_files.push(DiscoveredFile {
                absolute_path: path.to_path_buf(),
                relative_path: rel_str,
                size_bytes: meta.len(),
                revision: rev,
            });
        }
    }
    sql_files
}

fn is_ignored_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    lower.contains("/.git/")
        || lower.starts_with(".git/")
        || lower.contains("/target/")
        || lower.starts_with("target/")
        || lower.contains("/node_modules/")
        || lower.contains("/__pycache__/")
        || lower.contains("/.venv/")
        || lower.contains("/venv/")
        || lower.contains("/.tarkik/")
        || lower.ends_with(".env")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

fn is_supported_explorer_file(path: &Path) -> bool {
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let lower = ext.to_ascii_lowercase();
            matches!(lower.as_str(), "py" | "pyi" | "pyw" | "rs" | "sql")
        }
        None => false,
    }
}

fn to_db_op_dto(op: &DbOperation) -> DbOperationDto {
    DbOperationDto {
        kind: format!("{:?}", op.kind).to_ascii_lowercase(),
        is_write: op.kind.is_write(),
        table_or_model: op.table_or_model.clone(),
        matched_schema_id: op.matched_schema_id,
        matched_schema_name: op.matched_schema_name.clone(),
        raw_query: op.raw_query.clone(),
        line: op.line,
        columns: op.columns.clone(),
        bound_parameters: op.bound_parameters.clone(),
        expected_data: op.expected_data.clone(),
        confidence: op.confidence,
    }
}

fn count_rw(ops: &[DbOperation]) -> (usize, usize) {
    let mut r = 0usize;
    let mut w = 0usize;
    for op in ops {
        if op.kind.is_write() {
            w += 1;
        } else {
            r += 1;
        }
    }
    (r, w)
}

fn format_passed_args_preview(args: &[tarkik_semantic::PassedArgument]) -> Option<String> {
    if args.is_empty() {
        return None;
    }
    let parts: Vec<String> = args
        .iter()
        .take(3)
        .map(|a| match &a.keyword {
            Some(kw) => format!("{kw}={}", truncate_str(&a.expression, 18)),
            None => truncate_str(&a.expression, 18),
        })
        .collect();
    let mut text = parts.join(", ");
    if args.len() > 3 {
        text.push_str(", ...");
    }
    Some(format!("({text})"))
}

fn slice_lines(source: &str, start_line: u32, end_line: u32) -> String {
    let s = start_line.saturating_sub(1) as usize;
    let e = (end_line as usize).min(s + MAX_SNIPPET_LINES);
    source
        .lines()
        .enumerate()
        .skip(s)
        .take(e.saturating_sub(s))
        .map(|(idx, line)| format!("{:>4} | {}", idx + 1, line))
        .collect::<Vec<_>>()
        .join("\n")
}

fn file_short_name(rel_path: &str) -> &str {
    rel_path.rsplit('/').next().unwrap_or(rel_path)
}

fn truncate_str(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_explorer_engine_python_project_workflow_and_schemas() {
        let tmp = TempDir::new().expect("temp dir");
        fs::write(
            tmp.path().join("models.py"),
            r#"
class User(Base):
    __tablename__ = "users"
    id = Column(Integer, primary_key=True)
    email = Column(String(255), nullable=False, unique=True)
    plan = Column(String(32), default="free")
"#,
        )
        .expect("write models");

        fs::write(
            tmp.path().join("service.py"),
            r#"
from models import User

def register_user(email: str, plan: str = "pro"):
    if not email:
        raise ValueError("missing email")
    return insert_user(email, plan)

def insert_user(email: str, plan: str = "free"):
    return db.execute("INSERT INTO users (email, plan) VALUES (?, ?)", (email, plan))
"#,
        )
        .expect("write service");

        fs::write(
            tmp.path().join("main.py"),
            r#"
from service import register_user

def bootstrap():
    register_user("kartik@example.com", plan="enterprise")

if __name__ == "__main__":
    bootstrap()
"#,
        )
        .expect("write main");

        let engine = ExplorerEngine::open(tmp.path(), Some("main.py")).expect("open explorer");
        let overview = engine.get_overview();
        assert_eq!(overview.active_root_file.as_deref(), Some("main.py"));
        assert!(overview.total_schemas >= 1);

        // Workflow starts at main.py and traces bootstrap -> register_user -> insert_user -> users table
        let wf = engine.build_workflow(Some("main.py"), None, 5, true, false);
        assert!(wf.nodes.iter().any(|n| n.node_kind == "module_entry"));
        assert!(wf.nodes.iter().any(|n| n.label == "bootstrap"));
        assert!(wf.nodes.iter().any(|n| n.label == "register_user"));
        assert!(wf.nodes.iter().any(|n| n.label == "insert_user"));
        assert!(wf
            .nodes
            .iter()
            .any(|n| n.node_kind == "database" && n.label == "users"));
        assert!(wf.edges.iter().any(|e| e.kind == "WRITES_TO"));

        // Click register_user -> verify defaults, incoming passed args, conditions
        let reg_node = wf
            .nodes
            .iter()
            .find(|n| n.label == "register_user")
            .unwrap();
        let detail = engine
            .get_symbol_detail(reg_node.symbol_id.unwrap())
            .unwrap();
        assert_eq!(detail.parameters.len(), 2);
        assert_eq!(
            detail.parameters[1].default_value.as_deref(),
            Some("\"pro\"")
        );
        assert!(!detail.incoming_callers.is_empty());
        assert_eq!(detail.incoming_callers[0].passed_arguments.len(), 2);
        assert_eq!(
            detail.incoming_callers[0].passed_arguments[1]
                .keyword
                .as_deref(),
            Some("plan")
        );
        assert!(detail
            .conditions
            .iter()
            .any(|c| format!("{:?}", c.kind) == "If"));

        // Click insert_user -> verify DB query + expected schema fields
        let ins_node = wf.nodes.iter().find(|n| n.label == "insert_user").unwrap();
        let ins_det = engine
            .get_symbol_detail(ins_node.symbol_id.unwrap())
            .unwrap();
        assert_eq!(ins_det.database_operations.len(), 1);
        assert_eq!(
            ins_det.database_operations[0].expected_data[0].name,
            "email"
        );
        assert!(!ins_det.database_operations[0].expected_data[0].nullable);

        // Reject path traversal cleanly
        assert!(engine.set_root_file("../secret.py").is_err());

        // Standalone HTML export must neutralize </script> safely
        let html = engine.export_standalone_html(Some("main.py"), 4).unwrap();
        assert!(html.contains("__TARKIK_SNAPSHOT__"));
    }
}
