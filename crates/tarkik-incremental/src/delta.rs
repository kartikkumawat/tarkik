//! Symbol change detection, classification, and Salsa early-cutoff analysis.

use serde::{Deserialize, Serialize};
use tarkik_core::{FileId, StringInterner};
use tarkik_semantic::SymbolRecord;
use tree_sitter::Range;

/// Classifies the semantic magnitude of a symbol alteration between edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SymbolChangeKind {
    /// A new symbol declaration was introduced.
    Added,
    /// An existing symbol declaration was removed.
    Removed,
    /// Only the internal body of the symbol changed; signature, kind, and visibility are identical.
    /// Triggers Salsa Early Cutoff: callers do NOT need re-resolution.
    BodyModified,
    /// The signature, parameter list, return type, or visibility was altered.
    /// Requires cross-file invalidation of callers.
    SignatureModified,
    /// The identifier name was changed.
    Renamed,
}

/// Represents an individual symbol delta between two revisions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolDeltaRecord {
    /// Previous symbol state if it existed in the earlier revision.
    pub old_symbol: Option<SymbolRecord>,
    /// New symbol state if it exists in the current revision.
    pub new_symbol: Option<SymbolRecord>,
    /// Classification of this change.
    pub change_kind: SymbolChangeKind,
}

/// Aggregated diff report for a single file edit.
#[derive(Debug, Clone)]
pub struct FileDelta {
    /// The file that was edited.
    pub file_id: FileId,
    /// Exact syntax ranges that shifted or were modified.
    pub changed_ranges: Vec<Range>,
    /// Specific symbol changes detected.
    pub symbol_changes: Vec<SymbolDeltaRecord>,
}

impl FileDelta {
    /// Determines whether this delta requires cross-file re-resolution and caller invalidation.
    ///
    /// Implements Salsa Early Cutoff: if all changes are purely internal (`BodyModified`),
    /// this function returns `false`, preventing expensive transitive graph cascades.
    #[must_use]
    pub fn requires_cross_file_invalidation(&self) -> bool {
        self.symbol_changes.iter().any(|change| {
            matches!(
                change.change_kind,
                SymbolChangeKind::Added
                    | SymbolChangeKind::Removed
                    | SymbolChangeKind::SignatureModified
                    | SymbolChangeKind::Renamed
            )
        })
    }
}

/// Compares old symbols against new symbols to produce a list of classified delta records.
pub fn diff_symbols(
    old_symbols: &[SymbolRecord],
    new_symbols: &[SymbolRecord],
    interner: &StringInterner,
) -> Vec<SymbolDeltaRecord> {
    diff_symbols_with_ranges(old_symbols, new_symbols, interner, &[])
}

