# Architecture Audit: Tarkik Engine Workspace

**Document Version:** 1.1.0  
**Audit Date:** 2026-11-19  
**Auditor:** Principal Systems Architect & Concurrency Engineering Team (Milestone 1 Discovery)  
**Scope:** Complete Rust Workspace (15 Crates/Apps, 121 Rust Files, 33,967 Lines of Production & Test Code)  
**Host Architecture:** Microsoft Windows NT 10.0.19045.0, Intel(R) Core(TM) i7-4600U CPU @ 2.10GHz (2 Physical Cores / 4 Logical Processors), 8 GB Physical RAM  
**Compiler:** rustc 1.98.1 (48a229cea 2026-09-01), cargo 1.98.1  
**Default Build Profile:** `profile.dev` (`opt-level = 1`, dependencies `opt-level = 2`)

---

## 1. Executive Summary

Tarkik Engine is a high-performance repository intelligence, static analysis, call graph construction, change impact analysis, and architecture exploration platform. The workspace consists of **15 member packages** (13 library crates under `crates/` and 2 application binaries under `apps/`).

The architecture is governed by **6 Core Architecture Principles**:
1. **Source Code is Authoritative:** Summaries, AST caches, and graph nodes never replace original source files.
2. **Analysis Must Be Revision-Aware:** Every graph node, edge, and response is linked to its source code revision (BLAKE3 hash / git commit).
3. **Analysis Must Be Incremental:** A single function modification only recomputes affected components; whole-repository rescanning is strictly forbidden for edits.
4. **Derived Data Must Be Rebuildable:** AST caches, Tantivy search indices, and graph databases are ephemeral and deterministically reconstructible.
5. **Unknown Information Stays Unknown:** Static analysis never guesses relationships; confidence is explicitly tagged (`Confirmed`, `Inferred`, or `Unresolved`).
6. **Progressive Context Retrieval:** Context retrieval for AI agents is tiered across 5 levels (Level 1 Project -> Level 2 Module -> Level 3 Symbol -> Level 4 Relationships -> Level 5 Evidence) to minimize token consumption.

### Key Audit Findings & Architectural Deficiencies:

1. **Absence of Unified Asynchronous Runtime (`tokio`):**  
   The workspace currently lacks an asynchronous runtime. Networking in `tarkik-explorer` and JSON-RPC in `tarkik-mcp` are implemented via synchronous blocking OS primitives (`std::net::TcpListener`, `BufReader::read_line`), which blocks threads during I/O and prevents cooperative task scheduling.
2. **Thread Proliferation & Oversubscription:**  
   Multiple uncoordinated concurrency abstractions run simultaneously:
   - A global Rayon thread pool (`num_threads` = 4) for streaming pipeline parsing.
   - A dedicated Rayon pool in `ExplorerEngine` (`num_threads` tuned to 4).
   - Up to 4 dedicated HTTP worker threads in `ExplorerServer`.
   - A dedicated polling accept thread in `ExplorerServer` (sleeping 20ms on `WouldBlock`).
   - A dedicated live filesystem watcher thread in `ExplorerServer`.
   - A dedicated debounced watcher thread in `tarkik-filesystem`.
   - A dedicated background profiler thread in `tarkik-core` (sampling every 5s).
   - Ad-hoc unnamed threads spawned for background streaming file discovery in `ParserPipeline` and `SemanticPipeline`.  
   On the dual-core / 4-thread host, 12+ concurrent threads cause thread oversubscription, context-switch latency, and cache line invalidation.
3. **HTTP Worker Starvation by SSE Clients:**  
   In `tarkik-explorer/src/server.rs`, Server-Sent Events (SSE) connections (`/api/events`) hijack an HTTP worker thread and hold it in an infinite `while` loop until disconnection. Because the worker pool size is 4 (on standard tier), if 4 browser tabs or clients connect to SSE, **100% of HTTP worker threads are permanently occupied**, starving all regular HTTP requests (`/api/overview`, `/api/workflow`) and freezing the server.
4. **Unbounded Queues in Filesystem Watchers (4 Vulnerabilities):**  
   Four file watcher channels use `crossbeam_channel::unbounded`:
   - `crates/tarkik-filesystem/src/watcher.rs:99` (`out_tx, out_rx = unbounded::<FileEvent>()`)
   - `crates/tarkik-filesystem/src/watcher.rs:100` (`raw_tx, raw_rx = unbounded::<notify::Result<Event>>()`)
   - `crates/tarkik-incremental/src/watcher.rs:23` (`tx, rx = unbounded()`)
   - `crates/tarkik-explorer/src/server.rs:151` (`fs_tx, fs_rx = unbounded::<notify::Result<Event>>()`)  
   During high-frequency filesystem churn (e.g., `git checkout`, large compiler builds), unconsumed events grow without bound in memory, presenting a Denial-of-Service / Out-Of-Memory risk.
