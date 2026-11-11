<#
.SYNOPSIS
    Builds self-contained Windows release executables (no Cargo/Rust or VCRUNTIME needed)
    and a binary Python wheel (.whl) into dist\.
.DESCRIPTION
    1. Builds tarkik.exe and tarkik-mcp.exe using --release and -C target-feature=+crt-static
       for target x86_64-pc-windows-msvc so binaries run standalone on any 64-bit Windows system.
    2. Bundles tarkik.exe, tarkik-mcp.exe, LICENSE, NOTICE, and README.md into dist\ and creates
       a compressed GitHub Release archive (.zip).
    3. Builds a pre-compiled Python binary wheel (.whl) using maturin if installed, or Cargo +
       scripts\package_wheel.py otherwise.
    4. Writes SHA256SUMS.txt covering all generated release artifacts.
#>
[CmdletBinding()]
param(
    [switch]$SkipBinaries,
    [switch]$SkipPythonWheel,
    [string]$OutDir = "dist"
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

try {
    # Extract workspace version cleanly from root Cargo.toml
    $CargoToml = Get-Content -Path (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine workspace version from Cargo.toml"
    }

    $TargetTriple = "x86_64-pc-windows-msvc"
    $DistRoot = Join-Path $RepoRoot $OutDir
    $BundleName = "tarkik-v$Version-$TargetTriple"
    $BundleDir = Join-Path $DistRoot $BundleName
    $ZipPath = Join-Path $DistRoot "$BundleName.zip"

    New-Item -ItemType Directory -Force -Path $DistRoot | Out-Null

    Write-Host "============================================================"
    Write-Host " Tarkik Release Packager v$Version ($TargetTriple)"
    Write-Host " Output Directory: $DistRoot"
    Write-Host "============================================================"

    $Checksums = @()

    if (-not $SkipBinaries) {
        Write-Host "`n[1/3] Building standalone CRT-static release executables..."
        $PrevRustFlags = $env:RUSTFLAGS
        $env:RUSTFLAGS = "-C target-feature=+crt-static"
        try {
            cargo build --release --target $TargetTriple -p tarkik-cli -p tarkik-mcp --message-format=short
            if ($LASTEXITCODE -ne 0) {
                throw "Cargo release binary build failed with exit code $LASTEXITCODE"
            }
        }
        finally {
            if ($null -ne $PrevRustFlags) {
                $env:RUSTFLAGS = $PrevRustFlags
            } else {
                Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
            }
        }

        if (Test-Path $BundleDir) {
            Remove-Item -Recurse -Force $BundleDir
        }
        New-Item -ItemType Directory -Force -Path $BundleDir | Out-Null

        $ReleaseBinDir = Join-Path $RepoRoot "target\$TargetTriple\release"
        Copy-Item (Join-Path $ReleaseBinDir "tarkik.exe") -Destination (Join-Path $BundleDir "tarkik.exe") -Force
        Copy-Item (Join-Path $ReleaseBinDir "tarkik-mcp.exe") -Destination (Join-Path $BundleDir "tarkik-mcp.exe") -Force
        Copy-Item (Join-Path $RepoRoot "LICENSE") -Destination (Join-Path $BundleDir "LICENSE") -Force
        Copy-Item (Join-Path $RepoRoot "NOTICE") -Destination (Join-Path $BundleDir "NOTICE") -Force
        Copy-Item (Join-Path $RepoRoot "README.md") -Destination (Join-Path $BundleDir "README.md") -Force

        # Verify standalone EXEs run cleanly right out of the bundle folder
        $CliVer = & (Join-Path $BundleDir "tarkik.exe") --version
        if ($LASTEXITCODE -ne 0) { throw "tarkik.exe --version check failed" }
        $McpVer = & (Join-Path $BundleDir "tarkik-mcp.exe") --version
        if ($LASTEXITCODE -ne 0) { throw "tarkik-mcp.exe --version check failed" }
        Write-Host "  Verified executables: $CliVer | $McpVer"

        if (Test-Path $ZipPath) {
            Remove-Item -Force $ZipPath
        }
        Compress-Archive -Path "$BundleDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
        Write-Host "  Created release archive: $ZipPath"

        $Checksums += (Get-FileHash -Algorithm SHA256 $ZipPath)
        $Checksums += (Get-FileHash -Algorithm SHA256 (Join-Path $BundleDir "tarkik.exe"))
        $Checksums += (Get-FileHash -Algorithm SHA256 (Join-Path $BundleDir "tarkik-mcp.exe"))
    }

    if (-not $SkipPythonWheel) {
        Write-Host "`n[2/3] Building Python binary wheel (.whl)..."
        # Remove older tarkik wheels in OutDir so checksums stay clean
        Get-ChildItem -Path $DistRoot -Filter "tarkik-*.whl" -ErrorAction SilentlyContinue | Remove-Item -Force

        $MaturinCmd = Get-Command maturin -ErrorAction SilentlyContinue
        if ($MaturinCmd) {
            $PyExe = (Get-Command python).Source
            Write-Host "  Using maturin at $($MaturinCmd.Source) with $PyExe"
            maturin build --release --out $DistRoot -i $PyExe
            if ($LASTEXITCODE -ne 0) {
                throw "maturin build failed with exit code $LASTEXITCODE"
            }
        } else {
            Write-Host "  maturin not found; compiling PyO3 cdylib via Cargo + scripts\package_wheel.py"
            cargo build --release -p tarkik-python --features extension-module --message-format=short
            if ($LASTEXITCODE -ne 0) {
                throw "Cargo Python cdylib build failed with exit code $LASTEXITCODE"
            }
            python (Join-Path $RepoRoot "scripts\package_wheel.py") --repo-root $RepoRoot --out-dir $DistRoot
            if ($LASTEXITCODE -ne 0) {
                throw "scripts\package_wheel.py failed with exit code $LASTEXITCODE"
            }
        }

        $BuiltWheels = Get-ChildItem -Path $DistRoot -Filter "tarkik-*.whl"
        foreach ($w in $BuiltWheels) {
            Write-Host "  Created Python wheel: $($w.FullName)"
            $Checksums += (Get-FileHash -Algorithm SHA256 $w.FullName)
        }
    }

    Write-Host "`n[3/3] Writing SHA256SUMS.txt..."
    $ChecksumLines = foreach ($entry in $Checksums) {
        $RelName = $entry.Path.Substring($DistRoot.Length).TrimStart('\', '/').Replace('\', '/')
        "$($entry.Hash.ToLowerInvariant())  $RelName"
    }
    $ChecksumPath = Join-Path $DistRoot "SHA256SUMS.txt"
    [System.IO.File]::WriteAllLines($ChecksumPath, [string[]]$ChecksumLines, (New-Object System.Text.UTF8Encoding $false))

    Write-Host "============================================================"
    Write-Host " Release artifacts ready in $DistRoot"
    Get-Content $ChecksumPath | ForEach-Object { Write-Host "  $_" }
    Write-Host "============================================================"
}
finally {
    Pop-Location
}

