//! Domain error types for the Tarkik Workflow Explorer engine and server.

use thiserror::Error;

/// Errors raised during repository workflow indexing, querying, or HTTP serving.
#[derive(Debug, Error)]
pub enum ExplorerError {
    /// Target repository path is missing or invalid.
    #[error("Invalid repository path: {0}")]
    InvalidRepository(String),

    /// Requested root file escapes repository boundaries or does not exist.
    #[error("Invalid root file '{0}': {1}")]
    InvalidRootFile(String, String),

    /// Requested symbol could not be found in the current revision.
    #[error("Symbol {0} not found")]
    SymbolNotFound(u64),

    /// Internal parsing or semantic indexing failure.
    #[error("Analysis error: {0}")]
    Analysis(String),

    /// Filesystem or network I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result alias for `tarkik-explorer`.
pub type ExplorerResult<T> = Result<T, ExplorerError>;

