//! Two-stage dirty filtering (`stat` fast-path + 2s racy-git guard) and relocatable
//! 2-generation immutable blob pack ring (`blobs.<u64>.pack` + `blobs.<u64>.idx`).
//!
//! Implements Wave 2.2 (`v0.3`):
//! - Unix: `(dev, ino, mtime_ns, byte_len)`; Windows: `(mtime_ns, byte_len)` (never `ctime_ns`)
//! - 2-second racy-git window forces BLAKE3 hashing on same-second edits
//! - Strictly relocatable `RelocatableFileSummary` keyed by `BLAKE3(file_bytes || schema_ver || grammar_ver)`
//! - Monotonic `u64` generations (`blobs.1.pack`, `blobs.2.pack`, ...) capped at `50 MiB` each (`100 MiB` total)
//! - Positional reads via `read_exact_at` (Unix) or per-reader `seek_read` exact-read loop (Windows)

use std::collections::HashMap;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tarkik_core::{FileId, SymbolId};

use crate::error::StorageResult;
use crate::slab::{CurrentManifest, SlabWriteLock};

/// Schema version for `RelocatableFileSummary` and `KindTag` CST extraction.
/// Bump whenever extracted summary fields or AST walker rules change.
pub const EXTRACTOR_SCHEMA_VERSION: u32 = 2;
/// Racy-git safety window (2 seconds in nanoseconds).
pub const RACY_GIT_WINDOW_NS: u64 = 2_000_000_000;

/// Returns current wall-clock time in nanoseconds since `UNIX_EPOCH` (`0` if pre-epoch).
#[inline]
pub fn current_unix_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}
/// Maximum bytes per `blobs.<u64>.pack` generation (`50 MiB`, 2 generations = `100 MiB` total).
pub const MAX_BLOB_PACK_BYTES: u64 = 50 * 1024 * 1024;
/// Fixed size in bytes of each `blobs.<u64>.idx` record: `32 (key) + 8 (offset) + 4 (len) + 4 (crc32)`.
pub const BLOB_IDX_RECORD_SIZE: usize = 48;

/// Cross-OS file `stat` fingerprint for Stage 1 dirty filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatFingerprint {
    /// Unix device ID (`0` on Windows).
    pub dev: u64,
    /// Unix inode (`0` on Windows).
    pub ino: u64,
    /// Modification timestamp in nanoseconds since Unix epoch.
    pub mtime_ns: u64,
    /// File length in bytes.
    pub byte_len: u64,
}

impl StatFingerprint {
    /// Captures a cross-OS `StatFingerprint` from filesystem `Metadata`.
    pub fn from_metadata(meta: &Metadata) -> Self {
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos().min(u64::MAX as u128) as u64)
            .unwrap_or(0);
        let byte_len = meta.len();

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                dev: meta.dev(),
                ino: meta.ino(),
                mtime_ns,
                byte_len,
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                dev: 0,
                ino: 0,
                mtime_ns,
                byte_len,
            }
        }
    }

    /// Returns `true` if `self` matches `prev`, is strictly before the 2-second racy-git
    /// cutoff relative to `prev_scan_start_time`, and is not in the future relative to `now_ns`.
    #[inline]
    pub fn is_clean_hit_at(&self, prev: &Self, prev_scan_start_time: u64, now_ns: u64) -> bool {
        // Pre-epoch / missing timestamps (mtime_ns == 0) or legacy zero scan_start degrade to racy.
        if self.mtime_ns == 0 || prev_scan_start_time == 0 {
            return false;
        }
        // Racy-git guard: force BLAKE3 hashing whenever file_mtime + 2s >= prev_scan_start_time
        // (catches edits made right after the prior scan even if the next scan runs minutes later)
        // or when clock skew places file_mtime ahead of now_ns.
        if self.mtime_ns.saturating_add(RACY_GIT_WINDOW_NS) >= prev_scan_start_time
            || self.mtime_ns > now_ns
        {
            return false;
        }
        #[cfg(unix)]
        {
            self.dev == prev.dev
                && self.ino == prev.ino
                && self.mtime_ns == prev.mtime_ns
                && self.byte_len == prev.byte_len
        }
        #[cfg(not(unix))]
        {
            self.mtime_ns == prev.mtime_ns && self.byte_len == prev.byte_len
        }
    }

    /// Returns `true` if `self` matches `prev` and is outside the 2-second racy-git window.
    #[inline]
    pub fn is_clean_hit(&self, prev: &Self, prev_scan_start_time: u64) -> bool {
        self.is_clean_hit_at(prev, prev_scan_start_time, u64::MAX)
    }
}

