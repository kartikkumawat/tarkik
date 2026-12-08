//! Lazy intra-procedural Data-Flow Graph (DFG) Def-Use IR & plan diffing (`v0.5` Order 1).
//!
//! Zero cold-scan overhead:
//! - Only runs when explicitly requested (`tarkik flow --dfg` or advisory `verify_plan`)
//! - Evaluates RHS expressions before binding LHS identifiers so Rust shadowing
//!   (`let x = transform(x);`) records a read of the outer binding
//! - Scopes `DeadOverwrite` strictly within the same linear basic block so default-init +
//!   conditional override (`let mut x = None; if cond { x = Some(v); }`) never false-positives
//! - Isolates nested closures/lambdas & Python comprehensions while recording free-variable captures

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use tarkik_language::{LanguageAdapter, PythonAdapter, RustAdapter, SupportedLanguage};
use tree_sitter::{Node, Parser};

use crate::cfg::FunctionKey;
use crate::error::{ParserError, ParserResult};

/// Kind of variable binding tracked inside an intra-procedural DFG.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfgBindingKind {
    /// Function/method parameter.
    Param,
    /// Immutable local variable binding (`let x = ...` or Python target).
    Local,
    /// Mutable local variable binding (`let mut x = ...`).
    MutLocal,
    /// Struct/object field mutation target (`obj.field = ...`).
    FieldWrite,
}

/// Definition-use summary for a single binding inside a function body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfgBinding {
    /// Variable identifier name.
    pub name: String,
    /// Binding category.
    pub kind: DfgBindingKind,
    /// 1-based line where the binding was defined.
    pub def_line: u32,
    /// 1-based lines where the binding was read, borrowed mutably, or method-called.
    pub uses: Vec<u32>,
    /// 1-based lines where the binding was reassigned.
    pub reassigned_lines: Vec<u32>,
    /// Whether the binding is returned, yielded, or captured by a closure/async block.
    pub escapes_or_returned: bool,
    /// Whether the binding came from an explicitly fallible / `Result`-shaped initializer or arm.
    pub is_fallible_result: bool,
}

/// Classification of an intra-procedural DFG advisory warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DfgAdvisoryKind {
    /// Two writes to the same local occurred in the same linear basic block without any read between them.
    DeadOverwrite,
    /// A fallible/`Result`-shaped binding was never read, mutated, or returned.
    UnusedMustUseOrResult,
}

/// Intra-procedural DFG advisory finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfgAdvisory {
    /// Kind of data-flow issue.
    pub kind: DfgAdvisoryKind,
    /// Binding name.
    pub variable: String,
    /// 1-based line of the overwrite or unused binding.
    pub line: u32,
    /// Human-readable diagnostic detail.
    pub detail: String,
}

/// Extracted intra-procedural DFG for a single function/method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDfg {
    /// Canonical function identity key (`(enclosing_type, fn_name)`).
    pub key: FunctionKey,
    /// Ordered variable bindings and their uses.
    pub bindings: Vec<DfgBinding>,
    /// Linear basic-block and fallible-binding advisories.
    pub advisories: Vec<DfgAdvisory>,
}

/// Structural DFG plan-verification warning emitted when comparing before/after revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DfgDeltaWarning {
    /// Qualified function identifier (`Type::method` or `fn_name`).
    pub function: String,
    /// Warning kind (`dead_overwrite`, `unused_must_use_or_result`).
    pub kind: String,
    /// Advisory explanation.
    pub message: String,
}

#[derive(Debug, Clone)]
struct BindingState {
    last_def_block: u64,
    read_since_last_def: bool,
}

struct DfgBuilder<'a> {
    source: &'a [u8],
    bindings: Vec<DfgBinding>,
    states: Vec<BindingState>,
    scopes: Vec<HashMap<String, usize>>,
    advisories: Vec<DfgAdvisory>,
    current_block_id: u64,
}

impl<'a> DfgBuilder<'a> {
    fn new(source: &'a [u8]) -> Self {
        Self {
            source,
            bindings: Vec::new(),
            states: Vec::new(),
            scopes: vec![HashMap::new()],
            advisories: Vec::new(),
            current_block_id: 1,
        }
    }

    fn text(&self, node: Node<'_>) -> &str {
        node.utf8_text(self.source).unwrap_or("").trim()
    }

