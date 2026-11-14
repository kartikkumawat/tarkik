# Tarkik Engine - Master Build, Cross-Platform & CI/CD Pipeline Guide

**Author:** Kartik Kumawat  
**Engine Version:** v0.1.0  
**Target Matrix:** Windows (`x86_64-pc-windows-msvc`), Linux (`x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`), macOS (`aarch64-apple-darwin`, `x86_64-apple-darwin`)  
**Python Targets:** CPython 3.10, 3.11, 3.12, 3.13, and 3.13t (PEP 703 Free-Threaded / nogil)

---

## 1. Executive Architecture & Deliverables

Tarkik Engine is built as a high-performance, polyglot monorepo containing 16 specialized Rust crates. The build pipeline produces three primary classes of production artifacts:

```
                                  [ TARKIK SOURCE REPOSITORY ]
                                                |
                 +------------------------------+------------------------------+
                 |                                                             |
                 v                                                             v
       [ CARGO COMPILER TOOLCHAIN ]                                [ MATURIN / PyO3 PIPELINE ]
                 |                                                             |
     +-----------+-----------+                                     +-----------+-----------+
     |                       |                                     |                       |
     v                       v                                     v                       v
[ tarkik CLI & UI ]     [ tarkik-mcp ]                     [ Python Wheels (.whl) ]   [ Source Dist (sdist) ]
Standalone Executable   Stdio MCP Server                   CPython 3.10 - 3.13t       tarkik-0.1.0.tar.gz
(Windows, Linux, Mac)   (Cursor, Windsurf, Claude)         (PEP 427 / PEP 703)        (Universal Source)
```

### 1.1 Core Deliverables

| Deliverable | Package / Crate | Format | Target Users | Zero-Dependency? |
|---|---|---|---|---|
| **`tarkik` CLI** | `apps/tarkik-cli` | Native Binary (`.exe` / stripped ELF / Mach-O) | Developers, CI runners, Terminal | **YES** (bundled Tree-sitter, SQLite, Tantivy, Web UI) |
| **`tarkik-mcp`** | `apps/tarkik-mcp` | Native Binary (`.exe` / stripped ELF / Mach-O) | AI assistants (Cursor, Claude, Windsurf) | **YES** (isolated stdio JSON-RPC 2.0 server) |
| **Python Wheels** | `crates/tarkik-python` | Binary Wheels (`.whl`) | Python developers, Data scientists, Jupyter | **YES** (pre-compiled cdylib included) |
| **Python sdist** | `crates/tarkik-python` | Tarball (`.tar.gz`) | Source installations, Gentoo, custom builds | Requires Rust toolchain at install time |

### 1.2 Target Matrix & Platform Specifications

| Platform | Target Triple | Binary Format | Standard Libraries / Linker | Python Wheel Tag |
|---|---|---|---|---|
| **Windows 64-bit** | `x86_64-pc-windows-msvc` | `.exe` / `.zip` | Static CRT (`+crt-static`, zero MSVCP140 DLL dependency) | `cp310-cp310-win_amd64` .. `cp313-cp313t-win_amd64` |
| **Linux 64-bit (GNU)** | `x86_64-unknown-linux-gnu` | Stripped ELF / `.tar.gz` | Glibc >= 2.28 (glibc dynamic link) | `cp310-cp310-manylinux_2_28_x86_64` |
| **Linux 64-bit (Musl)** | `x86_64-unknown-linux-musl` | Static ELF / `.tar.gz` | Musl libc (100% static, runs on Alpine, RHEL, Ubuntu) | Custom build |
| **Linux ARM64** | `aarch64-unknown-linux-gnu` | Stripped ELF / `.tar.gz` | Glibc >= 2.28 (AWS Graviton, Raspberry Pi 4/5) | `manylinux_2_28_aarch64` |
| **macOS Apple Silicon** | `aarch64-apple-darwin` | Mach-O 64-bit / `.tar.gz` | libSystem (macOS 11.0+ Big Sur, M1/M2/M3/M4) | `macosx_11_0_arm64` |
| **macOS Intel** | `x86_64-apple-darwin` | Mach-O 64-bit / `.tar.gz` | libSystem (macOS 10.15+ Catalina) | `macosx_10_15_x86_64` |

---

