//! Owned `bumpalo::Bump` arena pool and consumer `StrId(u32)` remapping.
//!
//! Implements Wave 2.1 (`v0.3`) with `#![forbid(unsafe_code)]`:
//! - Pre-allocated pool of `2 * num_workers` owned `WorkerScratch` buffers (each containing
//!   a `bumpalo::Bump` arena for scratch AST allocations plus a reusable string-batch buffer)
//!   managed via a bounded `crossbeam_channel` (`free_arenas`).
//! - Parse workers intern batch-local strings into `LocalStrId(u32)` without touching any
//!   global lock, then transfer ownership of the `WorkerScratch` to the consumer.
//! - The single consumer remaps worker-local `LocalStrId(u32)` values into its canonical
//!   `ConsumerStringTable` (`ConsumerStrId(u32)`), resets the `Bump` arena and scratch buffers,
//!   and returns `WorkerScratch` to `free_arenas`.
//! - When the pool is dropped after Phase 2–3, all `Bump` chunks are freed so `mi_collect(true)`
//!   can return OS pages immediately before Phase 5 / `--full-text` Tantivy.

use std::collections::HashMap;

use bumpalo::Bump;
use crossbeam_channel::{bounded, Receiver, Sender};

/// Worker-local string identifier within a single `WorkerScratch` batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct LocalStrId(pub u32);

/// Consumer-global canonical string identifier after remapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct ConsumerStrId(pub u32);

/// Reusable per-batch worker scratch owning a `bumpalo::Bump` arena and a compact
/// UTF-8 string batch buffer.
pub struct WorkerScratch {
    /// Arena for temporary per-file / per-batch AST and walker allocations.
    pub arena: Bump,
    str_buf: String,
    offsets: Vec<(u32, u32)>,
}

impl WorkerScratch {
    /// Creates a new `WorkerScratch` with `initial_chunk_bytes` arena capacity.
    pub fn with_capacity(initial_chunk_bytes: usize) -> Self {
        Self {
            arena: Bump::with_capacity(initial_chunk_bytes),
            str_buf: String::with_capacity(4096),
            offsets: Vec::with_capacity(256),
        }
    }

    /// Appends `s` to the batch string buffer and returns its `LocalStrId`.
    #[inline]
    pub fn push_str(&mut self, s: &str) -> LocalStrId {
        let start = self.str_buf.len() as u32;
        let len = s.len() as u32;
        self.str_buf.push_str(s);
        let id = LocalStrId(self.offsets.len() as u32);
        self.offsets.push((start, len));
        id
    }

    /// Resolves a `LocalStrId` to its `&str` slice inside this batch.
    #[inline]
    pub fn get(&self, id: LocalStrId) -> Option<&str> {
        let (start, len) = *self.offsets.get(id.0 as usize)?;
        let s = start as usize;
        let e = s + len as usize;
        self.str_buf.get(s..e)
    }

    /// Number of strings stored in this batch.
    #[inline]
    pub fn len(&self) -> usize {
        self.offsets.len()
    }

    /// Returns `true` if the batch contains no strings.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.offsets.is_empty()
    }

    /// Resets the `Bump` arena and string buffers while retaining backing allocations.
    #[inline]
    pub fn reset(&mut self) {
        self.arena.reset();
        self.str_buf.clear();
        self.offsets.clear();
    }
}

/// Bounded pool of reusable, worker-owned `WorkerScratch` (`bumpalo::Bump`) instances.
///
/// Capacity defaults to `2 * num_workers` so workers can parse into one arena while
/// the consumer drains and resets the previous batch's arena without stalling.
#[derive(Clone)]
pub struct OwnedArenaPool {
    free_tx: Sender<WorkerScratch>,
    free_rx: Receiver<WorkerScratch>,
    initial_chunk_bytes: usize,
}

impl OwnedArenaPool {
    /// Creates a new pool sized for `num_workers` (`2 * num_workers.max(1)` arenas).
    pub fn new(num_workers: usize, initial_chunk_bytes: usize) -> Self {
        let cap = (num_workers.max(1)) * 2;
        let (free_tx, free_rx) = bounded(cap);
        for _ in 0..cap {
            let _ = free_tx.try_send(WorkerScratch::with_capacity(initial_chunk_bytes));
        }
        Self {
            free_tx,
            free_rx,
            initial_chunk_bytes,
        }
    }

    /// Acquires an owned `WorkerScratch` from the pool, or allocates a fresh one if all
    /// pooled arenas are currently in flight.
    #[inline]
    pub fn acquire(&self) -> WorkerScratch {
        self.free_rx
            .try_recv()
            .unwrap_or_else(|_| WorkerScratch::with_capacity(self.initial_chunk_bytes))
    }

