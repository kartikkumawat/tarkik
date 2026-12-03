//! Offline cryptographic manifest and artifact verification.
//!
//! Provides:
//! - Compile-time [`TARGET_TRIPLE`] and pinned [`RELEASE_PUBKEY`]
//! - Streaming [`Sha256Hasher`] and bounded [`copy_and_hash_limited`]
//! - Strict minisign verification ([`verify_manifest_bytes`]) with prehashed
//!   signature enforcement and exact `tarkik:v<version>` trusted-comment checks
//! - Constant-time 32-byte digest comparison ([`constant_time_eq_32`])
//! - Offline cached artifact verification ([`verify_cached_artifact`])

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use minisign_verify::{PublicKey, Signature};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Target triple captured at compile time from Cargo's `TARGET` env var.
pub const TARGET_TRIPLE: &str = env!("TARKIK_TARGET_TRIPLE");

/// Pinned minisign Ed25519 release public key (base64-encoded).
///
/// Replace with the production release signing key before cutting a release;
/// tests may pass an explicit key to [`verify_manifest_bytes`] or
/// [`verify_cached_artifact_with_pubkey`].
pub const RELEASE_PUBKEY: &str = "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

/// Errors returned during manifest or artifact verification.
#[derive(Debug, Error)]
pub enum VerifyError {
    /// Underlying I/O error while reading or copying data.
    #[error("I/O error during verification: {0}")]
    Io(#[from] std::io::Error),

    /// Streamed payload exceeded the configured byte limit.
    #[error("payload exceeds maximum allowed size of {max_bytes} bytes")]
    PayloadTooLarge {
        /// Maximum permitted payload size in bytes.
        max_bytes: u64,
    },

    /// Public key string could not be parsed as a valid minisign public key.
    #[error("invalid minisign public key: {0}")]
    InvalidPublicKey(String),

    /// Signature bytes were not valid UTF-8 or could not be decoded as minisign.
    #[error("invalid minisign signature: {0}")]
    InvalidSignature(String),

    /// Cryptographic signature verification failed (including legacy non-prehashed rejections).
    #[error("signature verification failed: {0}")]
    SignatureVerificationFailed(String),

    /// Signature `trusted_comment` did not contain the exact `tarkik:v<version>` token.
    #[error("trusted comment mismatch: expected token '{expected}', got '{actual}'")]
    UntrustedCommentMismatch {
        /// Expected version token (`tarkik:v<version>`).
        expected: String,
        /// Actual `trusted_comment` from the signature.
        actual: String,
    },

    /// `SHA256SUMS.txt` was not valid UTF-8.
    #[error("manifest is not valid UTF-8: {0}")]
    InvalidManifestUtf8(#[from] std::str::Utf8Error),

    /// A line in `SHA256SUMS.txt` was malformed.
    #[error("malformed manifest line {line}: {reason}")]
    MalformedManifestLine {
        /// 1-based line number in `SHA256SUMS.txt`.
        line: usize,
        /// Description of the parse failure.
        reason: String,
    },

    /// `SHA256SUMS.txt` contained duplicate entries for the same normalized path.
    #[error("duplicate manifest entry for path '{path}'")]
    DuplicateManifestEntry {
        /// Normalized relative path that appeared more than once.
        path: String,
    },

    /// Expected artifact key was not found in the verified manifest.
    #[error("artifact '{key}' not found in manifest")]
    ArtifactNotFound {
        /// Expected manifest key (`inner/<target_triple>/<filename>`).
        key: String,
    },

    /// Computed SHA-256 digest of the artifact did not match the manifest.
    #[error("checksum mismatch for '{key}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        /// Manifest key of the checked artifact.
        key: String,
        /// Expected lowercase hex digest from the manifest.
        expected: String,
        /// Actual computed lowercase hex digest.
        actual: String,
    },
}

/// Streaming SHA-256 hasher.
#[derive(Debug, Clone, Default)]
pub struct Sha256Hasher {
    inner: Sha256,
}

impl Sha256Hasher {
    /// Creates a new [`Sha256Hasher`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Sha256::new(),
        }
    }

    /// Feeds a chunk of bytes into the hasher.
    pub fn update(&mut self, data: &[u8]) {
        self.inner.update(data);
    }

    /// Finalizes the hash and returns the 32-byte SHA-256 digest.
    #[must_use]
    pub fn finalize(self) -> [u8; 32] {
        self.inner.finalize().into()
    }
}

