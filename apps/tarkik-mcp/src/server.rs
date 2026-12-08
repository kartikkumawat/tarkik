//! MCP Server dispatch engine handling JSON-RPC 2.0 requests over stdio or memory streams.

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::Arc;
#[cfg(feature = "async-server")]
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(feature = "async-server")]
use tokio_util::sync::CancellationToken;
use tracing::{debug, info};

use crate::protocol::{error_codes, JsonRpcError, JsonRpcRequest, JsonRpcResponse};
use crate::state::McpState;
use crate::tools::call_tool;
use crate::types::{
    InitializeResult, ServerCapabilities, ServerInfo, ToolsCapability, ToolsListResult,
};

/// JSON-RPC Model Context Protocol server.
pub struct McpServer {
    state: Arc<McpState>,
}

impl McpServer {
    /// Creates a new `McpServer` wrapping the initialized analysis state.
    pub fn new(state: Arc<McpState>) -> Self {
        Self { state }
    }

    /// Handles a single JSON-RPC line synchronously, returning the serialized response if applicable.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let request: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(e) => {
                let err_resp = JsonRpcResponse::error(
                    Value::Null,
                    JsonRpcError::new(error_codes::PARSE_ERROR, format!("Parse error: {e}")),
                );
                return serde_json::to_string(&err_resp).ok();
            }
        };

        // If request has no id, it's a notification: do not send a response
        let is_notification = request.id.is_none();
        let id = request.id.clone().unwrap_or(Value::Null);

        let response = match self.dispatch_method(&request.method, request.params.as_ref()) {
            Ok(Some(result)) => {
                if is_notification {
                    None
                } else {
                    Some(JsonRpcResponse::success(id, result))
                }
            }
            Ok(None) => None,
            Err(err) => {
                if is_notification {
                    None
                } else {
                    Some(JsonRpcResponse::error(id, err))
                }
            }
        };

        response.and_then(|r| serde_json::to_string(&r).ok())
    }

    /// Handles a single JSON-RPC line asynchronously, offloading heavy CPU operations.
    #[cfg(feature = "async-server")]
    pub async fn handle_line_async(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return None;
        }

        let request: JsonRpcRequest = match serde_json::from_str(trimmed) {
            Ok(req) => req,
            Err(e) => {
                let err_resp = JsonRpcResponse::error(
                    Value::Null,
                    JsonRpcError::new(error_codes::PARSE_ERROR, format!("Parse error: {e}")),
                );
                return serde_json::to_string(&err_resp).ok();
            }
        };

        let is_notification = request.id.is_none();
        let id = request.id.clone().unwrap_or(Value::Null);

        let response = match self
            .dispatch_method_async(&request.method, request.params.as_ref())
            .await
        {
            Ok(Some(result)) => {
                if is_notification {
                    None
                } else {
                    Some(JsonRpcResponse::success(id, result))
                }
            }
            Ok(None) => None,
            Err(err) => {
                if is_notification {
                    None
                } else {
                    Some(JsonRpcResponse::error(id, err))
                }
            }
        };

        response.and_then(|r| serde_json::to_string(&r).ok())
    }

    /// Dispatches a method by name synchronously.
    fn dispatch_method(
        &self,
        method: &str,
        params: Option<&Value>,
    ) -> Result<Option<Value>, JsonRpcError> {
        match method {
            "initialize" => {
                let init_result = InitializeResult {
                    protocol_version: "2024-11-05".to_string(),
                    capabilities: ServerCapabilities {
                        tools: Some(ToolsCapability {
                            list_changed: false,
                        }),
                    },
                    server_info: ServerInfo {
                        name: "tarkik-mcp".to_string(),
                        version: env!("CARGO_PKG_VERSION").to_string(),
                    },
                };
                let val = serde_json::to_value(init_result)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            "notifications/initialized" | "initialized" => {
                info!("MCP client initialized session.");
                Ok(None)
            }

            "$/cancelRequest" => {
                debug!("Received cancellation notification $/cancelRequest");
                Ok(None)
            }

            "ping" => Ok(Some(json!({}))),

            "tools/list" => {
                let tools_list = ToolsListResult {
                    tools: crate::tools::list_tools_with_toolset(
                        self.state.allow_writes,
                        self.state.toolset,
                    ),
                };
                let val = serde_json::to_value(tools_list)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            "tools/call" => {
                let p = params.ok_or_else(|| {
                    JsonRpcError::new(error_codes::INVALID_PARAMS, "Missing 'params' in tool call")
                })?;

                let name = p.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
                    JsonRpcError::new(
                        error_codes::INVALID_PARAMS,
                        "Missing 'name' field in tools/call",
                    )
                })?;

                let args = p.get("arguments").cloned().unwrap_or(json!({}));

                let tool_result = call_tool(&self.state, name, &args).map_err(|e| {
                    JsonRpcError::new(
                        error_codes::INTERNAL_ERROR,
                        format!("Tool execution failed: {e}"),
                    )
                })?;

                let val = serde_json::to_value(tool_result)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            other => Err(JsonRpcError::new(
                error_codes::METHOD_NOT_FOUND,
                format!("Method '{other}' not found"),
            )),
        }
    }

    /// Dispatches a method by name asynchronously, offloading heavy CPU tool calls to `spawn_blocking`.
    #[cfg(feature = "async-server")]
    async fn dispatch_method_async(
        &self,
        method: &str,
        params: Option<&Value>,
    ) -> Result<Option<Value>, JsonRpcError> {
        match method {
            "initialize" => {
                let init_result = InitializeResult {
                    protocol_version: "2024-11-05".to_string(),
                    capabilities: ServerCapabilities {
                        tools: Some(ToolsCapability {
                            list_changed: false,
                        }),
                    },
                    server_info: ServerInfo {
                        name: "tarkik-mcp".to_string(),
                        version: env!("CARGO_PKG_VERSION").to_string(),
                    },
                };
                let val = serde_json::to_value(init_result)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            "notifications/initialized" | "initialized" => {
                info!("MCP client initialized session.");
                Ok(None)
            }

            "$/cancelRequest" => {
                debug!("Received cancellation notification $/cancelRequest");
                Ok(None)
            }

            "ping" => Ok(Some(json!({}))),

            "tools/list" => {
                let tools_list = ToolsListResult {
                    tools: crate::tools::list_tools_with_toolset(
                        self.state.allow_writes,
                        self.state.toolset,
                    ),
                };
                let val = serde_json::to_value(tools_list)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            "tools/call" => {
                let p = params.ok_or_else(|| {
                    JsonRpcError::new(error_codes::INVALID_PARAMS, "Missing 'params' in tool call")
                })?;

                let name = p.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
                    JsonRpcError::new(
                        error_codes::INVALID_PARAMS,
                        "Missing 'name' field in tools/call",
                    )
                })?;

                let args = p.get("arguments").cloned().unwrap_or(json!({}));

                let state = Arc::clone(&self.state);
                let name_owned = name.to_string();

                let join_res =
                    tokio::task::spawn_blocking(move || call_tool(&state, &name_owned, &args))
                        .await;

                let tool_result = match join_res {
                    Ok(Ok(res)) => res,
                    Ok(Err(e)) => {
                        return Err(JsonRpcError::new(
                            error_codes::INTERNAL_ERROR,
                            format!("Tool execution failed: {e}"),
                        ));
                    }
                    Err(e) => {
                        return Err(JsonRpcError::new(
                            error_codes::INTERNAL_ERROR,
                            format!("Tool task failed to execute: {e}"),
                        ));
                    }
                };

                let val = serde_json::to_value(tool_result)
                    .map_err(|e| JsonRpcError::new(error_codes::INTERNAL_ERROR, e.to_string()))?;
                Ok(Some(val))
            }

            other => Err(JsonRpcError::new(
                error_codes::METHOD_NOT_FOUND,
                format!("Method '{other}' not found"),
            )),
        }
    }

    /// Runs the stdio loop synchronously, processing line-delimited JSON-RPC from input and emitting to output.
    pub fn run<R: BufRead, W: Write>(&self, mut reader: R, mut writer: W) -> std::io::Result<()> {
        let mut line_buf = String::with_capacity(4096);

        loop {
            line_buf.clear();
            match reader.read_line(&mut line_buf) {
                Ok(0) => {
                    debug!("MCP server reached EOF on input stream. Shutting down cleanly.");
                    break;
                }
                Ok(_) => {
                    if let Some(resp_str) = self.handle_line(&line_buf) {
                        if let Err(e) = writer
                            .write_all(resp_str.as_bytes())
                            .and_then(|_| writer.write_all(b"\n"))
                            .and_then(|_| writer.flush())
                        {
                            match e.kind() {
                                std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::ConnectionReset => {
                                    debug!("MCP client closed connection (broken pipe / connection reset). Terminating server loop.");
                                    break;
                                }
                                _ => return Err(e),
                            }
                        }
                    }
                }
                Err(e) => match e.kind() {
                    std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
                        debug!("MCP input stream closed unexpectedly. Terminating server loop.");
                        break;
                    }
                    _ => return Err(e),
                },
            }
        }

        Ok(())
    }

    /// Runs the synchronous stdio loop over standard input and standard output.
    pub fn run_stdio(&self) -> std::io::Result<()> {
        let stdin = std::io::BufReader::with_capacity(65536, std::io::stdin().lock());
        let stdout = std::io::BufWriter::with_capacity(65536, std::io::stdout().lock());
        self.run(stdin, stdout)
    }

    /// Runs the non-blocking async stdio loop with cooperative cancellation.
    #[cfg(feature = "async-server")]
    pub async fn run_async<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin>(
        &self,
        mut reader: R,
        mut writer: W,
        shutdown: CancellationToken,
    ) -> std::io::Result<()> {
        let mut line_buf = String::with_capacity(4096);

        loop {
            line_buf.clear();
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    debug!("MCP server loop cancelled via CancellationToken.");
                    break;
                }
                read_res = reader.read_line(&mut line_buf) => {
                    match read_res {
                        Ok(0) => {
                            debug!("MCP server reached EOF on input stream. Shutting down cleanly.");
                            break;
                        }
                        Ok(_) => {
                            if let Some(resp_str) = self.handle_line_async(&line_buf).await {
                                if let Err(e) = writer.write_all(resp_str.as_bytes()).await {
                                    match e.kind() {
                                        std::io::ErrorKind::BrokenPipe
                                        | std::io::ErrorKind::ConnectionReset => {
                                            debug!("MCP client closed connection. Terminating.");
                                            break;
                                        }
                                        _ => return Err(e),
                                    }
                                }
                                if let Err(e) = writer.write_all(b"\n").await {
                                    match e.kind() {
                                        std::io::ErrorKind::BrokenPipe
                                        | std::io::ErrorKind::ConnectionReset => break,
                                        _ => return Err(e),
                                    }
                                }
                                if let Err(e) = writer.flush().await {
                                    match e.kind() {
                                        std::io::ErrorKind::BrokenPipe
                                        | std::io::ErrorKind::ConnectionReset => break,
                                        _ => return Err(e),
                                    }
                                }
                            }
                        }
                        Err(e) => match e.kind() {
                            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset => {
                                debug!("MCP input stream closed unexpectedly. Terminating server loop.");
                                break;
                            }
                            _ => return Err(e),
                        },
                    }
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_mcp_server_sync_run_and_tools() {
        let tmp = tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::write(
            root.join("example.py"),
            "def calculate(x: int) -> int:\n    return x * 2\n",
        )
        .expect("write python file");

        let state = McpState::initialize(root, None).expect("mcp state init");
        let server = McpServer::new(Arc::new(state));

        let input_data = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test-client","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search_symbols","arguments":{"query":"calculate"}}}"#,
            "\n",
        );
        let reader = std::io::BufReader::new(input_data.as_bytes());
        let mut output_data = Vec::new();

        server
            .run(reader, &mut output_data)
            .expect("sync run success");

        let out_str = String::from_utf8_lossy(&output_data);
        assert!(out_str.contains("\"name\":\"tarkik-mcp\""));
        assert!(out_str.contains("\"id\":2"));
        assert!(out_str.contains("\"result\":{}"));
        assert!(out_str.contains("\"id\":3"));
        assert!(out_str.contains("calculate"));
    }

    #[cfg(feature = "async-server")]
    #[tokio::test]
    async fn test_mcp_server_async_lifecycle_and_tools() {
        let tmp = tempdir().expect("tempdir");
        let root = tmp.path();
        std::fs::write(
            root.join("example.py"),
            "def calculate(x: int) -> int:\n    return x * 2\n",
        )
        .expect("write python file");

        let state = McpState::initialize(root, None).expect("mcp state init");
        let server = McpServer::new(Arc::new(state));

        // 1. Initialize
        let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test-client","version":"1.0"}}}"#;
        let init_resp = server.handle_line_async(init_req).await.expect("response");
        assert!(init_resp.contains("\"name\":\"tarkik-mcp\""));

        // 2. Ping
        let ping_req = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let ping_resp = server.handle_line_async(ping_req).await.expect("response");
        assert!(ping_resp.contains("\"result\":{}"));

        // 3. Tools list
        let list_req = r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#;
        let list_resp = server.handle_line_async(list_req).await.expect("response");
        assert!(list_resp.contains("search_symbols"));
        assert!(list_resp.contains("analyze_change_impact"));

        // 4. Async tool call (offloaded to spawn_blocking)
        let tool_req = r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_symbols","arguments":{"query":"calculate"}}}"#;
        let tool_resp = server.handle_line_async(tool_req).await.expect("response");
        assert!(!tool_resp.contains("\"isError\":true"));
        assert!(tool_resp.contains("calculate"));

        // 5. Test run_async EOF handling
        let shutdown = CancellationToken::new();
        let input_data = b"{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"ping\"}\n";
        let reader = tokio::io::BufReader::new(&input_data[..]);
        let mut output_data = Vec::new();

        server
            .run_async(reader, &mut output_data, shutdown.clone())
            .await
            .expect("run_async success");

        let out_str = String::from_utf8_lossy(&output_data);
        assert!(out_str.contains("\"id\":5"));
        assert!(out_str.contains("\"result\":{}"));

        // 6. Test run_async cooperative cancellation while input stream stays open
        let (mut client_write, server_read) = tokio::io::duplex(4096);
        let (server_write, mut client_read) = tokio::io::duplex(4096);
        let cancel_token = CancellationToken::new();
        let cancel_clone = cancel_token.clone();

        let srv = Arc::new(server);
        let srv_task = Arc::clone(&srv);
        let loop_handle = tokio::spawn(async move {
            let reader = tokio::io::BufReader::new(server_read);
            srv_task.run_async(reader, server_write, cancel_clone).await
        });

        client_write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"ping\"}\n")
            .await
            .expect("write ping");
        let mut resp_line = String::new();
        let mut client_buf_read = tokio::io::BufReader::new(&mut client_read);
        client_buf_read
            .read_line(&mut resp_line)
            .await
            .expect("read ping response");
        assert!(resp_line.contains("\"id\":6"));

        // Keep client_write open and trigger cancellation
        cancel_token.cancel();
        let join_res = tokio::time::timeout(std::time::Duration::from_secs(2), loop_handle)
            .await
            .expect("run_async did not exit within 2s after cancellation")
            .expect("server task join");
        join_res.expect("run_async exited cleanly");
    }
}
