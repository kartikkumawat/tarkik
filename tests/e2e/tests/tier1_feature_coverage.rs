use std::fs;
use std::path::Path;
use std::time::Duration;
use tarkik_e2e::cli_client::TarkikCliRunner;
use tarkik_e2e::fixtures::FixtureRepo;
use tarkik_e2e::http_client::{TarkikHttpClient, TarkikSseStream};
use tarkik_e2e::mcp_client::TarkikMcpClient;
use tarkik_explorer::{ExplorerEngine, ExplorerServer};

fn workspace_version() -> String {
    let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let raw = fs::read_to_string(&manifest_path)
        .unwrap_or_else(|e| panic!("Failed to read {}: {e}", manifest_path.display()));
    let mut in_workspace_pkg = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_workspace_pkg = trimmed == "[workspace.package]";
            continue;
        }
        if in_workspace_pkg {
            if let Some(rest) = trimmed.strip_prefix("version") {
                if let Some(val) = rest.trim_start().strip_prefix('=') {
                    let ver = val.trim().trim_matches('"');
                    if !ver.is_empty() {
                        return ver.to_string();
                    }
                }
            }
        }
    }
    panic!(
        "Could not find [workspace.package] version in {}",
        manifest_path.display()
    );
}

// ============================================================================
// CLI FEATURE COVERAGE TESTS (CLI-T1-01 to CLI-T1-13)
// ============================================================================

#[test]
fn test_cli_t1_01_help_flag() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["--help"]);
    out.assert_success();
    out.assert_stdout_contains("Tarkik Engine");
    out.assert_stdout_contains("USAGE:");
    out.assert_stdout_contains("audit");
    out.assert_stdout_contains("impact");
    out.assert_stdout_contains("ui");
    out.assert_stdout_contains("profile-report");
}

#[test]
fn test_cli_t1_02_version_flag() {
    let runner = TarkikCliRunner::new();
    let out = runner.run(["--version"]);
    out.assert_success();
    let expected = format!("tarkik {}", workspace_version());
    out.assert_stdout_contains(&expected);
}

#[test]
fn test_cli_t1_03_in_memory_repository_scan() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run([fixture.path().to_str().unwrap()]);
    out.assert_success();
    let has_fused = out.stdout.contains("Phase 1+2 (Scan+Parse):");
    let has_split = out.stdout.contains("Phase 1 (Filesystem):")
        && out.stdout.contains("Phase 2 (AST Parser):");
    assert!(
        has_fused || has_split,
        "Expected fused 'Phase 1+2 (Scan+Parse):' or separate Phase 1/2 lines.\nSTDOUT:\n{}",
        out.stdout
    );
    out.assert_stdout_contains("Phase 3 (Semantics):");
    out.assert_stdout_contains("Phase 4 (Graph Engine):");
    out.assert_stdout_contains("Phase 5 (Storage/WAL):");
    // Ensure in-memory scan didn't create a .tarkik db on disk
    let db_path = fixture.path().join(".tarkik").join("tarkik.db");
    assert!(
        !db_path.exists(),
        "In-memory scan should not create database on disk"
    );
}

#[test]
fn test_cli_t1_04_persistent_scan() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run([fixture.path().to_str().unwrap(), "--persist"]);
    out.assert_success();
    out.assert_stdout_contains("Phase 5 (Storage/WAL):");
    let db_path = fixture.path().join(".tarkik").join("tarkik.db");
    assert!(
        db_path.exists(),
        "Persistent scan must create SQLite database at .tarkik/tarkik.db"
    );
    assert!(
        fs::metadata(&db_path).unwrap().len() > 0,
        "Database must not be empty"
    );
}

