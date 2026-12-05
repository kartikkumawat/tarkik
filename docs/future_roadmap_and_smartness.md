# Tarkik Engine — Future Advancement & Smartness Roadmap

Expanding Tarkik Engine past `v0.2.0` into a next-generation code intelligence layer requires shifting from SQLite-centric indexing to a **hybrid zero-copy graph + token-budgeted context & verification engine** built for both human engineers and multi-turn AI agents.

Recent 2025–2026 empirical studies and engineering benchmarks show that the bottleneck in AI-assisted software engineering has shifted away from code generation speed toward **verification, context integrity, maintainability debt, and multi-agent coordination**.

---

## 1. Next-Gen Speed & Memory Architecture (`v0.3`)

Moving beyond Phase 5 batching targets **sub-1.0s cold scans** and **under 120 MiB peak RSS** on `django`-scale repositories (500k+ LOC), while making incremental re-indexing effectively instantaneous.

- **Split Hot Graph (`mmap` Slab) vs. Cold Metadata (SQLite):**
  Keep SQLite exclusively as an optional cold store/export target for queryable metadata, `co_changes` history, and audit caches, while serializing `SoaCsrGraph` directly to a page-aligned, zero-copy binary slab (`.tarkik/graph.slab` using `rkyv` or flat `#[repr(C)]` arrays). Bypassing SQLite row encoding for 99k+ edges eliminates the largest Phase 5 bottleneck (`1.97s` on `django`) and makes query startup $O(1)$ via `mmap`.
- **Eliminate SQLite FTS5 From the Hot Path (`mmap` FST + Trigram + BM25 Segments):**
  Rather than paying SQLite B-tree page-write overhead even with deferred FTS5 rebuilds, write immutable memory-mapped search segments beside `graph.slab` combining dense integer IDs, string pools, bidirectional CSR edges, and prebuilt **FST (Finite State Transducer) + trigram + BM25** indexes. This pushes cold Phase 5 latency from `~0.35s` down toward **under `150ms`** with near-zero startup memory.
- **Arena String Interning & Dense `u32` IDs:**
  Replace heap-allocated `String` paths, qualified names, and symbol kinds in worker threads with thread-local bump arenas (`bumpalo`) flushed into a global deduplicated byte table (`FileId(u32)`, `SymbolId(u32)`). Eliminating millions of short-lived heap allocations directly attacks the `1.1k` `mimalloc` arena purges and `471 MiB` churn observed on `django`.
- **Two-Stage Dirty Filtering (`stat` Fast-Path + Content-Addressed Cache):**
  Short-circuit unchanged files using `(inode, mtime_ns, byte_len)` before running BLAKE3 hashing. Key extracted file-level symbol/edge summaries by `BLAKE3(file_bytes)` in a shared local cache (`.git/tarkik-blobs` or user cache) so branch switches and `git worktree` checkouts reuse already-parsed blobs with zero re-parsing.
- **Roaring Bitmaps for Graph Traversals:**
  Replace `HashSet<u64>` allocations inside `impact`, `verify_diff`, and SCC traversals with `RoaringBitmap` bitsets. Set operations (`blast_radius ∩ test_nodes`, `changed_nodes ∩ security_sinks`) drop to microseconds with negligible memory overhead.
- **Streaming Bounded-Channel Pipeline:**
  Replace collect-then-flush worker phases with a backpressured ring buffer (`crossbeam-channel` bounded to `2 × num_cpus` batches) so worker parse memory stays flat regardless of repository size.

---

## 2. AI Compact Context, FlowPlan & Token Economics (`v0.3`–`v0.4`)

Achieving **70–90% token reduction** without hurting resolution rates requires solving both *pre-edit retrieval economics* and *post-edit thrashing*.

- **Thin Progressive-Disclosure MCP + Compound Query Mode (`v0.3`):**
  Connecting multiple standard MCP servers injects 55k–143k tokens of static JSON tool schemas on turn one and degrades tool selection. Instead of exposing 25–40 fine-grained tools, ship **3 high-leverage primitives** (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) backed by a compact batched query DSL so an agent retrieves graph traversal, skeletons, and impact proofs in one round-trip.
