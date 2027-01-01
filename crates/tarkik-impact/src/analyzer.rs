//! Core Change Impact Analysis and Blast Radius calculation engine.

use std::collections::{HashMap, HashSet};
use tarkik_core::StringInterner;
use tarkik_core::{Confidence, FileId, SymbolId, Visibility};
use tarkik_graph::{detect_recursion, TarkikGraph};
use tarkik_semantic::{ProcessedFileReport, SymbolRecord, SymbolTable};

use crate::error::{ImpactError, ImpactResult};
use crate::test_linkage::{
    detect_framework, format_batch_command, format_run_command, is_test_symbol,
};
use crate::types::{
    AffectedTest, DownstreamFile, FileImpactReport, ImpactReport, ImpactSeverity, ImpactedCaller,
    RuntimeCoverageLink, TestSliceConfidence,
};

/// High-performance Change Impact and Blast Radius Analyzer.
pub struct ImpactAnalyzer<'a> {
    graph: &'a TarkikGraph,
    symbol_table: &'a SymbolTable,
    interner: &'a StringInterner,
    file_map: HashMap<FileId, String>,
    path_map: HashMap<String, FileId>,
    test_symbols: HashSet<SymbolId>,
    cycles: &'a [Vec<SymbolId>],
}

impl<'a> ImpactAnalyzer<'a> {
    /// Initializes an `ImpactAnalyzer` indexing files and caching test declarations.
    pub fn new(
        graph: &'a TarkikGraph,
        symbol_table: &'a SymbolTable,
        interner: &'a StringInterner,
        files: &'a [ProcessedFileReport],
        cycles: &'a [Vec<SymbolId>],
    ) -> Self {
        let mut file_map = HashMap::with_capacity(files.len());
        let mut path_map = HashMap::with_capacity(files.len());

        for f in files {
            let norm_path = f.relative_path.replace('\\', "/");
            file_map.insert(f.semantic.file_id, norm_path.clone());
            path_map.insert(norm_path, f.semantic.file_id);
        }

        // Pre-scan symbol table to index all test functions
        let mut test_symbols = HashSet::new();
        symbol_table.for_each_record(|rec| {
            let name = interner.resolve(rec.name).unwrap_or_default();
            let file_path = file_map
                .get(&rec.file_id)
                .map(|s| s.as_str())
                .unwrap_or_default();

            if is_test_symbol(
                &name,
                file_path,
                rec.signature.as_deref(),
                rec.docstring.as_deref(),
            ) {
                test_symbols.insert(rec.id);
            }
        });

        Self {
            graph,
            symbol_table,
            interner,
            file_map,
            path_map,
            test_symbols,
            cycles,
        }
    }

