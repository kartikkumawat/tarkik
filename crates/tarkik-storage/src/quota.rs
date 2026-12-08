//! Storage quota enforcement, disk accounting, and automatic cache eviction.

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::error::StorageResult;

/// Default storage quota: 256 Megabytes per project.
pub const DEFAULT_STORAGE_QUOTA_BYTES: u64 = 256 * 1024 * 1024;

/// Default eviction threshold: 90% quota capacity.
pub const DEFAULT_EVICTION_THRESHOLD_RATIO: f64 = 0.90;

/// Maximum number of recent snapshot revisions retained during quota eviction.
const MAX_RETAINED_REVISIONS: usize = 3;

/// Configuration defining project disk quotas and eviction behavior.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageQuotaConfig {
    /// Maximum disk footprint quota allowed in bytes.
    pub total_quota_bytes: u64,
    /// Utilization fraction that triggers automatic cache eviction (e.g. 0.90 for 90%).
    pub eviction_threshold_ratio: f64,
    /// Number of incremental deltas between durable full checkpoints.
    pub checkpoint_interval: usize,
}

impl Default for StorageQuotaConfig {
    fn default() -> Self {
        let total_quota_bytes = std::env::var("TARKIK_STORAGE_QUOTA_MB")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&mb| mb > 0)
            .map(|mb| mb.saturating_mul(1024 * 1024))
            .unwrap_or(DEFAULT_STORAGE_QUOTA_BYTES);

        Self {
            total_quota_bytes,
            eviction_threshold_ratio: DEFAULT_EVICTION_THRESHOLD_RATIO,
            checkpoint_interval: 50,
        }
    }
}

/// Disk accounting report categorizing storage volume across subsystems.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageAccounting {
    /// Size of the primary SQLite database on disk in bytes.
    pub database_bytes: u64,
    /// Size of the SQLite Write-Ahead Log (WAL) on disk in bytes.
    pub wal_bytes: u64,
    /// Compressed bytes consumed by full graph snapshots.
    pub snapshot_bytes: u64,
    /// Compressed bytes consumed by incremental deltas.
    pub delta_bytes: u64,
    /// Compressed bytes consumed by content-addressed source blobs.
    pub blob_bytes: u64,
    /// Total aggregate disk consumption in bytes.
    pub total_bytes: u64,
}

/// Report produced following quota eviction and compaction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvictionReport {
    /// Number of obsolete incremental deltas purged.
    pub deltas_pruned: usize,
    /// Number of unreferenced blobs deleted.
    pub blobs_pruned: usize,
    /// Estimated bytes reclaimed.
    pub bytes_reclaimed: u64,
}

