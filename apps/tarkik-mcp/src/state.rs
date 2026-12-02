//! In-memory state and analysis snapshot powering the MCP server.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tarkik_core::SymbolId;
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_language::LanguageRegistry;
use tarkik_semantic::{SemanticIngestionSummary, SemanticPipeline};
use tarkik_storage::{
    DerivedSnapshotCache, SnapshotMetadata, StorageEngine, StorageQuotaConfig, DERIVED_SCHEMA_HASH,
};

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
}

impl McpState {
    /// Ingests a target repository root path and builds the complete 5-phase analysis state.
    pub fn initialize<P: AsRef<Path>>(repo_root: P, persist_db: Option<&Path>) -> Result<Self> {
        Self::initialize_with_quota(repo_root, persist_db, None)
    }

    /// Ingests a target repository root path with an optional storage quota override (in MiB).
    pub fn initialize_with_quota<P: AsRef<Path>>(
        repo_root: P,
        persist_db: Option<&Path>,
        storage_quota_mb: Option<u64>,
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

        Ok(Self {
            root_path: root,
            registry,
            pipeline,
            summary,
            graph,
            cycles,
            storage,
            snapshot_meta,
        })
    }
}
