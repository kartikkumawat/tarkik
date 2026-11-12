//! Concurrent, zero-allocation string interner for high-throughput identifier storage.
//!
//! Stores repeated identifiers (symbol names, types, package paths) exactly once in memory,
//! returning compact 32-bit `StringId` integers that fit in a register and enable O(1) equality checks.

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

const NUM_SHARDS: usize = 64;
const SHARD_MASK: usize = NUM_SHARDS - 1;
const LOCAL_INDEX_BITS: u32 = 26;
const LOCAL_INDEX_MASK: u32 = (1 << LOCAL_INDEX_BITS) - 1;

/// Compact 32-bit unique identifier representing an interned string.
///
/// Encodes the shard index in the upper 6 bits and the local slot index in the lower 26 bits,
/// supporting up to 67 million unique strings per shard (4.2 billion total).
#[repr(transparent)]
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct StringId(pub u32);

impl StringId {
    /// Creates a new `StringId` from a raw 32-bit integer.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the underlying raw 32-bit integer.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }

    #[inline]
    const fn from_parts(shard: usize, local_index: u32) -> Self {
        Self(((shard as u32) << LOCAL_INDEX_BITS) | (local_index & LOCAL_INDEX_MASK))
    }

    #[inline]
    const fn shard(self) -> usize {
        (self.0 >> LOCAL_INDEX_BITS) as usize
    }

    #[inline]
    const fn local_index(self) -> usize {
        (self.0 & LOCAL_INDEX_MASK) as usize
    }
}

impl fmt::Display for StringId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "str#{}", self.0)
    }
}

impl From<u32> for StringId {
    #[inline]
    fn from(val: u32) -> Self {
        Self(val)
    }
}

struct Shard {
    map: HashMap<Arc<str>, u32>,
    entries: Vec<Arc<str>>,
}

impl Shard {
    fn new() -> Self {
        Self {
            map: HashMap::with_capacity(128),
            entries: Vec::with_capacity(128),
        }
    }
}

/// Sharded, concurrent string interner for scalable multi-threaded AST extraction.
///
/// Distributes strings across 64 independent read-write lock shards to minimize lock contention
/// across multi-core parallel ingestion pipelines and Python Free-Threaded (PEP 703) runtimes.
pub struct StringInterner {
    shards: Box<[RwLock<Shard>]>,
}

impl StringInterner {
    /// Creates a new `StringInterner` initialized with 64 shards.
    pub fn new() -> Self {
        let mut shards = Vec::with_capacity(NUM_SHARDS);
        for _ in 0..NUM_SHARDS {
            shards.push(RwLock::new(Shard::new()));
        }
        Self {
            shards: shards.into_boxed_slice(),
        }
    }

    #[inline]
    fn hash_str(s: &str) -> u64 {
        const FNV_OFFSET_BASIS: u64 = 0xcbf29ce484222325;
        const FNV_PRIME: u64 = 0x100000001b3;
        let mut hash = FNV_OFFSET_BASIS;
        for &byte in s.as_bytes() {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash
    }

    /// Interns a string slice, returning its compact `StringId`.
    ///
    /// If the string was previously interned, returns the existing `StringId` without heap allocation.
    /// If it is new, stores it once as an immutable `Arc<str>` and assigns a new `StringId`.
    pub fn intern(&self, s: &str) -> StringId {
        let hash = Self::hash_str(s);
        let shard_idx = (hash as usize) & SHARD_MASK;
        let shard_lock = &self.shards[shard_idx];

        // Fast path: optimistic read lock
        {
            let shard = shard_lock.read();
            if let Some(&local_idx) = shard.map.get(s) {
                return StringId::from_parts(shard_idx, local_idx);
            }
        }

        // Slow path: acquire write lock to insert
        let mut shard = shard_lock.write();
        if let Some(&local_idx) = shard.map.get(s) {
            return StringId::from_parts(shard_idx, local_idx);
        }

        let local_idx = shard.entries.len() as u32;
        let arc: Arc<str> = Arc::from(s);
        shard.map.insert(Arc::clone(&arc), local_idx);
        shard.entries.push(arc);

        StringId::from_parts(shard_idx, local_idx)
    }

    /// Resolves an interned `StringId` back to its original string representation.
    ///
    /// Returns `None` if the `StringId` is out of bounds for its shard.
    pub fn resolve(&self, id: StringId) -> Option<Arc<str>> {
        let shard_idx = id.shard();
        if shard_idx >= NUM_SHARDS {
            return None;
        }

        let shard = self.shards[shard_idx].read();
        let local_idx = id.local_index();
        shard.entries.get(local_idx).cloned()
    }

    /// Looks up an already interned string slice without mutating or allocating.
    ///
    /// Returns `Some(StringId)` if previously interned, or `None` if not found.
    pub fn lookup(&self, s: &str) -> Option<StringId> {
        let hash = Self::hash_str(s);
        let shard_idx = (hash as usize) & SHARD_MASK;
        let shard = self.shards[shard_idx].read();
        shard
            .map
            .get(s)
            .map(|&local_idx| StringId::from_parts(shard_idx, local_idx))
    }

    /// Returns the total number of unique strings interned across all shards.
    pub fn len(&self) -> usize {
        self.shards.iter().map(|s| s.read().entries.len()).sum()
    }

    /// Returns true if no strings have been interned yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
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
            "Identical strings must produce identical StringIds"
        );
        assert_ne!(id1, id3, "Distinct strings must produce distinct StringIds");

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
}
