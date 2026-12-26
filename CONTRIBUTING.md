# Contributing to Tarkik Engine

Thank you for contributing to **Tarkik Engine**! This guide covers local setup, engineering standards, and the checks expected before merging a pull request.

## Prerequisites

- **Rust** (stable, MSRV `1.89+`)
- **Python `3.10–3.13`** *(optional, only needed for `tarkik-python` wheels or workflow YAML checks)*
- On Windows, build with the MSVC toolchain (`x86_64-pc-windows-msvc`).

## Quick Local Commands

```powershell
# Fast compile check
cargo check --workspace --exclude xtask

# Format check
cargo fmt --all -- --check

# Strict lints
cargo clippy --workspace --all-targets --exclude xtask -- -D warnings

# Targeted tests (fast feedback)
cargo test -p tarkik-cli
cargo test -p tarkik-mcp
cargo test -p tarkik-mcp --features async-server --lib
cargo test -p tarkik-e2e

# Full CI verification suite + receipt (target/verify-ci-receipt.json)
cargo xtask verify-ci --offline
```

## Architecture & Coding Rules

Every change must preserve Tarkik's **6 Core Architecture Principles**:
1. **Source Code is Authoritative** — summaries and graphs never replace source files.
2. **Analysis Must Be Revision-Aware** — bind derived artifacts and cursors to file/repo revisions.
3. **Analysis Must Be Incremental** — avoid full rescans for localized edits.
4. **Derived Data Must Be Rebuildable** — indices, slabs, and caches are ephemeral.
5. **Unknown Information Stays Unknown** — tag confidence (`Confirmed`, `Inferred`, `Unresolved`); never guess or fabricate relationships.
6. **Progressive Context Retrieval** — preserve Levels 1–5 to minimize LLM token usage.

### Additional Rules
- **MCP 2025-11-25 contract:** Unknown tools and malformed `tools/call` envelopes return JSON-RPC `-32602`; input-schema validation, business-logic, and execution failures return `CallToolResult.isError = true`.
- **Keep contracts, E2E tests & docs in sync:** If you add/remove an MCP tool, flag, or change an error code, update `tests/e2e/` (`tier1`–`tier5`), `README.md`, and `docs/guides/` in the **same PR**.
- **Secrets & signing:** Never commit private keys, tokens, or passwords, and never place signing keys in GitHub Actions Variables. See [docs/guides/release_and_security_runbook.md](docs/guides/release_and_security_runbook.md).
- **Unsafe code:** Every `unsafe` block must include a concise `// SAFETY:` rationale.

## Pull Request Workflow

1. Fork or create a dedicated branch from `main`.
2. Keep PRs focused and avoid unrelated refactoring.
3. Add targeted unit/integration tests for bug fixes and new features.
4. Confirm `cargo fmt --all -- --check`, `cargo clippy ... -D warnings`, and relevant test suites pass.
5. Open a PR using `.github/PULL_REQUEST_TEMPLATE.md`.

## Reporting Bugs or Security Issues

- Use the [issue templates](https://github.com/kartikkumawat/tarkik/issues/new/choose) for bugs, MCP issues, performance reports, and feature requests.
- For security vulnerabilities, follow [SECURITY.md](SECURITY.md) instead of opening a public issue.

## License

By contributing, you agree that your contributions will be licensed under the [Apache License 2.0](LICENSE).
