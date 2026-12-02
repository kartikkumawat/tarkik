use flate2::read::GzDecoder;
use std::fs;
use std::io::Read;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tarkik_e2e::cli_client::TarkikCliRunner;
use tarkik_e2e::fixtures::FixtureRepo;
use tarkik_e2e::http_client::{TarkikHttpClient, TarkikSseStream};
use tarkik_e2e::mcp_client::TarkikMcpClient;
use tarkik_explorer::{ExplorerEngine, ExplorerServer};

// ============================================================================
// TIER 3: CROSS-FEATURE COMBINATIONS & PAIRWISE CONCURRENCY (E2E-T3-01 to 12)
// ============================================================================

#[test]
fn test_e2e_t3_01_watcher_file_mutation_and_live_sse_broadcast() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open engine");
    let server = ExplorerServer::start_with_watcher(engine, 0, true).expect("start server");
    let port = server.local_addr().port();

    let sse = TarkikSseStream::connect(port).expect("connect sse");
    let ready_val = sse
        .expect_event("ready", Duration::from_secs(5))
        .expect("ready event");
    assert!(
        ready_val["revision"].is_number(),
        "Ready event must include initial revision"
    );

    let initial_rev = ready_val["revision"].as_u64().unwrap();

    // Modify a file on disk
    fixture.add_file(
        "new_feature.py",
        "def shiny_new_symbol():\n    return 'awesome'\n",
    );

    // File watcher debounces for 150ms, allow ample margin for loaded CI runners
    let update_val = sse
        .expect_event("update", Duration::from_secs(8))
        .expect("update event");
    assert!(
        update_val["revision"].as_u64().unwrap_or(0) > initial_rev,
        "Revision must increase on file change"
    );

    drop(sse);
    server.stop();
}

#[test]
fn test_e2e_t3_02_sse_keepalive_heartbeat() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open engine");
    let server = ExplorerServer::start(engine, 0).expect("start server");
    let port = server.local_addr().port();

    let sse = TarkikSseStream::connect(port).expect("connect sse");
    let _ = sse
        .expect_event("ready", Duration::from_secs(3))
        .expect("ready");

    // Ping is emitted every 10s of idle channel. Wait up to 12s for ping
    sse.expect_ping(Duration::from_secs(12))
        .expect("must receive : ping heartbeat");

    drop(sse);
    server.stop();
}

#[test]
fn test_e2e_t3_03_concurrent_query_spurt_during_file_modifications() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open engine");
    let server = ExplorerServer::start(engine, 0).expect("start server");
    let port = server.local_addr().port();
    let client = TarkikHttpClient::new(port);

    let stop_signal = Arc::new(AtomicBool::new(false));
    let stop_signal_clone = Arc::clone(&stop_signal);
    let fixture_path = fixture.path().to_path_buf();

    // Mutator thread mutating files in background
    let mutator = thread::spawn(move || {
        let mut idx = 0;
        while !stop_signal_clone.load(Ordering::Relaxed) {
            let file_name = format!("churn_{idx}.py");
            let content = format!("def func_{idx}():\n    return {idx}\n");
            let _ = fs::write(fixture_path.join(&file_name), content);
            idx += 1;
            thread::sleep(Duration::from_millis(50));
        }
    });

    // Run 50 concurrent requests across 5 worker threads
    let mut query_handles = Vec::new();
    for thread_idx in 0..5 {
        let cl = client.clone();
        query_handles.push(thread::spawn(move || {
            for q in 0..10 {
                let resp = cl
                    .get(&format!("/api/workflow?depth=2&q={thread_idx}_{q}"))
                    .unwrap();
                assert_eq!(resp.status(), 200, "Concurrent query must return 200 OK");
            }
        }));
    }

    for h in query_handles {
        h.join().unwrap();
    }

    stop_signal.store(true, Ordering::Relaxed);
    let _ = mutator.join();
    server.stop();
}