    /// Evaluates the complete change impact and blast radius for a specific symbol by ID.
    pub fn analyze_symbol(
        &self,
        symbol_id: SymbolId,
        max_depth: usize,
    ) -> ImpactResult<ImpactReport> {
        let depth = max_depth.clamp(1, 100);

        let target_record = self
            .symbol_table
            .get(symbol_id)
            .ok_or_else(|| ImpactError::SymbolNotFound(format!("Symbol ID {}", symbol_id)))?;

        let target_name = self
            .interner
            .resolve(target_record.name)
            .unwrap_or_default()
            .to_string();
        let target_qname = self
            .interner
            .resolve(target_record.qualified_name)
            .unwrap_or_default()
            .to_string();
        let target_file = self
            .file_map
            .get(&target_record.file_id)
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        let target_kind = target_record.kind;
        let target_visibility = target_record.visibility;

        // Traverse reverse call graph (callers of this symbol)
        let caller_hops = self.graph.get_callers_recursive(symbol_id, depth);

        let mut direct_callers = Vec::with_capacity(caller_hops.len().min(16));
        let mut transitive_callers = Vec::with_capacity(caller_hops.len());
        let mut affected_tests = Vec::new();
        let mut downstream_counts: HashMap<FileId, usize> = HashMap::new();
        let mut overall_confidence = Confidence::Confirmed;

        let mut seen_callers = HashSet::with_capacity(caller_hops.len());
        let mut seen_tests = HashSet::with_capacity(caller_hops.len().min(16));

        for hop in caller_hops {
            if !seen_callers.insert(hop.symbol_id) {
                continue;
            }

            if hop.confidence.score() < overall_confidence.score() {
                overall_confidence = hop.confidence;
            }

            if let Some(caller_rec) = self.symbol_table.get(hop.symbol_id) {
                let c_name = self
                    .interner
                    .resolve(caller_rec.name)
                    .unwrap_or_default()
                    .to_string();
                let c_qname = self
                    .interner
                    .resolve(caller_rec.qualified_name)
                    .unwrap_or_default()
                    .to_string();
                let c_file = self
                    .file_map
                    .get(&caller_rec.file_id)
                    .cloned()
                    .unwrap_or_default();

                let is_test = self.test_symbols.contains(&hop.symbol_id)
                    || is_test_symbol(
                        &c_name,
                        &c_file,
                        caller_rec.signature.as_deref(),
                        caller_rec.docstring.as_deref(),
                    );

                let caller = ImpactedCaller {
                    symbol_id: hop.symbol_id,
                    name: c_name.clone(),
                    qualified_name: c_qname,
                    file_path: c_file.clone(),
                    depth: hop.depth,
                    confidence: hop.confidence,
                    relationship: hop.relationship,
                    is_test,
                    visibility: caller_rec.visibility,
                };

                if hop.depth == 1 {
                    direct_callers.push(caller);
                } else {
                    transitive_callers.push(caller);
                }

                if caller_rec.file_id != target_record.file_id {
                    *downstream_counts.entry(caller_rec.file_id).or_insert(0) += 1;
                }

                if is_test && seen_tests.insert(hop.symbol_id) {
                    let framework = detect_framework(&c_file);
                    let run_cmd = format_run_command(&framework, &c_file, &c_name);
                    affected_tests.push(AffectedTest {
                        symbol_id: hop.symbol_id,
                        test_name: c_name,
                        file_path: c_file,
                        framework,
                        run_command: run_cmd,
                        hop_distance: hop.depth,
                        confidence: hop.confidence,
                    });
                }
            }
        }

        // Build downstream files list from lightweight FileIds
        let mut downstream_files: Vec<DownstreamFile> = downstream_counts
            .into_iter()
            .filter_map(|(fid, count)| {
                self.file_map.get(&fid).map(|path| {
                    let is_test_file = path.contains("tests/")
                        || path.ends_with("_test.rs")
                        || path.ends_with("_test.py");
                    DownstreamFile {
                        file_path: path.clone(),
                        impacted_symbols_count: count,
                        is_test_file,
                    }
                })
            })
            .collect();
        downstream_files.sort_by_key(|f| std::cmp::Reverse(f.impacted_symbols_count));

        // Check recursion and cyclic dependencies
        let has_cycles = self.cycles.iter().any(|cycle| cycle.contains(&symbol_id))
            || detect_recursion(self.graph, symbol_id);

        // Determine Impact Severity
        let is_public = target_visibility == Visibility::Public;
        let is_entrypoint = target_file.ends_with("lib.rs")
            || target_file.ends_with("main.rs")
            || target_file.ends_with("__init__.py");

        let severity = if is_public && (!downstream_files.is_empty() || is_entrypoint) {
            ImpactSeverity::Breaking
        } else if downstream_files.is_empty() {
            ImpactSeverity::Local
        } else {
            ImpactSeverity::Subsystem
        };

        // Compute Risk Score (0.0 to 100.0)
        let base_score = match severity {
            ImpactSeverity::Local => 10.0,
            ImpactSeverity::Subsystem => 35.0,
            ImpactSeverity::Breaking => 60.0,
        };

        let total_callers = direct_callers.len() + transitive_callers.len();
        let caller_score = (total_callers as f64 * 2.5).min(20.0);
        let file_score = (downstream_files.len() as f64 * 4.0).min(15.0);
        let cycle_score = if has_cycles { 10.0 } else { 0.0 };

        // Test mitigation: tests reduce uncertainty; lack of tests increases risk
        let test_mod = if affected_tests.is_empty() {
            15.0
        } else {
            -(affected_tests.len() as f64 * 3.0).min(20.0)
        };

        let risk_score =
            (base_score + caller_score + file_score + cycle_score + test_mod).clamp(0.0, 100.0);

        let recommended_test_command = format_batch_command(&affected_tests);

        // Generate summary
        let test_summary = if affected_tests.is_empty() {
            "Warning: No linked test cases exercise this code path directly or transitively."
                .to_string()
        } else {
            format!(
                "Linked to {} test(s). Recommended test runner: {}",
                affected_tests.len(),
                recommended_test_command.as_deref().unwrap_or("none")
            )
        };

        let summary = format!(
            "Symbol '{}' in '{}' has {} impact (risk score: {:.1}). {} direct caller(s), {} transitive caller(s) across {} dependent file(s). {}",
            target_name,
            target_file,
            severity,
            risk_score,
            direct_callers.len(),
            transitive_callers.len(),
            downstream_files.len(),
            test_summary
        );

        let mut suggested_edit_locations: Vec<crate::types::SuggestedEditLocation> = Vec::new();
        let target_span = self
            .symbol_table
            .get(symbol_id)
            .map(|r| r.span)
            .filter(|s| s.start.line > 0)
            .or_else(|| {
                self.graph
                    .get_node(symbol_id)
                    .map(|n| n.span)
                    .filter(|s| s.start.line > 0)
            });
        if let Some(span) = target_span {
            suggested_edit_locations.push(crate::types::SuggestedEditLocation {
                file_path: target_file.clone(),
                start_line: span.start.line,
                end_line: span.end.line.max(span.start.line),
                symbol_name: target_qname.clone(),
                reason: "target_definition".to_string(),
                confidence: Confidence::Confirmed,
                snippet: None,
            });
        }
        let mut caller_locs: Vec<crate::types::SuggestedEditLocation> = direct_callers
            .iter()
            .filter(|c| c.confidence != Confidence::Unresolved)
            .filter_map(|c| {
                let span = self
                    .symbol_table
                    .get(c.symbol_id)
                    .map(|r| r.span)
                    .filter(|s| s.start.line > 0)
                    .or_else(|| {
                        self.graph
                            .get_node(c.symbol_id)
                            .map(|n| n.span)
                            .filter(|s| s.start.line > 0)
                    })?;
                Some(crate::types::SuggestedEditLocation {
                    file_path: c.file_path.clone(),
                    start_line: span.start.line,
                    end_line: span.end.line.max(span.start.line),
                    symbol_name: c.qualified_name.clone(),
                    reason: "caller_definition".to_string(),
                    confidence: c.confidence,
                    snippet: None,
                })
            })
            .collect();
        caller_locs.sort_by(|a, b| {
            a.file_path
                .cmp(&b.file_path)
                .then(a.start_line.cmp(&b.start_line))
                .then(a.symbol_name.cmp(&b.symbol_name))
        });
        caller_locs.truncate(10usize.saturating_sub(suggested_edit_locations.len()));
        suggested_edit_locations.extend(caller_locs);

        let safe_edit_pattern = Some(match (severity, has_cycles) {
            (ImpactSeverity::Breaking, true) => format!(
                "Breaking API inside a dependency cycle with {} direct caller(s): keep the signature backwards-compatible and break/verify the cycle before changing behavior.",
                direct_callers.len()
            ),
            (ImpactSeverity::Breaking, false) => format!(
                "Breaking {} API with {} direct caller(s): preserve the existing signature or update all direct callers in lockstep before removing/renaming parameters.",
                target_visibility.as_str(),
                direct_callers.len()
            ),
            (ImpactSeverity::Subsystem, _) => format!(
                "Subsystem impact with {} direct caller(s): update callers within the module/crate together and run the recommended tests.",
                direct_callers.len()
            ),
            (ImpactSeverity::Local, _) => {
                "Local impact confined to this file: modify in place and re-run targeted unit tests."
                    .to_string()
            }
        });

        Ok(ImpactReport {
            target_symbol_id: Some(symbol_id),
            target_name,
            target_qualified_name: target_qname,
            target_file,
            target_kind,
            target_visibility,
            severity,
            risk_score,
            direct_callers,
            transitive_callers,
            affected_tests,
            downstream_files,
            recommended_test_command,
            has_cycles,
            confidence: overall_confidence,
            test_confidence: TestSliceConfidence::StaticOnlyPartial,
            runtime_trace_links: Vec::new(),
            suggested_edit_locations,
            safe_edit_pattern,
            summary,
        })
    }

