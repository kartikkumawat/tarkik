//! Two-tier, zero-allocation string interner for high-throughput identifier storage.
//!
//! - **Tier 0 (Cold / Immutable, bit 31 = 0):** Lexicographically sorted strings backed by an
//!   `mmap`'d (POSIX) or byte-slice cold table, searched via O(log N) binary search with 0 B
//!   dirty RAM and deterministic IDs independent of Rayon scheduling.
//! - **Tier 1 (Hot / Watch Delta, bit 31 = 1):** Contiguous UTF-8 arena indexed with `foldhash`
//!   under a `parking_lot::RwLock`, populated only on cold binary-search misses so watch-mode
//!   edits preserve strict `InternedStr` ID equality with cold symbols.
//!
//! **Rule:** Never intern `docstring` or `signature` strings.

use foldhash::fast::RandomState;
use memmap2::Mmap;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::fs::File;
use std::hash::BuildHasher;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

/// Bit 31 marks hot/watch-delta interned strings.
const HOT_BIT: u32 = 0x8000_0000;
const INDEX_MASK: u32 = !HOT_BIT;

/// Magic header for serialized cold string tables (`"TKST"`).
const COLD_MAGIC: [u8; 4] = *b"TKST";
const COLD_HEADER_SIZE: usize = 8; // 4B magic + 4B count

/// Compact 32-bit unique identifier representing an interned string.
///
/// - Bit 31 = `0`: Cold immutable tier (index into lexicographically sorted cold table).
/// - Bit 31 = `1`: Hot watch-delta tier (index into contiguous hot arena).
#[repr(transparent)]
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct InternedStr(pub u32);

/// Backwards-compatible alias for [`InternedStr`].
pub type StringId = InternedStr;

impl InternedStr {
    /// Creates a new `InternedStr` from a raw 32-bit integer.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the underlying raw 32-bit integer.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    /// Returns `true` if this ID points into the cold immutable tier (bit 31 = 0).
    #[inline]
    pub const fn is_cold(self) -> bool {
        (self.0 & HOT_BIT) == 0
    }

    /// Returns `true` if this ID points into the hot watch-delta tier (bit 31 = 1).
    #[inline]
    pub const fn is_hot(self) -> bool {
        (self.0 & HOT_BIT) != 0
    }

    #[inline]
    const fn from_cold(idx: u32) -> Self {
        Self(idx & INDEX_MASK)
    }

    #[inline]
    const fn from_hot(idx: u32) -> Self {
        Self(idx | HOT_BIT)
    }

    #[inline]
    const fn tier_index(self) -> usize {
        (self.0 & INDEX_MASK) as usize
    }
}

impl fmt::Display for InternedStr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "str#{}", self.0)
    }
}

impl From<u32> for InternedStr {
    #[inline]
    fn from(val: u32) -> Self {
        Self(val)
    }
}

static COLD_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Lexicographically sorted, zero-dirty-RAM cold string table.
///
/// Binary layout (little-endian):
/// `[magic: 4B "TKST" | count: u32 | offsets: [u32; count + 1] | utf8_blob: [u8]]`
pub struct ColdStringTable {
    owned: Option<Arc<[u8]>>,
    mmap: Option<Mmap>,
    path: Option<PathBuf>,
    superseded: AtomicBool,
    count: usize,
    offsets_end: usize,
}

impl ColdStringTable {
    #[inline]
    fn as_slice(&self) -> &[u8] {
        if let Some(ref mmap) = self.mmap {
            mmap
        } else if let Some(ref owned) = self.owned {
            owned
        } else {
            &[]
        }
    }

    /// Returns the canonical versioned filename (`cold_<rev>.bin`) for a given revision.
    pub fn versioned_filename(rev: impl fmt::Display) -> String {
        format!("cold_{rev}.bin")
    }

