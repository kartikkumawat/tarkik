//! Multi-signal context ranking engine.
//!
//! Complies with Phase 8 & Section 13.3 requirements:
//! Evaluates lexical relevance (BM25), exact/prefix name bonuses,
//! Petgraph call-graph topological proximity, in-degree caller centrality,
//! and Principle 5 analysis confidence (`Confirmed`, `Inferred`, `Unresolved`).

use tarkik_core::{Confidence, FileId, SymbolId};
use tarkik_graph::TarkikGraph;
use tarkik_semantic::SymbolTable;

use crate::search_index::SearchResult;

/// A scored symbol candidate produced by the multi-signal ranker.
#[derive(Debug, Clone)]
pub struct RankedCandidate {
    /// 64-bit Symbol ID.
    pub symbol_id: SymbolId,
    /// 32-bit File ID.
    pub file_id: FileId,
    /// Identifier name.
    pub name: String,
    /// Fully qualified hierarchical name.
    pub qualified_name: String,
    /// Symbol kind (e.g. `Function`, `Method`, `Class`).
    pub kind: String,
    /// Relative path to enclosing source file.
    pub file_path: String,
    /// Documentation comment or docstring.
    pub docstring: Option<String>,
    /// Declaration signature.
    pub signature: Option<String>,
    /// Normalized composite ranking score.
    pub composite_score: f32,
    /// Breakdown: Tantivy BM25 score.
    pub bm25_score: f32,
    /// Breakdown: Exact or prefix identifier match bonus.
    pub exact_match_score: f32,
    /// Breakdown: Analysis confidence multiplier.
    pub confidence_score: f32,
    /// Breakdown: Call-graph proximity score.
    pub graph_score: f32,
    /// Shortest BFS hop distance from query seed in call graph (0 if seed itself).
    pub hop_distance: usize,
    /// Total incoming callers in the call graph.
    pub in_degree: usize,
}

/// Multi-signal context ranking engine.
pub struct ContextRanker;

impl ContextRanker {
    /// Ranks search hits using multi-signal scoring:
    /// - Tantivy BM25 relevance ($50\%$)
    /// - Exact and prefix name match bonuses ($20\%$)
    /// - Call-graph topological proximity ($20\%$)
    /// - Centrality and caller in-degree ($10\%$)
    /// - Principle 5 Confidence gating multiplier
    pub fn rank(
        query: &str,
        hits: Vec<SearchResult>,
        graph: Option<&TarkikGraph>,
        symbol_table: Option<&SymbolTable>,
        seed_symbols: &[SymbolId],
    ) -> Vec<RankedCandidate> {
        if hits.is_empty() {
            return Vec::new();
        }

        let max_bm25 = hits.iter().map(|h| h.score).fold(0.001f32, f32::max);
        let query_lower = query.trim().to_lowercase();

        let mut ranked = Vec::with_capacity(hits.len());

        for hit in hits {
            let norm_bm25 = (hit.score / max_bm25).clamp(0.0, 1.0);

            let hit_name_lower = hit.name.to_lowercase();
            let hit_qname_lower = hit.qualified_name.to_lowercase();

            // 1. Exact & Prefix Name Matching Bonus
            let exact_match_score = if hit_name_lower == query_lower {
                1.0
            } else if hit_name_lower.starts_with(&query_lower)
                || query_lower.starts_with(&hit_name_lower)
            {
                0.7
            } else if hit_qname_lower.contains(&query_lower) {
                0.5
            } else {
                0.0
            };

            // 2. Principle 5: Confidence Score Multiplier
            let confidence = symbol_table
                .and_then(|st| st.get(hit.symbol_id))
                .map(|r| r.confidence)
                .unwrap_or(Confidence::Confirmed);

            let confidence_score = match confidence {
                Confidence::Confirmed => 1.0,
                Confidence::Inferred => 0.75,
                Confidence::Unresolved => 0.25,
            };

            // 3. Graph Topological Proximity & Centrality
            let mut hop_distance = 0;
            let mut in_degree = 0;
            let mut graph_score = 0.5;

            if let Some(g) = graph {
                in_degree = g.get_callers(hit.symbol_id).len();

                if !seed_symbols.is_empty() {
                    let mut min_hops = usize::MAX;
                    for &seed in seed_symbols {
                        if seed == hit.symbol_id {
                            min_hops = 0;
                            break;
                        }
                        // Check BFS distance
                        let hops = g.get_callees_recursive(seed, 3);
                        for hop in hops {
                            if hop.symbol_id == hit.symbol_id && hop.depth < min_hops {
                                min_hops = hop.depth;
                            }
                        }
                    }
                    if min_hops != usize::MAX {
                        hop_distance = min_hops;
                        graph_score = 1.0 / (1.0 + min_hops as f32);
                    }
                } else if in_degree > 0 {
                    // Centrality proxy when no explicit seed symbols are provided
                    graph_score = (0.5 + 0.1 * (in_degree as f32).min(5.0)).min(1.0);
                }
            }

            let centrality_score = ((in_degree as f32).ln_1p() * 0.1).clamp(0.0, 0.2);

            // Composite multi-signal formula
            let base_score = norm_bm25 * 0.50
                + exact_match_score * 0.20
                + graph_score * 0.20
                + centrality_score * 0.10;

            let composite_score = base_score * confidence_score;

            ranked.push(RankedCandidate {
                symbol_id: hit.symbol_id,
                file_id: hit.file_id,
                name: hit.name,
                qualified_name: hit.qualified_name,
                kind: hit.kind,
                file_path: hit.file_path,
                docstring: hit.docstring,
                signature: hit.signature,
                composite_score,
                bm25_score: hit.score,
                exact_match_score,
                confidence_score,
                graph_score,
                hop_distance,
                in_degree,
            });
        }

        // Sort descending by composite score
        ranked.sort_by(|a, b| {
            b.composite_score
                .partial_cmp(&a.composite_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        ranked
    }
}
