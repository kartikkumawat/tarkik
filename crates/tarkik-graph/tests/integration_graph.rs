//! End-to-end integration test suite for the Phase 4 Graph Engine.
//!
//! Validates:
//! - Full integration from Phase 1 scanning -> Phase 2 parsing -> Phase 3 semantic resolution -> Phase 4 graph construction.
//! - Call graph edge fidelity across files and classes.
//! - Bidirectional caller and callee traversals.
//! - Cycle detection, recursion detection, and topological sorting.
//! - Progressive context subgraph extraction (Level 4: Relationships & Blast Radius).

use std::fs;
use std::sync::Arc;
use tarkik_core::RelationshipKind;
use tarkik_graph::{
    detect_cycles, detect_recursion, extract_subgraph, is_reachable, shortest_path,
    topological_sort, GraphBuilder,
};
use tarkik_language::LanguageRegistry;
use tarkik_semantic::SemanticPipeline;
use tempfile::tempdir;

#[test]
fn test_end_to_end_pipeline_to_call_graph() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // File 1: Math engine with a recursive helper and an exported function
    let math_file = root.join("math_engine.py");
    fs::write(
        &math_file,
        r#"
class MathEngine:
    def factorial(self, n: int) -> int:
        if n <= 1:
            return 1
        return n * self.factorial(n - 1)

    def square(self, x: int) -> int:
        return x * x
"#,
    )
    .unwrap();

    // File 2: Order processor calling MathEngine
    let order_file = root.join("order_service.py");
    fs::write(
        &order_file,
        r#"
from math_engine import MathEngine

class OrderService:
    def __init__(self):
        self.engine = MathEngine()

    def process_order(self, quantity: int) -> int:
        result = self.engine.square(quantity)
        return result
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();

    assert_eq!(summary.source_files_analyzed, 2);
    assert!(summary.total_symbols_indexed >= 4);

    // Build Phase 4 TarkikGraph
    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    assert!(graph.node_count() >= 4);
    assert!(graph.edge_count() >= 1);

    // Find MathEngine.factorial symbol
    let symbols = pipeline.symbol_table().all_records();
    let factorial_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("factorial"))
        .expect("factorial symbol must exist");

    let square_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("square"))
        .expect("square symbol must exist");

    let process_order_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("process_order"))
        .expect("process_order symbol must exist");

    // 1. Verify Self-Recursion on factorial
    assert!(
        detect_recursion(&graph, factorial_sym.id),
        "factorial must be detected as recursive"
    );

    // 2. Verify Caller/Callee relationship between process_order and square
    let order_callees = graph.get_callees(process_order_sym.id);
    let calls_square = order_callees
        .iter()
        .any(|e| e.target == square_sym.id && e.relationship == RelationshipKind::Calls);
    assert!(
        calls_square,
        "OrderService.process_order must have a directed CALLS edge to MathEngine.square"
    );

    let square_callers = graph.get_callers(square_sym.id);
    let called_by_order = square_callers
        .iter()
        .any(|e| e.target == process_order_sym.id && e.relationship == RelationshipKind::Calls);
    assert!(
        called_by_order,
        "MathEngine.square must list process_order as an incoming caller"
    );

    // 3. Verify Reachability and Shortest Path
    assert!(is_reachable(&graph, process_order_sym.id, square_sym.id));
    let path = shortest_path(&graph, process_order_sym.id, square_sym.id);
    assert_eq!(path, Some(vec![process_order_sym.id, square_sym.id]));

    // 4. Verify Progressive Context Subgraph Extraction
    let sub = extract_subgraph(&graph, &[process_order_sym.id], 1);
    assert!(sub.contains_node(process_order_sym.id));
    assert!(sub.contains_node(square_sym.id));
    assert_eq!(sub.get_callees(process_order_sym.id).len(), 1);
}

#[test]
fn test_complex_mutual_recursion_and_toposort() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Mutual recursion in Rust: fn_a calls fn_b, fn_b calls fn_a
    let rust_file = root.join("ping_pong.rs");
    fs::write(
        &rust_file,
        r#"
pub fn ping(n: u32) {
    if n > 0 {
        pong(n - 1);
    }
}

pub fn pong(n: u32) {
    if n > 0 {
        ping(n - 1);
    }
}

pub fn independent_starter() {
    ping(10);
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();

    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let symbols = pipeline.symbol_table().all_records();
    let ping_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("ping"))
        .expect("ping must exist");
    let pong_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("pong"))
        .expect("pong must exist");
    let starter_sym = symbols
        .iter()
        .find(|s| pipeline.interner().resolve(s.name).as_deref() == Some("independent_starter"))
        .expect("independent_starter must exist");

    // Both ping and pong must be detected as recursive
    assert!(detect_recursion(&graph, ping_sym.id));
    assert!(detect_recursion(&graph, pong_sym.id));

    // independent_starter is NOT recursive itself
    assert!(!detect_recursion(&graph, starter_sym.id));

    // Mutual recursion cycle detection
    let cycles = detect_cycles(&graph);
    assert!(
        !cycles.is_empty(),
        "Cycle must be detected between ping and pong"
    );

    let mutual_cycle = cycles
        .iter()
        .find(|c| c.contains(&ping_sym.id) && c.contains(&pong_sym.id));
    assert!(mutual_cycle.is_some(), "ping and pong must form a cycle");

    // Toposort on cyclic graph must fail
    assert!(topological_sort(&graph).is_err());
}
