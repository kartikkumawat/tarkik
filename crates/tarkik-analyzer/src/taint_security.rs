//! Lazy AST/DFG-backed taint security analysis across Rust, Python, JS, TS, TSX, and Go (P0.7).
//!
//! Complements the sub-10 ms line-level [`crate::security_rules::scan_security_rules`]
//! by tracing multi-hop intra-procedural and cross-file taint flows using
//! [`tarkik_semantic::interproc_dfg`] and [`tarkik_parser::dfg`]:
//! - `SEC-01`: Tainted SQL query execution (`execute`, `query`, `Query`, `Exec`, `query_row`)
//! - `SEC-02a`: Tainted shell/command execution (`system`, `popen`, `exec`, `execSync`)
//! - `SEC-02b`: Tainted dynamic path joins (`join`, `Join`)
//! - `SEC-05`: Tainted HTML/DOM write sinks (`write`)
//! - `SEC-06`: Tainted outbound HTTP URLs (`fetch`, `get`, `Get`, `request`)
//! - `SEC-08`: Tainted dynamic code/deserialization (`eval`, `loads`, `load`, `Function`)
//!
//! Automatically detects sanitizer barriers (`sanitize*`, `escape*`, `quote*`,
//! `validate*`, `allowlist*`, `html_escape*`, `parameterize*`) per function so
//! validated data does not emit false positives. Zero cold-scan overhead.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tarkik_core::{FileId, StringInterner};
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::dfg::{extract_function_dfgs_with_language, DfgBindingKind, FunctionDfg};
use tarkik_parser::ParserPool;
use tarkik_semantic::{
    build_interprocedural_dfg, extract_rich_file_details, trace_interprocedural_taint,
    CallSiteRecord, FunctionDataFlowKey, InterprocFileInput, InterprocTaintSink,
    InterprocTaintSource, SemanticAnalyzer, SymbolTable,
};

use crate::security_rules::SecuritySeverity;

/// A taint-backed security finding linking an untrusted source to a dangerous sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaintSecurityFinding {
    /// Security rule identifier (`SEC-01`, `SEC-02a`, `SEC-02b`, `SEC-05`, `SEC-06`, `SEC-08`).
    pub rule_id: String,
    /// Severity tier matching [`crate::security_rules`].
    pub severity: SecuritySeverity,
    /// File path containing the dangerous sink.
    pub file_path: String,
    /// Function name containing the dangerous sink.
    pub function: String,
    /// 1-based line number of the sink call.
    pub line: u32,
    /// File path where untrusted data originated.
    pub source_file: String,
    /// Source binding name.
    pub source_binding: String,
    /// 1-based line number of the source binding.
    pub source_line: u32,
    /// True if taint crossed at least one file boundary through an imported function.
    pub cross_file: bool,
    /// Ordered propagation hops (`"file::fn::binding"`).
    pub path: Vec<String>,
    /// Concise remediation summary.
    pub message: String,
}

struct ParsedSecurityFile {
    path: String,
    dfgs: Vec<FunctionDfg>,
    call_sites: Vec<CallSiteRecord>,
    imports: Vec<tarkik_language::ImportInfo>,
}

fn is_untrusted_source_param(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "raw"
            | "raw_input"
            | "user_input"
            | "user_id"
            | "req"
            | "request"
            | "query"
            | "params"
            | "body"
            | "payload"
            | "url"
            | "target_url"
            | "cmd"
            | "user_cmd"
            | "user_file"
            | "user_code"
            | "untrusted"
            | "input"
            | "blob"
    ) || lower.starts_with("user_")
        || lower.starts_with("raw_")
        || lower.starts_with("req_")
}

