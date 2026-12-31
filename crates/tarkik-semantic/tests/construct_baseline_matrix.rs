//! P0.1 Baseline Construct Fixture Matrix (PR 2, tracking issue #30).
//!
//! Exercises equivalent programming constructs across Tarkik's executable languages
//! (`rust`, `python`, and under `bundled-extra-langs`: `javascript`, `typescript`,
//! `tsx`, `go`) plus declarative rejection (`css`, `html`) through the real
//! `ParserPool -> CFG / DFG / SemanticAnalyzer / ScopeTree` pipeline.

use std::sync::Arc;
use tarkik_core::{FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::cfg::{extract_function_cfgs_with_language, CfgEdgeKind, CfgNodeKind};
use tarkik_parser::dfg::extract_function_dfgs_with_language;
use tarkik_parser::ParserPool;
use tarkik_semantic::{ScopeId, ScopeKind, SemanticAnalyzer, SymbolTable};

fn get_ts_lang(registry: &LanguageRegistry, lang: SupportedLanguage) -> tree_sitter::Language {
    registry
        .get(lang)
        .unwrap_or_else(|| panic!("grammar unavailable for {lang}"))
        .tree_sitter_language()
}

fn check_cfg_loops_and_branches(lang: SupportedLanguage, source: &str) {
    let registry = LanguageRegistry::new();
    let ts_lang = get_ts_lang(&registry, lang);
    let cfgs = extract_function_cfgs_with_language(lang, ts_lang, source.as_bytes())
        .unwrap_or_else(|e| panic!("CFG extraction failed for {lang}: {e}"));
    assert!(
        !cfgs.is_empty(),
        "expected at least one function CFG for {lang}"
    );

    let has_loop = cfgs.iter().any(|c| {
        c.nodes
            .iter()
            .filter(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. }))
            .count()
            >= 2
    });
    assert!(
        has_loop,
        "expected nested LoopHeader nodes (>=2) in {lang} CFG"
    );

    let has_branch = cfgs.iter().any(|c| {
        c.nodes
            .iter()
            .any(|n| matches!(n.kind, CfgNodeKind::Branch { .. }))
    });
    assert!(has_branch, "expected Branch node in {lang} CFG");

    let has_break = cfgs
        .iter()
        .any(|c| c.edges.iter().any(|e| e.kind == CfgEdgeKind::Break));
    assert!(has_break, "expected Break edge in {lang} CFG");

    let has_continue = cfgs
        .iter()
        .any(|c| c.edges.iter().any(|e| e.kind == CfgEdgeKind::Continue));
    assert!(has_continue, "expected Continue edge in {lang} CFG");

    let has_return = cfgs.iter().any(|c| {
        c.nodes
            .iter()
            .any(|n| matches!(n.kind, CfgNodeKind::Return { .. }))
    });
    assert!(has_return, "expected Return node in {lang} CFG");
}

fn check_dfg_bindings(lang: SupportedLanguage, source: &str) {
    let registry = LanguageRegistry::new();
    let ts_lang = get_ts_lang(&registry, lang);
    let dfgs = extract_function_dfgs_with_language(lang, ts_lang, source.as_bytes())
        .unwrap_or_else(|e| panic!("DFG extraction failed for {lang}: {e}"));
    assert!(
        !dfgs.is_empty(),
        "expected at least one function DFG for {lang}"
    );
    let total_bindings: usize = dfgs.iter().map(|d| d.bindings.len()).sum();
    assert!(
        total_bindings >= 2,
        "expected >=2 DFG bindings for {lang}, got {total_bindings}"
    );
}

fn check_scopes(lang: SupportedLanguage, source: &str, file_id: u32) {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
    let parsed = pool
        .parse_source(lang, source)
        .unwrap_or_else(|e| panic!("parse failed for {lang}: {e}"));
    let summary = analyzer
        .analyze_file(FileId::new(file_id), &parsed, source.as_bytes())
        .unwrap_or_else(|e| panic!("semantic analyze failed for {lang}: {e}"));
    let has_global = (0..summary.scope_tree.len())
        .filter_map(|i| summary.scope_tree.get(ScopeId::new(i as u32)))
        .any(|s| s.kind == ScopeKind::Global);
    let has_fn = (0..summary.scope_tree.len())
        .filter_map(|i| summary.scope_tree.get(ScopeId::new(i as u32)))
        .any(|s| s.kind == ScopeKind::FunctionOrMethod);
    assert!(has_global, "expected Global scope for {lang}");
    assert!(has_fn, "expected FunctionOrMethod scope for {lang}");
}

