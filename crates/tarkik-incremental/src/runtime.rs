//! Incremental computation query engine, file cache, and reactive graph updater.

use anyhow::{anyhow, Result};
use foldhash::fast::RandomState;
use parking_lot::RwLock;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tree_sitter::Tree;

use tarkik_core::{FileId, RevisionId, StringInterner, SymbolId};
use tarkik_graph::{GraphBuilder, TarkikGraph};
use tarkik_language::LanguageRegistry;
use tarkik_parser::{count_source_lines, ParserPool, TarkikParser};
use tarkik_semantic::{
    ProcessedFileReport, Reference, SemanticAnalyzer, SymbolRecord, SymbolTable,
};

use crate::delta::{diff_symbols_with_ranges, FileDelta, SymbolChangeKind};
use crate::edit::DocumentEdit;
use crate::status::AnalysisFreshness;

/// Maximum number of `CachedFile` entries retained in memory simultaneously.
pub const MAX_CACHED_FILES: usize = 64;

/// Lightweight disk metadata retained for evicted files to validate cold disk reads.
#[derive(Debug, Clone)]
pub struct FileDiskMeta {
    /// Relative path from the repository root.
    pub path: String,
    /// Last observed modification timestamp in nanoseconds since UNIX epoch (if on disk).
    pub mtime_nanos: Option<u128>,
    /// Byte length of the indexed content.
    pub byte_len: u64,
    /// BLAKE3 cryptographic content hash.
    pub hash: [u8; 32],
}

struct FileLruCache {
    entries: HashMap<FileId, CachedFile, RandomState>,
    order: VecDeque<FileId>,
    capacity: usize,
}

impl FileLruCache {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::with_capacity_and_hasher(capacity, RandomState::default()),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    fn touch(&mut self, file_id: FileId) {
        if let Some(pos) = self.order.iter().position(|&id| id == file_id) {
            self.order.remove(pos);
            self.order.push_back(file_id);
        }
    }

    fn insert(&mut self, file_id: FileId, cached: CachedFile) {
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.entries.entry(file_id) {
            e.insert(cached);
            self.touch(file_id);
            return;
        }
        while self.entries.len() >= self.capacity {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            } else {
                break;
            }
        }
        self.entries.insert(file_id, cached);
        self.order.push_back(file_id);
    }

    fn remove(&mut self, file_id: FileId) -> Option<CachedFile> {
        if let Some(pos) = self.order.iter().position(|&id| id == file_id) {
            self.order.remove(pos);
        }
        self.entries.remove(&file_id)
    }

    fn get(&self, file_id: FileId) -> Option<&CachedFile> {
        self.entries.get(&file_id)
    }

    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Cached in-memory state for an indexed file, enabling fast incremental re-parsing.
pub struct CachedFile {
    /// Relative path from the repository root.
    pub path: String,
    /// Authoritative source code text.
    pub content: Arc<str>,
    /// BLAKE3 cryptographic content hash.
    pub hash: [u8; 32],
    /// Concrete Tree-sitter syntax tree reused for incremental edits.
    pub tree: Tree,
    /// Authoritative symbols declared in this file.
    pub symbols: Vec<SymbolRecord>,
    /// References extracted from this file.
    pub references: Vec<Reference>,
    /// File-specific revision counter.
    pub revision: u64,
}

