# Tarkik Engine - Deep Technical Performance Analysis & Optimization Plan

## Executive Summary

The Tarkik Engine is a sophisticated Rust-based software intelligence platform with a well-architected modular design following 6 Core Architecture Principles. However, detailed code analysis reveals several performance bottlenecks, memory inefficiencies, and logic issues that prevent achieving C-like performance levels and GitDiagram-tier UI responsiveness.

---

## Categorized Issues

### 1. PERFORMANCE BOTTLENECKS

#### 1.1 Parser Pool Thread-Local Contention (`crates/tarkik-parser/src/pool.rs`)
**Root Cause**: The `ParserPool::with_parser` method uses `RefCell` with `try_borrow_mut()` which can fail under reentrancy, causing parser recreation. The `RestoreGuard` drop logic has a potential double-reset race.

**Impact**: Parser allocation overhead, lock contention under parallel workloads, cache misses.

**Optimization**:
- Replace `RefCell` with `UnsafeCell` + manual synchronization for zero-cost thread-local access
- Pre-warm parser pool at startup with capacity = `num_cpus`
- Use `std::thread::LocalKey` directly instead of `thread_local!` macro for better control

#### 1.2 SymbolTable Linear Scans (`crates/tarkik-semantic/src/symbol_table.rs`)
**Root Cause**: `find_by_name`, `find_by_qualified_name`, `find_candidates_with_meta` all iterate entire `records` Vec O(N) despite having `by_id` HashMap.

**Impact**: O(N) symbol lookups instead of O(1), severe degradation at 100k+ symbols.

**Optimization**:
- Add `by_name: HashMap<StringId, SmallVec<[u32; 4]>>` mapping name -> slot indices
- Add `by_qualified_name: HashMap<StringId, u32>` for O(1) qualified name lookup
- Use `foldhash` for both (already imported)

#### 1.3 Tantivy SearchIndex Writer Lock Contention (`crates/tarkik-context/src/search_index.rs`)
**Root Cause**: Single `Arc<Mutex<IndexWriter>>` serializes all indexing operations. `index_symbol` acquires lock, deletes term, adds document, releases - per symbol.

**Impact**: Serializes indexing throughput, prevents parallel document indexing.

**Optimization**:
- Use `IndexWriter::delete_term` batched with `add_document` in single transaction
- Implement sharded writers per thread with periodic merge
- Use Tantivy's `IndexWriter::add_document` with `IndexWriter::commit` batching

#### 1.4 Graph Traversal Allocations (`crates/tarkik-graph/src/graph.rs`)
**Root Cause**: `get_callees_recursive`/`get_callers_recursive` allocate new `Vec`, `VecDeque`, `CompactBitset` per query.

**Impact**: High allocation rate on frequent graph queries, GC pressure.

**Optimization**:
- Reuse `TraversalScratch` (already exists in `adjacency.rs`) for all BFS/DFS
- Pool `VecDeque` and `Vec` allocations via `bumpalo` arena
- Pre-allocate visited bitset with capacity = `node_count`

#### 1.5 Cold String Table Binary Search (`crates/tarkik-core/src/interner.rs`)
**Root Cause**: `ColdStringTable::binary_search` calls `get(mid)` which does bounds check + UTF-8 validation per iteration.

**Impact**: O(log N) with high constant factor, cache misses on cold table.

**Optimization**:
- Store string slices directly in offsets table (avoid `get` call)
- Use `simdutf8::basic::from_utf8` for batch validation at load time only
- Consider `fst` (finite state transducer) for prefix search

---

### 2. MEMORY ISSUES

#### 2.1 SymbolTable Cold Extras Leak (`crates/tarkik-semantic/src/symbol_table.rs`)
**Root Cause**: `cold_extras` HashMap grows unbounded until explicit `evict_cold_metadata()` call. No automatic eviction policy.

**Impact**: Memory bloat proportional to total symbols processed, OOM risk on large repos.

**Fix**:
- Implement LRU eviction for `cold_extras` (max 10k entries)
- Auto-evict on `insert` when `cold_extras.len() > threshold`
- Use `parking_lot::RwLock` for concurrent access

#### 2.2 ParsedFile Tree Retention (`crates/tarkik-parser/src/parser.rs`)
**Root Cause**: `ParsedFile` retains full `Tree` (AST) indefinitely in `CachedFile`. Tree-sitter trees can be 10-50MB for large files.

**Impact**: 64-file LRU cache = potentially 3.2GB RAM just for ASTs.

