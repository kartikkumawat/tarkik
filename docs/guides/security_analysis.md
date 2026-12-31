# Security Analysis (`SEC-01..SEC-09`)

Tarkik provides fast, deterministic, zero-LLM static security rules in [security_rules.rs](../../crates/tarkik-analyzer/src/security_rules.rs) covering **Rust, Python, JavaScript, TypeScript, TSX, Go, and HTML**.

| Rule | Severity | Target | Languages |
| :--- | :--- | :--- | :--- |
| `SEC-01` | `error` | SQL string interpolation (`format!`, f-strings, template literals, `fmt.Sprintf`, `+`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-02a` | `error` | Shell/command injection (`sh -c`, `shell=True`, `os.system`, `child_process.exec`, `exec.Command("sh")`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-02b` | `warning` | Dynamic path join (`Path::join`, `os.path.join`, `path.join`, `filepath.Join`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-03` | `error` | Hardcoded API keys / private keys (skipped in test files & `#[cfg(test)]`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-04` | `warning` | Route handler missing auth/session guard when sibling routes enforce auth (public allowlist: `/health`, `/ready`, `/metrics`, `/login`, `/register`, `/auth/`, `/webhook`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-05` | `error` | XSS / unsafe HTML sinks (`dangerouslySetInnerHTML`, `.innerHTML`, `.outerHTML`, `document.write`) | JS, TS, TSX, HTML |
| `SEC-06` | `warning` | SSRF / dynamic outbound HTTP URL (`fetch`, `axios.get`, `requests.get`, `http.Get`) | Python, JS, TS, TSX, Go |
| `SEC-07` | `warning` | Weak hash algorithms (`MD5`, `SHA-1`) | Rust, Python, JS, TS, TSX, Go |
| `SEC-08` | `error` | Unsafe deserialization / dynamic eval (`pickle.load(s)`, `yaml.load` without `SafeLoader`, `eval`, `new Function`) | Python, JS, TS, TSX |
| `SEC-09` | `warning` | Wildcard CORS origin combined with `credentials: true` | Rust, Python, JS, TS, TSX, Go |

## Suppression
Suppress a verified false positive on the same or previous line with:
```text
tarkik:ignore SEC-01
```
Use `tarkik:ignore SEC-*` only when intentionally suppressing all rules on a reviewed line.

## Current Limitations
Rules are currently fast line-scoped checks with positive/negative regression fixtures in [security_baseline_matrix.rs](../../crates/tarkik-analyzer/tests/security_baseline_matrix.rs). Full cross-file DFG taint wiring (built on [taint.rs](../../crates/tarkik-semantic/src/taint.rs)) is tracked under issue [#30](https://github.com/kartikkumawat/tarkik/issues/30).
