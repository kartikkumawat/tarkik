//! Serializable data-transfer structures for the Tarkik Browser Workflow Explorer API.

use serde::{Deserialize, Serialize};
use tarkik_core::Confidence;
use tarkik_semantic::{
    ControlFlowBranch, ExpectedFieldShape, ParameterSpec, PassedArgument, RouteBinding,
    SchemaField, SchemaKind,
};

/// Ranked root-file or entrypoint candidate detected automatically in the repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RootCandidate {
    /// Relative path from repository root (forward-slash normalized).
    pub file_path: String,
    /// Detected language (`Python` or `Rust`).
    pub language: String,
    /// Human-readable reason why this file is a likely workflow root.
    pub reason: String,
    /// Ranking priority score (higher = stronger entrypoint signal).
    pub score: u32,
    /// Entrypoint symbols or route bindings discovered inside this file.
    pub entry_symbols: Vec<EntrySymbolHint>,
}

/// Compact summary of a root/entrypoint symbol inside a file.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntrySymbolHint {
    /// Unique `SymbolId` (`0` for virtual module-level script entrypoints).
    pub symbol_id: u64,
    /// Symbol identifier name.
    pub name: String,
    /// Optional HTTP route or CLI command annotation.
    pub route: Option<RouteBinding>,
    /// 1-based line number.
    pub line: u32,
}

/// Repository overview payload served at `GET /api/overview`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OverviewResponse {
    /// Repository directory name or path display label.
    pub repo_name: String,
    /// Current monotonic analysis revision counter.
    pub revision: u64,
    /// Total indexed source files (`.py` / `.rs` / `.sql`).
    pub total_files: usize,
    /// Total source code lines analyzed.
    pub total_lines: usize,
    /// Total declared symbols indexed.
    pub total_symbols: usize,
    /// Total directed call edges resolved.
    pub total_edges: usize,
    /// Total database tables / ORM models / Pydantic schemas discovered.
    pub total_schemas: usize,
    /// Total SQL / ORM queries extracted across functions.
    pub total_db_operations: usize,
    /// Language breakdown (`Python`, `Rust`).
    pub languages: Vec<LanguageStat>,
    /// Currently selected default root file if specified or auto-detected.
    pub active_root_file: Option<String>,
    /// Ranked root entrypoint candidates.
    pub root_candidates: Vec<RootCandidate>,
    /// All indexed Python/Rust source file paths for live root selection.
    pub all_files: Vec<String>,
    /// All detected web routes and CLI command entrypoints across the repository.
    pub entrypoints: Vec<EntrypointSummary>,
}

/// Per-language file & line statistics.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageStat {
    /// Language display name.
    pub language: String,
    /// Number of indexed source files.
    pub files: usize,
    /// Total lines of source code.
    pub lines: usize,
}

/// Route, CLI handler, or `main` entrypoint item for quick jumping.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntrypointSummary {
    /// Symbol identifier (`0` if module top-level guard).
    pub symbol_id: u64,
    /// Function or entrypoint name.
    pub name: String,
    /// Qualified symbol name.
    pub qualified_name: String,
    /// Relative source file path.
    pub file_path: String,
    /// 1-based line number.
    pub line: u32,
    /// Route or CLI decorator/attribute if detected.
    pub route: Option<RouteBinding>,
    /// Kind description (`Main`, `ModuleEntry`, `Route`, `CliCommand`).
    pub entry_kind: String,
}

