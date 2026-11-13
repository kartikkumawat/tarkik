use crate::scanner::DiscoveredFile;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use tarkik_core::RevisionId;

/// Represents the differential change between two repository scan snapshots.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeSet {
    /// Newly discovered files.
    pub added: Vec<DiscoveredFile>,
    /// Existing files whose content BLAKE3 hash changed.
    pub modified: Vec<DiscoveredFile>,
    /// Relative paths of files that have been deleted or excluded.
    pub deleted: Vec<String>,
    /// Count of files whose content remained identical.
    pub unchanged_count: usize,
}

impl ChangeSet {
    /// Returns true if no files were added, modified, or deleted.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.modified.is_empty() && self.deleted.is_empty()
    }

    /// Total number of changed files (added + modified + deleted).
    pub fn total_changes(&self) -> usize {
        self.added.len() + self.modified.len() + self.deleted.len()
    }

    /// Produces a human-readable one-line summary of changes.
    pub fn summary(&self) -> String {
        format!(
            "+{} added, ~{} modified, -{} deleted ({} unchanged)",
            self.added.len(),
            self.modified.len(),
            self.deleted.len(),
            self.unchanged_count
        )
    }
}

/// Differential engine computing changes between repository states.
pub struct RepositoryDiff;

impl RepositoryDiff {
    /// Computes delta between two sorted snapshots using a linear O(N) two-pointer pass.
    ///
    /// Requires that both `previous` and `current` are sorted by `relative_path`
    /// (the default invariant established by `RepositoryScanner`).
    pub fn compute_delta(previous: &[DiscoveredFile], current: &[DiscoveredFile]) -> ChangeSet {
        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut deleted = Vec::new();
        let mut unchanged_count = 0;

        let mut p_idx = 0;
        let mut c_idx = 0;

        while p_idx < previous.len() && c_idx < current.len() {
            let p = &previous[p_idx];
            let c = &current[c_idx];

            match p.relative_path.cmp(&c.relative_path) {
                std::cmp::Ordering::Less => {
                    // Previous file no longer exists in current snapshot -> deleted
                    deleted.push(p.relative_path.clone());
                    p_idx += 1;
                }
                std::cmp::Ordering::Greater => {
                    // Current file did not exist in previous snapshot -> added
                    added.push(c.clone());
                    c_idx += 1;
                }
                std::cmp::Ordering::Equal => {
                    // Same path: check content revision hash
                    if p.revision != c.revision {
                        modified.push(c.clone());
                    } else {
                        unchanged_count += 1;
                    }
                    p_idx += 1;
                    c_idx += 1;
                }
            }
        }

        // Drain remaining previous files as deleted
        while p_idx < previous.len() {
            deleted.push(previous[p_idx].relative_path.clone());
            p_idx += 1;
        }

        // Drain remaining current files as added
        while c_idx < current.len() {
            added.push(current[c_idx].clone());
            c_idx += 1;
        }

        ChangeSet {
            added,
            modified,
            deleted,
            unchanged_count,
        }
    }

    /// Computes delta using hash map lookup when file slices are not guaranteed to be sorted.
    pub fn compute_delta_unsorted(
        previous_map: &HashMap<String, RevisionId>,
        current: &[DiscoveredFile],
    ) -> ChangeSet {
        let mut added = Vec::new();
        let mut modified = Vec::new();
        let mut seen = std::collections::HashSet::with_capacity(current.len());
        let mut unchanged_count = 0;

        for cur in current {
            seen.insert(&cur.relative_path);
            match previous_map.get(&cur.relative_path) {
                Some(prev_rev) => {
                    if *prev_rev != cur.revision {
                        modified.push(cur.clone());
                    } else {
                        unchanged_count += 1;
                    }
                }
                None => {
                    added.push(cur.clone());
                }
            }
        }

        let mut deleted = Vec::new();
        for prev_path in previous_map.keys() {
            if !seen.contains(prev_path) {
                deleted.push(prev_path.clone());
            }
        }
        deleted.sort_unstable();

        ChangeSet {
            added,
            modified,
            deleted,
            unchanged_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn mock_file(rel: &str, rev_str: &str) -> DiscoveredFile {
        DiscoveredFile {
            absolute_path: PathBuf::from(format!("/repo/{rel}")),
            relative_path: rel.to_string(),
            size_bytes: 100,
            revision: RevisionId::from_blake3(&blake3::hash(rev_str.as_bytes())),
            file_type: crate::filter::SourceFileType::Unknown,
        }
    }

    #[test]
    fn test_compute_delta_two_pointer() {
        let prev = vec![
            mock_file("a.rs", "v1"),
            mock_file("b.rs", "v1"),
            mock_file("c.rs", "v1"),
        ];

        let curr = vec![
            mock_file("a.rs", "v1"), // unchanged
            mock_file("b.rs", "v2"), // modified
            mock_file("d.rs", "v1"), // added
                                     // c.rs deleted
        ];

        let diff = RepositoryDiff::compute_delta(&prev, &curr);

        assert_eq!(diff.unchanged_count, 1);
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.modified[0].relative_path, "b.rs");
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].relative_path, "d.rs");
        assert_eq!(diff.deleted, vec!["c.rs".to_string()]);
        assert_eq!(
            diff.summary(),
            "+1 added, ~1 modified, -1 deleted (1 unchanged)"
        );
    }
}
