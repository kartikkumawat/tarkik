# Tarkik Engine — Complete Capabilities & Feature Reference

**Tarkik Engine** (`v0.2.0`) is an offline-first, revision-aware code intelligence, knowledge graph, static analysis, and AI-agent MCP engine written in Rust, with optional Minisign-verified plugins (`ui`, `scip`, `trace`), lazy-loaded language grammars, and free-threaded Python (PEP 703) bindings.

---

## 1. Core Architecture Principles & Language Support

### The 6 Architecture Principles
1. **Source Code is Authoritative:** Summaries and graphs never replace original source code.
2. **Revision-Aware Analysis:** Every node and edge is linked to its BLAKE3 source revision.
3. **Incremental Updates:** Salsa-inspired dependency tracking and dirty-subtree Tree-sitter re-parsing with early-cutoff update only affected components.
4. **Rebuildable Derived Data:** SQLite WAL databases, Tantivy BM25 indices, and Zstandard/LZ4 snapshots are ephemeral and rebuildable.
5. **Explicit Confidence (`Unknown` Stays `Unknown`):** Every edge is tagged `Confirmed`, `Inferred`, or `Unresolved`, and provenance is tracked as `Syntax`, `Compiler` (SCIP), or `RuntimeObserved`.
6. **Progressive 5-Tier Context:** Retrieval scales from `Level 1` (Project) → `Level 2` (Module/File) → `Level 3` (Symbol) → `Level 4` (Relationships) → `Level 5` (Source Evidence).

### Supported Languages
- **Bundled Offline in `tarkik`:** Rust (`.rs`), Python (`.py`), plus built-in SQL DDL/DML (`sql_analyzer`) and config/infra parity analysis (`.env`, `systemd` `.service`, YAML/TOML/JSON).
- **On-Demand Dynamic Grammars (`tarkik lang install <lang>`):** TypeScript, JavaScript, Go, Java, C++, C# (lazy-loaded only when matching file extensions are scanned).

---

## 2. Core Capabilities Matrix

| Capability | Crates / Binaries | Details |
|---|---|---|
| **5-Phase Ingestion Pipeline** | `tarkik-filesystem`, `tarkik-parser`, `tarkik-semantic`, `tarkik-graph`, `tarkik-storage` | Parallel `ignore`/mmap discovery → Tree-sitter AST parsing → lexical scope & reference resolution (`EnvVar`/`Port` edges included) → `SoaCsrGraph` POD slabs → SQLite WAL + FTS5 + Zstd L7 snapshots. |
| **High-Performance Storage & Graph** | `tarkik-core`, `tarkik-graph`, `tarkik-storage` | `SoaCsrGraph` CSR adjacency, `mmap` cold string table, `zstd` L7 + `lz4_flex` compression, `co_changes` git churn mining, and `256 MiB` configurable storage quota with snapshot/delta pruning. |
| **Incremental Re-Indexing** | `tarkik-incremental` | Salsa-inspired query graph with early-cutoff invalidation for sub-millisecond edits. |
| **BM25 Search & Context Packing** | `tarkik-context` | Tantivy BM25 search (`name^4.0`, `signature^2.0`, `docstring^1.0`) + token-budgeted 5-tier context bundles. |
| **Static Performance, Security & SQL Audit** | `tarkik-analyzer` | 12 performance/memory rules (`OPT001`–`OPT012`), 4 security rules (`SEC-01`–`SEC-04`), 4 schema-aware SQL rules (`SQL-01`–`SQL-04`), and config parity checks. |
| **Change Impact & Review Pack** | `tarkik-impact`, `tarkik-cli` | Reverse call-graph blast radius, risk scoring (`Local` / `Subsystem` / `Breaking`), affected test discovery, and `tarkik review-pack`. |
| **Executable Spec Gate** | `tarkik-storage`, `tarkik-cli`, `tarkik-mcp` | `.tarkik/spec.toml` path boundaries, `immutable_tests`, and SQLite-attested `acceptance_checks` bound to `compute_workspace_diff_hash()`. |
| **Zero-Trust Local MCP Server** | `tarkik-mcp` (`tarkik mcp`) | 13 read-only JSON-RPC 2.0 tools (+ `edit_lines` with `--allow-writes`), path-jail defenses, OS-entropy nonces, `SecretRedactor`, `--print-manifest-hash`, and `audit.jsonl`. |
| **Interactive Workflow & Schema Explorer** | `tarkik-explorer` (`tarkik ui`) | Read-only RAM default (`PRAGMA query_only = ON`), zero-idle file watcher + SSE `/api/stream`, Canvas2D/SVG graph, wire tracing, edge inspector, ORM/SQL schemas, BLAKE3 ETag caching, HTML/MD export. |
| **Optional SCIP Compiler Edges** | `tarkik-scip` (`tarkik scip`) | Isolated `scip` + `protobuf` importer for compiler-resolved dynamic dispatch (`EdgeProvenance::Compiler`), UTF-8/16/32 coordinates, and BLAKE3 staleness. |
| **Observability & Trace Diagnostics** | `tarkik-core`, `tarkik-cli` | `--profile` (`SystemProfiler` with `Condvar` instant shutdown), `profile-report`, `telemetry dump --top-slow --top-mem`, `diagnose-trace`, and `mimalloc` (`MIMALLOC_SHOW_STATS=1`). |
| **Python SDK** | `tarkik-python` | Native PyO3 `0.29.3` bindings for Python `3.10–3.13` (including PEP 703 free-threaded `py.detach` parallelism). |

