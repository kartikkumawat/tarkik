//! In-memory state and analysis snapshot powering the MCP server.

use anyhow::{Context, Result};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU32;
use std::sync::Arc;

use tarkik_core::SymbolId;
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_impact::ControlPlanePolicy;
use tarkik_language::LanguageRegistry;
use tarkik_semantic::{
    is_config_manifest_path, ConfigParityIndex, SemanticIngestionSummary, SemanticPipeline,
};
use tarkik_storage::{
    sync_git_history_incremental, DerivedSnapshotCache, SnapshotMetadata, StorageEngine,
    StorageQuotaConfig, DERIVED_SCHEMA_HASH,
};

/// Per-session `STORM`-style read dependency tracker.
#[derive(Debug, Default)]
pub struct ReadSetTracker {
    seq: u64,
    /// Relative path -> `(blake3_hash, last_read_call_seq)`.
    entries: HashMap<String, ([u8; 32], u64)>,
}

impl ReadSetTracker {
    /// Records a file read into the session's `read_set`.
    pub fn record_read(&mut self, rel_path: &str, hash: [u8; 32]) {
        self.seq += 1;
        self.entries.insert(rel_path.to_string(), (hash, self.seq));
    }

    /// Updates the hash of a file just written by `edit_lines` so the agent never self-lockouts.
    pub fn update_after_write(&mut self, rel_path: &str, new_hash: [u8; 32]) {
        self.seq += 1;
        self.entries
            .insert(rel_path.to_string(), (new_hash, self.seq));
    }

    /// Clears stale read entries (`refresh_read_set: true`).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Returns up to `limit` most recently read `(path, hex_hash)` entries for `export_handoff`.
    pub fn recent_hex(&self, limit: usize) -> Vec<(String, String)> {
        let mut items: Vec<(&String, &([u8; 32], u64))> = self.entries.iter().collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.1 .1));
        items
            .into_iter()
            .take(limit)
            .map(|(p, (h, _))| {
                let hex = blake3::Hash::from_bytes(*h).to_hex().to_string();
                (p.clone(), hex[..16].to_string())
            })
            .collect()
    }

    /// Validates only files that are either in `graph_reachable` (within 2 hops of target)
    /// or read within the last 5 calls, returning `(path, expected_hex, actual_hex)` on stale mismatch.
    pub fn find_stale_dependencies(
        &self,
        repo_root: &Path,
        target_rel: &str,
        graph_reachable: &HashSet<String>,
    ) -> Vec<(String, String, String)> {
        let min_recent_seq = self.seq.saturating_sub(4);
        let mut stale = Vec::new();
        for (rel, (expected_hash, call_seq)) in &self.entries {
            if rel == target_rel {
                continue;
            }
            if !graph_reachable.contains(rel) && *call_seq < min_recent_seq {
                continue;
            }
            let full = repo_root.join(rel);
            let actual_hash = match std::fs::read(&full) {
                Ok(bytes) => *blake3::hash(&bytes).as_bytes(),
                Err(_) => [0u8; 32],
            };
            if &actual_hash != expected_hash {
                let exp_hex = blake3::Hash::from_bytes(*expected_hash)
                    .to_hex()
                    .to_string();
                let act_hex = blake3::Hash::from_bytes(actual_hash).to_hex().to_string();
                stale.push((
                    rel.clone(),
                    exp_hex[..16].to_string(),
                    act_hex[..16].to_string(),
                ));
            }
        }
        stale
    }
}

/// Active state backing all MCP tools.
pub struct McpState {
    /// Root path of the analyzed repository.
    pub root_path: PathBuf,
    /// Language registry for polyglot support.
    pub registry: Arc<LanguageRegistry>,
    /// Semantic ingestion pipeline.
    pub pipeline: SemanticPipeline,
    /// Ingestion report and per-file metrics.
    pub summary: SemanticIngestionSummary,
    /// Petgraph-backed directed call graph.
    pub graph: TarkikGraph,
    /// Strongly connected components representing recursive cycles.
    pub cycles: Vec<Vec<SymbolId>>,
    /// WAL SQLite storage engine.
    pub storage: StorageEngine,
    /// Checkpoint snapshot metadata.
    pub snapshot_meta: SnapshotMetadata,
    /// Whether `edit_lines` / `tarkik_edit` file-mutation tool is enabled (`--allow-writes`).
    pub allow_writes: bool,
    /// Active MCP toolset surface (`--toolset=legacy|compact`, default `Legacy`).
    pub toolset: crate::types::McpToolset,
    /// Per-session `STORM` read-set tracker.
    pub read_set: Mutex<ReadSetTracker>,
    /// Consecutive hard-error counter for 3-strike storm-breaker.
    pub consecutive_hard_failures: AtomicU32,
    /// Escalation policy loaded from `.tarkik/policy.toml` (or defaults).
    pub policy: ControlPlanePolicy,
    /// Config/deployment parity index (`READS_ENV` / `DECLARES_ENV` / `EXPOSES_PORT`).
    pub config_parity: Mutex<ConfigParityIndex>,
    /// Mutex-serialized `.tarkik/audit.jsonl` logger with read-only stderr fallback.
    pub audit: crate::security::AuditLogger,
    /// Per-server random secret authenticating `build_context` pagination cursors.
    pub cursor_secret: [u8; 32],
}

impl McpState {
    /// Overrides the active MCP toolset (`Legacy` or `Compact`).
    pub fn with_toolset(mut self, toolset: crate::types::McpToolset) -> Self {
        self.toolset = toolset;
        self
    }

    /// Ingests a target repository root path and builds the complete 5-phase analysis state (read-only).
    pub fn initialize<P: AsRef<Path>>(repo_root: P, persist_db: Option<&Path>) -> Result<Self> {
        Self::initialize_with_options(repo_root, persist_db, None, false)
    }

