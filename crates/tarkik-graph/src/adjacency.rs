//! Compact bidirectional adjacency index for high-speed caller/callee lookups.
//!
//! Complies with Phase 4 architecture (`TASK-024`): stores outgoing (callees) and incoming (callers)
//! relationships in contiguous, cache-friendly `SmallVec<[CompactEdge; 8]>` buffers.
//! For functions with 8 or fewer connections, operations require zero secondary heap allocations.

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::HashMap;
use tarkik_core::{Confidence, RelationshipKind, SymbolId};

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

// ── Phase 3: Single-Bitmap SoA CSR + Overlay ────────────────────────────────

/// Ephemeral revision-scoped 32-bit node index for SoA CSR storage.
pub type NodeIdx = u32;

/// Compact word-packed bitset (`Vec<u64>`) for `stale_sources` and BFS visited sets.
///
/// For 200k symbols, this occupies ~25 KB with O(1) bit checks and zero unsafe code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactBitset {
    words: Vec<u64>,
    count: usize,
}

impl CompactBitset {
    /// Creates an empty bitset.
    pub fn new() -> Self {
        Self {
            words: Vec::new(),
            count: 0,
        }
    }

    /// Pre-allocates storage for at least `num_bits` bits.
    pub fn with_capacity_bits(num_bits: usize) -> Self {
        let num_words = num_bits.div_ceil(64);
        Self {
            words: vec![0; num_words],
            count: 0,
        }
    }

    /// Returns `true` if bit `idx` is set.
    #[inline]
    pub fn contains(&self, idx: u32) -> bool {
        let word_idx = (idx as usize) >> 6;
        let bit_mask = 1u64 << (idx & 63);
        self.words
            .get(word_idx)
            .is_some_and(|&w| (w & bit_mask) != 0)
    }

    /// Sets bit `idx`. Returns `true` if it was not previously set.
    #[inline]
    pub fn insert(&mut self, idx: u32) -> bool {
        let word_idx = (idx as usize) >> 6;
        if word_idx >= self.words.len() {
            self.words.resize(word_idx + 1, 0);
        }
        let bit_mask = 1u64 << (idx & 63);
        let word = &mut self.words[word_idx];
        if (*word & bit_mask) == 0 {
            *word |= bit_mask;
            self.count += 1;
            true
        } else {
            false
        }
    }

    /// Clears bit `idx`. Returns `true` if it was previously set.
    #[inline]
    pub fn remove(&mut self, idx: u32) -> bool {
        let word_idx = (idx as usize) >> 6;
        let Some(word) = self.words.get_mut(word_idx) else {
            return false;
        };
        let bit_mask = 1u64 << (idx & 63);
        if (*word & bit_mask) != 0 {
            *word &= !bit_mask;
            self.count -= 1;
            true
        } else {
            false
        }
    }

    /// Clears all bits.
    pub fn clear(&mut self) {
        self.words.fill(0);
        self.count = 0;
    }