---

## 3. CLI Reference (`tarkik`)

### Repository Scan & Indexing
```powershell
tarkik .                                           # Read-only in-memory scan (no .tarkik dir)
tarkik . --persist --storage-quota-mb 64           # Persist SQLite WAL, FTS5, and Zstd snapshots
tarkik . --persist --profile                       # Enable SystemProfiler NDJSON sampling
```

### Static Code, Security & SQL Audit (`tarkik audit`)
```powershell
tarkik audit .                                     # Human-readable report + Health Score (0..100)
tarkik audit . --json                              # Structured JSON (files_analyzed, health_score, suggestions)
tarkik audit . --no-tests --min-severity warning   # Production code only, warning/error only
```
- **Inline suppression:** Add `// tarkik-ignore` or `# tarkik-ignore` on the target line or the line immediately above it.

### Change Impact & Review Pack
```powershell
tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
tarkik review-pack [TARGET_DIRECTORY]
```
- `impact`: Computes transitive callers, blast radius severity, risk score, and minimal affected test suite.
- `review-pack`: Summarizes workspace changes, impacted symbols/edges, and review context.

### Executable Spec Gate (`tarkik check-spec`)
Define `.tarkik/spec.toml`:
```toml
allowed_paths = ["crates/tarkik-core/src/**", "tests/**"]
forbidden_paths = [".github/workflows/**", "crates/tarkik-core/src/verify.rs"]
immutable_tests = ["tests/security/**"]

[[acceptance_checks]]
name = "unit"
cmd = ["cargo", "test", "-p", "tarkik-core", "--offline"]
```
Run checks and persist SQLite attestation bound to `compute_workspace_diff_hash()`:
```powershell
tarkik check-spec . --yes
```

### Trace & SQL Plan Diagnostics (`tarkik diagnose-trace`)
Streams profiler traces or SQL execution plans (supports UTF-8 and UTF-16 BOM, enforces a 64 MiB single-document cap) to detect N+1 query loops and slow operations:
```powershell
tarkik diagnose-trace path/to/trace.json .
```

### Profiling & Telemetry Inspection
```powershell
tarkik profile-report [--log path/to/tarkik-profile.jsonl]
tarkik telemetry dump --top-slow --top-mem [--file .tarkik/telemetry.bin]
```

### Interactive UI, SCIP, Plugins, Grammars & Self-Update
```powershell
# Interactive Browser Workflow & Schema Explorer
tarkik ui . [--root-file <PATH>] [--port 0] [--depth 8] [--project] [--no-open]
tarkik ui . --export-html workflow.html
tarkik ui . --export-md architecture.md

# Optional plugins (ui, scip, trace) & dynamic grammars
tarkik plugin list
tarkik plugin install ui --yes
tarkik lang list
tarkik lang install typescript --yes

# Import SCIP compiler index (requires 'scip' plugin)
tarkik scip path/to/index.scip .

# Self-update (Minisign + SHA256SUMS.txt verified)
tarkik update --check
tarkik update --yes
```

---

## 4. Complete Static Analysis Rules Reference

### Performance & Memory Rules (`OPT001`–`OPT012`)
| Rule | What It Detects |
|---|---|
| `OPT001` | Repeated heap allocations inside loops (`Vec::new()`, `String::new()`, `vec![...]`, `list()`, `dict()`). |
| `OPT002` | Excessive `.clone()` / `.copy()` calls on non-trivial values. |
| `OPT003` | Primitive heap boxing (`Box::new(...)` on stack-friendly primitives). |
| `OPT004` | Slow indexed loops (`for i in 0..vec.len()` instead of iterators). |
| `OPT005` | Repeated invariant calculations inside loop bodies. |
| `OPT006` | Excessive pass-by-value copying of large structs/collections. |
| `OPT007` | Poor cache locality / unnecessary pointer indirection. |
| `OPT008` | Dynamic dispatch hotspots (`dyn Trait`) in tight paths. |
| `OPT009` | Excessive synchronization / lock contention inside loops. |
| `OPT010` | Resource/memory leak patterns (`std::mem::forget`). |
| `OPT011` | High complexity / monolithic functions and recursive call cycles. |
| `OPT012` | Monomorphization / large generic binary bloat. |

### Security & Config Parity Rules (`SEC-01`–`SEC-04` + Parity)
- `SEC-01`: Dangerous execution/injection sinks.
- `SEC-02`: Hardcoded secrets, tokens, or credentials.
- `SEC-03`: Missing auth/guard middleware on sensitive endpoints (with public-route allowlists).
- `SEC-04`: Insecure network/binding or exposure patterns.
- **Config Parity:** Cross-checks `EnvVar` and `Port` graph edges, `systemd` `ExecStart` targets, and cross-cloud credential configurations.

