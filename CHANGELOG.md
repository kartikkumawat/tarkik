# Changelog

All notable changes to **Tarkik Engine** are documented in this file.

## [Unreleased]

### Added
- **P0 — Complete Programming Language Intelligence (`#30`):**
  - **PR #31 (`P0.2`):** Canonical construct catalogue (`capability/constructs.toml`, `capability/construct_support.toml`) and verification policy docs.
  - **PR #38 (consolidated `#32–#38`):** Multi-language `oop.rs`, `taint.rs`, `DeclarationFlags`, `ScopeKind::{Namespace, Package, Closure}`, `for await` CFG support, `SEC-01..09` rules, and the test-only `conformance_harness.rs` with CI Markdown/JSON artifact uploads.
  - **PR #39:** Split loop taxonomy (`loop.while`, `loop.do_while`, `loop.async_iteration`, `loop.generator_iteration`), unified `LOOP-*` test IDs, and mandatory `[[required_test_suites]]` enforcement.
  - **PR #40 (`P0.3/P0.5`):** Shared zero-allocation `detect_declaration_flags()` across `cst_walker.rs` and legacy `parser.rs` (parity verified) plus Go `const_spec` flag wiring.
  - **PR #42 (`P0.5`):** Go implicit interface inference with strict value- vs. pointer-receiver method sets, `ProcessedFileReport::oop_relations` wired into both full and incremental ingestion pipelines, and `GraphEdge::source_line` resolution into `SoaCsrGraph`.
  - **PR #43 (`P0.6`):** Lazy interprocedural and cross-file DFG (`tarkik-semantic/src/interproc_dfg.rs`) with `param_to_return` summaries, cross-file import/alias resolution, local shadowing guards, cycle-safe taint propagation, and six-language conformance suite (`conformance_interproc_dfg.rs`).
  - **PR #44 (`P0.7`):** Lazy AST/DFG-backed taint security rules (`tarkik-analyzer/src/taint_security.rs`) connecting `SEC-01`, `SEC-02a`, `SEC-02b`, `SEC-05`, `SEC-06`, and `SEC-08` with automatic sanitizer barriers and six-language positive/negative/cross-file matrix (`taint_security_matrix.rs`).
  - **PR #45 (`P0.8`):** TypeScript `abstract_method_signature` indexing (`NodeCategory::Method` + `DeclarationFlags::ABSTRACT`) and executable construct/grammar-node-inventory suite (`conformance_p08_constructs.rs`).
- **P2 — Framework & Config Intelligence:**
  - Lightweight Vite / Rolldown entry discovery (`vite.config.*` `input:` / `entry:`, gated on `"vite"` in `package.json`, no Node.js required).
  - Static `import("./...")` & `React.lazy(() => import("./..."))` reachability edges in `dead_code.rs`.
  - User-defined `.tarkik/dead_code.toml` (`entrypoints`, `ignore_symbols`, `ignore_paths`).
  - Anonymous `export default` function/arrow component indexing in `cst_walker.rs`.
- `.github/release.yml`: Categorized GitHub release notes mapped to PR labels (`Breaking Changes`, `Features`, `Bug Fixes`, `Languages & Grammars`, `Performance`, `Security`, `Documentation & Community`, `Maintenance & CI`).
- `.github/dependabot.yml`: Weekly grouped dependency updates for `cargo`, `github-actions`, and `pip` (`crates/tarkik-python`).
- `ROADMAP.md`, `FAQ.md`, `MAINTAINERS.md`, and `docs/i18n/LOCALIZATION.md`.
- Full-parity multilingual READMEs in `docs/i18n/` (`zh-CN`, `es`, `hi`, `ar`, `pt-BR`, `fr`, `ja`) alongside English `README.md`, with Discussions badge and unified switcher.
- `.github/PULL_REQUEST_TEMPLATE/` category templates (`bug_fix.md`, `feature.md`, `language_support.md`).

### Fixed
- **PR #42:** Replaced `O(N²)` `node.child(i)` reverse loop in `extract_oop_relations()` with strictly `O(N)` zero-allocation `tree_sitter::TreeCursor` traversal (fixing 20–60 min hangs on 11.5 MiB / 1.15M-comment ASTs; `chi` dropped from `24m2s` → `15s`).
- **PR #42:** Optimized the thin `tarkik-cli` frontend for size (`[profile.release.package.tarkik-cli] opt-level = "s"`), keeping all core engine crates at `opt-level = 3` and bringing stripped Linux `target/release/tarkik` to `~10.03 MB` (**~450+ KiB under** the 10 MiB cap).
- **PR #38:** Fixed Rust/Python loop back-edges in `cfg.rs` emitting `Sequential` instead of `CfgEdgeKind::LoopBack`.

### CI & Release Automation
- `.github/workflows/release.yml`: Added `discussions: write` and `discussion_category_name: "Announcements"` so every release automatically posts its notes to GitHub Discussions → Announcements.

