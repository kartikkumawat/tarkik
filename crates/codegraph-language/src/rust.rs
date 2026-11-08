//! Rust language adapter implementation.

use codegraph_core::Visibility;
use smallvec::SmallVec;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Language adapter for Rust.
#[derive(Debug, Default, Clone, Copy)]
pub struct RustAdapter;

impl RustAdapter {
    /// Creates a new instance of the Rust adapter.
    pub const fn new() -> Self {
        Self
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }
}

impl LanguageAdapter for RustAdapter {
    fn language(&self) -> SupportedLanguage {
        SupportedLanguage::Rust
    }

    fn tree_sitter_language(&self) -> Language {
        tree_sitter_rust::LANGUAGE.into()
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "function_item" => NodeCategory::Function,
            "struct_item" => NodeCategory::ClassOrStruct,
            "enum_item" => NodeCategory::Enum,
            "trait_item" => NodeCategory::TraitOrInterface,
            "impl_item" => NodeCategory::ImplBlock,
            "type_item" => NodeCategory::TypeAlias,
            "const_item" | "static_item" => NodeCategory::ConstOrStatic,
            "macro_definition" => NodeCategory::Macro,
            "use_declaration" => NodeCategory::Import,
            "line_comment" | "block_comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        match node.kind() {
            "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "type_item"
            | "const_item"
            | "static_item"
            | "macro_definition" => node
                .child_by_field_name("name")
                .and_then(|n| Self::text(&n, source)),
            "impl_item" => {
                let ty = node
                    .child_by_field_name("type")
                    .and_then(|n| Self::text(&n, source))?;
                Some(ty)
            }
            _ => None,
        }
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let mut prev = node.prev_sibling();
        let mut comments = Vec::new();

        while let Some(sibling) = prev {
            if sibling.kind() == "line_comment" {
                if let Some(text) = Self::text(&sibling, source) {
                    if text.starts_with("///") || text.starts_with("//!") {
                        let clean = text
                            .trim_start_matches("///")
                            .trim_start_matches("//!")
                            .trim();
                        comments.push(clean.to_string());
                    } else {
                        break;
                    }
                }
            } else if sibling.kind() == "block_comment" {
                if let Some(text) = Self::text(&sibling, source) {
                    if text.starts_with("/**") {
                        let clean = text
                            .trim_start_matches("/**")
                            .trim_end_matches("*/")
                            .trim();
                        comments.push(clean.to_string());
                    }
                }
                break;
            } else {
                break;
            }
            prev = sibling.prev_sibling();
        }

