//! High-speed CST walker using `Box<[KindTag]>`, `TreeCursor`, and pre-resolved `NonZeroU16` field IDs.
//!
//! Replaces per-node string matching (`node.kind()`) and O(N) `node.child(i)` indexing
//! with O(1) `kind_id()` table lookups and O(1) `TreeCursor` navigation.

use std::num::NonZeroU16;
use std::sync::{Arc, OnceLock};

use smallvec::SmallVec;
use tarkik_core::SymbolKind;
use tarkik_language::{ImportInfo, LanguageAdapter, SupportedLanguage};
use tree_sitter::{Language, Node, Tree};

use crate::declaration::ParsedDeclaration;
use crate::error::{ParserError, ParserResult};
use crate::span_utils::node_to_span;
use crate::syntax_error::SyntaxError;

/// Compact 1-byte syntactic category tag indexed by Tree-sitter `node.kind_id()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KindTag {
    /// Non-declaration, non-import node (default for unrecognized or `ERROR` nodes).
    Ignore = 0,
    /// Function or method definition.
    Function,
    /// Class or struct definition.
    ClassOrStruct,
    /// Enumeration definition.
    Enum,
    /// Trait or interface definition.
    TraitOrInterface,
    /// Implementation block (`impl Foo`).
    ImplBlock,
    /// Type alias declaration.
    TypeAlias,
    /// Constant or static item declaration.
    ConstOrStatic,
    /// Macro definition.
    Macro,
    /// Import or `use` statement.
    Import,
    /// Comment or documentation comment.
    Comment,
}

/// Pre-resolved `NonZeroU16` Tree-sitter field IDs for O(1) child field lookup.
#[derive(Debug, Clone, Copy)]
pub struct PreResolvedFields {
    /// Field ID for `"name"`.
    pub name: Option<NonZeroU16>,
    /// Field ID for `"definition"` (e.g. Python `decorated_definition`).
    pub definition: Option<NonZeroU16>,
    /// Field ID for `"type"`.
    pub type_field: Option<NonZeroU16>,
    /// Field ID for `"parameters"`.
    pub parameters: Option<NonZeroU16>,
    /// Field ID for `"return_type"`.
    pub return_type: Option<NonZeroU16>,
    /// Field ID for `"body"`.
    pub body: Option<NonZeroU16>,
    /// Field ID for `"value"`.
    pub value: Option<NonZeroU16>,
    /// Field ID for `"pattern"`.
    pub pattern: Option<NonZeroU16>,
}

impl PreResolvedFields {
    /// Resolves common Tree-sitter field names against `ts_lang` once at startup.
    pub fn resolve(ts_lang: &Language) -> Self {
        Self {
            name: ts_lang.field_id_for_name("name"),
            definition: ts_lang.field_id_for_name("definition"),
            type_field: ts_lang.field_id_for_name("type"),
            parameters: ts_lang.field_id_for_name("parameters"),
            return_type: ts_lang.field_id_for_name("return_type"),
            body: ts_lang.field_id_for_name("body"),
            value: ts_lang.field_id_for_name("value"),
            pattern: ts_lang.field_id_for_name("pattern"),
        }
    }

    /// Looks up a child node using a pre-resolved `NonZeroU16` field ID.
    #[inline]
    pub fn child_by_id<'tree>(
        node: &Node<'tree>,
        field_id: Option<NonZeroU16>,
    ) -> Option<Node<'tree>> {
        field_id.and_then(|id| node.child_by_field_id(id.get()))
    }
}

/// Per-language `Box<[KindTag]>` dispatch table and pre-resolved field IDs.
#[derive(Debug, Clone)]
pub struct LanguageKindTable {
    /// Target language.
    pub language: SupportedLanguage,
    /// Dense `kind_id -> KindTag` lookup table.
    pub tags: Box<[KindTag]>,
    /// Pre-resolved field IDs for this grammar.
    pub fields: PreResolvedFields,
}

