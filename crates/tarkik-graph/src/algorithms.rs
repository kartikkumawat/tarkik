//! Graph intelligence, reachability, cycle detection, and topological sorting algorithms.
//!
//! Complies with Phase 4 architecture (`TASK-026`):
//! - Sub-millisecond path reachability via BFS and Tarjan's Strongly Connected Components (SCC).
//! - Direct and mutual recursion detection.
//! - Acyclic dependency linearization via topological sorting.
//! - Subgraph extraction for Progressive Context Retrieval (Level 4: Relationships & Blast Radius).

use foldhash::{HashMap, HashSet};
use petgraph::algo::{has_path_connecting, tarjan_scc, toposort};
use std::collections::VecDeque;
use tarkik_core::SymbolId;

use crate::edge::GraphEdge;
use crate::error::{GraphError, GraphResult};
use crate::graph::TarkikGraph;

/// Determines whether a directed path exists from `source` to `target`.
pub fn is_reachable(graph: &TarkikGraph, source: SymbolId, target: SymbolId) -> bool {
    let (Some(src_idx), Some(tgt_idx)) =
        (graph.get_node_index(source), graph.get_node_index(target))
    else {
        return false;
    };

    has_path_connecting(graph.raw_graph(), src_idx, tgt_idx, None)
}

/// Finds the shortest directed path (minimum hop count) from `source` to `target`.
///
/// Returns `Some(vec![source, hop_1, ..., target])` if a path exists, or `None`.
pub fn shortest_path(
    graph: &TarkikGraph,
    source: SymbolId,
    target: SymbolId,
) -> Option<Vec<SymbolId>> {
    if source == target {
        return Some(vec![source]);
    }

    let mut parent: HashMap<SymbolId, SymbolId> = HashMap::default();
    let mut visited: HashSet<SymbolId> = HashSet::default();
    let mut queue: VecDeque<SymbolId> = VecDeque::new();

    visited.insert(source);
    queue.push_back(source);

    let mut found = false;
    while let Some(curr) = queue.pop_front() {
        if curr == target {
            found = true;
            break;
        }

        for edge in graph.get_callees(curr) {
            if visited.insert(edge.target) {
                parent.insert(edge.target, curr);
                queue.push_back(edge.target);
            }
        }
    }

    if !found {
        return None;
    }

    // Reconstruct path backward
    let mut path = Vec::new();
    let mut curr = target;
    path.push(curr);

    while let Some(&p) = parent.get(&curr) {
        path.push(p);
        curr = p;
        if curr == source {
            break;
        }
    }

    path.reverse();
    Some(path)
}

/// Identifies all directed cycles in the graph using Tarjan's Strongly Connected Components (SCC).
///
/// Returns a list of cycles, where each cycle is a list of `SymbolId`s involved in the loop.
/// Single nodes without self-loops are filtered out.
pub fn detect_cycles(graph: &TarkikGraph) -> Vec<Vec<SymbolId>> {
    let raw = graph.raw_graph();
    let sccs = tarjan_scc(raw);

    let mut cycles = Vec::new();

    for scc in sccs {
        if scc.len() > 1 {
            let cycle: Vec<SymbolId> = scc
                .into_iter()
                .filter_map(|idx| graph.get_symbol_id(idx))
                .collect();
            cycles.push(cycle);
        } else if scc.len() == 1 {
            let node_idx = scc[0];
            if let Some(sym_id) = graph.get_symbol_id(node_idx) {
                // Check for self-loop
                let has_self_loop = graph.get_callees(sym_id).iter().any(|e| e.target == sym_id);
                if has_self_loop {
                    cycles.push(Vec::from([sym_id]));
                }
            }
        }
    }

    cycles
}

/// Detects whether a symbol is recursive (involved in self-recursion or mutual recursion).
pub fn detect_recursion(graph: &TarkikGraph, symbol_id: SymbolId) -> bool {
    // If any outgoing neighbor can reach this symbol, a cycle exists
    graph
        .get_callees(symbol_id)
        .iter()
        .any(|callee| is_reachable(graph, callee.target, symbol_id))
}

