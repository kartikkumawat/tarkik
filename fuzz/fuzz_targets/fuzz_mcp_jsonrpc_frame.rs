#![no_main]

use std::fs;
use std::sync::{Arc, OnceLock};

use libfuzzer_sys::fuzz_target;
use tarkik_mcp::{JsonRpcRequest, McpServer, McpState};

static FUZZ_SERVER: OnceLock<(tempfile::TempDir, McpServer)> = OnceLock::new();

fn server() -> &'static McpServer {
    &FUZZ_SERVER
        .get_or_init(|| {
            let dir = tempfile::tempdir().expect("tempdir");
            let root = dir.path();
            let _ = fs::create_dir_all(root.join("src"));
            let _ = fs::write(
                root.join("src/lib.rs"),
                "pub fn fuzz_target_fn(x: i32) -> i32 { x + 1 }\n",
            );
            let state = McpState::initialize(root, None).expect("init McpState");
            let srv = McpServer::new(Arc::new(state));
            (dir, srv)
        })
        .1
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let srv = server();
    let _ = serde_json::from_str::<JsonRpcRequest>(text);
    let _ = srv.handle_line(text);
    for line in text.lines() {
        let _ = srv.handle_line(line);
    }
});
