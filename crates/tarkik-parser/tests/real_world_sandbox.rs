//! Real-world polyglot repository sandbox stress test.
//!
//! Validates end-to-end integration of Phase 1 (scanner & BLAKE3 hasher)
//! with Phase 2 (language registry, parser pool, AST declaration extractor).

use std::fs;
use std::sync::Arc;
use tarkik_core::{Confidence, SymbolKind, Visibility};
use tarkik_language::LanguageRegistry;
use tarkik_parser::IngestionPipeline;
use tempfile::tempdir;

/// Sets up a realistic production-grade polyglot repository in a temporary sandbox.
fn setup_realistic_repository_sandbox(root: &std::path::Path) {
    // Directory structure
    fs::create_dir_all(root.join("backend/src/models")).unwrap();
    fs::create_dir_all(root.join("backend/src/services")).unwrap();
    fs::create_dir_all(root.join("backend/src/utils")).unwrap();
    fs::create_dir_all(root.join("services/api")).unwrap();
    fs::create_dir_all(root.join("services/workers")).unwrap();
    fs::create_dir_all(root.join("node_modules/react")).unwrap();
    fs::create_dir_all(root.join(".git/objects")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();

    // 1. Rust Backend: models/user.rs
    let user_rs = r#"
//! User entity definition.

use serde::{Deserialize, Serialize};

/// Core User entity.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: u64,
    pub username: String,
    pub is_active: bool,
}

impl User {
    /// Creates a new active user.
    pub fn new(id: u64, username: &str) -> Self {
        Self {
            id,
            username: username.to_string(),
            is_active: true,
        }
    }

    /// Checks account activity.
    pub fn active(&self) -> bool {
        self.is_active
    }
}
"#;
    fs::write(root.join("backend/src/models/user.rs"), user_rs).unwrap();

    // 2. Rust Backend: models/auth.rs
    let auth_rs = r#"
//! Authentication primitives, traits, and enums.

pub type AuthToken = String;
pub const MAX_AUTH_ATTEMPTS: u32 = 5;

pub enum AuthState {
    Unauthenticated,
    Authenticated(AuthToken),
    LockedOut { attempts: u32 },
}

pub trait Authenticable {
    fn verify_credentials(&self, token: &str) -> bool;
    
    fn default_timeout(&self) -> u64 {
        3600
    }
}
"#;
    fs::write(root.join("backend/src/models/auth.rs"), auth_rs).unwrap();

    // 3. Rust Backend: services/auth_service.rs
    let auth_service_rs = r#"
//! Authentication coordinator service.

use crate::models::auth::{AuthState, Authenticable};
use crate::models::user::User;

pub struct AuthService {
    session_timeout: u64,
}

impl AuthService {
    pub fn new(timeout: u64) -> Self {
        Self { session_timeout: timeout }
    }

    pub async fn authenticate_user<T: Authenticable>(&self, provider: &T, token: &str) -> Option<User> {
        if provider.verify_credentials(token) {
            Some(User::new(1, "admin"))
        } else {
            None
        }
    }
}
"#;
    fs::write(
        root.join("backend/src/services/auth_service.rs"),
        auth_service_rs,
    )
    .unwrap();

    // 4. Rust Backend: utils/crypto.rs
    let crypto_rs = r#"
//! Cryptographic helpers.

pub const SALT_LEN: usize = 32;

pub fn generate_salt() -> Vec<u8> {
    vec![0u8; SALT_LEN]
}

macro_rules! verify_or_fail {
    ($cond:expr) => {
        if !$cond { return false; }
    };
}
"#;
    fs::write(root.join("backend/src/utils/crypto.rs"), crypto_rs).unwrap();

    // 5. Rust Backend: lib.rs
    let lib_rs = r#"
//! Root library exports.

pub mod models;
pub mod services;
pub mod utils;
"#;
    fs::write(root.join("backend/src/lib.rs"), lib_rs).unwrap();

    // 6. Python Microservice: services/api/models.py
    let py_models = r#"
"""Pydantic-style API models."""

from dataclasses import dataclass
from typing import Optional, List

@dataclass
class UserDTO:
    """User data transfer object."""
    id: int
    name: str
    email: Optional[str] = None

    @property
    def display_label(self) -> str:
        return f"{self.name} ({self.id})"

    def _internal_check(self) -> bool:
        return self.id > 0
"#;
    fs::write(root.join("services/api/models.py"), py_models).unwrap();

    // 7. Python Microservice: services/api/main.py
    let py_main = r#"
"""FastAPI service endpoints."""

from typing import List
from .models import UserDTO

class AppRouter:
    """Application API router."""
    def __init__(self):
        self.routes = []

@app.get("/users")
async def list_users(limit: int = 50) -> List[UserDTO]:
    """Retrieves paginated user list."""
    return []

@app.post("/users")
def create_user(dto: UserDTO) -> bool:
    return True
"#;
    fs::write(root.join("services/api/main.py"), py_main).unwrap();

    // 8. Python Worker: services/workers/tasks.py
    let py_tasks = r#"
"""Background worker task definitions."""

import os
from time import sleep

class TaskScheduler:
    def dispatch(self, task_name: str) -> str:
        return f"job_{task_name}"

def background_ingest(source_url: str, retries: int = 3) -> bool:
    """Executes long-running file ingestion task."""
    return True
"#;
    fs::write(root.join("services/workers/tasks.py"), py_tasks).unwrap();

    // 9. Ignored and Peripheral files
    fs::write(
        root.join("node_modules/react/index.js"),
        "module.exports = {};",
    )
    .unwrap();
    fs::write(root.join(".git/objects/dummy"), "commit_data").unwrap();
    fs::write(
        root.join("assets/banner.png"),
        [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
    )
    .unwrap();
    fs::write(root.join("README.md"), "# Project Sandbox").unwrap();
}

#[test]
fn test_real_world_polyglot_repository_sandbox() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    setup_realistic_repository_sandbox(root);

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = IngestionPipeline::new(registry);

    let summary = pipeline
        .ingest_repository(root)
        .expect("Ingestion pipeline failed on sandbox repository");

    // 1. Filesystem filtering verification
    // 5 Rust files + 3 Python files + 1 README + 1 PNG = 10 legitimate files.
    // node_modules/ and .git/ must be ignored by Phase 1 scanner.
    assert_eq!(summary.total_scanned_files, 10);
    // Exactly 8 source code files parsed (5 Rust + 3 Python)
    assert_eq!(summary.source_files_parsed, 8);
    assert_eq!(summary.total_syntax_errors, 0);

    // 2. Comprehensive declaration count verification
    assert!(
        summary.total_declarations >= 20,
        "Expected >= 20 declarations, found {}",
        summary.total_declarations
    );

    // 3. Verify Rust AST declarations
    let user_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("user.rs"))
        .expect("user.rs not found");
    assert_eq!(user_file.language, tarkik_language::SupportedLanguage::Rust);
    let user_struct = user_file
        .declarations
        .iter()
        .find(|d| d.name == "User")
        .unwrap();
    assert_eq!(user_struct.kind, SymbolKind::Struct);
    assert_eq!(user_struct.visibility, Visibility::Public);
    assert_eq!(user_struct.confidence, Confidence::Confirmed);

    let user_new = user_file
        .declarations
        .iter()
        .find(|d| d.name == "new")
        .unwrap();
    assert_eq!(user_new.kind, SymbolKind::Method);
    assert_eq!(user_new.qualified_name, "User::new");

    // Check auth.rs for enum, trait, type alias, and const
    let auth_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("auth.rs"))
        .expect("auth.rs not found");
    let decl_kinds: Vec<SymbolKind> = auth_file.declarations.iter().map(|d| d.kind).collect();
    assert!(decl_kinds.contains(&SymbolKind::Enum));
    assert!(decl_kinds.contains(&SymbolKind::Trait));
    assert!(decl_kinds.contains(&SymbolKind::TypeAlias));
    assert!(decl_kinds.contains(&SymbolKind::Constant));

    // Check auth_service.rs for async function and generics
    let service_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("auth_service.rs"))
        .expect("auth_service.rs not found");
    let async_fn = service_file
        .declarations
        .iter()
        .find(|d| d.name == "authenticate_user")
        .expect("authenticate_user not found");
    assert!(async_fn.is_async, "authenticate_user must be marked async");
    assert!(
        async_fn
            .generics
            .as_deref()
            .unwrap_or("")
            .contains("Authenticable"),
        "Generic parameter must be extracted"
    );

    // 4. Verify Python AST declarations
    let py_models_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("models.py"))
        .expect("models.py not found");
    let user_dto = py_models_file
        .declarations
        .iter()
        .find(|d| d.name == "UserDTO")
        .unwrap();
    assert_eq!(user_dto.kind, SymbolKind::Class);
    assert!(
        user_dto
            .decorators
            .iter()
            .any(|dec| dec.contains("dataclass")),
        "Class decorator must be extracted"
    );

    let display_label = py_models_file
        .declarations
        .iter()
        .find(|d| d.name == "display_label")
        .unwrap();
    assert_eq!(display_label.kind, SymbolKind::Method);
    assert_eq!(display_label.qualified_name, "UserDTO.display_label");
    assert!(
        display_label
            .decorators
            .iter()
            .any(|dec| dec.contains("property")),
        "Property decorator must be extracted"
    );

    // Check api/main.py for async route handler and relative imports
    let py_main_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("main.py"))
        .expect("main.py not found");
    let list_users = py_main_file
        .declarations
        .iter()
        .find(|d| d.name == "list_users")
        .unwrap();
    assert!(list_users.is_async, "list_users must be marked async");
    assert!(
        list_users
            .decorators
            .iter()
            .any(|dec| dec.contains("app.get")),
        "Route decorator must be extracted"
    );

    let relative_import = py_main_file
        .imports
        .iter()
        .find(|imp| imp.module_path.contains("models"));
    assert!(
        relative_import.is_some(),
        "Relative import from .models must be extracted"
    );

    // 5. Performance and throughput verification
    println!("\n=== Polyglot Sandbox Ingestion Metrics ===");
    println!("Scanned Files:      {}", summary.total_scanned_files);
    println!("Parsed Files:       {}", summary.source_files_parsed);
    println!("Total Declarations: {}", summary.total_declarations);
    println!("Total Imports:      {}", summary.total_imports);
    println!("Total Source Lines: {}", summary.total_source_lines);
    println!("Scan Latency:       {:.2?}", summary.scan_duration);
    println!("Parse Latency:      {:.2?}", summary.parse_duration);
    println!("Total Latency:      {:.2?}", summary.total_duration);
    println!(
        "Throughput:         {:.2} lines/sec ({:.2} files/sec)",
        summary.lines_per_second(),
        summary.files_per_second()
    );
    println!("===========================================");

    assert!(
        summary.total_duration.as_millis() < 500,
        "Sandbox ingestion took too long: {:?}",
        summary.total_duration
    );
}

#[test]
fn test_real_world_sandbox_error_recovery() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    setup_realistic_repository_sandbox(root);

    // Inject a malformed file into the sandbox
    let broken_file = root.join("services/api/malformed.py");
    fs::write(
        broken_file,
        r#"
def healthy_fn():
    return 1

def malformed_fn(a, b,
    # unclosed parentheses and missing colon
"#,
    )
    .unwrap();

    let registry = Arc::new(LanguageRegistry::new());
    let pipeline = IngestionPipeline::new(registry);

    let summary = pipeline.ingest_repository(root).unwrap();

    // 9 source files now (8 healthy + 1 malformed)
    assert_eq!(summary.source_files_parsed, 9);
    // Malformed file should record syntax errors
    assert!(summary.total_syntax_errors >= 1);

    // Other healthy files must still be completely extracted without interruption
    let user_file = summary
        .files
        .iter()
        .find(|f| f.relative_path.contains("user.rs"))
        .unwrap();
    assert_eq!(user_file.syntax_errors_count, 0);
    assert!(!user_file.declarations.is_empty());
}
