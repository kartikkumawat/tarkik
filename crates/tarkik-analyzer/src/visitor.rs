#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Tree-sitter AST visitor that walks source files and applies static analysis rules.

use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

use crate::rules::{
    check_allocation_in_loop, check_cache_locality, check_dynamic_dispatch,
    check_excessive_cloning, check_excessive_copying, check_excessive_synchronization,
    check_large_binary, check_memory_leaks, check_repeated_calculations, check_slow_functions,
    check_slow_loops, check_stack_storage, node_text, RuleContext,
};
use crate::types::OptimizationSuggestion;

/// AST visitor executing the full 12-rule optimization suite on a single file.
pub struct AstOptimizationVisitor<'a> {
    file_path: &'a str,
    source: &'a [u8],
    recursive_cycle_symbols: &'a HashSet<String>,
    loop_depth: usize,
    current_function: Option<String>,
    calls_in_scope: HashMap<String, Vec<Node<'a>>>,
    suggestions: Vec<OptimizationSuggestion>,
}

impl<'a> AstOptimizationVisitor<'a> {
    /// Initializes a new visitor for the given source file.
    pub fn new(
        file_path: &'a str,
        source: &'a [u8],
        recursive_cycle_symbols: &'a HashSet<String>,
    ) -> Self {
        Self {
            file_path,
            source,
            recursive_cycle_symbols,
            loop_depth: 0,
            current_function: None,
            calls_in_scope: HashMap::new(),
            suggestions: Vec::new(),
        }
    }

    /// Recursively visits an AST node and its subtrees.
    pub fn visit_node(&mut self, node: Node<'a>) {
        let kind = node.kind();

        // 1. Function boundaries
        let is_function = kind == "function_item";
        let previous_function = self.current_function.clone();

        if is_function {
            if let Some(name_node) = node.child_by_field_name("name") {
                self.current_function = Some(node_text(name_node, self.source).to_string());
            }
            self.calls_in_scope.clear();
        }

        // 2. Loop boundaries
        let is_loop =
            kind == "for_expression" || kind == "while_expression" || kind == "loop_expression";
        if is_loop {
            self.loop_depth += 1;
        }

        // 3. Track repeated calls within scope
        if kind == "call_expression" {
            let expr_text = node_text(node, self.source);
            if expr_text.contains('.') && expr_text.len() < 80 {
                self.calls_in_scope
                    .entry(expr_text.to_string())
                    .or_default()
                    .push(node);
            }
        }

        // 4. Evaluate rules
        let cx = RuleContext {
            file_path: self.file_path,
            source: self.source,
            current_function: self.current_function.clone(),
            loop_depth: self.loop_depth,
            recursive_cycle_symbols: self.recursive_cycle_symbols,
        };

        check_allocation_in_loop(node, &cx, &mut self.suggestions);
        check_excessive_cloning(node, &cx, &mut self.suggestions);
        check_stack_storage(node, &cx, &mut self.suggestions);
        check_slow_loops(node, &cx, &mut self.suggestions);
        check_excessive_copying(node, &cx, &mut self.suggestions);
        check_cache_locality(node, &cx, &mut self.suggestions);
        check_dynamic_dispatch(node, &cx, &mut self.suggestions);
        check_excessive_synchronization(node, &cx, &mut self.suggestions);
        check_memory_leaks(node, &cx, &mut self.suggestions);
        check_slow_functions(node, &cx, &mut self.suggestions);
        check_large_binary(node, &cx, &mut self.suggestions);

        // 5. Walk child nodes
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit_node(child);
        }

        // 6. Post-function scope checks
        if is_function {
            let cx = RuleContext {
                file_path: self.file_path,
                source: self.source,
                current_function: self.current_function.clone(),
                loop_depth: self.loop_depth,
                recursive_cycle_symbols: self.recursive_cycle_symbols,
            };
            check_repeated_calculations(&self.calls_in_scope, &cx, &mut self.suggestions);
            self.current_function = previous_function;
            self.calls_in_scope.clear();
        }

        if is_loop {
            self.loop_depth = self.loop_depth.saturating_sub(1);
        }
    }

    /// Consumes the visitor and returns all collected suggestions sorted by line.
    pub fn finish(mut self) -> Vec<OptimizationSuggestion> {
        self.suggestions.sort_by(|a, b| {
            a.file_path
                .cmp(&b.file_path)
                .then_with(|| a.start_line.cmp(&b.start_line))
                .then_with(|| a.start_col.cmp(&b.start_col))
        });
        self.suggestions
    }
}
