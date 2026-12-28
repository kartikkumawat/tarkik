//! Thread-local reusable Tree-sitter parser pool.
//!
//! Maintains at most **1 `tree_sitter::Parser` per worker thread** (`set_language` + `reset()`),
//! eliminating mutex contention and per-language parser allocation overhead in Rayon workloads
//! and Python 3.13+ Free-Threaded (PEP 703) environments.

use std::cell::RefCell;
use std::sync::Arc;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tree_sitter::Parser;

use crate::error::{ParserError, ParserResult};
use crate::parser::{ParsedFile, TarkikParser};

struct ThreadLocalParserState {
    parser: Option<Parser>,
    current_lang: Option<SupportedLanguage>,
}

thread_local! {
    static THREAD_PARSER: RefCell<ThreadLocalParserState> = const {
        RefCell::new(ThreadLocalParserState {
            parser: None,
            current_lang: None,
        })
    };
}

/// Thread-safe registry-backed parser pool using 1 `thread_local!` `Parser` per worker thread.
pub struct ParserPool {
    registry: Arc<LanguageRegistry>,
}

impl ParserPool {
    /// Initializes a new parser pool backed by the given language registry.
    pub fn new(registry: Arc<LanguageRegistry>) -> Self {
        Self { registry }
    }

    /// Acquires the current thread's `tree_sitter::Parser`, switches language if needed,
    /// resets parser state, invokes `f`, and restores the parser to thread-local storage.
    pub fn with_parser<R>(
        &self,
        lang: SupportedLanguage,
        f: impl FnOnce(&mut TarkikParser) -> R,
    ) -> ParserResult<R> {
        let adapter = self
            .registry
            .get(lang)
            .ok_or_else(|| ParserError::UnsupportedLanguage(lang.to_string()))?;

        let (ts_parser, prev_lang) = THREAD_PARSER
            .try_with(|cell| {
                if let Ok(mut state) = cell.try_borrow_mut() {
                    (state.parser.take(), state.current_lang.take())
                } else {
                    (None, None)
                }
            })
            .unwrap_or((None, None));

        let has_existing_parser = ts_parser.is_some();
        let mut parser = ts_parser.unwrap_or_else(Parser::new);
        parser.reset();

        if !has_existing_parser || prev_lang != Some(lang) {
            let ts_lang = adapter.tree_sitter_language();
            parser
                .set_language(&ts_lang)
                .map_err(|e| ParserError::GrammarInitError(e.to_string()))?;
        }

        let tarkik_parser = TarkikParser::from_parser(adapter, parser);

        struct RestoreGuard {
            tarkik_parser: Option<TarkikParser>,
            lang: SupportedLanguage,
        }

        impl Drop for RestoreGuard {
            fn drop(&mut self) {
                if let Some(tp) = self.tarkik_parser.take() {
                    let mut parser = tp.into_parser();
                    parser.reset();
                    let lang = self.lang;
                    let _ = THREAD_PARSER.try_with(|cell| {
                        if let Ok(mut state) = cell.try_borrow_mut() {
                            state.parser = Some(parser);
                            state.current_lang = Some(lang);
                        }
                    });
                }
            }
        }

        let mut guard = RestoreGuard {
            tarkik_parser: Some(tarkik_parser),
            lang,
        };
        let result = f(guard
            .tarkik_parser
            .as_mut()
            .expect("tarkik_parser present in RestoreGuard"));

        Ok(result)
    }

    /// Helper that parses a source code string using the thread-local parser.
    pub fn parse_source(&self, lang: SupportedLanguage, source: &str) -> ParserResult<ParsedFile> {
        self.with_parser(lang, |parser| parser.parse(source))?
    }

    /// Helper that parses raw source bytes using the thread-local parser.
    pub fn parse_bytes(&self, lang: SupportedLanguage, source: &[u8]) -> ParserResult<ParsedFile> {
        self.with_parser(lang, |parser| parser.parse_bytes(source))?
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

    #[test]
    fn test_parser_pool_switches_languages_on_same_thread() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);

        let py = pool
            .parse_source(SupportedLanguage::Python, "def py_fn(): pass")
            .unwrap();
        assert_eq!(py.declarations.len(), 1);
        assert_eq!(py.declarations[0].name, "py_fn");

        let rs = pool
            .parse_source(SupportedLanguage::Rust, "fn rs_fn() {}")
            .unwrap();
        assert_eq!(rs.declarations.len(), 1);
        assert_eq!(rs.declarations[0].name, "rs_fn");

