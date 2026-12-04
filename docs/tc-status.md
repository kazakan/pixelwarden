# P0 test case status

The 42 P0 cases of the system test plan are automated as Linux (X11, Xvfb) integration tests in `crates/vrt-cli/tests/linux_tc.rs` (31 test functions; some cover several cases). The Windows-specific parts were checked by hand on a Windows 11 PC (see the second half of this page).

Running: the tests start `Xvfb` themselves if it is installed, and build the SDL fixture with cmake if it is missing.

```
cargo test --test linux_tc            # about 2 minutes
VRT_NFR03_CASES=20 VRT_NFR03_RUNS=50 cargo test --test linux_tc tc_nfr_03   # NFR-03 at full scale
```

Legend: ✅ passes · 🪟 Windows-specific part (results in the Windows section below)

| TC | What | Linux | Windows-specific part |
|---|---|---|---|
| CAP-01 | client-area capture, pixel-exact, identical on repeat | ✅ | 🪟 WGC path, DWM frame crop, high DPI |
| CAP-02 | GPU/software renderers don't come out black | ✅ software, OpenGL × SDL2/SDL3 | 🪟 D3D11, D3D12 renderers |
| CAP-03 | correct capture while covered by other windows | ✅ (Composite) | 🪟 WGC occlusion |
| CAP-04 | region capture size and coordinates | ✅ | |
| INP-01 | clicks in window coordinates wherever the window is | ✅ window at (0,0), (500,250) | 🪟 multi-monitor, negative virtual-desktop coordinates |
| INP-02 | Latin, digits, symbols, Hangul input | ✅ pixel-identical to the preset screen | 🪟 SendInput Unicode, IME on |
| INP-03 | input reaches the target even if another window takes focus | ✅ decoy window received 0 inputs | 🪟 foreground lock (SetForegroundWindow limits) |
| INP-04 | click by image template; fail with a screenshot if not found | ✅ | |
| STB-01 | a static screen is judged stable within 1 s | ✅ | |
| STB-02 | capture after a finite animation ends | ✅ 3 s animation | |
| STB-03 | endless change → unstable, last frame kept | ✅ | |
| STB-04 | stable once the changing area is masked | ✅ | |
| STB-05 | no mouse cursor in images | ✅ | 🪟 WGC cursor exclusion, BitBlt fallback |
| CMP-01 | identical images pass | ✅ | |
| CMP-02 | differences under the threshold pass (0.05 %) | ✅ | |
| CMP-03 | differences over the threshold fail, diff highlighted | ✅ | |
| CMP-04 | anti-aliasing-only differences | ✅ | |
| CMP-05 | different size fails (no crash) | ✅ | |
| CMP-06 | differences inside masks are ignored | ✅ | |
| CMP-07 | on failure: actual/expected/diff/side-by-side + result.json | ✅ | |
| CMP-08 | 100 comparisons give the same result | ✅ | |
| CASE-01 | invalid YAML reported with file and line, before running | ✅ | |
| CASE-02 | steps the adapter can't do are rejected before the target starts | ✅ (mock) | |
| CASE-03 | first run is NEW, exit 1 | ✅ | |
| CASE-04 | approve stores the baseline + approver/time; rerun passes | ✅ | |
| CASE-05 | a tag suite runs only matching cases | ✅ | |
| SCR-01 | script success and variable passing | ✅ | |
| SCR-02 | script failure fails the case | ✅ | |
| SCR-03 | script timeout kills the process tree | ✅ | 🪟 taskkill /T path |
| SCR-04 | environment variables scripts receive (VRT_*) | ✅ | |
| SCR-05 | background scripts don't outlive the case | ✅ normal, failure, Ctrl+C | 🪟 job/process group differences |
| SCR-06 | screen changes via UDP packet | ✅ | 🪟 firewall prompt |
| SCR-07 | TCP to a closed port fails and stops there | ✅ | |
| CLI-01 | exit codes 0/1/2 | ✅ | |
| CLI-02 | case id, suite and tag filters | ✅ | |
| CLI-03 | approve per checkpoint and approve all | ✅ | |
| CLI-04 | Ctrl+C stops app/adapter/scripts, keeps results, exit 2 | ✅ SIGINT | 🪟 console Ctrl+C event |
| CLI-05 | paths with Hangul and spaces | ✅ | 🪟 Windows paths / code pages |
| NFR-01 | a crashing app fails only its own case | ✅ | 🪟 WER error dialog |
| NFR-02 | a hung app is killed and the next case runs | ✅ | |
| NFR-03 | no false positives when an unchanged app is run repeatedly | ✅ 20 cases × 50 runs = 1000 comparisons, 0 false failures (see below) | 🪟 nightly environment (lock screen, sleep) |
| NFR-04 | no leftover processes or temp files after pass/fail/cancel/crash | ✅ | |

