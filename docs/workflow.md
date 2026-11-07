# CodeGraph Engine: Comprehensive Systems & Operational Workflows

**Document ID:** CG-WORKFLOW-001  
**Version:** 1.0  
**Status:** Approved Specification  
**Scope:** Core Engine, Incremental Synchronization, AI Retrieval, Storage, and Engineering Lifecycles  

---

## 1. Executive Summary & Workflow Taxonomy

CodeGraph Engine operates as a continuous software intelligence layer between source code repositories and consuming AI agents or developers. To maintain high throughput without saturating CPU or memory, the system divides all operations into five primary execution workflows:

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                       CODEGRAPH ENGINE WORKFLOW TAXONOMY                    │
├─────────────────────────────────────────────────────────────────────────────┤
│ 1. Cold Ingestion & Indexing    │ Full repository scan, AST parse, graph    │
│                                 │ generation, and Tantivy search indexing.  │
├─────────────────────────────────┼───────────────────────────────────────────┤
│ 2. Incremental Synchronization  │ Sub-50ms reactive updates on file edits   │
│                                 │ via Tree-sitter InputEdit & Salsa.        │
├─────────────────────────────────┼───────────────────────────────────────────┤
│ 3. Progressive Context Retrieval│ 5-tier hierarchical context assembly for  │
│                                 │ Model Context Protocol (MCP) clients.     │
├─────────────────────────────────┼───────────────────────────────────────────┤
│ 4. Change Impact Analysis       │ Graph reachability walking to determine   │
│                                 │ affected functions, modules, and tests.   │
├─────────────────────────────────┼───────────────────────────────────────────┤
│ 5. Contributor & Quality Loop   │ High-speed validation, test gates,        │
│                                 │ and memory safety verification.           │
└─────────────────────────────────┴───────────────────────────────────────────┘
```

---

## 2. Workflow 1: Cold Repository Ingestion & Full Indexing

The cold ingestion workflow is triggered on the initial onboarding of a repository or when a complete rebuild of derived state is requested.

```mermaid
flowchart TD
    A["Repository Root Path"] --> B["Phase 1: File Discovery (ignore crate)"]
    B --> C{"Exclusion Rules & Size Cap (<20MB)?"}
    C -- "Violates" --> D["Skip / Log Warning"]
    C -- "Passes" --> E["Phase 2: Parallel BLAKE3 Content Hashing"]
    E --> F["Phase 3: Language Registry Grammar Dispatch"]
    F --> G["Phase 4: Tree-sitter Syntax Parsing (CST/AST)"]
    G --> H["Phase 5: Scope & Symbol Extraction"]
    H --> I["Phase 6: Reference & Dependency Resolution"]
    I --> J["Phase 7: CFG & DFG Graph Construction"]
    J --> K["Phase 8: Tantivy Full-Text Index Writer"]
    J --> L["Phase 9: SQLite WAL Persistence & Zstd Snapshot"]
    K --> M["Publish Completed Graph Revision"]
    L --> M
