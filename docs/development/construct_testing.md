# Construct Testing Guide

Every construct registered in [capability/constructs.toml](../../capability/constructs.toml) requires traceable test evidence in [capability/construct_support.toml](../../capability/construct_support.toml).

## Required Fixture Coverage
For each `(construct, language)` pair, cover:
1. **Basic positive fixture** — standard idiomatic syntax recognized semantically.
2. **Negative fixture** — similar syntax that must **not** trigger a false positive (especially mandatory for `sec.*` rules, e.g., parameterized SQL vs. string concatenation).
3. **Nested / edge-case fixture** — nested loops, shadowed bindings, optional chaining, anonymous/arrow callbacks, or multi-branch control flow.
4. **Cross-file fixture** (where applicable) — imports, re-exports, aliases, route/middleware wiring, and cross-file references.
5. **Regression fixture** — preserves fixes for previously reported issues.
6. **Unsupported / invalid syntax** — handled gracefully without panicking or fabricating relationships.

## Running Verification
```powershell
cargo test --offline -p tarkik-parser --features bundled-extra-langs
cargo test --offline -p tarkik-semantic --features bundled-extra-langs
cargo test --offline -p tarkik-analyzer --features bundled-extra-langs
cargo test --offline -p tarkik-cli capability
cargo run --offline -p tarkik-cli -- capability validate
cargo run --offline -p tarkik-cli -- capability audit --strict
cargo run --offline -p tarkik-cli -- capability constructs
```

## Updating Status
When a fixture passes, update only the matching `(construct, language)` entry in `capability/construct_support.toml` with the exact test function name in `test_ids` and the verified commit SHA in `last_verified_commit`.
