#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Tree-sitter AST visitor that walks source files and applies static analysis rules.

use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

use crate::rules::{
    check_allocation_in_loop, check_cache_locality, check_dynamic_dispatch,
    check_excessive_cloning, check_excessive_copying, check_excessive_synchronization,
    check_large_binary, check_memory_leaks, check_repeated_calculations, check_slow_functions,
    check_slow_loops, check_stack_storage, node_text, RuleContext,
};
use crate::types::OptimizationSuggestion;

/// Tracks inline comment suppressions (e.g. `// tarkik:allow(...)` or `// tarkik:ignore`).
#[derive(Debug, Default)]
pub struct SuppressionMap {
    /// 1-indexed line number -> set of suppressed rule IDs ("*" means all rules).
    suppressed: HashMap<usize, HashSet<String>>,
}

impl SuppressionMap {
    /// Parses suppression directives from source code lines.
    pub fn from_source(source: &str) -> Self {
        let mut map: HashMap<usize, HashSet<String>> = HashMap::new();
        for (zero_idx, line) in source.lines().enumerate() {
            let line_num = zero_idx + 1;
            let trimmed = line.trim();
            if let Some(pos) = trimmed.find("//").or_else(|| trimmed.find('#')) {
                let comment = &trimmed[pos..];
                if comment.contains("tarkik:ignore")
                    || comment.contains("tarkik-ignore")
                    || comment.contains("tarkik:disable")
                {
                    map.entry(line_num).or_default().insert("*".to_string());
                    map.entry(line_num + 1).or_default().insert("*".to_string());
                } else if let Some(allow_start) = comment.find("tarkik:allow(") {
                    let after = &comment[allow_start + "tarkik:allow(".len()..];
                    if let Some(end) = after.find(')') {
                        let rules = &after[..end];
                        for r in rules.split(',') {
                            let rule = r.trim().to_string();
                            if !rule.is_empty() {
                                map.entry(line_num).or_default().insert(rule.clone());
                                map.entry(line_num + 1).or_default().insert(rule);
                            }
                        }
                    }
                }
            }
        }
        Self { suppressed: map }
    }

    /// Checks if a given rule is suppressed at a 1-indexed line.
    pub fn is_suppressed(&self, line: usize, rule_id: &str) -> bool {
        if let Some(rules) = self.suppressed.get(&line) {
            rules.contains("*") || rules.contains(rule_id)
        } else {
            false
        }
    }
}

/// Helper identifying test paths.
fn is_test_path(path: &str) -> bool {
    path.contains("/tests/")
        || path.starts_with("tests/")
        || path.ends_with("_test.rs")
        || path.ends_with("_test.py")
        || path.contains("/test_")
        || path.starts_with("test_")
}

/// AST visitor executing the full 12-rule optimization suite on a single file.
pub struct AstOptimizationVisitor<'a> {
    file_path: &'a str,
    source: &'a [u8],
    recursive_cycle_symbols: &'a HashSet<String>,
    loop_depth: usize,
    test_depth: usize,
    file_is_test: bool,
    current_function: Option<&'a str>,
    current_fn_is_test: bool,
    calls_in_scope: HashMap<&'a str, SmallVec<[Node<'a>; 4]>>,
    suppressions: SuppressionMap,
    suggestions: Vec<OptimizationSuggestion>,
}

impl<'a> AstOptimizationVisitor<'a> {
    /// Initializes a new visitor for the given source file.
    pub fn new(
        file_path: &'a str,
        source: &'a [u8],
        recursive_cycle_symbols: &'a HashSet<String>,
    ) -> Self {
        let suppressions = std::str::from_utf8(source)
            .map(SuppressionMap::from_source)
            .unwrap_or_default();
        let file_is_test = is_test_path(file_path);

        Self {
            file_path,
            source,
            recursive_cycle_symbols,
            loop_depth: 0,
            test_depth: 0,
            file_is_test,
            current_function: None,
            current_fn_is_test: false,
            calls_in_scope: HashMap::new(),
            suppressions,
            suggestions: Vec::new(),
        }
    }

    /// Recursively visits an AST node and its subtrees with single-dispatch matching.
    pub fn visit_node(&mut self, node: Node<'a>) {
        let kind = node.kind();

        // 1. Function boundaries
        let is_function = kind == "function_item" || kind == "function_definition";
        let previous_function = self.current_function;
        let previous_fn_test = self.current_fn_is_test;

        if is_function {
            let mut fn_name_opt = None;
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = node_text(name_node, self.source);
                fn_name_opt = Some(name);
                self.current_function = Some(name);
            }

            // Check if test function
            let mut is_test_fn = fn_name_opt
                .map(|name| name.starts_with("test_") || name.ends_with("_test"))
                .unwrap_or(false);

            if !is_test_fn && kind == "function_item" {
                if let Some(prev) = node.prev_sibling() {
                    if prev.kind() == "attribute_item" {
                        let attr_txt = node_text(prev, self.source);
                        if attr_txt.contains("test") {
                            is_test_fn = true;
                        }
                    }
                }
            }

            self.current_fn_is_test = is_test_fn;
            self.calls_in_scope.clear();
        }