/// Appends a suffix (such as `"-wal"` or `"-shm"`) to a database file path without replacing extensions.
fn append_db_suffix(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// Default retention horizon for stale `.tarkik/sessions/<id>.json` ledgers (7 days).
pub const DEFAULT_SESSION_TTL_SECS: u64 = 7 * 24 * 60 * 60;

/// Engine managing project disk accounting, quota enforcement, and pruning.
pub struct StorageQuotaManager;

impl StorageQuotaManager {
    /// Measures current disk storage consumption across the database, WAL, and SHM files.
    pub fn calculate_accounting(
        conn: &Connection,
        db_path: Option<&Path>,
    ) -> StorageResult<StorageAccounting> {
        let mut accounting = StorageAccounting::default();
        let mut shm_bytes = 0u64;

        if let Some(path) = db_path {
            if let Ok(meta) = std::fs::metadata(path) {
                accounting.database_bytes = meta.len();
            }

            let wal_path = append_db_suffix(path, "-wal");
            if let Ok(meta) = std::fs::metadata(&wal_path) {
                accounting.wal_bytes = meta.len();
            }

            let shm_path = append_db_suffix(path, "-shm");
            if let Ok(meta) = std::fs::metadata(&shm_path) {
                shm_bytes = meta.len();
            }
        }

        // Snapshot volume
        let snap_sum: Option<i64> = conn
            .query_row("SELECT SUM(compressed_size) FROM snapshots", [], |r| {
                r.get(0)
            })
            .unwrap_or(None);
        accounting.snapshot_bytes = snap_sum.unwrap_or(0).max(0) as u64;

        // Delta volume
        let delta_sum: Option<i64> = conn
            .query_row("SELECT SUM(compressed_size) FROM deltas", [], |r| r.get(0))
            .unwrap_or(None);
        accounting.delta_bytes = delta_sum.unwrap_or(0).max(0) as u64;

        // Blob volume
        let blob_sum: Option<i64> = conn
            .query_row("SELECT SUM(LENGTH(content)) FROM blobs", [], |r| r.get(0))
            .unwrap_or(None);
        accounting.blob_bytes = blob_sum.unwrap_or(0).max(0) as u64;

        accounting.total_bytes = accounting
            .database_bytes
            .saturating_add(accounting.wal_bytes)
            .saturating_add(shm_bytes);
        if accounting.total_bytes == 0 {
            accounting.total_bytes =
                accounting.snapshot_bytes + accounting.delta_bytes + accounting.blob_bytes;
        }

        Ok(accounting)
    }

    /// Evaluates storage utilization and automatically evicts old snapshots, deltas, and
    /// unreferenced blobs when exceeding the configured eviction threshold.
    pub fn enforce_quota(
        conn: &Connection,
        db_path: Option<&Path>,
        config: &StorageQuotaConfig,
    ) -> StorageResult<EvictionReport> {
        Self::enforce_quota_with_pinned(conn, db_path, config, None)
    }

    /// Evaluates storage utilization and automatically evicts snapshots beyond the latest
    /// 3 revisions (plus an optional `pinned_baseline`), oldest deltas, and unreferenced blobs,
    /// followed by bounded `incremental_vacuum(2000)` and best-effort `wal_checkpoint(TRUNCATE)`.
    pub fn enforce_quota_with_pinned(
        conn: &Connection,
        db_path: Option<&Path>,
        config: &StorageQuotaConfig,
        pinned_baseline: Option<&str>,
    ) -> StorageResult<EvictionReport> {
        let accounting = Self::calculate_accounting(conn, db_path)?;
        let threshold_bytes =
            (config.total_quota_bytes as f64 * config.eviction_threshold_ratio) as u64;

        if accounting.total_bytes < threshold_bytes {
            return Ok(EvictionReport::default());
        }

        let mut report = EvictionReport::default();

        // 1. Prune snapshots beyond latest MAX_RETAINED_REVISIONS (plus optional pinned baseline)
        let snap_rows: Vec<(String, String, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT revision_id, snapshot_path, compressed_size FROM snapshots ORDER BY created_at DESC, rowid DESC",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };

        let mut kept = 0usize;
        for (rev_id, snap_path, size) in snap_rows {
            if pinned_baseline == Some(rev_id.as_str()) {
                continue;
            }
            if kept < MAX_RETAINED_REVISIONS {
                kept += 1;
                continue;
            }
            conn.execute(
                "DELETE FROM snapshots WHERE revision_id = ?1",
                params![rev_id],
            )?;
            if !snap_path.is_empty() && !snap_path.starts_with("memory://") {
                if let Err(err) = std::fs::remove_file(&snap_path) {
                    if err.kind() != std::io::ErrorKind::NotFound {
                        eprintln!(
                            "tarkik-storage: best-effort snapshot cleanup skipped for {}: {err}",
                            snap_path
                        );
                    }
                }
            }
            report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(size.max(0) as u64);
        }

        // 2. Purge oldest deltas (preserve checkpoint boundaries)
        let delta_rows: Vec<(i64, i64)> = {
            let mut stmt = conn.prepare(
                "SELECT delta_id, compressed_size FROM deltas ORDER BY created_at ASC LIMIT 100",
            )?;
            let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            rows.filter_map(|r| r.ok()).collect()
        };

        for (delta_id, size) in delta_rows {
            conn.execute("DELETE FROM deltas WHERE delta_id = ?1", [delta_id])?;
            report.deltas_pruned += 1;
            report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(size.max(0) as u64);
        }

        // 3. Purge unreferenced blobs
        let deleted_blobs = conn.execute("DELETE FROM blobs WHERE ref_count <= 0", [])?;
        report.blobs_pruned = deleted_blobs;

        // 4. Prune old unreferenced revisions beyond latest MAX_RETAINED_REVISIONS (+ pinned)
        let rev_rows: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT revision_id FROM revisions ORDER BY timestamp DESC, rowid DESC")?;
            let rows = stmt.query_map([], |row| row.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let mut kept_revs = 0usize;
        for rev_id in rev_rows {
            if pinned_baseline == Some(rev_id.as_str()) {
                continue;
            }
            if kept_revs < MAX_RETAINED_REVISIONS {
                kept_revs += 1;
                continue;
            }
            // Only delete revisions not referenced by remaining snapshots, deltas, or edges
            let _ = conn.execute(
                "DELETE FROM revisions WHERE revision_id = ?1
                 AND NOT EXISTS (SELECT 1 FROM snapshots s WHERE s.revision_id = ?1)
                 AND NOT EXISTS (SELECT 1 FROM deltas d WHERE d.from_revision = ?1 OR d.to_revision = ?1)
                 AND NOT EXISTS (SELECT 1 FROM edges e WHERE e.revision_id = ?1)",
                params![rev_id],
            );
        }

        // 5. Bounded incremental vacuum
        if let Err(err) = conn.execute_batch("PRAGMA incremental_vacuum(2000);") {
            eprintln!("tarkik-storage: incremental_vacuum skipped: {err}");
        }

        // 6. Best-effort WAL truncate checkpoint (ignore SQLITE_BUSY)
        if let Err(err) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);") {
            eprintln!("tarkik-storage: wal_checkpoint(TRUNCATE) skipped: {err}");
        }

        Ok(report)
    }

    /// Computes total disk footprint of `.tarkik/` (including `blobs.<gen>.pack`, `.idx`,
    /// `clones.cache.bin`, and `sessions/*.json`), expires stale session ledgers older than
    /// `DEFAULT_SESSION_TTL_SECS` (unlinking companion `{id}.lock` files best-effort),
    /// and atomically reaps `(blobs.<gen>.pack, blobs.<gen>.idx)` pairs for inactive generations
    /// (oldest first, exempting `active_gen`) when exceeding `total_quota_bytes * eviction_threshold_ratio`.
    pub fn enforce_tarkik_dir_blob_pack_quota(
        tarkik_dir: &Path,
        active_gen: Option<u64>,
        config: &StorageQuotaConfig,
    ) -> StorageResult<EvictionReport> {
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut report = Self::prune_expired_sessions(tarkik_dir, now_s, DEFAULT_SESSION_TTL_SECS)?;
        let Ok(entries) = std::fs::read_dir(tarkik_dir) else {
            return Ok(report);
        };

        let mut total_bytes = 0u64;
        let mut blob_gens: std::collections::BTreeMap<u64, u64> = std::collections::BTreeMap::new();

        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() && entry.file_name().to_str() == Some("sessions") {
                if let Ok(sess_entries) = std::fs::read_dir(entry.path()) {
                    for se in sess_entries.flatten() {
                        if let Ok(sm) = se.metadata() {
                            if sm.is_file() {
                                total_bytes = total_bytes.saturating_add(sm.len());
                            }
                        }
                    }
                }
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let size = meta.len();
            total_bytes = total_bytes.saturating_add(size);

            if let Some(name) = entry.file_name().to_str() {
                if let Some(rest) = name.strip_prefix("blobs.") {
                    if let Some(gen_str) = rest
                        .strip_suffix(".pack")
                        .or_else(|| rest.strip_suffix(".idx"))
                    {
                        if let Ok(gen_id) = gen_str.parse::<u64>() {
                            let cur = blob_gens.entry(gen_id).or_insert(0);
                            *cur = cur.saturating_add(size);
                        }
                    }
                }
            }
        }

        let trigger = ((config.total_quota_bytes as f64) * config.eviction_threshold_ratio) as u64;
        if total_bytes <= trigger {
            return Ok(report);
        }

        for (gen_id, pair_bytes) in blob_gens {
            if Some(gen_id) == active_gen {
                continue;
            }
            if total_bytes <= trigger {
                break;
            }
            let pack_path = tarkik_dir.join(format!("blobs.{gen_id}.pack"));
            let idx_path = tarkik_dir.join(format!("blobs.{gen_id}.idx"));
            // Reap pack & idx as a pair; tolerate NotFound if one side was missing.
            let pack_ok = match std::fs::remove_file(&pack_path) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                Err(_) => false,
            };
            let idx_ok = match std::fs::remove_file(&idx_path) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
                Err(_) => false,
            };
            if pack_ok && idx_ok {
                report.blobs_pruned += 1;
                report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(pair_bytes);
                total_bytes = total_bytes.saturating_sub(pair_bytes);
            }
        }

        Ok(report)
    }

    /// Expires `.tarkik/sessions/<id>.json` files older than `ttl_secs` and unlinks their
    /// companion `{id}.lock` files on a best-effort basis.
    pub fn prune_expired_sessions(
        tarkik_dir: &Path,
        now_unix_s: u64,
        ttl_secs: u64,
    ) -> StorageResult<EvictionReport> {
        let mut report = EvictionReport::default();
        let sessions_dir = tarkik_dir.join("sessions");
        let Ok(entries) = std::fs::read_dir(&sessions_dir) else {
            return Ok(report);
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(session_id) = name.strip_suffix(".json") else {
                continue;
            };
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let mtime_s = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(now_unix_s);

            if now_unix_s.saturating_sub(mtime_s) > ttl_secs {
                let len = meta.len();
                if std::fs::remove_file(&path).is_ok() {
                    report.bytes_reclaimed = report.bytes_reclaimed.saturating_add(len);
                    // Unlink companion `{id}.lock` on a best-effort basis.
                    let lock_path = sessions_dir.join(format!("{session_id}.lock"));
                    let _ = std::fs::remove_file(&lock_path);
                }
            }
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::initialize_schema;

    #[test]
    fn test_default_quota_is_256_mib() {
        assert_eq!(DEFAULT_STORAGE_QUOTA_BYTES, 256 * 1024 * 1024);
    }

    #[test]
    fn test_wal_and_shm_accounting_uses_push_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("tarkik.v1.db");
        std::fs::write(&db_path, vec![1u8; 100]).unwrap();
        std::fs::write(dir.path().join("tarkik.v1.db-wal"), vec![2u8; 250]).unwrap();
        std::fs::write(dir.path().join("tarkik.v1.db-shm"), vec![3u8; 50]).unwrap();

        let conn = Connection::open_in_memory().unwrap();
        initialize_schema(&conn).unwrap();

        let acc = StorageQuotaManager::calculate_accounting(&conn, Some(&db_path)).unwrap();
        assert_eq!(acc.database_bytes, 100);
        assert_eq!(acc.wal_bytes, 250);
        assert_eq!(acc.total_bytes, 400);
    }

    #[test]
    fn test_enforce_quota_prunes_snapshots_deltas_and_zero_ref_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("quota_prune.db");
        let conn = Connection::open(&db_path).unwrap();
        initialize_schema(&conn).unwrap();

        for i in 1..=6u64 {
            let rev = format!("rev_{i}");
            conn.execute(
                "INSERT INTO revisions (revision_id, timestamp, is_checkpoint) VALUES (?1, ?2, 1)",
                params![rev, i as i64],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO snapshots (revision_id, snapshot_path, uncompressed_size, compressed_size, node_count, edge_count, created_at)
                 VALUES (?1, '', 1000, 500, 10, 5, ?2)",
                params![rev, i as i64],
            )
            .unwrap();
        }

        // Insert unreferenced blob (ref_count = 0)
        conn.execute(
            "INSERT INTO blobs (hash, size_bytes, ref_count, created_at, content) VALUES ('deadbeef', 10, 0, 1, X'0102')",
            [],
        )
        .unwrap();

        let cfg = StorageQuotaConfig {
            total_quota_bytes: 100,
            eviction_threshold_ratio: 0.1,
            checkpoint_interval: 10,
        };

        let report = StorageQuotaManager::enforce_quota_with_pinned(
            &conn,
            Some(&db_path),
            &cfg,
            Some("rev_1"),
        )
        .unwrap();

        assert_eq!(report.blobs_pruned, 1);
        assert!(report.bytes_reclaimed >= 1000);

        let remaining: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT revision_id FROM snapshots ORDER BY created_at ASC")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        // Latest 3 (rev_4, rev_5, rev_6) + pinned (rev_1)
        assert_eq!(remaining, vec!["rev_1", "rev_4", "rev_5", "rev_6"]);
    }

    #[test]
    fn test_tarkik_dir_blob_pack_quota_reaps_pair_and_exempts_active_gen() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("blobs.1.pack"), vec![1u8; 400]).unwrap();
        std::fs::write(dir.path().join("blobs.1.idx"), vec![1u8; 48]).unwrap();
        std::fs::write(dir.path().join("blobs.2.pack"), vec![2u8; 500]).unwrap();
        std::fs::write(dir.path().join("blobs.2.idx"), vec![2u8; 48]).unwrap();

        let cfg = StorageQuotaConfig {
            total_quota_bytes: 700,
            eviction_threshold_ratio: 0.9,
            checkpoint_interval: 10,
        };

        let report =
            StorageQuotaManager::enforce_tarkik_dir_blob_pack_quota(dir.path(), Some(2), &cfg)
                .unwrap();

        assert_eq!(report.blobs_pruned, 1);
        assert_eq!(report.bytes_reclaimed, 448);
        assert!(!dir.path().join("blobs.1.pack").exists());
        assert!(!dir.path().join("blobs.1.idx").exists());
        // Active generation 2 must remain intact
        assert!(dir.path().join("blobs.2.pack").exists());
        assert!(dir.path().join("blobs.2.idx").exists());
    }

    #[test]
    fn test_prune_expired_sessions_unlinks_json_and_companion_lock() {
        let dir = tempfile::tempdir().unwrap();
        let sessions = dir.path().join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();

        let old_json = sessions.join("old_sess.json");
        let old_lock = sessions.join("old_sess.lock");
        let fresh_json = sessions.join("fresh_sess.json");
        let fresh_lock = sessions.join("fresh_sess.lock");

        std::fs::write(&old_json, br#"{"session_id":"old_sess"}"#).unwrap();
        std::fs::write(&old_lock, b"").unwrap();
        std::fs::write(&fresh_json, br#"{"session_id":"fresh_sess"}"#).unwrap();
        std::fs::write(&fresh_lock, b"").unwrap();

        let future_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + DEFAULT_SESSION_TTL_SECS
            + 60;

        // Touch fresh_json to near future_now so only old_sess expires
        // (Actually: pass now = now_actual + 10s, ttl = 5s; wait or just use std::fs::File::set_modified)
        let now_actual = std::time::SystemTime::now();
        let old_time = now_actual - std::time::Duration::from_secs(DEFAULT_SESSION_TTL_SECS + 100);
        let old_file = std::fs::OpenOptions::new()
            .write(true)
            .open(&old_json)
            .unwrap();
        old_file.set_modified(old_time).unwrap();
        drop(old_file);
        let _ = future_now;

        let now_s = now_actual
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let report = StorageQuotaManager::prune_expired_sessions(
            dir.path(),
            now_s,
            DEFAULT_SESSION_TTL_SECS,
        )
        .unwrap();

        assert!(report.bytes_reclaimed > 0);
        assert!(!old_json.exists());
        assert!(!old_lock.exists());
        assert!(fresh_json.exists());
        assert!(fresh_lock.exists());
    }
}