/// Computes a topological ordering of the graph nodes.
///
/// Returns an ordered list of `SymbolId`s where for every directed edge `u -> v`,
/// `u` appears before `v` in the ordering.
/// Returns `GraphError::CycleDetected` if the graph contains any cycle.
pub fn topological_sort(graph: &TarkikGraph) -> GraphResult<Vec<SymbolId>> {
    let raw = graph.raw_graph();
    match toposort(raw, None) {
        Ok(ordered_nodes) => {
            let symbols = ordered_nodes
                .into_iter()
                .filter_map(|idx| graph.get_symbol_id(idx))
                .collect();
            Ok(symbols)
        }
        Err(cycle) => Err(GraphError::CycleDetected(format!(
            "Cycle detected around node index {:?}",
            cycle.node_id()
        ))),
    }
}

/// Extracts a focused subgraph centered on the specified root symbols up to `max_depth` hops.
///
/// Traverses both outgoing (callees) and incoming (callers) relationships to capture
/// the complete blast radius and dependency neighborhood for Progressive Context Retrieval.
pub fn extract_subgraph(graph: &TarkikGraph, roots: &[SymbolId], max_depth: usize) -> TarkikGraph {
    let mut included_symbols = HashSet::default();

    for &root in roots {
        if !graph.contains_node(root) {
            continue;
        }
        included_symbols.insert(root);

        // Include outgoing callees
        for hop in graph.get_callees_recursive(root, max_depth) {
            included_symbols.insert(hop.symbol_id);
        }

        // Include incoming callers
        for hop in graph.get_callers_recursive(root, max_depth) {
            included_symbols.insert(hop.symbol_id);
        }
    }

    let mut subgraph =
        TarkikGraph::with_capacity(included_symbols.len(), included_symbols.len() * 2);

    // 1. Copy nodes
    for &sym_id in &included_symbols {
        if let Some(node) = graph.get_node(sym_id) {
            subgraph.add_node(node.clone());
        }
    }

    // 2. Copy edges between included nodes
    for &source in &included_symbols {
        for edge in graph.get_callees(source) {
            if included_symbols.contains(&edge.target) {
                let _ = subgraph.add_edge(
                    source,
                    edge.target,
                    GraphEdge::new(edge.relationship, edge.confidence),
                );
            }
        }
    }

    subgraph
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::GraphNode;
    use tarkik_core::{
        Confidence, FileId, Position, RelationshipKind, Span, StringId, SymbolKind, Visibility,
    };

    fn make_test_node(id: u64) -> GraphNode {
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
    fn test_reachability_and_shortest_path() {
        let mut graph = TarkikGraph::new();
        let n1 = SymbolId::new(1);
        let n2 = SymbolId::new(2);
        let n3 = SymbolId::new(3);
        let n4 = SymbolId::new(4);

        graph.add_node(make_test_node(1));
        graph.add_node(make_test_node(2));
        graph.add_node(make_test_node(3));
        graph.add_node(make_test_node(4));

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
        graph
            .add_edge(
                n1,
                n3,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap(); // direct shortcut

        assert!(is_reachable(&graph, n1, n3));
        assert!(!is_reachable(&graph, n3, n1));
        assert!(!is_reachable(&graph, n1, n4));

        // Shortest path from 1 to 3 should be [1, 3] (length 2 nodes)
        let path = shortest_path(&graph, n1, n3).unwrap();
        assert_eq!(path, vec![n1, n3]);
    }

    #[test]
    fn test_cycle_and_recursion_detection() {
        let mut graph = TarkikGraph::new();
        let a = SymbolId::new(10);
        let b = SymbolId::new(20);
        let c = SymbolId::new(30);

        graph.add_node(make_test_node(10));
        graph.add_node(make_test_node(20));
        graph.add_node(make_test_node(30));

        // A -> B -> C -> A (mutual recursion cycle)
        graph
            .add_edge(
                a,
                b,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();
        graph
            .add_edge(
                b,
                c,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();
        graph
            .add_edge(
                c,
                a,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        let cycles = detect_cycles(&graph);
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].len(), 3);

        assert!(detect_recursion(&graph, a));
        assert!(detect_recursion(&graph, b));
        assert!(detect_recursion(&graph, c));

        // Topological sort must fail due to cycle
        assert!(topological_sort(&graph).is_err());
    }

    #[test]
    fn test_self_recursion_detection() {
        let mut graph = TarkikGraph::new();
        let rec = SymbolId::new(99);
        graph.add_node(make_test_node(99));

        // Self-loop
        graph
            .add_edge(
                rec,
                rec,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        let cycles = detect_cycles(&graph);
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0], vec![rec]);
        assert!(detect_recursion(&graph, rec));
    }
}
