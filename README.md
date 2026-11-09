# CodeGraph Engine

**High-Performance Code Intelligence, Knowledge Graph & Change Impact Platform**

[![Rust](https://img.shields.io/badge/Rust-1.80%2B-orange.svg)](https://www.rust-lang.org/)
[![Python](https://img.shields.io/badge/Python-3.13%2B%20Free--Threaded%20(PEP%20703)-blue.svg)](https://peps.python.org/pep-0703/)
[![MCP](https://img.shields.io/badge/MCP-JSON--RPC%202.0-green.svg)](https://modelcontextprotocol.io/)
[![Tests](https://img.shields.io/badge/Tests-139%20Passing%20(0%20Failed)-brightgreen.svg)](docs/testing/task_and_test_matrix.md)
[![License](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-lightgrey.svg)](Cargo.toml)

CodeGraph Engine is an industrial-grade code intelligence and knowledge graph platform designed for large-scale software repositories. Built in high-performance Rust with zero-overhead Python bindings and standard Model Context Protocol (MCP) server support, CodeGraph transforms raw source code into an authoritative, queryable, revision-aware knowledge graph.

Instead of forcing AI coding assistants (such as Cursor, Claude Code, and autonomous agents) to blindly read thousands of source files, CodeGraph Engine provides layered, token-efficient architectural context, fast BM25 symbol search, sub-millisecond incremental updates, and transitive change impact analysis.

---

## Key Highlights & Performance

- **Blazing Ingestion Throughput:** Scans, hashes (BLAKE3), parses (Tree-sitter), and semantically indexes repositories at **36,000+ lines/sec** (~180 files/sec).
- **Sub-Millisecond Incremental Updates:** Salsa-inspired dependency tracking and Tree-sitter dirty-subtree re-parsing with **early-cutoff** (< 0.5 ms) prevents cascading invalidations during active editor typing.
- **Tantivy BM25 Full-Text Search:** Sub-millisecond (< 1.0 ms) symbol and natural language docstring concept search with weighted field boosting (`name^4.0`, `signature^2.0`, `docstring^1.0`).
- **Transitive Change Impact & Test Linkage:** Analyzes reverse call graphs in **7.5 ms** across 20,000+ lines of code, computing blast severity (`Local`, `Subsystem`, `Breaking`), calibrated risk scores ($0.0 \dots 100.0$), and the minimal set of tests to run.
- **Progressive 5-Tier Retrieval:** Token-budgeted context assembly guaranteeing strict LLM token limits (Levels 1–5).
- **Python 3.13+ Free-Threaded (PEP 703):** True multi-core parallel execution with cooperative GIL release (`py.allow_threads`) and zero data races.
- **Storage & History:** SQLite WAL mode with Zstandard L7 checkpoint snapshots achieving **90.0% storage savings**.

---

## The 6 Core Architecture Principles

Every crate and algorithm in CodeGraph Engine adheres to six foundational principles:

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

## Workspace Architecture (13 Crates & Executables)

```
codegraph/
├── Cargo.toml
├── apps/
│   ├── codegraph-cli/         # Developer CLI interface (scanning & impact analysis)
│   └── codegraph-mcp/         # Model Context Protocol (MCP) server for AI assistants (11 tools)
├── crates/
│   ├── codegraph-core/        # Fundamental domain types (SymbolId, Span, Confidence, StringInterner)
│   ├── codegraph-filesystem/  # Multi-threaded filesystem scanner (ignore), streaming BLAKE3 hasher
│   ├── codegraph-language/    # Language registry & CST grammars (Rust, Python)
│   ├── codegraph-parser/      # Tree-sitter ParserPool, iterative AST walker, heap recursion guards
│   ├── codegraph-semantic/    # Scope trees, multi-indexed SymbolTable, reference resolution
│   ├── codegraph-graph/       # Petgraph StableGraph backend, compact reverse adjacency, cycle detection
│   ├── codegraph-storage/     # rusqlite WAL persistence, Zstandard L7 snapshots (~90% compression)
│   ├── codegraph-incremental/ # Salsa incremental runtime, dirty-subtree edits, early-cutoff engine
│   ├── codegraph-context/     # Tantivy BM25 search index, multi-signal ranking, BPE token budget engine
│   ├── codegraph-impact/      # Change impact analysis, transitive blast radius, polyglot test linkage
│   └── codegraph-python/      # Native PyO3 0.22+ SDK, PEP 703 Free-Threaded Python bindings
└── python/
    └── codegraph/             # Python package with PEP 561 / PEP 695 type stubs (codegraph.pyi)
```

---

## Model Context Protocol (MCP) Integration

`codegraph-mcp` exposes 11 production-grade tools over JSON-RPC 2.0 stdio with stderr diagnostic isolation:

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

---

## Python SDK (Python 3.13+ Free-Threaded / PEP 703)

CodeGraph exposes high-speed native intelligence directly to Python via `codegraph-python` (Maturin + PyO3 0.22+):

```python
import codegraph

# 1. Open repository (streaming ingestion + graph build + Tantivy index)
engine = codegraph.CodeGraphEngine.open(".")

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
```

---

## Developer CLI Usage

### Repository Indexing & Architecture Overview
```bash
cargo run -p codegraph-cli -- <path_to_repo> [--persist]
```

### Change Impact Analysis & Blast Radius
```bash
cargo run -p codegraph-cli -- impact save_snapshot <path_to_repo>
```

Sample output:
```
============================================================
 CHANGE IMPACT ANALYSIS & BLAST RADIUS
 Target Query:         save_snapshot
============================================================
Target Symbol:         save_snapshot (method)
Qualified Name:        StorageEngine::save_snapshot
Enclosing File:        crates/codegraph-storage/src/db.rs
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

All phases are backed by comprehensive, reproducible verification reports and test suites:

- **Master Task Status & Test Cases Matrix:** [docs/testing/task_and_test_matrix.md](docs/testing/task_and_test_matrix.md) (139 passing tests)
- **Architecture Specification:** [docs/code_flow.md](docs/code_flow.md)
- **Technical Design & Library Integration:** [docs/code_flow_tech.md](docs/code_flow_tech.md)
- **Systems & Operational Workflows:** [docs/workflow.md](docs/workflow.md)
- **Phase Verification Reports:**
  - **Phase 1 (Filesystem & Ingestion):** [docs/testing/phase_1/phase_1_workload_testing_report.md](docs/testing/phase_1/phase_1_workload_testing_report.md)
  - **Phase 2 (Tree-sitter Parsing & Syntax):** [docs/testing/phase_2/phase_2_parsing_stress_report.md](docs/testing/phase_2/phase_2_parsing_stress_report.md)
  - **Phase 3 (Semantics & Symbol Table):** [docs/testing/phase_3/phase_3_semantic_resolution_report.md](docs/testing/phase_3/phase_3_semantic_resolution_report.md)
  - **Phase 4 (Directed Call Graph & Cycles):** [docs/testing/phase_4/phase_4_graph_engine_report.md](docs/testing/phase_4/phase_4_graph_engine_report.md)
  - **Phase 5 (Storage WAL & Zstd L7 Snapshots):** [docs/testing/phase_5/phase_5_storage_history_report.md](docs/testing/phase_5/phase_5_storage_history_report.md)
  - **Phase 6 (MCP Server & JSON-RPC Protocol):** [docs/testing/phase_6/phase_6_mcp_server_report.md](docs/testing/phase_6/phase_6_mcp_server_report.md)
  - **Phase 7 (Salsa Incremental & Early Cutoff):** [docs/testing/phase_7/phase_7_incremental_runtime_report.md](docs/testing/phase_7/phase_7_incremental_runtime_report.md)
  - **Phase 8 (Tantivy BM25 & Context Budget):** [docs/testing/phase_8/phase_8_search_and_context_report.md](docs/testing/phase_8/phase_8_search_and_context_report.md)
  - **Phase 9 (Python SDK & PEP 703 Free-Threaded):** [docs/testing/phase_9/phase_9_python_sdk_report.md](docs/testing/phase_9/phase_9_python_sdk_report.md)
  - **Phase 10 (Change Impact & Test Linkage):** [docs/testing/phase_10/phase_10_impact_analysis_report.md](docs/testing/phase_10/phase_10_impact_analysis_report.md)

---

## License

Dual-licensed under either of:
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.
