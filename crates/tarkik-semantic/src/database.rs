//! Database schema, Python ORM / Pydantic data model, SQL query, and schema correlation engine.
//!
//! Prioritizes Python (`SQLAlchemy`, `Django ORM`, `Pydantic`, `SQLModel`, raw SQL)
//! and Rust (`CREATE TABLE` DDL, `rusqlite`/`sqlx` queries, typed DB structs).
//! Strictly follows Principle 5: unknown tables/columns stay explicitly `Unresolved`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tarkik_core::{Confidence, FileId, SymbolId};
use tarkik_language::SupportedLanguage;
use tarkik_parser::ParsedFile;
use tree_sitter::Node;

use crate::analyzer::SemanticFileSummary;

const MAX_AST_DEPTH: usize = 64;

/// Source framework or syntax that defines a data schema / table.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaKind {
    /// Raw SQL `CREATE TABLE` DDL.
    SqlTable,
    /// SQLAlchemy ORM declarative model.
    SqlAlchemyModel,
    /// Django `models.Model` class.
    DjangoModel,
    /// Pydantic `BaseModel` schema.
    PydanticSchema,
    /// SQLModel combined Pydantic + SQLAlchemy table/model.
    SqlModel,
    /// Rust struct annotated for DB row mapping / schema serialization.
    RustStruct,
}

/// A single column or field within a extracted schema or data model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaField {
    /// Attribute or field name in code.
    pub name: String,
    /// Underlying database column name.
    pub column_name: String,
    /// Language-level type annotation (e.g. `int`, `Optional[str]`, `Option<i64>`).
    pub field_type: Option<String>,
    /// Underlying SQL column type if known (e.g. `INTEGER`, `VARCHAR(255)`).
    pub sql_type: Option<String>,
    /// True if column/field permits `NULL` or `None`.
    pub nullable: bool,
    /// True if column is part of primary key.
    pub primary_key: bool,
    /// Foreign key target reference if declared (e.g. `users.id`).
    pub foreign_key: Option<String>,
    /// Default value expression if specified.
    pub default_value: Option<String>,
    /// True when column has a `UNIQUE` constraint.
    pub unique: bool,
}

/// Extracted database table, ORM model, or Pydantic data schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaModel {
    /// Deterministic schema identifier assigned during ingestion/correlation.
    pub id: u64,
    /// Class, struct, or table identifier name.
    pub name: String,
    /// Database table name (`__tablename__`, `Meta.db_table`, or SQL table name).
    pub table_name: Option<String>,
    /// Origin framework/kind of this schema.
    pub kind: SchemaKind,
    /// Source file containing the definition.
    pub file_id: FileId,
    /// Linked symbol ID in `SymbolTable` when declared as a Python class or Rust struct.
    pub symbol_id: Option<SymbolId>,
    /// 1-based starting line number.
    pub line: u32,
    /// Ordered list of fields/columns on this model.
    pub fields: Vec<SchemaField>,
    /// Field or model validation rules attached to this schema (e.g. `@field_validator`, `#[validate(...)]`).
    pub validation_rules: Vec<ValidationRule>,
}

/// Individual validation rule or validator method attached to a data schema or model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationRule {
    /// Target attribute, field, or model level (e.g. `"email"`, `"otp_code"`, `"@model"`).
    pub target: String,
    /// Function or method name executing the check (e.g. `"validate_email"`).
    pub validator_name: String,
    /// Rule expression or decorator (e.g. `@field_validator("email")` or `#[validate(email)]`).
    pub rule_expression: String,
    /// 1-based line number of validator definition.
    pub line: u32,
}

/// Classification of a database or ORM operation detected inside a function.
#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DbOperationKind {
    /// Raw SQL `SELECT` read.
    Select,
    /// Raw SQL `INSERT` write.
    Insert,
    /// Raw SQL `UPDATE` write.
    Update,
    /// Raw SQL `DELETE` write.
    Delete,
    /// Raw SQL `CREATE TABLE` / DDL statement.
    Ddl,
    /// ORM read query (`session.query(Model)`, `select(Model)`, `Model.objects.filter(...)`).
    OrmQuery,
    /// ORM create (`session.add(Model(...))`, `Model.objects.create(...)`).
    OrmCreate,
    /// ORM update (`.update(...)`).
    OrmUpdate,
    /// ORM delete (`.delete(...)`).
    OrmDelete,
}

impl DbOperationKind {
    /// Returns true if the operation mutates database state.
    pub const fn is_write(self) -> bool {
        matches!(
            self,
            Self::Insert
                | Self::Update
                | Self::Delete
                | Self::Ddl
                | Self::OrmCreate
                | Self::OrmUpdate
                | Self::OrmDelete
        )
    }
}

/// Expected column or field shape produced or accepted by a query according to its schema.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedFieldShape {
    /// Column or field name.
    pub name: String,
    /// Expected type from schema/ORM/SQL DDL.
    pub field_type: Option<String>,
    /// True if null/None is valid.
    pub nullable: bool,
    /// Default value if omitted or defaulted in DB.
    pub default_value: Option<String>,
    /// Constraint summary (e.g. `PK`, `FK -> users.id`, `UNIQUE`, `REQUIRED_ON_INSERT`).
    pub constraint: Option<String>,
    /// Confidence that this expected shape accurately reflects runtime DB data.
    pub confidence: Confidence,
}

/// Database query or ORM operation executed within a function (or module top-level).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DbOperation {
    /// Operation classification.
    pub kind: DbOperationKind,
    /// Target table or model identifier parsed from the query or ORM call.
    pub table_or_model: String,
    /// Matched schema model ID after repository-wide correlation.
    pub matched_schema_id: Option<u64>,
    /// Matched schema/model name after correlation.
    pub matched_schema_name: Option<String>,
    /// Compact raw SQL query or ORM expression snippet.
    pub raw_query: String,
    /// Enclosing caller symbol (`None` for module top-level).
    pub caller_symbol: Option<SymbolId>,
    /// File identifier containing this operation.
    pub file_id: FileId,
    /// 1-based line number of the operation.
    pub line: u32,
    /// Columns explicitly projected (`SELECT a, b`) or written (`INSERT INTO tbl (a, b)`), or `["*"]`.
    pub columns: Vec<String>,
    /// Parameter placeholders or bound expressions discovered alongside the call.
    pub bound_parameters: Vec<String>,
    /// Expected input/output shape derived from the matched schema.
    pub expected_data: Vec<ExpectedFieldShape>,
    /// Explicit static confidence (`Confirmed`, `Inferred`, or `Unresolved`).
    pub confidence: Confidence,
}

/// Per-file database schemas and operations extracted before repository-wide correlation.
#[derive(Debug, Clone, Default)]
pub struct FileDatabaseExtraction {
    /// Schemas, ORM models, Pydantic models, and DDL tables found in this file.
    pub schemas: Vec<SchemaModel>,
    /// Raw SQL queries and ORM calls found inside functions in this file.
    pub operations: Vec<DbOperation>,
}

