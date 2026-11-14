#!/usr/bin/env bash
# ==============================================================================
# Tarkik Release Packager for Linux & macOS
#
# Builds self-contained release executables (`tarkik`, `tarkik-mcp`) and a
# pre-compiled Python binary wheel (.whl) into dist/.
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
OUT_DIR="${REPO_ROOT}/dist"

SKIP_BINARIES=0
SKIP_PYTHON_WHEEL=0

# Parse arguments
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-binaries)
      SKIP_BINARIES=1
      shift
      ;;
    --skip-python-wheel)
      SKIP_PYTHON_WHEEL=1
      shift
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    -h|--help)
      echo "Usage: $0 [--skip-binaries] [--skip-python-wheel] [--out-dir <dir>]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

cd "${REPO_ROOT}"

# Extract workspace version from root Cargo.toml
VERSION=$(grep -m1 '^version' Cargo.toml | sed -E 's/version[[:space:]]*=[[:space:]]*"([^"]+)"/\1/')
if [[ -z "${VERSION}" ]]; then
  echo "Error: Could not determine workspace version from Cargo.toml" >&2
  exit 1
fi

# Detect platform target triple
OS_NAME="$(uname -s)"
ARCH_NAME="$(uname -m)"

case "${OS_NAME}" in
  Linux)
    case "${ARCH_NAME}" in
      x86_64)  TARGET_TRIPLE="x86_64-unknown-linux-gnu" ;;
      aarch64) TARGET_TRIPLE="aarch64-unknown-linux-gnu" ;;
      *)       TARGET_TRIPLE="${ARCH_NAME}-unknown-linux-gnu" ;;
    esac
    ;;
  Darwin)
    case "${ARCH_NAME}" in
      arm64)   TARGET_TRIPLE="aarch64-apple-darwin" ;;
      x86_64)  TARGET_TRIPLE="x86_64-apple-darwin" ;;
      *)       TARGET_TRIPLE="${ARCH_NAME}-apple-darwin" ;;
    esac
    ;;
  *)
    echo "Unsupported OS: ${OS_NAME}. For Windows, use scripts/build_release.ps1" >&2
    exit 1
    ;;
esac

BUNDLE_NAME="tarkik-v${VERSION}-${TARGET_TRIPLE}"
BUNDLE_DIR="${OUT_DIR}/${BUNDLE_NAME}"
ARCHIVE_PATH="${OUT_DIR}/${BUNDLE_NAME}.tar.gz"

mkdir -p "${OUT_DIR}"

echo "============================================================"
echo " Tarkik Release Packager v${VERSION} (${TARGET_TRIPLE})"
echo " Output Directory: ${OUT_DIR}"
echo "============================================================"

# Step 1: Build release binaries
if [[ "${SKIP_BINARIES}" -eq 0 ]]; then
  echo ""
  echo "[1/3] Building standalone release executables..."
  cargo build --release -p tarkik-cli -p tarkik-mcp --message-format=short

  rm -rf "${BUNDLE_DIR}" "${ARCHIVE_PATH}"
  mkdir -p "${BUNDLE_DIR}"

  RELEASE_BIN_DIR="${REPO_ROOT}/target/release"

  # Copy binaries and strip symbols to minimize size
  cp "${RELEASE_BIN_DIR}/tarkik" "${BUNDLE_DIR}/tarkik"
  cp "${RELEASE_BIN_DIR}/tarkik-mcp" "${BUNDLE_DIR}/tarkik-mcp"

  if command -v strip >/dev/null 2>&1; then
    strip "${BUNDLE_DIR}/tarkik" "${BUNDLE_DIR}/tarkik-mcp" 2>/dev/null || true
  fi

  # Bundle legal notices and readme
  cp "${REPO_ROOT}/LICENSE" "${BUNDLE_DIR}/LICENSE"
  cp "${REPO_ROOT}/NOTICE" "${BUNDLE_DIR}/NOTICE"
  cp "${REPO_ROOT}/README.md" "${BUNDLE_DIR}/README.md"

  # Smoke test binaries directly out of bundle folder
  CLI_VER="$("${BUNDLE_DIR}/tarkik" --version)"
  MCP_VER="$("${BUNDLE_DIR}/tarkik-mcp" --version)"
  echo "  Verified executables: ${CLI_VER} | ${MCP_VER}"

  # Package into compressed tarball (.tar.gz)
  tar -C "${OUT_DIR}" -czf "${ARCHIVE_PATH}" "${BUNDLE_NAME}"
  echo "  Created release archive: ${ARCHIVE_PATH}"
fi

# Step 2: Build Python binary wheel
if [[ "${SKIP_PYTHON_WHEEL}" -eq 0 ]]; then
  echo ""
  echo "[2/3] Building Python binary wheel (.whl)..."
  rm -f "${OUT_DIR}"/tarkik-*.whl

  if command -v maturin >/dev/null 2>&1; then
    echo "  Using installed maturin at $(command -v maturin)"
    maturin build --release --out "${OUT_DIR}"
  else
    echo "  maturin not found; compiling PyO3 cdylib via Cargo + scripts/package_wheel.py"
    cargo build --release -p tarkik-python --features extension-module --message-format=short
    python3 "${REPO_ROOT}/scripts/package_wheel.py" --repo-root "${REPO_ROOT}" --out-dir "${OUT_DIR}"
  fi

  for whl in "${OUT_DIR}"/tarkik-*.whl; do
    if [[ -f "${whl}" ]]; then
      echo "  Created Python wheel: $(basename "${whl}")"
    fi
  done
fi

# Step 3: Compute SHA256 checksums
echo ""
echo "[3/3] Generating SHA256SUMS.txt..."
cd "${OUT_DIR}"
rm -f SHA256SUMS.txt

if command -v sha256sum >/dev/null 2>&1; then
  sha256sum * > SHA256SUMS.txt 2>/dev/null || true
elif command -v shasum >/dev/null 2>&1; then
  shasum -a 256 * > SHA256SUMS.txt 2>/dev/null || true
fi

echo "============================================================"
echo " Release artifacts ready in ${OUT_DIR}:"
if [[ -f SHA256SUMS.txt ]]; then
  sed 's/^/  /' SHA256SUMS.txt
else
  ls -lh "${OUT_DIR}"
fi
echo "============================================================"
