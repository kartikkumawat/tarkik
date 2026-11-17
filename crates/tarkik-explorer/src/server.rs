//! Loopback HTTP/1.1 + Server-Sent Events (SSE) server and real-time filesystem watcher.
//!
//! Built directly on `std::net::TcpListener` + `crossbeam_channel` with zero external HTTP
//! runtime dependencies so standalone `tarkik` binaries remain compact and zero-setup.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use parking_lot::RwLock;
use tracing::{info, warn};

use crate::engine::ExplorerEngine;
use crate::error::ExplorerResult;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

const MAX_HEADER_LINE_BYTES: usize = 8192;
const MAX_REQUEST_LINES: usize = 64;
const WORKER_POOL_SIZE: usize = 8;
const REQUEST_QUEUE_CAPACITY: usize = 128;
const MAX_SSE_CLIENTS: usize = 16;

/// Live HTTP + SSE explorer server handle.
pub struct ExplorerServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl ExplorerServer {
    /// Starts the loopback HTTP + SSE explorer server and background file watcher.
    ///
    /// Binds strictly to `127.0.0.1:<port>` (pass `0` for an OS-assigned ephemeral port).
    pub fn start(engine: Arc<ExplorerEngine>, port: u16) -> ExplorerResult<Self> {
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(bind_addr)?;
        listener.set_nonblocking(true)?;
        let actual_addr = listener.local_addr()?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let sse_clients: Arc<RwLock<Vec<Sender<u64>>>> = Arc::new(RwLock::new(Vec::new()));
        let (req_tx, req_rx) = bounded::<TcpStream>(REQUEST_QUEUE_CAPACITY);

        let mut threads = Vec::with_capacity(WORKER_POOL_SIZE + 2);

        // 1. Bounded worker pool for HTTP API & asset requests
        for worker_idx in 0..WORKER_POOL_SIZE {
            let rx = req_rx.clone();
            let eng = Arc::clone(&engine);
            let sse = Arc::clone(&sse_clients);
            let sd = Arc::clone(&shutdown);
            let handle = thread::Builder::new()
                .name(format!("tarkik-http-{worker_idx}"))
                .spawn(move || {
                    while let Ok(stream) = rx.recv() {
                        if sd.load(Ordering::Relaxed) {
                            break;
                        }
                        handle_client(stream, &eng, &sse, &sd);
                    }
                })?;
            threads.push(handle);
        }

        // 2. Accept loop thread
        {
            let sd = Arc::clone(&shutdown);
            let tx = req_tx;
            let handle = thread::Builder::new()
                .name("tarkik-accept".to_string())
                .spawn(move || {
                    while !sd.load(Ordering::Relaxed) {
                        match listener.accept() {
                            Ok((stream, _peer)) => {
                                let _ = stream.set_nonblocking(false);
                                if tx.try_send(stream).is_err() {
                                    warn!("Explorer HTTP queue saturated; dropping connection");
                                }
                            }
                            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                thread::sleep(Duration::from_millis(20));
                            }
                            Err(e) => {
                                if !sd.load(Ordering::Relaxed) {
                                    warn!("Explorer accept error: {e}");
                                }
                                break;
                            }
                        }
                    }
                })?;
            threads.push(handle);
        }

        // 3. Real-time repository file watcher thread (pushes SSE revision updates)
        {
            let eng = Arc::clone(&engine);
            let sse = Arc::clone(&sse_clients);
            let sd = Arc::clone(&shutdown);
            let handle = thread::Builder::new()
                .name("tarkik-watcher".to_string())
                .spawn(move || {
                    run_watcher_loop(&eng, &sse, &sd);
                })?;
            threads.push(handle);
        }

        info!("Tarkik Explorer serving at http://{}", actual_addr);

        Ok(Self {
            addr: actual_addr,
            shutdown,
            threads,
        })
    }

    /// Returns the bound loopback socket address (`127.0.0.1:<port>`).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Returns the HTTP URL (`http://127.0.0.1:<port>/`).
    pub fn url(&self) -> String {
        format!("http://{}/", self.addr)
    }

    /// Signals shutdown and joins background threads cleanly.
    pub fn stop(self) {
        self.shutdown.store(true, Ordering::Relaxed);
        for handle in self.threads {
            let _ = handle.join();
        }
    }
}

