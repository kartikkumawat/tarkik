//! MCP Tool definitions, schema declarations, and execution handlers.

use anyhow::Result;
use regex::RegexBuilder;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use tarkik_context::{
    decode_verified_cursor, encode_signed_cursor, pack_context_ppr, rank_graph_ppr,
    validate_session_id, CacheMode, CoChangeEdge, ContextBundleBuilder, ContextCursor,
    PprRankConfig,
};
use tarkik_graph::TraversalHop;
use tarkik_impact::ImpactAnalyzer;

use crate::control_plane::{
    format_lines_with_hashes_sanitized, handle_edit_lines, handle_export_handoff,
    handle_verify_diff, line_hash_3char, record_file_read,
};
use crate::query_engine::SearchPredicate;
use crate::security::{
    generate_nonce_hex, redact_secrets, sanitize_untrusted_text, strip_invisible_unicode,
    validate_workspace_path, wrap_untrusted_source, AccessMode,
};
use crate::state::McpState;
use crate::types::{CallToolResult, McpToolset, ToolAnnotations, ToolDefinition};

/// Returns the read-only MCP tool declarations (13 tools).
pub fn list_tools() -> Vec<ToolDefinition> {
    list_tools_with_options(false)
}

/// Returns MCP tool declarations; omits `edit_lines` completely unless `allow_writes` is true.
pub fn list_tools_with_options(allow_writes: bool) -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            name: "get_project_overview".to_string(),
            description: "Retrieve Level 1 project architecture overview, languages, total lines, symbol counts, call graph metrics, and storage checkpoint savings.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "search_symbols".to_string(),
            description: "Search symbols (functions, structs, classes, methods) across the entire codebase supporting substring, regex, boolean OR/AND conditions, and docstring natural language matching.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 1,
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
                        "minimum": 1,
                        "maximum": 100,
                        "description": "Maximum number of symbols to return (default: 20, max: 100)"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_file_context".to_string(),
            description: "Retrieve Level 2 file structure, line count, language, declared symbols, scope hierarchy, and import dependencies.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Relative path to the source file from the repository root (e.g. 'crates/tarkik-core/src/lib.rs')"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_function_context".to_string(),
            description: "Retrieve Level 3 detailed symbol context including signature, docstring, exact span, confidence, callers, and callees.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Unqualified or qualified symbol identifier (e.g. 'save_snapshot' or 'StorageEngine::save_snapshot')"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_call_graph".to_string(),
            description: "Retrieve Level 4 directed call graph relationships traversing callers, callees, or bidirectional dependencies up to a maximum depth.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Starting symbol name for call graph traversal"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["callees", "callers", "both"],
                        "description": "Direction of traversal: 'callees' (outbound calls), 'callers' (inbound invocations), or 'both'"
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 5,
                        "description": "Maximum traversal depth hops (1 to 5, default: 2)"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_dependencies".to_string(),
            description: "Retrieve outbound dependency relationships for a symbol, including direct function invocations, module dependencies, and references.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Symbol identifier to inspect for outbound dependencies"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_source_code".to_string(),
            description: "Retrieve Level 5 authoritative source code lines bounded by line coordinates with BLAKE3 cryptographic verification.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Relative path to source file"
                    },
                    "start_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-indexed starting line number (optional)"
                    },
                    "end_line": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-indexed ending line number (optional)"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "get_analysis_status".to_string(),
            description: "Retrieve analysis freshness, current revision hash, reference resolution percentage, syntax health, and execution durations.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "build_context".to_string(),
            description: "Assemble a multi-tier progressive context bundle (Level 1 Project -> Level 2 Module -> Level 3 Symbol -> Level 4 Graph -> Level 5 Evidence) bounded by a token budget.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Target workflow or symbol query (e.g. 'How does snapshot compression work?')"
                    },
                    "max_tokens": {
                        "type": "integer",
                        "minimum": 50,
                        "maximum": 16000,
                        "description": "Maximum estimated token budget (default: 4000, max: 16000)"
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 4,
                        "description": "Call graph depth for context retrieval (default: 2, max: 4)"
                    },
                    "cursor": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Optional signed pagination cursor returned as budget.next_cursor on truncated responses"
                    },
                    "context_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Optional prior context_id for incremental delta comparison"
                    },
                    "delta_only": {
                        "type": "boolean",
                        "description": "When true with context_id, returns only added/modified/removed symbols and edges since that snapshot"
                    }
                },
                "required": ["query"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "grep_source".to_string(),
            description: "Search source files across the repository using regular expressions or text patterns, returning matched lines with coordinates and content.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Regex pattern or text to search for across repository source files"
                    },
                    "path_filter": {
                        "type": "string",
                        "description": "Optional file path substring or extension filter (e.g. 'crates/tarkik-storage' or '.rs')"
                    },
                    "case_sensitive": {
                        "type": "boolean",
                        "description": "Whether the search should be case-sensitive (default: false)"
                    },
                    "max_matches": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "description": "Maximum number of matched lines to return (default: 50, max: 200)"
                    }
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "analyze_change_impact".to_string(),
            description: "Analyze the transitive blast radius, affected callers, downstream files, risk score, and test case linkage for a symbol or file modification. Determines the minimal test suite required to verify the change.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Symbol identifier or function name to analyze (e.g. 'save_snapshot' or 'StorageEngine::save_snapshot')"
                    },
                    "file_path": {
                        "type": "string",
                        "minLength": 1,
                        "description": "File path to analyze entire file impact (e.g. 'crates/tarkik-storage/src/database.rs')"
                    },
                    "max_depth": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "description": "Maximum reverse call graph depth (1 to 20, default: 5)"
                    }
                },
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "verify_diff".to_string(),
            description: "Run deterministic <10ms pre-commit AST security (SEC-01..04), Config/Env parity, 2-hop P2P regression test discovery, and human-escalation checks on working-tree changes. Pass mode='review' for a compressed review_pack dossier.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["verify", "review"],
                        "description": "Output mode: 'verify' (default) or 'review' (compressed review_pack dossier)"
                    },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional explicit relative file paths to verify instead of scanning working-tree changes"
                    },
                    "expected_symbol_hashes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "file_path": { "type": "string" },
                                "symbol_name": { "type": "string" },
                                "expected_hash": { "type": "string" }
                            },
                            "required": ["file_path", "symbol_name", "expected_hash"],
                            "additionalProperties": false
                        },
                        "description": "Optional stateless symbol OCC preconditions (blake3_16 or full 64-hex)"
                    }
                },
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "export_handoff".to_string(),
            description: "Emit a compact (<= 600 token) priority-truncated session handoff snapshot of hard errors, active read_set hashes, and untested modified symbols for clean-context restarts.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional explicit relative file paths to include"
                    }
                },
                "additionalProperties": false
            }),
            annotations: None,
        },
        ToolDefinition {
            name: "explain_symbol".to_string(),
            description: "Return a deterministic, AST- and graph-backed explanation of a symbol separating AST facts (signature, visibility, span, docstring) from graph facts (callers, callees, cycles, linked tests). No LLM is used.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "symbol_name": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Unqualified or qualified symbol identifier"
                    }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
        ToolDefinition {
            name: "summarize_file".to_string(),
            description: "Return a deterministic structural summary of a file listing language, line count, imports, and exported vs. private symbols grouped by kind. No LLM is used.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": {
                        "type": "string",
                        "minLength": 1,
                        "description": "Relative path to the source file from the repository root"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
        ToolDefinition {
            name: "batch_calls".to_string(),
            description: "Execute up to 10 independent read-only tool calls in a single round-trip with bounded concurrency, preserving input order and isolating per-call errors. Nested batch_calls and mutating tools are rejected.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "calls": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "name": { "type": "string", "minLength": 1 },
                                "arguments": { "type": "object" }
                            },
                            "required": ["name"],
                            "additionalProperties": false
                        },
                        "description": "List of read-only tool invocations (max 10)"
                    }
                },
                "required": ["calls"],
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
    ];

    if allow_writes {
        tools.push(ToolDefinition {
            name: "edit_lines".to_string(),
            description: "Atomically edit line ranges using 3-char line hashes (e.g. from='42:f1a', to='48:0e2') with STORM read_set dependency validation and CRLF preservation.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "minLength": 1 },
                    "expected_hash": { "type": "string" },
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "replacement": { "type": "string" },
                    "hunks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "from": { "type": "string" },
                                "to": { "type": "string" },
                                "replacement": { "type": "string" }
                            },
                            "required": ["from", "replacement"],
                            "additionalProperties": false
                        }
                    },
                    "refresh_read_set": { "type": "boolean" },
                    "expected_symbol_hashes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "file_path": { "type": "string" },
                                "symbol_name": { "type": "string" },
                                "expected_hash": { "type": "string" }
                            },
                            "required": ["file_path", "symbol_name", "expected_hash"],
                            "additionalProperties": false
                        },
                        "description": "Optional stateless symbol OCC preconditions verified under .tarkik/edit.lock"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
            annotations: None,
        });
    }

    tools
}

/// Returns MCP tool declarations for the requested `McpToolset` (`Legacy` or `Compact`).
pub fn list_tools_with_toolset(allow_writes: bool, toolset: McpToolset) -> Vec<ToolDefinition> {
    match toolset {
        McpToolset::Legacy => list_tools_with_options(allow_writes),
        McpToolset::Compact => list_compact_tools(allow_writes),
    }
}

fn read_only_annotations() -> Option<ToolAnnotations> {
    Some(ToolAnnotations {
        read_only_hint: Some(true),
        destructive_hint: Some(false),
        idempotent_hint: Some(true),
    })
}

fn list_compact_tools(allow_writes: bool) -> Vec<ToolDefinition> {
    let mut tools = vec![
        ToolDefinition {
            name: "tarkik_explore".to_string(),
            description: "Explore repository architecture, search symbols, inspect outbound dependencies, or check analysis status.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["overview", "search", "dependencies", "status"],
                        "description": "Operation mode (default: 'overview')"
                    },
                    "query": {
                        "type": "string",
                        "description": "Search query (mode='search') or symbol name (mode='dependencies')"
                    },
                    "target": {
                        "type": "string",
                        "description": "Alias for query/symbol_name in search or dependencies mode"
                    },
                    "kind": { "type": "string", "description": "Optional symbol kind filter for search" },
                    "is_regex": { "type": "boolean" },
                    "search_docstrings": { "type": "boolean" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                },
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
        ToolDefinition {
            name: "tarkik_expand".to_string(),
            description: "Expand Level 2-5 context: file overview, symbol details, call graph, bounded source slice, token-budgeted context bundle, or source grep.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["file", "symbol", "call_graph", "source", "context", "grep", "explain_symbol", "summarize_file"],
                        "description": "Expansion mode"
                    },
                    "target": {
                        "type": "string",
                        "description": "File path for file/source; symbol name for symbol/call_graph; query for context; regex/text pattern for grep"
                    },
                    "file_path": {
                        "type": "string",
                        "description": "Optional relative file path for file/source, symbol/call_graph disambiguation (e.g. 'new'/'parse'), or grep path scoping"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["callees", "callers", "both"],
                        "description": "Call graph direction (mode='call_graph')"
                    },
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 },
                    "max_tokens": { "type": "integer", "minimum": 50, "maximum": 16000 },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 5 },
                    "session_id": {
                        "type": "string",
                        "description": "Optional session identifier ([A-Za-z0-9_-]{1,64}) for monotonic @fN/@sN handles and frozen KV prefixes (mode='context')"
                    },
                    "cache_mode": {
                        "type": "string",
                        "enum": ["append", "prune"],
                        "description": "Session cache invalidation mode (mode='context'): 'append' keeps prefix byte-identical, 'prune' re-freezes dirty files"
                    },
                    "case_sensitive": { "type": "boolean" },
                    "max_matches": { "type": "integer", "minimum": 1, "maximum": 200 }
                },
                "required": ["mode"],
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
        ToolDefinition {
            name: "tarkik_verify".to_string(),
            description: "Read-only verification: blast-radius impact analysis, AST security & diff verification (verify_diff), or inline session handoff snapshot (export_handoff).".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "mode": {
                        "type": "string",
                        "enum": ["impact", "verify_diff", "export_handoff"],
                        "description": "Verification mode"
                    },
                    "target": {
                        "type": "string",
                        "description": "Symbol name or file path for mode='impact'"
                    },
                    "file_path": {
                        "type": "string",
                        "description": "Explicit file path for mode='impact'"
                    },
                    "verify_mode": {
                        "type": "string",
                        "enum": ["verify", "review"],
                        "description": "Output detail for mode='verify_diff' ('verify' or 'review')"
                    },
                    "paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional explicit relative file paths for verify_diff or export_handoff"
                    },
                    "expected_symbol_hashes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "file_path": { "type": "string" },
                                "symbol_name": { "type": "string" },
                                "expected_hash": { "type": "string" }
                            },
                            "required": ["file_path", "symbol_name", "expected_hash"],
                            "additionalProperties": false
                        },
                        "description": "Optional stateless symbol OCC preconditions (mode='verify_diff')"
                    },
                    "max_depth": { "type": "integer", "minimum": 1, "maximum": 20 }
                },
                "required": ["mode"],
                "additionalProperties": false
            }),
            annotations: read_only_annotations(),
        },
    ];

    if allow_writes {
        tools.push(ToolDefinition {
            name: "tarkik_edit".to_string(),
            description: "Atomically edit line ranges using 3-char line hashes with STORM read_set validation and CRLF preservation.".to_string(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "minLength": 1 },
                    "expected_hash": { "type": "string" },
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "replacement": { "type": "string" },
                    "hunks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "from": { "type": "string" },
                                "to": { "type": "string" },
                                "replacement": { "type": "string" }
                            },
                            "required": ["from", "replacement"],
                            "additionalProperties": false
                        }
                    },
                    "refresh_read_set": { "type": "boolean" },
                    "expected_symbol_hashes": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "file_path": { "type": "string" },
                                "symbol_name": { "type": "string" },
                                "expected_hash": { "type": "string" }
                            },
                            "required": ["file_path", "symbol_name", "expected_hash"],
                            "additionalProperties": false
                        },
                        "description": "Optional stateless symbol OCC preconditions verified under .tarkik/edit.lock"
                    }
                },
                "required": ["file_path"],
                "additionalProperties": false
            }),
            annotations: Some(ToolAnnotations {
                read_only_hint: Some(false),
                destructive_hint: Some(false),
                idempotent_hint: Some(false),
            }),
        });
    }

    tools
}