/// Reads a UTF-8 byte slice safely from disk, verifying `(mtime, len)` matches the indexed
/// revision and clamping offsets to valid UTF-8 character boundaries.
pub fn read_cold_source_slice(
    disk_path: &Path,
    expected_mtime_nanos: Option<u128>,
    expected_len: u64,
    start_byte: usize,
    end_byte: usize,
) -> Result<String> {
    let meta = std::fs::metadata(disk_path)?;
    let actual_len = meta.len();
    if actual_len != expected_len {
        return Err(anyhow!(
            "Cold disk read mismatch for '{}': expected len {}, got {}",
            disk_path.display(),
            expected_len,
            actual_len
        ));
    }
    if let Some(expected_mtime) = expected_mtime_nanos {
        let actual_mtime = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        if actual_mtime != expected_mtime {
            return Err(anyhow!(
                "Cold disk read stale for '{}': mtime changed ({} != {})",
                disk_path.display(),
                actual_mtime,
                expected_mtime
            ));
        }
    }

    let file_len = actual_len as usize;
    let mut s = start_byte.min(file_len);
    let mut e = end_byte.min(file_len);
    if s > e {
        std::mem::swap(&mut s, &mut e);
    }
    if s == e {
        return Ok(String::new());
    }

    // Read only the requested range (plus at most 3 bytes on either side for UTF-8 char boundaries)
    // using `File::seek` + `Read::take` instead of reading the entire file into RAM.
    let seek_start = s.saturating_sub(3);
    let read_end = e.saturating_add(3).min(file_len);
    let read_len = read_end.saturating_sub(seek_start);

    let mut file = std::fs::File::open(disk_path)?;
    file.seek(SeekFrom::Start(seek_start as u64))?;
    let mut buf = Vec::with_capacity(read_len);
    file.take(read_len as u64).read_to_end(&mut buf)?;

    let mut rel_s = (s - seek_start).min(buf.len());
    let mut rel_e = (e - seek_start).min(buf.len());
    while rel_s > 0 && (buf[rel_s] & 0xC0) == 0x80 {
        rel_s -= 1;
    }
    while rel_e < buf.len() && (buf[rel_e] & 0xC0) == 0x80 {
        rel_e += 1;
    }

    let text = std::str::from_utf8(&buf[rel_s..rel_e])
        .map_err(|err| anyhow!("Invalid UTF-8 in '{}': {}", disk_path.display(), err))?;
    Ok(text.to_owned())
}

/// Extracts `context_lines` around `byte_offset` using `memchr` newline scanning and
/// `str::is_char_boundary` guards.
pub fn extract_line_window_memchr(text: &str, byte_offset: usize, context_lines: usize) -> &str {
    let bytes = text.as_bytes();
    let len = bytes.len();
    if len == 0 {
        return "";
    }
    let clamped = byte_offset.min(len);

    // Walk backward `context_lines + 1` newlines using `memrchr`
    let mut start = clamped;
    let mut remaining_before = context_lines + 1;
    while remaining_before > 0 && start > 0 {
        match memchr::memrchr(b'\n', &bytes[..start]) {
            Some(pos) => {
                remaining_before -= 1;
                if remaining_before == 0 {
                    start = pos + 1;
                    break;
                }
                start = pos;
            }
            None => {
                start = 0;
                break;
            }
        }
    }

    // Walk forward `context_lines + 1` newlines using `memchr`
    let mut end = clamped;
    let mut remaining_after = context_lines + 1;
    while remaining_after > 0 && end < len {
        match memchr::memchr(b'\n', &bytes[end..]) {
            Some(rel) => {
                end += rel + 1;
                remaining_after -= 1;
            }
            None => {
                end = len;
                break;
            }
        }
    }

    safe_utf8_slice(text, start, end)
}

/// Safely slices `text` between `start` and `end`, adjusting to valid UTF-8 char boundaries.
#[inline]
pub fn safe_utf8_slice(text: &str, start: usize, end: usize) -> &str {
    let len = text.len();
    let mut s = start.min(len);
    let mut e = end.min(len);
    if s > e {
        std::mem::swap(&mut s, &mut e);
    }
    while s > 0 && !text.is_char_boundary(s) {
        s -= 1;
    }
    while e < len && !text.is_char_boundary(e) {
        e += 1;
    }
    text.get(s..e).unwrap_or("")
}

/// The core incremental query database coordinating fast re-parsing,
/// Salsa early-cutoff invalidation, and in-place graph synchronization.
pub struct IncrementalRuntime {
    root_path: PathBuf,
    registry: Arc<LanguageRegistry>,
    parser_pool: Arc<ParserPool>,
    interner: Arc<StringInterner>,
    symbol_table: Arc<SymbolTable>,
    graph: Arc<RwLock<TarkikGraph>>,
    freshness: Arc<RwLock<AnalysisFreshness>>,
    global_revision: AtomicU64,
    file_id_counter: AtomicU32,
    files: Arc<RwLock<FileLruCache>>,
    file_meta: Arc<RwLock<HashMap<FileId, FileDiskMeta, RandomState>>>,
    path_to_id: Arc<RwLock<HashMap<String, FileId, RandomState>>>,
    id_to_path: Arc<RwLock<HashMap<FileId, String, RandomState>>>,
}

