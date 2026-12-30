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
- [x] **High-Performance Compiler Setup & PGO Pipeline:** Root `Cargo.toml` aggressive profiles (`[profile.release]` with Fat LTO, `codegen-units = 1`, `panic = "abort"`, and `strip = "symbols"` reducing binary size to 11MB; `[profile.release-unwind]` for PyO3 FFI) and automated 5-phase Profile-Guided Optimization (PGO) pipeline in `scripts/pgo_build.sh` boosting throughput to **214,709 lines/sec** (+79.9%).
- [x] **Deep Static Code & Memory Analysis Engine (`tarkik-analyzer`):** 12 static optimization rules detecting loop allocations, excessive cloning, primitive heap boxing, bounds check overhead, repeated calculations, pass-by-value copies, pointer indirection, dynamic dispatch, lock contention, memory leaks, SCC recursion, and monomorphization overhead. Integrated via `tarkik audit` and Python SDK `audit_code_quality()`.
- [x] **Linux Native Python 3.11 & 3.14 (Free-Threaded PEP 703) Validation:** Verified multi-threaded concurrent execution across native Linux runtimes with sub-millisecond BM25 symbol search (0.27ms) and 100% test pass rate across 15 crates.

---

## Priority 2 — Ecosystem & Accuracy Expansion (Queued Backlog)

- [ ] **Schema View Kind Filters & Grouping:** Separate Database Tables & ORM Entities (`sql_table`, `sqlalchemy_model`, `django_model`, `sqlmodel`) from API/DTO data models (`pydantic_model`, `rust_struct`, `dataclass`) with kind filter pills in the Schemas tab (surfaced during `codegraph-engine` self-dogfooding where 9 SQLite tables and 82 Rust structs were discovered together).

- [ ] **Additional Languages:** TypeScript / JavaScript and Go adapters in `tarkik-language`.
- [ ] **Optional SCIP Index Import:** Ingest `.scip` indexes (`rust-analyzer`, `scip-python`, `scip-typescript`) to upgrade `Inferred`/`Unresolved` edges to compiler-verified `Confirmed` edges when available.
- [ ] **Expanded Rust ORM / Query Coverage:** Deepen `sqlx::query_as!`, Diesel schema DSL (`table!` macro), and SeaORM entity derivation.
- [ ] **Semantic Vector Search (Optional Hybrid Mode):** Pair Tantivy BM25 lexical search with optional local embeddings for conceptual code queries.
- [ ] **Head-to-Head Benchmark Suite (`benches/`):** Reproducible comparative benchmarks against other open-source code knowledge graph / MCP engines on shared repositories.
- [ ] **Usage-Driven Improvements:** Add bugs, missing patterns, and UI enhancements here whenever testing Tarkik on real repositories surfaces them.

---

## Dogfooding Findings (Large-Repo Stress Test — v0.3.6)

Tested against `tokio`, `django`, `cpython`, `rust`, `linux`, `go`, `kubernetes`, and `nextjs` (official `v0.3.6` release binary + SHA-256-verified dynamic grammars on Linux x86_64):