/// Compares old symbols against new symbols with syntactic changed ranges to produce a list of classified delta records.
pub fn diff_symbols_with_ranges(
    old_symbols: &[SymbolRecord],
    new_symbols: &[SymbolRecord],
    _interner: &StringInterner,
    changed_ranges: &[Range],
) -> Vec<SymbolDeltaRecord> {
    let mut deltas = Vec::new();
    let mut matched_old = std::collections::HashSet::with_capacity(old_symbols.len());
    let mut matched_new = std::collections::HashSet::with_capacity(new_symbols.len());

    // Map new_symbols by qualified_name StringId for O(1) lookup (zero string decoding)
    let mut new_by_qname: std::collections::HashMap<tarkik_core::StringId, usize> =
        std::collections::HashMap::with_capacity(new_symbols.len());
    for (idx, new) in new_symbols.iter().enumerate() {
        new_by_qname.insert(new.qualified_name, idx);
    }

    // Pass 1: Exact qualified name matches (O(1) StringId comparison)
    for (old_idx, old) in old_symbols.iter().enumerate() {
        if let Some(&new_idx) = new_by_qname.get(&old.qualified_name) {
            if matched_new.contains(&new_idx) {
                continue;
            }
            let new = &new_symbols[new_idx];
            matched_old.insert(old_idx);
            matched_new.insert(new_idx);

            let sig_changed = old.signature != new.signature;
            let vis_changed = old.visibility != new.visibility;
            let kind_changed = old.kind != new.kind;

            let body_modified = old.span != new.span
                || changed_ranges.iter().any(|r| {
                    (r.start_byte >= new.span.start.byte_offset
                        && r.start_byte <= new.span.end.byte_offset)
                        || (r.end_byte >= new.span.start.byte_offset
                            && r.end_byte <= new.span.end.byte_offset)
                        || (r.start_byte <= new.span.start.byte_offset
                            && r.end_byte >= new.span.end.byte_offset)
                });

            let change_kind = if sig_changed || vis_changed || kind_changed {
                SymbolChangeKind::SignatureModified
            } else if body_modified {
                SymbolChangeKind::BodyModified
            } else {
                continue;
            };

            deltas.push(SymbolDeltaRecord {
                old_symbol: Some(old.clone()),
                new_symbol: Some(new.clone()),
                change_kind,
            });
        }
    }

    // Pass 2: Rename detection on remaining unmatched symbols
    // An unmatched old symbol matches an unmatched new symbol if they share kind and signature
    for (old_idx, old) in old_symbols.iter().enumerate() {
        if matched_old.contains(&old_idx) {
            continue;
        }

        if let Some((new_idx, new)) = new_symbols.iter().enumerate().find(|(idx, new)| {
            if matched_new.contains(idx) {
                return false;
            }
            old.kind == new.kind && old.signature == new.signature && old.signature.is_some()
        }) {
            matched_old.insert(old_idx);
            matched_new.insert(new_idx);
            deltas.push(SymbolDeltaRecord {
                old_symbol: Some(old.clone()),
                new_symbol: Some(new.clone()),
                change_kind: SymbolChangeKind::Renamed,
            });
        }
    }

    // Pass 3: Any remaining unmatched old symbols are Removed
    for (old_idx, old) in old_symbols.iter().enumerate() {
        if !matched_old.contains(&old_idx) {
            deltas.push(SymbolDeltaRecord {
                old_symbol: Some(old.clone()),
                new_symbol: None,
                change_kind: SymbolChangeKind::Removed,
            });
        }
    }

    // Pass 4: Any remaining unmatched new symbols are Added
    for (new_idx, new) in new_symbols.iter().enumerate() {
        if !matched_new.contains(&new_idx) {
            deltas.push(SymbolDeltaRecord {
                old_symbol: None,
                new_symbol: Some(new.clone()),
                change_kind: SymbolChangeKind::Added,
            });
        }
    }

    deltas
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Position, Span, SymbolId, SymbolKind, Visibility};
    use tarkik_semantic::ScopeId;

    #[test]
    fn test_early_cutoff_body_modified() {
        let interner = StringInterner::new();
        let name = interner.intern("compute");
        let qname = interner.intern("Math::compute");

        let sym1 = SymbolRecord {
            id: SymbolId::new(1),
            name,
            qualified_name: qname,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(1),
            scope_id: ScopeId::new(1),
            span: Span::new(Position::new(1, 0, 0), Position::new(5, 0, 50)),
            confidence: tarkik_core::Confidence::Confirmed,
            is_async: false,
            signature: Some("fn compute() -> i32".to_string()),
            docstring: None,
        };

        // Same signature and name, body span moved down
        let mut sym2 = sym1.clone();
        sym2.span = Span::new(Position::new(1, 0, 0), Position::new(10, 0, 120));

        let deltas = diff_symbols(&[sym1], &[sym2], &interner);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].change_kind, SymbolChangeKind::BodyModified);

        let file_delta = FileDelta {
            file_id: FileId::new(1),
            changed_ranges: Vec::new(),
            symbol_changes: deltas,
        };
        // Body modified should NOT require cross-file invalidation!
        assert!(!file_delta.requires_cross_file_invalidation());
    }

    #[test]
    fn test_signature_modified_requires_invalidation() {
        let interner = StringInterner::new();
        let name = interner.intern("calculate");
        let qname = interner.intern("Calculator::calculate");

        let sym1 = SymbolRecord {
            id: SymbolId::new(1),
            name,
            qualified_name: qname,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(1),
            scope_id: ScopeId::new(1),
            span: Span::new(Position::new(1, 0, 0), Position::new(5, 0, 50)),
            confidence: tarkik_core::Confidence::Confirmed,
            is_async: false,
            signature: Some("fn calculate(a: i32) -> i32".to_string()),
            docstring: None,
        };

        let mut sym2 = sym1.clone();
        sym2.signature = Some("fn calculate(a: i32, b: i32) -> i32".to_string());

        let deltas = diff_symbols(&[sym1], &[sym2], &interner);
        assert_eq!(deltas.len(), 1);
        assert_eq!(deltas[0].change_kind, SymbolChangeKind::SignatureModified);

        let file_delta = FileDelta {
            file_id: FileId::new(1),
            changed_ranges: Vec::new(),
            symbol_changes: deltas,
        };
        assert!(file_delta.requires_cross_file_invalidation());
    }
}