### Schema-Aware SQL Rules (`SQL-01`–`SQL-04`)
- Replays DDL migrations using natural-numeric sorting and two-pass non-numbered DDL ordering.
- `SQL-01`: References to unknown tables or columns against the replayed DDL schema.
- `SQL-02`: `SELECT *`, nested subqueries (`depth >= 3`), oversized `IN (...)` lists (`>= 50` items), and un-`WHERE`d `UPDATE` / `DELETE` (skips Python docstrings and requires valid `DELETE FROM <table>` / `UPDATE <table> SET` syntax).
- `SQL-03`: 1-hop graph-aware N+1 SQL execution inside loops.
- `SQL-04`: Non-SARGable `WHERE` predicates (functions/expressions on indexed columns) and CTE exclusion.

---

## 5. AI Agent MCP Server (`tarkik mcp`)

Start the synchronous stdio JSON-RPC 2.0 server:
```powershell
tarkik mcp . --persist                   # Read-only mode (13 tools)
tarkik mcp . --persist --allow-writes    # Enables 'edit_lines' (14 tools)
tarkik-mcp --print-manifest-hash         # Print deterministic SHA-256 of tool catalog
```

### MCP Tools (13 Read-Only + 1 Write)
| Tool | Mode | Purpose |
|---|---|---|
| `get_project_overview` | Read | Level 1 repo stats, languages, entrypoints, revision. |
| `get_analysis_status` | Read | Current DB revision, index freshness, file/symbol counts. |
| `search_symbols` | Read | Tantivy BM25 + regex/AND/OR symbol search. |
| `get_file_context` | Read | Level 2 file outline, imports, symbols, diagnostics. |
| `get_function_context` | Read | Level 3 signature, docstring, parameters, conditions, callers/callees. |
| `get_call_graph` | Read | Level 4 multi-hop forward/reverse call graph with `EdgeProvenance`. |
| `get_dependencies` | Read | Module/file import and dependency edges. |
| `get_source_code` | Read | Level 5 bounded source snippet with per-line hashes. |
| `grep_source` | Read | Fast literal/regex search across indexed files. |
| `build_context` | Read | Token-budgeted progressive context bundle for a task/query. |
| `analyze_change_impact` | Read | Transitive blast radius and affected tests for symbols/files. |
| `verify_diff` | Read | Validates workspace diff against `.tarkik/spec.toml`, attested `check-spec` runs, and `DYNAMIC_UNKNOWN` blind-spot warnings. |
| `export_handoff` | Read | Exports compact session handoff summary for agent continuity. |
| `edit_lines` | Write | Line-hash verified edit (`--allow-writes`; rejects `[REDACTED]` placeholders and stale hashes). |

### Zero-Trust Security Posture
- **Path Jail:** Rejects Windows UNC/device paths (`\\`, `//`, `\\?\`, `\\.\`) upfront, blocks trailing dots/spaces and NTFS ADS colons, and enforces denylists (`.env`, `.git`, keys, certs) on both logical and canonical paths.
- **Prompt-Injection & Secret Defense:** Strips invisible Unicode tag/BiDi characters, runs `SecretRedactor`, and wraps returned source snippets in per-request OS-entropy nonce delimiters across `get_source_code`, `build_context`, `get_file_context`, and `get_function_context`.
- **Audit Trail:** Mutex-protected `.tarkik/audit.jsonl` logging with stderr fallback in read-only mode.

---

## 6. Interactive Explorer (`tarkik ui` / `tarkik-explorer`)

- **Safe Read-Only Default:** Opens existing `.tarkik/tarkik.db` with `PRAGMA query_only = ON` (or `open_in_memory()` on unscanned repos) unless `--persist` is passed.
- **Live Zero-Idle Watcher:** Pushes incremental graph updates over SSE (`/api/stream`) with BLAKE3 ETag caching (`/api/*`).
- **Visualization & Inspection:** Layered Canvas2D + SVG workflow graph, minimap, root switching, wire tracing, edge inspector, `EdgeProvenance` badges, function parameters/defaults, call-site arguments, control-flow conditions, and ORM/SQL schema explorer.
- **Offline Exports:** `--export-html` (self-contained interactive HTML snapshot) and `--export-md` (Markdown technical & workflow documentation with Mermaid diagrams).

---

## 7. Python SDK (`tarkik-python`)

Native PyO3 `0.29.3` bindings supporting CPython `3.10–3.13` (including PEP 703 free-threaded builds with cooperative GIL release via `py.detach`):
```python
import tarkik

# See docs/guides/python_integration_guide.md for full API examples
```

---

## 8. Deep-Dive Guides

- [CLI Usage Guide](guides/cli_usage_guide.md)
- [MCP Integration Guide](guides/mcp_usage_guide.md)
- [Workflow Explorer UI Guide](guides/explorer_ui_guide.md)
- [Python SDK Integration Guide](guides/python_integration_guide.md)
- [Standalone Executable & Plugin Guide](guides/standalone_executable_guide.md)
- [Build & Cross-Platform Guide](guides/build_and_cross_platform_guide.md)
- [Releasing & Changelog Guide](releasing.md)
