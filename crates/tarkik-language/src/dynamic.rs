//! Lazy, cryptographically verified dynamic Tree-sitter grammar loading.
//!
//! Dynamic grammars are stored under `<tarkik_home>/grammars/v<version>/<lang>/<filename>`
//! where `<filename>` is constructed cross-platform using `std::env::consts::DLL_PREFIX`
//! and `std::env::consts::DLL_SUFFIX`.
//!
//! No dynamic libraries are opened at startup. A grammar library is verified against
//! `<tarkik_home>/manifests/v<version>/SHA256SUMS.txt` (and `.sig`) immediately before
//! `libloading::Library::new` is called, and only when a matching file extension is
//! encountered.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use libloading::Library;
use tarkik_core::verify::{verify_cached_artifact_with_pubkey, RELEASE_PUBKEY, TARGET_TRIPLE};
use tree_sitter::{ffi::TSLanguage, Language, LANGUAGE_VERSION, MIN_COMPATIBLE_LANGUAGE_VERSION};

use crate::error::{LanguageError, LanguageResult};

/// Canonical identifier for a dynamically loaded language (e.g. `"go"`, `"typescript"`).
pub type LangId = String;

/// A verified, dynamically loaded Tree-sitter grammar and its backing shared library.
#[derive(Clone)]
pub struct LoadedGrammar {
    language: Language,
    library: Arc<Library>,
}

impl LoadedGrammar {
    /// Returns the Tree-sitter [`Language`] handle.
    #[must_use]
    pub fn language(&self) -> Language {
        self.language.clone()
    }

    /// Returns a shared handle to the underlying [`Library`].
    #[must_use]
    pub fn library(&self) -> Arc<Library> {
        Arc::clone(&self.library)
    }
}

/// Maps a file extension (without leading dot, case-insensitive) to a canonical
/// dynamic grammar language identifier.
///
/// Statically linked languages (Rust, Python) return `None` so they are never
/// routed through dynamic loading.
#[must_use]
pub fn extension_to_lang_id(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "go" => Some("go"),
        "ts" | "mts" | "cts" => Some("typescript"),
        "tsx" => Some("tsx"),
        "js" | "mjs" | "cjs" | "jsx" => Some("javascript"),
        "c" | "h" => Some("c"),
        "cpp" | "cc" | "cxx" | "hpp" | "hxx" => Some("cpp"),
        "java" => Some("java"),
        _ => None,
    }
}

/// Lazy, thread-safe loader and cache for verified dynamic Tree-sitter grammars.
pub struct DynamicGrammarLoader {
    tarkik_home: PathBuf,
    version: String,
    pubkey_b64: String,
    cache: OnceLock<RwLock<HashMap<LangId, LoadedGrammar>>>,
    failed: OnceLock<RwLock<HashMap<LangId, String>>>,
}

impl DynamicGrammarLoader {
    /// Creates a new lazy loader pinned to [`RELEASE_PUBKEY`].
    ///
    /// Does not open any shared libraries or allocate the grammar cache until a
    /// dynamic language is actually requested.
    #[must_use]
    pub fn new(tarkik_home: impl Into<PathBuf>, version: impl Into<String>) -> Self {
        Self::with_pubkey(tarkik_home, version, RELEASE_PUBKEY)
    }

    /// Creates a new lazy loader using an explicit minisign base64 public key.
    #[must_use]
    pub fn with_pubkey(
        tarkik_home: impl Into<PathBuf>,
        version: impl Into<String>,
        pubkey_b64: impl Into<String>,
    ) -> Self {
        Self {
            tarkik_home: tarkik_home.into(),
            version: version.into(),
            pubkey_b64: pubkey_b64.into(),
            cache: OnceLock::new(),
            failed: OnceLock::new(),
        }
    }

    /// Constructs the platform-specific shared library filename for `lang`.
    ///
    /// Examples:
    /// - Windows MSVC: `tree_sitter_go.dll`
    /// - Linux: `libtree_sitter_go.so`
    /// - macOS: `libtree_sitter_go.dylib`
    #[must_use]
    pub fn library_filename(lang: &str) -> String {
        format!(
            "{}tree_sitter_{}{}",
            std::env::consts::DLL_PREFIX,
            lang,
            std::env::consts::DLL_SUFFIX
        )
    }