        if comments.is_empty() {
            None
        } else {
            comments.reverse();
            Some(comments.join("\n"))
        }
    }

    fn extract_parameters<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> SmallVec<[ParameterInfo; 4]> {
        let Some(params_node) = node.child_by_field_name("parameters") else {
            return SmallVec::new();
        };

        let mut params = SmallVec::new();
        let mut cursor = params_node.walk();

        for child in params_node.children(&mut cursor) {
            match child.kind() {
                "parameter" => {
                    let pat = child
                        .child_by_field_name("pattern")
                        .and_then(|n| Self::text(&n, source));
                    let ty = child
                        .child_by_field_name("type")
                        .and_then(|n| Self::text(&n, source));

                    if let Some(pat) = pat {
                        params.push(ParameterInfo {
                            name: pat.to_string(),
                            type_annotation: ty.map(|s| s.to_string()),
                            default_value: None,
                        });
                    }
                }
                "self_parameter" => {
                    if let Some(self_text) = Self::text(&child, source) {
                        params.push(ParameterInfo {
                            name: self_text.to_string(),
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
        node.child_by_field_name("return_type")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.trim_start_matches("->").trim().to_string())
    }

    fn extract_visibility<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Visibility {
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "visibility_modifier" {
                if let Some(txt) = Self::text(&child, source) {
                    if txt == "pub" {
                        return Visibility::Public;
                    } else if txt.starts_with("pub(crate)") {
                        return Visibility::Crate;
                    } else if txt.starts_with("pub(") {
                        return Visibility::Restricted;
                    }
                }
            }
        }
        Visibility::Private
    }

    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo> {
        if node.kind() != "use_declaration" {
            return None;
        }

        let arg = node.child_by_field_name("argument")?;
        let text = Self::text(&arg, source)?;

        let is_glob = text.ends_with("::*");
        Some(ImportInfo {
            module_path: text.to_string(),
            alias: None,
            imported_symbols: SmallVec::new(),
            is_glob,
        })
    }

    fn is_async<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> bool {
        if node.kind() != "function_item" {
            return false;
        }
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "function_modifiers" {
                if let Ok(text) = child.utf8_text(source) {
                    if text.contains("async") {
                        return true;
                    }
                }
            } else if child.kind() == "async" {
                return true;
            }
        }
        false
    }

    fn extract_generics<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        node.child_by_field_name("type_parameters")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.to_string())
    }

    fn extract_decorators<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> SmallVec<[String; 2]> {
        let mut attributes = SmallVec::new();
        let mut prev = node.prev_sibling();
        while let Some(sibling) = prev {
            if sibling.kind() == "attribute_item" {
                if let Some(txt) = Self::text(&sibling, source) {
                    attributes.push(txt.trim().to_string());
                }
            } else if sibling.kind() != "line_comment" && sibling.kind() != "block_comment" {
                break;
            }
            prev = sibling.prev_sibling();
        }
        attributes.reverse();
        attributes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn test_rust_async_function() {
        let adapter = RustAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .expect("Error loading rust grammar");

        let code = "pub async fn test_async() {}";
        let tree = parser.parse(code, None).unwrap();
        let root = tree.root_node();
        let fn_node = root.child(0).unwrap();

        let mut child_kinds = Vec::new();
        let mut cursor = fn_node.walk();
        for child in fn_node.children(&mut cursor) {
            child_kinds.push((child.kind().to_string(), child.utf8_text(code.as_bytes()).unwrap_or("").to_string()));
        }
        println!("Child kinds: {:?}", child_kinds);
        assert!(adapter.is_async(&fn_node, code.as_bytes()));
    }

    #[test]
    fn test_rust_function_and_struct_extraction() {
        let adapter = RustAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .expect("Error loading rust grammar");

        let code = r#"
/// Computes revision hash for source.
pub fn compute_revision(path: &Path, salt: u64) -> RevisionId {
    RevisionId::zero()
}

pub(crate) struct SymbolNode {
    id: u64,
}

fn private_helper() {
}
"#;
        let tree = parser.parse(code, None).expect("failed to parse");
        let root = tree.root_node();
        let mut cursor = root.walk();

        let mut decls = Vec::new();
        for child in root.children(&mut cursor) {
            if let Some(name) = adapter.extract_name(&child, code.as_bytes()) {
                let cat = adapter.node_category(child.kind());
                let doc = adapter.extract_doc_comment(&child, code.as_bytes());
                let params = adapter.extract_parameters(&child, code.as_bytes());
                let ret = adapter.extract_return_type(&child, code.as_bytes());
                let vis = adapter.extract_visibility(&child, code.as_bytes());
                decls.push((name, cat, doc, params, ret, vis));
            }
        }

        assert_eq!(decls.len(), 3);
        // compute_revision
        assert_eq!(decls[0].0, "compute_revision");
        assert_eq!(decls[0].1, NodeCategory::Function);
        assert_eq!(
            decls[0].2.as_deref(),
            Some("Computes revision hash for source.")
        );
        assert_eq!(decls[0].3.len(), 2);
        assert_eq!(decls[0].3[0].name, "path");
        assert_eq!(decls[0].3[0].type_annotation.as_deref(), Some("&Path"));
        assert_eq!(decls[0].4.as_deref(), Some("RevisionId"));
        assert_eq!(decls[0].5, Visibility::Public);

        // SymbolNode
        assert_eq!(decls[1].0, "SymbolNode");
        assert_eq!(decls[1].1, NodeCategory::ClassOrStruct);
        assert_eq!(decls[1].5, Visibility::Crate);

        // private_helper
        assert_eq!(decls[2].0, "private_helper");
        assert_eq!(decls[2].5, Visibility::Private);
    }
}
