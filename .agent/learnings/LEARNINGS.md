# Agent Knowledge & Learnings Log - Tarkik Engine

This document serves as the persistent memory and institutional knowledge base for agents and developers working on Tarkik Engine. Every significant architectural pitfall, compiler hurdle, concurrency hazard, or performance discovery must be recorded here.

---

## Log Entry Schema

```markdown
### [YYYY-MM-DD] [SUBSYSTEM] Short Descriptive Title
- **Problem:** What was observed or attempted.
- **Root Cause:** Why the compiler rejected it, why performance degraded, or why a bug occurred.
- **Solution & Idiom:** The idiomatic Rust solution or architectural fix.
- **Inferred Rule:** The lasting engineering rule to enforce going forward.
```

---

## Core Project Learnings & Architectural Traps

### [2026-11-07] [PARSER] Tree-sitter AST Recursion Limits on Untrusted Files
- **Problem:** Deeply nested code constructs (e.g. 5,000 nested parentheses or binary expressions) cause stack overflow crashes during recursive AST node traversal.
- **Root Cause:** Tree-sitter's C runtime constructs the tree, but recursive Rust visitor patterns allocate stack frames linearly with depth. On Windows/Linux, standard thread stacks (1MB - 2MB) exhaust quickly.
- **Solution & Idiom:** Avoid naive recursion when visiting AST nodes. Use an iterative traversal loop backed by an explicit heap-allocated `Vec<Node<'tree>>` or enforce an explicit `recursion_depth <= 256` guard counter that aborts gracefully.
- **Inferred Rule:** All AST traversal in `tarkik-parser` must be iterative with heap-allocated stacks or strictly depth-bounded.

---

### [2026-11-07] [INCREMENTAL] Salsa Query Purity & Non-Deterministic Hashing
- **Problem:** Salsa incremental query cache failed to invalidate properly or caused false cache invalidations across runs.
- **Root Cause:** A query function read local filesystem metadata or relied on non-deterministic hash map iteration order (`std::collections::HashMap`).
- **Solution & Idiom:** Queries must be 100% pure functions depending strictly on Salsa inputs. Input files must be identified by canonical `FileId` and BLAKE3 content hash. For collections inside queries, use sorted vectors or `indexmap::IndexMap` / `BTreeMap` to ensure determinism.
- **Inferred Rule:** Salsa queries must never perform side-effects, read external clocks, or use non-deterministic iteration order.

---

### [2026-11-07] [CONCURRENCY] Mixing Rayon Work-Stealing with Tokio Async Runtimes
- **Problem:** Worker threads deadlocked or HTTP/MCP responsiveness ground to a halt under indexing load.
- **Root Cause:** CPU-bound parallel iterators (`rayon::par_iter()`) were called directly from inside a Tokio async task, blocking the Tokio event loop thread and starving async I/O dispatch.
- **Solution & Idiom:** Segregate CPU and I/O runtimes. When an async handler needs CPU-intensive graph processing or AST parsing, invoke it via `tokio::task::spawn_blocking(move || { rayon::ThreadPool::install(...) })`.
- **Inferred Rule:** Never invoke Rayon or long-running CPU loops on a Tokio async worker thread without `spawn_blocking`.

---

### [2026-11-07] [GRAPH] Petgraph Node Deletions & StableGraph Indices
- **Problem:** After an incremental file edit, graph traversal accessed incorrect nodes or panicked with out-of-bounds `NodeIndex`.
- **Root Cause:** Standard `petgraph::graph::Graph` uses swap-remove for node deletions, which renumbers existing node indices to fill the gap.
- **Solution & Idiom:** Use `petgraph::stable_graph::StableGraph` when incremental node addition and removal occur, because `StableGraph` preserves node indices upon deletion, or maintain a secondary mapping from `SymbolId (u64)` to `NodeIndex`.
- **Inferred Rule:** Any dynamic, incremental graph modification must use `StableGraph` or manage stable `SymbolId` indirection.

---

### [2026-11-07] [SEARCH] Tantivy Index Writer Single-Lock on Windows
- **Problem:** Parallel index updates threw file lock errors on Windows during search index compaction or commits.
- **Root Cause:** Tantivy enforces a single-writer policy with an exclusive filesystem directory lock. On Windows, file locking is mandatory and file descriptors held open by reader handles prevent renaming segment files.
- **Solution & Idiom:** Dedicated single-thread writer channel (`IndexWriterManager`). Readers use reloadable `IndexReader` with searcher pools.
- **Inferred Rule:** All Tantivy writes must route through a centralized, single-threaded writer actor.