    fn next_block(&mut self) -> u64 {
        self.current_block_id += 1;
        self.current_block_id
    }

    fn lookup_active(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(&idx) = scope.get(name) {
                return Some(idx);
            }
        }
        None
    }

    fn bind_var(
        &mut self,
        name: String,
        kind: DfgBindingKind,
        line: u32,
        is_fallible_result: bool,
    ) -> usize {
        let idx = self.bindings.len();
        self.bindings.push(DfgBinding {
            name: name.clone(),
            kind,
            def_line: line,
            uses: Vec::new(),
            reassigned_lines: Vec::new(),
            escapes_or_returned: false,
            is_fallible_result,
        });
        self.states.push(BindingState {
            last_def_block: self.current_block_id,
            read_since_last_def: false,
        });
        if let Some(top) = self.scopes.last_mut() {
            top.insert(name, idx);
        }
        idx
    }

    fn record_read(&mut self, name: &str, line: u32, escapes: bool) {
        if let Some(idx) = self.lookup_active(name) {
            if !self.bindings[idx].uses.contains(&line) {
                self.bindings[idx].uses.push(line);
            }
            self.states[idx].read_since_last_def = true;
            if escapes {
                self.bindings[idx].escapes_or_returned = true;
            }
        }
    }

    fn record_assign_existing(&mut self, name: &str, line: u32) -> bool {
        let Some(idx) = self.lookup_active(name) else {
            return false;
        };
        let state = &self.states[idx];
        if state.last_def_block == self.current_block_id
            && !state.read_since_last_def
            && !name.starts_with('_')
            && !self.bindings[idx].escapes_or_returned
        {
            self.advisories.push(DfgAdvisory {
                kind: DfgAdvisoryKind::DeadOverwrite,
                variable: name.to_string(),
                line,
                detail: format!(
                    "Variable '{name}' overwritten on line {line} in the same basic block before being read"
                ),
            });
        }
        self.bindings[idx].reassigned_lines.push(line);
        self.states[idx].last_def_block = self.current_block_id;
        self.states[idx].read_since_last_def = false;
        true
    }

    fn finalize(mut self) -> (Vec<DfgBinding>, Vec<DfgAdvisory>) {
        for b in &self.bindings {
            if b.is_fallible_result
                && b.uses.is_empty()
                && !b.escapes_or_returned
                && !b.name.starts_with('_')
                && !is_raii_guard_name(&b.name)
            {
                self.advisories.push(DfgAdvisory {
                    kind: DfgAdvisoryKind::UnusedMustUseOrResult,
                    variable: b.name.clone(),
                    line: b.def_line,
                    detail: format!(
                        "Fallible/Result-shaped binding '{}' defined at line {} is never used or returned",
                        b.name, b.def_line
                    ),
                });
            }
        }
        (self.bindings, self.advisories)
    }
}

fn is_raii_guard_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("guard")
        || lower.contains("lock")
        || lower.contains("permit")
        || lower == "span"
        || lower.ends_with("_span")
        || lower == "_entered"
}

fn looks_fallible_rhs(rhs_text: &str) -> bool {
    rhs_text.starts_with("Ok(")
        || rhs_text.starts_with("Err(")
        || rhs_text.contains(".parse(")
        || rhs_text.contains("try_")
        || rhs_text.contains(".execute(")
        || rhs_text.contains(".query(")
        || rhs_text.contains("Result<")
}

fn is_rust_mut_pattern(pat: Node<'_>, source: &[u8]) -> bool {
    pat.utf8_text(source)
        .unwrap_or("")
        .trim_start()
        .starts_with("mut ")
}