## NFR-03: problem found and fixed on Linux

The first 1000 runs had 3 false failures (0.3 %). SDL2's X11 backend drops a click that arrives within 10 ms of gaining focus as a "focus click". When the app was busy right after starting and read FocusIn and the first click together, the click was lost.

The X11 adapter now sends `_NET_WM_PING` after mapping a window or changing focus and waits for the app to answer (that is, to process all earlier events) before sending input. After the fix: 0 false failures in 1000 runs. Apps that don't support the ping get a 100 ms wait.

## Windows results (2026-12-04, Windows 11 build 26200, 1920x1080 at 100 % plus a second monitor, Intel GPU)

| Item | Result |
|---|---|
| Basic flow (doctor → run NEW → approve → run PASS, `--bug` → FAIL) | ✅ |
| CAP-01 WGC capture compared pixel by pixel with the Linux baselines | ✅ 0 px difference (after the corner fix) |
| CAP-02 SDL2 software/D3D9/D3D11/D3D12/OpenGL, SDL3 software/D3D11/D3D12/Vulkan/OpenGL, static builds | ✅ all identical (checked that each process really loaded that renderer's DLLs) |
| CAP-03 capture while covered by an always-on-top window (WGC, PrintWindow) | ✅ (screen mode captures the covering window, as documented) |
| STB-05 cursor over the window doesn't appear (WGC, PrintWindow, BitBlt) | ✅ |
| INP-01 click and type with the window on the second monitor (x=2100) | ✅ (negative-coordinate monitor layout not checked) |
| INP-02 Hangul/Latin/digits/symbols with `type`; Korean IME on in Hangul mode with `type` and `key` | ✅ 0 px difference from the preset screen |
| INP-03 another window takes focus | ✅ decoy window received 0 inputs |
| SCR-03/05 script timeout, background script process-tree cleanup | ✅ |
| CLI-04 console Ctrl+C | ✅ (after fix) exit 2, results saved, no leftover processes |
| CLI-05 paths with Hangul and spaces | ✅ (`vrt schedule`'s nightly.cmd after fix) |
| NFR-01 crashing app → only its case is an error, no WER dialog left | ✅ |
| NFR-02 hung app killed, next case runs | ✅ |
| NFR-03 example project, 3 cases × 25 runs (100 comparisons) | ✅ 0 false failures |
| DPI 125/150 %, lock screen/sleep, real Task Scheduler registration | not checked (needs system setting changes) |

Problems found on Windows and fixed in 0.1.1:

1. The Windows fixture exes in the 0.1.0 package were built from older source and lacked `--log`, `--preset-text`, `--pos`, `--title`, `--crash-after`, `--hang-after`, `--grab-focus` and others. Rebuilt on Windows (MSYS2 MinGW-w64).
2. Windows 11 rounded window corners made the two bottom corners of WGC captures black (36 px), and let the background show through in screen capture. The adapter now sets `DWMWCP_DONOTROUND` on the target window (turn off with `options.square_corners: false`).
3. When an always-on-top window covered the click point, clicks and wheel events went to that window. The adapter now detects this, makes the target topmost, and fails with the covering window's name if it is still covered.
4. On console Ctrl+C the adapter died at once, and the app had inherited the adapter's stdout (the RPC pipe), so vrt waited over 60 s and the app was left running. The adapter now runs in its own process group, the app gets null stdio, and the runner kills the app if the adapter died.
5. The nightly.cmd written by `vrt schedule` is UTF-8 but cmd.exe read it as CP949, so `cd` into a Hangul path failed. It now starts with `chcp 65001`.
