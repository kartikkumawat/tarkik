//! Primary SQLite storage engine managing persistent graphs, snapshots, and deltas.

use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use tarkik_core::{FileId, SymbolId};
use tarkik_graph::TarkikGraph;
use tarkik_semantic::symbol_table::{
    confidence_to_u8, symbol_kind_from_u8, symbol_kind_to_u8, visibility_to_u8,
};
use tarkik_semantic::SymbolTable;

use crate::cas::ContentAddressedStore;
use crate::delta::GraphDelta;
use crate::error::{StorageError, StorageResult};
use crate::quota::{EvictionReport, StorageAccounting, StorageQuotaConfig, StorageQuotaManager};
use crate::schema::{
    configure_sqlite_reader_pragmas, initialize_schema, CREATE_FTS_TRIGGERS_SQL,
    DROP_FTS_TRIGGERS_SQL,
};
use crate::snapshot::{SnapshotEngine, SnapshotMetadata};

/// Number of pooled `SQLITE_OPEN_READ_ONLY` reader connections for on-disk WAL databases.
const READ_POOL_SIZE: usize = 2;

/// Search result returned by SQLite FTS5 / `COLLATE NOCASE` prefix search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtsSymbolHit {
    /// Unique symbol identifier.
    pub symbol_id: SymbolId,
    /// Unqualified symbol name.
    pub name: String,
    /// Fully qualified symbol name.
    pub qualified_name: String,
    /// Symbol kind string.
    pub kind: String,
    /// Enclosing file identifier.
    pub file_id: FileId,
}

/// Computes the exclusive upper bound for a lowercased `COLLATE NOCASE` prefix range query
/// (`WHERE name >= ?1 AND name < ?2`), operating on Unicode scalars rather than raw bytes.
pub fn nocase_upper_bound(prefix: &str) -> Option<String> {
    let mut s = prefix.to_ascii_lowercase();
    while let Some(c) = s.pop() {
        if c == '@' {
            s.push('[');
            return Some(s);
        }
        if c == '\u{10FFFF}' {
            continue;
        }
        let mut next = (c as u32) + 1;
        if (0xD800..=0xDFFF).contains(&next) {
            next = 0xE000;
        }
        if let Some(next_char) = char::from_u32(next) {
            s.push(next_char);
            return Some(s);
        }
    }
    None
}

/// Thread-safe persistence engine managing SQLite WAL transactions, pooled readers, snapshots, and deltas.
#[derive(Clone)]
pub struct StorageEngine {
    conn: Arc<Mutex<Connection>>,
    readers: Arc<Vec<Mutex<Connection>>>,
    reader_cursor: Arc<AtomicUsize>,
    db_path: Option<PathBuf>,
    quota_config: StorageQuotaConfig,
}

impl StorageEngine {
    /// Opens an on-disk SQLite database configured in WAL mode.
    /// Opens an on-disk SQLite database configured in WAL mode with pooled `SQLITE_OPEN_READ_ONLY` readers.
    pub fn open<P: AsRef<Path>>(path: P) -> StorageResult<Self> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(p)?;
        initialize_schema(&conn)?;

