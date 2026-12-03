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

/// Scans a single Rust or Python source file with deterministic `SEC-01..04` rules in `< 10 ms`.
pub fn scan_security_rules(rel_path: &str, source: &str) -> Vec<SecurityFinding> {
    let norm = rel_path.replace('\\', "/");
    let is_rust = norm.ends_with(".rs");
    let is_py = norm.ends_with(".py");
    if !is_rust && !is_py {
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

        // SEC-01: SQL string interpolation
        let has_sql_exec = (trimmed.contains(".execute(")
            || trimmed.contains(".query(")
            || trimmed.contains(".query_row(")
            || trimmed.contains("execute_batch("))
            && (trimmed.contains("SELECT ")
                || trimmed.contains("INSERT ")
                || trimmed.contains("UPDATE ")
                || trimmed.contains("DELETE ")
                || trimmed.to_ascii_lowercase().contains("select ")
                || trimmed.to_ascii_lowercase().contains("delete "));

        let has_interp = trimmed.contains("format!(")
            || trimmed.contains("f\"")
            || trimmed.contains("f'")
            || trimmed.contains(" + ");

        if has_sql_exec && has_interp && !is_suppressed(&lines, idx, "SEC-01") {
            findings.push(SecurityFinding {
                rule_id: "SEC-01".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "SQL string interpolation detected; use parameterized bindings (`?1` / `%s`) instead.".to_string(),
            });
        }

        // SEC-02a: Shell injection
        let is_shell_exec = (trimmed.contains("Command::new(\"sh\")")
            || trimmed.contains("Command::new(\"bash\")")
            || trimmed.contains("Command::new(\"cmd\")"))
            || (is_py && (trimmed.contains("shell=True") || trimmed.contains("os.system(")));
        if is_shell_exec && !is_suppressed(&lines, idx, "SEC-02a") {
            findings.push(SecurityFinding {
                rule_id: "SEC-02a".to_string(),
                severity: SecuritySeverity::Error,
                file_path: norm.clone(),
                line: line_no,
                message: "Shell command invocation (`sh -c` / `shell=True` / `os.system`) risks command injection; pass argv directly.".to_string(),
            });
        }

        // SEC-02b: Dynamic Path::join / os.path.join (soft warning)
        let is_dynamic_join = (is_rust
            && trimmed.contains(".join(")
            && !trimmed.contains(".join(\""))
            || (is_py && trimmed.contains("os.path.join(") && !trimmed.contains("os.path.join(\""));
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
                    || trimmed.starts_with("@router.post(")));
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
