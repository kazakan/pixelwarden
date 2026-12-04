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
```

## Cases (cases/**/*.yaml)

```yaml
id: main-menu                 # letters, digits, - _ . only
title: Main menu
tags: [smoke, nightly]
target: game
vars: { user: qa }            # used as ${user}
steps:
  - launch: {}
  - wait_stable: { masks: [{x: 1200, y: 0, w: 80, h: 20}] }
  - click: { x: 640, y: 360 }                    # client-area coordinates (physical pixels)
  - click: { x: 10, y: 10, button: right, double: true }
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
- Scripts get `VRT_RUN_ID`, `VRT_CASE_ID`, `VRT_PID`, `VRT_WINDOW`, `VRT_ARTIFACT_DIR`, `VRT_PROJECT_DIR` and every case variable (`VRT_<name>`) as environment variables.
- A non-zero exit code or a timeout makes the case a run error (error). The whole process tree is killed.
- If the last line of standard output is a JSON object, its string/number fields become `${variables}` for later steps.
- Output is saved in `.vrt/runs/<run>/<case>/script-N.log`.

### Verdicts

| Verdict | Meaning |
|---|---|
| pass | within the threshold |
| fail | over the threshold, or the size differs |
| new | no baseline for this environment key → `vrt approve` |
| error | the run failed (app, adapter, script, screen lock) |

### Mouse input on Windows

SendInput delivers mouse events to whatever window is on top at that point. If another window (often an always-on-top one) covers the point, the Windows adapter makes the target topmost for the rest of the case; if the point is still covered, the step fails with the name of the covering window instead of clicking somewhere else.
