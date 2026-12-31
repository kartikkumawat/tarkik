# Maintainer Guidelines

This document describes how Tarkik maintainers review pull requests, label issues, cut signed releases, and keep the repository healthy.

## 1. PR Review Checklist

Before merging any PR into `main`:
- All required CI workflows pass (Cross-platform Rust tests, Real-World Suite, Hard Stress, CodeQL).
- Changes are focused and follow the smallest clean diff principle.
- New behavior has targeted unit/integration tests (positive + negative cases).
- No secrets, private keys, tokens, or passwords are present.
- `capability/support.toml` is updated conservatively only when verification evidence actually passes.
- Labels match [.github/release.yml](.github/release.yml) so automated release notes categorize accurately.

## 2. Release Process (SemVer + Signed Artifacts)

1. Ensure `main` CI is green across all workflows.
2. Bump version consistently across:
   - `Cargo.toml` (`[workspace.package]`)
   - `Cargo.lock` (`cargo update --workspace --offline`)
   - `pyproject.toml`
   - `crates/tarkik-python/pyproject.toml`
   - `README.md` and `docs/guides/standalone_executable_guide.md` examples
3. Commit (`chore(release): bump version to vX.Y.Z`), push `main`, and push annotated tag `vX.Y.Z`.
4. Watch `.github/workflows/release.yml` — it builds binaries, dynamic grammars, Python wheels, generates `SHA256SUMS.txt` + Minisign `SHA256SUMS.txt.sig`, creates the GitHub Release with categorized notes, and automatically posts to **Discussions → Announcements**.
5. Verify published assets (`isDraft: false`, checksums, and `trusted comment: tarkik:vX.Y.Z`).

## 3. Maintenance Cadence

- **Issues:** Triage new reports promptly, label with `bug` / `enhancement` / `good first issue` / `help wanted`, and close verified/superseded issues with clear links to the fix release.
- **Dependencies:** Review weekly Dependabot PRs from [.github/dependabot.yml](.github/dependabot.yml).
- **Security:** Handle private reports per [SECURITY.md](SECURITY.md) before public disclosure.
- **Docs & i18n:** Keep English `README.md` authoritative; update translated READMEs in `docs/i18n/` on major releases (see [docs/i18n/LOCALIZATION.md](docs/i18n/LOCALIZATION.md)).
