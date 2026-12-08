use serde::{Deserialize, Serialize};
use std::path::Path;
pub use tokei::LanguageType;

/// Canonical programming, markup, or configuration language classification.
///
/// Re-exports [`tokei::LanguageType`], supporting over 150+ programming languages
/// identified via compile-time optimized lookup tables.
pub type SourceLanguage = tokei::LanguageType;

/// Extension methods for classifying programming language roles.
pub trait LanguageTypeExt {
    /// Whether this language represents executable or functional source code.
    fn is_code(&self) -> bool;

    /// Whether this language represents configuration or structured data.
    fn is_config_or_data(&self) -> bool;

    /// Whether this language represents documentation or markup.
    fn is_documentation(&self) -> bool;
}

impl LanguageTypeExt for LanguageType {
    fn is_code(&self) -> bool {
        !self.is_config_or_data() && !self.is_documentation()
    }

    fn is_config_or_data(&self) -> bool {
        matches!(
            *self,
            LanguageType::Json
                | LanguageType::Yaml
                | LanguageType::Toml
                | LanguageType::Xml
                | LanguageType::Ini
                | LanguageType::RON
                | LanguageType::Dhall
                | LanguageType::Cue
                | LanguageType::Hcl
        )
    }

    fn is_documentation(&self) -> bool {
        self.is_literate()
            || matches!(
                *self,
                LanguageType::Markdown
                    | LanguageType::AsciiDoc
                    | LanguageType::Org
                    | LanguageType::Tex
            )
    }
}

/// Extracts a filename extension slice from raw encoded filename bytes matching
/// `std::path::Path::extension()` semantics:
/// dotfiles (`rposition == Some(0)`, e.g. `.rs`, `.gitignore`) and trailing dots
/// (`rposition == Some(len - 1)`) have NO extension (`None`).
#[inline]
pub fn extension_from_encoded_bytes(file_name_bytes: &[u8]) -> Option<&[u8]> {
    let dot_pos = file_name_bytes.iter().rposition(|&b| b == b'.')?;
    if dot_pos == 0 || dot_pos + 1 >= file_name_bytes.len() {
        return None;
    }
    Some(&file_name_bytes[dot_pos + 1..])
}

/// Checks if raw encoded filename bytes represent a case-insensitive sensitive secret extension.
#[inline]
pub fn is_secret_extension_bytes(file_name_bytes: &[u8]) -> bool {
    let Some(ext) = extension_from_encoded_bytes(file_name_bytes) else {
        return false;
    };
    const SECRET_EXTS: &[&[u8]] = &[
        b"pem",
        b"key",
        b"pfx",
        b"p12",
        b"pkcs12",
        b"keystore",
        b"kdbx",
        b"ovpn",
        b"secret",
        b"token",
    ];
    SECRET_EXTS.iter().any(|s| ext.eq_ignore_ascii_case(s))
}

/// High-performance programming language and file type detection powered by `tokei`.
pub struct LanguageDetector;

impl LanguageDetector {
    /// Identify programming language by file extension.
    ///
    /// Uses compile-time generated branch/jump tables for O(1) zero-allocation lookup.
    /// Supports over 150+ extensions (e.g., "rs", "py", "ts", "tsx", "go", "cpp", "c", etc.).
    #[inline]
    pub fn from_extension(extension: &str) -> Option<LanguageType> {
        let clean_ext = extension.strip_prefix('.').unwrap_or(extension);
        LanguageType::from_file_extension(clean_ext)
    }

    /// Identify programming language from a file path.
    ///
    /// Considers special filenames (`Dockerfile`, `CMakeLists.txt`, `Makefile`, `Justfile`),
    /// compound extensions, standard file extensions, and fallback shebangs.
    #[inline]
    pub fn from_path<P: AsRef<Path>>(path: P) -> Option<LanguageType> {
        LanguageType::from_path(path, &tokei::Config::default())
    }

