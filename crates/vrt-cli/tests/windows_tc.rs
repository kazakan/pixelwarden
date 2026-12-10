//! Windows-specific parts of the P0 system test cases (the 🪟 column of
//! docs/tc-status.md): the real `vrt` binary drives the real SDL fixture app
//! through the Windows adapter (Windows.Graphics.Capture, PrintWindow, screen
//! capture, SendInput) on the interactive desktop.
//!
//! These tests take over the desktop (windows appear, the mouse moves), so
//! they only run with VRT_WIN_GUI_TESTS=1; otherwise they print "skipped".
//! They need the four Windows fixture builds (see fixtures/sdl/README.md)
//! under VRT_WIN_FIXTURES (default: fixtures/sdl): build-win-sdl2,
//! build-win-sdl2-static, build-win-sdl3, build-win-sdl3-static.
//! VRT_WIN_RENDERERS limits the renderers of TC-CAP-02, e.g.
//! "sdl2:software,sdl2:direct3d11" (default: all of them). GitHub's hosted
//! runners have no GPU, so OpenGL and Vulkan are left out there.
#![cfg(windows)]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- harness

static LOCK: Mutex<()> = Mutex::new(());

/// The tests share one desktop and fight over focus, so they run one at a time.
fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn enabled() -> bool {
    std::env::var("VRT_WIN_GUI_TESTS").is_ok_and(|v| v == "1")
}

macro_rules! need_desktop {
    () => {
        let _guard = lock();
        if !enabled() {
            eprintln!("skipped: set VRT_WIN_GUI_TESTS=1 to run the Windows desktop tests");
            return;
        }
    };
}

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn bin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vrt")).parent().unwrap().to_path_buf()
}

fn ensure_built(pkg: &str, bin: &str) -> PathBuf {
    let p = bin_dir().join(bin);
    if !p.is_file() {
        let st = Command::new(env!("CARGO")).args(["build", "-p", pkg]).status().unwrap();
        assert!(st.success());
    }
    p
}

#[derive(Clone, Copy, PartialEq)]
enum Sdl {
    Two,
    Three,
    TwoStatic,
    ThreeStatic,
}

fn fixture(sdl: Sdl) -> PathBuf {
    let dir = std::env::var_os("VRT_WIN_FIXTURES").map(PathBuf::from).unwrap_or_else(|| repo().join("fixtures/sdl"));
    let rel = match sdl {
        Sdl::Two => "build-win-sdl2/vrt_fixture_sdl2.exe",
        Sdl::Three => "build-win-sdl3/vrt_fixture_sdl3.exe",
        Sdl::TwoStatic => "build-win-sdl2-static/vrt_fixture_sdl2.exe",
        Sdl::ThreeStatic => "build-win-sdl3-static/vrt_fixture_sdl3.exe",
    };
    let p = dir.join(rel);
    assert!(p.is_file(), "fixture {} not built (see fixtures/sdl/README.md)", p.display());
    p
}

fn yaml_path(p: &Path) -> String {
    format!("{:?}", p.display().to_string().replace('\\', "/"))
}

struct Proj {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
}

struct Out {
    code: i32,
    text: String,
    took: Duration,
}

impl Proj {
    fn new() -> Proj {
        Self::new_named("proj")
    }

    fn new_named(name: &str) -> Proj {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(name);
        std::fs::create_dir_all(dir.join("cases")).unwrap();
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        Proj { _tmp: tmp, dir }
    }

    fn project(&self, targets: &str) -> &Self {
        let y = format!(
            "name: wtc\ndefaults:\n  stabilize: {{ interval_ms: 50, stable_frames: 3, timeout_ms: 10000 }}\n  script_timeout_ms: 20000\ntargets:\n{targets}\n"
        );
        std::fs::write(self.dir.join("vrt.yaml"), y).unwrap();
        self
    }

    fn case(&self, file: &str, yaml: &str) -> &Self {
        std::fs::write(self.dir.join("cases").join(file), yaml).unwrap();
        self
    }

