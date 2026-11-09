//! Analysis freshness and synchronization state tracking for CodeGraph Engine.

use serde::{Deserialize, Serialize};

/// Analysis freshness statuses representing document and graph synchronization states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AnalysisFreshness {
    /// Invalidation or edit received, pending processing.
    Pending,
    /// Tree-sitter incremental syntax tree updated.
    SyntaxUpdated,
    /// Syntax updated, semantic analysis and reference re-resolution pending.
    SemanticAnalysisPending,
    /// Partial analysis completed (some external references unresolved).
    Partial,
    /// Incremental analysis completely synchronized with authoritative source.
    Complete,
    /// Incremental update failed due to fatal syntax or I/O errors.
    Failed,
}

impl AnalysisFreshness {
    /// Returns true if the analysis state is completely fresh and authoritative.
    #[must_use]
    pub fn is_fresh(&self) -> bool {
        matches!(self, Self::Complete)
    }

    /// Returns the uppercase protocol string representation.
    #[must_use]
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::SyntaxUpdated => "SYNTAX_UPDATED",
            Self::SemanticAnalysisPending => "SEMANTIC_ANALYSIS_PENDING",
            Self::Partial => "PARTIAL",
            Self::Complete => "COMPLETE",
            Self::Failed => "FAILED",
        }
    }
}

impl std::fmt::Display for AnalysisFreshness {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_freshness_states() {
        assert!(!AnalysisFreshness::Pending.is_fresh());
        assert!(!AnalysisFreshness::SyntaxUpdated.is_fresh());
        assert!(!AnalysisFreshness::SemanticAnalysisPending.is_fresh());
        assert!(AnalysisFreshness::Complete.is_fresh());
        assert_eq!(AnalysisFreshness::Complete.as_str(), "COMPLETE");
    }
}

