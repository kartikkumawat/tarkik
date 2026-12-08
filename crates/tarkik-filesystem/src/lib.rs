#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # Tarkik Filesystem
//!
//! High-performance repository scanning, file discovery, path normalization,
//! cryptographic BLAKE3 content hashing, incremental snapshot diffing,
//! secret/binary filtering, and debounced filesystem watching for Tarkik Engine.
//!
//! Provides the primary ingestion, differential change tracking, and file monitoring
//! layer across all engine pipeline phases.

/// Incremental snapshot differencing and change tracking.
pub mod diff;
/// Filesystem and traversal domain error types.
pub mod error;
/// Language classification, binary detection, and secret identification.
pub mod filter;
/// Cryptographic BLAKE3 content hashing utilities.
pub mod hasher;
/// Cross-platform path validation, normalization, and security sanitization.
pub mod path;
/// Repository file discovery and traversal engine.
pub mod scanner;
/// High-performance debounced filesystem watcher.
pub mod watcher;

pub use diff::{ChangeSet, RepositoryDiff};
pub use error::FilesystemError;
pub use filter::{
    extension_from_encoded_bytes, is_secret_extension_bytes, BinaryDetector, LanguageDetector,
    LanguageType, LanguageTypeExt, SecretDetector, SourceFileType, SourceLanguage,
};
pub use hasher::ContentHasher;
pub use path::{is_safe_relative_path, normalize_relative_path, validate_repo_path};
pub use scanner::{
    is_excluded_dir_name, is_excluded_dir_name_bytes, DiscoveredFile, RepositoryScanner,
    ScannedMetadataEntry, ScannerConfig, DEFAULT_EXCLUSIONS,
};
pub use watcher::{FileEvent, RepositoryWatcher, WatcherConfig};
