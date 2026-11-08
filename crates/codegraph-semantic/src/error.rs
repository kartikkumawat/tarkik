//! Semantic analysis and scope error types.

use thiserror::Error;
use codegraph_core::SymbolId;
use crate::scope::ScopeId;

/// Errors occurring during semantic analysis, scope management, or reference resolution.
#[derive(Debug, Error)]
pub enum SemanticError {
    /// Referenced scope ID does not exist in the scope tree.
    #[error("Scope with ID {0} was not found")]
    ScopeNotFound(ScopeId),

    /// Referenced symbol ID does not exist in the symbol table.
    #[error("Symbol with ID {0} was not found")]
    SymbolNotFound(SymbolId),

    /// Attempted to exit root scope or invalid scope transition.
    #[error("Invalid scope transition: {0}")]
    InvalidScopeTransition(String),

    /// Cyclic scope parent hierarchy detected.
    #[error("Cyclic scope hierarchy detected at scope {0}")]
    CyclicScope(ScopeId),

    /// Resolution failure or internal invariant error.
    #[error("Semantic resolution error: {0}")]
    ResolutionError(String),
}

/// Specialized `Result` alias for semantic analysis operations.
pub type SemanticResult<T> = Result<T, SemanticError>;

