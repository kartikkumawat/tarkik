//! Compact bidirectional adjacency index for high-speed caller/callee lookups.
//!
//! Complies with Phase 4 architecture (`TASK-024`): stores outgoing (callees) and incoming (callers)
//! relationships in contiguous, cache-friendly `SmallVec<[CompactEdge; 8]>` buffers.
//! For functions with 8 or fewer connections, operations require zero secondary heap allocations.

use bytemuck::{Pod, Zeroable};
use foldhash::HashMap;
use roaring::RoaringBitmap;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use tarkik_core::{Confidence, EdgeProvenance, RelationshipKind, SymbolId};

use crate::edge::CompactEdge;
use crate::error::{GraphError, GraphResult};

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
            outgoing: HashMap::default(),
            incoming: HashMap::default(),
        }
    }

    /// Pre-allocates space for a given number of symbols.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            outgoing: HashMap::with_capacity_and_hasher(capacity, Default::default()),
            incoming: HashMap::with_capacity_and_hasher(capacity, Default::default()),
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

/// 4-byte packed edge metadata: `line: 24-bit | kind: 4-bit | conf: 2-bit | prov: 2-bit`.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Pod, Zeroable)]
pub struct PackedEdgeMeta(u32);

impl PackedEdgeMeta {
    const LINE_MASK: u32 = 0x00FF_FFFF;
    const KIND_MASK: u32 = 0x0F;
    const KIND_SHIFT: u32 = 24;
    const CONF_MASK: u32 = 0x03;
    const CONF_SHIFT: u32 = 28;
    const PROV_MASK: u32 = 0x03;
    const PROV_SHIFT: u32 = 30;

    /// Packs `line` (clamped to 24 bits), `RelationshipKind` (4 bits), and `Confidence` (2 bits),
    /// defaulting `EdgeProvenance` (2 bits) to [`EdgeProvenance::Syntax`].
    #[inline]
    pub const fn new(line: u32, kind: RelationshipKind, confidence: Confidence) -> Self {
        Self::new_with_provenance(line, kind, confidence, EdgeProvenance::Syntax)
    }

    /// Packs `line` (clamped to 24 bits), `RelationshipKind` (4 bits), `Confidence` (2 bits),
    /// and `EdgeProvenance` (2 bits) into 4 bytes.
    #[inline]
    pub const fn new_with_provenance(
        line: u32,
        kind: RelationshipKind,
        confidence: Confidence,
        provenance: EdgeProvenance,
    ) -> Self {
        let line_bits = if line > Self::LINE_MASK {
            Self::LINE_MASK
        } else {
            line
        };
        let kind_bits = ((kind as u8) as u32) & Self::KIND_MASK;
        let conf_bits = match confidence {
            Confidence::Confirmed => 0u32,
            Confidence::Inferred => 1u32,
            Confidence::Unresolved => 2u32,
        };
        let prov_bits = ((provenance as u8) as u32) & Self::PROV_MASK;
        Self(
            line_bits
                | (kind_bits << Self::KIND_SHIFT)
                | (conf_bits << Self::CONF_SHIFT)
                | (prov_bits << Self::PROV_SHIFT),
        )
    }

    /// Extracts the 24-bit source line number.
    #[inline]
    pub const fn line(self) -> u32 {
        self.0 & Self::LINE_MASK
    }

    /// Extracts the `RelationshipKind`.
    #[inline]
    pub const fn kind(self) -> RelationshipKind {
        match (self.0 >> Self::KIND_SHIFT) & Self::KIND_MASK {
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
            10 => RelationshipKind::ReadsEnv,
            11 => RelationshipKind::DeclaresEnv,
            12 => RelationshipKind::ExposesPort,
            13 => RelationshipKind::SqlTouches,
            14 => RelationshipKind::GeneratedFrom,
            15 => RelationshipKind::SchemaTouches,
            _ => RelationshipKind::DependsOn,
        }
    }

    /// Extracts the `Confidence` tier.
    #[inline]
    pub const fn confidence(self) -> Confidence {
        match (self.0 >> Self::CONF_SHIFT) & Self::CONF_MASK {
            0 => Confidence::Confirmed,
            1 => Confidence::Inferred,
            _ => Confidence::Unresolved,
        }
    }

