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
    /// Whether the tool execution resulted in an error.
    #[serde(rename = "isError", skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
}

impl CallToolResult {
    /// Creates a successful tool result with high-performance compact JSON text content.
    pub fn json<T: Serialize>(data: &T) -> Result<Self, serde_json::Error> {
        let text = serde_json::to_string(data)?;
        Ok(Self {
            content: vec![ContentItem::Text { text }],
            is_error: None,
        })
    }

    /// Creates an error tool result with an explanatory message.
    pub fn error(message: impl Into<String>) -> Self {
        Self {
            content: vec![ContentItem::Text {
                text: message.into(),
            }],
            is_error: Some(true),
        }
    }
}
