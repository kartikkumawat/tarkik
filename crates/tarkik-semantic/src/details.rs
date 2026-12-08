//! Rich per-symbol developer intelligence extraction for Python and Rust.
//!
//! Extracts structured formal parameters (including defaults), call-site passed arguments,
//! intra-function control flow conditions/exits, route/CLI decorator bindings, and top-level
//! module execution calls using depth-bounded iterative Tree-sitter traversal.

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::HashMap;
use tarkik_core::{Confidence, FileId, Position, Span, StringInterner, SymbolId, SymbolKind};
use tarkik_language::{ParameterInfo, SupportedLanguage};
use tarkik_parser::ParsedFile;
use tree_sitter::Node;

use crate::analyzer::SemanticFileSummary;
use crate::reference::ReferenceKind;
use crate::symbol_table::SymbolTable;

const MAX_BODY_DEPTH: usize = 64;
const MAX_EXPR_CHARS: usize = 140;
const MAX_CONDITIONS_PER_FN: usize = 96;

/// Formal function parameter with optional type annotation and default expression.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParameterSpec {
    /// Identifier name of the parameter.
    pub name: String,
    /// Optional declared type annotation.
    pub type_annotation: Option<String>,
    /// Optional default argument expression.
    pub default_value: Option<String>,
    /// True when the parameter has no default value and is not `*args`/`**kwargs`/`self`.
    pub required: bool,
}

impl From<&ParameterInfo> for ParameterSpec {
    fn from(info: &ParameterInfo) -> Self {
        let trimmed_name = info.name.trim();
        let is_self_or_splat = trimmed_name == "self"
            || trimmed_name == "&self"
            || trimmed_name == "&mut self"
            || trimmed_name == "cls"
            || trimmed_name.starts_with('*');
        Self {
            name: info.name.clone(),
            type_annotation: info.type_annotation.clone(),
            default_value: info.default_value.clone(),
            required: info.default_value.is_none() && !is_self_or_splat,
        }
    }
}

/// Argument passed at a specific call site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassedArgument {
    /// Zero-based positional index at the call site.
    pub position: usize,
    /// Optional keyword argument name (e.g. `retry` in `fetch(url, retry=3)`).
    pub keyword: Option<String>,
    /// Raw compact expression passed by the caller.
    pub expression: String,
}

/// Call invocation extracted from a function body or module entrypoint, including passed arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CallSiteRecord {
    /// Linked reference ID matching [`crate::Reference::id`] when available.
    pub reference_id: Option<u64>,
    /// File containing the call site.
    pub file_id: FileId,
    /// Enclosing caller symbol (`None` for top-level module/script code).
    pub caller_symbol: Option<SymbolId>,
    /// Raw callee identifier or expression tail (e.g. `save_user`).
    pub callee_name: String,
    /// Raw receiver/qualifier if present (e.g. `service` in `service.save_user()`).
    pub receiver: Option<String>,
    /// Resolved target symbol if known.
    pub callee_symbol: Option<SymbolId>,
    /// Confidence tier for resolution (`Confirmed`, `Inferred`, or `Unresolved`).
    pub confidence: Confidence,
    /// 1-based line number of the call expression.
    pub line: u32,
    /// Source byte/position span of the call target.
    pub span: Span,
    /// Ordered positional and keyword arguments passed into the callee.
    pub passed_arguments: SmallVec<[PassedArgument; 4]>,
    /// Enclosing branch condition guarding this invocation (e.g. `if not email`, `else`, `case Ok(x)`).
    pub branch_condition: Option<String>,
    /// True if invoked inside Python's `if __name__ == "__main__":` guard or module top-level.
    pub is_module_entrypoint_call: bool,
}

/// Control-flow decision or exit classification inside a function body.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BranchKind {
    /// `if` condition branch.
    If,
    /// `elif` / `else if` condition branch.
    Elif,
    /// `else` fallback branch.
    Else,
    /// `match` pattern-matching block.
    Match,
    /// `case` / Rust match arm branch.
    CaseArm,
    /// `for` iteration loop.
    ForLoop,
    /// `while` conditional loop.
    WhileLoop,
    /// Unconditional `loop` (Rust).
    Loop,
    /// `try` block (Python).
    Try,
    /// `except` handler (Python).
    Except,
    /// `finally` cleanup block (Python).
    Finally,
    /// Explicit `return` statement or expression.
    EarlyReturn,
    /// Exception `raise` (Python).
    Raise,
    /// Rust error propagation (`?` operator).
    ErrorPropagate,
}

