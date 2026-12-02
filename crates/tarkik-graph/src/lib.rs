#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Graph Engine
//!
//! Directed call graph construction, compact adjacency indexing, reachability algorithms,
//! and cycle detection for the **Tarkik Engine**.
//!
//! ## Architectural Foundations
//! - **Petgraph StableGraph Backend:** Retains valid node and edge indices across deletions (`TASK-023`).
//! - **Compact Adjacency Representation:** Dual 12-byte `SmallVec<[CompactEdge; 8]>` buffers for $O(1)$ caller/callee lookups (`TASK-024`).
//! - **Progressive Traversal & Recursive Lookups:** Depth-bounded BFS with cycle prevention (`TASK-025`).
//! - **Graph Intelligence:** Sub-millisecond cycle detection, shortest paths, and topological sorting (`TASK-026`).
//! - **Principle 5 Compliance:** Unknown information stays unknown; unresolved references are never fabricated into false edges.

/// Bidirectional compact adjacency index for zero-allocation caller/callee storage.
pub mod adjacency;
/// Graph algorithms including reachability, shortest path, cycle detection, and topological sorting.
pub mod algorithms;
/// Builder bridging Phase 3 semantic analysis results to the Phase 4 `TarkikGraph`.
pub mod builder;
/// Detailed and compact edge representations.
pub mod edge;
/// Error definitions for graph operations.
pub mod error;
/// The central `TarkikGraph` engine.
pub mod graph;
/// Code entity nodes representing symbols, declarations, and modules.
pub mod node;

pub use adjacency::{
    AlignedPodSlab, CompactAdjacencyIndex, CompactBitset, NodeIdx, PackedEdgeMeta, SoaCsrGraph,
    TraversalScratch,
};
pub use algorithms::{
    detect_cycles, detect_recursion, extract_subgraph, is_reachable, shortest_path,
    topological_sort,
};
pub use builder::GraphBuilder;
pub use edge::{CompactEdge, GraphEdge, TraversalHop};
pub use error::{GraphError, GraphResult};
pub use graph::TarkikGraph;
pub use node::GraphNode;
