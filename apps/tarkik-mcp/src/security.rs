//! Zero-Trust Local MCP security primitives:
//! - Hardened workspace jail & Windows edge-path defenses
//! - Dual logical & canonical in-repo denylists
//! - OS-entropy nonce delimiters, invisible Unicode stripping, and secret redaction
//! - Read-only safe, mutex-serialized, size-rotating `.tarkik/audit.jsonl` logger

use anyhow::{bail, Result};
use parking_lot::Mutex;
use regex::Regex;
use serde_json::json;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use tarkik_core::telemetry::SecretRedactor;

/// Maximum `.tarkik/audit.jsonl` size before rotation to `audit.jsonl.1` (10 MiB).
const AUDIT_ROTATE_BYTES: u64 = 10 * 1024 * 1024;

/// Access mode for workspace path validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    /// Read-only access (e.g. `get_source_code`, `get_file_context`, `grep_source`).
    Read,
    /// Mutating access (e.g. `edit_lines`).
    Write,
}

/// Reserved Windows DOS device names (case-insensitive, with or without extensions).
const DOS_DEVICE_NAMES: &[&str] = &[
    "CON", "PRN", "NUL", "AUX", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Normalizes a path by stripping Windows `\\?\` / `\\?\UNC\` verbatim prefixes
/// and lowercasing on Windows for case-insensitive boundary/denylist checks.
fn normalize_for_jail(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.into_owned()
    };

    #[cfg(windows)]
    {
        PathBuf::from(stripped.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        PathBuf::from(stripped)
    }
}

/// Checks raw path string syntax BEFORE touching the filesystem.
fn validate_raw_path_syntax(raw_path: &str) -> Result<()> {
    if raw_path.is_empty() {
        bail!("Path cannot be empty");
    }
    if raw_path.contains('\0') {
        bail!("Path contains forbidden null byte");
    }

    let bytes = raw_path.as_bytes();
    // Reject \\, //, \\?\, \\.\, or mixed-slash UNC roots
    if bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/') {
        bail!("UNC, device, or network root paths are forbidden");
    }

    // Reject ':' outside a true drive prefix (index 1 ONLY when byte 0 is ASCII letter AND byte 2 is '/' or '\')
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' {
            let valid_drive = i == 1
                && bytes.len() >= 3
                && bytes[0].is_ascii_alphabetic()
                && matches!(bytes[2], b'/' | b'\\');
            if !valid_drive {
                bail!("Path contains forbidden ':' (ADS or invalid drive prefix)");
            }
        }
    }

    // Check each component for trailing '.' / ' ' and Windows DOS device names
    let has_drive_prefix = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    for (idx, comp) in raw_path.split(['/', '\\']).enumerate() {
        if comp.is_empty() {
            continue;
        }
        if idx == 0 && has_drive_prefix {
            continue;
        }
        if comp != "." && comp != ".." && (comp.ends_with('.') || comp.ends_with(' ')) {
            bail!("Path component '{comp}' ends with forbidden '.' or space");
        }
        let stem = comp.split('.').next().unwrap_or("");
        let upper = stem.to_ascii_uppercase();
        if DOS_DEVICE_NAMES.contains(&upper.as_str()) {
            bail!("Path component '{comp}' uses reserved Windows DOS device name");
        }
    }

    Ok(())
}

/// Anchored-ancestor canonicalizer (~40 lines): canonicalizes the deepest existing ancestor
/// for non-existent write paths and re-appends trailing components.
fn canonicalize_anchored(canonical_root: &Path, raw_path: &str) -> Result<PathBuf> {
    let target = Path::new(raw_path);
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        canonical_root.join(target)
    };

    if let Ok(canon) = joined.canonicalize() {
        return Ok(canon);
    }

    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = joined.as_path();
    loop {
        if let Ok(canon_ancestor) = cursor.canonicalize() {
            let mut resolved = canon_ancestor;
            for part in tail.into_iter().rev() {
                resolved.push(part);
            }
            return Ok(resolved);
        }
        let Some(name) = cursor.file_name() else {
            bail!("No existing ancestor found for path '{raw_path}'");
        };
        tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            bail!("No existing ancestor found for path '{raw_path}'");
        };
        cursor = parent;
    }
}

/// Normalizes a relative path into forward-slash lowercase components for denylist checks.
fn normalize_logical_rel(raw_path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for comp in raw_path.split(['/', '\\']) {
        match comp {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/").to_ascii_lowercase()
}

/// Checks whether a normalized lowercase forward-slash relative path is denied.
fn check_denylist(rel_lower: &str, mode: AccessMode) -> Result<()> {
    let parts: Vec<&str> = rel_lower.split('/').filter(|s| !s.is_empty()).collect();
    let file_name = parts.last().copied().unwrap_or("");

    // Write-denied unconditionally (even with --allow-writes)
    if mode == AccessMode::Write {
        if let Some(&first) = parts.first() {
            if matches!(
                first,
                ".git" | ".tarkik" | ".cursor" | ".vscode" | ".claude"
            ) {
                bail!("Write access to '{rel_lower}' is unconditionally denied");
            }
        }
        if rel_lower == ".mcp.json" || file_name == ".mcp.json" {
            bail!("Write access to '.mcp.json' is unconditionally denied");
        }
    }

    // Read-denied by default (also blocks writes that read first)
    if rel_lower == ".git/config" || rel_lower.ends_with("/.git/config") {
        bail!("Access to '.git/config' is denied");
    }
    if rel_lower == ".tarkik/audit.jsonl"
        || rel_lower == ".tarkik/audit.jsonl.1"
        || rel_lower.ends_with("/.tarkik/audit.jsonl")
    {
        bail!("Access to '.tarkik/audit.jsonl' is denied");
    }

    // Match exact safe .env templates BEFORE .env / .env.* denylist
    let is_safe_env_template =
        matches!(file_name, ".env.example" | ".env.template" | ".env.sample");
    if !is_safe_env_template {
        if file_name == ".env" || file_name.starts_with(".env.") {
            bail!("Access to secret environment file '{file_name}' is denied");
        }
    }

    if file_name.ends_with(".pem") || file_name.ends_with(".key") || file_name.starts_with("id_rsa")
    {
        bail!("Access to key/credential file '{file_name}' is denied");
    }

    Ok(())
}

/// Checks that the normalized canonical path does not point inside host credential directories.
fn check_host_credential_dirs(norm_target: &Path) -> Result<()> {
    for var in ["HOME", "USERPROFILE"] {
        if let Ok(home) = std::env::var(var) {
            if home.is_empty() {
                continue;
            }
            let home_path = PathBuf::from(home);
            let canon_home = home_path.canonicalize().unwrap_or(home_path);
            let norm_home = normalize_for_jail(&canon_home);
            for cred in [".aws", ".ssh", ".kube", ".gnupg"] {
                if norm_target.starts_with(norm_home.join(cred)) {
                    bail!("Access to host credential directory '~/{cred}' is denied");
                }
            }
        }
    }
    Ok(())
}

/// Validates a workspace path against:
/// 1. Raw syntax / Windows edge-path defenses (before touching the filesystem)
/// 2. Anchored-ancestor canonicalization & strict workspace jail containment
/// 3. Host credential directory blocking (`~/.aws`, `~/.ssh`, `~/.kube`, `~/.gnupg`)
/// 4. Dual logical + canonical in-repo denylists
pub fn validate_workspace_path(
    repo_root: &Path,
    raw_path: &str,
    mode: AccessMode,
) -> Result<PathBuf> {
    validate_raw_path_syntax(raw_path)?;

    let canonical_root = repo_root.canonicalize()?;
    let canonical_target = canonicalize_anchored(&canonical_root, raw_path)?;

    let norm_root = normalize_for_jail(&canonical_root);
    let norm_target = normalize_for_jail(&canonical_target);

    if !norm_target.starts_with(&norm_root) {
        bail!(
            "Path '{}' escapes workspace root '{}'",
            raw_path,
            repo_root.display()
        );
    }

    check_host_credential_dirs(&norm_target)?;

    // Canonical relative path for denylist
    let canonical_rel = norm_target
        .strip_prefix(&norm_root)
        .unwrap_or(&norm_target)
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");

    // Logical relative path for denylist (catches symlinks like readme.txt -> .env)
    let logical_rel = if Path::new(raw_path).is_absolute() {
        canonical_rel.clone()
    } else {
        normalize_logical_rel(raw_path)
    };

    check_denylist(&logical_rel, mode)?;
    check_denylist(&canonical_rel, mode)?;

    Ok(canonical_target)
}

/// Generates a 128-bit OS-entropy hex nonce via `getrandom::getrandom`.
pub fn generate_nonce_hex() -> String {
    let mut buf = [0u8; 16];
    if getrandom::getrandom(&mut buf).is_err() {
        // Fallback only if OS entropy fails unexpectedly
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        buf = nanos.to_le_bytes();
    }
    let mut hex = String::with_capacity(32);
    for b in buf {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// Strips invisible Unicode characters used for prompt/display smuggling:
/// - `U+E0000..=U+E007F` (Tags)
/// - `U+200B..=U+200D` (Zero-width space/ZWNJ/ZWJ)
/// - `U+FEFF` (BOM / ZWNBSP)
/// - `U+202A..=U+202E` (Bidi embeddings/overrides)
/// - `U+2066..=U+2069` (Bidi isolates)
pub fn strip_invisible_unicode(input: &str) -> String {
    input
        .chars()
        .filter(|&c| {
            !matches!(
                c as u32,
                0xE0000..=0xE007F
                    | 0x200B..=0x200D
                    | 0xFEFF
                    | 0x202A..=0x202E
                    | 0x2066..=0x2069
            )
        })
        .collect()
}

fn aws_key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"AKIA[0-9A-Z]{16}").expect("valid AKIA regex"))
}

/// Applies `tarkik_core::telemetry::SecretRedactor::redact` and AWS `AKIA...` redaction.
pub fn redact_secrets(input: &str) -> String {
    let core_redacted = SecretRedactor::redact(input);
    aws_key_regex()
        .replace_all(&core_redacted, "[REDACTED]")
        .into_owned()
}

/// Strips invisible Unicode and redacts secrets from untrusted repository text.
pub fn sanitize_untrusted_text(input: &str) -> String {
    redact_secrets(&strip_invisible_unicode(input))
}

/// Wraps untrusted repository content in an OS-entropy nonce delimiter tag.
pub fn wrap_untrusted_source(nonce: &str, path: &str, lines: &str, body: &str) -> String {
    let safe_path = sanitize_untrusted_text(path).replace('"', "'");
    format!(
        "<tarkik_untrusted_source_{nonce} path=\"{safe_path}\" lines=\"{lines}\">\n{body}\n</tarkik_untrusted_source_{nonce}>"
    )
}

#[derive(Debug)]
struct AuditInner {
    log_path: PathBuf,
    rotated_path: PathBuf,
    file: Option<File>,
    bytes_written: u64,
    stderr_fallback: bool,
    warned_readonly: bool,
}

/// Mutex-serialized, size-rotating `.tarkik/audit.jsonl` logger with read-only stderr fallback.
#[derive(Debug)]
pub struct AuditLogger {
    inner: Mutex<AuditInner>,
}

impl AuditLogger {
    /// Creates a new `AuditLogger` targeting `<repo_root>/.tarkik/audit.jsonl`.
    pub fn new(repo_root: &Path) -> Self {
        let tarkik_dir = repo_root.join(".tarkik");
        let log_path = tarkik_dir.join("audit.jsonl");
        let rotated_path = tarkik_dir.join("audit.jsonl.1");
        Self {
            inner: Mutex::new(AuditInner {
                log_path,
                rotated_path,
                file: None,
                bytes_written: 0,
                stderr_fallback: false,
                warned_readonly: false,
            }),
        }
    }

    /// Logs a single tool invocation as a JSON line.
    pub fn log_tool_call(&self, tool_name: &str, ok: bool, detail: Option<&str>) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = json!({
            "ts": ts,
            "tool": tool_name,
            "ok": ok,
            "detail": detail,
        });
        let line = format!("{entry}\n");
        let bytes = line.as_bytes();

        let mut guard = self.inner.lock();
        if guard.stderr_fallback {
            let _ = std::io::stderr().write_all(bytes);
            return;
        }

        if guard.file.is_none() {
            if let Some(parent) = guard.log_path.parent() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    Self::activate_stderr_fallback(&mut guard, &e, bytes);
                    return;
                }
            }
            match OpenOptions::new()
                .create(true)
                .append(true)
                .open(&guard.log_path)
            {
                Ok(f) => {
                    guard.bytes_written = f.metadata().map(|m| m.len()).unwrap_or(0);
                    guard.file = Some(f);
                }
                Err(e) => {
                    Self::activate_stderr_fallback(&mut guard, &e, bytes);
                    return;
                }
            }
        }

        if guard.bytes_written.saturating_add(bytes.len() as u64) >= AUDIT_ROTATE_BYTES {
            // Flush and drop File BEFORE fs::rename to audit.jsonl.1
            if let Some(mut f) = guard.file.take() {
                let _ = f.flush();
            }
            if let Err(_e) = std::fs::rename(&guard.log_path, &guard.rotated_path) {
                // Clean fallback on Windows sharing violation or rename failure: reopen/truncate or stderr
                if let Ok(f) = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&guard.log_path)
                {
                    guard.bytes_written = f.metadata().map(|m| m.len()).unwrap_or(0);
                    guard.file = Some(f);
                } else {
                    let _ = std::io::stderr().write_all(bytes);
                    return;
                }
            } else {
                match OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&guard.log_path)
                {
                    Ok(f) => {
                        guard.bytes_written = 0;
                        guard.file = Some(f);
                    }
                    Err(e) => {
                        Self::activate_stderr_fallback(&mut guard, &e, bytes);
                        return;
                    }
                }
            }
        }

        if let Some(ref mut f) = guard.file {
            if f.write_all(bytes).is_ok() {
                let _ = f.flush();
                guard.bytes_written = guard.bytes_written.saturating_add(bytes.len() as u64);
            } else {
                guard.file = None;
                let _ = std::io::stderr().write_all(bytes);
            }
        }
    }

    fn activate_stderr_fallback(guard: &mut AuditInner, err: &std::io::Error, bytes: &[u8]) {
        guard.stderr_fallback = true;
        if !guard.warned_readonly {
            guard.warned_readonly = true;
            eprintln!(
                "Warning: .tarkik/audit.jsonl is not writable ({err}); falling back to stderr audit logging."
            );
        }
        let _ = std::io::stderr().write_all(bytes);
    }
}
