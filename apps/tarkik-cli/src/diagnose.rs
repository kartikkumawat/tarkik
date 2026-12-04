use anyhow::{bail, Context, Result};
use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::Arc;
use tarkik_analyzer::sql_analyzer::{normalize_ident, normalize_table_name, DdlCatalog};
use tarkik_core::telemetry::SecretRedactor;
use tarkik_core::SymbolId;
use tarkik_graph::{GraphBuilder, SoaCsrGraph};
use tarkik_language::LanguageRegistry;
use tarkik_mcp::control_plane::format_lines_with_hashes;
use tarkik_semantic::{SemanticIngestionSummary, SemanticPipeline};

/// Maximum allowed size (64 MiB) for single-document JSON or `.sqlplan` XML inputs.
pub const MAX_SINGLE_DOC_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum number of unique query shapes or stack frames tracked in streaming mode.
const MAX_UNIQUE_SHAPES: usize = 4096;

/// Default top-K limit for emitted hot frames and slow SQL shapes.
const DEFAULT_TOP_K: usize = 25;

/// Minimum repeated executions of the same query shape within a trace to flag runtime N+1.
const N_PLUS_ONE_THRESHOLD: u64 = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SymbolMapping {
    pub symbol_name: String,
    pub file_path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub hashline_slice: String,
    pub callers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotStackFrame {
    pub frame: String,
    pub file_hint: Option<String>,
    pub line_hint: Option<usize>,
    pub sample_count: u64,
    pub total_duration_ms: f64,
    pub mapped_symbol: Option<SymbolMapping>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SqlShapeFinding {
    pub trace_id: String,
    pub query_shape: String,
    pub redacted_sample: String,
    pub count: u64,
    pub total_duration_ms: f64,
    pub is_n_plus_one: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanOperatorFinding {
    pub kind: String,
    pub table_name: Option<String>,
    pub index_name: Option<String>,
    pub estimate_rows: Option<f64>,
    pub actual_rows: Option<f64>,
    pub skew_ratio: Option<f64>,
    pub filter_columns: Vec<String>,
    pub include_columns: Vec<String>,
    pub suggested_index: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiagnoseReport {
    pub input_path: String,
    pub format: String,
    pub hot_frames: Vec<HotStackFrame>,
    pub sql_shapes: Vec<SqlShapeFinding>,
    pub plan_findings: Vec<PlanOperatorFinding>,
    pub redacted_statements: Vec<String>,
}

/// Detects UTF-16LE (`0xFF 0xFE`), UTF-16BE (`0xFE 0xFF`), or UTF-8 (`0xEF 0xBB 0xBF`) BOMs
/// and transcodes the byte slice to UTF-8.
pub fn transcode_to_utf8(bytes: &[u8]) -> Result<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if !rest.len().is_multiple_of(2) {
            bail!("Invalid UTF-16LE byte stream: odd byte length after BOM");
        }
        let units = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c));
        let decoded: String = char::decode_utf16(units)
            .map(|r| r.unwrap_or('\u{FFFD}'))
            .collect();
        return Ok(decoded);
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if !rest.len().is_multiple_of(2) {
            bail!("Invalid UTF-16BE byte stream: odd byte length after BOM");
        }
        let units = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c));
        let decoded: String = char::decode_utf16(units)
            .map(|r| r.unwrap_or('\u{FFFD}'))
            .collect();
        return Ok(decoded);
    }

    let utf8_bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Ok(String::from_utf8_lossy(utf8_bytes).into_owned())
}

/// Normalizes SQL literals (single-quoted strings, numeric literals, `IN (...)` lists) into `?`
/// placeholders for query-shape fingerprinting, and redacts any embedded secrets.
pub fn normalize_sql_shape(sql: &str) -> String {
    let redacted = SecretRedactor::redact(sql);
    let chars: Vec<char> = redacted.chars().collect();
    let mut out = String::with_capacity(redacted.len());
    let mut i = 0;
    let mut prev_space = true;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' {
            if !prev_space && out.chars().last().is_some_and(|c| c.is_alphanumeric()) {
                out.push(' ');
            }
            out.push('?');
            prev_space = false;
            i += 1;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 2;
                    continue;
                }
                if chars[i] == '\'' {
                    if i + 1 < chars.len() && chars[i + 1] == '\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }

        if ch.is_ascii_digit() {
            let prev_char = i.checked_sub(1).and_then(|p| chars.get(p)).copied();
            let attached_to_ident =
                prev_char.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            if !attached_to_ident {
                out.push('?');
                prev_space = false;
                i += 1;
                if i < chars.len() && (chars[i] == 'x' || chars[i] == 'X') {
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_hexdigit() {
                        i += 1;
                    }
                } else {
                    while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                        i += 1;
                    }
                }
                continue;
            }
        }

        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            i += 1;
            continue;
        }

        out.push(ch);
        prev_space = false;
        i += 1;
    }

    let trimmed = out.trim().to_string();
    collapse_in_lists(&trimmed)
}

fn collapse_in_lists(sql: &str) -> String {
    let mut result = sql.to_string();
    loop {
        let replaced = result
            .replace("IN (?, ?)", "IN (?)")
            .replace("IN (?,?)", "IN (?)")
            .replace("in (?, ?)", "in (?)")
            .replace("in (?,?)", "in (?)")
            .replace(", ?, ?", ", ?");
        if replaced == result {
            break;
        }
        result = replaced;
    }
    result
}

