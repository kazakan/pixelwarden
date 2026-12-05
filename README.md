# pixelwarden — a general-purpose Visual Regression Test system (VRT)

VRT tests programs **as black boxes**, including ones whose code you can't change (for example compiled SDL2/SDL3 binaries): it launches them, sends input, captures the screen, and compares the captures with approved baselines. It has a Rust core and CLI, a Windows adapter and a Linux (X11) adapter. A GUI (Tauri) is planned.

## Layout

```
crates/
  vrt-core/             core library: case model (YAML), comparison engine, screen stabilization,
                        adapter protocol (JSON-RPC over stdio), storage, runner, reports
  vrt-cli/              the `vrt` command
  vrt-adapter-windows/  Windows desktop/SDL black box: Windows.Graphics.Capture + SendInput
  vrt-adapter-x11/      Linux X11 (incl. Xvfb) black box: Composite capture + XTEST input
  vrt-adapter-mock/     fake target app (end-to-end tests)
fixtures/sdl/           deterministic SDL test app (SDL2/SDL3, dynamic/static linking)
examples/sdl-fixture/   example project that tests the fixture app
docs/case-format.md     format of vrt.yaml and case YAML files
docs/tc-status.md       status of the system test cases on Linux and Windows
CHANGELOG.md            release notes
```

Adapters run as separate processes (`vrt-adapter-<name>`) and talk to the core with JSON-RPC over stdin/stdout. The core survives a crashing target app or adapter, and adapters can be written in other languages (for example a web adapter in TypeScript + Playwright).

## Install (Windows)

Both ways install for the current user (no admin rights) to `%LOCALAPPDATA%\Programs\pixelwarden` and add its `bin` folder to the user PATH. They use the same folder and PATH entry, so either one can update or remove what the other installed. Open a new terminal afterwards to get `vrt` on PATH.

**PowerShell** (latest release):

```powershell
irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1 | iex
```

A specific version, or uninstall:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Version 0.1.2
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Uninstall
```

`install.ps1` also takes `-InstallDir`, `-NoPath` and `-ZipPath` (install from a downloaded zip).

**MSI**: download `pixelwarden-windows-v<version>.msi` from the [releases](../../releases) and run it, or `msiexec /i pixelwarden-windows-v<version>.msi /qn` for a silent install. Uninstall from Settings > Apps. The MSI isn't code-signed yet, so SmartScreen warns: choose "More info > Run anyway".

Either way the package also holds the example project and fixture app; see `START-HERE.txt` in the install folder.

## Quick start (Windows)

Install as above, or download `pixelwarden-windows-v<version>.zip` (or `pixelwarden-linux-x86_64-v<version>.tar.gz`) from the [releases](../../releases) and follow `START-HERE.txt`, or build from source:

```powershell
cargo build --release
# vrt.exe and vrt-adapter-windows.exe must be in the same folder (target\release).
vrt init my-tests
cd my-tests
# Point targets.app.path in vrt.yaml at the exe to test and edit cases\example.yaml.
vrt doctor          # checks adapter, target exe (SDL linking), screen lock, resolution/DPI
vrt run             # the first time every checkpoint is NEW (no baseline yet)
vrt approve         # accept the captures as baselines, then commit baselines/ with git
vrt run             # now compares: PASS / FAIL
vrt approve --failed  # accept failed checkpoints too when the change is intended
```

Exit codes: `0` all passed, `1` visual differences (FAIL or NEW), `2` run errors (app failed to start, script failed, screen locked, cancelled, ...).

## Commands

| Command | What it does |
|---|---|
| `vrt init [dir]` | create a project skeleton (`vrt.yaml`, `cases/`, `scripts/`, `.gitignore`, Git LFS attributes) |
| `vrt validate` | check all case YAML files without running anything |
| `vrt list [--tag t]` / `vrt list --runs` | list cases / past runs |
| `vrt run [case...] [--tag t] [--suite s] [--fail-fast] [--new-ok] [--json]` | run and compare; writes `report.html` and `junit.xml` |
| `vrt approve [--run id] [--case c] [--checkpoint n] [--failed]` | accept captured images as baselines |
| `vrt report [--run id]` | regenerate a report |
| `vrt doctor` | check the environment |
| `vrt inspect app.exe` | architecture, imported DLLs, and whether SDL2/SDL3 is linked dynamically or statically |
| `vrt compare a.png b.png [--mask x,y,w,h] [--out diff.png]` | compare two PNG files directly |
| `vrt schedule --time 22:00 [--run-args "--suite nightly"]` | register a nightly run with Windows Task Scheduler (`--remove`, `--dry-run`) |

## Where results go

```
baselines/<case>/<env>/<checkpoint>.png + .json   (kept in git, with approver, time and hash)
.vrt/runs/<run-id>/result.json, report.html, junit.xml, <case>/*.actual|expected|diff.png
```

`<env>` is the environment key (default `{os}-{screen}-{scale}`, e.g. `windows-1920x1080-150pct`): a different resolution or DPI scale is compared against its own baselines.

## Status

| Part | Status |
|---|---|
| Core, CLI, comparison engine, storage, reports, script/packet steps | unit and integration tests pass on Linux and Windows |
| Black-box flow (launch → stabilize → capture → compare → approve → detect regression) | verified with **real SDL2/SDL3 binaries** on Linux + Xvfb and on Windows 11 |
| 42 P0 system test cases | automated as Linux integration tests, all pass; Windows-specific parts verified on a Windows 11 PC. Details in [docs/tc-status.md](docs/tc-status.md) |
| Not verified yet | DPI 125/150 %, lock screen / sleep, real Task Scheduler registration, monitors at negative coordinates |

## Building

```bash
cargo build --release            # for the current OS
cargo test                       # unit + integration tests (mock adapter); on Linux also the P0 TC tests
cargo test --test linux_tc       # only the P0 TC tests (needs Xvfb, cmake, SDL2 dev package)
# Windows exe from Linux
rustup target add x86_64-pc-windows-gnu && sudo apt install mingw-w64
cargo build --release --target x86_64-pc-windows-gnu
```

The SDL fixture app is built separately, see [fixtures/sdl/README.md](fixtures/sdl/README.md).

## Versioning

VRT follows [Semantic Versioning](https://semver.org/). All crates share the workspace version in `Cargo.toml`; releases are tagged `vMAJOR.MINOR.PATCH` and described in [CHANGELOG.md](CHANGELOG.md). While the version is `0.x`, minor releases may change the case format or CLI.

## Roadmap

- GUI (Tauri): case editor, recorder, mask drawing, result review and bulk approval
- SDL advanced mode: proxy DLL for dynamically linked targets to capture right after Present, virtual clock
- UI Automation / image-template element targeting
- Web adapter (TypeScript + Playwright), Android (adb)
- SQLite index, server-side storage

## License

No license yet: the project is still being tested. Until a license is added, all rights are reserved.
