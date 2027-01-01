//! Repository intelligence, incremental live re-indexing, workflow projection,
//! and developer inspection engine backing the Tarkik Browser Explorer.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::{Mutex, RwLock};
use rayon::prelude::*;
use rusqlite::{Connection, OpenFlags};
use tarkik_core::telemetry::{
    EngineMetrics, HealthMonitor, HealthStatus, MetricsSnapshot, TelemetryFrame, TelemetryRecorder,
    TELEMETRY_PHASE_COLD_INDEX, TELEMETRY_PHASE_WATCH_REFRESH,
};
use tarkik_core::{
    AdaptiveConfig, Confidence, FileId, HardwareProfile, RevisionId, StringInterner, SymbolId,
    SymbolKind,
};
use tarkik_filesystem::{validate_repo_path, RepositoryScanner, ScannerConfig};
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_impact::ImpactAnalyzer;
use tarkik_language::{ImportInfo, LanguageRegistry, SupportedLanguage};
use tarkik_parser::{count_source_lines, ParsedFile, ParserPool, TarkikParser};
use tarkik_semantic::{
    correlate_db_operations, extract_file_database_artifacts, extract_rich_file_details,
    parse_sql_ddl_document, sync_call_sites_with_references, CallSiteRecord, DbOperation,
    DbOperationKind, ProcessedFileReport, ReferenceResolver, SchemaModel, ScopeTree,
    SemanticAnalyzer, SemanticFileSummary, SymbolDetails, SymbolTable,
};
use tarkik_storage::StorageEngine;
use tree_sitter::Tree;

use crate::error::{ExplorerError, ExplorerResult};
use crate::models::{
    CallSiteDto, CriticalPathAnalysis, CriticalPathStep, DbOperationDto, EntrySymbolHint,
    EntrypointSummary, ImpactPreviewDto, LanguageStat, OverviewResponse, RootCandidate,
    SccAnalysisResponse, SccClusterDto, SchemaUserRef, SchemaWithUsersDto, SchemasResponse,
    SearchHitDto, SymbolDetailResponse, ValidatorDocDto, WorkflowEdgeDto, WorkflowGraphResponse,
    WorkflowNodeDto,
};

const MAX_SQL_FILE_BYTES: u64 = 5 * 1024 * 1024;
const DEFAULT_MAX_WORKFLOW_NODES: usize = 240;
const DEFAULT_MAX_PROJECT_WORKFLOW_NODES: usize = 480;
const MAX_SNIPPET_LINES: usize = 220;

/// Per-file cached analysis bundle enabling fast $O(1)$ lookups and per-file incremental updates.
///
/// `content` is **not** retained after the graph is built to keep resident memory low.
/// Source text is re-read from disk on demand (symbol detail drawer, export).
struct CachedExplorerFile {
    file_id: FileId,
    relative_path: String,
    /// Absolute path used for lazy on-demand source re-reads.
    abs_path: PathBuf,
    language: Option<SupportedLanguage>,
    revision: RevisionId,
    line_count: usize,
    /// Byte length of the source file (retained for metrics; content itself is not).
    file_bytes: u64,
    tree: Option<Tree>,
    imports: Vec<ImportInfo>,
    syntax_errors_count: usize,
    /// Dropped to `None` after graph + derived indexes are built to free AST memory.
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
    callee_counts: HashMap<SymbolId, usize>,
    caller_counts: HashMap<SymbolId, usize>,
    symbol_validators: HashMap<SymbolId, Vec<String>>,
    internal_imports_cache: HashMap<FileId, Vec<(FileId, ImportInfo)>>,
    priority_callables_cache: HashMap<FileId, Vec<SymbolId>>,
}

type WorkflowCacheKey = (Option<String>, Option<u64>, usize, bool, bool, String);
type WorkflowCacheMap = HashMap<WorkflowCacheKey, Arc<WorkflowGraphResponse>>;

/// Mutable traversal state shared across `build_workflow_graph` helpers.
struct WorkflowBuildCtx<'a> {
    store: &'a ExplorerStore,
    depth_limit: usize,
    max_nodes: usize,
    include_unresolved: bool,
    schema_by_id: HashMap<u64, &'a SchemaModel>,
    nodes_map: HashMap<String, WorkflowNodeDto>,
    edges_vec: Vec<WorkflowEdgeDto>,
    edge_seen: HashSet<(String, String, String, u32)>,
    visited_layer: HashMap<u64, usize>,
    visited_files: HashSet<FileId>,
    queue: VecDeque<(u64, usize)>,
    file_queue: VecDeque<(FileId, String, usize)>,
}

/// Storage persistence mode for [`ExplorerEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExplorerStorageMode {
    /// Keep live UI and watcher state in RAM. If `.tarkik/tarkik.db` already exists,
    /// open it read-only (`PRAGMA query_only = ON`); otherwise fall back to
    /// [`StorageEngine::open_in_memory()`].
    #[default]
    ReadOnlyOrMemory,
    /// Persist indexed symbols and live watcher updates to `.tarkik/tarkik.db` on disk.
    Persist,
}

/// Core thread-safe Tarkik Explorer engine managing parsing, graph projection, search, and live updates.
pub struct ExplorerEngine {
    repo_root: PathBuf,
    repo_name: String,
    default_root_file: RwLock<Option<String>>,
    registry: Arc<LanguageRegistry>,
    interner: Arc<StringInterner>,
    symbol_table: Arc<SymbolTable>,
    storage: StorageEngine,
    storage_mode: ExplorerStorageMode,
    read_only_db: Option<Mutex<Connection>>,
    file_id_counter: AtomicU32,
    revision: AtomicU64,
    store: RwLock<ExplorerStore>,
    workflow_cache: RwLock<WorkflowCacheMap>,
    metrics: Arc<EngineMetrics>,
    health_monitor: Arc<HealthMonitor>,
    adaptive_cfg: AdaptiveConfig,
    bg_pool: rayon::ThreadPool,
    telemetry: RwLock<Option<Arc<TelemetryRecorder>>>,
    started_at: Instant,
}

/// Resolve optional `TARKIK_ENABLE_WATCHER` override against the hardware-tier default.
fn resolve_watcher_override(base: bool, env_val: Option<&str>) -> bool {
    match env_val.map(str::trim) {
        Some(v) if v == "1" || v.eq_ignore_ascii_case("true") => true,
        Some(v) if v == "0" || v.eq_ignore_ascii_case("false") => false,
        _ => base,
    }
}

/// Internal helper holding the results of dynamic programming workflow analytics.
struct DpWorkflowAnalytics {
    critical_path: Vec<String>,
    max_execution_depth: usize,
    total_reachable_db_ops: usize,
}

fn dp_compute_topological_rank(
    node_id: &str,
    rev_adj: &HashMap<String, Vec<String>>,
    nodes_map: &HashMap<String, WorkflowNodeDto>,
    memo: &mut HashMap<String, usize>,
    visiting: &mut HashSet<String>,
) -> usize {
    if let Some(&layer) = memo.get(node_id) {
        return layer;
    }
    if !visiting.insert(node_id.to_string()) {
        return 0;
    }
    let mut max_pred_layer = 0;
    let mut has_pred = false;

    if let Some(preds) = rev_adj.get(node_id) {
        for pred in preds {
            if nodes_map.contains_key(pred) {
                let pl = dp_compute_topological_rank(pred, rev_adj, nodes_map, memo, visiting);
                max_pred_layer = max_pred_layer.max(pl + 1);
                has_pred = true;
            }
        }
    }
    visiting.remove(node_id);

    let rank = if has_pred { max_pred_layer } else { 0 };
    memo.insert(node_id.to_string(), rank);
    rank
}

fn dp_compute_downstream_depth(
    node_id: &str,
    adj: &HashMap<String, Vec<String>>,
    nodes_map: &HashMap<String, WorkflowNodeDto>,
    memo: &mut HashMap<String, usize>,
    visiting: &mut HashSet<String>,
) -> usize {
    if let Some(&depth) = memo.get(node_id) {
        return depth;
    }
    if !visiting.insert(node_id.to_string()) {
        return 0;
    }
    let mut max_succ_depth = 0;
    let mut has_succ = false;

    if let Some(succs) = adj.get(node_id) {
        for succ in succs {
            if nodes_map.contains_key(succ) {
                let d = dp_compute_downstream_depth(succ, adj, nodes_map, memo, visiting);
                max_succ_depth = max_succ_depth.max(d + 1);
                has_succ = true;
            }
        }
    }
    visiting.remove(node_id);

    let depth = if has_succ { max_succ_depth } else { 0 };
    memo.insert(node_id.to_string(), depth);
    depth
}

fn dp_compute_transitive_db(
    node_id: &str,
    adj: &HashMap<String, Vec<String>>,
    nodes_map: &HashMap<String, WorkflowNodeDto>,
    memo: &mut HashMap<String, HashSet<String>>,
    visiting: &mut HashSet<String>,
) -> HashSet<String> {
    if let Some(cached) = memo.get(node_id) {
        return cached.clone();
    }
    if !visiting.insert(node_id.to_string()) {
        return HashSet::new();
    }
    let mut db_set = HashSet::new();
    if let Some(node) = nodes_map.get(node_id) {
        if node.node_kind == "database" {
            db_set.insert(node.id.clone());
        } else if node.db_read_count + node.db_write_count > 0 {
            db_set.insert(format!("ops:{}", node.id));
        }
    }
    if let Some(succs) = adj.get(node_id) {
        for succ in succs {
            if nodes_map.contains_key(succ) {
                let succ_set = dp_compute_transitive_db(succ, adj, nodes_map, memo, visiting);
                db_set.extend(succ_set);
            }
        }
    }
    visiting.remove(node_id);
    memo.insert(node_id.to_string(), db_set.clone());
    db_set
}

fn dp_compute_critical_path(
    node_id: &str,
    adj: &HashMap<String, Vec<String>>,
    nodes_map: &HashMap<String, WorkflowNodeDto>,
    memo: &mut HashMap<String, (f64, Option<String>)>,
    visiting: &mut HashSet<String>,
) -> (f64, Option<String>) {
    if let Some(cached) = memo.get(node_id) {
        return cached.clone();
    }
    if !visiting.insert(node_id.to_string()) {
        return (0.0, None);
    }
    let own_weight = if let Some(node) = nodes_map.get(node_id) {
        let db_w = (node.db_read_count + node.db_write_count) as f64 * 3.0;
        let cond_w = node.condition_count as f64 * 0.75;
        let kind_bonus = if node.node_kind == "database" {
            5.0
        } else {
            1.0
        };
        kind_bonus + db_w + cond_w
    } else {
        1.0
    };

    let mut max_downstream = 0.0;
    let mut best_next: Option<String> = None;

    if let Some(succs) = adj.get(node_id) {
        for succ in succs {
            if nodes_map.contains_key(succ) {
                let (downstream_w, _) =
                    dp_compute_critical_path(succ, adj, nodes_map, memo, visiting);
                if downstream_w > max_downstream {
                    max_downstream = downstream_w;
                    best_next = Some(succ.clone());
                }
            }
        }
    }
    visiting.remove(node_id);
    let total_w = own_weight + max_downstream;
    memo.insert(node_id.to_string(), (total_w, best_next.clone()));
    (total_w, best_next)
}

impl ExplorerEngine {
    /// Scans, parses, correlates schemas, and builds the initial explorer state for `repo_root`.
    pub fn open(repo_root: impl AsRef<Path>, root_file: Option<&str>) -> ExplorerResult<Arc<Self>> {
        let raw_root = repo_root.as_ref();
        let auto_telemetry = if std::env::var_os("TARKIK_TELEMETRY").is_some() && raw_root.is_dir()
        {
            TelemetryRecorder::new(raw_root.join(".tarkik/telemetry.bin"), 256)
                .ok()
                .map(Arc::new)
        } else {
            None
        };
        Self::open_with_telemetry(raw_root, root_file, auto_telemetry)
    }