/// Copies bytes from `reader` to `writer` while computing a streaming SHA-256 digest,
/// enforcing a strict `max_bytes` upper bound.
///
/// Uses `Read::take(max_bytes.saturating_add(1))` so any payload exceeding `max_bytes`
/// is detected immediately and rejected with [`VerifyError::PayloadTooLarge`].
pub fn copy_and_hash_limited<R: Read, W: Write>(
    reader: R,
    mut writer: W,
    max_bytes: u64,
) -> Result<(u64, [u8; 32]), VerifyError> {
    let mut limited = reader.take(max_bytes.saturating_add(1));
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0u8; 16 * 1024];
    let mut total_written: u64 = 0;

    loop {
        let n = limited.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total_written = total_written.saturating_add(n as u64);
        if total_written > max_bytes {
            return Err(VerifyError::PayloadTooLarge { max_bytes });
        }
        hasher.update(&buf[..n]);
        writer.write_all(&buf[..n])?;
    }

    Ok((total_written, hasher.finalize()))
}

/// A cryptographically verified `SHA256SUMS.txt` manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedManifest {
    /// Normalized relative paths (`/`-separated) mapped to 32-byte SHA-256 digests.
    pub entries: HashMap<String, [u8; 32]>,
    /// Verified `trusted_comment` string from the minisign signature.
    pub trusted_comment: String,
}

impl VerifiedManifest {
    /// Looks up a digest by normalized relative path.
    #[must_use]
    pub fn get(&self, path: &str) -> Option<&[u8; 32]> {
        self.entries.get(path)
    }
}

/// Compares two 32-byte SHA-256 digests in constant time.
#[inline(never)]
#[must_use]
pub fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff: u8 = 0;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    std::hint::black_box(diff) == 0
}

/// Verifies `manifest` against `sig` using `pubkey_b64`, enforces an exact
/// `tarkik:v{expected_version}` token in `trusted_comment`, and strictly parses
/// `SHA256SUMS.txt` entries.
pub fn verify_manifest_bytes(
    manifest: &[u8],
    sig: &[u8],
    pubkey_b64: &str,
    expected_version: &str,
) -> Result<VerifiedManifest, VerifyError> {
    let public_key = PublicKey::from_base64(pubkey_b64)
        .map_err(|e| VerifyError::InvalidPublicKey(e.to_string()))?;

    let sig_str =
        std::str::from_utf8(sig).map_err(|e| VerifyError::InvalidSignature(e.to_string()))?;
    let signature =
        Signature::decode(sig_str).map_err(|e| VerifyError::InvalidSignature(e.to_string()))?;

    // `allow_legacy = false` rejects legacy non-prehashed signatures.
    public_key
        .verify(manifest, &signature, false)
        .map_err(|e| VerifyError::SignatureVerificationFailed(e.to_string()))?;

    let expected_token = format!("tarkik:v{expected_version}");
    let trusted_comment = signature.trusted_comment();
    if !trusted_comment
        .split_whitespace()
        .any(|tok| tok == expected_token)
    {
        return Err(VerifyError::UntrustedCommentMismatch {
            expected: expected_token,
            actual: trusted_comment.to_owned(),
        });
    }

    let manifest_str = std::str::from_utf8(manifest)?;
    let entries = parse_sha256sums(manifest_str)?;

    Ok(VerifiedManifest {
        entries,
        trusted_comment: trusted_comment.to_owned(),
    })
}

/// Verifies a cached artifact at `file_path` against the signed manifest stored at
/// `<tarkik_home>/manifests/v<version>/SHA256SUMS.txt` and `.sig` using [`RELEASE_PUBKEY`].
pub fn verify_cached_artifact(
    tarkik_home: &Path,
    version: &str,
    target_triple: &str,
    filename: &str,
    file_path: &Path,
) -> Result<(), VerifyError> {
    verify_cached_artifact_with_pubkey(
        tarkik_home,
        version,
        target_triple,
        filename,
        file_path,
        RELEASE_PUBKEY,
    )
}

/// Verifies a cached artifact using an explicit minisign base64 public key.
pub fn verify_cached_artifact_with_pubkey(
    tarkik_home: &Path,
    version: &str,
    target_triple: &str,
    filename: &str,
    file_path: &Path,
    pubkey_b64: &str,
) -> Result<(), VerifyError> {
    let manifest_dir = tarkik_home.join("manifests").join(format!("v{version}"));
    let manifest_bytes = std::fs::read(manifest_dir.join("SHA256SUMS.txt"))?;
    let sig_bytes = std::fs::read(manifest_dir.join("SHA256SUMS.txt.sig"))?;

    let verified = verify_manifest_bytes(&manifest_bytes, &sig_bytes, pubkey_b64, version)?;
    let key = format!("inner/{target_triple}/{filename}");
    let expected_digest = verified
        .get(&key)
        .ok_or_else(|| VerifyError::ArtifactNotFound { key: key.clone() })?;

    let actual_digest = hash_file_sha256(file_path)?;
    if !constant_time_eq_32(expected_digest, &actual_digest) {
        return Err(VerifyError::ChecksumMismatch {
            key,
            expected: encode_hex_32(expected_digest),
            actual: encode_hex_32(&actual_digest),
        });
    }

    Ok(())
}

