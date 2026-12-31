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

#[test]
fn sec_01_to_09_js_ts_tsx_go_and_html_positive_and_negative() {
    // JS/TS SQL template interpolation vs parameterized query
    let ts_sql_pos = r#"db.query(`SELECT * FROM users WHERE id = ${userId}`);"#;
    let ts_sql_neg = r#"db.query("SELECT * FROM users WHERE id = $1", [userId]);"#;
    assert!(scan_security_rules("src/repo.ts", ts_sql_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-01"));
    assert!(scan_security_rules("src/repo.ts", ts_sql_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-01"));

    // Go fmt.Sprintf SQL vs parameterized Query
    let go_sql_pos = r#"db.Query(fmt.Sprintf("SELECT * FROM users WHERE id = %s", id))"#;
    let go_sql_neg = r#"db.Query("SELECT * FROM users WHERE id = $1", id)"#;
    assert!(scan_security_rules("pkg/repo.go", go_sql_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-01"));
    assert!(scan_security_rules("pkg/repo.go", go_sql_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-01"));

    // SEC-05 XSS (TSX + negative plain JSX)
    let tsx_xss_pos = r#"return <div dangerouslySetInnerHTML={{ __html: raw }} />;"#;
    let tsx_xss_neg = r#"return <div>{safeText}</div>;"#;
    assert!(scan_security_rules("src/Card.tsx", tsx_xss_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-05"));
    assert!(scan_security_rules("src/Card.tsx", tsx_xss_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-05"));

    // SEC-06 SSRF (dynamic vs literal HTTPS)
    assert!(
        scan_security_rules("app/fetch.py", "requests.get(target_url)")
            .iter()
            .any(|f| f.rule_id == "SEC-06")
    );
    assert!(
        scan_security_rules("app/fetch.py", r#"requests.get("https://api.example.com")"#)
            .iter()
            .all(|f| f.rule_id != "SEC-06")
    );

    // SEC-07 Weak crypto
    assert!(scan_security_rules("app/hash.py", "hashlib.md5(data)")
        .iter()
        .any(|f| f.rule_id == "SEC-07"));
    assert!(scan_security_rules("app/hash.py", "hashlib.sha256(data)")
        .iter()
        .all(|f| f.rule_id != "SEC-07"));

    // SEC-08 Unsafe deserialization / eval
    assert!(scan_security_rules("app/load.py", "pickle.loads(blob)")
        .iter()
        .any(|f| f.rule_id == "SEC-08"));
    assert!(
        scan_security_rules("app/load.py", "yaml.load(text, Loader=SafeLoader)")
            .iter()
            .all(|f| f.rule_id != "SEC-08")
    );
    assert!(scan_security_rules("src/run.js", "eval(userCode)")
        .iter()
        .any(|f| f.rule_id == "SEC-08"));

    // SEC-09 Wildcard CORS + credentials
    let cors_pos = "app.use(cors({ origin: \"*\", credentials: true }));";
    let cors_neg = "app.use(cors({ origin: \"https://app.example.com\", credentials: true }));";
    assert!(scan_security_rules("src/server.js", cors_pos)
        .iter()
        .any(|f| f.rule_id == "SEC-09"));
    assert!(scan_security_rules("src/server.js", cors_neg)
        .iter()
        .all(|f| f.rule_id != "SEC-09"));
}