5. **Single-Threaded Synchronous MCP Loop:**  
   `apps/tarkik-mcp` runs a single-threaded blocking loop on `io::stdin().lock()`. All heavy tool executions (graph traversals, blast radius calculations, Tantivy queries) run synchronously on this main thread, completely freezing the JSON-RPC communication channel during computation.
6. **Lack of Graceful Shutdown & Signal Handling:**  
   `apps/tarkik-cli ui` runs `loop { std::thread::sleep(Duration::from_secs(60)); }`. Ctrl+C terminates the process abruptly without invoking `server.stop()`, risking corrupted SQLite WAL files and leaving background threads dangling.
7. **Multi-Thread Contention on `SymbolTable`:**  
   `crates/tarkik-semantic/src/symbol_table.rs` protects all symbol records and 4 lookup indices with a single `parking_lot::RwLock<TableInner>`. During parallel Rayon AST parsing, all threads repeatedly acquire an exclusive write lock to insert symbols, serializing compute threads.
8. **Double File Open in Filesystem Scanner:**  
   `crates/tarkik-filesystem/src/scanner.rs` opens every candidate file once to read a preview buffer (8 KB) for binary/secret detection, and then calls `ContentHasher::hash_file(path)`, which opens the exact same file a second time to compute the BLAKE3 hash. This doubles file open syscall overhead across thousands of files.
9. **Hardcoded Tantivy RAM Buffer (50 MB):**  
   `crates/tarkik-context/src/search_index.rs` hardcodes `index.writer(50_000_000)`, unconditionally allocating 50 MB of memory for Tantivy indexing, regardless of the host machine's hardware tier.
10. **Unbounded Incremental In-Memory State:**  
    `crates/tarkik-incremental/src/runtime.rs` stores `CachedFile` records in an unbounded `HashMap<FileId, CachedFile>`, retaining full source code (`Arc<str>`) and Tree-sitter `Tree` objects indefinitely without LRU eviction.

---

## 2. Complete Workspace Crate Topology & Layered Dependency DAG

The workspace is strictly partitioned into **8 architectural layers** (Layers 0 through 7). The dependency graph forms a strict Directed Acyclic Graph (DAG) with zero circular dependencies.

```
+-------------------------------------------------------------------------------------------------------+
| LAYER 7: APPLICATIONS & FFI EXTENSIONS                                                                |
|   +-----------------------+     +-----------------------+     +-----------------------------------+   |
|   |   apps/tarkik-cli     |     |    apps/tarkik-mcp    |     |      crates/tarkik-python         |   |
|   +-----------+-----------+     +-----------+-----------+     +-----------------+-----------------+   |
+---------------|-----------------------------|-----------------------------------|---------------------+
                |                             |                                   |
+---------------v-----------------------------v-----------------------------------v---------------------+
| LAYER 6: STATIC AUDIT & WEB EXPLORATION ENGINE                                                        |
|   +------------------------------------+             +--------------------------------------------+   |
|   |      crates/tarkik-analyzer        |             |          crates/tarkik-explorer            |   |
|   +-----------------+------------------+             +------------------+-------------------------+   |
+---------------------|---------------------------------------------------|-----------------------------+
                      |                                                   |
+---------------------v---------------------------------------------------v-----------------------------+
| LAYER 5: INCREMENTAL RUNTIME, IMPACT ANALYSIS & CONTEXT SEARCH                                        |
|   +-----------------------+     +-----------------------+     +-----------------------------------+   |
|   |  tarkik-incremental   |     |     tarkik-impact     |     |          tarkik-context           |   |
|   +-----------+-----------+     +-----------+-----------+     +-----------------+-----------------+   |
+---------------|-----------------------------|-----------------------------------|---------------------+
                |                             |                                   |
+---------------v-----------------------------v-----------------------------------v---------------------+
| LAYER 4: GRAPH MODELS & PERSISTENCE                                                                   |
|   +------------------------------------+             +--------------------------------------------+   |
|   |        crates/tarkik-graph         |             |           crates/tarkik-storage            |   |
|   +-----------------+------------------+             +------------------+-------------------------+   |
+---------------------|---------------------------------------------------|-----------------------------+
                      |                                                   |
+---------------------v---------------------------------------------------v-----------------------------+
| LAYER 3: LEXICAL SCOPES & REFERENCE RESOLUTION                                                        |
|   +-----------------------------------------------------------------------------------------------+   |
|   |                                    crates/tarkik-semantic                                     |   |
|   +-----------------------------------------------+-----------------------------------------------+   |
+---------------------------------------------------|---------------------------------------------------+
                                                    |
+---------------------------------------------------v---------------------------------------------------+
| LAYER 2: SYNTAX PARSING & CST EXTRACTION                                                              |
|   +-----------------------------------------------------------------------------------------------+   |
|   |                                     crates/tarkik-parser                                      |   |
|   +---------------------------------------+-------------------+-----------------------------------+   |
+-------------------------------------------|-------------------|---------------------------------------+
                                            |                   |
+-------------------------------------------v-+               +-v---------------------------------------+
| LAYER 1: DISCOVERY & GRAMMAR REGISTRY       |               |                                         |
|   +---------------------------------------+ |               | +-------------------------------------+ |
|   |        crates/tarkik-filesystem       | |               | |       crates/tarkik-language        | |
|   +-------------------+-------------------+ |               | +-------------------+-----------------+ |
+-----------------------|---------------------+               +---------------------|-------------------+
                        |                                                           |
+-----------------------v-----------------------------------------------------------v-------------------+
| LAYER 0: CORE FOUNDATION & DOMAIN PRIMITIVES                                                          |
|   +-----------------------------------------------------------------------------------------------+   |
|   |                                      crates/tarkik-core                                       |   |
|   +-----------------------------------------------------------------------------------------------+   |
+-------------------------------------------------------------------------------------------------------+
```

