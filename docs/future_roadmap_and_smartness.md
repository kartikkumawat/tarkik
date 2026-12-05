# Tarkik Engine — Future Advancement & Smartness Roadmap

Expanding Tarkik Engine past `v0.2.0` into a next-generation code intelligence layer requires shifting from SQLite-centric indexing to a **hybrid zero-copy graph + token-budgeted context & verification engine** built for both human engineers and multi-turn AI agents.

Recent 2025–2026 empirical studies and engineering benchmarks show that the bottleneck in AI-assisted software engineering has shifted away from code generation speed toward **verification, context integrity, maintainability debt, and multi-agent coordination**.

---

## 1. Next-Gen Speed & Memory Architecture (`v0.3`)

In `v0.2.0`, `django` (2,941 files, 532k LOC, 44k symbols, 99k edges) scans in `3.57s` total (`1.60s` Phases 1–4 + `1.97s` Phase 5 SQLite WAL) at `315.3 MiB` peak RSS.
- **`v0.3` Phase 5 Target:** Replace SQLite hot-path writes with `graph.slab` + `mmap` search segments to cut Phase 5 from `1.97s` to **`<150ms`**, bringing `django` cold scans to **`<1.75s`** (`1.60s` + `<0.15s`) and peak RSS **`<120 MiB`**.
- **Follow-on `<1.0s` Cold-Scan Target:** Requires shaving `~0.75s` from Phases 1–4 via zero-allocation Tree-sitter cursor reuse, single-pass symbol/edge extraction, and arena interning during parsing.

### Core Storage & Pipeline Upgrades
- **Split Hot Graph (`mmap` Slab) vs. Cold Metadata (SQLite):**
  Keep SQLite exclusively as an optional cold store/export target for queryable metadata, `co_changes` history, and audit caches, while serializing `SoaCsrGraph` (dense integer IDs and bidirectional CSR edges) directly to a page-aligned, zero-copy binary slab.
- **Eliminate SQLite FTS5 From the Hot Path (`mmap` FST + Trigram + BM25 Segments):**
  Write immutable memory-mapped search segments beside the graph slab combining dense integer IDs, string pools, and prebuilt **FST (Finite State Transducer) + trigram + BM25** indexes — eliminating SQLite B-tree page-write overhead on cold scans.
- **`SIGBUS`-Safe & Windows-Safe Base + Delta (LSM-Style) Layout:**
  Because CSR arrays and FSTs are immutable flat structures, mutating one file cannot mutate a live `mmap` in place without risking `SIGBUS` or full rewrites, and overwriting/unlinking a live `mmap` on Windows raises `ERROR_SHARING_VIOLATION` / `ERROR_USER_MAPPED_FILE`:
  - Publish immutable versioned base segments (`graph.<rev>.slab` + `search.<rev>.fst`) via atomic `write-temp → fsync → rename` with header magic + BLAKE3 checksum verification, referenced by a tiny atomic `CURRENT` pointer file (`<rev>` + header hash) with lazy GC of old `<rev>` files once no reader holds them.
  - Overlay a small append-only `delta.log` in memory for dirty files (`<150ms` updates), filtering base reverse CSR edges through `!stale_sources.contains(...)` and base `search.<rev>.fst` hits through `!stale_files.contains(hit.file_id)` unioned with the in-memory delta index; compact `base + delta` only when dirty files exceed a threshold (e.g., `>5%` of files or `>200` files).
- **Arena String Interning & Dense `u32` IDs:**
  Replace heap-allocated `String` paths, qualified names, and symbol kinds in worker threads with thread-local bump arenas (`bumpalo`) flushed into a global deduplicated byte table (`FileId(u32)`, `SymbolId(u32)`). Eliminating millions of short-lived heap allocations directly attacks the `1.1k` `mimalloc` arena purges and `471 MiB` churn observed on `django`.
