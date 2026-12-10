# Tarkik Engine — Finalized Problem Register & Architectural Decisions (v3)

**Status:** Approved for future implementation (no code changes in this commit)

**Hard Constraints:** Keep Linux release binary **under 10 MiB** (avoid unnecessary new crate dependencies); enforce zero-UB Rust and strict lock ordering.

---

## Part 1: Verified Problem Register

### 1. Performance Bottlenecks

* **P1.1 — `SymbolTable` O(N) Linear Scans (`crates/tarkik-semantic/src/symbol_table.rs:512-539`)**
`find_by_name`, `find_candidates_with_meta`, and `find_by_qualified_name` scan the entire `records` Vec despite `by_id` existing. Degrades sharply at 100k+ symbols.
*Planned Fix:* Add `by_name` and `by_qualified_name` hash indexes (using existing `foldhash`), compact value representation (`SmallVec<[u32; 2]>` or `One(u32) | Many(Box<[u32]>)` to control RSS), and update `remap_string_ids` in the same PR.

* **P1.2 — Tantivy `IndexWriter` Lock Serialization (`crates/tarkik-context/src/search_index.rs:62,155-160`)**
A single `Arc<Mutex<IndexWriter>>` serializes every `index_symbol` call even though Tantivy's single `IndexWriter` is internally multithreaded and `add_document`/`delete_term` take `&self`.
*Planned Fix:* Switch to `parking_lot::RwLock<IndexWriter>`. Take a **read lock** for two-phase batched writes (deletes first, then parallel adds) and a **write lock** only for batched `commit()` (which blocks to flush to disk).

* **P1.3 — `ParserPool` Contention & Reentrancy (`crates/tarkik-parser/src/pool.rs:182-192`)**
Nested `with_parser` calls on the same thread fail `try_borrow_mut()` or trigger premature `RestoreGuard` restoration, corrupting outer parser state.
*Planned Fix:* Per-thread parser stack (`thread_local! { static PARSER_STACK: RefCell<Vec<Parser>> }`) with RAII pop/push guards. Safe, zero `unsafe`, fixes reentrancy by construction.

* **P1.4 — Per-Query Graph Traversal Allocations (`crates/tarkik-graph/src/graph.rs:389-432`)**
`get_callees_recursive` and `get_callers_recursive` allocate fresh `Vec`, `VecDeque`, and `CompactBitset` per call.
*Planned Fix:* Reuse `TraversalScratch` (`adjacency.rs:1223-1263`) with a `visited_gen: u32` epoch counter for O(1) visited resets.

* **P1.5 — `ColdStringTable` Redundant UTF-8 Checks (`crates/tarkik-core/src/interner.rs:358-372`)**
`binary_search` validates bounds and UTF-8 on every probe via `get(mid)`.
*Planned Fix:* Validate UTF-8 across the cold blob once on load (using existing stdlib or SIMD only if binary budget permits), keep `u32` offsets, and probe with `str::from_utf8_unchecked(&buf[start..end])`.

### 2. Memory Issues

* **M2.1 — Unbounded AST (`Tree`) Retention (`crates/tarkik-parser/src/parser.rs:20-34`, `runtime.rs:98-113`)**
`CachedFile` keeps Tree-sitter `Tree` handles indefinitely. A 64-file LRU can exceed multi-GB RSS on large files.
*Planned Fix:* Byte-budgeted AST cache (e.g., 64 MB hard cap, estimated via `source.len() * AST_MULTIPLIER` calibrated in Phase 0). Retain live `Tree`s only for up to 8–16 actively edited files; drop cold trees and re-parse lazily on CST/edit access.

* **M2.2 — `StringInterner` Hot Arena Unbounded Growth (`crates/tarkik-core/src/interner.rs:394-439`)**
`HotArena::buf` and `buckets` grow monotonically in long-running watch mode.
*Planned Fix:* Never LRU-evict live `StringId`s. Implement coordinated epoch compaction orchestrated by `IncrementalRuntime` (freeze → remap durable holders → bump `interner_epoch` → reset `HotArena`).

