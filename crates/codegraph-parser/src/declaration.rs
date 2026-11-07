//! Extracted syntactic declaration representations.

use codegraph_core::{Confidence, Span, SymbolKind, Visibility};
use codegraph_language::ParameterInfo;

/// Represents an authoritative declaration discovered during syntax parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeclaration {
    /// Semantic kind of declaration (Function, Method, Struct, Class, etc.).
    pub kind: SymbolKind,
    /// Identifier name of the declared entity (e.g. `process_payload`).
    pub name: String,
    /// Fully qualified hierarchical name within its module/scope (e.g. `ParserEngine::process_payload`).
    pub qualified_name: String,
    /// Exact byte and line/column spatial coordinates in the source file.
    pub span: Span,
    /// Visibility or access modifier.
    pub visibility: Visibility,
    /// Formal parameters accepted by this declaration.
    pub parameters: Vec<ParameterInfo>,
    /// Return type specification if declared.
    pub return_type: Option<String>,
    /// Extracted documentation comment or docstring.
    pub docstring: Option<String>,
    /// Confidence tier (Principle 5: direct AST declarations are `Confirmed`).
    pub confidence: Confidence,
}

impl ParsedDeclaration {
    /// Creates a new `ParsedDeclaration` with `Confirmed` confidence.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: SymbolKind,
        name: impl Into<String>,
        qualified_name: impl Into<String>,
        span: Span,
        visibility: Visibility,
        parameters: Vec<ParameterInfo>,
        return_type: Option<String>,
        docstring: Option<String>,
    ) -> Self {
        Self {
            kind,
            name: name.into(),
            qualified_name: qualified_name.into(),
            span,
            visibility,
            parameters,
            return_type,
            docstring,
            confidence: Confidence::Confirmed,
        }
    }

    /// Computes a human-readable signature string representation.
    pub fn signature(&self) -> String {
        let params_str = self
            .parameters
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");

        let mut sig = format!("{}({})", self.name, params_str);
        if let Some(ref ret) = self.return_type {
            sig.push_str(&format!(" -> {ret}"));
        }
        sig
    }
}

