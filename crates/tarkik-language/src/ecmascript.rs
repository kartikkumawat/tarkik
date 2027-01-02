//! Shared ECMAScript adapters for TypeScript, TSX, and JavaScript.

use smallvec::SmallVec;
use tarkik_core::Visibility;
use tree_sitter::{Language, Node};

use crate::adapter::{ImportInfo, LanguageAdapter, NodeCategory, ParameterInfo};
use crate::supported::SupportedLanguage;

/// Shared adapter implementation parameterized by `SupportedLanguage::{TypeScript, Tsx, JavaScript}`.
#[derive(Debug, Clone)]
pub struct EcmaScriptAdapter {
    lang: SupportedLanguage,
    custom_language: Option<Language>,
}

/// Language adapter for TypeScript (`.ts`, `.mts`, `.cts`).
pub type TypeScriptAdapter = EcmaScriptAdapter;
/// Language adapter for TSX (`.tsx`).
pub type TsxAdapter = EcmaScriptAdapter;
/// Language adapter for JavaScript (`.js`, `.mjs`, `.cjs`, `.jsx`).
pub type JavaScriptAdapter = EcmaScriptAdapter;

impl EcmaScriptAdapter {
    /// Creates an adapter for TypeScript (`.ts`, `.mts`, `.cts`) using the bundled grammar.
    #[cfg(feature = "bundled-extra-langs")]
    pub const fn new_typescript() -> Self {
        Self {
            lang: SupportedLanguage::TypeScript,
            custom_language: None,
        }
    }

    /// Creates an adapter for TSX (`.tsx`) using the bundled grammar.
    #[cfg(feature = "bundled-extra-langs")]
    pub const fn new_tsx() -> Self {
        Self {
            lang: SupportedLanguage::Tsx,
            custom_language: None,
        }
    }

    /// Creates an adapter for JavaScript (`.js`, `.mjs`, `.cjs`, `.jsx`) using the bundled grammar.
    #[cfg(feature = "bundled-extra-langs")]
    pub const fn new_javascript() -> Self {
        Self {
            lang: SupportedLanguage::JavaScript,
            custom_language: None,
        }
    }

    /// Creates an adapter for `lang` (`TypeScript`, `Tsx`, or `JavaScript`) backed by a
    /// dynamically loaded Tree-sitter `Language`.
    pub const fn with_language(lang: SupportedLanguage, language: Language) -> Self {
        Self {
            lang,
            custom_language: Some(language),
        }
    }

    fn text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        node.utf8_text(source).ok()
    }
}

impl LanguageAdapter for EcmaScriptAdapter {
    fn language(&self) -> SupportedLanguage {
        self.lang
    }

    fn tree_sitter_language(&self) -> Language {
        if let Some(ref lang) = self.custom_language {
            return lang.clone();
        }
        #[cfg(feature = "bundled-extra-langs")]
        {
            match self.lang {
                SupportedLanguage::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
                SupportedLanguage::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
                SupportedLanguage::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
                _ => unreachable!("EcmaScriptAdapter initialized for non-ECMAScript language"),
            }
        }
        #[cfg(not(feature = "bundled-extra-langs"))]
        {
            unreachable!("EcmaScriptAdapter constructed without bundled-extra-langs must supply a dynamic Language")
        }
    }

    fn node_category(&self, node_kind: &str) -> NodeCategory {
        match node_kind {
            "function_declaration" | "generator_function_declaration" => NodeCategory::Function,
            "method_definition" | "abstract_method_signature" => NodeCategory::Method,
            "class_declaration" | "abstract_class_declaration" => NodeCategory::ClassOrStruct,
            "interface_declaration" => NodeCategory::TraitOrInterface,
            "enum_declaration" => NodeCategory::Enum,
            "type_alias_declaration" => NodeCategory::TypeAlias,
            "internal_module" => NodeCategory::Namespace,
            "import_statement" => NodeCategory::Import,
            "comment" | "html_comment" => NodeCategory::Comment,
            _ => NodeCategory::Other,
        }
    }

