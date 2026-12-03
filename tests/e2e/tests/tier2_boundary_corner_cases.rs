use reqwest::Method;
use tarkik_e2e::cli_client::TarkikCliRunner;
use tarkik_e2e::fixtures::FixtureRepo;
use tarkik_e2e::http_client::{TarkikHttpClient, TarkikSseStream};
use tarkik_e2e::mcp_client::TarkikMcpClient;
use tarkik_explorer::{ExplorerEngine, ExplorerServer};

// ============================================================================
// CLI BOUNDARY & ERROR TESTS (CLI-T2-01 to CLI-T2-15)
// ============================================================================

#[test]
fn test_cli_t2_01_non_existent_directory() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["/this/path/does/not/exist/anywhere"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Target directory does not exist or is not a directory");
}

#[test]
fn test_cli_t2_02_target_path_pointing_to_file() {
    let fixture = FixtureRepo::minimal_python();
    let file_path = fixture.path().join("main.py");
    let runner = TarkikCliRunner::new();
    let out = runner.run([file_path.to_str().unwrap()]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Target directory does not exist or is not a directory");
}

#[test]
fn test_cli_t2_03_empty_repository_scan() {
    let fixture = FixtureRepo::empty();
    let runner = TarkikCliRunner::new();
    let out = runner.run([fixture.path().to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("0 files discovered");
    out.assert_stdout_contains("Symbols indexed:");
}

#[test]
fn test_cli_t2_04_empty_repository_audit() {
    let fixture = FixtureRepo::empty();
    let runner = TarkikCliRunner::new();
    let out = runner.run(["audit", fixture.path().to_str().unwrap(), "--json"]);
    out.assert_success();
    let val: serde_json::Value = out.json().expect("audit json");
    assert_eq!(val["files_analyzed"], 0);
    assert_eq!(val["lines_analyzed"], 0);
    assert_eq!(val["health_score"], 100.0);
    assert_eq!(val["suggestions"].as_array().unwrap().len(), 0);
}

#[test]
fn test_cli_t2_05_syntax_error_in_source_file() {
    let fixture = FixtureRepo::empty();
    fixture.add_file("broken.py", "def unclosed_syntax_fn(\n   let a = ");
    let runner = TarkikCliRunner::new();
    let out = runner.run([fixture.path().to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("Syntax errors:");
}

#[test]
fn test_cli_t2_06_unrecognized_root_flag() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["--bogus-option"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Unknown option '--bogus-option'");
    out.assert_stderr_contains("Run 'tarkik --help' for usage");
}

#[test]
fn test_cli_t2_07_unrecognized_audit_flag() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["audit", "--bogus"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Unknown option '--bogus'");
}

#[test]
fn test_cli_t2_08_missing_required_argument_for_impact() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["impact"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Missing <SYMBOL_OR_FILE> after 'impact'");
}

#[test]
fn test_cli_t2_09_invalid_severity_level() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run([
        "audit",
        fixture.path().to_str().unwrap(),
        "--min-severity",
        "invalid_level",
    ]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Invalid severity 'invalid_level'");
}

#[test]
fn test_cli_t2_10_out_of_bounds_tcp_port() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["ui", "--port", "99999"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Invalid port '99999'");
}

#[test]
fn test_cli_t2_11_non_numeric_tcp_port() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["ui", "--port", "abc"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Invalid port 'abc'");
}

#[test]
fn test_cli_t2_12_zero_traversal_depth() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["ui", "--depth", "0"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Depth must be at least 1");
}

#[test]
fn test_cli_t2_13_multiple_unexpected_positional_arguments() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["arg1", "arg2"]);
    out.assert_failure();
    out.assert_exit_code(1);
    out.assert_stderr_contains("Unexpected argument 'arg2'");
}

#[test]
fn test_cli_t2_14_querying_non_existent_symbol_in_impact() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run([
        "impact",
        "NonExistentSymbol",
        fixture.path().to_str().unwrap(),
    ]);
    // Per Explorer findings, impact pipeline catches the symbol not found error, prints to stderr, and exits 0
    out.assert_success();
    out.assert_stderr_contains("Target symbol not found: NonExistentSymbol");
}

#[test]
fn test_cli_t2_15_missing_profiler_log_file() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["profile-report", "--log", "nonexistent_profile.jsonl"]);
    out.assert_success();
    out.assert_stdout_contains("No profile log file found at this location");
}

// ============================================================================
// MCP BOUNDARIES & ERROR CONTRACT TESTS (MCP-T2-01 to MCP-T2-12)
// ============================================================================

