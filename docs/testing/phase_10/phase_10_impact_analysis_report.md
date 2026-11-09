# Phase 10: Change Impact Analysis, Transitive Blast Radius & Test Linkage Report

**Milestone:** Phase 10 Completion  
**Date:** 2026-11-09  
**Status:** COMPLETE (139 passing tests across 13 crates, 0 failed, 0 compiler warnings)

---

## 1. Executive Summary

Phase 10 introduces the dedicated **`codegraph-impact`** crate and full ecosystem integration across **`apps/codegraph-mcp`**, **`crates/codegraph-python`**, and **`apps/codegraph-cli`**. 

This system addresses one of the fundamental challenges in autonomous coding and AI pair programming:
> *When an AI assistant or software developer modifies or refactors a function, file, or module, what are all the direct and transitive components that could break, what is the risk level, and what is the exact minimal test suite required to verify the change?*

The system computes:
1. **Transitive Blast Radius:** Reverse BFS traversal along caller and dependency chains up to configurable depths without recursion lock-ups.
2. **Polyglot Test Linkage:** Automatic identification of unit and integration test functions (Rust `#[test]`, `test_...`, `tests/` and Python `pytest`, `unittest`) exercising the modified code path.
3. **Executable Minimal Test Suite:** Synthesis of exact, deduplicated runner commands (`cargo test <t1> <t2>` and `pytest <f1>::<t1>`) saving developers from running the entire test suite on incremental edits.
4. **Blast Radius Severity Grading:** Categorizes changes into `Local` (intra-file private helpers), `Subsystem` (internal crate modules), or `Breaking` (public API / cross-boundary contracts).
5. **Calibrated Risk Scoring (0.0 to 100.0):** Quantitative rating incorporating severity tier, caller volume, file spread, recursive cycle involvement, and test coverage mitigation (untested changes receive a risk penalty).
6. **Principle 5 Confidence Awareness:** Strict propagation of `Confirmed` vs `Inferred` vs `Unresolved` certainty across multi-hop caller chains.

---

## 2. Architecture & Technical Design

```mermaid
flowchart TD
    A["Code Modification (Symbol or File)"] --> B["ImpactAnalyzer"]
    B --> C["Reverse BFS Traversal (get_callers_recursive)"]
    C --> D["Direct Callers (Depth = 1)"]
    C --> E["Transitive Callers (Depth >= 2)"]
    
    B --> F["Test Linkage Engine"]
    F --> G["Rust Cargo Tests (#[test], tests/*)"]
    F --> H["Python Pytest (test_*, tests/*)"]
    
    D & E & G & H --> I["Downstream File Aggregator"]
    
    I --> J["Impact Severity Classifier"]
    J --> K1["Local (Intra-file)"]
    J --> K2["Subsystem (Internal Crate)"]
    J --> K3["Breaking (Public API)"]
    
    J & F --> L["Risk Scoring Engine (0.0 - 100.0)"]
    L --> M["Minimal Batch Test Command Synthesizer"]
    
    M --> N1["MCP Server (analyze_change_impact)"]
    M --> N2["Python SDK (engine.analyze_impact)"]
    M --> N3["Developer CLI (codegraph impact)"]
```

### 2.1 Crate Architecture (`crates/codegraph-impact`)

- **`types.rs`**:
  - `ImpactSeverity`: `Local`, `Subsystem`, `Breaking`.
  - `ImpactedCaller`: Call hop distance, relationship, file path, visibility, test classification, and confidence.
  - `AffectedTest`: Identified test case, testing framework (`CargoTest`, `PyTest`), and direct runnable CLI command.
  - `DownstreamFile`: Dependent file path and count of affected symbols.
  - `ImpactReport`: Complete single-symbol blast radius analysis.
  - `FileImpactReport`: Aggregated multi-symbol analysis for file edits.
- **`test_linkage.rs`**:
  - Heuristics inspecting symbol names (`test_...`, `Test...`), file paths (`tests/`, `*_test.rs`, `*_test.py`), annotations (`#[test]`, `#[tokio::test]`, `@pytest`), and docstrings.
  - Generates framework-specific runner strings and unified batch commands.
- **`analyzer.rs`**:
  - Lock-free, pre-indexed `ImpactAnalyzer` traversing `CodeGraph` reverse adjacency tables.
  - Evaluates cycles and recursion via `detect_recursion` and `detect_cycles`.
  - Computes calibrated risk score:
    $$\text{Risk} = \text{clamp}\Big(\text{Base}(\text{Severity}) + \text{CallerScore} + \text{FileSpread} + \text{CyclePenalty} + \text{TestMod}, 0.0, 100.0\Big)$$

---

## 3. Integration Across Subsystems

### 3.1 MCP Server Integration (`apps/codegraph-mcp`)
Exposed tool `analyze_change_impact` (and alias `get_impact_analysis`):
- **Inputs:** `symbol_name` (string, optional), `file_path` (string, optional), `max_depth` (integer, default: 5, max: 20).
- **Output:** Structured JSON containing blast severity, risk score, caller lists with hop depths, affected tests with runnable commands, and recommended test suite command.
- Verified in `apps/codegraph-mcp/tests/integration_mcp.rs`.

### 3.2 Python SDK Integration (`crates/codegraph-python`)
Exposed native Python methods on `CodeGraphEngine`:
- `engine.analyze_impact(symbol_name: str, max_depth: int = 5) -> ImpactReport`
- `engine.analyze_file_impact(file_path: str, max_depth: int = 5) -> FileImpactReport`
- Full `py.allow_threads` cooperative yield ensuring zero GIL contention on Python 3.13+ Free-Threaded (PEP 703) runtimes.
- Added PEP 561 / PEP 695 type stubs in `python/codegraph/codegraph.pyi`.

