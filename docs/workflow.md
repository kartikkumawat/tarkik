# CodeGraph Engine – Complete System Workflow

Based on the architectural specifications ([`code_flow.md`](code_flow.md) and [`code_flow_tech.md`](code_flow_tech.md)), CodeGraph Engine operates as an end-to-end intelligence pipeline that starts when a developer opens a repository and culminates when an AI assistant receives accurate, relevant, revision-aware code context.

The system continuously coordinates three core workflow loops:

1. **Indexing Workflow:** Ingest, parse, analyze, and maintain the codebase graph.
2. **AI Query Workflow:** Progressively retrieve and rank context for developer questions via MCP.
3. **Change & Synchronization Workflow:** Manage real-time incremental edits, Git revisions, and historical graph deltas.

---

## 1. Overall System Workflow

The end-to-end lifecycle from raw repository files to AI assistant consumption:

```mermaid
flowchart TD
    A["Developer Opens Project"] --> B["Repository Discovery"]
    B --> C["Project Initialization"]
    C --> D["File Scanner & Filtering"]
    D --> E["Language Detection"]
    E --> F["Incremental Parser (Tree-sitter)"]
    F --> G["AST / CST Generation"]
    G --> H["Semantic Analysis"]
    H --> I["Symbol Resolution"]
    I --> J["Dependency & Call Graph"]
    J --> K["CFG & DFG Generation"]
    K --> L["API, Database & Config Analysis"]
    L --> M["Evidence & Confidence Validation"]
    M --> N["Graph & Context Storage"]
    N --> O["Revision Snapshot & Search Index"]
    O --> P["Context Engine Ready"]
    P --> Q["MCP Server"]
    Q --> R["AI Assistant / Developer IDE"]
```

---

## 2. Repository Initialization Workflow

Triggered when onboarding a new repository or registering an existing workspace.

```mermaid
flowchart TD
    A["Add Repository"] --> B["Validate Repository Path"]
    B --> C{"Valid Project?"}
    C -- "No" --> D["Return Validation Error"]
    C -- "Yes" --> E["Generate Project ID"]
    E --> F["Detect Git Repository"]
    F --> G["Read Git Branch & Commit"]
    G --> H["Scan Project Files (ignore crate)"]
    H --> I["Apply Ignore Rules (.gitignore, .ignore)"]
    I --> J["Detect Programming Languages"]
    J --> K["Generate File Metadata"]
    K --> L["Calculate Content Hashes (BLAKE3)"]
    L --> M["Compare Existing Records"]
    M --> N["Queue Changed Files"]
    N --> O["Start Analysis Pipeline"]
    O --> P["Create Initial Graph Revision"]
```

### Core Initialization Invariants
- **Stable Project Identity:** Assign a deterministic UUID or content-derived ID for the workspace.
- **Git Context Awareness:** Detect active `.git` metadata, branch name, and commit hash.
- **File Hygiene & DoS Defense:** Automatically exclude binary files, build artifacts (`target/`, `node_modules/`, `dist/`), and files exceeding `20MB`.
- **Language Identification:** Query file extensions and shebangs against the `LanguageRegistry` (Python, Rust, JavaScript, TypeScript, Go, Java).
- **Revision Baseline:** Calculate BLAKE3 hashes to build the root revision snapshot (`RevisionId`).

---

## 3. Code Analysis Workflow

The core intelligence pipeline that transforms syntax trees into semantic knowledge graphs.

```mermaid
flowchart TD
    A["Source File"] --> B["Tree-sitter Parser"]
    B --> C["AST / CST Generation"]
    C --> D["Extract Symbols (Functions, Classes, Variables)"]
    D --> E["Scope & Reference Analysis"]
    E --> F["Resolve Symbols"]
    F --> G["Build Call Graph"]
    G --> H["Build Dependency Graph"]
    H --> I["Build CFG (Control Flow Graph)"]
    I --> J["Build DFG (Data Flow Graph)"]
    J --> K["Framework Intelligence (API & DB Mapping)"]
    K --> L["Configuration Mapping"]
    L --> M["Attach Source Evidence & Byte Spans"]
    M --> N["Validate Relationships & Invariants"]
    N --> O{"Analysis Status"}
    O -- "Success" --> P["Mark COMPLETE"]
    O -- "Partial Ambiguity" --> Q["Mark PARTIAL"]
    O -- "Fatal Syntax/Memory Error" --> R["Record Failure"]
    P --> S["Publish Analysis Revision"]
    Q --> S
```