- **Two-Stage Dirty Filtering (`stat` Fast-Path + Content-Addressed Cache):**
  Short-circuit unchanged files using `(dev, ino, mtime_ns, byte_len)` on Unix and `(mtime_ns, ctime_ns, byte_len)` (or file-index fallback) on Windows before running BLAKE3 hashing. Key extracted file-level symbol/edge summaries by `BLAKE3(file_bytes)` in a shared local cache (`.git/tarkik-blobs` or user cache) so branch switches and `git worktree` checkouts reuse already-parsed blobs with zero re-parsing.
- **Roaring Bitmaps for Graph Traversals:**
  Replace `HashSet<u64>` allocations inside `impact`, `verify_diff`, and SCC traversals with `RoaringBitmap` bitsets (`blast_radius ∩ test_nodes`, `changed_nodes ∩ security_sinks`) in microseconds.
- **Streaming Bounded-Channel Pipeline:**
  Replace collect-then-flush worker phases with a backpressured ring buffer (`crossbeam-channel` bounded to `2 × num_cpus` batches) so worker parse memory stays flat regardless of repository size.

---

## 2. AI Compact Context, FlowPlan & Token Economics (`v0.3`–`v0.5`)

Achieving **70–90% token reduction** without hurting resolution rates requires solving *both* pre-edit retrieval economics and post-edit thrashing.

- **Thin Progressive-Disclosure MCP + Compound Query Mode (`v0.3`):**
  Apideck (Mar 2026) measured `143k` of `200k` tokens injected by 3 standard MCP servers (GitHub, Slack, Sentry; ~40 tools), while lighter 3-server setups in community measurements start around `55k` tokens. Scalekit (Mar 2026) measured `4x–32x` token overhead on GitHub's 43-tool MCP vs. `gh` CLI equivalents (note: Scalekit's `28%` failure rate stemmed from remote TCP timeouts, which do not apply to local stdio Tarkik, and deferred tool search recovers `~90%` of schema cost). Rather than exposing 25–40 fine-grained tools, ship **3 high-leverage primitives** (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) backed by a compact batched query DSL so an agent retrieves graph traversal, skeletons, and impact proofs in one round-trip.
- **Multi-LOD Budgeted Graph Packing (`tarkik pack --budget 1000`, `v0.4`):**
  Rank nodes around a task target using Personalized PageRank weighted by `EdgeProvenance` and git `co_changes`, then emit a minimal upfront skeleton/symbol map (`~500–1,000` tokens by default) across distance-decaying detail tiers, leaving full body loading to tail-appended `tarkik expand` calls on demand:
  - **Hop 0 (Edit Targets):** Minimal target anchors (or full body only on explicit `expand` / single-target focus) with short line-hash anchors for safe `edit_lines` patching.
  - **Hop 1 (Direct Callers, Callees, Interfaces):** AST skeletons — signatures, decorators, struct/class fields, type constraints, and docstrings with bodies collapsed to `/* ... 38 lines, 3 calls: [validate, save, emit] */`.
  - **Hop 2+ (Boundary Context):** Single-line symbol signatures and provenance tags only.
- **Cache-Price-Aware Append-Only Packing (`v0.4`):**
  *Context Has a Price* (`arXiv:2611.22238`, Nov 2026) showed upfront retrieval raised total API cost by `33–42%` at `c = 0.1` cached pricing (whereas on-demand appended retrieval lifted function `Acc@10` by `14–20` points), and mutating/compacting earlier turns invalidates KV prefixes (turning `19–36%` uncached masking savings into a `38–116%` net cost increase at `c = 0.1`). Meanwhile, *AgentDiet* (`arXiv:2509.23586`, FSE 2026) achieved `39.9%–59.7%` uncached input token reduction using an auxiliary LLM. To preserve both prefix caching and Tarkik's offline-first guarantee:
  - **Cached endpoints (`cached_ratio <= 0.25x`):** Run strictly append-only (`[REPO_INVARIANTS (Frozen)] → [SHARED_TYPES (Frozen)] → [HOP_1_SKELETONS] → [TAIL: tarkik_expand & WORKING_DIFF]`) until a task boundary or context-rot threshold (`~60k–80k` tokens), then perform a single epoch compaction.
  - **Uncached / low-discount endpoints:** Enable **deterministic, zero-LLM rule-based observation pruning** (collapsing superseded file reads, duplicate stack traces, and resolved test logs without calling any external LLM).