impl LanguageKindTable {
    /// Builds a `Box<[KindTag]>` lookup table for `language` from its Tree-sitter `Language`.
    ///
    /// Panics at startup if any expected node kind name is missing from the grammar
    /// (`assert_ne!(id, 0, "unknown node kind: {name}")`).
    pub fn build(language: SupportedLanguage, ts_lang: &Language) -> Self {
        let count = ts_lang.node_kind_count();
        let mut tags = vec![KindTag::Ignore; count].into_boxed_slice();

        let mappings: &[(&str, KindTag)] = match language {
            SupportedLanguage::Rust => &[
                ("function_item", KindTag::Function),
                ("struct_item", KindTag::ClassOrStruct),
                ("enum_item", KindTag::Enum),
                ("trait_item", KindTag::TraitOrInterface),
                ("impl_item", KindTag::ImplBlock),
                ("type_item", KindTag::TypeAlias),
                ("const_item", KindTag::ConstOrStatic),
                ("static_item", KindTag::ConstOrStatic),
                ("macro_definition", KindTag::Macro),
                ("use_declaration", KindTag::Import),
                ("line_comment", KindTag::Comment),
                ("block_comment", KindTag::Comment),
            ],
            SupportedLanguage::Python => &[
                ("function_definition", KindTag::Function),
                ("class_definition", KindTag::ClassOrStruct),
                ("type_alias_statement", KindTag::TypeAlias),
                ("import_statement", KindTag::Import),
                ("import_from_statement", KindTag::Import),
                ("comment", KindTag::Comment),
            ],
            SupportedLanguage::Go => &[
                ("function_declaration", KindTag::Function),
                ("method_declaration", KindTag::Function),
                ("type_spec", KindTag::ClassOrStruct),
                ("type_alias", KindTag::TypeAlias),
                ("const_spec", KindTag::ConstOrStatic),
                ("import_spec", KindTag::Import),
                ("comment", KindTag::Comment),
            ],
            SupportedLanguage::TypeScript | SupportedLanguage::Tsx => &[
                ("function_declaration", KindTag::Function),
                ("generator_function_declaration", KindTag::Function),
                ("method_definition", KindTag::Function),
                ("class_declaration", KindTag::ClassOrStruct),
                ("abstract_class_declaration", KindTag::ClassOrStruct),
                ("interface_declaration", KindTag::TraitOrInterface),
                ("enum_declaration", KindTag::Enum),
                ("type_alias_declaration", KindTag::TypeAlias),
                ("import_statement", KindTag::Import),
                ("comment", KindTag::Comment),
                ("html_comment", KindTag::Comment),
            ],
            SupportedLanguage::JavaScript => &[
                ("function_declaration", KindTag::Function),
                ("generator_function_declaration", KindTag::Function),
                ("method_definition", KindTag::Function),
                ("class_declaration", KindTag::ClassOrStruct),
                ("import_statement", KindTag::Import),
                ("comment", KindTag::Comment),
                ("html_comment", KindTag::Comment),
            ],
            SupportedLanguage::Css => &[
                ("keyframes_statement", KindTag::Function),
                ("rule_set", KindTag::ClassOrStruct),
                ("import_statement", KindTag::Import),
                ("comment", KindTag::Comment),
            ],
            SupportedLanguage::Html => &[
                ("element", KindTag::ClassOrStruct),
                ("script_element", KindTag::ClassOrStruct),
                ("style_element", KindTag::ClassOrStruct),
                ("comment", KindTag::Comment),
            ],
        };

        for &(name, tag) in mappings {
            let id = ts_lang.id_for_node_kind(name, true);
            assert_ne!(id, 0, "unknown node kind: {name}");
            if let Some(slot) = tags.get_mut(id as usize) {
                *slot = tag;
            }
        }

        Self {
            language,
            tags,
            fields: PreResolvedFields::resolve(ts_lang),
        }
    }

