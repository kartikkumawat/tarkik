//! Integration test suite for Phase 10 Change Impact Analysis, Blast Radius, and Test Linkage.
//!
//! Validates:
//! - `TC-IMP-01`: Direct caller discovery (Depth 1) and blast radius calculation.
//! - `TC-IMP-02`: Transitive multi-hop caller reachability (Depth 2..5) across chained functions.
//! - `TC-IMP-03`: Local blast radius severity isolation (intra-file private helper, 0 external impact).
//! - `TC-IMP-04`: Subsystem blast radius severity (internal crate functions called across modules).
//! - `TC-IMP-05`: Breaking change detection on public APIs and exported functions.
//! - `TC-IMP-06`: Rust test linkage: links `#[test]` / `test_` functions with formatted `cargo test` command.
//! - `TC-IMP-07`: Python test linkage: links pytest test functions with formatted `pytest` command.
//! - `TC-IMP-08`: Recursive cycle tolerance: verifies loop prevention on self/mutual recursion.
//! - `TC-IMP-09`: Principle 5 confidence propagation: ensures inferred edges correctly downgrade confidence.
//! - `TC-IMP-10`: File-level aggregated impact: tests `analyze_file` and unified batch test runner synthesis.

use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, RevisionId, Span, StringInterner, SymbolId,
    SymbolKind, Visibility,
};
use tarkik_graph::{detect_cycles, GraphEdge, GraphNode, TarkikGraph};
use tarkik_impact::{ImpactAnalyzer, ImpactSeverity, TestFramework};
use tarkik_language::SupportedLanguage;
use tarkik_semantic::{
    ProcessedFileReport, ScopeId, ScopeTree, SemanticFileSummary, SymbolRecord, SymbolTable,
};

/// Helper to create a dummy `ProcessedFileReport`.
fn create_file_report(
    file_id: u32,
    relative_path: &str,
    language: SupportedLanguage,
) -> ProcessedFileReport {
    let dummy_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 500));
    ProcessedFileReport {
        relative_path: relative_path.to_string(),
        revision: RevisionId::new(
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        ),
        language,
        size_bytes: 1024,
        line_count: 50,
        semantic: SemanticFileSummary {
            file_id: FileId::new(file_id),
            scope_tree: ScopeTree::new(dummy_span),
            symbols: Vec::new(),
            references: Vec::new(),
            confirmed_references: 0,
            inferred_references: 0,
            unresolved_references: 0,
            external_references: 0,
        },
        imports: Vec::new(),
        oop_relations: Vec::new(),
        syntax_errors_count: 0,
    }
}

/// Helper to insert a symbol into both `SymbolTable` and `TarkikGraph`.
#[allow(clippy::too_many_arguments)]
fn add_symbol(
    interner: &StringInterner,
    symbol_table: &SymbolTable,
    graph: &mut TarkikGraph,
    id: u64,
    file_id: u32,
    name: &str,
    qname: &str,
    kind: SymbolKind,
    visibility: Visibility,
    sig: Option<&str>,
) -> SymbolId {
    let sym_id = SymbolId::new(id);
    let name_id = interner.intern(name);
    let qname_id = interner.intern(qname);

    let rec = SymbolRecord {
        id: sym_id,
        name: name_id,
        qualified_name: qname_id,
        kind,
        visibility,
        file_id: FileId::new(file_id),
        scope_id: ScopeId::new(1),
        span: Span::new(Position::new(10, 1, 100), Position::new(20, 1, 200)),
        confidence: Confidence::Confirmed,
        is_async: false,
        signature: sig.map(|s| s.to_string()),
        docstring: None,
    };

    symbol_table.insert(rec.clone());

    let node = GraphNode::new(
        sym_id,
        name_id,
        qname_id,
        kind,
        visibility,
        FileId::new(file_id),
        rec.span,
        Confidence::Confirmed,
        false,
    );
    graph.add_node(node);

    sym_id
}

/// Helper to connect caller to callee with an edge.
fn add_call(
    graph: &mut TarkikGraph,
    caller: SymbolId,
    callee: SymbolId,
    rel: RelationshipKind,
    conf: Confidence,
) {
    let edge = GraphEdge::new(rel, conf);
    graph.add_edge(caller, callee, edge).unwrap();
}