    /// Evaluates impact by symbol name (qualified name or simple name query).
    pub fn analyze_symbol_by_name(
        &self,
        query: &str,
        max_depth: usize,
    ) -> ImpactResult<ImpactReport> {
        let trimmed = query.trim();

        // 1. Try exact qualified name
        let mut candidates: Vec<SymbolRecord> = Vec::new();
        self.symbol_table.for_each_record(|rec| {
            let qname = self
                .interner
                .resolve(rec.qualified_name)
                .unwrap_or_default();
            if qname.as_ref() == trimmed {
                candidates.push(rec.clone());
            }
        });

        // 2. Try exact simple name
        if candidates.is_empty() {
            self.symbol_table.for_each_record(|rec| {
                let name = self.interner.resolve(rec.name).unwrap_or_default();
                if name.as_ref() == trimmed {
                    candidates.push(rec.clone());
                }
            });
        }

        // 3. Try substring match
        if candidates.is_empty() {
            let lower = trimmed.to_lowercase();
            self.symbol_table.for_each_record(|rec| {
                let name = self
                    .interner
                    .resolve(rec.name)
                    .unwrap_or_default()
                    .to_lowercase();
                if name.contains(&lower) {
                    candidates.push(rec.clone());
                }
            });
        }

        if candidates.is_empty() {
            return Err(ImpactError::SymbolNotFound(trimmed.to_string()));
        }

        // Choose candidate with most callers or first
        let best_candidate = candidates
            .into_iter()
            .max_by_key(|rec| self.graph.get_callers(rec.id).len())
            .unwrap();

        self.analyze_symbol(best_candidate.id, max_depth)
    }