impl IncrementalRuntime {
    /// Initializes a new `IncrementalRuntime` bound to a repository directory.
    pub fn new(root_path: impl Into<PathBuf>) -> Self {
        let registry = Arc::new(LanguageRegistry::new());
        let parser_pool = Arc::new(ParserPool::new(registry.clone()));
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let graph = Arc::new(RwLock::new(TarkikGraph::new()));

        Self {
            root_path: root_path.into(),
            registry,
            parser_pool,
            interner,
            symbol_table,
            graph,
            freshness: Arc::new(RwLock::new(AnalysisFreshness::Complete)),
            global_revision: AtomicU64::new(1),
            file_id_counter: AtomicU32::new(1),
            files: Arc::new(RwLock::new(FileLruCache::new(MAX_CACHED_FILES))),
            file_meta: Arc::new(RwLock::new(HashMap::with_hasher(RandomState::default()))),
            path_to_id: Arc::new(RwLock::new(HashMap::with_hasher(RandomState::default()))),
            id_to_path: Arc::new(RwLock::new(HashMap::with_hasher(RandomState::default()))),
        }
    }

    /// Returns the current analysis freshness status.
    #[must_use]
    pub fn freshness(&self) -> AnalysisFreshness {
        *self.freshness.read()
    }

    /// Returns the global monotonic revision number.
    #[must_use]
    pub fn revision(&self) -> u64 {
        self.global_revision.load(Ordering::Relaxed)
    }

    /// Returns the root path of the managed repository.
    #[must_use]
    pub fn root_path(&self) -> &Path {
        &self.root_path
    }

    /// Returns a reference to the shared parser pool.
    #[must_use]
    pub fn parser_pool(&self) -> &Arc<ParserPool> {
        &self.parser_pool
    }

    /// Returns a reference to the shared string interner.
    #[must_use]
    pub fn interner(&self) -> &Arc<StringInterner> {
        &self.interner
    }

    /// Returns a reference to the shared symbol table.
    #[must_use]
    pub fn symbol_table(&self) -> &Arc<SymbolTable> {
        &self.symbol_table
    }

    /// Returns a clone of the shared call graph reference.
    #[must_use]
    pub fn graph(&self) -> Arc<RwLock<TarkikGraph>> {
        self.graph.clone()
    }

    /// Resolves a file ID by relative path.
    pub fn get_file_id(&self, path: &str) -> Option<FileId> {
        let normalized = path.replace('\\', "/");
        self.path_to_id.read().get(&normalized).copied()
    }

    /// Returns the number of `CachedFile` entries currently resident in the 64-file LRU.
    pub fn cached_file_count(&self) -> usize {
        self.files.read().len()
    }

    /// Retrieves cached file content by file ID, falling back to a `(mtime, len)`-verified
    /// cold disk read if evicted from the 64-file LRU.
    pub fn get_file_content(&self, file_id: FileId) -> Option<Arc<str>> {
        let cached = self.files.read().get(file_id).map(|f| f.content.clone());
        if let Some(content) = cached {
            self.files.write().touch(file_id);
            return Some(content);
        }
        let meta = self.file_meta.read().get(&file_id)?.clone();
        let disk_path = self.root_path.join(&meta.path);
        let text = read_cold_source_slice(
            &disk_path,
            meta.mtime_nanos,
            meta.byte_len,
            0,
            meta.byte_len as usize,
        )
        .ok()?;
        Some(Arc::from(text))
    }

    /// Retrieves cached symbols for a specific file.
    pub fn get_file_symbols(&self, file_id: FileId) -> Option<Vec<SymbolRecord>> {
        if let Some(syms) = self.files.read().get(file_id).map(|f| f.symbols.clone()) {
            return Some(syms);
        }
        let ids = self.symbol_table.find_in_file(file_id);
        if ids.is_empty() {
            None
        } else {
            Some(
                ids.into_iter()
                    .filter_map(|id| self.symbol_table.get(id))
                    .collect(),
            )
        }
    }