    /// Identify programming language from script shebang bytes (`#!/usr/bin/...`).
    pub fn from_shebang(bytes: &[u8]) -> Option<LanguageType> {
        if !bytes.starts_with(b"#!") {
            return None;
        }
        let newline_pos = bytes
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(bytes.len());
        let first_line = match std::str::from_utf8(&bytes[..newline_pos]) {
            Ok(s) => s.trim(),
            Err(_) => return None,
        };

        let mut words = first_line.split_whitespace();
        let first_word = words.next()?;

        match first_word {
            "#!/bin/bash" => Some(LanguageType::Bash),
            "#!/bin/sh" => Some(LanguageType::Sh),
            "#!/bin/zsh" => Some(LanguageType::Zsh),
            "#!/bin/fish" => Some(LanguageType::Fish),
            "#!/usr/bin/env" => {
                let env_cmd = words.next()?;
                if env_cmd.starts_with("python") {
                    Some(LanguageType::Python)
                } else if env_cmd.starts_with("bash") {
                    Some(LanguageType::Bash)
                } else if env_cmd.starts_with("sh") {
                    Some(LanguageType::Sh)
                } else if env_cmd.starts_with("node")
                    || env_cmd.starts_with("bun")
                    || env_cmd.starts_with("deno")
                {
                    Some(LanguageType::JavaScript)
                } else if env_cmd.starts_with("perl") {
                    Some(LanguageType::Perl)
                } else if env_cmd.starts_with("ruby") {
                    Some(LanguageType::Ruby)
                } else {
                    None
                }
            }
            _ => {
                if first_word.contains("python") {
                    Some(LanguageType::Python)
                } else if first_word.contains("bash") {
                    Some(LanguageType::Bash)
                } else if first_word.contains("sh") {
                    Some(LanguageType::Sh)
                } else {
                    None
                }
            }
        }
    }

    /// Detect language with full heuristic cascading: path, extension, and content preview.
    pub fn detect(path: &Path, content_preview: Option<&[u8]>) -> Option<LanguageType> {
        if let Some(lang) = Self::from_path(path) {
            return Some(lang);
        }
        if let Some(bytes) = content_preview {
            if let Some(shebang_lang) = Self::from_shebang(bytes) {
                return Some(shebang_lang);
            }
        }
        None
    }
}

/// Categorized file type classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceFileType {
    /// Compilable or interpretable source code.
    Code(LanguageType),
    /// Structured configuration or manifest.
    Configuration(LanguageType),
    /// Human-readable documentation or specifications.
    Documentation,
    /// Binary executable, library, or compiled asset.
    Binary,
    /// Sensitive secret, token, or private key file.
    Secret,
    /// Generic or unclassified text file.
    Unknown,
}

impl SourceFileType {
    /// Classify a file given its path, size, and optional byte preview.
    pub fn classify(path: &Path, content_preview: Option<&[u8]>) -> Self {
        if SecretDetector::is_secret_path(path) {
            return Self::Secret;
        }

        if let Some(bytes) = content_preview {
            if BinaryDetector::is_binary(bytes) {
                return Self::Binary;
            }
            if SecretDetector::contains_secret_patterns(bytes) {
                return Self::Secret;
            }
        }

        let lang = LanguageDetector::detect(path, content_preview);

        match lang {
            Some(l) if l.is_documentation() => Self::Documentation,
            Some(l) if l.is_config_or_data() => Self::Configuration(l),
            Some(l) => Self::Code(l),
            None => Self::Unknown,
        }
    }
}

/// High-speed heuristics and magic number matching to detect compiled or non-text binaries.
pub struct BinaryDetector;

impl BinaryDetector {
    /// Checks whether the byte slice represents binary data rather than UTF-8 source code.
    ///
    /// Examines known magic headers and scans up to the first 8 KB for null bytes (`\0`).
    pub fn is_binary(bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            return false;
        }

