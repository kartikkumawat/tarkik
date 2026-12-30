//! Symbol table and compact 32-byte hot-record repository storage.
//!
//! Phase 2 Architecture:
//! - Stores `SymbolHotRecord` (`size_of == 32`) in a contiguous `Vec<SymbolHotRecord>`.
//! - Uses `free_slots: Vec<u32>` + `DELETED` flag bit for watch-mode deletion without `swap_remove`.
//! - Maintains `by_id` and `by_file` with `u32` slot indices using `foldhash`.
//! - Drops permanent `by_name` hash map (name search is served by SQLite FTS5 + `COLLATE NOCASE`).

use foldhash::fast::RandomState;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use tarkik_core::{Confidence, FileId, Position, Span, StringId, SymbolId, SymbolKind, Visibility};

use crate::scope::ScopeId;

/// Flag bit indicating the symbol is `async`.
pub const SYMBOL_FLAG_ASYNC: u8 = 0x01;
/// Flag bit indicating the slot has been deleted and is on `free_slots`.
pub const SYMBOL_FLAG_DELETED: u8 = 0x02;

/// Compact 32-byte hot symbol record stored contiguously in `SymbolTable`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolHotRecord {
    /// Unique compact 64-bit identifier.
    pub id: u64,
    /// Interned identifier name (`InternedStr`).
    pub name: u32,
    /// Interned qualified name (`InternedStr`).
    pub qualified_name: u32,
    /// Enclosing source file identifier.
    pub file_id: u32,
    /// Enclosing lexical scope identifier.
    pub scope_id: u32,
    /// Byte offset of declaration start in source file.
    pub start_byte: u32,
    /// `SymbolKind` encoded as `u8`.
    pub kind: u8,
    /// `Visibility` encoded as `u8`.
    pub visibility: u8,
    /// `Confidence` encoded as `u8`.
    pub confidence: u8,
    /// Bitflags (`SYMBOL_FLAG_ASYNC`, `SYMBOL_FLAG_DELETED`).
    pub flags: u8,
}

const _: () = assert!(std::mem::size_of::<SymbolHotRecord>() == 32);

impl SymbolHotRecord {
    /// Returns `true` if this slot is marked deleted.
    #[inline]
    pub const fn is_deleted(self) -> bool {
        (self.flags & SYMBOL_FLAG_DELETED) != 0
    }

    /// Returns `true` if the symbol is `async`.
    #[inline]
    pub const fn is_async(self) -> bool {
        (self.flags & SYMBOL_FLAG_ASYNC) != 0
    }

    /// Returns the `SymbolId` of this record.
    #[inline]
    pub const fn symbol_id(self) -> SymbolId {
        SymbolId::new(self.id)
    }

    /// Returns the `FileId` of this record.
    #[inline]
    pub const fn file_id(self) -> FileId {
        FileId::new(self.file_id)
    }

    /// Returns the `ScopeId` of this record.
    #[inline]
    pub const fn scope_id(self) -> ScopeId {
        ScopeId::new(self.scope_id)
    }

    /// Returns the interned `name` `StringId`.
    #[inline]
    pub const fn name_id(self) -> StringId {
        StringId::new(self.name)
    }

    /// Returns the interned `qualified_name` `StringId`.
    #[inline]
    pub const fn qualified_name_id(self) -> StringId {
        StringId::new(self.qualified_name)
    }

    /// Decodes the `SymbolKind` from `u8`.
    #[inline]
    pub const fn symbol_kind(self) -> SymbolKind {
        symbol_kind_from_u8(self.kind)
    }

    /// Decodes the `Visibility` from `u8`.
    #[inline]
    pub const fn symbol_visibility(self) -> Visibility {
        visibility_from_u8(self.visibility)
    }

    /// Decodes the `Confidence` from `u8`.
    #[inline]
    pub const fn symbol_confidence(self) -> Confidence {
        confidence_from_u8(self.confidence)
    }
}

