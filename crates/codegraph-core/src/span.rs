use std::fmt;
use serde::{Deserialize, Serialize};

/// 1-indexed source code position with byte offset.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Position {
    /// Line number, 1-indexed.
    pub line: u32,
    /// Column number, 1-indexed (character or UTF-8 column).
    pub column: u32,
    /// Absolute byte offset from the start of the source file (0-indexed).
    pub byte_offset: usize,
}

impl Position {
    /// Create a new `Position`.
    pub const fn new(line: u32, column: u32, byte_offset: usize) -> Self {
        Self {
            line,
            column,
            byte_offset,
        }
    }
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}[offset:{}]", self.line, self.column, self.byte_offset)
    }
}

/// A contiguous span within a source file.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Span {
    /// Start position (inclusive).
    pub start: Position,
    /// End position (exclusive).
    pub end: Position,
}

impl Span {
    /// Create a new `Span` from start and end positions.
    pub const fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }

    /// Return the byte length of the span.
    #[inline]
    pub const fn byte_len(&self) -> usize {
        if self.end.byte_offset >= self.start.byte_offset {
            self.end.byte_offset - self.start.byte_offset
        } else {
            0
        }
    }

    /// Check if a given byte offset falls within this span.
    #[inline]
    pub const fn contains_byte(&self, offset: usize) -> bool {
        offset >= self.start.byte_offset && offset < self.end.byte_offset
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}-{}:{}",
            self.start.line, self.start.column, self.end.line, self.end.column
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_span_byte_len_and_contains() {
        let start = Position::new(1, 1, 0);
        let end = Position::new(1, 10, 9);
        let span = Span::new(start, end);

        assert_eq!(span.byte_len(), 9);
        assert!(span.contains_byte(0));
        assert!(span.contains_byte(5));
        assert!(!span.contains_byte(9));
        assert_eq!(span.to_string(), "1:1-1:10");
    }
}