fn classify_sink(call: &CallSiteRecord) -> Option<(&'static str, SecuritySeverity, &'static str)> {
    let callee = call.callee_name.as_str();
    let recv = call.receiver.as_deref().unwrap_or("");
    let recv_lower = recv.to_ascii_lowercase();

    match callee {
        "execute" | "query" | "Query" | "Exec" | "query_row" | "execute_batch" => Some((
            "SEC-01",
            SecuritySeverity::Error,
            "Tainted input reaches SQL execution sink; use parameterized bindings.",
        )),
        "system" | "popen" | "exec" | "execSync" => Some((
            "SEC-02a",
            SecuritySeverity::Error,
            "Tainted input reaches shell/command execution sink; pass argv without a shell.",
        )),
        "join" | "Join" if recv_lower.contains("path") || recv_lower.contains("os") => Some((
            "SEC-02b",
            SecuritySeverity::Warning,
            "Tainted input reaches dynamic path join; validate against path traversal.",
        )),
        "write" if recv_lower.contains("document") || recv_lower.contains("res") => Some((
            "SEC-05",
            SecuritySeverity::Error,
            "Tainted input reaches unsafe HTML/document write sink; escape or sanitize output.",
        )),
        "fetch" => Some((
            "SEC-06",
            SecuritySeverity::Warning,
            "Tainted input reaches outbound HTTP fetch URL; validate host against allowlist.",
        )),
        "get" | "Get"
            if recv_lower.contains("http")
                || recv_lower.contains("requests")
                || recv_lower.contains("axios")
                || recv_lower.contains("client") =>
        {
            Some((
                "SEC-06",
                SecuritySeverity::Warning,
                "Tainted input reaches outbound HTTP GET URL; validate host against allowlist.",
            ))
        }
        "eval" | "Function" => Some((
            "SEC-08",
            SecuritySeverity::Error,
            "Tainted input reaches dynamic code execution sink (`eval`/`Function`).",
        )),
        "loads" | "load" if recv_lower.contains("pickle") || recv_lower.contains("yaml") => Some((
            "SEC-08",
            SecuritySeverity::Error,
            "Tainted input reaches unsafe deserialization sink (`pickle`/`yaml.load`).",
        )),
        _ => None,
    }
}

fn is_sanitizer_call(callee_name: &str) -> bool {
    let lower = callee_name.to_ascii_lowercase();
    lower.contains("sanitize")
        || lower.contains("escape")
        || lower.contains("quote")
        || lower.contains("allowlist")
        || lower.contains("validate")
        || lower.contains("parameterize")
}

fn extract_ident_tokens(expr: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            out.push(expr[start..i].to_string());
        } else {
            i += 1;
        }
    }
    out
}

fn find_enclosing_dfg(dfgs: &[FunctionDfg], line: u32) -> Option<&FunctionDfg> {
    dfgs.iter()
        .filter_map(|dfg| {
            let min_line = dfg
                .bindings
                .iter()
                .map(|b| b.def_line)
                .filter(|&l| l > 0)
                .min()?;
            let max_line = dfg
                .bindings
                .iter()
                .flat_map(|b| {
                    std::iter::once(b.def_line)
                        .chain(b.uses.iter().copied())
                        .chain(b.reassigned_lines.iter().copied())
                })
                .max()
                .unwrap_or(min_line);
            if line >= min_line && line <= max_line.saturating_add(2) {
                Some((min_line, dfg))
            } else {
                None
            }
        })
        .max_by_key(|(min_line, _)| *min_line)
        .map(|(_, d)| d)
}

