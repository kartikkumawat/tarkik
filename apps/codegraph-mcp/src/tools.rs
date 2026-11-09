//! MCP Tool definitions, schema declarations, and execution handlers.

use anyhow::Result;
use regex::RegexBuilder;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

use codegraph_filesystem::validate_repo_path;
use codegraph_graph::TraversalHop;

use crate::query_engine::SearchPredicate;
use crate::state::McpState;
use crate::types::{CallToolResult, ToolDefinition};

/// Returns the declarations of all MCP tools supported by the CodeGraph Engine.
pub fn list_tools() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "get_project_overview".to_string(),
            description: "Retrieve Level 1 project architecture overview, languages, total lines, symbol counts, call graph metrics, and storage checkpoint savings.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "search_symbols".to_string(),
            description: "Search symbols (functions, structs, classes, methods) across the entire codebase supporting substring, regex, boolean OR/AND conditions, and docstring natural language matching.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Symbol name, substring, regex pattern (e.g. 'save_.*snapshot'), or boolean condition ('compress OR snapshot')"
                    },
                    "kind": {
                        "type": "string",
                        "description": "Optional symbol kind filter (e.g. 'function', 'struct', 'class', 'method')"
                    },
                    "is_regex": {
                        "type": "boolean",
                        "description": "Explicitly treat query as regular expression (optional, auto-detected if omitted)"
                    },
                    "search_docstrings": {
                        "type": "boolean",
                        "description": "Whether to search docstrings and signatures in addition to symbol identifiers (default: true)"
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum number of symbols to return (default: 20, max: 100)"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_file_context".to_string(),
            description: "Retrieve Level 2 file structure, line count, language, declared symbols, scope hierarchy, and import dependencies.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Relative path to the source file from the repository root (e.g. 'crates/codegraph-core/src/lib.rs')"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_function_context".to_string(),
            description: "Retrieve Level 3 detailed symbol context including signature, docstring, exact span, confidence, callers, and callees.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "description": "Unqualified or qualified symbol identifier (e.g. 'save_snapshot' or 'StorageEngine::save_snapshot')"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_call_graph".to_string(),
            description: "Retrieve Level 4 directed call graph relationships traversing callers, callees, or bidirectional dependencies up to a maximum depth.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "description": "Starting symbol name for call graph traversal"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["callees", "callers", "both"],
                        "description": "Direction of traversal: 'callees' (outbound calls), 'callers' (inbound invocations), or 'both'"
                    },
                    "max_depth": {
                        "type": "integer",
                        "description": "Maximum traversal depth hops (1 to 5, default: 2)"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_dependencies".to_string(),
            description: "Retrieve outbound dependency relationships for a symbol, including direct function invocations, module dependencies, and references.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "description": "Symbol identifier to inspect for outbound dependencies"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_source_code".to_string(),
            description: "Retrieve Level 5 authoritative source code lines bounded by line coordinates with BLAKE3 cryptographic verification.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "description": "Relative path to source file"
                    },
                    "start_line": {
                        "type": "integer",
                        "description": "1-indexed starting line number (optional)"
                    },
                    "end_line": {
                        "type": "integer",
                        "description": "1-indexed ending line number (optional)"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "get_analysis_status".to_string(),
            description: "Retrieve analysis freshness, current revision hash, reference resolution percentage, syntax health, and execution durations.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "build_context".to_string(),
            description: "Assemble a multi-tier progressive context bundle (Level 1 Project -> Level 2 Module -> Level 3 Symbol -> Level 4 Graph -> Level 5 Evidence) bounded by a token budget.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Target workflow or symbol query (e.g. 'How does snapshot compression work?')"
                    },
                    "max_tokens": {
                        "type": "integer",
                        "description": "Maximum estimated token budget (default: 4000, max: 16000)"
                    },
                    "max_depth": {
                        "type": "integer",
                        "description": "Call graph depth for context retrieval (default: 2, max: 4)"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "grep_source".to_string(),
            description: "Search source files across the repository using regular expressions or text patterns, returning matched lines with coordinates and content.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "description": "Regex pattern or text to search for across repository source files"
                    },
                    "path_filter": {
                        "type": "string",
                        "description": "Optional file path substring or extension filter (e.g. 'crates/codegraph-storage' or '.rs')"
                    },
                    "case_sensitive": {
                        "type": "boolean",
                        "description": "Whether the search should be case-sensitive (default: false)"
                    },
                    "max_matches": {
                        "type": "integer",
                        "description": "Maximum number of matched lines to return (default: 50, max: 200)"
                    }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        },
    ]
}

