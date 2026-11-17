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

---

## 7. Troubleshooting, Common Mistakes & Operator Guidance

To ensure a smooth experience when exploring real-world codebases with `tarkik ui`, review the following common pitfalls and recommended patterns:

### Quick Troubleshooting Reference

| Mistake / Symptom | Root Cause | Recommended Fix |
| :--- | :--- | :--- |
| **`FileNotFound` or `invalid path` for `--main-file`** | Passing an absolute filesystem path or leading slash instead of a relative path from the repository root. | Use relative path from the scanned root directory: e.g. `tarkik ui . --main-file FlaskWebProject3/runserver.py` (not `/FlaskWebProject3/runserver.py`). |
| **File not matched on Linux (works on Windows)** | Linux filesystems (ext4) are strictly case-sensitive; Windows (NTFS) is case-insensitive. | Match exact directory and file casing: e.g. `FlaskWebProject3/runserver.py` rather than `flaskwebproject3/runserver.py`. |
| **`Address already in use` error** | Another service or a previously running Tarkik process is occupying the requested `--port <PORT>`. | Either kill the old process (`lsof -i :7432` / `kill`), choose another port (`--port 7435`), or omit `--port` (defaults to `--port 0` which auto-selects an ephemeral free port). |
| **Browser doesn't open on remote server / SSH** | Running on a headless Linux host, Docker container, or SSH session without a GUI `$DISPLAY`. | Pass `--no-open` and access via SSH port forwarding: `ssh -L 7432:localhost:7432 user@remote-host`, then open `http://localhost:7432` locally. |
| **High node count / dense graph in massive repo** | High traversal depth (`--depth 8+`) in large multi-module repositories. | Start with `--depth 4` or `--depth 6`, or use the in-browser depth slider and subtree collapse/expand buttons (`[-]`/`[+]`) to focus on one subsystem. |
| **"Do I need to activate my Python venv or configure DB credentials?"** | Confusion between static analysis and runtime execution. | **No.** Tarkik uses 100% pure Tree-sitter static parsing. It never executes your Python/Rust files and requires zero database credentials or live connections. |

---

### Detailed Operator Scenarios

#### 1. Specifying Subdirectory Entrypoints (`--main-file` / `--root-file`)

When inspecting projects with nested folder structures (e.g. Django apps, Flask blueprints, multi-crate Rust workspaces, or monorepos):

```bash
# Correct: Target directory is ".", main file is relative to target
cd ~/Desktop/apnabackup_server/ApnaBacckup_Backend
tarkik ui . --main-file FlaskWebProject3/runserver.py --port 7432

# Also Correct: Specifying target directory explicitly
tarkik ui ~/Desktop/apnabackup_server/ApnaBacckup_Backend --main-file FlaskWebProject3/runserver.py --port 7432

# Avoid: Absolute paths with leading slashes for --main-file
# ❌ INCORRECT: --main-file /FlaskWebProject3/runserver.py
```

> [!TIP]
> Both `--main-file` and `--root-file` are interchangeable aliases. If omitted, Tarkik automatically detects and ranks the most likely entrypoints (`main.py`, `app.py`, `runserver.py`, `wsgi.py`, `manage.py`, `main.rs`, `lib.rs`).

#### 2. Linux vs. Windows Path Casing

Linux environments enforce strict case sensitivity:
- `ApnaBacckup_Backend/FlaskWebProject3/runserver.py` is **not** identical to `apnabackup_backend/flaskwebproject3/runserver.py`.
- Always verify exact directory spelling using `ls` or tab-completion in bash/zsh.

#### 3. Remote Development & SSH Port Tunneling

If you run `tarkik ui` on a remote Linux development box, cloud VM, or CI server:

```bash
# 1. On remote server: run with --no-open to suppress local xdg-open browser attempts
tarkik ui . --main-file FlaskWebProject3/runserver.py --port 7432 --no-open

# Output:
# [Tarkik UI] Server listening at http://127.0.0.1:7432/
# [Tarkik UI] Serving interactive workflow explorer...

# 2. On your local laptop: forward port 7432 over SSH
ssh -N -L 7432:localhost:7432 user@remote-server-ip

# 3. Open in your local browser:
# Navigate to http://localhost:7432
```

#### 4. Safe Static SQL & ORM Parsing (Zero Runtime Panics)

Tarkik extracts SQL and ORM operations directly from source code ASTs:
- Raw SQL queries inside string literals (`SELECT`, `INSERT`, `UPDATE`, `DELETE`, `CREATE TABLE`).
- SQLAlchemy, Django ORM, and Pydantic model definitions.
- SQL queries with leading/trailing newlines, multi-byte UTF-8 Unicode characters (`üser`, `märket`), subqueries inside parentheses, and complex `FROM` clauses are safely parsed using boundary-checked `.get()` and paren-depth tracking.
- Tarkik never establishes live database connections, never sends queries to your production or dev database, and never executes untrusted code.