/// Encodes [`SymbolKind`] as a compact `u8`.
#[inline]
pub const fn symbol_kind_to_u8(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Function => 0,
        SymbolKind::Method => 1,
        SymbolKind::Struct => 2,
        SymbolKind::Class => 3,
        SymbolKind::Interface => 4,
        SymbolKind::Trait => 5,
        SymbolKind::Enum => 6,
        SymbolKind::EnumVariant => 7,
        SymbolKind::Variable => 8,
        SymbolKind::Constant => 9,
        SymbolKind::Parameter => 10,
        SymbolKind::Module => 11,
        SymbolKind::TypeAlias => 12,
        SymbolKind::Macro => 13,
        SymbolKind::DatabaseTable => 14,
        SymbolKind::ApiEndpoint => 15,
        SymbolKind::EnvVar => 16,
        SymbolKind::Port => 17,
        SymbolKind::GeneratedArtifact => 18,
        SymbolKind::ConfigKey => 19,
    }
}

/// Decodes [`SymbolKind`] from a `u8`.
#[inline]
pub const fn symbol_kind_from_u8(v: u8) -> SymbolKind {
    match v {
        0 => SymbolKind::Function,
        1 => SymbolKind::Method,
        2 => SymbolKind::Struct,
        3 => SymbolKind::Class,
        4 => SymbolKind::Interface,
        5 => SymbolKind::Trait,
        6 => SymbolKind::Enum,
        7 => SymbolKind::EnumVariant,
        8 => SymbolKind::Variable,
        9 => SymbolKind::Constant,
        10 => SymbolKind::Parameter,
        11 => SymbolKind::Module,
        12 => SymbolKind::TypeAlias,
        13 => SymbolKind::Macro,
        14 => SymbolKind::DatabaseTable,
        15 => SymbolKind::ApiEndpoint,
        16 => SymbolKind::EnvVar,
        17 => SymbolKind::Port,
        18 => SymbolKind::GeneratedArtifact,
        19 => SymbolKind::ConfigKey,
        _ => SymbolKind::Function,
    }
}

/// Encodes [`Visibility`] as a compact `u8`.
#[inline]
pub const fn visibility_to_u8(vis: Visibility) -> u8 {
    match vis {
        Visibility::Public => 0,
        Visibility::Crate => 1,
        Visibility::Private => 2,
        Visibility::Restricted => 3,
    }
}

/// Decodes [`Visibility`] from a `u8`.
#[inline]
pub const fn visibility_from_u8(v: u8) -> Visibility {
    match v {
        0 => Visibility::Public,
        1 => Visibility::Crate,
        2 => Visibility::Private,
        3 => Visibility::Restricted,
        _ => Visibility::Private,
    }
}

/// Encodes [`Confidence`] as a compact `u8`.
#[inline]
pub const fn confidence_to_u8(conf: Confidence) -> u8 {
    match conf {
        Confidence::Confirmed => 0,
        Confidence::Inferred => 1,
        Confidence::Unresolved => 2,
    }
}

/// Decodes [`Confidence`] from a `u8`.
#[inline]
pub const fn confidence_from_u8(v: u8) -> Confidence {
    match v {
        0 => Confidence::Confirmed,
        1 => Confidence::Inferred,
        2 => Confidence::Unresolved,
        _ => Confidence::Unresolved,
    }
}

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

#[derive(Debug, Clone)]
struct SymbolColdExtra {
    span: Span,
    signature: Option<String>,
    docstring: Option<String>,
}

struct TableInner {
    records: Vec<SymbolHotRecord>,
    free_slots: Vec<u32>,
    by_id: HashMap<SymbolId, u32, RandomState>,
    by_file: HashMap<FileId, Vec<u32>, RandomState>,
    /// Cold metadata (full Span + signature + docstring) evicted once flushed to SQLite.
    cold_extras: HashMap<u32, SymbolColdExtra, RandomState>,
}

impl TableInner {
    fn new() -> Self {
        Self {
            records: Vec::new(),
            free_slots: Vec::new(),
            by_id: HashMap::with_hasher(RandomState::default()),
            by_file: HashMap::with_hasher(RandomState::default()),
            cold_extras: HashMap::with_hasher(RandomState::default()),
        }
    }

