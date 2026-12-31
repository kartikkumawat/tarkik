//! Real Executable Conformance Tests: Loops & Control Flow (P0, issue #30).
//!
//! Runs directly through `tarkik_parser::cfg` across Rust, Python, and
//! (under `bundled-extra-langs`) JavaScript, TypeScript, TSX, and Go.

use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::cfg::{
    extract_function_cfgs_with_language, CfgEdgeKind, CfgNodeKind, FunctionCfg,
};

fn extract_cfg(lang: SupportedLanguage, src: &str, fn_name: &str) -> FunctionCfg {
    let registry = LanguageRegistry::new();
    let ts_lang = registry
        .get(lang)
        .unwrap_or_else(|| panic!("grammar unavailable for {lang}"))
        .tree_sitter_language();
    let cfgs = extract_function_cfgs_with_language(lang, ts_lang, src.as_bytes())
        .unwrap_or_else(|e| panic!("CFG failed for {lang}: {e}"));
    cfgs.into_iter()
        .find(|c| c.key.fn_name == fn_name)
        .unwrap_or_else(|| panic!("missing function '{fn_name}' CFG for {lang}"))
}

fn assert_while_and_guard_return(lang: SupportedLanguage, src: &str) {
    let c = extract_cfg(lang, src, "while_demo");
    assert!(
        c.nodes
            .iter()
            .any(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. })),
        "expected LoopHeader in while_demo for {lang}"
    );
    assert!(
        c.edges.iter().any(|e| e.kind == CfgEdgeKind::LoopBack),
        "expected LoopBack edge in while_demo for {lang}"
    );
    assert!(
        c.edges.iter().any(|e| e.kind == CfgEdgeKind::EarlyReturn),
        "expected EarlyReturn guard edge in while_demo for {lang}"
    );
}

fn assert_nested_if_and_switch(lang: SupportedLanguage, src: &str) {
    let c = extract_cfg(lang, src, "branch_matrix");
    let branches = c
        .nodes
        .iter()
        .filter(|n| matches!(n.kind, CfgNodeKind::Branch { .. }))
        .count();
    assert!(
        branches >= 2,
        "expected >=2 Branch nodes in branch_matrix for {lang}, got {branches}"
    );
    assert!(
        c.edges.iter().any(|e| e.kind == CfgEdgeKind::TrueBranch),
        "expected TrueBranch in branch_matrix for {lang}"
    );
    assert!(
        c.edges.iter().any(|e| e.kind == CfgEdgeKind::FalseBranch),
        "expected FalseBranch in branch_matrix for {lang}"
    );
}

#[test]
fn conformance_while_guard_and_branches_rust_and_python() {
    assert_while_and_guard_return(
        SupportedLanguage::Rust,
        r#"
pub fn while_demo(mut n: i32) -> i32 {
    if n <= 0 {
        return 0;
    }
    while n > 1 {
        n -= 1;
    }
    n
}
"#,
    );
    assert_while_and_guard_return(
        SupportedLanguage::Python,
        r#"
def while_demo(n):
    if n <= 0:
        return 0
    while n > 1:
        n = n - 1
    return n
"#,
    );

    assert_nested_if_and_switch(
        SupportedLanguage::Rust,
        r#"
pub fn branch_matrix(x: i32) -> i32 {
    if x > 0 {
        match x {
            1 => 10,
            2 => 20,
            _ => 30,
        }
    } else {
        -1
    }
}
"#,
    );
    assert_nested_if_and_switch(
        SupportedLanguage::Python,
        r#"
def branch_matrix(x):
    if x > 0:
        if x == 1:
            return 10
        return 20
    return -1
"#,
    );
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn conformance_while_guard_and_branches_js_ts_tsx_go() {
    let js_while = r#"
export function while_demo(n) {
    if (n <= 0) {
        return 0;
    }
    while (n > 1) {
        n = n - 1;
    }
    return n;
}
"#;
    let ts_while = r#"
export function while_demo(n: number): number {
    if (n <= 0) {
        return 0;
    }
    while (n > 1) {
        n = n - 1;
    }
    return n;
}
"#;
    let go_while = r#"
package demo
func while_demo(n int) int {
    if n <= 0 {
        return 0
    }
    for n > 1 {
        n = n - 1
    }
    return n
}
"#;
    assert_while_and_guard_return(SupportedLanguage::JavaScript, js_while);
    assert_while_and_guard_return(SupportedLanguage::TypeScript, ts_while);
    assert_while_and_guard_return(SupportedLanguage::Tsx, ts_while);
    assert_while_and_guard_return(SupportedLanguage::Go, go_while);

    let js_branch = r#"
export function branch_matrix(x) {
    if (x > 0) {
        switch (x) {
            case 1: return 10;
            default: return 20;
        }
    }
    return -1;
}
"#;
    let go_branch = r#"
package demo
func branch_matrix(x int) int {
    if x > 0 {
        switch x {
        case 1:
            return 10
        default:
            return 20
        }
    }
    return -1
}
"#;
    assert_nested_if_and_switch(SupportedLanguage::JavaScript, js_branch);
    assert_nested_if_and_switch(SupportedLanguage::TypeScript, js_branch);
    assert_nested_if_and_switch(SupportedLanguage::Tsx, js_branch);
    assert_nested_if_and_switch(SupportedLanguage::Go, go_branch);

    // Also verify JS/TS/TSX do-while loop
    let js_dowhile = r#"
export function do_demo(n) {
    do {
        n = n - 1;
    } while (n > 0);
    return n;
}
"#;
    for lang in [
        SupportedLanguage::JavaScript,
        SupportedLanguage::TypeScript,
        SupportedLanguage::Tsx,
    ] {
        let c = extract_cfg(lang, js_dowhile, "do_demo");
        assert!(
            c.nodes
                .iter()
                .any(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. })),
            "expected LoopHeader for do-while in {lang}"
        );
    }
}
