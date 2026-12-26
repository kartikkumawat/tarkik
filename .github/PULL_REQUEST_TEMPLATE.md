## Summary

<!-- Briefly describe what changed and why. -->

Closes #

## Type of Change

- [ ] Bug fix
- [ ] New feature / enhancement
- [ ] Performance improvement
- [ ] Documentation / community files
- [ ] CI / release / tooling

## Checklist

- [ ] Changes are focused and contain no unrelated refactoring.
- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo clippy --workspace --all-targets --exclude xtask -- -D warnings` passes (or affected crates verified).
- [ ] Targeted unit / integration tests added and passing.
- [ ] If MCP/CLI contracts, error codes, or tool counts changed, updated `tests/e2e/` (`tier1`–`tier5`), `README.md`, and `docs/guides/` in this PR.
- [ ] No secrets, private keys, tokens, or passwords are included in code, docs, or tests.

## Verification Output

<!-- Paste key command results (e.g., cargo test, cargo xtask verify-ci --offline). -->
