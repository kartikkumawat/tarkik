//! Go language adapter implementation.

use smallvec::SmallVec;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Language adapter for Go (supporting statically bundled or dynamically loaded grammars).
#[derive(Debug, Clone)]
pub struct GoAdapter {
    custom_language: Option<Language>,
}

impl GoAdapter {
    /// Creates a new Go adapter using the statically bundled `tree-sitter-go` grammar.
    #[cfg(feature = "bundled-extra-langs")]
    pub const fn new() -> Self {
        Self {
            custom_language: None,
        }
    }

    /// Creates a Go adapter backed by an explicit dynamically loaded Tree-sitter `Language`.
    pub const fn with_language(language: Language) -> Self {
        Self {
            custom_language: Some(language),
        }
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }
}

#[cfg(feature = "bundled-extra-langs")]
impl Default for GoAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl LanguageAdapter for GoAdapter {
    fn language(&self) -> SupportedLanguage {
        SupportedLanguage::Go
    }

    fn tree_sitter_language(&self) -> Language {
        if let Some(ref lang) = self.custom_language {
            return lang.clone();
        }
        #[cfg(feature = "bundled-extra-langs")]
        {
            tree_sitter_go::LANGUAGE.into()
        }
        #[cfg(not(feature = "bundled-extra-langs"))]
        {
            unreachable!(
                "GoAdapter constructed without bundled-extra-langs must supply a dynamic Language"
            )
        }
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "function_declaration" => NodeCategory::Function,
            "method_declaration" => NodeCategory::Method,
            "type_spec" => NodeCategory::ClassOrStruct,
            "type_alias" => NodeCategory::TypeAlias,
            "const_spec" | "var_spec" => NodeCategory::ConstOrStatic,
            "import_spec" => NodeCategory::Import,
            "comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        match node.kind() {
            "function_declaration"
            | "method_declaration"
            | "type_spec"
            | "type_alias"
            | "const_spec"
            | "var_spec" => node
                .child_by_field_name("name")
                .and_then(|n| Self::text(&n, source)),
            _ => None,
        }
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        // Go `type Foo struct` wraps `type_spec` inside `type_declaration`; check parent when `type_spec` is single.
        let anchor = if node.kind() == "type_spec" {
            node.parent()
                .filter(|p| p.kind() == "type_declaration")
                .unwrap_or(*node)
        } else {
            *node
        };
        let mut prev = anchor.prev_sibling();
        let mut comments = Vec::new();
        while let Some(sib) = prev {
            if sib.kind() == "comment" {
                if let Some(txt) = Self::text(&sib, source) {
                    let clean = txt
                        .trim_start_matches("//")
                        .trim_start_matches("/*")
                        .trim_end_matches("*/")
                        .trim();
                    if !clean.is_empty() {
                        comments.push(clean.to_string());
                    }
                }
                prev = sib.prev_sibling();
            } else {
                break;
            }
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
        let mut params = SmallVec::new();
        let Some(plist) = node.child_by_field_name("parameters") else {
            return params;
        };
        let mut cursor = plist.walk();
        for child in plist.children(&mut cursor) {
            if child.kind() == "parameter_declaration"
                || child.kind() == "variadic_parameter_declaration"
            {
                let ty = child
                    .child_by_field_name("type")
                    .and_then(|t| Self::text(&t, source))
                    .map(|s| s.trim().to_string());
                if let Some(name_node) = child.child_by_field_name("name") {
                    if let Some(name) = Self::text(&name_node, source) {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: ty,
                            default_value: None,
                        });
                    }
                } else if let Some(ty_str) = ty {
                    params.push(ParameterInfo {
                        name: "_".to_string(),
                        type_annotation: Some(ty_str),
                        default_value: None,
                    });
                }
            }
        }
        params
    }

    fn extract_return_type<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        node.child_by_field_name("result")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.trim().to_string())
    }

    fn extract_visibility<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Visibility {
        let Some(name) = self.extract_name(node, source) else {
            return Visibility::Private;
        };
        if name.chars().next().is_some_and(char::is_uppercase) {
            Visibility::Public
        } else {
            Visibility::Private
        }
    }

    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo> {
        if node.kind() != "import_spec" {
            return None;
        }
        let path_node = node.child_by_field_name("path")?;
        let raw_path = Self::text(&path_node, source)?;
        let module_path = raw_path
            .trim()
            .trim_matches(|c| c == '"' || c == '`')
            .to_string();
        if module_path.is_empty() {
            return None;
        }
        let alias_raw = node
            .child_by_field_name("name")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.trim().to_string());
        let is_glob = alias_raw.as_deref() == Some(".");
        let alias = alias_raw.filter(|a| a != "." && a != "_");
        Some(ImportInfo {
            module_path,
            alias,
            imported_symbols: SmallVec::new(),
            symbol_aliases: SmallVec::new(),
            is_glob,
        })
    }

    fn extract_generics<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        node.child_by_field_name("type_parameters")
            .and_then(|n| Self::text(&n, source))
            .map(|s| s.trim().to_string())
    }
}

#[cfg(all(test, feature = "bundled-extra-langs"))]
mod tests {
    use super::*;
    use tree_sitter::Parser;

    #[test]
    fn test_go_adapter_declarations_and_imports() {
        let adapter = GoAdapter::new();
        let mut parser = Parser::new();
        parser
            .set_language(&adapter.tree_sitter_language())
            .unwrap();
        let src = br#"
package main

import (
    "fmt"
    h "net/http"
)

// Server handles incoming traffic.
type Server struct {
    Port int
}

// Start begins listening.
func (s *Server) Start(addr string) error {
    fmt.Println(addr, h.MethodGet)
    return nil
}

func helper() {}
"#;
        let tree = parser.parse(src, None).unwrap();
        let root = tree.root_node();
        let mut c = root.walk();
        let mut names = Vec::new();
        let mut imports = Vec::new();
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            if let Some(imp) = adapter.extract_import(&n, src) {
                imports.push((imp.module_path, imp.alias));
            }
            if let Some(name) = adapter.extract_name(&n, src) {
                let vis = adapter.extract_visibility(&n, src);
                let params = adapter.extract_parameters(&n, src);
                let ret = adapter.extract_return_type(&n, src);
                names.push((name.to_string(), vis, params.len(), ret));
            }
            for ch in n.children(&mut c) {
                stack.push(ch);
            }
        }
        assert!(imports.contains(&("fmt".to_string(), None)));
        assert!(imports.contains(&("net/http".to_string(), Some("h".to_string()))));
        assert!(names.iter().any(|(n, v, p, r)| n == "Start"
            && *v == Visibility::Public
            && *p == 1
            && r.as_deref() == Some("error")));
        assert!(names
            .iter()
            .any(|(n, v, _, _)| n == "helper" && *v == Visibility::Private));
        assert!(names
            .iter()
            .any(|(n, v, _, _)| n == "Server" && *v == Visibility::Public));
    }
}
