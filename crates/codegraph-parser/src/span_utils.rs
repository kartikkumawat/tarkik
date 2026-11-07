//! Utilities for converting Tree-sitter AST node locations to CodeGraph Spans.

use codegraph_core::{Position, Span};
use tree_sitter::Node;

/// Converts a Tree-sitter node's byte and point boundaries into a CodeGraph `Span`.
#[inline]
pub fn node_to_span(node: &Node<'_>) -> Span {
    let start_point = node.start_position();
    let end_point = node.end_position();

    let start = Position::new(
        (start_point.row as u32) + 1,
        (start_point.column as u32) + 1,
        node.start_byte(),
    );

    let end = Position::new(
        (end_point.row as u32) + 1,
        (end_point.column as u32) + 1,
        node.end_byte(),
    );

    Span::new(start, end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_language::{LanguageAdapter, RustAdapter};
    use tree_sitter::Parser;

    #[test]
    fn test_node_to_span_conversion() {
        let mut parser = Parser::new();
        let adapter = RustAdapter::new();
        let lang = adapter.tree_sitter_language();
        parser.set_language(&lang).unwrap();

        let source = "fn hello() {}";
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();
        let fn_node = root.child(0).unwrap();

        let span = node_to_span(&fn_node);
        assert_eq!(span.start.line, 1);
        assert_eq!(span.start.column, 1);
        assert_eq!(span.start.byte_offset, 0);
        assert_eq!(span.end.line, 1);
        assert_eq!(span.end.column, 14);
        assert_eq!(span.end.byte_offset, 13);
        assert_eq!(span.byte_len(), 13);
    }
}