    /// Evaluates impact across all symbols declared in a file.
    pub fn analyze_file(
        &self,
        file_path: &str,
        max_depth: usize,
    ) -> ImpactResult<FileImpactReport> {
        let norm_path = file_path.replace('\\', "/");

        let file_id = self
            .path_map
            .get(&norm_path)
            .copied()
            .or_else(|| {
                self.file_map.iter().find_map(|(id, p)| {
                    if p == &norm_path || p.ends_with(&norm_path) {
                        Some(*id)
                    } else {
                        None
                    }
                })
            })
            .ok_or_else(|| ImpactError::FileNotFound(file_path.to_string()))?;

        let symbols_in_file = self.symbol_table.find_in_file(file_id);
        self.analyze_modified_symbols(&symbols_in_file, max_depth, &norm_path)
    }

    /// Evaluates the aggregated change impact of a specific list of modified symbols.
    pub fn analyze_modified_symbols(
        &self,
        modified: &[SymbolId],
        max_depth: usize,
        reference_path: &str,
    ) -> ImpactResult<FileImpactReport> {
        if modified.is_empty() {
            return Ok(FileImpactReport {
                file_path: reference_path.to_string(),
                symbols_analyzed: 0,
                severity: ImpactSeverity::Local,
                risk_score: 0.0,
                all_callers: Vec::new(),
                affected_tests: Vec::new(),
                downstream_files: Vec::new(),
                recommended_test_command: None,
                symbol_reports: Vec::new(),
                test_confidence: TestSliceConfidence::StaticOnlyPartial,
                runtime_trace_links: Vec::new(),
                summary: format!(
                    "File '{}' has 0 modified symbols to analyze.",
                    reference_path
                ),
            });
        }

        let mut reports = Vec::with_capacity(modified.len());
        for &sym_id in modified {
            if let Ok(report) = self.analyze_symbol(sym_id, max_depth) {
                reports.push(report);
            }
        }

        // Aggregate callers deduplicated by symbol_id (keeping lowest depth)
        let mut caller_map: HashMap<SymbolId, ImpactedCaller> = HashMap::new();
        for r in &reports {
            for c in r.direct_callers.iter().chain(r.transitive_callers.iter()) {
                match caller_map.get_mut(&c.symbol_id) {
                    Some(existing) => {
                        if c.depth < existing.depth {
                            existing.depth = c.depth;
                        }
                    }
                    None => {
                        caller_map.insert(c.symbol_id, c.clone());
                    }
                }
            }
        }
        let mut all_callers: Vec<ImpactedCaller> = caller_map.into_values().collect();
        all_callers.sort_by_key(|c| c.depth);

        // Aggregate affected tests deduplicated by symbol_id
        let mut test_map: HashMap<SymbolId, AffectedTest> = HashMap::new();
        for r in &reports {
            for t in &r.affected_tests {
                match test_map.get_mut(&t.symbol_id) {
                    Some(existing) => {
                        if t.hop_distance < existing.hop_distance {
                            existing.hop_distance = t.hop_distance;
                        }
                    }
                    None => {
                        test_map.insert(t.symbol_id, t.clone());
                    }
                }
            }
        }
        let mut affected_tests: Vec<AffectedTest> = test_map.into_values().collect();
        affected_tests.sort_by_key(|t| t.hop_distance);

        // Aggregate downstream files using string slices to avoid cloning during aggregation
        let mut file_counts: HashMap<&str, usize> = HashMap::new();
        for c in &all_callers {
            if !c.file_path.is_empty() && c.file_path != reference_path {
                *file_counts.entry(c.file_path.as_str()).or_insert(0) += 1;
            }
        }
        let mut downstream_files: Vec<DownstreamFile> = file_counts
            .into_iter()
            .map(|(path, count)| {
                let is_test_file = path.contains("tests/")
                    || path.ends_with("_test.rs")
                    || path.ends_with("_test.py");
                DownstreamFile {
                    file_path: path.to_string(),
                    impacted_symbols_count: count,
                    is_test_file,
                }
            })
            .collect();
        downstream_files.sort_by_key(|f| std::cmp::Reverse(f.impacted_symbols_count));

        // Max severity across all analyzed symbols
        let max_severity = reports
            .iter()
            .map(|r| r.severity)
            .max()
            .unwrap_or(ImpactSeverity::Local);

        let max_risk = reports
            .iter()
            .map(|r| r.risk_score)
            .fold(0.0f64, |acc, x| acc.max(x));

        let recommended_test_command = format_batch_command(&affected_tests);

        let summary = format!(
            "File '{}': {} symbol(s) analyzed. Maximum severity: {}, Peak risk score: {:.1}. {} total caller(s), {} affected test(s) across {} dependent file(s). Recommended test command: {}",
            reference_path,
            reports.len(),
            max_severity,
            max_risk,
            all_callers.len(),
            affected_tests.len(),
            downstream_files.len(),
            recommended_test_command.as_deref().unwrap_or("none")
        );

        Ok(FileImpactReport {
            file_path: reference_path.to_string(),
            symbols_analyzed: reports.len(),
            severity: max_severity,
            risk_score: max_risk,
            all_callers,
            affected_tests,
            downstream_files,
            recommended_test_command,
            symbol_reports: reports,
            test_confidence: TestSliceConfidence::StaticOnlyPartial,
            runtime_trace_links: Vec::new(),
            summary,
        })
    }

