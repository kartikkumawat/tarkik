//! Canonical Capability Registry loader, validator, live auditor, and reporter.
//!
//! Cross-checks `capability/*.toml` against Tarkik's authoritative runtime registries
//! (`tarkik_language::SupportedLanguage` and `tarkik_language::dynamic::extension_to_lang_id`)
//! without duplicating parser configuration.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use tarkik_language::dynamic::extension_to_lang_id;
use tarkik_language::SupportedLanguage;

/// Authoritative list of all `SupportedLanguage` variants for live cross-checking.
const ALL_SUPPORTED_LANGUAGES: &[SupportedLanguage] = &[
    SupportedLanguage::Python,
    SupportedLanguage::Rust,
    SupportedLanguage::Go,
    SupportedLanguage::TypeScript,
    SupportedLanguage::Tsx,
    SupportedLanguage::JavaScript,
    SupportedLanguage::Css,
    SupportedLanguage::Html,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImplementationStatus {
    Supported,
    Partial,
    Planned,
    Missing,
    Unsupported,
    NotApplicable,
}

impl ImplementationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Partial => "partial",
            Self::Planned => "planned",
            Self::Missing => "missing",
            Self::Unsupported => "unsupported",
            Self::NotApplicable => "not_applicable",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    NotTested,
    UnitVerified,
    IntegrationVerified,
    E2eVerified,
    RealProjectVerified,
    Failed,
    Stale,
}

