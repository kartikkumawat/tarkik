//! Error types for the Change Impact Analysis and Test Linkage engine.

use thiserror::Error;

/// Result type alias for impact analysis operations.
pub type ImpactResult<T> = Result<T, ImpactError>;

/// Errors that can occur during change impact analysis and test linkage.
#[derive(Debug, Error)]
pub enum ImpactError {
    /// Target symbol was not found in the symbol table.
    #[error("Target symbol not found: {0}")]
    SymbolNotFound(String),

    /// Target file was not found in the repository analysis summary.
    #[error("Target file not found: {0}")]
    FileNotFound(String),

    /// Invalid traversal depth specified.
    #[error("Invalid traversal depth: {0} (must be between 1 and 100)")]
    InvalidDepth(usize),

    /// Error originating from the directed graph engine.
    #[error("Graph error: {0}")]
    GraphError(#[from] tarkik_graph::GraphError),

    /// Error originating from semantic analysis.
    #[error("Semantic error: {0}")]
    SemanticError(#[from] tarkik_semantic::SemanticError),

    /// Generic internal impact analysis failure.
    #[error("Impact analysis internal error: {0}")]
    Internal(String),

    /// Invalid input or trace data rejected by impact/trace parser.
    #[error("Invalid input: {0}")]
    InvalidInput(String),
}
