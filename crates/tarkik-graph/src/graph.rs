//! The primary `TarkikGraph` engine powered by Petgraph's `StableGraph` backend.
//!
//! Complies with Phase 4 architecture (`TASK-023`, `TASK-024`, `TASK-025`):
//! - Stable node indices across deletions to enable incremental graph updates.
//! - Compact 32-bit index addressing (`u32`) supporting up to 4 billion entities with minimal memory footprint.
//! - Integrated bidirectional `CompactAdjacencyIndex` for sub-microsecond caller/callee lookups.
//! - Iterative BFS traversals with cycle prevention and depth limits.

use foldhash::HashMap;
use petgraph::graph::{EdgeIndex, NodeIndex};
use petgraph::stable_graph::StableGraph;
use petgraph::visit::{EdgeRef, IntoEdgeReferences, NodeIndexable};
use petgraph::Directed;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::VecDeque;
use tarkik_core::{Confidence, FileId, RelationshipKind, SymbolId};

use crate::adjacency::{
    CompactAdjacencyIndex, CompactBitset, NodeIdx, PackedEdgeMeta, SoaCsrGraph,
};
use crate::edge::{CompactEdge, GraphEdge, TraversalHop};
use crate::error::{GraphError, GraphResult};
use crate::node::GraphNode;

const DENSE_FILE_ID_LIMIT: usize = 262_144;

/// Hybrid `FileId -> SmallVec<[SymbolId; 4]>` index using dense `Vec` indexing for
/// contiguous `FileId`s and `foldhash::HashMap` for sparse high IDs.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct FileNodeIndex {
    dense: Vec<SmallVec<[SymbolId; 4]>>,
    sparse: HashMap<FileId, SmallVec<[SymbolId; 4]>>,
}

impl FileNodeIndex {
    fn insert(&mut self, file_id: FileId, sym_id: SymbolId) {
        let idx = file_id.as_u32() as usize;
        if idx < DENSE_FILE_ID_LIMIT {
            if idx >= self.dense.len() {
                self.dense.resize_with(idx + 1, SmallVec::new);
            }
            self.dense[idx].push(sym_id);
        } else {
            self.sparse.entry(file_id).or_default().push(sym_id);
        }
    }

    fn remove_symbol(&mut self, file_id: FileId, sym_id: SymbolId) {
        let idx = file_id.as_u32() as usize;
        if idx < DENSE_FILE_ID_LIMIT {
            if let Some(list) = self.dense.get_mut(idx) {
                list.retain(|x| *x != sym_id);
            }
        } else if let std::collections::hash_map::Entry::Occupied(mut e) =
            self.sparse.entry(file_id)
        {
            e.get_mut().retain(|x| *x != sym_id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }
    }

    fn remove_file(&mut self, file_id: FileId) -> Vec<SymbolId> {
        let idx = file_id.as_u32() as usize;
        if idx < DENSE_FILE_ID_LIMIT {
            self.dense
                .get_mut(idx)
                .map(|list| std::mem::take(list).into_vec())
                .unwrap_or_default()
        } else {
            self.sparse
                .remove(&file_id)
                .map(|vec| vec.into_vec())
                .unwrap_or_default()
        }
    }
}

/// The central directed code relationship graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TarkikGraph {
    /// Internal stable graph storing full node weights and edge weights.
    graph: StableGraph<GraphNode, GraphEdge, Directed, u32>,
    /// Fast $O(1)$ index mapping `SymbolId` -> Petgraph `NodeIndex`.
    symbol_to_node: HashMap<SymbolId, NodeIndex<u32>>,
    /// Dense reverse mapping `NodeIndex` -> `SymbolId`.
    node_to_symbol: Vec<Option<SymbolId>>,
    /// Fast index mapping `FileId` -> list of `SymbolId`s declared in that file for O(1) incremental invalidation.
    file_to_nodes: FileNodeIndex,
    /// Dual compact adjacency index for instantaneous caller/callee traversal.
    adjacency: CompactAdjacencyIndex,
}

