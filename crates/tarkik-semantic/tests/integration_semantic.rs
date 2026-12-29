//! Integration tests for Phase 3: Semantic Analysis, Scope Trees, and Reference Resolution.

use std::sync::Arc;
use tarkik_core::{Confidence, FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::ParserPool;
use tarkik_semantic::{SemanticAnalyzer, SymbolTable};

#[test]
fn test_cross_file_reference_resolution() {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    // File A: Defines PaymentService
    let file_a_code = r#"
pub struct PaymentService {
    merchant_id: String,
}

impl PaymentService {
    pub fn process_transaction(&self, amount: u64) -> bool {
        amount > 0
    }
}
"#;

    let parsed_a = pool
        .parse_source(SupportedLanguage::Rust, file_a_code)
        .expect("parse file A");

    let file_a_id = FileId::new(100);
    let summary_a = analyzer
        .analyze_file(file_a_id, &parsed_a, file_a_code.as_bytes())
        .expect("analyze file A");

    assert_eq!(summary_a.symbols.len(), 2, "Struct + method");

    // File B: Uses PaymentService
    let file_b_code = r#"
use crate::payment::PaymentService;

pub fn checkout(service: &PaymentService, total: u64) -> bool {
    service.process_transaction(total)
}
"#;

    let parsed_b = pool
        .parse_source(SupportedLanguage::Rust, file_b_code)
        .expect("parse file B");

    let file_b_id = FileId::new(101);
    let summary_b = analyzer
        .analyze_file(file_b_id, &parsed_b, file_b_code.as_bytes())
        .expect("analyze file B");

    // Find reference to process_transaction in File B
    let proc_ref = summary_b
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("process_transaction"));

    assert!(
        proc_ref.is_some(),
        "Must extract call to process_transaction"
    );
    let r = proc_ref.unwrap();
    assert!(
        r.is_resolved(),
        "Reference to process_transaction must be resolved"
    );
    assert_eq!(r.confidence, Confidence::Confirmed);

    // Verify resolved target matches method in File A
    let target = symbol_table
        .get(r.resolved_symbol.unwrap())
        .expect("target symbol");
    assert_eq!(target.file_id, file_a_id);
    assert_eq!(
        interner.resolve(target.name).as_deref(),
        Some("process_transaction")
    );
}

#[test]
fn test_scope_shadowing_resolution() {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    let python_code = r#"
# Global function
def calculate(val: int) -> int:
    return val * 2

class Worker:
    # Method shadows global calculate
    def calculate(self, val: int) -> int:
        return val + 10

    def execute(self) -> int:
        return self.calculate(5)
"#;

    let parsed = pool
        .parse_source(SupportedLanguage::Python, python_code)
        .expect("parse python");

    let file_id = FileId::new(200);
    let summary = analyzer
        .analyze_file(file_id, &parsed, python_code.as_bytes())
        .expect("analyze");

    // Inside Worker.execute, calculate should resolve to Worker.calculate, not global calculate
    let calc_ref = summary
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("calculate"));

    assert!(calc_ref.is_some());
    let r = calc_ref.unwrap();
    assert!(r.is_resolved());
    assert_eq!(r.confidence, Confidence::Confirmed);

    let target = symbol_table
        .get(r.resolved_symbol.unwrap())
        .expect("target");
    let qname = interner.resolve(target.qualified_name).expect("qname");
    assert_eq!(qname.as_ref(), "Worker.calculate");
}

#[test]
fn test_principle_5_ambiguity_stays_unknown() {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    // Module 1: Defines execute_job
    let mod1_code = "pub fn execute_job() -> bool { true }";
    let p1 = pool
        .parse_source(SupportedLanguage::Rust, mod1_code)
        .unwrap();
    analyzer
        .analyze_file(FileId::new(1), &p1, mod1_code.as_bytes())
        .unwrap();

    // Module 2: Also defines execute_job (duplicate name across project)
    let mod2_code = "pub fn execute_job() -> bool { false }";
    let p2 = pool
        .parse_source(SupportedLanguage::Rust, mod2_code)
        .unwrap();
    analyzer
        .analyze_file(FileId::new(2), &p2, mod2_code.as_bytes())
        .unwrap();

    // Module 3: Calls execute_job without explicit import
    let caller_code = r#"
pub fn run() {
    execute_job();
}
"#;
    let p3 = pool
        .parse_source(SupportedLanguage::Rust, caller_code)
        .unwrap();
    let summary3 = analyzer
        .analyze_file(FileId::new(3), &p3, caller_code.as_bytes())
        .unwrap();

    let job_ref = summary3
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("execute_job"))
        .expect("must find call");

    // Principle 5: Multiple candidates without explicit import MUST stay Unresolved!
    assert!(
        !job_ref.is_resolved(),
        "Ambiguous call must not guess target"
    );
    assert_eq!(job_ref.confidence, Confidence::Unresolved);
    assert_eq!(job_ref.resolved_symbol, None);
}