### Detailed Crate Responsibilities, Inventory & Dependency Matrix

| Layer | Crate / App | Path | Files | LoC | Core Responsibility | Internal Dependencies | Primary External Crates |
| :--- | :--- | :--- | :---: | :---: | :--- | :--- | :--- |
| **0** | `tarkik-core` | `crates/tarkik-core` | 10 | 1,842 | Fundamental types (`SymbolId`, `FileId`, `RevisionId`, `Span`, `Confidence`, `StringInterner`, `HardwareProfile`, `AdaptiveConfig`, `EngineMetrics`, `SecretRedactor`). | *None (Root)* | `parking_lot`, `blake3`, `smallvec`, `serde`, `thiserror`, `tracing` |
| **1** | `tarkik-filesystem` | `crates/tarkik-filesystem` | 7 | 1,824 | Repository discovery, `.gitignore` traversal, BLAKE3 content hashing, binary/secret detection, and debounced filesystem watching. | `tarkik-core` | `ignore`, `notify`, `rayon`, `crossbeam-channel`, `parking_lot`, `tokei` |
| **1** | `tarkik-language` | `crates/tarkik-language` | 6 | 896 | Multi-language grammar registry, Tree-sitter adapter trait, and language bindings for Python and Rust. | `tarkik-core` | `tree-sitter`, `tree-sitter-python`, `tree-sitter-rust`, `smallvec` |
| **2** | `tarkik-parser` | `crates/tarkik-parser` | 8 | 1,532 | Thread-safe `ParserPool`, iterative heap AST traversal, syntax error recovery, and declaration extraction. | `tarkik-core`, `tarkik-filesystem`, `tarkik-language` | `tree-sitter`, `rayon`, `crossbeam-channel`, `parking_lot`, `smallvec` |
| **3** | `tarkik-semantic` | `crates/tarkik-semantic` | 9 | 3,124 | Lexical `ScopeTree`, `SymbolTable`, cross-file `ReferenceResolver`, SQL DDL extraction, parameter defaults, and call-site arguments. | `tarkik-core`, `tarkik-filesystem`, `tarkik-language`, `tarkik-parser` | `tree-sitter`, `rayon`, `crossbeam-channel`, `parking_lot`, `smallvec` |
| **4** | `tarkik-graph` | `crates/tarkik-graph` | 7 | 2,145 | Directed call graphs (`TarkikGraph`) on Petgraph `StableGraph`, dual 12-byte compact adjacency index, cycle detection (Tarjan SCC), topological sort. | `tarkik-core`, `tarkik-semantic` | `petgraph`, `smallvec`, `parking_lot`, `rayon` |
| **4** | `tarkik-storage` | `crates/tarkik-storage` | 8 | 2,410 | SQLite WAL metadata storage (`rusqlite`), Zstandard compressed graph snapshots (L7) & deltas (L3), CAS blob deduplication. | `tarkik-core`, `tarkik-filesystem`, `tarkik-graph`, `tarkik-semantic` | `rusqlite`, `zstd`, `blake3`, `parking_lot`, `smallvec` |
| **5** | `tarkik-incremental` | `crates/tarkik-incremental` | 5 | 1,480 | Invalidation runtime, Salsa early-cutoff change classification, document edits, incremental re-parsing, and `RepoWatcher`. | `tarkik-core`, `tarkik-filesystem`, `tarkik-language`, `tarkik-parser`, `tarkik-semantic`, `tarkik-graph`, `tarkik-storage` | `tree-sitter`, `notify`, `crossbeam-channel`, `parking_lot`, `blake3` |
| **5** | `tarkik-impact` | `crates/tarkik-impact` | 4 | 1,290 | Change impact analysis, transitive blast radius evaluation via reverse BFS, risk scoring (`Low` to `Critical`), and test linkage. | `tarkik-core`, `tarkik-semantic`, `tarkik-graph`, `tarkik-language`, `tarkik-filesystem` | `petgraph`, `regex`, `parking_lot`, `smallvec` |
| **5** | `tarkik-context` | `crates/tarkik-context` | 6 | 1,912 | Tantivy RAM BM25 search index, multi-signal ranking (BM25 50%, Graph 30%, Recency 20%), 5-tier context assembly, token budgeting. | `tarkik-core`, `tarkik-semantic`, `tarkik-graph`, `tarkik-storage`, `tarkik-incremental` | `tantivy`, `regex`, `parking_lot`, `smallvec` |
| **6** | `tarkik-analyzer` | `crates/tarkik-analyzer` | 4 | 1,675 | Static analysis engine enforcing 12 memory and performance rules (OPT-001 through OPT-012), code health scoring. | `tarkik-core`, `tarkik-parser`, `tarkik-semantic`, `tarkik-graph`, `tarkik-language`, `tarkik-filesystem` | `tree-sitter`, `rayon`, `regex`, `smallvec` |
| **6** | `tarkik-explorer` | `crates/tarkik-explorer` | 5 | 5,120 | Web UI backend, dynamic programming critical path evaluator, standalone HTML/Markdown exporter, loopback HTTP/SSE server. | `tarkik-core`, `tarkik-filesystem`, `tarkik-language`, `tarkik-parser`, `tarkik-semantic`, `tarkik-graph`, `tarkik-context`, `tarkik-impact` | `flate2`, `rayon`, `crossbeam-channel`, `parking_lot`, `notify`, `ignore` |
| **7** | `tarkik-python` | `crates/tarkik-python` | 2 | 1,890 | High-performance CPython C-extension bindings (`pyo3` 0.22) supporting Python 3.13 free-threaded execution (PEP 703). | All 11 library crates | `pyo3`, `parking_lot`, `blake3` |
| **7** | `tarkik-cli` | `apps/tarkik-cli` | 1 | 1,491 | Unified CLI (`run`, `audit`, `ui`, `profile-report`) executing the 5-phase pipeline and web explorer. | 10 library crates | `anyhow`, `tracing-subscriber` |
| **7** | `tarkik-mcp` | `apps/tarkik-mcp` | 6 | 1,320 | Model Context Protocol JSON-RPC 2.0 stdio server providing 10 semantic analysis tools for AI pair programming. | 9 library crates | `serde_json`, `parking_lot`, `blake3`, `regex`, `tracing-subscriber` |

