//! Self-contained [`ReviewProofBundle`] promoting [`ReviewPack`] with verification evidence,
//! guardrail findings, dead-code SCCs, OCC status, spec-check attestation, and CI exit gating.

use serde::{Deserialize, Serialize};

use crate::review_pack::{P2pRegressionTest, ReviewFileSummary, ReviewPack};
use crate::types::TestSliceConfidence;

/// Structured finding or evidence entry stored in [`ReviewProofBundle`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProofFinding {
    /// Repository-relative file path associated with this finding.
    pub file_path: String,
    /// Optional symbol or function identifier.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Short stable category/kind tag (e.g. `cfg_delta`, `dfg_shadowing`, `schema_drop`, `occ_mismatch`).
    pub kind: String,
    /// Human-readable verification summary.
    pub message: String,
    /// True strictly for confirmed destructive schema breakages (column drops/renames).
    #[serde(default)]
    pub confirmed_schema_breakage: bool,
}

/// Attestation record of a `[spec.check]` run embedded in [`ReviewProofBundle`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SpecCheckEvidence {
    /// Check identifier from `.tarkik/spec.toml`.
    pub name: String,
    /// Whether the check command exited with status 0.
    pub passed: bool,
    /// Raw process exit code.
    pub exit_code: i32,
    /// Whether tracked source files changed after the recorded attestation.
    pub stale: bool,
}

/// Self-contained verification proof dossier superseding bare [`ReviewPack`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewProofBundle {
    /// Diff target description (e.g. `HEAD`, `main..HEAD`, or `working-tree`).
    pub diff_range: String,
    /// Modified files grouped and ordered by semantic risk.
    pub files: Vec<ReviewFileSummary>,
    /// Pass-to-pass (`P2P`) regression tests from 2-hop `TestedBy` traversal.
    pub p2p_regression_tests: Vec<P2pRegressionTest>,
    /// Untouched `FILE_CHANGES_WITH` companion files from SQLite `co_changes`.
    pub untouched_coupled_files: Vec<String>,
    /// Advisory human-review escalation flag.
    pub requires_human_checkpoint: bool,
    /// Reasons explaining `requires_human_checkpoint`.
    pub escalation_reasons: Vec<String>,
    /// Count of objective verification hard errors (boundary violations, syntax/hard gates).
    pub hard_errors: usize,
    /// Semantic control-flow deltas detected across the diff.
    pub cfg_deltas: Vec<ProofFinding>,
    /// Lazy intra-procedural data-flow advisories (`DeadOverwrite`, `ShadowedLiveVar`, etc.).
    pub dfg_warnings: Vec<ProofFinding>,
    /// `@generated` header, config/feature key parity, and SQL/ORM schema drop findings.
    pub guardrail_findings: Vec<ProofFinding>,
    /// Unreachable dead-code strongly connected components discovered across the project.
    pub dead_code_sccs: Vec<ProofFinding>,
    /// Optimistic concurrency control (`expected_symbol_hashes`) conflicts, if any.
    pub occ_conflicts: Vec<ProofFinding>,
    /// Epistemic confidence of the discovered test slice (`TraceBacked` vs `StaticOnlyPartial`).
    pub test_confidence: TestSliceConfidence,
    /// Recorded `.tarkik/spec.toml` `[spec.check]` attestations.
    pub spec_check_runs: Vec<SpecCheckEvidence>,
}

impl ReviewProofBundle {
    /// Upgrades an existing [`ReviewPack`] into a [`ReviewProofBundle`].
    pub fn from_review_pack(pack: ReviewPack, test_confidence: TestSliceConfidence) -> Self {
        let mut bundle = Self {
            diff_range: pack.diff_range,
            files: pack.files,
            p2p_regression_tests: pack.p2p_regression_tests,
            untouched_coupled_files: pack.untouched_coupled_files,
            requires_human_checkpoint: pack.requires_human_checkpoint,
            escalation_reasons: pack.escalation_reasons,
            hard_errors: 0,
            cfg_deltas: Vec::new(),
            dfg_warnings: Vec::new(),
            guardrail_findings: Vec::new(),
            dead_code_sccs: Vec::new(),
            occ_conflicts: Vec::new(),
            test_confidence,
            spec_check_runs: Vec::new(),
        };
        bundle.normalize_deterministic();
        bundle
    }

    /// Sorts every collection deterministically so JSON and Markdown outputs are reproducible.
    pub fn normalize_deterministic(&mut self) {
        self.files.sort_by(|a, b| a.file_path.cmp(&b.file_path));
        self.p2p_regression_tests.sort_by(|a, b| {
            a.test_name
                .cmp(&b.test_name)
                .then_with(|| a.hops.cmp(&b.hops))
        });
        self.untouched_coupled_files.sort();
        self.untouched_coupled_files.dedup();
        self.escalation_reasons.sort();
        self.escalation_reasons.dedup();
        self.cfg_deltas.sort();
        self.dfg_warnings.sort();
        self.guardrail_findings.sort();
        self.dead_code_sccs.sort();
        self.occ_conflicts.sort();
        self.spec_check_runs.sort();
    }

    /// Returns `true` when `--fail-on-unverified` should exit with status `1`.
    ///
    /// Gates strictly on objective verification failures (`hard_errors > 0`, failed/stale
    /// `spec_check_runs`, `occ_conflicts`, or confirmed destructive schema breakage).
    /// `requires_human_checkpoint` remains advisory unless `strict_checkpoint` is enabled.
    pub fn should_fail_on_unverified(&self, strict_checkpoint: bool) -> bool {
        let objective_fail = self.hard_errors > 0
            || !self.occ_conflicts.is_empty()
            || self.spec_check_runs.iter().any(|s| !s.passed || s.stale)
            || self
                .guardrail_findings
                .iter()
                .any(|g| g.confirmed_schema_breakage);
        objective_fail || (strict_checkpoint && self.requires_human_checkpoint)
    }

