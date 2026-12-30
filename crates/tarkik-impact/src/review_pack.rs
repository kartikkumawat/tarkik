//! Pre-PR Review Compression (`review_pack`), 2-Hop `P2P` Regression Discovery,
//! and Human-in-the-Loop Risk Escalation Policy (`.tarkik/policy.toml`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::{Deserialize, Serialize};
use tarkik_core::{RelationshipKind, StringInterner, SymbolId, SymbolKind};
use tarkik_graph::TarkikGraph;

/// Configurable escalation thresholds (overridable via `.tarkik/policy.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControlPlanePolicy {
    /// Downstream caller count threshold triggering `requires_human_checkpoint`.
    pub max_downstream_callers: usize,
    /// Path substrings treated as high-risk domains (`auth`, `billing`, `migration`, etc.).
    pub sensitive_paths: Vec<String>,
    /// Consecutive hard-error count triggering the 3-strike storm-breaker.
    pub max_consecutive_hard_failures: u32,
}

impl Default for ControlPlanePolicy {
    fn default() -> Self {
        Self {
            max_downstream_callers: 20,
            sensitive_paths: vec![
                "auth".to_string(),
                "billing".to_string(),
                "migration".to_string(),
                "crypto".to_string(),
                "secret".to_string(),
            ],
            max_consecutive_hard_failures: 3,
        }
    }
}

impl ControlPlanePolicy {
    /// Loads `.tarkik/policy.toml` if present, falling back to defaults cleanly.
    pub fn load(repo_root: &Path) -> Self {
        let mut policy = Self::default();
        let path = repo_root.join(".tarkik").join("policy.toml");
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return policy;
        };

        for line in raw.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = t.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                match key {
                    "max_downstream_callers" => {
                        if let Ok(n) = val.parse::<usize>() {
                            policy.max_downstream_callers = n;
                        }
                    }
                    "max_consecutive_hard_failures" => {
                        if let Ok(n) = val.parse::<u32>() {
                            policy.max_consecutive_hard_failures = n;
                        }
                    }
                    "sensitive_paths" => {
                        let inner = val.trim_start_matches('[').trim_end_matches(']');
                        let parsed: Vec<String> = inner
                            .split(',')
                            .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        if !parsed.is_empty() {
                            policy.sensitive_paths = parsed;
                        }
                    }
                    _ => {}
                }
            }
        }
        policy
    }
}

/// A pass-to-pass (`P2P`) regression test discovered via 2-hop `TestedBy` traversal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pRegressionTest {
    /// Test symbol name.
    pub test_name: String,
    /// Relative path to the test file (if known).
    pub file_path: Option<String>,
    /// Hop distance (`1` = direct test on modified symbol, `2` = test covering a caller).
    pub hops: u8,
}

