//! Namespaced `fst 0.4.7` `search.<rev>.fst` segment with `MmapSlice` and BM25 posting lists.
//!
//! Implements Wave 2.3 (`v0.3`):
//! - 1-byte key namespace prefix (`0x01` exact/token terms, `0x02` 3-byte trigrams) so 3-letter
//!   identifiers (`get`, `len`, `map`, `foo`) never collide with trigrams
//! - `fst::Map<MmapSlice>` owns the exact FST sub-range of `Arc<memmap2::Mmap>`
//! - Contiguous `&[u32]` posting-list slice + `&[u16]` doc-length array cast via `bytemuck`
//! - Uniform `!stale_sources.contains(sym_id)` filtering unioned with in-memory delta symbols

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use fst::{IntoStreamer, Map, MapBuilder, Streamer};
use roaring::RoaringBitmap;

use crate::error::{StorageError, StorageResult};
use crate::slab::{AlignedBlock, CurrentManifest, SlabWriteLock, TempFileGuard};

/// Magic bytes for `search.<rev>.fst` (`"TKF1"`).
pub const SEARCH_FST_MAGIC: [u8; 4] = *b"TKF1";
/// Current binary format version for `search.<rev>.fst`.
pub const SEARCH_FST_VERSION: u16 = 1;
/// Page-aligned header size for `search.<rev>.fst`.
pub const SEARCH_FST_HEADER_SIZE: usize = 4096;
/// Namespace byte for exact/token terms.
pub const NS_TOKEN: u8 = 0x01;
/// Namespace byte for 3-byte trigrams.
pub const NS_TRIGRAM: u8 = 0x02;

/// Page-aligned 4096-byte header for `search.<rev>.fst`.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct SearchSegmentHeader {
    /// Magic signature `"TKF1"`.
    pub magic: [u8; 4],
    /// Format version (`SEARCH_FST_VERSION`).
    pub format_version: u16,
    /// Endianness tag (`0` = little-endian).
    pub endianness: u8,
    /// Alignment padding (must be 0).
    pub _pad0: u8,
    /// Number of indexed symbols (`doc_count`).
    pub doc_count: u32,
    /// Number of `u32` posting entries in the contiguous posting slice.
    pub posting_count: u32,
    /// Expected total file length in bytes (rounded up to a 64-byte multiple).
    pub expected_total_bytes: u64,
    /// Byte offset of the `fst::Map` sub-range (64-byte aligned).
    pub fst_off: u64,
    /// Exact byte length of the `fst::Map` sub-range.
    pub fst_len: u64,
    /// Byte offset of the contiguous `&[u32]` posting-list slice (64-byte aligned).
    pub postings_off: u64,
    /// Byte offset of the `&[u16]` doc-length array (64-byte aligned).
    pub doc_lens_off: u64,
    /// Reserved bytes (must be 0).
    pub _reserved: [u8; 40],
    /// BLAKE3 checksum of payload bytes `[SEARCH_FST_HEADER_SIZE..expected_total_bytes]`.
    pub payload_blake3: [u8; 32],
    /// BLAKE3 checksum of header bytes `[0..128]` (excluding `header_blake3`).
    pub header_blake3: [u8; 32],
    /// Zero-padding to complete the 4096-byte header.
    pub _page_pad: [u8; SEARCH_FST_HEADER_SIZE - 160],
}

const _: () = assert!(std::mem::size_of::<SearchSegmentHeader>() == SEARCH_FST_HEADER_SIZE);
const _: () = assert!(std::mem::offset_of!(SearchSegmentHeader, header_blake3) == 128);

/// Owned sub-range wrapper over `Arc<memmap2::Mmap>` implementing `AsRef<[u8]>` for `fst::Map`.
#[derive(Clone)]
pub struct MmapSlice {
    mmap: Arc<memmap2::Mmap>,
    range: Range<usize>,
}

