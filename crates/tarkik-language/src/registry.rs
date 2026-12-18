//! Language registry managing language adapters and dispatch.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, RwLock};

use crate::adapter::LanguageAdapter;
use crate::css::CssAdapter;
#[cfg(feature = "dynamic-grammars")]
use crate::dynamic::DynamicGrammarLoader;
#[cfg(feature = "dynamic-grammars")]
use crate::ecmascript::EcmaScriptAdapter;
#[cfg(all(not(feature = "dynamic-grammars"), feature = "bundled-extra-langs"))]
use crate::ecmascript::EcmaScriptAdapter;
#[cfg(feature = "dynamic-grammars")]
use crate::error::LanguageResult;
#[cfg(any(feature = "bundled-extra-langs", feature = "dynamic-grammars"))]
use crate::go::GoAdapter;
use crate::html::HtmlAdapter;
use crate::python::PythonAdapter;
use crate::rust::RustAdapter;
use crate::supported::SupportedLanguage;

/// Registry that maintains language adapters and provides language resolution.
#[derive(Clone)]
pub struct LanguageRegistry {
    adapters: Arc<RwLock<HashMap<SupportedLanguage, Arc<dyn LanguageAdapter + Send + Sync>>>>,
    #[cfg(feature = "dynamic-grammars")]
    dynamic_loader: Option<Arc<DynamicGrammarLoader>>,
}

impl LanguageRegistry {
    /// Creates an empty language registry.
    pub fn empty() -> Self {
        Self {
            adapters: Arc::new(RwLock::new(HashMap::new())),
            #[cfg(feature = "dynamic-grammars")]
            dynamic_loader: None,
        }
    }

    /// Creates a language registry initialized with core Python/Rust adapters (plus
    /// Go, TypeScript, TSX, and JavaScript when `bundled-extra-langs` is enabled).
    pub fn new() -> Self {
        let mut registry = Self::empty();
        registry.register(Arc::new(PythonAdapter::new()));
        registry.register(Arc::new(RustAdapter::new()));
        registry.register(Arc::new(CssAdapter::new()));
        registry.register(Arc::new(HtmlAdapter::new()));
        #[cfg(feature = "bundled-extra-langs")]
        {
            registry.register(Arc::new(GoAdapter::new()));
            registry.register(Arc::new(EcmaScriptAdapter::new_typescript()));
            registry.register(Arc::new(EcmaScriptAdapter::new_tsx()));
            registry.register(Arc::new(EcmaScriptAdapter::new_javascript()));
        }
        registry
    }

    /// Creates a language registry with statically linked core adapters and a lazy
    /// dynamic grammar loader. Zero dynamic libraries are opened at startup.
    #[cfg(feature = "dynamic-grammars")]
    pub fn with_dynamic_loader(loader: DynamicGrammarLoader) -> Self {
        let mut registry = Self::new();
        registry.dynamic_loader = Some(Arc::new(loader));
        registry
    }

    /// Returns the number of dynamic grammars currently loaded into memory.
    ///
    /// Always returns `0` at startup and when the `dynamic-grammars` feature is disabled.
    pub fn loaded_dynamic_count(&self) -> usize {
        #[cfg(feature = "dynamic-grammars")]
        {
            self.dynamic_loader
                .as_ref()
                .map(|loader| loader.loaded_dynamic_count())
                .unwrap_or(0)
        }
        #[cfg(not(feature = "dynamic-grammars"))]
        {
            0
        }
    }