/// Interactive layered workflow DAG response served at `GET /api/workflow`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowGraphResponse {
    /// Current revision number.
    pub revision: u64,
    /// Graph scope (`"file"` for root-file traced workflow, `"project"` for full-project entrypoints).
    pub scope: String,
    /// Root file used to generate this workflow.
    pub root_file: Option<String>,
    /// Optional explicit root symbol ID when rooted at a single function.
    pub root_symbol_id: Option<u64>,
    /// Maximum depth requested.
    pub max_depth: usize,
    /// Workflow graph nodes (functions, virtual module entrypoints, DB tables, external calls).
    pub nodes: Vec<WorkflowNodeDto>,
    /// Directed edges connecting workflow nodes.
    pub edges: Vec<WorkflowEdgeDto>,
    /// True if more downstream nodes exist beyond `max_depth` or node cap.
    pub truncated: bool,
    /// Warning or informational message (e.g. if chosen root file has no declarations).
    pub notice: Option<String>,
    /// Ordered sequence of node keys along the Dynamic Programming critical execution path.
    #[serde(default)]
    pub critical_path: Vec<String>,
    /// Maximum topological depth of the execution workflow computed via Dynamic Programming.
    #[serde(default)]
    pub max_execution_depth: usize,
    /// Total distinct database operations reachable across the workflow.
    #[serde(default)]
    pub total_reachable_db_ops: usize,
}

/// Visual workflow node representing a function, module entry, DB schema, or unresolved call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowNodeDto {
    /// Stable UI node key (e.g. `"sym:42"`, `"entry:1"`, `"db:3"`, `"ext:requests.post"`).
    pub id: String,
    /// Numeric `SymbolId` when this node corresponds to an indexed symbol.
    pub symbol_id: Option<u64>,
    /// Numeric schema ID when this node represents a DB table / ORM / Pydantic model.
    pub schema_id: Option<u64>,
    /// Node category (`function`, `method`, `module_entry`, `database`, `external`).
    pub node_kind: String,
    /// Primary display label.
    pub label: String,
    /// Secondary subtitle (e.g. qualified name or table name).
    pub qualified_name: String,
    /// Relative source file path.
    pub file_path: String,
    /// 1-based line number (`0` if N/A).
    pub line: u32,
    /// Breadth-first layer column from root (`0` = root).
    pub layer: usize,
    /// True if `async`.
    pub is_async: bool,
    /// True if selected as a root node.
    pub is_entrypoint: bool,
    /// Route or CLI command info if applicable.
    pub route: Option<RouteBinding>,
    /// Declared parameter count.
    pub param_count: usize,
    /// Number of parameters having default values.
    pub default_param_count: usize,
    /// Number of extracted branch/loop/exit conditions.
    pub condition_count: usize,
    /// Pydantic schemas or validator contracts associated with this function's parameters.
    pub input_validators: Vec<String>,
    /// Return type annotation if present.
    pub return_type: Option<String>,
    /// Number of DB read operations inside this node.
    pub db_read_count: usize,
    /// Number of DB write operations inside this node.
    pub db_write_count: usize,
    /// Number of outgoing resolved call targets.
    pub callee_count: usize,
    /// Number of incoming callers.
    pub caller_count: usize,
    /// Short first-line docstring preview.
    pub summary: Option<String>,
    /// True when outgoing children were cut off by `max_depth` and can be expanded.
    pub has_more_children: bool,
    /// Confidence tag (`Confirmed`, `Inferred`, `Unresolved`).
    pub confidence: Confidence,
    /// True when this node is located on the critical execution path computed via Dynamic Programming.
    #[serde(default)]
    pub is_critical_path: bool,
    /// Maximum downstream call chain depth to a leaf node, computed via Dynamic Programming DAG rank.
    #[serde(default)]
    pub downstream_depth: usize,
    /// Total distinct database operations reachable downstream from this function, computed via DP.
    #[serde(default)]
    pub transitive_db_ops: usize,
    /// Optimal topological rank assigned via Sugiyama Dynamic Programming layering.
    #[serde(default)]
    pub topological_rank: usize,
}

