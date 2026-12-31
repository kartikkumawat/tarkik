# Tarkik Standalone Executable & Zero-Dependency Guide

**Standalone Core Binary:** `tarkik` (CLI, embedded sync `tarkik mcp`, offline analysis engine)  
**Optional On-Demand Add-Ons:** `tarkik-explorer` (`tarkik ui` / `tarkik explorer`), `tarkik-scip`, and dynamic Tree-sitter grammars (`typescript`, `tsx`, `javascript`, `go`)  
**Supported Platforms:** Linux (`x86_64`, `aarch64`), macOS (`Apple Silicon`, `Intel`), Windows (`x86_64` CRT-static)  
**Prerequisites:** **NONE** (No Cargo, No Rust toolchain, No Python, No Node.js, No external C/C++ runtimes)

---

## 1. Overview: Self-Contained Core + Signed Optional Add-Ons

**Tarkik** is engineered as a single self-contained core binary (`tarkik`) that runs **100% offline with zero network calls**. You **do not** need Cargo, Rust, or any build toolchain to use Tarkik on developer workstations, team laptops, or CI/CD pipelines.

### What Is Core (Always Installed) vs. Optional
- **Core Binary (`tarkik` — Required):**
  - **Embedded Tree-sitter Parsers:** Statically linked Rust and Python grammars.
  - **Embedded MCP Server (`tarkik mcp`):** Synchronous stdio JSON-RPC server (zero Tokio/HTTP runtime overhead).
  - **Cryptographic Hashing & Search:** BLAKE3 hasher, Tantivy BM25 search, SQLite WAL + Zstandard L7 snapshots, and 12 static audit rules.
- **Optional Add-Ons (Downloaded On-Demand, Ed25519-Verified):**
  - **Explorer Web UI (`tarkik-explorer` via `tarkik ui`, `tarkik explorer`, `tarkik plugin install ui --yes`, or `tarkik plugin install explorer --yes`):** Opens existing `.tarkik/tarkik.db` read-only (`PRAGMA query_only = ON`) by default or in-memory on unscanned repos (`--persist` opts into SQLite writes). `"ui"` and `"explorer"` are interchangeable aliases.
  - **Extra Grammars (`tarkik lang install <lang> --yes` for `typescript` (auto-includes `tsx`), `javascript`, `go`):** Lazy-loaded per extension only when needed, and SHA-256 verified against locally cached Minisign-signed manifests (`manifests/v{ver}/`).

```
                      +------------------------------------------+
                      |         STANDALONE TARKIK BINARY          |
                      |                 (~11 MB)                 |
                      +------------------------------------------+
                      | - Tree-sitter Polyglot CST Parsers       |
                      | - BLAKE3 Cryptographic Hasher            |
                      | - Tantivy BM25 Search Engine             |
                      | - SQLite WAL + Zstandard Compression     |
                      | - HTTP/SSE Real-Time UI Server           |
                      | - 12 Static Memory & Performance Rules   |
                      +------------------------------------------+
                                           |
                   +-----------------------+-----------------------+
                   |                       |                       |
                   v                       v                       v
               TERMINAL / CI        BROWSER WORKFLOW       AI CODING ASSISTANTS
             (audit, impact,       & SCHEMA EXPLORER        (Cursor, Claude,
                 scan)               (tarkik ui)           Windsurf via MCP)
```

---

## 2. Quick Installation (No Rust or Cargo Required)

### 2.1 Linux & macOS

#### One-Step Local Installation Script
If you have cloned or downloaded the repository:
```bash
# Installs 'tarkik' and 'tarkik-mcp' to ~/.local/bin
./scripts/install_local.sh
```

To install system-wide into `/usr/local/bin`:
```bash
sudo INSTALL_DIR=/usr/local/bin ./scripts/install_local.sh
```

