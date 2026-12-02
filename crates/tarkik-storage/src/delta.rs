//! Compact revision deltas tracking incremental graph changes.

use serde::{Deserialize, Serialize};
use tarkik_core::{RelationshipKind, SymbolId};
use tarkik_graph::{GraphEdge, GraphNode, TarkikGraph};

use crate::compression::{compress, decompress, DEFAULT_COMPRESSION_LEVEL};
use crate::error::StorageResult;

/// Directed relationship delta connecting source to target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeltaEdge {
    /// Source symbol identifier.
    pub source: SymbolId,
    /// Target symbol identifier.
    pub target: SymbolId,
    /// Detailed edge payload.
    pub edge: GraphEdge,
}

/// Represents the minimal differential change set between two consecutive graph revisions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphDelta {
    /// Originating base revision identifier.
    pub from_revision: String,
    /// Target revision identifier produced after applying this delta.
    pub to_revision: String,
    /// New or updated symbol declaration nodes.
    pub added_nodes: Vec<GraphNode>,
    /// Removed symbol declaration nodes.
    pub removed_nodes: Vec<SymbolId>,
    /// Directed relationships created in this revision.
    pub added_edges: Vec<DeltaEdge>,
    /// Directed relationships deleted in this revision.
    pub removed_edges: Vec<(SymbolId, SymbolId, RelationshipKind)>,
    /// Timestamp of delta creation in seconds since epoch.
    pub timestamp: u64,
}

impl GraphDelta {
    /// Creates a new empty `GraphDelta` between two revisions.
    pub fn new(from_revision: impl Into<String>, to_revision: impl Into<String>) -> Self {
        Self {
            from_revision: from_revision.into(),
            to_revision: to_revision.into(),
            added_nodes: Vec::new(),
            removed_nodes: Vec::new(),
            added_edges: Vec::new(),
            removed_edges: Vec::new(),
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        }
    }

    /// Serializes and compresses this delta using Zstandard.
    pub fn to_compressed_bytes(&self) -> StorageResult<Vec<u8>> {
        let (compressed, _) = self.to_compressed_bytes_with_uncompressed_len()?;
        Ok(compressed)
    }

    /// Serializes and compresses this delta using Zstandard, returning `(compressed, uncompressed_len)`
    /// in a single serialization pass.
    pub fn to_compressed_bytes_with_uncompressed_len(&self) -> StorageResult<(Vec<u8>, usize)> {
        let json_bytes = serde_json::to_vec(self)?;
        let uncompressed_len = json_bytes.len();
        let compressed = compress(&json_bytes, DEFAULT_COMPRESSION_LEVEL)?;
        Ok((compressed, uncompressed_len))
    }

    /// Decompresses and deserializes a `GraphDelta` from Zstandard-compressed bytes.
    pub fn from_compressed_bytes(bytes: &[u8]) -> StorageResult<Self> {
        let decompressed = decompress(bytes)?;
        let delta: Self = serde_json::from_slice(&decompressed)?;
        Ok(delta)
    }

    /// Applies this delta forward to an active `TarkikGraph`.
    pub fn apply_to_graph(&self, graph: &mut TarkikGraph) {
        // 1. Remove deleted edges
        for (src, tgt, rel) in &self.removed_edges {
            graph.remove_edge(*src, *tgt, *rel);
        }

        // 2. Remove deleted nodes
        for sym_id in &self.removed_nodes {
            graph.remove_node(*sym_id);
        }

        // 3. Add new or updated nodes
        for node in &self.added_nodes {
            graph.add_node(node.clone());
        }

        // 4. Add new directed edges
        for edge_spec in &self.added_edges {
            let _ = graph.add_edge(edge_spec.source, edge_spec.target, edge_spec.edge.clone());
        }
    }
}
