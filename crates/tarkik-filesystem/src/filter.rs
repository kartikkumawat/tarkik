use serde::{Deserialize, Serialize};
use std::path::Path;

/// Canonical programming, markup, or configuration language classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceLanguage {
    /// Rust source code (`.rs`).
    Rust,
    /// Python source code (`.py`, `.pyi`).
    Python,
    /// JavaScript source code (`.js`, `.mjs`, `.cjs`).
    JavaScript,
    /// TypeScript source code (`.ts`, `.mts`, `.cts`).
    TypeScript,
    /// React TypeScript with JSX (`.tsx`).
    Tsx,
    /// React JavaScript with JSX (`.jsx`).
    Jsx,
    /// Go programming language (`.go`).
    Go,
    /// Java source code (`.java`).
    Java,
    /// C language (`.c`, `.h`).
    C,
    /// C++ language (`.cpp`, `.cc`, `.cxx`, `.hpp`, `.hh`).
    Cpp,
    /// C# language (`.cs`).
    CSharp,
    /// SQL queries and schema definitions (`.sql`).
    Sql,
    /// HTML markup (`.html`, `.htm`).
    Html,
    /// CSS and stylesheet languages (`.css`, `.scss`, `.sass`, `.less`).
    Css,
    /// JSON data and configurations (`.json`, `.jsonc`).
    Json,
    /// YAML configuration (`.yaml`, `.yml`).
    Yaml,
    /// TOML configuration (`.toml`).
    Toml,
    /// Markdown documentation (`.md`, `.markdown`).
    Markdown,
    /// Shell scripting (`.sh`, `.bash`, `.zsh`).
    Shell,
    /// Container build manifests (`Dockerfile`, `Containerfile`).
    Dockerfile,
    /// Unclassified or generic text format.
    Unknown,
}

impl SourceLanguage {
    /// Detect language classification from file extension and filename.
    pub fn from_path(path: &Path) -> Self {
        if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
            let lower_name = file_name.to_ascii_lowercase();
            if lower_name == "dockerfile"
                || lower_name.ends_with(".dockerfile")
                || lower_name == "containerfile"
            {
                return Self::Dockerfile;
            }
        }

        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return Self::Unknown;
        };

        match ext.to_ascii_lowercase().as_str() {
            "rs" => Self::Rust,
            "py" | "pyi" => Self::Python,
            "js" | "mjs" | "cjs" => Self::JavaScript,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" => Self::Tsx,
            "jsx" => Self::Jsx,
            "go" => Self::Go,
            "java" => Self::Java,
            "c" | "h" => Self::C,
            "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Self::Cpp,
            "cs" => Self::CSharp,
            "sql" => Self::Sql,
            "html" | "htm" => Self::Html,
            "css" | "scss" | "sass" | "less" => Self::Css,
            "json" | "jsonc" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            "md" | "markdown" => Self::Markdown,
            "sh" | "bash" | "zsh" => Self::Shell,
            _ => Self::Unknown,
        }
    }

    /// Detect language from script shebang header (`#!/usr/bin/...`).
    pub fn from_shebang(bytes: &[u8]) -> Option<Self> {
        if !bytes.starts_with(b"#!") {
            return None;
        }
        let newline_pos = bytes
            .iter()
            .position(|&b| b == b'\n')
            .unwrap_or(bytes.len());
        let line = String::from_utf8_lossy(&bytes[..newline_pos]).to_ascii_lowercase();

        if line.contains("python") {
            Some(Self::Python)
        } else if line.contains("bash") || line.contains("sh") || line.contains("zsh") {
            Some(Self::Shell)
        } else if line.contains("node") || line.contains("deno") || line.contains("bun") {
            Some(Self::JavaScript)
        } else {
            None
        }
    }

    /// Whether this language represents executable or functional source code.
    pub fn is_code(&self) -> bool {
        matches!(
            self,
            Self::Rust
                | Self::Python
                | Self::JavaScript
                | Self::TypeScript
                | Self::Tsx
                | Self::Jsx
                | Self::Go
                | Self::Java
                | Self::C
                | Self::Cpp
                | Self::CSharp
                | Self::Sql
                | Self::Shell
        )
    }

    /// Whether this language represents configuration or structured data.
    pub fn is_config_or_data(&self) -> bool {
        matches!(self, Self::Json | Self::Yaml | Self::Toml)
    }
}

/// Categorized file type classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceFileType {
    /// Compilable or interpretable source code.
    Code(SourceLanguage),
    /// Structured configuration or manifest.
    Configuration(SourceLanguage),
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

        let mut lang = SourceLanguage::from_path(path);
        if lang == SourceLanguage::Unknown {
            if let Some(bytes) = content_preview {
                if let Some(shebang_lang) = SourceLanguage::from_shebang(bytes) {
                    lang = shebang_lang;
                }
            }
        }

        if lang.is_code() {
            Self::Code(lang)
        } else if lang.is_config_or_data() {
            Self::Configuration(lang)
        } else if lang == SourceLanguage::Markdown {
            Self::Documentation
        } else {
            Self::Unknown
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
            SourceLanguage::from_path(Path::new("src/main.rs")),
            SourceLanguage::Rust
        );
        assert_eq!(
            SourceLanguage::from_path(Path::new("app/server.py")),
            SourceLanguage::Python
        );
        assert_eq!(
            SourceLanguage::from_path(Path::new("ui/app.tsx")),
            SourceLanguage::Tsx
        );
        assert_eq!(
            SourceLanguage::from_path(Path::new("Dockerfile")),
            SourceLanguage::Dockerfile
        );
        assert_eq!(
            SourceLanguage::from_path(Path::new("schema.sql")),
            SourceLanguage::Sql
        );
    }

    #[test]
    fn test_language_detection_from_shebang() {
        let py_script = b"#!/usr/bin/env python3\nprint('hello')";
        assert_eq!(
            SourceLanguage::from_shebang(py_script),
            Some(SourceLanguage::Python)
        );

        let sh_script = b"#!/bin/bash\necho 123";
        assert_eq!(
            SourceLanguage::from_shebang(sh_script),
            Some(SourceLanguage::Shell)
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
}