---

## 3. Thread Models & Concurrency Inventory

### Thread & Task Inventory Table

| ID | Component | File & Location | Thread / Runtime Mechanism | Pool Size / Allocation | Thread Name | Execution Characteristics | Failure Mode / Concurrency Hazard |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **TH-01** | Rayon Global Pool | `SemanticPipeline`, `ParserPipeline` | Rayon global thread pool (`rayon::scope`) | Auto (Logical CPUs = 4) | `rayon-worker-#` | CPU-intensive Tree-sitter parsing & symbol extraction | Contends with other pools for physical cores. |
| **TH-02** | Rayon Custom Pool | `ExplorerEngine::open` (`engine.rs:320`) | Local `rayon::ThreadPool` | Configured by `adaptive_cfg.rayon_threads` (4) | `tarkik-parse-{i}` | Concurrent AST parsing and file extraction in UI startup | Oversubscribes cores when run concurrently with global Rayon pool. |
| **TH-03** | HTTP Workers | `ExplorerServer::start` (`server.rs:62`) | Dedicated OS threads (`thread::Builder`) | Configured by `adaptive_cfg.tokio_workers` (4) | `tarkik-http-{idx}` | Blocking loop receiving from `req_rx` channel | **CRITICAL: SSE worker starvation.** `handle_sse` holds worker indefinitely. |
| **TH-04** | HTTP Accept Loop | `ExplorerServer::start` (`server.rs:79`) | Dedicated OS thread (`thread::Builder`) | 1 Thread | `tarkik-accept` | Polling `TcpListener::accept` with 20ms sleep | CPU waste on sleep loop; drops connections on queue saturation. |
| **TH-05** | Explorer Watcher | `ExplorerServer::start` (`server.rs:110`) | Dedicated OS thread (`thread::Builder`) | 1 Thread | `tarkik-watcher` | Blocks on `fs_rx.try_recv()`, pushes revision updates | High-frequency churn fills unbounded queue. |
| **TH-06** | FS Debouncer | `FileSystemWatcher` (`watcher.rs:119`) | Dedicated OS thread (`thread::Builder`) | 1 Thread | `tarkik-fs-watcher` | Blocks on `raw_rx.recv()`, computes BLAKE3 hashes | Computes hashes synchronously on debouncer thread. |
| **TH-07** | System Profiler | `SystemProfiler` (`profiler.rs:270`) | Dedicated OS thread (`thread::Builder`) | 1 Thread | `tarkik-profiler` | Sleeps 5s, reads process RSS & CPU, writes NDJSON | Low overhead, but extra thread context switch. |
| **TH-08** | Streaming Scanner | `ParserPipeline` (`pipeline.rs:154`) | Raw OS thread (`std::thread::spawn`) | 1 Thread per scan | *Unnamed* | Walks directory tree, pushes to bounded channel | Unnamed thread makes diagnostics and panic tracing difficult. |
| **TH-09** | Streaming Scanner | `SemanticPipeline` (`pipeline.rs:207`) | Raw OS thread (`std::thread::spawn`) | 1 Thread per scan | *Unnamed* | Walks directory tree, pushes to bounded channel | Unnamed thread makes diagnostics and panic tracing difficult. |
| **TH-10** | MCP Stdio Loop | `McpServer::run` (`server.rs:146`) | Main application thread | 1 Thread (Main) | `main` | Synchronously reads stdin and executes tools | **CRITICAL: Tool calls block JSON-RPC loop.** No async offload. |
| **TH-11** | CLI UI Idle Wait | `apps/tarkik-cli` (`main.rs:1234`) | Main application thread | 1 Thread (Main) | `main` | Infinite loop: `sleep(Duration::from_secs(60))` | **CRITICAL: No signal interception.** Process killed uncleanly on Ctrl+C. |

