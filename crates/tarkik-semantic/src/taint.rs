//! Foundational intra-procedural taint-tracking primitives for P0.7 security analysis.
//!
//! Operates directly on [`tarkik_parser::dfg::FunctionDfg`] def-use chains so security
//! rules across all languages share one deterministic propagation engine without adding
//! external compiler or runtime dependencies.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use tarkik_parser::dfg::FunctionDfg;

/// Untrusted input binding that introduces taint into a function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaintSource {
    /// Binding name receiving untrusted data.
    pub binding: String,
    /// 1-based line number of the source definition.
    pub line: u32,
    /// Semantic label (e.g. `"user_input"`, `"http_query"`).
    pub label: String,
}

/// Dangerous sink call site receiving argument bindings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaintSink<'a> {
    /// Security rule identifier (e.g. `"SEC-01"`).
    pub rule_id: &'a str,
    /// 1-based line number of the sink call.
    pub line: u32,
    /// Argument identifier names passed to the sink.
    pub args: &'a [&'a str],
}

/// Confirmed intra-procedural flow from a taint source to a dangerous sink.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaintFlow {
    /// Rule identifier associated with the reached sink.
    pub rule_id: String,
    /// Source binding where taint originated.
    pub source_binding: String,
    /// 1-based source line.
    pub source_line: u32,
    /// 1-based sink line.
    pub sink_line: u32,
    /// Ordered variable propagation path (`[source, ..., sink_arg]`).
    pub path: Vec<String>,
}

/// Traces intra-procedural taint flows across a [`FunctionDfg`] using line-scoped def-use hops.
///
/// - Any binding in `sanitized_bindings` clears taint for that binding.
/// - Returns deterministic [`TaintFlow`] entries sorted by `(sink_line, rule_id, source_binding)`.
pub fn trace_intraprocedural_taint(
    dfg: &FunctionDfg,
    sources: &[TaintSource],
    sinks: &[TaintSink<'_>],
    sanitized_bindings: &HashSet<String>,
) -> Vec<TaintFlow> {
    // Map binding name -> (origin source, path)
    let mut tainted: HashMap<&str, (&TaintSource, Vec<String>)> = HashMap::new();
    for src in sources {
        if !sanitized_bindings.contains(&src.binding) {
            tainted.insert(src.binding.as_str(), (src, vec![src.binding.clone()]));
        }
    }

    // Propagate along same-line use -> def edges (multi-hop fixed point).
    let mut changed = true;
    while changed {
        changed = false;
        let snapshot: Vec<(Vec<u32>, &TaintSource, Vec<String>)> = dfg
            .bindings
            .iter()
            .filter_map(|b| {
                let (src, path) = tainted.get(b.name.as_str())?;
                Some((b.uses.clone(), *src, path.clone()))
            })
            .collect();

        for (use_lines, origin, path) in snapshot {
            for target in &dfg.bindings {
                if sanitized_bindings.contains(&target.name)
                    || tainted.contains_key(target.name.as_str())
                {
                    continue;
                }
                let flows_into_def = use_lines.contains(&target.def_line)
                    || target
                        .reassigned_lines
                        .iter()
                        .any(|rl| use_lines.contains(rl));
                if flows_into_def {
                    let mut next_path = path.clone();
                    next_path.push(target.name.clone());
                    tainted.insert(target.name.as_str(), (origin, next_path));
                    changed = true;
                }
            }
        }
    }

    let mut flows = Vec::new();
    for sink in sinks {
        for arg in sink.args {
            if sanitized_bindings.contains(*arg) {
                continue;
            }
            if let Some((origin, path)) = tainted.get(*arg) {
                flows.push(TaintFlow {
                    rule_id: sink.rule_id.to_string(),
                    source_binding: origin.binding.clone(),
                    source_line: origin.line,
                    sink_line: sink.line,
                    path: path.clone(),
                });
            }
        }
    }

    flows.sort_by(|a, b| {
        (a.sink_line, a.rule_id.as_str(), a.source_binding.as_str()).cmp(&(
            b.sink_line,
            b.rule_id.as_str(),
            b.source_binding.as_str(),
        ))
    });
    flows
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_language::SupportedLanguage;
    use tarkik_parser::dfg::extract_function_dfgs;

    #[test]
    fn test_multi_hop_taint_propagation_and_sanitizer_barrier() {
        let src = br#"
def handler(user_id):
    raw = user_id
    query = "SELECT * FROM users WHERE id = " + raw
    db.execute(query)
"#;
        let dfgs = extract_function_dfgs(SupportedLanguage::Python, src).unwrap();
        let f = dfgs.iter().find(|d| d.key.fn_name == "handler").unwrap();
        let sources = vec![TaintSource {
            binding: "user_id".to_string(),
            line: 2,
            label: "http_param".to_string(),
        }];
        let sinks = vec![TaintSink {
            rule_id: "SEC-01",
            line: 5,
            args: &["query"],
        }];

        // Positive: untrusted user_id -> raw -> query -> SEC-01 sink
        let flows = trace_intraprocedural_taint(f, &sources, &sinks, &HashSet::new());
        assert_eq!(flows.len(), 1);
        assert_eq!(flows[0].rule_id, "SEC-01");
        assert_eq!(flows[0].path, vec!["user_id", "raw", "query"]);

        // Negative: sanitizer on `raw` breaks the taint chain
        let mut sanitizers = HashSet::new();
        sanitizers.insert("raw".to_string());
        let blocked = trace_intraprocedural_taint(f, &sources, &sinks, &sanitizers);
        assert!(blocked.is_empty(), "sanitizer must block taint flow");

        // Negative: unrelated untainted argument produces no flow
        let safe_sinks = vec![TaintSink {
            rule_id: "SEC-01",
            line: 5,
            args: &["constant_sql"],
        }];
        assert!(trace_intraprocedural_taint(f, &sources, &safe_sinks, &HashSet::new()).is_empty());
    }
}
