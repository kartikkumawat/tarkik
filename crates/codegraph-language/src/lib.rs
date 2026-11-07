//! Multi-language grammar registry and adapter definitions for CodeGraph Engine.
//!
//! Provides extensible language adapters, Tree-sitter grammar bindings,
//! and AST node categorization for supported languages (Python, Rust).

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod adapter;
pub mod error;
pub mod python;
pub mod registry;
pub mod rust;
pub mod supported;

pub use adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
pub use error::{LanguageError, LanguageResult};
pub use python::PythonAdapter;
pub use registry::LanguageRegistry;
pub use rust::RustAdapter;
pub use supported::SupportedLanguage;