---

## 4. Channel Boundaries, Queue Capacities & Backpressure

### Comprehensive Channel Inventory Table

| Channel ID | File & Line | Message Type | Capacity | Bounded / Unbounded | Producer(s) | Consumer(s) | Backpressure / Drop Policy | Risk Level & Impact |
| :--- | :--- | :--- | :---: | :---: | :--- | :--- | :--- | :---: |
| **CH-01** | `filesystem/src/watcher.rs:99` | `FileEvent` | $\infty$ | **UNBOUNDED** | `run_debounced_event_loop` | External watcher subscriber (`event_receiver`) | None. Unconsumed events accumulate infinitely in memory. | **HIGH**: Memory bloat during burst file churn. |
| **CH-02** | `filesystem/src/watcher.rs:100` | `notify::Result<Event>` | $\infty$ | **UNBOUNDED** | `notify` OS callback thread | `run_debounced_event_loop` | None. Operating system events dumped without limit. | **HIGH**: Queue overflow during rapid git branch switches. |
| **CH-03** | `incremental/src/watcher.rs:23` | `notify::Result<Event>` | $\infty$ | **UNBOUNDED** | `notify` OS callback thread | `RepoWatcher::process_events` | None. Events accumulate until explicitly polled by runtime. | **HIGH**: Unbudgeted memory leak if polling pauses. |
| **CH-04** | `explorer/src/server.rs:151` | `notify::Result<Event>` | $\infty$ | **UNBOUNDED** | `RecommendedWatcher` callback | `run_watcher_loop` | None. Watcher loop drains via `try_recv()`, but burst writes can spike. | **HIGH**: Memory surge during continuous live reload. |
| **CH-05** | `explorer/src/server.rs:51` | `TcpStream` | 256 | **BOUNDED** | `tarkik-accept` thread | `tarkik-http-{i}` worker threads | `tx.try_send(stream)`: Drops connection with warning when full. | **MEDIUM**: Drops valid requests under sudden burst load. |
| **CH-06** | `explorer/src/server.rs:576` | `u64` (RevisionId) | 16 | **BOUNDED** | `run_watcher_loop` | `handle_sse` client loop | Blocks or drops revision update if client queue is full. | **LOW**: Capped at 16 SSE clients; bounded channel size 16. |
| **CH-07** | `parser/src/pipeline.rs:147` | `DiscoveredFile` | 512 | **BOUNDED** | Background scanner thread | Rayon worker threads | Natural backpressure: `tx.send(file)` blocks scanner thread. | **LOW / OPTIMAL**: Well-bounded streaming flow control. |
| **CH-08** | `semantic/src/pipeline.rs:199` | `DiscoveredFile` | 512 | **BOUNDED** | Background scanner thread | Rayon worker threads | Natural backpressure: `tx.send(file)` blocks scanner thread. | **LOW / OPTIMAL**: Well-bounded streaming flow control. |

