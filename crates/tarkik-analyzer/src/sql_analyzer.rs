#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Schema-Aware Static SQL Analyzer (v2.2).
//!
//! Provides:
//! - **Natural-Numeric & Two-Pass DDL Catalog** ([`DdlCatalog`]):
//!   - Parses leading `u64` on `^\d+[_-]` migration filenames (`9_...` before `10_...`, tie-breaking lexicographically).
//!   - For non-numbered `.sql` files, applies `CREATE TABLE` / `ALTER TABLE` before `CREATE INDEX` / `DROP INDEX`.
//!   - Normalizes identifier quoting (`"t"`, `` `t` ``, `[dbo].[t]`) and case.
//!   - Registers `PRIMARY KEY` and `UNIQUE` constraints inside `CREATE TABLE` as implicit leading indexes.
//!   - Supports `ALTER TABLE ... ADD COLUMN`, `DROP INDEX`, `CREATE NONCLUSTERED INDEX`, `CREATE INDEX CONCURRENTLY`.
//! - **Static SQL Rules (`SQL-01..SQL-04`)** with CTE & Temp-Table Exclusion:
//!   - `SQL-01`: Missing leading-column-prefix index on `WHERE`, `JOIN`, or `ORDER BY` columns.
//!   - `SQL-02`: `SELECT *`, nested subqueries (`depth >= 3`), oversized `IN (...)` lists (`>= 50` items), and un-`WHERE`d `UPDATE` / `DELETE`.
//!   - `SQL-03`: 1-hop graph-aware N+1 detection for loop-body calls whose direct body or 1-hop callee in [`SoaCsrGraph`] / call-graph adjacency has a `SQL_TOUCHES` edge.
//!   - `SQL-04`: Non-SARGable function/cast wrappers on indexed `WHERE` / `JOIN` columns (e.g. `LOWER(email)`, `YEAR(created_at)`, `CAST(col AS ...)`).

use std::collections::{HashMap, HashSet};
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};
use tarkik_core::{Confidence, RelationshipKind, SymbolId};
use tarkik_graph::SoaCsrGraph;
use tarkik_language::SupportedLanguage;
use tarkik_parser::ParserPool;
use tree_sitter::Node;

use crate::types::{DiagnosticSeverity, OptimizationCategory, OptimizationSuggestion};

/// 4-bit [`RelationshipKind`] discriminant slot for `SQL_TOUCHES` edges
/// packed into [`tarkik_graph::PackedEdgeMeta`] (`(meta.raw() >> 24) & 0x0F`).
pub const SQL_TOUCHES_KIND_BITS: u8 = RelationshipKind::SqlTouches as u8;

/// Severity classification for static SQL findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SqlSeverity {
    /// Advisory performance or indexing warning.
    Warning,
    /// High-risk SQL defect (e.g., un-WHEREd UPDATE/DELETE).
    Error,
}

impl SqlSeverity {
    /// Returns the canonical string representation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
        }
    }
}

/// A single finding emitted by the Schema-Aware Static SQL Analyzer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SqlFinding {
    /// Rule identifier (`SQL-01`, `SQL-02`, `SQL-03`, `SQL-04`).
    pub rule_id: String,
    /// Severity level.
    pub severity: SqlSeverity,
    /// Relative file path.
    pub file_path: String,
    /// 1-based line number.
    pub line: usize,
    /// 1-based column number.
    pub column: usize,
    /// Normalized table name associated with the finding, if any.
    pub table_name: Option<String>,
    /// Human-readable explanation of the issue.
    pub message: String,
    /// Concrete remediation advice.
    pub recommended_fix: String,
    /// Principle 5 confidence level.
    pub confidence: Confidence,
}

impl SqlFinding {
    /// Converts this SQL finding into an [`OptimizationSuggestion`] for unified reporting.
    pub fn to_optimization_suggestion(&self) -> OptimizationSuggestion {
        let severity = match self.severity {
            SqlSeverity::Warning => DiagnosticSeverity::Warning,
            SqlSeverity::Error => DiagnosticSeverity::Error,
        };
        let category = match self.rule_id.as_str() {
            "SQL-03" => OptimizationCategory::SlowLoops,
            _ => OptimizationCategory::SlowFunctions,
        };
        OptimizationSuggestion {
            rule_id: self.rule_id.clone(),
            category,
            severity,
            file_path: self.file_path.clone(),
            start_line: self.line,
            start_col: self.column,
            end_line: self.line,
            end_col: self.column,
            enclosing_symbol: None,
            message: self.message.clone(),
            recommended_fix: self.recommended_fix.clone(),
            confidence: self.confidence,
            snippet: None,
            is_test: false,
        }
    }
}

/// Index definition registered on a table in [`DdlCatalog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    /// Normalized index name (or synthetic name for implicit PK/UNIQUE constraints).
    pub name: String,
    /// Ordered list of normalized column names in the index.
    pub columns: Vec<String>,
    /// Whether this index enforces uniqueness (`PRIMARY KEY` or `UNIQUE`).
    pub is_unique: bool,
}

/// Schema metadata for a single table in [`DdlCatalog`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableSchema {
    /// Normalized table name.
    pub name: String,
    /// Known normalized column names on this table.
    pub columns: HashSet<String>,
    /// Registered indexes (explicit + implicit PK/UNIQUE).
    pub indexes: Vec<IndexDef>,
}

impl TableSchema {
    /// Returns `true` if `col` appears in any index on this table.
    pub fn is_column_indexed(&self, col: &str) -> bool {
        self.indexes
            .iter()
            .any(|idx| idx.columns.iter().any(|c| c == col))
    }

    /// Returns `true` if `col` is covered by a leading-column-prefix of at least one index,
    /// given the set of columns referenced together in the same clause (`WHERE`, `JOIN`, or `ORDER BY`).
    ///
    /// For example, `INDEX(a, b)` covers `a` alone and `(a, b)` together, but NOT `b` alone.
    pub fn is_column_covered_by_prefix(&self, col: &str, clause_cols: &HashSet<String>) -> bool {
        self.indexes.iter().any(|idx| {
            let Some(pos) = idx.columns.iter().position(|c| c == col) else {
                return false;
            };
            // Position 0 is always a leading-column match; position k > 0 requires all
            // preceding index columns 0..k to also be constrained in the same clause.
            idx.columns[..pos]
                .iter()
                .all(|prev| clause_cols.contains(prev))
        })
    }
}

/// In-memory DDL schema catalog built from `.sql` migration and schema files.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DdlCatalog {
    /// Normalized table name -> [`TableSchema`].
    pub tables: HashMap<String, TableSchema>,
}

impl DdlCatalog {
    /// Creates an empty DDL catalog.
    pub fn new() -> Self {
        Self {
            tables: HashMap::new(),
        }
    }

    /// Builds a [`DdlCatalog`] from an unordered slice of `(relative_path, sql_source)` pairs.
    ///
    /// Ordering rules:
    /// 1. Files matching `^\d+[_-]` are sorted numerically by their leading `u64`
    ///    (`9_init.sql` before `10_alter.sql`), tie-breaking lexicographically.
    /// 2. Non-numbered `.sql` files are processed in two passes after numbered migrations:
    ///    Pass 1 applies `CREATE TABLE` / `ALTER TABLE`; Pass 2 applies `CREATE INDEX` / `DROP INDEX`.
    pub fn from_sql_files(files: &[(String, String)]) -> Self {
        let mut catalog = Self::new();

        let mut numbered: Vec<(u64, &str, &str)> = Vec::new();
        let mut unnumbered: Vec<(&str, &str)> = Vec::new();

        for (path, content) in files {
            let file_name = Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(path.as_str());
            if let Some(num) = parse_migration_prefix(file_name) {
                numbered.push((num, file_name, content.as_str()));
            } else {
                unnumbered.push((file_name, content.as_str()));
            }
        }

        numbered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        unnumbered.sort_by(|a, b| a.0.cmp(b.0));

        // Phase 1: Numbered migrations in natural-numeric order.
        for (_, _, content) in numbered {
            let cleaned = strip_sql_comments(content);
            for stmt in split_sql_statements(&cleaned) {
                catalog.apply_ddl_statement(&stmt);
            }
        }

        // Phase 2 (Two-pass for non-numbered files):
        // Pass 1: CREATE TABLE and ALTER TABLE
        let mut deferred_index_stmts: Vec<String> = Vec::new();
        for (_, content) in &unnumbered {
            let cleaned = strip_sql_comments(content);
            for stmt in split_sql_statements(&cleaned) {
                if is_index_ddl_statement(&stmt) {
                    deferred_index_stmts.push(stmt);
                } else {
                    catalog.apply_ddl_statement(&stmt);
                }
            }
        }

        // Pass 2: CREATE INDEX and DROP INDEX
        for stmt in deferred_index_stmts {
            catalog.apply_ddl_statement(&stmt);
        }

        catalog
    }