    /// Attaches persisted LCOV `runtime_coverage` trace links to an [`ImpactReport`],
    /// upgrading `test_confidence` to [`TestSliceConfidence::TraceBacked`] when any link
    /// matches `target_file` / target symbols.
    pub fn apply_runtime_coverage(report: &mut ImpactReport, links: &[RuntimeCoverageLink]) {
        let target_norm = report.target_file.replace('\\', "/");
        let matched: Vec<RuntimeCoverageLink> = links
            .iter()
            .filter(|l| {
                l.rel_path == target_norm
                    && (l.symbol_name == report.target_name
                        || l.symbol_name == report.target_qualified_name)
            })
            .cloned()
            .collect();
        if !matched.is_empty() {
            report.test_confidence = TestSliceConfidence::TraceBacked;
            report.runtime_trace_links = matched;
        }
    }

    /// Attaches persisted LCOV `runtime_coverage` trace links to a [`FileImpactReport`],
    /// upgrading `test_confidence` to [`TestSliceConfidence::TraceBacked`] when any link
    /// matches `file_path` or its child symbol reports.
    pub fn apply_runtime_coverage_file(
        report: &mut FileImpactReport,
        links: &[RuntimeCoverageLink],
    ) {
        let file_norm = report.file_path.replace('\\', "/");
        for sym_rep in &mut report.symbol_reports {
            Self::apply_runtime_coverage(sym_rep, links);
        }
        let matched: Vec<RuntimeCoverageLink> = links
            .iter()
            .filter(|l| l.rel_path == file_norm)
            .cloned()
            .collect();
        if !matched.is_empty() {
            report.test_confidence = TestSliceConfidence::TraceBacked;
            report.runtime_trace_links = matched;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Position, Span, SymbolKind};
    use tarkik_graph::GraphNode;

    #[test]
    fn test_apply_runtime_coverage_upgrades_confidence_to_trace_backed() {
        let interner = StringInterner::new();
        let sym_table = SymbolTable::new();
        let mut graph = TarkikGraph::new();
        let s_id = SymbolId::new(1);
        let f_id = FileId::new(1);
        let s_name = interner.intern("verify_jwt");
        sym_table.insert(tarkik_semantic::SymbolRecord {
            id: s_id,
            name: s_name,
            qualified_name: s_name,
            kind: SymbolKind::Function,
            visibility: Visibility::Public,
            file_id: f_id,
            scope_id: tarkik_semantic::ScopeId::new(0),
            span: Span::new(Position::new(1, 1, 0), Position::new(10, 1, 10)),
            confidence: Confidence::Confirmed,
            is_async: false,
            signature: Some("pub fn verify_jwt()".to_string()),
            docstring: None,
        });
        graph.add_node(GraphNode::new(
            s_id,
            s_name,
            s_name,
            SymbolKind::Function,
            Visibility::Public,
            f_id,
            Span::new(Position::new(1, 1, 0), Position::new(10, 1, 10)),
            Confidence::Confirmed,
            false,
        ));
        let files = [ProcessedFileReport {
            relative_path: "src/auth.rs".to_string(),
            revision: tarkik_core::RevisionId::new("r1"),
            language: tarkik_language::SupportedLanguage::Rust,
            line_count: 10,
            size_bytes: 100,
            semantic: tarkik_semantic::SemanticFileSummary {
                file_id: f_id,
                scope_tree: tarkik_semantic::ScopeTree::new(Span::default()),
                symbols: Vec::new(),
                references: Vec::new(),
                confirmed_references: 0,
                inferred_references: 0,
                unresolved_references: 0,
                external_references: 0,
            },
            imports: Vec::new(),
            oop_relations: Vec::new(),
            syntax_errors_count: 0,
        }];

        let analyzer = ImpactAnalyzer::new(&graph, &sym_table, &interner, &files, &[]);
        let mut rep = analyzer.analyze_symbol(s_id, 2).unwrap();
        assert_eq!(rep.test_confidence, TestSliceConfidence::StaticOnlyPartial);

        let links = vec![RuntimeCoverageLink {
            test_id: "integration_auth::test_login".to_string(),
            rel_path: "src/auth.rs".to_string(),
            symbol_name: "verify_jwt".to_string(),
            hit_count: 4,
        }];
        ImpactAnalyzer::apply_runtime_coverage(&mut rep, &links);
        assert_eq!(rep.test_confidence, TestSliceConfidence::TraceBacked);
        assert_eq!(rep.runtime_trace_links.len(), 1);
    }
}
