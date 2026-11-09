//! MCP Server dispatch engine handling JSON-RPC 2.0 requests over stdio or memory streams.

use std::io::{BufRead, Write};
use std::sync::Arc;
use serde_json::{json, Value};
use tracing::{debug, info};

use crate::protocol::{error_codes, JsonRpcError, JsonRpcRequest, JsonRpcResponse};
use crate::state::McpState;
use crate::tools::{call_tool, list_tools};
use crate::types::{InitializeResult, ServerCapabilities, ServerInfo, ToolsCapability, ToolsListResult};

/// JSON-RPC Model Context Protocol server.
pub struct McpServer {
    state: Arc<McpState>,
}

impl McpServer {
    /// Creates a new `McpServer` wrapping the initialized analysis state.
    pub fn new(state: Arc<McpState>) -> Self {
        Self { state }
    }

    /// Handles a single JSON-RPC line, returning the serialized response if applicable.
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

    /// Dispatches a method by name.
    fn dispatch_method(
        &self,
        method: &str,
        params: Option<&Value>,
    ) -> Result<Option<Value>, JsonRpcError> {
        debug!("Dispatching MCP method: {}", method);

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
                        name: "codegraph-mcp".to_string(),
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

            "ping" => Ok(Some(json!({}))),

            "tools/list" => {
                let tools_list = ToolsListResult {
                    tools: list_tools(),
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
                    JsonRpcError::new(error_codes::INVALID_PARAMS, "Missing 'name' field in tools/call")
                })?;

                let args = p.get("arguments").cloned().unwrap_or(json!({}));

                let tool_result = call_tool(&self.state, name, &args).map_err(|e| {
                    JsonRpcError::new(error_codes::INTERNAL_ERROR, format!("Tool execution failed: {e}"))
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

    /// Runs the stdio loop, processing line-delimited JSON-RPC from input and emitting to output.
    pub fn run<R: BufRead, W: Write>(&self, mut reader: R, mut writer: W) -> std::io::Result<()> {
        let mut line_buf = String::new();

        while reader.read_line(&mut line_buf)? > 0 {
            if let Some(resp_str) = self.handle_line(&line_buf) {
                writer.write_all(resp_str.as_bytes())?;
                writer.write_all(b"\n")?;
                writer.flush()?;
            }
            line_buf.clear();
        }

        Ok(())
    }
}
