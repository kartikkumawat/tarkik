#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! # CodeGraph Filesystem
//!
//! High-performance repository scanning, file discovery, path normalization,
//! and parallel BLAKE3 content hashing for CodeGraph Engine.
//!
//! Provides the primary ingestion layer for Phase 1.

pub mod error;
pub mod hasher;
pub mod path;
pub mod scanner;

pub use error::FilesystemError;
pub use hasher::ContentHasher;
pub use path::{normalize_relative_path, validate_repo_path};
pub use scanner::{DiscoveredFile, RepositoryScanner, ScannerConfig};