/// Extracts schemas (SQLAlchemy, Django ORM, Pydantic, Rust DB structs, SQL DDL) and DB operations
/// from a parsed Python or Rust file.
pub fn extract_file_database_artifacts(
    file_id: FileId,
    parsed: &ParsedFile,
    source: &[u8],
    semantic: &SemanticFileSummary,
) -> FileDatabaseExtraction {
    let mut span_to_symbol: HashMap<(usize, usize), SymbolId> =
        HashMap::with_capacity(semantic.symbols.len());
    for sym in &semantic.symbols {
        span_to_symbol.insert(
            (sym.span.start.byte_offset, sym.span.end.byte_offset),
            sym.id,
        );
    }

    let mut fn_spans: Vec<(usize, usize, SymbolId)> = Vec::new();
    for decl in &parsed.declarations {
        if matches!(
            decl.kind,
            tarkik_core::SymbolKind::Function | tarkik_core::SymbolKind::Method
        ) {
            if let Some(&id) =
                span_to_symbol.get(&(decl.span.start.byte_offset, decl.span.end.byte_offset))
            {
                fn_spans.push((decl.span.start.byte_offset, decl.span.end.byte_offset, id));
            }
        }
    }
    fn_spans.sort_unstable_by_key(|(s, e, _)| (*s, *e));

    let mut schemas = Vec::new();
    let mut operations = Vec::new();

    let root = parsed.tree.root_node();
    let mut stack = vec![(root, 0usize)];

    while let Some((node, depth)) = stack.pop() {
        if depth > MAX_AST_DEPTH * 2 {
            continue;
        }
        let kind = node.kind();

        match parsed.language {
            SupportedLanguage::Python => {
                if kind == "class_definition" {
                    let sym_id = span_to_symbol
                        .get(&(node.start_byte(), node.end_byte()))
                        .copied();
                    if let Some(model) = parse_python_schema_class(file_id, sym_id, &node, source) {
                        schemas.push(model);
                    }
                } else if kind == "call" {
                    if let Some(orm_op) = parse_python_orm_call(file_id, &node, source, &fn_spans) {
                        operations.push(orm_op);
                    }
                } else if kind == "string" || kind == "concatenated_string" {
                    // Only inspect outermost string node to avoid duplicate inner string fragments
                    let is_nested = node
                        .parent()
                        .is_some_and(|p| p.kind() == "string" || p.kind() == "concatenated_string");
                    if !is_nested {
                        inspect_string_for_sql(
                            file_id,
                            &node,
                            source,
                            &fn_spans,
                            &mut schemas,
                            &mut operations,
                        );
                    }
                }
            }
            SupportedLanguage::Rust => {
                if kind == "struct_item" {
                    let sym_id = span_to_symbol
                        .get(&(node.start_byte(), node.end_byte()))
                        .copied();
                    if let Some(model) = parse_rust_schema_struct(file_id, sym_id, &node, source) {
                        schemas.push(model);
                    }
                } else if kind == "string_literal" || kind == "raw_string_literal" {
                    inspect_string_for_sql(
                        file_id,
                        &node,
                        source,
                        &fn_spans,
                        &mut schemas,
                        &mut operations,
                    );
                }
            }
            SupportedLanguage::Go
            | SupportedLanguage::TypeScript
            | SupportedLanguage::Tsx
            | SupportedLanguage::JavaScript => {
                if matches!(
                    kind,
                    "string"
                        | "template_string"
                        | "interpreted_string_literal"
                        | "raw_string_literal"
                ) {
                    inspect_string_for_sql(
                        file_id,
                        &node,
                        source,
                        &fn_spans,
                        &mut schemas,
                        &mut operations,
                    );
                }
            }
            SupportedLanguage::Css | SupportedLanguage::Html => {}
        }

        let count = node.child_count();
        for idx in (0..count).rev() {
            if let Some(child) = node.child(idx) {
                stack.push((child, depth + 1));
            }
        }
    }

    FileDatabaseExtraction {
        schemas,
        operations,
    }
}

/// Parses standalone `.sql` files (migrations, `schema.sql`, etc.) for `CREATE TABLE` DDL definitions.
pub fn parse_sql_ddl_document(file_id: FileId, content: &str) -> Vec<SchemaModel> {
    parse_create_table_statements(file_id, None, 1, content)
}

/// Matches extracted database operations across the repository against all discovered schemas,
/// populating `matched_schema_id`, `matched_schema_name`, `expected_data`, and confidence tiers.
pub fn correlate_db_operations(schemas: &mut [SchemaModel], operations: &mut [DbOperation]) {
    // Assign deterministic schema IDs cleanly
    for (idx, schema) in schemas.iter_mut().enumerate() {
        schema.id = (idx as u64) + 1;
    }

    let mut by_table_lower: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_name_lower: HashMap<String, Vec<usize>> = HashMap::new();

    for (idx, s) in schemas.iter().enumerate() {
        by_name_lower
            .entry(s.name.to_ascii_lowercase())
            .or_default()
            .push(idx);
        if let Some(ref tbl) = s.table_name {
            by_table_lower
                .entry(tbl.to_ascii_lowercase())
                .or_default()
                .push(idx);
        }
    }

    for op in operations.iter_mut() {
        let key = normalize_identifier(&op.table_or_model).to_ascii_lowercase();
        let candidates = by_table_lower.get(&key).or_else(|| by_name_lower.get(&key));

        let Some(indices) = candidates else {
            // Principle 5: unknown table stays unresolved; preserve column hints without guessing types
            op.confidence = Confidence::Unresolved;
            op.expected_data = op
                .columns
                .iter()
                .map(|c| ExpectedFieldShape {
                    name: c.clone(),
                    field_type: None,
                    nullable: true,
                    default_value: None,
                    constraint: Some("UNKNOWN_SCHEMA".to_string()),
                    confidence: Confidence::Unresolved,
                })
                .collect();
            continue;
        };

        // Pick primary matching schema (prefer SQL table / SQLAlchemy / Django over generic RustStruct if tied)
        let best_idx = indices
            .iter()
            .copied()
            .min_by_key(|&i| schema_priority(schemas[i].kind))
            .unwrap_or(indices[0]);
        let schema = &schemas[best_idx];

        op.matched_schema_id = Some(schema.id);
        op.matched_schema_name = Some(match &schema.table_name {
            Some(t) => format!("{} ({t})", schema.name),
            None => schema.name.clone(),
        });

        let base_conf = if indices.len() == 1 && op.confidence != Confidence::Inferred {
            Confidence::Confirmed
        } else {
            Confidence::Inferred
        };
        op.confidence = base_conf;

        let mut expected = Vec::with_capacity(schema.fields.len());
        let wants_all = op.columns.is_empty() || op.columns.iter().any(|c| c == "*");

        if wants_all {
            for field in &schema.fields {
                expected.push(ExpectedFieldShape {
                    name: field.column_name.clone(),
                    field_type: field.field_type.clone().or_else(|| field.sql_type.clone()),
                    nullable: field.nullable,
                    default_value: field.default_value.clone(),
                    constraint: format_constraints(field),
                    confidence: base_conf,
                });
            }
        } else {
            for col in &op.columns {
                let clean_col = col
                    .rsplit('.')
                    .next()
                    .unwrap_or(col)
                    .trim_matches('"')
                    .trim_matches('`')
                    .trim_matches('\'');

                if let Some(field) = schema.fields.iter().find(|f| {
                    f.column_name.eq_ignore_ascii_case(clean_col)
                        || f.name.eq_ignore_ascii_case(clean_col)
                }) {
                    expected.push(ExpectedFieldShape {
                        name: field.column_name.clone(),
                        field_type: field.field_type.clone().or_else(|| field.sql_type.clone()),
                        nullable: field.nullable,
                        default_value: field.default_value.clone(),
                        constraint: format_constraints(field),
                        confidence: base_conf,
                    });
                } else {
                    expected.push(ExpectedFieldShape {
                        name: clean_col.to_string(),
                        field_type: None,
                        nullable: true,
                        default_value: None,
                        constraint: Some("UNRESOLVED_COLUMN".to_string()),
                        confidence: Confidence::Unresolved,
                    });
                }
            }

            // On INSERT, surface required columns that weren't explicitly provided in column list
            if matches!(
                op.kind,
                DbOperationKind::Insert | DbOperationKind::OrmCreate
            ) {
                for field in &schema.fields {
                    if !field.nullable
                        && field.default_value.is_none()
                        && !field.primary_key
                        && !op.columns.iter().any(|c| {
                            let bare = c.rsplit('.').next().unwrap_or(c);
                            bare.eq_ignore_ascii_case(&field.column_name)
                                || bare.eq_ignore_ascii_case(&field.name)
                        })
                    {
                        expected.push(ExpectedFieldShape {
                            name: field.column_name.clone(),
                            field_type: field.field_type.clone().or_else(|| field.sql_type.clone()),
                            nullable: false,
                            default_value: None,
                            constraint: Some("REQUIRED_BY_SCHEMA".to_string()),
                            confidence: base_conf,
                        });
                    }
                }
            }
        }

        op.expected_data = expected;
    }
}

