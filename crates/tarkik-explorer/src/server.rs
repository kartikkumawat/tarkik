//! Loopback HTTP/1.1 Keep-Alive + Server-Sent Events (SSE) server and real-time filesystem watcher.
//!
//! Powered by `hyper` 1.x on a dedicated 2-thread Tokio runtime so idle Keep-Alive sockets and
//! long-lived SSE streams never pin worker threads or deadlock.

use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::io::Write;
use std::net::{SocketAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bytes::Bytes;
use crossbeam_channel::{bounded, select, Receiver, RecvTimeoutError, Sender};
use http::{header, HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::Full;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tarkik_core::telemetry::TELEMETRY_PHASE_HTTP_SERVE;
use tarkik_core::Confidence;
use tokio::net::TcpListener as TokioTcpListener;
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{info, warn};

use crate::engine::ExplorerEngine;
use crate::error::ExplorerResult;
use crate::models::WorkflowGraphResponse;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");
const WORKER_JS: &str = include_str!("../ui/worker.js");

static INDEX_HTML_ETAG: OnceLock<String> = OnceLock::new();
static STYLES_CSS_ETAG: OnceLock<String> = OnceLock::new();
static APP_JS_ETAG: OnceLock<String> = OnceLock::new();
static WORKER_JS_ETAG: OnceLock<String> = OnceLock::new();

const MAX_SSE_CLIENTS: usize = 32;
const LOOPBACK_GZIP_THRESHOLD_BYTES: usize = 512 * 1024;
const WORKFLOW_BIN_MAGIC: &[u8; 4] = b"TRK1";
const WORKFLOW_BIN_VERSION: u16 = 1;

const CARD_W: f32 = 272.0;
const CARD_H: f32 = 128.0;
const COL_GAP: f32 = 108.0;
const ROW_GAP: f32 = 28.0;

/// Unified response body for `hyper` 1.x (either buffered `Full<Bytes>` or streaming SSE).
enum ExplorerBody {
    Full(Full<Bytes>),
    Stream(mpsc::Receiver<Bytes>),
}

impl Body for ExplorerBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.get_mut() {
            ExplorerBody::Full(full) => Pin::new(full).poll_frame(cx),
            ExplorerBody::Stream(rx) => match Pin::new(rx).poll_recv(cx) {
                Poll::Ready(Some(chunk)) => Poll::Ready(Some(Ok(Frame::data(chunk)))),
                Poll::Ready(None) => Poll::Ready(None),
                Poll::Pending => Poll::Pending,
            },
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            ExplorerBody::Full(full) => full.is_end_stream(),
            ExplorerBody::Stream(_) => false,
        }
    }

    fn size_hint(&self) -> SizeHint {
        match self {
            ExplorerBody::Full(full) => full.size_hint(),
            ExplorerBody::Stream(_) => SizeHint::default(),
        }
    }
}

/// Live HTTP + SSE explorer server handle.
pub struct ExplorerServer {
    addr: SocketAddr,
    shutdown_tx: watch::Sender<bool>,
    watcher_shutdown_tx: Option<Sender<()>>,
    watcher_active: Arc<AtomicBool>,
    runtime: Option<tokio::runtime::Runtime>,
    threads: Vec<JoinHandle<()>>,
}

impl ExplorerServer {
    /// Starts the loopback HTTP/1.1 Keep-Alive + SSE explorer server and, when enabled by
    /// [`ExplorerEngine::enable_watcher`], the background file watcher.
    ///
    /// Binds strictly to `127.0.0.1:<port>` (pass `0` for an OS-assigned ephemeral port).
    pub fn start(engine: Arc<ExplorerEngine>, port: u16) -> ExplorerResult<Self> {
        let enable_watcher = engine.enable_watcher();
        Self::start_with_watcher(engine, port, enable_watcher)
    }

    /// Starts the loopback HTTP/1.1 Keep-Alive + SSE explorer server with explicit control over
    /// whether the background file watcher thread is spawned.
    ///
    /// Useful when testing live watcher/SSE behavior on constrained (`<= 2` core) hosts where
    /// [`AdaptiveConfig`](tarkik_core::AdaptiveConfig) disables the watcher by default.
    pub fn start_with_watcher(
        engine: Arc<ExplorerEngine>,
        port: u16,
        enable_watcher: bool,
    ) -> ExplorerResult<Self> {
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
        let std_listener = StdTcpListener::bind(bind_addr)?;
        std_listener.set_nonblocking(true)?;
        let actual_addr = std_listener.local_addr()?;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tarkik-http-tokio")
            .enable_io()
            .enable_time()
            .build()?;

        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
        let (sse_tx, _) = broadcast::channel::<u64>(64);
        let sse_active = Arc::new(AtomicUsize::new(0));

        // 1. Spawn the hyper HTTP/1.1 Keep-Alive accept loop on the 2-thread Tokio runtime
        {
            let eng = Arc::clone(&engine);
            let sse_sender = sse_tx.clone();
            let sse_count = Arc::clone(&sse_active);
            let sd_tx = shutdown_tx.clone();
            runtime.spawn(async move {
                let listener = match TokioTcpListener::from_std(std_listener) {
                    Ok(l) => l,
                    Err(e) => {
                        warn!("Failed to adopt Tokio TcpListener: {e}");
                        return;
                    }
                };

                enum AcceptEvent {
                    Shutdown,
                    Accepted(std::io::Result<(tokio::net::TcpStream, SocketAddr)>),
                }

                loop {
                    let evt = {
                        let mut sd_fut = std::pin::pin!(shutdown_rx.changed());
                        let mut acc_fut = std::pin::pin!(listener.accept());
                        std::future::poll_fn(|cx| {
                            if std::future::Future::poll(sd_fut.as_mut(), cx).is_ready() {
                                return Poll::Ready(AcceptEvent::Shutdown);
                            }
                            if let Poll::Ready(res) =
                                std::future::Future::poll(acc_fut.as_mut(), cx)
                            {
                                return Poll::Ready(AcceptEvent::Accepted(res));
                            }
                            Poll::Pending
                        })
                        .await
                    };

                    match evt {
                        AcceptEvent::Shutdown => {
                            if *shutdown_rx.borrow() {
                                break;
                            }
                        }
                        AcceptEvent::Accepted(accepted) => match accepted {
                            Ok((stream, peer_addr)) => {
                                let _ = stream.set_nodelay(true);
                                let io = TokioIo::new(stream);
                                let req_eng = Arc::clone(&eng);
                                let req_sse = sse_sender.clone();
                                let req_sse_count = Arc::clone(&sse_count);
                                let conn_sd = sd_tx.subscribe();
                                let is_loopback = peer_addr.ip().is_loopback();

                                tokio::spawn(async move {
                                    let mut conn_sd_loop = conn_sd.clone();
                                    let service = service_fn(move |req: Request<Incoming>| {
                                        let eng = Arc::clone(&req_eng);
                                        let sse_tx = req_sse.clone();
                                        let sse_count = Arc::clone(&req_sse_count);
                                        let sd_rx = conn_sd.clone();
                                        async move {
                                            let resp =
                                                match tokio::task::spawn_blocking(move || {
                                                    handle_http_request(
                                                        req,
                                                        &eng,
                                                        &sse_tx,
                                                        &sse_count,
                                                        sd_rx,
                                                        is_loopback,
                                                    )
                                                })
                                                .await
                                                {
                                                    Ok(r) => r,
                                                    Err(_) => build_bytes_response(
                                                        StatusCode::INTERNAL_SERVER_ERROR,
                                                        "text/plain; charset=utf-8",
                                                        Bytes::from_static(
                                                            b"Internal Server Error",
                                                        ),
                                                        "no-store",
                                                        None,
                                                        false,
                                                        is_loopback,
                                                    ),
                                                };
                                            Ok::<_, Infallible>(resp)
                                        }
                                    });

                                    let mut conn = std::pin::pin!(http1::Builder::new()
                                        .keep_alive(true)
                                        .serve_connection(io, service));

                                    let finished = {
                                        let mut sd_pin = std::pin::pin!(conn_sd_loop.changed());
                                        std::future::poll_fn(|cx| {
                                            if let Poll::Ready(res) =
                                                std::future::Future::poll(conn.as_mut(), cx)
                                            {
                                                return Poll::Ready(Some(res));
                                            }
                                            if std::future::Future::poll(sd_pin.as_mut(), cx)
                                                .is_ready()
                                            {
                                                conn.as_mut().graceful_shutdown();
                                                return Poll::Ready(None);
                                            }
                                            Poll::Pending
                                        })
                                        .await
                                    };

                                    let res = match finished {
                                        Some(r) => r,
                                        None => conn.await,
                                    };
                                    if let Err(e) = res {
                                        let msg = e.to_string();
                                        if !msg.contains("connection closed")
                                            && !msg.contains("reset by peer")
                                        {
                                            tracing::debug!("HTTP connection ended: {msg}");
                                        }
                                    }
                                });
                            }
                            Err(e) => {
                                warn!("Explorer accept error: {e}");
                                tokio::time::sleep(Duration::from_millis(10)).await;
                            }
                        },
                    }
                }
            });
        }

        // 2. Real-time repository file watcher thread (pushes SSE revision updates)
        let mut threads = Vec::with_capacity(1);
        let mut watcher_shutdown_tx = None;
        let watcher_active = Arc::new(AtomicBool::new(false));
        if enable_watcher {
            let eng = Arc::clone(&engine);
            let sse = sse_tx;
            let active_flag = Arc::clone(&watcher_active);
            let (sd_tx, sd_rx) = bounded::<()>(1);
            let (ready_tx, ready_rx) = bounded::<bool>(1);
            let handle = thread::Builder::new()
                .name("tarkik-watcher".to_string())
                .spawn(move || {
                    run_watcher_loop(&eng, &sse, &sd_rx, &active_flag, Some(&ready_tx));
                })?;
            threads.push(handle);
            match ready_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(true) | Err(_) => {
                    watcher_shutdown_tx = Some(sd_tx);
                }
                Ok(false) => {
                    // Watcher failed to initialize or watch; thread already exited.
                }
            }
        }