impl VerificationStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotTested => "not_tested",
            Self::UnitVerified => "unit_verified",
            Self::IntegrationVerified => "integration_verified",
            Self::E2eVerified => "e2e_verified",
            Self::RealProjectVerified => "real_project_verified",
            Self::Failed => "failed",
            Self::Stale => "stale",
        }
    }

    pub const fn is_passing_evidence(self) -> bool {
        matches!(
            self,
            Self::UnitVerified
                | Self::IntegrationVerified
                | Self::E2eVerified
                | Self::RealProjectVerified
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeatureEntry {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub entrypoints: Vec<String>,
    pub implementation_module: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub required_verification: VerificationStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeaturesFile {
    pub schema_version: u32,
    pub features: Vec<FeatureEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguageEntry {
    pub id: String,
    pub name: String,
    pub grammar_crate: String,
    pub delivery: String,
    #[serde(default)]
    pub companion_variants: Vec<String>,
    #[serde(default)]
    pub parent_language: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LanguagesFile {
    pub schema_version: u32,
    pub languages: Vec<LanguageEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionEntry {
    pub extension: String,
    pub language: String,
    pub grammar_variant: String,
    pub executable_flow: bool,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionsFile {
    pub schema_version: u32,
    pub extensions: Vec<ExtensionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportCell {
    pub feature: String,
    pub language: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    pub implementation: ImplementationStatus,
    pub verification: VerificationStatus,
    pub implementation_module: String,
    #[serde(default)]
    pub test_ids: Vec<String>,
    #[serde(default)]
    pub last_verified_commit: Option<String>,
    #[serde(default)]
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupportFile {
    pub schema_version: u32,
    pub support: Vec<SupportCell>,
}

#[derive(Debug, Clone)]
pub struct ConstructEntry {
    pub id: String,
    pub domain: String,
    pub name: String,
    pub engine_module: String,
    pub applicable_languages: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ConstructSupportCell {
    pub construct: String,
    pub language: String,
    pub implementation: ImplementationStatus,
    pub verification: VerificationStatus,
    pub test_ids: Vec<String>,
    pub last_verified_commit: Option<String>,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CapabilityRegistry {
    pub features: Vec<FeatureEntry>,
    pub languages: Vec<LanguageEntry>,
    pub extensions: Vec<ExtensionEntry>,
    pub support: Vec<SupportCell>,
    pub constructs: Vec<ConstructEntry>,
    pub construct_support: Vec<ConstructSupportCell>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FindingSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditFinding {
    pub severity: FindingSeverity,
    pub scope: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditReport {
    pub features_registered: usize,
    pub languages_discovered: usize,
    pub languages_registered: usize,
    pub extensions_discovered: usize,
    pub extensions_registered: usize,
    pub support_cells: usize,
    pub errors: usize,
    pub warnings: usize,
    pub findings: Vec<AuditFinding>,
}

fn load_toml<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("Failed to read capability file {}", path.display()))?;
    toml::from_str(&raw)
        .with_context(|| format!("Failed to parse TOML in capability file {}", path.display()))
}

fn parse_impl_status(s: &str) -> Result<ImplementationStatus> {
    match s {
        "supported" => Ok(ImplementationStatus::Supported),
        "partial" => Ok(ImplementationStatus::Partial),
        "planned" => Ok(ImplementationStatus::Planned),
        "missing" => Ok(ImplementationStatus::Missing),
        "unsupported" => Ok(ImplementationStatus::Unsupported),
        "not_applicable" => Ok(ImplementationStatus::NotApplicable),
        other => bail!("Invalid implementation status '{other}'"),
    }
}

fn parse_verif_status(s: &str) -> Result<VerificationStatus> {
    match s {
        "not_tested" => Ok(VerificationStatus::NotTested),
        "unit_verified" => Ok(VerificationStatus::UnitVerified),
        "integration_verified" => Ok(VerificationStatus::IntegrationVerified),
        "e2e_verified" => Ok(VerificationStatus::E2eVerified),
        "real_project_verified" => Ok(VerificationStatus::RealProjectVerified),
        "failed" => Ok(VerificationStatus::Failed),
        "stale" => Ok(VerificationStatus::Stale),
        other => bail!("Invalid verification status '{other}'"),
    }
}

fn req_str(tbl: &toml::map::Map<String, toml::Value>, key: &str) -> Result<String> {
    tbl.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .with_context(|| format!("Missing or non-string field '{key}'"))
}

fn opt_str_vec(tbl: &toml::map::Map<String, toml::Value>, key: &str) -> Vec<String> {
    tbl.get(key)
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn load_constructs(path: &Path) -> Result<Vec<ConstructEntry>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let val: toml::Value = load_toml(path)?;
    let Some(items) = val.get("constructs").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    items
        .iter()
        .map(|item| {
            let t = item.as_table().context("construct entry must be a table")?;
            Ok(ConstructEntry {
                id: req_str(t, "id")?,
                domain: req_str(t, "domain")?,
                name: req_str(t, "name")?,
                engine_module: req_str(t, "engine_module")?,
                applicable_languages: opt_str_vec(t, "applicable_languages"),
            })
        })
        .collect()
}

fn load_construct_support(path: &Path) -> Result<Vec<ConstructSupportCell>> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let val: toml::Value = load_toml(path)?;
    let Some(items) = val.get("construct_support").and_then(|v| v.as_array()) else {
        return Ok(Vec::new());
    };
    items
        .iter()
        .map(|item| {
            let t = item
                .as_table()
                .context("construct_support entry must be a table")?;
            Ok(ConstructSupportCell {
                construct: req_str(t, "construct")?,
                language: req_str(t, "language")?,
                implementation: parse_impl_status(&req_str(t, "implementation")?)?,
                verification: parse_verif_status(&req_str(t, "verification")?)?,
                test_ids: opt_str_vec(t, "test_ids"),
                last_verified_commit: t
                    .get("last_verified_commit")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
                limitations: opt_str_vec(t, "limitations"),
            })
        })
        .collect()
}

/// Loads all canonical registry files from `<repo_root>/capability/`.
pub fn load_registry(repo_root: &Path) -> Result<CapabilityRegistry> {
    let dir = repo_root.join("capability");
    let features: FeaturesFile = load_toml(&dir.join("features.toml"))?;
    let languages: LanguagesFile = load_toml(&dir.join("languages.toml"))?;
    let extensions: ExtensionsFile = load_toml(&dir.join("extensions.toml"))?;
    let support: SupportFile = load_toml(&dir.join("support.toml"))?;
    let constructs = load_constructs(&dir.join("constructs.toml"))?;
    let construct_support = load_construct_support(&dir.join("construct_support.toml"))?;
    Ok(CapabilityRegistry {
        features: features.features,
        languages: languages.languages,
        extensions: extensions.extensions,
        support: support.support,
        constructs,
        construct_support,
    })
}

/// Allowed domains for `capability/constructs.toml`.
const VALID_CONSTRUCT_DOMAINS: &[&str] = &[
    "declarations",
    "scopes",
    "loops",
    "functions",
    "oop",
    "control_flow",
    "errors",
    "security",
    "advanced",
];

/// Validates `capability/constructs.toml` and `capability/construct_support.toml`.
pub fn validate_constructs(
    reg: &CapabilityRegistry,
    repo_root: &Path,
    lang_ids: &BTreeSet<&str>,
) -> Vec<AuditFinding> {
    let mut findings = Vec::new();
    let mut construct_map: BTreeMap<&str, &ConstructEntry> = BTreeMap::new();

    for c in &reg.constructs {
        let scope = format!("construct/{}", c.id);
        if construct_map.insert(c.id.as_str(), c).is_some() {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Duplicate construct id '{}'", c.id),
            });
        }
        if !VALID_CONSTRUCT_DOMAINS.contains(&c.domain.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Invalid construct domain '{}'", c.domain),
            });
        }
        if !repo_root.join(&c.engine_module).is_file() {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!(
                    "Construct engine_module '{}' does not exist on disk",
                    c.engine_module
                ),
            });
        }
        for lang in &c.applicable_languages {
            if !lang_ids.contains(lang.as_str()) {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: scope.clone(),
                    message: format!("Unknown applicable language id '{lang}'"),
                });
            }
        }
    }

    let mut seen_pairs = BTreeSet::new();
    for cell in &reg.construct_support {
        let scope = format!("construct_support/{}/{}", cell.construct, cell.language);
        if !seen_pairs.insert((cell.construct.as_str(), cell.language.as_str())) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!(
                    "Duplicate construct_support cell for ({}, {})",
                    cell.construct, cell.language
                ),
            });
        }
        let Some(entry) = construct_map.get(cell.construct.as_str()) else {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Unknown construct id '{}'", cell.construct),
            });
            continue;
        };
        if !lang_ids.contains(cell.language.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Unknown language id '{}'", cell.language),
            });
        }
        match cell.implementation {
            ImplementationStatus::Supported => {
                if !cell.verification.is_passing_evidence() {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Warning,
                        scope: scope.clone(),
                        message: format!(
                            "Construct marked 'supported' with verification '{}'",
                            cell.verification.as_str()
                        ),
                    });
                }
                if cell.test_ids.is_empty() {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Error,
                        scope: scope.clone(),
                        message: "Construct marked 'supported' but test_ids is empty".to_string(),
                    });
                }
                if cell
                    .last_verified_commit
                    .as_deref()
                    .unwrap_or("")
                    .is_empty()
                {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Warning,
                        scope: scope.clone(),
                        message: "Missing last_verified_commit for 'supported' construct cell"
                            .to_string(),
                    });
                }
            }
            ImplementationStatus::NotApplicable => {
                if entry
                    .applicable_languages
                    .iter()
                    .any(|l| l == &cell.language)
                {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Error,
                        scope: scope.clone(),
                        message: format!(
                            "Language '{}' is listed in applicable_languages for '{}' but marked not_applicable",
                            cell.language, cell.construct
                        ),
                    });
                }
            }
            ImplementationStatus::Partial
            | ImplementationStatus::Planned
            | ImplementationStatus::Missing
            | ImplementationStatus::Unsupported => {}
        }
        if cell.verification == VerificationStatus::Failed {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope,
                message: "Construct verification status is 'failed'".to_string(),
            });
        } else if cell.verification == VerificationStatus::Stale
            && cell.implementation == ImplementationStatus::Supported
        {
            findings.push(AuditFinding {
                severity: FindingSeverity::Warning,
                scope,
                message: "Supported construct cell has 'stale' verification evidence".to_string(),
            });
        }
    }

    findings
}

