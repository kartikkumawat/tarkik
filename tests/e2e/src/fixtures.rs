use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Deterministic test repository fixture wrapping a temporary directory.
pub struct FixtureRepo {
    temp_dir: TempDir,
}

impl FixtureRepo {
    /// Creates a new empty fixture repository.
    pub fn empty() -> Self {
        let temp_dir = TempDir::new().expect("failed to create temp dir for fixture");
        Self { temp_dir }
    }

    /// Returns the absolute filesystem path of the fixture root directory.
    pub fn path(&self) -> &Path {
        self.temp_dir.path()
    }

    /// Writes a file into the fixture repository at the given relative path.
    pub fn add_file(&self, rel_path: &str, content: &str) -> PathBuf {
        let full_path = self.path().join(rel_path);
        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).expect("failed to create parent directory");
        }
        fs::write(&full_path, content).expect("failed to write fixture file");
        full_path
    }

    /// Overwrites an existing file in the fixture repository.
    pub fn modify_file(&self, rel_path: &str, content: &str) {
        let full_path = self.path().join(rel_path);
        fs::write(&full_path, content).expect("failed to modify fixture file");
    }

    /// Removes a file from the fixture repository.
    pub fn remove_file(&self, rel_path: &str) {
        let full_path = self.path().join(rel_path);
        if full_path.exists() {
            fs::remove_file(&full_path).expect("failed to remove fixture file");
        }
    }

    /// Creates a directory inside the fixture repository.
    pub fn create_dir(&self, rel_path: &str) {
        let full_path = self.path().join(rel_path);
        fs::create_dir_all(&full_path).expect("failed to create fixture directory");
    }

    /// Creates a fixture with minimal Python scripts (`main.py` and `utils.py`).
    pub fn minimal_python() -> Self {
        let repo = Self::empty();
        repo.add_file(
            "main.py",
            r#"import utils

def greet(name: str) -> str:
    """Return a greeting message."""
    return f"Hello, {name}"

def calculate_sum(a: int, b: int) -> int:
    """Add two numbers together."""
    return a + b

if __name__ == "__main__":
    print(greet("World"))
    print(calculate_sum(10, 20))
    print(utils.helper_calc(5))
"#,
        );
        repo.add_file(
            "utils.py",
            r#"def helper_calc(x: int) -> int:
    """Double the input integer."""
    return x * 2

def unused_helper():
    """An unused helper function."""
    pass
"#,
        );
        repo
    }

    /// Creates a polyglot fixture with FastAPI endpoints, SQLAlchemy ORM models, and SQL DDL schemas.
    pub fn polyglot_fastapi_sql() -> Self {
        let repo = Self::empty();
        repo.add_file(
            "models.py",
            r#"from sqlalchemy import Column, Integer, String
from sqlalchemy.orm import declarative_base

Base = declarative_base()

class User(Base):
    __tablename__ = "users"
    id = Column(Integer, primary_key=True)
    name = Column(String)
    email = Column(String)

class Order(Base):
    __tablename__ = "orders"
    id = Column(Integer, primary_key=True)
    user_id = Column(Integer)
    total = Column(Integer)
"#,
        );
        repo.add_file(
            "schema.sql",
            r#"CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    name VARCHAR(255) NOT NULL,
    email VARCHAR(255) UNIQUE NOT NULL
);

CREATE TABLE orders (
    id INTEGER PRIMARY KEY,
    user_id INTEGER REFERENCES users(id),
    total INTEGER NOT NULL
);
"#,
        );
        repo.add_file(
            "app.py",
            r#"from fastapi import FastAPI
from models import User, Order
import service

app = FastAPI(title="Polyglot Service")

@app.get("/users")
def get_users():
    """Retrieve all users."""
    return [{"id": 1, "name": "Alice"}]

@app.post("/users")
def create_user(name: str, email: str):
    """Create a new user."""
    return service.save_user(name, email)

@app.get("/orders")
def get_orders():
    """Retrieve orders."""
    return [{"id": 101, "total": 50}]
"#,
        );
        repo.add_file(
            "service.py",
            r#"from models import User

def save_user(name: str, email: str) -> dict:
    """Save user record to database."""
    user = User(name=name, email=email)
    return {"id": 1, "name": name, "email": email}

def process_order(order_id: int) -> bool:
    """Process order fulfillment."""
    return True
"#,
        );
        repo
    }

    /// Creates a Rust microservice fixture containing a Cargo workspace and modules.
    pub fn rust_microservice() -> Self {
        let repo = Self::empty();
        repo.add_file(
            "Cargo.toml",
            r#"[package]
name = "sample-service"
version = "0.1.0"
edition = "2021"

[dependencies]
"#,
        );
        repo.add_file(
            "src/main.rs",
            r#"mod service;
mod handler;

fn main() {
    println!("Starting microservice...");
    let val = service::compute(42);
    handler::handle_response(val);
}
"#,
        );
        repo.add_file(
            "src/service.rs",
            r#"pub fn compute(input: i32) -> i32 {
    let intermediate = helper_calc(input);
    intermediate * 2
}

pub fn helper_calc(val: i32) -> i32 {
    val + 10
}
"#,
        );
        repo.add_file(
            "src/handler.rs",
            r#"pub fn handle_response(val: i32) {
    println!("Processed response: {val}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_handle_response() {
        handle_response(100);
    }
}
"#,
        );
        repo
    }

    /// Creates a cyclic fixture containing mutually recursive functions (for Tarjan SCC testing).
    pub fn cyclic_functions() -> Self {
        let repo = Self::empty();
        repo.add_file(
            "cycle.py",
            r#"def func_a(n: int) -> int:
    if n <= 0:
        return 0
    return func_b(n - 1)

def func_b(n: int) -> int:
    if n <= 0:
        return 0
    return func_a(n - 1)

if __name__ == "__main__":
    print(func_a(5))
"#,
        );
        repo
    }
}
