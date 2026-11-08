//! Scope-aware identifier reference resolver.
//!
//! Complies with Phase 3 architectural requirements and Principle 5:
//! Resolves identifier references by walking lexical scope hierarchies and import tables.
//! Explicitly assigns confidence tiers:
//! - `Confirmed` for unambiguous lexical scope and imported symbol matches.
//! - `Inferred` for single unambiguous repository-wide symbol candidates.
//! - `Unresolved` for missing or ambiguous targets (Principle 5: unknown stays unknown).

use codegraph_core::Confidence;
use codegraph_language::ImportInfo;

use crate::reference::Reference;
use crate::scope::ScopeTree;
use crate::symbol_table::SymbolTable;

/// Scope-aware reference resolution engine.
pub struct ReferenceResolver<'a> {
    symbol_table: &'a SymbolTable,
}

impl<'a> ReferenceResolver<'a> {
    /// Creates a new `ReferenceResolver` backed by the repository `SymbolTable`.
    pub const fn new(symbol_table: &'a SymbolTable) -> Self {
        Self { symbol_table }
    }

    /// Resolves an unresolved reference within its enclosing file's scope tree and imports.
    pub fn resolve_reference(
        &self,
        reference: &mut Reference,
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &codegraph_core::StringInterner,
    ) {
        // Step 1: Lexical Scope Ancestor Walk (Innermost to Global)
        let ancestors = scope_tree.ancestor_chain(reference.scope_id);
        for &ancestor_scope_id in &ancestors {
            let declared_in_scope = self
                .symbol_table
                .find_in_scope(reference.file_id, ancestor_scope_id);
            for sym_id in declared_in_scope {
                if let Some(record) = self.symbol_table.get(sym_id) {
                    if record.name == reference.name {
                        reference.resolve(sym_id, Confidence::Confirmed);
                        return;
                    }
                }
            }
        }

        // Step 2: Explicit File Imports Check
        if let Some(name_str) = interner.resolve(reference.name) {
            for import in imports {
                // Check if symbol was explicitly imported (e.g. `from foo import bar`)
                let matches_direct = import
                    .imported_symbols
                    .iter()
                    .any(|sym| sym.as_str() == name_str.as_ref())
                    || import.alias.as_deref() == Some(name_str.as_ref());

                if matches_direct {
                    let candidates = self.symbol_table.find_by_name(reference.name);
                    for cand_id in candidates {
                        if let Some(cand) = self.symbol_table.get(cand_id) {
                            if cand.file_id != reference.file_id {
                                reference.resolve(cand_id, Confidence::Confirmed);
                                return;
                            }
                        }
                    }
                }

                // Check if symbol belongs to an imported module or class (e.g. PaymentService::process_transaction)
                let imported_module = import
                    .module_path
                    .split("::")
                    .last()
                    .unwrap_or(&import.module_path);

                let candidates = self.symbol_table.find_by_name(reference.name);
                for cand_id in candidates {
                    if let Some(cand) = self.symbol_table.get(cand_id) {
                        if cand.file_id != reference.file_id {
                            if let Some(qname) = interner.resolve(cand.qualified_name) {
                                if qname.starts_with(imported_module)
                                    || import
                                        .imported_symbols
                                        .iter()
                                        .any(|s| qname.starts_with(s.as_str()))
                                {
                                    reference.resolve(cand_id, Confidence::Confirmed);
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }

        // Step 3: Same-File Global Declaration Lookup
        let same_file_symbols = self.symbol_table.find_in_file(reference.file_id);
        for sym_id in same_file_symbols {
            if let Some(record) = self.symbol_table.get(sym_id) {
                if record.name == reference.name {
                    reference.resolve(sym_id, Confidence::Confirmed);
                    return;
                }
            }
        }

        // Step 4: Repository-Wide Lookup (Unambiguous Single Candidate)
        let global_candidates = self.symbol_table.find_by_name(reference.name);
        if global_candidates.len() == 1 {
            // Exactly one candidate exists across the whole project -> Inferred confidence
            reference.resolve(global_candidates[0], Confidence::Inferred);
        } else {
            // Ambiguous (multiple candidates) or undefined -> Principle 5: Unknown stays unknown
            reference.confidence = Confidence::Unresolved;
        }
    }

    /// Resolves a slice of references in-place.
    pub fn resolve_all(
        &self,
        references: &mut [Reference],
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &codegraph_core::StringInterner,
    ) {
        for reference in references.iter_mut() {
            if !reference.is_resolved() {
                self.resolve_reference(reference, scope_tree, imports, interner);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codegraph_core::{FileId, Position, Span, StringInterner, SymbolKind, Visibility};
    use crate::reference::ReferenceKind;
    use crate::scope::ScopeKind;
    use crate::symbol_table::SymbolRecord;

    #[test]
    fn test_lexical_scope_resolution() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let resolver = ReferenceResolver::new(&table);

        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let mut scope_tree = ScopeTree::new(root_span);

        let class_span = Span::new(Position::new(5, 1, 50), Position::new(30, 1, 600));
        let _class_id = scope_tree.enter_scope(ScopeKind::ClassOrStruct, None, class_span);

        let method_span = Span::new(Position::new(10, 1, 100), Position::new(20, 1, 300));
        let method_id = scope_tree.enter_scope(ScopeKind::FunctionOrMethod, None, method_span);

        // Register a local variable in method
        let local_name = interner.intern("count");
        let local_sym = table.next_symbol_id();
        let local_rec = SymbolRecord {
            id: local_sym,
            name: local_name,
            qualified_name: local_name,
            kind: SymbolKind::Variable,
            visibility: Visibility::Private,
            file_id: FileId::new(1),
            scope_id: method_id,
            span: Span::new(Position::new(11, 5, 110), Position::new(11, 15, 120)),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        };
        table.insert(local_rec);
        scope_tree.register_symbol(method_id, local_sym).unwrap();

        // Create reference inside method
        let mut reference = Reference::unresolved(
            1,
            local_name,
            ReferenceKind::VariableAccess,
            FileId::new(1),
            method_id,
            Span::new(Position::new(15, 5, 200), Position::new(15, 10, 205)),
        );

        resolver.resolve_reference(&mut reference, &scope_tree, &[], &interner);

        assert!(reference.is_resolved());
        assert_eq!(reference.resolved_symbol, Some(local_sym));
        assert_eq!(reference.confidence, Confidence::Confirmed);
    }

    #[test]
    fn test_unresolved_external_reference() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let resolver = ReferenceResolver::new(&table);

        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let unknown_name = interner.intern("non_existent_symbol");
        let mut reference = Reference::unresolved(
            2,
            unknown_name,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            Span::new(Position::new(10, 1, 100), Position::new(10, 20, 120)),
        );

        resolver.resolve_reference(&mut reference, &scope_tree, &[], &interner);

        assert!(!reference.is_resolved());
        assert_eq!(reference.confidence, Confidence::Unresolved);
    }
}
