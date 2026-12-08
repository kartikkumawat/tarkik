//! Zero-copy Base + Delta `graph.<rev>.slab` storage, `CURRENT` manifest, and `delta.<rev>.log`.
//!
//! Implements Wave 1 (`v0.3`) of the Tarkik storage architecture:
//! - Lock-free `Mmap` readers (`CURRENT -> graph.<rev>.slab -> delta.<rev>.log`)
//! - Advisory writer serialization via `std::fs::File::lock()` on `.tarkik/write.lock` (`.write(true)`)
//! - 2-pass O(V + E) counting-sort scatter into 64-byte aligned `Vec<AlignedBlock>`
//! - O(1) header-only validation on hot open (`header_blake3`), reserving full `payload_blake3`
//!   for write verification and explicit `verify_full_payload()` / `tarkik doctor --verify`
//! - Revision-scoped crash-safe `delta.<rev>.log` with per-frame BLAKE3 checksums and torn-tail recovery
//! - `SymbolId(u32)` preservation, `deleted_symbols` tombstones, and full-segment lazy GC

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use foldhash::HashMap;
use serde::{Deserialize, Serialize};
use tarkik_core::SymbolId;
use tarkik_graph::{NodeIdx, PackedEdgeMeta, SoaCsrGraph};

use crate::error::{StorageError, StorageResult};

/// Magic bytes for `graph.<rev>.slab` (`"TKG1"`).
pub const GRAPH_SLAB_MAGIC: [u8; 4] = *b"TKG1";
/// Current binary format version for `graph.<rev>.slab`.
pub const GRAPH_SLAB_VERSION: u16 = 1;
/// Page-aligned header size for `graph.<rev>.slab` (4096 bytes).
pub const GRAPH_SLAB_HEADER_SIZE: usize = 4096;
/// Magic bytes for `delta.<rev>.log` binary frames (`"TKD1"`).
pub const DELTA_FRAME_MAGIC: [u8; 4] = *b"TKD1";
/// Compaction threshold: dirty files percentage (5%).
pub const DELTA_COMPACT_PCT_THRESHOLD: usize = 5;
/// Compaction threshold: absolute dirty file count (200).
pub const DELTA_COMPACT_COUNT_THRESHOLD: usize = 200;

/// 64-byte aligned block backing `Vec<AlignedBlock>` for guaranteed 64-byte alignment in safe Rust.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct AlignedBlock(pub [u8; 64]);

/// Fixed-size 160-byte prefix of the 4096-byte page-aligned `graph.<rev>.slab` header.
///
/// `header_blake3` is computed strictly over the 128 bytes preceding it (`[0..128]`),
/// so the header checksum is never self-referential.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GraphSlabHeader {
    /// Magic signature `"TKG1"`.
    pub magic: [u8; 4],
    /// Format version (`GRAPH_SLAB_VERSION`).
    pub format_version: u16,
    /// Endianness tag (`0` = little-endian, `1` = big-endian).
    pub endianness: u8,
    /// Reserved alignment padding (must be 0).
    pub _pad0: u8,
    /// Number of nodes in the base CSR.
    pub node_count: u32,
    /// Number of directed edges in the base CSR.
    pub edge_count: u32,
    /// Expected total file length in bytes (rounded up to a 64-byte multiple).
    pub expected_total_bytes: u64,
    /// Byte offset of `node_to_symbol: [u64; node_count]` (64-byte aligned).
    pub node_to_symbol_off: u64,
    /// Byte offset of `out_offsets: [u32; node_count + 1]` (64-byte aligned).
    pub out_offsets_off: u64,
    /// Byte offset of `out_targets: [u32; edge_count]` (64-byte aligned).
    pub out_targets_off: u64,
    /// Byte offset of `out_meta: [PackedEdgeMeta; edge_count]` (64-byte aligned).
    pub out_meta_off: u64,
    /// Byte offset of `in_offsets: [u32; node_count + 1]` (64-byte aligned).
    pub in_offsets_off: u64,
    /// Byte offset of `in_sources: [u32; edge_count]` (64-byte aligned).
    pub in_sources_off: u64,
    /// Byte offset of `in_meta: [PackedEdgeMeta; edge_count]` (64-byte aligned).
    pub in_meta_off: u64,
    /// Reserved for future header fields (must be 0).
    pub _reserved: [u8; 16],
    /// BLAKE3 checksum of the payload bytes `[GRAPH_SLAB_HEADER_SIZE..expected_total_bytes]`.
    pub payload_blake3: [u8; 32],
    /// BLAKE3 checksum of header bytes `[0..128]` (including `payload_blake3`, excluding `header_blake3`).
    pub header_blake3: [u8; 32],
    /// Zero-padding to complete the 4096-byte page-aligned header.
    pub _page_pad: [u8; GRAPH_SLAB_HEADER_SIZE - 160],
}