const RUST_LOOPS: &str = r#"
pub fn compute(items: &[i32]) -> i32 {
    let mut total = 0;
    for i in items {
        for j in 0..3 {
            if j == 1 {
                continue;
            }
            if *i < 0 {
                break;
            }
            if total > 100 {
                return total;
            }
            total += i + j;
        }
    }
    total
}
"#;

const PYTHON_LOOPS: &str = r#"
def compute(items):
    total = 0
    for i in items:
        for j in range(3):
            if j == 1:
                continue
            if i < 0:
                break
            if total > 100:
                return total
            total = total + i + j
    return total
"#;

#[test]
fn baseline_rust_and_python_cfg_dfg_and_scopes() {
    check_cfg_loops_and_branches(SupportedLanguage::Rust, RUST_LOOPS);
    check_dfg_bindings(SupportedLanguage::Rust, RUST_LOOPS);
    check_scopes(SupportedLanguage::Rust, RUST_LOOPS, 1);

    check_cfg_loops_and_branches(SupportedLanguage::Python, PYTHON_LOOPS);
    check_dfg_bindings(SupportedLanguage::Python, PYTHON_LOOPS);
    check_scopes(SupportedLanguage::Python, PYTHON_LOOPS, 2);
}

#[test]
fn baseline_declarative_css_and_html_reject_cfg_dfg() {
    let registry = LanguageRegistry::new();
    for (lang, src) in [
        (SupportedLanguage::Css, "body { color: red; }"),
        (SupportedLanguage::Html, "<html><body>hi</body></html>"),
    ] {
        let ts_lang = get_ts_lang(&registry, lang);
        assert!(
            extract_function_cfgs_with_language(lang, ts_lang.clone(), src.as_bytes()).is_err(),
            "{lang} should reject CFG extraction"
        );
        assert!(
            extract_function_dfgs_with_language(lang, ts_lang, src.as_bytes()).is_err(),
            "{lang} should reject DFG extraction"
        );
    }
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn baseline_js_ts_tsx_go_cfg_dfg_and_scopes() {
    let js_src = r#"
export function compute(items) {
    let total = 0;
    for (const i of items) {
        for (let j = 0; j < 3; j++) {
            if (j === 1) { continue; }
            if (i < 0) { break; }
            if (total > 100) { return total; }
            total = total + i + j;
        }
    }
    return total;
}
"#;
    let ts_src = r#"
export function compute(items: number[]): number {
    let total: number = 0;
    for (const i of items) {
        for (let j = 0; j < 3; j++) {
            if (j === 1) { continue; }
            if (i < 0) { break; }
            if (total > 100) { return total; }
            total = total + i + j;
        }
    }
    return total;
}
"#;
    let tsx_src = r#"
export function compute(items: number[]): number {
    let total: number = 0;
    for (const i of items) {
        for (let j = 0; j < 3; j++) {
            if (j === 1) { continue; }
            if (i < 0) { break; }
            if (total > 100) { return total; }
            total = total + i + j;
        }
    }
    return total;
}
export function Badge({ label }: { label: string }) {
    return <span>{label}</span>;
}
"#;
    let go_src = r#"
package sample

func Compute(items []int) int {
    total := 0
    for _, i := range items {
        for j := 0; j < 3; j++ {
            if j == 1 {
                continue
            }
            if i < 0 {
                break
            }
            if total > 100 {
                return total
            }
            total = total + i + j
        }
    }
    return total
}
"#;
    for (fid, (lang, src)) in [
        (SupportedLanguage::JavaScript, js_src),
        (SupportedLanguage::TypeScript, ts_src),
        (SupportedLanguage::Tsx, tsx_src),
        (SupportedLanguage::Go, go_src),
    ]
    .into_iter()
    .enumerate()
    {
        check_cfg_loops_and_branches(lang, src);
        check_dfg_bindings(lang, src);
        check_scopes(lang, src, 10 + fid as u32);
    }
}