- [x] **Critical — Dynamic grammar symbol mismatch & silent per-file retry storm:** Fixed in `crates/tarkik-language/src/dynamic.rs`: `load_verified_library` now resolves `tarkik_grammar_<lang>` first (falling back to `tree_sitter_<lang>`) and `DynamicGrammarLoader` negatively caches failed loads so missing/broken grammars do not re-verify or `dlopen` per file. Verified after rebuild (`go`: 21 -> 12,274 files / 348,569 symbols in 19.50s; `kubernetes`: 10 -> 18,372 files / 5.67M lines / 330,441 symbols in 44.90s; `nextjs`: 1,938 -> 29,475 files / 1.69M lines in 7.72s, down from 100.26s, warm re-run completes; `vscode`: 16,633 files / 6.04M lines / 255,384 symbols in 50.16s).
- [x] **`tarkik lang install` ignores custom `SSL_CERT_FILE`:** Fixed in `apps/tarkik-cli/src/installer.rs` (`build_agent` now sets `RootCerts::PlatformVerifier` on `NativeTls` instead of `ureq`'s default `RootCerts::WebPki`). Verified live: `tarkik update --check` succeeded against GitHub (`tarkik is up to date (v0.3.6, latest v0.3.6)`).
- [x] **`tarkik symbols` does not reuse persisted `.tarkik/` index:** Fixed in `apps/tarkik-cli/src/main.rs`: default `--persist` now atomically writes a sorted, revision-scoped `.tarkik/symbols.<rev>.jsonl` alongside `graph.<rev>.slab`, `collect_symbols` streams it when SQLite `symbols` is empty, and `try_incremental_slab_fst` invalidates it on dirty/removed files. Verified on `rust` (614,956 symbols): unfiltered `--limit 5` dropped from **47.92s → 0.078s** (**614× faster**); `--kind function --limit 3` took **0.384s** (134,592 functions).
- [x] **Warm incremental re-run reports extra/dirty files on unchanged repos:** Fixed in `apps/tarkik-cli/src/main.rs` (`try_incremental_slab_fst` now skips non-regular, oversized, non-UTF-8, and unparseable files before updating `StatCache` / `dirty_files`, matching cold pipeline filtering). Verified `dirty=0, parsed=0, blake3=0` on `django` (`3466`), `cpython` (`2404`), `go` (`12274`), and `nextjs` (`29475`).
- [x] **CLI reporting bugs (`apps/tarkik-cli/src/main.rs`, `crates/tarkik-semantic/src/pipeline.rs`):**
  - `[x]` Slab vs Zstd label fixed: default `--persist` now prints `On-Disk Graph Slab: ... KB (uncompressed mmap)` instead of `Zstd Compressed L7 (100.0%)`.
  - `[x]` `Phase 1+2 (Scan+Parse)` now prints as a single combined line in fused streaming mode (`pipeline.rs` reuses a single `parse_start.elapsed()` value).
- [x] **`nextjs` warm incremental hang/timeout:** Resolved by the dynamic grammar fix above (warm re-run now completes cleanly with `files=29475, dirty=0`).

---

## Cross-Language Aliases, Variables, Scopes, Audit Perf & Benchmarks (v0.3.7)

Benchmarked apples-to-apples using `scripts/bench_repos.py` with official signed Linux `.so` grammar bundles (`go`, `javascript`, `tsx`, `typescript`), isolated temp repo copies, `--runs 1`:

| Repo | Metric | Baseline (`0.3.6`) | Candidate (`0.3.7`) | Delta | Warm `dirty=0` |
| --- | --- | ---: | ---: | ---: | :---: |
| `go` | `cold_scan` | 22,863.75 ms | 22,365.57 ms | -2.2% | — |
| `go` | `warm_scan` | 691.05 ms | 716.02 ms | +3.6% | yes |
| `go` | `symbols_limit_5` | 15,707.17 ms | 16,518.68 ms | +5.2% | — |
| `go` | `audit_no_tests` | 59,418.11 ms | 61,510.17 ms | +3.5% | — |
| `nextjs` | `cold_scan` | 9,139.70 ms | 9,362.81 ms | +2.4% | — |
| `nextjs` | `warm_scan` | 459.39 ms | 446.27 ms | -2.9% | yes |
| `nextjs` | `symbols_limit_5` | 6,991.37 ms | 7,802.56 ms | +11.6% | — |
| `nextjs` | `audit_no_tests` | 46,036.76 ms | 36,644.15 ms | -20.4% (-9.39 s) | — |

| Repo | Role | Symbols | Confirmed | Inferred | Unresolved | Applicable | `R_strict` | `R_inclusive` |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `go` | baseline | 348,569 | 131,705 | 150,744 | 538,860 | 821,309 | 16.04% | 34.39% |
| `go` | candidate | 441,287 (+92.7k) | 150,099 (+18.4k) | 150,451 | 522,029 (-16.8k) | 822,579 | 18.25% (+2.21 pp) | 36.54% (+2.15 pp) |
| `nextjs` | baseline | — | 101,019 | 32,646 | 265,709 | 399,374 | 25.29% | 33.47% |
| `nextjs` | candidate | — | 140,151 (+38.7%) | 46,538 (+42.6%) | 406,193 | 592,882 (+48.5%) | 23.64% (-1.65 pp) | 31.49% (-1.98 pp) |

### Follow-Ups Surfaced During Verification
- [x] **`run_audit` dead-code/semantic pass latency:** Parallelized `inspect_file_exemptions` in `dead_code.rs` via `rayon::par_iter()` (`48e622a`). `engine.rs` dropped **5,525.18 ms → 1,386.76 ms** (**4.0× faster**) and total `go` `audit --no-tests` wall time dropped **61.51 s → 40.78 s** (**-33.7%**). Remaining ~39s is inside `SemanticPipeline::ingest_repository` (~22s) and graph/dead-code analysis over `441,287` Go symbols.
- [x] **`dead_code` JSON non-determinism on `tokio`:** Added `SymbolTable::build_name_index_with_file_ranks` and passed sorted relative-path file ranks from `SemanticPipeline::ingest_repository` so duplicate-name candidate ordering no longer depends on parallel worker completion order. Verified `3/3` identical `tokio` `dead_code` JSON runs (`live=10229 sccs=10177 findings=1239 exempted=1710`, `all_equal: True`).
- [x] **`tarkik lang list` version-mismatch UX:** Updated `run_lang_list` (`48e622a`) to check both `ver == version_dir` and signed manifest presence (`SHA256SUMS.txt` + `.sig`), reporting `outdated (<ver>)` or `unverified` instead of falsely displaying `active`.


