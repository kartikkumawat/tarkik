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

    /// Cryptographic verification of a dynamic grammar artifact failed.
    #[cfg(feature = "dynamic-grammars")]
    #[error("Dynamic grammar verification failed for '{lang}': {source}")]
    VerificationFailed {
        /// Canonical language identifier.
        lang: String,
        /// Underlying cryptographic verification error.
        #[source]
        source: tarkik_core::verify::VerifyError,
    },

    /// Dynamic grammar shared library failed to load or resolve its symbol.
    #[cfg(feature = "dynamic-grammars")]
    #[error("Failed to load dynamic grammar '{lang}' from {path}: {reason}")]
    DynamicLoadError {
        /// Canonical language identifier.
        lang: String,
        /// Path to the shared library.
        path: String,
        /// Failure details.
        reason: String,
    },

    /// Dynamic grammar ABI version is incompatible with the linked Tree-sitter runtime.
    #[cfg(feature = "dynamic-grammars")]
    #[error(
        "Incompatible Tree-sitter ABI version {version} for '{lang}' (expected {min}..={max})"
    )]
    IncompatibleAbiVersion {
        /// Canonical language identifier.
        lang: String,
        /// Reported language ABI version.
        version: usize,
        /// Minimum compatible ABI version.
        min: usize,
        /// Maximum compatible ABI version.
        max: usize,
    },
}