/// Dispatches an incoming tool call by name.
pub fn call_tool(state: &McpState, name: &str, arguments: &Value) -> Result<CallToolResult> {
    match name {
        "get_project_overview" => handle_project_overview(state, arguments),
        "search_symbols" => handle_search_symbols(state, arguments),
        "get_file_context" => handle_file_context(state, arguments),
        "get_function_context" => handle_function_context(state, arguments),
        "get_call_graph" => handle_call_graph(state, arguments),
        "get_dependencies" => handle_dependencies(state, arguments),
        "get_source_code" => handle_source_code(state, arguments),
        "get_analysis_status" => handle_analysis_status(state, arguments),
        "build_context" => handle_build_context(state, arguments),
        "grep_source" => handle_grep_source(state, arguments),
        other => Ok(CallToolResult::error(format!("Unknown tool: '{other}'"))),
    }
}

fn handle_project_overview(state: &McpState, _args: &Value) -> Result<CallToolResult> {
    let uncompressed_kb = state.snapshot_meta.uncompressed_size as f64 / 1024.0;
    let compressed_kb = state.snapshot_meta.compressed_size as f64 / 1024.0;
    let ratio = state.snapshot_meta.compression_ratio() * 100.0;

    let overview = json!({
        "root_directory": state.root_path.display().to_string(),
        "total_files_discovered": state.summary.total_scanned_files,
        "source_files_analyzed": state.summary.source_files_analyzed,
        "total_lines_analyzed": state.summary.total_source_lines,
        "total_source_bytes": state.summary.total_source_bytes,
        "total_symbols_indexed": state.summary.total_symbols_indexed,
        "total_scopes_created": state.summary.total_scopes_created,
        "graph_nodes": state.graph.node_count(),
        "graph_edges": state.graph.edge_count(),
        "confirmed_edges": state.graph.confirmed_edge_count(),
        "inferred_edges": state.graph.inferred_edge_count(),
        "recursive_cycles_count": state.cycles.len(),
        "storage_checkpoint": {
            "uncompressed_size_kb": format!("{:.2} KB", uncompressed_kb),
            "zstd_compressed_size_kb": format!("{:.2} KB", compressed_kb),
            "space_savings_percent": format!("{:.1}%", 100.0 - ratio),
        }
    });

    Ok(CallToolResult::json(&overview)?)
}

fn handle_search_symbols(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let query_str = args.get("query").and_then(|v| v.as_str()).unwrap_or_default();
    let kind_filter = args.get("kind").and_then(|v| v.as_str()).map(|k| k.to_lowercase());
    let is_regex = args.get("is_regex").and_then(|v| v.as_bool()).unwrap_or(false);
    let search_docstrings = args.get("search_docstrings").and_then(|v| v.as_bool()).unwrap_or(true);
    let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(20).min(100) as usize;

    let predicate = SearchPredicate::parse(query_str, is_regex);
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    let mut scored_matches: Vec<(u32, Value)> = Vec::new();

    for rec in symbol_table.all_records() {
        let kind_str = rec.kind.as_str();
        if let Some(ref k) = kind_filter {
            if !kind_str.to_lowercase().contains(k) {
                continue;
            }
        }

        let name_str = interner.resolve(rec.name).unwrap_or_default();
        let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();

        let name_score = predicate.score_text(&name_str);
        let qname_score = predicate.score_text(&qname_str);

        let mut best_score = name_score.max(qname_score);

        if search_docstrings {
            if let Some(ref doc) = rec.docstring {
                let doc_score = predicate.score_text(doc);
                best_score = best_score.max(doc_score / 2);
            }
            if let Some(ref sig) = rec.signature {
                let sig_score = predicate.score_text(sig);
                best_score = best_score.max((sig_score * 3) / 4);
            }
        }

        if best_score > 0 {
            scored_matches.push((
                best_score,
                json!({
                    "symbol_id": rec.id.as_u64(),
                    "name": &*name_str,
                    "qualified_name": &*qname_str,
                    "kind": kind_str,
                    "visibility": format!("{:?}", rec.visibility),
                    "file_id": rec.file_id.as_u32(),
                    "line": rec.span.start.line,
                    "confidence": format!("{:?}", rec.confidence),
                    "is_async": rec.is_async,
                    "signature": rec.signature,
                    "docstring": rec.docstring,
                    "relevance_score": best_score,
                }),
            ));
        }
    }

    scored_matches.sort_by(|a, b| b.0.cmp(&a.0));

    let total_matches = scored_matches.len();
    let symbols: Vec<Value> = scored_matches
        .into_iter()
        .take(limit)
        .map(|(_, val)| val)
        .collect();

    Ok(CallToolResult::json(&json!({
        "query": query_str,
        "predicate_type": format!("{:?}", predicate),
        "total_matches": total_matches,
        "returned_matches": symbols.len(),
        "symbols": symbols,
    }))?)
}

