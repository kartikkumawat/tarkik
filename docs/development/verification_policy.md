# Verification Policy & Status Promotion

Tarkik tracks two **independent** status dimensions in both [capability/support.toml](../../capability/support.toml) (feature-level) and [capability/construct_support.toml](../../capability/construct_support.toml) (construct-level):

## 1. Implementation Status
| Status | Meaning |
| :--- | :--- |
| `supported` | Implemented in Tarkik's shared engine for this language (with any edge cases listed in `limitations`). |
| `partial` | Implemented for common cases, with explicit documented gaps. |
| `planned` | Scheduled on the roadmap; not yet implemented. |
| `missing` | Applicable to this language, not yet implemented in Tarkik. |
| `unsupported` | Explicitly not supported by design or upstream grammar limitation. |
| `not_applicable` | The language does not have this construct (must **not** be listed in `applicable_languages`). |

## 2. Verification Status
| Status | Evidence Required |
| :--- | :--- |
| `not_tested` | No construct-specific test executed yet. |
| `unit_verified` | Passing construct unit fixtures cited in `test_ids`. |
| `integration_verified` | Passing full pipeline test (`Parser → AST → Declaration → Scope → Resolution → CFG/DFG → Analyzer → Output`). |
| `e2e_verified` | Passing CLI / JSON / MCP / dynamic-grammar test. |
| `real_project_verified` | Verified expected outputs on pinned real-world repositories (not merely exit code 0). |
| `failed` | Latest qualifying test failed (CI error in `--strict`). |
| `stale` | Engine changed after `last_verified_commit`; must be re-run before promoting or claiming verified. |

## 3. Promotion Rules
1. Never mark `supported` with empty `test_ids` or without a passing `verification` status.
2. Never promote `not_tested` entries just because an unrelated test suite passed.
3. Never treat `not_tested` as `unsupported` or `not_applicable`.
4. Every promotion updates `last_verified_commit` and cites real `test_ids` in the same PR.
5. Enforce continuously with:
   ```powershell
   cargo run --offline -p tarkik-cli -- capability validate
   cargo run --offline -p tarkik-cli -- capability audit --strict
   ```
