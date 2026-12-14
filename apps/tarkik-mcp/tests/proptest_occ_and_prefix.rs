use std::collections::HashMap;
use std::fs;
use std::sync::Arc;

use proptest::prelude::*;
use serde_json::{json, Value};
use tarkik_language::LanguageRegistry;
use tarkik_mcp::control_plane::line_hash_3char;
use tarkik_mcp::types::McpToolset;
use tarkik_mcp::{McpServer, McpState};
use tempfile::tempdir;

#[derive(Debug, Clone)]
enum McpSessionOp {
    ExpandFile {
        file_idx: usize,
    },
    ExpandContext {
        query_idx: usize,
        max_tokens: usize,
    },
    EditValidHash {
        file_idx: usize,
        new_val: u16,
    },
    EditStaleHash {
        file_idx: usize,
        mode: u8,
        new_val: u16,
    },
    ExternalDiskEdit {
        file_idx: usize,
        new_val: u16,
    },
}

fn prop_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    let max_shrink_iters = std::env::var("PROPTEST_MAX_SHRINK_ITERS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(256);
    ProptestConfig {
        cases,
        max_shrink_iters,
        ..ProptestConfig::default()
    }
}

fn op_strategy() -> impl Strategy<Value = McpSessionOp> {
    prop_oneof![
        any::<usize>().prop_map(|file_idx| McpSessionOp::ExpandFile { file_idx }),
        (any::<usize>(), 400usize..=2400).prop_map(|(query_idx, max_tokens)| {
            McpSessionOp::ExpandContext {
                query_idx,
                max_tokens,
            }
        }),
        (any::<usize>(), 1u16..1000)
            .prop_map(|(file_idx, new_val)| { McpSessionOp::EditValidHash { file_idx, new_val } }),
        (any::<usize>(), 0u8..3, 1u16..1000).prop_map(|(file_idx, mode, new_val)| {
            McpSessionOp::EditStaleHash {
                file_idx,
                mode,
                new_val,
            }
        }),
        (any::<usize>(), 1u16..1000).prop_map(|(file_idx, new_val)| {
            McpSessionOp::ExternalDiskEdit { file_idx, new_val }
        }),
    ]
}

fn call_tool_json(server: &McpServer, id: u64, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "tools/call",
        "params": {
            "name": name,
            "arguments": args
        }
    });
    let raw = server
        .handle_line(&req.to_string())
        .expect("MCP server must return JSON-RPC response");
    let resp: Value = serde_json::from_str(&raw).expect("valid JSON-RPC response");
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("tool response text");
    serde_json::from_str(text).unwrap_or_else(|_| json!({ "raw_text": text }))
}

fn extract_frozen_prefix(packed_markdown: &str) -> &str {
    if !packed_markdown.starts_with("[FROZEN ") {
        return "";
    }
    match packed_markdown.find("\n[HANDLES & TYPES]") {
        Some(idx) => &packed_markdown[..idx],
        None => "",
    }
}