fn handle_file_context(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let file_path = args.get("file_path").and_then(|v| v.as_str()).unwrap_or_default();
    let normalized = file_path.replace('\\', "/");

    let found = state.summary.files.iter().find(|f| {
        let p = f.relative_path.replace('\\', "/");
        p == normalized || p.ends_with(&normalized)
    });

    match found {
        Some(f) => {
            let interner = state.pipeline.interner();
            let symbols: Vec<Value> = f.semantic.symbols.iter().filter_map(|s| {
                state.pipeline.symbol_table().get(s.id).map(|rec| {
                    json!({
                        "id": rec.id.as_u64(),
                        "name": interner.resolve(rec.name).unwrap_or_default().to_string(),
                        "qualified_name": interner.resolve(rec.qualified_name).unwrap_or_default().to_string(),
                        "kind": rec.kind.as_str(),
                        "span": {
                            "start_line": rec.span.start.line,
                            "end_line": rec.span.end.line,
                        },
                        "signature": rec.signature,
                    })
                })
            }).collect();

            let imports: Vec<String> = f.imports.iter().map(|imp| imp.module_path.clone()).collect();

            Ok(CallToolResult::json(&json!({
                "relative_path": f.relative_path,
                "language": f.language.as_str(),
                "size_bytes": f.size_bytes,
                "line_count": f.line_count,
                "syntax_errors": f.syntax_errors_count,
                "revision_hash": f.revision.as_str(),
                "imports": imports,
                "symbols": symbols,
            }))?)
        }
        None => Ok(CallToolResult::error(format!(
            "File '{}' not found in analyzed repository. Use search_symbols or get_project_overview to check analyzed paths.",
            file_path
        ))),
    }
}

fn handle_function_context(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args.get("symbol_name").and_then(|v| v.as_str()).unwrap_or_default();
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    let mut matches = Vec::new();
    for rec in symbol_table.all_records() {
        let name_str = interner.resolve(rec.name).unwrap_or_default();
        let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();

        if &*name_str == symbol_name || &*qname_str == symbol_name {
            let callers: Vec<Value> = state.graph.get_callers(rec.id).iter().map(|c| {
                let caller_name = state.graph.get_node(c.target)
                    .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("sym#{}", c.target.as_u64()));
                json!({
                    "symbol_id": c.target.as_u64(),
                    "name": caller_name,
                    "relationship": format!("{:?}", c.relationship),
                })
            }).collect();

            let callees: Vec<Value> = state.graph.get_callees(rec.id).iter().map(|c| {
                let callee_name = state.graph.get_node(c.target)
                    .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("sym#{}", c.target.as_u64()));
                json!({
                    "symbol_id": c.target.as_u64(),
                    "name": callee_name,
                    "relationship": format!("{:?}", c.relationship),
                })
            }).collect();

            matches.push(json!({
                "symbol_id": rec.id.as_u64(),
                "name": &*name_str,
                "qualified_name": &*qname_str,
                "kind": rec.kind.as_str(),
                "visibility": format!("{:?}", rec.visibility),
                "file_id": rec.file_id.as_u32(),
                "span": {
                    "start_line": rec.span.start.line,
                    "end_line": rec.span.end.line,
                },
                "confidence": format!("{:?}", rec.confidence),
                "is_async": rec.is_async,
                "signature": rec.signature,
                "docstring": rec.docstring,
                "callers_count": callers.len(),
                "callers": callers,
                "callees_count": callees.len(),
                "callees": callees,
            }));
        }
    }

    if matches.is_empty() {
        Ok(CallToolResult::error(format!(
            "Symbol '{}' not found. Use search_symbols to locate symbol identifiers.",
            symbol_name
        )))
    } else {
        Ok(CallToolResult::json(&json!({
            "symbol_query": symbol_name,
            "results": matches,
        }))?)
    }
}

