//! Error types for the context assembly and search index engine.

use thiserror::Error;

/// Result alias for context engine operations.
pub type ContextResult<T> = Result<T, ContextError>;

/// Represents errors during search indexing, ranking, and context assembly.
#[derive(Debug, Error)]
pub enum ContextError {
    /// Tantivy search engine error.
    #[error("Tantivy error: {0}")]
    Tantivy(#[from] tantivy::TantivyError),

    /// Query parser syntax or schema error.
    #[error("Query parser error: {0}")]
    QueryParser(#[from] tantivy::query::QueryParserError),

    /// Token budget exceeded.
    #[error("Token budget exceeded: {0}")]
    BudgetExceeded(String),

    /// Symbol not found in index or graph.
    #[error("Symbol ID {0} not found")]
    SymbolNotFound(u64),

    /// File not found in index or filesystem.
    #[error("File ID {0} not found")]
    FileNotFound(u32),

    /// Invalid configuration or input parameters.
    #[error("Invalid parameter: {0}")]
    InvalidParameter(String),

    /// Internal error or IO failure.
    #[error("Internal context error: {0}")]
    Internal(String),

    /// Standard filesystem I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
