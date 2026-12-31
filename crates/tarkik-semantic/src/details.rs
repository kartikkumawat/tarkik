//! Rich per-symbol developer intelligence extraction for Python, Rust, JS, TS, TSX, and Go.
//!
//! Extracts structured formal parameters (including defaults), call-site passed arguments,
//! distinct JSX component invocations, intra-function control flow conditions/exits,
//! route/CLI decorator bindings, and top-level module execution calls using depth-bounded
//! iterative Tree-sitter traversal.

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
            || trimmed_name.starts_with('*')
            || trimmed_name.starts_with("...");
        let is_go_variadic = info
            .type_annotation
            .as_deref()
            .is_some_and(|t| t.trim_start().starts_with("..."));
        Self {
            name: info.name.clone(),
            type_annotation: info.type_annotation.clone(),
            default_value: info.default_value.clone(),
            required: info.default_value.is_none() && !is_self_or_splat && !is_go_variadic,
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

/// Prop attribute passed to a JSX component invocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentProp {
    /// Prop attribute name (or `"..."` for spread attributes like `{...props}`).
    pub name: String,
    /// Compact prop value expression (`None` for boolean shorthand props like `active`).
    pub value: Option<String>,
    /// True when the attribute uses JSX spread syntax (`{...props}`).
    pub is_spread: bool,
}

/// Distinct JSX component invocation record (e.g. `<UserCard user={user} active={true} />`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentCallSiteRecord {
    /// Linked reference ID matching [`crate::Reference::id`] when available.
    pub reference_id: Option<u64>,
    /// File containing the JSX invocation.
    pub file_id: FileId,
    /// Enclosing caller symbol (`None` for module top-level JSX).
    pub caller_symbol: Option<SymbolId>,
    /// Component identifier or tail name (e.g. `UserCard`, or `Button` in `<UI.Button />`).
    pub component_name: String,
    /// Optional member receiver/namespace (e.g. `UI` in `<UI.Button />`).
    pub receiver: Option<String>,
    /// Resolved component symbol if known.
    pub component_symbol: Option<SymbolId>,
    /// Confidence tier for resolution (`Confirmed`, `Inferred`, or `Unresolved`).
    pub confidence: Confidence,
    /// 1-based line number of the JSX opening or self-closing tag.
    pub line: u32,
    /// Source byte/position span of the JSX component tag name.
    pub span: Span,
    /// Ordered props/attributes passed into the component.
    pub props: SmallVec<[ComponentProp; 4]>,
    /// True for self-closing tags (e.g. `<UserCard />`).
    pub is_self_closing: bool,
    /// Enclosing branch condition guarding this JSX invocation.
    pub branch_condition: Option<String>,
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
    /// `match` / `switch` / `select` branching block.
    Match,
    /// `case` / Rust match arm / switch or select case branch.
    CaseArm,
    /// `for` / `for..in` / `for..of` / Go `range` iteration loop.
    ForLoop,
    /// `while` / `do..while` conditional loop.
    WhileLoop,
    /// Unconditional `loop` (Rust).
    Loop,
    /// `try` block (Python / JS / TS).
    Try,
    /// `except` / `catch` handler (Python / JS / TS).
    Except,
    /// `finally` cleanup block (Python / JS / TS).
    Finally,
    /// Explicit `return` statement or expression.
    EarlyReturn,
    /// Exception `raise` / `throw` (Python / JS / TS).
    Raise,
    /// Rust error propagation (`?` operator).
    ErrorPropagate,
    /// Go `defer` scheduled call.
    Defer,
    /// Go `go` goroutine launch.
    GoRoutine,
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
    /// Distinct JSX component invocation sites (`<UserCard ... />`).
    pub component_call_sites: Vec<ComponentCallSiteRecord>,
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

    let (call_sites, component_call_sites, has_main_guard) = extract_call_sites(
        file_id,
        &parsed.tree.root_node(),
        source,
        lang,
        &fn_spans,
        &span_to_ref,
        interner,
    );

    attach_call_site_route_bindings(
        &mut symbol_details,
        &call_sites,
        symbol_table,
        interner,
        lang,
    );

    RichFileDetails {
        file_id,
        symbol_details,
        call_sites,
        component_call_sites,
        has_main_guard,
    }
}