        info!("Tarkik Explorer serving at http://{}", actual_addr);

        Ok(Self {
            addr: actual_addr,
            shutdown_tx,
            watcher_shutdown_tx,
            watcher_active,
            runtime: Some(runtime),
            threads,
        })
    }

    /// Returns `true` if the background file watcher is actively watching the repository.
    pub fn is_watcher_active(&self) -> bool {
        self.watcher_active.load(Ordering::Acquire)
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
    pub fn stop(mut self) {
        if let Some(tx) = self.watcher_shutdown_tx.take() {
            let _ = tx.try_send(());
        }
        let _ = self.shutdown_tx.send(true);
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_secs(2));
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for ExplorerServer {
    fn drop(&mut self) {
        if let Some(tx) = self.watcher_shutdown_tx.take() {
            let _ = tx.try_send(());
        }
        let _ = self.shutdown_tx.send(true);
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_timeout(Duration::from_millis(500));
        }
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

struct WatcherActiveGuard<'a>(&'a AtomicBool);
impl Drop for WatcherActiveGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn collect_supported_event_paths(
    repo_root: &Path,
    evt_res: notify::Result<Event>,
    batch: &mut Vec<PathBuf>,
    filter_kind: bool,
) {
    if let Ok(event) = evt_res {
        if !filter_kind
            || matches!(
                event.kind,
                EventKind::Modify(_) | EventKind::Create(_) | EventKind::Remove(_)
            )
        {
            for p in event.paths {
                let ignored = match crate::engine::resolve_repo_relative_path(repo_root, &p) {
                    Some((rel_norm, _)) => crate::engine::is_ignored_path(&rel_norm),
                    None => continue,
                };
                if !ignored && crate::engine::is_supported_explorer_file(&p) {
                    batch.push(p);
                }
            }
        }
    }
}

fn run_watcher_loop(
    engine: &ExplorerEngine,
    sse_tx: &broadcast::Sender<u64>,
    shutdown_rx: &Receiver<()>,
    watcher_active: &AtomicBool,
    ready_tx: Option<&Sender<bool>>,
) {
    run_watcher_loop_with_root(
        engine,
        engine.repo_root(),
        sse_tx,
        shutdown_rx,
        watcher_active,
        ready_tx,
    );
}

fn run_watcher_loop_with_root(
    engine: &ExplorerEngine,
    watch_root: &Path,
    sse_tx: &broadcast::Sender<u64>,
    shutdown_rx: &Receiver<()>,
    watcher_active: &AtomicBool,
    ready_tx: Option<&Sender<bool>>,
) {
    const DEBOUNCE_WINDOW: Duration = Duration::from_millis(150);

    let (fs_tx, fs_rx) = bounded::<notify::Result<Event>>(1024);
    let mut watcher = match RecommendedWatcher::new(
        move |res| {
            let _ = fs_tx.try_send(res);
        },
        Config::default(),
    ) {
        Ok(w) => w,
        Err(e) => {
            warn!("Could not initialize live file watcher: {e}");
            watcher_active.store(false, Ordering::Release);
            if let Some(tx) = ready_tx {
                let _ = tx.try_send(false);
            }
            return;
        }
    };

    if let Err(e) = watcher.watch(watch_root, RecursiveMode::Recursive) {
        warn!("Could not watch repository path: {e}");
        watcher_active.store(false, Ordering::Release);
        if let Some(tx) = ready_tx {
            let _ = tx.try_send(false);
        }
        return;
    }

    watcher_active.store(true, Ordering::Release);
    let _active_guard = WatcherActiveGuard(watcher_active);
    if let Some(tx) = ready_tx {
        let _ = tx.try_send(true);
    }

    let mut batch: Vec<PathBuf> = Vec::new();
    loop {
        batch.clear();

        // Park indefinitely until either an FS event arrives or shutdown is signaled (0 idle wakeups).
        let first_evt = select! {
            recv(shutdown_rx) -> _ => break,
            recv(fs_rx) -> res => match res {
                Ok(evt_res) => evt_res,
                Err(_) => break,
            },
        };
        collect_supported_event_paths(watch_root, first_evt, &mut batch, true);

        if batch.is_empty() {
            while let Ok(evt_res) = fs_rx.try_recv() {
                collect_supported_event_paths(watch_root, evt_res, &mut batch, true);
            }
            if batch.is_empty() {
                continue;
            }
        }

        // First supported event arrived: switch to recv_timeout(remaining) to flush the debounce window.
        let deadline = Instant::now() + DEBOUNCE_WINDOW;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            match fs_rx.recv_timeout(remaining) {
                Ok(evt_res) => {
                    collect_supported_event_paths(watch_root, evt_res, &mut batch, false)
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }

        if !matches!(
            shutdown_rx.try_recv(),
            Err(crossbeam_channel::TryRecvError::Empty)
        ) {
            break;
        }

        if !batch.is_empty() {
            if let Ok(true) = engine.refresh_paths(&batch) {
                let rev = engine.current_revision();
                let _ = sse_tx.send(rev);
            }
        }
    }
}

fn static_etag(cell: &'static OnceLock<String>, body: &[u8]) -> &'static str {
    cell.get_or_init(|| {
        let hash = blake3::hash(body);
        format!("\"{}\"", &hash.to_hex()[..16])
    })
    .as_str()
}

fn api_etag(revision: u64, raw_target: &str) -> String {
    let hash = blake3::hash(raw_target.as_bytes());
    let qhash = u64::from_le_bytes(hash.as_bytes()[..8].try_into().unwrap());
    format!("\"rev{revision}-{qhash:016x}\"")
}

fn header_str<'a>(headers: &'a HeaderMap, name: &header::HeaderName) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

fn etag_matches(if_none_match: &str, expected_etag: &str) -> bool {
    if if_none_match.is_empty() {
        return false;
    }
    let trimmed = if_none_match.trim();
    if trimmed == "*" {
        return true;
    }
    trimmed
        .split(',')
        .map(|part| part.trim().trim_start_matches("W/").trim())
        .any(|candidate| candidate == expected_etag)
}

fn handle_http_request(
    req: Request<Incoming>,
    engine: &ExplorerEngine,
    sse_tx: &broadcast::Sender<u64>,
    sse_active: &Arc<AtomicUsize>,
    shutdown_rx: watch::Receiver<bool>,
    is_loopback: bool,
) -> Response<ExplorerBody> {
    let req_started = Instant::now();
    let method = req.method().clone();
    let raw_target = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");

    if raw_target.len() > 8192 {
        return build_bytes_response(
            StatusCode::URI_TOO_LONG,
            "text/plain; charset=utf-8",
            Bytes::from_static(b"URI Too Long"),
            "no-store",
            None,
            false,
            is_loopback,
        );
    }

    let headers = req.headers();
    let accept_gzip = header_str(headers, &header::ACCEPT_ENCODING)
        .to_ascii_lowercase()
        .contains("gzip");
    let if_none_match = header_str(headers, &header::IF_NONE_MATCH);

    if method != Method::GET && method != Method::POST {
        return build_bytes_response(
            StatusCode::METHOD_NOT_ALLOWED,
            "text/plain; charset=utf-8",
            Bytes::from_static(b"Method not allowed"),
            "no-store",
            None,
            false,
            is_loopback,
        );
    }

    let (path, query_str) = match raw_target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (raw_target, ""),
    };
    let query = parse_query(query_str);

    let resp = match (method, path) {
        (Method::GET, "/") | (Method::GET, "/index.html") => {
            let etag = static_etag(&INDEX_HTML_ETAG, INDEX_HTML.as_bytes());
            serve_static(
                "text/html; charset=utf-8",
                INDEX_HTML.as_bytes(),
                etag,
                if_none_match,
                accept_gzip,
                is_loopback,
            )
        }
        (Method::GET, "/styles.css") => {
            let etag = static_etag(&STYLES_CSS_ETAG, STYLES_CSS.as_bytes());
            serve_static(
                "text/css; charset=utf-8",
                STYLES_CSS.as_bytes(),
                etag,
                if_none_match,
                accept_gzip,
                is_loopback,
            )
        }
        (Method::GET, "/app.js") => {
            let etag = static_etag(&APP_JS_ETAG, APP_JS.as_bytes());
            serve_static(
                "application/javascript; charset=utf-8",
                APP_JS.as_bytes(),
                etag,
                if_none_match,
                accept_gzip,
                is_loopback,
            )
        }
        (Method::GET, "/worker.js") => {
            let etag = static_etag(&WORKER_JS_ETAG, WORKER_JS.as_bytes());
            serve_static(
                "application/javascript; charset=utf-8",
                WORKER_JS.as_bytes(),
                etag,
                if_none_match,
                accept_gzip,
                is_loopback,
            )
        }
        (Method::GET, "/health") | (Method::GET, "/api/health") => {
            let status = engine.health_status();
            let code = if status.is_ready {
                StatusCode::OK
            } else {
                StatusCode::SERVICE_UNAVAILABLE
            };
            json_response(code, &status, None, accept_gzip, is_loopback)
        }
        (Method::GET, "/metrics") | (Method::GET, "/api/metrics") => {
            let snap = engine.metrics_snapshot();
            json_response(StatusCode::OK, &snap, None, accept_gzip, is_loopback)
        }
        (Method::GET, "/api/overview") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let payload = engine.get_overview();
                json_response(
                    StatusCode::OK,
                    &payload,
                    Some(&etag),
                    accept_gzip,
                    is_loopback,
                )
            }
        }
        (Method::GET, "/api/workflow") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let wf = build_workflow_from_query(engine, &query);
                json_response(StatusCode::OK, &wf, Some(&etag), accept_gzip, is_loopback)
            }
        }
        (Method::GET, "/api/workflow/bin") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let wf = build_workflow_from_query(engine, &query);
                let bin = encode_workflow_binary(&wf);
                build_bytes_response(
                    StatusCode::OK,
                    "application/octet-stream",
                    Bytes::from(bin),
                    "no-cache",
                    Some(&etag),
                    accept_gzip,
                    is_loopback,
                )
            }
        }
        (Method::GET, "/api/workflow/page") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let wf = build_workflow_from_query(engine, &query);
                let page = query
                    .get("page")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let page_size = query
                    .get("page_size")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or_else(|| engine.default_page_size())
                    .max(1);

                let total_nodes = wf.nodes.len();
                let total_pages = total_nodes.div_ceil(page_size);
                let start = (page * page_size).min(total_nodes);
                let end = ((page + 1) * page_size).min(total_nodes);
                let page_nodes = wf.nodes[start..end].to_vec();

                let page_resp = crate::models::WorkflowPageResponse {
                    revision: wf.revision,
                    scope: wf.scope.clone(),
                    root_file: wf.root_file.clone(),
                    max_depth: wf.max_depth,
                    total_nodes,
                    total_pages,
                    page,
                    page_size,
                    nodes: page_nodes,
                    edges: wf.edges.clone(),
                    truncated: wf.truncated,
                    notice: wf.notice.clone(),
                    critical_path: wf.critical_path.clone(),
                    max_execution_depth: wf.max_execution_depth,
                    total_reachable_db_ops: wf.total_reachable_db_ops,
                };
                json_response(
                    StatusCode::OK,
                    &page_resp,
                    Some(&etag),
                    accept_gzip,
                    is_loopback,
                )
            }
        }
        (Method::GET, "/api/workflow/critical-path") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let root_file = query.get("root_file").map(String::as_str);
                let depth = query
                    .get("depth")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(8);
                let scope = query.get("scope").map(String::as_str).unwrap_or("file");
                let analysis = engine.get_critical_path_analysis(root_file, depth, scope);
                json_response(
                    StatusCode::OK,
                    &analysis,
                    Some(&etag),
                    accept_gzip,
                    is_loopback,
                )
            }
        }
        (Method::GET, "/api/analysis/scc") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let scc = engine.get_scc_analysis();
                json_response(StatusCode::OK, &scc, Some(&etag), accept_gzip, is_loopback)
            }
        }
        (Method::GET, "/api/schemas") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let schemas = engine.get_schemas();
                json_response(
                    StatusCode::OK,
                    &schemas,
                    Some(&etag),
                    accept_gzip,
                    is_loopback,
                )
            }
        }
        (Method::GET, "/api/search") => {
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                let q = query.get("q").map(String::as_str).unwrap_or("");
                let limit = query
                    .get("limit")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(20);
                let hits = engine.search(q, limit);
                json_response(StatusCode::OK, &hits, Some(&etag), accept_gzip, is_loopback)
            }
        }
        (Method::GET | Method::POST, "/api/set-root") => {
            let Some(file) = query.get("file").map(String::as_str) else {
                return error_json_response(
                    StatusCode::BAD_REQUEST,
                    "Missing 'file' query parameter",
                );
            };
            match engine.set_root_file(file) {
                Ok(resolved) => json_response(
                    StatusCode::OK,
                    &serde_json::json!({ "root_file": resolved }),
                    None,
                    accept_gzip,
                    is_loopback,
                ),
                Err(e) => error_json_response(StatusCode::BAD_REQUEST, &e.to_string()),
            }
        }
        (Method::GET, "/api/export") => {
            let root_file = query.get("root_file").map(String::as_str);
            let depth = query
                .get("depth")
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(4);
            let scope = query.get("scope").map(String::as_str).unwrap_or("file");
            match engine.export_standalone_html_with_scope(root_file, depth, scope) {
                Ok(html) => attachment_response(
                    "text/html; charset=utf-8",
                    "tarkik-workflow.html",
                    Bytes::from(html),
                ),
                Err(e) => error_json_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        (Method::GET, "/api/export-md") => {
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
                Ok(md) => attachment_response(
                    "text/markdown; charset=utf-8",
                    "tarkik-technical-docs.md",
                    Bytes::from(md),
                ),
                Err(e) => error_json_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
            }
        }
        (Method::GET, "/api/events") => {
            return serve_sse(engine.current_revision(), sse_tx, sse_active, shutdown_rx);
        }
        (Method::GET, p) if p.starts_with("/api/symbol/") => {
            let id_str = &p["/api/symbol/".len()..];
            let Ok(sym_id) = id_str.parse::<u64>() else {
                return error_json_response(StatusCode::BAD_REQUEST, "Invalid symbol ID");
            };
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                match engine.get_symbol_detail(sym_id) {
                    Ok(det) => {
                        json_response(StatusCode::OK, &det, Some(&etag), accept_gzip, is_loopback)
                    }
                    Err(e) => error_json_response(StatusCode::NOT_FOUND, &e.to_string()),
                }
            }
        }
        (Method::GET, p) if p.starts_with("/api/entry/") => {
            let id_str = &p["/api/entry/".len()..];
            let Ok(file_id) = id_str.parse::<u32>() else {
                return error_json_response(StatusCode::BAD_REQUEST, "Invalid entry file ID");
            };
            let etag = api_etag(engine.current_revision(), raw_target);
            if etag_matches(if_none_match, &etag) {
                not_modified_response(&etag)
            } else {
                match engine.get_entry_detail(file_id) {
                    Ok(det) => {
                        json_response(StatusCode::OK, &det, Some(&etag), accept_gzip, is_loopback)
                    }
                    Err(e) => error_json_response(StatusCode::NOT_FOUND, &e.to_string()),
                }
            }
        }
        _ => error_json_response(StatusCode::NOT_FOUND, "Endpoint not found"),
    };

    if path.starts_with("/api/") {
        engine.record_telemetry(
            TELEMETRY_PHASE_HTTP_SERVE,
            engine.current_revision(),
            req_started.elapsed().as_nanos() as u64,
            0,
        );
    }

    resp
}

