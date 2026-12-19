# Full verification pipeline for Muntin:
# unit tests, clippy (standalone + Store no-default-features), release build, isolated smoke test, and MSIX pack
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
$prevRustFlags = $env:RUSTFLAGS
try {
    $remapFlags = "--remap-path-prefix=$env:USERPROFILE=/build --remap-path-prefix=$root=/src"
    if ($env:CARGO_HOME) {
        $remapFlags = "$remapFlags --remap-path-prefix=$env:CARGO_HOME=/cargo"
    }

    Write-Host "[1/6] Running unit tests (--locked)..."
    cargo test --locked
    if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }

    Write-Host "[2/6] Running clippy lints (standalone + Store MSIX profiles)..."
    cargo clippy --locked --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw "cargo clippy (standalone) failed" }
    cargo clippy --locked --no-default-features --all-targets -- -D warnings
    if ($LASTEXITCODE -ne 0) { throw "cargo clippy (store no-default-features) failed" }

    Write-Host "[3/6] Building optimized standalone release binary..."
    $env:RUSTFLAGS = if ($prevRustFlags) { "$prevRustFlags $remapFlags" } else { $remapFlags }
    cargo build --release --locked
    $env:RUSTFLAGS = $prevRustFlags
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

    $exe = Join-Path $root "target\release\muntin.exe"
    $sizeKb = [Math]::Round((Get-Item -LiteralPath $exe).Length / 1KB, 1)
    Write-Host "Standalone release binary size: ${sizeKb} KB"

    Write-Host "[4/6] Running isolated GUI + Direct2D + memory/handle smoke test..."
    $tempData = Join-Path ([System.IO.Path]::GetTempPath()) ("muntin-smoke-" + [Guid]::NewGuid().ToString("N"))
    New-Item -ItemType Directory -Force -Path $tempData | Out-Null
    try {
        cargo build --locked
        if ($LASTEXITCODE -ne 0) { throw "cargo build (debug) failed" }
        $debugExe = Join-Path $root "target\debug\muntin.exe"
        $out = & $debugExe --smoke-test --data-dir $tempData 2>&1
        if ($LASTEXITCODE -ne 0) {
            Write-Host $out
            throw "Smoke test failed with exit code $LASTEXITCODE"
        }
        Write-Host $out
        if (-not ($out -match "SMOKE_OK")) {
            throw "Smoke test did not emit SMOKE_OK marker"
        }
    } finally {
        if (Test-Path -LiteralPath $tempData) {
            Remove-Item -LiteralPath $tempData -Recurse -Force
        }
    }

    Write-Host "[5/6] Building Microsoft Store MSIX package (dev unsigned check)..."
    powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "scripts\build-msix.ps1") -AllowUnsignedDev
    if ($LASTEXITCODE -ne 0) { throw "MSIX packaging failed" }

    Write-Host "[6/6] Re-building standalone release binary for final dist check..."
    $env:RUSTFLAGS = if ($prevRustFlags) { "$prevRustFlags $remapFlags" } else { $remapFlags }
    cargo build --release --locked
    $env:RUSTFLAGS = $prevRustFlags
    if ($LASTEXITCODE -ne 0) { throw "final standalone release build failed" }

    Write-Host "ALL 6 VERIFICATION CHECKS PASSED."
} finally {
    $env:RUSTFLAGS = $prevRustFlags
    Pop-Location
}