/// Attaches HTTP route bindings discovered from call-site registrations in JS/TS/TSX
/// (Express/Fastify/Hono) and Go (`chi` / `net/http`) to matching declared handler symbols.
fn attach_call_site_route_bindings(
    symbol_details: &mut [SymbolDetails],
    call_sites: &[CallSiteRecord],
    symbol_table: &SymbolTable,
    interner: &StringInterner,
    lang: SupportedLanguage,
) {
    if !matches!(
        lang,
        SupportedLanguage::JavaScript
            | SupportedLanguage::Tsx
            | SupportedLanguage::TypeScript
            | SupportedLanguage::Go
    ) {
        return;
    }

    let mut name_to_idx: HashMap<String, usize> = HashMap::new();
    for (idx, det) in symbol_details.iter().enumerate() {
        if det.route.is_some() {
            continue;
        }
        if let Some(rec) = symbol_table.get(det.symbol_id) {
            if let Some(name) = interner.resolve(rec.name) {
                name_to_idx.entry(name.to_string()).or_insert(idx);
            }
        }
    }
    if name_to_idx.is_empty() {
        return;
    }

    for call in call_sites {
        let Some(ref receiver) = call.receiver else {
            continue;
        };
        let Some((method_kind, framework)) =
            classify_route_registration(receiver, &call.callee_name, lang)
        else {
            continue;
        };
        let Some(first_arg) = call.passed_arguments.first() else {
            continue;
        };
        // Support:
        // - Standard path first arg: `app.get("/users/:id", mw, validator(s), handler)`
        // - Go 1.22+ method-prefixed net/http: `mux.HandleFunc("GET /items/{id}", handler)`
        // - Pathless middleware: `app.use(authMiddleware)`, `r.Use(loggingMiddleware)`
        let (resolved_kind, path, handler_start_idx) =
            if let Some(raw_path) = extract_first_quoted(&first_arg.expression) {
                if let Some((m, p)) = parse_go_method_prefixed_pattern(&raw_path, lang) {
                    (m, p, 1)
                } else if raw_path.starts_with('/') {
                    (method_kind, raw_path, 1)
                } else {
                    continue;
                }
            } else if method_kind == "MIDDLEWARE" {
                ("MIDDLEWARE", "/*".to_string(), 0)
            } else {
                continue;
            };

        // Walk backward from last arg so middleware / validator wrappers before the final
        // handler (e.g. `validate(schema)`, `zValidator("json", s)`) don't hide the handler.
        for arg in call.passed_arguments.iter().skip(handler_start_idx).rev() {
            let candidate = arg.expression.trim();
            if let Some(&det_idx) = name_to_idx.get(candidate) {
                if symbol_details[det_idx].route.is_none() {
                    symbol_details[det_idx].route = Some(RouteBinding {
                        kind: resolved_kind.to_string(),
                        path: path.clone(),
                        framework: framework.to_string(),
                    });
                }
                break;
            }
        }
    }
}

fn parse_go_method_prefixed_pattern(
    raw: &str,
    lang: SupportedLanguage,
) -> Option<(&'static str, String)> {
    if lang != SupportedLanguage::Go {
        return None;
    }
    let (method, path) = raw.trim().split_once(' ')?;
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }
    let kind = match method.trim().to_ascii_uppercase().as_str() {
        "GET" => "GET",
        "POST" => "POST",
        "PUT" => "PUT",
        "DELETE" => "DELETE",
        "PATCH" => "PATCH",
        "OPTIONS" => "OPTIONS",
        "HEAD" => "HEAD",
        _ => return None,
    };
    Some((kind, path.to_string()))
}

