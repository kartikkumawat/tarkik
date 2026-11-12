//! Incremental computation query engine, file cache, and reactive graph updater.

use anyhow::{anyhow, Result};
use parking_lot::RwLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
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
    files: Arc<RwLock<HashMap<FileId, CachedFile>>>,
    path_to_id: Arc<RwLock<HashMap<String, FileId>>>,
    id_to_path: Arc<RwLock<HashMap<FileId, String>>>,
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
            files: Arc::new(RwLock::new(HashMap::new())),
            path_to_id: Arc::new(RwLock::new(HashMap::new())),
            id_to_path: Arc::new(RwLock::new(HashMap::new())),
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

    /// Retrieves cached file content by file ID.
    pub fn get_file_content(&self, file_id: FileId) -> Option<Arc<str>> {
        self.files.read().get(&file_id).map(|f| f.content.clone())
    }

    /// Retrieves cached symbols for a specific file.
    pub fn get_file_symbols(&self, file_id: FileId) -> Option<Vec<SymbolRecord>> {
        self.files.read().get(&file_id).map(|f| f.symbols.clone())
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
            syntax_errors_count: parsed_file.syntax_errors.len(),
        };
        GraphBuilder::ingest_file_references(&mut graph, &file_report);

        drop(graph);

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

        let (path, old_content, mut old_tree, old_symbols) = {
            let files = self.files.read();
            let entry = files.get(&file_id).ok_or_else(|| {
                anyhow!(
                    "File ID {} not found in incremental runtime",
                    file_id.as_u32()
                )
            })?;
            (
                entry.path.clone(),
                entry.content.clone(),
                entry.tree.clone(),
                entry.symbols.clone(),
            )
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

        // 7. Update file cache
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
                    .files
                    .read()
                    .get(&file_id)
                    .map(|f| f.content.clone())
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

        self.files.write().remove(&file_id);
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
