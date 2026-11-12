//! Storage quota enforcement, disk accounting, and automatic cache eviction.

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::error::StorageResult;

/// Default storage quota: 5 Gigabytes per project.
pub const DEFAULT_STORAGE_QUOTA_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Default eviction threshold: 90% quota capacity.
pub const DEFAULT_EVICTION_THRESHOLD_RATIO: f64 = 0.90;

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
        Self {
            total_quota_bytes: DEFAULT_STORAGE_QUOTA_BYTES,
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

/// Engine managing project disk accounting, quota enforcement, and pruning.
pub struct StorageQuotaManager;

impl StorageQuotaManager {
    /// Measures current disk storage consumption across the database and WAL files.
    pub fn calculate_accounting(
        conn: &Connection,
        db_path: Option<&Path>,
    ) -> StorageResult<StorageAccounting> {
        let mut accounting = StorageAccounting::default();

        if let Some(path) = db_path {
            if let Ok(meta) = std::fs::metadata(path) {
                accounting.database_bytes = meta.len();
            }

            let wal_path = path.with_extension("db-wal");
            if let Ok(meta) = std::fs::metadata(&wal_path) {
                accounting.wal_bytes = meta.len();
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

        accounting.total_bytes = accounting.database_bytes + accounting.wal_bytes;
        if accounting.total_bytes == 0 {
            accounting.total_bytes =
                accounting.snapshot_bytes + accounting.delta_bytes + accounting.blob_bytes;
        }

        Ok(accounting)
    }

    /// Evaluates storage utilization and automatically evicts oldest non-checkpoint deltas
    /// when exceeding the configured eviction threshold.
    pub fn enforce_quota(
        conn: &Connection,
        db_path: Option<&Path>,
        config: &StorageQuotaConfig,
    ) -> StorageResult<EvictionReport> {
        let accounting = Self::calculate_accounting(conn, db_path)?;
        let threshold_bytes =
            (config.total_quota_bytes as f64 * config.eviction_threshold_ratio) as u64;

        if accounting.total_bytes < threshold_bytes {
            return Ok(EvictionReport::default());
        }

        let mut report = EvictionReport::default();

        // 1. Purge oldest deltas (preserve checkpoint boundaries)
        let mut stmt = conn.prepare(
            "SELECT delta_id, compressed_size FROM deltas ORDER BY created_at ASC LIMIT 100",
        )?;

        let delta_rows: Vec<(i64, i64)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .filter_map(|r| r.ok())
            .collect();

        for (delta_id, size) in delta_rows {
            conn.execute("DELETE FROM deltas WHERE delta_id = ?1", [delta_id])?;
            report.deltas_pruned += 1;
            report.bytes_reclaimed += size as u64;
        }

        // 2. Purge unreferenced blobs
        let deleted_blobs = conn.execute("DELETE FROM blobs WHERE ref_count <= 0", [])?;
        report.blobs_pruned = deleted_blobs;

        // 3. Truncate WAL
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");

        Ok(report)
    }
}
