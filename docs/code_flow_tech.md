The following is a technical design document focused on selecting, integrating and using optimized open-source libraries in the Rust-based CodeGraph Engine. It distinguishes libraries to integrate directly from mature projects whose architecture should be studied and adapted.

# CodeGraph Engine

## Technical Design Document: High-Performance Libraries, Repository Integration and Implementation Architecture

**Document ID:** CG-TECH-002\
**Version:** 1.0\
**Status:** Proposed\
**Core Language:** Rust\
**Target Platforms:** Windows and Linux\
**Integration:** Python SDK, MCP Server, IDE Extensions\
**Primary Objective:** High-performance software analysis with efficient CPU, memory and storage utilization.

---

# 1. Purpose

This document defines the technical libraries, open-source repositories, integration strategy and implementation architecture for CodeGraph Engine.

CodeGraph is intended to analyze large software repositories and produce structured information about:

- Source files and modules.
- Functions, classes and symbols.
- Function calls and dependencies.
- Control-flow graphs (CFG).
- Data-flow graphs (DFG).
- Database operations.
- API endpoints.
- Configuration usage.
- Historical changes.
- Execution relationships.
- AI-relevant code context.

The system must operate efficiently on large repositories without loading the complete source code into RAM or repeatedly analyzing unchanged files.

Rather than implementing all low-level functionality from scratch, CodeGraph will integrate established native libraries and implement its own software intelligence layer.

# 2. Technical Objectives

| Objective              | Technical requirement                        |
| ---------------------- | -------------------------------------------- |
| Fast file discovery    | Parallel traversal and efficient filtering   |
| Fast source search     | Optimized text and regular-expression search |
| Incremental parsing    | Reuse previously generated syntax trees      |
| Semantic analysis      | Resolve symbols, references and dependencies |
| Graph processing       | Efficient graph construction and traversal   |
| Parallel execution     | Controlled CPU utilization                   |
| Memory efficiency      | Minimize allocations and unnecessary copies  |
| Change detection       | Fast content hashing                         |
| Search indexing        | Persistent full-text and symbol indexing     |
| Historical storage     | Snapshots, deltas and deduplication          |
| Python integration     | Native Rust bindings                         |
| AI integration         | Structured MCP interfaces                    |
| Cross-platform support | Windows and Linux compatibility              |

# 3. Overall Technical Architecture

```
                 SOURCE REPOSITORY
             GitHub / GitLab / Local Git
                         |
                         v
                EDITOR INTEGRATION
                  VS Code / LSP
                         |
                         v
                CHANGE EVENT SYSTEM
                         |
                         v
                 FILE DISCOVERY
                    ignore
                         |
                         v
                 CONTENT HASHING
                     BLAKE3
                         |
                         v
                 SYNTAX PARSING
                   Tree-sitter
                         |
                         v
              INCREMENTAL COMPUTATION
                     Salsa
                         |
                         v
                SEMANTIC ANALYSIS
             Symbols / Scopes / Calls
                         |
                         v
                GRAPH CONSTRUCTION
                  petgraph / Custom
                         |
             +-----------+-----------+
             |           |           |
             v           v           v
            CFG         DFG      Dependencies
             |           |           |
             +-----------+-----------+
                         |
                         v
                  SEARCH INDEX
                     Tantivy
                         |
                         v
                 CONTEXT ENGINE
             Ranking / Retrieval / Budget
                         |
                         v
                 PERSISTENCE LAYER
             SQLite / Zstandard / Git
                         |
                         v
                    MCP SERVER
                         |
                +--------+--------+
                |                 |
                v                 v
             AI Clients       Python SDK
```

# 4. Open-Source Repository Inventory

Libraries are divided into two categories:

- **Integration candidates:** Libraries that can be consumed directly as dependencies.
- **Reference implementations:** Projects that should be studied for architecture and algorithms, without necessarily embedding their complete source code.

## 4.1 File Discovery and Search

### 4.1.1 ripgrep