fn build_workflow_from_query(
    engine: &ExplorerEngine,
    query: &HashMap<String, String>,
) -> Arc<WorkflowGraphResponse> {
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

    engine.build_workflow_with_scope(
        root_file,
        root_symbol,
        depth,
        include_db,
        include_unresolved,
        scope,
    )
}

/// Encodes a [`WorkflowGraphResponse`] into the aligned little-endian `TRK1` binary wire format.
///
/// Layout (zero implicit padding, descending alignment):
/// - 32-byte header: `[0..4] Magic("TRK1") | [4..8] Version(u16)|Flags(u16) | [8..16] Rev(u64) |
///   [16..20] NodeCount(u32) | [20..24] EdgeCount(u32) | [24..28] StringPoolLen(u32) | [28..32] Reserved(u32)`
/// - `symbol_id[N]` (`u64`)
/// - `x[N]` (`f32`), `y[N]` (`f32`)
/// - `layer[N]` (`u32`), `label_off[N]` (`u32`), `label_len[N]` (`u32`), `edge_src[E]` (`u32`), `edge_dst[E]` (`u32`)
/// - `kind[N]` (`u8`), `confidence[N]` (`u8`), `edge_meta[E]` (`u8`, packed `kind: 4b | conf: 4b`)
/// - `utf8_string_pool[StringPoolLen]` (`u8`)
pub fn encode_workflow_binary(wf: &WorkflowGraphResponse) -> Vec<u8> {
    let mut columns: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (idx, node) in wf.nodes.iter().enumerate() {
        columns.entry(node.layer).or_default().push(idx);
    }

    let n = wf.nodes.len();
    let mut ordered_indices = Vec::with_capacity(n);
    let mut x_coords = vec![0.0f32; n];
    let mut y_coords = vec![0.0f32; n];
    let mut id_to_dense: HashMap<&str, u32> = HashMap::with_capacity(n);

    for (col_idx, (_layer, mut col_nodes)) in columns.into_iter().enumerate() {
        col_nodes.sort_by(|&a, &b| {
            let na = &wf.nodes[a];
            let nb = &wf.nodes[b];
            let a_db = u8::from(na.node_kind == "database");
            let b_db = u8::from(nb.node_kind == "database");
            a_db.cmp(&b_db)
                .then_with(|| na.file_path.cmp(&nb.file_path))
                .then_with(|| na.line.cmp(&nb.line))
                .then_with(|| na.label.cmp(&nb.label))
        });

        let x = 40.0 + (col_idx as f32) * (CARD_W + COL_GAP);
        let mut cur_y = 40.0f32;
        for orig_idx in col_nodes {
            let dense_idx = ordered_indices.len();
            x_coords[dense_idx] = x;
            y_coords[dense_idx] = cur_y;
            id_to_dense.insert(wf.nodes[orig_idx].id.as_str(), dense_idx as u32);
            ordered_indices.push(orig_idx);
            cur_y += CARD_H + ROW_GAP;
        }
    }

    let mut label_off = Vec::with_capacity(n);
    let mut label_len = Vec::with_capacity(n);
    let mut utf8_pool = Vec::new();
    for &orig_idx in &ordered_indices {
        let lbl = wf.nodes[orig_idx].label.as_bytes();
        label_off.push(utf8_pool.len() as u32);
        label_len.push(lbl.len() as u32);
        utf8_pool.extend_from_slice(lbl);
    }

    let mut edge_src = Vec::with_capacity(wf.edges.len());
    let mut edge_dst = Vec::with_capacity(wf.edges.len());
    let mut edge_meta = Vec::with_capacity(wf.edges.len());
    for edge in &wf.edges {
        if let (Some(&s), Some(&d)) = (
            id_to_dense.get(edge.source.as_str()),
            id_to_dense.get(edge.target.as_str()),
        ) {
            edge_src.push(s);
            edge_dst.push(d);
            let kind_bits: u8 = match edge.kind.as_str() {
                "READS_FROM" => 1,
                "WRITES_TO" => 2,
                "DDL" => 3,
                "VALIDATES_WITH" => 4,
                "UNRESOLVED_CALL" => 5,
                _ => 0, // CALLS
            };
            let conf_bits: u8 = match edge.confidence {
                Confidence::Confirmed => 0,
                Confidence::Inferred => 1,
                Confidence::Unresolved => 2,
            };
            let cycle_bit = if edge.is_cycle { 0x40 } else { 0 };
            let crit_bit = if edge.is_critical_path { 0x80 } else { 0 };
            edge_meta.push((kind_bits & 0x0f) | ((conf_bits & 0x03) << 4) | cycle_bit | crit_bit);
        }
    }

    let e = edge_src.len();
    let s = utf8_pool.len();
    let total_bytes = 32 + n * 30 + e * 9 + s;
    let mut out = Vec::with_capacity(total_bytes);

    let flags: u16 = u16::from(wf.truncated) | (u16::from(!wf.critical_path.is_empty()) << 1);
    out.extend_from_slice(WORKFLOW_BIN_MAGIC);
    out.extend_from_slice(&WORKFLOW_BIN_VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&wf.revision.to_le_bytes());
    out.extend_from_slice(&(n as u32).to_le_bytes());
    out.extend_from_slice(&(e as u32).to_le_bytes());
    out.extend_from_slice(&(s as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    // 8-byte aligned: symbol_id[N]
    for &orig_idx in &ordered_indices {
        let sym = wf.nodes[orig_idx].symbol_id.unwrap_or(0);
        out.extend_from_slice(&sym.to_le_bytes());
    }
    // 4-byte aligned: x[N], y[N]
    for &x in &x_coords {
        out.extend_from_slice(&x.to_le_bytes());
    }
    for &y in &y_coords {
        out.extend_from_slice(&y.to_le_bytes());
    }
    // 4-byte aligned: layer[N], label_off[N], label_len[N], edge_src[E], edge_dst[E]
    for &orig_idx in &ordered_indices {
        out.extend_from_slice(&(wf.nodes[orig_idx].layer as u32).to_le_bytes());
    }
    for &off in &label_off {
        out.extend_from_slice(&off.to_le_bytes());
    }
    for &len in &label_len {
        out.extend_from_slice(&len.to_le_bytes());
    }
    for &src in &edge_src {
        out.extend_from_slice(&src.to_le_bytes());
    }
    for &dst in &edge_dst {
        out.extend_from_slice(&dst.to_le_bytes());
    }
    // 1-byte aligned: kind[N], confidence[N], edge_meta[E]
    for &orig_idx in &ordered_indices {
        let node = &wf.nodes[orig_idx];
        let base_kind: u8 = match node.node_kind.as_str() {
            "method" => 1,
            "entrypoint" => 2,
            "module_entry" => 3,
            "database" => 4,
            "validator" => 5,
            "external" => 6,
            _ => 0,
        };
        let crit_bit = if node.is_critical_path { 0x10 } else { 0 };
        let entry_bit = if node.is_entrypoint || node.route.is_some() {
            0x20
        } else {
            0
        };
        let async_bit = if node.is_async { 0x40 } else { 0 };
        out.push((base_kind & 0x0f) | crit_bit | entry_bit | async_bit);
    }
    for &orig_idx in &ordered_indices {
        let conf: u8 = match wf.nodes[orig_idx].confidence {
            Confidence::Confirmed => 0,
            Confidence::Inferred => 1,
            Confidence::Unresolved => 2,
        };
        out.push(conf);
    }
    out.extend_from_slice(&edge_meta);
    out.extend_from_slice(&utf8_pool);

    debug_assert_eq!(out.len(), total_bytes);
    out
}

struct SseClientGuard(Arc<AtomicUsize>);
impl Drop for SseClientGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn serve_sse(
    initial_rev: u64,
    sse_tx: &broadcast::Sender<u64>,
    sse_active: &Arc<AtomicUsize>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Response<ExplorerBody> {
    let prev = sse_active.fetch_add(1, Ordering::Relaxed);
    if prev >= MAX_SSE_CLIENTS {
        sse_active.fetch_sub(1, Ordering::Relaxed);
        return build_bytes_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "text/plain; charset=utf-8",
            Bytes::from_static(b"Too many active SSE subscribers"),
            "no-store",
            None,
            false,
            true,
        );
    }

    let (tx, rx) = mpsc::channel::<Bytes>(32);
    let mut rev_rx = sse_tx.subscribe();
    let guard = SseClientGuard(Arc::clone(sse_active));

    tokio::spawn(async move {
        let _guard = guard;
        let hello = Bytes::from(format!(
            "event: ready\ndata: {{\"revision\":{initial_rev}}}\n\n"
        ));
        if tx.send(hello).await.is_err() {
            return;
        }

        let mut ping_interval = tokio::time::interval(Duration::from_secs(10));
        ping_interval.tick().await;

        enum SseEvent {
            Shutdown,
            Update(Result<u64, broadcast::error::RecvError>),
            Ping,
        }

        loop {
            let evt = {
                let mut sd_fut = std::pin::pin!(shutdown_rx.changed());
                let mut rev_fut = std::pin::pin!(rev_rx.recv());
                std::future::poll_fn(|cx| {
                    if std::future::Future::poll(sd_fut.as_mut(), cx).is_ready() {
                        return Poll::Ready(SseEvent::Shutdown);
                    }
                    if let Poll::Ready(res) = std::future::Future::poll(rev_fut.as_mut(), cx) {
                        return Poll::Ready(SseEvent::Update(res));
                    }
                    if ping_interval.poll_tick(cx).is_ready() {
                        return Poll::Ready(SseEvent::Ping);
                    }
                    Poll::Pending
                })
                .await
            };

            match evt {
                SseEvent::Shutdown => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                SseEvent::Update(recv) => match recv {
                    Ok(new_rev) => {
                        let msg = Bytes::from(format!(
                            "event: update\ndata: {{\"revision\":{new_rev}}}\n\n"
                        ));
                        if tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                SseEvent::Ping => {
                    if tx.send(Bytes::from_static(b": ping\n\n")).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(header::CONNECTION, "keep-alive")
        .header("X-Content-Type-Options", "nosniff")
        .body(ExplorerBody::Stream(rx))
        .unwrap()
}

fn serve_static(
    content_type: &'static str,
    body: &'static [u8],
    etag: &'static str,
    if_none_match: &str,
    accept_gzip: bool,
    is_loopback: bool,
) -> Response<ExplorerBody> {
    if etag_matches(if_none_match, etag) {
        return not_modified_response(etag);
    }
    build_bytes_response(
        StatusCode::OK,
        content_type,
        Bytes::from_static(body),
        "public, max-age=60",
        Some(etag),
        accept_gzip,
        is_loopback,
    )
}

fn not_modified_response(etag: &str) -> Response<ExplorerBody> {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, "no-cache")
        .header("X-Content-Type-Options", "nosniff")
        .body(ExplorerBody::Full(Full::new(Bytes::new())))
        .unwrap()
}

fn json_response<T: serde::Serialize>(
    status: StatusCode,
    value: &T,
    etag: Option<&str>,
    accept_gzip: bool,
    _is_loopback: bool,
) -> Response<ExplorerBody> {
    match serde_json::to_vec(value) {
        Ok(bytes) => build_bytes_response(
            status,
            "application/json; charset=utf-8",
            Bytes::from(bytes),
            if etag.is_some() {
                "no-cache"
            } else {
                "no-store"
            },
            etag,
            accept_gzip,
            false,
        ),
        Err(e) => error_json_response(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn error_json_response(status: StatusCode, msg: &str) -> Response<ExplorerBody> {
    let body = serde_json::json!({ "error": msg });
    let bytes = serde_json::to_vec(&body).unwrap_or_else(|_| b"{\"error\":\"internal\"}".to_vec());
    build_bytes_response(
        status,
        "application/json; charset=utf-8",
        Bytes::from(bytes),
        "no-store",
        None,
        false,
        true,
    )
}

fn attachment_response(
    content_type: &'static str,
    filename: &'static str,
    body: Bytes,
) -> Response<ExplorerBody> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        )
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .body(ExplorerBody::Full(Full::new(body)))
        .unwrap()
}

fn should_compress_gzip(len: usize, accept_gzip: bool, is_loopback: bool) -> bool {
    accept_gzip && (!is_loopback || len >= LOOPBACK_GZIP_THRESHOLD_BYTES)
}

fn build_bytes_response(
    status: StatusCode,
    content_type: &str,
    body: Bytes,
    cache_control: &str,
    etag: Option<&str>,
    accept_gzip: bool,
    is_loopback: bool,
) -> Response<ExplorerBody> {
    let mut compressed_ok = None;
    if should_compress_gzip(body.len(), accept_gzip, is_loopback) {
        if let Ok(gz) = gzip_compress(&body) {
            compressed_ok = Some(Bytes::from(gz));
        }
    }

    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .header("X-Content-Type-Options", "nosniff")
        .header(header::VARY, "Accept-Encoding");

    if let Some(tag) = etag {
        builder = builder.header(header::ETAG, tag);
    }

    if let Some(gz) = compressed_ok {
        builder = builder.header(header::CONTENT_ENCODING, "gzip");
        builder.body(ExplorerBody::Full(Full::new(gz))).unwrap()
    } else {
        builder.body(ExplorerBody::Full(Full::new(body))).unwrap()
    }
}

fn gzip_compress(data: &[u8]) -> std::io::Result<Vec<u8>> {
    use flate2::write::GzEncoder;
    use flate2::Compression;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(data)?;
    encoder.finish()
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
    use crate::models::{WorkflowEdgeDto, WorkflowNodeDto};
    use std::io::{BufRead, BufReader, Read};
    use std::net::TcpStream;
    use tempfile::TempDir;

    fn send_http_request(stream: &mut TcpStream, raw_req: &str) -> (String, Vec<u8>) {
        stream.write_all(raw_req.as_bytes()).expect("write request");
        let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
        let mut head = String::new();
        let mut content_length: usize = 0;

        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("read header line");
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("content-length") {
                    content_length = v.trim().parse::<usize>().unwrap_or(0);
                }
            }
            head.push_str(&line);
        }

        let mut body = vec![0u8; content_length];
        if content_length > 0 {
            reader.read_exact(&mut body).expect("read exact body");
        }
        (head, body)
    }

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

        // Request /health and verify adaptive resource_tier is exposed
        let mut health_conn = TcpStream::connect(addr).expect("connect health");
        let (health_head, health_body) = send_http_request(
            &mut health_conn,
            "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let health_body_str = String::from_utf8_lossy(&health_body);
        assert!(health_head.contains("200 OK"));
        assert!(health_body_str.contains("\"resource_tier\""));

        // Request /api/overview over real loopback TCP socket (reuse same Keep-Alive socket!)
        let (ov_head, ov_body) = send_http_request(
            &mut health_conn,
            "GET /api/overview HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let ov_body_str = String::from_utf8_lossy(&ov_body);
        assert!(ov_head.contains("200 OK"));
        assert!(ov_body_str.contains("\"active_root_file\":\"app.py\""));

        // Request /api/workflow (including scope=project)
        let (wf_head, wf_body) = send_http_request(
            &mut health_conn,
            "GET /api/workflow?root_file=app.py&scope=project HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let wf_body_str = String::from_utf8_lossy(&wf_body);
        assert!(wf_head.contains("200 OK"));
        assert!(wf_body_str.contains("\"label\":\"main\""));
        assert!(wf_body_str.contains("\"scope\":\"project\""));

        // Request /api/export-md
        let (md_head, md_body) = send_http_request(
            &mut health_conn,
            "GET /api/export-md?root_file=app.py&scope=project HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let md_body_str = String::from_utf8_lossy(&md_body);
        assert!(md_head.contains("200 OK"));
        assert!(md_head.to_ascii_lowercase().contains("text/markdown"));
        assert!(md_body_str.contains("# "));
        assert!(md_body_str.contains("```mermaid"));

        // Request /api/workflow/page (paginated chunk endpoint)
        let (page_head, page_body) = send_http_request(
            &mut health_conn,
            "GET /api/workflow/page?root_file=app.py&page=0&page_size=5 HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        let page_body_str = String::from_utf8_lossy(&page_body);
        assert!(page_head.contains("200 OK"));
        assert!(page_body_str.contains("\"total_nodes\":"));
        assert!(page_body_str.contains("\"total_pages\":"));
        assert!(page_body_str.contains("\"page\":0"));
        assert!(page_body_str.contains("\"page_size\":5"));

        // Test ETag conditional caching on static assets (/styles.css and /worker.js)
        let (static_head, _) = send_http_request(
            &mut health_conn,
            "GET /styles.css HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(static_head.contains("200 OK"));
        let etag_line = static_head
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("etag:"))
            .expect("ETag header");
        let etag_val = etag_line.split_once(':').unwrap().1.trim();

        let (cached_head, cached_body) = send_http_request(
            &mut health_conn,
            &format!(
                "GET /styles.css HTTP/1.1\r\nHost: localhost\r\nIf-None-Match: {etag_val}\r\n\r\n"
            ),
        );
        assert!(cached_head.contains("304 Not Modified"));
        assert!(cached_body.is_empty());

        let (worker_head, worker_body) = send_http_request(
            &mut health_conn,
            "GET /worker.js HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(worker_head.contains("200 OK"));
        assert!(String::from_utf8_lossy(&worker_body).contains("IS_LE"));

        // Loopback compression skip (< 512 KB binary/static must NOT be gzipped on loopback)
        let (small_gz_head, _) = send_http_request(
            &mut health_conn,
            "GET /api/workflow/bin HTTP/1.1\r\nHost: localhost\r\nAccept-Encoding: gzip, deflate\r\n\r\n",
        );
        assert!(small_gz_head.contains("200 OK"));
        assert!(!small_gz_head
            .to_ascii_lowercase()
            .contains("content-encoding: gzip"));

        // Large payload (>= 512 KB) with Accept-Encoding: gzip MUST compress
        assert!(!should_compress_gzip(1024, true, true));
        assert!(should_compress_gzip(
            LOOPBACK_GZIP_THRESHOLD_BYTES,
            true,
            true
        ));
        assert!(should_compress_gzip(1024, true, false));

        server.stop();
    }

    fn make_dummy_node(
        id: &str,
        sym_id: Option<u64>,
        layer: usize,
        kind: &str,
        label: &str,
    ) -> WorkflowNodeDto {
        WorkflowNodeDto {
            id: id.to_string(),
            symbol_id: sym_id,
            schema_id: None,
            node_kind: kind.to_string(),
            label: label.to_string(),
            qualified_name: label.to_string(),
            file_path: "app.py".to_string(),
            line: 1,
            layer,
            is_async: false,
            is_entrypoint: layer == 0,
            route: None,
            param_count: 0,
            default_param_count: 0,
            condition_count: 0,
            input_validators: vec![],
            return_type: None,
            db_read_count: 0,
            db_write_count: 0,
            callee_count: 0,
            caller_count: 0,
            summary: None,
            has_more_children: false,
            confidence: Confidence::Confirmed,
            is_critical_path: false,
            downstream_depth: 0,
            transitive_db_ops: 0,
            topological_rank: layer,
        }
    }

    #[test]
    fn test_workflow_bin_header_and_alignment() {
        // Test both odd (3) and even (4) node counts to verify zero implicit padding
        for node_count in [3usize, 4usize] {
            let mut nodes = Vec::new();
            for i in 0..node_count {
                nodes.push(make_dummy_node(
                    &format!("sym:{}", 100 + i),
                    Some((100 + i) as u64),
                    i % 2,
                    if i == 0 { "entrypoint" } else { "function" },
                    &format!("fn_{i}"),
                ));
            }
            let edges = vec![WorkflowEdgeDto {
                id: "e0".to_string(),
                source: "sym:100".to_string(),
                target: "sym:101".to_string(),
                kind: "READS_FROM".to_string(),
                label: None,
                condition: None,
                branch_kind: None,
                line: 10,
                confidence: Confidence::Inferred,
                is_cycle: false,
                is_critical_path: true,
            }];

            let wf = WorkflowGraphResponse {
                revision: 42,
                scope: "file".to_string(),
                root_file: Some("app.py".to_string()),
                root_symbol_id: None,
                max_depth: 4,
                nodes,
                edges,
                truncated: false,
                notice: None,
                critical_path: vec!["sym:100".to_string()],
                max_execution_depth: 1,
                total_reachable_db_ops: 1,
            };

            let bin = encode_workflow_binary(&wf);
            assert_eq!(&bin[0..4], b"TRK1");
            assert_eq!(u16::from_le_bytes(bin[4..6].try_into().unwrap()), 1);
            let flags = u16::from_le_bytes(bin[6..8].try_into().unwrap());
            assert_eq!(flags & 0b10, 0b10); // critical_path non-empty
            assert_eq!(u64::from_le_bytes(bin[8..16].try_into().unwrap()), 42);
            let n = u32::from_le_bytes(bin[16..20].try_into().unwrap()) as usize;
            let e = u32::from_le_bytes(bin[20..24].try_into().unwrap()) as usize;
            let s = u32::from_le_bytes(bin[24..28].try_into().unwrap()) as usize;
            assert_eq!(n, node_count);
            assert_eq!(e, 1);
            assert_eq!(bin.len(), 32 + n * 30 + e * 9 + s);

            // Verify section offsets are strictly aligned for typed arrays
            let sym_off = 32;
            let x_off = sym_off + n * 8;
            let y_off = x_off + n * 4;
            let layer_off = y_off + n * 4;
            let lbl_off = layer_off + n * 4;
            let lbl_len = lbl_off + n * 4;
            let esrc_off = lbl_len + n * 4;
            let edst_off = esrc_off + e * 4;
            let kind_off = edst_off + e * 4;
            let conf_off = kind_off + n;
            let emeta_off = conf_off + n;
            let pool_off = emeta_off + e;

            assert_eq!(sym_off % 8, 0);
            assert_eq!(x_off % 4, 0);
            assert_eq!(y_off % 4, 0);
            assert_eq!(layer_off % 4, 0);
            assert_eq!(lbl_off % 4, 0);
            assert_eq!(lbl_len % 4, 0);
            assert_eq!(esrc_off % 4, 0);
            assert_eq!(edst_off % 4, 0);
            assert_eq!(pool_off + s, bin.len());

            // Verify edge_meta[0] packed bits: READS_FROM (1) | Inferred (1 << 4) | critical (0x80)
            assert_eq!(bin[emeta_off], 1 | (1 << 4) | 0x80);
        }
    }

    #[test]
    fn test_api_etag_and_304_not_modified() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(tmp.path().join("app.py"), "def entry():\n    return 1\n").unwrap();

        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");
        let server = ExplorerServer::start(engine, 0).expect("server start");
        let addr = server.local_addr();

        let mut conn = TcpStream::connect(addr).expect("connect");
        let (head1, body1) = send_http_request(
            &mut conn,
            "GET /api/workflow/bin?root_file=app.py HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(head1.contains("200 OK"));
        assert_eq!(&body1[0..4], b"TRK1");
        let etag_line = head1
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("etag:"))
            .expect("ETag header on /api/workflow/bin");
        let etag_val = etag_line.split_once(':').unwrap().1.trim();

        let (head2, body2) = send_http_request(
            &mut conn,
            &format!("GET /api/workflow/bin?root_file=app.py HTTP/1.1\r\nHost: localhost\r\nIf-None-Match: {etag_val}\r\n\r\n"),
        );
        assert!(head2.contains("304 Not Modified"));
        assert!(body2.is_empty());

        server.stop();
    }

    #[test]
    fn test_keep_alive_concurrency_stress() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(
            tmp.path().join("app.py"),
            "def main():\n    return helper()\n\ndef helper():\n    return 42\n",
        )
        .unwrap();

        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");
        let server = ExplorerServer::start(engine, 0).expect("server start");
        let addr = server.local_addr();

        // 1. Open 8 simultaneous idle Keep-Alive TCP connections
        let mut idle_conns = Vec::with_capacity(8);
        for _ in 0..8 {
            let mut conn = TcpStream::connect(addr).expect("connect keep-alive");
            let (head, _) =
                send_http_request(&mut conn, "GET /health HTTP/1.1\r\nHost: localhost\r\n\r\n");
            assert!(head.contains("200 OK"));
            idle_conns.push(conn);
        }

        // 2. Open an active SSE stream on /api/events
        let mut sse_conn = TcpStream::connect(addr).expect("connect sse");
        sse_conn
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        sse_conn
            .write_all(b"GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write sse");
        let mut sse_reader = BufReader::new(sse_conn.try_clone().unwrap());
        let mut sse_buf = String::new();
        for _ in 0..10 {
            let mut line = String::new();
            sse_reader.read_line(&mut line).expect("read sse line");
            sse_buf.push_str(&line);
            if sse_buf.contains("event: ready") {
                break;
            }
        }
        assert!(sse_buf.contains("event: ready"));

        // 3. Concurrently fetch /api/workflow/bin across 4 threads while all 8 Keep-Alive
        //    connections + 1 SSE stream remain open (verifies zero thread pinning/deadlock)
        let handles: Vec<_> = (0..4)
            .map(|_| {
                thread::spawn(move || {
                    let mut c = TcpStream::connect(addr).expect("connect worker");
                    for _ in 0..3 {
                        let (h, b) = send_http_request(
                            &mut c,
                            "GET /api/workflow/bin?root_file=app.py HTTP/1.1\r\nHost: localhost\r\n\r\n",
                        );
                        assert!(h.contains("200 OK"));
                        assert_eq!(&b[0..4], b"TRK1");
                    }
                })
            })
            .collect();

        for h in handles {
            h.join().expect("concurrent fetch thread");
        }

        // 4. Verify the 8 idle Keep-Alive connections are still reusable
        for mut conn in idle_conns {
            let (head, _) = send_http_request(
                &mut conn,
                "GET /api/overview HTTP/1.1\r\nHost: localhost\r\n\r\n",
            );
            assert!(head.contains("200 OK"));
        }

        drop(sse_reader);
        drop(sse_conn);
        server.stop();
    }

    #[test]
    fn test_start_with_watcher_explicit_override() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(tmp.path().join("app.py"), "def main():\n    return 1\n").unwrap();

        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");

        // 1. Explicitly disabling the watcher must not spawn the watcher thread
        let server_disabled =
            ExplorerServer::start_with_watcher(Arc::clone(&engine), 0, false).expect("start false");
        assert!(!server_disabled.is_watcher_active());
        server_disabled.stop();

        // 2. Explicitly enabling the watcher must spawn it and emit live SSE updates
        let server_enabled =
            ExplorerServer::start_with_watcher(engine, 0, true).expect("start true");
        assert!(server_enabled.is_watcher_active());
        let addr = server_enabled.local_addr();

        let mut sse_conn = TcpStream::connect(addr).expect("connect sse");
        sse_conn
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        sse_conn
            .write_all(b"GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write sse");
        let mut sse_reader = BufReader::new(sse_conn.try_clone().unwrap());

        let mut ready_seen = false;
        let mut buf = String::new();
        for _ in 0..16 {
            let mut line = String::new();
            sse_reader.read_line(&mut line).expect("read sse ready");
            buf.push_str(&line);
            if buf.contains("event: ready") && line == "\n" {
                ready_seen = true;
                break;
            }
        }
        assert!(ready_seen, "expected initial ready SSE frame, got: {buf}");

        std::fs::write(tmp.path().join("added.py"), "def added():\n    return 2\n")
            .expect("write added.py");

        let mut update_seen = false;
        let mut update_buf = String::new();
        for _ in 0..32 {
            let mut line = String::new();
            if sse_reader.read_line(&mut line).is_err() {
                break;
            }
            update_buf.push_str(&line);
            if update_buf.contains("event: update") && line == "\n" {
                update_seen = true;
                break;
            }
        }
        assert!(
            update_seen,
            "expected live update SSE frame from explicit watcher, got: {update_buf}"
        );

        drop(sse_reader);
        drop(sse_conn);
        server_enabled.stop();
    }

    #[test]
    fn test_watcher_works_under_ignored_ancestor_dir() {
        let tmp = TempDir::new().expect("temp dir");
        let repo = tmp.path().join("build").join("project");
        std::fs::create_dir_all(&repo).expect("mkdir");
        std::fs::write(repo.join("app.py"), "def main():\n    return 1\n").expect("write app");

        let engine = ExplorerEngine::open(&repo, Some("app.py")).expect("engine");
        let server = ExplorerServer::start_with_watcher(engine, 0, true).expect("start true");
        assert!(server.is_watcher_active());

        let mut sse_conn = TcpStream::connect(server.local_addr()).expect("connect sse");
        sse_conn
            .set_read_timeout(Some(Duration::from_secs(8)))
            .unwrap();
        sse_conn
            .write_all(b"GET /api/events HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .expect("write sse");
        let mut sse_reader = BufReader::new(sse_conn.try_clone().unwrap());

        let mut buf = String::new();
        for _ in 0..16 {
            let mut line = String::new();
            sse_reader.read_line(&mut line).expect("read sse ready");
            buf.push_str(&line);
            if buf.contains("event: ready") && line == "\n" {
                break;
            }
        }
        assert!(buf.contains("event: ready"));

        std::fs::write(repo.join("added.py"), "def added():\n    return 2\n").expect("write added");

        let mut update_seen = false;
        let mut update_buf = String::new();
        for _ in 0..32 {
            let mut line = String::new();
            if sse_reader.read_line(&mut line).is_err() {
                break;
            }
            update_buf.push_str(&line);
            if update_buf.contains("event: update") && line == "\n" {
                update_seen = true;
                break;
            }
        }
        assert!(
            update_seen,
            "expected live update SSE frame when repo sits under ancestor 'build/' dir, got: {update_buf}"
        );

        drop(sse_reader);
        drop(sse_conn);
        server.stop();
    }

    #[test]
    fn test_watcher_failure_reports_inactive() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(tmp.path().join("app.py"), "def main():\n    return 1\n").unwrap();
        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");
        let missing_root = tmp.path().join("does_not_exist");

        let (sse_tx, _) = broadcast::channel::<u64>(4);
        let (_sd_tx, sd_rx) = bounded::<()>(1);
        let (ready_tx, ready_rx) = bounded::<bool>(1);
        let active = AtomicBool::new(true);

        run_watcher_loop_with_root(
            &engine,
            &missing_root,
            &sse_tx,
            &sd_rx,
            &active,
            Some(&ready_tx),
        );

        assert_eq!(ready_rx.recv_timeout(Duration::from_secs(1)), Ok(false));
        assert!(!active.load(Ordering::Acquire));
    }

    #[test]
    fn test_embedded_ui_and_export_include_wire_tracing_hooks() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(
            tmp.path().join("app.py"),
            "def main():\n    return helper()\n\ndef helper():\n    return 1\n",
        )
        .expect("write app.py");

        let engine = ExplorerEngine::open(tmp.path(), Some("app.py")).expect("engine");
        let server = ExplorerServer::start(engine, 0).expect("server start");
        let addr = server.local_addr();
        let mut conn = TcpStream::connect(addr).expect("connect");

        let (html_head, html_body) = send_http_request(
            &mut conn,
            "GET /index.html HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(html_head.contains("200 OK"));
        let html_str = String::from_utf8_lossy(&html_body);
        assert!(
            html_str.contains("activeEdgesGroup"),
            "/index.html missing activeEdgesGroup"
        );

        let (css_head, css_body) = send_http_request(
            &mut conn,
            "GET /styles.css HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(css_head.contains("200 OK"));
        let css_str = String::from_utf8_lossy(&css_body);
        assert!(
            css_str.contains("wf-edge-hit"),
            "/styles.css missing wf-edge-hit"
        );

        let (js_head, js_body) = send_http_request(
            &mut conn,
            "GET /app.js HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(js_head.contains("200 OK"));
        let js_str = String::from_utf8_lossy(&js_body);
        for hook in [
            "activeEdgesGroup",
            "wf-edge-hit",
            "onEdgeClicked",
            "computeConnectedTrace",
            "hitTestCanvasEdge",
            "computeEdgeBezier",
        ] {
            assert!(js_str.contains(hook), "/app.js missing {hook}");
        }

        let (export_head, export_body) = send_http_request(
            &mut conn,
            "GET /api/export?root_file=app.py&scope=project HTTP/1.1\r\nHost: localhost\r\n\r\n",
        );
        assert!(export_head.contains("200 OK"));
        assert!(export_head.to_ascii_lowercase().contains("text/html"));
        let export_str = String::from_utf8_lossy(&export_body);
        assert!(export_str.contains("__TARKIK_SNAPSHOT__"));
        for hook in [
            "activeEdgesGroup",
            "wf-edge-hit",
            "onEdgeClicked",
            "computeConnectedTrace",
            "hitTestCanvasEdge",
            "computeEdgeBezier",
        ] {
            assert!(
                export_str.contains(hook),
                "standalone HTML export missing {hook}"
            );
        }

        server.stop();
    }
}
