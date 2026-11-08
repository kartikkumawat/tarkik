//! Extracted syntactic declaration representations.

use codegraph_core::{Confidence, Span, SymbolKind, Visibility};
use codegraph_language::ParameterInfo;
use smallvec::SmallVec;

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
    /// Formal parameters accepted by this declaration (inlined up to 4 parameters without heap allocation).
    pub parameters: SmallVec<[ParameterInfo; 4]>,
    /// Return type specification if declared.
    pub return_type: Option<String>,
    /// Extracted documentation comment or docstring.
    pub docstring: Option<String>,
    /// Whether the declaration is asynchronous (`async`).
    pub is_async: bool,
    /// Decorators, attributes, or annotations applied to this declaration (inlined up to 2 items).
    pub decorators: SmallVec<[String; 2]>,
    /// Generic type parameters (e.g. `<T: Display, E>`).
    pub generics: Option<String>,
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
        parameters: impl Into<SmallVec<[ParameterInfo; 4]>>,
        return_type: Option<String>,
        docstring: Option<String>,
    ) -> Self {
        Self {
            kind,
            name: name.into(),
            qualified_name: qualified_name.into(),
            span,
            visibility,
            parameters: parameters.into(),
            return_type,
            docstring,
            is_async: false,
            decorators: SmallVec::new(),
            generics: None,
            confidence: Confidence::Confirmed,
        }
    }

    /// Sets the asynchronous flag.
    pub fn with_async(mut self, is_async: bool) -> Self {
        self.is_async = is_async;
        self
    }

    /// Sets decorators or attributes.
    pub fn with_decorators(mut self, decorators: impl Into<SmallVec<[String; 2]>>) -> Self {
        self.decorators = decorators.into();
        self
    }

    /// Sets generic parameters.
    pub fn with_generics(mut self, generics: Option<String>) -> Self {
        self.generics = generics;
        self
    }

    /// Computes a human-readable signature string representation.
    pub fn signature(&self) -> String {
        let prefix = if self.is_async { "async " } else { "" };
        let generics_str = self.generics.as_deref().unwrap_or("");

        let params_str = self
            .parameters
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");

        let mut sig = format!("{prefix}{}{generics_str}({params_str})", self.name);
        if let Some(ref ret) = self.return_type {
            sig.push_str(&format!(" -> {ret}"));
        }
        sig
    }
}
