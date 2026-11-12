use crate::error::FilesystemError;
use crate::hasher::ContentHasher;
use crate::path::normalize_relative_path;
use ignore::WalkBuilder;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tarkik_core::RevisionId;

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

/// Thread-local collector that flushes its batch to the shared vector on drop.
struct ParallelCollector<'a> {
    repo_root: &'a Path,
    max_file_size: u64,
    local_batch: Vec<DiscoveredFile>,
    shared_results: Arc<Mutex<Vec<DiscoveredFile>>>,
}

impl<'a> Drop for ParallelCollector<'a> {
    fn drop(&mut self) {
        if !self.local_batch.is_empty() {
            let mut guard = self.shared_results.lock();
            guard.append(&mut self.local_batch);
        }
    }
}

/// Discovers and hashes source files within a repository root using multi-core parallel walking.
#[derive(Clone, Debug)]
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

    /// Recursively scan repository root, filtering and computing BLAKE3 hashes with parallel work-stealing.
    pub fn scan_repository(
        &self,
        repo_root: &Path,
    ) -> Result<Vec<DiscoveredFile>, FilesystemError> {
        if !repo_root.is_dir() {
            return Err(FilesystemError::InvalidRepositoryRoot(
                repo_root.to_path_buf(),
            ));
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

        let shared_results = Arc::new(Mutex::new(Vec::new()));
        let max_size = self.config.max_file_size_bytes;

        // Multi-threaded work-stealing parallel walker: discovers and hashes simultaneously across CPU cores
        let walker = builder.build_parallel();
        walker.run(|| {
            let mut collector = ParallelCollector {
                repo_root,
                max_file_size: max_size,
                local_batch: Vec::with_capacity(512),
                shared_results: Arc::clone(&shared_results),
            };

            Box::new(move |entry_res| {
                if let Ok(entry) = entry_res {
                    let is_file = entry.file_type().is_some_and(|ft| ft.is_file());
                    if is_file {
                        if let Ok(metadata) = entry.metadata() {
                            let size = metadata.len();
                            if size <= collector.max_file_size {
                                let path = entry.path();
                                if let Ok((_, revision)) = ContentHasher::hash_file(path) {
                                    let relative_path =
                                        normalize_relative_path(collector.repo_root, path);
                                    collector.local_batch.push(DiscoveredFile {
                                        absolute_path: path.to_path_buf(),
                                        relative_path,
                                        size_bytes: size,
                                        revision,
                                    });
                                }
                            }
                        }
                    }
                }
                ignore::WalkState::Continue
            })
        });

        let mut files = Arc::try_unwrap(shared_results)
            .map(|mutex| mutex.into_inner())
            .unwrap_or_else(|arc| arc.lock().clone());

        // Sort by relative path for deterministic ordering across runs
        files.sort_unstable_by(|a, b| a.relative_path.cmp(&b.relative_path));

        Ok(files)
    }

    /// Streams discovered and hashed files through a bounded channel as they are found.
    ///
    /// Enables downstream pipeline stages (parsing, AST generation) to begin
    /// executing immediately without waiting for the full repository traversal to complete.
    /// Memory consumption is strictly bounded by the channel capacity.
    pub fn scan_repository_streaming(
        &self,
        repo_root: &Path,
        sender: crossbeam_channel::Sender<DiscoveredFile>,
    ) -> Result<usize, FilesystemError> {
        if !repo_root.is_dir() {
            return Err(FilesystemError::InvalidRepositoryRoot(
                repo_root.to_path_buf(),
            ));
        }

        let mut builder = WalkBuilder::new(repo_root);
        builder
            .follow_links(self.config.follow_symlinks)
            .hidden(true)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true);

        let mut overrides = ignore::overrides::OverrideBuilder::new(repo_root);
        for exclusion in &self.config.custom_exclusions {
            let _ = overrides.add(&format!("!{exclusion}"));
            let _ = overrides.add(&format!("!{exclusion}/**"));
            let _ = overrides.add(&format!("!**/{exclusion}/**"));
        }
        if let Ok(ov) = overrides.build() {
            builder.overrides(ov);
        }

        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let max_size = self.config.max_file_size_bytes;

        let walker = builder.build_parallel();
        walker.run(|| {
            let tx = sender.clone();
            let count = Arc::clone(&counter);

            Box::new(move |entry_res| {
                if let Ok(entry) = entry_res {
                    let is_file = entry.file_type().is_some_and(|ft| ft.is_file());
                    if is_file {
                        if let Ok(metadata) = entry.metadata() {
                            let size = metadata.len();
                            if size <= max_size {
                                let path = entry.path();
                                if let Ok((_, revision)) = ContentHasher::hash_file(path) {
                                    let relative_path = normalize_relative_path(repo_root, path);
                                    let file = DiscoveredFile {
                                        absolute_path: path.to_path_buf(),
                                        relative_path,
                                        size_bytes: size,
                                        revision,
                                    };
                                    if tx.send(file).is_ok() {
                                        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    }
                                }
                            }
                        }
                    }
                }
                ignore::WalkState::Continue
            })
        });

        drop(sender);

        Ok(counter.load(std::sync::atomic::Ordering::Relaxed))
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
    use std::fs;
    use tempfile::tempdir;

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
