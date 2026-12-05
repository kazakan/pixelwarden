# Builds pixelwarden-windows-v<version>.msi from the package folder that
# scripts/package-windows.ps1 assembled (dist/pixelwarden-windows-v<version>).
# Needs the WiX Toolset v5 command-line tool:
#   dotnet tool install --global wix --version 5.0.2
param(
    [Parameter(Mandatory)] [string] $Version,
    [string] $OutDir = "dist"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$name = "pixelwarden-windows-v$Version"
$pkg = (Resolve-Path (Join-Path $OutDir $name)).Path
# MSI versions are numeric (major.minor.build); drop any pre-release suffix.
$msiVersion = ($Version -split '[-+]')[0]
$msi = Join-Path $OutDir "$name.msi"

wix build packaging/windows/pixelwarden.wxs -arch x64 `
    -d "Version=$msiVersion" -d "PackageDir=$pkg" -o $msi
if ($LASTEXITCODE -ne 0) { throw "wix build failed" }
Remove-Item -ErrorAction SilentlyContinue ($msi -replace '\.msi$', '.wixpdb')
Write-Host "created $msi"
