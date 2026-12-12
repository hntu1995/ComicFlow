param(
    [switch]$SelfSign,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
$DistDir = Join-Path $Root 'dist'
$StagingDir = Join-Path $DistDir 'msix-staging'
$MsixOut = Join-Path $DistDir 'ComicFlow_1.1.0.0_x64.msix'

function Find-WindowsSdkTool([string]$ToolName) {
    $kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (-not (Test-Path $kitsRoot)) {
        throw "Windows 10/11 SDK not found under $kitsRoot"
    }
    $found = Get-ChildItem -Path $kitsRoot -Directory |
        Sort-Object Name -Descending |
        ForEach-Object { Join-Path $_.FullName "x64\$ToolName" } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
    if (-not $found) {
        throw "Could not locate $ToolName in $kitsRoot"
    }
    return $found
}

Push-Location $Root
try {
    if (-not $SkipBuild) {
        Write-Host "[1/3] Building ComicFlow release binary..." -ForegroundColor Cyan
        & cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "Cargo release build failed" }
    }

    $ExePath = Join-Path $Root 'target\release\comicflow.exe'
    if (-not (Test-Path $ExePath)) {
        throw "Release binary not found at $ExePath"
    }

    Write-Host "[2/3] Staging MSIX contents..." -ForegroundColor Cyan
    if (Test-Path $StagingDir) {
        Remove-Item -Path $StagingDir -Recurse -Force
    }
    New-Item -ItemType Directory -Path $StagingDir -Force | Out-Null
    Copy-Item -Path $ExePath -Destination (Join-Path $StagingDir 'comicflow.exe')
    Copy-Item -Path (Join-Path $Root 'msix\AppxManifest.xml') -Destination (Join-Path $StagingDir 'AppxManifest.xml')
    Copy-Item -Path (Join-Path $Root 'msix\Assets') -Destination (Join-Path $StagingDir 'Assets') -Recurse

    Write-Host "[3/3] Packing MSIX with makeappx.exe..." -ForegroundColor Cyan
    $MakeAppx = Find-WindowsSdkTool 'makeappx.exe'
    if (Test-Path $MsixOut) {
        Remove-Item -Path $MsixOut -Force
    }
    & $MakeAppx pack /d $StagingDir /p $MsixOut /o
    if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed" }

    if ($SelfSign) {
        Write-Host "[Bonus] Self-signing MSIX for local sideload testing..." -ForegroundColor Yellow
        $SignTool = Find-WindowsSdkTool 'signtool.exe'
        $CertSubject = 'CN=D253D1A8-135B-45EA-BF00-97D5AEB86634'
        $Cert = Get-ChildItem Cert:\CurrentUser\My |
            Where-Object { $_.Subject -eq $CertSubject } |
            Select-Object -First 1
        if (-not $Cert) {
            $Cert = New-SelfSignedCertificate `
                -Type Custom `
                -Subject $CertSubject `
                -KeyUsage DigitalSignature `
                -FriendlyName 'ComicFlow Local Dev Cert' `
                -CertStoreLocation 'Cert:\CurrentUser\My' `
                -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
        }
        $PfxPath = Join-Path $DistDir 'comicflow-dev.pfx'
        $Pwd = ConvertTo-SecureString -String 'comicflow-dev' -Force -AsPlainText
        Export-PfxCertificate -Cert $Cert -FilePath $PfxPath -Password $Pwd | Out-Null
        & $SignTool sign /fd SHA256 /f $PfxPath /p 'comicflow-dev' $MsixOut
        if ($LASTEXITCODE -ne 0) { throw "signtool failed" }
        Write-Host "Signed MSIX with self-signed cert ($CertSubject)." -ForegroundColor Green
    }

    Write-Host "SUCCESS: Created MSIX package at $MsixOut" -ForegroundColor Green
}
finally {
    Pop-Location
}
