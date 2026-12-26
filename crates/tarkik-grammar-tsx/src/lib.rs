//! Dynamic Tree-sitter TSX grammar shared library for Tarkik Engine.

use tree_sitter::ffi::TSLanguage;

/// Non-colliding wrapper keeping upstream C `tree_sitter_tsx` linked in the cdylib.
#[no_mangle]
#[allow(unsafe_code)]
pub extern "C" fn tarkik_grammar_tsx() -> *const TSLanguage {
    let ctor = tree_sitter_typescript::LANGUAGE_TSX.into_raw();
    // SAFETY: `LANGUAGE_TSX.into_raw()` yields the upstream C `tree_sitter_tsx` constructor returning `*const TSLanguage`.
    unsafe { ctor().cast::<TSLanguage>() }
}
