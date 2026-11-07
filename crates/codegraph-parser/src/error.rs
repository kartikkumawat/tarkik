//! Error definitions for Tree-sitter parsing operations.

use thiserror::Error;

/// Result alias for parser operations.
pub type ParserResult<T> = Result<T, ParserError>;

/// Errors that can occur during syntax parsing, AST traversal, or declaration extraction.
#[derive(Debug, Error)]
pub enum ParserError {
    /// Failure during grammar configuration on the Tree-sitter parser.
    #[error("Failed to initialize Tree-sitter grammar: {0}")]
    GrammarInitError(String),

    /// Parser failed to produce a valid syntax tree.
    #[error("Failed to parse source: {0}")]
    ParseFailed(String),

    /// Tree traversal exceeded the configured maximum depth limit.
    #[error("AST recursion depth limit exceeded: depth {depth} > limit {limit}")]
    MaxDepthExceeded {
        /// The depth reached by traversal.
        depth: usize,
        /// The maximum allowed depth.
        limit: usize,
    },

    /// The source buffer contains invalid UTF-8 bytes.
    #[error("Invalid UTF-8 sequence encountered: {0}")]
    InvalidUtf8(String),

    /// The requested language is unsupported by the engine.
    #[error("Unsupported language: {0}")]
    UnsupportedLanguage(String),

    /// Parsing was cancelled (e.g. timeout or cooperative cancellation).
    #[error("Parsing was cancelled")]
    Cancelled,
}

