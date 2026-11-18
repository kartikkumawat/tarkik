# Architecture Audit: Tarkik Engine Workspace

**Document Version:** 1.0.0  
**Audit Date:** 2026-11-18  
**Scope:** Complete Rust Workspace (15 Crates/Apps, 37,469 LoC Analyzed)  
**Host Architecture:** Microsoft Windows NT 10.0.19045.0, Intel(R) Core(TM) i7-4600U CPU @ 2.10GHz (2 Cores / 4 Threads), 8 GB Physical RAM  
**Compiler:** rustc 1.98.1 (48a229cea 2026-09-01), cargo 1.98.1  

---

## 1. Executive Summary

Tarkik Engine is a high-performance repository intelligence, static analysis, call graph construction, change impact analysis, and architecture exploration platform. The workspace consists of **15 member packages** (13 library crates and 2 application binaries).

While the computational primitives (Petgraph graph representation, Tree-sitter parsing, Tantivy search indexing, and SQLite WAL storage) are inherently high-performance, the workspace currently suffers from several architectural inefficiencies:

1. **Absence of Unified Asynchronous Runtime (Tokio):** `tarkik-explorer` and `tarkik-mcp` implement networking and RPC via raw `std::net::TcpListener`, dedicated OS threads, and blocking synchronous stdio loops rather than a shared, bounded Tokio event-loop runtime.
2. **Thread Pool Proliferation:** The workspace concurrently instantiates multiple independent concurrency abstractions:
   - `rayon` global/local pools for CPU-heavy parsing and analysis.
   - 12 raw operating system threads in `ExplorerServer` for loopback HTTP request handling.
   - Dedicated OS threads for background streaming file discovery in `RepositoryScanner`.
   - OS background threads in `FileSystemWatcher` using `crossbeam_channel`.
   - On a 2-core / 4-thread machine, this causes unnecessary thread context switching and scheduling overhead.
3. **Redundant Cloning & Heap Allocation Hotspots:** The static analyzer detected 377 optimization findings (353 in production code), including 329 excessive clone sites and 19 repeated allocations in tight loops.
4. **Ad-Hoc Observability:** Production logging is currently fragmented, using basic `tracing_subscriber::fmt` with plain stderr/stdout writers without structured JSON emission, OpenTelemetry context propagation, metric collectors (Prometheus), or operational health probes.

---

## 2. Complete Workspace Crate Topology & Dependency Graph

```
                                  +-------------------+
                                  |    tarkik-core    |
                                  +---------+---------+
                                            |
         +-------------------+--------------+--------------+-------------------+
         |                   |                             |                   |
+--------v----------+ +------v-----------+        +--------v----------+ +------v-----------+
| tarkik-filesystem | | tarkik-language  |        |  tarkik-storage   | |   tarkik-graph   |
+--------+----------+ +------+-----------+        +--------+----------+ +------+-----------+
         |                   |                             |                   |
         +---------+---------+                             |                   |
                   |                                       |                   |
         +---------v---------+                             |                   |
         |   tarkik-parser   |                             |                   |
         +---------+---------+                             |                   |
                   |                                       |                   |
         +---------v---------+                             |                   |
         |  tarkik-semantic  |                             |                   |
         +----+----+----+----+                             |                   |
              |    |    |                                  |                   |
    +---------+    |    +-------------------+              |                   |
    |              |                        |              |                   |
+---v----------+   |                 +------v-----------+  |                   |
| tarkik-impact|   |                 |tarkik-incremental|  |                   |
+---+----------+   |                 +------+-----------+  |                   |
    |              |                        |              |                   |
    |      +-------v----------+             |              |                   |
    |      |  tarkik-context  |             |              |                   |
    |      +-------+----------+             |              |                   |
    |              |                        |              |                   |
    |      +-------v----------+             |              |                   |
    |      | tarkik-analyzer  |             |              |                   |
    |      +-------+----------+             |              |                   |
    |              |                        |              |                   |
    +-------+------+------+                 |              |                   |
            |             |                 |              |                   |
            |      +------v-----------+     |              |                   |
            |      | tarkik-explorer  <-----+--------------+-------------------+
            |      +------+-----------+
            |             |
+-----------v-------------v-----------+          +-----------------------------------+
|             tarkik-cli              |          |            tarkik-mcp             |
+-------------------------------------+          +-----------------------------------+
            |                                                      |
            +------------------------+-----------------------------+
                                     |
                          +----------v----------+
                          |    tarkik-python    |
                          +---------------------+
```

### Detailed Crate Responsibilities

