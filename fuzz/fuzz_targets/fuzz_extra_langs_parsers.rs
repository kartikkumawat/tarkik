#![no_main]

use std::path::Path;
use std::sync::Arc;

use libfuzzer_sys::fuzz_target;
use tarkik_analyzer::extract_symbol_occ_digests_with_registry;
use tarkik_language::{LanguageRegistry, SupportedLanguage};
use tarkik_parser::{extract_function_cfgs, extract_function_dfgs, ParserPool};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }
    let (lang, rel_path) = match data[0] % 6 {
        0 => (SupportedLanguage::Python, "fuzz.py"),
        1 => (SupportedLanguage::Rust, "fuzz.rs"),
        2 => (SupportedLanguage::Go, "fuzz.go"),
        3 => (SupportedLanguage::TypeScript, "fuzz.ts"),
        4 => (SupportedLanguage::Tsx, "fuzz.tsx"),
        _ => (SupportedLanguage::JavaScript, "fuzz.js"),
    };
    let payload = &data[1..];
    let Ok(source) = std::str::from_utf8(payload) else {
        return;
    };

    let registry = Arc::new(LanguageRegistry::new());
    let _ = registry.get_for_path(Path::new(rel_path));
    let pool = ParserPool::new(Arc::clone(&registry));

    let _ = pool.parse_source(lang, source);
    let _ = extract_function_cfgs(lang, payload);
    let _ = extract_function_dfgs(lang, payload);
    let _ = extract_symbol_occ_digests_with_registry(&registry, Path::new(rel_path), payload);
});