#[test]
fn test_imp_01_direct_caller_discovery_and_blast_radius() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/calc.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/processor.rs", SupportedLanguage::Rust),
        create_file_report(3, "src/metrics.rs", SupportedLanguage::Rust),
    ];

    let sym_calc = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "low_level_calc",
        "calc::low_level_calc",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_proc = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "process_data",
        "processor::process_data",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_metr = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        3,
        3,
        "compute_metrics",
        "metrics::compute_metrics",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    add_call(
        &mut graph,
        sym_proc,
        sym_calc,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );
    add_call(
        &mut graph,
        sym_metr,
        sym_calc,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_calc, 5).unwrap();

    assert_eq!(report.target_name, "low_level_calc");
    assert_eq!(report.direct_callers.len(), 2);
    assert_eq!(report.transitive_callers.len(), 0);
    assert_eq!(report.downstream_files.len(), 2);
    assert_eq!(report.severity, ImpactSeverity::Breaking);
    assert!(report.risk_score > 60.0);
}

#[test]
fn test_imp_02_transitive_multi_hop_caller_reachability() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/api.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/service.rs", SupportedLanguage::Rust),
        create_file_report(3, "src/repo.rs", SupportedLanguage::Rust),
        create_file_report(4, "src/db.rs", SupportedLanguage::Rust),
    ];

    let sym_api = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "api_handler",
        "api::api_handler",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_srv = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "service_layer",
        "service::service_layer",
        SymbolKind::Function,
        Visibility::Crate,
        None,
    );
    let sym_rep = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        3,
        3,
        "repository",
        "repo::repository",
        SymbolKind::Function,
        Visibility::Crate,
        None,
    );
    let sym_db = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        4,
        4,
        "db_query",
        "db::db_query",
        SymbolKind::Function,
        Visibility::Crate,
        None,
    );

    // Call chain: api -> service -> repo -> db
    add_call(
        &mut graph,
        sym_api,
        sym_srv,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );
    add_call(
        &mut graph,
        sym_srv,
        sym_rep,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );
    add_call(
        &mut graph,
        sym_rep,
        sym_db,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_db, 5).unwrap();

    assert_eq!(report.target_name, "db_query");
    // Direct caller: repo (depth 1)
    assert_eq!(report.direct_callers.len(), 1);
    assert_eq!(report.direct_callers[0].name, "repository");
    assert_eq!(report.direct_callers[0].depth, 1);

    // Transitive callers: service (depth 2), api (depth 3)
    assert_eq!(report.transitive_callers.len(), 2);
    let srv_caller = report
        .transitive_callers
        .iter()
        .find(|c| c.name == "service_layer")
        .unwrap();
    assert_eq!(srv_caller.depth, 2);
    let api_caller = report
        .transitive_callers
        .iter()
        .find(|c| c.name == "api_handler")
        .unwrap();
    assert_eq!(api_caller.depth, 3);

    assert_eq!(report.downstream_files.len(), 3);
}

#[test]
fn test_imp_03_local_severity_isolation() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![create_file_report(
        1,
        "src/utils.rs",
        SupportedLanguage::Rust,
    )];

    let sym_helper = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "format_error_msg",
        "utils::format_error_msg",
        SymbolKind::Function,
        Visibility::Private,
        None,
    );
    let sym_caller = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        1,
        "render_error",
        "utils::render_error",
        SymbolKind::Function,
        Visibility::Private,
        None,
    );

    // Internal caller within same file
    add_call(
        &mut graph,
        sym_caller,
        sym_helper,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_helper, 5).unwrap();

    assert_eq!(report.target_name, "format_error_msg");
    assert_eq!(report.severity, ImpactSeverity::Local);
    assert_eq!(report.downstream_files.len(), 0); // No external downstream files
    assert!(
        report.risk_score < 40.0,
        "Local impact risk score should be low"
    );
}

