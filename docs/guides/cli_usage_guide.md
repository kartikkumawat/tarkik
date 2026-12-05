# Tarkik CLI: Developer & Operator Usage Guide

**Binary:** `tarkik` / `tarkik.exe`  
**Crate:** `apps/tarkik-cli`  
**Target Languages:** Polyglot (Rust, Python, extensible via Tree-sitter dynamic grammars)  
**Version:** 0.2.0  

> [!NOTE]
> For the complete `v0.2.0` CLI command reference (`review-pack`, `check-spec`, `diagnose-trace`, `scip`, `profile-report`, `telemetry dump`, `plugin`, `lang`, and `update`) and all `OPT`/`SEC`/`SQL` rules, see [Capabilities & Feature Reference](../capabilities_and_reference.md#3-cli-reference-tarkik).

---

## 1. Overview

`tarkik` is the command-line interface for the **Tarkik Engine**. It runs the complete 5-phase static analysis pipeline directly from your terminal or CI/CD environment:

1. **Phase 1: Streaming Filesystem Scan & Cryptographic Hashing** (BLAKE3)
2. **Phase 2: Multi-Threaded AST Parsing** (Tree-sitter ParserPool)
3. **Phase 3: Lexical Scope Hierarchy & Reference Resolution** (Principle 5 Confidence Engine)
4. **Phase 4: Directed Call Graph Construction & Cycle Intelligence** (Petgraph)
5. **Phase 5: Persistent Storage & Compressed Checkpointing** (SQLite WAL + Zstandard L7)

The CLI provides immediate structural feedback on code health, dependency coupling, recursive cycles, and compression efficiency at throughputs exceeding **36,000+ lines of code per second**.

---

## 2. Installation & Standalone Usage (No Cargo or Rust Required)

`tarkik` is distributed as a single standalone executable. End users, QA teams, and AI coding assistants **do not need Cargo, Rust, or any build toolchain**.

### 2.1 Linux & macOS

#### Automated Installation Script
Run the automated installation script to place `tarkik` and `tarkik-mcp` into `~/.local/bin`:
```bash
./scripts/install_local.sh
```

To install system-wide into `/usr/local/bin`:
```bash
sudo INSTALL_DIR=/usr/local/bin ./scripts/install_local.sh
```

#### Manual Download & Placement
Download the pre-compiled `tarkik` binary from GitHub Releases and place it in your `PATH`:
```bash
chmod +x tarkik tarkik-mcp
mkdir -p ~/.local/bin
mv tarkik tarkik-mcp ~/.local/bin/

# Ensure ~/.local/bin is in your PATH (add to ~/.bashrc or ~/.zshrc):
export PATH="$HOME/.local/bin:$PATH"

# Verify standalone execution
tarkik --version
tarkik --help
```

### 2.2 Windows

Download `tarkik-v0.1.0-x86_64-pc-windows-msvc.zip` from GitHub Releases. The Windows release executables statically embed the C runtime (`+crt-static`) and require zero external DLLs (`VCRUNTIME140.dll`), Cargo, or Rust:

```powershell
# Automated PowerShell installer (copies to %LOCALAPPDATA%\Programs\tarkik\bin and adds to PATH)
.\scripts\install_local.ps1

# Or run directly from anywhere:
.\tarkik.exe --version
.\tarkik.exe --help
.\tarkik.exe "C:\projects\my-repo" --persist
```

### 2.3 Building from Source (Tarkik Engine Contributors Only)
If you are developing or contributing to the Tarkik Engine itself:
**Prerequisites:** Rust 1.89+ (stable), LLVM/Clang.

```bash
# Build optimized release binary
cargo build --release -p tarkik-cli

# Fast development run directly via Cargo
cargo run -p tarkik-cli -- [OPTIONS] [TARGET_PATH]
```

---

## 3. Command-Line Syntax & Flags

```text
Usage:
  tarkik [TARGET_DIRECTORY] [--persist]
  tarkik mcp [TARGET_DIRECTORY] [--persist]
  tarkik audit [TARGET_DIRECTORY] [--json] [--no-tests] [--min-severity <suggestion|warning|error>]
  tarkik impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
  tarkik ui [TARGET_DIRECTORY] [--root-file <PATH>] [--main-file <PATH>] [--port <PORT>] [--depth <N>] [--no-open] [--persist] [--export-html <PATH>]
  tarkik plugin <install <NAME> [--version <VER>] [--yes] | list>
  tarkik lang <install <LANG> [--version <VER>] [--yes] | list>
  tarkik update [--check] [--yes] [--version <VER> --allow-downgrade] [--force]
  tarkik --help | -h
  tarkik --version | -V
```

### Arguments & Options

| Parameter | Type | Default | Description |
| :--- | :---: | :---: | :--- |
| `TARGET_DIRECTORY` | Positional | `.` (Current Directory) | Absolute or relative path to the repository root to be analyzed. |
| `audit [DIR]` | Positional | `.` (Current Directory) | Evaluates 12 static compiler optimization and safety rules, outputting category counts and a Code Health Score ($0.0 \dots 100.0$). |
| `--json` | Flag (`audit`) | Disabled | Outputs audit findings in structured, machine-readable JSON format for CI/CD and automated tooling. |
| `--no-tests` | Flag (`audit`) | Disabled | Excludes test functions, modules, and test fixtures from the findings (alias: `--production-only`). |
| `--min-severity <LEVEL>` | Option (`audit`) | `suggestion` | Filters findings by minimum severity threshold (`suggestion`, `warning`, `error`). |
| `impact <TARGET>` | Positional | N/A (impact mode) | Symbol name (e.g. `save_snapshot`) or source file path (e.g. `crates/tarkik-storage/src/db.rs`) to calculate blast radius, severity, and minimal tests. |
| `ui [DIR]` | Positional | `.` (Current Directory) | Starts the real-time interactive Rust web explorer with DAG visualization, schema inspector, and live SSE file watching. |
| `--persist` | Flag | Disabled (In-Memory) | Enables durable SQLite WAL persistence. Stores relational entities, graph edges, and compressed Zstandard snapshots inside `.tarkik/tarkik.db`. |
| `--root-file <PATH>` | Option (`ui`) | Auto-detected | Initial root/entrypoint file for workflow exploration (alias: `--main-file <PATH>`). Accepts both `--flag value` and `--flag=value`. |
| `--port <PORT>` | Option (`ui`) | `0` (Auto ephemeral) | Loopback TCP port (`127.0.0.1:<PORT>`) for the interactive HTTP/SSE UI server. |
| `--depth <N>` | Option (`ui`) | `8` | Initial / `--export-html` call-graph traversal depth (must be $\ge 1$). |
| `--no-open` | Flag (`ui`) | Disabled | Starts the loopback explorer server without automatically opening a browser tab. |
| `--export-html <PATH>` | Option (`ui`) | Disabled | Writes a standalone, self-contained HTML workflow snapshot and exits without starting the server. |
| `mcp [DIR]` | Subcommand | `.` (Current Directory) | Starts the synchronous stdio MCP server directly from the core binary (zero Tokio/network overhead). |
| `plugin <install\|list>` | Subcommand | N/A | Installs (Ed25519-verified) or lists optional plugins (`ui` / `tarkik-explorer`, `scip`, `trace`). |
| `lang <install\|list>` | Subcommand | N/A | Installs (Ed25519-verified) or lists optional lazy-loaded Tree-sitter grammars (`go`, `java`, `typescript`, `javascript`, `cpp`, `csharp`). |
| `update` | Subcommand | N/A | Self-updates `tarkik` and installed add-ons (`--check` read-only, `--yes`, `--version <VER> --allow-downgrade`, `--force`). |
| `-h`, `--help` | Flag | N/A | Displays CLI usage instructions and parameter flags. |
| `-V`, `--version` | Flag | N/A | Displays the CLI binary version (`tarkik 0.1.0`). |

---

## 4. Usage Examples (Standalone Binary)

All examples below use the standalone `tarkik` executable directly (installed on `PATH` or executed as `./tarkik` / `.\tarkik.exe`).

### Example 1: In-Memory Fast Scan of Current Repository
Runs the full pipeline entirely in RAM without creating any disk artifacts:

```bash
tarkik .
```

### Example 2: Analyzing an External Repository with SQLite Persistence
Analyzes an external Python or Rust project and saves a durable checkpoint to disk:

```bash
# Analyze a target Python backend and persist to .tarkik/tarkik.db
tarkik /var/www/salon/backend/app --persist

# On Windows:
tarkik.exe "D:\work\salon\backend\app" --persist
```

### Example 3: Pre-Edit Change Impact Analysis (For AI Agents & Engineers)
Calculates the transitive blast radius and recommended tests before modifying a symbol or file:

```bash
# Analyze blast radius of modifying a method
tarkik impact save_snapshot .

# Analyze impact of modifying an entire source file
tarkik impact crates/tarkik-storage/src/db.rs .
```

### Example 4: Deep Static Code & Memory Audit
Runs the 12 static analysis rules across the repository to identify zero-cost abstraction bottlenecks:

```bash
tarkik audit .
```

Sample audit output:
```text
============================================================
 Tarkik Engine v0.1.0 - Static Code & Memory Audit
 Target Repository: .
 Rules Active:      12 Optimization & Safety Detectors
============================================================
Analyzed 120 source files (31537 lines) in 399.25ms
Code Health Score:   92.2 / 100.0
------------------------------------------------------------
Findings by Optimization Category:
 - Excessive Cloning: 224
 - Slow Functions: 10
 - Dynamic Dispatch: 6
 - Excessive Synchronization: 4
 - Excessive Copying: 1
============================================================
```

### Example 5: Interactive Browser Workflow & Database Schema Explorer (`tarkik ui`)
Launches a self-contained pure-Rust HTTP/SSE server (`127.0.0.1`) with live file watching, interactive zoomable call workflow DAG, function defaults/passed args/conditions drawer, and ORM/SQL schema inspector — or exports an offline single-file HTML snapshot:

```bash
# Launch live browser explorer rooted at an application entrypoint (No Node/npm needed)
tarkik ui /path/to/my-repo --root-file app/main.py

# --main-file is an alias for --root-file; pin port and skip auto-opening browser
tarkik ui . --main-file src/main.rs --port 7432 --no-open

# Export standalone zero-server HTML snapshot for sharing or offline inspection
tarkik ui . --root-file src/main.rs --depth 8 --export-html workflow.html
```

### Example 6: Profile-Guided Optimization (PGO) Build (Developers)
Executes the automated 5-phase PGO build pipeline to compile an LLVM profile-optimized binary:

```bash
# Automated PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

Achieves **214,709 lines/sec** pipeline throughput and **180 ms** total ingestion time.

See the [**Workflow & Schema Explorer Guide**](explorer_ui_guide.md) for all canvas controls, 4-tab symbol inspector details, and `/api/*` endpoints.

---

## 5. Understanding the CLI Output

When `tarkik` executes, it prints a real-time structural summary report:

```text
============================================================
 Tarkik Engine v0.1.0 - Full-Stack 5-Phase Pipeline
 Target Repository: D:\work\salon\backend\app
 Storage Mode:      Persistent WAL SQLite -> .\.tarkik\tarkik.db
============================================================
Phase 1 (Filesystem):  167 files discovered in 528.81ms
Phase 2 (AST Parser):  123 source files parsed in 528.71ms
Phase 3 (Semantics):   references resolved in 185.34ms
Phase 4 (Graph Engine):call graph built in 5.12ms
Phase 5 (Storage/WAL): persisted in 95.36ms
------------------------------------------------------------
Total lines analyzed:  26131 (1.00 MB)
Symbols indexed:       745 authoritative symbols
Lexical scopes:        868 scopes across 123 trees
Syntactic references:  11239 total extracted
 - Confirmed:          1028 (unambiguous lexical/import match)
 - Inferred:           26 (single project candidate)
 - Unresolved:         10185 (external/unknown, Principle 5)
Resolution rate:       9.38%
Syntax errors:         0
------------------------------------------------------------
Graph Nodes:           745
Graph Directed Edges:  1031 total connections
 - Confirmed Edges:    1005
 - Inferred Edges:     26
Recursive Cycles:      3 strongly connected components
------------------------------------------------------------
Storage Checkpoint:    745 nodes, 1031 edges
 - Uncompressed Graph: 708.89 KB
 - Zstd Compressed L7: 85.59 KB (12.1% compression ratio)
 - Relational Entities:123 files, 745 symbols, 1031 edges
Pipeline throughput:   36579.96 lines/sec (172.18 files/sec)
Total elapsed time:    814.83ms
============================================================
```

### Section Breakdown:
- **Phase Timings:** High-precision duration of each analysis milestone.
- **Reference Resolution (Principle 5):**
  - **Confirmed:** References definitively resolved to an in-scope declaration or explicit module import.
  - **Inferred:** References resolved using single project-wide candidates.
  - **Unresolved:** External third-party packages, builtins, or dynamic calls.
- **Graph Topology:**
  - **Nodes:** Indexed functions, methods, classes, and structs.
  - **Edges:** Directed relationships (`CALLS`, `IMPORTS`, `INHERITS`, etc.).
  - **Recursive Cycles:** Strongly Connected Components (SCCs) indicating circular imports or mutual function recursion.
- **Storage Checkpoint:**
  - **Zstd Compressed L7:** Space savings achieved by Zstandard block compression (typically **85% to 91% reduction**).
  - **Throughput:** Processing rate expressed in lines of code per second.

---

## 6. Exit Codes & CI/CD Integration

| Exit Code | Meaning | Action in CI/CD |
| :---: | :--- | :--- |
| `0` | Success | Analysis completed cleanly; schema and graph synchronized. |
| `1` | Failure | Canonicalization failure, missing path, or database lock error. Check stderr logs. |

### GitHub Actions Workflow Example

```yaml
name: Tarkik Architectural Audit

on: [push, pull_request]

jobs:
  analyze:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Rust Toolchain
        uses: dtolnay/rust-toolchain@stable

      - name: Build Tarkik CLI
        run: cargo build --release -p tarkik-cli

      - name: Run Repository Architecture Scan
        run: ./target/release/tarkik . --persist

      - name: Upload Tarkik Checkpoint Artifact
        uses: actions/upload-artifact@v4
        with:
          name: tarkik-database
          path: .tarkik/tarkik.db
```

---

## 7. Troubleshooting & Common CLI Pitfalls

| Issue | Cause | Solution |
| :--- | :--- | :--- |
| **`FileNotFound` with `--main-file` or `--root-file`** | Using an absolute path or leading slash (`/`) instead of a relative path from the target repository directory. | Specify the path relative to the analyzed directory, e.g. `tarkik ui . --main-file FlaskWebProject3/runserver.py`. |
| **Case mismatch on Linux** | Linux filesystems (ext4) are case-sensitive. `flaskwebproject3` does not match `FlaskWebProject3`. | Check exact directory and file casing using `ls` or shell auto-completion. |
| **`Address already in use` with `tarkik ui --port`** | The requested port (e.g. 7432) is already occupied by another application or previous Tarkik instance. | Free the port, pick a different port (`--port 7435`), or omit `--port` to let the OS auto-assign a free ephemeral port (`--port 0`). |
| **Browser fails to open in headless / remote SSH environment** | Running on a headless Linux server or container without a GUI `$DISPLAY`. | Pass `--no-open` and connect via SSH port forwarding: `ssh -N -L 7432:localhost:7432 user@host`, then navigate to `http://localhost:7432` on your local browser. |
| **Code execution / environment dependencies** | Assuming Tarkik needs Python virtualenv activation or database credentials. | **No runtime execution occurs.** Tarkik uses 100% Tree-sitter static parsing and never executes your source code or queries your database. |

For full UI explorer features, 4-tab symbol inspection, and live architecture DAG controls, see [Tarkik Browser Explorer Guide](explorer_ui_guide.md).

