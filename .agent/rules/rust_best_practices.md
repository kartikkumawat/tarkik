# Rust Systems Programming Standards & Best Techniques

These engineering standards govern all Rust development in `codegraph-engine`.

---

## 1. Zero-Cost Abstractions & Memory Discipline

1. **Avoid Excessive Allocations:**
   - Prefer borrowed slices (`&str`, `&[T]`, `&Path`) over owned heap buffers (`String`, `Vec<T>`, `PathBuf`) in function arguments.
   - Use `Cow<'a, str>` when data may or may not require modification or ownership.
   - Use `SmallVec<[T; N]>` for short collections (e.g., function parameters, small dependency lists, direct AST child nodes) to keep them on the stack.
2. **String Interning & Compact IDs:**
   - Never store duplicate `String` names across millions of graph nodes or edges.
   - Assign a compact `SymbolId` (u64) and store strings once in a central symbol table or string interner.
3. **Data-Oriented Layout:**
   - In hot graph traversal paths, favor contiguous arrays of indices over pointer-chasing node structures.
   - Keep struct fields aligned: place larger fields (u64, pointers) before smaller fields (u32, u16, u8) to minimize padding.

---

## 2. Concurrency & Asynchronous Architecture

1. **Tokio vs Rayon Segregation:**
   - **Rayon:** CPU-bound parallelism (Tree-sitter file parsing, BLAKE3 content hashing, graph traversal, search document preparation).
   - **Tokio:** Asynchronous I/O (MCP server communication, network requests, file watchers).
   - **Golden Rule:** Never run CPU-heavy operations directly on Tokio worker threads without `tokio::task::spawn_blocking` or bridging to Rayon.
2. **Bounded Channels for Backpressure:**
   - Use `crossbeam::channel::bounded(capacity)` between pipeline stages:
     `Discovery -> Hash -> Parser -> Semantic -> Graph -> Storage Writer`
   - Never use unbounded channels (`unbounded()`) on untrusted repositories; it can exhaust RAM if disk discovery outpaces AST parsing.
3. **Locking Discipline:**
   - Avoid `std::sync::Mutex` in performance loops; prefer `parking_lot::Mutex` or `parking_lot::RwLock` for reduced memory overhead and zero lock poisoning.
   - Never hold a mutex lock across an `.await` point.

---

## 3. Error Handling Taxonomy

1. **Domain Errors (Libraries & Crates):**
   - Each crate must define its own domain error enum using `thiserror`.
   - Implement clear, actionable error messages with source causality (`#[source]`).
2. **Application & Boundary Errors (CLI / MCP):**
   - Use `anyhow::Result` or `miette` only at application entry points (`apps/codegraph-cli`, `apps/codegraph-mcp`) and top-level MCP request handlers.
3. **Prohibited in Production:**
   - **Never** call `.unwrap()` or `.expect()` in non-test code paths.
   - Use `?` propagation, `ok_or_else()`, or explicit match arms.

---

## 4. Cross-Platform Compatibility (Windows & Linux)

1. **Path Handling:**
   - Use `std::path::Path` and `PathBuf` everywhere; never concatenate file paths with string slashes (`/` or `\`).
   - Canonicalize paths safely and handle Windows extended-length paths (`\\?\`).
2. **Filesystem Quirks:**
   - Account for Windows file-locking semantics (cannot delete or overwrite files while open handles exist).
   - Use atomic rename patterns and retry strategies with backoff when updating database files or search indices.
   - Treat file paths as case-insensitive on Windows and case-sensitive on Linux.

---

## 5. Python FFI & Free-Threaded Concurrency (PEP 703 / Python 3.13+)

In Python 3.13 and beyond, the Global Interpreter Lock (GIL) is **optional** (`free-threaded` build). PyO3 modules must be designed for real multi-core concurrent execution within the Python interpreter:

1. **Free-Threaded Safety Invariants:**
   - **Never rely on the GIL for synchronization.** In free-threaded Python, multiple threads can execute methods on the same `#[pyclass]` concurrently.
   - Any `#[pyclass]` holding mutable state must implement `Send + Sync` and manage interior mutability with `parking_lot::RwLock`, `parking_lot::Mutex`, or atomic primitives.
   - For standard builds with the GIL enabled, call `py.allow_threads(...)` to yield the GIL during CPU-bound tasks (Tree-sitter parsing, graph traversals, Salsa queries).
2. **Modern PyO3 API (`Bound<'py, T>`):**
   - Exclusively use PyO3's modern `Bound<'py, T>` API. Avoid deprecated untyped reference patterns (`&'py PyAny`).
   - Store long-lived Python references as `Py<T>` and rebind safely using `.bind(py)` when accessing.
3. **Asyncio & Tokio Bridge:**
   - Bridge asynchronous Rust operations to Python `asyncio` using `pyo3-async-runtimes::tokio::future_into_py`.
   - Never block the Python event loop thread with synchronous Rust work.
4. **Zero-Copy Serialization:**
   - Do not instantiate millions of tiny Python objects across the FFI boundary. Use chunked Arrow RecordBatches, `PyBuffer` / `memoryview`, or compact JSON streams.
5. **No Panics Across FFI:**
   - A Rust panic unwinding across the Python FFI boundary is undefined behavior or an immediate crash. Convert all Rust errors into `PyResult<T>` via `PyErr`.

---

## 6. Verification Protocol

Before completing any task, run the standard validation suite:
```powershell
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo fmt --check
```