* **M2.3 — Duplicate Symbol & Content Storage (`crates/tarkik-incremental/src/runtime.rs:98-113`)**
`CachedFile` duplicates `symbols: Vec<SymbolRecord>` already held in `SymbolTable`, and retains unbounded `content: Arc<str>`.
*Planned Fix:* Remove `symbols` from `CachedFile` (query `SymbolTable` directly) and cap retained `content: Arc<str>` bytes with disk fallback for cold files.

* **M2.4 — Unbounded `cold_extras` Growth (`crates/tarkik-semantic/src/symbol_table.rs:254-255,432-436`)**
`cold_extras` grows until manual `evict_cold_metadata()`.
*Planned Fix:* Audit every field for a cheap reload path first; only add byte-budgeted LRU eviction after confirming zero silent data loss on eviction.

### 3. Logic & Concurrency Bugs

* **L3.1 — `SymbolTable` Remap Divergence (`crates/tarkik-semantic/src/symbol_table.rs:443-461`)**
`remap_string_ids` updates `records` but skips `cold_extras` (and will need to update `by_name`/`by_qualified_name`). Concurrent `freeze_cold_bytes` can desync IDs.
*Planned Fix:* Remap all internal maps atomically under one write lock and increment a `version` counter.

* **L3.2 — Graph Edge Confidence Downgrade on Remove+Add (`crates/tarkik-graph/src/adjacency.rs:56-66`)**
`remove_edge` followed by `add_edge` discards prior confidence upgrades.
*Planned Fix:* Replace remove-then-add with explicit `upsert_edge` or track confidence per provenance source.

* **L3.3 — `SearchIndex::is_fresh` Race (`crates/tarkik-context/src/search_index.rs:166-175`)**
Mixed `swap(false, AcqRel)` and `store(false, Release)` across batch and single-symbol indexing can lose state transitions.
*Planned Fix:* Standardize on `compare_exchange` transitions (or derive freshness from committed vs. pending opstamp).

* **L3.4 — `FileId` Overflow Guard (`crates/tarkik-incremental/src/runtime.rs:262,701-714`)**
`file_id_counter` is `AtomicU32` without wrap protection.
*Planned Fix:* Keep compact `u32`/`NonZeroU32` (do not widen to `u64` or add an unguarded free list); use `checked_add` with explicit failure/re-index trigger.

### 4. Deadlock Risks

* **D4.1 — External Locks Held Across `StorageEngine` Writes (`crates/tarkik-storage/src/db.rs:450-478`, `explorer/src/engine.rs:1701`)**
Callers hold `RwLock`s while blocking on `exec_write`/`flush`.

* **D4.2 — `SymbolTable` ↔ `CachedFile` Lock Inversion (`runtime.rs:349-368`, `symbol_table.rs:345`)**
Readers lock `CachedFile` → `SymbolTable`; watcher updates lock `SymbolTable` → `CachedFile`.

* **D4.3 — PPR Session Mutex + Advisory File Lock Ordering (`ppr_pack.rs:213-221`, `clone_gate.rs:193-199`)**
Interleaved acquisition of in-process mutex and OS file lock can deadlock across sessions.

* **D4.4 — Drop-Order Thread Join Deadlock (`telemetry.rs:579-705`, `db.rs:340-355`)**
`TelemetryRecorder::drop` and `StorageEngineInner::drop` both join background threads without guaranteed shutdown ordering.

*Planned Fix for D4.1–D4.4:* Enforce one global lock order via debug RAII stack (**1. `SymbolTable` → 2. `CachedFile` → 3. `TarkikGraph`**; **empty lock stack required** before `StorageEngine::exec_write`/`flush`), always lock in-process mutex before file lock with timeout, and add explicit `shutdown()` ordering.

### 5. OS, Disk & Runtime Bottlenecks