const _: () = assert!(std::mem::size_of::<GraphSlabHeader>() == GRAPH_SLAB_HEADER_SIZE);
const _: () = assert!(std::mem::offset_of!(GraphSlabHeader, header_blake3) == 128);

/// RAII temporary-file guard declared *before* opening `File` so reverse-order drop on `?`
/// closes the OS handle before `fs::remove_file` runs (preventing Windows sharing errors).
pub struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    /// Creates a new guard that deletes `path` on drop unless [`TempFileGuard::dismiss`] is called.
    pub fn new(path: PathBuf) -> Self {
        Self(Some(path))
    }

    /// Cancels cleanup after `fs::rename` succeeds.
    pub fn dismiss(mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Advisory exclusive writer lock over `.tarkik/write.lock` using native `std::fs::File::lock()`.
///
/// Lock-free readers (`CURRENT -> Mmap -> delta.<rev>.log`) must never open `.tarkik/write.lock`.
pub struct SlabWriteLock {
    file: File,
}

impl SlabWriteLock {
    /// Acquires `.tarkik/write.lock` opened with `.write(true)` (required by Windows `LockFileEx`).
    pub fn acquire(tarkik_dir: &Path) -> StorageResult<Self> {
        fs::create_dir_all(tarkik_dir)?;
        let lock_path = tarkik_dir.join("write.lock");
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)?;
        file.lock()?;
        Ok(Self { file })
    }
}

impl Drop for SlabWriteLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

/// Extensible `CURRENT` manifest pointing lock-free readers to the active immutable segments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CurrentManifest {
    /// Active base revision identifier (hex/string).
    pub rev: String,
    /// BLAKE3 hex digest of `graph.<rev>.slab` header.
    pub graph_blake3: String,
    /// Optional BLAKE3 hex digest of `search.<rev>.fst` (Wave 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_blake3: Option<String>,
    /// Optional BLAKE3 hex digest of `strings.<rev>.slab` (Wave 2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strings_blake3: Option<String>,
    /// Active monotonic blob-pack generations `blobs.<gen>.pack` (Wave 2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blob_gens: Vec<u64>,
    /// Scan start timestamp (Unix nanoseconds) for racy-git checks; `0` degrades safely to racy.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub scan_start_unix_ns: u64,
}

impl CurrentManifest {
    /// Reads and parses `.tarkik/CURRENT` if present.
    pub fn load(tarkik_dir: &Path) -> StorageResult<Option<Self>> {
        let path = tarkik_dir.join("CURRENT");
        if !path.exists() {
            return Ok(None);
        }
        let raw = fs::read_to_string(&path)?;
        let manifest: Self = serde_json::from_str(&raw)?;
        Ok(Some(manifest))
    }

    /// Atomically publishes `.tarkik/CURRENT` via `write-temp -> sync_all -> drop(file) -> rename`
    /// with Windows retry backoff (`1-20ms`) and Unix parent-directory `fsync`.
    pub fn publish_locked(&self, tarkik_dir: &Path, _lock: &SlabWriteLock) -> StorageResult<()> {
        fs::create_dir_all(tarkik_dir)?;
        let tmp_path = tarkik_dir.join("CURRENT.tmp");
        let target_path = tarkik_dir.join("CURRENT");
        let guard = TempFileGuard::new(tmp_path.clone());

        let bytes = serde_json::to_vec_pretty(self)?;
        {
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&tmp_path)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }

        rename_with_windows_retry(&tmp_path, &target_path)?;
        guard.dismiss();
        sync_parent_dir_unix(tarkik_dir)?;
        Ok(())
    }
}

#[inline]
const fn align_up_64(n: usize) -> usize {
    (n + 63) & !63
}

fn rename_with_windows_retry(from: &Path, to: &Path) -> StorageResult<()> {
    let delays_ms = [1u64, 2, 5, 10, 20];
    for (idx, &delay) in delays_ms.iter().enumerate() {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err) => {
                let is_retryable = cfg!(windows)
                    && (err.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5 | 32 | 1224)));
                if is_retryable && idx + 1 < delays_ms.len() {
                    thread::sleep(Duration::from_millis(delay));
                    continue;
                }
                return Err(err.into());
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn sync_parent_dir_unix(dir: &Path) -> StorageResult<()> {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(not(unix))]
fn sync_parent_dir_unix(_dir: &Path) -> StorageResult<()> {
    Ok(())
}