/// Computes the deterministic SHA-256 hex digest of the registered JSON tool catalog.
pub fn manifest_hash(allow_writes: bool) -> String {
    manifest_hash_for_toolset(allow_writes, McpToolset::Legacy)
}

/// Computes the deterministic SHA-256 hex digest of the JSON tool catalog for `toolset`.
pub fn manifest_hash_for_toolset(allow_writes: bool, toolset: McpToolset) -> String {
    let tools = list_tools_with_toolset(allow_writes, toolset);
    let canonical_json = serde_json::to_vec(&tools).unwrap_or_default();
    let digest = Sha256::digest(&canonical_json);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// Returns the canonical tool name for a given tool name and toolset (handling legacy aliases).
fn canonical_tool_name(name: &str, toolset: McpToolset) -> &str {
    if name == "get_impact_analysis" && toolset == McpToolset::Legacy {
        "analyze_change_impact"
    } else {
        name
    }
}

/// Returns `true` if `name` is a registered tool for the given `allow_writes` and `toolset`.
pub fn is_known_tool(name: &str, allow_writes: bool, toolset: McpToolset) -> bool {
    let canonical = canonical_tool_name(name, toolset);
    list_tools_with_toolset(allow_writes, toolset)
        .iter()
        .any(|t| t.name == canonical)
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn value_matches_type(value: &Value, expected_type: &str) -> bool {
    match expected_type {
        "null" => value.is_null(),
        "boolean" => value.is_boolean(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        "string" => value.is_string(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        _ => true,
    }
}

/// Reusable, recursive JSON Schema validator driven by a tool's declared `input_schema`.
///
/// Enforces: `type` (including rejecting `null` unless permitted and rejecting strings/fractional
/// floats for `integer`), `enum`, `minimum`, `maximum`, `minLength`, `required`, `properties`,
/// `additionalProperties: false`, and array `items`.
pub fn validate_value_against_schema(
    value: &Value,
    schema: &Value,
    path: &str,
) -> std::result::Result<(), String> {
    let Some(schema_obj) = schema.as_object() else {
        return Ok(());
    };

    // Explicit null handling: reject null unless allowed by `type` or `enum`.
    if value.is_null() {
        let null_allowed_by_type = match schema_obj.get("type") {
            Some(Value::String(t)) => t == "null",
            Some(Value::Array(types)) => types.iter().any(|t| t.as_str() == Some("null")),
            _ => false,
        };
        let null_allowed_by_enum = schema_obj
            .get("enum")
            .and_then(|v| v.as_array())
            .is_some_and(|vals| vals.iter().any(Value::is_null));
        if schema_obj.contains_key("type") || schema_obj.contains_key("enum") {
            if !null_allowed_by_type && !null_allowed_by_enum {
                return Err(format!(
                    "Invalid value at '{path}': expected non-null value"
                ));
            }
            return Ok(());
        }
    }

    // `type` check (single type string or array of type strings)
    if let Some(type_spec) = schema_obj.get("type") {
        match type_spec {
            Value::String(expected) => {
                if !value_matches_type(value, expected) {
                    return Err(format!(
                        "Invalid type at '{path}': expected {expected}, got {}",
                        json_type_name(value)
                    ));
                }
            }
            Value::Array(allowed_types) => {
                let matched = allowed_types
                    .iter()
                    .filter_map(Value::as_str)
                    .any(|t| value_matches_type(value, t));
                if !matched {
                    let allowed_list: Vec<&str> =
                        allowed_types.iter().filter_map(Value::as_str).collect();
                    return Err(format!(
                        "Invalid type at '{path}': expected one of {allowed_list:?}, got {}",
                        json_type_name(value)
                    ));
                }
            }
            _ => {}
        }
    }

    // `enum` check
    if let Some(enum_values) = schema_obj.get("enum").and_then(|v| v.as_array()) {
        if !enum_values.iter().any(|allowed| allowed == value) {
            return Err(format!(
                "Invalid value at '{path}': {value} is not one of allowed enum values {enum_values:?}"
            ));
        }
    }

    // String constraints: `minLength`
    if let Some(s) = value.as_str() {
        if let Some(min_len) = schema_obj.get("minLength").and_then(|v| v.as_u64()) {
            let actual_len = s.chars().count() as u64;
            if actual_len < min_len {
                return Err(format!(
                    "Invalid value at '{path}': string length {actual_len} is less than minLength {min_len}"
                ));
            }
        }
    }

    // Numeric constraints: `minimum` / `maximum`
    if let Some(num) = value.as_f64() {
        if let Some(min_val) = schema_obj.get("minimum").and_then(|v| v.as_f64()) {
            if num < min_val {
                return Err(format!(
                    "Invalid value at '{path}': value {value} is less than minimum {min_val}"
                ));
            }
        }
        if let Some(max_val) = schema_obj.get("maximum").and_then(|v| v.as_f64()) {
            if num > max_val {
                return Err(format!(
                    "Invalid value at '{path}': value {value} exceeds maximum {max_val}"
                ));
            }
        }
    }

    // Object constraints: `required`, `additionalProperties: false`, nested `properties`
    if let Some(obj) = value.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(|v| v.as_array()) {
            for req in required {
                if let Some(req_name) = req.as_str() {
                    if !obj.contains_key(req_name) {
                        return Err(format!(
                            "Missing required property '{req_name}' at '{path}'"
                        ));
                    }
                }
            }
        }

        let props = schema_obj.get("properties").and_then(|v| v.as_object());
        let disallow_additional =
            schema_obj.get("additionalProperties") == Some(&Value::Bool(false));

        if disallow_additional {
            for key in obj.keys() {
                let allowed = props.is_some_and(|p| p.contains_key(key));
                if !allowed {
                    return Err(format!(
                        "Unknown property '{key}' at '{path}' (additionalProperties: false)"
                    ));
                }
            }
        }

        if let Some(props_map) = props {
            for (key, prop_val) in obj {
                if let Some(prop_schema) = props_map.get(key) {
                    let child_path = if path == "$" {
                        format!("$.{key}")
                    } else {
                        format!("{path}.{key}")
                    };
                    validate_value_against_schema(prop_val, prop_schema, &child_path)?;
                }
            }
        }
    }

    // Array constraints: `items`
    if let Some(arr) = value.as_array() {
        if let Some(item_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                let child_path = format!("{path}[{idx}]");
                validate_value_against_schema(item, item_schema, &child_path)?;
            }
        }
    }

    Ok(())
}

/// Validates tool arguments against the tool's declared JSON Schema.
fn validate_tool_arguments(
    name: &str,
    allow_writes: bool,
    toolset: McpToolset,
    arguments: &Value,
) -> std::result::Result<(), String> {
    let canonical_name = canonical_tool_name(name, toolset);
    let tools = list_tools_with_toolset(allow_writes, toolset);
    let Some(tool_def) = tools.iter().find(|t| t.name == canonical_name) else {
        return Ok(());
    };

    validate_value_against_schema(arguments, &tool_def.input_schema, "$")
        .map_err(|err| format!("Invalid arguments for tool '{name}': {err}"))
}

fn dispatch_compact_tool(state: &McpState, name: &str, args: &Value) -> Result<CallToolResult> {
    match name {
        "tarkik_explore" => {
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("overview");
            match mode {
                "overview" => handle_project_overview(state, args),
                "status" => handle_analysis_status(state, args),
                "search" => {
                    let query = args
                        .get("query")
                        .or_else(|| args.get("target"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "mode 'search' requires parameter 'query' (or 'target')"
                            )
                        })?;
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("query".into(), Value::String(query.to_string()));
                    for k in ["kind", "is_regex", "search_docstrings", "limit"] {
                        if let Some(v) = args.get(k) {
                            fwd.insert(k.into(), v.clone());
                        }
                    }
                    handle_search_symbols(state, &Value::Object(fwd))
                }
                "dependencies" => {
                    let sym = args
                        .get("target")
                        .or_else(|| args.get("query"))
                        .and_then(|v| v.as_str())
                        .ok_or_else(|| {
                            anyhow::anyhow!(
                                "mode 'dependencies' requires parameter 'target' (or 'query')"
                            )
                        })?;
                    handle_dependencies(state, &json!({ "symbol_name": sym }))
                }
                other => Ok(CallToolResult::error(format!(
                    "Unknown mode '{other}' for 'tarkik_explore'. Expected one of: overview, search, dependencies, status."
                ))),
            }
        }
        "tarkik_expand" => {
            let Some(mode) = args.get("mode").and_then(|v| v.as_str()) else {
                return Ok(CallToolResult::error(
                    "Tool 'tarkik_expand' requires parameter 'mode' (file|symbol|call_graph|source|context|grep)."
                        .to_string(),
                ));
            };
            let target = args.get("target").and_then(|v| v.as_str());
            let file_path = args.get("file_path").and_then(|v| v.as_str());
            match mode {
                "file" => {
                    let Some(fp) = target.or(file_path) else {
                        return Ok(CallToolResult::error(
                            "mode 'file' requires parameter 'target' (or 'file_path')."
                                .to_string(),
                        ));
                    };
                    handle_file_context(state, &json!({ "file_path": fp }))
                }
                "symbol" => {
                    let Some(sym) = target else {
                        return Ok(CallToolResult::error(
                            "mode 'symbol' requires parameter 'target' (symbol name).".to_string(),
                        ));
                    };
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("symbol_name".into(), Value::String(sym.to_string()));
                    if let Some(fp) = file_path {
                        fwd.insert("file_path".into(), Value::String(fp.to_string()));
                    }
                    handle_function_context(state, &Value::Object(fwd))
                }
                "call_graph" => {
                    let Some(sym) = target else {
                        return Ok(CallToolResult::error(
                            "mode 'call_graph' requires parameter 'target' (symbol name)."
                                .to_string(),
                        ));
                    };
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("symbol_name".into(), Value::String(sym.to_string()));
                    if let Some(fp) = file_path {
                        fwd.insert("file_path".into(), Value::String(fp.to_string()));
                    }
                    for k in ["direction", "max_depth"] {
                        if let Some(v) = args.get(k) {
                            fwd.insert(k.into(), v.clone());
                        }
                    }
                    handle_call_graph(state, &Value::Object(fwd))
                }
                "source" => {
                    let Some(fp) = target.or(file_path) else {
                        return Ok(CallToolResult::error(
                            "mode 'source' requires parameter 'target' (or 'file_path')."
                                .to_string(),
                        ));
                    };
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("file_path".into(), Value::String(fp.to_string()));
                    for k in ["start_line", "end_line"] {
                        if let Some(v) = args.get(k) {
                            fwd.insert(k.into(), v.clone());
                        }
                    }
                    handle_source_code(state, &Value::Object(fwd))
                }
                "context" => {
                    let Some(query) = target else {
                        return Ok(CallToolResult::error(
                            "mode 'context' requires parameter 'target' (query string)."
                                .to_string(),
                        ));
                    };
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("query".into(), Value::String(query.to_string()));
                    for k in ["max_tokens", "max_depth", "session_id", "cache_mode"] {
                        if let Some(v) = args.get(k) {
                            fwd.insert(k.into(), v.clone());
                        }
                    }
                    handle_build_context(state, &Value::Object(fwd))
                }
                "grep" => {
                    let Some(pat) = target else {
                        return Ok(CallToolResult::error(
                            "mode 'grep' requires parameter 'target' (regex or text pattern)."
                                .to_string(),
                        ));
                    };
                    let mut fwd = serde_json::Map::new();
                    fwd.insert("pattern".into(), Value::String(pat.to_string()));
                    if let Some(fp) = file_path {
                        fwd.insert("path_filter".into(), Value::String(fp.to_string()));
                    }
                    for k in ["case_sensitive", "max_matches"] {
                        if let Some(v) = args.get(k) {
                            fwd.insert(k.into(), v.clone());
                        }
                    }
                    handle_grep_source(state, &Value::Object(fwd))
                }
                "explain_symbol" => {
                    let Some(sym) = target else {
                        return Ok(CallToolResult::error_with_guidance(
                            "mode 'explain_symbol' requires parameter 'target' (symbol name).",
                            true,
                            Some("Pass target='<symbol_name>'."),
                            None,
                        ));
                    };
                    handle_explain_symbol(state, &json!({ "symbol_name": sym }))
                }
                "summarize_file" => {
                    let Some(fp) = target.or(file_path) else {
                        return Ok(CallToolResult::error_with_guidance(
                            "mode 'summarize_file' requires parameter 'target' (or 'file_path').",
                            true,
                            Some("Pass target='<relative_file_path>'."),
                            None,
                        ));
                    };
                    handle_summarize_file(state, &json!({ "file_path": fp }))
                }
                other => Ok(CallToolResult::error(format!(
                    "Unknown mode '{other}' for 'tarkik_expand'. Expected one of: file, symbol, call_graph, source, context, grep."
                ))),
            }
        }
        "tarkik_verify" => {
            let Some(mode) = args.get("mode").and_then(|v| v.as_str()) else {
                return Ok(CallToolResult::error(
                    "Tool 'tarkik_verify' requires parameter 'mode' (impact|verify_diff|export_handoff)."
                        .to_string(),
                ));
            };
            match mode {
                "impact" => {
                    let mut fwd = serde_json::Map::new();
                    if let Some(fp) = args.get("file_path").and_then(|v| v.as_str()) {
                        fwd.insert("file_path".into(), Value::String(fp.to_string()));
                    } else if let Some(tgt) = args.get("target").and_then(|v| v.as_str()) {
                        fwd.insert("symbol_name".into(), Value::String(tgt.to_string()));
                    } else {
                        return Ok(CallToolResult::error(
                            "mode 'impact' requires parameter 'target' or 'file_path'."
                                .to_string(),
                        ));
                    }
                    if let Some(md) = args.get("max_depth") {
                        fwd.insert("max_depth".into(), md.clone());
                    }
                    handle_analyze_change_impact(state, &Value::Object(fwd))
                }
                "verify_diff" => {
                    let mut fwd = serde_json::Map::new();
                    if let Some(vm) = args.get("verify_mode") {
                        fwd.insert("mode".into(), vm.clone());
                    }
                    if let Some(paths) = args.get("paths") {
                        fwd.insert("paths".into(), paths.clone());
                    }
                    if let Some(occ) = args.get("expected_symbol_hashes") {
                        fwd.insert("expected_symbol_hashes".into(), occ.clone());
                    }
                    handle_verify_diff(state, &Value::Object(fwd))
                }
                "export_handoff" => {
                    let mut fwd = serde_json::Map::new();
                    if let Some(paths) = args.get("paths") {
                        fwd.insert("paths".into(), paths.clone());
                    }
                    handle_export_handoff(state, &Value::Object(fwd))
                }
                other => Ok(CallToolResult::error(format!(
                    "Unknown mode '{other}' for 'tarkik_verify'. Expected one of: impact, verify_diff, export_handoff."
                ))),
            }
        }
        "tarkik_edit" => {
            if !state.allow_writes {
                return Ok(CallToolResult::error(
                    "Tool 'tarkik_edit' is disabled; start server with --allow-writes.".to_string(),
                ));
            }
            handle_edit_lines(state, args)
        }
        other => Ok(CallToolResult::error(format!(
            "Tool '{other}' is disabled under --toolset=compact; use 'tarkik_explore', 'tarkik_expand', or 'tarkik_verify'."
        ))),
    }
}

/// Dispatches an incoming tool call by name with strict schema validation and audit logging.
pub fn call_tool(state: &McpState, name: &str, arguments: &Value) -> Result<CallToolResult> {
    if let Err(msg) = validate_tool_arguments(name, state.allow_writes, state.toolset, arguments) {
        state.audit.log_tool_call(name, false, Some(&msg));
        return Ok(CallToolResult::error_with_guidance(
            msg,
            true,
            Some("Check the tool's inputSchema and retry with valid argument types and bounds."),
            None,
        ));
    }

    let result = match state.toolset {
        McpToolset::Compact => dispatch_compact_tool(state, name, arguments),
        McpToolset::Legacy => match name {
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
            "analyze_change_impact" | "get_impact_analysis" => {
                handle_analyze_change_impact(state, arguments)
            }
            "verify_diff" => handle_verify_diff(state, arguments),
            "export_handoff" => handle_export_handoff(state, arguments),
            "explain_symbol" => handle_explain_symbol(state, arguments),
            "summarize_file" => handle_summarize_file(state, arguments),
            "batch_calls" => handle_batch_calls(state, arguments),
            "edit_lines" => handle_edit_lines(state, arguments),
            other => Ok(CallToolResult::error(format!("Unknown tool: '{other}'"))),
        },
    };

    match &result {
        Ok(res) => {
            let ok = !res.is_error.unwrap_or(false);
            state.audit.log_tool_call(name, ok, None);
        }
        Err(e) => {
            state.audit.log_tool_call(name, false, Some(&e.to_string()));
        }
    }

    result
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

/// Resolves authoritative symbol span, signature, and docstring.
///
/// After cold-metadata eviction on `SymbolTable`, hot records retain `0:0` spans
/// and `None` signature/docstring, while `state.graph` still preserves the parsed
/// `GraphNode` metadata in memory without duplicating strings.
fn resolve_symbol_meta<'a>(
    state: &'a McpState,
    rec: &'a tarkik_semantic::SymbolRecord,
) -> (tarkik_core::Span, Option<&'a str>, Option<&'a str>) {
    let graph_node = state.graph.get_node(rec.id);
    let span = if rec.span.start.line > 0 {
        rec.span
    } else {
        graph_node
            .filter(|n| n.span.start.line > 0)
            .map(|n| n.span)
            .unwrap_or(rec.span)
    };
    let signature = rec
        .signature
        .as_deref()
        .or_else(|| graph_node.and_then(|n| n.signature.as_deref()));
    let docstring = rec
        .docstring
        .as_deref()
        .or_else(|| graph_node.and_then(|n| n.docstring.as_deref()));
    (span, signature, docstring)
}

fn handle_search_symbols(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let query_str = args
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let kind_filter = args
        .get("kind")
        .and_then(|v| v.as_str())
        .map(|k| k.to_lowercase());
    let is_regex = args
        .get("is_regex")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let search_docstrings = args
        .get("search_docstrings")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let limit = args
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20)
        .min(100) as usize;

    let predicate = SearchPredicate::parse(query_str, is_regex);
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    let mut scored_matches: Vec<(u32, tarkik_core::SymbolId)> = Vec::new();

    symbol_table.for_each_record(|rec| {
        let kind_str = rec.kind.as_str();
        if let Some(ref k) = kind_filter {
            if !kind_str.to_lowercase().contains(k) {
                return;
            }
        }

        let name_str = interner.resolve(rec.name).unwrap_or_default();
        let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();

        let name_score = predicate.score_text(&name_str);
        let qname_score = predicate.score_text(&qname_str);

        let mut best_score = name_score.max(qname_score);

        if search_docstrings {
            let (_, sig_opt, doc_opt) = resolve_symbol_meta(state, rec);
            if let Some(doc) = doc_opt {
                let doc_score = predicate.score_text(doc);
                best_score = best_score.max(doc_score / 2);
            }
            if let Some(sig) = sig_opt {
                let sig_score = predicate.score_text(sig);
                best_score = best_score.max((sig_score * 3) / 4);
            }
        }

        if best_score > 0 {
            scored_matches.push((best_score, rec.id));
        }
    });

    if search_docstrings && scored_matches.len() < limit && !query_str.trim().is_empty() {
        let _ = state.storage.flush();
        if let Ok(fts_hits) = state.storage.search_symbols(query_str, limit) {
            for (rank, hit) in fts_hits.into_iter().enumerate() {
                if let Some(ref k) = kind_filter {
                    if !hit.kind.to_lowercase().contains(k) {
                        continue;
                    }
                }
                if !scored_matches.iter().any(|&(_, id)| id == hit.symbol_id) {
                    let fts_score = 40u32.saturating_sub(rank as u32).max(1);
                    scored_matches.push((fts_score, hit.symbol_id));
                }
            }
        }
    }

    scored_matches.sort_by_key(|&(score, _)| std::cmp::Reverse(score));

    let total_matches = scored_matches.len();
    let symbols: Vec<Value> = scored_matches
        .into_iter()
        .take(limit)
        .filter_map(|(score, sym_id)| {
            symbol_table.get(sym_id).map(|rec| {
                let name_str = interner.resolve(rec.name).unwrap_or_default();
                let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();
                let (span, signature, docstring) = resolve_symbol_meta(state, &rec);
                json!({
                    "symbol_id": rec.id.as_u64(),
                    "name": &*name_str,
                    "qualified_name": &*qname_str,
                    "kind": rec.kind.as_str(),
                    "visibility": rec.visibility.as_str(),
                    "file_id": rec.file_id.as_u32(),
                    "line": span.start.line,
                    "confidence": rec.confidence.as_str(),
                    "is_async": rec.is_async,
                    "signature": signature,
                    "docstring": docstring,
                    "relevance_score": score,
                })
            })
        })
        .collect();

    Ok(CallToolResult::json(&json!({
        "query": query_str,
        "predicate_type": format!("{:?}", predicate),
        "total_matches": total_matches,
        "returned_matches": symbols.len(),
        "symbols": symbols,
    }))?)
}

