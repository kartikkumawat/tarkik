use serde::{Deserialize, Serialize};
use std::fmt;

/// Confidence level of extracted entities and relationships.
///
/// Principle 5 of Tarkik Engine enforces:
/// "Unknown information must remain unknown. The engine must not invent
/// relationships when static analysis cannot resolve them."
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Confidence {
    /// Definitive evidence confirmed by direct syntax parsing, AST bindings, or exact compiler resolution.
    #[default]
    Confirmed,
    /// Probable relationship inferred by static heuristics, scope rules, or name matching.
    Inferred,
    /// Ambiguous, dynamic dispatch, or external target that cannot be definitively resolved.
    Unresolved,
}

impl Confidence {
    /// Returns `true` if the analysis is fully confirmed.
    #[inline]
    pub const fn is_confirmed(self) -> bool {
        matches!(self, Self::Confirmed)
    }

    /// Returns `true` if the relationship remains unresolved.
    #[inline]
    pub const fn is_unresolved(self) -> bool {
        matches!(self, Self::Unresolved)
    }

    /// Numeric confidence score between 0.0 and 1.0.
    #[inline]
    pub const fn score(self) -> f32 {
        match self {
            Self::Confirmed => 1.0,
            Self::Inferred => 0.7,
            Self::Unresolved => 0.0,
        }
    }

    /// Returns `true` if this confidence level meets or exceeds the required threshold.
    #[inline]
    pub fn meets_threshold(self, threshold: Self) -> bool {
        self.score() >= threshold.score()
    }

    /// Returns `true` if this confidence level has strictly higher certainty than `other`.
    #[inline]
    pub fn is_higher_than(self, other: Self) -> bool {
        self.score() > other.score()
    }

    /// String representation compatible with database storage and display.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Confirmed => "Confirmed",
            Self::Inferred => "Inferred",
            Self::Unresolved => "Unresolved",
        }
    }
}

impl fmt::Display for Confidence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Confirmed => write!(f, "confirmed"),
            Self::Inferred => write!(f, "inferred"),
            Self::Unresolved => write!(f, "unresolved"),
        }
    }
}

/// Provenance source of a directed relationship edge in the code graph.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum EdgeProvenance {
    /// Edge extracted from Tree-sitter syntax / AST analysis.
    #[default]
    Syntax = 0,
    /// Edge confirmed by a compiler or SCIP semantic index.
    Compiler = 1,
    /// Edge observed at runtime (e.g., dynamic dispatch trace).
    RuntimeObserved = 2,
}

impl EdgeProvenance {
    /// Converts a raw `u8` discriminant into [`EdgeProvenance`], defaulting unknown values to [`EdgeProvenance::Syntax`].
    #[inline]
    pub const fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::Compiler,
            2 => Self::RuntimeObserved,
            _ => Self::Syntax,
        }
    }

    /// Returns the `u8` representation for compact bit-packing and SQLite storage.
    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_confidence_properties() {
        assert!(Confidence::Confirmed.is_confirmed());
        assert!(!Confidence::Inferred.is_confirmed());
        assert!(Confidence::Unresolved.is_unresolved());
        assert_eq!(Confidence::Confirmed.score(), 1.0);
        assert_eq!(Confidence::Inferred.score(), 0.7);
        assert_eq!(Confidence::Unresolved.score(), 0.0);
    }
}
