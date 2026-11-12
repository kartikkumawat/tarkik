# Tarkik Engine: Task Status & Test Cases Matrix

**Document Version:** 12.0  
**Generated:** 2026-11-12  
**Overall Project Completion:** Phase 1 through Phase 12 Complete (166 passing tests, 0 failed, 0 warnings across workspace)

---

## 1. Status Overview: Completed vs Pending

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                       PROJECT READINESS & MILESTONE STATUS                  │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 1: Core Domain Types & Identifiers (tarkik-core)   [100% DONE] │
│ [x] Phase 1: Filesystem Scanner & BLAKE3 Hasher (tarkik-fs)  [100% DONE] │
│ [x] Phase 1: Developer CLI Scanner (apps/tarkik-cli)         [100% DONE] │
│ [x] Phase 1: Agent Governance, Security & High-Speed Rules      [100% DONE] │
│ [x] Phase 1: Python 3.13+ Free-Threaded (PEP 703) Architecture  [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 2: Tree-sitter Parser & Language Grammars (Python/Rust)[100% DONE]│
│ [x] Phase 2: Iterative AST Walker & Heap Recursion Guard        [100% DONE] │
│ [x] Phase 2: Multi-Core Reusable ParserPool Engine              [100% DONE] │
│ [x] Phase 2: Streaming Scanner-to-Parser Ingestion Pipeline     [100% DONE] │
│ [x] Phase 2: Memory Optimization (SmallVec, Arc<str>, Pipelining)[100% DONE]│
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 3: Scope Trees, Symbol Tables & Reference Resolution  [100% DONE] │
│ [x] Phase 3: StringInterner Zero-Allocation Storage (TASK-020)  [100% DONE] │
│ [x] Phase 3: Lexical Scope Tree & Spatial Hierarchy (TASK-021)  [100% DONE] │
│ [x] Phase 3: Reference Resolver & Principle 5 Confidence Engine [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 4: Directed Graph Engine & Caller/Callee Graph (Petgraph)[100% DONE]│
│ [x] Phase 4: Compact Adjacency Index & Inlined Buffers (TASK-024)[100% DONE]│
│ [x] Phase 4: Caller/Callee Traversal & Recursive BFS (TASK-025) [100% DONE] │
│ [x] Phase 4: Cycle, Recursion & Topological Algorithms (TASK-026)[100% DONE]│
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 5: Storage & History Layer (rusqlite WAL & Zstandard) [100% DONE] │
│ [x] Phase 5: Relational Schema & SQLite WAL Pragmas (TASK-028)  [100% DONE] │
│ [x] Phase 5: Dense Zstd L7 Snapshots & L3 Deltas (TASK-029)     [100% DONE] │
│ [x] Phase 5: Content-Addressed Storage & Quotas (TASK-030)      [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 6: External AI Interfaces & MCP Server (TASK-031/032) [100% DONE] │
│ [x] Phase 6: 11 Core MCP Tools & Advanced Search Predicates     [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 7: Salsa Incremental Invalidation Runtime (TASK-033)   [100% DONE] │
│ [x] Phase 7: Tree-sitter Single-Pass Dirty-Subtree Invalidation  [100% DONE] │
│ [x] Phase 7: Salsa Early-Cutoff & Stable SymbolId Preservation   [100% DONE] │
│ [x] Phase 7: Sub-Millisecond Editor Typing Churn & Bounded Cache [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 8: Tantivy BM25 Search Index & Context Budget Engine   [100% DONE] │
│ [x] Phase 8: Tantivy 0.22 Schema & Multi-Field Boosting          [100% DONE] │
│ [x] Phase 8: Multi-Signal Composite Ranking & Confidence Gating  [100% DONE] │
│ [x] Phase 8: BPE Code Token Estimator & Progressive 5-Tier Bundle[100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 9: Python SDK (PyO3 Free-Threaded PEP 703)             [100% DONE] │
│ [x] Phase 9: Native TarkikEngine Interface & GIL Release      [100% DONE] │
│ [x] Phase 9: PEP 561 Type Stubs (`tarkik.pyi`) & Maturin      [100% DONE] │
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 10: Change Impact Analysis (Blast Radius & Test Linkage)[100% DONE]│
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 11: High-Performance Compiler & Static Analysis Audit [100% DONE] │
│ [x] Phase 11: Fat LTO, Codegen-Units=1, Panic=Abort & Strip (11MB)[100% DONE]│
│ [x] Phase 11: Profile-Guided Optimization Pipeline (214k lines/s) [100% DONE]│
│ [x] Phase 11: 12 Static Optimization Rules (crates/tarkik-analyzer)[100% DONE]│
│ [x] Phase 11: CLI `audit` Subcommand & Python `audit_code_quality` [100% DONE]│
│ [x] Phase 11: Linux Python 3.11 & 3.14 (PEP 703) Native Testing  [100% DONE]│
├─────────────────────────────────────────────────────────────────────────────┤
│ [x] Phase 12: Rich Semantic Details (Defaults, Args, Flow)       [100% DONE]│
│ [x] Phase 12: DB Schema & SQL Correlation (ORM, DDL, Rust DB)    [100% DONE]│
│ [x] Phase 12: Pure-Rust Loopback HTTP/SSE Explorer (`tarkik ui`) [100% DONE]│
│ [x] Phase 12: Zoomable Workflow DAG UI & Offline HTML Export     [100% DONE]│
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## 2. Detailed Task List with Current Status

### Phase 1: Infrastructure & Core Invariants
- [x] **`TASK-001`**: Initialize multi-crate Cargo workspace with resolver v2 and shared dependency pinning. *(Status: COMPLETED)*
- [x] **`TASK-002`**: Implement `tarkik-core` domain models (`SymbolId`, `FileId`, `RevisionId`). *(Status: COMPLETED)*
- [x] **`TASK-003`**: Implement source code spatial coordinate models (`Position`, `Span`). *(Status: COMPLETED)*
- [x] **`TASK-004`**: Implement strict 3-tier confidence tracking (`Confirmed`, `Inferred`, `Unresolved`). *(Status: COMPLETED)*
- [x] **`TASK-005`**: Implement 5-Tier progressive context representation (`Level1Project` .. `Level5Evidence`). *(Status: COMPLETED)*
- [x] **`TASK-006`**: Implement directed edge taxonomy (`RelationshipKind`: `Calls`, `Imports`, `ReadsFrom`, `WritesTo`...). *(Status: COMPLETED)*
- [x] **`TASK-007`**: Implement `tarkik-filesystem` path traversal defense (`..` escape prevention). *(Status: COMPLETED)*
- [x] **`TASK-008`**: Implement streaming BLAKE3 file and memory buffer hasher. *(Status: COMPLETED)*
- [x] **`TASK-009`**: Implement multi-threaded repository scanner (`ignore::WalkBuilder` with 20MB DoS limit). *(Status: COMPLETED)*
- [x] **`TASK-010`**: Build `apps/tarkik-cli` executable for repository scanning. *(Status: COMPLETED)*
- [x] **`TASK-011`**: Configure high-speed Windows compiler settings (`rust-lld.exe`, `debug = "line-tables-only"`). *(Status: COMPLETED)*
- [x] **`TASK-012`**: Clean root repository hygiene, eliminate duplicate files, and integrate `.agent/` directives. *(Status: COMPLETED)*

### Phase 2: Tree-sitter Syntax Parsing & Language Grammars
- [x] **`TASK-013`**: Create `crates/tarkik-parser` crate for Tree-sitter runtime wrapping. *(Status: COMPLETED)*
- [x] **`TASK-014`**: Create `crates/tarkik-language` crate with `LanguageRegistry` trait. *(Status: COMPLETED)*
- [x] **`TASK-015`**: Implement Python grammar integration (`tree-sitter-python`). *(Status: COMPLETED)*
- [x] **`TASK-016`**: Implement Rust grammar integration (`tree-sitter-rust`). *(Status: COMPLETED)*
- [x] **`TASK-017`**: Build iterative AST traversal with heap-allocated node stacks to prevent stack overflow on deep nests. *(Status: COMPLETED)*
- [x] **`TASK-018`**: Extract function and class declarations with byte spans and signatures. *(Status: COMPLETED)*

### Phase 3: Semantic Analysis & Symbol Tables
- [x] **`TASK-019`**: Create `crates/tarkik-semantic` crate for scope trees and symbol indexing. *(Status: COMPLETED)*
- [x] **`TASK-020`**: Implement string interner for zero-allocation identifier storage. *(Status: COMPLETED)*
- [x] **`TASK-021`**: Implement lexical scope hierarchy (file -> module -> class -> function -> block). *(Status: COMPLETED)*
- [x] **`TASK-022`**: Implement direct reference resolution (matching function call expressions to declarations). *(Status: COMPLETED)*

### Phase 4: Graph Models & Call Graph Construction
- [x] **`TASK-023`**: Create `crates/tarkik-graph` crate with Petgraph `StableGraph` backend. *(Status: COMPLETED)*
- [x] **`TASK-024`**: Build compact adjacency index (`SymbolId -> SmallVec<[CompactEdge; 8]>`). *(Status: COMPLETED)*
- [x] **`TASK-025`**: Implement caller/callee traversal APIs (`get_callers`, `get_callees`). *(Status: COMPLETED)*
- [x] **`TASK-026`**: Implement reachability and cycle detection algorithms. *(Status: COMPLETED)*

### Phase 5: Storage & History Layer
- [x] **`TASK-027`**: Create `crates/tarkik-storage` crate with `rusqlite` WAL mode. *(Status: COMPLETED)*
- [x] **`TASK-028`**: Define relational schema for files, symbols, edges, and revisions with foreign keys and 64MB cache. *(Status: COMPLETED)*
- [x] **`TASK-029`**: Implement Zstandard compression (L3 deltas and L7 checkpoints achieving ~90% space savings). *(Status: COMPLETED)*
- [x] **`TASK-030`**: Build Content-Addressed Storage (CAS) with BLAKE3 deduplication and automatic storage quota enforcement. *(Status: COMPLETED)*

### Phase 6: External AI Interfaces & MCP Server
- [x] **`TASK-031`**: Create `apps/tarkik-mcp` with standard JSON-RPC 2.0 stdio protocol and diagnostic isolation on stderr. *(Status: COMPLETED)*
- [x] **`TASK-032`**: Expose 9 core MCP tools (`get_project_overview`, `search_symbols`, `get_file_context`, `get_function_context`, `get_call_graph`, `get_dependencies`, `get_source_code`, `get_analysis_status`, `build_context`). *(Status: COMPLETED)*

### Phase 7: Salsa Incremental Invalidation Runtime
- [x] **`TASK-033`**: Create `crates/tarkik-incremental` for Tree-sitter dirty subtree invalidation, Salsa early cutoff, and SymbolId identity preservation. *(Status: COMPLETED)*

### Phase 8: Tantivy BM25 Search Index & Context Budget Engine
- [x] **`TASK-034`**: Create `crates/tarkik-context` integrating Tantivy 0.22 schema, RAM/disk persistence, and $O(1)$ term deletions. *(Status: COMPLETED)*
- [x] **`TASK-035`**: Implement multi-signal context ranking (BM25, exact match, graph proximity, caller centrality) with Principle 5 confidence gating. *(Status: COMPLETED)*
- [x] **`TASK-036`**: Implement code-aware BPE token budget engine and progressive 5-tier context bundle builder (`ContextBundle`). *(Status: COMPLETED)*

### Phase 9: Python SDK (PyO3 Free-Threaded PEP 703)
- [x] **`TASK-037`**: Create `crates/tarkik-python` using PyO3 0.22+ with `Send + Sync` free-threaded (PEP 703) support. *(Status: COMPLETED)*
- [x] **`TASK-038`**: Implement native `TarkikEngine` Python class with cooperative GIL release (`py.allow_threads`). *(Status: COMPLETED)*
- [x] **`TASK-039`**: Generate PEP 561-compliant type stubs (`tarkik.pyi`) and Maturin wheel configuration. *(Status: COMPLETED)*

### Phase 10: Change Impact Analysis (Blast Radius & Test Linkage)
- [x] **`TASK-040`**: Implement transitive reachability graph impact analysis, blast severity scoring, polyglot test linkage, and minimal test suite command synthesis. *(Status: COMPLETED)*

### Phase 11: High-Performance Compiler Setup, PGO & Static Analysis Engine
- [x] **`TASK-041`**: Configure aggressive compiler profiles in `Cargo.toml` (`[profile.release]` with Fat LTO, single codegen unit, `panic = "abort"`, and `strip = "symbols"`; and `[profile.release-unwind]` for PyO3/FFI callers). *(Status: COMPLETED)*
- [x] **`TASK-042`**: Implement automated Profile-Guided Optimization (PGO) pipeline in `scripts/pgo_build.sh` leveraging `llvm-profdata`. *(Status: COMPLETED)*
- [x] **`TASK-043`**: Build `crates/tarkik-analyzer` with 12 static optimization rules covering buffer allocations, excessive cloning, heap boxing, indexed loop bounds checks, repeated calculations, pass-by-value copies, pointer indirection, dynamic dispatch, mutex contention, memory leaks, SCC recursion, and monomorphization overhead. *(Status: COMPLETED)*
- [x] **`TASK-044`**: Implement `audit` subcommand in `apps/tarkik-cli` (`tarkik audit [DIR]`). *(Status: COMPLETED)*
- [x] **`TASK-045`**: Expose `audit_code_quality` in `crates/tarkik-python` with GIL release and PEP 703 Free-Threaded compatibility. *(Status: COMPLETED)*
- [x] **`TASK-046`**: Execute Linux native benchmarks under Python 3.11 and Python 3.14 (Free-Threaded), recording sub-millisecond query latencies and zero data races. *(Status: COMPLETED)*

### Phase 12: Human Developer Workflow & Schema Explorer (`tarkik ui`)
- [x] **`TASK-047`**: Extract parameter defaults, call-site passed arguments, intra-function control-flow branches, decorators, and route bindings in `crates/tarkik-semantic/src/details.rs`. *(Status: COMPLETED)*
- [x] **`TASK-048`**: Extract SQL DDL tables, Python ORM/data schemas (SQLAlchemy, Django ORM, Pydantic, SQLModel), Rust structs, and SQL/`rusqlite`/`sqlx` query correlations in `crates/tarkik-semantic/src/database.rs`. *(Status: COMPLETED)*
- [x] **`TASK-049`**: Build `crates/tarkik-explorer` (`ExplorerEngine`) with entrypoint candidate ranking, depth-bounded workflow DAGs, 4-tab symbol details, Tantivy search, impact preview, and offline HTML export. *(Status: COMPLETED)*
- [x] **`TASK-050`**: Implement pure-Rust loopback HTTP/1.1 + SSE server (`ExplorerServer`) with `notify` live file watching and embedded single-file SPA assets (`index.html`, `styles.css`, `app.js`). *(Status: COMPLETED)*
- [x] **`TASK-051`**: Wire `tarkik ui` CLI subcommand (`--root-file`, `--main-file`, `--port`, `--depth`, `--no-open`, `--export-html`) and loopback URL security checks in `apps/tarkik-cli/src/main.rs`. *(Status: COMPLETED)*
- [x] **`TASK-052`**: Establish `.agent/rules/dogfooding_and_backlog.md`, track Priority 1/2 work in `docs/BACKLOG.md`, and complete self-dogfooding audit on `codegraph-engine`. *(Status: COMPLETED)*

---

## 3. Test Cases Matrix

### 3.1 Passing Test Cases (Current Workspace: 166 Passed, 0 Failed, 0 Warnings)

| Test ID | Crate / Suite | Test Function | Purpose / Validation Checked | Result |
| :---: | :--- | :--- | :--- | :---: |
| **`TC-CORE-01`** | `tarkik-core` | `test_symbol_id_display_and_conversion` | Validates `SymbolId` 64-bit integer identity, formatting (`sym#42`), and `From<u64>` conversion. | **PASS** |
| **`TC-CORE-02`** | `tarkik-core` | `test_file_id_display_and_conversion` | Validates `FileId` 32-bit integer identity, formatting (`file#101`), and `From<u32>` conversion. | **PASS** |
| **`TC-CORE-03`** | `tarkik-core` | `test_revision_id_from_blake3` | Validates `RevisionId` construction from 256-bit BLAKE3 hashes and hexadecimal serialization. | **PASS** |
| **`TC-CORE-04`** | `tarkik-core` | `test_confidence_properties` | Enforces Principle 5: validates `is_confirmed()`, `is_unresolved()`, and floating-point scores (1.0, 0.7, 0.0). | **PASS** |
| **`TC-CORE-05`** | `tarkik-core` | `test_context_levels` | Validates 5-tier context tiers (Level 1..5) and descriptive titles. | **PASS** |
| **`TC-CORE-06`** | `tarkik-core` | `test_relationship_display` | Validates edge serialization (`CALLS`, `ROUTES_TO`, `READS_FROM`). | **PASS** |
| **`TC-CORE-07`** | `tarkik-core` | `test_span_byte_len_and_contains` | Validates 1-indexed line/column coordinates, byte length, and offset bounds. | **PASS** |
| **`TC-CORE-08`** | `tarkik-core` | `test_intern_and_resolve` | Validates `StringInterner` allocation idempotence, 32-bit `StringId` generation, and $O(1)$ string resolution. | **PASS** |
| **`TC-CORE-09`** | `tarkik-core` | `test_concurrent_interning` | Validates thread-safe multi-core concurrent interning across 8 parallel threads without lock contention. | **PASS** |
| **`TC-FS-01`** | `tarkik-fs` | `test_validate_repo_path_success` | Validates legitimate file path canonicalization within repository boundary. | **PASS** |
| **`TC-FS-02`** | `tarkik-fs` | `test_rejects_parent_dir_escape` | Security test: ensures path traversal attempts (`../outside.rs`) are blocked and return `FilesystemError::PathTraversal`. | **PASS** |
| **`TC-FS-03`** | `tarkik-fs` | `test_hash_bytes_deterministic` | Validates deterministic BLAKE3 hashing across identical memory buffers. | **PASS** |
| **`TC-FS-04`** | `tarkik-fs` | `test_hash_file` | Validates streaming 64KB buffer disk file hashing against memory hash parity. | **PASS** |
| **`TC-FS-05`** | `tarkik-fs` | `test_scanner_discovers_and_hashes_files` | Validates recursive discovery, exclusion filter compliance, and parallel Rayon hashing. | **PASS** |
| **`TC-FS-06`** | `tarkik-fs` | `test_large_payload_and_nested_structure` | Stress test: 5,002 files across 10-level nested hierarchy, 5MB/8MB files, 25MB DoS gate. Batch Mode: **322ms**. Pipelined Streaming Mode: **19.16ms TTFF**, 16,837 files/sec. | **PASS** |
| **`TC-LANG-01`** | `tarkik-language` | `test_language_detection_from_extensions` | Validates extension-based language detection (`py`, `pyi`, `rs`, case-insensitive). | **PASS** |
| **`TC-LANG-02`** | `tarkik-language` | `test_language_detection_from_path` | Validates language identification from filesystem paths and rejection of unknown extensions. | **PASS** |
| **`TC-LANG-03`** | `tarkik-language` | `test_language_registry_resolution` | Tests thread-safe `LanguageRegistry` resolution and adapter retrieval for Python and Rust. | **PASS** |
| **`TC-LANG-04`** | `tarkik-language` | `test_python_function_and_class_extraction` | Validates Python function/class names, parameters, type annotations, return types, docstrings, and visibility mangling. | **PASS** |
| **`TC-LANG-05`** | `tarkik-language` | `test_rust_function_and_struct_extraction` | Validates Rust function/struct/impl names, parameters, return types, doc comments (`///`), and visibility (`pub`, `pub(crate)`). | **PASS** |
| **`TC-LANG-06`** | `tarkik-language` | `test_rust_async_function` | Validates `function_modifiers` CST parsing to detect asynchronous Rust functions (`pub async fn`). | **PASS** |
| **`TC-PARSE-01`** | `tarkik-parser` | `test_node_to_span_conversion` | Validates exact translation from Tree-sitter row/column points to 1-indexed `Span` coordinates. | **PASS** |
| **`TC-PARSE-02`** | `tarkik-parser` | `test_iterative_traversal_visits_all_nodes` | Validates heap-allocated iterative AST traversal visiting all nodes without native call stack recursion. | **PASS** |
| **`TC-PARSE-03`** | `tarkik-parser` | `test_traversal_depth_guard_triggers` | Security test: triggers `ParserError::MaxDepthExceeded` when recursion limit is reached, protecting against stack overflow DoS. | **PASS** |
| **`TC-PARSE-04`** | `tarkik-parser` | `test_parse_rust_file` | Validates Rust file parsing, struct/method scoping (`IndexStore::open`), imports, and 1.0 syntax health. | **PASS** |
| **`TC-PARSE-05`** | `tarkik-parser` | `test_parse_python_file` | Validates Python file parsing, class/method scoping (`MathEngine.compute`), imports, and 1.0 syntax health. | **PASS** |
| **`TC-PARSE-06`** | `tarkik-parser` | `test_parser_pool_reusability` | Validates thread-safe multi-core `ParserPool` reuse across multiple files without per-file parser allocation. | **PASS** |
| **`TC-PIPE-01`** | `tarkik-parser` | `test_streaming_ingestion_to_parser_pipeline` | End-to-end integration: streams files from `scan_repository_streaming` directly into `ParserPool` and extracts 6 declarations. | **PASS** |
| **`TC-PIPE-02`** | `tarkik-parser` | `test_incremental_reparsing_efficiency` | Validates sub-millisecond incremental re-parsing using `parse_incremental_with_edit` and Tree-sitter `InputEdit`. | **PASS** |
| **`TC-PIPE-03`** | `tarkik-parser` | `test_syntax_error_resilience` | Validates error tolerance: extracts valid declarations from broken code while capturing `SyntaxError` span and health score. | **PASS** |
| **`TC-PARSE-07`** | `tarkik-parser` | `test_stress_25k_lines_rust_file` | Stress test: parses **25,118 lines** of Rust in 371ms (**67,694 lines/sec**), extracts 3,044 symbols, and re-parses incrementally in 177ms. | **PASS** |
| **`TC-PARSE-08`** | `tarkik-parser` | `test_stress_25k_lines_python_file` | Stress test: parses **25,100 lines** of Python in 475ms (**52,771 lines/sec**), extracts 4,780 symbols with 100% syntax health. | **PASS** |
| **`TC-SANDBOX-01`** | `tarkik-parser` | `test_real_world_polyglot_repository_sandbox` | End-to-end sandbox: 10 scanned, 8 parsed polyglot files in **18.77 ms** (**22,238 lines/sec**). Extracts async fns, generics, decorators, enums, traits, macros, relative imports. | **PASS** |
| **`TC-SANDBOX-02`** | `tarkik-parser` | `test_real_world_sandbox_error_recovery` | Error tolerance: recovers declarations from broken code in sandbox without interrupting healthy files. | **PASS** |
| **`TC-SEM-01`** | `tarkik-semantic` | `test_find_innermost_scope` | Spatial resolution: maps coordinate position to innermost lexical method, class, or global scope. | **PASS** |
| **`TC-SEM-02`** | `tarkik-semantic` | `test_scope_tree_hierarchy` | Validates scope parent-child linking, ancestor chain ascending, and root exit guard. | **PASS** |
| **`TC-SEM-03`** | `tarkik-semantic` | `test_symbol_table_insert_and_lookup` | Multi-index storage: validates retrieval by `SymbolId`, `StringId`, `FileId`, and `(FileId, ScopeId)`. | **PASS** |
| **`TC-SEM-04`** | `tarkik-semantic` | `test_lexical_scope_resolution` | Resolves method-local variable access with `Confidence::Confirmed`. | **PASS** |
| **`TC-SEM-05`** | `tarkik-semantic` | `test_unresolved_external_reference` | Enforces Principle 5: missing external references remain `Confidence::Unresolved`. | **PASS** |
| **`TC-SEM-06`** | `tarkik-semantic` | `test_end_to_end_semantic_analysis_rust` | Full Rust analysis: extracts struct, impl methods, and resolves intra-class `validate()` call. | **PASS** |
| **`TC-SEM-07`** | `tarkik-semantic` | `test_end_to_end_semantic_analysis_python` | Full Python analysis: extracts class, methods, and resolves intra-class `compute_tax()` call. | **PASS** |
| **`TC-SEM-08`** | `tarkik-semantic` | `test_cross_file_reference_resolution` | Cross-file integration: resolves imported struct method call across separate files with `Confidence::Confirmed`. | **PASS** |
| **`TC-SEM-09`** | `tarkik-semantic` | `test_scope_shadowing_resolution` | Lexical shadowing: method-level function shadows global function of same name without collision. | **PASS** |
| **`TC-SEM-10`** | `tarkik-semantic` | `test_principle_5_ambiguity_stays_unknown` | Principle 5 compliance: duplicate symbols across repository without explicit import leave target `None` with `Confidence::Unresolved`. | **PASS** |
| **`TC-SEM-11`** | `tarkik-semantic` | `test_production_pipeline_multi_index_accuracy_and_speed` | Production audit: validates multi-file inter-dependency resolution, O(1) multi-index lookups (`find_in_file_by_name`), and zero-clone `SymbolSpan` fidelity. | **PASS** |
| **`TC-GRAPH-01`** | `tarkik-graph` | `test_compact_adjacency_bidirectional_and_upgrade` | Validates bidirectional sync in `CompactAdjacencyIndex`, confidence upgrading (`Inferred` $\to$ `Confirmed`), and edge removal. | **PASS** |
| **`TC-GRAPH-02`** | `tarkik-graph` | `test_remove_all_edges_for_node` | Validates complete edge disconnection on node deletion without leaving orphan pointers in neighbor adjacency lists. | **PASS** |
| **`TC-GRAPH-03`** | `tarkik-graph` | `test_tarkik_graph_crud_and_traversal` | Validates CRUD operations, node indexing, immediate callers/callees, and multi-hop recursive BFS traversals. | **PASS** |
| **`TC-GRAPH-04`** | `tarkik-graph` | `test_reachability_and_shortest_path` | Validates BFS path reachability, unreachable node detection, and exact minimum-hop path reconstruction. | **PASS** |
| **`TC-GRAPH-05`** | `tarkik-graph` | `test_cycle_and_recursion_detection` | Validates Tarjan's SCC cycle detection, mutual recursion flagging on cyclic nodes, and safe erroring on topological sort. | **PASS** |
| **`TC-GRAPH-06`** | `tarkik-graph` | `test_self_recursion_detection` | Validates detection of direct self-loop recursion (`fn f() { f(); }`). | **PASS** |
| **`TC-GRAPH-07`** | `tarkik-graph` | `test_end_to_end_pipeline_to_call_graph` | End-to-end integration: streams multi-file polyglot repository into Phase 3, builds `TarkikGraph`, verifies cross-file caller/callee links, and extracts Level 4 subgraphs. | **PASS** |
| **`TC-GRAPH-08`** | `tarkik-graph` | `test_complex_mutual_recursion_and_toposort` | Validates mutual recursion cycle detection and topological sorting in polyglot code. | **PASS** |
| **`TC-GRAPH-09`** | `tarkik-graph` | `test_stress_graph_construction_and_traversal` | Stress test: builds 5,000 nodes and 9,999 edges in 23.97 ms (**417,146 edges/sec**), executes 5-hop recursive BFS in **184.6 µs**. | **PASS** |
| **`TC-GRAPH-10`** | `tarkik-graph` | `test_intra_file_ambiguity_principle_5` | Principle 5 verification: resolves identical method names inside distinct `impl` blocks with `Confirmed` certainty, while unaffiliated intra-file global calls remain strictly `Confidence::Unresolved` with `None`. | **PASS** |
| **`TC-GRAPH-11`** | `tarkik-graph` | `test_file_purging_and_incremental_invalidation` | Revision-aware incremental purging: `remove_file` isolates single-file edits, completely cleans edges and node keys. | **PASS** |
| **`TC-GRAPH-12`** | `tarkik-graph` | `test_diamond_dependencies_and_subgraph` | Diamond dependency topology: validates shortest path (3 hops), caller count aggregation, and progressive context subgraph extraction. | **PASS** |
| **`TC-GRAPH-13`** | `tarkik-graph` | `test_concurrent_read_write_pep703_safety` | Concurrency & Free-Threaded safety: 8 parallel worker threads querying, traversing, and computing BFS reachability on a shared 100-node graph with zero data races. | **PASS** |
| **`TC-GRAPH-14`** | `tarkik-graph` | `test_complex_scc_cycle_invariants` | Tarjan's SCC on chordal topology: detects 3 independent cycles joined by bridges, validates `detect_recursion`. | **PASS** |
| **`TC-GRAPH-15`** | `tarkik-graph` | `test_deep_lexical_nesting_and_shadowing_python` | Deeply nested Python closures: confirms inner call resolves to local inner function with `Confidence::Confirmed`. | **PASS** |
| **`TC-GRAPH-16`** | `tarkik-graph` | `test_simulated_live_code_editing_and_incremental_relinking` | Live code editing: in-place invalidation via `remove_file`, re-parsing of edited file calling new `cache.rs`, and verified graph reachability shift without stale edges. | **PASS** |
| **`TC-GRAPH-17`** | `tarkik-graph` | `test_mass_incremental_churn_stress` | High-frequency churn stress: 50 files, 250 nodes, 249 edges. Purges 25 even files, re-inserts nodes, restores full graph connectivity. | **PASS** |
| **`TC-REF-01`** | `tarkik-graph` | `test_function_rename_same_file_propagation` | Same-file refactoring: renaming `calculate_total` $\to$ `compute_order_sum` purges old symbol, updates caller's edge, leaves 0 dangling references. | **PASS** |
| **`TC-REF-02`** | `tarkik-graph` | `test_function_rename_cross_file_broken_and_fixed` | Producer-consumer refactor: renaming `multiply` $\to$ `product`. Client reference safely drops to `Unresolved` without false edges (Step A) and re-links to `product` once updated (Step B). | **PASS** |
| **`TC-REF-03`** | `tarkik-graph` | `test_method_rename_struct_disambiguation` | Principle 5 disambiguation: renaming one method from `execute` to `charge_card` dissolves ambiguity, resolving with `Confirmed` certainty. | **PASS** |
| **`TC-REF-04`** | `tarkik-graph` | `test_python_class_and_method_rename` | Python refactoring: renames `UserAuthenticator.authenticate` $\to$ `SessionManager.validate_session`. Invalidate & re-analyze confirms import and call site resolution to new qualified name. | **PASS** |
| **`TC-REF-05`** | `tarkik-graph` | `test_recursive_cycle_preserved_under_rename` | Mutual recursion: `alpha <-> beta`. Node `beta` updated in place with new name `beta_v2`. Cycle detection and recursion flags remain 100% intact. | **PASS** |
| **`TC-REF-06`** | `tarkik-graph` | `test_mass_rename_stress_benchmark` | Stress test: 100 chained functions. Purges and re-inserts 100 renamed nodes and 99 edges in **0.42 ms** (< 50ms) with 100% reachability preserved. | **PASS** |
| **`TC-STORE-01`** | `tarkik-storage` | `test_sqlite_wal_initialization_and_pragmas` | Schema initialization, WAL journal mode, foreign keys ON, table counting. | **PASS** |
| **`TC-STORE-02`** | `tarkik-storage` | `test_snapshot_creation_compression_roundtrip` | Zstd L7 full checkpoint serialization, ~90% compression, bit-exact graph restoration. | **PASS** |
| **`TC-STORE-03`** | `tarkik-storage` | `test_incremental_graph_delta_lifecycle` | Zstd L3 differential delta save/load, forward `apply_to_graph` re-linking. | **PASS** |
| **`TC-STORE-04`** | `tarkik-storage` | `test_content_addressed_storage_deduplication` | BLAKE3 CAS hashing, reference counting, zero-duplication storage across commits. | **PASS** |
| **`TC-STORE-05`** | `tarkik-storage` | `test_storage_quota_accounting_and_pruning` | Subsystem disk accounting, threshold triggers, automatic delta eviction & compaction. | **PASS** |
| **`TC-STORE-06`** | `tarkik-storage` | `test_relational_schema_synchronization` | Single-tx batch syncing of `SymbolTable` and `TarkikGraph` edges to SQLite tables, name query. | **PASS** |
| **`TC-STORE-07`** | `tarkik-storage` | `test_pep_703_concurrent_access` | 8 parallel worker threads executing concurrent delta writes, CAS storage, and metadata queries. | **PASS** |
| **`TC-MCP-01`** | `tarkik-mcp` | `test_mcp_handshake_and_ping` | JSON-RPC 2.0 handshake (`initialize`, `notifications/initialized`, `ping`) on protocol version `2024-11-05`. | **PASS** |
| **`TC-MCP-02`** | `tarkik-mcp` | `test_mcp_tools_list` | `tools/list` returns all 9 tools with complete JSON Schemas and descriptive parameters. | **PASS** |
| **`TC-MCP-03`** | `tarkik-mcp` | `test_mcp_tool_get_project_overview` | Level 1 project overview tool execution, lines, files, symbol counts, and Zstd compression stats. | **PASS** |
| **`TC-MCP-04`** | `tarkik-mcp` | `test_mcp_tool_search_symbols` | Level 3 symbol searches matching function/method names with `Confirmed` confidence. | **PASS** |
| **`TC-MCP-05`** | `tarkik-mcp` | `test_mcp_tool_get_file_context` | Level 2 module/file context extraction, declared symbols, imports, line counts. | **PASS** |
| **`TC-MCP-06`** | `tarkik-mcp` | `test_mcp_tool_get_function_context_and_call_graph` | Level 3 function metadata and Level 4 directed BFS call graph hops with depth traversal. | **PASS** |
| **`TC-MCP-07`** | `tarkik-mcp` | `test_mcp_tool_get_source_code_and_path_defense` | Level 5 source line retrieval with BLAKE3 hash and strict path traversal defense (`..` escape blocked). | **PASS** |
| **`TC-MCP-08`** | `tarkik-mcp` | `test_mcp_tool_build_context_token_budget` | Progressive context assembly within `max_tokens` budget across Levels 1–4. | **PASS** |
| **`TC-MCP-09`** | `tarkik-mcp` | `test_mcp_advanced_multi_predicate_search` | Multi-predicate search: Regex, Boolean OR/AND, docstrings, typo-tolerant Levenshtein fuzzy matching. | **PASS** |
| **`TC-MCP-10`** | `tarkik-mcp` | `test_mcp_grep_source_tool` | Multi-file regex/exact grep matching across repository source code with line coordinates. | **PASS** |
| **`TC-INCR-01`** | `tarkik-incremental` | `test_incr_01_02_syntax_reparsing` | Tree-sitter `InputEdit` applied to previous tree parses dirty subtrees only (< 2ms). | **PASS** |
| **`TC-INCR-02`** | `tarkik-incremental` | `test_incr_01_02_changed_ranges` | Precise changed syntax range coordinates (`start_byte`, `end_byte`, row/col) extracted. | **PASS** |
| **`TC-INCR-03`** | `tarkik-incremental` | `test_incr_03_early_cutoff` | Salsa Early Cutoff: body-only edits preserve cross-file caller edges without re-resolution. | **PASS** |
| **`TC-INCR-04`** | `tarkik-incremental` | `test_incr_04_signature_modification` | Signature modification flags cross-file invalidation and updates delta. | **PASS** |
| **`TC-INCR-05`** | `tarkik-incremental` | `test_incr_05_symbol_addition` | Symbol addition registers declarations and promotes previously unresolved references. | **PASS** |
| **`TC-INCR-06`** | `tarkik-incremental` | `test_incr_06_symbol_removal` | Symbol deletion removes nodes and edges with 0 dangling pointers. | **PASS** |
| **`TC-INCR-07`** | `tarkik-incremental` | `test_incr_07_freshness_lifecycle` | Validates complete freshness lifecycle: `Pending` -> `SyntaxUpdated` -> `SemanticPending` -> `Complete`. | **PASS** |
| **`TC-INCR-08`** | `tarkik-incremental` | `test_incr_08_churn_stress` | High-frequency editor typing churn across 30 sequential edits (0.189 ms avg, > 5,200 edits/sec). | **PASS** |
| **`TC-INCR-09`** | `tarkik-incremental` | `test_incr_09_python_incremental_reparsing` | Polyglot Python: indentation-sensitive class/method early cutoff and dynamic method addition. | **PASS** |
| **`TC-INCR-10`** | `tarkik-incremental` | `test_incr_10_cross_file_signature_preserves_identity` | Preserves `SymbolId` across signature change with 0 ghost nodes in Petgraph. | **PASS** |
| **`TC-INCR-11`** | `tarkik-incremental` | `test_incr_11_concurrent_read_write_pep703` | Multi-threaded PEP 703 safety: 4 reader threads traversing graph while writer threads edit code. | **PASS** |
| **`TC-INCR-12`** | `tarkik-incremental` | `test_incr_12_memory_leak_bounded_cache_audit` | Strict zero memory leak: 100 sequential edits with bounded symbol table and graph nodes (0.433 ms avg). | **PASS** |
| **`TC-CTX-01`** | `tarkik-context` | `test_ctx_01_persistent_disk_index_reopen` | Tantivy on-disk index persistence, close, and safe reload with BM25 score parity. | **PASS** |
| **`TC-CTX-02`** | `tarkik-context` | `test_ctx_02_multi_field_bm25_weighted_scoring` | Multi-field boost weighting: identifier field (`name^4.0`) dominates docstring matches. | **PASS** |
| **`TC-CTX-03`** | `tarkik-context` | `test_ctx_03_natural_language_docstring_concept_search` | Concept search retrieves functions via natural language docstrings without identifier matches. | **PASS** |
| **`TC-CTX-04`** | `tarkik-context` | `test_ctx_04_multi_signal_context_ranking` | Multi-signal ranker: combines BM25, exact match, graph proximity, and caller centrality. | **PASS** |
| **`TC-CTX-05`** | `tarkik-context` | `test_ctx_05_file_level_incremental_purging` | $O(1)$ file-level term deletion clears obsolete symbols upon single-file re-indexing. | **PASS** |
| **`TC-CTX-06`** | `tarkik-context` | `test_ctx_06_bpe_token_estimator` | BPE tokenizer models syntax punctuation, camelCase/snake_case subwords, and indents. | **PASS** |
| **`TC-CTX-07`** | `tarkik-context` | `test_ctx_07_08_progressive_context_assembly` | Progressive 5-tier context assembly: Level 1 Project $\to$ Level 2 Module $\to$ Level 3 Symbol $\to$ Level 4 Graph $\to$ Level 5 Source. | **PASS** |
| **`TC-CTX-08`** | `tarkik-context` | `test_ctx_07_08_budget_truncation` | Hard budget enforcement: truncates Level 5 source then Level 4 edges under micro-budgets. | **PASS** |
| **`TC-CTX-09`** | `tarkik-context` | `test_ctx_09_concurrent_search_pep703` | Concurrent multi-threaded read searches scale across worker threads under PEP 703 conditions. | **PASS** |
| **`TC-CTX-10`** | `tarkik-context` | `test_ctx_10_end_to_end_polyglot_repository_sandbox` | End-to-end sandbox: parse $\to$ graph $\to$ Tantivy indexing $\to$ context assembly in **1.476 ms**. | **PASS** |
| **`TC-PY-01`** | `tarkik-python` | `test_py_01_engine_initialization_and_overview` | `PyTarkikEngine.open` initializes polyglot repo, populating files, symbols, and Level 1 stats. | **PASS** |
| **`TC-PY-02`** | `tarkik-python` | `test_py_02_bm25_symbol_search` | BM25 exact identifier matching and natural language concept search in docstrings via Tantivy. | **PASS** |
| **`TC-PY-03`** | `tarkik-python` | `test_py_03_call_graph_traversal` | Bidirectional call graph traversal returns callers, callees, relationship kinds, and confidence scores. | **PASS** |
| **`TC-PY-04`** | `tarkik-python` | `test_py_04_context_bundle_progressive_budget` | Progressive 5-tier context assembly strictly enforces token budgets (100 and 4,000 tokens) with JSON export. | **PASS** |
| **`TC-PY-05`** | `tarkik-python` | `test_py_05_source_code_and_path_security` | Authoritative source lines retrieved with BLAKE3 hash; path traversal attempts (`../outside.rs`) return error. | **PASS** |
| **`TC-PY-06`** | `tarkik-python` | `test_py_06_file_context` | Level 2 module extraction verifies declared symbols, line count, and syntax health. | **PASS** |
| **`TC-PY-07`** | `tarkik-python` | `test_py_07_incremental_update_salsa_cutoff` | Single-file edit triggers sub-millisecond update; body edit triggers Salsa early cutoff without invalidation cascade. | **PASS** |
| **`TC-PY-08`** | `tarkik-python` | `test_py_08_concurrent_pep703_multithreading` | 8 OS worker threads simultaneously query the engine under Python 3.13 Free-Threaded conditions with zero data races. | **PASS** |
| **`TC-PY-09`** | `tarkik-python` | `test_py_09_analyze_change_impact_and_test_linkage` | Native Python SDK calls `analyze_impact` and `analyze_file_impact` with GIL release and PEP 703 thread-safety. | **PASS** |
| **`TC-IMP-01`** | `tarkik-impact` | `test_imp_01_direct_caller_discovery_and_blast_radius` | Validates direct callers (depth 1), downstream files, and blast radius calculation. | **PASS** |
| **`TC-IMP-02`** | `tarkik-impact` | `test_imp_02_transitive_multi_hop_caller_reachability` | Validates multi-hop reverse reachability (depths 1..3: repo $\to$ service $\to$ api). | **PASS** |
| **`TC-IMP-03`** | `tarkik-impact` | `test_imp_03_local_severity_isolation` | Enforces intra-file private helpers with 0 external callers are classified as `Local` with low risk (<40). | **PASS** |
| **`TC-IMP-04`** | `tarkik-impact` | `test_imp_04_subsystem_severity` | Validates that crate-internal functions called across modules receive `Subsystem` severity. | **PASS** |
| **`TC-IMP-05`** | `tarkik-impact` | `test_imp_05_breaking_severity_on_public_api` | Validates that public API functions called across modules receive `Breaking` severity and high risk. | **PASS** |
| **`TC-IMP-06`** | `tarkik-impact` | `test_imp_06_rust_test_linkage` | Validates detection of Rust `#[test]` callers and formats valid `cargo test --test <stem> <name>` command. | **PASS** |
| **`TC-IMP-07`** | `tarkik-impact` | `test_imp_07_python_test_linkage` | Validates detection of Python test callers and formats valid `pytest <file>::<name>` command. | **PASS** |
| **`TC-IMP-08`** | `tarkik-impact` | `test_imp_08_recursive_cycle_tolerance` | Tests self-recursion and mutual recursive cycles; ensures traversal terminates safely with `has_cycles = true`. | **PASS** |
| **`TC-IMP-09`** | `tarkik-impact` | `test_imp_09_confidence_propagation` | Principle 5 enforcement: ensures an inferred edge along a caller chain properly downgrades overall confidence to `Inferred`. | **PASS** |
| **`TC-IMP-10`** | `tarkik-impact` | `test_imp_10_file_level_aggregated_impact_and_batch_tests` | Tests `analyze_file` aggregating multiple functions in a file and synthesizing unified batch test command. | **PASS** |
| **`TC-PY-10`** | `tarkik-python` | `test_py_10_audit_code_quality` | Tests native Python `engine.audit_code_quality()` returning structured `AnalysisReport` with JSON serialization. | **PASS** |
| **`TC-CLI-06`** | `tarkik-cli` | `test_cli_audit_subcommand` | Validates CLI argument parser handles `tarkik audit [DIR]` with target directory resolution and error bounds. | **PASS** |
| **`TC-ANALYZER-01`** | `tarkik-analyzer` | `test_rule_01_allocation_in_loop` | Detects repeated heap allocations (`Vec::new()`, `vec![]`) inside loop bodies and suggests hoisting with `.clear()`. | **PASS** |
| **`TC-ANALYZER-02`** | `tarkik-analyzer` | `test_rule_02_excessive_cloning` | Detects `.clone()` calls and recommends borrowing (`&T`) or `Cow<'a, T>`. | **PASS** |
| **`TC-ANALYZER-03`** | `tarkik-analyzer` | `test_rule_03_stack_storage_primitive_boxing` | Detects `Box::new` primitive boxing and suggests stack storage or `SmallVec`. | **PASS** |
| **`TC-ANALYZER-04`** | `tarkik-analyzer` | `test_rule_04_slow_indexed_loops` | Detects `0..v.len()` indexed iteration causing bounds check overhead and suggests direct iterator. | **PASS** |
| **`TC-ANALYZER-05`** | `tarkik-analyzer` | `test_rule_05_repeated_calculations` | Detects repeated pure accessor expressions in the same lexical scope and recommends local binding. | **PASS** |
| **`TC-ANALYZER-06`** | `tarkik-analyzer` | `test_rule_06_excessive_copying_pass_by_value` | Detects pass-by-value `Vec<T>` or `String` parameters and recommends borrowed slices `&[T]` or `&str`. | **PASS** |
| **`TC-ANALYZER-07`** | `tarkik-analyzer` | `test_rule_07_cache_locality_pointer_indirection` | Detects nested pointer indirection (`Box<Box<T>>`) and recommends flattening data layouts for cache locality. | **PASS** |
| **`TC-ANALYZER-08`** | `tarkik-analyzer` | `test_rule_08_dynamic_dispatch` | Detects `dyn Trait` references and recommends static dispatch (`impl Trait` / generics). | **PASS** |
| **`TC-ANALYZER-09`** | `tarkik-analyzer` | `test_rule_09_excessive_synchronization` | Detects exclusive `Mutex` on read-heavy structures and recommends `RwLock` or `ArcSwap`. | **PASS** |
| **`TC-ANALYZER-10`** | `tarkik-analyzer` | `test_rule_10_memory_leaks` | Detects `Box::leak` and `mem::forget` and recommends scoped RAII resource management. | **PASS** |
| **`TC-ANALYZER-11`** | `tarkik-analyzer` | `test_rule_11_slow_functions_and_cycles` | Detects recursive call cycles and functions with high cyclomatic complexity. | **PASS** |
| **`TC-ANALYZER-12`** | `tarkik-analyzer` | `test_rule_12_large_binary_monomorphization` | Detects over-generic functions without `#[inline]` thresholds causing code bloat. | **PASS** |
| **`TC-ANALYZER-13`** | `tarkik-analyzer` | `test_repository_analysis_and_health_score` | Runs repository-wide static analysis, calculates Code Health Score, and groups findings by category. | **PASS** |
| **`TC-SEM-12`** | `tarkik-semantic` | `test_python_defaults_args_conditions_and_route_extraction` | Extracts Python parameter defaults, call-site positional/keyword arguments, control-flow branches, and FastAPI route bindings. | **PASS** |
| **`TC-SEM-13`** | `tarkik-semantic` | `test_rust_conditions_and_error_propagation` | Extracts Rust `match`/`if`/loop branches and `?` early-return error propagation paths. | **PASS** |
| **`TC-SEM-14`** | `tarkik-semantic` | `test_sqlalchemy_pydantic_and_sql_query_correlation` | Extracts SQLAlchemy/Pydantic models and correlates Python queries to expected schema columns and nullability. | **PASS** |
| **`TC-SEM-15`** | `tarkik-semantic` | `test_sql_ddl_and_rust_rusqlite_insert_expected_fields` | Parses `CREATE TABLE` SQL DDL and links Rust `rusqlite` `INSERT` statements to expected table field shapes. | **PASS** |
| **`TC-EXP-01`** | `tarkik-explorer` | `test_explorer_engine_python_project_workflow_and_schemas` | Validates root entrypoint ranking, workflow DAG generation, 4-tab symbol inspection, DB schemas, and HTML export. | **PASS** |
| **`TC-EXP-02`** | `tarkik-explorer` | `test_http_server_endpoints_end_to_end` | Tests live `127.0.0.1` TCP HTTP server responses for `/api/overview` and `/api/workflow`. | **PASS** |
| **`TC-CLI-07`** | `tarkik-cli` | `test_cli_ui_subcommand_flags_and_validation` | Validates `tarkik ui` flags (`--root-file`, `--main-file`, `--port`, `--depth`, `--no-open`, `--export-html`) and error bounds. | **PASS** |
| **`TC-CLI-08`** | `tarkik-cli` | `test_validate_loopback_url_security` | Enforces strict `http://127.0.0.1:` loopback prefix validation and rejects whitespace/shell control injection before browser launch. | **PASS** |

---

## 3.2 Live Integration & Hygiene Tests

| Test ID | Target | Command | Verification Invariant | Result |
| :---: | :--- | :--- | :--- | :---: |
| **`TC-INT-01`** | `apps/tarkik-cli` | `cargo run -p tarkik-cli -- . --persist` | Live full-stack 5-phase pipeline: **95 files** discovered in 156.26ms, **67 source files** parsed in 156.21ms, **487 symbols** indexed, **617 scopes** created, **4,148 references** extracted, **1,234 graph edges** built (**991 Confirmed**, **243 Inferred**), **42 recursive SCC cycles** detected, **10.3% Zstd L7 compression ratio** (587.77 KB $\to$ 60.29 KB), and SQLite WAL persistence in **302.63ms** total elapsed time (**58,577.12 lines/sec**). | **PASS** |
| **`TC-HYG-01`** | Full Workspace | `cargo check --workspace --all-targets` | Compiles in 1.73s with **0 warnings** under `#![warn(missing_docs)]` and `#![forbid(unsafe_code)]`. | **PASS** |
| **`TC-HYG-02`** | Linking Engine | `.cargo/config.toml` | Validates MSVC linking via `rust-lld.exe` without toolchain errors. | **PASS** |
| **`TC-HYG-03`** | Clippy Deep Lints | `cargo clippy --workspace --all-targets` | Passes deep static analysis across all 15 workspace crates & apps with **0 warnings**; verified zero redundant allocations, simplified regex queries, and idiomatic pattern matching. | **PASS** |

---

## 3.3 Performance, Memory & Stdio Stability Optimizations (Phases 7–10 & MCP)

| Optimization ID | Subsystem | File & Change | Invariant & Measured Gain | Status |
| :---: | :--- | :--- | :--- | :---: |
| **`OPT-INC-01`** | `tarkik-incremental` | `delta.rs`: $O(1)$ `StringId` comparison | Replaced $O(N \times M)$ linear string resolution with `HashMap<StringId, usize>` and direct 32-bit ID comparison; zero string decoding overhead during AST diffing. | **PASS** |
| **`OPT-CTX-01`** | `tarkik-context` | `token_budget.rs`: ASCII byte fast path | Scans `text.as_bytes()` directly, bypassing UTF-8 codepoint decoding overhead for code tokens; ~3x faster budget estimation. | **PASS** |
| **`OPT-CTX-02`** | `tarkik-context` | `builder.rs`: Zero-alloc `for_each_record` | Replaced `all_records()` cloning entire symbol table with `for_each_record` and early-break cap at 25 hits. | **PASS** |
| **`OPT-IMP-01`** | `tarkik-impact` | `analyzer.rs`: `FileId` hashing in BFS | Replaced `downstream_counts: HashMap<String, usize>` with `HashMap<FileId, usize>`; eliminated hundreds of heap allocations during reverse call graph traversal. | **PASS** |
| **`OPT-PY-01`** | `tarkik-python` | `types.rs`: Compact single-pass JSON | Added optional `pretty: Option<bool>` parameter defaulting to `false` (`serde_json::to_string`); cuts Python serialization latency and wire payload size by ~50%. | **PASS** |
| **`OPT-MCP-01`** | `tarkik-mcp` | `server.rs` & `main.rs`: 64KB I/O buffers & broken pipe tolerance | Wrapped stdio in 64KB `BufReader`/`BufWriter`, preallocated 4KB line buffers, and added graceful `BrokenPipe`/`ConnectionReset` exit guards for stable client connections. | **PASS** |
| **`OPT-MCP-02`** | `tarkik-mcp` | `types.rs`: Compact JSON-RPC payload | Shifted MCP tool call results from `to_string_pretty` to compact single-pass `to_string`, reducing token overhead for downstream LLM coding agents. | **PASS** |
| **`OPT-DB-01`** | `tarkik-storage` | `db.rs`: `upsert_files_batch` & `INSERT OR REPLACE` | Replaced $O(N)$ individual SQLite transactions with a single cached transaction; eliminated unique path constraint collisions across persistent re-runs. | **PASS** |
| **`OPT-DB-02`** | `tarkik-storage` | `db.rs`: Zero-alloc `try_for_each_record` sync | Replaced `all_records()` clone of entire table with zero-allocation streaming sync; used `&'static str` discriminants to eliminate 10,000+ heap string allocations during persistence. | **PASS** |
| **`OPT-MCP-03`** | `tarkik-mcp` | `tools.rs`: `(score, SymbolId)` Top-K Sort | Replaced allocating 1,000+ `serde_json::Value` trees upfront with compact 12-byte integer tuple sort; only top `limit` results are formatted to JSON. | **PASS** |
| **`OPT-MCP-04`** | `tarkik-mcp` | `tools.rs`: $O(1)$ `find_symbol_id` Lookup | Replaced `all_records().find(...)` table cloning with $O(1)$ `interner.lookup` and `find_by_qualified_name` / `find_by_name`. | **PASS** |
| **`OPT-MCP-05`** | `tarkik-mcp` | `tools.rs`: Targeted File Loading in `build_context` | Replaced scanning and loading all 5,000 repository files into RAM with targeted loading of only the ~10 files matching query candidates. | **PASS** |
