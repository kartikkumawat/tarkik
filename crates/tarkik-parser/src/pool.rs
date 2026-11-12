//! Thread-safe pool of reusable Tree-sitter parsers.
//!
//! Avoids per-file parser allocation overhead in multi-core Rayon workloads
//! and ensures thread-safety under Python 3.13+ Free-Threaded (PEP 703) environments.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use tarkik_language::{LanguageRegistry, SupportedLanguage};

use crate::error::{ParserError, ParserResult};
use crate::parser::{ParsedFile, TarkikParser};

/// Thread-safe pool of reusable `TarkikParser` instances indexed by language.
pub struct ParserPool {
    registry: Arc<LanguageRegistry>,
    pools: HashMap<SupportedLanguage, Mutex<Vec<TarkikParser>>>,
}

impl ParserPool {
    /// Initializes a new parser pool with support for all languages in the registry.
    pub fn new(registry: Arc<LanguageRegistry>) -> Self {
        let pools = registry
            .supported_languages()
            .into_iter()
            .map(|lang| (lang, Mutex::new(Vec::new())))
            .collect();

        Self { registry, pools }
    }

    /// Acquires a parser for the requested language from the pool or allocates a new one,
    /// invokes the closure `f`, and automatically returns the parser to the pool when done.
    pub fn with_parser<R>(
        &self,
        lang: SupportedLanguage,
        f: impl FnOnce(&mut TarkikParser) -> R,
    ) -> ParserResult<R> {
        let pool = self
            .pools
            .get(&lang)
            .ok_or_else(|| ParserError::UnsupportedLanguage(lang.to_string()))?;

        let mut parser = {
            let mut guard = pool.lock();
            guard.pop()
        }
        .map(Ok)
        .unwrap_or_else(|| {
            let adapter = self
                .registry
                .get(lang)
                .ok_or_else(|| ParserError::UnsupportedLanguage(lang.to_string()))?;
            TarkikParser::new(adapter)
        })?;

        let result = f(&mut parser);

        {
            let mut guard = pool.lock();
            guard.push(parser);
        }

        Ok(result)
    }

    /// Helper that parses a source code string using a pooled parser.
    pub fn parse_source(&self, lang: SupportedLanguage, source: &str) -> ParserResult<ParsedFile> {
        self.with_parser(lang, |parser| parser.parse(source))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parser_pool_reusability() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);

        let code1 = "def first(): pass";
        let parsed1 = pool.parse_source(SupportedLanguage::Python, code1).unwrap();
        assert_eq!(parsed1.declarations.len(), 1);
        assert_eq!(parsed1.declarations[0].name, "first");

        let code2 = "def second(): pass";
        let parsed2 = pool.parse_source(SupportedLanguage::Python, code2).unwrap();
        assert_eq!(parsed2.declarations.len(), 1);
        assert_eq!(parsed2.declarations[0].name, "second");
    }
}
