//! High-performance native Python engine interface wrapping TarkikGraph.
//!
//! Provides thread-safe, lock-synchronized access across Python 3.13+ Free-Threaded (PEP 703) runtimes.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use parking_lot::RwLock;
use pyo3::exceptions::{PyIOError, PyRuntimeError, PyValueError};
use pyo3::prelude::*;

use tarkik_analyzer::{AnalysisReport, OptimizationSuggestion, StaticAnalyzer};
use tarkik_context::{ContextBundleBuilder, SearchDoc, SearchIndex};
use tarkik_core::{ResourceTier, SymbolId};
use tarkik_filesystem::{validate_repo_path, RepositoryScanner};
use tarkik_graph::{detect_cycles, GraphBuilder, TarkikGraph};
use tarkik_impact::ImpactAnalyzer;
use tarkik_incremental::{IncrementalRuntime, SymbolChangeKind};
use tarkik_language::LanguageRegistry;
use tarkik_semantic::{SemanticIngestionSummary, SemanticPipeline};
use tarkik_storage::{SnapshotMetadata, StorageEngine};

use crate::types::{
    PyAffectedTest, PyAnalysisReport, PyBudgetReport, PyCallEdge, PyCallGraph, PyContextBundle,
    PyDownstreamFile, PyEvidenceExcerpt, PyFileContext, PyFileImpactReport, PyImpactReport,
    PyImpactedCaller, PyIncrementalReport, PyOptimizationSuggestion, PyProjectOverview,
    PySourceExcerpt, PySymbolRecord,
};

/// Internal thread-synchronized engine state.
pub struct EngineInner {
    /// Canonical repository root path.
    pub root_path: PathBuf,
    /// Language registry for polyglot language adapters.
    pub registry: Arc<LanguageRegistry>,
    /// Semantic ingestion pipeline.
    pub pipeline: SemanticPipeline,
    /// Overall ingestion report and file summary metrics.
    pub summary: SemanticIngestionSummary,
    /// Petgraph-backed directed call graph.
    pub graph: TarkikGraph,
    /// Strongly connected components representing recursive cycles.
    pub cycles: Vec<Vec<SymbolId>>,
    /// WAL SQLite storage engine.
    pub storage: StorageEngine,
    /// Checkpoint snapshot metadata.
    pub snapshot_meta: SnapshotMetadata,
    /// Tantivy BM25 Full-text and lexical search index.
    pub search_index: Arc<SearchIndex>,
    /// Incremental Salsa/Tree-sitter invalidation runtime.
    pub incremental_runtime: IncrementalRuntime,
}

/// The primary Python interface for Tarkik Engine.
///
/// Fully thread-safe under Python 3.13+ Free-Threaded CPython (PEP 703).
#[pyclass(name = "TarkikEngine", module = "tarkik")]
pub struct PyTarkikEngine {
    inner: Arc<RwLock<EngineInner>>,
}

