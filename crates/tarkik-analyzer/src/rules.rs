#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Implementation of the 12 Static Code Analysis & Compiler Optimization Rules.

use crate::types::{DiagnosticSeverity, OptimizationCategory, OptimizationSuggestion};
use smallvec::SmallVec;
use std::collections::{HashMap, HashSet};
use tarkik_core::Confidence;
use tree_sitter::Node;

/// Common context passed during AST traversal for rule evaluation.
pub struct RuleContext<'a> {
    /// Relative path of the file being inspected.
    pub file_path: &'a str,
    /// Raw source code bytes.
    pub source: &'a [u8],
    /// Current enclosing function name if inside a function declaration.
    pub current_function: Option<&'a str>,
    /// Current nesting depth of loops (`for`, `while`, `loop`).
    pub loop_depth: usize,
    /// Functions that are involved in recursive cycles according to Tarkik call graph.
    pub recursive_cycle_symbols: &'a HashSet<String>,
    /// Whether the current AST location is inside a test function, module, or test file.
    pub is_test_context: bool,
}

/// Helper extracting text slice from a tree-sitter Node.
pub fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("")
}

/// Helper extracting clean snippet string with line bounds.
fn make_snippet(node: Node<'_>, source: &[u8]) -> Option<String> {
    let raw = node.utf8_text(source).ok()?;
    let trimmed = raw.trim();
    if trimmed.len() > 120 {
        Some(format!("{}...", &trimmed[..117]))
    } else {
        Some(trimmed.to_string())
    }
}

/// Helper creating an optimization suggestion from a node.
fn make_suggestion(
    rule_id: &str,
    category: OptimizationCategory,
    severity: DiagnosticSeverity,
    node: Node<'_>,
    cx: &RuleContext<'_>,
    message: &str,
    recommended_fix: &str,
) -> OptimizationSuggestion {
    let start = node.start_position();
    let end = node.end_position();

    OptimizationSuggestion {
        rule_id: rule_id.to_string(),
        category,
        severity,
        file_path: cx.file_path.to_string(),
        start_line: start.row + 1,
        start_col: start.column + 1,
        end_line: end.row + 1,
        end_col: end.column + 1,
        enclosing_symbol: cx.current_function.map(str::to_string),
        message: message.to_string(),
        recommended_fix: recommended_fix.to_string(),
        confidence: Confidence::Confirmed,
        snippet: make_snippet(node, cx.source),
        is_test: cx.is_test_context,
    }
}

/// Rule 1: Detects unnecessary buffer allocation inside tight loops.
pub fn check_allocation_in_loop(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if cx.loop_depth == 0 {
        return;
    }

    let kind = node.kind();
    if kind == "call_expression" {
        if let Some(func_node) = node.child_by_field_name("function") {
            let func_name = node_text(func_node, cx.source);
            if func_name == "Vec::new"
                || func_name == "String::new"
                || func_name == "HashMap::new"
                || func_name == "HashSet::new"
            {
                out.push(make_suggestion(
                    "OPT001-ALLOC-IN-LOOP",
                    OptimizationCategory::MemoryAllocation,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    &format!("Repeated heap allocation via `{func_name}()` inside loop body."),
                    "Hoist allocation outside the loop and call `.clear()` before each iteration to reuse existing buffer capacity.",
                ));
            }
        }
    } else if kind == "call" {
        // Python calls
        if let Some(func_node) = node.child_by_field_name("function") {
            let func_name = node_text(func_node, cx.source);
            if func_name == "list"
                || func_name == "dict"
                || func_name == "set"
                || func_name == "bytearray"
            {
                out.push(make_suggestion(
                    "OPT001-ALLOC-IN-LOOP",
                    OptimizationCategory::MemoryAllocation,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    &format!("Repeated heap allocation via `{func_name}()` inside loop body."),
                    "Hoist collection allocation outside the loop and reuse buffer capacity.",
                ));
            }
        }
    } else if kind == "macro_invocation" {
        if let Some(macro_name_node) = node.child(0) {
            let m_name = node_text(macro_name_node, cx.source);
            if m_name == "vec" {
                out.push(make_suggestion(
                    "OPT001-MACRO-ALLOC-IN-LOOP",
                    OptimizationCategory::MemoryAllocation,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    "Repeated `vec![...]` allocation inside loop body.",
                    "Allocate a reusable vector outside the loop and clear/extend it to eliminate continuous allocator pressure.",
                ));
            }
        }
    }
}