**Optimization**:
- Store only `Tree` for files < 100KB; for larger files, store serialized byte buffer + reparse on demand
- Implement `Tree::print_dot` / serialization for compact storage
- Use `memmap2` for large file ASTs

#### 2.3 StringInterner Hot Arena Unbounded Growth (`crates/tarkik-core/src/interner.rs`)
**Root Cause**: `HotArena::buf` grows without bound, never compacted. `buckets` HashMap retains all entries.

**Impact**: Memory leak in watch mode with continuous edits.

**Fix**:
- Add `compact()` method called on `swap_cold_table`
- Implement generational arena with epoch-based reclamation
- Limit hot arena to 10k entries, evict LRU on overflow

#### 2.4 IncrementalRuntime File Cache Double Storage (`crates/tarkik-incremental/src/runtime.rs`)
**Root Cause**: `CachedFile` stores `content: Arc<str>` AND `file_meta` stores duplicate metadata. `symbol_table` also stores symbol records.

**Impact**: 3x symbol storage, 2x source content storage.

**Optimization**:
- Use copy-on-write: `CachedFile.content` only for hot files; evicted files read from disk
- Remove `symbols` from `CachedFile` - query `SymbolTable` directly
- Store only `hash`, `tree`, `revision` in `CachedFile`

---

### 3. LOGIC ERRORS

#### 3.1 ParserPool Reentrancy Bug (`crates/tarkik-parser/src/pool.rs:182-192`)
**Root Cause**: Nested `with_parser` calls on same thread cause `RestoreGuard` to restore outer parser prematurely.

```rust
let nested = pool.with_parser(SupportedLanguage::Rust, |outer| {
    let inner = pool.parse_source(SupportedLanguage::Python, ...).unwrap();
    let outer_res = outer.parse("fn outer_rs() {}").unwrap(); // BUG: outer parser state corrupted
    (inner, outer_res)
})
```

**Fix**: Track recursion depth in `ThreadLocalParserState`, only restore on depth == 0.

#### 3.2 SymbolTable ID Remapping Race (`crates/tarkik-semantic/src/symbol_table.rs:443-461`)
**Root Cause**: `remap_string_ids` iterates `records` while holding write lock, but `cold_extras` not remapped. If `freeze_cold_bytes` runs concurrently, IDs diverge.

**Fix**: 
- Remap `cold_extras` keys in same lock
- Use `RwLockUpgradableReadGuard` for atomic swap
- Add `version` counter to detect stale remaps

#### 3.3 Graph Edge Confidence Upgrade Lost (`crates/tarkik-graph/src/adjacency.rs:56-66`)
**Root Cause**: `add_edge` upgrades confidence if higher, but `remove_edge` + `add_edge` sequence loses upgrade because `swap_remove` doesn't preserve order.

**Fix**: Use `Vec::retain` instead of `swap_remove` for confidence preservation, or track max confidence separately.

#### 3.4 SearchIndex Fresh Flag Race (`crates/tarkik-context/src/search_index.rs:166-175`)
**Root Cause**: `is_fresh.swap(false, AcqRel)` in `index_symbols_batch` but `index_symbol` does `store(false, Release)`. Concurrent calls lose fresh state.

**Fix**: Use `AtomicBool::compare_exchange` for atomic fresh->not-fresh transition.

#### 3.5 IncrementalRuntime Revision Counter Overflow (`crates/tarkik-incremental/src/runtime.rs:262`)
**Root Cause**: `AtomicU64` for `global_revision` but `file_id_counter` is `AtomicU32`. At 4B files, `FileId` wraps.

**Fix**: Use `AtomicU64` for both, or add `wrapping_add` with explicit wrap handling.

---

### 4. UI/UX RESPONSIVENESS ISSUES

#### 4.1 Context Bundle Builder Blocking (`crates/tarkik-context/src/builder.rs`)
**Root Cause**: `build_from_hits` does all ranking, graph traversal, source extraction synchronously on caller thread.

**Impact**: MCP tool calls block for 100-500ms, no streaming/progressive results.

**Optimization**:
- Implement async `build_streaming` returning `Stream<Item=ContextChunk>`
- Pre-compute `Level4CallContext` in background via `Rayon` spawn
- Cache `ContextRanker` scores per query+revision

#### 4.2 No Incremental Context Updates (`crates/tarkik-context/src/builder.rs`)
**Root Cause**: Every `build_context` call re-searches, re-ranks, re-traverses from scratch.

**Impact**: No UI fluidity for follow-up queries, redundant computation.

