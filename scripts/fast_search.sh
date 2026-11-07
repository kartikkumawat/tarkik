#!/usr/bin/env bash
# Fast Code & Symbol Search Utility for CodeGraph Engine (Rust & Multi-Language)
set -euo pipefail

usage() {
    cat <<EOF
Usage: $(basename "$0") [-k kind] [-r] [-l] [-C context] <pattern>

Options:
  -k KIND     Search kind: all, symbol, fn, struct, enum, trait, unsafe, error, todo (default: all)
  -r          Rust files only (*.rs)
  -l          Files only (list matching files)
  -C NUM      Lines of context (default: 2)
  -h          Show this help message

Examples:
  $(basename "$0") -k fn "build_graph"
  $(basename "$0") -k unsafe
  $(basename "$0") -r "SalsaDatabase"
EOF
    exit 1
}

KIND="all"
RUST_ONLY=false
FILES_ONLY=false
CONTEXT=2

while getopts "k:rlC:h" opt; do
    case "$opt" in
        k) KIND="$OPTARG" ;;
        r) RUST_ONLY=true ;;
        l) FILES_ONLY=true ;;
        C) CONTEXT="$OPTARG" ;;
        h) usage ;;
        *) usage ;;
    esac
done
shift $((OPTIND - 1))

PATTERN="${1:-}"

if [ -z "$PATTERN" ] && [ "$KIND" != "unsafe" ] && [ "$KIND" != "error" ] && [ "$KIND" != "todo" ]; then
    echo "Error: Search pattern required." >&2
    usage
fi

RG_ARGS=("--smart-case" "--max-columns=300")

if [ "$RUST_ONLY" = true ] || [ "$KIND" != "all" ] && [ "$KIND" != "todo" ]; then
    RG_ARGS+=("-t" "rust")
fi

if [ "$FILES_ONLY" = true ]; then
    RG_ARGS+=("-l")
elif [ "$CONTEXT" -gt 0 ]; then
    RG_ARGS+=("-C" "$CONTEXT")
fi

case "$KIND" in
    symbol) SEARCH_REGEX="(pub(\(crate\))?\s+)?(fn|struct|enum|trait|type|const|static)\s+$PATTERN" ;;
    fn)     SEARCH_REGEX="(pub(\(crate\))?\s+)?(async\s+)?fn\s+$PATTERN" ;;
    struct) SEARCH_REGEX="(pub(\(crate\))?\s+)?struct\s+$PATTERN" ;;
    enum)   SEARCH_REGEX="(pub(\(crate\))?\s+)?enum\s+$PATTERN" ;;
    trait)  SEARCH_REGEX="(pub(\(crate\))?\s+)?trait\s+$PATTERN" ;;
    unsafe) SEARCH_REGEX="unsafe\s*(\{|fn|impl|trait)" ;;
    error)  SEARCH_REGEX="(#\[derive\(.*Error.*\)\]|enum\s+\w*Error|struct\s+\w*Error)" ;;
    todo)   SEARCH_REGEX="(TODO|FIXME|SAFETY|HACK|PERF):" ;;
    all)    SEARCH_REGEX="$PATTERN" ;;
    *)      echo "Unknown kind: $KIND" >&2; exit 1 ;;
esac

echo "🔍 Searching [$KIND] pattern: '$SEARCH_REGEX'..." >&2

if command -v rg >/dev/null 2>&1; then
    exec rg "${RG_ARGS[@]}" -- "$SEARCH_REGEX" .
else
    echo "Notice: ripgrep (rg) not found, falling back to grep." >&2
    exec grep -rnE "$SEARCH_REGEX" .
fi

