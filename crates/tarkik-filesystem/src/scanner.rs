use crate::diff::{ChangeSet, RepositoryDiff};
use crate::error::FilesystemError;
use crate::filter::{
    BinaryDetector, LanguageDetector, SecretDetector, SourceFileType, SourceLanguage,
};
use crate::hasher::ContentHasher;
use crate::path::normalize_relative_path;
use ignore::WalkBuilder;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tarkik_core::RevisionId;

fn default_file_type() -> SourceFileType {
    SourceFileType::Unknown
}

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
    /// Classified file type and language metadata.
    #[serde(default = "default_file_type")]
    pub file_type: SourceFileType,
}

impl DiscoveredFile {
    /// Creates a new discovered file entry with classified file type.
    pub fn new(
        absolute_path: PathBuf,
        relative_path: String,
        size_bytes: u64,
        revision: RevisionId,
        content_preview: Option<&[u8]>,
    ) -> Self {
        let file_type = SourceFileType::classify(&absolute_path, content_preview);
        Self {
            absolute_path,
            relative_path,
            size_bytes,
            revision,
            file_type,
        }
    }

    /// Detected source language of this file.
    pub fn language(&self) -> Option<SourceLanguage> {
        match self.file_type {
            SourceFileType::Code(l) | SourceFileType::Configuration(l) => Some(l),
            _ => LanguageDetector::from_path(&self.absolute_path),
        }
    }

    /// Whether this file represents recognized, parseable source code.
    pub fn is_code(&self) -> bool {
        matches!(self.file_type, SourceFileType::Code(_))
    }

    /// Whether this file was classified as a binary asset.
    pub fn is_binary(&self) -> bool {
        self.file_type == SourceFileType::Binary
    }

    /// Whether this file was classified as a sensitive secret.
    pub fn is_secret(&self) -> bool {
        self.file_type == SourceFileType::Secret
    }
}

/// Standard directories excluded across all project scans: virtual environments, caches, build targets, version control, and IDE metadata.
pub const DEFAULT_EXCLUSIONS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "venv",
    ".venv",
    "env",
    ".env",
    "virtualenv",
    ".virtualenv",
    "site-packages",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    ".hypothesis",
    ".coverage",
    ".eggs",
    "node_modules",
    ".next",
    ".nuxt",
    ".turbo",
    ".pnpm-store",
    "target",
    "dist",
    "build",
    "out",
    "bin",
    "obj",
    ".gradle",
    ".cargo",
    ".idea",
    ".vscode",
    ".vs",
    ".tarkik",
    ".agent",
    ".gemini",
];

/// Checks if a directory name matches standard or custom exclusion rules.
pub fn is_excluded_dir_name(name: &str, custom_exclusions: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    if DEFAULT_EXCLUSIONS
        .iter()
        .any(|exc| exc.eq_ignore_ascii_case(&lower))
        || lower.ends_with(".egg-info")
    {
        return true;
    }
    custom_exclusions
        .iter()
        .any(|exc| exc.eq_ignore_ascii_case(&lower))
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
    /// Automatically exclude known secrets and credentials (default: true).
    pub exclude_secrets: bool,
    /// Automatically filter out compiled binary files (default: false).
    pub exclude_binaries: bool,
}

impl Default for ScannerConfig {
    fn default() -> Self {
        Self {
            max_file_size_bytes: 20 * 1024 * 1024, // 20 MB limit to prevent DoS
            follow_symlinks: false,
            custom_exclusions: DEFAULT_EXCLUSIONS.iter().map(|s| s.to_string()).collect(),
            exclude_secrets: true,
            exclude_binaries: false,
        }
    }
}