    /// Parses and applies a single DDL statement to this catalog.
    pub fn apply_ddl_statement(&mut self, stmt: &str) {
        let trimmed = stmt.trim();
        if trimmed.is_empty() {
            return;
        }
        let upper = trimmed.to_ascii_uppercase();

        if starts_with_keyword(&upper, "CREATE") {
            if contains_keyword_sequence(&upper, &["CREATE", "TABLE"])
                || contains_keyword_sequence(&upper, &["CREATE", "TEMP", "TABLE"])
                || contains_keyword_sequence(&upper, &["CREATE", "TEMPORARY", "TABLE"])
            {
                self.apply_create_table(trimmed);
            } else if is_create_index_header(&upper) {
                self.apply_create_index(trimmed);
            }
        } else if starts_with_keyword(&upper, "ALTER")
            && contains_keyword_sequence(&upper, &["ALTER", "TABLE"])
        {
            self.apply_alter_table(trimmed);
        } else if starts_with_keyword(&upper, "DROP")
            && contains_keyword_sequence(&upper, &["DROP", "INDEX"])
        {
            self.apply_drop_index(trimmed);
        }
    }

    fn apply_create_table(&mut self, stmt: &str) {
        let upper = stmt.to_ascii_uppercase();
        // Skip temporary tables
        if contains_keyword_sequence(&upper, &["CREATE", "TEMP", "TABLE"])
            || contains_keyword_sequence(&upper, &["CREATE", "TEMPORARY", "TABLE"])
        {
            return;
        }

        let Some(open_paren) = stmt.find('(') else {
            return;
        };
        let Some(close_paren) = find_matching_paren(stmt, open_paren) else {
            return;
        };

        let header = &stmt[..open_paren];
        let body = &stmt[open_paren + 1..close_paren];

        let Some(table_raw) = extract_identifier_after_table_kw(header) else {
            return;
        };
        let table_name = normalize_table_name(&table_raw);
        if table_name.is_empty() || table_name.starts_with('#') {
            return;
        }

        let entry = self
            .tables
            .entry(table_name.clone())
            .or_insert_with(|| TableSchema {
                name: table_name.clone(),
                columns: HashSet::new(),
                indexes: Vec::new(),
            });

        let mut implicit_idx_counter = entry.indexes.len();
        for item in split_top_level_commas(body) {
            let item_trimmed = item.trim();
            if item_trimmed.is_empty() {
                continue;
            }
            let item_upper = item_trimmed.to_ascii_uppercase();

            // Table-level constraints: [CONSTRAINT name] PRIMARY KEY (...) / UNIQUE (...) / INDEX (...)
            if is_table_constraint_item(&item_upper) {
                if let Some(cols) = extract_paren_column_list(item_trimmed) {
                    if item_upper.contains("PRIMARY KEY")
                        || item_upper.contains("UNIQUE")
                        || starts_with_keyword(&item_upper, "INDEX")
                        || starts_with_keyword(&item_upper, "KEY")
                    {
                        implicit_idx_counter += 1;
                        let idx_name = extract_constraint_name(item_trimmed).unwrap_or_else(|| {
                            format!("__implicit_{table_name}_{implicit_idx_counter}")
                        });
                        entry.indexes.push(IndexDef {
                            name: idx_name,
                            columns: cols,
                            is_unique: item_upper.contains("PRIMARY KEY")
                                || item_upper.contains("UNIQUE"),
                        });
                    }
                }
                continue;
            }

            // Column definition: <col_name> <type...>
            if let Some((col_raw, rest)) = split_first_sql_token(item_trimmed) {
                let col_name = normalize_ident(col_raw);
                if col_name.is_empty() {
                    continue;
                }
                entry.columns.insert(col_name.clone());

                let rest_upper = rest.to_ascii_uppercase();
                if has_word(&rest_upper, "PRIMARY") && has_word(&rest_upper, "KEY")
                    || has_word(&rest_upper, "UNIQUE")
                {
                    implicit_idx_counter += 1;
                    entry.indexes.push(IndexDef {
                        name: format!("__implicit_{table_name}_{col_name}_{implicit_idx_counter}"),
                        columns: vec![col_name],
                        is_unique: true,
                    });
                }
            }
        }
    }

    fn apply_alter_table(&mut self, stmt: &str) {
        let Some(table_pos) = find_keyword_case_insensitive(stmt, "TABLE") else {
            return;
        };
        let after_table = stmt[table_pos + "TABLE".len()..].trim_start();
        let Some((table_raw, rest)) = split_first_sql_token(after_table) else {
            return;
        };
        let table_name = normalize_table_name(table_raw);
        if table_name.is_empty() || table_name.starts_with('#') {
            return;
        }

        let entry = self
            .tables
            .entry(table_name.clone())
            .or_insert_with(|| TableSchema {
                name: table_name.clone(),
                columns: HashSet::new(),
                indexes: Vec::new(),
            });

        for action in split_top_level_commas(rest) {
            let action_trimmed = action.trim();
            let action_upper = action_trimmed.to_ascii_uppercase();

            if starts_with_keyword(&action_upper, "ADD") {
                let after_add = action_trimmed[3..].trim_start();
                let after_add_upper = after_add.to_ascii_uppercase();

                if starts_with_keyword(&after_add_upper, "CONSTRAINT")
                    || starts_with_keyword(&after_add_upper, "PRIMARY")
                    || starts_with_keyword(&after_add_upper, "UNIQUE")
                    || starts_with_keyword(&after_add_upper, "INDEX")
                    || starts_with_keyword(&after_add_upper, "KEY")
                {
                    if after_add_upper.contains("PRIMARY KEY")
                        || after_add_upper.contains("UNIQUE")
                        || starts_with_keyword(&after_add_upper, "INDEX")
                        || starts_with_keyword(&after_add_upper, "KEY")
                    {
                        if let Some(cols) = extract_paren_column_list(after_add) {
                            let idx_name =
                                extract_constraint_name(after_add).unwrap_or_else(|| {
                                    format!("__alter_{}_{}", table_name, entry.indexes.len() + 1)
                                });
                            entry.indexes.push(IndexDef {
                                name: idx_name,
                                columns: cols,
                                is_unique: after_add_upper.contains("PRIMARY KEY")
                                    || after_add_upper.contains("UNIQUE"),
                            });
                        }
                    }
                } else {
                    // ADD [COLUMN] <col_name> <type...>
                    let col_part = if starts_with_keyword(&after_add_upper, "COLUMN") {
                        after_add[6..].trim_start()
                    } else {
                        after_add
                    };
                    if let Some((col_raw, col_rest)) = split_first_sql_token(col_part) {
                        let col_name = normalize_ident(col_raw);
                        if !col_name.is_empty() {
                            entry.columns.insert(col_name.clone());
                            let col_rest_upper = col_rest.to_ascii_uppercase();
                            if (has_word(&col_rest_upper, "PRIMARY")
                                && has_word(&col_rest_upper, "KEY"))
                                || has_word(&col_rest_upper, "UNIQUE")
                            {
                                entry.indexes.push(IndexDef {
                                    name: format!(
                                        "__alter_{}_{}_{}",
                                        table_name,
                                        col_name,
                                        entry.indexes.len() + 1
                                    ),
                                    columns: vec![col_name],
                                    is_unique: true,
                                });
                            }
                        }
                    }
                }
            } else if starts_with_keyword(&action_upper, "DROP") {
                let after_drop = action_trimmed[4..].trim_start();
                let after_drop_upper = after_drop.to_ascii_uppercase();
                if starts_with_keyword(&after_drop_upper, "INDEX")
                    || starts_with_keyword(&after_drop_upper, "CONSTRAINT")
                {
                    let kw_len = if starts_with_keyword(&after_drop_upper, "INDEX") {
                        5
                    } else {
                        10
                    };
                    let mut name_part = after_drop[kw_len..].trim_start();
                    if starts_with_keyword(&name_part.to_ascii_uppercase(), "IF EXISTS") {
                        name_part = name_part[9..].trim_start();
                    }
                    if let Some((idx_raw, _)) = split_first_sql_token(name_part) {
                        let idx_name = normalize_ident(idx_raw);
                        entry.indexes.retain(|i| i.name != idx_name);
                    }
                }
            }
        }
    }