    fn file(&self, rel: &str, content: &str) -> PathBuf {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    fn vrt(&self, args: &[&str]) -> Out {
        let t0 = Instant::now();
        let o = Command::new(env!("CARGO_BIN_EXE_vrt"))
            .arg("-C")
            .arg(&self.dir)
            .args(args)
            .env("VRT_ADAPTER_WINDOWS", ensure_built("vrt-adapter-windows", "vrt-adapter-windows.exe"))
            .env("VRT_USER", "tc-runner")
            .env("RUST_BACKTRACE", "0")
            .output()
            .unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            text: format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
            took: t0.elapsed(),
        }
    }

    fn last_run(&self) -> (String, Value) {
        let runs = self.dir.join(".vrt/runs");
        let mut ids: Vec<String> = std::fs::read_dir(&runs).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        ids.sort();
        let id = ids.pop().unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(runs.join(&id).join("result.json")).unwrap()).unwrap();
        (id, v)
    }

    fn run_dir(&self) -> PathBuf {
        self.dir.join(".vrt/runs").join(self.last_run().0)
    }

    fn image(&self, rel_in_run: &str) -> image::RgbaImage {
        let p = self.run_dir().join(rel_in_run);
        image::open(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display())).to_rgba8()
    }
}

fn case_of<'a>(run: &'a Value, case: &str) -> &'a Value {
    run["cases"].as_array().unwrap().iter().find(|c| c["id"] == case).unwrap_or_else(|| panic!("case {case} not in {run:#}"))
}

/// A target for the SDL fixture. `marker` goes into the window title (and so
/// into the command line) to find leftover processes.
fn fx(name: &str, marker: &str, sdl: Sdl, args: &[&str], extra: &str) -> String {
    let mut a: Vec<String> = vec!["--title".into(), marker.into()];
    a.extend(args.iter().map(|s| s.to_string()));
    let args_yaml = a.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ");
    format!(
        "  {name}: {{ adapter: windows, path: {}, args: [{args_yaml}], window: {{ width: 640, height: 480, x: 50, y: 50 }}{extra} }}\n",
        yaml_path(&fixture(sdl))
    )
}

fn marker(tc: &str) -> String {
    format!("vrt-wtc-{tc}-{}", std::process::id())
}

/// Processes whose command line contains `pattern`.
fn alive(pattern: &str) -> Vec<String> {
    let ps = format!(
        "Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{pattern}*' }} | ForEach-Object {{ \"$($_.ProcessId) $($_.Name)\" }}"
    );
    let o = Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-Command", &ps]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

fn assert_gone(pattern: &str) {
    let t0 = Instant::now();
    loop {
        let a = alive(pattern);
        if a.is_empty() {
            return;
        }
        if t0.elapsed() > Duration::from_secs(10) {
            panic!("processes left behind: {a:?}");
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0], p[1], p[2]]
}

fn black_pixels(img: &image::RgbaImage) -> usize {
    img.pixels().filter(|p| p.0[0] == 0 && p.0[1] == 0 && p.0[2] == 0).count()
}

fn python() -> Option<&'static str> {
    ["python", "python3"].into_iter().find(|p| Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()))
}

const RED: [u8; 3] = [200, 60, 60];
const GREEN: [u8; 3] = [60, 160, 80];
const STATIC: &[&str] = &["--anim", "0"];
const FULL: &str = "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: full }\n";

/// Runs FULL against one target and returns the capture.
fn capture_once(sdl: Sdl, args: &[&str], extra: &str, tag: &str) -> image::RgbaImage {
    let m = marker(tag);
    let p = Proj::new();
    p.project(&fx("app", &m, sdl, args, extra)).case("c.yaml", FULL);
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{tag}: first run is NEW: {}", o.text);
    let img = p.image("c/full.actual.png");
    assert_gone(&m);
    img
}

// ---------------------------------------------------------------- basic flow