impl MmapSlice {
    /// Creates a bounds-checked `MmapSlice`.
    pub fn new(mmap: Arc<memmap2::Mmap>, range: Range<usize>) -> StorageResult<Self> {
        if range.start > range.end || range.end > mmap.len() {
            return Err(StorageError::CorruptedData(
                "MmapSlice range out of bounds".into(),
            ));
        }
        Ok(Self { mmap, range })
    }
}

impl AsRef<[u8]> for MmapSlice {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        &self.mmap[self.range.clone()]
    }
}

#[inline]
const fn align_up_64(n: usize) -> usize {
    (n + 63) & !63
}

fn extract_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let lower = text.to_ascii_lowercase();
    for part in lower.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if !part.is_empty() {
            tokens.push(part.to_string());
        }
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

fn extract_trigrams(text: &str) -> Vec<[u8; 3]> {
    let bytes = text.to_ascii_lowercase().into_bytes();
    if bytes.len() < 3 {
        return Vec::new();
    }
    let mut tris: Vec<[u8; 3]> = bytes.windows(3).map(|w| [w[0], w[1], w[2]]).collect();
    tris.sort();
    tris.dedup();
    tris
}

/// Builds and publishes `search.<rev>.fst` from `(sym_id_u32, symbol_name)` pairs and updates
/// `CURRENT.search_blake3` under `.tarkik/write.lock`.
pub fn write_search_fst_segment<'a, I>(
    tarkik_dir: &Path,
    rev: &str,
    docs: I,
    lock: &SlabWriteLock,
) -> StorageResult<String>
where
    I: IntoIterator<Item = (u32, &'a str)>,
{
    let mut postings_by_key: HashMap<Vec<u8>, Vec<u32>> = HashMap::default();
    let mut max_doc_id = 0usize;
    let mut doc_lens_map: HashMap<u32, u16> = HashMap::default();

    for (sym_id, name) in docs {
        max_doc_id = max_doc_id.max(sym_id as usize + 1);
        let tokens = extract_tokens(name);
        doc_lens_map.insert(sym_id, (tokens.len().max(1)).min(u16::MAX as usize) as u16);

        for tok in tokens {
            let mut key = Vec::with_capacity(1 + tok.len());
            key.push(NS_TOKEN);
            key.extend_from_slice(tok.as_bytes());
            postings_by_key.entry(key).or_default().push(sym_id);
        }
        for tri in extract_trigrams(name) {
            let mut key = Vec::with_capacity(4);
            key.push(NS_TRIGRAM);
            key.extend_from_slice(&tri);
            postings_by_key.entry(key).or_default().push(sym_id);
        }
    }

    let mut sorted_keys: Vec<Vec<u8>> = postings_by_key.keys().cloned().collect();
    sorted_keys.sort();

    let mut postings_flat: Vec<u32> = Vec::new();
    let mut fst_builder = MapBuilder::memory();
    for key in sorted_keys {
        if let Some(list) = postings_by_key.get_mut(&key) {
            list.sort_unstable();
            list.dedup();
            let offset = postings_flat.len() as u32;
            let len = list.len() as u32;
            postings_flat.extend_from_slice(list);
            let packed = ((offset as u64) << 32) | (len as u64);
            fst_builder
                .insert(&key, packed)
                .map_err(|e| StorageError::CorruptedData(format!("fst insert error: {e}")))?;
        }
    }
    let fst_bytes = fst_builder
        .into_inner()
        .map_err(|e| StorageError::CorruptedData(format!("fst finish error: {e}")))?;

    let mut doc_lens = vec![0u16; max_doc_id];
    for (id, len) in doc_lens_map {
        doc_lens[id as usize] = len;
    }

    let mut cursor = SEARCH_FST_HEADER_SIZE;
    let fst_off = cursor;
    cursor += align_up_64(fst_bytes.len());
    let postings_off = cursor;
    cursor += align_up_64(postings_flat.len() * 4);
    let doc_lens_off = cursor;
    cursor += align_up_64(doc_lens.len() * 2);

    let total_bytes = align_up_64(cursor);
    let mut blocks = vec![AlignedBlock([0u8; 64]); total_bytes / 64];
    let buf: &mut [u8] = bytemuck::cast_slice_mut(&mut blocks);

    buf[fst_off..fst_off + fst_bytes.len()].copy_from_slice(&fst_bytes);
    if !postings_flat.is_empty() {
        buf[postings_off..postings_off + postings_flat.len() * 4]
            .copy_from_slice(bytemuck::cast_slice(&postings_flat));
    }
    if !doc_lens.is_empty() {
        buf[doc_lens_off..doc_lens_off + doc_lens.len() * 2]
            .copy_from_slice(bytemuck::cast_slice(&doc_lens));
    }

    let payload_blake3 = *blake3::hash(&buf[SEARCH_FST_HEADER_SIZE..total_bytes]).as_bytes();
    {
        let hdr_slice: &mut [SearchSegmentHeader] =
            bytemuck::try_cast_slice_mut(&mut buf[..SEARCH_FST_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header cast error: {e}")))?;
        let hdr = &mut hdr_slice[0];
        hdr.magic = SEARCH_FST_MAGIC;
        hdr.format_version = SEARCH_FST_VERSION;
        hdr.endianness = 0;
        hdr._pad0 = 0;
        hdr.doc_count = max_doc_id as u32;
        hdr.posting_count = postings_flat.len() as u32;
        hdr.expected_total_bytes = total_bytes as u64;
        hdr.fst_off = fst_off as u64;
        hdr.fst_len = fst_bytes.len() as u64;
        hdr.postings_off = postings_off as u64;
        hdr.doc_lens_off = doc_lens_off as u64;
        hdr._reserved = [0u8; 40];
        hdr.payload_blake3 = payload_blake3;
    }
    let header_blake3 = *blake3::hash(&buf[..128]).as_bytes();
    {
        let hdr_slice: &mut [SearchSegmentHeader] =
            bytemuck::try_cast_slice_mut(&mut buf[..SEARCH_FST_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header cast error: {e}")))?;
        hdr_slice[0].header_blake3 = header_blake3;
    }

    fs::create_dir_all(tarkik_dir)?;
    let seg_name = format!("search.{rev}.fst");
    let tmp_path = tarkik_dir.join(format!("{seg_name}.tmp"));
    let target_path = tarkik_dir.join(&seg_name);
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
    fs::rename(&tmp_path, &target_path)?;
    guard.dismiss();

    let search_hex = blake3::Hash::from(header_blake3).to_hex().to_string();
    let mut manifest = CurrentManifest::load(tarkik_dir)?.unwrap_or_else(|| CurrentManifest {
        rev: rev.to_string(),
        ..Default::default()
    });
    manifest.search_blake3 = Some(search_hex.clone());
    manifest.publish_locked(tarkik_dir, lock)?;
    Ok(search_hex)
}

/// Lock-free O(1) `Mmap` reader for `search.<rev>.fst`.
pub struct SearchSegmentReader {
    mmap: Arc<memmap2::Mmap>,
    header: SearchSegmentHeader,
    fst_map: Map<MmapSlice>,
}

impl SearchSegmentReader {
    /// Opens the active `search.<rev>.fst` referenced by `.tarkik/CURRENT`.
    pub fn open_current(tarkik_dir: &Path) -> StorageResult<Option<Self>> {
        let Some(manifest) = CurrentManifest::load(tarkik_dir)? else {
            return Ok(None);
        };
        if manifest.search_blake3.is_none() {
            return Ok(None);
        }
        let path = tarkik_dir.join(format!("search.{}.fst", manifest.rev));
        if !path.exists() {
            return Ok(None);
        }
        let reader = Self::open_file(&path)?;
        if Some(
            blake3::Hash::from(reader.header.header_blake3)
                .to_hex()
                .to_string(),
        ) != manifest.search_blake3
        {
            return Err(StorageError::CorruptedData(
                "CURRENT search_blake3 mismatch".into(),
            ));
        }
        Ok(Some(reader))
    }

    /// Opens a specific `search.<rev>.fst` file via read-only `Mmap` at offset `0`.
    pub fn open_file(path: &Path) -> StorageResult<Self> {
        let file = File::open(path)?;
        let file_len = file.metadata()?.len();
        if file_len < SEARCH_FST_HEADER_SIZE as u64 {
            return Err(StorageError::CorruptedData(
                "search segment shorter than header".into(),
            ));
        }
        #[allow(unsafe_code)]
        // SAFETY: search.<rev>.fst is immutable once published.
        let mmap = Arc::new(unsafe { memmap2::Mmap::map(&file)? });

        let hdr_slice: &[SearchSegmentHeader] =
            bytemuck::try_cast_slice(&mmap[..SEARCH_FST_HEADER_SIZE])
                .map_err(|e| StorageError::CorruptedData(format!("header cast error: {e}")))?;
        let header = hdr_slice[0];
        if header.magic != SEARCH_FST_MAGIC || header.format_version != SEARCH_FST_VERSION {
            return Err(StorageError::CorruptedData(
                "invalid search segment header".into(),
            ));
        }
        if file_len != header.expected_total_bytes {
            return Err(StorageError::CorruptedData(
                "search segment length mismatch".into(),
            ));
        }
        if *blake3::hash(&mmap[..128]).as_bytes() != header.header_blake3 {
            return Err(StorageError::CorruptedData(
                "search segment header_blake3 mismatch".into(),
            ));
        }

        let fst_start = header.fst_off as usize;
        let fst_end = fst_start + header.fst_len as usize;
        let fst_slice = MmapSlice::new(Arc::clone(&mmap), fst_start..fst_end)?;
        let fst_map = Map::new(fst_slice)
            .map_err(|e| StorageError::CorruptedData(format!("fst decode error: {e}")))?;

        Ok(Self {
            mmap,
            header,
            fst_map,
        })
    }

    /// Queries exact/prefix `0x01` tokens and `0x02` trigrams, filtering base hits through
    /// `!stale_sources.contains(sym_id)` and unioning with in-memory `delta_docs`.
    pub fn search(
        &self,
        query: &str,
        stale_sources: &RoaringBitmap,
        delta_docs: &[(u32, &str)],
        limit: usize,
    ) -> StorageResult<Vec<(u32, f32)>> {
        let postings: &[u32] = bytemuck::try_cast_slice(
            &self.mmap[self.header.postings_off as usize
                ..self.header.postings_off as usize + (self.header.posting_count as usize) * 4],
        )
        .map_err(|e| StorageError::CorruptedData(format!("postings cast error: {e}")))?;

        let doc_lens: &[u16] = bytemuck::try_cast_slice(
            &self.mmap[self.header.doc_lens_off as usize
                ..self.header.doc_lens_off as usize + (self.header.doc_count as usize) * 2],
        )
        .map_err(|e| StorageError::CorruptedData(format!("doc_lens cast error: {e}")))?;

        let mut scores: HashMap<u32, f32> = HashMap::default();
        let avg_dl = if doc_lens.is_empty() {
            1.0
        } else {
            doc_lens.iter().map(|&l| l as f32).sum::<f32>() / doc_lens.len() as f32
        };

        // 1. Exact & prefix token matches (namespace 0x01)
        for tok in extract_tokens(query) {
            let mut prefix_key = Vec::with_capacity(1 + tok.len());
            prefix_key.push(NS_TOKEN);
            prefix_key.extend_from_slice(tok.as_bytes());
            let mut upper = prefix_key.clone();
            if let Some(last) = upper.last_mut() {
                *last = last.saturating_add(1);
            }
            let mut stream = self
                .fst_map
                .range()
                .ge(&prefix_key)
                .lt(&upper)
                .into_stream();
            while let Some((k, packed)) = stream.next() {
                let is_exact = k == prefix_key.as_slice();
                let off = (packed >> 32) as usize;
                let len = (packed & 0xFFFF_FFFF) as usize;
                let df = len.max(1) as f32;
                let idf = ((doc_lens.len().max(1) as f32 + 1.0) / df).ln().max(0.1);
                let boost = if is_exact { 4.0 } else { 2.0 };
                for &sym_id in &postings[off..off + len] {
                    if stale_sources.contains(sym_id) {
                        continue;
                    }
                    let dl = doc_lens.get(sym_id as usize).copied().unwrap_or(1) as f32;
                    let bm25 = boost * idf * (2.2 / (1.0 + 1.2 * (0.25 + 0.75 * dl / avg_dl)));
                    *scores.entry(sym_id).or_insert(0.0) += bm25;
                }
            }
        }

        // 2. Trigram matches (namespace 0x02)
        for tri in extract_trigrams(query) {
            let key = [NS_TRIGRAM, tri[0], tri[1], tri[2]];
            if let Some(packed) = self.fst_map.get(key) {
                let off = (packed >> 32) as usize;
                let len = (packed & 0xFFFF_FFFF) as usize;
                for &sym_id in &postings[off..off + len] {
                    if !stale_sources.contains(sym_id) {
                        *scores.entry(sym_id).or_insert(0.0) += 0.5;
                    }
                }
            }
        }

        // 3. Union in-memory delta symbol docs
        let q_lower = query.to_ascii_lowercase();
        for &(sym_id, name) in delta_docs {
            if name.to_ascii_lowercase().contains(&q_lower) {
                *scores.entry(sym_id).or_insert(0.0) += 4.0;
            }
        }

        let mut ranked: Vec<(u32, f32)> = scores.into_iter().collect();
        ranked.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });
        ranked.truncate(limit);
        Ok(ranked)
    }

    /// Looks up exact namespace `0x01` key (for testing namespace isolation).
    pub fn get_exact_token(&self, token: &str) -> Option<(u32, u32)> {
        let mut key = Vec::with_capacity(1 + token.len());
        key.push(NS_TOKEN);
        key.extend_from_slice(token.to_ascii_lowercase().as_bytes());
        self.fst_map
            .get(key)
            .map(|p| ((p >> 32) as u32, (p & 0xFFFF_FFFF) as u32))
    }

    /// Looks up exact namespace `0x02` 3-byte trigram key.
    pub fn get_trigram(&self, tri: [u8; 3]) -> Option<(u32, u32)> {
        let key = [
            NS_TRIGRAM,
            tri[0].to_ascii_lowercase(),
            tri[1].to_ascii_lowercase(),
            tri[2].to_ascii_lowercase(),
        ];
        self.fst_map
            .get(key)
            .map(|p| ((p >> 32) as u32, (p & 0xFFFF_FFFF) as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_search_fst_namespace_isolation_and_stale_sources_filtering() {
        let tmp = TempDir::new().unwrap();
        let lock = SlabWriteLock::acquire(tmp.path()).unwrap();
        // 3-letter identifier `get` and longer `get_user` both share trigram `get`
        write_search_fst_segment(
            tmp.path(),
            "r1",
            [(1, "get"), (2, "get_user"), (3, "map_items")],
            &lock,
        )
        .unwrap();
        drop(lock);

        let reader = SearchSegmentReader::open_current(tmp.path())
            .unwrap()
            .unwrap();
        // 0x01 `get` has only sym 1 (exact token), whereas 0x02 `get` has syms 1 and 2 (trigram)
        let (_tok_off, tok_len) = reader.get_exact_token("get").unwrap();
        let (_tri_off, tri_len) = reader.get_trigram(*b"get").unwrap();
        assert_eq!(tok_len, 1);
        assert_eq!(tri_len, 2);

        // Stale symbol 2 (renamed/deleted) must be filtered out via !stale_sources,
        // while delta sym 4 ("get_session") is unioned in.
        let mut stale = RoaringBitmap::new();
        stale.insert(2);
        let hits = reader
            .search("get", &stale, &[(4, "get_session")], 10)
            .unwrap();
        let hit_ids: Vec<u32> = hits.iter().map(|(id, _)| *id).collect();
        assert!(hit_ids.contains(&1));
        assert!(!hit_ids.contains(&2), "stale sym 2 must be filtered");
        assert!(hit_ids.contains(&4), "delta sym 4 must be unioned");
    }
}