/// Normalizes all path separators to POSIX `/` for cross-OS `SymbolId` and blob cache consistency.
pub fn normalize_rel_path_posix(rel_path: &str) -> String {
    rel_path.replace('\\', "/")
}

/// Computes `BLAKE3(file_bytes || language_id || extractor_version || grammar_version)`
/// for relocatable, extractor-versioned blob caching.
pub fn compute_blob_cache_key(
    file_bytes: &[u8],
    language_id: u32,
    extractor_version: u32,
    grammar_version: u32,
) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(file_bytes);
    hasher.update(&language_id.to_le_bytes());
    hasher.update(&extractor_version.to_le_bytes());
    hasher.update(&grammar_version.to_le_bytes());
    *hasher.finalize().as_bytes()
}

/// Persistent Stage-1 `stat` fingerprint table stored at `.tarkik/stats.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StatCache {
    /// Start timestamp of the scan that populated these fingerprints.
    #[serde(default)]
    pub scan_start_unix_ns: u64,
    /// Map of POSIX-normalized relative path -> `StatFingerprint`.
    #[serde(default)]
    pub entries: HashMap<String, StatFingerprint>,
}

impl StatCache {
    /// Loads `.tarkik/stats.json` if present; returns empty default if absent/corrupt.
    pub fn load(tarkik_dir: &Path) -> Self {
        let path = tarkik_dir.join("stats.json");
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    /// Atomically persists `.tarkik/stats.json` under `.tarkik/write.lock`.
    pub fn save_locked(&self, tarkik_dir: &Path, _lock: &SlabWriteLock) -> StorageResult<()> {
        fs::create_dir_all(tarkik_dir)?;
        let tmp = tarkik_dir.join("stats.json.tmp");
        let dst = tarkik_dir.join("stats.json");
        {
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp)?;
            let bytes = serde_json::to_vec(self)?;
            file.write_all(&bytes)?;
            file.flush()?;
            file.sync_all()?;
        }
        #[cfg(windows)]
        {
            for attempt in 0..5u64 {
                match fs::rename(&tmp, &dst) {
                    Ok(()) => return Ok(()),
                    Err(e) if attempt < 4 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                        std::thread::sleep(std::time::Duration::from_millis(2 * (attempt + 1)));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            Ok(())
        }
        #[cfg(not(windows))]
        {
            fs::rename(&tmp, &dst)?;
            Ok(())
        }
    }
}

/// Relocatable symbol record stored inside `blobs.<u64>.pack` (no global `FileId` or module prefix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelocatableSymbol {
    /// Index into `RelocatableFileSummary::local_strings` for the relative symbol name.
    pub name_idx: u32,
    /// Encoded `SymbolKind` (`u8`).
    pub kind: u8,
    /// Encoded `Visibility` (`u8`).
    pub visibility: u8,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based end line.
    pub end_line: u32,
}

/// Strictly relocatable file-local summary cached in `blobs.<u64>.pack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelocatableFileSummary {
    /// Local string table deduplicated for this file.
    pub local_strings: Vec<String>,
    /// File-local symbols (`0..local_sym_count`).
    pub symbols: Vec<RelocatableSymbol>,
    /// Intra-file edges `(local_src_idx, local_dst_idx, packed_meta_u32)`.
    pub local_edges: Vec<(u32, u32, u32)>,
}

/// Materialized symbol produced when a relocatable blob hits on a new `rel_path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedSymbol {
    /// Scan-local `FileId`.
    pub file_id: FileId,
    /// Scan-local `SymbolId`.
    pub symbol_id: SymbolId,
    /// Relative symbol name.
    pub name: String,
    /// Qualified symbol name prefixed with the current `rel_path` module path.
    pub qualified_name: String,
    /// Encoded `SymbolKind` (`u8`).
    pub kind: u8,
    /// Encoded `Visibility` (`u8`).
    pub visibility: u8,
    /// 1-based start line.
    pub start_line: u32,
    /// 1-based end line.
    pub end_line: u32,
}

