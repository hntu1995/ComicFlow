param(
    [string]$Version = "v1.0.0",
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
$DistDir = Join-Path $Root 'dist'
$StageDir = Join-Path $DistDir 'release-staging'
$ExeName = "ComicFlow-$Version-windows-x64.exe"
$ZipName = "ComicFlow-$Version-windows-x64.zip"

Push-Location $Root
try {
    if (-not $SkipTests) {
        Write-Host "[1/4] Running cargo test..." -ForegroundColor Cyan
        & cargo test
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
    }

    Write-Host "[2/4] Building release binary (LTO)..." -ForegroundColor Cyan
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

    $BuiltExe = Join-Path $Root 'target\release\comicflow.exe'
    if (-not (Test-Path $BuiltExe)) {
        throw "Release binary not found at $BuiltExe"
    }

    Write-Host "[3/4] Packaging standalone EXE and ZIP into dist/..." -ForegroundColor Cyan
    New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
    if (Test-Path $StageDir) {
        Remove-Item -Path $StageDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $StageDir -Force | Out-Null

    $DistExe = Join-Path $DistDir $ExeName
    $DistZip = Join-Path $DistDir $ZipName
    $SumsPath = Join-Path $DistDir 'SHA256SUMS.txt'

    Copy-Item -Path $BuiltExe -Destination $DistExe -Force
    Copy-Item -Path $BuiltExe -Destination (Join-Path $StageDir 'comicflow.exe') -Force
    Copy-Item -Path (Join-Path $Root 'README.md') -Destination (Join-Path $StageDir 'README.md') -Force
    if (Test-Path (Join-Path $Root 'LICENSE')) {
        Copy-Item -Path (Join-Path $Root 'LICENSE') -Destination (Join-Path $StageDir 'LICENSE') -Force
    }
    if (Test-Path (Join-Path $Root 'PRIVACY.md')) {
        Copy-Item -Path (Join-Path $Root 'PRIVACY.md') -Destination (Join-Path $StageDir 'PRIVACY.md') -Force
    }

    if (Test-Path $DistZip) {
        Remove-Item -Path $DistZip -Force
    }
    Compress-Archive -Path (Join-Path $StageDir '*') -DestinationPath $DistZip -CompressionLevel Optimal
    Remove-Item -Path $StageDir -Recurse -Force

    Write-Host "[4/4] Generating SHA256SUMS.txt..." -ForegroundColor Cyan
    $ExeHash = (Get-FileHash -Path $DistExe -Algorithm SHA256).Hash.ToLowerInvariant()
    $ZipHash = (Get-FileHash -Path $DistZip -Algorithm SHA256).Hash.ToLowerInvariant()
    @(
        "$ExeHash  $ExeName"
        "$ZipHash  $ZipName"
    ) | Set-Content -Path $SumsPath -Encoding UTF8

    Write-Host ""
    Write-Host "Release artifacts ready:" -ForegroundColor Green
    Write-Host "  - $DistExe"
    Write-Host "  - $DistZip"
    Write-Host "  - $SumsPath"
}
finally {
    Pop-Location
}
