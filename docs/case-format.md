# Project and case format

## vrt.yaml

```yaml
name: my-app

# Environment key that separates baselines. Variables: {os} {os_version} {screen} {dpi} {scale} {host}
env_key: "{os}-{screen}-{scale}"

defaults:
  threshold:                  # pass criteria (overridden by project → suite → checkpoint)
    max_diff_ratio: 0.001     # max ratio of differing pixels (default 0.1 %)
    pixel_tolerance: 0.1      # per-pixel color tolerance 0..1 (YIQ, same scale as pixelmatch)
    ignore_antialiasing: true # don't count pixels that look like anti-aliasing
    max_diff_pixels: 500      # (optional) max number of differing pixels
    max_cluster_pixels: 100   # (optional) max size of the largest cluster of differences
    min_ssim: 0.98            # lower bound when algorithm: ssim
  stabilize:                  # wait for a stable screen before capturing
    interval_ms: 100
    stable_frames: 3          # consecutive identical frames required
    timeout_ms: 10000
    max_diff_ratio: 0.0       # frames that differ by at most this ratio count as "the same"
  script_timeout_ms: 30000

targets:
  game:
    adapter: windows          # vrt-adapter-windows
    path: C:/games/mygame/game.exe   # relative paths are relative to the project folder
    args: [--windowed]
    cwd: C:/games/mygame      # defaults to the exe's folder
    env: { SDL_RENDER_DRIVER: software }
    window: { width: 1280, height: 720, x: 0, y: 0 }   # fixes the client area size
    window_title: "My Game"   # (optional) find the window by title; without path, attach to a running window
    startup_timeout_ms: 15000
    options:
      capture: auto           # auto (WGC, screen on failure) | wgc | printwindow | screen
      input_delay_ms: 30      # wait after each input
      square_corners: true    # Windows 11: turn off rounded window corners while testing
    on:                       # overrides per host OS
      linux: { adapter: x11, path: ./build/game }

suites:
  nightly:
    tags: [nightly]           # included if any tag matches
    cases: [login]            # or by id
    threshold: { max_diff_ratio: 0.002 }

vars:                         # project variables, used as ${name} in every case and in targets
  host: 127.0.0.1
  port: 47001                 # numbers and booleans are kept as text
  server: "${host}:${port}"   # values may refer to other variables
```

## Project variables

Project variables are written under `vars:` in `vrt.yaml` or in `vars.yaml` at the project root. `vars.yaml` is a flat `name: value` map; `vrt var set|rm` and the **Variables** tab of the desktop app write only that file, so `vrt.yaml` and its comments are never rewritten. A name may not be in both files.

```yaml
# vars.yaml
game_dir: C:/games/mygame
user: qa
```