#[test]
fn test_imp_04_subsystem_severity() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/cache.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/worker.rs", SupportedLanguage::Rust),
    ];

    // Crate-internal function
    let sym_cache = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "sync_cache",
        "cache::sync_cache",
        SymbolKind::Function,
        Visibility::Crate,
        None,
    );
    let sym_work = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "run_worker",
        "worker::run_worker",
        SymbolKind::Function,
        Visibility::Crate,
        None,
    );

    add_call(
        &mut graph,
        sym_work,
        sym_cache,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_cache, 5).unwrap();

    assert_eq!(report.severity, ImpactSeverity::Subsystem);
    assert_eq!(report.downstream_files.len(), 1);
    assert_eq!(report.downstream_files[0].file_path, "src/worker.rs");
}

#[test]
fn test_imp_05_breaking_severity_on_public_api() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/auth.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/routes.rs", SupportedLanguage::Rust),
    ];

    let sym_auth = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "authenticate_token",
        "auth::authenticate_token",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_route = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "login_route",
        "routes::login_route",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    add_call(
        &mut graph,
        sym_route,
        sym_auth,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_auth, 5).unwrap();

    assert_eq!(report.severity, ImpactSeverity::Breaking);
    assert!(report.risk_score >= 60.0);
}

#[test]
fn test_imp_06_rust_test_linkage() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/validator.rs", SupportedLanguage::Rust),
        create_file_report(2, "tests/test_validator.rs", SupportedLanguage::Rust),
    ];

    let sym_val = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "validate_email",
        "validator::validate_email",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_test = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "test_validate_email_valid",
        "test_validator::test_validate_email_valid",
        SymbolKind::Function,
        Visibility::Private,
        Some("#[test] fn test_validate_email_valid()"),
    );

    add_call(
        &mut graph,
        sym_test,
        sym_val,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_val, 5).unwrap();

    assert_eq!(report.affected_tests.len(), 1);
    let t = &report.affected_tests[0];
    assert_eq!(t.test_name, "test_validate_email_valid");
    assert_eq!(t.framework, TestFramework::CargoTest);
    assert_eq!(t.hop_distance, 1);
    assert!(t
        .run_command
        .contains("cargo test --test test_validator test_validate_email_valid"));
    assert_eq!(
        report.recommended_test_command.as_deref(),
        Some("cargo test test_validate_email_valid")
    );
}

#[test]
fn test_imp_07_python_test_linkage() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/pricing.py", SupportedLanguage::Python),
        create_file_report(2, "tests/test_pricing.py", SupportedLanguage::Python),
    ];

    let sym_calc = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "calculate_discount",
        "pricing.calculate_discount",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_test = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "test_discount_zero",
        "tests.test_pricing.test_discount_zero",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    add_call(
        &mut graph,
        sym_test,
        sym_calc,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_calc, 5).unwrap();

    assert_eq!(report.affected_tests.len(), 1);
    let t = &report.affected_tests[0];
    assert_eq!(t.test_name, "test_discount_zero");
    assert_eq!(t.framework, TestFramework::PyTest);
    assert!(t
        .run_command
        .contains("pytest tests/test_pricing.py::test_discount_zero"));
    assert_eq!(
        report.recommended_test_command.as_deref(),
        Some("pytest tests/test_pricing.py::test_discount_zero")
    );
}

#[test]
fn test_imp_08_recursive_cycle_tolerance() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![create_file_report(
        1,
        "src/mutual.rs",
        SupportedLanguage::Rust,
    )];

    let sym_a = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "is_even",
        "mutual::is_even",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_b = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        1,
        "is_odd",
        "mutual::is_odd",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    // Mutual cycle: a calls b, b calls a
    add_call(
        &mut graph,
        sym_a,
        sym_b,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );
    add_call(
        &mut graph,
        sym_b,
        sym_a,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    assert_eq!(cycles.len(), 1);

    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    // Blast radius traversal must terminate safely without hanging or infinite loop
    let report = analyzer.analyze_symbol(sym_a, 10).unwrap();

    assert!(report.has_cycles);
    assert_eq!(report.direct_callers.len(), 1);
    assert_eq!(report.direct_callers[0].name, "is_odd");
}