    /// Extracts the `EdgeProvenance` source.
    #[inline]
    pub const fn provenance(self) -> EdgeProvenance {
        match (self.0 >> Self::PROV_SHIFT) & Self::PROV_MASK {
            0 => EdgeProvenance::Syntax,
            1 => EdgeProvenance::Compiler,
            2 => EdgeProvenance::RuntimeObserved,
            _ => EdgeProvenance::Syntax,
        }
    }

    /// Returns the raw `u32` representation.
    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Reconstructs `PackedEdgeMeta` from a raw `u32` value.
    #[inline]
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

const LINE_FIELD: u32 = PackedEdgeMeta::LINE_MASK;
const KIND_FIELD: u32 = PackedEdgeMeta::KIND_MASK << PackedEdgeMeta::KIND_SHIFT;
const CONF_FIELD: u32 = PackedEdgeMeta::CONF_MASK << PackedEdgeMeta::CONF_SHIFT;
const PROV_FIELD: u32 = PackedEdgeMeta::PROV_MASK << PackedEdgeMeta::PROV_SHIFT;

const _: () = assert!(std::mem::size_of::<PackedEdgeMeta>() == 4);
const _: () = assert!((LINE_FIELD & KIND_FIELD) == 0);
const _: () = assert!((LINE_FIELD & CONF_FIELD) == 0);
const _: () = assert!((LINE_FIELD & PROV_FIELD) == 0);
const _: () = assert!((KIND_FIELD & CONF_FIELD) == 0);
const _: () = assert!((KIND_FIELD & PROV_FIELD) == 0);
const _: () = assert!((CONF_FIELD & PROV_FIELD) == 0);
const _: () = assert!((LINE_FIELD | KIND_FIELD | CONF_FIELD | PROV_FIELD) == u32::MAX);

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
    #[serde(skip, default)]
    deleted_symbols: RoaringBitmap,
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
        let mut symbol_to_node = HashMap::with_capacity_and_hasher(n, Default::default());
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
            deleted_symbols: RoaringBitmap::new(),
            delta_out: HashMap::default(),
            delta_in: HashMap::default(),
        }
    }

    /// Marks `u` as a deleted-symbol tombstone in the delta overlay and clears its outgoing edges.
    pub fn mark_deleted(&mut self, u: NodeIdx) {
        self.deleted_symbols.insert(u);
        self.clear_outgoing(u);
    }

    /// Returns `true` if `u` has been tombstoned as deleted in the delta overlay.
    #[inline]
    pub fn is_deleted(&self, u: NodeIdx) -> bool {
        self.deleted_symbols.contains(u)
    }

    /// Returns the `RoaringBitmap` of deleted-symbol tombstones.
    #[inline]
    pub fn deleted_symbols(&self) -> &RoaringBitmap {
        &self.deleted_symbols
    }

    /// Returns active `(src_node, deleted_dst_node, meta)` edges whose target is tombstoned,
    /// allowing `verify_diff` to surface broken callers without panicking on missing metadata.
    pub fn dangling_callers(&self) -> Vec<(NodeIdx, NodeIdx, PackedEdgeMeta)> {
        let mut broken = Vec::new();
        for dst in self.deleted_symbols.iter() {
            self.for_each_incoming(dst, |src, meta| {
                if !self.is_deleted(src) {
                    broken.push((src, dst, meta));
                }
            });
        }
        broken
    }

    /// Returns raw immutable base CSR slices for zero-copy slab serialization.
    #[allow(clippy::type_complexity)]
    pub fn raw_base_slices(
        &self,
    ) -> (
        &[SymbolId],
        &[u32],
        &[NodeIdx],
        &[PackedEdgeMeta],
        &[u32],
        &[NodeIdx],
        &[PackedEdgeMeta],
    ) {
        (
            &self.node_to_symbol,
            &self.out_offsets,
            &self.out_targets,
            &self.out_meta,
            &self.in_offsets,
            &self.in_sources,
            &self.in_meta,
        )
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

    /// Depth-bounded forward BFS using a reusable `TraversalScratch` (zero per-query allocations).
    pub fn bfs_forward_with_scratch(
        &self,
        start: NodeIdx,
        max_depth: usize,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.bfs_with_scratch_impl(start, max_depth, false, scratch)
    }

    /// Depth-bounded reverse BFS (impact/caller analysis) using a reusable `TraversalScratch`.
    pub fn bfs_reverse_with_scratch(
        &self,
        start: NodeIdx,
        max_depth: usize,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.bfs_with_scratch_impl(start, max_depth, true, scratch)
    }

    fn bfs_with_scratch_impl(
        &self,
        start: NodeIdx,
        max_depth: usize,
        reverse: bool,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        let n = self.node_to_symbol.len();
        if max_depth == 0 || (start as usize) >= n {
            return Vec::new();
        }
        let gen = scratch.begin(n);
        scratch.visited_gen[start as usize] = gen;
        scratch.queue.push_back((start, 0usize));

        let mut results = Vec::new();
        while let Some((curr, depth)) = scratch.queue.pop_front() {
            if depth >= max_depth {
                continue;
            }
            if reverse {
                self.for_each_incoming(curr, |nbr, meta| {
                    if let Some(slot) = scratch.visited_gen.get_mut(nbr as usize) {
                        if *slot != gen {
                            *slot = gen;
                            results.push((nbr, depth + 1, meta));
                            scratch.queue.push_back((nbr, depth + 1));
                        }
                    }
                });
            } else {
                self.for_each_outgoing(curr, |nbr, meta| {
                    if let Some(slot) = scratch.visited_gen.get_mut(nbr as usize) {
                        if *slot != gen {
                            *slot = gen;
                            results.push((nbr, depth + 1, meta));
                            scratch.queue.push_back((nbr, depth + 1));
                        }
                    }
                });
            }
        }
        results
    }

    /// Depth-bounded forward DFS using a reusable `TraversalScratch` (zero per-query visited allocation).
    pub fn dfs_forward_with_scratch(
        &self,
        start: NodeIdx,
        max_depth: usize,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.dfs_with_scratch_impl(start, max_depth, false, scratch)
    }

    /// Depth-bounded reverse DFS (impact/caller analysis) using a reusable `TraversalScratch`.
    pub fn dfs_reverse_with_scratch(
        &self,
        start: NodeIdx,
        max_depth: usize,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        self.dfs_with_scratch_impl(start, max_depth, true, scratch)
    }

    fn dfs_with_scratch_impl(
        &self,
        start: NodeIdx,
        max_depth: usize,
        reverse: bool,
        scratch: &mut TraversalScratch,
    ) -> Vec<(NodeIdx, usize, PackedEdgeMeta)> {
        let n = self.node_to_symbol.len();
        if max_depth == 0 || (start as usize) >= n {
            return Vec::new();
        }
        let gen = scratch.begin(n);
        scratch.visited_gen[start as usize] = gen;
        scratch.dfs_stack.push((start, 0usize));

        let mut results = Vec::new();
        while let Some((curr, depth)) = scratch.dfs_stack.pop() {
            if depth >= max_depth {
                continue;
            }
            if reverse {
                self.for_each_incoming(curr, |nbr, meta| {
                    if let Some(slot) = scratch.visited_gen.get_mut(nbr as usize) {
                        if *slot != gen {
                            *slot = gen;
                            results.push((nbr, depth + 1, meta));
                            scratch.dfs_stack.push((nbr, depth + 1));
                        }
                    }
                });
            } else {
                self.for_each_outgoing(curr, |nbr, meta| {
                    if let Some(slot) = scratch.visited_gen.get_mut(nbr as usize) {
                        if *slot != gen {
                            *slot = gen;
                            results.push((nbr, depth + 1, meta));
                            scratch.dfs_stack.push((nbr, depth + 1));
                        }
                    }
                });
            }
        }
        results
    }

    /// Exports the immutable base POD arrays (`node_to_symbol`, `out_offsets`, `out_targets`,
    /// `out_meta`, `in_offsets`, `in_sources`, `in_meta`) into a 16-byte aligned little-endian
    /// flat byte slab suitable for zero-copy mmap snapshots.
    pub fn export_pod_slab(&self) -> AlignedPodSlab {
        let n = self.base_node_count as usize;
        let e = self.out_targets.len();

        let n2s_bytes = n * 8;
        let out_off_bytes = (n + 1) * 4;
        let out_tgt_bytes = e * 4;
        let out_meta_bytes = e * 4;
        let in_off_bytes = (n + 1) * 4;
        let in_src_bytes = e * 4;
        let in_meta_bytes = e * 4;

        let total_len = POD_SLAB_HEADER_SIZE
            + align_up_16(n2s_bytes)
            + align_up_16(out_off_bytes)
            + align_up_16(out_tgt_bytes)
            + align_up_16(out_meta_bytes)
            + align_up_16(in_off_bytes)
            + align_up_16(in_src_bytes)
            + align_up_16(in_meta_bytes);

        let mut raw = vec![0u8; total_len + 15];
        let offset = raw.as_ptr().align_offset(16);
        let buf = &mut raw[offset..offset + total_len];

        // 32-byte header
        buf[0..8].copy_from_slice(&POD_SLAB_MAGIC);
        buf[8..12].copy_from_slice(&POD_SLAB_VERSION.to_le_bytes());
        buf[12..16].copy_from_slice(&0u32.to_le_bytes());
        buf[16..20].copy_from_slice(&self.base_node_count.to_le_bytes());
        buf[20..24].copy_from_slice(&(e as u32).to_le_bytes());
        buf[24..32].copy_from_slice(&0u64.to_le_bytes());

        let mut cursor = POD_SLAB_HEADER_SIZE;

        // 1. node_to_symbol
        for (i, sym) in self.node_to_symbol[..n].iter().enumerate() {
            let pos = cursor + i * 8;
            buf[pos..pos + 8].copy_from_slice(&sym.as_u64().to_le_bytes());
        }
        cursor += align_up_16(n2s_bytes);

        // 2. out_offsets
        cursor = write_u32_slice_le(buf, cursor, &self.out_offsets[..n + 1]);
        // 3. out_targets
        cursor = write_u32_slice_le(buf, cursor, &self.out_targets[..e]);
        // 4. out_meta
        cursor = write_packed_meta_slice_le(buf, cursor, &self.out_meta[..e]);
        // 5. in_offsets
        cursor = write_u32_slice_le(buf, cursor, &self.in_offsets[..n + 1]);
        // 6. in_sources
        cursor = write_u32_slice_le(buf, cursor, &self.in_sources[..e]);
        // 7. in_meta
        let _ = write_packed_meta_slice_le(buf, cursor, &self.in_meta[..e]);

        AlignedPodSlab {
            raw,
            offset,
            len: total_len,
        }
    }

    /// Reconstructs and validates a `SoaCsrGraph` snapshot from a 16-byte aligned little-endian
    /// flat byte slab produced by [`SoaCsrGraph::export_pod_slab`].
    pub fn from_pod_slab(bytes: &[u8]) -> GraphResult<Self> {
        if !(bytes.as_ptr() as usize).is_multiple_of(16) {
            return Err(GraphError::InvalidOperation(
                "POD slab slice must be 16-byte aligned".to_string(),
            ));
        }
        if bytes.len() < POD_SLAB_HEADER_SIZE || !bytes.len().is_multiple_of(16) {
            return Err(GraphError::InvalidOperation(
                "POD slab length is invalid or not 16-byte aligned".to_string(),
            ));
        }
        if bytes[0..8] != POD_SLAB_MAGIC {
            return Err(GraphError::InvalidOperation(
                "Invalid POD slab magic header".to_string(),
            ));
        }
        let version = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        if version != POD_SLAB_VERSION {
            return Err(GraphError::InvalidOperation(format!(
                "Unsupported POD slab version: {version}"
            )));
        }
        let flags = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        if flags != 0 {
            return Err(GraphError::InvalidOperation(format!(
                "Unsupported POD slab flags: {flags}"
            )));
        }

        let base_node_count = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let edge_count = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        let n = base_node_count as usize;
        let e = edge_count as usize;

        let n2s_bytes = n.checked_mul(8).ok_or_else(|| {
            GraphError::InvalidOperation("POD slab node_count overflow".to_string())
        })?;
        let off_count = n.checked_add(1).ok_or_else(|| {
            GraphError::InvalidOperation("POD slab offsets count overflow".to_string())
        })?;
        let off_bytes = off_count.checked_mul(4).ok_or_else(|| {
            GraphError::InvalidOperation("POD slab offsets byte size overflow".to_string())
        })?;
        let edge_bytes = e.checked_mul(4).ok_or_else(|| {
            GraphError::InvalidOperation("POD slab edge byte size overflow".to_string())
        })?;

        let n2s_aligned = align_up_16_checked(n2s_bytes)?;
        let off_aligned = align_up_16_checked(off_bytes)?;
        let edge_aligned = align_up_16_checked(edge_bytes)?;

        let expected_len = POD_SLAB_HEADER_SIZE
            .checked_add(n2s_aligned)
            .and_then(|v| v.checked_add(off_aligned))
            .and_then(|v| v.checked_add(edge_aligned))
            .and_then(|v| v.checked_add(edge_aligned))
            .and_then(|v| v.checked_add(off_aligned))
            .and_then(|v| v.checked_add(edge_aligned))
            .and_then(|v| v.checked_add(edge_aligned))
            .ok_or_else(|| {
                GraphError::InvalidOperation("POD slab total size overflow".to_string())
            })?;

        if bytes.len() < expected_len {
            return Err(GraphError::InvalidOperation(format!(
                "POD slab truncated: expected at least {expected_len} bytes, got {}",
                bytes.len()
            )));
        }

        let mut cursor = POD_SLAB_HEADER_SIZE;

        let mut node_to_symbol = Vec::with_capacity(n);
        let mut symbol_to_node = HashMap::with_capacity_and_hasher(n, Default::default());
        for (i, chunk) in bytes[cursor..cursor + n2s_bytes]
            .as_chunks::<8>()
            .0
            .iter()
            .enumerate()
        {
            let sym = SymbolId::new(u64::from_le_bytes(*chunk));
            node_to_symbol.push(sym);
            symbol_to_node.insert(sym, i as NodeIdx);
        }
        cursor += n2s_aligned;

        let out_offsets = read_u32_slice_le(&bytes[cursor..cursor + off_bytes], off_count);
        cursor += off_aligned;
        let out_targets = read_u32_slice_le(&bytes[cursor..cursor + edge_bytes], e);
        cursor += edge_aligned;
        let out_meta = read_packed_meta_slice_le(&bytes[cursor..cursor + edge_bytes], e);
        cursor += edge_aligned;
        let in_offsets = read_u32_slice_le(&bytes[cursor..cursor + off_bytes], off_count);
        cursor += off_aligned;
        let in_sources = read_u32_slice_le(&bytes[cursor..cursor + edge_bytes], e);
        cursor += edge_aligned;
        let in_meta = read_packed_meta_slice_le(&bytes[cursor..cursor + edge_bytes], e);

        validate_csr_offsets(&out_offsets, edge_count, "out_offsets")?;
        validate_csr_offsets(&in_offsets, edge_count, "in_offsets")?;
        if out_targets.iter().any(|&t| t >= base_node_count) {
            return Err(GraphError::InvalidOperation(
                "POD slab out_targets contains out-of-bounds NodeIdx".to_string(),
            ));
        }
        if in_sources.iter().any(|&s| s >= base_node_count) {
            return Err(GraphError::InvalidOperation(
                "POD slab in_sources contains out-of-bounds NodeIdx".to_string(),
            ));
        }

        Ok(Self {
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
            deleted_symbols: RoaringBitmap::new(),
            delta_out: HashMap::default(),
            delta_in: HashMap::default(),
        })
    }

    /// Constructs a `SoaCsrGraph` from validated zero-copy CSR slices (e.g. from `graph.<rev>.slab`).
    pub fn from_base_slices(
        node_to_symbol: &[SymbolId],
        out_offsets: &[u32],
        out_targets: &[NodeIdx],
        out_meta: &[PackedEdgeMeta],
        in_offsets: &[u32],
        in_sources: &[NodeIdx],
        in_meta: &[PackedEdgeMeta],
    ) -> Self {
        let n = node_to_symbol.len();
        let mut symbol_to_node = HashMap::with_capacity_and_hasher(n, Default::default());
        for (i, &sym) in node_to_symbol.iter().enumerate() {
            symbol_to_node.insert(sym, i as NodeIdx);
        }
        Self {
            base_node_count: n as u32,
            node_to_symbol: node_to_symbol.to_vec(),
            symbol_to_node,
            out_offsets: out_offsets.to_vec(),
            out_targets: out_targets.to_vec(),
            out_meta: out_meta.to_vec(),
            in_offsets: in_offsets.to_vec(),
            in_sources: in_sources.to_vec(),
            in_meta: in_meta.to_vec(),
            stale_sources: CompactBitset::with_capacity_bits(n),
            deleted_symbols: RoaringBitmap::new(),
            delta_out: HashMap::default(),
            delta_in: HashMap::default(),
        }
    }
}