fn schema_priority(kind: SchemaKind) -> u8 {
    match kind {
        SchemaKind::SqlAlchemyModel => 0,
        SchemaKind::DjangoModel => 1,
        SchemaKind::SqlModel => 2,
        SchemaKind::SqlTable => 3,
        SchemaKind::PydanticSchema => 4,
        SchemaKind::RustStruct => 5,
    }
}

fn format_constraints(f: &SchemaField) -> Option<String> {
    let mut parts = Vec::new();
    if f.primary_key {
        parts.push("PK".to_string());
    }
    if let Some(ref fk) = f.foreign_key {
        parts.push(format!("FK -> {fk}"));
    }
    if f.unique {
        parts.push("UNIQUE".to_string());
    }
    if !f.nullable && !f.primary_key {
        parts.push("NOT NULL".to_string());
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(", "))
    }
}

fn parse_python_schema_class(
    file_id: FileId,
    symbol_id: Option<SymbolId>,
    class_node: &Node<'_>,
    source: &[u8],
) -> Option<SchemaModel> {
    let name = class_node
        .child_by_field_name("name")
        .and_then(|n| n.utf8_text(source).ok())?
        .trim()
        .to_string();

    let supers_raw = class_node
        .child_by_field_name("superclasses")
        .and_then(|n| n.utf8_text(source).ok())
        .unwrap_or("");

    let body = class_node.child_by_field_name("body")?;
    let body_text = body.utf8_text(source).unwrap_or("");

    let schema_kind = if supers_raw.contains("SQLModel") {
        Some(SchemaKind::SqlModel)
    } else if supers_raw.contains("BaseModel") {
        Some(SchemaKind::PydanticSchema)
    } else if supers_raw.contains("models.Model")
        || (supers_raw.contains("Model") && body_text.contains("models."))
    {
        Some(SchemaKind::DjangoModel)
    } else if supers_raw.contains("Base")
        || supers_raw.contains("DeclarativeBase")
        || supers_raw.contains("db.Model")
        || body_text.contains("__tablename__")
        || body_text.contains("mapped_column(")
        || body_text.contains("Column(")
    {
        Some(SchemaKind::SqlAlchemyModel)
    } else {
        None
    }?;

    let mut table_name: Option<String> = None;
    let mut fields = Vec::new();
    let mut validation_rules = Vec::new();
    let mut dec_rules = Vec::new();
    let mut cursor = body.walk();

    for stmt in body.children(&mut cursor) {
        dec_rules.clear();
        if stmt.kind() == "class_definition" {
            // Check Django `class Meta: db_table = "..."`
            if stmt
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source).ok())
                == Some("Meta")
            {
                if let Some(meta_body) = stmt.child_by_field_name("body") {
                    if let Ok(meta_txt) = meta_body.utf8_text(source) {
                        for line in meta_txt.lines() {
                            if let Some(rhs) = line.trim().strip_prefix("db_table") {
                                if let Some(tbl) = extract_quoted_rhs(rhs) {
                                    table_name = Some(tbl);
                                }
                            }
                        }
                    }
                }
            }
            continue;
        }

        if stmt.kind() == "decorated_definition" {
            let mut fn_name_opt = None;
            let mut stmt_cursor = stmt.walk();
            for child in stmt.children(&mut stmt_cursor) {
                if child.kind() == "decorator" {
                    if let Ok(d_txt) = child.utf8_text(source) {
                        let trimmed = d_txt.trim();
                        if trimmed.contains("validator") || trimmed.contains("validate") {
                            let target = if let Some(q) = extract_quoted(trimmed) {
                                q
                            } else if trimmed.contains("model_validator")
                                || trimmed.contains("root_validator")
                            {
                                "@model".to_string()
                            } else {
                                String::default()
                            };
                            dec_rules.push((
                                target,
                                collapse_ws(trimmed),
                                (child.start_position().row + 1) as u32,
                            ));
                        }
                    }
                } else if child.kind() == "function_definition" {
                    fn_name_opt = child
                        .child_by_field_name("name")
                        .and_then(|n| n.utf8_text(source).ok())
                        .map(|s| s.trim().to_string());
                }
            }
            if let Some(fn_name) = fn_name_opt {
                for (mut target, rule_expr, line) in dec_rules.drain(..) {
                    if target.is_empty() {
                        target = fn_name.clone();
                    }
                    validation_rules.push(ValidationRule {
                        target,
                        validator_name: fn_name.clone(),
                        rule_expression: rule_expr,
                        line,
                    });
                }
            }
            continue;
        }

        if stmt.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = stmt.child(0) else {
            continue;
        };

        if expr.kind() == "assignment" {
            let lhs = expr
                .child_by_field_name("left")
                .and_then(|n| n.utf8_text(source).ok())
                .map(|s| s.trim().to_string());
            let type_ann = expr
                .child_by_field_name("type")
                .and_then(|n| n.utf8_text(source).ok())
                .map(collapse_ws);
            let rhs = expr
                .child_by_field_name("right")
                .and_then(|n| n.utf8_text(source).ok())
                .map(collapse_ws);

            let Some(field_name) = lhs else {
                continue;
            };

            if field_name == "__tablename__" {
                if let Some(ref val) = rhs {
                    if let Some(tbl) = extract_quoted(val) {
                        table_name = Some(tbl);
                    }
                }
                continue;
            }
            if field_name.starts_with('_') || field_name == "model_config" {
                continue;
            }

            if let Some(field) = build_python_field(&field_name, type_ann, rhs, schema_kind) {
                fields.push(field);
            }
        } else if expr.kind() == "type" || expr.kind() == "identifier" {
            // Bare typed field without default value inside Pydantic / dataclass / Typed class
            if let Ok(txt) = expr.utf8_text(source) {
                if let Some((f_name, f_type)) = txt.split_once(':') {
                    let fname = f_name.trim().to_string();
                    let ftype = collapse_ws(f_type);
                    let nullable = ftype.contains("Optional")
                        || ftype.contains("| None")
                        || ftype.contains("None |");
                    fields.push(SchemaField {
                        column_name: fname.clone(),
                        name: fname,
                        field_type: Some(ftype),
                        sql_type: None,
                        nullable,
                        primary_key: false,
                        foreign_key: None,
                        default_value: None,
                        unique: false,
                    });
                }
            }
        } else {
            // Tree-sitter Python often wraps `foo: int` as `expression_statement` -> raw `assignment` or `type`
            if let Ok(raw_stmt) = stmt.utf8_text(source) {
                let line = collapse_ws(raw_stmt);
                if let Some((left, right_part)) = line.split_once(':') {
                    let fname = left.trim();
                    if !fname.is_empty()
                        && !fname.contains(' ')
                        && !fname.starts_with('#')
                        && !fname.starts_with('"')
                    {
                        let (ftype, fdef) = if let Some((t, d)) = right_part.split_once('=') {
                            (Some(collapse_ws(t)), Some(collapse_ws(d)))
                        } else {
                            (Some(collapse_ws(right_part)), None)
                        };
                        if let Some(field) = build_python_field(fname, ftype, fdef, schema_kind) {
                            fields.push(field);
                        }
                    }
                }
            }
        }
    }

    // Default table name conventions when omitted
    if table_name.is_none() {
        table_name = match schema_kind {
            SchemaKind::DjangoModel | SchemaKind::SqlAlchemyModel | SchemaKind::SqlModel => {
                if schema_kind != SchemaKind::SqlModel || supers_raw.contains("table=True") {
                    Some(to_snake_case(&name))
                } else {
                    None
                }
            }
            SchemaKind::PydanticSchema | SchemaKind::SqlTable | SchemaKind::RustStruct => None,
        };
    }

    if fields.is_empty() && table_name.is_none() {
        return None;
    }

    Some(SchemaModel {
        id: 0,
        name,
        table_name,
        kind: schema_kind,
        file_id,
        symbol_id,
        line: (class_node.start_position().row + 1) as u32,
        fields,
        validation_rules,
    })
}