        // 1. Magic number checks
        if bytes.len() >= 4 {
            match &bytes[..4] {
                // ELF executable / shared object
                [0x7f, b'E', b'L', b'F'] => return true,
                // ZIP, JAR, APK, DOCX
                [0x50, 0x4b, 0x03, 0x04] => return true,
                // PDF
                [b'%', b'P', b'D', b'F'] => return true,
                // WebAssembly
                [0x00, 0x61, 0x73, 0x6d] => return true,
                // Java bytecode / Mach-O universal
                [0xca, 0xfe, 0xba, 0xbe] => return true,
                // Mach-O 32/64-bit binaries
                [0xfe, 0xed, 0xfa, 0xce]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xcf, 0xfa, 0xed, 0xfe] => return true,
                // Parquet
                [b'P', b'A', b'R', b'1'] => return true,
                // Zstandard frame
                [0x28, 0xb5, 0x2f, 0xfd] => return true,
                _ => {}
            }
        }

        if bytes.len() >= 2 {
            match &bytes[..2] {
                // Windows PE executable (MZ)
                [0x4d, 0x5a] => return true,
                // GZIP compressed
                [0x1f, 0x8b] => return true,
                _ => {}
            }
        }

        if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return true;
        }

        if bytes.len() >= 3 && bytes.starts_with(b"\xff\xd8\xff") {
            return true;
        }

        if bytes.len() >= 16 && bytes.starts_with(b"SQLite format 3\0") {
            return true;
        }

        // 2. Scan first 8192 bytes for null byte presence
        let inspect_len = bytes.len().min(8192);
        bytes[..inspect_len].contains(&0)
    }
}

/// Identifies secret configuration files, private keys, and credential tokens.
pub struct SecretDetector;

impl SecretDetector {
    /// Checks if a file path matches known secret patterns.
    pub fn is_secret_path(path: &Path) -> bool {
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };

        let lower = file_name.to_ascii_lowercase();

        // Exact names or prefixes
        if lower == ".env"
            || lower.starts_with(".env.")
            || lower == "id_rsa"
            || lower == "id_ed25519"
            || lower == "id_ecdsa"
            || lower == "id_dsa"
            || lower == "credentials.json"
            || lower == "client_secret.json"
            || lower.starts_with("service-account")
            || lower.starts_with("service_account")
        {
            return true;
        }