fn find_symbol_id(state: &McpState, symbol_name: &str) -> Option<tarkik_core::SymbolId> {
    find_symbol_id_in_file(state, symbol_name, None)
}

fn find_symbol_id_in_file(
    state: &McpState,
    symbol_name: &str,
    file_path: Option<&str>,
) -> Option<tarkik_core::SymbolId> {
    let filter_norm = file_path.map(|fp| fp.replace('\\', "/"));
    let matches_file = |fid: tarkik_core::FileId| -> bool {
        let Some(ref pat) = filter_norm else {
            return true;
        };
        state
            .summary
            .files
            .iter()
            .find(|f| f.semantic.file_id == fid)
            .is_some_and(|f| f.relative_path.contains(pat.as_str()))
    };
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    if let Some(sym_str_id) = interner.lookup(symbol_name) {
        if let Some(rec) = symbol_table.find_by_qualified_name(sym_str_id) {
            if matches_file(rec.file_id) {
                return Some(rec.id);
            }
        }
        let ids = symbol_table.find_by_name(sym_str_id);
        for id in ids {
            if let Some(rec) = symbol_table.get(id) {
                if matches_file(rec.file_id) {
                    return Some(id);
                }
            }
        }
    }

    let mut found = None;
    symbol_table.for_each_record(|r| {
        if found.is_some() {
            return;
        }
        let name_str = interner.resolve(r.name).unwrap_or_default();
        let qname_str = interner.resolve(r.qualified_name).unwrap_or_default();
        if (&*name_str == symbol_name || &*qname_str == symbol_name) && matches_file(r.file_id) {
            found = Some(r.id);
        }
    });
    found
}