#[test]
fn test_cli_t1_05_code_audit() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run(["audit", fixture.path().to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("Tarkik Static Code Analyzer");
    out.assert_stdout_contains("Code Health Score:");
}

#[test]
fn test_cli_t1_06_json_code_audit() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run(["audit", fixture.path().to_str().unwrap(), "--json"]);
    out.assert_success();
    let val: serde_json::Value = out.json().expect("audit --json must return valid JSON");
    assert!(val.get("target_path").is_some());
    assert!(val.get("health_score").is_some());
    assert!(val.get("suggestions").is_some());
    assert!(val.get("files_analyzed").is_some());
}

#[test]
fn test_cli_t1_07_production_only_audit() {
    let fixture = FixtureRepo::rust_microservice();
    let runner = TarkikCliRunner::new();
    let out = runner.run([
        "audit",
        fixture.path().to_str().unwrap(),
        "--no-tests",
        "--json",
    ]);
    out.assert_success();
    let val: serde_json::Value = out.json().expect("audit must return valid JSON");
    let suggestions = val["suggestions"].as_array().expect("suggestions array");
    for s in suggestions {
        if let Some(is_test) = s.get("is_test").and_then(|v| v.as_bool()) {
            assert!(!is_test, "--no-tests should filter out test findings");
        }
    }
}

#[test]
fn test_cli_t1_08_severity_filtered_audit() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run([
        "audit",
        fixture.path().to_str().unwrap(),
        "--min-severity",
        "warning",
        "--json",
    ]);
    out.assert_success();
    let val: serde_json::Value = out.json().expect("audit must return valid JSON");
    let suggestions = val["suggestions"].as_array().expect("suggestions array");
    for s in suggestions {
        let sev = s["severity"].as_str().unwrap_or("").to_lowercase();
        assert_ne!(sev, "suggestion", "severity must be at least warning");
        assert_ne!(sev, "info", "severity must be at least warning");
    }
}

#[test]
fn test_cli_t1_09_symbol_impact_analysis() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run(["impact", "helper_calc", fixture.path().to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("Target Symbol:");
    out.assert_stdout_contains("helper_calc");
    out.assert_stdout_contains("Blast Severity:");
}

#[test]
fn test_cli_t1_10_file_impact_analysis() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();
    let out = runner.run(["impact", "utils.py", fixture.path().to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("File Analyzed:");
    out.assert_stdout_contains("Blast Severity:");
}

#[test]
fn test_cli_t1_11_standalone_html_export() {
    let fixture = FixtureRepo::minimal_python();
    let out_html = fixture.path().join("export.html");
    let runner = TarkikCliRunner::for_binary("tarkik-explorer");
    let out = runner.run([
        fixture.path().to_str().unwrap(),
        "--export-html",
        out_html.to_str().unwrap(),
    ]);
    out.assert_success();
    assert!(out_html.exists(), "HTML export file must be written");
    let content = fs::read_to_string(&out_html).unwrap();
    assert!(
        content.contains("<!DOCTYPE html>"),
        "Export must contain HTML markup"
    );
    assert!(
        content.len() > 1000,
        "Export HTML must be non-empty and rich"
    );
}

#[test]
fn test_cli_t1_12_markdown_doc_export() {
    let fixture = FixtureRepo::minimal_python();
    let out_md = fixture.path().join("export.md");
    let runner = TarkikCliRunner::for_binary("tarkik-explorer");
    let out = runner.run([
        fixture.path().to_str().unwrap(),
        "--export-md",
        out_md.to_str().unwrap(),
    ]);
    out.assert_success();
    assert!(out_md.exists(), "Markdown export file must be written");
    let content = fs::read_to_string(&out_md).unwrap();
    assert!(
        content.contains("# "),
        "Markdown export must contain top-level headers"
    );
}

#[test]
fn test_cli_t1_13_profiler_report() {
    let fixture = FixtureRepo::empty();
    let log_path = fixture.path().join("test_profile.jsonl");
    // Write sample NDJSON profiling samples matching tarkik-cli expectations
    let sample = r#"{"ts":"2026-11-19T10:00:00Z","rss_mb":100.0,"cpu_pct":12.5,"event":"start"}
{"ts":"2026-11-19T10:00:01Z","rss_mb":110.0,"cpu_pct":25.0,"event":"tick"}
{"ts":"2026-11-19T10:00:02Z","rss_mb":120.0,"cpu_pct":30.0,"event":"tick"}
"#;
    fs::write(&log_path, sample).unwrap();

    let runner = TarkikCliRunner::new();
    let out = runner.run(["profile-report", "--log", log_path.to_str().unwrap()]);
    out.assert_success();
    out.assert_stdout_contains("Tarkik Profile Report");
    out.assert_stdout_contains("Total samples:  3");
    out.assert_stdout_contains("p50");
    out.assert_stdout_contains("p95");
    out.assert_stdout_contains("p99");
}

// ============================================================================
// MCP SERVER PROTOCOL & TOOLS TESTS (MCP-T1-01 to MCP-T1-16)
// ============================================================================

#[test]
fn test_mcp_t1_01_handshake_initialization() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let resp = client.initialize().expect("initialize");
    assert_eq!(resp["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(resp["result"]["serverInfo"]["name"], "tarkik-mcp");
    assert!(resp["result"]["capabilities"]["tools"].is_object());
    client.kill();
}

#[test]
fn test_mcp_t1_02_session_activation_notification() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    // notifications/initialized must be accepted cleanly without sending a response
    client
        .notifications_initialized()
        .expect("notify initialized");
    // Send ping to ensure server remains healthy and responsive
    let ping_resp = client.ping().expect("ping");
    assert!(ping_resp["result"].is_object());
    client.kill();
}

#[test]
fn test_mcp_t1_03_health_check_ping() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client.ping().expect("ping");
    assert!(resp["result"].is_object());
    assert!(resp.get("error").is_none());
    client.kill();
}

#[test]
fn test_mcp_t1_04_clean_eof_shutdown() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let status = client.close_stdin_and_wait().expect("wait on EOF");
    assert!(
        status.success(),
        "Server should exit with status 0 upon EOF"
    );
}

