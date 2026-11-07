use std::path::PathBuf;
use thiserror::Error;

/// Domain errors produced during filesystem scanning, path sanitization, and hashing.
#[derive(Debug, Error)]
pub enum FilesystemError {
    /// File size exceeds the maximum ingestion threshold (DoS defense).
    #[error("file '{path}' size ({size} bytes) exceeds maximum limit of {limit} bytes")]
    FileTooLarge {
        /// Target file path.
        path: PathBuf,
        /// Detected size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        limit: u64,
    },

    /// Path traversal detected attempting to escape the repository root.
    #[error("path traversal detected: '{path}' escapes repository root '{root}'")]
    PathTraversal {
        /// Attempted path.
        path: PathBuf,
        /// Root boundary.
        root: PathBuf,
    },

    /// Specified repository root path does not exist or is not a directory.
    #[error("repository root '{0}' is not a valid directory")]
    InvalidRepositoryRoot(PathBuf),

    /// Standard I/O error occurred during file operations.
    #[error("i/o error for '{path}': {source}")]
    Io {
        /// Associated file path.
        path: PathBuf,
        /// Underlying standard I/O error.
        #[source]
        source: std::io::Error,
    },

    /// Error during directory traversal via the ignore crate.
    #[error("directory traversal error: {0}")]
    Traversal(String),
}