    /// Formats the proof bundle as deterministic Markdown suitable for PR checks or CI logs.
    pub fn to_markdown(&self) -> String {
        let mut out = format!("# Tarkik Review Proof (`{}`)\n\n", self.diff_range);
        out.push_str(&format!(
            "- **Hard Errors:** {}\n- **Test Slice Confidence:** {:?}\n- **Advisory Human Checkpoint:** {}\n\n",
            self.hard_errors, self.test_confidence, self.requires_human_checkpoint
        ));
        if self.requires_human_checkpoint && !self.escalation_reasons.is_empty() {
            out.push_str("## Escalation Advisories\n");
            for r in &self.escalation_reasons {
                out.push_str(&format!("- {r}\n"));
            }
            out.push('\n');
        }
        if !self.files.is_empty() {
            out.push_str("## Modified Files\n");
            for f in &self.files {
                out.push_str(&format!(
                    "- `[{:?}]` `{}` (symbols: {}, commits: {}, bugfixes: {})\n",
                    f.bucket, f.file_path, f.symbol_count, f.churn.0, f.churn.1
                ));
            }
            out.push('\n');
        }
        for (title, items) in [
            ("OCC Conflicts", &self.occ_conflicts),
            ("Guardrail Findings", &self.guardrail_findings),
            ("Control-Flow Deltas", &self.cfg_deltas),
            ("Data-Flow Advisories", &self.dfg_warnings),
            ("Dead-Code SCC Islands", &self.dead_code_sccs),
        ] {
            if !items.is_empty() {
                out.push_str(&format!("## {title}\n"));
                for item in items {
                    let sym = item
                        .symbol
                        .as_deref()
                        .map(|s| format!(" ({s})"))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "- `[{}]` `{}`{}: {}\n",
                        item.kind, item.file_path, sym, item.message
                    ));
                }
                out.push('\n');
            }
        }
        if !self.spec_check_runs.is_empty() {
            out.push_str("## Spec Checks\n");
            for s in &self.spec_check_runs {
                out.push_str(&format!(
                    "- `{}`: passed={}, exit_code={}, stale={}\n",
                    s.name, s.passed, s.exit_code, s.stale
                ));
            }
            out.push('\n');
        }
        if !self.p2p_regression_tests.is_empty() {
            out.push_str("## P2P Regression Tests\n");
            for t in &self.p2p_regression_tests {
                out.push_str(&format!("- `{}` ({}-hop)\n", t.test_name, t.hops));
            }
            out.push('\n');
        }
        if !self.untouched_coupled_files.is_empty() {
            out.push_str("## Untouched Coupled Files\n");
            for c in &self.untouched_coupled_files {
                out.push_str(&format!("- `{c}`\n"));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review_pack::ReviewBucket;

    fn sample_pack() -> ReviewPack {
        ReviewPack {
            diff_range: "HEAD".to_string(),
            files: vec![ReviewFileSummary {
                file_path: "src/b.rs".to_string(),
                bucket: ReviewBucket::CoreLogic,
                symbol_count: 2,
                churn: (3, 1),
            }],
            p2p_regression_tests: Vec::new(),
            untouched_coupled_files: Vec::new(),
            requires_human_checkpoint: true,
            escalation_reasons: vec!["core logic edited".to_string()],
        }
    }

    #[test]
    fn test_review_proof_bundle_fail_on_unverified_strict_gating() {
        let bundle = ReviewProofBundle::from_review_pack(
            sample_pack(),
            TestSliceConfidence::StaticOnlyPartial,
        );
        // Advisory human checkpoint alone must NOT fail unless --strict-checkpoint is requested.
        assert!(!bundle.should_fail_on_unverified(false));
        assert!(bundle.should_fail_on_unverified(true));

        let mut with_schema_break = bundle.clone();
        with_schema_break.guardrail_findings.push(ProofFinding {
            file_path: "migrations/002_drop.sql".to_string(),
            symbol: Some("users.email".to_string()),
            kind: "schema_drop".to_string(),
            message: "DROP COLUMN email".to_string(),
            confirmed_schema_breakage: true,
        });
        assert!(with_schema_break.should_fail_on_unverified(false));

        let mut with_failed_spec = bundle;
        with_failed_spec.spec_check_runs.push(SpecCheckEvidence {
            name: "unit".to_string(),
            passed: false,
            exit_code: 1,
            stale: false,
        });
        assert!(with_failed_spec.should_fail_on_unverified(false));
    }

    #[test]
    fn test_review_proof_bundle_deterministic_sorting_and_markdown() {
        let mut pack = sample_pack();
        pack.files.push(ReviewFileSummary {
            file_path: "src/a.rs".to_string(),
            bucket: ReviewBucket::HighRiskApiOrSchema,
            symbol_count: 1,
            churn: (1, 0),
        });
        let bundle = ReviewProofBundle::from_review_pack(pack, TestSliceConfidence::TraceBacked);
        assert_eq!(bundle.files[0].file_path, "src/a.rs");
        assert_eq!(bundle.files[1].file_path, "src/b.rs");
        let md = bundle.to_markdown();
        assert!(md.contains("# Tarkik Review Proof (`HEAD`)"));
        assert!(md.contains("TraceBacked"));
    }
}
