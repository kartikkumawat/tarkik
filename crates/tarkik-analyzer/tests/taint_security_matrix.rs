//! P0.7 Taint-Backed Security Analysis Matrix (tracking issue #30).
//!
//! Verifies multi-hop intra-procedural, cross-file, and sanitizer-blocked taint flows
//! across Rust and Python (default features) and JavaScript, TypeScript, TSX, and Go
//! (`bundled-extra-langs`) using `tarkik_analyzer::analyze_taint_security_for_files`.

use tarkik_analyzer::analyze_taint_security_for_files;
use tarkik_language::SupportedLanguage;

#[test]
fn taint_sec_01_sql_injection_multi_hop_and_sanitizer_python_and_rust() {
    // Python positive: multi-hop variable assignment into db.execute(query)
    let py_pos = r#"
def handler(user_id):
    raw = user_id
    query = "SELECT * FROM users WHERE id = " + raw
    db.execute(query)
"#;
    let findings =
        analyze_taint_security_for_files(&[("app/users.py", SupportedLanguage::Python, py_pos)]);
    assert!(
        findings
            .iter()
            .any(|f| f.rule_id == "SEC-01" && !f.cross_file),
        "expected intra-procedural SEC-01 finding for Python, got {findings:?}"
    );

    // Python negative: sanitizer barrier breaks taint chain
    let py_safe = r#"
def handler(user_id):
    clean = sanitize_sql(user_id)
    query = "SELECT * FROM users WHERE id = " + clean
    db.execute(query)
"#;
    let safe_findings =
        analyze_taint_security_for_files(&[("app/users.py", SupportedLanguage::Python, py_safe)]);
    assert!(
        safe_findings.iter().all(|f| f.rule_id != "SEC-01"),
        "sanitizer must suppress SEC-01 finding in Python, got {safe_findings:?}"
    );

    // Python negative: constant SQL with untrusted param not flowing into execute
    let py_const = r#"
def handler(user_id):
    query = "SELECT * FROM health"
    db.execute(query)
"#;
    let const_findings =
        analyze_taint_security_for_files(&[("app/users.py", SupportedLanguage::Python, py_const)]);
    assert!(
        const_findings.iter().all(|f| f.rule_id != "SEC-01"),
        "constant SQL must not trigger SEC-01, got {const_findings:?}"
    );

    // Rust positive: multi-hop binding into conn.execute(sql)
    let rs_pos = r#"
pub fn handler(user_id: &str) {
    let sql = format!("SELECT * FROM users WHERE id = {}", user_id);
    conn.execute(sql);
}
"#;
    let rs_findings =
        analyze_taint_security_for_files(&[("src/users.rs", SupportedLanguage::Rust, rs_pos)]);
    assert!(
        rs_findings.iter().any(|f| f.rule_id == "SEC-01"),
        "expected taint-backed SEC-01 for Rust, got {rs_findings:?}"
    );
}

#[test]
fn taint_sec_cross_file_python_and_rust() {
    let py_helper = r#"
def format_query(val):
    tmp = val
    return tmp
"#;
    let py_caller = r#"
from helper import format_query

def handler(user_id):
    sql = format_query(user_id)
    db.execute(sql)
"#;
    let py_findings = analyze_taint_security_for_files(&[
        ("helper.py", SupportedLanguage::Python, py_helper),
        ("caller.py", SupportedLanguage::Python, py_caller),
    ]);
    assert!(
        py_findings
            .iter()
            .any(|f| f.rule_id == "SEC-01" && f.cross_file),
        "expected cross-file SEC-01 for Python, got {py_findings:?}"
    );

    let rs_helper = r#"
pub fn format_query(val: &str) -> &str {
    let tmp = val;
    tmp
}
"#;
    let rs_caller = r#"
use crate::helper::format_query;

pub fn handler(user_id: &str) {
    let sql = format_query(user_id);
    conn.execute(sql);
}
"#;
    let rs_findings = analyze_taint_security_for_files(&[
        ("src/helper.rs", SupportedLanguage::Rust, rs_helper),
        ("src/caller.rs", SupportedLanguage::Rust, rs_caller),
    ]);
    assert!(
        rs_findings
            .iter()
            .any(|f| f.rule_id == "SEC-01" && f.cross_file),
        "expected cross-file SEC-01 for Rust, got {rs_findings:?}"
    );
}

#[test]
fn taint_sec_02_06_08_python() {
    let ssrf_src = r#"
def proxy(target_url):
    dest = target_url
    requests.get(dest)
"#;
    let ssrf =
        analyze_taint_security_for_files(&[("app/proxy.py", SupportedLanguage::Python, ssrf_src)]);
    assert!(
        ssrf.iter().any(|f| f.rule_id == "SEC-06"),
        "expected taint-backed SEC-06 SSRF, got {ssrf:?}"
    );

    let cmd_src = r#"
def run_cmd(user_cmd):
    command = user_cmd
    os.system(command)
"#;
    let cmd =
        analyze_taint_security_for_files(&[("app/cmd.py", SupportedLanguage::Python, cmd_src)]);
    assert!(
        cmd.iter().any(|f| f.rule_id == "SEC-02a"),
        "expected taint-backed SEC-02a command injection, got {cmd:?}"
    );

    let deser_src = r#"
def load_obj(blob):
    raw_data = blob
    pickle.loads(raw_data)
"#;
    let deser =
        analyze_taint_security_for_files(&[("app/load.py", SupportedLanguage::Python, deser_src)]);
    assert!(
        deser.iter().any(|f| f.rule_id == "SEC-08"),
        "expected taint-backed SEC-08 unsafe deserialization, got {deser:?}"
    );
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn taint_sec_js_ts_tsx_and_go() {
    let js_pos = r#"
export function handler(user_id) {
    const sql = user_id;
    db.query(sql);
}
"#;
    for (path, lang) in [
        ("src/repo.js", SupportedLanguage::JavaScript),
        ("src/repo.ts", SupportedLanguage::TypeScript),
        ("src/repo.tsx", SupportedLanguage::Tsx),
    ] {
        let findings = analyze_taint_security_for_files(&[(path, lang, js_pos)]);
        assert!(
            findings.iter().any(|f| f.rule_id == "SEC-01"),
            "expected taint-backed SEC-01 for {lang}, got {findings:?}"
        );
    }

    let go_pos = r#"
package repo

func handler(user_id string) {
    sql := user_id
    db.Query(sql)
}
"#;
    let go_findings =
        analyze_taint_security_for_files(&[("pkg/repo.go", SupportedLanguage::Go, go_pos)]);
    assert!(
        go_findings.iter().any(|f| f.rule_id == "SEC-01"),
        "expected taint-backed SEC-01 for Go, got {go_findings:?}"
    );

    // Go cross-file taint through helper package
    let go_helper = r#"
package helper

func format_query(val string) string {
    tmp := val
    return tmp
}
"#;
    let go_caller = r#"
package main

import "example.com/app/helper"

func handler(user_id string) {
    sql := helper.format_query(user_id)
    db.Query(sql)
}
"#;
    let go_cross = analyze_taint_security_for_files(&[
        ("helper/helper.go", SupportedLanguage::Go, go_helper),
        ("main.go", SupportedLanguage::Go, go_caller),
    ]);
    assert!(
        go_cross
            .iter()
            .any(|f| f.rule_id == "SEC-01" && f.cross_file),
        "expected cross-file SEC-01 for Go, got {go_cross:?}"
    );
}
