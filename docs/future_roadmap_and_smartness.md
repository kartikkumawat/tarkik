# Tarkik Engine — Future Advancement & Smartness Roadmap

Expanding Tarkik Engine past `v0.2.0` into a next-generation code intelligence layer requires shifting from SQLite-centric indexing to a **hybrid zero-copy graph + token-budgeted context engine** built for both human engineers and multi-turn AI agents.

---

## 1. Next-Gen Speed & Memory Architecture

Moving beyond Phase 5 batching targets **sub-1.0s cold scans** and **under 120 MiB peak RSS** on `django`-scale repositories (500k+ LOC), while making incremental re-indexing effectively instantaneous.

- **Split Hot Graph (`mmap` Slab) vs. Cold Metadata (SQLite):**
  Keep SQLite exclusively for queryable metadata, `co_changes` history, and audit caches, while serializing `SoaCsrGraph` directly to a page-aligned, zero-copy binary slab (`.tarkik/graph.slab` using `rkyv` or flat `#[repr(C)]` arrays). Bypassing SQLite row encoding for 99k+ edges eliminates the largest Phase 5 bottleneck (`1.97s` on `django`) and makes query startup $O(1)$ via `mmap`.
- **Deferred Index & FTS5 Construction:**
  On cold builds, drop secondary B-tree indexes and disable FTS5 sync triggers during bulk ingestion (`PRAGMA synchronous = OFF`, `temp_store = MEMORY`, single write transaction). Execute `CREATE INDEX` and a single `symbols_fts` rebuild pass once all rows land.
- **Arena String Interning & Dense `u32` IDs:**
  Replace heap-allocated `String` paths, qualified names, and symbol kinds in worker threads with thread-local bump arenas (`bumpalo`) flushed into a global deduplicated byte table (`FileId(u32)`, `SymbolId(u32)`). Eliminating millions of short-lived heap allocations directly attacks the `1.1k` `mimalloc` arena purges and `471 MiB` churn observed on `django`.
- **Two-Stage Dirty Filtering (`stat` Fast-Path + Content-Addressed Cache):**
  Short-circuit unchanged files using `(inode, mtime_ns, byte_len)` before running BLAKE3 hashing. Key extracted file-level symbol/edge summaries by `BLAKE3(file_bytes)` in a shared local cache (`.git/tarkik-blobs` or user cache) so branch switches and `git worktree` checkouts reuse already-parsed blobs with zero re-parsing.
- **Roaring Bitmaps for Graph Traversals:**
  Replace `HashSet<u64>` allocations inside `impact`, `verify_diff`, and SCC traversals with `RoaringBitmap` bitsets. Set operations (`blast_radius ∩ test_nodes`, `changed_nodes ∩ security_sinks`) drop to microseconds with negligible memory overhead.
- **Streaming Bounded-Channel Pipeline:**
  Replace collect-then-flush worker phases with a backpressured ring buffer (`crossbeam-channel` bounded to `2 × num_cpus` batches) so worker parse memory stays flat regardless of repository size.

---

## 2. AI Compact Context & Token Reduction Engine

While *token-efficient* is a core Tarkik principle, achieving **70–90% token reduction** in agent workflows requires treating context assembly as a deterministic compiler pass rather than raw text extraction.

- **Multi-LOD (Level of Detail) Budgeted Graph Packing (`tarkik pack --budget 4000`):**
  Rank nodes around a task target using Personalized PageRank weighted by `EdgeProvenance` and git `co_changes`, then emit code at distance-decaying detail tiers until the exact token budget fills:
  - **Hop 0 (Edit Targets):** Full implementation with short line-hash anchors for safe `edit_lines` patching.
  - **Hop 1 (Direct Callers, Callees, Interfaces):** AST skeletons — signatures, decorators, struct/class fields, type constraints, and docstrings with bodies collapsed to `/* ... 38 lines, 3 calls: [validate, save, emit] */`.
  - **Hop 2+ (Boundary Context):** Single-line symbol signatures and provenance tags only.
- **Prompt-Cache-Stable Ordering:**
  Deterministic serialization ordered from most static to most volatile:
  `[REPO_INVARIANTS] → [SHARED_TYPES] → [HOP_1_SKELETONS] → [HOP_0_BODIES] → [WORKING_DIFF]`
  Keeping the prefix byte-identical across agent turns unlocks **85–95% LLM prompt-cache hit rates**, cutting both latency and API cost.
- **Handle-Based Lazy Expansion & Compact Wire Schema:**
  Replace verbose JSON payloads (repeated keys, absolute file paths, redundant spans) with a compact columnar/alias format (`@f14` for file path, `@s209` for symbol). Return lightweight expansion handles so the agent calls `tarkik expand @s209` only when a collapsed function body is actually needed.
- **Shared-Type Hoisting & Deduplication:**
  When multiple symbols in a context pack reference the same model, DTO, or trait, hoist its definition once into a `[TYPES]` block instead of repeating imports and definitions across snippets.
- **Semantic Diff Compression (`tarkik diff --semantic`):**
  Strip formatting-only churn, import reordering, and whitespace noise before handing diffs to review agents. Emit structural change summaries (`~sig`, `+branch`, `!removed_guard`, `~sql_query`) alongside only the behavior-changing hunks.
