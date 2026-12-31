---
name: tarkik
description: Comprehensive architecture, engineering standards, and technical workflow skill for Tarkik Engine. Use whenever designing, implementing, refactoring, or optimizing Rust crates, Tree-sitter parsers, Salsa incremental queries, Petgraph graphs, Tantivy search indices, PyO3 bindings, or MCP tools for Tarkik Engine.
---

# Tarkik Engine: Core Architecture & Engineering Skill

This skill equips the agent with deep architectural understanding, idiomatic Rust systems programming patterns, and engineering procedures for **Tarkik Engine**.

Reference documentation:
- Architecture Specification: [code_flow.md](docs/code_flow.md)
- Technical Design & Library Integration: [code_flow_tech.md](docs/code_flow_tech.md)

---

## 1. The 6 Core Architecture Principles

Every design, implementation, and code change must comply with these six inviolable principles:

1. **Source Code is Authoritative:** Summaries, AST caches, and graph nodes must never replace original source files.
2. **Analysis Must Be Revision-Aware:** Every graph node, edge, and context response must be linked to its source code revision (Git commit / content hash).
3. **Analysis Must Be Incremental:** A function modification must only recompute affected components; whole-repository rescanning is strictly prohibited for edits.
4. **Derived Data Must Be Rebuildable:** AST caches, Tantivy indices, and graph representations are derived data that can be purged and rebuilt deterministically.
5. **Unknown Information Remains Unknown:** Never synthesize or guess relationships that static analysis cannot verify. Use confidence tags: `confirmed`, `inferred`, or `unresolved`.
6. **Context Must Be Progressive:** Context retrieval for AI must be layered across 5 levels to minimize token consumption.

---

## 2. The 5-Level Context Representation Schema

When constructing data structures, serialization formats, or MCP tools, adhere to the 5 context levels:

```
Level 1: Project Context
  └── Overall architecture, entry points, frameworks, workflows, external services.
Level 2: Module & File Context
  └── File hierarchies, imports, exports, module-level symbols, responsibility summaries.
Level 3: Symbol Context (Functions, Types, Classes)
  └── Signatures, parameters, return types, docstrings, variable definitions, error paths.
Level 4: Relationship Context (CFG, DFG, Call Graph)
  └── Directed edges: CALLS, IMPORTS, INHERITS, READS_FROM, WRITES_TO, ROUTES_TO, TESTED_BY.
Level 5: Evidence & Source Code
  └── Exact line-bounded source snippets, content hashes, confidence scores, AST ranges.
```

---

## 3. Workspace Crate Architecture

The planned project structure consists of specialized, decoupled crates under `crates/` and executables under `apps/`:

```
tarkik/
├── Cargo.toml
├── crates/
│   ├── tarkik-core/        # Fundamental types (SymbolId, Span, Confidence, ContextLevel)
│   ├── tarkik-filesystem/  # Discovery (ignore crate), path canonicalization, file watchers
│   ├── tarkik-search/      # Tantivy search index + ripgrep grep-searcher integration
│   ├── tarkik-parser/      # Tree-sitter runtime integration and AST abstractions
│   ├── tarkik-language/    # Language grammars (Rust, Python, JS/TS, Go, Java)
│   ├── tarkik-semantic/    # Scope trees, symbol resolution, type inferencing
│   ├── tarkik-incremental/ # Salsa database & memoized query definitions
│   ├── tarkik-control-flow/# CFG construction (branching, loops, returns, exceptions)
│   ├── tarkik-data-flow/   # DFG construction (def-use chains, variable mutations)
│   ├── tarkik-graph/       # Graph representations (petgraph + compact adjacency)
│   ├── tarkik-dependency/  # Dependency resolution across packages and modules
│   ├── tarkik-history/     # Revision tracking, graph deltas, Git commit alignment
│   ├── tarkik-storage/     # rusqlite metadata persistence, zstd compression, BLAKE3
│   ├── tarkik-impact/      # Change impact analysis & affected component reachability
│   ├── tarkik-context/     # Context builder, token budget management, ranking
│   ├── tarkik-runtime/     # Worker pools, crossbeam pipeline scheduling
│   └── tarkik-python/      # PyO3 bindings & Maturin packaging
└── apps/
    ├── tarkik-cli/         # Developer command-line interface
    ├── tarkik-mcp/         # Model Context Protocol (MCP) server for AI assistants
    └── tarkik-server/      # Standalone background daemon / HTTP service
```

