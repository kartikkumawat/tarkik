//! Progressive 5-tier context bundle assembler.
//!
//! Complies with Phase 8 & Section 13 requirements:
//! - Multi-level context assembly (Level 1 Project -> Level 2 Module -> Level 3 Symbol
//!   -> Level 4 Relationships -> Level 5 Evidence).
//! - Strict adherence to token budget boundaries (`max_tokens`).
//! - Truncation diagnostics and actionable context expansion suggestions.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tarkik_core::StringInterner;
use tarkik_graph::TarkikGraph;
use tarkik_semantic::SymbolTable;

use crate::ranking::ContextRanker;
use crate::search_index::{SearchIndex, SearchResult};
use crate::token_budget::{BudgetReport, TokenBudget, TokenBudgetEngine};

/// Level 1: High-level repository structural overview.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Level1Overview {
    /// Total files in the analyzed repository.
    pub total_files: usize,
    /// Total symbols declared in the repository.
    pub total_symbols: usize,
    /// Primary programming languages detected.
    pub languages: Vec<String>,
    /// Compact overview summary prose.
    pub summary: String,
}

/// Level 2: Module and enclosing source file context.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Level2FileContext {
    /// 32-bit File ID.
    pub file_id: u32,
    /// Relative file path.
    pub path: String,
    /// Primary language of the file.
    pub language: String,
    /// Number of declared symbols in this file.
    pub symbol_count: usize,
    /// Total line count.
    pub line_count: usize,
}

/// Level 3: Declaration metadata, signature, and documentation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Level3SymbolContext {
    /// 64-bit Symbol ID.
    pub symbol_id: u64,
    /// Identifier name.
    pub name: String,
    /// Fully qualified hierarchical name.
    pub qualified_name: String,
    /// Symbol kind (e.g. `Function`, `Method`, `Class`).
    pub kind: String,
    /// Source file path.
    pub file_path: String,
    /// Declaration signature.
    pub signature: Option<String>,
    /// Extracted docstring or comment.
    pub docstring: Option<String>,
    /// Static analysis confidence level (`CONFIRMED`, `INFERRED`, `UNRESOLVED`).
    pub confidence: String,
    /// Multi-signal ranking score.
    pub relevance_score: f32,
}

/// Level 4: Directed call-graph relationship hop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Level4CallContext {
    /// Caller symbol ID.
    pub caller_id: u64,
    /// Caller symbol name.
    pub caller_name: String,
    /// Callee symbol ID.
    pub callee_id: u64,
    /// Callee symbol name.
    pub callee_name: String,
    /// Directed relationship kind (`CALLS`, `IMPORTS`, `DEPENDS_ON`).
    pub relationship: String,
    /// Analysis confidence.
    pub confidence: String,
    /// Call-site line or byte offset span if available.
    pub call_site: Option<String>,
}

/// Level 5: Concrete source code evidence excerpt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Level5EvidenceContext {
    /// Associated Symbol ID.
    pub symbol_id: u64,
    /// Relative file path.
    pub file_path: String,
    /// Starting 1-indexed line number.
    pub start_line: usize,
    /// Ending 1-indexed line number.
    pub end_line: usize,
    /// Source code excerpt snippet.
    pub snippet: String,
}

/// A structured, token-budgeted progressive context bundle ready for AI pair-programming.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContextBundle {
    /// User query or task instruction.
    pub query: String,
    /// Level 1 Project Overview.
    pub level1_overview: Option<Level1Overview>,
    /// Level 2 Module / File Contexts.
    pub level2_files: Vec<Level2FileContext>,
    /// Level 3 Top-Ranked Declarations.
    pub level3_symbols: Vec<Level3SymbolContext>,
    /// Level 4 Directed Call Graph Subgraph.
    pub level4_relationships: Vec<Level4CallContext>,
    /// Level 5 Source Code Excerpts.
    pub level5_evidence: Vec<Level5EvidenceContext>,
    /// Structured token budget consumption report.
    pub budget_report: BudgetReport,
    /// Follow-up expansion suggestions for truncated or adjacent symbols.
    pub expansion_suggestions: Vec<String>,
    /// Stable key of the first unreturned Level 3 symbol when pagination is truncated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_item_key: Option<String>,
}