```

### Detailed Execution Steps

#### Step 1: Traversal & Boundary Validation (`codegraph-filesystem`)
- **Action:** `ignore::WalkBuilder` scans the repository root in parallel.
- **Safety Invariant:** Paths are checked against traversal escapes (`..`). Symlinks outside the repository root are ignored.
- **Size Gating:** Files exceeding `20MB` are flagged as oversized to prevent denial-of-service memory exhaustion.
- **Ignore Rules:** Honors `.gitignore`, `.ignore`, and built-in defaults (`.git/`, `target/`, `node_modules/`, `.venv/`).

#### Step 2: Content Addressing & Hashing
- **Action:** Rayon thread pool hashes files using BLAKE3 (`ContentHasher::hash_file`).
- **Deduplication:** The resulting 256-bit hash generates a `RevisionId`. If an existing identical hash exists in the content-addressed cache, re-parsing is bypassed.

#### Step 3: Syntax Parsing (`codegraph-parser`)
- **Action:** Dispatches file buffers to the corresponding language parser (`tree_sitter::Parser`).
- **Thread Isolation:** Each Rayon worker maintains its own thread-local `Parser` instance (Tree-sitter parsers are not thread-safe).
- **Safety Guard:** Traversals use an explicit heap-allocated node stack or recursion depth counters bounded at `depth <= 256` to prevent stack overflow.

#### Step 4: Semantic Extraction & Graph Synthesis (`codegraph-semantic`, `codegraph-graph`)
- **Action:** Walks the AST to extract:
  - Symbol definitions (`SymbolKind`: Function, Struct, Trait, Class, Enum).
  - Scope boundaries and variable declarations.
  - Call expressions, imports, and inheritance chains.
- **Adjacency Construction:** Assigns integer `SymbolId(u64)` and records directed edges (`RelationshipKind`: `CALLS`, `IMPORTS`, `INHERITS`, `READS_FROM`, `WRITES_TO`).
- **Confidence Assignment:** Directly resolved static references receive `Confidence::Confirmed`; dynamic or heuristic matches receive `Confidence::Inferred`.

#### Step 5: Tantivy Indexing & SQLite Storage (`codegraph-search`, `codegraph-storage`)
- **Action:** Documents containing `symbol_name`, `qualified_name`, `file_path`, and `docstring` are submitted to a dedicated `IndexWriter` thread.
- **Persistence:** Metadata, graph entities, and revision tags are committed to SQLite in batch transactions with `PRAGMA journal_mode = WAL`.

---

## 3. Workflow 2: Incremental Synchronization & Live Editing

Incremental synchronization handles real-time editor changes or filesystem modification events with sub-50ms latency.

```mermaid
sequenceDiagram
    autonumber
    participant Editor as IDE / File Watcher
    participant Ingest as Change Event Processor
    participant Parser as Tree-sitter Parser
    participant Salsa as Salsa Database
    participant Graph as Graph Engine
    participant Store as SQLite / Tantivy

    Editor->>Ingest: Send File Edit (Path, Byte Range, New Content)
    Ingest->>Ingest: Debounce (15ms window) & Compute BLAKE3
    Ingest->>Parser: Apply InputEdit(start_byte, old_end, new_end)
    Parser->>Parser: Incremental Parse (reuses unchanged AST nodes)
    Parser->>Salsa: Update Salsa Input (FileId, AST revision)
    Salsa->>Salsa: Invalidate affected symbol queries only
    Salsa->>Graph: Recompute affected CFG/DFG & Call Edges
    Graph->>Store: Generate Graph Delta & Commit Transaction
    Store-->>Editor: Acknowledge Sync (New RevisionId)
```

### Invariants for Incremental Correctness

1. **Tree-sitter `InputEdit`:** Rather than re-parsing entire files on keystrokes, the editor or watcher provides byte ranges. Tree-sitter edits the existing `Tree` in $O(\log N)$ time.
2. **Salsa Query Purity:** Queries in `codegraph-incremental` depend strictly on inputs. If a function's body changes without altering its signature, downstream dependents are not recomputed.
3. **Graph Deltas:** Only altered nodes and edges are updated. In-memory `StableGraph` preserves node indices upon removals.

---

## 4. Workflow 3: Progressive AI Context Retrieval (MCP)

When an AI assistant or MCP client requests context for a query (e.g., *"How does the authentication middleware validate tokens?"*), CodeGraph generates a token-bounded, progressive bundle.

```mermaid
flowchart TD
    Q["Natural Language Query / Symbol Request via MCP"] --> C["Step 1: Query Intent Classifier"]
    C --> S["Step 2: Tantivy BM25 & Symbol Table Lookup"]
    S --> EP["Step 3: Graph Entry Points Identified"]
    EP --> T["Step 4: Hierarchical Context Assembly"]
    
    subgraph "5-Tier Progressive Budgeting"
        T --> L1["Level 1: Project Overview (Frameworks, Architecture)"]
        L1 --> L2["Level 2: Module & File Hierarchy"]
        L2 --> L3["Level 3: Symbol Signatures & Docstrings"]
        L3 --> L4["Level 4: Relationships (CFG, DFG, Call Paths)"]
        L4 --> L5["Level 5: Exact Source Evidence (Line-Bounded Code)"]
    end
    
    L5 --> B["Step 5: Token Budget Enforcement (< Max Tokens)"]
    B --> R["Step 6: Return Structured MCP Context Response"]
