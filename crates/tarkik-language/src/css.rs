//! CSS language adapter implementation.

use smallvec::SmallVec;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Language adapter for CSS (`.css`) backed by the statically bundled `tree-sitter-css` grammar.
#[derive(Debug, Default, Clone, Copy)]
pub struct CssAdapter;

impl CssAdapter {
    /// Creates a new CSS adapter.
    pub const fn new() -> Self {
        Self
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }
}

impl LanguageAdapter for CssAdapter {
    fn language(&self) -> SupportedLanguage {
        SupportedLanguage::Css
    }

    fn tree_sitter_language(&self) -> Language {
        tree_sitter_css::LANGUAGE.into()
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "rule_set" => NodeCategory::ClassOrStruct,
            "keyframes_statement" => NodeCategory::Function,
            "import_statement" => NodeCategory::Import,
            "comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        let mut cursor = node.walk();
        match node.kind() {
            "rule_set" => {
                for child in node.children(&mut cursor) {
                    if child.kind() == "selectors" {
                        return Self::text(&child, source).map(str::trim);
                    }
                }
                None
            }
            "keyframes_statement" => {
                for child in node.children(&mut cursor) {
                    if child.kind() == "keyframes_name" {
                        return Self::text(&child, source).map(str::trim);
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let prev = node.prev_named_sibling()?;
        if prev.kind() == "comment" {
            let raw = Self::text(&prev, source)?.trim();
            let cleaned = raw
                .strip_prefix("/*")
                .and_then(|s| s.strip_suffix("*/"))
                .unwrap_or(raw)
                .trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
        None
    }

    fn extract_parameters<'a>(
        &self,
        _node: &Node<'a>,
        _source: &'a [u8],
    ) -> SmallVec<[ParameterInfo; 4]> {
        SmallVec::new()
    }

    fn extract_return_type<'a>(&self, _node: &Node<'a>, _source: &'a [u8]) -> Option<String> {
        None
    }

    fn extract_visibility<'a>(&self, _node: &Node<'a>, _source: &'a [u8]) -> Visibility {
        Visibility::Public
    }

    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo> {
        if node.kind() != "import_statement" {
            return None;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "string_value" || child.kind() == "call_expression" {
                let raw = Self::text(&child, source)?.trim();
                let cleaned = raw
                    .trim_start_matches("url(")
                    .trim_end_matches(')')
                    .trim()
                    .trim_matches(['"', '\'']);
                if !cleaned.is_empty() {
                    return Some(ImportInfo {
                        module_path: cleaned.to_string(),
                        alias: None,
                        imported_symbols: SmallVec::new(),
                        symbol_aliases: SmallVec::new(),
                        is_glob: false,
                    });
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn test_css_adapter_extracts_rules_keyframes_and_imports() {
        let adapter = CssAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .unwrap();
        let source = r#"
@import "reset.css";
/* Primary button style */
.btn-primary {
    color: white;
}
@keyframes fadeIn {
    from { opacity: 0; }
    to { opacity: 1; }
}
"#;
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();
        let mut cursor = root.walk();
        let mut names = Vec::new();
        let mut imports = Vec::new();
        for child in root.named_children(&mut cursor) {
            if let Some(name) = adapter.extract_name(&child, source.as_bytes()) {
                names.push(name.to_string());
            }
            if let Some(imp) = adapter.extract_import(&child, source.as_bytes()) {
                imports.push(imp.module_path);
            }
        }
        assert_eq!(imports, vec!["reset.css"]);
        assert!(names.contains(&".btn-primary".to_string()));
        assert!(names.contains(&"fadeIn".to_string()));
    }
}
