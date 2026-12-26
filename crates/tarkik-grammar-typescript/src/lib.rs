//! Dynamic Tree-sitter TypeScript grammar shared library for Tarkik Engine.

use tree_sitter::ffi::TSLanguage;

/// Non-colliding wrapper keeping upstream C `tree_sitter_typescript` linked in the cdylib.
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn tarkik_grammar_typescript() -> *const TSLanguage {
    let ctor = tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into_raw();
    // SAFETY: `LANGUAGE_TYPESCRIPT.into_raw()` yields the upstream C `tree_sitter_typescript` constructor returning `*const TSLanguage`.
    unsafe { ctor().cast::<TSLanguage>() }
}