- **Intra-Procedural CFG (`v0.4`) → Intra-Procedural DFG (`v0.5`) Plan-and-Verify (`tarkik flow`):**
  *FlowPlan* (`arXiv:2611.13241`, Nov 2026) found `~2/3` of baseline tokens on SWE-bench Pro (Haiku 4.5) are burned *after* the first substantive edit, and CFG/DFG plan verification cut usage to `0.46–0.47x` on Haiku 4.5 (with smaller gains on shorter-trajectory tasks like SecBench; statistically significant in 5 of 6 settings).
  - **`v0.4` Scope:** Lazy intra-procedural **CFG-only** extraction (branches, loops, guards, early returns, exception edges) for Python, Rust, and TS/JS + `verify_plan` in `verify_diff` to validate structural edit intent mechanically.
  - **`v0.5` Scope:** Intra-procedural **DFG** def-use tracking within function bodies (plus `tarkik-scip` where available); cross-construct resolution across macros, async state machines, and dynamic Python attributes remains explicitly out of CST-only scope.
- **Handle-Based Lazy Expansion, Shared-Type Hoisting & Semantic Diffs:**
  - Compact columnar/alias wire format (`@f14` for file path, `@s209` for symbol) with `tarkik expand @s209` handles.
  - Hoist shared DTOs/models/traits once into `[TYPES]`.
  - `tarkik diff --semantic` strips formatting-only churn and emits structural deltas (`~sig`, `+branch`, `!removed_guard`, `~sql_query`).
  - **Negative Context Pruning:** Emit a 2-line excluded-subtree manifest (`vendor`, snapshots, generated bindings) so agents don't waste turns searching excluded paths.

---

## 3. Solving 2025–2026 Real-World Engineering Blind Spots

### The Review, Quality & Comprehension Crisis (`tarkik review-proof`, `v0.5`)
- **Empirical Evidence:**
  - *Review Bottleneck:* Fiona Chen & James Stratton's observational working paper (Aug 2026 version across `~700` firms via Jellyfish, 2021–Mar 2026) found `+30%` LOC, `+23%` PRs, `+49%` PR merge times (`+3.45` days), and changes-requested rates rising from `13%` to `~25%`; their Nov 2026 revision (`655` firms, `720,542` workers, Jan 2021–Aug 2026) measured `+1.99` days overall submission-to-merge and `+4.00` days on commented PRs (`+1.67` wait + `+2.33` review).
  - *Defect Density:* CodeRabbit's Dec 2025 analysis of `470` open-source pull requests measured `~1.7x` more issues per PR in AI-co-authored PRs (`10.83` vs. `6.45` issues/PR).
  - *Developer Slowdown & Comprehension:* METR's 2025 RCT (`16` devs, `246` tasks) measured a `19%` task-time slowdown for experienced developers on familiar 1M+ LOC repos; Anthropic's Jan 2026 *How AI Impacts Skill Formation* study measured a `17`-point drop (`50%` vs. `67%`) on comprehension tests.
- **Tarkik Solution:** Upgrade `verify_diff` into a deterministic PR evidence bundle (`tarkik review-proof`) attaching blast-radius risk scores, behavioral/CFG deltas, invariant proof status, and reviewer-triage priority to every PR so human scrutiny concentrates on high-risk architectural boundaries.

