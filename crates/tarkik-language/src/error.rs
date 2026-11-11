//! Error types for language grammars and detection.

use thiserror::Error;

/// Result alias for language operations.
pub type LanguageResult<T> = Result<T, LanguageError>;

/// Errors that can occur during language identification or grammar loading.
#[derive(Debug, Error)]
pub enum LanguageError {
    /// The specified file extension or language name is unsupported.
    #[error("Unsupported language or extension: {0}")]
    UnsupportedLanguage(String),

    /// Tree-sitter grammar failed to load or configure.
    #[error("Tree-sitter grammar error: {0}")]
    GrammarInitError(String),

    /// Failed to query syntax tree with Tree-sitter language query.
    #[error("Language query error: {0}")]
    QueryError(String),
}

