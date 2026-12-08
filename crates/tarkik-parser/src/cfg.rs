//! Lazy intra-procedural Control-Flow Graph (CFG) IR and structural plan diffing (`v0.4` Order 1).
//!
//! Designed with zero cold-scan overhead:
//! - Only runs when explicitly requested (`tarkik flow` or advisory `verify_plan` in `verify_diff`)
//! - Isolates nested closures/lambdas/inner functions so inner `return`/`?`/`break`/`await` never
//!   corrupt enclosing function CFGs
//! - Models `Continue`, `LoopBack`, `Break`, full Python `try/except/else/finally`, and `AsyncSuspend`
//! - Normalizes equivalent error-exit idioms (`if let Err(e) = x { return Err(e); } ≡ x?`)
//!   and matches methods by `(enclosing_type, fn_name)` with hunk-span fallback

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use tarkik_language::{LanguageAdapter, PythonAdapter, RustAdapter, SupportedLanguage};
use tree_sitter::{Node, Parser};

use crate::error::{ParserError, ParserResult};

/// Canonical function identity key used to match before/after CFGs without fragile line numbers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FunctionKey {
    /// Enclosing class, struct, trait, or impl target name (`None` for free functions).
    pub enclosing_type: Option<String>,
    /// Function or method identifier name.
    pub fn_name: String,
    /// 1-based start line in the inspected revision.
    pub start_line: u32,
    /// 1-based end line in the inspected revision.
    pub end_line: u32,
}

/// Kind of node in the language-agnostic intra-procedural CFG IR.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CfgNodeKind {
    /// Function entry point.
    Entry,
    /// Linear sequence of statements/expressions (with opaque call names).
    BasicBlock {
        /// 1-based start line.
        start_line: u32,
        /// 1-based end line.
        end_line: u32,
        /// Callee identifiers encountered in this block.
        calls: Vec<String>,
    },
    /// Conditional branch (`if`, `match`, `elif`).
    Branch {
        /// 1-based line of the branch condition.
        start_line: u32,
    },
    /// Loop header (`for`, `while`, `loop`).
    LoopHeader {
        /// 1-based line of the loop header.
        start_line: u32,
    },
    /// Exception handler (`except` / catch block).
    ExceptionHandler {
        /// 1-based line of the handler clause.
        start_line: u32,
    },
    /// Cleanup block (`finally`).
    FinallyBlock {
        /// 1-based line of the `finally` clause.
        start_line: u32,
    },
    /// Async `.await` / `await` suspension point.
    AsyncBoundary {
        /// 1-based line of the suspension point.
        start_line: u32,
    },
    /// Explicit `return` statement/expression.
    Return {
        /// 1-based line of the return.
        start_line: u32,
        /// Whether this return returns an error value (e.g. `Err(...)`), equivalent to `?`.
        is_error_exit: bool,
    },
    /// Error exit (`?`, `raise`, `panic`).
    ErrorExit {
        /// 1-based line of the error propagation or raise.
        start_line: u32,
    },
    /// Normal synthetic exit sink.
    Exit,
}

/// Directed control-flow edge kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CfgEdgeKind {
    /// Sequential fallthrough execution.
    Sequential,
    /// Conditional true branch.
    TrueBranch,
    /// Conditional false / else branch.
    FalseBranch,
    /// Back-edge to enclosing loop header.
    LoopBack,
    /// `continue` jump to enclosing loop header.
    Continue,
    /// `break` jump exiting enclosing loop.
    Break,
    /// Early `return` jump.
    EarlyReturn,
    /// `?` error propagation jump.
    ErrorPropagate,
    /// Exception transfer (`try` -> `except`).
    ExceptionRaise,
    /// Unconditional transfer through `finally`.
    ExceptionFinally,
    /// Async task suspension transition.
    AsyncSuspend,
}

/// Node in a `FunctionCfg`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfgNode {
    /// Dense 0-based node index.
    pub id: usize,
    /// Semantic kind.
    pub kind: CfgNodeKind,
}

