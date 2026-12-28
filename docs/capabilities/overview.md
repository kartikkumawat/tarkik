# Tarkik Capability Registry Overview

Tarkik separates **what is implemented** from **what is verified** and tracks coverage across **Feature × Language × Extension** without duplicating parser configuration.

- **Authoritative runtime registries:** `crates/tarkik-language/src/supported.rs` and `crates/tarkik-language/src/dynamic.rs`.
- **Canonical coverage metadata:**
  - [`capability/features.toml`](../../capability/features.toml) — All 18 inventoried Tarkik features, entrypoints, modules, dependencies, and required verification levels.
  - [`capability/languages.toml`](../../capability/languages.toml) — All 7 `SupportedLanguage` families plus companion `tsx` grammar variant (`bundled` vs `dynamic`).
  - [`capability/extensions.toml`](../../capability/extensions.toml) — All 19 tracked file extensions including `.d.ts`, `.d.mts`, `.d.cts`, and declarative assets.
  - [`capability/support.toml`](../../capability/support.toml) — Evidence-backed support cells recording `implementation`, `verification`, `test_ids`, `last_verified_commit`, and `limitations`.

## CLI Commands

```bash
tarkik capability validate          # Schema & referential integrity check
tarkik capability audit --strict    # Cross-check against live Rust registries (CI gate)
tarkik capability audit --json      # Machine-readable audit report
tarkik capability matrix            # Markdown Feature x Language matrix
tarkik capability languages         # Delivery mode & grammar crates
tarkik capability extensions        # Extension -> language -> variant -> flow table
```

## Baseline Commit
- `64ecd37863b380f53198f9354cff793bf50b4bcf`

## Known Scope / Follow-Ups
- `clone_detection` (`clone_gate.rs`) is `supported` for Rust/Python and `planned` for JS/TS/TSX/Go.
- `details` (`details.rs`) is `supported` for Rust/Python and `unsupported` for JS/TS/TSX/Go.
- Dynamic-grammar E2E verification (`tarkik lang install` + `flow --dfg` + `tarkik-mcp` on a default binary without `bundled-extra-langs`) is scheduled for Step 3.
- `ast` for JavaScript/JSX is `partial` pending triage of the 11 React 19 / Vite 6 JSX syntax errors (Issue #9).
