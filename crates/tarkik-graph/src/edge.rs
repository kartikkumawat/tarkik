//! Directed graph edge structures and compact adjacency records.

use serde::{Deserialize, Serialize};
use tarkik_core::{Confidence, RelationshipKind, RevisionId, Span, SymbolId};

/// Detailed edge weight connecting two nodes in the `TarkikGraph`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphEdge {
    /// Semantic relationship classification (`Calls`, `Imports`, `Inherits`, `ReadsFrom`, etc.).
    pub relationship: RelationshipKind,
    /// Explicit confidence tier of the edge (Principle 5: Unknown information stays unknown).
    pub confidence: Confidence,
    /// Spatial span of the invocation or reference site in the source code.
    pub call_site_span: Option<Span>,
    /// Optional 1-based source line when no full call-site span is recorded (e.g. OOP relations).
    #[serde(default)]
    pub source_line: Option<u32>,
    /// Source revision hash associated with this edge occurrence.
    pub revision: Option<RevisionId>,
}

impl GraphEdge {
    /// Creates a new `GraphEdge` with specified relationship and confidence.
    pub fn new(relationship: RelationshipKind, confidence: Confidence) -> Self {
        Self {
            relationship,
            confidence,
            call_site_span: None,
            source_line: None,
            revision: None,
        }
    }

    /// Attaches the exact call site span to the edge.
    pub fn with_call_site(mut self, span: Span) -> Self {
        self.call_site_span = Some(span);
        self
    }

    /// Attaches a 1-based source line to the edge.
    pub fn with_source_line(mut self, line: u32) -> Self {
        self.source_line = Some(line);
        self
    }

    /// Attaches the source revision hash to the edge.
    pub fn with_revision(mut self, revision: RevisionId) -> Self {
        self.revision = Some(revision);
        self
    }
}

/// Compact 12-byte representation of an edge stored in high-performance adjacency tables.
///
/// Designed to fit cleanly in CPU caches and inline arrays (`SmallVec<[CompactEdge; 8]>`),
/// eliminating secondary heap allocations for the vast majority of functions.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CompactEdge {
    /// The destination or adjacent symbol identifier.
    pub target: SymbolId,
    /// Semantic relationship classification.
    pub relationship: RelationshipKind,
    /// Explicit confidence tier.
    pub confidence: Confidence,
}

impl CompactEdge {
    /// Creates a new `CompactEdge`.
    pub const fn new(
        target: SymbolId,
        relationship: RelationshipKind,
        confidence: Confidence,
    ) -> Self {
        Self {
            target,
            relationship,
            confidence,
        }
    }

    /// Whether this edge represents a function or method invocation.
    pub fn is_call(&self) -> bool {
        matches!(self.relationship, RelationshipKind::Calls)
    }

    /// Whether this edge represents an import dependency.
    pub fn is_import(&self) -> bool {
        matches!(self.relationship, RelationshipKind::Imports)
    }

    /// Whether this edge is strictly confirmed.
    pub fn is_confirmed(&self) -> bool {
        self.confidence.is_confirmed()
    }
}

/// A node reached during recursive graph traversal, recording distance and hop attributes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TraversalHop {
    /// Discovered symbol identifier.
    pub symbol_id: SymbolId,
    /// Distance (in hops) from the root origin.
    pub depth: usize,
    /// Relationship kind traversed on the final edge reaching this node.
    pub relationship: RelationshipKind,
    /// Confidence tier of the traversed edge.
    pub confidence: Confidence,
}

impl TraversalHop {
    /// Creates a new traversal hop record.
    pub const fn new(
        symbol_id: SymbolId,
        depth: usize,
        relationship: RelationshipKind,
        confidence: Confidence,
    ) -> Self {
        Self {
            symbol_id,
            depth,
            relationship,
            confidence,
        }
    }
}