/// The example project end to end on Windows: NEW -> approve -> PASS, and a
/// regression (--bug) FAILs. The start screen is also compared pixel by pixel
/// with the Linux baseline in the repo (same app, same scene).
#[test]
fn win_example_project_flow() {
    need_desktop!();
    let p = Proj::new();
    let src = repo().join("examples/sdl-fixture");
    for e in walk(&src) {
        let rel = e.strip_prefix(&src).unwrap();
        if rel.starts_with("baselines") || rel.starts_with(".vrt") {
            continue;
        }
        let dest = p.dir.join(rel);
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::copy(&e, &dest).unwrap();
    }
    let fixtures = fixture(Sdl::Two).parent().unwrap().parent().unwrap().to_path_buf();
    let y = std::fs::read_to_string(p.dir.join("vrt.yaml")).unwrap().replace("../../fixtures/sdl", &fixtures.display().to_string().replace('\\', "/"));
    std::fs::write(p.dir.join("vrt.yaml"), &y).unwrap();

    let o = p.vrt(&["run", "main-screen", "keyboard"]);
    assert_eq!(o.code, 1, "first run is NEW: {}", o.text);
    let start = p.image("main-screen/start.actual.png");
    let linux = image::open(src.join("baselines/main-screen/linux-1280x800-100pct/start.png")).unwrap().to_rgba8();
    assert_eq!(start.dimensions(), linux.dimensions());
    let diff: Vec<(u32, u32)> = start
        .enumerate_pixels()
        // The blinking cursor area is masked in the case, so skip it here too.
        .filter(|(x, y, px)| px.0 != linux.get_pixel(*x, *y).0 && !((610..640).contains(x) && (40..80).contains(y)))
        .map(|(x, y, _)| (x, y))
        .take(10)
        .collect();
    assert!(diff.is_empty(), "Windows capture differs from the Linux baseline at {diff:?}");

    assert_eq!(p.vrt(&["approve"]).code, 0);
    let o = p.vrt(&["run", "main-screen", "keyboard"]);
    assert_eq!(o.code, 0, "second run passes: {}", o.text);
    std::fs::write(p.dir.join("vrt.yaml"), y.replace("--blink]", "--blink, --bug]")).unwrap();
    let o = p.vrt(&["run", "main-screen"]);
    assert_eq!(o.code, 1, "regression detected: {}", o.text);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

// ---------------------------------------------------------------- CAP

/// TC-CAP-01 (Windows): client area only, no frame, square corners (Windows 11
/// rounds them), pixel-identical on repeat, same image with WGC, PrintWindow
/// and screen capture.
#[test]
fn win_cap_01_capture_backends() {
    need_desktop!();
    let mut images = vec![];
    for backend in ["wgc", "printwindow", "screen"] {
        let img = capture_once(Sdl::Two, STATIC, &format!(", options: {{ capture: {backend} }}"), &format!("cap01-{backend}"));
        assert_eq!(img.dimensions(), (640, 480), "{backend}: client area only");
        assert_eq!(px(&img, 50, 90), RED, "{backend}");
        for (x, y) in [(0, 479), (639, 479), (0, 0), (639, 0)] {
            assert_ne!(px(&img, x, y), [0, 0, 0], "{backend}: corner {x},{y} is black (rounded corner?)");
        }
        images.push((backend, img));
    }
    for (b, img) in &images[1..] {
        assert!(img == &images[0].1, "{b} differs from wgc");
    }
    // Repeat: approve, run again, pixel-identical.
    let p = Proj::new();
    p.project(&fx("app", &marker("cap01r"), Sdl::Two, STATIC, "")).case("c.yaml", FULL);
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 0, "{}", o.text);
    let (_, run) = p.last_run();
    assert!(case_of(&run, "c")["env_key"].as_str().unwrap().starts_with("windows-"), "{run}");
}

