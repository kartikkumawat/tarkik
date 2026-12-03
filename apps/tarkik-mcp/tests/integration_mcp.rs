//! Comprehensive integration test suite for TarkikGraph MCP Server (Phase 6).
//!
//! Validates:
//! - `TC-MCP-01`: Handshake protocol (`initialize`, `notifications/initialized`, `ping`).
//! - `TC-MCP-02`: Tools list discovery (`tools/list`).
//! - `TC-MCP-03`: Level 1 project overview tool execution (`get_project_overview`).
//! - `TC-MCP-04`: Level 3 symbol search with confidence tiers (`search_symbols`).
//! - `TC-MCP-05`: Level 2 module & file context extraction (`get_file_context`).
//! - `TC-MCP-06`: Level 3 function context & Level 4 call graph BFS (`get_function_context`, `get_call_graph`).
//! - `TC-MCP-07`: Level 5 source code evidence extraction & path traversal defense (`get_source_code`).
//! - `TC-MCP-08`: Token-budget progressive context bundle generation (`build_context`).

use serde_json::{json, Value};
use std::sync::Arc;
use tempfile::tempdir;

use tarkik_mcp::{McpServer, McpState};

fn setup_test_sandbox() -> (tempfile::TempDir, Arc<McpServer>) {
    let tmp = tempdir().expect("Failed to create temporary directory");
    let src_dir = tmp.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();

    let lib_rs = r#"
/// Authoritative billing calculation module.
pub struct OrderCalculator;

impl OrderCalculator {
    /// Computes total order balance including tax.
    pub fn compute_total(subtotal: f64, tax_rate: f64) -> f64 {
        let tax = Self::calculate_tax(subtotal, tax_rate);
        subtotal + tax
    }

    /// Internal tax sub-routine.
    pub fn calculate_tax(subtotal: f64, tax_rate: f64) -> f64 {
        subtotal * tax_rate
    }
}
"#;
    std::fs::write(src_dir.join("lib.rs"), lib_rs).unwrap();

    let main_rs = r#"
use crate::lib::OrderCalculator;

fn main() {
    let order_total = OrderCalculator::compute_total(100.0, 0.05);
    println!("Total: {}", order_total);
}
"#;
    std::fs::write(src_dir.join("main.rs"), main_rs).unwrap();

    let state =
        McpState::initialize(tmp.path(), None).expect("Failed to initialize test MCP state");
    let server = Arc::new(McpServer::new(Arc::new(state)));
    (tmp, server)
}

#[test]
fn test_mcp_handshake_and_ping() {
    let (_tmp, server) = setup_test_sandbox();

    // 1. initialize request
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "test-agent", "version": "1.0" }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&init_req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], 1);
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(resp["result"]["serverInfo"]["name"], "tarkik-mcp");
    assert!(resp["result"]["capabilities"]["tools"].is_object());

    // 2. initialized notification -> should yield None (no response for notifications)
    let notif = json!({
        "jsonrpc": "2.0",
        "method": "notifications/initialized"
    });
    let notif_resp = server.handle_line(&serde_json::to_string(&notif).unwrap());
    assert!(notif_resp.is_none());

    // 3. ping request
    let ping_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "ping"
    });
    let ping_resp_str = server
        .handle_line(&serde_json::to_string(&ping_req).unwrap())
        .unwrap();
    let ping_resp: Value = serde_json::from_str(&ping_resp_str).unwrap();
    assert_eq!(ping_resp["id"], 2);
    assert!(ping_resp["result"].is_object());
}

#[test]
fn test_mcp_tools_list() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 10,
        "method": "tools/list"
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    let tools = resp["result"]["tools"]
        .as_array()
        .expect("Tools must be an array");
    assert_eq!(tools.len(), 13);

    let tool_names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(tool_names.contains(&"get_project_overview"));
    assert!(tool_names.contains(&"search_symbols"));
    assert!(tool_names.contains(&"get_file_context"));
    assert!(tool_names.contains(&"get_function_context"));
    assert!(tool_names.contains(&"get_call_graph"));
    assert!(tool_names.contains(&"get_dependencies"));
    assert!(tool_names.contains(&"get_source_code"));
    assert!(tool_names.contains(&"get_analysis_status"));
    assert!(tool_names.contains(&"build_context"));
    assert!(tool_names.contains(&"grep_source"));
    assert!(tool_names.contains(&"analyze_change_impact"));
}

