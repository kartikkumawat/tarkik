//! Language adapter trait and AST extraction definitions.

use smallvec::SmallVec;
use std::fmt;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::supported::SupportedLanguage;

/// High-level syntactic category for a Tree-sitter AST node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NodeCategory {
    /// Function declaration or definition.
    Function,
    /// Method declaration inside a class or implementation block.
    Method,
    /// Class or structure definition.
    ClassOrStruct,
    /// Trait or interface definition.
    TraitOrInterface,
    /// Enumeration definition.
    Enum,
    /// Implementation block (e.g. `impl Foo` in Rust).
    ImplBlock,
    /// Type alias declaration (e.g. `type Result<T> = ...`).
    TypeAlias,
    /// Constant or static item declaration.
    ConstOrStatic,
    /// Macro definition or macro invocation.
    Macro,
    /// Namespace or internal module declaration (e.g. TypeScript `namespace Foo`).
    Namespace,
    /// Import or use statement.
    Import,
    /// Comment or documentation comment.
    Comment,
    /// General statement or expression.
    Other,
}

/// Metadata describing a function or method parameter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterInfo {
    /// Identifier of the parameter.
    pub name: String,
    /// Type annotation if declared.
    pub type_annotation: Option<String>,
    /// Default argument value expression if provided.
    pub default_value: Option<String>,
}

/// Metadata describing an import statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportInfo {
    /// The target module or package path being imported.
    pub module_path: String,
    /// Local alias if renamed (e.g. `import foo as bar` -> `Some("bar")`).
    pub alias: Option<String>,
    /// Specific symbols imported (e.g. `from foo import a, b` -> `["a", "b"]`).
    pub imported_symbols: SmallVec<[String; 4]>,
    /// Per-symbol rename mappings: `(local_alias, original_symbol_or_full_path)`.
    pub symbol_aliases: SmallVec<[(String, String); 2]>,
    /// Whether this is a wildcard/glob import (e.g. `from foo import *` or `use foo::*`).
    pub is_glob: bool,
}

impl ImportInfo {
    /// Returns the original symbol name or full path for a locally aliased symbol, if present.
    pub fn original_for_local(&self, local: &str) -> Option<&str> {
        self.symbol_aliases
            .iter()
            .find(|(l, _)| l == local)
            .map(|(_, orig)| orig.as_str())
    }
}

impl fmt::Display for ParameterInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if let Some(ref ty) = self.type_annotation {
            write!(f, ": {ty}")?;
        }
        if let Some(ref def) = self.default_value {
            write!(f, " = {def}")?;
        }
        Ok(())
    }
}

/// Trait defining language-specific syntactic extraction rules for Tree-sitter CST nodes.
pub trait LanguageAdapter: Send + Sync {
    /// The language handled by this adapter.
    fn language(&self) -> SupportedLanguage;

    /// Returns the underlying Tree-sitter `Language` instance for parsing.
    fn tree_sitter_language(&self) -> Language;

    /// Categorizes a Tree-sitter AST node kind.
    fn node_category(&self, node_kind: &str) -> NodeCategory;

    /// Returns true if the node kind represents a comment.
    fn is_comment(&self, node_kind: &str) -> bool {
        self.node_category(node_kind) == NodeCategory::Comment
    }

    /// Returns true if the node kind represents a function definition.
    fn is_function(&self, node_kind: &str) -> bool {
        self.node_category(node_kind) == NodeCategory::Function
    }

    /// Returns true if the node kind represents a method definition.
    fn is_method(&self, node_kind: &str) -> bool {
        self.node_category(node_kind) == NodeCategory::Method
    }

    /// Returns true if the node kind represents a class or struct definition.
    fn is_class_or_struct(&self, node_kind: &str) -> bool {
        self.node_category(node_kind) == NodeCategory::ClassOrStruct
    }

    /// Extracts the declaration name for a node (e.g. function name, class name).
    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str>;

    /// Extracts documentation comments associated with the node.
    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String>;

    /// Extracts parameter declarations for a function or method node.
    fn extract_parameters<'a>(
        &self,
        node: &Node<'a>,
        source: &'a [u8],
    ) -> SmallVec<[ParameterInfo; 4]>;

    /// Extracts return type annotation if available.
    fn extract_return_type<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String>;

    /// Extracts visibility level (`Public`, `Private`, `Internal`).
    fn extract_visibility<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Visibility;

    /// Extracts import information if the node is an import statement.
    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo>;

    /// Returns true if the function or method is asynchronous (`async`).
    fn is_async<'a>(&self, _node: &Node<'a>, _source: &'a [u8]) -> bool {
        false
    }

    /// Extracts decorators, annotations, or macro attributes applied to this declaration.
    fn extract_decorators<'a>(&self, _node: &Node<'a>, _source: &'a [u8]) -> SmallVec<[String; 2]> {
        SmallVec::new()
    }

    /// Extracts generic type parameters (e.g. `<T: Clone, E>`).
    fn extract_generics<'a>(&self, _node: &Node<'a>, _source: &'a [u8]) -> Option<String> {
        None
    }
}