- **Negative Context Pruning:**
  Explicitly list excluded high-noise subtrees (`vendor`, snapshots, generated bindings, unrelated tests) in a 2-line manifest so agents do not waste tool calls searching excluded paths.

---

## 3. Solving High-Impact Real-World Engineering Problems

Extending Tarkik's graph and provenance model beyond basic code navigation solves recurring production and CI pain points where existing tools produce noise.

### Reachable CVE & Taint Filtering (Killing Alert Fatigue)
- **Problem:** Lockfile scanners (`cargo audit`, `npm audit`, `pip-audit`) flood teams with hundreds of transitive advisories for functions the codebase never invokes.
- **Tarkik Solution:** Map advisory symbol coordinates (`crate::mod::fn`, package export) onto `SoaCsrGraph` and run reverse reachability to public entrypoints (HTTP routes, CLI mains, FFI exports). Tag each CVE as `REACHABLE_VERIFIED`, `REACHABLE_DYNAMIC`, or `UNREACHABLE` with the exact shortest call chain.

### Predictive Test Slicing (`tarkik impact --tests`)
- **Problem:** Full test suites take 10–40 minutes in large repos, breaking tight AI agent edit → verify feedback loops.
- **Tarkik Solution:** Combine reverse `SoaCsrGraph` edges from modified symbols, `RuntimeObserved` coverage edges ingested from prior runs, and historical `co_changes` test couplings to emit a ready-to-run command filter (`pytest -k ...`, `cargo test ...`, `vitest run ...`) targeting the minimal high-confidence test set.

### Generated-Code Awareness & Edit Guardrails
- **Problem:** Monorepos contain heavy generated artifacts (`*.pb.rs`, OpenAPI clients, GraphQL types, SQL migrations). AI agents routinely waste tokens reading them or mistakenly patch generated files instead of source schemas.
- **Tarkik Solution:** Detect generated headers (`@generated`, `DO NOT EDIT`) and generator manifests during Phase 1, tag nodes as `GeneratedArtifact`, and link them via `GENERATED_FROM` edges to their `.proto` / `.graphql` / `.yaml` source so `tarkik impact` and `.tarkik/spec.toml` automatically redirect edits upstream.

### Config, Env-Var & Feature-Flag Blast Radius
- **Problem:** Silent production regressions frequently stem from undocumented environment variables, config typos, or half-deleted feature flags that type-checkers miss.
- **Tarkik Solution:** Extract `std::env::var`, `os.environ`, `process.env`, and flag SDK calls as virtual `ConfigKey` graph nodes. Expose cross-repo drift (read in code but missing from `.env.example` / Helm charts), dead flags, and every endpoint affected by toggling a specific flag.

### Schema & Migration Breakage Linking
- **Problem:** Renaming a database column or JSON wire field silently breaks raw SQL queries, ORM filters, or frontend consumers across language boundaries.
- **Tarkik Solution:** Parse SQL DDL / Alembic / Django / Prisma schemas into `SchemaColumn` nodes connected to ORM models and `CALLS_HTTP` response contracts, surfacing exact cross-stack breakages inside `verify_diff` before code hits CI.

### Dead-Code & Zombie-Feature Archaeology
- **Problem:** Legacy repositories accumulate thousands of lines of unreachable internal helpers, orphaned endpoints, and stale experiments that bloat both maintenance cost and AI retrieval noise.
- **Tarkik Solution:** Flag zero-fan-in strongly connected components (SCC islands) disconnected from entrypoints, routers, CLI registries, and `RuntimeObserved` traces, ranked by confidence so teams can prune safely.

---

## 4. Target Impact & Phased Rollout Matrix

| Upgrade | Primary Bottleneck Solved | Target Metric (`django` 532k LOC / Agent Loops) | Rollout Phase |
|---|---|---|---|
| **Zero-Copy `graph.slab` + Deferred FTS5** | SQLite WAL Phase 5 latency (`1.97s`) | Phase 5 under `0.35s`; cold scan under `1.2s` | `v0.3` |
| **Arena Interning + Bounded Streaming** | Peak RSS (`315 MiB`) & `mimalloc` purges | Peak RSS under `120 MiB`; flat scaling on 1M+ LOC | `v0.3` |
| **BLAKE3 Blob Cache + `stat` Fast-Path** | Branch-switch & worktree re-index stalls | Incremental branch switch under `150ms` | `v0.3` |
| **Multi-LOD Packer + Cache-Stable Output** | LLM token bloat & cache misses | 70–85% fewer context tokens; 85%+ prefix cache hits | `v0.4` |
| **Predictive Test Slicing (`--tests`)** | Slow agent edit → verify cycles | 80–95% reduction in local verification runtime | `v0.4` |
| **Generated-Code & Config/Flag Graph Nodes** | Wrong-file edits & silent config outages | Zero generated-file patches in `.tarkik/spec.toml` | `v0.5` |
| **Reachable CVE & Schema-Breakage Graph** | Security alert fatigue & cross-stack breaks | 60–80% reduction in non-actionable CVE noise | `v0.5` |
