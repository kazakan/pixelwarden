<#
.SYNOPSIS
  Installs pixelwarden (the `vrt` CLI, the desktop app and adapters) for the current user.

.DESCRIPTION
  Downloads the Windows package from the GitHub releases, extracts it to
  %LOCALAPPDATA%\Programs\pixelwarden, adds its bin folder to the user PATH
  and a "pixelwarden" Start menu entry for the desktop app. No admin rights
  needed. This is the same place, PATH entry and shortcut the MSI uses, so the
  two can replace each other.

  Latest release:
    irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1 | iex

  A specific version, or uninstall:
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Version 0.1.2
    & ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Uninstall

.PARAMETER Version
  Release to install, e.g. 0.1.2. Default: the latest release.
.PARAMETER InstallDir
  Where to install. Default: %LOCALAPPDATA%\Programs\pixelwarden.
.PARAMETER ZipPath
  Install from a package zip on disk instead of downloading one.
.PARAMETER NoPath
  Don't change the user PATH.
.PARAMETER NoShortcut
  Don't create the Start menu entry.
.PARAMETER Uninstall
  Remove the installed files, the PATH entry and the Start menu entry.
#>
param(
    [string] $Version,
    [string] $InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\pixelwarden"),
    [string] $ZipPath,
    [switch] $NoPath,
    [switch] $NoShortcut,
    [switch] $Uninstall
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"   # Invoke-WebRequest is much faster without the progress bar
# Windows PowerShell 5.1 may default to TLS 1.0, which GitHub refuses.
[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
$repo = "kazakan/pixelwarden"
$InstallDir = [IO.Path]::GetFullPath($InstallDir)
# The MSI writes the PATH entry with a trailing backslash; use the same text so
# the entry is never added twice.
$binDir = (Join-Path $InstallDir "bin") + "\"

$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "pixelwarden.lnk"

function Get-UserPath { [Environment]::GetEnvironmentVariable("Path", "User") }
function Set-UserPath([string] $value) { [Environment]::SetEnvironmentVariable("Path", $value, "User") }
function Test-SameDir([string] $a, [string] $b) { $a.TrimEnd('\') -ieq $b.TrimEnd('\') }

function Remove-FromUserPath {
    $parts = @((Get-UserPath) -split ';' | Where-Object { $_ -and -not (Test-SameDir $_ $binDir) })
    Set-UserPath ($parts -join ';')
}

if ($Uninstall) {
    if (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) }) {
        throw "pixelwarden is running from $InstallDir; stop it first"
    }
    # The MSI's UpgradeCode (packaging/windows/pixelwarden.wxs).
    $installer = New-Object -ComObject WindowsInstaller.Installer
    foreach ($product in @($installer.RelatedProducts("{6F0C1A7E-3B52-4C1D-9E7A-2D8B5F41C9A3}"))) {
        Write-Host "Removing the MSI installation $product"
        $p = Start-Process msiexec.exe -ArgumentList "/x", $product, "/qn" -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "msiexec /x failed with exit code $($p.ExitCode)" }
    }
    if (Test-Path $InstallDir) { Remove-Item -Recurse -Force $InstallDir }
    if (-not $NoPath) { Remove-FromUserPath }
    if (Test-Path $shortcut) { Remove-Item -Force $shortcut }
    Write-Host "pixelwarden removed from $InstallDir"
    return
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("pixelwarden-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory $tmp | Out-Null
try {
    if (-not $ZipPath) {
        $api = if ($Version) { "https://api.github.com/repos/$repo/releases/tags/v$($Version.TrimStart('v'))" }
               else { "https://api.github.com/repos/$repo/releases/latest" }
        $release = Invoke-RestMethod -UseBasicParsing -Uri $api -Headers @{ "User-Agent" = "pixelwarden-install" }
        $asset = $release.assets | Where-Object { $_.name -like "pixelwarden-windows-v*.zip" } | Select-Object -First 1
        if (-not $asset) { throw "release $($release.tag_name) has no Windows zip" }
        Write-Host "Downloading $($asset.name)"
        $ZipPath = Join-Path $tmp $asset.name
        Invoke-WebRequest -UseBasicParsing -Uri $asset.browser_download_url -OutFile $ZipPath -Headers @{ "User-Agent" = "pixelwarden-install" }
    }
    Expand-Archive -LiteralPath $ZipPath -DestinationPath (Join-Path $tmp "x")
    $pkg = Get-ChildItem (Join-Path $tmp "x") -Directory | Select-Object -First 1
    if (-not $pkg -or -not (Test-Path (Join-Path $pkg.FullName "bin\vrt.exe"))) { throw "$ZipPath is not a pixelwarden Windows package" }

    if (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($InstallDir, [StringComparison]::OrdinalIgnoreCase) }) {
        throw "pixelwarden is running from $InstallDir; stop it first"
    }
    # Replace the whole folder so files dropped in a newer version don't linger.
    if (Test-Path $InstallDir) { Remove-Item -Recurse -Force $InstallDir }
    New-Item -ItemType Directory -Force (Split-Path -Parent $InstallDir) | Out-Null
    Move-Item $pkg.FullName $InstallDir

    if (-not $NoPath) {
        $path = Get-UserPath
        if (-not (@($path -split ';') | Where-Object { $_ -and (Test-SameDir $_ $binDir) })) {
            Set-UserPath ((@($path -split ';' | Where-Object { $_ }) + $binDir) -join ';')
        }
        if (-not (@($env:Path -split ';') | Where-Object { $_ -and (Test-SameDir $_ $binDir) })) { $env:Path += ";$binDir" }
    }
    $gui = Join-Path $InstallDir "bin\pixelwarden-gui.exe"
    if (-not $NoShortcut -and (Test-Path $gui)) {
        $lnk = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
        $lnk.TargetPath = $gui
        $lnk.WorkingDirectory = Join-Path $InstallDir "bin"
        $lnk.Description = "pixelwarden: test cases, runs and diff review"
        $lnk.Save()
    }
    $installed = & (Join-Path $InstallDir "bin\vrt.exe") --version
    Write-Host "Installed $installed to $InstallDir"
    if (-not $NoPath) { Write-Host "Open a new terminal to use 'vrt' (this one already has it on PATH)." }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp
}