/// Validates schema integrity, uniqueness, referential links, and evidence invariants.
pub fn validate_registry(reg: &CapabilityRegistry, repo_root: &Path) -> Vec<AuditFinding> {
    let mut findings = Vec::new();

    let mut feature_ids = BTreeSet::new();
    for f in &reg.features {
        if !feature_ids.insert(f.id.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("feature/{}", f.id),
                message: format!("Duplicate feature id '{}'", f.id),
            });
        }
        let mod_path = repo_root.join(&f.implementation_module);
        if !mod_path.is_file() {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("feature/{}", f.id),
                message: format!(
                    "Implementation module '{}' does not exist on disk",
                    f.implementation_module
                ),
            });
        }
    }

    for f in &reg.features {
        for dep in &f.depends_on {
            if !feature_ids.contains(dep.as_str()) {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: format!("feature/{}", f.id),
                    message: format!("Unknown dependency feature id '{dep}'"),
                });
            }
        }
    }

    let mut lang_ids = BTreeSet::new();
    for l in &reg.languages {
        if !lang_ids.insert(l.id.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("language/{}", l.id),
                message: format!("Duplicate language id '{}'", l.id),
            });
        }
        if !matches!(l.delivery.as_str(), "bundled" | "dynamic") {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("language/{}", l.id),
                message: format!(
                    "Invalid delivery mode '{}'; expected 'bundled' or 'dynamic'",
                    l.delivery
                ),
            });
        }
    }

    for l in &reg.languages {
        if let Some(ref parent) = l.parent_language {
            if !lang_ids.contains(parent.as_str()) {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: format!("language/{}", l.id),
                    message: format!("Unknown parent_language '{parent}'"),
                });
            }
        }
    }

    let mut ext_set = BTreeSet::new();
    for e in &reg.extensions {
        if !e.extension.starts_with('.') {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("extension/{}", e.extension),
                message: "Extension must start with '.'".to_string(),
            });
        }
        if !ext_set.insert(e.extension.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("extension/{}", e.extension),
                message: format!("Duplicate extension '{}'", e.extension),
            });
        }
        if !lang_ids.contains(e.language.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("extension/{}", e.extension),
                message: format!("Unknown language id '{}'", e.language),
            });
        }
    }

    let mut seen_cells = BTreeSet::new();
    for cell in &reg.support {
        let scope = format!("support/{}/{}", cell.feature, cell.language);
        if !seen_cells.insert((cell.feature.as_str(), cell.language.as_str())) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!(
                    "Duplicate support cell for ({}, {})",
                    cell.feature, cell.language
                ),
            });
        }
        if !feature_ids.contains(cell.feature.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Unknown feature id '{}'", cell.feature),
            });
        }
        if !lang_ids.contains(cell.language.as_str()) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!("Unknown language id '{}'", cell.language),
            });
        }
        for ext in &cell.extensions {
            if !ext_set.contains(ext.as_str()) {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: scope.clone(),
                    message: format!("Unregistered extension '{ext}'"),
                });
            }
        }
        let mod_path = repo_root.join(&cell.implementation_module);
        if !mod_path.is_file() {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: scope.clone(),
                message: format!(
                    "Support cell implementation_module '{}' does not exist",
                    cell.implementation_module
                ),
            });
        }

        // Evidence invariants: keep implementation & verification strictly separated.
        match cell.implementation {
            ImplementationStatus::Supported => {
                if !cell.verification.is_passing_evidence() {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Warning,
                        scope: scope.clone(),
                        message: format!(
                            "Marked 'supported' with verification '{}'",
                            cell.verification.as_str()
                        ),
                    });
                }
                if cell.test_ids.is_empty() {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Error,
                        scope: scope.clone(),
                        message: "Marked 'supported' but test_ids is empty".to_string(),
                    });
                }
                if cell
                    .last_verified_commit
                    .as_deref()
                    .unwrap_or("")
                    .is_empty()
                {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Warning,
                        scope: scope.clone(),
                        message: "Missing last_verified_commit for 'supported' cell".to_string(),
                    });
                }
            }
            ImplementationStatus::Partial => {
                if cell.verification == VerificationStatus::Stale {
                    findings.push(AuditFinding {
                        severity: FindingSeverity::Warning,
                        scope: scope.clone(),
                        message: "Verification evidence is marked 'stale'".to_string(),
                    });
                }
            }
            ImplementationStatus::Planned
            | ImplementationStatus::Missing
            | ImplementationStatus::Unsupported => {
                // Valid planned/missing/unsupported entries pass cleanly with no error.
            }
            ImplementationStatus::NotApplicable => {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Info,
                    scope,
                    message: "Correctly marked not_applicable".to_string(),
                });
            }
        }

        if cell.verification == VerificationStatus::Failed {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("support/{}/{}", cell.feature, cell.language),
                message: "Latest qualifying verification status is 'failed'".to_string(),
            });
        }
        if cell.verification == VerificationStatus::Stale
            && cell.implementation == ImplementationStatus::Supported
        {
            findings.push(AuditFinding {
                severity: FindingSeverity::Warning,
                scope: format!("support/{}/{}", cell.feature, cell.language),
                message: "Supported cell has 'stale' verification evidence".to_string(),
            });
        }
    }

    findings.extend(validate_constructs(reg, repo_root, &lang_ids));

    findings
}

