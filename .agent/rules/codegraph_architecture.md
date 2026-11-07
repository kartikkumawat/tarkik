# CodeGraph Engine: Architecture & Design Rules

## 1. Architectural Guardrails

Every agent action in this repository must align with the official architecture specifications:
- [code_flow.md](file:///d:/work/codegraph-engine/docs/code_flow.md)
- [code_flow_tech.md](file:///d:/work/codegraph-engine/docs/code_flow_tech.md)

### The 6 Core Invariants
1. **Source Code is Authoritative:** Never allow synthetic descriptions or graph summaries to override raw source code facts.
2. **Analysis Must Be Revision-Aware:** Every analysis artifact, symbol node, and graph edge must include a revision tag (Git commit hash or BLAKE3 content hash).
3. **Analysis Must Be Incremental:** Never trigger a full-repository re-scan on file edits. Use Tree-sitter `InputEdit` and Salsa query invalidation.
4. **Derived Data Must Be Rebuildable:** Indexes, AST caches, and graph databases are ephemeral/rebuildable from source.
5. **Unknown Information Stays Unknown:** Do not guess relationships. Explicitly tag confidence: `Confirmed`, `Inferred`, or `Unresolved`.
6. **Progressive Context Retrieval:** Return data in 5 hierarchical tiers (Level 1 Project -> Level 2 Module -> Level 3 Symbol -> Level 4 Relationships -> Level 5 Source Evidence) to conserve tokens.

---

## 2. Multi-Crate Workspace Boundaries

Maintain strict separation of concerns across the 16 core crates and 3 applications:

- **`codegraph-core`**: Common data types (`SymbolId`, `Span`, `Confidence`, `ContextLevel`). No heavy dependencies.
- **`codegraph-filesystem`**: File scanning with `ignore`, BLAKE3 hashing, path normalization.
- **`codegraph-parser`**: Tree-sitter wrappers and abstract syntax tree conversions.
- **`codegraph-language`**: Language grammar implementations (Rust, Python, JS/TS, Go, Java).
- **`codegraph-semantic`**: Scope trees, symbol tables, reference resolution.
- **`codegraph-incremental`**: Salsa database queries and memoization.
- **`codegraph-control-flow`**: CFG generation (branches, loops, jump targets, exceptions).
- **`codegraph-data-flow`**: DFG generation (def-use chains, variable mutations).
- **`codegraph-graph`**: Graph models (`petgraph` integration and compact adjacency).
- **`codegraph-dependency`**: Inter-package and inter-module dependencies.
- **`codegraph-history`**: Revision snapshots, Git integration, graph deltas.
- **`codegraph-storage`**: SQLite metadata persistence (`rusqlite`) and Zstandard compression.
- **`codegraph-search`**: Tantivy full-text index and symbol search.
- **`codegraph-impact`**: Impact radius and affected component reachability.
- **`codegraph-context`**: Context packaging, ranking, token budget allocation.
- **`codegraph-runtime`**: Pipeline worker pools and crossbeam channels.
- **`codegraph-python`**: PyO3 bindings and Maturin packaging.
- **`apps/`**: `codegraph-cli`, `codegraph-mcp`, `codegraph-server`.

**Rule:** Never introduce circular dependencies between crates. Core domain types live in `codegraph-core`.

