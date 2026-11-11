# Tarkik Engine: Architecture & Design Rules

## 1. Architectural Guardrails

Every agent action in this repository must align with the official architecture specifications:
- [code_flow.md](docs/code_flow.md)
- [code_flow_tech.md](docs/code_flow_tech.md)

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

- **`tarkik-core`**: Common data types (`SymbolId`, `Span`, `Confidence`, `ContextLevel`). No heavy dependencies.
- **`tarkik-filesystem`**: File scanning with `ignore`, BLAKE3 hashing, path normalization.
- **`tarkik-parser`**: Tree-sitter wrappers and abstract syntax tree conversions.
- **`tarkik-language`**: Language grammar implementations (Rust, Python, JS/TS, Go, Java).
- **`tarkik-semantic`**: Scope trees, symbol tables, reference resolution.
- **`tarkik-incremental`**: Salsa database queries and memoization.
- **`tarkik-control-flow`**: CFG generation (branches, loops, jump targets, exceptions).
- **`tarkik-data-flow`**: DFG generation (def-use chains, variable mutations).
- **`tarkik-graph`**: Graph models (`petgraph` integration and compact adjacency).
- **`tarkik-dependency`**: Inter-package and inter-module dependencies.
- **`tarkik-history`**: Revision snapshots, Git integration, graph deltas.
- **`tarkik-storage`**: SQLite metadata persistence (`rusqlite`) and Zstandard compression.
- **`tarkik-search`**: Tantivy full-text index and symbol search.
- **`tarkik-impact`**: Impact radius and affected component reachability.
- **`tarkik-context`**: Context packaging, ranking, token budget allocation.
- **`tarkik-runtime`**: Pipeline worker pools and crossbeam channels.
- **`tarkik-python`**: PyO3 bindings and Maturin packaging.
- **`apps/`**: `tarkik-cli`, `tarkik-mcp`, `tarkik-server`.

**Rule:** Never introduce circular dependencies between crates. Core domain types live in `tarkik-core`.

