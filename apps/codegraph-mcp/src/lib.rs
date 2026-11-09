//! # CodeGraph MCP
//!
//! Model Context Protocol (MCP) server for CodeGraph Engine.
//! Exposes Level 1 through Level 5 progressive context representations, call graph traversals,
//! symbol searches, and source code evidence to AI pair-programming assistants.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod protocol;
pub mod query_engine;
pub mod server;
pub mod state;
pub mod tools;
pub mod types;

pub use protocol::{JsonRpcError, JsonRpcRequest, JsonRpcResponse};
pub use query_engine::SearchPredicate;
pub use server::McpServer;
pub use state::McpState;
pub use tools::{call_tool, list_tools};
pub use types::{CallToolResult, ToolDefinition};

