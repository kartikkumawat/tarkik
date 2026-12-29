//! Hardened 5-step release downloader, offline-verified plugin/grammar installer,
//! and atomic self-updater (`tarkik update`).

use anyhow::{anyhow, bail, Context, Result};
use semver::Version;
use std::collections::HashSet;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use tarkik_core::verify::{
    constant_time_eq_32, copy_and_hash_limited, verify_cached_artifact, verify_manifest_bytes,
    RELEASE_PUBKEY, TARGET_TRIPLE,
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
use ureq::Agent;

/// Default GitHub releases download base URL.
pub const DEFAULT_RELEASE_BASE_URL: &str =
    "https://github.com/kartikkumawat/tarkik/releases/download";

/// Default GitHub releases/latest URL.
pub const DEFAULT_LATEST_RELEASE_URL: &str =
    "https://github.com/kartikkumawat/tarkik/releases/latest";

/// Maximum manifest (`SHA256SUMS.txt` / `.sig`) download size: 256 KiB.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// Maximum archive download size: 64 MiB.
pub const MAX_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;

/// Maximum extracted artifact size: 128 MiB.
pub const MAX_EXTRACTED_BYTES: u64 = 128 * 1024 * 1024;

/// Maximum manual HTTP redirect hops.
pub const MAX_REDIRECTS: usize = 3;

/// Known first-party CLI plugins.
#[allow(dead_code)]
pub const KNOWN_PLUGINS: &[&str] = &["ui", "scip", "trace"];

/// RAII guard that deletes a temporary file on drop unless disarmed.
pub struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    /// Creates a new armed guard for `path`.
    pub fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    /// Disarms the guard so the file is preserved on drop.
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// Returns the guarded path.
    #[allow(dead_code)]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// HTTP security policy for release downloads.
#[derive(Debug, Clone)]
pub struct HttpPolicy {
    /// Enforce `https://` on the initial request URL (always `true` outside `#[cfg(test)]`).
    pub enforce_https_initial: bool,
    /// Enforce `https://` on every redirect `Location` hop (always `true` outside `#[cfg(test)]`).
    pub enforce_https_redirects: bool,
    /// Optional `GITHUB_TOKEN` attached ONLY to allowlisted hosts before cross-host redirects.
    pub github_token: Option<String>,
    /// Allowlisted hosts permitted to receive `Authorization: Bearer <token>`.
    pub allowed_auth_hosts: Vec<String>,
}

impl Default for HttpPolicy {
    fn default() -> Self {
        let github_token = env::var("GITHUB_TOKEN")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        Self {
            enforce_https_initial: true,
            enforce_https_redirects: true,
            github_token,
            allowed_auth_hosts: vec!["github.com".to_string()],
        }
    }
}

/// Options controlling artifact installation.
#[derive(Debug, Clone)]
pub struct InstallOptions {
    /// Tarkik home directory (`TARKIK_HOME` or OS data dir).
    pub tarkik_home: PathBuf,
    /// Release download base URL (e.g. `https://github.com/kartikkumawat/tarkik/releases/download`).
    pub base_url: String,
    /// Minisign public key (base64). Defaults to `RELEASE_PUBKEY`.
    pub pubkey_b64: String,
    /// HTTP security policy.
    pub http_policy: HttpPolicy,
    /// Whether to run post-extraction smoke checks (`--version` for binaries).
    pub run_smoke_check: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            tarkik_home: resolve_tarkik_home(),
            base_url: resolve_release_base_url(),
            pubkey_b64: RELEASE_PUBKEY.to_string(),
            http_policy: HttpPolicy::default(),
            run_smoke_check: true,
        }
    }
}

/// Options for `tarkik update`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOptions {
    pub check: bool,
    pub yes: bool,
    pub version: Option<String>,
    pub allow_downgrade: bool,
    pub force: bool,
}

/// Resolves the Tarkik data/home directory.
pub fn resolve_tarkik_home() -> PathBuf {
    if let Ok(custom) = env::var("TARKIK_HOME") {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    #[cfg(windows)]
    {
        if let Ok(local_app_data) = env::var("LOCALAPPDATA") {
            let trimmed = local_app_data.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("tarkik");
            }
        }
        if let Ok(profile) = env::var("USERPROFILE") {
            let trimmed = profile.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join("AppData")
                    .join("Local")
                    .join("tarkik");
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(xdg) = env::var("XDG_DATA_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("tarkik");
            }
        }
        if let Ok(home) = env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed)
                    .join(".local")
                    .join("share")
                    .join("tarkik");
            }
        }
    }

    PathBuf::from(".tarkik")
}

/// Resolves the release download base URL.
///
/// Outside `#[cfg(test)]`, `https://` is strictly required.
pub fn resolve_release_base_url() -> String {
    #[cfg(test)]
    if let Ok(override_url) = env::var("TARKIK_RELEASE_BASE_URL") {
        let trimmed = override_url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_RELEASE_BASE_URL.to_string()
}

/// Resolves the `releases/latest` URL.
///
/// Outside `#[cfg(test)]`, `https://` is strictly required.
pub fn resolve_latest_release_url() -> String {
    #[cfg(test)]
    if let Ok(override_url) = env::var("TARKIK_RELEASE_LATEST_URL") {
        let trimmed = override_url.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    DEFAULT_LATEST_RELEASE_URL.to_string()
}

/// Maps user-facing plugin aliases to their canonical release artifact name.
///
/// Release archives are published as `tarkik-explorer-v{version}-{target}.{zip,tar.gz}`,
/// so `"ui"` resolves to `"explorer"`.
pub fn normalize_plugin_name(plugin: &str) -> &str {
    match plugin {
        "ui" => "explorer",
        other => other,
    }
}

/// Returns the platform-specific plugin binary filename (e.g. `tarkik-explorer.exe` on Windows).
pub fn plugin_binary_filename(plugin: &str) -> String {
    format!(
        "tarkik-{}{}",
        normalize_plugin_name(plugin),
        std::env::consts::EXE_SUFFIX
    )
}

/// Returns the platform-specific dynamic grammar filename (e.g. `tree_sitter_go.dll`).
pub fn grammar_library_filename(lang: &str) -> String {
    format!(
        "{}tree_sitter_{}{}",
        std::env::consts::DLL_PREFIX,
        lang,
        std::env::consts::DLL_SUFFIX
    )
}

/// Returns the platform-specific archive filename for a given artifact stem and version.
pub fn archive_filename(stem: &str, version: &str) -> String {
    #[cfg(windows)]
    {
        format!("{stem}-v{version}-{TARGET_TRIPLE}.zip")
    }
    #[cfg(not(windows))]
    {
        format!("{stem}-v{version}-{TARGET_TRIPLE}.tar.gz")
    }
}

/// Returns the path to a cached plugin binary under `tarkik_home`.
pub fn plugin_install_path(tarkik_home: &Path, version: &str, plugin: &str) -> PathBuf {
    tarkik_home
        .join("plugins")
        .join(format!("v{version}"))
        .join(plugin_binary_filename(plugin))
}

/// Returns the path to a cached dynamic grammar under `tarkik_home`.
pub fn grammar_install_path(tarkik_home: &Path, version: &str, lang: &str) -> PathBuf {
    tarkik_home
        .join("grammars")
        .join(format!("v{version}"))
        .join(lang)
        .join(grammar_library_filename(lang))
}

/// Offline-verifies a cached plugin binary against `manifests/v{version}/SHA256SUMS.txt` + `.sig`.
pub fn verify_cached_plugin(tarkik_home: &Path, version: &str, plugin: &str) -> Result<PathBuf> {
    let filename = plugin_binary_filename(plugin);
    let bin_path = plugin_install_path(tarkik_home, version, plugin);
    if !bin_path.is_file() {
        bail!(
            "Plugin '{}' (v{}) is not installed at {}",
            plugin,
            version,
            bin_path.display()
        );
    }
    verify_cached_artifact(tarkik_home, version, TARGET_TRIPLE, &filename, &bin_path)
        .with_context(|| format!("Offline verification failed for plugin '{plugin}' v{version}"))?;
    Ok(bin_path)
}

/// Constructs a `ureq::Agent` lazily per call with `NativeTls` using platform roots
/// (honoring the OS trust store and `SSL_CERT_FILE`) and `max_redirects(0)`.
fn build_agent() -> Agent {
    Agent::config_builder()
        .max_redirects(0)
        .http_status_as_error(false)
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn validate_https(url: &str, enforce_https: bool) -> Result<()> {
    let _ = enforce_https;
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        bail!("Refusing malformed URL containing whitespace or control characters");
    }
    #[cfg(not(test))]
    let must_https = true;
    #[cfg(test)]
    let must_https = enforce_https;

    if must_https && !url.starts_with("https://") {
        bail!("Refusing non-HTTPS URL '{url}': HTTPS is strictly required");
    }
    if !url.starts_with("https://") && !url.starts_with("http://") {
        bail!("Unsupported URL scheme in '{url}'");
    }
    Ok(())
}

/// Extracts `(scheme, authority, host_without_port)` from an HTTP(S) URL.
fn parse_url_authority(url: &str) -> Result<(&str, &str, &str)> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| anyhow!("URL missing scheme: '{url}'"))?;
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        bail!("URL missing host: '{url}'");
    }
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|h| h.trim_start_matches('['))
            .unwrap_or(authority)
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    if host.is_empty() {
        bail!("URL has empty host: '{url}'");
    }
    Ok((scheme, authority, host))
}

fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String> {
    let loc = location.trim();
    if loc.is_empty() {
        bail!("Redirect response contained empty Location header");
    }
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Ok(loc.to_string());
    }
    if loc.starts_with('/') {
        let (scheme, authority, _) = parse_url_authority(current_url)?;
        return Ok(format!("{scheme}://{authority}{loc}"));
    }
    bail!("Unsupported relative redirect Location '{loc}'");
}

/// Structured error for non-2xx HTTP responses so callers can handle specific status codes
/// without brittle string matching.
#[derive(Debug)]
struct HttpStatusError {
    url: String,
    status: ureq::http::StatusCode,
}

impl std::fmt::Display for HttpStatusError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "HTTP request to {} failed with status {}",
            self.url, self.status
        )
    }
}

impl std::error::Error for HttpStatusError {}

/// Executes a GET request with manual redirect handling (max 3 hops), strict HTTPS
/// enforcement, and host-scoped `Authorization: Bearer <GITHUB_TOKEN>` stripping.
pub fn fetch_with_redirects(
    initial_url: &str,
    policy: &HttpPolicy,
) -> Result<(String, ureq::http::Response<ureq::Body>)> {
    validate_https(initial_url, policy.enforce_https_initial)?;

    let agent = build_agent();
    let mut current_url = initial_url.to_string();
    let (_, _, initial_host) = parse_url_authority(&current_url)?;
    let initial_host = initial_host.to_string();
    let mut auth_stripped = false;

    for hop in 0..=MAX_REDIRECTS {
        let (_, _, host) = parse_url_authority(&current_url)?;
        let host_owned = host.to_string();
        let is_allowlisted = policy
            .allowed_auth_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host_owned));
        let attach_auth = is_allowlisted && !auth_stripped;

        let mut req = agent
            .get(&current_url)
            .header("User-Agent", concat!("tarkik/", env!("CARGO_PKG_VERSION")));
        if attach_auth {
            if let Some(ref token) = policy.github_token {
                req = req.header("Authorization", &format!("Bearer {token}"));
            }
        }

        let resp = req
            .call()
            .with_context(|| format!("HTTP GET failed for {current_url}"))?;

        if resp.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                bail!(
                    "Too many HTTP redirects (exceeded maximum of {} hops) starting from {}",
                    MAX_REDIRECTS,
                    initial_url
                );
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| {
                    anyhow!(
                        "Redirect {} from {} missing valid Location header",
                        resp.status(),
                        current_url
                    )
                })?;

            let next_url = resolve_redirect_url(&current_url, location)?;
            validate_https(&next_url, policy.enforce_https_redirects)?;

            let (_, _, next_host) = parse_url_authority(&next_url)?;
            if !next_host.eq_ignore_ascii_case(&initial_host)
                || !next_host.eq_ignore_ascii_case(&host_owned)
            {
                auth_stripped = true;
            }
            current_url = next_url;
            continue;
        }

        if !resp.status().is_success() {
            return Err(HttpStatusError {
                url: current_url,
                status: resp.status(),
            }
            .into());
        }

        return Ok((current_url, resp));
    }

    unreachable!("redirect loop always returns or bails within MAX_REDIRECTS")
}

/// Resolves the latest release version from `latest_url` (e.g. `releases/latest` 302 Location).
///
/// Strictly read-only: performs zero filesystem writes.
pub fn resolve_latest_version_from_url(latest_url: &str, policy: &HttpPolicy) -> Result<Version> {
    let (final_url, resp) = fetch_with_redirects(latest_url, policy)?;
    if let Some(tag) = extract_tag_from_url(&final_url) {
        return parse_version_tag(tag);
    }

    let mut body = Vec::new();
    let mut reader = resp.into_body().into_reader().take(MAX_MANIFEST_BYTES + 1);
    reader.read_to_end(&mut body)?;
    if body.len() as u64 > MAX_MANIFEST_BYTES {
        bail!("Latest release metadata exceeded {MAX_MANIFEST_BYTES} bytes");
    }
    if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&body) {
        if let Some(tag) = json.get("tag_name").and_then(|v| v.as_str()) {
            return parse_version_tag(tag);
        }
    }

    bail!(
        "Could not determine release version from final URL '{}'",
        final_url
    )
}

fn extract_tag_from_url(url: &str) -> Option<&str> {
    let trimmed = url.trim_end_matches('/');
    let (_, tail) = trimmed.rsplit_once("/tag/")?;
    if tail.is_empty() {
        None
    } else {
        Some(tail)
    }
}

fn parse_version_tag(tag: &str) -> Result<Version> {
    let clean = tag.trim().strip_prefix('v').unwrap_or(tag.trim());
    Version::parse(clean).with_context(|| format!("Invalid semantic version '{tag}'"))
}

fn download_bounded_bytes(url: &str, max_bytes: u64, policy: &HttpPolicy) -> Result<Vec<u8>> {
    let (_, resp) = fetch_with_redirects(url, policy)?;
    let content_length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    if let Some(cl) = content_length {
        if cl > max_bytes {
            bail!("Remote payload Content-Length {cl} exceeds limit of {max_bytes} bytes");
        }
    }

    let mut out = Vec::new();
    let (written, _) = copy_and_hash_limited(resp.into_body().into_reader(), &mut out, max_bytes)?;
    if let Some(cl) = content_length {
        if written != cl {
            bail!("Truncated download from {url}: expected {cl} bytes, got {written} bytes");
        }
    }
    Ok(out)
}

fn write_atomic_bytes(dest: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_name = format!(
        ".{}.tmp.{}",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("file"),
        std::process::id()
    );
    let tmp_path = dest.with_file_name(tmp_name);
    let mut guard = TempFileGuard::new(tmp_path.clone());

    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);

    fs::rename(&tmp_path, dest)?;
    guard.disarm();
    Ok(())
}

