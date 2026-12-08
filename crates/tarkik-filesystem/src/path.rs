use crate::error::FilesystemError;
use std::path::{Component, Path, PathBuf};

/// Validates that `target_path` is strictly contained within `repo_root`.
///
/// Prevents path traversal vulnerabilities (`../../etc/passwd`, null byte injection,
/// Windows Alternate Data Streams, or malicious symlinks).
pub fn validate_repo_path(
    repo_root: &Path,
    target_path: &Path,
) -> Result<PathBuf, FilesystemError> {
    // Defense 1: Reject null bytes in path representation
    let target_str = target_path.to_string_lossy();
    if target_str.contains('\0') {
        return Err(FilesystemError::SecurityViolation(
            target_path.to_path_buf(),
            "path contains forbidden null byte character".to_string(),
        ));
    }

    // Defense 2: Reject Windows Alternate Data Streams (colon in relative path component)
    // On Windows, drive letters (e.g. C:) appear only at the beginning of an absolute path.
    for component in target_path.components() {
        if let Component::Normal(os_str) = component {
            let comp_str = os_str.to_string_lossy();
            if comp_str.contains(':') {
                return Err(FilesystemError::SecurityViolation(
                    target_path.to_path_buf(),
                    "path component contains forbidden colon (possible Alternate Data Stream attack)".to_string(),
                ));
            }
        }
    }

    let canonical_root = repo_root.canonicalize().map_err(|e| FilesystemError::Io {
        path: repo_root.to_path_buf(),
        source: e,
    })?;

    // Combine or resolve target path
    let full_path = if target_path.is_absolute() {
        target_path.to_path_buf()
    } else {
        canonical_root.join(target_path)
    };

    // Defense 3: Reject paths containing parent dir components before canonicalization
    for component in target_path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(FilesystemError::PathTraversal {
                path: target_path.to_path_buf(),
                root: repo_root.to_path_buf(),
            });
        }
    }

    let canonical_target = full_path.canonicalize().map_err(|e| FilesystemError::Io {
        path: full_path,
        source: e,
    })?;

    // Defense 4: Must strictly reside within canonical repository root boundary
    if !canonical_target.starts_with(&canonical_root) {
        return Err(FilesystemError::PathTraversal {
            path: canonical_target,
            root: canonical_root,
        });
    }

    Ok(canonical_target)
}

/// Checks whether a relative path string is strictly safe (no escapes, no null bytes, no ADS).
pub fn is_safe_relative_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    if s.contains('\0') || s.starts_with('/') || s.starts_with('\\') {
        return false;
    }
    for comp in path.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
            Component::Normal(c) => {
                if c.to_string_lossy().contains(':') {
                    return false;
                }
            }
            Component::CurDir => {}
        }
    }
    true
}

/// Normalizes path slashes to forward slashes on Windows (where `\\` is a separator)
/// and strips any `\\?\` verbatim prefix before hashing/interning.
#[inline]
pub fn normalize_relative_path(repo_root: &Path, absolute_path: &Path) -> String {
    let relative = absolute_path
        .strip_prefix(repo_root)
        .unwrap_or(absolute_path);

    let s = relative.to_string_lossy();
    #[cfg(windows)]
    {
        let stripped = s
            .strip_prefix(r"\\?\UNC\")
            .or_else(|| s.strip_prefix(r"\\?\"))
            .unwrap_or(&s);
        if stripped.contains('\\') {
            stripped.replace('\\', "/")
        } else {
            stripped.to_owned()
        }
    }
    #[cfg(not(windows))]
    {
        // Backslash is a valid filename byte on Unix; do not mutate it.
        s.into_owned()
    }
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

    #[test]
    fn test_rejects_null_byte_and_alternate_data_streams() {
        let dir = tempdir().expect("tempdir");

        // Null byte
        let null_res = validate_repo_path(dir.path(), Path::new("test\0bad.rs"));
        assert!(matches!(
            null_res,
            Err(FilesystemError::SecurityViolation(..))
        ));

        // Alternate Data Stream
        let ads_res = validate_repo_path(dir.path(), Path::new("secret.rs:stream"));
        assert!(matches!(
            ads_res,
            Err(FilesystemError::SecurityViolation(..))
        ));
    }

    #[test]
    fn test_is_safe_relative_path() {
        assert!(is_safe_relative_path(Path::new("src/main.rs")));
        assert!(is_safe_relative_path(Path::new("tests/sub/test.py")));
        assert!(!is_safe_relative_path(Path::new("../escape.rs")));
        assert!(!is_safe_relative_path(Path::new("/root/escape.rs")));
        assert!(!is_safe_relative_path(Path::new("foo:bar")));
    }
}
