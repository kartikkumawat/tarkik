use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

/// Compact, 64-bit unique identifier for symbols within the graph.
///
/// Designed to fit in a register and avoid heap allocations during
/// graph traversal and edge queries.
#[repr(transparent)]
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct SymbolId(pub u64);

impl SymbolId {
    /// Create a new `SymbolId` from a raw 64-bit integer.
    #[inline]
    pub const fn new(id: u64) -> Self {
        Self(id)
    }

    /// Return the underlying raw `u64`.
    #[inline]
    pub const fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for SymbolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sym#{}", self.0)
    }
}

impl From<u64> for SymbolId {
    #[inline]
    fn from(val: u64) -> Self {
        Self(val)
    }
}

/// Compact 32-bit unique identifier for indexed source files.
#[repr(transparent)]
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct FileId(pub u32);

impl FileId {
    /// Create a new `FileId` from a raw 32-bit integer.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Return the underlying raw `u32`.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "file#{}", self.0)
    }
}

impl From<u32> for FileId {
    #[inline]
    fn from(val: u32) -> Self {
        Self(val)
    }
}

/// Revision identifier linking analysis artifacts to a specific source state.
///
/// Can represent a Git commit SHA or a BLAKE3 content-addressed hash.
/// Backed by an `Arc<str>` for O(1) pointer copies and low memory overhead.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct RevisionId(Arc<str>);

impl RevisionId {
    /// Create a new `RevisionId` from a validated hash or commit string.
    pub fn new(hash: impl Into<Arc<str>>) -> Self {
        Self(hash.into())
    }

    /// Create a `RevisionId` from a BLAKE3 content hash.
    pub fn from_blake3(hash: &blake3::Hash) -> Self {
        Self(Arc::from(hash.to_hex().as_str()))
    }

    /// Return the string slice of the revision identifier.
    #[inline]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RevisionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(&self.0)
    }
}

impl AsRef<str> for RevisionId {
    #[inline]
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for RevisionId {
    type Err = std::convert::Infallible;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(Self::new(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_symbol_id_display_and_conversion() {
        let id = SymbolId::new(42);
        assert_eq!(id.as_u64(), 42);
        assert_eq!(id.to_string(), "sym#42");
        assert_eq!(SymbolId::from(42), id);
    }

    #[test]
    fn test_file_id_display_and_conversion() {
        let id = FileId::new(101);
        assert_eq!(id.as_u32(), 101);
        assert_eq!(id.to_string(), "file#101");
        assert_eq!(FileId::from(101), id);
    }

    #[test]
    fn test_revision_id_from_blake3() {
        let hash = blake3::hash(b"hello tarkik");
        let rev = RevisionId::from_blake3(&hash);
        assert_eq!(rev.as_str(), hash.to_hex().as_str());
        assert_eq!(rev.to_string(), hash.to_hex().as_str());
    }
}