---

## 5. Important Execution Paths & Lifecycle Flows

### 5.1. CLI 5-Phase Full Workspace Pipeline (`tarkik [TARGET_DIR]`)

```mermaid
sequenceDiagram
    autonumber
    participant Main as CLI Main Thread
    participant Scan as Scanner Thread
    participant Rayon as Rayon Worker Pool
    participant Sem as Semantic Analyzer & SymbolTable
    participant Graph as Petgraph GraphBuilder
    participant Storage as SQLite StorageEngine

    Main->>Scan: std::thread::spawn(scanner.scan_repository_streaming)
    Scan-->>Main: DiscoveredFile stream over bounded channel (cap: 512)
    Main->>Rayon: rayon::scope(num_workers = 4)
    Rayon->>Sem: Concurrent parse_source & analyze_file
    Sem->>Sem: Insert symbols (contending on SymbolTable RwLock)
    Rayon-->>Main: ProcessedFileReport collection
    Main->>Rayon: par_iter() cross-file ReferenceResolver
    Rayon-->>Main: Resolved references with Confidence tags
    Main->>Graph: GraphBuilder::build(summary, symbol_table)
    Graph->>Graph: Ingest nodes, compact edges, detect_cycles (Tarjan SCC)
    Main->>Storage: StorageEngine::upsert_files_batch & sync_symbols
    Storage->>Storage: SQLite WAL transaction + Zstd L7 compression
    Main->>Main: Output formatted pipeline summary
```

### 5.2. Explorer UI & Web Server Lifecycle (`tarkik ui`)

```mermaid
sequenceDiagram
    autonumber
    participant CLI as CLI Main Thread
    participant Engine as ExplorerEngine
    participant Accept as Accept Thread (tarkik-accept)
    participant Workers as Worker Pool (tarkik-http-0..3)
    participant Watcher as Watcher Thread (tarkik-watcher)
    participant Browser as Client Browser

    CLI->>Engine: ExplorerEngine::open (SYNCHRONOUS full scan, parse, DP graph)
    Engine-->>CLI: Arc<ExplorerEngine> initialized (~1,250 ms)
    CLI->>Accept: Spawn accept loop on 127.0.0.1:port
    CLI->>Workers: Spawn 4 worker threads on bounded channel (cap: 256)
    CLI->>Watcher: Spawn file watcher thread
    CLI->>CLI: loop { sleep(60s) } (No signal handler)
    
    Browser->>Accept: HTTP GET /api/events (SSE)
    Accept->>Workers: Dispatch TcpStream over channel
    Workers->>Workers: handle_sse entered -> Worker blocked permanently!
    Note over Workers: Worker capacity reduced from 4 to 3!
    
    Browser->>Accept: HTTP GET /api/overview
    Accept->>Workers: Dispatch TcpStream to remaining worker
    Workers-->>Browser: JSON 200 OK
```

### 5.3. Model Context Protocol Server Lifecycle (`tarkik-mcp`)

```mermaid
sequenceDiagram
    autonumber
    participant Client as AI Agent / IDE
    participant Server as McpServer (Main Thread)
    participant State as McpState (Graph, Index, Storage)

    Client->>Server: JSON-RPC "initialize"
    Server-->>Client: ServerCapabilities & ServerInfo
    Client->>Server: JSON-RPC "tools/list"
    Server-->>Client: 10 Tool Definitions
    Client->>Server: JSON-RPC "tools/call" (e.g. blast_radius)
    Note over Server: Main thread blocks during heavy computation!
    Server->>State: Reverse BFS reachability traversal
    State-->>Server: ImpactReport
    Server-->>Client: JSON-RPC 200 Tool Response
```

---

## 6. Latency Budgets & Performance SLAs

The following operational latency budgets and SLAs are established for Tarkik Engine on standard dual-core host hardware:

