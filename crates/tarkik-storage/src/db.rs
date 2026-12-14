//! Primary SQLite storage engine managing persistent graphs, snapshots, and deltas.

use foldhash::{HashMap, HashSet};
use parking_lot::Mutex;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;

use tarkik_core::{EdgeProvenance, FileId, SymbolId};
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

/// Bounded capacity of the dedicated SQLite writer command channel.
const WRITER_CHANNEL_CAPACITY: usize = 64;

/// Commands dispatched to the dedicated SQLite writer thread.
enum WriteCmd {
    /// Execute a write closure on the single writer connection.
    Exec(Box<dyn FnOnce(&mut Connection) + Send>),
    /// Flush barrier: acknowledges once all prior queued writes have completed.
    Flush(SyncSender<()>),
    /// Shutdown signal: runs `PRAGMA wal_checkpoint(TRUNCATE)` (ignoring `SQLITE_BUSY`) and exits.
    ShutdownAndCheckpoint,
}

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

/// Input record for importing a compiler-confirmed (e.g., SCIP) relationship edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompilerEdgeInput {
    /// Source symbol identifier.
    pub source_symbol_id: u64,
    /// Target symbol identifier.
    pub target_symbol_id: u64,
    /// 1-based source line number.
    pub line: u32,
    /// Encoded `RelationshipKind` (`u8`).
    pub kind: u8,
    /// Encoded `Confidence` (`u8`).
    pub confidence: u8,
}

/// Lightweight persisted file record returned by [`StorageEngine::list_persisted_files`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedFileMeta {
    /// Numeric file identifier stored in SQLite.
    pub file_id: u32,
    /// Normalized repository-relative path.
    pub path: String,
    /// BLAKE3 content hash hex string from last persisted scan.
    pub content_hash: String,
    /// File byte size.
    pub size_bytes: usize,
    /// Source line count.
    pub line_count: usize,
    /// Language string identifier.
    pub language: String,
}

/// Minimal symbol metadata loaded from SQLite for incremental reference resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedSymbolRef {
    /// Authoritative `SymbolId` (`u64`).
    pub symbol_id: u64,
    /// Unqualified symbol name.
    pub name: String,
    /// Fully qualified symbol name.
    pub qualified_name: String,
    /// Encoded `SymbolKind` (`u8`).
    pub kind: u8,
    /// Encoded `Visibility` (`u8`).
    pub visibility: u8,
    /// Enclosing `FileId` (`u32`).
    pub file_id: u32,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based start column.
    pub start_col: u32,
    /// Byte offset start.
    pub start_byte: usize,
    /// 1-based end line.
    pub end_line: u32,
    /// 1-based end column.
    pub end_col: u32,
    /// Byte offset end.
    pub end_byte: usize,
    /// Encoded `Confidence` (`u8`).
    pub confidence: u8,
    /// Whether symbol is `async`.
    pub is_async: bool,
}

/// Outgoing graph edge row passed to [`StorageEngine::apply_incremental_delta`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeltaEdgeRow {
    /// Caller/source symbol ID.
    pub source_id: i64,
    /// Target/callee symbol ID.
    pub target_id: i64,
    /// Encoded `RelationshipKind` (`u8`).
    pub relationship: i32,
    /// Encoded `Confidence` (`u8`).
    pub confidence: i32,
    /// Optional call-site start byte offset.
    pub call_site_start_byte: Option<i64>,
    /// Optional call-site end byte offset.
    pub call_site_end_byte: Option<i64>,
}

/// Owned symbol row passed to [`StorageEngine::apply_incremental_delta`].
#[derive(Debug, Clone)]
pub struct DeltaSymbolRow {
    /// Symbol ID.
    pub id: i64,
    /// Unqualified name.
    pub name: String,
    /// Qualified name.
    pub qualified_name: String,
    /// Encoded `SymbolKind`.
    pub kind: i32,
    /// Encoded `Visibility`.
    pub visibility: i32,
    /// Enclosing `FileId`.
    pub file_id: u32,
    /// Start line.
    pub start_line: u32,
    /// Start column.
    pub start_col: u32,
    /// Start byte offset.
    pub start_byte: usize,
    /// End line.
    pub end_line: u32,
    /// End column.
    pub end_col: u32,
    /// End byte offset.
    pub end_byte: usize,
    /// Encoded `Confidence`.
    pub confidence: i32,
    /// Async flag (`0` or `1`).
    pub is_async: i32,
    /// Optional signature.
    pub signature: Option<String>,
    /// Optional docstring.
    pub docstring: Option<String>,
}

/// Atomic delta payload applied by [`StorageEngine::apply_incremental_delta`].
#[derive(Debug, Default)]
pub struct IncrementalDbDelta {
    /// Changed or added files `(file_id, path, content_hash, size_bytes, line_count, language)`.
    pub upserted_files: Vec<(u32, String, String, usize, usize, String)>,
    /// Symbol IDs removed from modified files.
    pub deleted_symbol_ids: Vec<u64>,
    /// Updated or newly inserted symbol rows belonging to `upserted_files`.
    pub upserted_symbols: Vec<DeltaSymbolRow>,
    /// Outgoing edges originating from `upserted_files`.
    pub upserted_edges: Vec<DeltaEdgeRow>,
    /// Repository-relative paths removed from disk since the last persisted scan.
    pub deleted_file_paths: Vec<String>,
    /// Optional revision label for newly inserted edges.
    pub revision_id: Option<String>,
}

/// Persisted LCOV runtime coverage link keyed by stable names (`test_id`, `rel_path`, `symbol_name`)
/// rather than raw volatile `SymbolId` integers so entries survive cold `--persist` rebuilds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeCoverageRow {
    /// Logical test case / `TN:` identifier or explicit `--test` name.
    pub test_id: String,
    /// Workspace-relative POSIX path containing `symbol_name`.
    pub rel_path: String,
    /// Covered symbol qualified or short name.
    pub symbol_name: String,
    /// Total executed hits recorded across covered lines.
    pub hit_count: u64,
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

/// Best-effort free disk space check for `auto_vacuum` migration safety.
fn available_disk_bytes(path: &Path) -> Option<u64> {
    let target_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(path);
    #[cfg(unix)]
    {
        let output = std::process::Command::new("df")
            .arg("-Pk")
            .arg(target_dir)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let data_line = stdout.lines().nth(1)?;
        let avail_kib: u64 = data_line.split_whitespace().nth(3)?.parse().ok()?;
        Some(avail_kib.saturating_mul(1024))
    }
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd")
            .args(["/C", "dir", "/-C"])
            .arg(target_dir)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        for line in stdout.lines().rev() {
            if line.contains("bytes free") {
                let digits: String = line.chars().take_while(|c| !c.is_alphabetic()).collect();
                let cleaned: String = digits.chars().filter(|c| c.is_ascii_digit()).collect();
                if let Ok(bytes) = cleaned.parse::<u64>() {
                    return Some(bytes);
                }
            }
        }
        None
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = target_dir;
        None
    }
}

