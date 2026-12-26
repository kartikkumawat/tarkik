# Release Signing, Security & MCP Contract Runbook

This runbook captures operational rules learned from real releases (`v0.2.0` → `v0.2.3`) so future releases, key rotations, and MCP changes avoid repeating past mistakes.

> [!CAUTION]
> **Never commit, paste into chat, or store private keys or passwords in GitHub Actions Variables.** Variables are plaintext and readable by anyone with repo visibility. Always store sensitive values in **GitHub Actions Secrets**.

---

## 1. Release Signing & GitHub Settings

### Secrets vs. Variables

| Name | Where It Must Live | Why |
| :--- | :--- | :--- |
| `TARKIK_MINISIGN_SECRET_KEY` | **Actions Secrets** | Private Minisign key used to sign `SHA256SUMS.txt`. |
| `TARKIK_MINISIGN_KEY_PASSWORD` | **Actions Secrets** | Passphrase for the encrypted Minisign key (if encrypted). |
| `TARKIK_MINISIGN_PUBLIC_KEY` | **Actions Variables** (optional) | Public key only; safe to store as a Variable and cross-check against `crates/tarkik-core/src/verify.rs`. |

### Fail-Closed Rule
- Tagged releases in `.github/workflows/release.yml` **must fail closed** (`::error::` + `exit 1`) if `TARKIK_MINISIGN_SECRET_KEY` is empty or unset.
- Never replace a missing signing secret with a warning and `exit 0`—that publishes unsigned releases that silently break `tarkik update --yes` for every user.

### Verify Before Tagging a Release
```powershell
# Confirm secret names appear under secrets, NOT variables
gh secret list
gh variable list
```
Confirm:
- `TARKIK_MINISIGN_SECRET_KEY` and `TARKIK_MINISIGN_KEY_PASSWORD` appear in `gh secret list`.
- Neither appears in `gh variable list`.

### Key Rotation Implications
- **Do not rotate `RELEASE_PUBKEY` unnecessarily.** Rotate only when a keypair is lost or compromised.
- If a key is rotated, binaries compiled with the **previous** `RELEASE_PUBKEY` **cannot** self-update across the rotation boundary (`"signature was created with a different key than the one provided"`). This is expected security behavior, **not** a bug.
- When rotating:
  1. Generate a new keypair **outside the repository** (never inside the working tree).
  2. Store the new private key and passphrase in **Actions Secrets**.
  3. Update `RELEASE_PUBKEY` in `crates/tarkik-core/src/verify.rs` (and `TARKIK_MINISIGN_PUBLIC_KEY` if used).
  4. Document the **one-time manual download/replace** step in the release notes for users upgrading from older versions.

---

## 2. Self-Updater Security Guarantees

- Ed25519 signature verification (`SHA256SUMS.txt.sig`) is **always mandatory** before any file is written or replaced.
- `--force` overrides package-manager install guards only—it **must never** bypass signature verification.
- Missing `.sig` (HTTP 404) or key mismatch must abort cleanly with an actionable error message and leave the existing executable and `manifests/` directory untouched.
- Never add an "allow unsigned update" fallback flag.

---

## 3. MCP Protocol & Schema Contract Rules (`tarkik-mcp`)

### UTF-8 BOM Handling on Stdio
- Rust's `str::trim()` does **not** strip the Unicode BOM (`\u{feff}`).
- Strip a leading `\u{feff}` **only on the first line** of the stdio stream in both sync (`run()`) and async (`run_async()`) loops. Keep empty lines ignored and invalid JSON returning `-32700`.

### MCP 2025-11-25 Error Classification

| Condition | Required Response |
| :--- | :--- |
| Malformed JSON (or BOM after line 1) | JSON-RPC `-32700` (Parse error) |
| Invalid JSON-RPC envelope / batch array | JSON-RPC `-32600` (Invalid Request) |
| Unknown method | JSON-RPC `-32601` (Method not found) |
| Unknown tool name or malformed `tools/call` params | JSON-RPC `-32602` (`INVALID_PARAMS`, preserving `id`) |
| Tool input-schema validation failure (`required`, `type`, `enum`, `minimum`/`maximum`, `minLength`, `null`) | `CallToolResult.isError = true` |
| Tool business-logic / runtime execution failure | `CallToolResult.isError = true` |

### Validation & Response Structure
- Drive argument validation from a single **reusable JSON Schema validator** using each tool's declared `input_schema` (avoid ad-hoc hardcoded checks per tool).
- Emit typed `structuredContent` alongside backwards-compatible `content[].text` in `CallToolResult::json`. Never stringify `structuredContent`, and never fabricate an empty `{}` object on serialization failure.

---

## 4. Pre-Release & CI Checklist

1. **Sync with `origin/main`:** Never force-reset local `main` or overwrite uncommitted work; create a dedicated branch when local and remote diverge.
2. **Version bump:** Update **all three** version files together: `Cargo.toml` (`[workspace.package].version` — covers all Rust crates and plugins), root `pyproject.toml` (`[project].version` — used by `maturin` for wheels/sdist), and `crates/tarkik-python/pyproject.toml` (`[project].version`), keeping `Cargo.lock` consistent.
3. **Run matching tests (including E2E):** When changing MCP error codes or validation behavior, update `tests/e2e/tests/tier2_boundary_corner_cases.rs` in the **same PR**—do not ship only unit tests.
4. **Local gates:**
   ```powershell
   cargo fmt --all -- --check
   cargo clippy -p tarkik-cli -p tarkik-mcp --all-targets -- -D warnings
   cargo test -p tarkik-cli
   cargo test -p tarkik-mcp
   cargo test -p tarkik-mcp --features async-server --lib
   ```
5. **Verify release assets after tag push:** Confirm the `Release Packages & Executables` workflow succeeds and **both** `SHA256SUMS.txt` and `SHA256SUMS.txt.sig` are attached to the published release.
6. **Keep documentation honest:** Update `README.md` tool counts (currently 13 read-only legacy tools, optional `edit_lines` with `--allow-writes`, and `--toolset compact` mode) and note small-repo `--persist` WAL overhead when quoting throughput benchmarks.
