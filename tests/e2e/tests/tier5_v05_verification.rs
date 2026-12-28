use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tarkik_e2e::cli_client::{find_binary, verify_tarkik_build_info, TarkikCliRunner};
use tarkik_e2e::fixtures::FixtureRepo;

const MCP_TIMEOUT: Duration = Duration::from_secs(10);

struct McpTestSession {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout_rx: mpsc::Receiver<Result<String, String>>,
    stderr_buf: Arc<Mutex<String>>,
    next_id: AtomicU64,
}

impl McpTestSession {
    fn start(repo_path: &Path, extra_args: &[&str]) -> Self {
        let bin_path = find_binary("tarkik-mcp");
        let mut cmd = Command::new(&bin_path);
        cmd.arg(repo_path);
        cmd.args(extra_args);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("Failed to spawn {:?}: {e}", bin_path));
        let stdin = child.stdin.take().expect("capture tarkik-mcp stdin");
        let stdout = child.stdout.take().expect("capture tarkik-mcp stdout");
        let stderr = child.stderr.take().expect("capture tarkik-mcp stderr");

        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let stderr_buf_bg = Arc::clone(&stderr_buf);
        std::thread::Builder::new()
            .name("e2e-mcp-stderr-drain".to_string())
            .spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines().map_while(Result::ok) {
                    if let Ok(mut guard) = stderr_buf_bg.lock() {
                        guard.push_str(&line);
                        guard.push('\n');
                    }
                }
            })
            .expect("spawn stderr drain thread");

        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("e2e-mcp-stdout-reader".to_string())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) => {
                            let _ =
                                tx.send(Err("Unexpected EOF from tarkik-mcp stdout".to_string()));
                            break;
                        }
                        Ok(_) => {
                            let trimmed = line.trim_end_matches(['\r', '\n']).to_string();
                            if tx.send(Ok(trimmed)).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(format!("stdout read error: {e}")));
                            break;
                        }
                    }
                }
            })
            .expect("spawn stdout reader thread");

        Self {
            child,
            stdin: Some(stdin),
            stdout_rx: rx,
            stderr_buf,
            next_id: AtomicU64::new(1),
        }
    }

    fn dump_stderr(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| "<stderr mutex poisoned>".to_string())
    }

    fn send_raw_line(&mut self, line: &str) {
        let write_res = {
            let stdin = self.stdin.as_mut().expect("stdin already closed");
            writeln!(stdin, "{line}").and_then(|_| stdin.flush())
        };
        if let Err(e) = write_res {
            panic!(
                "Failed to write/flush tarkik-mcp stdin: {e}\nSTDERR:\n{}",
                self.dump_stderr()
            );
        }
    }

    fn send_request(&mut self, method: &str, params: Value) -> Value {
        let req_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": method,
            "params": params,
        });
        self.send_raw_line(&serde_json::to_string(&req).expect("serialize request"));

        let line = match self.stdout_rx.recv_timeout(MCP_TIMEOUT) {
            Ok(Ok(l)) => l,
            Ok(Err(e)) => panic!(
                "tarkik-mcp read failed for `{method}`: {e}\nSTDERR:\n{}",
                self.dump_stderr()
            ),
            Err(_) => panic!(
                "tarkik-mcp timed out after {}s waiting for `{method}` response\nSTDERR:\n{}",
                MCP_TIMEOUT.as_secs(),
                self.dump_stderr()
            ),
        };

        serde_json::from_str(&line).unwrap_or_else(|e| {
            panic!(
                "Invalid JSON-RPC response for `{method}`: {e}\nRAW LINE: {line}\nSTDERR:\n{}",
                self.dump_stderr()
            )
        })
    }

    fn initialize(&mut self) {
        let init = self.send_request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "tarkik-e2e-tier5", "version": "0.1.0" }
            }),
        );
        assert!(
            init.get("result").is_some(),
            "MCP initialize failed: {init}\nSTDERR:\n{}",
            self.dump_stderr()
        );
        let notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        });
        self.send_raw_line(&serde_json::to_string(&notif).expect("serialize notif"));
    }

    fn tools_list(&mut self) -> Vec<Value> {
        let resp = self.send_request("tools/list", json!({}));
        resp.get("result")
            .and_then(|r| r.get("tools"))
            .and_then(|t| t.as_array())
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "tools/list missing result.tools: {resp}\nSTDERR:\n{}",
                    self.dump_stderr()
                )
            })
    }

    fn tools_call(&mut self, name: &str, arguments: Value) -> Value {
        self.send_request(
            "tools/call",
            json!({
                "name": name,
                "arguments": arguments
            }),
        )
    }

    fn tools_call_json(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.tools_call(name, arguments);
        let is_err = resp
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        assert!(
            !is_err && resp.get("error").is_none(),
            "Tool `{name}` returned error: {resp}\nSTDERR:\n{}",
            self.dump_stderr()
        );
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "Tool `{name}` missing text payload: {resp}\nSTDERR:\n{}",
                    self.dump_stderr()
                )
            });
        serde_json::from_str(text).unwrap_or_else(|e| {
            panic!(
                "Tool `{name}` returned non-JSON text ({e}): {text}\nSTDERR:\n{}",
                self.dump_stderr()
            )
        })
    }
}