        let py2 = pool
            .parse_source(SupportedLanguage::Python, "def py_fn2(): pass")
            .unwrap();
        assert_eq!(py2.declarations.len(), 1);
        assert_eq!(py2.declarations[0].name, "py_fn2");
    }

    #[test]
    fn test_parser_pool_stale_lang_and_reentrant_safety() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);

        // Simulate stale `current_lang` with missing `parser`
        THREAD_PARSER.with(|cell| {
            let mut state = cell.borrow_mut();
            state.parser = None;
            state.current_lang = Some(SupportedLanguage::Rust);
        });

        let rs = pool
            .parse_source(SupportedLanguage::Rust, "fn recovered() {}")
            .unwrap();
        assert_eq!(rs.declarations.len(), 1);
        assert_eq!(rs.declarations[0].name, "recovered");

        // Re-entrant `with_parser` call on the same thread
        let nested = pool
            .with_parser(SupportedLanguage::Rust, |outer| {
                let inner = pool
                    .parse_source(SupportedLanguage::Python, "def inner_py(): pass")
                    .unwrap();
                let outer_res = outer.parse("fn outer_rs() {}").unwrap();
                (inner, outer_res)
            })
            .unwrap();
        assert_eq!(nested.0.declarations[0].name, "inner_py");
        assert_eq!(nested.1.declarations[0].name, "outer_rs");
    }

    #[cfg(feature = "bundled-extra-langs")]
    #[test]
    fn test_parser_pool_go_typescript_tsx_and_javascript() {
        let registry = Arc::new(LanguageRegistry::new());
        let pool = ParserPool::new(registry);

        let go = pool
            .parse_source(
                SupportedLanguage::Go,
                r#"
package svc
import "fmt"
type Server struct{}
type Reader interface { Read() error }
func (s *Server) Start(addr string) error { fmt.Println(addr); return nil }
"#,
            )
            .unwrap();
        assert_eq!(go.imports.len(), 1);
        assert!(go.declarations.iter().any(
            |d| d.qualified_name == "Server.Start" && d.kind == tarkik_core::SymbolKind::Method
        ));
        assert!(go
            .declarations
            .iter()
            .any(|d| d.name == "Reader" && d.kind == tarkik_core::SymbolKind::Interface));

        let ts = pool
            .parse_source(
                SupportedLanguage::TypeScript,
                r#"
import { join } from "path";
export interface Opts { port: number; }
export type Mode = "dev" | "prod";
export class App {
    run(opts: Opts): void { join("a", "b"); }
}
"#,
            )
            .unwrap();
        assert_eq!(ts.imports.len(), 1);
        assert!(ts
            .declarations
            .iter()
            .any(|d| d.qualified_name == "App.run" && d.kind == tarkik_core::SymbolKind::Method));
        assert!(ts
            .declarations
            .iter()
            .any(|d| d.name == "Opts" && d.kind == tarkik_core::SymbolKind::Interface));

        let tsx = pool
            .parse_source(
                SupportedLanguage::Tsx,
                "export function Banner() { const inner = () => 1; return <div>{inner()}</div>; }\n\
                 export const ArrowCard = ({ title }: { title: string }) => <h1>{title}</h1>;\n\
                 const FetchItems = async () => [];\n",
            )
            .unwrap();
        assert!(tsx.declarations.iter().any(|d| d.name == "Banner"));
        assert!(tsx.declarations.iter().any(|d| {
            d.name == "ArrowCard"
                && d.kind == tarkik_core::SymbolKind::Function
                && d.visibility == tarkik_core::Visibility::Public
        }));
        assert!(tsx.declarations.iter().any(|d| {
            d.name == "FetchItems" && d.is_async && d.visibility == tarkik_core::Visibility::Private
        }));
        assert!(!tsx.declarations.iter().any(|d| d.name == "inner"));

        let js = pool
            .parse_source(
                SupportedLanguage::JavaScript,
                "export function greet(name) { return name; }\n\
                 export const Card = () => null;\n\
                 export const OldFn = function(x) { return x; };\n",
            )
            .unwrap();
        assert!(js.declarations.iter().any(|d| d.name == "greet"));
        assert!(js.declarations.iter().any(|d| d.name == "Card"));
        assert!(js.declarations.iter().any(|d| d.name == "OldFn"));
    }

    #[test]
    fn test_parse_css_and_html_sources() {
        let pool = ParserPool::new(Arc::new(LanguageRegistry::new()));
        let css = pool
            .parse_source(
                SupportedLanguage::Css,
                "@import \"base.css\";\n.card { padding: 1rem; }\n@keyframes spin { from {} to {} }\n",
            )
            .unwrap();
        assert!(css.declarations.iter().any(|d| d.name == ".card"));
        assert!(css.declarations.iter().any(|d| d.name == "spin"));
        assert!(css.imports.iter().any(|i| i.module_path == "base.css"));

        let html = pool
            .parse_source(
                SupportedLanguage::Html,
                "<html><head><link rel=\"stylesheet\" href=\"app.css\" /><script src=\"app.js\"></script></head><body><div id=\"root\">hi</div></body></html>",
            )
            .unwrap();
        assert!(html.declarations.iter().any(|d| d.name == "root"));
        assert!(html.imports.iter().any(|i| i.module_path == "app.css"));
        assert!(html.imports.iter().any(|i| i.module_path == "app.js"));
    }
}