    fn apply_create_index(&mut self, stmt: &str) {
        let upper = stmt.to_ascii_uppercase();
        let is_unique = has_word(&upper, "UNIQUE");

        let Some(on_pos) = find_keyword_case_insensitive(stmt, "ON") else {
            return;
        };
        let header_before_on = &stmt[..on_pos];
        let after_on = stmt[on_pos + 2..].trim_start();

        let Some(open_paren) = after_on.find('(') else {
            return;
        };
        let Some(close_paren) = find_matching_paren(after_on, open_paren) else {
            return;
        };

        let table_part = after_on[..open_paren].trim();
        let Some((table_raw, _)) = split_first_sql_token(table_part) else {
            return;
        };
        let table_name = normalize_table_name(table_raw);
        if table_name.is_empty() || table_name.starts_with('#') {
            return;
        }

        let cols_raw = &after_on[open_paren + 1..close_paren];
        let cols: Vec<String> = split_top_level_commas(cols_raw)
            .into_iter()
            .filter_map(|item| {
                let t = item.trim();
                if t.is_empty() || t.contains('(') {
                    return None;
                }
                let (col_tok, _) = split_first_sql_token(t)?;
                let norm = normalize_ident(col_tok);
                if norm.is_empty() {
                    None
                } else {
                    Some(norm)
                }
            })
            .collect();

        if cols.is_empty() {
            return;
        }

        let idx_name = extract_index_name_from_create_index(header_before_on)
            .unwrap_or_else(|| format!("__idx_{}_{}", table_name, cols.join("_")));

        let entry = self
            .tables
            .entry(table_name.clone())
            .or_insert_with(|| TableSchema {
                name: table_name,
                columns: HashSet::new(),
                indexes: Vec::new(),
            });
        for c in &cols {
            entry.columns.insert(c.clone());
        }
        entry.indexes.push(IndexDef {
            name: idx_name,
            columns: cols,
            is_unique,
        });
    }

    fn apply_drop_index(&mut self, stmt: &str) {
        let Some(idx_pos) = find_keyword_case_insensitive(stmt, "INDEX") else {
            return;
        };
        let mut rest = stmt[idx_pos + 5..].trim_start();
        if starts_with_keyword(&rest.to_ascii_uppercase(), "CONCURRENTLY") {
            rest = rest["CONCURRENTLY".len()..].trim_start();
        }
        if starts_with_keyword(&rest.to_ascii_uppercase(), "IF EXISTS") {
            rest = rest["IF EXISTS".len()..].trim_start();
        }
        let Some((idx_raw, after_idx)) = split_first_sql_token(rest) else {
            return;
        };
        let idx_name = normalize_ident(idx_raw);
        if idx_name.is_empty() {
            return;
        }

        let after_upper = after_idx.to_ascii_uppercase();
        if starts_with_keyword(&after_upper, "ON") {
            let on_rest = after_idx[2..].trim_start();
            if let Some((table_raw, _)) = split_first_sql_token(on_rest) {
                let table_name = normalize_table_name(table_raw);
                if let Some(table) = self.tables.get_mut(&table_name) {
                    table.indexes.retain(|i| i.name != idx_name);
                }
                return;
            }
        }

        for table in self.tables.values_mut() {
            table.indexes.retain(|i| i.name != idx_name);
        }
    }
}

/// Graph and adjacency context used by `SQL-03` (1-hop N+1 loop detection).
#[derive(Debug, Default)]
pub struct SqlCallGraph<'a> {
    /// Optional compact SoA CSR graph from `tarkik-graph`.
    pub soa_graph: Option<&'a SoaCsrGraph>,
    /// Mapping from `SymbolId` to symbol name (used with `soa_graph`).
    pub symbol_names: HashMap<SymbolId, String>,
    /// Mapping from symbol name to `SymbolId` (used with `soa_graph`).
    pub name_to_symbol: HashMap<String, SymbolId>,
    /// Direct name-based call-graph adjacency (`caller_name -> Vec<callee_name>`).
    pub adjacency: HashMap<String, Vec<String>>,
    /// Symbol names known to have a `SQL_TOUCHES` edge.
    pub sql_touches: HashSet<String>,
}

impl<'a> SqlCallGraph<'a> {
    /// Creates an empty call-graph context.
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches a [`SoaCsrGraph`] and symbol-name lookup table.
    pub fn with_soa_graph(
        mut self,
        graph: &'a SoaCsrGraph,
        symbol_names: HashMap<SymbolId, String>,
    ) -> Self {
        for (sym, name) in &symbol_names {
            self.name_to_symbol.insert(name.clone(), *sym);
        }
        self.symbol_names = symbol_names;
        self.soa_graph = Some(graph);
        self
    }

    /// Adds a directed call edge (`caller -> callee`) to the name-based adjacency map.
    pub fn add_call(&mut self, caller: impl Into<String>, callee: impl Into<String>) {
        self.adjacency
            .entry(caller.into())
            .or_default()
            .push(callee.into());
    }

    /// Marks `symbol_name` as having a `SQL_TOUCHES` edge.
    pub fn mark_sql_touches(&mut self, symbol_name: impl Into<String>) {
        self.sql_touches.insert(symbol_name.into());
    }

    /// Returns `true` if `callee` itself OR any 1-hop callee of `callee` has a `SQL_TOUCHES` edge.
    pub fn touches_sql_within_1_hop(&self, callee: &str) -> bool {
        if self.has_direct_sql_touches(callee) {
            return true;
        }

        // Check 1-hop callees in name-based adjacency
        if let Some(callees) = self.adjacency.get(callee) {
            for hop1 in callees {
                if self.has_direct_sql_touches(hop1) {
                    return true;
                }
            }
        }

        // Check 1-hop callees in SoaCsrGraph
        if let (Some(graph), Some(&sym)) = (self.soa_graph, self.name_to_symbol.get(callee)) {
            if let Some(node_idx) = graph.node_idx(sym) {
                let mut found = false;
                graph.for_each_outgoing(node_idx, |target_idx, meta| {
                    if found {
                        return;
                    }
                    let kind_bits = ((meta.raw() >> 24) & 0x0F) as u8;
                    if kind_bits == SQL_TOUCHES_KIND_BITS {
                        found = true;
                        return;
                    }
                    if meta.kind() == RelationshipKind::Calls {
                        if let Some(target_sym) = graph.symbol_id(target_idx) {
                            if self.symbol_has_sql_touches(graph, target_sym) {
                                found = true;
                            } else if let Some(target_name) = self.symbol_names.get(&target_sym) {
                                if self.has_direct_sql_touches(target_name) {
                                    found = true;
                                }
                            }
                        }
                    }
                });
                if found {
                    return true;
                }
            }
        }

        false
    }

    fn has_direct_sql_touches(&self, name: &str) -> bool {
        if self.sql_touches.contains(name) {
            return true;
        }
        if let (Some(graph), Some(&sym)) = (self.soa_graph, self.name_to_symbol.get(name)) {
            return self.symbol_has_sql_touches(graph, sym);
        }
        false
    }

    fn symbol_has_sql_touches(&self, graph: &SoaCsrGraph, sym: SymbolId) -> bool {
        let Some(node_idx) = graph.node_idx(sym) else {
            return false;
        };
        let mut touches = false;
        graph.for_each_outgoing(node_idx, |_target, meta| {
            if ((meta.raw() >> 24) & 0x0F) as u8 == SQL_TOUCHES_KIND_BITS {
                touches = true;
            }
        });
        touches
    }
}

/// Schema-Aware Static SQL Analyzer implementing `SQL-01..SQL-04`.
#[derive(Debug, Clone, Default)]
pub struct SqlAnalyzer {
    catalog: DdlCatalog,
}

impl SqlAnalyzer {
    /// Creates a new `SqlAnalyzer` with an empty DDL catalog.
    pub fn new() -> Self {
        Self {
            catalog: DdlCatalog::new(),
        }
    }

    /// Creates a `SqlAnalyzer` backed by a pre-built [`DdlCatalog`].
    pub fn with_catalog(catalog: DdlCatalog) -> Self {
        Self { catalog }
    }

    /// Returns a reference to the underlying [`DdlCatalog`].
    pub fn catalog(&self) -> &DdlCatalog {
        &self.catalog
    }

