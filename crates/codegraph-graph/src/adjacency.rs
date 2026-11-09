//! Compact bidirectional adjacency index for high-speed caller/callee lookups.
//!
//! Complies with Phase 4 architecture (`TASK-024`): stores outgoing (callees) and incoming (callers)
//! relationships in contiguous, cache-friendly `SmallVec<[CompactEdge; 8]>` buffers.
//! For functions with 8 or fewer connections, operations require zero secondary heap allocations.

use std::collections::HashMap;
use codegraph_core::{Confidence, RelationshipKind, SymbolId};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::edge::CompactEdge;

/// Compact bidirectional adjacency index.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactAdjacencyIndex {
    /// Outgoing edges: Source -> Vec<CompactEdge(Target, Relationship, Confidence)>.
    outgoing: HashMap<SymbolId, SmallVec<[CompactEdge; 8]>>,
    /// Incoming edges: Target -> Vec<CompactEdge(Source, Relationship, Confidence)>.
    incoming: HashMap<SymbolId, SmallVec<[CompactEdge; 8]>>,
}

impl CompactAdjacencyIndex {
    /// Creates an empty adjacency index.
    pub fn new() -> Self {
        Self {
            outgoing: HashMap::new(),
            incoming: HashMap::new(),
        }
    }

    /// Pre-allocates space for a given number of symbols.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            outgoing: HashMap::with_capacity(capacity),
            incoming: HashMap::with_capacity(capacity),
        }
    }

    /// Adds a directed edge from `source` to `target`.
    ///
    /// If an edge between the same pair with the same `RelationshipKind` already exists:
    /// - If the new edge has higher confidence (e.g. `Confirmed` vs `Inferred`), the confidence is upgraded.
    /// - Otherwise, duplicate insertion is a no-op to maintain deterministic idempotence.
    pub fn add_edge(
        &mut self,
        source: SymbolId,
        target: SymbolId,
        relationship: RelationshipKind,
        confidence: Confidence,
    ) {
        // 1. Update Outgoing
        let out_list = self.outgoing.entry(source).or_default();
        if let Some(existing) = out_list
            .iter_mut()
            .find(|e| e.target == target && e.relationship == relationship)
        {
            if confidence.is_higher_than(existing.confidence) {
                existing.confidence = confidence;
            }
        } else {
            out_list.push(CompactEdge::new(target, relationship, confidence));
        }

        // 2. Update Incoming (note: target's incoming list stores source as the neighbor)
        let in_list = self.incoming.entry(target).or_default();
        if let Some(existing) = in_list
            .iter_mut()
            .find(|e| e.target == source && e.relationship == relationship)
        {
            if confidence.is_higher_than(existing.confidence) {
                existing.confidence = confidence;
            }
        } else {
            in_list.push(CompactEdge::new(source, relationship, confidence));
        }
    }

    /// Removes a directed edge from `source` to `target` with the given relationship.
    /// Returns `true` if the edge was found and removed.
    pub fn remove_edge(
        &mut self,
        source: SymbolId,
        target: SymbolId,
        relationship: RelationshipKind,
    ) -> bool {
        let mut removed = false;

        if let Some(out_list) = self.outgoing.get_mut(&source) {
            if let Some(idx) = out_list
                .iter()
                .position(|e| e.target == target && e.relationship == relationship)
            {
                out_list.swap_remove(idx);
                removed = true;
            }
        }

        if let Some(in_list) = self.incoming.get_mut(&target) {
            if let Some(idx) = in_list
                .iter()
                .position(|e| e.target == source && e.relationship == relationship)
            {
                in_list.swap_remove(idx);
            }
        }

        removed
    }

    /// Removes all outgoing and incoming edges associated with the given symbol.
    pub fn remove_all_edges_for_node(&mut self, symbol_id: SymbolId) {
        // Remove from neighbors' incoming lists
        if let Some(out_edges) = self.outgoing.remove(&symbol_id) {
            for out_edge in out_edges {
                if let Some(in_list) = self.incoming.get_mut(&out_edge.target) {
                    in_list.retain(|e| e.target != symbol_id);
                }
            }
        }

        // Remove from neighbors' outgoing lists
        if let Some(in_edges) = self.incoming.remove(&symbol_id) {
            for in_edge in in_edges {
                if let Some(out_list) = self.outgoing.get_mut(&in_edge.target) {
                    out_list.retain(|e| e.target != symbol_id);
                }
            }
        }
    }

    /// Removes all outgoing edges originating from the given symbol.
    pub fn remove_outgoing_edges(&mut self, source: SymbolId) {
        if let Some(out_edges) = self.outgoing.remove(&source) {
            for out_edge in out_edges {
                if let Some(in_list) = self.incoming.get_mut(&out_edge.target) {
                    in_list.retain(|e| e.target != source);
                }
            }
        }
    }

    /// Returns all outgoing adjacent edges (e.g. callees or dependencies).
    pub fn get_outgoing(&self, source: SymbolId) -> &[CompactEdge] {
        self.outgoing
            .get(&source)
            .map(|list| list.as_slice())
            .unwrap_or(&[])
    }

    /// Returns all incoming adjacent edges (e.g. callers or dependents).
    pub fn get_incoming(&self, target: SymbolId) -> &[CompactEdge] {
        self.incoming
            .get(&target)
            .map(|list| list.as_slice())
            .unwrap_or(&[])
    }

    /// Computes the out-degree (number of outgoing edges) for a symbol.
    pub fn out_degree(&self, source: SymbolId) -> usize {
        self.outgoing.get(&source).map(|v| v.len()).unwrap_or(0)
    }

    /// Computes the in-degree (number of incoming edges) for a symbol.
    pub fn in_degree(&self, target: SymbolId) -> usize {
        self.incoming.get(&target).map(|v| v.len()).unwrap_or(0)
    }

    /// Returns the total count of directed edges stored in the index.
    pub fn total_edge_count(&self) -> usize {
        self.outgoing.values().map(|v| v.len()).sum()
    }

    /// Returns whether any edges exist for the given symbol.
    pub fn has_edges(&self, symbol_id: SymbolId) -> bool {
        self.out_degree(symbol_id) > 0 || self.in_degree(symbol_id) > 0
    }

    /// Clears all adjacency records.
    pub fn clear(&mut self) {
        self.outgoing.clear();
        self.incoming.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_compact_adjacency_bidirectional_and_upgrade() {
        let mut adj = CompactAdjacencyIndex::new();
        let sym_a = SymbolId::new(10);
        let sym_b = SymbolId::new(20);

        // Add Inferred edge A -> B
        adj.add_edge(sym_a, sym_b, RelationshipKind::Calls, Confidence::Inferred);

        assert_eq!(adj.out_degree(sym_a), 1);
        assert_eq!(adj.in_degree(sym_b), 1);
        assert_eq!(adj.get_outgoing(sym_a)[0].confidence, Confidence::Inferred);
        assert_eq!(adj.get_incoming(sym_b)[0].confidence, Confidence::Inferred);
        assert_eq!(adj.get_incoming(sym_b)[0].target, sym_a);

        // Upgrade edge A -> B to Confirmed
        adj.add_edge(sym_a, sym_b, RelationshipKind::Calls, Confidence::Confirmed);
        assert_eq!(adj.out_degree(sym_a), 1);
        assert_eq!(adj.get_outgoing(sym_a)[0].confidence, Confidence::Confirmed);
        assert_eq!(adj.get_incoming(sym_b)[0].confidence, Confidence::Confirmed);

        // Removal
        assert!(adj.remove_edge(sym_a, sym_b, RelationshipKind::Calls));
        assert_eq!(adj.out_degree(sym_a), 0);
        assert_eq!(adj.in_degree(sym_b), 0);
    }

    #[test]
    fn test_remove_all_edges_for_node() {
        let mut adj = CompactAdjacencyIndex::new();
        let a = SymbolId::new(1);
        let b = SymbolId::new(2);
        let c = SymbolId::new(3);

        adj.add_edge(a, b, RelationshipKind::Calls, Confidence::Confirmed);
        adj.add_edge(c, b, RelationshipKind::Calls, Confidence::Confirmed);
        adj.add_edge(b, a, RelationshipKind::Imports, Confidence::Confirmed);

        assert_eq!(adj.in_degree(b), 2);
        assert_eq!(adj.out_degree(b), 1);

        // Remove node b
        adj.remove_all_edges_for_node(b);
        assert_eq!(adj.in_degree(b), 0);
        assert_eq!(adj.out_degree(b), 0);
        assert_eq!(adj.out_degree(a), 0);
        assert_eq!(adj.out_degree(c), 0);
    }
}