/// Visual edge connecting two nodes in the workflow DAG.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowEdgeDto {
    /// Edge key.
    pub id: String,
    /// Source UI node key.
    pub source: String,
    /// Target UI node key.
    pub target: String,
    /// Relationship (`CALLS`, `READS_FROM`, `WRITES_TO`, `DDL`, `UNRESOLVED_CALL`).
    pub kind: String,
    /// Compact label shown on the connector (e.g. passed argument preview or query kind).
    pub label: Option<String>,
    /// Enclosing branch condition guarding this invocation (e.g. `if not email`, `else`, `case Ok(x)`).
    pub condition: Option<String>,
    /// Normalized condition branch kind (`if`, `else`, `elif`, `match`, `try`, `except`).
    pub branch_kind: Option<String>,
    /// 1-based source line number of the call or query.
    pub line: u32,
    /// Confidence tag (`Confirmed`, `Inferred`, `Unresolved`).
    pub confidence: Confidence,
    /// True when this edge points backward to an already-visited ancestor layer (cycle/recursion).
    pub is_cycle: bool,
    /// True when this edge lies on the critical execution path computed via Dynamic Programming.
    #[serde(default)]
    pub is_critical_path: bool,
}

/// Detailed developer inspection payload for a clicked function (`GET /api/symbol/:id`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SymbolDetailResponse {
    /// Unique `SymbolId`.
    pub symbol_id: u64,
    /// Identifier name.
    pub name: String,
    /// Fully qualified symbol name.
    pub qualified_name: String,
    /// Semantic kind (`Function`, `Method`, `Class`, `Struct`, etc.).
    pub kind: String,
    /// Visibility (`Public`, `Private`, `Restricted`, `Crate`).
    pub visibility: String,
    /// Relative source file path.
    pub file_path: String,
    /// 1-based starting line number.
    pub line: u32,
    /// 1-based ending line number.
    pub end_line: u32,
    /// True if `async`.
    pub is_async: bool,
    /// Full declaration signature string.
    pub signature: Option<String>,
    /// Explicit return type annotation if present.
    pub return_type: Option<String>,
    /// Extracted docstring / doc comment describing functionality.
    pub docstring: Option<String>,
    /// Decorators or Rust attributes attached to the declaration.
    pub decorators: Vec<String>,
    /// Detected web route or CLI binding.
    pub route: Option<RouteBinding>,
    /// Structured formal parameters with types, defaults, and required status.
    pub parameters: Vec<ParameterSpec>,
    /// Incoming callers calling this function, including passed arguments.
    pub incoming_callers: Vec<CallSiteDto>,
    /// Outgoing calls made by this function, including passed arguments.
    pub outgoing_calls: Vec<CallSiteDto>,
    /// Extracted intra-function conditions, loops, try/except, returns, and error paths.
    pub conditions: Vec<ControlFlowBranch>,
    /// Database queries and ORM calls inside this function with correlated expected schema data.
    pub database_operations: Vec<DbOperationDto>,
    /// Correlated Pydantic / input validator models and rules for this function.
    pub validators: Vec<ValidatorDocDto>,
    /// Change impact blast radius summary.
    pub impact: Option<ImpactPreviewDto>,
    /// Line-bounded authoritative source code snippet (`Principle 1`).
    pub source_snippet: String,
}

/// Correlated input validator rule or Pydantic validation schema contract.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidatorDocDto {
    /// Validator schema or model name (e.g. `RegisterRequest`).
    pub schema_name: String,
    /// Associated SchemaModel ID if resolved.
    pub schema_id: Option<u64>,
    /// Source file defining the validator schema.
    pub file_path: String,
    /// 1-based line number.
    pub line: u32,
    /// Target field or `@model` level.
    pub target_field: String,
    /// Validator method or function name (e.g. `validate_email`).
    pub validator_name: String,
    /// Rule expression or decorator (e.g. `@field_validator("email")`).
    pub rule_expression: String,
}

/// Incoming caller or outgoing callee invocation with passed arguments.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CallSiteDto {
    /// Related symbol ID (`caller` for incoming, `callee` for outgoing if resolved).
    pub symbol_id: Option<u64>,
    /// Symbol name or raw callee expression.
    pub name: String,
    /// Fully qualified name when resolved.
    pub qualified_name: Option<String>,
    /// Receiver prefix (e.g. `self`, `db`, `service`).
    pub receiver: Option<String>,
    /// File path where the call occurs (for incoming) or target resides (for outgoing).
    pub file_path: Option<String>,
    /// 1-based line number of the call site.
    pub line: u32,
    /// Confidence tier (`Confirmed`, `Inferred`, `Unresolved`).
    pub confidence: Confidence,
    /// Exact positional and keyword arguments passed at this call site.
    pub passed_arguments: Vec<PassedArgument>,
    /// Enclosing branch condition guarding this call site (e.g. `if not email`, `else`).
    pub condition: Option<String>,
}

