//! Relational schema definitions and initialization for SQLite WAL storage.

use crate::error::StorageResult;
use rusqlite::Connection;

/// SQL statements for initializing Tarkik persistence schema.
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

-- Authoritative symbol declarations (u8 enum columns + COLLATE NOCASE name)
CREATE TABLE IF NOT EXISTS symbols (
    symbol_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL COLLATE NOCASE,
    qualified_name TEXT NOT NULL COLLATE NOCASE,
    kind INTEGER NOT NULL,
    visibility INTEGER NOT NULL,
    file_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    start_line INTEGER NOT NULL,
    start_col INTEGER NOT NULL,
    start_byte INTEGER NOT NULL,
    end_line INTEGER NOT NULL,
    end_col INTEGER NOT NULL,
    end_byte INTEGER NOT NULL,
    confidence INTEGER NOT NULL,
    is_async INTEGER NOT NULL DEFAULT 0,
    signature TEXT,
    docstring TEXT
);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_name_nocase ON symbols(name COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS idx_symbols_qname ON symbols(qualified_name COLLATE NOCASE);

-- External-content FTS5 trigram index for >= 3-char substring/identifier search
CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name,
    qualified_name,
    signature,
    docstring,
    content='symbols',
    content_rowid='symbol_id',
    tokenize='trigram'
);

-- Directed relationship edges (WITHOUT ROWID + reverse covering index)
CREATE TABLE IF NOT EXISTS edges (
    source_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
    target_id INTEGER NOT NULL REFERENCES symbols(symbol_id) ON DELETE CASCADE,
    relationship INTEGER NOT NULL,
    confidence INTEGER NOT NULL,
    provenance INTEGER NOT NULL DEFAULT 0,
    call_site_start_byte INTEGER,
    call_site_end_byte INTEGER,
    revision_id TEXT REFERENCES revisions(revision_id) ON DELETE SET NULL,
    PRIMARY KEY (source_id, target_id, relationship)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id, source_id, relationship);
CREATE INDEX IF NOT EXISTS idx_edges_revision ON edges(revision_id);

-- Snapshot metadata & disk path pointers (payloads stored out-of-line, not as SQLite BLOBs)
CREATE TABLE IF NOT EXISTS snapshots (
    revision_id TEXT PRIMARY KEY REFERENCES revisions(revision_id) ON DELETE CASCADE,
    snapshot_path TEXT NOT NULL DEFAULT '',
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

-- Git metadata (last processed HEAD SHA for incremental churn/co-change ingestion)
CREATE TABLE IF NOT EXISTS git_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Per-file commit & bugfix churn metrics (cascade-deleted with files)
CREATE TABLE IF NOT EXISTS file_churn (
    file_id INTEGER PRIMARY KEY REFERENCES files(file_id) ON DELETE CASCADE,
    commit_count INTEGER NOT NULL,
    bugfix_count INTEGER NOT NULL
);

-- Symmetric co-change coupling keyed by integer file_ids (file_a_id < file_b_id)
CREATE TABLE IF NOT EXISTS co_changes (
    file_a_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    file_b_id INTEGER NOT NULL REFERENCES files(file_id) ON DELETE CASCADE,
    co_count INTEGER NOT NULL,
    PRIMARY KEY (file_a_id, file_b_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_co_changes_b ON co_changes(file_b_id, file_a_id);

-- Spec check attestation runs keyed by workspace diff hash
CREATE TABLE IF NOT EXISTS spec_check_runs (
    diff_hash TEXT NOT NULL,
    check_name TEXT NOT NULL,
    exit_code INTEGER NOT NULL,
    timestamp_unix INTEGER NOT NULL,
    PRIMARY KEY (diff_hash, check_name)
);

-- SCIP compiler index file hashes for incremental import invalidation
CREATE TABLE IF NOT EXISTS scip_file_hashes (
    file_path TEXT PRIMARY KEY,
    blake3_hash TEXT NOT NULL,
    imported_at INTEGER NOT NULL
);

-- Name-keyed LCOV runtime test coverage surviving slab rebuilds & delta compactions
CREATE TABLE IF NOT EXISTS runtime_coverage (
    test_id TEXT NOT NULL,
    rel_path TEXT NOT NULL,
    symbol_name TEXT NOT NULL,
    hit_count INTEGER NOT NULL DEFAULT 1,
    imported_at INTEGER NOT NULL,
    PRIMARY KEY (test_id, rel_path, symbol_name)
);
CREATE INDEX IF NOT EXISTS idx_runtime_coverage_target
    ON runtime_coverage(rel_path, symbol_name);
"#;

/// SQL statements to drop FTS5 sync triggers before bulk symbol ingestion.
pub const DROP_FTS_TRIGGERS_SQL: &str = r#"
DROP TRIGGER IF EXISTS symbols_ai;
DROP TRIGGER IF EXISTS symbols_ad;
DROP TRIGGER IF EXISTS symbols_au;
"#;

/// SQL statements to attach external-content FTS5 sync triggers after bulk ingestion.
pub const CREATE_FTS_TRIGGERS_SQL: &str = r#"
CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, qualified_name, signature, docstring)
    VALUES (new.symbol_id, new.name, new.qualified_name, new.signature, new.docstring);
END;
CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified_name, signature, docstring)
    VALUES ('delete', old.symbol_id, old.name, old.qualified_name, old.signature, old.docstring);
END;
CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified_name, signature, docstring)
    VALUES ('delete', old.symbol_id, old.name, old.qualified_name, old.signature, old.docstring);
    INSERT INTO symbols_fts(rowid, name, qualified_name, signature, docstring)
    VALUES (new.symbol_id, new.name, new.qualified_name, new.signature, new.docstring);