#[test]
fn test_mcp_t1_05_tool_catalog_discovery() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client.tools_list().expect("tools_list");
    let tools = resp["result"]["tools"].as_array().expect("tools array");
    assert_eq!(
        tools.len(),
        16,
        "Must expose 16 read-only/control-plane tools by default"
    );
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
    client.kill();
}

#[test]
fn test_mcp_t1_06_tool_get_project_overview() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call("get_project_overview", serde_json::json!({}))
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val["source_files_analyzed"].as_u64().unwrap_or(0) >= 2);
    assert!(val["graph_nodes"].as_u64().is_some());
    client.kill();
}

#[test]
fn test_mcp_t1_07_tool_search_symbols() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call("search_symbols", serde_json::json!({ "query": "greet" }))
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val["total_matches"].as_u64().unwrap_or(0) > 0);
    let syms = val["symbols"].as_array().expect("symbols");
    assert!(syms.iter().any(|s| s["name"].as_str() == Some("greet")));
    client.kill();
}

#[test]
fn test_mcp_t1_08_tool_get_file_context() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "get_file_context",
            serde_json::json!({ "file_path": "main.py" }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["language"].as_str().unwrap().to_lowercase(), "python");
    assert!(val["symbols"].as_array().is_some());
    client.kill();
}

#[test]
fn test_mcp_t1_09_tool_get_function_context() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "get_function_context",
            serde_json::json!({ "symbol_name": "greet" }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    let results = val["results"].as_array().expect("results array");
    assert!(!results.is_empty());
    assert_eq!(results[0]["name"].as_str(), Some("greet"));
    client.kill();
}

#[test]
fn test_mcp_t1_10_tool_get_call_graph() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "get_call_graph",
            serde_json::json!({ "symbol_name": "helper_calc", "direction": "callers", "max_depth": 2 }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["root_symbol"].as_str(), Some("helper_calc"));
    assert!(val["hops"].is_array());
    client.kill();
}