#[test]
fn test_imp_09_confidence_propagation() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/entry.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/middle.rs", SupportedLanguage::Rust),
        create_file_report(3, "src/leaf.rs", SupportedLanguage::Rust),
    ];

    let sym_leaf = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        3,
        "leaf_fn",
        "leaf::leaf_fn",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_mid = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        2,
        "mid_fn",
        "middle::mid_fn",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let sym_ent = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        3,
        1,
        "ent_fn",
        "entry::ent_fn",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    // Confirmed edge: mid_fn -> leaf_fn
    add_call(
        &mut graph,
        sym_mid,
        sym_leaf,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );
    // Inferred edge: ent_fn -> mid_fn (e.g. dynamic resolution or heuristic)
    add_call(
        &mut graph,
        sym_ent,
        sym_mid,
        RelationshipKind::Calls,
        Confidence::Inferred,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    let report = analyzer.analyze_symbol(sym_leaf, 5).unwrap();

    assert_eq!(report.direct_callers[0].confidence, Confidence::Confirmed);
    assert_eq!(
        report.transitive_callers[0].confidence,
        Confidence::Inferred
    );
    // Overall confidence downgraded due to inferred path (Principle 5)
    assert_eq!(report.confidence, Confidence::Inferred);
}

#[test]
fn test_imp_10_file_level_aggregated_impact_and_batch_tests() {
    let interner = StringInterner::new();
    let symbol_table = SymbolTable::new();
    let mut graph = TarkikGraph::new();

    let files = vec![
        create_file_report(1, "src/billing.rs", SupportedLanguage::Rust),
        create_file_report(2, "src/checkout.rs", SupportedLanguage::Rust),
        create_file_report(3, "tests/test_billing.rs", SupportedLanguage::Rust),
        create_file_report(4, "tests/test_checkout.rs", SupportedLanguage::Rust),
    ];

    // Symbols in billing.rs
    let sym_charge = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        1,
        1,
        "charge_card",
        "billing::charge_card",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    let _sym_refund = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        2,
        1,
        "refund_payment",
        "billing::refund_payment",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );

    // Callers in checkout.rs
    let sym_chk = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        3,
        2,
        "process_checkout",
        "checkout::process_checkout",
        SymbolKind::Function,
        Visibility::Public,
        None,
    );
    add_call(
        &mut graph,
        sym_chk,
        sym_charge,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    // Tests in test_billing.rs
    let sym_t_charge = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        4,
        3,
        "test_charge_success",
        "test_billing::test_charge_success",
        SymbolKind::Function,
        Visibility::Private,
        Some("#[test] fn test_charge_success()"),
    );
    add_call(
        &mut graph,
        sym_t_charge,
        sym_charge,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    // Tests in test_checkout.rs
    let sym_t_chk = add_symbol(
        &interner,
        &symbol_table,
        &mut graph,
        5,
        4,
        "test_checkout_flow",
        "test_checkout::test_checkout_flow",
        SymbolKind::Function,
        Visibility::Private,
        Some("#[test] fn test_checkout_flow()"),
    );
    add_call(
        &mut graph,
        sym_t_chk,
        sym_chk,
        RelationshipKind::Calls,
        Confidence::Confirmed,
    );

    let cycles = detect_cycles(&graph);
    let analyzer = ImpactAnalyzer::new(&graph, &symbol_table, &interner, &files, &cycles);

    // Analyze entire file billing.rs
    let file_report = analyzer.analyze_file("src/billing.rs", 5).unwrap();

    assert_eq!(file_report.symbols_analyzed, 2);
    assert_eq!(file_report.severity, ImpactSeverity::Breaking);
    assert!(file_report.all_callers.len() >= 2);
    // Tests linked directly to charge_card + transitively through checkout
    assert!(file_report.affected_tests.len() >= 2);

    let batch_cmd = file_report.recommended_test_command.as_deref().unwrap();
    assert!(batch_cmd.contains("cargo test"));
    assert!(batch_cmd.contains("test_charge_success"));
    assert!(batch_cmd.contains("test_checkout_flow"));
}
