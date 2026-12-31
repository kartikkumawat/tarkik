//! Extracted syntactic declaration representations.

use smallvec::SmallVec;
use tarkik_core::{Confidence, Span, SymbolKind, Visibility};
use tarkik_language::ParameterInfo;

/// Compact zero-dependency bitflags describing declaration modifiers.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct DeclarationFlags(u16);

impl DeclarationFlags {
    /// No modifier flags set.
    pub const NONE: Self = Self(0);
    /// Constant / immutable binding (`const`, `final`).
    pub const CONST: Self = Self(1 << 0);
    /// Static / class-level member (`static`).
    pub const STATIC: Self = Self(1 << 1);
    /// Abstract method or class (`abstract`).
    pub const ABSTRACT: Self = Self(1 << 2);
    /// Virtual overridable method (`virtual`).
    pub const VIRTUAL: Self = Self(1 << 3);
    /// Overrides a parent/base declaration (`override`).
    pub const OVERRIDE: Self = Self(1 << 4);
    /// Read-only attribute or property (`readonly`, `@property` getter-only).
    pub const READONLY: Self = Self(1 << 5);
    /// Generator function yielding values (`function*`, `yield`).
    pub const GENERATOR: Self = Self(1 << 6);
    /// Variadic parameter list (`...args`, `*args`, `**kwargs`).
    pub const VARIADIC: Self = Self(1 << 7);
    /// Constructor method (`constructor`, `__init__`, `new`).
    pub const CONSTRUCTOR: Self = Self(1 << 8);
    /// Destructor / finalizer method (`Drop`, `__del__`).
    pub const DESTRUCTOR: Self = Self(1 << 9);

    /// Returns true if all bits in `flag` are set.
    #[inline]
    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    /// Returns a new flag set with `flag` enabled.
    #[inline]
    pub const fn union(self, flag: Self) -> Self {
        Self(self.0 | flag.0)
    }

    /// Returns true if no flags are set.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Represents an authoritative declaration discovered during syntax parsing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDeclaration {
    /// Semantic kind of declaration (Function, Method, Struct, Class, etc.).
    pub kind: SymbolKind,
    /// Identifier name of the declared entity (e.g. `process_payload`).
    pub name: String,
    /// Fully qualified hierarchical name within its module/scope (e.g. `ParserEngine::process_payload`).
    pub qualified_name: String,
    /// Exact byte and line/column spatial coordinates in the source file.
    pub span: Span,
    /// Visibility or access modifier.
    pub visibility: Visibility,
    /// Formal parameters accepted by this declaration (inlined up to 4 parameters without heap allocation).
    pub parameters: SmallVec<[ParameterInfo; 4]>,
    /// Return type specification if declared.
    pub return_type: Option<String>,
    /// Extracted documentation comment or docstring.
    pub docstring: Option<String>,
    /// Whether the declaration is asynchronous (`async`).
    pub is_async: bool,
    /// Decorators, attributes, or annotations applied to this declaration (inlined up to 2 items).
    pub decorators: SmallVec<[String; 2]>,
    /// Generic type parameters (e.g. `<T: Display, E>`).
    pub generics: Option<String>,
    /// Modifier bitflags (`const`, `static`, `abstract`, `override`, `readonly`, `generator`, etc.).
    pub flags: DeclarationFlags,
    /// Confidence tier (Principle 5: direct AST declarations are `Confirmed`).
    pub confidence: Confidence,
}

impl ParsedDeclaration {
    /// Creates a new `ParsedDeclaration` with `Confirmed` confidence.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        kind: SymbolKind,
        name: impl Into<String>,
        qualified_name: impl Into<String>,
        span: Span,
        visibility: Visibility,
        parameters: impl Into<SmallVec<[ParameterInfo; 4]>>,
        return_type: Option<String>,
        docstring: Option<String>,
    ) -> Self {
        Self {
            kind,
            name: name.into(),
            qualified_name: qualified_name.into(),
            span,
            visibility,
            parameters: parameters.into(),
            return_type,
            docstring,
            is_async: false,
            decorators: SmallVec::new(),
            generics: None,
            flags: DeclarationFlags::NONE,
            confidence: Confidence::Confirmed,
        }
    }

    /// Sets modifier bitflags on this declaration.
    pub fn with_flags(mut self, flags: DeclarationFlags) -> Self {
        self.flags = flags;
        self
    }

    /// Sets the asynchronous flag.
    pub fn with_async(mut self, is_async: bool) -> Self {
        self.is_async = is_async;
        self
    }

    /// Sets decorators or attributes.
    pub fn with_decorators(mut self, decorators: impl Into<SmallVec<[String; 2]>>) -> Self {
        self.decorators = decorators.into();
        self
    }

    /// Sets generic parameters.
    pub fn with_generics(mut self, generics: Option<String>) -> Self {
        self.generics = generics;
        self
    }

    /// Computes a human-readable signature string representation.
    pub fn signature(&self) -> String {
        let prefix = if self.is_async { "async " } else { "" };
        let generics_str = self.generics.as_deref().unwrap_or("");

        let params_str = self
            .parameters
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(", ");

        let mut sig = format!("{prefix}{}{generics_str}({params_str})", self.name);
        if let Some(ref ret) = self.return_type {
            sig.push_str(&format!(" -> {ret}"));
        }
        sig
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tarkik_core::Position;

    #[test]
    fn test_declaration_flags_round_trip() {
        let span = Span::new(Position::new(1, 1, 0), Position::new(1, 10, 9));
        let decl = ParsedDeclaration::new(
            SymbolKind::Method,
            "create",
            "Service::create",
            span,
            Visibility::Public,
            SmallVec::new(),
            None,
            None,
        )
        .with_flags(
            DeclarationFlags::STATIC
                .union(DeclarationFlags::GENERATOR)
                .union(DeclarationFlags::READONLY),
        );
        assert!(decl.flags.contains(DeclarationFlags::STATIC));
        assert!(decl.flags.contains(DeclarationFlags::GENERATOR));
        assert!(decl.flags.contains(DeclarationFlags::READONLY));
        assert!(!decl.flags.contains(DeclarationFlags::ABSTRACT));
        assert!(!decl.flags.is_empty());
        assert!(DeclarationFlags::NONE.is_empty());
    }
}
