//! Graph builder bridging Phase 3 semantic analysis artifacts to the Phase 4 `TarkikGraph`.
//!
//! Complies with Phase 4 architecture (`TASK-023`, `TASK-024`):
//! - Transforms authoritative symbol records into `GraphNode` entities.
//! - Maps resolved cross-file and intra-file references into directed `GraphEdge`s.
//! - Resolves caller-callee scopes via spatial span containment.
//! - Enforces Principle 5: unresolved references are not fabricated into false edges.

use foldhash::HashSet;
use tarkik_core::{
    FileId, RelationshipKind, RevisionId, Span, StringInterner, SymbolId, SymbolKind,
};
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
    ///
    /// Note: this signature does not have access to [`StringInterner`], so `ProcessedFileReport::oop_relations`
    /// cannot be name-resolved here. Prefer [`Self::build_with_interner`] to include OOP, trait,
    /// interface, and embedding edges.
    pub fn build(summary: &SemanticIngestionSummary, symbol_table: &SymbolTable) -> TarkikGraph {
        Self::build_internal(summary, symbol_table, None)
    }

    /// Builds a unified `TarkikGraph` including both resolved references and resolved
    /// `ProcessedFileReport::oop_relations`, deduplicating OOP edges on
    /// `(source_symbol_id, target_symbol_id, relationship_kind)`.
    pub fn build_with_interner(
        summary: &SemanticIngestionSummary,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) -> TarkikGraph {
        Self::build_internal(summary, symbol_table, Some(interner))
    }

    fn build_internal(
        summary: &SemanticIngestionSummary,
        symbol_table: &SymbolTable,
        interner: Option<&StringInterner>,
    ) -> TarkikGraph {
        let mut graph = TarkikGraph::with_capacity(
            summary.total_symbols_indexed,
            summary.confirmed_references + summary.inferred_references,
        );

        // Stage 1: Ingest all authoritative symbol records as GraphNodes without allocating a temporary Vec
        symbol_table.for_each_record(|record| {
            Self::ingest_symbol_record(&mut graph, record);
        });

        // Stage 2: Ingest resolved references as directed GraphEdges
        if let Some(interner) = interner {
            let mut seen_edges: HashSet<(SymbolId, SymbolId, RelationshipKind)> =
                HashSet::default();
            for file_report in &summary.files {
                Self::for_each_resolved_edge(
                    &file_report.revision,
                    &file_report.semantic.symbols,
                    &file_report.semantic.references,
                    |caller_id, target_id, edge| {
                        seen_edges.insert((caller_id, target_id, edge.relationship));
                        let _ = graph.add_edge(caller_id, target_id, edge);
                    },
                );
            }

            // Stage 3: Ingest resolved OOP/trait/interface/embedding edges, deduplicating
            // against both reference-emitted edges and earlier OOP edges.
            for file_report in &summary.files {
                Self::ingest_file_oop_relations_with_dedup(
                    &mut graph,
                    file_report,
                    symbol_table,
                    interner,
                    &mut seen_edges,
                );
            }
        } else {
            for file_report in &summary.files {
                Self::for_each_resolved_edge(
                    &file_report.revision,
                    &file_report.semantic.symbols,
                    &file_report.semantic.references,
                    |caller_id, target_id, edge| {
                        let _ = graph.add_edge(caller_id, target_id, edge);
                    },
                );
            }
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

    /// Ingests resolved OOP relations from a `ProcessedFileReport` into an existing `TarkikGraph`.
    ///
    /// Resolves `source_type` and `target_type` to unique type symbols (preferring the report's
    /// own `file_id`, skipping missing or ambiguous endpoints). Deduplicates on
    /// `(source_symbol_id, target_symbol_id, relationship_kind)` against edges already present
    /// in `graph`. Returns the number of edges added.
    pub fn ingest_file_oop_relations(
        graph: &mut TarkikGraph,
        file_report: &ProcessedFileReport,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
    ) -> usize {
        let mut added = 0;
        let file_id = file_report.semantic.file_id;
        for rel in &file_report.oop_relations {
            let Some(src_id) =
                resolve_unique_type_symbol(symbol_table, interner, file_id, &rel.source_type)
            else {
                continue;
            };
            let Some(tgt_id) =
                resolve_unique_type_symbol(symbol_table, interner, file_id, &rel.target_type)
            else {
                continue;
            };

            let relationship = rel.kind.to_relationship_kind();
            let already_exists = graph
                .get_callees(src_id)
                .iter()
                .any(|e| e.target == tgt_id && e.relationship == relationship);
            if already_exists {
                continue;
            }

            let line = u32::try_from(rel.line).unwrap_or(u32::MAX);
            let edge = GraphEdge::new(relationship, rel.confidence)
                .with_source_line(line)
                .with_revision(file_report.revision.clone());
            if graph.add_edge(src_id, tgt_id, edge).is_ok() {
                added += 1;
            }
        }
        added
    }

    fn ingest_file_oop_relations_with_dedup(
        graph: &mut TarkikGraph,
        file_report: &ProcessedFileReport,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
        seen_edges: &mut HashSet<(SymbolId, SymbolId, RelationshipKind)>,
    ) {
        let file_id = file_report.semantic.file_id;
        for rel in &file_report.oop_relations {
            let Some(src_id) =
                resolve_unique_type_symbol(symbol_table, interner, file_id, &rel.source_type)
            else {
                continue;
            };
            let Some(tgt_id) =
                resolve_unique_type_symbol(symbol_table, interner, file_id, &rel.target_type)
            else {
                continue;
            };

            let relationship = rel.kind.to_relationship_kind();
            if !seen_edges.insert((src_id, tgt_id, relationship)) {
                continue;
            }

            let line = u32::try_from(rel.line).unwrap_or(u32::MAX);
            let edge = GraphEdge::new(relationship, rel.confidence)
                .with_source_line(line)
                .with_revision(file_report.revision.clone());
            let _ = graph.add_edge(src_id, tgt_id, edge);
        }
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

#[inline]
fn is_type_symbol_kind(kind: SymbolKind) -> bool {
    matches!(
        kind,
        SymbolKind::Struct
            | SymbolKind::Class
            | SymbolKind::Interface
            | SymbolKind::Trait
            | SymbolKind::Enum
            | SymbolKind::TypeAlias
    )
}

/// Resolves `type_name` to a unique type symbol in `symbol_table`.
///
/// Prefers declarations in `preferred_file`. Returns `None` if no valid type symbol exists
/// or if more than one candidate matches (Principle 5: never guess ambiguous endpoints).
fn resolve_unique_type_symbol(
    symbol_table: &SymbolTable,
    interner: &StringInterner,
    preferred_file: FileId,
    type_name: &str,
) -> Option<SymbolId> {
    let name_id = interner.lookup(type_name)?;

    let local_candidates = symbol_table.find_in_file_by_name(preferred_file, name_id);
    let mut local_match: Option<SymbolId> = None;
    let mut local_count = 0usize;
    for sym_id in local_candidates {
        if let Some(hot) = symbol_table.get_hot(sym_id) {
            if is_type_symbol_kind(hot.symbol_kind()) {
                local_match = Some(sym_id);
                local_count += 1;
            }
        }
    }
    if local_count == 1 {
        return local_match;
    }
    if local_count > 1 {
        return None;
    }

    let global_candidates = symbol_table.find_by_name(name_id);
    let mut global_match: Option<SymbolId> = None;
    let mut global_count = 0usize;
    for sym_id in global_candidates {
        if let Some(hot) = symbol_table.get_hot(sym_id) {
            if is_type_symbol_kind(hot.symbol_kind()) {
                global_match = Some(sym_id);
                global_count += 1;
            }
        }
    }
    if global_count == 1 {
        global_match
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tarkik_core::{Confidence, Position, Span, Visibility};
    use tarkik_language::SupportedLanguage;
    use tarkik_semantic::{OopRelation, OopRelationKind, ScopeId, ScopeTree, SemanticFileSummary};

    fn make_type_symbol(
        symbol_table: &SymbolTable,
        interner: &StringInterner,
        file_id: FileId,
        name: &str,
        kind: SymbolKind,
        span: Span,
    ) -> SymbolId {
        let id = symbol_table.next_symbol_id();
        let name_id = interner.intern(name);
        symbol_table.insert(SymbolRecord {
            id,
            name: name_id,
            qualified_name: name_id,
            kind,
            visibility: Visibility::Public,
            file_id,
            scope_id: ScopeId::new(0),
            span,
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: None,
            docstring: None,
        });
        id
    }

    fn make_summary(
        files: Vec<ProcessedFileReport>,
        total_symbols: usize,
    ) -> SemanticIngestionSummary {
        let total_references = files.iter().map(|f| f.semantic.references.len()).sum();
        SemanticIngestionSummary {
            total_scanned_files: files.len(),
            source_files_analyzed: files.len(),
            total_source_lines: 100,
            total_source_bytes: 1024,
            total_symbols_indexed: total_symbols,
            total_scopes_created: files.len(),
            total_references,
            confirmed_references: 0,
            inferred_references: 0,
            unresolved_references: 0,
            external_references: 0,
            total_syntax_errors: 0,
            files,
            scan_duration: Duration::ZERO,
            parse_duration: Duration::ZERO,
            resolution_duration: Duration::ZERO,
            total_duration: Duration::ZERO,
        }
    }

    fn make_file_report(
        path: &str,
        rev_tag: &str,
        file_id: FileId,
        symbols: Vec<SymbolSpan>,
        references: Vec<Reference>,
        oop_relations: Vec<OopRelation>,
    ) -> ProcessedFileReport {
        ProcessedFileReport {
            relative_path: path.to_string(),
            revision: RevisionId::new(rev_tag),
            language: SupportedLanguage::Go,
            size_bytes: 128,
            line_count: 50,
            semantic: SemanticFileSummary {
                file_id,
                scope_tree: ScopeTree::new(Span::new(
                    Position::new(1, 1, 0),
                    Position::new(50, 1, 200),
                )),
                symbols,
                references,
                confirmed_references: 0,
                inferred_references: 0,
                unresolved_references: 0,
                external_references: 0,
            },
            imports: Vec::new(),
            oop_relations,
            syntax_errors_count: 0,
        }
    }

    #[test]
    fn test_oop_missing_target_symbol_emits_no_edge() {
        let symbol_table = SymbolTable::new();
        let interner = StringInterner::new();
        let file_id = FileId::new(1);

        let src_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Service",
            SymbolKind::Struct,
            Span::new(Position::new(1, 1, 0), Position::new(2, 1, 40)),
        );
        let report = make_file_report(
            "service.go",
            "rev-missing",
            file_id,
            vec![SymbolSpan {
                id: src_id,
                span: Span::new(Position::new(1, 1, 0), Position::new(2, 1, 40)),
            }],
            Vec::new(),
            vec![OopRelation {
                source_type: "Service".to_string(),
                target_type: "DoesNotExist".to_string(),
                kind: OopRelationKind::Implements,
                line: 5,
                confidence: Confidence::Inferred,
                receiver_is_pointer: true,
            }],
        );
        let summary = make_summary(vec![report], 1);
        let graph = GraphBuilder::build_with_interner(&summary, &symbol_table, &interner);

        assert_eq!(graph.node_count(), 1);
        assert_eq!(graph.edge_count(), 0);
    }

    #[test]
    fn test_oop_ambiguous_target_symbols_emit_no_edge() {
        let symbol_table = SymbolTable::new();
        let interner = StringInterner::new();
        let file_a = FileId::new(1);
        let file_b = FileId::new(2);
        let file_c = FileId::new(3);

        let src_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_a,
            "Service",
            SymbolKind::Struct,
            Span::new(Position::new(1, 1, 0), Position::new(2, 1, 40)),
        );
        // Two distinct types named `Logger` in other files -> ambiguous for file_a.
        make_type_symbol(
            &symbol_table,
            &interner,
            file_b,
            "Logger",
            SymbolKind::Interface,
            Span::new(Position::new(1, 1, 0), Position::new(2, 1, 30)),
        );
        make_type_symbol(
            &symbol_table,
            &interner,
            file_c,
            "Logger",
            SymbolKind::Interface,
            Span::new(Position::new(1, 1, 0), Position::new(2, 1, 30)),
        );

        let report = make_file_report(
            "service.go",
            "rev-ambig",
            file_a,
            vec![SymbolSpan {
                id: src_id,
                span: Span::new(Position::new(1, 1, 0), Position::new(2, 1, 40)),
            }],
            Vec::new(),
            vec![OopRelation {
                source_type: "Service".to_string(),
                target_type: "Logger".to_string(),
                kind: OopRelationKind::Implements,
                line: 12,
                confidence: Confidence::Inferred,
                receiver_is_pointer: false,
            }],
        );
        let summary = make_summary(vec![report], 3);
        let graph = GraphBuilder::build_with_interner(&summary, &symbol_table, &interner);

        assert_eq!(graph.node_count(), 3);
        assert_eq!(graph.edge_count(), 0);
    }

    #[test]
    fn test_oop_dedup_against_reference_edge_in_csr() {
        let symbol_table = SymbolTable::new();
        let interner = StringInterner::new();
        let file_id = FileId::new(1);

        let sub_span = Span::new(Position::new(1, 1, 0), Position::new(5, 1, 80));
        let base_span = Span::new(Position::new(7, 1, 90), Position::new(9, 1, 120));
        let sub_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Sub",
            SymbolKind::Class,
            sub_span,
        );
        let base_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Base",
            SymbolKind::Class,
            base_span,
        );

        let base_name_id = interner.intern("Base");
        let ref_span = Span::new(Position::new(1, 15, 14), Position::new(1, 19, 18));
        let reference = Reference {
            id: 1,
            name: base_name_id,
            kind: ReferenceKind::Inheritance,
            file_id,
            scope_id: ScopeId::new(0),
            span: ref_span,
            resolved_symbol: Some(base_id),
            confidence: Confidence::Confirmed,
        };

        let report = make_file_report(
            "types.ts",
            "rev-dedup",
            file_id,
            vec![
                SymbolSpan {
                    id: sub_id,
                    span: sub_span,
                },
                SymbolSpan {
                    id: base_id,
                    span: base_span,
                },
            ],
            vec![reference],
            vec![OopRelation {
                source_type: "Sub".to_string(),
                target_type: "Base".to_string(),
                kind: OopRelationKind::Extends,
                line: 1,
                confidence: Confidence::Confirmed,
                receiver_is_pointer: false,
            }],
        );
        let summary = make_summary(vec![report], 2);
        let graph = GraphBuilder::build_with_interner(&summary, &symbol_table, &interner);

        assert_eq!(graph.edge_count(), 1);
        let csr = graph.build_soa_csr();
        let sub_idx = csr.node_idx(sub_id).unwrap();
        let base_idx = csr.node_idx(base_id).unwrap();
        let mut out_edges = Vec::new();
        csr.for_each_outgoing(sub_idx, |nbr, meta| {
            out_edges.push((nbr, meta));
        });
        assert_eq!(out_edges.len(), 1);
        assert_eq!(out_edges[0].0, base_idx);
        assert_eq!(out_edges[0].1.kind(), RelationshipKind::Inherits);
    }

    #[test]
    fn test_oop_all_three_mappings_in_soa_csr_with_revision_and_line() {
        let symbol_table = SymbolTable::new();
        let interner = StringInterner::new();
        let file_id = FileId::new(1);
        let expected_rev = RevisionId::new("rev-all-three");

        let sub_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Service",
            SymbolKind::Struct,
            Span::new(Position::new(1, 1, 0), Position::new(2, 1, 40)),
        );
        let base_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Base",
            SymbolKind::Struct,
            Span::new(Position::new(4, 1, 50), Position::new(5, 1, 80)),
        );
        let logger_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Logger",
            SymbolKind::Interface,
            Span::new(Position::new(7, 1, 90), Position::new(8, 1, 120)),
        );
        let client_id = make_type_symbol(
            &symbol_table,
            &interner,
            file_id,
            "Client",
            SymbolKind::Struct,
            Span::new(Position::new(10, 1, 130), Position::new(11, 1, 160)),
        );

        let report = make_file_report(
            "service.go",
            "rev-all-three",
            file_id,
            Vec::new(),
            Vec::new(),
            vec![
                OopRelation {
                    source_type: "Service".to_string(),
                    target_type: "Base".to_string(),
                    kind: OopRelationKind::Extends,
                    line: 11,
                    confidence: Confidence::Confirmed,
                    receiver_is_pointer: false,
                },
                OopRelation {
                    source_type: "Service".to_string(),
                    target_type: "Logger".to_string(),
                    kind: OopRelationKind::Implements,
                    line: 22,
                    confidence: Confidence::Inferred,
                    receiver_is_pointer: true,
                },
                OopRelation {
                    source_type: "Service".to_string(),
                    target_type: "Client".to_string(),
                    kind: OopRelationKind::Embeds,
                    line: 33,
                    confidence: Confidence::Confirmed,
                    receiver_is_pointer: false,
                },
            ],
        );
        let summary = make_summary(vec![report], 4);
        let graph = GraphBuilder::build_with_interner(&summary, &symbol_table, &interner);

        assert_eq!(graph.edge_count(), 3);
        for (src, tgt, edge) in graph.all_edges() {
            assert_eq!(src, sub_id);
            assert_eq!(edge.revision, Some(expected_rev.clone()));
            assert_eq!(edge.call_site_span, None);
            if tgt == base_id {
                assert_eq!(edge.relationship, RelationshipKind::Inherits);
                assert_eq!(edge.source_line, Some(11));
                assert_eq!(edge.confidence, Confidence::Confirmed);
            } else if tgt == logger_id {
                assert_eq!(edge.relationship, RelationshipKind::Implements);
                assert_eq!(edge.source_line, Some(22));
                assert_eq!(edge.confidence, Confidence::Inferred);
            } else if tgt == client_id {
                assert_eq!(edge.relationship, RelationshipKind::DependsOn);
                assert_eq!(edge.source_line, Some(33));
                assert_eq!(edge.confidence, Confidence::Confirmed);
            } else {
                panic!("unexpected target symbol: {tgt:?}");
            }
        }

        let csr = graph.build_soa_csr();
        let sub_idx = csr.node_idx(sub_id).unwrap();
        let base_idx = csr.node_idx(base_id).unwrap();
        let logger_idx = csr.node_idx(logger_id).unwrap();
        let client_idx = csr.node_idx(client_id).unwrap();

        let mut seen = Vec::new();
        csr.for_each_outgoing(sub_idx, |nbr, meta| {
            seen.push((nbr, meta.kind(), meta.line(), meta.confidence()));
        });
        assert_eq!(seen.len(), 3);
        assert!(seen.contains(&(
            base_idx,
            RelationshipKind::Inherits,
            11,
            Confidence::Confirmed
        )));
        assert!(seen.contains(&(
            logger_idx,
            RelationshipKind::Implements,
            22,
            Confidence::Inferred
        )));
        assert!(seen.contains(&(
            client_idx,
            RelationshipKind::DependsOn,
            33,
            Confidence::Confirmed
        )));
    }
}