fn collect_pattern_identifiers<'a>(node: Node<'a>, out: &mut Vec<(Node<'a>, bool)>, in_mut: bool) {
    let kind = node.kind();
    let next_mut = in_mut || kind == "mutable_specifier" || (kind == "mut_pattern");
    match kind {
        "identifier" => {
            // Avoid recording type/module path segments in tuple/struct pattern constructors
            if let Some(parent) = node.parent() {
                if parent.kind() == "scoped_identifier" || parent.kind() == "type_identifier" {
                    return;
                }
                if parent.kind() == "struct_pattern"
                    && parent.child_by_field_name("type") == Some(node)
                {
                    return;
                }
                if parent.kind() == "tuple_struct_pattern"
                    && parent.child_by_field_name("type") == Some(node)
                {
                    return;
                }
                if parent.kind() == "field_pattern"
                    && parent.child_by_field_name("name") == Some(node)
                    && parent.child_by_field_name("pattern").is_some()
                {
                    return;
                }
            }
            out.push((node, next_mut));
            return;
        }
        "shorthand_field_identifier" => {
            out.push((node, next_mut));
            return;
        }
        "field_identifier" | "type_identifier" => return,
        _ => {}
    }
    let count = node.child_count();
    for i in 0..count {
        if let Some(ch) = node.child(i) {
            collect_pattern_identifiers(ch, out, next_mut);
        }
    }
}

/// Collects free-variable reads inside nested closures/lambdas without leaking inner defs.
fn walk_closure_free_reads(
    node: Node<'_>,
    builder: &mut DfgBuilder<'_>,
    local_shadows: &mut HashSet<String>,
    escapes: bool,
) {
    let kind = node.kind();
    // Register inner parameters / let / assignments locally inside `local_shadows` first if any
    if kind == "closure_parameters" || kind == "parameters" || kind == "lambda_parameters" {
        let mut p_ids = Vec::new();
        collect_pattern_identifiers(node, &mut p_ids, false);
        for (id_node, _) in p_ids {
            local_shadows.insert(builder.text(id_node).to_string());
        }
        return;
    }
    if kind == "let_declaration" {
        if let Some(val) = node.child_by_field_name("value") {
            walk_closure_free_reads(val, builder, local_shadows, escapes);
        }
        if let Some(pat) = node.child_by_field_name("pattern") {
            let mut ids = Vec::new();
            collect_pattern_identifiers(pat, &mut ids, false);
            for (id_node, _) in ids {
                local_shadows.insert(builder.text(id_node).to_string());
            }
        }
        return;
    }
    if kind == "identifier" {
        if let Some(parent) = node.parent() {
            if parent.kind() == "field_expression"
                && parent.child_by_field_name("field") == Some(node)
            {
                return;
            }
            if parent.kind() == "scoped_identifier"
                && parent.child_by_field_name("name") != Some(node)
            {
                return;
            }
        }
        let name = builder.text(node).to_string();
        if !local_shadows.contains(&name) {
            let line = node.start_position().row as u32 + 1;
            builder.record_read(&name, line, escapes);
        }
        return;
    }
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_closure_free_reads(ch, builder, local_shadows, escapes);
        }
    }
}

fn walk_rust_expr_reads(node: Node<'_>, builder: &mut DfgBuilder<'_>, escapes: bool) {
    let kind = node.kind();
    match kind {
        "closure_expression" | "async_block" | "function_item" => {
            let mut shadows = HashSet::new();
            walk_closure_free_reads(node, builder, &mut shadows, true);
            return;
        }
        "if_expression" | "match_expression" | "for_expression" | "while_expression"
        | "loop_expression" => {
            walk_rust_stmt_or_expr(node, builder, escapes);
            return;
        }
        "assignment_expression" => {
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_rust_expr_reads(rhs, builder, false);
            }
            let line = node.start_position().row as u32 + 1;
            if let Some(lhs) = node.child_by_field_name("left") {
                if lhs.kind() == "identifier" {
                    let name = builder.text(lhs).to_string();
                    if !builder.record_assign_existing(&name, line) {
                        builder.record_read(&name, line, false);
                    }
                } else {
                    walk_rust_expr_reads(lhs, builder, false);
                }
            }
            return;
        }
        "compound_assignment_expr" => {
            let line = node.start_position().row as u32 + 1;
            if let Some(lhs) = node.child_by_field_name("left") {
                walk_rust_expr_reads(lhs, builder, false);
                if lhs.kind() == "identifier" {
                    let name = builder.text(lhs).to_string();
                    if let Some(idx) = builder.lookup_active(&name) {
                        builder.bindings[idx].reassigned_lines.push(line);
                    }
                }
            }
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_rust_expr_reads(rhs, builder, false);
            }
            return;
        }
        "identifier" => {
            if let Some(parent) = node.parent() {
                if parent.kind() == "field_expression"
                    && parent.child_by_field_name("field") == Some(node)
                {
                    return;
                }
            }
            let name = builder.text(node).to_string();
            let line = node.start_position().row as u32 + 1;
            builder.record_read(&name, line, escapes);
            return;
        }
        "field_expression" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_rust_expr_reads(val, builder, escapes);
            }
            return;
        }
        _ => {}
    }

    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_rust_expr_reads(ch, builder, escapes);
        }
    }
}

