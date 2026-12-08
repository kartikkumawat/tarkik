use serde::{Deserialize, Serialize};
use std::fmt;

/// Classification of symbols identified across supported programming languages.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    /// Free-standing function.
    Function,
    /// Method associated with a struct, class, or trait.
    Method,
    /// Struct or record definition.
    Struct,
    /// Class definition (OOP languages).
    Class,
    /// Interface or protocol declaration.
    Interface,
    /// Trait declaration (Rust).
    Trait,
    /// Enumeration type.
    Enum,
    /// Single variant within an enum.
    EnumVariant,
    /// Variable definition or local binding.
    Variable,
    /// Constant or static value.
    Constant,
    /// Function or method parameter.
    Parameter,
    /// Source file or module container.
    Module,
    /// Type alias declaration.
    TypeAlias,
    /// Macro definition.
    Macro,
    /// Database table or model entity.
    DatabaseTable,
    /// API endpoint route.
    ApiEndpoint,
    /// Synthetic environment variable entity (`env::<KEY>`).
    EnvVar,
    /// Synthetic exposed network port entity (`port::<PORT>`).
    Port,
    /// Generated code artifact carrying a comment-anchored `@generated` / `DO NOT EDIT` header (`u8` slot 18).
    GeneratedArtifact,
    /// Literal configuration or Cargo feature key referenced or declared (`u8` slot 19).
    ConfigKey,
}

impl SymbolKind {
    /// Friendly string name for display and serialization.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Method => "method",
            Self::Struct => "struct",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Trait => "trait",
            Self::Enum => "enum",
            Self::EnumVariant => "enum_variant",
            Self::Variable => "variable",
            Self::Constant => "constant",
            Self::Parameter => "parameter",
            Self::Module => "module",
            Self::TypeAlias => "type_alias",
            Self::Macro => "macro",
            Self::DatabaseTable => "database_table",
            Self::ApiEndpoint => "api_endpoint",
            Self::EnvVar => "env_var",
            Self::Port => "port",
            Self::GeneratedArtifact => "generated_artifact",
            Self::ConfigKey => "config_key",
        }
    }
}

impl fmt::Display for SymbolKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

/// Visibility or access modifier of a symbol.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Publicly accessible across packages/crates.
    Public,
    /// Accessible only within the declaring crate/package.
    Crate,
    /// Private to the declaring module or scope.
    #[default]
    Private,
    /// Restricted to a specific namespace or scope.
    Restricted,
}

impl Visibility {
    /// Check if the symbol is publicly exposed.
    #[inline]
    pub const fn is_public(self) -> bool {
        matches!(self, Self::Public)
    }

    /// String representation compatible with database storage.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "Public",
            Self::Crate => "Crate",
            Self::Private => "Private",
            Self::Restricted => "Restricted",
        }
    }
}

impl fmt::Display for Visibility {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Public => write!(f, "public"),
            Self::Crate => write!(f, "crate"),
            Self::Private => write!(f, "private"),
            Self::Restricted => write!(f, "restricted"),
        }
    }
}