* **O5.1 — Windows mmap Delete Race (`interner.rs:382-389`, `slab.rs:909-955`):** Add bounded backoff retry on `PermissionDenied` during `sweep_stale_files`.

* **O5.2 — SQLite WAL on Network Mounts (`db.rs:390-410`):** Detect NFS/SMB failure on WAL init and fall back to `DELETE` journal mode.

* **O5.3 — Dropped Watcher Events (`watcher.rs:28-82`):** Add 100ms per-file debouncer coupled to a single Tantivy commit per batch, plus periodic background hash reconciliation (e.g., every 30–60s).

* **O5.4 — Cross-OS Path Normalization (`path.rs:102-114`, `scanner.rs:126-139`):** Store POSIX-normalized paths; use lowercase identity keys on case-insensitive filesystems while preserving display case.

* **O5.5 — SQLite & Blob Pack Flush Frequency (`db.rs:479-490`, `slab.rs:183-240`):** Use `PRAGMA synchronous = NORMAL` in WAL mode, batch commits, and sequential buffered writes + single `sync_data()` per batch (do **not** use `O_DIRECT` / `FILE_FLAG_NO_BUFFERING`).

* **O5.6 — Large-File Hashing & Adaptive Compression (`hasher.rs:92-110`, `compression.rs`):** Use `blake3::Hasher::update_rayon` for files >10 MB (verify binary impact before enabling feature); keep fast Zstd levels (1–3) for hot paths/deltas.

* **O5.7 — Async Runtime Starvation & Context Latency (`apps/tarkik-mcp/src/server.rs:269`, `builder.rs:150-418`):** Offload CPU-heavy Rayon work from Tokio workers via a dedicated Rayon pool + `tokio::sync::oneshot`. Add LRU caching for `ContextBundle` keyed by `(query_hash, revision, interner_epoch, max_tokens, max_depth)` and incremental `expand_context`.

---

## Part 2: Answers to the 5 Open Architecture Questions

| # | Question | Committed Decision | Rationale |
| --- | --- | --- | --- |
| **Q1** | **Target repository size?** | **Tiered design:** Fast-path tuned for **10k–100k files** (primary everyday target); bounded-memory scaling up to **500k files** (monorepo ceiling). | 10k–100k covers 99% of real repos without exotic complexity; byte-budgeted AST/content caches + epoch compaction let 500k-file repos degrade gracefully instead of OOMing. |
| **Q2** | **Is Python 3.13+ free-threaded (PEP 703) a hard requirement?** | **No — treat as optional compatibility, not an architectural driver.** | Free-threading is officially supported as an optional build in Python 3.14+ and 3.15, while default CPython still ships with the GIL. In PyO3, releasing the GIL around Rust engine calls already unlocks full multi-core Rust parallelism on standard Python. If free-threaded wheels are added later, PyO3 requires only FFI-layer discipline (`gil_used = false`, detaching during blocking work, `MutexExt::lock_py_attached`, and non-standard-`abi3` wheels)—zero changes to the core Rust engine. |
| **Q3** | **Optimize cold-start indexing or incremental edit latency first?** | **Incremental edit latency & query responsiveness first (Phase 1), cold-start throughput second (Phase 1–3).** | Watch-mode edits and MCP/explorer queries happen hundreds of times per session; cold start happens once per repo. Conveniently, `SymbolTable` O(1) lookups and Tantivy `RwLock` batching improve **both** simultaneously. |
| **Q4** | **Acceptable memory budget?** | **Strict tiered RSS targets:** **~50–128 MB** for medium repos (≤10k files); **≤400–512 MB** at 100k symbols; **≤1 GB hard cap** on huge monorepos. | Matches lean CLI/daemon expectations. Forces byte-budgeted ASTs (64 MB max), compact `SymbolTable` index values (16B inline max), and dynamic Tantivy heap sizing (e.g., 5–10% available RAM, capped cleanly). |
| **Q5** | **MCP streaming & latency SLAs?** | **Target p95 < 50ms / p99 < 100ms synchronous cached responses; do NOT build custom chunk-streaming `tools/call`.** | MCP `tools/call` returns a single JSON-RPC result; the spec provides optional `notifications/progress` (via client-supplied `_meta.progressToken`) for long-running status updates, not streamed partial tool payloads. Sub-50ms cached builds + optional progress notifications for cold indexing give better UX with far less complexity. |

