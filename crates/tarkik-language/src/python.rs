//! Python language adapter implementation.

use smallvec::SmallVec;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Language adapter for Python.
#[derive(Debug, Default, Clone, Copy)]
pub struct PythonAdapter;

impl PythonAdapter {
    /// Creates a new instance of the Python adapter.
    pub const fn new() -> Self {
        Self
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }
}

impl LanguageAdapter for PythonAdapter {
    fn language(&self) -> SupportedLanguage {
        SupportedLanguage::Python
    }

    fn tree_sitter_language(&self) -> Language {
        tree_sitter_python::LANGUAGE.into()
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "function_definition" => NodeCategory::Function,
            "class_definition" => NodeCategory::ClassOrStruct,
            "type_alias_statement" => NodeCategory::TypeAlias,
            "import_statement" | "import_from_statement" => NodeCategory::Import,
            "comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(*node)
        } else {
            *node
        };

        target
            .child_by_field_name("name")
            .and_then(|n| Self::text(&n, source))
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(*node)
        } else {
            *node
        };

        let body = target.child_by_field_name("body")?;
        let mut cursor = body.walk();
        for child in body.children(&mut cursor) {
            if child.kind() == "expression_statement" {
                if let Some(str_node) = child.child(0) {
                    if str_node.kind() == "string" {
                        let raw = Self::text(&str_node, source)?;
                        let trimmed = raw
                            .trim()
                            .trim_start_matches("\"\"\"")
                            .trim_start_matches("'''")
                            .trim_end_matches("\"\"\"")
                            .trim_end_matches("'''")
                            .trim_matches('"')
                            .trim_matches('\'')
                            .trim();
                        return Some(trimmed.to_string());
                    }
                }
            }
            // Only inspect the first non-comment statement
            if child.kind() != "comment" {
                break;
            }
        }
        None
    }

    fn extract_parameters<'a>(
        &self,
        node: &Node<'a>,
        source: &'a [u8],
    ) -> SmallVec<[ParameterInfo; 4]> {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(*node)
        } else {
            *node
        };

        let Some(params_node) = target.child_by_field_name("parameters") else {
            return SmallVec::new();
        };

        let mut params = SmallVec::new();
        let mut cursor = params_node.walk();

        for child in params_node.children(&mut cursor) {
            match child.kind() {
                "identifier" => {
                    if let Some(name) = Self::text(&child, source) {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: None,
                            default_value: None,
                        });
                    }
                }
                "typed_parameter" => {
                    let name = child
                        .child_by_field_name("name")
                        .or_else(|| child.child(0))
                        .and_then(|n| Self::text(&n, source));
                    let ty = child
                        .child_by_field_name("type")
                        .and_then(|n| Self::text(&n, source));
                    if let Some(name) = name {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: ty.map(|s| s.to_string()),
                            default_value: None,
                        });
                    }
                }
                "default_parameter" => {
                    let name = child
                        .child_by_field_name("name")
                        .and_then(|n| Self::text(&n, source));
                    let val = child
                        .child_by_field_name("value")
                        .and_then(|n| Self::text(&n, source));
                    if let Some(name) = name {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: None,
                            default_value: val.map(|s| s.to_string()),
                        });
                    }
                }
                "typed_default_parameter" => {
                    let name = child
                        .child_by_field_name("name")
                        .and_then(|n| Self::text(&n, source));
                    let ty = child
                        .child_by_field_name("type")
                        .and_then(|n| Self::text(&n, source));
                    let val = child
                        .child_by_field_name("value")
                        .and_then(|n| Self::text(&n, source));
                    if let Some(name) = name {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: ty.map(|s| s.to_string()),
                            default_value: val.map(|s| s.to_string()),
                        });
                    }
                }
                "list_splat_pattern" | "dictionary_splat_pattern" => {
                    if let Some(raw) = Self::text(&child, source) {
                        params.push(ParameterInfo {
                            name: raw.to_string(),
                            type_annotation: None,
                            default_value: None,
                        });
                    }
                }
                _ => {}
            }
        }

        params
    }

    fn extract_return_type<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(*node)
        } else {
            *node
        };

        target
            .child_by_field_name("return_type")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.trim_start_matches("->").trim().to_string())
    }

    fn extract_visibility<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Visibility {
        let Some(name) = self.extract_name(node, source) else {
            return Visibility::Public;
        };

        if name.starts_with("__") && !name.ends_with("__") {
            Visibility::Private
        } else if name.starts_with('_') && !name.starts_with("__") {
            Visibility::Restricted
        } else {
            Visibility::Public
        }
    }

    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo> {
        match node.kind() {
            "import_statement" => {
                // Note: Because `extract_import` returns `Option<ImportInfo>` (a single
                // record per CST node), multi-module statements such as
                // `import a as x, b as y` only return the first imported module.
                let mut cursor = node.walk();
                for child in node.children(&mut cursor) {
                    if child.kind() == "dotted_name" {
                        if let Some(mod_name) = Self::text(&child, source) {
                            return Some(ImportInfo {
                                module_path: mod_name.to_string(),
                                alias: None,
                                imported_symbols: SmallVec::new(),
                                symbol_aliases: SmallVec::new(),
                                is_glob: false,
                            });
                        }
                    } else if child.kind() == "aliased_import" {
                        let mod_name = child
                            .child_by_field_name("name")
                            .and_then(|n| Self::text(&n, source));
                        let alias = child
                            .child_by_field_name("alias")
                            .and_then(|n| Self::text(&n, source));
                        if let Some(m) = mod_name {
                            return Some(ImportInfo {
                                module_path: m.to_string(),
                                alias: alias.map(|s| s.to_string()),
                                imported_symbols: SmallVec::new(),
                                symbol_aliases: SmallVec::new(),
                                is_glob: false,
                            });
                        }
                    }
                }
                None
            }
            "import_from_statement" => {
                let mod_name = node
                    .child_by_field_name("module_name")
                    .or_else(|| {
                        let count = node.child_count();
                        for i in 0..count {
                            if let Some(c) = node.child(i) {
                                if c.kind() == "relative_import" {
                                    return Some(c);
                                }
                            }
                        }
                        None
                    })
                    .and_then(|n| Self::text(&n, source))
                    .unwrap_or("");

                let mut symbols = SmallVec::new();
                let mut symbol_aliases = SmallVec::new();
                let mut is_glob = false;
                let mut cursor = node.walk();

                for child in node.children(&mut cursor) {
                    match child.kind() {
                        "wildcard_import" => {
                            is_glob = true;
                        }
                        "dotted_name"
                            if child
                                != node.child_by_field_name("module_name").unwrap_or(child) =>
                        {
                            if let Some(s) = Self::text(&child, source) {
                                symbols.push(s.to_string());
                            }
                        }
                        "aliased_import" => {
                            let orig = child
                                .child_by_field_name("name")
                                .and_then(|n| Self::text(&n, source));
                            let local = child
                                .child_by_field_name("alias")
                                .and_then(|n| Self::text(&n, source));
                            if let Some(n) = orig {
                                symbols.push(n.to_string());
                                if let Some(a) = local {
                                    if a != n {
                                        symbol_aliases.push((a.to_string(), n.to_string()));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }

                Some(ImportInfo {
                    module_path: mod_name.to_string(),
                    alias: None,
                    imported_symbols: symbols,
                    symbol_aliases,
                    is_glob,
                })
            }
            _ => None,
        }
    }

    fn is_async<'a>(&self, node: &Node<'a>, _source: &'a [u8]) -> bool {
        let target = if node.kind() == "decorated_definition" {
            node.child_by_field_name("definition").unwrap_or(*node)
        } else {
            *node
        };

        let mut cursor = target.walk();
        for child in target.children(&mut cursor) {
            if child.kind() == "async" {
                return true;
            }
        }
        false
    }

    fn extract_decorators<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> SmallVec<[String; 2]> {
        let parent = node.parent();
        let target = if node.kind() == "decorated_definition" {
            Some(*node)
        } else if let Some(ref p) = parent {
            if p.kind() == "decorated_definition" {
                Some(*p)
            } else {
                None
            }
        } else {
            None
        };

        let Some(dec_def) = target else {
            return SmallVec::new();
        };

        let mut decorators = SmallVec::new();
        let mut cursor = dec_def.walk();
        for child in dec_def.children(&mut cursor) {
            if child.kind() == "decorator" {
                if let Some(txt) = Self::text(&child, source) {
                    decorators.push(txt.trim().to_string());
                }
            }
        }
        decorators
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn test_python_function_and_class_extraction() {
        let adapter = PythonAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .expect("Error loading python grammar");

        let code = r#"
def calculate_hash(file_path: str, salt: bytes = b"123") -> str:
    """Calculates BLAKE3 hash for given file."""
    pass

class DataEngine:
    """Manages index operations."""
    def _internal_sync(self):
        pass

    def __private_lock(self):
        pass
"#;
        let tree = parser.parse(code, None).expect("failed to parse");
        let root = tree.root_node();
        let mut cursor = root.walk();

        let mut declarations = Vec::new();
        for child in root.children(&mut cursor) {
            if let Some(name) = adapter.extract_name(&child, code.as_bytes()) {
                let cat = adapter.node_category(child.kind());
                let doc = adapter.extract_doc_comment(&child, code.as_bytes());
                let params = adapter.extract_parameters(&child, code.as_bytes());
                let ret = adapter.extract_return_type(&child, code.as_bytes());
                let vis = adapter.extract_visibility(&child, code.as_bytes());
                declarations.push((name, cat, doc, params, ret, vis));
            }
        }

        assert_eq!(declarations.len(), 2);
        // calculate_hash
        assert_eq!(declarations[0].0, "calculate_hash");
        assert_eq!(declarations[0].1, NodeCategory::Function);
        assert_eq!(
            declarations[0].2.as_deref(),
            Some("Calculates BLAKE3 hash for given file.")
        );
        assert_eq!(declarations[0].3.len(), 2);
        assert_eq!(declarations[0].3[0].name, "file_path");
        assert_eq!(declarations[0].3[0].type_annotation.as_deref(), Some("str"));
        assert_eq!(declarations[0].4.as_deref(), Some("str"));
        assert_eq!(declarations[0].5, Visibility::Public);

        // DataEngine
        assert_eq!(declarations[1].0, "DataEngine");
        assert_eq!(declarations[1].1, NodeCategory::ClassOrStruct);
        assert_eq!(
            declarations[1].2.as_deref(),
            Some("Manages index operations.")
        );
    }

    #[test]
    fn test_python_import_extraction() {
        let adapter = PythonAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .expect("Error loading python grammar");

        let code = r#"
import numpy as np
from pkg.mod import Original as Alias
from pkg import a, b as b_alias
from pkg import *
"#;
        let tree = parser.parse(code, None).expect("failed to parse");
        let root = tree.root_node();
        let mut cursor = root.walk();

        let imports: Vec<ImportInfo> = root
            .children(&mut cursor)
            .filter_map(|child| adapter.extract_import(&child, code.as_bytes()))
            .collect();

        assert_eq!(imports.len(), 4);

        // import numpy as np
        assert_eq!(imports[0].module_path, "numpy");
        assert_eq!(imports[0].alias.as_deref(), Some("np"));
        assert!(imports[0].imported_symbols.is_empty());
        assert!(imports[0].symbol_aliases.is_empty());
        assert!(!imports[0].is_glob);

        // from pkg.mod import Original as Alias
        assert_eq!(imports[1].module_path, "pkg.mod");
        assert_eq!(imports[1].alias, None);
        assert_eq!(imports[1].imported_symbols.as_slice(), &["Original"]);
        assert_eq!(
            imports[1].symbol_aliases.as_slice(),
            &[("Alias".to_string(), "Original".to_string())]
        );
        assert_eq!(imports[1].original_for_local("Alias"), Some("Original"));
        assert!(!imports[1].is_glob);

        // from pkg import a, b as b_alias
        assert_eq!(imports[2].module_path, "pkg");
        assert_eq!(imports[2].alias, None);
        assert_eq!(imports[2].imported_symbols.as_slice(), &["a", "b"]);
        assert_eq!(
            imports[2].symbol_aliases.as_slice(),
            &[("b_alias".to_string(), "b".to_string())]
        );
        assert_eq!(imports[2].original_for_local("b_alias"), Some("b"));
        assert!(!imports[2].is_glob);

        // from pkg import *
        assert_eq!(imports[3].module_path, "pkg");
        assert_eq!(imports[3].alias, None);
        assert!(imports[3].imported_symbols.is_empty());
        assert!(imports[3].symbol_aliases.is_empty());
        assert!(imports[3].is_glob);
    }
}