## [0.3.12] - 2026-12-31

### Added
- **P1.1 — Structural clone detection for JS, TS, TSX, and Go** (`#15`): Passes caller `&LanguageRegistry` into `clone_gate.rs` (explicit `Err` for unavailable grammars), preserves `CloneLang::Rust = 0` and `Python = 1`, bumps `CLONE_SCHEMA_VERSION` `1 → 2` with v1 rejection / v2 round-trip tests, and adds receiver-qualified Go method identity.
- **P1.2 — Semantic `details` for JS, TS, TSX, and Go** (`#14`): Control flow (`BranchKind::Defer`, `BranchKind::GoRoutine`), call-site/argument extraction, distinct `ComponentCallSiteRecord` for JSX components, and honest Go parameter representation (no fabricated defaults; variadic marked optional).
- **P0 — React HOC component indexing** (`#17`): Indexes `memo`, `React.memo`, `forwardRef`, `React.forwardRef`, and nested `memo(forwardRef(...))` components in `cst_walker.rs`.
- **Capability Registry:** Promoted `clone_detection` and `details` for JS, TS, TSX, and Go to `supported` / `unit_verified` in `capability/support.toml`.

### Fixed
- **P1.3 — Scope-qualified 3-tier dead-code exemptions** (`#16`): Replaced broad bare-name `global_exempt_names` with `resolved_ids`, `module_scoped` `(normalized_path, symbol_name)`, and narrow fallbacks (`css_keyframe_names` for `.css`, Rust `pub use`, Python `__all__`), eliminating cross-file name-collision false negatives.

### Verified / Closed Issues
- Closed `#10`, `#11`, and `#12` after contributor confirmation in `v0.3.11` (`Browser`, `Checklist`, and `useEndPoint` all confirmed as true positives).

## [0.3.11] - 2026-12-30

### Added
- Wired `JsPathAliasConfig::resolve_module_specifier()` into `tarkik-semantic/src/pipeline.rs` so all ECMAScript imports (named, default, namespace, `#imports`, conditional `exports`, `@/`/`~/`/`baseUrl`, extension substitution) normalize before Phase 3.2 reference resolution.

### Fixed
- Filtered double-`&#` JSX attribute `ERROR` recovery in `tree-sitter-javascript` 0.23 (`cst_walker.rs`), reducing the minimal password `pattern` repro from `3 → 0` syntax errors while keeping real typos like `} finaly {` reported.

## [0.3.10] - 2026-12-30

### Added
- **PR #13 — Native JS/TS Module Resolution & Smart Dead-Code Analysis:**
  - `tarkik-semantic/src/js_paths.rs`: Zero-dependency `tsconfig.json` / `jsconfig.json` (JSONC, `extends` cycles & diagnostics, `baseUrl`, `paths`), `package.json` `#imports` & conditional `exports`, `moduleResolution` (`bundler`, `node16`, `nodenext`), extension substitution (`.js` → `.ts`/`.tsx`/`.d.ts`), cross-platform Windows/UNC/root path checks, and structured `ModuleResolution`.
  - Next.js convention entrypoint and exported route/page/layout root seeding (gated on `"next"` in `package.json`).
  - `DeadCodeFinding.why` evidence strings, `unresolved_reference_count`, and `DeadCodeReport.{confirmed_count, inferred_count}`.

### Fixed
- `review-proof HEAD` now computes real per-file `symbol_count` in `review_pack.rs` instead of hardcoding `0` (`#12`).
- Filtered bare `&` / `&#` in JSX text/attributes and comma-separated CSS `@keyframes` selectors (`0%, 100%`), cutting syntax error FPs from `11 → 3` (`#12`).

## [0.3.9] - 2026-12-30

### Fixed
- Initialized `external_references: 0` in remaining `tarkik-impact` test helpers.
- Shipped alongside `v0.3.8` fixes for JS/TS default/named exports, renamed default imports (`#11`), deterministic `SymbolNameIndex`, and external bare-package reference splitting.

## [0.3.0 – 0.3.8] - 2026-12-26 – 2026-12-30

### Highlights
- On-demand signed dynamic grammar add-ons (`typescript`, `tsx`, `javascript`, `go`) with `tarkik lang install/activate/deactivate` and `tarkik-mcp` dynamic grammar support (`v0.3.1`–`v0.3.3`).
- Multi-language CFG & scope-aware DFG extraction for TypeScript, TSX, JavaScript/JSX, and Go (`v0.3.5`).
- Canonical Capability Registry (`capability/*.toml`) and strict CI auditor.
- Cross-file CSS `animation` / `animation-name` reference tracing and JS/TS/TSX arrow-function component indexing (`v0.3.6`, closed `#9`).
- `tarkik-ui` ↔ `tarkik-explorer` alias, GitHub SEO & `llms.txt`, and `docs/guides/supported_languages.md`.