    /// Analyzes a raw `.sql` file (DML queries) against the catalog (`SQL-01`, `SQL-02`, `SQL-04`).
    pub fn analyze_sql_file(&self, file_path: &str, sql_source: &str) -> Vec<SqlFinding> {
        let mut findings = Vec::new();
        let cleaned = strip_sql_comments_preserving_lines(sql_source);
        for (stmt, start_line) in split_sql_statements_with_lines(&cleaned) {
            self.analyze_sql_statement(file_path, start_line, &stmt, &mut findings);
        }
        findings
    }

    /// Analyzes a Rust or Python source file for embedded SQL queries (`SQL-01`, `SQL-02`, `SQL-04`)
    /// and 1-hop graph-aware N+1 loop calls (`SQL-03`).
    pub fn analyze_code_file(
        &self,
        pool: &ParserPool,
        file_path: &str,
        source: &str,
        call_graph: Option<&SqlCallGraph<'_>>,
    ) -> Vec<SqlFinding> {
        let mut findings = Vec::new();
        let Some(lang) = SupportedLanguage::from_path(Path::new(file_path)) else {
            return findings;
        };

        let Ok(Ok(parsed)) = pool.with_parser(lang, |p| p.parse(source)) else {
            return findings;
        };

        let src_bytes = source.as_bytes();
        let root = parsed.tree.root_node();

        // 1. Embedded SQL strings -> SQL-01, SQL-02, SQL-04
        self.scan_embedded_sql_strings(root, src_bytes, file_path, &mut findings);

        // 2. Loop-body N+1 calls -> SQL-03
        self.scan_loops_for_n_plus_1(root, src_bytes, file_path, 0, call_graph, &mut findings);

        findings
    }

    fn scan_embedded_sql_strings(
        &self,
        node: Node<'_>,
        src: &[u8],
        file_path: &str,
        findings: &mut Vec<SqlFinding>,
    ) {
        let kind = node.kind();
        if kind == "string_literal" || kind == "raw_string_literal" || kind == "string" {
            // Skip Python docstrings / standalone unused string literals (`expression_statement > string`).
            let is_standalone_docstring = kind == "string"
                && node
                    .parent()
                    .is_some_and(|p| p.kind() == "expression_statement");
            if !is_standalone_docstring {
                if let Ok(raw) = node.utf8_text(src) {
                    let unquoted = unquote_code_string(raw);
                    if looks_like_dml_sql(&unquoted) {
                        let line = node.start_position().row + 1;
                        let cleaned = strip_sql_comments_preserving_lines(&unquoted);
                        for (stmt, rel_line) in split_sql_statements_with_lines(&cleaned) {
                            self.analyze_sql_statement(
                                file_path,
                                line + rel_line.saturating_sub(1),
                                &stmt,
                                findings,
                            );
                        }
                    }
                }
            }
            return;
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.scan_embedded_sql_strings(child, src, file_path, findings);
        }
    }