| Subsystem / Operation | Input / Command | Baseline Latency | Latency Budget (Target) | P50 SLA | P95 SLA | P99 SLA | SLA Impact |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **CLI Micro-Startup** | `tarkik --version` / `-h` | **110.8 ms** | **< 50.0 ms** | < 30 ms | < 45 ms | < 50 ms | Cold invocation speed |
| **Single Crate Pipeline** | `tarkik crates/tarkik-explorer` | **129.4 ms** | **< 80.0 ms** | < 60 ms | < 75 ms | < 80 ms | Developer feedback loop |
| **Full Workspace Pipeline** | `tarkik .` (125 source files) | **474.0 ms** | **< 350.0 ms** | < 280 ms | < 320 ms | < 350 ms | Full repository indexing |
| **Static Code Audit** | `tarkik audit .` (12 detectors) | **333.0 ms** | **< 200.0 ms** | < 160 ms | < 190 ms | < 200 ms | CI/CD gate performance |
| **Explorer Startup (Stage 1)**| `ExplorerEngine::open_staged` | 1,249.7 ms | **< 50.0 ms** | < 20 ms | < 40 ms | < 50 ms | Time-to-First-Window |
| **Explorer UI Markdown Export**| `tarkik ui . --export-md` | **1,249.7 ms** | **< 750.0 ms** | < 600 ms | < 700 ms | < 750 ms | Documentation generation |
| **Explorer HTTP Overview** | `GET /api/overview` | ~5.0 ms | **< 5.0 ms** | < 2.0 ms | < 4.0 ms | < 5.0 ms | UI dashboard loading |
| **Explorer HTTP Workflow** | `GET /api/workflow` | ~15.0 ms | **< 15.0 ms** | < 8.0 ms | < 12.0 ms | < 15.0 ms | Graph node navigation |
| **Liveness Health Check** | `GET /health/live` | < 1.0 ms | **< 1.0 ms** | < 0.2 ms | < 0.5 ms | < 1.0 ms | Kubernetes/Container probes |
| **Readiness Health Check** | `GET /health/ready` | < 1.0 ms | **< 1.0 ms** | < 0.2 ms | < 0.5 ms | < 1.0 ms | Container traffic gating |
| **Prometheus Metrics** | `GET /metrics` | < 1.0 ms | **< 2.0 ms** | < 0.5 ms | < 1.0 ms | < 2.0 ms | Scrape interval stability |
| **MCP Tool Discovery** | `tools/list` | < 1.0 ms | **< 1.0 ms** | < 0.2 ms | < 0.5 ms | < 1.0 ms | AI tool handshake |
| **MCP BM25 Search** | `tools/call search_symbols` | ~2.0 ms | **< 2.0 ms** | < 0.8 ms | < 1.5 ms | < 2.0 ms | Interactive AI completion |
| **MCP Blast Radius** | `tools/call blast_radius` | ~7.5 ms | **< 10.0 ms** | < 5.0 ms | < 8.0 ms | < 10.0 ms | Pre-commit impact checks |
| **MCP Progressive Context** | `tools/call get_context_bundle`| ~16.0 ms | **< 15.0 ms** | < 8.0 ms | < 12.0 ms | < 15.0 ms | Prompt injection latency |
| **Incremental Parse** | Single file modification | ~0.19 ms | **< 1.0 ms** | < 0.1 ms | < 0.5 ms | < 1.0 ms | Real-time keystroke lag |
| **Incremental End-to-End**| File modify -> Graph synced | ~8.0 ms | **< 15.0 ms** | < 5.0 ms | < 10.0 ms | < 15.0 ms | Live reload sync |

---

## 7. Memory Budgets, Cache Lifecycles & Allocation Hotspots

### Subsystem Memory Budgets

| Subsystem | Metric | Current Baseline | Memory Budget | Eviction / Invalidation Policy |
| :--- | :--- | :---: | :---: | :--- |
| **CLI Micro-Commands** | Peak RSS | < 12.0 MB | **< 10.0 MB** | Immediate exit; zero persistent allocations. |
| **Full Pipeline Run** | Peak RSS | 26.98 MB | **< 20.0 MB** | AST scopes & references dropped at end of Phase 3. |
| **Static Code Audit** | Peak RSS | 14.67 MB | **< 12.0 MB** | Per-file AST allocated and dropped immediately after visitor pass. |
| **Explorer UI Daemon** | Peak RSS | 56.49 MB | **< 45.0 MB** | Ephemeral AST pruning; lazy file snippet reloading from disk. |
| **MCP Server Daemon** | Steady RSS | ~28.0 MB | **< 25.0 MB** | Graph in RAM; raw source text not retained in resident memory. |

### Memory Hotspots & Unbudgeted State Inventory

1. **Unbounded `CachedFile` Retention in `IncrementalRuntime`:**  
   `crates/tarkik-incremental/src/runtime.rs:24-39`: Every indexed file retains `content: Arc<str>` and `tree: Tree` indefinitely. On a repository with 20,000 files, this represents over 500 MB of unevicted RAM. A bounded LRU cache with source-text eviction is required.
2. **Hardcoded Tantivy RAM Buffer (50 MB):**  
   `crates/tarkik-context/src/search_index.rs:83`: `index.writer(50_000_000)`. Allocates 50 MB regardless of hardware profile. Must be scaled dynamically according to `AdaptiveConfig` (e.g. 8 MB for Constrained, 16 MB for Standard, 32 MB for High).
3. **Double File Open in `RepositoryScanner`:**  
   `crates/tarkik-filesystem/src/scanner.rs:285 & 305`: Candidate files are opened once for 8 KB preview, and opened a second time by `ContentHasher::hash_file(path)`. Must be unified into a single streaming read that computes the BLAKE3 hash while extracting the preview buffer.