    /// Atomically writes `bytes` to `<dir>/cold_<rev>.bin` via temp file + `sync_all` + `rename`,
    /// ensuring rescans never overwrite an active memory-mapped generation.
    pub fn write_versioned_file(
        dir: &Path,
        rev: impl fmt::Display,
        bytes: &[u8],
    ) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(dir)?;
        let target_path = dir.join(Self::versioned_filename(&rev));
        let seq = COLD_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dir.join(format!(".cold_{}.{}.{seq}.tmp", std::process::id(), rev));

        {
            let mut file = File::create(&tmp_path)?;
            file.write_all(bytes)?;
            file.sync_all()?;
        }

        if let Err(err) = std::fs::rename(&tmp_path, &target_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(err);
        }
        Ok(target_path)
    }

    /// Sweeps unreferenced stale `cold_*.bin` files in `dir` on startup, keeping `active_path`.
    ///
    /// Best-effort: ignores per-file deletion errors (such as Windows `PermissionDenied` /
    /// sharing violations when another process still holds a mapping handle).
    pub fn sweep_stale_files(dir: &Path, active_path: Option<&Path>) -> std::io::Result<usize> {
        if !dir.exists() {
            return Ok(0);
        }
        let active_name = active_path.and_then(|p| p.file_name());
        let mut removed = 0usize;
        for entry in std::fs::read_dir(dir)? {
            let Ok(entry) = entry else { continue };
            let file_name = entry.file_name();
            let Some(name_str) = file_name.to_str() else {
                continue;
            };
            if !(name_str.starts_with("cold_") && name_str.ends_with(".bin")) {
                continue;
            }
            let entry_path = entry.path();
            if active_path == Some(entry_path.as_path())
                || active_name == Some(file_name.as_os_str())
            {
                continue;
            }
            if std::fs::remove_file(&entry_path).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Marks this cold table generation as superseded so its backing file is cleaned up on drop.
    pub fn mark_superseded(&self) {
        self.superseded.store(true, Ordering::Release);
    }

    /// Returns `true` if this cold table generation has been marked superseded.
    pub fn is_superseded(&self) -> bool {
        self.superseded.load(Ordering::Acquire)
    }

    /// Returns the backing file path if this table was loaded from disk.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }
    /// Builds a serialized cold string table from an unsorted iterator of strings.
    ///
    /// Deduplicates and sorts strings lexicographically so binary search and cold IDs are
    /// 100% deterministic regardless of Rayon scheduling.
    pub fn build_bytes<'a, I>(strings: I) -> Vec<u8>
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut sorted: Vec<&'a str> = strings.into_iter().collect();
        sorted.sort_unstable();
        sorted.dedup();
        Self::build_bytes_from_sorted(&sorted)
    }

    /// Serializes an already-sorted, deduplicated slice of strings into cold table bytes.
    pub fn build_bytes_from_sorted(sorted: &[&str]) -> Vec<u8> {
        let count = sorted.len();
        let offsets_bytes = (count + 1) * 4;
        let blob_bytes: usize = sorted.iter().map(|s| s.len()).sum();

        let mut out = Vec::with_capacity(COLD_HEADER_SIZE + offsets_bytes + blob_bytes);
        out.extend_from_slice(&COLD_MAGIC);
        out.extend_from_slice(&(count as u32).to_le_bytes());

        let mut cursor: u32 = 0;
        for s in sorted {
            out.extend_from_slice(&cursor.to_le_bytes());
            cursor = cursor
                .checked_add(s.len() as u32)
                .expect("Cold string blob exceeds 4 GiB");
        }
        out.extend_from_slice(&cursor.to_le_bytes());

        for s in sorted {
            out.extend_from_slice(s.as_bytes());
        }
        out
    }

    /// Loads a `ColdStringTable` from an owned byte buffer, validating header, offsets, and UTF-8.
    pub fn from_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Self, &'static str> {
        Self::from_parts(Some(bytes.into()), None, None)
    }

    /// Memory-maps a cold string table file (`Private_Clean` on POSIX, read-only mapping on Windows).
    pub fn from_file(path: &Path) -> std::io::Result<Self> {
        #[cfg(any(unix, windows))]
        {
            let file = File::open(path)?;
            #[allow(unsafe_code)]
            // SAFETY: Cold string table files (`cold_<rev>.bin`) are immutable once atomically
            // renamed into place, and `from_parts` validates header magic, offset monotonicity,
            // and UTF-8 bounds before any slice is exposed.
            let mmap = unsafe { Mmap::map(&file)? };
            Self::from_parts(None, Some(mmap), Some(path.to_path_buf()))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        }
        #[cfg(not(any(unix, windows)))]
        {
            let bytes = std::fs::read(path)?;
            Self::from_parts(Some(bytes.into()), None, Some(path.to_path_buf()))
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        }
    }

    fn from_parts(
        owned: Option<Arc<[u8]>>,
        mmap: Option<Mmap>,
        path: Option<PathBuf>,
    ) -> Result<Self, &'static str> {
        let data: &[u8] = if let Some(ref m) = mmap {
            m
        } else if let Some(ref o) = owned {
            o
        } else {
            return Err("Cold string table missing backing");
        };
        if data.len() < COLD_HEADER_SIZE + 4 {
            return Err("Cold string table truncated");
        }
        if data[0..4] != COLD_MAGIC {
            return Err("Invalid cold string table magic");
        }
        let count = u32::from_le_bytes([data[4], data[5], data[6], data[7]]) as usize;
        if count as u32 > INDEX_MASK {
            return Err("Cold string count exceeds 31-bit limit");
        }
        let offsets_bytes = (count + 1)
            .checked_mul(4)
            .ok_or("Cold string offset table overflow")?;
        let offsets_end = COLD_HEADER_SIZE
            .checked_add(offsets_bytes)
            .ok_or("Cold string header overflow")?;
        if data.len() < offsets_end {
            return Err("Cold string offset table truncated");
        }

        let blob_len = data.len() - offsets_end;
        let mut prev = 0u32;
        for i in 0..=count {
            let pos = COLD_HEADER_SIZE + i * 4;
            let off = u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
            if off < prev || (off as usize) > blob_len {
                return Err("Corrupt cold string offsets");
            }
            prev = off;
        }

        // Validate UTF-8 across the contiguous blob once at load time.
        if std::str::from_utf8(&data[offsets_end..offsets_end + prev as usize]).is_err() {
            return Err("Cold string blob contains invalid UTF-8");
        }

        Ok(Self {
            owned,
            mmap,
            path,
            superseded: AtomicBool::new(false),
            count,
            offsets_end,
        })
    }

    /// Returns the number of strings in the cold table.
    #[inline]
    pub fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` if the cold table contains zero strings.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns the string at `idx` in O(1) without allocation.
    #[inline]
    pub fn get(&self, idx: usize) -> Option<&str> {
        if idx >= self.count {
            return None;
        }
        let data = self.as_slice();
        let pos = COLD_HEADER_SIZE + idx * 4;
        let start =
            u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let end = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let bytes = data.get(self.offsets_end + start..self.offsets_end + end)?;
        std::str::from_utf8(bytes).ok()
    }

    /// Performs O(log N) binary search over the sorted cold table.
    #[inline]
    pub fn binary_search(&self, target: &str) -> Option<u32> {
        let mut lo = 0usize;
        let mut hi = self.count;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            // `mid < self.count` is guaranteed by loop invariant.
            let candidate = self.get(mid)?;
            match candidate.cmp(target) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return Some(mid as u32),
            }
        }
        None
    }

    /// Returns the raw underlying bytes of the cold table.
    pub fn as_bytes(&self) -> &[u8] {
        self.as_slice()
    }
}

impl Drop for ColdStringTable {
    fn drop(&mut self) {
        // Drop the mmap handle BEFORE attempting file deletion so Windows closes the
        // file mapping handle first and allows same-process cleanup.
        drop(self.mmap.take());
        if self.superseded.load(Ordering::Acquire) {
            if let Some(ref path) = self.path {
                // Best-effort cleanup: ignore NotFound and Windows PermissionDenied/sharing errors.
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

struct HotArena {
    buf: String,
    entries: Vec<(u32, u32)>,
    buckets: HashMap<u64, SmallVec<[u32; 1]>, RandomState>,
}

impl HotArena {
    fn new() -> Self {
        Self {
            buf: String::with_capacity(4096),
            entries: Vec::with_capacity(256),
            buckets: HashMap::with_capacity_and_hasher(256, RandomState::default()),
        }
    }

    #[inline]
    fn get(&self, idx: usize) -> Option<&str> {
        let &(off, len) = self.entries.get(idx)?;
        let start = off as usize;
        let end = start + len as usize;
        self.buf.get(start..end)
    }

    #[inline]
    fn find(&self, hash: u64, s: &str) -> Option<u32> {
        let bucket = self.buckets.get(&hash)?;
        bucket
            .iter()
            .find(|&&idx| self.get(idx as usize) == Some(s))
            .copied()
    }

    fn insert(&mut self, hash: u64, s: &str) -> u32 {
        if let Some(existing) = self.find(hash, s) {
            return existing;
        }
        let idx = self.entries.len() as u32;
        debug_assert!(idx <= INDEX_MASK, "Hot arena exceeded 31-bit index limit");
        let off = self.buf.len() as u32;
        let len = s.len() as u32;
        self.buf.push_str(s);
        self.entries.push((off, len));
        self.buckets.entry(hash).or_default().push(idx);
        idx
    }
}

/// Two-tier concurrent string interner for scalable AST extraction and watch-mode edits.
///
/// Cold strings (bit 31 = 0) are binary-searched in an immutable `ColdStringTable` (0 B dirty RAM).
/// Hot strings (bit 31 = 1) are interned into a contiguous `HotArena` only on cold misses.
pub struct StringInterner {
    cold: Option<Arc<ColdStringTable>>,
    hot: RwLock<HotArena>,
    hasher: RandomState,
}

impl StringInterner {
    /// Creates a new `StringInterner` with an empty hot tier and no cold table.
    pub fn new() -> Self {
        Self {
            cold: None,
            hot: RwLock::new(HotArena::new()),
            hasher: RandomState::default(),
        }
    }

    /// Creates a `StringInterner` backed by an immutable `ColdStringTable` for Tier 0 lookups.
    pub fn with_cold_table(cold: Arc<ColdStringTable>) -> Self {
        Self {
            cold: Some(cold),
            hot: RwLock::new(HotArena::new()),
            hasher: RandomState::default(),
        }
    }

    /// Interns a string slice, returning its compact `InternedStr` (`StringId`).
    ///
    /// Checks the cold binary-search table first (bit 31 = 0), falling back to the hot arena
    /// (bit 31 = 1) only on misses.
    pub fn intern(&self, s: &str) -> InternedStr {
        if let Some(ref cold) = self.cold {
            if let Some(cold_idx) = cold.binary_search(s) {
                return InternedStr::from_cold(cold_idx);
            }
        }

        let hash = self.hasher.hash_one(s.as_bytes());
        {
            let hot = self.hot.read();
            if let Some(idx) = hot.find(hash, s) {
                return InternedStr::from_hot(idx);
            }
        }

        let mut hot = self.hot.write();
        let idx = hot.insert(hash, s);
        InternedStr::from_hot(idx)
    }

    /// Alias for [`Self::intern`].
    #[inline]
    pub fn get_or_intern(&self, s: &str) -> InternedStr {
        self.intern(s)
    }

    /// Resolves an interned `InternedStr` back to an `Arc<str>`.
    pub fn resolve(&self, id: InternedStr) -> Option<Arc<str>> {
        if id.is_cold() {
            let cold = self.cold.as_ref()?;
            cold.get(id.tier_index()).map(Arc::from)
        } else {
            let hot = self.hot.read();
            hot.get(id.tier_index()).map(Arc::from)
        }
    }

    /// Resolves an interned `InternedStr` without allocating when it resides in the cold tier.
    pub fn resolve_cow(&self, id: InternedStr) -> Option<Cow<'_, str>> {
        if id.is_cold() {
            let cold = self.cold.as_ref()?;
            cold.get(id.tier_index()).map(Cow::Borrowed)
        } else {
            let hot = self.hot.read();
            hot.get(id.tier_index()).map(|s| Cow::Owned(s.to_owned()))
        }
    }

    /// Looks up an already-interned string without mutating or allocating.
    pub fn lookup(&self, s: &str) -> Option<InternedStr> {
        if let Some(ref cold) = self.cold {
            if let Some(cold_idx) = cold.binary_search(s) {
                return Some(InternedStr::from_cold(cold_idx));
            }
        }
        let hash = self.hasher.hash_one(s.as_bytes());
        let hot = self.hot.read();
        hot.find(hash, s).map(InternedStr::from_hot)
    }

    /// Freezes all currently interned strings (cold + hot) into a sorted `ColdStringTable` byte blob.
    pub fn freeze_cold_bytes(&self) -> Vec<u8> {
        let hot = self.hot.read();
        let cold_count = self.cold.as_ref().map(|c| c.len()).unwrap_or(0);
        let mut all: Vec<String> = Vec::with_capacity(cold_count + hot.entries.len());

        if let Some(ref cold) = self.cold {
            for i in 0..cold.len() {
                if let Some(s) = cold.get(i) {
                    all.push(s.to_owned());
                }
            }
        }
        for i in 0..hot.entries.len() {
            if let Some(s) = hot.get(i) {
                all.push(s.to_owned());
            }
        }

        let refs: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
        ColdStringTable::build_bytes(refs)
    }

    /// Returns the total number of unique strings across cold and hot tiers.
    pub fn len(&self) -> usize {
        let cold_len = self.cold.as_ref().map(|c| c.len()).unwrap_or(0);
        let hot_len = self.hot.read().entries.len();
        cold_len + hot_len
    }

    /// Returns `true` if neither tier contains any strings.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns a reference to the cold string table if present.
    pub fn cold_table(&self) -> Option<&Arc<ColdStringTable>> {
        self.cold.as_ref()
    }

    /// Swaps in a newer `ColdStringTable` generation, marking the previous table as superseded.
    pub fn swap_cold_table(
        &mut self,
        new_cold: Arc<ColdStringTable>,
    ) -> Option<Arc<ColdStringTable>> {
        if let Some(ref old) = self.cold {
            old.mark_superseded();
        }
        self.cold.replace(new_cold)
    }
}

impl Default for StringInterner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn test_intern_and_resolve() {
        let interner = StringInterner::new();
        let id1 = interner.intern("compute_total");
        let id2 = interner.intern("compute_total");
        let id3 = interner.intern("calculate_tax");

        assert_eq!(
            id1, id2,
            "Identical strings must produce identical InternedStrs"
        );
        assert_ne!(
            id1, id3,
            "Distinct strings must produce distinct InternedStrs"
        );
        assert!(id1.is_hot());

        assert_eq!(interner.resolve(id1).as_deref(), Some("compute_total"));
        assert_eq!(interner.resolve(id3).as_deref(), Some("calculate_tax"));
        assert_eq!(interner.len(), 2);
    }

    #[test]
    fn test_concurrent_interning() {
        let interner = Arc::new(StringInterner::new());
        let mut handles = Vec::new();

        for thread_idx in 0..8 {
            let interner = Arc::clone(&interner);
            handles.push(std::thread::spawn(move || {
                for i in 0..500 {
                    let word = format!("symbol_{}_{}", thread_idx, i % 50);
                    let id = interner.intern(&word);
                    assert_eq!(interner.resolve(id).as_deref(), Some(word.as_str()));
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }

        assert!(interner.len() <= 8 * 50);
    }

    #[test]
    fn test_two_tier_cold_binary_search_and_watch_equality() {
        // Simulate cold build in arbitrary order
        let cold_interner = StringInterner::new();
        cold_interner.intern("zebra");
        cold_interner.intern("alpha");
        cold_interner.intern("compute_total");
        cold_interner.intern("alpha"); // dup

        let cold_bytes = cold_interner.freeze_cold_bytes();
        let cold_table = Arc::new(ColdStringTable::from_bytes(cold_bytes).unwrap());
        assert_eq!(cold_table.len(), 3);
        // Lexicographically sorted: alpha (0), compute_total (1), zebra (2)
        assert_eq!(cold_table.get(0), Some("alpha"));
        assert_eq!(cold_table.get(1), Some("compute_total"));
        assert_eq!(cold_table.get(2), Some("zebra"));

        let watch_interner = StringInterner::with_cold_table(Arc::clone(&cold_table));
        let cold_id = watch_interner.intern("compute_total");
        assert!(cold_id.is_cold(), "Cold hit must have bit 31 = 0");
        assert_eq!(cold_id.as_u32(), 1);
        assert_eq!(
            watch_interner.resolve_cow(cold_id).as_deref(),
            Some("compute_total")
        );

        // Watch-mode new symbol misses cold binary search -> goes to hot tier (bit 31 = 1)
        let hot_id = watch_interner.intern("new_watch_fn");
        assert!(hot_id.is_hot(), "Cold miss must have bit 31 = 1");
        assert_eq!(
            watch_interner.resolve(hot_id).as_deref(),
            Some("new_watch_fn")
        );

        // Re-interning cold symbol during watch edit preserves exact cold ID equality
        assert_eq!(watch_interner.intern("compute_total"), cold_id);
        assert_eq!(watch_interner.intern("new_watch_fn"), hot_id);
        assert_eq!(watch_interner.lookup("missing"), None);
    }

    #[test]
    fn test_cold_table_mmap_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cold_strings.bin");
        let bytes = ColdStringTable::build_bytes(["beta", "alpha", "gamma"]);
        std::fs::write(&path, &bytes).unwrap();

        let table = ColdStringTable::from_file(&path).unwrap();
        assert_eq!(table.binary_search("alpha"), Some(0));
        assert_eq!(table.binary_search("beta"), Some(1));
        assert_eq!(table.binary_search("gamma"), Some(2));
        assert_eq!(table.binary_search("delta"), None);
    }

    #[test]
    fn test_cold_table_versioned_superseded_drop_and_sweep() {
        let dir = tempfile::tempdir().unwrap();
        let bytes_v1 = ColdStringTable::build_bytes(["alpha", "beta"]);
        let bytes_v2 = ColdStringTable::build_bytes(["alpha", "beta", "gamma"]);

        let path_v1 = ColdStringTable::write_versioned_file(dir.path(), 1, &bytes_v1).unwrap();
        let path_v2 = ColdStringTable::write_versioned_file(dir.path(), 2, &bytes_v2).unwrap();
        assert!(path_v1.exists());
        assert!(path_v2.exists());

        let t1 = Arc::new(ColdStringTable::from_file(&path_v1).unwrap());
        let t2 = Arc::new(ColdStringTable::from_file(&path_v2).unwrap());

        let mut interner = StringInterner::with_cold_table(Arc::clone(&t1));
        let prev = interner.swap_cold_table(Arc::clone(&t2)).unwrap();
        assert!(prev.is_superseded());
        drop(prev);
        drop(t1);
        // `t1` was marked superseded and all Arcs dropped -> file removed after mmap unmapped.
        assert!(!path_v1.exists());
        assert!(path_v2.exists());

        // Create a stale cold file and sweep keeping path_v2.
        let stale = ColdStringTable::write_versioned_file(dir.path(), 0, &bytes_v1).unwrap();
        assert!(stale.exists());
        let removed = ColdStringTable::sweep_stale_files(dir.path(), Some(&path_v2)).unwrap();
        assert_eq!(removed, 1);
        assert!(!stale.exists());
        assert!(path_v2.exists());
    }
}
