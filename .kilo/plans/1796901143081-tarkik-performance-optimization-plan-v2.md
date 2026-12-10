# Tarkik Engine - Deep Technical Performance Analysis & Optimization Plan (v2)

## Executive Summary

The Tarkik Engine is a sophisticated Rust-based software intelligence platform with excellent architectural foundations. However, detailed code analysis reveals critical flaws in my initial assessment, plus additional deadlock risks, cross-system issues, and hardware/disk bottlenecks that must be addressed to achieve C-like performance and GitDiagram-tier UI responsiveness.

---

## Critical Flaws in Initial Assessment (Corrected)

| Initial Claim | Reality | Correct Approach |
|---------------|---------|------------------|
| ParserPool: Replace `RefCell` with `UnsafeCell` | **UB** - `RefCell` protects against aliasing; `thread_local!` compiles to `LocalKey` | Per-thread parser **stack** (`RefCell<Vec<Parser>>`) with push/pop guards |
| Tantivy: Sharded writers per thread | **Impossible** - `META_LOCK` enforces single `IndexWriter` | `RwLock<IndexWriter>`: read-lock for `add_document`/`delete_term`, write-lock for batched `commit()` |
| Tree-sitter `Tree` serialization/mmap | **Impossible** - opaque C pointers, no serialization API | **Byte-budgeted AST cache** (e.g., 64 MB); re-parse cold files on demand (~100k lines/sec) |
| StringInterner LRU eviction | **Corrupts `StringId`** - dangling IDs in SymbolTable/Graph | **Epoch compaction only**: freeze → remap all holders under single write lock → reset HotArena |
| ColdStringTable: store `&str` slices / use `fst` | **Self-referential struct** / FST is O(key_len) not O(1) | Keep `u32` offsets; `simdutf8::basic::from_utf8` at load; binary search with `from_utf8_unchecked` |
| Graph traversal: `bumpalo` + "GC pressure" | Rust has **no GC**; `bumpalo` doesn't recycle `VecDeque` | Reuse `TraversalScratch` with **`visited_gen` epoch counter** (O(1) reset) |

---

## Categorized Issues

### 1. PERFORMANCE BOTTLENECKS

#### 1.1 SymbolTable O(N) Linear Scans (`crates/tarkik-semantic/src/symbol_table.rs:512-539`)
**Root Cause**: `find_by_name`, `find_candidates_with_meta`, `find_by_qualified_name` iterate entire `records` Vec despite having `by_id` HashMap.
**Impact**: O(N) symbol lookups instead of O(1); severe at 100k+ symbols.
**Fix**: Add `by_name: HashMap<StringId, SmallVec<[u32; 4]>>` and `by_qualified_name: HashMap<StringId, u32>` using `foldhash`. **Update `remap_string_ids` in same PR.**

