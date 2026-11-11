<#
.SYNOPSIS
    Installs Tarkik standalone executables (tarkik.exe, tarkik-mcp.exe) and
    the pre-compiled Python wheel locally without requiring Cargo or Rust.
.DESCRIPTION
    1. Builds dist\ artifacts if they are not already present (unless -SkipBuild).
    2. Copies tarkik.exe, tarkik-mcp.exe, LICENSE, and NOTICE to
       %LOCALAPPDATA%\Programs\tarkik\bin and registers it on the User PATH.
    3. Installs the matching pre-compiled Python wheel from dist\ into the active
       local Python environment via pip.
#>
[CmdletBinding()]
param(
    [switch]$SkipBuild,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\tarkik\bin")
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$DistRoot = Join-Path $RepoRoot "dist"

$CargoToml = Get-Content -Path (Join-Path $RepoRoot "Cargo.toml") -Raw
if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $Version = $Matches[1]
} else {
    throw "Could not determine workspace version from Cargo.toml"
}

$BundleDir = Join-Path $DistRoot "tarkik-v$Version-x86_64-pc-windows-msvc"

if (-not $SkipBuild -and (-not (Test-Path (Join-Path $BundleDir "tarkik.exe")) -or -not (Get-ChildItem -Path $DistRoot -Filter "tarkik-*.whl" -ErrorAction SilentlyContinue))) {
    Write-Host "Release artifacts missing in dist\; building them now..."
    & (Join-Path $PSScriptRoot "build_release.ps1") -OutDir $DistRoot
    if ($LASTEXITCODE -ne 0) { throw "Release build failed" }
}

Write-Host "============================================================"
Write-Host " Installing Tarkik v$Version Locally (No Cargo / Rust Required)"
Write-Host "============================================================"

# 1. Install standalone executables to per-user bin directory
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
foreach ($file in @("tarkik.exe", "tarkik-mcp.exe", "LICENSE", "NOTICE")) {
    $src = Join-Path $BundleDir $file
    if (-not (Test-Path $src)) {
        throw "Expected release file missing: $src"
    }
    Copy-Item $src -Destination (Join-Path $InstallDir $file) -Force
}
Write-Host "[1/3] Installed executables to: $InstallDir"

# Add InstallDir to User PATH cleanly if absent
$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
$PathParts = @()
if ($UserPath) {
    $PathParts = $UserPath -split ';' | Where-Object { $_ -and $_.Trim() -ne "" }
}
$AlreadyOnPath = $PathParts | Where-Object { $_.TrimEnd('\') -ieq $InstallDir.TrimEnd('\') }
if (-not $AlreadyOnPath) {
    $NewUserPath = (@($PathParts) + @($InstallDir)) -join ';'
    [Environment]::SetEnvironmentVariable("Path", $NewUserPath, "User")
    Write-Host "      Added $InstallDir to User PATH (new terminals will pick it up automatically)"
} else {
    Write-Host "      $InstallDir is already on User PATH"
}
if (($env:Path -split ';') -notcontains $InstallDir) {
    $env:Path = "$InstallDir;$env:Path"
}

# 2. Install pre-built Python wheel into local Python
$Wheels = Get-ChildItem -Path $DistRoot -Filter "tarkik-*.whl" | Sort-Object LastWriteTime -Descending
if (-not $Wheels) {
    throw "No .whl file found in $DistRoot"
}
$WheelPath = $Wheels[0].FullName

Write-Host "[2/3] Installing Python wheel: $($Wheels[0].Name)"
$ErrorActionPreference = 'Continue'
python -m pip install --no-index --no-deps --force-reinstall $WheelPath
if ($LASTEXITCODE -ne 0) {
    Write-Host "      System site-packages not writable; retrying with --user..."
    python -m pip install --user --no-index --no-deps --force-reinstall $WheelPath
    if ($LASTEXITCODE -ne 0) {
        throw "pip install failed with exit code $LASTEXITCODE"
    }
}
$ErrorActionPreference = 'Stop'

# 3. Verify local install from outside the repository root
Write-Host "[3/3] Verifying local CLI, MCP binary, and Python import from $env:TEMP..."
Push-Location $env:TEMP
try {
    $CliOut = & (Join-Path $InstallDir "tarkik.exe") --version
    if ($LASTEXITCODE -ne 0) { throw "tarkik.exe verification failed" }
    $McpOut = & (Join-Path $InstallDir "tarkik-mcp.exe") --version
    if ($LASTEXITCODE -ne 0) { throw "tarkik-mcp.exe verification failed" }
    $PyOut = python -c "import tarkik; print(f'tarkik=={tarkik.__version__} ({tarkik.__file__}) exports={len(tarkik.__all__)}')"
    if ($LASTEXITCODE -ne 0) { throw "python import tarkik failed" }
    Write-Host "      CLI:    $CliOut"
    Write-Host "      MCP:    $McpOut"
    Write-Host "      Python: $PyOut"
}
finally {
    Pop-Location
}
Write-Host "============================================================"
Write-Host " Local installation complete!"
Write-Host "============================================================"

