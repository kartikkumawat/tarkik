# Tarkik Engine — Capabilities & Feature Reference

**Tarkik Engine** (`v0.2.0`) is an offline-first, revision-aware code intelligence, knowledge graph, static analysis, and AI-agent MCP engine written in Rust, with optional plugins (`ui`, `scip`, `trace`), dynamic language grammars, and free-threaded Python (PEP 703) bindings.

---

## 1. Core Capabilities at a Glance

| Capability | Engine Component | Key Characteristics |
|---|---|---|
| **5-Phase Ingestion Pipeline** | `tarkik-filesystem`, `tarkik-parser`, `tarkik-semantic`, `tarkik-graph`, `tarkik-storage` | Parallel `ignore`/mmap discovery, Tree-sitter AST parsing (Rust & Python bundled; dynamic grammars on demand), lexical scope + reference resolution (`Confirmed` / `Inferred` / `Unresolved`), `SoaCsrGraph` POD slabs, SQLite WAL + Zstandard L7 snapshots. |
| **Incremental Updates** | `tarkik-incremental` | Salsa-inspired dependency tracking, dirty-subtree re-parsing, and early-cutoff invalidation. |
| **Full-Text Symbol Search** | `tarkik-context` | Tantivy BM25 search (`name^4.0`, `signature^2.0`, `docstring^1.0`) + 5-tier progressive context packing (`Level 1` Project → `Level 5` Evidence). |
| **Static Performance, Security & SQL Audit** | `tarkik-analyzer` | 12 performance/memory rules (`OPT001`–`OPT012`), 4 security rules (`SEC-01`–`SEC-04`), 4 schema-aware SQL rules (`SQL-01`–`SQL-04`), and systemd/cloud config parity checks. |
| **Change Impact & Spec Gate** | `tarkik-impact`, `tarkik-storage` | Transitive reverse call-graph blast radius, affected test recommendation, and `.tarkik/spec.toml` boundary + acceptance-check attestation. |
| **Zero-Trust Local MCP Server** | `tarkik-mcp` (`tarkik mcp`) | 13 read-only JSON-RPC 2.0 tools (+ `edit_lines` with `--allow-writes`), path-jail defenses, OS-entropy nonces, `SecretRedactor`, and `audit.jsonl`. |
| **Interactive Workflow & Schema Explorer** | `tarkik-explorer` (`tarkik ui`) | Read-only in-memory default, zero-idle-wakeup watcher, Canvas2D/SVG workflow graph, wire tracing, ORM/SQL schema view, and standalone HTML/Markdown export. |
| **Optional SCIP Compiler Edges** | `tarkik-scip` (`tarkik scip`) | Isolated `scip` + `protobuf` importer for compiler-resolved dynamic dispatch (`EdgeProvenance::Compiler`), UTF-8/16/32 coordinates, and BLAKE3 freshness. |
| **Observability & Profiling** | `tarkik-core` | `--profile` (`SystemProfiler` NDJSON with `Condvar` instant shutdown), `profile-report`, `telemetry dump --top-slow --top-mem`, and `diagnose-trace`. |
| **Python SDK** | `tarkik-python` | Native PyO3 bindings for Python `3.10–3.13` (including PEP 703 free-threaded builds). |

---

## 2. CLI Reference (`tarkik`)

### Repository Scan & Indexing
```powershell
# In-memory scan (read-only, creates no .tarkik directory)
tarkik .

# Persistent scan (writes .tarkik/tarkik.db WAL + Zstd snapshots)
tarkik . --persist --storage-quota-mb 64

# Enable SystemProfiler NDJSON sampling
tarkik . --persist --profile
```
- `--persist`: Persist symbols, edges, FTS5 index, and compressed snapshots to `.tarkik/tarkik.db`.
- `--storage-quota-mb <MB>`: Enforce `.tarkik/` disk quota (default `256` or `TARKIK_STORAGE_QUOTA_MB`).
- `--profile`: Write `SystemProfiler` NDJSON samples to `tarkik-profile.jsonl` (or set `TARKIK_PROFILE=1`).

