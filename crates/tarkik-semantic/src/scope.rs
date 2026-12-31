//! Hierarchical lexical scope tree modeling nesting and symbol visibility.
//!
//! Complies with Phase 3 architectural requirements: models lexical scope hierarchies
//! (Global -> Module -> Class/Struct -> Function/Method -> Block) with efficient
//! arena allocation and constant-time parent/child lookups.

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use std::fmt;
use tarkik_core::{Position, Span, StringId, SymbolId};

use crate::error::{SemanticError, SemanticResult};

/// Compact, 32-bit unique identifier for a lexical scope within a file.
#[repr(transparent)]
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ScopeId(pub u32);

impl ScopeId {
    /// Creates a new `ScopeId` from a raw 32-bit integer.
    #[inline]
    pub const fn new(id: u32) -> Self {
        Self(id)
    }

    /// Returns the underlying raw 32-bit integer.
    #[inline]
    pub const fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for ScopeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "scope#{}", self.0)
    }
}

impl From<u32> for ScopeId {
    #[inline]
    fn from(val: u32) -> Self {
        Self(val)
    }
}

/// Syntactic and lexical classification of a scope boundary.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScopeKind {
    /// Top-level global or file scope.
    Global,
    /// Module scope (e.g. `mod parser`, Python module).
    Module,
    /// Explicit namespace scope (e.g. TypeScript `namespace Foo`).
    Namespace,
    /// Package scope (e.g. Go `package foo`).
    Package,
    /// Class, struct, trait, or interface scope.
    ClassOrStruct,
    /// Function or method scope.
    FunctionOrMethod,
    /// Closure / lambda scope capable of capturing outer bindings.
    Closure,
    /// Lexical block, conditional branch, or loop body (`if`, `for`, `{ ... }`).
    Block,
}

impl fmt::Display for ScopeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Global => write!(f, "Global"),
            Self::Module => write!(f, "Module"),
            Self::Namespace => write!(f, "Namespace"),
            Self::Package => write!(f, "Package"),
            Self::ClassOrStruct => write!(f, "ClassOrStruct"),
            Self::FunctionOrMethod => write!(f, "FunctionOrMethod"),
            Self::Closure => write!(f, "Closure"),
            Self::Block => write!(f, "Block"),
        }
    }
}

/// A single lexical scope frame within a file's AST.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Scope {
    /// Unique identifier within the enclosing `ScopeTree`.
    pub id: ScopeId,
    /// Lexical classification of this scope.
    pub kind: ScopeKind,
    /// Optional parent scope (None only for root/global scope).
    pub parent: Option<ScopeId>,
    /// Child scopes nested directly within this scope.
    pub children: SmallVec<[ScopeId; 4]>,
    /// Exact byte and line/column spatial boundaries of the scope in source.
    pub span: Span,
    /// Optional interned name of the entity establishing this scope (e.g. class or fn name).
    pub name: Option<StringId>,
    /// Symbols declared directly in this lexical scope.
    pub declared_symbols: SmallVec<[SymbolId; 4]>,
    /// Outer bindings captured by this scope (primarily populated for `ScopeKind::Closure`).
    #[serde(default)]
    pub captures: SmallVec<[StringId; 4]>,
}

/// Arena-backed lexical scope hierarchy for a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeTree {
    scopes: Vec<Scope>,
    root: ScopeId,
    current: ScopeId,
}

impl ScopeTree {
    /// Creates a new `ScopeTree` rooted at a top-level `Global` scope spanning the file.
    pub fn new(file_span: Span) -> Self {
        let root_scope = Scope {
            id: ScopeId::new(0),
            kind: ScopeKind::Global,
            parent: None,
            children: SmallVec::new(),
            span: file_span,
            name: None,
            declared_symbols: SmallVec::new(),
            captures: SmallVec::new(),
        };

        Self {
            scopes: vec![root_scope],
            root: ScopeId::new(0),
            current: ScopeId::new(0),
        }
    }

    /// Returns the root `ScopeId`.
    #[inline]
    pub const fn root(&self) -> ScopeId {
        self.root
    }

    /// Returns the currently active `ScopeId` in builder mode.
    #[inline]
    pub const fn current(&self) -> ScopeId {
        self.current
    }

    /// Returns the total number of scopes in the tree.
    #[inline]
    pub fn len(&self) -> usize {
        self.scopes.len()
    }

