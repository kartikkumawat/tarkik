//! Zero-LLM, sub-10 ms deterministic pre-commit security rules (`SEC-01..04`).
//!
//! Hard errors (`SecuritySeverity::Error`, count toward 3-strike storm-breaker):
//! - `SEC-01`: SQL string interpolation (`format!`, f-strings, `+` concat) into SQL execution calls
//! - `SEC-02a`: Shell injection (`Command::new("sh") -c`, `subprocess.*(shell=True)`, `os.system`)
//! - `SEC-03`: Hardcoded API keys / secrets (skipped in test files & `#[cfg(test)]`)
//!
//! Soft warnings (`SecuritySeverity::Warning`, never trip 3-strike storm-breaker):
//! - `SEC-02b`: Dynamic `Path::join` / `os.path.join` with non-literal variables
//! - `SEC-04`: Route handler missing auth/session guard when sibling routes enforce auth
//!   (allowlisting `/health`, `/ready`, `/metrics`, `/login`, `/register`, `/auth/`, `/webhook`)
//!
//! Any rule can be suppressed on a verified line via `tarkik:ignore SEC-01` (same or previous line).

use serde::{Deserialize, Serialize};

/// Severity of a deterministic security finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecuritySeverity {
    /// Hard error (blocks commit / counts toward 3-strike escalation).
    Error,
    /// Soft warning (advisory only; never trips 3-strike escalation).
    Warning,
}

/// A deterministic security finding from [`scan_security_rules`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityFinding {
    /// Rule identifier (`SEC-01`, `SEC-02a`, `SEC-02b`, `SEC-03`, `SEC-04`).
    pub rule_id: String,
    /// Severity (`Error` or `Warning`).
    pub severity: SecuritySeverity,
    /// Relative file path.
    pub file_path: String,
    /// 1-based line number.
    pub line: usize,
    /// Concise remediation message.
    pub message: String,
}

fn is_test_file(rel_path: &str) -> bool {
    let lower = rel_path.replace('\\', "/").to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.contains("/tests/")
        || lower.ends_with("_test.py")
        || lower.starts_with("test_")
        || lower.contains("/test_")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
        || lower.ends_with(".test.js")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".spec.tsx")
}

fn is_suppressed(lines: &[&str], idx: usize, rule_id: &str) -> bool {
    let check = |s: &str| {
        if let Some(pos) = s.find("tarkik:ignore") {
            let rest = s[pos + "tarkik:ignore".len()..].trim();
            rest.is_empty()
                || rest
                    .split_whitespace()
                    .any(|t| t == rule_id || t == "SEC-*")
        } else {
            false
        }
    };
    check(lines[idx]) || (idx > 0 && check(lines[idx - 1]))
}

fn is_allowlisted_public_route(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    const PUBLIC_ROUTES: &[&str] = &[
        "/health",
        "/ready",
        "/metrics",
        "/login",
        "/register",
        "/auth/",
        "/webhook",
    ];
    PUBLIC_ROUTES.iter().any(|r| lower.contains(r))
}

fn has_auth_indicator(window: &str) -> bool {
    let lower = window.to_ascii_lowercase();
    lower.contains("auth")
        || lower.contains("jwt")
        || lower.contains("bearer")
        || lower.contains("session")
        || lower.contains("require_user")
        || lower.contains("current_user")
        || lower.contains("depends(")
        || lower.contains("login_required")
}

