//! Primary SQLite storage engine managing persistent graphs, snapshots, and deltas.

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tarkik_core::{FileId, SymbolId};
use tarkik_graph::TarkikGraph;
use tarkik_semantic::SymbolTable;

use crate::cas::ContentAddressedStore;
use crate::delta::GraphDelta;
use crate::error::{StorageError, StorageResult};
use crate::quota::{EvictionReport, StorageAccounting, StorageQuotaConfig, StorageQuotaManager};
use crate::schema::initialize_schema;
use crate::snapshot::{SnapshotEngine, SnapshotMetadata};

/// Thread-safe persistence engine managing SQLite WAL transactions, snapshots, and revision deltas.
#[derive(Clone)]
pub struct StorageEngine {
    conn: Arc<Mutex<Connection>>,
    db_path: Option<PathBuf>,
    quota_config: StorageQuotaConfig,
}

impl StorageEngine {
    /// Opens an on-disk SQLite database configured in WAL mode.
    pub fn open<P: AsRef<Path>>(path: P) -> StorageResult<Self> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(p)?;
        initialize_schema(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: Some(p.to_path_buf()),
            quota_config: StorageQuotaConfig::default(),
        })
    }

    /// Opens an in-memory SQLite database for ephemeral testing.
    pub fn open_in_memory() -> StorageResult<Self> {
        let conn = Connection::open_in_memory()?;
        initialize_schema(&conn)?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path: None,
            quota_config: StorageQuotaConfig::default(),
        })
    }

    /// Updates the storage quota configuration.
    pub fn set_quota_config(&mut self, config: StorageQuotaConfig) {
        self.quota_config = config;
    }

    // --- Revision Management ---

    /// Inserts a new revision record.
    pub fn record_revision(
        &self,
        revision_id: &str,
        parent_id: Option<&str>,
        commit_hash: Option<&str>,
        message: Option<&str>,
        is_checkpoint: bool,
    ) -> StorageResult<()> {
        let conn = self.conn.lock();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        conn.execute(
            r#"
            INSERT INTO revisions (revision_id, parent_revision_id, commit_hash, timestamp, message, is_checkpoint)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(revision_id) DO UPDATE SET
                parent_revision_id = excluded.parent_revision_id,
                commit_hash = excluded.commit_hash,
                message = excluded.message,
                is_checkpoint = excluded.is_checkpoint
            "#,
            params![revision_id, parent_id, commit_hash, now, message, is_checkpoint as i32],
        )?;

        Ok(())
    }

    // --- Snapshot Management ---

    /// Persists a full compressed checkpoint snapshot of the specified `TarkikGraph`.
    pub fn save_snapshot(
        &self,
        revision_id: &str,
        graph: &TarkikGraph,
    ) -> StorageResult<SnapshotMetadata> {
        let (compressed, meta) = SnapshotEngine::create_snapshot(revision_id, graph)?;
        let conn = self.conn.lock();

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        conn.execute(
            "INSERT OR IGNORE INTO revisions (revision_id, timestamp, is_checkpoint) VALUES (?1, ?2, 1)",
            params![meta.revision_id, now as i64],
        )?;

        conn.execute(
            r#"
            INSERT INTO snapshots (revision_id, compressed_graph, uncompressed_size, compressed_size, node_count, edge_count, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ON CONFLICT(revision_id) DO UPDATE SET
                compressed_graph = excluded.compressed_graph,
                uncompressed_size = excluded.uncompressed_size,
                compressed_size = excluded.compressed_size,
                node_count = excluded.node_count,
                edge_count = excluded.edge_count,
                created_at = excluded.created_at
            "#,
            params![
                meta.revision_id,
                compressed,
                meta.uncompressed_size as i64,
                meta.compressed_size as i64,
                meta.node_count as i64,
                meta.edge_count as i64,
                meta.created_at as i64,
            ],
        )?;

        Ok(meta)
    }

    /// Loads and restores a complete `TarkikGraph` from a compressed checkpoint snapshot.
    pub fn load_snapshot(&self, revision_id: &str) -> StorageResult<TarkikGraph> {
        let conn = self.conn.lock();
        let mut stmt =
            conn.prepare("SELECT compressed_graph FROM snapshots WHERE revision_id = ?1")?;
        let compressed: Option<Vec<u8>> = stmt
            .query_row(params![revision_id], |r| r.get(0))
            .optional()?;

        match compressed {
            Some(bytes) => SnapshotEngine::restore_snapshot(&bytes),
            None => Err(StorageError::SnapshotNotFound(revision_id.to_string())),
        }
    }

    // --- Delta Management ---

    /// Persists a compressed incremental `GraphDelta`.
    pub fn save_delta(&self, delta: &GraphDelta) -> StorageResult<i64> {
        let compressed = delta.to_compressed_bytes()?;
        let uncompressed_size = serde_json::to_vec(delta)?.len() as i64;
        let compressed_size = compressed.len() as i64;

        let conn = self.conn.lock();

        conn.execute(
            "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
            params![delta.from_revision, delta.timestamp as i64],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
            params![delta.to_revision, delta.timestamp as i64],
        )?;

        conn.execute(
            r#"
            INSERT INTO deltas (from_revision, to_revision, compressed_delta, uncompressed_size, compressed_size, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![
                delta.from_revision,
                delta.to_revision,
                compressed,
                uncompressed_size,
                compressed_size,
                delta.timestamp as i64,
            ],
        )?;

        let delta_id = conn.last_insert_rowid();
        Ok(delta_id)
    }

    /// Loads and restores an incremental `GraphDelta` connecting two revisions.
    pub fn load_delta(
        &self,
        from_revision: &str,
        to_revision: &str,
    ) -> StorageResult<Option<GraphDelta>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT compressed_delta FROM deltas WHERE from_revision = ?1 AND to_revision = ?2 ORDER BY delta_id DESC LIMIT 1"
        )?;

        let compressed: Option<Vec<u8>> = stmt
            .query_row(params![from_revision, to_revision], |r| r.get(0))
            .optional()?;
        match compressed {
            Some(bytes) => Ok(Some(GraphDelta::from_compressed_bytes(&bytes)?)),
            None => Ok(None),
        }
    }

    // --- Content-Addressed Storage ---

    /// Deduplicates and stores raw source code content, returning its BLAKE3 hash.
    pub fn store_source_blob(&self, content: &[u8]) -> StorageResult<String> {
        let conn = self.conn.lock();
        ContentAddressedStore::store_content(&conn, content)
    }

    /// Retrieves deduplicated source code content by its BLAKE3 hash.
    pub fn get_source_blob(&self, hash: &str) -> StorageResult<Option<Vec<u8>>> {
        let conn = self.conn.lock();
        ContentAddressedStore::get_content(&conn, hash)
    }

    // --- Quota & Accounting ---

    /// Measures storage volume consumed across all subsystems.
    pub fn get_storage_accounting(&self) -> StorageResult<StorageAccounting> {
        let conn = self.conn.lock();
        StorageQuotaManager::calculate_accounting(&conn, self.db_path.as_deref())
    }

    /// Enforces storage quotas, pruning oldest deltas when exceeding thresholds.
    pub fn enforce_quota(&self) -> StorageResult<EvictionReport> {
        let conn = self.conn.lock();
        StorageQuotaManager::enforce_quota(&conn, self.db_path.as_deref(), &self.quota_config)
    }

    // --- Relational File, Symbol & Edge Synchronization ---

    /// Inserts or updates a file record.
    pub fn upsert_file(
        &self,
        file_id: FileId,
        path: &str,
        content_hash: &str,
        size_bytes: usize,
        line_count: usize,
        language: &str,
    ) -> StorageResult<()> {
        let conn = self.conn.lock();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        conn.execute(
            r#"
            INSERT OR REPLACE INTO files (file_id, path, content_hash, size_bytes, line_count, language, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            "#,
            params![file_id.as_u32(), path, content_hash, size_bytes as i64, line_count as i64, language, now as i64],
        )?;

        Ok(())
    }

    /// Inserts or updates multiple file records in a single transaction.
    pub fn upsert_files_batch<'a, I>(&self, files: I) -> StorageResult<usize>
    where
        I: IntoIterator<Item = (FileId, &'a str, &'a str, usize, usize, &'a str)>,
    {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let mut count = 0;
        {
            let mut stmt = tx.prepare_cached(
                r#"
                INSERT OR REPLACE INTO files (file_id, path, content_hash, size_bytes, line_count, language, updated_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                "#,
            )?;

            for (file_id, path, content_hash, size_bytes, line_count, language) in files {
                stmt.execute(params![
                    file_id.as_u32(),
                    path,
                    content_hash,
                    size_bytes as i64,
                    line_count as i64,
                    language,
                    now as i64,
                ])?;
                count += 1;
            }
        }

        tx.commit()?;
        Ok(count)
    }

    /// Synchronizes a `SymbolTable` to SQLite in a single transaction.
    pub fn sync_symbols(
        &self,
        symbol_table: &SymbolTable,
        interner: &tarkik_core::StringInterner,
    ) -> StorageResult<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        let mut count = 0;
        {
            let mut file_stmt = tx.prepare_cached(
                "INSERT OR IGNORE INTO files (file_id, path, content_hash, size_bytes, line_count, language, updated_at) VALUES (?1, printf('__placeholder_%d__', ?1), '', 0, 0, '', 0)"
            )?;
            let mut stmt = tx.prepare_cached(
                r#"
                INSERT INTO symbols (
                    symbol_id, name, qualified_name, kind, visibility, file_id,
                    start_line, start_col, start_byte, end_line, end_col, end_byte,
                    confidence, is_async, signature, docstring
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
                ON CONFLICT(symbol_id) DO UPDATE SET
                    name = excluded.name,
                    qualified_name = excluded.qualified_name,
                    kind = excluded.kind,
                    visibility = excluded.visibility,
                    file_id = excluded.file_id,
                    start_line = excluded.start_line,
                    start_col = excluded.start_col,
                    start_byte = excluded.start_byte,
                    end_line = excluded.end_line,
                    end_col = excluded.end_col,
                    end_byte = excluded.end_byte,
                    confidence = excluded.confidence,
                    is_async = excluded.is_async,
                    signature = excluded.signature,
                    docstring = excluded.docstring
                "#,
            )?;

            let mut seen_files = std::collections::HashSet::new();

            symbol_table.try_for_each_record(|record| -> StorageResult<()> {
                if seen_files.insert(record.file_id) {
                    let _ = file_stmt.execute([record.file_id.as_u32()]);
                }
                let name_str = interner.resolve(record.name).unwrap_or_default();
                let qname_str = interner.resolve(record.qualified_name).unwrap_or_default();
                let kind_str = record.kind.as_str();
                let vis_str = record.visibility.as_str();
                let conf_str = record.confidence.as_str();

                stmt.execute(params![
                    record.id.as_u64() as i64,
                    &*name_str,
                    &*qname_str,
                    kind_str,
                    vis_str,
                    record.file_id.as_u32(),
                    record.span.start.line,
                    record.span.start.column,
                    record.span.start.byte_offset,
                    record.span.end.line,
                    record.span.end.column,
                    record.span.end.byte_offset,
                    conf_str,
                    record.is_async as i32,
                    record.signature.as_deref(),
                    record.docstring.as_deref(),
                ])?;
                count += 1;
                Ok(())
            })?;
        }

        tx.commit()?;
        Ok(count)
    }

    /// Synchronizes a `TarkikGraph`'s edges to SQLite in a single transaction.
    pub fn sync_graph_edges(
        &self,
        graph: &TarkikGraph,
        revision_id: Option<&str>,
    ) -> StorageResult<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;

        if let Some(rev) = revision_id {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            tx.execute(
                "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
                params![rev, now as i64],
            )?;
        }

        let mut count = 0;
        {
            let mut stmt = tx.prepare_cached(
                r#"
                INSERT INTO edges (source_id, target_id, relationship, confidence, call_site_start_byte, call_site_end_byte, revision_id)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(source_id, target_id, relationship) DO UPDATE SET
                    confidence = excluded.confidence,
                    call_site_start_byte = excluded.call_site_start_byte,
                    call_site_end_byte = excluded.call_site_end_byte,
                    revision_id = excluded.revision_id
                "#
            )?;

            for (src, tgt, edge) in graph.all_edges() {
                let (cs_start, cs_end) = edge
                    .call_site_span
                    .map(|s| {
                        (
                            Some(s.start.byte_offset as i64),
                            Some(s.end.byte_offset as i64),
                        )
                    })
                    .unwrap_or((None, None));
                stmt.execute(params![
                    src.as_u64() as i64,
                    tgt.as_u64() as i64,
                    edge.relationship.as_str(),
                    edge.confidence.as_str(),
                    cs_start,
                    cs_end,
                    revision_id,
                ])?;
                count += 1;
            }
        }

        tx.commit()?;
        Ok(count)
    }

    /// Queries symbols matching a name pattern.
    pub fn query_symbols_by_name(
        &self,
        pattern: &str,
    ) -> StorageResult<Vec<(SymbolId, String, String, String)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(
            "SELECT symbol_id, name, qualified_name, kind FROM symbols WHERE name LIKE ?1 ORDER BY name ASC LIMIT 100"
        )?;

        let rows = stmt.query_map(params![pattern], |row| {
            let id: i64 = row.get(0)?;
            let name: String = row.get(1)?;
            let qname: String = row.get(2)?;
            let kind: String = row.get(3)?;
            Ok((SymbolId::new(id as u64), name, qname, kind))
        })?;

        let mut symbols = Vec::new();
        for r in rows {
            symbols.push(r?);
        }
        Ok(symbols)
    }

    /// Returns the total count of files registered in SQLite.
    pub fn file_count(&self) -> StorageResult<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
        Ok(count as usize)
    }

    /// Returns the total count of symbols registered in SQLite.
    pub fn symbol_count(&self) -> StorageResult<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
        Ok(count as usize)
    }

    /// Returns the total count of edges registered in SQLite.
    pub fn edge_count(&self) -> StorageResult<usize> {
        let conn = self.conn.lock();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))?;
        Ok(count as usize)
    }
}