fn classify_route_registration(
    receiver: &str,
    callee: &str,
    lang: SupportedLanguage,
) -> Option<(&'static str, &'static str)> {
    let recv_lower = receiver.to_ascii_lowercase();
    let method_lower = callee.to_ascii_lowercase();
    match lang {
        SupportedLanguage::JavaScript | SupportedLanguage::Tsx | SupportedLanguage::TypeScript => {
            let is_router_recv = matches!(
                recv_lower.as_str(),
                "app" | "router" | "server" | "fastify" | "hono" | "api"
            ) || recv_lower.ends_with("router")
                || recv_lower.ends_with("app");
            if !is_router_recv {
                return None;
            }
            let kind = match method_lower.as_str() {
                "get" => "GET",
                "post" => "POST",
                "put" => "PUT",
                "delete" => "DELETE",
                "patch" => "PATCH",
                "options" => "OPTIONS",
                "head" => "HEAD",
                "all" => "ROUTE",
                "use" => "MIDDLEWARE",
                _ => return None,
            };
            Some((kind, "Express/Fastify/Hono"))
        }
        SupportedLanguage::Go => {
            if matches!(callee, "HandleFunc" | "Handle")
                && (recv_lower == "http" || recv_lower.ends_with("mux"))
            {
                return Some(("ROUTE", "Go net/http"));
            }
            let is_router_recv = matches!(
                recv_lower.as_str(),
                "r" | "router" | "mux" | "api" | "group"
            ) || recv_lower.ends_with("router")
                || recv_lower.ends_with("mux");
            if !is_router_recv {
                return None;
            }
            let kind = match method_lower.as_str() {
                "get" => "GET",
                "post" => "POST",
                "put" => "PUT",
                "delete" => "DELETE",
                "patch" => "PATCH",
                "options" => "OPTIONS",
                "head" => "HEAD",
                "handlefunc" | "handle" => "ROUTE",
                "use" | "with" => "MIDDLEWARE",
                _ => return None,
            };
            Some((kind, "Go chi/Router"))
        }
        _ => None,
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

/// Refreshes resolved `component_symbol` and `confidence` on `ComponentCallSiteRecord`s after cross-file resolution.
pub fn sync_component_call_sites_with_references(
    component_call_sites: &mut [ComponentCallSiteRecord],
    semantic: &SemanticFileSummary,
) {
    let mut ref_lookup: HashMap<u64, (Option<SymbolId>, Confidence)> =
        HashMap::with_capacity(semantic.references.len());
    for r in &semantic.references {
        ref_lookup.insert(r.id, (r.resolved_symbol, r.confidence));
    }
    for site in component_call_sites {
        if let Some(ref_id) = site.reference_id {
            if let Some(&(resolved, conf)) = ref_lookup.get(&ref_id) {
                site.component_symbol = resolved;
                site.confidence = conf;
            }
        }
    }
}

#[inline]
fn is_ecmascript(lang: SupportedLanguage) -> bool {
    matches!(
        lang,
        SupportedLanguage::JavaScript | SupportedLanguage::TypeScript | SupportedLanguage::Tsx
    )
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
        if matches!(
            kind,
            "function_definition"
                | "function_item"
                | "function_declaration"
                | "generator_function_declaration"
                | "function_expression"
                | "generator_function"
                | "arrow_function"
                | "method_definition"
                | "method_declaration"
        ) {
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
                "function_definition"
                    | "function_item"
                    | "class_definition"
                    | "function_declaration"
                    | "generator_function_declaration"
                    | "function_expression"
                    | "generator_function"
                    | "arrow_function"
                    | "method_definition"
                    | "class_declaration"
                    | "abstract_class_declaration"
                    | "method_declaration"
                    | "func_literal"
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
            SupportedLanguage::JavaScript
            | SupportedLanguage::TypeScript
            | SupportedLanguage::Tsx => match kind {
                "if_statement" => {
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
                    let has_if = node
                        .named_child(0)
                        .is_some_and(|c| c.kind() == "if_statement");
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
                "ternary_expression" => {
                    let cond = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source));
                    let consequence = node
                        .child_by_field_name("consequence")
                        .and_then(|c| compact_node_text(&c, source));
                    let alternative = node
                        .child_by_field_name("alternative")
                        .and_then(|c| compact_node_text(&c, source));
                    let outcome = match (consequence, alternative) {
                        (Some(t), Some(f)) => Some(format!("{t} : {f}")),
                        (Some(t), None) => Some(t),
                        _ => None,
                    };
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
                "for_statement" => {
                    let cond = compact_header_before_body(&node, source, "for");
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
                "for_in_statement" => {
                    let left = node
                        .child_by_field_name("left")
                        .and_then(|n| compact_node_text(&n, source));
                    let op = node
                        .child_by_field_name("operator")
                        .and_then(|n| compact_node_text(&n, source))
                        .unwrap_or_else(|| "in".to_string());
                    let right = node
                        .child_by_field_name("right")
                        .and_then(|n| compact_node_text(&n, source));
                    let cond = match (left, right) {
                        (Some(l), Some(r)) => Some(format!("{l} {op} {r}")),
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
                "while_statement" | "do_statement" => {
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
                "switch_statement" => {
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
                "switch_case" => {
                    let val = node
                        .child_by_field_name("value")
                        .and_then(|v| compact_node_text(&v, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: val,
                        outcome: first_outcome_preview(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "switch_default" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: Some("default".to_string()),
                        outcome: first_outcome_preview(&node, source),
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
                "catch_clause" => {
                    let cond = node
                        .child_by_field_name("parameter")
                        .and_then(|p| compact_node_text(&p, source))
                        .map(|p| format!("catch ({p})"))
                        .or_else(|| Some("catch".to_string()));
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
                "throw_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Raise,
                        condition: None,
                        outcome: compact_node_text(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                "return_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::EarlyReturn,
                        condition: None,
                        outcome: compact_node_text(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                _ => {}
            },
            SupportedLanguage::Go => match kind {
                "if_statement" => {
                    let is_else_if = node.parent().is_some_and(|p| {
                        p.kind() == "if_statement"
                            && p.child_by_field_name("alternative")
                                .is_some_and(|alt| alt.id() == node.id())
                    });
                    let init = node
                        .child_by_field_name("initializer")
                        .and_then(|n| compact_node_text(&n, source));
                    let cond = node
                        .child_by_field_name("condition")
                        .and_then(|n| compact_node_text(&n, source));
                    let full_cond = match (init, cond) {
                        (Some(i), Some(c)) => Some(format!("{i}; {c}")),
                        (None, Some(c)) => Some(c),
                        (Some(i), None) => Some(i),
                        (None, None) => None,
                    };
                    let outcome = node
                        .child_by_field_name("consequence")
                        .and_then(|b| first_outcome_preview(&b, source));
                    out.push(ControlFlowBranch {
                        kind: if is_else_if {
                            BranchKind::Elif
                        } else {
                            BranchKind::If
                        },
                        condition: full_cond,
                        outcome,
                        line: start_line,
                        end_line,
                        depth: if is_else_if {
                            branch_depth.saturating_sub(1)
                        } else {
                            branch_depth
                        },
                    });
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        if alt.kind() == "block" {
                            let alt_start = (alt.start_position().row + 1) as u32;
                            let alt_end = (alt.end_position().row + 1) as u32;
                            out.push(ControlFlowBranch {
                                kind: BranchKind::Else,
                                condition: None,
                                outcome: first_outcome_preview(&alt, source),
                                line: alt_start,
                                end_line: alt_end,
                                depth: if is_else_if {
                                    branch_depth.saturating_sub(1)
                                } else {
                                    branch_depth
                                },
                            });
                        }
                    }
                    if !is_else_if {
                        next_branch_depth = branch_depth.saturating_add(1);
                    }
                }
                "for_statement" => {
                    let cond = compact_header_before_body(&node, source, "for");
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
                "expression_switch_statement" | "type_switch_statement" => {
                    let cond = compact_header_before_body(&node, source, "switch");
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Match,
                        condition: cond,
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "select_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Match,
                        condition: Some("select".to_string()),
                        outcome: None,
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "expression_case" | "type_case" => {
                    let val = node
                        .child_by_field_name("value")
                        .or_else(|| node.child_by_field_name("type"))
                        .and_then(|v| compact_node_text(&v, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: val,
                        outcome: first_outcome_preview(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "communication_case" => {
                    let comm = node
                        .child_by_field_name("communication")
                        .and_then(|c| compact_node_text(&c, source));
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: comm,
                        outcome: first_outcome_preview(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "default_case" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::CaseArm,
                        condition: Some("default".to_string()),
                        outcome: first_outcome_preview(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                    next_branch_depth = branch_depth.saturating_add(1);
                }
                "defer_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::Defer,
                        condition: None,
                        outcome: compact_node_text(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                "go_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::GoRoutine,
                        condition: None,
                        outcome: compact_node_text(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                "return_statement" => {
                    out.push(ControlFlowBranch {
                        kind: BranchKind::EarlyReturn,
                        condition: None,
                        outcome: compact_node_text(&node, source),
                        line: start_line,
                        end_line,
                        depth: branch_depth,
                    });
                }
                _ => {}
            },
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
) -> (Vec<CallSiteRecord>, Vec<ComponentCallSiteRecord>, bool) {
    let mut call_sites = Vec::new();
    let mut component_call_sites = Vec::new();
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

        // JSX component invocations are recorded distinctly rather than as ordinary JS calls.
        if is_ecmascript(lang) && matches!(kind, "jsx_opening_element" | "jsx_self_closing_element")
        {
            if let Some(name_node) = node.child_by_field_name("name") {
                if let Some((receiver, component_name)) =
                    extract_jsx_component_target(&name_node, source)
                {
                    let target_span = node_span(&name_node);
                    let caller_symbol = find_innermost_fn(fn_spans, target_span);
                    let props = extract_jsx_props(&node, source);
                    let (reference_id, component_symbol, confidence) =
                        lookup_ref_for_target(&name_node, target_span, span_to_ref);
                    component_call_sites.push(ComponentCallSiteRecord {
                        reference_id,
                        file_id,
                        caller_symbol,
                        component_name,
                        receiver,
                        component_symbol,
                        confidence,
                        line: target_span.start.line,
                        span: target_span,
                        props,
                        is_self_closing: kind == "jsx_self_closing_element",
                        branch_condition: branch_condition.clone(),
                    });
                }
            }
        } else if kind == "call_expression"
            || kind == "call"
            || kind == "macro_invocation"
            || (is_ecmascript(lang) && kind == "new_expression")
        {
            let target_node = if kind == "macro_invocation" {
                node.child_by_field_name("macro").or_else(|| node.child(0))
            } else if kind == "new_expression" {
                node.child_by_field_name("constructor")
                    .or_else(|| node.named_child(0))
            } else {
                node.child_by_field_name("function")
                    .or_else(|| node.child(0))
            };

            if let Some(target) = target_node {
                // Skip dynamic `import("./mod")` loader keyword in JS/TS.
                if is_ecmascript(lang) && target.kind() == "import" {
                    // Still descend into arguments below.
                } else if let Some((receiver, ident)) = extract_callee_target(&target, source, lang)
                {
                    let target_span = node_span(&target);
                    let caller_symbol = find_innermost_fn(fn_spans, target_span);
                    let passed_arguments = extract_passed_arguments(&node, source, lang);
                    let (reference_id, callee_symbol, confidence) =
                        lookup_ref_for_target(&target, target_span, span_to_ref);

                    // Keep variable interner synced cleanly when inspected later
                    let _ = interner.resolve_or_empty_hint(&ident);

                    call_sites.push(CallSiteRecord {
                        reference_id,
                        file_id,
                        caller_symbol,
                        callee_name: ident,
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
            SupportedLanguage::JavaScript
            | SupportedLanguage::TypeScript
            | SupportedLanguage::Tsx => match kind {
                "if_statement" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        let is_else_if = alt
                            .named_child(0)
                            .is_some_and(|c| c.kind() == "if_statement");
                        let branch_lbl = if is_else_if {
                            alt.named_child(0)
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
                "ternary_expression" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        stack.push((
                            alt,
                            depth + 1,
                            next_main_guard,
                            Some(format!("{cond_str} ? false")),
                        ));
                    }
                    if let Some(csq) = node.child_by_field_name("consequence") {
                        stack.push((
                            csq,
                            depth + 1,
                            next_main_guard,
                            Some(format!("{cond_str} ? true")),
                        ));
                    }
                    continue;
                }
                "switch_case" => {
                    let val_str = node
                        .child_by_field_name("value")
                        .and_then(|v| compact_node_text(&v, source))
                        .unwrap_or_else(|| "case".to_string());
                    let count = node.child_count();
                    for idx in (0..count).rev() {
                        if let Some(child) = node.child(idx) {
                            stack.push((
                                child,
                                depth + 1,
                                next_main_guard,
                                Some(format!("case {val_str}")),
                            ));
                        }
                    }
                    continue;
                }
                "switch_default" => {
                    let count = node.child_count();
                    for idx in (0..count).rev() {
                        if let Some(child) = node.child(idx) {
                            stack.push((
                                child,
                                depth + 1,
                                next_main_guard,
                                Some("default".to_string()),
                            ));
                        }
                    }
                    continue;
                }
                "try_statement" => {
                    if let Some(fin) = node.child_by_field_name("finalizer") {
                        stack.push((fin, depth + 1, next_main_guard, Some("finally".to_string())));
                    }
                    if let Some(handler) = node.child_by_field_name("handler") {
                        let lbl = handler
                            .child_by_field_name("parameter")
                            .and_then(|p| compact_node_text(&p, source))
                            .map(|p| format!("catch ({p})"))
                            .unwrap_or_else(|| "catch".to_string());
                        stack.push((handler, depth + 1, next_main_guard, Some(lbl)));
                    }
                    if let Some(body) = node.child_by_field_name("body") {
                        stack.push((body, depth + 1, next_main_guard, Some("try".to_string())));
                    }
                    continue;
                }
                _ => {}
            },
            SupportedLanguage::Go => match kind {
                "if_statement" => {
                    let cond_str = node
                        .child_by_field_name("condition")
                        .and_then(|c| compact_node_text(&c, source))
                        .unwrap_or_else(|| "condition".to_string());
                    if let Some(alt) = node.child_by_field_name("alternative") {
                        let branch_lbl = if alt.kind() == "if_statement" {
                            alt.child_by_field_name("condition")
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
                "expression_case" | "type_case" | "communication_case" => {
                    let lbl = node
                        .child_by_field_name("value")
                        .or_else(|| node.child_by_field_name("type"))
                        .or_else(|| node.child_by_field_name("communication"))
                        .and_then(|v| compact_node_text(&v, source))
                        .map(|s| format!("case {s}"))
                        .unwrap_or_else(|| "case".to_string());
                    let count = node.child_count();
                    for idx in (0..count).rev() {
                        if let Some(child) = node.child(idx) {
                            stack.push((child, depth + 1, next_main_guard, Some(lbl.clone())));
                        }
                    }
                    continue;
                }
                "default_case" => {
                    let count = node.child_count();
                    for idx in (0..count).rev() {
                        if let Some(child) = node.child(idx) {
                            stack.push((
                                child,
                                depth + 1,
                                next_main_guard,
                                Some("default".to_string()),
                            ));
                        }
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

    (call_sites, component_call_sites, has_main_guard)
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
    } else if let Some((recv, name)) = trimmed.rsplit_once("?.") {
        (Some(recv.trim().to_string()), name.trim())
    } else if let Some((recv, name)) = trimmed.rsplit_once('.') {
        (Some(recv.trim().to_string()), name.trim())
    } else {
        (None, trimmed)
    }
}

fn lookup_ref_for_target(
    target: &Node<'_>,
    target_span: Span,
    span_to_ref: &HashMap<(usize, usize), (u64, Option<SymbolId>, Confidence)>,
) -> (Option<u64>, Option<SymbolId>, Confidence) {
    if let Some(&(rid, sym, conf)) =
        span_to_ref.get(&(target_span.start.byte_offset, target_span.end.byte_offset))
    {
        return (Some(rid), sym, conf);
    }
    // `analyzer.rs` emits Call references on the member property / Go selector field span.
    if let Some(prop) = target
        .child_by_field_name("property")
        .or_else(|| target.child_by_field_name("field"))
    {
        if let Some(&(rid, sym, conf)) = span_to_ref.get(&(prop.start_byte(), prop.end_byte())) {
            return (Some(rid), sym, conf);
        }
    }
    (None, None, Confidence::Unresolved)
}

fn extract_callee_target(
    target: &Node<'_>,
    source: &[u8],
    lang: SupportedLanguage,
) -> Option<(Option<String>, String)> {
    // Handle JS/TS computed member calls such as `obj["save"](x)` or `handlers[key](x)`.
    if is_ecmascript(lang) && target.kind() == "subscript_expression" {
        let obj = target
            .child_by_field_name("object")
            .and_then(|n| compact_node_text(&n, source));
        let idx = target
            .child_by_field_name("index")
            .and_then(|n| compact_node_text(&n, source))?;
        let trimmed = idx
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '`');
        if trimmed.is_empty() {
            return None;
        }
        return Some((obj, trimmed.to_string()));
    }

    // Handle JS/TS optional chaining member calls (`obj?.method?.(x)`) and Go selector expressions.
    if is_ecmascript(lang) && target.kind() == "member_expression" {
        let recv = target
            .child_by_field_name("object")
            .and_then(|n| compact_node_text(&n, source));
        let prop = target
            .child_by_field_name("property")
            .and_then(|n| n.utf8_text(source).ok())
            .map(str::trim)?;
        if prop.is_empty() {
            return None;
        }
        return Some((recv, prop.to_string()));
    }

    if lang == SupportedLanguage::Go && target.kind() == "selector_expression" {
        let recv = target
            .child_by_field_name("operand")
            .and_then(|n| compact_node_text(&n, source));
        let field = target
            .child_by_field_name("field")
            .and_then(|n| n.utf8_text(source).ok())
            .map(str::trim)?;
        if field.is_empty() {
            return None;
        }
        return Some((recv, field.to_string()));
    }

    let full_callee = target.utf8_text(source).ok()?;
    let (receiver, ident) = split_callee_target(full_callee);
    if ident.is_empty()
        || !ident
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
    {
        return None;
    }
    Some((receiver, ident.to_string()))
}

fn extract_jsx_component_target(
    name_node: &Node<'_>,
    source: &[u8],
) -> Option<(Option<String>, String)> {
    let raw = name_node.utf8_text(source).ok()?.trim();
    if raw.is_empty() {
        return None;
    }
    match name_node.kind() {
        "member_expression" | "jsx_member_expression" => {
            let (recv, tail) = raw.rsplit_once('.')?;
            let tail = tail.trim();
            if tail.is_empty() {
                return None;
            }
            Some((Some(recv.trim().to_string()), tail.to_string()))
        }
        _ => {
            // Only React/JSX component tags (uppercase leading char) are component call sites.
            if raw.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                Some((None, raw.to_string()))
            } else {
                None
            }
        }
    }
}

fn extract_jsx_props(tag_node: &Node<'_>, source: &[u8]) -> SmallVec<[ComponentProp; 4]> {
    let mut props = SmallVec::new();
    let mut cursor = tag_node.walk();
    for child in tag_node.named_children(&mut cursor) {
        match child.kind() {
            "jsx_attribute" => {
                let name = child
                    .named_child(0)
                    .and_then(|n| n.utf8_text(source).ok())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let value = child
                    .child_by_field_name("value")
                    .or_else(|| child.named_child(1))
                    .and_then(|v| compact_node_text(&v, source));
                props.push(ComponentProp {
                    name,
                    value,
                    is_spread: false,
                });
            }
            "jsx_expression" => {
                if let Some(txt) = compact_node_text(&child, source) {
                    if txt.starts_with("{...") {
                        props.push(ComponentProp {
                            name: "...".to_string(),
                            value: Some(txt),
                            is_spread: true,
                        });
                    }
                }
            }
            _ => {}
        }
    }
    props
}

fn compact_header_before_body(node: &Node<'_>, source: &[u8], keyword: &str) -> Option<String> {
    let body = node.child_by_field_name("body")?;
    let start = node.start_byte();
    let end = body.start_byte();
    if end <= start || end > source.len() {
        return None;
    }
    let slice = std::str::from_utf8(&source[start..end]).ok()?;
    let stripped = slice.trim().strip_prefix(keyword).unwrap_or(slice).trim();
    if stripped.is_empty() {
        return None;
    }
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_EXPR_CHARS {
        Some(collapsed)
    } else {
        let truncated: String = collapsed.chars().take(MAX_EXPR_CHARS - 3).collect();
        Some(format!("{truncated}..."))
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

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_js_control_flow_calls_and_params() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
function process(user, retries = 3, ...extras) {
    const label = user ? "known" : "anon";
    if (!user) {
        throw new Error("missing user");
    } else if (retries === 0) {
        return null;
    } else {
        service?.save?.(user, retries);
    }
    handlers["submit"](label);
    for (let i = 0; i < retries; i++) {
        tick(i);
    }
    for (const item of extras) {
        log(item);
    }
    while (retries > 0) {
        retries--;
    }
    do {
        step();
    } while (false);
    switch (label) {
        case "known":
            break;
        default:
            break;
    }
    try {
        run();
    } catch (err) {
        handle(err);
    } finally {
        cleanup();
    }
    return label;
}
"#;

        let file_id = FileId::new(10);
        let parsed = pool
            .parse_source(SupportedLanguage::JavaScript, code)
            .expect("parse js");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze js");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        let proc_det = details
            .symbol_details
            .iter()
            .find(|d| d.parameters.iter().any(|p| p.name == "user"))
            .expect("process details");
        assert_eq!(proc_det.parameters.len(), 3);
        assert!(proc_det.parameters[0].required);
        assert_eq!(proc_det.parameters[1].default_value.as_deref(), Some("3"));
        assert!(!proc_det.parameters[1].required);
        assert!(!proc_det.parameters[2].required);

        for kind in [
            BranchKind::If,
            BranchKind::Elif,
            BranchKind::Else,
            BranchKind::ForLoop,
            BranchKind::WhileLoop,
            BranchKind::Match,
            BranchKind::CaseArm,
            BranchKind::Try,
            BranchKind::Except,
            BranchKind::Finally,
            BranchKind::Raise,
            BranchKind::EarlyReturn,
        ] {
            assert!(
                proc_det.conditions.iter().any(|c| c.kind == kind),
                "expected branch kind {kind:?} in JS control flow"
            );
        }

        // new_expression, optional chaining, computed member call
        assert!(details
            .call_sites
            .iter()
            .any(|c| c.callee_name == "Error" && c.passed_arguments.len() == 1));
        let opt_call = details
            .call_sites
            .iter()
            .find(|c| c.callee_name == "save")
            .expect("optional chaining save call");
        assert_eq!(opt_call.passed_arguments.len(), 2);
        let computed = details
            .call_sites
            .iter()
            .find(|c| c.callee_name == "submit")
            .expect("computed member call");
        assert_eq!(computed.receiver.as_deref(), Some("handlers"));
        assert_eq!(computed.passed_arguments.len(), 1);
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_tsx_component_invocations_are_distinct_from_ordinary_calls() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
export function ProfilePage(props: { user: string; active?: boolean }) {
    const title = formatTitle(props.user);
    return (
        <div>
            <span>{title}</span>
            {props.active ? (
                <UserCard user={props.user} active={true} disabled />
            ) : (
                <UI.EmptyState {...props}>
                    <FallbackBadge label="inactive" />
                </UI.EmptyState>
            )}
        </div>
    );
}
"#;

        let file_id = FileId::new(11);
        let parsed = pool
            .parse_source(SupportedLanguage::Tsx, code)
            .expect("parse tsx");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze tsx");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        // Ordinary JS call is recorded in call_sites.
        assert!(details
            .call_sites
            .iter()
            .any(|c| c.callee_name == "formatTitle"));
        // JSX components MUST NOT be fabricated as ordinary call_sites.
        assert!(!details
            .call_sites
            .iter()
            .any(|c| c.callee_name == "UserCard" || c.callee_name == "EmptyState"));

        // Intrinsic HTML tags MUST NOT appear in component_call_sites.
        assert!(!details
            .component_call_sites
            .iter()
            .any(|c| c.component_name == "div" || c.component_name == "span"));

        let user_card = details
            .component_call_sites
            .iter()
            .find(|c| c.component_name == "UserCard")
            .expect("UserCard component call site");
        assert!(user_card.is_self_closing);
        assert_eq!(user_card.receiver, None);
        assert_eq!(user_card.props.len(), 3);
        assert_eq!(user_card.props[0].name, "user");
        assert_eq!(user_card.props[1].name, "active");
        assert_eq!(user_card.props[2].name, "disabled");
        assert_eq!(user_card.props[2].value, None);

        let empty_state = details
            .component_call_sites
            .iter()
            .find(|c| c.component_name == "EmptyState")
            .expect("UI.EmptyState component call site");
        assert!(!empty_state.is_self_closing);
        assert_eq!(empty_state.receiver.as_deref(), Some("UI"));
        assert!(empty_state.props.iter().any(|p| p.is_spread));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_go_control_flow_calls_and_no_fake_defaults() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"package main

import "fmt"

type Server struct{}

func (s *Server) Handle(host string, opts ...string) error {
    defer s.cleanup()
    go s.metrics(host)

    if host == "" {
        return fmt.Errorf("empty host")
    } else if len(opts) == 0 {
        fmt.Println(host)
    } else {
        for _, opt := range opts {
            s.apply(opt)
        }
    }

    switch len(opts) {
    case 0:
        return nil
    default:
        break
    }

    var v any = host
    switch v.(type) {
    case string:
        fmt.Println("string")
    }

    ch := make(chan int, 1)
    select {
    case <-ch:
        return nil
    default:
        return nil
    }
}
"#;

        let file_id = FileId::new(12);
        let parsed = pool
            .parse_source(SupportedLanguage::Go, code)
            .expect("parse go");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze go");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        let handle_det = details
            .symbol_details
            .iter()
            .find(|d| d.parameters.iter().any(|p| p.name == "host"))
            .expect("Handle method details");
        assert_eq!(handle_det.parameters.len(), 2);
        assert_eq!(handle_det.parameters[0].name, "host");
        assert!(handle_det.parameters[0].required);
        assert_eq!(handle_det.parameters[0].default_value, None);
        assert_eq!(handle_det.parameters[1].name, "opts");
        assert_eq!(handle_det.parameters[1].default_value, None);

        for kind in [
            BranchKind::If,
            BranchKind::Elif,
            BranchKind::Else,
            BranchKind::ForLoop,
            BranchKind::Match,
            BranchKind::CaseArm,
            BranchKind::Defer,
            BranchKind::GoRoutine,
            BranchKind::EarlyReturn,
        ] {
            assert!(
                handle_det.conditions.iter().any(|c| c.kind == kind),
                "expected branch kind {kind:?} in Go control flow"
            );
        }

        let println_call = details
            .call_sites
            .iter()
            .find(|c| c.callee_name == "Println")
            .expect("fmt.Println call");
        assert_eq!(println_call.receiver.as_deref(), Some("fmt"));
        assert_eq!(println_call.passed_arguments.len(), 1);
        assert!(details
            .call_sites
            .iter()
            .any(|c| c.callee_name == "cleanup" && c.receiver.as_deref() == Some("s")));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_ts_method_definition_and_params() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
export class ApiClient {
    async fetchUser(id: string, timeout: number = 5000, ...tags: string[]): Promise<string> {
        if (!id) {
            throw new Error("invalid id");
        }
        return this.request(`/users/${id}`, timeout, tags);
    }
}
"#;

        let file_id = FileId::new(13);
        let parsed = pool
            .parse_source(SupportedLanguage::TypeScript, code)
            .expect("parse ts");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze ts");

        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &table,
            &interner,
        );

        let method_det = details
            .symbol_details
            .iter()
            .find(|d| d.kind == SymbolKind::Method)
            .expect("fetchUser method details");
        assert!(method_det.is_async);
        assert_eq!(method_det.parameters.len(), 3);
        assert!(method_det.parameters[0].required);
        assert_eq!(
            method_det.parameters[1].default_value.as_deref(),
            Some("5000")
        );
        assert!(!method_det.parameters[1].required);
        assert!(!method_det.parameters[2].required);
        assert!(method_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::If));
        assert!(method_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::Raise));
        assert!(method_det
            .conditions
            .iter()
            .any(|c| c.kind == BranchKind::EarlyReturn));

        let req_call = details
            .call_sites
            .iter()
            .find(|c| c.callee_name == "request")
            .expect("this.request call");
        assert_eq!(req_call.receiver.as_deref(), Some("this"));
        assert_eq!(req_call.passed_arguments.len(), 3);
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_js_ts_express_fastify_hono_route_extraction() {
        let code = r#"
function getUsers(req, res) {
    return res.json([]);
}
function createUser(req, res) {
    return res.status(201).json({});
}
app.get("/api/users", getUsers);
router.post("/api/users", authMiddleware, createUser);
"#;
        let registry = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = tarkik_parser::ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer =
            crate::SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let parsed = pool
            .parse_source(SupportedLanguage::JavaScript, code)
            .expect("parse js");
        let file_id = FileId::new(91);
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze js");
        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &symbol_table,
            &interner,
        );

        let find_route = |sym_name: &str| {
            details.symbol_details.iter().find_map(|d| {
                let rec = symbol_table.get(d.symbol_id)?;
                (interner.resolve(rec.name).as_deref() == Some(sym_name))
                    .then_some(d.route.as_ref())
            })
        };
        let get_r = find_route("getUsers").flatten().expect("getUsers route");
        assert_eq!(get_r.kind, "GET");
        assert_eq!(get_r.path, "/api/users");
        assert_eq!(get_r.framework, "Express/Fastify/Hono");

        let post_r = find_route("createUser")
            .flatten()
            .expect("createUser route");
        assert_eq!(post_r.kind, "POST");
        assert_eq!(post_r.path, "/api/users");
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_go_chi_and_net_http_route_extraction() {
        let code = r#"package main

func healthHandler(w http.ResponseWriter, r *http.Request) {}
func pingHandler(w http.ResponseWriter, r *http.Request) {}

func setup() {
    r.Get("/health", healthHandler)
    http.HandleFunc("/api/ping", pingHandler)
}
"#;
        let registry = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = tarkik_parser::ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer =
            crate::SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let parsed = pool
            .parse_source(SupportedLanguage::Go, code)
            .expect("parse go");
        let file_id = FileId::new(92);
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze go");
        let details = extract_rich_file_details(
            file_id,
            &parsed,
            code.as_bytes(),
            &summary,
            &symbol_table,
            &interner,
        );

        let find_route = |sym_name: &str| {
            details.symbol_details.iter().find_map(|d| {
                let rec = symbol_table.get(d.symbol_id)?;
                (interner.resolve(rec.name).as_deref() == Some(sym_name))
                    .then_some(d.route.as_ref())
            })
        };
        let chi_r = find_route("healthHandler").flatten().expect("chi route");
        assert_eq!(chi_r.kind, "GET");
        assert_eq!(chi_r.path, "/health");
        assert_eq!(chi_r.framework, "Go chi/Router");

        let http_r = find_route("pingHandler").flatten().expect("net/http route");
        assert_eq!(http_r.kind, "ROUTE");
        assert_eq!(http_r.path, "/api/ping");
        assert_eq!(http_r.framework, "Go net/http");
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_dynamic_routes_middlewares_validators_and_go_122_patterns() {
        let js_code = r#"
function authMiddleware(req, res, next) { next(); }
function rateLimiter(req, res, next) { next(); }
function updateUser(req, res) { return res.json({}); }
function deleteItem(req, res) { return res.status(204).end(); }
function patchItem(req, res) { return res.json({}); }
app.use(authMiddleware);
app.use("/api/*", rateLimiter);
router.put("/api/users/:id", authMiddleware, validate(userSchema), updateUser);
fastify.delete("/items/:id", deleteItem);
hono.patch("/items/:slug?", zValidator("json", itemSchema), patchItem);
"#;
        let registry = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = tarkik_parser::ParserPool::new(Arc::clone(&registry));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer =
            crate::SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let parsed = pool
            .parse_source(SupportedLanguage::JavaScript, js_code)
            .expect("parse js");
        let file_id = FileId::new(93);
        let summary = analyzer
            .analyze_file(file_id, &parsed, js_code.as_bytes())
            .expect("analyze js");
        let details = extract_rich_file_details(
            file_id,
            &parsed,
            js_code.as_bytes(),
            &summary,
            &symbol_table,
            &interner,
        );
        let find_js = |sym_name: &str| {
            details.symbol_details.iter().find_map(|d| {
                let rec = symbol_table.get(d.symbol_id)?;
                (interner.resolve(rec.name).as_deref() == Some(sym_name))
                    .then_some(d.route.as_ref())
            })
        };
        let auth = find_js("authMiddleware").flatten().expect("auth mw");
        assert_eq!(
            (auth.kind.as_str(), auth.path.as_str()),
            ("MIDDLEWARE", "/*")
        );
        let rl = find_js("rateLimiter").flatten().expect("rate limiter mw");
        assert_eq!(
            (rl.kind.as_str(), rl.path.as_str()),
            ("MIDDLEWARE", "/api/*")
        );
        let upd = find_js("updateUser").flatten().expect("updateUser route");
        assert_eq!(
            (upd.kind.as_str(), upd.path.as_str()),
            ("PUT", "/api/users/:id")
        );
        let del = find_js("deleteItem").flatten().expect("deleteItem route");
        assert_eq!(
            (del.kind.as_str(), del.path.as_str()),
            ("DELETE", "/items/:id")
        );
        let pat = find_js("patchItem").flatten().expect("patchItem route");
        assert_eq!(
            (pat.kind.as_str(), pat.path.as_str()),
            ("PATCH", "/items/:slug?")
        );

        let go_code = r#"package main

func logMw() {}
func getItem() {}
func setup() {
    r.Use(logMw)
    mux.HandleFunc("GET /api/items/{id}", getItem)
}
"#;
        let parsed_go = pool
            .parse_source(SupportedLanguage::Go, go_code)
            .expect("parse go");
        let go_fid = FileId::new(94);
        let go_sum = analyzer
            .analyze_file(go_fid, &parsed_go, go_code.as_bytes())
            .expect("analyze go");
        let go_det = extract_rich_file_details(
            go_fid,
            &parsed_go,
            go_code.as_bytes(),
            &go_sum,
            &symbol_table,
            &interner,
        );
        let find_go = |sym_name: &str| {
            go_det.symbol_details.iter().find_map(|d| {
                let rec = symbol_table.get(d.symbol_id)?;
                (interner.resolve(rec.name).as_deref() == Some(sym_name))
                    .then_some(d.route.as_ref())
            })
        };
        let mw = find_go("logMw").flatten().expect("go mw");
        assert_eq!((mw.kind.as_str(), mw.path.as_str()), ("MIDDLEWARE", "/*"));
        let item = find_go("getItem").flatten().expect("go 1.22 route");
        assert_eq!(
            (item.kind.as_str(), item.path.as_str()),
            ("GET", "/api/items/{id}")
        );
    }
}