    /// Lazily loads a verified dynamic Tree-sitter grammar for `path` if its extension
    /// is not already served by a registered adapter.
    #[cfg(feature = "dynamic-grammars")]
    pub fn load_dynamic_for_path(
        &self,
        path: &Path,
    ) -> LanguageResult<Option<tree_sitter::Language>> {
        if let Some(lang) = SupportedLanguage::from_path(path) {
            if lang.is_core_bundled() || self.get(lang).is_some() {
                return Ok(None);
            }
        }
        let Some(ref loader) = self.dynamic_loader else {
            return Ok(None);
        };
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return Ok(None);
        };
        if crate::dynamic::extension_to_lang_id(ext).is_none() {
            return Ok(None);
        }
        loader.load_for_extension(ext).map(Some)
    }

    /// Registers a custom or overridden language adapter.
    pub fn register(&mut self, adapter: Arc<dyn LanguageAdapter + Send + Sync>) {
        if let Ok(mut map) = self.adapters.write() {
            map.insert(adapter.language(), adapter);
        }
    }

    /// Retrieves the adapter for a specific supported language.
    pub fn get(
        &self,
        language: SupportedLanguage,
    ) -> Option<Arc<dyn LanguageAdapter + Send + Sync>> {
        self.adapters
            .read()
            .ok()
            .and_then(|map| map.get(&language).cloned())
    }

    /// Resolves the adapter for a file path based on its extension, lazily loading a dynamic
    /// grammar when `dynamic-grammars` is configured.
    pub fn get_for_path(&self, path: &Path) -> Option<Arc<dyn LanguageAdapter + Send + Sync>> {
        let lang = SupportedLanguage::from_path(path)?;
        if let Some(existing) = self.get(lang) {
            return Some(existing);
        }
        #[cfg(feature = "dynamic-grammars")]
        if let Ok(Some(ts_lang)) = self.load_dynamic_for_path(path) {
            let adapter: Arc<dyn LanguageAdapter + Send + Sync> = match lang {
                SupportedLanguage::Go => Arc::new(GoAdapter::with_language(ts_lang)),
                SupportedLanguage::TypeScript
                | SupportedLanguage::Tsx
                | SupportedLanguage::JavaScript => {
                    Arc::new(EcmaScriptAdapter::with_language(lang, ts_lang))
                }
                SupportedLanguage::Python
                | SupportedLanguage::Rust
                | SupportedLanguage::Css
                | SupportedLanguage::Html => return None,
            };
            if let Ok(mut map) = self.adapters.write() {
                map.insert(lang, Arc::clone(&adapter));
            }
            return Some(adapter);
        }
        None
    }

    /// Returns a list of all supported languages currently registered.
    pub fn supported_languages(&self) -> Vec<SupportedLanguage> {
        let mut langs: Vec<_> = self
            .adapters
            .read()
            .map(|map| map.keys().copied().collect())
            .unwrap_or_default();
        langs.sort();
        langs
    }

    /// Checks if a file extension has a registered adapter in this registry.
    pub fn is_supported_extension(&self, ext: &str) -> bool {
        SupportedLanguage::from_extension(ext)
            .and_then(|lang| self.get(lang))
            .is_some()
    }
}

impl Default for LanguageRegistry {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_language_registry_resolution() {
        let registry = LanguageRegistry::new();
        assert!(registry.get(SupportedLanguage::Python).is_some());
        assert!(registry.get(SupportedLanguage::Rust).is_some());
        assert!(registry.get(SupportedLanguage::Css).is_some());
        assert!(registry.get(SupportedLanguage::Html).is_some());

        let py_adapter = registry.get_for_path(Path::new("app/main.py"));
        assert!(py_adapter.is_some());
        assert_eq!(py_adapter.unwrap().language(), SupportedLanguage::Python);

        let rs_adapter = registry.get_for_path(Path::new("src/lib.rs"));
        assert!(rs_adapter.is_some());
        assert_eq!(rs_adapter.unwrap().language(), SupportedLanguage::Rust);

        assert!(registry.get_for_path(Path::new("README.md")).is_none());
        assert!(registry.is_supported_extension("py"));
        assert!(registry.is_supported_extension("rs"));
        assert!(registry.is_supported_extension("css"));
        assert!(registry.is_supported_extension("html"));
        assert!(registry.is_supported_extension("htm"));
        assert!(!registry.is_supported_extension("cpp"));

        #[cfg(feature = "bundled-extra-langs")]
        {
            assert!(registry.get(SupportedLanguage::Go).is_some());
            assert!(registry.get(SupportedLanguage::TypeScript).is_some());
            assert!(registry.get(SupportedLanguage::Tsx).is_some());
            assert!(registry.get(SupportedLanguage::JavaScript).is_some());
            assert!(registry.is_supported_extension("go"));
            assert!(registry.is_supported_extension("ts"));
            assert!(registry.is_supported_extension("tsx"));
            assert!(registry.is_supported_extension("js"));
        }
    }
}
