use std::path::{Path, PathBuf};
use ignore::WalkBuilder;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use codegraph_core::RevisionId;
use crate::error::FilesystemError;
use crate::hasher::ContentHasher;
use crate::path::normalize_relative_path;

/// Metadata for an indexed source file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredFile {
    /// Absolute path on the host filesystem.
    pub absolute_path: PathBuf,
    /// Normalized forward-slash path relative to repository root.
    pub relative_path: String,
    /// Size in bytes.
    pub size_bytes: u64,
    /// BLAKE3 content revision hash.
    pub revision: RevisionId,
}

/// Configuration options for the repository scanner.
#[derive(Clone, Debug)]
pub struct ScannerConfig {
    /// Maximum file size to ingest (default: 20 MB).
    pub max_file_size_bytes: u64,
    /// Follow symlinks (default: false for security).
    pub follow_symlinks: bool,
    /// Additional exclusion directories/patterns.
    pub custom_exclusions: Vec<String>,
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            max_file_size_bytes: 20 * 1024 * 1024, // 20 MB limit to prevent DoS
            follow_symlinks: false,
            custom_exclusions: vec![
                ".git".to_string(),
                "node_modules".to_string(),
                ".venv".to_string(),
                "__pycache__".to_string(),
                "target".to_string(),
                "dist".to_string(),
                "build".to_string(),
            ],
        }
    }
}

/// Discovers and hashes source files within a repository root.
pub struct RepositoryScanner {
    config: ScannerConfig,
}

impl RepositoryScanner {
    /// Create a new scanner with default configuration.
    pub fn new() -> Self {
        Self {
            config: ScannerConfig::default(),
        }
    }

    /// Create a scanner with custom configuration.
    pub fn with_config(config: ScannerConfig) -> Self {
        Self { config }
    }

    /// Recursively scan repository root, filtering and computing BLAKE3 hashes in parallel.
    pub fn scan_repository(&self, repo_root: &Path) -> Result<Vec<DiscoveredFile>, FilesystemError> {
        if !repo_root.is_dir() {
            return Err(FilesystemError::InvalidRepositoryRoot(repo_root.to_path_buf()));
        }

        let mut builder = WalkBuilder::new(repo_root);
        builder
            .follow_links(self.config.follow_symlinks)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true);

        // Add custom ignore rules across all configured exclusions
        let mut overrides = ignore::overrides::OverrideBuilder::new(repo_root);
        for exclusion in &self.config.custom_exclusions {
            let _ = overrides.add(&format!("!{exclusion}"));
            let _ = overrides.add(&format!("!{exclusion}/**"));
            let _ = overrides.add(&format!("!**/{exclusion}/**"));
        }
        if let Ok(ov) = overrides.build() {
            builder.overrides(ov);
        }

        // Collect matching file paths
        let mut raw_paths = Vec::new();
        for entry_res in builder.build() {
            let entry = entry_res.map_err(|e| FilesystemError::Traversal(e.to_string()))?;
            let path = entry.path();

            if path.is_file() {
                if let Ok(metadata) = entry.metadata() {
                    let size = metadata.len();
                    if size <= self.config.max_file_size_bytes {
                        raw_paths.push((path.to_path_buf(), size));
                    }
                }
            }
        }

        // Hash files in parallel with Rayon
        let files: Result<Vec<DiscoveredFile>, FilesystemError> = raw_paths
            .into_par_iter()
            .map(|(abs_path, size_bytes)| {
                let (_, revision) = ContentHasher::hash_file(&abs_path)?;
                let relative_path = normalize_relative_path(repo_root, &abs_path);

                Ok(DiscoveredFile {
                    absolute_path: abs_path,
                    relative_path,
                    size_bytes,
                    revision,
                })
            })
            .collect();

        files
    }
}

impl Default for RepositoryScanner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use std::fs;

    #[test]
    fn test_scanner_discovers_and_hashes_files() {
        let dir = tempdir().expect("tempdir");
        let src_file = dir.path().join("main.rs");
        fs::write(&src_file, "fn main() { println!(\"hello\"); }").expect("write");

        let scanner = RepositoryScanner::new();
        let files = scanner.scan_repository(dir.path()).expect("scan");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_path, "main.rs");
        assert!(!files[0].revision.as_str().is_empty());
    }
}

