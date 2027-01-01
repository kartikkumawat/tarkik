//! Lazy interprocedural and cross-file Data-Flow Graph (DFG) & taint propagation (P0.6).
//!
//! Builds on [`tarkik_parser::dfg::FunctionDfg`] and [`crate::details::CallSiteRecord`]
//! without adding any cold-scan overhead or external compiler/runtime dependencies:
//! - Computes deterministic per-function [`FunctionDfgSummary`] records capturing ordered
//!   parameters and exact multi-hop `param -> return` reachability.
//! - Links caller argument bindings to callee parameters across both same-file and
//!   explicitly imported cross-file call sites.
//! - Tags every edge with Principle 5 [`Confidence`] (`Confirmed`, `Inferred`, or
//!   recorded in `unresolved_calls` when missing or ambiguous).
//! - Propagates taint across recursive/cyclic call graphs with a cycle-safe fixed-point
//!   worklist and per-function sanitizer barriers (ready for P0.7 security rules).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use serde::{Deserialize, Serialize};
use tarkik_core::Confidence;
use tarkik_language::ImportInfo;
use tarkik_parser::dfg::{DfgBindingKind, FunctionDfg};

use crate::details::CallSiteRecord;

/// Canonical cross-file identity of a function or method in an interprocedural DFG.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FunctionDataFlowKey {
    /// Repository-relative or logical file path.
    pub file_path: String,
    /// Enclosing struct/class/receiver type name, if this is a method.
    pub enclosing_type: Option<String>,
    /// Unqualified function or method name.
    pub fn_name: String,
}

impl FunctionDataFlowKey {
    /// Constructs a canonical key from a file path and [`FunctionDfg`].
    pub fn from_dfg(file_path: impl Into<String>, dfg: &FunctionDfg) -> Self {
        Self {
            file_path: file_path.into(),
            enclosing_type: dfg.key.enclosing_type.clone(),
            fn_name: dfg.key.fn_name.clone(),
        }
    }
}

/// Summary of a single function's intra-procedural data-flow signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionDfgSummary {
    /// Canonical cross-file function identity.
    pub key: FunctionDataFlowKey,
    /// Ordered formal parameter names discovered in the function DFG.
    pub params: Vec<String>,
    /// Zero-based indices into `params` that flow (directly or transitively) into a
    /// returned or escaping binding.
    pub param_to_return: Vec<usize>,
    /// True if at least one binding in this function escapes or is returned.
    pub has_return_flow: bool,
    /// Underlying intra-procedural DFG used for local hop propagation.
    pub dfg: FunctionDfg,
}

/// Direction and locality of an interprocedural data-flow edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterprocEdgeKind {
    /// Caller argument flows into a callee parameter within the same file.
    CallArgToParam,
    /// Callee return value flows back to the caller binding within the same file.
    ReturnToCaller,
    /// Caller argument flows into a callee parameter across an explicit import.
    CrossFileCallArgToParam,
    /// Callee return value flows back to the caller binding across an explicit import.
    CrossFileReturnToCaller,
}

/// A single directed edge linking data between a caller and callee function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterprocFlowEdge {
    /// Edge locality and direction.
    pub kind: InterprocEdgeKind,
    /// Calling function key.
    pub caller: FunctionDataFlowKey,
    /// Called function key.
    pub callee: FunctionDataFlowKey,
    /// Caller binding name involved in the argument or return assignment.
    pub caller_binding: String,
    /// Callee parameter name receiving the argument (or contributing to the return).
    pub callee_param: String,
    /// 1-based line number of the call site in the caller file.
    pub line: u32,
    /// Principle 5 confidence level for the callee resolution.
    pub confidence: Confidence,
}

/// A call site that could not be linked to a unique callee (Principle 5: unknown stays unknown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnresolvedCallFlow {
    /// Calling function key.
    pub caller: FunctionDataFlowKey,
    /// Raw callee identifier at the call site.
    pub callee_name: String,
    /// 1-based call-site line.
    pub line: u32,
    /// Reason resolution remained unresolved (`"missing"` or `"ambiguous"`).
    pub reason: String,
}

/// Per-file input bundle consumed by [`build_interprocedural_dfg`].
pub struct InterprocFileInput<'a> {
    /// Repository-relative or logical file path (used as the cross-file key).
    pub file_path: &'a str,
    /// Intra-procedural DFGs extracted from this file.
    pub dfgs: &'a [FunctionDfg],
    /// Rich call-site records extracted from this file.
    pub call_sites: &'a [CallSiteRecord],
    /// Explicit import declarations in this file.
    pub imports: &'a [ImportInfo],
}

