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
use crate::tools::{call_tool, is_known_tool};
use crate::types::{
    CallToolResult, InitializeResult, ServerCapabilities, ServerInfo, ToolsCapability,
    ToolsListResult,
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

    /// Parses and validates a JSON-RPC 2.0 request line.
    ///
    /// Returns:
    /// - `Ok(Some(req))` for a valid request/notification.
    /// - `Ok(None)` for an empty/whitespace-only line.
    /// - `Err(serialized_error_response)` for `-32700` (parse error) or `-32600` (invalid request).
    fn parse_request_line(trimmed: &str) -> Result<Option<JsonRpcRequest>, String> {
        if trimmed.is_empty() {
            return Ok(None);
        }

        let raw: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = JsonRpcResponse::error(
                    Value::Null,
                    JsonRpcError::new(error_codes::PARSE_ERROR, format!("Parse error: {e}")),
                );
                return Err(serde_json::to_string(&err_resp).unwrap_or_default());
            }
        };

        let fallback_id = raw
            .as_object()
            .and_then(|o| o.get("id"))
            .cloned()
            .unwrap_or(Value::Null);

        let request: JsonRpcRequest = match serde_json::from_value(raw) {
            Ok(req) => req,
            Err(e) => {
                let err_resp = JsonRpcResponse::error(
                    fallback_id,
                    JsonRpcError::new(
                        error_codes::INVALID_REQUEST,
                        format!("Invalid Request: {e}"),
                    ),
                );
                return Err(serde_json::to_string(&err_resp).unwrap_or_default());
            }
        };

        if request.jsonrpc != "2.0" {
            let err_resp = JsonRpcResponse::error(
                fallback_id,
                JsonRpcError::new(
                    error_codes::INVALID_REQUEST,
                    format!(
                        "Invalid Request: expected jsonrpc version '2.0', got '{}'",
                        request.jsonrpc
                    ),
                ),
            );
            return Err(serde_json::to_string(&err_resp).unwrap_or_default());
        }

        Ok(Some(request))
    }

    /// Extracts and validates the `tools/call` envelope (`params`, `name`, `arguments`).
    ///
    /// Returns `-32602` (`INVALID_PARAMS`) for malformed structure or unknown tool names.
    fn parse_tools_call_params<'a>(
        &self,
        params: Option<&'a Value>,
    ) -> Result<(&'a str, Value), JsonRpcError> {
        let p = params.and_then(Value::as_object).ok_or_else(|| {
            JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                "Missing or invalid 'params' object in tools/call",
            )
        })?;

        let name = p
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "Missing or invalid 'name' field in tools/call",
                )
            })?;

        let args = match p.get("arguments") {
            None => json!({}),
            Some(v) if v.is_object() => v.clone(),
            Some(_) => {
                return Err(JsonRpcError::new(
                    error_codes::INVALID_PARAMS,
                    "Invalid 'arguments' field in tools/call: expected JSON object",
                ));
            }
        };

        if !is_known_tool(name, self.state.allow_writes, self.state.toolset) {
            return Err(JsonRpcError::new(
                error_codes::INVALID_PARAMS,
                format!("Unknown tool: '{name}'"),
            ));
        }

        Ok((name, args))
    }

    /// Handles a single JSON-RPC line synchronously, returning the serialized response if applicable.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let trimmed = line.trim();
        let request = match Self::parse_request_line(trimmed) {
            Ok(Some(req)) => req,
            Ok(None) => return None,
            Err(err_json) => return Some(err_json),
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
        let request = match Self::parse_request_line(trimmed) {
            Ok(Some(req)) => req,
            Ok(None) => return None,
            Err(err_json) => return Some(err_json),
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
                let (name, args) = self.parse_tools_call_params(params)?;

                let tool_result = match call_tool(&self.state, name, &args) {
                    Ok(res) => res,
                    Err(e) => CallToolResult::error(format!("Tool execution failed: {e}")),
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
                let (name, args) = self.parse_tools_call_params(params)?;

                let state = Arc::clone(&self.state);
                let name_owned = name.to_string();

                let join_res =
                    tokio::task::spawn_blocking(move || call_tool(&state, &name_owned, &args))
                        .await;

                let tool_result = match join_res {
                    Ok(Ok(res)) => res,
                    Ok(Err(e)) => CallToolResult::error(format!("Tool execution failed: {e}")),
                    Err(e) => CallToolResult::error(format!("Tool task failed to execute: {e}")),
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
        let mut is_first_line = true;

        loop {
            line_buf.clear();
            match reader.read_line(&mut line_buf) {
                Ok(0) => {
                    debug!("MCP server reached EOF on input stream. Shutting down cleanly.");
                    break;
                }
                Ok(_) => {
                    let line_to_handle = if is_first_line {
                        is_first_line = false;
                        line_buf.strip_prefix('\u{feff}').unwrap_or(&line_buf)
                    } else {
                        &line_buf
                    };
                    if let Some(resp_str) = self.handle_line(line_to_handle) {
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
        let mut is_first_line = true;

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
                            let line_to_handle = if is_first_line {
                                is_first_line = false;
                                line_buf.strip_prefix('\u{feff}').unwrap_or(&line_buf)
                            } else {
                                &line_buf
                            };
                            if let Some(resp_str) = self.handle_line_async(line_to_handle).await {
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

    #[test]
    fn test_bom_stream_start_only_and_protocol_errors_sync() {
        let tmp = tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("example.py"), "def foo():\n    return 1\n").unwrap();
        let state = McpState::initialize(tmp.path(), None).expect("mcp state init");
        let server = McpServer::new(Arc::new(state));

        // 1. First request with leading BOM -> succeeds; empty line ignored;
        //    subsequent BOM -> -32700; invalid JSON -> -32700; invalid jsonrpc -> -32600;
        //    unknown method -> -32601; unknown tool -> -32602 preserving id;
        //    tool schema failure -> CallToolResult.isError = true.
        let input_with_bom = concat!(
            "\u{feff}",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            "\n",
            "   \t\n",
            "\u{feff}",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            "{not-valid-json\n",
            r#"{"jsonrpc":"1.0","id":3,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"no/such/method"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"does_not_exist"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"search_symbols","arguments":{"query":""}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"search_symbols","arguments":"bad"}}"#,
            "\n",
        );

        let mut out = Vec::new();
        server
            .run(std::io::BufReader::new(input_with_bom.as_bytes()), &mut out)
            .expect("sync run");
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 8);

        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "tarkik-mcp");

        // Subsequent BOM -> -32700
        assert_eq!(lines[1]["error"]["code"], error_codes::PARSE_ERROR);

        // Invalid JSON -> -32700
        assert_eq!(lines[2]["error"]["code"], error_codes::PARSE_ERROR);

        // Invalid jsonrpc version -> -32600 preserving id
        assert_eq!(lines[3]["id"], 3);
        assert_eq!(lines[3]["error"]["code"], error_codes::INVALID_REQUEST);

        // Unknown method -> -32601 preserving id
        assert_eq!(lines[4]["id"], 4);
        assert_eq!(lines[4]["error"]["code"], error_codes::METHOD_NOT_FOUND);

        // Unknown tool -> -32602 preserving id
        assert_eq!(lines[5]["id"], 5);
        assert_eq!(lines[5]["error"]["code"], error_codes::INVALID_PARAMS);

        // Tool input-schema validation failure -> CallToolResult.isError = true (NOT -32602)
        assert_eq!(lines[6]["id"], 6);
        assert_eq!(lines[6]["result"]["isError"], true);
        assert!(lines[6].get("error").is_none());

        // Malformed tools/call arguments (not an object) -> -32602 preserving id
        assert_eq!(lines[7]["id"], 7);
        assert_eq!(lines[7]["error"]["code"], error_codes::INVALID_PARAMS);

        // 2. First request WITHOUT BOM also succeeds
        let input_no_bom = r#"{"jsonrpc":"2.0","id":10,"method":"initialize","params":{}}"#;
        let mut out2 = Vec::new();
        server
            .run(
                std::io::BufReader::new(format!("{input_no_bom}\n").as_bytes()),
                &mut out2,
            )
            .expect("sync run no bom");
        let resp2: Value = serde_json::from_slice(&out2).unwrap();
        assert_eq!(resp2["id"], 10);
        assert_eq!(resp2["result"]["serverInfo"]["name"], "tarkik-mcp");
    }

    #[cfg(feature = "async-server")]
    #[tokio::test]
    async fn test_bom_stream_start_only_and_protocol_errors_async() {
        let tmp = tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("example.py"), "def foo():\n    return 1\n").unwrap();
        let state = McpState::initialize(tmp.path(), None).expect("mcp state init");
        let server = McpServer::new(Arc::new(state));

        let input_with_bom = concat!(
            "\u{feff}",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            "\n",
            "\n",
            "\u{feff}",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            "{invalid\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"unknown_tool"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"search_symbols","arguments":{"query":""}}}"#,
            "\n",
        );

        let mut out = Vec::new();
        server
            .run_async(
                tokio::io::BufReader::new(input_with_bom.as_bytes()),
                &mut out,
                CancellationToken::new(),
            )
            .await
            .expect("async run");
        let lines: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[0]["result"]["serverInfo"]["name"], "tarkik-mcp");
        assert_eq!(lines[1]["error"]["code"], error_codes::PARSE_ERROR);
        assert_eq!(lines[2]["error"]["code"], error_codes::PARSE_ERROR);
        assert_eq!(lines[3]["id"], 3);
        assert_eq!(lines[3]["error"]["code"], error_codes::INVALID_PARAMS);
        assert_eq!(lines[4]["id"], 4);
        assert_eq!(lines[4]["result"]["isError"], true);
        assert!(lines[4].get("error").is_none());

        // First request without BOM succeeds
        let mut out2 = Vec::new();
        server
            .run_async(
                tokio::io::BufReader::new(
                    &b"{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"initialize\",\"params\":{}}\n"[..],
                ),
                &mut out2,
                CancellationToken::new(),
            )
            .await
            .expect("async run no bom");
        let resp2: Value = serde_json::from_slice(&out2).unwrap();
        assert_eq!(resp2["id"], 11);
        assert_eq!(resp2["result"]["serverInfo"]["name"], "tarkik-mcp");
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
