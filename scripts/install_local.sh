#!/usr/bin/env bash
# ==============================================================================
# Tarkik Engine - Local Standalone Binary & Python SDK Installer (Linux & macOS)
# Installs standalone executables (tarkik, tarkik-mcp) and the native Python
# library without requiring Cargo or Rust on end-user machines.
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
DIST_DIR="${REPO_ROOT}/dist"
TARGET_RELEASE="${REPO_ROOT}/target/release"

INSTALL_DIR="${INSTALL_DIR:-${HOME}/.local/bin}"
PYTHON_BIN="${PYTHON:-python3}"

echo "============================================================"
echo " Installing Tarkik Standalone Executable (No Cargo/Rust needed)"
echo " Target Directory: ${INSTALL_DIR}"
echo "============================================================"

# 1. Locate binaries
TARKIK_BIN=""
TARKIK_MCP_BIN=""

if [[ -f "${REPO_ROOT}/tarkik" ]]; then
    TARKIK_BIN="${REPO_ROOT}/tarkik"
elif [[ -f "${TARGET_RELEASE}/tarkik" ]]; then
    TARKIK_BIN="${TARGET_RELEASE}/tarkik"
elif [[ -d "${DIST_DIR}" ]]; then
    FOUND=$(find "${DIST_DIR}" -type f -name "tarkik" 2>/dev/null | head -n 1 || true)
    if [[ -n "${FOUND}" ]]; then
        TARKIK_BIN="${FOUND}"
    fi
fi

if [[ -f "${REPO_ROOT}/tarkik-mcp" ]]; then
    TARKIK_MCP_BIN="${REPO_ROOT}/tarkik-mcp"
elif [[ -f "${TARGET_RELEASE}/tarkik-mcp" ]]; then
    TARKIK_MCP_BIN="${TARGET_RELEASE}/tarkik-mcp"
elif [[ -d "${DIST_DIR}" ]]; then
    FOUND=$(find "${DIST_DIR}" -type f -name "tarkik-mcp" 2>/dev/null | head -n 1 || true)
    if [[ -n "${FOUND}" ]]; then
        TARKIK_MCP_BIN="${FOUND}"
    fi
fi

if [[ -z "${TARKIK_BIN}" ]]; then
    echo "[-] Error: 'tarkik' binary not found. Build once with 'cargo build --release' or download from releases."
    exit 1
fi

mkdir -p "${INSTALL_DIR}"

# 2. Install tarkik CLI
echo "[1/3] Installing 'tarkik' to ${INSTALL_DIR}/tarkik..."
cp -f "${TARKIK_BIN}" "${INSTALL_DIR}/tarkik"
chmod +x "${INSTALL_DIR}/tarkik"

# 3. Install tarkik-mcp server if available
if [[ -n "${TARKIK_MCP_BIN}" ]]; then
    echo "[2/3] Installing 'tarkik-mcp' to ${INSTALL_DIR}/tarkik-mcp..."
    cp -f "${TARKIK_MCP_BIN}" "${INSTALL_DIR}/tarkik-mcp"
    chmod +x "${INSTALL_DIR}/tarkik-mcp"
else
    echo "[2/3] 'tarkik-mcp' binary not found; skipping MCP server binary installation."
fi

# 4. Check PATH
echo "[3/3] Verifying PATH environment..."
case ":${PATH}:" in
    *:"${INSTALL_DIR}":*)
        echo "      '${INSTALL_DIR}' is already in your PATH."
        ;;
    *)
        echo "      [!] Note: '${INSTALL_DIR}' is not currently in your PATH."
        echo "      Add it to your shell configuration file (~/.bashrc or ~/.zshrc):"
        echo "        export PATH=\"${INSTALL_DIR}:\$PATH\""
        ;;
esac

# 5. Verification
echo ""
echo "============================================================"
"${INSTALL_DIR}/tarkik" --version
echo "Successfully installed! Run 'tarkik --help' or 'tarkik audit .' to get started."
echo "============================================================"