END;
"#;

/// Configures SQLite writer connection pragmas (tier-scaled cache, WAL, NORMAL sync, incremental auto-vacuum).
pub fn configure_sqlite_pragmas(conn: &Connection) -> StorageResult<()> {
    let cache_kib = tarkik_core::AdaptiveConfig::from_tier(tarkik_core::ResourceTier::global())
        .sqlite_cache_kib;
    let cache_kib = if cache_kib == 0 { 16384 } else { cache_kib };
    let pragmas = format!(
        "
        PRAGMA auto_vacuum = INCREMENTAL;
        PRAGMA page_size = 8192;
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;
        PRAGMA temp_store = MEMORY;
        PRAGMA cache_size = -{cache_kib};
        PRAGMA wal_autocheckpoint = 1000;
        PRAGMA journal_size_limit = 16777216;
        "
    );
    conn.execute_batch(&pragmas)?;
    Ok(())
}

/// Configures pooled `SQLITE_OPEN_READ_ONLY` reader connection pragmas (4 MiB cache, query_only, FK on).
pub fn configure_sqlite_reader_pragmas(conn: &Connection) -> StorageResult<()> {
    conn.execute_batch(
        r#"
        PRAGMA query_only = ON;
        PRAGMA foreign_keys = ON;
        PRAGMA cache_size = -4096;
        PRAGMA busy_timeout = 5000;
        "#,
    )?;
    Ok(())
}

/// Applies schema migration initializing all required tables, indices, and FTS5 triggers.
pub fn initialize_schema(conn: &Connection) -> StorageResult<()> {
    configure_sqlite_pragmas(conn)?;
    conn.execute_batch(INIT_SCHEMA_SQL)?;
    migrate_edges_provenance(conn)?;
    conn.execute_batch(CREATE_FTS_TRIGGERS_SQL)?;
    Ok(())
}

/// Safely adds `provenance` column to pre-v2.3 `edges` tables if missing.
fn migrate_edges_provenance(conn: &Connection) -> StorageResult<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(edges)")?;
    let mut rows = stmt.query([])?;
    let mut has_provenance = false;
    while let Some(row) = rows.next()? {
        let col_name: String = row.get(1)?;
        if col_name == "provenance" {
            has_provenance = true;
            break;
        }
    }
    if !has_provenance {
        conn.execute(
            "ALTER TABLE edges ADD COLUMN provenance INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    Ok(())
}