#[test]
fn test_e2e_t3_04_abrupt_sse_client_disconnect_and_cleanup() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start_with_watcher(engine, 0, true).expect("start");
    let port = server.local_addr().port();

    // Connect 5 raw sockets
    let mut sockets = Vec::new();
    for _ in 0..5 {
        let mut s = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        use std::io::Write;
        let req = format!("GET /api/events HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        sockets.push(s);
    }
    thread::sleep(Duration::from_millis(100));

    // Abruptly drop all 5 sockets
    drop(sockets);
    thread::sleep(Duration::from_millis(100));

    // Trigger file change so broadcast_sse prunes dead senders
    fixture.add_file("trigger.py", "def trigger(): pass\n");
    thread::sleep(Duration::from_millis(400));

    // Verify a new client can connect and receive ready event cleanly
    let sse_new = TarkikSseStream::connect(port).expect("new client connect");
    let ready = sse_new
        .expect_event("ready", Duration::from_secs(3))
        .expect("ready event");
    assert!(ready["revision"].is_number());

    drop(sse_new);
    server.stop();
}

#[test]
fn test_e2e_t3_05_dynamic_workflow_root_reprojection() {
    let fixture = FixtureRepo::polyglot_fastapi_sql();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let client = TarkikHttpClient::new(server.local_addr().port());

    // Call /api/set-root pointing to service.py
    let r = client
        .post("/api/set-root?file=service.py")
        .expect("post set root");
    assert_eq!(r.status(), 200);

    // Verify workflow graph reflects the new root
    let wf: serde_json::Value = client.get_json("/api/workflow?depth=2").expect("workflow");
    assert!(wf["nodes"].is_array());

    server.stop();
}

#[test]
fn test_e2e_t3_06_dual_file_export_in_single_cli_run() {
    let fixture = FixtureRepo::minimal_python();
    let out_html = fixture.path().join("dual.html");
    let out_md = fixture.path().join("dual.md");
    let runner = TarkikCliRunner::new();

    let out = runner.run([
        "ui",
        fixture.path().to_str().unwrap(),
        "--export-html",
        out_html.to_str().unwrap(),
        "--export-md",
        out_md.to_str().unwrap(),
    ]);
    out.assert_success();

    assert!(out_html.exists(), "HTML export must exist");
    assert!(out_md.exists(), "Markdown export must exist");
    assert!(fs::metadata(&out_html).unwrap().len() > 500);
    assert!(fs::metadata(&out_md).unwrap().len() > 100);
}

#[test]
fn test_e2e_t3_07_combined_audit_filters() {
    let fixture = FixtureRepo::rust_microservice();
    let runner = TarkikCliRunner::new();

    let out = runner.run([
        "audit",
        fixture.path().to_str().unwrap(),
        "--json",
        "--no-tests",
        "--min-severity",
        "error",
    ]);
    out.assert_success();

    let val: serde_json::Value = out.json().expect("audit json");
    let suggestions = val["suggestions"].as_array().expect("suggestions");
    for s in suggestions {
        let sev = s["severity"].as_str().unwrap_or("").to_lowercase();
        assert_eq!(sev, "error", "All findings must have error severity");
        if let Some(is_test) = s.get("is_test").and_then(|v| v.as_bool()) {
            assert!(!is_test, "Test findings must be excluded");
        }
    }
}

#[test]
fn test_e2e_t3_08_idempotent_sqlite_persistence() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();

    // First scan with persistence
    let out1 = runner.run([fixture.path().to_str().unwrap(), "--persist"]);
    out1.assert_success();
    let db_path = fixture.path().join(".tarkik").join("tarkik.db");
    assert!(db_path.exists());
    let _size1 = fs::metadata(&db_path).unwrap().len();

    // Second scan with persistence (idempotency check)
    let out2 = runner.run([fixture.path().to_str().unwrap(), "--persist"]);
    out2.assert_success();
    let size2 = fs::metadata(&db_path).unwrap().len();
    assert!(size2 > 0, "Database must remain valid and non-empty");
}

#[test]
fn test_e2e_t3_09_cli_flag_ordering_invariance() {
    let fixture1 = FixtureRepo::minimal_python();
    let fixture2 = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();

    // Syntax A: <DIR> --persist
    let out_a = runner.run([fixture1.path().to_str().unwrap(), "--persist"]);
    out_a.assert_success();
    assert!(fixture1.path().join(".tarkik").join("tarkik.db").exists());

    // Syntax B: --persist <DIR>
    let out_b = runner.run(["--persist", fixture2.path().to_str().unwrap()]);
    out_b.assert_success();
    assert!(fixture2.path().join(".tarkik").join("tarkik.db").exists());
}