fn ref_names(
    summary: &tarkik_semantic::SemanticFileSummary,
    interner: &StringInterner,
) -> Vec<String> {
    summary
        .references
        .iter()
        .filter_map(|r| interner.resolve(r.name).map(|s| s.to_string()))
        .collect()
}

fn ref_count(
    summary: &tarkik_semantic::SemanticFileSummary,
    interner: &StringInterner,
    name: &str,
) -> usize {
    summary
        .references
        .iter()
        .filter(|r| interner.resolve(r.name).as_deref() == Some(name))
        .count()
}

fn tsx_registry() -> Option<Arc<LanguageRegistry>> {
    let registry = Arc::new(LanguageRegistry::new());
    if registry.get(SupportedLanguage::Tsx).is_some() {
        return Some(registry);
    }
    eprintln!(
        "skipping TSX semantic integration test: SupportedLanguage::Tsx not registered \
         (run with `--features bundled-extra-langs` to execute)"
    );
    None
}

#[test]
fn test_jsx_component_tags_and_member_expressions() {
    let Some(registry) = tsx_registry() else {
        return;
    };
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    let code = r#"
export function Layout() {
    return (
        <div className="shell">
            <span>Text</span>
            <Button />
            <Modal.Header>
                <Context.Provider>
                    <UI.Button.Icon />
                </Context.Provider>
            </Modal.Header>
        </div>
    );
}
"#;
    let parsed = pool
        .parse_source(SupportedLanguage::Tsx, code)
        .expect("parse tsx");
    let summary = analyzer
        .analyze_file(FileId::new(300), &parsed, code.as_bytes())
        .expect("analyze tsx");

    let names = ref_names(&summary, &interner);

    assert_eq!(
        ref_count(&summary, &interner, "Button"),
        1,
        "Button should be referenced once, got: {names:?}"
    );
    assert_eq!(
        ref_count(&summary, &interner, "Modal"),
        1,
        "Modal should be referenced once, got: {names:?}"
    );
    assert_eq!(
        ref_count(&summary, &interner, "Context"),
        1,
        "Context should be referenced once, got: {names:?}"
    );
    assert_eq!(
        ref_count(&summary, &interner, "UI"),
        1,
        "UI should be referenced once, got: {names:?}"
    );

    // Intrinsic tags and member property names must NOT be emitted
    for excluded in ["div", "span", "Header", "Provider", "Icon"] {
        assert_eq!(
            ref_count(&summary, &interner, excluded),
            0,
            "{excluded} must not be extracted as a reference, got: {names:?}"
        );
    }
}

#[test]
fn test_jsx_expressions_and_lexical_scope_exclusions() {
    let Some(registry) = tsx_registry() else {
        return;
    };
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    let code = r#"
export const UserCard = ({ user }) => (
    <div style={{ backgroundColor: bgColor }}>
        {user.name}
        <button onClick={handleClick}>Save</button>
        {isOpen && <Modal />}
        <Route element={<Dashboard />} />
        <ul>
            {items.map(item => <li>{item.name}</li>)}
        </ul>
    </div>
);
"#;
    let parsed = pool
        .parse_source(SupportedLanguage::Tsx, code)
        .expect("parse tsx");
    let summary = analyzer
        .analyze_file(FileId::new(301), &parsed, code.as_bytes())
        .expect("analyze tsx");

    let names = ref_names(&summary, &interner);

    for expected in [
        "bgColor",
        "handleClick",
        "isOpen",
        "Modal",
        "Route",
        "Dashboard",
        "items",
    ] {
        assert_eq!(
            ref_count(&summary, &interner, expected),
            1,
            "{expected} should be referenced exactly once, got: {names:?}"
        );
    }

    for excluded in [
        "user",
        "item",
        "name",
        "backgroundColor",
        "div",
        "button",
        "ul",
        "li",
        "onClick",
        "style",
        "element",
    ] {
        assert_eq!(
            ref_count(&summary, &interner, excluded),
            0,
            "{excluded} must be excluded, got: {names:?}"
        );
    }
}