| Scope | Where | Applies to | Overrides |
|---|---|---|---|
| project | `vrt.yaml` `vars:`, `vars.yaml` | every case: step strings, `script.env`, `VRT_<NAME>` for scripts, and target `path`, `args`, `cwd`, `env`, `window_title` | — |
| case | `vars:` in the case file | that case only | project |
| run | `vrt run --var NAME=VALUE` (repeatable) | every case of that run | project and case |
| instance | `parallel.instances` in `vrt.yaml` | cases run by that worker ([parallel runs](#parallel-runs)) | project, case and run |
| script output | JSON on a script's last stdout line | later steps of that case | everything above |

- The layers are merged first and references are resolved afterwards, so a case that sets `port` also changes a project `server: "${host}:${port}"`.
- Built-in variables (`run_id`, `case_id`, `artifact_dir`, `project_dir`, `instance`, `instances`, `instance_dir`, `pid`, `window`) cannot be defined or set; `vrt validate` reports it. Variable values may use all of them except `pid` and `window`; `pid` and `window` exist only after `launch`, so use them in steps.
- Names use letters, digits, `_`, `-` and `.`, and start with a letter or `_`.
- An unknown `${name}` is an error, and so is a cycle (`a: ${b}`, `b: ${a}`). A project variable may refer to a name that only the cases define; each case that does not define it fails validation.
- `$${` writes a literal `${`.
- There is no suite scope: the same case can be in several suites, or run by id without one.

## Parallel runs

`vrt run -j N` (or `parallel.workers` in `vrt.yaml`) runs N cases at the same time. Each worker runs one case at a time with its own adapter process and its own copy of the target, and takes the next case that has not started. All cases end up in one run: `result.json`, `report.html` and `junit.xml` list them in selection order and record which worker ran each one. With `--fail-fast` (or a locked screen) no new case starts; cases already running finish.

```yaml
# vrt.yaml
parallel:
  workers: 2                  # default: the number of instances, or 1; vrt run -j overrides it
  instances:                  # optional: variables for worker 1, worker 2, ... (same names in each)
    - { com: COM12 }
    - { com: COM13 }
  xvfb: false                 # Linux: a private Xvfb display per worker (DISPLAY)
  xvfb_screen: 1920x1080x24   # screen of those displays
```

Every case knows which worker runs it:

| Variable | Value |
|---|---|
| `${instance}` | the worker, 1..N (1 in a sequential run) |
| `${instances}` | N |
| `${instance_dir}` | `.vrt/runs/<run>/instances/<n>`, an empty folder per worker, created before the first case |
| `parallel.instances` values | that worker's map; they win over project, case and `--var` values |

They work everywhere variables do, including target `path`, `args`, `cwd`, `env` and `window_title`, and scripts get them as `VRT_INSTANCE`, `VRT_INSTANCES`, `VRT_INSTANCE_DIR` and `VRT_<NAME>`. A sequential run uses the first map of `instances`, so the same cases work both ways.

**Programs with fixed resources.** If the program under test always opens the same serial port or drive, start it through a wrapper that gives each copy its own, and pass the worker's values to the wrapper. pixelwarden only hands out the values; the wrapper does the isolation. For example with [pwiso](https://github.com/kazakan/pwiso) on Windows:

```yaml
targets:
  app:
    adapter: windows
    path: C:/tools/pwiso.exe
    args: [run, -q, --map, "Q:=${instance_dir}", --map, "COM8=${com}", --, C:/app/app.exe]
    window_title: My App      # needed: the window belongs to app.exe, not to the wrapper
```

A launch script (`.cmd`, PowerShell) that starts the program works the same way. Set `window_title` whenever the window is not opened by the process the target starts.

**Windows: input takes turns.** All copies share one desktop, and keyboard and mouse input go to the window in front. The Windows adapters of all workers (and of other `vrt` runs on the same desktop) therefore take turns through a machine-wide lock for each input step: bring the target to the front, send the input, wait `input_delay_ms`, release. Launching also holds the lock from starting the program until its window is found, and every adapter claims the window it found, so copies with the same title can't swap windows (a target without `path`, which attaches by title, may still join a claimed window). Waits, scripts, packets, Windows.Graphics.Capture screenshots and comparisons run in parallel. Target `options` for this:

| Option | Default | Meaning |
|---|---|---|
| `input_lock` | `true` | `false`: don't take the lock (only for targets that never get input while another run is active) |
| `focus_capture` | `false` | also take the lock and bring the window to the front for every screenshot, for apps that draw differently without the focus (caret, highlight, paused rendering). Screen capture (`capture: screen`, or the fallback when WGC fails) always does this |

Baselines approved in a sequential run are valid in parallel runs as long as the window has the focus in both cases or the app draws the same without it. If an app changes its look when it loses the focus, use `focus_capture: true`.

**Linux.** With `xvfb: true` every worker gets its own X server, so input and screenshots never meet. Use the same screen size as the display your baselines were approved on: the size is part of the default environment key. Without `xvfb`, workers share `DISPLAY` and their input can collide.

## Suites in suites/

A suite can also be a file `suites/<name>.yaml` with the same fields as under `suites:` plus a description. `vrt suite` and the desktop app create and change only these files, so `vrt.yaml` and its comments are never rewritten. A name may not be used in both places.

```yaml
# suites/smoke.yaml
description: quick checks before a merge
tags: [smoke]
cases: [login-ok]
threshold: { max_diff_ratio: 0.002 }   # (optional)
```

## Cases (cases/**/*.yaml)

Folders under `cases/` are groups: `cases/login/ok.yaml` is in group `login`, `cases/a/b/c.yaml` in `a/b`. The file name does not have to match the id, but `vrt case new`, `rename` and `cp` name files `<id>.yaml`.

`status` decides whether a case runs by default: `draft` and `disabled` cases are skipped by `vrt run` without case ids, by `--tag` and by `--suite`, and run only when named by id (`vrt run my-case`). `vrt case new` creates cases as `draft`.

Commands that change fields (`vrt case set`, `tag`, `rename`, and the details form in the app) rewrite the file from the parsed case, which drops YAML comments. Editing the YAML text in the app, or in an editor, keeps them. The step editor in the app and `vrt case record` rewrite only the `steps:` block (one step per line), so comments above and below it stay; comments inside the old `steps:` block are dropped.

`vrt case new --template` picks the starting steps: `capture` (default: launch, capture `start`, close), `launch` (launch, close: a case to record into) or `empty`.

### Recording

Steps can be recorded instead of typed:

- In the app's step editor, input on the live view (clicks, double clicks, drags, wheel, keys and text, IME text included) is sent to the target through the adapter and added as steps. This works with every adapter.
- **Record in app window** in the app, and `vrt case record <id>`, record what you do in the target's own window. This needs an adapter with `capabilities.record` (today the Windows adapter, which uses low-level mouse and keyboard hooks). Only input that lands in the target's windows is kept, and input sent by software (SendInput, including replays) is skipped. Recorded events become steps like this: press and release in place is a `click` (a second one soon after makes it `double: true`); press and release further apart is a `drag`; wheel notches at one place are one `scroll`; characters typed without ctrl/alt/win are one `type`; other keys are `key` chords with repeats folded; a pause over 1.5 s becomes a `wait` (at most 3 s).
- With an IME (Korean, Japanese, Chinese), the window recorder sees the raw keys, not the composed text: type such text on the app's live view, or add a `type` step.

For adapter authors, the optional protocol methods are `record_start`, `record_poll` (returns the events since the last poll) and `record_stop` (returns the rest). Each event is `{"kind": "mouse_down"|"mouse_up", "t", "x", "y", "button"}`, `{"kind": "wheel", "t", "x", "y", "dx", "dy"}` or `{"kind": "key", "t", "key", "mods": [...], "text"}`. `t` is milliseconds since `record_start`; coordinates are client coordinates.


```yaml
id: main-menu                 # letters, digits, - _ . only
title: Main menu
description: |                # (optional) what the case checks and why
  Opens the game and checks the main menu before and after a click.
tags: [smoke, nightly]        # no spaces or commas inside a tag
priority: p1                  # (optional) p0 | p1 | p2 | p3
status: active                # (optional) active (default) | draft | disabled
owner: qa-team                # (optional)
meta:                         # (optional) free key/value metadata
  requirement: REQ-12
  ticket: BUG-301
target: game
vars: { user: qa }            # used as ${user}; overrides a project variable of the same name
steps:
  - launch: {}
  - wait_stable: { masks: [{x: 1200, y: 0, w: 80, h: 20}] }
  - click: { x: 640, y: 360 }                    # client-area coordinates (physical pixels)
  - click: { x: 10, y: 10, button: right, double: true }   # button: left (default) | right | middle
  - mouse_move: { x: 100, y: 100 }
  - drag: { from: [10, 10], to: [200, 10] }
  - scroll: { x: 300, y: 300, dy: -3 }           # wheel notches, + is up
  - key: { key: ctrl+s }                         # enter, esc, f5, left, alt+f4, shift+plus ...
  - key: { key: n, repeat: 3 }
  - type: { text: "hello ${user}" }              # Unicode text
  - wait: { ms: 500 }
  - capture:
      name: menu                                 # baseline file name
      region: { x: 0, y: 0, w: 640, h: 360 }     # (optional) compare only this area
      masks: [{ x: 1200, y: 0, w: 80, h: 20 }]   # excluded from comparison (clocks, cursors)
      algorithm: pixel                           # pixel | ssim
      threshold: { max_diff_ratio: 0.0 }
      stable: true                               # default true: capture after stabilization
  - script: { run: [python, scripts/send.py, "${run_id}"], timeout_ms: 10000 }
  - script: { run: [scripts/replay.exe], background: true }   # stopped when the case ends
  - packet: { proto: udp, to: "127.0.0.1:9000", hex: "01 02 ${code}" }
  - packet: { proto: tcp, to: "127.0.0.1:9001", text: "LOGIN qa", repeat: 3, interval_ms: 100 }
  - close: {}
```

### Script steps

- A relative program path (`scripts/x.py`) is relative to the project folder; a bare name is looked up in PATH.
- Scripts get `VRT_RUN_ID`, `VRT_CASE_ID`, `VRT_PID`, `VRT_WINDOW`, `VRT_ARTIFACT_DIR`, `VRT_PROJECT_DIR`, `VRT_INSTANCE`, `VRT_INSTANCES`, `VRT_INSTANCE_DIR` and every case variable (`VRT_<name>`) as environment variables.
- A non-zero exit code or a timeout makes the case a run error (error). The whole process tree is killed.
- If the last line of standard output is a JSON object, its string/number fields become `${variables}` for later steps.
- Output is saved in `.vrt/runs/<run>/<case>/script-N.log`.

### Verdicts

| Verdict | Meaning |
|---|---|
| pass | within the threshold |
| fail | over the threshold, or the size differs |
| new | no baseline for this environment key → `vrt approve` |
| unstable | the screen never stopped changing (mask the animation) |
| error | the run failed (app, adapter, script, screen lock) |

### Mouse input on Windows

SendInput delivers mouse events to whatever window is on top at that point. If another window (often an always-on-top one) covers the point, the Windows adapter makes the target topmost for the rest of the case; if the point is still covered, the step fails with the name of the covering window instead of clicking somewhere else.
