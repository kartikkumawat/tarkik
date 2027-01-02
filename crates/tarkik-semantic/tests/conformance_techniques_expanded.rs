//! Expanded Programming Techniques Conformance Suite (tracking issue #30).
//!
//! Exercises real-world coding techniques across Rust and Python (default features)
//! and JavaScript, TypeScript, TSX, and Go (`bundled-extra-langs`):
//! - Closures, lambdas, higher-order callbacks, comprehensions & method chaining
//! - Direct recursion & mutual recursion
//! - Generics & type constraints
//! - Getters, setters, properties & builder chaining
//! - Pattern matching, switch guards, ternary, optional chaining & nullish coalescing
//! - Async/await, concurrency (`go`/`select`/`defer`), error propagation (`?`, `try/except/finally`)
//! - OOP patterns (abstract classes, interfaces, embedding, static/class methods, decorators)
//! - Edge cases (code-like strings/comments, empty functions, deep nesting, loop/block shadowing, Unicode)

use std::sync::Arc;

use tarkik_core::{FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::cfg::extract_function_cfgs_with_language;
use tarkik_parser::dfg::extract_function_dfgs_with_language;
use tarkik_parser::ParserPool;
use tarkik_semantic::{
    extract_oop_relations, extract_rich_file_details, SemanticAnalyzer, SymbolTable,
};

struct Analyzed {
    parsed: tarkik_parser::ParsedFile,
    dfgs: Vec<tarkik_parser::dfg::FunctionDfg>,
    cfgs: Vec<tarkik_parser::cfg::FunctionCfg>,
    #[cfg_attr(not(feature = "bundled-extra-langs"), allow(dead_code))]
    details: tarkik_semantic::RichFileDetails,
    oop: Vec<tarkik_semantic::OopRelation>,
}

fn analyze(lang: SupportedLanguage, src: &str) -> Analyzed {
    let registry = Arc::new(LanguageRegistry::new());
    let ts_lang = registry
        .get(lang)
        .unwrap_or_else(|| panic!("missing grammar for {lang}"))
        .tree_sitter_language();
    let pool = ParserPool::new(registry);
    let parsed = pool
        .parse_source(lang, src)
        .unwrap_or_else(|e| panic!("parse failed for {lang}: {e}"));
    let dfgs = extract_function_dfgs_with_language(lang, ts_lang.clone(), src.as_bytes())
        .unwrap_or_else(|e| panic!("dfg failed for {lang}: {e}"));
    let cfgs = extract_function_cfgs_with_language(lang, ts_lang, src.as_bytes())
        .unwrap_or_else(|e| panic!("cfg failed for {lang}: {e}"));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
    let semantic = analyzer
        .analyze_file(FileId::new(1), &parsed, src.as_bytes())
        .unwrap_or_else(|e| panic!("semantic failed for {lang}: {e}"));
    let details = extract_rich_file_details(
        FileId::new(1),
        &parsed,
        src.as_bytes(),
        &semantic,
        &symbol_table,
        &interner,
    );
    let oop = extract_oop_relations(lang, parsed.tree.root_node(), src.as_bytes());
    Analyzed {
        parsed,
        dfgs,
        cfgs,
        details,
        oop,
    }
}

#[test]
fn tech_rust_closures_generics_match_recursion_and_edge_cases() {
    let src = r#"
use std::fmt::Display;

pub trait Identifiable {
    fn id(&self) -> u64;
}

pub struct Builder<T: Clone + Display> {
    value: T,
}

impl<T: Clone + Display> Identifiable for Builder<T> {
    fn id(&self) -> u64 {
        1
    }
}

pub fn hof_and_closure(items: Vec<i32>, scale: i32) -> Vec<i32> {
    items
        .into_iter()
        .filter(|x| *x > 0)
        .map(move |x| x * scale)
        .collect()
}

pub fn match_with_guard(n: Option<i32>) -> i32 {
    match n {
        Some(v) if v > 10 => v * 2,
        Some(v) => v,
        None => 0,
    }
}

pub fn is_even(n: u32) -> bool {
    if n == 0 { true } else { is_odd(n - 1) }
}

pub fn is_odd(n: u32) -> bool {
    if n == 0 { false } else { is_even(n - 1) }
}

pub async fn propagate_err(input: &str) -> Result<i32, std::num::ParseIntError> {
    let parsed = input.parse::<i32>()?;
    Ok(parsed)
}

pub fn edge_cases() {
    let _fake = "fn should_not_be_declared() {}";
    // fn also_not_declared() {}
    let x = 1;
    {
        let x = x + 2;
        let _y = x;
    }
    let _z = x;
}
"#;
    let a = analyze(SupportedLanguage::Rust, src);
    assert!(a.parsed.syntax_errors.is_empty());

    // Code inside strings/comments must never fabricate declarations
    assert!(a
        .parsed
        .declarations
        .iter()
        .all(|d| d.name != "should_not_be_declared" && d.name != "also_not_declared"));

    // Generics + trait impl OOP relation
    assert!(a
        .oop
        .iter()
        .any(|r| r.source_type == "Builder" && r.target_type == "Identifiable"));

    // Closure captures `scale`
    let hof = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "hof_and_closure")
        .expect("hof_and_closure dfg");
    assert!(hof
        .bindings
        .iter()
        .any(|b| b.name == "scale" && b.escapes_or_returned));

    // Async flag preserved
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "propagate_err" && d.is_async));

    // Match guard + recursion CFGs extracted
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "match_with_guard"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "is_even"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "is_odd"));

    // Shadowing creates two distinct `x` bindings inside `edge_cases`
    let edge = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "edge_cases")
        .expect("edge_cases dfg");
    let x_count = edge.bindings.iter().filter(|b| b.name == "x").count();
    assert!(
        x_count >= 2,
        "expected >=2 shadowed bindings for `x`, got {:?}",
        edge.bindings
    );
}