/// Cross-checks the capability registry against live `tarkik-language` registries.
pub fn audit_registry(reg: &CapabilityRegistry, repo_root: &Path) -> AuditReport {
    let mut findings = validate_registry(reg, repo_root);

    let registered_langs: BTreeSet<&str> = reg.languages.iter().map(|l| l.id.as_str()).collect();
    let registered_exts: BTreeMap<&str, &ExtensionEntry> = reg
        .extensions
        .iter()
        .map(|e| (e.extension.as_str(), e))
        .collect();

    let mut discovered_exts = BTreeSet::new();
    for lang in ALL_SUPPORTED_LANGUAGES {
        let lang_id = lang.as_str();
        if !registered_langs.contains(lang_id) {
            findings.push(AuditFinding {
                severity: FindingSeverity::Error,
                scope: format!("live/language/{lang_id}"),
                message: format!(
                    "SupportedLanguage::{lang:?} exists in code but is missing from capability/languages.toml"
                ),
            });
        }
        for ext in lang.extensions() {
            let dotted = format!(".{ext}");
            discovered_exts.insert(dotted.clone());
            if !registered_exts.contains_key(dotted.as_str()) {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: format!("live/extension/{dotted}"),
                    message: format!(
                        "Extension '{dotted}' ({lang_id}) exists in SupportedLanguage::extensions() but is missing from capability/extensions.toml"
                    ),
                });
            }
            if !lang.is_core_bundled() && extension_to_lang_id(ext).is_none() {
                findings.push(AuditFinding {
                    severity: FindingSeverity::Error,
                    scope: format!("live/dynamic/{dotted}"),
                    message: format!(
                        "Non-bundled extension '{dotted}' ({lang_id}) is missing from dynamic::extension_to_lang_id()"
                    ),
                });
            }
        }
    }

    let errors = findings
        .iter()
        .filter(|f| f.severity == FindingSeverity::Error)
        .count();
    let warnings = findings
        .iter()
        .filter(|f| f.severity == FindingSeverity::Warning)
        .count();

    AuditReport {
        features_registered: reg.features.len(),
        languages_discovered: ALL_SUPPORTED_LANGUAGES.len(),
        languages_registered: reg.languages.len(),
        extensions_discovered: discovered_exts.len(),
        extensions_registered: reg.extensions.len(),
        support_cells: reg.support.len(),
        errors,
        warnings,
        findings,
    }
}