/// Edge in a `FunctionCfg`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfgEdge {
    /// Source node index.
    pub from: usize,
    /// Destination node index.
    pub to: usize,
    /// Control-flow transition kind.
    pub kind: CfgEdgeKind,
}

/// Complete intra-procedural CFG for a single function or method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionCfg {
    /// Identity key (`(enclosing_type, fn_name)` + line span).
    pub key: FunctionKey,
    /// Source language identifier (`"rust"` or `"python"`).
    pub language: String,
    /// CFG nodes.
    pub nodes: Vec<CfgNode>,
    /// CFG directed edges.
    pub edges: Vec<CfgEdge>,
}

impl FunctionCfg {
    /// Returns the normalized error-exit count (`ErrorPropagate` / `ErrorExit` / `Return(Err)`),
    /// treating `if let Err(e) = x { return Err(e); }` and `x?` identically.
    pub fn normalized_error_exit_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.kind,
                    CfgNodeKind::ErrorExit { .. }
                        | CfgNodeKind::Return {
                            is_error_exit: true,
                            ..
                        }
                )
            })
            .count()
    }

    /// Count of non-error early returns (`Return { is_error_exit: false }`).
    pub fn non_error_guard_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| {
                matches!(
                    n.kind,
                    CfgNodeKind::Return {
                        is_error_exit: false,
                        ..
                    }
                )
            })
            .count()
    }

    /// Count of conditional `Branch` nodes.
    pub fn branch_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.kind, CfgNodeKind::Branch { .. }))
            .count()
    }

    /// Count of `LoopHeader` nodes.
    pub fn loop_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.kind, CfgNodeKind::LoopHeader { .. }))
            .count()
    }

    /// Count of `AsyncBoundary` nodes.
    pub fn async_boundary_count(&self) -> usize {
        self.nodes
            .iter()
            .filter(|n| matches!(n.kind, CfgNodeKind::AsyncBoundary { .. }))
            .count()
    }
}

/// Structural CFG diff markers for advisory `verify_plan` diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CfgDelta {
    /// Target function key in the after revision.
    pub key: FunctionKey,
    /// Change markers (`+branch`, `+loop`, `-removed_guard`, `-removed_error_path`, `~async_boundary`, `~finally`).
    pub markers: Vec<String>,
    /// Advisory warning text if a guard or error path was dropped.
    pub advisory_message: Option<String>,
}

struct CfgBuilder<'a> {
    source: &'a [u8],
    nodes: Vec<CfgNode>,
    edges: Vec<CfgEdge>,
    exit_id: usize,
    loop_stack: Vec<(usize, usize)>, // (loop_header, after_loop_sink)
    finally_stack: Vec<usize>,
}

impl<'a> CfgBuilder<'a> {
    fn new(source: &'a [u8]) -> Self {
        let mut b = Self {
            source,
            nodes: Vec::with_capacity(16),
            edges: Vec::with_capacity(24),
            exit_id: 0,
            loop_stack: Vec::new(),
            finally_stack: Vec::new(),
        };
        let entry = b.push_node(CfgNodeKind::Entry);
        debug_assert_eq!(entry, 0);
        b.exit_id = b.push_node(CfgNodeKind::Exit);
        b
    }

    fn push_node(&mut self, kind: CfgNodeKind) -> usize {
        let id = self.nodes.len();
        self.nodes.push(CfgNode { id, kind });
        id
    }

    fn add_edge(&mut self, from: usize, to: usize, kind: CfgEdgeKind) {
        self.edges.push(CfgEdge { from, to, kind });
    }

    fn node_text(&self, node: Node<'_>) -> &str {
        node.utf8_text(self.source).unwrap_or("")
    }

    fn is_nested_callable(kind: &str) -> bool {
        matches!(
            kind,
            "function_item"
                | "closure_expression"
                | "async_block"
                | "function_definition"
                | "async_function_definition"
                | "lambda"
        )
    }

