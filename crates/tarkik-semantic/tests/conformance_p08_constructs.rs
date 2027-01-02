//! P0.8 Remaining Programming Constructs Conformance Suite (tracking issue #30).
//!
//! Covers:
//! - Explicit `ScopeKind::{Package, Namespace, Closure}` + capture recording
//! - Destructuring bindings (Python tuple unpacking, Rust tuple/struct, JS/TS/TSX object/array)
//! - Rust ownership, borrowing, and mutable bindings in DFG
//! - Per-node grammar mapping inventory across every active bundled grammar

use tarkik_core::{Position, Span, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::dfg::{extract_function_dfgs_with_language, DfgBindingKind};
use tarkik_semantic::{ScopeKind, ScopeTree};

fn span(sl: u32, el: u32, sb: usize, eb: usize) -> Span {
    Span::new(Position::new(sl, 1, sb), Position::new(el, 1, eb))
}

#[test]
fn p08_scope_kinds_package_namespace_closure_and_captures() {
    let interner = StringInterner::new();
    let cfg_sym = interner.intern("outer_cfg");
    let mut tree = ScopeTree::new(span(1, 50, 0, 500));
    let pkg = tree.enter_scope(ScopeKind::Package, None, span(1, 50, 0, 500));
    let ns = tree.enter_scope(ScopeKind::Namespace, None, span(2, 40, 10, 400));
    let cls = tree.enter_scope(ScopeKind::Closure, None, span(5, 10, 50, 120));

    tree.record_capture(cls, cfg_sym).expect("record_capture");
    assert_eq!(tree.get(pkg).expect("pkg").kind, ScopeKind::Package);
    assert_eq!(tree.get(ns).expect("ns").kind, ScopeKind::Namespace);
    let closure = tree.get(cls).expect("closure");
    assert_eq!(closure.kind, ScopeKind::Closure);
    assert!(
        closure.captures.contains(&cfg_sym),
        "expected captured outer_cfg on Closure scope, got {:?}",
        closure.captures
    );
}

#[test]
fn p08_destructuring_and_rust_ownership_basics() {
    let registry = LanguageRegistry::new();

    // Rust: tuple destructuring + mutable binding + borrow read
    let rs_src = r#"
pub fn rust_ownership(mut data: Vec<i32>) -> usize {
    let (a, b) = (1, 2);
    let borrowed = &data;
    data.push(a + b);
    borrowed.len()
}
"#;
    let rs_lang = registry
        .get(SupportedLanguage::Rust)
        .unwrap()
        .tree_sitter_language();
    let rs_dfgs =
        extract_function_dfgs_with_language(SupportedLanguage::Rust, rs_lang, rs_src.as_bytes())
            .expect("rust dfg");
    let rs_fn = rs_dfgs
        .iter()
        .find(|d| d.key.fn_name == "rust_ownership")
        .expect("rust_ownership");
    assert!(rs_fn.bindings.iter().any(|b| b.name == "a"));
    assert!(rs_fn.bindings.iter().any(|b| b.name == "b"));
    assert!(
        rs_fn
            .bindings
            .iter()
            .any(|b| b.name == "data" && b.kind == DfgBindingKind::Param),
        "expected param data binding: {:?}",
        rs_fn.bindings
    );
    assert!(rs_fn.bindings.iter().any(|b| b.name == "borrowed"));

    // Python: tuple unpacking
    let py_src = r#"
def py_unpack(pair):
    first, second = pair
    return first + second
"#;
    let py_lang = registry
        .get(SupportedLanguage::Python)
        .unwrap()
        .tree_sitter_language();
    let py_dfgs =
        extract_function_dfgs_with_language(SupportedLanguage::Python, py_lang, py_src.as_bytes())
            .expect("python dfg");
    let py_fn = py_dfgs
        .iter()
        .find(|d| d.key.fn_name == "py_unpack")
        .expect("py_unpack");
    assert!(py_fn.bindings.iter().any(|b| b.name == "first"));
    assert!(py_fn.bindings.iter().any(|b| b.name == "second"));
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn p08_js_ts_destructuring_and_grammar_node_inventory() {
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use tarkik_core::FileId;
    use tarkik_language::NodeCategory;
    use tarkik_parser::ParserPool;
    use tarkik_semantic::{SemanticAnalyzer, SymbolTable};

    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));

    // JS/TS object & array destructuring
    let js_src = r#"
export function destructure(user, items) {
    const { id, name } = user;
    const [first, second] = items;
    return [id, name, first, second];
}
"#;
    let ts_lang = registry
        .get(SupportedLanguage::JavaScript)
        .unwrap()
        .tree_sitter_language();
    let dfgs = extract_function_dfgs_with_language(
        SupportedLanguage::JavaScript,
        ts_lang,
        js_src.as_bytes(),
    )
    .expect("js dfg");
    let f = dfgs
        .iter()
        .find(|d| d.key.fn_name == "destructure")
        .expect("destructure");
    for expected in ["id", "name", "first", "second"] {
        assert!(
            f.bindings.iter().any(|b| b.name == expected),
            "missing destructured binding '{expected}': {:?}",
            f.bindings
        );
    }

    // TypeScript object & array destructuring with type annotations
    let ts_destruct_src = r#"
export function destructureTs(user: { id: number; name: string }, items: number[]) {
    const { id, name } = user;
    const [first, second] = items;
    return [id, name, first, second];
}
"#;
    let ts_grammar = registry
        .get(SupportedLanguage::TypeScript)
        .unwrap()
        .tree_sitter_language();
    let ts_dfgs = extract_function_dfgs_with_language(
        SupportedLanguage::TypeScript,
        ts_grammar,
        ts_destruct_src.as_bytes(),
    )
    .expect("ts dfg");
    let ts_fn = ts_dfgs
        .iter()
        .find(|d| d.key.fn_name == "destructureTs")
        .expect("destructureTs");
    for expected in ["id", "name", "first", "second"] {
        assert!(
            ts_fn.bindings.iter().any(|b| b.name == expected),
            "missing TS destructured binding '{expected}': {:?}",
            ts_fn.bindings
        );
    }

    // TSX component props destructuring
    let tsx_destruct_src = r#"
type CardProps = { title: string; active: boolean };
export function Card(props: CardProps) {
    const { title, active } = props;
    return active ? <h1>{title}</h1> : null;
}
"#;
    let tsx_grammar = registry
        .get(SupportedLanguage::Tsx)
        .unwrap()
        .tree_sitter_language();
    let tsx_dfgs = extract_function_dfgs_with_language(
        SupportedLanguage::Tsx,
        tsx_grammar,
        tsx_destruct_src.as_bytes(),
    )
    .expect("tsx dfg");
    let tsx_fn = tsx_dfgs
        .iter()
        .find(|d| d.key.fn_name == "Card")
        .expect("Card");
    for expected in ["title", "active"] {
        assert!(
            tsx_fn.bindings.iter().any(|b| b.name == expected),
            "missing TSX destructured prop binding '{expected}': {:?}",
            tsx_fn.bindings
        );
    }

    // TS abstract_method_signature indexed as Method + ABSTRACT flag
    let ts_src = r#"
export abstract class Service {
    abstract handle(req: string): void;
}
"#;
    let parsed = pool
        .parse_source(SupportedLanguage::TypeScript, ts_src)
        .expect("parse ts");
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(symbol_table, interner);
    let summary = analyzer
        .analyze_file(FileId::new(1), &parsed, ts_src.as_bytes())
        .expect("analyze ts");
    assert!(
        !summary.symbols.is_empty(),
        "expected TS abstract class & method symbols"
    );
    assert!(
        parsed.declarations.iter().any(|d| d.name == "handle"),
        "expected TS abstract_method_signature 'handle' in declarations: {:?}",
        parsed.declarations
    );

    // Per-node grammar mapping inventory across all bundled languages
    let languages = [
        SupportedLanguage::Rust,
        SupportedLanguage::Python,
        SupportedLanguage::JavaScript,
        SupportedLanguage::TypeScript,
        SupportedLanguage::Tsx,
        SupportedLanguage::Go,
        SupportedLanguage::Html,
        SupportedLanguage::Css,
    ];
    for lang in languages {
        let adapter = registry
            .get(lang)
            .unwrap_or_else(|| panic!("missing adapter for {lang}"));
        let ts_lang = adapter.tree_sitter_language();
        let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
        for id in 0..ts_lang.node_kind_count() as u16 {
            if !ts_lang.node_kind_is_named(id) {
                continue;
            }
            let Some(kind) = ts_lang.node_kind_for_id(id) else {
                continue;
            };
            let cat = match adapter.node_category(kind) {
                NodeCategory::Function
                | NodeCategory::Method
                | NodeCategory::ClassOrStruct
                | NodeCategory::TraitOrInterface
                | NodeCategory::Enum
                | NodeCategory::TypeAlias
                | NodeCategory::ConstOrStatic
                | NodeCategory::Macro
                | NodeCategory::Namespace
                | NodeCategory::ImplBlock => "declaration",
                NodeCategory::Import => "import",
                NodeCategory::Comment => "comment",
                NodeCategory::Other => "other",
            };
            *counts.entry(cat).or_default() += 1;
        }
        let total: usize = counts.values().sum();
        assert!(total > 0, "expected >0 named grammar nodes for {lang}");
        if !matches!(lang, SupportedLanguage::Html | SupportedLanguage::Css) {
            assert!(
                counts.get("declaration").copied().unwrap_or(0) > 0,
                "expected mapped declaration nodes for {lang}, got {counts:?}"
            );
        }
    }
}
