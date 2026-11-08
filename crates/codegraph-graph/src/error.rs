//! Error types for graph modeling, traversals, and algorithms.

use codegraph_core::SymbolId;
use thiserror::Error;

/// Specialized result type for graph operations.
pub type GraphResult<T> = Result<T, GraphError>;

/// Errors encountered during graph construction, query, or algorithm execution.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum GraphError {
    /// A requested symbol was not found in the graph node index.
    #[error("Symbol {0} not found in the graph")]
    NodeNotFound(SymbolId),

    /// A requested directed edge between source and target was not found.
    #[error("Edge between source {0} and target {1} not found")]
    EdgeNotFound(SymbolId, SymbolId),

    /// Attempted to insert a symbol that already exists in the graph.
    #[error("Symbol {0} already exists in the graph")]
    DuplicateNode(SymbolId),

    /// A cycle was detected in a graph structure where an acyclic invariant was expected.
    #[error("Cycle detected in graph: {0}")]
    CycleDetected(String),

    /// Traversal recursion exceeded the safety threshold to prevent stack overflow.
    #[error("Graph traversal exceeded maximum depth limit of {0}")]
    MaxDepthExceeded(usize),

    /// Operation requires a non-empty graph.
    #[error("Operation cannot be performed on an empty graph")]
    EmptyGraph,

    /// General invalid graph operation error.
    #[error("Invalid graph operation: {0}")]
    InvalidOperation(String),
}