    /// Returns the cached `LanguageKindTable` for the given `SupportedLanguage`.
    pub fn for_language(language: SupportedLanguage, ts_lang: &Language) -> &'static Self {
        static RUST_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static PYTHON_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static GO_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static TS_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static TSX_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static JS_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static CSS_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();
        static HTML_TABLE: OnceLock<LanguageKindTable> = OnceLock::new();

        match language {
            SupportedLanguage::Rust => RUST_TABLE.get_or_init(|| Self::build(language, ts_lang)),
            SupportedLanguage::Python => {
                PYTHON_TABLE.get_or_init(|| Self::build(language, ts_lang))
            }
            SupportedLanguage::Go => GO_TABLE.get_or_init(|| Self::build(language, ts_lang)),
            SupportedLanguage::TypeScript => {
                TS_TABLE.get_or_init(|| Self::build(language, ts_lang))
            }
            SupportedLanguage::Tsx => TSX_TABLE.get_or_init(|| Self::build(language, ts_lang)),
            SupportedLanguage::JavaScript => {
                JS_TABLE.get_or_init(|| Self::build(language, ts_lang))
            }
            SupportedLanguage::Css => CSS_TABLE.get_or_init(|| Self::build(language, ts_lang)),
            SupportedLanguage::Html => HTML_TABLE.get_or_init(|| Self::build(language, ts_lang)),
        }
    }

    /// Looks up the `KindTag` for a node in O(1), safely guarding `ERROR` nodes (`kind_id() == u16::MAX`).
    #[inline]
    pub fn tag_for_node(&self, node: &Node<'_>) -> KindTag {
        self.tags
            .get(node.kind_id() as usize)
            .copied()
            .unwrap_or(KindTag::Ignore)
    }
}

/// Safely extracts UTF-8 text from a Tree-sitter node without `.unwrap()`, returning `None` on `Utf8Error`.
#[inline]
pub fn safe_utf8_text<'a>(node: &Node<'a>, source: &'a [u8]) -> Option<&'a str> {
    node.utf8_text(source).ok()
}

/// Output collected by the `TreeCursor` CST walker.
#[derive(Debug, Default)]
pub struct CstWalkOutput {
    /// Extracted declarations.
    pub declarations: Vec<ParsedDeclaration>,
    /// Extracted imports.
    pub imports: Vec<ImportInfo>,
    /// Detected syntax errors or missing tokens.
    pub syntax_errors: Vec<SyntaxError>,
}

/// Extracts a node's identifier name using pre-resolved `NonZeroU16` field IDs,
/// handling `Utf8Error` cleanly without panicking.
#[inline]
fn extract_name_fast<'a>(
    node: &Node<'a>,
    tag: KindTag,
    source: &'a [u8],
    fields: &PreResolvedFields,
) -> Option<&'a str> {
    if tag == KindTag::ImplBlock {
        return PreResolvedFields::child_by_id(node, fields.type_field)
            .and_then(|n| safe_utf8_text(&n, source));
    }

    PreResolvedFields::child_by_id(node, fields.name).and_then(|n| safe_utf8_text(&n, source))
}