    fn to_full_record(&self, slot: u32, hot: &SymbolHotRecord) -> SymbolRecord {
        let (span, signature, docstring) = if let Some(extra) = self.cold_extras.get(&slot) {
            (extra.span, extra.signature.clone(), extra.docstring.clone())
        } else {
            let pos = Position::new(0, 0, hot.start_byte as usize);
            (Span::new(pos, pos), None, None)
        };
        SymbolRecord {
            id: hot.symbol_id(),
            name: hot.name_id(),
            qualified_name: hot.qualified_name_id(),
            kind: hot.symbol_kind(),
            visibility: hot.symbol_visibility(),
            file_id: hot.file_id(),
            scope_id: hot.scope_id(),
            span,
            confidence: hot.symbol_confidence(),
            is_async: hot.is_async(),
            signature,
            docstring,
        }
    }
}

/// Compact 24-byte entry in an ephemeral [`SymbolNameIndex`] for $O(\log S)$ candidate lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolNameEntry {
    /// Interned identifier name (`StringId::as_u32()`).
    pub name: u32,
    /// Enclosing source file identifier.
    pub file_id: FileId,
    /// Enclosing lexical scope identifier.
    pub scope_id: ScopeId,
    /// Authoritative symbol identifier.
    pub symbol_id: SymbolId,
    /// Interned qualified name.
    pub qualified_name: StringId,
}

/// Ephemeral sorted lookup index over live [`SymbolHotRecord`] entries.
///
/// Built in $O(S \log S)$ once before batch reference resolution and dropped immediately
/// afterward so steady-state RAM does not retain a permanent `by_name` hash map.
#[derive(Debug)]
pub struct SymbolNameIndex {
    entries: Vec<SymbolNameEntry>,
}

impl SymbolNameIndex {
    /// Returns all live symbol candidates matching `name` in $O(\log S)$ time with zero allocations.
    #[inline]
    pub fn candidates_for_name(&self, name: StringId) -> &[SymbolNameEntry] {
        let target = name.as_u32();
        let start = self.entries.partition_point(|e| e.name < target);
        if start >= self.entries.len() || self.entries[start].name != target {
            return &[];
        }
        let len = self.entries[start..].partition_point(|e| e.name == target);
        &self.entries[start..start + len]
    }

    /// Returns the number of indexed live symbol records.
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no live symbols were indexed.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Concurrent, memory-bounded symbol table backed by 32-byte `SymbolHotRecord`s and a free-list.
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

    /// Advances the internal ID counter to at least `next_min` to avoid collisions when resuming
    /// incrementally from persisted storage.
    pub fn ensure_counter_at_least(&self, next_min: u64) {
        let _ = self.counter.fetch_max(next_min, Ordering::Relaxed);
    }

    /// Inserts or updates a symbol record in the table and updates `by_id` and `by_file`.
    pub fn insert(&self, record: SymbolRecord) -> SymbolId {
        let id = record.id;
        let file_id = record.file_id;
        let flags = if record.is_async {
            SYMBOL_FLAG_ASYNC
        } else {
            0
        };
        let hot = SymbolHotRecord {
            id: id.as_u64(),
            name: record.name.as_u32(),
            qualified_name: record.qualified_name.as_u32(),
            file_id: file_id.as_u32(),
            scope_id: record.scope_id.as_u32(),
            start_byte: record.span.start.byte_offset as u32,
            kind: symbol_kind_to_u8(record.kind),
            visibility: visibility_to_u8(record.visibility),
            confidence: confidence_to_u8(record.confidence),
            flags,
        };
        let extra = SymbolColdExtra {
            span: record.span,
            signature: record.signature,
            docstring: record.docstring,
        };

        let mut inner = self.inner.write();

        if let Some(&slot) = inner.by_id.get(&id) {
            let old_file_id = inner.records[slot as usize].file_id();
            inner.records[slot as usize] = hot;
            inner.cold_extras.insert(slot, extra);

            if old_file_id != file_id {
                if let Some(slots) = inner.by_file.get_mut(&old_file_id) {
                    slots.retain(|&s| s != slot);
                    if slots.is_empty() {
                        inner.by_file.remove(&old_file_id);
                    }
                }
                inner.by_file.entry(file_id).or_default().push(slot);
            }
            return id;
        }

        let slot = if let Some(free_slot) = inner.free_slots.pop() {
            inner.records[free_slot as usize] = hot;
            free_slot
        } else {
            let s = inner.records.len() as u32;
            inner.records.push(hot);
            s
        };

        inner.by_id.insert(id, slot);
        inner.by_file.entry(file_id).or_default().push(slot);
        inner.cold_extras.insert(slot, extra);
        id
    }

