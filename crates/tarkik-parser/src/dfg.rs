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

impl FunctionDfg {
    /// Returns local bindings that are never read, never escape, and are not `_`-prefixed discards.
    pub fn unused_bindings(&self) -> Vec<&DfgBinding> {
        self.bindings
            .iter()
            .filter(|b| {
                matches!(b.kind, DfgBindingKind::Local | DfgBindingKind::MutLocal)
                    && !b.name.starts_with('_')
                    && b.uses.is_empty()
                    && !b.escapes_or_returned
            })
            .collect()
    }

    /// Returns bindings that were reassigned at least once inside the function.
    pub fn reassigned_bindings(&self) -> Vec<&DfgBinding> {
        self.bindings
            .iter()
            .filter(|b| !b.reassigned_lines.is_empty())
            .collect()
    }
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

    fn is_declared_in_current_scope(&self, name: &str) -> bool {
        self.scopes.last().is_some_and(|s| s.contains_key(name))
    }

    fn bind_var_in_function_scope(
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
        if let Some(fn_scope) = self.scopes.first_mut() {
            fn_scope.insert(name, idx);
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

// ---------------------------------------------------------------------------
// ECMAScript (TypeScript, TSX, JavaScript) scope-aware DFG builder
// ---------------------------------------------------------------------------

fn is_ts_type_node(kind: &str) -> bool {
    matches!(
        kind,
        "type_annotation"
            | "type_arguments"
            | "type_parameters"
            | "type_alias_declaration"
            | "interface_declaration"
            | "implements_clause"
            | "extends_type_clause"
            | "type_predicate"
            | "type_query"
            | "generic_type"
            | "union_type"
            | "intersection_type"
            | "object_type"
            | "tuple_type"
            | "array_type"
            | "function_type"
            | "readonly_type"
            | "predefined_type"
            | "type_identifier"
            | "ambient_declaration"
    )
}

fn collect_js_pattern_bindings<'a>(
    node: Node<'a>,
    out_binds: &mut Vec<Node<'a>>,
    out_defaults: &mut Vec<Node<'a>>,
) {
    let kind = node.kind();
    if is_ts_type_node(kind) {
        return;
    }
    match kind {
        "identifier" | "shorthand_property_identifier_pattern" => {
            out_binds.push(node);
        }
        "pair_pattern" => {
            if let Some(val) = node.child_by_field_name("value") {
                collect_js_pattern_bindings(val, out_binds, out_defaults);
            }
        }
        "assignment_pattern" => {
            if let Some(right) = node.child_by_field_name("right") {
                out_defaults.push(right);
            }
            if let Some(left) = node.child_by_field_name("left") {
                collect_js_pattern_bindings(left, out_binds, out_defaults);
            }
        }
        "required_parameter" | "optional_parameter" => {
            if let Some(val) = node.child_by_field_name("value") {
                out_defaults.push(val);
            }
            if let Some(pat) = node.child_by_field_name("pattern") {
                collect_js_pattern_bindings(pat, out_binds, out_defaults);
            }
        }
        "rest_parameter" | "rest_pattern" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if !matches!(ch.kind(), "..." | "type_annotation") {
                        collect_js_pattern_bindings(ch, out_binds, out_defaults);
                    }
                }
            }
        }
        "object_pattern" | "array_pattern" | "formal_parameters" | "catch_clause" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    collect_js_pattern_bindings(ch, out_binds, out_defaults);
                }
            }
        }
        _ => {}
    }
}

fn is_jsx_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

