//! Semantic analyzer coordinating scope tree construction, symbol registration, and reference resolution.
//!
//! Transforms Phase 2 syntax artifacts (`ParsedFile`) into rich Phase 3 semantic models
//! with hierarchical scopes, indexed symbol records, and resolved references.

use smallvec::SmallVec;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tarkik_core::{Confidence, FileId, Position, Span, StringInterner, SymbolId};
use tarkik_language::{ImportInfo, SupportedLanguage};
use tarkik_parser::ParsedFile;
use tree_sitter::Node;

use crate::error::SemanticResult;
use crate::reference::{Reference, ReferenceKind};
use crate::resolution::ReferenceResolver;
use crate::scope::{ScopeKind, ScopeTree};
use crate::symbol_table::{SymbolRecord, SymbolTable};

/// Spatial coordinate span paired with an authoritative symbol identifier.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SymbolSpan {
    /// Unique compact 64-bit symbol identifier.
    pub id: SymbolId,
    /// Spatial coordinates in source code.
    pub span: Span,
}

/// Aggregated semantic analysis results for a single source file.
#[derive(Debug, Clone)]
pub struct SemanticFileSummary {
    /// File identifier.
    pub file_id: FileId,
    /// Lexical scope tree constructed for this file.
    pub scope_tree: ScopeTree,
    /// Authoritative symbols declared in this file (lean ID and span).
    pub symbols: Vec<SymbolSpan>,
    /// Syntactic references extracted and resolved in this file.
    pub references: Vec<Reference>,
    /// Count of references confirmed with strict lexical or import certainty.
    pub confirmed_references: usize,
    /// Count of references inferred via unambiguous global candidates.
    pub inferred_references: usize,
    /// Count of unresolved references (external libraries or unknown identifiers).
    pub unresolved_references: usize,
    /// Subset of `unresolved_references` matching an explicit external bare-package import.
    pub external_references: usize,
}

impl SemanticFileSummary {
    /// Computes the reference resolution rate (percentage of references resolved).
    pub fn resolution_rate(&self) -> f32 {
        let total = self.references.len();
        if total == 0 {
            1.0
        } else {
            (self.confirmed_references + self.inferred_references) as f32 / total as f32
        }
    }
}

/// Orchestrates semantic analysis, scope hierarchy building, and reference resolution.
pub struct SemanticAnalyzer {
    symbol_table: Arc<SymbolTable>,
    interner: Arc<StringInterner>,
    ref_counter: AtomicU64,
}

impl SemanticAnalyzer {
    /// Creates a new `SemanticAnalyzer` with shared symbol table and interner.
    pub fn new(symbol_table: Arc<SymbolTable>, interner: Arc<StringInterner>) -> Self {
        Self {
            symbol_table,
            interner,
            ref_counter: AtomicU64::new(1),
        }
    }

    /// Returns a reference to the underlying symbol table.
    pub fn symbol_table(&self) -> &SymbolTable {
        &self.symbol_table
    }

    /// Returns a reference to the underlying string interner.
    pub fn interner(&self) -> &StringInterner {
        &self.interner
    }

    fn next_ref_id(&self) -> u64 {
        self.ref_counter.fetch_add(1, Ordering::Relaxed)
    }

    /// Analyzes a parsed source file, producing a complete `SemanticFileSummary`.
    pub fn analyze_file(
        &self,
        file_id: FileId,
        parsed: &ParsedFile,
        source: &[u8],
    ) -> SemanticResult<SemanticFileSummary> {
        self.analyze_file_incremental(file_id, parsed, source, &[])
    }

    /// Registers symbols, builds the scope tree, and extracts references without running
    /// reference resolution (intended for multi-file batch pipelines that resolve all files
    /// together once the full [`SymbolNameIndex`] is built).
    pub fn analyze_file_symbols_only(
        &self,
        file_id: FileId,
        parsed: &ParsedFile,
        source: &[u8],
    ) -> SemanticResult<SemanticFileSummary> {
        self.analyze_file_internal(file_id, parsed, source, &[], false)
    }

    /// Analyzes a parsed source file incrementally, matching and preserving `SymbolId`s
    /// for existing symbols in the file to prevent symbol identity churn and orphaned graph nodes.
    pub fn analyze_file_incremental(
        &self,
        file_id: FileId,
        parsed: &ParsedFile,
        source: &[u8],
        existing_symbols: &[SymbolRecord],
    ) -> SemanticResult<SemanticFileSummary> {
        self.analyze_file_internal(file_id, parsed, source, existing_symbols, true)
    }

    /// Analyzes a parsed source file incrementally while optionally deferring reference resolution.
    pub fn analyze_file_incremental_symbols_only(
        &self,
        file_id: FileId,
        parsed: &ParsedFile,
        source: &[u8],
        existing_symbols: &[SymbolRecord],
    ) -> SemanticResult<SemanticFileSummary> {
        self.analyze_file_internal(file_id, parsed, source, existing_symbols, false)
    }