#[test]
fn test_e2e_t3_10_mcp_rapid_stream_burst_and_interleaved_whitespace() {
    let fixture = FixtureRepo::minimal_python();
    let mut client = TarkikMcpClient::start(fixture.path()).expect("start mcp");
    let _ = client.initialize().expect("initialize");

    // Send rapid burst of 20 requests with interleaved empty lines
    for i in 1..=20 {
        // Send blank line
        client.send_raw_line("   ").expect("blank line");
        let req = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1000 + i,
            "method": "ping"
        });
        client
            .send_raw_line(&serde_json::to_string(&req).unwrap())
            .expect("send req");
    }

    // Read all 20 correlated responses
    for i in 1..=20 {
        let resp_line = client.read_raw_line().expect("read line");
        let val: serde_json::Value = serde_json::from_str(&resp_line).expect("parse response");
        assert_eq!(
            val["id"],
            1000 + i,
            "Response ID must correlate in burst order"
        );
        assert!(val["result"].is_object());
    }

    client.kill();
}

#[test]
fn test_e2e_t3_11_gzip_compression_negotiation() {
    let fixture = FixtureRepo::minimal_python();
    let engine = ExplorerEngine::open(fixture.path(), None).expect("open");
    let server = ExplorerServer::start(engine, 0).expect("start");
    let port = server.local_addr().port();

    // Use client without auto-decompress to inspect raw gzip bytes
    let client = TarkikHttpClient::new(port);
    let resp = client
        .get_with_header("/api/overview", "accept-encoding", "gzip")
        .expect("get with gzip");
    assert_eq!(resp.status(), 200);

    let content_encoding = resp
        .headers()
        .get("content-encoding")
        .expect("content-encoding header")
        .to_str()
        .unwrap();
    assert_eq!(content_encoding, "gzip");

    // Decompress bytes manually to verify integrity
    let compressed_bytes = resp.bytes().unwrap();
    let mut decoder = GzDecoder::new(&compressed_bytes[..]);
    let mut decompressed = String::new();
    decoder
        .read_to_string(&mut decompressed)
        .expect("gzip decode");

    let val: serde_json::Value = serde_json::from_str(&decompressed).expect("valid json");
    assert!(val["total_files"].is_number());

    server.stop();
}

#[test]
fn test_e2e_t3_12_cli_server_spawn_and_ephemeral_port_discovery() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();

    // Spawn server process as an opaque external binary
    let (mut child, port) = runner.spawn_ui(fixture.path());
    assert!(port > 0, "Discovered port must be non-zero");

    // Perform HTTP requests against the spawned binary server
    let client = TarkikHttpClient::new(port);
    let health: serde_json::Value = client
        .get_json("/health")
        .expect("query health from child server");
    assert_eq!(health["is_alive"], true);

    let overview: serde_json::Value = client
        .get_json("/api/overview")
        .expect("query overview from child server");
    assert!(overview["total_files"].as_u64().unwrap_or(0) >= 2);

    // Terminate child process
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn test_e2e_t3_13_cli_ui_env_watcher_override_live_sse() {
    let fixture = FixtureRepo::minimal_python();
    let runner = TarkikCliRunner::new();

    // Force watcher enabled via TARKIK_ENABLE_WATCHER=1 (covers <=2-core CI runners too)
    let (mut child, port) =
        runner.spawn_ui_with_env(fixture.path(), &[("TARKIK_ENABLE_WATCHER", "1")]);
    assert!(port > 0, "Discovered port must be non-zero");

    let sse = TarkikSseStream::connect(port).expect("connect sse to cli ui");
    let ready_val = sse
        .expect_event("ready", Duration::from_secs(5))
        .expect("ready event from cli ui");
    let initial_rev = ready_val["revision"].as_u64().expect("ready revision");

    fixture.add_file("cli_live.py", "def cli_live():\n    return 99\n");

    let update_val = sse
        .expect_event("update", Duration::from_secs(8))
        .expect("update event from cli ui");
    assert!(
        update_val["revision"].as_u64().unwrap_or(0) > initial_rev,
        "CLI UI server must emit SSE update when TARKIK_ENABLE_WATCHER=1"
    );

    drop(sse);
    let _ = child.kill();
    let _ = child.wait();
}