fn walk_rust_block(block: Node<'_>, builder: &mut DfgBuilder<'_>, parent_returns: bool) {
    builder.scopes.push(HashMap::new());
    let mut expr_nodes = Vec::new();
    for i in 0..block.child_count() {
        if let Some(ch) = block.child(i) {
            if !matches!(ch.kind(), "{" | "}" | "line_comment" | "block_comment") {
                expr_nodes.push(ch);
            }
        }
    }
    let len = expr_nodes.len();
    for (idx, stmt) in expr_nodes.into_iter().enumerate() {
        let is_tail = parent_returns
            && idx + 1 == len
            && stmt.kind() != "expression_statement"
            && stmt.kind() != "let_declaration";
        walk_rust_stmt_or_expr(stmt, builder, is_tail);
    }
    builder.scopes.pop();
}

fn walk_rust_stmt_or_expr(node: Node<'_>, builder: &mut DfgBuilder<'_>, escapes: bool) {
    let kind = node.kind();
    match kind {
        "block" => walk_rust_block(node, builder, escapes),
        "let_declaration" => {
            // Evaluate RHS BEFORE inserting LHS bindings to preserve shadowing reads!
            let rhs_text = node
                .child_by_field_name("value")
                .map(|v| {
                    let t = builder.text(v).to_string();
                    walk_rust_expr_reads(v, builder, false);
                    t
                })
                .unwrap_or_default();
            let mut pat_is_arm_fallible = false;
            if let Some(pat) = node.child_by_field_name("pattern") {
                let pt = builder.text(pat);
                if pt.starts_with("Ok(") || pt.starts_with("Err(") {
                    pat_is_arm_fallible = true;
                }
                let line = pat.start_position().row as u32 + 1;
                let mut ids = Vec::new();
                collect_pattern_identifiers(
                    pat,
                    &mut ids,
                    is_rust_mut_pattern(node, builder.source),
                );
                let fallible = pat_is_arm_fallible || looks_fallible_rhs(&rhs_text);
                for (id_node, is_mut) in ids {
                    let name = builder.text(id_node).to_string();
                    let bkind = if is_mut {
                        DfgBindingKind::MutLocal
                    } else {
                        DfgBindingKind::Local
                    };
                    builder.bind_var(name, bkind, line, fallible);
                }
            }
        }
        "return_expression" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    walk_rust_expr_reads(ch, builder, true);
                }
            }
        }
        "if_expression" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                if cond.kind() == "let_condition" {
                    if let Some(val) = cond.child_by_field_name("value") {
                        walk_rust_expr_reads(val, builder, false);
                    }
                    builder.next_block();
                    builder.scopes.push(HashMap::new());
                    if let Some(pat) = cond.child_by_field_name("pattern") {
                        let line = pat.start_position().row as u32 + 1;
                        let pt = builder.text(pat).to_string();
                        let fallible = pt.starts_with("Err(") || pt.starts_with("Ok(");
                        let mut ids = Vec::new();
                        collect_pattern_identifiers(pat, &mut ids, false);
                        for (id_node, is_mut) in ids {
                            builder.bind_var(
                                builder.text(id_node).to_string(),
                                if is_mut {
                                    DfgBindingKind::MutLocal
                                } else {
                                    DfgBindingKind::Local
                                },
                                line,
                                fallible,
                            );
                        }
                    }
                    if let Some(cons) = node.child_by_field_name("consequence") {
                        walk_rust_stmt_or_expr(cons, builder, escapes);
                    }
                    builder.scopes.pop();
                } else {
                    walk_rust_expr_reads(cond, builder, false);
                    builder.next_block();
                    if let Some(cons) = node.child_by_field_name("consequence") {
                        walk_rust_stmt_or_expr(cons, builder, escapes);
                    }
                }
            }
            if let Some(alt) = node.child_by_field_name("alternative") {
                builder.next_block();
                walk_rust_stmt_or_expr(alt, builder, escapes);
            }
            builder.next_block();
        }
        "else_clause" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != "else" {
                        walk_rust_stmt_or_expr(ch, builder, escapes);
                    }
                }
            }
        }
        "match_expression" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_rust_expr_reads(val, builder, false);
            }
            if let Some(body) = node.child_by_field_name("body") {
                for i in 0..body.child_count() {
                    if let Some(arm) = body.child(i) {
                        if arm.kind() == "match_arm" {
                            builder.next_block();
                            builder.scopes.push(HashMap::new());
                            if let Some(pat) = arm.child_by_field_name("pattern") {
                                let line = pat.start_position().row as u32 + 1;
                                let pt = builder.text(pat).to_string();
                                let fallible = pt.starts_with("Err(") || pt.starts_with("Ok(");
                                let mut ids = Vec::new();
                                collect_pattern_identifiers(pat, &mut ids, false);
                                for (id_node, is_mut) in ids {
                                    builder.bind_var(
                                        builder.text(id_node).to_string(),
                                        if is_mut {
                                            DfgBindingKind::MutLocal
                                        } else {
                                            DfgBindingKind::Local
                                        },
                                        line,
                                        fallible,
                                    );
                                }
                            }
                            if let Some(val) = arm.child_by_field_name("value") {
                                walk_rust_stmt_or_expr(val, builder, escapes);
                            }
                            builder.scopes.pop();
                        }
                    }
                }
            }
            builder.next_block();
        }
        "for_expression" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_rust_expr_reads(val, builder, false);
            }
            builder.next_block();
            builder.scopes.push(HashMap::new());
            if let Some(pat) = node.child_by_field_name("pattern") {
                let line = pat.start_position().row as u32 + 1;
                let mut ids = Vec::new();
                collect_pattern_identifiers(pat, &mut ids, false);
                for (id_node, is_mut) in ids {
                    builder.bind_var(
                        builder.text(id_node).to_string(),
                        if is_mut {
                            DfgBindingKind::MutLocal
                        } else {
                            DfgBindingKind::Local
                        },
                        line,
                        false,
                    );
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_rust_stmt_or_expr(body, builder, false);
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "while_expression" | "loop_expression" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_rust_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(body) = node.child_by_field_name("body") {
                walk_rust_stmt_or_expr(body, builder, false);
            }
            builder.next_block();
        }
        "expression_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != ";" {
                        walk_rust_stmt_or_expr(ch, builder, false);
                    }
                }
            }
        }
        _ => walk_rust_expr_reads(node, builder, escapes),
    }
}

