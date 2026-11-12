//! Language registry managing language adapters and dispatch.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use crate::adapter::LanguageAdapter;
use crate::python::PythonAdapter;
use crate::rust::RustAdapter;
use crate::supported::SupportedLanguage;

/// Registry that maintains language adapters and provides language resolution.
#[derive(Clone)]
pub struct LanguageRegistry {
    adapters: HashMap<SupportedLanguage, Arc<dyn LanguageAdapter + Send + Sync>>,
}

impl LanguageRegistry {
    /// Creates an empty language registry.
    pub fn empty() -> Self {
        Self {
            adapters: HashMap::new(),
        }
    }

    /// Creates a language registry initialized with all default supported languages (Python, Rust).
    pub fn new() -> Self {
        let mut registry = Self::empty();
        registry.register(Arc::new(PythonAdapter::new()));
        registry.register(Arc::new(RustAdapter::new()));
        registry
    }

    /// Registers a custom or overridden language adapter.
    pub fn register(&mut self, adapter: Arc<dyn LanguageAdapter + Send + Sync>) {
        self.adapters.insert(adapter.language(), adapter);
    }

    /// Retrieves the adapter for a specific supported language.
    pub fn get(
        &self,
        language: SupportedLanguage,
    ) -> Option<Arc<dyn LanguageAdapter + Send + Sync>> {
        self.adapters.get(&language).cloned()
    }

    /// Resolves the adapter for a file path based on its extension.
    pub fn get_for_path(&self, path: &Path) -> Option<Arc<dyn LanguageAdapter + Send + Sync>> {
        let lang = SupportedLanguage::from_path(path)?;
        self.get(lang)
    }

    /// Returns a list of all supported languages currently registered.
    pub fn supported_languages(&self) -> Vec<SupportedLanguage> {
        let mut langs: Vec<_> = self.adapters.keys().copied().collect();
        langs.sort();
        langs
    }

    /// Checks if a file extension is supported by the registry.
    pub fn is_supported_extension(&self, ext: &str) -> bool {
        SupportedLanguage::from_extension(ext)
            .map(|lang| self.adapters.contains_key(&lang))
            .unwrap_or(false)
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

        let py_adapter = registry.get_for_path(Path::new("app/main.py"));
        assert!(py_adapter.is_some());
        assert_eq!(py_adapter.unwrap().language(), SupportedLanguage::Python);

        let rs_adapter = registry.get_for_path(Path::new("src/lib.rs"));
        assert!(rs_adapter.is_some());
        assert_eq!(rs_adapter.unwrap().language(), SupportedLanguage::Rust);

        assert!(registry.get_for_path(Path::new("README.md")).is_none());
        assert!(registry.is_supported_extension("py"));
        assert!(registry.is_supported_extension("rs"));
        assert!(!registry.is_supported_extension("cpp"));
    }
}
