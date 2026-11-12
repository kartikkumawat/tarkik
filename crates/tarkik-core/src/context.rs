use serde::{Deserialize, Serialize};
use std::fmt;

/// The 5 progressive context retrieval levels specified in Tarkik architecture.
///
/// Designed to conserve LLM token budgets by returning high-level structural
/// context first, progressively drilling down to exact source evidence only when requested.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum ContextLevel {
    /// Level 1: Project Overview (Frameworks, entry points, architecture, major workflows).
    #[default]
    Level1Project = 1,
    /// Level 2: Module & File Structure (File hierarchies, imports, exports, responsibilities).
    Level2ModuleFile = 2,
    /// Level 3: Symbol Definitions (Functions, types, parameters, return types, docstrings).
    Level3Symbol = 3,
    /// Level 4: Execution & Data Relationships (CFG branches, DFG data flow, call graphs).
    Level4Relationship = 4,
    /// Level 5: Source Evidence (Line-bounded snippets, byte spans, revision hashes).
    Level5Evidence = 5,
}

impl ContextLevel {
    /// Numeric tier from 1 to 5.
    #[inline]
    pub const fn tier(self) -> u8 {
        self as u8
    }

    /// Descriptive name of the context tier.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Level1Project => "Project Overview",
            Self::Level2ModuleFile => "Module and File Structure",
            Self::Level3Symbol => "Symbol Definitions",
            Self::Level4Relationship => "Relationships (CFG / DFG / Calls)",
            Self::Level5Evidence => "Source Evidence & Exact Code",
        }
    }
}

impl fmt::Display for ContextLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Level {}: {}", self.tier(), self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_context_levels() {
        assert_eq!(ContextLevel::Level1Project.tier(), 1);
        assert_eq!(ContextLevel::Level5Evidence.tier(), 5);
        assert_eq!(
            ContextLevel::Level3Symbol.to_string(),
            "Level 3: Symbol Definitions"
        );
    }
}