fn walk_python_expr_reads(node: Node<'_>, builder: &mut DfgBuilder<'_>, escapes: bool) {
    let kind = node.kind();
    match kind {
        "lambda" | "function_definition" => {
            let mut shadows = HashSet::new();
            walk_closure_free_reads(node, builder, &mut shadows, true);
            return;
        }
        "list_comprehension"
        | "set_comprehension"
        | "dictionary_comprehension"
        | "generator_expression" => {
            // Python 3 comprehensions have an isolated scope so loop vars never leak!
            let mut comp_shadows = HashSet::new();
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() == "for_in_clause" {
                        if let Some(iter) = ch.child_by_field_name("right") {
                            walk_python_expr_reads(iter, builder, false);
                        }
                        if let Some(left) = ch.child_by_field_name("left") {
                            let mut ids = Vec::new();
                            collect_pattern_identifiers(left, &mut ids, false);
                            for (id_node, _) in ids {
                                comp_shadows.insert(builder.text(id_node).to_string());
                            }
                        }
                    }
                }
            }
            walk_closure_free_reads(node, builder, &mut comp_shadows, escapes);
            return;
        }
        "identifier" => {
            if let Some(parent) = node.parent() {
                if parent.kind() == "attribute"
                    && parent.child_by_field_name("attribute") == Some(node)
                {
                    return;
                }
            }
            let name = builder.text(node).to_string();
            let line = node.start_position().row as u32 + 1;
            builder.record_read(&name, line, escapes);
            return;
        }
        _ => {}
    }

    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_python_expr_reads(ch, builder, escapes);
        }
    }
}

fn walk_python_block(node: Node<'_>, builder: &mut DfgBuilder<'_>) {
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_python_stmt(ch, builder);
        }
    }
}