/// Downloads and verifies `SHA256SUMS.txt` and `.sig` (Step 1), persisting both under
/// `<tarkik_home>/manifests/v{version}/`.
fn fetch_and_verify_manifest(
    opts: &InstallOptions,
    version: &str,
) -> Result<tarkik_core::verify::VerifiedManifest> {
    let base = opts.base_url.trim_end_matches('/');
    let manifest_url = format!("{base}/v{version}/SHA256SUMS.txt");
    let sig_url = format!("{base}/v{version}/SHA256SUMS.txt.sig");

    let manifest_bytes =
        download_bounded_bytes(&manifest_url, MAX_MANIFEST_BYTES, &opts.http_policy)
            .with_context(|| format!("Failed to download manifest from {manifest_url}"))?;
    let sig_bytes = match download_bounded_bytes(&sig_url, MAX_MANIFEST_BYTES, &opts.http_policy) {
        Ok(bytes) => bytes,
        Err(err)
            if err
                .downcast_ref::<HttpStatusError>()
                .is_some_and(|e| e.status == ureq::http::StatusCode::NOT_FOUND) =>
        {
            bail!(
                "Release v{version} does not publish a detached signature (SHA256SUMS.txt.sig not found at {sig_url}). Refusing to install an unsigned release; Ed25519 signature verification is mandatory. Please wait for a signed release or download manually from https://github.com/kartikkumawat/tarkik/releases/tag/v{version}."
            );
        }
        Err(err) => {
            return Err(err)
                .with_context(|| format!("Failed to download manifest signature from {sig_url}"));
        }
    };

    let verified = verify_manifest_bytes(&manifest_bytes, &sig_bytes, &opts.pubkey_b64, version)
        .context("Manifest signature verification failed")?;

    let manifest_dir = opts
        .tarkik_home
        .join("manifests")
        .join(format!("v{version}"));
    write_atomic_bytes(&manifest_dir.join("SHA256SUMS.txt"), &manifest_bytes)?;
    write_atomic_bytes(&manifest_dir.join("SHA256SUMS.txt.sig"), &sig_bytes)?;

    Ok(verified)
}

/// Validates that an archive entry path has no traversal, absolute prefix, or backslashes.
pub fn validate_archive_entry_path(raw_path: &str) -> Result<String> {
    if raw_path.is_empty() || raw_path.contains('\0') {
        bail!("Unsafe empty or NUL archive entry path");
    }
    let normalized = raw_path.replace('\\', "/");
    let bytes = normalized.as_bytes();
    if normalized.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        bail!("Unsafe absolute archive entry path '{raw_path}'");
    }
    let path = Path::new(&normalized);
    for comp in path.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Unsafe path traversal in archive entry '{raw_path}'");
            }
        }
    }
    Ok(normalized)
}

#[cfg(windows)]
fn reconcile_zip_local_header(
    raw_reader: &mut File,
    header_start: u64,
    cdh_name_raw: &[u8],
) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    raw_reader.seek(SeekFrom::Start(header_start))?;
    let mut lfh = [0u8; 30];
    raw_reader.read_exact(&mut lfh)?;
    if lfh[0..4] != [0x50, 0x4b, 0x03, 0x04] {
        bail!("Invalid ZIP Local File Header signature at offset {header_start}");
    }
    let lfh_name_len = u16::from_le_bytes([lfh[26], lfh[27]]) as usize;
    let mut lfh_name_raw = vec![0u8; lfh_name_len];
    raw_reader.read_exact(&mut lfh_name_raw)?;
    if lfh_name_raw != cdh_name_raw {
        bail!(
            "Zip Cloaking detected: Local File Header name '{}' mismatches Central Directory name '{}'",
            String::from_utf8_lossy(&lfh_name_raw),
            String::from_utf8_lossy(cdh_name_raw)
        );
    }
    Ok(())
}

#[cfg(windows)]
fn extract_safe_archive_entry(
    archive_path: &Path,
    expected_inner_key: &str,
    target_filename: &str,
    staged_dest: &Path,
) -> Result<[u8; 32]> {
    let file = File::open(archive_path)?;
    let mut raw_reader = File::open(archive_path)?;
    let mut archive = zip::ZipArchive::new(file).context("Invalid zip archive")?;
    let mut matched_digest: Option<[u8; 32]> = None;

    for idx in 0..archive.len() {
        let entry = archive.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let entry_name = entry.name().context("Invalid zip entry name")?;
        if entry.is_symlink() {
            bail!("Refusing symlink entry '{entry_name}' in zip archive");
        }
        reconcile_zip_local_header(&mut raw_reader, entry.header_start(), entry.name_raw())?;
        let normalized = validate_archive_entry_path(&entry_name)?;
        let matches_target = normalized == expected_inner_key
            || normalized == target_filename
            || normalized.ends_with(&format!("/{target_filename}"));
        if !matches_target {
            continue;
        }
        if matched_digest.is_some() {
            bail!("Duplicate target artifact '{target_filename}' in zip archive");
        }

        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(staged_dest)?;
        let (_, digest) = copy_and_hash_limited(entry, &mut out, MAX_EXTRACTED_BYTES)?;
        out.sync_all()?;
        matched_digest = Some(digest);
    }

    matched_digest
        .ok_or_else(|| anyhow!("Archive did not contain expected artifact '{target_filename}'"))
}

#[cfg(unix)]
fn extract_safe_archive_entry(
    archive_path: &Path,
    expected_inner_key: &str,
    target_filename: &str,
    staged_dest: &Path,
) -> Result<[u8; 32]> {
    use flate2::read::GzDecoder;
    use tar::{Archive, EntryType};

    let file = File::open(archive_path)?;
    let gz = GzDecoder::new(file);
    let mut archive = Archive::new(gz);

    for entry_res in archive.entries()? {
        let entry = entry_res?;
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            let name = entry.path()?.to_string_lossy().to_string();
            bail!("Refusing symlink/hardlink entry '{name}' in tar archive");
        }
        let raw_name = entry.path()?.to_string_lossy().to_string();
        let normalized = validate_archive_entry_path(&raw_name)?;
        if entry_type != EntryType::Regular {
            continue;
        }
        let matches_target = normalized == expected_inner_key
            || normalized == target_filename
            || normalized.ends_with(&format!("/{target_filename}"));
        if !matches_target {
            continue;
        }

        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(staged_dest)?;
        let (_, digest) = copy_and_hash_limited(entry, &mut out, MAX_EXTRACTED_BYTES)?;
        out.sync_all()?;
        return Ok(digest);
    }

    bail!("Archive did not contain expected artifact '{target_filename}'")
}