        // 2. Module test boundaries (Rust `mod tests { ... }`)
        let is_mod = kind == "mod_item";
        let is_test_mod = if is_mod {
            if let Some(name_node) = node.child_by_field_name("name") {
                let name = node_text(name_node, self.source);
                name == "tests" || name == "test"
            } else {
                false
            }
        } else {
            false
        };
        if is_test_mod {
            self.test_depth += 1;
        }

        // 3. Loop boundaries
        let is_loop = kind == "for_expression"
            || kind == "while_expression"
            || kind == "loop_expression"
            || kind == "for_statement"
            || kind == "while_statement";
        if is_loop {
            self.loop_depth += 1;
        }

        // 4. Zero-allocation call tracking for repeated calculations
        if kind == "call_expression" || kind == "call" {
            let expr_text = node_text(node, self.source);
            if expr_text.contains('.') && expr_text.len() < 80 {
                self.calls_in_scope.entry(expr_text).or_default().push(node);
            }
        }

        // 5. Evaluate rules with fast single match dispatch
        let is_test_context = self.file_is_test || self.test_depth > 0 || self.current_fn_is_test;
        let cx = RuleContext {
            file_path: self.file_path,
            source: self.source,
            current_function: self.current_function,
            loop_depth: self.loop_depth,
            recursive_cycle_symbols: self.recursive_cycle_symbols,
            is_test_context,
        };

        match kind {
            "call_expression" => {
                check_allocation_in_loop(node, &cx, &mut self.suggestions);
                check_excessive_cloning(node, &cx, &mut self.suggestions);
                check_stack_storage(node, &cx, &mut self.suggestions);
                check_memory_leaks(node, &cx, &mut self.suggestions);
            }
            "call" => {
                // Python calls
                check_allocation_in_loop(node, &cx, &mut self.suggestions);
                check_excessive_cloning(node, &cx, &mut self.suggestions);
            }
            "macro_invocation" => {
                check_allocation_in_loop(node, &cx, &mut self.suggestions);
            }
            "for_expression" | "for_statement" => {
                check_slow_loops(node, &cx, &mut self.suggestions);
            }
            "function_item" => {
                check_excessive_copying(node, &cx, &mut self.suggestions);
                check_slow_functions(node, &cx, &mut self.suggestions);
                check_large_binary(node, &cx, &mut self.suggestions);
            }
            "function_definition" => {
                check_slow_functions(node, &cx, &mut self.suggestions);
            }
            "generic_type" => {
                check_cache_locality(node, &cx, &mut self.suggestions);
                check_excessive_synchronization(node, &cx, &mut self.suggestions);
            }
            "dynamic_type" => {
                check_dynamic_dispatch(node, &cx, &mut self.suggestions);
            }
            _ => {}
        }

        // 6. Walk child nodes
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.visit_node(child);
        }

        // 7. Post-function scope checks
        if is_function {
            let cx = RuleContext {
                file_path: self.file_path,
                source: self.source,
                current_function: self.current_function,
                loop_depth: self.loop_depth,
                recursive_cycle_symbols: self.recursive_cycle_symbols,
                is_test_context,
            };
            check_repeated_calculations(&self.calls_in_scope, &cx, &mut self.suggestions);
            self.current_function = previous_function;
            self.current_fn_is_test = previous_fn_test;
            self.calls_in_scope.clear();
        }

        if is_test_mod {
            self.test_depth = self.test_depth.saturating_sub(1);
        }

        if is_loop {
            self.loop_depth = self.loop_depth.saturating_sub(1);
        }
    }

    /// Consumes the visitor, filters suppressed diagnostics, and returns sorted suggestions.
    pub fn finish(mut self) -> Vec<OptimizationSuggestion> {
        // Discard suggestions on lines with active suppressions
        self.suggestions
            .retain(|s| !self.suppressions.is_suppressed(s.start_line, &s.rule_id));

        self.suggestions.sort_by(|a, b| {
            a.file_path
                .cmp(&b.file_path)
                .then_with(|| a.start_line.cmp(&b.start_line))
                .then_with(|| a.start_col.cmp(&b.start_col))
        });
        self.suggestions
    }
}
