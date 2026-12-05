# Assembles the Windows release package pixelwarden-windows-v<version>.zip.
# Expects release binaries in -BinDir and the four fixture builds
# (build-win-sdl2, build-win-sdl2-static, build-win-sdl3, build-win-sdl3-static)
# under -FixtureDir. Used by .github/workflows/release.yml; also runs locally.
param(
    [Parameter(Mandatory)] [string] $Version,
    [string] $BinDir = "target/release",
    [string] $FixtureDir = "fixtures/sdl",
    [string] $OutDir = "dist"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$name = "pixelwarden-windows-v$Version"
$pkg = Join-Path $OutDir $name
if (Test-Path $pkg) { Remove-Item -Recurse -Force $pkg }
New-Item -ItemType Directory -Force "$pkg/bin" | Out-Null

foreach ($exe in "vrt.exe", "pixelwarden-gui.exe", "vrt-adapter-windows.exe", "vrt-adapter-mock.exe") {
    Copy-Item (Join-Path $BinDir $exe) "$pkg/bin/"
}

$fixtures = @{
    "build-win-sdl2"        = @("vrt_fixture_sdl2.exe", "SDL2.dll")
    "build-win-sdl2-static" = @("vrt_fixture_sdl2.exe")
    "build-win-sdl3"        = @("vrt_fixture_sdl3.exe", "SDL3.dll")
    "build-win-sdl3-static" = @("vrt_fixture_sdl3.exe")
}
foreach ($dir in $fixtures.Keys) {
    $dest = "$pkg/fixtures/sdl/$dir"
    New-Item -ItemType Directory -Force $dest | Out-Null
    foreach ($f in $fixtures[$dir]) { Copy-Item (Join-Path $FixtureDir "$dir/$f") $dest }
}

New-Item -ItemType Directory -Force "$pkg/examples" | Out-Null
Copy-Item -Recurse examples/sdl-fixture "$pkg/examples/"
Get-ChildItem -Recurse -Force -Directory "$pkg/examples" -Filter .vrt | Remove-Item -Recurse -Force

Copy-Item README.md, CHANGELOG.md, docs/case-format.md, docs/tc-status.md $pkg
(Get-Content -Raw packaging/windows/START-HERE.txt).Replace("{VERSION}", $Version) |
    Set-Content -NoNewline -Encoding utf8 "$pkg/START-HERE.txt"

$zip = Join-Path $OutDir "$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $pkg -DestinationPath $zip
Write-Host "created $zip"