    fn extract_name<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
        match node.kind() {
            "function_declaration"
            | "generator_function_declaration"
            | "method_definition"
            | "abstract_method_signature"
            | "class_declaration"
            | "abstract_class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "type_alias_declaration"
            | "internal_module" => node
                .child_by_field_name("name")
                .and_then(|n| Self::text(&n, source)),
            _ => None,
        }
    }

    fn extract_doc_comment<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<String> {
        let anchor = node
            .parent()
            .filter(|p| p.kind() == "export_statement")
            .unwrap_or(*node);
        let mut prev = anchor.prev_sibling();
        let mut comments = Vec::new();
        while let Some(sib) = prev {
            if sib.kind() == "comment" {
                if let Some(txt) = Self::text(&sib, source) {
                    if txt.starts_with("/**") {
                        let clean = txt
                            .trim_start_matches("/**")
                            .trim_end_matches("*/")
                            .lines()
                            .map(|l| l.trim().trim_start_matches('*').trim())
                            .filter(|l| !l.is_empty())
                            .collect::<Vec<_>>()
                            .join("\n");
                        if !clean.is_empty() {
                            comments.push(clean);
                        }
                        break;
                    } else if txt.starts_with("//") {
                        let clean = txt.trim_start_matches("//").trim();
                        if !clean.is_empty() {
                            comments.push(clean.to_string());
                        }
                    } else {
                        break;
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
            match child.kind() {
                "required_parameter" | "optional_parameter" => {
                    let name = child
                        .child_by_field_name("pattern")
                        .or_else(|| child.child_by_field_name("name"))
                        .and_then(|n| Self::text(&n, source))
                        .unwrap_or("")
                        .trim();
                    if name.is_empty() {
                        continue;
                    }
                    let ty = child
                        .child_by_field_name("type")
                        .and_then(|t| Self::text(&t, source))
                        .map(|s| s.trim().trim_start_matches(':').trim().to_string());
                    let default_value = child
                        .child_by_field_name("value")
                        .and_then(|v| Self::text(&v, source))
                        .map(|s| s.trim().to_string());
                    params.push(ParameterInfo {
                        name: name.to_string(),
                        type_annotation: ty,
                        default_value,
                    });
                }
                "identifier" | "rest_pattern" => {
                    if let Some(name) = Self::text(&child, source) {
                        params.push(ParameterInfo {
                            name: name.trim().to_string(),
                            type_annotation: None,
                            default_value: None,
                        });
                    }
                }
                "assignment_pattern" => {
                    let name = child
                        .child_by_field_name("left")
                        .and_then(|n| Self::text(&n, source))
                        .unwrap_or("")
                        .trim();
                    let default_value = child
                        .child_by_field_name("right")
                        .and_then(|n| Self::text(&n, source))
                        .map(|s| s.trim().to_string());
                    if !name.is_empty() {
                        params.push(ParameterInfo {
                            name: name.to_string(),
                            type_annotation: None,
                            default_value,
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
            .map(|s| s.trim().trim_start_matches(':').trim().to_string())
            .filter(|s| !s.is_empty())
    }

    fn extract_visibility<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Visibility {
        // Check TypeScript member accessibility modifier (`private` / `protected` / `public`).
        let mut c = node.walk();
        for ch in node.children(&mut c) {
            if ch.kind() == "accessibility_modifier" {
                if let Some(txt) = Self::text(&ch, source) {
                    return match txt.trim() {
                        "public" => Visibility::Public,
                        "protected" => Visibility::Restricted,
                        _ => Visibility::Private,
                    };
                }
            }
        }
        if node
            .parent()
            .is_some_and(|p| p.kind() == "export_statement")
        {
            return Visibility::Public;
        }
        if matches!(
            node.kind(),
            "method_definition" | "abstract_method_signature"
        ) {
            // Class methods in JS/TS are public unless prefixed (`#name`) or `private`/`protected`.
            if self
                .extract_name(node, source)
                .is_some_and(|n| n.starts_with('#'))
            {
                return Visibility::Private;
            }
            return Visibility::Public;
        }
        Visibility::Private
    }

    fn extract_import<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> Option<ImportInfo> {
        if node.kind() != "import_statement" {
            return None;
        }
        let source_node = node.child_by_field_name("source")?;
        let module_path = Self::text(&source_node, source)?
            .trim()
            .trim_matches(|c| matches!(c, '\'' | '"' | '`'))
            .to_string();
        if module_path.is_empty() {
            return None;
        }

        let mut imported_symbols = SmallVec::new();
        let mut symbol_aliases = SmallVec::new();
        let mut alias = None;
        let mut is_glob = false;

        let mut stack = vec![*node];
        while let Some(cur) = stack.pop() {
            match cur.kind() {
                "namespace_import" => {
                    is_glob = true;
                    let mut wc = cur.walk();
                    for ch in cur.children(&mut wc) {
                        if ch.kind() == "identifier" {
                            if let Some(txt) = Self::text(&ch, source) {
                                alias = Some(txt.to_string());
                            }
                        }
                    }
                }
                "import_specifier" => {
                    let name_text = cur
                        .child_by_field_name("name")
                        .and_then(|n| Self::text(&n, source));
                    let alias_text = cur
                        .child_by_field_name("alias")
                        .and_then(|n| Self::text(&n, source));
                    if let Some(txt) = name_text {
                        imported_symbols.push(txt.to_string());
                    }
                    if let (Some(orig), Some(local)) = (name_text, alias_text) {
                        if orig != local {
                            symbol_aliases.push((local.to_string(), orig.to_string()));
                        }
                    }
                }
                "import_clause" => {
                    let mut wc = cur.walk();
                    for ch in cur.children(&mut wc) {
                        if ch.kind() == "identifier" {
                            if let Some(txt) = Self::text(&ch, source) {
                                imported_symbols.push(txt.to_string());
                            }
                        } else {
                            stack.push(ch);
                        }
                    }
                }
                _ => {
                    let mut wc = cur.walk();
                    for ch in cur.children(&mut wc) {
                        if matches!(
                            ch.kind(),
                            "import_clause"
                                | "named_imports"
                                | "import_specifier"
                                | "namespace_import"
                        ) {
                            stack.push(ch);
                        }
                    }
                }
            }
        }

        Some(ImportInfo {
            module_path,
            alias,
            imported_symbols,
            symbol_aliases,
            is_glob,
        })
    }

    fn is_async<'a>(&self, node: &Node<'a>, _source: &'a [u8]) -> bool {
        let mut c = node.walk();
        for ch in node.children(&mut c) {
            if ch.kind() == "async" {
                return true;
            }
        }
        false
    }

    fn extract_decorators<'a>(&self, node: &Node<'a>, source: &'a [u8]) -> SmallVec<[String; 2]> {
        let mut out = SmallVec::new();
        let mut c = node.walk();
        for ch in node.children(&mut c) {
            if ch.kind() == "decorator" {
                if let Some(txt) = Self::text(&ch, source) {
                    out.push(txt.trim().to_string());
                }
            }
        }
        out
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
    fn test_typescript_tsx_and_js_adapters() {
        let ts_adapter = TypeScriptAdapter::new_typescript();
        let mut parser = Parser::new();
        parser
            .set_language(&ts_adapter.tree_sitter_language())
            .unwrap();
        let ts_src = br#"
import { createServer as startServer, type ViteDevServer } from 'vite';
import * as path from "path";

export interface Config {
    port: number;
}

export type ServerMode = "dev" | "prod";

export enum Status {
    Ready,
}

/** Boots the server cleanly. */
export async function bootServer<T>(host: string, port: number = 3000): Promise<T> {
    return startServer(host, port) as T;
}

class Client {
    private ping(): void {}
}
"#;
        let tree = parser.parse(ts_src, None).unwrap();
        let mut stack = vec![tree.root_node()];
        let mut imports = Vec::new();
        let mut decls = Vec::new();
        while let Some(n) = stack.pop() {
            if let Some(imp) = ts_adapter.extract_import(&n, ts_src) {
                imports.push(imp);
            }
            if let Some(name) = ts_adapter.extract_name(&n, ts_src) {
                let vis = ts_adapter.extract_visibility(&n, ts_src);
                let is_async = ts_adapter.is_async(&n, ts_src);
                let params = ts_adapter.extract_parameters(&n, ts_src);
                let ret = ts_adapter.extract_return_type(&n, ts_src);
                let gen = ts_adapter.extract_generics(&n, ts_src);
                decls.push((name.to_string(), vis, is_async, params.len(), ret, gen));
            }
            let mut c = n.walk();
            for ch in n.children(&mut c) {
                stack.push(ch);
            }
        }
        assert!(imports.iter().any(|i| i.module_path == "vite"
            && i.imported_symbols.contains(&"createServer".to_string())
            && !i.imported_symbols.contains(&"startServer".to_string())
            && i.original_for_local("startServer") == Some("createServer")));
        assert!(imports
            .iter()
            .any(|i| i.module_path == "path" && i.is_glob && i.alias.as_deref() == Some("path")));
        assert!(decls.iter().any(|(n, v, async_flag, p, ret, gen)| {
            n == "bootServer"
                && *v == Visibility::Public
                && *async_flag
                && *p == 2
                && ret.as_deref() == Some("Promise<T>")
                && gen.as_deref() == Some("<T>")
        }));
        assert!(decls
            .iter()
            .any(|(n, v, _, _, _, _)| n == "ping" && *v == Visibility::Private));

        let tsx_adapter = TsxAdapter::new_tsx();
        parser
            .set_language(&tsx_adapter.tree_sitter_language())
            .unwrap();
        let tsx_tree = parser
            .parse(
                b"export function App({ title }: Props) { return <h1>{title}</h1>; }",
                None,
            )
            .unwrap();
        assert!(!tsx_tree.root_node().has_error());

        let js_adapter = JavaScriptAdapter::new_javascript();
        parser
            .set_language(&js_adapter.tree_sitter_language())
            .unwrap();
        let js_tree = parser
            .parse(b"export function add(a, b = 1) { return a + b; }", None)
            .unwrap();
        assert!(!js_tree.root_node().has_error());
    }
}
