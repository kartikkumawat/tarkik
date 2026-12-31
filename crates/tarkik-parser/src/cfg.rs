//! Lazy intra-procedural Control-Flow Graph (CFG) IR and structural plan diffing (`v0.4` Order 1).
//!
//! Designed with zero cold-scan overhead:
//! - Only runs when explicitly requested (`tarkik flow` or advisory `verify_plan` in `verify_diff`)
//! - Supports Rust, Python, Go, TypeScript, TSX, and JavaScript (via
//!   `extract_function_cfgs_with_language`, plus bundled Go/TS/TSX/JS when
//!   `feature = "bundled-extra-langs"` is enabled)
//! - Isolates nested closures/lambdas/inner functions so inner `return`/`?`/`break`/`await` never
//!   corrupt enclosing function CFGs
//! - Models `Continue`, `LoopBack`, `Break`, full Python `try/except/else/finally`,
//!   ECMAScript `try/catch/finally`/switch fallthrough/ternary/short-circuit/labeled jumps,
//!   Go `defer`-at-exit/switch/type-switch/select/goto/fallthrough, and `AsyncSuspend`
//! - Normalizes equivalent error-exit idioms (`if let Err(e) = x { return Err(e); } ≡ x?`)
//!   and matches methods by `(enclosing_type, fn_name)` with hunk-span fallback

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
#[cfg(feature = "bundled-extra-langs")]
use tarkik_language::{GoAdapter, JavaScriptAdapter, TsxAdapter, TypeScriptAdapter};
use tarkik_language::{LanguageAdapter, PythonAdapter, RustAdapter, SupportedLanguage};
use tree_sitter::{Language, Node, Parser};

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
                for (src, _) in body_outs {
                    self.add_edge(src, hdr, CfgEdgeKind::LoopBack);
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
            let mut cfg = CfgBuilder::new(source).finish(body, key, lang_str);
            if node.has_error() {
                annotate_parse_error(&mut cfg, node);
            }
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

/// Annotates a `FunctionCfg` whose subtree contains a tree-sitter parse error without altering
/// the public IR schema or inflating error-exit metrics.
fn annotate_parse_error(cfg: &mut FunctionCfg, fn_node: Node<'_>) {
    tracing::warn!(
        language = %cfg.language,
        function = %cfg.key.fn_name,
        start_line = cfg.key.start_line,
        end_line = cfg.key.end_line,
        "CFG extracted from function subtree containing parse errors"
    );
    let err_blk_id = cfg.nodes.len();
    cfg.nodes.push(CfgNode {
        id: err_blk_id,
        kind: CfgNodeKind::BasicBlock {
            start_line: fn_node.start_position().row as u32 + 1,
            end_line: fn_node.end_position().row as u32 + 1,
            calls: vec!["<parse_error>".to_string()],
        },
    });
    cfg.edges.push(CfgEdge {
        from: 0,
        to: err_blk_id,
        kind: CfgEdgeKind::Sequential,
    });
}

/// Validates that a supplied `tree_sitter::Language` matches the declared `SupportedLanguage`.
fn validate_language_grammar(lang: SupportedLanguage, ts_lang: &Language) -> ParserResult<()> {
    let has = |kind: &str| ts_lang.id_for_node_kind(kind, true) != 0;
    let matches = match lang {
        SupportedLanguage::Rust => has("source_file") && has("impl_item") && has("function_item"),
        SupportedLanguage::Python => {
            has("module") && has("function_definition") && has("except_clause")
        }
        SupportedLanguage::Go => has("source_file") && has("package_clause") && has("func_literal"),
        SupportedLanguage::TypeScript => {
            has("program")
                && has("function_declaration")
                && has("type_alias_declaration")
                && !has("jsx_element")
        }
        SupportedLanguage::Tsx => {
            has("program")
                && has("function_declaration")
                && has("type_alias_declaration")
                && has("jsx_element")
        }
        SupportedLanguage::JavaScript => {
            has("program") && has("function_declaration") && !has("type_alias_declaration")
        }
        SupportedLanguage::Css | SupportedLanguage::Html => {
            return Err(ParserError::UnsupportedLanguage(lang.to_string()));
        }
    };
    if !matches {
        return Err(ParserError::GrammarInitError(format!(
            "Grammar mismatch: supplied tree-sitter grammar does not match {}",
            lang.display_name()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// ECMAScript (TypeScript / TSX / JavaScript) CFG builder
// ---------------------------------------------------------------------------

struct EcmaScriptCfgBuilder<'a> {
    source: &'a [u8],
    nodes: Vec<CfgNode>,
    edges: Vec<CfgEdge>,
    exit_id: usize,
    /// `(label, continue_target, break_target)` for enclosing loops.
    loop_stack: Vec<(Option<String>, usize, usize)>,
    /// `(label, break_target)` for enclosing loops, switches, and labeled blocks.
    break_stack: Vec<(Option<String>, usize)>,
    /// Enclosing `finally` entries: `(finally_entry_id, deferred_return_exits, deferred_throw_exits)`.
    finally_stack: Vec<(usize, Vec<usize>, Vec<usize>)>,
    pending_label: Option<String>,
}

impl<'a> EcmaScriptCfgBuilder<'a> {
    fn new(source: &'a [u8]) -> Self {
        let mut b = Self {
            source,
            nodes: Vec::with_capacity(16),
            edges: Vec::with_capacity(24),
            exit_id: 0,
            loop_stack: Vec::new(),
            break_stack: Vec::new(),
            finally_stack: Vec::new(),
            pending_label: None,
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
            "function_declaration"
                | "generator_function_declaration"
                | "function_expression"
                | "generator_function"
                | "arrow_function"
                | "method_definition"
                | "class"
                | "class_declaration"
                | "abstract_class_declaration"
        )
    }

    fn find_break_target(&self, label: Option<&str>) -> Option<usize> {
        match label {
            Some(lbl) => self
                .break_stack
                .iter()
                .rev()
                .find(|(l, _)| l.as_deref() == Some(lbl))
                .map(|(_, target)| *target),
            None => self.break_stack.last().map(|(_, target)| *target),
        }
    }

    fn find_continue_target(&self, label: Option<&str>) -> Option<usize> {
        match label {
            Some(lbl) => self
                .loop_stack
                .iter()
                .rev()
                .find(|(l, _, _)| l.as_deref() == Some(lbl))
                .map(|(_, target, _)| *target),
            None => self.loop_stack.last().map(|(_, target, _)| *target),
        }
    }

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
            "labeled_statement" => {
                let label = node
                    .child_by_field_name("label")
                    .map(|n| self.node_text(n).to_string());
                let body = node.child_by_field_name("body");
                let Some(body_node) = body else {
                    return incoming;
                };
                if matches!(
                    body_node.kind(),
                    "for_statement"
                        | "for_in_statement"
                        | "while_statement"
                        | "do_statement"
                        | "switch_statement"
                ) {
                    self.pending_label = label;
                    let outs = self.build_seq(body_node, incoming);
                    self.pending_label = None;
                    outs
                } else {
                    let after = self.push_node(CfgNodeKind::BasicBlock {
                        start_line: node.end_position().row as u32 + 1,
                        end_line: node.end_position().row as u32 + 1,
                        calls: Vec::new(),
                    });
                    self.break_stack.push((label, after));
                    let mut outs = self.build_seq(body_node, incoming);
                    self.break_stack.pop();
                    outs.push((after, CfgEdgeKind::Sequential));
                    outs
                }
            }

            "if_statement" => {
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                let cond_outs = if let Some(cond) = node.child_by_field_name("condition") {
                    self.build_seq(cond, incoming)
                } else {
                    incoming
                };
                for (src, ek) in cond_outs {
                    self.add_edge(src, br, ek);
                }
                let mut exits = Vec::new();
                if let Some(cons) = node.child_by_field_name("consequence") {
                    exits.extend(self.build_seq(cons, vec![(br, CfgEdgeKind::TrueBranch)]));
                }
                if let Some(alt) = node.child_by_field_name("alternative") {
                    exits.extend(self.build_seq(alt, vec![(br, CfgEdgeKind::FalseBranch)]));
                } else {
                    exits.push((br, CfgEdgeKind::FalseBranch));
                }
                exits
            }

            "else_clause" => self.build_children(node, incoming),

            "ternary_expression" => {
                let cond_outs = if let Some(cond) = node.child_by_field_name("condition") {
                    self.build_seq(cond, incoming)
                } else {
                    incoming
                };
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in cond_outs {
                    self.add_edge(src, br, ek);
                }
                let mut exits = Vec::new();
                if let Some(cons) = node.child_by_field_name("consequence") {
                    exits.extend(self.build_seq(cons, vec![(br, CfgEdgeKind::TrueBranch)]));
                }
                if let Some(alt) = node.child_by_field_name("alternative") {
                    exits.extend(self.build_seq(alt, vec![(br, CfgEdgeKind::FalseBranch)]));
                }
                exits
            }

            "binary_expression" => {
                let op_flags =
                    node.child_by_field_name("operator")
                        .and_then(|n| match self.node_text(n) {
                            "&&" => Some(true),
                            "||" | "??" => Some(false),
                            _ => None,
                        });
                if let Some(is_and) = op_flags {
                    let left_outs = if let Some(left) = node.child_by_field_name("left") {
                        self.build_seq(left, incoming)
                    } else {
                        incoming
                    };
                    let br = self.push_node(CfgNodeKind::Branch {
                        start_line: node.start_position().row as u32 + 1,
                    });
                    for (src, ek) in left_outs {
                        self.add_edge(src, br, ek);
                    }
                    let (eval_edge, skip_edge) = if is_and {
                        (CfgEdgeKind::TrueBranch, CfgEdgeKind::FalseBranch)
                    } else {
                        (CfgEdgeKind::FalseBranch, CfgEdgeKind::TrueBranch)
                    };
                    let mut exits = vec![(br, skip_edge)];
                    if let Some(right) = node.child_by_field_name("right") {
                        exits.extend(self.build_seq(right, vec![(br, eval_edge)]));
                    }
                    exits
                } else {
                    self.build_children(node, incoming)
                }
            }

            "switch_statement" => {
                let label = self.pending_label.take();
                let val_outs = if let Some(val) = node.child_by_field_name("value") {
                    self.build_seq(val, incoming)
                } else {
                    incoming
                };
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in val_outs {
                    self.add_edge(src, br, ek);
                }
                let after = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.end_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                    calls: Vec::new(),
                });
                self.break_stack.push((label, after));

                let mut fallthrough: Vec<(usize, CfgEdgeKind)> = Vec::new();
                let mut has_default = false;
                if let Some(body) = node.child_by_field_name("body") {
                    let mut cursor = body.walk();
                    for case_node in body.children(&mut cursor) {
                        if !matches!(case_node.kind(), "switch_case" | "switch_default") {
                            continue;
                        }
                        if case_node.kind() == "switch_default" {
                            has_default = true;
                        }
                        // Preserve ECMAScript switch fallthrough by merging previous case's
                        // surviving frontier into this case's entry.
                        let mut case_in = Vec::with_capacity(fallthrough.len() + 1);
                        case_in.push((
                            br,
                            if case_node.kind() == "switch_default" {
                                CfgEdgeKind::FalseBranch
                            } else {
                                CfgEdgeKind::TrueBranch
                            },
                        ));
                        case_in.append(&mut fallthrough);
                        fallthrough = self.build_children(case_node, case_in);
                    }
                }
                self.break_stack.pop();
                if !has_default {
                    self.add_edge(br, after, CfgEdgeKind::FalseBranch);
                }
                for (src, ek) in fallthrough {
                    self.add_edge(src, after, ek);
                }
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "for_statement" | "for_in_statement" | "while_statement" => {
                let label = self.pending_label.take();
                let is_for_await = kind == "for_in_statement"
                    && (0..node.child_count())
                        .filter_map(|i| node.child(i))
                        .any(|c| c.kind() == "await");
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
                let body_incoming = if is_for_await {
                    let aw = self.push_node(CfgNodeKind::AsyncBoundary {
                        start_line: node.start_position().row as u32 + 1,
                    });
                    self.add_edge(hdr, aw, CfgEdgeKind::TrueBranch);
                    vec![(aw, CfgEdgeKind::AsyncSuspend)]
                } else {
                    vec![(hdr, CfgEdgeKind::TrueBranch)]
                };
                self.loop_stack.push((label.clone(), hdr, after));
                self.break_stack.push((label, after));
                let body_outs = if let Some(body) = node.child_by_field_name("body") {
                    self.build_seq(body, body_incoming)
                } else {
                    self.build_children(node, body_incoming)
                };
                self.break_stack.pop();
                self.loop_stack.pop();
                for (src, _) in body_outs {
                    self.add_edge(src, hdr, CfgEdgeKind::LoopBack);
                }
                self.add_edge(hdr, after, CfgEdgeKind::FalseBranch);
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "do_statement" => {
                let label = self.pending_label.take();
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
                self.loop_stack.push((label.clone(), hdr, after));
                self.break_stack.push((label, after));
                let body_outs = if let Some(body) = node.child_by_field_name("body") {
                    self.build_seq(body, vec![(hdr, CfgEdgeKind::Sequential)])
                } else {
                    vec![(hdr, CfgEdgeKind::Sequential)]
                };
                self.break_stack.pop();
                self.loop_stack.pop();
                let cond_outs = if let Some(cond) = node.child_by_field_name("condition") {
                    self.build_seq(cond, body_outs)
                } else {
                    body_outs
                };
                for (src, _) in cond_outs {
                    self.add_edge(src, hdr, CfgEdgeKind::LoopBack);
                    self.add_edge(src, after, CfgEdgeKind::FalseBranch);
                }
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "break_statement" => {
                let label = node.child_by_field_name("label").map(|n| self.node_text(n));
                if let Some(target) = self.find_break_target(label) {
                    for (src, _) in incoming {
                        self.add_edge(src, target, CfgEdgeKind::Break);
                    }
                }
                Vec::new()
            }

            "continue_statement" => {
                let label = node.child_by_field_name("label").map(|n| self.node_text(n));
                if let Some(target) = self.find_continue_target(label) {
                    for (src, _) in incoming {
                        self.add_edge(src, target, CfgEdgeKind::Continue);
                    }
                }
                Vec::new()
            }

            "try_statement" => {
                let body = node.child_by_field_name("body");
                let handler = node.child_by_field_name("handler");
                let finalizer = node.child_by_field_name("finalizer");

                let finally_entry = finalizer.map(|fc| {
                    let f_id = self.push_node(CfgNodeKind::FinallyBlock {
                        start_line: fc.start_position().row as u32 + 1,
                    });
                    self.finally_stack.push((f_id, Vec::new(), Vec::new()));
                    f_id
                });

                let normal_outs = if let Some(tb) = body {
                    self.build_seq(tb, incoming.clone())
                } else {
                    incoming
                };

                let mut handler_outs = Vec::new();
                if let Some(cc) = handler {
                    let h_node = self.push_node(CfgNodeKind::ExceptionHandler {
                        start_line: cc.start_position().row as u32 + 1,
                    });
                    for (src, _) in &normal_outs {
                        self.add_edge(*src, h_node, CfgEdgeKind::ExceptionRaise);
                    }
                    handler_outs
                        .extend(self.build_children(cc, vec![(h_node, CfgEdgeKind::Sequential)]));
                }

                let mut merged = normal_outs;
                merged.extend(handler_outs);

                if let (Some(fc), Some(f_id)) = (finalizer, finally_entry) {
                    let (_, ret_exits, throw_exits) =
                        self.finally_stack
                            .pop()
                            .unwrap_or((f_id, Vec::new(), Vec::new()));
                    for (src, _) in merged {
                        self.add_edge(src, f_id, CfgEdgeKind::ExceptionFinally);
                    }
                    let f_outs = self.build_children(fc, vec![(f_id, CfgEdgeKind::Sequential)]);
                    // Propagate any return / throw that passed through this finally block out to
                    // the next enclosing finally (or function exit).
                    if !ret_exits.is_empty() {
                        if let Some(outer) = self.finally_stack.last_mut() {
                            let outer_f = outer.0;
                            outer.1.push(f_id);
                            for (src, _) in &f_outs {
                                self.add_edge(*src, outer_f, CfgEdgeKind::ExceptionFinally);
                            }
                        } else {
                            for (src, _) in &f_outs {
                                self.add_edge(*src, self.exit_id, CfgEdgeKind::EarlyReturn);
                            }
                        }
                    }
                    if !throw_exits.is_empty() {
                        if let Some(outer) = self.finally_stack.last_mut() {
                            let outer_f = outer.0;
                            outer.2.push(f_id);
                            for (src, _) in &f_outs {
                                self.add_edge(*src, outer_f, CfgEdgeKind::ExceptionFinally);
                            }
                        } else {
                            for (src, _) in &f_outs {
                                self.add_edge(*src, self.exit_id, CfgEdgeKind::ExceptionRaise);
                            }
                        }
                    }
                    f_outs
                } else {
                    merged
                }
            }

            "return_statement" => {
                let outs = self.build_children(node, incoming);
                let ret = self.push_node(CfgNodeKind::Return {
                    start_line: node.start_position().row as u32 + 1,
                    is_error_exit: false,
                });
                for (src, ek) in outs {
                    self.add_edge(src, ret, ek);
                }
                if let Some((f_id, ret_exits, _)) = self.finally_stack.last_mut() {
                    let target = *f_id;
                    ret_exits.push(ret);
                    self.add_edge(ret, target, CfgEdgeKind::ExceptionFinally);
                } else {
                    self.add_edge(ret, self.exit_id, CfgEdgeKind::EarlyReturn);
                }
                Vec::new()
            }

            "throw_statement" => {
                let outs = self.build_children(node, incoming);
                let err_node = self.push_node(CfgNodeKind::ErrorExit {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in outs {
                    self.add_edge(src, err_node, ek);
                }
                if let Some((f_id, _, throw_exits)) = self.finally_stack.last_mut() {
                    let target = *f_id;
                    throw_exits.push(err_node);
                    self.add_edge(err_node, target, CfgEdgeKind::ExceptionFinally);
                } else {
                    self.add_edge(err_node, self.exit_id, CfgEdgeKind::ExceptionRaise);
                }
                Vec::new()
            }

            "await_expression" => {
                let outs = self.build_children(node, incoming);
                let aw = self.push_node(CfgNodeKind::AsyncBoundary {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in outs {
                    self.add_edge(src, aw, ek);
                }
                vec![(aw, CfgEdgeKind::AsyncSuspend)]
            }

            "yield_expression" => {
                let outs = self.build_children(node, incoming);
                let blk = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.start_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                    calls: vec!["yield".to_string()],
                });
                for (src, ek) in outs {
                    self.add_edge(src, blk, ek);
                }
                vec![(blk, CfgEdgeKind::Sequential)]
            }

            "call_expression" => {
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
                    "else_clause" | "catch_clause" | "finally_clause"
                )
            {
                continue;
            }
            frontier = self.build_seq(child, frontier);
        }
        frontier
    }

    fn finish(mut self, body_node: Node<'_>, key: FunctionKey, language: &str) -> FunctionCfg {
        let outs = if body_node.kind() == "statement_block" {
            self.build_children(body_node, vec![(0, CfgEdgeKind::Sequential)])
        } else {
            // Concise arrow function body expression
            self.build_seq(body_node, vec![(0, CfgEdgeKind::Sequential)])
        };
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

fn collect_ecmascript_functions(
    node: Node<'_>,
    source: &[u8],
    lang_str: &str,
    current_type: Option<&str>,
    out: &mut Vec<FunctionCfg>,
) {
    let kind = node.kind();
    let new_type = if matches!(kind, "class_declaration" | "abstract_class_declaration") {
        node.child_by_field_name("name")
            .and_then(|n| n.utf8_text(source).ok())
    } else {
        None
    };
    let active_type = new_type.or(current_type);

    match kind {
        "function_declaration" | "generator_function_declaration" | "method_definition" => {
            if let Some((fn_name, body)) = find_fn_name_and_body(node, source) {
                let key = FunctionKey {
                    enclosing_type: active_type.map(str::to_string),
                    fn_name,
                    start_line: node.start_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                };
                let mut cfg = EcmaScriptCfgBuilder::new(source).finish(body, key, lang_str);
                if node.has_error() {
                    annotate_parse_error(&mut cfg, node);
                }
                out.push(cfg);
                return;
            }
        }
        "variable_declarator" | "public_field_definition" | "field_definition" => {
            if let (Some(name_node), Some(value_node)) = (
                node.child_by_field_name("name"),
                node.child_by_field_name("value"),
            ) {
                if matches!(
                    value_node.kind(),
                    "arrow_function" | "function_expression" | "generator_function"
                ) {
                    if let (Ok(fn_name), Some(body)) = (
                        name_node.utf8_text(source),
                        value_node.child_by_field_name("body"),
                    ) {
                        let key = FunctionKey {
                            enclosing_type: active_type.map(str::to_string),
                            fn_name: fn_name.to_string(),
                            start_line: node.start_position().row as u32 + 1,
                            end_line: node.end_position().row as u32 + 1,
                        };
                        let mut cfg = EcmaScriptCfgBuilder::new(source).finish(body, key, lang_str);
                        if node.has_error() {
                            annotate_parse_error(&mut cfg, node);
                        }
                        out.push(cfg);
                        return;
                    }
                }
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_ecmascript_functions(child, source, lang_str, active_type, out);
    }
}

// ---------------------------------------------------------------------------
// Go CFG builder
// ---------------------------------------------------------------------------

struct GoCfgBuilder<'a> {
    source: &'a [u8],
    nodes: Vec<CfgNode>,
    edges: Vec<CfgEdge>,
    exit_id: usize,
    loop_stack: Vec<(Option<String>, usize, usize)>,
    break_stack: Vec<(Option<String>, usize)>,
    /// Deferred calls collected during body traversal; emitted at function exit in LIFO order.
    defers: Vec<(u32, u32, String)>,
    /// Label name -> CFG node id for `goto` targets.
    label_nodes: HashMap<String, usize>,
    /// Unresolved forward `goto` jumps: `(source_node_id, target_label)`.
    pending_gotos: Vec<(usize, String)>,
    /// Fallthrough frontier from a switch case containing `fallthrough`.
    pending_fallthrough: Vec<(usize, CfgEdgeKind)>,
    pending_label: Option<String>,
}

impl<'a> GoCfgBuilder<'a> {
    fn new(source: &'a [u8]) -> Self {
        let mut b = Self {
            source,
            nodes: Vec::with_capacity(16),
            edges: Vec::with_capacity(24),
            exit_id: 0,
            loop_stack: Vec::new(),
            break_stack: Vec::new(),
            defers: Vec::new(),
            label_nodes: HashMap::new(),
            pending_gotos: Vec::new(),
            pending_fallthrough: Vec::new(),
            pending_label: None,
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

    fn find_break_target(&self, label: Option<&str>) -> Option<usize> {
        match label {
            Some(lbl) => self
                .break_stack
                .iter()
                .rev()
                .find(|(l, _)| l.as_deref() == Some(lbl))
                .map(|(_, target)| *target),
            None => self.break_stack.last().map(|(_, target)| *target),
        }
    }

    fn find_continue_target(&self, label: Option<&str>) -> Option<usize> {
        match label {
            Some(lbl) => self
                .loop_stack
                .iter()
                .rev()
                .find(|(l, _, _)| l.as_deref() == Some(lbl))
                .map(|(_, target, _)| *target),
            None => self.loop_stack.last().map(|(_, target, _)| *target),
        }
    }

    fn build_seq(
        &mut self,
        node: Node<'_>,
        incoming: Vec<(usize, CfgEdgeKind)>,
    ) -> Vec<(usize, CfgEdgeKind)> {
        let kind = node.kind();
        if kind == "func_literal" {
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
            "labeled_statement" => {
                let label = node
                    .child_by_field_name("label")
                    .map(|n| self.node_text(n).to_string());
                let anchor = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.start_position().row as u32 + 1,
                    end_line: node.start_position().row as u32 + 1,
                    calls: Vec::new(),
                });
                for (src, ek) in incoming {
                    self.add_edge(src, anchor, ek);
                }
                if let Some(ref lbl) = label {
                    self.label_nodes.insert(lbl.clone(), anchor);
                }
                let next_in = vec![(anchor, CfgEdgeKind::Sequential)];
                let inner_stmt = node
                    .child_by_field_name("statement")
                    .or_else(|| node.named_child(1));
                if let Some(stmt) = inner_stmt {
                    if matches!(
                        stmt.kind(),
                        "for_statement"
                            | "expression_switch_statement"
                            | "type_switch_statement"
                            | "select_statement"
                    ) {
                        self.pending_label = label;
                        let outs = self.build_seq(stmt, next_in);
                        self.pending_label = None;
                        outs
                    } else {
                        self.build_seq(stmt, next_in)
                    }
                } else {
                    next_in
                }
            }

            "goto_statement" => {
                let label = node
                    .child_by_field_name("label")
                    .map(|n| self.node_text(n).to_string());
                if let Some(lbl) = label {
                    if let Some(&target) = self.label_nodes.get(&lbl) {
                        for (src, _) in incoming {
                            self.add_edge(src, target, CfgEdgeKind::Sequential);
                        }
                    } else {
                        for (src, _) in incoming {
                            self.pending_gotos.push((src, lbl.clone()));
                        }
                    }
                }
                Vec::new()
            }

            "if_statement" => {
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                let cond_outs = if let Some(init) = node.child_by_field_name("initializer") {
                    self.build_seq(init, incoming)
                } else {
                    incoming
                };
                let cond_outs = if let Some(cond) = node.child_by_field_name("condition") {
                    self.build_seq(cond, cond_outs)
                } else {
                    cond_outs
                };
                for (src, ek) in cond_outs {
                    self.add_edge(src, br, ek);
                }
                let mut exits = Vec::new();
                if let Some(cons) = node.child_by_field_name("consequence") {
                    exits.extend(self.build_seq(cons, vec![(br, CfgEdgeKind::TrueBranch)]));
                }
                if let Some(alt) = node.child_by_field_name("alternative") {
                    exits.extend(self.build_seq(alt, vec![(br, CfgEdgeKind::FalseBranch)]));
                } else {
                    exits.push((br, CfgEdgeKind::FalseBranch));
                }
                exits
            }

            "expression_switch_statement" | "type_switch_statement" | "select_statement" => {
                let label = self.pending_label.take();
                let br = self.push_node(CfgNodeKind::Branch {
                    start_line: node.start_position().row as u32 + 1,
                });
                for (src, ek) in incoming {
                    self.add_edge(src, br, ek);
                }
                let after = self.push_node(CfgNodeKind::BasicBlock {
                    start_line: node.end_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                    calls: Vec::new(),
                });
                self.break_stack.push((label, after));

                let mut has_default = false;
                let mut prev_fallthrough: Vec<(usize, CfgEdgeKind)> = Vec::new();
                let saved_fallthrough = std::mem::take(&mut self.pending_fallthrough);
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if !matches!(
                        child.kind(),
                        "expression_case" | "type_case" | "communication_case" | "default_case"
                    ) {
                        continue;
                    }
                    let is_default = child.kind() == "default_case";
                    if is_default {
                        has_default = true;
                    }
                    let mut case_in = Vec::with_capacity(prev_fallthrough.len() + 1);
                    case_in.push((
                        br,
                        if is_default {
                            CfgEdgeKind::FalseBranch
                        } else {
                            CfgEdgeKind::TrueBranch
                        },
                    ));
                    case_in.append(&mut prev_fallthrough);
                    let outs = self.build_children(child, case_in);
                    for (src, ek) in outs {
                        self.add_edge(src, after, ek);
                    }
                    prev_fallthrough = std::mem::take(&mut self.pending_fallthrough);
                }
                self.pending_fallthrough = saved_fallthrough;
                self.break_stack.pop();
                if !has_default {
                    self.add_edge(br, after, CfgEdgeKind::FalseBranch);
                }
                for (src, ek) in prev_fallthrough {
                    self.add_edge(src, after, ek);
                }
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "fallthrough_statement" => {
                self.pending_fallthrough.extend(incoming);
                Vec::new()
            }

            "for_statement" => {
                let label = self.pending_label.take();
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
                self.loop_stack.push((label.clone(), hdr, after));
                self.break_stack.push((label, after));
                let body_outs = if let Some(body) = node.child_by_field_name("body") {
                    self.build_seq(body, vec![(hdr, CfgEdgeKind::TrueBranch)])
                } else {
                    self.build_children(node, vec![(hdr, CfgEdgeKind::TrueBranch)])
                };
                self.break_stack.pop();
                self.loop_stack.pop();
                for (src, _) in body_outs {
                    self.add_edge(src, hdr, CfgEdgeKind::LoopBack);
                }
                // Check if this is an infinite `for { ... }` (no condition/for_clause/range_clause)
                let mut cursor = node.walk();
                let is_infinite = !node
                    .children(&mut cursor)
                    .any(|c| matches!(c.kind(), "for_clause" | "range_clause"))
                    && node.child_by_field_name("condition").is_none();
                if !is_infinite {
                    self.add_edge(hdr, after, CfgEdgeKind::FalseBranch);
                }
                vec![(after, CfgEdgeKind::Sequential)]
            }

            "break_statement" => {
                let label = node.child_by_field_name("label").map(|n| self.node_text(n));
                if let Some(target) = self.find_break_target(label) {
                    for (src, _) in incoming {
                        self.add_edge(src, target, CfgEdgeKind::Break);
                    }
                }
                Vec::new()
            }

            "continue_statement" => {
                let label = node.child_by_field_name("label").map(|n| self.node_text(n));
                if let Some(target) = self.find_continue_target(label) {
                    for (src, _) in incoming {
                        self.add_edge(src, target, CfgEdgeKind::Continue);
                    }
                }
                Vec::new()
            }

            "defer_statement" => {
                // Model `defer` at function exit (LIFO) rather than as an inline call.
                let start = node.start_position().row as u32 + 1;
                let end = node.end_position().row as u32 + 1;
                let call_name = node
                    .named_child(0)
                    .and_then(|c| c.child_by_field_name("function"))
                    .map(|f| format!("defer:{}", self.node_text(f)))
                    .unwrap_or_else(|| "defer".to_string());
                self.defers.push((start, end, call_name));
                incoming
            }

            "return_statement" => {
                let outs = self.build_children(node, incoming);
                let ret = self.push_node(CfgNodeKind::Return {
                    start_line: node.start_position().row as u32 + 1,
                    is_error_exit: false,
                });
                for (src, ek) in outs {
                    self.add_edge(src, ret, ek);
                }
                self.add_edge(ret, self.exit_id, CfgEdgeKind::EarlyReturn);
                Vec::new()
            }

            "call_expression" => {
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
            if frontier.is_empty() && child.kind() != "labeled_statement" {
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

        // Resolve forward `goto` jumps.
        let pending = std::mem::take(&mut self.pending_gotos);
        for (src, lbl) in pending {
            if let Some(&target) = self.label_nodes.get(&lbl) {
                self.add_edge(src, target, CfgEdgeKind::Sequential);
            }
        }

        // Attach deferred calls at function exit in LIFO order by rerouting all edges targeting
        // `exit_id` through the defer chain.
        if !self.defers.is_empty() {
            let defers = std::mem::take(&mut self.defers);
            let mut chain_head = self.exit_id;
            for (start_line, end_line, call_name) in defers {
                let d_id = self.push_node(CfgNodeKind::BasicBlock {
                    start_line,
                    end_line,
                    calls: vec![call_name],
                });
                self.add_edge(d_id, chain_head, CfgEdgeKind::Sequential);
                chain_head = d_id;
            }
            let exit_id = self.exit_id;
            let chain_tail_is_new = chain_head;
            for edge in &mut self.edges {
                if edge.to == exit_id
                    && edge.from != chain_tail_is_new
                    && !is_defer_node(&self.nodes, edge.from)
                {
                    edge.to = chain_head;
                }
            }
        }

        FunctionCfg {
            key,
            language: language.to_string(),
            nodes: self.nodes,
            edges: self.edges,
        }
    }
}

fn is_defer_node(nodes: &[CfgNode], id: usize) -> bool {
    matches!(
        nodes.get(id).map(|n| &n.kind),
        Some(CfgNodeKind::BasicBlock { calls, .. })
            if calls.iter().any(|c| c == "defer" || c.starts_with("defer:"))
    )
}

fn go_receiver_type(node: Node<'_>, source: &[u8]) -> Option<String> {
    let recv = node.child_by_field_name("receiver")?;
    let mut cursor = recv.walk();
    for child in recv.children(&mut cursor) {
        if child.kind() == "parameter_declaration" {
            let ty = child.child_by_field_name("type")?;
            let text = ty.utf8_text(source).ok()?.trim();
            let stripped = text.trim_start_matches('*').trim();
            if !stripped.is_empty() {
                return Some(stripped.to_string());
            }
        }
    }
    None
}

fn collect_go_functions(node: Node<'_>, source: &[u8], lang_str: &str, out: &mut Vec<FunctionCfg>) {
    match node.kind() {
        "function_declaration" | "method_declaration" => {
            if let Some((fn_name, body)) = find_fn_name_and_body(node, source) {
                let enclosing_type = if node.kind() == "method_declaration" {
                    go_receiver_type(node, source)
                } else {
                    None
                };
                let key = FunctionKey {
                    enclosing_type,
                    fn_name,
                    start_line: node.start_position().row as u32 + 1,
                    end_line: node.end_position().row as u32 + 1,
                };
                let mut cfg = GoCfgBuilder::new(source).finish(body, key, lang_str);
                if node.has_error() {
                    annotate_parse_error(&mut cfg, node);
                }
                out.push(cfg);
                return;
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_go_functions(child, source, lang_str, out);
    }
}

/// Lazily extracts intra-procedural CFGs using an explicitly supplied Tree-sitter `Language`.
///
/// Validates that `ts_lang` matches `lang` (returning `ParserError::GrammarInitError` on mismatch)
/// and returns `ParserError::UnsupportedLanguage` for `Css`/`Html`.
pub fn extract_function_cfgs_with_language(
    lang: SupportedLanguage,
    ts_lang: Language,
    source: &[u8],
) -> ParserResult<Vec<FunctionCfg>> {
    validate_language_grammar(lang, &ts_lang)?;
    let mut parser = Parser::new();
    parser
        .set_language(&ts_lang)
        .map_err(|e| ParserError::GrammarInitError(e.to_string()))?;
    let tree = parser
        .parse(source, None)
        .ok_or_else(|| ParserError::ParseFailed("Tree-sitter parse returned None".into()))?;
    let mut out = Vec::new();
    match lang {
        SupportedLanguage::Rust | SupportedLanguage::Python => {
            collect_functions(tree.root_node(), source, lang.as_str(), None, &mut out);
        }
        SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript => {
            collect_ecmascript_functions(tree.root_node(), source, lang.as_str(), None, &mut out);
        }
        SupportedLanguage::Go => {
            collect_go_functions(tree.root_node(), source, lang.as_str(), &mut out);
        }
        SupportedLanguage::Css | SupportedLanguage::Html => {
            return Err(ParserError::UnsupportedLanguage(lang.to_string()));
        }
    }
    Ok(out)
}

/// Lazily extracts intra-procedural CFGs for all top-level and type/class functions in `source`.
///
/// Supports Rust and Python in all builds, plus Go, TypeScript, TSX, and JavaScript when
/// `feature = "bundled-extra-langs"` is enabled. Returns `ParserError::UnsupportedLanguage` for
/// languages whose grammar is not available in the current build or for `Css`/`Html`.
pub fn extract_function_cfgs(
    lang: SupportedLanguage,
    source: &[u8],
) -> ParserResult<Vec<FunctionCfg>> {
    let ts_lang = match lang {
        SupportedLanguage::Rust => RustAdapter::new().tree_sitter_language(),
        SupportedLanguage::Python => PythonAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Go => GoAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::TypeScript => TypeScriptAdapter::new_typescript().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Tsx => TsxAdapter::new_tsx().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::JavaScript => JavaScriptAdapter::new_javascript().tree_sitter_language(),
        _ => return Err(ParserError::UnsupportedLanguage(lang.to_string())),
    };
    extract_function_cfgs_with_language(lang, ts_lang, source)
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

    #[cfg(feature = "bundled-extra-langs")]
    mod extra_langs {
        use super::*;

        #[test]
        fn test_mismatched_grammar_rejected_and_css_html_unsupported() {
            let py_lang = PythonAdapter::new().tree_sitter_language();
            let err =
                extract_function_cfgs_with_language(SupportedLanguage::Go, py_lang.clone(), b"")
                    .unwrap_err();
            assert!(
                matches!(err, ParserError::GrammarInitError(_)),
                "Expected GrammarInitError for Go/Python mismatch, got: {err:?}"
            );

            let go_lang = GoAdapter::new().tree_sitter_language();
            let err =
                extract_function_cfgs_with_language(SupportedLanguage::TypeScript, go_lang, b"")
                    .unwrap_err();
            assert!(matches!(err, ParserError::GrammarInitError(_)));

            let ts_lang = TypeScriptAdapter::new_typescript().tree_sitter_language();
            let err = extract_function_cfgs_with_language(SupportedLanguage::Tsx, ts_lang, b"")
                .unwrap_err();
            assert!(matches!(err, ParserError::GrammarInitError(_)));

            let err =
                extract_function_cfgs_with_language(SupportedLanguage::Css, py_lang.clone(), b"")
                    .unwrap_err();
            assert!(matches!(err, ParserError::UnsupportedLanguage(_)));

            let err = extract_function_cfgs_with_language(SupportedLanguage::Html, py_lang, b"")
                .unwrap_err();
            assert!(matches!(err, ParserError::UnsupportedLanguage(_)));
        }

        #[test]
        fn test_js_jsx_functions_switch_fallthrough_and_closures() {
            let src = br#"
function handle(x) {
    const inner = () => { return 999; };
    switch (x) {
        case 1:
            stepA();
        case 2:
            stepB();
            break;
        default:
            stepC();
    }
    return x > 0 ? inner() : 0;
}
const arrowFn = async (url) => {
    const res = await fetch(url);
    return res && res.ok;
};
function* gen() {
    yield 1;
    yield 2;
}
"#;
            let cfgs = extract_function_cfgs(SupportedLanguage::JavaScript, src).unwrap();
            assert_eq!(cfgs.len(), 3);
            assert_eq!(cfgs[0].key.fn_name, "handle");
            assert_eq!(cfgs[1].key.fn_name, "arrowFn");
            assert_eq!(cfgs[2].key.fn_name, "gen");

            // Closure return inside `inner` must NOT leak as an extra Return node in `handle`
            assert_eq!(cfgs[0].non_error_guard_count(), 1);
            assert!(cfgs[0].branch_count() >= 2); // switch + ternary
            assert_eq!(cfgs[1].async_boundary_count(), 1);
            assert!(cfgs[1].branch_count() >= 1); // short-circuit `&&`
        }

        #[test]
        fn test_ts_tsx_methods_try_finally_and_labeled_loops() {
            let src = br#"
class Service {
    private handler = () => {
        return 42;
    };
    async process(items: number[]): Promise<number> {
        outer: for (const item of items) {
            try {
                if (item < 0) {
                    throw new Error("neg");
                }
                if (item === 0) {
                    continue outer;
                }
                return await this.run(item);
            } catch (e) {
                log(e);
            } finally {
                cleanup();
            }
        }
        return 0;
    }
    run(n: number): Promise<number> {
        return Promise.resolve(n);
    }
}
"#;
            let cfgs = extract_function_cfgs(SupportedLanguage::TypeScript, src).unwrap();
            assert_eq!(cfgs.len(), 3);
            assert_eq!(cfgs[0].key.enclosing_type.as_deref(), Some("Service"));
            assert_eq!(cfgs[0].key.fn_name, "handler");
            assert_eq!(cfgs[1].key.enclosing_type.as_deref(), Some("Service"));
            assert_eq!(cfgs[1].key.fn_name, "process");
            let p = &cfgs[1];
            assert!(p.edges.iter().any(|e| e.kind == CfgEdgeKind::Continue));
            assert!(p.edges.iter().any(|e| e.kind == CfgEdgeKind::LoopBack));
            assert!(p
                .nodes
                .iter()
                .any(|n| matches!(n.kind, CfgNodeKind::ExceptionHandler { .. })));
            assert!(p
                .nodes
                .iter()
                .any(|n| matches!(n.kind, CfgNodeKind::FinallyBlock { .. })));
            assert!(p
                .edges
                .iter()
                .any(|e| e.kind == CfgEdgeKind::ExceptionFinally));
            assert_eq!(p.async_boundary_count(), 1);
            assert_eq!(p.normalized_error_exit_count(), 1); // throw

            // Verify TSX compiles and parses JSX component cleanly
            let tsx_src = br#"
export function Button(props: { label: string }) {
    return <button onClick={() => console.log("clicked")}>{props.label}</button>;
}
"#;
            let tsx_cfgs = extract_function_cfgs(SupportedLanguage::Tsx, tsx_src).unwrap();
            assert_eq!(tsx_cfgs.len(), 1);
            assert_eq!(tsx_cfgs[0].key.fn_name, "Button");
        }

        #[test]
        fn test_go_methods_defer_switch_select_goto_and_closures() {
            let src = br#"
package main

type Server struct{}

func (s *Server) Start(ch chan int, items []int) int {
    defer cleanup()
    _ = func() int {
        return 999
    }
    for _, v := range items {
        if v == 0 {
            continue
        }
        switch v {
        case 1:
            step1()
            fallthrough
        case 2:
            step2()
        default:
            goto done
        }
    }
    select {
    case x := <-ch:
        return x
    default:
        return 0
    }
done:
    return -1
}

func (s Server) Stop() {
    closeAll()
}
"#;
            let cfgs = extract_function_cfgs(SupportedLanguage::Go, src).unwrap();
            assert_eq!(cfgs.len(), 2);
            assert_eq!(cfgs[0].key.enclosing_type.as_deref(), Some("Server"));
            assert_eq!(cfgs[0].key.fn_name, "Start");
            assert_eq!(cfgs[1].key.enclosing_type.as_deref(), Some("Server"));
            assert_eq!(cfgs[1].key.fn_name, "Stop");

            let start = &cfgs[0];
            // Nested func_literal return must NOT leak into Start
            assert_eq!(start.non_error_guard_count(), 3);
            assert!(start.edges.iter().any(|e| e.kind == CfgEdgeKind::LoopBack));
            assert!(start.edges.iter().any(|e| e.kind == CfgEdgeKind::Continue));
            // `defer cleanup()` must appear at function exit (leading into Exit node), NOT inline
            let exit_id = 1;
            let defer_node = start
                .nodes
                .iter()
                .find(|n| match &n.kind {
                    CfgNodeKind::BasicBlock { calls, .. } => {
                        calls.iter().any(|c| c.starts_with("defer:"))
                    }
                    _ => false,
                })
                .expect("defer node should be present");
            assert!(
                start
                    .edges
                    .iter()
                    .any(|e| e.from == defer_node.id && e.to == exit_id),
                "defer node must feed into function Exit"
            );
            assert!(
                start
                    .edges
                    .iter()
                    .all(|e| !(e.to == exit_id && e.from != defer_node.id)),
                "all exits must route through defer node"
            );
        }

        #[test]
        fn test_parse_error_annotated_without_breaking_healthy_functions() {
            let src = br#"
function broken(a, {
    if (a {
        return 1;
}
function healthy(x) {
    if (x > 0) {
        return x;
    }
    return 0;
}
"#;
            let cfgs = extract_function_cfgs(SupportedLanguage::JavaScript, src).unwrap();
            let healthy = cfgs.iter().find(|c| c.key.fn_name == "healthy");
            assert!(
                healthy.is_some(),
                "healthy function should still be extracted alongside a broken function"
            );
            if let Some(h) = healthy {
                let has_err_marker = h.nodes.iter().any(|n| match &n.kind {
                    CfgNodeKind::BasicBlock { calls, .. } => {
                        calls.iter().any(|c| c == "<parse_error>")
                    }
                    _ => false,
                });
                assert!(!has_err_marker, "healthy function should not be flagged");
            }
        }

        #[test]
        fn test_ecmascript_try_catch_finally_throw_and_for_await_cfg() {
            let src = br#"
export async function streamItems(source) {
    try {
        for await (const item of source) {
            if (!item) {
                throw new Error("empty");
            }
        }
    } catch (err) {
        logError(err);
    } finally {
        cleanup();
    }
}
export function* gen(items) {
    for (const item of items) {
        yield item;
    }
}
"#;
            for lang in [
                SupportedLanguage::JavaScript,
                SupportedLanguage::TypeScript,
                SupportedLanguage::Tsx,
            ] {
                let cfgs = extract_function_cfgs(lang, src).unwrap();
                let stream = cfgs
                    .iter()
                    .find(|c| c.key.fn_name == "streamItems")
                    .unwrap_or_else(|| panic!("missing streamItems CFG for {lang}"));
                assert!(stream
                    .nodes
                    .iter()
                    .any(|n| matches!(n.kind, CfgNodeKind::ExceptionHandler { .. })));
                assert!(stream
                    .nodes
                    .iter()
                    .any(|n| matches!(n.kind, CfgNodeKind::FinallyBlock { .. })));
                assert!(stream
                    .edges
                    .iter()
                    .any(|e| e.kind == CfgEdgeKind::ExceptionRaise));
                assert!(stream
                    .edges
                    .iter()
                    .any(|e| e.kind == CfgEdgeKind::ExceptionFinally));
                assert!(stream
                    .edges
                    .iter()
                    .any(|e| e.kind == CfgEdgeKind::AsyncSuspend));
                assert_eq!(stream.normalized_error_exit_count(), 1);
                assert_eq!(stream.async_boundary_count(), 1);

                let gen = cfgs
                    .iter()
                    .find(|c| c.key.fn_name == "gen")
                    .unwrap_or_else(|| panic!("missing gen CFG for {lang}"));
                assert!(gen.nodes.iter().any(|n| match &n.kind {
                    CfgNodeKind::BasicBlock { calls, .. } => calls.iter().any(|c| c == "yield"),
                    _ => false,
                }));
            }
        }
    }
}