proptest! {
    #![proptest_config(prop_config())]

    #[test]
    fn prop_mcp_occ_stale_hash_and_frozen_prefix_invariance(
        ops in prop::collection::vec(op_strategy(), 1..=12),
    ) {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("create src");

        let files = ["src/alpha.rs", "src/beta.rs"];
        fs::write(
            root.join(files[0]),
            "pub fn alpha_compute(v: i32) -> i32 { v + 1 }\n",
        )
        .expect("write alpha");
        fs::write(
            root.join(files[1]),
            "pub fn beta_compute(v: i32) -> i32 { alpha_compute(v) + 2 }\n",
        )
        .expect("write beta");

        let state = McpState::initialize_with_options(root, None, None, true)
            .expect("init McpState")
            .with_toolset(McpToolset::Compact);
        let server = McpServer::new(Arc::new(state));

        let queries = ["alpha_compute", "beta_compute", "compute"];
        let session_id = "proptest-session-1";
        let mut prior_frozen_prefix = String::new();
        let mut stale_file_hashes: HashMap<&str, String> = HashMap::new();
        let mut req_id = 1u64;

        // Seed stale_file_hashes with a guaranteed non-matching hash initially.
        for &f in &files {
            stale_file_hashes.insert(f, "0000000000000000".to_string());
        }

        for op in ops {
            req_id += 1;
            match op {
                McpSessionOp::ExpandFile { file_idx } => {
                    let rel = files[file_idx % files.len()];
                    let res = call_tool_json(
                        &server,
                        req_id,
                        "tarkik_expand",
                        json!({
                            "mode": "file",
                            "target": rel,
                        }),
                    );
                    prop_assert_eq!(res["relative_path"].as_str(), Some(rel));
                }
                McpSessionOp::ExpandContext {
                    query_idx,
                    max_tokens,
                } => {
                    let q = queries[query_idx % queries.len()];
                    let res = call_tool_json(
                        &server,
                        req_id,
                        "tarkik_expand",
                        json!({
                            "mode": "context",
                            "target": q,
                            "session_id": session_id,
                            "cache_mode": "append",
                            "max_tokens": max_tokens,
                        }),
                    );
                    if let Some(md) = res["ppr_pack"]["packed_markdown"].as_str() {
                        let new_prefix = extract_frozen_prefix(md);
                        if !prior_frozen_prefix.is_empty() {
                            prop_assert!(
                                new_prefix.starts_with(&prior_frozen_prefix),
                                "frozen prefix violated byte-for-byte invariance:\nprior:\n{}\nnew:\n{}",
                                prior_frozen_prefix,
                                new_prefix
                            );
                            prop_assert!(
                                md.starts_with(&prior_frozen_prefix),
                                "packed_markdown must start with prior frozen prefix byte-for-byte"
                            );
                        }
                        if new_prefix.len() > prior_frozen_prefix.len() {
                            prior_frozen_prefix = new_prefix.to_string();
                        }
                    }
                }
                McpSessionOp::EditValidHash { file_idx, new_val } => {
                    let rel = files[file_idx % files.len()];
                    let disk_path = root.join(rel);
                    let disk_bytes = fs::read(&disk_path).expect("read target");
                    let cur_hash = blake3::hash(&disk_bytes).to_hex().to_string();
                    let text = String::from_utf8(disk_bytes).expect("utf8");
                    let first_line = text.lines().next().unwrap_or("");
                    let from_ref = format!("1:{}", line_hash_3char(first_line));
                    let fn_name = if file_idx.is_multiple_of(2) {
                        "alpha_compute"
                    } else {
                        "beta_compute"
                    };
                    let replacement = if file_idx.is_multiple_of(2) {
                        format!("pub fn {fn_name}(v: i32) -> i32 {{ v + {new_val} }}")
                    } else {
                        format!(
                            "pub fn {fn_name}(v: i32) -> i32 {{ alpha_compute(v) + {new_val} }}"
                        )
                    };

                    // Record old hash as stale if content changes.
                    let res = call_tool_json(
                        &server,
                        req_id,
                        "tarkik_edit",
                        json!({
                            "file_path": rel,
                            "expected_hash": cur_hash,
                            "from": from_ref,
                            "to": from_ref,
                            "replacement": replacement,
                            "refresh_read_set": true,
                        }),
                    );
                    if res["applied"].as_bool() == Some(true) {
                        let new_bytes = fs::read(&disk_path).expect("read after edit");
                        let new_hash = blake3::hash(&new_bytes).to_hex().to_string();
                        if new_hash != cur_hash {
                            stale_file_hashes.insert(rel, cur_hash);
                        }
                    }
                }
                McpSessionOp::EditStaleHash {
                    file_idx,
                    mode,
                    new_val,
                } => {
                    let rel = files[file_idx % files.len()];
                    let disk_path = root.join(rel);
                    let before_bytes = fs::read(&disk_path).expect("read before stale edit");
                    let actual_hash = blake3::hash(&before_bytes).to_hex().to_string();
                    let text = String::from_utf8(before_bytes.clone()).expect("utf8");
                    let first_line = text.lines().next().unwrap_or("");
                    let valid_from = format!("1:{}", line_hash_3char(first_line));

                    let stale_file_hash = stale_file_hashes
                        .get(rel)
                        .filter(|h| !actual_hash.starts_with(h.as_str()))
                        .cloned()
                        .unwrap_or_else(|| "ffffffffffffffff".to_string());

                    let args = match mode % 3 {
                        0 => json!({
                            "file_path": rel,
                            "expected_hash": stale_file_hash,
                            "from": valid_from,
                            "to": valid_from,
                            "replacement": format!("pub fn tampered_{new_val}() {{}}"),
                            "refresh_read_set": true,
                        }),
                        1 => json!({
                            "file_path": rel,
                            "expected_hash": actual_hash,
                            "from": "1:zzz",
                            "to": "1:zzz",
                            "replacement": format!("pub fn tampered_{new_val}() {{}}"),
                            "refresh_read_set": true,
                        }),
                        _ => {
                            let sym_name = if file_idx.is_multiple_of(2) {
                                "alpha_compute"
                            } else {
                                "beta_compute"
                            };
                            let reg = LanguageRegistry::new();
                            let _ = reg;
                            json!({
                                "file_path": rel,
                                "expected_hash": actual_hash,
                                "from": valid_from,
                                "to": valid_from,
                                "replacement": format!("pub fn tampered_{new_val}() {{}}"),
                                "expected_symbol_hashes": [{
                                    "file_path": rel,
                                    "symbol_name": sym_name,
                                    "expected_hash": "0000000000000000"
                                }],
                                "refresh_read_set": true,
                            })
                        }
                    };

                    let res = call_tool_json(&server, req_id, "tarkik_edit", args);
                    prop_assert_ne!(
                        res["applied"].as_bool(),
                        Some(true),
                        "stale hash edit must be rejected"
                    );
                    let after_bytes = fs::read(&disk_path).expect("read after stale edit");
                    prop_assert_eq!(
                        before_bytes,
                        after_bytes,
                        "stale hash edit must never mutate disk bytes"
                    );
                }
                McpSessionOp::ExternalDiskEdit { file_idx, new_val } => {
                    let rel = files[file_idx % files.len()];
                    let disk_path = root.join(rel);
                    let before_bytes = fs::read(&disk_path).expect("read before external edit");
                    let old_hash = blake3::hash(&before_bytes).to_hex().to_string();
                    let new_src = if file_idx.is_multiple_of(2) {
                        format!("pub fn alpha_compute(v: i32) -> i32 {{ v + {new_val} + 10 }}\n")
                    } else {
                        format!(
                            "pub fn beta_compute(v: i32) -> i32 {{ alpha_compute(v) + {new_val} + 10 }}\n"
                        )
                    };
                    fs::write(&disk_path, new_src.as_bytes()).expect("external disk write");
                    let new_hash = blake3::hash(new_src.as_bytes()).to_hex().to_string();
                    if new_hash != old_hash {
                        stale_file_hashes.insert(rel, old_hash);
                    }
                }
            }
        }
    }
}