---

## Part 3: Answers to the 7 Implementation Design Decisions

1. **`StringInterner` Epoch Compaction Scope:** Implement **`TarkikGraph::remap_string_ids(&mut self, map: &[StringId])` in-place** (do not rebuild the graph, which loses edge provenance/confidence). Keep `tarkik-core` decoupled: expose `prepare_compaction()` / `commit_compaction()` on `StringInterner`, and orchestrate locking (`SymbolTable` → `TarkikGraph` → `ScopeTree`) inside `IncrementalRuntime`. Invalidate transient caches (`CachedFile`, `ContextBundle`, `ppr_pack`) via an `interner_epoch: u64` counter instead of remapping them.

2. **Tantivy `RwLock` Batching API:** Add **`SearchIndex::index_batch_parallel`** encapsulating a **two-phase pattern** under one read lock: (a) run all `delete_term` calls for unique affected `file_id`s/`symbol_id`s first to prevent out-of-order opstamp races, then (b) run `add_document` in parallel across Rayon threads. Acquire the write lock only for batched `commit()`.

3. **Byte-Budgeted AST Cache Policy:** Keep inside **`IncrementalRuntime`** (no new crate). Estimate AST bytes via `source.len() * AST_MULTIPLIER` (calibrated via `dhat-rs` in Phase 0). Cap actively protected trees at **8–16 most recently edited files** so `git checkout` storms cannot bypass the 64 MB budget. Re-parse lazily only on AST/edit operations, never on `get_file_content`.

4. **Lock-Order Enforcement Mechanism:** Use a **debug-only thread-local RAII stack** (`RefCell<Vec<u8>>`), not a single `u8` and not compile-time nested guards. Enforce strict `<` on push (catching same-lock reentrancy), pop on `Drop`, and assert `stack.is_empty()` at the entry of `StorageEngine::exec_write` and `flush`.

5. **`FileId` Allocation Strategy:** Keep `IncrementalRuntime` and `StorageEngine` ID spaces separate. Keep `FileId` as **monotonic `NonZeroU32` with `checked_add`**—do **not** add a bare free list (causes ABA bugs with in-flight Rayon/Tantivy/cache references). Only introduce reuse if paired with a generational index `(u32, u32)`.

6. **Phase Dependency Order:** Defer `StringInterner` epoch compaction to **Phase 2**. Execute in strict dependency order:
* **Phase 0:** `samply` + `dhat-rs` baseline + debug lock-order tracker + binary-size baseline check + test contract fixtures.
* **Phase 1 (P0):** `SymbolTable` O(1) maps (+ `remap_string_ids`) → `ParserPool` stack → `TraversalScratch` (`visited_gen`) → Watcher 100ms debounce + Tantivy `RwLock` two-phase batching.
* **Phase 2 (Memory):** Byte-budgeted AST/content cache → `CachedFile` symbol deduplication → `StringInterner` epoch compaction → `cold_extras` fallback audit + LRU.
* **Phase 3 (I/O & Tuning):** `ColdStringTable` load-time UTF-8 check → SQLite WAL/PRAGMA tuning & network fallback → `blake3` large-file parallel hashing → dedicated Rayon pool for MCP.
* **Phase 4 (UX):** `ContextBundle` epoch-keyed LRU cache → incremental `expand_context` → background PPR pre-computation → optional MCP `notifications/progress` for cold indexing.

