# Tarkik Browser Workflow & Schema Explorer Guide (`tarkik ui`)

**Crate:** `crates/tarkik-explorer`  
**CLI Entrypoint:** `tarkik ui` ([`apps/tarkik-cli/src/main.rs`](../../apps/tarkik-cli/src/main.rs))  
**Primary Languages:** Python & Rust (plus standalone `.sql` DDL schemas)  
**Version:** 0.1.0

---

## 1. Overview

`tarkik ui` launches a self-contained, zero-runtime-dependency HTTP/1.1 + Server-Sent Events (SSE) server directly from the `tarkik` executable (no Node.js, npm, or external runtime required) and opens an interactive GitHub-Workflow-style architecture explorer in your browser.

It is designed specifically for **human developers** who want to understand an unfamiliar or large repository from an entrypoint file outward—combining call hierarchy navigation, function signatures & default parameter values, passed call-site arguments, control-flow conditions, and SQL/ORM schema expectations in one live view.

```mermaid
flowchart LR
    CLI["tarkik ui [DIR] --root-file ..."] --> Engine["ExplorerEngine (Parse + Details + DB + Graph + Tantivy)"]
    Watcher["notify File Watcher"] -->|Incremental refresh_paths| Engine
    Engine -->|JSON API + Embedded SPA| Server["Loopback HTTP/1.1 + SSE Server (127.0.0.1)"]
    Server -->|/api/events SSE| Browser["Interactive DAG Canvas + 4-Tab Inspector"]
    Engine -->|--export-html / /api/export| Snapshot["Standalone Single-File HTML Snapshot"]
```

---

## 2. Launching the Explorer (Zero Cargo / Zero Runtime Dependencies)

`tarkik ui` is self-contained within the compiled `tarkik` executable:
- **No Node.js or npm required.**
- **No Python or external web server required.**
- **No Cargo or Rust toolchain required.**

### Live Interactive Browser Server

```bash
# Auto-detect best root entrypoint (main.py, app.py, main.rs, etc.) and open browser
tarkik ui .

# Start workflow exploration from a specific root/entrypoint file
tarkik ui /path/to/my-backend --root-file app/main.py

# --main-file works as an alias for --root-file; pin port and disable auto-open
tarkik ui . --main-file src/main.rs --port 7432 --depth 8 --no-open
```

When edits are saved in the watched repository, `notify` triggers incremental re-parsing (`ExplorerEngine::refresh_paths`) and broadcasts an `event: update` SSE notification so the open browser tab updates automatically.

### Standalone Offline HTML Export

Generate a portable, zero-server single HTML file embedding the CSS, JavaScript SPA, workflow graph, schemas, and visible symbol details:

```bash
tarkik ui . --root-file app/main.py --depth 8 --export-html workflow.html
```

*(You can also click **Export HTML** inside the live browser toolbar to download a snapshot via `GET /api/export`.)*

### CLI Options Reference

| Option | Alias | Default | Description |
| :--- | :--- | :---: | :--- |
| `[TARGET_DIRECTORY]` | — | `.` (Current Directory) | Repository root directory to index and watch. |
| `--root-file <PATH>` | `--main-file <PATH>` | Auto-detected | Relative path to the initial entrypoint file for the workflow graph. |
| `--port <PORT>` | — | `0` (OS ephemeral port) | Loopback TCP port (`127.0.0.1:<PORT>`) for the HTTP/SSE server. |
| `--depth <N>` | — | `8` (`4` in live browser slider default) | Initial / offline-export BFS traversal depth (must be `>= 1`). |
| `--no-open` | — | Disabled (auto-opens browser) | Start the loopback server without launching the system browser. |
| `--export-html <PATH>` | — | Disabled | Write a self-contained offline HTML workflow snapshot to `<PATH>` and exit. |

Both space-separated (`--root-file src/main.py`) and equals-separated (`--root-file=src/main.py`) flag syntax are supported.

---

## 3. Root Entrypoint Auto-Detection & Navigation

If `--root-file` is omitted, `ExplorerEngine` automatically scores and ranks candidate root files based on:

1. **Conventional Entrypoint Filenames:** `main.py`, `app.py`, `manage.py`, `wsgi.py`, `asgi.py`, `__main__.py`, `main.rs`, `run.py`, `lib.rs`, `__init__.py`, `cli.py`.
2. **Executable Guards:** Python `if __name__ == "__main__":` guards and top-level module execution flows (`ModuleEntry` nodes).
3. **Entry Functions & Annotations:** `main()`, `run()`, `cli()` declarations, web route decorators/attributes (`@app.get`, `@router.post`, `#[get(...)]`), and CLI command bindings.
4. **Test Deprioritization:** Test directories and `test_*` files are ranked lower so application entrypoints appear first.

Inside the browser UI, developers can:
- Switch root files dynamically using the **Root File** dropdown (grouped into **Detected Entrypoints** and **All Source Files**).
- Click **Set as Root** inside any function's detail drawer to focus the workflow DAG directly on that symbol without restarting the CLI.
- Switch to the **Entrypoints** view to jump directly to any detected web route, CLI command, or `main` entrypoint.

---

## 4. Workflow DAG Canvas & 4-Tab Developer Inspector