/// Runs lazy intra-procedural and cross-file taint security analysis across `files`.
///
/// Each tuple is `(relative_path, language, source_text)`. Returns deterministic
/// [`TaintSecurityFinding`] entries sorted by `(file_path, line, rule_id, source_binding)`.
pub fn analyze_taint_security_for_files(
    files: &[(&str, SupportedLanguage, &str)],
) -> Vec<TaintSecurityFinding> {
    let registry = Arc::new(LanguageRegistry::new());
    let pool = ParserPool::new(Arc::clone(&registry));
    let mut parsed_files = Vec::new();

    for (idx, (path, lang, src)) in files.iter().enumerate() {
        let Some(adapter) = registry.get(*lang) else {
            continue;
        };
        let Ok(parsed) = pool.parse_source(*lang, src) else {
            continue;
        };
        let Ok(dfgs) = extract_function_dfgs_with_language(
            *lang,
            adapter.tree_sitter_language(),
            src.as_bytes(),
        ) else {
            continue;
        };
        let fid = FileId::new(idx as u32 + 1);
        let interner = Arc::new(StringInterner::new());
        let symbol_table = Arc::new(SymbolTable::new());
        let analyzer = SemanticAnalyzer::new(Arc::clone(&symbol_table), Arc::clone(&interner));
        let Ok(semantic) = analyzer.analyze_file(fid, &parsed, src.as_bytes()) else {
            continue;
        };
        let details = extract_rich_file_details(
            fid,
            &parsed,
            src.as_bytes(),
            &semantic,
            &symbol_table,
            &interner,
        );
        parsed_files.push(ParsedSecurityFile {
            path: (*path).to_string(),
            dfgs,
            call_sites: details.call_sites,
            imports: parsed.imports,
        });
    }

    let inputs: Vec<InterprocFileInput<'_>> = parsed_files
        .iter()
        .map(|f| InterprocFileInput {
            file_path: f.path.as_str(),
            dfgs: &f.dfgs,
            call_sites: &f.call_sites,
            imports: &f.imports,
        })
        .collect();

    let graph = build_interprocedural_dfg(&inputs);

    let mut sources = Vec::new();
    let mut sinks = Vec::new();
    let mut sink_meta: std::collections::HashMap<
        (String, String, u32),
        (SecuritySeverity, &'static str),
    > = std::collections::HashMap::new();
    let mut sanitized: HashSet<(FunctionDataFlowKey, String)> = HashSet::new();

    for pf in &parsed_files {
        for dfg in &pf.dfgs {
            let fn_key = FunctionDataFlowKey::from_dfg(pf.path.as_str(), dfg);
            for b in &dfg.bindings {
                if b.kind == DfgBindingKind::Param && is_untrusted_source_param(&b.name) {
                    sources.push(InterprocTaintSource {
                        function: fn_key.clone(),
                        binding: b.name.clone(),
                        line: b.def_line,
                        label: "untrusted_param".to_string(),
                    });
                }
            }
        }

        for call in &pf.call_sites {
            let Some(dfg) = find_enclosing_dfg(&pf.dfgs, call.line) else {
                continue;
            };
            let fn_key = FunctionDataFlowKey::from_dfg(pf.path.as_str(), dfg);

            // Detect sanitizer barriers assigning to bindings on this line.
            if is_sanitizer_call(&call.callee_name) {
                for b in &dfg.bindings {
                    if b.def_line == call.line || b.reassigned_lines.contains(&call.line) {
                        sanitized.insert((fn_key.clone(), b.name.clone()));
                    }
                }
                continue;
            }

            if let Some((rule_id, severity, message)) = classify_sink(call) {
                let mut arg_names = Vec::new();
                for arg in &call.passed_arguments {
                    for ident in extract_ident_tokens(&arg.expression) {
                        if dfg.bindings.iter().any(|b| b.name == ident) {
                            arg_names.push(ident);
                        }
                    }
                }
                if !arg_names.is_empty() {
                    sink_meta.insert(
                        (pf.path.clone(), rule_id.to_string(), call.line),
                        (severity, message),
                    );
                    sinks.push(InterprocTaintSink {
                        function: fn_key,
                        rule_id: rule_id.to_string(),
                        line: call.line,
                        args: arg_names,
                    });
                }
            }
        }
    }

    let flows = trace_interprocedural_taint(&graph, &sources, &sinks, &sanitized);
    let mut findings: Vec<TaintSecurityFinding> = flows
        .into_iter()
        .map(|flow| {
            let (severity, message) = sink_meta
                .get(&(
                    flow.sink_function.file_path.clone(),
                    flow.rule_id.clone(),
                    flow.sink_line,
                ))
                .copied()
                .unwrap_or((
                    SecuritySeverity::Warning,
                    "Tainted input reaches sensitive sink.",
                ));
            TaintSecurityFinding {
                rule_id: flow.rule_id,
                severity,
                file_path: flow.sink_function.file_path,
                function: flow.sink_function.fn_name,
                line: flow.sink_line,
                source_file: flow.source_function.file_path,
                source_binding: flow.source_binding,
                source_line: flow.source_line,
                cross_file: flow.cross_file,
                path: flow.path,
                message: message.to_string(),
            }
        })
        .collect();

    findings.sort_by(|a, b| {
        (
            a.file_path.as_str(),
            a.line,
            a.rule_id.as_str(),
            a.source_binding.as_str(),
        )
            .cmp(&(
                b.file_path.as_str(),
                b.line,
                b.rule_id.as_str(),
                b.source_binding.as_str(),
            ))
    });
    findings
}