const POD_SLAB_MAGIC: [u8; 8] = *b"TKCSR001";
const POD_SLAB_VERSION: u32 = 1;
const POD_SLAB_HEADER_SIZE: usize = 32;

#[inline]
const fn align_up_16(len: usize) -> usize {
    (len + 15) & !15
}

#[inline]
fn align_up_16_checked(len: usize) -> GraphResult<usize> {
    len.checked_add(15)
        .map(|v| v & !15)
        .ok_or_else(|| GraphError::InvalidOperation("POD slab alignment overflow".to_string()))
}

fn write_u32_slice_le(buf: &mut [u8], cursor: usize, values: &[u32]) -> usize {
    for (i, &v) in values.iter().enumerate() {
        let pos = cursor + i * 4;
        buf[pos..pos + 4].copy_from_slice(&v.to_le_bytes());
    }
    cursor + align_up_16(values.len() * 4)
}

fn write_packed_meta_slice_le(buf: &mut [u8], cursor: usize, values: &[PackedEdgeMeta]) -> usize {
    for (i, &v) in values.iter().enumerate() {
        let pos = cursor + i * 4;
        buf[pos..pos + 4].copy_from_slice(&v.raw().to_le_bytes());
    }
    cursor + align_up_16(values.len() * 4)
}

fn read_u32_slice_le(bytes: &[u8], count: usize) -> Vec<u32> {
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(u32::from_le_bytes(*chunk));
    }
    out
}