    /// Evicts cold metadata (`signature`, `docstring`, full `Span`) after SQLite sync
    /// so steady-state RAM stays bounded to 32-byte `SymbolHotRecord`s + `by_id` + `by_file`.
    pub fn evict_cold_metadata(&self) {
        let mut inner = self.inner.write();
        inner.cold_extras.clear();
        inner.cold_extras.shrink_to_fit();
    }

    /// Returns the number of entries currently held in `cold_extras`.
    pub fn cold_extras_len(&self) -> usize {
        self.inner.read().cold_extras.len()
    }

    /// Remaps `name` and `qualified_name` `StringId`s across all live `SymbolHotRecord`s,
    /// keeping hot records consistent when freezing/swapping a versioned `ColdStringTable`.
    pub fn remap_string_ids<F>(&self, mut remap: F)
    where
        F: FnMut(StringId) -> Option<StringId>,
    {
        let mut inner = self.inner.write();
        for hot in &mut inner.records {
            if hot.is_deleted() {
                continue;
            }
            if let Some(new_name) = remap(hot.name_id()) {
                hot.name = new_name.as_u32();
            }
            if let Some(new_qname) = remap(hot.qualified_name_id()) {
                hot.qualified_name = new_qname.as_u32();
            }
        }
    }

    /// Retrieves a copy of the 32-byte `SymbolHotRecord` by its `SymbolId`.
    pub fn get_hot(&self, id: SymbolId) -> Option<SymbolHotRecord> {
        let inner = self.inner.read();
        let &slot = inner.by_id.get(&id)?;
        let rec = inner.records.get(slot as usize)?;
        if rec.is_deleted() {
            None
        } else {
            Some(*rec)
        }
    }

    /// Retrieves a clone of a symbol record by its `SymbolId`.
    pub fn get(&self, id: SymbolId) -> Option<SymbolRecord> {
        let inner = self.inner.read();
        let &slot = inner.by_id.get(&id)?;
        let hot = inner.records.get(slot as usize)?;
        if hot.is_deleted() {
            return None;
        }
        Some(inner.to_full_record(slot, hot))
    }

    /// Retrieves the enclosing `FileId` of a symbol without cloning the full record.
    pub fn get_file_id(&self, id: SymbolId) -> Option<FileId> {
        let inner = self.inner.read();
        let &slot = inner.by_id.get(&id)?;
        let hot = inner.records.get(slot as usize)?;
        if hot.is_deleted() {
            None
        } else {
            Some(hot.file_id())
        }
    }

    /// Retrieves the qualified name `StringId` of a symbol without cloning the full record.
    pub fn get_qualified_name(&self, id: SymbolId) -> Option<StringId> {
        let inner = self.inner.read();
        let &slot = inner.by_id.get(&id)?;
        let hot = inner.records.get(slot as usize)?;
        if hot.is_deleted() {
            None
        } else {
            Some(hot.qualified_name_id())
        }
    }