---

### [2026-11-07] [FFI] PyO3 GIL Release vs Free-Threaded Python 3.13+ (PEP 703)
- **Problem:** Code written assuming the GIL serializes execution experienced data races when tested against Python 3.13 free-threaded builds (`python3.13t` / `--disable-gil`).
- **Root Cause:** In legacy Python, the GIL serialized calls into Rust extensions if `#[pyclass]` had interior mutability. In free-threaded Python, multiple Python OS threads can invoke methods on the same `#[pyclass]` simultaneously on separate CPU cores without GIL synchronization.
- **Solution & Idiom:** Never rely on the GIL for Rust data structure synchronization. All `#[pyclass]` types must implement `Send + Sync` and synchronize internal state with `parking_lot::RwLock` or atomics. Continue calling `py.allow_threads` for CPU-bound tasks: in standard Python it releases the GIL, and in free-threaded Python it remains a safe cooperative yield.
- **Inferred Rule:** All PyO3 exposed classes must be `Send + Sync` with interior mutability explicitly synchronized using `parking_lot`.

---

### [2026-11-07] [PYTHON] Modern PyO3 Bound<'py, T> API & Free-Threading Reference Counting
- **Problem:** Compiler deprecation warnings and lifetime ambiguities when upgrading PyO3 to 0.22+ for Python 3.13 compatibility.
- **Root Cause:** Legacy PyO3 used untyped `&'py PyAny` and `Python<'py>` tokens, which do not track ownership or free-threaded reference counting nuances (such as mimalloc/biased reference counting in Python 3.13).
- **Solution & Idiom:** Migrate entirely to `Bound<'py, T>`. Use `Py<T>` for long-term heap storage across calls, and call `.bind(py)` to obtain a scoped `Bound<'py, T>` when interacting with the Python runtime.
- **Inferred Rule:** Exclusively use PyO3's `Bound<'py, T>` smart pointer model; never use deprecated `&'py PyAny` references.

---

### [2026-11-07] [PYTHON] Bridging Tokio Futures to Python asyncio without Event-Loop Deadlocks
- **Problem:** Calling an asynchronous Rust function from a Python `async def` coroutine blocked Python's `asyncio` event loop.
- **Root Cause:** Attempting to block on Tokio futures using `tokio::runtime::Runtime::block_on` inside a Python thread freezes the thread running the `asyncio` event loop.
- **Solution & Idiom:** Use `pyo3-async-runtimes::tokio::future_into_py(py, async move { ... })`. This launches the Rust future on Tokio's multi-threaded runtime and resolves a Python `asyncio.Future` non-blockingly.
- **Inferred Rule:** Always use `pyo3-async-runtimes` to bridge Tokio futures into Python `asyncio`.

---

### [2026-11-07] [STORAGE] SQLite WAL Concurrency & Windows File Handles
- **Problem:** SQLite `database is locked (busy)` errors occurred during parallel reads and writes.
- **Root Cause:** Default journal mode (DELETE) locks the entire database file during writes.
- **Solution & Idiom:** Execute `PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 5000;` on connection setup. WAL mode allows concurrent readers alongside a single writer.
- **Inferred Rule:** All SQLite connections in `tarkik-storage` must initialize with WAL mode and appropriate busy timeouts.

---

### [2026-11-08] [PARSER] Tree-sitter Incremental Parsing Requires InputEdit on Byte Length Changes
- **Problem:** Re-parsing modified code with `parser.parse(new_code, Some(&old_tree))` produced truncated identifier names (e.g., `"compute_tot"` instead of `"compute_total"`).
- **Root Cause:** When an `old_tree` is provided without prior modification, Tree-sitter assumes all node byte offsets in the old tree remain valid. If the edit altered token byte lengths, Tree-sitter reuses cached CST nodes with the old byte lengths, slicing corrupted substrings.
- **Solution & Idiom:** Always apply `old_tree.edit(&InputEdit { start_byte, old_end_byte, new_end_byte, start_position, old_end_position, new_end_position })` before passing `Some(&old_tree)` to `parser.parse(...)`. When incremental range deltas are unavailable, pass `None` to force a clean, safe re-parse.
- **Inferred Rule:** Never pass an un-edited `old_tree` to `parse_incremental` when source code offsets have shifted.

---

