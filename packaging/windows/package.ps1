# Builds the Windows portable zip and NSIS installer.
#
# Usage:
#   pwsh packaging/windows/package.ps1
#   pwsh packaging/windows/package.ps1 -Version 0.1.0 -SkipBuild
param(
    [string]$Version = "",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
Set-Location $root

if (-not $Version) {
    $toml = Get-Content "Cargo.toml" -Raw
    if ($toml -match '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not read the workspace version from Cargo.toml"
    }
}

if (-not $SkipBuild) {
    cargo build --release --locked -p nimbus --bin nimbus --bin nimbus-preview
    if ($LASTEXITCODE -ne 0) {
        exit $LASTEXITCODE
    }
}

foreach ($exe in @("target\release\nimbus.exe", "target\release\nimbus-preview.exe")) {
    if (-not (Test-Path $exe)) {
        throw "Missing $exe. Build the release binaries first."
    }
}
if (-not (Test-Path "assets\Nimbus.ico")) {
    throw "Missing assets\Nimbus.ico. Run python3 packaging/make-icons.py first."
}

$packageDir = Join-Path $root "package"
New-Item -ItemType Directory -Path $packageDir -Force | Out-Null

# Use absolute paths: makensis changes its working directory to the script folder.
$stage = Join-Path $packageDir "Nimbus-$Version-windows-x64"
if (Test-Path $stage) {
    Remove-Item -Recurse -Force $stage
}
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item "target\release\nimbus.exe" (Join-Path $stage "nimbus.exe")
Copy-Item "target\release\nimbus-preview.exe" (Join-Path $stage "nimbus-preview.exe")

$zip = Join-Path $packageDir "Nimbus-$Version-windows-x64.zip"
if (Test-Path $zip) {
    Remove-Item -Force $zip
}
Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zip
Write-Host "Built $zip"

$makensis = "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
if (-not (Test-Path $makensis)) {
    $command = Get-Command makensis -ErrorAction SilentlyContinue
    if ($command) {
        $makensis = $command.Source
    } else {
        throw "makensis (NSIS) was not found. Install NSIS or run on windows-latest."
    }
}

$setup = Join-Path $packageDir "Nimbus-$Version-windows-x64-setup.exe"
if (Test-Path $setup) {
    Remove-Item -Force $setup
}
$icon = Join-Path $root "assets\Nimbus.ico"
$script = Join-Path $root "packaging\windows\nimbus.nsi"

& $makensis `
    "/DVERSION=$Version" `
    "/DSOURCE_DIR=$stage" `
    "/DOUTPUT_FILE=$setup" `
    "/DICON_FILE=$icon" `
    "$script"
if ($LASTEXITCODE -ne 0) {
    throw "NSIS failed with exit code $LASTEXITCODE"
}
Write-Host "Built $setup"