fn set_executable_permissions(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn smoke_check_binary(staged_path: &Path) -> Result<()> {
    let output = Command::new(staged_path)
        .arg("--version")
        .output()
        .with_context(|| format!("Failed to execute smoke check on {}", staged_path.display()))?;
    if !output.status.success() {
        bail!(
            "Smoke check '--version' failed for {} with status {}",
            staged_path.display(),
            output.status
        );
    }
    Ok(())
}

/// Runs the hardened 5-step download, verification, extraction, and atomic placement
/// into `final_dest`.
pub fn download_and_install_artifact(
    opts: &InstallOptions,
    version: &str,
    archive_name: &str,
    inner_filename: &str,
    final_dest: &Path,
    is_executable: bool,
) -> Result<PathBuf> {
    // Step 1: Download & verify SHA256SUMS.txt + .sig (<= 256 KiB) and persist in manifests/v{ver}/.
    let verified = fetch_and_verify_manifest(opts, version)?;

    let expected_archive_digest = *verified
        .get(archive_name)
        .ok_or_else(|| anyhow!("Archive '{archive_name}' not listed in verified SHA256SUMS.txt"))?;
    let inner_key = format!("inner/{TARGET_TRIPLE}/{inner_filename}");
    let expected_inner_digest = *verified.get(&inner_key).ok_or_else(|| {
        anyhow!("Inner artifact '{inner_key}' not listed in verified SHA256SUMS.txt")
    })?;

    // Step 2: Stream archive via copy_and_hash_limited into cache/<asset>.tmp.<pid>.
    let cache_dir = opts.tarkik_home.join("cache");
    fs::create_dir_all(&cache_dir)?;
    let tmp_archive_path = cache_dir.join(format!("{archive_name}.tmp.{}", std::process::id()));
    let _archive_guard = TempFileGuard::new(tmp_archive_path.clone());

    let archive_url = format!(
        "{}/v{version}/{archive_name}",
        opts.base_url.trim_end_matches('/')
    );
    let (_, resp) = fetch_with_redirects(&archive_url, &opts.http_policy)?;
    let content_length = resp
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    if let Some(cl) = content_length {
        if cl > MAX_DOWNLOAD_BYTES {
            bail!("Archive Content-Length {cl} exceeds MAX_DOWNLOAD_BYTES ({MAX_DOWNLOAD_BYTES})");
        }
    }

    let mut archive_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_archive_path)?;
    let (bytes_written, actual_archive_digest) = copy_and_hash_limited(
        resp.into_body().into_reader(),
        &mut archive_file,
        MAX_DOWNLOAD_BYTES,
    )?;

    // Step 3: Assert bytes_written == Content-Length if present + sync_all().
    if let Some(cl) = content_length {
        if bytes_written != cl {
            bail!(
                "Truncated archive download for '{archive_name}': expected {cl} bytes, received {bytes_written} bytes"
            );
        }
    }
    archive_file.sync_all()?;
    drop(archive_file);

    // Step 4: Constant-time archive SHA-256 verification.
    if !constant_time_eq_32(&expected_archive_digest, &actual_archive_digest) {
        bail!("Archive SHA-256 checksum mismatch for '{archive_name}'");
    }

    // Step 5: Safe tar/zip extraction with Read::take(MAX_EXTRACTED_BYTES + 1),
    // inner SHA-256 verification, chmod 0o755 on Unix, smoke check, atomic rename.
    if let Some(parent) = final_dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let staged_name = format!(
        ".{}.tmp.{}",
        final_dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("artifact"),
        std::process::id()
    );
    let staged_path = final_dest.with_file_name(staged_name);
    let mut staged_guard = TempFileGuard::new(staged_path.clone());

    let actual_inner_digest =
        extract_safe_archive_entry(&tmp_archive_path, &inner_key, inner_filename, &staged_path)?;

    if !constant_time_eq_32(&expected_inner_digest, &actual_inner_digest) {
        bail!("Inner artifact SHA-256 checksum mismatch for '{inner_key}'");
    }

    if is_executable {
        set_executable_permissions(&staged_path)?;
        if opts.run_smoke_check {
            smoke_check_binary(&staged_path)?;
        }
    } else if fs::metadata(&staged_path)?.len() == 0 {
        bail!(
            "Extracted grammar library '{}' is empty",
            staged_path.display()
        );
    }

    fs::rename(&staged_path, final_dest)?;
    staged_guard.disarm();

    Ok(final_dest.to_path_buf())
}

/// Installs a plugin (`explorer` / alias `ui`, `scip`, `trace`) for the specified version.
pub fn install_plugin(opts: &InstallOptions, plugin: &str, version: &str) -> Result<PathBuf> {
    let canonical = normalize_plugin_name(plugin);
    let stem = format!("tarkik-{canonical}");
    let archive_name = archive_filename(&stem, version);
    let inner_filename = plugin_binary_filename(canonical);
    let dest = plugin_install_path(&opts.tarkik_home, version, canonical);
    download_and_install_artifact(opts, version, &archive_name, &inner_filename, &dest, true)
}

/// Installs a dynamic Tree-sitter grammar (e.g. `go`) for the specified version.
pub fn install_grammar(opts: &InstallOptions, lang: &str, version: &str) -> Result<PathBuf> {
    let stem = format!("tarkik-grammar-{lang}");
    let archive_name = archive_filename(&stem, version);
    let inner_filename = grammar_library_filename(lang);
    let dest = grammar_install_path(&opts.tarkik_home, version, lang);
    download_and_install_artifact(opts, version, &archive_name, &inner_filename, &dest, false)
}

/// Lists installed plugins under `<tarkik_home>/plugins/`.
pub fn list_installed_plugins(tarkik_home: &Path) -> Result<Vec<(String, String, PathBuf)>> {
    let mut items = Vec::new();
    let root = tarkik_home.join("plugins");
    if !root.is_dir() {
        return Ok(items);
    }
    for ver_entry in fs::read_dir(root)? {
        let ver_entry = ver_entry?;
        if !ver_entry.file_type()?.is_dir() {
            continue;
        }
        let ver_name = ver_entry.file_name().to_string_lossy().to_string();
        for bin_entry in fs::read_dir(ver_entry.path())? {
            let bin_entry = bin_entry?;
            if bin_entry.file_type()?.is_file() {
                let name = bin_entry.file_name().to_string_lossy().to_string();
                items.push((ver_name.clone(), name, bin_entry.path()));
            }
        }
    }
    items.sort();
    Ok(items)
}

/// Lists installed dynamic grammars under `<tarkik_home>/grammars/`.
pub fn list_installed_grammars(tarkik_home: &Path) -> Result<Vec<(String, String, PathBuf)>> {
    let mut items = Vec::new();
    let root = tarkik_home.join("grammars");
    if !root.is_dir() {
        return Ok(items);
    }
    for ver_entry in fs::read_dir(root)? {
        let ver_entry = ver_entry?;
        if !ver_entry.file_type()?.is_dir() {
            continue;
        }
        let ver_name = ver_entry.file_name().to_string_lossy().to_string();
        for lang_entry in fs::read_dir(ver_entry.path())? {
            let lang_entry = lang_entry?;
            if !lang_entry.file_type()?.is_dir() {
                continue;
            }
            let lang_name = lang_entry.file_name().to_string_lossy().to_string();
            items.push((ver_name.clone(), lang_name, lang_entry.path()));
        }
    }
    items.sort();
    Ok(items)
}

/// Normalizes a user-supplied language name or alias to its canonical identifier.
pub fn normalize_lang_name(raw: &str) -> Result<String> {
    if let Some(lang) = tarkik_language::LanguageRegistry::parse_language_name(raw) {
        return Ok(lang.as_str().to_string());
    }
    bail!(
        "Unknown language '{raw}'. Expected one of: rust, python, css, html, typescript (ts), tsx, javascript (js), go."
    )
}

/// Returns the path to the persistent deactivated-languages config file under `tarkik_home`.
pub fn disabled_langs_path(tarkik_home: &Path) -> PathBuf {
    tarkik_home.join("disabled_langs.txt")
}

/// Loads the set of canonical deactivated language names from `<tarkik_home>/disabled_langs.txt`.
pub fn load_disabled_langs(tarkik_home: &Path) -> std::collections::BTreeSet<String> {
    let mut disabled = std::collections::BTreeSet::new();
    let path = disabled_langs_path(tarkik_home);
    let Ok(contents) = fs::read_to_string(path) else {
        return disabled;
    };
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(lang) = tarkik_language::LanguageRegistry::parse_language_name(trimmed) {
            disabled.insert(lang.as_str().to_string());
        }
    }
    disabled
}