### [2026-11-08] [PARSER] Thread-Safe Multi-Core AST Parsing via ParserPool
- **Problem:** `tree_sitter::Parser` is not thread-safe (`!Sync`) and allocating a new parser per file in Rayon work-stealing loops causes redundant C memory allocations.
- **Root Cause:** Tree-sitter's internal C state requires thread-exclusive access and non-trivial allocation overhead per parser instance.
- **Solution & Idiom:** Wrap parsers in a language-indexed `ParserPool` using `parking_lot::Mutex<Vec<TarkikParser>>`. Worker threads checkout a warm parser in $O(1)$ and return it after AST construction.
- **Inferred Rule:** Always use `ParserPool::with_parser` or thread-local storage for parallel AST parsing.

---

### [2026-11-13] [EXPLORER] Pure Function-to-Function Execution Graphs vs File-Level Module Proxies
- **Problem:** Visual workflow DAGs cluttered with synthetic `file.py (Module)` intermediate boxes obscured real function execution, broke click-to-inspect parameters/conditions, and failed to reveal exact branching logic.
- **Root Cause:** Cross-file router imports were mapped to proxy module nodes rather than connecting callers directly to exported route handlers and downstream callable functions.
- **Solution & Idiom:** Eliminate intermediate module nodes during cross-file router traversal. Connect caller entrypoints directly to route handlers via `MOUNTS_ROUTE` and `CALLS`. Track AST branch conditions (`if <cond>`, `else`, `case <pat>`, `match <pat>`, `try/except`) on call sites to annotate connectors with exact execution guards. Correlate Pydantic models and field validators (`@field_validator`, `#[validate(...)]`) directly to function signatures via `VALIDATES_WITH`.
- **Inferred Rule:** Execution workflow graphs must strictly map Function -> Function -> Data/Validator contracts. Never insert synthetic file/module filler nodes between call sites. Automated entrypoint scoring must discover root functions (`main`, `create_app`, routes) without requiring hardcoded CLI flags.

---

### [2026-11-16] [EXPLORER] BFS Level-Order Queue Invalidation in Memoized Subgraphs
- **Problem:** Attempting to cache and splice intermediate subtrees during a breadth-first search (BFS) queue traversal caused missing downstream descendants (e.g., node count dropped from 7 on cold run to 4 on warm run).
- **Root Cause:** Breadth-first search traverses in level-order, meaning children at layer $L+1$ are discovered immediately, but their children ($L+2$) and descendants are queued and expanded across later iterations. Splicing a sub-slice captured only immediate children, omitting queued descendants when `continue` bypassed queue pushes.
- **Solution & Idiom:** Memoize computed DAG responses at the request level (`WorkflowCacheMap` keyed by `(root_file, root_symbol_id, depth, include_db, include_unresolved, scope)`), or structure subgraph dynamic programming around post-order depth-first traversal (DFS) where subtrees are fully evaluated before returning up the call stack.
- **Inferred Rule:** In level-order BFS traversals, never attempt partial sub-slice caching with early loop termination; memoize either complete query responses or fully materialized post-order DAG subtrees.

---

### [2026-11-17] [MEMORY & PERFORMANCE] Ephemeral AST Pruning and Lazy Source Loading
- **Problem:** `tarkik-cli` and `tarkik ui` startup time spiked to 10+ seconds and memory exceeded 5-6 GB on large repositories.
- **Root Cause:**
  1. Permanent Source Retention: `CachedExplorerFile` retained `content: Arc<str>` (full source text of every single file) in memory indefinitely.
  2. ScopeTree & Reference Accumulation: `SemanticFileSummary` held `scope_tree: ScopeTree` (with complete AST lexical scopes) and `references: Vec<Reference>` across thousands of files simultaneously even after graph edges were ingested into `TarkikGraph`.
  3. Unbounded Parse Concurrency: Rayon `par_iter()` launched on all machine threads (e.g., 16-32), concurrently reading and parsing 32 large files into RAM at once, causing massive allocation spikes.
  4. HashMap Thrashing: Maps in `ExplorerStore` initialized with default small capacities, causing repeated reallocation and re-hashing across tens of thousands of symbols.
- **Solution & Idiom:**
  1. Lazy On-Demand Source: Drop `content: Arc<str>` from `CachedExplorerFile`; store `abs_path: PathBuf` and re-read source lazily on demand when a user clicks a node in the UI.
  2. Ephemeral AST Pruning: Drop `sem.scope_tree = Default::default()` and `sem.references = Vec::new()` as soon as graph edges are ingested into `TarkikGraph` while preserving lean `symbols: Vec<SymbolSpan>` for search/discovery.
  3. Bounded Parse Pool: Cap file ingestion to 4 worker threads (`rayon::ThreadPoolBuilder::new().num_threads(4)`), keeping concurrent memory buffers strictly bounded.
  4. Pre-Allocated Maps: Pre-size all store HashMaps using `HashMap::with_capacity(n_files)` and estimated symbol counts.
