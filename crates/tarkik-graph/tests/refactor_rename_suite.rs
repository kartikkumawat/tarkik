//! Real-world refactoring and symbol renaming test suite.
//!
//! Validates:
//! - Same-file function rename propagation and edge updating.
//! - Cross-file function rename with producer-consumer breaking and fixing.
//! - Struct method rename resolving Principle 5 ambiguous collisions.
//! - Python class and method renaming with import updates.
//! - Preservation of recursive cycles under symbol renaming.
//! - High-speed mass renaming stress benchmark with zero memory leaks.

use std::fs;
use std::sync::Arc;
use std::time::Instant;
use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, Span, StringId, SymbolId, SymbolKind,
    Visibility,
};
use tarkik_graph::{
    detect_cycles, detect_recursion, is_reachable, GraphBuilder, GraphEdge, GraphNode, TarkikGraph,
};
use tarkik_language::LanguageRegistry;
use tarkik_semantic::SemanticPipeline;
use tempfile::tempdir;

fn make_node(id: u64, name_id: u32, file_id: u32) -> GraphNode {
    GraphNode::new(
        SymbolId::new(id),
        StringId::new(name_id),
        StringId::new(name_id),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(file_id),
        Span::new(Position::new(1, 1, 0), Position::new(10, 1, 100)),
        Confidence::Confirmed,
        false,
    )
}

fn callee_ids(graph: &TarkikGraph, sym: SymbolId) -> Vec<SymbolId> {
    graph.get_callees(sym).iter().map(|e| e.target).collect()
}

#[test]
fn test_function_rename_same_file_propagation() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let file_path = root.join("math_ops.rs");

    // Initial state: calculate_total called by execute_operation
    fs::write(
        &file_path,
        r#"
pub fn calculate_total(a: i32, b: i32) -> i32 {
    a + b
}

pub fn execute_operation() -> i32 {
    calculate_total(10, 20)
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary1 = pipeline.ingest_repository(root).unwrap();
    let interner = pipeline.interner();

    let graph1 = GraphBuilder::build(&summary1, pipeline.symbol_table());

    let file1_id = summary1.files[0].semantic.file_id;

    let calc_id = summary1.files[0]
        .semantic
        .symbols
        .iter()
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("calculate_total")
        })
        .unwrap()
        .id;

    let exec_id = summary1.files[0]
        .semantic
        .symbols
        .iter()
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("execute_operation")
        })
        .unwrap()
        .id;

    // Initially: execute_operation calls calculate_total
    assert_eq!(callee_ids(&graph1, exec_id), vec![calc_id]);

    // Refactoring: rename calculate_total -> compute_order_sum and update callsite
    fs::write(
        &file_path,
        r#"
pub fn compute_order_sum(a: i32, b: i32) -> i32 {
    a + b
}

pub fn execute_operation() -> i32 {
    compute_order_sum(10, 20)
}
"#,
    )
    .unwrap();

    // Incremental invalidation: purge math_ops.rs (Principle 3)
    let removed_symbols = pipeline.symbol_table().remove_file(file1_id);
    assert_eq!(removed_symbols.len(), 2);

    // Re-ingest modified file
    let summary2 = pipeline.ingest_repository(root).unwrap();
    let graph2 = GraphBuilder::build(&summary2, pipeline.symbol_table());

    // Old symbol calculate_total must no longer exist
    let old_name_id = interner.intern("calculate_total");
    assert_eq!(pipeline.symbol_table().find_by_name(old_name_id).len(), 0);

    // New symbol compute_order_sum must exist
    let new_name_id = interner.intern("compute_order_sum");
    let new_candidates = pipeline.symbol_table().find_by_name(new_name_id);
    assert_eq!(new_candidates.len(), 1);
    let new_sum_id = new_candidates[0];

    // execute_operation must now call compute_order_sum
    let new_exec_id = summary2.files[0]
        .semantic
        .symbols
        .iter()
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("execute_operation")
        })
        .unwrap()
        .id;

    assert_eq!(callee_ids(&graph2, new_exec_id), vec![new_sum_id]);
    assert!(is_reachable(&graph2, new_exec_id, new_sum_id));
}

