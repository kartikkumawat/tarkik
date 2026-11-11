//! Durable graph checkpoint snapshots compressed with dense Zstandard encoding.

use tarkik_graph::TarkikGraph;
use serde::{Deserialize, Serialize};

use crate::compression::{compress, decompress, CHECKPOINT_COMPRESSION_LEVEL};
use crate::error::StorageResult;

/// Metadata describing a persisted graph checkpoint snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMetadata {
    /// Revision identifier associated with this checkpoint.
    pub revision_id: String,
    /// Uncompressed size of the serialized graph in bytes.
    pub uncompressed_size: usize,
    /// Compressed size stored on disk in bytes.
    pub compressed_size: usize,
    /// Number of nodes captured in the snapshot.
    pub node_count: usize,
    /// Number of directed edges captured in the snapshot.
    pub edge_count: usize,
    /// Creation timestamp in seconds since epoch.
    pub created_at: u64,
}

impl SnapshotMetadata {
    /// Computes the space savings ratio achieved by Zstandard compression.
    pub fn compression_ratio(&self) -> f64 {
        if self.uncompressed_size == 0 {
            1.0
        } else {
            self.compressed_size as f64 / self.uncompressed_size as f64
        }
    }
}

/// Helper for packing and unpacking full graph snapshots.
pub struct SnapshotEngine;

impl SnapshotEngine {
    /// Serializes and densely compresses a complete `TarkikGraph` into a snapshot payload.
    pub fn create_snapshot(
        revision_id: impl Into<String>,
        graph: &TarkikGraph,
    ) -> StorageResult<(Vec<u8>, SnapshotMetadata)> {
        let revision = revision_id.into();
        let uncompressed = serde_json::to_vec(graph)?;
        let uncompressed_size = uncompressed.len();

        let compressed = compress(&uncompressed, CHECKPOINT_COMPRESSION_LEVEL)?;
        let compressed_size = compressed.len();

        let metadata = SnapshotMetadata {
            revision_id: revision,
            uncompressed_size,
            compressed_size,
            node_count: graph.node_count(),
            edge_count: graph.edge_count(),
            created_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };

        Ok((compressed, metadata))
    }

    /// Decompresses and deserializes a `TarkikGraph` from a compressed snapshot payload.
    pub fn restore_snapshot(compressed: &[u8]) -> StorageResult<TarkikGraph> {
        let decompressed = decompress(compressed)?;
        let graph: TarkikGraph = serde_json::from_slice(&decompressed)?;
        Ok(graph)
    }
}