### "Duplicative Reinvention" & Collapsing Code Reuse (`tarkik find-reusable` + Clone Gate, `v0.4`)
- **Problem:** GitClear's *The Maintainability Gap* (2026, `623M` changes) documented 5+ line duplicated blocks surging `+81%` (`40.3 → 73.0` per million changed lines), refactoring ("moved" lines) falling from `21%` (2022) to `3.8%` (2026 YTD), and function connectivity dropping `35%` (`343 → 223` per 1k lines).
- **Tarkik Solution:** Index structural AST-fingerprints / MinHash signatures in the slab (`tarkik find-reusable`) so agents query existing utilities before writing new ones. To avoid false positives on boilerplate (`serde`/trait impls, test setup, FastAPI headers), trigger the `verify_diff` Clone Gate only at **`≥40–60` normalized AST nodes** (excluding test files and macro idioms) **and** when paired with near-zero graph connectivity.

### Multi-Agent Concurrency & Semantic Merge Conflicts (`Stateless Symbol OCC`, `v0.5`)
- **Problem:** Isolated `git worktree` runs fail at integration time when Agent A renames a symbol while Agent B adds callers to the old name (*STORM*, `arXiv:2605.20563`, May 2026: `82.5%` macro / `46.2%` weighted on Commit0-Lite vs. `63.8%` / `24.6%` for `GitWorktree`; *CAID*, `arXiv:2603.21489`, Mar 2026).
- **Tarkik Solution:** Implement OCC as **stateless hash preconditions** (`expected_symbol_hashes` checked against current BLAKE3 hashes in `SoaCsrGraph` at `edit_lines` / `tarkik_verify` time) rather than stateful lock/lease files that leak when agents crash or miss raw shell edits.

### Context Rot & Drift in `AGENTS.md` / `CLAUDE.md` (`tarkik context-lint`, `v0.4`)
- **Problem:** LLM accuracy degrades past 50K–150K tokens, while dos Santos et al. (SCAM 2026, `arXiv:2606.15828`, 100 OSS repos) found `62%` Lint Leakage, `42%` Context Bloat (`>=200` lines), `35%` Skill Leakage, `28%` Conflicting Instructions, and `16%` Blind References (unexplained external doc pointers, detected via an LLM classifier at `87%` precision).
- **Tarkik Solution:** Parse `AGENTS.md`, `CLAUDE.md`, and `.cursorrules` during indexing so deterministic `tarkik context-lint` directly checks **Context Bloat (`>=200` lines)**, **Init Fossilization** (`1`-commit git check), **stale/broken path-symbol references** via `SoaCsrGraph`, and config/linter overlap — reserving an optional LLM pass only for semantic Skill Leakage and unexplained Blind References — and serve path-scoped rules on demand.

### Slopsquatting & Hallucinated Dependencies (`Offline + Optional --online Guard`, `v0.3`)
- **Problem:** USENIX Security 2025 (*We Have a Package for You!*, `576k` samples across early-2024 models) found `19.7%` hallucinated packages (`5.2%` commercial vs. `21.7%` open-source) with `43%` repeating deterministically; the vector remains active in 2026 (e.g., `react-codeshift` conflating `jscodeshift` + `react-codemod` across `237` GitHub repos in Jan 2026). Because LLM-invented names often sit 5–15 Levenshtein edits from real packages, 1–2 edit typosquat filters miss them.
- **Tarkik Solution (Two Modes):**
  - **Offline Default (`verify_diff`):** Fail-closed against the repo's verified lockfile/org allowlist (blocking autonomous agents from silently adding unpinned deps) plus **token-level stem-conflation detection** (splitting hyphen/underscore stems across a bundled top-N package corpus, e.g., `react-` + `-codeshift`).
  - **Optional `--online` CI Gate:** Query registry metadata for newly added packages (flagging freshly registered `<30–90` days old, low weekly downloads `<1,000`, and single-version/placeholder-description packages).

