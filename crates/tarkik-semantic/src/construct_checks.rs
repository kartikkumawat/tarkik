//! Lazy construct-specific static checks closing the final `#30` `missing_impl` gaps:
//! - Unconditional infinite-loop detection (`loop.infinite_detection`: Rust `loop {}`, Go `for {}`)
//! - Heuristic Rust function purity classification (`fn.purity`)
//! - Swallowed Python exception handler detection (`err.swallowed_unhandled`: `except ...: pass`)
//!
//! All traversals use strictly `O(N)` `tree_sitter::TreeCursor` walks with zero cold-scan overhead.

use tarkik_language::SupportedLanguage;
use tree_sitter::{Node, TreeCursor};

/// Returns the 1-based start lines of unconditional infinite loops (`loop {}` in Rust,
/// clause-less `for {}` in Go) whose bodies contain no top-level `break` or `return`.
pub fn detect_unconditional_infinite_loops(lang: SupportedLanguage, root: Node<'_>) -> Vec<u32> {
    let mut lines = Vec::new();
    let mut cursor = root.walk();
    let mut descend = true;

    loop {
        if descend {
            let node = cursor.node();
            let kind = node.kind();

            let is_candidate = match lang {
                SupportedLanguage::Rust => kind == "loop_expression",
                SupportedLanguage::Go => {
                    kind == "for_statement"
                        && node.child_by_field_name("condition").is_none()
                        && !has_child_kind(node, "for_clause")
                        && !has_child_kind(node, "range_clause")
                }
                _ => false,
            };

            if is_candidate {
                if let Some(body) = node.child_by_field_name("body") {
                    if !body_has_direct_exit(lang, body) {
                        lines.push((node.start_position().row + 1) as u32);
                    }
                }
            }

            if cursor.goto_first_child() {
                continue;
            }
        }

        if cursor.goto_next_sibling() {
            descend = true;
        } else if cursor.goto_parent() {
            descend = false;
        } else {
            break;
        }
    }

    lines
}

fn has_child_kind(node: Node<'_>, target: &str) -> bool {
    let mut cursor = node.walk();
    let found = node.named_children(&mut cursor).any(|c| c.kind() == target);
    found
}

fn body_has_direct_exit(lang: SupportedLanguage, body: Node<'_>) -> bool {
    let mut cursor: TreeCursor<'_> = body.walk();
    let mut descend = true;
    let mut depth = 0usize;

    loop {
        if descend {
            let node = cursor.node();
            let kind = node.kind();

            if depth > 0 {
                // Do not let exits inside nested closures or inner loops cancel the outer loop.
                let is_nested_boundary = matches!(
                    kind,
                    "closure_expression"
                        | "func_literal"
                        | "loop_expression"
                        | "while_expression"
                        | "for_expression"
                        | "for_statement"
                );
                if is_nested_boundary {
                    descend = false;
                } else {
                    let is_exit = match lang {
                        SupportedLanguage::Rust => {
                            matches!(kind, "break_expression" | "return_expression")
                        }
                        SupportedLanguage::Go => {
                            matches!(kind, "break_statement" | "return_statement")
                        }
                        _ => false,
                    };
                    if is_exit {
                        return true;
                    }
                }
            }

            if descend && cursor.goto_first_child() {
                depth += 1;
                continue;
            }
        }

        if depth == 0 {
            break;
        }
        if cursor.goto_next_sibling() {
            descend = true;
        } else if cursor.goto_parent() {
            depth -= 1;
            descend = false;
        } else {
            break;
        }
    }

    false
}

