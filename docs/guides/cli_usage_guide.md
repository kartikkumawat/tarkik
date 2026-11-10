# CodeGraph CLI: Developer & Operator Usage Guide

**Binary:** `codegraph` / `codegraph.exe`  
**Crate:** `apps/codegraph-cli`  
**Target Languages:** Polyglot (Rust, Python, extensible via Tree-sitter)  
**Version:** 0.1.0  

---

## 1. Overview

`codegraph` is the command-line interface for the **CodeGraph Engine**. It runs the complete 5-phase static analysis pipeline directly from your terminal or CI/CD environment:

1. **Phase 1: Streaming Filesystem Scan & Cryptographic Hashing** (BLAKE3)
2. **Phase 2: Multi-Threaded AST Parsing** (Tree-sitter ParserPool)
3. **Phase 3: Lexical Scope Hierarchy & Reference Resolution** (Principle 5 Confidence Engine)
4. **Phase 4: Directed Call Graph Construction & Cycle Intelligence** (Petgraph)
5. **Phase 5: Persistent Storage & Compressed Checkpointing** (SQLite WAL + Zstandard L7)

The CLI provides immediate structural feedback on code health, dependency coupling, recursive cycles, and compression efficiency at throughputs exceeding **36,000+ lines of code per second**.

---

## 2. Installation & Building

### Prerequisites
- **Rust Toolchain:** Rust 1.80+ (stable)
- **C Compiler (Windows):** MSVC Build Tools (`cl.exe`, `link.exe`) or `rust-lld`

### Building the Release Binary
Run from the root of the `codegraph-engine` workspace:

```bash
# Build optimized release binary
cargo build --release -p codegraph-cli

# Binary will be located at:
# Windows: target/release/codegraph.exe
# Linux/macOS: target/release/codegraph
```

### Fast Development Run
```bash
cargo run -p codegraph-cli -- [OPTIONS] [TARGET_PATH]
```

---

## 3. Command-Line Syntax & Flags

```text
Usage:
  codegraph [TARGET_DIRECTORY] [--persist]
  codegraph impact <SYMBOL_OR_FILE> [TARGET_DIRECTORY] [--persist]
```

### Arguments & Options

| Parameter | Type | Default | Description |
| :--- | :---: | :---: | :--- |
| `TARGET_DIRECTORY` | Positional | `.` (Current Directory) | Absolute or relative path to the repository root to be analyzed. |
| `impact <TARGET>` | Positional | N/A (impact mode) | Symbol name (e.g. `save_snapshot`) or source file path (e.g. `crates/codegraph-storage/src/db.rs`) to calculate blast radius, severity, and minimal tests. |
| `--persist` | Flag | Disabled (In-Memory) | Enables durable SQLite WAL persistence. Stores relational entities, graph edges, and compressed Zstandard snapshots inside `.codegraph/codegraph.db`. |
| `--help` | Flag | N/A | Displays CLI usage instructions and parameter flags. |

---

## 4. Usage Examples

### Example 1: In-Memory Fast Scan of Current Repository
Runs the full pipeline entirely in RAM without creating any disk artifacts:

```bash
cargo run -p codegraph-cli -- .
```

### Example 2: Analyzing an External Repository with SQLite Persistence
Analyzes an external Python or Rust project and saves a durable checkpoint to disk:

```bash
# Analyze a target Python backend and persist to .codegraph/codegraph.db
cargo run -p codegraph-cli -- "D:\work\salon\backend\app" --persist
```

### Example 3: Running Pre-Compiled Binary Directly
```powershell
# Windows PowerShell
.\target\release\codegraph.exe "C:\projects\my-rust-app" --persist
```

```bash
# Linux / macOS Bash
./target/release/codegraph /var/www/my-python-service --persist
```

### Example 4: Pre-Edit Change Impact Analysis (For AI Agents & Engineers)
Calculates the transitive blast radius and recommended tests before modifying a symbol or file:

```powershell
# Analyze blast radius of modifying a method
.\target\release\codegraph.exe impact save_snapshot "D:\work\codegraph-engine"

# Analyze impact on an entire source file
.\target\release\codegraph.exe impact "crates/codegraph-storage/src/db.rs" "D:\work\codegraph-engine"
```

---

## 5. Understanding the CLI Output

When `codegraph` executes, it prints a real-time structural summary report:

```text
============================================================
 CodeGraph Engine v0.1.0 - Full-Stack 5-Phase Pipeline
 Target Repository: D:\work\salon\backend\app
 Storage Mode:      Persistent WAL SQLite -> .\.codegraph\codegraph.db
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
name: CodeGraph Architectural Audit

on: [push, pull_request]

jobs:
  analyze:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Rust Toolchain
        uses: dtolnay/rust-toolchain@stable

      - name: Build CodeGraph CLI
        run: cargo build --release -p codegraph-cli

      - name: Run Repository Architecture Scan
        run: ./target/release/codegraph . --persist

      - name: Upload CodeGraph Checkpoint Artifact
        uses: actions/upload-artifact@v4
        with:
          name: codegraph-database
          path: .codegraph/codegraph.db
```

