<#
.SYNOPSIS
    Ultra-Fast Code & Symbol Search Utility for CodeGraph Engine (Rust & Multi-Language)
.DESCRIPTION
    Leverages ripgrep with pre-tuned configurations to quickly find definitions,
    unsafe usages, async tasks, queries, and symbols across the codebase.
.PARAMETER Pattern
    Search query regex or symbol name.
.PARAMETER Kind
    Type of search: symbol, fn, struct, enum, trait, unsafe, error, or all (default).
.PARAMETER RustOnly
    Only search Rust source files (*.rs).
.EXAMPLE
    .\scripts\fast_search.ps1 -Kind fn -Pattern "build_graph"
    .\scripts\fast_search.ps1 -Kind unsafe
    .\scripts\fast_search.ps1 -Pattern "SalsaDatabase" -RustOnly
#>

param(
    [Parameter(Position = 0, Mandatory = $false)]
    [string]$Pattern = "",

    [Parameter(Position = 1)]
    [ValidateSet("all", "symbol", "fn", "struct", "enum", "trait", "unsafe", "error", "todo")]
    [string]$Kind = "all",

    [switch]$RustOnly,
    [switch]$FilesOnly,
    [int]$Context = 2
)

$rgExists = Get-Command rg -ErrorAction SilentlyContinue

if (-not $rgExists) {
    Write-Warning "ripgrep (rg) not detected in PATH. Falling back to Select-String (slower)."
}

$rgArgs = @("--smart-case", "--max-columns=300")

if ($RustOnly -or ($Kind -ne "all" -and $Kind -ne "todo")) {
    $rgArgs += @("-t", "rust")
}

if ($FilesOnly) {
    $rgArgs += "-l"
} elseif ($Context -gt 0) {
    $rgArgs += @("-C", "$Context")
}

$searchRegex = ""

switch ($Kind) {
    "symbol" {
        $searchRegex = "(pub(\(crate\))?\s+)?(fn|struct|enum|trait|type|const|static)\s+$Pattern"
    }
    "fn" {
        $searchRegex = "(pub(\(crate\))?\s+)?(async\s+)?fn\s+$Pattern"
    }
    "struct" {
        $searchRegex = "(pub(\(crate\))?\s+)?struct\s+$Pattern"
    }
    "enum" {
        $searchRegex = "(pub(\(crate\))?\s+)?enum\s+$Pattern"
    }
    "trait" {
        $searchRegex = "(pub(\(crate\))?\s+)?trait\s+$Pattern"
    }
    "unsafe" {
        $searchRegex = "unsafe\s*(\{|fn|impl|trait)"
    }
    "error" {
        $searchRegex = "(#\[derive\(.*Error.*\)\]|enum\s+\w*Error|struct\s+\w*Error)"
    }
    "todo" {
        $searchRegex = "(TODO|FIXME|SAFETY|HACK|PERF):"
    }
    default {
        $searchRegex = $Pattern
    }
}

if ([string]::IsNullOrWhiteSpace($searchRegex)) {
    Write-Error "Search pattern cannot be empty."
    exit 1
}

Write-Host "🔍 Searching [$Kind] pattern: '$searchRegex'..." -ForegroundColor Cyan

if ($rgExists) {
    & rg @rgArgs -- $searchRegex .
} else {
    $filter = if ($RustOnly) { "*.rs" } else { "*.*" }
    Get-ChildItem -Path . -Recurse -Filter $filter -Exclude "target", ".git", ".venv" |
        Select-String -Pattern $searchRegex |
        Select-Object Path, LineNumber, Line
}