fn walk_python_stmt(node: Node<'_>, builder: &mut DfgBuilder<'_>) {
    let kind = node.kind();
    match kind {
        "function_definition" => {}
        "block" => walk_python_block(node, builder),
        "assignment" => {
            let rhs_text = node
                .child_by_field_name("right")
                .map(|r| {
                    let t = builder.text(r).to_string();
                    walk_python_expr_reads(r, builder, false);
                    t
                })
                .unwrap_or_default();
            if let Some(lhs) = node.child_by_field_name("left") {
                let line = lhs.start_position().row as u32 + 1;
                if lhs.kind() == "attribute" {
                    if let Some(obj) = lhs.child_by_field_name("object") {
                        walk_python_expr_reads(obj, builder, false);
                    }
                    return;
                }
                let mut ids = Vec::new();
                collect_pattern_identifiers(lhs, &mut ids, false);
                let fallible = looks_fallible_rhs(&rhs_text);
                for (id_node, _) in ids {
                    let name = builder.text(id_node).to_string();
                    if !builder.record_assign_existing(&name, line) {
                        builder.bind_var(name, DfgBindingKind::Local, line, fallible);
                    }
                }
            }
        }
        "augmented_assignment" => {
            if let Some(lhs) = node.child_by_field_name("left") {
                walk_python_expr_reads(lhs, builder, false);
                if lhs.kind() == "identifier" {
                    let name = builder.text(lhs).to_string();
                    if let Some(idx) = builder.lookup_active(&name) {
                        builder.bindings[idx]
                            .reassigned_lines
                            .push(lhs.start_position().row as u32 + 1);
                    }
                }
            }
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_python_expr_reads(rhs, builder, false);
            }
        }
        "return_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != "return" {
                        walk_python_expr_reads(ch, builder, true);
                    }
                }
            }
        }
        "if_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_python_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(cons) = node.child_by_field_name("consequence") {
                walk_python_block(cons, builder);
            }
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if matches!(ch.kind(), "elif_clause" | "else_clause") {
                        builder.next_block();
                        if let Some(cond) = ch.child_by_field_name("condition") {
                            walk_python_expr_reads(cond, builder, false);
                        }
                        if let Some(body) = ch
                            .child_by_field_name("consequence")
                            .or_else(|| ch.child_by_field_name("body"))
                        {
                            walk_python_block(body, builder);
                        }
                    }
                }
            }
            builder.next_block();
        }
        "for_statement" => {
            if let Some(iter) = node.child_by_field_name("right") {
                walk_python_expr_reads(iter, builder, false);
            }
            builder.next_block();
            if let Some(left) = node.child_by_field_name("left") {
                let line = left.start_position().row as u32 + 1;
                let mut ids = Vec::new();
                collect_pattern_identifiers(left, &mut ids, false);
                for (id_node, _) in ids {
                    let name = builder.text(id_node).to_string();
                    if !builder.record_assign_existing(&name, line) {
                        builder.bind_var(name, DfgBindingKind::Local, line, false);
                    }
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_python_block(body, builder);
            }
            builder.next_block();
        }
        "while_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_python_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(body) = node.child_by_field_name("body") {
                walk_python_block(body, builder);
            }
            builder.next_block();
        }
        "with_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() == "with_clause" {
                        for j in 0..ch.child_count() {
                            if let Some(item) = ch.child(j) {
                                if item.kind() == "with_item" {
                                    if let Some(val) = item.child_by_field_name("value") {
                                        walk_python_expr_reads(val, builder, false);
                                    }
                                    if let Some(alias) = item.child_by_field_name("alias") {
                                        let line = alias.start_position().row as u32 + 1;
                                        let mut ids = Vec::new();
                                        collect_pattern_identifiers(alias, &mut ids, false);
                                        for (id_node, _) in ids {
                                            builder.bind_var(
                                                builder.text(id_node).to_string(),
                                                DfgBindingKind::Local,
                                                line,
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_python_block(body, builder);
            }
        }
        "try_statement" => {
            builder.next_block();
            if let Some(body) = node.child_by_field_name("body") {
                walk_python_block(body, builder);
            }
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    match ch.kind() {
                        "except_clause" => {
                            builder.next_block();
                            let line = ch.start_position().row as u32 + 1;
                            // `except E as e:` binds `e` via as_pattern / identifier
                            for j in 0..ch.child_count() {
                                if let Some(c) = ch.child(j) {
                                    if c.kind() == "as_pattern" {
                                        if let Some(alias) = c.child_by_field_name("alias") {
                                            let mut ids = Vec::new();
                                            collect_pattern_identifiers(alias, &mut ids, false);
                                            for (id_node, _) in ids {
                                                builder.bind_var(
                                                    builder.text(id_node).to_string(),
                                                    DfgBindingKind::Local,
                                                    line,
                                                    false,
                                                );
                                            }
                                        }
                                    } else if c.kind() == "block" {
                                        walk_python_block(c, builder);
                                    }
                                }
                            }
                        }
                        "else_clause" | "finally_clause" => {
                            builder.next_block();
                            if let Some(body) = ch.child_by_field_name("body") {
                                walk_python_block(body, builder);
                            }
                        }
                        _ => {}
                    }
                }
            }
            builder.next_block();
        }
        "expression_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    walk_python_stmt(ch, builder);
                }
            }
        }
        _ => walk_python_expr_reads(node, builder, false),
    }
}

