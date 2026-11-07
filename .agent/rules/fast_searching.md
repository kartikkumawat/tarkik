# Fast Searching & Workspace Navigation Guide

When working in `codegraph-engine`, you are navigating an engine that contains multiple crates, complex syntax trees, and extensive specifications. Following these search rules ensures queries are answered in milliseconds without reading unnecessary files.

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

## 2. Fast Replacements for Common Agent Tasks

Avoid full builds when a check is enough, never scan `target/` or the cargo registry blindly, and look up one crate and one symbol at a time.

| Task | Slow | Fast |
|---|---|---|
| Check if code compiles | `cargo build` | `cargo check` (skips codegen, 2-5x faster) |
| Lint | full build, then read | `cargo clippy --message-format=short` |
| Run tests | `cargo test` (everything) | `cargo test -p <crate> <test_name>` or `cargo nextest run` |
| Search code | `Get-ChildItem -Recurse` | `rg -n "fn name" -g "*.rs" -g "!target"` |
| List source files | recursive scan | `git ls-files "*.rs"` |
| Project structure | opening every folder | `cargo metadata --no-deps --format-version 1` |
| Dependency list | reading `Cargo.lock` | `cargo tree --depth 1` |
| Why a crate is included | manual search | `cargo tree -i <crate>` |
| Duplicate versions | manual search | `cargo tree -d` |
| Crate info and version | web browsing | `cargo info <crate>` |
| Format check | rewriting files | `cargo fmt --check` |
| Rebuild on change | rerunning by hand | `bacon` or `cargo watch -x check` |
| Clean disk | `Remove-Item target` | `cargo clean` or `rd /s /q target` |

---

## 3. How the Agent Learns a Crate's API Without Scanning

1. **Compiler & rust-analyzer Diagnostics:**
   `cargo check` errors usually name the exact method, trait, or import. A failed check serves as a precise lookup.
2. **Read Single Crate Source Only in Registry:**
   ```cmd
   :: find crate folder once
   dir /b "%USERPROFILE%\.cargo\registry\src\*\tokio-*"
   :: then search inside that single crate only
   rg -n "pub fn spawn" "%USERPROFILE%\.cargo\registry\src\index.crates.io-*\tokio-*\src"
   ```
   *Never run `rg` across the entire `.cargo\registry`.*
3. **Generate Local Docs for One Crate:**
   ```cmd
   cargo doc -p <crate> --no-deps
   ```
4. **Use docs.rs & Crate `examples/`:**
   For API usage, `docs.rs/<crate>/<version>` and the crate's `examples/` folder provide canonical usage patterns.
5. **Inspect `Cargo.toml` First:**
   Verify versions and feature flags first. Missing feature flags are the #1 cause of "function not found" compiler errors.

---

## 4. Multi-Crate Navigation Patterns

When looking for specific subsystems:
- Core types (`SymbolId`, `Span`, `Confidence`, `ContextLevel`) -> `crates/codegraph-core/`
- Filesystem discovery & BLAKE3 hashing -> `crates/codegraph-filesystem/`
- Tree-sitter parsers & AST models -> `crates/codegraph-parser/` and `crates/codegraph-language/`
- Salsa incremental queries -> `crates/codegraph-incremental/`
- Graph models & Petgraph -> `crates/codegraph-graph/`
- Tantivy search index -> `crates/codegraph-search/`
- SQLite & Zstd persistence -> `crates/codegraph-storage/`
- MCP server handlers -> `apps/codegraph-mcp/`
