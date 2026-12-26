//! Model Context Protocol (MCP) data models and schema contracts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Server information returned during MCP handshake.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerInfo {
    /// Server name identifier.
    pub name: String,
    /// Semantic version string.
    pub version: String,
}

/// Tools capability declaration.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolsCapability {
    /// Whether list changes are dynamically signaled.
    #[serde(rename = "listChanged", default)]
    pub list_changed: bool,
}

/// MCP server capabilities announced to the client.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ServerCapabilities {
    /// Available tools capability.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<ToolsCapability>,
}

/// Response payload for MCP `initialize` request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitializeResult {
    /// Negotiated protocol version.
    #[serde(rename = "protocolVersion")]
    pub protocol_version: String,
    /// Capabilities supported by this server.
    pub capabilities: ServerCapabilities,
    /// Detailed server identification.
    #[serde(rename = "serverInfo")]
    pub server_info: ServerInfo,
}

/// Optional MCP tool behavior hints (RFC / MCP 2024-11-05 annotations).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAnnotations {
    /// Whether the tool strictly performs read-only operations with no side effects.
    #[serde(rename = "readOnlyHint", skip_serializing_if = "Option::is_none")]
    pub read_only_hint: Option<bool>,
    /// Whether the tool may perform destructive modifications.
    #[serde(rename = "destructiveHint", skip_serializing_if = "Option::is_none")]
    pub destructive_hint: Option<bool>,
    /// Whether repeated identical calls have the same effect.
    #[serde(rename = "idempotentHint", skip_serializing_if = "Option::is_none")]
    pub idempotent_hint: Option<bool>,
}

/// Active MCP toolset surface selected by `--toolset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpToolset {
    /// Legacy 13/14 granular tools (default in `v0.3`).
    #[default]
    Legacy,
    /// Compact 3-tool surface (`tarkik_explore`, `tarkik_expand`, `tarkik_verify`, plus `tarkik_edit` when writes are allowed).
    Compact,
}

/// Definition of an available MCP tool.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    /// Unique name of the tool.
    pub name: String,
    /// Detailed markdown description of the tool's behavior.
    pub description: String,
    /// JSON Schema defining valid input parameters.
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
    /// Optional MCP behavioral annotations (`readOnlyHint`, `destructiveHint`, `idempotentHint`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub annotations: Option<ToolAnnotations>,
}

/// List of available tools returned for `tools/list`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolsListResult {
    /// Array of tool definitions.
    pub tools: Vec<ToolDefinition>,
}

/// Individual content block in an MCP tool response.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ContentItem {
    /// Text or markdown content.
    #[serde(rename = "text")]
    Text {
        /// Textual payload.
        text: String,
    },
}

/// Result returned following a `tools/call` invocation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallToolResult {
    /// Output content items.
    pub content: Vec<ContentItem>,
    /// Typed JSON payload matching the tool output for structured MCP clients.
    #[serde(rename = "structuredContent", skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    /// Whether the tool execution resulted in an error.
    #[serde(rename = "isError", skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl CallToolResult {
    /// Creates a successful tool result with both compact JSON text content and `structuredContent`.
    pub fn json<T: Serialize>(data: &T) -> Result<Self, serde_json::Error> {
        let structured = serde_json::to_value(data)?;
        let text = serde_json::to_string(&structured)?;
        Ok(Self {
            content: vec![ContentItem::Text { text }],
            structured_content: Some(structured),
            is_error: None,
        })
    }

    /// Creates an error tool result with an explanatory message.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ContentItem::Text {
                text: message.into(),
            }],
            structured_content: None,
            is_error: Some(true),
        }
    }

    /// Creates an error tool result with structured recovery guidance while preserving
    /// `isError: true` and `content[0].text` for backwards-compatible MCP clients.
    pub fn error_with_guidance(
        message: impl Into<String>,
        recoverable: bool,
        suggested_fix: Option<&str>,
        retry_after_ms: Option<u64>,
    ) -> Self {
        let msg = message.into();
        let structured = serde_json::json!({
            "error": msg,
            "recoverable": recoverable,
            "suggested_fix": suggested_fix,
            "retry_after_ms": retry_after_ms,
        });
        Self {
            content: vec![ContentItem::Text { text: msg }],
            structured_content: Some(structured),
            is_error: Some(true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_call_tool_result_structured_content_types_and_backwards_compat() {
        let payload = json!({
            "nested": { "flag": true, "empty": null },
            "items": [1, 2.5, "three", false, null],
            "label": "tarkik",
            "count": 42,
            "ratio": 0.75,
            "enabled": true,
            "missing": null
        });

        let result = CallToolResult::json(&payload).expect("serialize CallToolResult");
        let serialized = serde_json::to_value(&result).expect("to_value");

        // structuredContent is the original typed JSON value, never a JSON string
        assert_eq!(serialized["structuredContent"], payload);
        assert!(serialized["structuredContent"].is_object());
        assert!(serialized["structuredContent"]["nested"].is_object());
        assert!(serialized["structuredContent"]["items"].is_array());
        assert!(serialized["structuredContent"]["label"].is_string());
        assert!(serialized["structuredContent"]["count"].is_number());
        assert!(serialized["structuredContent"]["ratio"].is_number());
        assert!(serialized["structuredContent"]["enabled"].is_boolean());
        assert!(serialized["structuredContent"]["missing"].is_null());

        // Backwards-compatible content[0].text contains equivalent JSON string
        let text = serialized["content"][0]["text"]
            .as_str()
            .expect("content[0].text must be string");
        let reparsed: Value = serde_json::from_str(text).expect("valid JSON text");
        assert_eq!(reparsed, payload);
        assert!(serialized.get("isError").is_none());

        // Scalar and null values
        for scalar in [
            json!("hello"),
            json!(123),
            json!(1.25),
            json!(false),
            json!(null),
            json!([1, "two", null]),
        ] {
            let res = CallToolResult::json(&scalar).expect("serialize scalar");
            let val = serde_json::to_value(&res).expect("to_value scalar");
            assert_eq!(val["structuredContent"], scalar);
            let txt = val["content"][0]["text"].as_str().expect("text");
            assert_eq!(serde_json::from_str::<Value>(txt).unwrap(), scalar);
        }

        // Error result omits structuredContent and sets isError: true
        let err = CallToolResult::error("boom");
        let err_val = serde_json::to_value(&err).expect("to_value error");
        assert_eq!(err_val["isError"], true);
        assert!(err_val.get("structuredContent").is_none());
        assert_eq!(err_val["content"][0]["text"], "boom");

        // Guided error preserves isError: true and content[0].text with structured recovery hints
        let guided = CallToolResult::error_with_guidance(
            "lock busy",
            true,
            Some("Retry after a short delay"),
            Some(100),
        );
        let gval = serde_json::to_value(&guided).expect("to_value guided");
        assert_eq!(gval["isError"], true);
        assert_eq!(gval["content"][0]["text"], "lock busy");
        assert_eq!(gval["structuredContent"]["error"], "lock busy");
        assert_eq!(gval["structuredContent"]["recoverable"], true);
        assert_eq!(
            gval["structuredContent"]["suggested_fix"],
            "Retry after a short delay"
        );
        assert_eq!(gval["structuredContent"]["retry_after_ms"], 100);
    }
}