fn hash_file_sha256(path: &Path) -> Result<[u8; 32], VerifyError> {
    let file = File::open(path)?;
    let mut reader = BufReader::new(file);
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

fn parse_sha256sums(content: &str) -> Result<HashMap<String, [u8; 32]>, VerifyError> {
    let mut entries = HashMap::new();

    for (idx, raw_line) in content.lines().enumerate() {
        let line_no = idx + 1;
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        let (hex_part, rest) = line.split_once(char::is_whitespace).ok_or_else(|| {
            VerifyError::MalformedManifestLine {
                line: line_no,
                reason: "missing separator between digest and path".to_owned(),
            }
        })?;

        let digest =
            decode_hex_32(hex_part).map_err(|reason| VerifyError::MalformedManifestLine {
                line: line_no,
                reason,
            })?;

        let raw_path = rest.trim_start();
        let raw_path = raw_path.strip_prefix('*').unwrap_or(raw_path);
        if raw_path.is_empty() {
            return Err(VerifyError::MalformedManifestLine {
                line: line_no,
                reason: "missing file path".to_owned(),
            });
        }

        let normalized = raw_path.replace('\\', "/");
        if entries.insert(normalized.clone(), digest).is_some() {
            return Err(VerifyError::DuplicateManifestEntry { path: normalized });
        }
    }

    Ok(entries)
}

fn decode_hex_32(hex: &str) -> Result<[u8; 32], String> {
    if hex.len() != 64 {
        return Err(format!(
            "expected 64 hex characters for SHA-256 digest, got {}",
            hex.len()
        ));
    }
    let bytes = hex.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex character '{}'", b as char)),
    }
}