#[test]
fn test_mcp_t2_01_unregistered_method() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .send_request("nonexistent/method", serde_json::json!({}))
        .expect("resp");
    assert_eq!(resp["error"]["code"], -32601, "METHOD_NOT_FOUND error code");
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("not found"));
    client.kill();
}

#[test]
fn test_mcp_t2_02_malformed_non_json_input() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    client
        .send_raw_line("this is definitely not json")
        .expect("send raw");
    let resp_line = client.read_raw_line().expect("read line");
    let resp: serde_json::Value = serde_json::from_str(&resp_line).expect("parse json");
    assert_eq!(resp["error"]["code"], -32700, "PARSE_ERROR error code");
    client.kill();
}

#[test]
fn test_mcp_t2_03_batch_json_rpc_array_request() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    client
        .send_raw_line(r#"[{"jsonrpc": "2.0", "id": 1, "method": "ping"}]"#)
        .expect("send batch");
    let resp_line = client.read_raw_line().expect("read line");
    let resp: serde_json::Value = serde_json::from_str(&resp_line).expect("parse json");
    assert_eq!(
        resp["error"]["code"], -32700,
        "Batch requests rejected by line-framing parser"
    );
    client.kill();
}

#[test]
fn test_mcp_t2_04_missing_params_in_tools_call() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    // Send tools/call with id but without params
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "tools/call"
    });
    client
        .send_raw_line(&serde_json::to_string(&req).unwrap())
        .expect("send");
    let resp_line = client.read_raw_line().expect("read");
    let resp: serde_json::Value = serde_json::from_str(&resp_line).expect("parse");
    assert_eq!(resp["error"]["code"], -32602, "INVALID_PARAMS error code");
    client.kill();
}

#[test]
fn test_mcp_t2_05_missing_name_in_tools_call() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let req = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 100,
        "method": "tools/call",
        "params": {
            "arguments": {}
        }
    });
    client
        .send_raw_line(&serde_json::to_string(&req).unwrap())
        .expect("send");
    let resp_line = client.read_raw_line().expect("read");
    let resp: serde_json::Value = serde_json::from_str(&resp_line).expect("parse");
    assert_eq!(resp["error"]["code"], -32602, "INVALID_PARAMS error code");
    client.kill();
}

#[test]
fn test_mcp_t2_06_unknown_tool_name() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .tools_call("nonexistent_tool_xyz", serde_json::json!({}))
        .expect("resp");
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Unknown tool"));
    client.kill();
}

#[test]
fn test_mcp_t2_07_path_traversal_attack() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .tools_call(
            "get_source_code",
            serde_json::json!({ "file_path": "../../etc/passwd" }),
        )
        .expect("resp");
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Invalid path"));
    client.kill();
}

#[test]
fn test_mcp_t2_08_forbidden_null_byte_in_path() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .tools_call(
            "get_source_code",
            serde_json::json!({ "file_path": "main\0.py" }),
        )
        .expect("resp");
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Invalid path"));
    client.kill();
}

#[test]
fn test_mcp_t2_09_alternate_data_stream_colon() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .tools_call(
            "get_source_code",
            serde_json::json!({ "file_path": "main.py:stream" }),
        )
        .expect("resp");
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("Invalid path"));
    client.kill();
}

#[test]
fn test_mcp_t2_10_empty_search_query_string() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call("search_symbols", serde_json::json!({ "query": "" }))
        .expect("resp");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val.get("total_matches").is_some());
    assert!(val.get("symbols").is_some());
    client.kill();
}

#[test]
fn test_mcp_t2_11_empty_grep_regex_pattern() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client
        .tools_call("grep_source", serde_json::json!({ "pattern": "" }))
        .expect("resp");
    assert_eq!(resp["result"]["isError"], true);
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("cannot be empty"));
    client.kill();
}

#[test]
fn test_mcp_t2_12_extreme_parameter_clamping() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    // 1,000,000 token budget must clamp to 16,000 max
    let resp_ctx = client
        .tools_call(
            "build_context",
            serde_json::json!({ "query": "greet", "max_tokens": 1_000_000, "max_depth": 99 }),
        )
        .expect("call build_context");
    let text = resp_ctx["result"]["content"][0]["text"]
        .as_str()
        .expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["budget"]["max_tokens"], 16_000);

    // Call graph depth 99 must clamp to 5
    let resp_cg = client
        .tools_call(
            "get_call_graph",
            serde_json::json!({ "symbol_name": "greet", "max_depth": 99 }),
        )
        .expect("call get_call_graph");
    let cg_text = resp_cg["result"]["content"][0]["text"]
        .as_str()
        .expect("cg text");
    let cg_val: serde_json::Value = serde_json::from_str(cg_text).expect("parsed json");
    assert_eq!(cg_val["max_depth"], 5);

    client.kill();
}