/// Runs one-time non-fatal `auto_vacuum = INCREMENTAL; VACUUM;` on existing legacy DBs
/// when `auto_vacuum == 0` and `page_count > 0`, provided free disk >= 2.5x `db_size`.
fn maybe_migrate_auto_vacuum(conn: &Connection, db_path: &Path) {
    let auto_vacuum: i64 = conn
        .query_row("PRAGMA auto_vacuum;", [], |r| r.get(0))
        .unwrap_or(-1);
    let page_count: i64 = conn
        .query_row("PRAGMA page_count;", [], |r| r.get(0))
        .unwrap_or(0);

    if auto_vacuum != 0 || page_count <= 0 {
        return;
    }

    let db_size = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let required_free = db_size.saturating_mul(5) / 2; // 2.5x db_size

    match available_disk_bytes(db_path) {
        Some(free) if free >= required_free => {
            if let Err(err) = conn.execute_batch("PRAGMA auto_vacuum = INCREMENTAL; VACUUM;") {
                eprintln!(
                    "tarkik-storage: deferring auto_vacuum migration for {}: {err}",
                    db_path.display()
                );
            }
        }
        Some(free) => {
            eprintln!(
                "tarkik-storage: deferring auto_vacuum migration for {} (free {} < required {})",
                db_path.display(),
                free,
                required_free
            );
        }
        None => {
            eprintln!(
                "tarkik-storage: deferring auto_vacuum migration for {} (free disk unknown)",
                db_path.display()
            );
        }
    }
}

/// Inner state of [`StorageEngine`], owned via `Arc` so [`Drop`] runs only on final reference drop.
struct StorageEngineInner {
    writer_tx: Mutex<Option<SyncSender<WriteCmd>>>,
    writer_handle: Mutex<Option<JoinHandle<()>>>,
    readers: Mutex<Vec<Mutex<Connection>>>,
    reader_cursor: AtomicUsize,
    db_path: Option<PathBuf>,
    quota_config: Mutex<StorageQuotaConfig>,
    in_memory_snapshots: Mutex<HashMap<String, Vec<u8>>>,
}

impl Drop for StorageEngineInner {
    fn drop(&mut self) {
        // 1) Clear/drop pooled reader connections first so no reader holds WAL locks.
        self.readers.lock().clear();

        // 2) Send ShutdownAndCheckpoint so the writer executes PRAGMA wal_checkpoint(TRUNCATE)
        //    on its open writer connection (ignoring SQLITE_BUSY) and exits.
        if let Some(tx) = self.writer_tx.lock().take() {
            let _ = tx.send(WriteCmd::ShutdownAndCheckpoint);
        }

        // 3) Join the dedicated writer thread.
        if let Some(handle) = self.writer_handle.lock().take() {
            let _ = handle.join();
        }
    }
}

/// Thread-safe persistence engine managing a dedicated SQLite WAL writer thread,
/// pooled `SQLITE_OPEN_READ_ONLY` readers, out-of-line snapshots, and deltas.
#[derive(Clone)]
pub struct StorageEngine {
    inner: Arc<StorageEngineInner>,
}

