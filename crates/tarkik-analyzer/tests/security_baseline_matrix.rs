//! P0.1 Baseline Security Positive & Negative Fixture Matrix (PR 2, tracking issue #30).
//!
//! Verifies current deterministic `SEC-01..04` behavior on Rust and Python with both
//! positive (vulnerable) and negative (safe / allowlisted) fixtures.

use tarkik_analyzer::scan_security_rules;

#[test]
fn sec_01_sql_injection_positive_and_negative() {
    let py_pos = r#"
def get_user(db, user_id):
    return db.execute(f"SELECT * FROM users WHERE id = {user_id}")
"#;
    let py_neg = r#"
def get_user(db, user_id):
    return db.execute("SELECT * FROM users WHERE id = ?", (user_id,))
"#;
    assert!(scan_security_rules("app/users.py", py_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-01"));
    assert!(scan_security_rules("app/users.py", py_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-01"));

    let rs_pos = r#"
fn get_user(conn: &Db, id: &str) {
    conn.execute(format!("SELECT * FROM users WHERE id = {}", id));
}
"#;
    let rs_neg = r#"
fn get_user(conn: &Db, id: &str) {
    conn.execute("SELECT * FROM users WHERE id = ?", &[id]);
}
"#;
    assert!(scan_security_rules("src/users.rs", rs_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-01"));
    assert!(scan_security_rules("src/users.rs", rs_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-01"));
}

#[test]
fn sec_02a_command_injection_positive_and_negative() {
    let py_pos = r#"
import subprocess
def run(cmd):
    return subprocess.run(cmd, shell=True)
"#;
    let py_neg = r#"
import subprocess
def run(arg):
    return subprocess.run(["ls", arg], shell=False)
"#;
    assert!(scan_security_rules("app/cmd.py", py_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-02a"));
    assert!(scan_security_rules("app/cmd.py", py_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-02a"));
}

#[test]
fn sec_02b_path_traversal_positive_and_negative() {
    let py_pos = r#"
import os
def load(base, user_file):
    return os.path.join(base, user_file)
"#;
    let py_neg = r#"
import os
def load():
    return os.path.join("/etc", "config.json")
"#;
    assert!(scan_security_rules("app/files.py", py_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-02b"));
    assert!(scan_security_rules("app/files.py", py_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-02b"));
}

#[test]
fn sec_03_hardcoded_secrets_positive_and_negative() {
    let py_pos = r#"
API_KEY = "sk-1234567890abcdefghijklmnop"
"#;
    let py_neg = r#"
import os
API_KEY = os.environ.get("API_KEY")
"#;
    assert!(scan_security_rules("app/config.py", py_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-03"));
    assert!(scan_security_rules("app/config.py", py_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-03"));
    // Test files are skipped to avoid synthetic-fixture noise.
    assert!(scan_security_rules("tests/test_config.py", py_pos)
        .iter()
        .all(|f| f.rule_id != "SEC-03"));
}

#[test]
fn sec_04_missing_auth_guard_positive_and_allowlist() {
    let py_src = r#"
@app.get("/health")
def health():
    return {"ok": True}

@app.get("/admin/users")
def list_users(user=Depends(require_user)):
    return []

@app.get("/admin/export")
def export_data():
    return []
"#;
    let findings = scan_security_rules("app/routes.py", py_src);
    let sec04: Vec<_> = findings.iter().filter(|f| f.rule_id == "SEC-04").collect();
    assert!(
        sec04.iter().any(|f| f.line == 10),
        "expected SEC-04 on unprotected /admin/export, got: {sec04:?}"
    );
    assert!(
        sec04.iter().all(|f| f.line != 2),
        "public /health route must be allowlisted: {sec04:?}"
    );
}
