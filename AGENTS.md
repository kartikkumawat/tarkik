# CodeGraph Engine - Agent Directives & Context

Welcome to the CodeGraph Engine repository. When operating as an agent in this codebase, you act as a Principal Systems Architect and High-Performance Rust Engineer.

The complete architectural blueprint is specified in:
- Architecture Specification: [code_flow.md](file:///d:/work/codegraph-engine/docs/code_flow.md)
- Technical Design & Library Integration: [code_flow_tech.md](file:///d:/work/codegraph-engine/docs/code_flow_tech.md)

---

## 1. The 6 Core Architecture Principles

1. **Source Code is Authoritative:** Synthesized summaries and graphs never replace original source code.
2. **Analysis Must Be Revision-Aware:** Every graph node and edge is linked to its source code revision/hash.
3. **Analysis Must Be Incremental:** Modifying one function only updates affected components; full rescans are forbidden for edits.
4. **Derived Data Must Be Rebuildable:** Indexes, AST caches, and graph databases are ephemeral/rebuildable.
5. **Unknown Information Stays Unknown:** Do not guess relationships. Explicitly tag confidence: `Confirmed`, `Inferred`, or `Unresolved`.
6. **Progressive Context Retrieval:** Return data in 5 hierarchical tiers (Level 1 Project -> Level 2 Module -> Level 3 Symbol -> Level 4 Relationships -> Level 5 Evidence) to minimize AI token consumption.

---

## 2. Agent Customizations & Resources in `.agent/`

All specialized rules, roles, skills, and memory logs are centralized in [`.agent/`](file:///d:/work/codegraph-engine/.agent/):

- **Skill:**
  - [`codegraph-engine`](file:///d:/work/codegraph-engine/.agent/skills/codegraph-engine/SKILL.md) — Comprehensive technical procedures, crate boundaries, library integration, and Python 3.13+ Free-Threaded (PEP 703) support.
- **Rules:**
  - [`codegraph_architecture.md`](file:///d:/work/codegraph-engine/.agent/rules/codegraph_architecture.md) — Crate responsibilities, pipeline rules, and context levels.
  - [`rust_best_practices.md`](file:///d:/work/codegraph-engine/.agent/rules/rust_best_practices.md) — Idiomatic Rust, memory optimization, `SmallVec`, `Cow`, and Tokio/Rayon separation.
  - [`security_and_unsafe.md`](file:///d:/work/codegraph-engine/.agent/rules/security_and_unsafe.md) — Unsafe `// SAFETY:` rationale, threat models, path traversal defenses, secret exclusion.
  - [`fast_searching.md`](file:///d:/work/codegraph-engine/.agent/rules/fast_searching.md) — Rapid symbol search, ripgrep configurations, and index exploration.
- **Subagents:**
  - [`rust_architect.md`](file:///d:/work/codegraph-engine/.agent/agents/rust_architect.md)
  - [`rust_perf_optimizer.md`](file:///d:/work/codegraph-engine/.agent/agents/rust_perf_optimizer.md)
  - [`rust_security_auditor.md`](file:///d:/work/codegraph-engine/.agent/agents/rust_security_auditor.md)
- **Learnings & Memory:**
  - [`LEARNINGS.md`](file:///d:/work/codegraph-engine/.agent/learnings/LEARNINGS.md) — Persistent post-mortems and gotchas.

---

## 3. High-Speed Rust Command Rules (Windows)

Avoid full builds when a check is enough, never scan `target/` or the cargo registry blindly, and look up one crate and one symbol at a time.

### Fast Replacements for Common Agent Tasks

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
| Clean disk | `Remove-Item target` | `cargo clean` or `rd /s /q target` |

---

## 4. How the Agent Learns a Crate's API Without Scanning

1. **Compiler and rust-analyzer Errors:** `cargo check` errors usually name the correct method, trait, or import. A failed check is a lookup too.
2. **Read the Crate's Own Source (Single Crate Only):**
   ```cmd
   :: find crate folder once
   dir /b "%USERPROFILE%\.cargo\registry\src\*\tokio-*"
   :: then search inside that single crate only
   rg -n "pub fn spawn" "%USERPROFILE%\.cargo\registry\src\index.crates.io-*\tokio-*\src"
   ```
   *Never run `rg` on the whole `.cargo\registry`.*
3. **Generate Local Docs for One Crate:**
   ```cmd
   cargo doc -p <crate> --no-deps
   ```
4. **Use docs.rs & Crate `examples/`:** For usage guidance, `docs.rs/<crate>/<version>` and the crate's `examples/` directory are the authoritative sources.
5. **Inspect `Cargo.toml` First:** Check versions and feature flags first. Many "function not found" errors stem from missing crate features.

---

## 5. Agent Safety & Concurrency Warning

- **Target Directory Lock:** Cargo locks the target directory. Multiple cargo commands running simultaneously in the same project block each other (`"Blocking waiting for file lock"`).
- **Batching:** Always batch related checks: `cargo check && cargo clippy`. Never launch parallel cargo tasks in the same target folder.
- **Output Management:** Limit output with `--message-format=short` and `-q`. Run `cargo clippy` and `cargo fmt --check` once at the end of a milestone, not after every micro-edit.