fn walk_jsx_tag_name_reads(
    name_node: Node<'_>,
    builder: &mut DfgBuilder<'_>,
    local_shadows: Option<&HashSet<String>>,
    escapes: bool,
) {
    match name_node.kind() {
        "identifier" => {
            let name = builder.text(name_node).to_string();
            if is_jsx_component_name(&name) && local_shadows.is_none_or(|s| !s.contains(&name)) {
                let line = name_node.start_position().row as u32 + 1;
                builder.record_read(&name, line, escapes);
            }
        }
        "member_expression" => {
            if let Some(obj) = name_node.child_by_field_name("object") {
                match obj.kind() {
                    "identifier" => {
                        let name = builder.text(obj).to_string();
                        if local_shadows.is_none_or(|s| !s.contains(&name)) {
                            let line = obj.start_position().row as u32 + 1;
                            builder.record_read(&name, line, escapes);
                        }
                    }
                    "member_expression" => {
                        walk_jsx_tag_name_reads(obj, builder, local_shadows, escapes);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

fn walk_ecmascript_closure_free_reads(
    node: Node<'_>,
    builder: &mut DfgBuilder<'_>,
    local_shadows: &mut HashSet<String>,
    escapes: bool,
) {
    let kind = node.kind();
    if is_ts_type_node(kind) {
        return;
    }
    match kind {
        "formal_parameters" => {
            let mut binds = Vec::new();
            let mut defaults = Vec::new();
            collect_js_pattern_bindings(node, &mut binds, &mut defaults);
            for d in defaults {
                walk_ecmascript_closure_free_reads(d, builder, local_shadows, escapes);
            }
            for b in binds {
                local_shadows.insert(builder.text(b).to_string());
            }
            return;
        }
        "arrow_function"
        | "function_expression"
        | "function_declaration"
        | "generator_function" => {
            let mut inner_shadows = local_shadows.clone();
            if let Some(params) = node.child_by_field_name("parameters") {
                let mut binds = Vec::new();
                let mut defaults = Vec::new();
                collect_js_pattern_bindings(params, &mut binds, &mut defaults);
                for d in defaults {
                    walk_ecmascript_closure_free_reads(d, builder, &mut inner_shadows, escapes);
                }
                for b in binds {
                    inner_shadows.insert(builder.text(b).to_string());
                }
            } else if let Some(param) = node.child_by_field_name("parameter") {
                inner_shadows.insert(builder.text(param).to_string());
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_closure_free_reads(body, builder, &mut inner_shadows, escapes);
            }
            return;
        }
        "lexical_declaration" | "variable_declaration" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() == "variable_declarator" {
                        if let Some(val) = ch.child_by_field_name("value") {
                            walk_ecmascript_closure_free_reads(
                                val,
                                builder,
                                local_shadows,
                                escapes,
                            );
                        }
                        if let Some(name) = ch.child_by_field_name("name") {
                            let mut binds = Vec::new();
                            let mut defaults = Vec::new();
                            collect_js_pattern_bindings(name, &mut binds, &mut defaults);
                            for d in defaults {
                                walk_ecmascript_closure_free_reads(
                                    d,
                                    builder,
                                    local_shadows,
                                    escapes,
                                );
                            }
                            for b in binds {
                                local_shadows.insert(builder.text(b).to_string());
                            }
                        }
                    }
                }
            }
            return;
        }
        "catch_clause" => {
            let mut inner_shadows = local_shadows.clone();
            if let Some(param) = node.child_by_field_name("parameter") {
                let mut binds = Vec::new();
                let mut defaults = Vec::new();
                collect_js_pattern_bindings(param, &mut binds, &mut defaults);
                for b in binds {
                    inner_shadows.insert(builder.text(b).to_string());
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_closure_free_reads(body, builder, &mut inner_shadows, escapes);
            }
            return;
        }
        "for_in_statement" => {
            if let Some(right) = node.child_by_field_name("right") {
                walk_ecmascript_closure_free_reads(right, builder, local_shadows, escapes);
            }
            let mut inner_shadows = local_shadows.clone();
            if let Some(left) = node.child_by_field_name("left") {
                let mut binds = Vec::new();
                let mut defaults = Vec::new();
                collect_js_pattern_bindings(left, &mut binds, &mut defaults);
                for b in binds {
                    inner_shadows.insert(builder.text(b).to_string());
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_closure_free_reads(body, builder, &mut inner_shadows, escapes);
            }
            return;
        }
        "jsx_opening_element" | "jsx_self_closing_element" => {
            if let Some(name) = node.child_by_field_name("name") {
                walk_jsx_tag_name_reads(name, builder, Some(local_shadows), escapes);
            }
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() == "jsx_attribute" {
                        for j in 0..ch.child_count() {
                            if let Some(val) = ch.child(j) {
                                if val.kind() == "jsx_expression" {
                                    walk_ecmascript_closure_free_reads(
                                        val,
                                        builder,
                                        local_shadows,
                                        escapes,
                                    );
                                }
                            }
                        }
                    } else if ch.kind() == "jsx_expression" {
                        walk_ecmascript_closure_free_reads(ch, builder, local_shadows, escapes);
                    }
                }
            }
            return;
        }
        "jsx_closing_element" => return,
        "member_expression" => {
            if let Some(obj) = node.child_by_field_name("object") {
                walk_ecmascript_closure_free_reads(obj, builder, local_shadows, escapes);
            }
            return;
        }
        "pair" => {
            if let Some(key) = node.child_by_field_name("key") {
                if key.kind() == "computed_property_name" {
                    walk_ecmascript_closure_free_reads(key, builder, local_shadows, escapes);
                }
            }
            if let Some(val) = node.child_by_field_name("value") {
                walk_ecmascript_closure_free_reads(val, builder, local_shadows, escapes);
            }
            return;
        }
        "as_expression" | "satisfies_expression" => {
            if let Some(ch) = node.child(0) {
                walk_ecmascript_closure_free_reads(ch, builder, local_shadows, escapes);
            }
            return;
        }
        "type_assertion" => {
            if let Some(ch) = node.named_child(1) {
                walk_ecmascript_closure_free_reads(ch, builder, local_shadows, escapes);
            }
            return;
        }
        "identifier" | "shorthand_property_identifier" => {
            let name = builder.text(node).to_string();
            if !local_shadows.contains(&name) {
                let line = node.start_position().row as u32 + 1;
                builder.record_read(&name, line, escapes);
            }
            return;
        }
        "property_identifier" => return,
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_ecmascript_closure_free_reads(ch, builder, local_shadows, escapes);
        }
    }
}

fn walk_ecmascript_expr_reads(node: Node<'_>, builder: &mut DfgBuilder<'_>, escapes: bool) {
    let kind = node.kind();
    if is_ts_type_node(kind) {
        return;
    }
    match kind {
        "arrow_function"
        | "function_expression"
        | "function_declaration"
        | "generator_function"
        | "generator_function_declaration" => {
            let mut shadows = HashSet::new();
            walk_ecmascript_closure_free_reads(node, builder, &mut shadows, true);
            return;
        }
        "jsx_opening_element" | "jsx_self_closing_element" => {
            if let Some(name) = node.child_by_field_name("name") {
                walk_jsx_tag_name_reads(name, builder, None, escapes);
            }
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() == "jsx_attribute" {
                        for j in 0..ch.child_count() {
                            if let Some(val) = ch.child(j) {
                                if val.kind() == "jsx_expression" {
                                    walk_ecmascript_expr_reads(val, builder, escapes);
                                }
                            }
                        }
                    } else if ch.kind() == "jsx_expression" {
                        walk_ecmascript_expr_reads(ch, builder, escapes);
                    }
                }
            }
            return;
        }
        "jsx_closing_element" => return,
        "assignment_expression" => {
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_ecmascript_expr_reads(rhs, builder, false);
            }
            let line = node.start_position().row as u32 + 1;
            if let Some(lhs) = node.child_by_field_name("left") {
                match lhs.kind() {
                    "identifier" => {
                        let name = builder.text(lhs).to_string();
                        if !builder.record_assign_existing(&name, line) {
                            builder.record_read(&name, line, false);
                        }
                    }
                    "object_pattern" | "array_pattern" => {
                        let mut binds = Vec::new();
                        let mut defaults = Vec::new();
                        collect_js_pattern_bindings(lhs, &mut binds, &mut defaults);
                        for d in defaults {
                            walk_ecmascript_expr_reads(d, builder, false);
                        }
                        for b in binds {
                            let name = builder.text(b).to_string();
                            builder.record_assign_existing(&name, line);
                        }
                    }
                    _ => walk_ecmascript_expr_reads(lhs, builder, false),
                }
            }
            return;
        }
        "augmented_assignment_expression" => {
            let line = node.start_position().row as u32 + 1;
            if let Some(lhs) = node.child_by_field_name("left") {
                walk_ecmascript_expr_reads(lhs, builder, false);
                if lhs.kind() == "identifier" {
                    let name = builder.text(lhs).to_string();
                    if let Some(idx) = builder.lookup_active(&name) {
                        builder.bindings[idx].reassigned_lines.push(line);
                    }
                }
            }
            if let Some(rhs) = node.child_by_field_name("right") {
                walk_ecmascript_expr_reads(rhs, builder, false);
            }
            return;
        }
        "update_expression" => {
            let line = node.start_position().row as u32 + 1;
            if let Some(arg) = node.child_by_field_name("argument") {
                walk_ecmascript_expr_reads(arg, builder, false);
                if arg.kind() == "identifier" {
                    let name = builder.text(arg).to_string();
                    if let Some(idx) = builder.lookup_active(&name) {
                        builder.bindings[idx].reassigned_lines.push(line);
                    }
                }
            }
            return;
        }
        "member_expression" => {
            if let Some(obj) = node.child_by_field_name("object") {
                walk_ecmascript_expr_reads(obj, builder, escapes);
            }
            return;
        }
        "pair" => {
            if let Some(key) = node.child_by_field_name("key") {
                if key.kind() == "computed_property_name" {
                    walk_ecmascript_expr_reads(key, builder, escapes);
                }
            }
            if let Some(val) = node.child_by_field_name("value") {
                walk_ecmascript_expr_reads(val, builder, escapes);
            }
            return;
        }
        "as_expression" | "satisfies_expression" => {
            if let Some(ch) = node.child(0) {
                walk_ecmascript_expr_reads(ch, builder, escapes);
            }
            return;
        }
        "type_assertion" => {
            if let Some(ch) = node.named_child(1) {
                walk_ecmascript_expr_reads(ch, builder, escapes);
            }
            return;
        }
        "identifier" | "shorthand_property_identifier" => {
            let name = builder.text(node).to_string();
            let line = node.start_position().row as u32 + 1;
            builder.record_read(&name, line, escapes);
            return;
        }
        "property_identifier" => return,
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_ecmascript_expr_reads(ch, builder, escapes);
        }
    }
}