#[pymethods]
impl PyTarkikEngine {
    /// Ingests a repository root path and initializes the full analysis graph.
    ///
    /// Args:
    ///     repo_root: Absolute or relative directory path to the repository.
    ///     persist_db: Optional path to an on-disk SQLite WAL database.
    #[staticmethod]
    #[pyo3(signature = (repo_root, persist_db=None))]
    pub fn open(py: Python<'_>, repo_root: &str, persist_db: Option<&str>) -> PyResult<Self> {
        let repo_path = PathBuf::from(repo_root);
        let canonical_root = repo_path.canonicalize().map_err(|e| {
            PyIOError::new_err(format!(
                "Failed to canonicalize repository root '{}': {e}",
                repo_root
            ))
        })?;

        let persist_path = persist_db.map(PathBuf::from);

        // Execute initial heavy ingestion releasing the GIL
        let inner = py
            .allow_threads(|| -> anyhow::Result<EngineInner> {
                let registry = Arc::new(LanguageRegistry::new());
                let pipeline = SemanticPipeline::new(Arc::clone(&registry));

                // Phases 1-3: Streaming Ingestion & Semantics
                let summary = pipeline.ingest_repository(&canonical_root)?;

                // Phase 4: Call Graph Construction & Cycles
                let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
                let cycles = detect_cycles(&graph);

                // Phase 5: Storage & History Layer (WAL SQLite + Zstandard)
                let storage = if let Some(ref db_path) = persist_path {
                    StorageEngine::open(db_path)?
                } else {
                    StorageEngine::open_in_memory()?
                };

                let _ = storage.upsert_files_batch(summary.files.iter().map(|f| {
                    (
                        f.semantic.file_id,
                        f.relative_path.as_str(),
                        f.revision.as_str(),
                        f.size_bytes as usize,
                        f.line_count,
                        f.language.as_str(),
                    )
                }));

                let active_paths: Vec<&str> = summary
                    .files
                    .iter()
                    .map(|f| f.relative_path.as_str())
                    .collect();
                let _ = storage.prune_stale_files(&active_paths);

                let _ = storage.sync_symbols(pipeline.symbol_table(), pipeline.interner());
                let _ = storage.sync_graph_edges(&graph, Some("HEAD"));

                let snapshot_meta = storage.save_snapshot("HEAD", &graph)?;
                let _ = storage.enforce_quota();

                // Phase 8: Tantivy BM25 Full-Text Search Indexing
                let tier = ResourceTier::global();
                let search_index = Arc::new(SearchIndex::create_in_ram_with_tier(Some(tier))?);
                let mut docs = Vec::new();
                for f in &summary.files {
                    for sym_span in &f.semantic.symbols {
                        if let Some(record) = pipeline.symbol_table().get(sym_span.id) {
                            let name =
                                pipeline.interner().resolve(record.name).unwrap_or_default();
                            let qname = pipeline
                                .interner()
                                .resolve(record.qualified_name)
                                .unwrap_or_default();
                            let code_tokens = format!(
                                "{} {} {}",
                                name,
                                qname,
                                record.signature.as_deref().unwrap_or("")
                            );
                            docs.push(SearchDoc {
                                symbol_id: record.id,
                                file_id: record.file_id,
                                name: name.to_string(),
                                qualified_name: qname.to_string(),
                                kind: record.kind.as_str().to_string(),
                                file_path: f.relative_path.clone(),
                                docstring: record.docstring.clone(),
                                signature: record.signature.clone(),
                                code_tokens: Some(code_tokens),
                                revision: f.revision.as_str().to_string(),
                            });
                        }
                    }
                }
                search_index.index_symbols_batch_fresh(&docs)?;
                search_index.commit()?;

                // Phase 7: Incremental Invalidation Runtime (streamed byte slices, no serial fs::read_to_string)
                let incremental_runtime = IncrementalRuntime::new(&canonical_root);
                let scanner = RepositoryScanner::new();
                let _ = scanner.scan_and_process_streaming_with_arena(
                    &canonical_root,
                    |discovered, bytes, _arena| {
                        if registry.get_for_path(&discovered.absolute_path).is_some() {
                            if let Ok(content) = std::str::from_utf8(bytes) {
                                let _ = incremental_runtime
                                    .index_file(&discovered.relative_path, content);
                            }
                        }
                    },
                );

                Ok(EngineInner {
                    root_path: canonical_root,
                    registry,
                    pipeline,
                    summary,
                    graph,
                    cycles,
                    storage,
                    snapshot_meta,
                    search_index,
                    incremental_runtime,
                })
            })
            .map_err(|e| PyRuntimeError::new_err(format!("Tarkik initialization failed: {e}")))?;

        Ok(Self {
            inner: Arc::new(RwLock::new(inner)),
        })
    }