/// Classifies Rust `function_item` declarations as heuristically `(name, is_pure)`.
///
/// Marks a function impure when it takes a `&mut` / mutable parameter, uses `unsafe`,
/// invokes common I/O or panic macros, or contains obvious mutation/I/O call tokens.
pub fn classify_rust_fn_purity(root: Node<'_>, source: &[u8]) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    let mut descend = true;

    loop {
        if descend {
            let node = cursor.node();
            if node.kind() == "function_item" {
                if let Some(name_node) = node.child_by_field_name("name") {
                    if let Ok(name) = name_node.utf8_text(source) {
                        let text = node.utf8_text(source).unwrap_or("");
                        let params_text = node
                            .child_by_field_name("parameters")
                            .and_then(|p| p.utf8_text(source).ok())
                            .unwrap_or("");
                        let impure = params_text.contains("&mut")
                            || text.contains("unsafe {")
                            || text.contains("println!(")
                            || text.contains("eprintln!(")
                            || text.contains("print!(")
                            || text.contains("dbg!(")
                            || text.contains("panic!(")
                            || text.contains("std::fs")
                            || text.contains("std::net")
                            || text.contains("std::io")
                            || text.contains(".write(")
                            || text.contains(".write_all(")
                            || text.contains(".push(")
                            || text.contains(".insert(")
                            || text.contains(".remove(")
                            || text.contains(".clear(");
                        out.push((name.to_string(), !impure));
                    }
                }
            }

            if cursor.goto_first_child() {
                continue;
            }
        }

        if cursor.goto_next_sibling() {
            descend = true;
        } else if cursor.goto_parent() {
            descend = false;
        } else {
            break;
        }
    }

    out
}

/// Returns the 1-based lines of Python `except` clauses whose body only swallows the
/// exception (`pass` or bare ellipsis `...`, ignoring comments).
pub fn detect_swallowed_python_exceptions(root: Node<'_>) -> Vec<u32> {
    let mut lines = Vec::new();
    let mut cursor = root.walk();
    let mut descend = true;

    loop {
        if descend {
            let node = cursor.node();
            if node.kind() == "except_clause" {
                let mut child_cursor = node.walk();
                let block = node
                    .named_children(&mut child_cursor)
                    .find(|c| c.kind() == "block");
                if let Some(block) = block {
                    let mut stmt_cursor = block.walk();
                    let meaningful: Vec<Node<'_>> = block
                        .named_children(&mut stmt_cursor)
                        .filter(|c| c.kind() != "comment")
                        .collect();
                    let is_swallowed = !meaningful.is_empty()
                        && meaningful.iter().all(|stmt| {
                            stmt.kind() == "pass_statement"
                                || (stmt.kind() == "expression_statement"
                                    && stmt.named_child(0).is_some_and(|e| e.kind() == "ellipsis"))
                        });
                    if is_swallowed {
                        lines.push((node.start_position().row + 1) as u32);
                    }
                }
            }

            if cursor.goto_first_child() {
                continue;
            }
        }

        if cursor.goto_next_sibling() {
            descend = true;
        } else if cursor.goto_parent() {
            descend = false;
        } else {
            break;
        }
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

    #[test]
    fn test_rust_unconditional_infinite_loop_detection() {
        let pool = ParserPool::new(Arc::new(LanguageRegistry::new()));
        let src = r#"
pub fn forever() {
    loop {
        work();
    }
}

pub fn conditional_exit(done: bool) {
    loop {
        if done {
            break;
        }
    }
}
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::Rust, src)
            .expect("parse");
        let lines =
            detect_unconditional_infinite_loops(SupportedLanguage::Rust, parsed.tree.root_node());
        assert_eq!(lines, vec![3], "expected only `forever` loop at line 3");
    }

    #[test]
    fn test_rust_fn_purity_classification() {
        let pool = ParserPool::new(Arc::new(LanguageRegistry::new()));
        let src = r#"
pub fn add(a: i32, b: i32) -> i32 {
    a + b
}

pub fn log_and_add(a: i32, b: i32) -> i32 {
    println!("{}", a);
    a + b
}

pub fn push_item(items: &mut Vec<i32>, v: i32) {
    items.push(v);
}
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::Rust, src)
            .expect("parse");
        let purity = classify_rust_fn_purity(parsed.tree.root_node(), src.as_bytes());
        assert!(purity.contains(&("add".to_string(), true)));
        assert!(purity.contains(&("log_and_add".to_string(), false)));
        assert!(purity.contains(&("push_item".to_string(), false)));
    }

    #[test]
    fn test_python_swallowed_exception_detection() {
        let pool = ParserPool::new(Arc::new(LanguageRegistry::new()));
        let src = r#"
def bad_handler():
    try:
        do_work()
    except Exception:
        pass

def good_handler():
    try:
        do_work()
    except Exception as exc:
        log(exc)
        raise
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::Python, src)
            .expect("parse");
        let lines = detect_swallowed_python_exceptions(parsed.tree.root_node());
        assert_eq!(lines, vec![5], "expected only swallowed except at line 5");
    }
}