```

### The 5 Progressive Retrieval Tiers

| Tier | Context Level | Information Provided | Token Weight |
| :--- | :--- | :--- | :--- |
| **Level 1** | Project Context | Languages, frameworks, key architectural layers, database models, entry routes. | ~5% of budget |
| **Level 2** | Module Context | File hierarchy, module responsibilities, exported interfaces. | ~10% of budget |
| **Level 3** | Symbol Context | Function/method signatures, parameter names, return types, doc comments. | ~25% of budget |
| **Level 4** | Relationship Context | Directed call chains (`A -> B -> C`), control-flow branches, data mutations. | ~35% of budget |
| **Level 5** | Source Evidence | Line-bounded source snippets for critical path symbols with revision hashes. | ~25% of budget |

> [!NOTE]
> AI clients can query Level 1 through Level 3 first to understand high-level architecture before requesting expensive Level 4 and Level 5 evidence, reducing LLM context window consumption by up to 80%.

---

## 5. Workflow 4: Change Impact Analysis

When a developer or PR modifies code, this workflow computes the exact blast radius.

```mermaid
flowchart LR
    A["Modified Symbol / File"] --> B["Upstream Caller Walk (Reverse Reachability)"]
    A --> C["Downstream Dependency Walk (Forward Reachability)"]
    B --> D["Affected Service APIs & Entrypoints"]
    C --> E["Affected Database Models & Side Effects"]
    B & C --> F["Impacted Unit & Integration Tests"]
    D & E & F --> G["Ranked Impact Report Bundle"]
```

1. **Seed Identification:** Identify changed `SymbolId`s via Git diff or editor range.
2. **Reverse Call Walk:** Traverse `CALLS` and `IMPORTS` edges backward to discover all direct and transitive callers.
3. **Data-Flow Walk:** Traverse `WRITES_TO` and `READS_FROM` edges to identify mutated shared state.
4. **Test Linkage:** Traverse `TESTED_BY` relationships to identify exactly which test cases must be re-run.

---

## 6. Workflow 5: Python SDK & Free-Threaded (PEP 703) Execution

In Python 3.13+, the Global Interpreter Lock (GIL) can be disabled (`python3.13t`). The Python SDK workflow ensures true multi-core parallel execution without data races:

```mermaid
sequenceDiagram
    autonumber
    participant PyThread1 as Python Thread 1 (Core A)
    participant PyThread2 as Python Thread 2 (Core B)
    participant RustPy as codegraph-python (PyO3 0.22+)
    participant Core as Engine Core (parking_lot::RwLock)

    Note over PyThread1,PyThread2: No GIL Active (Free-Threaded CPython)
    PyThread1->>RustPy: engine.query_symbol("TokenValidator")
    PyThread2->>RustPy: engine.query_relationships("validate")
    RustPy->>Core: Acquire Read Lock (Read-Shared)
    RustPy->>Core: Acquire Read Lock (Read-Shared)
    Core-->>RustPy: Symbol Match Data
    Core-->>RustPy: Relationship Path Data
    RustPy-->>PyThread1: Return Py<ContextBundle>
    RustPy-->>PyThread2: Return Py<GraphView>
```

- **Thread-Safety Invariant:** All exported `#[pyclass]` types implement `Send + Sync`.
- **Zero-Copy Serialization:** Bulk results are transmitted via Python `memoryview` / Arrow buffers rather than allocating individual Python objects per node.
- **Asyncio Interop:** Asynchronous Python calls bridge to Tokio via `pyo3-async-runtimes::tokio::future_into_py`.

---

## 7. Workflow 6: Contributor & Quality Engineering Loop

Engineering standards for contributors and automated agents working on `codegraph-engine`:

```mermaid
flowchart TD
    Edit["1. Edit Code in crates/* or apps/*"] --> Check["2. Fast Compile Check (cargo check --workspace --all-targets)"]
    Check -- "Compile Error" --> Edit
    Check -- "Clean" --> Test["3. Narrow Test Execution (cargo test -p <crate> <name>)"]
    Test -- "Failure" --> Edit
    Test -- "Pass" --> Safety["4. Security & Unsafe Audit (Verify // SAFETY: rationale)"]
    Safety --> FullTest["5. Full Workspace Suite (cargo test --workspace)"]
    FullTest --> Commit["6. Atomic Git Commit (Clean working tree)"]
```

### High-Speed Development Directives
- **Check Before Build:** Always use `cargo check` for rapid feedback; avoid invoking full `cargo build` until linking an executable.
- **Batch Cargo Calls:** Because Cargo locks the `target/` directory, batch commands (`cargo check && cargo test`).
- **Narrow API Inspections:** Avoid scanning the entire `.cargo/registry`. Check `Cargo.toml` feature flags first, or inspect single crates using `cargo doc -p <crate> --no-deps`.
- **Zero Warnings:** All commits must pass `#![deny(clippy::all, clippy::pedantic)]` and have complete rustdoc comments.