## 2. Environment & Toolchain Prerequisites

### 2.1 Rust Toolchain Setup

Tarkik requires Rust **1.80.0+** (2021 Edition). Install via `rustup`:

```bash
# Linux and macOS
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"

# Windows (Run in PowerShell)
winget install --id Rustlang.Rustup -e
# Or download rustup-init.exe from https://rustup.rs
```

Verify your toolchain:
```bash
rustc --version
cargo --version
```

### 2.2 C/C++ Compiler Toolchain

Tree-sitter native grammars (C/C++) and SQLite require a local C compiler:

- **Linux (Ubuntu/Debian):**
  ```bash
  sudo apt-get update && sudo apt-get install -y build-essential clang pkg-config libssl-dev python3-dev
  ```
- **Linux (Fedora/RHEL):**
  ```bash
  sudo dnf groupinstall -y "Development Tools"
  sudo dnf install -y clang openssl-devel python3-devel
  ```
- **Windows:**
  Install **Visual Studio 2022 Community** or **Visual Studio Build Tools 2022**:
  - Workload: **Desktop development with C++**
  - Optional components: **MSVC v143 - VS 2022 C++ x64/x86 build tools**, **Windows 11 SDK** (or Windows 10 SDK)
- **macOS:**
  ```bash
  xcode-select --install
  ```

### 2.3 Python Build Tools

For building Python wheels and running PyO3 tests:
```bash
pip install --upgrade pip maturin wheel auditwheel
```

---

## 3. Local Native Builds

### 3.1 Linux Native Builds

#### Standard Release Build
Compile both the `tarkik` CLI and `tarkik-mcp` server:
```bash
cargo build --release -p tarkik-cli -p tarkik-mcp
```

Binaries are located at:
- `target/release/tarkik` (CLI & Browser Explorer)
- `target/release/tarkik-mcp` (Model Context Protocol Server)

#### Stripping & Binary Size Optimization
Reduce binary sizes from ~60 MB to ~11 MB by removing unneeded debug symbols:
```bash
strip target/release/tarkik
strip target/release/tarkik-mcp
ls -lh target/release/tarkik target/release/tarkik-mcp
```

#### One-Command Automated Linux Packager
Use the provided script to build, strip, package into `.tar.gz`, build the Python wheel, and generate `SHA256SUMS.txt`:
```bash
./scripts/build_release.sh
```
All artifacts are cleanly placed in `dist/`.

#### Static Musl Build (Zero Glibc Dependencies)
For a 100% portable static binary that runs on Alpine Linux, minimal containers, or legacy kernels:
```bash
# Add Musl target
rustup target add x86_64-unknown-linux-musl

# Build static binaries
cargo build --release --target x86_64-unknown-linux-musl -p tarkik-cli -p tarkik-mcp

# Verify static linking (no dynamic dependencies)
file target/x86_64-unknown-linux-musl/release/tarkik
ldd target/x86_64-unknown-linux-musl/release/tarkik || echo "Statically linked binary!"
```