fn build_rust_dfg(fn_node: Node<'_>, key: FunctionKey, source: &[u8]) -> FunctionDfg {
    let mut builder = DfgBuilder::new(source);
    if let Some(params) = fn_node.child_by_field_name("parameters") {
        let mut p_ids = Vec::new();
        collect_pattern_identifiers(params, &mut p_ids, false);
        for (id_node, _) in p_ids {
            let name = builder.text(id_node).to_string();
            if name != "self" {
                let line = id_node.start_position().row as u32 + 1;
                builder.bind_var(name, DfgBindingKind::Param, line, false);
            }
        }
    }
    if let Some(body) = fn_node.child_by_field_name("body") {
        walk_rust_block(body, &mut builder, true);
    }
    let (bindings, advisories) = builder.finalize();
    FunctionDfg {
        key,
        bindings,
        advisories,
    }
}

fn build_python_dfg(fn_node: Node<'_>, key: FunctionKey, source: &[u8]) -> FunctionDfg {
    let mut builder = DfgBuilder::new(source);
    if let Some(params) = fn_node.child_by_field_name("parameters") {
        let mut p_ids = Vec::new();
        collect_pattern_identifiers(params, &mut p_ids, false);
        for (id_node, _) in p_ids {
            let name = builder.text(id_node).to_string();
            if name != "self" && name != "cls" {
                let line = id_node.start_position().row as u32 + 1;
                builder.bind_var(name, DfgBindingKind::Param, line, false);
            }
        }
    }
    if let Some(body) = fn_node.child_by_field_name("body") {
        walk_python_block(body, &mut builder);
    }
    let (bindings, advisories) = builder.finalize();
    FunctionDfg {
        key,
        bindings,
        advisories,
    }
}

/// Lazily extracts intra-procedural DFGs for all functions/methods in `source`.
pub fn extract_function_dfgs(
    lang: SupportedLanguage,
    source: &[u8],
) -> ParserResult<Vec<FunctionDfg>> {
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
    let mut stack: Vec<(Node<'_>, Option<String>)> = vec![(tree.root_node(), None)];
    while let Some((node, enclosing)) = stack.pop() {
        let kind = node.kind();
        let mut next_enclosing = enclosing.clone();
        if matches!(kind, "impl_item" | "class_definition") {
            if let Some(t) = node
                .child_by_field_name("type")
                .or_else(|| node.child_by_field_name("name"))
            {
                next_enclosing = Some(t.utf8_text(source).unwrap_or("").trim().to_string());
            }
        }
        if kind == "function_item" && lang == SupportedLanguage::Rust {
            let fn_name = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source).ok())
                .unwrap_or("<anon>")
                .trim()
                .to_string();
            let key = FunctionKey {
                enclosing_type: enclosing.clone(),
                fn_name,
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
            };
            out.push(build_rust_dfg(node, key, source));
            continue;
        }
        if kind == "function_definition" && lang == SupportedLanguage::Python {
            let fn_name = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source).ok())
                .unwrap_or("<anon>")
                .trim()
                .to_string();
            let key = FunctionKey {
                enclosing_type: enclosing.clone(),
                fn_name,
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
            };
            out.push(build_python_dfg(node, key, source));
            continue;
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(ch) = node.child(idx) {
                stack.push((ch, next_enclosing.clone()));
            }
        }
    }
    Ok(out)
}