**Repository:** [https://github.com/BurntSushi/ripgrep](https://github.com/BurntSushi/ripgrep)

**Purpose:** High-performance recursive file and text searching.

**Relevant functionality:**

- Parallel directory traversal.
- Efficient regular-expression searching.
- Binary-file detection.
- Ignore-file handling.
- Buffered file processing.
- Memory-mapped search where appropriate.

**Relevant Rust crates:**

- `grep-searcher`
- `grep-regex`
- `grep-matcher`
- `bstr`
- `ignore`

**CodeGraph integration:**

Use these libraries for searching source files and finding exact source occurrences.

Examples:

- Find a function name in source files.
- Locate references to a configuration variable.
- Find SQL query occurrences.
- Search API route declarations.
- Find exception handling patterns.

**Important:** Use the underlying crates inside CodeGraph rather than starting a separate ripgrep process for every search request.

### 4.1.2 ignore

**Repository:** [https://github.com/BurntSushi/ripgrep/tree/master/crates/ignore](https://github.com/BurntSushi/ripgrep/tree/master/crates/ignore)

**Purpose:** Fast directory traversal with filtering support.

**Responsibilities:**

- Recursive file discovery.
- `.gitignore` support.
- Hidden-file filtering.
- Directory exclusions.
- Parallel walking.

**CodeGraph integration:**

Use it as the initial repository scanner.

Example exclusions:

```
.git/
node_modules/
.venv/
__pycache__/
dist/
build/
target/
.env
*.pyc
```

The exclusion rules should be configurable.

Do not automatically exclude every generated directory or dependency directory. Some projects require generated source or vendored dependencies to be analyzed.

---

## 4.2 Syntax Parsing

### 4.2.1 Tree-sitter

**Repository:** [https://github.com/tree-sitter/tree-sitter](https://github.com/tree-sitter/tree-sitter)

**Purpose:** Incremental syntax parsing for multiple programming languages.

**Relevant functionality:**

- Concrete syntax trees.
- Incremental parsing.
- Changed-range detection.
- Error-tolerant parsing.
- Language-specific grammars.

**Integration crate:**

`tree-sitter`

**Additional grammar repositories:**

- Python: [https://github.com/tree-sitter/tree-sitter-python](https://github.com/tree-sitter/tree-sitter-python)
- JavaScript: [https://github.com/tree-sitter/tree-sitter-javascript](https://github.com/tree-sitter/tree-sitter-javascript)
- TypeScript: [https://github.com/tree-sitter/tree-sitter-typescript](https://github.com/tree-sitter/tree-sitter-typescript)
- Rust: [https://github.com/tree-sitter/tree-sitter-rust](https://github.com/tree-sitter/tree-sitter-rust)

**CodeGraph integration:**

Use Tree-sitter as the primary source-code parsing engine.

Extract:

- Function definitions.
- Class definitions.
- Parameters.
- Return statements.
- Conditions.
- Loops.
- Imports.
- Assignments.
- Function calls.
- Exception blocks.

**Important limitation:**

Tree-sitter does not provide a complete compiler-style semantic model.

It does not automatically resolve every function reference, determine all runtime targets or construct a complete call graph.

These responsibilities belong to CodeGraph's semantic analyzer.

### 4.2.2 Language Grammar Management

Create a language registry:

```
LanguageRegistry
    |
    +-- Python
    |
    +-- JavaScript
    |
    +-- TypeScript
    |
    +-- Rust
    |
    +-- Go
    |
    +-- Java
```

Each language adapter should provide:

- Grammar configuration.
- Symbol extraction.
- Scope rules.
- Import handling.
- Function and class recognition.
- Control-flow extraction.
- Language-specific semantic rules.

This allows new language support without changing the complete analysis engine.

---

## 4.3 Incremental Computation

### 4.3.1 Salsa

**Repository:** [https://github.com/salsa-rs/salsa](https://github.com/salsa-rs/salsa)

**Purpose:** Incremental, dependency-aware computation.

**Core capability:**

Salsa tracks dependencies between computations and reuses cached results when their inputs remain unchanged.

Example computation dependency:

```
source_file
     |
     v
syntax_tree
     |
     v
symbols
     |
     v
references
     |
     v
call_graph
     |
     v
control_flow
     |
     v
context_summary
```

If the source file changes, dependent computations can be invalidated and recalculated.

**CodeGraph integration:**

Use Salsa for:

- Syntax analysis queries.
- Symbol extraction.
- Reference resolution.
- Dependency calculations.
- Derived analysis summaries.
- Incremental semantic computation.

**Important distinction:**

Salsa is not a historical database.

Its incremental computation capabilities do not replace:

- Graph revision storage.
- Git history.
- Historical snapshots.
- Graph deltas.
- Durable source storage.

CodeGraph must maintain these independently.

---

## 4.4 Search Indexing

### 4.4.1 Tantivy

**Repository:** [https://github.com/quickwit-oss/tantivy](https://github.com/quickwit-oss/tantivy)

**Purpose:** Persistent full-text search engine implemented in Rust.

**Relevant capabilities:**

- Full-text indexing.
- BM25 relevance scoring.
- Multi-threaded indexing.
- Incremental document updates.
- Persistent indexes.
- Compressed document storage.

**CodeGraph integration:**

Create indexes for:

| Field            | Purpose                       |
| ---------------- | ----------------------------- |
| `symbol_name`    | Exact symbol search           |
| `qualified_name` | Fully qualified symbol lookup |
| `description`    | Function-purpose search       |
| `file_path`      | File discovery                |
| `docstring`      | Documentation search          |
| `code_tokens`    | Source search                 |
| `imports`        | Dependency discovery          |
| `annotations`    | Type information              |

Example:

```
Query:
"Find the function responsible for decrypting backup chunks"

Search results:
    decrypt_chunk
    decrypt_backup_data
    restore_file

Next operation:
    Resolve graph relationships
    Verify implementation
    Build context
```

Tantivy should be used for persistent search, while ripgrep should handle direct source scanning.

They should not be treated as interchangeable.

---

## 4.5 Parallel Processing

### 4.5.1 Rayon

**Repository:** [https://github.com/rayon-rs/rayon](https://github.com/rayon-rs/rayon)

**Purpose:** Data-parallel processing using work-stealing scheduling.

**CodeGraph integration:**

Suitable operations:

- Initial file indexing.
- Independent file parsing.
- Hash calculations.
- Symbol extraction.
- Independent graph calculations.
- Search document preparation.

Example:

```
use rayon::prelude::*;

let results: Vec<_> = files
    .par_iter()
    .map(|file| analyze_file(file))
    .collect();
```

Do not create one thread per file.

Use a controlled Rayon thread pool based on available CPU and memory.

### 4.5.2 Crossbeam

**Repository:** [https://github.com/crossbeam-rs/crossbeam](https://github.com/crossbeam-rs/crossbeam)

**Purpose:** Concurrency primitives and communication channels.

**CodeGraph integration:**

Use bounded channels for communication between:

- File discovery workers.
- Hash workers.
- Parser workers.
- Semantic analysis workers.
- Database writers.

Bounded queues prevent uncontrolled memory growth when one processing stage becomes slower than another.

---

## 4.6 Hashing and Content Deduplication

### 4.6.1 BLAKE3

**Repository:** [https://github.com/BLAKE3-team/BLAKE3](https://github.com/BLAKE3-team/BLAKE3)

**Purpose:** High-performance cryptographic hashing.

**CodeGraph integration:**

Use BLAKE3 for:

- File-change detection.
- Source content identification.
- Content-addressed storage.
- Historical deduplication.
- Cache validation.

Example:

```
let hash = blake3::hash(source_bytes);

let content_hash = hash.to_hex().to_string();
```

Recommended processing:

```
File detected
     |
     v
Calculate hash
     |
     v
Compare previous hash
     |
     +---- Same ----> Reuse previous analysis
     |
     +---- Changed -> Incremental analysis
```

Avoid hashing unchanged files unnecessarily.

Use parallel hashing only when storage throughput and memory availability justify it.

---

## 4.7 Graph Processing

### 4.7.1 petgraph

**Repository:** [https://github.com/petgraph/petgraph](https://github.com/petgraph/petgraph)

**Purpose:** Graph data structures and algorithms.

**CodeGraph integration:**

Use it initially for:

- Directed graph construction.
- Dependency traversal.
- Call graph traversal.
- Reachability analysis.
- Cycle detection.
- Graph algorithms.

However, CodeGraph will require a specialized graph model.

Recommended entity types:

```
Project
Module
File
Class
Function
Variable
Parameter
API
DatabaseTable
Configuration
ExternalService
Test
```

Recommended relationships:

```
CALLS
IMPORTS
INHERITS
IMPLEMENTS
READS_FROM
WRITES_TO
DEPENDS_ON
USES_CONFIGURATION
TESTED_BY
ROUTES_TO
```

### 4.7.2 Custom Compact Graph Representation

**Implementation:** CodeGraph-owned Rust module.

For very large graphs, evaluate a compact adjacency representation.

Avoid repeatedly storing strings in graph edges.

Preferred representation:

```
type SymbolId = u64;

#[repr(u8)]
enum Relationship {
    Calls,
    Imports,
    ReadsFrom,
    WritesTo,
    DependsOn,
}

struct Edge {
    source: SymbolId,
    target: SymbolId,
    relationship: Relationship,
}
```

Store symbol names in a separate symbol table.

This reduces allocation overhead and improves memory locality.

Do not replace petgraph immediately. Benchmark both approaches against realistic repositories before deciding.

---

## 4.8 Memory Optimization

### 4.8.1 SmallVec

**Repository:** [https://github.com/servo/rust-smallvec](https://github.com/servo/rust-smallvec)

**Purpose:** Store small collections inline rather than always allocating heap memory.

**CodeGraph use cases:**

- Small dependency lists.
- Function parameter collections.
- Short adjacency lists.
- Small sets of analysis attributes.

### 4.8.2 Hashbrown

**Repository:** [https://github.com/rust-lang/hashbrown](https://github.com/rust-lang/hashbrown)

**Purpose:** High-performance hash-map implementation.

**CodeGraph use cases:**

- Symbol lookup.
- ID-to-entity mappings.
- Cache lookups.
- File identity maps.
- Graph indexes.

Use it where benchmarks demonstrate a benefit over the standard collections.

### 4.8.3 memmap2

**Repository:** [https://github.com/RazrFalcon/memmap2-rs](https://github.com/RazrFalcon/memmap2-rs)

**Purpose:** Memory-mapped file access.

**CodeGraph use cases:**

- Suitable large-file reading.
- Large source-file scanning.
- Memory-mapped data access.

Memory mapping is not free memory. Accessed pages still consume page-cache resources and can create memory pressure.

Use normal buffered reading for small files and benchmark memory mapping against streaming for larger files.

---

## 4.9 Storage and Compression

### 4.9.1 SQLite and rusqlite

**Repository:** [https://github.com/rusqlite/rusqlite](https://github.com/rusqlite/rusqlite)

**Purpose:** SQLite integration for Rust.

**CodeGraph use cases:**

- Project metadata.
- Symbols.
- Relationships.
- Revision metadata.
- Graph deltas.
- Snapshot references.
- Storage accounting.

Use:

- Short transactions.
- Batch writes.
- Controlled writer concurrency.
- Indexed queries.
- Appropriate WAL and busy-timeout settings.

SQLite's single-writer characteristics must be considered when designing concurrent indexing.

### 4.9.2 Zstandard

**Repository:** [https://github.com/facebook/zstd](https://github.com/facebook/zstd)

**Rust bindings:** [https://github.com/gyscos/zstd-rs](https://github.com/gyscos/zstd-rs)

**Purpose:** High-performance compression.

**CodeGraph use cases:**

- Historical graph snapshots.
- Graph deltas.
- Archived source content.
- Runtime trace archives.

Use streaming compression for large data.

Avoid compressing every small database record individually.

---

## 4.10 Git Integration

### 4.10.1 git2-rs

**Repository:** [https://github.com/rust-lang/git2-rs](https://github.com/rust-lang/git2-rs)

**Purpose:** Rust bindings to libgit2.

**CodeGraph use cases:**

- Commit identification.
- Branch tracking.
- Repository status.
- Commit history.
- Historical file versions.
- Branch comparisons.

Git remains the authoritative source for committed source-code history.

CodeGraph should maintain corresponding graph revisions independently.

For advanced Git compatibility, evaluate invoking the Git executable as an alternative to embedding libgit2.

---

## 4.11 Filesystem Monitoring

### 4.11.1 notify

**Repository:** [https://github.com/notify-rs/notify](https://github.com/notify-rs/notify)

**Purpose:** Filesystem event monitoring.

**CodeGraph use cases:**

- File creation.
- File modification.
- File deletion.
- Directory changes.
- Incremental repository updates.

Filesystem notifications can be duplicated, coalesced or missed during event overflow.

Therefore:

1. Debounce events.
2. Recheck file metadata and content hashes.
3. Use periodic reconciliation scans.
4. Never rely exclusively on filesystem notifications for correctness.

---

## 4.12 Python Integration

### 4.12.1 PyO3

**Repository:** [https://github.com/PyO3/pyo3](https://github.com/PyO3/pyo3)

**Purpose:** Native Rust-to-Python integration.

**CodeGraph use cases:**

Expose Rust operations to Python:

```
from codegraph import CodeGraph

engine = CodeGraph("./project")

engine.index()

result = engine.build_context(
    "Explain the backup workflow",
    max_tokens=8000
)
```

### 4.12.2 Maturin

**Repository:** [https://github.com/PyO3/maturin](https://github.com/PyO3/maturin)

**Purpose:** Build and package Rust-based Python extensions.

**Responsibilities:**

- Build native extensions.
- Package Python wheels.
- Support Windows and Linux builds.
- Integrate Rust and Python packaging.

Keep the core engine independent of Python so it can also run as a standalone executable and MCP server.

# 5. Reference Implementations to Study

The following projects are important architectural references.

They should not automatically be added as dependencies.

## 5.1 rust-analyzer

**Repository:** [https://github.com/rust-lang/rust-analyzer](https://github.com/rust-lang/rust-analyzer)

Study:

- Compiler-style architecture.
- Incremental computation.
- Symbol resolution.
- Language-server integration.
- IDE diagnostics.
- Syntax and semantic separation.
- Caching and invalidation.

This is one of the most relevant reference implementations for CodeGraph.

## 5.2 SCIP

**Repository:** [https://github.com/sourcegraph/scip](https://github.com/sourcegraph/scip)

Study:

- Symbol identification.
- Symbol definitions.
- References.
- Cross-file navigation.
- Cross-language code intelligence representation.

SCIP is useful as a reference for interoperability and symbol-index design.

## 5.3 Semgrep

**Repository:** [https://github.com/semgrep/semgrep](https://github.com/semgrep/semgrep)

Study:

- Language-aware pattern matching.
- Static analysis.
- Code structure matching.
- Rule-based analysis.

## 5.4 CodeQL

**Repository:** [https://github.com/github/codeql](https://github.com/github/codeql)

Study:

- Semantic relationships.
- Data-flow analysis.
- Querying code databases.
- Security-oriented source-to-sink analysis.

Review its licensing and distribution requirements before considering any direct integration.

## 5.5 Kythe

**Repository:** [https://github.com/kythe/kythe](https://github.com/kythe/kythe)

Study:

- Cross-language code indexing.
- Symbol relationships.
- Definition and reference tracking.
- Graph-based code navigation.

---

# 6. Library Integration Matrix

This matrix defines the proposed use of each library.

| CodeGraph subsystem     | Library                 | Integration type                        |
| ----------------------- | ----------------------- | --------------------------------------- |
| File discovery          | ignore                  | Direct                                  |
| Text search             | ripgrep crates          | Direct                                  |
| Syntax parsing          | Tree-sitter             | Direct                                  |
| Language grammar        | Tree-sitter grammars    | Direct                                  |
| Incremental computation | Salsa                   | Direct, subject to prototype validation |
| Full-text indexing      | Tantivy                 | Direct                                  |
| Parallel processing     | Rayon                   | Direct                                  |
| Hashing                 | BLAKE3                  | Direct                                  |
| Graph algorithms        | petgraph                | Direct                                  |
| Compact graph storage   | Custom Rust             | Build                                   |
| SQLite persistence      | rusqlite                | Direct                                  |
| Compression             | zstd                    | Direct                                  |
| Git integration         | git2                    | Direct                                  |
| Filesystem monitoring   | notify                  | Direct                                  |
| Memory optimization     | SmallVec                | Selective                               |
| Hash maps               | Hashbrown               | Selective                               |
| Memory mapping          | memmap2                 | Selective                               |
| Python bindings         | PyO3                    | Direct                                  |
| Python packaging        | Maturin                 | Direct                                  |
| Semantic analysis       | Language-specific tools | Integrate and extend                    |
| CFG                     | Custom analyzer         | Build                                   |
| DFG                     | Custom analyzer         | Build                                   |
| Historical graph        | Custom engine           | Build                                   |
| Impact analysis         | Custom engine           | Build                                   |
| AI context builder      | Custom engine           | Build                                   |
| MCP tools               | MCP implementation      | Integrate and extend                    |

# 7. Recommended Rust Project Structure

```
codegraph/
│
├── Cargo.toml
├── Cargo.lock
│
├── crates/
│   │
│   ├── codegraph-core/
│   ├── codegraph-filesystem/
│   ├── codegraph-search/
│   ├── codegraph-parser/
│   ├── codegraph-language/
│   ├── codegraph-semantic/
│   ├── codegraph-incremental/
│   ├── codegraph-control-flow/
│   ├── codegraph-data-flow/
│   ├── codegraph-graph/
│   ├── codegraph-dependency/
│   ├── codegraph-history/
│   ├── codegraph-storage/
│   ├── codegraph-impact/
│   ├── codegraph-context/
│   ├── codegraph-runtime/
│   └── codegraph-python/
│
└── apps/
    │
    ├── codegraph-cli/
    ├── codegraph-mcp/
    └── codegraph-server/
```

Each crate should own a specific responsibility.

Avoid creating circular dependencies between parser, semantic analysis, graph construction and persistence.

The core data model should be shared through `codegraph-core`.

# 8. Proposed Processing Pipeline

## 8.1 Initial Indexing

```
1. Open repository
2. Discover files using ignore
3. Apply exclusion rules
4. Calculate BLAKE3 hashes
5. Compare against existing file records
6. Parse changed files using Tree-sitter
7. Extract symbols and scopes
8. Resolve references
9. Build call relationships
10. Construct CFG and DFG
11. Update graph storage
12. Update Tantivy index
13. Create graph revision
14. Publish indexing status
```

## 8.2 Incremental Update

```
1. Receive editor or filesystem event
2. Validate document version
3. Apply Tree-sitter InputEdit
4. Parse updated source
5. Identify changed ranges
6. Identify affected symbols
7. Invalidate dependent computations
8. Recompute affected analysis
9. Generate graph delta
10. Persist changes transactionally
11. Publish completed revision
```

## 8.3 AI Context Retrieval

```
1. Receive natural-language query
2. Classify query type
3. Search relevant symbols using Tantivy
4. Identify graph entry points
5. Traverse relevant relationships
6. Retrieve CFG or DFG if required
7. Rank evidence
8. Enforce token budget
9. Build structured JSON context
10. Return MCP response
```

# 9. Memory and CPU Management

Rust's memory safety does not automatically guarantee low memory usage.

The engine must implement explicit resource controls.

## 9.1 Memory Optimization Rules

| Potential issue                      | Solution                                        |
| ------------------------------------ | ----------------------------------------------- |
| Entire repository loaded into memory | Stream files through bounded queues             |
| Repeated symbol strings              | String interning                                |
| Excessive graph allocations          | Compact integer IDs                             |
| Large temporary objects              | Reusable buffers and selective arena allocation |
| Too many parser workers              | Bounded thread pool                             |
| Unbounded queues                     | Bounded channels                                |
| Repeated AST generation              | Content-hash-based caching                      |
| Excessive cloning                    | Borrowing and shared immutable data             |
| Duplicate history                    | Content-addressed storage                       |
| Large graph traversal                | Bounded traversal depth                         |

## 9.2 CPU Management

Use Rayon for independent tasks.

Avoid parallelizing operations with shared mutable state without a clear synchronization design.

Recommended worker stages:

```
Discovery Workers
       |
       v
Hash Workers
       |
       v
Parser Workers
       |
       v
Semantic Workers
       |
       v
Graph Builder
       |
       v
Database Writer
```

Each stage should have bounded queues and measurable throughput.

## 9.3 Windows and Linux Compatibility

All dependencies must be tested on both platforms.

Pay particular attention to:

- Native C library compilation.
- MSVC and Linux compiler toolchains.
- Filesystem event behavior.
- File locking.
- Memory mapping.
- Path encoding.
- Case-sensitive versus case-insensitive paths.
- File replacement while handles are open.
- Atomic rename semantics.

Do not assume filesystem notifications behave identically on Windows and Linux.

# 10. Performance Benchmark Plan

The selected libraries must be benchmarked in a representative environment.

## 10.1 Repository Sizes

Create three benchmark datasets:

| Dataset | Source files |
| ------- | ------------ |
| Small   | 10,000       |
| Medium  | 50,000       |
| Large   | 200,000      |

Use real-world language distributions and exclude binary and generated files according to the test configuration.

## 10.2 Benchmark Metrics

| Operation                 | Metric                                 |
| ------------------------- | -------------------------------------- |
| File discovery            | Files per second                       |
| Text searching            | Query latency                          |
| Hashing                   | MB per second                          |
| Syntax parsing            | Files and MB per second                |
| Incremental parsing       | Edit-to-parse latency                  |
| Semantic analysis         | Recomputed queries per edit            |
| Graph construction        | Nodes and edges per second             |
| Search indexing           | Documents per second                   |
| Graph retrieval           | Query latency                          |
| Historical reconstruction | Revision reconstruction time           |
| Memory                    | Peak RSS and private memory            |
| Storage                   | Bytes per source file and graph entity |

## 10.3 Benchmark Conditions

Test:

- Windows and Linux.
- Release builds.
- Cold filesystem cache.
- Warm filesystem cache.
- SSD storage.
- Slower storage where available.
- Different worker counts.
- Small and large source files.
- Full indexing and incremental updates.

Use profiling tools to identify actual bottlenecks.

Do not select libraries based only on benchmark claims from their repositories.

# 11. Dependency and Build Management

## 11.1 Dependency Policy

- Pin compatible dependency versions.
- Commit Cargo.lock for executable applications.
- Review transitive dependencies.
- Review licenses.
- Avoid unnecessary native dependencies.
- Enable only required crate features.
- Separate optional dependencies.
- Test Windows and Linux builds.
- Maintain a software bill of materials.

## 11.2 Recommended Build Profiles

Development:

```
[profile.dev]
opt-level = 1
debug = true
```

Production:

```
[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
strip = true
```

Benchmark builds should be separately configured and reproducible.

The final release configuration should be validated for compile time, binary size, runtime speed and memory usage.

## 11.3 Native Dependency Considerations

Some libraries use C or C++ components.

Examples include:

- Tree-sitter runtime.
- SQLite native implementation.
- Zstandard.
- libgit2.

Choose whether to link native libraries statically or dynamically based on deployment requirements.

Verify the resulting Windows executable and Linux deployment packages on clean machines.

# 12. Implementation Roadmap

## Phase 1: Infrastructure Foundation

Integrate:

- ignore.
- BLAKE3.
- Tree-sitter.
- Rayon.

Deliverables:

- Repository scanner.
- File filter.
- Content hashing.
- Initial parser.
- File metadata database.

## Phase 2: Semantic Foundation

Integrate:

- Salsa.
- petgraph.
- Language-specific parser and semantic support.

Deliverables:

- Symbol extraction.
- Scope analysis.
- Reference resolution.
- Initial call graph.
- Incremental invalidation.

## Phase 3: Search Infrastructure

Integrate:

- Tantivy.
- ripgrep crates.

Deliverables:

- Persistent symbol index.
- Full-text search.
- Source-reference search.
- Search ranking.

## Phase 4: Graph Intelligence

Implement:

- CFG.
- DFG.
- Dependency relationships.
- API analysis.
- Database analysis.
- Configuration analysis.

## Phase 5: History and Storage

Integrate:

- rusqlite.
- zstd.
- git2.

Implement:

- Graph revisions.
- Snapshots.
- Deltas.
- Source deduplication.
- Storage quotas.
- Compaction.

## Phase 6: External Interfaces

Integrate:

- PyO3.
- Maturin.
- MCP implementation.
- Editor integration.

Deliverables:

- Python SDK.
- MCP server.
- VS Code integration.
- Context retrieval APIs.

## Phase 7: Performance Optimization

Benchmark:

- Memory usage.
- CPU usage.
- Indexing time.
- Incremental update time.
- Graph query latency.
- Context generation latency.

Optimize only measured bottlenecks.

# 13. Final Technical Recommendations

The initial dependency foundation should be:

| Priority | Dependency  | Reason                  |
| -------- | ----------- | ----------------------- |
| 1        | ignore      | Repository traversal    |
| 2        | BLAKE3      | Fast change detection   |
| 3        | Tree-sitter | Incremental parsing     |
| 4        | Rayon       | Parallel processing     |
| 5        | Salsa       | Incremental computation |
| 6        | petgraph    | Graph algorithms        |
| 7        | Tantivy     | Persistent search       |
| 8        | rusqlite    | Local persistence       |
| 9        | zstd        | Historical compression  |
| 10       | git2        | Git integration         |
| 11       | PyO3        | Python integration      |
| 12       | Maturin     | Python packaging        |

The following components should remain CodeGraph-owned intellectual property:

1. Cross-language semantic graph.
2. Symbol identity and lineage.
3. CFG generation.
4. DFG generation.
5. Historical graph management.
6. Incremental impact analysis.
7. AI context ranking.
8. Token-aware context construction.
9. MCP-specific software intelligence APIs.

# 14. Conclusion

CodeGraph should reuse mature native infrastructure for performance-critical general-purpose operations.

There is no strategic benefit in writing a new directory walker, regex engine, hash implementation, compression library or generic search engine when established implementations already exist.

The engineering effort should instead focus on the capabilities that make CodeGraph different:

- Accurate software semantics.
- Cross-file and cross-language relationships.
- Execution-flow understanding.
- Historical graph intelligence.
- Incremental analysis.
- Reliable AI context generation.

The recommended foundation is:

**ignore + Tree-sitter + Salsa + Rayon + BLAKE3 + Tantivy + petgraph + SQLite + Zstandard + PyO3.**

This combination provides a strong starting architecture while keeping the most important intelligence and product-specific behavior under CodeGraph's control.

Recommended next deliverable: the actual Rust workspace implementation specification, including crate-level `Cargo.toml` files, dependency feature selection, SQLite DDL, Rust data structures and interfaces between each processing stage.