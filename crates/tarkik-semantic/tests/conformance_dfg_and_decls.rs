//! Real Executable Conformance Tests: Declarations, Reassignment, Branches & Taint (P0, issue #30).
//!
//! Runs directly through `tarkik_parser::dfg` and `tarkik_semantic::taint` across
//! Rust, Python, and (under `bundled-extra-langs`) JavaScript, TypeScript, TSX, and Go.

use std::collections::HashSet;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::dfg::{extract_function_dfgs_with_language, DfgAdvisoryKind, FunctionDfg};
use tarkik_semantic::{trace_intraprocedural_taint, TaintSink, TaintSource};

fn extract_dfg(lang: SupportedLanguage, src: &str, fn_name: &str) -> FunctionDfg {
    let registry = LanguageRegistry::new();
    let ts_lang = registry
        .get(lang)
        .unwrap_or_else(|| panic!("grammar unavailable for {lang}"))
        .tree_sitter_language();
    let dfgs = extract_function_dfgs_with_language(lang, ts_lang, src.as_bytes())
        .unwrap_or_else(|e| panic!("DFG failed for {lang}: {e}"));
    dfgs.into_iter()
        .find(|d| d.key.fn_name == fn_name)
        .unwrap_or_else(|| panic!("missing function '{fn_name}' DFG for {lang}"))
}

fn assert_reassignment_semantics(lang: SupportedLanguage, src: &str) {
    let f = extract_dfg(lang, src, "reassign_demo");
    let value = f
        .bindings
        .iter()
        .find(|b| b.name == "value")
        .unwrap_or_else(|| panic!("missing 'value' binding for {lang}"));
    assert!(
        !value.reassigned_lines.is_empty(),
        "expected reassignment recorded for 'value' in {lang}, got {value:?}"
    );
    assert!(
        value.uses.len() >= 2,
        "expected >=2 uses of 'value' across reassignment in {lang}, got {value:?}"
    );
    assert!(
        f.bindings.iter().any(|b| b.name == "result"),
        "expected 'result' binding in {lang}"
    );
    assert!(
        f.bindings.iter().any(|b| b.name == "final_val"),
        "expected 'final_val' binding in {lang}"
    );
}

fn assert_branch_override_no_false_dead_overwrite(lang: SupportedLanguage, src: &str) {
    let f = extract_dfg(lang, src, "branch_demo");
    let dead_overwrites: Vec<_> = f
        .advisories
        .iter()
        .filter(|a| a.kind == DfgAdvisoryKind::DeadOverwrite && a.variable == "out")
        .collect();
    assert!(
        dead_overwrites.is_empty(),
        "conditional branch override must not emit false DeadOverwrite for {lang}: {dead_overwrites:?}"
    );
}

fn assert_taint_and_sanitizer(
    lang: SupportedLanguage,
    src: &str,
    source_line: u32,
    sink_line: u32,
) {
    let f = extract_dfg(lang, src, "taint_demo");
    let sources = vec![TaintSource {
        binding: "raw_input".to_string(),
        line: source_line,
        label: "http_param".to_string(),
    }];
    let sinks = vec![TaintSink {
        rule_id: "SEC-01",
        line: sink_line,
        args: &["query"],
    }];
    let flows = trace_intraprocedural_taint(&f, &sources, &sinks, &HashSet::new());
    assert!(
        !flows.is_empty(),
        "expected taint flow raw_input -> query in {lang}, bindings={:?}",
        f.bindings
    );
    let mut sanitized = HashSet::new();
    sanitized.insert("copied".to_string());
    assert!(
        trace_intraprocedural_taint(&f, &sources, &sinks, &sanitized).is_empty(),
        "sanitizer on 'copied' must block taint flow in {lang}"
    );
}

#[test]
fn conformance_dfg_reassignment_branch_and_taint_rust_and_python() {
    let rs_reassign = r#"
pub fn reassign_demo() -> i32 {
    let mut value = 10;
    let result = value;
    value = 20;
    let final_val = value;
    result + final_val
}
"#;
    let py_reassign = r#"
def reassign_demo():
    value = 10
    result = value
    value = 20
    final_val = value
    return result + final_val
"#;
    assert_reassignment_semantics(SupportedLanguage::Rust, rs_reassign);
    assert_reassignment_semantics(SupportedLanguage::Python, py_reassign);

    let rs_branch = r#"
pub fn branch_demo(cond: bool) -> i32 {
    let mut out = 0;
    if cond {
        out = 42;
    }
    out
}
"#;
    let py_branch = r#"
def branch_demo(cond):
    out = 0
    if cond:
        out = 42
    return out
"#;
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::Rust, rs_branch);
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::Python, py_branch);

    let py_taint = r#"
def taint_demo(raw_input):
    copied = raw_input
    query = copied
    return query
"#;
    assert_taint_and_sanitizer(SupportedLanguage::Python, py_taint, 2, 5);
    let rs_taint = r#"
pub fn taint_demo(raw_input: &str) -> &str {
    let copied = raw_input;
    let query = copied;
    query
}
"#;
    assert_taint_and_sanitizer(SupportedLanguage::Rust, rs_taint, 2, 5);
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn conformance_dfg_reassignment_branch_and_taint_js_ts_tsx_go() {
    let js_reassign = r#"
export function reassign_demo() {
    let value = 10;
    const result = value;
    value = 20;
    const final_val = value;
    return result + final_val;
}
"#;
    let ts_reassign = r#"
export function reassign_demo(): number {
    let value: number = 10;
    const result: number = value;
    value = 20;
    const final_val: number = value;
    return result + final_val;
}
"#;
    let go_reassign = r#"
package demo
func reassign_demo() int {
    value := 10
    result := value
    value = 20
    final_val := value
    return result + final_val
}
"#;
    assert_reassignment_semantics(SupportedLanguage::JavaScript, js_reassign);
    assert_reassignment_semantics(SupportedLanguage::TypeScript, ts_reassign);
    assert_reassignment_semantics(SupportedLanguage::Tsx, ts_reassign);
    assert_reassignment_semantics(SupportedLanguage::Go, go_reassign);

    let js_branch = r#"
export function branch_demo(cond) {
    let out = 0;
    if (cond) {
        out = 42;
    }
    return out;
}
"#;
    let go_branch = r#"
package demo
func branch_demo(cond bool) int {
    out := 0
    if cond {
        out = 42
    }
    return out
}
"#;
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::JavaScript, js_branch);
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::TypeScript, js_branch);
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::Tsx, js_branch);
    assert_branch_override_no_false_dead_overwrite(SupportedLanguage::Go, go_branch);

    let js_taint = r#"
export function taint_demo(raw_input) {
    const copied = raw_input;
    const query = copied;
    return query;
}
"#;
    let go_taint = r#"
package demo
func taint_demo(raw_input string) string {
    copied := raw_input
    query := copied
    return query
}
"#;
    assert_taint_and_sanitizer(SupportedLanguage::JavaScript, js_taint, 2, 5);
    assert_taint_and_sanitizer(SupportedLanguage::TypeScript, js_taint, 2, 5);
    assert_taint_and_sanitizer(SupportedLanguage::Tsx, js_taint, 2, 5);
    assert_taint_and_sanitizer(SupportedLanguage::Go, go_taint, 3, 6);
}
