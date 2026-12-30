//! Scope-aware identifier reference resolver.
//!
//! Complies with Phase 3 architectural requirements and Principle 5:
//! Resolves identifier references by walking lexical scope hierarchies and import tables.
//! Explicitly assigns confidence tiers:
//! - `Confirmed` for unambiguous lexical scope and imported symbol matches.
//! - `Inferred` for single unambiguous repository-wide symbol candidates.
//! - `Unresolved` for missing or ambiguous targets (Principle 5: unknown stays unknown).

use smallvec::SmallVec;
use std::borrow::Cow;
use tarkik_core::{Confidence, FileId, StringId, SymbolId};
use tarkik_language::ImportInfo;

use crate::reference::Reference;
use crate::scope::ScopeTree;
use crate::symbol_table::{SymbolNameEntry, SymbolNameIndex, SymbolTable};

/// Scope-aware reference resolution engine.
pub struct ReferenceResolver<'a> {
    symbol_table: &'a SymbolTable,
    name_index: Option<&'a SymbolNameIndex>,
}

impl<'a> ReferenceResolver<'a> {
    /// Creates a new `ReferenceResolver` backed by the live repository `SymbolTable`.
    pub const fn new(symbol_table: &'a SymbolTable) -> Self {
        Self {
            symbol_table,
            name_index: None,
        }
    }

    /// Creates a lock-free, $O(\log S)$-indexed `ReferenceResolver` backed by an ephemeral
    /// [`SymbolNameIndex`] built after all declarations have been registered.
    pub const fn with_index(
        symbol_table: &'a SymbolTable,
        name_index: &'a SymbolNameIndex,
    ) -> Self {
        Self {
            symbol_table,
            name_index: Some(name_index),
        }
    }

    /// Resolves an unresolved reference within its enclosing file's scope tree and imports.
    pub fn resolve_reference(
        &self,
        reference: &mut Reference,
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &tarkik_core::StringInterner,
    ) {
        let mut qname_scratch: Vec<Option<String>> = Vec::new();
        self.resolve_reference_with_scratch(
            reference,
            scope_tree,
            imports,
            interner,
            &mut qname_scratch,
        );
    }