fn read_packed_meta_slice_le(bytes: &[u8], count: usize) -> Vec<PackedEdgeMeta> {
    let mut out = Vec::with_capacity(count);
    for chunk in bytes.as_chunks::<4>().0 {
        out.push(PackedEdgeMeta::from_raw(u32::from_le_bytes(*chunk)));
    }
    out
}

fn validate_csr_offsets(offsets: &[u32], edge_count: u32, label: &str) -> GraphResult<()> {
    if offsets.first() != Some(&0) || offsets.last() != Some(&edge_count) {
        return Err(GraphError::InvalidOperation(format!(
            "POD slab {label} boundary mismatch"
        )));
    }
    if !offsets.windows(2).all(|w| w[0] <= w[1]) {
        return Err(GraphError::InvalidOperation(format!(
            "POD slab {label} is not monotonically non-decreasing"
        )));
    }
    Ok(())
}

/// 16-byte aligned flat byte buffer holding serialized `SoaCsrGraph` base POD arrays.
#[derive(Debug, Clone)]
pub struct AlignedPodSlab {
    raw: Vec<u8>,
    offset: usize,
    len: usize,
}

impl AlignedPodSlab {
    /// Returns the 16-byte aligned byte slice of the POD slab.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.raw[self.offset..self.offset + self.len]
    }

    /// Length of the serialized slab in bytes (always a multiple of 16).
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if the slab is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl AsRef<[u8]> for AlignedPodSlab {
    #[inline]
    fn as_ref(&self) -> &[u8] {
        self.as_bytes()
    }
}