fn bind_js_declaration(node: Node<'_>, builder: &mut DfgBuilder<'_>) {
    let is_var = node.kind() == "variable_declaration";
    let decl_kind = if is_var || node.child(0).is_some_and(|c| c.kind() == "let") {
        DfgBindingKind::MutLocal
    } else {
        DfgBindingKind::Local
    };

    for i in 0..node.child_count() {
        let Some(decl) = node.child(i) else {
            continue;
        };
        if decl.kind() != "variable_declarator" {
            continue;
        }
        if let Some(val) = decl.child_by_field_name("value") {
            walk_ecmascript_expr_reads(val, builder, false);
        }
        if let Some(name_node) = decl.child_by_field_name("name") {
            let line = name_node.start_position().row as u32 + 1;
            let mut binds = Vec::new();
            let mut defaults = Vec::new();
            collect_js_pattern_bindings(name_node, &mut binds, &mut defaults);
            for d in defaults {
                walk_ecmascript_expr_reads(d, builder, false);
            }
            for b in binds {
                let name = builder.text(b).to_string();
                if is_var {
                    builder.bind_var_in_function_scope(name, decl_kind, line, false);
                } else {
                    builder.bind_var(name, decl_kind, line, false);
                }
            }
        }
    }
}

fn walk_ecmascript_block(block: Node<'_>, builder: &mut DfgBuilder<'_>) {
    builder.scopes.push(HashMap::new());
    for i in 0..block.child_count() {
        if let Some(ch) = block.child(i) {
            if !matches!(ch.kind(), "{" | "}" | "comment") {
                walk_ecmascript_stmt(ch, builder);
            }
        }
    }
    builder.scopes.pop();
}

