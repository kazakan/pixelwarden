# Checks the two Windows install methods against the packages in dist/:
# install.ps1 (from the zip) and the MSI install to the same folder with the
# same user PATH entry, replace each other, and uninstall cleanly.
# Changes the current user's PATH and %LOCALAPPDATA%\Programs\pixelwarden,
# so it is meant for CI runners.
param([Parameter(Mandatory)] [string] $Version)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$zip = (Resolve-Path "$root/dist/pixelwarden-windows-v$Version.zip").Path
$msi = (Resolve-Path "$root/dist/pixelwarden-windows-v$Version.msi").Path
$dir = Join-Path $env:LOCALAPPDATA "Programs\pixelwarden"
$vrt = Join-Path $dir "bin\vrt.exe"
$lnk = Join-Path ([Environment]::GetFolderPath("Programs")) "pixelwarden.lnk"

function Get-PathEntries { @([Environment]::GetEnvironmentVariable("Path", "User") -split ';' | Where-Object { $_.TrimEnd('\') -ieq "$dir\bin" }) }
function Assert([bool] $ok, [string] $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }
function Invoke-Msi([string[]] $msiArgs) {
    $p = Start-Process msiexec.exe -ArgumentList $msiArgs -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "msiexec $msiArgs failed with exit code $($p.ExitCode)" }
}
function Get-MsiProducts { @((New-Object -ComObject WindowsInstaller.Installer).RelatedProducts("{6F0C1A7E-3B52-4C1D-9E7A-2D8B5F41C9A3}")) }

# 1. install.ps1 from the zip built here.
$script = Get-Content -Raw "$root/install.ps1"
& ([scriptblock]::Create($script)) -ZipPath $zip
Assert ((& $vrt --version) -eq "vrt $Version") "install.ps1 installed vrt $Version"
Assert ((Get-PathEntries).Count -eq 1) "install.ps1 added one PATH entry"
Assert (Test-Path "$dir\fixtures\sdl\build-win-sdl2\SDL2.dll") "package files present"
Assert (Test-Path "$dir\bin\pixelwarden-gui.exe") "desktop app present"
Assert (Test-Path $lnk) "install.ps1 created the Start menu entry"

# 2. MSI over it: same folder, still one PATH entry.
Invoke-Msi @("/i", $msi, "/qn", "/l*v", "$env:RUNNER_TEMP\msi-install.log")
Assert ((& $vrt --version) -eq "vrt $Version") "MSI installed vrt $Version in the same folder"
Assert ((Get-PathEntries).Count -eq 1) "still one PATH entry after the MSI"
Assert ((Get-MsiProducts).Count -eq 1) "MSI registered"
Assert (Test-Path $lnk) "Start menu entry after the MSI"

# 3. MSI uninstall removes files and PATH entry.
Invoke-Msi @("/x", $msi, "/qn", "/l*v", "$env:RUNNER_TEMP\msi-uninstall.log")
Assert (-not (Test-Path $vrt)) "MSI uninstall removed vrt.exe"
Assert ((Get-PathEntries).Count -eq 0) "MSI uninstall removed the PATH entry"
Assert (-not (Test-Path $lnk)) "MSI uninstall removed the Start menu entry"

# 4. MSI alone, then install.ps1 -Uninstall removes the MSI too.
Invoke-Msi @("/i", $msi, "/qn")
Assert (Test-Path $vrt) "MSI installed again"
& ([scriptblock]::Create($script)) -Uninstall
Assert ((Get-MsiProducts).Count -eq 0) "install.ps1 -Uninstall removed the MSI installation"
Assert (-not (Test-Path $dir)) "install folder gone"
Assert ((Get-PathEntries).Count -eq 0) "PATH entry gone"
Assert (-not (Test-Path $lnk)) "Start menu entry gone"

# 5. The README one-liner (irm | iex) installs the latest published release.
# Run it in a fresh scope, as at a prompt (this script's own $Version would clash).
& { param($s) Invoke-Expression $s } $script
Assert (Test-Path $vrt) "iex one-liner installed the latest release ($(& $vrt --version))"
Assert ((Get-PathEntries).Count -eq 1) "iex one-liner added one PATH entry"
& ([scriptblock]::Create($script)) -Uninstall
Assert (-not (Test-Path $dir)) "removed again"
Write-Host "all install checks passed"