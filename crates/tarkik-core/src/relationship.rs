use serde::{Deserialize, Serialize};
use std::fmt;

/// Directed relationship types connecting entities in Tarkik.
///
/// Represented as a compact `u8` discriminant to optimize memory
/// locality in adjacency tables and petgraph edges.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
pub enum RelationshipKind {
    /// Function or method invocation (`source` calls `target`).
    Calls = 0,
    /// Module or package import (`source` imports `target`).
    Imports = 1,
    /// Class or type inheritance (`source` inherits `target`).
    Inherits = 2,
    /// Interface or trait implementation (`source` implements `target`).
    Implements = 3,
    /// Variable or state reading (`source` reads from `target`).
    ReadsFrom = 4,
    /// Variable or state mutation (`source` writes to `target`).
    WritesTo = 5,
    /// General architectural dependency (`source` depends on `target`).
    DependsOn = 6,
    /// Configuration parameter usage (`source` uses config `target`).
    UsesConfiguration = 7,
    /// Test coverage relationship (`source` test verifies `target`).
    TestedBy = 8,
    /// API routing or handler mapping (`source` route points to `target`).
    RoutesTo = 9,
    /// Code reads an environment variable (`source` symbol reads `env::KEY`).
    ReadsEnv = 10,
    /// Config/deployment manifest declares an environment variable (`source` file declares `env::KEY`).
    DeclaresEnv = 11,
    /// Config/deployment manifest or service exposes a network port (`source` exposes `port::PORT`).
    ExposesPort = 12,
    /// Function or statement touches a relational SQL table (`SqlAnalyzer` `SQL_TOUCHES`, bit slot 13).
    SqlTouches = 13,
    /// Codegen file generated from an upstream schema/spec artifact (`GENERATED_FROM`, bit slot 14).
    GeneratedFrom = 14,
    /// Code or migration alters/reads a schema column (`SCHEMA_TOUCHES`, bit slot 15).
    SchemaTouches = 15,
}

impl RelationshipKind {
    /// String representation compatible with graph storage and JSON schemas.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Calls => "CALLS",
            Self::Imports => "IMPORTS",
            Self::Inherits => "INHERITS",
            Self::Implements => "IMPLEMENTS",
            Self::ReadsFrom => "READS_FROM",
            Self::WritesTo => "WRITES_TO",
            Self::DependsOn => "DEPENDS_ON",
            Self::UsesConfiguration => "USES_CONFIGURATION",
            Self::TestedBy => "TESTED_BY",
            Self::RoutesTo => "ROUTES_TO",
            Self::ReadsEnv => "READS_ENV",
            Self::DeclaresEnv => "DECLARES_ENV",
            Self::ExposesPort => "EXPOSES_PORT",
            Self::SqlTouches => "SQL_TOUCHES",
            Self::GeneratedFrom => "GENERATED_FROM",
            Self::SchemaTouches => "SCHEMA_TOUCHES",
        }
    }
}

impl fmt::Display for RelationshipKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_relationship_display() {
        assert_eq!(RelationshipKind::Calls.to_string(), "CALLS");
        assert_eq!(RelationshipKind::RoutesTo.to_string(), "ROUTES_TO");
        assert_eq!(RelationshipKind::ReadsFrom.as_str(), "READS_FROM");
    }
}