impl RelocatableFileSummary {
    /// Attaches the current `rel_path` module prefix and assigns scan-local `FileId` / `SymbolId`s.
    pub fn materialize_for_path(
        &self,
        rel_path: &str,
        file_id: FileId,
        next_sym_id: &mut u64,
    ) -> (Vec<MaterializedSymbol>, Vec<(SymbolId, SymbolId, u32)>) {
        let posix_path = normalize_rel_path_posix(rel_path);
        let module_prefix = posix_path
            .rsplit_once('.')
            .map(|(stem, _)| stem)
            .unwrap_or(&posix_path)
            .replace('/', ".");

        let mut syms = Vec::with_capacity(self.symbols.len());
        let mut local_to_global = Vec::with_capacity(self.symbols.len());
        for sym in &self.symbols {
            let sid = SymbolId::new(*next_sym_id);
            *next_sym_id += 1;
            local_to_global.push(sid);
            let name = self
                .local_strings
                .get(sym.name_idx as usize)
                .cloned()
                .unwrap_or_default();
            let qualified_name = if module_prefix.is_empty() {
                name.clone()
            } else {
                format!("{module_prefix}.{name}")
            };
            syms.push(MaterializedSymbol {
                file_id,
                symbol_id: sid,
                name,
                qualified_name,
                kind: sym.kind,
                visibility: sym.visibility,
                start_line: sym.start_line,
                end_line: sym.end_line,
            });
        }

        let mut edges = Vec::with_capacity(self.local_edges.len());
        for &(src_local, dst_local, meta) in &self.local_edges {
            if let (Some(&s), Some(&d)) = (
                local_to_global.get(src_local as usize),
                local_to_global.get(dst_local as usize),
            ) {
                edges.push((s, d, meta));
            }
        }
        (syms, edges)
    }
}

#[derive(Debug, Clone, Copy)]
struct BlobIdxEntry {
    gen: u64,
    offset: u64,
    len: u32,
    checksum: [u8; 4],
}

/// Lock-free positional reader for active `blobs.<u64>.pack` + `blobs.<u64>.idx` generations.
///
/// Opens dedicated per-reader `File` handles (never sharing one `File` across Windows threads).
pub struct BlobPackReader {
    index: HashMap<[u8; 32], BlobIdxEntry>,
    pack_files: HashMap<u64, File>,
}

impl BlobPackReader {
    /// Loads the active 1–2 generations from `CURRENT.blob_gens` into RAM (`~144 KiB` for 3k files).
    pub fn open_from_current(tarkik_dir: &Path) -> StorageResult<Self> {
        let gens = CurrentManifest::load(tarkik_dir)?
            .map(|m| m.blob_gens)
            .unwrap_or_default();
        Self::open_generations(tarkik_dir, &gens)
    }

    /// Loads explicit `blob_gens` generations into a per-reader `BlobPackReader`.
    pub fn open_generations(tarkik_dir: &Path, gens: &[u64]) -> StorageResult<Self> {
        let mut index = HashMap::default();
        let mut pack_files = HashMap::default();

        for &gen in gens {
            let idx_path = tarkik_dir.join(format!("blobs.{gen}.idx"));
            let pack_path = tarkik_dir.join(format!("blobs.{gen}.pack"));
            if !idx_path.exists() || !pack_path.exists() {
                continue;
            }
            let pack_file = File::open(&pack_path)?;
            pack_files.insert(gen, pack_file);

            let idx_bytes = fs::read(&idx_path)?;
            // Torn-tail recovery: ignore any partial trailing <48-byte record
            let usable = (idx_bytes.len() / BLOB_IDX_RECORD_SIZE) * BLOB_IDX_RECORD_SIZE;
            for chunk in idx_bytes[..usable].as_chunks::<BLOB_IDX_RECORD_SIZE>().0 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&chunk[..32]);
                let offset = u64::from_le_bytes(chunk[32..40].try_into().unwrap());
                let len = u32::from_le_bytes(chunk[40..44].try_into().unwrap());
                let checksum: [u8; 4] = chunk[44..48].try_into().unwrap();
                index.insert(
                    key,
                    BlobIdxEntry {
                        gen,
                        offset,
                        len,
                        checksum,
                    },
                );
            }
        }
        Ok(Self { index, pack_files })
    }

    /// Looks up and decodes a cached `RelocatableFileSummary` via positional I/O.
    pub fn get(&self, key: &[u8; 32]) -> StorageResult<Option<RelocatableFileSummary>> {
        let Some(&entry) = self.index.get(key) else {
            return Ok(None);
        };
        let Some(file) = self.pack_files.get(&entry.gen) else {
            return Ok(None);
        };
        let mut buf = vec![0u8; entry.len as usize];
        read_exact_at_cross_os(file, entry.offset, &mut buf)?;
        let digest = blake3::hash(&buf);
        if digest.as_bytes()[..4] != entry.checksum {
            return Ok(None);
        }
        match serde_json::from_slice::<RelocatableFileSummary>(&buf) {
            Ok(summary) => Ok(Some(summary)),
            Err(_) => Ok(None),
        }
    }
}

