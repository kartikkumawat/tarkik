//! Durable graph checkpoint snapshots (Zstandard) and 64-byte aligned zero-copy mmap read-cache (`snap_<rev>.rkyv`).

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use tarkik_graph::{SoaCsrGraph, TarkikGraph};

use crate::compression::{compress, decompress, CHECKPOINT_COMPRESSION_LEVEL};
use crate::error::{StorageError, StorageResult};

/// Magic bytes for the 64-byte aligned derived snapshot cache (`"TKS1"`).
pub const DERIVED_SNAPSHOT_MAGIC: [u8; 4] = *b"TKS1";
/// Current derived snapshot binary format version.
pub const DERIVED_SNAPSHOT_VERSION: u16 = 2;
/// Compile-time schema hash for Phase 2 derived snapshot layout.
pub const DERIVED_SCHEMA_HASH: u64 = 0x544B_5331_5048_3032;

/// 64-byte aligned derived snapshot cache header.
///
/// Layout:
/// `[Magic("TKS1", 4B) | Version(u16) | Flags(u16) | SchemaHash(u64) | RevisionId(u64) | Blake3Checksum(32B) | Reserved(u64)]`
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DerivedSnapshotHeader {
    /// Magic signature `"TKS1"`.
    pub magic: [u8; 4],
    /// Format version (`DERIVED_SNAPSHOT_VERSION`).
    pub version: u16,
    /// Optional feature/compression flags.
    pub flags: u16,
    /// Schema hash for automatic invalidation on layout changes.
    pub schema_hash: u64,
    /// Monotonic or content-derived revision ID.
    pub revision_id: u64,
    /// BLAKE3 checksum of the payload bytes following this 64-byte header.
    pub blake3_checksum: [u8; 32],
    /// Reserved for future use (must be 0).
    pub reserved: u64,
}

const _: () = assert!(std::mem::size_of::<DerivedSnapshotHeader>() == 64);

impl DerivedSnapshotHeader {
    /// Creates a new validated header for the given revision, schema hash, and payload.
    pub fn new(revision_id: u64, schema_hash: u64, payload: &[u8]) -> Self {
        let checksum = *blake3::hash(payload).as_bytes();
        Self {
            magic: DERIVED_SNAPSHOT_MAGIC,
            version: DERIVED_SNAPSHOT_VERSION,
            flags: 0,
            schema_hash,
            revision_id,
            blake3_checksum: checksum,
            reserved: 0,
        }
    }

    /// Serializes the 64-byte header in explicit little-endian byte order.
    pub fn to_le_bytes(&self) -> [u8; 64] {
        let mut out = [0u8; 64];
        out[0..4].copy_from_slice(&self.magic);
        out[4..6].copy_from_slice(&self.version.to_le_bytes());
        out[6..8].copy_from_slice(&self.flags.to_le_bytes());
        out[8..16].copy_from_slice(&self.schema_hash.to_le_bytes());
        out[16..24].copy_from_slice(&self.revision_id.to_le_bytes());
        out[24..56].copy_from_slice(&self.blake3_checksum);
        out[56..64].copy_from_slice(&self.reserved.to_le_bytes());
        out
    }

    /// Parses a 64-byte header from a slice.
    pub fn from_le_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 64 {
            return None;
        }
        let mut magic = [0u8; 4];
        magic.copy_from_slice(&bytes[0..4]);
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        let schema_hash = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
        let revision_id = u64::from_le_bytes(bytes[16..24].try_into().ok()?);
        let mut blake3_checksum = [0u8; 32];
        blake3_checksum.copy_from_slice(&bytes[24..56]);
        let reserved = u64::from_le_bytes(bytes[56..64].try_into().ok()?);
        Some(Self {
            magic,
            version,
            flags,
            schema_hash,
            revision_id,
            blake3_checksum,
            reserved,
        })
    }
}

/// Zero-copy memory-mapped derived snapshot (`snap_<rev>.rkyv`).
///
/// Normal open validates header metadata, 16-byte payload alignment, and bounds without
/// hashing the full file body; explicit [`MappedSnapshot::verify_integrity`] performs full-body
/// BLAKE3 verification for repair/audit paths.
pub struct MappedSnapshot {
    mmap: memmap2::Mmap,
    header: DerivedSnapshotHeader,
}