    fn resolve_reference_with_scratch(
        &self,
        reference: &mut Reference,
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &tarkik_core::StringInterner,
        qname_scratch: &mut Vec<Option<String>>,
    ) {
        if let Some(index) = self.name_index {
            self.resolve_indexed(
                index,
                reference,
                scope_tree,
                imports,
                interner,
                qname_scratch,
            );
            return;
        }

        // Fallback path for callers using live `SymbolTable` without a prebuilt `SymbolNameIndex`.
        // Step 1: Lexical Scope Ancestor Walk (Innermost to Global, O(1) indexed)
        let ancestors = scope_tree.ancestor_chain(reference.scope_id);
        for &ancestor_scope_id in &ancestors {
            let in_scope = self.symbol_table.find_in_scope_by_name(
                reference.file_id,
                ancestor_scope_id,
                reference.name,
            );
            if in_scope.len() == 1 {
                reference.resolve(in_scope[0], Confidence::Confirmed);
                return;
            } else if in_scope.len() > 1 {
                // Principle 5: Ambiguity within this scope: do not guess an arbitrary candidate
                break;
            }
        }

        // Step 2: Explicit File Imports Check
        if !imports.is_empty() {
            if let Some(name_str) = interner.resolve_cow(reference.name) {
                if let Some((sym_id, conf)) = resolve_aliased_import_live(
                    self.symbol_table,
                    reference.file_id,
                    name_str.as_ref(),
                    imports,
                    interner,
                ) {
                    if conf == Confidence::Confirmed {
                        reference.resolve(sym_id, conf);
                        return;
                    }
                } else {
                    let candidates = self.symbol_table.find_candidates_with_meta(reference.name);
                    if let Some(first_cross) = candidates
                        .iter()
                        .find(|(_, cand_file_id, _)| *cand_file_id != reference.file_id)
                    {
                        if let Some(sym_id) = resolve_via_imports(
                            candidates.iter().map(|&(id, fid, qid)| (id, fid, qid)),
                            first_cross.0,
                            reference.file_id,
                            name_str.as_ref(),
                            imports,
                            interner,
                            qname_scratch,
                        ) {
                            reference.resolve(sym_id, Confidence::Confirmed);
                            return;
                        }
                    }
                }
            }
        }

        // Step 3: Same-File Global Declaration Lookup (O(1) direct index lookup)
        let same_file_symbols = self
            .symbol_table
            .find_in_file_by_name(reference.file_id, reference.name);
        if same_file_symbols.len() == 1 {
            reference.resolve(same_file_symbols[0], Confidence::Confirmed);
            return;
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

    fn resolve_indexed(
        &self,
        index: &SymbolNameIndex,
        reference: &mut Reference,
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &tarkik_core::StringInterner,
        qname_scratch: &mut Vec<Option<String>>,
    ) {
        let candidates = index.candidates_for_name(reference.name);
        if candidates.is_empty() {
            if !imports.is_empty() {
                if let Some(name_str) = interner.resolve_cow(reference.name) {
                    if let Some((sym_id, conf)) = resolve_aliased_import_indexed(
                        index,
                        reference.file_id,
                        name_str.as_ref(),
                        imports,
                        interner,
                    ) {
                        reference.resolve(sym_id, conf);
                        return;
                    }
                }
            }
            if let Some((sym_id, conf)) =
                resolve_qualified_name(reference.name, index, imports, interner)
            {
                reference.resolve(sym_id, conf);
            } else {
                reference.confidence = Confidence::Unresolved;
            }
            return;
        }

        // Partition same-file candidates once (typically 0..3 entries) to avoid repeated scans.
        let mut same_file: SmallVec<[SymbolNameEntry; 4]> = SmallVec::new();
        let mut first_cross_file: Option<SymbolId> = None;
        for &c in candidates {
            if c.file_id == reference.file_id {
                same_file.push(c);
            } else if first_cross_file.is_none() {
                first_cross_file = Some(c.symbol_id);
            }
        }

        // Step 1: Lexical Scope Ancestor Walk (Innermost to Global)
        if !same_file.is_empty() {
            let ancestors = scope_tree.ancestor_chain(reference.scope_id);
            for &ancestor_scope_id in &ancestors {
                let mut matched_id: Option<SymbolId> = None;
                let mut count = 0usize;
                for c in &same_file {
                    if c.scope_id == ancestor_scope_id {
                        matched_id = Some(c.symbol_id);
                        count += 1;
                        if count > 1 {
                            break;
                        }
                    }
                }
                if count == 1 {
                    if let Some(id) = matched_id {
                        reference.resolve(id, Confidence::Confirmed);
                        return;
                    }
                } else if count > 1 {
                    break;
                }
            }
        }

        // Step 2: Explicit File Imports Check
        if !imports.is_empty() {
            if let Some(name_str) = interner.resolve_cow(reference.name) {
                if let Some((sym_id, conf)) = resolve_aliased_import_indexed(
                    index,
                    reference.file_id,
                    name_str.as_ref(),
                    imports,
                    interner,
                ) {
                    if conf == Confidence::Confirmed {
                        reference.resolve(sym_id, conf);
                        return;
                    }
                } else if let Some(first_cross_id) = first_cross_file {
                    if let Some(sym_id) = resolve_via_imports(
                        candidates
                            .iter()
                            .map(|c| (c.symbol_id, c.file_id, c.qualified_name)),
                        first_cross_id,
                        reference.file_id,
                        name_str.as_ref(),
                        imports,
                        interner,
                        qname_scratch,
                    ) {
                        reference.resolve(sym_id, Confidence::Confirmed);
                        return;
                    }
                }
            }
        }

        // Step 3: Same-File Global Declaration Lookup
        if same_file.len() == 1 {
            reference.resolve(same_file[0].symbol_id, Confidence::Confirmed);
            return;
        }

        // Step 4: Repository-Wide Lookup (Unambiguous Single Candidate)
        if candidates.len() == 1 {
            reference.resolve(candidates[0].symbol_id, Confidence::Inferred);
        } else {
            reference.confidence = Confidence::Unresolved;
        }
    }

    /// Resolves a slice of references in-place.
    pub fn resolve_all(
        &self,
        references: &mut [Reference],
        scope_tree: &ScopeTree,
        imports: &[ImportInfo],
        interner: &tarkik_core::StringInterner,
    ) {
        let mut qname_scratch: Vec<Option<String>> = Vec::new();
        for reference in references.iter_mut() {
            if !reference.is_resolved() {
                self.resolve_reference_with_scratch(
                    reference,
                    scope_tree,
                    imports,
                    interner,
                    &mut qname_scratch,
                );
            }
        }
    }
}

fn import_symbol_tail(sym: &str) -> &str {
    sym.rsplit("::")
        .next()
        .and_then(|s| s.rsplit('.').next())
        .unwrap_or(sym)
}

fn import_matches_direct(import: &ImportInfo, name_str: &str) -> bool {
    if import.original_for_local(name_str).is_some() {
        return true;
    }
    if import.alias.as_deref() == Some(name_str) {
        return true;
    }
    import.imported_symbols.iter().any(|sym| {
        let matches = sym.as_str() == name_str || import_symbol_tail(sym.as_str()) == name_str;
        if !matches {
            return false;
        }
        // Do not conflate an original symbol name with its local alias as an independent import.
        !import
            .symbol_aliases
            .iter()
            .any(|(local, orig)| orig == sym && local != name_str)
    })
}

fn match_aliased_candidates(
    candidates: &[(SymbolId, FileId, StringId)],
    ref_file_id: FileId,
    import: &ImportInfo,
    orig: &str,
    interner: &tarkik_core::StringInterner,
) -> Option<(SymbolId, Confidence)> {
    let orig_is_qualified = orig.contains("::") || orig.contains('.');
    let orig_norm = orig.replace('.', "::");
    let orig_suffix = format!("::{orig_norm}");
    let imported_module = import_module_segment(import);
    let mod_norm = import.module_path.replace('.', "::");

    let mut exact_matches: SmallVec<[SymbolId; 2]> = SmallVec::new();
    let mut mod_matches: SmallVec<[SymbolId; 2]> = SmallVec::new();
    let mut cross_file_ids: SmallVec<[SymbolId; 4]> = SmallVec::new();

    for &(cand_id, cand_file_id, qname_id) in candidates {
        if cand_file_id == ref_file_id {
            continue;
        }
        cross_file_ids.push(cand_id);
        let Some(qname) = interner.resolve_cow(qname_id) else {
            continue;
        };
        let qnorm = qname.replace('.', "::");
        if orig_is_qualified {
            if qnorm == orig_norm || qnorm.ends_with(&orig_suffix) {
                exact_matches.push(cand_id);
            }
        } else if qnorm.starts_with(&mod_norm)
            || qnorm.starts_with(imported_module)
            || qnorm.contains(&format!("::{imported_module}::"))
        {
            mod_matches.push(cand_id);
        }
    }

    if orig_is_qualified {
        if exact_matches.len() == 1 {
            return Some((exact_matches[0], Confidence::Confirmed));
        }
        if exact_matches.len() > 1 {
            return None;
        }
        return None;
    }

    if mod_matches.len() == 1 {
        return Some((mod_matches[0], Confidence::Confirmed));
    }
    if mod_matches.len() > 1 {
        return None;
    }
    if cross_file_ids.len() == 1 {
        return Some((cross_file_ids[0], Confidence::Confirmed));
    }
    None
}

fn resolve_aliased_import_live(
    symbol_table: &SymbolTable,
    ref_file_id: FileId,
    name_str: &str,
    imports: &[ImportInfo],
    interner: &tarkik_core::StringInterner,
) -> Option<(SymbolId, Confidence)> {
    for import in imports {
        let Some(orig) = import.original_for_local(name_str) else {
            continue;
        };
        let tail = import_symbol_tail(orig);
        let Some(tail_id) = interner.lookup(tail) else {
            continue;
        };
        let candidates = symbol_table.find_candidates_with_meta(tail_id);
        if let Some(res) =
            match_aliased_candidates(&candidates, ref_file_id, import, orig, interner)
        {
            return Some(res);
        }
    }
    None
}

fn resolve_aliased_import_indexed(
    index: &SymbolNameIndex,
    ref_file_id: FileId,
    name_str: &str,
    imports: &[ImportInfo],
    interner: &tarkik_core::StringInterner,
) -> Option<(SymbolId, Confidence)> {
    for import in imports {
        let Some(orig) = import.original_for_local(name_str) else {
            continue;
        };
        let tail = import_symbol_tail(orig);
        let Some(tail_id) = interner.lookup(tail) else {
            continue;
        };
        let entries = index.candidates_for_name(tail_id);
        if entries.is_empty() {
            continue;
        }
        let candidates: SmallVec<[(SymbolId, FileId, StringId); 8]> = entries
            .iter()
            .map(|c| (c.symbol_id, c.file_id, c.qualified_name))
            .collect();
        if let Some(res) =
            match_aliased_candidates(&candidates, ref_file_id, import, orig, interner)
        {
            return Some(res);
        }
    }
    None
}

fn import_module_segment(import: &ImportInfo) -> &str {
    let base = import
        .module_path
        .split("::")
        .last()
        .and_then(|segment| segment.rsplit('/').next())
        .unwrap_or(&import.module_path);
    if import.module_path.contains('/') {
        for ext in [".tsx", ".ts", ".jsx", ".js", ".mts", ".cts", ".mjs", ".cjs"] {
            if let Some(stripped) = base.strip_suffix(ext) {
                return stripped;
            }
        }
        return base;
    }
    base.rsplit('.').next().unwrap_or(base)
}

fn qname_matches_import(qname: &str, imported_module: &str, import: &ImportInfo) -> bool {
    qname.starts_with(imported_module)
        || import
            .imported_symbols
            .iter()
            .any(|s| qname.starts_with(s.as_str()))
}

fn resolve_via_imports<I>(
    candidates: I,
    first_cross_id: SymbolId,
    ref_file_id: FileId,
    name_str: &str,
    imports: &[ImportInfo],
    interner: &tarkik_core::StringInterner,
    qname_scratch: &mut Vec<Option<String>>,
) -> Option<SymbolId>
where
    I: IntoIterator<Item = (SymbolId, FileId, StringId)> + Clone,
{
    let mut resolved_cands: SmallVec<[(SymbolId, FileId, StringId); 8]> = SmallVec::new();
    let mut populated = false;
    qname_scratch.clear();

    for import in imports {
        if import_matches_direct(import, name_str) {
            return Some(first_cross_id);
        }

        let imported_module = import_module_segment(import);
        if !populated {
            resolved_cands.extend(candidates.clone());
            qname_scratch.reserve(resolved_cands.len());
            for &(_, cand_file_id, qname_id) in &resolved_cands {
                if cand_file_id != ref_file_id {
                    let s = interner.resolve_cow(qname_id).map(Cow::into_owned);
                    qname_scratch.push(s);
                } else {
                    qname_scratch.push(None);
                }
            }
            populated = true;
        }

        for ((cand_id, _, _), qname_opt) in resolved_cands.iter().zip(qname_scratch.iter()) {
            if let Some(qname) = qname_opt {
                if qname_matches_import(qname, imported_module, import) {
                    return Some(*cand_id);
                }
            }
        }
    }
    None
}

/// Checks whether a candidate's qualified name matches a Go slash-delimited import path
/// using full path match, declared package identity (via `symbol_aliases`), or path basename
/// fallback — without blindly replacing `/` or `.` with `::`.
fn go_qname_matches_import(
    qname: &str,
    import: &ImportInfo,
    local_alias: &str,
    rest_sym: &str,
) -> bool {
    let dot_suffix = format!(".{rest_sym}");
    let colon_suffix = format!("::{rest_sym}");
    let pkg_prefix = qname
        .strip_suffix(&dot_suffix)
        .or_else(|| qname.strip_suffix(&colon_suffix))
        .unwrap_or("");
    if pkg_prefix.is_empty() {
        return false;
    }

    // 1. Exact import path match (e.g. `net/http.ListenAndServe`).
    if pkg_prefix == import.module_path {
        return true;
    }

    // 2. Declared package identity when provided via `original_for_local(local_alias)`.
    if let Some(declared_pkg) = import.original_for_local(local_alias) {
        if pkg_prefix == declared_pkg || pkg_prefix.ends_with(&format!("/{declared_pkg}")) {
            return true;
        }
    }

    // 3. Path basename fallback (e.g. `http.ListenAndServe` for `import h "net/http"`).
    let basename = import
        .module_path
        .rsplit('/')
        .next()
        .unwrap_or(&import.module_path);
    pkg_prefix == basename || pkg_prefix.ends_with(&format!("/{basename}"))
}

/// Precision-first qualified-name resolution (`Type::method`, `mod.fn`, `alias.fn`).
///
/// Follows Principle 5 strictly: promotes ONLY when a single unambiguous in-repo
/// target matches; ambiguous or external targets stay `Unresolved`.
fn resolve_qualified_name(
    ref_name_id: StringId,
    index: &SymbolNameIndex,
    imports: &[ImportInfo],
    interner: &tarkik_core::StringInterner,
) -> Option<(SymbolId, Confidence)> {
    let raw = interner.resolve_cow(ref_name_id)?;
    if !raw.contains("::") && !raw.contains('.') {
        return None;
    }
    let normalized = raw.replace('.', "::");
    let segments: Vec<&str> = normalized.split("::").filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    let tail = *segments.last()?;
    let tail_id = interner.lookup(tail)?;
    let candidates = index.candidates_for_name(tail_id);
    if candidates.is_empty() {
        return None;
    }

    // Build alias-expanded candidate suffix if the leading segment matches an explicit import alias.
    let head = segments[0];
    let rest = segments[1..].join("::");
    let mut alias_normalized: Option<String> = None;
    let mut go_alias_import: Option<&ImportInfo> = None;
    for imp in imports {
        if imp.alias.as_deref() == Some(head) {
            if imp.module_path.contains('/') {
                go_alias_import = Some(imp);
            } else {
                let expanded_mod = imp.module_path.replace('.', "::");
                alias_normalized = Some(format!("{expanded_mod}::{rest}"));
            }
            break;
        }
    }

    let suffix_with_sep = format!("::{normalized}");
    let mut alias_matches: SmallVec<[SymbolId; 2]> = SmallVec::new();
    let mut exact_matches: SmallVec<[SymbolId; 2]> = SmallVec::new();

    for c in candidates {
        let Some(qname) = interner.resolve_cow(c.qualified_name) else {
            continue;
        };
        if let Some(go_imp) = go_alias_import {
            if go_qname_matches_import(qname.as_ref(), go_imp, head, &rest) {
                alias_matches.push(c.symbol_id);
            }
        }
        let qnorm = qname.replace('.', "::");
        if let Some(ref aliased) = alias_normalized {
            let alias_suffix = format!("::{aliased}");
            if qnorm == *aliased || qnorm.ends_with(&alias_suffix) {
                alias_matches.push(c.symbol_id);
            }
        }
        if qnorm == normalized || qnorm.ends_with(&suffix_with_sep) {
            exact_matches.push(c.symbol_id);
        }
    }

    if alias_matches.len() == 1 {
        return Some((alias_matches[0], Confidence::Confirmed));
    }
    if alias_matches.len() > 1 {
        return None;
    }
    if exact_matches.len() == 1 {
        return Some((exact_matches[0], Confidence::Confirmed));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reference::ReferenceKind;
    use crate::scope::ScopeKind;
    use crate::symbol_table::SymbolRecord;
    use tarkik_core::{FileId, Position, Span, StringInterner, SymbolKind, Visibility};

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

    #[test]
    fn test_qualified_name_alias_and_ambiguity_safeguards() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let fn_name = interner.intern("save_snapshot");
        let q_storage = interner.intern("StorageEngine::save_snapshot");
        let q_mod_a = interner.intern("pkg::mod_a::save_snapshot");
        let q_dup_1 = interner.intern("dup::run");
        let q_dup_2 = interner.intern("dup::run");
        let run_name = interner.intern("run");

        let s_storage = table.next_symbol_id();
        table.insert(SymbolRecord {
            id: s_storage,
            name: fn_name,
            qualified_name: q_storage,
            kind: SymbolKind::Method,
            visibility: Visibility::Public,
            file_id: FileId::new(2),
            scope_id: scope_tree.root(),
            span: root_span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        let s_mod_a = table.next_symbol_id();
        table.insert(SymbolRecord {
            id: s_mod_a,
            name: fn_name,
            qualified_name: q_mod_a,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(3),
            scope_id: scope_tree.root(),
            span: root_span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        for (fid, qid) in [(4u32, q_dup_1), (5u32, q_dup_2)] {
            let sid = table.next_symbol_id();
            table.insert(SymbolRecord {
                id: sid,
                name: run_name,
                qualified_name: qid,
                kind: SymbolKind::Function,
                visibility: Visibility::Public,
                file_id: FileId::new(fid),
                scope_id: scope_tree.root(),
                span: root_span,
                confidence: Confidence::Confirmed,
                is_async: false,
                signature: None,
                docstring: None,
            });
        }

        let name_index = table.build_name_index();
        let resolver = ReferenceResolver::with_index(&table, &name_index);

        // 1. Rust qualified path resolves unambiguously -> Confirmed
        let ref_qname = interner.intern("StorageEngine::save_snapshot");
        let mut r1 = Reference::unresolved(
            1,
            ref_qname,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        resolver.resolve_reference(&mut r1, &scope_tree, &[], &interner);
        assert_eq!(r1.resolved_symbol, Some(s_storage));
        assert_eq!(r1.confidence, Confidence::Confirmed);

        // 2. Python import alias resolves unambiguously -> Confirmed
        let alias_ref = interner.intern("ma.save_snapshot");
        let imports = vec![ImportInfo {
            module_path: "pkg.mod_a".to_string(),
            alias: Some("ma".to_string()),
            imported_symbols: SmallVec::new(),
            symbol_aliases: SmallVec::new(),
            is_glob: false,
        }];
        let mut r2 = Reference::unresolved(
            2,
            alias_ref,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        resolver.resolve_reference(&mut r2, &scope_tree, &imports, &interner);
        assert_eq!(r2.resolved_symbol, Some(s_mod_a));
        assert_eq!(r2.confidence, Confidence::Confirmed);

        // 3. Ambiguous qualified name stays Unresolved (Principle 5)
        let dup_ref = interner.intern("dup::run");
        let mut r3 = Reference::unresolved(
            3,
            dup_ref,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        resolver.resolve_reference(&mut r3, &scope_tree, &[], &interner);
        assert!(!r3.is_resolved());
        assert_eq!(r3.confidence, Confidence::Unresolved);

        // 4. External stdlib qualified path stays Unresolved
        let ext_ref = interner.intern("std::fs::read");
        let mut r4 = Reference::unresolved(
            4,
            ext_ref,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        resolver.resolve_reference(&mut r4, &scope_tree, &[], &interner);
        assert!(!r4.is_resolved());
        assert_eq!(r4.confidence, Confidence::Unresolved);
    }

    #[test]
    fn test_indexed_and_live_resolver_parity() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let helper_name = interner.intern("helper");
        let helper_qname = interner.intern("mod_b::helper");
        let unique_name = interner.intern("unique_global");
        let local_name = interner.intern("same_file_fn");
        let builtin_name = interner.intern("len");

        let s_helper = table.next_symbol_id();
        table.insert(SymbolRecord {
            id: s_helper,
            name: helper_name,
            qualified_name: helper_qname,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(2),
            scope_id: scope_tree.root(),
            span: Span::new(Position::new(1, 1, 0), Position::new(2, 1, 20)),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });

        let s_unique = table.next_symbol_id();
        table.insert(SymbolRecord {
            id: s_unique,
            name: unique_name,
            qualified_name: unique_name,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(3),
            scope_id: scope_tree.root(),
            span: Span::new(Position::new(1, 1, 0), Position::new(2, 1, 20)),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });

        let s_local = table.next_symbol_id();
        table.insert(SymbolRecord {
            id: s_local,
            name: local_name,
            qualified_name: local_name,
            kind: SymbolKind::Function,
            visibility: Visibility::Private,
            file_id: FileId::new(1),
            scope_id: scope_tree.root(),
            span: Span::new(Position::new(1, 1, 0), Position::new(2, 1, 20)),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });

        let imports = vec![ImportInfo {
            module_path: "pkg.mod_b".to_string(),
            imported_symbols: smallvec::smallvec!["helper".to_string()],
            alias: None,
            symbol_aliases: SmallVec::new(),
            is_glob: false,
        }];

        let base_refs = vec![
            Reference::unresolved(
                1,
                helper_name,
                ReferenceKind::Call,
                FileId::new(1),
                scope_tree.root(),
                root_span,
            ),
            Reference::unresolved(
                2,
                local_name,
                ReferenceKind::Call,
                FileId::new(1),
                scope_tree.root(),
                root_span,
            ),
            Reference::unresolved(
                3,
                unique_name,
                ReferenceKind::Call,
                FileId::new(1),
                scope_tree.root(),
                root_span,
            ),
            Reference::unresolved(
                4,
                builtin_name,
                ReferenceKind::Call,
                FileId::new(1),
                scope_tree.root(),
                root_span,
            ),
        ];

        let mut live_refs = base_refs.clone();
        ReferenceResolver::new(&table).resolve_all(
            &mut live_refs,
            &scope_tree,
            &imports,
            &interner,
        );

        let name_index = table.build_name_index();
        let mut idx_refs = base_refs;
        ReferenceResolver::with_index(&table, &name_index).resolve_all(
            &mut idx_refs,
            &scope_tree,
            &imports,
            &interner,
        );

        assert_eq!(live_refs.len(), idx_refs.len());
        for (l, r) in live_refs.iter().zip(idx_refs.iter()) {
            assert_eq!(l.resolved_symbol, r.resolved_symbol);
            assert_eq!(l.confidence, r.confidence);
        }
        assert_eq!(idx_refs[0].resolved_symbol, Some(s_helper));
        assert_eq!(idx_refs[0].confidence, Confidence::Confirmed);
        assert_eq!(idx_refs[1].resolved_symbol, Some(s_local));
        assert_eq!(idx_refs[1].confidence, Confidence::Confirmed);
        assert_eq!(idx_refs[2].resolved_symbol, Some(s_unique));
        assert_eq!(idx_refs[2].confidence, Confidence::Inferred);
        assert_eq!(idx_refs[3].resolved_symbol, None);
        assert_eq!(idx_refs[3].confidence, Confidence::Unresolved);
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_test_symbol(
        table: &SymbolTable,
        interner: &StringInterner,
        file_id: u32,
        scope_id: crate::scope::ScopeId,
        span: Span,
        name: &str,
        qname: &str,
        kind: SymbolKind,
    ) -> SymbolId {
        let id = table.next_symbol_id();
        table.insert(SymbolRecord {
            id,
            name: interner.intern(name),
            qualified_name: interner.intern(qname),
            kind,
            visibility: Visibility::Public,
            file_id: FileId::new(file_id),
            scope_id,
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        id
    }

    #[test]
    fn test_python_symbol_alias_and_module_alias() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let s_orig = insert_test_symbol(
            &table,
            &interner,
            2,
            scope_tree.root(),
            root_span,
            "Original",
            "pkg.mod.Original",
            SymbolKind::Function,
        );
        // Second unrelated symbol named `Original` to verify module scoping disambiguates.
        let _s_other = insert_test_symbol(
            &table,
            &interner,
            3,
            scope_tree.root(),
            root_span,
            "Original",
            "other.Original",
            SymbolKind::Function,
        );
        let s_array = insert_test_symbol(
            &table,
            &interner,
            4,
            scope_tree.root(),
            root_span,
            "array",
            "numpy.array",
            SymbolKind::Function,
        );

        let imports = vec![
            ImportInfo {
                module_path: "pkg.mod".to_string(),
                alias: None,
                imported_symbols: smallvec::smallvec!["Original".to_string()],
                symbol_aliases: smallvec::smallvec![("Alias".to_string(), "Original".to_string())],
                is_glob: false,
            },
            ImportInfo {
                module_path: "numpy".to_string(),
                alias: Some("np".to_string()),
                imported_symbols: SmallVec::new(),
                symbol_aliases: SmallVec::new(),
                is_glob: false,
            },
        ];

        // Alias `Alias` resolves to `pkg.mod.Original` with Confirmed (both live & indexed).
        let alias_name = interner.intern("Alias");
        let mut r_live = Reference::unresolved(
            1,
            alias_name,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        ReferenceResolver::new(&table).resolve_reference(
            &mut r_live,
            &scope_tree,
            &imports,
            &interner,
        );
        assert_eq!(r_live.resolved_symbol, Some(s_orig));
        assert_eq!(r_live.confidence, Confidence::Confirmed);

        let name_index = table.build_name_index();
        let idx_resolver = ReferenceResolver::with_index(&table, &name_index);
        let mut r_idx = Reference::unresolved(
            2,
            alias_name,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r_idx, &scope_tree, &imports, &interner);
        assert_eq!(r_idx.resolved_symbol, Some(s_orig));
        assert_eq!(r_idx.confidence, Confidence::Confirmed);

        // Unaliased `Original` must NOT be treated as directly imported from pkg.mod.
        assert!(!import_matches_direct(&imports[0], "Original"));
        assert!(import_matches_direct(&imports[0], "Alias"));

        // `import numpy as np`: `np.array` resolves to `numpy.array`.
        let np_array = interner.intern("np.array");
        let mut r_np = Reference::unresolved(
            3,
            np_array,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r_np, &scope_tree, &imports, &interner);
        assert_eq!(r_np.resolved_symbol, Some(s_array));
        assert_eq!(r_np.confidence, Confidence::Confirmed);
    }

    #[test]
    fn test_rust_use_tree_self_and_nested_alias() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let s_nested_a = insert_test_symbol(
            &table,
            &interner,
            2,
            scope_tree.root(),
            root_span,
            "a",
            "foo::nested::a",
            SymbolKind::Function,
        );
        let _s_other_a = insert_test_symbol(
            &table,
            &interner,
            3,
            scope_tree.root(),
            root_span,
            "a",
            "other::nested::a",
            SymbolKind::Function,
        );
        let s_bar = insert_test_symbol(
            &table,
            &interner,
            2,
            scope_tree.root(),
            root_span,
            "bar",
            "foo::bar",
            SymbolKind::Function,
        );

        let imports = vec![
            ImportInfo {
                module_path: "foo".to_string(),
                alias: None,
                imported_symbols: smallvec::smallvec!["foo".to_string(), "foo::bar".to_string()],
                symbol_aliases: SmallVec::new(),
                is_glob: false,
            },
            ImportInfo {
                module_path: "foo::nested".to_string(),
                alias: None,
                imported_symbols: smallvec::smallvec!["foo::nested::a".to_string()],
                symbol_aliases: smallvec::smallvec![(
                    "x".to_string(),
                    "foo::nested::a".to_string()
                )],
                is_glob: false,
            },
        ];

        // `use foo::{self, bar};` imports prefix `foo` and `foo::bar`, NOT literal `"self"`.
        assert!(import_matches_direct(&imports[0], "foo"));
        assert!(import_matches_direct(&imports[0], "bar"));
        assert!(!import_matches_direct(&imports[0], "self"));

        // `use foo::{nested::{a as x}};` resolves `x` to `foo::nested::a` specifically.
        let name_index = table.build_name_index();
        let idx_resolver = ReferenceResolver::with_index(&table, &name_index);

        let x_name = interner.intern("x");
        let mut r_x = Reference::unresolved(
            1,
            x_name,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r_x, &scope_tree, &imports, &interner);
        assert_eq!(r_x.resolved_symbol, Some(s_nested_a));
        assert_eq!(r_x.confidence, Confidence::Confirmed);

        let bar_name = interner.intern("bar");
        let mut r_bar = Reference::unresolved(
            2,
            bar_name,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r_bar, &scope_tree, &imports, &interner);
        assert_eq!(r_bar.resolved_symbol, Some(s_bar));
        assert_eq!(r_bar.confidence, Confidence::Confirmed);
    }

    #[test]
    fn test_go_import_alias_and_custom_package_identity() {
        let interner = StringInterner::new();
        let table = SymbolTable::new();
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 1000));
        let scope_tree = ScopeTree::new(root_span);

        let s_listen = insert_test_symbol(
            &table,
            &interner,
            2,
            scope_tree.root(),
            root_span,
            "ListenAndServe",
            "http.ListenAndServe",
            SymbolKind::Function,
        );
        let s_custom = insert_test_symbol(
            &table,
            &interner,
            3,
            scope_tree.root(),
            root_span,
            "Serve",
            "httputil.Serve",
            SymbolKind::Function,
        );

        let name_index = table.build_name_index();
        let idx_resolver = ReferenceResolver::with_index(&table, &name_index);

        // Standard Go alias: `import h "net/http"` -> `h.ListenAndServe` matches `http.ListenAndServe`.
        let go_std_imports = vec![ImportInfo {
            module_path: "net/http".to_string(),
            alias: Some("h".to_string()),
            imported_symbols: SmallVec::new(),
            symbol_aliases: SmallVec::new(),
            is_glob: false,
        }];
        let h_listen = interner.intern("h.ListenAndServe");
        let mut r1 = Reference::unresolved(
            1,
            h_listen,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r1, &scope_tree, &go_std_imports, &interner);
        assert_eq!(r1.resolved_symbol, Some(s_listen));
        assert_eq!(r1.confidence, Confidence::Confirmed);

        // Custom Go package name where declared name (`httputil`) != path basename (`v2`).
        let go_custom_imports = vec![ImportInfo {
            module_path: "github.com/org/my-http/v2".to_string(),
            alias: Some("u".to_string()),
            imported_symbols: SmallVec::new(),
            symbol_aliases: smallvec::smallvec![("u".to_string(), "httputil".to_string())],
            is_glob: false,
        }];
        let u_serve = interner.intern("u.Serve");
        let mut r2 = Reference::unresolved(
            2,
            u_serve,
            ReferenceKind::Call,
            FileId::new(1),
            scope_tree.root(),
            root_span,
        );
        idx_resolver.resolve_reference(&mut r2, &scope_tree, &go_custom_imports, &interner);
        assert_eq!(r2.resolved_symbol, Some(s_custom));
        assert_eq!(r2.confidence, Confidence::Confirmed);
    }
}
