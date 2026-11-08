#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # CodeGraph Semantic
//!
//! Phase 3 Semantic Analysis, Lexical Scope Trees, Symbol Tables, and Reference Resolution
//! for the **CodeGraph Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. Source code is authoritative.
//! 2. Analysis is revision-aware.
//! 3. Analysis is incremental.
//! 4. Derived data is rebuildable.
//! 5. Unknown information remains unknown (`Confirmed`, `Inferred`, `Unresolved`).
//! 6. Context retrieval is progressive across 5 tiers.

/// Semantic analysis and scope error types.
pub mod error;
/// Hierarchical lexical scope trees and scope IDs.
pub mod scope;
/// Concurrent, multi-indexed repository symbol table.
pub mod symbol_table;
/// Syntactic reference representations and classifications.
pub mod reference;
/// Scope-aware reference resolution engine.
pub mod resolution;
/// Semantic analyzer coordinating syntax trees, scopes, and symbols.
pub mod analyzer;
/// Unified, three-phase semantic ingestion pipeline.
pub mod pipeline;

pub use analyzer::{SemanticAnalyzer, SemanticFileSummary, SymbolSpan};
pub use error::{SemanticError, SemanticResult};
pub use pipeline::{ProcessedFileReport, SemanticIngestionSummary, SemanticPipeline};
pub use reference::{Reference, ReferenceKind};
pub use resolution::ReferenceResolver;
pub use scope::{Scope, ScopeId, ScopeKind, ScopeTree};
pub use symbol_table::{SymbolRecord, SymbolTable};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use codegraph_core::{FileId, StringInterner};
    use codegraph_language::LanguageRegistry;
    use codegraph_parser::ParserPool;

    #[test]
    fn test_end_to_end_semantic_analysis_rust() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(Arc::clone(&registry));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

        let rust_code = r#"
pub struct PaymentGateway {
    api_key: String,
}

impl PaymentGateway {
    pub fn new(key: &str) -> Self {
        PaymentGateway { api_key: key.to_string() }
    }

    pub fn process_payment(&self, amount: u64) -> bool {
        self.validate(amount);
        true
    }

    fn validate(&self, amount: u64) -> bool {
        amount > 0
    }
}
"#;

        let parsed = pool
            .parse_source(codegraph_language::SupportedLanguage::Rust, rust_code)
            .expect("parse");

        let file_id = FileId::new(10);
        let summary = analyzer
            .analyze_file(file_id, &parsed, rust_code.as_bytes())
            .expect("analyze");

        // Verify scope tree
        assert!(summary.scope_tree.len() >= 3, "Must have root + struct/impl + methods");

        // Verify extracted symbols
        assert_eq!(summary.symbols.len(), 4, "Struct + 3 methods");
        assert_eq!(symbol_table.len(), 4);

        // Verify references extracted (validate call)
        assert!(!summary.references.is_empty(), "Must detect validate call");
        let validate_ref = summary
            .references
            .iter()
            .find(|r| interner.resolve(r.name).as_deref() == Some("validate"));
        assert!(validate_ref.is_some(), "Must extract reference to 'validate'");

        let r = validate_ref.unwrap();
        assert!(r.is_resolved(), "Reference to validate must be resolved");
        assert_eq!(r.confidence, codegraph_core::Confidence::Confirmed);
    }

    #[test]
    fn test_end_to_end_semantic_analysis_python() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(Arc::clone(&registry));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

        let py_code = r#"
class OrderService:
    def __init__(self, tax_rate: float):
        self.tax_rate = tax_rate

    def calculate_total(self, subtotal: float) -> float:
        tax = self.compute_tax(subtotal)
        return subtotal + tax

    def compute_tax(self, subtotal: float) -> float:
        return subtotal * self.tax_rate
"#;

        let parsed = pool
            .parse_source(codegraph_language::SupportedLanguage::Python, py_code)
            .expect("parse");

        let file_id = FileId::new(20);
        let summary = analyzer
            .analyze_file(file_id, &parsed, py_code.as_bytes())
            .expect("analyze");

        // Verify symbols
        assert_eq!(summary.symbols.len(), 4, "Class + 3 methods");

        // Verify reference to compute_tax
        let tax_ref = summary
            .references
            .iter()
            .find(|r| interner.resolve(r.name).as_deref() == Some("compute_tax"));
        assert!(tax_ref.is_some(), "Must extract reference to 'compute_tax'");
        let r = tax_ref.unwrap();
        assert!(r.is_resolved());
        assert_eq!(r.confidence, codegraph_core::Confidence::Confirmed);
    }
}

