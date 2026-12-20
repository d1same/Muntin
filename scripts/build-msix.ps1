# Builds a Microsoft Store-ready MSIX package using the installed Windows 10/11 SDK makeappx.exe.
# Compiles Muntin with `--no-default-features` so standalone self-update code is stripped at compile time.
param(
    [ValidatePattern('^$|^\d+\.\d+\.\d+\.\d+$')]
    [string]$Version = "",

    [ValidatePattern('^[A-Za-z0-9._\-]{3,50}$')]
    [string]$IdentityName = "Disame.Muntin",

    [ValidatePattern('^CN=[A-Za-z0-9._\- ]{1,128}$')]
    [string]$Publisher = "CN=CC350014-1964-4C3C-BCF7-6D4262F0EC93",

    [ValidatePattern('^[A-Za-z0-9._\- ]{1,128}$')]
    [string]$PublisherDisplayName = "Disame",

    [ValidatePattern('^[A-Za-z0-9_\-]{1,64}$')]
    [string]$OutDir = "dist",

    [switch]$AllowUnsignedDev
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ($Publisher -eq "CN=MuntinPublisher" -and -not $AllowUnsignedDev) {
    throw "Refusing to package release with placeholder Publisher 'CN=MuntinPublisher'. Pass your Partner Center Publisher CN or -AllowUnsignedDev for local testing."
}

$root = (Resolve-Path -LiteralPath (Split-Path -Parent $PSScriptRoot)).Path
if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
        $Version = "$($Matches[1]).0"
    } else {
        throw "Failed to parse version from Cargo.toml"
    }
}
Push-Location -LiteralPath $root
$prevRustFlags = $env:RUSTFLAGS
try {
    # Remap local developer paths out of panic/debug strings in release binaries
    $remapFlags = "--remap-path-prefix=$env:USERPROFILE=/build --remap-path-prefix=$root=/src"
    if ($env:CARGO_HOME) {
        $remapFlags = "$remapFlags --remap-path-prefix=$env:CARGO_HOME=/cargo"
    }
    $env:RUSTFLAGS = if ($prevRustFlags) { "$prevRustFlags $remapFlags" } else { $remapFlags }

    # Always build a fresh Store MSIX binary with locked deps and standalone updater stripped at compile time
    Write-Host "Building Store-compliant release binary v$Version (--locked --no-default-features)..."
    cargo build --release --locked --no-default-features
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release --locked --no-default-features failed" }

    $exePath = Join-Path $root "target\release\muntin.exe"
    if (-not (Test-Path -LiteralPath $exePath)) {
        throw "Expected release binary not found at $exePath"
    }

    $sdkRoot = "C:\Program Files (x86)\Windows Kits\10\bin"
    $sdkBinDir = Get-ChildItem -LiteralPath $sdkRoot -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName "x64" } |
        Where-Object { Test-Path -LiteralPath (Join-Path $_ "makeappx.exe") } |
        Select-Object -First 1

    if (-not $sdkBinDir) {
        throw "Windows SDK makeappx.exe (x64) not found under $sdkRoot"
    }
    $makeappx = Join-Path $sdkBinDir "makeappx.exe"
    $makepri = Join-Path $sdkBinDir "makepri.exe"

    $outRoot = [System.IO.Path]::GetFullPath((Join-Path $root $OutDir))
    if (-not $outRoot.StartsWith($root + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Output directory escapes repository root: $outRoot"
    }

    $staging = Join-Path $outRoot "msix-staging"
    if (Test-Path -LiteralPath $staging) {
        Remove-Item -LiteralPath $staging -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $staging "Assets") | Out-Null

    Copy-Item -LiteralPath $exePath -Destination (Join-Path $staging "muntin.exe")
    Get-ChildItem -LiteralPath (Join-Path $root "assets\store") -Filter "*.png" | ForEach-Object {
        Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $staging "Assets\$($_.Name)")
    }

    # Mutate AppxManifest.xml via XML DOM (prevents XML attribute injection)
    $manifestPath = Join-Path $staging "AppxManifest.xml"
    [xml]$doc = Get-Content -LiteralPath (Join-Path $root "packaging\msix\AppxManifest.xml") -Raw
    $doc.Package.Identity.SetAttribute("Name", $IdentityName)
    $doc.Package.Identity.SetAttribute("Version", $Version)
    $doc.Package.Identity.SetAttribute("Publisher", $Publisher)
    $doc.Package.Properties.PublisherDisplayName = $PublisherDisplayName
    $doc.Save($manifestPath)

    # Generate a single unified MRT resources.pri (remove <packaging> split config so scale-200/400 stay in one .msix)
    if (Test-Path -LiteralPath $makepri) {
        $priConfig = Join-Path $outRoot "priconfig.xml"
        $priOut = Join-Path $staging "resources.pri"
        & $makepri createconfig /cf $priConfig /dq en-US /o | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "makepri createconfig failed with exit code $LASTEXITCODE" }
        [xml]$priXml = Get-Content -LiteralPath $priConfig -Raw
        $pkgNode = $priXml.SelectSingleNode("//packaging")
        if ($pkgNode) {
            [void]$pkgNode.ParentNode.RemoveChild($pkgNode)
            $priXml.Save($priConfig)
        }
        & $makepri new /pr $staging /cf $priConfig /mn $manifestPath /of $priOut /o | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "makepri new failed with exit code $LASTEXITCODE" }
        Remove-Item -LiteralPath $priConfig -Force -ErrorAction SilentlyContinue
    }

    $msixOut = Join-Path $outRoot "Muntin-$Version-x64.msix"
    if (Test-Path -LiteralPath $msixOut) {
        Remove-Item -LiteralPath $msixOut -Force
    }

    & $makeappx pack /d $staging /p $msixOut /o
    if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed with exit code $LASTEXITCODE" }

    $msixHash = (Get-FileHash -LiteralPath $msixOut -Algorithm SHA256).Hash.ToLowerInvariant()
    $sumsPath = Join-Path $outRoot "SHA256SUMS.txt"
    "$msixHash  $(Split-Path -Leaf $msixOut)" | Set-Content -LiteralPath $sumsPath -Encoding ASCII

    Write-Host "Built Store MSIX: $msixOut"
    Write-Host "Generated checksums: $sumsPath"
} finally {
    $env:RUSTFLAGS = $prevRustFlags
    Pop-Location
}