| Crate | Path | Core Responsibility | Key Dependencies |
| :--- | :--- | :--- | :--- |
| **`tarkik-core`** | `crates/tarkik-core` | Lean domain primitives: `SymbolId`, `FileId`, `RevisionId`, `Span`, `StringInterner`, `Confidence`, `RelationshipKind`, `ContextTier`. Zero internal workspace dependencies. | `blake3`, `parking_lot`, `serde`, `smallvec`, `thiserror` |
| **`tarkik-filesystem`** | `crates/tarkik-filesystem` | Secure file discovery, `.gitignore` parsing, BLAKE3 content hashing, binary/secret detection, and filesystem change notification (`notify`). | `ignore`, `notify`, `rayon`, `crossbeam-channel`, `tarkik-core` |
| **`tarkik-language`** | `crates/tarkik-language` | AST grammar registry and tree-sitter language adapters for Python and Rust. | `tree-sitter`, `tree-sitter-python`, `tree-sitter-rust`, `tarkik-core` |
| **`tarkik-parser`** | `crates/tarkik-parser` | Multi-core parallel parser pool (`ParserPool`), iterative CST traversal, syntax error recovery, and declaration extraction. | `tree-sitter`, `tarkik-language`, `tarkik-filesystem` |
| **`tarkik-semantic`** | `crates/tarkik-semantic` | Lexical scope resolution, cross-file reference linking, SQL DDL schema correlation, and rich parameter/decorator extraction. | `tarkik-parser`, `tarkik-core`, `parking_lot`, `rayon` |
| **`tarkik-graph`** | `crates/tarkik-graph` | Directed code flow graphs (`TarkikGraph`), strongly connected components (`detect_cycles`), reachability, and topological sorting. | `petgraph`, `tarkik-semantic`, `tarkik-core` |
| **`tarkik-storage`** | `crates/tarkik-storage` | SQLite WAL persistence (`rusqlite`), Zstandard compressed snapshots (`zstd`), content-addressed store (CAS), and quota management. | `rusqlite`, `zstd`, `tarkik-core`, `tarkik-graph` |
| **`tarkik-incremental`**| `crates/tarkik-incremental` | Fine-grained delta computation, Salsa-style memoization, and incremental re-indexing over file change streams. | `tarkik-semantic`, `tarkik-graph`, `tarkik-storage`, `notify` |
| **`tarkik-context`** | `crates/tarkik-context` | 5-tier progressive context retrieval (L1 Project to L5 Evidence), Tantivy RAM BM25 search index, and LLM token budgeting. | `tantivy`, `tarkik-graph`, `tarkik-core` |
| **`tarkik-impact`** | `crates/tarkik-impact` | Blast radius calculation, recursive downstream caller traversal, risk scoring, and test linkage recommendations. | `tarkik-graph`, `tarkik-semantic`, `tarkik-core` |
| **`tarkik-analyzer`** | `crates/tarkik-analyzer` | 12-rule static performance and memory optimization audit engine (detecting allocations in loops, excessive cloning, etc.). | `tarkik-semantic`, `tarkik-graph`, `tarkik-core` |
| **`tarkik-explorer`** | `crates/tarkik-explorer` | Interactive web UI backend, dynamic programming critical path evaluation, standalone HTML/Markdown exports, and loopback HTTP server. | `tarkik-context`, `tarkik-impact`, `flate2`, `parking_lot` |
| **`tarkik-python`** | `crates/tarkik-python` | High-performance CPython C-extension bindings (`pyo3` 0.22) supporting Python 3.13 free-threaded execution (PEP 703). | `pyo3`, `tarkik-core`, `tarkik-semantic`, `tarkik-graph` |
| **`tarkik-cli`** | `apps/tarkik-cli` | Unified developer command-line interface supporting `run`, `audit`, `impact`, and `ui` subcommands. | All core/explorer/analyzer crates, `anyhow` |
| **`tarkik-mcp`** | `apps/tarkik-mcp` | Model Context Protocol JSON-RPC 2.0 stdio server providing AI pair-programming agent tools. | `tarkik-context`, `tarkik-impact`, `serde_json` |

---

## 3. Important Execution Paths

### 3.1. CLI 5-Phase Analysis Pipeline (`tarkik [TARGET_DIR]`)
```mermaid
flowchart TD
    A[Start: tarkik] --> B[Phase 1: RepositoryScanner\nBackground Streaming Walk]
    B --> C[Phase 2: Rayon ThreadPool\nTree-sitter Parsing]
    C --> D[Phase 3: SemanticAnalyzer\nScope Tree & Ref Extraction]
    D --> E[Phase 3.2: ReferenceResolver\nCross-File Linking]
    E --> F[Phase 4: GraphBuilder\nPetgraph Call Graph Ingestion]
    F --> G[Phase 4.2: detect_cycles\nTarjan SCC Analysis]
    G --> H[Phase 5: StorageEngine\nIn-Memory / SQLite WAL + Zstd L7]
    H --> I[Print Pipeline Summary Report]
```