fn handle_file_context(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let file_path = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if let Err(e) = validate_workspace_path(&state.root_path, file_path, AccessMode::Read) {
        return Ok(CallToolResult::error(format!("Invalid path: {e}")));
    }
    let normalized = file_path.replace('\\', "/");

    let found = state.summary.files.iter().find(|f| {
        let p = f.relative_path.replace('\\', "/");
        p == normalized || p.ends_with(&normalized)
    });

    match found {
        Some(f) => {
            let canonical =
                match validate_workspace_path(&state.root_path, &f.relative_path, AccessMode::Read)
                {
                    Ok(p) => p,
                    Err(e) => return Ok(CallToolResult::error(format!("Invalid path: {e}"))),
                };
            let interner = state.pipeline.interner();
            let symbols: Vec<Value> = f.semantic.symbols.iter().filter_map(|s| {
                state.pipeline.symbol_table().get(s.id).map(|rec| {
                    let (span, signature, _) = resolve_symbol_meta(state, &rec);
                    json!({
                        "id": rec.id.as_u64(),
                        "name": sanitize_untrusted_text(&interner.resolve(rec.name).unwrap_or_default()),
                        "qualified_name": sanitize_untrusted_text(&interner.resolve(rec.qualified_name).unwrap_or_default()),
                        "kind": rec.kind.as_str(),
                        "span": {
                            "start_line": span.start.line,
                            "end_line": span.end.line,
                        },
                        "signature": signature.map(sanitize_untrusted_text),
                    })
                })
            }).collect();

            let imports: Vec<String> = f
                .imports
                .iter()
                .map(|imp| sanitize_untrusted_text(&imp.module_path))
                .collect();
            record_file_read(state, &f.relative_path);
            let file_content = std::fs::read_to_string(&canonical).ok();
            let mut redacted_lines: Vec<usize> = Vec::new();
            let file_lines: Vec<&str> = file_content
                .as_deref()
                .map(|c| c.lines().collect())
                .unwrap_or_default();
            for (idx, line) in file_lines.iter().enumerate() {
                let stripped = strip_invisible_unicode(line);
                if redact_secrets(&stripped) != stripped {
                    redacted_lines.push(idx + 1);
                }
            }
            let occ_reg = tarkik_language::LanguageRegistry::new();
            let occ_digests = file_content
                .as_deref()
                .and_then(|c| {
                    tarkik_analyzer::extract_symbol_occ_digests_with_registry(
                        &occ_reg,
                        &canonical,
                        c.as_bytes(),
                    )
                    .ok()
                })
                .unwrap_or_default();
            let sym_table_ref = state.pipeline.symbol_table();
            let symbols_with_hashes: Vec<Value> = f
                .semantic
                .symbols
                .iter()
                .filter_map(|sym_span| {
                    sym_table_ref.get(sym_span.id).map(|rec| {
                        let (span, signature, _) = resolve_symbol_meta(state, &rec);
                        let sl = span.start.line as usize;
                        let el = span.end.line as usize;
                        let s_hash = sl
                            .checked_sub(1)
                            .and_then(|idx| file_lines.get(idx))
                            .map(|l| format!("{sl}:{}", line_hash_3char(l)));
                        let e_hash = el
                            .checked_sub(1)
                            .and_then(|idx| file_lines.get(idx))
                            .map(|l| format!("{el}:{}", line_hash_3char(l)));
                        let name_raw = interner.resolve(rec.name).unwrap_or_default();
                        let qname_raw = interner.resolve(rec.qualified_name).unwrap_or_default();
                        let occ_hash = occ_digests
                            .iter()
                            .find(|d| {
                                d.qualified_name == qname_raw.as_ref()
                                    || d.symbol_name == name_raw.as_ref()
                            })
                            .map(|d| d.blake3_16.as_str());
                        json!({
                            "id": rec.id.as_u64(),
                            "name": sanitize_untrusted_text(&name_raw),
                            "qualified_name": sanitize_untrusted_text(&qname_raw),
                            "kind": rec.kind.as_str(),
                            "symbol_occ_hash": occ_hash,
                            "span": {
                                "start_line": sl,
                                "end_line": el,
                                "from": s_hash,
                                "to": e_hash,
                            },
                            "signature": signature.map(sanitize_untrusted_text),
                        })
                    })
                })
                .collect();

            let nonce = generate_nonce_hex();
            let total_lines = file_lines.len().max(1);
            let (sanitized_preview, _) = file_content
                .as_deref()
                .map(|c| format_lines_with_hashes_sanitized(c, 1, total_lines.min(50)))
                .unwrap_or_default();
            let untrusted_source = wrap_untrusted_source(
                &nonce,
                &f.relative_path,
                &format!("1-{}", total_lines.min(50)),
                &sanitized_preview,
            );

            Ok(CallToolResult::json(&json!({
                "relative_path": f.relative_path,
                "language": f.language.as_str(),
                "size_bytes": f.size_bytes,
                "line_count": f.line_count,
                "syntax_errors": f.syntax_errors_count,
                "revision_hash": f.revision.as_str(),
                "imports": imports,
                "symbols": if symbols_with_hashes.is_empty() { symbols } else { symbols_with_hashes },
                "redacted_lines": redacted_lines,
                "untrusted_source": untrusted_source,
            }))?)
        }
        None => Ok(file_not_indexed_error(state, file_path)),
    }
}

fn file_not_indexed_error(state: &McpState, raw_path: &str) -> CallToolResult {
    if let Ok(canonical) = validate_workspace_path(&state.root_path, raw_path, AccessMode::Read) {
        if canonical.is_file() {
            let ext = canonical
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("unknown")
                .to_ascii_lowercase();
            let extra_lang_hint = matches!(
                ext.as_str(),
                "ts" | "mts" | "cts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "go"
            );
            if extra_lang_hint && state.registry.get_for_path(&canonical).is_none() {
                return CallToolResult::error_with_guidance(
                    format!(
                        "File '{raw_path}' exists on disk, but no AST grammar is loaded for '.{ext}'. Build with --features bundled-extra-langs or install the grammar plugin; use get_source_code or grep_source to inspect it directly."
                    ),
                    true,
                    Some("Use get_source_code or grep_source to inspect this file, or rebuild/install with the matching language grammar."),
                    None,
                );
            }
            return CallToolResult::error_with_guidance(
                format!(
                    "File '{raw_path}' exists on disk but is not in the AST-indexed repository (unsupported or skipped file type '.{ext}'). Use get_source_code or grep_source to inspect it directly."
                ),
                true,
                Some("Use get_source_code or grep_source for raw text inspection."),
                None,
            );
        }
    }
    CallToolResult::error_with_guidance(
        format!(
            "File '{raw_path}' not found in analyzed repository. Use search_symbols or get_project_overview to check analyzed paths."
        ),
        true,
        Some("Use search_symbols or get_project_overview to check analyzed paths."),
        None,
    )
}