/// SQL or ORM operation executed inside a function along with correlated expected schema shape.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbOperationDto {
    /// Operation classification (`select`, `insert`, `update`, `delete`, `ddl`, `orm_query`, etc.).
    pub kind: String,
    /// True if write/DDL operation.
    pub is_write: bool,
    /// Raw table or ORM model referenced.
    pub table_or_model: String,
    /// Matched repository schema ID if resolved.
    pub matched_schema_id: Option<u64>,
    /// Matched schema/table label if resolved.
    pub matched_schema_name: Option<String>,
    /// Compact SQL query or ORM snippet.
    pub raw_query: String,
    /// 1-based line number in caller function.
    pub line: u32,
    /// Projected/written columns detected in the query.
    pub columns: Vec<String>,
    /// Bound parameter expressions passed into the query.
    pub bound_parameters: Vec<String>,
    /// Expected row/payload schema fields according to the correlated schema.
    pub expected_data: Vec<ExpectedFieldShape>,
    /// Static analysis confidence (`Confirmed`, `Inferred`, or `Unresolved`).
    pub confidence: Confidence,
}

/// Compact blast-radius & affected-tests preview attached to symbol inspection.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImpactPreviewDto {
    /// Severity tier (`local`, `subsystem`, `breaking`).
    pub severity: String,
    /// Numerical risk score (`0.0..100.0`).
    pub risk_score: f64,
    /// Direct callers count.
    pub direct_callers: usize,
    /// Transitive callers count.
    pub transitive_callers: usize,
    /// Affected test functions.
    pub affected_tests: Vec<String>,
    /// Recommended test runner command.
    pub recommended_test_command: Option<String>,
}

/// Response for `GET /api/schemas` listing all repository DB tables, ORM models, and Pydantic schemas.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemasResponse {
    /// Current revision counter.
    pub revision: u64,
    /// Discovered schema entities with referencing reader/writer functions.
    pub schemas: Vec<SchemaWithUsersDto>,
}

/// A schema/model/table definition enriched with the source file path and referencing functions.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaWithUsersDto {
    /// Deterministic schema ID.
    pub id: u64,
    /// Model, struct, or table name.
    pub name: String,
    /// Physical SQL table name if known.
    pub table_name: Option<String>,
    /// Framework/kind (`sql_table`, `sql_alchemy_model`, `django_model`, `pydantic_schema`, etc.).
    pub kind: SchemaKind,
    /// Relative source file declaring this schema.
    pub file_path: String,
    /// Linked `SymbolId` when declared as a Python class or Rust struct.
    pub symbol_id: Option<u64>,
    /// 1-based line number.
    pub line: u32,
    /// All fields/columns with types, nullability, PK/FK, defaults.
    pub fields: Vec<SchemaField>,
    /// Functions reading from this schema/table.
    pub readers: Vec<SchemaUserRef>,
    /// Functions writing to or altering this schema/table.
    pub writers: Vec<SchemaUserRef>,
}

/// Reference from a function reading/writing a schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchemaUserRef {
    /// Caller `SymbolId` (`0` if module top-level).
    pub symbol_id: u64,
    /// Function/method name.
    pub name: String,
    /// Relative source file path.
    pub file_path: String,
    /// 1-based line number of the query.
    pub line: u32,
    /// Operation kind (`select`, `insert`, `orm_query`, etc.).
    pub operation: String,
    /// Confidence tag.
    pub confidence: Confidence,
}

