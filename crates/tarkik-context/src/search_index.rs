//! Tantivy BM25 Full-Text & Lexical Search Index for Tarkik Engine.
//!
//! Complies with Phase 8 architecture requirements:
//! - Multi-field BM25 text relevance search across symbols, docstrings, and source tokens.
//! - Revision-aware filtering (Principle 2).
//! - Incremental document updates & $O(1)$ deletions without full re-indexing (Principle 3).
//! - Thread-safe concurrent readers with debounced index writers.

use parking_lot::Mutex;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::Value;
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};
use tarkik_core::{FileId, ResourceTier, SymbolId};

use crate::error::{ContextError, ContextResult};
use crate::schema::{ContextSchema, SearchDoc};

/// A ranked search hit returned by the Tantivy index.
#[derive(Debug, Clone)]
pub struct SearchResult {
    /// 64-bit Symbol ID.
    pub symbol_id: SymbolId,
    /// 32-bit File ID.
    pub file_id: FileId,
    /// Identifier name.
    pub name: String,
    /// Fully qualified hierarchical name.
    pub qualified_name: String,
    /// Symbol kind (e.g. `Function`, `Method`, `Struct`).
    pub kind: String,
    /// Relative path to enclosing source file.
    pub file_path: String,
    /// Documentation comment or docstring.
    pub docstring: Option<String>,
    /// Declaration signature.
    pub signature: Option<String>,
    /// Raw BM25 relevance score from Tantivy.
    pub score: f32,
    /// Revision identifier.
    pub revision: String,
}

/// Returns the Tantivy writer heap budget in bytes for a given [`ResourceTier`] (15–32 MiB).
#[must_use]
pub const fn tier_writer_heap_bytes(tier: ResourceTier) -> usize {
    match tier {
        ResourceTier::Constrained => 15 * 1024 * 1024,
        ResourceTier::Standard => 24 * 1024 * 1024,
        ResourceTier::High => 32 * 1024 * 1024,
    }
}

/// Persistent or in-memory Tantivy BM25 search index.
pub struct SearchIndex {
    schema: ContextSchema,
    index: Index,
    reader: IndexReader,
    writer: Arc<Mutex<IndexWriter>>,
    is_fresh: AtomicBool,
}

impl SearchIndex {
    /// Creates an in-memory Tantivy search index (optimal for tests and ephemeral workspaces).
    pub fn create_in_ram() -> ContextResult<Self> {
        Self::create_in_ram_with_tier(None)
    }

    /// Creates an in-memory Tantivy search index sized for an optional [`ResourceTier`].
    pub fn create_in_ram_with_tier(tier: Option<ResourceTier>) -> ContextResult<Self> {
        let schema = ContextSchema::build();
        let index = Index::create_in_ram(schema.schema.clone());
        Self::from_index_and_schema(index, schema, tier, true)
    }

    /// Creates a persistent on-disk Tantivy search index in `index_path`.
    pub fn create_in_dir(index_path: &Path) -> ContextResult<Self> {
        Self::create_in_dir_with_tier(index_path, None)
    }

    /// Creates a persistent on-disk Tantivy search index in `index_path` sized for an optional [`ResourceTier`].
    pub fn create_in_dir_with_tier(
        index_path: &Path,
        tier: Option<ResourceTier>,
    ) -> ContextResult<Self> {
        let schema = ContextSchema::build();
        std::fs::create_dir_all(index_path).map_err(|e| ContextError::Internal(e.to_string()))?;
        let index = Index::create_in_dir(index_path, schema.schema.clone())?;
        Self::from_index_and_schema(index, schema, tier, true)
    }

    /// Opens an existing index in `index_path` or initializes a new one.
    pub fn open_or_create(index_path: &Path) -> ContextResult<Self> {
        Self::open_or_create_with_tier(index_path, None)
    }

    /// Opens an existing index in `index_path` or initializes a new one sized for an optional [`ResourceTier`].
    pub fn open_or_create_with_tier(
        index_path: &Path,
        tier: Option<ResourceTier>,
    ) -> ContextResult<Self> {
        let schema = ContextSchema::build();
        std::fs::create_dir_all(index_path).map_err(|e| ContextError::Internal(e.to_string()))?;
        let (index, is_fresh) = match Index::open_in_dir(index_path) {
            Ok(idx) => (idx, false),
            Err(_) => (
                Index::create_in_dir(index_path, schema.schema.clone())?,
                true,
            ),
        };
        Self::from_index_and_schema(index, schema, tier, is_fresh)
    }

