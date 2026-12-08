//! # Tarkik MCP
//!
//! Model Context Protocol (MCP) server for Tarkik Engine.
//! Exposes Level 1 through Level 5 progressive context representations, call graph traversals,
//! symbol searches, and source code evidence to AI pair-programming assistants.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod control_plane;
pub mod protocol;
pub mod query_engine;
pub mod security;
pub mod server;
pub mod state;
pub mod tools;
pub mod types;

pub use protocol::{JsonRpcError, JsonRpcRequest, JsonRpcResponse};
pub use query_engine::SearchPredicate;
pub use server::McpServer;
pub use state::McpState;
pub use tools::{
    call_tool, list_tools, list_tools_with_options, list_tools_with_toolset, manifest_hash,
    manifest_hash_for_toolset,
};
pub use types::{CallToolResult, McpToolset, ToolAnnotations, ToolDefinition};