impl Drop for McpTestSession {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run_git(repo: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("Failed to run git {:?}: {e}", args));
    assert!(
        out.status.success(),
        "git {:?} failed (exit {:?}):\nSTDOUT:\n{}\nSTDERR:\n{}",
        args,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_git_repo(repo: &Path) {
    run_git(repo, &["init"]);
    run_git(repo, &["config", "user.name", "Tarkik E2E"]);
    run_git(repo, &["config", "user.email", "tarkik-e2e@example.com"]);
}

fn git_commit_all(repo: &Path, message: &str) {
    run_git(repo, &["add", "-A"]);
    run_git(
        repo,
        &["commit", "--no-gpg-sign", "--allow-empty", "-m", message],
    );
}

fn file_mtime_and_sha256(path: &Path) -> (SystemTime, String) {
    let meta =
        fs::metadata(path).unwrap_or_else(|e| panic!("Failed to stat {}: {e}", path.display()));
    let mtime = meta.modified().expect("read mtime");
    let bytes = fs::read(path).unwrap_or_else(|e| panic!("Failed to read {}: {e}", path.display()));
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    (mtime, hex)
}

fn large_helper_rust(fn_name: &str, var_prefix: &str) -> String {
    format!(
        "pub fn {fn_name}(input: &[u64], factor: u64) -> Vec<u64> {{\n\
         \tlet mut {var_prefix}_acc = Vec::with_capacity(input.len());\n\
         \tlet mut {var_prefix}_sum = 0u64;\n\
         \tfor &{var_prefix}_item in input {{\n\
         \t\tif {var_prefix}_item > 10 {{\n\
         \t\t\tlet {var_prefix}_scaled = {var_prefix}_item.saturating_mul(factor);\n\
         \t\t\t{var_prefix}_sum = {var_prefix}_sum.saturating_add({var_prefix}_scaled);\n\
         \t\t\t{var_prefix}_acc.push({var_prefix}_scaled ^ 0x55);\n\
         \t\t}} else if {var_prefix}_item == 0 {{\n\
         \t\t\t{var_prefix}_acc.push(1);\n\
         \t\t}} else {{\n\
         \t\t\t{var_prefix}_acc.push({var_prefix}_item + {var_prefix}_sum);\n\
         \t\t}}\n\
         \t}}\n\
         \t{var_prefix}_acc\n\
         }}\n"
    )
}

// ============================================================================
// 1. LCOV trace import upgrades impact confidence to TRACE_BACKED
// ============================================================================

#[test]
fn test_e2e_trace_import_upgrades_impact_to_trace_backed() {
    let fixture = FixtureRepo::empty();
    fixture.add_file(
        "src/math.py",
        r#"def fn_a(x: int) -> int:
    a = x + 1
    b = a * 2
    c = b + 3
    return c


def fn_b(y: int) -> int:
    u = y + 10
    v = u * 3
    return v
"#,
    );

    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();

    // Pre-import impact: STATIC_ONLY_PARTIAL with no runtime trace links
    let pre = runner.run(["impact", "fn_a", repo_str, "--tests", "--json"]);
    pre.assert_success();
    let pre_json: Value = pre.raw_json();
    assert_eq!(pre_json["test_confidence"], "STATIC_ONLY_PARTIAL");
    assert!(
        pre_json["runtime_trace_links"]
            .as_array()
            .expect("runtime_trace_links array")
            .is_empty(),
        "Pre-import runtime_trace_links must be empty"
    );

    // Import valid LCOV covering line 3 inside fn_a under TN:test_alpha
    let lcov_ok = fixture.add_file(
        "coverage.lcov",
        "TN:test_alpha\nSF:src/math.py\nDA:3,5\nend_of_record\n",
    );
    let import_out = runner.run([
        "trace",
        "import",
        "--lcov",
        lcov_ok.to_str().unwrap(),
        repo_str,
        "--json",
    ]);
    import_out.assert_success();
    let import_json: Value = import_out.raw_json();
    assert!(import_json["records_processed"].as_u64().unwrap_or(0) >= 1);
    assert!(import_json["covered_lines_mapped"].as_u64().unwrap_or(0) >= 1);
    assert!(import_json["runtime_links_persisted"].as_u64().unwrap_or(0) >= 1);

    // Post-import impact on fn_a: upgraded to TRACE_BACKED with test_alpha
    let post_a = runner.run(["impact", "fn_a", repo_str, "--tests", "--json"]);
    post_a.assert_success();
    let post_a_json: Value = post_a.raw_json();
    assert_eq!(post_a_json["test_confidence"], "TRACE_BACKED");
    let links_a = post_a_json["runtime_trace_links"]
        .as_array()
        .expect("runtime_trace_links array");
    assert!(
        links_a.iter().any(|l| {
            l["test_id"] == "test_alpha"
                && l["hit_count"] == 5
                && l["symbol_name"]
                    .as_str()
                    .is_some_and(|s| s.contains("fn_a"))
        }),
        "Expected test_alpha link on fn_a, got: {links_a:?}"
    );

    // Negative check on uncovered fn_b: remains STATIC_ONLY_PARTIAL
    let post_b = runner.run(["impact", "fn_b", repo_str, "--tests", "--json"]);
    post_b.assert_success();
    let post_b_json: Value = post_b.raw_json();
    assert_eq!(post_b_json["test_confidence"], "STATIC_ONLY_PARTIAL");
    assert!(
        post_b_json["runtime_trace_links"]
            .as_array()
            .expect("runtime_trace_links array")
            .is_empty(),
        "fn_b was not covered and must have zero runtime_trace_links"
    );

    // Malformed LCOV (blank TN without --test) must fail cleanly without corrupting DB
    let lcov_bad = fixture.add_file("bad.lcov", "TN:\nSF:src/math.py\nDA:3,1\nend_of_record\n");
    let bad_out = runner.run([
        "trace",
        "import",
        "--lcov",
        lcov_bad.to_str().unwrap(),
        repo_str,
        "--json",
    ]);
    bad_out.assert_failure();

    // Existing persisted DB remains intact after malformed LCOV failure
    let after_bad = runner.run(["impact", "fn_a", repo_str, "--tests", "--json"]);
    after_bad.assert_success();
    let after_bad_json: Value = after_bad.raw_json();
    assert_eq!(after_bad_json["test_confidence"], "TRACE_BACKED");
    assert!(
        !after_bad_json["runtime_trace_links"]
            .as_array()
            .unwrap()
            .is_empty(),
        "Persisted trace links must remain intact after rejected LCOV import"
    );
}

// ============================================================================
// 2. review-proof --fail-on-unverified gates on SQL migration breakage
// ============================================================================

#[test]
fn test_e2e_review_proof_fail_on_unverified_gates() {
    let fixture = FixtureRepo::empty();
    init_git_repo(fixture.path());
    fixture.add_file("README.md", "# Migration Gate Fixture\n");
    git_commit_all(fixture.path(), "chore: base");

    // Commit 1: initial schema + live query referencing users.email
    fixture.add_file(
        "migrations/001_init.sql",
        "CREATE TABLE users (id INT PRIMARY KEY, email TEXT, unused_col TEXT);\n",
    );
    fixture.add_file(
        "src/repo.rs",
        "pub fn fetch_user_email() -> &'static str {\n    \"SELECT id, email FROM users WHERE email = $1\"\n}\n",
    );
    git_commit_all(fixture.path(), "feat: 001_init schema and query");

    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();

    let c1 = runner.run([
        "review-proof",
        "HEAD~1..HEAD",
        repo_str,
        "--fail-on-unverified",
        "--json",
    ]);
    c1.assert_exit_code(0);
    let c1_json: Value = c1.raw_json();
    assert_eq!(c1_json["hard_errors"], 0);
    assert!(
        !c1_json["guardrail_findings"]
            .as_array()
            .expect("guardrail_findings")
            .iter()
            .any(|g| g["confirmed_schema_breakage"] == true),
        "001_init.sql must not trigger confirmed schema breakage"
    );

    // Commit 2: destructive drop of email still queried in src/repo.rs
    fixture.add_file(
        "migrations/002_drop_email.sql",
        "ALTER TABLE users DROP COLUMN email;\n",
    );
    git_commit_all(fixture.path(), "mig: 002_drop_email");

    let c2 = runner.run([
        "review-proof",
        "HEAD~1..HEAD",
        repo_str,
        "--fail-on-unverified",
        "--json",
    ]);
    c2.assert_exit_code(1);
    let c2_json: Value = c2.raw_json();
    let findings = c2_json["guardrail_findings"]
        .as_array()
        .expect("guardrail_findings");
    assert!(
        findings.iter().any(|g| {
            g["confirmed_schema_breakage"] == true
                && g["symbol"].as_str() == Some("users.email")
                && g["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("src/repo.rs"))
        }),
        "Expected confirmed breakage on users.email referencing src/repo.rs, got: {findings:?}"
    );

    // Commit 3 (negative control): remove email query and drop unused_col
    fixture.modify_file(
        "src/repo.rs",
        "pub fn fetch_user_id() -> &'static str {\n    \"SELECT id FROM users\"\n}\n",
    );
    fixture.add_file(
        "migrations/003_drop_unused.sql",
        "ALTER TABLE users DROP COLUMN unused_col;\n",
    );
    git_commit_all(
        fixture.path(),
        "mig: remove email query and drop unused_col",
    );

    let c3 = runner.run([
        "review-proof",
        "HEAD~1..HEAD",
        repo_str,
        "--fail-on-unverified",
        "--json",
    ]);
    c3.assert_exit_code(0);
    let c3_json: Value = c3.raw_json();
    assert_eq!(c3_json["hard_errors"], 0);
    assert!(
        !c3_json["guardrail_findings"]
            .as_array()
            .expect("guardrail_findings")
            .iter()
            .any(|g| g["confirmed_schema_breakage"] == true),
        "Negative control dropping unused_col after removing email query must pass"
    );
}

// ============================================================================
// 3. MCP compact toolset, OCC edits, frozen prefix + [INVALIDATED:] tail, RO mode
// ============================================================================

#[test]
fn test_e2e_mcp_occ_and_compact_context_tail_invalidation() {
    verify_tarkik_build_info();

    let fixture = FixtureRepo::empty();
    fixture.add_file(
        "src/lib.rs",
        "pub fn target_fn(x: i32) -> i32 {\n    x + 1\n}\n\npub fn caller_fn(v: i32) -> i32 {\n    target_fn(v)\n}\n",
    );

    // 1. Writable compact MCP session
    let mut mcp =
        McpTestSession::start(fixture.path(), &["--allow-writes", "--toolset", "compact"]);
    mcp.initialize();

    let tools = mcp.tools_list();
    let tool_names: Vec<&str> = tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        tool_names,
        vec![
            "tarkik_explore",
            "tarkik_expand",
            "tarkik_verify",
            "tarkik_edit"
        ],
        "Compact writable toolset must expose only the 4 compact tools"
    );

    // 2. Fetch h1 + line anchors for target_fn
    let sym1 = mcp.tools_call_json(
        "tarkik_expand",
        json!({ "mode": "symbol", "target": "target_fn", "file_path": "src/lib.rs" }),
    );
    let r1 = &sym1["results"][0];
    let h1 = r1["symbol_occ_hash"]
        .as_str()
        .expect("symbol_occ_hash h1")
        .to_string();
    let from1 = r1["span"]["from"].as_str().expect("span.from").to_string();
    let to1 = r1["span"]["to"].as_str().expect("span.to").to_string();

    // 3. Valid h1 -> h2 OCC edit
    let edit_ok = mcp.tools_call_json(
        "tarkik_edit",
        json!({
            "file_path": "src/lib.rs",
            "from": from1,
            "to": to1,
            "replacement": "pub fn target_fn(x: i32) -> i32 {\n    x + 2\n}",
            "expected_symbol_hashes": [
                { "file_path": "src/lib.rs", "symbol_name": "target_fn", "expected_hash": h1 }
            ]
        }),
    );
    assert_eq!(
        edit_ok["applied"], true,
        "Valid OCC edit must apply: {edit_ok}"
    );
    let disk_after_ok = fs::read_to_string(fixture.path().join("src/lib.rs")).unwrap();
    assert!(disk_after_ok.contains("x + 2"));

    // 4. Re-query h2 and verify stale h1 is rejected with HashMismatch
    let sym2 = mcp.tools_call_json(
        "tarkik_expand",
        json!({ "mode": "symbol", "target": "target_fn", "file_path": "src/lib.rs" }),
    );
    let r2 = &sym2["results"][0];
    let h2 = r2["symbol_occ_hash"]
        .as_str()
        .expect("symbol_occ_hash h2")
        .to_string();
    assert_ne!(h1, h2, "OCC hash must advance after edit");
    let from2 = r2["span"]["from"].as_str().expect("span.from2").to_string();
    let to2 = r2["span"]["to"].as_str().expect("span.to2").to_string();

    let edit_stale = mcp.tools_call_json(
        "tarkik_edit",
        json!({
            "file_path": "src/lib.rs",
            "from": from2,
            "to": to2,
            "replacement": "pub fn target_fn(x: i32) -> i32 {\n    x + 3\n}",
            "expected_symbol_hashes": [
                { "file_path": "src/lib.rs", "symbol_name": "target_fn", "expected_hash": h1 }
            ]
        }),
    );
    assert_eq!(edit_stale["applied"], false);
    let conflicts = edit_stale["occ_conflicts"]
        .as_array()
        .expect("occ_conflicts array");
    assert!(
        conflicts.iter().any(|c| c["status"] == "hash_mismatch"),
        "Stale h1 edit must report HashMismatch (hash_mismatch), got: {conflicts:?}"
    );
    let disk_after_stale = fs::read_to_string(fixture.path().join("src/lib.rs")).unwrap();
    assert!(
        disk_after_stale.contains("x + 2") && !disk_after_stale.contains("x + 3"),
        "Stale edit must not mutate disk bytes"
    );

    // 5. Compact context session: frozen prefix invariance + [INVALIDATED:] tail after disk edit
    let ctx1 = mcp.tools_call_json(
        "tarkik_expand",
        json!({
            "mode": "context",
            "target": "target_fn",
            "session_id": "tier5-sess",
            "cache_mode": "append",
            "max_tokens": 2000
        }),
    );
    let md1 = ctx1["ppr_pack"]["packed_markdown"]
        .as_str()
        .expect("ppr_pack.packed_markdown turn 1")
        .to_string();
    assert!(
        md1.contains("[FROZEN "),
        "Turn 1 must emit frozen prefix: {md1}"
    );
    assert!(
        md1.contains("[TAIL: tarkik_expand]"),
        "Turn 1 must emit tail: {md1}"
    );
    let frozen_prefix = md1
        .split("\n[HANDLES & TYPES]")
        .next()
        .expect("frozen prefix before handles");
    assert!(!frozen_prefix.is_empty());

    // Simulate external disk edit
    let edited_disk = disk_after_stale.replace("x + 2", "x + 99");
    fs::write(fixture.path().join("src/lib.rs"), &edited_disk).unwrap();

    let ctx2 = mcp.tools_call_json(
        "tarkik_expand",
        json!({
            "mode": "context",
            "target": "target_fn",
            "session_id": "tier5-sess",
            "cache_mode": "append",
            "max_tokens": 2000
        }),
    );
    let md2 = ctx2["ppr_pack"]["packed_markdown"]
        .as_str()
        .expect("ppr_pack.packed_markdown turn 2");
    assert!(
        md2.starts_with(frozen_prefix),
        "Turn 2 packed_markdown must preserve frozen prefix byte-for-byte.\nPREFIX:\n{frozen_prefix}\nMD2:\n{md2}"
    );
    let tail_part = md2
        .split("[TAIL: tarkik_expand]")
        .nth(1)
        .expect("turn 2 tail section");
    assert!(
        tail_part.contains("[INVALIDATED:"),
        "Turn 2 tail must contain [INVALIDATED: marker, got:\n{tail_part}"
    );
    let invalidations = ctx2["ppr_pack"]["invalidations"]
        .as_array()
        .expect("invalidations array");
    assert!(
        invalidations.iter().any(|m| m
            .as_str()
            .is_some_and(|s| s.contains("[INVALIDATED:") && s.contains("src/lib.rs"))),
        "Expected [INVALIDATED: ...] for src/lib.rs, got: {invalidations:?}"
    );

    drop(mcp);

    // 6. Read-only MCP server refuses edits
    let mut ro_mcp = McpTestSession::start(fixture.path(), &["--toolset", "compact"]);
    ro_mcp.initialize();
    let ro_tools = ro_mcp.tools_list();
    let ro_names: Vec<&str> = ro_tools.iter().filter_map(|t| t["name"].as_str()).collect();
    assert_eq!(
        ro_names,
        vec!["tarkik_explore", "tarkik_expand", "tarkik_verify"],
        "Read-only compact server must omit tarkik_edit"
    );

    let ro_edit_resp = ro_mcp.tools_call(
        "tarkik_edit",
        json!({
            "file_path": "src/lib.rs",
            "from": from2,
            "to": to2,
            "replacement": "pub fn target_fn(x: i32) -> i32 { 0 }"
        }),
    );
    let ro_refused = ro_edit_resp
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || ro_edit_resp.get("error").is_some();
    assert!(
        ro_refused,
        "Read-only MCP server must refuse tarkik_edit call: {ro_edit_resp}"
    );
    let disk_after_ro = fs::read_to_string(fixture.path().join("src/lib.rs")).unwrap();
    assert_eq!(disk_after_ro, edited_disk);
}

// ============================================================================
// 4. Lazy clones.cache.bin sidecar lifecycle
// ============================================================================

#[test]
fn test_e2e_find_reusable_lazy_clones_sidecar() {
    let fixture = FixtureRepo::empty();
    fixture.add_file("src/a.rs", &large_helper_rust("calc_a", "lhs"));
    fixture.add_file("src/b.rs", &large_helper_rust("calc_b", "rhs"));
    fixture.add_file(
        "src/unrelated.rs",
        "pub fn unrelated(flag: bool, name: &str) -> String {\n    if flag { format!(\"ok:{name}\") } else { String::from(\"no\") }\n}\n",
    );

    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();
    let cache_path = fixture.path().join(".tarkik").join("clones.cache.bin");

    // 1. Cold --persist must NOT create clones.cache.bin
    runner.run([repo_str, "--persist"]).assert_success();
    assert!(
        !cache_path.exists(),
        "clones.cache.bin must remain absent on cold --persist"
    );

    // 2. First find-reusable creates clones.cache.bin lazily and detects (calc_a, calc_b) without unrelated
    let r1 = runner.run(["find-reusable", "src/a.rs", repo_str, "--json"]);
    r1.assert_success();
    let j1: Value = r1.raw_json();
    assert_eq!(j1["routing"], "minhash_lsh");
    let matches1 = j1["matches"].as_array().expect("matches array");
    assert!(
        matches1.iter().any(|m| m["matched_function"] == "calc_b"),
        "Expected calc_b match for calc_a, got: {matches1:?}"
    );
    assert!(
        !matches1
            .iter()
            .any(|m| m["matched_function"] == "unrelated"),
        "unrelated must not match calc_a, got: {matches1:?}"
    );
    assert!(
        cache_path.exists(),
        "clones.cache.bin must be created lazily"
    );
    let (mtime1, sha1) = file_mtime_and_sha256(&cache_path);

    // 3. Reuse without disk edits preserves identical mtime and SHA-256
    std::thread::sleep(Duration::from_millis(50));
    let r2 = runner.run(["find-reusable", "src/a.rs", repo_str, "--json"]);
    r2.assert_success();
    let j2: Value = r2.raw_json();
    assert!(j2["matches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["matched_function"] == "calc_b"));
    let (mtime2, sha2) = file_mtime_and_sha256(&cache_path);
    assert_eq!(
        mtime1, mtime2,
        "Unchanged reuse must not rewrite clones.cache.bin"
    );
    assert_eq!(sha1, sha2, "Unchanged reuse must preserve SHA-256");

    // 4. Editing src/b.rs invalidates the (calc_a, calc_b) pair and updates sidecar
    fixture.modify_file(
        "src/b.rs",
        "pub fn calc_b() -> &'static str {\n    \"completely_changed\"\n}\n",
    );
    let r3 = runner.run(["find-reusable", "src/a.rs", repo_str, "--json"]);
    r3.assert_success();
    let j3: Value = r3.raw_json();
    assert!(
        !j3["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["matched_function"] == "calc_b"),
        "Modified calc_b must no longer match calc_a"
    );
    let (_mtime3, sha3) = file_mtime_and_sha256(&cache_path);
    assert_ne!(
        sha1, sha3,
        "clones.cache.bin must update after src/b.rs edit"
    );
}

// ============================================================================
// 5. Golden strict raw-stdout JSON contracts (UNCONDITIONAL)
// ============================================================================

#[test]
fn test_e2e_golden_json_contracts() {
    let fixture = FixtureRepo::empty();
    init_git_repo(fixture.path());
    fixture.add_file(
        "AGENTS.md",
        "# Golden Contract Fixture\nUse `src/lib.rs` and `alpha` cleanly.\n",
    );
    fixture.add_file(
        "src/lib.rs",
        "pub fn alpha(x: i32) -> i32 {\n    if x > 0 {\n        x + 1\n    } else {\n        0\n    }\n}\n\npub fn beta(y: i32) -> i32 {\n    let v = alpha(y);\n    v * 2\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n    #[test]\n    fn test_beta() {\n        assert_eq!(beta(1), 4);\n    }\n}\n",
    );
    git_commit_all(fixture.path(), "feat: initial golden fixture");

    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();

    // 1. tarkik symbols
    let syms_out = runner.run([
        "symbols", repo_str, "--kind", "function", "--limit", "10", "--json",
    ]);
    syms_out.assert_success();
    let syms_json: Value = syms_out.raw_json();
    let syms = syms_json["symbols"].as_array().expect("symbols array");
    assert!(!syms.is_empty(), "symbols must return functions");
    assert!(syms_json["total"].as_u64().is_some());
    for item in syms {
        assert!(item["name"].is_string());
        assert!(item["qualified_name"].is_string());
        assert_eq!(item["kind"], "function");
        assert!(item["file_path"].is_string());
        assert!(item["line"].is_u64());
    }

    // 2. tarkik impact --tests --json
    let imp_out = runner.run(["impact", "alpha", repo_str, "--tests", "--json"]);
    imp_out.assert_success();
    let imp_json: Value = imp_out.raw_json();
    assert_eq!(imp_json["target_name"], "alpha");
    assert!(imp_json["target_qualified_name"].is_string());
    assert_eq!(imp_json["target_file"], "src/lib.rs");
    assert!(imp_json["severity"].is_string());
    assert!(imp_json["risk_score"].is_number());
    assert!(imp_json["test_confidence"].is_string());
    assert!(imp_json["direct_callers"].is_array());
    assert!(imp_json["affected_tests"].is_array());
    assert!(imp_json["runtime_trace_links"].is_array());

    // 3. tarkik review-proof
    let rp_out = runner.run(["review-proof", "HEAD", repo_str, "--json"]);
    rp_out.assert_success();
    let rp_json: Value = rp_out.raw_json();
    assert_eq!(rp_json["diff_range"], "HEAD");
    assert!(rp_json["files"].is_array());
    assert_eq!(rp_json["hard_errors"], 0);
    assert!(rp_json["test_confidence"].is_string());
    assert!(rp_json["guardrail_findings"].is_array());
    assert!(rp_json["cfg_deltas"].is_array());
    assert!(rp_json["dfg_warnings"].is_array());
    assert!(rp_json["occ_conflicts"].is_array());
    assert!(rp_json["spec_check_runs"].is_array());

    // 4. tarkik context-lint
    let cl_out = runner.run(["context-lint", repo_str, "--json"]);
    cl_out.assert_success();
    let cl_json: Value = cl_out.raw_json();
    let scanned = cl_json["scanned_files"]
        .as_array()
        .expect("scanned_files array");
    assert!(scanned.iter().any(|f| f == "AGENTS.md"));
    assert!(cl_json["findings"].is_array());
    assert!(cl_json["fossilization_skipped_shallow_or_nongit"].is_boolean());

    // 5. tarkik flow --dfg --json
    let flow_out = runner.run(["flow", "src/lib.rs", repo_str, "--dfg", "--json"]);
    flow_out.assert_success();
    let flow_json: Value = flow_out.raw_json();
    let cfgs = flow_json["cfgs"].as_array().expect("cfgs array");
    let dfgs = flow_json["dfgs"].as_array().expect("dfgs array");
    assert!(!cfgs.is_empty(), "cfgs must not be empty");
    assert!(!dfgs.is_empty(), "dfgs must not be empty");
    assert_eq!(cfgs[0]["language"], "rust");
    assert!(!cfgs[0]["nodes"].as_array().unwrap().is_empty());
    assert!(!cfgs[0]["edges"].as_array().unwrap().is_empty());
    assert!(dfgs[0]["bindings"].is_array());
    assert!(dfgs[0]["advisories"].is_array());
}

fn create_extra_langs_fixture() -> FixtureRepo {
    let fixture = FixtureRepo::empty();
    fixture.add_file(
        "main.go",
        "package main\n\ntype Greeter struct {\n\tPrefix string\n}\n\nfunc formatGreeting(name string) string {\n\treturn \"hello \" + name\n}\n\nfunc main() {\n\t_ = formatGreeting(\"world\")\n}\n",
    );
    fixture.add_file(
        "service.ts",
        "export interface UserProfile {\n  id: number;\n  name: string;\n}\n\nexport function buildGreeting(user: UserProfile): string {\n  return \"hi \" + user.name;\n}\n\nexport function runService(): string {\n  return buildGreeting({ id: 1, name: \"ada\" });\n}\n",
    );
    fixture.add_file(
        "widget.tsx",
        "export function GreetingCard(name: string): string {\n  return \"card:\" + name;\n}\n",
    );
    fixture.add_file(
        "helper.js",
        "export function computeTotal(a, b) {\n  return a + b;\n}\n",
    );
    fixture
}

// ============================================================================
// 6a. bundled-extra-langs lane: Go / TS / TSX / JS symbols, impact, and flow exit 2
// ============================================================================

#[cfg(feature = "bundled-extra-langs")]
#[test]
fn test_e2e_extra_langs_cli_parse_and_impact() {
    let fixture = create_extra_langs_fixture();
    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();

    runner.run([repo_str, "--persist"]).assert_success();

    let syms_out = runner.run(["symbols", repo_str, "--limit", "100", "--json"]);
    syms_out.assert_success();
    let syms_json: Value = syms_out.raw_json();
    let syms = syms_json["symbols"].as_array().expect("symbols array");

    assert!(
        syms.iter().any(|s| s["name"] == "formatGreeting"
            && s["kind"] == "function"
            && s["file_path"] == "main.go"),
        "Missing Go function formatGreeting in {syms:?}"
    );
    assert!(
        syms.iter().any(|s| s["name"] == "Greeter"
            && s["kind"] == "struct"
            && s["file_path"] == "main.go"),
        "Missing Go struct Greeter in {syms:?}"
    );
    assert!(
        syms.iter().any(|s| s["name"] == "UserProfile"
            && s["kind"] == "interface"
            && s["file_path"] == "service.ts"),
        "Missing TS interface UserProfile in {syms:?}"
    );
    assert!(
        syms.iter().any(|s| s["name"] == "buildGreeting"
            && s["kind"] == "function"
            && s["file_path"] == "service.ts"),
        "Missing TS function buildGreeting in {syms:?}"
    );
    assert!(
        syms.iter().any(|s| s["name"] == "GreetingCard"
            && s["kind"] == "function"
            && s["file_path"] == "widget.tsx"),
        "Missing TSX function GreetingCard in {syms:?}"
    );
    assert!(
        syms.iter().any(|s| s["name"] == "computeTotal"
            && s["kind"] == "function"
            && s["file_path"] == "helper.js"),
        "Missing JS function computeTotal in {syms:?}"
    );

    // Impact across Go and TypeScript callers
    let go_imp = runner.run(["impact", "formatGreeting", repo_str, "--tests", "--json"]);
    go_imp.assert_success();
    let go_json: Value = go_imp.raw_json();
    assert_eq!(go_json["target_file"], "main.go");
    assert!(go_json["direct_callers"]
        .as_array()
        .expect("direct_callers")
        .iter()
        .any(|c| c["name"] == "main"));

    let ts_imp = runner.run(["impact", "buildGreeting", repo_str, "--tests", "--json"]);
    ts_imp.assert_success();
    let ts_json: Value = ts_imp.raw_json();
    assert_eq!(ts_json["target_file"], "service.ts");
    assert!(ts_json["direct_callers"]
        .as_array()
        .expect("direct_callers")
        .iter()
        .any(|c| c["name"] == "runService"));

    // Flow on Go/TS/TSX/JS now extracts CFGs/DFGs and exits code 0 under bundled-extra-langs
    for file in ["main.go", "service.ts", "widget.tsx", "helper.js"] {
        let flow = runner.run(["flow", file, repo_str, "--dfg", "--json"]);
        flow.assert_success();
        let flow_json: Value = flow.raw_json();
        assert!(
            flow_json["cfgs"]
                .as_array()
                .is_some_and(|arr| !arr.is_empty()),
            "Expected non-empty cfgs for {file}: {flow_json}"
        );
    }
}

// ============================================================================
// 6b. Default lane: graceful non-panic on Go / TS / TSX / JS + flow exit 2
// ============================================================================

#[cfg(not(feature = "bundled-extra-langs"))]
#[test]
fn test_e2e_default_build_graceful_on_extra_langs() {
    let fixture = create_extra_langs_fixture();
    let runner = TarkikCliRunner::new();
    let repo_str = fixture.path().to_str().unwrap();

    let persist_out = runner.run([repo_str, "--persist"]);
    assert_ne!(persist_out.exit_code, 101, "Must not panic on Go/TS/TSX/JS");
    persist_out.assert_success();

    let syms_out = runner.run(["symbols", repo_str, "--limit", "50", "--json"]);
    assert_ne!(syms_out.exit_code, 101, "symbols must not panic");
    syms_out.assert_success();
    let syms_json: Value = syms_out.raw_json();
    assert!(syms_json["symbols"].is_array());

    let audit_out = runner.run(["audit", repo_str, "--json"]);
    assert_ne!(audit_out.exit_code, 101, "audit must not panic");
    audit_out.assert_success();
    let _: Value = audit_out.raw_json();

    for file in ["main.go", "service.ts", "widget.tsx", "helper.js"] {
        let flow = runner.run(["flow", file, repo_str, "--json"]);
        assert_ne!(flow.exit_code, 101, "flow must not panic on {file}");
        flow.assert_exit_code(2);
        let err_json: Value = flow.raw_json();
        assert_eq!(err_json["error"], "UnsupportedLanguage");
    }
}
