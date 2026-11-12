//! Document edit models and Tree-sitter incremental re-parsing primitives.

use anyhow::{anyhow, Result};
use tree_sitter::{InputEdit, Parser, Point, Range, Tree};

/// Represents an atomic document edit occurring at specific byte and point coordinates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentEdit {
    /// Zero-based byte offset where the edit starts.
    pub start_byte: usize,
    /// Byte offset where the replaced text previously ended.
    pub old_end_byte: usize,
    /// Byte offset where the new replacement text ends.
    pub new_end_byte: usize,
    /// Line and column where the edit begins.
    pub start_point: Point,
    /// Line and column where the replaced text previously ended.
    pub old_end_point: Point,
    /// Line and column where the new replacement text ends.
    pub new_end_point: Point,
    /// The replacement string inserted into the document.
    pub new_text: String,
}

impl DocumentEdit {
    /// Converts this document edit into a Tree-sitter `InputEdit`.
    #[must_use]
    pub fn to_input_edit(&self) -> InputEdit {
        InputEdit {
            start_byte: self.start_byte,
            old_end_byte: self.old_end_byte,
            new_end_byte: self.new_end_byte,
            start_position: self.start_point,
            old_end_position: self.old_end_point,
            new_end_position: self.new_end_point,
        }
    }

    /// Convenience constructor calculating end offsets and points from existing text and new insertion.
    pub fn from_replacement(
        old_text: &str,
        start_byte: usize,
        replaced_len: usize,
        replacement: &str,
    ) -> Result<Self> {
        if start_byte + replaced_len > old_text.len() {
            return Err(anyhow!("Edit out of bounds of original text"));
        }

        let start_point = byte_to_point(old_text, start_byte);
        let old_end_point = byte_to_point(old_text, start_byte + replaced_len);

        let new_end_byte = start_byte + replacement.len();
        let new_text = replacement.to_string();

        // Calculate new end point by walking the replacement string from start_point
        let mut new_row = start_point.row;
        let mut new_col = start_point.column;
        for c in replacement.chars() {
            if c == '\n' {
                new_row += 1;
                new_col = 0;
            } else {
                new_col += 1;
            }
        }

        Ok(Self {
            start_byte,
            old_end_byte: start_byte + replaced_len,
            new_end_byte,
            start_point,
            old_end_point,
            new_end_point: Point {
                row: new_row,
                column: new_col,
            },
            new_text,
        })
    }

    /// Applies this edit to a string buffer, returning the resulting modified source string.
    pub fn apply_to_string(&self, original: &str) -> Result<String> {
        if self.start_byte > original.len() || self.old_end_byte > original.len() {
            return Err(anyhow!("Document edit byte offsets exceed buffer length"));
        }

        let mut res = String::with_capacity(
            original.len() - (self.old_end_byte - self.start_byte) + self.new_text.len(),
        );
        res.push_str(&original[..self.start_byte]);
        res.push_str(&self.new_text);
        res.push_str(&original[self.old_end_byte..]);
        Ok(res)
    }
}

/// Helper function to convert a byte index to a 0-indexed `tree_sitter::Point` (row, column).
fn byte_to_point(text: &str, byte_idx: usize) -> Point {
    let mut row = 0;
    let mut col = 0;
    for (i, c) in text.char_indices() {
        if i >= byte_idx {
            break;
        }
        if c == '\n' {
            row += 1;
            col = 0;
        } else {
            col += 1;
        }
    }
    Point { row, column: col }
}

/// Incrementally updates a syntax tree with a document edit, re-parsing only affected subtrees.
pub fn parse_incremental(
    parser: &mut Parser,
    old_tree: &mut Tree,
    edit: &DocumentEdit,
    new_source: &str,
) -> Result<(Tree, Vec<Range>)> {
    let input_edit = edit.to_input_edit();
    old_tree.edit(&input_edit);

    let new_tree = parser
        .parse(new_source, Some(old_tree))
        .ok_or_else(|| anyhow!("Tree-sitter incremental parse failed"))?;

    let changed_ranges: Vec<Range> = old_tree.changed_ranges(&new_tree).collect();
    Ok((new_tree, changed_ranges))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_document_edit_from_replacement() {
        let original = "fn foo() {\n    let x = 1;\n}\n";
        let edit = DocumentEdit::from_replacement(original, 11, 14, "    let x = 42;").unwrap();

        assert_eq!(edit.start_byte, 11);
        assert_eq!(edit.old_end_byte, 25);
        let modified = edit.apply_to_string(original).unwrap();
        assert_eq!(modified, "fn foo() {\n    let x = 42;\n}\n");
    }

    #[test]
    fn test_incremental_reparsing_rust() {
        let mut parser = Parser::new();
        parser
            .set_language(&tree_sitter_rust::LANGUAGE.into())
            .expect("Failed to set rust language");

        let original = "fn compute() -> i32 {\n    let a = 10;\n    a + 5\n}\n";
        let mut tree = parser.parse(original, None).unwrap();

        // Change '10' to 'calculate_extra(a)'
        let target = "10";
        let pos = original.find(target).unwrap();
        let edit =
            DocumentEdit::from_replacement(original, pos, target.len(), "calculate_extra(a)")
                .unwrap();
        let modified = edit.apply_to_string(original).unwrap();

        let (new_tree, changed_ranges) =
            parse_incremental(&mut parser, &mut tree, &edit, &modified).unwrap();
        assert!(!changed_ranges.is_empty());
        assert_eq!(changed_ranges[0].start_byte, 34);
        assert_eq!(changed_ranges[0].end_byte, 52);
        assert_eq!(new_tree.root_node().kind(), "source_file");
        assert!(new_tree.root_node().child_count() > 0);
    }
}