struct RepoContext {
    #[allow(dead_code)]
    summary: SemanticIngestionSummary,
    pipeline: SemanticPipeline,
    soa_csr: SoaCsrGraph,
    ddl_catalog: DdlCatalog,
    file_id_to_rel: HashMap<u32, String>,
    repo_root: std::path::PathBuf,
}

impl RepoContext {
    fn load(repo_root: &Path) -> Result<Self> {
        let canonical = repo_root
            .canonicalize()
            .with_context(|| format!("Failed to canonicalize repo root {}", repo_root.display()))?;
        let registry = Arc::new(LanguageRegistry::new());
        let pipeline = SemanticPipeline::new(registry);
        let summary = pipeline.ingest_repository(&canonical)?;
        let graph = GraphBuilder::build(&summary, pipeline.symbol_table());
        let soa_csr = graph.build_soa_csr();

        let mut file_id_to_rel = HashMap::new();
        let mut sql_files = Vec::new();
        for f in &summary.files {
            file_id_to_rel.insert(f.semantic.file_id.as_u32(), f.relative_path.clone());
            if f.relative_path.to_ascii_lowercase().ends_with(".sql") {
                if let Ok(content) = fs::read_to_string(canonical.join(&f.relative_path)) {
                    sql_files.push((f.relative_path.clone(), content));
                }
            }
        }
        let ddl_catalog = DdlCatalog::from_sql_files(&sql_files);

        Ok(Self {
            summary,
            pipeline,
            soa_csr,
            ddl_catalog,
            file_id_to_rel,
            repo_root: canonical,
        })
    }

    fn resolve_symbol(&self, raw_frame: &str, file_hint: Option<&str>) -> Option<SymbolMapping> {
        let short_name = raw_frame
            .rsplit([':', '.'])
            .next()
            .unwrap_or(raw_frame)
            .trim();
        if short_name.is_empty() {
            return None;
        }
        let name_id = self.pipeline.interner().lookup(short_name)?;
        let candidates = self.pipeline.symbol_table().find_by_name(name_id);
        if candidates.is_empty() {
            return None;
        }

        let mut chosen: SymbolId = candidates[0];
        if let Some(hint) = file_hint {
            let norm_hint = hint.replace('\\', "/");
            for &cand in &candidates {
                if let Some(fid) = self.pipeline.symbol_table().get_file_id(cand) {
                    if let Some(rel) = self.file_id_to_rel.get(&fid.as_u32()) {
                        if rel.ends_with(&norm_hint) || norm_hint.ends_with(rel) {
                            chosen = cand;
                            break;
                        }
                    }
                }
            }
        }

        let rec = self.pipeline.symbol_table().get(chosen)?;
        let rel_path = self.file_id_to_rel.get(&rec.file_id.as_u32())?.clone();
        let start_line = rec.span.start.line.saturating_add(1) as usize;
        let end_line =
            (rec.span.end.line.saturating_add(1) as usize).min(start_line.saturating_add(14));
        let content = fs::read_to_string(self.repo_root.join(&rel_path)).unwrap_or_default();
        let hashline_slice = format_lines_with_hashes(&content, start_line, end_line);

        let mut callers = Vec::new();
        if let Some(node_idx) = self.soa_csr.node_idx(chosen) {
            for (src_node, _) in self.soa_csr.incoming(node_idx) {
                if let Some(caller_sym) = self.soa_csr.symbol_id(src_node) {
                    if let Some(qname_id) =
                        self.pipeline.symbol_table().get_qualified_name(caller_sym)
                    {
                        if let Some(qname) = self.pipeline.interner().resolve(qname_id) {
                            callers.push(qname.to_string());
                        }
                    }
                }
            }
        }
        callers.sort();
        callers.dedup();
        callers.truncate(10);

        let sym_name = self
            .pipeline
            .interner()
            .resolve(rec.qualified_name)
            .map(|s| s.to_string())
            .unwrap_or_else(|| short_name.to_string());

        Some(SymbolMapping {
            symbol_name: sym_name,
            file_path: rel_path,
            start_line,
            end_line,
            hashline_slice,
            callers,
        })
    }

    fn suggest_composite_index(
        &self,
        table_name: &str,
        filter_cols: &[String],
        include_cols: &[String],
    ) -> Option<String> {
        let norm_table = normalize_table_name(table_name);
        if norm_table.is_empty() {
            return None;
        }
        let mut key_cols: Vec<String> = Vec::new();
        for col in filter_cols {
            let norm_col = normalize_ident(col);
            if !norm_col.is_empty() && !key_cols.contains(&norm_col) {
                key_cols.push(norm_col);
            }
        }
        if key_cols.is_empty() {
            return None;
        }

        if let Some(schema) = self.ddl_catalog.tables.get(&norm_table) {
            let clause_set: HashSet<String> = key_cols.iter().cloned().collect();
            let all_covered = key_cols
                .iter()
                .all(|c| schema.is_column_covered_by_prefix(c, &clause_set));
            if all_covered {
                return None;
            }
        }

        let idx_suffix = key_cols.join("_");
        let cols_sql = key_cols.join(", ");
        let mut inc_cols: Vec<String> = Vec::new();
        for col in include_cols {
            let norm_col = normalize_ident(col);
            if !norm_col.is_empty()
                && !key_cols.contains(&norm_col)
                && !inc_cols.contains(&norm_col)
            {
                inc_cols.push(norm_col);
            }
        }

        if inc_cols.is_empty() {
            Some(format!(
                "CREATE INDEX idx_{norm_table}_{idx_suffix} ON {norm_table} ({cols_sql});"
            ))
        } else {
            Some(format!(
                "CREATE INDEX idx_{norm_table}_{idx_suffix} ON {norm_table} ({cols_sql}) INCLUDE ({});",
                inc_cols.join(", ")
            ))
        }
    }
}

