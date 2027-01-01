//! Lightweight OOP & type-relationship extractor across Rust, Python, JS, TS, TSX, and Go.
//!
//! Extracts typed structural relationships directly from Tree-sitter ASTs without any
//! external compiler or runtime dependency:
//! - Rust: `impl Trait for Type` → [`OopRelationKind::Implements`]
//! - Python: `class Sub(Base, Mixin):` → [`OopRelationKind::Extends`]
//! - JS/TS/TSX: `class Sub extends Base implements IFace`, `interface A extends B`
//! - Go: embedded struct fields (`type Service struct { Base; *Client }`) → [`OopRelationKind::Embeds`]

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use tarkik_core::{Confidence, RelationshipKind};
use tarkik_language::SupportedLanguage;
use tree_sitter::Node;

/// Kind of object-oriented or trait/embedding relationship between two types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OopRelationKind {
    /// Class or interface inheritance (`extends`, Python subclassing).
    Extends,
    /// Trait or interface implementation (`impl Trait for Type`, TS `implements`).
    Implements,
    /// Struct embedding / composition (`Go` anonymous struct field).
    Embeds,
}

impl OopRelationKind {
    /// Maps an OOP relationship kind to the canonical graph [`RelationshipKind`].
    pub const fn to_relationship_kind(self) -> RelationshipKind {
        match self {
            Self::Extends => RelationshipKind::Inherits,
            Self::Implements => RelationshipKind::Implements,
            Self::Embeds => RelationshipKind::DependsOn,
        }
    }
}

/// A single extracted type relationship record.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct OopRelation {
    /// Derived/implementing/enclosing type name.
    pub source_type: String,
    /// Base/trait/interface/embedded type name.
    pub target_type: String,
    /// Relationship classification.
    pub kind: OopRelationKind,
    /// 1-based source line number.
    pub line: usize,
    /// Principle 5 confidence level.
    pub confidence: Confidence,
    /// Whether the implementing receiver is a pointer (`*T`), used for Go interface satisfaction.
    #[serde(default)]
    pub receiver_is_pointer: bool,
}

/// Declared method set and source location for a Go interface.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoInterfaceMethods {
    /// Method names required to satisfy this interface.
    pub methods: BTreeSet<String>,
    /// 1-based declaration line of the interface.
    pub declaration_line: usize,
}

/// Value- and pointer-receiver method sets for a Go named type.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GoTypeMethodSet {
    /// Methods declared with a value receiver (`func (t T) M()`).
    pub value_receiver_methods: BTreeSet<String>,
    /// Methods declared with a pointer receiver (`func (t *T) M()`).
    pub pointer_receiver_methods: BTreeSet<String>,
    /// 1-based declaration line of the type.
    pub declaration_line: usize,
}

/// Infers implicit Go interface satisfaction relationships from extracted method sets.
///
/// Enforces strict Go method-set semantics:
/// - Empty interfaces (`iface.methods.is_empty()`) are excluded.
/// - Value receiver `T` only uses `value_receiver_methods`; if satisfied, emits
///   `receiver_is_pointer: false`.
/// - Pointer receiver `*T` uses the union of `value_receiver_methods` and
///   `pointer_receiver_methods`; if only `*T` satisfies, emits `receiver_is_pointer: true`.
/// - Always emits [`Confidence::Inferred`] and preserves the real 1-based `declaration_line`.
pub fn infer_go_implicit_interfaces(
    interfaces: &BTreeMap<String, GoInterfaceMethods>,
    type_methods: &BTreeMap<String, GoTypeMethodSet>,
) -> Vec<OopRelation> {
    let mut inferred = Vec::new();
    for (iface_name, iface) in interfaces {
        if iface.methods.is_empty() {
            continue;
        }
        for (type_name, method_set) in type_methods {
            if type_name == iface_name {
                continue;
            }
            let value_satisfies = iface.methods.is_subset(&method_set.value_receiver_methods);
            if value_satisfies {
                inferred.push(OopRelation {
                    source_type: type_name.clone(),
                    target_type: iface_name.clone(),
                    kind: OopRelationKind::Implements,
                    line: method_set.declaration_line,
                    confidence: Confidence::Inferred,
                    receiver_is_pointer: false,
                });
                continue;
            }
            let pointer_satisfies = iface.methods.iter().all(|m| {
                method_set.value_receiver_methods.contains(m)
                    || method_set.pointer_receiver_methods.contains(m)
            });
            if pointer_satisfies {
                inferred.push(OopRelation {
                    source_type: type_name.clone(),
                    target_type: iface_name.clone(),
                    kind: OopRelationKind::Implements,
                    line: method_set.declaration_line,
                    confidence: Confidence::Inferred,
                    receiver_is_pointer: true,
                });
            }
        }
    }
    inferred
}