fn handle_call_graph(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args.get("symbol_name").and_then(|v| v.as_str()).unwrap_or_default();
    let direction = args.get("direction").and_then(|v| v.as_str()).unwrap_or("callees");
    let max_depth = args.get("max_depth").and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 5) as usize;

    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    // Locate initial root symbol
    let root_rec = symbol_table.all_records().into_iter().find(|r| {
        let name_str = interner.resolve(r.name).unwrap_or_default();
        let qname_str = interner.resolve(r.qualified_name).unwrap_or_default();
        &*name_str == symbol_name || &*qname_str == symbol_name
    });

    let root_id = match root_rec {
        Some(r) => r.id,
        None => return Ok(CallToolResult::error(format!("Symbol '{symbol_name}' not found."))),
    };

    let mut hops_data = Vec::new();

    let collect_hops = |hops: Vec<TraversalHop>, dir_label: &str, hops_data: &mut Vec<Value>| {
        for hop in hops {
            let sym_name = state.graph.get_node(hop.symbol_id)
                .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("sym#{}", hop.symbol_id.as_u64()));
            hops_data.push(json!({
                "direction": dir_label,
                "symbol_id": hop.symbol_id.as_u64(),
                "name": sym_name,
                "depth": hop.depth,
                "relationship": format!("{:?}", hop.relationship),
                "confidence": format!("{:?}", hop.confidence),
            }));
        }
    };

    if direction == "callees" || direction == "both" {
        let callee_hops = state.graph.get_callees_recursive(root_id, max_depth);
        collect_hops(callee_hops, "callee", &mut hops_data);
    }

    if direction == "callers" || direction == "both" {
        let caller_hops = state.graph.get_callers_recursive(root_id, max_depth);
        collect_hops(caller_hops, "caller", &mut hops_data);
    }

    Ok(CallToolResult::json(&json!({
        "root_symbol": symbol_name,
        "root_symbol_id": root_id.as_u64(),
        "direction": direction,
        "max_depth": max_depth,
        "total_hops": hops_data.len(),
        "hops": hops_data,
    }))?)
}

fn handle_dependencies(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args.get("symbol_name").and_then(|v| v.as_str()).unwrap_or_default();
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    let root_rec = symbol_table.all_records().into_iter().find(|r| {
        let name_str = interner.resolve(r.name).unwrap_or_default();
        let qname_str = interner.resolve(r.qualified_name).unwrap_or_default();
        &*name_str == symbol_name || &*qname_str == symbol_name
    });

    let root_id = match root_rec {
        Some(r) => r.id,
        None => return Ok(CallToolResult::error(format!("Symbol '{symbol_name}' not found."))),
    };

    let callees = state.graph.get_callees(root_id);
    let mut dependencies = Vec::new();

    for edge in callees {
        let target_node = state.graph.get_node(edge.target);
        let target_name = target_node
            .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
            .unwrap_or_else(|| format!("sym#{}", edge.target.as_u64()));
        let target_kind = target_node.map(|n| n.kind.as_str()).unwrap_or("unknown");

        dependencies.push(json!({
            "target_id": edge.target.as_u64(),
            "target_name": target_name,
            "target_kind": target_kind,
            "relationship": format!("{:?}", edge.relationship),
            "confidence": format!("{:?}", edge.confidence),
        }));
    }

    Ok(CallToolResult::json(&json!({
        "symbol_name": symbol_name,
        "symbol_id": root_id.as_u64(),
        "dependencies_count": dependencies.len(),
        "dependencies": dependencies,
    }))?)
}