    /// Number of set bits.
    #[inline]
    pub fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` if no bits are set.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

/// 4-byte packed edge metadata: `line: 24-bit | kind: 4-bit | conf: 4-bit`.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PackedEdgeMeta(u32);

const _: () = assert!(std::mem::size_of::<PackedEdgeMeta>() == 4);

impl PackedEdgeMeta {
    const LINE_MASK: u32 = 0x00FF_FFFF;
    const KIND_SHIFT: u32 = 24;
    const CONF_SHIFT: u32 = 28;

    /// Packs `line` (clamped to 24 bits), `RelationshipKind` (4 bits), and `Confidence` (4 bits).
    #[inline]
    pub const fn new(line: u32, kind: RelationshipKind, confidence: Confidence) -> Self {
        let line_bits = if line > Self::LINE_MASK {
            Self::LINE_MASK
        } else {
            line
        };
        let kind_bits = ((kind as u8) as u32) & 0x0F;
        let conf_bits = match confidence {
            Confidence::Confirmed => 0u32,
            Confidence::Inferred => 1u32,
            Confidence::Unresolved => 2u32,
        };
        Self(line_bits | (kind_bits << Self::KIND_SHIFT) | (conf_bits << Self::CONF_SHIFT))
    }

    /// Extracts the 24-bit source line number.
    #[inline]
    pub const fn line(self) -> u32 {
        self.0 & Self::LINE_MASK
    }

    /// Extracts the `RelationshipKind`.
    #[inline]
    pub const fn kind(self) -> RelationshipKind {
        match (self.0 >> Self::KIND_SHIFT) & 0x0F {
            0 => RelationshipKind::Calls,
            1 => RelationshipKind::Imports,
            2 => RelationshipKind::Inherits,
            3 => RelationshipKind::Implements,
            4 => RelationshipKind::ReadsFrom,
            5 => RelationshipKind::WritesTo,
            6 => RelationshipKind::DependsOn,
            7 => RelationshipKind::UsesConfiguration,
            8 => RelationshipKind::TestedBy,
            9 => RelationshipKind::RoutesTo,
            _ => RelationshipKind::DependsOn,
        }
    }

    /// Extracts the `Confidence` tier.
    #[inline]
    pub const fn confidence(self) -> Confidence {
        match (self.0 >> Self::CONF_SHIFT) & 0x0F {
            0 => Confidence::Confirmed,
            1 => Confidence::Inferred,
            _ => Confidence::Unresolved,
        }
    }

    /// Returns the raw `u32` representation.
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Structure-of-Arrays (SoA) Compressed Sparse Row (CSR) graph with a single-bitmap
/// `stale_sources` overlay for zero-ghost watch-mode incremental updates.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SoaCsrGraph {
    base_node_count: u32,
    node_to_symbol: Vec<SymbolId>,
    symbol_to_node: HashMap<SymbolId, NodeIdx>,
    // Base Forward CSR (SoA)
    out_offsets: Vec<u32>,
    out_targets: Vec<NodeIdx>,
    out_meta: Vec<PackedEdgeMeta>,
    // Base Reverse CSR (SoA)
    in_offsets: Vec<u32>,
    in_sources: Vec<NodeIdx>,
    in_meta: Vec<PackedEdgeMeta>,
    // Single-bitmap invalidation + delta overlay
    stale_sources: CompactBitset,
    delta_out: HashMap<NodeIdx, SmallVec<[(NodeIdx, PackedEdgeMeta); 4]>>,
    delta_in: HashMap<NodeIdx, SmallVec<[(NodeIdx, PackedEdgeMeta); 4]>>,
}

impl SoaCsrGraph {
    /// Builds an immutable SoA CSR base from `symbols` (`NodeIdx = 0..symbols.len()`)
    /// and directed `edges` `(src_idx, dst_idx, meta)`.
    pub fn from_base(symbols: &[SymbolId], edges: &[(NodeIdx, NodeIdx, PackedEdgeMeta)]) -> Self {
        let n = symbols.len();
        let base_node_count = n as u32;
        let mut node_to_symbol = Vec::with_capacity(n);
        let mut symbol_to_node = HashMap::with_capacity(n);
        for (i, &sym) in symbols.iter().enumerate() {
            node_to_symbol.push(sym);
            symbol_to_node.insert(sym, i as NodeIdx);
        }

        // Count degrees
        let mut out_counts = vec![0u32; n];
        let mut in_counts = vec![0u32; n];
        for &(src, dst, _) in edges {
            if (src as usize) < n && (dst as usize) < n {
                out_counts[src as usize] += 1;
                in_counts[dst as usize] += 1;
            }
        }

        // Prefix sums
        let mut out_offsets = Vec::with_capacity(n + 1);
        let mut in_offsets = Vec::with_capacity(n + 1);
        let mut out_acc = 0u32;
        let mut in_acc = 0u32;
        out_offsets.push(0);
        in_offsets.push(0);
        for i in 0..n {
            out_acc += out_counts[i];
            in_acc += in_counts[i];
            out_offsets.push(out_acc);
            in_offsets.push(in_acc);
        }

        let valid_edges = out_acc as usize;
        let mut out_targets = vec![0u32; valid_edges];
        let mut out_meta = vec![PackedEdgeMeta(0); valid_edges];
        let mut in_sources = vec![0u32; valid_edges];
        let mut in_meta = vec![PackedEdgeMeta(0); valid_edges];

        let mut out_cursor = out_offsets[..n].to_vec();
        let mut in_cursor = in_offsets[..n].to_vec();

        for &(src, dst, meta) in edges {
            if (src as usize) < n && (dst as usize) < n {
                let o_pos = out_cursor[src as usize] as usize;
                out_cursor[src as usize] += 1;
                out_targets[o_pos] = dst;
                out_meta[o_pos] = meta;

                let i_pos = in_cursor[dst as usize] as usize;
                in_cursor[dst as usize] += 1;
                in_sources[i_pos] = src;
                in_meta[i_pos] = meta;
            }
        }

        Self {
            base_node_count,
            node_to_symbol,
            symbol_to_node,
            out_offsets,
            out_targets,
            out_meta,
            in_offsets,
            in_sources,
            in_meta,
            stale_sources: CompactBitset::with_capacity_bits(n),
            delta_out: HashMap::new(),
            delta_in: HashMap::new(),
        }
    }

    /// Registers a symbol in the graph, allocating a new `NodeIdx >= base_node_count` if absent.
    pub fn add_node(&mut self, symbol: SymbolId) -> NodeIdx {
        if let Some(&idx) = self.symbol_to_node.get(&symbol) {
            return idx;
        }
        let idx = self.node_to_symbol.len() as NodeIdx;
        self.node_to_symbol.push(symbol);
        self.symbol_to_node.insert(symbol, idx);
        idx
    }

    /// Resolves a `SymbolId` to its current `NodeIdx`.
    #[inline]
    pub fn node_idx(&self, symbol: SymbolId) -> Option<NodeIdx> {
        self.symbol_to_node.get(&symbol).copied()
    }

    /// Resolves a `NodeIdx` to its stable `SymbolId`.
    #[inline]
    pub fn symbol_id(&self, idx: NodeIdx) -> Option<SymbolId> {
        self.node_to_symbol.get(idx as usize).copied()
    }

    /// Number of nodes in the immutable base CSR.
    #[inline]
    pub fn base_node_count(&self) -> u32 {
        self.base_node_count
    }

    /// Total number of nodes (base + watch-mode additions).
    #[inline]
    pub fn total_node_count(&self) -> usize {
        self.node_to_symbol.len()
    }

    /// Number of base nodes currently marked stale in `stale_sources`.
    #[inline]
    pub fn stale_source_count(&self) -> usize {
        self.stale_sources.len()
    }

    /// Replaces all outgoing edges of `u` in the overlay.
    ///
    /// - Marks `u` in `stale_sources` if `u < base_node_count`.
    /// - If `u` was previously edited before compaction, removes `u`'s prior `delta_out[u]`
    ///   targets from `delta_in` before writing the new `delta_out[u]`.
    pub fn update_outgoing(&mut self, u: NodeIdx, new_edges: &[(NodeIdx, PackedEdgeMeta)]) {
        if u < self.base_node_count {
            self.stale_sources.insert(u);
        }

        if let Some(prev_out) = self.delta_out.remove(&u) {
            for (prev_dst, _) in prev_out {
                if let Some(in_list) = self.delta_in.get_mut(&prev_dst) {
                    in_list.retain(|(src, _)| *src != u);
                    if in_list.is_empty() {
                        self.delta_in.remove(&prev_dst);
                    }
                }
            }
        }

        if !new_edges.is_empty() {
            let mut out_vec = SmallVec::with_capacity(new_edges.len());
            for &(v, meta) in new_edges {
                out_vec.push((v, meta));
                self.delta_in.entry(v).or_default().push((u, meta));
            }
            self.delta_out.insert(u, out_vec);
        }
    }

    /// Clears all outgoing edges of `u`.
    pub fn clear_outgoing(&mut self, u: NodeIdx) {
        self.update_outgoing(u, &[]);
    }

    /// Forward scan `(u)`: visits all active outgoing edges `(target, meta)` from `u`.
    #[inline]
    pub fn for_each_outgoing<F>(&self, u: NodeIdx, mut f: F)
    where
        F: FnMut(NodeIdx, PackedEdgeMeta),
    {
        if u < self.base_node_count && !self.stale_sources.contains(u) {
            let start = self.out_offsets[u as usize] as usize;
            let end = self.out_offsets[u as usize + 1] as usize;
            for i in start..end {
                f(self.out_targets[i], self.out_meta[i]);
            }
        }
        if let Some(delta) = self.delta_out.get(&u) {
            for &(v, meta) in delta {
                f(v, meta);
            }
        }
    }

    /// Returns all active outgoing edges `(target, meta)` from `u`.
    pub fn outgoing(&self, u: NodeIdx) -> SmallVec<[(NodeIdx, PackedEdgeMeta); 8]> {
        let mut out = SmallVec::new();
        self.for_each_outgoing(u, |v, meta| out.push((v, meta)));
        out
    }

    /// Reverse scan `(v)`: visits all active incoming edges `(source, meta)` into `v`.
    #[inline]
    pub fn for_each_incoming<F>(&self, v: NodeIdx, mut f: F)
    where
        F: FnMut(NodeIdx, PackedEdgeMeta),
    {
        if v < self.base_node_count {
            let start = self.in_offsets[v as usize] as usize;
            let end = self.in_offsets[v as usize + 1] as usize;
            for i in start..end {
                let src = self.in_sources[i];
                if !self.stale_sources.contains(src) {
                    f(src, self.in_meta[i]);
                }
            }
        }
        if let Some(delta) = self.delta_in.get(&v) {
            for &(src, meta) in delta {
                f(src, meta);
            }
        }
    }

    /// Returns all active incoming edges `(source, meta)` into `v`.
    pub fn incoming(&self, v: NodeIdx) -> SmallVec<[(NodeIdx, PackedEdgeMeta); 8]> {
        let mut inc = SmallVec::new();
        self.for_each_incoming(v, |u, meta| inc.push((u, meta)));
        inc
    }

    /// Depth-bounded forward BFS using `CompactBitset` for the visited set.
    pub fn bfs_forward(
        &self,
        start: NodeIdx,
        max_depth: usize,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.bfs_impl(start, max_depth, false)
    }

    /// Depth-bounded reverse BFS (impact/caller analysis) using `CompactBitset` for the visited set.
    pub fn bfs_reverse(
        &self,
        start: NodeIdx,
        max_depth: usize,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.bfs_impl(start, max_depth, true)
    }

    fn bfs_impl(
        &self,
        start: NodeIdx,
        max_depth: usize,
        reverse: bool,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        if max_depth == 0 || (start as usize) >= self.node_to_symbol.len() {
            return Vec::new();
        }
        let mut results = Vec::new();
        let mut visited = CompactBitset::with_capacity_bits(self.node_to_symbol.len());
        let mut queue = std::collections::VecDeque::new();
        visited.insert(start);
        queue.push_back((start, 0usize));

        while let Some((curr, depth)) = queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            if reverse {
                self.for_each_incoming(curr, |nbr, meta| {
                    if visited.insert(nbr) {
                        results.push((nbr, depth + 1, meta));
                        queue.push_back((nbr, depth + 1));
                    }
                });
            } else {
                self.for_each_outgoing(curr, |nbr, meta| {
                    if visited.insert(nbr) {
                        results.push((nbr, depth + 1, meta));
                        queue.push_back((nbr, depth + 1));
                    }
                });
            }
        }
        results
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

    #[test]
    fn test_packed_edge_meta_layout_and_roundtrip() {
        assert_eq!(std::mem::size_of::<PackedEdgeMeta>(), 4);
        let kinds = [
            RelationshipKind::Calls,
            RelationshipKind::Imports,
            RelationshipKind::Inherits,
            RelationshipKind::Implements,
            RelationshipKind::ReadsFrom,
            RelationshipKind::WritesTo,
            RelationshipKind::DependsOn,
            RelationshipKind::UsesConfiguration,
            RelationshipKind::TestedBy,
            RelationshipKind::RoutesTo,
        ];
        let confs = [
            Confidence::Confirmed,
            Confidence::Inferred,
            Confidence::Unresolved,
        ];
        for (ki, &kind) in kinds.iter().enumerate() {
            for &conf in &confs {
                let line = (ki as u32) * 1000 + 42;
                let meta = PackedEdgeMeta::new(line, kind, conf);
                assert_eq!(meta.line(), line);
                assert_eq!(meta.kind(), kind);
                assert_eq!(meta.confidence(), conf);
            }
        }
        // 24-bit clamping
        let clamped = PackedEdgeMeta::new(u32::MAX, RelationshipKind::Calls, Confidence::Confirmed);
        assert_eq!(clamped.line(), 0x00FF_FFFF);
    }

    #[test]
    fn test_soa_csr_new_node_bounds_and_reedit() {
        let syms = vec![SymbolId::new(10), SymbolId::new(20), SymbolId::new(30)];
        let m1 = PackedEdgeMeta::new(10, RelationshipKind::Calls, Confidence::Confirmed);
        let m2 = PackedEdgeMeta::new(20, RelationshipKind::Imports, Confidence::Inferred);
        let mut g = SoaCsrGraph::from_base(&syms, &[(0, 1, m1), (1, 2, m1)]);

        // Add brand-new node (NodeIdx = 3 >= base_node_count = 3)
        let new_u = g.add_node(SymbolId::new(40));
        assert!(new_u >= g.base_node_count());
        assert!(g.outgoing(new_u).is_empty());
        assert!(g.incoming(new_u).is_empty());

        // Edit node 0 to point to new_u, then re-edit node 0 to point to node 2 instead
        g.update_outgoing(0, &[(new_u, m2)]);
        assert_eq!(g.incoming(new_u).as_slice(), &[(0, m2)]);
        assert!(g.incoming(1).is_empty()); // base edge 0->1 tombstoned via stale_sources

        g.update_outgoing(0, &[(2, m2)]);
        assert!(g.incoming(new_u).is_empty()); // prior delta_out[0] removed from delta_in[new_u]
        assert_eq!(g.outgoing(0).as_slice(), &[(2, m2)]);
        let mut inc2 = g.incoming(2).to_vec();
        inc2.sort_by_key(|&(src, _)| src);
        assert_eq!(inc2, vec![(0, m2), (1, m1)]);

        // New node edges
        g.update_outgoing(new_u, &[(1, m1)]);
        assert_eq!(g.outgoing(new_u).as_slice(), &[(1, m1)]);
        assert_eq!(g.incoming(1).as_slice(), &[(new_u, m1)]);
    }

    #[test]
    fn test_soa_csr_differential_randomized() {
        // Deterministic SplitMix64 PRNG
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next_u64 = || -> u64 {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };

        let base_n = 32usize;
        let syms: Vec<SymbolId> = (0..base_n)
            .map(|i| SymbolId::new(1000 + i as u64))
            .collect();
        let mut ref_out: HashMap<NodeIdx, Vec<(NodeIdx, PackedEdgeMeta)>> = HashMap::new();
        let mut base_edges = Vec::new();
        for _ in 0..80 {
            let src = (next_u64() as usize % base_n) as NodeIdx;
            let dst = (next_u64() as usize % base_n) as NodeIdx;
            let meta = PackedEdgeMeta::new(
                (next_u64() % 500) as u32,
                RelationshipKind::Calls,
                Confidence::Confirmed,
            );
            base_edges.push((src, dst, meta));
            ref_out.entry(src).or_default().push((dst, meta));
        }

        let mut csr = SoaCsrGraph::from_base(&syms, &base_edges);
        let mut total_nodes = base_n;

        // Run 400 random add-node / edit-outgoing / clear-outgoing / re-edit operations
        for step in 0..400 {
            let op = next_u64() % 10;
            if op < 2 && total_nodes < 64 {
                // Add brand-new node (NodeIdx >= base_node_count)
                let sym = SymbolId::new(2000 + total_nodes as u64);
                let idx = csr.add_node(sym);
                assert_eq!(idx as usize, total_nodes);
                total_nodes += 1;
            } else if op < 4 {
                // Clear outgoing edges of a random node
                let u = (next_u64() as usize % total_nodes) as NodeIdx;
                csr.clear_outgoing(u);
                ref_out.remove(&u);
            } else {
                // Update / re-edit outgoing edges of a random node
                let u = (next_u64() as usize % total_nodes) as NodeIdx;
                let deg = (next_u64() % 5) as usize;
                let mut new_edges = Vec::with_capacity(deg);
                for _ in 0..deg {
                    let v = (next_u64() as usize % total_nodes) as NodeIdx;
                    let meta = PackedEdgeMeta::new(
                        (step * 10) as u32,
                        if step % 2 == 0 {
                            RelationshipKind::Calls
                        } else {
                            RelationshipKind::Imports
                        },
                        Confidence::Inferred,
                    );
                    new_edges.push((v, meta));
                }
                csr.update_outgoing(u, &new_edges);
                if new_edges.is_empty() {
                    ref_out.remove(&u);
                } else {
                    ref_out.insert(u, new_edges);
                }
            }

            // Differential check every 20 steps (and on last step)
            if step % 20 == 19 || step == 399 {
                for u in 0..(total_nodes as NodeIdx) {
                    let mut actual_out = csr.outgoing(u).to_vec();
                    actual_out.sort_by_key(|&(v, m)| (v, m.raw()));
                    let mut expected_out = ref_out.get(&u).cloned().unwrap_or_default();
                    expected_out.sort_by_key(|&(v, m)| (v, m.raw()));
                    assert_eq!(
                        actual_out, expected_out,
                        "forward mismatch at u={u} step={step}"
                    );

                    let mut actual_in = csr.incoming(u).to_vec();
                    actual_in.sort_by_key(|&(s, m)| (s, m.raw()));
                    let mut expected_in = Vec::new();
                    for (&src, targets) in &ref_out {
                        for &(dst, m) in targets {
                            if dst == u {
                                expected_in.push((src, m));
                            }
                        }
                    }
                    expected_in.sort_by_key(|&(s, m)| (s, m.raw()));
                    assert_eq!(
                        actual_in, expected_in,
                        "reverse mismatch at v={u} step={step}"
                    );
                }
            }
        }

        // Verify BFS visited set consistency on a random start node
        let start = 0 as NodeIdx;
        let fwd = csr.bfs_forward(start, 3);
        let mut seen = std::collections::HashSet::new();
        for (n, depth, _) in &fwd {
            assert!(*depth >= 1 && *depth <= 3);
            assert!(seen.insert(*n), "duplicate node in BFS");
        }
        let rev = csr.bfs_reverse(start, 3);
        let mut seen_rev = std::collections::HashSet::new();
        for (n, depth, _) in &rev {
            assert!(*depth >= 1 && *depth <= 3);
            assert!(seen_rev.insert(*n), "duplicate node in reverse BFS");
        }
    }

    #[test]
    fn test_soa_csr_empty_oob_and_self_loop_edges() {
        let empty = SoaCsrGraph::from_base(&[], &[]);
        assert_eq!(empty.base_node_count(), 0);
        assert!(empty.outgoing(0).is_empty());
        assert!(empty.incoming(0).is_empty());
        assert!(empty.bfs_forward(0, 3).is_empty());
        assert!(empty.bfs_reverse(0, 3).is_empty());

        let m1 = PackedEdgeMeta::new(10, RelationshipKind::Calls, Confidence::Confirmed);
        let m2 = PackedEdgeMeta::new(20, RelationshipKind::Imports, Confidence::Inferred);
        let mut g = SoaCsrGraph::from_base(&[SymbolId::new(1)], &[(0, 0, m1)]);
        assert_eq!(g.outgoing(0).as_slice(), &[(0, m1)]);
        assert_eq!(g.incoming(0).as_slice(), &[(0, m1)]);

        // Re-edit self-loop with duplicate target edges, then clear
        g.update_outgoing(0, &[(0, m1), (0, m2)]);
        assert_eq!(g.outgoing(0).len(), 2);
        assert_eq!(g.incoming(0).len(), 2);

        g.clear_outgoing(0);
        assert!(g.outgoing(0).is_empty());
        assert!(g.incoming(0).is_empty());

        // Out-of-bounds NodeIdx queries must not panic
        assert!(g.outgoing(999).is_empty());
        assert!(g.incoming(999).is_empty());
        assert!(g.bfs_forward(999, 2).is_empty());
    }
}