/// Thread-local collector that flushes its batch to the shared vector on drop.
struct ParallelCollector<'a> {
    repo_root: &'a Path,
    config: Arc<ScannerConfig>,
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

    /// Access current scanner configuration.
    pub fn config(&self) -> &ScannerConfig {
        &self.config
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

        let filter_exclusions = Arc::new(self.config.custom_exclusions.clone());
        builder.filter_entry(move |entry| {
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                if let Some(name) = entry.file_name().to_str() {
                    if is_excluded_dir_name(name, &filter_exclusions) {
                        return false;
                    }
                }
            }
            true
        });

        // Add custom ignore rules across all configured exclusions
        let mut overrides = ignore::overrides::OverrideBuilder::new(repo_root);
        for exclusion in &self.config.custom_exclusions {
            let _ = overrides.add(&format!("!{exclusion}"));
            let _ = overrides.add(&format!("!{exclusion}/**"));
            let _ = overrides.add(&format!("!**/{exclusion}/**"));
        }

        if self.config.exclude_secrets {
            let _ = overrides.add("!.env*");
            let _ = overrides.add("!**/.env*");
            let _ = overrides.add("!*.pem");
            let _ = overrides.add("!*.key");
            let _ = overrides.add("!*.pfx");
            let _ = overrides.add("!*.p12");
            let _ = overrides.add("!id_rsa*");
            let _ = overrides.add("!id_ed25519*");
        }

        if let Ok(ov) = overrides.build() {
            builder.overrides(ov);
        }

        let shared_results = Arc::new(Mutex::new(Vec::new()));
        let config_arc = Arc::new(self.config.clone());

        // Multi-threaded work-stealing parallel walker: discovers and hashes simultaneously across CPU cores
        let walker = builder.build_parallel();
        walker.run(|| {
            let mut collector = ParallelCollector {
                repo_root,
                config: Arc::clone(&config_arc),
                local_batch: Vec::with_capacity(512),
                shared_results: Arc::clone(&shared_results),
            };

            Box::new(move |entry_res| {
                if let Ok(entry) = entry_res {
                    let is_file = entry.file_type().is_some_and(|ft| ft.is_file());
                    if is_file {
                        let path = entry.path();
                        if collector.config.exclude_secrets && SecretDetector::is_secret_path(path)
                        {
                            return ignore::WalkState::Continue;
                        }

                        if let Ok(metadata) = entry.metadata() {
                            let size = metadata.len();
                            if size <= collector.config.max_file_size_bytes {
                                // Read preview header for binary & secret inspection
                                let mut preview_buf = [0u8; 512];
                                let preview_len = if let Ok(mut f) = std::fs::File::open(path) {
                                    use std::io::Read;
                                    f.read(&mut preview_buf).unwrap_or(0)
                                } else {
                                    0
                                };
                                let preview_slice = &preview_buf[..preview_len];

                                if collector.config.exclude_binaries
                                    && BinaryDetector::is_binary(preview_slice)
                                {
                                    return ignore::WalkState::Continue;
                                }

                                if collector.config.exclude_secrets
                                    && SecretDetector::contains_secret_patterns(preview_slice)
                                {
                                    return ignore::WalkState::Continue;
                                }

                                if let Ok((_, revision)) = ContentHasher::hash_file(path) {
                                    let relative_path =
                                        normalize_relative_path(collector.repo_root, path);
                                    collector.local_batch.push(DiscoveredFile::new(
                                        path.to_path_buf(),
                                        relative_path,
                                        size,
                                        revision,
                                        Some(preview_slice),
                                    ));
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

        let filter_exclusions = Arc::new(self.config.custom_exclusions.clone());
        builder.filter_entry(move |entry| {
            if entry.file_type().is_some_and(|ft| ft.is_dir()) {
                if let Some(name) = entry.file_name().to_str() {
                    if is_excluded_dir_name(name, &filter_exclusions) {
                        return false;
                    }
                }
            }
            true
        });

        let mut overrides = ignore::overrides::OverrideBuilder::new(repo_root);
        for exclusion in &self.config.custom_exclusions {
            let _ = overrides.add(&format!("!{exclusion}"));
            let _ = overrides.add(&format!("!{exclusion}/**"));
            let _ = overrides.add(&format!("!**/{exclusion}/**"));
        }

        if self.config.exclude_secrets {
            let _ = overrides.add("!.env*");
            let _ = overrides.add("!**/.env*");
            let _ = overrides.add("!*.pem");
            let _ = overrides.add("!*.key");
            let _ = overrides.add("!*.pfx");
            let _ = overrides.add("!*.p12");
            let _ = overrides.add("!id_rsa*");
            let _ = overrides.add("!id_ed25519*");
        }

        if let Ok(ov) = overrides.build() {
            builder.overrides(ov);
        }

        let counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let config_arc = Arc::new(self.config.clone());

        let walker = builder.build_parallel();
        walker.run(|| {
            let tx = sender.clone();
            let count = Arc::clone(&counter);
            let cfg = Arc::clone(&config_arc);

            Box::new(move |entry_res| {
                if let Ok(entry) = entry_res {
                    let is_file = entry.file_type().is_some_and(|ft| ft.is_file());
                    if is_file {
                        let path = entry.path();
                        if cfg.exclude_secrets && SecretDetector::is_secret_path(path) {
                            return ignore::WalkState::Continue;
                        }

                        if let Ok(metadata) = entry.metadata() {
                            let size = metadata.len();
                            if size <= cfg.max_file_size_bytes {
                                let mut preview_buf = [0u8; 512];
                                let preview_len = if let Ok(mut f) = std::fs::File::open(path) {
                                    use std::io::Read;
                                    f.read(&mut preview_buf).unwrap_or(0)
                                } else {
                                    0
                                };
                                let preview_slice = &preview_buf[..preview_len];

                                if cfg.exclude_binaries && BinaryDetector::is_binary(preview_slice)
                                {
                                    return ignore::WalkState::Continue;
                                }

                                if cfg.exclude_secrets
                                    && SecretDetector::contains_secret_patterns(preview_slice)
                                {
                                    return ignore::WalkState::Continue;
                                }

                                if let Ok((_, revision)) = ContentHasher::hash_file(path) {
                                    let relative_path = normalize_relative_path(repo_root, path);
                                    let file = DiscoveredFile::new(
                                        path.to_path_buf(),
                                        relative_path,
                                        size,
                                        revision,
                                        Some(preview_slice),
                                    );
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

    /// Recursively scan repository and compute incremental delta relative to a previous snapshot.
    pub fn scan_repository_with_diff(
        &self,
        repo_root: &Path,
        previous: &[DiscoveredFile],
    ) -> Result<(Vec<DiscoveredFile>, ChangeSet), FilesystemError> {
        let current = self.scan_repository(repo_root)?;
        let diff = RepositoryDiff::compute_delta(previous, &current);
        Ok((current, diff))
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
        assert_eq!(files[0].language(), Some(SourceLanguage::Rust));
        assert!(files[0].is_code());
    }

    #[test]
    fn test_scanner_secret_exclusion() {
        let dir = tempdir().expect("tempdir");
        fs::write(dir.path().join("main.py"), "print('hello')").expect("write");
        fs::write(
            dir.path().join(".env"),
            "DATABASE_URL=postgres://root:secret@localhost/db",
        )
        .expect("write");
        fs::write(dir.path().join("id_rsa"), "dummy private key").expect("write");

        let scanner = RepositoryScanner::new();
        let files = scanner.scan_repository(dir.path()).expect("scan");

        assert_eq!(files.len(), 1);
        assert_eq!(files[0].relative_path, "main.py");
    }

    #[test]
    fn test_scan_repository_with_diff() {
        let dir = tempdir().expect("tempdir");
        let f1 = dir.path().join("a.rs");
        let f2 = dir.path().join("b.rs");
        fs::write(&f1, "fn a() {}").expect("write");
        fs::write(&f2, "fn b() {}").expect("write");

        let scanner = RepositoryScanner::new();
        let (initial, diff0) = scanner
            .scan_repository_with_diff(dir.path(), &[])
            .expect("scan initial");
        assert_eq!(initial.len(), 2);
        assert_eq!(diff0.added.len(), 2);

        // Modify a.rs, add c.rs, delete b.rs
        fs::write(&f1, "fn a() { println!(\"modified\"); }").expect("write a mod");
        fs::remove_file(&f2).expect("remove b");
        fs::write(dir.path().join("c.rs"), "fn c() {}").expect("write c");

        let (updated, diff) = scanner
            .scan_repository_with_diff(dir.path(), &initial)
            .expect("scan diff");
        assert_eq!(updated.len(), 2);
        assert_eq!(diff.modified.len(), 1);
        assert_eq!(diff.modified[0].relative_path, "a.rs");
        assert_eq!(diff.added.len(), 1);
        assert_eq!(diff.added[0].relative_path, "c.rs");
        assert_eq!(diff.deleted, vec!["b.rs".to_string()]);
    }
}