    fn scan_loops_for_n_plus_1(
        &self,
        node: Node<'_>,
        src: &[u8],
        file_path: &str,
        loop_depth: usize,
        call_graph: Option<&SqlCallGraph<'_>>,
        findings: &mut Vec<SqlFinding>,
    ) {
        let kind = node.kind();
        let is_loop = matches!(
            kind,
            "for_expression"
                | "while_expression"
                | "loop_expression"
                | "for_statement"
                | "while_statement"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        );
        let next_depth = if is_loop { loop_depth + 1 } else { loop_depth };

        if loop_depth > 0 && (kind == "call_expression" || kind == "call") {
            let line = node.start_position().row + 1;
            let col = node.start_position().column + 1;
            let call_text = node.utf8_text(src).unwrap_or("");
            if let Some(callee) = extract_callee_name(node, src) {
                let is_direct_sql = is_direct_sql_exec_call(&callee, call_text);
                let is_graph_n_plus_1 = call_graph
                    .map(|g| g.touches_sql_within_1_hop(&callee))
                    .unwrap_or(false);

                if is_direct_sql || is_graph_n_plus_1 {
                    let reason = if is_graph_n_plus_1 && !is_direct_sql {
                        format!(
                            "Potential N+1 query: loop calls `{callee}`, which reaches a SQL_TOUCHES edge within 1 hop"
                        )
                    } else {
                        format!(
                            "Potential N+1 query: loop executes SQL call `{callee}` per iteration"
                        )
                    };
                    findings.push(SqlFinding {
                        rule_id: "SQL-03".to_string(),
                        severity: SqlSeverity::Warning,
                        file_path: file_path.to_string(),
                        line,
                        column: col,
                        table_name: None,
                        message: reason,
                        recommended_fix:
                            "Batch the query outside the loop using WHERE ... IN (...) or a JOIN."
                                .to_string(),
                        confidence: if is_direct_sql {
                            Confidence::Confirmed
                        } else {
                            Confidence::Inferred
                        },
                    });
                }
            }
        }

        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            self.scan_loops_for_n_plus_1(child, src, file_path, next_depth, call_graph, findings);
        }
    }

    /// Analyzes a single SQL DML statement for `SQL-01`, `SQL-02`, and `SQL-04`.
    pub fn analyze_sql_statement(
        &self,
        file_path: &str,
        line: usize,
        stmt: &str,
        findings: &mut Vec<SqlFinding>,
    ) {
        let trimmed = stmt.trim();
        if trimmed.is_empty() {
            return;
        }

        // Skip DDL statements in DML analysis
        let upper = trimmed.to_ascii_uppercase();
        if starts_with_keyword(&upper, "CREATE")
            || starts_with_keyword(&upper, "ALTER")
            || starts_with_keyword(&upper, "DROP")
        {
            return;
        }

        // Only analyze DML statements (WITH / SELECT / UPDATE / DELETE)
        if !starts_with_keyword(&upper, "WITH")
            && !starts_with_keyword(&upper, "SELECT")
            && !starts_with_keyword(&upper, "UPDATE")
            && !starts_with_keyword(&upper, "DELETE")
        {
            return;
        }

        // SQL-02: statement-wide checks (nested subqueries depth >= 3, oversized IN >= 50)
        check_sql_02_global(file_path, line, trimmed, findings);

        // Extract CTEs (`WITH name AS (...)`) and analyze each CTE body + main query
        let mut cte_aliases = HashSet::new();
        let main_query =
            extract_ctes_and_main(trimmed, &mut cte_aliases, &mut |cte_body, known_ctes| {
                self.analyze_dml_core(file_path, line, cte_body, known_ctes, findings);
            });

        self.analyze_dml_core(file_path, line, main_query, &cte_aliases, findings);
    }

    fn analyze_dml_core(
        &self,
        file_path: &str,
        line: usize,
        query: &str,
        cte_aliases: &HashSet<String>,
        findings: &mut Vec<SqlFinding>,
    ) {
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return;
        }
        let upper = trimmed.to_ascii_uppercase();

        // SQL-02: SELECT * and un-WHEREd UPDATE / DELETE
        check_sql_02_query_local(file_path, line, trimmed, &upper, findings);

        // Collect table references & aliases in this query
        let table_map = extract_table_aliases(trimmed);

        // Extract WHERE, JOIN ON, and ORDER BY clauses
        let where_clause = extract_clause_body(
            trimmed,
            "WHERE",
            &[
                "GROUP",
                "HAVING",
                "ORDER",
                "LIMIT",
                "OFFSET",
                "UNION",
                "INTERSECT",
                "EXCEPT",
            ],
        );
        let join_on_clauses = extract_join_on_clauses(trimmed);
        let order_by_clause = extract_clause_body(
            trimmed,
            "ORDER BY",
            &["LIMIT", "OFFSET", "FETCH", "UNION", "INTERSECT", "EXCEPT"],
        );

        // SQL-04 (SARGability) & SQL-01 (Missing leading-column-prefix index)
        if let Some(ref w) = where_clause {
            self.check_predicate_clause(
                file_path,
                line,
                "WHERE",
                w,
                &table_map,
                cte_aliases,
                findings,
            );
        }
        for j in &join_on_clauses {
            self.check_predicate_clause(
                file_path,
                line,
                "JOIN ON",
                j,
                &table_map,
                cte_aliases,
                findings,
            );
        }
        if let Some(ref ob) = order_by_clause {
            self.check_order_by_clause(file_path, line, ob, &table_map, cte_aliases, findings);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn check_predicate_clause(
        &self,
        file_path: &str,
        line: usize,
        clause_name: &str,
        clause_body: &str,
        table_map: &TableAliasMap,
        cte_aliases: &HashSet<String>,
        findings: &mut Vec<SqlFinding>,
    ) {
        // 1. SQL-04: Detect function/cast wrappers on indexed columns
        let mut sarg_flagged: HashSet<(String, String)> = HashSet::new();
        for (func_name, inner_arg) in extract_wrapped_expressions(clause_body) {
            for col_ref in extract_column_refs_from_expr(&inner_arg) {
                if let Some((table_name, col_name)) =
                    self.resolve_catalog_column(&col_ref, table_map, cte_aliases)
                {
                    if let Some(schema) = self.catalog.tables.get(&table_name) {
                        if schema.is_column_indexed(&col_name)
                            && sarg_flagged.insert((table_name.clone(), col_name.clone()))
                        {
                            findings.push(SqlFinding {
                                rule_id: "SQL-04".to_string(),
                                severity: SqlSeverity::Warning,
                                file_path: file_path.to_string(),
                                line,
                                column: 1,
                                table_name: Some(table_name.clone()),
                                message: format!(
                                    "Non-SARGable {clause_name} predicate: `{func_name}(...)` wraps indexed column `{table_name}.{col_name}`"
                                ),
                                recommended_fix: format!(
                                    "Rewrite `{func_name}({col_name})` to a SARGable predicate or create an expression index."
                                ),
                                confidence: Confidence::Confirmed,
                            });
                        }
                    }
                }
            }
        }

        // 2. SQL-01: Collect all non-wrapped column refs per table in this clause
        let mut cols_by_table: HashMap<String, Vec<String>> = HashMap::new();
        let stripped_of_wrappers = strip_function_calls_for_sql01(clause_body);
        for col_ref in extract_column_refs_from_expr(&stripped_of_wrappers) {
            if let Some((table_name, col_name)) =
                self.resolve_catalog_column(&col_ref, table_map, cte_aliases)
            {
                if sarg_flagged.contains(&(table_name.clone(), col_name.clone())) {
                    continue;
                }
                cols_by_table.entry(table_name).or_default().push(col_name);
            }
        }

        for (table_name, cols) in cols_by_table {
            let Some(schema) = self.catalog.tables.get(&table_name) else {
                continue;
            };
            let clause_set: HashSet<String> = cols.iter().cloned().collect();
            let mut reported = HashSet::new();
            for col in cols {
                if !schema.is_column_covered_by_prefix(&col, &clause_set)
                    && reported.insert(col.clone())
                {
                    findings.push(SqlFinding {
                        rule_id: "SQL-01".to_string(),
                        severity: SqlSeverity::Warning,
                        file_path: file_path.to_string(),
                        line,
                        column: 1,
                        table_name: Some(table_name.clone()),
                        message: format!(
                            "Missing leading-column-prefix index on `{table_name}.{col}` used in {clause_name}"
                        ),
                        recommended_fix: format!(
                            "Add an index on `{table_name}({col})` or ensure `{col}` is a covered leading prefix."
                        ),
                        confidence: Confidence::Confirmed,
                    });
                }
            }
        }
    }

    fn check_order_by_clause(
        &self,
        file_path: &str,
        line: usize,
        order_by_body: &str,
        table_map: &TableAliasMap,
        cte_aliases: &HashSet<String>,
        findings: &mut Vec<SqlFinding>,
    ) {
        let mut cols_by_table: HashMap<String, Vec<String>> = HashMap::new();
        for item in split_top_level_commas(order_by_body) {
            for col_ref in extract_column_refs_from_expr(item.trim()) {
                if let Some((table_name, col_name)) =
                    self.resolve_catalog_column(&col_ref, table_map, cte_aliases)
                {
                    cols_by_table.entry(table_name).or_default().push(col_name);
                }
            }
        }

        for (table_name, cols) in cols_by_table {
            let Some(schema) = self.catalog.tables.get(&table_name) else {
                continue;
            };
            let clause_set: HashSet<String> = cols.iter().cloned().collect();
            let mut reported = HashSet::new();
            for col in cols {
                if !schema.is_column_covered_by_prefix(&col, &clause_set)
                    && reported.insert(col.clone())
                {
                    findings.push(SqlFinding {
                        rule_id: "SQL-01".to_string(),
                        severity: SqlSeverity::Warning,
                        file_path: file_path.to_string(),
                        line,
                        column: 1,
                        table_name: Some(table_name.clone()),
                        message: format!(
                            "Missing leading-column-prefix index on `{table_name}.{col}` used in ORDER BY"
                        ),
                        recommended_fix: format!(
                            "Add an index on `{table_name}({col})` to avoid filesort."
                        ),
                        confidence: Confidence::Confirmed,
                    });
                }
            }
        }
    }

    /// Resolves a `(optional_qualifier, col_name)` against `table_map` and `DdlCatalog`,
    /// excluding CTE aliases and `#...` temp tables.
    fn resolve_catalog_column(
        &self,
        col_ref: &(Option<String>, String),
        table_map: &TableAliasMap,
        cte_aliases: &HashSet<String>,
    ) -> Option<(String, String)> {
        let (qual, col_name) = col_ref;
        if let Some(q) = qual {
            let table_name = table_map
                .aliases
                .get(q)
                .cloned()
                .unwrap_or_else(|| q.clone());
            if cte_aliases.contains(&table_name) || table_name.starts_with('#') {
                return None;
            }
            let schema = self.catalog.tables.get(&table_name)?;
            if schema.columns.is_empty() || schema.columns.contains(col_name) {
                return Some((table_name, col_name.clone()));
            }
            return None;
        }

        // Unqualified column: match against real catalog tables referenced in FROM/JOIN
        for table_name in &table_map.tables {
            if cte_aliases.contains(table_name) || table_name.starts_with('#') {
                continue;
            }
            if let Some(schema) = self.catalog.tables.get(table_name) {
                if schema.columns.contains(col_name) {
                    return Some((table_name.clone(), col_name.clone()));
                }
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// SQL-02 Checks
// ---------------------------------------------------------------------------

fn check_sql_02_global(file_path: &str, line: usize, stmt: &str, findings: &mut Vec<SqlFinding>) {
    // 1. Nested subqueries (depth >= 3)
    let depth = max_select_nesting_depth(stmt);
    if depth >= 3 {
        findings.push(SqlFinding {
            rule_id: "SQL-02".to_string(),
            severity: SqlSeverity::Warning,
            file_path: file_path.to_string(),
            line,
            column: 1,
            table_name: None,
            message: format!("Deeply nested SQL subqueries detected (depth {depth} >= 3)"),
            recommended_fix: "Flatten nested subqueries into CTEs (WITH ... AS) or explicit JOINs."
                .to_string(),
            confidence: Confidence::Confirmed,
        });
    }

    // 2. Oversized IN (...) lists (>= 50 items)
    for count in find_oversized_in_lists(stmt) {
        findings.push(SqlFinding {
            rule_id: "SQL-02".to_string(),
            severity: SqlSeverity::Warning,
            file_path: file_path.to_string(),
            line,
            column: 1,
            table_name: None,
            message: format!("Oversized SQL IN (...) list with {count} items (>= 50)"),
            recommended_fix: "Replace large IN lists with a temporary table, VALUES join, or array parameter (= ANY(?)).".to_string(),
            confidence: Confidence::Confirmed,
        });
    }
}

fn check_sql_02_query_local(
    file_path: &str,
    line: usize,
    query: &str,
    upper: &str,
    findings: &mut Vec<SqlFinding>,
) {
    // 1. SELECT * (excluding COUNT(*))
    if has_select_star(query) {
        findings.push(SqlFinding {
            rule_id: "SQL-02".to_string(),
            severity: SqlSeverity::Warning,
            file_path: file_path.to_string(),
            line,
            column: 1,
            table_name: None,
            message: "Avoid `SELECT *`; project only required columns".to_string(),
            recommended_fix: "List explicit column names in the SELECT projection.".to_string(),
            confidence: Confidence::Confirmed,
        });
    }

    // 2. Un-WHEREd UPDATE / DELETE
    if (starts_with_keyword(upper, "UPDATE") || starts_with_keyword(upper, "DELETE"))
        && find_top_level_keyword(query, "WHERE").is_none()
    {
        let op = if starts_with_keyword(upper, "UPDATE") {
            "UPDATE"
        } else {
            "DELETE"
        };
        findings.push(SqlFinding {
            rule_id: "SQL-02".to_string(),
            severity: SqlSeverity::Error,
            file_path: file_path.to_string(),
            line,
            column: 1,
            table_name: None,
            message: format!("Un-WHEREd {op} statement will affect every row in the table"),
            recommended_fix: format!("Add an explicit WHERE clause to this {op} statement."),
            confidence: Confidence::Confirmed,
        });
    }
}

fn has_select_star(query: &str) -> bool {
    let upper = query.to_ascii_uppercase();
    let Some(sel_pos) = find_keyword_case_insensitive(&upper, "SELECT") else {
        return false;
    };
    let after_sel = &query[sel_pos + 6..];
    let proj_end = find_top_level_keyword(after_sel, "FROM").unwrap_or(after_sel.len());
    let projection = &after_sel[..proj_end];

    // Check top-level comma items in projection so COUNT(*) is NOT flagged
    for item in split_top_level_commas(projection) {
        let t = item.trim();
        if t == "*" || t.ends_with(".*") {
            return true;
        }
    }
    false
}

fn max_select_nesting_depth(sql: &str) -> usize {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth: usize = 0;
    let mut select_stack: Vec<usize> = Vec::new();
    let mut max_depth: usize = 0;

    while i < len {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => paren_depth += 1,
            b')' => {
                paren_depth = paren_depth.saturating_sub(1);
                while select_stack.last().is_some_and(|&d| d > paren_depth) {
                    select_stack.pop();
                }
            }
            _ if is_ident_start(b) => {
                let start = i;
                while i < len && is_ident_char(bytes[i]) {
                    i += 1;
                }
                if sql[start..i].eq_ignore_ascii_case("SELECT") {
                    select_stack.push(paren_depth);
                    if select_stack.len() > max_depth {
                        max_depth = select_stack.len();
                    }
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }

    max_depth
}

fn find_oversized_in_lists(sql: &str) -> Vec<usize> {
    let mut results = Vec::new();
    let re = Regex::new(r"(?i)\bIN\s*\(").expect("valid IN regex");
    for m in re.find_iter(sql) {
        let open_paren = m.end() - 1;
        if let Some(close_paren) = find_matching_paren(sql, open_paren) {
            let inner = sql[open_paren + 1..close_paren].trim();
            if inner.is_empty() {
                continue;
            }
            let inner_upper = inner.to_ascii_uppercase();
            if starts_with_keyword(&inner_upper, "SELECT")
                || starts_with_keyword(&inner_upper, "WITH")
            {
                continue;
            }
            let count = split_top_level_commas(inner).len();
            if count >= 50 {
                results.push(count);
            }
        }
    }
    results
}

// ---------------------------------------------------------------------------
// Identifier & Migration Helpers
// ---------------------------------------------------------------------------

/// Parses leading `u64` on `^\d+[_-]` migration filenames.
pub fn parse_migration_prefix(file_name: &str) -> Option<u64> {
    let bytes = file_name.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 || i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'_' || bytes[i] == b'-' {
        file_name[..i].parse::<u64>().ok()
    } else {
        None
    }
}

/// Normalizes a SQL identifier by stripping `"..."`, `` `...` ``, `[...]`, `'...'`
/// per `.`-separated segment and lowercasing.
pub fn normalize_ident(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .split('.')
        .map(strip_ident_quotes)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}

/// Normalizes a SQL table identifier (e.g. `[dbo].[Users]` -> `users`).
pub fn normalize_table_name(raw: &str) -> String {
    let norm = normalize_ident(raw);
    norm.rsplit('.').next().unwrap_or(&norm).to_string()
}

fn strip_ident_quotes(seg: &str) -> String {
    let s = seg.trim();
    let unwrapped = if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('`') && s.ends_with('`') && s.len() >= 2)
        || (s.starts_with('[') && s.ends_with(']') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        &s[1..s.len() - 1]
    } else {
        s
    };
    unwrapped.trim().to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// SQL Tokenization & Clause Parsing Helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Default)]
struct TableAliasMap {
    tables: Vec<String>,
    aliases: HashMap<String, String>,
}

fn extract_table_aliases(query: &str) -> TableAliasMap {
    let mut map = TableAliasMap::default();
    let re = Regex::new(
        r#"(?i)\b(?:FROM|JOIN|UPDATE|INTO)\s+([`"\[\]\w\.#]+)(?:\s+(?:AS\s+)?([`"\[\]\w]+))?"#,
    )
    .expect("valid table alias regex");

    const KEYWORDS: &[&str] = &[
        "WHERE",
        "ON",
        "SET",
        "JOIN",
        "INNER",
        "LEFT",
        "RIGHT",
        "FULL",
        "CROSS",
        "OUTER",
        "GROUP",
        "ORDER",
        "HAVING",
        "LIMIT",
        "OFFSET",
        "UNION",
        "INTERSECT",
        "EXCEPT",
        "VALUES",
        "SELECT",
        "USING",
        "AS",
    ];

    for cap in re.captures_iter(query) {
        let raw_table = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if raw_table.starts_with('(') {
            continue;
        }
        let table_name = normalize_table_name(raw_table);
        if table_name.is_empty() {
            continue;
        }
        if !map.tables.contains(&table_name) {
            map.tables.push(table_name.clone());
        }
        map.aliases.insert(table_name.clone(), table_name.clone());

        if let Some(alias_m) = cap.get(2) {
            let alias_norm = normalize_ident(alias_m.as_str());
            if !alias_norm.is_empty()
                && !KEYWORDS
                    .iter()
                    .any(|kw| kw.eq_ignore_ascii_case(&alias_norm))
            {
                map.aliases.insert(alias_norm, table_name);
            }
        }
    }

    map
}

fn extract_ctes_and_main<'a>(
    stmt: &'a str,
    cte_aliases: &mut HashSet<String>,
    on_cte_body: &mut impl FnMut(&str, &HashSet<String>),
) -> &'a str {
    let trimmed = stmt.trim_start();
    if !starts_with_keyword(&trimmed.to_ascii_uppercase(), "WITH") {
        return trimmed;
    }

    let mut rest = trimmed[4..].trim_start();
    if starts_with_keyword(&rest.to_ascii_uppercase(), "RECURSIVE") {
        rest = rest[9..].trim_start();
    }

    loop {
        let Some((name_raw, after_name)) = split_first_sql_token(rest) else {
            return rest;
        };
        let cte_name = normalize_table_name(name_raw);
        let mut cursor = after_name.trim_start();

        // Optional column list: WITH cte(a, b) AS (...)
        if cursor.starts_with('(') {
            if let Some(close) = find_matching_paren(cursor, 0) {
                cursor = cursor[close + 1..].trim_start();
            }
        }

        if !starts_with_keyword(&cursor.to_ascii_uppercase(), "AS") {
            return trimmed;
        }
        cursor = cursor[2..].trim_start();
        if !cursor.starts_with('(') {
            return trimmed;
        }
        let Some(close) = find_matching_paren(cursor, 0) else {
            return trimmed;
        };
        let body = &cursor[1..close];
        on_cte_body(body, cte_aliases);
        if !cte_name.is_empty() {
            cte_aliases.insert(cte_name);
        }

        cursor = cursor[close + 1..].trim_start();
        if let Some(after_comma) = cursor.strip_prefix(',') {
            rest = after_comma.trim_start();
        } else {
            return cursor;
        }
    }
}

fn extract_clause_body(query: &str, start_kw: &str, stop_kws: &[&str]) -> Option<String> {
    let start_pos = find_top_level_keyword(query, start_kw)?;
    let after = &query[start_pos + start_kw.len()..];
    let mut end = after.len();
    for stop in stop_kws {
        if let Some(pos) = find_top_level_keyword(after, stop) {
            if pos < end {
                end = pos;
            }
        }
    }
    Some(after[..end].trim().to_string())
}

fn extract_join_on_clauses(query: &str) -> Vec<String> {
    let mut clauses = Vec::new();
    let mut offset = 0;
    while let Some(on_rel) = find_top_level_keyword(&query[offset..], "ON") {
        let after = &query[offset + on_rel + 2..];
        let mut end = after.len();
        for stop in &[
            "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "CROSS", "WHERE", "GROUP", "HAVING", "ORDER",
            "LIMIT", "OFFSET", "UNION",
        ] {
            if let Some(pos) = find_top_level_keyword(after, stop) {
                if pos < end {
                    end = pos;
                }
            }
        }
        clauses.push(after[..end].trim().to_string());
        offset += on_rel + 2 + end;
    }
    clauses
}

/// Extracts `(func_name, inner_expr)` pairs for function calls and `CAST(expr AS type)`
/// plus PostgreSQL `col::type` casts.
fn extract_wrapped_expressions(expr: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let func_re = Regex::new(r"(?i)\b([A-Za-z_][A-Za-z0-9_]*)\s*\(").expect("valid func regex");
    const NON_WRAPPER_KWS: &[&str] = &[
        "AND", "OR", "NOT", "IN", "EXISTS", "ANY", "ALL", "SOME", "VALUES", "SELECT",
    ];

    for cap in func_re.captures_iter(expr) {
        let func_name = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        if NON_WRAPPER_KWS
            .iter()
            .any(|kw| kw.eq_ignore_ascii_case(func_name))
        {
            continue;
        }
        let open_paren = cap.get(0).map(|m| m.end() - 1).unwrap_or(0);
        if let Some(close_paren) = find_matching_paren(expr, open_paren) {
            let inner = &expr[open_paren + 1..close_paren];
            let arg = if func_name.eq_ignore_ascii_case("CAST") {
                if let Some(as_pos) = find_keyword_case_insensitive(inner, "AS") {
                    inner[..as_pos].trim().to_string()
                } else {
                    inner.trim().to_string()
                }
            } else {
                inner.trim().to_string()
            };
            results.push((func_name.to_ascii_uppercase(), arg));
        }
    }

    // PostgreSQL `col::type` cast
    let pg_cast_re =
        Regex::new(r#"([`"\[\]\w\.]+)\s*::\s*[A-Za-z_][A-Za-z0-9_]*"#).expect("valid pg cast");
    for cap in pg_cast_re.captures_iter(expr) {
        if let Some(col_m) = cap.get(1) {
            results.push(("CAST".to_string(), col_m.as_str().to_string()));
        }
    }

    results
}

fn strip_function_calls_for_sql01(expr: &str) -> String {
    let mut out = String::with_capacity(expr.len());
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        if is_ident_start(bytes[i]) {
            let start = i;
            while i < len && is_ident_char(bytes[i]) {
                i += 1;
            }
            let ident = &expr[start..i];
            let mut j = i;
            while j < len && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let is_kw = matches!(
                ident.to_ascii_uppercase().as_str(),
                "AND" | "OR" | "NOT" | "IN" | "EXISTS" | "ANY" | "ALL" | "SOME"
            );
            if !is_kw && j < len && bytes[j] == b'(' {
                if let Some(close) = find_matching_paren(expr, j) {
                    out.push(' ');
                    i = close + 1;
                    continue;
                }
            }
            out.push_str(ident);
            continue;
        }
        out.push(bytes[i] as char);
        i += 1;
    }
    out
}

fn extract_column_refs_from_expr(expr: &str) -> Vec<(Option<String>, String)> {
    const SQL_STOP_WORDS: &[&str] = &[
        "AND", "OR", "NOT", "IS", "NULL", "TRUE", "FALSE", "IN", "LIKE", "ILIKE", "SIMILAR", "TO",
        "BETWEEN", "ASC", "DESC", "NULLS", "FIRST", "LAST", "CASE", "WHEN", "THEN", "ELSE", "END",
        "AS", "EXISTS", "ANY", "ALL", "SOME", "ESCAPE", "COLLATE",
    ];

    let mut refs = Vec::new();
    let bytes = expr.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        // Skip string literals
        if b == b'\'' {
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    i += 1;
                    if i < len && bytes[i] == b'\'' {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            continue;
        }
        // Skip bind params like :name, @name, $1
        if b == b':' || b == b'@' || b == b'$' {
            i += 1;
            while i < len && (is_ident_char(bytes[i]) || bytes[i].is_ascii_digit()) {
                i += 1;
            }
            continue;
        }
        // Skip numbers
        if b.is_ascii_digit() {
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            continue;
        }

        if is_ident_start(b) || b == b'"' || b == b'`' || b == b'[' {
            let start = i;
            while i < len {
                let c = bytes[i];
                if is_ident_char(c) || c == b'.' || c == b'"' || c == b'`' || c == b'[' || c == b']'
                {
                    i += 1;
                } else {
                    break;
                }
            }
            let raw = &expr[start..i];
            if SQL_STOP_WORDS
                .iter()
                .any(|kw| kw.eq_ignore_ascii_case(raw.trim()))
            {
                continue;
            }
            let norm = normalize_ident(raw);
            if norm.is_empty() {
                continue;
            }
            if let Some((q, c)) = norm.rsplit_once('.') {
                refs.push((Some(q.to_string()), c.to_string()));
            } else {
                refs.push((None, norm));
            }
            continue;
        }

        i += 1;
    }

    refs
}

// ---------------------------------------------------------------------------
// Low-level SQL scanning utilities
// ---------------------------------------------------------------------------

fn strip_sql_comments(sql: &str) -> String {
    strip_sql_comments_impl(sql, false)
}

fn strip_sql_comments_preserving_lines(sql: &str) -> String {
    strip_sql_comments_impl(sql, true)
}

fn strip_sql_comments_impl(sql: &str, preserve_newlines: bool) -> String {
    let mut out = String::with_capacity(sql.len());
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let b = bytes[i];
        if in_single {
            out.push(b as char);
            if b == b'\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            out.push(b as char);
            if b == b'"' {
                in_double = false;
            }
            i += 1;
            continue;
        }
        if b == b'\'' {
            in_single = true;
            out.push('\'');
            i += 1;
        } else if b == b'"' {
            in_double = true;
            out.push('"');
            i += 1;
        } else if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if preserve_newlines && i < len && bytes[i] == b'\n' {
                out.push('\n');
                i += 1;
            }
        } else if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if preserve_newlines && bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(len);
            out.push(' ');
        } else {
            out.push(b as char);
            i += 1;
        }
    }
    out
}

fn split_sql_statements(sql: &str) -> Vec<String> {
    split_sql_statements_with_lines(sql)
        .into_iter()
        .map(|(s, _)| s)
        .collect()
}

fn split_sql_statements_with_lines(sql: &str) -> Vec<(String, usize)> {
    let mut stmts = Vec::new();
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut start = 0;
    let mut line = 1usize;
    let mut stmt_start_line = 1usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut paren_depth = 0usize;

    for i in 0..len {
        let b = bytes[i];
        if b == b'\n' {
            line += 1;
        }
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => paren_depth += 1,
            b')' => paren_depth = paren_depth.saturating_sub(1),
            b';' if paren_depth == 0 => {
                let s = sql[start..i].trim();
                if !s.is_empty() {
                    stmts.push((s.to_string(), stmt_start_line));
                }
                start = i + 1;
                stmt_start_line = line;
            }
            _ => {}
        }
        if start == i && b.is_ascii_whitespace() {
            start = i + 1;
            stmt_start_line = line;
        }
    }

    if start < len {
        let s = sql[start..].trim();
        if !s.is_empty() {
            stmts.push((s.to_string(), stmt_start_line));
        }
    }

    stmts
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    for (i, &b) in bytes.iter().enumerate() {
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if start <= s.len() {
        parts.push(&s[start..]);
    }
    parts
}

fn find_matching_paren(s: &str, open_idx: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(open_idx) != Some(&b'(') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    for (i, &b) in bytes.iter().enumerate().skip(open_idx) {
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn starts_with_keyword(upper: &str, kw: &str) -> bool {
    let t = upper.trim_start();
    if !t.starts_with(kw) {
        return false;
    }
    t.as_bytes()
        .get(kw.len())
        .is_none_or(|b| !is_ident_char(*b))
}

fn has_word(upper: &str, word: &str) -> bool {
    let bytes = upper.as_bytes();
    let wbytes = word.as_bytes();
    let mut i = 0;
    while i + wbytes.len() <= bytes.len() {
        if &bytes[i..i + wbytes.len()] == wbytes {
            let left_ok = i == 0 || !is_ident_char(bytes[i - 1]);
            let right_ok =
                i + wbytes.len() == bytes.len() || !is_ident_char(bytes[i + wbytes.len()]);
            if left_ok && right_ok {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn contains_keyword_sequence(upper: &str, kws: &[&str]) -> bool {
    let tokens: Vec<&str> = upper.split_whitespace().collect();
    if tokens.len() < kws.len() {
        return false;
    }
    tokens.windows(kws.len()).any(|w| w == kws)
}

fn is_create_index_header(upper: &str) -> bool {
    starts_with_keyword(upper, "CREATE") && has_word(upper, "INDEX") && has_word(upper, "ON")
}

fn is_index_ddl_statement(stmt: &str) -> bool {
    let upper = stmt.trim().to_ascii_uppercase();
    is_create_index_header(&upper)
        || (starts_with_keyword(&upper, "DROP") && has_word(&upper, "INDEX"))
}

fn find_keyword_case_insensitive(s: &str, kw: &str) -> Option<usize> {
    let upper = s.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let kbytes = kw.as_bytes();
    for i in 0..=bytes.len().saturating_sub(kbytes.len()) {
        if &bytes[i..i + kbytes.len()] == kbytes {
            let left_ok = i == 0 || !is_ident_char(bytes[i - 1]);
            let right_ok =
                i + kbytes.len() == bytes.len() || !is_ident_char(bytes[i + kbytes.len()]);
            if left_ok && right_ok {
                return Some(i);
            }
        }
    }
    None
}

fn find_top_level_keyword(s: &str, kw: &str) -> Option<usize> {
    let upper = s.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let kbytes = kw.as_bytes();
    let mut depth = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    for i in 0..bytes.len() {
        let b = bytes[i];
        if in_single {
            if b == b'\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if b == b'"' {
                in_double = false;
            }
            continue;
        }
        match b {
            b'\'' => in_single = true,
            b'"' => in_double = true,
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0
                && i + kbytes.len() <= bytes.len()
                && &bytes[i..i + kbytes.len()] == kbytes =>
            {
                let left_ok = i == 0 || !is_ident_char(bytes[i - 1]);
                let right_ok =
                    i + kbytes.len() == bytes.len() || !is_ident_char(bytes[i + kbytes.len()]);
                if left_ok && right_ok {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn split_first_sql_token(s: &str) -> Option<(&str, &str)> {
    let t = s.trim_start();
    if t.is_empty() {
        return None;
    }
    let bytes = t.as_bytes();
    let mut i = 0;
    let mut in_bracket = false;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if in_bracket {
            if b == b']' {
                in_bracket = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'`' | b'\'' => {
                in_quote = Some(b);
                i += 1;
            }
            b'[' => {
                in_bracket = true;
                i += 1;
            }
            c if c.is_ascii_whitespace() || c == b'(' || c == b',' || c == b';' => break,
            _ => i += 1,
        }
    }

    Some((&t[..i], t[i..].trim_start()))
}

fn extract_identifier_after_table_kw(header: &str) -> Option<String> {
    let pos = find_keyword_case_insensitive(header, "TABLE")?;
    let mut rest = header[pos + 5..].trim_start();
    if starts_with_keyword(&rest.to_ascii_uppercase(), "IF NOT EXISTS") {
        rest = rest["IF NOT EXISTS".len()..].trim_start();
    }
    let (tok, _) = split_first_sql_token(rest)?;
    Some(tok.to_string())
}

fn is_table_constraint_item(item_upper: &str) -> bool {
    starts_with_keyword(item_upper, "CONSTRAINT")
        || starts_with_keyword(item_upper, "PRIMARY")
        || starts_with_keyword(item_upper, "UNIQUE")
        || starts_with_keyword(item_upper, "FOREIGN")
        || starts_with_keyword(item_upper, "CHECK")
        || starts_with_keyword(item_upper, "INDEX")
        || starts_with_keyword(item_upper, "KEY")
}

fn extract_constraint_name(item: &str) -> Option<String> {
    let upper = item.to_ascii_uppercase();
    if starts_with_keyword(&upper, "CONSTRAINT") {
        let rest = item[10..].trim_start();
        let (name_raw, _) = split_first_sql_token(rest)?;
        let norm = normalize_ident(name_raw);
        if !norm.is_empty() {
            return Some(norm);
        }
    }
    None
}

fn extract_paren_column_list(item: &str) -> Option<Vec<String>> {
    let open = item.find('(')?;
    let close = find_matching_paren(item, open)?;
    let inner = &item[open + 1..close];
    let cols: Vec<String> = split_top_level_commas(inner)
        .into_iter()
        .filter_map(|c| {
            let (tok, _) = split_first_sql_token(c.trim())?;
            let norm = normalize_ident(tok);
            if norm.is_empty() {
                None
            } else {
                Some(norm)
            }
        })
        .collect();
    if cols.is_empty() {
        None
    } else {
        Some(cols)
    }
}

fn extract_index_name_from_create_index(header_before_on: &str) -> Option<String> {
    let idx_pos = find_keyword_case_insensitive(header_before_on, "INDEX")?;
    let mut rest = header_before_on[idx_pos + 5..].trim_start();
    if starts_with_keyword(&rest.to_ascii_uppercase(), "CONCURRENTLY") {
        rest = rest["CONCURRENTLY".len()..].trim_start();
    }
    if starts_with_keyword(&rest.to_ascii_uppercase(), "IF NOT EXISTS") {
        rest = rest["IF NOT EXISTS".len()..].trim_start();
    }
    let (tok, _) = split_first_sql_token(rest)?;
    let norm = normalize_ident(tok);
    if norm.is_empty() {
        None
    } else {
        Some(norm)
    }
}

fn unquote_code_string(raw: &str) -> String {
    let s = raw.trim();
    if s.starts_with("r#\"") && s.ends_with("\"#") && s.len() >= 5 {
        return s[3..s.len() - 2].to_string();
    }
    if s.starts_with("r\"") && s.ends_with('"') && s.len() >= 3 {
        return s[2..s.len() - 1].to_string();
    }
    if (s.starts_with("\"\"\"") && s.ends_with("\"\"\"") && s.len() >= 6)
        || (s.starts_with("'''") && s.ends_with("'''") && s.len() >= 6)
    {
        return s[3..s.len() - 3].to_string();
    }
    if (s.starts_with('"') && s.ends_with('"') && s.len() >= 2)
        || (s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2)
    {
        return s[1..s.len() - 1].to_string();
    }
    s.to_string()
}

fn looks_like_dml_sql(s: &str) -> bool {
    let upper = s.trim_start().to_ascii_uppercase();
    if (starts_with_keyword(&upper, "SELECT") && has_word(&upper, "FROM"))
        || (starts_with_keyword(&upper, "WITH") && has_word(&upper, "SELECT"))
    {
        return true;
    }

    let mut tokens = upper.split_whitespace();
    let Some(first) = tokens.next() else {
        return false;
    };
    if first == "DELETE" {
        // Require `DELETE FROM <table>` (or `DELETE [LOW_PRIORITY|QUICK|IGNORE] FROM <table>`).
        let mut t = tokens.next();
        while matches!(t, Some("LOW_PRIORITY" | "QUICK" | "IGNORE")) {
            t = tokens.next();
        }
        return t == Some("FROM") && tokens.next().is_some();
    }
    if first == "UPDATE" {
        // Require `UPDATE [OR ...] <table> SET ...` (single table token before SET, not English prose).
        let mut t = tokens.next();
        if t == Some("OR") {
            let _ = tokens.next();
            t = tokens.next();
        }
        return t.is_some() && tokens.next() == Some("SET");
    }
    false
}

fn extract_callee_name(call_node: Node<'_>, src: &[u8]) -> Option<String> {
    let func_node = call_node
        .child_by_field_name("function")
        .or_else(|| call_node.child(0))?;
    let text = func_node.utf8_text(src).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    // Extract leaf method/function name for `self.fetch_user` / `repo::fetch_user`
    let leaf = text
        .rsplit(['.', ':'])
        .find(|s| !s.is_empty())
        .unwrap_or(text);
    Some(leaf.to_string())
}

fn is_direct_sql_exec_call(callee: &str, full_call: &str) -> bool {
    let lower_callee = callee.to_ascii_lowercase();
    let is_exec_name = matches!(
        lower_callee.as_str(),
        "execute"
            | "executemany"
            | "executescript"
            | "query"
            | "query_one"
            | "query_as"
            | "fetch_one"
            | "fetch_all"
            | "fetch_optional"
            | "raw"
            | "exec_sql"
    );
    if !is_exec_name {
        return false;
    }
    let upper_call = full_call.to_ascii_uppercase();
    upper_call.contains("SELECT ")
        || upper_call.contains("INSERT ")
        || upper_call.contains("UPDATE ")
        || upper_call.contains("DELETE ")
        || upper_call.contains("WITH ")
}
