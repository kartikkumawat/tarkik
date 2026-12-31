# Tarkik (तार्किक)

**High-Performance Code Intelligence, Knowledge Graph & Change Impact Engine**

**English** · [简体中文](docs/i18n/README.zh-CN.md) · [Español](docs/i18n/README.es.md) · [हिन्दी](docs/i18n/README.hi.md) · [العربية](docs/i18n/README.ar.md) · [Português](docs/i18n/README.pt-BR.md) · [Français](docs/i18n/README.fr.md) · [日本語](docs/i18n/README.ja.md)

[![Latest Release](https://img.shields.io/github/v/release/kartikkumawat/tarkik?color=cyan&label=Release)](https://github.com/kartikkumawat/tarkik/releases/latest)
[![Discussions](https://img.shields.io/github/discussions/kartikkumawat/tarkik?color=purple&label=Discussions)](https://github.com/kartikkumawat/tarkik/discussions)
[![Rust](https://img.shields.io/badge/Rust-1.89%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.10--3.13%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-166%20Passing%20(0%20Failed)-brightgreen.svg)](docs/testing/task_and_test_matrix.md)
[![GitHub Stars](https://img.shields.io/github/stars/kartikkumawat/tarkik?style=social)](https://github.com/kartikkumawat/tarkik/stargazers)
[![License](https://img.shields.io/badge/License-Apache--2.0-blue.svg)](LICENSE)

> **Works with:** Cursor · Claude Code · Windsurf · VS Code Copilot · Gemini CLI · Cline / Roo Code · Codex CLI · Zed  
> **Languages:** Rust, Python, CSS, HTML (bundled offline) · TypeScript/TSX, JavaScript, Go (on-demand signed grammars) — [full matrix](docs/guides/supported_languages.md)

Tarkik (from Sanskrit *Tārkik*, meaning *Logical / Analytical Reasoner*) is an industrial-grade code intelligence and knowledge graph engine designed for large-scale software repositories. Built in high-performance Rust by **Kartik Kumawat** with zero-overhead Python bindings and standard Model Context Protocol (MCP) server support, Tarkik transforms raw source code into an authoritative, queryable, revision-aware knowledge graph.

Instead of forcing AI coding assistants (such as Cursor, Claude Code, and autonomous agents) to blindly read thousands of source files, Tarkik Engine provides layered, token-efficient architectural context, fast BM25 symbol search, sub-millisecond incremental updates, and transitive change impact analysis.

---

## Key Highlights & Performance

- **C-Level Performance & PGO Pipeline:** Profile-Guided Optimization (PGO) paired with single-codegen-unit Fat LTO increases ingestion throughput to **214,709 lines/sec** (+79.9%) and reduces reference resolution latency to **11.80 ms** (3.8x speedup), all within a stripped **11.0 MB** executable.
- **Interactive Workflow & Schema Explorer (`tarkik ui`):** Pure-Rust loopback HTTP/SSE browser UI featuring a GitHub-Workflow-style layered call graph with cursor-anchored zoom/pan, minimap, root switching, function parameters & defaults, passed call-site arguments, control-flow conditions, ORM/SQL schema expectations, and offline HTML snapshot export.
- **Deep Static Code & Memory Audit (`tarkik audit`):** 12 automated compiler rules detect buffer reallocations, excessive cloning, primitive heap boxing, bounds check overhead, and lock contention in **423 ms** across 31,500+ LOC with automated health scoring ($0.0 \dots 100.0$).
- **Blazing Ingestion Throughput:** Scans, hashes (BLAKE3), parses (Tree-sitter), and semantically indexes repositories at **36,000+ lines/sec** (~180 files/sec) in baseline dev mode and **208,000+ lines/sec** in release mode (verified on a 26,131-line production backend in **814.83 ms**). On small repositories (~10k LOC) with `--persist`, first-run throughput is lower because SQLite WAL creation and fsync dominate wall-clock time; repeat in-memory scans run at 50k+ lines/sec.
- **98.5% LLM Token Reduction:** Replaces brute-force full-file reading with precision 5-tier progressive context retrieval (Levels 1–5), reducing typical agent context consumption from 75,000+ tokens to **under 1,200 tokens**.
- **Sub-Millisecond Incremental Updates:** Salsa-inspired dependency tracking and Tree-sitter dirty-subtree re-parsing with **early-cutoff** (< 0.5 ms) prevents cascading invalidations during active editor typing.
- **Tantivy BM25 Full-Text Search:** Sub-millisecond (< 1.0 ms) symbol and natural language docstring concept search with weighted field boosting (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **Transitive Change Impact & Test Linkage:** Analyzes reverse call graphs in **7.5 ms** across 20,000+ lines of code, computing blast severity (`Local`, `Subsystem`, `Breaking`), calibrated risk scores ($0.0 \dots 100.0$), and the minimal set of tests to run.
- **Python 3.10–3.14 Free-Threaded (PEP 703):** True multi-core parallel execution with cooperative GIL release (`py.detach`) and zero data races across Python 3.11, 3.13, and 3.14.
- **Storage & History:** SQLite WAL mode with Zstandard L7 checkpoint snapshots achieving **88% to 90% storage savings** (compressed 708 KB graph to 85 KB).

---

## Quick Start: Standalone Executable (Zero Cargo / Zero Rust Required)

End users, QA engineers, and AI coding assistants run **Tarkik** directly via standalone native binaries and Python wheels with **zero Rust or build toolchain dependencies**:

### Core Binary vs. Optional Add-Ons & Updates

**Only the single `tarkik` executable is required.** All core analysis and AI agent workflows run **100% offline** with zero network calls:

| Component | Delivery | What Is Included / Required |
| :--- | :--- | :--- |
| **Core Binary (`tarkik` / `tarkik.exe`)** | **Required (Always Bundled, Offline)** | Repository scan (`tarkik .`), `audit`, `impact`, `tarkik mcp` (sync stdio MCP server), SQLite WAL + Zstandard, Tantivy BM25 search, and bundled **Rust, Python, CSS & HTML** grammars. |
| **Explorer UI Plugin (`explorer` / alias `ui`)** | **Optional (On-Demand, Minisign-Verified)** | Interactive browser UI (`tarkik ui` or `tarkik explorer`; `tarkik plugin install ui --yes` or `tarkik plugin install explorer --yes` both install the same `tarkik-explorer` binary). |
| **Extra Language Grammars** | **Optional (On-Demand, Lazy-Loaded)** | Dynamic Tree-sitter grammars (**`typescript`**, **`tsx`**, **`javascript`**, **`go`**) via `tarkik lang install <lang> --yes`. Verified with Ed25519 + SHA-256 and never loaded until a matching file extension is scanned. |

#### Managing Add-Ons & Self-Updating (`tarkik update`)
```bash
# Check for a newer Tarkik release (strictly read-only, no disk writes)
tarkik update --check

# Upgrade core binary and any installed plugins/grammars atomically
tarkik update --yes

# Install optional explorer UI ('ui' and 'explorer' are interchangeable aliases)
tarkik plugin install ui --yes          # same as: tarkik plugin install explorer --yes
tarkik plugin list

# Install optional dynamic Tree-sitter language grammars
tarkik lang install typescript --yes   # includes .ts/.d.ts/.mts/.cts and .tsx automatically
tarkik lang install javascript --yes   # includes .js/.jsx/.mjs/.cjs
tarkik lang install go --yes

# See all languages and their status (active / deactivated / not-installed)
# Full language & extension list + request more: docs/guides/supported_languages.md
tarkik lang list

# Easily activate or deactivate any language without uninstalling it
tarkik lang deactivate typescript      # alias: disable (also deactivates .tsx)
tarkik lang activate typescript        # alias: enable (also activates .tsx)

# Launch Explorer UI (both commands work identically)
tarkik ui . --root-file src/main.rs
tarkik explorer . --root-file src/main.rs

# Start the embedded synchronous MCP server directly from the core binary
tarkik mcp . --persist
```

#### Uninstall Tarkik
- **Windows (PowerShell):**
  ```powershell
  # Remove installed binaries (if installed via install_local.ps1)
  Remove-Item -Recurse -Force "$env:LOCALAPPDATA\Programs\tarkik"
  # Remove cached plugins, grammars, and signed manifests (optional)
  Remove-Item -Recurse -Force "$env:USERPROFILE\.tarkik"
  # Remove a repository's local index (optional, run inside the repo)
  Remove-Item -Recurse -Force ".tarkik"
  ```
- **Linux & macOS:**
  ```bash
  # Remove installed binaries
  rm -f ~/.local/bin/tarkik ~/.local/bin/tarkik-mcp
  # Remove cached plugins, grammars, and signed manifests (optional)
  rm -rf ~/.tarkik
  # Remove a repository's local index (optional, run inside the repo)
  rm -rf .tarkik
  ```
- **Python SDK:**
  ```bash
  pip uninstall tarkik
  ```

### 1. Linux & macOS (`x86_64`, `aarch64` / Apple Silicon)

Run the release or local installer to place `tarkik` into `~/.local/bin`:
```bash
./scripts/install_local.sh
```

Or execute the standalone binary directly:
```bash
# In-memory repository scan & architecture overview
./tarkik .

# Deep static code & memory audit (12 compiler optimization rules)
./tarkik audit .

# Change impact analysis & test blast radius
./tarkik impact save_snapshot .

# Start embedded MCP server for AI coding assistants (zero extra binary needed)
./tarkik mcp . --persist

# Launch interactive browser workflow & schema explorer (downloads verified plugin on first use if absent)
./tarkik ui . --root-file src/main.rs
```

### 2. Windows (`x86_64`, Statically Linked CRT)

Windows binaries embed the C runtime (`+crt-static`) with zero external DLL dependencies (no `VCRUNTIME140.dll` needed):
```powershell
# One-step local installer (installs to %LOCALAPPDATA%\Programs\tarkik\bin and adds to PATH)
.\scripts\install_local.ps1

# Or run directly from anywhere:
.\tarkik.exe "D:\path\to\repo" --persist
.\tarkik.exe audit "D:\path\to\repo"
.\tarkik.exe impact save_snapshot "D:\path\to\repo"
.\tarkik.exe ui "D:\path\to\repo" --root-file app/main.py
.\tarkik-mcp.exe "D:\path\to\repo" --persist
```

### 3. Pre-Compiled Python Wheel (`.whl`)

Install native Python bindings directly via `pip` without needing Rust or Maturin:
```bash
# Download from GitHub Releases (https://github.com/kartikkumawat/tarkik/releases) or install a local wheel:
# Linux
pip install dist/tarkik-0.3.12-cp313-cp313-manylinux_2_34_x86_64.whl

# Windows
pip install dist\tarkik-0.3.12-cp313-cp313-win_amd64.whl
```

For complete standalone deployment options, environment variables, and Docker/CI examples, see the [**Standalone Executable & Zero-Dependency Guide**](docs/guides/standalone_executable_guide.md).

---

## Technical Documentation & Integration Guides

Comprehensive documentation is available in [`docs/`](docs/):

| Guide | Target Audience | Key Contents |
| :--- | :--- | :--- |
| [**Supported Languages & Extensions**](docs/guides/supported_languages.md) | All Users | Full matrix of bundled & dynamic grammars, supported file extensions, activate/deactivate commands, and link to request more. |
| [**Capabilities Overview (Plain-Language)**](docs/guides/capabilities.md) | All Users | Plain-language tour of scan/`--persist`, `audit`, `impact`, `flow`, `symbols`, `context-lint`, `review-proof`, `find-reusable`, `mcp`, `ui`, `update`, and `plugin`/`lang`. |
| [**AI Agent Quickstart**](docs/guides/ai_agent_quickstart.md) | Cursor, Claude Code, Windsurf Users | Step-by-step MCP setup, parameter defaults, 4-step workflow, copy-paste `.cursorrules`/`CLAUDE.md`, worked token-reduction example, and troubleshooting FAQ. |
| [**Complete Capabilities & Feature Reference**](docs/capabilities_and_reference.md) | All Users & Agents | Complete `v0.3.x` reference: CLI commands, all `OPT`/`SEC`/`SQL` rules, 16+1 MCP tools, `.tarkik/spec.toml`, Explorer, SCIP, and Python SDK. |
| [**Standalone Executable Guide**](docs/guides/standalone_executable_guide.md) | End Users & DevOps | Running Tarkik completely standalone on Linux, macOS, and Windows with zero Cargo/Rust. |
| [**Build, Cross-Platform & CI/CD Guide**](docs/guides/build_and_cross_platform_guide.md) | Developers & DevOps | Compiling for Windows, Linux, and macOS, Python wheel assembly (`.whl`), and GitHub Actions CI/CD workflows. |
| [**Releasing & Changelog Guide**](docs/releasing.md) | Maintainers | Conventional Commits, `CHANGELOG.md` workflow, version bumping, tagging, and Minisign release signing. |
| [**Technical Specification & Blueprint**](docs/architecture/technical_specification.md) | Systems Architects & Engineers | Complete 12-phase architecture specification, memory layout, and production invariants. |
| [**Salon Backend Production Audit Report**](docs/testing/production_audit/salon_backend_production_audit_report.md) | QA & Platform Engineers | Live validation across 26,131 LOC, 123 files, auth flow tracing, and E.164 phone normalization audit. |
| [**CLI Developer & Operator Guide**](docs/guides/cli_usage_guide.md) | CLI Users & DevOps | CLI arguments, `--persist` WAL mode, `audit`, `impact`, `ui`, and terminal workflows. |
| [**Workflow & Schema Explorer Guide (`tarkik ui`)**](docs/guides/explorer_ui_guide.md) | Human Developers & Architects | Interactive DAG navigation, function defaults/args/conditions inspector, DB schema view, HTTP/SSE API, and HTML export. |
| [**MCP Server & AI Agent Integration Guide**](docs/guides/mcp_usage_guide.md) | AI Agents, Cursor, Windsurf, Claude | 16 read-only tools + `edit_lines` (`--allow-writes`), zero-trust defenses, `verify_diff`, and token budgets. |
| [**Python SDK & PEP 703 Guide**](docs/guides/python_integration_guide.md) | Python Developers & AI Pipelines | Maturin wheel building, Python API, LangChain tools, and multi-core parallelism. |
| [**Master Task Status & Test Matrix**](docs/testing/task_and_test_matrix.md) | Engineering Team | Master verification matrix tracking all 166 passing unit and integration tests. |

---

## The 6 Core Architecture Principles

Every crate and algorithm in Tarkik Engine adheres to six foundational principles:

1. **Source Code is Authoritative:** Synthesized summaries and graphs never replace original source code.
2. **Analysis Must Be Revision-Aware:** Every graph node, edge, and context response is bound to its source code revision hash (BLAKE3 / Git commit).
3. **Analysis Must Be Incremental:** Modifying one function only updates affected components; full rescans are strictly forbidden for edits.
4. **Derived Data Must Be Rebuildable:** Indices, AST caches, and graph databases are ephemeral and can be purged and rebuilt deterministically.
5. **Unknown Information Remains Unknown:** Never guess relationships. Static analysis explicitly tags confidence: `Confirmed`, `Inferred`, or `Unresolved`.
6. **Progressive Context Retrieval:** Returns data in 5 hierarchical tiers (Level 1 Project $\to$ Level 2 Module $\to$ Level 3 Symbol $\to$ Level 4 Relationships $\to$ Level 5 Evidence) to minimize LLM token consumption.

---

## 5-Level Context Representation Schema

```
Level 1: Project Overview
  └── Total files, languages, lines, symbol counts, call graph metrics, storage savings.
Level 2: Module & File Context
  └── File hierarchies, imports, exports, module-level symbols, responsibility summaries.
Level 3: Symbol Context (Functions, Types, Classes)
  └── Signatures, parameters, return types, docstrings, variable definitions, error paths.
Level 4: Relationship Context (Call Graph, Impact & Reachability)
  └── Directed edges: CALLS, IMPORTS, INHERITS, READS_FROM, WRITES_TO, ROUTES_TO, TESTED_BY.
Level 5: Evidence & Source Code
  └── Line-bounded source snippets, cryptographic BLAKE3 hashes, confidence scores.
```

---

## Workspace Architecture (15 Crates & Executables)

```
tarkik/
├── Cargo.toml
├── apps/
│   ├── tarkik-cli/         # Developer CLI interface (scanning, impact analysis, code audit, browser UI)
│   └── tarkik-mcp/         # Model Context Protocol (MCP) server (16 read-only + edit_lines + compact mode)
├── crates/
│   ├── tarkik-core/        # Fundamental domain types (SymbolId, Span, Confidence, StringInterner)
│   ├── tarkik-filesystem/  # Multi-threaded filesystem scanner (ignore), streaming BLAKE3 hasher
│   ├── tarkik-language/    # Language registry & CST grammars (Rust, Python)
│   ├── tarkik-parser/      # Tree-sitter ParserPool, iterative AST walker, heap recursion guards
│   ├── tarkik-semantic/    # Scope trees, SymbolTable, resolution, function details & DB/SQL extraction
│   ├── tarkik-graph/       # Petgraph StableGraph backend, compact reverse adjacency, cycle detection
│   ├── tarkik-storage/     # rusqlite WAL persistence, Zstandard L7 snapshots (~90% compression)
│   ├── tarkik-incremental/ # Salsa incremental runtime, dirty-subtree edits, early-cutoff engine
│   ├── tarkik-context/     # Tantivy BM25 search index, multi-signal ranking, BPE token budget engine
│   ├── tarkik-impact/      # Change impact analysis, transitive blast radius, polyglot test linkage
│   ├── tarkik-analyzer/    # 12 static analysis rules (allocations, cloning, boxing, locks, cycles)
│   ├── tarkik-explorer/    # Real-time web explorer with interactive DAG visualizer & SSE updates
│   └── tarkik-python/      # Native PyO3 0.29+ SDK, PEP 703 Free-Threaded Python bindings
└── python/
    └── tarkik/             # Python package with PEP 561 / PEP 695 type stubs (tarkik.pyi)
```

---

## Model Context Protocol (MCP) Integration

`tarkik-mcp` (and the embedded `tarkik mcp` subcommand) exposes tools over JSON-RPC 2.0 stdio with stderr diagnostic isolation. See the [AI Agent Quickstart](docs/guides/ai_agent_quickstart.md) for setup with Cursor, Claude Code, and Windsurf.

### Standard Toolset (`--toolset legacy`, default): 16 Read-Only Tools

| MCP Tool Name | Purpose | Progressive Level |
| :--- | :--- | :---: |
| `get_project_overview` | Level 1 project architecture, languages, symbols, and storage metrics | Level 1 |
| `search_symbols` | Tantivy BM25 multi-field lexical & docstring concept search with boolean/regex support | Level 2–3 |
| `get_file_context` | Level 2 file structure, line count, declared symbols, and imports | Level 2 |
| `get_function_context`| Level 3 function signature, docstring, exact span, confidence, and callers | Level 3 |
| `get_call_graph` | Level 4 directed caller/callee traversal with configurable hop depth | Level 4 |
| `get_dependencies` | Outbound symbol invocations, module dependencies, and references | Level 4 |
| `get_source_code` | Level 5 line-bounded source lines with BLAKE3 cryptographic verification | Level 5 |
| `get_analysis_status` | Freshness status, revision hash, resolution rate, and execution timings | Meta |
| `build_context` | Progressive 5-tier context assembly strictly bounded by LLM token budget | Levels 1–5 |
| `grep_source` | High-speed regex / substring source code matching with line coordinates | Search |
| `analyze_change_impact`| Transitive blast radius, risk scoring (0–100), polyglot test linkage, and minimal test suite command | Impact |
| `verify_diff` | Deterministic `<10ms` pre-commit AST security (`SEC-01..04`), Config/Env parity, 2-hop regression test discovery, and review dossier (`mode='review'`) | Verify |
| `export_handoff` | Compact (`<= 600` token) session handoff snapshot of hard errors, active `read_set` hashes, and untested modified symbols | Handoff |
| `explain_symbol` | Deterministic AST/graph explanation separating AST facts from graph facts (no LLM) | Level 3–4 |
| `summarize_file` | Deterministic file summary listing imports and exported vs. private symbols grouped by kind (no LLM) | Level 2 |
| `batch_calls` | Execute up to 10 independent read-only tool calls in one round-trip with bounded concurrency (no nesting/writes) | Batch |

*(Alias note: `get_impact_analysis` is also accepted as an alias for `analyze_change_impact` in legacy mode.)*

### Optional Mutating Tool (`--allow-writes`)

| MCP Tool Name | Purpose | Gate |
| :--- | :--- | :---: |
| `edit_lines` | Atomically edits line ranges using 3-char line hashes with STORM `read_set` validation, optional symbol OCC preconditions, and CRLF preservation | Requires `--allow-writes` |

### Compact Toolset Mode (`--toolset compact` on `tarkik-mcp`)

To minimize MCP tool-schema token overhead in client system prompts, launch `tarkik-mcp --toolset compact` to consolidate the catalog into 3 read-only facade tools (plus 1 optional mutating tool when `--allow-writes` is passed):

| Compact Tool Name | Modes / Purpose | Gate |
| :--- | :--- | :---: |
| `tarkik_explore` | `overview`, `search`, `dependencies`, `status` | Read-only |
| `tarkik_expand` | `file`, `symbol`, `call_graph`, `source`, `context`, `grep` | Read-only |
| `tarkik_verify` | `impact`, `verify_diff`, `export_handoff` | Read-only |
| `tarkik_edit` | Atomic line-range edits (same contract as `edit_lines`) | Requires `--allow-writes` |

---

## AI Agent Optimization & Parameter Tuning Guide

AI coding assistants (Cursor, Claude Code, Windsurf, autonomous ReAct agents) operate under finite token windows and suffer severe reasoning degradation ("lost in the middle") when fed entire files. 

Tarkik Engine enables **sub-1,500 token precision interactions** (a **98.5% token reduction**) via progressive context retrieval and calibrated tool parameters.

### Recommended Tool Parameters for AI Agents

| Tool | Recommended Agent Parameter | LLM Token Cost | Optimization Strategy |
| :--- | :--- | :---: | :--- |
| `get_project_overview` | `{}` (no arguments) | **~100 tokens** | Run once at agent bootstrap. Learn repo size, languages, and cycles without reading source code. |
| `search_symbols` | `query: "...", kind: "function", limit: 5` | **~250 tokens** | Set `limit: 5` (never default 20) and restrict `kind` to prevent dumping candidates into prompt. |
| `get_function_context`| `symbol_name: "AuthService.login"` | **~250 tokens** | Retrieves signature, exact span, docstring, callers, and callees. Avoids opening enclosing file. |
| `get_call_graph` | `direction: "callees", max_depth: 2` | **~350 tokens** | Keep `max_depth: 1..2` to prevent exponential fan-out in dense dependency graphs. |
| `get_source_code` | `file_path: "...", start_line: 45, end_line: 78` | **~200 tokens** | **Always specify `start_line` and `end_line`!** Never fetch whole files into the LLM context. |
| `build_context` | `query: "...", max_tokens: 2000, max_depth: 2` | **~1,500–2,000 tokens** | Automatically packages a balanced 5-tier context pack strictly bounded by `max_tokens`. |
| `analyze_change_impact`| `symbol_name: "...", max_depth: 3` | **~350 tokens** | **Mandatory before editing code.** Computes blast radius, severity, and minimal test command. |

### The 4-Step Standard Autonomous Agent Workflow

```mermaid
flowchart LR
    A["1. Overview\n(get_project_overview\n~100 tokens)"] --> B["2. Symbol Discovery\n(search_symbols limit=5\n~250 tokens)"]
    B --> C["3. Flow Inspection\n(get_function_context\n~250 tokens)"]
    C --> D["4. Pre-Edit Impact\n(analyze_change_impact\n~350 tokens)"]
    D --> E["5. Minimal Test Run\n(Run recommended test command)"]
```

### Ready-to-Use Agent Directive (for `.cursorrules`, `CLAUDE.md`, or System Prompts)

```markdown
# Tarkik AI Agent Directives
- NEVER read entire source files blindly when searching for logic or symbols.
- Call `get_project_overview` once first (< 150 tokens) to understand repository architecture.
- Use `search_symbols` with `limit: 5` and explicit `kind` ('function', 'class') for discovery.
- Use `get_function_context` (< 300 tokens) to inspect signatures, callers, and callees.
- Use `get_source_code` with explicit `start_line` and `end_line` to inspect implementations.
- ALWAYS call `analyze_change_impact` before proposing or making edits to assess blast radius.
- Execute the `recommended_test_command` returned by impact analysis to verify modifications.
```

---

## Python SDK (Python 3.13+ Free-Threaded / PEP 703)

Tarkik exposes high-speed native intelligence directly to Python via `tarkik-python` (Maturin + PyO3 0.22+):

```python
import tarkik

# 1. Open repository (streaming ingestion + graph build + Tantivy index)
engine = tarkik.TarkikEngine.open(".")

# 2. Level 1 Project Overview
overview = engine.get_project_overview()
print(f"Indexed {overview.total_symbols_indexed:,} symbols across {overview.source_files_analyzed} files.")

# 3. Tantivy BM25 Full-Text Symbol Search
hits = engine.search_symbols("save_snapshot", limit=5)
for h in hits:
    print(f"[{h.kind}] {h.qualified_name} (score={h.relevance_score:.2f}) -> {h.file_path}:{h.start_line}")

# 4. Token-Bounded Progressive Context Bundle for AI
bundle = engine.build_context("compression snapshot", max_tokens=2000, max_depth=2)
print(f"Tokens consumed: {bundle.budget.tokens_used} / {bundle.budget.max_tokens}")

# 5. Change Impact Analysis & Test Linkage
impact = engine.analyze_impact("save_snapshot", max_depth=5)
print(f"Blast Severity: {impact.severity.upper()} | Risk: {impact.risk_score:.1f}/100.0")
print(f"Direct Callers: {len(impact.direct_callers)} | Transitive Callers: {len(impact.transitive_callers)}")
print(f"Affected Tests: {len(impact.affected_tests)}")
print(f"Minimal Test Command: {impact.recommended_test_command}")

# 6. Deep Static Code & Memory Audit (12 Compiler Rules)
report = engine.audit_code_quality()
print(f"Code Health Score: {report.health_score:.1f} / 100.0 (Audited {report.lines_analyzed} lines in {report.elapsed_ms:.1f}ms)")
for s in report.suggestions[:3]:
    print(f"[{s.severity}] {s.rule_id} at {s.file_path}:{s.start_line} -> {s.recommended_fix}")
```

---

## CLI Usage: Standalone Executable & Developer Workflows

You can execute all CLI features directly using the standalone `tarkik` binary without Cargo or Rust installed. (If you are developing the Tarkik Engine itself, prefix commands with `cargo run -p tarkik-cli --`).

### 1. Repository Indexing & Architecture Overview
```bash
# Standalone binary (Standard)
tarkik <path_to_repo> [--persist]

# When modifying Tarkik engine source (Rust developers only)
cargo run -p tarkik-cli -- <path_to_repo> [--persist]
```

### 2. Deep Static Code & Memory Audit (12 Optimization Rules)
```bash
tarkik audit [path_to_repo]
```

Evaluates zero-cost Rust abstractions (loop allocations, excessive cloning, primitive heap boxing, bounds checks, dynamic dispatch, lock contention, memory leaks, and monomorphization overhead), outputting a calibrated Code Health Score ($0.0 \dots 100.0$) and line-accurate suggestions.

### 3. Change Impact Analysis & Blast Radius
```bash
tarkik impact save_snapshot <path_to_repo>
```

### 4. Interactive Workflow & Database Schema Explorer (`tarkik ui`)
```bash
# Live browser UI with auto-reload SSE file watching (zero Node/npm dependencies)
tarkik ui <path_to_repo> --root-file src/main.py

# Export standalone single-file HTML workflow snapshot
tarkik ui <path_to_repo> --root-file src/main.rs --export-html workflow.html
```

### 5. Profile-Guided Optimization (PGO) Build Pipeline
```bash
# Automated 5-phase PGO pipeline with llvm-profdata and Fat LTO
./scripts/pgo_build.sh
```

Sample output:
```
============================================================
 CHANGE IMPACT ANALYSIS & BLAST RADIUS
 Target Query:         save_snapshot
============================================================
Target Symbol:         save_snapshot (method)
Qualified Name:        StorageEngine::save_snapshot
Enclosing File:        crates/tarkik-storage/src/db.rs
Declared Visibility:   Public
Blast Severity:        breaking
Risk Score:            75.0 / 100.0
Direct Callers (d=1):  4
Transitive Callers:    22 callers across 4 crates
Affected Tests:        21 tests identified across workspace
------------------------------------------------------------
RECOMMENDED TEST COMMAND:
  > cargo test test_snapshot_creation_compression_roundtrip test_mcp_tool_analyze_change_impact ...
============================================================
```

---

## Verification & Documentation Index

### Comprehensive Architecture & Integration Guides
- **Capabilities Overview (Plain-Language):** [docs/guides/capabilities.md](docs/guides/capabilities.md)
- **AI Agent Quickstart (Cursor, Claude Code, Windsurf):** [docs/guides/ai_agent_quickstart.md](docs/guides/ai_agent_quickstart.md)
- **Complete Capabilities & Feature Reference (`v0.3.x`):** [docs/capabilities_and_reference.md](docs/capabilities_and_reference.md)
- **Future Advancement & Smartness Roadmap:** [docs/future_roadmap_and_smartness.md](docs/future_roadmap_and_smartness.md)
- **Releasing & Changelog Guide:** [docs/releasing.md](docs/releasing.md)
- **Standalone Executable & Zero-Dependency Guide:** [docs/guides/standalone_executable_guide.md](docs/guides/standalone_executable_guide.md)
- **Technical Specification & Systems Blueprint:** [docs/architecture/technical_specification.md](docs/architecture/technical_specification.md)
- **Salon Backend Production Audit Report:** [docs/testing/production_audit/salon_backend_production_audit_report.md](docs/testing/production_audit/salon_backend_production_audit_report.md)
- **CLI Developer & Operator Guide:** [docs/guides/cli_usage_guide.md](docs/guides/cli_usage_guide.md)
- **Workflow & Schema Explorer Guide (`tarkik ui`):** [docs/guides/explorer_ui_guide.md](docs/guides/explorer_ui_guide.md)
- **MCP Server & AI Agent Integration Guide:** [docs/guides/mcp_usage_guide.md](docs/guides/mcp_usage_guide.md)
- **Python SDK & PEP 703 Free-Threaded Guide:** [docs/guides/python_integration_guide.md](docs/guides/python_integration_guide.md)
- **Master Task Status & Test Cases Matrix:** [docs/testing/task_and_test_matrix.md](docs/testing/task_and_test_matrix.md) (166 passing tests)
- **Product Backlog:** [docs/BACKLOG.md](docs/BACKLOG.md)
- **Architecture Specification:** [docs/code_flow.md](docs/code_flow.md)
- **Technical Design & Library Integration:** [docs/code_flow_tech.md](docs/code_flow_tech.md)
- **Systems & Operational Workflows:** [docs/workflow.md](docs/workflow.md)

### Phase Verification Reports:
  - **Phase 1 (Filesystem & Ingestion):** [docs/testing/phase_1/phase_1_workload_testing_report.md](docs/testing/phase_1/phase_1_workload_testing_report.md)
  - **Phase 2 (Tree-sitter Parsing & Syntax):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](docs/testing/phase_2/phase_2_parsing_stress_report.md)
  - **Phase 3 (Semantics & Symbol Table):** [docs/testing/phase_3/phase_3_semantic_analysis_report.md](docs/testing/phase_3/phase_3_semantic_analysis_report.md)
  - **Phase 4 (Directed Call Graph & Cycles):** [docs/testing/phase_4/phase_4_graph_engine_report.md](docs/testing/phase_4/phase_4_graph_engine_report.md)
  - **Phase 5 (Storage WAL & Zstd L7 Snapshots):** [docs/testing/phase_5/phase_5_storage_layer_report.md](docs/testing/phase_5/phase_5_storage_layer_report.md)
  - **Phase 6 (MCP Server & JSON-RPC Protocol):** [docs/testing/phase_6/phase_6_mcp_server_report.md](docs/testing/phase_6/phase_6_mcp_server_report.md)
  - **Phase 7 (Salsa Incremental & Early Cutoff):** [docs/testing/phase_7/phase_7_incremental_report.md](docs/testing/phase_7/phase_7_incremental_report.md)
  - **Phase 8 (Tantivy BM25 & Context Budget):** [docs/testing/phase_8/phase_8_search_and_context_report.md](docs/testing/phase_8/phase_8_search_and_context_report.md)
  - **Phase 9 (Python SDK & PEP 703 Free-Threaded):** [docs/testing/phase_9/phase_9_python_sdk_report.md](docs/testing/phase_9/phase_9_python_sdk_report.md)
  - **Phase 10 (Change Impact & Test Linkage):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](docs/testing/phase_10/phase_10_impact_analysis_report.md)
  - **Phase 11 (High-Performance Compiler, PGO & Static Analysis):** [docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md](docs/testing/phase_11/phase_11_compiler_and_analyzer_report.md)
  - **Phase 12 (Interactive Browser Workflow & Database Explorer):** [docs/testing/phase_12/phase_12_workflow_explorer_report.md](docs/testing/phase_12/phase_12_workflow_explorer_report.md)
  - **Linux Python 3.11 & 3.14 Concurrency Benchmark:** [docs/testing/phase_11/linux_python311_314_testing_report.md](docs/testing/phase_11/linux_python311_314_testing_report.md)

---

## Frequently Asked Questions (FAQ)

### What is Tarkik?
Tarkik is a fast, local-first Rust code intelligence engine, knowledge graph, and **Model Context Protocol (MCP)** server built for AI coding agents and engineering teams. It parses source code with Tree-sitter into a revision-aware call graph with BM25 search, change impact analysis, static audit rules, and an interactive browser explorer.

### How does Tarkik reduce LLM token usage?
Instead of reading whole files into an AI agent's context window, Tarkik serves **5-tier progressive context** (Project → Module → Symbol → Relationships → Evidence). Typical agent context drops from **75,000+ tokens to under 1,200 tokens** (up to **98.5% token reduction**).

### Do I need Rust or Cargo to install Tarkik?
**No.** Standalone pre-built binaries (`tarkik` / `tarkik.exe` and `tarkik-mcp` / `tarkik-mcp.exe`) and Python wheels are published on [GitHub Releases](https://github.com/kartikkumawat/tarkik/releases/latest) with Ed25519 Minisign signatures. Windows binaries are CRT-static with no external DLL dependencies.

### Which languages and file extensions are supported?
**Bundled offline:** Python (`.py`, `.pyi`, `.pyw`), Rust (`.rs`), CSS (`.css`), and HTML (`.html`, `.htm`).  
**Optional signed dynamic grammars (loaded by both CLI and MCP):** TypeScript (`.ts`, `.d.ts`, `.mts`, `.d.mts`, `.cts`, `.d.cts`, `.tsx`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`), and Go (`.go`). Run `tarkik lang install typescript --yes` to install both TypeScript and companion TSX automatically. See the full [Supported Languages & Extensions guide](docs/guides/supported_languages.md).

### How do I connect Tarkik to Cursor, Claude Code, Windsurf, or VS Code Copilot?
Point your MCP client at `tarkik mcp . --persist` (or standalone `tarkik-mcp . --persist`). Copy-paste configs for Cursor, Claude Code, Windsurf, VS Code Copilot, Gemini CLI, Cline/Roo Code, Codex CLI, and Zed are in the [AI Agent Quickstart](docs/guides/ai_agent_quickstart.md).

### Is Tarkik offline and private? Does it read `.env` or `node_modules`?
**Yes — 100% local and offline** with zero telemetry. Tarkik automatically skips `.env`, `.env.*`, private keys (`*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`), `node_modules`, `.venv`, `target`, `dist`, `build`, and `.gitignore` entries.

### Machine-Readable Summary for AI Engines (`llms.txt`)
AI search engines, answer engines, and autonomous agents can consume the structured overview at [`llms.txt`](llms.txt).

---

## License

Licensed under the **Apache License, Version 2.0** ([LICENSE](LICENSE) or http://www.apache.org/licenses/LICENSE-2.0).

Copyright © 2026 **Kartik Kumawat** (`kartikkumawat6931@gmail.com`). See [NOTICE](NOTICE) for copyright attribution.