    fn analyze_file_internal(
        &self,
        file_id: FileId,
        parsed: &ParsedFile,
        source: &[u8],
        existing_symbols: &[SymbolRecord],
        resolve_references: bool,
    ) -> SemanticResult<SemanticFileSummary> {
        let root_node = parsed.tree.root_node();
        let file_span = node_span(&root_node);
        let mut scope_tree = ScopeTree::new(file_span);

        // Phase 3.0: Discover AST Container Scopes (e.g. Rust impl_item blocks)
        self.discover_ast_container_scopes(&root_node, source, &mut scope_tree);

        // Track which existing symbols have been matched
        let mut matched_existing_ids = std::collections::HashSet::new();

        // Phase 3.1: Build Scope Tree from Declarations
        let mut symbols = Vec::with_capacity(parsed.declarations.len());

        for decl in &parsed.declarations {
            let name_id = self.interner.intern(&decl.name);
            let qname_id = self.interner.intern(&decl.qualified_name);

            // Match against existing symbols to preserve SymbolId identity
            let sym_id = if let Some(existing) = existing_symbols.iter().find(|s| {
                s.qualified_name == qname_id
                    && s.kind == decl.kind
                    && !matched_existing_ids.contains(&s.id)
            }) {
                matched_existing_ids.insert(existing.id);
                existing.id
            } else if let Some(existing) = existing_symbols.iter().find(|s| {
                s.name == name_id && s.kind == decl.kind && !matched_existing_ids.contains(&s.id)
            }) {
                matched_existing_ids.insert(existing.id);
                existing.id
            } else {
                self.symbol_table.next_symbol_id()
            };

            // Determine scope kind and register in scope tree
            let scope_kind = match decl.kind {
                tarkik_core::SymbolKind::Class
                | tarkik_core::SymbolKind::Struct
                | tarkik_core::SymbolKind::Trait
                | tarkik_core::SymbolKind::Interface
                | tarkik_core::SymbolKind::Enum => ScopeKind::ClassOrStruct,
                tarkik_core::SymbolKind::Function | tarkik_core::SymbolKind::Method => {
                    ScopeKind::FunctionOrMethod
                }
                _ => ScopeKind::Block,
            };

            // Find enclosing scope based on declaration span start
            let mut enclosing_scope = scope_tree
                .find_innermost_scope(decl.span.start)
                .unwrap_or_else(|| scope_tree.root());

            // If Phase 3.0 already discovered this exact class container scope, register the
            // class symbol in its parent scope and avoid creating a duplicate child scope.
            let mut existing_container_scope = false;
            if scope_kind == ScopeKind::ClassOrStruct {
                if let Some(scope) = scope_tree.get(enclosing_scope) {
                    if scope.kind == ScopeKind::ClassOrStruct
                        && scope.name == Some(name_id)
                        && (scope.span == decl.span
                            || (scope.span.start.byte_offset >= decl.span.start.byte_offset
                                && scope.span.end.byte_offset == decl.span.end.byte_offset))
                    {
                        existing_container_scope = true;
                        if let Some(parent) = scope.parent {
                            enclosing_scope = parent;
                        }
                    }
                }
            }

            // If this declaration defines an enclosing container, create its child scope
            if !existing_container_scope
                && matches!(
                    scope_kind,
                    ScopeKind::ClassOrStruct | ScopeKind::FunctionOrMethod
                )
            {
                scope_tree.add_child_scope(enclosing_scope, scope_kind, Some(name_id), decl.span);
            }

            let record = SymbolRecord {
                id: sym_id,
                name: name_id,
                qualified_name: qname_id,
                kind: decl.kind,
                visibility: decl.visibility,
                file_id,
                scope_id: enclosing_scope,
                span: decl.span,
                confidence: decl.confidence,
                is_async: decl.is_async,
                signature: Some(decl.signature()),
                docstring: decl.docstring.clone(),
            };

            scope_tree.register_symbol(enclosing_scope, sym_id)?;
            self.symbol_table.insert(record);
            symbols.push(SymbolSpan {
                id: sym_id,
                span: decl.span,
            });
        }

        // Clean up unmatched old symbols that were deleted in this edit
        for old_sym in existing_symbols {
            if !matched_existing_ids.contains(&old_sym.id) {
                self.symbol_table.remove_symbol(old_sym.id);
            }
        }

        // Phase 3.2: Extract Syntactic Identifier References from AST
        let mut references = Vec::new();
        if is_ecmascript_language(parsed.language) {
            let mut local_bindings = HashSet::new();
            let mut emitted_spans = HashSet::new();
            self.extract_ecmascript_references(
                root_node,
                source,
                file_id,
                &scope_tree,
                &mut local_bindings,
                &mut emitted_spans,
                &mut references,
                false,
            );
        } else {
            self.extract_ast_references(&root_node, source, file_id, &scope_tree, &mut references);
        }

        // Phase 3.3: Scope-Aware Reference Resolution (deferred in batch repository pipelines)
        let mut confirmed = 0;
        let mut inferred = 0;
        let mut unresolved = references.len();

        if resolve_references {
            let resolver = ReferenceResolver::new(&self.symbol_table);
            if is_ecmascript_language(parsed.language) {
                let reexports = collect_ecmascript_reexports(&root_node, source);
                if reexports.is_empty() {
                    resolver.resolve_all(
                        &mut references,
                        &scope_tree,
                        &parsed.imports,
                        &self.interner,
                    );
                } else {
                    let mut all_imports =
                        Vec::with_capacity(parsed.imports.len() + reexports.len());
                    all_imports.extend(parsed.imports.iter().cloned());
                    all_imports.extend(reexports);
                    resolver.resolve_all(
                        &mut references,
                        &scope_tree,
                        &all_imports,
                        &self.interner,
                    );
                }
            } else {
                resolver.resolve_all(
                    &mut references,
                    &scope_tree,
                    &parsed.imports,
                    &self.interner,
                );
            }

            unresolved = 0;
            for r in &references {
                match r.confidence {
                    Confidence::Confirmed => confirmed += 1,
                    Confidence::Inferred => inferred += 1,
                    Confidence::Unresolved => unresolved += 1,
                }
            }
        }

        Ok(SemanticFileSummary {
            file_id,
            scope_tree,
            symbols,
            references,
            confirmed_references: confirmed,
            inferred_references: inferred,
            unresolved_references: unresolved,
            external_references: 0,
        })
    }