/// Revision- and query-bound pagination cursor for `build_context`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextCursor {
    /// Canonical repository identity digest (hex).
    pub repo_id: String,
    /// Repository revision digest (hex) at cursor issuance.
    pub revision_hash: String,
    /// Digest (hex) of query and all ordering-affecting parameters.
    pub query_hash: String,
    /// Context tier where continuation starts (currently `3` for ranked symbols).
    pub tier: u8,
    /// Stable key of the first unreturned item (never a raw array offset).
    pub next_item_key: String,
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hex_to_bytes(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("Malformed cursor: odd hex length".to_string());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    for chunk in hex.as_bytes().as_chunks::<2>().0 {
        let s = std::str::from_utf8(chunk)
            .map_err(|_| "Malformed cursor: non-ASCII hex".to_string())?;
        let byte = u8::from_str_radix(s, 16)
            .map_err(|_| "Malformed cursor: invalid hex digit".to_string())?;
        out.push(byte);
    }
    Ok(out)
}

/// Encodes a [`ContextCursor`] authenticated with a per-server keyed BLAKE3 MAC.
pub fn encode_signed_cursor(cursor: &ContextCursor, secret: &[u8; 32]) -> String {
    let payload = serde_json::to_vec(cursor).unwrap_or_default();
    let tag = blake3::keyed_hash(secret, &payload);
    format!("{}.{}", bytes_to_hex(&payload), tag.to_hex())
}

/// Verifies the keyed BLAKE3 MAC in constant time and decodes a [`ContextCursor`].
pub fn decode_verified_cursor(token: &str, secret: &[u8; 32]) -> Result<ContextCursor, String> {
    let (payload_hex, tag_hex) = token
        .split_once('.')
        .ok_or_else(|| "Malformed cursor: missing signature separator".to_string())?;
    let payload = hex_to_bytes(payload_hex)?;
    let tag_bytes = hex_to_bytes(tag_hex)?;
    if tag_bytes.len() != 32 {
        return Err("Malformed cursor: invalid signature length".to_string());
    }
    let expected = blake3::keyed_hash(secret, &payload);
    let mut diff = 0u8;
    for (&a, &b) in expected.as_bytes().iter().zip(tag_bytes.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err("Invalid or tampered cursor signature".to_string());
    }
    serde_json::from_slice(&payload).map_err(|e| format!("Malformed cursor payload: {e}"))
}

/// Orchestrates progressive 5-tier context assembly within strict token bounds.
pub struct ContextBundleBuilder {
    query: String,
    max_tokens: usize,
    max_depth: usize,
    start_at_key: Option<String>,
}

impl ContextBundleBuilder {
    /// Initializes a builder with the user query and token limit.
    #[must_use]
    pub fn new(query: &str, max_tokens: usize) -> Self {
        Self {
            query: query.to_string(),
            max_tokens,
            max_depth: 2,
            start_at_key: None,
        }
    }

