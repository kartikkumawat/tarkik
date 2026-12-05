# Changelog

All notable changes to **Tarkik Engine** are documented in this file.

## [Unreleased]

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