#### Profile-Guided Optimization (PGO) on Linux
Tarkik provides an automated PGO pipeline in [`scripts/pgo_build.sh`](file:///home/user/Desktop/tarkik/scripts/pgo_build.sh):
1. Compiles binaries with LLVM profiling instrumentation (`-Cprofile-generate`).
2. Runs synthetic AST parsing, BM25 indexing, and call graph queries on representative code.
3. Merges runtime profiling data via `llvm-profdata`.
4. Recompiles with `-Cprofile-use`, yielding **15% to 25% faster AST traversals and graph algorithms**:

```bash
# Run PGO automated build
./scripts/pgo_build.sh
```

---

### 3.2 Windows Native Builds

#### Standalone CRT-Static MSVC Build
By default, Windows MSVC binaries dynamically link to `MSVCP140.dll` and `VCRUNTIME140.dll`. If target machines lack the Visual C++ Redistributable, users get runtime DLL missing errors.

Tarkik resolves this by compiling with **CRT-static linking** (`+crt-static`), embedding the runtime directly into the executable:

**In PowerShell:**
```powershell
# Set static CRT flags
$env:RUSTFLAGS="-C target-feature=+crt-static"

# Build standalone executables
cargo build --release --target x86_64-pc-windows-msvc -p tarkik-cli -p tarkik-mcp

# Reset environment variable
Remove-Item Env:RUSTFLAGS
```

**In Command Prompt (cmd.exe):**
```cmd
set RUSTFLAGS=-C target-feature=+crt-static
cargo build --release --target x86_64-pc-windows-msvc -p tarkik-cli -p tarkik-mcp
set RUSTFLAGS=
```

Binaries are located at:
- `target\x86_64-pc-windows-msvc\release\tarkik.exe`
- `target\x86_64-pc-windows-msvc\release\tarkik-mcp.exe`

#### One-Command Automated Windows Packager
Run [`scripts/build_release.ps1`](file:///home/user/Desktop/tarkik/scripts/build_release.ps1) from PowerShell:
```powershell
powershell -ExecutionPolicy Bypass -File scripts\build_release.ps1
```

This automated script:
1. Extracts workspace version from `Cargo.toml`.
2. Compiles `tarkik.exe` and `tarkik-mcp.exe` with static CRT.
3. Tests both binaries via `--version`.
4. Packages executables, `LICENSE`, `NOTICE`, and `README.md` into `dist\tarkik-v0.1.0-x86_64-pc-windows-msvc.zip`.
5. Compiles Python wheels for Windows.
6. Computes SHA-256 hashes in `dist\SHA256SUMS.txt`.

---

### 3.3 macOS Native Builds

#### Apple Silicon (M1/M2/M3/M4)
```bash
rustup target add aarch64-apple-darwin
cargo build --release --target aarch64-apple-darwin -p tarkik-cli -p tarkik-mcp
```

#### Intel Mac
```bash
rustup target add x86_64-apple-darwin
cargo build --release --target x86_64-apple-darwin -p tarkik-cli -p tarkik-mcp
```

#### Creating Universal2 Binaries
To build a single fat binary that executes natively on both Apple Silicon and Intel Macs:
```bash
mkdir -p dist/universal2

lipo -create -output dist/universal2/tarkik \
  target/aarch64-apple-darwin/release/tarkik \
  target/x86_64-apple-darwin/release/tarkik

lipo -create -output dist/universal2/tarkik-mcp \
  target/aarch64-apple-darwin/release/tarkik-mcp \
  target/x86_64-apple-darwin/release/tarkik-mcp

# Verify universal architecture
lipo -info dist/universal2/tarkik
# Output: Architectures in the fat file: dist/universal2/tarkik are: x86_64 arm64
```

---

## 4. Python Wheels & Native PyO3 Extensions

The Python bindings crate [`crates/tarkik-python`](file:///home/user/Desktop/tarkik/crates/tarkik-python) exposes Tarkik Engine to Python via PyO3 0.22+.

### 4.1 Wheel Anatomy (PEP 427)

A Tarkik `.whl` package is a ZIP archive containing:
```
tarkik-0.1.0-cp313-cp313-manylinux_2_28_x86_64.whl
├── tarkik/
│   ├── __init__.py               # High-level Python facade & context managers
│   ├── py.typed                  # PEP 561 inline typing marker
│   ├── tarkik.pyi                # Complete type annotations for IDEs
│   └── tarkik.abi3.so (or .pyd)  # Compiled Rust cdylib extension module
└── tarkik-0.1.0.dist-info/
    ├── METADATA                  # Package description, authors, dependencies
    ├── WHEEL                     # Wheel format specification & platform tags
    ├── RECORD                    # Cryptographic SHA256 hashes of all files
    └── entry_points.txt          # CLI hooks (if applicable)
```

### 4.2 Standard CPython vs Free-Threaded (PEP 703) Wheels

Tarkik supports Python 3.13+ Free-Threaded (No-GIL) mode:

| Wheel Variant | Python Tag | ABI Tag | Platform Tag | Concurrency Model |
|---|---|---|---|---|
| **Standard CPython 3.13** | `cp313` | `cp313` | `manylinux_2_28_x86_64` | Standard GIL; native Rust worker threads release GIL via `py.allow_threads`. |
| **Free-Threaded 3.13t** | `cp313` | `cp313t` | `manylinux_2_28_x86_64` | **True parallel multi-threading** without GIL contention across OS threads. |

### 4.3 Building Wheels with Maturin (Industry Standard)

#### Local Development Installation (Editable)
Installs the native extension directly into your active virtual environment:
```bash
# In active venv
maturin develop --release
```

#### Building Release Wheels
```bash
# Standard wheel for current Python interpreter
maturin build --release --out dist

# Target a specific Python version (e.g., Python 3.12)
maturin build --release --out dist -i python3.12
```

### 4.4 Zero-Dependency Wheel Packager (`package_wheel.py`)

If `maturin` is not installed or you are working in an environment with restricted package installations, Tarkik bundles [`scripts/package_wheel.py`](file:///home/user/Desktop/tarkik/scripts/package_wheel.py). It uses **only the Python standard library**:

```bash
# Step 1: Compile the PyO3 cdylib via Cargo
cargo build --release -p tarkik-python --features extension-module

# Step 2: Assemble the wheel
python3 scripts/package_wheel.py --dist-dir dist
```

`package_wheel.py`:
- Reads project metadata from `pyproject.toml`.
- Detects interpreter ABI tag (`cp313` vs `cp313t`).
- Bundles `python/tarkik/__init__.py`, `tarkik.pyi`, and `py.typed`.
- Calculates base64url-encoded SHA-256 digests in `RECORD`.
- Generates valid `.whl` files ready for installation via `pip install dist/*.whl`.

### 4.5 Testing Built Wheels Locally

```bash
# Create clean test environment
python3 -m venv /tmp/tarkik_test_env
source /tmp/tarkik_test_env/bin/activate

# Install freshly built wheel
pip install dist/tarkik-*.whl

# Smoke test Python import and project overview
python -c "import tarkik; e = tarkik.TarkikEngine.open('.'); print('Engine initialized:', e.get_project_overview())"
```

---

## 5. Cross-Platform Compilation Strategies

### 5.1 Using `cross` (Docker-based Cross-Compilation)

[`cross`](https://github.com/cross-rs/cross) runs Cargo inside pre-configured Docker containers containing cross-compilers for Musl, ARM64, and Windows:

```bash
# Install cross
cargo install cross --git https://github.com/cross-rs/cross

# Build for Linux ARM64 (aarch64-unknown-linux-gnu)
cross build --target aarch64-unknown-linux-gnu --release -p tarkik-cli -p tarkik-mcp

# Build for Static Linux Musl (x86_64-unknown-linux-musl)
cross build --target x86_64-unknown-linux-musl --release -p tarkik-cli -p tarkik-mcp

# Build for Windows from Linux (x86_64-pc-windows-gnu)
cross build --target x86_64-pc-windows-gnu --release -p tarkik-cli -p tarkik-mcp
```

### 5.2 Using `cargo-zigbuild`

[`cargo-zigbuild`](https://github.com/rust-cross/cargo-zigbuild) uses the Zig compiler as a C/C++ cross-compiler without heavy Docker dependencies:

```bash
# Install Zig and cargo-zigbuild
pip install cargo-zigbuild

# Compile targeting specific glibc versions (e.g., glibc 2.28)
cargo zigbuild --release --target x86_64-unknown-linux-gnu.2.28 -p tarkik-cli -p tarkik-mcp
```

---

## 6. Continuous Integration (CI) Pipeline Architecture

Tarkik implements an automated GitHub Actions CI workflow in [`.github/workflows/ci.yml`](file:///home/user/Desktop/tarkik/.github/workflows/ci.yml).

### 6.1 CI Workflow Overview

```
                                [ Pull Request / Push to main ]
                                                |
                 +------------------------------+------------------------------+
                 |                                                             |
                 v                                                             v
       [ Ubuntu 22.04 Runner ]               [ Windows Latest Runner ]               [ macOS Latest Runner ]
                 |                                       |                                       |
        (Python 3.13 + GCC)                     (Python 3.13 + MSVC)                    (Python 3.13 + Clang)
                 |                                       |                                       |
                 +---------------------------------------+---------------------------------------+
                                                         |
                                             [ Swatinem/rust-cache@v2 ]
                                                         |
                                          +--------------+--------------+
                                          |                             |
                                          v                             v
                                  [ cargo clippy ]              [ cargo test ]
                                  Zero Warnings                All 16 Crates
                                  (-D warnings)                Unit & Integrations
```

### 6.2 CI Workflow Anatomy

```yaml
name: CI

on:
  push:
    branches: [main]
  pull_request:
    branches: [main]

jobs:
  rust-check-and-test:
    name: Rust Check & Test (${{ matrix.os }})
    runs-on: ${{ matrix.os }}
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-22.04, windows-latest, macos-latest]

    steps:
      - uses: actions/checkout@v6

      # 1. Install stable Rust with clippy component
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: clippy

      # 2. Setup Python 3.13 for PyO3 native module tests
      - uses: actions/setup-python@v7
        with:
          python-version: "3.13"

      # 3. Dynamic Python library detection for PyO3 linkers
      - name: Configure Python library environment for PyO3 tests
        shell: bash
        run: |
          PY_EXE=$(python -c "import sys; print(sys.executable)")
          PY_LIBDIR=$(python -c "import sysconfig; print(sysconfig.get_config_var('LIBDIR') or '')")
          echo "PYO3_PYTHON=$PY_EXE" >> "$GITHUB_ENV"
          if [ -n "$PY_LIBDIR" ]; then
            echo "LD_LIBRARY_PATH=${PY_LIBDIR}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" >> "$GITHUB_ENV"
            echo "DYLD_LIBRARY_PATH=${PY_LIBDIR}${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" >> "$GITHUB_ENV"
          fi

      # 4. High-performance Cargo dependency caching
      - uses: Swatinem/rust-cache@v2

      # 5. Strict Linting Gate (Zero warnings allowed)
      - name: Run Clippy
        run: cargo clippy --workspace --all-targets -- -D warnings

      # 6. Full Workspace Test Suite
      - name: Run Workspace Tests
        run: cargo test --workspace
```

---

## 7. Continuous Deployment (CD) & Release Automation Pipeline

Production releases are automated via [`.github/workflows/release.yml`](file:///home/user/Desktop/tarkik/.github/workflows/release.yml), triggered automatically when a Git version tag (e.g. `v0.1.0`) is pushed.

### 7.1 Release Pipeline Topology

```
                                  [ Push Git Tag: v* ]
                                            |
         +----------------------------------+----------------------------------+
         |                                  |                                  |
         v                                  v                                  v
[ JOB 1: build-binaries ]      [ JOB 2: build-python-wheels ]       [ JOB 3: build-sdist ]
- Windows x86_64 (.zip)        - manylinux (Linux cp310-cp313)      - Source Distribution
- Linux x86_64 (.tar.gz)       - Windows x86_64 (cp310-cp313)         tarkik-0.1.0.tar.gz
- macOS Apple Silicon          - macOS Apple Silicon (arm64)
- macOS Intel (x86_64)         - macOS Intel (x86_64)
         |                                  |                                  |
         +----------------------------------+----------------------------------+
                                            |
                                            v
                               [ JOB 4: publish-release ]
                               - Aggregate all artifacts
                               - Generate SHA256SUMS.txt
                               - Publish GitHub Release v*
```

### 7.2 Job 1: `build-binaries`
Compiles standalone `tarkik` and `tarkik-mcp` across 4 platform targets. Windows binaries are compiled with `-C target-feature=+crt-static` to eliminate Microsoft C++ runtime DLL dependencies. Bundles `LICENSE`, `NOTICE`, and `README.md` into standard release archives.

### 7.3 Job 2: `build-python-wheels`
- **Linux:** Employs `PyO3/maturin-action@v1` inside official `manylinux` containers, building wheels against CPython 3.10, 3.11, 3.12, and 3.13.
- **Windows & macOS:** Utilizes `actions/setup-python` to sequentially build wheels against installed Python versions while reusing compiled Rust artifacts.
- **Automated Smoke Test:** Installs the built wheel in an isolated temporary directory and executes `tarkik.TarkikEngine.open()` to verify runtime integrity before publishing.

### 7.4 Job 3: `build-sdist`
Creates standard source distribution (`sdist`) tarballs using `maturin sdist`.

### 7.5 Job 4: `publish-release`
- Downloads all artifacts from preceding jobs.
- Generates cryptographic checksum manifest `SHA256SUMS.txt`.
- Deploys assets directly to GitHub Releases via `softprops/action-gh-release@v3` with auto-generated release notes.

---

## 8. Publishing to PyPI & Package Repositories

### 8.1 Automated Trusted Publishing (GitHub Actions OIDC)

To publish wheels automatically to PyPI upon GitHub Release creation, configure PyPI Trusted Publishing:
1. In PyPI: Project Settings -> **Publishing** -> Add a GitHub publisher for `kartikkumawat/tarkik`.
2. Add the publish step to `release.yml`:

```yaml
  publish-pypi:
    name: Publish to PyPI
    needs: [build-python-wheels, build-sdist]
    runs-on: ubuntu-22.04
    environment:
      name: pypi
      url: https://pypi.org/p/tarkik
    permissions:
      id-token: write # Mandatory for OIDC trusted publishing
    steps:
      - uses: actions/download-artifact@v8
        with:
          pattern: wheels-*
          path: dist
          merge-multiple: true

      - uses: actions/download-artifact@v8
        with:
          name: python-sdist
          path: dist

      - name: Publish package distributions to PyPI
        uses: pypa/gh-action-pypi-publish@release/v1
        with:
          packages-dir: dist/
```

### 8.2 Manual Wheel Upload via `twine`

```bash
# Install twine
pip install twine

# Verify wheel integrity
twine check dist/*

# Test upload on TestPyPI
twine upload --repository testpypi dist/*

# Production upload to PyPI
twine upload dist/*
```

---

## 9. Build Troubleshooting & Diagnostic Handbook

### 9.1 `LNK2038: mismatch detected for 'RuntimeLibrary'` on Windows
- **Cause:** Mixing static CRT (`/MT`) dependencies with dynamic CRT (`/MD`) libraries.
- **Fix:** Ensure `$env:RUSTFLAGS="-C target-feature=+crt-static"` is applied uniformly across all crates.

### 9.2 `cannot find -lpython3.x` or `undefined symbol: PyExc_RuntimeError`
- **Cause:** Rust linker cannot locate the active CPython shared library.
- **Fix:** Set `PYO3_PYTHON` to point to the active python executable, and add the Python `LIBDIR` to `LD_LIBRARY_PATH`:
  ```bash
  export PYO3_PYTHON=$(which python3)
  export LD_LIBRARY_PATH=$(python3 -c "import sysconfig; print(sysconfig.get_config_var('LIBDIR') or '')"):$LD_LIBRARY_PATH
  ```

### 9.3 `GLIBC_2.3x not found` when running Linux binaries on older distros
- **Cause:** Compiling on modern Ubuntu (e.g., 24.04 with glibc 2.38) produces binaries incompatible with older servers (e.g., Ubuntu 20.04 or RHEL 8 with glibc 2.28).
- **Fix:**
  1. Build on `ubuntu-22.04` in CI (glibc 2.35).
  2. Or compile with `cargo zigbuild --target x86_64-unknown-linux-gnu.2.28`.
  3. Or compile static Musl binaries: `cargo build --target x86_64-unknown-linux-musl --release`.

### 9.4 Cargo Target Directory Lock (`Blocking waiting for file lock`)
- **Cause:** Multiple concurrent cargo commands attempting to write to the same `target/` directory.
- **Fix:** Run cargo commands sequentially or assign a separate target folder:
  ```bash
  CARGO_TARGET_DIR=target/alt cargo build ...
  ```

---

## 10. Summary Cheat Sheet

| Task | Command |
|---|---|
| **Build Linux Binaries & Wheel** | `./scripts/build_release.sh` |
| **Build Windows Binaries & Wheel** | `powershell -ExecutionPolicy Bypass -File scripts\build_release.ps1` |
| **Run PGO Optimized Linux Build** | `./scripts/pgo_build.sh` |
| **Compile Musl Static Linux Binary** | `cargo build --release --target x86_64-unknown-linux-musl -p tarkik-cli -p tarkik-mcp` |
| **Build Python Wheel with Maturin** | `maturin build --release --out dist` |
| **Build Wheel Zero-Dependency** | `cargo build --release -p tarkik-python --features extension-module && python3 scripts/package_wheel.py` |
| **Check Entire Workspace** | `cargo check --workspace` |
| **Strict Lint (No Warnings)** | `cargo clippy --workspace --all-targets -- -D warnings` |
| **Run All 16 Crate Tests** | `cargo test --workspace` |