---

## 4. Technology Stack & Integration Patterns

### 4.1 Tree-sitter (Parsing)
- Use `tree_sitter::Parser` per worker thread (parsers are not thread-safe).
- Support incremental parsing by feeding previous `Tree` and `InputEdit` on edits.
- Guard against recursive stack overflow on adversarial inputs: limit traversal depth or use an explicit heap stack.

### 4.2 Salsa (Incremental Computation)
- Queries must be **pure functions** of their inputs.
- Never read filesystem, system time, or global mutable state inside a Salsa query.
- Use `salsa::input` for file content hashes and AST tokens.
- Keep query keys small and interned (`SymbolId`, `FileId`).

### 4.3 Graph Processing & Memory Locality
- Initial implementation uses `petgraph::graph::DiGraph` or `StableGraph`.
- For large codebases, migrate to compact representation:
  ```rust
  pub type SymbolId = u64;
  
  #[repr(u8)]
  #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
  pub enum RelationshipKind {
      Calls = 0,
      Imports = 1,
      Inherits = 2,
      ReadsFrom = 3,
      WritesTo = 4,
      DependsOn = 5,
      RoutesTo = 6,
      TestedBy = 7,
  }
  ```
- Store strings in a dedicated string interner or symbol table, not inside graph nodes/edges.

### 4.4 Concurrency: Rayon vs Tokio
- **Rule:** Never execute CPU-heavy AST parsing, BLAKE3 hashing, or graph traversal directly on a Tokio async task thread.
- Use `tokio::task::spawn_blocking` to offload work to a worker thread or dispatch to `rayon::par_iter()`.
- Use `crossbeam::channel::bounded` for backpressure between processing pipeline stages:
  `Discovery -> Hash -> Parser -> Semantic -> Graph -> Storage Writer`

### 4.5 Tantivy (Full-Text & Symbol Search)
- Fields: `symbol_name` (exact), `qualified_name`, `description` (BM25), `file_path`, `docstring`, `code_tokens`.
- Maintain a single writer with dedicated commit intervals to prevent write-lock contention.
- On Windows, ensure directory handles are properly closed during index compaction.

### 4.6 Storage (SQLite & Zstandard)
- SQLite (`rusqlite`): configure WAL mode (`journal_mode=WAL`), `synchronous=NORMAL`, and busy timeout (5000ms).
- Zstandard (`zstd`): compress historical graph snapshots and delta diffs; never compress small individual database records.
- BLAKE3: compute 256-bit hashes of file contents for deduplication and cache keys.

### 4.7 Python & PyO3 Integration (Python 3.13+ & Free-Threaded / Optional GIL)
Tarkik exposes high-performance native Rust intelligence to Python via `tarkik-python` (Maturin + PyO3 0.22+).

1. **Free-Threaded CPython (PEP 703 / Python 3.13+):**
   - In Python 3.13+, the Global Interpreter Lock (GIL) is **optional** (`python3.13t` / `--disable-gil`).
   - **Critical Architecture Shift:** Python threads can now call Rust `#[pymethods]` **truly simultaneously** on separate OS cores on the exact same Python object!
   - Never rely on the GIL to provide thread synchronization. Every `#[pyclass]` that holds mutable internal state MUST be `Send + Sync` and synchronize internal state using `parking_lot::RwLock`, `parking_lot::Mutex`, or lock-free atomics.
   - For standard GIL builds, always call `py.allow_threads(...)` before entering Rayon parallelism, Salsa queries, or disk I/O. In free-threaded builds, `allow_threads` continues to function safely as a no-op/cooperative yield.

2. **Modern PyO3 `Bound<'py, T>` API:**
   - Always use the modern `Bound<'py, T>` smart pointer pattern (PyO3 0.21+ / 0.22+); do not use deprecated `&'py PyAny` or `&'py PyCell<T>` references.
   - Store persistent Python objects in Rust structs as `Py<T>` and re-bind them with `.bind(py)` or `.bind_borrowed(py)`.

3. **Asynchronous Python & Tokio Interop (`pyo3-async-runtimes`):**
   - Provide non-blocking `async def` methods in Python by bridging Tokio futures to Python `asyncio.Future` via `pyo3-async-runtimes::tokio::future_into_py`.
   - Never block Python's `asyncio` event loop thread with synchronous Rust work.

