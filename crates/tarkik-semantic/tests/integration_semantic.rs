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
