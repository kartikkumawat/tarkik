# Tarkik Engine Product Backlog

This backlog tracks active priorities and future enhancements surfaced through real-world usage and testing.

---

## Priority 1 — Active Focus: Human Developer Workflow Explorer (Python & Rust)

- [x] **Structured Function Details & Defaults:** Preserve parameter names, types, default parameter values, decorators/attributes, docstrings, and return types across `tarkik-semantic` (`details.rs`) and explorer/query APIs.
- [x] **Call-Site Passed Arguments:** Capture exact positional & keyword arguments passed at call sites (`caller -> callee(arg1, kw=val)`), viewable in both incoming callers and outgoing callees.
- [x] **Conditions & Intra-Function Control Flow:** Extract `if`/`elif`/`else`, `match`/`case`, loops, `try`/`except`, and early returns/`?` paths with line coordinates.
- [x] **Database Schema & SQL Correlation (Python ORMs + SQL DDL + Rust):**
  - Parse SQLAlchemy (`Column`, `mapped_column`, `__tablename__`), Django ORM (`models.Model`), Pydantic `BaseModel`, SQL DDL (`CREATE TABLE`), and SQL queries (`SELECT`/`INSERT`/`UPDATE`/`DELETE`) + `rusqlite`/`sqlx` query patterns.
  - Link queries inside functions to schema models/tables and show expected columns, data types, nullability, defaults, and constraints with explicit `Confirmed`/`Inferred`/`Unresolved` confidence.
- [x] **Root Workflow Entrypoints (`--root-file` / `--main-file`):** Support `--root-file` (alias `--main-file`) CLI flag, automatic entrypoint detection (`main.py`, `main.rs`, routes, CLI commands), and in-browser root file/function switching.
- [x] **Real-Time Rust Web Explorer (`tarkik ui`):** Embedded zero-runtime-dependency Rust HTTP/SSE server wired to `notify` live file watching with interactive GitHub-workflow-style DAG, cursor-anchored zoom/pan, search, collapse/expand, offline HTML snapshot export, and clickable 4-tab developer inspection drawer.

---

## Priority 2 — Ecosystem & Accuracy Expansion (Queued Backlog)

- [ ] **Schema View Kind Filters & Grouping:** Separate Database Tables & ORM Entities (`sql_table`, `sqlalchemy_model`, `django_model`, `sqlmodel`) from API/DTO data models (`pydantic_model`, `rust_struct`, `dataclass`) with kind filter pills in the Schemas tab (surfaced during `codegraph-engine` self-dogfooding where 9 SQLite tables and 82 Rust structs were discovered together).

- [ ] **Additional Languages:** TypeScript / JavaScript and Go adapters in `tarkik-language`.
- [ ] **Optional SCIP Index Import:** Ingest `.scip` indexes (`rust-analyzer`, `scip-python`, `scip-typescript`) to upgrade `Inferred`/`Unresolved` edges to compiler-verified `Confirmed` edges when available.
- [ ] **Expanded Rust ORM / Query Coverage:** Deepen `sqlx::query_as!`, Diesel schema DSL (`table!` macro), and SeaORM entity derivation.
- [ ] **Semantic Vector Search (Optional Hybrid Mode):** Pair Tantivy BM25 lexical search with optional local embeddings for conceptual code queries.
- [ ] **Head-to-Head Benchmark Suite (`benches/`):** Reproducible comparative benchmarks against other open-source code knowledge graph / MCP engines on shared repositories.
- [ ] **Usage-Driven Improvements:** Add bugs, missing patterns, and UI enhancements here whenever testing Tarkik on real repositories surfaces them.