/// Single control-flow condition or exit step inside a function body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlFlowBranch {
    /// Kind of control-flow step.
    pub kind: BranchKind,
    /// Compact condition, loop header, or match pattern expression if applicable.
    pub condition: Option<String>,
    /// Compact preview of outcome/expression (e.g. `return Err(e)` or `raise ValueError(...)`).
    pub outcome: Option<String>,
    /// 1-based starting line number.
    pub line: u32,
    /// 1-based ending line number.
    pub end_line: u32,
    /// Nesting depth inside the function body (`0` = top-level in function).
    pub depth: u8,
}

/// Detected web route or CLI entrypoint metadata from decorators/attributes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteBinding {
    /// HTTP method (`GET`, `POST`, etc.), `ROUTE`, or `CLI_COMMAND`.
    pub kind: String,
    /// URL path or CLI command name if parsed.
    pub path: String,
    /// Framework hint (`FastAPI`, `Flask`, `Axum`, `Actix`, `Click`, `Typer`, `Clap`, etc.).
    pub framework: String,
}

/// Rich developer inspection payload for a single declared symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolDetails {
    /// Unique identifier of the symbol.
    pub symbol_id: SymbolId,
    /// File identifier declaring this symbol.
    pub file_id: FileId,
    /// Symbol kind classification.
    pub kind: SymbolKind,
    /// Structured parameters including defaults and types.
    pub parameters: SmallVec<[ParameterSpec; 4]>,
    /// Declared return type annotation if present.
    pub return_type: Option<String>,
    /// Decorators or Rust attributes attached to this declaration.
    pub decorators: SmallVec<[String; 2]>,
    /// Generic type/lifetime bounds if present.
    pub generics: Option<String>,
    /// True if function is `async`.
    pub is_async: bool,
    /// Route or CLI handler binding derived from decorators/attributes.
    pub route: Option<RouteBinding>,
    /// Extracted control-flow branches, conditions, loops, and exits.
    pub conditions: Vec<ControlFlowBranch>,
    /// 1-based start line.
    pub line: u32,
    /// 1-based end line.
    pub end_line: u32,
}

/// Rich syntactic and control-flow intelligence extracted for a single parsed file.
#[derive(Debug, Clone, Default)]
pub struct RichFileDetails {
    /// File identifier.
    pub file_id: FileId,
    /// Rich inspection details per symbol declared in this file.
    pub symbol_details: Vec<SymbolDetails>,
    /// All function/method call sites including passed arguments.
    pub call_sites: Vec<CallSiteRecord>,
    /// True if this file contains a Python `if __name__ == "__main__"` guard or `main` entrypoint.
    pub has_main_guard: bool,
}

/// Extracts rich developer details (`SymbolDetails` and `CallSiteRecord`s) from a parsed file.
///
/// Uses only iterative, depth-bounded Tree-sitter AST traversals so adversarial deep nesting
/// cannot overflow the native thread stack.
pub fn extract_rich_file_details(
    file_id: FileId,
    parsed: &ParsedFile,
    source: &[u8],
    semantic: &SemanticFileSummary,
    symbol_table: &SymbolTable,
    interner: &StringInterner,
) -> RichFileDetails {
    let lang = parsed.language;

    // Build fast span -> SymbolId index for declarations in this file
    let mut span_to_symbol: HashMap<(usize, usize), SymbolId> =
        HashMap::with_capacity(semantic.symbols.len());
    for sym in &semantic.symbols {
        span_to_symbol.insert(
            (sym.span.start.byte_offset, sym.span.end.byte_offset),
            sym.id,
        );
    }

    // Build fast span -> resolved Reference lookup
    let mut span_to_ref: HashMap<(usize, usize), (u64, Option<SymbolId>, Confidence)> =
        HashMap::with_capacity(semantic.references.len());
    for r in &semantic.references {
        if r.kind == ReferenceKind::Call {
            span_to_ref.insert(
                (r.span.start.byte_offset, r.span.end.byte_offset),
                (r.id, r.resolved_symbol, r.confidence),
            );
        }
    }

    // Map each declaration AST node (function_definition / function_item) by byte span
    let fn_nodes = collect_function_nodes(&parsed.tree.root_node());
    let mut symbol_details = Vec::with_capacity(parsed.declarations.len());
    let mut fn_spans: Vec<(usize, usize, SymbolId)> = Vec::new();

    for decl in &parsed.declarations {
        let Some(&sym_id) =
            span_to_symbol.get(&(decl.span.start.byte_offset, decl.span.end.byte_offset))
        else {
            continue;
        };

        let parameters: SmallVec<[ParameterSpec; 4]> =
            decl.parameters.iter().map(ParameterSpec::from).collect();
        let route = detect_route_binding(&decl.decorators, lang);

        let conditions = if matches!(decl.kind, SymbolKind::Function | SymbolKind::Method) {
            fn_spans.push((
                decl.span.start.byte_offset,
                decl.span.end.byte_offset,
                sym_id,
            ));
            if let Some(fn_node) =
                fn_nodes.get(&(decl.span.start.byte_offset, decl.span.end.byte_offset))
            {
                extract_control_flow(fn_node, source, lang)
            } else {
                Vec::default()
            }
        } else {
            Vec::default()
        };

        // Prefer symbol_table record line bounds
        let (line, end_line) = if let Some(rec) = symbol_table.get(sym_id) {
            (rec.span.start.line, rec.span.end.line)
        } else {
            (decl.span.start.line, decl.span.end.line)
        };

        symbol_details.push(SymbolDetails {
            symbol_id: sym_id,
            file_id,
            kind: decl.kind,
            parameters,
            return_type: decl.return_type.clone(),
            decorators: decl.decorators.clone(),
            generics: decl.generics.clone(),
            is_async: decl.is_async,
            route,
            conditions,
            line,
            end_line,
        });
    }

    // Sort spans by start offset for innermost caller matching
    fn_spans.sort_unstable_by_key(|(start, end, _)| (*start, *end));

    let (call_sites, has_main_guard) = extract_call_sites(
        file_id,
        &parsed.tree.root_node(),
        source,
        lang,
        &fn_spans,
        &span_to_ref,
        interner,
    );

    RichFileDetails {
        file_id,
        symbol_details,
        call_sites,
        has_main_guard,
    }
}