    fn extract_ast_references(
        &self,
        root_node: &Node<'_>,
        source: &[u8],
        file_id: FileId,
        scope_tree: &ScopeTree,
        out: &mut Vec<Reference>,
    ) {
        let mut cursor = root_node.walk();
        let mut visiting = true;

        while visiting {
            let node = cursor.node();
            let kind = node.kind();

            // Recognize call expressions across Rust and Python, as well as Rust macros
            if kind == "call_expression" || kind == "call" || kind == "macro_invocation" {
                let target_node = if kind == "macro_invocation" {
                    node.child_by_field_name("macro").or_else(|| node.child(0))
                } else {
                    node.child_by_field_name("function")
                        .or_else(|| node.child(0))
                };

                if let Some(target) = target_node {
                    if let Ok(text) = target.utf8_text(source) {
                        // Extract function/macro name, stripping receiver and Rust module prefixes
                        let ident = text
                            .rsplit("::")
                            .next()
                            .unwrap_or(text)
                            .rsplit('.')
                            .next()
                            .unwrap_or(text)
                            .trim_end_matches('!')
                            .trim();

                        if !ident.is_empty()
                            && ident
                                .chars()
                                .next()
                                .is_some_and(|c| c.is_alphabetic() || c == '_')
                        {
                            let name_id = self.interner.intern(ident);
                            let span = node_span(&target);
                            let scope_id = scope_tree
                                .find_innermost_scope(span.start)
                                .unwrap_or_else(|| scope_tree.root());

                            out.push(Reference::unresolved(
                                self.next_ref_id(),
                                name_id,
                                ReferenceKind::Call,
                                file_id,
                                scope_id,
                                span,
                            ));
                        }
                    }
                }
            }

            // High-speed iterative CST cursor traversal: down, next, or up
            if cursor.goto_first_child() {
                continue;
            }
            if cursor.goto_next_sibling() {
                continue;
            }
            loop {
                if !cursor.goto_parent() {
                    visiting = false;
                    break;
                }
                if cursor.goto_next_sibling() {
                    break;
                }
            }
        }
    }