    /// Returns true if the scope tree only contains the root scope.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.scopes.is_empty()
    }

    /// Retrieves a scope by its `ScopeId`.
    pub fn get(&self, id: ScopeId) -> Option<&Scope> {
        self.scopes.get(id.as_u32() as usize)
    }

    /// Retrieves a mutable scope reference by its `ScopeId`.
    pub fn get_mut(&mut self, id: ScopeId) -> Option<&mut Scope> {
        self.scopes.get_mut(id.as_u32() as usize)
    }

    /// Adds a child scope attached directly to an explicit parent scope.
    pub fn add_child_scope(
        &mut self,
        parent_id: ScopeId,
        kind: ScopeKind,
        name: Option<StringId>,
        span: Span,
    ) -> ScopeId {
        let new_id = ScopeId::new(self.scopes.len() as u32);
        let new_scope = Scope {
            id: new_id,
            kind,
            parent: Some(parent_id),
            children: SmallVec::new(),
            span,
            name,
            declared_symbols: SmallVec::new(),
            captures: SmallVec::new(),
        };

        self.scopes.push(new_scope);

        if let Some(parent) = self.scopes.get_mut(parent_id.as_u32() as usize) {
            parent.children.push(new_id);
        }

        new_id
    }

    /// Enters a new nested scope, attaching it as a child of the current scope.
    pub fn enter_scope(&mut self, kind: ScopeKind, name: Option<StringId>, span: Span) -> ScopeId {
        let new_id = ScopeId::new(self.scopes.len() as u32);
        let parent_id = self.current;

        let new_scope = Scope {
            id: new_id,
            kind,
            parent: Some(parent_id),
            children: SmallVec::new(),
            span,
            name,
            declared_symbols: SmallVec::new(),
            captures: SmallVec::new(),
        };

        self.scopes.push(new_scope);

        // Link child to parent
        if let Some(parent) = self.scopes.get_mut(parent_id.as_u32() as usize) {
            parent.children.push(new_id);
        }

        self.current = new_id;
        new_id
    }

    /// Exits the current scope back to its parent.
    ///
    /// Returns an error if attempting to exit the root scope.
    pub fn exit_scope(&mut self) -> SemanticResult<ScopeId> {
        let current_scope = self
            .get(self.current)
            .ok_or(SemanticError::ScopeNotFound(self.current))?;

        let parent_id = current_scope.parent.ok_or_else(|| {
            SemanticError::InvalidScopeTransition(
                "Cannot exit root scope: already at global hierarchy top".to_string(),
            )
        })?;

        let exited = self.current;
        self.current = parent_id;
        Ok(exited)
    }

    /// Registers a declared `SymbolId` within a designated scope.
    pub fn register_symbol(
        &mut self,
        scope_id: ScopeId,
        symbol_id: SymbolId,
    ) -> SemanticResult<()> {
        let scope = self
            .get_mut(scope_id)
            .ok_or(SemanticError::ScopeNotFound(scope_id))?;
        scope.declared_symbols.push(symbol_id);
        Ok(())
    }

    /// Records a captured outer binding inside a closure (or nested) scope, deduplicating entries.
    pub fn record_capture(&mut self, scope_id: ScopeId, name: StringId) -> SemanticResult<()> {
        let scope = self
            .get_mut(scope_id)
            .ok_or(SemanticError::ScopeNotFound(scope_id))?;
        if !scope.captures.contains(&name) {
            scope.captures.push(name);
        }
        Ok(())
    }

    /// Finds the innermost scope containing the specified source code `Position`.
    pub fn find_innermost_scope(&self, pos: Position) -> Option<ScopeId> {
        let root = self.get(self.root)?;
        if !root.span.contains_byte(pos.byte_offset) {
            return None;
        }

        let mut current_id = self.root;
        'outer: loop {
            let current = self.get(current_id)?;
            for &child_id in &current.children {
                if let Some(child) = self.get(child_id) {
                    if child.span.contains_byte(pos.byte_offset) {
                        current_id = child_id;
                        continue 'outer;
                    }
                }
            }
            break;
        }

        Some(current_id)
    }

    /// Computes the ascending ancestor chain from a scope up to the global root.
    ///
    /// Result starts with the given scope and ends with the root scope.
    pub fn ancestor_chain(&self, scope_id: ScopeId) -> SmallVec<[ScopeId; 8]> {
        let mut chain = SmallVec::new();
        let mut curr = Some(scope_id);

        while let Some(id) = curr {
            chain.push(id);
            curr = self.get(id).and_then(|s| s.parent);
            if chain.len() > 256 {
                break; // Defense against cyclic corruption
            }
        }

        chain
    }

    /// Computes the hierarchical depth of a scope (0 for root/global).
    pub fn depth(&self, scope_id: ScopeId) -> usize {
        let mut depth = 0;
        let mut curr = self.get(scope_id).and_then(|s| s.parent);

        while let Some(parent_id) = curr {
            depth += 1;
            curr = self.get(parent_id).and_then(|s| s.parent);
        }

        depth
    }
}