    /// Ingests a target repository root path with an optional storage quota override (in MiB).
    pub fn initialize_with_quota<P: AsRef<Path>>(
        repo_root: P,
        persist_db: Option<&Path>,
        storage_quota_mb: Option<u64>,
    ) -> Result<Self> {
        Self::initialize_with_options(repo_root, persist_db, storage_quota_mb, false)
    }

    /// Ingests a target repository root path with quota override and write-mode flag (`--allow-writes`).
    pub fn initialize_with_options<P: AsRef<Path>>(
        repo_root: P,
        persist_db: Option<&Path>,
        storage_quota_mb: Option<u64>,
        allow_writes: bool,
    ) -> Result<Self> {
        let root = repo_root
            .as_ref()
            .canonicalize()
            .context("Failed to canonicalize repository root")?;
        let registry = Arc::new(LanguageRegistry::new());
        let mut pipeline = SemanticPipeline::new(Arc::clone(&registry));

        // Phases 1-3: Streaming Ingestion, Parsing & Semantic Resolution
        let summary = pipeline
            .ingest_repository(&root)
            .context("Failed to execute semantic ingestion pipeline")?;

        // Phase 4: Graph Models & Call Graph Construction
        let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
        let cycles = detect_cycles(&graph);

        // Phase 5: Storage & History Layer (WAL SQLite, Zstandard Compression)
        let mut storage = if let Some(db_path) = persist_db {
            StorageEngine::open(db_path).context("Failed to open persistent SQLite storage")?
        } else {
            StorageEngine::open_in_memory()
                .context("Failed to initialize in-memory SQLite storage")?
        };

        if let Some(quota_mb) = storage_quota_mb {
            let quota_cfg = StorageQuotaConfig {
                total_quota_bytes: quota_mb.max(1).saturating_mul(1024 * 1024),
                ..StorageQuotaConfig::default()
            };
            storage.set_quota_config(quota_cfg);
        }

        // Upsert files in a single SQLite transaction
        let _ = storage.upsert_files_batch(summary.files.iter().map(|f| {
            (
                f.semantic.file_id,
                f.relative_path.as_str(),
                f.revision.as_str(),
                f.size_bytes as usize,
                f.line_count,
                f.language.as_str(),
            )
        }));

        let active_paths: Vec<&str> = summary
            .files
            .iter()
            .map(|f| f.relative_path.as_str())
            .collect();
        let _ = storage.prune_stale_files(&active_paths);

        // Sync symbols & edges
        let _ = storage.sync_symbols(pipeline.symbol_table(), pipeline.interner());
        let _ = storage.sync_graph_edges(&graph, Some("HEAD"));
        let _ = sync_git_history_incremental(&storage, &root);

        // Build Config/Env parity index from tracked files + config manifests
        let config_parity = Mutex::new(ConfigParityIndex::default());
        let walker = tarkik_filesystem::RepositoryScanner::new();
        let _ = walker.scan_and_process_streaming(&root, |discovered, bytes| {
            if is_config_manifest_path(&discovered.relative_path)
                || discovered.relative_path.ends_with(".rs")
                || discovered.relative_path.ends_with(".py")
            {
                if let Ok(text) = std::str::from_utf8(bytes) {
                    let mut guard = config_parity.lock();
                    if is_config_manifest_path(&discovered.relative_path) {
                        guard.ingest_manifest(&discovered.relative_path, text);
                    } else {
                        guard.ingest_source(&discovered.relative_path, text);
                    }
                }
            }
        });
        let policy = ControlPlanePolicy::load(&root);

        // Save compressed checkpoint snapshot and enforce quota
        let snapshot_meta = storage
            .save_snapshot("HEAD", &graph)
            .context("Failed to save Zstandard checkpoint snapshot")?;
        let _ = storage.enforce_quota();
        let _ = storage.flush();

        if let Some(db_path) = persist_db {
            let tarkik_dir = db_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.join(".tarkik"));
            let cache_dir = tarkik_dir.join("cache");
            let _ = DerivedSnapshotCache::cleanup_stale_temps(&cache_dir);
            let csr = graph.build_soa_csr();
            let _ = DerivedSnapshotCache::write_soa_slab_atomic(
                &cache_dir,
                snapshot_meta.created_at,
                DERIVED_SCHEMA_HASH,
                &csr,
            );
            let _ = DerivedSnapshotCache::prune_old_revisions(
                &cache_dir,
                3,
                Some(snapshot_meta.created_at),
            );

            let cold_dir = tarkik_dir.join("cold");
            let _ = pipeline.freeze_and_evict_cold(&cold_dir, snapshot_meta.created_at);
        } else {
            pipeline.symbol_table().evict_cold_metadata();
        }

        let audit = crate::security::AuditLogger::new(&root);
        let cursor_secret = {
            use std::collections::hash_map::RandomState;
            use std::hash::{BuildHasher, Hasher};
            let mut hasher = blake3::Hasher::new();
            for _ in 0..4 {
                let mut rs = RandomState::new().build_hasher();
                rs.write_u64(std::process::id() as u64);
                hasher.update(&rs.finish().to_le_bytes());
            }
            hasher.update(root.display().to_string().as_bytes());
            *hasher.finalize().as_bytes()
        };

        Ok(Self {
            root_path: root,
            registry,
            pipeline,
            summary,
            graph,
            cycles,
            storage,
            snapshot_meta,
            allow_writes,
            toolset: crate::types::McpToolset::Legacy,
            read_set: Mutex::new(ReadSetTracker::default()),
            consecutive_hard_failures: AtomicU32::new(0),
            policy,
            config_parity,
            audit,
            cursor_secret,
        })
    }
}