/// Compares before/after [`FunctionDfg`] lists matched by `(enclosing_type, fn_name)` and
/// emits advisory warnings for newly introduced `DeadOverwrite` / `UnusedMustUseOrResult` issues.
pub fn diff_dfgs(before: &[FunctionDfg], after: &[FunctionDfg]) -> Vec<DfgDeltaWarning> {
    let before_map: HashMap<(&Option<String>, &str), &FunctionDfg> = before
        .iter()
        .map(|d| ((&d.key.enclosing_type, d.key.fn_name.as_str()), d))
        .collect();

    let mut warnings = Vec::new();
    for a in after {
        let qual = match &a.key.enclosing_type {
            Some(t) => format!("{t}::{}", a.key.fn_name),
            None => a.key.fn_name.clone(),
        };
        let b_opt = before_map.get(&(&a.key.enclosing_type, a.key.fn_name.as_str()));
        let prev_advisories: HashSet<(&str, DfgAdvisoryKind)> = b_opt
            .map(|b| {
                b.advisories
                    .iter()
                    .map(|adv| (adv.variable.as_str(), adv.kind))
                    .collect()
            })
            .unwrap_or_default();

        for adv in &a.advisories {
            if !prev_advisories.contains(&(adv.variable.as_str(), adv.kind)) {
                warnings.push(DfgDeltaWarning {
                    function: qual.clone(),
                    kind: match adv.kind {
                        DfgAdvisoryKind::DeadOverwrite => "dead_overwrite".to_string(),
                        DfgAdvisoryKind::UnusedMustUseOrResult => {
                            "unused_must_use_or_result".to_string()
                        }
                    },
                    message: adv.detail.clone(),
                });
            }
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rust_shadowing_conditional_override_and_closure_capture_zero_false_positives() {
        let src = br#"
pub fn complex_clean(cond: bool, seed: i32) -> i32 {
    let x = seed + 1;
    let x = x * 2;
    let mut out = None;
    if cond {
        out = Some(x);
    }
    let val = make_item();
    let cb = move || consume(val);
    cb();
    out.unwrap_or(0)
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Rust, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let d = &dfgs[0];
        assert!(
            d.advisories.is_empty(),
            "shadowing, conditional override, and closure capture must produce zero advisories: {:?}",
            d.advisories
        );
        // Verify outer `x` has a recorded read at inner shadowed `let x = x * 2;`
        let first_x = d.bindings.iter().find(|b| b.name == "x").unwrap();
        assert!(!first_x.uses.is_empty());
        // Verify `val` captured by closure is marked used/escaped
        let val = d.bindings.iter().find(|b| b.name == "val").unwrap();
        assert!(!val.uses.is_empty());
        assert!(val.escapes_or_returned);
    }

    #[test]
    fn test_linear_basic_block_dead_overwrite_and_unused_fallible_result() {
        let src = br#"
pub fn buggy() {
    let mut a = 1;
    a = 2;
    let parsed = "42".parse();
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Rust, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let adv = &dfgs[0].advisories;
        assert!(
            adv.iter()
                .any(|x| x.kind == DfgAdvisoryKind::DeadOverwrite && x.variable == "a"),
            "expected DeadOverwrite on `a`, got {adv:?}"
        );
        assert!(
            adv.iter()
                .any(|x| x.kind == DfgAdvisoryKind::UnusedMustUseOrResult && x.variable == "parsed"),
            "expected UnusedMustUseOrResult on `parsed`, got {adv:?}"
        );
    }

    #[test]
    fn test_python_comprehension_scope_isolation_and_with_except() {
        let src = br#"
def py_func(items):
    outer = 10
    vals = [outer + idx for idx in items]
    try:
        with open_res() as fh:
            return fh.read(vals)
    except Exception as exc:
        log_err(exc)
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Python, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let d = &dfgs[0];
        assert!(d.advisories.is_empty());
        // `idx` inside list comprehension must NOT leak into enclosing function bindings!
        assert!(d.bindings.iter().all(|b| b.name != "idx"));
        assert!(d
            .bindings
            .iter()
            .any(|b| b.name == "outer" && !b.uses.is_empty()));
    }
}