impl Default for TarkikGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl TarkikGraph {
    /// Initializes an empty `TarkikGraph`.
    pub fn new() -> Self {
        Self {
            graph: StableGraph::default(),
            symbol_to_node: HashMap::default(),
            node_to_symbol: Vec::new(),
            file_to_nodes: FileNodeIndex::default(),
            adjacency: CompactAdjacencyIndex::new(),
        }
    }

    /// Initializes a `TarkikGraph` with pre-allocated node and edge capacity.
    pub fn with_capacity(nodes: usize, edges: usize) -> Self {
        Self {
            graph: StableGraph::with_capacity(nodes, edges),
            symbol_to_node: HashMap::with_capacity_and_hasher(nodes, Default::default()),
            node_to_symbol: Vec::with_capacity(nodes),
            file_to_nodes: FileNodeIndex::default(),
            adjacency: CompactAdjacencyIndex::with_capacity(nodes),
        }
    }

    /// Inserts a new declaration node into the graph.
    ///
    /// If the symbol already exists, updates the node weight in place and returns its index.
    pub fn add_node(&mut self, node: GraphNode) -> NodeIndex<u32> {
        let sym_id = node.id;
        let file_id = node.file_id;
        if let Some(&existing_idx) = self.symbol_to_node.get(&sym_id) {
            let old_file_id = self.graph[existing_idx].file_id;
            if old_file_id != file_id {
                self.file_to_nodes.remove_symbol(old_file_id, sym_id);
                self.file_to_nodes.insert(file_id, sym_id);
            }
            self.graph[existing_idx] = node;
            existing_idx
        } else {
            let idx = self.graph.add_node(node);
            self.symbol_to_node.insert(sym_id, idx);
            let i = idx.index();
            if i >= self.node_to_symbol.len() {
                self.node_to_symbol.resize(i + 1, None);
            }
            self.node_to_symbol[i] = Some(sym_id);
            self.file_to_nodes.insert(file_id, sym_id);
            idx
        }
    }

    /// Adds a directed edge between two symbols.
    ///
    /// Updates both the internal `StableGraph` and the high-speed `CompactAdjacencyIndex`.
    /// Returns `GraphError::NodeNotFound` if either the source or target symbol is not registered.
    pub fn add_edge(
        &mut self,
        source: SymbolId,
        target: SymbolId,
        edge: GraphEdge,
    ) -> GraphResult<EdgeIndex<u32>> {
        let source_idx = self
            .symbol_to_node
            .get(&source)
            .copied()
            .ok_or(GraphError::NodeNotFound(source))?;

        let target_idx = self
            .symbol_to_node
            .get(&target)
            .copied()
            .ok_or(GraphError::NodeNotFound(target))?;

        // Synchronize compact adjacency
        self.adjacency
            .add_edge(source, target, edge.relationship, edge.confidence);

        // Synchronize Petgraph StableGraph
        let edge_idx = self.graph.add_edge(source_idx, target_idx, edge);
        Ok(edge_idx)
    }

    /// Removes a node and all its incoming and outgoing edges from the graph.
    ///
    /// Indices of remaining nodes stay valid thanks to `StableGraph`.
    pub fn remove_node(&mut self, symbol_id: SymbolId) -> Option<GraphNode> {
        let idx = self.symbol_to_node.remove(&symbol_id)?;
        if let Some(slot) = self.node_to_symbol.get_mut(idx.index()) {
            *slot = None;
        }
        self.adjacency.remove_all_edges_for_node(symbol_id);
        let removed = self.graph.remove_node(idx);
        if let Some(ref node) = removed {
            self.file_to_nodes.remove_symbol(node.file_id, symbol_id);
        }
        removed
    }

    /// Removes all nodes declared in a specific file and disconnects all their incoming and outgoing edges in $O(K)$ time.
    ///
    /// Preserves index stability for all other nodes in the graph.
    pub fn remove_file(&mut self, file_id: FileId) -> Vec<SymbolId> {
        let node_ids_to_remove = self.file_to_nodes.remove_file(file_id);

        for &sym_id in &node_ids_to_remove {
            if let Some(idx) = self.symbol_to_node.remove(&sym_id) {
                if let Some(slot) = self.node_to_symbol.get_mut(idx.index()) {
                    *slot = None;
                }
                self.adjacency.remove_all_edges_for_node(sym_id);
                self.graph.remove_node(idx);
            }
        }

        node_ids_to_remove
    }