#[inline]
fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("").trim()
}

#[inline(never)]
fn strip_generics_and_ptr(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('*').trim_start_matches('&');
    let no_gen = trimmed
        .split_once('<')
        .map_or(trimmed, |(left, _)| left)
        .split_once('[')
        .map_or(trimmed, |(left, _)| left);
    no_gen.trim().to_string()
}

#[derive(Default)]
struct GoInterfaceEntry {
    name: String,
    methods: Vec<String>,
}

#[derive(Default)]
struct GoTypeMethodEntry {
    name: String,
    value_methods: Vec<String>,
    pointer_methods: Vec<String>,
    declaration_line: usize,
}

fn push_unique(vec: &mut Vec<String>, name: &str) {
    if !vec.iter().any(|existing| existing == name) {
        vec.push(name.to_string());
    }
}

fn find_or_push_interface<'a>(
    interfaces: &'a mut Vec<GoInterfaceEntry>,
    name: &str,
) -> &'a mut GoInterfaceEntry {
    if let Some(pos) = interfaces.iter().position(|e| e.name == name) {
        return &mut interfaces[pos];
    }
    let pos = interfaces.len();
    interfaces.push(GoInterfaceEntry {
        name: name.to_string(),
        methods: Vec::new(),
    });
    &mut interfaces[pos]
}

fn find_or_push_type_methods<'a>(
    type_methods: &'a mut Vec<GoTypeMethodEntry>,
    name: &str,
) -> &'a mut GoTypeMethodEntry {
    if let Some(pos) = type_methods.iter().position(|e| e.name == name) {
        return &mut type_methods[pos];
    }
    let pos = type_methods.len();
    type_methods.push(GoTypeMethodEntry {
        name: name.to_string(),
        value_methods: Vec::new(),
        pointer_methods: Vec::new(),
        declaration_line: 0,
    });
    &mut type_methods[pos]
}

#[inline(never)]
fn push_oop_rel(
    out: &mut Vec<OopRelation>,
    source_type: &str,
    target_type: &str,
    kind: OopRelationKind,
    line: usize,
    confidence: Confidence,
    receiver_is_pointer: bool,
) {
    out.push(OopRelation {
        source_type: source_type.to_string(),
        target_type: target_type.to_string(),
        kind,
        line,
        confidence,
        receiver_is_pointer,
    });
}

#[inline(never)]
fn infer_go_implicit_interfaces_from_entries(
    interfaces: &[GoInterfaceEntry],
    type_methods: &[GoTypeMethodEntry],
    out: &mut Vec<OopRelation>,
) {
    for iface in interfaces {
        if iface.methods.is_empty() {
            continue;
        }
        for method_set in type_methods {
            if method_set.name == iface.name {
                continue;
            }
            let value_satisfies = iface
                .methods
                .iter()
                .all(|m| method_set.value_methods.iter().any(|vm| vm == m));
            let receiver_is_pointer = if value_satisfies {
                false
            } else if iface.methods.iter().all(|m| {
                method_set.value_methods.iter().any(|vm| vm == m)
                    || method_set.pointer_methods.iter().any(|pm| pm == m)
            }) {
                true
            } else {
                continue;
            };
            let already_present = out.iter().any(|r| {
                r.source_type == method_set.name
                    && r.target_type == iface.name
                    && r.kind == OopRelationKind::Implements
            });
            if !already_present {
                push_oop_rel(
                    out,
                    &method_set.name,
                    &iface.name,
                    OopRelationKind::Implements,
                    method_set.declaration_line,
                    Confidence::Inferred,
                    receiver_is_pointer,
                );
            }
        }
    }
}