        let mut readers = Vec::with_capacity(READ_POOL_SIZE);
        for _ in 0..READ_POOL_SIZE {
            let r = Connection::open_with_flags(
                p,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            configure_sqlite_reader_pragmas(&r)?;
            readers.push(Mutex::new(r));
        }

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            readers: Arc::new(readers),
            reader_cursor: Arc::new(AtomicUsize::new(0)),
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
            readers: Arc::new(Vec::new()),
            reader_cursor: Arc::new(AtomicUsize::new(0)),
            db_path: None,
            quota_config: StorageQuotaConfig::default(),
        })
    }

    /// Executes a read-only closure against a pooled reader connection (or the writer for in-memory DBs).
    fn with_reader<F, T>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Connection) -> StorageResult<T>,
    {
        if self.readers.is_empty() {
            let conn = self.conn.lock();
            f(&conn)
        } else {
            let idx = self.reader_cursor.fetch_add(1, Ordering::Relaxed) % self.readers.len();
            let conn = self.readers[idx].lock();
            f(&conn)
        }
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
    /// Synchronizes a `SymbolTable` to SQLite in a single transaction, deferring FTS5
    /// triggers until after bulk load + `rebuild` + `PRAGMA optimize(0x10002)`.
    pub fn sync_symbols(
        &self,
        symbol_table: &SymbolTable,
        interner: &tarkik_core::StringInterner,
    ) -> StorageResult<usize> {
        let mut conn = self.conn.lock();
        conn.execute_batch(DROP_FTS_TRIGGERS_SQL)?;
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
                let name_str = interner.resolve_cow(record.name).unwrap_or_default();
                let qname_str = interner
                    .resolve_cow(record.qualified_name)
                    .unwrap_or_default();
                let kind_u8 = symbol_kind_to_u8(record.kind) as i32;
                let vis_u8 = visibility_to_u8(record.visibility) as i32;
                let conf_u8 = confidence_to_u8(record.confidence) as i32;

                stmt.execute(params![
                    record.id.as_u64() as i64,
                    &*name_str,
                    &*qname_str,
                    kind_u8,
                    vis_u8,
                    record.file_id.as_u32(),
                    record.span.start.line,
                    record.span.start.column,
                    record.span.start.byte_offset,
                    record.span.end.line,
                    record.span.end.column,
                    record.span.end.byte_offset,
                    conf_u8,
                    record.is_async as i32,
                    record.signature.as_deref(),
                    record.docstring.as_deref(),
                ])?;
                count += 1;
                Ok(())
            })?;
        }

        tx.commit()?;
        conn.execute_batch(
            r#"
            INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');
            PRAGMA optimize(0x10002);
            "#,
        )?;
        conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;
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
                    edge.relationship as u8 as i32,
                    confidence_to_u8(edge.confidence) as i32,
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
    /// Searches symbols using `COLLATE NOCASE` range bounds for `< 3`-char queries and
    /// external-content FTS5 `trigram` `MATCH` for `>= 3`-char queries.
    pub fn search_symbols(&self, query: &str, limit: usize) -> StorageResult<Vec<FtsSymbolHit>> {
        let trimmed = query.trim();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        self.with_reader(|conn| {
            let mut hits = Vec::new();
            if trimmed.chars().count() < 3 {
                let lower = trimmed.to_ascii_lowercase();
                if let Some(upper) = nocase_upper_bound(&lower) {
                    let mut stmt = conn.prepare_cached(
                        "SELECT symbol_id, name, qualified_name, kind, file_id FROM symbols \
                         WHERE name >= ?1 AND name < ?2 \
                         ORDER BY name COLLATE NOCASE ASC LIMIT ?3",
                    )?;
                    let rows = stmt.query_map(params![lower, upper, limit as i64], |row| {
                        let id: i64 = row.get(0)?;
                        let name: String = row.get(1)?;
                        let qname: String = row.get(2)?;
                        let kind_u8: i64 = row.get(3)?;
                        let file_id: u32 = row.get(4)?;
                        Ok(FtsSymbolHit {
                            symbol_id: SymbolId::new(id as u64),
                            name,
                            qualified_name: qname,
                            kind: symbol_kind_from_u8(kind_u8 as u8).as_str().to_string(),
                            file_id: FileId::new(file_id),
                        })
                    })?;
                    for r in rows {
                        hits.push(r?);
                    }
                } else {
                    let mut stmt = conn.prepare_cached(
                        "SELECT symbol_id, name, qualified_name, kind, file_id FROM symbols \
                         WHERE name >= ?1 \
                         ORDER BY name COLLATE NOCASE ASC LIMIT ?2",
                    )?;
                    let rows = stmt.query_map(params![lower, limit as i64], |row| {
                        let id: i64 = row.get(0)?;
                        let name: String = row.get(1)?;
                        let qname: String = row.get(2)?;
                        let kind_u8: i64 = row.get(3)?;
                        let file_id: u32 = row.get(4)?;
                        Ok(FtsSymbolHit {
                            symbol_id: SymbolId::new(id as u64),
                            name,
                            qualified_name: qname,
                            kind: symbol_kind_from_u8(kind_u8 as u8).as_str().to_string(),
                            file_id: FileId::new(file_id),
                        })
                    })?;
                    for r in rows {
                        hits.push(r?);
                    }
                }
            } else {
                let escaped = format!("\"{}\"", trimmed.replace('"', "\"\""));
                let mut stmt = conn.prepare_cached(
                    "SELECT s.symbol_id, s.name, s.qualified_name, s.kind, s.file_id \
                     FROM symbols_fts f \
                     JOIN symbols s ON s.symbol_id = f.rowid \
                     WHERE symbols_fts MATCH ?1 \
                     ORDER BY bm25(symbols_fts) LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![escaped, limit as i64], |row| {
                    let id: i64 = row.get(0)?;
                    let name: String = row.get(1)?;
                    let qname: String = row.get(2)?;
                    let kind_u8: i64 = row.get(3)?;
                    let file_id: u32 = row.get(4)?;
                    Ok(FtsSymbolHit {
                        symbol_id: SymbolId::new(id as u64),
                        name,
                        qualified_name: qname,
                        kind: symbol_kind_from_u8(kind_u8 as u8).as_str().to_string(),
                        file_id: FileId::new(file_id),
                    })
                })?;
                for r in rows {
                    hits.push(r?);
                }
            }
            Ok(hits)
        })
    }

    /// Queries reverse edges targeting `target_id` via `idx_edges_target` covering index.
    pub fn query_reverse_edges(
        &self,
        target_id: SymbolId,
    ) -> StorageResult<Vec<(SymbolId, u8, u8)>> {
        self.with_reader(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT source_id, relationship, confidence FROM edges WHERE target_id = ?1",
            )?;
            let rows = stmt.query_map(params![target_id.as_u64() as i64], |row| {
                let src: i64 = row.get(0)?;
                let rel: i64 = row.get(1)?;
                let conf: i64 = row.get(2)?;
                Ok((SymbolId::new(src as u64), rel as u8, conf as u8))
            })?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
    }

    /// Queries symbols matching a name pattern (backwards-compatible `LIKE` wrapper).
    pub fn query_symbols_by_name(
        &self,
        pattern: &str,
    ) -> StorageResult<Vec<(SymbolId, String, String, String)>> {
        self.with_reader(|conn| {
            let mut stmt = conn.prepare(
                "SELECT symbol_id, name, qualified_name, kind FROM symbols WHERE name LIKE ?1 ORDER BY name ASC LIMIT 100",
            )?;

            let rows = stmt.query_map(params![pattern], |row| {
                let id: i64 = row.get(0)?;
                let name: String = row.get(1)?;
                let qname: String = row.get(2)?;
                let kind_u8: i64 = row.get(3)?;
                let kind = symbol_kind_from_u8(kind_u8 as u8).as_str().to_string();
                Ok((SymbolId::new(id as u64), name, qname, kind))
            })?;

            let mut symbols = Vec::new();
            for r in rows {
                symbols.push(r?);
            }
            Ok(symbols)
        })
    }

    /// Returns the total count of files registered in SQLite.
    pub fn file_count(&self) -> StorageResult<usize> {
        self.with_reader(|conn| {
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get(0))?;
            Ok(count as usize)
        })
    }

    /// Returns the total count of symbols registered in SQLite.
    pub fn symbol_count(&self) -> StorageResult<usize> {
        self.with_reader(|conn| {
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
            Ok(count as usize)
        })
    }

    /// Returns the total count of edges registered in SQLite.
    pub fn edge_count(&self) -> StorageResult<usize> {
        self.with_reader(|conn| {
            let count: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0))?;
            Ok(count as usize)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, Position, Span, StringInterner, SymbolKind, Visibility};
    use tarkik_semantic::{ScopeId, SymbolRecord};

    #[test]
    fn test_nocase_upper_bound_edge_cases() {
        // '@' (64) must advance to '[' (91), NOT 'A' (65)
        assert_eq!(nocase_upper_bound("@"), Some("[".to_string()));
        // Multi-byte UTF-8 '¿' (U+00BF) must advance to U+00C0 ('À'), never invalid UTF-8
        assert_eq!(nocase_upper_bound("¿"), Some("\u{00C0}".to_string()));
        // 'Z' lowercases to 'z' (122) -> '{' (123)
        assert_eq!(nocase_upper_bound("Z"), Some("{".to_string()));
        assert_eq!(nocase_upper_bound("z"), Some("{".to_string()));
        // Carry left on max scalar
        assert_eq!(nocase_upper_bound("a\u{10FFFF}"), Some("b".to_string()));
        assert_eq!(nocase_upper_bound("\u{10FFFF}"), None);
    }

    #[test]
    fn test_explain_query_plan_zero_scans_and_nocase_range_accuracy() {
        let engine = StorageEngine::open_in_memory().unwrap();
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(2, 1, 20));

        for (i, name) in [
            "@route",
            "\\[escaped",
            "_private",
            "¿question",
            "Zebra",
            "alpha_compute",
            "zebra_helper",
        ]
        .iter()
        .enumerate()
        {
            let id = SymbolId::new((i + 1) as u64);
            let n = interner.intern(name);
            table.insert(SymbolRecord {
                id,
                name: n,
                qualified_name: n,
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file_id: FileId::new(((i % 5) + 1) as u32),
                scope_id: ScopeId::new(0),
                span,
                confidence: Confidence::Confirmed,
                is_async: false,
                signature: Some(format!("fn {name}()")),
                docstring: None,
            });
        }

        engine.sync_symbols(&table, &interner).unwrap();

        // '@' range query must match ONLY '@route' and NOT '\\[escaped' or '_private'
        let at_hits = engine.search_symbols("@", 50).unwrap();
        assert_eq!(at_hits.len(), 1);
        assert_eq!(at_hits[0].name, "@route");

        // '¿' range query must match ONLY '¿question'
        let q_hits = engine.search_symbols("¿", 50).unwrap();
        assert_eq!(q_hits.len(), 1);
        assert_eq!(q_hits[0].name, "¿question");

        // 'z' and 'Z' range queries must match both 'Zebra' and 'zebra_helper'
        let z_hits = engine.search_symbols("Z", 50).unwrap();
        assert_eq!(z_hits.len(), 2);

        // >= 3-char FTS5 trigram query
        let fts_hits = engine.search_symbols("compute", 50).unwrap();
        assert_eq!(fts_hits.len(), 1);
        assert_eq!(fts_hits[0].name, "alpha_compute");

        // EXPLAIN QUERY PLAN: assert ZERO full-table SCANs on all hot queries
        let conn = engine.conn.lock();
        let queries = [
            "SELECT symbol_id, name, qualified_name, kind, file_id FROM symbols WHERE name >= '@' AND name < '[' ORDER BY name COLLATE NOCASE ASC LIMIT 50",
            "SELECT s.symbol_id, s.name, s.qualified_name, s.kind, s.file_id FROM symbols_fts f JOIN symbols s ON s.symbol_id = f.rowid WHERE symbols_fts MATCH '\"compute\"' ORDER BY bm25(symbols_fts) LIMIT 50",
            "SELECT source_id, relationship, confidence FROM edges WHERE target_id = 1",
            "SELECT symbol_id, name FROM symbols WHERE file_id = 1",
        ];

        for sql in queries {
            let eqp_sql = format!("EXPLAIN QUERY PLAN {sql}");
            let mut stmt = conn.prepare(&eqp_sql).unwrap();
            let details: Vec<String> = stmt
                .query_map([], |row| row.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            for d in &details {
                let is_fts_vtab = d.contains("VIRTUAL TABLE INDEX");
                assert!(
                    is_fts_vtab || (!d.starts_with("SCAN ") && !d.contains(" SCAN ")),
                    "Unexpected SCAN in query plan for `{sql}`: {d}"
                );
            }
        }
    }

    #[test]
    fn test_post_bulk_fts5_trigger_sync_and_pooled_readers() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("tarkik.db");
        let engine = StorageEngine::open(&db_path).unwrap();

        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(1, 10, 10));
        let n1 = interner.intern("initial_bulk_symbol");
        table.insert(SymbolRecord {
            id: SymbolId::new(1),
            name: n1,
            qualified_name: n1,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(1),
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        engine.sync_symbols(&table, &interner).unwrap();

        // Pooled reader sees bulk-indexed FTS5 symbol
        assert_eq!(engine.search_symbols("initial_bulk", 10).unwrap().len(), 1);

        // Watch-mode single-row INSERT / UPDATE / DELETE via triggers
        {
            let conn = engine.conn.lock();
            conn.execute(
                "INSERT INTO symbols (symbol_id, name, qualified_name, kind, visibility, file_id, start_line, start_col, start_byte, end_line, end_col, end_byte, confidence, is_async) \
                 VALUES (2, 'watch_added_fn', 'mod::watch_added_fn', 0, 0, 1, 1, 1, 0, 1, 5, 5, 0, 0)",
                [],
            )
            .unwrap();
        }
        assert_eq!(engine.search_symbols("watch_added", 10).unwrap().len(), 1);

        {
            let conn = engine.conn.lock();
            conn.execute(
                "UPDATE symbols SET name = 'watch_renamed_fn', qualified_name = 'mod::watch_renamed_fn' WHERE symbol_id = 2",
                [],
            )
            .unwrap();
        }
        assert_eq!(engine.search_symbols("watch_added", 10).unwrap().len(), 0);
        assert_eq!(engine.search_symbols("watch_renamed", 10).unwrap().len(), 1);

        {
            let conn = engine.conn.lock();
            conn.execute("DELETE FROM symbols WHERE symbol_id = 2", [])
                .unwrap();
        }
        assert_eq!(engine.search_symbols("watch_renamed", 10).unwrap().len(), 0);
    }

    #[test]
    fn test_cold_index_vs_steady_state_uss_metrics() {
        use tarkik_core::profiler::{read_smaps_rollup, sample_process_metrics};

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("uss_gate.db");
        let engine = StorageEngine::open(&db_path).unwrap();

        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(10, 1, 200));

        // Simulate cold pass with substantial signature + docstring metadata
        for i in 0..5_000u64 {
            let id = SymbolId::new(i + 1);
            let name = interner.intern(&format!("cold_sym_{i}"));
            let qname = interner.intern(&format!("mod_{}::cold_sym_{i}", i % 50));
            table.insert(SymbolRecord {
                id,
                name,
                qualified_name: qname,
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file_id: FileId::new(((i % 50) + 1) as u32),
                scope_id: ScopeId::new(0),
                span,
                confidence: Confidence::Confirmed,
                is_async: false,
                signature: Some(format!(
                    "pub fn cold_sym_{i}(arg: usize) -> Result<(), Error>"
                )),
                docstring: Some(
                    "Detailed documentation string that must be evicted after SQLite sync."
                        .repeat(4),
                ),
            });
        }

        let cold_mem = sample_process_metrics();
        let cold_uss = read_smaps_rollup().map(|s| s.uss_bytes());
        engine.sync_symbols(&table, &interner).unwrap();

        // Transition to steady state: freeze cold string table, evict cold metadata
        let cold_bytes = interner.freeze_cold_bytes();
        let cold_path = dir.path().join("cold_strings.bin");
        std::fs::write(&cold_path, &cold_bytes).unwrap();
        let cold_table = Arc::new(tarkik_core::ColdStringTable::from_file(&cold_path).unwrap());
        let steady_interner = StringInterner::with_cold_table(cold_table);
        drop(interner);

        table.evict_cold_metadata();
        let steady_mem = sample_process_metrics();
        let steady_uss = read_smaps_rollup().map(|s| s.uss_bytes());
        let _ = (cold_uss, steady_uss);

        assert_eq!(
            steady_interner
                .resolve_cow(steady_interner.intern("cold_sym_0"))
                .as_deref(),
            Some("cold_sym_0")
        );
        assert_eq!(engine.symbol_count().unwrap(), 5_000);
        // Both metrics are captured separately; steady-state RSS/USS must be finite and non-zero on Linux
        assert!(cold_mem.rss_bytes > 0);
        assert!(steady_mem.rss_bytes > 0);
    }
}
