//! Tier 6: Dynamic-grammar E2E coverage on the **default** build (without `bundled-extra-langs`).
//!
//! - `test_e2e_default_build_dynamic_grammar_lifecycle_and_negatives`:
//!   100% offline, deterministic, runs on every PR across Linux/Windows/macOS.
//! - `test_e2e_live_signed_dynamic_grammar_cli_and_mcp`:
//!   `#[ignore]`d opt-in live test that downloads a real Minisign-signed grammar archive
//!   from GitHub Releases, restarts fresh CLI and MCP subprocesses, verifies `flow --dfg`,
//!   `symbols`, `search_symbols`, deactivate/activate persistence, and tamper rejection.

#![cfg(not(feature = "bundled-extra-langs"))]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{json, Value};
use tarkik_e2e::cli_client::find_binary;
use tempfile::TempDir;

fn run_tarkik(tarkik_home: &Path, args: &[&str]) -> Output {
    let bin = find_binary("tarkik");
    Command::new(&bin)
        .args(args)
        .env("TARKIK_HOME", tarkik_home)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|e| panic!("Failed to execute {:?} {:?}: {e}", bin, args))
}

fn assert_default_build_without_extra_langs(tarkik_home: &Path) {
    let out = run_tarkik(tarkik_home, &["--build-info"]);
    assert!(
        out.status.success(),
        "--build-info failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info: Value = serde_json::from_slice(&out.stdout).expect("parse --build-info JSON");
    let features = info["features"].as_array().expect("features array");
    assert!(
        !features.iter().any(|f| f.as_str() == Some("bundled-extra-langs")),
        "tier6_dynamic_grammar must run against a default build WITHOUT bundled-extra-langs, got features: {features:?}"
    );
}

fn create_js_and_rust_fixture() -> TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("lib.rs"),
        "pub fn rust_keep(x: i32) -> i32 { x + 1 }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("helper.js"),
        r#"export function computeTotal(items) {
  let total = 0;
  for (const item of items) {
    if (item > 0) {
      total += item;
    }
  }
  const format = () => total;
  return format();
}
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("app.css"),
        "@keyframes spin { from { opacity: 0; } to { opacity: 1; } }\n",
    )
    .unwrap();
    dir
}

fn mcp_search_symbol(repo_dir: &Path, tarkik_home: &Path, query: &str) -> Value {
    let bin = find_binary("tarkik-mcp");
    let mut child = Command::new(&bin)
        .arg(repo_dir)
        .env("TARKIK_HOME", tarkik_home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("Failed to spawn {:?}: {e}", bin));

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });

    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2024-11-05",
            "capabilities": {},
            "clientInfo": { "name": "tier6-e2e", "version": "1.0" }
        }
    });
    writeln!(stdin, "{init}").unwrap();
    stdin.flush().unwrap();
    let _init_resp = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("timeout waiting for MCP initialize response");

    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "search_symbols",
            "arguments": { "query": query, "limit": 10 }
        }
    });
    writeln!(stdin, "{call}").unwrap();
    stdin.flush().unwrap();
    let raw = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("timeout waiting for MCP search_symbols response");
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();

    serde_json::from_str(&raw).expect("valid MCP JSON-RPC response")
}