    /// Removes a directed edge between `source` and `target`.
    pub fn remove_edge(
        &mut self,
        source: SymbolId,
        target: SymbolId,
        relationship: RelationshipKind,
    ) -> bool {
        let removed_from_adj = self.adjacency.remove_edge(source, target, relationship);

        if let (Some(&src_idx), Some(&tgt_idx)) = (
            self.symbol_to_node.get(&source),
            self.symbol_to_node.get(&target),
        ) {
            // Find edge in StableGraph
            let mut edge_to_remove = None;
            for edge_ref in self.graph.edges_connecting(src_idx, tgt_idx) {
                if edge_ref.weight().relationship == relationship {
                    edge_to_remove = Some(edge_ref.id());
                    break;
                }
            }
            if let Some(edge_id) = edge_to_remove {
                self.graph.remove_edge(edge_id);
            }
        }

        removed_from_adj
    }

    /// Removes all outgoing directed edges originating from `symbol_id`.
    pub fn remove_outgoing_edges(&mut self, symbol_id: SymbolId) {
        self.adjacency.remove_outgoing_edges(symbol_id);
        if let Some(&src_idx) = self.symbol_to_node.get(&symbol_id) {
            let outgoing_edges: Vec<_> = self.graph.edges(src_idx).map(|e| e.id()).collect();
            for edge_id in outgoing_edges {
                self.graph.remove_edge(edge_id);
            }
        }
    }

    /// Checks if a symbol exists as a node in the graph.
    pub fn contains_node(&self, symbol_id: SymbolId) -> bool {
        self.symbol_to_node.contains_key(&symbol_id)
    }

    /// Retrieves an immutable reference to a node by its `SymbolId`.
    pub fn get_node(&self, symbol_id: SymbolId) -> Option<&GraphNode> {
        let idx = self.symbol_to_node.get(&symbol_id)?;
        self.graph.node_weight(*idx)
    }

    /// Retrieves an immutable reference to a node by its Petgraph `NodeIndex`.
    pub fn get_node_by_index(&self, index: NodeIndex<u32>) -> Option<&GraphNode> {
        self.graph.node_weight(index)
    }

    /// Resolves Petgraph `NodeIndex` to `SymbolId`.
    pub fn get_symbol_id(&self, index: NodeIndex<u32>) -> Option<SymbolId> {
        self.node_to_symbol.get(index.index()).copied().flatten()
    }

    /// Resolves `SymbolId` to Petgraph `NodeIndex`.
    pub fn get_node_index(&self, symbol_id: SymbolId) -> Option<NodeIndex<u32>> {
        self.symbol_to_node.get(&symbol_id).copied()
    }

    /// Returns the total number of nodes in the graph.
    pub fn node_count(&self) -> usize {
        self.graph.node_count()
    }

    /// Returns the total number of directed edges in the graph.
    pub fn edge_count(&self) -> usize {
        self.graph.edge_count()
    }

    /// Iterates over all directed edges in the graph without allocating.
    pub fn for_each_edge<F>(&self, mut f: F)
    where
        F: FnMut(SymbolId, SymbolId, &GraphEdge),
    {
        for edge_ref in self.graph.edge_references() {
            if let (Some(src), Some(tgt)) = (
                self.get_symbol_id(edge_ref.source()),
                self.get_symbol_id(edge_ref.target()),
            ) {
                f(src, tgt, edge_ref.weight());
            }
        }
    }

    /// Returns a snapshot list of all directed edges in the graph.
    pub fn all_edges(&self) -> Vec<(SymbolId, SymbolId, GraphEdge)> {
        let mut edges = Vec::with_capacity(self.graph.edge_count());
        self.for_each_edge(|src, tgt, edge| {
            edges.push((src, tgt, edge.clone()));
        });
        edges
    }

    /// Returns direct callees / outgoing edges from `symbol_id`.
    ///
    /// Executes in $O(1)$ without locking or traversing heap-allocated pointer chains.
    pub fn get_callees(&self, symbol_id: SymbolId) -> &[CompactEdge] {
        self.adjacency.get_outgoing(symbol_id)
    }

