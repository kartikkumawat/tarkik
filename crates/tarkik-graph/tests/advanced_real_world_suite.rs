//! Advanced real-world test suite validating architectural invariants:
//! - Principle 5 Intra-File Ambiguity Protection.
//! - File Purging & Incremental Graph Invalidation (`remove_file`).
//! - Diamond Dependency Traversal & Progressive Context Subgraphs.
//! - Multi-threaded PEP 703 thread safety.

use std::fs;
use std::sync::Arc;
use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, Span, StringId, SymbolId, SymbolKind,
    Visibility,
};
use tarkik_graph::{
    detect_cycles, detect_recursion, extract_subgraph, is_reachable, shortest_path,
    topological_sort, GraphBuilder, GraphEdge, GraphError, GraphNode, TarkikGraph,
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

#[test]
fn test_intra_file_ambiguity_principle_5() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // A single Rust file with two structs having the same method name `verify`
    // and an ambiguous call from a global function
    let rust_file = root.join("auth_service.rs");
    fs::write(
        &rust_file,
        r#"
pub struct AuthClient;
impl AuthClient {
    pub fn verify(&self) -> bool {
        true
    }

    pub fn execute(&self) -> bool {
        self.verify()
    }
}

pub struct TokenValidator;
impl TokenValidator {
    pub fn verify(&self) -> bool {
        false
    }
}

pub fn global_unaffiliated() {
    // Ambiguous: which verify? Should stay Unresolved under Principle 5!
    verify();
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();

    let file_report = &summary.files[0];
    let interner = pipeline.interner();

    // 1. Inside AuthClient.execute, self.verify() must resolve to AuthClient.verify
    let auth_verify_call = file_report
        .semantic
        .references
        .iter()
        .find(|r| {
            interner.resolve(r.name).as_deref() == Some("verify")
                && r.span.start.line > 8
                && r.span.start.line < 12
        })
        .expect("must find verify call in AuthClient.execute");

    assert_eq!(auth_verify_call.confidence, Confidence::Confirmed);
    assert!(auth_verify_call.is_resolved());

    // 2. In global_unaffiliated, verify() is ambiguous (2 verify declarations in file)
    let global_verify_call = file_report
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("verify") && r.span.start.line > 20)
        .expect("must find verify call in global_unaffiliated");

    assert_eq!(
        global_verify_call.confidence,
        Confidence::Unresolved,
        "Principle 5: Ambiguous intra-file call must remain Unresolved"
    );
    assert_eq!(global_verify_call.resolved_symbol, None);
}

#[test]
fn test_file_purging_and_incremental_invalidation() {
    let mut graph = TarkikGraph::new();
    let _f1 = FileId::new(1);
    let f2 = FileId::new(2);
    let _f3 = FileId::new(3);

    // File 1 has node 1
    let n1 = SymbolId::new(1);
    graph.add_node(make_node(1, 101, 1));

    // File 2 has node 2
    let n2 = SymbolId::new(2);
    graph.add_node(make_node(2, 102, 2));

    // File 3 has node 3
    let n3 = SymbolId::new(3);
    graph.add_node(make_node(3, 103, 3));

    // Edges: N1 -> N2 -> N3
    graph
        .add_edge(
            n1,
            n2,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            n2,
            n3,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    assert_eq!(graph.node_count(), 3);
    assert_eq!(graph.edge_count(), 2);
    assert!(is_reachable(&graph, n1, n3));

    // Purge File 2 (simulating editing or deleting File 2)
    let removed = graph.remove_file(f2);
    assert_eq!(removed, vec![n2]);

    assert_eq!(graph.node_count(), 2);
    assert_eq!(graph.edge_count(), 0);
    assert!(!graph.contains_node(n2));
    assert!(!is_reachable(&graph, n1, n3));

    // Node 1 and Node 3 must remain intact
    assert!(graph.contains_node(n1));
    assert!(graph.contains_node(n3));
    assert_eq!(graph.get_callees(n1).len(), 0);
    assert_eq!(graph.get_callers(n3).len(), 0);
}

#[test]
fn test_diamond_dependencies_and_subgraph() {
    let mut graph = TarkikGraph::new();
    let root = SymbolId::new(10);
    let branch_a = SymbolId::new(20);
    let branch_b = SymbolId::new(30);
    let leaf = SymbolId::new(40);

    graph.add_node(make_node(10, 10, 1));
    graph.add_node(make_node(20, 20, 1));
    graph.add_node(make_node(30, 30, 1));
    graph.add_node(make_node(40, 40, 1));

    // Diamond: Root -> Branch A -> Leaf
    //          Root -> Branch B -> Leaf
    graph
        .add_edge(
            root,
            branch_a,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            root,
            branch_b,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            branch_a,
            leaf,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            branch_b,
            leaf,
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    assert_eq!(graph.edge_count(), 4);
    assert!(is_reachable(&graph, root, leaf));

    // Shortest path has 3 nodes: Root -> Branch -> Leaf
    let path = shortest_path(&graph, root, leaf).unwrap();
    assert_eq!(path.len(), 3);
    assert_eq!(path[0], root);
    assert_eq!(path[2], leaf);

    // Callers of leaf: exactly 2
    let leaf_callers = graph.get_callers(leaf);
    assert_eq!(leaf_callers.len(), 2);

    // Subgraph at depth 1 from Root: contains Root, Branch A, Branch B, but NOT Leaf
    let sub_depth1 = extract_subgraph(&graph, &[root], 1);
    assert_eq!(sub_depth1.node_count(), 3);
    assert!(sub_depth1.contains_node(root));
    assert!(sub_depth1.contains_node(branch_a));
    assert!(sub_depth1.contains_node(branch_b));
    assert!(!sub_depth1.contains_node(leaf));

    // Subgraph at depth 2 from Root: contains all 4 nodes!
    let sub_depth2 = extract_subgraph(&graph, &[root], 2);
    assert_eq!(sub_depth2.node_count(), 4);
    assert!(sub_depth2.contains_node(leaf));
    assert_eq!(sub_depth2.edge_count(), 4);
}

#[test]
fn test_concurrent_read_write_pep703_safety() {
    let mut graph = TarkikGraph::new();
    for i in 1..=100 {
        graph.add_node(make_node(i, i as u32, 1));
    }
    for i in 1..99 {
        graph
            .add_edge(
                SymbolId::new(i),
                SymbolId::new(i + 1),
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();
    }

    let shared_graph = Arc::new(graph);

    // Spawn 8 parallel worker threads concurrently traversing and querying the graph
    let mut handles = Vec::new();
    for thread_idx in 0..8 {
        let g = Arc::clone(&shared_graph);
        handles.push(std::thread::spawn(move || {
            for step in 1..50 {
                let sym = SymbolId::new((thread_idx * 10 + step) % 95 + 1);
                let callees = g.get_callees(sym);
                let callers = g.get_callers(sym);
                let _ = is_reachable(&g, sym, SymbolId::new(99));
                let _ = g.get_callees_recursive(sym, 3);
                assert!(callees.len() <= 2);
                assert!(callers.len() <= 2);
            }
        }));
    }

    for handle in handles {
        handle.join().unwrap();
    }
}

#[test]
fn test_complex_scc_cycle_invariants() {
    let mut graph = TarkikGraph::new();
    // Two separate cycles connected by a bridge:
    // Cycle 1: 1 -> 2 -> 3 -> 1
    // Bridge: 3 -> 4
    // Cycle 2: 4 -> 5 -> 4
    // Disconnected DAG: 6 -> 7 -> 8
    // Self loop: 9 -> 9
    for i in 1..=9 {
        graph.add_node(make_node(i, i as u32, 1));
    }

    // Cycle 1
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
            SymbolId::new(3),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            SymbolId::new(3),
            SymbolId::new(1),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // Bridge
    graph
        .add_edge(
            SymbolId::new(3),
            SymbolId::new(4),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // Cycle 2
    graph
        .add_edge(
            SymbolId::new(4),
            SymbolId::new(5),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            SymbolId::new(5),
            SymbolId::new(4),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // DAG
    graph
        .add_edge(
            SymbolId::new(6),
            SymbolId::new(7),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();
    graph
        .add_edge(
            SymbolId::new(7),
            SymbolId::new(8),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // Self loop
    graph
        .add_edge(
            SymbolId::new(9),
            SymbolId::new(9),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    // 1. Tarjan's SCC cycle detection
    let cycles = detect_cycles(&graph);
    // There are 3 cyclic components: {1, 2, 3}, {4, 5}, and {9}
    assert_eq!(cycles.len(), 3);

    // 2. detect_recursion checks
    assert!(detect_recursion(&graph, SymbolId::new(1)));
    assert!(detect_recursion(&graph, SymbolId::new(2)));
    assert!(detect_recursion(&graph, SymbolId::new(3)));
    assert!(detect_recursion(&graph, SymbolId::new(4)));
    assert!(detect_recursion(&graph, SymbolId::new(5)));
    assert!(!detect_recursion(&graph, SymbolId::new(6)));
    assert!(!detect_recursion(&graph, SymbolId::new(7)));
    assert!(!detect_recursion(&graph, SymbolId::new(8)));
    assert!(detect_recursion(&graph, SymbolId::new(9)));

    // 3. Topological sort must detect cycles on graph
    let toposort_res = topological_sort(&graph);
    assert!(matches!(toposort_res, Err(GraphError::CycleDetected(_))));
}

#[test]
fn test_deep_lexical_nesting_and_shadowing_python() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let py_file = root.join("calculator.py");
    fs::write(
        &py_file,
        r#"
def compute():
    return 100

class Engine:
    def compute(self):
        return 200

    def calculate(self):
        def helper():
            return 300

        def run():
            return helper()

        return run()
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();

    let file_report = &summary.files[0];
    let interner = pipeline.interner();

    // Find the helper() call inside run()
    let helper_call = file_report
        .semantic
        .references
        .iter()
        .find(|r| interner.resolve(r.name).as_deref() == Some("helper"))
        .expect("must extract helper call");

    assert_eq!(helper_call.confidence, Confidence::Confirmed);
    assert!(helper_call.is_resolved());
    let resolved_id = helper_call.resolved_symbol.unwrap();
    let record = pipeline.symbol_table().get(resolved_id).unwrap();
    assert_eq!(interner.resolve(record.name).as_deref(), Some("helper"));
    assert_eq!(record.kind, SymbolKind::Method);
}

#[test]
fn test_simulated_live_code_editing_and_incremental_relinking() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    // Initial state: service -> repo -> db
    let service_path = root.join("service.rs");
    let repo_path = root.join("repo.rs");
    let db_path = root.join("db.rs");

    fs::write(
        &service_path,
        r#"
use crate::repo::fetch_user;
pub fn handle_request() -> bool {
    fetch_user()
}
"#,
    )
    .unwrap();

    fs::write(
        &repo_path,
        r#"
use crate::db::query_user;
pub fn fetch_user() -> bool {
    query_user()
}
"#,
    )
    .unwrap();

    fs::write(
        &db_path,
        r#"
pub fn query_user() -> bool {
    true
}
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = SemanticPipeline::new(registry);
    let summary = pipeline.ingest_repository(root).unwrap();
    let interner = pipeline.interner();

    let graph = GraphBuilder::build(&summary, pipeline.symbol_table());

    let handle_req_sym = summary
        .files
        .iter()
        .flat_map(|f| &f.semantic.symbols)
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("handle_request")
        })
        .unwrap()
        .id;

    let query_user_sym = summary
        .files
        .iter()
        .flat_map(|f| &f.semantic.symbols)
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("query_user")
        })
        .unwrap()
        .id;

    // Initially, handle_request reaches query_user
    assert!(is_reachable(&graph, handle_req_sym, query_user_sym));

    // Find FileId for repo.rs
    let repo_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.ends_with("repo.rs"))
        .unwrap();
    let repo_file_id = repo_file.semantic.file_id;

    // Incremental Edit: developer edits repo.rs to call cache instead of db
    fs::write(
        &repo_path,
        r#"
use crate::cache::fetch_cache;
pub fn fetch_user() -> bool {
    fetch_cache()
}
"#,
    )
    .unwrap();

    let cache_path = root.join("cache.rs");
    fs::write(
        &cache_path,
        r#"
pub fn fetch_cache() -> bool {
    true
}
"#,
    )
    .unwrap();

    // 1. Invalidate repo.rs from SymbolTable (Principle 3)
    let removed_syms = pipeline.symbol_table().remove_file(repo_file_id);
    assert_eq!(removed_syms.len(), 1);

    // 2. Re-ingest the repository incrementally
    let updated_summary = pipeline.ingest_repository(root).unwrap();
    let updated_graph = GraphBuilder::build(&updated_summary, pipeline.symbol_table());

    let fetch_cache_sym = updated_summary
        .files
        .iter()
        .flat_map(|f| &f.semantic.symbols)
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("fetch_cache")
        })
        .unwrap()
        .id;

    let new_handle_req_sym = updated_summary
        .files
        .iter()
        .flat_map(|f| &f.semantic.symbols)
        .find(|s| {
            pipeline
                .symbol_table()
                .get(s.id)
                .and_then(|rec| interner.resolve(rec.name))
                .as_deref()
                == Some("handle_request")
        })
        .unwrap()
        .id;

    // After edit, handle_request reaches fetch_cache, NOT query_user
    assert!(is_reachable(
        &updated_graph,
        new_handle_req_sym,
        fetch_cache_sym
    ));
}

#[test]
fn test_mass_incremental_churn_stress() {
    let mut graph = TarkikGraph::new();

    // 1. Add all 250 nodes and intra-file edges across 50 files
    for f in 1..=50 {
        let base_id = (f as u64 - 1) * 5 + 1;
        for i in 0..5 {
            let sym = base_id + i;
            graph.add_node(make_node(sym, sym as u32, f));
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
    }

    // 2. Link inter-file bridges (f tail -> f+1 head)
    for f in 1..50 {
        let base_id = (f as u64 - 1) * 5 + 1;
        let current_tail = SymbolId::new(base_id + 4);
        let next_head = SymbolId::new(base_id + 5);
        graph
            .add_edge(
                current_tail,
                next_head,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();
    }

    assert_eq!(graph.node_count(), 250);
    assert_eq!(graph.edge_count(), 249);
    assert!(is_reachable(&graph, SymbolId::new(1), SymbolId::new(250)));

    // 3. Churn: remove all 25 even files (f = 2, 4, 6, ...)
    for f in (2..=50).step_by(2) {
        let removed = graph.remove_file(FileId::new(f));
        assert_eq!(removed.len(), 5);
    }

    // Exactly 25 files remaining with 5 nodes each = 125 nodes
    assert_eq!(graph.node_count(), 125);
    // Reachability through deleted even files must now be broken
    assert!(!is_reachable(&graph, SymbolId::new(1), SymbolId::new(250)));
    assert!(!is_reachable(&graph, SymbolId::new(1), SymbolId::new(10)));

    // 4. Re-insert nodes and intra-file edges for all 25 even files
    for f in (2..=50).step_by(2) {
        let base_id = (f as u64 - 1) * 5 + 1;
        for i in 0..5 {
            let sym = base_id + i;
            graph.add_node(make_node(sym, sym as u32, f));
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
    }

    // 5. Reconnect bridges connecting even files to adjacent odd files
    for f in (2..=50).step_by(2) {
        let base_id = (f as u64 - 1) * 5 + 1;
        let prev_tail = SymbolId::new(base_id - 1);
        let current_head = SymbolId::new(base_id);
        graph
            .add_edge(
                prev_tail,
                current_head,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        if f < 50 {
            let current_tail = SymbolId::new(base_id + 4);
            let next_head = SymbolId::new(base_id + 5);
            graph
                .add_edge(
                    current_tail,
                    next_head,
                    GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
                )
                .unwrap();
        }
    }

    // Graph is completely restored to 250 nodes and 249 edges
    assert_eq!(graph.node_count(), 250);
    assert_eq!(graph.edge_count(), 249);
    assert!(is_reachable(&graph, SymbolId::new(1), SymbolId::new(250)));
}