#[cfg(not(feature = "bundled-extra-langs"))]
#[test]
fn test_e2e_default_build_dynamic_grammar_lifecycle_and_negatives() {
    let home = tempfile::tempdir().expect("isolated TARKIK_HOME");
    let fixture = create_js_and_rust_fixture();
    let repo_str = fixture.path().to_str().unwrap();

    // 1. Prove we are running the default build WITHOUT bundled-extra-langs.
    assert_default_build_without_extra_langs(home.path());

    // 2. Clean state: lang list reports bundled active and dynamic not-installed.
    let list = run_tarkik(home.path(), &["lang", "list"]);
    assert!(list.status.success());
    let list_txt = String::from_utf8_lossy(&list.stdout);
    assert!(list_txt.contains("rust") && list_txt.contains("bundled"));
    assert!(list_txt.contains("javascript") && list_txt.contains("not-installed"));
    assert!(list_txt.contains("typescript") && list_txt.contains("not-installed"));
    assert!(list_txt.contains("tsx") && list_txt.contains("not-installed"));

    // 3. Missing dynamic grammar: flow exits 2 with UnsupportedLanguage JSON.
    let flow_js = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert_eq!(
        flow_js.status.code(),
        Some(2),
        "expected exit 2 for missing js grammar"
    );
    let flow_json: Value = serde_json::from_slice(&flow_js.stdout).expect("flow error JSON");
    assert_eq!(flow_json["error"], "UnsupportedLanguage");
    assert_eq!(flow_json["language"], "javascript");

    // 4. Non-executable declarative asset: CSS exits 2 with UnsupportedLanguage.
    let flow_css = run_tarkik(
        home.path(),
        &["flow", "app.css", repo_str, "--dfg", "--json"],
    );
    assert_eq!(flow_css.status.code(), Some(2));
    let css_json: Value = serde_json::from_slice(&flow_css.stdout).expect("css error JSON");
    assert_eq!(css_json["error"], "UnsupportedLanguage");
    assert_eq!(css_json["language"], "css");

    // 5. symbols omits JS symbols when grammar is missing, keeps bundled Rust.
    let syms = run_tarkik(
        home.path(),
        &["symbols", repo_str, "--limit", "50", "--json"],
    );
    assert!(syms.status.success());
    let syms_json: Value = serde_json::from_slice(&syms.stdout).expect("symbols JSON");
    let sym_names: Vec<&str> = syms_json["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s["name"].as_str())
        .collect();
    assert!(
        sym_names.contains(&"rust_keep"),
        "bundled Rust symbol missing"
    );
    assert!(
        !sym_names.contains(&"computeTotal"),
        "JS symbol must not appear without grammar"
    );

    // 6. Activate / deactivate persistence across fresh subprocess restarts (incl. tsx companion).
    let deact_js = run_tarkik(home.path(), &["lang", "deactivate", "javascript"]);
    assert!(deact_js.status.success());
    let deact_ts = run_tarkik(home.path(), &["lang", "disable", "typescript"]);
    assert!(deact_ts.status.success());

    let list_after_deact = run_tarkik(home.path(), &["lang", "list"]);
    let txt_deact = String::from_utf8_lossy(&list_after_deact.stdout);
    for line_lang in ["javascript", "typescript", "tsx"] {
        assert!(
            txt_deact
                .lines()
                .any(|l| l.starts_with(line_lang) && l.contains("deactivated")),
            "Expected '{line_lang}' to persist as deactivated, got:\n{txt_deact}"
        );
    }

    let act_js = run_tarkik(home.path(), &["lang", "activate", "javascript"]);
    assert!(act_js.status.success());
    let act_ts = run_tarkik(home.path(), &["lang", "enable", "typescript"]);
    assert!(act_ts.status.success());

    let list_after_act = run_tarkik(home.path(), &["lang", "list"]);
    let txt_act = String::from_utf8_lossy(&list_after_act.stdout);
    for line_lang in ["javascript", "typescript", "tsx"] {
        assert!(
            txt_act
                .lines()
                .any(|l| l.starts_with(line_lang) && l.contains("not-installed")),
            "Expected '{line_lang}' to revert to not-installed after activate, got:\n{txt_act}"
        );
    }

    // 7. Negative: unknown language fails cleanly without touching grammars dir.
    let bad_install = run_tarkik(home.path(), &["lang", "install", "unknownlang", "--yes"]);
    assert!(!bad_install.status.success());
    assert!(!home.path().join("grammars").exists());

    let bad_activate = run_tarkik(home.path(), &["lang", "activate", "unknownlang"]);
    assert!(!bad_activate.status.success());

    // 8. Negative: corrupted/unverified cached grammar binary is refused by both CLI and MCP.
    let version = env!("CARGO_PKG_VERSION");
    // Read target version from tarkik --build-info so this matches the staged binary.
    let info_out = run_tarkik(home.path(), &["--build-info"]);
    let info_json: Value = serde_json::from_slice(&info_out.stdout).unwrap();
    let bin_ver = info_json["version"].as_str().unwrap_or(version);
    let lib_name = format!(
        "{}tree_sitter_javascript{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let fake_dir = home
        .path()
        .join("grammars")
        .join(format!("v{bin_ver}"))
        .join("javascript");
    fs::create_dir_all(&fake_dir).unwrap();
    fs::write(
        fake_dir.join(&lib_name),
        b"not-a-valid-signed-shared-library",
    )
    .unwrap();

    let flow_corrupt = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert_ne!(
        flow_corrupt.status.code(),
        Some(101),
        "must not panic on corrupt grammar"
    );
    assert_eq!(
        flow_corrupt.status.code(),
        Some(2),
        "must refuse unverified/corrupt grammar"
    );

    let mcp_resp = mcp_search_symbol(fixture.path(), home.path(), "computeTotal");
    let total_matches = mcp_resp["result"]["structuredContent"]["total_matches"]
        .as_u64()
        .unwrap_or(0);
    assert_eq!(
        total_matches, 0,
        "MCP must refuse to load unverified/corrupt cached JS grammar"
    );
    let mcp_rust = mcp_search_symbol(fixture.path(), home.path(), "rust_keep");
    assert!(
        mcp_rust["result"]["structuredContent"]["total_matches"]
            .as_u64()
            .unwrap_or(0)
            >= 1,
        "MCP must still index bundled Rust symbols"
    );
}

#[cfg(not(feature = "bundled-extra-langs"))]
#[test]
#[ignore = "Requires network access to download real Minisign-signed release grammar archive"]
fn test_e2e_live_signed_dynamic_grammar_cli_and_mcp() {
    let home = tempfile::tempdir().expect("isolated TARKIK_HOME");
    let fixture = create_js_and_rust_fixture();
    let repo_str = fixture.path().to_str().unwrap();

    assert_default_build_without_extra_langs(home.path());

    // 1. Install signed javascript grammar via real lang install workflow.
    let install = run_tarkik(home.path(), &["lang", "install", "javascript", "--yes"]);
    assert!(
        install.status.success(),
        "lang install javascript failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );

    // 2. Fresh restart: lang list shows active/dynamic.
    let list = run_tarkik(home.path(), &["lang", "list"]);
    let list_txt = String::from_utf8_lossy(&list.stdout);
    assert!(
        list_txt
            .lines()
            .any(|l| l.starts_with("javascript") && l.contains("active")),
        "Expected javascript active in:\n{list_txt}"
    );

    // 3. Fresh restart: flow --dfg succeeds on helper.js.
    let flow = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert!(
        flow.status.success(),
        "flow --dfg failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&flow.stdout),
        String::from_utf8_lossy(&flow.stderr)
    );
    let flow_json: Value = serde_json::from_slice(&flow.stdout).expect("flow JSON");
    assert!(!flow_json["cfgs"].as_array().unwrap().is_empty());

    // 4. Fresh restart: symbols includes computeTotal.
    let syms = run_tarkik(
        home.path(),
        &["symbols", repo_str, "--limit", "50", "--json"],
    );
    assert!(syms.status.success());
    let syms_json: Value = serde_json::from_slice(&syms.stdout).expect("symbols JSON");
    assert!(syms_json["symbols"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["name"] == "computeTotal"));

    // 5. Fresh restart: MCP indexes computeTotal dynamically.
    let mcp = mcp_search_symbol(fixture.path(), home.path(), "computeTotal");
    assert!(
        mcp["result"]["structuredContent"]["total_matches"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );

    // 6. Deactivate -> restart -> blocked; Reactivate -> restart -> works again.
    assert!(
        run_tarkik(home.path(), &["lang", "deactivate", "javascript"])
            .status
            .success()
    );
    let flow_off = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert_eq!(flow_off.status.code(), Some(2));
    assert!(run_tarkik(home.path(), &["lang", "activate", "javascript"])
        .status
        .success());
    let flow_on = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert!(flow_on.status.success());

    // 7. Tamper 1 byte of installed DLL/SO -> must refuse to load without crashing.
    let info_out = run_tarkik(home.path(), &["--build-info"]);
    let info_json: Value = serde_json::from_slice(&info_out.stdout).unwrap();
    let bin_ver = info_json["version"].as_str().unwrap();
    let lib_name = format!(
        "{}tree_sitter_javascript{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let dll_path = home
        .path()
        .join("grammars")
        .join(format!("v{bin_ver}"))
        .join("javascript")
        .join(lib_name);
    let mut bytes = fs::read(&dll_path).unwrap();
    bytes[0] ^= 0xFF;
    fs::write(&dll_path, bytes).unwrap();

    let flow_tampered = run_tarkik(
        home.path(),
        &["flow", "helper.js", repo_str, "--dfg", "--json"],
    );
    assert_ne!(flow_tampered.status.code(), Some(101));
    assert_eq!(flow_tampered.status.code(), Some(2));
}

#[test]
#[ignore = "Requires network access to download real Minisign-signed TypeScript & TSX grammar archives"]
fn test_e2e_live_signed_typescript_and_tsx_dynamic_grammar() {
    let home = tempfile::tempdir().expect("isolated TARKIK_HOME");
    let dir = tempfile::tempdir().expect("fixture");
    fs::write(
        dir.path().join("service.ts"),
        "export function doubleValue(n: number): number { return n * 2; }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("Widget.tsx"),
        "type Props = { title: string };\nexport function Widget({ title }: Props) { return <h1>{title}</h1>; }\nexport const ArrowWidget = ({ title }: Props) => <span>{title}</span>;\n",
    )
    .unwrap();
    let repo_str = dir.path().to_str().unwrap();

    assert_default_build_without_extra_langs(home.path());

    // Installing `typescript` must auto-install companion `tsx`.
    let install = run_tarkik(home.path(), &["lang", "install", "typescript", "--yes"]);
    assert!(
        install.status.success(),
        "lang install typescript failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );

    let list = run_tarkik(home.path(), &["lang", "list"]);
    let list_txt = String::from_utf8_lossy(&list.stdout);
    assert!(
        list_txt
            .lines()
            .any(|l| l.starts_with("typescript") && l.contains("active")),
        "Expected typescript active:\n{list_txt}"
    );
    assert!(
        list_txt
            .lines()
            .any(|l| l.starts_with("tsx") && l.contains("active")),
        "Expected companion tsx active:\n{list_txt}"
    );

    for file in ["service.ts", "Widget.tsx"] {
        let flow = run_tarkik(home.path(), &["flow", file, repo_str, "--dfg", "--json"]);
        assert!(
            flow.status.success(),
            "flow --dfg failed on {file}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&flow.stdout),
            String::from_utf8_lossy(&flow.stderr)
        );
        let data: Value = serde_json::from_slice(&flow.stdout).expect("flow JSON");
        assert!(!data["cfgs"].as_array().unwrap().is_empty());
    }

    let mcp_ts = mcp_search_symbol(dir.path(), home.path(), "doubleValue");
    assert!(
        mcp_ts["result"]["structuredContent"]["total_matches"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
    let mcp_tsx = mcp_search_symbol(dir.path(), home.path(), "Widget");
    assert!(
        mcp_tsx["result"]["structuredContent"]["total_matches"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );

    // Deactivating `typescript` must also deactivate companion `tsx`.
    assert!(
        run_tarkik(home.path(), &["lang", "deactivate", "typescript"])
            .status
            .success()
    );
    assert_eq!(
        run_tarkik(
            home.path(),
            &["flow", "Widget.tsx", repo_str, "--dfg", "--json"]
        )
        .status
        .code(),
        Some(2)
    );
}

#[test]
#[ignore = "Requires network access to download real Minisign-signed Go grammar archive"]
fn test_e2e_live_signed_go_dynamic_grammar() {
    let home = tempfile::tempdir().expect("isolated TARKIK_HOME");
    let dir = tempfile::tempdir().expect("fixture");
    fs::write(
        dir.path().join("main.go"),
        "package main\nfunc SumPositive(items []int) int {\n  total := 0\n  for _, v := range items {\n    if v > 0 {\n      total += v\n    }\n  }\n  return total\n}\n",
    )
    .unwrap();
    let repo_str = dir.path().to_str().unwrap();

    assert_default_build_without_extra_langs(home.path());

    let install = run_tarkik(home.path(), &["lang", "install", "go", "--yes"]);
    assert!(
        install.status.success(),
        "lang install go failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&install.stdout),
        String::from_utf8_lossy(&install.stderr)
    );

    let flow = run_tarkik(
        home.path(),
        &["flow", "main.go", repo_str, "--dfg", "--json"],
    );
    assert!(
        flow.status.success(),
        "flow --dfg failed on main.go:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&flow.stdout),
        String::from_utf8_lossy(&flow.stderr)
    );
    let data: Value = serde_json::from_slice(&flow.stdout).expect("flow JSON");
    assert!(!data["cfgs"].as_array().unwrap().is_empty());

    let mcp_go = mcp_search_symbol(dir.path(), home.path(), "SumPositive");
    assert!(
        mcp_go["result"]["structuredContent"]["total_matches"]
            .as_u64()
            .unwrap_or(0)
            >= 1
    );
}