fn walk_ecmascript_stmt(node: Node<'_>, builder: &mut DfgBuilder<'_>) {
    let kind = node.kind();
    if is_ts_type_node(kind) {
        return;
    }
    match kind {
        "statement_block" => walk_ecmascript_block(node, builder),
        "lexical_declaration" | "variable_declaration" => bind_js_declaration(node, builder),
        "expression_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != ";" {
                        walk_ecmascript_expr_reads(ch, builder, false);
                    }
                }
            }
        }
        "return_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if !matches!(ch.kind(), "return" | ";") {
                        walk_ecmascript_expr_reads(ch, builder, true);
                    }
                }
            }
        }
        "if_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_ecmascript_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(cons) = node.child_by_field_name("consequence") {
                walk_ecmascript_stmt(cons, builder);
            }
            if let Some(alt) = node.child_by_field_name("alternative") {
                builder.next_block();
                walk_ecmascript_stmt(alt, builder);
            }
            builder.next_block();
        }
        "else_clause" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != "else" {
                        walk_ecmascript_stmt(ch, builder);
                    }
                }
            }
        }
        "for_in_statement" => {
            if let Some(right) = node.child_by_field_name("right") {
                walk_ecmascript_expr_reads(right, builder, false);
            }
            builder.next_block();
            builder.scopes.push(HashMap::new());
            if let Some(left) = node.child_by_field_name("left") {
                let is_var = left.kind() == "var"
                    || node
                        .child_by_field_name("kind")
                        .is_some_and(|k| k.kind() == "var");
                let is_const = node
                    .child_by_field_name("kind")
                    .is_some_and(|k| k.kind() == "const");
                let decl_kind = if is_const {
                    DfgBindingKind::Local
                } else {
                    DfgBindingKind::MutLocal
                };
                let line = left.start_position().row as u32 + 1;
                let mut binds = Vec::new();
                let mut defaults = Vec::new();
                collect_js_pattern_bindings(left, &mut binds, &mut defaults);
                for b in binds {
                    let name = builder.text(b).to_string();
                    if is_var {
                        builder.bind_var_in_function_scope(name, decl_kind, line, false);
                    } else if node.child_by_field_name("kind").is_some() {
                        builder.bind_var(name, decl_kind, line, false);
                    } else if !builder.record_assign_existing(&name, line) {
                        builder.record_read(&name, line, false);
                    }
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_stmt(body, builder);
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "for_statement" => {
            builder.scopes.push(HashMap::new());
            if let Some(init) = node.child_by_field_name("initializer") {
                walk_ecmascript_stmt(init, builder);
            }
            builder.next_block();
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_ecmascript_expr_reads(cond, builder, false);
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_stmt(body, builder);
            }
            if let Some(inc) = node.child_by_field_name("increment") {
                walk_ecmascript_expr_reads(inc, builder, false);
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "while_statement" | "do_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_ecmascript_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_stmt(body, builder);
            }
            builder.next_block();
        }
        "try_statement" => {
            builder.next_block();
            if let Some(body) = node.child_by_field_name("body") {
                walk_ecmascript_block(body, builder);
            }
            if let Some(handler) = node.child_by_field_name("handler") {
                builder.next_block();
                builder.scopes.push(HashMap::new());
                if let Some(param) = handler.child_by_field_name("parameter") {
                    let line = param.start_position().row as u32 + 1;
                    let mut binds = Vec::new();
                    let mut defaults = Vec::new();
                    collect_js_pattern_bindings(param, &mut binds, &mut defaults);
                    for b in binds {
                        builder.bind_var(
                            builder.text(b).to_string(),
                            DfgBindingKind::Local,
                            line,
                            false,
                        );
                    }
                }
                if let Some(body) = handler.child_by_field_name("body") {
                    walk_ecmascript_block(body, builder);
                }
                builder.scopes.pop();
            }
            if let Some(fin) = node.child_by_field_name("finalizer") {
                builder.next_block();
                if let Some(body) = fin.child_by_field_name("body") {
                    walk_ecmascript_block(body, builder);
                }
            }
            builder.next_block();
        }
        "switch_statement" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_ecmascript_expr_reads(val, builder, false);
            }
            if let Some(body) = node.child_by_field_name("body") {
                for i in 0..body.child_count() {
                    if let Some(case) = body.child(i) {
                        if matches!(case.kind(), "switch_case" | "switch_default") {
                            builder.next_block();
                            builder.scopes.push(HashMap::new());
                            for j in 0..case.child_count() {
                                if let Some(ch) = case.child(j) {
                                    if !matches!(ch.kind(), "case" | "default" | ":") {
                                        walk_ecmascript_stmt(ch, builder);
                                    }
                                }
                            }
                            builder.scopes.pop();
                        }
                    }
                }
            }
            builder.next_block();
        }
        "function_declaration" | "generator_function_declaration" => {}
        _ => walk_ecmascript_expr_reads(node, builder, false),
    }
}

fn build_ecmascript_dfg(fn_node: Node<'_>, key: FunctionKey, source: &[u8]) -> FunctionDfg {
    let mut builder = DfgBuilder::new(source);
    if let Some(params) = fn_node.child_by_field_name("parameters") {
        let mut binds = Vec::new();
        let mut defaults = Vec::new();
        collect_js_pattern_bindings(params, &mut binds, &mut defaults);
        for d in defaults {
            walk_ecmascript_expr_reads(d, &mut builder, false);
        }
        for b in binds {
            let name = builder.text(b).to_string();
            let line = b.start_position().row as u32 + 1;
            builder.bind_var(name, DfgBindingKind::Param, line, false);
        }
    } else if let Some(param) = fn_node.child_by_field_name("parameter") {
        let name = builder.text(param).to_string();
        let line = param.start_position().row as u32 + 1;
        builder.bind_var(name, DfgBindingKind::Param, line, false);
    }
    if let Some(body) = fn_node.child_by_field_name("body") {
        if body.kind() == "statement_block" {
            walk_ecmascript_block(body, &mut builder);
        } else {
            // Expression-body arrow function (`const f = x => x + 1`)
            walk_ecmascript_expr_reads(body, &mut builder, true);
        }
    }
    let (bindings, advisories) = builder.finalize();
    FunctionDfg {
        key,
        bindings,
        advisories,
    }
}

// ---------------------------------------------------------------------------
// Go scope-aware DFG builder
// ---------------------------------------------------------------------------

fn go_extract_receiver_type(method_node: Node<'_>, source: &[u8]) -> Option<String> {
    let recv = method_node.child_by_field_name("receiver")?;
    for i in 0..recv.child_count() {
        let param = recv.child(i)?;
        if param.kind() == "parameter_declaration" {
            let ty = param.child_by_field_name("type")?;
            let text = ty.utf8_text(source).unwrap_or("").trim();
            let stripped = text.trim_start_matches('*').trim();
            if !stripped.is_empty() {
                return Some(stripped.to_string());
            }
        }
    }
    None
}

fn go_bind_params(param_list: Node<'_>, builder: &mut DfgBuilder<'_>) {
    for i in 0..param_list.child_count() {
        let Some(decl) = param_list.child(i) else {
            continue;
        };
        if !matches!(
            decl.kind(),
            "parameter_declaration" | "variadic_parameter_declaration"
        ) {
            continue;
        }
        let mut cursor = decl.walk();
        for ch in decl.children_by_field_name("name", &mut cursor) {
            let name = builder.text(ch).to_string();
            if !name.is_empty() && name != "_" {
                let line = ch.start_position().row as u32 + 1;
                builder.bind_var(name, DfgBindingKind::Param, line, false);
            }
        }
    }
}