    /// Retrieves Level 1 project architecture overview and storage savings.
    pub fn get_project_overview(&self, _py: Python<'_>) -> PyResult<PyProjectOverview> {
        let guard = self.inner.read();
        let uncompressed = guard.snapshot_meta.uncompressed_size as f64;
        let compressed = guard.snapshot_meta.compressed_size as f64;
        let ratio = if uncompressed > 0.0 {
            (1.0 - (compressed / uncompressed)) * 100.0
        } else {
            0.0
        };

        Ok(PyProjectOverview {
            root_directory: guard.root_path.display().to_string(),
            total_files_discovered: guard.summary.total_scanned_files,
            source_files_analyzed: guard.summary.source_files_analyzed,
            total_lines_analyzed: guard.summary.total_source_lines,
            total_source_bytes: guard.summary.total_source_bytes,
            total_symbols_indexed: guard.summary.total_symbols_indexed,
            total_scopes_created: guard.summary.total_scopes_created,
            graph_nodes: guard.graph.node_count(),
            graph_edges: guard.graph.edge_count(),
            confirmed_edges: guard.graph.confirmed_edge_count(),
            inferred_edges: guard.graph.inferred_edge_count(),
            recursive_cycles_count: guard.cycles.len(),
            space_savings_percent: ratio,
        })
    }

    /// Searches symbols across the codebase using Tantivy BM25 full-text matching.
    ///
    /// Args:
    ///     query: Search query, identifier, or natural language concept.
    ///     limit: Maximum number of symbol results (default: 20).
    #[pyo3(signature = (query, limit=None))]
    pub fn search_symbols(
        &self,
        py: Python<'_>,
        query: &str,
        limit: Option<usize>,
    ) -> PyResult<Vec<PySymbolRecord>> {
        let max_results = limit.unwrap_or(20).clamp(1, 100);
        let guard = self.inner.read();

        // Release GIL during Tantivy BM25 search
        let results = py.allow_threads(|| {
            let mut hits = guard
                .search_index
                .search(query, max_results)
                .unwrap_or_default();

            // Fallback substring search across symbol table if Tantivy returned 0
            if hits.is_empty() {
                let q_lower = query.to_lowercase();
                guard.pipeline.symbol_table().for_each_record(|rec| {
                    if hits.len() >= max_results {
                        return;
                    }
                    let name = guard
                        .pipeline
                        .interner()
                        .resolve(rec.name)
                        .unwrap_or_default();
                    let qname = guard
                        .pipeline
                        .interner()
                        .resolve(rec.qualified_name)
                        .unwrap_or_default();

                    if name.to_lowercase().contains(&q_lower)
                        || qname.to_lowercase().contains(&q_lower)
                    {
                        hits.push(tarkik_context::SearchResult {
                            symbol_id: rec.id,
                            file_id: rec.file_id,
                            name: name.to_string(),
                            qualified_name: qname.to_string(),
                            kind: rec.kind.as_str().to_string(),
                            file_path: String::new(),
                            docstring: rec.docstring.clone(),
                            signature: rec.signature.clone(),
                            revision: "HEAD".to_string(),
                            score: 1.0,
                        });
                    }
                });
            }

            let mut out = Vec::with_capacity(hits.len());
            for h in hits {
                let record = guard.pipeline.symbol_table().get(h.symbol_id);
                let (start_line, end_line, conf, is_async) = if let Some(r) = record {
                    (
                        r.span.start.line as usize,
                        r.span.end.line as usize,
                        r.confidence.to_string().to_uppercase(),
                        r.is_async,
                    )
                } else {
                    (0, 0, "CONFIRMED".to_string(), false)
                };

                out.push(PySymbolRecord {
                    symbol_id: h.symbol_id.as_u64(),
                    name: h.name,
                    qualified_name: h.qualified_name,
                    kind: h.kind,
                    file_id: h.file_id.as_u32(),
                    file_path: h.file_path,
                    start_line,
                    end_line,
                    signature: h.signature,
                    docstring: h.docstring,
                    confidence: conf,
                    is_async,
                    relevance_score: h.score,
                });
            }
            out
        });

        Ok(results)
    }