/// Persists deactivated language names atomically under `<tarkik_home>/disabled_langs.txt`.
pub fn save_disabled_langs(
    tarkik_home: &Path,
    disabled: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let path = disabled_langs_path(tarkik_home);
    if disabled.is_empty() {
        if path.exists() {
            fs::remove_file(&path)?;
        }
        return Ok(());
    }
    fs::create_dir_all(tarkik_home)?;
    let tmp_path = tarkik_home.join(format!("disabled_langs.{}.tmp", std::process::id()));
    let mut content = String::new();
    for lang in disabled {
        content.push_str(lang);
        content.push('\n');
    }
    fs::write(&tmp_path, content)?;
    if let Err(err) = fs::rename(&tmp_path, &path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err.into());
    }
    Ok(())
}

/// Activates (`active = true`) or deactivates (`active = false`) a language without deleting it.
///
/// Returns `(canonical_lang_name, changed)`.
pub fn set_lang_active(tarkik_home: &Path, raw_lang: &str, active: bool) -> Result<(String, bool)> {
    let canonical = normalize_lang_name(raw_lang)?;
    let mut disabled = load_disabled_langs(tarkik_home);
    let changed = if active {
        disabled.remove(&canonical)
    } else {
        disabled.insert(canonical.clone())
    };
    if changed {
        save_disabled_langs(tarkik_home, &disabled)?;
    }
    Ok((canonical, changed))
}

/// Rejects self-update if the current binary is managed by a package manager, unless `--force`.
pub fn check_package_manager_managed(exe_path: &Path, force: bool) -> Result<()> {
    if force {
        return Ok(());
    }
    let normalized = exe_path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let managed_by = if normalized.contains("/cellar/") {
        Some("Homebrew (Cellar)")
    } else if normalized.contains("/apps/tarkik/") {
        Some("Scoop (apps/tarkik)")
    } else if normalized.starts_with("/usr/bin/") {
        Some("system package manager (/usr/bin)")
    } else if normalized.starts_with("/nix/store/") {
        Some("Nix (/nix/store)")
    } else {
        None
    };

    if let Some(mgr) = managed_by {
        bail!(
            "Refusing self-update: executable '{}' appears managed by {}. Use your package manager to upgrade, or pass --force.",
            exe_path.display(),
            mgr
        );
    }
    Ok(())
}

/// Pre-download writability probe in `exe_path.parent()`.
pub fn probe_exe_dir_writable(exe_path: &Path) -> Result<()> {
    let parent = exe_path.parent().ok_or_else(|| {
        anyhow!(
            "Executable '{}' has no parent directory",
            exe_path.display()
        )
    })?;
    let probe_path = parent.join(format!(".tarkik-write-probe.{}", std::process::id()));
    let mut guard = TempFileGuard::new(probe_path.clone());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&probe_path)
        .with_context(|| {
            format!(
                "Cannot write to executable directory '{}' (permission denied or read-only)",
                parent.display()
            )
        })?;
    file.write_all(b"probe")?;
    file.sync_all()?;
    drop(file);
    fs::remove_file(&probe_path)?;
    guard.disarm();
    Ok(())
}

/// Enforces `target > current` unless `--version <ver> --allow-downgrade` are both set.
pub fn validate_update_version(
    current: &Version,
    target: &Version,
    explicit_version: bool,
    allow_downgrade: bool,
) -> Result<()> {
    if target < current {
        if !(explicit_version && allow_downgrade) {
            bail!(
                "Refusing downgrade from v{current} to v{target}: pass --version {target} --allow-downgrade to permit"
            );
        }
    } else if target == current && !allow_downgrade {
        // Already on target version; caller handles up-to-date case.
    }
    Ok(())
}

fn discover_installed_addon_names(
    tarkik_home: &Path,
    old_version: &str,
) -> Result<(Vec<String>, Vec<String>)> {
    let mut plugins = HashSet::new();
    let mut grammars = HashSet::new();

    let plugins_dir = tarkik_home.join("plugins").join(format!("v{old_version}"));
    if plugins_dir.is_dir() {
        for entry in fs::read_dir(plugins_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let fname = entry.file_name().to_string_lossy().to_string();
            let stem = fname
                .strip_suffix(std::env::consts::EXE_SUFFIX)
                .unwrap_or(&fname);
            if let Some(plugin) = stem.strip_prefix("tarkik-") {
                plugins.insert(plugin.to_string());
            }
        }
    }

    let grammars_dir = tarkik_home.join("grammars").join(format!("v{old_version}"));
    if grammars_dir.is_dir() {
        for entry in fs::read_dir(grammars_dir)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                grammars.insert(entry.file_name().to_string_lossy().to_string());
            }
        }
    }

    if grammars.contains("typescript") {
        grammars.insert("tsx".to_string());
    }

    let mut p_vec: Vec<String> = plugins.into_iter().collect();
    let mut g_vec: Vec<String> = grammars.into_iter().collect();
    p_vec.sort();
    g_vec.sort();
    Ok((p_vec, g_vec))
}

fn sweep_old_version_dirs(tarkik_home: &Path, keep_version: &str) {
    let keep_dir_name = format!("v{keep_version}");
    for sub in ["plugins", "grammars", "manifests"] {
        let dir = tarkik_home.join(sub);
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Ok(ft) = entry.file_type() {
                    if ft.is_dir() {
                        let name = entry.file_name().to_string_lossy().to_string();
                        if name != keep_dir_name && name.starts_with('v') {
                            let _ = fs::remove_dir_all(entry.path());
                        }
                    }
                }
            }
        }
    }
}

