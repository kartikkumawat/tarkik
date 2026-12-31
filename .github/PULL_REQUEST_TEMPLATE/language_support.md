## Language / Grammar Support Summary

<!-- Which language(s), extensions, or capability (AST, symbols, CFG, DFG, clones, details) does this PR add or improve? -->

Language(s):
Extensions:
Capability:

## Checklist

- [ ] Works with both `bundled-extra-langs` and dynamically installed grammars (where applicable).
- [ ] Does not silently treat unavailable/disabled grammars as empty successful results.
- [ ] Positive and negative unit tests added for this language.
- [ ] `capability/support.toml` updated conservatively (`partial` / `supported` with real `test_ids` and commit SHA).
- [ ] `docs/guides/supported_languages.md` updated if extensions or capabilities changed.
- [ ] `cargo fmt --all -- --check` and `cargo clippy --tests -- -D warnings` pass.
- [ ] No secrets, private keys, or tokens included.

## Verification Output

<!-- Paste test results and any real-world repository verification notes. -->
