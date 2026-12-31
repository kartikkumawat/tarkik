//! Lightweight OOP & type-relationship extractor across Rust, Python, JS, TS, TSX, and Go.
//!
//! Extracts typed structural relationships directly from Tree-sitter ASTs without any
//! external compiler or runtime dependency:
//! - Rust: `impl Trait for Type` → [`OopRelationKind::Implements`]
//! - Python: `class Sub(Base, Mixin):` → [`OopRelationKind::Extends`]
//! - JS/TS/TSX: `class Sub extends Base implements IFace`, `interface A extends B`
//! - Go: embedded struct fields (`type Service struct { Base; *Client }`) → [`OopRelationKind::Embeds`]

use serde::{Deserialize, Serialize};
use tarkik_core::Confidence;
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
}

#[inline]
fn node_text<'a>(node: Node<'_>, source: &'a [u8]) -> &'a str {
    node.utf8_text(source).unwrap_or("").trim()
}

fn strip_generics_and_ptr(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('*').trim_start_matches('&');
    let no_gen = trimmed
        .split_once('<')
        .map_or(trimmed, |(left, _)| left)
        .split_once('[')
        .map_or(trimmed, |(left, _)| left);
    no_gen.trim().to_string()
}

/// Extracts typed OOP relationships from a parsed AST root node.
pub fn extract_oop_relations(
    lang: SupportedLanguage,
    root: Node<'_>,
    source: &[u8],
) -> Vec<OopRelation> {
    if matches!(lang, SupportedLanguage::Css | SupportedLanguage::Html) {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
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
                        out.push(OopRelation {
                            source_type: src,
                            target_type: tgt,
                            kind: OopRelationKind::Implements,
                            line,
                            confidence: Confidence::Confirmed,
                        });
                    }
                }
            }
            SupportedLanguage::Python if kind == "class_definition" => {
                let Some(name_node) = node.child_by_field_name("name") else {
                    continue;
                };
                let src = node_text(name_node, source).to_string();
                if let Some(superclasses) = node.child_by_field_name("superclasses") {
                    for i in 0..superclasses.named_child_count() {
                        if let Some(arg) = superclasses.named_child(i) {
                            if arg.kind() == "keyword_argument" {
                                continue;
                            }
                            let tgt = strip_generics_and_ptr(node_text(arg, source));
                            if !src.is_empty() && !tgt.is_empty() {
                                out.push(OopRelation {
                                    source_type: src.clone(),
                                    target_type: tgt,
                                    kind: OopRelationKind::Extends,
                                    line,
                                    confidence: Confidence::Confirmed,
                                });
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
                let Some(name_node) = node.child_by_field_name("name") else {
                    continue;
                };
                let src = node_text(name_node, source).to_string();
                for i in 0..node.named_child_count() {
                    if let Some(child) = node.named_child(i) {
                        if child.kind() == "class_heritage" {
                            collect_ts_heritage(&src, child, source, line, &mut out);
                        }
                    }
                }
            }
            SupportedLanguage::TypeScript | SupportedLanguage::Tsx
                if kind == "interface_declaration" =>
            {
                let Some(name_node) = node.child_by_field_name("name") else {
                    continue;
                };
                let src = node_text(name_node, source).to_string();
                for i in 0..node.named_child_count() {
                    if let Some(child) = node.named_child(i) {
                        if child.kind() == "extends_type_clause" {
                            for j in 0..child.named_child_count() {
                                if let Some(t) = child.named_child(j) {
                                    let tgt = strip_generics_and_ptr(node_text(t, source));
                                    if !src.is_empty() && !tgt.is_empty() {
                                        out.push(OopRelation {
                                            source_type: src.clone(),
                                            target_type: tgt,
                                            kind: OopRelationKind::Extends,
                                            line,
                                            confidence: Confidence::Confirmed,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
            SupportedLanguage::Go if kind == "type_spec" => {
                let (Some(name_node), Some(type_node)) = (
                    node.child_by_field_name("name"),
                    node.child_by_field_name("type"),
                ) else {
                    continue;
                };
                if type_node.kind() == "struct_type" {
                    let src = node_text(name_node, source).to_string();
                    collect_go_embedded_fields(&src, type_node, source, &mut out);
                }
            }
            _ => {}
        }

        for i in (0..node.child_count()).rev() {
            if let Some(child) = node.child(i) {
                stack.push(child);
            }
        }
    }

    out
}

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
                    });
                }
            }
            _ => {}
        }
    }
}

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
                        });
                    }
                }
            }
        }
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
}
