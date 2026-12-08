//! Incremental git churn and `FILE_CHANGES_WITH` co-change ingestion into SQLite.
//!
//! Designed to keep `verify_diff` and `review-pack` queries under `< 2 ms` via
//! precomputed integer-keyed SQLite tables (`file_churn`, `co_changes`, `git_meta`),
//! while preventing merge-commit quadratic bloat (`--no-merges`, `max_commit_files = 30`,
//! `500`-commit bootstrap cap) and handling rebases/shallow clones cleanly.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::db::StorageEngine;
use crate::error::StorageResult;

/// Maximum commits scanned on initial bootstrap or rebase recovery.
pub const MAX_BOOTSTRAP_COMMITS: usize = 500;

/// Commits touching more than this many files are skipped to prevent $\binom{N}{2}$ refactor bloat.
pub const MAX_COMMIT_FILES: usize = 30;

/// Co-change coupling hit returned by [`StorageEngine::query_co_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoChangeHit {
    /// Modified/queried file path.
    pub source_file: String,
    /// Coupled companion file path that historically changes alongside `source_file`.
    pub coupled_file: String,
    /// Number of bounded commits where both files changed together.
    pub co_count: u32,
}

/// Summary of an incremental git churn sync pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitChurnSyncReport {
    /// Current `HEAD` SHA if in a git repository.
    pub head_sha: Option<String>,
    /// Number of commits processed in this pass.
    pub commits_processed: usize,
    /// Whether history was reset (initial bootstrap or post-rebase/branch switch).
    pub reset_performed: bool,
    /// Whether the repository was skipped (non-git or shallow clone).
    pub skipped: bool,
}