#### Manual Download & Placement
1. Download the pre-built `tarkik` and `tarkik-mcp` binaries from the GitHub Releases page.
2. Grant executable permissions and move them into your system `PATH`:
```bash
chmod +x tarkik tarkik-mcp
mkdir -p ~/.local/bin
mv tarkik tarkik-mcp ~/.local/bin/

# Ensure ~/.local/bin is in your PATH (add to ~/.bashrc or ~/.zshrc if needed):
export PATH="$HOME/.local/bin:$PATH"
```

3. Verify installation:
```bash
tarkik --version
tarkik --help
```

---

### 2.2 Windows

#### One-Step PowerShell Installation Script
Run the automated installer in PowerShell:
```powershell
.\scripts\install_local.ps1
```
This script copies `tarkik.exe` and `tarkik-mcp.exe` to `%LOCALAPPDATA%\Programs\tarkik\bin` and automatically adds the directory to your User `PATH`.

#### Manual Placement
1. Download `tarkik-v0.3.12-x86_64-pc-windows-msvc.zip` from GitHub Releases.
2. Extract the archive. The executables are statically linked against the MSVC C Runtime (`+crt-static`), meaning no `VCRUNTIME140.dll` or Visual C++ Redistributable installation is required.
3. Move `tarkik.exe` and `tarkik-mcp.exe` to any folder on your `PATH` (e.g. `C:\Windows\System32` or `C:\tools\tarkik`).
4. Verify in Command Prompt or PowerShell:
```cmd
tarkik.exe --version
```

---

## 3. Running Core CLI Commands (Without Cargo)

All commands run directly through the compiled executable:

### 3.1 Fast In-Memory Architecture Scan
Scans, hashes, parses, builds the call graph, and reports repository metrics completely in RAM:
```bash
# Current directory
tarkik .

# Specific repository or subdirectory
tarkik /path/to/my-repo
```

### 3.2 Persistent WAL Database Mode (`--persist`)
Saves relational entities, symbols, and compressed Zstandard L7 graph checkpoints to `.tarkik/tarkik.db` for instant re-queries:
```bash
tarkik /path/to/my-repo --persist
```

### 3.4 Self-Updating & Managing Optional Add-Ons (`update`, `plugin`, `lang`)

```bash
# Check for a newer release (read-only; writes nothing to disk)
tarkik update --check

# Update core binary and pre-stage matching versions of installed add-ons before swapping
tarkik update --yes

# Override downgrade/package-manager guards explicitly when needed
tarkik update --version 0.1.0 --allow-downgrade --force --yes

# Install or list optional plugins and dynamic language grammars
tarkik plugin install ui --yes
tarkik plugin list
tarkik lang install go --yes
tarkik lang list
```

> **Security & Safety Guards:** Every downloaded manifest (`SHA256SUMS.txt` + `.sig`) is verified with Ed25519 (`minisign` with exact `tarkik:v{ver}` trusted comment binding), streamed with bounded `Content-Length` + `Read::take(MAX + 1)` limits, checked against `inner/{target_triple}/{filename}` hashes, and reconciled between ZIP Local File Headers and Central Directory Headers. `tarkik update` also checks write permissions and package-manager paths (Homebrew `Cellar`, Scoop `apps/tarkik`, `/usr/bin`, `/nix/store`) before downloading.

### 3.3 Static Code & Memory Audit (`tarkik audit`)
Runs the 12-rule compiler optimization audit across the repository. Evaluates buffer allocations in loops, excessive cloning, dynamic dispatch, and synchronization bottlenecks, returning a Code Health Score ($0.0 \dots 100.0$):
```bash
# Standard repository audit
tarkik audit .

# Exclude test fixtures to focus on production code
tarkik audit . --no-tests

# Output structured JSON for CI/CD pipelines
tarkik audit . --json

# Filter to warnings and errors only
tarkik audit . --min-severity warning
```