    /// Resets `scratch` (retaining its `Bump` backing chunks for zero-syscall reuse) and
    /// returns it to `free_arenas`. If the pool is already at capacity, the extra scratch
    /// is dropped.
    #[inline]
    pub fn recycle(&self, mut scratch: WorkerScratch) {
        scratch.reset();
        let _ = self.free_tx.try_send(scratch);
    }

    /// Returns the number of arenas currently idle in the pool.
    #[inline]
    pub fn available(&self) -> usize {
        self.free_rx.len()
    }
}

/// Single-consumer canonical string interner that remaps worker `LocalStrId` batches
/// into dense `ConsumerStrId(u32)` values.
#[derive(Default)]
pub struct ConsumerStringTable {
    map: HashMap<String, ConsumerStrId>,
    strings: Vec<String>,
}

impl ConsumerStringTable {
    /// Creates an empty `ConsumerStringTable`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns `s` and returns its canonical `ConsumerStrId`.
    pub fn intern(&mut self, s: &str) -> ConsumerStrId {
        if let Some(&id) = self.map.get(s) {
            return id;
        }
        let id = ConsumerStrId(self.strings.len() as u32);
        let owned = s.to_owned();
        self.map.insert(owned.clone(), id);
        self.strings.push(owned);
        id
    }

    /// Remaps every `LocalStrId` in `batch` (`0..batch.len()`) into `ConsumerStrId`s.
    pub fn remap_batch(&mut self, batch: &WorkerScratch) -> Vec<ConsumerStrId> {
        let mut remapped = Vec::with_capacity(batch.len());
        for i in 0..batch.len() {
            let local_id = LocalStrId(i as u32);
            let s = batch.get(local_id).unwrap_or("");
            remapped.push(self.intern(s));
        }
        remapped
    }

    /// Resolves a `ConsumerStrId` back to `&str`.
    #[inline]
    pub fn resolve(&self, id: ConsumerStrId) -> Option<&str> {
        self.strings.get(id.0 as usize).map(String::as_str)
    }

    /// Total number of unique interned strings.
    #[inline]
    pub fn len(&self) -> usize {
        self.strings.len()
    }

    /// Returns `true` if no strings have been interned.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_owned_arena_pool_acquire_reset_and_recycle() {
        let pool = OwnedArenaPool::new(2, 64 * 1024);
        assert_eq!(pool.available(), 4);

        let mut scratch = pool.acquire();
        assert_eq!(pool.available(), 3);

        let allocated = scratch.arena.alloc_str("temp_ast_node");
        assert_eq!(allocated, "temp_ast_node");
        let id0 = scratch.push_str("alpha");
        let id1 = scratch.push_str("beta");
        assert_eq!(scratch.get(id0), Some("alpha"));
        assert_eq!(scratch.get(id1), Some("beta"));

        pool.recycle(scratch);
        assert_eq!(pool.available(), 4);

        // Re-acquired scratch is clean
        let reused = pool.acquire();
        assert!(reused.is_empty());
        assert_eq!(reused.get(LocalStrId(0)), None);
        pool.recycle(reused);
    }

    #[test]
    fn test_consumer_str_id_remapping_across_batches() {
        let pool = OwnedArenaPool::new(1, 16 * 1024);
        let mut consumer = ConsumerStringTable::new();

        // Batch 1
        let mut b1 = pool.acquire();
        let b1_foo = b1.push_str("foo");
        let b1_bar = b1.push_str("bar");
        let map1 = consumer.remap_batch(&b1);
        pool.recycle(b1);

        // Batch 2 (recycled arena, overlapping + new strings)
        let mut b2 = pool.acquire();
        let b2_bar = b2.push_str("bar");
        let b2_baz = b2.push_str("baz");
        let map2 = consumer.remap_batch(&b2);
        pool.recycle(b2);

        assert_eq!(map1[b1_bar.0 as usize], map2[b2_bar.0 as usize]);
        assert_ne!(map1[b1_foo.0 as usize], map2[b2_baz.0 as usize]);
        assert_eq!(consumer.resolve(map1[b1_foo.0 as usize]), Some("foo"));
        assert_eq!(consumer.resolve(map2[b2_bar.0 as usize]), Some("bar"));
        assert_eq!(consumer.resolve(map2[b2_baz.0 as usize]), Some("baz"));
        assert_eq!(consumer.len(), 3);
    }
}