    /// Indexes a source file from scratch.
    pub fn index_file(&self, relative_path: &str, content: &str) -> Result<FileId> {
        *self.freshness.write() = AnalysisFreshness::Pending;

        let normalized = relative_path.replace('\\', "/");
        let file_path = Path::new(&normalized);
        let adapter = self
            .registry
            .get_for_path(file_path)
            .ok_or_else(|| anyhow!("Unsupported file type for '{}'", relative_path))?;

        let mut parser = TarkikParser::new(adapter.clone())?;
        let parsed_file = parser.parse(content)?;

        *self.freshness.write() = AnalysisFreshness::SyntaxUpdated;

        let file_id = self.allocate_file_id(&normalized);
        let blake_hash = blake3::hash(content.as_bytes());
        let hash = *blake_hash.as_bytes();

        let analyzer = SemanticAnalyzer::new(self.symbol_table.clone(), self.interner.clone());
        let semantic_summary = analyzer.analyze_file(file_id, &parsed_file, content.as_bytes())?;

        *self.freshness.write() = AnalysisFreshness::SemanticAnalysisPending;

        // Register symbols in Tarkik
        let mut graph = self.graph.write();
        let mut records = Vec::with_capacity(semantic_summary.symbols.len());

        for sym_span in &semantic_summary.symbols {
            if let Some(record) = self.symbol_table.get(sym_span.id) {
                GraphBuilder::ingest_symbol_record(&mut graph, &record);
                records.push(record);
            }
        }

        // Register confirmed call edges using GraphBuilder
        let file_report = ProcessedFileReport {
            relative_path: normalized.clone(),
            revision: RevisionId::from_blake3(&blake_hash),
            language: adapter.language(),
            size_bytes: content.len() as u64,
            line_count: count_source_lines(content),
            semantic: semantic_summary.clone(),
            imports: parsed_file.imports.clone(),
            oop_relations: Vec::new(),
            syntax_errors_count: parsed_file.syntax_errors.len(),
        };
        GraphBuilder::ingest_file_references(&mut graph, &file_report);

        drop(graph);

        let disk_path = self.root_path.join(&normalized);
        let mtime_nanos = std::fs::metadata(&disk_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());

        self.file_meta.write().insert(
            file_id,
            FileDiskMeta {
                path: normalized.clone(),
                mtime_nanos,
                byte_len: content.len() as u64,
                hash,
            },
        );

        let cached = CachedFile {
            path: normalized.clone(),
            content: Arc::from(content),
            hash,
            tree: parsed_file.tree,
            symbols: records,
            references: semantic_summary.references,
            revision: self.global_revision.load(Ordering::Relaxed),
        };

        self.files.write().insert(file_id, cached);
        self.global_revision.fetch_add(1, Ordering::Relaxed);
        *self.freshness.write() = AnalysisFreshness::Complete;

        Ok(file_id)
    }

