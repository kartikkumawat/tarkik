#!/usr/bin/env bash
# ==============================================================================
# Tarkik Engine - Automated Profile-Guided Optimization (PGO) Build Pipeline
#
# Implements LLVM Profile-Guided Optimization for C/C++-level execution speed:
#   1. Builds instrumented binary (-Cprofile-generate)
#   2. Runs representative real-world ingestion, traversal & impact workloads
#   3. Merges raw LLVM profraw profiles into merged.profdata
#   4. Re-compiles final production binary (-Cprofile-use + Fat LTO)
#   5. Verifies and benchmarks the final optimized binary
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORKSPACE_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PGO_DATA_DIR="/tmp/tarkik-pgo-data"

cd "${WORKSPACE_ROOT}"
export PATH="${HOME}/.cargo/bin:${PATH}"

echo "=============================================================================="
echo " TARKIK ENGINE - PROFILE-GUIDED OPTIMIZATION (PGO) PIPELINE"
echo " Workspace: ${WORKSPACE_ROOT}"
echo "=============================================================================="

# 1. Locate llvm-profdata
LLVM_PROFDATA=""
if command -v llvm-profdata >/dev/null 2>&1; then
    LLVM_PROFDATA="$(command -v llvm-profdata)"
else
    SYSROOT="$(rustc --print sysroot)"
    HOST="$(rustc -vV | grep 'host:' | awk '{print $2}')"
    CANDIDATE="${SYSROOT}/lib/rustlib/${HOST}/bin/llvm-profdata"
    if [[ -f "${CANDIDATE}" ]]; then
        LLVM_PROFDATA="${CANDIDATE}"
    fi
fi

if [[ -z "${LLVM_PROFDATA}" || ! -x "${LLVM_PROFDATA}" ]]; then
    echo "[-] ERROR: llvm-profdata not found."
    echo "    Please run: rustup component add llvm-tools"
    exit 1
fi

echo "[+] Using LLVM profdata tool: ${LLVM_PROFDATA}"

# 2. Prepare clean profile collection directory
rm -rf "${PGO_DATA_DIR}"
mkdir -p "${PGO_DATA_DIR}"

# 3. Phase 1: Build Instrumented Binary
echo ""
echo "[Step 1/5] Compiling instrumented release binary (-Cprofile-generate)..."
export RUSTFLAGS="-Cprofile-generate=${PGO_DATA_DIR}"
cargo build --release -p tarkik-cli

INSTRUMENTED_BIN="${WORKSPACE_ROOT}/target/release/tarkik"
if [[ ! -f "${INSTRUMENTED_BIN}" ]]; then
    echo "[-] ERROR: Instrumented binary not found at ${INSTRUMENTED_BIN}"
    exit 1
fi
echo "[+] Instrumented binary built successfully."

# 4. Phase 2: Execute Representative Workloads
echo ""
echo "[Step 2/5] Exercising instrumented workloads across live codebase..."

echo " -> Workload 1: Full Cold Ingestion with Persistent WAL Checkpointing..."
"${INSTRUMENTED_BIN}" . --persist >/dev/null

echo " -> Workload 2: In-Memory High-Speed Ingestion & Cycle Detection..."
"${INSTRUMENTED_BIN}" . >/dev/null

echo " -> Workload 3: Change Impact Analysis & Blast Radius on Core Lib..."
"${INSTRUMENTED_BIN}" impact crates/tarkik-core/src/lib.rs >/dev/null

echo " -> Workload 4: Symbol-Level Transitive Traversal (SemanticPipeline)..."
"${INSTRUMENTED_BIN}" impact SemanticPipeline >/dev/null

echo " -> Workload 5: Symbol Search & Call Graph Query..."
"${INSTRUMENTED_BIN}" impact SymbolId >/dev/null

PROFRAW_COUNT=$(find "${PGO_DATA_DIR}" -name "*.profraw" | wc -l)
echo "[+] Collected ${PROFRAW_COUNT} raw LLVM profile trace(s) in ${PGO_DATA_DIR}."

if [[ "${PROFRAW_COUNT}" -eq 0 ]]; then
    echo "[-] ERROR: No .profraw profiles were generated during workload execution."
    exit 1
fi

# 5. Phase 3: Merge Profiles
echo ""
echo "[Step 3/5] Merging raw profiles into unified profile dataset..."
"${LLVM_PROFDATA}" merge -o "${PGO_DATA_DIR}/merged.profdata" "${PGO_DATA_DIR}"/*.profraw
MERGED_SIZE=$(ls -lh "${PGO_DATA_DIR}/merged.profdata" | awk '{print $5}')
echo "[+] Successfully created merged profile: ${PGO_DATA_DIR}/merged.profdata (${MERGED_SIZE})"

# 6. Phase 4: Compile Final PGO-Optimized Binary
echo ""
echo "[Step 4/5] Recompiling final PGO-optimized binary (-Cprofile-use + Fat LTO)..."
# Clear previous RUSTFLAGS and point to merged profdata
export RUSTFLAGS="-Cprofile-use=${PGO_DATA_DIR}/merged.profdata -Cllvm-args=-pgo-warn-missing-function"
cargo build --release -p tarkik-cli

# 7. Phase 5: Verification & Benchmark
echo ""
echo "[Step 5/5] Benchmarking final PGO-optimized binary..."
FINAL_BIN="${WORKSPACE_ROOT}/target/release/tarkik"
FINAL_SIZE=$(ls -lh "${FINAL_BIN}" | awk '{print $5}')

echo "=============================================================================="
echo " PGO OPTIMIZATION RESULTS"
echo " Binary Location: ${FINAL_BIN} (${FINAL_SIZE})"
echo "=============================================================================="

# Run final benchmark
"${FINAL_BIN}" .

echo ""
echo "[+] Profile-Guided Optimization completed successfully!"
echo "=============================================================================="