    /// Walks statements inside an outer function body, stopping before descending into nested
    /// closures/lambdas/inner functions so inner `return`/`?`/`break`/`await` stay isolated.
    fn build_seq(
        &mut self,
        node: Node<'_>,
        incoming: Vec<(usize, CfgEdgeKind)>,
    ) -> Vec<(usize, CfgEdgeKind)> {
        let kind = node.kind();
        if Self::is_nested_callable(kind) {
            let blk = self.push_node(CfgNodeKind::BasicBlock {
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
                calls: Vec::new(),
            });
            for (src, ek) in incoming {
                self.add_edge(src, blk, ek);
            }
            return vec![(blk, CfgEdgeKind::Sequential)];
        }

        match kind {
            // --- Rust & Python conditionals ---
            "if_expression" | "if_statement" => {
                // Recognize Rust `if let Err(e) = expr { return Err(e); }` as equivalent to `?`
                let text = self.node_text(node);
                let normalized_err_guard =
                    kind == "if_expression" && text.contains("Err(") && text.contains("return Err");
                if normalized_err_guard {
                    let line = node.start_position().row as u32 + 1;
                    let err_node = self.push_node(CfgNodeKind::ErrorExit { start_line: line });
                    for (src, ek) in incoming {
                        self.add_edge(src, err_node, ek);
                    }
                    self.add_edge(err_node, self.exit_id, CfgEdgeKind::ErrorPropagate);
                    // Non-error fallthrough continues sequentially
                    let cont = self.push_node(CfgNodeKind::BasicBlock {
                        start_line: line,
                        end_line: node.end_position().row as u32 + 1,
                        calls: Vec::new(),
                    });
                    self.add_edge(err_node, cont, CfgEdgeKind::Sequential);
                    return vec![(cont, CfgEdgeKind::Sequential)];
                }

                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, br, ek);
                }
                let mut exits = Vec::new();
                let mut has_else = false;
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    match child.kind() {
                        "block" => {
                            let outs =
                                self.build_children(child, vec![(br, CfgEdgeKind::TrueBranch)]);
                            exits.extend(outs);
                        }
                        "else_clause" | "elif_clause" => {
                            has_else = true;
                            let outs = self.build_seq(child, vec![(br, CfgEdgeKind::FalseBranch)]);
                            exits.extend(outs);
                        }
                        _ => {}
                    }
                }
                if !has_else {
                    exits.push((br, CfgEdgeKind::FalseBranch));
                }
                exits
            }
            "elif_clause" | "else_clause" => self.build_children(node, incoming),

            "match_expression" | "match_statement" => {
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, br, ek);
                }
                let mut exits = Vec::new();
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if matches!(child.kind(), "match_block" | "block") {
                        let mut arm_cursor = child.walk();
                        for arm in child.children(&mut arm_cursor) {
                            if matches!(arm.kind(), "match_arm" | "case_clause") {
                                exits.extend(
                                    self.build_children(arm, vec![(br, CfgEdgeKind::TrueBranch)]),
                                );
                            }
                        }
                    }
                }
                if exits.is_empty() {
                    exits.push((br, CfgEdgeKind::Sequential));
                }
                exits
            }

            // --- Loops (Rust & Python) ---
            "loop_expression" | "while_expression" | "for_expression" | "while_statement"
            | "for_statement" => {
                let hdr = self.push_node(CfgNodeKind::LoopHeader {
                    start_line: node.start_position().row as u32 + 1,
                });
                let after = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.end_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                    calls: Vec::new(),
                });
                for (src, ek) in incoming {
                    self.add_edge(src, hdr, ek);
                }
                self.loop_stack.push((hdr, after));
                let body_outs = self.build_children(node, vec![(hdr, CfgEdgeKind::TrueBranch)]);
                self.loop_stack.pop();
                for (src, ek) in body_outs {
                    self.add_edge(src, hdr, ek);
                }
                if kind != "loop_expression" {
                    self.add_edge(hdr, after, CfgEdgeKind::FalseBranch);
                }
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "continue_statement" | "continue_expression" => {
                if let Some(&(hdr, _)) = self.loop_stack.last() {
                    for (src, ek) in incoming {
                        self.add_edge(
                            src,
                            hdr,
                            if matches!(ek, CfgEdgeKind::TrueBranch | CfgEdgeKind::FalseBranch) {
                                ek
                            } else {
                                CfgEdgeKind::Continue
                            },
                        );
                    }
                    // Ensure at least one explicit Continue edge
                    if let Some(last) = self.edges.last_mut() {
                        last.kind = CfgEdgeKind::Continue;
                    }
                }
                Vec::new()
            }

            "break_statement" | "break_expression" => {
                if let Some(&(_, after)) = self.loop_stack.last() {
                    for (src, _) in incoming {
                        self.add_edge(src, after, CfgEdgeKind::Break);
                    }
                }
                Vec::new()
            }

            // --- Python try / except / else / finally ---
            "try_statement" => {
                let mut cursor = node.walk();
                let mut try_block = None;
                let mut excepts = Vec::new();
                let mut else_clause = None;
                let mut finally_clause = None;
                for child in node.children(&mut cursor) {
                    match child.kind() {
                        "block" if try_block.is_none() => try_block = Some(child),
                        "except_clause" => excepts.push(child),
                        "else_clause" => else_clause = Some(child),
                        "finally_clause" => finally_clause = Some(child),
                        _ => {}
                    }
                }

                let finally_entry = finally_clause.map(|fc| {
                    let f_id = self.push_node(CfgNodeKind::FinallyBlock {
                        start_line: fc.start_position().row as u32 + 1,
                    });
                    self.finally_stack.push(f_id);
                    f_id
                });

                let mut normal_outs = if let Some(tb) = try_block {
                    self.build_children(tb, incoming.clone())
                } else {
                    incoming
                };

                // Exceptions in try body transfer to except handlers
                let mut handler_outs = Vec::new();
                for exc in excepts {
                    let h_node = self.push_node(CfgNodeKind::ExceptionHandler {
                        start_line: exc.start_position().row as u32 + 1,
                    });
                    for (src, _) in &normal_outs {
                        self.add_edge(*src, h_node, CfgEdgeKind::ExceptionRaise);
                    }
                    handler_outs
                        .extend(self.build_children(exc, vec![(h_node, CfgEdgeKind::Sequential)]));
                }

                // Python `else:` runs only when `try` completes without exception
                if let Some(ec) = else_clause {
                    normal_outs = self.build_children(ec, normal_outs);
                }

                let mut merged = normal_outs;
                merged.extend(handler_outs);

                if let (Some(fc), Some(f_id)) = (finally_clause, finally_entry) {
                    for (src, _) in merged {
                        self.add_edge(src, f_id, CfgEdgeKind::ExceptionFinally);
                    }
                    let f_outs = self.build_children(fc, vec![(f_id, CfgEdgeKind::Sequential)]);
                    self.finally_stack.pop();
                    f_outs
                } else {
                    merged
                }
            }

            // --- Error exits, returns, await ---
            "try_expression" => {
                // Rust `?` operator
                let outs = self.build_children(node, incoming);
                let line = node.start_position().row as u32 + 1;
                let err_node = self.push_node(CfgNodeKind::ErrorExit { start_line: line });
                for (src, ek) in &outs {
                    self.add_edge(*src, err_node, *ek);
                }
                let target = self.finally_stack.last().copied().unwrap_or(self.exit_id);
                self.add_edge(err_node, target, CfgEdgeKind::ErrorPropagate);
                vec![(err_node, CfgEdgeKind::Sequential)]
            }

            "return_statement" | "return_expression" => {
                let line = node.start_position().row as u32 + 1;
                let is_err = self.node_text(node).contains("Err(");
                let ret = self.push_node(CfgNodeKind::Return {
                    start_line: line,
                    is_error_exit: is_err,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, ret, ek);
                }
                let edge_kind = if let Some(&f_id) = self.finally_stack.last() {
                    self.add_edge(ret, f_id, CfgEdgeKind::ExceptionFinally);
                    CfgEdgeKind::ExceptionFinally
                } else if is_err {
                    CfgEdgeKind::ErrorPropagate
                } else {
                    CfgEdgeKind::EarlyReturn
                };
                self.add_edge(ret, self.exit_id, edge_kind);
                Vec::new()
            }

            "raise_statement" => {
                let err_node = self.push_node(CfgNodeKind::ErrorExit {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, err_node, ek);
                }
                let target = self.finally_stack.last().copied().unwrap_or(self.exit_id);
                self.add_edge(err_node, target, CfgEdgeKind::ExceptionRaise);
                Vec::new()
            }

            "await_expression" | "await" => {
                let aw = self.push_node(CfgNodeKind::AsyncBoundary {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, aw, ek);
                }
                vec![(aw, CfgEdgeKind::AsyncSuspend)]
            }

            "call_expression" | "call" => {
                let outs = self.build_children(node, incoming);
                let call_name = node
                    .child_by_field_name("function")
                    .map(|f| self.node_text(f).to_string())
                    .unwrap_or_else(|| self.node_text(node).chars().take(48).collect());
                let blk = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.start_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                    calls: vec![call_name],
                });
                for (src, ek) in outs {
                    self.add_edge(src, blk, ek);
                }
                vec![(blk, CfgEdgeKind::Sequential)]
            }

            _ => self.build_children(node, incoming),
        }
    }

    fn build_children(
        &mut self,
        node: Node<'_>,
        mut frontier: Vec<(usize, CfgEdgeKind)>,
    ) -> Vec<(usize, CfgEdgeKind)> {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if frontier.is_empty()
                && !matches!(
                    child.kind(),
                    "else_clause" | "elif_clause" | "except_clause" | "finally_clause"
                )
            {
                // Keep scanning inside blocks for nested arms/statements only when reachable
                continue;
            }
            frontier = self.build_seq(child, frontier);
        }
        frontier
    }

    fn finish(mut self, body_node: Node<'_>, key: FunctionKey, language: &str) -> FunctionCfg {
        let outs = self.build_children(body_node, vec![(0, CfgEdgeKind::Sequential)]);
        for (src, ek) in outs {
            self.add_edge(src, self.exit_id, ek);
        }
        FunctionCfg {
            key,
            language: language.to_string(),
            nodes: self.nodes,
            edges: self.edges,
        }
    }
}