4. **Dynamic Programming Memoization using Heap Strings:**  
   `crates/tarkik-explorer/src/engine.rs:142-280`: DP traversals (`dp_compute_topological_rank`, `dp_compute_critical_path`, `dp_compute_transitive_db`) use `HashMap<String, ...>`, cloning node IDs on every step. Must be converted to compact integer indices (`NodeIndex` or `SymbolId`) to eliminate thousands of string allocations.
5. **Write-Lock Contention on `SymbolTable`:**  
   `crates/tarkik-semantic/src/symbol_table.rs:74`: A single `RwLock<TableInner>` guards all symbol tables and secondary lookup maps. All Rayon worker threads contend for this single write lock during parsing. Must be partitioned or sharded by `FileId` or hashed symbol ID.

---

## 8. Observability, Telemetry & Security Boundaries

### Current Observability State:
- `crates/tarkik-core/src/telemetry.rs` provides lock-free `EngineMetrics` (atomic counters for `total_queries`, `cache_hits`, `cache_misses`, `total_errors`, `files_indexed`, `symbols_indexed`, `active_tasks`) and `HealthMonitor` (`is_alive`, `is_ready`, `uptime_seconds`).
- `ExplorerServer` provides basic `/health` and `/metrics` JSON responses.

### Critical Observability Gaps:
1. **Unstructured Output:** CLI and servers log plain-text format via `tracing_subscriber::fmt`. No production JSON log profile is available.
2. **Missing Log Rotation:** No file appender with size-based or time-based log rotation (`tracing-appender`).
3. **No Field-Level Credential Redaction in Tracing Layer:** Although `SecretRedactor` exists in `tarkik-core`, it is not wired into the `tracing` subscriber formatting layer or visitor, allowing unredacted arguments to leak to logs.
4. **No Prometheus Exposition Format:** Metrics are serialized as custom JSON rather than standard Prometheus text format (`# HELP`, `# TYPE` gauges, counters, histograms).
5. **No Distributed Trace Context Propagation:** HTTP requests and MCP JSON-RPC calls do not extract or propagate W3C `traceparent` headers.
6. **No Distinct Health Endpoints:** `/health` conflates liveness and readiness. Distinct `/health/live` and `/health/ready` endpoints are required for containerized environments.

---

## 9. Prioritized Modernization Roadmap (Milestones M2 – M7)

| Milestone | Target Domain | Core Focus Areas | Specific Architectural Fixes |
| :--- | :--- | :--- | :--- |
| **M2** | **Tokio Runtime & Concurrency** | Features 4 – 9 | Add `tokio` multi-thread runtime; modernize `ExplorerServer` to async Tokio loop with broadcast channels; modernize `tarkik-mcp` with async stdio and task offloading; replace 4 unbounded watcher channels with bounded channels; implement graceful shutdown via `CancellationToken` and `tokio::signal`. |
| **M3** | **Startup Staging & Memory Bounding** | Features 10 – 15 | Decompose startup into 3 stages (Stage 1 Essential < 50ms, Stage 2 Background, Stage 3 On-demand); implement bounded LRU cache with source eviction in `CachedFile`; eliminate double file open in `RepositoryScanner`; optimize DP traversals to use compact integer IDs; evaluate alternative allocators (`mimalloc`). |
| **M4** | **Core Engine Optimization** | Features 16 – 19 | Partition `SymbolTable` to eliminate multi-thread write lock contention; add query result caching in `tarkik-context` with content-hash invalidation; validate Salsa incremental cutoff; optimize SQLite WAL PRAGMAs and Zstd compression levels. |
| **M5** | **Resource Coordination & Observability** | Features 20 – 27 | Implement `ResourceCoordinator` with `WorkloadPriority`; add structured JSON logging and `tracing-appender` log rotation; hook `SecretRedactor` into tracing subscriber; implement W3C `traceparent` propagation; implement Prometheus `/metrics` exporter; add distinct `/health/live` and `/health/ready` endpoints. |
| **M6** | **Advanced Testing & Reliability** | Features 28 – 31 | Integrate `proptest` for graph invariants; implement boundary fuzz targets for Tree-sitter queries and MCP JSON-RPC; implement concurrency stress & soak tests (proving 0 RSS leaks); implement fault injection simulating disk full (`ENOSPC`) and worker panic recovery. |
| **M7** | **E2E Validation & Final Report** | Features 32 – 34 | Pass 100% of opaque-box E2E test suite (Tiers 1-4); complete Tier 5 adversarial hardening; produce final engineering report (`docs/final-engineering-report.md`) with comprehensive before-and-after benchmarks. |