### 3.2. Explorer UI & Web Server (`tarkik ui`)
```mermaid
flowchart TD
    A[tarkik ui] --> B[ExplorerEngine::open\nBounded Parse 4 threads]
    B --> C[rebuild_derived_store\nGraph & Index Ingestion]
    C --> D[Prune Ephemeral AST Scope & Ref memory]
    D --> E[Tantivy SearchIndex Commit in RAM]
    E --> F[ExplorerServer::start\nLoopback HTTP + SSE Watcher]
    F --> G[Browser Connects to /api/overview & /api/workflow]
    G --> H[DP Critical Path & Subgraph Caching]
```

### 3.3. Model Context Protocol Server (`tarkik-mcp`)
```mermaid
flowchart TD
    A[tarkik-mcp stdin] --> B[McpServer::handle_line\nJSON-RPC 2.0 Deserialization]
    B --> C{Method Dispatch}
    C -->|tools/list| D[List 10 Semantic Analysis Tools]
    C -->|tools/call| E[Execute Tool via McpState]
    E --> F[Query Tantivy / Petgraph / Impact]
    F --> G[JSON-RPC 2.0 Response on stdout]
```

---

## 4. Identified Architectural Bottlenecks & Systemic Risks

### 4.1. Concurrency & Runtime Bottlenecks
- **Lack of Unified Tokio Runtime:**
  The project currently runs on ad-hoc threads: `std::thread::spawn` for the scanner, raw `std::net::TcpListener` with 12 OS threads for HTTP in `ExplorerServer`, and a blocking while-loop over `BufReader::lines()` in `tarkik-mcp`. This wastes OS stack memory (~1MB per thread on Windows) and prevents cooperative async scheduling.
- **Rayon vs OS Thread Interleaving:**
  `SemanticPipeline` spawns a background thread that streams to a Rayon pool, while the CLI runs on the main thread. On dual-core processors, competing Rayon worker threads and background threads cause thread oversubscription and cache eviction.

### 4.2. Memory Management Bottlenecks
- **Excessive Cloning (OPT-002):**
  The static analyzer flagged 329 excessive cloning instances. Specifically:
  - Cloning `String` paths across `SymbolDetailResponse`, `WorkflowNodeDto`, and `CallSiteRecord`.
  - In `rebuild_derived_store`, cloning `SchemaModel` and `DbOperation` instances across sorted file collections.
- **Repeated Loop Allocations (OPT-001):**
  19 locations allocate fresh `Vec::new()` or `HashMap::new()` within iterative loops (e.g., in `rebuild_derived_store`, `write_schemas_section`, `resolve_imports_from_file_data`, and `get_scc_analysis`). These should be hoisted or cleared and reused.
- **Unbounded Memory Caches:**
  `workflow_cache` in `ExplorerEngine` is an unbudgeted `HashMap<WorkflowCacheKey, Arc<WorkflowGraphResponse>>`. In long-lived UI sessions with deep explorations, this cache grows monotonically without eviction or LRU bounds.

### 4.3. Observability & Telemetry Gaps
- **Unstructured Logging:**
  Current logging relies on `tracing_subscriber::fmt::init()` or `tracing_subscriber::fmt().with_writer(io::stderr)`. There is no structured JSON output mode, no rolling file appender, no configurable retention policy, and no panic hook to guarantee flushed diagnostics.
- **Absence of Metrics & Health Probes:**
  There are no Prometheus metrics or internal telemetry counters tracking RSS, allocation rates, queue wait times, or cache hit ratios.
- **Trace Context Propagation:**
  Operations spanning multiple crates (e.g., CLI -> Explorer -> Semantic -> Storage) lack trace context propagation.

---

## 5. Architectural Recommendations

1. **Adopt a Centralized Tokio Runtime Architecture:**
   Transition network I/O (`tarkik-explorer` HTTP/SSE server, future WebSocket/gRPC, and `tarkik-mcp` async stdio/TCP) to an asynchronous Tokio runtime, while routing CPU-intensive parsing and graph traversal through bounded blocking pools (`tokio::task::spawn_blocking` and a controlled Rayon pool).
2. **Implement Centralized Production Observability:**
   Build a unified telemetry subsystem in `tarkik-core` supporting:
   - Configurable logging profiles (`Production` JSON, `Development` human-readable).
   - Non-blocking rolling file appender with size and time rotation.
   - Core runtime metrics (RSS, task count, queue depth, cache hits/misses).
   - Structured secret redaction.
3. **Eliminate High-Priority Static Analyzer Findings:**
   Systematically address the 19 allocation-in-loop warnings and hoist temporary vectors. Apply `Arc<str>` or `Cow<'static, str>` to deduplicate recurrent identifier strings.
4. **Enforce Memory Budgets & Bounded Caches:**
   Replace unbounded HashMaps (such as `workflow_cache`) with capacity-constrained LRU or size-budgeted caches.