    /// Applies an incremental document edit to an already indexed file.
    ///
    /// Executes Tree-sitter incremental re-parsing, identifies changed ranges,
    /// performs early-cutoff analysis, and selectively invalidates dependent call edges.
    pub fn apply_edit(&self, file_id: FileId, edit: DocumentEdit) -> Result<FileDelta> {
        *self.freshness.write() = AnalysisFreshness::Pending;

        let cached_entry = {
            let files = self.files.read();
            files.get(file_id).map(|entry| {
                (
                    entry.path.clone(),
                    entry.content.clone(),
                    entry.tree.clone(),
                    entry.symbols.clone(),
                )
            })
        };

        let (path, old_content, mut old_tree, old_symbols) = match cached_entry {
            Some(tuple) => tuple,
            None => {
                let path = self
                    .id_to_path
                    .read()
                    .get(&file_id)
                    .cloned()
                    .ok_or_else(|| {
                        anyhow!(
                            "File ID {} not found in incremental runtime",
                            file_id.as_u32()
                        )
                    })?;
                let old_content = self.get_file_content(file_id).ok_or_else(|| {
                    anyhow!(
                        "Failed to re-hydrate evicted file '{}' (ID {}) from disk",
                        path,
                        file_id.as_u32()
                    )
                })?;
                let adapter = self
                    .registry
                    .get_for_path(Path::new(&path))
                    .ok_or_else(|| anyhow!("Unsupported file type for '{}'", path))?;
                let mut parser = TarkikParser::new(adapter)?;
                let parsed = parser.parse(&old_content)?;
                let old_symbols = self.get_file_symbols(file_id).unwrap_or_default();
                (path, old_content, parsed.tree, old_symbols)
            }
        };

        // 1. Compute new source string
        let new_content = edit.apply_to_string(&old_content)?;
        let new_hash = *blake3::hash(new_content.as_bytes()).as_bytes();

        // 2. Single-Pass Incremental Syntax Parse & Declaration Extraction
        let adapter = self
            .registry
            .get_for_path(Path::new(&path))
            .ok_or_else(|| anyhow!("Unsupported file type for '{}'", path))?;

        let mut code_parser = TarkikParser::new(adapter.clone())?;
        let input_edit = edit.to_input_edit();
        old_tree.edit(&input_edit);

        let parsed_file = code_parser.parse_incremental(&new_content, Some(&old_tree))?;
        let changed_ranges: Vec<tree_sitter::Range> =
            old_tree.changed_ranges(&parsed_file.tree).collect();
        let new_tree = parsed_file.tree.clone();

        *self.freshness.write() = AnalysisFreshness::SyntaxUpdated;

        // 3. Analyze semantic symbols incrementally, preserving SymbolId identity
        let analyzer = SemanticAnalyzer::new(self.symbol_table.clone(), self.interner.clone());
        let semantic_summary = analyzer.analyze_file_incremental(
            file_id,
            &parsed_file,
            new_content.as_bytes(),
            &old_symbols,
        )?;

        *self.freshness.write() = AnalysisFreshness::SemanticAnalysisPending;

        let mut new_symbols = Vec::with_capacity(semantic_summary.symbols.len());
        for sym_span in &semantic_summary.symbols {
            if let Some(record) = self.symbol_table.get(sym_span.id) {
                new_symbols.push(record);
            }
        }

        // 4. Diff symbols with changed ranges to determine early cutoff
        let symbol_changes =
            diff_symbols_with_ranges(&old_symbols, &new_symbols, &self.interner, &changed_ranges);
        let file_delta = FileDelta {
            file_id,
            changed_ranges,
            symbol_changes,
        };

        // 5. Update Graph based on early-cutoff evaluation
        if file_delta.requires_cross_file_invalidation() {
            let mut graph = self.graph.write();

            // Handle removed symbols: drop nodes and incident edges
            for change in &file_delta.symbol_changes {
                if let (SymbolChangeKind::Removed, Some(ref old_sym)) =
                    (change.change_kind, &change.old_symbol)
                {
                    graph.remove_node(old_sym.id);
                }
            }

            // Ingest new or modified symbols in-place
            for sym in &new_symbols {
                GraphBuilder::ingest_symbol_record(&mut graph, sym);
            }

            // Refresh outgoing edges originating from this file
            for sym in &new_symbols {
                graph.remove_outgoing_edges(sym.id);
            }

            let file_report = ProcessedFileReport {
                relative_path: path.clone(),
                revision: RevisionId::from_blake3(&blake3::Hash::from(new_hash)),
                language: adapter.language(),
                size_bytes: new_content.len() as u64,
                line_count: count_source_lines(&new_content),
                semantic: semantic_summary.clone(),
                imports: parsed_file.imports.clone(),
                oop_relations: Vec::new(),
                syntax_errors_count: parsed_file.syntax_errors.len(),
            };
            GraphBuilder::ingest_file_references(&mut graph, &file_report);
        } else {
            let mut graph = self.graph.write();
            // Early cutoff! Only internal body changed; update node spans in-place without breaking edges
            for change in &file_delta.symbol_changes {
                if let (SymbolChangeKind::BodyModified, Some(ref new_sym)) =
                    (change.change_kind, &change.new_symbol)
                {
                    GraphBuilder::ingest_symbol_record(&mut graph, new_sym);
                }
            }
        }

        // 7. Update file cache and disk metadata
        let new_len = new_content.len() as u64;
        let disk_path = self.root_path.join(&path);
        let mtime_nanos = std::fs::metadata(&disk_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos());
        self.file_meta.write().insert(
            file_id,
            FileDiskMeta {
                path: path.clone(),
                mtime_nanos,
                byte_len: new_len,
                hash: new_hash,
            },
        );

        let new_cached = CachedFile {
            path,
            content: Arc::from(new_content),
            hash: new_hash,
            tree: new_tree,
            symbols: new_symbols,
            references: semantic_summary.references,
            revision: self.global_revision.fetch_add(1, Ordering::Relaxed) + 1,
        };

        self.files.write().insert(file_id, new_cached);
        *self.freshness.write() = AnalysisFreshness::Complete;

        Ok(file_delta)
    }

    /// Synchronizes a full file text change (e.g. from editor save or filesystem event).
    pub fn apply_file_content(&self, relative_path: &str, new_content: &str) -> Result<FileDelta> {
        let normalized = relative_path.replace('\\', "/");
        let maybe_file_id = self.get_file_id(&normalized);

        match maybe_file_id {
            Some(file_id) => {
                let old_content = self
                    .get_file_content(file_id)
                    .unwrap_or_else(|| Arc::from(""));

                // Synthesize a full document replacement edit
                let edit = DocumentEdit::from_replacement(
                    &old_content,
                    0,
                    old_content.len(),
                    new_content,
                )?;
                self.apply_edit(file_id, edit)
            }
            None => {
                let file_id = self.index_file(&normalized, new_content)?;
                Ok(FileDelta {
                    file_id,
                    changed_ranges: Vec::new(),
                    symbol_changes: Vec::new(),
                })
            }
        }
    }