#[cfg(unix)]
fn read_exact_at_cross_os(file: &File, offset: u64, buf: &mut [u8]) -> StorageResult<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buf, offset)?;
    Ok(())
}

#[cfg(windows)]
fn read_exact_at_cross_os(file: &File, mut offset: u64, mut buf: &mut [u8]) -> StorageResult<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, offset)?;
        if n == 0 {
            return Err(crate::error::StorageError::CorruptedData(
                "unexpected EOF during Windows seek_read".into(),
            ));
        }
        offset += n as u64;
        buf = &mut buf[n..];
    }
    Ok(())
}

/// Appends new relocatable summaries to the monotonic `blobs.<u64>.pack` + `.idx` ring
/// under `.tarkik/write.lock`, rotating at `max_pack_bytes` (`50 MiB` default).
pub fn append_relocatable_blobs(
    tarkik_dir: &Path,
    entries: &[([u8; 32], RelocatableFileSummary)],
    max_pack_bytes: u64,
    lock: &SlabWriteLock,
) -> StorageResult<Vec<u64>> {
    fs::create_dir_all(tarkik_dir)?;
    let mut manifest = CurrentManifest::load(tarkik_dir)?.unwrap_or_default();
    let mut gens = manifest.blob_gens.clone();
    let mut active_gen = gens.last().copied().unwrap_or(1);

    let active_pack_path = tarkik_dir.join(format!("blobs.{active_gen}.pack"));
    let active_len = active_pack_path.metadata().map(|m| m.len()).unwrap_or(0);
    if active_len >= max_pack_bytes && !entries.is_empty() {
        active_gen += 1;
    }
    if !gens.contains(&active_gen) {
        gens.push(active_gen);
    }

    if !entries.is_empty() {
        let pack_path = tarkik_dir.join(format!("blobs.{active_gen}.pack"));
        let idx_path = tarkik_dir.join(format!("blobs.{active_gen}.idx"));
        let mut pack_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&pack_path)?;
        let mut idx_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&idx_path)?;

        let mut offset = pack_path.metadata().map(|m| m.len()).unwrap_or(0);
        let mut pack_buf = Vec::new();
        let mut idx_buf = Vec::with_capacity(entries.len() * BLOB_IDX_RECORD_SIZE);

        for (key, summary) in entries {
            let payload = serde_json::to_vec(summary)?;
            let len = payload.len() as u32;
            let digest = blake3::hash(&payload);
            pack_buf.extend_from_slice(&payload);

            idx_buf.extend_from_slice(key);
            idx_buf.extend_from_slice(&offset.to_le_bytes());
            idx_buf.extend_from_slice(&len.to_le_bytes());
            idx_buf.extend_from_slice(&digest.as_bytes()[..4]);
            offset += payload.len() as u64;
        }

        pack_file.write_all(&pack_buf)?;
        pack_file.flush()?;
        pack_file.sync_all()?;
        idx_file.write_all(&idx_buf)?;
        idx_file.flush()?;
        idx_file.sync_all()?;
    }

    // Keep latest 2 generations (100 MiB cap), reaping both .pack and .idx for older ones
    while gens.len() > 2 {
        let old_gen = gens.remove(0);
        let _ = fs::remove_file(tarkik_dir.join(format!("blobs.{old_gen}.pack")));
        let _ = fs::remove_file(tarkik_dir.join(format!("blobs.{old_gen}.idx")));
    }

    manifest.blob_gens = gens.clone();
    manifest.publish_locked(tarkik_dir, lock)?;
    Ok(gens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_racy_mtime_same_byte_length_and_clean_hit() {
        let prev = StatFingerprint {
            dev: 1,
            ino: 2,
            mtime_ns: 10_000_000_000,
            byte_len: 128,
        };
        let edited_right_after_scan = StatFingerprint {
            dev: 1,
            ino: 2,
            mtime_ns: 10_500_000_000,
            byte_len: 128,
        };
        // Even minutes later (now = 200s), edit inside [prev_scan - 2s, ...] is racy vs prev_scan = 11s
        assert!(!edited_right_after_scan.is_clean_hit_at(&prev, 11_000_000_000, 200_000_000_000));
        assert!(!edited_right_after_scan.is_clean_hit(&prev, 11_000_000_000));

        // Pre-epoch / zero mtime and zero prev_scan_start_time always degrade safely to racy
        let pre_epoch = StatFingerprint {
            dev: 1,
            ino: 2,
            mtime_ns: 0,
            byte_len: 128,
        };
        assert!(!pre_epoch.is_clean_hit_at(&pre_epoch, 15_000_000_000, 20_000_000_000));
        assert!(!prev.is_clean_hit_at(&prev, 0, 20_000_000_000));

        // Outside 2-second racy window and <= now_ns -> clean hit
        assert!(prev.is_clean_hit_at(&prev, 15_000_000_000, 20_000_000_000));
        // Future mtime (> now_ns) -> racy
        assert!(!prev.is_clean_hit_at(&prev, 15_000_000_000, 9_000_000_000));
    }

    #[test]
    fn test_relocatable_blob_pack_hit_and_monotonic_rotation() {
        let tmp = TempDir::new().unwrap();
        let file_bytes = b"def helper(x):\n    return x + 1\n";
        let key = compute_blob_cache_key(file_bytes, 2, EXTRACTOR_SCHEMA_VERSION, 1);
        // Key must vary across language_id, extractor_version, and grammar_version bumps
        assert_ne!(
            key,
            compute_blob_cache_key(file_bytes, 1, EXTRACTOR_SCHEMA_VERSION, 1)
        );
        assert_ne!(
            key,
            compute_blob_cache_key(file_bytes, 2, EXTRACTOR_SCHEMA_VERSION + 1, 1)
        );
        assert_ne!(
            key,
            compute_blob_cache_key(file_bytes, 2, EXTRACTOR_SCHEMA_VERSION, 2)
        );
        let summary = RelocatableFileSummary {
            local_strings: vec!["helper".into()],
            symbols: vec![RelocatableSymbol {
                name_idx: 0,
                kind: 1,
                visibility: 0,
                start_line: 1,
                end_line: 2,
            }],
            local_edges: vec![],
        };

        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        let gens1 =
            append_relocatable_blobs(tmp.path(), &[(key, summary.clone())], 1024, &lock).unwrap();
        assert_eq!(gens1, vec![1]);

        // Trigger rotation with a tiny max_pack_bytes cap -> monotonic gen 2 -> gen 3
        let key2 = compute_blob_cache_key(b"def b(): pass", 2, EXTRACTOR_SCHEMA_VERSION, 1);
        let gens2 = append_relocatable_blobs(
            tmp.path(),
            &[(key2, summary.clone())],
            1, // force rotation
            &lock,
        )
        .unwrap();
        assert_eq!(gens2, vec![1, 2]);

        let key3 = compute_blob_cache_key(b"def c(): pass", 2, EXTRACTOR_SCHEMA_VERSION, 1);
        let gens3 = append_relocatable_blobs(tmp.path(), &[(key3, summary)], 1, &lock).unwrap();
        assert_eq!(gens3, vec![2, 3]);
        assert!(!tmp.path().join("blobs.1.pack").exists());
        assert!(!tmp.path().join("blobs.1.idx").exists());
        drop(lock);

        // Concurrent per-reader positional lookup + relocatable materialization on new rel_path
        let reader = BlobPackReader::open_from_current(tmp.path()).unwrap();
        let cached = reader.get(&key2).unwrap().unwrap();
        let mut next_sym = 500u64;
        let (mats, _) =
            cached.materialize_for_path(r"pkg\sub\new_mod.py", FileId::new(9), &mut next_sym);
        assert_eq!(mats.len(), 1);
        assert_eq!(mats[0].qualified_name, "pkg.sub.new_mod.helper");
        assert_eq!(mats[0].file_id, FileId::new(9));
        assert_eq!(mats[0].symbol_id, SymbolId::new(500));
    }
}
