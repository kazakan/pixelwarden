# pixelwarden — a general-purpose Visual Regression Test system (VRT)

VRT tests programs **as black boxes**, including ones whose code you can't change (for example compiled SDL2/SDL3 binaries): it launches them, sends input, captures the screen, and compares the captures with approved baselines. It has a Rust core, a CLI (`vrt`), a desktop app (`pixelwarden-gui`, Tauri) for managing test cases and reviewing diffs, a Windows adapter and a Linux (X11) adapter.

## Layout

```
crates/
  vrt-core/             core library: case model (YAML), comparison engine, screen stabilization,
                        adapter protocol (JSON-RPC over stdio), storage, runner, reports
  vrt-cli/              the `vrt` command
  vrt-gui/              the desktop app `pixelwarden-gui` (Tauri; plain HTML/JS UI in ui/, no build step)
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

Both ways install for the current user (no admin rights) to `%LOCALAPPDATA%\Programs\pixelwarden`, add its `bin` folder to the user PATH and add a **pixelwarden** Start menu entry for the desktop app. They use the same folder, PATH entry and shortcut, so either one can update or remove what the other installed. Open a new terminal afterwards to get `vrt` on PATH.

**PowerShell** (latest release):

```powershell
irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1 | iex
```

A specific version, or uninstall:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Version 0.1.2
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/kazakan/pixelwarden/main/install.ps1))) -Uninstall
```

`install.ps1` also takes `-InstallDir`, `-NoPath`, `-NoShortcut` and `-ZipPath` (install from a downloaded zip).

**MSI**: download `pixelwarden-windows-v<version>.msi` from the [releases](../../releases) and run it, or `msiexec /i pixelwarden-windows-v<version>.msi /qn` for a silent install. Uninstall from Settings > Apps. The MSI isn't code-signed yet, so SmartScreen warns: choose "More info > Run anyway".

Either way the package also holds the example project and fixture app; see `START-HERE.txt` in the install folder.

## Quick start (Windows)

Install as above, or download `pixelwarden-windows-v<version>.zip` (or `pixelwarden-linux-x86_64-v<version>.tar.gz`) from the [releases](../../releases) and follow `START-HERE.txt`, or build from source:

```powershell
cargo build --release
# vrt.exe, pixelwarden-gui.exe and vrt-adapter-windows.exe must be in the same folder (target\release).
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

## Desktop app

`pixelwarden-gui` (Start menu: **pixelwarden**, or `vrt gui` inside a project) works on the same project folder as the CLI and calls the same core code:

- **New case wizard**: start from "record a flow", "capture the first screen", a copy of another case, or an empty case. Pick the program to test with a file dialog: the wizard adds the target to `vrt.yaml` (keeping its comments) or fixes the example path that `vrt init` leaves there. After **New project…** the wizard opens by itself.
- **Step editor and recorder** (**Edit steps** on a case): the app under test runs live next to the step list.
  - With **Record** on, clicks, double clicks, drags, the wheel and typing on the live view (IME text included) are sent to the app and added as steps after the selected one.
  - **Record in app window** (Windows adapter) records what you do in the real app window instead, with low-level hooks; input the app sends itself (replays) is not recorded.
  - **Capture** adds a checkpoint; **Capture region** lets you drag the region first. Masks, click points and drag ends are picked on the screenshot, and the selected step is drawn over the live view.
  - The step palette adds any step, and steps can be reordered, duplicated, deleted or edited as JSON. **Run step** (F10, or double-click) and **Run to here** run steps against the live app; **Make from live view** saves a `click_image` template from a dragged region.
  - **Save** (Ctrl+S) rewrites only the `steps:` part of the case file, one step per line, so comments above it stay.
- **Cases**: list with search and filters (group, tag, status, priority, latest result), sort, multi-select; create from a template, duplicate, rename (baselines and suites follow), move between groups (drag onto a group), add/remove tags, set status, delete. A details form edits title, description, tags, target, status, priority, owner and free metadata; a YAML editor with live validation edits the whole case and keeps comments. Each case shows its run history.
- **Suites**: create and edit suites in `suites/<name>.yaml` by tags and by picking cases, with a preview of what a run will include; suites in `vrt.yaml` are shown read-only.
- **Runs**: start a run of cases, a suite or everything and follow its progress live; browse past runs; **diff review** per checkpoint with side-by-side, swipe, onion skin, blink, diff-only, actual and expected views, fit or 1:1 zoom, metrics against the threshold, and the step log. Keys: ←/→ (or k/j) previous/next checkpoint, 1-7 view modes, f zoom.
- Approving baselines is not in the app yet: it shows the `vrt approve` command for the checkpoint you are looking at.

On Windows the app needs the WebView2 runtime, which Windows 10/11 already have. On Linux it needs WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`).