#[test]
fn test_mcp_tool_get_project_overview() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 20,
        "method": "tools/call",
        "params": {
            "name": "get_project_overview",
            "arguments": {}
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let overview: Value = serde_json::from_str(text).unwrap();

    assert_eq!(overview["source_files_analyzed"], 2);
    assert!(overview["total_lines_analyzed"].as_u64().unwrap() > 0);
    assert!(overview["total_symbols_indexed"].as_u64().unwrap() >= 3);
    assert!(overview["storage_checkpoint"]["uncompressed_size_kb"].is_string());
}

#[test]
fn test_mcp_tool_search_symbols() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "compute_total"
            }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let data: Value = serde_json::from_str(text).unwrap();

    let symbols = data["symbols"].as_array().unwrap();
    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0]["name"], "compute_total");
    assert_eq!(symbols[0]["kind"], "method");
    assert_eq!(symbols[0]["confidence"], "Confirmed");
}

#[test]
fn test_mcp_tool_get_file_context() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 40,
        "method": "tools/call",
        "params": {
            "name": "get_file_context",
            "arguments": {
                "file_path": "src/lib.rs"
            }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let data: Value = serde_json::from_str(text).unwrap();

    assert_eq!(data["language"], "rust");
    assert_eq!(data["syntax_errors"], 0);
    let symbols = data["symbols"].as_array().unwrap();
    assert!(symbols.len() >= 2);
}