        // Extensions
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            match ext.to_ascii_lowercase().as_str() {
                "pem" | "key" | "pfx" | "p12" | "pkcs12" | "keystore" | "kdbx" | "ovpn"
                | "secret" | "token" => return true,
                _ => {}
            }
        }

        false
    }

    /// Inspects content bytes for high-confidence credential or token patterns.
    pub fn contains_secret_patterns(bytes: &[u8]) -> bool {
        // Fast search without regex dependency
        let inspect_len = bytes.len().min(16384);
        let preview = String::from_utf8_lossy(&bytes[..inspect_len]);

        // Private key headers
        if preview.contains("-----BEGIN ") && preview.contains("PRIVATE KEY-----") {
            return true;
        }

        // AWS Access Key ID (AKIA + 16 uppercase alphanumerics)
        if let Some(idx) = preview.find("AKIA") {
            let slice = &preview[idx..];
            if slice.len() >= 20 {
                let id = &slice[4..20];
                if id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() && c.is_ascii_uppercase())
                {
                    return true;
                }
            }
        }

        // GitHub personal access token (ghp_ + 36 characters)
        if preview.contains("ghp_") || preview.contains("github_pat_") {
            return true;
        }

        // Slack API tokens
        if preview.contains("xoxb-") || preview.contains("xoxp-") || preview.contains("xoxa-") {
            return true;
        }

        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_language_detection_by_extension_and_filename() {
        assert_eq!(
            LanguageDetector::from_extension("rs"),
            Some(LanguageType::Rust)
        );
        assert_eq!(
            LanguageDetector::from_extension(".py"),
            Some(LanguageType::Python)
        );
        assert_eq!(
            LanguageDetector::from_extension("tsx"),
            Some(LanguageType::Tsx)
        );
        assert_eq!(
            LanguageDetector::from_extension("go"),
            Some(LanguageType::Go)
        );
        assert_eq!(
            LanguageDetector::from_extension("cpp"),
            Some(LanguageType::Cpp)
        );
        assert_eq!(
            LanguageDetector::from_extension("zig"),
            Some(LanguageType::Zig)
        );
        assert_eq!(
            LanguageDetector::from_extension("kt"),
            Some(LanguageType::Kotlin)
        );
        assert_eq!(
            LanguageDetector::from_extension("swift"),
            Some(LanguageType::Swift)
        );

        assert_eq!(
            LanguageDetector::from_path(Path::new("src/main.rs")),
            Some(LanguageType::Rust)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("app/server.py")),
            Some(LanguageType::Python)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("ui/app.tsx")),
            Some(LanguageType::Tsx)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("Dockerfile")),
            Some(LanguageType::Dockerfile)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("schema.sql")),
            Some(LanguageType::Sql)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("CMakeLists.txt")),
            Some(LanguageType::CMake)
        );
        assert_eq!(
            LanguageDetector::from_path(Path::new("Makefile")),
            Some(LanguageType::Makefile)
        );
    }

    #[test]
    fn test_language_classification_roles() {
        assert!(LanguageType::Rust.is_code());
        assert!(LanguageType::Python.is_code());
        assert!(LanguageType::Go.is_code());

        assert!(LanguageType::Json.is_config_or_data());
        assert!(LanguageType::Yaml.is_config_or_data());
        assert!(LanguageType::Toml.is_config_or_data());

        assert!(LanguageType::Markdown.is_documentation());
        assert!(LanguageType::AsciiDoc.is_documentation());
    }

    #[test]
    fn test_language_detection_from_shebang() {
        let py_script = b"#!/usr/bin/env python3\nprint('hello')";
        assert_eq!(
            LanguageDetector::from_shebang(py_script),
            Some(LanguageType::Python)
        );

        let sh_script = b"#!/bin/bash\necho 123";
        assert_eq!(
            LanguageDetector::from_shebang(sh_script),
            Some(LanguageType::Bash)
        );
    }

    #[test]
    fn test_binary_detection_heuristics() {
        // Plain text
        assert!(!BinaryDetector::is_binary(b"fn calculate() -> i32 { 42 }"));

        // ELF magic
        assert!(BinaryDetector::is_binary(&[
            0x7f, b'E', b'L', b'F', 0x02, 0x01
        ]));

        // Null byte in content
        assert!(BinaryDetector::is_binary(b"some text\0with null"));
    }

    #[test]
    fn test_secret_detection() {
        assert!(SecretDetector::is_secret_path(Path::new(".env.production")));
        assert!(SecretDetector::is_secret_path(Path::new(
            "certs/private.key"
        )));
        assert!(SecretDetector::is_secret_path(Path::new("id_ed25519")));
        assert!(!SecretDetector::is_secret_path(Path::new("src/main.rs")));

        let pem_content =
            b"-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA...\n-----END RSA PRIVATE KEY-----";
        assert!(SecretDetector::contains_secret_patterns(pem_content));

        let clean_content = b"pub const TIMEOUT: u64 = 5000;";
        assert!(!SecretDetector::contains_secret_patterns(clean_content));
    }

    #[test]
    fn test_extension_from_encoded_bytes_edge_cases() {
        assert_eq!(extension_from_encoded_bytes(b"main.rs"), Some(&b"rs"[..]));
        assert_eq!(extension_from_encoded_bytes(b"MAIN.RS"), Some(&b"RS"[..]));
        assert!(is_secret_extension_bytes(b"CERT.PEM"));
        // Dotfiles and trailing dots must return None
        assert_eq!(extension_from_encoded_bytes(b".rs"), None);
        assert_eq!(extension_from_encoded_bytes(b".gitignore"), None);
        assert_eq!(extension_from_encoded_bytes(b"trailing."), None);
        assert_eq!(extension_from_encoded_bytes(b"Makefile"), None);
    }
}