### Static Code, Security & SQL Audit (`tarkik audit`)
```powershell
tarkik audit .
tarkik audit . --json
tarkik audit . --no-tests --min-severity warning --json
```
- `--json`: Structured JSON output (`files_analyzed`, `health_score`, `suggestions` with `rule_id`, `severity`, `file_path`, `line`, `message`).
- `--no-tests` (alias `--production-only`): Exclude test files from findings.
- `--min-severity <suggestion|warning|error>`: Filter by minimum severity.
- **Inline suppression:** Add `// tarkik-ignore` or `# tarkik-ignore` on the line (or preceding line) to suppress a finding.

### Change Impact Analysis (`tarkik impact`)
```powershell
tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
```
Computes reverse call-graph blast radius, severity (`Local`, `Subsystem`, `Breaking`), risk score, and affected tests.

### Executable Spec Gate (`tarkik check-spec`)
Enforces repository boundaries and attested acceptance checks defined in `.tarkik/spec.toml`:
```toml
allowed_paths = ["crates/tarkik-core/src/**", "tests/**"]
forbidden_paths = [".github/workflows/**", "crates/tarkik-core/src/verify.rs"]
immutable_tests = ["tests/security/**"]

[[acceptance_checks]]
name = "unit"
cmd = ["cargo", "test", "-p", "tarkik-core", "--offline"]
```
Run checks and record SQLite attestation bound to `compute_workspace_diff_hash()`:
```powershell
tarkik check-spec . --yes
```
`verify_diff` in `tarkik mcp` validates changed files against `allowed_paths`/`forbidden_paths`/`immutable_tests` and verifies that `acceptance_checks` passed for the exact current workspace diff hash.

### Trace & SQL Plan Diagnostics (`tarkik diagnose-trace`)
Streams profiler traces or SQL execution plans (supports UTF-8 and UTF-16 BOM, enforces a 64 MiB single-document cap) to flag N+1 query patterns and slow blocks:
```powershell
tarkik diagnose-trace path/to/trace.json .
```

### Profiling & Telemetry Inspection
```powershell
# Summarize SystemProfiler NDJSON logs (RSS/CPU p50/p95/p99/peak + baseline regression flags)
tarkik profile-report [--log path/to/tarkik-profile.jsonl]

# Inspect binary ring-buffer telemetry from .tarkik/telemetry.bin
tarkik telemetry dump --top-slow --top-mem [--file .tarkik/telemetry.bin]
```

### Interactive UI, Plugins, Grammars & Self-Update
```powershell
# Launch Workflow & Schema Explorer (auto-prompts to install 'ui' plugin if missing)
tarkik ui . [--port 0] [--depth 8] [--project] [--no-open]
tarkik ui . --export-html workflow.html
tarkik ui . --export-md architecture.md

# Manage optional Minisign-verified plugins (ui, scip, trace) and dynamic grammars
tarkik plugin list
tarkik plugin install ui --yes
tarkik lang list
tarkik lang install typescript --yes

# Import SCIP compiler index (requires 'scip' plugin)
tarkik scip path/to/index.scip .

# Check or apply self-update (offline Minisign + SHA256SUMS.txt verified)
tarkik update --check
tarkik update --yes
```

---

## 3. Static Analysis Rules Reference

### Performance & Memory Rules (`OPT001`–`OPT012`)
- `OPT001`: Repeated heap allocations in loops (`Vec::new()`, `String::new()`, `vec![...]`, `list()`, `dict()`).
- `OPT002`–`OPT012`: Excessive `.clone()` / `.copy()`, primitive boxing, slow indexed loops, repeated computations, pass-by-value copying, pointer indirection, dynamic dispatch hotspots, lock contention, `std::mem::forget` leaks, monolithic functions (`OPT011`), and monomorphization bloat.

### Security & Config Parity Rules (`SEC-01`–`SEC-04`)
- `SEC-01`–`SEC-04`: Dangerous sinks, hardcoded secrets/credentials, unauthenticated/missing-guard routes (with public-route allowlists), and cross-cloud / `systemd` `ExecStart` configuration parity checks.