/// Scans a source file across Rust, Python, JS, TS, TSX, Go, and HTML with deterministic `SEC-01..09` rules in `< 10 ms`.
pub fn scan_security_rules(rel_path: &str, source: &str) -> Vec<SecurityFinding> {
    let norm = rel_path.replace('\\', "/");
    let lower_path = norm.to_ascii_lowercase();
    let is_rust = lower_path.ends_with(".rs");
    let is_py = lower_path.ends_with(".py") || lower_path.ends_with(".pyw");
    let is_js_ts = lower_path.ends_with(".js")
        || lower_path.ends_with(".mjs")
        || lower_path.ends_with(".cjs")
        || lower_path.ends_with(".jsx")
        || lower_path.ends_with(".ts")
        || lower_path.ends_with(".mts")
        || lower_path.ends_with(".cts")
        || lower_path.ends_with(".tsx");
    let is_go = lower_path.ends_with(".go");
    let is_html = lower_path.ends_with(".html") || lower_path.ends_with(".htm");
    if !is_rust && !is_py && !is_js_ts && !is_go && !is_html {
        return Vec::new();
    }

    let in_test_file = is_test_file(&norm);
    let lines: Vec<&str> = source.lines().collect();
    let mut findings = Vec::new();
    let mut in_cfg_test = false;

    // Track routes in this file for SEC-04 sibling-auth comparison
    let mut route_sites: Vec<(usize, bool, bool)> = Vec::new(); // (line_idx, is_public, has_auth)

    for (idx, raw_line) in lines.iter().enumerate() {
        let line_no = idx + 1;
        let trimmed = raw_line.trim();
        if is_rust && trimmed.starts_with("#[cfg(test)]") {
            in_cfg_test = true;
        }
        let is_test_ctx = in_test_file || in_cfg_test;

        // Skip pure HTML comments / line comments
        if trimmed.starts_with("//") || trimmed.starts_with('#') && !trimmed.starts_with("#[") {
            continue;
        }

        // SEC-01: SQL string interpolation
        let lower_line = trimmed.to_ascii_lowercase();
        let has_sql_exec = (trimmed.contains(".execute(")
            || trimmed.contains(".query(")
            || trimmed.contains(".Query(")
            || trimmed.contains(".Exec(")
            || trimmed.contains(".query_row(")
            || trimmed.contains("execute_batch("))
            && (lower_line.contains("select ")
                || lower_line.contains("insert ")
                || lower_line.contains("update ")
                || lower_line.contains("delete "));

        let has_interp = trimmed.contains("format!(")
            || trimmed.contains("f\"")
            || trimmed.contains("f'")
            || trimmed.contains(" + ")
            || (is_js_ts && trimmed.contains("${"))
            || (is_go && trimmed.contains("fmt.Sprintf("));

        if has_sql_exec && has_interp && !is_suppressed(&lines, idx, "SEC-01") {
            findings.push(SecurityFinding {
                rule_id: "SEC-01".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "SQL string interpolation detected; use parameterized bindings (`?1` / `%s` / `$1`) instead.".to_string(),
            });
        }

        // SEC-02a: Shell injection
        let is_shell_exec = (is_rust
            && (trimmed.contains("Command::new(\"sh\")")
                || trimmed.contains("Command::new(\"bash\")")
                || trimmed.contains("Command::new(\"cmd\")")))
            || (is_py && (trimmed.contains("shell=True") || trimmed.contains("os.system(")))
            || (is_js_ts
                && (trimmed.contains("child_process.exec(")
                    || trimmed.contains("execSync(") && trimmed.contains("${")))
            || (is_go
                && (trimmed.contains("exec.Command(\"sh\"")
                    || trimmed.contains("exec.Command(\"bash\"")));
        if is_shell_exec && !is_suppressed(&lines, idx, "SEC-02a") {
            findings.push(SecurityFinding {
                rule_id: "SEC-02a".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "Shell command invocation (`sh -c` / `shell=True` / `os.system` / `exec`) risks command injection; pass argv directly.".to_string(),
            });
        }

        // SEC-02b: Dynamic path join (soft warning)
        let is_dynamic_join = (is_rust
            && trimmed.contains(".join(")
            && !trimmed.contains(".join(\""))
            || (is_py && trimmed.contains("os.path.join(") && !trimmed.contains("os.path.join(\""))
            || (is_js_ts
                && trimmed.contains("path.join(")
                && !trimmed.contains("path.join(\"")
                && !trimmed.contains("path.join('"))
            || (is_go
                && trimmed.contains("filepath.Join(")
                && !trimmed.contains("filepath.Join(\""));
        if is_dynamic_join && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-02b") {
            findings.push(SecurityFinding {
                rule_id: "SEC-02b".to_string(),
                severity: SecuritySeverity::Warning,
                file_path: norm.clone(),
                line: line_no,
                message: "Dynamic path join detected; validate against path traversal (`..` / root escape) if input is external.".to_string(),
            });
        }

        // SEC-03: Hardcoded credentials/API keys (skip test files & #[cfg(test)])
        if !is_test_ctx && !is_suppressed(&lines, idx, "SEC-03") {
            let has_key_prefix = trimmed.contains("\"sk-")
                || trimmed.contains("'sk-")
                || trimmed.contains("\"AKIA")
                || trimmed.contains("\"ghp_")
                || trimmed.contains("-----BEGIN RSA PRIVATE KEY-----")
                || trimmed.contains("-----BEGIN PRIVATE KEY-----");
            if has_key_prefix {
                findings.push(SecurityFinding {
                    rule_id: "SEC-03".to_string(),
                    severity: SecuritySeverity::Error,
                    file_path: norm.clone(),
                    line: line_no,
                    message: "Hardcoded credential or private key literal detected; load from environment or secret manager.".to_string(),
                });
            }
        }

        // SEC-05: XSS / unsafe HTML sinks
        let is_xss_sink = (is_js_ts || is_html)
            && (trimmed.contains("dangerouslySetInnerHTML")
                || trimmed.contains(".innerHTML =")
                || trimmed.contains(".outerHTML =")
                || trimmed.contains("document.write("));
        if is_xss_sink && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-05") {
            findings.push(SecurityFinding {
                rule_id: "SEC-05".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "Unsafe HTML/DOM sink detected; sanitize untrusted HTML or use safe text rendering.".to_string(),
            });
        }

        // SEC-06: SSRF / dynamic outbound URL
        let is_ssrf = (is_js_ts
            && ((trimmed.contains("fetch(")
                && !trimmed.contains("fetch(\"/")
                && !trimmed.contains("fetch('/")
                && !trimmed.contains("fetch(\"https://")
                && !trimmed.contains("fetch('https://"))
                || (trimmed.contains("axios.get(")
                    && !trimmed.contains("axios.get(\"https://")
                    && !trimmed.contains("axios.get('https://"))))
            || (is_py
                && trimmed.contains("requests.get(")
                && !trimmed.contains("requests.get(\"https://")
                && !trimmed.contains("requests.get('https://"))
            || (is_go && trimmed.contains("http.Get(") && !trimmed.contains("http.Get(\"https://"));
        if is_ssrf && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-06") {
            findings.push(SecurityFinding {
                rule_id: "SEC-06".to_string(),
                severity: SecuritySeverity::Warning,
                file_path: norm.clone(),
                line: line_no,
                message: "Dynamic outbound HTTP URL detected; validate host against an allowlist to prevent SSRF.".to_string(),
            });
        }

        // SEC-07: Weak cryptography
        let is_weak_crypto = (is_py
            && (trimmed.contains("hashlib.md5(") || trimmed.contains("hashlib.sha1(")))
            || (is_js_ts
                && (trimmed.contains("createHash(\"md5\")")
                    || trimmed.contains("createHash('md5')")
                    || trimmed.contains("createHash(\"sha1\")")
                    || trimmed.contains("createHash('sha1')")))
            || (is_go && (trimmed.contains("md5.Sum(") || trimmed.contains("sha1.Sum(")))
            || (is_rust && (trimmed.contains("Md5::new(") || trimmed.contains("Sha1::new(")));
        if is_weak_crypto && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-07") {
            findings.push(SecurityFinding {
                rule_id: "SEC-07".to_string(),
                severity: SecuritySeverity::Warning,
                file_path: norm.clone(),
                line: line_no,
                message:
                    "Weak hash algorithm (`MD5` / `SHA-1`) detected; use `SHA-256` or stronger."
                        .to_string(),
            });
        }

        // SEC-08: Unsafe deserialization & dynamic eval
        let is_unsafe_deser = (is_py
            && (trimmed.contains("pickle.load(")
                || trimmed.contains("pickle.loads(")
                || (trimmed.contains("yaml.load(") && !trimmed.contains("SafeLoader"))
                || trimmed.contains("eval(")))
            || (is_js_ts && (trimmed.contains("eval(") || trimmed.contains("new Function(")));
        if is_unsafe_deser && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-08") {
            findings.push(SecurityFinding {
                rule_id: "SEC-08".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "Unsafe deserialization or dynamic code execution (`pickle`/`yaml.load`/`eval`) detected.".to_string(),
            });
        }

        // SEC-09: Insecure CORS wildcard with credentials
        let is_insecure_cors = trimmed.contains("origin: \"*\"")
            && source.contains("credentials: true")
            || trimmed.contains("origin: '*'") && source.contains("credentials: true");
        if is_insecure_cors && !is_test_ctx && !is_suppressed(&lines, idx, "SEC-09") {
            findings.push(SecurityFinding {
                rule_id: "SEC-09".to_string(),
                severity: SecuritySeverity::Warning,
                file_path: norm.clone(),
                line: line_no,
                message: "Wildcard CORS origin combined with `credentials: true` exposes authenticated responses.".to_string(),
            });
        }

        // Collect route decorators/attributes for SEC-04
        let is_route_attr = (is_rust
            && (trimmed.starts_with("#[get(")
                || trimmed.starts_with("#[post(")
                || trimmed.starts_with("#[put(")
                || trimmed.starts_with("#[delete(")))
            || (is_py
                && (trimmed.starts_with("@app.route(")
                    || trimmed.starts_with("@app.get(")
                    || trimmed.starts_with("@app.post(")
                    || trimmed.starts_with("@router.get(")
                    || trimmed.starts_with("@router.post(")))
            || (is_js_ts
                && (trimmed.contains("app.get(")
                    || trimmed.contains("app.post(")
                    || trimmed.contains("app.put(")
                    || trimmed.contains("app.delete(")
                    || trimmed.contains("router.get(")
                    || trimmed.contains("router.post(")))
            || (is_go
                && (trimmed.contains(".HandleFunc(")
                    || trimmed.contains(".Get(")
                    || trimmed.contains(".Post(")));
        if is_route_attr && !is_test_ctx {
            let end = (idx + 6).min(lines.len());
            let window = lines[idx..end].join("\n");
            route_sites.push((
                idx,
                is_allowlisted_public_route(trimmed),
                has_auth_indicator(&window),
            ));
        }
    }

    // SEC-04: Only flag missing auth if at least one sibling route in the file enforces auth
    let any_sibling_has_auth = route_sites.iter().any(|&(_, _, has_auth)| has_auth);
    if any_sibling_has_auth {
        for (idx, is_public, has_auth) in route_sites {
            if !is_public && !has_auth && !is_suppressed(&lines, idx, "SEC-04") {
                findings.push(SecurityFinding {
                    rule_id: "SEC-04".to_string(),
                    severity: SecuritySeverity::Warning,
                    file_path: norm.clone(),
                    line: idx + 1,
                    message: "Route handler lacks explicit auth/session guard while sibling routes enforce auth.".to_string(),
                });
            }
        }
    }

    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sec_01_02_03_and_inline_suppression() {
        let code = r#"
pub fn bad_sql(conn: &Connection, id: &str) {
    conn.execute(&format!("SELECT * FROM users WHERE id = {}", id), []);
}
pub fn ok_sql(conn: &Connection) {
    // tarkik:ignore SEC-01
    conn.execute(&format!("DELETE FROM files WHERE path NOT IN ({})", "?, ?"), []);
}
pub fn bad_key() -> &'static str {
    "sk-live1234567890secretkey"
}
#[cfg(test)]
mod tests {
    fn test_key() -> &'static str { "sk-test1234567890" }
}
"#;
        let findings = scan_security_rules("src/db.rs", code);
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].rule_id, "SEC-01");
        assert_eq!(findings[0].severity, SecuritySeverity::Error);
        assert_eq!(findings[1].rule_id, "SEC-03");
        assert_eq!(findings[1].severity, SecuritySeverity::Error);
    }

    #[test]
    fn test_sec_04_allowlists_public_routes() {
        let py = r#"
@app.get("/health")
def health():
    return {"ok": True}

@app.post("/billing/charge")
def charge(user=Depends(current_user)):
    return {}

@app.post("/admin/delete")
def admin_delete():
    return {}
"#;
        let findings = scan_security_rules("api/routes.py", py);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule_id, "SEC-04");
        assert_eq!(findings[0].severity, SecuritySeverity::Warning);
        assert_eq!(findings[0].line, 10);
    }
}