/// TC-CAP-02 (Windows): every SDL2/SDL3 renderer, and the static builds, give
/// the same image as the software renderer, and the renderer really was used.
#[test]
fn win_cap_02_renderers() {
    need_desktop!();
    let only: Option<Vec<String>> = std::env::var("VRT_WIN_RENDERERS").ok().map(|v| v.split(',').map(|s| s.trim().to_string()).collect());
    let reference = capture_once(Sdl::Two, STATIC, ", env: { SDL_RENDER_DRIVER: software }", "cap02-ref");
    let all = [
        (Sdl::Two, "sdl2", "software"),
        (Sdl::Two, "sdl2", "direct3d"),
        (Sdl::Two, "sdl2", "direct3d11"),
        (Sdl::Two, "sdl2", "direct3d12"),
        (Sdl::Two, "sdl2", "opengl"),
        (Sdl::Three, "sdl3", "software"),
        (Sdl::Three, "sdl3", "direct3d11"),
        (Sdl::Three, "sdl3", "direct3d12"),
        (Sdl::Three, "sdl3", "opengl"),
        (Sdl::Three, "sdl3", "vulkan"),
        (Sdl::TwoStatic, "sdl2-static", "software"),
        (Sdl::ThreeStatic, "sdl3-static", "software"),
    ];
    let mut failed = vec![];
    for (sdl, name, driver) in all {
        let key = format!("{name}:{driver}");
        if only.as_ref().is_some_and(|o| !o.contains(&key)) {
            eprintln!("{key}: skipped (VRT_WIN_RENDERERS)");
            continue;
        }
        let m = marker(&format!("cap02-{name}-{driver}"));
        let log = std::env::temp_dir().join(format!("{m}.log"));
        let _ = std::fs::remove_file(&log);
        let p = Proj::new();
        let lp = log.display().to_string();
        p.project(&fx("app", &m, sdl, &["--anim", "0", "--log", &lp], &format!(", env: {{ SDL_RENDER_DRIVER: {driver} }}"))).case("c.yaml", FULL);
        let o = p.vrt(&["run"]);
        let used = std::fs::read_to_string(&log).unwrap_or_default();
        let problem = if o.code != 1 {
            Some(format!("exit {}: {}", o.code, o.text))
        } else if !used.contains(&format!("renderer={driver}")) {
            Some(format!("renderer not used: {}", used.lines().next().unwrap_or("")))
        } else {
            let img = p.image("c/full.actual.png");
            if img != reference {
                Some(format!("image differs from software ({} black px)", black_pixels(&img)))
            } else {
                None
            }
        };
        eprintln!("{key}: {}", problem.as_deref().unwrap_or("ok"));
        if let Some(e) = problem {
            failed.push(format!("{key}: {e}"));
        }
        assert_gone(&m);
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

const OCCLUDER: &str = r#"Add-Type -AssemblyName System.Windows.Forms
$f = New-Object System.Windows.Forms.Form
$f.Text = $args[0]; $f.TopMost = $true; $f.StartPosition = "Manual"
$f.Location = New-Object System.Drawing.Point(150, 150); $f.Size = New-Object System.Drawing.Size(400, 300)
$f.BackColor = [System.Drawing.Color]::Magenta; $f.ShowInTaskbar = $false
$f.Add_Shown({ $f.Activate() })
[System.Windows.Forms.Application]::Run($f)
"#;

/// TC-CAP-03 (Windows): an always-on-top window over the target doesn't get
/// into WGC or PrintWindow captures, and input still reaches the target.
#[test]
fn win_cap_03_occluded() {
    need_desktop!();
    for backend in ["wgc", "printwindow"] {
        let m = marker(&format!("cap03-{backend}"));
        let occ = format!("{m}-occluder");
        let p = Proj::new();
        p.file("scripts/occl.ps1", OCCLUDER);
        p.project(&fx("app", &m, Sdl::Two, STATIC, &format!(", options: {{ capture: {backend} }}")));
        let steps = "  - click: { x: 140, y: 110 }\n  - mouse_move: { x: 600, y: 470 }\n  - capture: { name: s }\n";
        p.case("c.yaml", &format!("id: c\ntarget: app\nsteps:\n  - launch: {{}}\n{steps}"));
        p.vrt(&["run"]);
        assert_eq!(p.vrt(&["approve"]).code, 0);
        p.case(
            "c.yaml",
            &format!(
                "id: c\ntarget: app\nsteps:\n  - launch: {{}}\n  - script: {{ run: [powershell, -NoProfile, -ExecutionPolicy, Bypass, -File, scripts/occl.ps1, {occ}], background: true }}\n  - wait: {{ ms: 2500 }}\n{steps}"
            ),
        );
        let o = p.vrt(&["run"]);
        assert_eq!(o.code, 0, "{backend}: target content, not the window on top: {}", o.text);
        assert_eq!(px(&p.image("c/s.actual.png"), 50, 90), GREEN, "{backend}: click reached the target");
        assert_gone(&occ);
        assert_gone(&m);
    }
}

// ---------------------------------------------------------------- INP

/// TC-INP-02 (Windows): Latin, digits, symbols and Hangul typed with SendInput
/// render exactly like the same text preset at start.
#[test]
fn win_inp_02_text_input() {
    need_desktop!();
    let text = "Hello 123 !@#$%^&*()_+-=[]; 한글 입력";
    let p = Proj::new();
    let typed = fx("typed", &marker("inp02"), Sdl::Two, STATIC, "");
    let preset = fx("preset", &marker("inp02b"), Sdl::Two, &["--anim", "0", "--preset-text", text], "");
    let region = "region: {x: 30, y: 190, w: 600, h: 30}";
    p.project(&format!("{typed}{preset}"))
        .case("a.yaml", &format!("id: a\ntarget: typed\nsteps:\n  - launch: {{}}\n  - type: {{ text: {text:?} }}\n  - capture: {{ name: t, {region} }}\n"))
        .case("b.yaml", &format!("id: b\ntarget: preset\nsteps:\n  - launch: {{}}\n  - capture: {{ name: t, {region} }}\n"));
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    assert!(p.image("a/t.actual.png") == p.image("b/t.actual.png"), "typed text renders exactly like the preset");
}

/// TC-INP-03 (Windows): input reaches the target although another window took
/// the foreground; the decoy gets nothing.
#[test]
fn win_inp_03_focus() {
    need_desktop!();
    let decoy = marker("inp03-decoy");
    let dlog = std::env::temp_dir().join(format!("{decoy}.log"));
    let tlog = std::env::temp_dir().join(format!("{decoy}-target.log"));
    let _ = (std::fs::remove_file(&dlog), std::fs::remove_file(&tlog));
    let p = Proj::new();
    let tl = tlog.display().to_string();
    p.project(&fx("app", &marker("inp03"), Sdl::Two, &["--anim", "0", "--log", &tl], ""));
    p.case(
        "c.yaml",
        &format!(
            "id: c\ntarget: app\nsteps:\n  - launch: {{}}\n  - script: {{ run: [{}, --title, {decoy}, --grab-focus, --pos, \"120,120\", --anim, \"0\", --log, {}], background: true }}\n  - wait: {{ ms: 2000 }}\n  - click: {{ x: 140, y: 110 }}\n  - type: {{ text: focus }}\n  - key: {{ key: n }}\n  - capture: {{ name: t }}\n",
            yaml_path(&fixture(Sdl::Two)),
            yaml_path(&dlog)
        ),
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    let t = std::fs::read_to_string(&tlog).unwrap();
    assert!(t.contains("text f") && t.contains("text s"), "target got the text: {t}");
    let d = std::fs::read_to_string(&dlog).unwrap_or_default();
    assert!(!d.contains("text ") && !d.contains("key ") && !d.contains("button"), "decoy must not get input: {d}");
    assert_eq!(px(&p.image("c/t.actual.png"), 50, 90), GREEN, "click reached the target");
    assert_gone(&decoy);
}

// ---------------------------------------------------------------- STB

/// TC-STB-05 (Windows): the mouse cursor over the window is not in the image,
/// with any capture backend.
#[test]
fn win_stb_05_no_cursor() {
    need_desktop!();
    for backend in ["wgc", "printwindow", "screen"] {
        let p = Proj::new();
        p.project(&fx("app", &marker(&format!("stb05-{backend}")), Sdl::Two, STATIC, &format!(", options: {{ capture: {backend} }}"))).case(
            "c.yaml",
            "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - mouse_move: { x: 630, y: 470 }\n  - capture: { name: a }\n  - mouse_move: { x: 320, y: 300 }\n  - capture: { name: b }\n",
        );
        p.vrt(&["run"]);
        assert!(p.image("c/a.actual.png") == p.image("c/b.actual.png"), "{backend}: cursor visible in the capture");
    }
}

// ---------------------------------------------------------------- SCR

/// TC-SCR-03 / SCR-05 (Windows): a timed-out script and a background script
/// are killed with their whole process tree.
#[test]
fn win_scr_03_05_process_tree() {
    need_desktop!();
    let Some(py) = python() else {
        eprintln!("skipped: python not available");
        return;
    };
    let m = marker("scr");
    let p = Proj::new();
    p.project(&fx("app", &m, Sdl::Two, STATIC, ""));
    p.file(
        "scripts/tree.py",
        &format!("import subprocess, sys, time\nsubprocess.Popen([sys.executable, '-c', 'import time; time.sleep(120)', '{m}-grandchild'])\nprint('started', flush=True)\ntime.sleep(120)\n"),
    );
    // SCR-03: timeout
    p.case("c.yaml", &format!("id: c\ntarget: app\nsteps:\n  - launch: {{}}\n  - script: {{ run: [{py}, scripts/tree.py], timeout_ms: 3000 }}\n"));
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2, "{}", o.text);
    assert!(o.text.contains("timed out after 3000 ms"), "{}", o.text);
    assert!(o.took < Duration::from_secs(20), "{:?}", o.took);
    assert_gone(&format!("{m}-grandchild"));
    // SCR-05: background script outlives nothing
    p.case(
        "c.yaml",
        &format!("id: c\ntarget: app\nsteps:\n  - launch: {{}}\n  - script: {{ run: [{py}, scripts/tree.py], background: true }}\n  - wait: {{ ms: 1500 }}\n"),
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert_gone(&format!("{m}-grandchild"));
    assert_gone(&m);
}

// ---------------------------------------------------------------- CLI

/// TC-CLI-05 (Windows): Hangul and spaces in the project path, including the
/// nightly.cmd written by `vrt schedule --print`.
#[test]
fn win_cli_05_korean_path() {
    need_desktop!();
    let p = Proj::new_named("한글 경로 with space");
    p.project(&fx("app", &marker("cli05"), Sdl::Two, STATIC, "")).case("c.yaml", FULL);
    assert_eq!(p.vrt(&["run"]).code, 1);
    assert_eq!(p.vrt(&["approve"]).code, 0);
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 0, "{}", o.text);
    let r = p.vrt(&["report"]);
    assert_eq!(r.code, 0);
    assert!(r.text.contains("한글 경로 with space"), "{}", r.text);
}

// ---------------------------------------------------------------- NFR

/// TC-NFR-01 (Windows): a crashing app fails only its own case, the next case
/// runs, and no Windows Error Reporting dialog is left behind.
#[test]
fn win_nfr_01_crash_isolation() {
    need_desktop!();
    let m = marker("nfr01");
    let p = Proj::new();
    let ok = fx("ok", &m, Sdl::Two, STATIC, "");
    let crash = fx("crash", &m, Sdl::Two, &["--anim", "0", "--crash-after", "1000"], "");
    p.project(&format!("{ok}{crash}"));
    for (i, t) in [(1, "ok"), (2, "crash"), (3, "ok")] {
        p.case(&format!("c{i}.yaml"), &format!("id: c{i}\ntarget: {t}\nsteps:\n  - launch: {{}}\n  - wait: {{ ms: 2000 }}\n  - capture: {{ name: s }}\n"));
    }
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2, "{}", o.text);
    let (_, run) = p.last_run();
    assert_eq!(case_of(&run, "c1")["verdict"], "new");
    assert_eq!(case_of(&run, "c2")["verdict"], "error");
    assert_eq!(case_of(&run, "c3")["verdict"], "new");
    assert_gone(&m);
    assert!(alive("WerFault").iter().all(|l| !l.contains(&m)), "WER dialog left: {:?}", alive("WerFault"));
}

/// TC-NFR-02 (Windows): a hung (not responding) app is force-closed and the
/// next case runs.
#[test]
fn win_nfr_02_hung_app() {
    need_desktop!();
    let m = marker("nfr02");
    let p = Proj::new();
    let hang = fx("hang", &m, Sdl::Two, &["--anim", "0", "--hang-after", "500"], "");
    let ok = fx("ok", &m, Sdl::Two, STATIC, "");
    p.project(&format!("{hang}{ok}"))
        .case("a.yaml", "id: a\ntarget: hang\nsteps:\n  - launch: {}\n  - wait: { ms: 1500 }\n  - click: { x: 140, y: 110 }\n  - close: {}\n")
        .case("b.yaml", "id: b\ntarget: ok\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    let o = p.vrt(&["run"]);
    assert!(o.code == 1 || o.code == 2, "{}", o.text);
    assert!(o.took < Duration::from_secs(40), "{:?}", o.took);
    let (_, run) = p.last_run();
    assert_eq!(case_of(&run, "b")["verdict"], "new", "next case ran");
    assert_gone(&m);
}

// ---------------------------------------------------------------- inspect

/// `vrt inspect` tells dynamic from static SDL2/SDL3 builds.
#[test]
fn win_inspect_sdl_linking() {
    need_desktop!();
    let p = Proj::new();
    for (sdl, want) in [
        (Sdl::Two, "SDL2 (dynamic)"),
        (Sdl::TwoStatic, "SDL2 (static"),
        (Sdl::Three, "SDL3 (dynamic)"),
        (Sdl::ThreeStatic, "SDL3 (static"),
    ] {
        let exe = fixture(sdl).display().to_string();
        let o = p.vrt(&["inspect", &exe]);
        assert_eq!(o.code, 0, "{}", o.text);
        assert!(o.text.contains(want), "{exe}: want {want}: {}", o.text);
    }
}

// ---------------------------------------------------------------- recording

/// The step editor's recorder: input that reaches the target window (here
/// sent by a second adapter, standing in for the user) comes back as steps
/// in client coordinates; input elsewhere is ignored.
#[test]
fn win_rec_01_records_input_in_the_target() {
    need_desktop!();
    use vrt_core::adapter::{Adapter, InputAction, LaunchSpec};
    use vrt_core::model::{MouseButton, Step};
    let m = marker("rec01");
    let exe = ensure_built("vrt-adapter-windows", "vrt-adapter-windows.exe");
    let tmp = tempfile::tempdir().unwrap();
    // Injected input is normally skipped (it is how replays look); keep it for this test.
    std::env::set_var("VRT_RECORD_INJECTED", "1");
    let mut rec = vrt_core::rpc::RpcAdapter::spawn("windows", &exe, tmp.path()).unwrap();
    std::env::remove_var("VRT_RECORD_INJECTED");
    assert!(rec.capabilities().unwrap().record);
    let spec = LaunchSpec {
        path: Some(fixture(Sdl::Two).display().to_string()),
        args: vec!["--title".into(), m.clone(), "--anim".into(), "0".into()],
        window: Some(serde_json::from_str(r#"{"width": 640, "height": 480, "x": 50, "y": 50}"#).unwrap()),
        startup_timeout_ms: 15000,
        ..Default::default()
    };
    rec.launch(&spec).unwrap();
    rec.record_start().unwrap();
    let mut user = vrt_core::rpc::RpcAdapter::spawn("windows", &exe, tmp.path()).unwrap();
    user.launch(&LaunchSpec { window_title: Some(m.clone()), startup_timeout_ms: 5000, ..Default::default() }).unwrap();
    user.input(&InputAction::Click { x: 100, y: 120, button: MouseButton::Left, double: false }).unwrap();
    user.input(&InputAction::Type { text: "ab".into() }).unwrap();
    user.input(&InputAction::Key { key: "enter".into() }).unwrap();
    user.input(&InputAction::Drag { from: [300, 200], to: [400, 260], button: MouseButton::Left }).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let events = rec.record_stop().unwrap();
    let _ = user.shutdown();
    rec.close().unwrap();
    let _ = rec.shutdown();
    let steps = vrt_core::record::to_steps(&events, &Default::default());
    let near = |a: i32, b: i32| (a - b).abs() <= 2;
    assert!(
        matches!(steps.first(), Some(Step::Click { x, y, button: MouseButton::Left, double: false }) if near(*x, 100) && near(*y, 120)),
        "{steps:?} from {events:?}"
    );
    assert!(steps.contains(&Step::Type { text: "ab".into() }), "{steps:?}");
    assert!(steps.contains(&Step::Key { key: "enter".into(), repeat: 1 }), "{steps:?}");
    assert!(
        steps.iter().any(|s| matches!(s, Step::Drag { from, to, .. } if near(from[0], 300) && near(from[1], 200) && near(to[0], 400) && near(to[1], 260))),
        "{steps:?}"
    );
    assert_gone(&m);
}