### Predictive Test Slicing (`tarkik impact --tests`, `v0.4`)
- **Problem:** Full test suites (10–40 min) break tight edit → verify loops.
- **Tarkik Solution:** Combine reverse `SoaCsrGraph` edges, ingested `RuntimeObserved` coverage edges, and `co_changes` test couplings to emit a ready-to-run filter (`pytest -k ...`, `cargo test ...`, `vitest run ...`) targeting the minimal high-confidence test set. Tag sliced test outputs explicitly as `TRACE_BACKED` vs. `STATIC_ONLY_PARTIAL` (falling back to package/module-level tests when `RuntimeObserved` traces are absent) so agents never treat a partial slice as full-confidence coverage.

### Generated-Code, Config/Flag & Cross-Stack Schema Guardrails (`v0.5`)
- **Generated-Code Awareness:** Tag `@generated` / `DO NOT EDIT` files as `GeneratedArtifact` linked via `GENERATED_FROM` edges to `.proto` / `.graphql` / `.yaml` sources so `tarkik impact` and `.tarkik/spec.toml` redirect edits upstream.
- **Config, Env-Var & Feature-Flag Blast Radius:** Extract `std::env::var`, `os.environ`, `process.env`, and flag SDK calls as `ConfigKey` nodes to catch undocumented env vars, dead flags, and flag-to-endpoint impact.
- **Schema & Migration Breakage Linking:** Connect SQL DDL / Alembic / Django / Prisma `SchemaColumn` nodes to ORM models and `CALLS_HTTP` contracts to catch cross-stack field/column renames in `verify_diff`.
- **Dead-Code SCC Archaeology:** Flag zero-fan-in strongly connected components disconnected from entrypoints, routers, CLI registries, and `RuntimeObserved` traces.

### 4-Tier Internet-Exposure CVE Reachability & Upgrade Impact (`v0.6`)
- **Problem:** With >48,000 CVEs published in 2025 (up from >40,000 in 2024) and <10% exploitable in practice (Endor Labs 2026), basic call-graph reachability lacks entrypoint exposure context and upgrade-breaking checks, while eager third-party indexing blows past `<120 MiB` RSS.
- **Tarkik Solution:** Use **on-demand advisory-scoped indexing** — parse only third-party packages sitting on the lockfile path of an active CVE — to tag CVEs across four deterministic tiers (`INTERNET_REACHABLE`, `INTERNAL_REACHABLE`, `PHANTOM_UNDECLARED`, `UNREACHABLE`) and surface breaking-signature deltas for candidate patch versions.

---

## 4. Phased Rollout & Impact Matrix