fn build_python_field(
    name: &str,
    type_ann: Option<String>,
    rhs: Option<String>,
    kind: SchemaKind,
) -> Option<SchemaField> {
    if name.starts_with('_') {
        return None;
    }

    let rhs_str = rhs.as_deref().unwrap_or("");
    // Skip pure class-level relationships unless needed? No, relationship metadata is helpful!
    let lower_rhs = rhs_str.to_ascii_lowercase();

    let mut primary_key =
        lower_rhs.contains("primary_key=true") || lower_rhs.contains("primary_key = true");
    let unique = lower_rhs.contains("unique=true") || lower_rhs.contains("unique = true");
    let mut nullable = lower_rhs.contains("nullable=true")
        || lower_rhs.contains("null=true")
        || rhs_str == "None"
        || type_ann
            .as_deref()
            .is_some_and(|t| t.contains("Optional") || t.contains("None"));

    if lower_rhs.contains("nullable=false") || lower_rhs.contains("null=false") || primary_key {
        nullable = false;
    }

    let foreign_key = extract_call_target_kwarg(rhs_str, "ForeignKey(");
    let default_value = extract_default_kwarg(rhs_str).or_else(|| {
        if !rhs_str.is_empty()
            && !rhs_str.contains("Column(")
            && !rhs_str.contains("mapped_column(")
            && !rhs_str.contains("Field(")
            && !rhs_str.contains("models.")
            && !rhs_str.contains("relationship(")
        {
            Some(rhs_str.to_string())
        } else {
            None
        }
    });

    let sql_type = if rhs_str.contains("Column(") || rhs_str.contains("mapped_column(") {
        extract_sqlalchemy_col_type(rhs_str)
    } else if rhs_str.contains("models.") {
        if lower_rhs.contains("autofield") {
            primary_key = true;
        }
        extract_django_field_type(rhs_str)
    } else {
        None
    };

    let field_type = type_ann.or_else(|| sql_type.clone()).or_else(|| {
        if kind == SchemaKind::PydanticSchema {
            Some("Any".to_string())
        } else {
            None
        }
    });

    Some(SchemaField {
        name: name.to_string(),
        column_name: name.to_string(),
        field_type,
        sql_type,
        nullable,
        primary_key,
        foreign_key,
        default_value,
        unique,
    })
}

fn parse_rust_schema_struct(
    file_id: FileId,
    symbol_id: Option<SymbolId>,
    struct_node: &Node<'_>,
    source: &[u8],
) -> Option<SchemaModel> {
    // Look backwards at immediate attribute_item siblings to check if struct is schema/DB-related
    let mut attr_text = String::new();
    let mut prev = struct_node.prev_sibling();
    while let Some(sib) = prev {
        if sib.kind() == "attribute_item" {
            if let Ok(txt) = sib.utf8_text(source) {
                attr_text.push_str(txt);
                attr_text.push('\n');
            }
            prev = sib.prev_sibling();
        } else {
            break;
        }
    }

    let lower_attrs = attr_text.to_ascii_lowercase();
    let is_db_or_schema_struct = lower_attrs.contains("fromrow")
        || lower_attrs.contains("sqlx")
        || lower_attrs.contains("diesel")
        || lower_attrs.contains("sea_orm")
        || lower_attrs.contains("table_name")
        || lower_attrs.contains("serialize")
        || lower_attrs.contains("deserialize");

    if !is_db_or_schema_struct {
        return None;
    }

    let name = struct_node
        .child_by_field_name("name")
        .and_then(|n| n.utf8_text(source).ok())?
        .trim()
        .to_string();

    let table_name = extract_call_target_kwarg(&attr_text, "table_name")
        .or_else(|| extract_quoted_after(&attr_text, "table_name"))
        .or_else(|| extract_quoted_after(&attr_text, "rename"));

    let body = struct_node.child_by_field_name("body")?;
    if body.kind() != "field_declaration_list" {
        return None;
    }

    let mut fields = Vec::new();
    let mut validation_rules = Vec::new();
    let mut cursor = body.walk();
    for child in body.children(&mut cursor) {
        if child.kind() == "field_declaration" {
            let fname = child
                .child_by_field_name("name")
                .and_then(|n| n.utf8_text(source).ok())
                .map(|s| s.trim().to_string());
            let ftype = child
                .child_by_field_name("type")
                .and_then(|n| n.utf8_text(source).ok())
                .map(collapse_ws);

            if let Some(ref fname) = fname {
                let nullable = ftype
                    .as_deref()
                    .is_some_and(|t| t.starts_with("Option<") || t.contains("Option <"));
                fields.push(SchemaField {
                    column_name: fname.clone(),
                    name: fname.clone(),
                    field_type: ftype,
                    sql_type: None,
                    nullable,
                    primary_key: false,
                    foreign_key: None,
                    default_value: None,
                    unique: false,
                });

                if let Ok(f_txt) = child.utf8_text(source) {
                    if f_txt.contains("validate") {
                        validation_rules.push(ValidationRule {
                            target: fname.clone(),
                            validator_name: "validate".to_string(),
                            rule_expression: collapse_ws(f_txt),
                            line: (child.start_position().row + 1) as u32,
                        });
                    }
                }
            }
        }
    }

    if fields.is_empty() {
        return None;
    }

    Some(SchemaModel {
        id: 0,
        name,
        table_name,
        kind: SchemaKind::RustStruct,
        file_id,
        symbol_id,
        line: (struct_node.start_position().row + 1) as u32,
        fields,
        validation_rules,
    })
}

fn inspect_string_for_sql(
    file_id: FileId,
    str_node: &Node<'_>,
    source: &[u8],
    fn_spans: &[(usize, usize, SymbolId)],
    schemas: &mut Vec<SchemaModel>,
    operations: &mut Vec<DbOperation>,
) {
    let Ok(raw_literal) = str_node.utf8_text(source) else {
        return;
    };

    let is_f_string = raw_literal.starts_with("f\"")
        || raw_literal.starts_with("f'")
        || raw_literal.starts_with("fr\"")
        || raw_literal.starts_with("rf\"");
    let unquoted = strip_string_literal(raw_literal);
    let collapsed = collapse_ws(&unquoted);
    if collapsed.len() < 12 {
        return;
    }

    let line = (str_node.start_position().row + 1) as u32;
    let caller_symbol = find_enclosing_symbol(fn_spans, str_node.start_byte(), str_node.end_byte());

    // 1. Check CREATE TABLE DDL statements inside string literals
    let ddl_models = parse_create_table_statements(file_id, caller_symbol, line, &unquoted);
    for ddl in ddl_models {
        operations.push(DbOperation {
            kind: DbOperationKind::Ddl,
            table_or_model: ddl.table_name.clone().unwrap_or_else(|| ddl.name.clone()),
            matched_schema_id: None,
            matched_schema_name: None,
            raw_query: truncate_str(&collapsed, 180),
            caller_symbol,
            file_id,
            line,
            columns: ddl.fields.iter().map(|f| f.column_name.clone()).collect(),
            bound_parameters: Vec::default(),
            expected_data: Vec::default(),
            confidence: Confidence::Confirmed,
        });
        schemas.push(ddl);
    }

    // 2. Check SELECT / INSERT / UPDATE / DELETE SQL queries
    if let Some(mut op) = parse_sql_query(file_id, caller_symbol, line, &collapsed) {
        if is_f_string || raw_literal.contains("{") && raw_literal.contains("}") {
            op.confidence = Confidence::Inferred;
        }
        op.bound_parameters = extract_enclosing_call_bound_params(str_node, source);
        operations.push(op);
    }
}