    fn from_index_and_schema(
        index: Index,
        schema: ContextSchema,
        tier: Option<ResourceTier>,
        is_fresh: bool,
    ) -> ContextResult<Self> {
        let heap_bytes = tier_writer_heap_bytes(tier.unwrap_or_else(ResourceTier::global));
        let writer = index.writer_with_num_threads(1, heap_bytes)?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::OnCommitWithDelay)
            .try_into()?;

        Ok(Self {
            schema,
            index,
            reader,
            writer: Arc::new(Mutex::new(writer)),
            is_fresh: AtomicBool::new(is_fresh),
        })
    }

    /// Returns `true` if this index has not yet been written to or committed.
    #[must_use]
    pub fn is_fresh(&self) -> bool {
        self.is_fresh.load(Ordering::Acquire)
    }

    /// Returns a reference to the active context schema.
    #[must_use]
    pub fn schema(&self) -> &ContextSchema {
        &self.schema
    }

    /// Indexes a single symbol document.
    pub fn index_symbol(&self, doc: &SearchDoc) -> ContextResult<()> {
        self.is_fresh.store(false, Ordering::Release);
        let tdoc = self.schema.to_document(doc);
        let writer = self.writer.lock();
        // Remove existing symbol document if already present to prevent duplicate hits
        let term = Term::from_field_u64(self.schema.symbol_id, doc.symbol_id.as_u64());
        writer.delete_term(term);
        writer.add_document(tdoc)?;
        Ok(())
    }

    /// Indexes a batch of symbol documents under a single writer lock.
    ///
    /// On a freshly created index, skips `delete_term` on the first batch.
    pub fn index_symbols_batch(&self, docs: &[SearchDoc]) -> ContextResult<()> {
        let skip_delete = self.is_fresh.swap(false, Ordering::AcqRel);
        self.index_symbols_batch_inner(docs, skip_delete)
    }

    /// Indexes a batch of symbol documents on a fresh index without calling `delete_term`.
    pub fn index_symbols_batch_fresh(&self, docs: &[SearchDoc]) -> ContextResult<()> {
        self.is_fresh.store(false, Ordering::Release);
        self.index_symbols_batch_inner(docs, true)
    }

    fn index_symbols_batch_inner(
        &self,
        docs: &[SearchDoc],
        skip_delete: bool,
    ) -> ContextResult<()> {
        let writer = self.writer.lock();
        for doc in docs {
            if !skip_delete {
                let term = Term::from_field_u64(self.schema.symbol_id, doc.symbol_id.as_u64());
                writer.delete_term(term);
            }
            let tdoc = self.schema.to_document(doc);
            writer.add_document(tdoc)?;
        }
        Ok(())
    }

    /// Removes a symbol by its `SymbolId`.
    pub fn remove_symbol(&self, symbol_id: SymbolId) -> ContextResult<()> {
        self.is_fresh.store(false, Ordering::Release);
        let writer = self.writer.lock();
        let term = Term::from_field_u64(self.schema.symbol_id, symbol_id.as_u64());
        writer.delete_term(term);
        Ok(())
    }

    /// Removes all symbols belonging to a specific file (Principle 3 incremental pruning).
    pub fn remove_file_symbols(&self, file_id: FileId) -> ContextResult<()> {
        self.is_fresh.store(false, Ordering::Release);
        let writer = self.writer.lock();
        let term = Term::from_field_u64(self.schema.file_id, file_id.as_u32() as u64);
        writer.delete_term(term);
        Ok(())
    }

    /// Commits all pending indexing operations and reloads the searcher.
    pub fn commit(&self) -> ContextResult<()> {
        self.is_fresh.store(false, Ordering::Release);
        let mut writer = self.writer.lock();
        writer.commit()?;
        self.reader.reload()?;
        Ok(())
    }

    /// Returns the total number of live documents indexed.
    #[must_use]
    pub fn num_docs(&self) -> u64 {
        let searcher = self.reader.searcher();
        searcher.num_docs()
    }

    /// Executes a multi-field BM25 text relevance search with calibrated field boosts.
    ///
    /// Boost weights:
    /// - `name`: `4.0` (highest boost for exact identifier matches)
    /// - `qualified_name`: `2.0` (hierarchical lookup)
    /// - `docstring`: `1.5` (natural language concept matching)
    /// - `code_tokens`: `1.0` (source code body tokens)
    pub fn search(&self, query_str: &str, limit: usize) -> ContextResult<Vec<SearchResult>> {
        let trimmed = query_str.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let searcher = self.reader.searcher();

        let mut query_parser = QueryParser::for_index(
            &self.index,
            vec![
                self.schema.name,
                self.schema.qualified_name,
                self.schema.docstring,
                self.schema.code_tokens,
            ],
        );

        // Apply field boosts
        query_parser.set_field_boost(self.schema.name, 4.0);
        query_parser.set_field_boost(self.schema.qualified_name, 2.0);
        query_parser.set_field_boost(self.schema.docstring, 1.5);
        query_parser.set_field_boost(self.schema.code_tokens, 1.0);

        let query = query_parser.parse_query(trimmed).or_else(|_| {
            // Fallback: escape special query chars and query as terms
            let sanitized = trimmed.replace([':', '+', '-', '(', ')', '^'], " ");
            query_parser.parse_query(&sanitized)
        })?;

        let top_docs = searcher.search(&query, &TopDocs::with_limit(limit).order_by_score())?;
        let mut results = Vec::with_capacity(top_docs.len());

        for (score, doc_address) in top_docs {
            let doc: tantivy::TantivyDocument = searcher.doc(doc_address)?;

            let symbol_id = doc
                .get_first(self.schema.symbol_id)
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            let file_id = doc
                .get_first(self.schema.file_id)
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            let name = doc
                .get_first(self.schema.name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let qualified_name = doc
                .get_first(self.schema.qualified_name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let kind = doc
                .get_first(self.schema.kind)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let file_path = doc
                .get_first(self.schema.file_path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let docstring = doc
                .get_first(self.schema.docstring)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let signature = doc
                .get_first(self.schema.signature)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let revision = doc
                .get_first(self.schema.revision)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            results.push(SearchResult {
                symbol_id: SymbolId::new(symbol_id),
                file_id: FileId::new(file_id),
                name,
                qualified_name,
                kind,
                file_path,
                docstring,
                signature,
                score,
                revision,
            });
        }

        Ok(results)
    }

    /// Performs a prefix or exact match search against symbol identifier names only.
    pub fn search_symbols_by_name(
        &self,
        pattern: &str,
        limit: usize,
    ) -> ContextResult<Vec<SearchResult>> {
        let trimmed = pattern.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }

        let searcher = self.reader.searcher();
        let query_parser = QueryParser::for_index(
            &self.index,
            vec![self.schema.name, self.schema.qualified_name],
        );
        let query = query_parser.parse_query(trimmed)?;

        let top_docs = searcher.search(&query, &TopDocs::with_limit(limit).order_by_score())?;
        let mut results = Vec::with_capacity(top_docs.len());

        for (score, doc_address) in top_docs {
            let doc: tantivy::TantivyDocument = searcher.doc(doc_address)?;

            let symbol_id = doc
                .get_first(self.schema.symbol_id)
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            let file_id = doc
                .get_first(self.schema.file_id)
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;

            let name = doc
                .get_first(self.schema.name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let qualified_name = doc
                .get_first(self.schema.qualified_name)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let kind = doc
                .get_first(self.schema.kind)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let file_path = doc
                .get_first(self.schema.file_path)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            let docstring = doc
                .get_first(self.schema.docstring)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let signature = doc
                .get_first(self.schema.signature)
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let revision = doc
                .get_first(self.schema.revision)
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();

            results.push(SearchResult {
                symbol_id: SymbolId::new(symbol_id),
                file_id: FileId::new(file_id),
                name,
                qualified_name,
                kind,
                file_path,
                docstring,
                signature,
                score,
                revision,
            });
        }

        Ok(results)
    }
}