impl Default for ScopeTree {
    fn default() -> Self {
        Self::new(Span::new(
            tarkik_core::Position::new(0, 0, 0),
            tarkik_core::Position::new(0, 0, 0),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scope_tree_hierarchy() {
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(100, 1, 5000));
        let mut tree = ScopeTree::new(root_span);

        assert_eq!(tree.current(), ScopeId::new(0));
        assert_eq!(tree.len(), 1);

        // Enter Class Scope
        let class_span = Span::new(Position::new(10, 1, 200), Position::new(50, 1, 2000));
        let class_scope = tree.enter_scope(ScopeKind::ClassOrStruct, None, class_span);
        assert_eq!(class_scope, ScopeId::new(1));
        assert_eq!(tree.current(), ScopeId::new(1));
        assert_eq!(tree.depth(class_scope), 1);

        // Enter Method Scope
        let method_span = Span::new(Position::new(15, 5, 300), Position::new(25, 5, 800));
        let method_scope = tree.enter_scope(ScopeKind::FunctionOrMethod, None, method_span);
        assert_eq!(method_scope, ScopeId::new(2));
        assert_eq!(tree.current(), ScopeId::new(2));
        assert_eq!(tree.depth(method_scope), 2);

        // Register Symbol in Method
        tree.register_symbol(method_scope, SymbolId::new(42))
            .unwrap();
        assert_eq!(
            tree.get(method_scope).unwrap().declared_symbols.as_slice(),
            &[SymbolId::new(42)]
        );

        // Ancestor Chain
        let ancestors = tree.ancestor_chain(method_scope);
        assert_eq!(
            ancestors.as_slice(),
            &[ScopeId::new(2), ScopeId::new(1), ScopeId::new(0)]
        );

        // Exit back to class
        let exited = tree.exit_scope().unwrap();
        assert_eq!(exited, ScopeId::new(2));
        assert_eq!(tree.current(), ScopeId::new(1));

        // Exit back to global
        let exited_root = tree.exit_scope().unwrap();
        assert_eq!(exited_root, ScopeId::new(1));
        assert_eq!(tree.current(), ScopeId::new(0));

        // Exiting root fails cleanly
        assert!(tree.exit_scope().is_err());
    }

    #[test]
    fn test_find_innermost_scope() {
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(100, 1, 5000));
        let mut tree = ScopeTree::new(root_span);

        let class_span = Span::new(Position::new(10, 1, 200), Position::new(50, 1, 2000));
        let class_id = tree.enter_scope(ScopeKind::ClassOrStruct, None, class_span);

        let method_span = Span::new(Position::new(15, 1, 300), Position::new(25, 1, 800));
        let method_id = tree.enter_scope(ScopeKind::FunctionOrMethod, None, method_span);

        // Inside method
        let inside_method = tree.find_innermost_scope(Position::new(18, 5, 400));
        assert_eq!(inside_method, Some(method_id));

        // Inside class but outside method
        let inside_class = tree.find_innermost_scope(Position::new(35, 5, 1200));
        assert_eq!(inside_class, Some(class_id));

        // Outside class in global
        let in_global = tree.find_innermost_scope(Position::new(5, 1, 50));
        assert_eq!(in_global, Some(tree.root()));

        // Outside file span
        let outside = tree.find_innermost_scope(Position::new(150, 1, 6000));
        assert_eq!(outside, None);
    }

    #[test]
    fn test_namespace_package_and_closure_captures() {
        let root_span = Span::new(Position::new(1, 1, 0), Position::new(50, 1, 2000));
        let mut tree = ScopeTree::new(root_span);

        let pkg_id = tree.enter_scope(
            ScopeKind::Package,
            None,
            Span::new(Position::new(1, 1, 0), Position::new(50, 1, 2000)),
        );
        let ns_id = tree.enter_scope(
            ScopeKind::Namespace,
            None,
            Span::new(Position::new(5, 1, 50), Position::new(40, 1, 1500)),
        );
        let closure_id = tree.enter_scope(
            ScopeKind::Closure,
            None,
            Span::new(Position::new(10, 1, 150), Position::new(15, 1, 300)),
        );

        let captured = StringId::new(42);
        tree.record_capture(closure_id, captured).expect("record");
        tree.record_capture(closure_id, captured).expect("dedup");

        let closure = tree.get(closure_id).expect("closure scope");
        assert_eq!(closure.kind, ScopeKind::Closure);
        assert_eq!(closure.captures.as_slice(), &[captured]);
        assert_eq!(tree.get(pkg_id).expect("pkg").kind, ScopeKind::Package);
        assert_eq!(tree.get(ns_id).expect("ns").kind, ScopeKind::Namespace);
        assert_eq!(tree.depth(closure_id), 3);
    }
}