fn handle_source_code(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let file_path = args.get("file_path").and_then(|v| v.as_str()).unwrap_or_default();
    let start_line = args.get("start_line").and_then(|v| v.as_u64()).map(|l| l as usize);
    let end_line = args.get("end_line").and_then(|v| v.as_u64()).map(|l| l as usize);

    // Validate path defense against traversal
    let canonical = match validate_repo_path(&state.root_path, Path::new(file_path)) {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::error(format!("Invalid path: {e}"))),
    };

    if !canonical.is_file() {
        return Ok(CallToolResult::error(format!("File '{}' does not exist.", file_path)));
    }

    let content = match std::fs::read_to_string(&canonical) {
        Ok(c) => c,
        Err(e) => return Ok(CallToolResult::error(format!("Failed to read file: {e}"))),
    };

    let hash = blake3::hash(content.as_bytes()).to_hex().to_string();
    let all_lines: Vec<&str> = content.lines().collect();
    let total_lines = all_lines.len();

    let start = start_line.unwrap_or(1).clamp(1, total_lines.max(1));
    let end = end_line.unwrap_or(total_lines).clamp(start, total_lines);

    let selected_lines: Vec<&str> = if total_lines == 0 {
        Vec::new()
    } else {
        all_lines[start - 1..end].to_vec()
    };

    let formatted_code: String = selected_lines
        .iter()
        .enumerate()
        .map(|(idx, line)| format!("{:4} | {}", start + idx, line))
        .collect::<Vec<_>>()
        .join("\n");

    Ok(CallToolResult::json(&json!({
        "file_path": file_path,
        "content_hash": hash,
        "start_line": start,
        "end_line": end,
        "total_file_lines": total_lines,
        "source": formatted_code,
    }))?)
}

fn handle_analysis_status(state: &McpState, _args: &Value) -> Result<CallToolResult> {
    let status = json!({
        "revision": "HEAD",
        "resolution_rate_percent": format!("{:.2}%", state.summary.resolution_rate() * 100.0),
        "total_syntax_errors": state.summary.total_syntax_errors,
        "lines_per_second": format!("{:.2}", state.summary.lines_per_second()),
        "files_per_second": format!("{:.2}", state.summary.files_per_second()),
        "timings": {
            "scan_duration_ms": state.summary.scan_duration.as_millis(),
            "parse_duration_ms": state.summary.parse_duration.as_millis(),
            "resolution_duration_ms": state.summary.resolution_duration.as_millis(),
            "total_duration_ms": state.summary.total_duration.as_millis(),
        }
    });

    Ok(CallToolResult::json(&status)?)
}

fn handle_build_context(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let query_str = args.get("query").and_then(|v| v.as_str()).unwrap_or_default();
    let max_tokens = args.get("max_tokens").and_then(|v| v.as_u64()).unwrap_or(4000).clamp(500, 16000) as usize;
    let max_depth = args.get("max_depth").and_then(|v| v.as_u64()).unwrap_or(2).clamp(1, 4) as usize;

    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    // Query analysis & smart decomposition
    let predicate = if query_str.contains(' ') && !query_str.contains(" OR ") && !query_str.contains(" AND ") {
        let stop_words: HashSet<&str> = [
            "how", "does", "work", "what", "is", "the", "a", "an", "in", "to", "for",
            "of", "on", "and", "or", "can", "you", "we", "do", "explain", "find",
            "show", "me", "tell", "about", "with", "from", "by",
        ]
        .into_iter()
        .collect();

        let terms: Vec<String> = query_str
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| s.len() >= 2 && !stop_words.contains(s.as_str()))
            .collect();

        if !terms.is_empty() {
            SearchPredicate::OrTerms(terms)
        } else {
            SearchPredicate::parse(query_str, false)
        }
    } else {
        SearchPredicate::parse(query_str, false)
    };

    // Estimated token accumulator (rough heuristic: 1 token ~= 4 chars)
    let mut estimated_tokens = 0;
    let token_limit = max_tokens;

    // 1. Level 1: Project Overview Header (~100 tokens)
    let level1 = json!({
        "project_root": state.root_path.display().to_string(),
        "total_source_lines": state.summary.total_source_lines,
        "symbols_indexed": state.summary.total_symbols_indexed,
        "graph_connections": state.graph.edge_count(),
    });
    estimated_tokens += 100;

    // 2. Discover relevant symbols matching query with scoring
    let mut scored_symbols = Vec::new();
    let mut matched_file_ids = HashSet::new();

    for rec in symbol_table.all_records() {
        let name_str = interner.resolve(rec.name).unwrap_or_default();
        let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();

        let name_score = predicate.score_text(&name_str);
        let qname_score = predicate.score_text(&qname_str);
        let doc_score = rec.docstring.as_ref().map(|d| predicate.score_text(d)).unwrap_or(0);
        let sig_score = rec.signature.as_ref().map(|s| predicate.score_text(s)).unwrap_or(0);

        let total_score = name_score.max(qname_score).max(sig_score).max(doc_score / 2);
        if total_score > 0 {
            scored_symbols.push((total_score, rec));
        }
    }

    scored_symbols.sort_by(|a, b| b.0.cmp(&a.0));

    let relevant_symbols: Vec<_> = scored_symbols.into_iter().take(10).map(|(_, s)| s).collect();
    for rec in &relevant_symbols {
        matched_file_ids.insert(rec.file_id);
    }

    // 3. Level 2: Relevant Files Context
    let mut level2_files = Vec::new();
    for f in &state.summary.files {
        if matched_file_ids.contains(&f.semantic.file_id) && estimated_tokens < token_limit {
            level2_files.push(json!({
                "path": f.relative_path,
                "language": f.language.as_str(),
                "line_count": f.line_count,
            }));
            estimated_tokens += 30;
        }
    }

    // 4. Level 3: Symbols & Level 4: Call Graph
    let mut level3_symbols = Vec::new();
    let mut level4_relationships = Vec::new();

    for sym in &relevant_symbols {
        if estimated_tokens >= token_limit {
            break;
        }

        let name_str = interner.resolve(sym.name).unwrap_or_default();
        let qname_str = interner.resolve(sym.qualified_name).unwrap_or_default();

        level3_symbols.push(json!({
            "id": sym.id.as_u64(),
            "name": &*name_str,
            "qualified_name": &*qname_str,
            "kind": sym.kind.as_str(),
            "signature": sym.signature,
            "docstring": sym.docstring,
            "span": {
                "start_line": sym.span.start.line,
                "end_line": sym.span.end.line,
            }
        }));
        estimated_tokens += 60;

        // Traverse callees for Level 4
        let callees = state.graph.get_callees_recursive(sym.id, max_depth);
        for hop in callees {
            if estimated_tokens >= token_limit {
                break;
            }
            let target_name = state.graph.get_node(hop.symbol_id)
                .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("sym#{}", hop.symbol_id.as_u64()));

            level4_relationships.push(json!({
                "source": &*name_str,
                "target": target_name,
                "relationship": format!("{:?}", hop.relationship),
                "depth": hop.depth,
                "confidence": format!("{:?}", hop.confidence),
            }));
            estimated_tokens += 25;
        }
    }

    let bundle = json!({
        "query": query_str,
        "predicate_type": format!("{:?}", predicate),
        "budget": {
            "max_tokens": max_tokens,
            "estimated_tokens_used": estimated_tokens,
        },
        "level_1_project": level1,
        "level_2_modules": level2_files,
        "level_3_symbols": level3_symbols,
        "level_4_relationships": level4_relationships,
    });

    Ok(CallToolResult::json(&bundle)?)
}