fn run_watcher_loop(
    engine: &ExplorerEngine,
    sse_clients: &Arc<RwLock<Vec<Sender<u64>>>>,
    shutdown: &AtomicBool,
) {
    let (fs_tx, fs_rx) = unbounded::<notify::Result<Event>>();
    let mut watcher = match RecommendedWatcher::new(
        move |res| {
            let _ = fs_tx.send(res);
        },
        Config::default().with_poll_interval(Duration::from_millis(200)),
    ) {
        Ok(w) => w,
        Err(e) => {
            warn!("Could not initialize live file watcher: {e}");
            return;
        }
    };

    if let Err(e) = watcher.watch(engine.repo_root(), RecursiveMode::Recursive) {
        warn!("Could not watch repository path: {e}");
        return;
    }

    let mut batch: Vec<PathBuf> = Vec::new();
    while !shutdown.load(Ordering::Relaxed) {
        batch.clear();
        while let Ok(evt_res) = fs_rx.try_recv() {
            if let Ok(event) = evt_res {
                if matches!(
                    event.kind,
                    EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
                ) {
                    for p in event.paths {
                        let norm = p.to_string_lossy().replace('\\', "/");
                        if !crate::engine::is_ignored_path(&norm) {
                            batch.push(p);
                        }
                    }
                }
            }
        }

        if !batch.is_empty() {
            // Short debounce window so editor save/rename bursts settle cleanly
            thread::sleep(Duration::from_millis(120));
            while let Ok(evt_res) = fs_rx.try_recv() {
                if let Ok(event) = evt_res {
                    for p in event.paths {
                        let norm = p.to_string_lossy().replace('\\', "/");
                        if !crate::engine::is_ignored_path(&norm) {
                            batch.push(p);
                        }
                    }
                }
            }

            if let Ok(true) = engine.refresh_paths(&batch) {
                let rev = engine.current_revision();
                broadcast_sse(sse_clients, rev);
            }
        }

        thread::sleep(Duration::from_millis(180));
    }
}

fn broadcast_sse(sse_clients: &Arc<RwLock<Vec<Sender<u64>>>>, rev: u64) {
    let mut guard = sse_clients.write();
    guard.retain(|tx| tx.try_send(rev).is_ok());
}

