//! Semantic analyzer coordinating scope tree construction, symbol registration, and reference resolution.
//!
//! Transforms Phase 2 syntax artifacts (`ParsedFile`) into rich Phase 3 semantic models
//! with hierarchical scopes, indexed symbol records, and resolved references.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tarkik_core::{Confidence, FileId, Position, Span, StringInterner, SymbolId};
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
            let enclosing_scope = scope_tree
                .find_innermost_scope(decl.span.start)
                .unwrap_or_else(|| scope_tree.root());

            // If this declaration defines an enclosing container, create its child scope
            if matches!(
                scope_kind,
                ScopeKind::ClassOrStruct | ScopeKind::FunctionOrMethod
            ) {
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
        self.extract_ast_references(&root_node, source, file_id, &scope_tree, &mut references);

        // Phase 3.3: Scope-Aware Reference Resolution (deferred in batch repository pipelines)
        let mut confirmed = 0;
        let mut inferred = 0;
        let mut unresolved = references.len();

        if resolve_references {
            let resolver = ReferenceResolver::new(&self.symbol_table);
            resolver.resolve_all(
                &mut references,
                &scope_tree,
                &parsed.imports,
                &self.interner,
            );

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

    /// Discovers container scopes defined directly in the AST that are not discrete declarations
    /// (e.g. Rust `impl_item` blocks) to ensure correct lexical scoping and method resolution.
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
            if kind == "impl_item" {
                let span = node_span(&node);
                let parent_scope = scope_tree
                    .find_innermost_scope(span.start)
                    .unwrap_or_else(|| scope_tree.root());

                let target_name = node
                    .child_by_field_name("type")
                    .and_then(|n| n.utf8_text(source).ok())
                    .map(|text| self.interner.intern(text.trim()));

                scope_tree.add_child_scope(
                    parent_scope,
                    ScopeKind::ClassOrStruct,
                    target_name,
                    span,
                );
            }

            // High-speed optimization: container scopes are item-level declarations.
            // Function bodies, statements, and expressions cannot declare container scopes.
            // Skipping function bodies avoids visiting 95%+ of AST nodes on large files.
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
