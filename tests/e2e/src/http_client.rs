use reqwest::blocking::{Client, RequestBuilder, Response};
use reqwest::Method;
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// HTTP client helper for communicating with the loopback `ExplorerServer`.
#[derive(Clone)]
pub struct TarkikHttpClient {
    base_url: String,
    client: Client,
}

impl TarkikHttpClient {
    /// Creates a new `TarkikHttpClient` targeting `http://127.0.0.1:<port>`.
    pub fn new(port: u16) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .gzip(false) // don't automatically decompress so tests can assert gzip headers/content if desired
            .build()
            .expect("failed to construct reqwest client");

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            client,
        }
    }

    /// Creates a new `TarkikHttpClient` with automatic gzip decompression enabled.
    pub fn new_with_gzip(port: u16) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .gzip(true)
            .build()
            .expect("failed to construct reqwest client");

        Self {
            base_url: format!("http://127.0.0.1:{port}"),
            client,
        }
    }

    /// Returns the full URL for the given route path.
    pub fn url(&self, path: &str) -> String {
        let trimmed = path.trim_start_matches('/');
        format!("{}/{}", self.base_url, trimmed)
    }

    /// Sends a GET request to the given path.
    pub fn get(&self, path: &str) -> Result<Response, reqwest::Error> {
        self.client.get(self.url(path)).send()
    }

    /// Sends a GET request with a custom header.
    pub fn get_with_header(
        &self,
        path: &str,
        name: &str,
        value: &str,
    ) -> Result<Response, reqwest::Error> {
        self.client.get(self.url(path)).header(name, value).send()
    }

    /// Sends a GET request and deserializes the JSON response body.
    pub fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
    ) -> Result<T, reqwest::Error> {
        self.client.get(self.url(path)).send()?.json()
    }

    /// Sends a POST request to the given path.
    pub fn post(&self, path: &str) -> Result<Response, reqwest::Error> {
        self.client.post(self.url(path)).send()
    }

    /// Sends a request with an arbitrary HTTP method.
    pub fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client.request(method, self.url(path))
    }
}

/// A parsed Server-Sent Event frame.
#[derive(Debug, Clone)]
pub struct SseEvent {
    pub event: Option<String>,
    pub data: Option<String>,
    pub is_ping: bool,
}

/// Stream receiver connecting to `/api/events` Server-Sent Events endpoint.
pub struct TarkikSseStream {
    receiver: Receiver<SseEvent>,
    shutdown: Arc<AtomicBool>,
    #[allow(dead_code)]
    thread_handle: Option<JoinHandle<()>>,
}

impl TarkikSseStream {
    /// Connects to `http://127.0.0.1:<port>/api/events` and begins parsing SSE frames.
    pub fn connect(port: u16) -> Result<Self, String> {
        let (tx, rx) = channel();
        let shutdown = Arc::new(AtomicBool::new(false));
        let shutdown_clone = Arc::clone(&shutdown);

        let url = format!("http://127.0.0.1:{port}/api/events");
        let client = Client::builder()
            .timeout(None) // persistent stream
            .build()
            .map_err(|e| e.to_string())?;

        let handle = thread::Builder::new()
            .name("sse-test-consumer".to_string())
            .spawn(move || {
                let resp = match client.get(&url).send() {
                    Ok(r) => r,
                    Err(_) => return,
                };

                let mut reader = std::io::BufReader::new(resp);
                let mut current_event: Option<String> = None;
                let mut current_data: Option<String> = None;
                let mut is_ping = false;

                let mut line = String::new();
                while !shutdown_clone.load(Ordering::Relaxed) {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) => break, // EOF
                        Ok(_) => {
                            let trimmed = line.trim();
                            if trimmed.starts_with(": ping") {
                                is_ping = true;
                            } else if let Some(ev) = trimmed.strip_prefix("event:") {
                                current_event = Some(ev.trim().to_string());
                            } else if let Some(dt) = trimmed.strip_prefix("data:") {
                                current_data = Some(dt.trim().to_string());
                            } else if trimmed.is_empty() {
                                // Empty line dispatches the frame if we collected anything
                                if current_event.is_some() || current_data.is_some() || is_ping {
                                    let sse = SseEvent {
                                        event: current_event.take(),
                                        data: current_data.take(),
                                        is_ping,
                                    };
                                    is_ping = false;
                                    if tx.send(sse).is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|e| e.to_string())?;

        Ok(Self {
            receiver: rx,
            shutdown,
            thread_handle: Some(handle),
        })
    }

    /// Receives the next SSE event with a timeout.
    pub fn recv_event(&self, timeout: Duration) -> Result<SseEvent, String> {
        self.receiver
            .recv_timeout(timeout)
            .map_err(|e| format!("Timeout waiting for SSE event: {e}"))
    }

    /// Awaits an event with the given `event` name (e.g. `"ready"`, `"update"`) within `timeout`.
    pub fn expect_event(
        &self,
        expected_event: &str,
        timeout: Duration,
    ) -> Result<serde_json::Value, String> {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            let remaining = timeout.saturating_sub(start.elapsed());
            match self.receiver.recv_timeout(remaining) {
                Ok(ev) => {
                    if ev.event.as_deref() == Some(expected_event) {
                        if let Some(data_str) = ev.data {
                            let json_val: serde_json::Value = serde_json::from_str(&data_str)
                                .map_err(|e| {
                                    format!("Invalid JSON in SSE data {:?}: {e}", data_str)
                                })?;
                            return Ok(json_val);
                        }
                        return Ok(serde_json::json!({}));
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("SSE channel disconnected".to_string())
                }
            }
        }
        Err(format!("Timed out waiting for event '{expected_event}'"))
    }

    /// Awaits a keepalive `: ping` comment within `timeout`.
    pub fn expect_ping(&self, timeout: Duration) -> Result<(), String> {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            let remaining = timeout.saturating_sub(start.elapsed());
            match self.receiver.recv_timeout(remaining) {
                Ok(ev) => {
                    if ev.is_ping {
                        return Ok(());
                    }
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    return Err("SSE channel disconnected".to_string())
                }
            }
        }
        Err("Timed out waiting for SSE ping keepalive".to_string())
    }
}

impl Drop for TarkikSseStream {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}