/// Writes `graph.<rev>.slab` using a 2-pass O(V + E) counting-sort scatter into `Vec<AlignedBlock>`
/// and publishes `CURRENT` atomically under `.tarkik/write.lock`.
pub fn write_graph_slab_from_edges(
    tarkik_dir: &Path,
    rev: &str,
    symbols: &[SymbolId],
    edges: &[(NodeIdx, NodeIdx, PackedEdgeMeta)],
    lock: &SlabWriteLock,
) -> StorageResult<CurrentManifest> {
    const _: () = assert!(cfg!(target_endian = "little"));

    let n = symbols.len();
    // Pass 1: Degree count
    let mut out_deg = vec![0u32; n];
    let mut in_deg = vec![0u32; n];
    let mut valid_edges = 0usize;
    for &(src, dst, _) in edges {
        if (src as usize) < n && (dst as usize) < n {
            out_deg[src as usize] += 1;
            in_deg[dst as usize] += 1;
            valid_edges += 1;
        }
    }

    // Compute section offsets (all 64-byte aligned, even when n == 0 or valid_edges == 0)
    let mut cursor = GRAPH_SLAB_HEADER_SIZE;
    let node_to_symbol_off = cursor;
    cursor += align_up_64(n * std::mem::size_of::<u64>());
    let out_offsets_off = cursor;
    cursor += align_up_64((n + 1) * std::mem::size_of::<u32>());
    let out_targets_off = cursor;
    cursor += align_up_64(valid_edges * std::mem::size_of::<u32>());
    let out_meta_off = cursor;
    cursor += align_up_64(valid_edges * std::mem::size_of::<PackedEdgeMeta>());
    let in_offsets_off = cursor;
    cursor += align_up_64((n + 1) * std::mem::size_of::<u32>());
    let in_sources_off = cursor;
    cursor += align_up_64(valid_edges * std::mem::size_of::<u32>());
    let in_meta_off = cursor;
    cursor += align_up_64(valid_edges * std::mem::size_of::<PackedEdgeMeta>());

    let total_bytes = align_up_64(cursor);
    let block_count = total_bytes / 64;
    let mut blocks = vec![AlignedBlock([0u8; 64]); block_count];
    let buf: &mut [u8] = bytemuck::cast_slice_mut(&mut blocks);

    // Scatter node_to_symbol
    {
        let nts_bytes = &mut buf[node_to_symbol_off..node_to_symbol_off + n * 8];
        let nts: &mut [u64] = bytemuck::try_cast_slice_mut(nts_bytes)
            .map_err(|e| StorageError::CorruptedData(format!("slab alignment error: {e}")))?;
        for (i, &sym) in symbols.iter().enumerate() {
            nts[i] = sym.as_u64();
        }
    }

    // Prefix sums directly into aligned CSR offset slices
    let mut out_cursor = vec![0u32; n];
    let mut in_cursor = vec![0u32; n];
    {
        let oo: &mut [u32] =
            bytemuck::try_cast_slice_mut(&mut buf[out_offsets_off..out_offsets_off + (n + 1) * 4])
                .map_err(|e| StorageError::CorruptedData(format!("slab alignment error: {e}")))?;
        let mut acc = 0u32;
        oo[0] = 0;
        for i in 0..n {
            out_cursor[i] = acc;
            acc += out_deg[i];
            oo[i + 1] = acc;
        }
    }
    {
        let io: &mut [u32] =
            bytemuck::try_cast_slice_mut(&mut buf[in_offsets_off..in_offsets_off + (n + 1) * 4])
                .map_err(|e| StorageError::CorruptedData(format!("slab alignment error: {e}")))?;
        let mut acc = 0u32;
        io[0] = 0;
        for i in 0..n {
            in_cursor[i] = acc;
            acc += in_deg[i];
            io[i + 1] = acc;
        }
    }

    // Pass 2: Scatter forward & reverse edges directly into aligned slots
    if valid_edges > 0 {
        let mut ot = vec![0u32; valid_edges];
        let mut om = vec![
            PackedEdgeMeta::new(
                0,
                tarkik_core::RelationshipKind::Calls,
                tarkik_core::Confidence::Confirmed
            );
            valid_edges
        ];
        let mut is = vec![0u32; valid_edges];
        let mut im = vec![
            PackedEdgeMeta::new(
                0,
                tarkik_core::RelationshipKind::Calls,
                tarkik_core::Confidence::Confirmed
            );
            valid_edges
        ];

        for &(src, dst, meta) in edges {
            if (src as usize) < n && (dst as usize) < n {
                let op = out_cursor[src as usize] as usize;
                out_cursor[src as usize] += 1;
                ot[op] = dst;
                om[op] = meta;

                let ip = in_cursor[dst as usize] as usize;
                in_cursor[dst as usize] += 1;
                is[ip] = src;
                im[ip] = meta;
            }
        }

        buf[out_targets_off..out_targets_off + valid_edges * 4]
            .copy_from_slice(bytemuck::cast_slice(&ot));
        buf[out_meta_off..out_meta_off + valid_edges * 4]
            .copy_from_slice(bytemuck::cast_slice(&om));
        buf[in_sources_off..in_sources_off + valid_edges * 4]
            .copy_from_slice(bytemuck::cast_slice(&is));
        buf[in_meta_off..in_meta_off + valid_edges * 4].copy_from_slice(bytemuck::cast_slice(&im));
    }

    // Write payload checksum first, then header checksum over [0..128]
    let payload_blake3 = *blake3::hash(&buf[GRAPH_SLAB_HEADER_SIZE..total_bytes]).as_bytes();
    {
        let hdr_slice: &mut [GraphSlabHeader] =
            bytemuck::try_cast_slice_mut(&mut buf[..GRAPH_SLAB_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header alignment error: {e}")))?;
        let hdr = &mut hdr_slice[0];
        hdr.magic = GRAPH_SLAB_MAGIC;
        hdr.format_version = GRAPH_SLAB_VERSION;
        hdr.endianness = 0;
        hdr._pad0 = 0;
        hdr.node_count = n as u32;
        hdr.edge_count = valid_edges as u32;
        hdr.expected_total_bytes = total_bytes as u64;
        hdr.node_to_symbol_off = node_to_symbol_off as u64;
        hdr.out_offsets_off = out_offsets_off as u64;
        hdr.out_targets_off = out_targets_off as u64;
        hdr.out_meta_off = out_meta_off as u64;
        hdr.in_offsets_off = in_offsets_off as u64;
        hdr.in_sources_off = in_sources_off as u64;
        hdr.in_meta_off = in_meta_off as u64;
        hdr._reserved = [0u8; 16];
        hdr.payload_blake3 = payload_blake3;
    }
    let header_blake3 = *blake3::hash(&buf[..128]).as_bytes();
    {
        let hdr_slice: &mut [GraphSlabHeader] =
            bytemuck::try_cast_slice_mut(&mut buf[..GRAPH_SLAB_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header alignment error: {e}")))?;
        hdr_slice[0].header_blake3 = header_blake3;
    }

    fs::create_dir_all(tarkik_dir)?;
    let slab_name = format!("graph.{rev}.slab");
    let tmp_path = tarkik_dir.join(format!("{slab_name}.tmp"));
    let target_path = tarkik_dir.join(&slab_name);

    // Declare DropGuard before File::create so reverse-order drop closes handle before remove_file
    let guard = TempFileGuard::new(tmp_path.clone());
    {
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)?;
        file.write_all(bytemuck::cast_slice(&blocks))?;
        file.sync_all()?;
    }
    rename_with_windows_retry(&tmp_path, &target_path)?;
    guard.dismiss();

    let prev_manifest = CurrentManifest::load(tarkik_dir)?.unwrap_or_default();
    let manifest = CurrentManifest {
        rev: rev.to_string(),
        graph_blake3: blake3::Hash::from(header_blake3).to_hex().to_string(),
        search_blake3: None,
        strings_blake3: None,
        blob_gens: prev_manifest.blob_gens,
        scan_start_unix_ns: crate::blob_pack::current_unix_ns(),
    };
    manifest.publish_locked(tarkik_dir, lock)?;
    lazy_gc_old_revisions(tarkik_dir, rev, lock);
    Ok(manifest)
}

/// Writes an existing `SoaCsrGraph` directly to `graph.<rev>.slab` and publishes `CURRENT`.
pub fn write_graph_slab(
    tarkik_dir: &Path,
    rev: &str,
    graph: &SoaCsrGraph,
    lock: &SlabWriteLock,
) -> StorageResult<CurrentManifest> {
    let (syms, out_offsets, out_targets, out_meta, _in_offsets, _in_sources, _in_meta) =
        graph.raw_base_slices();
    let mut flat_edges = Vec::with_capacity(out_targets.len());
    for u in 0..syms.len() {
        let start = out_offsets[u] as usize;
        let end = out_offsets[u + 1] as usize;
        for i in start..end {
            flat_edges.push((u as NodeIdx, out_targets[i], out_meta[i]));
        }
    }
    write_graph_slab_from_edges(tarkik_dir, rev, syms, &flat_edges, lock)
}

/// Lock-free O(1) `Mmap` reader for `graph.<rev>.slab` + `delta.<rev>.log`.
pub struct GraphSlabReader {
    mmap: memmap2::Mmap,
    header: GraphSlabHeader,
    rev: String,
}

impl GraphSlabReader {
    /// Opens the active `graph.<rev>.slab` referenced by `.tarkik/CURRENT` in O(1) time.
    ///
    /// Validates `file_len == expected_total_bytes`, `magic`, `format_version`, `endianness`,
    /// and `header_blake3` without page-faulting the payload into RAM.
    pub fn open_current(tarkik_dir: &Path) -> StorageResult<Option<Self>> {
        let Some(manifest) = CurrentManifest::load(tarkik_dir)? else {
            return Ok(None);
        };
        let slab_path = tarkik_dir.join(format!("graph.{}.slab", manifest.rev));
        if !slab_path.exists() {
            return Ok(None);
        }
        let reader = Self::open_file(&slab_path, &manifest.rev)?;
        if blake3::Hash::from(reader.header.header_blake3)
            .to_hex()
            .as_str()
            != manifest.graph_blake3
        {
            return Err(StorageError::CorruptedData(
                "CURRENT graph_blake3 mismatch against slab header".into(),
            ));
        }
        Ok(Some(reader))
    }

    /// Opens a specific `graph.<rev>.slab` file via read-only `Mmap` at offset `0`.
    pub fn open_file(path: &Path, rev: &str) -> StorageResult<Self> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < GRAPH_SLAB_HEADER_SIZE as u64 {
            return Err(StorageError::CorruptedData(
                "graph slab shorter than header".into(),
            ));
        }

        #[allow(unsafe_code)]
        // SAFETY: File is read-only and immutable (`graph.<rev>.slab` is never mutated in place).
        let mmap = unsafe { memmap2::Mmap::map(&file)? };

        let hdr_slice: &[GraphSlabHeader] =
            bytemuck::try_cast_slice(&mmap[..GRAPH_SLAB_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header cast error: {e}")))?;
        let header = hdr_slice[0];

        if header.magic != GRAPH_SLAB_MAGIC {
            return Err(StorageError::CorruptedData(
                "invalid graph slab magic".into(),
            ));
        }
        if header.format_version != GRAPH_SLAB_VERSION {
            return Err(StorageError::CorruptedData(format!(
                "unsupported graph slab version {}",
                header.format_version
            )));
        }
        if header.endianness != 0 || !cfg!(target_endian = "little") {
            return Err(StorageError::CorruptedData("endianness mismatch".into()));
        }
        if file_len != header.expected_total_bytes {
            return Err(StorageError::CorruptedData(format!(
                "slab size mismatch: expected {}, got {file_len}",
                header.expected_total_bytes
            )));
        }
        let computed_hdr = *blake3::hash(&mmap[..128]).as_bytes();
        if computed_hdr != header.header_blake3 {
            return Err(StorageError::CorruptedData(
                "slab header_blake3 mismatch".into(),
            ));
        }

        Ok(Self {
            mmap,
            header,
            rev: rev.to_string(),
        })
    }

    /// Performs full-payload BLAKE3 verification (for `tarkik doctor --verify`).
    pub fn verify_full_payload(&self) -> StorageResult<()> {
        let computed = *blake3::hash(&self.mmap[GRAPH_SLAB_HEADER_SIZE..]).as_bytes();
        if computed != self.header.payload_blake3 {
            return Err(StorageError::CorruptedData(
                "slab payload_blake3 verification failed".into(),
            ));
        }
        Ok(())
    }

    /// Returns the revision string of this mapped slab.
    pub fn rev(&self) -> &str {
        &self.rev
    }

    /// Reconstructs a `SoaCsrGraph` from the zero-copy `Mmap` slices and overlays `delta.<rev>.log`.
    pub fn load_graph_with_delta(&self, tarkik_dir: &Path) -> StorageResult<SoaCsrGraph> {
        let n = self.header.node_count as usize;
        let e = self.header.edge_count as usize;

        let nts_u64: &[u64] = self.cast_section(self.header.node_to_symbol_off as usize, n * 8)?;
        let mut syms = Vec::with_capacity(n);
        for &raw in nts_u64 {
            syms.push(SymbolId::new(raw));
        }

        let out_offsets: &[u32] =
            self.cast_section(self.header.out_offsets_off as usize, (n + 1) * 4)?;
        let out_targets: &[u32] = self.cast_section(self.header.out_targets_off as usize, e * 4)?;
        let out_meta: &[PackedEdgeMeta] =
            self.cast_section(self.header.out_meta_off as usize, e * 4)?;
        let in_offsets: &[u32] =
            self.cast_section(self.header.in_offsets_off as usize, (n + 1) * 4)?;
        let in_sources: &[u32] = self.cast_section(self.header.in_sources_off as usize, e * 4)?;
        let in_meta: &[PackedEdgeMeta] =
            self.cast_section(self.header.in_meta_off as usize, e * 4)?;

        let mut graph = SoaCsrGraph::from_base_slices(
            &syms,
            out_offsets,
            out_targets,
            out_meta,
            in_offsets,
            in_sources,
            in_meta,
        );

        let delta_path = tarkik_dir.join(format!("delta.{}.log", self.rev));
        if delta_path.exists() {
            apply_delta_log(&delta_path, &mut graph)?;
        }
        Ok(graph)
    }

    fn cast_section<T: Pod>(&self, offset: usize, byte_len: usize) -> StorageResult<&[T]> {
        let end = offset
            .checked_add(byte_len)
            .ok_or_else(|| StorageError::CorruptedData("section offset overflow".into()))?;
        if end > self.mmap.len() {
            return Err(StorageError::CorruptedData(
                "section out of slab bounds".into(),
            ));
        }
        bytemuck::try_cast_slice(&self.mmap[offset..end])
            .map_err(|e| StorageError::CorruptedData(format!("section cast error: {e}")))
    }
}

/// Binary delta frame appended to `delta.<rev>.log` for incremental edits between compactions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SlabDeltaFrame {
    /// Dirty file paths (POSIX `/`-normalized).
    pub dirty_files: Vec<String>,
    /// Symbols tombstoned as deleted in this edit.
    pub deleted_symbol_ids: Vec<u64>,
    /// Updated outgoing edge sets `(src_sym_u64, [(dst_sym_u64, packed_meta_u32)])`.
    pub updated_outgoing: Vec<(u64, Vec<(u64, u32)>)>,
}

/// Appends a length-prefixed, BLAKE3-checksummed binary delta frame to `delta.<rev>.log`
/// under `.tarkik/write.lock`.
pub fn append_delta_frame(
    tarkik_dir: &Path,
    rev: &str,
    frame: &SlabDeltaFrame,
    _lock: &SlabWriteLock,
) -> StorageResult<()> {
    let payload = serde_json::to_vec(frame)?;
    let len = payload.len() as u32;
    let checksum = *blake3::hash(&payload).as_bytes();

    let delta_path = tarkik_dir.join(format!("delta.{rev}.log"));
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&delta_path)?;
    file.write_all(&DELTA_FRAME_MAGIC)?;
    file.write_all(&len.to_le_bytes())?;
    file.write_all(&checksum)?;
    file.write_all(&payload)?;
    file.sync_all()?;
    Ok(())
}

/// Reads all valid frames from `delta.<rev>.log`, cleanly discarding any torn tail frame.
pub fn read_delta_frames(delta_path: &Path) -> StorageResult<Vec<SlabDeltaFrame>> {
    let mut bytes = Vec::new();
    File::open(delta_path)?.read_to_end(&mut bytes)?;

    let mut frames = Vec::new();
    let mut pos = 0usize;
    while pos + 40 <= bytes.len() {
        if bytes[pos..pos + 4] != DELTA_FRAME_MAGIC {
            break;
        }
        let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let expected_hash: [u8; 32] = bytes[pos + 8..pos + 40].try_into().unwrap();
        let payload_start = pos + 40;
        let Some(payload_end) = payload_start.checked_add(len) else {
            break;
        };
        if payload_end > bytes.len() {
            // Torn tail frame on crash: discard cleanly
            break;
        }
        let payload = &bytes[payload_start..payload_end];
        if *blake3::hash(payload).as_bytes() != expected_hash {
            // Corrupted/torn tail frame: discard cleanly
            break;
        }
        if let Ok(frame) = serde_json::from_slice::<SlabDeltaFrame>(payload) {
            frames.push(frame);
        } else {
            break;
        }
        pos = payload_end;
    }
    Ok(frames)
}

fn apply_delta_log(delta_path: &Path, graph: &mut SoaCsrGraph) -> StorageResult<()> {
    let frames = read_delta_frames(delta_path)?;
    for frame in frames {
        for raw_del in frame.deleted_symbol_ids {
            let sym = SymbolId::new(raw_del);
            let idx = graph.add_node(sym);
            graph.mark_deleted(idx);
        }
        for (raw_src, edges) in frame.updated_outgoing {
            let src_sym = SymbolId::new(raw_src);
            let src_idx = graph.add_node(src_sym);
            let mut new_edges = Vec::with_capacity(edges.len());
            for (raw_dst, raw_meta) in edges {
                let dst_sym = SymbolId::new(raw_dst);
                let dst_idx = graph.add_node(dst_sym);
                new_edges.push((dst_idx, PackedEdgeMeta::from_raw(raw_meta)));
            }
            graph.update_outgoing(src_idx, &new_edges);
        }
    }
    Ok(())
}

/// Preserves existing `SymbolId(u32)` / `NodeIdx` values for unchanged symbols by stable identity
/// `(rel_path_posix, qualified_name, kind)`, allocating `>= base_node_count` only for new symbols.
pub fn assign_stable_symbol_ids<'a, I>(
    base_identities: &HashMap<(&'a str, &'a str, u8), SymbolId>,
    dirty_symbols: I,
    next_new_id: &mut u64,
) -> Vec<SymbolId>
where
    I: IntoIterator<Item = (&'a str, &'a str, u8)>,
{
    let mut out = Vec::new();
    for key in dirty_symbols {
        if let Some(&existing) = base_identities.get(&key) {
            out.push(existing);
        } else {
            let id = SymbolId::new(*next_new_id);
            *next_new_id += 1;
            out.push(id);
        }
    }
    out
}

/// Returns `true` when dirty file count exceeds compaction thresholds (`>5%` or `>200` files).
#[inline]
pub fn should_compact_delta(dirty_file_count: usize, total_file_count: usize) -> bool {
    if dirty_file_count >= DELTA_COMPACT_COUNT_THRESHOLD {
        return true;
    }
    if total_file_count > 0 {
        return dirty_file_count * 100 > total_file_count * DELTA_COMPACT_PCT_THRESHOLD;
    }
    false
}

/// Handles the `fs::remove_file` result for lazy GC: `Ok(())` and `ErrorKind::NotFound`
/// complete immediately (`true`), while any other error (e.g., Windows
/// `ERROR_SHARING_VIOLATION` 32, `ERROR_USER_MAPPED_FILE` 1224, `ERROR_ACCESS_DENIED` 5)
/// is logged and treated as deferred cleanup (`false`) so an already-committed
/// `--persist` never fails.
fn handle_gc_unlink_result(path: &Path, res: std::io::Result<()>) -> bool {
    match res {
        Ok(()) => true,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
        Err(err) => {
            eprintln!(
                "tarkik-storage: deferred lazy GC unlink for {} (raw_os_error={:?}): {err}",
                path.display(),
                err.raw_os_error()
            );
            false
        }
    }
}

/// Full-segment lazy GC: reaps orphaned `graph.<old_rev>.slab`, `search.<old_rev>.fst`,
/// `strings.<old_rev>.slab`, and `delta.<old_rev>.log` files no longer referenced by `CURRENT`.
pub fn lazy_gc_old_revisions(tarkik_dir: &Path, active_rev: &str, _lock: &SlabWriteLock) {
    let Ok(entries) = fs::read_dir(tarkik_dir) else {
        return;
    };
    let prefixes = [
        ("graph.", ".slab"),
        ("search.", ".fst"),
        ("strings.", ".slab"),
        ("delta.", ".log"),
    ];
    for entry in entries.flatten() {
        let name = entry.file_name();
        let s = name.to_string_lossy();
        for (pfx, sfx) in prefixes {
            if let Some(rest) = s.strip_prefix(pfx).and_then(|r| r.strip_suffix(sfx)) {
                if rest != active_rev {
                    let path = entry.path();
                    let _ = handle_gc_unlink_result(&path, fs::remove_file(&path));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tarkik_core::{Confidence, RelationshipKind};
    use tempfile::TempDir;

    #[test]
    fn test_empty_and_zero_edge_slab_alignment_and_roundtrip() {
        let tmp = TempDir::new().unwrap();
        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        let manifest = write_graph_slab_from_edges(tmp.path(), "r1", &[], &[], &lock).unwrap();
        assert_eq!(manifest.rev, "r1");
        drop(lock);

        let reader = GraphSlabReader::open_current(tmp.path()).unwrap().unwrap();
        reader.verify_full_payload().unwrap();
        let graph = reader.load_graph_with_delta(tmp.path()).unwrap();
        assert_eq!(graph.base_node_count(), 0);
    }

    #[test]
    fn test_symbol_id_stability_retained_caller_and_deleted_tombstone() {
        let tmp = TempDir::new().unwrap();
        let s_caller = SymbolId::new(100);
        let s_target = SymbolId::new(200);
        let s_deleted = SymbolId::new(300);
        let meta = PackedEdgeMeta::new(12, RelationshipKind::Calls, Confidence::Confirmed);

        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        write_graph_slab_from_edges(
            tmp.path(),
            "r1",
            &[s_caller, s_target, s_deleted],
            &[(0, 1, meta), (0, 2, meta)],
            &lock,
        )
        .unwrap();

        // Preserve stable SymbolId(200) for s_target when its file body is edited,
        // and tombstone s_deleted(300) while s_caller(100) still has a base edge to it.
        let mut base_map = HashMap::default();
        base_map.insert(("a.py", "a.target", 0u8), s_target);
        let mut next_id = 301u64;
        let assigned =
            assign_stable_symbol_ids(&base_map, [("a.py", "a.target", 0u8)], &mut next_id);
        assert_eq!(assigned, vec![s_target]);
        assert_eq!(next_id, 301);

        append_delta_frame(
            tmp.path(),
            "r1",
            &SlabDeltaFrame {
                dirty_files: vec!["a.py".into()],
                deleted_symbol_ids: vec![s_deleted.as_u64()],
                updated_outgoing: vec![(s_target.as_u64(), vec![])],
            },
            &lock,
        )
        .unwrap();
        drop(lock);

        let reader = GraphSlabReader::open_current(tmp.path()).unwrap().unwrap();
        let graph = reader.load_graph_with_delta(tmp.path()).unwrap();

        // Untouched caller in file B (s_caller) is still returned for s_target before compaction
        let target_idx = graph.node_idx(s_target).unwrap();
        let callers = graph.incoming(target_idx);
        assert_eq!(callers.len(), 1);
        assert_eq!(graph.symbol_id(callers[0].0), Some(s_caller));

        // Deleted symbol tombstone surfaces dangling caller cleanly without panicking
        let broken = graph.dangling_callers();
        assert_eq!(broken.len(), 1);
        assert_eq!(graph.symbol_id(broken[0].0), Some(s_caller));
        assert_eq!(graph.symbol_id(broken[0].1), Some(s_deleted));
    }

    #[test]
    fn test_edit_delete_caller_zero_ghost_edges_and_torn_delta_recovery() {
        let tmp = TempDir::new().unwrap();
        let s_a = SymbolId::new(10);
        let s_b = SymbolId::new(20);
        let meta = PackedEdgeMeta::new(5, RelationshipKind::Calls, Confidence::Confirmed);

        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        write_graph_slab_from_edges(tmp.path(), "r1", &[s_a, s_b], &[(0, 1, meta)], &lock).unwrap();

        // A stops calling B
        append_delta_frame(
            tmp.path(),
            "r1",
            &SlabDeltaFrame {
                dirty_files: vec!["a.rs".into()],
                deleted_symbol_ids: vec![],
                updated_outgoing: vec![(s_a.as_u64(), vec![])],
            },
            &lock,
        )
        .unwrap();
        drop(lock);

        // Append torn tail bytes to delta.r1.log
        let delta_path = tmp.path().join("delta.r1.log");
        let mut f = OpenOptions::new().append(true).open(&delta_path).unwrap();
        f.write_all(b"TKD1\x20\x00\x00\x00corrupt_partial_tail")
            .unwrap();
        drop(f);

        let reader = GraphSlabReader::open_current(tmp.path()).unwrap().unwrap();
        let graph = reader.load_graph_with_delta(tmp.path()).unwrap();
        let b_idx = graph.node_idx(s_b).unwrap();
        assert!(
            graph.incoming(b_idx).is_empty(),
            "Expected zero ghost callers after A stops calling B"
        );
    }

    #[test]
    fn test_concurrent_writers_and_lock_free_mmap_reader() {
        let tmp = TempDir::new().unwrap();
        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        write_graph_slab_from_edges(tmp.path(), "r1", &[SymbolId::new(1)], &[], &lock).unwrap();
        drop(lock);

        // Hold an active lock-free Mmap reader while a writer publishes r2 + swaps CURRENT
        let reader_r1 = Arc::new(GraphSlabReader::open_current(tmp.path()).unwrap().unwrap());
        let lock2 = SlabWriteLock::acquire(tmp.path()).unwrap();
        write_graph_slab_from_edges(
            tmp.path(),
            "r2",
            &[SymbolId::new(1), SymbolId::new(2)],
            &[],
            &lock2,
        )
        .unwrap();
        drop(lock2);

        let reader_r2 = GraphSlabReader::open_current(tmp.path()).unwrap().unwrap();
        assert_eq!(reader_r1.rev(), "r1");
        assert_eq!(reader_r2.rev(), "r2");
    }

    #[test]
    fn test_lazy_gc_treats_non_notfound_unlink_errors_as_deferred() {
        let path = Path::new("graph.r1.slab");
        assert!(handle_gc_unlink_result(path, Ok(())));
        assert!(handle_gc_unlink_result(
            path,
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        ));

        for raw_code in [32, 1224, 5] {
            assert!(
                !handle_gc_unlink_result(path, Err(std::io::Error::from_raw_os_error(raw_code))),
                "expected raw OS error {raw_code} to be deferred"
            );
        }
        assert!(!handle_gc_unlink_result(
            path,
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        ));
    }

    #[test]
    fn test_lazy_gc_defers_active_mmap_and_reaps_after_drop() {
        let tmp = TempDir::new().unwrap();
        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        write_graph_slab_from_edges(tmp.path(), "r1", &[SymbolId::new(1)], &[], &lock).unwrap();
        drop(lock);

        // Hold an active Mmap reader on r1 (pins file on Windows with sharing/mapped-file error)
        let reader_r1 = GraphSlabReader::open_current(tmp.path()).unwrap().unwrap();
        assert_eq!(reader_r1.rev(), "r1");

        // Create unpinned r0 segments that should be reaped immediately
        fs::write(tmp.path().join("delta.r0.log"), b"old").unwrap();
        fs::write(tmp.path().join("search.r0.fst"), b"old").unwrap();

        // Publish r2; lazy_gc_old_revisions runs inside write_graph_slab_from_edges and must not fail
        let lock2 = SlabWriteLock::acquire(tmp.path()).unwrap();
        let manifest_r2 = write_graph_slab_from_edges(
            tmp.path(),
            "r2",
            &[SymbolId::new(1), SymbolId::new(2)],
            &[],
            &lock2,
        )
        .unwrap();
        assert_eq!(manifest_r2.rev, "r2");
        assert!(!tmp.path().join("delta.r0.log").exists());
        assert!(!tmp.path().join("search.r0.fst").exists());
        assert!(tmp.path().join("graph.r2.slab").exists());

        // Drop the active reader and run lazy_gc_old_revisions again; r1 is now reaped
        drop(reader_r1);
        lazy_gc_old_revisions(tmp.path(), "r2", &lock2);
        assert!(!tmp.path().join("graph.r1.slab").exists());
        assert!(tmp.path().join("graph.r2.slab").exists());
    }
}
