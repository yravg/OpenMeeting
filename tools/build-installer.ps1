#Requires -Version 5.1
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$AppDir = Split-Path -Parent $PSScriptRoot
$CargoToml = Join-Path $AppDir "Cargo.toml"
$NsiScript = Join-Path $AppDir "installer\OpenMeeting.nsi"
$ProductName = "OpenMeeting"

$Makensis = Get-Command makensis -ErrorAction SilentlyContinue
if (-not $Makensis) {
    Write-Error "makensis (NSIS) was not found on PATH. Install NSIS first (e.g. 'choco install nsis -y' or 'winget install NSIS.NSIS') and retry."
    exit 1
}

$VersionMatch = Select-String -Path $CargoToml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1
if (-not $VersionMatch) {
    Write-Error "Could not read version from $CargoToml"
    exit 1
}
$ProductVersion = $VersionMatch.Matches[0].Groups[1].Value

Push-Location $AppDir
try {
    Write-Host "Building release binary for $ProductName $ProductVersion..."
    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }

    $SourceExe = Join-Path $AppDir "target\release\openmeeting.exe"
    if (-not (Test-Path $SourceExe)) {
        throw "Expected release executable not found at $SourceExe"
    }

    $DistDir = Join-Path $AppDir "dist"
    New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
    $OutputFile = Join-Path $DistDir "OpenMeeting-Setup-$ProductVersion.exe"

    Write-Host "Building Windows NSIS installer via makensis..."
    & $Makensis.Source `
        "/DPRODUCT_NAME=$ProductName" `
        "/DPRODUCT_VERSION=$ProductVersion" `
        "/DSOURCE_EXE=$SourceExe" `
        "/DOUTPUT_FILE=$OutputFile" `
        $NsiScript
    if ($LASTEXITCODE -ne 0) {
        throw "makensis failed with exit code $LASTEXITCODE"
    }

    if (-not (Test-Path $OutputFile)) {
        throw "NSIS reported success but installer was not created at $OutputFile"
    }

    $FileInfo = Get-Item $OutputFile
    $Hash = (Get-FileHash -Path $OutputFile -Algorithm SHA256).Hash.ToLower()
    Write-Host "Created Windows Setup: $($FileInfo.FullName) ($($FileInfo.Length) bytes, sha256: $Hash)"
} finally {
    Pop-Location
}
