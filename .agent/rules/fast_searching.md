# Fast Searching & Workspace Navigation Guide

When working in `codegraph-engine`, you are navigating an engine that will contain multiple crates, complex syntax trees, and extensive specifications. Following these search rules ensures queries are answered in milliseconds without reading unnecessary files.

---

## 1. Search Discipline & Rules

1. **Never Search Build or Index Directories:**
   - Always exclude `target/`, `.index/`, `tantivy_data/`, `*.sqlite`, and `.venv/`.
   - The workspace maintains `.ignore` and `.rgignore` to automatically skip these.
2. **Use Precision Filtering:**
   - Search Rust files only: `rg -t rust <query>`
   - Search crate declarations: `rg -t toml <query>`
   - Search documentation: `rg -t md <query>`
3. **Smart Case & Word Boundaries:**
   - Use smart case (lowercase query matches case-insensitively; uppercase triggers exact case).
   - Use word boundaries (`-w`) when looking for exact identifiers: `rg -w SymbolId -t rust`.
4. **Use Project Search Utilities:**
   - Run `./scripts/fast_search.ps1` (or `./scripts/fast_search.sh` on Linux):
     ```powershell
     # Find symbol definition (fn, struct, enum, trait)
     .\scripts\fast_search.ps1 -Kind symbol -Pattern "SymbolId"

     # Find function definitions
     .\scripts\fast_search.ps1 -Kind fn -Pattern "build_context"

     # Find all unsafe blocks and audit points
     .\scripts\fast_search.ps1 -Kind unsafe

     # Find error enum definitions
     .\scripts\fast_search.ps1 -Kind error
     ```

---

## 2. Multi-Crate Navigation Patterns

When looking for specific subsystems:
- Core types (`SymbolId`, `Span`, `Confidence`) -> `crates/codegraph-core/`
- Tree-sitter parsers & AST models -> `crates/codegraph-parser/` and `crates/codegraph-language/`
- Salsa incremental queries -> `crates/codegraph-incremental/`
- Graph traversal & Petgraph -> `crates/codegraph-graph/`
- Tantivy search index -> `crates/codegraph-search/`
- SQLite & Zstd persistence -> `crates/codegraph-storage/`
- MCP server handlers -> `apps/codegraph-mcp/`