impl MappedSnapshot {
    /// Returns the parsed 64-byte snapshot header.
    pub fn header(&self) -> &DerivedSnapshotHeader {
        &self.header
    }

    /// Returns the 16-byte aligned payload slice following the 64-byte header.
    pub fn payload(&self) -> &[u8] {
        &self.mmap[64..]
    }

    /// Reconstructs a `SoaCsrGraph` from the 16-byte aligned POD slab payload.
    pub fn to_soa_csr_graph(&self) -> StorageResult<SoaCsrGraph> {
        SoaCsrGraph::from_pod_slab(self.payload())
            .map_err(|e| StorageError::CorruptedData(format!("Invalid POD slab: {e}")))
    }

    /// Performs full-body BLAKE3 verification against the header checksum.
    pub fn verify_integrity(&self) -> bool {
        let actual = *blake3::hash(self.payload()).as_bytes();
        actual == self.header.blake3_checksum
    }
}

/// Manages disposable derived `snap_<rev>.rkyv` read-cache files with atomic writes,
/// zero-copy mmap loads, retention pruning, and cryptographic integrity validation.
pub struct DerivedSnapshotCache;

impl DerivedSnapshotCache {
    /// Returns the canonical filename `snap_<rev>.rkyv` inside `cache_dir`.
    pub fn snapshot_path(cache_dir: &Path, revision_id: u64) -> PathBuf {
        cache_dir.join(format!("snap_{revision_id}.rkyv"))
    }

    /// Atomically writes `snap_<rev>.rkyv` using temp-file + `sync_all` + `rename`.
    pub fn write_atomic(
        cache_dir: &Path,
        revision_id: u64,
        schema_hash: u64,
        payload: &[u8],
    ) -> StorageResult<PathBuf> {
        std::fs::create_dir_all(cache_dir)?;
        let target = Self::snapshot_path(cache_dir, revision_id);
        let tmp = cache_dir.join(format!(
            "snap_{revision_id}.rkyv.tmp.{}",
            std::process::id()
        ));

        let header = DerivedSnapshotHeader::new(revision_id, schema_hash, payload);
        {
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(&header.to_le_bytes())?;
            file.write_all(payload)?;
            file.sync_all()?;
        }
        std::fs::rename(&tmp, &target)?;
        Ok(target)
    }

    /// Exports an uncompressed 16-byte aligned `SoaCsrGraph` POD slab and writes it atomically
    /// behind a 64-byte aligned `DerivedSnapshotHeader` for zero-copy mmap loading.
    pub fn write_soa_slab_atomic(
        cache_dir: &Path,
        revision_id: u64,
        schema_hash: u64,
        graph: &SoaCsrGraph,
    ) -> StorageResult<PathBuf> {
        let slab = graph.export_pod_slab();
        Self::write_atomic(cache_dir, revision_id, schema_hash, slab.as_bytes())
    }

    /// Opens `snap_<rev>.rkyv` via zero-copy `mmap`, validating header fields, 16-byte payload
    /// alignment, and bounds WITHOUT hashing the full file body.
    pub fn open_mmap_fast(
        cache_dir: &Path,
        expected_revision_id: u64,
        expected_schema_hash: u64,
    ) -> StorageResult<Option<MappedSnapshot>> {
        let path = Self::snapshot_path(cache_dir, expected_revision_id);
        if !path.exists() {
            return Ok(None);
        }

        let file = std::fs::File::open(&path)?;
        #[allow(unsafe_code)]
        // SAFETY: `snap_<rev>.rkyv` files are immutable once atomically renamed into place
        // via `write_atomic` (temp + sync_all + rename). Header magic, version, schema_hash,
        // revision_id, alignment, and payload bounds are validated before any read.
        let mmap = unsafe { memmap2::Mmap::map(&file)? };

        let Some(header) = DerivedSnapshotHeader::from_le_bytes(&mmap) else {
            return Ok(None);
        };
        if header.magic != DERIVED_SNAPSHOT_MAGIC
            || header.version != DERIVED_SNAPSHOT_VERSION
            || header.schema_hash != expected_schema_hash
            || header.revision_id != expected_revision_id
            || header.reserved != 0
        {
            return Ok(None);
        }

        let payload = &mmap[64..];
        if !(payload.as_ptr() as usize).is_multiple_of(16) {
            return Ok(None);
        }

        Ok(Some(MappedSnapshot { mmap, header }))
    }