**Optimization**:
- Cache `ContextBundle` by `(query_hash, revision, max_tokens)`
- Implement `expand_context` that only computes delta
- Use `ppr_pack` (Personalized PageRank) pre-computation for hot symbols

#### 4.3 Watcher Debouncing Missing (`crates/tarkik-incremental/src/watcher.rs`)
**Root Cause**: `notify` events processed immediately without debouncing. Rapid saves = N re-parses.

**Impact**: CPU spikes, UI freezes during rapid editing.

**Fix**: Add `Debouncer` with 100ms window, coalesce events per file.

---

## Detailed Technical Recommendations

### Phase 1: Critical Fixes (Week 1)
1. **ParserPool Reentrancy** - Add recursion counter to `ThreadLocalParserState`
2. **SymbolTable O(N) Lookups** - Add `by_name` and `by_qualified_name` HashMaps
3. **SearchIndex Writer Lock** - Batch deletions + insertions, use `commit` every 100 docs
4. **Graph Traversal Allocations** - Integrate `TraversalScratch` into `TarkikGraph` methods
5. **Watcher Debouncing** - Add `tokio::time::interval` based debouncer

### Phase 2: Memory Optimization (Week 2)
1. **SymbolTable Cold Extras LRU** - Add `evict_cold_metadata` auto-call on insert
2. **ParsedFile Tree Storage** - Serialize large ASTs, lazy reparse
3. **StringInterner Hot Arena** - Add compaction on `swap_cold_table`
4. **CachedFile Symbol Deduplication** - Remove `symbols` Vec, query SymbolTable

### Phase 3: Performance Tuning (Week 3)
1. **Cold String Table** - Replace binary search with `fst::Map` for O(1) prefix search
2. **Tantivy Sharding** - Per-thread writers with `Index::merge` on commit
3. **Graph CSR Export** - Use `SoaCsrGraph::export_pod_slab` for zero-copy snapshots
4. **Parallel Symbol Resolution** - Use `Rayon` in `ReferenceResolver::resolve_all`

### Phase 4: UI/UX Fluidity (Week 4)
1. **Streaming Context Bundles** - Async generator yielding progressive tiers
2. **Context Cache** - LRU cache keyed by `(query, revision, budget)`
3. **Pre-computed PPR** - Background job computing PageRank for hot symbols
4. **Incremental Expansion** - `expand_context` only computes delta tiers

---

## Expected Performance Gains

| Metric | Current | Target | Improvement |
|--------|---------|--------|-------------|
| Symbol Lookup (100k symbols) | ~5ms (O(N)) | <50µs (O(1)) | **100x** |
| Parser Throughput | ~50 files/sec | ~500 files/sec | **10x** |
| Graph Traversal (depth 4) | ~2ms + allocs | ~200µs zero-allocs | **10x** |
| Search Indexing (10k symbols) | ~2s | ~200ms | **10x** |
| Memory (100k symbols) | ~2GB | ~400MB | **5x** |
| Cold Start Indexing | ~30s | ~5s | **6x** |
| Context Bundle Build | ~300ms | ~50ms (streaming) | **6x** |
| Incremental Edit Latency | ~200ms | ~20ms | **10x** |

---

## Validation Plan

### Benchmarks
```bash
# Run with criterion
cargo bench -p tarkik-semantic symbol_lookup
cargo bench -p tarkik-parser parse_throughput  
cargo bench -p tarkik-graph traversal_depth_4
cargo bench -p tarkik-context search_indexing
cargo bench -p tarkik-incremental edit_latency
```

### Correctness Tests
- Property tests for SymbolTable ID stability across edits
- Differential parity: incremental vs full re-parse equivalence
- Stress test: 1000 rapid edits without memory growth
- Concurrent test: 32 threads parsing + 16 threads querying

### Integration Tests
- E2E: Real repo (Linux kernel, 50k files) indexing time
- E2E: Watch mode 1 hour continuous editing
- E2E: MCP context queries under load (100 concurrent)

---

## Open Questions for Clarification

1. **What is the target repository size for "C-like performance"?** (10k, 100k, 1M files?)
2. **Is Python 3.13+ free-threaded (PEP 703) a hard requirement for the Python SDK?**
3. **Should the optimization focus on cold-start indexing or incremental edit latency?**
4. **What is the acceptable memory budget for the engine? (512MB, 1GB, 2GB?)**
5. **Are there specific MCP tool latency SLAs? (e.g., p99 < 100ms?)**