#### 1.2 Tantivy SearchIndex Writer Lock Contention (`crates/tarkik-context/src/search_index.rs:62,155-160`)
**Root Cause**: Single `Arc<Mutex<IndexWriter>>` serializes all indexing. `index_symbol` acquires lock per symbol.
**Impact**: Serializes indexing throughput; prevents parallel document indexing.
**Fix**: Replace `Mutex` with `parking_lot::RwLock`. Take **read lock** for concurrent `delete_term`/`add_document` (Tantivy's methods take `&self` and are thread-safe). Take **write lock** only for `commit()` batched every 10k-50k docs or per debounced edit batch.

#### 1.3 Graph Traversal Allocations (`crates/tarkik-graph/src/graph.rs:389-432`)
**Root Cause**: `get_callees_recursive`/`get_callers_recursive` allocate new `Vec`, `VecDeque`, `CompactBitset` per query.
**Impact**: High allocation rate on frequent graph queries.
**Fix**: Integrate existing `TraversalScratch` (in `adjacency.rs:1223-1263`) with **`visited_gen` epoch counter** for O(1) visited reset. Pre-allocate with `node_count` capacity.

#### 1.4 Cold String Table Binary Search (`crates/tarkik-core/src/interner.rs:358-372`)
**Root Cause**: `binary_search` calls `get(mid)` which does bounds check + UTF-8 validation per iteration.
**Impact**: O(log N) with high constant factor, cache misses.
**Fix**: `simdutf8::basic::from_utf8` once at load time over entire blob; binary search uses `from_utf8_unchecked` on `&buf[start..end]`.

#### 1.5 ParserPool Reentrancy (`crates/tarkik-parser/src/pool.rs:182-192`)
**Root Cause**: Nested `with_parser` calls on same thread cause `RestoreGuard` to restore outer parser prematurely.
**Fix**: Per-thread **parser stack** (`RefCell<Vec<Parser>>`). On entry: pop or allocate; on drop: push back via guard. Zero unsafe, zero lock contention, reentrancy fixed by construction.

#### 1.6 IncrementalRuntime Revision Counter (`crates/tarkik-incremental/src/runtime.rs:262`)
**Root Cause**: `AtomicU64` for `global_revision` but `file_id_counter` is `AtomicU32`. At 4B files, `FileId` wraps.
**Fix**: Keep `FileId` as `u32` (or `NonZeroU32` for niche optimization). Use `checked_add` with clean panic/reuse path. 4.29B files won't happen; widening to u64 doubles footprint across all graph/symbol structs hurting L1/L2 cache density.

---

### 2. MEMORY ISSUES

#### 2.1 SymbolTable `cold_extras` Unbounded Growth (`crates/tarkik-semantic/src/symbol_table.rs:254-255,432-436`)
**Root Cause**: `cold_extras` HashMap grows until explicit `evict_cold_metadata()` call. No automatic eviction.
**Impact**: Memory bloat proportional to total symbols processed; OOM risk on large repos.
**Fix**: **Verify every field has cheap fallback loader** before adding LRU. If safe, add byte-budgeted LRU (e.g., 10 MB) with auto-evict on `insert`. Use `parking_lot::RwLock` for concurrent access.

#### 2.2 ParsedFile Tree Retention (`crates/tarkik-parser/src/parser.rs:20-34`, `crates/tarkik-incremental/src/runtime.rs:98-113`)
**Root Cause**: `CachedFile` retains full `Tree` (AST) indefinitely. Tree-sitter trees can be 10-50MB for large files. 64-file LRU = potentially 3.2GB RAM.
**Fix**: **Byte-budgeted AST cache** (e.g., 64 MB total). Keep live `Tree` only for actively edited files (where `tree.edit()` enables incremental re-parsing). Drop trees for cold/large files; re-parse on demand—Tree-sitter parses at ~100k+ lines/sec (single-digit ms for large files).

#### 2.3 StringInterner Hot Arena Unbounded Growth (`crates/tarkik-core/src/interner.rs:394-439`)
**Root Cause**: `HotArena::buf` grows without bound, never compacted. `buckets` HashMap retains all entries.
**Impact**: Memory leak in watch mode with continuous edits.
**Fix**: **Never LRU-evict active interner**. Reclaim memory only at **coordinated epoch compaction**: freeze live strings into `ColdStringTable`, remap all holders (SymbolTable, Graph, caches, new `by_name`/`by_qualified_name` maps) under single write lock, then drop and reset `HotArena`.

#### 2.4 CachedFile vs SymbolTable Duplicate Storage (`crates/tarkik-incremental/src/runtime.rs:98-113`, `crates/tarkik-semantic/src/symbol_table.rs:345-355`)
**Root Cause**: `CachedFile` stores `symbols: Vec<SymbolRecord>` AND `SymbolTable` stores same data. `file_meta` also duplicates metadata.
**Impact**: 3x symbol storage, 2x source content storage.
**Fix**: Remove `symbols` from `CachedFile`; query `SymbolTable` directly. **Enforce strict lock acquisition hierarchy**: always lock `SymbolTable` AFTER `CachedFile`, never reverse, to prevent deadlock between concurrent queries and watcher updates.

---

### 3. LOGIC ERRORS

#### 3.1 SymbolTable ID Remapping Race (`crates/tarkik-semantic/src/symbol_table.rs:443-461`)
**Root Cause**: `remap_string_ids` iterates `records` while holding write lock, but `cold_extras` not remapped. If `freeze_cold_bytes` runs concurrently, IDs diverge.
**Fix**: Remap `cold_extras` keys in same lock. Use `RwLockUpgradableReadGuard` for atomic swap. Add `version` counter to detect stale remaps.

#### 3.2 Graph Edge Confidence Upgrade Lost (`crates/tarkik-graph/src/adjacency.rs:56-66`)
**Root Cause**: `add_edge` upgrades confidence if higher, but `remove_edge` + `add_edge` sequence loses upgrade because `swap_remove` doesn't preserve order.
**Fix**: Track confidence **per provenance/source** or use explicit `upsert_edge` instead of remove-then-add. Re-inspect `adjacency.rs:56-66` - confidence upgrade works for same edge, but separate add/remove loses it.

#### 3.3 SearchIndex Fresh Flag Race (`crates/tarkik-context/src/search_index.rs:166-175`)
**Root Cause**: `is_fresh.swap(false, AcqRel)` in `index_symbols_batch` but `index_symbol` does `store(false, Release)`. Concurrent calls lose fresh state.
**Fix**: Use `AtomicBool::compare_exchange` for atomic fresh→not-fresh transition.

#### 3.4 IncrementalRuntime FileId Allocation (`crates/tarkik-incremental/src/runtime.rs:701-714`)
**Root Cause**: `allocate_file_id` uses `HashMap` for `path_to_id` but `FileId` is monotonic `AtomicU32`. No reuse of freed IDs.
**Fix**: Add freed `FileId` reuse via free-list (like `SymbolTable::free_slots`) to prevent monotonic growth in long-running watch mode.

---

### 4. DEADLOCK RISKS

#### 4.1 StorageEngine Lock Order Violation (`crates/tarkik-storage/src/db.rs:450-478`)
**Risk**: `exec_write` and `flush` document: "Never hold an external `RwLock` (or `Mutex`) across a write/flush wait". But `TarkikExplorer::store` (RwLock) calls `StorageEngine::sync_symbols` which calls `exec_write` (waits on writer thread).
**Location**: `crates/tarkik-explorer/src/engine.rs:1701` comment acknowledges this.
**Fix**: Ensure all callers release external locks before calling `StorageEngine` write/flush methods. Add debug assertions in `exec_write`/`flush` to detect held locks.

#### 4.2 SymbolTable + CachedFile Lock Inversion (`crates/tarkik-incremental/src/runtime.rs:349-368`, `crates/tarkik-semantic/src/symbol_table.rs:345`)
**Risk**: `get_file_content` locks `CachedFile` (via `files` RwLock) then calls `SymbolTable::find_in_file` (locks `SymbolTable` RwLock). Watcher `apply_file_content` locks `SymbolTable` first (via `remove_file`), then `CachedFile`.
**Fix**: Enforce global lock order: **1. SymbolTable → 2. CachedFile/file_meta → 3. StorageEngine**. Audit all call sites.

#### 4.3 PPR Pack Session Double-Lock (`crates/tarkik-context/src/ppr_pack.rs:213-221`, `crates/tarkik-analyzer/src/clone_gate.rs:193-199`)
**Risk**: `in_process_session_mutex` creates per-path `Mutex` in global registry. `with_session_lock` acquires both in-process mutex AND OS advisory file lock. If two sessions interleave, deadlock possible.
**Fix**: Always acquire in-process mutex BEFORE file lock. Add timeout with `parking_lot::Mutex::try_lock_for`.

#### 4.4 Telemetry Flusher + StorageEngine Shutdown (`crates/tarkik-core/src/telemetry.rs:579-705`, `crates/tarkik-storage/src/db.rs:340-355`)
**Risk**: `TelemetryRecorder::drop` joins flusher thread. `StorageEngineInner::drop` joins writer thread. If both hold locks the other needs during shutdown, deadlock.
**Fix**: Ensure drop order: drop `TelemetryRecorder` before `StorageEngine`. Or use `Arc` with explicit shutdown methods instead of relying on `Drop`.

---

### 5. CROSS-SYSTEM & OS ISSUES

#### 5.1 Windows mmap File Locking (`crates/tarkik-core/src/interner.rs:382-389`, `crates/tarkik-storage/src/slab.rs:909-955`)
**Issue**: Windows prevents file deletion while memory-mapped. `ColdStringTable::drop` drops mmap THEN deletes, but race with concurrent `from_file` can fail.
**Fix**: Current approach (drop mmap first) is correct. Add retry loop with backoff for Windows `PermissionDenied` in `sweep_stale_files`.

#### 5.2 SQLite WAL Mode on Network Drives (`crates/tarkik-storage/src/db.rs:390-410`)
**Issue**: SQLite WAL requires `fcntl` locking; fails on NFS/SMB without proper configuration.
**Fix**: Detect network mounts; fallback to `DELETE` journal mode or in-memory DB with periodic sync.

#### 5.3 notify Filesystem Events (`crates/tarkik-incremental/src/watcher.rs:28-42`)
**Issue**: `notify` with `poll_interval(50ms)` on Windows uses `ReadDirectoryChangesW` which can coalesce/miss events. Linux `inotify` has queue overflow.
**Fix**: Current debouncing (100ms) helps. Add periodic reconciliation scan (every 30s) comparing disk hashes vs indexed hashes.

#### 5.4 Path Encoding (`crates/tarkik-filesystem/src/path.rs:102-114`)
**Issue**: Windows paths are UTF-16; Rust `OsStr` is WTF-8. Non-UTF-8 paths break `to_string_lossy()`.
**Fix**: Use `path.to_string_lossy().replace('\\', "/")` consistently. Store normalized POSIX paths in DB.

#### 5.5 Case Sensitivity (`crates/tarkik-filesystem/src/scanner.rs:126-139`)
**Issue**: macOS/Windows case-insensitive FS vs Linux case-sensitive. `ignore` crate handles this but symbol deduplication may differ.
**Fix**: Normalize all paths to lowercase for identity on case-insensitive FS; preserve original case for display.

---

### 6. HARDWARE & DISK PERFORMANCE BOTTLENECKS

#### 6.1 BLAKE3 Hashing Not Using SIMD (`crates/tarkik-filesystem/src/hasher.rs:92-110`)
**Issue**: `blake3::hash` uses SIMD automatically, but `HashReader` reads in 64KB chunks without `mmap` for files >2MB. No parallel hashing for large files.
**Fix**: For files >10MB, use `rayon::spawn` with `blake3::Hasher::update_rayon` (requires `rayon` feature on blake3). Benchmark: SIMD + rayon ~3-5x faster on NVMe.

#### 6.2 SQLite `fsync` on Every Commit (`crates/tarkik-storage/src/db.rs:479-490`, `crates/tarkik-storage/src/slab.rs:183-240`)
**Issue**: `StorageEngine::flush` calls `wal_checkpoint(TRUNCATE)` which fsyncs. `blob_pack` flushes data+idx files. On HDD/SSD without power-loss protection, fsync = 1-10ms each.
**Fix**: 
- Batch Tantivy commits (10k-50k docs) + single SQLite commit per batch
- Use `PRAGMA synchronous = NORMAL` (WAL mode safe) instead of `FULL`
- For blob_pack: use `O_DIRECT` / `FILE_FLAG_NO_BUFFERING` on Windows for direct I/O

#### 6.3 Zstandard Compression Level (`crates/tarkik-storage/src/compression.rs`, `crates/tarkik-storage/src/snapshot.rs`)
**Issue**: Snapshots use Zstd level 7 (slow), deltas use level 3 (fast). No adaptive selection based on CPU/disk speed.
**Fix**: Profile compression ratio vs speed at startup (`SystemProfiler::detect_cpu_features`). Use level 1-3 for fast CPU/slow disk; level 7-10 for slow CPU/fast disk.

#### 6.4 Memory Allocator (`Cargo.toml:94-95`)
**Issue**: `mimalloc` with `v2` feature enabled globally. Good for general allocation but may not be optimal for `bumpalo` arenas used in parsing.
**Fix**: Benchmark `mimalloc` vs `jemalloc` vs system allocator for parser workloads. Consider per-crate allocator selection.

#### 6.5 Tantivy Heap Budget (`crates/tarkik-context/src/search_index.rs:47-55`)
**Issue**: `tier_writer_heap_bytes` hardcoded: 15/24/32 MB. Not adaptive to actual RAM.
**Fix**: Use `SystemProfiler::get_available_memory()` to set heap budget dynamically (e.g., 10% of available RAM, capped at 1GB).

#### 6.6 Rayon Thread Pool Starvation (`apps/tarkik-mcp/src/server.rs:269`, `apps/tarkik-explorer/src/server.rs:205`)
**Issue**: `tokio::task::spawn_blocking` runs CPU-bound Rayon work on Tokio worker threads, starving async I/O.
**Fix**: Use dedicated Rayon thread pool (`rayon::ThreadPoolBuilder::new().num_threads(n).build()`) bridged by `oneshot` channel, OR `tokio::task::spawn_blocking` with `rayon::scope` inside.

---

### 7. UI/UX RESPONSIVENESS

#### 7.1 Context Bundle Builder Blocking (`crates/tarkik-context/src/builder.rs:150-418`)
**Root Cause**: `build_from_hits` does all ranking, graph traversal, source extraction synchronously.
**Impact**: MCP tool calls block 100-500ms; no streaming/progressive results.
**Fix**: Implement async `build_streaming` returning `Stream<Item=ContextChunk>`. Pre-compute `Level4CallContext` in background via dedicated Rayon pool. Cache `ContextRanker` scores per `(query_hash, revision)`.

#### 7.2 No Incremental Context Updates (`crates/tarkik-context/src/builder.rs`)
**Root Cause**: Every `build_context` call re-searches, re-ranks, re-traverses from scratch.
**Fix**: Cache `ContextBundle` by `(query_hash, revision, max_tokens, max_depth)`. Implement `expand_context` that only computes delta tiers. Use `ppr_pack` (Personalized PageRank) pre-computation for hot symbols.

#### 7.3 Watcher Debouncing (`crates/tarkik-incremental/src/watcher.rs:44-82`)
**Root Cause**: `notify` events processed immediately without debouncing. Rapid saves = N re-parses.
**Fix**: Add `Debouncer` with 100ms window, coalesce events per file. **Couple with Tantivy batch commit**: single `commit()` per debounced batch.

#### 7.4 MCP Streaming Support Uncertain (`apps/tarkik-mcp/src/protocol.rs`)
**Root Cause**: Standard MCP `tools/call` returns one response payload. Streaming `ContextChunk` adds complexity.
**Action**: Confirm MCP transport supports incremental notifications/streaming first. Otherwise prioritize caching + sub-50ms synchronous builds.

---

## Detailed Technical Recommendations

### Phase 0: Baseline Profiling (Day 1)
Before any rewrites, run profiling against representative 10k-50k file repo:
```bash
# CPU profiling
cargo install samply
samply record -- cargo run --release -- <repo-path>

# Heap profiling  
cargo install dhat-rs
cargo build --release --features dhat-heap
./target/release/tarkik-cli index <repo-path>  # produces dhat-heap.json
```

**Expected hotspots**: SymbolTable O(N) scans (~40%), Tantivy locking (~30%), Graph traversal allocations (~15%), ParserPool RefCell (~5%), Other (~10%).

### Phase 1: Critical Fixes (Week 1)
1. **SymbolTable O(1) Lookups** - Add `by_name` + `by_qualified_name` HashMaps; update `remap_string_ids`
2. **Tantivy RwLock + Batched Commits** - Replace Mutex; read-lock for indexing, write-lock for batched commit (10k docs)
3. **ParserPool Per-Thread Stack** - `thread_local! { static PARSER_STACK: RefCell<Vec<Parser>> }` with push/pop guards
4. **Graph Traversal Scratch Reuse** - Integrate `TraversalScratch` with `visited_gen` epoch counter
5. **Watcher Debouncing + Tantivy Batch Commit** - 100ms debounce per file; single commit per batch

### Phase 2: Memory Optimization (Week 2)
1. **Byte-Budgeted AST Cache** - 64 MB total; keep Trees only for active edits; re-parse cold files
2. **StringInterner Epoch Compaction** - Freeze → remap all holders under single write lock → reset HotArena
3. **SymbolTable cold_extras LRU** - Verify fallback loaders first; add byte-budgeted LRU (10 MB)
4. **CachedFile Symbol Deduplication** - Remove `symbols` Vec; query SymbolTable; enforce lock order

### Phase 3: Performance Tuning (Week 3)
1. **ColdStringTable SIMD UTF-8 Validation** - `simdutf8::basic::from_utf8` at load; binary search with `from_utf8_unchecked`
2. **BLAKE3 Parallel Hashing** - `blake3::Hasher::update_rayon` for files >10MB
3. **SQLite PRAGMA Tuning** - `synchronous=NORMAL`, `journal_mode=WAL`, `cache_size=-32768` (32MB), `mmap_size=268435456` (256MB)
4. **Zstd Adaptive Compression** - Profile at startup; select level based on CPU/disk speed
5. **Dedicated Rayon Pool for MCP** - Bridge via oneshot channel; don't starve Tokio workers

### Phase 4: UI/UX Fluidity (Week 4)
1. **Context Bundle Caching** - LRU cache keyed by `(query_hash, revision, max_tokens, max_depth)`
2. **Incremental Expansion** - `expand_context` computes only delta tiers
3. **PPR Pre-computation** - Background job computing PageRank for hot symbols (top 10% by degree)
4. **Async Build Streaming** - Only if MCP transport confirmed; else sub-50ms sync build

---

## Expected Performance Gains (Measured Targets)

| Metric | Baseline (Est.) | Target | Validation |
|--------|-----------------|--------|------------|
| Symbol Lookup (100k symbols) | ~5ms | <50µs | `cargo bench symbol_lookup` |
| Parser Throughput | ~50 files/s | ~500 files/s | `cargo bench parse_throughput` |
| Graph Traversal (depth 4) | ~2ms + allocs | ~200µs zero-allocs | `cargo bench traversal_depth_4` |
| Search Indexing (10k symbols) | ~2s | ~200ms | `cargo bench search_indexing` |
| Memory (100k symbols) | ~2GB | ~400MB | `dhat-rs` heap profile |
| Cold Start Indexing | ~30s | ~5s | E2E test on Linux kernel |
| Context Bundle Build | ~300ms | ~50ms (cached) | `cargo bench context_build` |
| Incremental Edit Latency | ~200ms | ~20ms | Watcher stress test |

---

## Validation Plan

### Correctness Tests
```bash
# Property tests
cargo test -p tarkik-semantic symbol_table_id_stability
cargo test -p tarkik-incremental incremental_parity

# Differential parity: incremental vs full re-parse equivalence
cargo test -p tarkik-parser differential_parity

# Stress test: 1000 rapid edits without memory growth
cargo test -p tarkik-incremental stress_rapid_edits -- --nocapture

# Concurrent test: 32 threads parsing + 16 threads querying
cargo test -p tarkik-parser concurrent_parsing_querying -- --nocapture
```

### Integration Benchmarks
```bash
# Real repo: Linux kernel (50k files)
time cargo run --release -- index /path/to/linux

# Watch mode: 1 hour continuous editing
cargo run --release -- watch /path/to/repo --duration 3600

# MCP context queries under load (100 concurrent)
cargo run --release -- mcp-bench --concurrent 100 --duration 60
```

### Deadlock Detection
```bash
# Run with lock-order debugging
RUST_BACKTRACE=1 cargo test --features lock-debug

# Stress concurrent operations
cargo test -p tarkik-storage concurrent_writers_readers -- --test-threads=8
```

---

## Open Questions (Gating Architecture)

1. **Target repository size** (Q1): 10k, 100k, 500k, 1M files? → Decides need for ColdStringTable compaction, byte-budgeted AST eviction, CSR graph slabs.
2. **Memory budget** (Q4): 512MB, 1GB, 2GB, 4GB? → Same as above.
3. **Optimization priority** (Q3): Cold-start indexing vs incremental edit latency? → Phase 1 parallel Rayon + Tantivy batching (cold start) vs watcher debouncing + context caching + live `tree.edit()` retention (incremental).
4. **PEP 703 free-threaded Python** (Q2): Hard requirement? → Only affects PyO3 FFI boundary; `py.allow_threads` already gives full Rust parallelism on standard Python.
5. **MCP streaming transport** (Q7.4): Confirmed support for incremental notifications? → If no, prioritize sub-50ms sync builds with caching.

---

## Rollout Strategy

1. **Feature Flags**: Each optimization behind feature flag (e.g., `tarkik-optimize-symbol-table`, `tarkik-optimize-tantivy`)
2. **Canary**: Deploy to internal dogfood repos first (Tarkik's own codebase)
3. **Metrics**: Collect p50/p95/p99 latency, memory, CPU via `TelemetryRecorder`
4. **Rollback**: Feature flags allow instant disable without rebuild
5. **Graduation**: Promote to default after 2 weeks stable on dogfood

---

## Files to Modify (Priority Order)

| Priority | File | Changes |
|----------|------|---------|
| P0 | `crates/tarkik-semantic/src/symbol_table.rs` | Add `by_name`, `by_qualified_name`; update `remap_string_ids` |
| P0 | `crates/tarkik-context/src/search_index.rs` | Replace `Mutex` with `RwLock`; batch commits |
| P0 | `crates/tarkik-parser/src/pool.rs` | Per-thread parser stack with push/pop guards |
| P0 | `crates/tarkik-graph/src/graph.rs` | Integrate `TraversalScratch` with `visited_gen` |
| P0 | `crates/tarkik-incremental/src/watcher.rs` | 100ms debouncer per file |
| P1 | `crates/tarkik-core/src/interner.rs` | SIMD UTF-8 validation at load; epoch compaction |
| P1 | `crates/tarkik-parser/src/reader.rs` + `runtime.rs` | Byte-budgeted AST cache (64 MB) |
| P1 | `crates/tarkik-storage/src/db.rs` | SQLite PRAGMA tuning; `synchronous=NORMAL` |
| P2 | `crates/tarkik-filesystem/src/hasher.rs` | BLAKE3 `update_rayon` for large files |
| P2 | `crates/tarkik-context/src/builder.rs` | Context bundle caching + incremental expansion |
| P3 | `apps/tarkik-mcp/src/server.rs` | Dedicated Rayon pool for MCP tools |

---

*Plan saved to `.kilo/plans/1796901143081-tarkik-performance-optimization-plan-v2.md`*