/// Renders a human-readable capability audit summary.
pub fn render_audit_text(report: &AuditReport) -> String {
    let mut out = String::new();
    out.push_str("TARKIK CAPABILITY AUDIT\n");
    out.push_str("============================================================\n");
    out.push_str(&format!(
        "Features registered:    {}\n",
        report.features_registered
    ));
    out.push_str(&format!(
        "Languages discovered:   {} (registered: {})\n",
        report.languages_discovered, report.languages_registered
    ));
    out.push_str(&format!(
        "Extensions discovered:  {} (registered: {})\n",
        report.extensions_discovered, report.extensions_registered
    ));
    out.push_str(&format!(
        "Support cells:          {}\n",
        report.support_cells
    ));
    out.push_str(&format!(
        "Errors: {}  Warnings: {}\n",
        report.errors, report.warnings
    ));
    if !report.findings.is_empty() {
        out.push_str("\nFINDINGS\n");
        for f in &report.findings {
            let sev = match f.severity {
                FindingSeverity::Error => "ERROR",
                FindingSeverity::Warning => "WARNING",
                FindingSeverity::Info => "INFO",
            };
            out.push_str(&format!("[{sev}] {} — {}\n", f.scope, f.message));
        }
    }
    let result_label = if report.errors == 0 {
        "AUDIT PASSED"
    } else {
        "AUDIT FAILED"
    };
    out.push_str(&format!("\nResult: {result_label}\n"));
    out
}