/// Unified interprocedural and cross-file DFG graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterprocDfgGraph {
    /// Deterministically sorted function summaries.
    pub summaries: Vec<FunctionDfgSummary>,
    /// Deterministically sorted directed caller <-> callee data-flow edges.
    pub edges: Vec<InterprocFlowEdge>,
    /// Call sites left explicitly unresolved (missing or ambiguous).
    pub unresolved_calls: Vec<UnresolvedCallFlow>,
}

/// Untrusted input binding seeding an interprocedural taint trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterprocTaintSource {
    /// Function where the tainted value originates.
    pub function: FunctionDataFlowKey,
    /// Binding name introducing taint.
    pub binding: String,
    /// 1-based line number of the source.
    pub line: u32,
    /// Semantic source label (e.g. `"http_param"`).
    pub label: String,
}

/// Sensitive sink binding queried during an interprocedural taint trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterprocTaintSink {
    /// Function containing the sink call.
    pub function: FunctionDataFlowKey,
    /// Security rule identifier (e.g. `"SEC-01"`).
    pub rule_id: String,
    /// 1-based line number of the sink.
    pub line: u32,
    /// Argument binding names reaching the sink.
    pub args: Vec<String>,
}

/// Confirmed interprocedural or cross-file taint flow from source to sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterprocTaintFlow {
    /// Security rule identifier associated with the sink.
    pub rule_id: String,
    /// Originating function and binding.
    pub source_function: FunctionDataFlowKey,
    /// Originating binding name.
    pub source_binding: String,
    /// 1-based source line.
    pub source_line: u32,
    /// Sink function.
    pub sink_function: FunctionDataFlowKey,
    /// 1-based sink line.
    pub sink_line: u32,
    /// Ordered propagation hops formatted as `"file::fn::binding"`.
    pub path: Vec<String>,
    /// True if the flow crossed at least one file boundary.
    pub cross_file: bool,
}

/// Computes a deterministic [`FunctionDfgSummary`] from a single [`FunctionDfg`].
///
/// Tracks multi-hop intra-procedural propagation from each parameter binding (`DfgBindingKind::Param`)
/// to any binding marked `escapes_or_returned`.
pub fn summarize_function_dfg(file_path: &str, dfg: &FunctionDfg) -> FunctionDfgSummary {
    let params: Vec<String> = dfg
        .bindings
        .iter()
        .filter(|b| b.kind == DfgBindingKind::Param)
        .map(|b| b.name.clone())
        .collect();

    let has_return_flow = dfg.bindings.iter().any(|b| b.escapes_or_returned);
    let mut param_to_return = Vec::new();

    for (idx, param_name) in params.iter().enumerate() {
        let mut reachable: HashSet<&str> = HashSet::new();
        reachable.insert(param_name.as_str());

        let mut changed = true;
        while changed {
            changed = false;
            let use_lines: Vec<u32> = dfg
                .bindings
                .iter()
                .filter(|b| reachable.contains(b.name.as_str()))
                .flat_map(|b| b.uses.iter().copied())
                .collect();
            for target in &dfg.bindings {
                if reachable.contains(target.name.as_str()) {
                    continue;
                }
                let flows_into = use_lines.contains(&target.def_line)
                    || target
                        .reassigned_lines
                        .iter()
                        .any(|rl| use_lines.contains(rl));
                if flows_into {
                    reachable.insert(target.name.as_str());
                    changed = true;
                }
            }
        }

        let reaches_return = dfg
            .bindings
            .iter()
            .any(|b| b.escapes_or_returned && reachable.contains(b.name.as_str()));
        if reaches_return {
            param_to_return.push(idx);
        }
    }

    FunctionDfgSummary {
        key: FunctionDataFlowKey::from_dfg(file_path, dfg),
        params,
        param_to_return,
        has_return_flow,
        dfg: dfg.clone(),
    }
}

/// Extracts simple identifier names referenced in a raw argument expression.
fn extract_ident_tokens(expr: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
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
            let tok = &expr[start..i];
            if !matches!(
                tok,
                "true" | "false" | "null" | "nil" | "None" | "True" | "False" | "mut" | "ref"
            ) {
                tokens.push(tok);
            }
        } else {
            i += 1;
        }
    }
    tokens
}