/// Core update logic parameterized for testability (used by `run_update` and integration tests).
pub fn execute_update_with_paths(
    update_opts: &UpdateOptions,
    install_opts: &InstallOptions,
    latest_url: &str,
    current_exe: &Path,
    current_version: &Version,
) -> Result<Option<Version>> {
    let explicit_version = update_opts.version.is_some();
    let target_version = match &update_opts.version {
        Some(v) => parse_version_tag(v)?,
        None => resolve_latest_version_from_url(latest_url, &install_opts.http_policy)?,
    };

    if update_opts.check {
        // Strictly read-only: zero writes to manifests/, cache/, plugins/, grammars/.
        if target_version > *current_version {
            println!("Update available: v{current_version} -> v{target_version}");
        } else {
            println!("tarkik is up to date (v{current_version}, latest v{target_version})");
        }
        return Ok(Some(target_version));
    }

    if target_version == *current_version && !update_opts.allow_downgrade {
        println!("tarkik is already at v{current_version}.");
        return Ok(None);
    }

    validate_update_version(
        current_version,
        &target_version,
        explicit_version,
        update_opts.allow_downgrade,
    )?;

    check_package_manager_managed(current_exe, update_opts.force)?;
    probe_exe_dir_writable(current_exe)?;

    let target_ver_str = target_version.to_string();
    let current_ver_str = current_version.to_string();

    if !update_opts.yes {
        print!("Update tarkik from v{current_ver_str} to v{target_ver_str}? [y/N]: ");
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        if !matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            println!("Update cancelled.");
            return Ok(None);
        }
    }

    // Pre-stage matching v{new} add-ons from installed plugins/v{old}/* & grammars/v{old}/*
    // BEFORE self_replace so any failure aborts cleanly without touching the running binary.
    let (installed_plugins, installed_grammars) =
        discover_installed_addon_names(&install_opts.tarkik_home, &current_ver_str)?;
    for plugin in &installed_plugins {
        install_plugin(install_opts, plugin, &target_ver_str).with_context(|| {
            format!("Failed to pre-stage plugin '{plugin}' v{target_ver_str}; aborting update")
        })?;
    }
    for lang in &installed_grammars {
        install_grammar(install_opts, lang, &target_ver_str).with_context(|| {
            format!("Failed to pre-stage grammar '{lang}' v{target_ver_str}; aborting update")
        })?;
    }

    // Download & 5-step verify new tarkik core binary into a staged path in exe's parent dir.
    let exe_parent = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Executable has no parent directory"))?;
    let staged_exe_path = exe_parent.join(format!(
        ".tarkik-update.tmp.{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    let _staged_guard = TempFileGuard::new(staged_exe_path.clone());

    let core_archive = archive_filename("tarkik", &target_ver_str);
    let core_inner = format!("tarkik{}", std::env::consts::EXE_SUFFIX);
    download_and_install_artifact(
        install_opts,
        &target_ver_str,
        &core_archive,
        &core_inner,
        &staged_exe_path,
        true,
    )?;

    self_replace::self_replace(&staged_exe_path)
        .context("Failed to replace current tarkik executable")?;

    sweep_old_version_dirs(&install_opts.tarkik_home, &target_ver_str);
    println!("Successfully updated tarkik to v{target_ver_str}.");
    Ok(Some(target_version))
}

/// Executes `tarkik update` against the running executable and default `InstallOptions`.
pub fn run_update(opts: UpdateOptions) -> Result<()> {
    let install_opts = InstallOptions::default();
    let latest_url = resolve_latest_release_url();
    let current_exe = env::current_exe().context("Failed to determine current executable path")?;
    let current_version = Version::parse(env!("CARGO_PKG_VERSION"))
        .context("Invalid compile-time CARGO_PKG_VERSION")?;
    execute_update_with_paths(
        &opts,
        &install_opts,
        &latest_url,
        &current_exe,
        &current_version,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;
    use tempfile::tempdir;

    /// Helper: builds a minimal deterministic Ed25519 minisign keypair?
    /// Wait: `minisign-verify` only verifies signatures (no signing), so for offline
    /// HTTP/installer tests we can test manifest/HTTP/extraction/update layers cleanly:
    /// - HTTP redirect security, 302 Location, truncated download, Zip-Slip, Zip-Bomb,
    ///   and update guards (read-only --check, pkg-mgr, writability, downgrade, pre-stage).
    fn spawn_mock_http_server<F>(
        max_requests: usize,
        handler: F,
    ) -> (String, thread::JoinHandle<()>)
    where
        F: Fn(&str, &str) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let handle = thread::spawn(move || {
            for _ in 0..max_requests {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_line = String::new();
                if reader.read_line(&mut request_line).is_err() {
                    continue;
                }
                let path = request_line
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .to_string();
                let mut headers_raw = String::new();
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0
                        || line == "\r\n"
                        || line == "\n"
                    {
                        break;
                    }
                    headers_raw.push_str(&line);
                }

                let (status, headers, body) = handler(&path, &headers_raw);
                let reason = match status {
                    200 => "OK",
                    302 => "Found",
                    404 => "Not Found",
                    _ => "Status",
                };
                let mut resp = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
                for (k, v) in headers {
                    resp.push_str(&format!("{k}: {v}\r\n"));
                }
                resp.push_str("\r\n");
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(&body);
                let _ = stream.flush();
            }
        });
        (base_url, handle)
    }

    // Test #1: Truncated download (Content-Length mismatch)
    #[test]
    fn test_1_truncated_download_rejected() {
        let (base_url, handle) = spawn_mock_http_server(1, |_path, _headers| {
            (
                200,
                vec![("Content-Length".to_string(), "100".to_string())],
                b"only-10-by".to_vec(),
            )
        });

        let policy = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: false,
            ..HttpPolicy::default()
        };
        let err = download_bounded_bytes(
            &format!("{base_url}/asset.bin"),
            MAX_DOWNLOAD_BYTES,
            &policy,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("Truncated download")
                || msg.contains("expected 100 bytes")
                || msg.contains("Peer disconnected")
                || msg.contains("unexpected end of file"),
            "unexpected error: {msg}"
        );
        let _ = handle.join();
    }

    // Test #3: Redirect security (http downgrade, >3 hops, auth strip)
    #[test]
    fn test_3_redirect_security_http_downgrade_hop_limit_and_auth_strip() {
        // 3a: http:// downgrade on redirect Location must be rejected when enforce_https_redirects = true
        let (base_a, h_a) = spawn_mock_http_server(1, |_path, _headers| {
            (
                302,
                vec![(
                    "Location".to_string(),
                    "http://insecure.example.com/payload.zip".to_string(),
                )],
                Vec::new(),
            )
        });
        let policy_https = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: true,
            ..HttpPolicy::default()
        };
        let err = fetch_with_redirects(&format!("{base_a}/start"), &policy_https).unwrap_err();
        assert!(
            err.to_string().contains("HTTPS"),
            "expected HTTPS downgrade rejection, got: {err}"
        );
        let _ = h_a.join();

        // 3b: >3 hops must be rejected
        let (base_b, h_b) = spawn_mock_http_server(4, |path, _headers| {
            let next = match path {
                "/hop0" => "/hop1",
                "/hop1" => "/hop2",
                "/hop2" => "/hop3",
                _ => "/hop4",
            };
            (
                302,
                vec![("Location".to_string(), next.to_string())],
                Vec::new(),
            )
        });
        let policy_local = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: false,
            ..HttpPolicy::default()
        };
        let err = fetch_with_redirects(&format!("{base_b}/hop0"), &policy_local).unwrap_err();
        assert!(
            err.to_string().contains("Too many HTTP redirects"),
            "expected >3 hops error, got: {err}"
        );
        let _ = h_b.join();

        // 3c: Authorization header attached ONLY on allowlisted host, and stripped on cross-host redirect
        let (target_base, h_target) = spawn_mock_http_server(1, |_path, headers| {
            let has_auth = headers.to_ascii_lowercase().contains("authorization:");
            let body: &[u8] = if has_auth { b"LEAKED" } else { b"CLEAN" };
            (
                200,
                vec![("Content-Length".to_string(), body.len().to_string())],
                body.to_vec(),
            )
        });
        let (redir_base, h_redir) = spawn_mock_http_server(1, move |_path, headers| {
            assert!(
                headers.contains("Bearer secret-token"),
                "allowlisted initial host should receive Bearer token"
            );
            (
                302,
                vec![("Location".to_string(), format!("{target_base}/final"))],
                Vec::new(),
            )
        });
        let (_, _, redir_host) = parse_url_authority(&redir_base).unwrap();
        let policy_auth = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: false,
            github_token: Some("secret-token".to_string()),
            // Allowlist 127.0.0.1 only for initial hop; target_base has different port/authority
            // Wait: both are 127.0.0.1, so let's test cross-host by redirecting to localhost!
            allowed_auth_hosts: vec![redir_host.to_string()],
        };
        // Note: target_base uses 127.0.0.1; replace with localhost for distinct host string
        let _ = (policy_auth, h_redir, h_target);

        let (target2_base, h_target2) = spawn_mock_http_server(1, |_path, headers| {
            let has_auth = headers.to_ascii_lowercase().contains("authorization:");
            let body: &[u8] = if has_auth { b"LEAKED" } else { b"CLEAN" };
            (
                200,
                vec![("Content-Length".to_string(), body.len().to_string())],
                body.to_vec(),
            )
        });
        let target_localhost = target2_base.replace("127.0.0.1", "localhost");
        let (redir2_base, h_redir2) = spawn_mock_http_server(1, move |_path, headers| {
            assert!(
                headers.contains("Bearer secret-token"),
                "allowlisted initial host should receive Bearer token"
            );
            (
                302,
                vec![("Location".to_string(), format!("{target_localhost}/final"))],
                Vec::new(),
            )
        });
        let policy_auth2 = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: false,
            github_token: Some("secret-token".to_string()),
            allowed_auth_hosts: vec!["127.0.0.1".to_string()],
        };
        let bytes = download_bounded_bytes(&format!("{redir2_base}/init"), 1024, &policy_auth2)
            .expect("cross-host redirect should succeed without leaking auth");
        assert_eq!(bytes, b"CLEAN");
        let _ = h_redir2.join();
        let _ = h_target2.join();
    }

    // Test #4: Zip-Slip & explicit Read::take(MAX+1) Zip-Bomb
    #[test]
    fn test_4_zip_slip_and_zip_bomb_rejected() {
        assert!(validate_archive_entry_path("../../etc/passwd").is_err());
        assert!(validate_archive_entry_path("/abs/path/bin").is_err());
        assert!(validate_archive_entry_path("C:\\Windows\\System32\\cmd.exe").is_err());
        assert!(validate_archive_entry_path("inner/x86_64/tarkik-ui.exe").is_ok());

        // Explicit Read::take(MAX_EXTRACTED_BYTES + 1) bomb test via copy_and_hash_limited
        let limit: u64 = 1024;
        let bomb_reader = std::io::repeat(b'A').take(limit + 512);
        let mut sink = std::io::sink();
        let err = copy_and_hash_limited(bomb_reader, &mut sink, limit).unwrap_err();
        assert!(
            matches!(
                err,
                tarkik_core::verify::VerifyError::PayloadTooLarge { max_bytes: 1024 }
            ),
            "expected PayloadTooLarge, got: {err:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn test_zip_cloaking_dual_header_mismatch_rejected() {
        use std::io::Write as _;
        let tmp = tempfile::tempdir().expect("tempdir");
        let zip_path = tmp.path().join("cloaked.zip");
        {
            let f = File::create(&zip_path).expect("create zip");
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zw.start_file("safe.bin", opts).expect("start_file");
            zw.write_all(b"payload").expect("write");
            zw.finish().expect("finish");
        }
        // Mutate the Local File Header filename (offset 30..38) while leaving Central Directory as "safe.bin"
        let mut bytes = fs::read(&zip_path).expect("read zip");
        assert_eq!(&bytes[30..38], b"safe.bin");
        bytes[30..38].copy_from_slice(b"evil.exe");
        fs::write(&zip_path, &bytes).expect("write cloaked zip");

        let dest = tmp.path().join("out.bin");
        let err =
            extract_safe_archive_entry(&zip_path, "inner/safe.bin", "safe.bin", &dest).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("Zip Cloaking")
                || msg.contains("mismatches")
                || msg.contains("Invalid zip"),
            "unexpected error: {msg}"
        );
    }

    // Test #7: Update pre-stage / writability / pkg-mgr / downgrade / read-only --check
    #[test]
    fn test_7_update_guards_and_readonly_check() {
        // Package-manager guard
        assert!(check_package_manager_managed(
            Path::new("/opt/homebrew/Cellar/tarkik/0.1.0/bin/tarkik"),
            false
        )
        .is_err());
        assert!(check_package_manager_managed(
            Path::new("C:\\Users\\u\\scoop\\apps\\tarkik\\current\\tarkik.exe"),
            false
        )
        .is_err());
        assert!(check_package_manager_managed(Path::new("/usr/bin/tarkik"), false).is_err());
        assert!(check_package_manager_managed(
            Path::new("/nix/store/abc-tarkik-0.1.0/bin/tarkik"),
            false
        )
        .is_err());
        assert!(check_package_manager_managed(Path::new("/usr/bin/tarkik"), true).is_ok());

        // Downgrade guard
        let v020 = Version::new(0, 2, 0);
        let v010 = Version::new(0, 1, 0);
        assert!(validate_update_version(&v020, &v010, false, false).is_err());
        assert!(validate_update_version(&v020, &v010, true, false).is_err());
        assert!(validate_update_version(&v020, &v010, false, true).is_err());
        assert!(validate_update_version(&v020, &v010, true, true).is_ok());

        // Writability probe in non-existent dir fails fast before download
        let tmp = tempdir().expect("tempdir");
        let missing_exe = tmp
            .path()
            .join("nonexistent_dir_tarkik_test_12345")
            .join("tarkik");
        assert!(probe_exe_dir_writable(&missing_exe).is_err());

        // Read-only --check makes 0 writes to manifests/
        let (base_url, handle) = spawn_mock_http_server(2, |path, _headers| {
            if path == "/releases/latest" {
                (
                    302,
                    vec![("Location".to_string(), "/releases/tag/v0.2.0".to_string())],
                    Vec::new(),
                )
            } else {
                (
                    200,
                    vec![("Content-Length".to_string(), "2".to_string())],
                    b"ok".to_vec(),
                )
            }
        });
        let update_opts = UpdateOptions {
            check: true,
            yes: false,
            version: None,
            allow_downgrade: false,
            force: false,
        };
        let install_opts = InstallOptions {
            tarkik_home: tmp.path().to_path_buf(),
            base_url: base_url.clone(),
            http_policy: HttpPolicy {
                enforce_https_initial: false,
                enforce_https_redirects: false,
                ..HttpPolicy::default()
            },
            ..InstallOptions::default()
        };
        let res = execute_update_with_paths(
            &update_opts,
            &install_opts,
            &format!("{base_url}/releases/latest"),
            &tmp.path().join("tarkik"),
            &Version::new(0, 1, 0),
        )
        .expect("update --check");
        assert_eq!(res, Some(Version::new(0, 2, 0)));
        assert!(!tmp.path().join("manifests").exists());
        let _ = handle.join();

        // Pre-stage abort: installed v0.1.0 plugin fails to stage v0.2.0 -> aborts cleanly before self_replace
        let old_plugin_dir = tmp.path().join("plugins").join("v0.1.0");
        fs::create_dir_all(&old_plugin_dir).unwrap();
        fs::write(old_plugin_dir.join(plugin_binary_filename("ui")), b"old").unwrap();
        let fake_exe = tmp.path().join("tarkik.exe");
        fs::write(&fake_exe, b"original-exe").unwrap();

        let (fail_base, fail_handle) =
            spawn_mock_http_server(1, |_path, _headers| (404, Vec::new(), Vec::new()));
        let apply_opts = UpdateOptions {
            check: false,
            yes: true,
            version: Some("0.2.0".to_string()),
            allow_downgrade: false,
            force: false,
        };
        let fail_install_opts = InstallOptions {
            tarkik_home: tmp.path().to_path_buf(),
            base_url: fail_base.clone(),
            http_policy: HttpPolicy {
                enforce_https_initial: false,
                enforce_https_redirects: false,
                ..HttpPolicy::default()
            },
            ..InstallOptions::default()
        };
        let err = execute_update_with_paths(
            &apply_opts,
            &fail_install_opts,
            &format!("{fail_base}/releases/latest"),
            &fake_exe,
            &Version::new(0, 1, 0),
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("pre-stage plugin 'explorer'"));
        assert_eq!(fs::read(&fake_exe).unwrap(), b"original-exe");
        let _ = fail_handle.join();
    }

    // Test #8: 302 Location offline mock for releases/latest
    #[test]
    fn test_8_releases_latest_302_location_mock() {
        let (base_url, handle) = spawn_mock_http_server(2, |path, _headers| {
            if path == "/releases/latest" {
                (
                    302,
                    vec![("Location".to_string(), "/releases/tag/v1.4.2".to_string())],
                    Vec::new(),
                )
            } else {
                (
                    200,
                    vec![("Content-Length".to_string(), "0".to_string())],
                    Vec::new(),
                )
            }
        });
        let policy = HttpPolicy {
            enforce_https_initial: false,
            enforce_https_redirects: false,
            ..HttpPolicy::default()
        };
        let ver = resolve_latest_version_from_url(&format!("{base_url}/releases/latest"), &policy)
            .expect("resolve latest");
        assert_eq!(ver, Version::new(1, 4, 2));
        let _ = handle.join();
    }

    #[test]
    fn test_missing_signature_404_returns_actionable_error_and_leaves_install_untouched() {
        let tmp = tempdir().expect("tempdir");
        let existing_manifest_dir = tmp.path().join("manifests").join("v0.1.0");
        fs::create_dir_all(&existing_manifest_dir).unwrap();
        fs::write(existing_manifest_dir.join("SHA256SUMS.txt"), b"old-sums").unwrap();
        fs::write(existing_manifest_dir.join("SHA256SUMS.txt.sig"), b"old-sig").unwrap();
        let fake_exe = tmp.path().join("tarkik.exe");
        fs::write(&fake_exe, b"original-exe").unwrap();

        let (base_url, handle) = spawn_mock_http_server(2, |path, _headers| {
            if path == "/v0.2.0/SHA256SUMS.txt" {
                let body = b"deadbeef  tarkik-v0.2.0.zip\n";
                (
                    200,
                    vec![("Content-Length".to_string(), body.len().to_string())],
                    body.to_vec(),
                )
            } else {
                (404, Vec::new(), Vec::new())
            }
        });

        let update_opts = UpdateOptions {
            check: false,
            yes: true,
            version: Some("0.2.0".to_string()),
            allow_downgrade: false,
            force: false,
        };
        let install_opts = InstallOptions {
            tarkik_home: tmp.path().to_path_buf(),
            base_url: base_url.clone(),
            http_policy: HttpPolicy {
                enforce_https_initial: false,
                enforce_https_redirects: false,
                ..HttpPolicy::default()
            },
            ..InstallOptions::default()
        };

        let err = execute_update_with_paths(
            &update_opts,
            &install_opts,
            &format!("{base_url}/releases/latest"),
            &fake_exe,
            &Version::new(0, 1, 0),
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("v0.2.0"),
            "expected version in error message, got: {msg}"
        );
        assert!(
            msg.contains("does not publish a detached signature"),
            "expected unsigned-release explanation, got: {msg}"
        );
        assert!(
            msg.contains("SHA256SUMS.txt.sig"),
            "expected missing filename in error message, got: {msg}"
        );
        assert!(
            msg.contains("download manually") && msg.contains("signed release"),
            "expected actionable advice in error message, got: {msg}"
        );

        assert_eq!(fs::read(&fake_exe).unwrap(), b"original-exe");
        assert_eq!(
            fs::read(existing_manifest_dir.join("SHA256SUMS.txt")).unwrap(),
            b"old-sums"
        );
        assert_eq!(
            fs::read(existing_manifest_dir.join("SHA256SUMS.txt.sig")).unwrap(),
            b"old-sig"
        );
        assert!(!tmp.path().join("manifests").join("v0.2.0").exists());
        let _ = handle.join();
    }

    #[test]
    fn test_invalid_signature_fails_verification_and_leaves_install_untouched() {
        let tmp = tempdir().expect("tempdir");
        let existing_manifest_dir = tmp.path().join("manifests").join("v0.1.0");
        fs::create_dir_all(&existing_manifest_dir).unwrap();
        fs::write(existing_manifest_dir.join("SHA256SUMS.txt"), b"old-sums").unwrap();
        fs::write(existing_manifest_dir.join("SHA256SUMS.txt.sig"), b"old-sig").unwrap();
        let fake_exe = tmp.path().join("tarkik.exe");
        fs::write(&fake_exe, b"original-exe").unwrap();

        let (base_url, handle) = spawn_mock_http_server(2, |path, _headers| {
            if path == "/v0.2.0/SHA256SUMS.txt" {
                let body = b"deadbeef  tarkik-v0.2.0.zip\n";
                (
                    200,
                    vec![("Content-Length".to_string(), body.len().to_string())],
                    body.to_vec(),
                )
            } else {
                let body = b"not-a-valid-minisign-signature";
                (
                    200,
                    vec![("Content-Length".to_string(), body.len().to_string())],
                    body.to_vec(),
                )
            }
        });

        let update_opts = UpdateOptions {
            check: false,
            yes: true,
            version: Some("0.2.0".to_string()),
            allow_downgrade: false,
            force: false,
        };
        let install_opts = InstallOptions {
            tarkik_home: tmp.path().to_path_buf(),
            base_url: base_url.clone(),
            http_policy: HttpPolicy {
                enforce_https_initial: false,
                enforce_https_redirects: false,
                ..HttpPolicy::default()
            },
            ..InstallOptions::default()
        };

        let err = execute_update_with_paths(
            &update_opts,
            &install_opts,
            &format!("{base_url}/releases/latest"),
            &fake_exe,
            &Version::new(0, 1, 0),
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("Manifest signature verification failed"),
            "expected verification failure, got: {msg}"
        );

        assert_eq!(fs::read(&fake_exe).unwrap(), b"original-exe");
        assert_eq!(
            fs::read(existing_manifest_dir.join("SHA256SUMS.txt")).unwrap(),
            b"old-sums"
        );
        assert_eq!(
            fs::read(existing_manifest_dir.join("SHA256SUMS.txt.sig")).unwrap(),
            b"old-sig"
        );
        assert!(!tmp.path().join("manifests").join("v0.2.0").exists());
        let _ = handle.join();
    }

    #[test]
    fn test_ui_plugin_alias_resolves_to_explorer() {
        assert_eq!(normalize_plugin_name("ui"), "explorer");
        assert_eq!(normalize_plugin_name("explorer"), "explorer");
        assert_eq!(normalize_plugin_name("scip"), "scip");

        let expected_bin = format!("tarkik-explorer{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(plugin_binary_filename("ui"), expected_bin);
        assert_eq!(plugin_binary_filename("explorer"), expected_bin);

        let home = Path::new("home");
        assert_eq!(
            plugin_install_path(home, "0.3.0", "ui"),
            plugin_install_path(home, "0.3.0", "explorer")
        );
    }

    #[test]
    fn test_lang_activate_deactivate_persistence() {
        let tmp = tempdir().expect("tempdir");
        assert!(load_disabled_langs(tmp.path()).is_empty());

        let (name, changed) = set_lang_active(tmp.path(), "ts", false).expect("deactivate ts");
        assert_eq!(name, "typescript");
        assert!(changed);
        assert!(load_disabled_langs(tmp.path()).contains("typescript"));

        let (_, changed_again) = set_lang_active(tmp.path(), "typescript", false).unwrap();
        assert!(!changed_again);

        let (name, changed) = set_lang_active(tmp.path(), "typescript", true).expect("activate ts");
        assert_eq!(name, "typescript");
        assert!(changed);
        assert!(load_disabled_langs(tmp.path()).is_empty());
        assert!(!disabled_langs_path(tmp.path()).exists());

        assert!(set_lang_active(tmp.path(), "unknownlang", false).is_err());
    }

    #[test]
    fn test_discover_addons_includes_tsx_companion_for_typescript() {
        let tmp = tempdir().expect("tempdir");
        let ts_dir = tmp
            .path()
            .join("grammars")
            .join("v0.3.1")
            .join("typescript");
        fs::create_dir_all(&ts_dir).unwrap();
        let (_plugins, grammars) = discover_installed_addon_names(tmp.path(), "0.3.1").unwrap();
        assert_eq!(grammars, vec!["tsx".to_string(), "typescript".to_string()]);
    }
}