#[test]
fn test_ecmascript_imports_dynamic_import_and_reexports() {
    let Some(registry) = tsx_registry() else {
        return;
    };
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    // Define Button and Page in separate files
    let button_code = "export function Button() { return <button />; }";
    let parsed_btn = pool
        .parse_source(SupportedLanguage::Tsx, button_code)
        .expect("parse Button");
    analyzer
        .analyze_file(FileId::new(400), &parsed_btn, button_code.as_bytes())
        .expect("analyze Button");

    let page_code = "export default function Page() { return <main />; }";
    let parsed_page = pool
        .parse_source(SupportedLanguage::Tsx, page_code)
        .expect("parse Page");
    analyzer
        .analyze_file(FileId::new(401), &parsed_page, page_code.as_bytes())
        .expect("analyze Page");

    // Barrel file with named re-export, default re-export, and star re-export
    let barrel_code = r#"
export { Button } from "./Button";
export { default as Page } from "./Page";
export * from "./components";
"#;
    let parsed_barrel = pool
        .parse_source(SupportedLanguage::Tsx, barrel_code)
        .expect("parse barrel");
    let barrel_summary = analyzer
        .analyze_file(FileId::new(402), &parsed_barrel, barrel_code.as_bytes())
        .expect("analyze barrel");

    let btn_ref = barrel_summary
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("Button"))
        .expect("Button re-export ref");
    assert_eq!(btn_ref.confidence, Confidence::Confirmed);

    let page_ref = barrel_summary
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("Page"))
        .expect("Page re-export ref");
    assert_eq!(page_ref.confidence, Confidence::Confirmed);

    // Consumer using static default, named, namespace imports, and dynamic import()
    let app_code = r#"
import Page from "./Page";
import { Button } from "./Button";
import * as UI from "./ui";

export function App() {
    const loadDash = () => import("./Dashboard");
    return (
        <div>
            <Page />
            <Button />
            <UI.Card />
        </div>
    );
}
"#;
    let parsed_app = pool
        .parse_source(SupportedLanguage::Tsx, app_code)
        .expect("parse app");
    let app_summary = analyzer
        .analyze_file(FileId::new(403), &parsed_app, app_code.as_bytes())
        .expect("analyze app");

    let names = ref_names(&app_summary, &interner);
    assert_eq!(
        ref_count(&app_summary, &interner, "import"),
        0,
        "dynamic import() must not emit a bogus call ref, got: {names:?}"
    );
    assert_eq!(ref_count(&app_summary, &interner, "Page"), 1);
    assert_eq!(ref_count(&app_summary, &interner, "Button"), 1);
    assert_eq!(ref_count(&app_summary, &interner, "UI"), 1);

    let app_btn = app_summary
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("Button"))
        .expect("Button ref in App");
    assert_eq!(app_btn.confidence, Confidence::Confirmed);

    let app_page = app_summary
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("Page"))
        .expect("Page ref in App");
    assert_eq!(app_page.confidence, Confidence::Confirmed);
}

#[test]
fn test_react19_value_refs_context_router_memo_and_exports() {
    let Some(registry) = tsx_registry() else {
        return;
    };
    let pool = ParserPool::new(Arc::clone(&registry));
    let interner = Arc::new(StringInterner::new());
    let symbol_table = Arc::new(SymbolTable::new());
    let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

    let code = r#"
import { Button as PrimaryButton } from "./Button";

const router = createBrowserRouter([
    { path: "/", Component: HomePage },
]);

const MemoCard = React.memo(RawCard);

function App() {
    const auth = useContext(AuthContext);
    const localTmp = auth.user;
    return <main>{localTmp && <PrimaryButton />}</main>;
}

export { Header };
export default App;
"#;
    let parsed = pool
        .parse_source(SupportedLanguage::Tsx, code)
        .expect("parse react19");
    let summary = analyzer
        .analyze_file(FileId::new(500), &parsed, code.as_bytes())
        .expect("analyze react19");

    let names = ref_names(&summary, &interner);

    for expected in [
        "createBrowserRouter",
        "HomePage",
        "React",
        "RawCard",
        "useContext",
        "AuthContext",
        "PrimaryButton",
        "Header",
        "App",
    ] {
        assert!(
            ref_count(&summary, &interner, expected) >= 1,
            "{expected} should be referenced, got: {names:?}"
        );
    }

    for excluded in ["auth", "localTmp", "user", "path", "Component", "main"] {
        assert_eq!(
            ref_count(&summary, &interner, excluded),
            0,
            "{excluded} must be excluded, got: {names:?}"
        );
    }
}