| Upgrade | Primary Bottleneck / Study Addressed | Target Metric (`django` 532k LOC / Agent Loops) | Phase |
|---|---|---|---|
| **Base+Delta `graph.slab` + `mmap` FST/Trigram/BM25** | SQLite WAL + FTS5 write overhead (`1.97s` Phase 5) | Phase 5 under `150ms`; cold scan `<1.75s` (`<1.0s` w/ Phase 1–4 cuts) | `v0.3` |
| **Arena Interning + Bounded Streaming** | Peak RSS (`315 MiB`) & `1.1k` `mimalloc` purges | Peak RSS under `120 MiB`; flat scaling on 1M+ LOC | `v0.3` |
| **BLAKE3 Blob Cache + `stat` Fast-Path** | Branch-switch & worktree re-index stalls | Incremental branch switch under `150ms` | `v0.3` |
| **Thin 3-Tool MCP + Compound Query DSL** | 143k Apideck / 55k MCP schema bloat; 4–32x token penalty | ~70–80% schema drop vs. 14-tool legacy; 1-call compound retrieval | `v0.3` |
| **Offline Lockfile + Stem-Conflation / `--online` Guard** | 19.7% hallucinated deps; 43% repeatable (USENIX '25) | Zero unverified deps; `<30–90d` / `<1k dl` online flag | `v0.3` |
| **Intra-Procedural CFG Plan-and-Verify (`tarkik flow`)** | ~2/3 of agent tokens burned post-edit (FlowPlan '26) | ~50% fewer post-edit tokens & repair turns (`v0.5` adds intra-proc DFG) | `v0.4` |
| **Multi-LOD (`--budget 1000`) + Cache-Aware Packing** | Upfront retrieval +33–42% cost; cache-invalidation penalty | Minimal skeleton pack + tail `expand`; 85–95% prefix cache hits | `v0.4` |
| **Pre-Write Reuse & Clone Gate (`find-reusable`)** | +81% block duplication; -35% connectivity (GitClear '26) | `≥40–60` AST-node MinHash reuse + low-connectivity gate | `v0.4` |
| **Context-Drift Linter (`tarkik context-lint`)** | 42% Bloat, Init Fossilization, stale paths (`arXiv:2606.15828`) | Deterministic bloat/broken-ref checks; on-demand scoped rules | `v0.4` |
| **Predictive Test Slicing (`tarkik impact --tests`)** | 10–40 min full-suite agent verify loops | 80–95% reduction in local verification runtime | `v0.4` |
| **PR Evidence & Risk Triage (`review-proof`)** | +49% / +1.99–4.00d merge delay, ~2x changes req., 1.7x issues | Deterministic risk/invariant bundle per PR | `v0.5` |
| **Stateless Symbol OCC Hash Preconditions** | Worktree semantic merge conflicts (STORM, CAID '26) | Reject stale upstream edits at `edit_lines` / `verify_diff` | `v0.5` |
| **Generated-Code, Config/Flag & Schema Graph** | Wrong-file patches, config drift & cross-stack breaks | Zero generated-file patches in `.tarkik/spec.toml` | `v0.5` |
| **On-Demand 4-Tier CVE Exposure + Upgrade Impact** | >48k CVEs/yr; <10% exploitable (Endor Labs '26) | 60–80% reduction in non-actionable CVE noise | `v0.6` |

---

## 5. Highest-Leverage Sequencing

1. **Win the Storage & Retrieval Hot Path (`v0.3`):** Replacing SQLite FTS5 with Base+Delta `graph.slab` + `mmap` FST/trigram/BM25 segments, shipping a 3-tool progressive-disclosure MCP server, and adding the offline lockfile + stem-conflation guard immediately differentiates Tarkik from both heavy SQLite indexers and token-bloated MCP wrappers.
2. **Attack Post-Edit Token Burn & Code Duplication (`v0.4`):** Pairing FlowPlan-style intra-procedural CFG delta verification with minimal-upfront (`--budget 1000`) cache-price-aware append-only packing, `≥40–60`-node `find-reusable` clone prevention, and deterministic `context-lint` directly solves the largest measured 2026 agent failure modes.
3. **Own Verification & Multi-Agent State (`v0.5`–`v0.6`):** As teams hit the human review wall and run 3–10 parallel coding agents per repo, `review-proof` PR bundles, stateless symbol OCC preconditions, intra-procedural DFG verification, and on-demand 4-tier CVE reachability shift Tarkik from a code search helper into core infrastructure for trustworthy agentic engineering.

---

## 6. `v0.3` Crate-by-Crate Execution Plan & Implementation Traps

Before cutting `v0.3` PRs, five crate-level implementation traps must be guarded against:

1. **`tantivy::IndexWriter` RSS Spike (`<120 MiB` Budget):**
   - *Trap:* Running `tantivy::IndexWriter` (multi-threaded 15+ MiB/thread arena buffers + background merges) concurrently with Tree-sitter parse workers and `SoaCsrGraph` assembly pushes peak RSS back above `180–220 MiB`.
   - *Fix:* Drop parse arenas first and run `tantivy` sequentially as a tight post-parse pass (`writer_with_num_threads(1, 15_000_000)` + `NoMergePolicy` on cold builds), or reserve `tantivy` for body search while keeping hot symbol/trigram lookup in a lean `fst` + `rkyv` segment.
2. **Reverse-Edge & Search Ghost Entries in Base+Delta Segments:**
   - *Trap:* When edited file `A` stops calling `B::foo` or renames/deletes a symbol, the immutable `graph.<rev>.slab` reverse CSR still holds `A`'s old edge and `search.<rev>.fst` still holds the old symbol until compaction, causing `tarkik-impact`, `verify_diff`, and symbol search to return ghost callers or stale symbols.
   - *Fix:* Filter every base reverse-CSR traversal through `!stale_sources.contains(src_file_or_sym)` union `delta_reverse`, and filter every `search.<rev>.fst` hit through `!stale_files.contains(hit.file_id)` union the in-memory delta symbol index.
3. **`tarkik-mcp` Consolidation Schema Cliff (14 → 3 Tools):**
   - *Trap:* Jamming 14 distinct parameter shapes into 3 deeply nested `oneOf`/`anyOf` JSON schemas lowers tool-call reliability on smaller models and breaks existing clients expecting the 14 legacy tool names.
   - *Fix:* Keep the 3 compact tools (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) flat (simple query string or shallow typed fields — no polymorphic `oneOf` unions), expose `--toolset=compact` alongside `--toolset=legacy` during `v0.3`, and benchmark both token count and first-try tool accuracy before deprecating legacy tools.
4. **Stateless `tarkik-context` Breaks Append-Only Prefix Caching:**
   - *Trap:* If `tarkik pack` is stateless, re-running it on turn 4 re-ranks and shifts the emitted pack, invalidating the KV prefix cache even with deterministic ordering.
   - *Fix (`v0.4`):* Track `emitted_handles` (`@f`/`@s`) and the frozen prefix digest in a lightweight session ledger (passed by caller or keyed by `session_id` in `.tarkik/`) so follow-up turns emit strictly new tail deltas (`tarkik expand`).
5. **Cold-Start Partial Test Slicing (`--tests`) & `context-lint` Naming:**
   - *Trap:* Without ingested `RuntimeObserved` traces, static reverse edges miss indirect test coverage (`pytest` fixtures, `conftest.py`, Django `urlpatterns`, Rust integration tests).
   - *Fix (`v0.4`):* Tag sliced test outputs explicitly as `TRACE_BACKED` vs. `STATIC_ONLY_PARTIAL` (falling back to package/module-level tests when traces are absent) so agents never mistake a partial slice for full-confidence coverage. Keep `context-lint` terminology explicit: static `SoaCsrGraph` checks catch stale/broken path-symbol references, Context Bloat (`>=200` lines), and Init Fossilization, while `arXiv:2606.15828`'s Blind References (unexplained pointers to valid files) belongs strictly to an optional heuristic/LLM check.

### `v0.3` Execution Order & Verification Gates

| Order | Crates | Deliverable | Gate / Proof Before Moving On |
|---:|---|---|---|
| **1** | `tarkik-core`, `tarkik-graph` | Atomic `CURRENT` + `graph.<rev>.slab` + `stale_sources` reverse-edge filter + `delta.log` | `django` graph-slab-only (`--no-fts`) Phase 5 `<150ms`; zero ghost edges on edit-delete-caller test |
| **2** | `tarkik-core`, `tarkik-parser` | Worker `bumpalo` interning + bounded channel + sequential/lean `search.<rev>.fst` (`!stale_files` filter) | Full end-to-end `django` cold scan `<1.75s`, peak RSS `<120 MiB`, branch-switch `<150ms` via BLAKE3 blob cache |
| **3** | `apps/tarkik-mcp` | `--toolset=compact` (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`) + flat compound query DSL | Verified schema token drop + zero regression on existing 14-tool integration tests |
| **4** | `apps/tarkik-mcp`, `tarkik-analyzer` | Offline fail-closed lockfile guard + stem-conflation check in `verify_diff` (with opt-in `--online` CLI gate) | Blocks unpinned `Cargo.toml` / `package.json` / `pyproject.toml` additions offline with zero network calls |

