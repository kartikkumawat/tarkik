//! Real Executable Conformance Tests: Unused Bindings, Shadowing, Closures & Functions (P0, issue #30).
//!
//! Runs through `tarkik_parser::dfg` and `ParserPool` across Rust, Python, and
//! (under `bundled-extra-langs`) JavaScript, TypeScript, TSX, and Go.

use std::sync::Arc;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::dfg::{extract_function_dfgs_with_language, FunctionDfg};
use tarkik_parser::ParserPool;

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

fn assert_unused_with_discard_suppression(lang: SupportedLanguage, src: &str) {
    let f = extract_dfg(lang, src, "unused_demo");
    let unused: Vec<&str> = f
        .unused_bindings()
        .iter()
        .map(|b| b.name.as_str())
        .collect();
    assert!(
        unused.contains(&"dead_local"),
        "expected 'dead_local' in unused_bindings for {lang}, got {unused:?}"
    );
    assert!(
        !unused.iter().any(|n| n.starts_with('_')),
        "expected '_'-prefixed discard suppressed for {lang}, got {unused:?}"
    );
    assert!(
        !unused.contains(&"used_local"),
        "expected 'used_local' not flagged unused for {lang}, got {unused:?}"
    );
}

fn assert_closure_capture_marks_escape(lang: SupportedLanguage, src: &str) {
    let f = extract_dfg(lang, src, "closure_demo");
    let captured = f
        .bindings
        .iter()
        .find(|b| b.name == "factor")
        .unwrap_or_else(|| panic!("missing 'factor' binding for {lang}"));
    assert!(
        captured.escapes_or_returned,
        "expected 'factor' captured by closure to set escapes_or_returned in {lang}, got {captured:?}"
    );
}

fn assert_declarations_extracted(lang: SupportedLanguage, src: &str, expected: &[&str]) {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(registry);
    let parsed = pool
        .parse_source(lang, src)
        .unwrap_or_else(|e| panic!("parse failed for {lang}: {e}"));
    let names: Vec<&str> = parsed
        .declarations
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    for exp in expected {
        assert!(
            names.contains(exp),
            "expected declaration '{exp}' for {lang}, got {names:?}"
        );
    }
}

#[test]
fn conformance_unused_closure_and_decls_rust_and_python() {
    assert_unused_with_discard_suppression(
        SupportedLanguage::Rust,
        r#"
pub fn unused_demo() -> i32 {
    let _skip = 1;
    let dead_local = 2;
    let used_local = 3;
    used_local
}
"#,
    );
    assert_unused_with_discard_suppression(
        SupportedLanguage::Python,
        r#"
def unused_demo():
    _skip = 1
    dead_local = 2
    used_local = 3
    return used_local
"#,
    );

    assert_closure_capture_marks_escape(
        SupportedLanguage::Rust,
        r#"
pub fn closure_demo(factor: i32) -> impl Fn(i32) -> i32 {
    move |x| x * factor
}
"#,
    );
    assert_closure_capture_marks_escape(
        SupportedLanguage::Python,
        r#"
def closure_demo(factor):
    return lambda x: x * factor
"#,
    );

    assert_declarations_extracted(
        SupportedLanguage::Rust,
        "pub struct Svc;\npub async fn fetch() -> i32 { 1 }\n",
        &["Svc", "fetch"],
    );
    assert_declarations_extracted(
        SupportedLanguage::Python,
        "class Svc:\n    pass\nasync def fetch():\n    return 1\n",
        &["Svc", "fetch"],
    );
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn conformance_unused_closure_and_decls_js_ts_tsx_go() {
    let js_unused = r#"
export function unused_demo() {
    const _skip = 1;
    const dead_local = 2;
    const used_local = 3;
    return used_local;
}
"#;
    let go_unused = r#"
package demo
func unused_demo() int {
    _ = 1
    dead_local := 2
    used_local := 3
    return used_local
}
"#;
    assert_unused_with_discard_suppression(SupportedLanguage::JavaScript, js_unused);
    assert_unused_with_discard_suppression(SupportedLanguage::TypeScript, js_unused);
    assert_unused_with_discard_suppression(SupportedLanguage::Tsx, js_unused);
    assert_unused_with_discard_suppression(SupportedLanguage::Go, go_unused);

    let js_closure = r#"
export function closure_demo(factor) {
    return (x) => x * factor;
}
"#;
    let go_closure = r#"
package demo
func closure_demo(factor int) func(int) int {
    return func(x int) int { return x * factor }
}
"#;
    assert_closure_capture_marks_escape(SupportedLanguage::JavaScript, js_closure);
    assert_closure_capture_marks_escape(SupportedLanguage::TypeScript, js_closure);
    assert_closure_capture_marks_escape(SupportedLanguage::Tsx, js_closure);
    assert_closure_capture_marks_escape(SupportedLanguage::Go, go_closure);

    assert_declarations_extracted(
        SupportedLanguage::JavaScript,
        "export class Svc {}\nexport const arrow = () => 1;\n",
        &["Svc", "arrow"],
    );
    assert_declarations_extracted(
        SupportedLanguage::TypeScript,
        "export class Svc {}\nexport const arrow = (): number => 1;\n",
        &["Svc", "arrow"],
    );
    assert_declarations_extracted(
        SupportedLanguage::Tsx,
        "export const Card = () => <div />;\nexport function Page() { return <Card />; }\n",
        &["Card", "Page"],
    );
    assert_declarations_extracted(
        SupportedLanguage::Go,
        "package demo\ntype Svc struct{}\nfunc Fetch() int { return 1 }\n",
        &["Svc", "Fetch"],
    );
}