7. **Test & Rollout Policy:** Define shared **Test Contracts** in Phase 0 (synthetic 10k-symbol generator + deterministic rapid-edit fuzz stream), and implement each verification test (`symbol_table_id_stability`, `incremental_parity`, `differential_parity`, `stress_rapid_edits`, `concurrent_parsing_querying`, `concurrent_writers_readers`) **in the same PR** as its optimization. Use runtime config/env toggles (not compile-time Cargo feature flags) for risky tunables so release binary size stays clean and rollback requires no rebuild.

---

## Part 4: Implementation Task List (Phase 0 → Phase 4)

### Phase 0: Baseline & Infrastructure (1–2 days)

| Task | File(s) | Validation |
|------|---------|------------|
| CPU profiling (`samply`) + heap profiling (`dhat-rs`) on 10k–50k file repo | — | `dhat-heap.json`, `samply` profile |
| Debug lock-order RAII stack (`LockOrderTracker`) | New module `tarkik-core/src/lock_debug.rs` | `cargo test` (uses `#[cfg(debug_assertions)]`) |
| Binary size baseline (`cargo bloat --release`) | — | < 10 MiB Linux release |
| Test contract fixtures: synthetic 10k-symbol generator + rapid-edit fuzz stream | `tests/contracts/` | Reproducible CI inputs |

### Phase 1: Critical Fixes (P0)

| Task | File(s) | Validation |
|------|---------|------------|
| **P1.1** `SymbolTable` O(1) indexes: add `by_name`, `by_qualified_name`; update `remap_string_ids` (+ **L3.1**: `cold_extras` key remapping + `version` counter) | `crates/tarkik-semantic/src/symbol_table.rs` | `cargo test symbol_table_id_stability` |
| **P1.3** `ParserPool` per-thread parser stack with RAII guards | `crates/tarkik-parser/src/pool.rs` | `cargo test parser_pool_reentrancy` |
| **P1.4** Graph traversal `TraversalScratch` with `visited_gen` epoch | `crates/tarkik-graph/src/graph.rs` + `adjacency.rs` | `cargo test traversal_zero_alloc` |
| **P1.2** Tantivy `RwLock` + two-phase `index_batch_parallel` (+ **L3.3**: `is_fresh` `compare_exchange`) | `crates/tarkik-context/src/search_index.rs` | `cargo test tantivy_parallel_batching` |
| **O5.3** Watcher 100ms debouncer + single Tantivy commit per batch | `crates/tarkik-incremental/src/watcher.rs` | `cargo test watcher_debounce` |
| **D4.1, D4.2** Lock-order audit: release external locks before `StorageEngine` writes (`explorer/src/engine.rs:1701`, `db.rs:450-478`) | `crates/tarkik-explorer/src/engine.rs`, `crates/tarkik-storage/src/db.rs` | `LockOrderTracker` asserts pass in `cargo test` |

### Phase 2: Memory Optimization

| Task | File(s) | Validation |
|------|---------|------------|
| **M2.1** Byte-budgeted AST cache (64 MB, 8–16 active trees) (+ **L3.4**: `FileId` `checked_add` guard) | `crates/tarkik-incremental/src/runtime.rs` | `dhat-rs` heap ≤ budget; `cargo test ast_cache_budget` |
| **M2.3** Remove `symbols` from `CachedFile`; enforce lock order | `crates/tarkik-incremental/src/runtime.rs` | `cargo test symbol_dedup` |
| **M2.2** `StringInterner` epoch compaction (in-place `TarkikGraph::remap_string_ids`) | `crates/tarkik-core/src/interner.rs` + `crates/tarkik-graph/src/graph.rs` | `cargo test interner_compaction` |
| **M2.4** `cold_extras` fallback audit + byte-budgeted LRU | `crates/tarkik-semantic/src/symbol_table.rs` | `cargo test cold_extras_lru` |
| **L3.2** Graph edge `upsert_edge` (replace remove-then-add; preserve confidence per provenance) | `crates/tarkik-graph/src/adjacency.rs` | `cargo test graph_upsert_edge` |

### Phase 3: I/O & Tuning