#[derive(Default)]
struct FrameAgg {
    sample_count: u64,
    total_duration_ms: f64,
    file_hint: Option<String>,
    line_hint: Option<usize>,
}

#[derive(Default)]
struct SqlAgg {
    count: u64,
    total_duration_ms: f64,
    redacted_sample: String,
}

fn insert_bounded_frame(
    map: &mut HashMap<String, FrameAgg>,
    key: String,
    samples: u64,
    duration_ms: f64,
    file_hint: Option<String>,
    line_hint: Option<usize>,
) {
    if !map.contains_key(&key) && map.len() >= MAX_UNIQUE_SHAPES {
        if let Some(evict_key) = map
            .iter()
            .min_by_key(|(_, v)| v.sample_count)
            .map(|(k, _)| k.clone())
        {
            map.remove(&evict_key);
        }
    }
    let entry = map.entry(key).or_default();
    entry.sample_count = entry.sample_count.saturating_add(samples);
    entry.total_duration_ms += duration_ms;
    if entry.file_hint.is_none() {
        entry.file_hint = file_hint;
    }
    if entry.line_hint.is_none() {
        entry.line_hint = line_hint;
    }
}

fn insert_bounded_sql(
    map: &mut HashMap<(String, String), SqlAgg>,
    trace_id: String,
    shape: String,
    redacted_sample: String,
    duration_ms: f64,
) {
    let key = (trace_id, shape);
    if !map.contains_key(&key) && map.len() >= MAX_UNIQUE_SHAPES {
        if let Some(evict_key) = map
            .iter()
            .min_by_key(|(_, v)| v.count)
            .map(|(k, _)| k.clone())
        {
            map.remove(&evict_key);
        }
    }
    let entry = map.entry(key).or_default();
    entry.count = entry.count.saturating_add(1);
    entry.total_duration_ms += duration_ms;
    if entry.redacted_sample.is_empty() {
        entry.redacted_sample = redacted_sample;
    }
}

/// Parses a trace, log, Postgres EXPLAIN JSON, or SQL Server `.sqlplan` file and maps findings
/// onto the optional repository's `SymbolTable`, `SoaCsrGraph`, and `DdlCatalog`.
pub fn diagnose_trace_file(trace_path: &Path, repo_root: Option<&Path>) -> Result<DiagnoseReport> {
    let meta = fs::metadata(trace_path)
        .with_context(|| format!("Failed to stat trace/log file {}", trace_path.display()))?;
    let file_len = meta.len();

    let repo_ctx = match repo_root {
        Some(dir) if dir.is_dir() => Some(RepoContext::load(dir)?),
        Some(dir) => bail!("Repository path is not a directory: {}", dir.display()),
        None => None,
    };

    let ext = trace_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut head = [0u8; 64];
    let head_len = {
        let mut f = File::open(trace_path)?;
        use std::io::Read;
        f.read(&mut head)?
    };
    let head_slice = &head[..head_len];
    let has_utf16_bom =
        head_slice.starts_with(&[0xFF, 0xFE]) || head_slice.starts_with(&[0xFE, 0xFF]);

    let is_xml = ext == "sqlplan"
        || ext == "xml"
        || has_utf16_bom
        || head_slice
            .strip_prefix(&[0xEF, 0xBB, 0xBF])
            .unwrap_or(head_slice)
            .iter()
            .find(|b| !b.is_ascii_whitespace())
            .is_some_and(|&b| b == b'<');

    if is_xml {
        if file_len > MAX_SINGLE_DOC_BYTES {
            bail!(
                "Single-document .sqlplan/XML file exceeds 64 MiB cap ({file_len} bytes > {MAX_SINGLE_DOC_BYTES} bytes)"
            );
        }
        let raw_bytes = fs::read(trace_path)?;
        let utf8 = transcode_to_utf8(&raw_bytes)?;
        return parse_sqlplan_xml(trace_path, &utf8, repo_ctx.as_ref());
    }

    if ext == "json" {
        if file_len > MAX_SINGLE_DOC_BYTES {
            bail!(
                "Single-document JSON file exceeds 64 MiB cap ({file_len} bytes > {MAX_SINGLE_DOC_BYTES} bytes)"
            );
        }
        let raw_bytes = fs::read(trace_path)?;
        let utf8 = transcode_to_utf8(&raw_bytes)?;
        if let Ok(val) = serde_json::from_str::<Value>(&utf8) {
            if is_postgres_explain_json(&val) {
                return parse_postgres_explain_json(trace_path, &val, repo_ctx.as_ref());
            }
        }
    }

    parse_streaming_log(trace_path, repo_ctx.as_ref())
}

fn is_postgres_explain_json(val: &Value) -> bool {
    match val {
        Value::Array(arr) => arr.first().is_some_and(|v| v.get("Plan").is_some()),
        Value::Object(map) => map.contains_key("Plan"),
        _ => false,
    }
}

