//! Semantic analyzer coordinating scope tree construction, symbol registration, and reference resolution.
//!
//! Transforms Phase 2 syntax artifacts (`ParsedFile`) into rich Phase 3 semantic models
//! with hierarchical scopes, indexed symbol records, and resolved references.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use codegraph_core::{Confidence, FileId, Position, Span, StringInterner};
use codegraph_parser::ParsedFile;
use tree_sitter::Node;

use crate::error::SemanticResult;
use crate::reference::{Reference, ReferenceKind};
use crate::resolution::ReferenceResolver;
use crate::scope::{ScopeKind, ScopeTree};
use crate::symbol_table::{SymbolRecord, SymbolTable};

/// Aggregated semantic analysis results for a single source file.
#[derive(Debug, Clone)]
pub struct SemanticFileSummary {
    /// File identifier.
    pub file_id: FileId,
    /// Lexical scope tree constructed for this file.
    pub scope_tree: ScopeTree,
    /// Authoritative symbols declared in this file.
    pub symbols: Vec<SymbolRecord>,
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
        let root_node = parsed.tree.root_node();
        let file_span = node_span(&root_node);
        let mut scope_tree = ScopeTree::new(file_span);

        // Phase 3.1: Build Scope Tree from Declarations
        let mut symbols = Vec::with_capacity(parsed.declarations.len());

        for decl in &parsed.declarations {
            let name_id = self.interner.intern(&decl.name);
            let qname_id = self.interner.intern(&decl.qualified_name);
            let sym_id = self.symbol_table.next_symbol_id();

            // Determine scope kind and register in scope tree
            let scope_kind = match decl.kind {
                codegraph_core::SymbolKind::Class
                | codegraph_core::SymbolKind::Struct
                | codegraph_core::SymbolKind::Trait
                | codegraph_core::SymbolKind::Interface
                | codegraph_core::SymbolKind::Enum => ScopeKind::ClassOrStruct,
                codegraph_core::SymbolKind::Function
                | codegraph_core::SymbolKind::Method => ScopeKind::FunctionOrMethod,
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
            self.symbol_table.insert(record.clone());
            symbols.push(record);
        }

        // Phase 3.2: Extract Syntactic Identifier References from AST
        let mut references = Vec::new();
        self.extract_ast_references(
            &root_node,
            source,
            file_id,
            &scope_tree,
            &mut references,
        );

        // Phase 3.3: Scope-Aware Reference Resolution
        let resolver = ReferenceResolver::new(&self.symbol_table);
        resolver.resolve_all(
            &mut references,
            &scope_tree,
            &parsed.imports,
            &self.interner,
        );

        // Tabulate confidence metrics
        let mut confirmed = 0;
        let mut inferred = 0;
        let mut unresolved = 0;

        for r in &references {
            match r.confidence {
                Confidence::Confirmed => confirmed += 1,
                Confidence::Inferred => inferred += 1,
                Confidence::Unresolved => unresolved += 1,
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
        node: &Node<'_>,
        source: &[u8],
        file_id: FileId,
        scope_tree: &ScopeTree,
        out: &mut Vec<Reference>,
    ) {
        let kind = node.kind();

        // Recognize call expressions across Rust and Python
        if kind == "call_expression" || kind == "call" {
            // Function or method name node
            let target_node = node
                .child_by_field_name("function")
                .or_else(|| node.child(0));

            if let Some(target) = target_node {
                if let Ok(text) = target.utf8_text(source) {
                    // Extract function name, stripping leading receiver for methods
                    let ident = text.split('.').last().unwrap_or(text).trim();
                    if !ident.is_empty() && ident.chars().next().map_or(false, |c| c.is_alphabetic() || c == '_') {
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

        // Traverse children
        let count = node.child_count();
        for i in 0..count {
            if let Some(child) = node.child(i) {
                self.extract_ast_references(&child, source, file_id, scope_tree, out);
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