    /// Zero-copy mmap loads and reconstructs a `SoaCsrGraph` from `snap_<rev>.rkyv`.
    ///
    /// Returns `Ok(None)` if the file is missing or fails header/alignment/POD bounds validation.
    /// Does not hash the full file body on normal open; use [`Self::verify_integrity`] for
    /// explicit full-body BLAKE3 verification.
    pub fn load_soa_csr_mmap(
        cache_dir: &Path,
        expected_revision_id: u64,
        expected_schema_hash: u64,
    ) -> StorageResult<Option<SoaCsrGraph>> {
        let Some(mapped) =
            Self::open_mmap_fast(cache_dir, expected_revision_id, expected_schema_hash)?
        else {
            return Ok(None);
        };
        match mapped.to_soa_csr_graph() {
            Ok(graph) => Ok(Some(graph)),
            Err(_) => Ok(None),
        }
    }

    /// Performs explicit full-body BLAKE3 integrity verification on `snap_<rev>.rkyv`.
    pub fn verify_integrity(
        cache_dir: &Path,
        expected_revision_id: u64,
        expected_schema_hash: u64,
    ) -> StorageResult<bool> {
        let Some(mapped) =
            Self::open_mmap_fast(cache_dir, expected_revision_id, expected_schema_hash)?
        else {
            return Ok(false);
        };
        Ok(mapped.verify_integrity())
    }

    /// Loads and validates `snap_<rev>.rkyv` with full-body BLAKE3 checksum verification.
    ///
    /// Returns `Ok(None)` if the file is missing, has a mismatched `schema_hash` or
    /// `revision_id`, or fails BLAKE3 checksum verification—signaling the caller to fall back
    /// to rebuilding from canonical SQLite.
    pub fn load_validated(
        cache_dir: &Path,
        expected_revision_id: u64,
        expected_schema_hash: u64,
    ) -> StorageResult<Option<Vec<u8>>> {
        let Some(mapped) =
            Self::open_mmap_fast(cache_dir, expected_revision_id, expected_schema_hash)?
        else {
            return Ok(None);
        };
        if !mapped.verify_integrity() {
            return Ok(None);
        }
        Ok(Some(mapped.payload().to_vec()))
    }

    /// Best-effort retention pruning: keeps up to `max_revisions` (typically 3) newest
    /// `snap_<rev>.rkyv` files plus an optional `pinned_revision_id`.
    ///
    /// Logs and skips Windows `PermissionDenied` / sharing violations (e.g., active mmap).
    pub fn prune_old_revisions(
        cache_dir: &Path,
        max_revisions: usize,
        pinned_revision_id: Option<u64>,
    ) -> StorageResult<usize> {
        if !cache_dir.exists() {
            return Ok(0);
        }

        let mut snapshots: Vec<(u64, PathBuf)> = Vec::new();
        for entry in std::fs::read_dir(cache_dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if let Some(rev_str) = name
                .strip_prefix("snap_")
                .and_then(|s| s.strip_suffix(".rkyv"))
            {
                if let Ok(rev_id) = rev_str.parse::<u64>() {
                    snapshots.push((rev_id, path));
                }
            }
        }

        // Sort newest revision_id first
        snapshots.sort_by_key(|a| std::cmp::Reverse(a.0));

        let mut kept = 0usize;
        let mut removed = 0usize;
        for (rev_id, path) in snapshots {
            if pinned_revision_id == Some(rev_id) {
                continue;
            }
            if kept < max_revisions {
                kept += 1;
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                    ) =>
                {
                    eprintln!(
                        "tarkik-storage: skipping snapshot prune for {}: {err}",
                        path.display()
                    );
                }
                Err(err) => {
                    eprintln!(
                        "tarkik-storage: best-effort snapshot prune error for {}: {err}",
                        path.display()
                    );
                }
            }
        }