## Test-case management

Cases are YAML files under `cases/`; the folders under `cases/` are **groups** (`cases/login/ok.yaml` is in group `login`). Besides `title` and `tags`, a case can carry `description`, `priority` (p0-p3), `status` (`active`, `draft`, `disabled`), `owner` and free `meta` fields. Draft and disabled cases are left out of `vrt run` with no case ids, `--tag` and `--suite`, but still run when named by id. Suites can live in `vrt.yaml` or in `suites/<name>.yaml` (where `vrt suite` and the app write them). Every run records what was selected, so the history shows which suite or tags it ran. Project variables (`vars:` in `vrt.yaml`, or `vars.yaml`) are shared by all cases and targets as `${name}`; a case's own `vars` override them, and `vrt run --var` overrides both for one run. `vrt run -j N` runs N cases at the same time, each worker with its own copy of the target and its own `${instance}` values (for example a serial port per copy); on Windows the workers take turns for input. See [docs/case-format.md](docs/case-format.md) and its [parallel runs](docs/case-format.md#parallel-runs) section.

```powershell
vrt list --group login --status active --last fail      # filters: --tag --group --priority --status --last --search, --json
vrt case new login-ok --group login --tag smoke --priority p1
vrt case set login-ok --status active --owner qa --meta requirement=REQ-12
vrt case tag login-ok logout --add regression --remove wip
vrt case mv login-ok --to auth/login
vrt case rename login-ok login-success                   # moves baselines, updates suites/*.yaml
vrt case history login-success
vrt case new checkout --template launch                  # templates: capture (default), launch, empty
vrt case record checkout                                 # launch the app, record what you do in its window (Windows)
vrt suite new smoke --tag smoke --case login-success --description "quick checks"
vrt var set server 127.0.0.1:47001                       # project variable in vars.yaml, used as ${server}
vrt run --suite nightly --var server=10.0.0.5:47001      # override it for one run
vrt run --suite nightly -j 3                             # 3 cases at a time (parallel.instances gives each its own values)
vrt runs prune --keep 50
```

## Commands

| Command | What it does |
|---|---|
| `vrt init [dir]` | create a project skeleton (`vrt.yaml`, `cases/`, `scripts/`, `.gitignore`, Git LFS attributes) |
| `vrt validate` | check all case YAML files and the project variables without running anything |
| `vrt list [--tag t] [--group g] [--status s] [--priority p] [--last v] [-s text] [--json]` | list cases with filters (`--runs`: past runs) |
| `vrt case show\|new\|set\|tag\|mv\|rename\|cp\|rm\|history\|path\|groups\|tags` | manage cases (see above) |
| `vrt case record <id> [--after N]` | launch the target and record clicks, drags, wheel and keys in its window as steps; `c [name]` + Enter adds a checkpoint, Enter stops (Windows adapter) |
| `vrt suite list\|show\|new\|add\|remove\|describe\|rm` | manage suites in `suites/` |
| `vrt var list\|set\|rm` | project variables in `vars.yaml` (`list` also shows those in `vrt.yaml`) |
| `vrt runs [list\|rm\|prune --keep N]` | run history |
| `vrt gui` | open the desktop app on this project |
| `vrt run [case...] [--tag t] [--suite s] [--var NAME=VALUE] [-j N] [--fail-fast] [--new-ok] [--json]` | run and compare (`-j`: N cases at a time); writes `report.html` and `junit.xml` |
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
.vrt/runs/<run-id>/instances/<n>/                 (${instance_dir}: one folder per worker)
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
cargo build --release            # for the current OS (Linux needs libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libxdo-dev for the app)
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

- Desktop app: approval; recording in the app window on Linux (X11)
- SDL advanced mode: proxy DLL for dynamically linked targets to capture right after Present, virtual clock
- UI Automation / image-template element targeting
- Web adapter (TypeScript + Playwright), Android (adb)
- Parallel runs: a workers setting in the desktop app; truly simultaneous input on Windows (one Hyper-V VM or user session per worker); an input lock for workers sharing one X display
- SQLite index, server-side storage

## License

No license yet: the project is still being tested. Until a license is added, all rights are reserved.