fn handle_grep_source(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or_default();
    let path_filter = args.get("path_filter").and_then(|v| v.as_str());
    let case_sensitive = args.get("case_sensitive").and_then(|v| v.as_bool()).unwrap_or(false);
    let max_matches = args.get("max_matches").and_then(|v| v.as_u64()).unwrap_or(50).min(200) as usize;

    if pattern.is_empty() {
        return Ok(CallToolResult::error("Search pattern cannot be empty."));
    }

    let regex = match RegexBuilder::new(pattern).case_insensitive(!case_sensitive).build() {
        Ok(re) => re,
        Err(e) => return Ok(CallToolResult::error(format!("Invalid regex pattern '{pattern}': {e}"))),
    };

    let mut matches = Vec::new();
    let normalized_filter = path_filter.map(|p| p.replace('\\', "/").to_lowercase());

    for f in &state.summary.files {
        let rel_norm = f.relative_path.replace('\\', "/").to_lowercase();
        if let Some(ref filter) = normalized_filter {
            if !rel_norm.contains(filter) {
                continue;
            }
        }

        let canonical = match validate_repo_path(&state.root_path, Path::new(&f.relative_path)) {
            Ok(p) => p,
            Err(_) => continue,
        };

        let content = match std::fs::read_to_string(&canonical) {
            Ok(c) => c,
            Err(_) => continue,
        };

        for (idx, line) in content.lines().enumerate() {
            if let Some(mat) = regex.find(line) {
                matches.push(json!({
                    "file_path": f.relative_path,
                    "line_number": idx + 1,
                    "line_content": line.trim(),
                    "matched_text": mat.as_str(),
                }));

                if matches.len() >= max_matches {
                    break;
                }
            }
        }

        if matches.len() >= max_matches {
            break;
        }
    }

    Ok(CallToolResult::json(&json!({
        "pattern": pattern,
        "path_filter": path_filter,
        "case_sensitive": case_sensitive,
        "total_matches": matches.len(),
        "matches": matches,
    }))?)
}