### Strict Confidence Rule
The analyzer **never** silently assumes an unresolved function call or dynamic invocation is confirmed. All graph relationships are tagged with confidence:
- `Confidence::Confirmed`: Direct static resolution or compiler-proven binding.
- `Confidence::Inferred`: Heuristic match, scope rule, or naming convention.
- `Confidence::Unresolved`: Dynamic dispatch, monkey patching, or external unknown target.

---

## 4. AI Question & Context Retrieval Workflow

Delivers task-relevant, token-budgeted code context to AI assistants.

**Example Prompt:** *"Explain how file restoration works and identify possible failure points."*

```mermaid
flowchart TD
    A["AI Sends Question Through MCP"] --> B["Query Classification"]
    B --> C["Identify Query Mode"]
    C --> D["Search Symbols & Files (Tantivy BM25)"]
    D --> E["Identify Entry Points"]
    E --> F["Retrieve Relevant Graph Nodes"]
    F --> G["Traverse Dependencies & Call Paths"]
    G --> H["Retrieve CFG / DFG Paths"]
    H --> I["Find Database & API Relationships"]
    I --> J["Retrieve Source Evidence (Line Ranges)"]
    J --> K["Rank Relevant Context"]
    K --> L["Apply Token Budget"]
    L --> M{"Enough Context?"}
    M -- "No" --> N["Mark Missing Context"]
    M -- "Yes" --> O["Generate Context Bundle"]
    N --> O
    O --> P["Return Context ID & Revision"]
    P --> Q["AI Generates Answer"]
    Q --> R{"Need More Detail?"}
    R -- "Yes" --> S["MCP expand_context"]
    S --> F
    R -- "No" --> T["Finish"]
```

### Retrieval Modes

| Mode | Main Purpose | Focus Areas |
| :--- | :--- | :--- |
| `QUICK_SEARCH` | Find code symbols | Exact names, signatures, file paths |
| `FUNCTION_UNDERSTANDING` | Explain functions | Parameters, docstrings, caller/callee signatures |
| `EXECUTION_FLOW` | Trace execution | Complete call graphs, CFG branches, exit points |
| `BUG_INVESTIGATION` | Investigate failures | Error handling blocks, exception paths, DFG variable states |
| `IMPACT_ANALYSIS` | Find affected components | Reverse caller reachability, downstream dependents, tests |
| `ARCHITECTURE_ANALYSIS` | Understand architecture | Level 1 & Level 2 modules, frameworks, entrypoints |
| `DATABASE_ANALYSIS` | Trace database usage | Tables, models, SQL queries, transactional blocks |
| `HISTORICAL_ANALYSIS` | Compare revisions | Graph deltas, changed symbols, Git commit diffs |

> [!IMPORTANT]
> **Progressive Retrieval Invariant:** Return Level 1–Level 3 context first. Expand into Level 4 (CFG/DFG) and Level 5 (Raw source code) only when the AI explicitly invokes `expand_context`.

---

## 5. Real-Time Code-Change Workflow

Synchronizes incremental edits from VS Code / IDE in under 50ms without rebuilding unaffected modules.

```mermaid
flowchart TD
    A["Developer Edits File"] --> B["Editor Change Event"]
    B --> C["Update Document Version"]
    C --> D["Update Incremental Syntax Tree (InputEdit)"]
    D --> E["Identify Changed Regions"]
    E --> F["Identify Affected Symbols"]
    F --> G["Invalidate Dependent Analysis (Salsa)"]
    G --> H["Recompute Symbol Metadata"]
    H --> I["Recompute Affected CFG / DFG"]
    I --> J["Update Call & Dependency Graph"]
    J --> K["Validate New Graph Invariants"]
    K --> L{"Valid Revision?"}
    L -- "Yes" --> M["Publish New Graph Revision"]
    M --> N["Update Search Index (Tantivy)"]
    N --> O["Notify Context Engine Ready"]
    L -- "No" --> P["Keep Previous Valid Revision"]
    P --> Q["Mark Analysis Pending or Failed"]
```

