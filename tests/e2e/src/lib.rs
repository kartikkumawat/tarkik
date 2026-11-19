//! Tarkik E2E Test Suite Library Harness
//!
//! Provides fixture sandboxes, CLI runners, MCP stdio clients, and HTTP/SSE clients
//! for opaque-box testing of the Tarkik Engine.

pub mod cli_client;
pub mod fixtures;
pub mod http_client;
pub mod mcp_client;

pub use cli_client::{find_binary, CliOutput, TarkikCliRunner};
pub use fixtures::FixtureRepo;
pub use http_client::{SseEvent, TarkikHttpClient, TarkikSseStream};
pub use mcp_client::TarkikMcpClient;
