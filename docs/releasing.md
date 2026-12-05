# Release & Changelog Guide

Tarkik Engine uses **Conventional Commits**, a curated [CHANGELOG.md](../CHANGELOG.md), and automated GitHub Releases via [.github/workflows/release.yml](../.github/workflows/release.yml).

---

## 1. Commit Convention & Changelog Workflow

Use Conventional Commit prefixes on `main` so commits group cleanly into release notes:

| Prefix | Changelog Section |
|---|---|
| `feat(...)` | Added / Highlights |
| `fix(...)` | Fixed |
| `perf(...)` | Performance |
| `security(...)` | Security |
| `docs(...)`, `test(...)`, `ci(...)`, `chore(...)` | Tooling, CI & Docs |

### Maintaining `CHANGELOG.md`
1. Record notable user-facing changes under `## [Unreleased]` at the top of [CHANGELOG.md](../CHANGELOG.md).
2. To review all commits since the previous tag when preparing a release:
   ```bash
   git log v0.2.0..HEAD --no-merges --pretty=format:"- %s (%h)"
   ```
3. When cutting a release, rename `## [Unreleased]` to `## [X.Y.Z] - YYYY-MM-DD` and open a fresh `## [Unreleased]` section above it.
4. When a `v*` tag is pushed, `release.yml` runs `softprops/action-gh-release@v3` with `generate_release_notes: true`, attaching all platform archives, Python wheels/sdist, `SHA256SUMS.txt` (+ `.sig` if `TARKIK_MINISIGN_SECRET_KEY` is configured), and GitHub Artifact Attestations.

---

## 2. Cutting a New Release (`vX.Y.Z`)

1. **Bump versions** to `X.Y.Z`:
   - `[workspace.package].version` in [Cargo.toml](../Cargo.toml)
   - `[project].version` in [pyproject.toml](../pyproject.toml)
   - `[project].version` in [crates/tarkik-python/pyproject.toml](../crates/tarkik-python/pyproject.toml)
2. **Sync `Cargo.lock` & verify checks:**
   ```powershell
   cargo check --workspace --offline
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --offline -- -D warnings
   ```
   *(E2E version assertions in `tests/e2e/tests/tier1_feature_coverage.rs` read `Cargo.toml` dynamically.)*
3. **Update [CHANGELOG.md](../CHANGELOG.md)** with the `## [X.Y.Z] - YYYY-MM-DD` section.
4. **Commit, tag, and push** to trigger Release CI:
   ```powershell
   git add Cargo.toml Cargo.lock pyproject.toml crates/tarkik-python/pyproject.toml CHANGELOG.md
   git commit -m "chore(release): bump version to X.Y.Z and update CHANGELOG"
   git tag -a vX.Y.Z -m "Release vX.Y.Z"
   git push origin main vX.Y.Z
   ```

---

## 3. Optional: Minisign Release Signing

To sign `SHA256SUMS.txt` automatically in Release CI:
1. Keep your private key (`*.key`, gitignored) in GitHub Secrets:
   - `TARKIK_MINISIGN_SECRET_KEY`
   - `TARKIK_MINISIGN_KEY_PASSWORD`
2. Ensure `RELEASE_PUBKEY` in [crates/tarkik-core/src/verify.rs](../crates/tarkik-core/src/verify.rs) matches the corresponding `RW...` public key.
3. If `TARKIK_MINISIGN_SECRET_KEY` is not set, `release.yml` emits a warning and skips `.sig` generation while still publishing `SHA256SUMS.txt` and GitHub Artifact Attestations.