fn parse_python_orm_call(
    file_id: FileId,
    call_node: &Node<'_>,
    source: &[u8],
    fn_spans: &[(usize, usize, SymbolId)],
) -> Option<DbOperation> {
    let target = call_node.child_by_field_name("function")?;
    let target_text = target.utf8_text(source).ok()?.trim();
    let args_node = call_node.child_by_field_name("arguments")?;
    let args_text = collapse_ws(args_node.utf8_text(source).ok()?);
    let inner_args = args_text
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();

    let caller_symbol =
        find_enclosing_symbol(fn_spans, call_node.start_byte(), call_node.end_byte());
    let line = (call_node.start_position().row + 1) as u32;
    let raw_call = truncate_str(&collapse_ws(call_node.utf8_text(source).ok()?), 160);

    // Django ORM: Model.objects.filter(...) / .get(...) / .create(...) / .all() / .delete()
    if let Some((prefix, method)) = target_text.rsplit_once(".objects.") {
        let model_name = prefix
            .rsplit('.')
            .next()
            .unwrap_or(prefix)
            .trim()
            .to_string();
        if is_valid_ident(&model_name) {
            let kind = match method {
                "create" | "get_or_create" | "bulk_create" => DbOperationKind::OrmCreate,
                "update" | "update_or_create" | "bulk_update" => DbOperationKind::OrmUpdate,
                "delete" => DbOperationKind::OrmDelete,
                _ => DbOperationKind::OrmQuery,
            };
            return Some(DbOperation {
                kind,
                table_or_model: model_name,
                matched_schema_id: None,
                matched_schema_name: None,
                raw_query: raw_call,
                caller_symbol,
                file_id,
                line,
                columns: vec!["*".to_string()],
                bound_parameters: if inner_args.is_empty() {
                    Vec::new()
                } else {
                    vec![truncate_str(inner_args, 100)]
                },
                expected_data: Vec::new(),
                confidence: Confidence::Confirmed,
            });
        }
    }

    // SQLAlchemy 2.0 / 1.4 patterns: session.query(Model), select(Model), insert(Model), update(Model), delete(Model), session.add(Model(...))
    let tail_method = target_text.rsplit('.').next().unwrap_or(target_text);
    match tail_method {
        "query" | "select" if target_text.ends_with(".query") || target_text == "select" => {
            let first_arg = inner_args.split(',').next().unwrap_or("").trim();
            let model_name = first_arg
                .split('(')
                .next()
                .unwrap_or("")
                .split('.')
                .next()
                .unwrap_or("")
                .trim();
            if is_pascal_case_model(model_name) {
                return Some(DbOperation {
                    kind: DbOperationKind::OrmQuery,
                    table_or_model: model_name.to_string(),
                    matched_schema_id: None,
                    matched_schema_name: None,
                    raw_query: raw_call,
                    caller_symbol,
                    file_id,
                    line,
                    columns: vec!["*".to_string()],
                    bound_parameters: Vec::new(),
                    expected_data: Vec::new(),
                    confidence: Confidence::Inferred,
                });
            }
        }
        "add" if target_text.contains("session") || target_text.contains("db") => {
            if let Some(model_name) = inner_args.split('(').next().map(str::trim) {
                if is_pascal_case_model(model_name) {
                    return Some(DbOperation {
                        kind: DbOperationKind::OrmCreate,
                        table_or_model: model_name.to_string(),
                        matched_schema_id: None,
                        matched_schema_name: None,
                        raw_query: raw_call,
                        caller_symbol,
                        file_id,
                        line,
                        columns: vec!["*".to_string()],
                        bound_parameters: vec![truncate_str(inner_args, 100)],
                        expected_data: Vec::new(),
                        confidence: Confidence::Inferred,
                    });
                }
            }
        }
        _ => {}
    }

    None
}

