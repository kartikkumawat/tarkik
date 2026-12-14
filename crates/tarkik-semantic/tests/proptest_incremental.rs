use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use proptest::prelude::*;
use tarkik_core::{FileId, SymbolKind};
use tarkik_language::LanguageRegistry;
use tarkik_semantic::{SemanticPipeline, SymbolRecord};
use tempfile::tempdir;

#[derive(Debug, Clone)]
enum RepoFileOp {
    Create {
        slot: u8,
        is_rust: bool,
        fn_ids: Vec<u16>,
    },
    Edit {
        pick: usize,
        fn_ids: Vec<u16>,
        extra_comment: bool,
    },
    Rename {
        pick: usize,
        new_slot: u8,
    },
    Delete {
        pick: usize,
    },
}

fn prop_config() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(128);
    let max_shrink_iters = std::env::var("PROPTEST_MAX_SHRINK_ITERS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(256);
    ProptestConfig {
        cases,
        max_shrink_iters,
        ..ProptestConfig::default()
    }
}

fn render_source(is_rust: bool, file_tag: &str, fn_ids: &[u16], extra_comment: bool) -> String {
    let mut out = String::new();
    if extra_comment {
        out.push_str(if is_rust {
            "// edited incrementally\n"
        } else {
            "# edited incrementally\n"
        });
    }
    // Keep function names distinct within a file by deduplicating IDs in order.
    let mut seen = HashSet::new();
    for &raw_id in fn_ids {
        let id = raw_id % 100;
        if !seen.insert(id) {
            continue;
        }
        if is_rust {
            out.push_str(&format!(
                "pub fn fn_{file_tag}_{id}(x: i32) -> i32 {{ x + {id} }}\n"
            ));
        } else {
            out.push_str(&format!(
                "def fn_{file_tag}_{id}(x: int) -> int:\n    return x + {id}\n\n"
            ));
        }
    }
    if out.is_empty() {
        out.push_str(if is_rust {
            "pub const EMPTY_FLAG: bool = true;\n"
        } else {
            "EMPTY_FLAG = 1\n"
        });
    }
    out
}

fn apply_incremental_delta(
    pipeline: &SemanticPipeline,
    root: &Path,
    existing_hashes: &mut HashMap<String, String>,
    path_to_file_id: &mut HashMap<String, FileId>,
) {
    let discovery = pipeline
        .discover_incremental_changes(root, existing_hashes)
        .expect("discover incremental changes");

    let active_set: HashSet<&str> = discovery
        .active_supported_paths
        .iter()
        .map(String::as_str)
        .collect();

    let removed_paths: Vec<String> = path_to_file_id
        .keys()
        .filter(|p| !active_set.contains(p.as_str()))
        .cloned()
        .collect();
    for rel_path in removed_paths {
        if let Some(old_fid) = path_to_file_id.remove(&rel_path) {
            pipeline.symbol_table().remove_file(old_fid);
        }
        existing_hashes.remove(&rel_path);
    }

    if discovery.dirty_files.is_empty() {
        return;
    }

    let mut dirty_inputs: Vec<(FileId, _, Vec<SymbolRecord>)> =
        Vec::with_capacity(discovery.dirty_files.len());
    for src in discovery.dirty_files {
        let fid = path_to_file_id
            .get(&src.relative_path)
            .copied()
            .unwrap_or_else(|| pipeline.allocate_file_id());
        let existing_syms: Vec<SymbolRecord> = pipeline
            .symbol_table()
            .find_in_file(fid)
            .into_iter()
            .filter_map(|sid| pipeline.symbol_table().get(sid))
            .collect();
        dirty_inputs.push((fid, src, existing_syms));
    }

    let proc_res = pipeline.process_dirty_files(dirty_inputs);
    for report in proc_res.reports {
        existing_hashes.insert(
            report.relative_path.clone(),
            report.revision.as_str().to_string(),
        );
        path_to_file_id.insert(report.relative_path.clone(), report.semantic.file_id);
    }
}

fn collect_live_symbols(pipeline: &SemanticPipeline) -> Vec<(String, SymbolKind)> {
    let interner = pipeline.interner();
    let mut syms: Vec<(String, SymbolKind)> = pipeline
        .symbol_table()
        .all_records()
        .into_iter()
        .map(|rec| {
            let qname = interner
                .resolve(rec.qualified_name)
                .map(|s| s.to_string())
                .unwrap_or_default();
            (qname, rec.kind)
        })
        .collect();
    syms.sort();
    syms
}