### Earlier Unreleased (pre-0.3.0)

### Fixed
- `tarkik-core`: Replaced `thread::sleep(500ms)` polling in `SystemProfiler` with `Condvar::wait_timeout_while` for instant shutdown and guaranteed final resource sample on fast (`<5s`) runs.
- `tarkik-analyzer`: Eliminated `SQL-02` false positives on Python docstrings (`expression_statement > string`) and English prose by requiring strict `DELETE FROM <table>` / `UPDATE <table> SET` syntax.
- `tarkik-e2e`: Read `[workspace.package].version` dynamically in `tier1_feature_coverage` instead of hardcoding version strings.

### CI & Testing
- Added `real-world-repos` benchmark job in `.github/workflows/hard-tests.yml` (`fastapi`, `tokio`, `vite`, `django`) with `--profile`, `profile-report`, `MIMALLOC_SHOW_STATS=1`, `tarkik impact`, and exact `file:line` audit logging.
- Expanded `hard-tests.yml` with `scip`/`protobuf` dependency isolation checks, `tarkik-core --features verify` unit tests, and `tarkik-analyzer`/`tarkik-impact`/`tarkik-mcp`/`tarkik-scip` in `release-stress`.
- Added [docs/releasing.md](docs/releasing.md) documenting Conventional Commits, changelog maintenance, and the release checklist.

## [0.2.0] - 2026-12-04

### Highlights
- **Zero-Trust Local MCP Posture (v2.1):**
  - Hardened path-jail defenses across all 4 MCP context tools (`get_source_code`, `build_context`, `get_file_context`, `get_function_context`): pre-filesystem UNC/device path rejection (`\\`, `//`, `\\?\`, `\\.\`), dual logical/canonical denylists, and Windows trailing dot/space/NTFS ADS protections.
  - Added per-request OS-entropy delimiter nonces, invisible Unicode smuggling character stripping, and `SecretRedactor` output sanitization.
  - Added read-only `audit.jsonl` mutex-safe logging with stderr fallback, `--print-manifest-hash`, and CI offline dependency isolation gates for `tarkik-mcp`.
- **Schema-Aware Static SQL Analyzer, Trace Diagnostics & Spec Gate (v2.2):**
  - Implemented `tarkik-analyzer` schema-aware SQL diagnostics (natural-numeric migration sorting, two-pass DDL replay, CTE exclusion, 1-hop `SQL-03`, and SARGability `SQL-04`).
  - Added `tarkik diagnose-trace` (streaming profiler/SQL plan diagnosis with UTF-16 BOM support and 64 MiB single-document cap) and `tarkik check-spec` (`.tarkik/spec.toml` boundary & acceptance-check attestation via SQLite and shared `compute_workspace_diff_hash()`).
  - Wired `verify_diff` in `tarkik-mcp` to enforce `.tarkik/spec.toml` boundaries and attested check runs.
- **Hybrid Dispatch Provenance & Optional SCIP Plugin (v2.3):**
  - Added `EdgeProvenance` (`Syntax`, `Compiler`, `RuntimeObserved`), 2-bit provenance encoding in `PackedEdgeMeta`, `DERIVED_SNAPSHOT_VERSION` bump, and transactional `import_compiler_edges` with `scip_file_hashes` in `tarkik-storage`.
  - Surfaced `DYNAMIC_UNKNOWN` blind-spot warnings in `verify_diff`.
  - Added optional `tarkik-scip` plugin crate (`scip 0.10.0` + `protobuf 3.7.2`) supporting UTF-8/UTF-16/UTF-32 SCIP coordinates, POSIX-to-Windows path normalization, BLAKE3 staleness checks, and release packaging while keeping `tarkik-cli` and `tarkik-semantic` completely free of `scip`/`protobuf`.
- **Interactive Explorer & Wire Tracing (v3):**
  - Added standalone `tarkik-explorer` binary with read-only/in-memory default, zero-idle-wakeup file watcher, Canvas2D/SVG workflow rendering, wire tracing, edge inspector, and Markdown export escaping fixes.
- **Performance, Security & Packaging:**
  - Implemented v4.1 storage/graph modernization: `SoaCsrGraph` POD slabs, SQLite FTS5, 256 MiB storage quota & eviction, `zstd`/`lz4_flex` compression, and bounded telemetry/profiler.
  - Upgraded `pyo3` to `0.29.3` (CPython 3.10–3.13 / PEP 703), `tantivy` to `0.27.0`, and `zip` to `9.9.0` (LFH/CDH reconciliation).
  - Consolidated `tarkik-cli` core binary with 5-step self-installer/updater, Minisign verification, GitHub Artifact Attestations, and least-privilege GitHub Actions workflow permissions.

## [0.1.0]
- Initial Tarkik Engine workspace release (core, filesystem, language, parser, semantic, graph, storage, incremental, context, impact, analyzer, explorer, python, cli, mcp).