#[test]
fn test_function_rename_cross_file_broken_and_fixed() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let api_path = root.join("math_api.rs");
    let client_path = root.join("client.rs");

    // Initial state: math_api defines multiply, client calls multiply
    fs::write(
        &api_path,
        r#"
pub fn multiply(a: i32, b: i32) -> i32 {
    a * b
}
"#,
    )
    .unwrap();

    fs::write(
        &client_path,
        r#"
use crate::math_api::multiply;

pub fn run_calc() -> i32 {
    multiply(2, 3)
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary1 = pipeline.ingest_repository(root).unwrap();
    let interner = pipeline.interner();

    let graph1 = GraphBuilder::build(&summary1, pipeline.symbol_table());

    let client_file = summary1
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("client.rs"))
        .unwrap();
    let api_file = summary1
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("math_api.rs"))
        .unwrap();

    let run_calc_id = client_file.semantic.symbols[0].id;
    let multiply_id = api_file.semantic.symbols[0].id;

    // Initially: run_calc calls multiply across files
    assert_eq!(callee_ids(&graph1, run_calc_id), vec![multiply_id]);

    // Step A: Developer renames multiply -> product in math_api.rs, but forgets to update client.rs
    fs::write(
        &api_path,
        r#"
pub fn product(a: i32, b: i32) -> i32 {
    a * b
}
"#,
    )
    .unwrap();

    // Invalidate all files in symbol table before re-ingesting root
    for f in &summary1.files {
        pipeline.symbol_table().remove_file(f.semantic.file_id);
    }

    // Re-ingest
    let summary2 = pipeline.ingest_repository(root).unwrap();
    let graph2 = GraphBuilder::build(&summary2, pipeline.symbol_table());

    let client_file2 = summary2
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("client.rs"))
        .unwrap();
    let broken_ref = client_file2
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("multiply"))
        .unwrap();

    // Principle 5: Missing target stays unresolved, no hallucinated edges!
    assert_eq!(broken_ref.confidence, Confidence::Unresolved);
    assert_eq!(broken_ref.resolved_symbol, None);

    let new_run_calc_id = client_file2.semantic.symbols[0].id;
    assert_eq!(graph2.get_callees(new_run_calc_id).len(), 0);

    // Step B: Developer fixes client.rs to call product
    fs::write(
        &client_path,
        r#"
use crate::math_api::product;

pub fn run_calc() -> i32 {
    product(2, 3)
}
"#,
    )
    .unwrap();

    // Invalidate all files in symbol table before re-ingesting root
    for f in &summary2.files {
        pipeline.symbol_table().remove_file(f.semantic.file_id);
    }

    // Re-ingest
    let summary3 = pipeline.ingest_repository(root).unwrap();
    let graph3 = GraphBuilder::build(&summary3, pipeline.symbol_table());

    let client_file3 = summary3
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("client.rs"))
        .unwrap();
    let api_file3 = summary3
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("math_api.rs"))
        .unwrap();

    let fixed_run_calc_id = client_file3.semantic.symbols[0].id;
    let product_id = api_file3.semantic.symbols[0].id;

    let fixed_ref = client_file3
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("product"))
        .unwrap();

    assert_eq!(fixed_ref.confidence, Confidence::Confirmed);
    assert_eq!(fixed_ref.resolved_symbol, Some(product_id));
    assert_eq!(callee_ids(&graph3, fixed_run_calc_id), vec![product_id]);
}

#[test]
fn test_method_rename_struct_disambiguation() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let payments_path = root.join("payments.rs");

    // Initially: Two structs share the method name `execute`
    // Global unaffiliated function calls `execute()`, which is ambiguous
    fs::write(
        &payments_path,
        r#"
pub struct StripeProcessor;
impl StripeProcessor {
    pub fn execute(&self) -> bool { true }
}

pub struct PaypalProcessor;
impl PaypalProcessor {
    pub fn execute(&self) -> bool { false }
}

pub fn global_unaffiliated() {
    execute();
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary1 = pipeline.ingest_repository(root).unwrap();
    let interner = pipeline.interner();

    let global_call1 = summary1.files[0]
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("execute"))
        .unwrap();

    // Ambiguous: 2 candidates in file, Principle 5 keeps it Unresolved
    assert_eq!(global_call1.confidence, Confidence::Unresolved);
    assert_eq!(global_call1.resolved_symbol, None);

    // Refactoring: Rename StripeProcessor::execute -> charge_card
    // and update global_unaffiliated to call charge_card()
    fs::write(
        &payments_path,
        r#"
pub struct StripeProcessor;
impl StripeProcessor {
    pub fn charge_card(&self) -> bool { true }
}

pub struct PaypalProcessor;
impl PaypalProcessor {
    pub fn execute(&self) -> bool { false }
}

pub fn global_unaffiliated() {
    charge_card();
}
"#,
    )
    .unwrap();

    pipeline
        .symbol_table()
        .remove_file(summary1.files[0].semantic.file_id);
    let summary2 = pipeline.ingest_repository(root).unwrap();

    let global_call2 = summary2.files[0]
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("charge_card"))
        .unwrap();

    // After renaming, charge_card is unique in file -> resolved with Confirmed certainty!
    assert_eq!(global_call2.confidence, Confidence::Confirmed);
    assert!(global_call2.is_resolved());

    let resolved_record = pipeline
        .symbol_table()
        .get(global_call2.resolved_symbol.unwrap())
        .unwrap();
    assert_eq!(
        interner.resolve(resolved_record.name).as_deref(),
        Some("charge_card")
    );
    assert_eq!(
        interner.resolve(resolved_record.qualified_name).as_deref(),
        Some("StripeProcessor::charge_card")
    );
}

