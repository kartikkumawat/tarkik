//! Syntactic reference representations and classifications.
//!
//! Tracks every symbol usage, function call, type annotation, and import reference
//! within source files, carrying explicit confidence tiers (`Confirmed`, `Inferred`, `Unresolved`).

use std::fmt;
use codegraph_core::{Confidence, FileId, Span, StringId, SymbolId};
use serde::{Deserialize, Serialize};

use crate::scope::ScopeId;

/// Classification of how a symbol identifier is referenced.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ReferenceKind {
    /// Function or method invocation (e.g. `compute_total()`, `obj.save()`).
    Call,
    /// Type annotation, generic argument, or type cast (e.g. `: UserDTO`, `<T: Display>`).
    TypeUsage,
    /// Variable, constant, or field read/write access (e.g. `self.total`, `COUNT`).
    VariableAccess,
    /// Identifier referenced within an import statement (e.g. `use std::fs::File`).
    Import,
    /// Base class inheritance or trait implementation (e.g. `class Dog(Animal)`, `impl Trait for Struct`).
    Inheritance,
}

impl fmt::Display for ReferenceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Call => write!(f, "Call"),
            Self::TypeUsage => write!(f, "TypeUsage"),
            Self::VariableAccess => write!(f, "VariableAccess"),
            Self::Import => write!(f, "Import"),
            Self::Inheritance => write!(f, "Inheritance"),
        }
    }
}

/// A single syntactic reference to an identifier discovered within source code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reference {
    /// Unique identifier for this reference occurrence.
    pub id: u64,
    /// Interned string identifier representing the referenced symbol name.
    pub name: StringId,
    /// Semantic classification of the reference.
    pub kind: ReferenceKind,
    /// Source file containing this reference.
    pub file_id: FileId,
    /// Enclosing lexical scope where this reference occurs.
    pub scope_id: ScopeId,
    /// Spatial coordinates of the referenced identifier in source code.
    pub span: Span,
    /// Resolved target symbol if identification was successful.
    pub resolved_symbol: Option<SymbolId>,
    /// Analysis confidence tier (Principle 5: explicit uncertainty).
    pub confidence: Confidence,
}

impl Reference {
    /// Creates a new unresolved reference.
    pub fn unresolved(
        id: u64,
        name: StringId,
        kind: ReferenceKind,
        file_id: FileId,
        scope_id: ScopeId,
        span: Span,
    ) -> Self {
        Self {
            id,
            name,
            kind,
            file_id,
            scope_id,
            span,
            resolved_symbol: None,
            confidence: Confidence::Unresolved,
        }
    }

    /// Resolves this reference to a target symbol with the specified confidence level.
    pub fn resolve(&mut self, symbol_id: SymbolId, confidence: Confidence) {
        self.resolved_symbol = Some(symbol_id);
        self.confidence = confidence;
    }

    /// Returns true if this reference has been successfully resolved.
    #[inline]
    pub fn is_resolved(&self) -> bool {
        self.resolved_symbol.is_some()
    }
}

