//! Iterative AST traversal with explicit heap-allocated stacks.
//!
//! Replaces native call-stack recursion with an explicit heap-allocated stack
//! guarded by a strict depth limit (default: 256) to defend against stack-overflow
//! denial-of-service vulnerabilities on adversarial inputs.

use std::sync::Arc;
use tree_sitter::Node;
use crate::error::{ParserError, ParserResult};

/// Maximum default AST traversal depth.
pub const DEFAULT_MAX_TRAVERSAL_DEPTH: usize = 256;

/// Directive returned by AST visitor callbacks to control traversal flow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraversalControl {
    /// Proceed to traverse this node's children.
    Continue,
    /// Do not visit this node's children, but continue traversing other siblings.
    SkipChildren,
    /// Abort traversal immediately.
    Abort,
}

/// Explicit stack frame tracking node position, depth, and enclosing scope during traversal.
#[derive(Debug, Clone)]
pub struct AstStackFrame<'tree> {
    /// The AST node being processed.
    pub node: Node<'tree>,
    /// Hierarchical depth from root (0-indexed).
    pub depth: usize,
    /// Optional enclosing scope identifier backed by `Arc<str>` for zero-copy cloning.
    pub scope: Option<Arc<str>>,
}

/// Iteratively walks a Tree-sitter AST using a heap-allocated stack without recursive call frames.
///
/// # Depth Guard
/// If `depth > max_depth`, this function terminates and returns `ParserError::MaxDepthExceeded`.
pub fn walk_ast_iterative<'tree, F>(
    root: Node<'tree>,
    max_depth: usize,
    mut visitor: F,
) -> ParserResult<()>
where
    F: FnMut(&Node<'tree>, usize, Option<&str>) -> TraversalControl,
{
    let mut stack: Vec<AstStackFrame<'tree>> = Vec::with_capacity(64);
    stack.push(AstStackFrame {
        node: root,
        depth: 0,
        scope: None,
    });

    while let Some(frame) = stack.pop() {
        if frame.depth > max_depth {
            return Err(ParserError::MaxDepthExceeded {
                depth: frame.depth,
                limit: max_depth,
            });
        }

        let control = visitor(&frame.node, frame.depth, frame.scope.as_deref());
        match control {
            TraversalControl::Abort => break,
            TraversalControl::SkipChildren => continue,
            TraversalControl::Continue => {
                let child_count = frame.node.child_count();
                if child_count == 0 {
                    continue;
                }

                // Push children in reverse order so the first child is popped and visited next
                for i in (0..child_count).rev() {
                    if let Some(child) = frame.node.child(i) {
                        stack.push(AstStackFrame {
                            node: child,
                            depth: frame.depth + 1,
                            scope: frame.scope.clone(),
                        });
                    }
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_language::{LanguageAdapter, RustAdapter};
    use tree_sitter::Parser;

    #[test]
    fn test_iterative_traversal_visits_all_nodes() {
        let mut parser = Parser::new();
        let adapter = RustAdapter::new();
        let lang = adapter.tree_sitter_language();
        parser.set_language(&lang).unwrap();

        let code = "fn test() { let a = 1; let b = 2; }";
        let tree = parser.parse(code, None).unwrap();

        let mut node_kinds = Vec::new();
        walk_ast_iterative(tree.root_node(), 100, |node, _, _| {
            node_kinds.push(node.kind());
            TraversalControl::Continue
        })
        .unwrap();

        assert!(node_kinds.contains(&"source_file"));
        assert!(node_kinds.contains(&"function_item"));
        assert!(node_kinds.contains(&"block"));
    }

    #[test]
    fn test_traversal_depth_guard_triggers() {
        let mut parser = Parser::new();
        let adapter = RustAdapter::new();
        let lang = adapter.tree_sitter_language();
        parser.set_language(&lang).unwrap();

        let code = "fn test() { let a = 1; }";
        let tree = parser.parse(code, None).unwrap();

        // Enforce a strict max_depth of 2 which should be exceeded by function body
        let result = walk_ast_iterative(tree.root_node(), 2, |_, _, _| TraversalControl::Continue);
        assert!(result.is_err());
        match result {
            Err(ParserError::MaxDepthExceeded { depth, limit }) => {
                assert_eq!(limit, 2);
                assert!(depth > 2);
            }
            _ => panic!("Expected MaxDepthExceeded error"),
        }
    }
}