    /// Sets the maximum call-graph traversal hop depth (default: 2).
    #[must_use]
    pub fn with_max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth.clamp(1, 5);
        self
    }

    /// Begins Level 3 emission at the first candidate matching `key` (inclusive).
    #[must_use]
    pub fn with_start_at_key(mut self, key: Option<String>) -> Self {
        self.start_at_key = key;
        self
    }

    /// Assembles the complete `ContextBundle` by querying the Tantivy search index,
    /// ranking candidate declarations, traversing Petgraph subgraphs, and pulling source lines.
    pub fn build(
        &self,
        search_index: &SearchIndex,
        graph: &TarkikGraph,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
        source_files: &HashMap<String, String>,
    ) -> ContextBundle {
        let hits = search_index.search(&self.query, 25).unwrap_or_default();
        self.build_from_hits(hits, graph, symbol_table, interner, source_files)
    }

    /// Assembles a `ContextBundle` from pre-computed search hits (e.g. SQLite FTS5).
    pub fn build_from_hits(
        &self,
        mut hits: Vec<SearchResult>,
        graph: &TarkikGraph,
        symbol_table: &SymbolTable,
        interner: &StringInterner,
        source_files: &HashMap<String, String>,
    ) -> ContextBundle {
        let mut budget = TokenBudget::new(self.max_tokens);
        let mut expansion_suggestions = Vec::new();

        // 1. Level 1: Project Overview Header (~5% budget)
        let level1_text = format!(
            "Tarkik Project Context | Indexed Symbols: {} | Call Graph Edges: {}",
            symbol_table.len(),
            graph.edge_count()
        );
        let l1_tokens = TokenBudgetEngine::estimate_tokens(&level1_text);

        let level1_overview = if budget.try_consume(1, l1_tokens) {
            Some(Level1Overview {
                total_files: source_files.len(),
                total_symbols: symbol_table.len(),
                languages: vec!["Rust".to_string(), "Python".to_string()],
                summary: level1_text,
            })
        } else {
            None
        };

        // 2. Fallback to symbol table scan if no search hits were supplied
        if hits.is_empty() {
            let query_lower = self.query.to_lowercase();
            symbol_table.for_each_record(|rec| {
                if hits.len() >= 25 {
                    return;
                }
                let name_str = interner.resolve(rec.name).unwrap_or_default();
                let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();
                if name_str.to_lowercase().contains(&query_lower)
                    || qname_str.to_lowercase().contains(&query_lower)
                {
                    let graph_node = graph.get_node(rec.id);
                    hits.push(SearchResult {
                        symbol_id: rec.id,
                        file_id: rec.file_id,
                        name: name_str.to_string(),
                        qualified_name: qname_str.to_string(),
                        kind: rec.kind.as_str().to_string(),
                        file_path: String::new(),
                        docstring: rec
                            .docstring
                            .clone()
                            .or_else(|| graph_node.and_then(|n| n.docstring.clone())),
                        signature: rec
                            .signature
                            .clone()
                            .or_else(|| graph_node.and_then(|n| n.signature.clone())),
                        revision: "HEAD".to_string(),
                        score: 1.0,
                    });
                }
            });
        }

        // 3. Multi-Signal Context Ranking
        let ranked_candidates =
            ContextRanker::rank(&self.query, hits, Some(graph), Some(symbol_table), &[]);

        // 4. Level 3: Top-Ranked Symbols (~35% budget)
        let mut level3_symbols = Vec::new();
        let mut accepted_symbol_ids = Vec::new();
        let mut included_file_paths = HashSet::new();
        let mut next_item_key: Option<String> = None;
        let mut cursor_reached = self.start_at_key.is_none();
        let mut stopped_early = false;

        for candidate in &ranked_candidates {
            if !cursor_reached {
                if self.start_at_key.as_deref() == Some(candidate.qualified_name.as_str()) {
                    cursor_reached = true;
                } else {
                    continue;
                }
            }
            if stopped_early {
                expansion_suggestions.push(format!("symbol:{}", candidate.qualified_name));
                continue;
            }
            let sig_str = candidate.signature.as_deref().unwrap_or("");
            let doc_str = candidate.docstring.as_deref().unwrap_or("");
            let sym_repr = format!(
                "{} {} {} {}",
                candidate.kind, candidate.qualified_name, sig_str, doc_str
            );
            let cost = TokenBudgetEngine::estimate_tokens(&sym_repr);

            if budget.try_consume(3, cost) {
                let conf_str = symbol_table
                    .get(candidate.symbol_id)
                    .map(|r| r.confidence.to_string().to_uppercase())
                    .unwrap_or_else(|| "CONFIRMED".to_string());

                level3_symbols.push(Level3SymbolContext {
                    symbol_id: candidate.symbol_id.as_u64(),
                    name: candidate.name.clone(),
                    qualified_name: candidate.qualified_name.clone(),
                    kind: candidate.kind.clone(),
                    file_path: candidate.file_path.clone(),
                    signature: candidate.signature.clone(),
                    docstring: candidate.docstring.clone(),
                    confidence: conf_str,
                    relevance_score: candidate.composite_score,
                });
                accepted_symbol_ids.push(candidate.symbol_id);
                included_file_paths.insert(candidate.file_path.clone());
            } else {
                if next_item_key.is_none() {
                    next_item_key = Some(candidate.qualified_name.clone());
                }
                stopped_early = true;
                expansion_suggestions.push(format!("symbol:{}", candidate.qualified_name));
            }
        }

        // 5. Level 2: Enclosing File Contexts (~15% budget)
        let mut level2_files = Vec::new();
        for path in &included_file_paths {
            let line_count = source_files
                .get(path)
                .map(|content| content.lines().count())
                .unwrap_or(0);

            let file_repr = format!("File: {} Lines: {}", path, line_count);
            let cost = TokenBudgetEngine::estimate_tokens(&file_repr);

            if budget.try_consume(2, cost) {
                let lang = if path.ends_with(".rs") {
                    "Rust"
                } else if path.ends_with(".py") {
                    "Python"
                } else {
                    "Text"
                };

                level2_files.push(Level2FileContext {
                    file_id: 0,
                    path: path.clone(),
                    language: lang.to_string(),
                    symbol_count: 0,
                    line_count,
                });
            } else {
                expansion_suggestions.push(format!("file:{}", path));
            }
        }

        // 6. Level 4: Call Graph Relationships (~25% budget)
        let mut level4_relationships = Vec::new();
        let mut seen_edges = HashSet::new();

        for &sym_id in &accepted_symbol_ids {
            let callers = graph.get_callers(sym_id);
            let callees = graph.get_callees(sym_id);

            // Ingest callers
            for edge in callers {
                let caller_sym_id = edge.target; // neighbor in reverse adjacency
                let edge_key = (caller_sym_id, sym_id);
                if seen_edges.insert(edge_key) {
                    let caller_name = symbol_table
                        .get(caller_sym_id)
                        .and_then(|r| interner.resolve(r.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("symbol#{}", caller_sym_id.as_u64()));

                    let target_name = symbol_table
                        .get(sym_id)
                        .and_then(|r| interner.resolve(r.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("symbol#{}", sym_id.as_u64()));

                    let edge_repr = format!("{} -> {}", caller_name, target_name);
                    let cost = TokenBudgetEngine::estimate_tokens(&edge_repr);

                    if budget.try_consume(4, cost) {
                        level4_relationships.push(Level4CallContext {
                            caller_id: caller_sym_id.as_u64(),
                            caller_name,
                            callee_id: sym_id.as_u64(),
                            callee_name: target_name,
                            relationship: edge.relationship.as_str().to_string(),
                            confidence: edge.confidence.to_string().to_uppercase(),
                            call_site: None,
                        });
                    } else {
                        budget.mark_truncated();
                    }
                }
            }

            // Ingest callees
            for edge in callees {
                let callee_sym_id = edge.target;
                let edge_key = (sym_id, callee_sym_id);
                if seen_edges.insert(edge_key) {
                    let caller_name = symbol_table
                        .get(sym_id)
                        .and_then(|r| interner.resolve(r.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("symbol#{}", sym_id.as_u64()));

                    let callee_name = symbol_table
                        .get(callee_sym_id)
                        .and_then(|r| interner.resolve(r.name).map(|s| s.to_string()))
                        .unwrap_or_else(|| format!("symbol#{}", callee_sym_id.as_u64()));

                    let edge_repr = format!("{} -> {}", caller_name, callee_name);
                    let cost = TokenBudgetEngine::estimate_tokens(&edge_repr);

                    if budget.try_consume(4, cost) {
                        level4_relationships.push(Level4CallContext {
                            caller_id: sym_id.as_u64(),
                            caller_name,
                            callee_id: callee_sym_id.as_u64(),
                            callee_name,
                            relationship: edge.relationship.as_str().to_string(),
                            confidence: edge.confidence.to_string().to_uppercase(),
                            call_site: None,
                        });
                    } else {
                        budget.mark_truncated();
                    }
                }
            }
        }

        // 7. Level 5: Source Code Evidence Excerpts (~20% budget)
        let mut level5_evidence = Vec::new();

        // Extract excerpts for top primary symbols
        for &sym_id in accepted_symbol_ids.iter().take(3) {
            if let Some(record) = symbol_table.get(sym_id) {
                let span = if record.span.start.line > 0 {
                    record.span
                } else {
                    graph
                        .get_node(sym_id)
                        .filter(|n| n.span.start.line > 0)
                        .map(|n| n.span)
                        .unwrap_or(record.span)
                };
                for path in &included_file_paths {
                    if let Some(content) = source_files.get(path) {
                        let lines: Vec<&str> = content.lines().collect();
                        let start_line = (span.start.line as usize).saturating_sub(1);
                        let end_line = (span.end.line as usize).min(lines.len());

                        if start_line < end_line && end_line <= lines.len() {
                            let snippet = lines[start_line..end_line].join("\n");
                            let cost = TokenBudgetEngine::estimate_tokens(&snippet);

                            if budget.try_consume(5, cost) {
                                level5_evidence.push(Level5EvidenceContext {
                                    symbol_id: sym_id.as_u64(),
                                    file_path: path.clone(),
                                    start_line: span.start.line as usize,
                                    end_line: span.end.line as usize,
                                    snippet,
                                });
                                break;
                            } else {
                                budget.mark_truncated();
                            }
                        }
                    }
                }
            }
        }

        ContextBundle {
            query: self.query.clone(),
            level1_overview,
            level2_files,
            level3_symbols,
            level4_relationships,
            level5_evidence,
            budget_report: budget.generate_report(),
            expansion_suggestions,
            next_item_key,
        }
    }
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn test_signed_cursor_roundtrip_and_tamper_rejection() {
        let secret = [0x42u8; 32];
        let other_secret = [0x43u8; 32];
        let cursor = ContextCursor {
            repo_id: "repo123".to_string(),
            revision_hash: "rev456".to_string(),
            query_hash: "q789".to_string(),
            tier: 3,
            next_item_key: "mod::target_fn".to_string(),
        };

        let token = encode_signed_cursor(&cursor, &secret);
        let decoded = decode_verified_cursor(&token, &secret).expect("valid cursor");
        assert_eq!(decoded, cursor);

        // Wrong server secret rejected
        assert!(decode_verified_cursor(&token, &other_secret).is_err());

        // Tampered payload rejected
        let (payload_hex, tag_hex) = token.split_once('.').unwrap();
        let mut tampered_bytes = hex_to_bytes(payload_hex).unwrap();
        if let Some(pos) = tampered_bytes.iter().position(|&b| b == b'3') {
            tampered_bytes[pos] = b'4';
        }
        let tampered_token = format!("{}.{}", bytes_to_hex(&tampered_bytes), tag_hex);
        assert!(decode_verified_cursor(&tampered_token, &secret).is_err());

        // Malformed tokens rejected
        assert!(decode_verified_cursor("no-dot", &secret).is_err());
        assert!(decode_verified_cursor("aa.bb", &secret).is_err());
    }
}