fn run_git(repo_root: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(repo_root)
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn is_shallow_repo(repo_root: &Path) -> bool {
    run_git(repo_root, &["rev-parse", "--is-shallow-repository"])
        .is_some_and(|s| s.eq_ignore_ascii_case("true"))
}

fn is_bugfix_subject(subject: &str) -> bool {
    let lower = subject.to_ascii_lowercase();
    lower.starts_with("fix")
        || lower.contains("bug")
        || lower.contains("hotfix")
        || lower.contains("panic")
        || lower.contains("leak")
        || lower.contains("crash")
        || lower.contains("regression")
}

/// Incrementally ingests git commit churn and co-change coupling into SQLite.
///
/// Degrades gracefully in non-git directories or shallow clones (`--depth 1`).
pub fn sync_git_history_incremental(
    storage: &StorageEngine,
    repo_root: &Path,
) -> StorageResult<GitChurnSyncReport> {
    let Some(head_sha) = run_git(repo_root, &["rev-parse", "HEAD"]) else {
        return Ok(GitChurnSyncReport {
            skipped: true,
            ..Default::default()
        });
    };
    if is_shallow_repo(repo_root) {
        return Ok(GitChurnSyncReport {
            head_sha: Some(head_sha),
            skipped: true,
            ..Default::default()
        });
    }

    let last_sha = storage.get_git_meta("last_git_sha")?;
    if last_sha.as_deref() == Some(head_sha.as_str()) {
        return Ok(GitChurnSyncReport {
            head_sha: Some(head_sha),
            commits_processed: 0,
            reset_performed: false,
            skipped: false,
        });
    }

    let is_ancestor = match last_sha.as_deref() {
        Some(prev) => run_git(repo_root, &["merge-base", "--is-ancestor", prev, "HEAD"]).is_some(),
        None => false,
    };

    let reset_performed = !is_ancestor;
    let range_arg = if is_ancestor {
        format!("{}..HEAD", last_sha.as_deref().unwrap_or_default())
    } else {
        format!("-n{MAX_BOOTSTRAP_COMMITS}")
    };

    let mut args = vec![
        "log",
        "--no-merges",
        "--name-only",
        "--pretty=format:__TARKIK_COMMIT__%s",
    ];
    if is_ancestor {
        args.push(&range_arg);
    } else {
        args.push(&range_arg);
        args.push("HEAD");
    }

    let Some(log_output) = run_git(repo_root, &args) else {
        return Ok(GitChurnSyncReport {
            head_sha: Some(head_sha),
            skipped: true,
            ..Default::default()
        });
    };

    let commits = parse_git_log_commits(&log_output);
    let commits_processed = commits.len();
    storage.apply_git_churn_batch(&head_sha, reset_performed, &commits)?;

    Ok(GitChurnSyncReport {
        head_sha: Some(head_sha),
        commits_processed,
        reset_performed,
        skipped: false,
    })
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedCommit {
    pub is_bugfix: bool,
    pub files: Vec<String>,
}

pub(crate) fn parse_git_log_commits(raw: &str) -> Vec<ParsedCommit> {
    let mut commits = Vec::new();
    let mut current: Option<ParsedCommit> = None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(subject) = trimmed.strip_prefix("__TARKIK_COMMIT__") {
            if let Some(prev) = current.take() {
                if !prev.files.is_empty() {
                    commits.push(prev);
                }
            }
            current = Some(ParsedCommit {
                is_bugfix: is_bugfix_subject(subject),
                files: Vec::new(),
            });
        } else if !trimmed.is_empty() {
            if let Some(ref mut c) = current {
                c.files.push(trimmed.replace('\\', "/"));
            }
        }
    }
    if let Some(last) = current {
        if !last.files.is_empty() {
            commits.push(last);
        }
    }
    commits
}

impl StorageEngine {
    /// Reads all `(path, content_hash)` pairs from SQLite `files` for in-process `verify_diff`.
    pub fn query_tracked_file_hashes(&self) -> StorageResult<HashMap<String, String>> {
        self.with_reader(|conn| {
            let mut map = HashMap::new();
            let mut stmt = conn.prepare_cached("SELECT path, content_hash FROM files")?;
            let rows =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            for r in rows {
                let (p, h) = r?;
                map.insert(p, h);
            }
            Ok(map)
        })
    }

    /// Reads a value from `git_meta`.
    pub fn get_git_meta(&self, key: &str) -> StorageResult<Option<String>> {
        let key = key.to_string();
        self.with_reader(move |conn| {
            let mut stmt = conn.prepare_cached("SELECT value FROM git_meta WHERE key = ?1")?;
            let mut rows = stmt.query([key])?;
            if let Some(row) = rows.next()? {
                let v: String = row.get(0)?;
                Ok(Some(v))
            } else {
                Ok(None)
            }
        })
    }

    /// Applies parsed git commits into `file_churn`, `co_changes`, and `git_meta`.
    pub(crate) fn apply_git_churn_batch(
        &self,
        head_sha: &str,
        reset_tables: bool,
        commits: &[ParsedCommit],
    ) -> StorageResult<()> {
        let head_sha = head_sha.to_string();
        let commits = commits.to_vec();
        self.exec_write(move |conn| {
            let tx = conn.transaction()?;
            if reset_tables {
                tx.execute("DELETE FROM co_changes", [])?;
                tx.execute("DELETE FROM file_churn", [])?;
            }

            // Load path -> file_id map once
            let mut path_to_id: HashMap<String, i64> = HashMap::new();
            {
                let mut stmt = tx.prepare("SELECT file_id, path FROM files")?;
                let rows = stmt.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?;
                for r in rows {
                    let (id, p) = r?;
                    path_to_id.insert(p, id);
                }
            }

            {
                let mut churn_stmt = tx.prepare_cached(
                    "INSERT INTO file_churn (file_id, commit_count, bugfix_count) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(file_id) DO UPDATE SET \
                       commit_count = file_churn.commit_count + excluded.commit_count, \
                       bugfix_count = file_churn.bugfix_count + excluded.bugfix_count",
                )?;
                let mut co_stmt = tx.prepare_cached(
                    "INSERT INTO co_changes (file_a_id, file_b_id, co_count) VALUES (?1, ?2, 1) \
                     ON CONFLICT(file_a_id, file_b_id) DO UPDATE SET \
                       co_count = co_changes.co_count + 1",
                )?;

                for commit in &commits {
                    let mut ids: Vec<i64> = commit
                        .files
                        .iter()
                        .filter_map(|p| path_to_id.get(p).copied())
                        .collect();
                    ids.sort_unstable();
                    ids.dedup();

                    if ids.is_empty() {
                        continue;
                    }

                    let bug_inc = if commit.is_bugfix { 1i64 } else { 0i64 };
                    for &fid in &ids {
                        churn_stmt.execute(params![fid, 1i64, bug_inc])?;
                    }

                    // Skip bulk/refactor commits > MAX_COMMIT_FILES to prevent quadratic co_changes bloat
                    if ids.len() <= MAX_COMMIT_FILES {
                        for i in 0..ids.len() {
                            for j in (i + 1)..ids.len() {
                                co_stmt.execute(params![ids[i], ids[j]])?;
                            }
                        }
                    }
                }
            }

            tx.execute(
                "INSERT INTO git_meta (key, value) VALUES ('last_git_sha', ?1) \
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [head_sha],
            )?;

            tx.commit()?;
            Ok(())
        })
    }

    /// Queries `(commit_count, bugfix_count)` for the given relative file paths in `< 2 ms`.
    pub fn query_file_churn(
        &self,
        file_paths: &[&str],
    ) -> StorageResult<HashMap<String, (u32, u32)>> {
        let paths: Vec<String> = file_paths.iter().map(|p| (*p).to_string()).collect();
        self.with_reader(move |conn| {
            let mut out = HashMap::new();
            let mut stmt = conn.prepare_cached(
                "SELECT fc.commit_count, fc.bugfix_count \
                 FROM files f JOIN file_churn fc ON fc.file_id = f.file_id \
                 WHERE f.path = ?1",
            )?;
            for p in &paths {
                let mut rows = stmt.query([p])?;
                if let Some(row) = rows.next()? {
                    let cc: i64 = row.get(0)?;
                    let bc: i64 = row.get(1)?;
                    out.insert(p.clone(), (cc.max(0) as u32, bc.max(0) as u32));
                }
            }
            Ok(out)
        })
    }

    /// Queries coupled `FILE_CHANGES_WITH` companions for `file_paths` using both `(file_a_id, file_b_id)`
    /// and `idx_co_changes_b` in `< 2 ms`.
    pub fn query_co_changes(
        &self,
        file_paths: &[&str],
        min_co_count: u32,
        limit: usize,
    ) -> StorageResult<Vec<CoChangeHit>> {
        let paths: Vec<String> = file_paths.iter().map(|p| (*p).to_string()).collect();
        self.with_reader(move |conn| {
            let mut hits = Vec::new();
            let mut id_stmt = conn.prepare_cached("SELECT file_id FROM files WHERE path = ?1")?;
            let mut fwd_stmt = conn.prepare_cached(
                "SELECT f2.path, c.co_count \
                 FROM co_changes c JOIN files f2 ON f2.file_id = c.file_b_id \
                 WHERE c.file_a_id = ?1 AND c.co_count >= ?2 \
                 ORDER BY c.co_count DESC LIMIT ?3",
            )?;
            let mut rev_stmt = conn.prepare_cached(
                "SELECT f1.path, c.co_count \
                 FROM co_changes c JOIN files f1 ON f1.file_id = c.file_a_id \
                 WHERE c.file_b_id = ?1 AND c.co_count >= ?2 \
                 ORDER BY c.co_count DESC LIMIT ?3",
            )?;

            for p in &paths {
                let Ok(fid) = id_stmt.query_row([p], |r| r.get::<_, i64>(0)) else {
                    continue;
                };
                for row in fwd_stmt
                    .query_map(params![fid, min_co_count as i64, limit as i64], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })?
                {
                    let (coupled, cnt) = row?;
                    hits.push(CoChangeHit {
                        source_file: p.clone(),
                        coupled_file: coupled,
                        co_count: cnt.max(0) as u32,
                    });
                }
                for row in rev_stmt
                    .query_map(params![fid, min_co_count as i64, limit as i64], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                    })?
                {
                    let (coupled, cnt) = row?;
                    hits.push(CoChangeHit {
                        source_file: p.clone(),
                        coupled_file: coupled,
                        co_count: cnt.max(0) as u32,
                    });
                }
            }
            hits.sort_by_key(|h| std::cmp::Reverse(h.co_count));
            hits.truncate(limit);
            Ok(hits)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::FileId;

    #[test]
    fn test_co_changes_skips_bulk_commits_and_queries_symmetric() {
        let storage = StorageEngine::open_in_memory().unwrap();
        let paths: Vec<String> = (0..35).map(|i| format!("src/f{i}.rs")).collect();
        let hashes: Vec<String> = (0..35).map(|i| format!("rev{i}")).collect();
        let batch: Vec<(FileId, &str, &str, usize, usize, &str)> = (0..35)
            .map(|i| {
                (
                    FileId::new((i + 1) as u32),
                    paths[i].as_str(),
                    hashes[i].as_str(),
                    100usize,
                    10usize,
                    "rust",
                )
            })
            .collect();
        storage.upsert_files_batch(batch).unwrap();

        // Commit 1: 2 files -> recorded; Commit 2: 35 files (> 30) -> skipped; Commit 3: 55 files (> 50) -> skipped!
        let commits = vec![
            ParsedCommit {
                is_bugfix: true,
                files: vec!["src/f0.rs".into(), "src/f1.rs".into()],
            },
            ParsedCommit {
                is_bugfix: false,
                files: (0..35).map(|i| format!("src/f{i}.rs")).collect(),
            },
            ParsedCommit {
                is_bugfix: false,
                files: (0..55).map(|i| format!("src/f{}.rs", i % 35)).collect(),
            },
        ];
        storage
            .apply_git_churn_batch("sha_test_1", false, &commits)
            .unwrap();

        let churn = storage
            .query_file_churn(&["src/f0.rs", "src/f20.rs"])
            .unwrap();
        assert_eq!(churn.get("src/f0.rs"), Some(&(3, 1)));
        assert_eq!(churn.get("src/f20.rs"), Some(&(2, 0)));

        // f0 <-> f1 coupled, f20 has 0 co_changes because 35-file commit was skipped
        let hits_f1 = storage.query_co_changes(&["src/f1.rs"], 1, 10).unwrap();
        assert_eq!(hits_f1.len(), 1);
        assert_eq!(hits_f1[0].coupled_file, "src/f0.rs");

        let hits_f20 = storage.query_co_changes(&["src/f20.rs"], 1, 10).unwrap();
        assert!(hits_f20.is_empty());
    }
}
