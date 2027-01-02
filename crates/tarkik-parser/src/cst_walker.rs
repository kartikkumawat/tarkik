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

use crate::declaration::{DeclarationFlags, ParsedDeclaration};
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
    /// Namespace or internal module declaration (e.g. TypeScript `namespace Foo`).
    Namespace,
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
                ("var_spec", KindTag::ConstOrStatic),
                ("import_spec", KindTag::Import),
                ("comment", KindTag::Comment),
            ],
            SupportedLanguage::TypeScript | SupportedLanguage::Tsx => &[
                ("function_declaration", KindTag::Function),
                ("generator_function_declaration", KindTag::Function),
                ("method_definition", KindTag::Function),
                ("abstract_method_signature", KindTag::Function),
                ("class_declaration", KindTag::ClassOrStruct),
                ("abstract_class_declaration", KindTag::ClassOrStruct),
                ("interface_declaration", KindTag::TraitOrInterface),
                ("enum_declaration", KindTag::Enum),
                ("type_alias_declaration", KindTag::TypeAlias),
                ("internal_module", KindTag::Namespace),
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

fn unwrap_react_component_fn<'a>(node: Node<'a>, source: &[u8], depth: usize) -> Option<Node<'a>> {
    if depth > 4 {
        return None;
    }
    match node.kind() {
        "arrow_function" | "function_expression" | "generator_function" => Some(node),
        "call_expression" => {
            let func = node.child_by_field_name("function")?;
            let callee = safe_utf8_text(&func, source)?.trim();
            let is_react_hoc = matches!(
                callee,
                "memo" | "React.memo" | "forwardRef" | "React.forwardRef"
            );
            if !is_react_hoc {
                return None;
            }
            let args = node.child_by_field_name("arguments")?;
            let first = args.named_child(0)?;
            unwrap_react_component_fn(first, source, depth + 1)
        }
        _ => None,
    }
}