- **Multi-LOD Budgeted Graph Packing (`tarkik pack --budget 4000`, `v0.4`):**
  Rank nodes around a task target using Personalized PageRank weighted by `EdgeProvenance` and git `co_changes`, then emit code at distance-decaying detail tiers until the exact token budget fills:
  - **Hop 0 (Edit Targets):** Full implementation with short line-hash anchors for safe `edit_lines` patching.
  - **Hop 1 (Direct Callers, Callees, Interfaces):** AST skeletons — signatures, decorators, struct/class fields, type constraints, and docstrings with bodies collapsed to `/* ... 38 lines, 3 calls: [validate, save, emit] */`.
  - **Hop 2+ (Boundary Context):** Single-line symbol signatures and provenance tags only.
- **Append-Only Prefix-Cache-Safe Packing (`v0.4`):**
  Naive graph retrieval can reduce search commands while *increasing* total API cost by 33–42% if changing chunks near the top of the prompt invalidate KV prefix caches. Enforce append-only packing in `tarkik pack`:
  `[REPO_INVARIANTS (Frozen)] → [SHARED_TYPES (Frozen)] → [HOP_1_SKELETONS] → [HOP_0_BODIES] → [TAIL: tarkik_expand & WORKING_DIFF]`
  Combine with AgentDiet-style dead-step trajectory compaction (39.9% input token reduction at FSE 2026) to sustain **85–95% LLM prompt-cache hit rates**.
- **CFG/DFG Plan-and-Verify (`tarkik flow <symbol>` + `verify_plan`, `v0.4`):**
  Trajectory studies (FlowPlan, Nov 2026) show ~66% of coding-agent tokens are burned *after* the first substantive edit via repeated file re-reading and trial-and-error test runs. Add lazy per-function Control Flow Graph (CFG) / Data Flow Graph (DFG) extraction and a `verify_plan` check inside `verify_diff` so agents state intended edits as explicit graph deltas (e.g., adding a guard or modifying a branch condition) and verify structural equivalence mechanically.
- **Handle-Based Lazy Expansion, Shared-Type Hoisting & Semantic Diffs:**
  - Compact columnar/alias wire format (`@f14` for file path, `@s209` for symbol) with `tarkik expand @s209` handles.
  - Hoist shared DTOs/models/traits once into `[TYPES]`.
  - `tarkik diff --semantic` strips formatting-only churn and emits structural deltas (`~sig`, `+branch`, `!removed_guard`, `~sql_query`).
  - **Negative Context Pruning:** Emit a 2-line excluded-subtree manifest (`vendor`, snapshots, generated bindings) so agents don't waste turns searching excluded paths.

---

## 3. Solving 2025–2026 Real-World Engineering Blind Spots

### The Review & Validation Crisis — "Comprehension Debt" (`tarkik review-proof`, `v0.5`)
- **Problem:** AI-assisted teams open +23% more PRs and +30% more LOC while PR merge times rise +49% and changes-requested rates nearly double (~13% → ~25%), with ~1.7x more issues per PR and 19% developer slowdown from comprehension debt.
- **Tarkik Solution:** Upgrade `verify_diff` into a deterministic PR evidence bundle (`tarkik review-proof`) attaching blast-radius risk scores, behavioral/CFG deltas, invariant proof status, and reviewer-triage priority to every PR so human scrutiny concentrates on high-risk architectural boundaries.

### "Duplicative Reinvention" & Collapsing Code Reuse (`tarkik find-reusable` + Clone Gate, `v0.4`)
- **Problem:** Duplicated code blocks surged +81% (2023–2026) while refactoring fell from 21% to 3.8% and function connectivity dropped 35%, leaving agents appending isolated "perpetual V1" helpers.
- **Tarkik Solution:** Index structural AST-fingerprints / MinHash signatures in the slab (`tarkik find-reusable`) so agents query existing utilities before writing new ones, and emit a `verify_diff` warning whenever newly added functions exhibit near-zero graph connectivity or duplicate an existing 5+ line AST subtree.