/// Finds the enclosing function summary containing `line` within a file, preferring
/// the function whose bindings cover `line` with the highest `def_line <= line`.
fn find_enclosing_function<'a>(
    summaries: &'a [&'a FunctionDfgSummary],
    line: u32,
) -> Option<&'a FunctionDfgSummary> {
    summaries
        .iter()
        .copied()
        .filter_map(|s| {
            let min_line = s
                .dfg
                .bindings
                .iter()
                .map(|b| b.def_line)
                .filter(|&l| l > 0)
                .min()?;
            let max_line = s
                .dfg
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
                Some((min_line, s))
            } else {
                None
            }
        })
        .max_by_key(|(min_line, _)| *min_line)
        .map(|(_, s)| s)
}

/// Builds a deterministic import index mapping `(caller_file, local_name) -> target_file_path`
/// when `imp.module_path` matches a known file in `known_files` (stem or suffix match).
fn build_import_target_index<'a>(
    inputs: &'a [InterprocFileInput<'a>],
    known_files: &BTreeSet<&'a str>,
) -> HashMap<(&'a str, String), &'a str> {
    let mut index = HashMap::new();
    for input in inputs {
        for imp in input.imports {
            if let Some(target) = match_import_module_to_file(&imp.module_path, known_files) {
                if imp.imported_symbols.is_empty() {
                    if let Some(ref alias) = imp.alias {
                        index.insert((input.file_path, alias.clone()), target);
                    } else if let Some(tail) = imp.module_path.rsplit(['/', '.', ':']).next() {
                        if !tail.is_empty() {
                            index.insert((input.file_path, tail.to_string()), target);
                        }
                    }
                } else {
                    for name in &imp.imported_symbols {
                        let local = imp
                            .symbol_aliases
                            .iter()
                            .find(|(orig, _)| orig == name)
                            .map_or(name.as_str(), |(_, alias)| alias.as_str());
                        index.insert((input.file_path, local.to_string()), target);
                    }
                }
            } else if imp.imported_symbols.is_empty() {
                // Rust-style path import: `use crate::helper::wrap_input;`
                if let Some((mod_prefix, sym_name)) = imp.module_path.rsplit_once("::") {
                    if let Some(target) = match_import_module_to_file(mod_prefix, known_files) {
                        let local = imp.alias.as_deref().unwrap_or(sym_name);
                        if !local.is_empty() && local != "*" {
                            index.insert((input.file_path, local.to_string()), target);
                        }
                    }
                }
            }
        }
    }
    index
}

fn match_import_module_to_file<'a>(
    module_path: &str,
    known_files: &BTreeSet<&'a str>,
) -> Option<&'a str> {
    let normalized = module_path
        .trim()
        .trim_start_matches("./")
        .trim_start_matches("../")
        .trim_start_matches("crate::")
        .replace("::", "/");
    let stem = normalized
        .rsplit_once('.')
        .map_or(normalized.as_str(), |(left, _)| left);
    let pkg_tail = normalized.rsplit('/').next().unwrap_or(normalized.as_str());

    let mut matches: Vec<&'a str> = Vec::new();
    for &file in known_files {
        let file_norm = file.replace('\\', "/");
        let file_stem = file_norm
            .rsplit_once('.')
            .map_or(file_norm.as_str(), |(left, _)| left);
        let dir_matches = file_norm
            .rsplit_once('/')
            .is_some_and(|(dir, _)| dir == pkg_tail || dir.ends_with(&format!("/{pkg_tail}")));
        if file_stem == stem
            || file_stem.ends_with(&format!("/{stem}"))
            || file_norm == normalized
            || dir_matches
        {
            matches.push(file);
        }
    }
    if matches.len() == 1 {
        Some(matches[0])
    } else {
        None
    }
}