- **Inferred Rule:** Never hold raw source strings or AST scope trees in permanent resident memory. Once graph nodes and edges are ingested, prune all ephemeral AST allocations. Keep resident state lean and fetch source text lazily from disk on demand.

---

### [2026-11-18] [EXPLORER] Browser UI Freezes on Integrated Intel HD 4600 Graphics
- **Problem:** Opening the interactive workflow explorer on an Intel Core i7-4600U laptop with Intel HD Graphics 4600 caused progressive system-wide freezing, eventually requiring a hard power-off.
- **Root Cause:** 
  1. CSS `backdrop-filter: blur(2px)` on all workflow cards forced software compositing in Chrome/Edge, overwhelming the shared CPU-GPU memory bus.
  2. SVG `filter: drop-shadow()` combined with continuous `@keyframes criticalDash` stroke animation caused continuous 60fps repaints across the entire SVG canvas.
  3. Panning handlers repeatedly queried `getBoundingClientRect()`, forcing synchronous layout reflows on every frame.
  4. Node virtualization existed, but edges were rendered in full without culling.
- **Solution & Idiom:** 
  1. Stripped blur filters and drop-shadows; switched to static CSS borders and subtle box-shadows.
  2. Replaced continuous SVG animations with static distinct stroke styles (e.g. dashed gold).
  3. Cached viewport bounds on resize instead of querying in RAF/pan handlers.
  4. Implemented edge virtualization by indexing edges by node ID and only rendering edges connected to visible nodes.
- **Inferred Rule:** Always test interactive visualizations without GPU filters and profile DOM reflow counts.

---

### [2026-12-26] Release Signing Secrets vs. Variables & Mandatory Key Rotation Boundaries
- **Issue:** Releases `v0.2.0` and `v0.2.1` shipped without `SHA256SUMS.txt.sig`, breaking `tarkik update --yes` with HTTP 404.
- **Root Cause:** `TARKIK_MINISIGN_SECRET_KEY` and `TARKIK_MINISIGN_KEY_PASSWORD` were stored in GitHub Actions **Variables** (plaintext) instead of **Secrets**. Because `release.yml` reads `secrets.*` and previously warned + exited `0`, signing was silently skipped.
- **Inferred Rules:**
  1. Never store private keys or passphrases in GitHub Actions Variables, git repos, docs, or chat logs—always use Actions Secrets and verify via `gh secret list` vs. `gh variable list` before tagging.
  2. Always **fail closed** (`exit 1`) in `release.yml` when `TARKIK_MINISIGN_SECRET_KEY` is missing on tagged releases.
  3. Never bypass Ed25519 signature verification in `installer.rs` (even with `--force`). Rotating `RELEASE_PUBKEY` intentionally prevents older binaries from auto-updating across the rotation boundary; document the one-time manual upgrade in release notes.

### [2026-12-26] MCP Stdio BOM, 2025-11-25 Error Split & E2E Contract Alignment
- **Issues:** First `initialize` request over Windows pipes failed with `-32700`; tool validation was incomplete; `tier2_boundary_corner_cases.rs` broke in CI after tightening MCP error handling.
- **Root Causes:**
  1. Rust's `str::trim()` does not strip `\u{feff}` (UTF-8 BOM) prepended on the first line by some Windows/PowerShell pipe encoders.
  2. Tool errors conflated protocol-level errors (unknown tools, malformed `tools/call`) with tool-level errors (schema validation / execution failures).
  3. Old E2E tests in `tier2_boundary_corner_cases.rs` asserted the pre-fix lenient behavior.
- **Inferred Rules:**
  1. Strip leading `\u{feff}` only on line 1 of the stdio stream (sync and async loops).
  2. Enforce MCP 2025-11-25 error classification: `-32700` parse error, `-32600` invalid request/batch array, `-32601` unknown method, `-32602` unknown tool or malformed `tools/call` (preserving `id`), and `CallToolResult.isError = true` for input-schema validation, business-logic, and execution failures.
  3. Drive validation from a reusable JSON Schema validator over each tool's declared `input_schema`, emit typed `structuredContent` alongside `content[].text`, and update `tests/e2e/tests/tier2_boundary_corner_cases.rs` in the same change whenever protocol behavior tightens.
  4. See full checklist in [docs/guides/release_and_security_runbook.md](../../docs/guides/release_and_security_runbook.md).






