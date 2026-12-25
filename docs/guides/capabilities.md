# Tarkik Capabilities Overview

This guide gives a plain-language tour of what the `tarkik` CLI and `tarkik-mcp` server can do, when to reach for each command, and what stays completely offline. For exhaustive rule tables, schemas, and architecture details, see the [Complete Capabilities & Feature Reference](../capabilities_and_reference.md).

---

## Offline-First Core

Everything in the core `tarkik` binary runs **100% locally and offline**. It parses source files with Tree-sitter (Rust and Python are bundled; extra languages install on demand), builds a call/dependency graph in memory, and never uploads your code anywhere.

---

## Core Commands at a Glance

### 1. Repository Scan & `--persist`
```bash
tarkik [TARGET_DIRECTORY] [--persist] [--storage-quota-mb <MB>] [--json]
```
Scans a repository, parses symbols, builds the call graph, and prints a high-level architecture summary (files, lines, symbols, edges, recursive cycles).

- **Default (in-memory):** Strictly read-only — writes nothing to disk.
- **`--persist`:** Saves the graph, symbol table, FTS index, and compressed Zstandard snapshots to `.tarkik/tarkik.db` so later commands and MCP sessions can start faster and keep history. Use `--storage-quota-mb <MB>` to cap `.tarkik` disk usage (default: `256` MiB, or `TARKIK_STORAGE_QUOTA_MB`).

### 2. Static Audit (`tarkik audit`)
```bash
tarkik audit [TARGET_DIRECTORY] [--json] [--no-tests] [--min-severity <suggestion|warning|error>]
```
Runs Tarkik's automated static analysis rules (performance/memory `OPT`, security `SEC`, and SQL/schema checks) and reports a calibrated health score (`0.0–100.0`) with file and line locations. Use `--no-tests` to focus on production code and `--min-severity` to suppress lower-priority notes. (`analyze` is an alias for `audit`.)

### 3. Change Impact Analysis (`tarkik impact`)
```bash
tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist] [--tests] [--json]
```
Answers *"If I change this function or file, what else can break?"* It walks the reverse call graph to compute blast radius, severity (`local`, `subsystem`, `breaking`), risk score (`0.0–100.0`), and the minimal set of affected tests. Add `--tests` to focus on test selection.

### 4. Control & Data Flow (`tarkik flow`)
```bash
tarkik flow <FILE_OR_SYMBOL> [TARGET_DIRECTORY] [--dfg] [--json]
```
Extracts the intra-procedural control-flow graph (CFG) for a file or function so you can see branches, loops, and execution paths without reading every line of surrounding code. Pass `--dfg` to include data-flow def-use summaries.

### 5. Deterministic Symbol Listing (`tarkik symbols`)
```bash
tarkik symbols [TARGET_DIRECTORY] [--kind <k1,k2,...>] [--limit <N>] [--json]
```
Lists indexed/parsed symbols in a deterministic, read-only format. Filter by comma-separated lowercase kinds (for example `--kind function,struct`) and bound output size with `--limit` (default: `50`). Great for scripting or quickly checking what lives in a repo.

### 6. Context Linting (`tarkik context-lint`)
```bash
tarkik context-lint [TARGET_DIRECTORY] [--json]
```
Checks the repository's AI/context setup and structure for common issues that degrade code intelligence or agent retrieval quality.

### 7. Review Proof (`tarkik review-proof`)
```bash
tarkik review-proof [DIFF_RANGE] [TARGET_DIRECTORY] [--fail-on-unverified] [--strict-checkpoint] [--json]
```
Builds a verification bundle for a Git diff range (default: `HEAD`), combining impacted symbols/files, control-flow (`CFG`) and data-flow (`DFG`) change findings, and test-slice confidence (`trace_backed` vs `static_only_partial`). Use `--fail-on-unverified` in CI or pre-merge checks to catch unverified changes.

### 8. Reusable Code Discovery (`tarkik find-reusable`)
```bash
tarkik find-reusable <QUERY_OR_PATH> [TARGET_DIRECTORY] [--json]
```
Searches the codebase for existing functions, helpers, or symbols that match a description or path so developers and AI agents can reuse what already exists instead of duplicating logic.

### 9. MCP Server for AI Agents (`tarkik mcp` / `tarkik-mcp`)
```bash
# Embedded in the core binary
tarkik mcp [TARGET_DIRECTORY] [--persist] [--storage-quota-mb <MB>] [--allow-writes]

# Standalone binary (adds --toolset compact|legacy and --print-manifest-hash)
tarkik-mcp [TARGET_DIRECTORY] [--persist] [--storage-quota-mb <MB>] [--allow-writes] [--toolset legacy|compact]
```
Starts a JSON-RPC 2.0 stdio Model Context Protocol server for Cursor, Claude Code, Windsurf, and custom agents.

- **Default (`--toolset legacy`):** Exposes **13 read-only tools** (including `verify_diff` and `export_handoff`).
- **Write opt-in (`--allow-writes`):** Adds `edit_lines` for hash-guarded atomic edits.
- **Compact mode (`--toolset compact`, `tarkik-mcp`):** Exposes **3 read-only facade tools** (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) plus optional `tarkik_edit` when `--allow-writes` is enabled.

See the [AI Agent Quickstart](ai_agent_quickstart.md) for client configs and prompt templates.

### 10. Interactive Workflow & Schema Explorer (`tarkik ui`)
```bash
tarkik ui [TARGET_DIRECTORY] [--root-file <PATH>] [--port <PORT>] [--depth <N>] [--no-open] [--project] [--export-html <PATH>] [--export-md <PATH>]
```
Launches a local loopback web UI with an interactive call-graph DAG, function parameter/caller/callee inspector, control-flow conditions, ORM/SQL schema views, and live SSE reload. Use `--export-html` or `--export-md` to write a self-contained snapshot without keeping a server running.

### 11. Self-Updater (`tarkik update`)
```bash
tarkik update --check
tarkik update --yes
tarkik update --version <VER> [--allow-downgrade] [--force]
```
Checks for and installs newer Tarkik releases (along with installed plugins and grammars). `--check` is strictly read-only. Updates verify Minisign Ed25519 signatures and `SHA256SUMS.txt` checksums before replacing binaries.

### 12. Optional Plugins & Language Grammars (`tarkik plugin` / `tarkik lang`)
```bash
tarkik plugin list
tarkik plugin install <ui|scip|trace> [--version <VER>] [--yes]

tarkik lang list
tarkik lang install <LANG> [--version <VER>] [--yes]
```
Keeps the core binary small and fast while letting you opt into extras:

- **Plugins (`tarkik plugin`):** Optional companion binaries such as `ui` (browser explorer), `scip` (compiler-grade SCIP index import), and `trace` (runtime trace helpers).
- **Languages (`tarkik lang`):** Dynamic Tree-sitter grammars (e.g., `go`, `java`, `typescript`, `javascript`, `cpp`, `csharp`) loaded only when files with matching extensions are scanned.

---

## Where to Go Next

- **Setting up an AI coding assistant?** Read the [AI Agent Quickstart](ai_agent_quickstart.md).
- **Need every flag and rule ID?** Read the [Complete Capabilities & Feature Reference](../capabilities_and_reference.md).
- **Running without Rust/Cargo?** Read the [Standalone Executable Guide](standalone_executable_guide.md).