/// Search hit returned by `GET /api/search?q=...`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHitDto {
    /// Result category (`symbol` or `schema`).
    pub hit_type: String,
    /// `SymbolId` when `hit_type == "symbol"`.
    pub symbol_id: Option<u64>,
    /// `SchemaId` when `hit_type == "schema"`.
    pub schema_id: Option<u64>,
    /// Display name.
    pub name: String,
    /// Qualified name or table name.
    pub qualified_name: String,
    /// Kind string (`Function`, `SqlAlchemyModel`, etc.).
    pub kind: String,
    /// File path.
    pub file_path: String,
    /// Optional line number.
    pub line: u32,
    /// Short description/docstring preview.
    pub preview: Option<String>,
}

/// Step along the Dynamic Programming critical execution path.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CriticalPathStep {
    /// Step index (0-indexed).
    pub step: usize,
    /// Unique node identifier key.
    pub node_id: String,
    /// Human-readable label.
    pub label: String,
    /// Source file location and line.
    pub location: String,
    /// Category (entrypoint, function, method, database, external).
    pub node_kind: String,
    /// Enclosing branch condition if stepped into via a condition.
    pub condition: Option<String>,
    /// Number of database read and write operations at this step.
    pub db_ops_count: usize,
    /// Cumulative execution weight score.
    pub cumulative_weight: f64,
}

/// Detailed critical path analysis response for a workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CriticalPathAnalysis {
    /// Current revision.
    pub revision: u64,
    /// Target workflow root file or entrypoint.
    pub root: String,
    /// Sequence of node keys along the critical path.
    pub path_node_ids: Vec<String>,
    /// Total hop count along the critical path.
    pub total_hops: usize,
    /// Total database operations executed along the critical path.
    pub total_db_operations: usize,
    /// Total branch conditions guarding the critical path.
    pub total_conditions: usize,
    /// Step-by-step breadcrumb breakdown.
    pub steps: Vec<CriticalPathStep>,
}

/// Strongly Connected Component (SCC) summary representing recursive call cycles.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SccClusterDto {
    /// Cluster index.
    pub cluster_id: usize,
    /// Number of recursive cycle members.
    pub size: usize,
    /// Names of functions involved in this recursive cycle.
    pub member_names: Vec<String>,
    /// Numeric symbol IDs.
    pub member_symbol_ids: Vec<u64>,
}

/// Analysis of strongly connected components and cyclic loops.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SccAnalysisResponse {
    /// Current revision.
    pub revision: u64,
    /// Total recursive cycle clusters discovered by Tarjan's SCC.
    pub total_clusters: usize,
    /// Total functions involved in recursive call cycles.
    pub total_cyclic_functions: usize,
    /// Cluster details.
    pub clusters: Vec<SccClusterDto>,
}

/// Paginated workflow graph response served at `GET /api/workflow/page`.
///
/// Returns a window of nodes for the requested page while always including all edges
/// (edges are lightweight and required for correct graph rendering).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowPageResponse {
    /// Current revision number.
    pub revision: u64,
    /// Graph scope (`"file"` or `"project"`).
    pub scope: String,
    /// Root file used to generate this workflow.
    pub root_file: Option<String>,
    /// Maximum depth requested.
    pub max_depth: usize,
    /// Total number of nodes in the full (un-paginated) graph.
    pub total_nodes: usize,
    /// Total pages available given `page_size`.
    pub total_pages: usize,
    /// Zero-based page index returned.
    pub page: usize,
    /// Maximum nodes per page.
    pub page_size: usize,
    /// Workflow graph nodes for this page slice.
    pub nodes: Vec<WorkflowNodeDto>,
    /// All directed edges (not paginated).
    pub edges: Vec<WorkflowEdgeDto>,
    /// True if the full graph was truncated by `max_depth` or node cap.
    pub truncated: bool,
    /// Warning or informational message.
    pub notice: Option<String>,
    /// Ordered node keys along the Dynamic Programming critical execution path.
    pub critical_path: Vec<String>,
    /// Maximum topological depth computed via Dynamic Programming.
    pub max_execution_depth: usize,
    /// Total distinct database operations reachable across the full workflow.
    pub total_reachable_db_ops: usize,
}