/// Rule 2: Detects excessive cloning where borrowing or Cow can be used.
pub fn check_excessive_cloning(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    let kind = node.kind();
    if kind == "call_expression" {
        if let Some(func_node) = node.child_by_field_name("function") {
            if func_node.kind() == "field_expression" {
                if let Some(field_node) = func_node.child_by_field_name("field") {
                    if node_text(field_node, cx.source) == "clone" {
                        // Check if argument is empty (typical .clone() call)
                        if let Some(args_node) = node.child_by_field_name("arguments") {
                            if args_node.named_child_count() == 0 {
                                out.push(make_suggestion(
                                    "OPT002-EXCESSIVE-CLONING",
                                    OptimizationCategory::ExcessiveCloning,
                                    DiagnosticSeverity::Suggestion,
                                    node,
                                    cx,
                                    "Explicit `.clone()` call creates an independent heap copy.",
                                    "Prefer borrowing `&T` or wrapping with `std::borrow::Cow<'a, T>` if mutation is rare.",
                                ));
                            }
                        }
                    }
                }
            }
        }
    } else if kind == "call" {
        // Python calls: .copy() or copy.deepcopy()
        if let Some(func_node) = node.child_by_field_name("function") {
            let func_name = node_text(func_node, cx.source);
            if func_name.ends_with(".copy")
                || func_name == "copy.deepcopy"
                || func_name == "copy.copy"
            {
                out.push(make_suggestion(
                    "OPT002-EXCESSIVE-CLONING",
                    OptimizationCategory::ExcessiveCloning,
                    DiagnosticSeverity::Suggestion,
                    node,
                    cx,
                    &format!("Call `{func_name}()` creates an independent copy."),
                    "Evaluate if views or slices can be used without full duplication.",
                ));
            }
        }
    }
}

