use thiserror::Error;

/// Core domain errors produced across CodeGraph subsystems.
#[derive(Debug, Error)]
pub enum CoreError {
    /// Referenced symbol identifier was not found in the symbol table.
    #[error("symbol with id {0} not found")]
    SymbolNotFound(crate::id::SymbolId),

    /// Referenced file identifier was not found in the file registry.
    #[error("file with id {0} not found")]
    FileNotFound(crate::id::FileId),

    /// Invalid byte or line span within source file.
    #[error("invalid span [{start} - {end}] for source length {len}")]
    InvalidSpan {
        /// Starting byte offset.
        start: usize,
        /// Ending byte offset.
        end: usize,
        /// Total source file byte length.
        len: usize,
    },

    /// Serialization or deserialization failure.
    #[error("serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// General I/O or repository boundary error.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}