#[test]
fn test_mcp_tool_get_function_context_and_call_graph() {
    let (_tmp, server) = setup_test_sandbox();

    // 1. get_function_context
    let fn_req = json!({
        "jsonrpc": "2.0",
        "id": 50,
        "method": "tools/call",
        "params": {
            "name": "get_function_context",
            "arguments": {
                "symbol_name": "compute_total"
            }
        }
    });

    let fn_resp_str = server
        .handle_line(&serde_json::to_string(&fn_req).unwrap())
        .unwrap();
    let fn_resp: Value = serde_json::from_str(&fn_resp_str).unwrap();
    let fn_data: Value =
        serde_json::from_str(fn_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    let results = fn_data["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["name"], "compute_total");

    // 2. get_call_graph
    let cg_req = json!({
        "jsonrpc": "2.0",
        "id": 51,
        "method": "tools/call",
        "params": {
            "name": "get_call_graph",
            "arguments": {
                "symbol_name": "compute_total",
                "direction": "callees",
                "max_depth": 2
            }
        }
    });

    let cg_resp_str = server
        .handle_line(&serde_json::to_string(&cg_req).unwrap())
        .unwrap();
    let cg_resp: Value = serde_json::from_str(&cg_resp_str).unwrap();
    let cg_data: Value =
        serde_json::from_str(cg_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    assert_eq!(cg_data["root_symbol"], "compute_total");
    assert_eq!(cg_data["direction"], "callees");
}

#[test]
fn test_mcp_tool_get_source_code_and_path_defense() {
    let (_tmp, server) = setup_test_sandbox();

    // Path traversal attack attempt -> must be blocked
    let bad_req = json!({
        "jsonrpc": "2.0",
        "id": 60,
        "method": "tools/call",
        "params": {
            "name": "get_source_code",
            "arguments": {
                "file_path": "../escape.rs"
            }
        }
    });

    let bad_resp_str = server
        .handle_line(&serde_json::to_string(&bad_req).unwrap())
        .unwrap();
    let bad_resp: Value = serde_json::from_str(&bad_resp_str).unwrap();
    assert_eq!(bad_resp["result"]["isError"], true);

    // Legitimate line slice request
    let good_req = json!({
        "jsonrpc": "2.0",
        "id": 61,
        "method": "tools/call",
        "params": {
            "name": "get_source_code",
            "arguments": {
                "file_path": "src/lib.rs",
                "start_line": 2,
                "end_line": 5
            }
        }
    });

    let good_resp_str = server
        .handle_line(&serde_json::to_string(&good_req).unwrap())
        .unwrap();
    let good_resp: Value = serde_json::from_str(&good_resp_str).unwrap();
    let good_data: Value =
        serde_json::from_str(good_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    assert_eq!(good_data["start_line"], 2);
    assert_eq!(good_data["end_line"], 5);
    assert!(good_data["content_hash"].is_string());
    assert!(good_data["source"]
        .as_str()
        .unwrap()
        .contains("OrderCalculator"));
}

#[test]
fn test_mcp_tool_build_context_token_budget() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 70,
        "method": "tools/call",
        "params": {
            "name": "build_context",
            "arguments": {
                "query": "OrderCalculator",
                "max_tokens": 1500,
                "max_depth": 2
            }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();

    let text = resp["result"]["content"][0]["text"].as_str().unwrap();
    let bundle: Value = serde_json::from_str(text).unwrap();

    assert_eq!(bundle["query"], "OrderCalculator");
    let used = bundle["budget"]["estimated_tokens_used"].as_u64().unwrap();
    assert!(used <= 1500);

    // Verify all 4 retrieved context levels
    assert!(bundle["level_1_project"].is_object());
    assert!(bundle["level_2_modules"].is_array());
    assert!(bundle["level_3_symbols"].is_array());
    assert!(bundle["level_4_relationships"].is_array());
}

#[test]
fn test_mcp_tool_search_symbols_regex_and_or_conditions() {
    let (_tmp, server) = setup_test_sandbox();

    // 1. Regex search: "compute_.*"
    let regex_req = json!({
        "jsonrpc": "2.0",
        "id": 80,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "compute_.*",
                "is_regex": true
            }
        }
    });
    let resp_str = server
        .handle_line(&serde_json::to_string(&regex_req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();
    let data: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let symbols = data["symbols"].as_array().unwrap();
    assert!(!symbols.is_empty());
    assert_eq!(symbols[0]["name"], "compute_total");

    // 2. Boolean OR search: "compute_total OR nonexistent_func"
    let or_req = json!({
        "jsonrpc": "2.0",
        "id": 81,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "compute_total OR nonexistent_func"
            }
        }
    });
    let resp_str = server
        .handle_line(&serde_json::to_string(&or_req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();
    let data: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let symbols = data["symbols"].as_array().unwrap();
    assert_eq!(symbols.len(), 1);
    assert_eq!(symbols[0]["name"], "compute_total");

    // 3. Docstring natural language search: "billing calculation"
    let doc_req = json!({
        "jsonrpc": "2.0",
        "id": 82,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": {
                "query": "billing calculation",
                "search_docstrings": true
            }
        }
    });
    let resp_str = server
        .handle_line(&serde_json::to_string(&doc_req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();
    let data: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let symbols = data["symbols"].as_array().unwrap();
    assert!(!symbols.is_empty());
    assert_eq!(symbols[0]["name"], "OrderCalculator");
}

#[test]
fn test_mcp_tool_grep_source() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 90,
        "method": "tools/call",
        "params": {
            "name": "grep_source",
            "arguments": {
                "pattern": "fn\\s+compute_total",
                "path_filter": "lib.rs"
            }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();
    let data: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    let matches = data["matches"].as_array().unwrap();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["line_number"], 7);
    assert!(matches[0]["line_content"]
        .as_str()
        .unwrap()
        .contains("pub fn compute_total"));
}

#[test]
fn test_mcp_tool_analyze_change_impact() {
    let (_tmp, server) = setup_test_sandbox();

    let req = json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "tools/call",
        "params": {
            "name": "analyze_change_impact",
            "arguments": {
                "symbol_name": "compute_total",
                "max_depth": 3
            }
        }
    });

    let resp_str = server
        .handle_line(&serde_json::to_string(&req).unwrap())
        .unwrap();
    let resp: Value = serde_json::from_str(&resp_str).unwrap();
    let data: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();

    assert_eq!(data["target_name"], "compute_total");
    assert!(data["risk_score"].as_f64().unwrap() > 0.0);
    assert!(data["summary"].as_str().unwrap().contains("compute_total"));
}

#[test]
fn test_mcp_malformed_json_rpc_fuzzing() {
    let (_tmp, server) = setup_test_sandbox();

    let fuzz_cases = [
        "",
        "   \t\n  ",
        "not json at all",
        "{malformed_json",
        "{\"jsonrpc\": \"1.0\", \"id\": 1, \"method\": \"tools/list\"}",
        "{\"jsonrpc\": \"2.0\", \"id\": 2, \"method\": \"nonexistent/method\"}",
        "{\"jsonrpc\": \"2.0\", \"id\": 3, \"method\": \"tools/call\", \"params\": {\"name\": \"unknown_tool\"}}",
        "{\"jsonrpc\": \"2.0\", \"id\": 4, \"method\": \"tools/call\", \"params\": null}",
        "{\"jsonrpc\": \"2.0\", \"id\": 5, \"method\": \"tools/call\", \"params\": {\"name\": \"get_source_code\", \"arguments\": {\"file_path\": \"../../../../etc/passwd\"}}}",
    ];

    for case in fuzz_cases {
        let outcome = server.handle_line(case);
        if let Some(resp_str) = outcome {
            let parsed: Result<Value, _> = serde_json::from_str(&resp_str);
            assert!(parsed.is_ok(), "Response must be valid JSON: {resp_str}");
        }
    }
}

#[test]
fn test_mcp_control_plane_storm_crlf_line_hashes_verify_and_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("src")).unwrap();

    // Write CRLF Rust files with a call edge (helper.rs <- main.rs)
    std::fs::write(
        root.join("src/helper.rs"),
        "pub fn tax_rate() -> u32 {\r\n    10\r\n}\r\n",
    )
    .unwrap();
    std::fs::write(
        root.join("src/main.rs"),
        "mod helper;\r\npub fn total() -> u32 {\r\n    helper::tax_rate() + 5\r\n}\r\n",
    )
    .unwrap();

    // 1. Read-only mode omits edit_lines (13 tools)
    let ro_state = Arc::new(McpState::initialize(root, None).unwrap());
    let ro_server = McpServer::new(ro_state);
    let list_req = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let list_resp: Value =
        serde_json::from_str(&ro_server.handle_line(&list_req.to_string()).unwrap()).unwrap();
    let ro_tools = list_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(ro_tools.len(), 13);
    assert!(!ro_tools.iter().any(|t| t["name"] == "edit_lines"));

    // 2. Write mode exposes edit_lines (14 tools)
    let rw_state = Arc::new(McpState::initialize_with_options(root, None, None, true).unwrap());
    let rw_server = McpServer::new(rw_state);
    let rw_list: Value =
        serde_json::from_str(&rw_server.handle_line(&list_req.to_string()).unwrap()).unwrap();
    let rw_tools = rw_list["result"]["tools"].as_array().unwrap();
    assert_eq!(rw_tools.len(), 14);
    assert!(rw_tools.iter().any(|t| t["name"] == "edit_lines"));

    // 3. Read helper.rs & main.rs via get_source_code + get_function_context -> 3-char hashes + read_set
    let src_req = json!({
        "jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":"get_source_code","arguments":{"file_path":"src/helper.rs"}}
    });
    let src_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&src_req.to_string()).unwrap()).unwrap();
    let src_data: Value =
        serde_json::from_str(src_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let line2 = src_data["source"]
        .as_str()
        .unwrap()
        .lines()
        .nth(1)
        .unwrap()
        .to_string();
    let line2_ref = line2.split('|').next().unwrap().to_string();
    assert!(line2_ref.starts_with("2:") && line2_ref.len() == 5);

    let fn_req = json!({
        "jsonrpc":"2.0","id":3,"method":"tools/call",
        "params":{"name":"get_function_context","arguments":{"symbol_name":"total"}}
    });
    let fn_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&fn_req.to_string()).unwrap()).unwrap();
    let fn_data: Value =
        serde_json::from_str(fn_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    let main_from = fn_data["results"][0]["span"]["from"]
        .as_str()
        .unwrap()
        .to_string();

    // 4. Self-edit sequence: edit helper.rs (CRLF preserved) then edit main.rs (no self-lockout!)
    let edit_helper = json!({
        "jsonrpc":"2.0","id":4,"method":"tools/call",
        "params":{"name":"edit_lines","arguments":{
            "file_path":"src/helper.rs",
            "from": line2_ref,
            "to": line2_ref,
            "replacement": "    20"
        }}
    });
    let edit_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&edit_helper.to_string()).unwrap()).unwrap();
    let edit_data: Value =
        serde_json::from_str(edit_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(edit_data["applied"], true);
    assert_eq!(edit_data["line_ending"], "CRLF");
    let raw_helper = std::fs::read_to_string(root.join("src/helper.rs")).unwrap();
    assert!(raw_helper.contains("\r\n") && raw_helper.contains("20"));

    // 5. Wrong line hash is rejected without modifying disk
    let bad_hash_edit = json!({
        "jsonrpc":"2.0","id":5,"method":"tools/call",
        "params":{"name":"edit_lines","arguments":{
            "file_path":"src/main.rs",
            "from": "2:000",
            "to": "2:000",
            "replacement": "pub fn broken() {}"
        }}
    });
    let bad_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&bad_hash_edit.to_string()).unwrap()).unwrap();
    let bad_data: Value =
        serde_json::from_str(bad_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(bad_data["applied"], false);

    // 6. External mutation of 2-hop dependency helper.rs rejects edit_lines on main.rs until refresh_read_set: true
    std::fs::write(
        root.join("src/helper.rs"),
        "pub fn tax_rate() -> u32 {\r\n    30\r\n}\r\n",
    )
    .unwrap();
    let stale_edit = json!({
        "jsonrpc":"2.0","id":6,"method":"tools/call",
        "params":{"name":"edit_lines","arguments":{
            "file_path":"src/main.rs",
            "from": main_from,
            "to": main_from,
            "replacement": "pub fn total() -> u32 {"
        }}
    });
    let stale_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&stale_edit.to_string()).unwrap()).unwrap();
    let stale_data: Value =
        serde_json::from_str(stale_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(stale_data["applied"], false);
    assert!(stale_data["stale_dependencies"].as_array().unwrap().len() == 1);

    let recover_edit = json!({
        "jsonrpc":"2.0","id":7,"method":"tools/call",
        "params":{"name":"edit_lines","arguments":{
            "file_path":"src/main.rs",
            "from": main_from,
            "to": main_from,
            "replacement": "pub fn total() -> u32 {",
            "refresh_read_set": true
        }}
    });
    let rec_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&recover_edit.to_string()).unwrap()).unwrap();
    let rec_text = rec_resp["result"]["content"][0]["text"].as_str().unwrap();
    let rec_data: Value = serde_json::from_str(rec_text)
        .unwrap_or_else(|e| panic!("Expected JSON from recover_edit, got '{rec_text}': {e}"));
    assert_eq!(rec_data["applied"], true);

    // 7. verify_diff + export_handoff
    let verify_req = json!({
        "jsonrpc":"2.0","id":8,"method":"tools/call",
        "params":{"name":"verify_diff","arguments":{"mode":"verify","paths":["src/helper.rs"]}}
    });
    let verify_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&verify_req.to_string()).unwrap()).unwrap();
    let verify_data: Value = serde_json::from_str(
        verify_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(verify_data["hard_errors"], 0);

    let handoff_req = json!({
        "jsonrpc":"2.0","id":9,"method":"tools/call",
        "params":{"name":"export_handoff","arguments":{"paths":["src/helper.rs"]}}
    });
    let handoff_resp: Value =
        serde_json::from_str(&rw_server.handle_line(&handoff_req.to_string()).unwrap()).unwrap();
    let handoff_text = handoff_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(handoff_text.len() < 2400, "handoff exceeded ~600 tokens");
}
