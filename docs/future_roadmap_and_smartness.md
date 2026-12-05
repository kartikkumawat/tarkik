# Tarkik Engine — Future Advancement & Smartness Roadmap

This document outlines the next evolution of **Tarkik Engine** beyond `v0.2.0`, grounded in real-world benchmark telemetry (`fastapi`, `tokio`, `vite`, `django`) and designed around Tarkik's 6 core principles: **offline-first, revision-aware, incremental, rebuildable, confidence-tagged, and token-efficient**.

---

## 1. Performance & Memory Smartness (Measured Bottlenecks)

Real-world benchmarks on `django` (`2,941` files, `532,673` LOC, `44,236` symbols, `99,071` edges) showed:
- **Phase 5 (SQLite WAL)** accounts for **`1.97s` of `3.57s` (~55–57%)** of cold-scan latency.
- **Peak RSS** reaches **`315.3 MiB`** (`471 MiB` purged across `1.1k` `mimalloc` arena purges).
- **`tarkik audit`** (`6.3s–7.7s` on `django`) re-parses files instead of reusing a fresh `.tarkik/tarkik.db`.

### Planned Improvements
1. **Batch-Streaming Phase 5 & Deferred FTS5 Sync:**
   - Stream symbol/edge inserts directly from worker arenas into SQLite `WITHOUT ROWID` / batched prepared statements and rebuild `symbols_fts` in a single post-insert pass on cold scans (eliminating per-row trigger overhead).
   - Target: cut `django` Phase 5 from `~2.0s` to `<0.6s` and reduce transient peak RSS below `180 MiB`.
2. **DB-Backed Incremental `tarkik audit`:**
   - Reuse BLAKE3 file hashes and cached AST/symbol metadata from `.tarkik/tarkik.db` when `--persist` index is current, running rules only on changed files.
3. **Polyglot Monorepo Coverage (`vite` / TS / JS / Go):**
   - Support `--auto-lang` (with Minisign-verified lazy grammar fetch) or optional bundled TS/JS/Go feature profiles so TypeScript/JavaScript monorepos are parsed out of the box.

---

## 2. Deeper Semantic & Cross-Boundary Smartness

1. **Cross-Language & RPC Contract Edges:**
   - **HTTP / OpenAPI / Router Linking:** Automatically connect frontend `fetch` / `axios` / client SDK calls to backend `FastAPI`, `Django`, `Axum`, and `Actix` route handlers via `CALLS_HTTP` edges.
   - **FFI & PyO3 Boundary Edges:** Link Python callers directly to Rust `#[pyfunction]` / `#[pymethods]` implementations across mixed Rust+Python repositories.
2. **ORM-Aware `SQL-05` & N+1 Detection:**
   - Extend `tarkik-analyzer` beyond raw SQL strings to recognize ORM patterns inside loops (e.g., Django `QuerySet` lazy evaluation / `.get()` / `.filter()` in `for` loops, SQLAlchemy `session.query`, Rust `sqlx` / `diesel` calls) using `SoaCsrGraph` 1-hop/2-hop traversal.
3. **Framework-Aware Dynamic Dispatch Resolvers (Zero-SCIP Fast Path):**
   - Add deterministic static resolvers for common dynamic patterns (`FastAPI` `Depends(...)`, `Django` `urlpatterns` & signals, Rust trait-impl / Tower middleware chains) to shrink `DYNAMIC_UNKNOWN` blind spots without requiring a full compiler SCIP dump.
4. **Multi-Repo Federation:**
   - Mount multiple `.tarkik/tarkik.db` / `SoaCsrGraph` `mmap` slabs read-only in a workspace federation so `impact` and `get_call_graph` trace cross-service calls across microservices.

---

## 3. Agentic Intelligence & Self-Verifying Workflows

1. **Runtime Trace Edge Promotion (`EdgeProvenance::RuntimeObserved`):**
   - Extend `tarkik diagnose-trace` with `--ingest` to promote `Inferred` or `Unresolved` dynamic dispatch edges to `RuntimeObserved` when observed in profiler, `pytest`, or `cargo test` execution traces.
2. **Churn-Weighted Risk & Regression Predictor:**
   - Combine SQLite `co_changes` git history, `SoaCsrGraph` fan-in/SCC centrality, and `EdgeProvenance` confidence in `tarkik review-pack` and `verify_diff` to rank hidden coupling risks and missing co-changed tests.
3. **Auto-Scoped `.tarkik/spec.toml` Generation:**
   - Add `tarkik impact <target> --emit-spec` to generate a minimal task-scoped `.tarkik/spec.toml` (`allowed_paths` + minimal `acceptance_checks`) automatically from the blast radius before an AI agent begins editing.
4. **Deterministic Fix Recipes (`tarkik audit --fix-plan`):**
   - Emit structured, line-hash-anchored patch suggestions for mechanical `OPT`, `SQL`, and `SEC` findings so agents can apply them safely via `edit_lines` without whole-file rewrites.
5. **Architecture Drift & Layer-Boundary Rules:**
   - Declarative layer rules in `.tarkik/spec.toml` (e.g., `forbid_edges: ["ui -> storage", "domain -> infra"]`) checked incrementally on every `verify_diff` and CI run.