    /// Returns direct callers / incoming edges into `symbol_id`.
    ///
    /// Executes in $O(1)$ via the compact reverse adjacency table.
    pub fn get_callers(&self, symbol_id: SymbolId) -> &[CompactEdge] {
        self.adjacency.get_incoming(symbol_id)
    }

    /// Returns callees filtered by minimum confidence and optional relationship kind.
    pub fn get_filtered_callees(
        &self,
        symbol_id: SymbolId,
        min_confidence: Confidence,
        kind: Option<RelationshipKind>,
    ) -> Vec<CompactEdge> {
        self.get_callees(symbol_id)
            .iter()
            .copied()
            .filter(|e| {
                e.confidence.meets_threshold(min_confidence)
                    && kind.is_none_or(|k| e.relationship == k)
            })
            .collect()
    }

    /// Returns callers filtered by minimum confidence and optional relationship kind.
    pub fn get_filtered_callers(
        &self,
        symbol_id: SymbolId,
        min_confidence: Confidence,
        kind: Option<RelationshipKind>,
    ) -> Vec<CompactEdge> {
        self.get_callers(symbol_id)
            .iter()
            .copied()
            .filter(|e| {
                e.confidence.meets_threshold(min_confidence)
                    && kind.is_none_or(|k| e.relationship == k)
            })
            .collect()
    }

    /// Computes transitive callees recursively up to `max_depth` hops.
    ///
    /// Uses iterative breadth-first search (BFS) with an explicit visited set to prevent
    /// cycles and native stack overflow.
    pub fn get_callees_recursive(
        &self,
        symbol_id: SymbolId,
        max_depth: usize,
    ) -> Vec<TraversalHop> {
        self.traverse_bfs(symbol_id, max_depth, false)
    }

    /// Computes transitive callers recursively up to `max_depth` hops.
    ///
    /// Uses iterative breadth-first search (BFS) with an explicit visited set.
    pub fn get_callers_recursive(
        &self,
        symbol_id: SymbolId,
        max_depth: usize,
    ) -> Vec<TraversalHop> {
        self.traverse_bfs(symbol_id, max_depth, true)
    }

    fn traverse_bfs(&self, start: SymbolId, max_depth: usize, reverse: bool) -> Vec<TraversalHop> {
        if max_depth == 0 {
            return Vec::new();
        }
        let Some(&start_idx) = self.symbol_to_node.get(&start) else {
            return Vec::new();
        };

        let mut results = Vec::new();
        let mut visited = CompactBitset::with_capacity_bits(self.graph.node_bound());
        let mut queue = VecDeque::new();

        visited.insert(start_idx.index() as u32);
        queue.push_back((start, 0));

        while let Some((curr, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }

            let neighbors = if reverse {
                self.get_callers(curr)
            } else {
                self.get_callees(curr)
            };

            for edge in neighbors {
                if let Some(&nbr_idx) = self.symbol_to_node.get(&edge.target) {
                    if visited.insert(nbr_idx.index() as u32) {
                        let hop = TraversalHop::new(
                            edge.target,
                            depth + 1,
                            edge.relationship,
                            edge.confidence,
                        );
                        results.push(hop);
                        queue.push_back((edge.target, depth + 1));
                    }
                }
            }
        }

        results
    }

    /// Computes out-degree (callee count) for a symbol.
    pub fn out_degree(&self, symbol_id: SymbolId) -> usize {
        self.adjacency.out_degree(symbol_id)
    }

    /// Computes in-degree (caller count) for a symbol.
    pub fn in_degree(&self, symbol_id: SymbolId) -> usize {
        self.adjacency.in_degree(symbol_id)
    }

    /// Returns a reference to the raw Petgraph `StableGraph` backend.
    pub fn raw_graph(&self) -> &StableGraph<GraphNode, GraphEdge, Directed, u32> {
        &self.graph
    }

    /// Returns a reference to the underlying `CompactAdjacencyIndex`.
    pub fn adjacency(&self) -> &CompactAdjacencyIndex {
        &self.adjacency
    }

    /// Counts edges strictly confirmed via lexical scope or direct imports.
    pub fn confirmed_edge_count(&self) -> usize {
        self.graph
            .edge_weights()
            .filter(|e| e.confidence.is_confirmed())
            .count()
    }