fn parse_postgres_explain_json(
    trace_path: &Path,
    val: &Value,
    repo_ctx: Option<&RepoContext>,
) -> Result<DiagnoseReport> {
    let mut plan_findings = Vec::new();
    let roots: Vec<&Value> = match val {
        Value::Array(arr) => arr.iter().filter_map(|v| v.get("Plan")).collect(),
        Value::Object(_) => val.get("Plan").into_iter().collect(),
        _ => Vec::new(),
    };

    for root in roots {
        walk_pg_plan_node(root, repo_ctx, &mut plan_findings);
    }

    Ok(DiagnoseReport {
        input_path: trace_path.display().to_string(),
        format: "postgres-explain-json".to_string(),
        hot_frames: Vec::new(),
        sql_shapes: Vec::new(),
        plan_findings,
        redacted_statements: Vec::new(),
    })
}

fn walk_pg_plan_node(
    node: &Value,
    repo_ctx: Option<&RepoContext>,
    out: &mut Vec<PlanOperatorFinding>,
) {
    let node_type = node
        .get("Node Type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let table_name = node
        .get("Relation Name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let index_name = node
        .get("Index Name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let plan_rows = node.get("Plan Rows").and_then(Value::as_f64);
    let actual_rows = node.get("Actual Rows").and_then(Value::as_f64);
    let filter_raw = node
        .get("Filter")
        .and_then(Value::as_str)
        .map(SecretRedactor::redact);

    let filter_columns = filter_raw
        .as_deref()
        .map(extract_filter_columns)
        .unwrap_or_default();

    let skew_ratio = match (plan_rows, actual_rows) {
        (Some(est), Some(act)) if est > 0.0 || act > 0.0 => {
            let max_v = est.max(act);
            let min_v = est.min(act).max(1.0);
            let ratio = max_v / min_v;
            if ratio >= 10.0 && max_v >= 100.0 {
                Some(ratio)
            } else {
                None
            }
        }
        _ => None,
    };

    let is_seq_scan = node_type.eq_ignore_ascii_case("Seq Scan");
    if is_seq_scan || skew_ratio.is_some() {
        let suggested_index = if is_seq_scan {
            match (&table_name, repo_ctx) {
                (Some(tbl), Some(ctx)) => ctx.suggest_composite_index(tbl, &filter_columns, &[]),
                (Some(tbl), None) if !filter_columns.is_empty() => Some(format!(
                    "CREATE INDEX idx_{}_{} ON {} ({});",
                    normalize_table_name(tbl),
                    filter_columns.join("_"),
                    normalize_table_name(tbl),
                    filter_columns.join(", ")
                )),
                _ => None,
            }
        } else {
            None
        };

        let kind = if is_seq_scan && skew_ratio.is_some() {
            "SeqScan+RowSkew".to_string()
        } else if is_seq_scan {
            "SeqScan".to_string()
        } else {
            "RowEstimateSkew".to_string()
        };

        let detail = filter_raw
            .map(|f| format!("{node_type} (Filter: {f})"))
            .unwrap_or_else(|| node_type.to_string());

        out.push(PlanOperatorFinding {
            kind,
            table_name,
            index_name,
            estimate_rows: plan_rows,
            actual_rows,
            skew_ratio,
            filter_columns,
            include_columns: Vec::new(),
            suggested_index,
            detail,
        });
    }

    if let Some(plans) = node.get("Plans").and_then(Value::as_array) {
        for child in plans {
            walk_pg_plan_node(child, repo_ctx, out);
        }
    }
}

fn extract_filter_columns(expr: &str) -> Vec<String> {
    let mut cols = Vec::new();
    let redacted = SecretRedactor::redact(expr);
    for token in redacted.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '.') {
        let t = token.trim();
        if t.is_empty() || t.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let upper = t.to_ascii_uppercase();
        if matches!(
            upper.as_str(),
            "AND" | "OR" | "NOT" | "NULL" | "IS" | "IN" | "LIKE" | "ILIKE" | "TRUE" | "FALSE"
        ) {
            continue;
        }
        let col = t.rsplit('.').next().unwrap_or(t);
        let norm = normalize_ident(col);
        if !norm.is_empty() && !cols.contains(&norm) {
            cols.push(norm);
        }
    }
    cols
}

#[derive(Default)]
struct ActiveRelOp {
    physical_op: String,
    logical_op: String,
    estimate_rows: Option<f64>,
    actual_rows: Option<f64>,
    table_name: Option<String>,
    index_name: Option<String>,
    is_lookup: bool,
}

#[derive(Default)]
struct ActiveMissingIndex {
    table_name: Option<String>,
    equality_cols: Vec<String>,
    inequality_cols: Vec<String>,
    include_cols: Vec<String>,
    current_usage: String,
}

fn parse_sqlplan_xml(
    trace_path: &Path,
    utf8_xml: &str,
    repo_ctx: Option<&RepoContext>,
) -> Result<DiagnoseReport> {
    let mut reader = Reader::from_str(utf8_xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();

    let mut plan_findings = Vec::new();
    let mut redacted_statements = Vec::new();
    let mut relop_stack: Vec<ActiveRelOp> = Vec::new();
    let mut active_missing: Option<ActiveMissingIndex> = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                handle_sqlplan_open(
                    &name,
                    &e,
                    false,
                    &mut relop_stack,
                    &mut active_missing,
                    &mut plan_findings,
                    &mut redacted_statements,
                    repo_ctx,
                );
            }
            Ok(Event::Empty(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                handle_sqlplan_open(
                    &name,
                    &e,
                    true,
                    &mut relop_stack,
                    &mut active_missing,
                    &mut plan_findings,
                    &mut redacted_statements,
                    repo_ctx,
                );
            }
            Ok(Event::End(e)) => {
                let name = String::from_utf8_lossy(e.local_name().as_ref()).into_owned();
                if name == "RelOp" {
                    if let Some(op) = relop_stack.pop() {
                        finalize_relop(op, repo_ctx, &mut plan_findings);
                    }
                } else if name == "MissingIndex" {
                    if let Some(mi) = active_missing.take() {
                        finalize_missing_index(mi, repo_ctx, &mut plan_findings);
                    }
                } else if name == "ColumnGroup" {
                    if let Some(mi) = active_missing.as_mut() {
                        mi.current_usage.clear();
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                bail!("Failed to parse .sqlplan XML: {err}");
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(DiagnoseReport {
        input_path: trace_path.display().to_string(),
        format: "sqlserver-sqlplan-xml".to_string(),
        hot_frames: Vec::new(),
        sql_shapes: Vec::new(),
        plan_findings,
        redacted_statements,
    })
}

#[allow(clippy::too_many_arguments)]
fn handle_sqlplan_open(
    name: &str,
    e: &quick_xml::events::BytesStart<'_>,
    is_empty: bool,
    relop_stack: &mut Vec<ActiveRelOp>,
    active_missing: &mut Option<ActiveMissingIndex>,
    plan_findings: &mut Vec<PlanOperatorFinding>,
    redacted_statements: &mut Vec<String>,
    repo_ctx: Option<&RepoContext>,
) {
    let mut attrs: HashMap<String, String> = HashMap::new();
    for attr in e.attributes().flatten() {
        let k = String::from_utf8_lossy(attr.key.local_name().as_ref()).into_owned();
        if let Ok(v) = attr.unescape_value() {
            attrs.insert(k, v.into_owned());
        }
    }

    match name {
        "StmtSimple" => {
            if let Some(stmt) = attrs.get("StatementText") {
                redacted_statements.push(SecretRedactor::redact(stmt));
            }
        }
        "RelOp" => {
            let op = ActiveRelOp {
                physical_op: attrs.get("PhysicalOp").cloned().unwrap_or_default(),
                logical_op: attrs.get("LogicalOp").cloned().unwrap_or_default(),
                estimate_rows: attrs
                    .get("EstimateRows")
                    .and_then(|s| s.parse::<f64>().ok()),
                actual_rows: attrs.get("ActualRows").and_then(|s| s.parse::<f64>().ok()),
                ..Default::default()
            };
            if is_empty {
                finalize_relop(op, repo_ctx, plan_findings);
            } else {
                relop_stack.push(op);
            }
        }
        "RunTimeCountersPerThread" => {
            if let Some(top) = relop_stack.last_mut() {
                if let Some(act) = attrs.get("ActualRows").and_then(|s| s.parse::<f64>().ok()) {
                    top.actual_rows = Some(top.actual_rows.unwrap_or(0.0) + act);
                }
            }
        }
        "IndexScan" | "TableScan" => {
            if let Some(top) = relop_stack.last_mut() {
                if attrs.get("Lookup").is_some_and(|v| v == "1" || v == "true") {
                    top.is_lookup = true;
                }
            }
        }
        "Object" => {
            if let Some(top) = relop_stack.last_mut() {
                if top.table_name.is_none() {
                    top.table_name = attrs.get("Table").cloned();
                }
                if top.index_name.is_none() {
                    top.index_name = attrs.get("Index").cloned();
                }
            }
        }
        "MissingIndex" => {
            let mi = ActiveMissingIndex {
                table_name: attrs.get("Table").cloned(),
                ..Default::default()
            };
            if is_empty {
                finalize_missing_index(mi, repo_ctx, plan_findings);
            } else {
                *active_missing = Some(mi);
            }
        }
        "ColumnGroup" => {
            if let Some(mi) = active_missing.as_mut() {
                mi.current_usage = attrs
                    .get("Usage")
                    .map(|u| u.to_ascii_uppercase())
                    .unwrap_or_default();
            }
        }
        "Column" => {
            if let Some(mi) = active_missing.as_mut() {
                if let Some(col_name) = attrs.get("Name") {
                    let norm = normalize_ident(col_name);
                    match mi.current_usage.as_str() {
                        "EQUALITY" => mi.equality_cols.push(norm),
                        "INEQUALITY" => mi.inequality_cols.push(norm),
                        "INCLUDE" => mi.include_cols.push(norm),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

fn finalize_relop(
    op: ActiveRelOp,
    repo_ctx: Option<&RepoContext>,
    out: &mut Vec<PlanOperatorFinding>,
) {
    let phys_lower = op.physical_op.to_ascii_lowercase();
    let is_table_scan = phys_lower.contains("table scan") || phys_lower.contains("index scan");
    let is_key_lookup = op.is_lookup || phys_lower.contains("key lookup");

    let skew_ratio = match (op.estimate_rows, op.actual_rows) {
        (Some(est), Some(act)) if est > 0.0 || act > 0.0 => {
            let max_v = est.max(act);
            let min_v = est.min(act).max(1.0);
            let ratio = max_v / min_v;
            if ratio >= 10.0 && max_v >= 100.0 {
                Some(ratio)
            } else {
                None
            }
        }
        _ => None,
    };

    if is_table_scan || is_key_lookup || skew_ratio.is_some() {
        let kind = if is_key_lookup {
            "KeyLookup".to_string()
        } else if is_table_scan {
            op.physical_op.clone()
        } else {
            "RowEstimateSkew".to_string()
        };

        let table_norm = op.table_name.as_deref().map(normalize_table_name);
        let suggested_index = if let (Some(tbl), Some(ctx)) = (&table_norm, repo_ctx) {
            ctx.ddl_catalog
                .tables
                .get(tbl)
                .filter(|s| s.indexes.is_empty())
                .map(|_| format!("-- Table '{tbl}' has no indexes in DdlCatalog"))
        } else {
            None
        };

        out.push(PlanOperatorFinding {
            kind,
            table_name: table_norm,
            index_name: op.index_name,
            estimate_rows: op.estimate_rows,
            actual_rows: op.actual_rows,
            skew_ratio,
            filter_columns: Vec::new(),
            include_columns: Vec::new(),
            suggested_index,
            detail: format!("PhysicalOp={} LogicalOp={}", op.physical_op, op.logical_op),
        });
    }
}

fn finalize_missing_index(
    mi: ActiveMissingIndex,
    repo_ctx: Option<&RepoContext>,
    out: &mut Vec<PlanOperatorFinding>,
) {
    let mut filter_cols = mi.equality_cols;
    for c in mi.inequality_cols {
        if !filter_cols.contains(&c) {
            filter_cols.push(c);
        }
    }
    let table_norm = mi.table_name.as_deref().map(normalize_table_name);
    let suggested_index = match (&table_norm, repo_ctx) {
        (Some(tbl), Some(ctx)) => ctx.suggest_composite_index(tbl, &filter_cols, &mi.include_cols),
        (Some(tbl), None) if !filter_cols.is_empty() => {
            let base = format!(
                "CREATE INDEX idx_{}_{} ON {} ({})",
                tbl,
                filter_cols.join("_"),
                tbl,
                filter_cols.join(", ")
            );
            if mi.include_cols.is_empty() {
                Some(format!("{base};"))
            } else {
                Some(format!("{base} INCLUDE ({});", mi.include_cols.join(", ")))
            }
        }
        _ => None,
    };

    out.push(PlanOperatorFinding {
        kind: "MissingIndex".to_string(),
        table_name: table_norm,
        index_name: None,
        estimate_rows: None,
        actual_rows: None,
        skew_ratio: None,
        filter_columns: filter_cols,
        include_columns: mi.include_cols,
        suggested_index,
        detail: "SQL Server MissingIndex recommendation".to_string(),
    });
}

fn parse_streaming_log(
    trace_path: &Path,
    repo_ctx: Option<&RepoContext>,
) -> Result<DiagnoseReport> {
    let file = File::open(trace_path)
        .with_context(|| format!("Failed to open trace/log {}", trace_path.display()))?;
    let reader = BufReader::new(file);

    let mut frame_map: HashMap<String, FrameAgg> = HashMap::new();
    let mut sql_map: HashMap<(String, String), SqlAgg> = HashMap::new();
    let mut detected_format = "streaming-log";

    for line_res in reader.lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => continue,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        if trimmed.starts_with('{') {
            if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                detected_format = "ndjson-otel";
                process_otel_json_line(&val, &mut frame_map, &mut sql_map);
                continue;
            }
        }

        if let Some((stack_part, count)) = parse_folded_stack_line(trimmed) {
            detected_format = "flamegraph-folded";
            for frame in stack_part.split(';') {
                let frame_clean = frame.trim();
                if !frame_clean.is_empty() {
                    let (func, file_hint, line_hint) = split_frame_location(frame_clean);
                    insert_bounded_frame(&mut frame_map, func, count, 0.0, file_hint, line_hint);
                }
            }
            continue;
        }

        if let Some((sql, trace_id, duration_ms)) = parse_sql_log_line(trimmed) {
            if detected_format == "streaming-log" {
                detected_format = "sql-profiler-log";
            }
            let shape = normalize_sql_shape(&sql);
            let redacted = SecretRedactor::redact(&sql);
            insert_bounded_sql(&mut sql_map, trace_id, shape, redacted, duration_ms);
        }
    }

    let mut hot_frames: Vec<HotStackFrame> = frame_map
        .into_iter()
        .map(|(frame, agg)| {
            let mapped_symbol =
                repo_ctx.and_then(|ctx| ctx.resolve_symbol(&frame, agg.file_hint.as_deref()));
            HotStackFrame {
                frame,
                file_hint: agg.file_hint,
                line_hint: agg.line_hint,
                sample_count: agg.sample_count,
                total_duration_ms: agg.total_duration_ms,
                mapped_symbol,
            }
        })
        .collect();
    hot_frames.sort_by(|a, b| {
        b.sample_count
            .cmp(&a.sample_count)
            .then_with(|| b.total_duration_ms.total_cmp(&a.total_duration_ms))
    });
    hot_frames.truncate(DEFAULT_TOP_K);

    let mut sql_shapes: Vec<SqlShapeFinding> = sql_map
        .into_iter()
        .map(|((trace_id, query_shape), agg)| SqlShapeFinding {
            trace_id,
            query_shape,
            redacted_sample: agg.redacted_sample,
            count: agg.count,
            total_duration_ms: agg.total_duration_ms,
            is_n_plus_one: agg.count >= N_PLUS_ONE_THRESHOLD,
        })
        .collect();
    sql_shapes.sort_by(|a, b| {
        b.is_n_plus_one
            .cmp(&a.is_n_plus_one)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| b.total_duration_ms.total_cmp(&a.total_duration_ms))
    });
    sql_shapes.truncate(DEFAULT_TOP_K);

    Ok(DiagnoseReport {
        input_path: trace_path.display().to_string(),
        format: detected_format.to_string(),
        hot_frames,
        sql_shapes,
        plan_findings: Vec::new(),
        redacted_statements: Vec::new(),
    })
}

fn process_otel_json_line(
    val: &Value,
    frame_map: &mut HashMap<String, FrameAgg>,
    sql_map: &mut HashMap<(String, String), SqlAgg>,
) {
    let trace_id = val
        .get("trace_id")
        .or_else(|| val.get("traceId"))
        .and_then(Value::as_str)
        .unwrap_or("default")
        .to_string();

    let duration_ms = val
        .get("duration_ms")
        .and_then(Value::as_f64)
        .or_else(|| {
            val.get("duration_ns")
                .and_then(Value::as_f64)
                .map(|ns| ns / 1_000_000.0)
        })
        .unwrap_or(0.0);

    let attrs = val.get("attributes").and_then(Value::as_object);
    let db_stmt = attrs
        .and_then(|a| a.get("db.statement").or_else(|| a.get("sql")))
        .and_then(Value::as_str)
        .or_else(|| val.get("db.statement").and_then(Value::as_str))
        .or_else(|| val.get("sql").and_then(Value::as_str));

    if let Some(sql) = db_stmt {
        let shape = normalize_sql_shape(sql);
        let redacted = SecretRedactor::redact(sql);
        insert_bounded_sql(sql_map, trace_id, shape, redacted, duration_ms);
    }

    let code_func = attrs
        .and_then(|a| a.get("code.function"))
        .and_then(Value::as_str)
        .or_else(|| val.get("name").and_then(Value::as_str));
    if let Some(func) = code_func {
        let file_hint = attrs
            .and_then(|a| a.get("code.filepath"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let line_hint = attrs
            .and_then(|a| a.get("code.lineno"))
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        insert_bounded_frame(
            frame_map,
            func.to_string(),
            1,
            duration_ms,
            file_hint,
            line_hint,
        );
    }
}

fn parse_folded_stack_line(line: &str) -> Option<(&str, u64)> {
    let (stack, count_str) = line.rsplit_once(' ')?;
    let count = count_str.trim().parse::<u64>().ok()?;
    if stack.contains(';') || stack.contains(" (") {
        Some((stack, count))
    } else {
        None
    }
}

fn split_frame_location(frame: &str) -> (String, Option<String>, Option<usize>) {
    if let Some((func, loc_part)) = frame.split_once(" (") {
        let loc = loc_part.trim_end_matches(')');
        if let Some((file, line_str)) = loc.rsplit_once(':') {
            if let Ok(line_no) = line_str.parse::<usize>() {
                return (
                    func.trim().to_string(),
                    Some(file.to_string()),
                    Some(line_no),
                );
            }
        }
        return (func.trim().to_string(), Some(loc.to_string()), None);
    }
    (frame.to_string(), None, None)
}

fn parse_sql_log_line(line: &str) -> Option<(String, String, f64)> {
    let upper = line.to_ascii_uppercase();
    let sql_start = ["SELECT ", "INSERT ", "UPDATE ", "DELETE "]
        .iter()
        .filter_map(|kw| upper.find(kw))
        .min()?;
    let sql = line[sql_start..].trim().to_string();

    let mut trace_id = String::from("default");
    if let Some(idx) = line.find("trace_id=") {
        let rest = &line[idx + "trace_id=".len()..];
        let val = rest.split_whitespace().next().unwrap_or("default");
        trace_id = val.trim_matches(|c| c == ',' || c == ']').to_string();
    }

    let mut duration_ms = 0.0;
    if let Some(idx) = line.find("duration_ms=") {
        let rest = &line[idx + "duration_ms=".len()..];
        if let Some(num) = rest.split_whitespace().next() {
            duration_ms = num.trim_end_matches("ms").parse::<f64>().unwrap_or(0.0);
        }
    }
    Some((sql, trace_id, duration_ms))
}

pub fn run_diagnose_trace(trace_path: &Path, repo_dir: Option<&Path>) -> Result<()> {
    let report = diagnose_trace_file(trace_path, repo_dir)?;
    println!("============================================================");
    println!(" Tarkik Diagnose Trace Report");
    println!(" Input:  {}", report.input_path);
    println!(" Format: {}", report.format);
    println!("============================================================");

    if !report.hot_frames.is_empty() {
        println!("\nHot Stack Frames (Top {}):", report.hot_frames.len());
        for (i, f) in report.hot_frames.iter().enumerate() {
            println!(
                "  [{}] {} (samples={}, duration={:.2}ms)",
                i + 1,
                f.frame,
                f.sample_count,
                f.total_duration_ms
            );
            if let Some(sym) = &f.mapped_symbol {
                println!(
                    "      Symbol: {} ({}:{}-{})",
                    sym.symbol_name, sym.file_path, sym.start_line, sym.end_line
                );
                if !sym.callers.is_empty() {
                    println!("      Callers: {}", sym.callers.join(", "));
                }
                if !sym.hashline_slice.is_empty() {
                    println!("      Hashline:\n{}", sym.hashline_slice);
                }
            }
        }
    }

    if !report.sql_shapes.is_empty() {
        println!("\nSQL Query Shapes (Top {}):", report.sql_shapes.len());
        for (i, s) in report.sql_shapes.iter().enumerate() {
            let n1 = if s.is_n_plus_one { " [N+1]" } else { "" };
            println!(
                "  [{}]{} trace={} count={} duration={:.2}ms",
                i + 1,
                n1,
                s.trace_id,
                s.count,
                s.total_duration_ms
            );
            println!("      Shape:  {}", s.query_shape);
            println!("      Sample: {}", s.redacted_sample);
        }
    }

    if !report.plan_findings.is_empty() {
        println!(
            "\nExecution Plan Findings ({}):",
            report.plan_findings.len()
        );
        for (i, p) in report.plan_findings.iter().enumerate() {
            println!(
                "  [{}] [{}] table={} detail={}",
                i + 1,
                p.kind,
                p.table_name.as_deref().unwrap_or("<unknown>"),
                p.detail
            );
            if let Some(skew) = p.skew_ratio {
                println!(
                    "      Row Skew: est={:?} actual={:?} ratio={:.1}x",
                    p.estimate_rows, p.actual_rows, skew
                );
            }
            if let Some(idx) = &p.suggested_index {
                println!("      Suggested Index: {idx}");
            }
        }
    }

    if !report.redacted_statements.is_empty() {
        println!("\nRedacted Plan Statements:");
        for stmt in &report.redacted_statements {
            println!("  - {stmt}");
        }
    }

    println!("============================================================");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_utf16le_bom_sqlplan_parsing() {
        let xml = r#"<?xml version="1.0" encoding="utf-16"?>
<ShowPlanXML xmlns="http://schemas.microsoft.com/sqlserver/2004/07/showplan">
  <BatchSequence><Batch><Statements>
    <StmtSimple StatementText="SELECT * FROM users WHERE email = 'a@b.com' AND password='secret123'">
      <QueryPlan>
        <MissingIndexes>
          <MissingIndexGroup Impact="85.5">
            <MissingIndex Database="[app]" Schema="[dbo]" Table="[users]">
              <ColumnGroup Usage="EQUALITY">
                <Column Name="[tenant_id]" ColumnId="1"/>
                <Column Name="[email]" ColumnId="2"/>
              </ColumnGroup>
              <ColumnGroup Usage="INCLUDE">
                <Column Name="[display_name]" ColumnId="3"/>
              </ColumnGroup>
            </MissingIndex>
          </MissingIndexGroup>
        </MissingIndexes>
        <RelOp NodeId="0" PhysicalOp="Table Scan" LogicalOp="Table Scan" EstimateRows="10" ActualRows="5000">
          <TableScan>
            <Object Database="[app]" Schema="[dbo]" Table="[users]"/>
          </TableScan>
        </RelOp>
      </QueryPlan>
    </StmtSimple>
  </Statements></Batch></BatchSequence>
</ShowPlanXML>"#;

        let mut bytes = vec![0xFF, 0xFE];
        for unit in xml.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        let mut tmp = tempfile::Builder::new()
            .suffix(".sqlplan")
            .tempfile()
            .unwrap();
        tmp.write_all(&bytes).unwrap();
        tmp.flush().unwrap();

        let report = diagnose_trace_file(tmp.path(), None).unwrap();
        assert_eq!(report.format, "sqlserver-sqlplan-xml");
        assert!(report
            .plan_findings
            .iter()
            .any(|p| p.kind == "MissingIndex"
                && p.suggested_index
                    .as_deref()
                    .is_some_and(|s| s.contains("CREATE INDEX idx_users_tenant_id_email ON users (tenant_id, email) INCLUDE (display_name)"))));
        assert!(report.plan_findings.iter().any(|p| p.kind == "Table Scan"
            && p.table_name.as_deref() == Some("users")
            && p.skew_ratio.is_some_and(|r| r >= 100.0)));
        assert_eq!(report.redacted_statements.len(), 1);
        assert!(report.redacted_statements[0].contains("[REDACTED]"));
        assert!(!report.redacted_statements[0].contains("secret123"));
    }

    #[test]
    fn test_single_doc_64mib_cap_rejection() {
        let tmp = tempfile::Builder::new()
            .suffix(".sqlplan")
            .tempfile()
            .unwrap();
        tmp.as_file().set_len(MAX_SINGLE_DOC_BYTES + 1).unwrap();

        let err = diagnose_trace_file(tmp.path(), None).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("64 MiB"), "unexpected error: {msg}");
    }

    #[test]
    fn test_streaming_n_plus_one_and_pii_redaction() {
        let mut tmp = NamedTempFile::new().unwrap();
        writeln!(
            tmp,
            r#"{{"trace_id":"req-42","duration_ms":2.5,"attributes":{{"db.statement":"SELECT * FROM orders WHERE user_id = 101 AND api_key='tok_live_abc'"}}}}"#
        )
        .unwrap();
        writeln!(
            tmp,
            r#"{{"trace_id":"req-42","duration_ms":3.0,"attributes":{{"db.statement":"SELECT * FROM orders WHERE user_id = 102 AND api_key='tok_live_def'"}}}}"#
        )
        .unwrap();
        writeln!(
            tmp,
            r#"{{"trace_id":"req-42","duration_ms":2.1,"attributes":{{"db.statement":"SELECT * FROM orders WHERE user_id = 103 AND api_key='tok_live_ghi'"}}}}"#
        )
        .unwrap();
        tmp.flush().unwrap();

        let report = diagnose_trace_file(tmp.path(), None).unwrap();
        assert_eq!(report.format, "ndjson-otel");
        assert_eq!(report.sql_shapes.len(), 1);
        let shape = &report.sql_shapes[0];
        assert!(shape.is_n_plus_one);
        assert_eq!(shape.count, 3);
        assert!(shape.query_shape.contains("user_id = ?"));
        assert!(!shape.redacted_sample.contains("tok_live_"));
        assert!(shape.redacted_sample.contains("[REDACTED]"));
    }
}
