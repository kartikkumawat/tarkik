//! Error types and result definitions for TarkikGraph storage and history engine.

use thiserror::Error;

/// Storage and persistence error domain.
#[derive(Debug, Error)]
pub enum StorageError {
    /// SQLite database engine failure.
    #[error("Database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Filesystem I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// JSON serialization or deserialization failure.
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// TOML deserialization failure.
    #[error("TOML parse error: {0}")]
    Toml(#[from] toml::de::Error),

    /// Zstandard compression or decompression failure.
    #[error("Compression error: {0}")]
    Compression(String),

    /// Project storage quota exceeded.
    #[error("Storage quota exceeded: current {current_bytes} bytes, limit {limit_bytes} bytes")]
    QuotaExceeded {
        /// Current volume of used disk storage in bytes.
        current_bytes: u64,
        /// Maximum allowed quota boundary in bytes.
        limit_bytes: u64,
    },

    /// Requested graph revision was not found in storage.
    #[error("Revision not found: {0}")]
    RevisionNotFound(String),

    /// Requested snapshot was not found.
    #[error("Snapshot not found for revision: {0}")]
    SnapshotNotFound(String),

    /// Corrupted payload or hash mismatch encountered.
    #[error("Corrupted storage data: {0}")]
    CorruptedData(String),

    /// Invalid storage operation state transition.
    #[error("Invalid state: {0}")]
    InvalidState(String),
}

/// Convenience result alias for storage operations.
pub type StorageResult<T> = Result<T, StorageError>;
