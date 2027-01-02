#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Semantic
//!
//! Phase 3 Semantic Analysis, Lexical Scope Trees, Symbol Tables, and Reference Resolution
//! for the **Tarkik Engine**.
//!
//! Complies with the 6 Core Architecture Principles:
//! 1. Source code is authoritative.
//! 2. Analysis is revision-aware.
//! 3. Analysis is incremental.
//! 4. Derived data is rebuildable.
//! 5. Unknown information remains unknown (`Confirmed`, `Inferred`, `Unresolved`).
//! 6. Context retrieval is progressive across 5 tiers.

/// Semantic analyzer coordinating syntax trees, scopes, and symbols.
pub mod analyzer;
/// Config, environment, and deployment parity extraction (`READS_ENV` / `DECLARES_ENV` / `EXPOSES_PORT`).
pub mod config_parity;
/// Lazy construct-specific checks (`loop.infinite_detection`, `fn.purity`, `err.swallowed_unhandled`).
pub mod construct_checks;
/// Database schema, ORM model, SQL query, and schema correlation engine.
pub mod database;
/// Rich developer details (parameters, defaults, call args, control flow, routes).
pub mod details;
/// Semantic analysis and scope error types.
pub mod error;
/// Lazy interprocedural and cross-file DFG summaries and taint propagation (P0.6).
pub mod interproc_dfg;
/// `tsconfig.json` / `jsconfig.json` path alias and module specifier resolution.
pub mod js_paths;
/// Lightweight OOP, trait, interface, and struct-embedding relationship extractor.
pub mod oop;
/// Unified, three-phase semantic ingestion pipeline.
pub mod pipeline;
/// Syntactic reference representations and classifications.
pub mod reference;
/// Scope-aware reference resolution engine.
pub mod resolution;
/// Hierarchical lexical scope trees and scope IDs.
pub mod scope;
/// Concurrent, multi-indexed repository symbol table.
pub mod symbol_table;
/// Foundational intra-procedural taint-tracking primitives for security analysis.
pub mod taint;

pub use analyzer::{SemanticAnalyzer, SemanticFileSummary, SymbolSpan};
pub use config_parity::{
    is_config_manifest_path, is_standard_runtime_env, ConfigParityFinding, ConfigParityIndex,
    ParitySeverity,
};
pub use construct_checks::{
    classify_rust_fn_purity, detect_swallowed_python_exceptions,
    detect_unconditional_infinite_loops,
};
pub use database::{
    correlate_db_operations, extract_file_database_artifacts, parse_sql_ddl_document, DbOperation,
    DbOperationKind, ExpectedFieldShape, FileDatabaseExtraction, SchemaField, SchemaKind,
    SchemaModel, ValidationRule,
};
pub use details::{
    extract_rich_file_details, sync_call_sites_with_references,
    sync_component_call_sites_with_references, BranchKind, CallSiteRecord, ComponentCallSiteRecord,
    ComponentProp, ControlFlowBranch, ParameterSpec, PassedArgument, RichFileDetails, RouteBinding,
    SymbolDetails,
};
pub use error::{SemanticError, SemanticResult};
pub use interproc_dfg::{
    build_interprocedural_dfg, summarize_function_dfg, trace_interprocedural_taint,
    FunctionDataFlowKey, FunctionDfgSummary, InterprocDfgGraph, InterprocEdgeKind,
    InterprocFileInput, InterprocFlowEdge, InterprocTaintFlow, InterprocTaintSink,
    InterprocTaintSource, UnresolvedCallFlow,
};
pub use js_paths::{
    JsPathAliasConfig, ModuleResolution, ModuleResolutionMode, ResolutionSource, UnresolvedReason,
};
pub use oop::{
    extract_oop_relations, infer_go_implicit_interfaces, GoInterfaceMethods, GoTypeMethodSet,
    OopRelation, OopRelationKind,
};
pub use pipeline::{
    DirtyProcessResult, DirtySourceFile, IncrementalDiscovery, ProcessedFileReport,
    SemanticIngestionSummary, SemanticPipeline,
};
pub use reference::{Reference, ReferenceKind};
pub use resolution::ReferenceResolver;
pub use scope::{Scope, ScopeId, ScopeKind, ScopeTree};
pub use symbol_table::{
    SymbolHotRecord, SymbolNameEntry, SymbolNameIndex, SymbolRecord, SymbolTable,
};
pub use taint::{trace_intraprocedural_taint, TaintFlow, TaintSink, TaintSource};

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tarkik_core::{FileId, StringInterner};
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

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
            .parse_source(tarkik_language::SupportedLanguage::Rust, rust_code)
            .expect("parse");

        let file_id = FileId::new(10);
        let summary = analyzer
            .analyze_file(file_id, &parsed, rust_code.as_bytes())
            .expect("analyze");

        // Verify scope tree
        assert!(
            summary.scope_tree.len() >= 3,
            "Must have root + struct/impl + methods"
        );

        // Verify extracted symbols
        assert_eq!(summary.symbols.len(), 4, "Struct + 3 methods");
        assert_eq!(symbol_table.len(), 4);

        // Verify references extracted (validate call)
        assert!(!summary.references.is_empty(), "Must detect validate call");
        let validate_ref = summary
            .references
            .iter()
            .find(|r| interner.resolve(r.name).as_deref() == Some("validate"));
        assert!(
            validate_ref.is_some(),
            "Must extract reference to 'validate'"
        );

        let r = validate_ref.unwrap();
        assert!(r.is_resolved(), "Reference to validate must be resolved");
        assert_eq!(r.confidence, tarkik_core::Confidence::Confirmed);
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
            .parse_source(tarkik_language::SupportedLanguage::Python, py_code)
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
        assert_eq!(r.confidence, tarkik_core::Confidence::Confirmed);
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_semantic_pipeline_go_typescript_and_javascript() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("server.go"),
            r#"package main

import "fmt"

type Handler interface {
    Serve() error
}

type Server struct{}

func (s *Server) Start() {
    fmt.Println("started")
}
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app.ts"),
            r#"import { helper } from "./util";

export class WebApp {
    boot(): void {
        helper();
    }
}
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("util.js"),
            r#"export function helper() {
    return 42;
}
"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Widget.tsx"),
            r#"export function Widget() {
    return <span>hi</span>;
}
"#,
        )
        .unwrap();

        let reg = Arc::new(LanguageRegistry::new());
        let pipeline = SemanticPipeline::new(reg);
        let summary = pipeline.ingest_repository(dir.path()).unwrap();
        assert_eq!(summary.source_files_analyzed, 4);

        let all_names: Vec<String> = pipeline
            .symbol_table()
            .all_records()
            .into_iter()
            .filter_map(|r| interner_resolve(&pipeline, r.qualified_name))
            .collect();
        assert!(
            all_names.contains(&"Server.Start".to_string()),
            "{all_names:?}"
        );
        assert!(all_names.contains(&"Handler".to_string()), "{all_names:?}");
        assert!(
            all_names.contains(&"WebApp.boot".to_string()),
            "{all_names:?}"
        );
        assert!(all_names.contains(&"helper".to_string()), "{all_names:?}");
        assert!(all_names.contains(&"Widget".to_string()), "{all_names:?}");
    }

    #[cfg(feature = "bundled-extra-langs")]
    fn interner_resolve(pipeline: &SemanticPipeline, id: tarkik_core::StringId) -> Option<String> {
        pipeline.interner().resolve(id).map(|s| s.to_string())
    }
}