### Analysis Lifecycle States
1. `PENDING`: Change event queued, awaiting worker thread.
2. `SYNTAX_UPDATED`: Tree-sitter incremental parse completed.
3. `SEMANTIC_ANALYSIS_PENDING`: Salsa queries invalidated, recomputation underway.
4. `PARTIAL`: Completed with some unresolved references.
5. `COMPLETE`: All symbols and edges cleanly validated.
6. `FAILED`: Fatal syntax or parser error; prior valid revision retained.

*Rule:* Never expose partially updated or invalid graph data as a complete revision.

---

## 6. Historical Revision Workflow

Preserves the relationship between source code evolution and generated intelligence.

```mermaid
flowchart TD
    A["Git Commit or Graph Change"] --> B["Identify Revision (Git SHA / BLAKE3)"]
    B --> C["Compare Previous Graph"]
    C --> D["Detect Added Symbols"]
    C --> E["Detect Removed Symbols"]
    C --> F["Detect Modified Symbols"]
    C --> G["Detect Relationship Changes"]
    D & E & F & G --> H["Generate Graph Delta"]
    H --> I["Store Delta (Zstd Compressed)"]
    I --> J{"Checkpoint Required? (e.g. Every N Deltas)"}
    J -- "Yes" --> K["Create Full Graph Snapshot"]
    J -- "No" --> L["Continue Delta History"]
    K --> M["Update Revision Mapping"]
    L --> M
    M --> N["Update Historical Index"]
```

### Delta Storage Strategy
- **Revision 100:** Initial full graph checkpoint.
- **Revision 101:** Function modified (delta stored).
- **Revision 102:** Dependency added (delta stored).
- **Revision 103:** CFG branch updated (delta stored).
- **Revision 104:** New full graph checkpoint.

*Advantage:* Eliminates database bloat by storing lightweight graph deltas between checkpoints.

---

## 7. Model Context Protocol (MCP) Integration Workflow

Exposes CodeGraph Engine intelligence to external AI agents via standard MCP protocols.

```mermaid
flowchart TD
    A["AI Client"] --> B["Establish MCP Connection (stdio / HTTP)"]
    B --> C["Discover Available Tools"]
    C --> D["Receive Tool Request (JSON-RPC)"]
    D --> E["Validate Arguments & Schema"]
    E --> F["Check Project Security Permissions"]
    F --> G{"Authorized?"}
    G -- "No" --> H["Return Authorization Error"]
    G -- "Yes" --> I["Route to Context API"]
    I --> J["Query Graph & SQLite Database"]
    J --> K["Build Structured JSON Response"]
    K --> L["Attach Revision Hash & Evidence Spans"]
    L --> M["Return MCP Result"]
    M --> N["AI Uses Structured Context"]
```

### Initial Core MCP Tools

| Tool | Function | Context Tier |
| :--- | :--- | :--- |
| `get_project_overview` | Project architecture, frameworks, entry points | Level 1 |
| `search_symbols` | Search code symbols by name or docstring | Level 2 / 3 |
| `get_function_context` | Function signatures, parameters, return types | Level 3 |
| `get_call_graph` | Direct and transitive callers/callees | Level 4 |
| `get_control_flow` | Function CFG branches, loops, exceptions | Level 4 |
| `get_data_flow` | Variable definitions, mutations, def-use chains | Level 4 |
| `get_source_code` | Exact line-bounded source evidence | Level 5 |
| `build_context` | Complete task-specific multi-tier context | Level 1–5 |
| `expand_context` | Deepen details for a specific node in bundle | Level 4–5 |
| `get_function_history` | Historical changes and evolution across revisions | History |
| `get_impact_analysis` | Affected functions, modules, and tests | Impact |
| `get_analysis_status` | Current freshness and indexing state | Status |

---

## 8. Storage & Data Lifecycle Workflow

Controls storage footprint across in-memory graphs, SQLite tables, and Tantivy indexes.

```mermaid
flowchart TD
    A["Analysis Results"] --> B["Normalize Typed Records"]
    B --> C["Generate Compact SymbolId / FileId"]
    C --> D["Store Current Graph in SQLite (WAL Mode)"]
    C --> E["Store Historical Deltas (Zstd)"]
    C --> F["Store Source by SHA-256 / BLAKE3"]
    C --> G["Update Tantivy Search Index"]
    D & E & F & G --> H["Storage Manager Daemon"]
    H --> I["Measure Disk Usage"]
    I --> J{"Quota Exceeded?"}
    J -- "No" --> K["Normal Operation"]
    J -- "Yes" --> L["Evict Rebuildable Caches (ASTs, Temp Buffers)"]
    L --> M["Compact Historical Deltas"]
    M --> N["Remove Unreferenced Content Blobs"]
    N --> O["Report Storage Accounting"]
```

