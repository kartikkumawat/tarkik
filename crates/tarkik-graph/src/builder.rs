//! Graph builder bridging Phase 3 semantic analysis artifacts to the Phase 4 `TarkikGraph`.
//!
//! Complies with Phase 4 architecture (`TASK-023`, `TASK-024`):
//! - Transforms authoritative symbol records into `GraphNode` entities.
//! - Maps resolved cross-file and intra-file references into directed `GraphEdge`s.
//! - Resolves caller-callee scopes via spatial span containment.
//! - Enforces Principle 5: unresolved references are not fabricated into false edges.

use tarkik_core::{RelationshipKind, RevisionId, Span, SymbolId};
use tarkik_semantic::{
    ProcessedFileReport, Reference, ReferenceKind, SemanticIngestionSummary, SymbolRecord,
    SymbolSpan, SymbolTable,
};

use crate::edge::GraphEdge;
use crate::graph::TarkikGraph;
use crate::node::GraphNode;

/// Constructs a fully populated `TarkikGraph` from Phase 3 semantic analysis artifacts.
pub struct GraphBuilder;

impl GraphBuilder {
    /// Builds a unified `TarkikGraph` from a `SemanticIngestionSummary` and the repository `SymbolTable`.
    pub fn build(summary: &SemanticIngestionSummary, symbol_table: &SymbolTable) -> TarkikGraph {
        let mut graph = TarkikGraph::with_capacity(
            summary.total_symbols_indexed,
            summary.confirmed_references + summary.inferred_references,
        );

        // Stage 1: Ingest all authoritative symbol records as GraphNodes without allocating a temporary Vec
        symbol_table.for_each_record(|record| {
            Self::ingest_symbol_record(&mut graph, record);
        });

        // Stage 2: Ingest resolved references as directed GraphEdges
        for file_report in &summary.files {
            Self::ingest_file_references(&mut graph, file_report);
        }

        graph
    }

    /// Ingests a single authoritative `SymbolRecord` as a `GraphNode` into an existing `TarkikGraph`.
    pub fn ingest_symbol_record(graph: &mut TarkikGraph, record: &SymbolRecord) {
        let mut node = GraphNode::new(
            record.id,
            record.name,
            record.qualified_name,
            record.kind,
            record.visibility,
            record.file_id,
            record.span,
            record.confidence,
            record.is_async,
        );

        if let Some(ref sig) = record.signature {
            node = node.with_signature(sig.clone());
        }
        if let Some(ref doc) = record.docstring {
            node = node.with_docstring(doc.clone());
        }

        graph.add_node(node);
    }

    /// Ingests resolved references from a `ProcessedFileReport` as directed `GraphEdge`s into an existing `TarkikGraph`.
    pub fn ingest_file_references(graph: &mut TarkikGraph, file_report: &ProcessedFileReport) {
        Self::ingest_references_slice(
            graph,
            &file_report.revision,
            &file_report.semantic.symbols,
            &file_report.semantic.references,
        );
    }

    /// Ingests resolved references directly from symbols and references slices as directed `GraphEdge`s into an existing `TarkikGraph`.
    pub fn ingest_references_slice(
        graph: &mut TarkikGraph,
        revision: &RevisionId,
        symbols: &[SymbolSpan],
        references: &[Reference],
    ) {
        Self::for_each_resolved_edge(
            revision,
            symbols,
            references,
            |caller_id, target_id, edge| {
                let _ = graph.add_edge(caller_id, target_id, edge);
            },
        );
    }

    /// Extracts `(caller_id, target_id, GraphEdge)` tuples for a slice of symbols and references
    /// without constructing a full `TarkikGraph`.
    pub fn extract_edges_slice(
        revision: &RevisionId,
        symbols: &[SymbolSpan],
        references: &[Reference],
    ) -> Vec<(SymbolId, SymbolId, GraphEdge)> {
        let mut out = Vec::new();
        Self::for_each_resolved_edge(
            revision,
            symbols,
            references,
            |caller_id, target_id, edge| {
                out.push((caller_id, target_id, edge));
            },
        );
        out
    }

    fn for_each_resolved_edge<F>(
        revision: &RevisionId,
        symbols: &[SymbolSpan],
        references: &[Reference],
        mut emit: F,
    ) where
        F: FnMut(SymbolId, SymbolId, GraphEdge),
    {
        for reference in references {
            // Principle 5: Unknown stays unknown. Skip unresolved references with no target.
            let Some(target_id) = reference.resolved_symbol else {
                continue;
            };

            // Identify innermost caller symbol whose span encloses this reference
            if let Some(caller_id) = find_innermost_enclosing_symbol(symbols, reference.span) {
                let relationship = match reference.kind {
                    ReferenceKind::Call => RelationshipKind::Calls,
                    ReferenceKind::Import => RelationshipKind::Imports,
                    ReferenceKind::Inheritance => RelationshipKind::Inherits,
                    ReferenceKind::TypeUsage => RelationshipKind::DependsOn,
                    ReferenceKind::VariableAccess => RelationshipKind::ReadsFrom,
                };

                let edge = GraphEdge::new(relationship, reference.confidence)
                    .with_call_site(reference.span)
                    .with_revision(revision.clone());

                emit(caller_id, target_id, edge);
            }
        }
    }
}

/// Identifies the innermost symbol whose byte span completely contains `target_span`.
///
/// Uses $O(\log N)$ binary search partitioning followed by reverse candidate pruning
/// to locate the innermost enclosing declaration without scanning entire symbol lists.
fn find_innermost_enclosing_symbol(symbols: &[SymbolSpan], target_span: Span) -> Option<SymbolId> {
    let target_start = target_span.start.byte_offset;
    let target_end = target_span.end.byte_offset;

    // Prune symbols that start after the target reference span
    let partition_idx = symbols.partition_point(|s| s.span.start.byte_offset <= target_start);
    if partition_idx == 0 {
        return None;
    }

    let mut best_match: Option<(SymbolId, usize)> = None;

    // Scan backwards from partition point (closest enclosing declarations checked first)
    for sym in symbols[..partition_idx].iter().rev() {
        let sym_start = sym.span.start.byte_offset;
        let sym_end = sym.span.end.byte_offset;

        // Check if sym.span encloses target_span
        if sym_end >= target_end {
            let span_len = sym_end.saturating_sub(sym_start);
            match best_match {
                None => best_match = Some((sym.id, span_len)),
                Some((_, best_len)) => {
                    // Innermost declaration has the smallest enclosing span length
                    if span_len < best_len {
                        best_match = Some((sym.id, span_len));
                    }
                }
            }
        }
    }

    best_match.map(|(id, _)| id)
}