#[test]
fn test_mcp_t1_11_tool_get_dependencies() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "get_dependencies",
            serde_json::json!({ "symbol_name": "greet" }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["symbol_name"].as_str(), Some("greet"));
    assert!(val["dependencies"].is_array());
    client.kill();
}

#[test]
fn test_mcp_t1_12_tool_get_source_code() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "get_source_code",
            serde_json::json!({ "file_path": "main.py", "start_line": 1, "end_line": 5 }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["file_path"].as_str(), Some("main.py"));
    assert!(
        val["content_hash"].as_str().is_some(),
        "Must return BLAKE3 hash"
    );
    assert!(val["source"].as_str().unwrap().contains("def greet"));
    client.kill();
}

#[test]
fn test_mcp_t1_13_tool_get_analysis_status() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call("get_analysis_status", serde_json::json!({}))
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert_eq!(val["revision"].as_str(), Some("HEAD"));
    assert!(val["resolution_rate_percent"].is_string());
    client.kill();
}

#[test]
fn test_mcp_t1_14_tool_build_context() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "build_context",
            serde_json::json!({ "query": "greet", "max_tokens": 1000 }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val["budget"].is_object());
    assert!(val["level_1_project"].is_object());
    client.kill();
}

#[test]
fn test_mcp_t1_15_tool_grep_source() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "grep_source",
            serde_json::json!({ "pattern": "def\\s+[a-z_]+" }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val["total_matches"].as_u64().unwrap_or(0) >= 2);
    let matches = val["matches"].as_array().expect("matches array");
    assert!(matches
        .iter()
        .any(|m| m["matched_text"].as_str().unwrap().contains("greet")));
    client.kill();
}

#[test]
fn test_mcp_t1_16_tool_analyze_change_impact() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");
    let resp = client
        .tools_call(
            "analyze_change_impact",
            serde_json::json!({ "symbol_name": "helper_calc" }),
        )
        .expect("call");
    let text = resp["result"]["content"][0]["text"].as_str().expect("text");
    let val: serde_json::Value = serde_json::from_str(text).expect("parsed json");
    assert!(val["target_name"].as_str().is_some());
    assert!(val["risk_score"].is_number());
    assert!(val["affected_tests"].is_array());
    client.kill();
}

