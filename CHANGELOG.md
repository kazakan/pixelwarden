# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.5.0] - 2026-12-13

Parallel runs.

### Added
- `vrt run -j N` / `--workers N` and `parallel.workers` in `vrt.yaml`: run N cases at the same
  time. Each worker has its own adapter and its own copy of the target and takes the next case
  that has not started. Results are merged into one run in selection order; `result.json` and
  the report record the number of workers and the worker of each case. `--fail-fast` stops
  handing out cases; running ones finish.
- Per-worker variables: built-ins `${instance}` (1..N), `${instances}` and `${instance_dir}`
  (an empty folder per worker in the run folder), and `parallel.instances` in `vrt.yaml`, one
  map of values per worker (e.g. the serial port and folder its copy should use). They work in
  steps and target fields, and scripts get them as `VRT_INSTANCE`, ... A target can start the
  program through an isolating wrapper or launch script with the worker's values.
- Windows adapter: input steps of all adapters on the desktop take turns through a
  machine-wide lock (focus, send, `input_delay_ms`), and a launch holds it until its window is
  found. Adapters claim the window they drive, so copies of the same program with the same
  title don't take each other's windows. Waits, scripts, WGC screenshots and comparisons run
  in parallel. Target options `input_lock` (default true) and `focus_capture` (take the lock
  and focus the window for screenshots too).
- Linux: `parallel.xvfb: true` starts a private Xvfb display per worker (`xvfb_screen`,
  default `1920x1080x24`).
- Run events: `run_started.workers`, `case_started.instance`, `case_finished.instance`. The CLI
  and the desktop app prefix the lines of parallel runs with `[n]`.

### Changed
- `instance`, `instances` and `instance_dir` are now built-in variable names; a project or
  case variable with one of these names must be renamed.
- `ProcessAdapterFactory` (library) is a struct with an `env` field; use
  `ProcessAdapterFactory::default()`.

### Fixed
- `${project_dir}`, `${artifact_dir}` (and the new `${instance_dir}`) are absolute paths even
  when the project is given as a relative path (`vrt -C proj`); programs started in another
  folder got paths they could not resolve.

## [0.4.0] - 2026-12-10

Easier test-case authoring.

### Added
- Step editor and recorder in the desktop app (**Edit steps** on a case). The target runs
  live next to the step list.
  - With **Record** on, clicks, double clicks, drags, wheel and typing on the live view
    (including IME text) go to the app and become steps.
  - **Record in app window** records your input in the real window (Windows adapter; input
    sent by software, like replays, is skipped).
  - **Capture** and **Capture region** add checkpoints. Regions, masks, click points and drag
    ends are picked on the screenshot; the selected step is drawn over the live view.
  - Step palette, reorder, duplicate, delete, edit as JSON, **Run step**, **Run to here**, and
    **Make from live view** for `click_image` templates.
  - Saving rewrites only the `steps:` part of the case file, so comments elsewhere stay.
- New-case wizard in the desktop app: record a flow, capture the first screen, copy a case or
  start empty; pick the program with a file dialog and the wizard adds (or fixes) the target in
  `vrt.yaml` without touching the rest of the file. It also opens after **New project…**.
- `vrt case record <id>`: launch the target and record what you do in its window as steps
  (`c [name]` + Enter adds a checkpoint).
- `vrt case new --template capture|launch|empty`.
- Adapter protocol: optional `record_start`, `record_poll` and `record_stop` methods and a
  `capabilities.record` flag. The Windows adapter implements them with low-level mouse and
  keyboard hooks. Older adapters keep working: the flag defaults to false.

### Changed
- Case files written by `vrt` and the app put one step per line (`- click: {x: 10, y: 20}`)
  and leave out default values (`button: left`, `double: false`, `repeat: 1`, ...).

## [0.3.0] - 2026-12-10

Project variables shared by all cases.

### Added
- Project variables: `vars:` in `vrt.yaml`, or `vars.yaml` at the project root (a flat
  `name: value` map). They work as `${name}` in every case, like case variables, and scripts
  get them as `VRT_<NAME>`. A case's own `vars` override them. Values may refer to other
  variables (`server: "${host}:${port}"`); references are resolved after the layers are
  merged, so a case that changes `port` changes `server` too.
- `vrt var list|set|rm`: manage `vars.yaml` (`list` also shows the variables in `vrt.yaml`).
- `vrt run --var NAME=VALUE` (repeatable): override project and case variables for one run.
  The values are recorded in `result.json` with the selection.
- **Variables** tab in the desktop app: add, edit and delete variables in `vars.yaml`; the ones
  in `vrt.yaml` are shown read-only. Problems (cycles, built-in names) are listed above the table.
- `vrt validate`, the app's YAML check and `vrt run` report variable problems: built-in names
  (`run_id`, `case_id`, `artifact_dir`, `project_dir`, `pid`, `window`), invalid names, unknown
  references and cycles.