### Schema-Aware SQL Rules (`SQL-01`–`SQL-04`)
- Replays DDL migrations using natural-numeric sorting and two-pass non-numbered DDL ordering.
- `SQL-01`: Unknown table/column references against replayed DDL schema.
- `SQL-02`: `SELECT *`, deeply nested subqueries (`depth >= 3`), oversized `IN (...)` lists (`>= 50` items), and un-`WHERE`d `UPDATE` / `DELETE` (skips Python docstrings and requires valid `DELETE FROM <table>` / `UPDATE <table> SET` syntax).
- `SQL-03`: 1-hop graph-aware N+1 SQL execution inside loops.
- `SQL-04`: Non-SARGable `WHERE` predicates (functions/expressions wrapping indexed columns) and CTE exclusion.

---

## 4. AI Agent MCP Server (`tarkik mcp`)

Start the synchronous stdio JSON-RPC 2.0 server:
```powershell
# Read-only mode (13 tools)
tarkik mcp . --persist

# Enable line-hash guarded edits (adds 'edit_lines' -> 14 tools)
tarkik mcp . --persist --allow-writes
```

### Available MCP Tools
| Tool | Mode | Purpose |
|---|---|---|
| `get_project_overview` | Read | Level 1 repo stats, languages, entrypoints, revision. |
| `get_analysis_status` | Read | Current DB revision, index freshness, and file/symbol counts. |
| `search_symbols` | Read | Tantivy BM25 + regex/AND/OR symbol search. |
| `get_file_context` | Read | Level 2 file outline, imports, symbols, and diagnostics. |
| `get_function_context` | Read | Level 3 signature, docstring, parameters, conditions, and callers/callees. |
| `get_call_graph` | Read | Level 4 multi-hop forward/reverse call graph with `EdgeProvenance`. |
| `get_dependencies` | Read | Module/file import and dependency edges. |
| `get_source_code` | Read | Level 5 bounded source snippet with line hashes. |
| `grep_source` | Read | Fast literal/regex search across indexed source files. |
| `build_context` | Read | Token-budgeted progressive context bundle for a task/query. |
| `analyze_change_impact` | Read | Transitive blast radius and affected tests for symbols/files. |
| `verify_diff` | Read | Validates workspace diff against `.tarkik/spec.toml`, attested `check-spec` runs, and `DYNAMIC_UNKNOWN` blind-spot warnings. |
| `export_handoff` | Read | Exports compact session handoff summary for agent continuity. |
| `edit_lines` | Write (`--allow-writes`) | Line-hash verified source edit (rejects `[REDACTED]` placeholders and stale hashes). |

### Zero-Trust Security Posture
- **Path Jail:** Rejects Windows UNC/device paths (`\\`, `//`, `\\?\`, `\\.\`) before filesystem access, blocks trailing dots/spaces and NTFS ADS colons, and enforces denylists (`.env`, `.git`, keys, certs) on both logical and canonical paths.
- **Prompt-Injection & Secret Defense:** Strips invisible Unicode tag/BiDi characters, runs `SecretRedactor`, and wraps returned source snippets in per-request OS-entropy nonce delimiters across `get_source_code`, `build_context`, `get_file_context`, and `get_function_context`.
- **Audit Trail:** Mutex-protected `.tarkik/audit.jsonl` logging with automatic stderr fallback when running read-only.

---

## 5. Deep-Dive Guides

- [CLI Usage Guide](guides/cli_usage_guide.md)
- [MCP Integration Guide](guides/mcp_usage_guide.md)
- [Workflow Explorer UI Guide](guides/explorer_ui_guide.md)
- [Python SDK Integration Guide](guides/python_integration_guide.md)
- [Standalone Executable & Plugin Guide](guides/standalone_executable_guide.md)
- [Build & Cross-Platform Guide](guides/build_and_cross_platform_guide.md)
- [Releasing & Changelog Guide](releasing.md)