### Multi-Agent Concurrency & Semantic Merge Conflicts (`Symbol-Level OCC Leases`, `v0.5`)
- **Problem:** Isolated `git worktree` runs fail at integration time when Agent A renames a symbol while Agent B adds callers to the old name (STORM / CAID, 2026).
- **Tarkik Solution:** Track per-agent read-sets (`(SymbolId, revision_hash)`) in `.tarkik/` using Optimistic Concurrency Control (OCC) and reject or flag stale edits at write time whenever another concurrent agent or branch alters an upstream signature or dependency in `SoaCsrGraph`.

### Context Rot & Silent Drift in `AGENTS.md` / `CLAUDE.md` (`tarkik context-lint`, `v0.4`)
- **Problem:** LLM accuracy degrades continuously past 50K–150K tokens, while 62% of `AGENTS.md` / `CLAUDE.md` files suffer from "Lint Leakage" and 35% from "Skill Leakage" or stale paths/rules.
- **Tarkik Solution:** Parse `AGENTS.md`, `CLAUDE.md`, and `.cursorrules` during indexing, cross-check every referenced path, symbol, and architectural constraint against `SoaCsrGraph`, flag stale/superseded rules via `tarkik context-lint`, and serve path-scoped rules on demand.

### Slopsquatting & Hallucinated Dependencies (`Offline Dependency & Lockfile Guard`, `v0.3`)
- **Problem:** 19.7% of LLM-suggested packages do not exist on npm/PyPI and 43% repeat deterministically, enabling pre-registered malware packages.
- **Tarkik Solution:** Validate every newly introduced import and manifest dependency (`Cargo.toml`, `package.json`, `pyproject.toml`) in `verify_diff` against the repo's verified lockfile, offline registry index, or org allowlist before any install command executes.

### Predictive Test Slicing (`tarkik impact --tests`, `v0.4`)
- **Problem:** Full test suites (10–40 min) break tight edit → verify loops.
- **Tarkik Solution:** Combine reverse `SoaCsrGraph` edges, ingested `RuntimeObserved` coverage edges, and `co_changes` test couplings to emit a ready-to-run filter (`pytest -k ...`, `cargo test ...`, `vitest run ...`) targeting the minimal high-confidence test set.

### Generated-Code, Config/Flag & Cross-Stack Schema Guardrails (`v0.5`)
- **Generated-Code Awareness:** Tag `@generated` / `DO NOT EDIT` files as `GeneratedArtifact` linked via `GENERATED_FROM` edges to `.proto` / `.graphql` / `.yaml` sources so `tarkik impact` and `.tarkik/spec.toml` redirect edits upstream.
- **Config, Env-Var & Feature-Flag Blast Radius:** Extract `std::env::var`, `os.environ`, `process.env`, and flag SDK calls as `ConfigKey` nodes to catch undocumented env vars, dead flags, and flag-to-endpoint impact.
- **Schema & Migration Breakage Linking:** Connect SQL DDL / Alembic / Django / Prisma `SchemaColumn` nodes to ORM models and `CALLS_HTTP` contracts to catch cross-stack field/column renames in `verify_diff`.
- **Dead-Code SCC Archaeology:** Flag zero-fan-in strongly connected components disconnected from entrypoints, routers, CLI registries, and `RuntimeObserved` traces.

### 4-Tier Internet-Exposure CVE Reachability & Upgrade Impact (`v0.6`)
- **Problem:** With 48,000+ CVEs/year and <10% exploitable in practice, basic call-graph reachability still lacks entrypoint exposure context and upgrade-breaking checks.
- **Tarkik Solution:** Tag CVEs across four deterministic tiers — `INTERNET_REACHABLE`, `INTERNAL_REACHABLE`, `PHANTOM_UNDECLARED`, `UNREACHABLE` — via `CALLS_HTTP` / CLI / FFI entrypoint reachability, and surface breaking-signature deltas for candidate patch versions.