4. **Zero-Copy Data Exchange & Serialization:**
   - Avoid converting hundreds of thousands of individual graph nodes/edges into individual Python heap objects.
   - Expose bulk query and context results via Python `memoryview` / `PyBuffer`, Arrow RecordBatches, or compact JSON strings (`serde_json::to_string`) decoded directly in Python.

5. **Type Safety & Python Developer Experience:**
   - Generate complete, PEP 561-compliant `.pyi` type stub files with modern Python type hints (PEP 695 generics, `typing.Self`, `TypedDict`, `Literal`).
   - Provide ergonomic Python SDK classes (`tarkik.Tarkik`, `tarkik.ContextBundle`, `tarkik.GraphView`).

---

## 5. Development Workflows & Validation

When writing or changing code for Tarkik Engine:
1. Verify crate boundaries: ensure no circular dependencies between crates.
2. Ensure zero warnings:
   ```powershell
   cargo check --workspace --all-targets
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
3. Check memory safety: all `unsafe` blocks must contain a `// SAFETY:` rationale.
4. Record non-obvious engineering patterns in `.agent/learnings/LEARNINGS.md`.

---

## 6. Release Integrity, Security & MCP Contract Rules

Always follow [docs/guides/release_and_security_runbook.md](docs/guides/release_and_security_runbook.md) before cutting releases or changing `tarkik-mcp` / `tarkik update`:

- **Secrets hygiene:** Store `TARKIK_MINISIGN_SECRET_KEY` and `TARKIK_MINISIGN_KEY_PASSWORD` strictly in **GitHub Actions Secrets** (never Variables, code, docs, or chat). Always verify with `gh secret list` and `gh variable list` before tagging.
- **Fail-closed releases & updater:** `release.yml` must fail (`exit 1`) if signing secrets are missing. `tarkik update` must always require valid Ed25519 signatures (`--force` never bypasses verification). Avoid unnecessary key rotations; if rotated, document the one-time manual upgrade for older binaries.
- **MCP 2025-11-25 contract:**
  - Strip leading `\u{feff}` UTF-8 BOM only on line 1 of the stdio stream (sync & async).
  - Return JSON-RPC `-32700` (parse error), `-32600` (invalid request/batch array), `-32601` (unknown method), `-32602` (unknown tool / malformed `tools/call`, preserving `id`).
  - Return `CallToolResult.isError = true` for input-schema validation failures (via the reusable JSON Schema validator), business-logic errors, and execution errors.
  - Emit typed `structuredContent` alongside backwards-compatible `content[].text` in `CallToolResult::json`.
- **Keep E2E tests & docs aligned:** Update `tests/e2e/tests/tier2_boundary_corner_cases.rs`, `README.md` tool counts, and `docs/guides/` in the same change whenever CLI or MCP contracts change.

---

## 7. Release Notes, Changelog & Discussions Policy

Whenever implementing notable features, fixes, performance work, or cutting a release:

1. **Maintain `CHANGELOG.md`:** Add user-facing bullets under `## [Unreleased]` (`Added`, `Fixed`, `Changed`, `Performance`, `Security`, `CI & Release Automation`). When cutting `vX.Y.Z`, rename `[Unreleased]` to `[X.Y.Z] - YYYY-MM-DD` and add a fresh empty `## [Unreleased]` header above it.
2. **Label PRs to match `.github/release.yml`:** GitHub's `generate_release_notes: true` builds release notes from **merged PR titles, numbers, and labels** (not issue comments or direct commits). Apply the right label (`bug`, `enhancement`, `language-support`, `performance`, `security`, `documentation`, `ci`, `dependencies`) before merging.
3. **Sync versions & docs:** Keep `Cargo.toml`, `Cargo.lock`, `pyproject.toml`, `crates/tarkik-python/pyproject.toml`, `README.md`, and `docs/guides/standalone_executable_guide.md` on the exact same version. Update `capability/support.toml` conservatively only with real passing `test_ids` and commit SHA.
4. **Automated release announcements:** `.github/workflows/release.yml` uses `discussions: write` and `discussion_category_name: "Announcements"` on `softprops/action-gh-release@v3` so every tagged release automatically publishes its categorized release notes to **GitHub Discussions → Announcements**.
5. **Multilingual READMEs (`docs/i18n/`):** `README.md` (English) is authoritative. On major releases or breaking CLI/install changes, sync the translated READMEs (`zh-CN`, `es`, `hi`, `ar`, `pt-BR`, `fr`, `ja`) per `docs/i18n/LOCALIZATION.md`.