#[test]
fn test_mcp_t1_17_issue3_python_spans_and_js_grep() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("app/static/js")).unwrap();

    let mut py_src = String::from("def init_app():\n    return 1\n\n");
    for i in 4..=15 {
        py_src.push_str(&format!("# spacer {i}\n"));
    }
    py_src.push_str(
        "def vacancy_detail(vid: int) -> str:\n\
         \x20   \"\"\"Get vacancy detail.\"\"\"\n\
         \x20   return str(vid)\n",
    );
    std::fs::write(root.join("app/views.py"), py_src).unwrap();
    std::fs::write(
        root.join("app/static/js/main.js"),
        "export function initStore() {\n  return window.localStorage.length;\n}\n",
    )
    .unwrap();

    let mut client = TarkikMcpClient::start(root).expect("start mcp");
    let _ = client.initialize().expect("initialize");

    let fn_resp = client
        .tools_call(
            "get_function_context",
            serde_json::json!({ "symbol_name": "vacancy_detail" }),
        )
        .expect("get_function_context");
    let fn_val: serde_json::Value =
        serde_json::from_str(fn_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("json");
    let m = &fn_val["results"][0];
    assert_eq!(m["span"]["start_line"], 16);
    assert!(m["span"]["end_line"].as_u64().unwrap() >= 18);
    assert!(m["source"].as_str().unwrap().contains("def vacancy_detail"));
    assert!(m["signature"].as_str().unwrap().contains("vacancy_detail"));

    let grep_resp = client
        .tools_call(
            "grep_source",
            serde_json::json!({ "pattern": "localStorage", "path_filter": "app/static" }),
        )
        .expect("grep_source");
    let grep_val: serde_json::Value =
        serde_json::from_str(grep_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("json");
    assert_eq!(grep_val["total_matches"], 1);
    assert_eq!(grep_val["matches"][0]["file_path"], "app/static/js/main.js");
    client.kill();
}

#[test]
fn test_mcp_t1_18_css_and_html_ast_indexing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    std::fs::create_dir_all(root.join("app/static/css")).unwrap();
    std::fs::create_dir_all(root.join("app/templates")).unwrap();

    std::fs::write(
        root.join("app/static/css/app.css"),
        "@import \"reset.css\";\n.hero-banner {\n  display: flex;\n}\n@keyframes fadeIn {\n  from { opacity: 0; }\n  to { opacity: 1; }\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join("app/templates/page.html"),
        "<!DOCTYPE html>\n<html>\n<head>\n  <link rel=\"stylesheet\" href=\"/static/css/app.css\" />\n</head>\n<body>\n  <main id=\"page-root\">Hello</main>\n</body>\n</html>\n",
    )
    .unwrap();

    let mut client = TarkikMcpClient::start(root).expect("start mcp");
    let _ = client.initialize().expect("initialize");

    let css_resp = client
        .tools_call(
            "get_file_context",
            serde_json::json!({ "file_path": "app/static/css/app.css" }),
        )
        .expect("css get_file_context");
    let css_val: serde_json::Value =
        serde_json::from_str(css_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("css json");
    let css_syms = css_val["symbols"].as_array().expect("css symbols");
    assert!(css_syms.iter().any(|s| s["name"] == ".hero-banner"));
    assert!(css_syms.iter().any(|s| s["name"] == "fadeIn"));
    assert!(css_val["imports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i == "reset.css"));

    let html_resp = client
        .tools_call(
            "get_file_context",
            serde_json::json!({ "file_path": "app/templates/page.html" }),
        )
        .expect("html get_file_context");
    let html_val: serde_json::Value =
        serde_json::from_str(html_resp["result"]["content"][0]["text"].as_str().unwrap())
            .expect("html json");
    let html_syms = html_val["symbols"].as_array().expect("html symbols");
    assert!(html_syms.iter().any(|s| s["name"] == "page-root"));
    assert!(html_val["imports"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i == "/static/css/app.css"));
    client.kill();
}

// ============================================================================
// HTTP/SSE SERVER ENDPOINT TESTS (HTTP-T1-01 to HTTP-T1-13)
// ============================================================================

#[test]
fn test_http_t1_01_static_ui_assets() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r_html = client.get("/index.html").expect("get html");
    assert_eq!(r_html.status(), 200);
    assert!(r_html.headers().contains_key("etag"));

    let r_css = client.get("/styles.css").expect("get css");
    assert_eq!(r_css.status(), 200);
    assert!(r_css.headers().contains_key("etag"));

    let r_js = client.get("/app.js").expect("get js");
    assert_eq!(r_js.status(), 200);
    assert!(r_js.headers().contains_key("etag"));

    server.stop();
}

#[test]
fn test_http_t1_02_blake3_etag_conditional_caching() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let initial = client.get("/index.html").expect("get");
    assert_eq!(initial.status(), 200);
    let etag = initial.headers().get("etag").unwrap().to_str().unwrap();

    let cached = client
        .get_with_header("/index.html", "if-none-match", etag)
        .expect("get with etag");
    assert_eq!(
        cached.status(),
        304,
        "Matching ETag must return 304 Not Modified"
    );
    assert_eq!(
        cached.bytes().unwrap().len(),
        0,
        "304 response body must be empty"
    );

    server.stop();
}

#[test]
fn test_http_t1_03_health_status() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/health").expect("health");
    assert_eq!(val["is_alive"], true);
    assert_eq!(val["is_ready"], true);
    assert_eq!(val["version"], workspace_version());

    let val_api: serde_json::Value = client.get_json("/api/health").expect("api health");
    assert_eq!(val_api["is_alive"], true);

    server.stop();
}

