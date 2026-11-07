# CodeGraph Engine - Agent Guidelines & Context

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
6. **Progressive Context Retrieval:** Return data in 5 hierarchical tiers to minimize AI token consumption.

---

## 2. Agent Customizations & Resources in `.agent/`

All specialized rules, roles, skills, and memory logs are centralized in [`.agent/`](file:///d:/work/codegraph-engine/.agent/):

- **Skill:**
  - [`codegraph-engine`](file:///d:/work/codegraph-engine/.agent/skills/codegraph-engine/SKILL.md) — Comprehensive technical procedures, crate boundaries, and library integration.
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

## 3. High-Speed Code Search & Navigation

- Use `./scripts/fast_search.ps1` (or `./scripts/fast_search.sh`) for rapid symbol queries.
- Ripgrep and search tooling are pre-configured via `.ignore`, `.rgignore`, and `.ripgreprc` to exclude database and build outputs.

---

## 4. Quality & Safety Verification Gate

Always verify changes with:
```powershell
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo fmt --check
```
Never leave unwrap/expect in production code paths. Document all `unsafe` blocks with `// SAFETY:`.