### Changed
- `${name}` is now expanded in target `path`, `args`, `cwd`, `env` values and `window_title`
  (with the case's variables), so a target can use project variables such as an install folder.
  Write `$${` for a literal `${`.
- Variable values in YAML may be numbers or booleans (`port: 47001`); they are kept as text.
  Before, they had to be quoted strings.
- A case that defines a built-in variable name is now invalid. Before, the case value was
  silently ignored. Variable names must use letters, digits, `_`, `-` and `.` and start with a
  letter or `_`.

## [0.2.0] - 2026-12-05

Test-case management in the core and CLI, and the first desktop app.

### Added
- Desktop app `pixelwarden-gui` (Tauri), installed next to `vrt` by the MSI, `install.ps1`
  (Start menu entry **pixelwarden**) and the zip/tar.gz packages; `vrt gui` opens it on the
  current project. It manages cases (search, filters, groups, tags, status, priority, owner,
  metadata, create/duplicate/rename/move/delete, YAML editor with live validation, run
  history per case) and suites, starts runs with live progress, and reviews results per
  checkpoint (side by side, swipe, onion skin, blink, diff, actual, expected; metrics against
  the threshold; step log). Approving baselines is not in the app yet: use `vrt approve`.
- Case metadata: `description`, `priority` (p0-p3), `status` (`active`, `draft`, `disabled`),
  `owner` and free `meta` key/values. Draft and disabled cases only run when named by id.
- Groups: the folders under `cases/`.
- Suites in `suites/<name>.yaml` (next to the ones in `vrt.yaml`), with a `description`.
- `vrt case show|new|set|tag|mv|rename|cp|rm|history|path|groups|tags`,
  `vrt suite list|show|new|add|remove|describe|rm`, `vrt runs [list|rm|prune]`.
  `vrt case rename` moves the case's baselines and updates suites in `suites/`.
- `vrt list` filters: `--group`, `--priority`, `--status`, `--last` (latest result),
  `--search`, and `--json`. `--tag` takes comma-separated values too.
- `result.json` records the selection a run was started with (cases, tags, suite).
- Windows install script `install.ps1` (`irm .../install.ps1 | iex`): installs the
  latest or a given release (`-Version`) for the current user to
  `%LOCALAPPDATA%\Programs\pixelwarden`, adds it to the user PATH, and `-Uninstall`s.
- Per-user MSI `pixelwarden-windows-v<version>.msi` in the releases (WiX v5), with
  the same install folder and PATH entry as `install.ps1`. Not code-signed yet.

### Changed
- `vrt list` shows priority, latest result and group instead of the target.
- Case files written by vrt leave out default capture fields (`algorithm: pixel`,
  `stable: true`, empty `threshold`).
- The Linux CI and release builds install WebKitGTK 4.1 for the desktop app.

## [0.1.2] - 2026-12-05

First release built and published by GitHub Actions. Windows package: extract
`pixelwarden-windows-v0.1.2.zip` and follow `START-HERE.txt`.

### Added
- GitHub Actions: CI builds and tests on Linux (including the Xvfb system tests and
  the black-box e2e script) and on Windows for every push and pull request. Pushing
  a `vX.Y.Z` tag builds the Windows and Linux packages and publishes the GitHub Release.
- Linux package `pixelwarden-linux-x86_64-v<version>.tar.gz` (`vrt`, X11 and mock
  adapters, examples, fixture source) alongside the Windows zip.
- Windows desktop system tests (`crates/vrt-cli/tests/windows_tc.rs`, opt-in with
  `VRT_WIN_GUI_TESTS=1`) for the Windows-specific parts of the P0 cases; CI runs
  them on the hosted Windows runner. See `docs/tc-status.md`.

### Fixed
- The script/packet e2e test failed on Windows when `python3` was the Microsoft Store
  stub; it now uses whichever of `python3` or `python` works.
- X11 adapter: launch sometimes failed with an X11 `GetGeometry` error when a window
  was destroyed while the adapter searched for the target (SDL3 does this at startup).
  Windows that disappear during the search are now skipped, and if the window found
  first is destroyed while it is being focused and placed, launch looks for the new one.
- README named the Windows download `vrt-windows-<version>.zip`; the file is
  `pixelwarden-windows-v<version>.zip`.

### Changed
- The Windows SDL fixtures in the package are built by CI with MSYS2 MinGW-w64
  (`scripts/build-win-fixtures.sh`), the same toolchain as for 0.1.1.

## [0.1.1] - 2026-12-04

First release verified on a real Windows 11 PC. See `docs/tc-status.md` for the results.

### Fixed
- Windows adapter: Windows 11 rounded window corners clipped the bottom corners
  of captures (black pixels in WGC, background showing through in screen capture).
  The target window now gets square corners; opt out with `options.square_corners: false`.
- Windows adapter: a click, move, drag or scroll on a point covered by another
  (always-on-top) window went to that window. The target is now made topmost,
  and the step fails with the covering window's name if it is still covered.
- Console Ctrl+C on Windows killed the adapter immediately and left the app running
  while vrt waited over 60 s. The adapter now runs in its own process group, the
  launched app no longer inherits the adapter's stdout, and the runner kills the
  app if the adapter died. vrt exits with code 2 and keeps the results.
- `vrt schedule`: the generated `nightly.cmd` failed for project paths with
  non-ASCII characters (e.g. Korean) because cmd.exe read the UTF-8 file in the
  OEM code page. It now switches to code page 65001 first.
- Windows fixture binaries in the release package are rebuilt from the current
  fixture source (the 0.1.0 package had binaries without `--log`, `--preset-text`,
  `--crash-after` and other options).

### Changed
- README and documentation are in English.
- The project is published as `pixelwarden` (the command is still `vrt`). No license yet.

## [0.1.0] - 2026-12-03

First version: Rust core and `vrt` CLI, comparison engine, screen stabilization,
JSON-RPC adapter protocol, Windows adapter (Windows.Graphics.Capture + SendInput),
Linux X11 adapter (Composite + XTEST), mock adapter, SDL fixture app, and the P0
system test cases automated on Linux.

[Unreleased]: https://github.com/kazakan/pixelwarden/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/kazakan/pixelwarden/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/kazakan/pixelwarden/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/kazakan/pixelwarden/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/kazakan/pixelwarden/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/kazakan/pixelwarden/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/kazakan/pixelwarden/releases/tag/v0.1.0