/// Extracts typed OOP relationships from a parsed AST root node.
#[inline(never)]
pub fn extract_oop_relations(
    lang: SupportedLanguage,
    root: Node<'_>,
    source: &[u8],
) -> Vec<OopRelation> {
    if matches!(lang, SupportedLanguage::Css | SupportedLanguage::Html) {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut go_interfaces: Vec<GoInterfaceEntry> = Vec::new();
    let mut go_type_methods: Vec<GoTypeMethodEntry> = Vec::new();
    let mut cursor = root.walk();
    let mut descend = true;
    loop {
        if descend {
            let node = cursor.node();
            let kind = node.kind();
            let line = node.start_position().row + 1;

            match lang {
                SupportedLanguage::Rust if kind == "impl_item" => {
                    if let (Some(trait_node), Some(type_node)) = (
                        node.child_by_field_name("trait"),
                        node.child_by_field_name("type"),
                    ) {
                        let src = strip_generics_and_ptr(node_text(type_node, source));
                        let tgt = strip_generics_and_ptr(node_text(trait_node, source));
                        if !src.is_empty() && !tgt.is_empty() {
                            push_oop_rel(
                                &mut out,
                                &src,
                                &tgt,
                                OopRelationKind::Implements,
                                line,
                                Confidence::Confirmed,
                                false,
                            );
                        }
                    }
                }
                SupportedLanguage::Python if kind == "class_definition" => {
                    if let Some(name_node) = node.child_by_field_name("name") {
                        let src = node_text(name_node, source);
                        if !src.is_empty() {
                            if let Some(superclasses) = node.child_by_field_name("superclasses") {
                                let mut sc_cursor = superclasses.walk();
                                for arg in superclasses.named_children(&mut sc_cursor) {
                                    if arg.kind() == "keyword_argument" {
                                        continue;
                                    }
                                    let tgt = strip_generics_and_ptr(node_text(arg, source));
                                    if !tgt.is_empty() {
                                        push_oop_rel(
                                            &mut out,
                                            src,
                                            &tgt,
                                            OopRelationKind::Extends,
                                            line,
                                            Confidence::Confirmed,
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                SupportedLanguage::JavaScript
                | SupportedLanguage::TypeScript
                | SupportedLanguage::Tsx
                    if matches!(kind, "class_declaration" | "abstract_class_declaration") =>
                {
                    if let Some(name_node) = node.child_by_field_name("name") {
                        let src = node_text(name_node, source);
                        let mut c_cursor = node.walk();
                        for child in node.named_children(&mut c_cursor) {
                            if child.kind() == "class_heritage" {
                                collect_ts_heritage(src, child, source, line, &mut out);
                            }
                        }
                    }
                }
                SupportedLanguage::TypeScript | SupportedLanguage::Tsx
                    if kind == "interface_declaration" =>
                {
                    if let Some(name_node) = node.child_by_field_name("name") {
                        let src = node_text(name_node, source);
                        if !src.is_empty() {
                            let mut c_cursor = node.walk();
                            for child in node.named_children(&mut c_cursor) {
                                if child.kind() == "extends_type_clause" {
                                    let mut e_cursor = child.walk();
                                    for t in child.named_children(&mut e_cursor) {
                                        let tgt = strip_generics_and_ptr(node_text(t, source));
                                        if !tgt.is_empty() {
                                            push_oop_rel(
                                                &mut out,
                                                src,
                                                &tgt,
                                                OopRelationKind::Extends,
                                                line,
                                                Confidence::Confirmed,
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                SupportedLanguage::Go if kind == "type_spec" => {
                    if let (Some(name_node), Some(type_node)) = (
                        node.child_by_field_name("name"),
                        node.child_by_field_name("type"),
                    ) {
                        let src = node_text(name_node, source);
                        if !src.is_empty() {
                            if type_node.kind() == "struct_type" {
                                let entry = find_or_push_type_methods(&mut go_type_methods, src);
                                entry.declaration_line = line;
                                collect_go_embedded_fields(src, type_node, source, &mut out);
                            } else if type_node.kind() == "interface_type" {
                                let entry = find_or_push_interface(&mut go_interfaces, src);
                                collect_go_interface_methods(type_node, source, &mut entry.methods);
                            }
                        }
                    }
                }
                SupportedLanguage::Go if kind == "method_declaration" => {
                    collect_go_method_receiver(node, source, line, &mut go_type_methods);
                }
                _ => {}
            }

            if cursor.goto_first_child() {
                continue;
            }
        }

        if cursor.goto_next_sibling() {
            descend = true;
        } else if cursor.goto_parent() {
            descend = false;
        } else {
            break;
        }
    }

    if lang == SupportedLanguage::Go {
        infer_go_implicit_interfaces_from_entries(&go_interfaces, &go_type_methods, &mut out);
    }

    out
}

#[inline(never)]
fn collect_ts_heritage(
    source_type: &str,
    heritage: Node<'_>,
    source: &[u8],
    line: usize,
    out: &mut Vec<OopRelation>,
) {
    for i in 0..heritage.named_child_count() {
        let Some(clause) = heritage.named_child(i) else {
            continue;
        };
        match clause.kind() {
            "extends_clause" => {
                for j in 0..clause.named_child_count() {
                    if let Some(t) = clause.named_child(j) {
                        if t.kind() == "type_arguments" {
                            continue;
                        }
                        let tgt = strip_generics_and_ptr(node_text(t, source));
                        if !tgt.is_empty() {
                            out.push(OopRelation {
                                source_type: source_type.to_string(),
                                target_type: tgt,
                                kind: OopRelationKind::Extends,
                                line,
                                confidence: Confidence::Confirmed,
                                receiver_is_pointer: false,
                            });
                        }
                    }
                }
            }
            "implements_clause" => {
                for j in 0..clause.named_child_count() {
                    if let Some(t) = clause.named_child(j) {
                        let tgt = strip_generics_and_ptr(node_text(t, source));
                        if !tgt.is_empty() {
                            out.push(OopRelation {
                                source_type: source_type.to_string(),
                                target_type: tgt,
                                kind: OopRelationKind::Implements,
                                line,
                                confidence: Confidence::Confirmed,
                                receiver_is_pointer: false,
                            });
                        }
                    }
                }
            }
            // tree-sitter-javascript puts the base class identifier/expression directly under `class_heritage`.
            "identifier" | "member_expression" => {
                let tgt = strip_generics_and_ptr(node_text(clause, source));
                if !tgt.is_empty() {
                    out.push(OopRelation {
                        source_type: source_type.to_string(),
                        target_type: tgt,
                        kind: OopRelationKind::Extends,
                        line,
                        confidence: Confidence::Confirmed,
                        receiver_is_pointer: false,
                    });
                }
            }
            _ => {}
        }
    }
}

#[inline(never)]
fn collect_go_embedded_fields(
    source_type: &str,
    struct_node: Node<'_>,
    source: &[u8],
    out: &mut Vec<OopRelation>,
) {
    for i in 0..struct_node.named_child_count() {
        let Some(field_list) = struct_node.named_child(i) else {
            continue;
        };
        if field_list.kind() != "field_declaration_list" {
            continue;
        }
        for j in 0..field_list.named_child_count() {
            let Some(field) = field_list.named_child(j) else {
                continue;
            };
            if field.kind() == "field_declaration" && field.child_by_field_name("name").is_none() {
                if let Some(type_node) = field.child_by_field_name("type") {
                    let tgt = strip_generics_and_ptr(node_text(type_node, source));
                    if !tgt.is_empty() {
                        out.push(OopRelation {
                            source_type: source_type.to_string(),
                            target_type: tgt,
                            kind: OopRelationKind::Embeds,
                            line: field.start_position().row + 1,
                            confidence: Confidence::Confirmed,
                            receiver_is_pointer: false,
                        });
                    }
                }
            }
        }
    }
}

#[inline(never)]
fn collect_go_interface_methods(
    interface_node: Node<'_>,
    source: &[u8],
    methods: &mut Vec<String>,
) {
    for i in 0..interface_node.named_child_count() {
        let Some(child) = interface_node.named_child(i) else {
            continue;
        };
        if matches!(child.kind(), "method_elem" | "method_spec") {
            if let Some(name_node) = child.child_by_field_name("name") {
                let method_name = node_text(name_node, source);
                if !method_name.is_empty() {
                    push_unique(methods, method_name);
                }
            }
        }
    }
}

#[inline(never)]
fn collect_go_method_receiver(
    method_node: Node<'_>,
    source: &[u8],
    line: usize,
    type_methods: &mut Vec<GoTypeMethodEntry>,
) {
    let (Some(name_node), Some(receiver_node)) = (
        method_node.child_by_field_name("name"),
        method_node.child_by_field_name("receiver"),
    ) else {
        return;
    };
    let method_name = node_text(name_node, source);
    if method_name.is_empty() {
        return;
    }
    let Some(param) = receiver_node.named_child(0) else {
        return;
    };
    let Some(type_node) = param.child_by_field_name("type") else {
        return;
    };
    let is_pointer = type_node.kind() == "pointer_type";
    let recv_type = strip_generics_and_ptr(node_text(type_node, source));
    if recv_type.is_empty() {
        return;
    }
    let entry = find_or_push_type_methods(type_methods, &recv_type);
    if entry.declaration_line == 0 {
        entry.declaration_line = line;
    }
    if is_pointer {
        push_unique(&mut entry.pointer_methods, method_name);
    } else {
        push_unique(&mut entry.value_methods, method_name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tarkik_language::LanguageRegistry;
    use tarkik_parser::ParserPool;

    fn extract(lang: SupportedLanguage, src: &str) -> Vec<OopRelation> {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);
        let parsed = pool.parse_source(lang, src).expect("parse");
        extract_oop_relations(lang, parsed.tree.root_node(), src.as_bytes())
    }

    #[test]
    fn test_rust_trait_impl_and_python_multiple_inheritance() {
        let rs = extract(
            SupportedLanguage::Rust,
            r#"
trait Handler {}
struct Service;
impl Handler for Service {}
impl Service { fn new() -> Self { Self } }
"#,
        );
        assert_eq!(rs.len(), 1);
        assert_eq!(rs[0].source_type, "Service");
        assert_eq!(rs[0].target_type, "Handler");
        assert_eq!(rs[0].kind, OopRelationKind::Implements);

        let py = extract(
            SupportedLanguage::Python,
            r#"
class Base: pass
class Mixin: pass
class Child(Base, Mixin, metaclass=type): pass
class Standalone: pass
"#,
        );
        assert_eq!(py.len(), 2);
        assert!(py
            .iter()
            .any(|r| r.source_type == "Child" && r.target_type == "Base"));
        assert!(py
            .iter()
            .any(|r| r.source_type == "Child" && r.target_type == "Mixin"));
        assert!(py.iter().all(|r| r.kind == OopRelationKind::Extends));
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_js_ts_tsx_heritage_and_go_struct_embedding() {
        let js = extract(
            SupportedLanguage::JavaScript,
            "class Child extends Base {}\nclass Plain {}",
        );
        assert_eq!(js.len(), 1);
        assert_eq!(
            (
                js[0].source_type.as_str(),
                js[0].target_type.as_str(),
                js[0].kind
            ),
            ("Child", "Base", OopRelationKind::Extends)
        );

        let ts = extract(
            SupportedLanguage::TypeScript,
            r#"
interface Loggable {}
interface NamedLoggable extends Loggable {}
class Service extends BaseService implements Loggable, Runnable {}
"#,
        );
        assert!(ts.iter().any(|r| r.source_type == "NamedLoggable"
            && r.target_type == "Loggable"
            && r.kind == OopRelationKind::Extends));
        assert!(ts.iter().any(|r| r.source_type == "Service"
            && r.target_type == "BaseService"
            && r.kind == OopRelationKind::Extends));
        assert!(ts.iter().any(|r| r.source_type == "Service"
            && r.target_type == "Loggable"
            && r.kind == OopRelationKind::Implements));
        assert!(ts.iter().any(|r| r.source_type == "Service"
            && r.target_type == "Runnable"
            && r.kind == OopRelationKind::Implements));

        let go = extract(
            SupportedLanguage::Go,
            r#"
package svc
type Server struct {
    BaseLogger
    *Client
    Port int
}
"#,
        );
        assert_eq!(go.len(), 2);
        assert!(go.iter().any(|r| r.source_type == "Server"
            && r.target_type == "BaseLogger"
            && r.kind == OopRelationKind::Embeds));
        assert!(go.iter().any(|r| r.source_type == "Server"
            && r.target_type == "Client"
            && r.kind == OopRelationKind::Embeds));
    }

    #[test]
    fn test_infer_go_implicit_interfaces_method_set_semantics() {
        let mut interfaces = BTreeMap::new();
        interfaces.insert(
            "Reader".to_string(),
            GoInterfaceMethods {
                methods: BTreeSet::from(["Read".to_string()]),
                declaration_line: 3,
            },
        );
        interfaces.insert(
            "ReadCloser".to_string(),
            GoInterfaceMethods {
                methods: BTreeSet::from(["Read".to_string(), "Close".to_string()]),
                declaration_line: 7,
            },
        );
        interfaces.insert(
            "Any".to_string(),
            GoInterfaceMethods {
                methods: BTreeSet::new(),
                declaration_line: 11,
            },
        );

        let mut type_methods = BTreeMap::new();
        // Value receiver satisfies Reader (and NOT ReadCloser).
        type_methods.insert(
            "ValReader".to_string(),
            GoTypeMethodSet {
                value_receiver_methods: BTreeSet::from(["Read".to_string()]),
                pointer_receiver_methods: BTreeSet::new(),
                declaration_line: 15,
            },
        );
        // Pointer-only receiver satisfies Reader only for *PtrReader, not value receiver.
        type_methods.insert(
            "PtrReader".to_string(),
            GoTypeMethodSet {
                value_receiver_methods: BTreeSet::new(),
                pointer_receiver_methods: BTreeSet::from(["Read".to_string()]),
                declaration_line: 22,
            },
        );
        // Mixed value + pointer receiver satisfies Reader by value and ReadCloser by pointer.
        type_methods.insert(
            "MixedConn".to_string(),
            GoTypeMethodSet {
                value_receiver_methods: BTreeSet::from(["Read".to_string()]),
                pointer_receiver_methods: BTreeSet::from(["Close".to_string()]),
                declaration_line: 30,
            },
        );
        // Partial implementation does NOT match ReadCloser or Reader.
        type_methods.insert(
            "CloserOnly".to_string(),
            GoTypeMethodSet {
                value_receiver_methods: BTreeSet::from(["Close".to_string()]),
                pointer_receiver_methods: BTreeSet::new(),
                declaration_line: 40,
            },
        );

        let rels = infer_go_implicit_interfaces(&interfaces, &type_methods);

        // Empty interface must never match.
        assert!(!rels.iter().any(|r| r.target_type == "Any"));
        // Partial interface must never match.
        assert!(!rels.iter().any(|r| r.source_type == "CloserOnly"));
        assert!(!rels
            .iter()
            .any(|r| r.source_type == "ValReader" && r.target_type == "ReadCloser"));

        let val_reader = rels
            .iter()
            .find(|r| r.source_type == "ValReader" && r.target_type == "Reader")
            .expect("ValReader implements Reader");
        assert_eq!(val_reader.confidence, Confidence::Inferred);
        assert!(!val_reader.receiver_is_pointer);
        assert_eq!(val_reader.line, 15);
        assert_eq!(val_reader.kind, OopRelationKind::Implements);

        let ptr_reader = rels
            .iter()
            .find(|r| r.source_type == "PtrReader" && r.target_type == "Reader")
            .expect("*PtrReader implements Reader");
        assert_eq!(ptr_reader.confidence, Confidence::Inferred);
        assert!(ptr_reader.receiver_is_pointer);
        assert_eq!(ptr_reader.line, 22);

        let mixed_reader = rels
            .iter()
            .find(|r| r.source_type == "MixedConn" && r.target_type == "Reader")
            .expect("MixedConn implements Reader by value");
        assert!(!mixed_reader.receiver_is_pointer);
        assert_eq!(mixed_reader.line, 30);

        let mixed_rc = rels
            .iter()
            .find(|r| r.source_type == "MixedConn" && r.target_type == "ReadCloser")
            .expect("*MixedConn implements ReadCloser by pointer");
        assert!(mixed_rc.receiver_is_pointer);
        assert_eq!(mixed_rc.line, 30);
        assert_eq!(mixed_rc.confidence, Confidence::Inferred);

        assert_eq!(rels.len(), 4);
    }

    #[test]
    fn test_oop_relation_kind_to_relationship_kind() {
        assert_eq!(
            OopRelationKind::Extends.to_relationship_kind(),
            RelationshipKind::Inherits
        );
        assert_eq!(
            OopRelationKind::Implements.to_relationship_kind(),
            RelationshipKind::Implements
        );
        assert_eq!(
            OopRelationKind::Embeds.to_relationship_kind(),
            RelationshipKind::DependsOn
        );
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_go_extract_oop_relations_infers_implicit_interfaces_with_real_lines() {
        let go_src = r#"package svc

type Empty interface{}

type Greeter interface {
    Greet() string
}

type FullGreeter interface {
    Greet() string
    Farewell() string
}

type ValBot struct{}

func (v ValBot) Greet() string { return "hi" }

type PtrBot struct{}

func (p *PtrBot) Greet() string { return "hi" }
func (p *PtrBot) Farewell() string { return "bye" }
"#;
        let rels = extract(SupportedLanguage::Go, go_src);

        assert!(!rels.iter().any(|r| r.target_type == "Empty"));

        let val_bot = rels
            .iter()
            .find(|r| r.source_type == "ValBot" && r.target_type == "Greeter")
            .expect("ValBot satisfies Greeter");
        assert_eq!(val_bot.confidence, Confidence::Inferred);
        assert!(!val_bot.receiver_is_pointer);
        assert_eq!(val_bot.line, 14);

        assert!(!rels
            .iter()
            .any(|r| r.source_type == "ValBot" && r.target_type == "FullGreeter"));

        let ptr_greeter = rels
            .iter()
            .find(|r| r.source_type == "PtrBot" && r.target_type == "Greeter")
            .expect("*PtrBot satisfies Greeter");
        assert_eq!(ptr_greeter.confidence, Confidence::Inferred);
        assert!(ptr_greeter.receiver_is_pointer);
        assert_eq!(ptr_greeter.line, 18);

        let ptr_full = rels
            .iter()
            .find(|r| r.source_type == "PtrBot" && r.target_type == "FullGreeter")
            .expect("*PtrBot satisfies FullGreeter");
        assert_eq!(ptr_full.confidence, Confidence::Inferred);
        assert!(ptr_full.receiver_is_pointer);
        assert_eq!(ptr_full.line, 18);
    }
}
