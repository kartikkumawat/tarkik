//! Graph node definitions representing code entities in the call graph.

use serde::{Deserialize, Serialize};
use tarkik_core::{
    Confidence, FileId, RevisionId, Span, StringId, SymbolId, SymbolKind, Visibility,
};

/// A node within the `TarkikGraph` representing a declaration, module, or code entity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNode {
    /// Unique compact 64-bit identifier for this symbol.
    pub id: SymbolId,
    /// Interned identifier name (e.g. `calculate_total`).
    pub name: StringId,
    /// Fully qualified hierarchical name (e.g. `BillingService::calculate_total`).
    pub qualified_name: StringId,
    /// Semantic classification of the entity (Function, Class, Method, Struct, etc.).
    pub kind: SymbolKind,
    /// Access control visibility (Public, Private, Crate).
    pub visibility: Visibility,
    /// Enclosing source file identifier.
    pub file_id: FileId,
    /// Exact byte span and line/column coordinates in the source file.
    pub span: Span,
    /// Confidence tier of the declaration (Principle 5: direct AST symbols are `Confirmed`).
    pub confidence: Confidence,
    /// Whether the declaration is asynchronous (`async`).
    pub is_async: bool,
    /// Human-readable declaration signature.
    pub signature: Option<String>,
    /// Extracted documentation comment or docstring.
    pub docstring: Option<String>,
    /// Source revision or file content hash at the time of extraction.
    pub revision: Option<RevisionId>,
}

impl GraphNode {
    /// Creates a new `GraphNode` instance.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: SymbolId,
        name: StringId,
        qualified_name: StringId,
        kind: SymbolKind,
        visibility: Visibility,
        file_id: FileId,
        span: Span,
        confidence: Confidence,
        is_async: bool,
    ) -> Self {
        Self {
            id,
            name,
            qualified_name,
            kind,
            visibility,
            file_id,
            span,
            confidence,
            is_async,
            signature: None,
            docstring: None,
            revision: None,
        }
    }

    /// Attaches an optional declaration signature to the node.
    pub fn with_signature(mut self, signature: impl Into<String>) -> Self {
        self.signature = Some(signature.into());
        self
    }

    /// Attaches an optional docstring to the node.
    pub fn with_docstring(mut self, docstring: impl Into<String>) -> Self {
        self.docstring = Some(docstring.into());
        self
    }

    /// Attaches an authoritative source revision to the node.
    pub fn with_revision(mut self, revision: RevisionId) -> Self {
        self.revision = Some(revision);
        self
    }
}
