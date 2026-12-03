#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Explorer
//!
//! Pure-Rust real-time web application engine & HTTP/SSE server for exploring Python and Rust
//! repositories from a chosen `--root-file` or entrypoint in an interactive zoomable browser UI.
//!
//! Surfaces:
//! - GitHub-Workflow-style layered execution DAG from root file -> functions -> SQL/ORM schemas
//! - Declared parameter defaults & exact call-site passed arguments (incoming and outgoing)
//! - Intra-function control-flow conditions, loops, try/except, and return/error paths
//! - SQLAlchemy, Django ORM, Pydantic, SQL DDL, and Rust database query-to-schema expectations
//! - Live filesystem watching (`notify`) pushing incremental SSE updates cleanly to the browser

/// Repository indexer, incremental updater, workflow DAG builder, and detail projector.
pub mod engine;
/// Domain error types.
pub mod error;
/// Formatted GitHub-Flavored Markdown technical documentation exporter.
pub mod markdown;
/// JSON API DTO definitions.
pub mod models;
/// Loopback HTTP/1.1 + SSE server and background filesystem watcher.
pub mod server;

pub use engine::{ExplorerEngine, ExplorerStorageMode};
pub use error::{ExplorerError, ExplorerResult};
pub use models::{
    CallSiteDto, CriticalPathAnalysis, CriticalPathStep, DbOperationDto, EntrySymbolHint,
    EntrypointSummary, ImpactPreviewDto, LanguageStat, OverviewResponse, RootCandidate,
    SccAnalysisResponse, SccClusterDto, SchemaUserRef, SchemaWithUsersDto, SchemasResponse,
    SearchHitDto, SymbolDetailResponse, ValidatorDocDto, WorkflowEdgeDto, WorkflowGraphResponse,
    WorkflowNodeDto,
};
pub use server::ExplorerServer;