fn repo_op_strategy() -> impl Strategy<Value = RepoFileOp> {
    prop_oneof![
        (0u8..8, any::<bool>(), prop::collection::vec(0u16..50, 0..4)).prop_map(
            |(slot, is_rust, fn_ids)| RepoFileOp::Create {
                slot,
                is_rust,
                fn_ids,
            }
        ),
        (
            any::<usize>(),
            prop::collection::vec(0u16..50, 0..4),
            any::<bool>()
        )
            .prop_map(|(pick, fn_ids, extra_comment)| RepoFileOp::Edit {
                pick,
                fn_ids,
                extra_comment,
            }),
        (any::<usize>(), 0u8..8).prop_map(|(pick, new_slot)| RepoFileOp::Rename { pick, new_slot }),
        any::<usize>().prop_map(|pick| RepoFileOp::Delete { pick }),
    ]
}

proptest! {
    #![proptest_config(prop_config())]

    #[test]
    fn prop_incremental_state_machine_matches_cold_ingest(
        ops in prop::collection::vec(repo_op_strategy(), 1..=8),
    ) {
        let dir = tempdir().expect("tempdir");
        let root = dir.path();
        fs::create_dir_all(root.join("src")).expect("create src");

        // Start from a known initial seed file so cold baseline and incremental state begin aligned.
        let seed_rel = "src/seed.rs".to_string();
        fs::write(root.join(&seed_rel), render_source(true, "seed", &[1], false)).expect("write seed");

        let registry = Arc::new(LanguageRegistry::new());
        let inc_pipeline = SemanticPipeline::new(Arc::clone(&registry));
        let init_summary = inc_pipeline.ingest_repository(root).expect("initial ingest");

        let mut existing_hashes: HashMap<String, String> = HashMap::new();
        let mut path_to_file_id: HashMap<String, FileId> = HashMap::new();
        for f in &init_summary.files {
            existing_hashes.insert(f.relative_path.clone(), f.revision.as_str().to_string());
            path_to_file_id.insert(f.relative_path.clone(), f.semantic.file_id);
        }

        let mut active_files: Vec<(String, bool)> = vec![(seed_rel, true)];
        let mut rename_seq: usize = 0;

        for op in ops {
            match op {
                RepoFileOp::Create { slot, is_rust, fn_ids } => {
                    let ext = if is_rust { "rs" } else { "py" };
                    let rel = format!("src/mod_{slot}.{ext}");
                    let tag = format!("m{slot}_{ext}");
                    let content = render_source(is_rust, &tag, &fn_ids, false);
                    fs::write(root.join(&rel), content).expect("create file");
                    if !active_files.iter().any(|(p, _)| p == &rel) {
                        active_files.push((rel, is_rust));
                    }
                }
                RepoFileOp::Edit { pick, fn_ids, extra_comment } => {
                    if !active_files.is_empty() {
                        let idx = pick % active_files.len();
                        let (rel, is_rust) = active_files[idx].clone();
                        let tag = format!("e{idx}_{}", rename_seq);
                        let content = render_source(is_rust, &tag, &fn_ids, extra_comment);
                        fs::write(root.join(&rel), content).expect("edit file");
                    }
                }
                RepoFileOp::Rename { pick, new_slot } => {
                    if !active_files.is_empty() {
                        let idx = pick % active_files.len();
                        let (old_rel, is_rust) = active_files[idx].clone();
                        let ext = if is_rust { "rs" } else { "py" };
                        rename_seq += 1;
                        let new_rel = format!("src/ren_{new_slot}_{rename_seq}.{ext}");
                        if old_rel != new_rel && !active_files.iter().any(|(p, _)| p == &new_rel) {
                            fs::rename(root.join(&old_rel), root.join(&new_rel)).expect("rename file");
                            active_files[idx].0 = new_rel;
                        }
                    }
                }
                RepoFileOp::Delete { pick } => {
                    if !active_files.is_empty() {
                        let idx = pick % active_files.len();
                        let (rel, _) = active_files.remove(idx);
                        fs::remove_file(root.join(&rel)).expect("delete file");
                    }
                }
            }

            apply_incremental_delta(
                &inc_pipeline,
                root,
                &mut existing_hashes,
                &mut path_to_file_id,
            );

            let cold_pipeline = SemanticPipeline::new(Arc::clone(&registry));
            let cold_summary = cold_pipeline.ingest_repository(root).expect("cold ingest");

            prop_assert_eq!(
                path_to_file_id.len(),
                cold_summary.source_files_analyzed,
                "active file count must match cold ingest"
            );
            prop_assert_eq!(
                inc_pipeline.symbol_table().len(),
                cold_pipeline.symbol_table().len(),
                "live symbol count must match cold ingest"
            );
            prop_assert_eq!(
                collect_live_symbols(&inc_pipeline),
                collect_live_symbols(&cold_pipeline),
                "live symbol names and kinds must match cold ingest"
            );
        }
    }
}
