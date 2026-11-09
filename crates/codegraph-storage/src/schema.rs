//! Relational schema definitions and initialization for SQLite WAL storage.

use rusqlite::Connection;
use crate::error::StorageResult;

/// SQL statements for initializing CodeGraph persistence schema.
pub const INIT_SCHEMA_SQL: &str = r#"
-- Revisions tracking durable and transient graph states
CREATE TABLE IF NOT EXISTS revisions (
    revision_id TEXT PRIMARY KEY,
    parent_revision_id TEXT,
    commit_hash TEXT,
    branch TEXT,
    timestamp INTEGER NOT NULL,
    author TEXT,
    message TEXT,
    is_checkpoint INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_revisions_parent ON revisions(parent_revision_id);
CREATE INDEX IF NOT EXISTS idx_revisions_commit ON revisions(commit_hash);

-- File entities tracked with content hashes
CREATE TABLE IF NOT EXISTS files (
    file_id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    content_hash TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    line_count INTEGER NOT NULL,
    language TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_files_path ON files(path);
CREATE INDEX IF NOT EXISTS idx_files_hash ON files(content_hash);

-- Authoritative symbol declarations
CREATE TABLE IF NOT EXISTS symbols (
    symbol_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    qualified_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    visibility TEXT NOT NULL,
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    start_line INTEGER NOT NULL,
    start_col INTEGER NOT NULL,
    start_byte INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    end_col INTEGER NOT NULL,
    end_byte INTEGER NOT NULL,
    confidence TEXT NOT NULL,
    is_async INTEGER NOT NULL DEFAULT 0,
    signature TEXT,
    docstring TEXT
);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_symbols_qname ON symbols(qualified_name);

-- Directed relationship edges
CREATE TABLE IF NOT EXISTS edges (
    source_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
    target_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
    relationship TEXT NOT NULL,
    confidence TEXT NOT NULL,
    call_site_start_byte INTEGER,
    call_site_end_byte INTEGER,
    revision_id TEXT REFERENCES revisions(revision_id) ON DELETE SET NULL,
    PRIMARY KEY (source_id, target_id, relationship)
);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id);
CREATE INDEX IF NOT EXISTS idx_edges_revision ON edges(revision_id);

-- Compressed full graph checkpoints (Zstandard)
CREATE TABLE IF NOT EXISTS snapshots (
    revision_id TEXT PRIMARY KEY REFERENCES revisions(revision_id) ON DELETE CASCADE,
    compressed_graph BLOB NOT NULL,
    uncompressed_size INTEGER NOT NULL,
    compressed_size INTEGER NOT NULL,
    node_count INTEGER NOT NULL,
    edge_count INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

-- Compressed incremental graph deltas (Zstandard)
CREATE TABLE IF NOT EXISTS deltas (
    delta_id INTEGER PRIMARY KEY AUTOINCREMENT,
    from_revision TEXT NOT NULL REFERENCES revisions(revision_id) ON DELETE CASCADE,
    to_revision TEXT NOT NULL REFERENCES revisions(revision_id) ON DELETE CASCADE,
    compressed_delta BLOB NOT NULL,
    uncompressed_size INTEGER NOT NULL,
    compressed_size INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_deltas_pair ON deltas(from_revision, to_revision);

-- Content-addressed source blobs for source deduplication
CREATE TABLE IF NOT EXISTS blobs (
    hash TEXT PRIMARY KEY,
    size_bytes INTEGER NOT NULL,
    ref_count INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL,
    content BLOB NOT NULL
);

-- Storage component accounting and quota tracking
CREATE TABLE IF NOT EXISTS storage_accounting (
    component TEXT PRIMARY KEY,
    allocated_bytes INTEGER NOT NULL DEFAULT 0,
    quota_bytes INTEGER NOT NULL DEFAULT 0,
    last_compacted_at INTEGER NOT NULL
);
"#;

/// Configures SQLite pragmatic performance settings: WAL mode, synchronous=NORMAL, 64MB cache.
pub fn configure_sqlite_pragmas(conn: &Connection) -> StorageResult<()> {
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        PRAGMA cache_size = -64000;
        PRAGMA temp_store = MEMORY;
        PRAGMA mmap_size = 268435456; -- 256MB memory map
        "#,
    )?;
    Ok(())
}

/// Applies schema migration initializing all required tables and indices.
pub fn initialize_schema(conn: &Connection) -> StorageResult<()> {
    configure_sqlite_pragmas(conn)?;
    conn.execute_batch(INIT_SCHEMA_SQL)?;
    Ok(())
}