---

## 4. Phased Rollout & Impact Matrix

| Upgrade | Primary Bottleneck / Study Addressed | Target Metric (`django` 532k LOC / Agent Loops) | Phase |
|---|---|---|---|
| **Zero-Copy `graph.slab` + `mmap` FST/Trigram/BM25** | SQLite WAL + FTS5 write overhead (`1.97s` Phase 5) | Phase 5 under `150ms`; cold scan under `1.0s` | `v0.3` |
| **Arena Interning + Bounded Streaming** | Peak RSS (`315 MiB`) & `1.1k` `mimalloc` purges | Peak RSS under `120 MiB`; flat scaling on 1M+ LOC | `v0.3` |
| **BLAKE3 Blob Cache + `stat` Fast-Path** | Branch-switch & worktree re-index stalls | Incremental branch switch under `150ms` | `v0.3` |
| **Thin 3-Tool MCP + Compound Query DSL** | 55k–143k MCP schema bloat; 4–32x token penalty | ~85% tool-schema reduction; 1-call compound retrieval | `v0.3` |
| **Offline Lockfile & Slopsquatting Guard** | 19.7% hallucinated deps; 43% repeatable | Zero unverified package installs past `verify_diff` | `v0.3` |
| **CFG/DFG Plan-and-Verify (`tarkik flow`)** | ~66% of agent tokens burned post-edit (FlowPlan) | ~50% fewer post-edit tokens & repair turns | `v0.4` |
| **Multi-LOD + Append-Only Cache-Safe Packer** | Context bloat & 33–42% cache-invalidation penalty | 70–85% fewer tokens; 85–95% prefix cache hits | `v0.4` |
| **Pre-Write Reuse & Clone Gate (`find-reusable`)** | +81% block duplication; -35% function connectivity | AST MinHash reuse + zero-connectivity clone warnings | `v0.4` |
| **Context-Drift Linter (`tarkik context-lint`)** | 62% Lint Leakage & stale `AGENTS.md` / `CLAUDE.md` | Zero stale doc refs; on-demand path-scoped rules | `v0.4` |
| **Predictive Test Slicing (`tarkik impact --tests`)** | 10–40 min full-suite agent verify loops | 80–95% reduction in local verification runtime | `v0.4` |
| **PR Evidence & Risk Triage (`review-proof`)** | +49% PR merge latency; ~2x changes-requested rate | Deterministic risk/invariant bundle per PR | `v0.5` |
| **Multi-Agent Symbol OCC Leases** | Worktree semantic merge conflicts (STORM, CAID) | Reject stale upstream edits before merge time | `v0.5` |
| **Generated-Code, Config/Flag & Schema Graph** | Wrong-file patches, config drift & cross-stack breaks | Zero generated-file patches in `.tarkik/spec.toml` | `v0.5` |
| **4-Tier CVE Exposure + Upgrade Impact** | 48k+ CVEs/yr; <10% exploitable | 60–80% reduction in non-actionable CVE noise | `v0.6` |

---

## 5. Highest-Leverage Sequencing

1. **Win the Storage & Retrieval Hot Path (`v0.3`):** Replacing SQLite FTS5 with `graph.slab` + `mmap` FST/trigram/BM25 segments, shipping a 3-tool progressive-disclosure MCP server, and adding the offline lockfile guard immediately differentiates Tarkik from both heavy SQLite indexers and token-bloated MCP wrappers.
2. **Attack Post-Edit Token Burn & Code Duplication (`v0.4`):** Pairing FlowPlan-style CFG/DFG delta verification with append-only cache-safe packing, `find-reusable` clone prevention, and `context-lint` directly solves the largest measured 2026 agent failure modes.
3. **Own Verification & Multi-Agent State (`v0.5`–`v0.6`):** As teams hit the human review wall and run 3–10 parallel coding agents per repo, `review-proof` PR bundles, symbol-level OCC read-dependency leases, and 4-tier CVE reachability shift Tarkik from a code search helper into core infrastructure for trustworthy agentic engineering.
