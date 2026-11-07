# Agent Knowledge & Learnings Log - CodeGraph Engine

This document serves as the persistent memory and institutional knowledge base for agents and developers working on CodeGraph Engine. Every significant architectural pitfall, compiler hurdle, concurrency hazard, or performance discovery must be recorded here.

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
- **Inferred Rule:** All AST traversal in `codegraph-parser` must be iterative with heap-allocated stacks or strictly depth-bounded.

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
- **Inferred Rule:** All SQLite connections in `codegraph-storage` must initialize with WAL mode and appropriate busy timeouts.