fn handle_function_context(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args
        .get("symbol_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let interner = state.pipeline.interner();
    let symbol_table = state.pipeline.symbol_table();

    let mut target_records = Vec::new();

    // Fast path: O(1) interner lookup
    if let Some(sym_str_id) = interner.lookup(symbol_name) {
        if let Some(rec) = symbol_table.find_by_qualified_name(sym_str_id) {
            target_records.push(rec);
        } else {
            let ids = symbol_table.find_by_name(sym_str_id);
            for id in ids {
                if let Some(rec) = symbol_table.get(id) {
                    target_records.push(rec);
                }
            }
        }
    }

    // Fallback: zero-alloc scan if not directly resolved by interner
    if target_records.is_empty() {
        symbol_table.for_each_record(|rec| {
            let name_str = interner.resolve(rec.name).unwrap_or_default();
            let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();
            if &*name_str == symbol_name || &*qname_str == symbol_name {
                target_records.push(rec.clone());
            }
        });
    }

    // Apply optional file_path disambiguation when provided (e.g. from tarkik_expand)
    if let Some(fp) = args.get("file_path").and_then(|v| v.as_str()) {
        let norm = fp.replace('\\', "/");
        target_records.retain(|rec| {
            state
                .summary
                .files
                .iter()
                .find(|f| f.semantic.file_id == rec.file_id)
                .is_some_and(|f| f.relative_path.contains(&norm))
        });
    }

    let mut matches = Vec::with_capacity(target_records.len());
    for rec in target_records {
        let name_str = interner.resolve(rec.name).unwrap_or_default();
        let qname_str = interner.resolve(rec.qualified_name).unwrap_or_default();

        let callers: Vec<Value> = state
            .graph
            .get_callers(rec.id)
            .iter()
            .map(|c| {
                let caller_name = state
                    .graph
                    .get_node(c.target)
                    .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("sym#{}", c.target.as_u64()));
                json!({
                    "symbol_id": c.target.as_u64(),
                    "name": caller_name,
                    "relationship": c.relationship.as_str(),
                })
            })
            .collect();

        let callees: Vec<Value> = state
            .graph
            .get_callees(rec.id)
            .iter()
            .map(|c| {
                let callee_name = state
                    .graph
                    .get_node(c.target)
                    .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                    .unwrap_or_else(|| format!("sym#{}", c.target.as_u64()));
                let (fp, line, loc) = symbol_declaration_location(state, c.target);
                json!({
                    "symbol_id": c.target.as_u64(),
                    "name": callee_name,
                    "relationship": c.relationship.as_str(),
                    "file_path": fp,
                    "line": line,
                    "location": loc,
                })
            })
            .collect();

        let (span, signature, docstring) = resolve_symbol_meta(state, &rec);

        let mut file_path_opt: Option<String> = None;
        let mut from_ref: Option<String> = None;
        let mut to_ref: Option<String> = None;
        let mut source_with_hashes: Option<String> = None;
        let mut occ_hash_opt: Option<String> = None;
        let mut redacted_lines: Vec<usize> = Vec::new();
        if let Some(f) = state
            .summary
            .files
            .iter()
            .find(|f| f.semantic.file_id == rec.file_id)
        {
            file_path_opt = Some(f.relative_path.clone());
            if let Ok(canonical) =
                validate_workspace_path(&state.root_path, &f.relative_path, AccessMode::Read)
            {
                record_file_read(state, &f.relative_path);
                if let Ok(content) = std::fs::read_to_string(&canonical) {
                    let occ_reg = tarkik_language::LanguageRegistry::new();
                    if let Ok(digests) = tarkik_analyzer::extract_symbol_occ_digests_with_registry(
                        &occ_reg,
                        &canonical,
                        content.as_bytes(),
                    ) {
                        occ_hash_opt = digests
                            .iter()
                            .find(|d| {
                                d.qualified_name == qname_str.as_ref()
                                    || d.symbol_name == name_str.as_ref()
                            })
                            .map(|d| d.blake3_16.clone());
                    }
                    let lines: Vec<&str> = content.lines().collect();
                    let sl = span.start.line as usize;
                    let el = span.end.line as usize;
                    if let Some(l) = sl.checked_sub(1).and_then(|idx| lines.get(idx)) {
                        from_ref = Some(format!("{sl}:{}", line_hash_3char(l)));
                    }
                    if let Some(l) = el.checked_sub(1).and_then(|idx| lines.get(idx)) {
                        to_ref = Some(format!("{el}:{}", line_hash_3char(l)));
                    }
                    if sl > 0 && el >= sl && el <= lines.len() {
                        let (formatted, redacted) =
                            format_lines_with_hashes_sanitized(&content, sl, el);
                        redacted_lines = redacted;
                        let nonce = generate_nonce_hex();
                        source_with_hashes = Some(wrap_untrusted_source(
                            &nonce,
                            &f.relative_path,
                            &format!("{sl}-{el}"),
                            &formatted,
                        ));
                    }
                }
            }
        }

        matches.push(json!({
            "symbol_id": rec.id.as_u64(),
            "name": sanitize_untrusted_text(&name_str),
            "qualified_name": sanitize_untrusted_text(&qname_str),
            "kind": rec.kind.as_str(),
            "visibility": rec.visibility.as_str(),
            "file_id": rec.file_id.as_u32(),
            "file_path": file_path_opt,
            "symbol_occ_hash": occ_hash_opt,
            "span": {
                "start_line": span.start.line,
                "end_line": span.end.line,
                "from": from_ref,
                "to": to_ref,
            },
            "source": source_with_hashes,
            "redacted_lines": redacted_lines,
            "confidence": rec.confidence.as_str(),
            "is_async": rec.is_async,
            "signature": signature.map(sanitize_untrusted_text),
            "docstring": docstring.map(sanitize_untrusted_text),
            "callers_count": callers.len(),
            "callers": callers,
            "callees_count": callees.len(),
            "callees": callees,
        }));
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

fn symbol_declaration_location(
    state: &McpState,
    symbol_id: tarkik_core::SymbolId,
) -> (Option<String>, Option<u32>, Option<String>) {
    let file_id = state
        .pipeline
        .symbol_table()
        .get(symbol_id)
        .map(|r| r.file_id)
        .or_else(|| state.graph.get_node(symbol_id).map(|n| n.file_id));
    let line = state
        .pipeline
        .symbol_table()
        .get(symbol_id)
        .map(|r| r.span.start.line)
        .filter(|&l| l > 0)
        .or_else(|| {
            state
                .graph
                .get_node(symbol_id)
                .map(|n| n.span.start.line)
                .filter(|&l| l > 0)
        });
    let file_path = file_id.and_then(|fid| {
        state
            .summary
            .files
            .iter()
            .find(|f| f.semantic.file_id == fid)
            .map(|f| f.relative_path.clone())
    });
    let location = match (&file_path, line) {
        (Some(p), Some(l)) => Some(format!("{p}:{l}")),
        (Some(p), None) => Some(p.clone()),
        _ => None,
    };
    (file_path, line, location)
}

fn handle_call_graph(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args
        .get("symbol_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let direction = args
        .get("direction")
        .and_then(|v| v.as_str())
        .unwrap_or("callees");
    let max_depth = args
        .get("max_depth")
        .and_then(|v| v.as_u64())
        .unwrap_or(2)
        .clamp(1, 5) as usize;

    let file_path = args.get("file_path").and_then(|v| v.as_str());
    let interner = state.pipeline.interner();

    // Locate initial root symbol with O(1) fast-path
    let root_id = match find_symbol_id_in_file(state, symbol_name, file_path) {
        Some(id) => id,
        None => {
            return Ok(CallToolResult::error(format!(
                "Symbol '{symbol_name}' not found."
            )))
        }
    };

    let mut hops_data = Vec::new();

    let collect_hops = |hops: Vec<TraversalHop>, dir_label: &str, hops_data: &mut Vec<Value>| {
        for hop in hops {
            let sym_name = state
                .graph
                .get_node(hop.symbol_id)
                .and_then(|n| interner.resolve(n.name).map(|s| s.to_string()))
                .unwrap_or_else(|| format!("sym#{}", hop.symbol_id.as_u64()));
            let (fp, line, loc) = symbol_declaration_location(state, hop.symbol_id);
            hops_data.push(json!({
                "direction": dir_label,
                "symbol_id": hop.symbol_id.as_u64(),
                "name": sym_name,
                "depth": hop.depth,
                "relationship": hop.relationship.as_str(),
                "confidence": hop.confidence.as_str(),
                "file_path": fp,
                "line": line,
                "location": loc,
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
    let symbol_name = args
        .get("symbol_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let interner = state.pipeline.interner();

    let root_id = match find_symbol_id(state, symbol_name) {
        Some(id) => id,
        None => {
            return Ok(CallToolResult::error(format!(
                "Symbol '{symbol_name}' not found."
            )))
        }
    };

    let callees = state.graph.get_callees(root_id);
    let mut dependencies = Vec::with_capacity(callees.len());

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
            "relationship": edge.relationship.as_str(),
            "confidence": edge.confidence.as_str(),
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
    let file_path = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let start_line = args
        .get("start_line")
        .and_then(|v| v.as_u64())
        .map(|l| l as usize);
    let end_line = args
        .get("end_line")
        .and_then(|v| v.as_u64())
        .map(|l| l as usize);

    // Validate path defense against traversal, edge paths, and denylists
    let canonical = match validate_workspace_path(&state.root_path, file_path, AccessMode::Read) {
        Ok(p) => p,
        Err(e) => return Ok(CallToolResult::error(format!("Invalid path: {e}"))),
    };

    if !canonical.is_file() {
        return Ok(CallToolResult::error(format!(
            "File '{}' does not exist.",
            file_path
        )));
    }

    let content = match std::fs::read_to_string(&canonical) {
        Ok(c) => c,
        Err(e) => return Ok(CallToolResult::error(format!("Failed to read file: {e}"))),
    };

    let hash_bytes = *blake3::hash(content.as_bytes()).as_bytes();
    let hash = blake3::Hash::from_bytes(hash_bytes).to_hex().to_string();
    state
        .read_set
        .lock()
        .record_read(&file_path.replace('\\', "/"), hash_bytes);
    let all_lines: Vec<&str> = content.lines().collect();
    let total_lines = all_lines.len();

    let start = start_line.unwrap_or(1).clamp(1, total_lines.max(1));
    let end = end_line.unwrap_or(total_lines).clamp(start, total_lines);

    let (formatted_code, redacted_lines) = if total_lines == 0 {
        (String::new(), Vec::new())
    } else {
        format_lines_with_hashes_sanitized(&content, start, end)
    };
    let nonce = generate_nonce_hex();
    let wrapped_source = wrap_untrusted_source(
        &nonce,
        file_path,
        &format!("{start}-{end}"),
        &formatted_code,
    );

    Ok(CallToolResult::json(&json!({
        "file_path": file_path,
        "content_hash": hash,
        "start_line": start,
        "end_line": end,
        "total_file_lines": total_lines,
        "redacted_lines": redacted_lines,
        "source": wrapped_source,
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
    let query_str = args
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let max_tokens = args
        .get("max_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(4000)
        .clamp(50, 16000) as usize;
    let max_depth = args
        .get("max_depth")
        .and_then(|v| v.as_u64())
        .unwrap_or(2)
        .clamp(1, 4) as usize;
    let session_id = match args.get("session_id").and_then(|v| v.as_str()) {
        Some(sid) => match validate_session_id(sid) {
            Ok(valid) => Some(valid),
            Err(err) => return Ok(CallToolResult::error(err.to_string())),
        },
        None => None,
    };
    let cache_mode = match args.get("cache_mode").and_then(|v| v.as_str()) {
        Some("prune") => CacheMode::Prune,
        Some("append") | None => CacheMode::Append,
        Some(other) => {
            return Ok(CallToolResult::error(format!(
                "Invalid cache_mode '{other}': expected 'append' or 'prune'."
            )));
        }
    };

    let mut needed_paths = std::collections::HashSet::new();
    // Flush any pending writer batches before querying SQLite (no RwLock guard held here).
    let _ = state.storage.flush();
    let fts_hits = state
        .storage
        .search_symbols(query_str, 25)
        .unwrap_or_default();
    let mut search_results = Vec::with_capacity(fts_hits.len());
    for h in fts_hits {
        let (file_path, revision) = state
            .summary
            .files
            .iter()
            .find(|f| f.semantic.file_id == h.file_id)
            .map(|f| (f.relative_path.clone(), f.revision.as_str().to_string()))
            .unwrap_or_default();
        if !file_path.is_empty() {
            needed_paths.insert(file_path.clone());
        }
        search_results.push(tarkik_context::SearchResult {
            symbol_id: h.symbol_id,
            file_id: h.file_id,
            name: h.name,
            qualified_name: h.qualified_name,
            kind: h.kind,
            file_path,
            docstring: None,
            signature: None,
            revision,
            score: 1.0,
        });
    }
    // Fallback: if search index found nothing, include top files from summary
    if needed_paths.is_empty() {
        for f in state.summary.files.iter().take(10) {
            needed_paths.insert(f.relative_path.clone());
        }
    }

    let mut source_files = std::collections::HashMap::with_capacity(needed_paths.len());
    for rel_path in needed_paths {
        if let Ok(canonical) =
            validate_workspace_path(&state.root_path, &rel_path, AccessMode::Read)
        {
            if let Ok(content) = std::fs::read_to_string(&canonical) {
                source_files.insert(rel_path, sanitize_untrusted_text(&content));
            }
        }
    }

    let cursor_token = args.get("cursor").and_then(|v| v.as_str());
    let repo_id = blake3::hash(state.root_path.display().to_string().as_bytes())
        .to_hex()
        .to_string();
    let revision_hash = {
        let mut pairs: Vec<(&str, &str)> = state
            .summary
            .files
            .iter()
            .map(|f| (f.relative_path.as_str(), f.revision.as_str()))
            .collect();
        pairs.sort_unstable();
        let mut h = blake3::Hasher::new();
        for (p, r) in pairs {
            h.update(p.as_bytes());
            h.update(b"\0");
            h.update(r.as_bytes());
            h.update(b"\n");
        }
        h.finalize().to_hex().to_string()
    };
    let query_hash = {
        let mut h = blake3::Hasher::new();
        h.update(query_str.as_bytes());
        h.update(b"\0");
        h.update(&max_depth.to_le_bytes());
        h.finalize().to_hex().to_string()
    };
    let start_at_key = if let Some(tok) = cursor_token {
        let decoded = match decode_verified_cursor(tok, &state.cursor_secret) {
            Ok(c) => c,
            Err(err) => {
                return Ok(CallToolResult::error_with_guidance(
                    format!("Invalid cursor: {err}"),
                    true,
                    Some("Call build_context without cursor to start a fresh pagination sequence."),
                    None,
                ));
            }
        };
        if decoded.repo_id != repo_id || decoded.revision_hash != revision_hash {
            return Ok(CallToolResult::error_with_guidance(
                "Repository changed since cursor was issued; call build_context without cursor to restart.",
                true,
                Some("Call build_context with the same query and no cursor."),
                None,
            ));
        }
        if decoded.query_hash != query_hash {
            return Ok(CallToolResult::error_with_guidance(
                "Cursor does not match the requested query parameters.",
                true,
                Some("Pass the same query and max_depth, or omit cursor to restart."),
                None,
            ));
        }
        Some(decoded.next_item_key)
    } else {
        None
    };

    let seed_ids: Vec<tarkik_core::SymbolId> = search_results.iter().map(|r| r.symbol_id).collect();
    let builder = ContextBundleBuilder::new(query_str, max_tokens)
        .with_max_depth(max_depth)
        .with_start_at_key(start_at_key);
    let mut bundle = builder.build_from_hits(
        search_results,
        &state.graph,
        state.pipeline.symbol_table(),
        state.pipeline.interner(),
        &source_files,
    );

    let nonce = generate_nonce_hex();
    for sym in &mut bundle.level3_symbols {
        sym.signature = sym.signature.as_deref().map(sanitize_untrusted_text);
        sym.docstring = sym.docstring.as_deref().map(sanitize_untrusted_text);
    }
    for ev in &mut bundle.level5_evidence {
        let sanitized = sanitize_untrusted_text(&ev.snippet);
        ev.snippet = wrap_untrusted_source(
            &nonce,
            &ev.file_path,
            &format!("{}-{}", ev.start_line, ev.end_line),
            &sanitized,
        );
    }

    let mut file_paths = std::collections::HashMap::with_capacity(state.summary.files.len());
    for f in &state.summary.files {
        file_paths.insert(f.semantic.file_id, f.relative_path.clone());
    }
    let seed_paths: Vec<String> = source_files.keys().cloned().collect();
    let seed_path_refs: Vec<&str> = seed_paths.iter().map(String::as_str).collect();
    let co_changes: Vec<CoChangeEdge> = state
        .storage
        .query_co_changes(&seed_path_refs, 1, 25)
        .unwrap_or_default()
        .into_iter()
        .map(|h| CoChangeEdge {
            file_a: h.source_file,
            file_b: h.coupled_file,
            weight: h.co_count,
        })
        .collect();
    let mut ppr_ranked = if !seed_ids.is_empty() {
        rank_graph_ppr(
            &state.graph,
            state.pipeline.interner(),
            &file_paths,
            &seed_ids,
            &co_changes,
            &PprRankConfig::default(),
        )
    } else {
        Vec::new()
    };
    if ppr_ranked.iter().any(|n| n.hop == 0) {
        let occ_reg = tarkik_language::LanguageRegistry::new();
        let mut digest_cache: std::collections::HashMap<
            String,
            Vec<tarkik_analyzer::SymbolOccDigest>,
        > = std::collections::HashMap::new();
        for node in ppr_ranked.iter_mut().filter(|n| n.hop == 0) {
            if !digest_cache.contains_key(&node.rel_path) {
                let d = source_files
                    .get(&node.rel_path)
                    .and_then(|s| {
                        tarkik_analyzer::extract_symbol_occ_digests_with_registry(
                            &occ_reg,
                            std::path::Path::new(&node.rel_path),
                            s.as_bytes(),
                        )
                        .ok()
                    })
                    .unwrap_or_default();
                digest_cache.insert(node.rel_path.clone(), d);
            }
            if let Some(digests) = digest_cache.get(&node.rel_path) {
                node.symbol_occ_hash = digests
                    .iter()
                    .find(|d| d.qualified_name == node.qualified_name || d.symbol_name == node.name)
                    .map(|d| d.blake3_16.clone());
            }
        }
    }
    let tarkik_dir = state.root_path.join(".tarkik");
    let ppr_pack = if !ppr_ranked.is_empty() || session_id.is_some() {
        pack_context_ppr(
            &tarkik_dir,
            "live",
            &ppr_ranked,
            &source_files,
            max_tokens,
            session_id,
            false,
            cache_mode,
        )
        .ok()
    } else {
        None
    };

    let next_cursor = if bundle.budget_report.is_truncated {
        bundle.next_item_key.as_deref().map(|key| {
            encode_signed_cursor(
                &ContextCursor {
                    repo_id: repo_id.clone(),
                    revision_hash: revision_hash.clone(),
                    query_hash: query_hash.clone(),
                    tier: 3,
                    next_item_key: key.to_string(),
                },
                &state.cursor_secret,
            )
        })
    } else {
        None
    };

    let req_context_id = args.get("context_id").and_then(|v| v.as_str());
    let delta_only = args
        .get("delta_only")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    // Lock ONLY to grab an immutable prior snapshot, then release before analysis.
    let prior_snapshot = req_context_id.and_then(|cid| {
        let mut cache = state.context_cache.lock();
        cache.get(cid, &state.root_path, &query_hash)
    });

    let mut symbol_hashes = std::collections::BTreeMap::new();
    for sym in &bundle.level3_symbols {
        let sig = sym.signature.as_deref().unwrap_or("");
        let doc = sym.docstring.as_deref().unwrap_or("");
        let digest = blake3::hash(format!("{}\0{}\0{}", sym.kind, sig, doc).as_bytes())
            .to_hex()
            .to_string();
        symbol_hashes.insert(sym.qualified_name.clone(), digest[..16].to_string());
    }
    let mut edge_set = std::collections::BTreeSet::new();
    for edge in &bundle.level4_relationships {
        edge_set.insert((
            edge.caller_name.clone(),
            edge.callee_name.clone(),
            edge.relationship.clone(),
        ));
    }
    let approx_bytes = symbol_hashes
        .iter()
        .map(|(k, v)| k.len() + v.len() + 16)
        .sum::<usize>()
        + edge_set
            .iter()
            .map(|(a, b, c)| a.len() + b.len() + c.len() + 24)
            .sum::<usize>();
    let (new_context_id, cache_status) = {
        let mut cache = state.context_cache.lock();
        let prefix = &revision_hash[..revision_hash.len().min(8)];
        let id = cache.next_id(prefix);
        let status = cache.insert(crate::state::ContextSnapshot {
            context_id: id.clone(),
            revision_hash: revision_hash.clone(),
            query_hash: query_hash.clone(),
            repo_root: state.root_path.clone(),
            created_at: std::time::Instant::now(),
            approx_bytes,
            symbol_hashes: symbol_hashes.clone(),
            edge_set: edge_set.clone(),
        });
        (id, status)
    };

    if delta_only {
        if let Some(prev) = prior_snapshot {
            let mut added_symbols = Vec::new();
            let mut modified_symbols = Vec::new();
            let mut unchanged_count = 0usize;
            for (k, v) in &symbol_hashes {
                match prev.symbol_hashes.get(k) {
                    None => added_symbols.push(k.clone()),
                    Some(old_v) if old_v != v => modified_symbols.push(k.clone()),
                    Some(_) => unchanged_count += 1,
                }
            }
            let removed_symbols: Vec<String> = prev
                .symbol_hashes
                .keys()
                .filter(|k| !symbol_hashes.contains_key(*k))
                .cloned()
                .collect();
            let added_edges: Vec<Value> = edge_set
                .difference(&prev.edge_set)
                .map(|(a, b, c)| json!({ "caller": a, "callee": b, "relationship": c }))
                .collect();
            let removed_edges: Vec<Value> = prev
                .edge_set
                .difference(&edge_set)
                .map(|(a, b, c)| json!({ "caller": a, "callee": b, "relationship": c }))
                .collect();

            return Ok(CallToolResult::json(&json!({
                "context_id": new_context_id,
                "previous_context_id": prev.context_id,
                "delta_status": "delta",
                "cache_status": cache_status,
                "query": bundle.query,
                "added_symbols": added_symbols,
                "modified_symbols": modified_symbols,
                "removed_symbols": removed_symbols,
                "added_edges": added_edges,
                "removed_edges": removed_edges,
                "unchanged_count": unchanged_count,
            }))?);
        }
    }

    let mut output = json!({
        "context_id": new_context_id,
        "cache_status": cache_status,
        "delta_status": if delta_only && req_context_id.is_some() {
            "cache_miss_full_bundle"
        } else {
            "full_bundle"
        },
        "query": bundle.query,
        "budget": {
            "max_tokens": bundle.budget_report.max_tokens,
            "estimated_tokens": bundle.budget_report.tokens_used,
            "estimated_tokens_used": bundle.budget_report.tokens_used,
            "tokens_remaining": bundle.budget_report.tokens_remaining,
            "is_truncated": bundle.budget_report.is_truncated,
            "next_cursor": next_cursor,
            "tier_breakdown": {
                "level1": bundle.budget_report.level1_tokens,
                "level2": bundle.budget_report.level2_tokens,
                "level3": bundle.budget_report.level3_tokens,
                "level4": bundle.budget_report.level4_tokens,
                "level5": bundle.budget_report.level5_tokens,
            }
        },
        "level_1_project": bundle.level1_overview,
        "level_2_modules": bundle.level2_files,
        "level_3_symbols": bundle.level3_symbols,
        "level_4_relationships": bundle.level4_relationships,
        "level_5_evidence": bundle.level5_evidence,
        "expansion_suggestions": bundle.expansion_suggestions,
    });
    if let Some(pack) = ppr_pack {
        if let Some(obj) = output.as_object_mut() {
            obj.insert(
                "ppr_pack".to_string(),
                json!({
                    "packed_markdown": sanitize_untrusted_text(&pack.packed_markdown),
                    "budget": pack.budget,
                    "session_id": pack.session_id,
                    "cache_mode": pack.cache_mode,
                    "invalidations": pack.invalidations,
                }),
            );
        }
    }

    Ok(CallToolResult::json(&output)?)
}

fn handle_grep_source(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let pattern = args
        .get("pattern")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let path_filter = args.get("path_filter").and_then(|v| v.as_str());
    let case_sensitive = args
        .get("case_sensitive")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let max_matches = args
        .get("max_matches")
        .and_then(|v| v.as_u64())
        .unwrap_or(50)
        .min(200) as usize;

    if pattern.is_empty() {
        return Ok(CallToolResult::error("Search pattern cannot be empty."));
    }

    let regex = match RegexBuilder::new(pattern)
        .case_insensitive(!case_sensitive)
        .build()
    {
        Ok(re) => re,
        Err(e) => {
            return Ok(CallToolResult::error(format!(
                "Invalid regex pattern '{pattern}': {e}"
            )))
        }
    };

    let mut matches = Vec::new();
    let normalized_filter = path_filter.map(|p| p.replace('\\', "/").to_lowercase());

    // Search all non-ignored, non-secret repository files (e.g. .js, .html, .css, .py, .rs)
    // rather than limiting grep_source to AST-parsed files in state.summary.files.
    let candidate_paths: Vec<String> =
        match tarkik_filesystem::RepositoryScanner::new().scan_metadata_only(&state.root_path) {
            Ok(entries) => entries.into_iter().map(|e| e.relative_path).collect(),
            Err(_) => state
                .summary
                .files
                .iter()
                .map(|f| f.relative_path.clone())
                .collect(),
        };

    for rel_path in candidate_paths {
        let rel_norm = rel_path.replace('\\', "/").to_lowercase();
        if let Some(ref filter) = normalized_filter {
            if !rel_norm.contains(filter) {
                continue;
            }
        }

        let canonical = match validate_workspace_path(&state.root_path, &rel_path, AccessMode::Read)
        {
            Ok(p) => p,
            Err(_) => continue,
        };

        let bytes = match std::fs::read(&canonical) {
            Ok(b) => b,
            Err(_) => continue,
        };
        if tarkik_filesystem::BinaryDetector::is_binary(&bytes) {
            continue;
        }
        let Ok(content) = std::str::from_utf8(&bytes) else {
            continue;
        };

        for (idx, line) in content.lines().enumerate() {
            if let Some(mat) = regex.find(line) {
                matches.push(json!({
                    "file_path": &rel_path,
                    "line_number": idx + 1,
                    "line_content": sanitize_untrusted_text(line.trim()),
                    "matched_text": sanitize_untrusted_text(mat.as_str()),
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

const BATCH_MAX_CALLS: usize = 10;
const BATCH_MAX_CONCURRENCY: usize = 4;
const BATCH_AGGREGATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

fn is_batch_allowed_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "get_project_overview"
            | "search_symbols"
            | "get_file_context"
            | "get_function_context"
            | "get_call_graph"
            | "get_dependencies"
            | "get_source_code"
            | "get_analysis_status"
            | "build_context"
            | "grep_source"
            | "analyze_change_impact"
            | "get_impact_analysis"
            | "verify_diff"
            | "export_handoff"
            | "explain_symbol"
            | "summarize_file"
    )
}

fn handle_batch_calls(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let Some(calls) = args.get("calls").and_then(|v| v.as_array()) else {
        return Ok(CallToolResult::error_with_guidance(
            "batch_calls requires an array parameter 'calls'.",
            true,
            Some("Provide calls: [{ name, arguments }]."),
            None,
        ));
    };
    if calls.len() > BATCH_MAX_CALLS {
        return Ok(CallToolResult::error_with_guidance(
            format!(
                "batch_calls supports at most {BATCH_MAX_CALLS} calls per request (got {}).",
                calls.len()
            ),
            true,
            Some("Split the batch into chunks of 10 or fewer read-only calls."),
            None,
        ));
    }

    let deadline = std::time::Instant::now() + BATCH_AGGREGATE_TIMEOUT;
    let mut results: Vec<Value> = Vec::with_capacity(calls.len());

    // Execute in bounded chunks of BATCH_MAX_CONCURRENCY, preserving input ordering.
    for chunk in calls.chunks(BATCH_MAX_CONCURRENCY) {
        if std::time::Instant::now() >= deadline {
            for item in chunk {
                let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                results.push(json!({
                    "name": name,
                    "isError": true,
                    "error": "Batch aggregate timeout exceeded",
                    "recoverable": true,
                    "retry_after_ms": 100
                }));
            }
            continue;
        }
        let chunk_results: Vec<Value> = std::thread::scope(|s| {
            let handles: Vec<_> = chunk
                .iter()
                .map(|item| {
                    s.spawn(move || {
                        let name = item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        if name == "batch_calls" {
                            return json!({
                                "name": name,
                                "isError": true,
                                "error": "Nested batch_calls are not allowed.",
                                "recoverable": true,
                            });
                        }
                        if name == "edit_lines" || name == "tarkik_edit" {
                            return json!({
                                "name": name,
                                "isError": true,
                                "error": format!("Mutating tool '{name}' is not allowed inside batch_calls."),
                                "recoverable": false,
                            });
                        }
                        if !is_batch_allowed_read_only_tool(&name) {
                            return json!({
                                "name": name,
                                "isError": true,
                                "error": format!("Tool '{name}' is not in the batch_calls read-only allowlist."),
                                "recoverable": true,
                            });
                        }
                        let sub_args = item.get("arguments").cloned().unwrap_or_else(|| json!({}));
                        match call_tool(state, &name, &sub_args) {
                            Ok(res) => json!({
                                "name": name,
                                "isError": res.is_error.unwrap_or(false),
                                "result": res,
                            }),
                            Err(err) => json!({
                                "name": name,
                                "isError": true,
                                "error": err.to_string(),
                                "recoverable": false,
                            }),
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| {
                    h.join().unwrap_or_else(|_| {
                        json!({
                            "isError": true,
                            "error": "Batch worker thread panicked",
                            "recoverable": false,
                        })
                    })
                })
                .collect()
        });
        results.extend(chunk_results);
    }

    Ok(CallToolResult::json(&json!({
        "count": results.len(),
        "results": results,
    }))?)
}

fn handle_explain_symbol(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let query = args
        .get("symbol_name")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let interner = state.pipeline.interner();
    let table = state.pipeline.symbol_table();

    let mut matched = None;
    table.for_each_record(|rec| {
        if matched.is_some() {
            return;
        }
        let qname = interner.resolve(rec.qualified_name);
        let name = interner.resolve(rec.name);
        if qname.as_deref() == Some(query) || name.as_deref() == Some(query) {
            matched = Some(rec.clone());
        }
    });

    let Some(rec) = matched else {
        return Ok(CallToolResult::error_with_guidance(
            format!("Symbol '{query}' not found."),
            true,
            Some("Use search_symbols to locate the exact symbol identifier."),
            None,
        ));
    };

    let name = interner.resolve(rec.name).unwrap_or_default().to_string();
    let qname = interner
        .resolve(rec.qualified_name)
        .unwrap_or_default()
        .to_string();
    let file_path = state
        .summary
        .files
        .iter()
        .find(|f| f.semantic.file_id == rec.file_id)
        .map(|f| f.relative_path.clone())
        .unwrap_or_default();

    let callers: Vec<String> = state
        .graph
        .get_callers(rec.id)
        .iter()
        .map(|e| {
            table
                .get(e.target)
                .and_then(|r| interner.resolve(r.qualified_name))
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unresolved".to_string())
        })
        .collect();
    let callees: Vec<String> = state
        .graph
        .get_callees(rec.id)
        .iter()
        .map(|e| {
            table
                .get(e.target)
                .and_then(|r| interner.resolve(r.qualified_name))
                .map(|s| s.to_string())
                .unwrap_or_else(|| "unresolved".to_string())
        })
        .collect();
    let has_cycle = state.cycles.iter().any(|c| c.contains(&rec.id));
    let line_count = if rec.span.start.line > 0 && rec.span.end.line >= rec.span.start.line {
        Some(rec.span.end.line - rec.span.start.line + 1)
    } else {
        None
    };

    let summary = format!(
        "{} `{}` ({}) in `{}` (lines {}..={}): {} caller(s), {} callee(s){}.",
        rec.kind.as_str(),
        qname,
        rec.visibility.as_str(),
        file_path,
        rec.span.start.line,
        rec.span.end.line,
        callers.len(),
        callees.len(),
        if has_cycle { ", in cycle" } else { "" }
    );

    let payload = json!({
        "summary": summary,
        "ast_facts": {
            "symbol_id": rec.id.as_u64(),
            "name": name,
            "qualified_name": qname,
            "kind": rec.kind.as_str(),
            "visibility": rec.visibility.as_str(),
            "file_path": file_path,
            "start_line": rec.span.start.line,
            "end_line": rec.span.end.line,
            "line_count": line_count,
            "signature": rec.signature.as_deref().map(sanitize_untrusted_text),
            "docstring": rec.docstring.as_deref().map(sanitize_untrusted_text),
            "confidence": rec.confidence.to_string().to_uppercase(),
        },
        "graph_facts": {
            "caller_count": callers.len(),
            "callee_count": callees.len(),
            "callers": callers,
            "callees": callees,
            "has_cycle": has_cycle,
            "complexity": "unavailable",
        }
    });

    Ok(CallToolResult::json(&payload)?)
}

fn handle_summarize_file(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let raw_path = args
        .get("file_path")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .replace('\\', "/");

    let Some(file) = state
        .summary
        .files
        .iter()
        .find(|f| f.relative_path.replace('\\', "/") == raw_path)
    else {
        return Ok(file_not_indexed_error(state, &raw_path));
    };

    let interner = state.pipeline.interner();
    let mut exported: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    let mut private: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();

    let mut total_symbols = 0usize;
    state.pipeline.symbol_table().for_each_record(|rec| {
        if rec.file_id == file.semantic.file_id {
            total_symbols += 1;
            let qname = interner
                .resolve(rec.qualified_name)
                .unwrap_or_default()
                .to_string();
            let bucket = if matches!(rec.visibility, tarkik_core::Visibility::Public) {
                &mut exported
            } else {
                &mut private
            };
            bucket
                .entry(rec.kind.as_str().to_string())
                .or_default()
                .push(qname);
        }
    });
    for vals in exported.values_mut().chain(private.values_mut()) {
        vals.sort();
    }

    let mut imports: Vec<String> = file.imports.iter().map(|i| i.module_path.clone()).collect();
    imports.sort();
    imports.dedup();

    let summary = format!(
        "`{}` ({:?}, {} lines): {} symbol(s) ({} exported kind(s), {} private kind(s)), {} import(s).",
        file.relative_path,
        file.language,
        file.line_count,
        total_symbols,
        exported.len(),
        private.len(),
        imports.len()
    );

    let payload = json!({
        "summary": summary,
        "file_path": file.relative_path,
        "language": format!("{:?}", file.language),
        "line_count": file.line_count,
        "total_symbols": total_symbols,
        "imports": imports,
        "exported_symbols": exported,
        "private_symbols": private,
    });

    Ok(CallToolResult::json(&payload)?)
}

fn handle_analyze_change_impact(state: &McpState, args: &Value) -> Result<CallToolResult> {
    let symbol_name = args.get("symbol_name").and_then(|v| v.as_str());
    let file_path = args.get("file_path").and_then(|v| v.as_str());
    let max_depth = args
        .get("max_depth")
        .and_then(|v| v.as_u64())
        .unwrap_or(5)
        .min(20) as usize;

    let analyzer = ImpactAnalyzer::new(
        &state.graph,
        state.pipeline.symbol_table(),
        state.pipeline.interner(),
        &state.summary.files,
        &state.cycles,
    );

    if let Some(sym) = symbol_name {
        match analyzer.analyze_symbol_by_name(sym, max_depth) {
            Ok(mut report) => {
                if let Ok(rows) = state
                    .storage
                    .query_runtime_coverage_for_paths(&[report.target_file.as_str()])
                {
                    let links: Vec<tarkik_impact::RuntimeCoverageLink> = rows
                        .into_iter()
                        .map(|r| tarkik_impact::RuntimeCoverageLink {
                            test_id: r.test_id,
                            rel_path: r.rel_path,
                            symbol_name: r.symbol_name,
                            hit_count: r.hit_count,
                        })
                        .collect();
                    ImpactAnalyzer::apply_runtime_coverage(&mut report, &links);
                }
                for loc in &mut report.suggested_edit_locations {
                    if let Ok(canonical) =
                        validate_workspace_path(&state.root_path, &loc.file_path, AccessMode::Read)
                    {
                        if let Ok(content) = std::fs::read_to_string(&canonical) {
                            let line_idx = (loc.start_line as usize).saturating_sub(1);
                            if let Some(line) = content.lines().nth(line_idx) {
                                loc.snippet = Some(sanitize_untrusted_text(line.trim()));
                            }
                        }
                    }
                }
                Ok(CallToolResult::json(&report)?)
            }
            Err(e) => Ok(CallToolResult::error(format!(
                "Impact analysis failed: {e}"
            ))),
        }
    } else if let Some(path) = file_path {
        match analyzer.analyze_file(path, max_depth) {
            Ok(mut report) => {
                if let Ok(rows) = state
                    .storage
                    .query_runtime_coverage_for_paths(&[report.file_path.as_str()])
                {
                    let links: Vec<tarkik_impact::RuntimeCoverageLink> = rows
                        .into_iter()
                        .map(|r| tarkik_impact::RuntimeCoverageLink {
                            test_id: r.test_id,
                            rel_path: r.rel_path,
                            symbol_name: r.symbol_name,
                            hit_count: r.hit_count,
                        })
                        .collect();
                    ImpactAnalyzer::apply_runtime_coverage_file(&mut report, &links);
                }
                Ok(CallToolResult::json(&report)?)
            }
            Err(e) => Ok(CallToolResult::error(format!(
                "Impact analysis failed: {e}"
            ))),
        }
    } else {
        Ok(CallToolResult::error(
            "Either 'symbol_name' or 'file_path' must be provided to analyze change impact.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn test_compact_toolset_schema_and_read_only_hints() {
        let ro_compact = list_tools_with_toolset(false, McpToolset::Compact);
        assert_eq!(ro_compact.len(), 3);
        let names: Vec<&str> = ro_compact.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["tarkik_explore", "tarkik_expand", "tarkik_verify"]
        );
        for t in &ro_compact {
            assert_eq!(
                t.annotations.as_ref().and_then(|a| a.read_only_hint),
                Some(true)
            );
        }

        // Write-enabled compact adds opt-in tarkik_edit (readOnlyHint: false) while keeping tarkik_verify read-only
        let rw_compact = list_tools_with_toolset(true, McpToolset::Compact);
        assert_eq!(rw_compact.len(), 4);
        assert_eq!(rw_compact[3].name, "tarkik_edit");
        assert_eq!(
            rw_compact[3]
                .annotations
                .as_ref()
                .and_then(|a| a.read_only_hint),
            Some(false)
        );
        assert_eq!(
            rw_compact[2]
                .annotations
                .as_ref()
                .and_then(|a| a.read_only_hint),
            Some(true)
        );

        // Verify substantial JSON schema byte reduction vs legacy (without nested queries bloat)
        let legacy_bytes = serde_json::to_vec(&list_tools_with_toolset(false, McpToolset::Legacy))
            .unwrap()
            .len();
        let compact_bytes = serde_json::to_vec(&ro_compact).unwrap().len();
        assert!(
            compact_bytes * 2 < legacy_bytes,
            "expected compact schema ({compact_bytes}B) < 50% of legacy ({legacy_bytes}B)"
        );
    }

    #[test]
    fn test_compact_toolset_rejects_legacy_names_and_validates_modes() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("lib.rs"),
            "pub fn parse() {}\npub fn helper() { parse(); }\n",
        )
        .unwrap();
        let state = McpState::initialize(dir.path(), None)
            .unwrap()
            .with_toolset(McpToolset::Compact);

        let legacy_res = call_tool(&state, "get_project_overview", &json!({})).unwrap();
        assert_eq!(legacy_res.is_error, Some(true));

        let missing_mode = call_tool(&state, "tarkik_expand", &json!({})).unwrap();
        assert_eq!(missing_mode.is_error, Some(true));

        let ok_overview =
            call_tool(&state, "tarkik_explore", &json!({ "mode": "overview" })).unwrap();
        assert_ne!(ok_overview.is_error, Some(true));

        let ok_disambig = call_tool(
            &state,
            "tarkik_expand",
            &json!({ "mode": "symbol", "target": "parse", "file_path": "lib.rs" }),
        )
        .unwrap();
        assert_ne!(ok_disambig.is_error, Some(true));

        let ok_handoff = call_tool(
            &state,
            "tarkik_verify",
            &json!({ "mode": "export_handoff" }),
        )
        .unwrap();
        assert_ne!(ok_handoff.is_error, Some(true));
    }

    #[test]
    fn test_schema_validation_enforces_all_registered_tools_and_constraints() {
        let dir = tempdir().unwrap();
        fs::write(
            dir.path().join("lib.rs"),
            "pub fn parse() {}\npub fn helper() { parse(); }\n",
        )
        .unwrap();
        let state = McpState::initialize_with_options(dir.path(), None, None, true).unwrap();

        // Missing required query
        let res = call_tool(&state, "search_symbols", &json!({})).unwrap();
        assert_eq!(res.is_error, Some(true));

        // Empty query (minLength: 1)
        let res = call_tool(&state, "search_symbols", &json!({ "query": "" })).unwrap();
        assert_eq!(res.is_error, Some(true));

        // Non-integer limit: string
        let res = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": "abc" }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // Non-integer limit: fractional float
        let res = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": 1.5 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // Out-of-bounds limit
        let res = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": 0 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": 101 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // Null value rejected when not allowed by schema
        let res = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": null }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // build_context max_tokens: -1 and max_depth: 0 / 999
        let res = call_tool(
            &state,
            "build_context",
            &json!({ "query": "parse", "max_tokens": -1 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "build_context",
            &json!({ "query": "parse", "max_depth": 0 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "build_context",
            &json!({ "query": "parse", "max_depth": 999 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // get_call_graph direction enum and max_depth bounds
        let res = call_tool(
            &state,
            "get_call_graph",
            &json!({ "symbol_name": "parse", "direction": "sideways" }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "get_call_graph",
            &json!({ "symbol_name": "parse", "max_depth": 0 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "get_call_graph",
            &json!({ "symbol_name": "parse", "max_depth": 999 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // grep_source empty pattern and invalid max_matches
        let res = call_tool(&state, "grep_source", &json!({ "pattern": "" })).unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "grep_source",
            &json!({ "pattern": "parse", "max_matches": 999 }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // Nested object & array items validation (verify_diff.expected_symbol_hashes & edit_lines.hunks)
        let res = call_tool(
            &state,
            "verify_diff",
            &json!({ "expected_symbol_hashes": [{ "file_path": "lib.rs" }] }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(&state, "verify_diff", &json!({ "paths": [123] })).unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "edit_lines",
            &json!({
                "file_path": "lib.rs",
                "hunks": [{ "from": "1:aaa", "replacement": "x", "bogus": true }]
            }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));
        let res = call_tool(
            &state,
            "edit_lines",
            &json!({
                "file_path": "lib.rs",
                "hunks": [{ "from": "1:aaa" }]
            }),
        )
        .unwrap();
        assert_eq!(res.is_error, Some(true));

        // Unknown additional property rejected
        let res = call_tool(&state, "get_project_overview", &json!({ "unexpected": 1 })).unwrap();
        assert_eq!(res.is_error, Some(true));

        // Verify valid calls still pass
        let ok_search = call_tool(
            &state,
            "search_symbols",
            &json!({ "query": "parse", "limit": 10 }),
        )
        .unwrap();
        assert_ne!(ok_search.is_error, Some(true));
        assert!(ok_search.structured_content.is_some());

        let ok_cg = call_tool(
            &state,
            "get_call_graph",
            &json!({ "symbol_name": "parse", "direction": "both", "max_depth": 2 }),
        )
        .unwrap();
        assert_ne!(ok_cg.is_error, Some(true));

        // Verify every registered tool schema (both Legacy and Compact) validates cleanly
        for toolset in [McpToolset::Legacy, McpToolset::Compact] {
            let tools = list_tools_with_toolset(true, toolset);
            assert!(!tools.is_empty());
            for tool in &tools {
                assert_eq!(tool.input_schema["type"], "object");
                // Any schema with required fields must reject empty object `{}`
                if tool
                    .input_schema
                    .get("required")
                    .and_then(|v| v.as_array())
                    .is_some_and(|r| !r.is_empty())
                {
                    assert!(
                        validate_value_against_schema(&json!({}), &tool.input_schema, "$").is_err(),
                        "Tool '{}' must reject missing required properties",
                        tool.name
                    );
                }
                // Any schema with additionalProperties: false must reject unknown field
                if tool.input_schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                    assert!(
                        validate_value_against_schema(
                            &json!({ "__nonexistent_field__": 1 }),
                            &tool.input_schema,
                            "$"
                        )
                        .is_err(),
                        "Tool '{}' must reject unknown properties",
                        tool.name
                    );
                }
            }
        }
    }

    #[test]
    fn test_build_context_cursor_validation_and_error_guidance() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join("alpha.py"),
            "def alpha_one(x: int) -> int:\n    return x + 1\n\ndef alpha_two(x: int) -> int:\n    return x + 2\n",
        )
        .expect("write py");
        let state = McpState::initialize(tmp.path(), None).expect("init state");

        // Invalid schema input returns recoverable guidance metadata
        let bad = call_tool(&state, "search_symbols", &json!({})).expect("call");
        assert_eq!(bad.is_error, Some(true));
        let sc = bad.structured_content.as_ref().expect("guidance");
        assert_eq!(sc["recoverable"], true);
        assert!(sc["suggested_fix"].is_string());

        // Tampered cursor rejected cleanly
        let tampered = call_tool(
            &state,
            "build_context",
            &json!({ "query": "alpha", "max_tokens": 200, "cursor": "deadbeef.0000" }),
        )
        .expect("call tampered");
        assert_eq!(tampered.is_error, Some(true));
        assert_eq!(
            tampered.structured_content.as_ref().unwrap()["recoverable"],
            true
        );

        // Fresh build_context exposes estimated_tokens and next_cursor key
        let ok = call_tool(
            &state,
            "build_context",
            &json!({ "query": "alpha", "max_tokens": 200 }),
        )
        .expect("call ok");
        assert!(ok.is_error.is_none());
        let val = ok.structured_content.expect("structured");
        assert!(val["budget"]["estimated_tokens"].is_u64());
        assert_eq!(
            val["budget"]["estimated_tokens"],
            val["budget"]["estimated_tokens_used"]
        );
        assert!(val["budget"].get("next_cursor").is_some());
    }

    #[test]
    fn test_explain_symbol_summarize_file_and_impact_locations() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join("lib.rs"),
            "pub fn helper(x: i32) -> i32 {\n    x + 1\n}\n\nfn internal_caller() -> i32 {\n    helper(1)\n}\n",
        )
        .expect("write rs");

        let state = McpState::initialize(tmp.path(), None).expect("init legacy");
        let exp1 = call_tool(
            &state,
            "explain_symbol",
            &json!({ "symbol_name": "helper" }),
        )
        .expect("explain 1");
        let exp2 = call_tool(
            &state,
            "explain_symbol",
            &json!({ "symbol_name": "helper" }),
        )
        .expect("explain 2");
        assert!(exp1.is_error.is_none());
        assert_eq!(exp1.structured_content, exp2.structured_content);
        let ev = exp1.structured_content.unwrap();
        assert_eq!(ev["ast_facts"]["visibility"], "Public");
        assert_eq!(ev["graph_facts"]["complexity"], "unavailable");

        let sum = call_tool(&state, "summarize_file", &json!({ "file_path": "lib.rs" }))
            .expect("summarize");
        assert!(sum.is_error.is_none());
        let sv = sum.structured_content.unwrap();
        assert_eq!(sv["total_symbols"], 2);
        assert!(sv["exported_symbols"].get("function").is_some());
        assert!(sv["private_symbols"].get("function").is_some());

        let impact = call_tool(
            &state,
            "analyze_change_impact",
            &json!({ "symbol_name": "helper", "max_depth": 3 }),
        )
        .expect("impact");
        assert!(impact.is_error.is_none());
        let iv = impact.structured_content.unwrap();
        let locs = iv["suggested_edit_locations"].as_array().unwrap();
        assert!(!locs.is_empty());
        assert_eq!(locs[0]["reason"], "target_definition");
        assert!(locs[0]["snippet"]
            .as_str()
            .unwrap()
            .contains("pub fn helper"));
        assert!(iv["safe_edit_pattern"].is_string());

        // Compact toolset exposes both modes through tarkik_expand
        let compact_state = McpState::initialize(tmp.path(), None)
            .expect("init compact")
            .with_toolset(McpToolset::Compact);
        let cexp = call_tool(
            &compact_state,
            "tarkik_expand",
            &json!({ "mode": "explain_symbol", "target": "helper" }),
        )
        .expect("compact explain");
        assert!(cexp.is_error.is_none());
        let csum = call_tool(
            &compact_state,
            "tarkik_expand",
            &json!({ "mode": "summarize_file", "target": "lib.rs" }),
        )
        .expect("compact summarize");
        assert!(csum.is_error.is_none());
    }

    #[test]
    fn test_phase3_context_delta_and_batch_calls() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join("mod.rs"),
            "pub fn alpha(x: i32) -> i32 { x + 1 }\npub fn beta(y: i32) -> i32 { alpha(y) }\n",
        )
        .expect("write rs");
        let state = McpState::initialize(tmp.path(), None).expect("init");

        // 1. Initial build_context issues context_id
        let first = call_tool(
            &state,
            "build_context",
            &json!({ "query": "alpha", "max_tokens": 1000 }),
        )
        .expect("first build_context");
        let fval = first.structured_content.unwrap();
        let cid1 = fval["context_id"].as_str().unwrap().to_string();
        assert_eq!(fval["delta_status"], "full_bundle");

        // 2. Delta query returns delta_status="delta" and a NEW context_id
        let second = call_tool(
            &state,
            "build_context",
            &json!({ "query": "alpha", "max_tokens": 1000, "context_id": cid1, "delta_only": true }),
        )
        .expect("delta build_context");
        let sval = second.structured_content.unwrap();
        assert_eq!(sval["delta_status"], "delta");
        assert_ne!(sval["context_id"].as_str().unwrap(), cid1);
        assert!(sval["added_symbols"].as_array().unwrap().is_empty());
        assert!(sval["modified_symbols"].as_array().unwrap().is_empty());

        // 3. Unknown context_id falls back cleanly to full bundle
        let miss = call_tool(
            &state,
            "build_context",
            &json!({ "query": "alpha", "max_tokens": 1000, "context_id": "ctx_missing", "delta_only": true }),
        )
        .expect("miss build_context");
        assert_eq!(
            miss.structured_content.unwrap()["delta_status"],
            "cache_miss_full_bundle"
        );

        // 4. batch_calls preserves input order, isolates errors, rejects nested & mutating
        let batch = call_tool(
            &state,
            "batch_calls",
            &json!({
                "calls": [
                    { "name": "get_project_overview", "arguments": {} },
                    { "name": "batch_calls", "arguments": { "calls": [] } },
                    { "name": "edit_lines", "arguments": { "file_path": "mod.rs" } },
                    { "name": "summarize_file", "arguments": { "file_path": "mod.rs" } }
                ]
            }),
        )
        .expect("batch");
        assert!(batch.is_error.is_none());
        let bval = batch.structured_content.unwrap();
        let results = bval["results"].as_array().unwrap();
        assert_eq!(results.len(), 4);
        assert_eq!(results[0]["name"], "get_project_overview");
        assert_eq!(results[0]["isError"], false);
        assert_eq!(results[1]["name"], "batch_calls");
        assert_eq!(results[1]["isError"], true);
        assert_eq!(results[2]["name"], "edit_lines");
        assert_eq!(results[2]["isError"], true);
        assert_eq!(results[3]["name"], "summarize_file");
        assert_eq!(results[3]["isError"], false);

        // 5. > 10 calls rejected cleanly
        let too_many: Vec<Value> = (0..11)
            .map(|_| json!({ "name": "get_project_overview", "arguments": {} }))
            .collect();
        let rejected =
            call_tool(&state, "batch_calls", &json!({ "calls": too_many })).expect("too many");
        assert_eq!(rejected.is_error, Some(true));
    }

    #[test]
    fn test_file_not_indexed_distinguishes_missing_grammar_from_missing_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            tmp.path().join("Component.tsx"),
            "export function App() { return <div>नमस्ते</div>; }\n",
        )
        .expect("write tsx");
        let state = McpState::initialize(tmp.path(), None).expect("init");

        // Truly missing file
        let missing = call_tool(
            &state,
            "get_file_context",
            &json!({ "file_path": "does_not_exist.py" }),
        )
        .expect("missing");
        assert_eq!(missing.is_error, Some(true));
        let missing_txt = missing.structured_content.unwrap()["error"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(missing_txt.contains("not found in analyzed repository"));

        // Existing .tsx file (when bundled-extra-langs is disabled, explains missing grammar clearly)
        #[cfg(not(feature = "bundled-extra-langs"))]
        {
            let tsx_res = call_tool(
                &state,
                "get_file_context",
                &json!({ "file_path": "Component.tsx" }),
            )
            .expect("tsx file_context");
            assert_eq!(tsx_res.is_error, Some(true));
            let txt = tsx_res.structured_content.unwrap()["error"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(txt.contains("exists on disk"));
            assert!(txt.contains("bundled-extra-langs"));
        }
    }
}