    /// Returns the expected cached path `<tarkik_home>/grammars/v<ver>/<lang>/<filename>`.
    #[must_use]
    pub fn grammar_path(&self, lang: &str) -> PathBuf {
        self.tarkik_home
            .join("grammars")
            .join(format!("v{}", self.version))
            .join(lang)
            .join(Self::library_filename(lang))
    }

    /// Returns the number of dynamic grammars currently loaded in memory.
    #[must_use]
    pub fn loaded_dynamic_count(&self) -> usize {
        self.cache
            .get()
            .and_then(|lock| lock.read().ok())
            .map(|guard| guard.len())
            .unwrap_or(0)
    }

    /// Lazily verifies and loads the grammar for a file extension (without leading dot).
    pub fn load_for_extension(&self, ext: &str) -> LanguageResult<Language> {
        let lang = extension_to_lang_id(ext)
            .ok_or_else(|| LanguageError::UnsupportedLanguage(ext.to_owned()))?;
        self.load_language(lang)
    }

    /// Lazily verifies and loads the grammar for a filesystem path based on its extension.
    pub fn load_for_path(&self, path: &Path) -> LanguageResult<Language> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .ok_or_else(|| LanguageError::UnsupportedLanguage(path.display().to_string()))?;
        self.load_for_extension(ext)
    }

    /// Lazily verifies and loads the dynamic grammar for canonical language ID `lang`.
    ///
    /// Performs cryptographic manifest + SHA-256 verification immediately before
    /// invoking `libloading::Library::new`, and validates the Tree-sitter ABI version
    /// before caching the `Arc<Library>`.
    pub fn load_language(&self, lang: &str) -> LanguageResult<Language> {
        if let Some(lock) = self.cache.get() {
            if let Ok(guard) = lock.read() {
                if let Some(entry) = guard.get(lang) {
                    return Ok(entry.language());
                }
            }
        }

        if let Some(lock) = self.failed.get() {
            if let Ok(guard) = lock.read() {
                if let Some(reason) = guard.get(lang) {
                    return Err(LanguageError::DynamicLoadError {
                        lang: lang.to_owned(),
                        path: self.grammar_path(lang).display().to_string(),
                        reason: reason.clone(),
                    });
                }
            }
        }

        let filename = Self::library_filename(lang);
        let dll_path = self.grammar_path(lang);

        if let Err(source) = verify_cached_artifact_with_pubkey(
            &self.tarkik_home,
            &self.version,
            TARGET_TRIPLE,
            &filename,
            &dll_path,
            &self.pubkey_b64,
        ) {
            let err = LanguageError::VerificationFailed {
                lang: lang.to_owned(),
                source,
            };
            self.record_failure(lang, err.to_string());
            return Err(err);
        }

        let loaded = match load_verified_library(lang, &dll_path) {
            Ok(loaded) => loaded,
            Err(err) => {
                self.record_failure(lang, err.to_string());
                return Err(err);
            }
        };
        let language = loaded.language();

        let lock = self.cache.get_or_init(|| RwLock::new(HashMap::new()));
        let mut guard = lock.write().map_err(|_| LanguageError::DynamicLoadError {
            lang: lang.to_owned(),
            path: dll_path.display().to_string(),
            reason: "dynamic grammar cache lock poisoned".to_owned(),
        })?;
        guard.entry(lang.to_owned()).or_insert(loaded);

        Ok(language)
    }

    fn record_failure(&self, lang: &str, reason: String) {
        let lock = self.failed.get_or_init(|| RwLock::new(HashMap::new()));
        if let Ok(mut guard) = lock.write() {
            guard.entry(lang.to_owned()).or_insert(reason);
        }
    }
}