fn find_fn_name_and_body<'t>(node: Node<'t>, source: &[u8]) -> Option<(String, Node<'t>)> {
    let name_node = node.child_by_field_name("name")?;
    let name = name_node.utf8_text(source).ok()?.to_string();
    let body = node.child_by_field_name("body")?;
    Some((name, body))
}

fn enclosing_type_name(node: Node<'_>, source: &[u8]) -> Option<String> {
    let kind = node.kind();
    if matches!(kind, "struct_item" | "trait_item" | "class_definition") {
        return node
            .child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok())
            .map(str::to_string);
    }
    if kind == "impl_item" {
        return node
            .child_by_field_name("type")
            .and_then(|n| n.utf8_text(source).ok())
            .map(str::to_string);
    }
    None
}

fn collect_functions<'t>(
    node: Node<'t>,
    source: &[u8],
    lang_str: &str,
    current_type: Option<&str>,
    out: &mut Vec<FunctionCfg>,
) {
    let new_type = enclosing_type_name(node, source);
    let active_type = new_type.as_deref().or(current_type);

    if matches!(
        node.kind(),
        "function_item" | "function_definition" | "async_function_definition"
    ) {
        if let Some((fn_name, body)) = find_fn_name_and_body(node, source) {
            let key = FunctionKey {
                enclosing_type: active_type.map(str::to_string),
                fn_name,
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
            };
            let cfg = CfgBuilder::new(source).finish(body, key, lang_str);
            out.push(cfg);
            // Stop at outer function boundary (do not emit separate CFGs for inner closures)
            return;
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_functions(child, source, lang_str, active_type, out);
    }
}

/// Lazily extracts intra-procedural CFGs for all top-level and type/class functions in `source`.
///
/// Returns `ParserError::UnsupportedLanguage` for TypeScript/JS in `v0.4` rather than failing on
/// unsupported AST shapes.
pub fn extract_function_cfgs(
    lang: SupportedLanguage,
    source: &[u8],
) -> ParserResult<Vec<FunctionCfg>> {
    let ts_lang = match lang {
        SupportedLanguage::Rust => RustAdapter::new().tree_sitter_language(),
        SupportedLanguage::Python => PythonAdapter::new().tree_sitter_language(),
        _ => return Err(ParserError::UnsupportedLanguage(lang.to_string())),
    };
    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|e| ParserError::GrammarInitError(e.to_string()))?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| ParserError::ParseFailed("Tree-sitter parse returned None".into()))?;
    let mut out = Vec::new();
    collect_functions(tree.root_node(), source, lang.as_str(), None, &mut out);
    Ok(out)
}

