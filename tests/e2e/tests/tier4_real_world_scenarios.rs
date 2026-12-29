use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use tarkik_e2e::cli_client::TarkikCliRunner;
use tarkik_e2e::fixtures::FixtureRepo;
use tarkik_e2e::http_client::TarkikHttpClient;
use tarkik_e2e::mcp_client::TarkikMcpClient;
use tarkik_explorer::{ExplorerEngine, ExplorerServer};

// ============================================================================
// TIER 4: REAL-WORLD APPLICATION SCENARIOS (E2E-T4-01 to 05)
// ============================================================================

#[test]
fn test_e2e_t4_01_tarkik_workspace_dogfood_scan() {
    let runner = TarkikCliRunner::new();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ws_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir);

    let out = runner.run([ws_root.to_str().unwrap()]);
    out.assert_success();

    // Verify dogfood metrics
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
    out.assert_stdout_contains("Pipeline throughput:");
}

#[test]
fn test_e2e_t4_02_polyglot_microservice_analysis() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open engine");
    let server = ExplorerServer::start(engine, 0).expect("start server");
    let client = TarkikHttpClient::new(server.local_addr().port());

    // 1. Verify overview discovers multiple languages and schemas
    let overview: serde_json::Value = client.get_json("/api/overview").expect("overview");
    assert!(overview["total_files"].as_u64().unwrap_or(0) >= 3);
    assert!(overview["total_schemas"].as_u64().unwrap_or(0) >= 1);

    // 2. Verify SQL schemas are linked to models
    let schemas: serde_json::Value = client.get_json("/api/schemas").expect("schemas");
    let schemas_arr = schemas["schemas"].as_array().expect("schemas list");
    assert!(!schemas_arr.is_empty());

    // 3. Verify workflow graph traces across endpoints to service logic
    let workflow: serde_json::Value = client.get_json("/api/workflow?depth=6").expect("workflow");
    assert!(workflow["nodes"].as_array().unwrap().len() >= 3);
    assert!(workflow["edges"].as_array().unwrap().len() >= 2);

    server.stop();
}

#[test]
fn test_e2e_t4_03_transitive_blast_radius_and_automated_test_recommendation() {
    let runner = TarkikCliRunner::new();
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ws_root = manifest_dir
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(&manifest_dir);

    // Run impact analysis on foundational StorageEngine
    let out = runner.run(["impact", "StorageEngine", ws_root.to_str().unwrap()]);
    out.assert_success();

    out.assert_stdout_contains("Target Symbol:");
    out.assert_stdout_contains("StorageEngine");
    out.assert_stdout_contains("Blast Severity:");
    out.assert_stdout_contains("Risk Score:");
    out.assert_stdout_contains("Direct Callers (d=1):");
    out.assert_stdout_contains("Transitive Callers:");
}

#[test]
fn test_e2e_t4_04_ai_assistant_mcp_workload_flow() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");

    // Step 1: Handshake
    let init_resp = client.initialize().expect("initialize");
    assert_eq!(init_resp["result"]["protocolVersion"], "2024-11-05");
    client
        .notifications_initialized()
        .expect("notify initialized");

    // Step 2: Tools list
    let list_resp = client.tools_list().expect("tools_list");
    assert_eq!(list_resp["result"]["tools"].as_array().unwrap().len(), 16);

    // Step 3: Get project overview (Level 1)
    let ov_resp = client
        .tools_call("get_project_overview", serde_json::json!({}))
        .expect("overview");
    let ov_text = ov_resp["result"]["content"][0]["text"].as_str().unwrap();
    let ov_json: serde_json::Value = serde_json::from_str(ov_text).unwrap();
    assert!(ov_json["source_files_analyzed"].as_u64().unwrap() >= 3);

    // Step 4: Search symbols (Level 3)
    let search_resp = client
        .tools_call(
            "search_symbols",
            serde_json::json!({ "query": "save_user" }),
        )
        .expect("search");
    let search_text = search_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let search_json: serde_json::Value = serde_json::from_str(search_text).unwrap();
    assert!(search_json["total_matches"].as_u64().unwrap() >= 1);

    // Step 5: Get function context (Level 3)
    let func_resp = client
        .tools_call(
            "get_function_context",
            serde_json::json!({ "symbol_name": "save_user" }),
        )
        .expect("function context");
    let func_text = func_resp["result"]["content"][0]["text"].as_str().unwrap();
    let func_json: serde_json::Value = serde_json::from_str(func_text).unwrap();
    assert_eq!(func_json["results"][0]["name"], "save_user");

    // Step 6: Build progressive context with budget (Multi-tier)
    let ctx_resp = client
        .tools_call(
            "build_context",
            serde_json::json!({ "query": "save_user", "max_tokens": 2000 }),
        )
        .expect("build context");
    let ctx_text = ctx_resp["result"]["content"][0]["text"].as_str().unwrap();
    let ctx_json: serde_json::Value = serde_json::from_str(ctx_text).unwrap();
    assert!(
        ctx_json["budget"]["estimated_tokens_used"]
            .as_u64()
            .unwrap()
            <= 2000
    );

    // Step 7: Analyze change impact before proposing edit
    let impact_resp = client
        .tools_call(
            "analyze_change_impact",
            serde_json::json!({ "symbol_name": "save_user" }),
        )
        .expect("impact");
    let impact_text = impact_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    let impact_json: serde_json::Value = serde_json::from_str(impact_text).unwrap();
    assert!(impact_json["risk_score"].is_number());

    client.kill();
}

#[test]
fn test_e2e_t4_05_sustained_concurrency_soak_and_stability() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let port = server.local_addr().port();
    let client = TarkikHttpClient::new(port);

    let stop_flag = Arc::new(AtomicBool::new(false));
    let total_queries = Arc::new(AtomicU64::new(0));
    let total_failures = Arc::new(AtomicU64::new(0));

    // Spawn 10 concurrent worker threads running for 5 seconds
    let mut workers = Vec::new();
    for _worker_id in 0..10 {
        let cl = client.clone();
        let stop = Arc::clone(&stop_flag);
        let q_counter = Arc::clone(&total_queries);
        let f_counter = Arc::clone(&total_failures);

        workers.push(thread::spawn(move || {
            let mut iter = 0;
            while !stop.load(Ordering::Relaxed) {
                let path = if iter % 2 == 0 {
                    "/api/workflow/critical-path"
                } else {
                    "/api/analysis/scc"
                };

                let _start = Instant::now();
                match cl.get(path) {
                    Ok(resp) => {
                        if resp.status() == 200 {
                            q_counter.fetch_add(1, Ordering::Relaxed);
                        } else {
                            f_counter.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    Err(_) => {
                        f_counter.fetch_add(1, Ordering::Relaxed);
                    }
                }
                iter += 1;
                // Avoid saturating 100% of CPU on test machine
                thread::sleep(Duration::from_millis(5));
            }
        }));
    }

    // Soak for 5 seconds
    thread::sleep(Duration::from_secs(5));
    stop_flag.store(true, Ordering::Relaxed);

    for w in workers {
        w.join().unwrap();
    }

    let queries = total_queries.load(Ordering::SeqCst);
    let failures = total_failures.load(Ordering::SeqCst);

    assert_eq!(
        failures, 0,
        "Soak test experienced {} failures out of {} queries",
        failures, queries
    );
    assert!(
        queries > 50,
        "Soak test executed {} queries (expected > 50)",
        queries
    );

    server.stop();
}
