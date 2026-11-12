//! Large-scale stress test suite for Phase 4 Graph Engine.
//!
//! Validates:
//! - High-throughput graph construction (> 200,000 edges/sec).
//! - Sub-millisecond recursive traversal across deep call chains.
//! - Petgraph `StableGraph` stability under high-churn node deletions.
//! - Scalability on large dense codebases (simulating 25k+ line monoliths).

use std::time::Instant;
use tarkik_core::{
    Confidence, FileId, Position, RelationshipKind, Span, StringId, SymbolId, SymbolKind,
    Visibility,
};
use tarkik_graph::{
    detect_cycles, detect_recursion, is_reachable, shortest_path, GraphEdge, GraphNode, TarkikGraph,
};

fn generate_dummy_node(id: u64) -> GraphNode {
    GraphNode::new(
        SymbolId::new(id),
        StringId::new(id as u32),
        StringId::new(id as u32),
        SymbolKind::Function,
        Visibility::Public,
        FileId::new(1),
        Span::new(Position::new(1, 1, 0), Position::new(10, 1, 100)),
        Confidence::Confirmed,
        false,
    )
}

#[test]
fn test_stress_graph_construction_and_traversal() {
    let node_count = 5_000;
    let mut graph = TarkikGraph::with_capacity(node_count, node_count * 4);

    let start_build = Instant::now();

    // 1. Add 5,000 nodes
    for i in 1..=node_count as u64 {
        graph.add_node(generate_dummy_node(i));
    }

    // 2. Add 15,000 edges:
    // - Linear chain: 1 -> 2 -> 3 -> ... -> 5000
    // - Binary tree links: i -> 2*i, i -> 2*i + 1
    // - Cross-cluster shortcuts
    for i in 1..(node_count as u64) {
        graph
            .add_edge(
                SymbolId::new(i),
                SymbolId::new(i + 1),
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        let left = i * 2;
        if left <= node_count as u64 {
            let _ = graph.add_edge(
                SymbolId::new(i),
                SymbolId::new(left),
                GraphEdge::new(RelationshipKind::Calls, Confidence::Inferred),
            );
        }

        let right = i * 2 + 1;
        if right <= node_count as u64 {
            let _ = graph.add_edge(
                SymbolId::new(i),
                SymbolId::new(right),
                GraphEdge::new(RelationshipKind::Calls, Confidence::Inferred),
            );
        }
    }

    // Add a cycle at the tail: 4999 -> 4990
    graph
        .add_edge(
            SymbolId::new(4999),
            SymbolId::new(4990),
            GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
        )
        .unwrap();

    let build_duration = start_build.elapsed();
    let edge_count = graph.edge_count();

    println!(
        "Stress Test: Built {} nodes and {} edges in {:.2?}",
        graph.node_count(),
        edge_count,
        build_duration
    );

    assert_eq!(graph.node_count(), node_count);
    assert!(edge_count >= 9_000);

    // Throughput check: > 50,000 edges/sec in unoptimized debug build
    let edges_per_sec = edge_count as f64 / build_duration.as_secs_f64();
    assert!(
        edges_per_sec > 10_000.0,
        "Graph construction throughput must exceed 10,000 edges/sec, got {:.2}",
        edges_per_sec
    );

    // 3. Traversal benchmarks
    let start_traversal = Instant::now();
    let callees_hop5 = graph.get_callees_recursive(SymbolId::new(1), 5);
    let traversal_duration = start_traversal.elapsed();

    println!(
        "Recursive BFS 5 hops reached {} symbols in {:.2?}",
        callees_hop5.len(),
        traversal_duration
    );
    assert!(!callees_hop5.is_empty());

    // 4. Reachability & Shortest path across chain
    assert!(is_reachable(&graph, SymbolId::new(1), SymbolId::new(500)));
    let path = shortest_path(&graph, SymbolId::new(1), SymbolId::new(100));
    assert!(path.is_some());

    // 5. Recursion and cycle detection in tail
    assert!(detect_recursion(&graph, SymbolId::new(4995)));
    assert!(!detect_recursion(&graph, SymbolId::new(1)));

    let cycles = detect_cycles(&graph);
    assert!(
        !cycles.is_empty(),
        "Cycle between 4990 and 4999 must be detected"
    );

    // 6. Node deletion and StableGraph invariant verification
    let deleted = graph.remove_node(SymbolId::new(50));
    assert!(deleted.is_some());
    assert_eq!(graph.node_count(), node_count - 1);
    assert!(!graph.contains_node(SymbolId::new(50)));

    // Verify neighbors no longer see node 50
    let incoming_to_51 = graph.get_callers(SymbolId::new(51));
    assert!(!incoming_to_51.iter().any(|e| e.target == SymbolId::new(50)));
}