/// Renders a Markdown Feature × Language support matrix generated from `capability/*.toml`.
pub fn render_matrix_markdown(reg: &CapabilityRegistry) -> String {
    let langs: Vec<&str> = reg.languages.iter().map(|l| l.id.as_str()).collect();
    let mut cell_map: BTreeMap<(&str, &str), &SupportCell> = BTreeMap::new();
    for c in &reg.support {
        cell_map.insert((c.feature.as_str(), c.language.as_str()), c);
    }

    let mut out = String::new();
    out.push_str("| Feature |");
    for l in &langs {
        out.push_str(&format!(" {l} |"));
    }
    out.push('\n');
    out.push_str("| :--- |");
    for _ in &langs {
        out.push_str(" :---: |");
    }
    out.push('\n');

    for f in &reg.features {
        if !reg.support.iter().any(|c| c.feature == f.id) {
            continue;
        }
        out.push_str(&format!("| `{}` |", f.id));
        for l in &langs {
            let label = match cell_map.get(&(f.id.as_str(), *l)) {
                Some(cell) => format!(
                    "{} ({})",
                    cell.implementation.as_str(),
                    cell.verification.as_str()
                ),
                None => "—".to_string(),
            };
            out.push_str(&format!(" {label} |"));
        }
        out.push('\n');
    }
    out
}

/// Renders a Markdown Construct × Language support matrix from `capability/constructs*.toml`.
pub fn render_construct_matrix_markdown(reg: &CapabilityRegistry) -> String {
    let langs: Vec<&str> = reg.languages.iter().map(|l| l.id.as_str()).collect();
    let mut cell_map: BTreeMap<(&str, &str), &ConstructSupportCell> = BTreeMap::new();
    for c in &reg.construct_support {
        cell_map.insert((c.construct.as_str(), c.language.as_str()), c);
    }

    let mut out = String::new();
    out.push_str("| Construct | Domain |");
    for l in &langs {
        out.push_str(&format!(" {l} |"));
    }
    out.push('\n');
    out.push_str("| :--- | :--- |");
    for _ in &langs {
        out.push_str(" :---: |");
    }
    out.push('\n');

    for c in &reg.constructs {
        out.push_str(&format!("| `{}` | {} |", c.id, c.domain));
        for l in &langs {
            let label = match cell_map.get(&(c.id.as_str(), *l)) {
                Some(cell) => format!(
                    "{} ({})",
                    cell.implementation.as_str(),
                    cell.verification.as_str()
                ),
                None if !c.applicable_languages.iter().any(|a| a == l) => {
                    "not_applicable".to_string()
                }
                None => "untracked (not_tested)".to_string(),
            };
            out.push_str(&format!(" {label} |"));
        }
        out.push('\n');
    }
    out
}