/// Walks a Tree-sitter `Tree` using `TreeCursor`, `Box<[KindTag]>`, and pre-resolved `NonZeroU16` field IDs.
pub fn walk_cst_cursor(
    tree: &Tree,
    source: &[u8],
    adapter: &dyn LanguageAdapter,
    kind_table: &LanguageKindTable,
    max_depth: usize,
) -> ParserResult<CstWalkOutput> {
    let mut declarations = Vec::new();
    let mut imports = Vec::new();
    let mut syntax_errors = Vec::new();

    let delimiter = language_scope_delimiter(kind_table.language);

    let mut cursor = tree.walk();
    let mut depth: usize = 0;
    let mut scope_stack: Vec<(usize, Arc<str>)> = Vec::with_capacity(16);

    loop {
        if depth > max_depth {
            return Err(ParserError::MaxDepthExceeded {
                depth,
                limit: max_depth,
            });
        }

        let node = cursor.node();

        // Guard ERROR nodes (kind_id() == u16::MAX) via bounded table lookup.
        let tag = kind_table.tag_for_node(&node);

        if node.is_error() {
            syntax_errors.push(SyntaxError::new(
                node_to_span(&node),
                format!("Syntax error at '{}'", node.kind()),
                false,
            ));
        } else if node.is_missing() {
            syntax_errors.push(SyntaxError::new(
                node_to_span(&node),
                format!("Missing expected token '{}'", node.kind()),
                true,
            ));
        }

        let current_scope = scope_stack.last().map(|(_, s)| s.as_ref());

        match tag {
            KindTag::Import => {
                if let Some(import_info) = adapter.extract_import(&node, source) {
                    imports.push(import_info);
                }
            }
            KindTag::Function => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields)
                    .or_else(|| adapter.extract_name(&node, source))
                {
                    let go_recv = if kind_table.language == SupportedLanguage::Go {
                        extract_go_receiver_type(&node, source)
                    } else {
                        None
                    };
                    let eff_scope = current_scope.or(go_recv.as_deref());
                    let is_method = eff_scope.is_some();
                    let symbol_kind = if is_method {
                        SymbolKind::Method
                    } else {
                        SymbolKind::Function
                    };

                    let qualified_name = match eff_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}"),
                        None => name.to_string(),
                    };

                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let parameters = adapter.extract_parameters(&node, source);
                    let return_type = adapter.extract_return_type(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let is_async = adapter.is_async(&node, source);
                    let decorators = adapter.extract_decorators(&node, source);
                    let generics = adapter.extract_generics(&node, source);

                    declarations.push(
                        ParsedDeclaration::new(
                            symbol_kind,
                            name,
                            qualified_name,
                            span,
                            visibility,
                            parameters,
                            return_type,
                            docstring,
                        )
                        .with_async(is_async)
                        .with_decorators(decorators)
                        .with_generics(generics),
                    );
                }
            }
            KindTag::ClassOrStruct => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields)
                    .or_else(|| adapter.extract_name(&node, source))
                {
                    let symbol_kind = class_or_struct_kind(kind_table.language, &node);

                    let qualified_name: Arc<str> = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}").into(),
                        None => Arc::from(name),
                    };

                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let decorators = adapter.extract_decorators(&node, source);
                    let generics = adapter.extract_generics(&node, source);

                    declarations.push(
                        ParsedDeclaration::new(
                            symbol_kind,
                            name,
                            &*qualified_name,
                            span,
                            visibility,
                            SmallVec::new(),
                            None,
                            docstring,
                        )
                        .with_decorators(decorators)
                        .with_generics(generics),
                    );

                    scope_stack.push((depth, qualified_name));
                }
                if kind_table.language == SupportedLanguage::Html {
                    if let Some(imp) = adapter.extract_import(&node, source) {
                        imports.push(imp);
                    }
                }
            }
            KindTag::Enum => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let qualified_name: Arc<str> = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}").into(),
                        None => Arc::from(name),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let generics = adapter.extract_generics(&node, source);

                    declarations.push(
                        ParsedDeclaration::new(
                            SymbolKind::Enum,
                            name,
                            &*qualified_name,
                            span,
                            visibility,
                            SmallVec::new(),
                            None,
                            docstring,
                        )
                        .with_generics(generics),
                    );

                    scope_stack.push((depth, qualified_name));
                }
            }
            KindTag::TraitOrInterface => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let symbol_kind = trait_or_interface_kind(kind_table.language);

                    let qualified_name: Arc<str> = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}").into(),
                        None => Arc::from(name),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let generics = adapter.extract_generics(&node, source);

                    declarations.push(
                        ParsedDeclaration::new(
                            symbol_kind,
                            name,
                            &*qualified_name,
                            span,
                            visibility,
                            SmallVec::new(),
                            None,
                            docstring,
                        )
                        .with_generics(generics),
                    );

                    scope_stack.push((depth, qualified_name));
                }
            }
            KindTag::TypeAlias => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let qualified_name = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}"),
                        None => name.to_string(),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let generics = adapter.extract_generics(&node, source);

                    declarations.push(
                        ParsedDeclaration::new(
                            SymbolKind::TypeAlias,
                            name,
                            qualified_name,
                            span,
                            visibility,
                            SmallVec::new(),
                            None,
                            docstring,
                        )
                        .with_generics(generics),
                    );
                }
            }
            KindTag::ConstOrStatic => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let qualified_name = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}"),
                        None => name.to_string(),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);

                    declarations.push(ParsedDeclaration::new(
                        SymbolKind::Constant,
                        name,
                        qualified_name,
                        span,
                        visibility,
                        SmallVec::new(),
                        None,
                        docstring,
                    ));
                }
            }
            KindTag::Macro => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    declarations.push(ParsedDeclaration::new(
                        SymbolKind::Macro,
                        name,
                        name,
                        span,
                        visibility,
                        SmallVec::new(),
                        None,
                        None,
                    ));
                }
            }
            KindTag::ImplBlock => {
                if let Some(impl_target) = extract_name_fast(&node, tag, source, &kind_table.fields)
                {
                    scope_stack.push((depth, Arc::from(impl_target)));
                }
            }
            KindTag::Comment | KindTag::Ignore => {
                if current_scope.is_none()
                    && matches!(
                        kind_table.language,
                        SupportedLanguage::TypeScript
                            | SupportedLanguage::Tsx
                            | SupportedLanguage::JavaScript
                    )
                    && node.kind() == "variable_declarator"
                {
                    if let Some(decl_node) = node.parent() {
                        let decl_kind = decl_node.kind();
                        let is_var_decl =
                            matches!(decl_kind, "lexical_declaration" | "variable_declaration");
                        let parent_kind = decl_node.parent().map(|p| p.kind());
                        let is_exported = parent_kind == Some("export_statement");
                        let is_top_level = is_exported || parent_kind == Some("program");
                        if is_var_decl && is_top_level {
                            if let Some(name_node) = node.child_by_field_name("name") {
                                if name_node.kind() == "identifier" {
                                    if let Ok(name) = name_node.utf8_text(source) {
                                        let name = name.trim();
                                        if !name.is_empty() {
                                            let val_node = node.child_by_field_name("value");
                                            if let Some(val_node) = val_node.filter(|v| {
                                                matches!(
                                                    v.kind(),
                                                    "arrow_function"
                                                        | "function_expression"
                                                        | "generator_function"
                                                )
                                            }) {
                                                let visibility = if is_exported {
                                                    tarkik_core::Visibility::Public
                                                } else {
                                                    tarkik_core::Visibility::Private
                                                };
                                                let is_async = val_node
                                                    .child(0)
                                                    .is_some_and(|c| c.kind() == "async");
                                                let parameters =
                                                    adapter.extract_parameters(&val_node, source);
                                                let return_type =
                                                    adapter.extract_return_type(&val_node, source);
                                                let docstring =
                                                    adapter.extract_doc_comment(&decl_node, source);
                                                declarations.push(
                                                    ParsedDeclaration::new(
                                                        SymbolKind::Function,
                                                        name,
                                                        name,
                                                        node_to_span(&node),
                                                        visibility,
                                                        parameters,
                                                        return_type,
                                                        docstring,
                                                    )
                                                    .with_async(is_async),
                                                );
                                            } else if is_exported {
                                                let is_const = decl_kind == "lexical_declaration"
                                                    && {
                                                        let mut decl_cursor = decl_node.walk();
                                                        let has_const = decl_node
                                                            .children(&mut decl_cursor)
                                                            .any(|c| c.kind() == "const");
                                                        has_const
                                                    };
                                                let symbol_kind = if is_const {
                                                    SymbolKind::Constant
                                                } else {
                                                    SymbolKind::Variable
                                                };
                                                let docstring =
                                                    adapter.extract_doc_comment(&decl_node, source);
                                                declarations.push(ParsedDeclaration::new(
                                                    symbol_kind,
                                                    name,
                                                    name,
                                                    node_to_span(&node),
                                                    tarkik_core::Visibility::Public,
                                                    SmallVec::new(),
                                                    None,
                                                    docstring,
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if cursor.goto_first_child() {
            depth += 1;
            continue;
        }

        loop {
            while let Some(&(scope_depth, _)) = scope_stack.last() {
                if scope_depth >= depth {
                    scope_stack.pop();
                } else {
                    break;
                }
            }

            if cursor.goto_next_sibling() {
                break;
            }

            if !cursor.goto_parent() {
                return Ok(CstWalkOutput {
                    declarations,
                    imports,
                    syntax_errors,
                });
            }
            depth -= 1;
        }
    }
}

#[inline]
pub(crate) fn language_scope_delimiter(lang: SupportedLanguage) -> &'static str {
    match lang {
        SupportedLanguage::Rust => "::",
        SupportedLanguage::Python
        | SupportedLanguage::Go
        | SupportedLanguage::TypeScript
        | SupportedLanguage::Tsx
        | SupportedLanguage::JavaScript
        | SupportedLanguage::Css
        | SupportedLanguage::Html => ".",
    }
}

#[inline]
pub(crate) fn class_or_struct_kind(lang: SupportedLanguage, node: &Node<'_>) -> SymbolKind {
    match lang {
        SupportedLanguage::Go => {
            if node
                .child_by_field_name("type")
                .is_some_and(|t| t.kind() == "interface_type")
            {
                SymbolKind::Interface
            } else {
                SymbolKind::Struct
            }
        }
        SupportedLanguage::Rust => SymbolKind::Struct,
        SupportedLanguage::Python
        | SupportedLanguage::TypeScript
        | SupportedLanguage::Tsx
        | SupportedLanguage::JavaScript
        | SupportedLanguage::Css
        | SupportedLanguage::Html => SymbolKind::Class,
    }
}

#[inline]
pub(crate) fn trait_or_interface_kind(lang: SupportedLanguage) -> SymbolKind {
    match lang {
        SupportedLanguage::Rust => SymbolKind::Trait,
        SupportedLanguage::Python
        | SupportedLanguage::Go
        | SupportedLanguage::TypeScript
        | SupportedLanguage::Tsx
        | SupportedLanguage::JavaScript
        | SupportedLanguage::Css
        | SupportedLanguage::Html => SymbolKind::Interface,
    }
}

pub(crate) fn extract_go_receiver_type(node: &Node<'_>, source: &[u8]) -> Option<String> {
    let recv = node.child_by_field_name("receiver")?;
    let mut stack = vec![recv];
    while let Some(n) = stack.pop() {
        if n.kind() == "type_identifier" {
            if let Some(txt) = safe_utf8_text(&n, source) {
                let clean = txt.trim();
                if !clean.is_empty() {
                    return Some(clean.to_string());
                }
            }
        }
        let mut c = n.walk();
        for ch in n.children(&mut c) {
            stack.push(ch);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tarkik_core::{SymbolKind, Visibility};
    use tarkik_language::{LanguageRegistry, SupportedLanguage};

    use crate::TarkikParser;

    fn parse_decls(
        lang: SupportedLanguage,
        source: &str,
    ) -> Option<Vec<crate::declaration::ParsedDeclaration>> {
        let registry = Arc::new(LanguageRegistry::new());
        let Some(adapter) = registry.get(lang) else {
            eprintln!(
                "skipping test for {lang:?}: grammar not available (enable --features bundled-extra-langs or install dynamic grammars)"
            );
            return None;
        };
        let mut parser = TarkikParser::new(adapter).unwrap();
        let parsed = parser.parse(source).unwrap();
        assert!(
            !parsed.has_errors(),
            "unexpected syntax errors for {lang:?}: {:?}",
            parsed.syntax_errors
        );
        Some(parsed.declarations)
    }

    #[test]
    fn test_js_ts_tsx_top_level_variable_declarators() {
        let source = r#"
export const CONFIG = { retries: 3 };
export const API_URL = "https://example.com";
export const A = 1, B = 2;
export let state = 0;
export var cfg = {};
export const helper = (x) => x + 1;
const privateHelper = function(x) { return x; };
const INTERNAL = { secret: true };
let localState = 1;
var localCfg = {};
function outer() {
    const nested = 42;
    return nested;
}
"#;

        for lang in [
            SupportedLanguage::JavaScript,
            SupportedLanguage::TypeScript,
            SupportedLanguage::Tsx,
        ] {
            let Some(decls) = parse_decls(lang, source) else {
                continue;
            };
            let find = |name: &str| decls.iter().find(|d| d.name == name);

            let config = find("CONFIG").unwrap_or_else(|| panic!("{lang:?}: missing CONFIG"));
            assert_eq!(config.kind, SymbolKind::Constant, "{lang:?}");
            assert_eq!(config.visibility, Visibility::Public, "{lang:?}");

            let api_url = find("API_URL").unwrap_or_else(|| panic!("{lang:?}: missing API_URL"));
            assert_eq!(api_url.kind, SymbolKind::Constant, "{lang:?}");
            assert_eq!(api_url.visibility, Visibility::Public, "{lang:?}");

            let a = find("A").unwrap_or_else(|| panic!("{lang:?}: missing A"));
            assert_eq!(a.kind, SymbolKind::Constant, "{lang:?}");
            assert_eq!(a.visibility, Visibility::Public, "{lang:?}");

            let b = find("B").unwrap_or_else(|| panic!("{lang:?}: missing B"));
            assert_eq!(b.kind, SymbolKind::Constant, "{lang:?}");
            assert_eq!(b.visibility, Visibility::Public, "{lang:?}");

            let state = find("state").unwrap_or_else(|| panic!("{lang:?}: missing state"));
            assert_eq!(state.kind, SymbolKind::Variable, "{lang:?}");
            assert_eq!(state.visibility, Visibility::Public, "{lang:?}");

            let cfg = find("cfg").unwrap_or_else(|| panic!("{lang:?}: missing cfg"));
            assert_eq!(cfg.kind, SymbolKind::Variable, "{lang:?}");
            assert_eq!(cfg.visibility, Visibility::Public, "{lang:?}");

            let helper = find("helper").unwrap_or_else(|| panic!("{lang:?}: missing helper"));
            assert_eq!(helper.kind, SymbolKind::Function, "{lang:?}");
            assert_eq!(helper.visibility, Visibility::Public, "{lang:?}");

            let private_helper =
                find("privateHelper").unwrap_or_else(|| panic!("{lang:?}: missing privateHelper"));
            assert_eq!(private_helper.kind, SymbolKind::Function, "{lang:?}");
            assert_eq!(private_helper.visibility, Visibility::Private, "{lang:?}");

            assert!(
                find("INTERNAL").is_none(),
                "{lang:?}: INTERNAL must not be indexed"
            );
            assert!(
                find("localState").is_none(),
                "{lang:?}: localState must not be indexed"
            );
            assert!(
                find("localCfg").is_none(),
                "{lang:?}: localCfg must not be indexed"
            );
            assert!(
                find("nested").is_none(),
                "{lang:?}: nested must not be indexed"
            );
        }
    }

    #[test]
    fn test_js_mixed_multiple_declarators_in_export() {
        let source = r#"
export const fnItem = () => 1, valItem = 2;
"#;
        let Some(decls) = parse_decls(SupportedLanguage::JavaScript, source) else {
            return;
        };
        let fn_item = decls.iter().find(|d| d.name == "fnItem").unwrap();
        assert_eq!(fn_item.kind, SymbolKind::Function);
        assert_eq!(fn_item.visibility, Visibility::Public);

        let val_item = decls.iter().find(|d| d.name == "valItem").unwrap();
        assert_eq!(val_item.kind, SymbolKind::Constant);
        assert_eq!(val_item.visibility, Visibility::Public);
    }
}