/// Rule 3: Detects unnecessary heap allocation that could fit on the stack or SmallVec.
pub fn check_stack_storage(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "call_expression" {
        if let Some(func_node) = node.child_by_field_name("function") {
            let func_name = node_text(func_node, cx.source);
            if func_name == "Box::new" {
                // If boxing a small integer, boolean, or unit
                if let Some(args) = node.child_by_field_name("arguments") {
                    if args.named_child_count() == 1 {
                        let arg = args.named_child(0).unwrap();
                        let arg_txt = node_text(arg, cx.source);
                        if arg.kind() == "integer_literal"
                            || arg.kind() == "boolean_literal"
                            || arg.kind() == "string_literal"
                            || arg_txt == "true"
                            || arg_txt == "false"
                        {
                            out.push(make_suggestion(
                                "OPT003-UNNECESSARY-HEAP",
                                OptimizationCategory::HeapAllocation,
                                DiagnosticSeverity::Suggestion,
                                node,
                                cx,
                                &format!("Heap boxing of primitive value `{arg_txt}` via `Box::new`."),
                                "Keep primitive types on the stack or pass by value directly (primitives implement Copy).",
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// Rule 4: Detects indexed loops like `for i in 0..v.len()` or `for i in range(len(v))` causing bounds checking.
pub fn check_slow_loops(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    let kind = node.kind();
    if kind == "for_expression" {
        if let Some(value_node) = node.child_by_field_name("value") {
            if value_node.kind() == "range_expression" {
                let range_txt = node_text(value_node, cx.source);
                if range_txt.contains(".len()") {
                    out.push(make_suggestion(
                        "OPT004-INDEXED-LOOP",
                        OptimizationCategory::SlowLoops,
                        DiagnosticSeverity::Suggestion,
                        node,
                        cx,
                        "Indexed loop over `0..collection.len()` incurs boundary checks on every access.",
                        "Use idiomatic iterators `for item in &collection` or `.iter().enumerate()` to eliminate bounds checking and enable autovectorization.",
                    ));
                }
            }
        }
    } else if kind == "for_statement" {
        // Python: for i in range(len(x)):
        let iter_txt = node
            .child_by_field_name("right")
            .map(|n| node_text(n, cx.source))
            .unwrap_or_else(|| node_text(node, cx.source));
        if iter_txt.contains("range(len(") {
            out.push(make_suggestion(
                "OPT004-INDEXED-LOOP",
                OptimizationCategory::SlowLoops,
                DiagnosticSeverity::Suggestion,
                node,
                cx,
                "Indexed loop over `range(len(...))` incurs boundary lookups on every access.",
                "Use idiomatic iterators `for item in collection:` or `for i, item in enumerate(collection):`.",
            ));
        }
    }
}

/// Rule 5: Detects repeated calculations or function calls within the same block.
pub fn check_repeated_calculations<'a>(
    calls_in_scope: &HashMap<&'a str, SmallVec<[Node<'a>; 4]>>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    for (&expr, nodes) in calls_in_scope {
        // Only inspect pure-like accessor calls occurring 3 or more times
        if nodes.len() >= 3
            && (expr.ends_with(".to_lowercase()")
                || expr.ends_with(".to_uppercase()")
                || expr.ends_with(".trim()")
                || expr.ends_with(".strip()")
                || expr.ends_with(".lower()")
                || expr.ends_with(".upper()"))
        {
            let first_node = nodes[0];
            out.push(make_suggestion(
                "OPT005-REPEATED-CALC",
                OptimizationCategory::RepeatedCalculations,
                DiagnosticSeverity::Suggestion,
                first_node,
                cx,
                &format!("Expression `{expr}` is calculated {} times within the same function scope.", nodes.len()),
                "Hoist repeated calculations into a local binding `let cached = ...` to avoid redundant compute.",
            ));
        }
    }
}

/// Rule 6: Detects excessive copying in function parameters (e.g. passing String by value instead of &str).
pub fn check_excessive_copying(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "function_item" {
        if let Some(params_node) = node.child_by_field_name("parameters") {
            let mut cursor = params_node.walk();
            for param in params_node.named_children(&mut cursor) {
                if param.kind() == "parameter" {
                    if let Some(type_node) = param.child_by_field_name("type") {
                        let type_str = node_text(type_node, cx.source).trim();
                        if type_str == "String" {
                            out.push(make_suggestion(
                                "OPT006-PASS-BY-VALUE-STRING",
                                OptimizationCategory::ExcessiveCopying,
                                DiagnosticSeverity::Suggestion,
                                param,
                                cx,
                                "Function parameter takes owned `String` by value.",
                                "Replace `String` with string slice `&str` unless the function requires ownership transfer.",
                            ));
                        } else if type_str.starts_with("Vec<") {
                            let inner = type_str
                                .strip_prefix("Vec<")
                                .and_then(|s| s.strip_suffix('>'))
                                .unwrap_or("T");
                            out.push(make_suggestion(
                                "OPT006-PASS-BY-VALUE-VEC",
                                OptimizationCategory::ExcessiveCopying,
                                DiagnosticSeverity::Suggestion,
                                param,
                                cx,
                                &format!("Function parameter takes owned `Vec<{inner}>` by value."),
                                &format!("Replace `Vec<{inner}>` with borrowed slice `&[{inner}]` to avoid caller cloning/allocation."),
                            ));
                        }
                    }
                }
            }
        }
    }
}

/// Rule 7: Detects poor cache locality and deep pointer indirection (e.g. `Box<Box<T>>` or linked structures).
pub fn check_cache_locality(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "generic_type" {
        let type_txt = node_text(node, cx.source);
        if type_txt.contains("Box<Box<") || type_txt.contains("Arc<Mutex<Box<") {
            out.push(make_suggestion(
                "OPT007-POINTER-INDIRECTION",
                OptimizationCategory::CacheLocality,
                DiagnosticSeverity::Warning,
                node,
                cx,
                &format!("Nested pointer indirection `{type_txt}` degrades CPU cache line efficiency."),
                "Flatten nested pointer indirection into contiguous memory layouts or index-based arena storage.",
            ));
        }
    }
}

/// Rule 8: Detects unnecessary dynamic dispatch (`Box<dyn Trait>` / `&dyn Trait`).
pub fn check_dynamic_dispatch(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "dynamic_type" {
        let dyn_txt = node_text(node, cx.source);
        out.push(make_suggestion(
            "OPT008-DYNAMIC-DISPATCH",
            OptimizationCategory::DynamicDispatch,
            DiagnosticSeverity::Suggestion,
            node,
            cx,
            &format!("Dynamic dispatch via `{dyn_txt}` prevents compiler inlining and devirtualization."),
            "Consider static dispatch via generic parameters (`T: Trait`) or `impl Trait` for zero-cost abstractions.",
        ));
    }
}

/// Rule 9: Detects excessive synchronization (e.g. Mutex on read-heavy or nested locks).
pub fn check_excessive_synchronization(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "generic_type" {
        let txt = node_text(node, cx.source);
        if txt.starts_with("Mutex<") || txt.starts_with("std::sync::Mutex<") {
            out.push(make_suggestion(
                "OPT009-MUTEX-CONTENTION",
                OptimizationCategory::Synchronization,
                DiagnosticSeverity::Suggestion,
                node,
                cx,
                "Exclusive `Mutex` blocks concurrent readers.",
                "Consider `parking_lot::RwLock` or `arc_swap::ArcSwap` if reads outnumber writes to eliminate lock contention.",
            ));
        }
    }
}

/// Rule 10: Detects potential memory leaks (e.g. `Box::leak` or `std::mem::forget`).
pub fn check_memory_leaks(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "call_expression" {
        if let Some(func_node) = node.child_by_field_name("function") {
            let func_name = node_text(func_node, cx.source);
            if func_name == "Box::leak" || func_name.ends_with("::leak") {
                out.push(make_suggestion(
                    "OPT010-EXPLICIT-LEAK",
                    OptimizationCategory::MemoryLeaks,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    "Explicit memory leak via `Box::leak`.",
                    "Ensure leaked references are bounded or investigate scoped arenas/lifetimes to prevent unbounded process growth.",
                ));
            } else if func_name == "std::mem::forget" || func_name == "mem::forget" {
                out.push(make_suggestion(
                    "OPT010-MEM-FORGET",
                    OptimizationCategory::MemoryLeaks,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    "`std::mem::forget` suppresses destructor execution, risking resource leaks.",
                    "Verify resource ownership and prefer `ManuallyDrop` or explicit teardown instead of raw `forget`.",
                ));
            }
        }
    }
}

/// Rule 11: Detects slow functions with high nesting or recursive call chains.
pub fn check_slow_functions(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    let kind = node.kind();
    if kind == "function_item" || kind == "function_definition" {
        if let Some(name_node) = node.child_by_field_name("name") {
            let fn_name = node_text(name_node, cx.source);
            if cx.recursive_cycle_symbols.contains(fn_name) {
                out.push(make_suggestion(
                    "OPT011-RECURSIVE-CYCLE",
                    OptimizationCategory::SlowFunctions,
                    DiagnosticSeverity::Warning,
                    node,
                    cx,
                    &format!("Function `{fn_name}` is involved in a strongly connected recursive cycle."),
                    "Profile call stack with `perf` / `cargo flamegraph` and consider tail-call or iterative stack transformations.",
                ));
            }

            // Inspect line count of function
            let start = node.start_position().row;
            let end = node.end_position().row;
            let line_count = end.saturating_sub(start);
            if line_count > 200 {
                out.push(make_suggestion(
                    "OPT011-HIGH-COMPLEXITY",
                    OptimizationCategory::SlowFunctions,
                    DiagnosticSeverity::Suggestion,
                    node,
                    cx,
                    &format!("Monolithic function `{fn_name}` spans {line_count} lines."),
                    "Decompose into smaller, cohesive helper functions to improve instruction cache locality and compiler optimization.",
                ));
            }
        }
    }
}

/// Rule 12: Detects large binary codegen patterns (e.g. heavily generic functions without inline control).
pub fn check_large_binary(
    node: Node<'_>,
    cx: &RuleContext<'_>,
    out: &mut Vec<OptimizationSuggestion>,
) {
    if node.kind() == "function_item" {
        if let Some(type_params) = node.child_by_field_name("type_parameters") {
            // Count generic type parameters
            let count = type_params.named_child_count();
            if count >= 3 {
                if let Some(name_node) = node.child_by_field_name("name") {
                    let fn_name = node_text(name_node, cx.source);
                    out.push(make_suggestion(
                        "OPT012-MONOMORPHIZATION",
                        OptimizationCategory::CodeGeneration,
                        DiagnosticSeverity::Suggestion,
                        node,
                        cx,
                        &format!("Function `{fn_name}` has {count} generic type parameters, causing extensive monomorphization bloat."),
                        "Factor non-generic logic into an internal helper function or apply `#[inline(never)]` to cold paths to reduce binary size.",
                    ));
                }
            }
        }
    }
}