/// Executes `tarkik capability <subcommand>`.
pub fn run_capability_command(
    subcommand: &str,
    repo_root: &Path,
    strict: bool,
    json_mode: bool,
) -> Result<()> {
    let reg = load_registry(repo_root)?;
    match subcommand {
        "validate" => {
            let findings = validate_registry(&reg, repo_root);
            let errors = findings
                .iter()
                .filter(|f| f.severity == FindingSeverity::Error)
                .count();
            if json_mode {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "valid": errors == 0,
                        "errors": errors,
                        "findings": findings,
                    }))?
                );
            } else {
                for f in &findings {
                    let sev = match f.severity {
                        FindingSeverity::Error => "ERROR",
                        FindingSeverity::Warning => "WARNING",
                        FindingSeverity::Info => "INFO",
                    };
                    println!("[{sev}] {} — {}", f.scope, f.message);
                }
                if errors == 0 {
                    println!("Capability registry validation passed (0 errors).");
                }
            }
            if errors > 0 {
                bail!("Capability registry validation failed with {errors} error(s).");
            }
            Ok(())
        }
        "audit" => {
            let report = audit_registry(&reg, repo_root);
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print!("{}", render_audit_text(&report));
            }
            if strict && report.errors > 0 {
                bail!(
                    "Capability audit failed in --strict mode with {} error(s).",
                    report.errors
                );
            }
            Ok(())
        }
        "matrix" => {
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&reg.support)?);
            } else {
                print!("{}", render_matrix_markdown(&reg));
            }
            Ok(())
        }
        "languages" => {
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&reg.languages)?);
            } else {
                println!(
                    "{:<13} {:<10} {:<24} PARENT",
                    "LANGUAGE", "DELIVERY", "GRAMMAR CRATE"
                );
                println!("{}", "-".repeat(64));
                for l in &reg.languages {
                    println!(
                        "{:<13} {:<10} {:<24} {}",
                        l.id,
                        l.delivery,
                        l.grammar_crate,
                        l.parent_language.as_deref().unwrap_or("-")
                    );
                }
            }
            Ok(())
        }
        "extensions" => {
            if json_mode {
                println!("{}", serde_json::to_string_pretty(&reg.extensions)?);
            } else {
                println!(
                    "{:<10} {:<13} {:<13} {:<6} NOTES",
                    "EXT", "LANGUAGE", "VARIANT", "FLOW"
                );
                println!("{}", "-".repeat(72));
                for e in &reg.extensions {
                    println!(
                        "{:<10} {:<13} {:<13} {:<6} {}",
                        e.extension,
                        e.language,
                        e.grammar_variant,
                        if e.executable_flow { "yes" } else { "no" },
                        e.notes.as_deref().unwrap_or("")
                    );
                }
            }
            Ok(())
        }
        "constructs" => {
            if json_mode {
                let cs: Vec<_> = reg
                    .constructs
                    .iter()
                    .map(|c| {
                        serde_json::json!({
                            "id": c.id,
                            "domain": c.domain,
                            "name": c.name,
                            "engine_module": c.engine_module,
                            "applicable_languages": c.applicable_languages,
                        })
                    })
                    .collect();
                let cells: Vec<_> = reg
                    .construct_support
                    .iter()
                    .map(|s| {
                        serde_json::json!({
                            "construct": s.construct,
                            "language": s.language,
                            "implementation": s.implementation.as_str(),
                            "verification": s.verification.as_str(),
                            "test_ids": s.test_ids,
                            "last_verified_commit": s.last_verified_commit,
                            "limitations": s.limitations,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "constructs": cs,
                        "construct_support": cells,
                    }))?
                );
            } else {
                print!("{}", render_construct_matrix_markdown(&reg));
            }
            Ok(())
        }
        other => bail!(
            "Unknown capability subcommand '{other}'. Expected 'audit', 'validate', 'matrix', 'constructs', 'languages', or 'extensions'."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn test_real_repo_capability_registry_passes_strict_audit() {
        let root = workspace_root();
        let reg = load_registry(&root).expect("load capability/*.toml");
        let report = audit_registry(&reg, &root);
        assert_eq!(
            report.errors, 0,
            "Unexpected audit errors: {:?}",
            report.findings
        );
        let md = render_matrix_markdown(&reg);
        assert!(md.contains("| `cfg` |"));
        assert!(md.contains("supported (unit_verified)"));
        let txt = render_audit_text(&report);
        assert!(txt.contains("AUDIT PASSED"));
    }

    #[test]
    fn test_invalid_entries_are_caught_by_validator() {
        let root = workspace_root();
        let mut reg = load_registry(&root).expect("load");
        reg.support.push(SupportCell {
            feature: "nonexistent_feature".to_string(),
            language: "rust".to_string(),
            extensions: vec![".bogus".to_string()],
            implementation: ImplementationStatus::Supported,
            verification: VerificationStatus::NotTested,
            implementation_module: "does/not/exist.rs".to_string(),
            test_ids: vec![],
            last_verified_commit: None,
            limitations: vec![],
        });
        let findings = validate_registry(&reg, &root);
        let msgs: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert!(msgs
            .iter()
            .any(|m| m.contains("Unknown feature id 'nonexistent_feature'")));
        assert!(msgs
            .iter()
            .any(|m| m.contains("Unregistered extension '.bogus'")));
        assert!(msgs.iter().any(|m| m.contains("does not exist")));
        assert!(msgs.iter().any(|m| m.contains("test_ids is empty")));
        assert!(msgs
            .iter()
            .any(|m| m.contains("Missing last_verified_commit")));
    }

    #[test]
    fn test_stale_and_failed_evidence_detected_and_planned_passes() {
        let root = workspace_root();
        let mut reg = load_registry(&root).expect("load");
        let orig_errors = validate_registry(&reg, &root)
            .iter()
            .filter(|f| f.severity == FindingSeverity::Error)
            .count();
        assert_eq!(orig_errors, 0);

        // Planned & not_applicable cells remain valid with zero errors.
        reg.support.push(SupportCell {
            feature: "clone_detection".to_string(),
            language: "css".to_string(),
            extensions: vec![".css".to_string()],
            implementation: ImplementationStatus::NotApplicable,
            verification: VerificationStatus::NotTested,
            implementation_module: "crates/tarkik-analyzer/src/clone_gate.rs".to_string(),
            test_ids: vec![],
            last_verified_commit: None,
            limitations: vec!["Declarative stylesheet".to_string()],
        });
        let after_na = validate_registry(&reg, &root)
            .iter()
            .filter(|f| f.severity == FindingSeverity::Error)
            .count();
        assert_eq!(after_na, 0);

        // Stale evidence produces a Warning; Failed evidence produces an Error.
        reg.support.push(SupportCell {
            feature: "dfg".to_string(),
            language: "rust".to_string(),
            extensions: vec![".rs".to_string()],
            implementation: ImplementationStatus::Supported,
            verification: VerificationStatus::Stale,
            implementation_module: "crates/tarkik-parser/src/dfg.rs".to_string(),
            test_ids: vec!["dfg::tests".to_string()],
            last_verified_commit: Some("0000000".to_string()),
            limitations: vec![],
        });
        reg.support.push(SupportCell {
            feature: "cfg".to_string(),
            language: "go".to_string(),
            extensions: vec![".go".to_string()],
            implementation: ImplementationStatus::Partial,
            verification: VerificationStatus::Failed,
            implementation_module: "crates/tarkik-parser/src/cfg.rs".to_string(),
            test_ids: vec!["cfg::tests".to_string()],
            last_verified_commit: Some("0000000".to_string()),
            limitations: vec![],
        });
        let findings = validate_registry(&reg, &root);
        assert!(findings
            .iter()
            .any(|f| f.severity == FindingSeverity::Warning && f.message.contains("stale")));
        assert!(findings
            .iter()
            .any(|f| f.severity == FindingSeverity::Error && f.message.contains("failed")));
    }

    #[test]
    fn test_missing_extension_from_live_registry_flagged_by_audit() {
        let root = workspace_root();
        let mut reg = load_registry(&root).expect("load");
        reg.extensions.retain(|e| e.extension != ".rs");
        let report = audit_registry(&reg, &root);
        assert!(report.errors > 0);
        assert!(report.findings.iter().any(|f| f.message.contains("'.rs'")
            && f.message
                .contains("missing from capability/extensions.toml")));
    }

    #[test]
    fn test_construct_catalogue_validation_catches_bad_entries() {
        let root = workspace_root();
        let mut reg = load_registry(&root).expect("load");
        assert!(!reg.constructs.is_empty());
        assert!(!reg.construct_support.is_empty());
        let md = render_construct_matrix_markdown(&reg);
        assert!(md.contains("| `decl.destructuring` |"));
        assert!(md.contains("| `sec.sql_injection` |"));

        // Inject invalid duplicate construct id, wrong not_applicable, and supported w/o tests.
        let dup = reg.constructs[0].clone();
        reg.constructs.push(dup);
        reg.construct_support.push(ConstructSupportCell {
            construct: "decl.destructuring".to_string(),
            language: "rust".to_string(),
            implementation: ImplementationStatus::NotApplicable,
            verification: VerificationStatus::NotTested,
            test_ids: vec![],
            last_verified_commit: None,
            limitations: vec![],
        });
        reg.construct_support.push(ConstructSupportCell {
            construct: "sec.ssrf".to_string(),
            language: "go".to_string(),
            implementation: ImplementationStatus::Supported,
            verification: VerificationStatus::NotTested,
            test_ids: vec![],
            last_verified_commit: None,
            limitations: vec![],
        });
        let findings = validate_registry(&reg, &root);
        let msgs: Vec<&str> = findings.iter().map(|f| f.message.as_str()).collect();
        assert!(msgs.iter().any(|m| m.contains("Duplicate construct id")));
        assert!(msgs.iter().any(|m| m.contains("marked not_applicable")));
        assert!(msgs
            .iter()
            .any(|m| m.contains("Construct marked 'supported' but test_ids is empty")));
    }
}
