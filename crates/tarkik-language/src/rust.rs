//! Rust language adapter implementation.

use smallvec::SmallVec;
use tarkik_core::Visibility;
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
            "function_item" | "struct_item" | "enum_item" | "trait_item" | "type_item"
            | "const_item" | "static_item" | "macro_definition" => node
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
                        let clean = text.trim_start_matches("/**").trim_end_matches("*/").trim();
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

    fn extract_parameters<'a>(
        &self,
        node: &Node<'a>,
        source: &'a [u8],
    ) -> SmallVec<[ParameterInfo; 4]> {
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
        let text = Self::text(&arg, source)?.trim();

        match arg.kind() {
            "use_as_clause" => {
                let module_path = arg
                    .child_by_field_name("path")
                    .and_then(|p| Self::text(&p, source))
                    .map(|s| s.trim().to_string())?;
                let alias = arg
                    .child_by_field_name("alias")
                    .and_then(|a| Self::text(&a, source))
                    .map(|s| s.trim().to_string());
                Some(ImportInfo {
                    module_path,
                    alias,
                    imported_symbols: SmallVec::new(),
                    symbol_aliases: SmallVec::new(),
                    is_glob: false,
                })
            }
            "use_wildcard" => Some(ImportInfo {
                module_path: text.to_string(),
                alias: None,
                imported_symbols: SmallVec::new(),
                symbol_aliases: SmallVec::new(),
                is_glob: true,
            }),
            "scoped_use_list" | "use_list" => {
                let mut imported_symbols = SmallVec::new();
                let mut symbol_aliases = SmallVec::new();
                let mut is_glob = false;
                collect_rust_use_tree(
                    arg,
                    "",
                    source,
                    &mut imported_symbols,
                    &mut symbol_aliases,
                    &mut is_glob,
                );
                let module_path = if arg.kind() == "scoped_use_list" {
                    arg.child_by_field_name("path")
                        .and_then(|p| Self::text(&p, source))
                        .map(|s| s.trim().to_string())
                        .unwrap_or_else(|| text.to_string())
                } else {
                    text.to_string()
                };
                Some(ImportInfo {
                    module_path,
                    alias: None,
                    imported_symbols,
                    symbol_aliases,
                    is_glob,
                })
            }
            _ => Some(ImportInfo {
                module_path: text.to_string(),
                alias: None,
                imported_symbols: SmallVec::new(),
                symbol_aliases: SmallVec::new(),
                is_glob: text.ends_with("::*"),
            }),
        }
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

fn join_path(prefix: &str, seg: &str) -> String {
    if prefix.is_empty() {
        seg.to_string()
    } else if seg.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}::{seg}")
    }
}

fn collect_rust_use_tree(
    node: Node<'_>,
    prefix: &str,
    source: &[u8],
    imported_symbols: &mut SmallVec<[String; 4]>,
    symbol_aliases: &mut SmallVec<[(String, String); 2]>,
    is_glob: &mut bool,
) {
    match node.kind() {
        "scoped_use_list" => {
            let next_prefix = node
                .child_by_field_name("path")
                .and_then(|p| RustAdapter::text(&p, source))
                .map(|p| join_path(prefix, p.trim()))
                .unwrap_or_else(|| prefix.to_string());
            if let Some(list) = node.child_by_field_name("list") {
                let mut cursor = list.walk();
                for child in list.named_children(&mut cursor) {
                    collect_rust_use_tree(
                        child,
                        &next_prefix,
                        source,
                        imported_symbols,
                        symbol_aliases,
                        is_glob,
                    );
                }
            }
        }
        "use_list" => {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                collect_rust_use_tree(
                    child,
                    prefix,
                    source,
                    imported_symbols,
                    symbol_aliases,
                    is_glob,
                );
            }
        }
        "use_as_clause" => {
            let raw_path = node
                .child_by_field_name("path")
                .and_then(|p| RustAdapter::text(&p, source))
                .map(str::trim);
            let alias = node
                .child_by_field_name("alias")
                .and_then(|a| RustAdapter::text(&a, source))
                .map(str::trim);
            if let Some(path) = raw_path {
                let full = if path == "self" {
                    prefix.to_string()
                } else {
                    join_path(prefix, path)
                };
                if !full.is_empty() {
                    imported_symbols.push(full.clone());
                    if let Some(local) = alias {
                        if !local.is_empty() && local != "_" {
                            symbol_aliases.push((local.to_string(), full));
                        }
                    }
                }
            }
        }
        "use_wildcard" => {
            *is_glob = true;
        }
        "self" => {
            if !prefix.is_empty() {
                imported_symbols.push(prefix.to_string());
            }
        }
        "identifier" | "scoped_identifier" | "crate" | "super" | "metavariable" => {
            if let Some(seg) = RustAdapter::text(&node, source).map(str::trim) {
                let full = join_path(prefix, seg);
                if !full.is_empty() {
                    imported_symbols.push(full);
                }
            }
        }
        _ => {}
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

        assert!(adapter.is_async(&fn_node, code.as_bytes()));
    }

    #[test]
    fn test_rust_use_tree_extraction() {
        let adapter = RustAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .expect("Error loading rust grammar");

        let code = r#"
use foo::bar as baz;
use foo::{alpha, beta as b};
use foo::{self, bar};
use foo::*;
use foo::{nested::{first, second as s}};
"#;
        let tree = parser.parse(code, None).expect("failed to parse");
        let root = tree.root_node();
        let mut cursor = root.walk();

        let imports: Vec<ImportInfo> = root
            .children(&mut cursor)
            .filter_map(|child| adapter.extract_import(&child, code.as_bytes()))
            .collect();

        assert_eq!(imports.len(), 5);

        // use foo::bar as baz;
        assert_eq!(imports[0].module_path, "foo::bar");
        assert_eq!(imports[0].alias.as_deref(), Some("baz"));
        assert!(imports[0].imported_symbols.is_empty());
        assert!(imports[0].symbol_aliases.is_empty());
        assert!(!imports[0].is_glob);

        // use foo::{alpha, beta as b};
        assert_eq!(imports[1].module_path, "foo");
        assert_eq!(imports[1].alias, None);
        assert_eq!(
            imports[1].imported_symbols.as_slice(),
            &["foo::alpha", "foo::beta"]
        );
        assert_eq!(
            imports[1].symbol_aliases.as_slice(),
            &[("b".to_string(), "foo::beta".to_string())]
        );
        assert_eq!(imports[1].original_for_local("b"), Some("foo::beta"));
        assert!(!imports[1].is_glob);

        // use foo::{self, bar};
        assert_eq!(imports[2].module_path, "foo");
        assert_eq!(imports[2].alias, None);
        assert_eq!(imports[2].imported_symbols.as_slice(), &["foo", "foo::bar"]);
        assert!(imports[2].symbol_aliases.is_empty());
        assert!(!imports[2].is_glob);

        // use foo::*;
        assert_eq!(imports[3].module_path, "foo::*");
        assert!(imports[3].is_glob);

        // use foo::{nested::{first, second as s}};
        assert_eq!(imports[4].module_path, "foo");
        assert_eq!(
            imports[4].imported_symbols.as_slice(),
            &["foo::nested::first", "foo::nested::second"]
        );
        assert_eq!(
            imports[4].symbol_aliases.as_slice(),
            &[("s".to_string(), "foo::nested::second".to_string())]
        );
        assert_eq!(
            imports[4].original_for_local("s"),
            Some("foo::nested::second")
        );
        assert!(!imports[4].is_glob);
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