#[test]
fn test_fuzz_mcp_jsonrpc_frame_corpus_replay() {
    let fuzz_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz");
    let mut files = Vec::new();
    for sub in ["corpus", "artifacts"] {
        let dir = fuzz_root.join(sub).join("fuzz_mcp_jsonrpc_frame");
        if let Ok(rd) = fs::read_dir(&dir) {
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_file() {
                    files.push(p);
                }
            }
        }
    }
    assert!(
        !files.is_empty(),
        "fuzz_mcp_jsonrpc_frame corpus must contain at least 1 seed file"
    );

    let dir = tempdir().expect("tempdir");
    fs::create_dir_all(dir.path().join("src")).expect("mkdir src");
    fs::write(
        dir.path().join("src/lib.rs"),
        "pub fn seed_fn(x: i32) -> i32 { x + 1 }\n",
    )
    .expect("write lib.rs");
    let state = McpState::initialize(dir.path(), None).expect("init McpState");
    let server = McpServer::new(Arc::new(state));

    let mut replayed = 0usize;
    for path in files {
        let bytes = fs::read(path).expect("read jsonrpc seed");
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let _ = server.handle_line(text);
            for line in text.lines() {
                let _ = server.handle_line(line);
            }
        }
        replayed += 1;
    }
    assert!(replayed >= 1);
}