fn handle_client(
    mut stream: TcpStream,
    engine: &ExplorerEngine,
    sse_clients: &Arc<RwLock<Vec<Sender<u64>>>>,
    shutdown: &AtomicBool,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    if request_line.len() > MAX_HEADER_LINE_BYTES {
        let _ = write_response(
            &mut stream,
            "414 URI Too Long",
            "text/plain",
            b"Request URI too long",
            false,
        );
        return;
    }

    // Drain HTTP headers boundedly
    let mut header_line = String::new();
    for _ in 0..MAX_REQUEST_LINES {
        header_line.clear();
        let n = reader.read_line(&mut header_line).unwrap_or(0);
        if n == 0 || header_line == "\r\n" || header_line == "\n" {
            break;
        }
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let raw_target = parts.next().unwrap_or("/");

    if method != "GET" && method != "POST" {
        let _ = write_response(
            &mut stream,
            "405 Method Not Allowed",
            "text/plain",
            b"Method not allowed",
            false,
        );
        return;
    }

    let (path, query_str) = match raw_target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_target, ""),
    };
    let query = parse_query(query_str);

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            let _ = write_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                INDEX_HTML.as_bytes(),
                false,
            );
        }
        ("GET", "/styles.css") => {
            let _ = write_response(
                &mut stream,
                "200 OK",
                "text/css; charset=utf-8",
                STYLES_CSS.as_bytes(),
                false,
            );
        }
        ("GET", "/app.js") => {
            let _ = write_response(
                &mut stream,
                "200 OK",
                "application/javascript; charset=utf-8",
                APP_JS.as_bytes(),
                false,
            );
        }
        ("GET", "/api/overview") => {
            let payload = engine.get_overview();
            write_json(&mut stream, "200 OK", &payload);
        }
        ("GET", "/api/workflow") => {
            let root_file = query.get("root_file").map(String::as_str);
            let root_symbol = query.get("root_symbol").and_then(|s| s.parse::<u64>().ok());
            let depth = query
                .get("depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            let include_db = query
                .get("include_db")
                .map(|s| s != "false" && s != "0")
                .unwrap_or(true);
            let include_unresolved = query
                .get("include_unresolved")
                .map(|s| s == "true" || s == "1")
                .unwrap_or(false);
            let scope = query.get("scope").map(String::as_str).unwrap_or("file");

            let wf = engine.build_workflow_with_scope(
                root_file,
                root_symbol,
                depth,
                include_db,
                include_unresolved,
                scope,
            );
            write_json(&mut stream, "200 OK", &wf);
        }
        ("GET", "/api/workflow/critical-path") => {
            let root_file = query.get("root_file").map(String::as_str);
            let depth = query
                .get("depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(8);
            let scope = query.get("scope").map(String::as_str).unwrap_or("file");

            let analysis = engine.get_critical_path_analysis(root_file, depth, scope);
            write_json(&mut stream, "200 OK", &analysis);
        }
        ("GET", "/api/analysis/scc") => {
            let scc = engine.get_scc_analysis();
            write_json(&mut stream, "200 OK", &scc);
        }
        ("GET", "/api/schemas") => {
            let schemas = engine.get_schemas();
            write_json(&mut stream, "200 OK", &schemas);
        }
        ("GET", "/api/search") => {
            let q = query.get("q").map(String::as_str).unwrap_or("");
            let limit = query
                .get("limit")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(20);
            let hits = engine.search(q, limit);
            write_json(&mut stream, "200 OK", &hits);
        }
        ("GET" | "POST", "/api/set-root") => {
            let Some(file) = query.get("file").map(String::as_str) else {
                write_error_json(
                    &mut stream,
                    "400 Bad Request",
                    "Missing 'file' query parameter",
                );
                return;
            };
            match engine.set_root_file(file) {
                Ok(resolved) => {
                    write_json(
                        &mut stream,
                        "200 OK",
                        &serde_json::json!({ "root_file": resolved }),
                    );
                }
                Err(e) => write_error_json(&mut stream, "400 Bad Request", &e.to_string()),
            }
        }
        ("GET", "/api/export") => {
            let root_file = query.get("root_file").map(String::as_str);
            let depth = query
                .get("depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            let scope = query.get("scope").map(String::as_str).unwrap_or("file");
            match engine.export_standalone_html_with_scope(root_file, depth, scope) {
                Ok(html) => {
                    let headers = concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: text/html; charset=utf-8\r\n",
                        "Content-Disposition: attachment; filename=\"tarkik-workflow.html\"\r\n",
                        "X-Content-Type-Options: nosniff\r\n",
                        "Cache-Control: no-store\r\n",
                        "Connection: close\r\n"
                    );
                    let resp = format!("{headers}Content-Length: {}\r\n\r\n", html.len());
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(html.as_bytes());
                }
                Err(e) => {
                    write_error_json(&mut stream, "500 Internal Server Error", &e.to_string())
                }
            }
        }
        ("GET", "/api/export-md") => {
            let root_file = query.get("root_file").map(String::as_str);
            let depth = query
                .get("depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            let full_project = query
                .get("scope")
                .is_some_and(|s| s.eq_ignore_ascii_case("project"))
                || query
                    .get("project")
                    .is_some_and(|s| s == "true" || s == "1");
            match engine.export_markdown_docs(root_file, depth, full_project) {
                Ok(md) => {
                    let headers = concat!(
                        "HTTP/1.1 200 OK\r\n",
                        "Content-Type: text/markdown; charset=utf-8\r\n",
                        "Content-Disposition: attachment; filename=\"tarkik-technical-docs.md\"\r\n",
                        "X-Content-Type-Options: nosniff\r\n",
                        "Cache-Control: no-store\r\n",
                        "Connection: close\r\n"
                    );
                    let resp = format!("{headers}Content-Length: {}\r\n\r\n", md.len());
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(md.as_bytes());
                }
                Err(e) => {
                    write_error_json(&mut stream, "500 Internal Server Error", &e.to_string())
                }
            }
        }
        ("GET", "/api/events") => {
            serve_sse(stream, engine.current_revision(), sse_clients, shutdown);
        }
        ("GET", p) if p.starts_with("/api/symbol/") => {
            let id_str = &p["/api/symbol/".len()..];
            let Ok(sym_id) = id_str.parse::<u64>() else {
                write_error_json(&mut stream, "400 Bad Request", "Invalid symbol ID");
                return;
            };
            match engine.get_symbol_detail(sym_id) {
                Ok(det) => write_json(&mut stream, "200 OK", &det),
                Err(e) => write_error_json(&mut stream, "404 Not Found", &e.to_string()),
            }
        }
        ("GET", p) if p.starts_with("/api/entry/") => {
            let id_str = &p["/api/entry/".len()..];
            let Ok(file_id) = id_str.parse::<u32>() else {
                write_error_json(&mut stream, "400 Bad Request", "Invalid entry file ID");
                return;
            };
            match engine.get_entry_detail(file_id) {
                Ok(det) => write_json(&mut stream, "200 OK", &det),
                Err(e) => write_error_json(&mut stream, "404 Not Found", &e.to_string()),
            }
        }
        _ => {
            write_error_json(&mut stream, "404 Not Found", "Endpoint not found");
        }
    }
}

fn serve_sse(
    mut stream: TcpStream,
    initial_rev: u64,
    sse_clients: &Arc<RwLock<Vec<Sender<u64>>>>,
    shutdown: &AtomicBool,
) {
    let rx: Receiver<u64> = {
        let mut clients = sse_clients.write();
        if clients.len() >= MAX_SSE_CLIENTS {
            let _ = write_response(
                &mut stream,
                "503 Service Unavailable",
                "text/plain",
                b"Too many active SSE subscribers",
                false,
            );
            return;
        }
        let (tx, rx) = bounded(16);
        clients.push(tx);
        rx
    };

    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let header = concat!(
        "HTTP/1.1 200 OK\r\n",
        "Content-Type: text/event-stream\r\n",
        "Cache-Control: no-cache\r\n",
        "Connection: keep-alive\r\n",
        "X-Content-Type-Options: nosniff\r\n\r\n"
    );
    if stream.write_all(header.as_bytes()).is_err() {
        return;
    }

    let hello = format!("event: ready\ndata: {{\"revision\":{initial_rev}}}\n\n");
    if stream.write_all(hello.as_bytes()).is_err() || stream.flush().is_err() {
        return;
    }

    while !shutdown.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(new_rev) => {
                let msg = format!("event: update\ndata: {{\"revision\":{new_rev}}}\n\n");
                if stream.write_all(msg.as_bytes()).is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if stream.write_all(b": ping\n\n").is_err() || stream.flush().is_err() {
                    break;
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn write_json<T: serde::Serialize>(stream: &mut TcpStream, status: &str, value: &T) {
    match serde_json::to_vec(value) {
        Ok(bytes) => {
            let _ = write_response(
                stream,
                status,
                "application/json; charset=utf-8",
                &bytes,
                true,
            );
        }
        Err(e) => {
            write_error_json(stream, "500 Internal Server Error", &e.to_string());
        }
    }
}

fn write_error_json(stream: &mut TcpStream, status: &str, msg: &str) {
    let body = serde_json::json!({ "error": msg });
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{\"error\":\"internal\"}".to_vec());
    let _ = write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        &bytes,
        true,
    );
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
    no_store: bool,
) -> std::io::Result<()> {
    let cache = if no_store {
        "no-store"
    } else {
        "public, max-age=60"
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: {cache}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if query.is_empty() {
        return map;
    }
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::default()),
        };
        if !k.is_empty() {
            map.insert(k, v);
        }
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tempfile::TempDir;

    #[test]
    fn test_http_server_endpoints_end_to_end() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(
            tmp.path().join("app.py"),
            "def main(limit: int = 10):\n    if limit > 0:\n        return limit\n",
        )
        .expect("write app");

        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");
        let server = ExplorerServer::start(engine, 0).expect("server start");
        let addr = server.local_addr();

        // Request /api/overview over real loopback TCP socket
        let mut conn = TcpStream::connect(addr).expect("connect");
        conn.write_all(b"GET /api/overview HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write");
        let mut resp = String::new();
        conn.read_to_string(&mut resp).expect("read");
        assert!(resp.contains("200 OK"));
        assert!(resp.contains("\"active_root_file\":\"app.py\""));

        // Request /api/workflow (including scope=project)
        let mut wf_conn = TcpStream::connect(addr).expect("connect wf");
        wf_conn
            .write_all(
                b"GET /api/workflow?root_file=app.py&scope=project HTTP/1.1\r\nHost: localhost\r\n\r\n",
            )
            .expect("write wf");
        let mut wf_resp = String::new();
        wf_conn.read_to_string(&mut wf_resp).expect("read wf");
        assert!(wf_resp.contains("\"label\":\"main\""));
        assert!(wf_resp.contains("\"scope\":\"project\""));

        // Request /api/export-md
        let mut md_conn = TcpStream::connect(addr).expect("connect md");
        md_conn
            .write_all(b"GET /api/export-md?root_file=app.py&scope=project HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write md");
        let mut md_resp = String::new();
        md_conn.read_to_string(&mut md_resp).expect("read md");
        assert!(md_resp.contains("200 OK"));
        assert!(md_resp.contains("text/markdown"));
        assert!(md_resp.contains("# "));
        assert!(md_resp.contains("```mermaid"));

        server.stop();
    }
}