#[test]
fn test_http_t1_04_metrics_endpoint() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/metrics").expect("metrics");
    assert!(val["files_indexed"].as_u64().is_some());
    assert!(val["symbols_indexed"].as_u64().is_some());
    assert!(val["cache_hit_ratio"].as_f64().is_some());

    server.stop();
}

#[test]
fn test_http_t1_05_overview_endpoint() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/api/overview").expect("overview");
    assert!(val["total_files"].as_u64().unwrap_or(0) >= 3);
    assert!(val["total_symbols"].as_u64().unwrap_or(0) > 0);
    assert!(val["languages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["language"] == "Python"));

    server.stop();
}

#[test]
fn test_http_t1_06_layered_workflow_graph() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/api/workflow?depth=4").expect("workflow");
    assert!(val["nodes"].is_array());
    assert!(val["edges"].is_array());
    assert!(val["critical_path"].is_array());

    server.stop();
}

#[test]
fn test_http_t1_07_paginated_workflow_endpoint() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client
        .get_json("/api/workflow/page?page=0&page_size=2")
        .expect("workflow page");
    assert!(val["total_nodes"].as_u64().unwrap_or(0) > 0);
    assert_eq!(val["page"], 0);
    assert_eq!(val["page_size"], 2);
    let nodes = val["nodes"].as_array().expect("nodes array");
    assert!(nodes.len() <= 2);

    server.stop();
}

#[test]
fn test_http_t1_08_critical_path_endpoint() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client
        .get_json("/api/workflow/critical-path")
        .expect("critical-path");
    assert!(val["path_node_ids"].is_array());
    assert!(val["steps"].is_array());

    server.stop();
}

#[test]
fn test_http_t1_09_cycle_detection_scc() {
    let fixture = FixtureRepo::cyclic_functions();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/api/analysis/scc").expect("scc");
    assert!(val["total_clusters"].as_u64().unwrap_or(0) >= 1);
    assert!(val["total_cyclic_functions"].as_u64().unwrap_or(0) >= 2);

    server.stop();
}

#[test]
fn test_http_t1_10_relational_schemas_endpoint() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/api/schemas").expect("schemas");
    let schemas = val["schemas"].as_array().expect("schemas array");
    assert!(
        !schemas.is_empty(),
        "Must discover schemas from models.py / schema.sql"
    );
    let names: Vec<&str> = schemas
        .iter()
        .map(|s| s["table_name"].as_str().unwrap_or(""))
        .collect();
    assert!(names.contains(&"users") || names.contains(&"orders"));

    server.stop();
}

#[test]
fn test_http_t1_11_symbol_search_endpoint() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let val: serde_json::Value = client.get_json("/api/search?q=greet").expect("search");
    let hits = val.as_array().expect("array of search hits");
    assert!(!hits.is_empty(), "Searching 'greet' must return hits");
    assert!(hits.iter().any(|h| h["name"].as_str() == Some("greet")));

    server.stop();
}

#[test]
fn test_http_t1_12_standalone_exports() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    let r_html = client.get("/api/export").expect("export html");
    assert_eq!(r_html.status(), 200);
    assert!(r_html
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("attachment"));

    let r_md = client.get("/api/export-md").expect("export md");
    assert_eq!(r_md.status(), 200);
    assert!(r_md
        .headers()
        .get("content-disposition")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("attachment"));

    server.stop();
}

#[test]
fn test_http_t1_13_sse_stream_ready_event() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("engine open");
    let server = ExplorerServer::start(engine, 0).expect("server start");
    let sse = TarkikSseStream::connect(server.local_addr().port()).expect("connect sse");

    let val = sse
        .expect_event("ready", Duration::from_secs(5))
        .expect("await ready event");
    assert!(
        val["revision"].is_number(),
        "Initial SSE ready event revision must be a number"
    );

    drop(sse);
    server.stop();
}