Sample audit output:
```text
============================================================
 Tarkik Static Code Analyzer v0.1.0 - Performance & Memory Audit
 Target Repository: .
 Rules Active:      12 Optimization & Safety Detectors
 Scope:             Production Code Only (--no-tests active)
============================================================
Analyzed 120 source files (31537 lines) in 58.12ms
Code Health Score:   96.8 / 100.0
Total Findings:      16 (Production: 16, Test Fixtures: 0)
------------------------------------------------------------
Findings by Optimization Category:
 - Slow Functions: 10
 - Dynamic Dispatch: 5
 - Excessive Synchronization: 1
```

### 3.4 Change Impact Analysis & Blast Radius (`tarkik impact`)
Calculates the transitive blast radius of modifying a symbol or file, computing risk scores ($0.0 \dots 100.0$), downstream affected files, and the minimal test command to run:

```bash
# Query a symbol by name
tarkik impact save_snapshot /path/to/my-repo

# Query a file path
tarkik impact crates/tarkik-storage/src/db.rs /path/to/my-repo
```

Sample impact output:
```text
============================================================
 CHANGE IMPACT ANALYSIS & BLAST RADIUS
 Target Query:         save_snapshot
============================================================
Target Symbol:         save_snapshot (method)
Qualified Name:        StorageEngine::save_snapshot
Enclosing File:        crates/tarkik-storage/src/db.rs
Blast Severity:        breaking
Risk Score:            75.0 / 100.0
Direct Callers (d=1):  4
Transitive Callers:    22 callers across 4 crates
Affected Tests:        21 tests identified across workspace
------------------------------------------------------------
RECOMMENDED TEST COMMAND:
  > cargo test test_snapshot_creation_compression_roundtrip
============================================================
```

### 3.5 Interactive Workflow & Schema Explorer (`tarkik ui`)
Starts the zero-dependency loopback web server and opens the browser UI:
```bash
# Auto-detects main entrypoint (main.py, app.py, main.rs, etc.)
tarkik ui .

# Start exploration from a specific entrypoint file
tarkik ui /path/to/my-repo --root-file src/main.rs

# Specify a custom loopback port and disable auto-opening the browser
tarkik ui . --port 8080 --no-open
```

### 3.6 Offline Single-File HTML Export
Generates a portable, self-contained HTML snapshot embedding all visual DAG graphs, functions, arguments, and SQL schemas with zero runtime server:
```bash
tarkik ui /path/to/my-repo --root-file app/main.py --export-html architecture_snapshot.html
```

---

## 4. Standalone MCP Server for AI Coding Assistants (`tarkik-mcp`)

The Model Context Protocol (MCP) server runs as a standalone binary communicating over `stdio`. It connects directly to Cursor, Claude Desktop, and Windsurf without needing Cargo.

### 4.1 Claude Desktop Configuration
Add the standalone binary path to `claude_desktop_config.json`:
- **Linux:** `~/.config/Claude/claude_desktop_config.json`
- **macOS:** `~/Library/Application Support/Claude/claude_desktop_config.json`
- **Windows:** `%APPDATA%\Claude\claude_desktop_config.json`

```json
{
  "mcpServers": {
    "tarkik": {
      "command": "/usr/local/bin/tarkik-mcp",
      "args": [
        "/path/to/your/project",
        "--persist"
      ]
    }
  }
}
```
*(On Windows, set `"command": "C:\\Users\\YourUser\\AppData\\Local\\Programs\\tarkik\\bin\\tarkik-mcp.exe"`).*

### 4.2 Cursor Configuration
In your repository, create or edit `.cursor/mcp.json`:
```json
{
  "mcpServers": {
    "tarkik": {
      "command": "tarkik-mcp",
      "args": [
        "${workspaceFolder}",
        "--persist"
      ]
    }
  }
}
```

---

## 5. Python SDK Usage (Without Rust or Cargo)

You do **not** need the Rust compiler or Maturin installed to use Tarkik in Python.

