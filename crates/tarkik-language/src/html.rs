//! HTML language adapter implementation.

use smallvec::SmallVec;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Language adapter for HTML (`.html`, `.htm`) backed by the statically bundled `tree-sitter-html` grammar.
#[derive(Debug, Default, Clone, Copy)]
pub struct HtmlAdapter;

impl HtmlAdapter {
    /// Creates a new HTML adapter.
    pub const fn new() -> Self {
        Self
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }

    fn find_tag_name<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if matches!(child.kind(), "start_tag" | "self_closing_tag") {
                let mut inner_cursor = child.walk();
                for inner in child.named_children(&mut inner_cursor) {
                    if inner.kind() == "tag_name" {
                        return Self::text(&inner, source);
                    }
                }
            }
        }
        None
    }

    fn find_attribute_value<'a>(
        node: &Node<'a>,
        source: &'a [u8],
        attr_name: &str,
    ) -> Option<&'a str> {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            if matches!(child.kind(), "start_tag" | "self_closing_tag") {
                let mut inner_cursor = child.walk();
                for attr in child.named_children(&mut inner_cursor) {
                    if attr.kind() != "attribute" {
                        continue;
                    }
                    let mut attr_cursor = attr.walk();
                    let mut matched_name = false;
                    for part in attr.named_children(&mut attr_cursor) {
                        if part.kind() == "attribute_name" {
                            matched_name = Self::text(&part, source)
                                .is_some_and(|n| n.eq_ignore_ascii_case(attr_name));
                        } else if matched_name
                            && matches!(part.kind(), "quoted_attribute_value" | "attribute_value")
                        {
                            return Self::text(&part, source)
                                .map(|v| v.trim_matches(['"', '\'']).trim())
                                .filter(|v| !v.is_empty());
                        }
                    }
                }
            }
        }
        None
    }
}

impl LanguageAdapter for HtmlAdapter {
    fn language(&self) -> SupportedLanguage {
        SupportedLanguage::Html
    }

    fn tree_sitter_language(&self) -> Language {
        tree_sitter_html::LANGUAGE.into()
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "element" | "script_element" | "style_element" => NodeCategory::ClassOrStruct,
            "comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        match node.kind() {
            "element" | "script_element" | "style_element" => {
                Self::find_attribute_value(node, source, "id")
                    .or_else(|| Self::find_tag_name(node, source))
            }
            _ => None,
        }
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let prev = node.prev_named_sibling()?;
        if prev.kind() == "comment" {
            let raw = Self::text(&prev, source)?.trim();
            let cleaned = raw
                .strip_prefix("<!--")
                .and_then(|s| s.strip_suffix("-->"))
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
        match node.kind() {
            "script_element" => {
                Self::find_attribute_value(node, source, "src").map(|src| ImportInfo {
                    module_path: src.to_string(),
                    alias: None,
                    imported_symbols: SmallVec::new(),
                    symbol_aliases: SmallVec::new(),
                    is_glob: false,
                })
            }
            "element" if Self::find_tag_name(node, source) == Some("link") => {
                Self::find_attribute_value(node, source, "href").map(|href| ImportInfo {
                    module_path: href.to_string(),
                    alias: None,
                    imported_symbols: SmallVec::new(),
                    symbol_aliases: SmallVec::new(),
                    is_glob: false,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn test_html_adapter_extracts_elements_ids_and_resource_imports() {
        let adapter = HtmlAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .unwrap();
        let source = r#"<!DOCTYPE html>
<html>
  <head>
    <link rel="stylesheet" href="/static/css/app.css" />
    <script src="/static/js/main.js"></script>
  </head>
  <body>
    <main id="app-root">Hello</main>
  </body>
</html>
"#;
        let tree = parser.parse(source, None).unwrap();
        let root = tree.root_node();
        let mut stack = vec![root];
        let mut imports = Vec::new();
        let mut names = Vec::new();
        while let Some(node) = stack.pop() {
            if let Some(name) = adapter.extract_name(&node, source.as_bytes()) {
                names.push(name.to_string());
            }
            if let Some(imp) = adapter.extract_import(&node, source.as_bytes()) {
                imports.push(imp.module_path);
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                stack.push(child);
            }
        }
        assert!(names.contains(&"app-root".to_string()));
        assert!(names.contains(&"html".to_string()));
        assert!(imports.contains(&"/static/css/app.css".to_string()));
        assert!(imports.contains(&"/static/js/main.js".to_string()));
    }
}
