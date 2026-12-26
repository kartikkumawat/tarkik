//! Dynamic Tree-sitter JavaScript grammar shared library for Tarkik Engine.

use tree_sitter::ffi::TSLanguage;

/// Non-colliding wrapper keeping upstream C `tree_sitter_javascript` linked in the cdylib.
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn tarkik_grammar_javascript() -> *const TSLanguage {
    let ctor = tree_sitter_javascript::LANGUAGE.into_raw();
    // SAFETY: `LANGUAGE.into_raw()` yields the upstream C `tree_sitter_javascript` constructor returning `*const TSLanguage`.
    unsafe { ctor().cast::<TSLanguage>() }
}
