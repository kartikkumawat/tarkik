//! Representation of syntax errors identified during parsing.

use codegraph_core::Span;

/// Diagnostic representation of a syntax error or missing token in an AST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntaxError {
    /// Exact source coordinates where the syntax anomaly was detected.
    pub span: Span,
    /// Human-readable description or grammar rule expected.
    pub message: String,
    /// Whether the token was missing according to the grammar.
    pub is_missing: bool,
}

impl SyntaxError {
    /// Creates a new syntax error report.
    pub fn new(span: Span, message: impl Into<String>, is_missing: bool) -> Self {
        Self {
            span,
            message: message.into(),
            is_missing,
        }
    }
}