fn walk_go_closure_free_reads(
    node: Node<'_>,
    builder: &mut DfgBuilder<'_>,
    local_shadows: &mut HashSet<String>,
    escapes: bool,
) {
    let kind = node.kind();
    match kind {
        "func_literal" => {
            let mut inner_shadows = local_shadows.clone();
            if let Some(params) = node.child_by_field_name("parameters") {
                for i in 0..params.child_count() {
                    if let Some(decl) = params.child(i) {
                        if matches!(
                            decl.kind(),
                            "parameter_declaration" | "variadic_parameter_declaration"
                        ) {
                            let mut cursor = decl.walk();
                            for ch in decl.children_by_field_name("name", &mut cursor) {
                                let name = builder.text(ch).to_string();
                                if name != "_" {
                                    inner_shadows.insert(name);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                walk_go_closure_free_reads(body, builder, &mut inner_shadows, escapes);
            }
            return;
        }
        "short_var_declaration" => {
            if let Some(right) = node.child_by_field_name("right") {
                walk_go_closure_free_reads(right, builder, local_shadows, escapes);
            }
            if let Some(left) = node.child_by_field_name("left") {
                for i in 0..left.child_count() {
                    if let Some(ch) = left.child(i) {
                        if ch.kind() == "identifier" {
                            let name = builder.text(ch).to_string();
                            if name != "_" {
                                local_shadows.insert(name);
                            }
                        }
                    }
                }
            }
            return;
        }
        "var_spec" | "const_spec" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_go_closure_free_reads(val, builder, local_shadows, escapes);
            }
            let mut cursor = node.walk();
            for ch in node.children_by_field_name("name", &mut cursor) {
                let name = builder.text(ch).to_string();
                if name != "_" {
                    local_shadows.insert(name);
                }
            }
            return;
        }
        "range_clause" => {
            if let Some(right) = node.child_by_field_name("right") {
                walk_go_closure_free_reads(right, builder, local_shadows, escapes);
            }
            if let Some(op) = node.child_by_field_name("operator") {
                if op.kind() == ":=" {
                    if let Some(left) = node.child_by_field_name("left") {
                        for i in 0..left.child_count() {
                            if let Some(ch) = left.child(i) {
                                if ch.kind() == "identifier" {
                                    let name = builder.text(ch).to_string();
                                    if name != "_" {
                                        local_shadows.insert(name);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            return;
        }
        "selector_expression" => {
            if let Some(op) = node.child_by_field_name("operand") {
                walk_go_closure_free_reads(op, builder, local_shadows, escapes);
            }
            return;
        }
        "type_assertion_expression" => {
            if let Some(op) = node.child_by_field_name("operand") {
                walk_go_closure_free_reads(op, builder, local_shadows, escapes);
            }
            return;
        }
        "keyed_element" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_go_closure_free_reads(val, builder, local_shadows, escapes);
            } else if let Some(last) = node.named_child(node.named_child_count().saturating_sub(1))
            {
                walk_go_closure_free_reads(last, builder, local_shadows, escapes);
            }
            return;
        }
        "type_identifier" | "field_identifier" | "package_identifier" => return,
        "identifier" => {
            let name = builder.text(node).to_string();
            if name != "_" && !local_shadows.contains(&name) {
                let line = node.start_position().row as u32 + 1;
                builder.record_read(&name, line, escapes);
            }
            return;
        }
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_go_closure_free_reads(ch, builder, local_shadows, escapes);
        }
    }
}

fn walk_go_expr_reads(node: Node<'_>, builder: &mut DfgBuilder<'_>, escapes: bool) {
    let kind = node.kind();
    match kind {
        "func_literal" => {
            let mut shadows = HashSet::new();
            walk_go_closure_free_reads(node, builder, &mut shadows, true);
            return;
        }
        "selector_expression" => {
            if let Some(op) = node.child_by_field_name("operand") {
                walk_go_expr_reads(op, builder, escapes);
            }
            return;
        }
        "type_assertion_expression" => {
            if let Some(op) = node.child_by_field_name("operand") {
                walk_go_expr_reads(op, builder, escapes);
            }
            return;
        }
        "keyed_element" => {
            if let Some(val) = node.child_by_field_name("value") {
                walk_go_expr_reads(val, builder, escapes);
            } else if let Some(last) = node.named_child(node.named_child_count().saturating_sub(1))
            {
                walk_go_expr_reads(last, builder, escapes);
            }
            return;
        }
        "type_identifier" | "field_identifier" | "package_identifier" => return,
        "identifier" => {
            let name = builder.text(node).to_string();
            if name != "_" {
                let line = node.start_position().row as u32 + 1;
                builder.record_read(&name, line, escapes);
            }
            return;
        }
        _ => {}
    }
    for i in 0..node.child_count() {
        if let Some(ch) = node.child(i) {
            walk_go_expr_reads(ch, builder, escapes);
        }
    }
}

fn walk_go_block(block: Node<'_>, builder: &mut DfgBuilder<'_>) {
    builder.scopes.push(HashMap::new());
    for i in 0..block.child_count() {
        if let Some(ch) = block.child(i) {
            if !matches!(ch.kind(), "{" | "}" | "comment") {
                walk_go_stmt(ch, builder);
            }
        }
    }
    builder.scopes.pop();
}

fn walk_go_stmt(node: Node<'_>, builder: &mut DfgBuilder<'_>) {
    let kind = node.kind();
    match kind {
        "block" => walk_go_block(node, builder),
        "statement_list" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    walk_go_stmt(ch, builder);
                }
            }
        }
        "short_var_declaration" => {
            if let Some(right) = node.child_by_field_name("right") {
                walk_go_expr_reads(right, builder, false);
            }
            if let Some(left) = node.child_by_field_name("left") {
                for i in 0..left.child_count() {
                    if let Some(ch) = left.child(i) {
                        if ch.kind() == "identifier" {
                            let name = builder.text(ch).to_string();
                            if name == "_" {
                                continue;
                            }
                            let line = ch.start_position().row as u32 + 1;
                            if builder.is_declared_in_current_scope(&name) {
                                builder.record_assign_existing(&name, line);
                            } else {
                                builder.bind_var(name, DfgBindingKind::MutLocal, line, false);
                            }
                        }
                    }
                }
            }
        }
        "var_declaration" | "const_declaration" => {
            let bkind = if kind == "var_declaration" {
                DfgBindingKind::MutLocal
            } else {
                DfgBindingKind::Local
            };
            for i in 0..node.child_count() {
                if let Some(spec) = node.child(i) {
                    if matches!(spec.kind(), "var_spec" | "const_spec") {
                        if let Some(val) = spec.child_by_field_name("value") {
                            walk_go_expr_reads(val, builder, false);
                        }
                        let mut cursor = spec.walk();
                        for name_node in spec.children_by_field_name("name", &mut cursor) {
                            let name = builder.text(name_node).to_string();
                            if name != "_" {
                                let line = name_node.start_position().row as u32 + 1;
                                builder.bind_var(name, bkind, line, false);
                            }
                        }
                    }
                }
            }
        }
        "assignment_statement" => {
            let is_compound = node
                .child_by_field_name("operator")
                .is_some_and(|o| builder.text(o) != "=");
            if let Some(right) = node.child_by_field_name("right") {
                walk_go_expr_reads(right, builder, false);
            }
            if let Some(left) = node.child_by_field_name("left") {
                if is_compound {
                    for i in 0..left.child_count() {
                        if let Some(ch) = left.child(i) {
                            if ch.kind() == "," {
                                continue;
                            }
                            walk_go_expr_reads(ch, builder, false);
                            if ch.kind() == "identifier" {
                                let name = builder.text(ch).to_string();
                                if name != "_" {
                                    if let Some(idx) = builder.lookup_active(&name) {
                                        builder.bindings[idx]
                                            .reassigned_lines
                                            .push(ch.start_position().row as u32 + 1);
                                    }
                                }
                            }
                        }
                    }
                } else {
                    for i in 0..left.child_count() {
                        if let Some(ch) = left.child(i) {
                            if ch.kind() == "," {
                                continue;
                            }
                            if ch.kind() == "identifier" {
                                let name = builder.text(ch).to_string();
                                if name != "_" {
                                    let line = ch.start_position().row as u32 + 1;
                                    builder.record_assign_existing(&name, line);
                                }
                            } else {
                                walk_go_expr_reads(ch, builder, false);
                            }
                        }
                    }
                }
            }
        }
        "inc_statement" | "dec_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if matches!(ch.kind(), "++" | "--") {
                        continue;
                    }
                    walk_go_expr_reads(ch, builder, false);
                    if ch.kind() == "identifier" {
                        let name = builder.text(ch).to_string();
                        if name != "_" {
                            if let Some(idx) = builder.lookup_active(&name) {
                                builder.bindings[idx]
                                    .reassigned_lines
                                    .push(ch.start_position().row as u32 + 1);
                            }
                        }
                    }
                }
            }
        }
        "return_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if ch.kind() != "return" {
                        walk_go_expr_reads(ch, builder, true);
                    }
                }
            }
        }
        "defer_statement" | "go_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if !matches!(ch.kind(), "defer" | "go") {
                        walk_go_expr_reads(ch, builder, true);
                    }
                }
            }
        }
        "if_statement" => {
            builder.scopes.push(HashMap::new());
            if let Some(init) = node.child_by_field_name("initializer") {
                walk_go_stmt(init, builder);
            }
            if let Some(cond) = node.child_by_field_name("condition") {
                walk_go_expr_reads(cond, builder, false);
            }
            builder.next_block();
            if let Some(cons) = node.child_by_field_name("consequence") {
                walk_go_block(cons, builder);
            }
            if let Some(alt) = node.child_by_field_name("alternative") {
                builder.next_block();
                walk_go_stmt(alt, builder);
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "for_statement" => {
            builder.scopes.push(HashMap::new());
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    match ch.kind() {
                        "range_clause" => {
                            if let Some(right) = ch.child_by_field_name("right") {
                                walk_go_expr_reads(right, builder, false);
                            }
                            let is_short_decl = ch
                                .child_by_field_name("operator")
                                .is_some_and(|op| op.kind() == ":=")
                                || (0..ch.child_count())
                                    .filter_map(|j| ch.child(j))
                                    .any(|c| c.kind() == ":=");
                            if let Some(left) = ch.child_by_field_name("left") {
                                for j in 0..left.child_count() {
                                    if let Some(id) = left.child(j) {
                                        if id.kind() == "identifier" {
                                            let name = builder.text(id).to_string();
                                            if name == "_" {
                                                continue;
                                            }
                                            let line = id.start_position().row as u32 + 1;
                                            if is_short_decl
                                                && !builder.is_declared_in_current_scope(&name)
                                            {
                                                builder.bind_var(
                                                    name,
                                                    DfgBindingKind::MutLocal,
                                                    line,
                                                    false,
                                                );
                                            } else {
                                                builder.record_assign_existing(&name, line);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        "for_clause" => {
                            if let Some(init) = ch.child_by_field_name("initializer") {
                                walk_go_stmt(init, builder);
                            }
                            if let Some(cond) = ch.child_by_field_name("condition") {
                                walk_go_expr_reads(cond, builder, false);
                            }
                            if let Some(upd) = ch.child_by_field_name("update") {
                                walk_go_stmt(upd, builder);
                            }
                        }
                        "block" => {
                            builder.next_block();
                            walk_go_block(ch, builder);
                        }
                        "for" => {}
                        _ => walk_go_expr_reads(ch, builder, false),
                    }
                }
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "expression_switch_statement" | "type_switch_statement" | "select_statement" => {
            builder.scopes.push(HashMap::new());
            if let Some(init) = node.child_by_field_name("initializer") {
                walk_go_stmt(init, builder);
            }
            if let Some(val) = node.child_by_field_name("value") {
                walk_go_expr_reads(val, builder, false);
            }
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    if matches!(
                        ch.kind(),
                        "expression_case" | "default_case" | "type_case" | "communication_case"
                    ) {
                        builder.next_block();
                        builder.scopes.push(HashMap::new());
                        for j in 0..ch.child_count() {
                            if let Some(c) = ch.child(j) {
                                if !matches!(c.kind(), "case" | "default" | ":") {
                                    walk_go_stmt(c, builder);
                                }
                            }
                        }
                        builder.scopes.pop();
                    }
                }
            }
            builder.scopes.pop();
            builder.next_block();
        }
        "expression_statement" => {
            for i in 0..node.child_count() {
                if let Some(ch) = node.child(i) {
                    walk_go_expr_reads(ch, builder, false);
                }
            }
        }
        _ => walk_go_expr_reads(node, builder, false),
    }
}

fn build_go_dfg(fn_node: Node<'_>, key: FunctionKey, source: &[u8]) -> FunctionDfg {
    let mut builder = DfgBuilder::new(source);
    if let Some(recv) = fn_node.child_by_field_name("receiver") {
        go_bind_params(recv, &mut builder);
    }
    if let Some(params) = fn_node.child_by_field_name("parameters") {
        go_bind_params(params, &mut builder);
    }
    if let Some(body) = fn_node.child_by_field_name("body") {
        walk_go_block(body, &mut builder);
    }
    let (bindings, advisories) = builder.finalize();
    FunctionDfg {
        key,
        bindings,
        advisories,
    }
}

fn validate_grammar_matches(
    lang: SupportedLanguage,
    ts_lang: &tree_sitter::Language,
) -> ParserResult<()> {
    let has = |kind: &str| ts_lang.id_for_node_kind(kind, true) != 0;
    let matches = match lang {
        SupportedLanguage::Rust => {
            has("function_item") && has("impl_item") && has("let_declaration")
        }
        SupportedLanguage::Python => {
            has("function_definition") && has("elif_clause") && has("list_comprehension")
        }
        SupportedLanguage::Go => {
            has("short_var_declaration") && has("defer_statement") && has("func_literal")
        }
        SupportedLanguage::TypeScript => {
            has("lexical_declaration")
                && has("type_alias_declaration")
                && !has("jsx_opening_element")
        }
        SupportedLanguage::Tsx => {
            has("lexical_declaration")
                && has("type_alias_declaration")
                && has("jsx_opening_element")
        }
        SupportedLanguage::JavaScript => {
            has("lexical_declaration") && has("arrow_function") && !has("type_alias_declaration")
        }
        SupportedLanguage::Css | SupportedLanguage::Html => {
            return Err(ParserError::UnsupportedLanguage(lang.to_string()));
        }
    };
    if !matches {
        return Err(ParserError::GrammarInitError(format!(
            "Tree-sitter grammar mismatch: provided grammar does not match {lang}"
        )));
    }
    Ok(())
}

/// Lazily extracts intra-procedural DFGs using an explicitly supplied Tree-sitter [`tree_sitter::Language`].
///
/// Validates that `ts_lang` matches `lang`, returning an error on mismatch or for unsupported
/// markup/stylesheet languages (`Css`, `Html`).
pub fn extract_function_dfgs_with_language(
    lang: SupportedLanguage,
    ts_lang: tree_sitter::Language,
    source: &[u8],
) -> ParserResult<Vec<FunctionDfg>> {
    validate_grammar_matches(lang, &ts_lang)?;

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
        if matches!(
            kind,
            "impl_item" | "class_definition" | "class_declaration" | "class_expression"
        ) {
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
        if lang == SupportedLanguage::Go
            && matches!(kind, "function_declaration" | "method_declaration")
        {
            let fn_name = node
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source).ok())
                .unwrap_or("<anon>")
                .trim()
                .to_string();
            let recv_type = if kind == "method_declaration" {
                go_extract_receiver_type(node, source)
            } else {
                enclosing.clone()
            };
            let key = FunctionKey {
                enclosing_type: recv_type,
                fn_name,
                start_line: node.start_position().row as u32 + 1,
                end_line: node.end_position().row as u32 + 1,
            };
            out.push(build_go_dfg(node, key, source));
            continue;
        }
        if matches!(
            lang,
            SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript
        ) {
            if matches!(
                kind,
                "function_declaration" | "generator_function_declaration" | "method_definition"
            ) {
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
                out.push(build_ecmascript_dfg(node, key, source));
                continue;
            }
            if kind == "variable_declarator" {
                if let (Some(name_node), Some(val_node)) = (
                    node.child_by_field_name("name"),
                    node.child_by_field_name("value"),
                ) {
                    if name_node.kind() == "identifier"
                        && matches!(
                            val_node.kind(),
                            "arrow_function" | "function_expression" | "generator_function"
                        )
                    {
                        let fn_name = name_node
                            .utf8_text(source)
                            .unwrap_or("<anon>")
                            .trim()
                            .to_string();
                        let key = FunctionKey {
                            enclosing_type: enclosing.clone(),
                            fn_name,
                            start_line: val_node.start_position().row as u32 + 1,
                            end_line: val_node.end_position().row as u32 + 1,
                        };
                        out.push(build_ecmascript_dfg(val_node, key, source));
                        continue;
                    }
                }
            }
        }
        for idx in (0..node.child_count()).rev() {
            if let Some(ch) = node.child(idx) {
                stack.push((ch, next_enclosing.clone()));
            }
        }
    }
    Ok(out)
}

/// Lazily extracts intra-procedural DFGs for all functions/methods in `source`.
pub fn extract_function_dfgs(
    lang: SupportedLanguage,
    source: &[u8],
) -> ParserResult<Vec<FunctionDfg>> {
    let ts_lang = match lang {
        SupportedLanguage::Rust => RustAdapter::new().tree_sitter_language(),
        SupportedLanguage::Python => PythonAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Go => tarkik_language::GoAdapter::new().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::TypeScript => {
            tarkik_language::TypeScriptAdapter::new_typescript().tree_sitter_language()
        }
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::Tsx => tarkik_language::TsxAdapter::new_tsx().tree_sitter_language(),
        #[cfg(feature = "bundled-extra-langs")]
        SupportedLanguage::JavaScript => {
            tarkik_language::JavaScriptAdapter::new_javascript().tree_sitter_language()
        }
        _ => return Err(ParserError::UnsupportedLanguage(lang.to_string())),
    };
    extract_function_dfgs_with_language(lang, ts_lang, source)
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

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_js_closure_capture_shadowing_and_conditional_overwrite() {
        let src = br#"
function compute(value) {
    let result = value;
    if (value > 10) {
        result = value * 2;
    }
    const callback = () => result;
    return callback();
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::JavaScript, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let d = &dfgs[0];
        assert_eq!(d.key.fn_name, "compute");
        assert!(
            d.advisories.is_empty(),
            "conditional overwrite + closure capture must have zero advisories: {:?}",
            d.advisories
        );
        let result_b = d.bindings.iter().find(|b| b.name == "result").unwrap();
        assert!(
            !result_b.uses.is_empty(),
            "closure capture must record read of `result`"
        );
        assert!(
            result_b.escapes_or_returned,
            "closure capture must mark `result` as escaping"
        );
        assert!(
            !result_b.reassigned_lines.is_empty(),
            "conditional assignment must record reassignment of `result`"
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_tsx_type_only_vs_runtime_read_and_jsx_component_tracking() {
        let src = br#"
type Props = {
    message: string;
    UI: any;
};

export const Banner = ({ message, UI }: Props) => {
    const label = message;
    return (
        <section className="banner">
            <Header title={label} />
            <UI.Footer />
        </section>
    );
};
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Tsx, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let d = &dfgs[0];
        assert_eq!(d.key.fn_name, "Banner");
        assert!(d.advisories.is_empty());
        // Destructured params must be bound
        assert!(d
            .bindings
            .iter()
            .any(|b| b.name == "message" && b.kind == DfgBindingKind::Param && !b.uses.is_empty()));
        assert!(d
            .bindings
            .iter()
            .any(|b| b.name == "UI" && b.kind == DfgBindingKind::Param && !b.uses.is_empty()));
        // JSX `{label}` expression counts as read
        assert!(d
            .bindings
            .iter()
            .any(|b| b.name == "label" && !b.uses.is_empty()));
        // Attribute names, intrinsic tags, and TS types must not appear as bindings
        assert!(d.bindings.iter().all(|b| b.name != "Props"));
        assert!(d.bindings.iter().all(|b| b.name != "section"));
        assert!(d.bindings.iter().all(|b| b.name != "className"));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_tsx_jsx_component_read_tracks_local_component_binding() {
        let src = br#"
export function Wrapper(Header: any) {
    return (
        <section className="wrap">
            <Header title="ok" />
        </section>
    );
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Tsx, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let header = dfgs[0]
            .bindings
            .iter()
            .find(|b| b.name == "Header")
            .unwrap();
        assert!(
            !header.uses.is_empty(),
            "uppercase JSX component <Header /> must count as a read"
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_go_short_var_range_blank_suppression_mutation_and_closure() {
        let src = br#"
package demo

func process(items []int) int {
    sum := 0
    for _, v := range items {
        sum += v
    }
    _ = sum
    sum++
    fn := func() int {
        return sum
    }
    return fn()
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Go, src).unwrap();
        assert_eq!(dfgs.len(), 1);
        let d = &dfgs[0];
        assert_eq!(d.key.fn_name, "process");
        assert!(
            d.advisories.is_empty(),
            "Go blank identifier and valid mutations must have zero advisories: {:?}",
            d.advisories
        );
        // Blank identifier `_` must never be emitted as a binding
        assert!(d.bindings.iter().all(|b| b.name != "_"));
        // `sum` must track reads, reassignment (`+=` and `++`), and closure escape
        let sum = d.bindings.iter().find(|b| b.name == "sum").unwrap();
        assert!(!sum.uses.is_empty());
        assert!(sum.reassigned_lines.len() >= 2);
        assert!(sum.escapes_or_returned);
        // `v` from `range` must be bound and read
        assert!(d
            .bindings
            .iter()
            .any(|b| b.name == "v" && !b.uses.is_empty()));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_mismatched_grammar_rejected_and_markup_unsupported() {
        let rust_lang = RustAdapter::new().tree_sitter_language();
        let go_err = extract_function_dfgs_with_language(
            SupportedLanguage::Go,
            rust_lang.clone(),
            b"package p",
        )
        .unwrap_err();
        assert!(
            matches!(go_err, ParserError::GrammarInitError(_)),
            "expected GrammarInitError for mismatched Go/Rust grammar, got {go_err:?}"
        );

        let ts_lang = tarkik_language::TypeScriptAdapter::new_typescript().tree_sitter_language();
        let tsx_err =
            extract_function_dfgs_with_language(SupportedLanguage::Tsx, ts_lang, b"const x = 1;")
                .unwrap_err();
        assert!(
            matches!(tsx_err, ParserError::GrammarInitError(_)),
            "expected GrammarInitError for mismatched Tsx/TypeScript grammar, got {tsx_err:?}"
        );

        let html_err =
            extract_function_dfgs_with_language(SupportedLanguage::Html, rust_lang, b"<div/>")
                .unwrap_err();
        assert!(
            matches!(html_err, ParserError::UnsupportedLanguage(_)),
            "expected UnsupportedLanguage for Html, got {html_err:?}"
        );
    }

    #[test]
    fn test_unused_and_reassigned_bindings_helpers() {
        let rust_src = br#"
pub fn sample(seed: i32) -> i32 {
    let _discard = 1;
    let unused_val = 2;
    let mut acc = seed;
    acc = acc + 1;
    acc
}
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Rust, rust_src).unwrap();
        let f = dfgs.iter().find(|d| d.key.fn_name == "sample").unwrap();
        let unused: Vec<&str> = f
            .unused_bindings()
            .iter()
            .map(|b| b.name.as_str())
            .collect();
        assert!(
            unused.contains(&"unused_val"),
            "expected unused_val in {unused:?}"
        );
        assert!(!unused.contains(&"_discard"), "_discard must be suppressed");
        assert!(!unused.contains(&"acc"), "acc is returned/used");
        assert!(
            f.reassigned_bindings().iter().any(|b| b.name == "acc"),
            "expected acc in reassigned_bindings"
        );
    }
}