fn parse_create_table_statements(
    file_id: FileId,
    symbol_id: Option<SymbolId>,
    base_line: u32,
    text: &str,
) -> Vec<SchemaModel> {
    let mut results = Vec::new();
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0usize;

    while let Some(pos) = lower
        .get(search_from..)
        .and_then(|s| s.find("create table"))
    {
        let abs_pos = search_from + pos;
        let line_offset = text
            .get(..abs_pos)
            .map(|s| s.bytes().filter(|&b| b == b'\n').count() as u32)
            .unwrap_or(0);
        let Some(rest) = text.get(abs_pos..) else {
            break;
        };

        // Find opening '(' of column definition block
        let Some(open_paren) = rest.find('(') else {
            search_from = abs_pos + 12;
            continue;
        };

        if open_paren < 12 {
            search_from = abs_pos + 12;
            continue;
        }

        let Some(header) = rest.get(12..open_paren) else {
            search_from = abs_pos + 12;
            continue;
        };
        let header_clean = collapse_ws(header);
        let tbl_raw = header_clean
            .trim_start_matches(|c: char| !c.is_alphanumeric() && c != '_' && c != '"' && c != '`')
            .split_whitespace()
            .find(|tok| {
                let tl = tok.to_ascii_lowercase();
                tl != "if" && tl != "not" && tl != "exists"
            })
            .unwrap_or("");
        let table_name = normalize_identifier(tbl_raw);
        if table_name.is_empty() {
            search_from = abs_pos + 12;
            continue;
        }

        // Balance parentheses safely
        let mut depth = 0i32;
        let mut close_paren = None;
        if let Some(after_open) = rest.get(open_paren..) {
            for (i, ch) in after_open.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            close_paren = Some(open_paren + i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }

        let Some(end_idx) = close_paren else {
            search_from = abs_pos + open_paren + 1;
            continue;
        };

        let Some(body) = rest.get(open_paren + 1..end_idx) else {
            search_from = abs_pos + 12;
            continue;
        };
        let fields = parse_sql_column_defs(body);

        results.push(SchemaModel {
            id: 0,
            name: table_name.clone(),
            table_name: Some(table_name),
            kind: SchemaKind::SqlTable,
            file_id,
            symbol_id,
            line: base_line + line_offset,
            fields,
            validation_rules: Default::default(),
        });

        search_from = abs_pos + end_idx + 1;
    }

    results
}

fn parse_sql_column_defs(body: &str) -> Vec<SchemaField> {
    let mut fields = Vec::new();

    for entry in split_top_level_commas(body) {
        let trimmed = collapse_ws(&entry);
        if trimmed.is_empty() || trimmed.starts_with("--") {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("primary key")
            || lower.starts_with("foreign key")
            || lower.starts_with("unique")
            || lower.starts_with("constraint")
            || lower.starts_with("check")
        {
            continue;
        }

        let mut tokens = trimmed.split_whitespace();
        let Some(col_raw) = tokens.next() else {
            continue;
        };
        let col_name = normalize_identifier(col_raw);
        if col_name.is_empty() {
            continue;
        }

        let col_type = tokens.next().map(|t| t.trim_end_matches(',').to_string());
        let primary_key = lower.contains("primary key");
        let nullable = !lower.contains("not null") && !primary_key;
        let unique = lower.contains("unique");

        let default_value = extract_sql_keyword_value(&trimmed, "default");
        let foreign_key = extract_sql_references(&trimmed);

        fields.push(SchemaField {
            name: col_name.clone(),
            column_name: col_name,
            field_type: col_type.clone(),
            sql_type: col_type,
            nullable,
            primary_key,
            foreign_key,
            default_value,
            unique,
        });
    }

    fields
}

/// Scans for a top-level SQL keyword outside of string literals and parentheses.
fn find_top_level_keyword(input: &str, keyword: &str) -> Option<(usize, usize)> {
    let mut depth = 0i32;
    let mut in_single = false;
    let mut in_double = false;
    let kw_len = keyword.len();
    let mut prev_char = ' ';

    for (i, ch) in input.char_indices() {
        match ch {
            '\'' if !in_double => {
                in_single = !in_single;
                prev_char = '\'';
            }
            '"' if !in_single => {
                in_double = !in_double;
                prev_char = '"';
            }
            '(' if !in_single && !in_double => {
                depth += 1;
                prev_char = '(';
            }
            ')' if !in_single && !in_double => {
                depth = (depth - 1).max(0);
                prev_char = ')';
            }
            _ => {
                if depth == 0 && !in_single && !in_double {
                    let prev_ok = prev_char.is_whitespace() || prev_char == '(' || prev_char == ',';
                    if prev_ok {
                        if let Some(sub) = input.get(i..i + kw_len) {
                            if sub.eq_ignore_ascii_case(keyword) {
                                let next_char =
                                    input.get(i + kw_len..).and_then(|rem| rem.chars().next());
                                let next_ok = match next_char {
                                    None => true,
                                    Some(c) => {
                                        c.is_whitespace()
                                            || c == '('
                                            || c == ';'
                                            || c == ','
                                            || c == ')'
                                    }
                                };
                                if next_ok {
                                    return Some((i, i + kw_len));
                                }
                            }
                        }
                    }
                }
                prev_char = ch;
            }
        }
    }
    None
}

fn parse_sql_query(
    file_id: FileId,
    caller_symbol: Option<SymbolId>,
    line: u32,
    sql: &str,
) -> Option<DbOperation> {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower_trimmed = trimmed.to_ascii_lowercase();

    if lower_trimmed.starts_with("select") {
        let next_char = trimmed.get(6..).and_then(|s| s.chars().next());
        if next_char.map(|c| c.is_whitespace()).unwrap_or(false) {
            let after_select = trimmed.get(6..)?.trim_start();
            if let Some((from_start, from_end)) = find_top_level_keyword(after_select, "from") {
                let select_part = after_select.get(..from_start)?.trim();
                let after_from = after_select.get(from_end..)?.trim();
                let table_raw = after_from.split_whitespace().next()?;
                let table = normalize_identifier(table_raw);
                if table.is_empty() || table.starts_with('(') {
                    return None;
                }
                let columns = split_top_level_commas(select_part)
                    .into_iter()
                    .filter_map(|c| {
                        let c_trim = c.trim();
                        if c_trim.is_empty() {
                            None
                        } else {
                            // Strip trailing `AS alias` if present so column maps cleanly to schema
                            let lower_c = c_trim.to_ascii_lowercase();
                            let bare = if let Some(idx) = lower_c.find(" as ") {
                                c_trim.get(..idx).map(|s| s.trim()).unwrap_or(c_trim)
                            } else {
                                c_trim
                            };
                            Some(bare.to_string())
                        }
                    })
                    .collect();

                return Some(DbOperation {
                    kind: DbOperationKind::Select,
                    table_or_model: table,
                    matched_schema_id: None,
                    matched_schema_name: None,
                    raw_query: truncate_str(sql, 200),
                    caller_symbol,
                    file_id,
                    line,
                    columns,
                    bound_parameters: Vec::new(),
                    expected_data: Vec::new(),
                    confidence: Confidence::Confirmed,
                });
            }
        }
    }

    if lower_trimmed.starts_with("insert") {
        let next_char = trimmed.get(6..).and_then(|s| s.chars().next());
        if next_char.map(|c| c.is_whitespace()).unwrap_or(false) {
            let after_insert = trimmed.get(6..)?.trim_start();
            if let Some((_, into_end)) = find_top_level_keyword(after_insert, "into") {
                let after_into = after_insert.get(into_end..)?.trim_start();
                let table_end = after_into
                    .find(|c: char| c.is_whitespace() || c == '(')
                    .unwrap_or(after_into.len());
                let table_raw = after_into.get(..table_end).unwrap_or("");
                let table = normalize_identifier(table_raw);
                if table.is_empty() {
                    return None;
                }

                let mut columns = Vec::new();
                let after_table = after_into.get(table_end..).unwrap_or("").trim_start();
                if let Some(after_open) = after_table.strip_prefix('(') {
                    if let Some(close) = after_open.find(')') {
                        if let Some(cols_slice) = after_open.get(..close) {
                            for col in cols_slice.split(',') {
                                let clean = normalize_identifier(col);
                                if !clean.is_empty() {
                                    columns.push(clean);
                                }
                            }
                        }
                    }
                }

                return Some(DbOperation {
                    kind: DbOperationKind::Insert,
                    table_or_model: table,
                    matched_schema_id: None,
                    matched_schema_name: None,
                    raw_query: truncate_str(sql, 200),
                    caller_symbol,
                    file_id,
                    line,
                    columns,
                    bound_parameters: Vec::new(),
                    expected_data: Vec::new(),
                    confidence: Confidence::Confirmed,
                });
            }
        }
    }

    if lower_trimmed.starts_with("update") {
        let next_char = trimmed.get(6..).and_then(|s| s.chars().next());
        if next_char.map(|c| c.is_whitespace()).unwrap_or(false) {
            let after_update = trimmed.get(6..)?.trim_start();
            let table_raw = after_update.split_whitespace().next()?;
            let table = normalize_identifier(table_raw);
            if table.is_empty() {
                return None;
            }

            let mut columns = Vec::new();
            if let Some((_, set_end)) = find_top_level_keyword(after_update, "set") {
                let after_set = after_update.get(set_end..).unwrap_or("").trim_start();
                let set_clause =
                    if let Some((where_start, _)) = find_top_level_keyword(after_set, "where") {
                        after_set.get(..where_start).unwrap_or(after_set)
                    } else {
                        after_set
                    };

                for assign in split_top_level_commas(set_clause) {
                    if let Some((col, _)) = assign.split_once('=') {
                        let clean = normalize_identifier(col);
                        if !clean.is_empty() {
                            columns.push(clean);
                        }
                    }
                }
            }

            return Some(DbOperation {
                kind: DbOperationKind::Update,
                table_or_model: table,
                matched_schema_id: None,
                matched_schema_name: None,
                raw_query: truncate_str(sql, 200),
                caller_symbol,
                file_id,
                line,
                columns,
                bound_parameters: Vec::new(),
                expected_data: Vec::new(),
                confidence: Confidence::Confirmed,
            });
        }
    }

    if lower_trimmed.starts_with("delete") {
        let next_char = trimmed.get(6..).and_then(|s| s.chars().next());
        if next_char.map(|c| c.is_whitespace()).unwrap_or(false) {
            let after_delete = trimmed.get(6..)?.trim_start();
            if let Some((_, from_end)) = find_top_level_keyword(after_delete, "from") {
                let after_from = after_delete.get(from_end..)?.trim_start();
                let table_raw = after_from.split_whitespace().next()?;
                let table = normalize_identifier(table_raw);
                if table.is_empty() {
                    return None;
                }
                return Some(DbOperation {
                    kind: DbOperationKind::Delete,
                    table_or_model: table,
                    matched_schema_id: None,
                    matched_schema_name: None,
                    raw_query: truncate_str(sql, 200),
                    caller_symbol,
                    file_id,
                    line,
                    columns: Vec::new(),
                    bound_parameters: Vec::new(),
                    expected_data: Vec::new(),
                    confidence: Confidence::Confirmed,
                });
            }
        }
    }

    None
}

fn extract_enclosing_call_bound_params(str_node: &Node<'_>, source: &[u8]) -> Vec<String> {
    let mut cur = str_node.parent();
    while let Some(node) = cur {
        let k = node.kind();
        if k == "argument_list" || k == "arguments" || k == "token_tree" {
            let mut out = Vec::with_capacity(node.named_child_count().saturating_sub(1));
            let mut cursor = node.walk();
            for child in node.children(&mut cursor) {
                if child.start_byte() <= str_node.start_byte()
                    && child.end_byte() >= str_node.end_byte()
                {
                    continue;
                }
                if matches!(child.kind(), "(" | ")" | "," | "comment") {
                    continue;
                }
                if let Ok(txt) = child.utf8_text(source) {
                    let c = collapse_ws(txt);
                    if !c.is_empty() && !c.starts_with('"') && !c.starts_with('\'') {
                        out.push(truncate_str(&c, 80));
                    }
                }
            }
            return out;
        }
        if matches!(k, "function_definition" | "function_item" | "block") {
            break;
        }
        cur = node.parent();
    }
    Vec::new()
}

fn find_enclosing_symbol(
    fn_spans: &[(usize, usize, SymbolId)],
    start_byte: usize,
    end_byte: usize,
) -> Option<SymbolId> {
    let part = fn_spans.partition_point(|(s, _, _)| *s <= start_byte);
    let mut best: Option<(SymbolId, usize)> = None;
    if let Some(sub) = fn_spans.get(..part) {
        for &(s, e, sym_id) in sub.iter().rev() {
            if e >= end_byte {
                let len = e.saturating_sub(s);
                if best.is_none_or(|(_, b_len)| len < b_len) {
                    best = Some((sym_id, len));
                }
            }
        }
    }
    best.map(|(id, _)| id)
}

fn strip_string_literal(raw: &str) -> String {
    let mut s = raw.trim();
    // Strip Python string prefixes (`f`, `r`, `b`, `u`) up to 2 chars
    for _ in 0..2 {
        if let Some(first) = s.chars().next() {
            if matches!(first, 'f' | 'F' | 'r' | 'R' | 'b' | 'B' | 'u' | 'U') {
                if let Some(rest) = s.get(first.len_utf8()..) {
                    if rest.starts_with('"')
                        || rest.starts_with('\'')
                        || rest.starts_with('#')
                        || rest.starts_with('r')
                        || rest.starts_with('f')
                    {
                        s = rest;
                        continue;
                    }
                }
            }
        }
        break;
    }
    if let Some(inner) = s
        .strip_prefix("\"\"\"")
        .and_then(|t| t.strip_suffix("\"\"\""))
    {
        return inner.to_string();
    }
    if let Some(inner) = s.strip_prefix("'''").and_then(|t| t.strip_suffix("'''")) {
        return inner.to_string();
    }
    // Handle Rust raw strings (`r#"..."#`)
    if let Some(stripped) = s.strip_prefix('#') {
        s = stripped;
    }
    if let Some(inner) = s.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
        s = inner;
    } else if let Some(inner) = s.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        s = inner;
    }
    s.trim_end_matches('#')
        .trim_start_matches('#')
        .trim_matches('"')
        .to_string()
}

