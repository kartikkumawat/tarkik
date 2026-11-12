//! Symbol table and fast multi-index repository storage.
//!
//! Complies with Phase 3 architectural requirements: manages authoritative
//! symbol definitions, indexed by unique `SymbolId`, interned `StringId` identifiers,
//! file containers, and hierarchical lexical scopes.

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use tarkik_core::{Confidence, FileId, Span, StringId, SymbolId, SymbolKind, Visibility};

use crate::scope::ScopeId;

/// An authoritative declaration record registered in the symbol table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolRecord {
    /// Unique compact 64-bit identifier.
    pub id: SymbolId,
    /// Interned identifier name (e.g. `calculate_total`).
    pub name: StringId,
    /// Fully qualified hierarchical name (e.g. `BillingService::calculate_total`).
    pub qualified_name: StringId,
    /// Semantic classification of the symbol.
    pub kind: SymbolKind,
    /// Access control visibility.
    pub visibility: Visibility,
    /// Enclosing source file identifier.
    pub file_id: FileId,
    /// Enclosing lexical scope identifier.
    pub scope_id: ScopeId,
    /// Exact byte span and coordinates in the source file.
    pub span: Span,
    /// Analysis confidence (Principle 5: direct AST symbols are `Confirmed`).
    pub confidence: Confidence,
    /// Whether the declaration is asynchronous (`async`).
    pub is_async: bool,
    /// Human-readable declaration signature.
    pub signature: Option<String>,
    /// Extracted documentation comment or docstring.
    pub docstring: Option<String>,
}

type ScopeKey = (FileId, ScopeId);
type ScopeNameKey = (ScopeKey, StringId);

struct TableInner {
    records: HashMap<SymbolId, SymbolRecord>,
    by_name: HashMap<StringId, SmallVec<[SymbolId; 2]>>,
    by_qualified_name: HashMap<StringId, SymbolId>,
    by_file: HashMap<FileId, Vec<SymbolId>>,
    by_scope: HashMap<ScopeKey, SmallVec<[SymbolId; 4]>>,
    by_file_and_name: HashMap<(FileId, StringId), SmallVec<[SymbolId; 2]>>,
    by_scope_and_name: HashMap<ScopeNameKey, SmallVec<[SymbolId; 2]>>,
}

impl TableInner {
    fn new() -> Self {
        Self {
            records: HashMap::new(),
            by_name: HashMap::new(),
            by_qualified_name: HashMap::new(),
            by_file: HashMap::new(),
            by_scope: HashMap::new(),
            by_file_and_name: HashMap::new(),
            by_scope_and_name: HashMap::new(),
        }
    }
}

/// Concurrent, multi-indexed symbol table for fast symbol lookups across repository files.
pub struct SymbolTable {
    inner: RwLock<TableInner>,
    counter: AtomicU64,
}