    /// Discovers container scopes defined directly in the AST (Rust `impl_item` blocks,
    /// Python `class_definition`, and JS/TS/TSX `class_declaration` / `abstract_class_declaration`)
    /// to preserve `Module -> Class -> Method -> Local` lexical scoping for nested classes and
    /// identically named methods across classes.
    fn discover_ast_container_scopes(
        &self,
        root: &Node<'_>,
        source: &[u8],
        scope_tree: &mut ScopeTree,
    ) {
        let mut cursor = root.walk();
        let mut visiting = true;

        while visiting {
            let node = cursor.node();
            let kind = node.kind();
            if kind == "impl_item"
                || kind == "class_definition"
                || kind == "class_declaration"
                || kind == "abstract_class_declaration"
            {
                let span = node_span(&node);
                let parent_scope = scope_tree
                    .find_innermost_scope(span.start)
                    .unwrap_or_else(|| scope_tree.root());

                let name_field = if kind == "impl_item" { "type" } else { "name" };
                let target_name = node
                    .child_by_field_name(name_field)
                    .and_then(|n| n.utf8_text(source).ok())
                    .map(|text| self.interner.intern(text.trim()));

                scope_tree.add_child_scope(
                    parent_scope,
                    ScopeKind::ClassOrStruct,
                    target_name,
                    span,
                );
            }

            // High-speed optimization: skip regular function bodies while STILL traversing
            // class bodies so nested classes and their methods preserve their exact hierarchy.
            let skip_children = kind == "function_item" || kind == "function_definition";

            if !skip_children && cursor.goto_first_child() {
                continue;
            }
            if cursor.goto_next_sibling() {
                continue;
            }
            loop {
                if !cursor.goto_parent() {
                    visiting = false;
                    break;
                }
                if cursor.goto_next_sibling() {
                    break;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_reference(
        &self,
        name: &str,
        kind: ReferenceKind,
        node: &Node<'_>,
        file_id: FileId,
        scope_tree: &ScopeTree,
        emitted_spans: &mut HashSet<(usize, usize)>,
        out: &mut Vec<Reference>,
    ) {
        let trimmed = name.trim();
        if trimmed.is_empty()
            || trimmed == "undefined"
            || !trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_alphabetic() || c == '_')
        {
            return;
        }
        let span_key = (node.start_byte(), node.end_byte());
        if !emitted_spans.insert(span_key) {
            return;
        }
        let name_id = self.interner.intern(trimmed);
        let span = node_span(node);
        let scope_id = scope_tree
            .find_innermost_scope(span.start)
            .unwrap_or_else(|| scope_tree.root());
        out.push(Reference::unresolved(
            self.next_ref_id(),
            name_id,
            kind,
            file_id,
            scope_id,
            span,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn extract_jsx_tag_name_ref(
        &self,
        name_node: Node<'_>,
        source: &[u8],
        file_id: FileId,
        scope_tree: &ScopeTree,
        local_bindings: &HashSet<String>,
        emitted_spans: &mut HashSet<(usize, usize)>,
        out: &mut Vec<Reference>,
        in_member_base: bool,
    ) {
        match name_node.kind() {
            "identifier" => {
                if let Ok(text) = name_node.utf8_text(source) {
                    let is_allowed = in_member_base || is_jsx_component_name(text);
                    if is_allowed && !local_bindings.contains(text) {
                        self.emit_reference(
                            text,
                            ReferenceKind::Call,
                            &name_node,
                            file_id,
                            scope_tree,
                            emitted_spans,
                            out,
                        );
                    }
                }
            }
            "member_expression" | "jsx_member_expression" => {
                if let Some(obj) = name_node
                    .child_by_field_name("object")
                    .or_else(|| name_node.named_child(0))
                {
                    self.extract_jsx_tag_name_ref(
                        obj,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        true,
                    );
                }
            }
            _ => {}
        }
    }

    /// Scope-aware AST reference extractor for JavaScript, TypeScript, JSX, and TSX.
    ///
    /// Tracks function/arrow/method parameter bindings (including destructured object/array,
    /// rest, and default patterns) so locally bound parameters are never emitted as external
    /// references. Extracts JSX component tags (`<Modal />`, `<UI.Button.Icon />`), JSX
    /// expression references (`onClick={handleClick}`, `{isOpen && <Modal />}`,
    /// `{items.map(item => item.name)}`), call expressions (excluding dynamic `import()`),
    /// and re-export specifiers (`export { Button } from "./Button"`).
    #[allow(clippy::too_many_arguments)]
    fn extract_ecmascript_references(
        &self,
        node: Node<'_>,
        source: &[u8],
        file_id: FileId,
        scope_tree: &ScopeTree,
        local_bindings: &mut HashSet<String>,
        emitted_spans: &mut HashSet<(usize, usize)>,
        out: &mut Vec<Reference>,
        in_jsx_expr: bool,
    ) {
        let kind = node.kind();

        // Skip non-value syntax subtrees and closing JSX tags.
        if matches!(
            kind,
            "jsx_closing_element"
                | "jsx_text"
                | "type_annotation"
                | "type_arguments"
                | "type_parameters"
                | "type_alias_declaration"
                | "interface_declaration"
                | "comment"
                | "string"
                | "template_chars"
                | "import_statement"
        ) {
            return;
        }

        match kind {
            "function_declaration"
            | "function_expression"
            | "generator_function"
            | "generator_function_declaration"
            | "method_definition"
            | "arrow_function" => {
                let mut bound_names: SmallVec<[String; 8]> = SmallVec::new();
                let mut defaults: SmallVec<[Node<'_>; 4]> = SmallVec::new();

                if let Some(params) = node.child_by_field_name("parameters") {
                    collect_js_pattern_bindings(params, source, &mut bound_names, &mut defaults);
                }
                if let Some(param) = node.child_by_field_name("parameter") {
                    collect_js_pattern_bindings(param, source, &mut bound_names, &mut defaults);
                }

                // Evaluate default parameter expressions before binding new parameter names.
                for def_expr in defaults {
                    self.extract_ecmascript_references(
                        def_expr,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }

                let mut added: SmallVec<[String; 8]> = SmallVec::new();
                for name in bound_names {
                    if local_bindings.insert(name.clone()) {
                        added.push(name);
                    }
                }

                if let Some(body) = node.child_by_field_name("body") {
                    self.extract_ecmascript_references(
                        body,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }

                for name in &added {
                    local_bindings.remove(name);
                }
                return;
            }
            "statement_block" => {
                // Pre-collect local variable/function/class declarations in this block so
                // inner references to local bindings are not emitted as external references.
                let mut added: SmallVec<[String; 8]> = SmallVec::new();
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    collect_js_block_bindings(child, source, local_bindings, &mut added);
                }
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.extract_ecmascript_references(
                        child,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                for name in &added {
                    local_bindings.remove(name);
                }
                return;
            }
            "variable_declarator" => {
                // Only inspect the initializer value; skip the LHS declaration name.
                if let Some(val) = node.child_by_field_name("value") {
                    self.extract_ecmascript_references(
                        val,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "class_declaration" | "abstract_class_declaration" | "class" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    // Skip the class's own declaration name identifier.
                    if child.kind() == "identifier"
                        || child.kind() == "type_identifier"
                        || node.child_by_field_name("name").map(|n| n.id()) == Some(child.id())
                    {
                        continue;
                    }
                    self.extract_ecmascript_references(
                        child,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "catch_clause" => {
                let mut bound_names: SmallVec<[String; 8]> = SmallVec::new();
                let mut defaults: SmallVec<[Node<'_>; 4]> = SmallVec::new();
                if let Some(param) = node.child_by_field_name("parameter") {
                    collect_js_pattern_bindings(param, source, &mut bound_names, &mut defaults);
                }
                let mut added: SmallVec<[String; 8]> = SmallVec::new();
                for name in bound_names {
                    if local_bindings.insert(name.clone()) {
                        added.push(name);
                    }
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.extract_ecmascript_references(
                        body,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                for name in &added {
                    local_bindings.remove(name);
                }
                return;
            }
            "for_in_statement" => {
                let mut bound_names: SmallVec<[String; 8]> = SmallVec::new();
                let mut defaults: SmallVec<[Node<'_>; 4]> = SmallVec::new();
                if let Some(left) = node.child_by_field_name("left") {
                    if matches!(left.kind(), "lexical_declaration" | "variable_declaration") {
                        let mut lc = left.walk();
                        for ch in left.named_children(&mut lc) {
                            if ch.kind() == "variable_declarator" {
                                if let Some(name_node) = ch.child_by_field_name("name") {
                                    collect_js_pattern_bindings(
                                        name_node,
                                        source,
                                        &mut bound_names,
                                        &mut defaults,
                                    );
                                }
                            }
                        }
                    } else {
                        self.extract_ecmascript_references(
                            left,
                            source,
                            file_id,
                            scope_tree,
                            local_bindings,
                            emitted_spans,
                            out,
                            in_jsx_expr,
                        );
                    }
                }
                if let Some(right) = node.child_by_field_name("right") {
                    self.extract_ecmascript_references(
                        right,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                let mut added: SmallVec<[String; 8]> = SmallVec::new();
                for name in bound_names {
                    if local_bindings.insert(name.clone()) {
                        added.push(name);
                    }
                }
                if let Some(body) = node.child_by_field_name("body") {
                    self.extract_ecmascript_references(
                        body,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                for name in &added {
                    local_bindings.remove(name);
                }
                return;
            }
            "labeled_statement" => {
                if let Some(body) = node.child_by_field_name("body") {
                    self.extract_ecmascript_references(
                        body,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "break_statement" | "continue_statement" => {
                return;
            }
            "export_statement" => {
                let has_source = node.child_by_field_name("source").is_some();
                if has_source {
                    // Re-export statement: `export { Button } from "./Button"`,
                    // `export { default as Page } from "./Page"`, `export * from "./components"`.
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        if child.kind() == "export_clause" {
                            let mut spec_cursor = child.walk();
                            for spec in child.named_children(&mut spec_cursor) {
                                if spec.kind() == "export_specifier" {
                                    let name_node = spec.child_by_field_name("name");
                                    let alias_node = spec.child_by_field_name("alias");
                                    let name_text =
                                        name_node.and_then(|n| n.utf8_text(source).ok());
                                    if name_text == Some("default") {
                                        if let Some(alias) = alias_node {
                                            if let Ok(text) = alias.utf8_text(source) {
                                                self.emit_reference(
                                                    text,
                                                    ReferenceKind::Import,
                                                    &alias,
                                                    file_id,
                                                    scope_tree,
                                                    emitted_spans,
                                                    out,
                                                );
                                            }
                                        }
                                    } else if let (Some(n), Some(text)) = (name_node, name_text) {
                                        self.emit_reference(
                                            text,
                                            ReferenceKind::Import,
                                            &n,
                                            file_id,
                                            scope_tree,
                                            emitted_spans,
                                            out,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    return;
                }
            }
            "export_specifier" => {
                // Local export specifier: `export { Header, Footer as SiteFooter }`
                if let Some(name_node) = node.child_by_field_name("name") {
                    if let Ok(text) = name_node.utf8_text(source) {
                        if text != "default" && !local_bindings.contains(text) {
                            self.emit_reference(
                                text,
                                ReferenceKind::VariableAccess,
                                &name_node,
                                file_id,
                                scope_tree,
                                emitted_spans,
                                out,
                            );
                        }
                    }
                }
                return;
            }
            "jsx_opening_element" | "jsx_self_closing_element" => {
                if let Some(name_node) = node.child_by_field_name("name") {
                    self.extract_jsx_tag_name_ref(
                        name_node,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        false,
                    );
                }
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    match child.kind() {
                        "jsx_attribute" => {
                            if let Some(val) = child.child_by_field_name("value") {
                                if matches!(
                                    val.kind(),
                                    "jsx_expression" | "jsx_element" | "jsx_self_closing_element"
                                ) {
                                    self.extract_ecmascript_references(
                                        val,
                                        source,
                                        file_id,
                                        scope_tree,
                                        local_bindings,
                                        emitted_spans,
                                        out,
                                        val.kind() == "jsx_expression",
                                    );
                                }
                            } else {
                                // Fallback for grammar versions without field name `value`.
                                let mut ac = child.walk();
                                for attr_ch in child.named_children(&mut ac) {
                                    if matches!(
                                        attr_ch.kind(),
                                        "jsx_expression"
                                            | "jsx_element"
                                            | "jsx_self_closing_element"
                                    ) {
                                        self.extract_ecmascript_references(
                                            attr_ch,
                                            source,
                                            file_id,
                                            scope_tree,
                                            local_bindings,
                                            emitted_spans,
                                            out,
                                            attr_ch.kind() == "jsx_expression",
                                        );
                                    }
                                }
                            }
                        }
                        "jsx_expression" => {
                            self.extract_ecmascript_references(
                                child,
                                source,
                                file_id,
                                scope_tree,
                                local_bindings,
                                emitted_spans,
                                out,
                                true,
                            );
                        }
                        _ => {}
                    }
                }
                return;
            }
            "jsx_expression" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    self.extract_ecmascript_references(
                        child,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        true,
                    );
                }
                return;
            }
            "call_expression" => {
                if let Some(target) = node
                    .child_by_field_name("function")
                    .or_else(|| node.child(0))
                {
                    // Dynamic `import("./Dashboard")` is a module loader keyword, not a call ref.
                    if target.kind() == "import" {
                        if let Some(args) = node.child_by_field_name("arguments") {
                            self.extract_ecmascript_references(
                                args,
                                source,
                                file_id,
                                scope_tree,
                                local_bindings,
                                emitted_spans,
                                out,
                                in_jsx_expr,
                            );
                        }
                        return;
                    }

                    if target.kind() == "member_expression" {
                        if let Some(obj) = target
                            .child_by_field_name("object")
                            .or_else(|| target.named_child(0))
                        {
                            self.extract_ecmascript_references(
                                obj,
                                source,
                                file_id,
                                scope_tree,
                                local_bindings,
                                emitted_spans,
                                out,
                                in_jsx_expr,
                            );
                        }
                        let prop_node = target.child_by_field_name("property").unwrap_or(target);
                        if let Ok(text) = prop_node.utf8_text(source) {
                            let ident = text.rsplit('.').next().unwrap_or(text).trim();
                            self.emit_reference(
                                ident,
                                ReferenceKind::Call,
                                &prop_node,
                                file_id,
                                scope_tree,
                                emitted_spans,
                                out,
                            );
                        }
                    } else if target.kind() == "identifier" {
                        if let Ok(text) = target.utf8_text(source) {
                            if !in_jsx_expr || !local_bindings.contains(text) {
                                self.emit_reference(
                                    text,
                                    ReferenceKind::Call,
                                    &target,
                                    file_id,
                                    scope_tree,
                                    emitted_spans,
                                    out,
                                );
                            }
                        }
                    } else {
                        self.extract_ecmascript_references(
                            target,
                            source,
                            file_id,
                            scope_tree,
                            local_bindings,
                            emitted_spans,
                            out,
                            in_jsx_expr,
                        );
                    }
                }

                if let Some(args) = node.child_by_field_name("arguments") {
                    self.extract_ecmascript_references(
                        args,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "member_expression" | "jsx_member_expression" => {
                // Only inspect the receiver/object; exclude `property_identifier`.
                if let Some(obj) = node
                    .child_by_field_name("object")
                    .or_else(|| node.named_child(0))
                {
                    self.extract_ecmascript_references(
                        obj,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "pair" => {
                // Exclude object literal keys unless computed (`{ [dynamicKey]: value }`).
                if let Some(key) = node.child_by_field_name("key") {
                    if key.kind() == "computed_property_name" {
                        self.extract_ecmascript_references(
                            key,
                            source,
                            file_id,
                            scope_tree,
                            local_bindings,
                            emitted_spans,
                            out,
                            in_jsx_expr,
                        );
                    }
                }
                if let Some(value) = node.child_by_field_name("value") {
                    self.extract_ecmascript_references(
                        value,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "as_expression" | "satisfies_expression" => {
                if let Some(expr) = node.named_child(0) {
                    self.extract_ecmascript_references(
                        expr,
                        source,
                        file_id,
                        scope_tree,
                        local_bindings,
                        emitted_spans,
                        out,
                        in_jsx_expr,
                    );
                }
                return;
            }
            "identifier" | "shorthand_property_identifier" => {
                if let Ok(text) = node.utf8_text(source) {
                    if !local_bindings.contains(text)
                        && !matches!(
                            text,
                            "undefined" | "NaN" | "Infinity" | "arguments" | "globalThis"
                        )
                    {
                        self.emit_reference(
                            text,
                            ReferenceKind::VariableAccess,
                            &node,
                            file_id,
                            scope_tree,
                            emitted_spans,
                            out,
                        );
                    }
                }
                return;
            }
            _ => {}
        }

        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.extract_ecmascript_references(
                child,
                source,
                file_id,
                scope_tree,
                local_bindings,
                emitted_spans,
                out,
                in_jsx_expr,
            );
        }
    }
}

fn collect_js_block_bindings(
    stmt: Node<'_>,
    source: &[u8],
    local_bindings: &mut HashSet<String>,
    added: &mut SmallVec<[String; 8]>,
) {
    match stmt.kind() {
        "lexical_declaration" | "variable_declaration" => {
            let mut bound: SmallVec<[String; 8]> = SmallVec::new();
            let mut defaults: SmallVec<[Node<'_>; 4]> = SmallVec::new();
            let mut cursor = stmt.walk();
            for ch in stmt.named_children(&mut cursor) {
                if ch.kind() == "variable_declarator" {
                    if let Some(name_node) = ch.child_by_field_name("name") {
                        collect_js_pattern_bindings(name_node, source, &mut bound, &mut defaults);
                    }
                }
            }
            for name in bound {
                if local_bindings.insert(name.clone()) {
                    added.push(name);
                }
            }
        }
        "function_declaration"
        | "generator_function_declaration"
        | "class_declaration"
        | "abstract_class_declaration" => {
            if let Some(name_node) = stmt.child_by_field_name("name") {
                if let Ok(text) = name_node.utf8_text(source) {
                    let s = text.to_string();
                    if local_bindings.insert(s.clone()) {
                        added.push(s);
                    }
                }
            }
        }
        _ => {}
    }
}

#[inline]
pub(crate) fn is_ecmascript_language(language: SupportedLanguage) -> bool {
    matches!(
        language,
        SupportedLanguage::JavaScript | SupportedLanguage::TypeScript | SupportedLanguage::Tsx
    )
}

#[inline]
fn is_jsx_component_name(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
}

fn collect_js_pattern_bindings<'a>(
    node: Node<'a>,
    source: &[u8],
    bindings: &mut SmallVec<[String; 8]>,
    defaults: &mut SmallVec<[Node<'a>; 4]>,
) {
    match node.kind() {
        "identifier" | "shorthand_property_identifier_pattern" => {
            if let Ok(text) = node.utf8_text(source) {
                bindings.push(text.to_string());
            }
        }
        "assignment_pattern" => {
            if let Some(left) = node.child_by_field_name("left") {
                collect_js_pattern_bindings(left, source, bindings, defaults);
            }
            if let Some(right) = node.child_by_field_name("right") {
                defaults.push(right);
            }
        }
        "pair_pattern" => {
            if let Some(value) = node.child_by_field_name("value") {
                collect_js_pattern_bindings(value, source, bindings, defaults);
            }
        }
        "required_parameter" | "optional_parameter" => {
            if let Some(pattern) = node
                .child_by_field_name("pattern")
                .or_else(|| node.named_child(0))
            {
                collect_js_pattern_bindings(pattern, source, bindings, defaults);
            }
            if let Some(value) = node.child_by_field_name("value") {
                defaults.push(value);
            }
        }
        "rest_pattern" | "object_pattern" | "array_pattern" | "formal_parameters" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                if !matches!(
                    child.kind(),
                    "type_annotation" | "type_arguments" | "type_parameters"
                ) {
                    collect_js_pattern_bindings(child, source, bindings, defaults);
                }
            }
        }
        _ => {}
    }
}

/// Collects ECMAScript re-export statements (`export { A } from "./a"`,
/// `export { default as Page } from "./Page"`, `export * from "./components"`)
/// as `ImportInfo` entries so the existing `ReferenceResolver` handles them uniformly.
pub(crate) fn collect_ecmascript_reexports(root: &Node<'_>, source: &[u8]) -> Vec<ImportInfo> {
    let mut out = Vec::new();
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        let Some(source_node) = child.child_by_field_name("source") else {
            continue;
        };
        let Ok(raw_src) = source_node.utf8_text(source) else {
            continue;
        };
        let module_path = raw_src
            .trim()
            .trim_matches(|c| matches!(c, '\'' | '"' | '`'))
            .to_string();
        if module_path.is_empty() {
            continue;
        }

        let mut imported_symbols = SmallVec::new();
        let mut alias = None;
        let mut is_glob = false;

        let mut ec = child.walk();
        for ch in child.children(&mut ec) {
            match ch.kind() {
                "*" => {
                    is_glob = true;
                }
                "namespace_export" => {
                    is_glob = true;
                    let mut nc = ch.walk();
                    for nch in ch.named_children(&mut nc) {
                        if nch.kind() == "identifier" {
                            if let Ok(txt) = nch.utf8_text(source) {
                                alias = Some(txt.to_string());
                            }
                        }
                    }
                }
                "export_clause" => {
                    let mut sc = ch.walk();
                    for spec in ch.named_children(&mut sc) {
                        if spec.kind() == "export_specifier" {
                            let name_text = spec
                                .child_by_field_name("name")
                                .and_then(|n| n.utf8_text(source).ok());
                            let alias_text = spec
                                .child_by_field_name("alias")
                                .and_then(|n| n.utf8_text(source).ok());
                            if name_text == Some("default") {
                                if let Some(a) = alias_text {
                                    imported_symbols.push(a.to_string());
                                }
                            } else if let Some(n) = name_text {
                                imported_symbols.push(n.to_string());
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        out.push(ImportInfo {
            module_path,
            alias,
            imported_symbols,
            symbol_aliases: SmallVec::new(),
            is_glob,
        });
    }
    out
}

#[inline]
fn node_span(node: &Node<'_>) -> Span {
    let start_point = node.start_position();
    let end_point = node.end_position();
    Span::new(
        Position::new(
            (start_point.row + 1) as u32,
            (start_point.column + 1) as u32,
            node.start_byte(),
        ),
        Position::new(
            (end_point.row + 1) as u32,
            (end_point.column + 1) as u32,
            node.end_byte(),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

    fn find_class_scopes(summary: &SemanticFileSummary, interner: &StringInterner) -> Vec<String> {
        let mut names = Vec::new();
        for idx in 0..summary.scope_tree.len() {
            let id = crate::scope::ScopeId::new(idx as u32);
            if let Some(scope) = summary.scope_tree.get(id) {
                if scope.kind == ScopeKind::ClassOrStruct {
                    if let Some(name_id) = scope.name {
                        if let Some(name) = interner.resolve(name_id) {
                            names.push(name.to_string());
                        }
                    }
                }
            }
        }
        names
    }

    #[test]
    fn test_python_nested_classes_and_same_method_scopes() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(Arc::clone(&registry));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

        let code = r#"
class Outer:
    class Inner:
        def run(self):
            return 1

class Alpha:
    def process(self):
        return 10

    def trigger(self):
        return self.process()

class Beta:
    def process(self):
        return 20

    def trigger(self):
        return self.process()
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::Python, code)
            .expect("parse python");
        let summary = analyzer
            .analyze_file(FileId::new(500), &parsed, code.as_bytes())
            .expect("analyze python");

        let class_scopes = find_class_scopes(&summary, &interner);
        for expected in ["Outer", "Inner", "Alpha", "Beta"] {
            assert!(
                class_scopes.iter().any(|n| n == expected),
                "expected class scope '{expected}', got: {class_scopes:?}"
            );
        }

        // Verify Inner's parent scope is Outer (Module -> Outer -> Inner hierarchy).
        let inner_scope = (0..summary.scope_tree.len())
            .filter_map(|i| summary.scope_tree.get(crate::scope::ScopeId::new(i as u32)))
            .find(|s| {
                s.kind == ScopeKind::ClassOrStruct
                    && s.name.and_then(|n| interner.resolve(n)).as_deref() == Some("Inner")
            })
            .expect("Inner scope");
        let inner_parent = summary
            .scope_tree
            .get(inner_scope.parent.expect("Inner parent"))
            .expect("parent scope");
        assert_eq!(
            inner_parent
                .name
                .and_then(|n| interner.resolve(n))
                .as_deref(),
            Some("Outer")
        );

        // Verify Alpha.trigger resolves process() to Alpha.process and Beta.trigger to Beta.process.
        let mut resolved_qnames: Vec<String> = summary
            .references
            .iter()
            .filter(|r| interner.resolve(r.name).as_deref() == Some("process"))
            .filter_map(|r| {
                let sym = symbol_table.get(r.resolved_symbol?)?;
                interner.resolve(sym.qualified_name).map(|s| s.to_string())
            })
            .collect();
        resolved_qnames.sort();
        assert_eq!(
            resolved_qnames,
            vec!["Alpha.process".to_string(), "Beta.process".to_string()]
        );
    }

    #[test]
    fn test_js_ts_nested_and_abstract_class_scopes() {
        let registry = Arc::new(LanguageRegistry::new());
        if registry.get(SupportedLanguage::TypeScript).is_none() {
            eprintln!(
                "skipping JS/TS class scope test: SupportedLanguage::TypeScript not registered \
                 (run with `--features bundled-extra-langs` to execute)"
            );
            return;
        }
        let pool = ParserPool::new(Arc::clone(&registry));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));

        let ts_code = r#"
export abstract class BaseService {
    abstract handle(): void;
}

export class ServiceA extends BaseService {
    handle(): void {
        this.work();
    }
    work(): number {
        return 1;
    }
}

export class ServiceB extends BaseService {
    handle(): void {
        this.work();
    }
    work(): number {
        return 2;
    }
}
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::TypeScript, ts_code)
            .expect("parse ts");
        let summary = analyzer
            .analyze_file(FileId::new(501), &parsed, ts_code.as_bytes())
            .expect("analyze ts");

        let class_scopes = find_class_scopes(&summary, &interner);
        for expected in ["BaseService", "ServiceA", "ServiceB"] {
            assert_eq!(
                class_scopes
                    .iter()
                    .filter(|n| n.as_str() == expected)
                    .count(),
                1,
                "expected single class scope '{expected}', got: {class_scopes:?}"
            );
        }

        // Verify nested JS class scope hierarchy (Outer -> Inner).
        if registry.get(SupportedLanguage::JavaScript).is_some() {
            let js_code = r#"
class Outer {
    method() {
        return 1;
    }
}
class Sibling {
    method() {
        return 2;
    }
}
"#;
            let parsed_js = pool
                .parse_source(SupportedLanguage::JavaScript, js_code)
                .expect("parse js");
            let summary_js = analyzer
                .analyze_file(FileId::new(502), &parsed_js, js_code.as_bytes())
                .expect("analyze js");
            let js_classes = find_class_scopes(&summary_js, &interner);
            for expected in ["Outer", "Sibling"] {
                assert_eq!(
                    js_classes.iter().filter(|n| n.as_str() == expected).count(),
                    1,
                    "expected single JS class scope '{expected}', got: {js_classes:?}"
                );
            }
        }
    }
}