    /// Scans, parses, correlates schemas, and builds the initial explorer state with an optional telemetry recorder.
    pub fn open_with_telemetry(
        repo_root: impl AsRef<Path>,
        root_file: Option<&str>,
        telemetry: Option<Arc<TelemetryRecorder>>,
    ) -> ExplorerResult<Arc<Self>> {
        Self::open_with_options(
            repo_root,
            root_file,
            telemetry,
            ExplorerStorageMode::default(),
        )
    }

    /// Scans, parses, correlates schemas, and builds the initial explorer state with explicit
    /// telemetry and [`ExplorerStorageMode`] persistence configuration.
    pub fn open_with_options(
        repo_root: impl AsRef<Path>,
        root_file: Option<&str>,
        telemetry: Option<Arc<TelemetryRecorder>>,
        storage_mode: ExplorerStorageMode,
    ) -> ExplorerResult<Arc<Self>> {
        let started_at = Instant::now();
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
        let db_path = canonical_root.join(".tarkik").join("tarkik.db");
        let (storage, read_only_db) = match storage_mode {
            ExplorerStorageMode::Persist => {
                let s = StorageEngine::open(&db_path)
                    .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
                (s, None)
            }
            ExplorerStorageMode::ReadOnlyOrMemory => {
                let ro_conn = if db_path.is_file() {
                    let conn = Connection::open_with_flags(
                        &db_path,
                        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                    .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
                    conn.execute_batch("PRAGMA query_only = ON;")
                        .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
                    Some(Mutex::new(conn))
                } else {
                    None
                };
                let s = StorageEngine::open_in_memory()
                    .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
                (s, ro_conn)
            }
        };

        let hw = HardwareProfile::detect();
        let mut adaptive_cfg = AdaptiveConfig::from_tier(hw.resource_tier);
        let watcher_env = std::env::var("TARKIK_ENABLE_WATCHER").ok();
        adaptive_cfg.enable_watcher =
            resolve_watcher_override(adaptive_cfg.enable_watcher, watcher_env.as_deref());

        let scanner = RepositoryScanner::with_config(ScannerConfig::default());
        let file_id_counter = AtomicU32::new(1);

        // Concurrent parse & extract — bounded thread pools tuned adaptively to host hardware tier.
        let parse_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(adaptive_cfg.rayon_threads)
            .thread_name(|i| format!("tarkik-parse-{i}"))
            .build()
            .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().build().unwrap());
        let bg_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(adaptive_cfg.rayon_bg_threads)
            .thread_name(|i| format!("tarkik-bg-parse-{i}"))
            .build()
            .unwrap_or_else(|_| rayon::ThreadPoolBuilder::new().build().unwrap());

        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let parsed_entries_mutex = Mutex::new(Vec::<CachedExplorerFile>::new());

        // Single streaming walk + single read per file covering both source files and .sql schemas.
        scanner
            .scan_and_process_streaming(&canonical_root, |disc, bytes| {
                let full_path = &disc.absolute_path;
                let is_sql = full_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("sql"));

                if is_sql {
                    if disc.size_bytes > MAX_SQL_FILE_BYTES {
                        return;
                    }
                    let rel_norm = disc.relative_path.replace('\\', "/");
                    if is_ignored_path(&rel_norm) {
                        return;
                    }
                    let Ok(source) = std::str::from_utf8(bytes) else {
                        return;
                    };
                    let file_id = FileId::new(file_id_counter.fetch_add(1, Ordering::Relaxed));
                    let schemas = parse_sql_ddl_document(file_id, source);
                    let line_count = count_source_lines(source);
                    parsed_entries_mutex.lock().push(CachedExplorerFile {
                        file_id,
                        relative_path: rel_norm,
                        abs_path: full_path.clone(),
                        language: None,
                        revision: disc.revision,
                        line_count,
                        file_bytes: bytes.len() as u64,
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
                    return;
                }

                let Some(adapter) = registry.get_for_path(full_path) else {
                    return;
                };
                let lang = adapter.language();
                let Ok(source) = std::str::from_utf8(bytes) else {
                    return;
                };
                let file_bytes = source.len() as u64;
                let Ok(parsed) = parser_pool.parse_source(lang, source) else {
                    return;
                };
                let file_id = FileId::new(file_id_counter.fetch_add(1, Ordering::Relaxed));
                let Ok(semantic) = analyzer.analyze_file_symbols_only(file_id, &parsed, bytes)
                else {
                    return;
                };
                let rich = extract_rich_file_details(
                    file_id,
                    &parsed,
                    bytes,
                    &semantic,
                    &symbol_table,
                    &interner,
                );
                let db_ext = extract_file_database_artifacts(file_id, &parsed, bytes, &semantic);

                parsed_entries_mutex.lock().push(CachedExplorerFile {
                    file_id,
                    relative_path: disc.relative_path.replace('\\', "/"),
                    abs_path: full_path.clone(),
                    language: Some(lang),
                    revision: disc.revision,
                    line_count: count_source_lines(source),
                    file_bytes,
                    tree: None,
                    imports: parsed.imports,
                    syntax_errors_count: parsed.syntax_errors.len(),
                    semantic: Some(semantic),
                    details: rich,
                    schemas: db_ext.schemas,
                    db_operations: db_ext.operations,
                });
            })
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;

        let mut parsed_entries = parsed_entries_mutex.into_inner();

        // Cross-file reference resolution once all symbols are registered in SymbolTable
        let name_index = symbol_table.build_name_index();
        let resolver = ReferenceResolver::with_index(&symbol_table, &name_index);
        let interner_ref = &interner;
        parse_pool.install(|| {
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

        // Index initial symbols into SQLite FTS5 + COLLATE NOCASE (0 MB Tantivy writer RAM)
        Self::sync_storage_symbols(&storage, &store, &symbol_table, &interner)?;

        let chosen_root =
            validated_root.or_else(|| store.root_candidates.first().map(|c| c.file_path.clone()));

        let symbol_count = symbol_table.len();
        let metrics = Arc::new(EngineMetrics::new());
        metrics.set_files_indexed(store.files.len());
        metrics.set_symbols_indexed(symbol_count);
        let health_monitor = Arc::new(HealthMonitor::with_metrics(Arc::clone(&metrics)));
        health_monitor.set_ready(true);

        let engine = Arc::new(Self {
            repo_root: canonical_root,
            repo_name,
            default_root_file: RwLock::new(chosen_root),
            registry,
            interner,
            symbol_table,
            storage,
            storage_mode,
            read_only_db,
            file_id_counter,
            revision: AtomicU64::new(1),
            store: RwLock::new(store),
            workflow_cache: RwLock::new(HashMap::new()),
            metrics,
            health_monitor,
            adaptive_cfg,
            bg_pool,
            telemetry: RwLock::new(telemetry),
            started_at,
        });

        engine.record_telemetry(
            TELEMETRY_PHASE_COLD_INDEX,
            symbol_count as u64,
            started_at.elapsed().as_nanos() as u64,
            0,
        );

        Ok(engine)
    }

    /// Returns the configured [`ExplorerStorageMode`] for this engine.
    pub fn storage_mode(&self) -> ExplorerStorageMode {
        self.storage_mode
    }

    /// Returns `true` when this engine persists symbols and watcher updates to `.tarkik/tarkik.db`.
    pub fn is_persisting(&self) -> bool {
        self.storage_mode == ExplorerStorageMode::Persist
    }

    /// Returns `true` when an existing `.tarkik/tarkik.db` was opened in read-only mode.
    pub fn has_read_only_db(&self) -> bool {
        self.read_only_db.is_some()
    }

    /// Queries `PRAGMA query_only` on the opened read-only `.tarkik/tarkik.db` connection, if any.
    pub fn read_only_db_query_only(&self) -> Option<bool> {
        let conn = self.read_only_db.as_ref()?.lock();
        conn.query_row("PRAGMA query_only;", [], |r| r.get::<_, i64>(0))
            .ok()
            .map(|v| v != 0)
    }

    /// Attaches or replaces the diagnostic [`TelemetryRecorder`] for this engine.
    pub fn set_telemetry(&self, recorder: Arc<TelemetryRecorder>) {
        *self.telemetry.write() = Some(recorder);
    }

    /// Records a 64-byte diagnostic telemetry frame if a recorder is attached.
    pub fn record_telemetry(&self, phase_id: u32, entity_id: u64, duration_ns: u64, flags: u16) {
        if let Some(ref rec) = *self.telemetry.read() {
            rec.record(TelemetryFrame {
                timestamp_ns: self.started_at.elapsed().as_nanos() as u64,
                duration_ns,
                entity_id,
                rss_bytes: 0,
                commit_bytes: 0,
                page_faults: 0,
                cpu_ms: 0,
                phase_id,
                flags,
                _pad: 0,
            });
        }
    }

    /// Returns a reference to the atomic engine metrics collector.
    pub fn metrics(&self) -> &Arc<EngineMetrics> {
        &self.metrics
    }

    /// Captures a point-in-time metrics snapshot.
    pub fn metrics_snapshot(&self) -> MetricsSnapshot {
        self.metrics.snapshot()
    }

    /// Returns the operational health and readiness status for monitoring probes.
    pub fn health_status(&self) -> HealthStatus {
        let mut status = self.health_monitor.status();
        status.resource_tier = self.adaptive_cfg.tier.as_str().to_string();
        status
    }

    /// Returns the default page size derived from adaptive hardware tier configuration.
    pub fn default_page_size(&self) -> usize {
        self.adaptive_cfg.page_size
    }

    /// Returns the adaptive configuration tuned for current hardware.
    pub fn adaptive_config(&self) -> &AdaptiveConfig {
        &self.adaptive_cfg
    }

    /// Returns whether background file watcher is enabled for the detected resource tier.
    pub fn enable_watcher(&self) -> bool {
        self.adaptive_cfg.enable_watcher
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
        let refresh_started = Instant::now();

        let mut modified_rel: Vec<(String, PathBuf)> = Vec::new();
        let mut removed_rel: Vec<String> = Vec::new();

        for path in changed_abs_paths {
            let Some((rel_norm, resolved_path)) = resolve_repo_relative_path(&self.repo_root, path)
            else {
                continue;
            };
            if is_ignored_path(&rel_norm) {
                continue;
            }
            if !is_supported_explorer_file(&resolved_path) {
                continue;
            }
            if resolved_path.is_file() {
                if validate_repo_path(&self.repo_root, Path::new(&rel_norm)).is_ok() {
                    modified_rel.push((rel_norm, resolved_path));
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
        let has_removals = !removed_rel.is_empty();

        for rel in removed_rel {
            if let Some(fid) = path_to_id.remove(&rel) {
                files_map.remove(&fid);
                self.symbol_table.remove_file(fid);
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
                let file_bytes = content.len() as u64;
                let line_count = count_source_lines(&content);
                files_map.insert(
                    fid,
                    CachedExplorerFile {
                        file_id: fid,
                        relative_path: rel,
                        abs_path: full_path,
                        language: None,
                        revision: rev,
                        line_count,
                        file_bytes,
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

            let semantic = match analyzer.analyze_file_incremental_symbols_only(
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
                    abs_path: full_path,
                    language: Some(lang),
                    revision: rev,
                    line_count: count_source_lines(&content),
                    file_bytes: content.len() as u64,
                    tree: None,
                    imports: parsed.imports,
                    syntax_errors_count: parsed.syntax_errors.len(),
                    semantic: Some(semantic),
                    details: rich,
                    schemas: db_ext.schemas,
                    db_operations: db_ext.operations,
                },
            );
        }

        // Re-resolve references on modified files inside the bounded background Rayon pool.
        let name_index = self.symbol_table.build_name_index();
        let resolver = ReferenceResolver::with_index(&self.symbol_table, &name_index);
        let touched_set: HashSet<FileId> = touched_file_ids.iter().copied().collect();
        self.bg_pool.install(|| {
            files_map.par_iter_mut().for_each(|(fid, entry)| {
                if touched_set.contains(fid) {
                    if let Some(ref mut sem) = entry.semantic {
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
            });
        });

        let new_store =
            Self::rebuild_derived_store(files_map, path_to_id, &self.symbol_table, &self.interner);

        // Sync updated symbols into SQLite FTS5 + COLLATE NOCASE
        if !touched_file_ids.is_empty() || has_removals {
            let _ = Self::sync_storage_symbols(
                &self.storage,
                &new_store,
                &self.symbol_table,
                &self.interner,
            );
        }

        self.metrics.set_files_indexed(new_store.files.len());
        self.metrics.set_symbols_indexed(self.symbol_table.len());
        *self.store.write() = new_store;
        self.workflow_cache.write().clear();
        let new_rev = self.revision.fetch_add(1, Ordering::Relaxed) + 1;
        self.record_telemetry(
            TELEMETRY_PHASE_WATCH_REFRESH,
            new_rev,
            refresh_started.elapsed().as_nanos() as u64,
            0,
        );
        Ok(true)
    }

    /// Builds the `GET /api/overview` summary payload.
    pub fn get_overview(&self) -> OverviewResponse {
        self.metrics.record_query();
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
        if all_files.len() > 300 {
            all_files.truncate(300);
        }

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
    ) -> Arc<WorkflowGraphResponse> {
        self.build_workflow_with_scope(
            requested_root_file,
            root_symbol_id,
            max_depth,
            include_db,
            include_unresolved,
            "file",
        )
    }

    /// Projects a layered DAG in either `"file"` scope (root file + cross-file imported modules)
    /// or `"project"` scope (all repository entrypoints, routes, and their downstream flows).
    pub fn build_workflow_with_scope(
        &self,
        requested_root_file: Option<&str>,
        root_symbol_id: Option<u64>,
        max_depth: usize,
        include_db: bool,
        include_unresolved: bool,
        scope: &str,
    ) -> Arc<WorkflowGraphResponse> {
        let normalized_scope = if scope.eq_ignore_ascii_case("project") {
            "project"
        } else {
            "file"
        };
        let depth_limit = max_depth.clamp(1, 12);
        let cache_key: WorkflowCacheKey = (
            requested_root_file.map(|s| s.to_string()),
            root_symbol_id,
            depth_limit,
            include_db,
            include_unresolved,
            normalized_scope.to_string(),
        );

        self.metrics.record_query();
        if let Some(cached) = self.workflow_cache.read().get(&cache_key).cloned() {
            self.metrics.record_cache_hit();
            return cached;
        }
        self.metrics.record_cache_miss();

        let max_nodes = if normalized_scope == "project" {
            DEFAULT_MAX_PROJECT_WORKFLOW_NODES
        } else {
            DEFAULT_MAX_WORKFLOW_NODES
        };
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
            max_nodes,
            include_unresolved,
            schema_by_id,
            nodes_map: HashMap::new(),
            edges_vec: Vec::new(),
            edge_seen: HashSet::new(),
            visited_layer: HashMap::new(),
            visited_files: HashSet::new(),
            queue: VecDeque::new(),
            file_queue: VecDeque::new(),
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
        } else if normalized_scope == "project" {
            self.seed_project_workflow(&mut ctx, include_db, &mut notice);
        } else if let Some(ref root_rel) = chosen_root_file {
            if let Some(&fid) = store.path_to_id.get(root_rel) {
                if let Some(file_entry) = store.files.get(&fid) {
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
                    let internal_imports = self.resolve_file_internal_imports(&store, fid);

                    let has_entry_hub = !mod_calls.is_empty()
                        || !mod_db_ops.is_empty()
                        || !internal_imports.is_empty();
                    if has_entry_hub {
                        let entry_key = format!("entry:{}", fid.as_u32());
                        let (reads, writes) = count_rw(mod_db_ops);
                        ctx.nodes_map.insert(
                            entry_key.clone(),
                            WorkflowNodeDto {
                                id: entry_key.clone(),
                                symbol_id: None,
                                schema_id: None,
                                node_kind: "entrypoint".to_string(),
                                label: format!("{}::__main__", file_short_name(root_rel)),
                                qualified_name: format!("{root_rel}::__main__"),
                                file_path: root_rel.clone(),
                                line: 1,
                                layer: 0,
                                is_async: false,
                                is_entrypoint: true,
                                route: None,
                                param_count: 0,
                                default_param_count: 0,
                                condition_count: 0,
                                input_validators: Vec::new(),
                                return_type: None,
                                db_read_count: reads,
                                db_write_count: writes,
                                callee_count: mod_calls
                                    .iter()
                                    .filter(|c| c.callee_symbol.is_some())
                                    .count()
                                    + internal_imports.len(),
                                caller_count: 0,
                                summary: Some(format!("Project execution root: {root_rel}")),
                                has_more_children: false,
                                confidence: Confidence::Confirmed,
                                is_critical_path: false,
                                downstream_depth: 0,
                                transitive_db_ops: 0,
                                topological_rank: 0,
                            },
                        );

                        for call in mod_calls {
                            self.attach_call_from_node(&mut ctx, &entry_key, 0, call);
                        }

                        if include_db {
                            self.attach_db_ops(&mut ctx, &entry_key, 0, mod_db_ops);
                        }

                        ctx.visited_files.insert(fid);
                        if !internal_imports.is_empty() {
                            ctx.file_queue.push_back((fid, entry_key, 0));
                        }
                    }

                    // Also include declared functions/methods in the root file (e.g. main(), HTTP routes, CLI commands)
                    if let Some(ref sem) = file_entry.semantic {
                        let mut all_file_fns: Vec<SymbolId> = Vec::new();
                        for s_span in &sem.symbols {
                            if let Some(rec) = self.symbol_table.get(s_span.id) {
                                if matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                                    all_file_fns.push(rec.id);
                                }
                            }
                        }

                        // Determine which functions in this file are called by other functions in the same file
                        let mut called_internally: HashSet<SymbolId> = HashSet::new();
                        for &sid in &all_file_fns {
                            if let Some(calls) = store.outgoing_calls.get(&sid) {
                                for call in calls {
                                    if let Some(target_sid) = call.callee_symbol {
                                        if all_file_fns.contains(&target_sid) {
                                            called_internally.insert(target_sid);
                                        }
                                    }
                                }
                            }
                        }

                        // Root functions are those not called by any intra-file callers.
                        // If all functions are called (e.g. mutual recursion), include all.
                        let mut root_fns: Vec<SymbolId> = all_file_fns
                            .iter()
                            .copied()
                            .filter(|sid| !called_internally.contains(sid))
                            .collect();
                        if root_fns.is_empty() {
                            root_fns = all_file_fns;
                        }

                        for sid in root_fns {
                            let raw = sid.as_u64();
                            if ctx.visited_layer.contains_key(&raw) {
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

        // BFS expansion across cross-file imports/routers and call graph up to `depth_limit`
        let mut truncated = false;
        while !ctx.file_queue.is_empty() || !ctx.queue.is_empty() {
            if let Some((src_fid, src_key, layer)) = ctx.file_queue.pop_front() {
                self.expand_file_imports_step(&mut ctx, src_fid, &src_key, layer, &mut truncated);
                continue;
            }

            let Some((caller_raw, layer)) = ctx.queue.pop_front() else {
                break;
            };
            let caller_sid = SymbolId::new(caller_raw);
            let caller_key = format!("sym:{caller_raw}");

            // Attach DB operations and input validators for every visited function (even at boundary layer)
            if include_db {
                if let Some(ops) = store.db_ops_by_symbol.get(&caller_sid) {
                    self.attach_db_ops(&mut ctx, &caller_key, layer, ops);
                }
                self.attach_validators_for_function(&mut ctx, &caller_key, caller_sid, layer);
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

            if ctx.nodes_map.len() >= ctx.max_nodes {
                truncated = true;
                if !outgoing.is_empty() {
                    if let Some(n) = ctx.nodes_map.get_mut(&caller_key) {
                        n.has_more_children = true;
                    }
                }
                continue;
            }

            for call in outgoing {
                if ctx.nodes_map.len() >= ctx.max_nodes {
                    truncated = true;
                    if let Some(n) = ctx.nodes_map.get_mut(&caller_key) {
                        n.has_more_children = true;
                    }
                    break;
                }
                self.attach_call_from_node(&mut ctx, &caller_key, layer, call);
            }
        }

        // Apply Dynamic Programming: optimal topological Sugiyama layering, downstream execution depth,
        // transitive DB reachability, and critical execution path identification.
        let analytics =
            self.apply_dynamic_programming_analytics(&mut ctx.nodes_map, &mut ctx.edges_vec);

        let mut nodes: Vec<WorkflowNodeDto> = ctx.nodes_map.into_values().collect();
        nodes.sort_by(|a, b| {
            a.layer
                .cmp(&b.layer)
                .then(a.file_path.cmp(&b.file_path))
                .then(a.line.cmp(&b.line))
                .then(a.label.cmp(&b.label))
        });

        let resp = Arc::new(WorkflowGraphResponse {
            revision: rev,
            scope: normalized_scope.to_string(),
            root_file: chosen_root_file,
            root_symbol_id,
            max_depth: depth_limit,
            nodes,
            edges: ctx.edges_vec,
            truncated,
            notice,
            critical_path: analytics.critical_path,
            max_execution_depth: analytics.max_execution_depth,
            total_reachable_db_ops: analytics.total_reachable_db_ops,
        });

        {
            let mut cache = self.workflow_cache.write();
            if cache.len() >= self.adaptive_cfg.cache_cap {
                // Bounded memory eviction: prune half of the cache entries when capacity is reached
                let prune_count = (self.adaptive_cfg.cache_cap / 2).max(1);
                let keys_to_remove: Vec<_> = cache.keys().take(prune_count).cloned().collect();
                for k in keys_to_remove {
                    cache.remove(&k);
                }
            }
            cache.insert(cache_key, Arc::clone(&resp));
        }

        resp
    }

    /// Builds the full developer inspection payload for a clicked symbol (`GET /api/symbol/:id`).
    pub fn get_symbol_detail(&self, symbol_id: u64) -> ExplorerResult<SymbolDetailResponse> {
        self.metrics.record_query();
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
        let parameters: Vec<tarkik_semantic::ParameterSpec> = details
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

        // Correlate Pydantic / input validator models and rules for this function
        let mut validators = Vec::new();
        for schema in &store.schemas {
            let schema_matches = parameters.iter().any(|p| {
                p.type_annotation
                    .as_deref()
                    .map(|ann| ann.contains(&schema.name))
                    .unwrap_or(false)
            }) || return_type
                .as_deref()
                .map(|ret| ret.contains(&schema.name))
                .unwrap_or(false);

            if schema_matches {
                let schema_file = store
                    .files
                    .get(&schema.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_else(|| "unknown".to_string());

                for rule in &schema.validation_rules {
                    validators.push(ValidatorDocDto {
                        schema_name: schema.name.clone(),
                        schema_id: Some(schema.id),
                        file_path: schema_file.clone(),
                        line: rule.line,
                        target_field: rule.target.clone(),
                        validator_name: rule.validator_name.clone(),
                        rule_expression: rule.rule_expression.clone(),
                    });
                }
                if schema.validation_rules.is_empty() && !schema.fields.is_empty() {
                    validators.push(ValidatorDocDto {
                        schema_name: schema.name.clone(),
                        schema_id: Some(schema.id),
                        file_path: schema_file,
                        line: schema.line,
                        target_field: "@model".to_string(),
                        validator_name: format!("{}_contract", schema.name),
                        rule_expression: format!("{} fields validated", schema.fields.len()),
                    });
                }
            }
        }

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
            .map(|f| {
                // Lazy on-demand read: source is not retained in memory after graph build.
                fs::read_to_string(&f.abs_path)
                    .map(|src| slice_lines(&src, record.span.start.line, record.span.end.line))
                    .unwrap_or_default()
            })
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
            validators,
            impact,
            source_snippet,
        })
    }

    /// Builds a developer inspection payload for a virtual top-level module entrypoint (`GET /api/entry/:file_id`).
    pub fn get_entry_detail(&self, file_id_raw: u32) -> ExplorerResult<SymbolDetailResponse> {
        self.metrics.record_query();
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
        // Lazy on-demand read: source is not retained in memory after graph build.
        let source_snippet = fs::read_to_string(&file_entry.abs_path)
            .map(|src| slice_lines(&src, 1, end_line))
            .unwrap_or_default();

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
            validators: Vec::new(),
            impact: None,
            source_snippet,
        })
    }

    /// Returns all repository database tables, ORM models, and Pydantic schemas with readers/writers.
    pub fn get_schemas(&self) -> SchemasResponse {
        self.metrics.record_query();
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
        self.metrics.record_query();
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let max_hits = limit.clamp(1, 50);
        let mut hits = Vec::new();
        let q_lower = q.to_ascii_lowercase();
        {
            let store = self.store.read();

            // 1. Match database schema / table names directly (fast substring match)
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
        }

        // 2. SQLite FTS5 trigram + COLLATE NOCASE search over symbols
        // Lock-order invariant: never hold `self.store` RwLock across a `StorageEngine` query/flush barrier.
        if let Ok(fts_hits) = self.storage.search_symbols(q, max_hits) {
            let store = self.store.read();
            for r in fts_hits {
                let rec = self.symbol_table.get(r.symbol_id);
                let line = rec.as_ref().map(|rec| rec.span.start.line).unwrap_or(1);
                let preview = rec.and_then(|rec| rec.docstring.or(rec.signature));
                let file_path = store
                    .files
                    .get(&r.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_default();
                hits.push(SearchHitDto {
                    hit_type: "symbol".to_string(),
                    symbol_id: Some(r.symbol_id.as_u64()),
                    schema_id: None,
                    name: r.name,
                    qualified_name: r.qualified_name,
                    kind: r.kind,
                    file_path,
                    line,
                    preview,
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
        self.export_standalone_html_with_scope(root_file, max_depth, "file")
    }

    /// Exports a portable standalone single-file HTML snapshot in the requested workflow scope.
    pub fn export_standalone_html_with_scope(
        &self,
        root_file: Option<&str>,
        max_depth: usize,
        scope: &str,
    ) -> ExplorerResult<String> {
        let overview = self.get_overview();
        let workflow = self.build_workflow_with_scope(
            root_file.or(overview.active_root_file.as_deref()),
            None,
            max_depth,
            true,
            false,
            scope,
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

    /// Generates clean, formatted Markdown technical documentation (`.md`) including
    /// architecture overview, Mermaid execution workflow, entrypoints, DB schemas,
    /// and per-function documentation (parameters, defaults, passed args, conditions, DB shapes).
    pub fn export_markdown_docs(
        &self,
        root_file: Option<&str>,
        max_depth: usize,
        full_project: bool,
    ) -> ExplorerResult<String> {
        Ok(crate::markdown::render_markdown_docs(
            self,
            root_file,
            max_depth,
            full_project,
        ))
    }

    /// Evaluates the Dynamic Programming critical execution path through the repository workflow.
    pub fn get_critical_path_analysis(
        &self,
        requested_root_file: Option<&str>,
        depth: usize,
        scope: &str,
    ) -> CriticalPathAnalysis {
        let wf =
            self.build_workflow_with_scope(requested_root_file, None, depth, true, false, scope);
        let mut steps = Vec::new();
        let mut total_db = 0;
        let mut total_conds = 0;

        let node_map: HashMap<&str, &WorkflowNodeDto> =
            wf.nodes.iter().map(|n| (n.id.as_str(), n)).collect();

        let crit_edges: HashMap<(&str, &str), &WorkflowEdgeDto> = wf
            .edges
            .iter()
            .filter(|e| e.is_critical_path)
            .map(|e| ((e.source.as_str(), e.target.as_str()), e))
            .collect();

        for (idx, node_id) in wf.critical_path.iter().enumerate() {
            if let Some(node) = node_map.get(node_id.as_str()) {
                let cond = if idx > 0 {
                    let prev_id = &wf.critical_path[idx - 1];
                    crit_edges
                        .get(&(prev_id.as_str(), node_id.as_str()))
                        .and_then(|e| e.condition.clone())
                } else {
                    None
                };

                let ops = node.db_read_count + node.db_write_count;
                total_db += ops;
                total_conds += node.condition_count;

                steps.push(CriticalPathStep {
                    step: idx,
                    node_id: node.id.clone(),
                    label: node.label.clone(),
                    location: format!("{}:{}", node.file_path, node.line),
                    node_kind: node.node_kind.clone(),
                    condition: cond,
                    db_ops_count: ops,
                    cumulative_weight: 1.0 + (total_db as f64 * 2.0) + (total_conds as f64 * 0.5),
                });
            }
        }

        let root_name = wf
            .root_file
            .clone()
            .unwrap_or_else(|| "(all entrypoints)".to_string());

        CriticalPathAnalysis {
            revision: wf.revision,
            root: root_name,
            path_node_ids: wf.critical_path.clone(),
            total_hops: steps.len(),
            total_db_operations: total_db,
            total_conditions: total_conds,
            steps,
        }
    }

    /// Extracts strongly connected components (recursive cycle clusters) detected in the call graph.
    pub fn get_scc_analysis(&self) -> SccAnalysisResponse {
        self.metrics.record_query();
        let store = self.store.read();
        let rev = self.current_revision();
        let mut clusters = Vec::with_capacity(store.cycles.len());
        let mut total_cyclic = 0;
        let mut member_names = Vec::new();
        let mut member_ids = Vec::new();

        for (idx, cycle) in store.cycles.iter().enumerate() {
            if cycle.len() >= 2 {
                total_cyclic += cycle.len();
                member_names.clear();
                member_names.reserve(cycle.len());
                member_ids.clear();
                member_ids.reserve(cycle.len());

                for sid in cycle {
                    member_ids.push(sid.as_u64());
                    let name = self
                        .symbol_table
                        .get(*sid)
                        .and_then(|rec| self.interner.resolve(rec.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("sym:{}", sid.as_u64()));
                    member_names.push(name);
                }

                clusters.push(SccClusterDto {
                    cluster_id: idx,
                    size: cycle.len(),
                    member_names: member_names.clone(),
                    member_symbol_ids: member_ids.clone(),
                });
            }
        }

        SccAnalysisResponse {
            revision: rev,
            total_clusters: clusters.len(),
            total_cyclic_functions: total_cyclic,
            clusters,
        }
    }

    /// Applies 4-pass Dynamic Programming optimization:
    /// 1. Optimal Sugiyama topological layering (longest forward path DP)
    /// 2. Downstream execution depth DP
    /// 3. Transitive database reachability DP
    /// 4. Critical execution path identification DP
    fn apply_dynamic_programming_analytics(
        &self,
        nodes_map: &mut HashMap<String, WorkflowNodeDto>,
        edges_vec: &mut [WorkflowEdgeDto],
    ) -> DpWorkflowAnalytics {
        if nodes_map.is_empty() {
            return DpWorkflowAnalytics {
                critical_path: Vec::new(),
                max_execution_depth: 0,
                total_reachable_db_ops: 0,
            };
        }

        let mut adj: HashMap<String, Vec<String>> = HashMap::new();
        let mut rev_adj: HashMap<String, Vec<String>> = HashMap::new();
        let mut in_degrees: HashMap<String, usize> = HashMap::new();

        for node_id in nodes_map.keys() {
            adj.entry(node_id.clone()).or_default();
            rev_adj.entry(node_id.clone()).or_default();
            in_degrees.entry(node_id.clone()).or_insert(0);
        }

        for edge in edges_vec.iter() {
            if !edge.is_cycle
                && nodes_map.contains_key(&edge.source)
                && nodes_map.contains_key(&edge.target)
            {
                adj.entry(edge.source.clone())
                    .or_default()
                    .push(edge.target.clone());
                rev_adj
                    .entry(edge.target.clone())
                    .or_default()
                    .push(edge.source.clone());
                *in_degrees.entry(edge.target.clone()).or_insert(0) += 1;
            }
        }

        let node_ids: Vec<String> = nodes_map.keys().cloned().collect();

        // 1. Sugiyama Optimal Topological Layering via DP
        let mut memo_layer: HashMap<String, usize> = HashMap::new();
        let mut visiting: HashSet<String> = HashSet::new();
        let mut max_execution_depth = 0;

        for id in &node_ids {
            let rank = dp_compute_topological_rank(
                id,
                &rev_adj,
                nodes_map,
                &mut memo_layer,
                &mut visiting,
            );
            if let Some(node) = nodes_map.get_mut(id) {
                node.layer = rank;
                node.topological_rank = rank;
                max_execution_depth = max_execution_depth.max(rank);
            }
        }

        // 2. Downstream Execution Depth via DP
        let mut memo_downstream: HashMap<String, usize> = HashMap::new();
        visiting.clear();
        for id in &node_ids {
            let d = dp_compute_downstream_depth(
                id,
                &adj,
                nodes_map,
                &mut memo_downstream,
                &mut visiting,
            );
            if let Some(node) = nodes_map.get_mut(id) {
                node.downstream_depth = d;
            }
        }

        // 3. Transitive Database Reachability via DP
        let mut memo_transitive_db: HashMap<String, HashSet<String>> = HashMap::new();
        visiting.clear();
        let mut all_unique_db_ops = HashSet::new();
        for id in &node_ids {
            let db_set = dp_compute_transitive_db(
                id,
                &adj,
                nodes_map,
                &mut memo_transitive_db,
                &mut visiting,
            );
            let count = db_set.len();
            if let Some(node) = nodes_map.get_mut(id) {
                node.transitive_db_ops = count;
            }
            all_unique_db_ops.extend(db_set);
        }
        let total_reachable_db_ops = all_unique_db_ops.len();

        // 4. Critical Execution Path Analysis via DP
        let mut memo_crit: HashMap<String, (f64, Option<String>)> = HashMap::new();
        visiting.clear();

        let mut entrypoint_candidates: Vec<String> = nodes_map
            .values()
            .filter(|n| *in_degrees.get(&n.id).unwrap_or(&0) == 0)
            .map(|n| n.id.clone())
            .collect();
        if entrypoint_candidates.is_empty() {
            entrypoint_candidates = nodes_map
                .values()
                .filter(|n| n.is_entrypoint)
                .map(|n| n.id.clone())
                .collect();
        }
        if entrypoint_candidates.is_empty() {
            entrypoint_candidates = node_ids;
        }

        let mut best_start_id: Option<String> = None;
        let mut best_start_weight = -1.0;

        for ep in &entrypoint_candidates {
            let (w, _) =
                dp_compute_critical_path(ep, &adj, nodes_map, &mut memo_crit, &mut visiting);
            if w > best_start_weight {
                best_start_weight = w;
                best_start_id = Some(ep.clone());
            }
        }

        let mut critical_path: Vec<String> = Vec::new();
        let mut curr = best_start_id;
        let mut seen_path = HashSet::new();

        while let Some(curr_id) = curr {
            if !seen_path.insert(curr_id.clone()) {
                break;
            }
            critical_path.push(curr_id.clone());
            if let Some((_, next_opt)) = memo_crit.get(&curr_id) {
                curr = next_opt.clone();
            } else {
                break;
            }
        }

        let crit_set: HashSet<&str> = critical_path.iter().map(String::as_str).collect();
        for node in nodes_map.values_mut() {
            if crit_set.contains(node.id.as_str()) {
                node.is_critical_path = true;
            }
        }

        for i in 0..critical_path.len().saturating_sub(1) {
            let src = &critical_path[i];
            let dst = &critical_path[i + 1];
            for edge in edges_vec.iter_mut() {
                if edge.source == *src && edge.target == *dst {
                    edge.is_critical_path = true;
                }
            }
        }

        DpWorkflowAnalytics {
            critical_path,
            max_execution_depth,
            total_reachable_db_ops,
        }
    }

    /// Lists all indexed files paired with their top-level module entry file ID (if any)
    /// and ordered callable symbol IDs (`Function` / `Method`), for technical doc export.
    pub(crate) fn project_callable_ids_by_file(&self) -> Vec<(String, Option<u32>, Vec<u64>)> {
        let store = self.store.read();
        let mut entries: Vec<(&String, &FileId)> = store.path_to_id.iter().collect();
        entries.sort_by(|a, b| a.0.cmp(b.0));

        let mut result = Vec::with_capacity(entries.len());
        let mut fn_ids: Vec<(u32, u64)> = Vec::with_capacity(16);
        for (rel_path, fid) in entries {
            let Some(file_entry) = store.files.get(fid) else {
                continue;
            };
            let has_mod_entry = store
                .module_calls_by_file
                .get(fid)
                .is_some_and(|v| !v.is_empty())
                || store
                    .db_ops_by_module
                    .get(fid)
                    .is_some_and(|v| !v.is_empty());
            fn_ids.clear();
            if let Some(ref sem) = file_entry.semantic {
                for s_span in &sem.symbols {
                    if let Some(rec) = self.symbol_table.get(s_span.id) {
                        if matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                            fn_ids.push((rec.span.start.line, rec.id.as_u64()));
                        }
                    }
                }
            }
            fn_ids.sort_unstable();
            let ordered_ids = fn_ids.iter().map(|(_, id)| *id).collect();
            result.push((
                rel_path.clone(),
                has_mod_entry.then_some(fid.as_u32()),
                ordered_ids,
            ));
        }
        result
    }

    fn seed_project_workflow(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        include_db: bool,
        notice: &mut Option<String>,
    ) {
        let non_test: Vec<&crate::models::EntrypointSummary> = ctx
            .store
            .entrypoints
            .iter()
            .filter(|e| !is_test_path(&e.file_path))
            .collect();
        let chosen: Vec<&crate::models::EntrypointSummary> = if non_test.is_empty() {
            ctx.store.entrypoints.iter().collect()
        } else {
            non_test
        };

        for ep in chosen.into_iter().take(48) {
            if ctx.nodes_map.len() >= ctx.max_nodes {
                break;
            }
            if ep.symbol_id > 0 {
                let sid = SymbolId::new(ep.symbol_id);
                if ctx.visited_layer.contains_key(&ep.symbol_id) {
                    continue;
                }
                if let Some(dto) = self.make_symbol_node_dto(ctx.store, sid, 0, true, false) {
                    if let Some(rec) = self.symbol_table.get(sid) {
                        ctx.visited_files.insert(rec.file_id);
                    }
                    ctx.nodes_map.insert(dto.id.clone(), dto);
                    ctx.visited_layer.insert(ep.symbol_id, 0);
                    ctx.queue.push_back((ep.symbol_id, 0));
                }
            } else if let Some(&fid) = ctx.store.path_to_id.get(&ep.file_path) {
                let entry_key = format!("entry:{}", fid.as_u32());
                if !ctx.nodes_map.contains_key(&entry_key) {
                    let mod_calls = ctx
                        .store
                        .module_calls_by_file
                        .get(&fid)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let mod_db_ops = ctx
                        .store
                        .db_ops_by_module
                        .get(&fid)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]);
                    let (reads, writes) = count_rw(mod_db_ops);
                    ctx.nodes_map.insert(
                        entry_key.clone(),
                        WorkflowNodeDto {
                            id: entry_key.clone(),
                            symbol_id: None,
                            schema_id: None,
                            node_kind: "entrypoint".to_string(),
                            label: format!("{}::__main__", file_short_name(&ep.file_path)),
                            qualified_name: format!("{}::__main__", ep.file_path),
                            file_path: ep.file_path.clone(),
                            line: ep.line.max(1),
                            layer: 0,
                            is_async: false,
                            is_entrypoint: true,
                            route: ep.route.clone(),
                            param_count: 0,
                            default_param_count: 0,
                            condition_count: 0,
                            input_validators: Default::default(),
                            return_type: None,
                            db_read_count: reads,
                            db_write_count: writes,
                            callee_count: mod_calls
                                .iter()
                                .filter(|c| c.callee_symbol.is_some())
                                .count(),
                            caller_count: 0,
                            summary: Some(format!("Project execution root: {}", ep.file_path)),
                            has_more_children: false,
                            confidence: Confidence::Confirmed,
                            is_critical_path: false,
                            downstream_depth: 0,
                            transitive_db_ops: 0,
                            topological_rank: 0,
                        },
                    );
                    for call in mod_calls {
                        self.attach_call_from_node(ctx, &entry_key, 0, call);
                    }
                    if include_db {
                        self.attach_db_ops(ctx, &entry_key, 0, mod_db_ops);
                    }
                    ctx.visited_files.insert(fid);
                    ctx.file_queue.push_back((fid, entry_key, 0));
                }
            }
        }

        // Fallback if repository has no route decorators / `main` symbols yet
        if ctx.nodes_map.is_empty() {
            for cand in ctx.store.root_candidates.iter().take(12) {
                if let Some(&fid) = ctx.store.path_to_id.get(&cand.file_path) {
                    for sid in self.priority_file_callables(ctx.store, fid, 6) {
                        let raw = sid.as_u64();
                        if ctx.visited_layer.contains_key(&raw) {
                            continue;
                        }
                        if let Some(dto) = self.make_symbol_node_dto(ctx.store, sid, 0, true, false)
                        {
                            ctx.nodes_map.insert(dto.id.clone(), dto);
                            ctx.visited_layer.insert(raw, 0);
                            ctx.queue.push_back((raw, 0));
                        }
                    }
                }
            }
        }

        if ctx.nodes_map.is_empty() {
            *notice = Some("No callable symbols or entrypoints found in repository.".to_string());
        }
    }

    fn expand_file_imports_step(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        src_fid: FileId,
        src_key: &str,
        layer: usize,
        truncated: &mut bool,
    ) {
        let imports = self.resolve_file_internal_imports(ctx.store, src_fid);
        if imports.is_empty() {
            return;
        }
        if layer >= ctx.depth_limit {
            *truncated = true;
            if let Some(n) = ctx.nodes_map.get_mut(src_key) {
                n.has_more_children = true;
            }
            return;
        }
        if ctx.nodes_map.len() >= ctx.max_nodes {
            *truncated = true;
            if let Some(n) = ctx.nodes_map.get_mut(src_key) {
                n.has_more_children = true;
            }
            return;
        }

        let next_layer = layer + 1;
        for (target_fid, imp) in imports {
            if ctx.nodes_map.len() >= ctx.max_nodes {
                *truncated = true;
                if let Some(n) = ctx.nodes_map.get_mut(src_key) {
                    n.has_more_children = true;
                }
                break;
            }
            let Some(target_file) = ctx.store.files.get(&target_fid) else {
                continue;
            };

            // 1) Attach specifically imported callable functions directly as outgoing links
            if !imp.imported_symbols.is_empty() {
                if let Some(ref sem) = target_file.semantic {
                    for sym_name in &imp.imported_symbols {
                        let sym_clean = sym_name.trim();
                        if sym_clean.is_empty() {
                            continue;
                        }
                        for s_span in &sem.symbols {
                            if let Some(rec) = self.symbol_table.get(s_span.id) {
                                if !matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                                    continue;
                                }
                                let rec_name = self.interner.resolve(rec.name);
                                if rec_name.as_deref() == Some(sym_clean) {
                                    let target_raw = rec.id.as_u64();
                                    let target_key = format!("sym:{target_raw}");
                                    let is_cycle = ctx
                                        .visited_layer
                                        .get(&target_raw)
                                        .is_some_and(|&prev| prev <= layer);
                                    if let std::collections::hash_map::Entry::Vacant(e) =
                                        ctx.visited_layer.entry(target_raw)
                                    {
                                        if let Some(dto) = self.make_symbol_node_dto(
                                            ctx.store,
                                            rec.id,
                                            next_layer,
                                            false,
                                            next_layer >= ctx.depth_limit,
                                        ) {
                                            ctx.nodes_map.insert(target_key.clone(), dto);
                                            e.insert(next_layer);
                                            ctx.queue.push_back((target_raw, next_layer));
                                        } else {
                                            continue;
                                        }
                                    }
                                    let ek = (
                                        src_key.to_string(),
                                        target_key.clone(),
                                        "IMPORTS".to_string(),
                                        1,
                                    );
                                    if ctx.edge_seen.insert(ek) {
                                        ctx.edges_vec.push(WorkflowEdgeDto {
                                            id: format!("e:{src_key}->{target_key}:imp"),
                                            source: src_key.to_string(),
                                            target: target_key,
                                            kind: "CALLS".to_string(),
                                            label: Some("import".to_string()),
                                            condition: None,
                                            branch_kind: None,
                                            line: 1,
                                            confidence: Confidence::Confirmed,
                                            is_cycle,
                                            is_critical_path: false,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 2) Attach route handlers & entrypoint functions directly to caller (Function -> Function)
            let target_sub_imports = self.resolve_file_internal_imports(ctx.store, target_fid);
            let target_callables = self.priority_file_callables(ctx.store, target_fid, 12);

            if next_layer < ctx.depth_limit {
                for sid in &target_callables {
                    if ctx.nodes_map.len() >= ctx.max_nodes {
                        *truncated = true;
                        if let Some(n) = ctx.nodes_map.get_mut(src_key) {
                            n.has_more_children = true;
                        }
                        break;
                    }
                    let raw = sid.as_u64();
                    let fn_key = format!("sym:{raw}");
                    let is_cycle = ctx
                        .visited_layer
                        .get(&raw)
                        .is_some_and(|&prev| prev <= layer);

                    if let std::collections::hash_map::Entry::Vacant(e) =
                        ctx.visited_layer.entry(raw)
                    {
                        if let Some(dto) = self.make_symbol_node_dto(
                            ctx.store,
                            *sid,
                            next_layer,
                            false,
                            next_layer >= ctx.depth_limit,
                        ) {
                            ctx.nodes_map.insert(fn_key.clone(), dto);
                            e.insert(next_layer);
                            ctx.queue.push_back((raw, next_layer));
                        } else {
                            continue;
                        }
                    }

                    let is_route = ctx
                        .store
                        .symbol_details
                        .get(sid)
                        .and_then(|d| d.route.as_ref());
                    let rel_kind = if is_route.is_some() {
                        "MOUNTS_ROUTE".to_string()
                    } else {
                        "CALLS".to_string()
                    };
                    let edge_label = is_route
                        .map(|r| format!("{} {}", r.kind, r.path))
                        .or_else(|| Some(truncate_str(&imp.module_path, 30)));

                    let ek = (src_key.to_string(), fn_key.clone(), rel_kind.clone(), 1);
                    if ctx.edge_seen.insert(ek) {
                        ctx.edges_vec.push(WorkflowEdgeDto {
                            id: format!("e:{src_key}->{fn_key}:route"),
                            source: src_key.to_string(),
                            target: fn_key,
                            kind: rel_kind,
                            label: edge_label,
                            condition: None,
                            branch_kind: None,
                            line: 1,
                            confidence: Confidence::Confirmed,
                            is_cycle,
                            is_critical_path: false,
                        });
                    }
                }
            } else if !target_callables.is_empty() {
                *truncated = true;
            }

            // 3) Recurse into nested router sub-imports directly mounting under src_key
            if ctx.visited_files.insert(target_fid) && !target_sub_imports.is_empty() {
                ctx.file_queue
                    .push_back((target_fid, src_key.to_string(), next_layer));
            }
        }
    }

    fn resolve_imports_from_file_data(
        src_file: &CachedExplorerFile,
        path_to_id: &HashMap<String, FileId>,
    ) -> Vec<(FileId, ImportInfo)> {
        let src_dir = Path::new(&src_file.relative_path)
            .parent()
            .unwrap_or_else(|| Path::new(""));

        let mut seen = HashSet::new();
        let mut resolved = Vec::new();
        let mut stems: Vec<String> = Vec::with_capacity(4);

        for imp in &src_file.imports {
            let raw = imp.module_path.trim();
            if raw.is_empty() {
                continue;
            }

            stems.clear();
            let dots = raw.chars().take_while(|&c| c == '.').count();
            if dots > 0 {
                let mut base = src_dir.to_path_buf();
                for _ in 1..dots {
                    base.pop();
                }
                let rest = raw[dots..].trim().replace(['.', ':'], "/");
                let rest = rest.trim_matches('/');
                let combined = if rest.is_empty() {
                    base.to_string_lossy().replace('\\', "/")
                } else if base.as_os_str().is_empty() {
                    rest.to_string()
                } else {
                    format!("{}/{}", base.to_string_lossy().replace('\\', "/"), rest)
                };
                if !combined.is_empty() {
                    stems.push(combined);
                }
            } else {
                let cleaned = raw
                    .strip_prefix("crate::")
                    .or_else(|| raw.strip_prefix("super::"))
                    .or_else(|| raw.strip_prefix("self::"))
                    .unwrap_or(raw)
                    .replace("::", "/")
                    .replace('.', "/");
                let cleaned = cleaned.trim_matches('/').to_string();
                if !cleaned.is_empty() {
                    if raw.starts_with("self::") && !src_dir.as_os_str().is_empty() {
                        stems.push(format!(
                            "{}/{}",
                            src_dir.to_string_lossy().replace('\\', "/"),
                            cleaned
                        ));
                    }
                    stems.push(cleaned);
                }
            }

            // Expand `from pkg import submodule` candidates
            let base_stems = stems.clone();
            for stem in base_stems {
                for sym in &imp.imported_symbols {
                    let s = sym.trim();
                    if !s.is_empty() && s != "*" {
                        stems.push(format!("{stem}/{s}"));
                    }
                }
            }

            for stem in &stems {
                let candidates = [
                    format!("{stem}.py"),
                    format!("{stem}/__init__.py"),
                    format!("{stem}.rs"),
                    format!("{stem}/mod.rs"),
                    format!("src/{stem}.rs"),
                    format!("src/{stem}/mod.rs"),
                ];
                for cand in candidates {
                    if let Some(&fid) = path_to_id.get(&cand) {
                        if fid != src_file.file_id && seen.insert(fid) {
                            resolved.push((fid, imp.clone()));
                        }
                    }
                }
            }
        }

        resolved
    }

    fn resolve_file_internal_imports<'a>(
        &self,
        store: &'a ExplorerStore,
        source_fid: FileId,
    ) -> Vec<(FileId, &'a ImportInfo)> {
        if let Some(list) = store.internal_imports_cache.get(&source_fid) {
            return list.iter().map(|(fid, imp)| (*fid, imp)).collect();
        }
        let Some(src_file) = store.files.get(&source_fid) else {
            return Vec::new();
        };
        let resolved = Self::resolve_imports_from_file_data(src_file, &store.path_to_id);
        resolved
            .into_iter()
            .filter_map(|(fid, imp)| {
                let matching = src_file
                    .imports
                    .iter()
                    .find(|i| i.module_path == imp.module_path)?;
                Some((fid, matching))
            })
            .collect()
    }

    fn priority_file_callables(
        &self,
        store: &ExplorerStore,
        fid: FileId,
        limit: usize,
    ) -> Vec<SymbolId> {
        if let Some(cached) = store.priority_callables_cache.get(&fid) {
            return cached.iter().copied().take(limit).collect();
        }
        let Some(file_entry) = store.files.get(&fid) else {
            return Vec::new();
        };
        let Some(ref sem) = file_entry.semantic else {
            return Vec::new();
        };

        let mut ranked: Vec<(u8, u32, SymbolId)> = Vec::new();
        for s_span in &sem.symbols {
            let Some(rec) = self.symbol_table.get(s_span.id) else {
                continue;
            };
            if !matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                continue;
            }
            let name = self.interner.resolve(rec.name);
            let name_str = name.as_deref().unwrap_or("");
            if name_str.starts_with("test_") {
                continue;
            }
            let has_route = store
                .symbol_details
                .get(&rec.id)
                .is_some_and(|d| d.route.is_some());
            let priority = if has_route {
                0
            } else if matches!(name_str, "main" | "create_app" | "app" | "run" | "cli") {
                1
            } else {
                2
            };
            ranked.push((priority, rec.span.start.line, rec.id));
        }
        ranked.sort_by_key(|(p, l, id)| (*p, *l, id.as_u64()));
        ranked
            .into_iter()
            .take(limit)
            .map(|(_, _, id)| id)
            .collect()
    }

    fn attach_call_from_node(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        source_key: &str,
        source_layer: usize,
        call: &CallSiteRecord,
    ) {
        let arg_label = format_passed_args_preview(&call.passed_arguments);
        let branch_kind = call.branch_condition.as_ref().map(|c| {
            let lower = c.trim().to_ascii_lowercase();
            if lower.starts_with("if ") || lower == "if" {
                "if".to_string()
            } else if lower.starts_with("elif ") || lower == "elif" {
                "elif".to_string()
            } else if lower.starts_with("else") {
                "else".to_string()
            } else if lower.starts_with("case ") || lower.starts_with("match ") {
                "match".to_string()
            } else if lower.starts_with("try") || lower.starts_with("except") {
                "try".to_string()
            } else {
                "branch".to_string()
            }
        });

        match call.callee_symbol {
            Some(target_sid) => {
                let target_raw = target_sid.as_u64();
                let target_key = format!("sym:{target_raw}");
                let next_layer = source_layer + 1;

                let is_cycle = if let Some(source_sid) = source_key
                    .strip_prefix("sym:")
                    .and_then(|s| s.parse::<u64>().ok())
                    .map(SymbolId::new)
                {
                    source_sid == target_sid
                        || ctx
                            .store
                            .cycles
                            .iter()
                            .any(|c| c.contains(&source_sid) && c.contains(&target_sid))
                } else if let Some(&prev_layer) = ctx.visited_layer.get(&target_raw) {
                    prev_layer < source_layer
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
                        label: arg_label.clone(),
                        condition: call.branch_condition.clone(),
                        branch_kind: branch_kind.clone(),
                        line: call.line,
                        confidence: call.confidence,
                        is_cycle,
                        is_critical_path: false,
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
                        input_validators: Vec::new(),
                        return_type: None,
                        db_read_count: 0,
                        db_write_count: 0,
                        callee_count: 0,
                        caller_count: 1,
                        summary: Some("External or dynamically resolved call target".to_string()),
                        has_more_children: false,
                        confidence: Confidence::Unresolved,
                        is_critical_path: false,
                        downstream_depth: 0,
                        transitive_db_ops: 0,
                        topological_rank: next_layer,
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
                        condition: call.branch_condition.clone(),
                        branch_kind,
                        line: call.line,
                        confidence: Confidence::Unresolved,
                        is_cycle: false,
                        is_critical_path: false,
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
                    input_validators: Default::default(),
                    return_type: None,
                    db_read_count: 0,
                    db_write_count: 0,
                    callee_count: 0,
                    caller_count: 1,
                    summary: Some(format!("{field_count} columns/fields")),
                    has_more_children: false,
                    confidence: op.confidence,
                    is_critical_path: false,
                    downstream_depth: 0,
                    transitive_db_ops: 1,
                    topological_rank: db_layer,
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
                    condition: None,
                    branch_kind: None,
                    line: op.line,
                    confidence: op.confidence,
                    is_cycle: false,
                    is_critical_path: false,
                });
            }
        }
    }

    fn attach_validators_for_function(
        &self,
        ctx: &mut WorkflowBuildCtx<'_>,
        source_key: &str,
        sid: SymbolId,
        source_layer: usize,
    ) {
        let Some(det) = ctx.store.symbol_details.get(&sid) else {
            return;
        };

        let val_layer = source_layer + 1;
        for schema in &ctx.store.schemas {
            let matches_param = det.parameters.iter().any(|p| {
                p.type_annotation
                    .as_deref()
                    .map(|ann| ann.contains(&schema.name))
                    .unwrap_or(false)
            });

            if matches_param {
                let val_key = format!("val:{}", schema.id);
                let fpath = ctx
                    .store
                    .files
                    .get(&schema.file_id)
                    .map(|f| f.relative_path.clone())
                    .unwrap_or_else(|| "unknown".to_string());

                if let std::collections::hash_map::Entry::Vacant(entry) =
                    ctx.nodes_map.entry(val_key.clone())
                {
                    entry.insert(WorkflowNodeDto {
                        id: val_key.clone(),
                        symbol_id: None,
                        schema_id: Some(schema.id),
                        node_kind: "validator".to_string(),
                        label: schema.name.clone(),
                        qualified_name: format!("{} ({:?})", schema.name, schema.kind),
                        file_path: fpath,
                        line: schema.line,
                        layer: val_layer,
                        is_async: false,
                        is_entrypoint: false,
                        route: None,
                        param_count: schema.fields.len(),
                        default_param_count: 0,
                        condition_count: schema.validation_rules.len(),
                        input_validators: Default::default(),
                        return_type: None,
                        db_read_count: 0,
                        db_write_count: 0,
                        callee_count: 0,
                        caller_count: 1,
                        summary: Some(format!(
                            "{} fields, {} validation rules",
                            schema.fields.len(),
                            schema.validation_rules.len()
                        )),
                        has_more_children: false,
                        confidence: Confidence::Confirmed,
                        is_critical_path: false,
                        downstream_depth: 0,
                        transitive_db_ops: 0,
                        topological_rank: val_layer,
                    });
                }

                let ek = (
                    source_key.to_string(),
                    val_key.clone(),
                    "VALIDATES_WITH".to_string(),
                    schema.line,
                );
                if ctx.edge_seen.insert(ek) {
                    ctx.edges_vec.push(WorkflowEdgeDto {
                        id: format!("e:{source_key}->{val_key}:val"),
                        source: source_key.to_string(),
                        target: val_key,
                        kind: "VALIDATES_WITH".to_string(),
                        label: Some("validates payload".to_string()),
                        condition: None,
                        branch_kind: None,
                        line: schema.line,
                        confidence: Confidence::Confirmed,
                        is_cycle: false,
                        is_critical_path: false,
                    });
                }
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
        let return_type = det.and_then(|d| d.return_type.clone());

        let input_validators = store
            .symbol_validators
            .get(&sid)
            .cloned()
            .unwrap_or_default();

        let db_ops = store
            .db_ops_by_symbol
            .get(&sid)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let (db_read_count, db_write_count) = count_rw(db_ops);

        let callee_count = store.callee_counts.get(&sid).copied().unwrap_or(0);
        let caller_count = store.caller_counts.get(&sid).copied().unwrap_or(0);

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
            input_validators,
            return_type,
            db_read_count,
            db_write_count,
            callee_count,
            caller_count,
            summary,
            has_more_children: at_boundary && callee_count > 0,
            confidence: rec.confidence,
            is_critical_path: false,
            downstream_depth: 0,
            transitive_db_ops: 0,
            topological_rank: layer,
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
            condition: site.branch_condition.clone(),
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
            condition: site.branch_condition.clone(),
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

        // Build ProcessedFileReport vec & call-site maps — pre-sized from known file count
        let n_files = files.len();
        // Estimate ~8 symbols per file on average for initial capacity
        let est_syms = n_files.saturating_mul(8).max(64);
        let mut processed_reports = Vec::with_capacity(n_files);
        let mut symbol_details: HashMap<SymbolId, SymbolDetails> = HashMap::with_capacity(est_syms);
        let mut symbol_paths: HashMap<SymbolId, String> = HashMap::with_capacity(est_syms);
        let mut outgoing_calls: HashMap<SymbolId, Vec<CallSiteRecord>> =
            HashMap::with_capacity(est_syms);
        let mut incoming_calls: HashMap<SymbolId, Vec<CallSiteRecord>> =
            HashMap::with_capacity(est_syms);
        let mut module_calls_by_file: HashMap<FileId, Vec<CallSiteRecord>> =
            HashMap::with_capacity(n_files);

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

            if let Some(lang) = f.language {
                processed_reports.push(ProcessedFileReport {
                    relative_path: f.relative_path.clone(),
                    revision: f.revision.clone(),
                    language: lang,
                    size_bytes: f.file_bytes,
                    line_count: f.line_count,
                    semantic: SemanticFileSummary {
                        file_id: f.file_id,
                        symbols: Default::default(),
                        references: Default::default(),
                        scope_tree: ScopeTree::default(),
                        confirmed_references: 0,
                        inferred_references: 0,
                        unresolved_references: 0,
                        external_references: 0,
                    },
                    imports: Default::default(),
                    oop_relations: Vec::new(),
                    syntax_errors_count: f.syntax_errors_count,
                });
            }
        }

        // Build ingestion reference metrics directly from cached files without duplicating ASTs
        let total_symbols_indexed = symbol_table.len();
        let (mut confirmed_refs, mut inferred_refs) = (0usize, 0usize);
        for f in files.values() {
            if let Some(ref sem) = f.semantic {
                confirmed_refs += sem.confirmed_references;
                inferred_refs += sem.inferred_references;
            }
        }

        let mut graph =
            TarkikGraph::with_capacity(total_symbols_indexed, confirmed_refs + inferred_refs);
        symbol_table.for_each_record(|rec| {
            GraphBuilder::ingest_symbol_record(&mut graph, rec);
        });
        for f in files.values() {
            if let Some(ref sem) = f.semantic {
                GraphBuilder::ingest_references_slice(
                    &mut graph,
                    &f.revision,
                    &sem.symbols,
                    &sem.references,
                );
            }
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

        let callee_counts: HashMap<SymbolId, usize> = outgoing_calls
            .iter()
            .map(|(&sid, calls)| {
                (
                    sid,
                    calls.iter().filter(|c| c.callee_symbol.is_some()).count(),
                )
            })
            .collect();
        let caller_counts: HashMap<SymbolId, usize> = incoming_calls
            .iter()
            .map(|(&sid, calls)| (sid, calls.len()))
            .collect();

        let mut symbol_validators: HashMap<SymbolId, Vec<String>> = HashMap::new();
        let schema_name_set: HashSet<&str> = all_schemas.iter().map(|s| s.name.as_str()).collect();

        let mut vals = Vec::with_capacity(4);
        for (&sid, det) in &symbol_details {
            vals.clear();
            for param in &det.parameters {
                if let Some(ann) = &param.type_annotation {
                    for token in ann.split(|c: char| !c.is_alphanumeric() && c != '_') {
                        let token_trim = token.trim();
                        if !token_trim.is_empty()
                            && schema_name_set.contains(token_trim)
                            && !vals.iter().any(|v: &String| v == token_trim)
                        {
                            vals.push(token_trim.to_string());
                        }
                    }
                }
            }
            if !vals.is_empty() {
                symbol_validators.insert(sid, vals.clone());
            }
        }

        let mut internal_imports_cache: HashMap<FileId, Vec<(FileId, ImportInfo)>> =
            HashMap::with_capacity(n_files);
        for fid in &sorted_file_ids {
            if let Some(src_file) = files.get(fid) {
                let resolved = Self::resolve_imports_from_file_data(src_file, &path_to_id);
                if !resolved.is_empty() {
                    internal_imports_cache.insert(*fid, resolved);
                }
            }
        }

        let mut priority_callables_cache: HashMap<FileId, Vec<SymbolId>> =
            HashMap::with_capacity(n_files);
        let mut ranked: Vec<(u8, u32, SymbolId)> = Vec::with_capacity(16);
        for fid in &sorted_file_ids {
            if let Some(file_entry) = files.get(fid) {
                if let Some(ref sem) = file_entry.semantic {
                    ranked.clear();
                    for s_span in &sem.symbols {
                        let Some(rec) = symbol_table.get(s_span.id) else {
                            continue;
                        };
                        if !matches!(rec.kind, SymbolKind::Function | SymbolKind::Method) {
                            continue;
                        }
                        let name = interner.resolve(rec.name);
                        let name_str = name.as_deref().unwrap_or("");
                        if name_str.starts_with("test_") {
                            continue;
                        }
                        let has_route = symbol_details
                            .get(&rec.id)
                            .is_some_and(|d| d.route.is_some());
                        let priority = if has_route {
                            0
                        } else if matches!(name_str, "main" | "create_app" | "app" | "run" | "cli")
                        {
                            1
                        } else {
                            2
                        };
                        ranked.push((priority, rec.span.start.line, rec.id));
                    }
                    ranked.sort_by_key(|(p, l, id)| (*p, *l, id.as_u64()));
                    priority_callables_cache
                        .insert(*fid, ranked.iter().map(|(_, _, id)| *id).collect());
                }
            }
        }

        // Drop ephemeral scope trees and raw reference vectors now that the
        // call-graph, indexes, and caches are fully built. We retain `symbols` (a small Vec<SymbolSpan>)
        // so that search indexing, workflow projection, and entrypoint discovery can find file symbols,
        // while releasing the bulky lexical AST scope trees and thousands of Reference structs.
        for entry in files.values_mut() {
            if let Some(ref mut sem) = entry.semantic {
                sem.references = Default::default();
                sem.references.shrink_to_fit();
                sem.scope_tree = Default::default();
            }
        }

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
            callee_counts,
            caller_counts,
            symbol_validators,
            internal_imports_cache,
            priority_callables_cache,
        }
    }

    fn sync_storage_symbols(
        storage: &StorageEngine,
        store: &ExplorerStore,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) -> ExplorerResult<()> {
        let active_paths: Vec<&str> = store
            .files
            .values()
            .map(|f| f.relative_path.as_str())
            .collect();
        storage
            .prune_stale_files(&active_paths)
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
        storage
            .upsert_files_batch(store.files.values().map(|f| {
                (
                    f.file_id,
                    f.relative_path.as_str(),
                    f.revision.as_str(),
                    0usize,
                    f.line_count,
                    f.language.map(|l| l.as_str()).unwrap_or(""),
                )
            }))
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
        storage
            .sync_symbols(symbol_table, interner)
            .map_err(|e| ExplorerError::Analysis(e.to_string()))?;
        symbol_table.evict_cold_metadata();
        let _ = storage.enforce_quota();
        Ok(())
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

        let is_conventional = matches!(
            file_name.as_str(),
            "main.py"
                | "app.py"
                | "manage.py"
                | "wsgi.py"
                | "asgi.py"
                | "__main__.py"
                | "main.rs"
                | "run.py"
                | "runserver.py"
        );

        if is_conventional {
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
            if file.details.has_main_guard || (is_conventional && !calls.is_empty()) {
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

                let is_main_fn = matches!(
                    name.as_str(),
                    "main" | "run" | "cli" | "create_app" | "get_app" | "init_app" | "app_factory"
                );
                if is_main_fn {
                    score += 40;
                    let r_lbl = if name.contains("app") {
                        "app factory entrypoint"
                    } else {
                        "main() entrypoint"
                    };
                    if !reasons.contains(&r_lbl) {
                        reasons.push(r_lbl);
                    }
                    let ek = if name.contains("app") {
                        "AppFactory"
                    } else {
                        "Main"
                    };
                    entrypoints.push(EntrypointSummary {
                        symbol_id: rec.id.as_u64(),
                        name: name.clone(),
                        qualified_name: qname.clone(),
                        file_path: file.relative_path.clone(),
                        line: rec.span.start.line,
                        route: None,
                        entry_kind: ek.to_string(),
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
    candidates.truncate(50);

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

    entrypoints.sort_by(|a, b| {
        let rank = |k: &str| match k {
            "Route" => 0,
            "Main" => 1,
            "AppFactory" => 2,
            "CliCommand" => 3,
            _ => 4,
        };
        rank(&a.entry_kind)
            .cmp(&rank(&b.entry_kind))
            .then(a.name.cmp(&b.name))
    });
    entrypoints.truncate(100);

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

pub(crate) fn resolve_repo_relative_path(
    repo_root: &Path,
    path: &Path,
) -> Option<(String, PathBuf)> {
    if let Ok(rel) = path.strip_prefix(repo_root) {
        return Some((rel.to_string_lossy().replace('\\', "/"), path.to_path_buf()));
    }

    if path.exists() {
        let canonical = path.canonicalize().ok()?;
        let rel = canonical.strip_prefix(repo_root).ok()?;
        return Some((rel.to_string_lossy().replace('\\', "/"), canonical));
    }

    let file_name = path.file_name()?;
    let canonical_parent = path.parent()?.canonicalize().ok()?;
    let canonical_joined = canonical_parent.join(file_name);
    let rel = canonical_joined.strip_prefix(repo_root).ok()?;
    Some((rel.to_string_lossy().replace('\\', "/"), canonical_joined))
}

pub(crate) fn is_ignored_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    for exc in tarkik_filesystem::DEFAULT_EXCLUSIONS {
        let pattern_slash = format!("/{exc}/");
        let pattern_start = format!("{exc}/");
        let pattern_end = format!("/{exc}");
        if lower.contains(&pattern_slash)
            || lower.starts_with(&pattern_start)
            || lower.ends_with(&pattern_end)
            || lower == *exc
        {
            return true;
        }
    }
    lower.contains(".egg-info")
        || lower.ends_with(".env")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
}

fn is_test_path(norm: &str) -> bool {
    let lower = norm.to_ascii_lowercase();
    let file_name = lower.rsplit('/').next().unwrap_or(&lower);
    lower.contains("/tests/")
        || lower.starts_with("tests/")
        || lower.contains("/test/")
        || file_name.starts_with("test_")
}

pub(crate) fn is_supported_explorer_file(path: &Path) -> bool {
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
        assert!(wf
            .nodes
            .iter()
            .any(|n| n.node_kind == "entrypoint" || n.label == "bootstrap"));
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

        // Markdown technical documentation export covers Mermaid workflow, schemas, params, conditions & file paths
        let md = engine
            .export_markdown_docs(Some("main.py"), 5, true)
            .unwrap();
        assert!(md.contains("```mermaid"));
        assert!(md.contains("flowchart LR"));
        assert!(md.contains("register_user"));
        assert!(md.contains("Declared Parameters & Defaults"));
        assert!(md.contains("Intra-Function Conditions & Control Flow"));
        assert!(md.contains("service.py"));
        assert!(md.contains("Database Schemas & Data Contracts"));
    }

    #[test]
    fn test_cross_file_router_import_and_project_workflow() {
        let tmp = TempDir::new().expect("temp dir");
        fs::create_dir_all(tmp.path().join("app/api/v1/endpoints")).expect("mkdir");

        fs::write(tmp.path().join("app/__init__.py"), "").expect("init");
        fs::write(
            tmp.path().join("app/api/v1/endpoints/users.py"),
            r#"
@router.get("/users")
def list_users(limit: int = 50):
    if limit <= 0:
        return []
    return fetch_users(limit)

def fetch_users(limit: int = 20):
    return db.execute("SELECT id, email FROM users")
"#,
        )
        .expect("write users endpoint");

        fs::write(
            tmp.path().join("app/api/v1/api.py"),
            r#"
from app.api.v1.endpoints import users
api_router = APIRouter()
api_router.include_router(users.router)
"#,
        )
        .expect("write api router");

        fs::write(
            tmp.path().join("app/main.py"),
            r#"
from app.api.v1.api import api_router

def create_app():
    app = FastAPI()
    app.include_router(api_router)
    return app
"#,
        )
        .expect("write app main");

        let engine = ExplorerEngine::open(tmp.path(), Some("app/main.py")).expect("open");

        // File-rooted workflow from app/main.py must follow router imports directly to functions: create_app -> list_users -> fetch_users
        let wf =
            engine.build_workflow_with_scope(Some("app/main.py"), None, 6, true, false, "file");
        assert_eq!(wf.scope, "file");
        assert!(wf.nodes.iter().any(|n| n.label == "create_app"));
        assert!(wf
            .nodes
            .iter()
            .any(|n| n.file_path == "app/api/v1/endpoints/users.py"));
        assert!(wf.nodes.iter().any(|n| n.label == "list_users"));
        assert!(wf.nodes.iter().any(|n| n.label == "fetch_users"));
        assert!(wf
            .edges
            .iter()
            .any(|e| e.kind == "MOUNTS_ROUTE" || e.kind == "CALLS"));

        // Full project workflow must also surface entrypoints across modules directly at Layer 0
        let proj_wf = engine.build_workflow_with_scope(None, None, 4, true, false, "project");
        assert_eq!(proj_wf.scope, "project");
        assert!(proj_wf
            .nodes
            .iter()
            .any(|n| n.label == "list_users" && n.layer == 0));
    }

    #[test]
    fn test_dynamic_programming_topological_rank_and_critical_path() {
        let tmp = TempDir::new().expect("temp dir");
        fs::write(
            tmp.path().join("main.py"),
            r#"
def checkout(order_id: int):
    if order_id < 0:
        return fast_fail()
    return process_order(order_id)

def fast_fail():
    return "invalid"

def process_order(order_id: int):
    items = db.execute("SELECT * FROM items WHERE order_id = :id")
    total = charge_card(items)
    db.execute("INSERT INTO orders (id, total) VALUES (:id, :total)")
    return total

def charge_card(items):
    if not items:
        return 0
    return 100
"#,
        )
        .expect("write main.py");

        let engine = ExplorerEngine::open(tmp.path(), Some("main.py")).expect("open");
        let wf = engine.build_workflow_with_scope(Some("main.py"), None, 6, true, false, "file");

        assert!(!wf.critical_path.is_empty());
        assert!(wf.max_execution_depth >= 2);

        // Verify Sugiyama DP topological rank: for all non-cycle forward edges, source layer < target layer
        for edge in &wf.edges {
            if !edge.is_cycle && edge.kind == "CALLS" {
                let s_node = wf.nodes.iter().find(|n| n.id == edge.source).unwrap();
                let t_node = wf.nodes.iter().find(|n| n.id == edge.target).unwrap();
                assert!(
                    s_node.layer < t_node.layer,
                    "Edge {} (L{}) -> {} (L{}) violates topological layering!",
                    s_node.label,
                    s_node.layer,
                    t_node.label,
                    t_node.layer
                );
            }
        }

        // Verify downstream execution depth DP
        let checkout_node = wf.nodes.iter().find(|n| n.label == "checkout").unwrap();
        let fast_fail_node = wf.nodes.iter().find(|n| n.label == "fast_fail").unwrap();
        assert!(checkout_node.downstream_depth > fast_fail_node.downstream_depth);

        // Verify critical path analysis endpoint
        let cp_analysis = engine.get_critical_path_analysis(Some("main.py"), 6, "file");
        assert!(cp_analysis.total_hops >= 2);
        assert!(cp_analysis.steps.iter().any(|s| s.label == "checkout"));
        assert!(cp_analysis.steps.iter().any(|s| s.label == "process_order"));

        // Verify markdown technical docs export contains Section 2.1 Critical Path
        let md = engine
            .export_markdown_docs(Some("main.py"), 6, true)
            .unwrap();
        assert!(md.contains("Critical Execution Path"));
        assert!(md.contains("checkout"));
    }

    #[test]
    fn test_scc_analysis_and_recursive_cycle_handling() {
        let tmp = TempDir::new().expect("temp dir");
        fs::write(
            tmp.path().join("recursion.py"),
            r#"
def ping(n: int):
    if n <= 0:
        return 0
    return pong(n - 1)

def pong(n: int):
    if n <= 0:
        return 0
    return ping(n - 1)
"#,
        )
        .expect("write recursion.py");

        let engine = ExplorerEngine::open(tmp.path(), Some("recursion.py")).expect("open");
        let wf =
            engine.build_workflow_with_scope(Some("recursion.py"), None, 6, true, false, "file");

        // DP must terminate safely without stack overflow or deadlock on cycles
        assert!(!wf.nodes.is_empty());

        let scc = engine.get_scc_analysis();
        assert!(scc.total_clusters >= 1);
        assert!(scc.total_cyclic_functions >= 2);
        let cluster = &scc.clusters[0];
        assert!(cluster.member_names.contains(&"ping".to_string()));
        assert!(cluster.member_names.contains(&"pong".to_string()));
    }

    #[test]
    fn test_resolve_watcher_override_cases() {
        assert!(!resolve_watcher_override(false, None));
        assert!(resolve_watcher_override(true, None));
        assert!(resolve_watcher_override(false, Some("1")));
        assert!(resolve_watcher_override(false, Some(" true ")));
        assert!(!resolve_watcher_override(true, Some("0")));
        assert!(!resolve_watcher_override(true, Some("FALSE")));
        assert!(!resolve_watcher_override(false, Some("unexpected")));
        assert!(resolve_watcher_override(true, Some("")));
    }

    #[test]
    fn test_refresh_paths_under_ignored_ancestor_dir() {
        let tmp = TempDir::new().expect("temp dir");
        // Ancestor directory named `build` must NOT cause repo files to be ignored
        let repo = tmp.path().join("build").join("my_repo");
        fs::create_dir_all(repo.join("build")).expect("mkdir");
        fs::write(repo.join("app.py"), "def initial():\n    return 1\n").expect("write app");

        let engine = ExplorerEngine::open(&repo, Some("app.py")).expect("open");
        let rev0 = engine.current_revision();

        let added = repo.join("added.py");
        fs::write(&added, "def added():\n    return 2\n").expect("write added");
        assert!(
            engine.refresh_paths(&[added]).expect("refresh added"),
            "repo inside ancestor 'build/' directory must still refresh tracked files"
        );
        assert!(engine.current_revision() > rev0);

        // Files inside a `build/` directory INSIDE the repo MUST still be ignored
        let rev1 = engine.current_revision();
        let inner_ignored = repo.join("build").join("gen.py");
        fs::write(&inner_ignored, "def gen():\n    return 3\n").expect("write inner");
        assert!(
            !engine
                .refresh_paths(&[inner_ignored])
                .expect("refresh inner ignored"),
            "build/ inside repo must still be ignored"
        );
        assert_eq!(engine.current_revision(), rev1);
    }

    #[test]
    fn test_unscanned_repo_opens_in_memory_without_sqlite_readonly() {
        let tmp = TempDir::new().expect("temp dir");
        let repo = tmp.path().join("unscanned_repo");
        fs::create_dir_all(&repo).expect("mkdir");
        fs::write(
            repo.join("main.py"),
            "def greet_user(name: str) -> str:\n    return f'hi {name}'\n",
        )
        .expect("write main.py");

        let db_path = repo.join(".tarkik").join("tarkik.db");
        assert!(!db_path.exists());

        let engine = ExplorerEngine::open_with_options(
            &repo,
            Some("main.py"),
            None,
            ExplorerStorageMode::ReadOnlyOrMemory,
        )
        .expect("unscanned repo should open cleanly in RAM");

        assert!(!engine.is_persisting());
        assert!(!engine.has_read_only_db());
        assert_eq!(engine.read_only_db_query_only(), None);
        assert!(
            !db_path.exists(),
            "ReadOnlyOrMemory must not create .tarkik/tarkik.db on unscanned repo"
        );

        let hits = engine
            .storage
            .search_symbols("greet_user", 10)
            .expect("search_symbols");
        assert!(
            hits.iter().any(|h| h.name == "greet_user"),
            "in-memory FTS5 search must find indexed symbols"
        );

        let extra = repo.join("extra.py");
        fs::write(&extra, "def live_added_symbol():\n    return 1\n").expect("write extra.py");
        assert!(engine
            .refresh_paths(&[extra])
            .expect("live refresh must work in RAM without SQLITE_READONLY"));
        let hits_after = engine
            .storage
            .search_symbols("live_added_symbol", 10)
            .expect("search_symbols");
        assert!(
            hits_after.iter().any(|h| h.name == "live_added_symbol"),
            "live watcher refresh must update in-memory search state"
        );
        assert!(!db_path.exists());
    }

    #[test]
    fn test_existing_db_without_persist_uses_query_only_on() {
        let tmp = TempDir::new().expect("temp dir");
        let repo = tmp.path().join("scanned_repo");
        fs::create_dir_all(&repo).expect("mkdir");
        fs::write(repo.join("app.py"), "def existing_fn():\n    return 42\n")
            .expect("write app.py");

        // Pre-create .tarkik/tarkik.db via Persist mode (simulating an already-scanned repo)
        let db_path = repo.join(".tarkik").join("tarkik.db");
        {
            let persist_engine = ExplorerEngine::open_with_options(
                &repo,
                Some("app.py"),
                None,
                ExplorerStorageMode::Persist,
            )
            .expect("persist open");
            assert!(persist_engine.is_persisting());
            assert!(!persist_engine.has_read_only_db());
        }
        assert!(db_path.is_file());

        // Now open without --persist (ReadOnlyOrMemory)
        let ro_engine = ExplorerEngine::open_with_options(
            &repo,
            Some("app.py"),
            None,
            ExplorerStorageMode::ReadOnlyOrMemory,
        )
        .expect("read-only open on existing DB");

        assert!(!ro_engine.is_persisting());
        assert!(ro_engine.has_read_only_db());
        assert_eq!(ro_engine.read_only_db_query_only(), Some(true));

        // Verify direct writes on the read-only DB connection are rejected
        {
            let conn = ro_engine
                .read_only_db
                .as_ref()
                .expect("read_only_db present")
                .lock();
            let write_err = conn
                .execute("CREATE TABLE should_fail (x INTEGER)", [])
                .expect_err("write must fail on PRAGMA query_only = ON connection");
            let msg = write_err.to_string().to_lowercase();
            assert!(
                msg.contains("readonly")
                    || msg.contains("read-only")
                    || msg.contains("attempt to write"),
                "unexpected write error: {msg}"
            );
        }

        // Live watcher updates still work in RAM
        let added = repo.join("watcher_edit.py");
        fs::write(&added, "def watcher_ram_only():\n    return 7\n").expect("write watcher_edit");
        assert!(ro_engine
            .refresh_paths(&[added])
            .expect("live refresh in RAM"));
        assert!(ro_engine
            .storage
            .search_symbols("watcher_ram_only", 10)
            .expect("search_symbols")
            .iter()
            .any(|h| h.name == "watcher_ram_only"));
    }
}