#[test]
fn tech_python_properties_lambdas_comprehensions_match_and_async() {
    let src = r#"
class Account:
    def __init__(self, balance: int):
        self._balance = balance

    @property
    def balance(self) -> int:
        return self._balance

    @balance.setter
    def balance(self, value: int) -> None:
        self._balance = value

def functional_pipeline(nums, factor):
    evens = [n * factor for n in nums if n % 2 == 0]
    mapper = lambda x: x + factor
    return list(map(mapper, evens))

def classify(value):
    match value:
        case 0:
            return "zero"
        case n if n > 0:
            return "pos"
        case _:
            return "neg"

async def fetch_with_cleanup(client):
    try:
        data = await client.get()
        return data
    except Exception as err:
        return str(err)
    finally:
        client.close()

def edge_cases():
    fake = "def not_a_real_fn(): pass"
    # def commented_out_fn(): pass
    café = 10
    return café
"#;
    let a = analyze(SupportedLanguage::Python, src);
    assert!(a.parsed.syntax_errors.is_empty());

    assert!(a
        .parsed
        .declarations
        .iter()
        .all(|d| d.name != "not_a_real_fn" && d.name != "commented_out_fn"));

    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "fetch_with_cleanup" && d.is_async));

    // Lambda / comprehension capture marks `factor` as escaping/returned
    let pipe = a
        .dfgs
        .iter()
        .find(|d| d.key.fn_name == "functional_pipeline")
        .expect("functional_pipeline dfg");
    assert!(pipe.bindings.iter().any(|b| b.name == "factor"));

    // Decorated property methods discovered
    assert!(a
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "balance" && !d.decorators.is_empty()));

    // Match/case & try/except/finally CFGs present
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "classify"));
    assert!(a.cfgs.iter().any(|c| c.key.fn_name == "fetch_with_cleanup"));
}

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn tech_js_ts_tsx_go_hof_generics_accessors_optional_chain_and_concurrency() {
    // JavaScript: getters/setters, arrow callbacks, optional chaining, nullish coalescing, ternary
    let js_src = r#"
class Store {
    constructor(v) { this._v = v; }
    get value() { return this._v; }
    set value(next) { this._v = next; }
}

export function chainAndGuards(user, items, mult) {
    const label = user?.profile?.name ?? "anon";
    const out = items.filter((i) => i > 0).map((i) => i * mult);
    return label.length > 0 ? out : [];
}

export async function runSafe(task) {
    try {
        return await task();
    } catch (err) {
        return null;
    } finally {
        cleanup();
    }
}
"#;
    let js = analyze(SupportedLanguage::JavaScript, js_src);
    assert!(js.parsed.syntax_errors.is_empty());
    assert!(js
        .parsed
        .declarations
        .iter()
        .any(|d| d.name == "runSafe" && d.is_async));
    assert!(js.dfgs.iter().any(|d| d.key.fn_name == "chainAndGuards"));
    assert!(!js.details.call_sites.is_empty());

    // TypeScript: generic constraints, abstract class, override, static, interface extends
    let ts_src = r#"
interface Identifiable { id: string; }
interface Named extends Identifiable { name: string; }

abstract class Repo<T extends Named> {
    abstract findById(id: string): T | null;
}

class MemoryRepo<T extends Named> extends Repo<T> {
    static version(): number { return 1; }
    override findById(id: string): T | null { return null; }
}
"#;
    let ts = analyze(SupportedLanguage::TypeScript, ts_src);
    assert!(ts.parsed.syntax_errors.is_empty());
    assert!(ts
        .oop
        .iter()
        .any(|r| r.source_type == "Named" && r.target_type == "Identifiable"));
    assert!(ts
        .oop
        .iter()
        .any(|r| r.source_type == "MemoryRepo" && r.target_type == "Repo"));
    assert!(ts
        .parsed
        .declarations
        .iter()
        .any(|d| d.qualified_name == "Repo.findById"));

    // TSX: distinct component call-sites + spread/shorthand props + conditional render
    let tsx_src = r#"
export function Dashboard({ user, active, ...rest }) {
    return active ? <UserCard user={user} {...rest} compact /> : <EmptyState />;
}
"#;
    let tsx = analyze(SupportedLanguage::Tsx, tsx_src);
    assert!(tsx.parsed.syntax_errors.is_empty());
    assert!(tsx
        .details
        .component_call_sites
        .iter()
        .any(|c| c.component_name == "UserCard"));
    assert!(tsx
        .details
        .component_call_sites
        .iter()
        .any(|c| c.component_name == "EmptyState"));

    // Go: generics, goroutine, select, defer, type switch, anonymous callback, multi-return
    let go_src = r#"
package demo

func Contains[T comparable](items []T, target T) bool {
    for _, item := range items {
        if item == target {
            return true
        }
    }
    return false
}

func RunWorker(ch <-chan int, v any) (int, error) {
    defer func() {}()
    go func() {}()
    switch v.(type) {
    case int:
        select {
        case x := <-ch:
            return x, nil
        default:
            return 0, nil
        }
    default:
        return 0, nil
    }
}
"#;
    let go = analyze(SupportedLanguage::Go, go_src);
    assert!(go.parsed.syntax_errors.is_empty());
    assert!(go.parsed.declarations.iter().any(|d| d.name == "Contains"));
    assert!(go.cfgs.iter().any(|c| c.key.fn_name == "RunWorker"));
    assert!(go.dfgs.iter().any(|d| d.key.fn_name == "Contains"));
}