        Ok(removed)
    }

    /// Best-effort startup cleanup of stale `.tmp.<pid>` derived snapshot staging files.
    ///
    /// Logs and skips Windows `PermissionDenied` / sharing violations.
    pub fn cleanup_stale_temps(cache_dir: &Path) -> StorageResult<usize> {
        if !cache_dir.exists() {
            return Ok(0);
        }

        let mut removed = 0usize;
        for entry in std::fs::read_dir(cache_dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.contains(".tmp.") && name.starts_with("snap_") {
                match std::fs::remove_file(&path) {
                    Ok(()) => removed += 1,
                    Err(err)
                        if matches!(
                            err.kind(),
                            std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotFound
                        ) =>
                    {
                        eprintln!(
                            "tarkik-storage: skipping stale temp cleanup for {}: {err}",
                            path.display()
                        );
                    }
                    Err(err) => {
                        eprintln!(
                            "tarkik-storage: best-effort stale temp cleanup error for {}: {err}",
                            path.display()
                        );
                    }
                }
            }
        }

        Ok(removed)
    }
}

/// Metadata describing a persisted graph checkpoint snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMetadata {
    /// Revision identifier associated with this checkpoint.
    pub revision_id: String,
    /// Uncompressed size of the serialized graph in bytes.
    pub uncompressed_size: usize,
    /// Compressed size stored on disk in bytes.
    pub compressed_size: usize,
    /// Number of nodes captured in the snapshot.
    pub node_count: usize,
    /// Number of directed edges captured in the snapshot.
    pub edge_count: usize,
    /// Creation timestamp in seconds since epoch.
    pub created_at: u64,
}

impl SnapshotMetadata {
    /// Computes the space savings ratio achieved by Zstandard compression.
    pub fn compression_ratio(&self) -> f64 {
        if self.uncompressed_size == 0 {
            1.0
        } else {
            self.compressed_size as f64 / self.uncompressed_size as f64
        }
    }
}

/// Helper for packing and unpacking full graph snapshots.
pub struct SnapshotEngine;

impl SnapshotEngine {
    /// Serializes and densely compresses a complete `TarkikGraph` into a snapshot payload.
    pub fn create_snapshot(
        revision_id: impl Into<String>,
        graph: &TarkikGraph,
    ) -> StorageResult<(Vec<u8>, SnapshotMetadata)> {
        let revision = revision_id.into();
        let uncompressed = serde_json::to_vec(graph)?;
        let uncompressed_size = uncompressed.len();

        let compressed = compress(&uncompressed, CHECKPOINT_COMPRESSION_LEVEL)?;
        let compressed_size = compressed.len();

        let metadata = SnapshotMetadata {
            revision_id: revision,
            uncompressed_size,
            compressed_size,
            node_count: graph.node_count(),
            edge_count: graph.edge_count(),
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };

        Ok((compressed, metadata))
    }

