# Phase 12 Verification & Self-Dogfooding Report: Browser Workflow & Database Schema Explorer

**Commit Reference:** `52170233cdf85e1ccdcbf79c7763673fca013c71` (`5217023`)  
**Scope:** Rich Semantic Extraction (`details.rs`, `database.rs`, `resolution.rs`), `crates/tarkik-explorer`, `tarkik ui` CLI Subcommand, Dogfooding & Backlog Directives  
**Priority Languages:** Python & Rust (plus `.sql` DDL schemas)

---

## 1. Executive Summary

Phase 12 extends Tarkik Engine beyond CLI summaries and MCP AI bundles into a **human-developer visual inspection environment** hosted directly by a standalone Rust binary (`tarkik ui`):

1. **Rich Function & Control-Flow Extraction ([`crates/tarkik-semantic/src/details.rs`](../../../crates/tarkik-semantic/src/details.rs)):** Extracts declared parameter types and default values (`ParameterSpec`), call-site positional/keyword passed arguments (`PassedArgument`, `CallSiteRecord`), intra-function control-flow branches (`if`/`elif`/`else`, `match`/`case`, loops, `try`/`except`, early returns/`?`), decorators/attributes, docstrings, and HTTP/CLI route bindings.
2. **Database Schema & SQL Correlation ([`crates/tarkik-semantic/src/database.rs`](../../../crates/tarkik-semantic/src/database.rs)):** Extracts SQL DDL `CREATE TABLE` definitions, Python ORM/data schemas (**SQLAlchemy**, **Django ORM**, **Pydantic**, **SQLModel**), and Rust structs alongside raw SQL / `rusqlite` / `sqlx` queries, correlating reads/writes to expected column shapes (`ExpectedFieldShape`) with `Confirmed`/`Inferred`/`Unresolved` confidence.
3. **Pure-Rust Explorer Backend & Live UI ([`crates/tarkik-explorer`](../../../crates/tarkik-explorer/src/lib.rs)):** Implements `ExplorerEngine` (incremental Tree-sitter + Tantivy indexing, entrypoint ranking, BFS workflow DAG projection, blast-radius preview, standalone HTML snapshot export) and `ExplorerServer` (loopback `127.0.0.1` HTTP/1.1 + SSE server driven by `notify` live file watching) with embedded zero-CDN frontend assets ([`ui/`](../../../crates/tarkik-explorer/ui/index.html)).
4. **CLI `ui` Subcommand & Windows CRT-Static Distribution ([`apps/tarkik-cli/src/main.rs`](../../../apps/tarkik-cli/src/main.rs)):** Adds `tarkik ui [DIR] [--root-file <PATH>] [--main-file <PATH>] [--port <PORT>] [--depth <N>] [--no-open] [--export-html <PATH>]` without external runtime dependencies.
5. **Dogfooding & Living Backlog ([`.agent/rules/dogfooding_and_backlog.md`](../../../.agent/rules/dogfooding_and_backlog.md), [`docs/BACKLOG.md`](../../BACKLOG.md)):** Establishes iterative real-project dogfooding as part of verification and tracks Priority 1/2 features transparently.

---

## 2. Delivered Modules & Architecture Changes

| Component | File | Key Symbols & Responsibilities |
| :--- | :--- | :--- |
| **Semantic Details** | [`crates/tarkik-semantic/src/details.rs`](../../../crates/tarkik-semantic/src/details.rs) | `ParameterSpec`, `PassedArgument`, `CallSiteRecord`, `ControlFlowBranch`, `BranchKind`, `RouteBinding`, `SymbolDetails`, `RichFileDetails`, `extract_rich_file_details`, `sync_call_sites_with_references` |
| **DB & Schema Extraction** | [`crates/tarkik-semantic/src/database.rs`](../../../crates/tarkik-semantic/src/database.rs) | `SchemaKind`, `SchemaField`, `SchemaModel`, `DbOperationKind`, `ExpectedFieldShape`, `DbOperation`, `extract_file_database_artifacts`, `parse_sql_ddl_document`, `correlate_db_operations` |
| **Dotted Python Imports** | [`crates/tarkik-semantic/src/resolution.rs`](../../../crates/tarkik-semantic/src/resolution.rs) | Splits dotted Python imports via `rsplit('.')` alongside Rust `::` paths during cross-file reference resolution |
| **Explorer Engine** | [`crates/tarkik-explorer/src/engine.rs`](../../../crates/tarkik-explorer/src/engine.rs) | `ExplorerEngine` (`open`, `refresh_paths`, `get_overview`, `build_workflow`, `get_symbol_detail`, `get_entry_detail`, `get_schemas`, `search`, `set_root_file`, `export_standalone_html`), `WorkflowBuildCtx` |
| **Explorer HTTP + SSE** | [`crates/tarkik-explorer/src/server.rs`](../../../crates/tarkik-explorer/src/server.rs) | `ExplorerServer` loopback TCP listener, bounded 8-worker thread pool, SSE `/api/events` broadcaster, `notify` watcher |
| **Browser SPA** | [`crates/tarkik-explorer/ui/`](../../../crates/tarkik-explorer/ui/app.js) | Layered GitHub-Workflow-style DAG, cursor-anchored zoom/pan, minimap, collapse/expand, BM25 search, 4-tab developer inspection drawer, Schemas & Entrypoints views |
| **CLI Subcommand** | [`apps/tarkik-cli/src/main.rs`](../../../apps/tarkik-cli/src/main.rs) | `CliAction::Ui`, `parse_args`, `run_ui`, `validate_loopback_url`, `open_in_browser`, `write_export_html` |