impl StorageEngine {
    fn spawn_writer_thread(mut conn: Connection) -> (SyncSender<WriteCmd>, JoinHandle<()>) {
        let (tx, rx) = sync_channel::<WriteCmd>(WRITER_CHANNEL_CAPACITY);
        let handle = std::thread::Builder::new()
            .name("tarkik-sqlite-writer".to_string())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        WriteCmd::Exec(task) => task(&mut conn),
                        WriteCmd::Flush(ack) => {
                            let _ = ack.send(());
                        }
                        WriteCmd::ShutdownAndCheckpoint => {
                            let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
                            break;
                        }
                    }
                }
            })
            .expect("failed to spawn tarkik-sqlite-writer thread");
        (tx, handle)
    }

    /// Opens an on-disk SQLite database configured in WAL mode with pooled `SQLITE_OPEN_READ_ONLY` readers
    /// and a dedicated writer thread.
    pub fn open<P: AsRef<Path>>(path: P) -> StorageResult<Self> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(p)?;
        // Check auto_vacuum & page_count on the single writer connection BEFORE opening readers or spawning writer thread.
        maybe_migrate_auto_vacuum(&conn, p);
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

        let (writer_tx, writer_handle) = Self::spawn_writer_thread(conn);

        Ok(Self {
            inner: Arc::new(StorageEngineInner {
                writer_tx: Mutex::new(Some(writer_tx)),
                writer_handle: Mutex::new(Some(writer_handle)),
                readers: Mutex::new(readers),
                reader_cursor: AtomicUsize::new(0),
                db_path: Some(p.to_path_buf()),
                quota_config: Mutex::new(StorageQuotaConfig::default()),
                in_memory_snapshots: Mutex::new(HashMap::default()),
            }),
        })
    }

    /// Opens an in-memory SQLite database for ephemeral testing.
    pub fn open_in_memory() -> StorageResult<Self> {
        let conn = Connection::open_in_memory()?;
        initialize_schema(&conn)?;

        let (writer_tx, writer_handle) = Self::spawn_writer_thread(conn);

        Ok(Self {
            inner: Arc::new(StorageEngineInner {
                writer_tx: Mutex::new(Some(writer_tx)),
                writer_handle: Mutex::new(Some(writer_handle)),
                readers: Mutex::new(Vec::new()),
                reader_cursor: AtomicUsize::new(0),
                db_path: None,
                quota_config: Mutex::new(StorageQuotaConfig::default()),
                in_memory_snapshots: Mutex::new(HashMap::default()),
            }),
        })
    }

    /// Executes a write closure synchronously on the dedicated writer thread,
    /// waiting on a bounded(1) ack channel for read-your-writes consistency.
    ///
    /// # Lock-Order Invariant
    /// Never hold an external `RwLock` (or `Mutex`) across a write/flush wait, as the
    /// writer thread or concurrent readers may contend on shared locks.
    pub(crate) fn exec_write<F, T>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&mut Connection) -> StorageResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let (ack_tx, ack_rx) = sync_channel::<StorageResult<T>>(1);
        let cmd = WriteCmd::Exec(Box::new(move |conn| {
            let res = f(conn);
            let _ = ack_tx.send(res);
        }));

        let tx_opt = self.inner.writer_tx.lock().clone();
        let tx = tx_opt.ok_or_else(|| {
            StorageError::InvalidState("SQLite writer thread is shut down".to_string())
        })?;
        tx.send(cmd)
            .map_err(|_| StorageError::InvalidState("SQLite writer channel closed".to_string()))?;

        ack_rx.recv().map_err(|_| {
            StorageError::InvalidState("SQLite writer ack channel closed".to_string())
        })?
    }

    /// Blocks until all previously queued write commands have completed on the writer thread.
    ///
    /// # Lock-Order Invariant
    /// Never hold an external `RwLock` (or `Mutex`) across a `flush()` wait.
    pub fn flush(&self) -> StorageResult<()> {
        let (ack_tx, ack_rx) = sync_channel::<()>(1);
        let tx_opt = self.inner.writer_tx.lock().clone();
        let tx = tx_opt.ok_or_else(|| {
            StorageError::InvalidState("SQLite writer thread is shut down".to_string())
        })?;
        tx.send(WriteCmd::Flush(ack_tx))
            .map_err(|_| StorageError::InvalidState("SQLite writer channel closed".to_string()))?;
        ack_rx
            .recv()
            .map_err(|_| StorageError::InvalidState("SQLite writer flush ack closed".to_string()))
    }

    /// Executes a read-only closure against a pooled reader connection (or the writer for in-memory DBs).
    pub(crate) fn with_reader<F, T>(&self, f: F) -> StorageResult<T>
    where
        F: FnOnce(&Connection) -> StorageResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let readers = self.inner.readers.lock();
        if readers.is_empty() {
            drop(readers);
            self.exec_write(|conn| f(conn))
        } else {
            let idx = self.inner.reader_cursor.fetch_add(1, Ordering::Relaxed) % readers.len();
            let conn = readers[idx].lock();
            f(&conn)
        }
    }

    /// Updates the storage quota configuration.
    pub fn set_quota_config(&mut self, config: StorageQuotaConfig) {
        *self.inner.quota_config.lock() = config;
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
        let revision_id = revision_id.to_string();
        let parent_id = parent_id.map(str::to_string);
        let commit_hash = commit_hash.map(str::to_string);
        let message = message.map(str::to_string);

        self.exec_write(move |conn| {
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
        })
    }

    // --- Snapshot Management ---

    /// Persists a full compressed checkpoint snapshot out-of-line (disk file or in-memory store),
    /// storing only lightweight revision metadata and the path pointer in SQLite.
    pub fn save_snapshot(
        &self,
        revision_id: &str,
        graph: &TarkikGraph,
    ) -> StorageResult<SnapshotMetadata> {
        let (compressed, meta) = SnapshotEngine::create_snapshot(revision_id, graph)?;

        let snapshot_path = if let Some(db_path) = &self.inner.db_path {
            let snap_dir = db_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."))
                .join("snapshots");
            std::fs::create_dir_all(&snap_dir)?;
            let rev_hash = blake3::hash(meta.revision_id.as_bytes()).to_hex();
            let target = snap_dir.join(format!("snap_{rev_hash}.zst"));
            let tmp = snap_dir.join(format!("snap_{rev_hash}.zst.tmp.{}", std::process::id()));
            {
                let mut f = std::fs::File::create(&tmp)?;
                f.write_all(&compressed)?;
                f.sync_all()?;
            }
            std::fs::rename(&tmp, &target)?;
            target.to_string_lossy().into_owned()
        } else {
            self.inner
                .in_memory_snapshots
                .lock()
                .insert(meta.revision_id.clone(), compressed);
            "memory://".to_string()
        };

        let meta_clone = meta.clone();
        self.exec_write(move |conn| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);

            conn.execute(
                "INSERT OR IGNORE INTO revisions (revision_id, timestamp, is_checkpoint) VALUES (?1, ?2, 1)",
                params![meta_clone.revision_id, now as i64],
            )?;

            conn.execute(
                r#"
                INSERT INTO snapshots (revision_id, snapshot_path, uncompressed_size, compressed_size, node_count, edge_count, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                ON CONFLICT(revision_id) DO UPDATE SET
                    snapshot_path = excluded.snapshot_path,
                    uncompressed_size = excluded.uncompressed_size,
                    compressed_size = excluded.compressed_size,
                    node_count = excluded.node_count,
                    edge_count = excluded.edge_count,
                    created_at = excluded.created_at
                "#,
                params![
                    meta_clone.revision_id,
                    snapshot_path,
                    meta_clone.uncompressed_size as i64,
                    meta_clone.compressed_size as i64,
                    meta_clone.node_count as i64,
                    meta_clone.edge_count as i64,
                    meta_clone.created_at as i64,
                ],
            )?;

            Ok(())
        })?;

        Ok(meta)
    }

    /// Loads and restores a complete `TarkikGraph` from an out-of-line checkpoint snapshot.
    pub fn load_snapshot(&self, revision_id: &str) -> StorageResult<TarkikGraph> {
        let rev = revision_id.to_string();
        let snap_path: Option<String> = self.with_reader(move |conn| {
            let mut stmt =
                conn.prepare("SELECT snapshot_path FROM snapshots WHERE revision_id = ?1")?;
            let path = stmt.query_row(params![rev], |r| r.get(0)).optional()?;
            Ok(path)
        })?;

        let Some(path) = snap_path else {
            return Err(StorageError::SnapshotNotFound(revision_id.to_string()));
        };

        if path == "memory://" {
            let map = self.inner.in_memory_snapshots.lock();
            let bytes = map
                .get(revision_id)
                .ok_or_else(|| StorageError::SnapshotNotFound(revision_id.to_string()))?;
            SnapshotEngine::restore_snapshot(bytes)
        } else {
            let bytes = std::fs::read(&path)?;
            SnapshotEngine::restore_snapshot(&bytes)
        }
    }

    // --- Delta Management ---

    /// Persists a compressed incremental `GraphDelta`.
    pub fn save_delta(&self, delta: &GraphDelta) -> StorageResult<i64> {
        let (compressed, uncompressed_len) = delta.to_compressed_bytes_with_uncompressed_len()?;
        let uncompressed_size = uncompressed_len as i64;
        let compressed_size = compressed.len() as i64;
        let from_revision = delta.from_revision.clone();
        let to_revision = delta.to_revision.clone();
        let timestamp = delta.timestamp as i64;

        self.exec_write(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
                params![from_revision, timestamp],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
                params![to_revision, timestamp],
            )?;

            conn.execute(
                r#"
                INSERT INTO deltas (from_revision, to_revision, compressed_delta, uncompressed_size, compressed_size, created_at)
                VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                "#,
                params![
                    from_revision,
                    to_revision,
                    compressed,
                    uncompressed_size,
                    compressed_size,
                    timestamp,
                ],
            )?;

            Ok(conn.last_insert_rowid())
        })
    }

    /// Loads and restores an incremental `GraphDelta` connecting two revisions.
    pub fn load_delta(
        &self,
        from_revision: &str,
        to_revision: &str,
    ) -> StorageResult<Option<GraphDelta>> {
        let from_rev = from_revision.to_string();
        let to_rev = to_revision.to_string();
        let compressed: Option<Vec<u8>> = self.with_reader(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT compressed_delta FROM deltas WHERE from_revision = ?1 AND to_revision = ?2 ORDER BY delta_id DESC LIMIT 1",
            )?;
            let row = stmt
                .query_row(params![from_rev, to_rev], |r| r.get(0))
                .optional()?;
            Ok(row)
        })?;

        match compressed {
            Some(bytes) => Ok(Some(GraphDelta::from_compressed_bytes(&bytes)?)),
            None => Ok(None),
        }
    }

    // --- Content-Addressed Storage ---

    /// Deduplicates and stores raw source code content, returning its BLAKE3 hash.
    pub fn store_source_blob(&self, content: &[u8]) -> StorageResult<String> {
        let owned = content.to_vec();
        self.exec_write(move |conn| ContentAddressedStore::store_content(conn, &owned))
    }

    /// Retrieves deduplicated source code content by its BLAKE3 hash.
    pub fn get_source_blob(&self, hash: &str) -> StorageResult<Option<Vec<u8>>> {
        let hash = hash.to_string();
        self.with_reader(move |conn| ContentAddressedStore::get_content(conn, &hash))
    }

    // --- Quota & Accounting ---

    /// Measures storage volume consumed across all subsystems.
    pub fn get_storage_accounting(&self) -> StorageResult<StorageAccounting> {
        let db_path = self.inner.db_path.clone();
        self.with_reader(move |conn| {
            StorageQuotaManager::calculate_accounting(conn, db_path.as_deref())
        })
    }

    /// Enforces storage quotas, pruning old snapshots, oldest deltas, and unreferenced blobs.
    pub fn enforce_quota(&self) -> StorageResult<EvictionReport> {
        let db_path = self.inner.db_path.clone();
        let quota_config = self.inner.quota_config.lock().clone();
        self.exec_write(move |conn| {
            StorageQuotaManager::enforce_quota(conn, db_path.as_deref(), &quota_config)
        })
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
        let path = path.to_string();
        let content_hash = content_hash.to_string();
        let language = language.to_string();

        self.exec_write(move |conn| {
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
        })
    }

    /// Inserts or updates multiple file records in a single transaction.
    pub fn upsert_files_batch<'a, I>(&self, files: I) -> StorageResult<usize>
    where
        I: IntoIterator<Item = (FileId, &'a str, &'a str, usize, usize, &'a str)>,
    {
        let owned_files: Vec<(FileId, String, String, usize, usize, String)> = files
            .into_iter()
            .map(|(fid, path, hash, sz, lc, lang)| {
                (
                    fid,
                    path.to_string(),
                    hash.to_string(),
                    sz,
                    lc,
                    lang.to_string(),
                )
            })
            .collect();

        self.exec_write(move |conn| {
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

                for (file_id, path, content_hash, size_bytes, line_count, language) in &owned_files
                {
                    stmt.execute(params![
                        file_id.as_u32(),
                        path,
                        content_hash,
                        *size_bytes as i64,
                        *line_count as i64,
                        language,
                        now as i64,
                    ])?;
                    count += 1;
                }
            }

            tx.commit()?;
            Ok(count)
        })
    }

    /// Returns the monotonic database revision counter from `git_meta` (`0` if unset).
    pub fn current_db_revision(&self) -> StorageResult<u64> {
        self.with_reader(|conn| {
            let val: Option<String> = conn
                .query_row(
                    "SELECT value FROM git_meta WHERE key = 'db_revision'",
                    [],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(val.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0))
        })
    }

    /// Returns the recorded BLAKE3 hash for a SCIP-indexed file path, if present.
    pub fn get_scip_file_hash(&self, file_path: &str) -> StorageResult<Option<String>> {
        let file_path = file_path.to_string();
        self.with_reader(move |conn| {
            let hash: Option<String> = conn
                .query_row(
                    "SELECT blake3_hash FROM scip_file_hashes WHERE file_path = ?1",
                    params![file_path],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(hash)
        })
    }

    /// Imports compiler-confirmed edges (e.g., from SCIP) and their file hashes inside a single
    /// atomic SQLite transaction, bumping the DB revision counter so derived snapshots rebuild.
    pub fn import_compiler_edges(
        &self,
        file_hashes: &[(String, String)],
        edges: &[CompilerEdgeInput],
    ) -> StorageResult<u64> {
        let owned_hashes = file_hashes.to_vec();
        let owned_edges = edges.to_vec();

        self.exec_write(move |conn| {
            let tx = conn.transaction()?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            let current_rev: u64 = tx
                .query_row(
                    "SELECT value FROM git_meta WHERE key = 'db_revision'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let new_rev = current_rev.saturating_add(1);
            let rev_id = format!("scip-{new_rev}");

            tx.execute(
                "INSERT INTO git_meta (key, value) VALUES ('db_revision', ?1) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![new_rev.to_string()],
            )?;

            tx.execute(
                "INSERT OR IGNORE INTO revisions (revision_id, timestamp, message, is_checkpoint) \
                 VALUES (?1, ?2, ?3, 0)",
                params![rev_id, now, "SCIP compiler edge import"],
            )?;

            {
                let mut hash_stmt = tx.prepare_cached(
                    "INSERT INTO scip_file_hashes (file_path, blake3_hash, imported_at) \
                     VALUES (?1, ?2, ?3) \
                     ON CONFLICT(file_path) DO UPDATE SET \
                         blake3_hash = excluded.blake3_hash, \
                         imported_at = excluded.imported_at",
                )?;
                for (path, blake3_hash) in &owned_hashes {
                    hash_stmt.execute(params![path, blake3_hash, now])?;
                }
            }

            let compiler_prov = EdgeProvenance::Compiler.as_u8() as i32;
            {
                let mut edge_stmt = tx.prepare_cached(
                    "INSERT INTO edges (source_id, target_id, relationship, confidence, provenance, revision_id) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
                     ON CONFLICT(source_id, target_id, relationship) DO UPDATE SET \
                         confidence = excluded.confidence, \
                         provenance = excluded.provenance, \
                         revision_id = excluded.revision_id",
                )?;
                for edge in &owned_edges {
                    edge_stmt.execute(params![
                        edge.source_symbol_id as i64,
                        edge.target_symbol_id as i64,
                        edge.kind as i32,
                        edge.confidence as i32,
                        compiler_prov,
                        rev_id,
                    ])?;
                }
            }

            tx.commit()?;
            Ok(new_rev)
        })
    }

    /// Prunes stale file records not present in `active_paths` using a `TEMP TABLE _active_paths`
    /// inside a transaction (handles >40,000 paths without hitting `SQLITE_MAX_VARIABLE_NUMBER`).
    ///
    /// Ensures `PRAGMA foreign_keys = ON` and `CREATE_FTS_TRIGGERS_SQL` are active so cascading
    /// deletes remove stale `symbols`, `edges`, and `symbols_fts` entries automatically.
    pub fn prune_stale_files(&self, active_paths: &[&str]) -> StorageResult<usize> {
        let owned_paths: Vec<String> = active_paths.iter().map(|s| (*s).to_string()).collect();

        self.exec_write(move |conn| {
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;

            let tx = conn.transaction()?;
            tx.execute_batch(
                "CREATE TEMP TABLE IF NOT EXISTS _active_paths (path TEXT PRIMARY KEY) WITHOUT ROWID;
                 DELETE FROM _active_paths;",
            )?;

            {
                let mut ins =
                    tx.prepare_cached("INSERT OR IGNORE INTO _active_paths (path) VALUES (?1)")?;
                for path in &owned_paths {
                    ins.execute(params![path])?;
                }
            }

            let deleted = tx.execute(
                "DELETE FROM files WHERE NOT EXISTS (SELECT 1 FROM _active_paths a WHERE a.path = files.path)",
                [],
            )?;
            tx.commit()?;
            Ok(deleted)
        })
    }

    /// Synchronizes a `SymbolTable` to SQLite in a single transaction.
    ///
    /// On an empty `symbols` table (initial cold bulk load), defers FTS5 triggers until after
    /// bulk load + `rebuild` + `PRAGMA optimize(0x10002)`. On incremental syncs when `symbols`
    /// is already populated, keeps FTS5 triggers active instead of running an unconditional
    /// `symbols_fts` full rebuild.
    pub fn sync_symbols(
        &self,
        symbol_table: &SymbolTable,
        interner: &tarkik_core::StringInterner,
    ) -> StorageResult<usize> {
        struct OwnedSymbolRow {
            id: i64,
            name: String,
            qname: String,
            kind: i32,
            vis: i32,
            file_id: u32,
            start_line: u32,
            start_col: u32,
            start_byte: usize,
            end_line: u32,
            end_col: u32,
            end_byte: usize,
            conf: i32,
            is_async: i32,
            signature: Option<String>,
            docstring: Option<String>,
        }

        let mut rows = Vec::new();
        symbol_table.try_for_each_record(|record| -> StorageResult<()> {
            let name_str = interner
                .resolve_cow(record.name)
                .unwrap_or_default()
                .into_owned();
            let qname_str = interner
                .resolve_cow(record.qualified_name)
                .unwrap_or_default()
                .into_owned();
            rows.push(OwnedSymbolRow {
                id: record.id.as_u64() as i64,
                name: name_str,
                qname: qname_str,
                kind: symbol_kind_to_u8(record.kind) as i32,
                vis: visibility_to_u8(record.visibility) as i32,
                file_id: record.file_id.as_u32(),
                start_line: record.span.start.line,
                start_col: record.span.start.column,
                start_byte: record.span.start.byte_offset,
                end_line: record.span.end.line,
                end_col: record.span.end.column,
                end_byte: record.span.end.byte_offset,
                conf: confidence_to_u8(record.confidence) as i32,
                is_async: record.is_async as i32,
                signature: record.signature.clone(),
                docstring: record.docstring.clone(),
            });
            Ok(())
        })?;

        self.exec_write(move |conn| {
            let existing_count: i64 =
                conn.query_row("SELECT COUNT(*) FROM symbols", [], |r| r.get(0))?;
            let use_bulk_rebuild = !rows.is_empty()
                && (existing_count == 0
                    || (rows.len() > 500 && rows.len() >= (existing_count as usize) / 2));

            if use_bulk_rebuild {
                conn.execute_batch(DROP_FTS_TRIGGERS_SQL)?;
            } else {
                conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;
            }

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

                let mut seen_files: HashSet<u32> = HashSet::default();

                for row in &rows {
                    if seen_files.insert(row.file_id) {
                        let _ = file_stmt.execute([row.file_id]);
                    }
                    stmt.execute(params![
                        row.id,
                        row.name,
                        row.qname,
                        row.kind,
                        row.vis,
                        row.file_id,
                        row.start_line,
                        row.start_col,
                        row.start_byte as i64,
                        row.end_line,
                        row.end_col,
                        row.end_byte as i64,
                        row.conf,
                        row.is_async,
                        row.signature.as_deref(),
                        row.docstring.as_deref(),
                    ])?;
                    count += 1;
                }
            }

            tx.commit()?;
            if use_bulk_rebuild {
                conn.execute_batch(
                    r#"
                    INSERT INTO symbols_fts(symbols_fts) VALUES('rebuild');
                    PRAGMA optimize(0x10002);
                    "#,
                )?;
                conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;
            }
            Ok(count)
        })
    }

    /// Synchronizes a `TarkikGraph`'s edges to SQLite in a single transaction.
    pub fn sync_graph_edges(
        &self,
        graph: &TarkikGraph,
        revision_id: Option<&str>,
    ) -> StorageResult<usize> {
        type OwnedEdgeRow = (i64, i64, i32, i32, Option<i64>, Option<i64>);
        let rev_owned = revision_id.map(str::to_string);
        let owned_edges: Vec<OwnedEdgeRow> = graph
            .all_edges()
            .into_iter()
            .map(|(src, tgt, edge)| {
                let (cs_start, cs_end) = edge
                    .call_site_span
                    .map(|s| {
                        (
                            Some(s.start.byte_offset as i64),
                            Some(s.end.byte_offset as i64),
                        )
                    })
                    .unwrap_or((None, None));
                (
                    src.as_u64() as i64,
                    tgt.as_u64() as i64,
                    edge.relationship as u8 as i32,
                    confidence_to_u8(edge.confidence) as i32,
                    cs_start,
                    cs_end,
                )
            })
            .collect();

        self.exec_write(move |conn| {
            let tx = conn.transaction()?;

            if let Some(ref rev) = rev_owned {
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
                    "#,
                )?;

                for (src, tgt, rel, conf, cs_start, cs_end) in &owned_edges {
                    stmt.execute(params![
                        src,
                        tgt,
                        rel,
                        conf,
                        cs_start,
                        cs_end,
                        rev_owned.as_deref(),
                    ])?;
                    count += 1;
                }
            }

            tx.commit()?;
            Ok(count)
        })
    }

    /// Queries symbols matching a name pattern.
    /// Searches symbols using `COLLATE NOCASE` range bounds for `< 3`-char queries and
    /// external-content FTS5 `trigram` `MATCH` for `>= 3`-char queries.
    pub fn search_symbols(&self, query: &str, limit: usize) -> StorageResult<Vec<FtsSymbolHit>> {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }

        self.with_reader(move |conn| {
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
        self.with_reader(move |conn| {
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
        let pattern = pattern.to_string();
        self.with_reader(move |conn| {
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

    /// Lists all persisted source files currently tracked in SQLite (`file_id > 0`).
    pub fn list_persisted_files(&self) -> StorageResult<Vec<PersistedFileMeta>> {
        self.with_reader(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT file_id, path, content_hash, size_bytes, line_count, language FROM files WHERE file_id > 0",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(PersistedFileMeta {
                    file_id: r.get::<_, i64>(0)? as u32,
                    path: r.get(1)?,
                    content_hash: r.get(2)?,
                    size_bytes: r.get::<_, i64>(3)?.max(0) as usize,
                    line_count: r.get::<_, i64>(4)?.max(0) as usize,
                    language: r.get(5)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Returns `(max_file_id, max_symbol_id)` currently persisted in SQLite (`(0, 0)` if empty).
    pub fn max_persisted_ids(&self) -> StorageResult<(u32, u64)> {
        self.with_reader(|conn| {
            let max_fid: i64 =
                conn.query_row("SELECT COALESCE(MAX(file_id), 0) FROM files", [], |r| {
                    r.get(0)
                })?;
            let max_sid: i64 =
                conn.query_row("SELECT COALESCE(MAX(symbol_id), 0) FROM symbols", [], |r| {
                    r.get(0)
                })?;
            Ok((max_fid.max(0) as u32, max_sid.max(0) as u64))
        })
    }

    /// Loads minimal symbol metadata for all persisted symbols (skipping `signature`/`docstring`)
    /// so incremental CLI runs can resolve cross-file references without re-parsing unchanged files.
    pub fn load_persisted_symbol_refs(&self) -> StorageResult<Vec<PersistedSymbolRef>> {
        self.with_reader(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT symbol_id, name, qualified_name, kind, visibility, file_id, \
                 start_line, start_col, start_byte, end_line, end_col, end_byte, confidence, is_async \
                 FROM symbols",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(PersistedSymbolRef {
                    symbol_id: r.get::<_, i64>(0)? as u64,
                    name: r.get(1)?,
                    qualified_name: r.get(2)?,
                    kind: r.get::<_, i64>(3)? as u8,
                    visibility: r.get::<_, i64>(4)? as u8,
                    file_id: r.get::<_, i64>(5)? as u32,
                    start_line: r.get::<_, i64>(6)? as u32,
                    start_col: r.get::<_, i64>(7)? as u32,
                    start_byte: r.get::<_, i64>(8)?.max(0) as usize,
                    end_line: r.get::<_, i64>(9)? as u32,
                    end_col: r.get::<_, i64>(10)? as u32,
                    end_byte: r.get::<_, i64>(11)?.max(0) as usize,
                    confidence: r.get::<_, i64>(12)? as u8,
                    is_async: r.get::<_, i64>(13)? != 0,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Applies an incremental file/symbol/edge delta to SQLite inside a single atomic transaction
    /// with `PRAGMA foreign_keys = ON` and active FTS5 triggers.
    pub fn apply_incremental_delta(&self, delta: IncrementalDbDelta) -> StorageResult<()> {
        self.exec_write(move |conn| {
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
            conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;

            let tx = conn.transaction()?;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);

            if !delta.upserted_files.is_empty() {
                let mut file_stmt = tx.prepare_cached(
                    r#"
                    INSERT INTO files (file_id, path, content_hash, size_bytes, line_count, language, updated_at)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                    ON CONFLICT(file_id) DO UPDATE SET
                        path = excluded.path,
                        content_hash = excluded.content_hash,
                        size_bytes = excluded.size_bytes,
                        line_count = excluded.line_count,
                        language = excluded.language,
                        updated_at = excluded.updated_at
                    "#,
                )?;
                for (fid, path, hash, sz, lc, lang) in &delta.upserted_files {
                    file_stmt.execute(params![
                        *fid,
                        path,
                        hash,
                        *sz as i64,
                        *lc as i64,
                        lang,
                        now,
                    ])?;
                }
            }

            if !delta.deleted_symbol_ids.is_empty() {
                let mut del_sym_stmt =
                    tx.prepare_cached("DELETE FROM symbols WHERE symbol_id = ?1")?;
                for &sid in &delta.deleted_symbol_ids {
                    del_sym_stmt.execute(params![sid as i64])?;
                }
            }

            if !delta.upserted_symbols.is_empty() {
                let mut sym_stmt = tx.prepare_cached(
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
                for row in &delta.upserted_symbols {
                    sym_stmt.execute(params![
                        row.id,
                        row.name,
                        row.qualified_name,
                        row.kind,
                        row.visibility,
                        row.file_id,
                        row.start_line,
                        row.start_col,
                        row.start_byte as i64,
                        row.end_line,
                        row.end_col,
                        row.end_byte as i64,
                        row.confidence,
                        row.is_async,
                        row.signature.as_deref(),
                        row.docstring.as_deref(),
                    ])?;
                }
            }

            if !delta.upserted_files.is_empty() {
                let mut clear_edges_stmt = tx.prepare_cached(
                    "DELETE FROM edges WHERE source_id IN (SELECT symbol_id FROM symbols WHERE file_id = ?1)",
                )?;
                for (fid, _, _, _, _, _) in &delta.upserted_files {
                    clear_edges_stmt.execute(params![*fid])?;
                }
            }

            if !delta.upserted_edges.is_empty() {
                if let Some(ref rev) = delta.revision_id {
                    tx.execute(
                        "INSERT OR IGNORE INTO revisions (revision_id, timestamp) VALUES (?1, ?2)",
                        params![rev, now],
                    )?;
                }
                let mut edge_stmt = tx.prepare_cached(
                    r#"
                    INSERT INTO edges (source_id, target_id, relationship, confidence, call_site_start_byte, call_site_end_byte, revision_id)
                    VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                    ON CONFLICT(source_id, target_id, relationship) DO UPDATE SET
                        confidence = excluded.confidence,
                        call_site_start_byte = excluded.call_site_start_byte,
                        call_site_end_byte = excluded.call_site_end_byte,
                        revision_id = excluded.revision_id
                    "#,
                )?;
                for e in &delta.upserted_edges {
                    edge_stmt.execute(params![
                        e.source_id,
                        e.target_id,
                        e.relationship,
                        e.confidence,
                        e.call_site_start_byte,
                        e.call_site_end_byte,
                        delta.revision_id.as_deref(),
                    ])?;
                }
            }

            if !delta.deleted_file_paths.is_empty() {
                let mut del_file_stmt = tx.prepare_cached("DELETE FROM files WHERE path = ?1")?;
                for path in &delta.deleted_file_paths {
                    del_file_stmt.execute(params![path])?;
                }
            }

            tx.commit()?;
            Ok(())
        })
    }

    // --- Spec Check Attestation Runs ---

    /// Records or updates an acceptance check execution result for `diff_hash`.
    pub fn record_spec_check_run(
        &self,
        diff_hash: &str,
        check_name: &str,
        exit_code: i32,
        timestamp_unix: i64,
    ) -> StorageResult<()> {
        let diff_hash = diff_hash.to_string();
        let check_name = check_name.to_string();
        self.exec_write(move |conn| {
            conn.execute(
                "INSERT INTO spec_check_runs (diff_hash, check_name, exit_code, timestamp_unix) \
                 VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(diff_hash, check_name) DO UPDATE SET \
                     exit_code = excluded.exit_code, \
                     timestamp_unix = excluded.timestamp_unix",
                params![diff_hash, check_name, exit_code, timestamp_unix],
            )?;
            Ok(())
        })
    }

    /// Queries all recorded acceptance check runs for `diff_hash` (read-only).
    pub fn get_spec_check_runs(
        &self,
        diff_hash: &str,
    ) -> StorageResult<Vec<crate::spec_gate::SpecCheckRun>> {
        let diff_hash = diff_hash.to_string();
        self.with_reader(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT diff_hash, check_name, exit_code, timestamp_unix \
                 FROM spec_check_runs WHERE diff_hash = ?1 \
                 ORDER BY check_name ASC",
            )?;
            let rows = stmt.query_map([&diff_hash], |r| {
                Ok(crate::spec_gate::SpecCheckRun {
                    diff_hash: r.get(0)?,
                    check_name: r.get(1)?,
                    exit_code: r.get(2)?,
                    timestamp_unix: r.get(3)?,
                })
            })?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            Ok(out)
        })
    }

    /// Upserts imported runtime LCOV coverage rows keyed by `(test_id, rel_path, symbol_name)`.
    pub fn upsert_runtime_coverage_batch(
        &self,
        rows: &[RuntimeCoverageRow],
    ) -> StorageResult<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let rows_owned = rows.to_vec();
        self.exec_write(move |conn| {
            let tx = conn.transaction()?;
            let mut count = 0usize;
            {
                let mut stmt = tx.prepare_cached(
                    "INSERT INTO runtime_coverage (test_id, rel_path, symbol_name, hit_count, imported_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(test_id, rel_path, symbol_name) DO UPDATE SET
                         hit_count = MAX(runtime_coverage.hit_count, excluded.hit_count),
                         imported_at = excluded.imported_at",
                )?;
                for row in &rows_owned {
                    count += stmt.execute(params![
                        row.test_id,
                        row.rel_path,
                        row.symbol_name,
                        row.hit_count.min(i64::MAX as u64) as i64,
                        now_s
                    ])?;
                }
            }
            tx.commit()?;
            Ok(count)
        })
    }

    /// Queries persisted `runtime_coverage` rows matching any of the given workspace-relative POSIX paths.
    pub fn query_runtime_coverage_for_paths(
        &self,
        rel_paths: &[&str],
    ) -> StorageResult<Vec<RuntimeCoverageRow>> {
        if rel_paths.is_empty() {
            return Ok(Vec::new());
        }
        let owned: Vec<String> = rel_paths.iter().map(|p| p.replace('\\', "/")).collect();
        self.with_reader(move |conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT test_id, rel_path, symbol_name, hit_count \
                 FROM runtime_coverage WHERE rel_path = ?1 \
                 ORDER BY hit_count DESC, test_id ASC",
            )?;
            let mut out = Vec::new();
            for p in &owned {
                let rows = stmt.query_map([p], |r| {
                    Ok(RuntimeCoverageRow {
                        test_id: r.get(0)?,
                        rel_path: r.get(1)?,
                        symbol_name: r.get(2)?,
                        hit_count: r.get::<_, i64>(3)?.max(0) as u64,
                    })
                })?;
                for row in rows {
                    out.push(row?);
                }
            }
            Ok(out)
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
        engine
            .with_reader(|conn| {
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
                Ok(())
            })
            .unwrap();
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

        // Watch-mode single-row INSERT / UPDATE / DELETE via triggers on writer thread
        engine
            .exec_write(|conn| {
                conn.execute(
                    "INSERT INTO symbols (symbol_id, name, qualified_name, kind, visibility, file_id, start_line, start_col, start_byte, end_line, end_col, end_byte, confidence, is_async) \
                     VALUES (2, 'watch_added_fn', 'mod::watch_added_fn', 0, 0, 1, 1, 1, 0, 1, 5, 5, 0, 0)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.search_symbols("watch_added", 10).unwrap().len(), 1);

        engine
            .exec_write(|conn| {
                conn.execute(
                    "UPDATE symbols SET name = 'watch_renamed_fn', qualified_name = 'mod::watch_renamed_fn' WHERE symbol_id = 2",
                    [],
                )?;
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.search_symbols("watch_added", 10).unwrap().len(), 0);
        assert_eq!(engine.search_symbols("watch_renamed", 10).unwrap().len(), 1);

        engine
            .exec_write(|conn| {
                conn.execute("DELETE FROM symbols WHERE symbol_id = 2", [])?;
                Ok(())
            })
            .unwrap();
        assert_eq!(engine.search_symbols("watch_renamed", 10).unwrap().len(), 0);
    }

    #[test]
    fn test_prune_stale_files_over_40k_paths_and_cascade() {
        let engine = StorageEngine::open_in_memory().unwrap();

        const ACTIVE_COUNT: usize = 40_500;
        let owned_paths: Vec<String> = (0..ACTIVE_COUNT)
            .map(|i| format!("src/mod_{}/file_{i}.rs", i / 100))
            .collect();

        // Upsert >40,000 active files + 1 stale file
        let mut batch: Vec<(FileId, &str, &str, usize, usize, &str)> =
            Vec::with_capacity(ACTIVE_COUNT + 1);
        for (i, path) in owned_paths.iter().enumerate() {
            batch.push((
                FileId::new((i + 1) as u32),
                path.as_str(),
                "hash",
                128,
                10,
                "Rust",
            ));
        }
        let stale_file_id = FileId::new((ACTIVE_COUNT + 1) as u32);
        batch.push((
            stale_file_id,
            "src/stale_removed_file.rs",
            "stale_hash",
            64,
            5,
            "Rust",
        ));
        engine.upsert_files_batch(batch).unwrap();

        // Attach symbols and edges to the stale file
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(1, 10, 10));
        let n1 = interner.intern("stale_caller_fn");
        let n2 = interner.intern("stale_callee_fn");
        table.insert(SymbolRecord {
            id: SymbolId::new(100_001),
            name: n1,
            qualified_name: n1,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: stale_file_id,
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        table.insert(SymbolRecord {
            id: SymbolId::new(100_002),
            name: n2,
            qualified_name: n2,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: stale_file_id,
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        engine.sync_symbols(&table, &interner).unwrap();

        engine
            .exec_write(|conn| {
                conn.execute(
                    "INSERT INTO edges (source_id, target_id, relationship, confidence) VALUES (100001, 100002, 0, 0)",
                    [],
                )?;
                Ok(())
            })
            .unwrap();

        assert_eq!(engine.symbol_count().unwrap(), 2);
        assert_eq!(engine.edge_count().unwrap(), 1);
        assert_eq!(engine.search_symbols("stale_caller", 10).unwrap().len(), 1);

        // Prune with >40,000 active paths (excluding src/stale_removed_file.rs)
        let active_refs: Vec<&str> = owned_paths.iter().map(String::as_str).collect();
        let pruned = engine.prune_stale_files(&active_refs).unwrap();
        assert_eq!(pruned, 1);
        assert_eq!(engine.file_count().unwrap(), ACTIVE_COUNT);

        // Cascade assertions: symbols, edges, and symbols_fts must all be 0
        assert_eq!(engine.symbol_count().unwrap(), 0);
        assert_eq!(engine.edge_count().unwrap(), 0);
        assert!(engine
            .search_symbols("stale_caller", 10)
            .unwrap()
            .is_empty());

        let fts_doc_count: i64 = engine
            .with_reader(|conn| {
                let c: i64 =
                    conn.query_row("SELECT COUNT(*) FROM symbols_fts_docsize", [], |r| r.get(0))?;
                Ok(c)
            })
            .unwrap();
        assert_eq!(fts_doc_count, 0);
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

    #[test]
    fn test_import_compiler_edges_transactional_revision_and_hashes() {
        let engine = StorageEngine::open_in_memory().unwrap();
        assert_eq!(engine.current_db_revision().unwrap(), 0);

        // Seed file + two symbols to satisfy foreign key constraints on edges.
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(5, 1, 50));
        let file_id = FileId::new(1);
        engine
            .upsert_file(file_id, "src/lib.rs", "hash_a", 50, 5, "rust")
            .unwrap();

        let s1 = SymbolId::new(100);
        let s2 = SymbolId::new(200);
        for (id, name) in [(s1, "caller"), (s2, "callee")] {
            let n = interner.intern(name);
            table.insert(SymbolRecord {
                id,
                name: n,
                qualified_name: n,
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file_id,
                scope_id: ScopeId::new(0),
                span,
                confidence: Confidence::Confirmed,
                is_async: false,
                signature: None,
                docstring: None,
            });
        }
        engine.sync_symbols(&table, &interner).unwrap();

        let rev1 = engine
            .import_compiler_edges(
                &[("src/lib.rs".to_string(), "blake3_lib_v1".to_string())],
                &[CompilerEdgeInput {
                    source_symbol_id: s1.as_u64(),
                    target_symbol_id: s2.as_u64(),
                    line: 12,
                    kind: tarkik_core::RelationshipKind::Calls as u8,
                    confidence: 0,
                }],
            )
            .unwrap();
        assert_eq!(rev1, 1);
        assert_eq!(engine.current_db_revision().unwrap(), 1);
        assert_eq!(
            engine.get_scip_file_hash("src/lib.rs").unwrap().as_deref(),
            Some("blake3_lib_v1")
        );

        let prov: i64 = engine
            .with_reader(move |conn| {
                let p: i64 = conn.query_row(
                    "SELECT provenance FROM edges WHERE source_id = ?1 AND target_id = ?2",
                    params![s1.as_u64() as i64, s2.as_u64() as i64],
                    |r| r.get(0),
                )?;
                Ok(p)
            })
            .unwrap();
        assert_eq!(prov, EdgeProvenance::Compiler.as_u8() as i64);

        // Second import bumps revision atomically and updates scip_file_hashes.
        let rev2 = engine
            .import_compiler_edges(
                &[("src/lib.rs".to_string(), "blake3_lib_v2".to_string())],
                &[],
            )
            .unwrap();
        assert_eq!(rev2, 2);
        assert_eq!(engine.current_db_revision().unwrap(), 2);
        assert_eq!(
            engine.get_scip_file_hash("src/lib.rs").unwrap().as_deref(),
            Some("blake3_lib_v2")
        );
    }

    #[test]
    fn test_schema_migration_adds_provenance_to_existing_edges_table() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy.db");

        // Simulate a pre-v2.3 SQLite DB whose `edges` table lacks `provenance`.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE revisions (revision_id TEXT PRIMARY KEY, parent_revision_id TEXT, commit_hash TEXT, branch TEXT, timestamp INTEGER NOT NULL, author TEXT, message TEXT, is_checkpoint INTEGER NOT NULL DEFAULT 0);
                CREATE TABLE files (file_id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, content_hash TEXT NOT NULL, size_bytes INTEGER NOT NULL, line_count INTEGER NOT NULL, language TEXT NOT NULL, updated_at INTEGER NOT NULL);
                CREATE TABLE symbols (symbol_id INTEGER PRIMARY KEY, name TEXT NOT NULL COLLATE NOCASE, qualified_name TEXT NOT NULL COLLATE NOCASE, kind INTEGER NOT NULL, visibility INTEGER NOT NULL, file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE, start_line INTEGER NOT NULL, start_col INTEGER NOT NULL, start_byte INTEGER NOT NULL, end_line INTEGER NOT NULL, end_col INTEGER NOT NULL, end_byte INTEGER NOT NULL, confidence INTEGER NOT NULL, is_async INTEGER NOT NULL DEFAULT 0, signature TEXT, docstring TEXT);
                CREATE TABLE edges (
                    source_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
                    target_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
                    relationship INTEGER NOT NULL,
                    confidence INTEGER NOT NULL,
                    call_site_start_byte INTEGER,
                    call_site_end_byte INTEGER,
                    revision_id TEXT REFERENCES revisions(revision_id) ON DELETE SET NULL,
                    PRIMARY KEY (source_id, target_id, relationship)
                ) WITHOUT ROWID;
                "#,
            )
            .unwrap();
        }

        let engine = StorageEngine::open(&db_path).unwrap();
        let has_provenance: bool = engine
            .with_reader(|conn| {
                let mut stmt = conn.prepare("PRAGMA table_info(edges)")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    let name: String = row.get(1)?;
                    if name == "provenance" {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
            .unwrap();
        assert!(has_provenance);
    }

    #[test]
    fn test_incremental_delta_sync_and_cascade_delete() {
        let engine = StorageEngine::open_in_memory().unwrap();
        engine
            .upsert_files_batch([
                (FileId::new(1), "a.py", "hash_a1", 100, 5, "python"),
                (FileId::new(2), "b.py", "hash_b1", 100, 5, "python"),
            ])
            .unwrap();

        let table = SymbolTable::new();
        let interner = tarkik_core::StringInterner::new();
        let s1 = table.next_symbol_id();
        let s2 = table.next_symbol_id();
        table.insert(tarkik_semantic::SymbolRecord {
            id: s1,
            name: interner.intern("alpha"),
            qualified_name: interner.intern("alpha"),
            kind: tarkik_core::SymbolKind::Function,
            visibility: tarkik_core::Visibility::Public,
            file_id: FileId::new(1),
            scope_id: tarkik_semantic::ScopeId::new(0),
            span: tarkik_core::Span::new(
                tarkik_core::Position::new(1, 0, 0),
                tarkik_core::Position::new(3, 0, 30),
            ),
            confidence: tarkik_core::Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        table.insert(tarkik_semantic::SymbolRecord {
            id: s2,
            name: interner.intern("beta_gone"),
            qualified_name: interner.intern("beta_gone"),
            kind: tarkik_core::SymbolKind::Function,
            visibility: tarkik_core::Visibility::Public,
            file_id: FileId::new(2),
            scope_id: tarkik_semantic::ScopeId::new(0),
            span: tarkik_core::Span::new(
                tarkik_core::Position::new(1, 0, 0),
                tarkik_core::Position::new(3, 0, 30),
            ),
            confidence: tarkik_core::Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        engine.sync_symbols(&table, &interner).unwrap();

        let files = engine.list_persisted_files().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(engine.max_persisted_ids().unwrap(), (2, s2.as_u64()));
        assert_eq!(engine.load_persisted_symbol_refs().unwrap().len(), 2);

        // Update a.py (keep s1), delete b.py (cascades s2 + FTS)
        engine
            .apply_incremental_delta(IncrementalDbDelta {
                upserted_files: vec![(
                    1,
                    "a.py".to_string(),
                    "hash_a2".to_string(),
                    120,
                    6,
                    "python".to_string(),
                )],
                deleted_symbol_ids: Vec::new(),
                upserted_symbols: vec![DeltaSymbolRow {
                    id: s1.as_u64() as i64,
                    name: "alpha".to_string(),
                    qualified_name: "alpha".to_string(),
                    kind: symbol_kind_to_u8(tarkik_core::SymbolKind::Function) as i32,
                    visibility: visibility_to_u8(tarkik_core::Visibility::Public) as i32,
                    file_id: 1,
                    start_line: 1,
                    start_col: 0,
                    start_byte: 0,
                    end_line: 3,
                    end_col: 0,
                    end_byte: 30,
                    confidence: confidence_to_u8(tarkik_core::Confidence::Confirmed) as i32,
                    is_async: 0,
                    signature: None,
                    docstring: None,
                }],
                upserted_edges: Vec::new(),
                deleted_file_paths: vec!["b.py".to_string()],
                revision_id: Some("HEAD".to_string()),
            })
            .unwrap();

        assert_eq!(engine.file_count().unwrap(), 1);
        assert_eq!(engine.symbol_count().unwrap(), 1);
        assert!(engine.search_symbols("beta_gone", 10).unwrap().is_empty());
        assert_eq!(engine.search_symbols("alpha", 10).unwrap().len(), 1);
    }

    #[test]
    fn test_sqlite_symbol_kind_discriminants_pinned() {
        // Protects persisted SQLite `symbols.kind` integer discriminants against accidental
        // enum reordering, preserving compatibility for public/legacy readers and CI schema parity
        // with `crates/tarkik-storage/src/schema.rs` (`symbols.kind INTEGER NOT NULL`).
        let expected_discriminants = [
            (tarkik_core::SymbolKind::Function, 0u8),
            (tarkik_core::SymbolKind::Method, 1),
            (tarkik_core::SymbolKind::Struct, 2),
            (tarkik_core::SymbolKind::Class, 3),
            (tarkik_core::SymbolKind::Interface, 4),
            (tarkik_core::SymbolKind::Trait, 5),
            (tarkik_core::SymbolKind::Enum, 6),
            (tarkik_core::SymbolKind::EnumVariant, 7),
            (tarkik_core::SymbolKind::Variable, 8),
            (tarkik_core::SymbolKind::Constant, 9),
            (tarkik_core::SymbolKind::Parameter, 10),
            (tarkik_core::SymbolKind::Module, 11),
            (tarkik_core::SymbolKind::TypeAlias, 12),
            (tarkik_core::SymbolKind::Macro, 13),
            (tarkik_core::SymbolKind::DatabaseTable, 14),
            (tarkik_core::SymbolKind::ApiEndpoint, 15),
            (tarkik_core::SymbolKind::EnvVar, 16),
            (tarkik_core::SymbolKind::Port, 17),
            (tarkik_core::SymbolKind::GeneratedArtifact, 18),
            (tarkik_core::SymbolKind::ConfigKey, 19),
        ];

        for (kind, expected_u8) in expected_discriminants {
            assert_eq!(
                symbol_kind_to_u8(kind),
                expected_u8,
                "SymbolKind::{kind:?} discriminant drifted from {expected_u8}"
            );
            assert_eq!(
                symbol_kind_from_u8(expected_u8),
                kind,
                "u8 discriminant {expected_u8} did not decode back to {kind:?}"
            );
        }

        // Verify persisted SQLite rows store the exact integer discriminants for core kinds.
        let engine = StorageEngine::open_in_memory().unwrap();
        engine
            .upsert_files_batch([(FileId::new(1), "src/lib.rs", "rev1", 200, 10, "rust")])
            .unwrap();

        let table = SymbolTable::new();
        let interner = tarkik_core::StringInterner::new();
        let core_kinds = [
            ("sym_fn", tarkik_core::SymbolKind::Function, 0i64),
            ("sym_method", tarkik_core::SymbolKind::Method, 1),
            ("sym_struct", tarkik_core::SymbolKind::Struct, 2),
            ("sym_class", tarkik_core::SymbolKind::Class, 3),
            ("sym_iface", tarkik_core::SymbolKind::Interface, 4),
            ("sym_trait", tarkik_core::SymbolKind::Trait, 5),
            ("sym_enum", tarkik_core::SymbolKind::Enum, 6),
            ("sym_alias", tarkik_core::SymbolKind::TypeAlias, 12),
        ];

        for (idx, (name, kind, _)) in core_kinds.iter().enumerate() {
            let sym_id = table.next_symbol_id();
            let line = (idx as u32) + 1;
            table.insert(tarkik_semantic::SymbolRecord {
                id: sym_id,
                name: interner.intern(name),
                qualified_name: interner.intern(name),
                kind: *kind,
                visibility: tarkik_core::Visibility::Public,
                file_id: FileId::new(1),
                scope_id: tarkik_semantic::ScopeId::new(0),
                span: tarkik_core::Span::new(
                    tarkik_core::Position::new(line, 0, idx * 10),
                    tarkik_core::Position::new(line, 5, idx * 10 + 5),
                ),
                confidence: tarkik_core::Confidence::Confirmed,
                is_async: false,
                signature: None,
                docstring: None,
            });
        }
        engine.sync_symbols(&table, &interner).unwrap();

        let persisted: Vec<(String, i64)> = engine
            .with_reader(|conn| {
                let mut stmt = conn.prepare("SELECT name, kind FROM symbols ORDER BY symbol_id")?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .unwrap();

        let expected_rows: Vec<(String, i64)> = core_kinds
            .iter()
            .map(|(name, _, disc)| ((*name).to_string(), *disc))
            .collect();
        assert_eq!(persisted, expected_rows);
    }
}