fn split_top_level_commas(input: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;

    for (i, ch) in input.char_indices() {
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '(' if !in_single && !in_double => depth += 1,
            ')' if !in_single && !in_double => depth = (depth - 1).max(0),
            ',' if depth == 0 && !in_single && !in_double => {
                if let Some(sub) = input.get(start..i) {
                    parts.push(sub.trim().to_string());
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    if let Some(tail) = input.get(start..) {
        let trimmed_tail = tail.trim();
        if !trimmed_tail.is_empty() {
            parts.push(trimmed_tail.to_string());
        }
    }
    parts
}

fn extract_sqlalchemy_col_type(rhs: &str) -> Option<String> {
    let open = rhs.find('(')?;
    let inner = rhs.get(open + 1..)?;
    let first = split_top_level_commas(inner).into_iter().next()?;
    let trimmed = first.trim();
    if trimmed.is_empty() || trimmed.contains('=') {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_django_field_type(rhs: &str) -> Option<String> {
    let idx = rhs.find("models.")?;
    let rest = rhs.get(idx + "models.".len()..)?;
    let name = rest.split('(').next()?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn extract_call_target_kwarg(text: &str, marker: &str) -> Option<String> {
    let idx = text.find(marker)?;
    let rest = text.get(idx + marker.len()..)?;
    extract_quoted(rest)
}

fn extract_default_kwarg(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    for key in [
        "server_default=",
        "server_default =",
        "default=",
        "default =",
    ] {
        if let Some(pos) = lower.find(key) {
            if let Some(val_part) = text.get(pos + key.len()..) {
                let val_part = val_part.trim_start();
                let first = split_top_level_commas(val_part).into_iter().next()?;
                let clean = first.trim_end_matches(')').trim();
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
    }
    None
}

fn extract_sql_keyword_value(text: &str, keyword: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let needle = format!(" {keyword} ");
    let idx = lower.find(&needle)?;
    let rest = text.get(idx + needle.len()..)?.trim_start();
    let val = rest.split_whitespace().next()?.trim_end_matches(',');
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn extract_sql_references(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let idx = lower.find(" references ")?;
    let rest = text.get(idx + " references ".len()..)?.trim_start();
    let tbl = rest.split(|c: char| c.is_whitespace() || c == '(').next()?;
    let col = rest.find('(').and_then(|o| {
        let after_open = rest.get(o + 1..)?;
        let c = after_open.find(')')?;
        after_open.get(..c).map(|s| s.trim())
    });
    match col {
        Some(c) if !c.is_empty() => Some(format!(
            "{}.{}",
            normalize_identifier(tbl),
            normalize_identifier(c)
        )),
        _ => Some(normalize_identifier(tbl)),
    }
}

fn extract_quoted_rhs(rhs: &str) -> Option<String> {
    let (_, after_eq) = rhs.split_once('=')?;
    extract_quoted(after_eq)
}

fn extract_quoted_after(text: &str, needle: &str) -> Option<String> {
    let idx = text.find(needle)?;
    let rest = text.get(idx + needle.len()..)?;
    extract_quoted(rest)
}

fn extract_quoted(text: &str) -> Option<String> {
    for q in ['"', '\''] {
        if let Some(start) = text.find(q) {
            if let Some(rest) = text.get(start + 1..) {
                if let Some(end) = rest.find(q) {
                    if let Some(val) = rest.get(..end) {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

fn normalize_identifier(raw: &str) -> String {
    raw.trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '`' | '[' | ']' | ';'))
        .to_string()
}

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_str(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(3)).collect();
        out.push_str("...");
        out
    }
}

fn to_snake_case(pascal: &str) -> String {
    let mut out = String::with_capacity(pascal.len() + 4);
    for (i, ch) in pascal.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn is_valid_ident(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_pascal_case_model(s: &str) -> bool {
    is_valid_ident(s) && s.chars().next().is_some_and(|c| c.is_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::SemanticAnalyzer;
    use crate::symbol_table::SymbolTable;
    use std::sync::Arc;
    use tarkik_core::StringInterner;
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

    #[test]
    fn test_sqlalchemy_pydantic_and_sql_query_correlation() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let interner = Arc::new(StringInterner::new());
        let table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&table), Arc::clone(&interner));

        let code = r#"
class User(Base):
    __tablename__ = "users"
    id = Column(Integer, primary_key=True)
    email = Column(String(255), nullable=False, unique=True)
    role = Column(String(50), default="member")

class CreateUserRequest(BaseModel):
    email: str
    role: Optional[str] = "member"

def fetch_user_email(conn, user_id: int):
    row = conn.execute("SELECT email, role FROM users WHERE id = ?", (user_id,))
    return row

def get_user_orm(user_id: int):
    return session.query(User).filter(User.id == user_id)
"#;

        let file_id = FileId::new(1);
        let parsed = pool
            .parse_source(SupportedLanguage::Python, code)
            .expect("parse");
        let summary = analyzer
            .analyze_file(file_id, &parsed, code.as_bytes())
            .expect("analyze");

        let mut ext = extract_file_database_artifacts(file_id, &parsed, code.as_bytes(), &summary);
        correlate_db_operations(&mut ext.schemas, &mut ext.operations);

        assert_eq!(ext.schemas.len(), 2);
        let user_schema = ext
            .schemas
            .iter()
            .find(|s| s.name == "User")
            .expect("SQLAlchemy User model");
        assert_eq!(user_schema.kind, SchemaKind::SqlAlchemyModel);
        assert_eq!(user_schema.table_name.as_deref(), Some("users"));
        assert_eq!(user_schema.fields.len(), 3);
        assert!(user_schema.fields[0].primary_key);
        assert!(!user_schema.fields[1].nullable);
        assert!(user_schema.fields[1].unique);
        assert_eq!(
            user_schema.fields[2].default_value.as_deref(),
            Some("\"member\"")
        );

        let req_schema = ext
            .schemas
            .iter()
            .find(|s| s.name == "CreateUserRequest")
            .expect("Pydantic model");
        assert_eq!(req_schema.kind, SchemaKind::PydanticSchema);

        let select_op = ext
            .operations
            .iter()
            .find(|o| o.kind == DbOperationKind::Select)
            .expect("SELECT op");
        assert_eq!(select_op.table_or_model, "users");
        assert_eq!(select_op.confidence, Confidence::Confirmed);
        assert_eq!(select_op.expected_data.len(), 2);
        assert_eq!(select_op.expected_data[0].name, "email");
        assert_eq!(
            select_op.expected_data[0].field_type.as_deref(),
            Some("String(255)")
        );
        assert!(!select_op.expected_data[0].nullable);
        assert_eq!(
            select_op.expected_data[1].default_value.as_deref(),
            Some("\"member\"")
        );

        let orm_op = ext
            .operations
            .iter()
            .find(|o| o.kind == DbOperationKind::OrmQuery)
            .expect("ORM query op");
        assert_eq!(orm_op.table_or_model, "User");
        assert_eq!(orm_op.expected_data.len(), 3);
    }

    #[test]
    fn test_sql_ddl_and_rust_rusqlite_insert_expected_fields() {
        let ddl = r#"
CREATE TABLE IF NOT EXISTS invoices (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id),
    amount_cents INTEGER NOT NULL,
    status TEXT DEFAULT 'pending'
);
"#;
        let mut schemas = parse_sql_ddl_document(FileId::new(10), ddl);
        let mut ops = vec![DbOperation {
            kind: DbOperationKind::Insert,
            table_or_model: "invoices".to_string(),
            matched_schema_id: None,
            matched_schema_name: None,
            raw_query: "INSERT INTO invoices (account_id) VALUES (?1)".to_string(),
            caller_symbol: None,
            file_id: FileId::new(11),
            line: 25,
            columns: vec!["account_id".to_string()],
            bound_parameters: vec!["acc_id".to_string()],
            expected_data: Vec::new(),
            confidence: Confidence::Confirmed,
        }];

        correlate_db_operations(&mut schemas, &mut ops);
        assert_eq!(ops[0].confidence, Confidence::Confirmed);
        assert_eq!(ops[0].expected_data[0].name, "account_id");
        assert_eq!(
            ops[0].expected_data[0].constraint.as_deref(),
            Some("FK -> accounts.id, NOT NULL")
        );
        // Must warn about missing NOT NULL column `amount_cents` without default
        assert!(ops[0]
            .expected_data
            .iter()
            .any(|f| f.name == "amount_cents"
                && f.constraint.as_deref() == Some("REQUIRED_BY_SCHEMA")));
    }

    #[test]
    fn test_parse_sql_query_edge_cases_and_panic_safety() {
        let file_id = FileId::new(99);

        // 1. The exact panic case: "select from tbl"
        let op1 = parse_sql_query(file_id, None, 1, "select from tbl");
        // Must not panic!
        if let Some(op) = op1 {
            assert_eq!(op.kind, DbOperationKind::Select);
            assert_eq!(op.table_or_model, "tbl");
            assert!(op.columns.is_empty());
        }

        // 2. Query with leading whitespace, newlines, and mixed casing
        let query2 = "\n   \t  SELECT email, role FROM   users   WHERE active = 1";
        let op2 = parse_sql_query(file_id, None, 10, query2).expect("SELECT with whitespace");
        assert_eq!(op2.kind, DbOperationKind::Select);
        assert_eq!(op2.table_or_model, "users");
        assert_eq!(op2.columns, vec!["email", "role"]);

        // 3. Identifier starting with "from_" (e.g. from_date)
        let query3 = "SELECT from_date, to_date FROM orders";
        let op3 = parse_sql_query(file_id, None, 15, query3).expect("SELECT with from_date");
        assert_eq!(op3.kind, DbOperationKind::Select);
        assert_eq!(op3.table_or_model, "orders");
        assert_eq!(op3.columns, vec!["from_date", "to_date"]);

        // 4. Keyword inside function parentheses
        let query4 = "SELECT EXTRACT(YEAR FROM created_at) AS yr, total FROM sales";
        let op4 = parse_sql_query(file_id, None, 20, query4).expect("SELECT with paren from");
        assert_eq!(op4.kind, DbOperationKind::Select);
        assert_eq!(op4.table_or_model, "sales");
        assert_eq!(op4.columns, vec!["EXTRACT(YEAR FROM created_at)", "total"]);

        // 5. Keyword inside string literal
        let query5 = "SELECT 'hello from world' AS msg, id FROM greetings";
        let op5 = parse_sql_query(file_id, None, 25, query5).expect("SELECT with quoted from");
        assert_eq!(op5.kind, DbOperationKind::Select);
        assert_eq!(op5.table_or_model, "greetings");
        assert_eq!(op5.columns, vec!["'hello from world'", "id"]);

        // 6. INSERT query with multiline or whitespace
        let query6 = "  \n  INSERT INTO customers (id, name, email) VALUES (1, 'Alice', 'a@b.com')";
        let op6 = parse_sql_query(file_id, None, 30, query6).expect("INSERT op");
        assert_eq!(op6.kind, DbOperationKind::Insert);
        assert_eq!(op6.table_or_model, "customers");
        assert_eq!(op6.columns, vec!["id", "name", "email"]);

        // 7. UPDATE query with WHERE clause
        let query7 =
            "   UPDATE accounts SET balance = balance + 100, updated_at = NOW() WHERE id = 5";
        let op7 = parse_sql_query(file_id, None, 35, query7).expect("UPDATE op");
        assert_eq!(op7.kind, DbOperationKind::Update);
        assert_eq!(op7.table_or_model, "accounts");
        assert_eq!(op7.columns, vec!["balance", "updated_at"]);

        // 8. DELETE query with whitespace
        let query8 = " \t DELETE   FROM   sessions   WHERE expires_at < NOW()";
        let op8 = parse_sql_query(file_id, None, 40, query8).expect("DELETE op");
        assert_eq!(op8.kind, DbOperationKind::Delete);
        assert_eq!(op8.table_or_model, "sessions");

        // 9. Malformed, truncated, or empty queries - MUST NOT PANIC
        assert!(parse_sql_query(file_id, None, 50, "").is_none());
        assert!(parse_sql_query(file_id, None, 51, "   \n\t  ").is_none());
        assert!(parse_sql_query(file_id, None, 52, "select").is_none());
        assert!(parse_sql_query(file_id, None, 53, "select ").is_none());
        assert!(parse_sql_query(file_id, None, 54, "select from").is_none());
        assert!(parse_sql_query(file_id, None, 55, "update").is_none());
        assert!(parse_sql_query(file_id, None, 56, "delete").is_none());
        assert!(parse_sql_query(file_id, None, 57, "delete from").is_none());
        assert!(parse_sql_query(file_id, None, 58, "insert").is_none());
        assert!(parse_sql_query(file_id, None, 59, "random non-sql text string").is_none());

        // 10. Multi-byte UTF-8 Unicode characters - MUST NOT PANIC
        let query10 = "SELECT üser_id, näme FROM märket_über WHERE c = '🎉'";
        let op10 = parse_sql_query(file_id, None, 60, query10).expect("Unicode query");
        assert_eq!(op10.kind, DbOperationKind::Select);
        assert_eq!(op10.table_or_model, "märket_über");
        assert_eq!(op10.columns, vec!["üser_id", "näme"]);
    }
}