### Storage Priorities
1. **Current Graph Availability:** Current graph state must always remain directly accessible.
2. **Snapshot + Delta Architecture:** Retain historical states via periodic snapshots and compressed deltas.
3. **Content Deduplication:** Unchanged source files are deduplicated by BLAKE3 hash.
4. **Rebuildable Cache Eviction:** AST caches and intermediate query tables can be evicted on disk pressure.
5. **Preservation Guarantee:** Original source code and Git history are never altered or deleted by the engine.

---

## 9. Complete System Lifecycle

Unified operational map illustrating the interaction between all subsystems:

```mermaid
flowchart TD
    subgraph "External World"
        Dev["Developer / Repository"]
        IDE["Editor Change Events"]
        AI["AI Assistant / MCP Client"]
    end

    subgraph "Ingestion & Discovery"
        RepoMgr["Repository Manager"]
        Scanner["File Scanner & Filter"]
    end

    subgraph "Parsing & Semantics"
        Parser["Parser Engine (Tree-sitter)"]
        Semantic["Semantic Analyzer"]
        Incr["Incremental Runtime (Salsa)"]
    end

    subgraph "Graph Intelligence"
        GraphAnalysis["Graph Analysis Engine"]
        CFG_DFG["CFG / DFG / Dependencies"]
        Validator["Evidence Validator"]
    end

    subgraph "Storage & History"
        Store["Persistence Layer (SQLite WAL + Zstd)"]
        History["Revision Manager"]
    end

    subgraph "Context & External Interface"
        Context["Context Intelligence Engine"]
        MCP["MCP Server"]
    end

    Dev --> RepoMgr
    RepoMgr --> Scanner
    Scanner --> Parser
    IDE --> Incr
    Incr --> Parser
    Parser --> Semantic
    Semantic --> GraphAnalysis
    GraphAnalysis --> CFG_DFG
    CFG_DFG --> Validator
    Validator --> Store
    Store --> History
    Store --> Context
    History --> Context
    AI <--> MCP
    MCP <--> Context
    Context -- "Answer Context" --> Dev
```

---

## 10. Recommended Development Order & Milestones

To manage complexity and validate performance early, implementation proceeds across 10 sequential phases:

| Priority | Module | Deliverables & Expected Result |
| :---: | :--- | :--- |
| **1** | **Core + Context Schema** | Standardized data model (`SymbolId`, `Span`, `Confidence`, `ContextLevel`). |
| **2** | **Filesystem & Parser** | Fast discovery (`ignore`), BLAKE3 hashing, Tree-sitter AST & symbol extraction. |
| **3** | **Semantic Analyzer** | Scope analysis, reference resolution, and type inference. |
| **4** | **Dependency Engine** | Caller/callee graphs and cross-module dependencies. |
| **5** | **CFG / DFG Engine** | Execution paths, branches, exceptions, and data mutations. |
| **6** | **Storage & History** | SQLite WAL persistence, Zstd delta compression, revision tagging. |
| **7** | **Incremental Runtime** | Salsa dependency tracking and sub-50ms reactive updates. |
| **8** | **Context Engine** | Progressive 5-tier context assembly and token budget enforcement. |
| **9** | **MCP + Python SDK** | Model Context Protocol tools and free-threaded (PEP 703) Python bindings. |
| **10** | **Impact Analysis + UI** | Change blast radius calculation and IDE integration lenses. |

---

### Recommended First Milestone: Working Prototype

Focus on building a reliable end-to-end prototype before implementing complex CFG/DFG algorithms:

1. **Open a Repository:** Scan and filter source files.
2. **Parse & Extract:** Extract functions, classes, and signatures using Tree-sitter.
3. **Resolve Calls:** Build basic caller/callee relationships.
4. **Persist in SQLite:** Store nodes and edges with revision hashes.
5. **Search & Retrieve:** Given a symbol query, return its definition, callers, callees, and line-bounded source evidence.

> [!TIP]
> **Architectural Decoupling:** Keep the core Rust engine decoupled from MCP, IDE extensions, and UI layers. All external interfaces should communicate strictly through stable Rust API boundaries and typed data contracts.
