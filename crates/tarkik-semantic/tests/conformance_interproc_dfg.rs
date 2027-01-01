//! Executable P0.6 Conformance Suite: Interprocedural & Cross-File DFG + Taint Propagation.
//!
//! Covers Rust and Python under default features, and JavaScript, TypeScript, TSX, and Go
//! under `bundled-extra-langs`. Uses real `tarkik_parser` ASTs, `extract_function_dfgs_with_language`,
//! and `extract_rich_file_details` — zero mocked IR.

use std::collections::HashSet;
use std::sync::Arc;

use tarkik_core::{FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::dfg::extract_function_dfgs_with_language;
use tarkik_parser::ParserPool;
use tarkik_semantic::{
    build_interprocedural_dfg, extract_rich_file_details, summarize_function_dfg,
    trace_interprocedural_taint, FunctionDataFlowKey, InterprocEdgeKind, InterprocFileInput,
    InterprocTaintSink, InterprocTaintSource, SemanticAnalyzer, SymbolTable,
};

struct ParsedFixture {
    path: String,
    dfgs: Vec<tarkik_parser::dfg::FunctionDfg>,
    call_sites: Vec<tarkik_semantic::CallSiteRecord>,
    imports: Vec<tarkik_language::ImportInfo>,
}

fn parse_fixture(lang: SupportedLanguage, path: &str, src: &str, file_id: u32) -> ParsedFixture {
    let registry = Arc::new(LanguageRegistry::new());
    let ts_lang = registry
        .get(lang)
        .unwrap_or_else(|| panic!("grammar unavailable for {lang}"))
        .tree_sitter_language();
    let pool = ParserPool::new(registry);
    let parsed = pool
        .parse_source(lang, src)
        .unwrap_or_else(|e| panic!("parse failed for {path}: {e}"));
    let dfgs = extract_function_dfgs_with_language(lang, ts_lang, src.as_bytes())
        .unwrap_or_else(|e| panic!("dfg failed for {path}: {e}"));
    let fid = FileId::new(file_id);
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
    let semantic = analyzer
        .analyze_file(fid, &parsed, src.as_bytes())
        .unwrap_or_else(|e| panic!("semantic analysis failed for {path}: {e}"));
    let details = extract_rich_file_details(
        fid,
        &parsed,
        src.as_bytes(),
        &semantic,
        &symbol_table,
        &interner,
    );
    ParsedFixture {
        path: path.to_string(),
        dfgs,
        call_sites: details.call_sites,
        imports: parsed.imports,
    }
}

fn assert_cross_file_pipeline(
    lang: SupportedLanguage,
    helper_path: &str,
    helper_src: &str,
    caller_path: &str,
    caller_src: &str,
    source_line: u32,
    sink_line: u32,
) {
    let helper = parse_fixture(lang, helper_path, helper_src, 1);
    let caller = parse_fixture(lang, caller_path, caller_src, 2);

    let inputs = [
        InterprocFileInput {
            file_path: &helper.path,
            dfgs: &helper.dfgs,
            call_sites: &helper.call_sites,
            imports: &helper.imports,
        },
        InterprocFileInput {
            file_path: &caller.path,
            dfgs: &caller.dfgs,
            call_sites: &caller.call_sites,
            imports: &caller.imports,
        },
    ];

    let graph_a = build_interprocedural_dfg(&inputs);
    let graph_b = build_interprocedural_dfg(&inputs);
    assert_eq!(
        graph_a, graph_b,
        "interprocedural DFG must be deterministic for {lang}"
    );

    assert!(
        graph_a
            .edges
            .iter()
            .any(|e| e.kind == InterprocEdgeKind::CrossFileCallArgToParam),
        "expected CrossFileCallArgToParam edge for {lang}, got edges={:?}, unresolved={:?}, imports={:?}, calls={:?}",
        graph_a.edges,
        graph_a.unresolved_calls,
        caller.imports,
        caller.call_sites
    );
    assert!(
        graph_a
            .edges
            .iter()
            .any(|e| e.kind == InterprocEdgeKind::CrossFileReturnToCaller),
        "expected CrossFileReturnToCaller edge for {lang}, got edges={:?}",
        graph_a.edges
    );

    let handler_key = FunctionDataFlowKey {
        file_path: caller_path.to_string(),
        enclosing_type: None,
        fn_name: "handler".to_string(),
    };
    let helper_key = FunctionDataFlowKey {
        file_path: helper_path.to_string(),
        enclosing_type: None,
        fn_name: "wrap_input".to_string(),
    };

    let sources = vec![InterprocTaintSource {
        function: handler_key.clone(),
        binding: "raw".to_string(),
        line: source_line,
        label: "http_param".to_string(),
    }];
    let sinks = vec![InterprocTaintSink {
        function: handler_key.clone(),
        rule_id: "SEC-01".to_string(),
        line: sink_line,
        args: vec!["wrapped".to_string()],
    }];

    let flows = trace_interprocedural_taint(&graph_a, &sources, &sinks, &HashSet::new());
    assert_eq!(
        flows.len(),
        1,
        "expected 1 cross-file taint flow for {lang}, got {flows:?}"
    );
    assert!(
        flows[0].cross_file,
        "expected cross_file=true for {lang}: {:?}",
        flows[0]
    );

    // Sanitizer inside the helper parameter blocks propagation back to caller.
    let mut sanitized = HashSet::new();
    sanitized.insert((helper_key, "val".to_string()));
    let blocked = trace_interprocedural_taint(&graph_a, &sources, &sinks, &sanitized);
    assert!(
        blocked.is_empty(),
        "sanitizer inside helper must block cross-file taint for {lang}: {blocked:?}"
    );
}

#[test]
fn conformance_interproc_dfg_rust_and_python() {
    let rs_helper = r#"
pub fn wrap_input(val: &str) -> &str {
    let tmp = val;
    tmp
}
"#;
    let rs_caller = r#"
use crate::helper::wrap_input;

pub fn handler(raw: &str) -> &str {
    let wrapped = wrap_input(raw);
    wrapped
}
"#;
    assert_cross_file_pipeline(
        SupportedLanguage::Rust,
        "src/helper.rs",
        rs_helper,
        "src/caller.rs",
        rs_caller,
        4,
        6,
    );

    let py_helper = r#"
def wrap_input(val):
    tmp = val
    return tmp
"#;
    let py_caller = r#"
from helper import wrap_input

def handler(raw):
    wrapped = wrap_input(raw)
    return wrapped
"#;
    assert_cross_file_pipeline(
        SupportedLanguage::Python,
        "helper.py",
        py_helper,
        "caller.py",
        py_caller,
        4,
        6,
    );
}

#[test]
fn conformance_interproc_same_file_cycle_and_shadowing_rust_and_python() {
    // Mutual recursion terminates deterministically.
    let py_cycle = r#"
def ping(x):
    nxt = pong(x)
    return nxt

def pong(y):
    nxt = ping(y)
    return nxt
"#;
    let f = parse_fixture(SupportedLanguage::Python, "cycle.py", py_cycle, 1);
    let summary_ping = summarize_function_dfg("cycle.py", &f.dfgs[0]);
    assert!(summary_ping.params.contains(&"x".to_string()));
    let g = build_interprocedural_dfg(&[InterprocFileInput {
        file_path: "cycle.py",
        dfgs: &f.dfgs,
        call_sites: &f.call_sites,
        imports: &f.imports,
    }]);
    assert!(g
        .edges
        .iter()
        .any(|e| e.kind == InterprocEdgeKind::CallArgToParam));
    let sources = vec![InterprocTaintSource {
        function: FunctionDataFlowKey {
            file_path: "cycle.py".to_string(),
            enclosing_type: None,
            fn_name: "ping".to_string(),
        },
        binding: "x".to_string(),
        line: 2,
        label: "cycle_seed".to_string(),
    }];
    let sinks = vec![InterprocTaintSink {
        function: FunctionDataFlowKey {
            file_path: "cycle.py".to_string(),
            enclosing_type: None,
            fn_name: "pong".to_string(),
        },
        rule_id: "CYCLE-TEST".to_string(),
        line: 7,
        args: vec!["y".to_string()],
    }];
    let flows = trace_interprocedural_taint(&g, &sources, &sinks, &HashSet::new());
    assert_eq!(flows.len(), 1);
    assert!(!flows[0].cross_file);

    // Negative shadowing case: local binding shadows imported callee name.
    let py_helper = r#"
def wrap_input(val):
    return val
"#;
    let py_shadow = r#"
from helper import wrap_input

def handler(raw):
    wrap_input = raw
    res = wrap_input(raw)
    return res
"#;
    let helper = parse_fixture(SupportedLanguage::Python, "helper.py", py_helper, 1);
    let shadow = parse_fixture(SupportedLanguage::Python, "shadow.py", py_shadow, 2);
    let sg = build_interprocedural_dfg(&[
        InterprocFileInput {
            file_path: &helper.path,
            dfgs: &helper.dfgs,
            call_sites: &helper.call_sites,
            imports: &helper.imports,
        },
        InterprocFileInput {
            file_path: &shadow.path,
            dfgs: &shadow.dfgs,
            call_sites: &shadow.call_sites,
            imports: &shadow.imports,
        },
    ]);
    assert!(
        sg.edges.is_empty(),
        "shadowed local binding must not link to imported helper: {:?}",
        sg.edges
    );
    assert!(
        sg.unresolved_calls
            .iter()
            .any(|u| u.callee_name == "wrap_input" && u.reason == "shadowed_locally"),
        "expected shadowed_locally diagnostic, got {:?}",
        sg.unresolved_calls
    );
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn conformance_interproc_dfg_js_ts_tsx_go() {
    let js_helper = r#"
export function wrap_input(val) {
    const tmp = val;
    return tmp;
}
"#;
    let js_caller = r#"
import { wrap_input } from "./helper";

export function handler(raw) {
    const wrapped = wrap_input(raw);
    return wrapped;
}
"#;
    assert_cross_file_pipeline(
        SupportedLanguage::JavaScript,
        "helper.js",
        js_helper,
        "caller.js",
        js_caller,
        4,
        6,
    );

    let ts_helper = r#"
export function wrap_input(val: string): string {
    const tmp: string = val;
    return tmp;
}
"#;
    let ts_caller = r#"
import { wrap_input } from "./helper";

export function handler(raw: string): string {
    const wrapped: string = wrap_input(raw);
    return wrapped;
}
"#;
    assert_cross_file_pipeline(
        SupportedLanguage::TypeScript,
        "helper.ts",
        ts_helper,
        "caller.ts",
        ts_caller,
        4,
        6,
    );
    assert_cross_file_pipeline(
        SupportedLanguage::Tsx,
        "helper.tsx",
        ts_helper,
        "caller.tsx",
        ts_caller,
        4,
        6,
    );

    let go_helper = r#"
package helper

func wrap_input(val string) string {
    tmp := val
    return tmp
}
"#;
    let go_caller = r#"
package main

import "example.com/app/helper"

func handler(raw string) string {
    wrapped := helper.wrap_input(raw)
    return wrapped
}
"#;
    assert_cross_file_pipeline(
        SupportedLanguage::Go,
        "helper/helper.go",
        go_helper,
        "main.go",
        go_caller,
        6,
        8,
    );
}