    /// Counts edges inferred via heuristic global candidate matching.
    pub fn inferred_edge_count(&self) -> usize {
        self.graph
            .edge_weights()
            .filter(|e| matches!(e.confidence, Confidence::Inferred))
            .count()
    }

    /// Counts edges marked unresolved (e.g. unknown external dependencies).
    pub fn unresolved_edge_count(&self) -> usize {
        self.graph
            .edge_weights()
            .filter(|e| e.confidence.is_unresolved())
            .count()
    }

    /// Materializes a compact `SoaCsrGraph` snapshot from the current `TarkikGraph` state.
    pub fn build_soa_csr(&self) -> SoaCsrGraph {
        let mut symbols = Vec::with_capacity(self.symbol_to_node.len());
        let mut sym_to_idx: HashMap<SymbolId, NodeIdx> =
            HashMap::with_capacity_and_hasher(self.symbol_to_node.len(), Default::default());
        for &sym in self.symbol_to_node.keys() {
            let idx = symbols.len() as NodeIdx;
            symbols.push(sym);
            sym_to_idx.insert(sym, idx);
        }

        let mut edges = Vec::with_capacity(self.graph.edge_count());
        self.for_each_edge(|src, dst, edge| {
            if let (Some(&s_idx), Some(&d_idx)) = (sym_to_idx.get(&src), sym_to_idx.get(&dst)) {
                let line = edge
                    .call_site_span
                    .map(|sp| sp.start.line)
                    .or(edge.source_line)
                    .unwrap_or(0);
                edges.push((
                    s_idx,
                    d_idx,
                    PackedEdgeMeta::new(line, edge.relationship, edge.confidence),
                ));
            }
        });

        SoaCsrGraph::from_base(&symbols, &edges)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{FileId, Position, Span, StringId, SymbolKind, Visibility};

    fn make_test_node(id: u64, name_id: u32) -> GraphNode {
        GraphNode::new(
            SymbolId::new(id),
            StringId::new(name_id),
            StringId::new(name_id),
            SymbolKind::Function,
            Visibility::Public,
            FileId::new(1),
            Span::new(Position::new(1, 1, 0), Position::new(10, 1, 100)),
            Confidence::Confirmed,
            false,
        )
    }

    #[test]
    fn test_tarkik_graph_crud_and_traversal() {
        let mut graph = TarkikGraph::new();
        let sym_a = SymbolId::new(1);
        let sym_b = SymbolId::new(2);
        let sym_c = SymbolId::new(3);

        graph.add_node(make_test_node(1, 101));
        graph.add_node(make_test_node(2, 102));
        graph.add_node(make_test_node(3, 103));

        assert_eq!(graph.node_count(), 3);

        // A calls B
        graph
            .add_edge(
                sym_a,
                sym_b,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();

        // B calls C
        graph
            .add_edge(
                sym_b,
                sym_c,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Inferred),
            )
            .unwrap();

        assert_eq!(graph.edge_count(), 2);
        assert_eq!(graph.confirmed_edge_count(), 1);
        assert_eq!(graph.inferred_edge_count(), 1);

        // Immediate callees & callers
        let a_callees = graph.get_callees(sym_a);
        assert_eq!(a_callees.len(), 1);
        assert_eq!(a_callees[0].target, sym_b);

        let b_callers = graph.get_callers(sym_b);
        assert_eq!(b_callers.len(), 1);
        assert_eq!(b_callers[0].target, sym_a);

        // Recursive callees of A (depth 2)
        let hops = graph.get_callees_recursive(sym_a, 2);
        assert_eq!(hops.len(), 2);
        assert_eq!(hops[0].symbol_id, sym_b);
        assert_eq!(hops[0].depth, 1);
        assert_eq!(hops[1].symbol_id, sym_c);
        assert_eq!(hops[1].depth, 2);

        // Recursive callers of C (depth 2)
        let caller_hops = graph.get_callers_recursive(sym_c, 2);
        assert_eq!(caller_hops.len(), 2);
        assert_eq!(caller_hops[0].symbol_id, sym_b);
        assert_eq!(caller_hops[1].symbol_id, sym_a);
    }
}