    /// Removes a file and completely purges its nodes and edges in $O(K)$ time.
    pub fn remove_file(&self, file_id: FileId) -> Result<Vec<SymbolId>> {
        *self.freshness.write() = AnalysisFreshness::Pending;

        self.files.write().remove(file_id);
        self.file_meta.write().remove(&file_id);
        if let Some(path) = self.id_to_path.write().remove(&file_id) {
            self.path_to_id.write().remove(&path);
        }

        self.symbol_table.remove_file(file_id);
        let removed_symbols = self.graph.write().remove_file(file_id);

        self.global_revision.fetch_add(1, Ordering::Relaxed);
        *self.freshness.write() = AnalysisFreshness::Complete;

        Ok(removed_symbols)
    }

    /// Allocates or retrieves an existing `FileId` for a relative path.
    fn allocate_file_id(&self, normalized_path: &str) -> FileId {
        let mut path_to_id = self.path_to_id.write();
        if let Some(&id) = path_to_id.get(normalized_path) {
            return id;
        }

        let id = FileId::new(self.file_id_counter.fetch_add(1, Ordering::Relaxed));
        path_to_id.insert(normalized_path.to_string(), id);
        self.id_to_path
            .write()
            .insert(id, normalized_path.to_string());
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cached_file_lru_cap_64_and_cold_disk_read() {
        let dir = tempfile::tempdir().unwrap();
        let rt = IncrementalRuntime::new(dir.path());

        // Index 70 files on disk; LRU must cap resident CachedFile count at 64.
        for i in 0..70 {
            let rel = format!("src/f{i}.py");
            let full = dir.path().join(&rel);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            let content = format!("def fn_{i}():\n    return {i} # café ¿\n");
            std::fs::write(&full, &content).unwrap();
            rt.index_file(&rel, &content).unwrap();
        }

        assert_eq!(rt.cached_file_count(), MAX_CACHED_FILES);

        // File 0 was evicted from the 64-file LRU, but cold disk read with (mtime, len) succeeds
        let f0 = rt.get_file_id("src/f0.py").unwrap();
        let c0 = rt
            .get_file_content(f0)
            .expect("cold disk read should succeed");
        assert!(c0.contains("fn_0"));

        // If the file on disk is modified, (mtime, len) check rejects stale cold read
        let full0 = dir.path().join("src/f0.py");
        std::fs::write(&full0, "def fn_0():\n    return 999999\n").unwrap();
        assert!(read_cold_source_slice(&full0, None, c0.len() as u64, 0, 10).is_err());
    }

    #[test]
    fn test_apply_edit_on_evicted_file_rehydrates_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let rt = IncrementalRuntime::new(dir.path());

        for i in 0..70 {
            let rel = format!("src/f{i}.py");
            let full = dir.path().join(&rel);
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            let content = format!("def fn_{i}():\n    return {i}\n");
            std::fs::write(&full, &content).unwrap();
            rt.index_file(&rel, &content).unwrap();
        }

        // File 0 was evicted from the 64-file LRU; editing it must re-hydrate from disk.
        let delta = rt
            .apply_file_content("src/f0.py", "def fn_0_renamed():\n    return 42\n")
            .expect("apply_file_content on evicted file should succeed");
        assert_eq!(rt.cached_file_count(), MAX_CACHED_FILES);
        let f0 = rt.get_file_id("src/f0.py").unwrap();
        assert_eq!(delta.file_id, f0);
        let syms = rt.get_file_symbols(f0).unwrap();
        assert!(syms
            .iter()
            .any(|s| { rt.interner().resolve_cow(s.name).as_deref() == Some("fn_0_renamed") }));
    }

    #[test]
    fn test_memchr_and_utf8_char_boundary_guards() {
        let text = "line0\n¿hola?\ncafé_fn()\nline3";
        // Slice landing inside multi-byte '¿' (bytes 6..8) and 'é' must not panic
        let sliced = safe_utf8_slice(text, 7, 17);
        assert!(std::str::from_utf8(sliced.as_bytes()).is_ok());
        assert!(sliced.starts_with('¿'));

        let window = extract_line_window_memchr(text, 14, 0);
        assert!(window.contains("café_fn"));
    }
}