/// Discovers exact pass-to-pass (`P2P`) regression tests within 2 hops of `modified_symbols`.
///
/// Ignores synthetic `SymbolKind::EnvVar` and `SymbolKind::Port` nodes so config parity
/// edges never pollute test discovery.
pub fn collect_p2p_regression_tests(
    graph: &TarkikGraph,
    interner: &StringInterner,
    modified_symbols: &[SymbolId],
    file_paths_by_id: &HashMap<u32, String>,
) -> Vec<P2pRegressionTest> {
    let mut seen = HashSet::new();
    let mut tests = Vec::new();

    for &sym_id in modified_symbols {
        let Some(node) = graph.get_node(sym_id) else {
            continue;
        };
        if matches!(node.kind, SymbolKind::EnvVar | SymbolKind::Port) {
            continue;
        }

        // Hop 1: direct TestedBy edges + direct callers
        for edge in graph.get_callers(sym_id) {
            if edge.relationship == RelationshipKind::TestedBy {
                if let Some(test_node) = graph.get_node(edge.target) {
                    if seen.insert(test_node.id) {
                        let name = interner
                            .resolve(test_node.qualified_name)
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| format!("sym#{}", test_node.id.as_u64()));
                        tests.push(P2pRegressionTest {
                            test_name: name,
                            file_path: file_paths_by_id.get(&test_node.file_id.as_u32()).cloned(),
                            hops: 1,
                        });
                    }
                }
            } else {
                // Hop 2: tests covering direct callers of the modified symbol
                for hop2 in graph.get_callers(edge.target) {
                    if hop2.relationship == RelationshipKind::TestedBy {
                        if let Some(test_node) = graph.get_node(hop2.target) {
                            if seen.insert(test_node.id) {
                                let name = interner
                                    .resolve(test_node.qualified_name)
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| format!("sym#{}", test_node.id.as_u64()));
                                tests.push(P2pRegressionTest {
                                    test_name: name,
                                    file_path: file_paths_by_id
                                        .get(&test_node.file_id.as_u32())
                                        .cloned(),
                                    hops: 2,
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    tests.sort_by(|a, b| {
        a.hops
            .cmp(&b.hops)
            .then_with(|| a.test_name.cmp(&b.test_name))
    });
    tests
}

fn count_transitive_caller_files(graph: &TarkikGraph, start: SymbolId, max_depth: usize) -> usize {
    let mut visited_syms = HashSet::new();
    let mut caller_files = HashSet::new();
    let mut q = VecDeque::new();
    visited_syms.insert(start);
    q.push_back((start, 0usize));

    while let Some((curr, depth)) = q.pop_front() {
        if depth >= max_depth {
            continue;
        }
        for edge in graph.get_callers(curr) {
            if visited_syms.insert(edge.target) {
                if let Some(node) = graph.get_node(edge.target) {
                    caller_files.insert(node.file_id);
                }
                q.push_back((edge.target, depth + 1));
            }
        }
    }
    caller_files.len()
}

/// Evaluates deterministic human-in-the-loop escalation triggers.
pub fn evaluate_escalation(
    graph: &TarkikGraph,
    interner: &StringInterner,
    modified_files: &[String],
    modified_symbols: &[SymbolId],
    file_churn: &HashMap<String, (u32, u32)>,
    consecutive_hard_failures: u32,
    policy: &ControlPlanePolicy,
) -> (bool, Vec<String>) {
    let mut reasons = Vec::new();

    if consecutive_hard_failures >= policy.max_consecutive_hard_failures {
        reasons.push(format!(
            "3-strike storm-breaker: {consecutive_hard_failures} consecutive hard failures reached threshold ({})",
            policy.max_consecutive_hard_failures
        ));
    }

    for path in modified_files {
        let lower = path.replace('\\', "/").to_ascii_lowercase();
        if let Some(matched) = policy
            .sensitive_paths
            .iter()
            .find(|s| lower.contains(&s.to_ascii_lowercase()))
        {
            reasons.push(format!("Sensitive path modified ('{matched}'): {path}"));
        }
        if let Some(&(commits, bugfixes)) = file_churn.get(path) {
            if bugfixes >= 3 || commits >= 15 {
                reasons.push(format!(
                    "High-churn hotspot modified ({commits} commits, {bugfixes} bugfixes): {path}"
                ));
            }
        }
    }

    let mut max_callers = 0usize;
    let mut max_sym_name = String::new();
    for &sym_id in modified_symbols {
        let callers = graph.get_callers(sym_id).len();
        let sym_name = graph
            .get_node(sym_id)
            .and_then(|n| interner.resolve(n.qualified_name).map(|s| s.to_string()))
            .unwrap_or_default();
        if callers > max_callers {
            max_callers = callers;
            max_sym_name = sym_name.clone();
        }
        let downstream_files = count_transitive_caller_files(graph, sym_id, 3);
        if downstream_files > policy.max_downstream_callers {
            reasons.push(format!(
                "Wide blast radius on '{sym_name}': {downstream_files} downstream files (> {})",
                policy.max_downstream_callers
            ));
        }
    }
    if max_callers > policy.max_downstream_callers {
        reasons.push(format!(
            "High fan-in symbol '{max_sym_name}' has {max_callers} direct callers (> {})",
            policy.max_downstream_callers
        ));
    }

    reasons.sort();
    reasons.dedup();
    (!reasons.is_empty(), reasons)
}

/// Semantic change bucket for human-first `review_pack` compression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewBucket {
    /// Public API, schema, migration, or security-sensitive changes (shown first).
    HighRiskApiOrSchema,
    /// Core logic / behavior changes.
    CoreLogic,
    /// Mechanical refactors, tests, or documentation (folded).
    MechanicalOrTests,
}

/// A file entry inside [`ReviewPack`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewFileSummary {
    /// Relative path.
    pub file_path: String,
    /// Semantic priority bucket.
    pub bucket: ReviewBucket,
    /// Number of symbols in this file.
    pub symbol_count: usize,
    /// Git churn `(commits, bugfixes)` from SQLite.
    pub churn: (u32, u32),
}

/// Human-first pre-PR verification dossier (`tarkik review-pack` / `verify_diff(mode="review")`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewPack {
    /// Diff target description (e.g. `main..HEAD` or `working-tree`).
    pub diff_range: String,
    /// Files grouped and ordered by semantic risk (API/schema first, mechanical folded).
    pub files: Vec<ReviewFileSummary>,
    /// Exact pass-to-pass (`P2P`) regression tests from 2-hop `TestedBy` traversal.
    pub p2p_regression_tests: Vec<P2pRegressionTest>,
    /// Untouched `FILE_CHANGES_WITH` companion files from SQLite `co_changes`.
    pub untouched_coupled_files: Vec<String>,
    /// Deterministic escalation flag.
    pub requires_human_checkpoint: bool,
    /// Reasons triggering `requires_human_checkpoint`.
    pub escalation_reasons: Vec<String>,
}

impl ReviewPack {
    /// Formats the dossier as concise Markdown for PR descriptions or CLI output.
    pub fn to_markdown(&self) -> String {
        let mut out = format!("# Tarkik Review Pack (`{}`)\n\n", self.diff_range);
        if self.requires_human_checkpoint {
            out.push_str("## Escalation Required (`requires_human_checkpoint: true`)\n");
            for r in &self.escalation_reasons {
                out.push_str(&format!("- {r}\n"));
            }
            out.push('\n');
        }
        out.push_str("## Semantic Change Groups\n");
        for f in &self.files {
            out.push_str(&format!(
                "- `[{:?}]` `{}` (symbols: {}, commits: {}, bugfixes: {})\n",
                f.bucket, f.file_path, f.symbol_count, f.churn.0, f.churn.1
            ));
        }
        if !self.untouched_coupled_files.is_empty() {
            out.push_str("\n## Untouched Coupled Files (`FILE_CHANGES_WITH`)\n");
            for c in &self.untouched_coupled_files {
                out.push_str(&format!("- `{c}`\n"));
            }
        }
        if !self.p2p_regression_tests.is_empty() {
            out.push_str("\n## Pass-to-Pass (`P2P`) Regression Tests (2-Hop)\n");
            for t in &self.p2p_regression_tests {
                out.push_str(&format!("- `{}` ({}-hop)\n", t.test_name, t.hops));
            }
        }
        out
    }
}

/// Builds a compressed [`ReviewPack`] from modified files, symbols, and SQLite churn/co-change data.
#[allow(clippy::too_many_arguments)]
pub fn build_review_pack(
    diff_range: &str,
    graph: &TarkikGraph,
    interner: &StringInterner,
    modified_files: &[String],
    modified_symbols: &[SymbolId],
    file_paths_by_id: &HashMap<u32, String>,
    file_churn: &HashMap<String, (u32, u32)>,
    untouched_coupled_files: Vec<String>,
    consecutive_hard_failures: u32,
    policy: &ControlPlanePolicy,
) -> ReviewPack {
    let mut symbol_counts_by_path: HashMap<&str, usize> = HashMap::new();
    for &sym_id in modified_symbols {
        if let Some(node) = graph.get_node(sym_id) {
            if let Some(path) = file_paths_by_id.get(&node.file_id.as_u32()) {
                *symbol_counts_by_path.entry(path.as_str()).or_insert(0) += 1;
            }
        }
    }

    let mut files: Vec<ReviewFileSummary> = modified_files
        .iter()
        .map(|path| {
            let lower = path.to_ascii_lowercase();
            let bucket = if policy
                .sensitive_paths
                .iter()
                .any(|s| lower.contains(&s.to_ascii_lowercase()))
                || lower.contains("schema")
                || lower.contains("api")
            {
                ReviewBucket::HighRiskApiOrSchema
            } else if lower.contains("test") || lower.ends_with(".md") {
                ReviewBucket::MechanicalOrTests
            } else {
                ReviewBucket::CoreLogic
            };
            let churn = file_churn.get(path).copied().unwrap_or((0, 0));
            let symbol_count = symbol_counts_by_path
                .get(path.as_str())
                .copied()
                .unwrap_or(0);
            ReviewFileSummary {
                file_path: path.clone(),
                bucket,
                symbol_count,
                churn,
            }
        })
        .collect();

    files.sort_by(|a, b| {
        a.bucket
            .cmp(&b.bucket)
            .then_with(|| a.file_path.cmp(&b.file_path))
    });

    let p2p_regression_tests =
        collect_p2p_regression_tests(graph, interner, modified_symbols, file_paths_by_id);
    let (requires_human_checkpoint, escalation_reasons) = evaluate_escalation(
        graph,
        interner,
        modified_files,
        modified_symbols,
        file_churn,
        consecutive_hard_failures,
        policy,
    );

    ReviewPack {
        diff_range: diff_range.to_string(),
        files,
        p2p_regression_tests,
        untouched_coupled_files,
        requires_human_checkpoint,
        escalation_reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::{Confidence, FileId, Span, Visibility};
    use tarkik_graph::{GraphEdge, GraphNode};

    #[test]
    fn test_p2p_2hop_skips_synthetic_env_nodes_and_triggers_escalation() {
        let interner = StringInterner::new();
        let mut graph = TarkikGraph::new();
        let s_target = SymbolId::new(1);
        let s_caller = SymbolId::new(2);
        let s_test = SymbolId::new(3);
        let s_env = SymbolId::new(4);

        for (id, name, kind) in [
            (s_target, "charge_card", SymbolKind::Function),
            (s_caller, "checkout", SymbolKind::Function),
            (s_test, "test_checkout", SymbolKind::Function),
            (s_env, "env::STRIPE_KEY", SymbolKind::EnvVar),
        ] {
            let sid = interner.intern(name);
            graph.add_node(GraphNode::new(
                id,
                sid,
                sid,
                kind,
                Visibility::Public,
                FileId::new(1),
                Span::default(),
                Confidence::Confirmed,
                false,
            ));
        }
        graph
            .add_edge(
                s_caller,
                s_target,
                GraphEdge::new(RelationshipKind::Calls, Confidence::Confirmed),
            )
            .unwrap();
        graph
            .add_edge(
                s_test,
                s_caller,
                GraphEdge::new(RelationshipKind::TestedBy, Confidence::Confirmed),
            )
            .unwrap();

        let files_by_id = HashMap::from([(1u32, "src/billing/checkout.rs".to_string())]);
        let p2p = collect_p2p_regression_tests(&graph, &interner, &[s_target, s_env], &files_by_id);
        assert_eq!(p2p.len(), 1);
        assert_eq!(p2p[0].test_name, "test_checkout");
        assert_eq!(p2p[0].hops, 2);

        let pack = build_review_pack(
            "main..HEAD",
            &graph,
            &interner,
            &["src/billing/checkout.rs".to_string()],
            &[s_target],
            &files_by_id,
            &HashMap::new(),
            vec![],
            0,
            &ControlPlanePolicy::default(),
        );
        assert!(pack.requires_human_checkpoint);
        assert!(pack
            .escalation_reasons
            .iter()
            .any(|r| r.contains("billing")));
    }
}