// ============================================================================
// HTTP/SSE BOUNDARIES & CAPACITY CLAMPING TESTS (HTTP-T2-01 to HTTP-T2-08)
// ============================================================================

#[test]
fn test_http_t2_01_empty_repository_exploration() {
    let fixture = FixtureRepo::empty();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open engine on empty repo");
    let server = ExplorerServer::start(engine, 0).expect("start server");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let health: serde_json::Value = client.get_json("/health").expect("health");
    assert_eq!(health["is_alive"], true);

    let overview: serde_json::Value = client.get_json("/api/overview").expect("overview");
    assert_eq!(overview["total_files"], 0);
    assert_eq!(overview["total_symbols"], 0);

    let workflow: serde_json::Value = client.get_json("/api/workflow").expect("workflow");
    assert_eq!(workflow["nodes"].as_array().unwrap().len(), 0);
    assert_eq!(workflow["edges"].as_array().unwrap().len(), 0);

    server.stop();
}

#[test]
fn test_http_t2_02_method_not_allowed() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r_put = client.request(Method::PUT, "/api/overview").send().unwrap();
    assert_eq!(r_put.status(), 405);

    let r_delete = client
        .request(Method::DELETE, "/api/workflow")
        .send()
        .unwrap();
    assert_eq!(r_delete.status(), 405);

    let r_patch = client.request(Method::PATCH, "/health").send().unwrap();
    assert_eq!(r_patch.status(), 405);

    server.stop();
}

#[test]
fn test_http_t2_03_uri_length_exhaustion() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    // Generate URI path > 8,192 bytes
    let huge_query = "a".repeat(9000);
    let r = client.get(&format!("/api/search?q={huge_query}")).unwrap();
    assert_eq!(
        r.status(),
        414,
        "URI exceeding 8,192 bytes must return 414 URI Too Long"
    );

    server.stop();
}

#[test]
fn test_http_t2_04_path_traversal_on_set_root() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r = client
        .post("/api/set-root?file=../../../../windows/system32/cmd.exe")
        .unwrap();
    assert_eq!(
        r.status(),
        400,
        "Path traversal in set-root must return 400 Bad Request"
    );

    server.stop();
}

#[test]
fn test_http_t2_05_non_numeric_symbol_id() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r = client.get("/api/symbol/not-a-number").unwrap();
    assert_eq!(
        r.status(),
        400,
        "Non-numeric symbol ID must return 400 Bad Request"
    );

    server.stop();
}

#[test]
fn test_http_t2_06_non_existent_symbol_id() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r = client.get("/api/symbol/999999999").unwrap();
    assert_eq!(
        r.status(),
        404,
        "Non-existent symbol ID must return 404 Not Found"
    );

    server.stop();
}

#[test]
fn test_http_t2_07_out_of_bounds_workflow_page() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client
        .get_json("/api/workflow/page?page=999&page_size=5")
        .expect("page query");
    assert_eq!(val["nodes"].as_array().unwrap().len(), 0);
    assert_eq!(val["page"], 999);

    server.stop();
}

#[test]
fn test_http_t2_08_sse_subscriber_capacity_defense() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let port = server.local_addr().port();

    // Verify concurrent SSE connections within available worker pool capacity receive 200 OK and ready event
    let sse1 = TarkikSseStream::connect(port).expect("connect sse 1");
    let rev1 = sse1
        .expect_event("ready", std::time::Duration::from_secs(3))
        .expect("ready 1");
    assert!(rev1["revision"].is_number());

    let sse2 = TarkikSseStream::connect(port).expect("connect sse 2");
    let rev2 = sse2
        .expect_event("ready", std::time::Duration::from_secs(3))
        .expect("ready 2");
    assert!(rev2["revision"].is_number());

    // Disconnect subscribers cleanly to release worker threads back to pool
    drop(sse1);
    drop(sse2);
    std::thread::sleep(std::time::Duration::from_millis(100));

    // Subsequent connection succeeds cleanly, verifying connection capacity release and no thread starvation
    let sse3 = TarkikSseStream::connect(port).expect("connect sse 3");
    let rev3 = sse3
        .expect_event("ready", std::time::Duration::from_secs(3))
        .expect("ready 3");
    assert!(rev3["revision"].is_number());

    drop(sse3);
    server.stop();
}