---

## 3. Verification Matrix & Benchmarks

### 3.1 Build, Lint, and Test Suite
- **`cargo clippy --workspace --all-targets --message-format=short -- -D warnings`:** Passed cleanly (**0 errors, 0 warnings**).
- **`cargo test --workspace`:** **166 passing tests, 0 failed, 0 ignored** across all 15 crates/apps, including 8 new tests added specifically for Phase 12:
  - `tarkik-semantic` (`details::tests`):
    - `test_python_defaults_args_conditions_and_route_extraction`
    - `test_rust_conditions_and_error_propagation`
  - `tarkik-semantic` (`database::tests`):
    - `test_sqlalchemy_pydantic_and_sql_query_correlation`
    - `test_sql_ddl_and_rust_rusqlite_insert_expected_fields`
  - `tarkik-explorer`:
    - `engine::tests::test_explorer_engine_python_project_workflow_and_schemas`
    - `server::tests::test_http_server_endpoints_end_to_end` (live TCP loopback `/api/overview` & `/api/workflow` verification)
  - `tarkik-cli`:
    - `tests::test_cli_ui_subcommand_flags_and_validation`
    - `tests::test_validate_loopback_url_security`
- **Frontend Syntax Validation:** `node --check crates/tarkik-explorer/ui/app.js` exited with `0`.

### 3.2 Self-Dogfooding Run on `codegraph-engine`

Executed with the standalone CRT-static release executable (`tarkik.exe`) against this repository:

```powershell
tarkik.exe ui . --root-file scripts/package_wheel.py --export-html "$env:TEMP\tarkik-py-self.html"
```

Observed results:
- **Files Scanned & Indexed:** `113` files
- **Symbols / Directed Edges:** `990` symbols, `2,852` edges (`3,063` edges when rooted at `apps/tarkik-cli/src/main.rs`)
- **Schemas Discovered (`91` total):** All `8` SQLite DDL tables in `crates/tarkik-storage/src/schema.rs` (`revisions`, `files`, `symbols`, `edges`, `snapshots`, `deltas`, `blobs`, `storage_accounting`), `1` inline test DDL table (`invoices`), and `82` Rust data structs (`rust_struct`)
- **DB Operations Extracted:** `43` DB operations
- **Exported Standalone HTML Snapshot:** `552.1 KB` generated in **1.75s** (`scripts/package_wheel.py` root); `2,942.3 KB` in **6.47s** (`apps/tarkik-cli/src/main.rs` root in dev binary with 235 embedded `symbolDetails` payloads).

---

## 4. Backlog Items Surfaced Through Dogfooding

During self-dogfooding against `codegraph-engine`, extracting both SQLite `CREATE TABLE` DDL (`9` `sql_table` models) and general Rust structs (`82` `rust_struct` models) surfaced a UX improvement logged into [`docs/BACKLOG.md`](../../BACKLOG.md) under Priority 2:
- **Schema View Kind Filters & Grouping:** Add UI filter pills in the Schemas tab to separate database tables/ORM entities (`sql_table`, `sqlalchemy_model`, `django_model`, `sqlmodel`) from API/DTO structs (`pydantic_model`, `rust_struct`, `dataclass`).