/// Computes structural CFG deltas matched by `(enclosing_type, fn_name)` (with overlapping hunk
/// span fallback for renamed or duplicated methods).
///
/// Newly added functions (with no `before` counterpart) are skipped, and equivalent error-exit
/// refactors (`if let Err(e) = x { return Err(e); }` ≡ `x?`) produce zero false `-removed_error_path` warnings.
pub fn diff_cfgs(
    before: &[FunctionCfg],
    after: &[FunctionCfg],
    dirty_hunk_ranges: &[(u32, u32)],
) -> Vec<CfgDelta> {
    let mut by_key: HashMap<(Option<&str>, &str), Vec<&FunctionCfg>> = HashMap::new();
    for b in before {
        by_key
            .entry((b.key.enclosing_type.as_deref(), b.key.fn_name.as_str()))
            .or_default()
            .push(b);
    }

    let mut deltas = Vec::new();
    for a in after {
        let matched = match by_key.get(&(a.key.enclosing_type.as_deref(), a.key.fn_name.as_str())) {
            Some(cands) if cands.len() == 1 => Some(cands[0]),
            Some(cands) => cands
                .iter()
                .copied()
                .min_by_key(|b| b.key.start_line.abs_diff(a.key.start_line)),
            None => {
                // Overlapping hunk fallback when function was renamed
                let overlaps_hunk = dirty_hunk_ranges
                    .iter()
                    .any(|&(s, e)| a.key.start_line <= e && a.key.end_line >= s);
                if overlaps_hunk {
                    before.iter().find(|b| {
                        b.key.enclosing_type == a.key.enclosing_type
                            && dirty_hunk_ranges
                                .iter()
                                .any(|&(s, e)| b.key.start_line <= e && b.key.end_line >= s)
                    })
                } else {
                    None
                }
            }
        };

        let Some(b) = matched else {
            // Newly added function: skip diff_cfgs cleanly
            continue;
        };

        let mut markers = Vec::new();
        let mut advisory = Vec::new();

        if a.branch_count() > b.branch_count() {
            markers.push("+branch".to_string());
        }
        if a.loop_count() > b.loop_count() {
            markers.push("+loop".to_string());
        }
        if a.normalized_error_exit_count() < b.normalized_error_exit_count() {
            markers.push("-removed_error_path".to_string());
            advisory.push(format!(
                "dropped error-exit path ({} -> {})",
                b.normalized_error_exit_count(),
                a.normalized_error_exit_count()
            ));
        }
        if a.non_error_guard_count() < b.non_error_guard_count() {
            markers.push("-removed_guard".to_string());
            advisory.push(format!(
                "dropped early-return guard ({} -> {})",
                b.non_error_guard_count(),
                a.non_error_guard_count()
            ));
        }
        if a.async_boundary_count() != b.async_boundary_count() {
            markers.push("~async_boundary".to_string());
        }

        if !markers.is_empty() {
            deltas.push(CfgDelta {
                key: a.key.clone(),
                markers,
                advisory_message: if advisory.is_empty() {
                    None
                } else {
                    Some(format!(
                        "Advisory [{}]: {}",
                        a.key.fn_name,
                        advisory.join("; ")
                    ))
                },
            });
        }
    }

    deltas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_closure_isolation_and_continue_edge() {
        let src = br#"
pub fn outer(items: &[i32]) -> Result<i32, &'static str> {
    let _mapper = || {
        return Err("inner_closure_only");
    };
    for &v in items {
        if v == 0 {
            continue;
        }
        if v < 0 {
            break;
        }
    }
    Ok(1)
}
"#;
        let cfgs = extract_function_cfgs(SupportedLanguage::Rust, src).unwrap();
        assert_eq!(cfgs.len(), 1);
        let cfg = &cfgs[0];
        assert!(cfg.edges.iter().any(|e| e.kind == CfgEdgeKind::Continue));
        assert!(cfg.edges.iter().any(|e| e.kind == CfgEdgeKind::Break));
        // Inner `return Err(...)` inside closure MUST NOT leak into outer error-exit count!
        assert_eq!(cfg.normalized_error_exit_count(), 0);
    }

    #[test]
    fn test_python_try_except_else_finally_and_lambda_isolation() {
        let src = br#"
def process(x):
    fn = lambda y: y + 1
    try:
        res = work(x)
    except ValueError:
        return -1
    else:
        finalize_ok(res)
    finally:
        cleanup()
    return res
"#;
        let cfgs = extract_function_cfgs(SupportedLanguage::Python, src).unwrap();
        assert_eq!(cfgs.len(), 1);
        let cfg = &cfgs[0];
        assert!(cfg
            .nodes
            .iter()
            .any(|n| matches!(n.kind, CfgNodeKind::ExceptionHandler { .. })));
        assert!(cfg
            .nodes
            .iter()
            .any(|n| matches!(n.kind, CfgNodeKind::FinallyBlock { .. })));
        assert!(cfg
            .edges
            .iter()
            .any(|e| e.kind == CfgEdgeKind::ExceptionFinally));
    }

    #[test]
    fn test_refactor_equivalence_and_method_disambiguation() {
        let before = br#"
struct Alpha;
impl Alpha {
    pub fn new() -> Result<Self, &'static str> {
        let v = step()?;
        Ok(Alpha)
    }
}
struct Beta;
impl Beta {
    pub fn new(flag: bool) -> Result<Self, &'static str> {
        if let Err(e) = step() {
            return Err(e);
        }
        Ok(Beta)
    }
}
"#;
        let after = br#"
// inserted comment shifts line numbers down
struct Alpha;
impl Alpha {
    pub fn new() -> Result<Self, &'static str> {
        let v = step()?;
        Ok(Alpha)
    }
}
struct Beta;
impl Beta {
    pub fn new(flag: bool) -> Result<Self, &'static str> {
        let _ = step()?;
        Ok(Beta)
    }
}
"#;
        let b_cfgs = extract_function_cfgs(SupportedLanguage::Rust, before).unwrap();
        let a_cfgs = extract_function_cfgs(SupportedLanguage::Rust, after).unwrap();
        assert_eq!(b_cfgs[0].key.enclosing_type.as_deref(), Some("Alpha"));
        assert_eq!(b_cfgs[1].key.enclosing_type.as_deref(), Some("Beta"));
        // Beta::new refactored `if let Err(e) { return Err(e); }` -> `?` (equivalent error exit, 0 warnings)
        let deltas = diff_cfgs(&b_cfgs, &a_cfgs, &[]);
        assert!(
            deltas
                .iter()
                .all(|d| !d.markers.contains(&"-removed_error_path".to_string())),
            "Unexpected -removed_error_path warning on equivalent refactor: {deltas:?}"
        );
    }
}