    /// Finds all symbol IDs matching the given interned identifier name by scanning
    /// contiguous `SymbolHotRecord`s (permanent `by_name` map was dropped in Phase 2).
    pub fn find_by_name(&self, name: StringId) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        let target = name.as_u32();
        let mut out = SmallVec::new();
        for rec in &inner.records {
            if !rec.is_deleted() && rec.name == target {
                out.push(rec.symbol_id());
            }
        }
        out
    }

    /// Finds all symbol IDs matching the given identifier name along with their `FileId` and
    /// qualified name `StringId` under a single read lock.
    pub fn find_candidates_with_meta(
        &self,
        name: StringId,
    ) -> SmallVec<[(SymbolId, FileId, StringId); 2]> {
        let inner = self.inner.read();
        let target = name.as_u32();
        let mut result = SmallVec::new();
        for rec in &inner.records {
            if !rec.is_deleted() && rec.name == target {
                result.push((rec.symbol_id(), rec.file_id(), rec.qualified_name_id()));
            }
        }
        result
    }

    /// Finds all symbol IDs matching the given name declared in a specific file.
    pub fn find_in_file_by_name(&self, file_id: FileId, name: StringId) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        let Some(slots) = inner.by_file.get(&file_id) else {
            return SmallVec::new();
        };
        let target = name.as_u32();
        let mut out = SmallVec::new();
        for &slot in slots {
            let rec = &inner.records[slot as usize];
            if !rec.is_deleted() && rec.name == target {
                out.push(rec.symbol_id());
            }
        }
        out
    }

    /// Finds all symbol IDs matching the given name declared in a specific lexical scope of a file.
    pub fn find_in_scope_by_name(
        &self,
        file_id: FileId,
        scope_id: ScopeId,
        name: StringId,
    ) -> SmallVec<[SymbolId; 2]> {
        let inner = self.inner.read();
        let Some(slots) = inner.by_file.get(&file_id) else {
            return SmallVec::new();
        };
        let target_name = name.as_u32();
        let target_scope = scope_id.as_u32();
        let mut out = SmallVec::new();
        for &slot in slots {
            let rec = &inner.records[slot as usize];
            if !rec.is_deleted() && rec.scope_id == target_scope && rec.name == target_name {
                out.push(rec.symbol_id());
            }
        }
        out
    }

    /// Builds an ephemeral sorted [`SymbolNameIndex`] over all live records for lock-free
    /// $O(\log S)$ reference resolution across Rayon workers.
    pub fn build_name_index(&self) -> SymbolNameIndex {
        let inner = self.inner.read();
        let mut entries = Vec::with_capacity(inner.by_id.len());
        for rec in &inner.records {
            if !rec.is_deleted() {
                entries.push(SymbolNameEntry {
                    name: rec.name,
                    file_id: rec.file_id(),
                    scope_id: rec.scope_id(),
                    symbol_id: rec.symbol_id(),
                    qualified_name: rec.qualified_name_id(),
                });
            }
        }
        entries.sort_unstable_by_key(|e| (e.name, e.symbol_id.as_u64()));
        SymbolNameIndex { entries }
    }

    /// Builds a [`SymbolNameIndex`] ordered deterministically by `(name, file_rank, symbol_id)`.
    ///
    /// In parallel ingestion pipelines, `FileId` and `SymbolId` are assigned in worker-completion
    /// order. Passing a rank map derived from sorted relative paths guarantees that
    /// `candidates_for_name` always returns identical ordering across runs (within a single file,
    /// `SymbolId` is strictly monotonic).
    pub fn build_name_index_with_file_ranks(
        &self,
        file_ranks: &HashMap<u32, usize>,
    ) -> SymbolNameIndex {
        let inner = self.inner.read();
        let mut entries = Vec::with_capacity(inner.by_id.len());
        for rec in &inner.records {
            if !rec.is_deleted() {
                entries.push(SymbolNameEntry {
                    name: rec.name,
                    file_id: rec.file_id(),
                    scope_id: rec.scope_id(),
                    symbol_id: rec.symbol_id(),
                    qualified_name: rec.qualified_name_id(),
                });
            }
        }
        entries.sort_unstable_by_key(|e| {
            let rank = file_ranks
                .get(&e.file_id.as_u32())
                .copied()
                .unwrap_or(usize::MAX);
            (e.name, rank, e.symbol_id.as_u64())
        });
        SymbolNameIndex { entries }
    }

    /// Iterates over all live registered symbol records under a single read lock.
    pub fn for_each_record<F>(&self, mut f: F)
    where
        F: FnMut(&SymbolRecord),
    {
        let inner = self.inner.read();
        for (slot, hot) in inner.records.iter().enumerate() {
            if !hot.is_deleted() {
                let rec = inner.to_full_record(slot as u32, hot);
                f(&rec);
            }
        }
    }

    /// Iterates over all live registered symbol records under a single read lock with fallible closure.
    pub fn try_for_each_record<F, E>(&self, mut f: F) -> Result<(), E>
    where
        F: FnMut(&SymbolRecord) -> Result<(), E>,
    {
        let inner = self.inner.read();
        for (slot, hot) in inner.records.iter().enumerate() {
            if !hot.is_deleted() {
                let rec = inner.to_full_record(slot as u32, hot);
                f(&rec)?;
            }
        }
        Ok(())
    }

    /// Iterates over all live 32-byte `SymbolHotRecord`s without allocating.
    pub fn for_each_hot<F>(&self, mut f: F)
    where
        F: FnMut(&SymbolHotRecord),
    {
        let inner = self.inner.read();
        for hot in &inner.records {
            if !hot.is_deleted() {
                f(hot);
            }
        }
    }

    /// Finds a symbol record by its fully qualified name.
    pub fn find_by_qualified_name(&self, qualified_name: StringId) -> Option<SymbolRecord> {
        let inner = self.inner.read();
        let target = qualified_name.as_u32();
        for (slot, hot) in inner.records.iter().enumerate() {
            if !hot.is_deleted() && hot.qualified_name == target {
                return Some(inner.to_full_record(slot as u32, hot));
            }
        }
        None
    }

    /// Finds all symbol IDs declared in a specific file.
    pub fn find_in_file(&self, file_id: FileId) -> Vec<SymbolId> {
        let inner = self.inner.read();
        let Some(slots) = inner.by_file.get(&file_id) else {
            return Vec::new();
        };
        slots
            .iter()
            .filter_map(|&slot| {
                let rec = &inner.records[slot as usize];
                if rec.is_deleted() {
                    None
                } else {
                    Some(rec.symbol_id())
                }
            })
            .collect()
    }

    /// Finds all symbol IDs declared in a specific lexical scope of a file.
    pub fn find_in_scope(&self, file_id: FileId, scope_id: ScopeId) -> SmallVec<[SymbolId; 4]> {
        let inner = self.inner.read();
        let Some(slots) = inner.by_file.get(&file_id) else {
            return SmallVec::new();
        };
        let target_scope = scope_id.as_u32();
        let mut out = SmallVec::new();
        for &slot in slots {
            let rec = &inner.records[slot as usize];
            if !rec.is_deleted() && rec.scope_id == target_scope {
                out.push(rec.symbol_id());
            }
        }
        out
    }

    /// Returns the total number of live indexed symbols.
    pub fn len(&self) -> usize {
        self.inner.read().by_id.len()
    }

    /// Returns the number of free slots currently queued for reuse.
    pub fn free_slot_count(&self) -> usize {
        self.inner.read().free_slots.len()
    }

    /// Returns the total allocated slot capacity (`records.len()`).
    pub fn slot_count(&self) -> usize {
        self.inner.read().records.len()
    }

    /// Returns a snapshot of all live registered symbol records.
    pub fn all_records(&self) -> Vec<SymbolRecord> {
        let inner = self.inner.read();
        let mut out = Vec::with_capacity(inner.by_id.len());
        for (slot, hot) in inner.records.iter().enumerate() {
            if !hot.is_deleted() {
                out.push(inner.to_full_record(slot as u32, hot));
            }
        }
        out
    }

    /// Removes all symbol records for a specific file, marking slots `DELETED` and pushing
    /// their indices onto `free_slots` (never `swap_remove`, preserving slot stability).
    pub fn remove_file(&self, file_id: FileId) -> Vec<SymbolId> {
        let mut inner = self.inner.write();
        let slots = inner.by_file.remove(&file_id).unwrap_or_default();
        let mut removed = Vec::with_capacity(slots.len());

        for slot in slots {
            let hot = &mut inner.records[slot as usize];
            if !hot.is_deleted() {
                let id = hot.symbol_id();
                hot.flags |= SYMBOL_FLAG_DELETED;
                inner.by_id.remove(&id);
                inner.cold_extras.remove(&slot);
                inner.free_slots.push(slot);
                removed.push(id);
            }
        }

        removed
    }

    /// Removes a single symbol record, marking its slot `DELETED` and pushing onto `free_slots`.
    pub fn remove_symbol(&self, id: SymbolId) -> Option<SymbolRecord> {
        let mut inner = self.inner.write();
        let slot = inner.by_id.remove(&id)?;
        let hot_copy = inner.records[slot as usize];
        if hot_copy.is_deleted() {
            return None;
        }
        let full = inner.to_full_record(slot, &hot_copy);

        inner.records[slot as usize].flags |= SYMBOL_FLAG_DELETED;
        inner.cold_extras.remove(&slot);
        inner.free_slots.push(slot);

        let file_id = hot_copy.file_id();
        if let Some(file_slots) = inner.by_file.get_mut(&file_id) {
            file_slots.retain(|&s| s != slot);
            if file_slots.is_empty() {
                inner.by_file.remove(&file_id);
            }
        }

        Some(full)
    }

    /// Returns true if no live symbols are indexed.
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
    fn test_symbol_hot_record_size_is_32_bytes() {
        assert_eq!(std::mem::size_of::<SymbolHotRecord>(), 32);
    }

    #[test]
    fn test_symbol_kind_u8_legacy_and_v05_roundtrip() {
        let kinds = [
            (0u8, SymbolKind::Function),
            (1, SymbolKind::Method),
            (2, SymbolKind::Struct),
            (3, SymbolKind::Class),
            (4, SymbolKind::Interface),
            (5, SymbolKind::Trait),
            (6, SymbolKind::Enum),
            (7, SymbolKind::EnumVariant),
            (8, SymbolKind::Variable),
            (9, SymbolKind::Constant),
            (10, SymbolKind::Parameter),
            (11, SymbolKind::Module),
            (12, SymbolKind::TypeAlias),
            (13, SymbolKind::Macro),
            (14, SymbolKind::DatabaseTable),
            (15, SymbolKind::ApiEndpoint),
            (16, SymbolKind::EnvVar),
            (17, SymbolKind::Port),
            (18, SymbolKind::GeneratedArtifact),
            (19, SymbolKind::ConfigKey),
        ];
        for (byte, kind) in kinds {
            assert_eq!(symbol_kind_to_u8(kind), byte);
            assert_eq!(symbol_kind_from_u8(byte), kind);
        }
    }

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

    #[test]
    fn test_free_slots_watch_edit_stability() {
        let table = SymbolTable::new();
        let span = Span::new(Position::new(1, 1, 0), Position::new(2, 1, 20));
        let make_rec = |id: u64, name: u32, file: u32| SymbolRecord {
            id: SymbolId::new(id),
            name: StringId::new(name),
            qualified_name: StringId::new(name + 100),
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: FileId::new(file),
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        };

        table.insert(make_rec(1, 10, 1));
        table.insert(make_rec(2, 11, 1));
        table.insert(make_rec(3, 12, 2));
        assert_eq!(table.slot_count(), 3);
        assert_eq!(table.len(), 3);

        // Remove middle symbol (id=2) -> slot 1 marked DELETED, pushed to free_slots
        let removed = table.remove_symbol(SymbolId::new(2));
        assert!(removed.is_some());
        assert_eq!(table.len(), 2);
        assert_eq!(table.free_slot_count(), 1);
        assert_eq!(table.slot_count(), 3);
        assert!(table.get_hot(SymbolId::new(2)).is_none());
        // Other slots remain intact
        assert!(table.get_hot(SymbolId::new(1)).is_some());
        assert!(table.get_hot(SymbolId::new(3)).is_some());

        // Insert id=4 -> reuses slot 1 from free_slots without growing records Vec
        table.insert(make_rec(4, 13, 1));
        assert_eq!(table.len(), 3);
        assert_eq!(table.free_slot_count(), 0);
        assert_eq!(table.slot_count(), 3);
        assert_eq!(table.find_in_file(FileId::new(1)).len(), 2);
    }
}