### Option A: Pre-Built Wheel Installation
Install the pre-compiled `.whl` package using standard `pip`:
```bash
# Linux
pip install dist/tarkik-0.1.0-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.1.0-cp313-cp313-win_amd64.whl
```

### Option B: Direct Shared Library Placement
Place the pre-compiled `tarkik.so` (Linux/macOS) or `tarkik.pyd` (Windows) directly in your Python script's directory:
```python
import tarkik

# Opens repository and builds knowledge graph in native memory
engine = tarkik.TarkikEngine.open(".")

# 1. Project overview
overview = engine.get_project_overview()
print(f"Files: {overview.source_files_analyzed}, Symbols: {overview.total_symbols_indexed}")

# 2. Fast BM25 Symbol Search
results = engine.search_symbols("login", limit=5)
for r in results:
    print(f"[{r.kind}] {r.qualified_name} -> {r.file_path}:{r.start_line}")

# 3. Code Quality & Memory Audit
audit = engine.audit_code_quality()
print(f"Health Score: {audit.health_score:.1f}/100.0 (Audited in {audit.elapsed_ms:.1f}ms)")
```

---

## 6. Continuous Integration (CI/CD) Without Rust

Using standalone binaries eliminates the multi-minute `cargo build` phase from CI/CD pipelines, reducing pipeline execution time from minutes to under **2 seconds**.

### GitHub Actions Example
```yaml
name: Tarkik Architecture & Quality Audit

on: [push, pull_request]

jobs:
  tarkik-audit:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Download Tarkik Standalone Binary
        run: |
          mkdir -p ~/.local/bin
          # Download latest release binary (or copy from cache)
          curl -sSfL -o ~/.local/bin/tarkik https://github.com/kartikkumawat/tarkik/releases/latest/download/tarkik-linux-x86_64
          chmod +x ~/.local/bin/tarkik
          echo "$HOME/.local/bin" >> $GITHUB_PATH

      - name: Verify Tarkik Version
        run: tarkik --version

      - name: Run Architecture & Memory Audit
        run: tarkik audit .

      - name: Check Change Impact on PR
        if: github.event_name == 'pull_request'
        run: |
          tarkik impact HEAD .
```

---

## 7. Air-Gapped & Offline Security Invariants

Tarkik requires **no internet access** to operate:
- **Zero Telemetry:** The engine transmits no analytics or network requests.
- **Loopback Binding Security:** The `tarkik ui` server binds strictly to IPv4 loopback (`127.0.0.1`), forbidding external network binding.
- **Static Assets:** All JavaScript, CSS, and HTML assets for the browser UI and offline snapshots are embedded directly inside the binary compiled machine code at build time. No external CDNs are contacted.

---

## 8. Uninstalling Tarkik

### Windows (PowerShell)
```powershell
# 1. Remove installed binaries (if installed via install_local.ps1)
Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"

# 2. Remove downloaded plugins, dynamic grammars, and signed manifests (optional)
Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"

# 3. Remove a repository's local index database (optional, run inside the repo)
Remove-Item -Recurse -Force ".tarkik"
```

### Linux & macOS
```bash
# 1. Remove installed binaries
rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp

# 2. Remove downloaded plugins, dynamic grammars, and signed manifests (optional)
rm -rf ~/.tarkik

# 3. Remove a repository's local index database (optional, run inside the repo)
rm -rf .tarkik
```

### Python Wheel
```bash
pip uninstall tarkik
```

---

## 9. Related Resources & Build Documentation

- [**Build, Cross-Platform & CI/CD Pipeline Guide**](build_and_cross_platform_guide.md): In-depth guide on compiling for Windows, Linux, and macOS, building Python wheels (`.whl`), and understanding GitHub Actions CI/CD workflows.
- [**CLI Developer & Operator Guide**](cli_usage_guide.md): Command flags, persistent WAL database operations, and live terminal usage.
- [**Workflow & Schema Explorer Guide**](explorer_ui_guide.md): Real-time interactive browser graph navigation.

