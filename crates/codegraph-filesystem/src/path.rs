use std::path::{Component, Path, PathBuf};
use crate::error::FilesystemError;

/// Validates that `target_path` is strictly contained within `repo_root`.
///
/// Prevents path traversal vulnerabilities (`../../etc/passwd` or malicious symlinks).
pub fn validate_repo_path(repo_root: &Path, target_path: &Path) -> Result<PathBuf, FilesystemError> {
    let canonical_root = repo_root
        .canonicalize()
        .map_err(|e| FilesystemError::Io {
            path: repo_root.to_path_buf(),
            source: e,
        })?;

    // Combine or resolve target path
    let full_path = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        canonical_root.join(target_path)
    };

    // Reject paths containing parent dir components before canonicalization
    for component in target_path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(FilesystemError::PathTraversal {
                path: target_path.to_path_buf(),
                root: repo_root.to_path_buf(),
            });
        }
    }

    let canonical_target = full_path
        .canonicalize()
        .map_err(|e| FilesystemError::Io {
            path: full_path,
            source: e,
        })?;

    if !canonical_target.starts_with(&canonical_root) {
        return Err(FilesystemError::PathTraversal {
            path: canonical_target,
            root: canonical_root,
        });
    }

    Ok(canonical_target)
}

/// Normalizes path slashes to forward slashes for consistent cross-platform keys.
pub fn normalize_relative_path(repo_root: &Path, absolute_path: &Path) -> String {
    let relative = absolute_path
        .strip_prefix(repo_root)
        .unwrap_or(absolute_path);

    let mut normalized = String::new();
    for (i, comp) in relative.components().enumerate() {
        if i > 0 {
            normalized.push('/');
        }
        normalized.push_str(&comp.as_os_str().to_string_lossy());
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn test_validate_repo_path_success() {
        let dir = tempdir().expect("tempdir");
        let file_path = dir.path().join("main.rs");
        std::fs::write(&file_path, "fn main() {}").expect("write");

        let validated = validate_repo_path(dir.path(), Path::new("main.rs")).expect("valid");
        assert!(validated.exists());
    }

    #[test]
    fn test_rejects_parent_dir_escape() {
        let dir = tempdir().expect("tempdir");
        let result = validate_repo_path(dir.path(), Path::new("../outside.rs"));
        assert!(result.is_err());
    }
}