#[allow(unsafe_code)]
fn load_verified_library(lang: &str, dll_path: &Path) -> LanguageResult<LoadedGrammar> {
    let path_str = dll_path.display().to_string();

    // SAFETY:
    // 1. `dll_path` has just passed Ed25519 minisign manifest + constant-time SHA-256 verification.
    // 2. The returned `Library` is wrapped in `Arc<Library>` and retained inside `LoadedGrammar`
    //    for the lifetime of all `Language` handles derived from it.
    let library = Arc::new(unsafe { Library::new(dll_path) }.map_err(|err| {
        LanguageError::DynamicLoadError {
            lang: lang.to_owned(),
            path: path_str.clone(),
            reason: err.to_string(),
        }
    })?);

    let primary_symbol = format!("tarkik_grammar_{lang}");
    let fallback_symbol = format!("tree_sitter_{lang}");

    // SAFETY:
    // 1. `library` is valid and pinned in memory by `Arc<Library>`.
    // 2. Tarkik grammar cdylibs export `extern "C" fn tarkik_grammar_<lang>() -> *const TSLanguage`,
    //    while upstream Tree-sitter shared libraries export `tree_sitter_<lang>()`.
    let (symbol_name, symbol): (
        String,
        libloading::Symbol<'_, unsafe extern "C" fn() -> *const TSLanguage>,
    ) = if let Ok(sym) = unsafe { library.get(primary_symbol.as_bytes()) } {
        (primary_symbol, sym)
    } else {
        let sym = unsafe { library.get(fallback_symbol.as_bytes()) }.map_err(|err| {
            LanguageError::DynamicLoadError {
                lang: lang.to_owned(),
                path: path_str.clone(),
                reason: format!("missing symbol '{primary_symbol}' or '{fallback_symbol}': {err}"),
            }
        })?;
        (fallback_symbol, sym)
    };

    // SAFETY:
    // 1. `symbol` points to the verified grammar's `tree_sitter_<lang>` entry point taking no arguments.
    // 2. Returned pointer is checked for null before constructing `Language`.
    let raw_lang = unsafe { symbol() };
    if raw_lang.is_null() {
        return Err(LanguageError::DynamicLoadError {
            lang: lang.to_owned(),
            path: path_str,
            reason: format!("symbol '{symbol_name}' returned a null TSLanguage pointer"),
        });
    }

    // SAFETY:
    // 1. `raw_lang` is non-null and points to static grammar metadata inside `library`.
    // 2. `library` is stored alongside `language` in `LoadedGrammar`.
    let language = unsafe { Language::from_raw(raw_lang) };
    let abi_version = language.version();
    if !(MIN_COMPATIBLE_LANGUAGE_VERSION..=LANGUAGE_VERSION).contains(&abi_version) {
        return Err(LanguageError::IncompatibleAbiVersion {
            lang: lang.to_owned(),
            version: abi_version,
            min: MIN_COMPATIBLE_LANGUAGE_VERSION,
            max: LANGUAGE_VERSION,
        });
    }

    Ok(LoadedGrammar { language, library })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::LanguageRegistry;
    use crate::supported::SupportedLanguage;
    use tarkik_core::verify::VerifyError;

    const TEST_PUBKEY: &str = "RWRUQVJLSUswMbK9WcR9FRX+lxbpN4rhAHWEy95ce4DV25gZUjcUufXL";
    const VALID_PAYLOAD: &[u8] = b"valid-signed-tree-sitter-go-grammar-payload";

    const TEST_MANIFEST: &str = "\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/x86_64-pc-windows-msvc/tree_sitter_go.dll\n\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/aarch64-pc-windows-msvc/tree_sitter_go.dll\n\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/x86_64-unknown-linux-gnu/libtree_sitter_go.so\n\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/aarch64-unknown-linux-gnu/libtree_sitter_go.so\n\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/x86_64-apple-darwin/libtree_sitter_go.dylib\n\
5f43dc11e36d1c372ea70246998a86fb09fae9fd8698e8fdbd7b5288d0db32ce  inner/aarch64-apple-darwin/libtree_sitter_go.dylib\n";

    const TEST_SIG: &str = "\
untrusted comment: signature from tarkik dynamic grammar test key
RURUQVJLSUswMX55Hu3mcTG43IjXDzZxQSbbZONwz6rcDfF/EsoLzXiUyvkI0cDH8KVV2NU1CwZ1lNm/zwYbY4gYiCUOlzmTZgo=
trusted comment: tarkik:v0.2.0
Fgi959YO6RefmrL3s08zwf+jlZqCVHyPT54tTC/Y/0uouxCsIBS1lu4ZbTsPBHRm+FbOhpxI8RFZ7/c51981CA==
";

    fn setup_cached_go_grammar(tarkik_home: &Path, version: &str, payload: &[u8]) -> PathBuf {
        let manifest_dir = tarkik_home.join("manifests").join(format!("v{version}"));
        std::fs::create_dir_all(&manifest_dir).expect("create manifest dir");
        std::fs::write(manifest_dir.join("SHA256SUMS.txt"), TEST_MANIFEST).expect("write manifest");
        std::fs::write(manifest_dir.join("SHA256SUMS.txt.sig"), TEST_SIG).expect("write sig");

        let grammar_dir = tarkik_home
            .join("grammars")
            .join(format!("v{version}"))
            .join("go");
        std::fs::create_dir_all(&grammar_dir).expect("create grammar dir");
        let dll_path = grammar_dir.join(DynamicGrammarLoader::library_filename("go"));
        std::fs::write(&dll_path, payload).expect("write cached grammar");
        dll_path
    }

    #[test]
    fn test_5_tampered_local_cache_dll_refuses_load() {
        let temp = tempfile::tempdir().expect("tempdir");
        let dll_path = setup_cached_go_grammar(temp.path(), "0.2.0", VALID_PAYLOAD);

        // Confirm the untampered cached file passes cryptographic verification.
        verify_cached_artifact_with_pubkey(
            temp.path(),
            "0.2.0",
            TARGET_TRIPLE,
            &DynamicGrammarLoader::library_filename("go"),
            &dll_path,
            TEST_PUBKEY,
        )
        .expect("untampered cached grammar should verify against signed manifest");

        // Flip 1 byte in the cached DLL.
        let mut tampered = std::fs::read(&dll_path).expect("read cached grammar");
        tampered[0] ^= 0x01;
        std::fs::write(&dll_path, &tampered).expect("write tampered grammar");

        let loader = DynamicGrammarLoader::with_pubkey(temp.path(), "0.2.0", TEST_PUBKEY);
        let registry = LanguageRegistry::with_dynamic_loader(loader);
        assert_eq!(registry.loaded_dynamic_count(), 0);

        let err = registry
            .load_dynamic_for_path(Path::new("cmd/main.go"))
            .expect_err("tampered cached DLL must be rejected before Library::new");

        assert!(
            matches!(
                err,
                LanguageError::VerificationFailed {
                    ref lang,
                    source: VerifyError::ChecksumMismatch { .. },
                } if lang == "go"
            ),
            "expected VerificationFailed(ChecksumMismatch) for 'go', got: {err:?}"
        );
        assert_eq!(registry.loaded_dynamic_count(), 0);
    }

    #[test]
    fn test_6_lazy_grammar_zero_overhead() {
        let temp = tempfile::tempdir().expect("tempdir");
        let _dll_path = setup_cached_go_grammar(temp.path(), "0.2.0", VALID_PAYLOAD);

        let loader = DynamicGrammarLoader::with_pubkey(temp.path(), "0.2.0", TEST_PUBKEY);
        let registry = LanguageRegistry::with_dynamic_loader(loader);

        // Zero DLLs opened at startup.
        assert_eq!(registry.loaded_dynamic_count(), 0);

        // Statically linked Rust and Python resolve without opening any dynamic grammar.
        let rust_adapter = registry
            .get_for_path(Path::new("src/lib.rs"))
            .expect("rust adapter should be statically linked");
        assert_eq!(rust_adapter.language(), SupportedLanguage::Rust);
        assert!(registry
            .load_dynamic_for_path(Path::new("src/lib.rs"))
            .expect("rust path should not fail")
            .is_none());

        let python_adapter = registry
            .get_for_path(Path::new("app/main.py"))
            .expect("python adapter should be statically linked");
        assert_eq!(python_adapter.language(), SupportedLanguage::Python);
        assert!(registry
            .load_dynamic_for_path(Path::new("app/main.py"))
            .expect("python path should not fail")
            .is_none());

        // Still zero dynamic grammars loaded after scanning/loading Rust and Python.
        assert_eq!(registry.loaded_dynamic_count(), 0);
    }
}
