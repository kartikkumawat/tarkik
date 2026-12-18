//! Multi-language grammar registry and adapter definitions for Tarkik Engine.
//!
//! Provides extensible language adapters, Tree-sitter grammar bindings,
//! and AST node categorization for supported languages (Python, Rust, plus optional Go, TypeScript, TSX, JavaScript).

#![cfg_attr(not(feature = "dynamic-grammars"), forbid(unsafe_code))]
#![cfg_attr(feature = "dynamic-grammars", deny(unsafe_code))]
#![warn(missing_docs)]

pub mod adapter;
pub mod css;
#[cfg(feature = "dynamic-grammars")]
pub mod dynamic;
pub mod ecmascript;
pub mod error;
pub mod go;
pub mod html;
pub mod python;
pub mod registry;
pub mod rust;
pub mod supported;

pub use adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
pub use css::CssAdapter;
#[cfg(feature = "dynamic-grammars")]
pub use dynamic::{DynamicGrammarLoader, LangId, LoadedGrammar};
pub use ecmascript::{EcmaScriptAdapter, JavaScriptAdapter, TsxAdapter, TypeScriptAdapter};
pub use error::{LanguageError, LanguageResult};
pub use go::GoAdapter;
pub use html::HtmlAdapter;
pub use python::PythonAdapter;
pub use registry::LanguageRegistry;
pub use rust::RustAdapter;
pub use supported::SupportedLanguage;