/// Builds a deterministic, cycle-safe [`InterprocDfgGraph`] across one or more files.
///
/// Resolution order for each call site:
/// 1. Same-file unique function match (unless shadowed by a local binding with the same name).
/// 2. Explicit cross-file import match (`ImportInfo` resolving uniquely to a known file + fn).
/// 3. Missing or ambiguous targets are recorded in `unresolved_calls` — never guessed.
pub fn build_interprocedural_dfg(inputs: &[InterprocFileInput<'_>]) -> InterprocDfgGraph {
    let mut summaries = Vec::new();
    let mut known_files: BTreeSet<&str> = BTreeSet::new();
    for input in inputs {
        known_files.insert(input.file_path);
        for dfg in input.dfgs {
            summaries.push(summarize_function_dfg(input.file_path, dfg));
        }
    }
    summaries.sort_by(|a, b| a.key.cmp(&b.key));

    // Index summaries by (file_path, fn_name) and by file_path.
    let mut by_file_and_name: BTreeMap<(&str, &str), Vec<&FunctionDfgSummary>> = BTreeMap::new();
    let mut by_file: BTreeMap<&str, Vec<&FunctionDfgSummary>> = BTreeMap::new();
    for s in &summaries {
        by_file_and_name
            .entry((s.key.file_path.as_str(), s.key.fn_name.as_str()))
            .or_default()
            .push(s);
        by_file.entry(s.key.file_path.as_str()).or_default().push(s);
    }

    let import_targets = build_import_target_index(inputs, &known_files);
    let mut edges = Vec::new();
    let mut unresolved_calls = Vec::new();

    for input in inputs {
        let Some(file_summaries) = by_file.get(input.file_path) else {
            continue;
        };

        for call in input.call_sites {
            let Some(caller) = find_enclosing_function(file_summaries, call.line) else {
                continue;
            };

            // Shadowing guard: if a local variable inside the caller has the same name as the
            // callee (and is not a parameter pointing to a real imported fn), do not resolve it
            // to an imported or outer function.
            let shadowed_locally = caller.dfg.bindings.iter().any(|b| {
                matches!(b.kind, DfgBindingKind::Local | DfgBindingKind::MutLocal)
                    && b.name == call.callee_name
                    && b.def_line <= call.line
            });

            let resolved: Option<(&FunctionDfgSummary, bool, Confidence)> = if shadowed_locally {
                None
            } else if let Some(recv) = call.receiver.as_deref() {
                // Qualified call: e.g. `utils.sanitize(x)` or `mod::helper(x)`
                if let Some(&target_file) = import_targets.get(&(input.file_path, recv.to_string()))
                {
                    match by_file_and_name
                        .get(&(target_file, call.callee_name.as_str()))
                        .map(Vec::as_slice)
                    {
                        Some([unique]) => Some((*unique, true, Confidence::Confirmed)),
                        _ => None,
                    }
                } else {
                    None
                }
            } else if let Some([unique]) = by_file_and_name
                .get(&(input.file_path, call.callee_name.as_str()))
                .map(Vec::as_slice)
            {
                // Unique same-file function match.
                Some((*unique, false, Confidence::Confirmed))
            } else if let Some(&target_file) =
                import_targets.get(&(input.file_path, call.callee_name.clone()))
            {
                // Explicit cross-file named import match.
                match by_file_and_name
                    .get(&(target_file, call.callee_name.as_str()))
                    .map(Vec::as_slice)
                {
                    Some([unique]) => Some((*unique, true, Confidence::Confirmed)),
                    _ => None,
                }
            } else {
                None
            };

            let Some((callee, is_cross_file, confidence)) = resolved else {
                let reason = if shadowed_locally {
                    "shadowed_locally"
                } else if by_file_and_name
                    .get(&(input.file_path, call.callee_name.as_str()))
                    .is_some_and(|v| v.len() > 1)
                {
                    "ambiguous"
                } else {
                    "missing"
                };
                unresolved_calls.push(UnresolvedCallFlow {
                    caller: caller.key.clone(),
                    callee_name: call.callee_name.clone(),
                    line: call.line,
                    reason: reason.to_string(),
                });
                continue;
            };

            let arg_kind = if is_cross_file {
                InterprocEdgeKind::CrossFileCallArgToParam
            } else {
                InterprocEdgeKind::CallArgToParam
            };
            let ret_kind = if is_cross_file {
                InterprocEdgeKind::CrossFileReturnToCaller
            } else {
                InterprocEdgeKind::ReturnToCaller
            };

            // Emit CallArgToParam edges.
            for arg in &call.passed_arguments {
                let target_param = if let Some(ref kw) = arg.keyword {
                    callee
                        .params
                        .iter()
                        .position(|p| p == kw)
                        .map(|i| callee.params[i].as_str())
                } else {
                    callee.params.get(arg.position).map(String::as_str)
                };
                let Some(callee_param) = target_param else {
                    continue;
                };
                for ident in extract_ident_tokens(&arg.expression) {
                    if caller.dfg.bindings.iter().any(|b| b.name == ident) {
                        edges.push(InterprocFlowEdge {
                            kind: arg_kind,
                            caller: caller.key.clone(),
                            callee: callee.key.clone(),
                            caller_binding: ident.to_string(),
                            callee_param: callee_param.to_string(),
                            line: call.line,
                            confidence,
                        });
                    }
                }
            }

            // Emit ReturnToCaller edges when the call site feeds a binding defined/reassigned
            // on the same line and the callee propagates a parameter to its return value.
            if !callee.param_to_return.is_empty() {
                let return_targets: Vec<&str> = caller
                    .dfg
                    .bindings
                    .iter()
                    .filter(|b| b.def_line == call.line || b.reassigned_lines.contains(&call.line))
                    .map(|b| b.name.as_str())
                    .collect();
                for target_binding in return_targets {
                    for &p_idx in &callee.param_to_return {
                        if let Some(param_name) = callee.params.get(p_idx) {
                            edges.push(InterprocFlowEdge {
                                kind: ret_kind,
                                caller: caller.key.clone(),
                                callee: callee.key.clone(),
                                caller_binding: target_binding.to_string(),
                                callee_param: param_name.clone(),
                                line: call.line,
                                confidence,
                            });
                        }
                    }
                }
            }
        }
    }

    edges.sort_by(|a, b| {
        (
            &a.caller,
            a.line,
            a.kind,
            &a.callee,
            &a.caller_binding,
            &a.callee_param,
        )
            .cmp(&(
                &b.caller,
                b.line,
                b.kind,
                &b.callee,
                &b.caller_binding,
                &b.callee_param,
            ))
    });
    unresolved_calls.sort_by(|a, b| {
        (&a.caller, a.line, &a.callee_name).cmp(&(&b.caller, b.line, &b.callee_name))
    });

    InterprocDfgGraph {
        summaries,
        edges,
        unresolved_calls,
    }
}

/// Traces taint across an [`InterprocDfgGraph`] using a cycle-safe fixed-point worklist.
///
/// Propagates through:
/// 1. Intra-procedural def-use chains inside each function summary.
/// 2. Same-file and cross-file `CallArgToParam` / `CrossFileCallArgToParam` edges.
/// 3. Same-file and cross-file `ReturnToCaller` / `CrossFileReturnToCaller` edges.
///
/// Any `(function_key, binding_name)` pair present in `sanitized` clears taint at that node.
pub fn trace_interprocedural_taint(
    graph: &InterprocDfgGraph,
    sources: &[InterprocTaintSource],
    sinks: &[InterprocTaintSink],
    sanitized: &HashSet<(FunctionDataFlowKey, String)>,
) -> Vec<InterprocTaintFlow> {
    let summary_map: HashMap<&FunctionDataFlowKey, &FunctionDfgSummary> =
        graph.summaries.iter().map(|s| (&s.key, s)).collect();

    let mut arg_edges: HashMap<(&FunctionDataFlowKey, &str), Vec<&InterprocFlowEdge>> =
        HashMap::new();
    let mut ret_edges: HashMap<(&FunctionDataFlowKey, &str), Vec<&InterprocFlowEdge>> =
        HashMap::new();
    let mut call_mediated_targets: HashSet<(&FunctionDataFlowKey, &str, u32)> = HashSet::new();
    for edge in &graph.edges {
        match edge.kind {
            InterprocEdgeKind::CallArgToParam | InterprocEdgeKind::CrossFileCallArgToParam => {
                arg_edges
                    .entry((&edge.caller, edge.caller_binding.as_str()))
                    .or_default()
                    .push(edge);
            }
            InterprocEdgeKind::ReturnToCaller | InterprocEdgeKind::CrossFileReturnToCaller => {
                call_mediated_targets.insert((
                    &edge.caller,
                    edge.caller_binding.as_str(),
                    edge.line,
                ));
                ret_edges
                    .entry((&edge.callee, edge.callee_param.as_str()))
                    .or_default()
                    .push(edge);
            }
        }
    }

    // Track (function, binding) -> (origin source, path, crossed_file)
    type NodeKey = (FunctionDataFlowKey, String);
    let mut tainted: BTreeMap<NodeKey, (&InterprocTaintSource, Vec<String>, bool)> =
        BTreeMap::new();
    let mut queue: VecDeque<NodeKey> = VecDeque::new();

    for src in sources {
        let key = (src.function.clone(), src.binding.clone());
        if sanitized.contains(&key) || tainted.contains_key(&key) {
            continue;
        }
        let hop = format!(
            "{}::{}::{}",
            src.function.file_path, src.function.fn_name, src.binding
        );
        tainted.insert(key.clone(), (src, vec![hop], false));
        queue.push_back(key);
    }

    while let Some((func, binding)) = queue.pop_front() {
        let Some((origin, path, cross_file)) =
            tainted.get(&(func.clone(), binding.clone())).cloned()
        else {
            continue;
        };

        // 1. Intra-procedural def-use hops inside `func`.
        if let Some(summary) = summary_map.get(&func) {
            let use_lines: Vec<u32> = summary
                .dfg
                .bindings
                .iter()
                .filter(|b| b.name == binding)
                .flat_map(|b| b.uses.iter().copied())
                .collect();
            for target in &summary.dfg.bindings {
                let target_line = if use_lines.contains(&target.def_line) {
                    Some(target.def_line)
                } else {
                    target
                        .reassigned_lines
                        .iter()
                        .copied()
                        .find(|rl| use_lines.contains(rl))
                };
                let Some(line) = target_line else {
                    continue;
                };
                // Do not bypass an interprocedural call return edge with a naive same-line
                // intra-procedural hop — otherwise a sanitizer inside the callee would be skipped.
                if call_mediated_targets.contains(&(&func, target.name.as_str(), line)) {
                    continue;
                }
                let next_key = (func.clone(), target.name.clone());
                if sanitized.contains(&next_key) || tainted.contains_key(&next_key) {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push(format!(
                    "{}::{}::{}",
                    func.file_path, func.fn_name, target.name
                ));
                tainted.insert(next_key.clone(), (origin, next_path, cross_file));
                queue.push_back(next_key);
            }
        }

        // 2. Outgoing caller arg -> callee param edges.
        if let Some(outgoing) = arg_edges.get(&(&func, binding.as_str())) {
            for edge in outgoing {
                let next_key = (edge.callee.clone(), edge.callee_param.clone());
                if sanitized.contains(&next_key) || tainted.contains_key(&next_key) {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push(format!(
                    "{}::{}::{}",
                    edge.callee.file_path, edge.callee.fn_name, edge.callee_param
                ));
                let next_cross =
                    cross_file || edge.kind == InterprocEdgeKind::CrossFileCallArgToParam;
                tainted.insert(next_key.clone(), (origin, next_path, next_cross));
                queue.push_back(next_key);
            }
        }

        // 3. Outgoing callee param -> caller return binding edges.
        if let Some(returns) = ret_edges.get(&(&func, binding.as_str())) {
            for edge in returns {
                let next_key = (edge.caller.clone(), edge.caller_binding.clone());
                if sanitized.contains(&next_key) || tainted.contains_key(&next_key) {
                    continue;
                }
                let mut next_path = path.clone();
                next_path.push(format!(
                    "{}::{}::{}",
                    edge.caller.file_path, edge.caller.fn_name, edge.caller_binding
                ));
                let next_cross =
                    cross_file || edge.kind == InterprocEdgeKind::CrossFileReturnToCaller;
                tainted.insert(next_key.clone(), (origin, next_path, next_cross));
                queue.push_back(next_key);
            }
        }
    }

    let mut flows = Vec::new();
    for sink in sinks {
        for arg in &sink.args {
            let key = (sink.function.clone(), arg.clone());
            if sanitized.contains(&key) {
                continue;
            }
            if let Some((origin, path, cross_file)) = tainted.get(&key) {
                flows.push(InterprocTaintFlow {
                    rule_id: sink.rule_id.clone(),
                    source_function: origin.function.clone(),
                    source_binding: origin.binding.clone(),
                    source_line: origin.line,
                    sink_function: sink.function.clone(),
                    sink_line: sink.line,
                    path: path.clone(),
                    cross_file: *cross_file,
                });
            }
        }
    }

    flows.sort_by(|a, b| {
        (
            &a.sink_function,
            a.sink_line,
            &a.rule_id,
            &a.source_function,
            &a.source_binding,
        )
            .cmp(&(
                &b.sink_function,
                b.sink_line,
                &b.rule_id,
                &b.source_function,
                &b.source_binding,
            ))
    });
    flows
}