| Task | File(s) | Validation |
|------|---------|------------|
| **P1.5** `ColdStringTable` load-time UTF-8 validation | `crates/tarkik-core/src/interner.rs` | `cargo test cold_string_utf8` |
| **O5.5** SQLite WAL tuning: `synchronous=NORMAL`, batched commits | `crates/tarkik-storage/src/db.rs` | `cargo test sqlite_wal_tuning` |
| **O5.2** Network mount WAL fallback to `DELETE` journal | `crates/tarkik-storage/src/db.rs` | `cargo test sqlite_network_fallback` |
| **O5.6** `blake3` large-file parallel hashing (`update_rayon`) | `crates/tarkik-filesystem/src/hasher.rs` | `cargo test blake3_parallel` |
| **O5.7** Dedicated Rayon pool for MCP + Explorer (`oneshot` bridge) | `apps/tarkik-mcp/src/server.rs`, `apps/tarkik-explorer/src/server.rs` | `cargo test mcp_rayon_pool` |
| **D4.3** In-process mutex before OS advisory file lock + timeout (`ppr_pack.rs`, `clone_gate.rs`) | `crates/tarkik-context/src/ppr_pack.rs`, `crates/tarkik-analyzer/src/clone_gate.rs` | `cargo test lock_order_file` |
| **D4.4** Explicit `shutdown()` order: `TelemetryRecorder` before `StorageEngine` | `crates/tarkik-core/src/telemetry.rs`, `crates/tarkik-storage/src/db.rs` | `cargo test shutdown_order` |

### Phase 4: UX & Responsiveness

| Task | File(s) | Validation |
|------|---------|------------|
| **O5.7** `ContextBundle` epoch-keyed LRU cache | `crates/tarkik-context/src/builder.rs` | `cargo test context_bundle_cache` |
| **O5.7** Incremental `expand_context` (delta tiers only) | `crates/tarkik-context/src/builder.rs` | `cargo test context_expand` |
| **O5.7** Background PPR pre-computation (top 10% by degree) | `crates/tarkik-context/src/ppr_pack.rs` | `cargo test ppr_precompute` |
| **O5.1** Windows mmap delete retry backoff | `crates/tarkik-core/src/interner.rs` + `crates/tarkik-storage/src/slab.rs` | `cargo test windows_mmap_retry` |
| **O5.4** Cross-OS path normalization (POSIX + case-folding) | `crates/tarkik-filesystem/src/path.rs` + `scanner.rs` | `cargo test path_normalization` |

---

## Part 5: Rollout & Binary Size Guardrails

* **Runtime toggles** (not Cargo features) for risky knobs: `TARKIK_TANTIVY_HEAP_MB`, `TARKIK_AST_CACHE_MB`, `TARKIK_SQLITE_SYNCHRONOUS`, `TARKIK_RAYON_THREADS`.
* **Binary size check** in CI: `SIZE=$(stat -c%s target/release/tarkik); test "$SIZE" -lt 10485760` (fails if release binary ≥ 10 MiB). Keep `cargo bloat --release` as a Phase 0 / debugging tool only.
* **Canary**: internal dogfood on Tarkik repo first (Phase 1–2), then external 10k-file repos (Phase 3–4).
* **Rollback**: override via env vars (e.g., `TARKIK_SQLITE_SYNCHRONOUS=FULL`, `TARKIK_CONTEXT_CACHE=0`, or default fallback values); no rebuild.

---

## Part 6: Remaining Out-of-Scope Items

* Custom chunk-streaming MCP `tools/call` — use `notifications/progress` instead.
* `FileId` generational free list — not needed for tiered targets.
* `O_DIRECT` / `FILE_FLAG_NO_BUFFERING` for blob packs — benchmark shows no win on modern NVMe with OS page cache.
* SIMD UTF-8 validation beyond stdlib — binary budget constraint.
* Compile-time lock-order types — debug RAII stack sufficient for now.

---

*Plan saved to `.kilo/plans/1796901143081-tarkik-performance-optimization-plan-v3.md`*