impl std::ops::Deref for AlignedPodSlab {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &Self::Target {
        self.as_bytes()
    }
}

/// Reusable generation-stamped traversal scratch buffer for zero-allocation
/// BFS/DFS/impact queries on `SoaCsrGraph`.
#[derive(Debug, Clone, Default)]
pub struct TraversalScratch {
    visited_gen: Vec<u32>,
    generation: u32,
    queue: std::collections::VecDeque<(NodeIdx, usize)>,
    dfs_stack: Vec<(NodeIdx, usize)>,
}

impl TraversalScratch {
    /// Creates an empty `TraversalScratch`.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pre-allocates visited generation slots for `node_count` nodes.
    pub fn with_capacity(node_count: usize) -> Self {
        Self {
            visited_gen: vec![0; node_count],
            generation: 0,
            queue: std::collections::VecDeque::new(),
            dfs_stack: Vec::new(),
        }
    }

    #[inline]
    fn begin(&mut self, node_count: usize) -> u32 {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.visited_gen.fill(0);
            self.generation = 1;
        }
        if self.visited_gen.len() < node_count {
            self.visited_gen.resize(node_count, 0);
        }
        self.queue.clear();
        self.dfs_stack.clear();
        self.generation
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
        let provs = [
            EdgeProvenance::Syntax,
            EdgeProvenance::Compiler,
            EdgeProvenance::RuntimeObserved,
        ];
        for (ki, &kind) in kinds.iter().enumerate() {
            for &conf in &confs {
                let line = (ki as u32) * 1000 + 42;
                let default_meta = PackedEdgeMeta::new(line, kind, conf);
                assert_eq!(default_meta.line(), line);
                assert_eq!(default_meta.kind(), kind);
                assert_eq!(default_meta.confidence(), conf);
                assert_eq!(default_meta.provenance(), EdgeProvenance::Syntax);

                for &prov in &provs {
                    let meta = PackedEdgeMeta::new_with_provenance(line, kind, conf, prov);
                    assert_eq!(meta.line(), line);
                    assert_eq!(meta.kind(), kind);
                    assert_eq!(meta.confidence(), conf);
                    assert_eq!(meta.provenance(), prov);
                    assert_eq!(PackedEdgeMeta::from_raw(meta.raw()), meta);
                }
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
        let mut ref_out: HashMap<NodeIdx, Vec<(NodeIdx, PackedEdgeMeta)>> = HashMap::default();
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

    #[test]
    fn test_soa_csr_pod_slab_roundtrip_and_validation() {
        let syms = vec![
            SymbolId::new(100),
            SymbolId::new(200),
            SymbolId::new(300),
            SymbolId::new(400),
        ];
        let m1 = PackedEdgeMeta::new(12, RelationshipKind::Calls, Confidence::Confirmed);
        let m2 = PackedEdgeMeta::new(45, RelationshipKind::Imports, Confidence::Inferred);
        let m3 = PackedEdgeMeta::new(99, RelationshipKind::Inherits, Confidence::Unresolved);
        let g = SoaCsrGraph::from_base(&syms, &[(0, 1, m1), (0, 2, m2), (2, 3, m3)]);

        let slab = g.export_pod_slab();
        assert_eq!((slab.as_bytes().as_ptr() as usize) % 16, 0);
        assert_eq!(slab.len() % 16, 0);

        let restored = SoaCsrGraph::from_pod_slab(slab.as_bytes()).expect("valid slab");
        assert_eq!(restored.base_node_count(), g.base_node_count());
        assert_eq!(restored.total_node_count(), g.total_node_count());
        for (i, &sym) in syms.iter().enumerate() {
            assert_eq!(restored.node_idx(sym), Some(i as NodeIdx));
            assert_eq!(restored.symbol_id(i as NodeIdx), Some(sym));
            assert_eq!(
                restored.outgoing(i as NodeIdx).as_slice(),
                g.outgoing(i as NodeIdx).as_slice()
            );
            assert_eq!(
                restored.incoming(i as NodeIdx).as_slice(),
                g.incoming(i as NodeIdx).as_slice()
            );
        }

        // Empty graph roundtrip
        let empty = SoaCsrGraph::from_base(&[], &[]);
        let empty_slab = empty.export_pod_slab();
        assert_eq!((empty_slab.as_bytes().as_ptr() as usize) % 16, 0);
        let empty_restored = SoaCsrGraph::from_pod_slab(empty_slab.as_bytes()).unwrap();
        assert_eq!(empty_restored.base_node_count(), 0);
        assert_eq!(empty_restored.total_node_count(), 0);

        // Unaligned slice rejection
        let mut unaligned = vec![0u8; slab.len() + 16];
        let align_off = unaligned.as_ptr().align_offset(16);
        let bad_start = align_off + 1;
        unaligned[bad_start..bad_start + slab.len()].copy_from_slice(slab.as_bytes());
        assert!(SoaCsrGraph::from_pod_slab(&unaligned[bad_start..bad_start + slab.len()]).is_err());

        // Corrupt magic rejection
        let mut corrupt = vec![0u8; slab.len() + 15];
        let c_off = corrupt.as_ptr().align_offset(16);
        corrupt[c_off..c_off + slab.len()].copy_from_slice(slab.as_bytes());
        corrupt[c_off] = b'X';
        assert!(SoaCsrGraph::from_pod_slab(&corrupt[c_off..c_off + slab.len()]).is_err());

        // Truncated slice rejection
        assert!(SoaCsrGraph::from_pod_slab(&slab.as_bytes()[..16]).is_err());
    }

    #[test]
    fn test_soa_csr_traversal_scratch_bfs_and_dfs() {
        let syms = vec![
            SymbolId::new(1),
            SymbolId::new(2),
            SymbolId::new(3),
            SymbolId::new(4),
        ];
        let m = PackedEdgeMeta::new(10, RelationshipKind::Calls, Confidence::Confirmed);
        let g = SoaCsrGraph::from_base(&syms, &[(0, 1, m), (1, 2, m), (2, 3, m), (3, 0, m)]);

        let mut scratch = TraversalScratch::with_capacity(4);
        let fwd_bfs = g.bfs_forward_with_scratch(0, 3, &mut scratch);
        assert_eq!(fwd_bfs.len(), 3);
        assert_eq!(fwd_bfs[0].0, 1);
        assert_eq!(fwd_bfs[1].0, 2);
        assert_eq!(fwd_bfs[2].0, 3);

        // Reuse scratch for reverse BFS
        let rev_bfs = g.bfs_reverse_with_scratch(0, 2, &mut scratch);
        assert_eq!(rev_bfs.len(), 2);
        assert_eq!(rev_bfs[0].0, 3);
        assert_eq!(rev_bfs[1].0, 2);

        // Reuse scratch for DFS
        let fwd_dfs = g.dfs_forward_with_scratch(0, 2, &mut scratch);
        assert_eq!(fwd_dfs.len(), 2);
        let rev_dfs = g.dfs_reverse_with_scratch(0, 2, &mut scratch);
        assert_eq!(rev_dfs.len(), 2);
    }

    #[test]
    fn test_packed_edge_meta_all_16_relationship_kinds_roundtrip() {
        let all = [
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
            RelationshipKind::ReadsEnv,
            RelationshipKind::DeclaresEnv,
            RelationshipKind::ExposesPort,
            RelationshipKind::SqlTouches,
            RelationshipKind::GeneratedFrom,
            RelationshipKind::SchemaTouches,
        ];
        assert_eq!(all.len(), 16, "all 4-bit slots 0..=15 must be covered");
        for (slot, kind) in all.into_iter().enumerate() {
            assert_eq!(kind as usize, slot);
            let meta = PackedEdgeMeta::new(42, kind, Confidence::Confirmed);
            assert_eq!(meta.kind(), kind);
            assert_eq!(meta.line(), 42);
            assert_eq!(meta.confidence(), Confidence::Confirmed);
        }
    }
}