/// Refreshes resolved `callee_symbol` and `confidence` on `CallSiteRecord`s after cross-file resolution.
pub fn sync_call_sites_with_references(
    call_sites: &mut [CallSiteRecord],
    semantic: &SemanticFileSummary,
) {
    let mut ref_lookup: HashMap<u64, (Option<SymbolId>, Confidence)> =
        HashMap::with_capacity(semantic.references.len());
    for r in &semantic.references {
        ref_lookup.insert(r.id, (r.resolved_symbol, r.confidence));
    }
    for site in call_sites {
        if let Some(ref_id) = site.reference_id {
            if let Some(&(resolved, conf)) = ref_lookup.get(&ref_id) {
                site.callee_symbol = resolved;
                site.confidence = conf;
            }
        }
    }
}

fn collect_function_nodes<'tree>(root: &Node<'tree>) -> HashMap<(usize, usize), Node<'tree>> {
    let mut map = HashMap::new();
    let mut stack = Vec::with_capacity(64);
    stack.push((*root, 0usize));

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_BODY_DEPTH * 2 {
            continue;
        }
        let kind = node.kind();
        if kind == "function_definition" || kind == "function_item" {
            map.insert((node.start_byte(), node.end_byte()), node);
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            stack.push((child, depth + 1));
        }
    }
    map
}