    /// Traverses directed callers or callees in the call graph starting from a symbol.
    ///
    /// Args:
    ///     symbol_name: Identifier or qualified name.
    ///     max_depth: Traversal depth (default: 2, max: 5).
    ///     direction: 'callees', 'callers', or 'both' (default: 'callees').
    #[pyo3(signature = (symbol_name, max_depth=None, direction=None))]
    pub fn get_call_graph(
        &self,
        py: Python<'_>,
        symbol_name: &str,
        max_depth: Option<usize>,
        direction: Option<&str>,
    ) -> PyResult<PyCallGraph> {
        let depth = max_depth.unwrap_or(2).clamp(1, 5);
        let dir = direction.unwrap_or("callees").to_lowercase();
        let guard = self.inner.read();

        let interner = guard.pipeline.interner();
        let sym_table = guard.pipeline.symbol_table();

        // Locate symbol ID
        let mut target_sym_id = None;
        for rec in sym_table.all_records() {
            let name = interner.resolve(rec.name).unwrap_or_default();
            let qname = interner.resolve(rec.qualified_name).unwrap_or_default();
            if name.as_ref() == symbol_name || qname.as_ref() == symbol_name {
                target_sym_id = Some(rec.id);
                break;
            }
        }

        let root_id = match target_sym_id {
            Some(id) => id,
            None => {
                return Ok(PyCallGraph {
                    root_symbol: symbol_name.to_string(),
                    edges: Vec::new(),
                    node_names: Vec::new(),
                    has_cycles: false,
                })
            }
        };

        let result = py.allow_threads(|| {
            let mut py_edges = Vec::new();
            let mut node_set = std::collections::HashSet::new();
            node_set.insert(symbol_name.to_string());

            if dir == "callees" || dir == "both" {
                let callees = guard.graph.get_callees_recursive(root_id, depth);
                for hop in callees {
                    let target_name = guard
                        .graph
                        .get_node(hop.symbol_id)
                        .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("sym#{}", hop.symbol_id.as_u64()));

                    node_set.insert(target_name.clone());
                    py_edges.push(PyCallEdge {
                        caller_id: root_id.as_u64(),
                        caller_name: symbol_name.to_string(),
                        callee_id: hop.symbol_id.as_u64(),
                        callee_name: target_name,
                        relationship: format!("{:?}", hop.relationship),
                        confidence: format!("{:?}", hop.confidence).to_uppercase(),
                        depth: hop.depth,
                    });
                }
            }

            if dir == "callers" || dir == "both" {
                let callers = guard.graph.get_callers_recursive(root_id, depth);
                for hop in callers {
                    let caller_name = guard
                        .graph
                        .get_node(hop.symbol_id)
                        .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("sym#{}", hop.symbol_id.as_u64()));

                    node_set.insert(caller_name.clone());
                    py_edges.push(PyCallEdge {
                        caller_id: hop.symbol_id.as_u64(),
                        caller_name,
                        callee_id: root_id.as_u64(),
                        callee_name: symbol_name.to_string(),
                        relationship: format!("{:?}", hop.relationship),
                        confidence: format!("{:?}", hop.confidence).to_uppercase(),
                        depth: hop.depth,
                    });
                }
            }

            let has_cycles = guard.cycles.iter().any(|cycle| cycle.contains(&root_id));

            PyCallGraph {
                root_symbol: symbol_name.to_string(),
                edges: py_edges,
                node_names: node_set.into_iter().collect(),
                has_cycles,
            }
        });

        Ok(result)
    }

    /// Assembles a progressive 5-tier context bundle strictly bounded by a token budget.
    ///
    /// Args:
    ///     query: User query, task prompt, or symbol name.
    ///     max_tokens: Maximum estimated token budget (default: 4000).
    ///     max_depth: Call graph traversal depth (default: 2).
    #[pyo3(signature = (query, max_tokens=None, max_depth=None))]
    pub fn build_context(
        &self,
        py: Python<'_>,
        query: &str,
        max_tokens: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<PyContextBundle> {
        let budget_limit = max_tokens.unwrap_or(4000).clamp(50, 16000);
        let depth = max_depth.unwrap_or(2).clamp(1, 5);
        let guard = self.inner.read();

        let mut source_files = HashMap::new();
        for f in &guard.summary.files {
            let full_p = guard.root_path.join(&f.relative_path);
            if let Ok(content) = fs::read_to_string(&full_p) {
                source_files.insert(f.relative_path.clone(), content);
            }
        }

        let bundle = py.allow_threads(|| {
            let builder = ContextBundleBuilder::new(query, budget_limit).with_max_depth(depth);
            builder.build(
                &guard.search_index,
                &guard.graph,
                guard.pipeline.symbol_table(),
                guard.pipeline.interner(),
                &source_files,
            )
        });

        // Convert ContextBundle to PyContextBundle
        let l3_symbols: Vec<PySymbolRecord> = bundle
            .level3_symbols
            .into_iter()
            .map(|s| PySymbolRecord {
                symbol_id: s.symbol_id,
                name: s.name,
                qualified_name: s.qualified_name,
                kind: s.kind,
                file_id: 0,
                file_path: s.file_path,
                start_line: 0,
                end_line: 0,
                signature: s.signature,
                docstring: s.docstring,
                confidence: s.confidence,
                is_async: false,
                relevance_score: s.relevance_score,
            })
            .collect();

        let l4_relationships: Vec<PyCallEdge> = bundle
            .level4_relationships
            .into_iter()
            .map(|r| PyCallEdge {
                caller_id: r.caller_id,
                caller_name: r.caller_name,
                callee_id: r.callee_id,
                callee_name: r.callee_name,
                relationship: r.relationship,
                confidence: r.confidence,
                depth: 1,
            })
            .collect();

        let l5_evidence: Vec<PyEvidenceExcerpt> = bundle
            .level5_evidence
            .into_iter()
            .map(|e| PyEvidenceExcerpt {
                symbol_id: e.symbol_id,
                file_path: e.file_path,
                start_line: e.start_line,
                end_line: e.end_line,
                snippet: e.snippet,
            })
            .collect();

        let py_budget = PyBudgetReport {
            max_tokens: bundle.budget_report.max_tokens,
            tokens_used: bundle.budget_report.tokens_used,
            tokens_remaining: bundle.budget_report.tokens_remaining,
            is_truncated: bundle.budget_report.is_truncated,
            level1_tokens: bundle.budget_report.level1_tokens,
            level2_tokens: bundle.budget_report.level2_tokens,
            level3_tokens: bundle.budget_report.level3_tokens,
            level4_tokens: bundle.budget_report.level4_tokens,
            level5_tokens: bundle.budget_report.level5_tokens,
        };

        Ok(PyContextBundle {
            query: bundle.query,
            level1_summary: bundle.level1_overview.map(|o| o.summary),
            level2_files: bundle.level2_files.into_iter().map(|f| f.path).collect(),
            level3_symbols: l3_symbols,
            level4_relationships: l4_relationships,
            level5_evidence: l5_evidence,
            budget: py_budget,
            expansion_suggestions: bundle.expansion_suggestions,
        })
    }

    /// Retrieves authoritative source code bounded by line coordinates with path traversal defense.
    #[pyo3(signature = (file_path, start_line=None, end_line=None))]
    pub fn get_source_code(
        &self,
        _py: Python<'_>,
        file_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> PyResult<PySourceExcerpt> {
        let guard = self.inner.read();
        let canonical_target = validate_repo_path(&guard.root_path, Path::new(file_path))
            .map_err(|e| PyValueError::new_err(format!("Path security validation failed: {e}")))?;

        let content = fs::read_to_string(&canonical_target).map_err(|e| {
            PyIOError::new_err(format!(
                "Failed to read file '{}': {e}",
                canonical_target.display()
            ))
        })?;

        let lines: Vec<&str> = content.lines().collect();
        let total = lines.len();

        let s = start_line.unwrap_or(1).clamp(1, total.max(1));
        let e = end_line.unwrap_or(total).clamp(s, total.max(1));

        let slice = if total == 0 {
            String::new()
        } else {
            lines[(s - 1)..e.min(total)].join("\n")
        };

        let hash = blake3::hash(slice.as_bytes()).to_hex().to_string();

        Ok(PySourceExcerpt {
            file_path: file_path.to_string(),
            start_line: s,
            end_line: e,
            source: slice,
            content_hash: hash,
        })
    }

    /// Retrieves Level 2 file context including declared symbols and line counts.
    pub fn get_file_context(&self, _py: Python<'_>, file_path: &str) -> PyResult<PyFileContext> {
        let guard = self.inner.read();
        let norm = file_path.replace('\\', "/");

        let found = guard.summary.files.iter().find(|f| {
            let p = f.relative_path.replace('\\', "/");
            p == norm || p.ends_with(&norm)
        });

        match found {
            Some(f) => {
                let interner = guard.pipeline.interner();
                let sym_table = guard.pipeline.symbol_table();
                let mut symbols = Vec::new();

                for span in &f.semantic.symbols {
                    if let Some(r) = sym_table.get(span.id) {
                        let name = interner.resolve(r.name).unwrap_or_default();
                        let qname = interner.resolve(r.qualified_name).unwrap_or_default();
                        symbols.push(PySymbolRecord {
                            symbol_id: r.id.as_u64(),
                            name: name.to_string(),
                            qualified_name: qname.to_string(),
                            kind: r.kind.as_str().to_string(),
                            file_id: r.file_id.as_u32(),
                            file_path: f.relative_path.clone(),
                            start_line: r.span.start.line as usize,
                            end_line: r.span.end.line as usize,
                            signature: r.signature.clone(),
                            docstring: r.docstring.clone(),
                            confidence: r.confidence.to_string().to_uppercase(),
                            is_async: r.is_async,
                            relevance_score: 1.0,
                        });
                    }
                }

                Ok(PyFileContext {
                    file_path: f.relative_path.clone(),
                    language: f.language.as_str().to_string(),
                    line_count: f.line_count,
                    symbols,
                    syntax_errors: f.syntax_errors_count,
                })
            }
            None => Err(PyValueError::new_err(format!(
                "File '{}' not found in analyzed repository",
                file_path
            ))),
        }
    }

    /// Incrementally updates a file in memory, triggering Tree-sitter dirty parsing,
    /// Salsa early-cutoff invalidation, and Tantivy index updates without a full rescan.
    ///
    /// Args:
    ///     file_path: Relative path to source file.
    ///     new_content: Modified code content.
    pub fn update_file(
        &self,
        py: Python<'_>,
        file_path: &str,
        new_content: &str,
    ) -> PyResult<PyIncrementalReport> {
        let guard = self.inner.write();
        let norm = file_path.replace('\\', "/");

        let file_id = match guard.incremental_runtime.get_file_id(&norm) {
            Some(id) => id,
            None => {
                return Err(PyValueError::new_err(format!(
                    "Cannot update unknown file '{}'",
                    file_path
                )))
            }
        };

        let t0 = Instant::now();

        // Release GIL during incremental analysis and Tantivy index update
        let (added, modified, removed, req_cross) = py
            .allow_threads(|| -> anyhow::Result<_> {
                let file_delta = guard
                    .incremental_runtime
                    .apply_file_content(&norm, new_content)?;
                let req_cross = file_delta.requires_cross_file_invalidation();

                // Update Tantivy BM25 search index for this file in O(1)
                guard.search_index.remove_file_symbols(file_id)?;

                let mut docs = Vec::new();
                for sym_id in guard
                    .incremental_runtime
                    .symbol_table()
                    .find_in_file(file_id)
                {
                    if let Some(sym) = guard.incremental_runtime.symbol_table().get(sym_id) {
                        let name = guard
                            .incremental_runtime
                            .interner()
                            .resolve(sym.name)
                            .unwrap_or_default();
                        let qname = guard
                            .incremental_runtime
                            .interner()
                            .resolve(sym.qualified_name)
                            .unwrap_or_default();
                        let code_tokens = format!(
                            "{} {} {}",
                            name,
                            qname,
                            sym.signature.as_deref().unwrap_or("")
                        );
                        docs.push(SearchDoc {
                            symbol_id: sym.id,
                            file_id: sym.file_id,
                            name: name.to_string(),
                            qualified_name: qname.to_string(),
                            kind: sym.kind.as_str().to_string(),
                            file_path: file_path.to_string(),
                            docstring: sym.docstring.clone(),
                            signature: sym.signature.clone(),
                            code_tokens: Some(code_tokens),
                            revision: "HEAD".to_string(),
                        });
                    }
                }
                guard.search_index.index_symbols_batch(&docs)?;
                guard.search_index.commit()?;

                let mut added = 0;
                let mut modified = 0;
                let mut removed = 0;
                for ch in &file_delta.symbol_changes {
                    match ch.change_kind {
                        SymbolChangeKind::Added => added += 1,
                        SymbolChangeKind::Removed => removed += 1,
                        _ => modified += 1,
                    }
                }

                Ok((added, modified, removed, req_cross))
            })
            .map_err(|e| PyRuntimeError::new_err(format!("Incremental update failed: {e}")))?;

        let elapsed_us = t0.elapsed().as_micros() as u64;

        Ok(PyIncrementalReport {
            file_path: file_path.to_string(),
            symbols_added: added,
            symbols_modified: modified,
            symbols_removed: removed,
            requires_cross_file_invalidation: req_cross,
            elapsed_us,
        })
    }

    /// Evaluates change impact and blast radius for a symbol by name or query.
    #[pyo3(signature = (symbol_name, max_depth = 5))]
    pub fn analyze_impact(
        &self,
        py: Python<'_>,
        symbol_name: &str,
        max_depth: usize,
    ) -> PyResult<PyImpactReport> {
        let inner = Arc::clone(&self.inner);
        let sym = symbol_name.to_string();

        let report = py
            .allow_threads(move || {
                let guard = inner.read();
                let analyzer = ImpactAnalyzer::new(
                    &guard.graph,
                    guard.pipeline.symbol_table(),
                    guard.pipeline.interner(),
                    &guard.summary.files,
                    &guard.cycles,
                );
                analyzer.analyze_symbol_by_name(&sym, max_depth)
            })
            .map_err(|e| PyRuntimeError::new_err(format!("Impact analysis failed: {e}")))?;

        Ok(map_impact_report(report))
    }

    /// Evaluates change impact across all symbols declared in a file.
    #[pyo3(signature = (file_path, max_depth = 5))]
    pub fn analyze_file_impact(
        &self,
        py: Python<'_>,
        file_path: &str,
        max_depth: usize,
    ) -> PyResult<PyFileImpactReport> {
        let inner = Arc::clone(&self.inner);
        let path = file_path.to_string();

        let report = py
            .allow_threads(move || {
                let guard = inner.read();
                let analyzer = ImpactAnalyzer::new(
                    &guard.graph,
                    guard.pipeline.symbol_table(),
                    guard.pipeline.interner(),
                    &guard.summary.files,
                    &guard.cycles,
                );
                analyzer.analyze_file(&path, max_depth)
            })
            .map_err(|e| PyRuntimeError::new_err(format!("File impact analysis failed: {e}")))?;

        Ok(map_file_impact_report(report))
    }

    /// Executes a deep static code and memory audit against the repository or a subfolder.
    ///
    /// Evaluates 12 compiler optimization rules:
    /// - Buffer reuse & loop allocations
    /// - Excessive cloning vs borrowing
    /// - Unnecessary heap boxing
    /// - Bounds check overhead in indexed loops
    /// - Redundant pure accessor expressions
    /// - Pass-by-value vs borrowed slices
    /// - Pointer indirection
    /// - Dynamic vs static dispatch
    /// - Mutex contention
    /// - Memory leaks & resource lifetimes
    /// - Recursive cycles & slow functions
    /// - Monomorphization & inline thresholds
    ///
    /// Args:
    ///     target_path: Optional path relative to repo or absolute. If None, audits full repository.
    #[pyo3(signature = (target_path = None))]
    pub fn audit_code_quality(
        &self,
        py: Python<'_>,
        target_path: Option<&str>,
    ) -> PyResult<PyAnalysisReport> {
        let inner = Arc::clone(&self.inner);
        let target_dir = match target_path {
            Some(p) => {
                let guard = inner.read();
                let path = PathBuf::from(p);
                if path.is_absolute() {
                    path
                } else {
                    guard.root_path.join(path)
                }
            }
            None => {
                let guard = inner.read();
                guard.root_path.clone()
            }
        };

        let report = py
            .allow_threads(move || {
                let analyzer = StaticAnalyzer::new();
                analyzer.analyze_repository(&target_dir)
            })
            .map_err(|e| PyRuntimeError::new_err(format!("Code audit failed: {e}")))?;

        Ok(map_analysis_report(report))
    }
}

fn map_impact_report(report: tarkik_impact::ImpactReport) -> PyImpactReport {
    PyImpactReport {
        target_symbol_id: report.target_symbol_id.map(|s| s.as_u64()),
        target_name: report.target_name,
        target_qualified_name: report.target_qualified_name,
        target_file: report.target_file,
        target_kind: report.target_kind.as_str().to_string(),
        target_visibility: format!("{:?}", report.target_visibility),
        severity: report.severity.as_str().to_string(),
        risk_score: report.risk_score,
        direct_callers: report.direct_callers.into_iter().map(map_caller).collect(),
        transitive_callers: report
            .transitive_callers
            .into_iter()
            .map(map_caller)
            .collect(),
        affected_tests: report.affected_tests.into_iter().map(map_test).collect(),
        downstream_files: report
            .downstream_files
            .into_iter()
            .map(map_downstream)
            .collect(),
        recommended_test_command: report.recommended_test_command,
        has_cycles: report.has_cycles,
        confidence: format!("{:?}", report.confidence),
        summary: report.summary,
    }
}

fn map_caller(c: tarkik_impact::ImpactedCaller) -> PyImpactedCaller {
    PyImpactedCaller {
        symbol_id: c.symbol_id.as_u64(),
        name: c.name,
        qualified_name: c.qualified_name,
        file_path: c.file_path,
        depth: c.depth,
        confidence: format!("{:?}", c.confidence),
        relationship: c.relationship.as_str().to_string(),
        is_test: c.is_test,
        visibility: format!("{:?}", c.visibility),
    }
}

fn map_test(t: tarkik_impact::AffectedTest) -> PyAffectedTest {
    PyAffectedTest {
        symbol_id: t.symbol_id.as_u64(),
        test_name: t.test_name,
        file_path: t.file_path,
        framework: t.framework.as_str().to_string(),
        run_command: t.run_command,
        hop_distance: t.hop_distance,
        confidence: format!("{:?}", t.confidence),
    }
}

fn map_downstream(d: tarkik_impact::DownstreamFile) -> PyDownstreamFile {
    PyDownstreamFile {
        file_path: d.file_path,
        impacted_symbols_count: d.impacted_symbols_count,
        is_test_file: d.is_test_file,
    }
}

fn map_file_impact_report(report: tarkik_impact::FileImpactReport) -> PyFileImpactReport {
    PyFileImpactReport {
        file_path: report.file_path,
        symbols_analyzed: report.symbols_analyzed,
        severity: report.severity.as_str().to_string(),
        risk_score: report.risk_score,
        all_callers: report.all_callers.into_iter().map(map_caller).collect(),
        affected_tests: report.affected_tests.into_iter().map(map_test).collect(),
        downstream_files: report
            .downstream_files
            .into_iter()
            .map(map_downstream)
            .collect(),
        recommended_test_command: report.recommended_test_command,
        symbol_reports: report
            .symbol_reports
            .into_iter()
            .map(map_impact_report)
            .collect(),
        summary: report.summary,
    }
}

fn map_optimization_suggestion(s: OptimizationSuggestion) -> PyOptimizationSuggestion {
    PyOptimizationSuggestion {
        category: s.category.as_str().to_string(),
        rule_id: s.rule_id,
        severity: s.severity.as_str().to_string(),
        file_path: s.file_path,
        start_line: s.start_line,
        start_col: s.start_col,
        end_line: s.end_line,
        end_col: s.end_col,
        enclosing_symbol: s.enclosing_symbol,
        message: s.message,
        recommended_fix: s.recommended_fix,
        confidence: format!("{:?}", s.confidence),
        snippet: s.snippet,
    }
}

fn map_analysis_report(r: AnalysisReport) -> PyAnalysisReport {
    PyAnalysisReport {
        target_path: r.target_path,
        files_analyzed: r.files_analyzed,
        lines_analyzed: r.lines_analyzed,
        elapsed_ms: r.elapsed_ms,
        health_score: r.health_score,
        suggestions: r
            .suggestions
            .into_iter()
            .map(map_optimization_suggestion)
            .collect(),
        category_counts: r.category_counts,
    }
}
