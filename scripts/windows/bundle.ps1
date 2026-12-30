# Build and package SplitGrid Lite for Windows (x64 portable zip + installer staging directory).
# Usage: pwsh -File scripts/windows/bundle.ps1 [-Channel stable|nightly] [-Version <semver>] [-SkipBuild]
param(
    [ValidateSet('stable', 'nightly')]
    [string]$Channel = 'stable',
    [string]$Version = '',
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
Push-Location $Root
try {
    $CargoToml = Get-Content (Join-Path $Root 'Cargo.toml') -Raw
    if ($CargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $CargoVersion = $Matches[1]
    } else {
        $CargoVersion = '0.0.0'
    }
    if ([string]::IsNullOrWhiteSpace($Version)) {
        $Version = if ($Channel -eq 'nightly') { "$CargoVersion-nightly" } else { $CargoVersion }
    } else {
        $Version = $Version -replace '^v', ''
    }

    if (-not $SkipBuild) {
        Write-Host "Building release binaries (channel=$Channel version=$Version)..." -ForegroundColor Cyan
        $env:SPLITGRID_BUILD_VERSION = $Version
        $BuildArgs = @('build', '--release', '--bin', 'splitgrid')
        if ($Channel -eq 'nightly') {
            $BuildArgs += @('--features', 'nightly')
        }
        & cargo @BuildArgs
        if ($LASTEXITCODE -ne 0) { throw "cargo build splitgrid failed with exit code $LASTEXITCODE" }
        cargo build --release -p sg-ptyd --bin splitgrid-ptyd
        if ($LASTEXITCODE -ne 0) { throw "cargo build splitgrid-ptyd failed with exit code $LASTEXITCODE" }
    }

    $ReleaseDir = Join-Path $Root 'target\release'
    $StageDir = Join-Path $ReleaseDir "SplitGrid-Lite-$Version-windows-x64"
    $ZipPath = "$StageDir.zip"

    if (Test-Path $StageDir) { Remove-Item -Recurse -Force $StageDir }
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    New-Item -ItemType Directory -Path $StageDir | Out-Null

    # Core binaries
    Copy-Item (Join-Path $ReleaseDir 'splitgrid.exe') (Join-Path $StageDir 'SplitGrid Lite.exe')
    Copy-Item (Join-Path $ReleaseDir 'splitgrid-ptyd.exe') (Join-Path $StageDir 'splitgrid-ptyd.exe')

    # Stage WebView2Loader.dll if produced by webview2-com-sys build script
    $Loader = Get-ChildItem -Path (Join-Path $ReleaseDir 'build') -Filter 'WebView2Loader.dll' -Recurse -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match 'x64' } |
        Select-Object -First 1
    if ($Loader) {
        Copy-Item $Loader.FullName (Join-Path $StageDir 'WebView2Loader.dll')
    }

    # Resources: Windows helper shims, agent skills, and notification sounds
    $ResStage = Join-Path $StageDir 'resources'
    New-Item -ItemType Directory -Path (Join-Path $ResStage 'helpers\windows') -Force | Out-Null
    Copy-Item (Join-Path $Root 'resources\helpers\windows\*') (Join-Path $ResStage 'helpers\windows') -Recurse -Force
    Copy-Item (Join-Path $Root 'resources\skills') (Join-Path $ResStage 'skills') -Recurse -Force
    Copy-Item (Join-Path $Root 'resources\sounds') (Join-Path $ResStage 'sounds') -Recurse -Force
    Copy-Item (Join-Path $Root 'LICENSE') (Join-Path $StageDir 'LICENSE')

    Write-Host "Creating portable archive: $ZipPath" -ForegroundColor Cyan
    Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    Write-Host "Done: $ZipPath" -ForegroundColor Green
} finally {
    Pop-Location
}
