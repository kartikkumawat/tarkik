# Language-Agnostic Conformance Framework

Tarkik enforces construct-level coverage dynamically from three canonical registries — with **zero hardcoded language lists**:

1. [capability/languages.toml](../../capability/languages.toml) — registered languages, grammar crates, and delivery mode (`bundled` / `dynamic`).
2. [capability/constructs.toml](../../capability/constructs.toml) — canonical programming constructs and `applicable_languages`.
3. [capability/construct_support.toml](../../capability/construct_support.toml) — per-language `implementation`, `verification`, `test_ids`, and `limitations`.
4. [tests/conformance/manifest.toml](../../tests/conformance/manifest.toml) — machine-readable case manifest with stable IDs (`LNG-*`, `DEC-*`, `SCP-*`, `LOP-*`, `FUN-*`, `OOP-*`, `CFG-*`, `ERR-*`, `DFG-*`, `IMP-*`, `SEC-*`).

## Running the Harness & Generating Reports
```powershell
cargo test --offline -p tarkik-semantic --features bundled-extra-langs --test conformance_harness
```
Each run executes the common parser contract (`LNG-001`, `LNG-002`, `LNG-003`, `LNG-012`, `LNG-013`, `LNG-014`, `LNG-022`) against every available registered language, validates manifest integrity, computes the `Languages × Constructs` gap matrix, and emits:
- `target/conformance/conformance-report.md`
- `target/conformance/conformance-report.json`

## Onboarding a Future Language
1. Add the language to `capability/languages.toml` and `capability/extensions.toml`.
2. Add its `SupportedLanguage` variant and `LanguageAdapter`.
3. Run `conformance_harness` — it automatically discovers the new language, runs all `LNG-*` contract checks, and lists every applicable construct gap in the generated report.
4. Keep the harness out of `tarkik-cli` to preserve the strict **10 MiB** stripped Linux release binary cap.