    /// Decompresses and deserializes a `TarkikGraph` from a compressed snapshot payload.
    pub fn restore_snapshot(compressed: &[u8]) -> StorageResult<TarkikGraph> {
        let decompressed = decompress(compressed)?;
        let graph: TarkikGraph = serde_json::from_slice(&decompressed)?;
        Ok(graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, RelationshipKind, SymbolId};
    use tarkik_graph::PackedEdgeMeta;

    #[test]
    fn test_derived_snapshot_64b_header_and_fallback() {
        assert_eq!(std::mem::size_of::<DerivedSnapshotHeader>(), 64);

        let dir = tempfile::tempdir().unwrap();
        let payload = b"derived_cold_cache_payload_v1";
        let path = DerivedSnapshotCache::write_atomic(dir.path(), 42, DERIVED_SCHEMA_HASH, payload)
            .unwrap();
        assert!(path.exists());

        // Valid load succeeds
        let loaded =
            DerivedSnapshotCache::load_validated(dir.path(), 42, DERIVED_SCHEMA_HASH).unwrap();
        assert_eq!(loaded.as_deref(), Some(payload.as_slice()));

        // Schema hash mismatch triggers clean None fallback
        assert_eq!(
            DerivedSnapshotCache::load_validated(dir.path(), 42, 0xDEAD_BEEF).unwrap(),
            None
        );

        // Revision mismatch triggers clean None fallback
        assert_eq!(
            DerivedSnapshotCache::load_validated(dir.path(), 43, DERIVED_SCHEMA_HASH).unwrap(),
            None
        );

        // Bit-flip corruption triggers BLAKE3 mismatch -> clean None fallback
        let mut raw = std::fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0xFF;
        std::fs::write(&path, &raw).unwrap();
        assert_eq!(
            DerivedSnapshotCache::load_validated(dir.path(), 42, DERIVED_SCHEMA_HASH).unwrap(),
            None
        );
    }

    #[test]
    fn test_soa_pod_slab_mmap_fast_open_and_verify_integrity() {
        let dir = tempfile::tempdir().unwrap();
        let s1 = SymbolId::new(10);
        let s2 = SymbolId::new(20);
        let meta = PackedEdgeMeta::new(1, RelationshipKind::Calls, Confidence::Confirmed);
        let csr = SoaCsrGraph::from_base(&[s1, s2], &[(0, 1, meta)]);

        let path =
            DerivedSnapshotCache::write_soa_slab_atomic(dir.path(), 7, DERIVED_SCHEMA_HASH, &csr)
                .unwrap();
        assert!(path.exists());

        // Fast zero-copy mmap open + SoaCsrGraph reconstruction (no full-body hash on open)
        let restored = DerivedSnapshotCache::load_soa_csr_mmap(dir.path(), 7, DERIVED_SCHEMA_HASH)
            .unwrap()
            .expect("valid mmap slab");
        assert_eq!(restored.total_node_count(), 2);
        assert_eq!(restored.outgoing(0).len(), 1);
        assert!(
            DerivedSnapshotCache::verify_integrity(dir.path(), 7, DERIVED_SCHEMA_HASH).unwrap()
        );

        // Corrupt a payload byte inside the slab and verify explicit integrity check catches it
        let mut raw = std::fs::read(&path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        std::fs::write(&path, &raw).unwrap();
        assert!(
            !DerivedSnapshotCache::verify_integrity(dir.path(), 7, DERIVED_SCHEMA_HASH).unwrap()
        );
    }

    #[test]
    fn test_retention_pruning_and_stale_temp_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        for rev in 1..=5u64 {
            DerivedSnapshotCache::write_atomic(dir.path(), rev, DERIVED_SCHEMA_HASH, b"slab")
                .unwrap();
        }
        let stale_tmp = dir.path().join("snap_99.rkyv.tmp.12345");
        std::fs::write(&stale_tmp, b"partial").unwrap();

        let cleaned = DerivedSnapshotCache::cleanup_stale_temps(dir.path()).unwrap();
        assert_eq!(cleaned, 1);
        assert!(!stale_tmp.exists());

        // Keep max 3 latest (3, 4, 5) + pinned baseline (1) -> removes rev 2
        let pruned = DerivedSnapshotCache::prune_old_revisions(dir.path(), 3, Some(1)).unwrap();
        assert_eq!(pruned, 1);
        assert!(DerivedSnapshotCache::snapshot_path(dir.path(), 1).exists());
        assert!(!DerivedSnapshotCache::snapshot_path(dir.path(), 2).exists());
        assert!(DerivedSnapshotCache::snapshot_path(dir.path(), 3).exists());
        assert!(DerivedSnapshotCache::snapshot_path(dir.path(), 4).exists());
        assert!(DerivedSnapshotCache::snapshot_path(dir.path(), 5).exists());
    }

    #[test]
    fn test_derived_snapshot_old_version_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let s1 = SymbolId::new(1);
        let s2 = SymbolId::new(2);
        let meta = PackedEdgeMeta::new(1, RelationshipKind::Calls, Confidence::Confirmed);
        let csr = SoaCsrGraph::from_base(&[s1, s2], &[(0, 1, meta)]);

        let path =
            DerivedSnapshotCache::write_soa_slab_atomic(dir.path(), 9, DERIVED_SCHEMA_HASH, &csr)
                .unwrap();

        // Downgrade version field in the 64-byte header from 2 -> 1 (pre-v2.3 layout).
        let mut raw = std::fs::read(&path).unwrap();
        raw[4..6].copy_from_slice(&1u16.to_le_bytes());
        std::fs::write(&path, &raw).unwrap();

        assert!(
            DerivedSnapshotCache::open_mmap_fast(dir.path(), 9, DERIVED_SCHEMA_HASH)
                .unwrap()
                .is_none()
        );
        assert!(
            DerivedSnapshotCache::load_soa_csr_mmap(dir.path(), 9, DERIVED_SCHEMA_HASH)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            DerivedSnapshotCache::load_validated(dir.path(), 9, DERIVED_SCHEMA_HASH).unwrap(),
            None
        );
    }
}