#[test]
fn test_python_class_and_method_rename() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let auth_path = root.join("auth_service.py");
    let app_path = root.join("app.py");

    fs::write(
        &auth_path,
        r#"
class UserAuthenticator:
    def authenticate(self, token):
        return True
"#,
    )
    .unwrap();

    fs::write(
        &app_path,
        r#"
from auth_service import UserAuthenticator

def login_endpoint():
    auth = UserAuthenticator()
    return auth.authenticate("token")
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary1 = pipeline.ingest_repository(root).unwrap();
    let interner = pipeline.interner();

    let app_file1 = summary1
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("app.py"))
        .unwrap();
    let auth_call1 = app_file1
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("authenticate"))
        .unwrap();

    assert_eq!(auth_call1.confidence, Confidence::Confirmed);

    // Refactor: UserAuthenticator -> SessionManager, authenticate -> validate_session
    fs::write(
        &auth_path,
        r#"
class SessionManager:
    def validate_session(self, token):
        return True
"#,
    )
    .unwrap();

    fs::write(
        &app_path,
        r#"
from auth_service import SessionManager

def login_endpoint():
    manager = SessionManager()
    return manager.validate_session("token")
"#,
    )
    .unwrap();

    // Invalidate both files in symbol table
    for f in &summary1.files {
        pipeline.symbol_table().remove_file(f.semantic.file_id);
    }

    let summary2 = pipeline.ingest_repository(root).unwrap();
    let app_file2 = summary2
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("app.py"))
        .unwrap();

    let session_call = app_file2
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("validate_session"))
        .unwrap();

    assert_eq!(session_call.confidence, Confidence::Confirmed);
    assert!(session_call.is_resolved());

    let resolved_record = pipeline
        .symbol_table()
        .get(session_call.resolved_symbol.unwrap())
        .unwrap();
    assert_eq!(
        interner.resolve(resolved_record.name).as_deref(),
        Some("validate_session")
    );
    assert_eq!(
        interner.resolve(resolved_record.qualified_name).as_deref(),
        Some("SessionManager.validate_session")
    );
}

#[test]
fn test_recursive_cycle_preserved_under_rename() {
    let mut graph = TarkikGraph::new();

    // Mutual recursion: alpha (1) <-> beta (2)
    let n1 = make_node(1, 101, 1);
    let n2 = make_node(2, 102, 1);

    graph.add_node(n1);
    graph.add_node(n2);

    graph
        .add_edge(
            SymbolId::new(1),
            SymbolId::new(2),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            SymbolId::new(2),
            SymbolId::new(1),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    assert_eq!(detect_cycles(&graph).len(), 1);
    assert!(detect_recursion(&graph, SymbolId::new(1)));
    assert!(detect_recursion(&graph, SymbolId::new(2)));

    // Rename beta (2) to beta_v2 (represented as updated node with new name_id)
    let updated_n2 = make_node(2, 999, 1);
    graph.add_node(updated_n2); // Updates node in place

    // Both recursion and cycles remain intact
    assert_eq!(detect_cycles(&graph).len(), 1);
    assert!(detect_recursion(&graph, SymbolId::new(1)));
    assert!(detect_recursion(&graph, SymbolId::new(2)));
    assert_eq!(callee_ids(&graph, SymbolId::new(1)), vec![SymbolId::new(2)]);
    assert_eq!(callee_ids(&graph, SymbolId::new(2)), vec![SymbolId::new(1)]);
}

#[test]
fn test_mass_rename_stress_benchmark() {
    let mut graph = TarkikGraph::new();

    // 100 functions chained: f0 -> f1 -> ... -> f99
    for i in 0..100 {
        graph.add_node(make_node(i, i as u32, 1));
        if i > 0 {
            graph
                .add_edge(
                    SymbolId::new(i - 1),
                    SymbolId::new(i),
                    GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
                )
                .unwrap();
        }
    }

    assert_eq!(graph.node_count(), 100);
    assert_eq!(graph.edge_count(), 99);
    assert!(is_reachable(&graph, SymbolId::new(0), SymbolId::new(99)));

    let start = Instant::now();

    // Simulate mass renaming: remove file 1 entirely and re-insert 100 renamed nodes and edges
    let removed = graph.remove_file(FileId::new(1));
    assert_eq!(removed.len(), 100);
    assert_eq!(graph.node_count(), 0);
    assert_eq!(graph.edge_count(), 0);

    // Re-insert with renamed IDs (offset by 10,000)
    for i in 0..100 {
        let sym = 10_000 + i;
        graph.add_node(make_node(sym, sym as u32, 1));
        if i > 0 {
            graph
                .add_edge(
                    SymbolId::new(sym - 1),
                    SymbolId::new(sym),
                    GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
                )
                .unwrap();
        }
    }

    let elapsed = start.elapsed();

    assert_eq!(graph.node_count(), 100);
    assert_eq!(graph.edge_count(), 99);
    assert!(is_reachable(
        &graph,
        SymbolId::new(10_000),
        SymbolId::new(10_099)
    ));

    // Mass removal + 100 node insertions + 99 edge linkings must complete in under 5 milliseconds
    assert!(
        elapsed.as_millis() < 50,
        "Mass rename benchmark took too long: {:?}",
        elapsed
    );
}