fn extract_control_flow(
    fn_node: &Node<'_>,
    source: &[u8],
    lang: SupportedLanguage,
) -> Vec<ControlFlowBranch> {
    let body = match fn_node.child_by_field_name("body") {
        Some(b) => b,
        None => return Vec::new(),
    };

    let mut out = Vec::new();
    // Explicit stack of (node, logical_branch_depth, ast_depth)
    let mut stack: Vec<(Node<'_>, u8, usize)> = vec![(body, 0, 0)];

    while let Some((node, branch_depth, ast_depth)) = stack.pop() {
        if out.len() >= MAX_CONDITIONS_PER_FN || ast_depth > MAX_BODY_DEPTH {
            continue;
        }

        let kind = node.kind();
        // Do not descend into nested inner function/class definitions as part of outer function flow
        if ast_depth > 0
            && matches!(
                kind,
                "function_definition" | "function_item" | "class_definition"
            )
        {
            continue;
        }

        let start_line = (node.start_position().row + 1) as u32;
        let end_line = (node.end_position().row + 1) as u32;
        let mut next_branch_depth = branch_depth;

        match lang {
            SupportedLanguage::Python => match kind {
                "if_statement" => {
                    let cond = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source));
                    let outcome = node
                        .child_by_field_name("consequence")
                        .and_then(|b| first_outcome_preview(&b, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::If,
                        condition: cond,
                        outcome,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "elif_clause" => {
                    let cond = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source));
                    let outcome = node
                        .child_by_field_name("consequence")
                        .and_then(|b| first_outcome_preview(&b, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Elif,
                        condition: cond,
                        outcome,
                        line: start_line,
                        end_line,
                        depth: branch_depth.saturating_sub(1),
                    });
                }
                "else_clause" => {
                    let outcome = node
                        .child_by_field_name("body")
                        .and_then(|b| first_outcome_preview(&b, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Else,
                        condition: None,
                        outcome,
                        line: start_line,
                        end_line,
                        depth: branch_depth.saturating_sub(1),
                    });
                }
                "match_statement" => {
                    let subj = node
                        .child_by_field_name("subject")
                        .and_then(|s| compact_node_text(&s, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Match,
                        condition: subj,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "case_clause" => {
                    let mut pat_parts = Vec::with_capacity(2);
                    let mut cursor = node.walk();
                    for child in node.children(&mut cursor) {
                        let ck = child.kind();
                        if ck == "case_pattern" || ck == "guard" {
                            if let Some(txt) = compact_node_text(&child, source) {
                                pat_parts.push(txt);
                            }
                        }
                    }
                    let cond = if pat_parts.is_empty() {
                        None
                    } else {
                        Some(pat_parts.join(" "))
                    };
                    let outcome = node
                        .child_by_field_name("consequence")
                        .and_then(|b| first_outcome_preview(&b, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: cond,
                        outcome,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "for_statement" => {
                    let left = node
                        .child_by_field_name("left")
                        .and_then(|n| compact_node_text(&n, source));
                    let right = node
                        .child_by_field_name("right")
                        .and_then(|n| compact_node_text(&n, source));
                    let cond = match (left, right) {
                        (Some(l), Some(r)) => Some(format!("{l} in {r}")),
                        (Some(l), None) => Some(l),
                        _ => None,
                    };
                    out.push(ControlFlowBranch {
                        kind: BranchKind::ForLoop,
                        condition: cond,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "while_statement" => {
                    let cond = node
                        .child_by_field_name("condition")
                        .and_then(|n| compact_node_text(&n, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::WhileLoop,
                        condition: cond,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "try_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Try,
                        condition: None,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "except_clause" => {
                    let cond = compact_node_text(&node, source)
                        .map(|s| s.split(':').next().unwrap_or(&s).trim().to_string());
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Except,
                        condition: cond,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth.saturating_sub(1),
                    });
                }
                "finally_clause" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Finally,
                        condition: None,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth.saturating_sub(1),
                    });
                }
                "return_statement" => {
                    let preview = compact_node_text(&node, source);
                    out.push(ControlFlowBranch {
                        kind: BranchKind::EarlyReturn,
                        condition: None,
                        outcome: preview,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                "raise_statement" => {
                    let preview = compact_node_text(&node, source);
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Raise,
                        condition: None,
                        outcome: preview,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                _ => {}
            },
            SupportedLanguage::Rust => {
                match kind {
                    "if_expression" => {
                        let is_else_if = node.parent().is_some_and(|p| p.kind() == "else_clause");
                        let cond = node
                            .child_by_field_name("condition")
                            .and_then(|c| compact_node_text(&c, source));
                        let outcome = node
                            .child_by_field_name("consequence")
                            .and_then(|b| first_outcome_preview(&b, source));
                        out.push(ControlFlowBranch {
                            kind: if is_else_if {
                                BranchKind::Elif
                            } else {
                                BranchKind::If
                            },
                            condition: cond,
                            outcome,
                            line: start_line,
                            end_line,
                            depth: if is_else_if {
                                branch_depth.saturating_sub(1)
                            } else {
                                branch_depth
                            },
                        });
                        if !is_else_if {
                            next_branch_depth = branch_depth.saturating_add(1);
                        }
                    }
                    "else_clause" => {
                        // Skip emitting redundant `Else` when child is an `if_expression` (`else if`)
                        let has_if = node.child(1).is_some_and(|c| c.kind() == "if_expression");
                        if !has_if {
                            let outcome = first_outcome_preview(&node, source);
                            out.push(ControlFlowBranch {
                                kind: BranchKind::Else,
                                condition: None,
                                outcome,
                                line: start_line,
                                end_line,
                                depth: branch_depth.saturating_sub(1),
                            });
                        }
                    }
                    "match_expression" => {
                        let val = node
                            .child_by_field_name("value")
                            .and_then(|v| compact_node_text(&v, source));
                        out.push(ControlFlowBranch {
                            kind: BranchKind::Match,
                            condition: val,
                            outcome: None,
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                    "match_arm" => {
                        let pat = node
                            .child_by_field_name("pattern")
                            .and_then(|p| compact_node_text(&p, source));
                        let outcome = node
                            .child_by_field_name("value")
                            .and_then(|v| compact_node_text(&v, source));
                        out.push(ControlFlowBranch {
                            kind: BranchKind::CaseArm,
                            condition: pat,
                            outcome,
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                    "for_expression" => {
                        let pat = node
                            .child_by_field_name("pattern")
                            .and_then(|n| compact_node_text(&n, source));
                        let val = node
                            .child_by_field_name("value")
                            .and_then(|n| compact_node_text(&n, source));
                        let cond = match (pat, val) {
                            (Some(p), Some(v)) => Some(format!("{p} in {v}")),
                            (Some(p), None) => Some(p),
                            _ => None,
                        };
                        out.push(ControlFlowBranch {
                            kind: BranchKind::ForLoop,
                            condition: cond,
                            outcome: None,
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                    "while_expression" => {
                        let cond = node
                            .child_by_field_name("condition")
                            .and_then(|n| compact_node_text(&n, source));
                        out.push(ControlFlowBranch {
                            kind: BranchKind::WhileLoop,
                            condition: cond,
                            outcome: None,
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                    "loop_expression" => {
                        out.push(ControlFlowBranch {
                            kind: BranchKind::Loop,
                            condition: Some("loop".to_string()),
                            outcome: None,
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                    "return_expression" => {
                        out.push(ControlFlowBranch {
                            kind: BranchKind::EarlyReturn,
                            condition: None,
                            outcome: compact_node_text(&node, source),
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                    }
                    "try_expression" => {
                        out.push(ControlFlowBranch {
                            kind: BranchKind::ErrorPropagate,
                            condition: None,
                            outcome: compact_node_text(&node, source),
                            line: start_line,
                            end_line,
                            depth: branch_depth,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }

        // Push children in reverse so left-to-right source order is preserved cleanly
        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push((child, next_branch_depth, ast_depth + 1));
            }
        }
    }

    out
}

fn extract_call_sites(
    file_id: FileId,
    root: &Node<'_>,
    source: &[u8],
    lang: SupportedLanguage,
    fn_spans: &[(usize, usize, SymbolId)],
    span_to_ref: &HashMap<(usize, usize), (u64, Option<SymbolId>, Confidence)>,
    interner: &StringInterner,
) -> (Vec<CallSiteRecord>, bool) {
    let mut call_sites = Vec::new();
    let mut has_main_guard = false;
    let mut stack: Vec<(Node<'_>, usize, bool, Option<String>)> = vec![(*root, 0, false, None)];

    while let Some((node, depth, in_main_guard, branch_condition)) = stack.pop() {
        if depth > MAX_BODY_DEPTH * 3 {
            continue;
        }
        let kind = node.kind();

        let next_main_guard = if lang == SupportedLanguage::Python && kind == "if_statement" {
            let is_guard = node
                .child_by_field_name("condition")
                .and_then(|c| c.utf8_text(source).ok())
                .is_some_and(|txt| txt.contains("__name__") && txt.contains("__main__"));
            if is_guard {
                has_main_guard = true;
            }
            in_main_guard || is_guard
        } else {
            in_main_guard
        };

        if kind == "call_expression" || kind == "call" || kind == "macro_invocation" {
            let target_node = if kind == "macro_invocation" {
                node.child_by_field_name("macro").or_else(|| node.child(0))
            } else {
                node.child_by_field_name("function")
                    .or_else(|| node.child(0))
            };

            if let Some(target) = target_node {
                if let Ok(full_callee) = target.utf8_text(source) {
                    let (receiver, ident) = split_callee_target(full_callee);
                    if !ident.is_empty()
                        && ident
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_alphabetic() || c == '_')
                    {
                        let target_span = node_span(&target);
                        let caller_symbol = find_innermost_fn(fn_spans, target_span);
                        let passed_arguments = extract_passed_arguments(&node, source, lang);
                        let (reference_id, callee_symbol, confidence) = span_to_ref
                            .get(&(target_span.start.byte_offset, target_span.end.byte_offset))
                            .copied()
                            .map(|(rid, sym, conf)| (Some(rid), sym, conf))
                            .unwrap_or((None, None, Confidence::Unresolved));

                        // Keep variable interner synced cleanly when inspected later
                        let _ = interner.resolve_or_empty_hint(ident);

                        call_sites.push(CallSiteRecord {
                            reference_id,
                            file_id,
                            caller_symbol,
                            callee_name: ident.to_string(),
                            receiver,
                            callee_symbol,
                            confidence,
                            line: target_span.start.line,
                            span: target_span,
                            passed_arguments,
                            branch_condition: branch_condition.clone(),
                            is_module_entrypoint_call: caller_symbol.is_none()
                                && (next_main_guard || lang == SupportedLanguage::Python),
                        });
                    }
                }
            }
        }

        // Branch-aware AST children traversal so calls inherit their branch guard condition
        match lang {
            SupportedLanguage::Python => match kind {
                "if_statement" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        if alt.kind() == "elif_clause" {
                            stack.push((alt, depth + 1, next_main_guard, branch_condition.clone()));
                        } else {
                            stack.push((alt, depth + 1, next_main_guard, Some("else".to_string())));
                        }
                    }
                    if let Some(csq) = node.child_by_field_name("consequence") {
                        stack.push((
                            csq,
                            depth + 1,
                            next_main_guard,
                            Some(format!("if {cond_str}")),
                        ));
                    }
                    continue;
                }
                "elif_clause" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        if alt.kind() == "elif_clause" {
                            stack.push((alt, depth + 1, next_main_guard, branch_condition.clone()));
                        } else {
                            stack.push((alt, depth + 1, next_main_guard, Some("else".to_string())));
                        }
                    }
                    if let Some(csq) = node.child_by_field_name("consequence") {
                        stack.push((
                            csq,
                            depth + 1,
                            next_main_guard,
                            Some(format!("elif {cond_str}")),
                        ));
                    }
                    continue;
                }
                "else_clause" => {
                    if let Some(body) = node.child_by_field_name("body") {
                        stack.push((body, depth + 1, next_main_guard, Some("else".to_string())));
                    }
                    continue;
                }
                "case_clause" => {
                    let pat_str = node
                        .child(1)
                        .and_then(|p| compact_node_text(&p, source))
                        .unwrap_or_else(|| "pattern".to_string());
                    if let Some(body) = node.child_by_field_name("body") {
                        stack.push((
                            body,
                            depth + 1,
                            next_main_guard,
                            Some(format!("case {pat_str}")),
                        ));
                    }
                    continue;
                }
                "try_statement" => {
                    let mut cursor = node.walk();
                    for child in node.children(&mut cursor) {
                        let ck = child.kind();
                        if ck == "except_clause" {
                            let exc = compact_node_text(&child, source)
                                .map(|s| s.split(':').next().unwrap_or(&s).trim().to_string())
                                .unwrap_or_else(|| "except".to_string());
                            stack.push((child, depth + 1, next_main_guard, Some(exc)));
                        } else if ck == "finally_clause" {
                            stack.push((
                                child,
                                depth + 1,
                                next_main_guard,
                                Some("finally".to_string()),
                            ));
                        }
                    }
                    if let Some(body) = node.child_by_field_name("body") {
                        stack.push((body, depth + 1, next_main_guard, Some("try".to_string())));
                    }
                    continue;
                }
                _ => {}
            },
            SupportedLanguage::Rust => match kind {
                "if_expression" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        let is_else_if = alt.child(1).is_some_and(|c| c.kind() == "if_expression");
                        let branch_lbl = if is_else_if {
                            alt.child(1)
                                .and_then(|c| c.child_by_field_name("condition"))
                                .and_then(|c| compact_node_text(&c, source))
                                .map(|s| format!("else if {s}"))
                                .unwrap_or_else(|| "else if".to_string())
                        } else {
                            "else".to_string()
                        };
                        stack.push((alt, depth + 1, next_main_guard, Some(branch_lbl)));
                    }
                    if let Some(csq) = node.child_by_field_name("consequence") {
                        stack.push((
                            csq,
                            depth + 1,
                            next_main_guard,
                            Some(format!("if {cond_str}")),
                        ));
                    }
                    continue;
                }
                "else_clause" => {
                    let count = node.child_count();
                    for idx in (0..count).rev() {
                        if let Some(child) = node.child(idx) {
                            stack.push((
                                child,
                                depth + 1,
                                next_main_guard,
                                branch_condition.clone(),
                            ));
                        }
                    }
                    continue;
                }
                "match_arm" => {
                    let pat_str = node
                        .child_by_field_name("pattern")
                        .and_then(|p| compact_node_text(&p, source))
                        .unwrap_or_else(|| "_".to_string());
                    if let Some(val) = node.child_by_field_name("value") {
                        stack.push((
                            val,
                            depth + 1,
                            next_main_guard,
                            Some(format!("match {pat_str}")),
                        ));
                    }
                    continue;
                }
                _ => {}
            },
            _ => {}
        }

        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push((child, depth + 1, next_main_guard, branch_condition.clone()));
            }
        }
    }

    (call_sites, has_main_guard)
}

fn extract_passed_arguments(
    call_node: &Node<'_>,
    source: &[u8],
    lang: SupportedLanguage,
) -> SmallVec<[PassedArgument; 4]> {
    let args_node = match call_node.child_by_field_name("arguments") {
        Some(n) => n,
        None => return SmallVec::new(),
    };

    let mut args = SmallVec::new();
    let mut cursor = args_node.walk();
    let mut pos = 0usize;

    for child in args_node.children(&mut cursor) {
        let ck = child.kind();
        if matches!(ck, "(" | ")" | "," | "comment") {
            continue;
        }
        if lang == SupportedLanguage::Python && ck == "keyword_argument" {
            let kw = child
                .child_by_field_name("name")
                .and_then(|n| compact_node_text(&n, source));
            let val = child
                .child_by_field_name("value")
                .and_then(|n| compact_node_text(&n, source))
                .unwrap_or_else(|| "...".to_string());
            args.push(PassedArgument {
                position: pos,
                keyword: kw,
                expression: val,
            });
            pos += 1;
        } else if let Some(expr) = compact_node_text(&child, source) {
            args.push(PassedArgument {
                position: pos,
                keyword: None,
                expression: expr,
            });
            pos += 1;
        }
    }

    args
}

fn find_innermost_fn(fn_spans: &[(usize, usize, SymbolId)], span: Span) -> Option<SymbolId> {
    let t_start = span.start.byte_offset;
    let t_end = span.end.byte_offset;
    let part = fn_spans.partition_point(|(s, _, _)| *s <= t_start);
    let mut best: Option<(SymbolId, usize)> = None;

    for &(s, e, sym_id) in fn_spans[..part].iter().rev() {
        if e >= t_end {
            let len = e.saturating_sub(s);
            if best.is_none_or(|(_, b_len)| len < b_len) {
                best = Some((sym_id, len));
            }
        }
    }
    best.map(|(id, _)| id)
}

fn split_callee_target(raw: &str) -> (Option<String>, &str) {
    let trimmed = raw.trim().trim_end_matches('!');
    if let Some((recv, name)) = trimmed.rsplit_once("::") {
        (Some(recv.trim().to_string()), name.trim())
    } else if let Some((recv, name)) = trimmed.rsplit_once('.') {
        (Some(recv.trim().to_string()), name.trim())
    } else {
        (None, trimmed)
    }
}

fn detect_route_binding(decorators: &[String], lang: SupportedLanguage) -> Option<RouteBinding> {
    for raw in decorators {
        let lower = raw.to_ascii_lowercase();
        let quoted_path = extract_first_quoted(raw);

        match lang {
            SupportedLanguage::Python => {
                for method in ["get", "post", "put", "delete", "patch", "options", "head"] {
                    let needle = format!(".{method}(");
                    if lower.contains(&needle) {
                        let framework = if lower.contains("router") {
                            "FastAPI Router"
                        } else {
                            "FastAPI/Flask"
                        };
                        return Some(RouteBinding {
                            kind: method.to_ascii_uppercase(),
                            path: quoted_path.unwrap_or_else(|| "/".to_string()),
                            framework: framework.to_string(),
                        });
                    }
                }
                if lower.contains(".route(") || lower.contains(".api_route(") {
                    return Some(RouteBinding {
                        kind: "ROUTE".to_string(),
                        path: quoted_path.unwrap_or_else(|| "/".to_string()),
                        framework: "Python Web".to_string(),
                    });
                }
                if lower.contains(".command(") || lower.ends_with(".command") {
                    return Some(RouteBinding {
                        kind: "CLI_COMMAND".to_string(),
                        path: quoted_path.unwrap_or_else(|| "command".to_string()),
                        framework: if lower.contains("typer") {
                            "Typer"
                        } else {
                            "Click"
                        }
                        .to_string(),
                    });
                }
            }
            SupportedLanguage::Rust => {
                for method in ["get", "post", "put", "delete", "patch"] {
                    if lower.contains(&format!("#[{method}("))
                        || lower.contains(&format!("::{method}("))
                    {
                        return Some(RouteBinding {
                            kind: method.to_ascii_uppercase(),
                            path: quoted_path.unwrap_or_else(|| "/".to_string()),
                            framework: "Rust Web".to_string(),
                        });
                    }
                }
                if lower.contains("#[command") {
                    return Some(RouteBinding {
                        kind: "CLI_COMMAND".to_string(),
                        path: quoted_path.unwrap_or_else(|| "cli".to_string()),
                        framework: "Clap".to_string(),
                    });
                }
            }
            _ => {}
        }
    }
    None
}

fn extract_first_quoted(text: &str) -> Option<String> {
    for quote in ['"', '\''] {
        if let Some(start) = text.find(quote) {
            let rest = &text[start + 1..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn first_outcome_preview(block: &Node<'_>, source: &[u8]) -> Option<String> {
    let mut cursor = block.walk();
    for child in block.children(&mut cursor) {
        let kind = child.kind();
        if matches!(
            kind,
            "return_statement" | "return_expression" | "raise_statement" | "expression_statement"
        ) {
            if let Some(txt) = compact_node_text(&child, source) {
                return Some(txt);
            }
        }
    }
    None
}

pub(crate) fn compact_node_text(node: &Node<'_>, source: &[u8]) -> Option<String> {
    let raw = node.utf8_text(source).ok()?;
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= MAX_EXPR_CHARS {
        Some(collapsed)
    } else {
        let truncated: String = collapsed.chars().take(MAX_EXPR_CHARS - 3).collect();
        Some(format!("{truncated}..."))
    }
}

#[inline]
fn node_span(node: &Node<'_>) -> Span {
    let s = node.start_position();
    let e = node.end_position();
    Span::new(
        Position::new((s.row + 1) as u32, (s.column + 1) as u32, node.start_byte()),
        Position::new((e.row + 1) as u32, (e.column + 1) as u32, node.end_byte()),
    )
}

trait InternerHintExt {
    fn resolve_or_empty_hint(&self, _ident: &str) -> Option<()>;
}

impl InternerHintExt for StringInterner {
    fn resolve_or_empty_hint(&self, _ident: &str) -> Option<()> {
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::SemanticAnalyzer;
    use std::sync::Arc;
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

    #[test]
    fn test_python_defaults_args_conditions_and_route_extraction() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
@app.post("/orders")
async def create_order(user_id: int, priority: str = "normal", dry_run: bool = False) -> dict:
    """Validates and creates an order."""
    if priority == "urgent":
        notify_admin(user_id, level=5)
    elif dry_run:
        return {"status": "skipped"}
    else:
        save_order(user_id, priority)
    return {"ok": True}

def save_order(user_id: int, priority: str = "normal"):
    pass

def notify_admin(user_id: int, level: int = 1):
    pass

if __name__ == "__main__":
    create_order(42, priority="urgent")
"#;

        let file_id = FileId::new(1);
        let parsed = pool
            .parse_source(SupportedLanguage::Python, code)
            .expect("parse");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        assert!(details.has_main_guard);
        let create_det = details
            .symbol_details
            .iter()
            .find(|d| d.route.is_some())
            .expect("route detected on create_order");
        assert_eq!(
            create_det.route.as_ref().map(|r| r.kind.as_str()),
            Some("POST")
        );
        assert_eq!(
            create_det.route.as_ref().map(|r| r.path.as_str()),
            Some("/orders")
        );
        assert_eq!(create_det.parameters.len(), 3);
        assert!(create_det.parameters[0].required);
        assert_eq!(
            create_det.parameters[1].default_value.as_deref(),
            Some("\"normal\"")
        );
        assert!(!create_det.parameters[1].required);
        assert_eq!(
            create_det.parameters[2].default_value.as_deref(),
            Some("False")
        );

        // Conditions check: if, elif, else, return
        assert!(create_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::If));
        assert!(create_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::Elif));
        assert!(create_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::Else));
        assert!(create_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::EarlyReturn));

        // Call-site arguments check
        let notify_call = details
            .call_sites
            .iter()
            .find(|c| c.callee_name == "notify_admin")
            .expect("notify_admin call site");
        assert_eq!(notify_call.passed_arguments.len(), 2);
        assert_eq!(notify_call.passed_arguments[0].expression, "user_id");
        assert_eq!(
            notify_call.passed_arguments[1].keyword.as_deref(),
            Some("level")
        );
        assert_eq!(notify_call.passed_arguments[1].expression, "5");

        let main_call = details
            .call_sites
            .iter()
            .find(|c| c.is_module_entrypoint_call && c.callee_name == "create_order")
            .expect("__main__ call site");
        assert_eq!(main_call.passed_arguments[0].expression, "42");
        assert_eq!(
            main_call.passed_arguments[1].keyword.as_deref(),
            Some("priority")
        );
    }

    #[test]
    fn test_rust_conditions_and_error_propagation() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
pub fn verify_token(token: &str) -> Result<bool, String> {
    if token.is_empty() {
        return Err("empty".to_string());
    }
    match parse_claims(token)? {
        Some(role) => Ok(role == "admin"),
        None => Ok(false),
    }
}

fn parse_claims(raw: &str) -> Result<Option<&str>, String> {
    Ok(Some(raw))
}
"#;
        let file_id = FileId::new(2);
        let parsed = pool
            .parse_source(SupportedLanguage::Rust, code)
            .expect("parse");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        let verify_det = details
            .symbol_details
            .iter()
            .find(|d| d.parameters.iter().any(|p| p.name == "token"))
            .expect("verify_token details");
        assert!(verify_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::If));
        assert!(verify_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::EarlyReturn));
        assert!(verify_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::Match));
        assert!(verify_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::CaseArm));
        assert!(verify_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::ErrorPropagate));
    }
}