impl SymbolTable {
    /// Initializes an empty `SymbolTable`.
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(TableInner::new()),
            counter: AtomicU64::new(1),
        }
    }

    /// Allocates a new monotonically increasing `SymbolId`.
    pub fn next_symbol_id(&self) -> SymbolId {
        SymbolId::new(self.counter.fetch_add(1, Ordering::Relaxed))
    }

    /// Inserts or updates a symbol record in the table and updates all indexes idempotently.
    pub fn insert(&self, record: SymbolRecord) -> SymbolId {
        let id = record.id;
        let name = record.name;
        let qualified_name = record.qualified_name;
        let file_id = record.file_id;
        let scope_id = record.scope_id;

        let mut inner = self.inner.write();

        if let Some(old) = inner.records.insert(id, record) {
            // Clean up old index entries if metadata changed
            if old.name != name {
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_name.entry(old.name)
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_file_and_name.entry((old.file_id, old.name))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                if let std::collections::hash_map::Entry::Occupied(mut e) = inner
                    .by_scope_and_name
                    .entry(((old.file_id, old.scope_id), old.name))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
            }
            if old.qualified_name != qualified_name {
                inner.by_qualified_name.remove(&old.qualified_name);
            }
            if old.scope_id != scope_id {
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_scope.entry((old.file_id, old.scope_id))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                if let std::collections::hash_map::Entry::Occupied(mut e) = inner
                    .by_scope_and_name
                    .entry(((old.file_id, old.scope_id), old.name))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
            }
            if old.file_id != file_id {
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_file.entry(old.file_id)
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
            }
        }

        let name_entry = inner.by_name.entry(name).or_default();
        if !name_entry.contains(&id) {
            name_entry.push(id);
        }
        inner.by_qualified_name.insert(qualified_name, id);

        let file_entry = inner.by_file.entry(file_id).or_default();
        if !file_entry.contains(&id) {
            file_entry.push(id);
        }

        let scope_entry = inner.by_scope.entry((file_id, scope_id)).or_default();
        if !scope_entry.contains(&id) {
            scope_entry.push(id);
        }

        let file_name_entry = inner.by_file_and_name.entry((file_id, name)).or_default();
        if !file_name_entry.contains(&id) {
            file_name_entry.push(id);
        }

        let scope_name_entry = inner
            .by_scope_and_name
            .entry(((file_id, scope_id), name))
            .or_default();
        if !scope_name_entry.contains(&id) {
            scope_name_entry.push(id);
        }

        id
    }

    /// Retrieves a clone of a symbol record by its `SymbolId`.
    pub fn get(&self, id: SymbolId) -> Option<SymbolRecord> {
        let inner = self.inner.read();
        inner.records.get(&id).cloned()
    }

    /// Retrieves the enclosing `FileId` of a symbol without cloning the full record.
    pub fn get_file_id(&self, id: SymbolId) -> Option<FileId> {
        let inner = self.inner.read();
        inner.records.get(&id).map(|r| r.file_id)
    }

    /// Retrieves the qualified name `StringId` of a symbol without cloning the full record.
    pub fn get_qualified_name(&self, id: SymbolId) -> Option<StringId> {
        let inner = self.inner.read();
        inner.records.get(&id).map(|r| r.qualified_name)
    }

    /// Finds all symbol IDs matching the given interned identifier name.
    pub fn find_by_name(&self, name: StringId) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        inner.by_name.get(&name).cloned().unwrap_or_default()
    }

    /// Finds all symbol IDs matching the given identifier name along with their `FileId` and
    /// qualified name `StringId` under a single read lock.
    ///
    /// Eliminates multiple lock acquisitions during cross-file import resolution.
    pub fn find_candidates_with_meta(
        &self,
        name: StringId,
    ) -> SmallVec<[(SymbolId, FileId, StringId); 2]> {
        let inner = self.inner.read();
        let Some(ids) = inner.by_name.get(&name) else {
            return SmallVec::new();
        };

        let mut result = SmallVec::with_capacity(ids.len());
        for &id in ids {
            if let Some(record) = inner.records.get(&id) {
                result.push((id, record.file_id, record.qualified_name));
            }
        }
        result
    }

    /// Finds all symbol IDs matching the given name declared in a specific file.
    pub fn find_in_file_by_name(&self, file_id: FileId, name: StringId) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        inner
            .by_file_and_name
            .get(&(file_id, name))
            .cloned()
            .unwrap_or_default()
    }

    /// Finds all symbol IDs matching the given name declared in a specific lexical scope of a file.
    pub fn find_in_scope_by_name(
        &self,
        file_id: FileId,
        scope_id: ScopeId,
        name: StringId,
    ) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        inner
            .by_scope_and_name
            .get(&((file_id, scope_id), name))
            .cloned()
            .unwrap_or_default()
    }

    /// Iterates over all registered symbol records under a single read lock without allocating.
    pub fn for_each_record<F>(&self, mut f: F)
    where
        F: FnMut(&SymbolRecord),
    {
        let inner = self.inner.read();
        for record in inner.records.values() {
            f(record);
        }
    }

    /// Iterates over all registered symbol records under a single read lock with fallible closure.
    pub fn try_for_each_record<F, E>(&self, mut f: F) -> Result<(), E>
    where
        F: FnMut(&SymbolRecord) -> Result<(), E>,
    {
        let inner = self.inner.read();
        for record in inner.records.values() {
            f(record)?;
        }
        Ok(())
    }

    /// Finds a symbol record by its fully qualified name.
    pub fn find_by_qualified_name(&self, qualified_name: StringId) -> Option<SymbolRecord> {
        let inner = self.inner.read();
        let id = inner.by_qualified_name.get(&qualified_name)?;
        inner.records.get(id).cloned()
    }

    /// Finds all symbol IDs declared in a specific file.
    pub fn find_in_file(&self, file_id: FileId) -> Vec<SymbolId> {
        let inner = self.inner.read();
        inner.by_file.get(&file_id).cloned().unwrap_or_default()
    }

    /// Finds all symbol IDs declared in a specific lexical scope of a file.
    pub fn find_in_scope(&self, file_id: FileId, scope_id: ScopeId) -> SmallVec<[SymbolId; 4]> {
        let inner = self.inner.read();
        inner
            .by_scope
            .get(&(file_id, scope_id))
            .cloned()
            .unwrap_or_default()
    }

    /// Returns the total number of indexed symbols.
    pub fn len(&self) -> usize {
        self.inner.read().records.len()
    }

    /// Returns a snapshot of all registered symbol records.
    pub fn all_records(&self) -> Vec<SymbolRecord> {
        let inner = self.inner.read();
        inner.records.values().cloned().collect()
    }

    /// Removes all symbol records and associated indexes for a specific file.
    ///
    /// Essential for revision-aware incremental updates (Principle 3).
    pub fn remove_file(&self, file_id: FileId) -> Vec<SymbolId> {
        let mut inner = self.inner.write();
        let sym_ids = inner.by_file.remove(&file_id).unwrap_or_default();

        for &id in &sym_ids {
            if let Some(record) = inner.records.remove(&id) {
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_name.entry(record.name)
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                inner.by_qualified_name.remove(&record.qualified_name);
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_file_and_name.entry((file_id, record.name))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                if let std::collections::hash_map::Entry::Occupied(mut e) = inner
                    .by_scope_and_name
                    .entry(((file_id, record.scope_id), record.name))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
                if let std::collections::hash_map::Entry::Occupied(mut e) =
                    inner.by_scope.entry((file_id, record.scope_id))
                {
                    e.get_mut().retain(|x| *x != id);
                    if e.get().is_empty() {
                        e.remove_entry();
                    }
                }
            }
        }

        sym_ids
    }

    /// Removes a single symbol record and cleans up all its index entries.
    pub fn remove_symbol(&self, id: SymbolId) -> Option<SymbolRecord> {
        let mut inner = self.inner.write();
        let record = inner.records.remove(&id)?;
        let file_id = record.file_id;

        if let std::collections::hash_map::Entry::Occupied(mut e) = inner.by_name.entry(record.name)
        {
            e.get_mut().retain(|x| *x != id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }
        inner.by_qualified_name.remove(&record.qualified_name);
        if let std::collections::hash_map::Entry::Occupied(mut e) = inner.by_file.entry(file_id) {
            e.get_mut().retain(|x| *x != id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }
        if let std::collections::hash_map::Entry::Occupied(mut e) =
            inner.by_file_and_name.entry((file_id, record.name))
        {
            e.get_mut().retain(|x| *x != id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }
        if let std::collections::hash_map::Entry::Occupied(mut e) = inner
            .by_scope_and_name
            .entry(((file_id, record.scope_id), record.name))
        {
            e.get_mut().retain(|x| *x != id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }
        if let std::collections::hash_map::Entry::Occupied(mut e) =
            inner.by_scope.entry((file_id, record.scope_id))
        {
            e.get_mut().retain(|x| *x != id);
            if e.get().is_empty() {
                e.remove_entry();
            }
        }

        Some(record)
    }

    /// Returns true if no symbols are indexed.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for SymbolTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::Position;

    #[test]
    fn test_symbol_table_insert_and_lookup() {
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(5, 1, 100));

        let sym_id = table.next_symbol_id();
        let name_id = StringId::new(10);
        let qname_id = StringId::new(20);

        let record = SymbolRecord {
            id: sym_id,
            name: name_id,
            qualified_name: qname_id,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(1),
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: Some("fn process() -> ()".to_string()),
            docstring: Some("Processes payload".to_string()),
        };

        table.insert(record.clone());

        assert_eq!(table.len(), 1);
        assert_eq!(table.get(sym_id), Some(record.clone()));

        let by_name = table.find_by_name(name_id);
        assert_eq!(by_name.as_slice(), &[sym_id]);

        let by_qname = table.find_by_qualified_name(qname_id);
        assert_eq!(by_qname, Some(record));

        let by_file = table.find_in_file(FileId::new(1));
        assert_eq!(by_file.as_slice(), &[sym_id]);

        let by_scope = table.find_in_scope(FileId::new(1), ScopeId::new(0));
        assert_eq!(by_scope.as_slice(), &[sym_id]);
    }
}