fn encode_hex_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const TEST_PUBKEY: &str = "RWQRIjNEVWZ3iLhWhmdyU3VcbdJBtUWGkZDl7vwKGgt5ln8ojHEwm7zE";
    const OTHER_PUBKEY: &str = RELEASE_PUBKEY;

    const MANIFEST_V020: &str = "\
c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16  inner/x86_64-pc-windows-msvc/tarkik-explorer.exe\n\
c569c0876ad8f4f9aa1a2fbdad04b4804b9d0c79ae2abcb4be15dd87cd3aadaf  inner/x86_64-unknown-linux-gnu/tarkik-explorer\n\
5c5b7e23834dafcd8fe709ffbfd6ff2153f2453e21cd6e6057bd28859e621c07  inner/x86_64-unknown-linux-gnu/libtree_sitter_go.so\n";

    const SIG_V020_VALID: &str = "\
untrusted comment: signature from tarkik test key
RUQRIjNEVWZ3iNJr36JPPbYKaL6Y5+iPFGG+jEcrWlfBK1R30DZt9qOzh+2I6v3gspdf3UsXRw/zhU2V716vSBoiYAVk8Lbqfg8=
trusted comment: timestamp:1700000000\tfile:SHA256SUMS.txt\ttarkik:v0.2.0
BKymXavCUyaOFQc6jTkJ6YSQPFohIMWDqR8JSnNbn/eiawKrln2jYOX1CdtO2sPSNcFItq1joqltmWYf/0dYDg==
";

    const SIG_V020_LEGACY: &str = "\
untrusted comment: signature from tarkik test key
RWQRIjNEVWZ3iJrW17u2Cnvs8Ss4B7VpLvVfeBEGTDvohYL62+zT442xP9cEMA/2jEEyhQ3OPbuM/So8yWY2NbrQjU7WK9noVw4=
trusted comment: timestamp:1700000000\tfile:SHA256SUMS.txt\ttarkik:v0.2.0
pdLxrNtSCXQ6/NTclkliC/FNtp+HEOgL/j0PBwfNDg06b6eMOZEjv8r9gjenV0BLFJqSBs3o+xz2IX1HNkjXCQ==
";

    const SIG_V020_RC1: &str = "\
untrusted comment: signature from tarkik test key
RUQRIjNEVWZ3iNJr36JPPbYKaL6Y5+iPFGG+jEcrWlfBK1R30DZt9qOzh+2I6v3gspdf3UsXRw/zhU2V716vSBoiYAVk8Lbqfg8=
trusted comment: tarkik:v0.2.0-rc1
UQipoF8o9I5eoxpxEse/E4ChaKvw1BocHMxHhed2yX6w93iVxDtf80mhjybsqb1zGeNQLLYAWMkp2pgftePJAw==
";

    const MANIFEST_V010: &str = "\
c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16  inner/x86_64-pc-windows-msvc/tarkik-explorer.exe\n";

    const SIG_V010_VALID: &str = "\
untrusted comment: signature from tarkik test key
RUQRIjNEVWZ3iFdVFQJEO2ajbXDrZC0evb9ZQWiH/FvUEoAR3hyq+lUiupk9uOVRx6A/fXidEXobc4lhmHKgICC/wZxtE+XUWgc=
trusted comment: tarkik:v0.1.0
dw67VfaxkoZ5qWMujN6mRYp9GhhTx4lMrB7NVbqt3LTYxx0ZayKlEvRO2Qze4HxWsmLZbPlHFB2PDt6qtZvWAw==
";

    #[test]
    fn target_triple_is_non_empty() {
        assert!(!TARGET_TRIPLE.is_empty());
    }

    #[test]
    fn verify_valid_manifest_and_multi_target_lookup() {
        let verified = verify_manifest_bytes(
            MANIFEST_V020.as_bytes(),
            SIG_V020_VALID.as_bytes(),
            TEST_PUBKEY,
            "0.2.0",
        )
        .expect("valid v0.2.0 manifest should verify");

        assert!(verified
            .get("inner/x86_64-pc-windows-msvc/tarkik-explorer.exe")
            .is_some());
        assert!(verified
            .get("inner/x86_64-unknown-linux-gnu/tarkik-explorer")
            .is_some());
        assert!(verified
            .get("inner/x86_64-unknown-linux-gnu/libtree_sitter_go.so")
            .is_some());
        assert_eq!(verified.entries.len(), 3);
    }

    #[test]
    fn reject_invalid_or_missing_signature() {
        let err_empty =
            verify_manifest_bytes(MANIFEST_V020.as_bytes(), b"", TEST_PUBKEY, "0.2.0").unwrap_err();
        assert!(matches!(err_empty, VerifyError::InvalidSignature(_)));

        let mut corrupted = SIG_V020_VALID.as_bytes().to_vec();
        let last = corrupted.len() - 5;
        corrupted[last] ^= 0x01;
        let err_corrupt =
            verify_manifest_bytes(MANIFEST_V020.as_bytes(), &corrupted, TEST_PUBKEY, "0.2.0")
                .unwrap_err();
        assert!(matches!(
            err_corrupt,
            VerifyError::InvalidSignature(_) | VerifyError::SignatureVerificationFailed(_)
        ));

        let err_wrong_key = verify_manifest_bytes(
            MANIFEST_V020.as_bytes(),
            SIG_V020_VALID.as_bytes(),
            OTHER_PUBKEY,
            "0.2.0",
        )
        .unwrap_err();
        assert!(matches!(
            err_wrong_key,
            VerifyError::SignatureVerificationFailed(_)
        ));
    }

    #[test]
    fn reject_legacy_non_prehashed_signature() {
        let err = verify_manifest_bytes(
            MANIFEST_V020.as_bytes(),
            SIG_V020_LEGACY.as_bytes(),
            TEST_PUBKEY,
            "0.2.0",
        )
        .unwrap_err();
        assert!(matches!(err, VerifyError::SignatureVerificationFailed(_)));
    }

    #[test]
    fn reject_rollback_v010_for_v020() {
        let err = verify_manifest_bytes(
            MANIFEST_V010.as_bytes(),
            SIG_V010_VALID.as_bytes(),
            TEST_PUBKEY,
            "0.2.0",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            VerifyError::UntrustedCommentMismatch { ref expected, .. } if expected == "tarkik:v0.2.0"
        ));
    }

    #[test]
    fn reject_prefix_collision_trusted_comment() {
        let err = verify_manifest_bytes(
            MANIFEST_V020.as_bytes(),
            SIG_V020_RC1.as_bytes(),
            TEST_PUBKEY,
            "0.2.0",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            VerifyError::UntrustedCommentMismatch { ref expected, ref actual }
                if expected == "tarkik:v0.2.0" && actual == "tarkik:v0.2.0-rc1"
        ));
    }

    #[test]
    fn reject_duplicate_and_malformed_sha256sums() {
        let dup_manifest = "\
c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16  inner\\x86_64-pc-windows-msvc\\tarkik-explorer.exe\n\
c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16  inner/x86_64-pc-windows-msvc/tarkik-explorer.exe\n";
        let err_dup = parse_sha256sums(dup_manifest).unwrap_err();
        assert!(matches!(
            err_dup,
            VerifyError::DuplicateManifestEntry { ref path }
                if path == "inner/x86_64-pc-windows-msvc/tarkik-explorer.exe"
        ));

        let short_hex = "abcd  inner/x86_64-unknown-linux-gnu/tarkik-explorer\n";
        assert!(matches!(
            parse_sha256sums(short_hex).unwrap_err(),
            VerifyError::MalformedManifestLine { line: 1, .. }
        ));

        let non_hex = "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz  inner/a\n";
        assert!(matches!(
            parse_sha256sums(non_hex).unwrap_err(),
            VerifyError::MalformedManifestLine { line: 1, .. }
        ));

        let no_path = "c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16\n";
        assert!(matches!(
            parse_sha256sums(no_path).unwrap_err(),
            VerifyError::MalformedManifestLine { line: 1, .. }
        ));
    }

    #[test]
    fn copy_and_hash_limited_enforces_max_bytes() {
        let payload = b"windows-explorer-binary-payload";
        let mut out = Vec::new();
        let (written, digest) =
            copy_and_hash_limited(Cursor::new(payload), &mut out, payload.len() as u64)
                .expect("exact max_bytes should succeed");
        assert_eq!(written, payload.len() as u64);
        assert_eq!(out, payload);
        assert_eq!(
            encode_hex_32(&digest),
            "c68f7715fd097daf4b459170b70e3ecef68878ba27ac1e088f39ba5d76118e16"
        );

        let mut out_over = Vec::new();
        let err = copy_and_hash_limited(
            Cursor::new(payload),
            &mut out_over,
            (payload.len() - 1) as u64,
        )
        .unwrap_err();
        assert!(matches!(err, VerifyError::PayloadTooLarge { .. }));
    }

    #[test]
    fn constant_time_eq_32_works() {
        let a = [0x42u8; 32];
        let mut b = [0x42u8; 32];
        assert!(constant_time_eq_32(&a, &b));
        b[31] ^= 0x01;
        assert!(!constant_time_eq_32(&a, &b));
    }

    #[test]
    fn verify_cached_artifact_multi_target_and_tamper_detection() {
        let temp = tempfile::tempdir().expect("tempdir");
        let manifest_dir = temp.path().join("manifests").join("v0.2.0");
        std::fs::create_dir_all(&manifest_dir).unwrap();
        std::fs::write(manifest_dir.join("SHA256SUMS.txt"), MANIFEST_V020).unwrap();
        std::fs::write(manifest_dir.join("SHA256SUMS.txt.sig"), SIG_V020_VALID).unwrap();

        let win_bin = temp.path().join("tarkik-explorer.exe");
        std::fs::write(&win_bin, b"windows-explorer-binary-payload").unwrap();
        verify_cached_artifact_with_pubkey(
            temp.path(),
            "0.2.0",
            "x86_64-pc-windows-msvc",
            "tarkik-explorer.exe",
            &win_bin,
            TEST_PUBKEY,
        )
        .expect("windows artifact should verify");

        let gram_so = temp.path().join("libtree_sitter_go.so");
        std::fs::write(&gram_so, b"linux-grammar-so-payload").unwrap();
        verify_cached_artifact_with_pubkey(
            temp.path(),
            "0.2.0",
            "x86_64-unknown-linux-gnu",
            "libtree_sitter_go.so",
            &gram_so,
            TEST_PUBKEY,
        )
        .expect("linux grammar artifact should verify");

        let err_missing_key = verify_cached_artifact_with_pubkey(
            temp.path(),
            "0.2.0",
            "aarch64-apple-darwin",
            "libtree_sitter_go.dylib",
            &gram_so,
            TEST_PUBKEY,
        )
        .unwrap_err();
        assert!(matches!(
            err_missing_key,
            VerifyError::ArtifactNotFound { .. }
        ));

        std::fs::write(&win_bin, b"tampered-payload").unwrap();
        let err_tamper = verify_cached_artifact_with_pubkey(
            temp.path(),
            "0.2.0",
            "x86_64-pc-windows-msvc",
            "tarkik-explorer.exe",
            &win_bin,
            TEST_PUBKEY,
        )
        .unwrap_err();
        assert!(matches!(err_tamper, VerifyError::ChecksumMismatch { .. }));
    }
}