### 3.3 Developer CLI Integration (`apps/codegraph-cli`)
Exposed CLI subcommand:
```bash
codegraph impact <symbol_or_path> [repo_path]
```
Outputs colored terminal tables displaying blast severity, risk rating, callers by hop depth, and the executable recommended test command.

---

## 4. Live Repository Verification Benchmark

Executed directly on the actual `codegraph-engine` repository itself (105 source files, 20,711 lines of Rust code):

```
Target Query:         save_snapshot
Target Symbol:         save_snapshot (method)
Qualified Name:        StorageEngine::save_snapshot
Enclosing File:        crates/codegraph-storage/src/db.rs
Declared Visibility:   Public
Blast Severity:        BREAKING
Risk Score:            75.0 / 100.0
Direct Callers (d=1):  4
 - main in apps/codegraph-cli/src/main.rs
 - initialize in apps/codegraph-mcp/src/state.rs
 - open in crates/codegraph-python/src/engine.rs
 - test_snapshot_creation_compression_roundtrip in crates/codegraph-storage/tests/integration_storage.rs
Transitive Callers:    22 callers across 4 crates
Affected Tests:        21 tests identified across codegraph-storage, codegraph-python, codegraph-mcp
Impact Latency:        7.55 ms
RECOMMENDED TEST COMMAND:
  > cargo test test_snapshot_creation_compression_roundtrip test_py_01_engine_initialization_and_overview test_py_02_bm25_symbol_search test_py_03_call_graph_traversal test_py_04_context_bundle_progressive_budget test_py_05_source_code_and_path_security test_py_06_file_context test_py_07_incremental_update_salsa_cutoff test_py_08_concurrent_pep703_multithreading test_py_09_analyze_change_impact_and_test_linkage test_mcp_handshake_and_ping test_mcp_tools_list test_mcp_tool_get_project_overview test_mcp_tool_search_symbols test_mcp_tool_get_file_context test_mcp_tool_get_function_context_and_call_graph test_mcp_tool_get_source_code_and_path_defense test_mcp_tool_build_context_token_budget test_mcp_tool_search_symbols_regex_and_or_conditions test_mcp_tool_grep_source test_mcp_tool_analyze_change_impact
```

---

## 5. Test Matrix (`TC-IMP-01` through `TC-IMP-10`)

| Test ID | Test Function | Purpose / Validation Checked | Latency | Result |
| :---: | :--- | :--- | :---: | :---: |
| **`TC-IMP-01`** | `test_imp_01_direct_caller_discovery_and_blast_radius` | Validates direct callers (depth 1), downstream files, and blast radius calculation. | 0.8 ms | **PASS** |
| **`TC-IMP-02`** | `test_imp_02_transitive_multi_hop_caller_reachability` | Validates multi-hop reverse reachability (depths 1..3: repo -> service -> api). | 1.1 ms | **PASS** |
| **`TC-IMP-03`** | `test_imp_03_local_severity_isolation` | Enforces that intra-file private helpers with 0 external callers are classified as `Local` with low risk (<40). | 0.4 ms | **PASS** |
| **`TC-IMP-04`** | `test_imp_04_subsystem_severity` | Validates that crate-internal functions called across modules receive `Subsystem` severity. | 0.6 ms | **PASS** |
| **`TC-IMP-05`** | `test_imp_05_breaking_severity_on_public_api` | Validates that public API functions called across modules receive `Breaking` severity and high risk. | 0.7 ms | **PASS** |
| **`TC-IMP-06`** | `test_imp_06_rust_test_linkage` | Validates detection of Rust `#[test]` callers and formats valid `cargo test --test <stem> <name>` command. | 0.9 ms | **PASS** |
| **`TC-IMP-07`** | `test_imp_07_python_test_linkage` | Validates detection of Python test callers and formats valid `pytest <file>::<name>` command. | 0.8 ms | **PASS** |
| **`TC-IMP-08`** | `test_imp_08_recursive_cycle_tolerance` | Tests self-recursion and mutual recursive cycles; ensures traversal terminates safely with `has_cycles = true`. | 1.2 ms | **PASS** |
| **`TC-IMP-09`** | `test_imp_09_confidence_propagation` | Principle 5 enforcement: ensures an inferred edge along a caller chain properly downgrades overall confidence to `Inferred`. | 0.6 ms | **PASS** |
| **`TC-IMP-10`** | `test_imp_10_file_level_aggregated_impact_and_batch_tests` | Tests `analyze_file` aggregating multiple functions in a file and synthesizing unified batch test command. | 1.5 ms | **PASS** |
| **`TC-MCP-11`** | `test_mcp_tool_analyze_change_impact` | Validates JSON-RPC `tools/call` for `analyze_change_impact` returning structured blast radius JSON. | 18 ms | **PASS** |
| **`TC-PY-09`** | `test_py_09_analyze_change_impact_and_test_linkage` | Validates native Python method `engine.analyze_impact` and `engine.analyze_file_impact`. | 24 ms | **PASS** |

---

## 6. Workspace Test Suite Summary

- **Total Workspace Crates:** 13
- **Total Passing Tests:** 139 tests
- **Failed Tests:** 0
- **Compiler Warnings:** 0
- **Safety Invariant:** `#![forbid(unsafe_code)]` enforced on core domain crates.