### Canvas Navigation (Built for Large Projects)
- **Cursor-Anchored Zoom & Pan:** Mouse-wheel zoom centered on pointer position, drag-to-pan canvas, and zoom indicator/reset controls.
- **Fit to Screen & Minimap:** Overview minimap and one-click fit-to-screen for large multi-layer call graphs.
- **Subtree Collapse / Expand:** Collapse or re-expand downstream call subtrees on individual nodes to focus on a single subsystem.
- **Graph Controls:** Adjust hop depth, toggle **DB Nodes** (`READS_FROM`, `WRITES_TO`, `DDL`), toggle **Unresolved/External Calls**, and search symbols via Tantivy BM25.

### 4-Tab Symbol Detail Drawer

Clicking any function, method, or module entrypoint node opens a 4-tab inspection drawer backed by [`tarkik-semantic::details`](../../crates/tarkik-semantic/src/details.rs) and [`tarkik-semantic::database`](../../crates/tarkik-semantic/src/database.rs):

| Tab | What Human Developers See |
| :--- | :--- |
| **Overview & Params** | Full signature, return type, declared parameters with **type annotations and default values**, decorators/attributes, route binding, docstring, reverse blast-radius severity (`Local`/`Subsystem`/`Breaking`), affected tests, and **Set as Root**. |
| **Callers & Args** | Incoming callers and outgoing calls, including exact **positional & keyword passed arguments** at each call site (e.g., `tax=0.18, active=True`) and Principle 5 confidence badges (`Confirmed`, `Inferred`, `Unresolved`). |
| **Conditions & Flow** | Extracted intra-function branches (`if`/`elif`/`else`, `match`/`case`, `for`/`while`/`loop`, `try`/`except`, early `return`/`raise`/`?`) with exact source line coordinates. |
| **Database & Code** | SQL/ORM operations (`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `DDL`) matched to schema tables/models, showing **expected field names, data types, nullability, defaults, and constraints**, plus the line-bounded source snippet. |

---

## 5. Supported Database Schemas & SQL Extraction

[`crates/tarkik-semantic/src/database.rs`](../../crates/tarkik-semantic/src/database.rs) extracts schemas and queries statically across Python, Rust, and standalone SQL files:

| Ecosystem | Recognized Constructs |
| :--- | :--- |
| **SQL DDL** | `CREATE TABLE [IF NOT EXISTS] ...` in `.sql` files and multi-line SQL string literals (`schema.rs`, migrations), including column types, `PRIMARY KEY`, `NOT NULL`, `UNIQUE`, `DEFAULT`, and `REFERENCES`. |
| **Python ORMs & Schemas** | **SQLAlchemy** (`Column`, `mapped_column`, `__tablename__`), **Django ORM** (`models.Model`), **Pydantic** (`BaseModel`), and **SQLModel** (`table=True`), preserving field types, defaults, and nullable/optional annotations. |
| **Python & Rust Queries** | Raw SQL (`SELECT`, `INSERT`, `UPDATE`, `DELETE`) in string literals and `rusqlite` / `sqlx` query patterns, plus Python ORM query/write idioms correlated back to matching `SchemaModel` definitions. |

Every schema correlation obeys **Principle 5 (Unknown Stays Unknown)**: matched table/model links are explicitly tagged `Confirmed`, `Inferred`, or `Unresolved`.

---

## 6. HTTP/1.1 + SSE API Reference & Security Model

### Endpoints (`crates/tarkik-explorer/src/server.rs`)

| Method & Path | Query / Route Params | Description |
| :--- | :--- | :--- |
| `GET /`, `/styles.css`, `/app.js` | — | Serves embedded frontend assets (`include_str!`). |
| `GET /api/overview` | — | Repository metrics, language stats, active root file, ranked `root_candidates`, and `entrypoints`. |
| `GET /api/workflow` | `root_file`, `root_symbol`, `depth`, `include_db`, `include_unresolved` | Layered DAG nodes, edges, and truncation state bounded by node budget (`240` nodes). |
| `GET /api/symbol/:id` | `id` (`u64` `SymbolId`) | Full 4-tab `SymbolDetailResponse` with parameters, call arguments, conditions, DB operations, impact preview, and snippet. |
| `GET /api/entry/:file_id` | `file_id` (`u32` `FileId`) | Inspection payload for virtual top-level Python script / `__main__` module entrypoints. |
| `GET /api/schemas` | — | All discovered schemas/tables with columns and referencing reader/writer functions. |
| `GET /api/search` | `q`, `limit` | Tantivy BM25 search across indexed symbols. |
| `GET \| POST /api/set-root` | `file` | Validates repository path and updates default root file. |
| `GET /api/export` | `root_file`, `depth` | Downloads standalone single-file HTML workflow snapshot. |
| `GET /api/events` | — | SSE stream emitting `event: ready`, periodic `: ping` keepalives, and `event: update` on file changes. |

### Security Invariants
- **Strict Loopback Binding:** Binds solely to `127.0.0.1:<port>` (never `0.0.0.0`).
- **Path Traversal Defense:** All root file selections pass through `tarkik_filesystem::validate_repo_path` canonical containment checks.
- **No Shell Execution for Browser Launch:** `open_in_browser` validates `http://127.0.0.1:` prefix and absence of whitespace/control characters before spawning `rundll32.exe` (Windows), `open` (macOS), or `xdg-open` (Linux) directly without a shell.
- **XSS / HTML Injection Hardening:** UI templates escape dynamic strings via `esc()`, HTTP responses include `X-Content-Type-Options: nosniff`, and standalone HTML exports escape `<`, `>`, and `&` (`\u003c`, `\u003e`, `\u0026`) in embedded JSON.