/// Detects zero-allocation [`DeclarationFlags`] directly from a declaration AST node.
/// Shared across bundled and dynamically installed grammars.
pub(crate) fn detect_declaration_flags(
    node: &Node<'_>,
    name: &str,
    _source: &[u8],
    language: SupportedLanguage,
) -> DeclarationFlags {
    let mut flags = DeclarationFlags::NONE;
    let kind = node.kind();

    if matches!(kind, "const_item" | "const_declaration" | "const_spec") {
        flags = flags.union(DeclarationFlags::CONST);
    }
    if kind == "static_item" {
        flags = flags.union(DeclarationFlags::STATIC);
    }
    if matches!(
        kind,
        "abstract_class_declaration" | "abstract_method_signature"
    ) {
        flags = flags.union(DeclarationFlags::ABSTRACT);
    }
    if matches!(
        kind,
        "generator_function_declaration" | "generator_function"
    ) {
        flags = flags.union(DeclarationFlags::GENERATOR);
    }

    match language {
        SupportedLanguage::Python => {
            if name == "__init__" {
                flags = flags.union(DeclarationFlags::CONSTRUCTOR);
            } else if name == "__del__" {
                flags = flags.union(DeclarationFlags::DESTRUCTOR);
            }
        }
        SupportedLanguage::JavaScript | SupportedLanguage::TypeScript | SupportedLanguage::Tsx => {
            if name == "constructor" {
                flags = flags.union(DeclarationFlags::CONSTRUCTOR);
            }
            for i in 0..node.child_count() {
                if let Some(child) = node.child(i) {
                    match child.kind() {
                        "static" => flags = flags.union(DeclarationFlags::STATIC),
                        "abstract" => flags = flags.union(DeclarationFlags::ABSTRACT),
                        "override" | "override_modifier" => {
                            flags = flags.union(DeclarationFlags::OVERRIDE);
                        }
                        "readonly" => flags = flags.union(DeclarationFlags::READONLY),
                        "*" if kind == "method_definition" => {
                            flags = flags.union(DeclarationFlags::GENERATOR);
                        }
                        "const" => flags = flags.union(DeclarationFlags::CONST),
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }

    flags
}

/// Filters known upstream Tree-sitter 0.23 grammar false positives on valid JSX/CSS syntax
/// without hiding real syntax errors (e.g. `} finaly {` or broken CSS declarations):
///
/// 1. `tree-sitter-javascript` 0.23 rejects bare `&` / `&#` inside JSX text and double-quoted
///    JSX attribute strings (valid in React/Babel/Vite).
/// 2. `tree-sitter-css` 0.23 rejects comma-separated `@keyframes` selectors such as `0%, 100%`.
pub(crate) fn is_known_grammar_false_positive(
    node: &Node<'_>,
    source: &[u8],
    language: SupportedLanguage,
) -> bool {
    let text = node.utf8_text(source).unwrap_or("").trim();
    match language {
        SupportedLanguage::JavaScript | SupportedLanguage::Tsx => {
            if text.is_empty() && !node.is_missing() {
                return false;
            }
            let prev_byte_is_amp = node
                .start_byte()
                .checked_sub(1)
                .and_then(|idx| source.get(idx))
                .is_some_and(|&b| b == b'&');
            let next_two_are_entity = source
                .get(node.end_byte()..node.end_byte().saturating_add(2))
                .is_some_and(|s| s == b"&#");
            // When a JSX self-closing/opening tag has multiple `&#` sequences inside a
            // double-quoted attribute (e.g. HTML regex `pattern="...&#...&#..."`),
            // tree-sitter-javascript 0.23 wraps the entire `<tag ... />` in an ERROR node
            // and flags the `#` after `&` (or the single char immediately before `&#`).
            if !node.is_missing() {
                if (text == "#" && prev_byte_is_amp) || (text.len() == 1 && next_two_are_entity) {
                    return true;
                }
                if text.starts_with('<')
                    && text.ends_with('>')
                    && text.contains("=\"")
                    && text.contains("&#")
                {
                    return true;
                }
            }
            let in_jsx_context = has_ancestor_kind(
                node,
                &[
                    "jsx_element",
                    "jsx_self_closing_element",
                    "jsx_opening_element",
                    "jsx_attribute",
                    "jsx_text",
                ],
                6,
            );
            if !in_jsx_context {
                return false;
            }
            if node.is_missing() {
                return node.kind() == ";"
                    || node
                        .prev_sibling()
                        .is_some_and(|p| p.utf8_text(source).is_ok_and(|t| t.contains('&')));
            }
            text == "&"
                || text == "&#"
                || text == "&;"
                || (text.starts_with('&') && !text.contains(['<', '>', '{', '}']))
                || (has_ancestor_kind(node, &["jsx_attribute", "string"], 4)
                    && (text.contains('&') || prev_byte_is_amp))
        }
        SupportedLanguage::Css => {
            if !has_ancestor_kind(node, &["keyframes_statement", "keyframe_block_list"], 4) {
                return false;
            }
            if node.is_missing() {
                return false;
            }
            let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == ',');
            text.contains(',')
                && (trimmed.is_empty()
                    || trimmed
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .all(|part| {
                            part == "from"
                                || part == "to"
                                || part.strip_suffix('%').is_some_and(|num| {
                                    !num.is_empty() && num.parse::<f32>().is_ok()
                                })
                        }))
        }
        _ => false,
    }
}

fn has_ancestor_kind(node: &Node<'_>, kinds: &[&str], max_hops: usize) -> bool {
    let mut cur = node.parent();
    let mut hops = 0;
    while let Some(p) = cur {
        if kinds.contains(&p.kind()) {
            return true;
        }
        hops += 1;
        if hops >= max_hops {
            break;
        }
        cur = p.parent();
    }
    false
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
    let js_exported_idents = if matches!(
        kind_table.language,
        SupportedLanguage::TypeScript | SupportedLanguage::Tsx | SupportedLanguage::JavaScript
    ) {
        collect_js_exported_idents(&tree.root_node(), source)
    } else {
        std::collections::HashSet::new()
    };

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
            if !is_known_grammar_false_positive(&node, source, kind_table.language) {
                syntax_errors.push(SyntaxError::new(
                    node_to_span(&node),
                    format!("Syntax error at '{}'", node.kind()),
                    false,
                ));
            }
        } else if node.is_missing()
            && !is_known_grammar_false_positive(&node, source, kind_table.language)
        {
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
                    let flags = detect_declaration_flags(&node, name, source, kind_table.language);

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
                        .with_generics(generics)
                        .with_flags(flags),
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
                    let flags = detect_declaration_flags(&node, name, source, kind_table.language);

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
                        .with_generics(generics)
                        .with_flags(flags),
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
                if kind_table.language == SupportedLanguage::Go {
                    let symbol_kind = if node.kind() == "var_spec" {
                        SymbolKind::Variable
                    } else {
                        SymbolKind::Constant
                    };
                    let span = node_to_span(&node);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let mut spec_cursor = node.walk();
                    let name_field_id = kind_table.fields.name;
                    let emit = |name_node: Node<'_>, declarations: &mut Vec<ParsedDeclaration>| {
                        if name_node.kind() != "identifier" {
                            return;
                        }
                        let Some(name) = safe_utf8_text(&name_node, source).map(str::trim) else {
                            return;
                        };
                        if name.is_empty() {
                            return;
                        }
                        let qualified_name = match current_scope {
                            Some(scope) => format!("{scope}{delimiter}{name}"),
                            None => name.to_string(),
                        };
                        let visibility = go_visibility(name);
                        let flags = if symbol_kind == SymbolKind::Constant {
                            DeclarationFlags::CONST
                        } else {
                            DeclarationFlags::NONE
                        };
                        declarations.push(
                            ParsedDeclaration::new(
                                symbol_kind,
                                name,
                                qualified_name,
                                span,
                                visibility,
                                SmallVec::new(),
                                None,
                                docstring.clone(),
                            )
                            .with_flags(flags),
                        );
                    };
                    if let Some(fid) = name_field_id {
                        for name_node in node.children_by_field_id(fid, &mut spec_cursor) {
                            emit(name_node, &mut declarations);
                        }
                    } else {
                        for name_node in node.children_by_field_name("name", &mut spec_cursor) {
                            emit(name_node, &mut declarations);
                        }
                    }
                } else if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields)
                {
                    let qualified_name = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}"),
                        None => name.to_string(),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    let flags = detect_declaration_flags(&node, name, source, kind_table.language);

                    declarations.push(
                        ParsedDeclaration::new(
                            SymbolKind::Constant,
                            name,
                            qualified_name,
                            span,
                            visibility,
                            SmallVec::new(),
                            None,
                            docstring,
                        )
                        .with_flags(flags),
                    );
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
            KindTag::Namespace => {
                if let Some(name) = extract_name_fast(&node, tag, source, &kind_table.fields) {
                    let qualified_name: Arc<str> = match current_scope {
                        Some(scope) => format!("{scope}{delimiter}{name}").into(),
                        None => Arc::from(name),
                    };
                    let span = node_to_span(&node);
                    let visibility = adapter.extract_visibility(&node, source);
                    let docstring = adapter.extract_doc_comment(&node, source);
                    declarations.push(ParsedDeclaration::new(
                        SymbolKind::Module,
                        name,
                        &*qualified_name,
                        span,
                        visibility,
                        SmallVec::new(),
                        None,
                        docstring,
                    ));
                    scope_stack.push((depth, qualified_name));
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
                        let is_inline_exported = parent_kind == Some("export_statement");
                        let is_top_level = is_inline_exported || parent_kind == Some("program");
                        if is_var_decl && is_top_level {
                            if let Some(name_node) = node.child_by_field_name("name") {
                                if name_node.kind() == "identifier" {
                                    if let Ok(name) = name_node.utf8_text(source) {
                                        let name = name.trim();
                                        if !name.is_empty() {
                                            let is_exported = is_inline_exported
                                                || js_exported_idents.contains(name);
                                            let val_node = node.child_by_field_name("value");
                                            if let Some(val_node) = val_node.and_then(|v| {
                                                unwrap_react_component_fn(v, source, 0)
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
                } else if current_scope.is_none()
                    && matches!(
                        kind_table.language,
                        SupportedLanguage::TypeScript
                            | SupportedLanguage::Tsx
                            | SupportedLanguage::JavaScript
                    )
                    && node.kind() == "export_statement"
                {
                    let mut ec = node.walk();
                    let is_default = node.children(&mut ec).any(|c| c.kind() == "default");
                    if is_default {
                        let anon_fn = node
                            .child_by_field_name("value")
                            .and_then(|v| unwrap_react_component_fn(v, source, 0))
                            .or_else(|| {
                                node.child_by_field_name("declaration").filter(|d| {
                                    matches!(
                                        d.kind(),
                                        "function_declaration" | "generator_function_declaration"
                                    ) && d.child_by_field_name("name").is_none()
                                })
                            });
                        if let Some(fn_node) = anon_fn {
                            let is_async = fn_node.child(0).is_some_and(|c| c.kind() == "async");
                            let parameters = adapter.extract_parameters(&fn_node, source);
                            let return_type = adapter.extract_return_type(&fn_node, source);
                            let docstring = adapter.extract_doc_comment(&node, source);
                            declarations.push(
                                ParsedDeclaration::new(
                                    SymbolKind::Function,
                                    "default",
                                    "default",
                                    node_to_span(&fn_node),
                                    tarkik_core::Visibility::Public,
                                    parameters,
                                    return_type,
                                    docstring,
                                )
                                .with_async(is_async),
                            );
                        }
                    }
                } else if current_scope.is_none()
                    && kind_table.language == SupportedLanguage::Python
                    && node.kind() == "expression_statement"
                    && node.parent().is_some_and(|p| p.kind() == "module")
                {
                    let mut first_child = None;
                    for i in 0..node.named_child_count() {
                        if let Some(child) = node.named_child(i) {
                            if child.kind() == "assignment" {
                                first_child = Some(child);
                                break;
                            }
                        }
                    }
                    if let Some(first_child) = first_child {
                        let mut assign_opt = Some(first_child);
                        while let Some(assign) = assign_opt {
                            if assign.kind() != "assignment" {
                                break;
                            }
                            if let Some(left) = assign.child_by_field_name("left") {
                                if left.kind() == "identifier" {
                                    if let Some(name) = safe_utf8_text(&left, source).map(str::trim)
                                    {
                                        if !name.is_empty() {
                                            let symbol_kind = if is_python_constant_name(name) {
                                                SymbolKind::Constant
                                            } else {
                                                SymbolKind::Variable
                                            };
                                            let visibility = python_visibility(name);
                                            let docstring =
                                                adapter.extract_doc_comment(&node, source);
                                            declarations.push(ParsedDeclaration::new(
                                                symbol_kind,
                                                name,
                                                name,
                                                node_to_span(&left),
                                                visibility,
                                                SmallVec::new(),
                                                None,
                                                docstring,
                                            ));
                                        }
                                    }
                                }
                            }
                            assign_opt = assign
                                .child_by_field_name("right")
                                .filter(|r| r.kind() == "assignment");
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

/// Collects identifier names exported by separate top-level JS/TS statements:
/// `export default config;` and `export { apiClient, foo as bar };` (local exports only).
fn collect_js_exported_idents<'a>(
    root: &Node<'a>,
    source: &'a [u8],
) -> std::collections::HashSet<&'a str> {
    let mut exported = std::collections::HashSet::new();
    let mut cursor = root.walk();
    for child in root.named_children(&mut cursor) {
        if child.kind() != "export_statement" {
            continue;
        }
        // Skip re-exports (`export { a } from './b'`).
        if child.child_by_field_name("source").is_some() {
            continue;
        }
        // `export default ident;`
        if let Some(value) = child.child_by_field_name("value") {
            if value.kind() == "identifier" {
                if let Some(name) = safe_utf8_text(&value, source) {
                    let trimmed = name.trim();
                    if !trimmed.is_empty() {
                        exported.insert(trimmed);
                    }
                }
            }
        }
        // `export { ident, other as alias };`
        let mut ec = child.walk();
        for ch in child.named_children(&mut ec) {
            if ch.kind() == "export_clause" {
                let mut sc = ch.walk();
                for spec in ch.named_children(&mut sc) {
                    if spec.kind() == "export_specifier" {
                        if let Some(name_node) = spec.child_by_field_name("name") {
                            if let Some(name) = safe_utf8_text(&name_node, source) {
                                let trimmed = name.trim();
                                if !trimmed.is_empty() && trimmed != "default" {
                                    exported.insert(trimmed);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    exported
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

#[inline]
fn go_visibility(name: &str) -> tarkik_core::Visibility {
    if name.chars().next().is_some_and(char::is_uppercase) {
        tarkik_core::Visibility::Public
    } else {
        tarkik_core::Visibility::Private
    }
}

#[inline]
fn python_visibility(name: &str) -> tarkik_core::Visibility {
    if name.starts_with("__") && !name.ends_with("__") {
        tarkik_core::Visibility::Private
    } else if name.starts_with('_') && !name.starts_with("__") {
        tarkik_core::Visibility::Restricted
    } else {
        tarkik_core::Visibility::Public
    }
}

#[inline]
fn is_python_constant_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 2
        && bytes
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
        && bytes.iter().any(|b| b.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tarkik_core::{SymbolKind, Visibility};
    use tarkik_language::{LanguageRegistry, SupportedLanguage};

    use crate::{DeclarationFlags, TarkikParser};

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

    #[test]
    fn test_go_var_and_const_specs() {
        let source = r#"
package cfg

const SingleConst = 1
const lowerConst = 2
var ServerTimeout = 30
var defaultPort = 8080

const (
    GroupedA = "a"
    groupedB = "b"
    MultiX, multiY = 10, 20
)

var (
    VarOne = 100
    varTwo = 200
    varA, VarB = "x", "y"
)
"#;
        let Some(decls) = parse_decls(SupportedLanguage::Go, source) else {
            return;
        };

        let expected: &[(&str, SymbolKind, Visibility)] = &[
            ("SingleConst", SymbolKind::Constant, Visibility::Public),
            ("lowerConst", SymbolKind::Constant, Visibility::Private),
            ("ServerTimeout", SymbolKind::Variable, Visibility::Public),
            ("defaultPort", SymbolKind::Variable, Visibility::Private),
            ("GroupedA", SymbolKind::Constant, Visibility::Public),
            ("groupedB", SymbolKind::Constant, Visibility::Private),
            ("MultiX", SymbolKind::Constant, Visibility::Public),
            ("multiY", SymbolKind::Constant, Visibility::Private),
            ("VarOne", SymbolKind::Variable, Visibility::Public),
            ("varTwo", SymbolKind::Variable, Visibility::Private),
            ("varA", SymbolKind::Variable, Visibility::Private),
            ("VarB", SymbolKind::Variable, Visibility::Public),
        ];

        assert_eq!(
            decls.len(),
            expected.len(),
            "unexpected Go declarations (possible missing or duplicate symbols): {decls:?}"
        );

        for &(name, kind, vis) in expected {
            let matches: Vec<_> = decls.iter().filter(|d| d.name == name).collect();
            assert_eq!(
                matches.len(),
                1,
                "expected exactly 1 declaration for Go '{name}', got {}: {:?}",
                matches.len(),
                matches
            );
            assert_eq!(matches[0].kind, kind, "wrong kind for Go '{name}'");
            assert_eq!(
                matches[0].visibility, vis,
                "wrong visibility for Go '{name}'"
            );
        }
    }

    #[test]
    fn test_python_top_level_assignments() {
        let source = r#"
__all__ = ["MAX_CONNECTIONS"]

MAX_CONNECTIONS = 100
_SECRET = "x"
__PRIVATE_KEY = "k"
internal_timeout = 30
A = B = 10

def compute():
    x = 10
    LOCAL_CONST = 99
    return x + LOCAL_CONST

class Service:
    def run(self):
        y = 20
        return y
"#;
        let Some(decls) = parse_decls(SupportedLanguage::Python, source) else {
            return;
        };

        let find_all = |name: &str| decls.iter().filter(|d| d.name == name).collect::<Vec<_>>();

        let max_conn = find_all("MAX_CONNECTIONS");
        assert_eq!(max_conn.len(), 1);
        assert_eq!(max_conn[0].kind, SymbolKind::Constant);
        assert_eq!(max_conn[0].visibility, Visibility::Public);

        let secret = find_all("_SECRET");
        assert_eq!(secret.len(), 1);
        assert_eq!(secret[0].kind, SymbolKind::Constant);
        assert_eq!(secret[0].visibility, Visibility::Restricted);

        let priv_key = find_all("__PRIVATE_KEY");
        assert_eq!(priv_key.len(), 1);
        assert_eq!(priv_key[0].kind, SymbolKind::Constant);
        assert_eq!(priv_key[0].visibility, Visibility::Private);

        let timeout = find_all("internal_timeout");
        assert_eq!(timeout.len(), 1);
        assert_eq!(timeout[0].kind, SymbolKind::Variable);
        assert_eq!(timeout[0].visibility, Visibility::Public);

        let a = find_all("A");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].kind, SymbolKind::Variable);
        assert_eq!(a[0].visibility, Visibility::Public);

        let b = find_all("B");
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].kind, SymbolKind::Variable);
        assert_eq!(b[0].visibility, Visibility::Public);

        let dunder_all = find_all("__all__");
        assert_eq!(dunder_all.len(), 1);
        assert_eq!(dunder_all[0].kind, SymbolKind::Variable);
        assert_eq!(dunder_all[0].visibility, Visibility::Public);

        assert!(
            find_all("x").is_empty(),
            "function-local x must not be indexed as module symbol"
        );
        assert!(
            find_all("LOCAL_CONST").is_empty(),
            "function-local LOCAL_CONST must not be indexed as module constant"
        );
        assert!(
            find_all("y").is_empty(),
            "method-local y must not be indexed as module symbol"
        );
    }

    #[test]
    fn test_js_default_and_named_separate_exports() {
        let source = r#"
const BASE_URL = "https://api.example.com";
const INTERNAL_FLAG = true;
const config = {
    API: {
        BASE_URL,
        DOWNLOAD_URL: "https://cdn.example.com",
    },
};
const apiClient = createClient(config);
const useData = () => apiClient.get("/data");

export { apiClient };
export default config;
"#;
        let Some(decls) = parse_decls(SupportedLanguage::JavaScript, source) else {
            return;
        };
        let find = |name: &str| decls.iter().find(|d| d.name == name);

        let config = find("config").expect("default-exported config must be indexed");
        assert_eq!(config.kind, SymbolKind::Constant);
        assert_eq!(config.visibility, tarkik_core::Visibility::Public);

        let api_client = find("apiClient").expect("named-exported apiClient must be indexed");
        assert_eq!(api_client.kind, SymbolKind::Constant);
        assert_eq!(api_client.visibility, tarkik_core::Visibility::Public);

        let use_data = find("useData").expect("useData arrow fn should still be indexed");
        assert_eq!(use_data.kind, SymbolKind::Function);
        assert_eq!(use_data.visibility, tarkik_core::Visibility::Private);

        assert!(
            find("BASE_URL").is_none(),
            "non-exported BASE_URL must remain unindexed"
        );
        assert!(
            find("INTERNAL_FLAG").is_none(),
            "non-exported INTERNAL_FLAG must remain unindexed"
        );
    }

    #[test]
    fn test_issue12_css_comma_keyframes_has_zero_syntax_errors() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);
        let css = "@keyframes blink {\n  0%,\n  100% {\n    opacity: 0.2;\n  }\n  50% {\n    opacity: 1;\n  }\n}\n";
        let parsed = pool
            .parse_source(SupportedLanguage::Css, css)
            .expect("parse css");
        assert!(
            parsed.syntax_errors.is_empty(),
            "expected 0 errors for comma-separated @keyframes, got: {:?}",
            parsed.syntax_errors
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_issue12_jsx_bare_ampersand_filtered_and_real_typo_kept() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);
        for jsx in [
            r#"export function Demo() { return <input pattern="^(?=.*[@$!%*?&#]).+$" />; }"#,
            r#"export function Demo() { return <input pattern="^(?=.*[a-z])(?=.*[A-Z])(?=.*\d)(?=.*[@$!%*?&#])[A-Za-z\d@$!%*?&#]{6,12}$" />; }"#,
            r#"export function Demo() { return <h2 className="text-lg">Step 4: Review & Confirm</h2>; }"#,
            r#"export function Demo() { return <span>Message & Email</span>; }"#,
        ] {
            let parsed = pool
                .parse_source(SupportedLanguage::JavaScript, jsx)
                .expect("parse jsx");
            assert!(
                parsed.syntax_errors.is_empty(),
                "expected 0 errors for `{jsx}`, got: {:?}",
                parsed.syntax_errors
            );
        }

        // Real typo in unimported JS MUST still be reported.
        let bad_js = "export function f() { try { return 1; } finaly { return 2; } }";
        let parsed = pool
            .parse_source(SupportedLanguage::JavaScript, bad_js)
            .expect("parse bad js");
        assert!(
            !parsed.syntax_errors.is_empty(),
            "real typo `}} finaly {{` MUST still be reported as a syntax error"
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_react_hoc_memo_and_forward_ref_component_indexing() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);
        let jsx = r#"
const Card = memo((props) => <div>{props.title}</div>);
export const Modal = React.forwardRef(function ModalInner(props, ref) {
    return <div ref={ref}>{props.children}</div>;
});
export const Panel = memo(forwardRef((props, ref) => <section ref={ref} />));
const notHoc = createThing(() => 1);
"#;
        let parsed = pool
            .parse_source(SupportedLanguage::JavaScript, jsx)
            .expect("parse jsx");
        let find = |name: &str| parsed.declarations.iter().find(|d| d.name == name);

        let card = find("Card").expect("memo-wrapped Card must be indexed");
        assert_eq!(card.kind, SymbolKind::Function);
        assert_eq!(card.visibility, tarkik_core::Visibility::Private);

        let modal = find("Modal").expect("React.forwardRef-wrapped Modal must be indexed");
        assert_eq!(modal.kind, SymbolKind::Function);
        assert_eq!(modal.visibility, tarkik_core::Visibility::Public);

        let panel = find("Panel").expect("memo(forwardRef(...)) Panel must be indexed");
        assert_eq!(panel.kind, SymbolKind::Function);
        assert_eq!(panel.visibility, tarkik_core::Visibility::Public);

        assert!(
            find("notHoc").is_none(),
            "non-HOC call must not be misclassified as a function symbol"
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_anonymous_export_default_function_and_arrow_indexed() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);

        let arrow = pool
            .parse_source(
                SupportedLanguage::Tsx,
                "export default (props: { title: string }) => <h1>{props.title}</h1>;",
            )
            .expect("parse arrow default");
        let d1 = arrow
            .declarations
            .iter()
            .find(|d| d.name == "default")
            .expect("anonymous export default arrow must be indexed as default");
        assert_eq!(d1.kind, SymbolKind::Function);
        assert_eq!(d1.visibility, tarkik_core::Visibility::Public);

        let fn_decl = pool
            .parse_source(
                SupportedLanguage::JavaScript,
                "export default async function (x) { return x + 1; }",
            )
            .expect("parse fn default");
        let d2 = fn_decl
            .declarations
            .iter()
            .find(|d| d.name == "default")
            .expect("anonymous export default function must be indexed as default");
        assert_eq!(d2.kind, SymbolKind::Function);
        assert_eq!(d2.visibility, tarkik_core::Visibility::Public);
        assert!(d2.is_async);
    }

    #[test]
    fn test_declaration_flags_populated_for_rust_and_python() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);

        let rs = pool
            .parse_source(
                SupportedLanguage::Rust,
                "pub const MAX: usize = 10;\npub static COUNT: usize = 0;\n",
            )
            .expect("parse rust");
        let max_d = rs
            .declarations
            .iter()
            .find(|d| d.name == "MAX")
            .expect("MAX");
        assert!(max_d.flags.contains(DeclarationFlags::CONST));
        let cnt_d = rs
            .declarations
            .iter()
            .find(|d| d.name == "COUNT")
            .expect("COUNT");
        assert!(cnt_d.flags.contains(DeclarationFlags::STATIC));

        let py = pool
            .parse_source(
                SupportedLanguage::Python,
                "class Box:\n    def __init__(self):\n        pass\n    def __del__(self):\n        pass\n",
            )
            .expect("parse python");
        let init = py
            .declarations
            .iter()
            .find(|d| d.name == "__init__")
            .expect("__init__");
        assert!(init.flags.contains(DeclarationFlags::CONSTRUCTOR));
        let del = py
            .declarations
            .iter()
            .find(|d| d.name == "__del__")
            .expect("__del__");
        assert!(del.flags.contains(DeclarationFlags::DESTRUCTOR));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_declaration_flags_populated_for_ts_js_and_go() {
        let reg = Arc::new(tarkik_language::LanguageRegistry::new());
        let pool = crate::ParserPool::new(reg);

        let ts = pool
            .parse_source(
                SupportedLanguage::TypeScript,
                r#"
abstract class Base {
    abstract run(): void;
}
class Child extends Base {
    constructor() { super(); }
    static create(): Child { return new Child(); }
    override run(): void {}
}
export function* gen() { yield 1; }
"#,
            )
            .expect("parse ts");
        let find = |n: &str| {
            ts.declarations
                .iter()
                .find(|d| d.name == n)
                .unwrap_or_else(|| panic!("missing decl '{n}': {:?}", ts.declarations))
        };
        assert!(find("Base").flags.contains(DeclarationFlags::ABSTRACT));
        assert!(find("constructor")
            .flags
            .contains(DeclarationFlags::CONSTRUCTOR));
        assert!(find("create").flags.contains(DeclarationFlags::STATIC));
        let child_run = ts
            .declarations
            .iter()
            .find(|d| d.qualified_name == "Child.run")
            .unwrap_or_else(|| panic!("missing Child.run: {:?}", ts.declarations));
        assert!(child_run.flags.contains(DeclarationFlags::OVERRIDE));
        let base_run = ts
            .declarations
            .iter()
            .find(|d| d.qualified_name == "Base.run")
            .unwrap_or_else(|| panic!("missing Base.run: {:?}", ts.declarations));
        assert!(base_run.flags.contains(DeclarationFlags::ABSTRACT));
        assert!(find("gen").flags.contains(DeclarationFlags::GENERATOR));

        let go = pool
            .parse_source(SupportedLanguage::Go, "package demo\nconst Limit = 5\n")
            .expect("parse go");
        let limit = go
            .declarations
            .iter()
            .find(|d| d.name == "Limit")
            .expect("Limit");
        assert!(limit.flags.contains(DeclarationFlags::CONST));
    }
}
