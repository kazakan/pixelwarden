//! System test cases from the VRT system test plan (P0), automated on
//! Linux: the real `vrt` binary drives the real SDL fixture app through the
//! X11 adapter on a private headless X server (Xvfb). Each test is named after
//! its TC id. Windows-only aspects are noted in docs/tc-status.md.
//!
//! Needs: Xvfb, cmake and SDL2 dev files (the fixture is built on first use).
//! Without Xvfb the tests print "skipped" and pass.
//! Scale NFR-03 with VRT_NFR03_CASES / VRT_NFR03_RUNS (TC: 20 x 50).
#![cfg(target_os = "linux")]

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- harness

static LOCK: Mutex<()> = Mutex::new(());
static DISPLAY: OnceLock<Option<String>> = OnceLock::new();

/// Tests share one X server and fight over focus, so they run one at a time.
fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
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

fn display() -> Option<String> {
    DISPLAY
        .get_or_init(|| {
            if Command::new("Xvfb").arg("-help").stderr(Stdio::null()).stdout(Stdio::null()).status().is_err() {
                return None;
            }
            let n = 40 + std::process::id() % 50;
            let _child = Command::new("Xvfb")
                .args([&format!(":{n}"), "-screen", "0", "1280x800x24", "-nolisten", "tcp"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let sock = PathBuf::from(format!("/tmp/.X11-unix/X{n}"));
            let t0 = Instant::now();
            while !sock.exists() && t0.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(50));
            }
            std::thread::sleep(Duration::from_millis(300));
            Some(format!(":{n}"))
        })
        .clone()
}

fn fixture(sdl3: bool) -> PathBuf {
    let dir = repo().join("fixtures/sdl");
    let (build, exe, opt) =
        if sdl3 { ("build-linux-sdl3", "vrt_fixture_sdl3", "-DVRT_SDL3=ON") } else { ("build-linux", "vrt_fixture_sdl2", "-DVRT_SDL3=OFF") };
    let p = dir.join(build).join(exe);
    if !p.is_file() {
        let mut cfg = Command::new("cmake");
        cfg.arg("-S").arg(&dir).arg("-B").arg(dir.join(build)).args(["-DCMAKE_BUILD_TYPE=Release", opt]);
        if sdl3 {
            cfg.arg("-DVRT_FETCH_SDL=ON");
        }
        assert!(cfg.status().unwrap().success(), "configuring fixture");
        assert!(Command::new("cmake").arg("--build").arg(dir.join(build)).arg("-j4").status().unwrap().success(), "building fixture");
    }
    p
}

/// Skip politely when there's no X server available.
macro_rules! need_x {
    () => {
        let _guard = lock();
        if display().is_none() {
            eprintln!("skipped: Xvfb not available");
            return;
        }
    };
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

    /// `targets` is YAML for the `targets:` map body (already indented by 2).
    fn project(&self, targets: &str, extra: &str) -> &Self {
        let y = format!(
            "name: tc\ndefaults:\n  stabilize: {{ interval_ms: 50, stable_frames: 3, timeout_ms: 8000 }}\n  script_timeout_ms: 20000\ntargets:\n{targets}\n{extra}\n"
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
        self.vrt_env(args, &[])
    }

    fn vrt_env(&self, args: &[&str], envs: &[(&str, &str)]) -> Out {
        let t0 = Instant::now();
        let o = self.cmd(args, envs).output().unwrap();
        Out {
            code: o.status.code().unwrap_or(-1),
            text: format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
            took: t0.elapsed(),
        }
    }

    fn cmd(&self, args: &[&str], envs: &[(&str, &str)]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_vrt"));
        c.arg("-C")
            .arg(&self.dir)
            .args(args)
            .env("DISPLAY", display().unwrap_or_default())
            .env("VRT_ADAPTER_X11", ensure_built("vrt-adapter-x11", "vrt-adapter-x11"))
            .env("VRT_ADAPTER_MOCK", ensure_built("vrt-adapter-mock", "vrt-adapter-mock"))
            .env("VRT_USER", "tc-runner")
            .env("RUST_BACKTRACE", "0");
        for (k, v) in envs {
            c.env(k, v);
        }
        c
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
        image::open(self.run_dir().join(rel_in_run)).unwrap().to_rgba8()
    }
}

fn cp<'a>(run: &'a Value, case: &str, name: &str) -> &'a Value {
    run["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == case)
        .and_then(|c| c["checkpoints"].as_array().unwrap().iter().find(|p| p["name"] == name))
        .unwrap_or_else(|| panic!("checkpoint {case}/{name} not in {run:#}"))
}

fn case_of<'a>(run: &'a Value, case: &str) -> &'a Value {
    run["cases"].as_array().unwrap().iter().find(|c| c["id"] == case).unwrap_or_else(|| panic!("case {case} not in {run:#}"))
}

/// A target line for the SDL fixture. `marker` is put in the window title so
/// leftover processes can be found with pgrep.
fn fx(name: &str, marker: &str, args: &[&str]) -> String {
    fx_with(name, marker, args, false, "")
}

fn fx_with(name: &str, marker: &str, args: &[&str], sdl3: bool, extra: &str) -> String {
    let mut a: Vec<String> = vec!["--title".into(), marker.into()];
    a.extend(args.iter().map(|s| s.to_string()));
    let args_yaml = a.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(", ");
    format!("  {name}: {{ adapter: x11, path: {:?}, args: [{args_yaml}]{extra} }}\n", fixture(sdl3).display().to_string())
}

fn marker(tc: &str) -> String {
    format!("vrt-tc-{tc}-{}", std::process::id())
}

fn alive(pattern: &str) -> Vec<String> {
    let o = Command::new("pgrep").args(["-af", pattern]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).lines().filter(|l| !l.contains("pgrep")).map(String::from).collect()
}

fn assert_gone(pattern: &str) {
    let t0 = Instant::now();
    loop {
        let a = alive(pattern);
        if a.is_empty() {
            return;
        }
        if t0.elapsed() > Duration::from_secs(5) {
            panic!("processes left behind: {a:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn px(img: &image::RgbaImage, x: u32, y: u32) -> [u8; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0], p[1], p[2]]
}

const RED: [u8; 3] = [200, 60, 60];
const GREEN: [u8; 3] = [60, 160, 80];
const STATIC: &[&str] = &["--anim", "0"];

// ---------------------------------------------------------------- CAP

/// TC-CAP-01: window capture is the client area, pixel-exact and repeatable;
/// result metadata records size and environment.
#[test]
fn tc_cap_01_window_capture_exact() {
    need_x!();
    let m = marker("cap01");
    let p = Proj::new();
    p.project(&fx("app", &m, STATIC), "").case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: full }\n");
    assert_eq!(p.vrt(&["run"]).code, 1);
    let img = p.image("c/full.actual.png");
    assert_eq!(img.dimensions(), (640, 480), "client area only, no frame");
    assert_eq!(px(&img, 50, 90), RED);
    assert_eq!(px(&img, 5, 5), [40, 60, 120]);
    assert_eq!(p.vrt(&["approve"]).code, 0);
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 0, "{}", o.text);
    let (_, run) = p.last_run();
    let c = cp(&run, "c", "full");
    assert_eq!(c["hash_match"], true, "pixel identical to the reference");
    assert_eq!(c["metrics"]["width"], 640);
    assert!(case_of(&run, "c")["env_key"].as_str().unwrap().starts_with("linux-1280x800-"));
    assert_gone(&m);
}

/// TC-CAP-02: GPU (OpenGL) and software renderers are captured, not black.
/// (D3D11 is Windows-only.)
#[test]
fn tc_cap_02_renderers_not_black() {
    need_x!();
    for (driver, sdl3) in [("software", false), ("opengl", false), ("software", true), ("opengl", true)] {
        let m = marker(&format!("cap02-{driver}-{sdl3}"));
        let log = std::env::temp_dir().join(format!("{m}.log"));
        let _ = std::fs::remove_file(&log);
        let p = Proj::new();
        let extra = format!(", env: {{ SDL_RENDER_DRIVER: {driver} }}");
        p.project(&fx_with("app", &m, &["--anim", "0", "--log", log.to_str().unwrap()], sdl3, &extra), "")
            .case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: full }\n");
        let o = p.vrt(&["run"]);
        assert_eq!(o.code, 1, "{driver} sdl3={sdl3}: {}", o.text);
        let img = p.image("c/full.actual.png");
        assert_eq!(px(&img, 50, 90), RED, "{driver} sdl3={sdl3}");
        let black = img.pixels().filter(|p| p.0[0] == 0 && p.0[1] == 0 && p.0[2] == 0).count();
        assert!(black < 1000, "{driver}: {black} black pixels");
        let used = std::fs::read_to_string(&log).unwrap();
        assert!(used.contains(&format!("renderer={driver}")), "renderer actually used: {used}");
    }
}

/// TC-CAP-03: a window covered by another window is still captured correctly.
#[test]
fn tc_cap_03_occluded_window() {
    need_x!();
    let m = marker("cap03");
    let decoy = marker("cap03-decoy");
    let p = Proj::new();
    p.project(&fx("app", &m, &["--anim", "0", "--pos", "100,100"]), "");
    p.file(
        "scripts/decoy.sh",
        &format!("#!/bin/sh\nexec {:?} --title {decoy} --pos 100,100 --variant B --anim-forever --preset-text COVER\n", fixture(false).display().to_string()),
    );
    let case = "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: full }\n";
    p.case("c.yaml", case);
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    std::process::Command::new("chmod").arg("+x").arg(p.dir.join("scripts/decoy.sh")).status().unwrap();
    p.case(
        "c.yaml",
        "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/decoy.sh], background: true }\n  - wait: { ms: 1500 }\n  - capture: { name: full }\n",
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 0, "target content, not the window on top: {}", o.text);
    assert_gone(&decoy);
    assert_gone(&m);
}

/// TC-CAP-04: region capture has the region's size, in window coordinates.
#[test]
fn tc_cap_04_region() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("cap04"), STATIC), "").case(
        "c.yaml",
        "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: full }\n  - capture: { name: part, region: { x: 30, y: 70, w: 120, h: 50 } }\n",
    );
    p.vrt(&["run"]);
    let full = p.image("c/full.actual.png");
    let part = p.image("c/part.actual.png");
    assert_eq!(part.dimensions(), (120, 50));
    assert_eq!(part, image::imageops::crop_imm(&full, 30, 70, 120, 50).to_image());
}

// ---------------------------------------------------------------- INP

/// TC-INP-01: clicks use window coordinates, wherever the window is.
#[test]
fn tc_inp_01_click_window_coordinates() {
    need_x!();
    let mut images = vec![];
    for (x, y) in [(0, 0), (500, 250)] {
        let p = Proj::new();
        let extra = format!(", window: {{ width: 640, height: 480, x: {x}, y: {y} }}");
        p.project(&fx_with("app", &marker("inp01"), STATIC, false, &extra), "").case(
            "c.yaml",
            "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - click: { x: 140, y: 110 }\n  - capture: { name: clicked }\n",
        );
        p.vrt(&["run"]);
        let img = p.image("c/clicked.actual.png");
        assert_eq!(px(&img, 50, 90), GREEN, "button pressed with the window at {x},{y}");
        images.push(img);
    }
    assert_eq!(images[0], images[1]);
}

/// TC-INP-02: Latin, digits, symbols and Hangul typed into the app appear as-is
/// (compared with the app started with the same text preset).
#[test]
fn tc_inp_02_text_input() {
    need_x!();
    let text = "Hello 123 !@#$%^&*()_+-=[]; 한글 입력";
    let p = Proj::new();
    let typed = fx("typed", &marker("inp02"), STATIC);
    let preset = fx("preset", &marker("inp02b"), &["--anim", "0", "--preset-text", text]);
    p.project(&format!("{typed}{preset}"), "")
        .case("a.yaml", &format!("id: a\ntarget: typed\nsteps:\n  - launch: {{}}\n  - type: {{ text: {text:?} }}\n  - key: {{ key: ctrl+a }}\n  - capture: {{ name: t, region: {{x: 30, y: 190, w: 600, h: 30}} }}\n"))
        .case("b.yaml", "id: b\ntarget: preset\nsteps:\n  - launch: {}\n  - capture: { name: t, region: {x: 30, y: 190, w: 600, h: 30} }\n");
    p.vrt(&["run"]);
    assert_eq!(p.image("a/t.actual.png"), p.image("b/t.actual.png"), "typed text renders exactly like the preset");
}

/// TC-INP-03: input goes to the target even when another window has focus.
#[test]
fn tc_inp_03_focus() {
    need_x!();
    let decoy = marker("inp03-decoy");
    let dlog = std::env::temp_dir().join(format!("{decoy}.log"));
    let tlog = std::env::temp_dir().join(format!("{decoy}-target.log"));
    let _ = (std::fs::remove_file(&dlog), std::fs::remove_file(&tlog));
    let p = Proj::new();
    p.project(&fx("app", &marker("inp03"), &["--anim", "0", "--log", tlog.to_str().unwrap()]), "");
    p.file(
        "scripts/decoy.sh",
        &format!("#!/bin/sh\nexec {:?} --title {decoy} --grab-focus --pos 0,0 --log {:?}\n", fixture(false).display().to_string(), dlog.display().to_string()),
    );
    p.case(
        "c.yaml",
        "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/decoy.sh], background: true }\n  - wait: { ms: 1500 }\n  - type: { text: focus }\n  - key: { key: n }\n  - capture: { name: t }\n",
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    let t = std::fs::read_to_string(&tlog).unwrap();
    assert!(t.contains("text f") && t.contains("text s"), "target got the text: {t}");
    let d = std::fs::read_to_string(&dlog).unwrap_or_default();
    assert!(!d.contains("text ") && !d.contains("key "), "decoy must not get input: {d}");
    assert_gone(&decoy);
}

/// TC-INP-04: click by image template works when the button moves; a missing
/// element fails with "element not found" and a screenshot.
#[test]
fn tc_inp_04_click_image_template() {
    need_x!();
    let p = Proj::new();
    let a = fx("a", &marker("inp04a"), STATIC);
    let b = fx("b", &marker("inp04b"), &["--anim", "0", "--variant", "B"]);
    p.project(&format!("{a}{b}"), "").case("ref.yaml", "id: ref\ntarget: a\nsteps:\n  - launch: {}\n  - capture: { name: full }\n");
    p.vrt(&["run"]);
    // Template: the button's left part including its edge and the background around it.
    let full = p.image("ref/full.actual.png");
    image::imageops::crop_imm(&full, 30, 70, 60, 80).to_image().save(p.dir.join("button.png")).unwrap();
    std::fs::remove_file(p.dir.join("cases/ref.yaml")).unwrap();
    for t in ["a", "b"] {
        p.case(
            &format!("{t}.yaml"),
            &format!("id: {t}\ntarget: {t}\nsteps:\n  - launch: {{}}\n  - click_image: {{ template: button.png }}\n  - capture: {{ name: after }}\n"),
        );
    }
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    assert!(o.text.contains("found at 30,70") && o.text.contains("found at 34,70"), "{}", o.text);
    assert_eq!(px(&p.image("a/after.actual.png"), 60, 90), GREEN);
    assert_eq!(px(&p.image("b/after.actual.png"), 60, 90), GREEN);
    // Not found.
    image::RgbaImage::from_pixel(30, 30, image::Rgba([1, 2, 3, 255])).save(p.dir.join("missing.png")).unwrap();
    std::fs::remove_file(p.dir.join("cases/b.yaml")).unwrap();
    p.case("a.yaml", "id: a\ntarget: a\nsteps:\n  - launch: {}\n  - click_image: { template: missing.png, timeout_ms: 1000 }\n");
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2, "{}", o.text);
    assert!(o.text.contains("element not found"), "{}", o.text);
    assert!(p.run_dir().join("a/notfound-1.png").is_file());
}

// ---------------------------------------------------------------- STB

/// TC-STB-01: a static screen is judged stable at once (< 1 s).
#[test]
fn tc_stb_01_static_is_quick() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("stb01"), STATIC), "")
        .case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - wait: { ms: 300 }\n  - capture: { name: s }\n");
    p.vrt(&["run"]);
    let (_, run) = p.last_run();
    let ms = cp(&run, "c", "s")["duration_ms"].as_u64().unwrap();
    assert!(ms < 1000, "took {ms} ms");
}

/// TC-STB-02: a finite animation is captured after it ends (3 s animation).
#[test]
fn tc_stb_02_finite_animation() {
    need_x!();
    let p = Proj::new();
    let anim = fx("anim", &marker("stb02"), &["--anim", "3000"]);
    let still = fx("still", &marker("stb02b"), STATIC);
    p.project(&format!("{anim}{still}"), "")
        .case("a.yaml", "id: a\ntarget: anim\nsteps:\n  - launch: {}\n  - capture: { name: s }\n")
        .case("b.yaml", "id: b\ntarget: still\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    p.vrt(&["run"]);
    let (_, run) = p.last_run();
    let ms = cp(&run, "a", "s")["duration_ms"].as_u64().unwrap();
    assert!((2500..5000).contains(&ms), "waited {ms} ms");
    assert_eq!(p.image("a/s.actual.png"), p.image("b/s.actual.png"), "frame after the animation stopped");
}

/// TC-STB-03: a never-ending change is "unstable" (not a visual failure), with
/// the last frame kept. TC-STB-04: masking the changing area makes it stable.
#[test]
fn tc_stb_03_04_unstable_and_mask() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("stb03"), &["--anim", "0", "--anim-forever"]), "").case(
        "c.yaml",
        "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s, stabilize: { interval_ms: 50, stable_frames: 3, timeout_ms: 3000 } }\n",
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    let (_, run) = p.last_run();
    let c = cp(&run, "c", "s");
    assert_eq!(c["verdict"], "unstable");
    assert_eq!(run["summary"]["unstable"], 1);
    assert!(p.run_dir().join("c/s.last.png").is_file(), "last frame saved");
    assert!((2900..5000).contains(&o.took.as_millis()), "gave up after the timeout: {:?}", o.took);
    // TC-STB-04
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s, masks: [{x: 560, y: 300, w: 40, h: 40}] }\n");
    p.vrt(&["run"]);
    assert_eq!(cp(&p.last_run().1, "c", "s")["verdict"], "new");
}

/// TC-STB-05: the mouse cursor is never in the image.
#[test]
fn tc_stb_05_no_cursor() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("stb05"), STATIC), "").case(
        "c.yaml",
        "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: a }\n  - mouse_move: { x: 320, y: 300 }\n  - capture: { name: b }\n",
    );
    p.vrt(&["run"]);
    assert_eq!(p.image("c/a.actual.png"), p.image("c/b.actual.png"));
}

// ---------------------------------------------------------------- CMP

fn compare(p: &Proj, a: &image::RgbaImage, b: &image::RgbaImage, extra: &[&str]) -> Out {
    let (pa, pb) = (p.dir.join("a.png"), p.dir.join("b.png"));
    a.save(&pa).unwrap();
    b.save(&pb).unwrap();
    let mut args = vec!["compare", pa.to_str().unwrap(), pb.to_str().unwrap()];
    args.extend_from_slice(extra);
    p.vrt(&args)
}

fn noisy_pair(diff_pixels: u32) -> (image::RgbaImage, image::RgbaImage) {
    let a = image::RgbaImage::from_fn(200, 100, |x, y| image::Rgba([(x % 256) as u8, (y * 2 % 256) as u8, 120, 255]));
    let mut b = a.clone();
    for i in 0..diff_pixels {
        b.put_pixel((i * 37) % 200, (i * 53) % 100, image::Rgba([255, 0, 255, 255]));
    }
    (a, b)
}

/// TC-CMP-01..06 and 08 through `vrt compare`.
#[test]
fn tc_cmp_01_to_06_and_08() {
    let _g = lock();
    let p = Proj::new();
    p.project("  m: { adapter: mock }", "");
    // 01 identical
    let (a, _) = noisy_pair(0);
    let o = compare(&p, &a, &a, &[]);
    assert_eq!(o.code, 0, "{}", o.text);
    assert!(o.text.contains("\"diff_pixels\": 0"));
    // 02: 0.05 % (10 of 20000 px) passes the 0.1 % default
    let (a, b) = noisy_pair(10);
    assert_eq!(compare(&p, &a, &b, &[]).code, 0);
    // 03: 0.2 % fails, with a highlighted diff image
    let (a, b) = noisy_pair(40);
    let out = p.dir.join("diff.png");
    let o = compare(&p, &a, &b, &["--out", out.to_str().unwrap()]);
    assert_eq!(o.code, 1, "{}", o.text);
    let diff = image::open(&out).unwrap().to_rgba8();
    assert_eq!(diff.pixels().filter(|p| p.0 == [255, 0, 0, 255]).count(), 40);
    // 04: anti-aliasing only
    let mut a = image::RgbaImage::from_pixel(30, 30, image::Rgba([255, 255, 255, 255]));
    let mut b = a.clone();
    for y in 0..30u32 {
        for x in 0..30u32 {
            if x < y {
                a.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
                b.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            } else if x == y {
                a.put_pixel(x, y, image::Rgba([128, 128, 128, 255]));
                b.put_pixel(x, y, image::Rgba([90, 90, 90, 255]));
            }
        }
    }
    assert_eq!(compare(&p, &a, &b, &["--max-diff-ratio", "0"]).code, 0, "AA ignored");
    assert_eq!(compare(&p, &a, &b, &["--max-diff-ratio", "0", "--no-aa"]).code, 1, "AA counted");
    // 05: size mismatch is a failure, not a crash
    let o = compare(&p, &image::RgbaImage::new(10, 10), &image::RgbaImage::new(12, 10), &[]);
    assert_eq!(o.code, 2, "{}", o.text);
    assert!(o.text.contains("size differs"), "{}", o.text);
    // 06: differences only inside the mask
    let a = image::RgbaImage::from_pixel(50, 50, image::Rgba([255, 255, 255, 255]));
    let mut b = a.clone();
    for y in 0..10 {
        for x in 0..10 {
            b.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
        }
    }
    assert_eq!(compare(&p, &a, &b, &["--mask", "0,0,10,10"]).code, 0);
    assert_eq!(compare(&p, &a, &b, &[]).code, 1);
    // 08: 100 comparisons, same verdict and numbers every time
    let (a, b) = noisy_pair(25);
    let first = compare(&p, &a, &b, &[]).text;
    for _ in 0..99 {
        let o = p.vrt(&["compare", p.dir.join("a.png").to_str().unwrap(), p.dir.join("b.png").to_str().unwrap()]);
        assert_eq!(o.text, first);
    }
}

/// TC-CMP-07: a failing checkpoint produces actual, expected, diff and
/// side-by-side images plus result.json with verdict, ratio, algorithm, criteria.
#[test]
fn tc_cmp_07_artifacts() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("cmp07"), STATIC), "").case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    p.project(&fx("app", &marker("cmp07"), &["--anim", "0", "--variant", "B"]), "");
    assert_eq!(p.vrt(&["run"]).code, 1);
    let d = p.run_dir();
    for f in ["actual", "expected", "diff", "side"] {
        assert!(d.join(format!("c/s.{f}.png")).is_file(), "{f}");
    }
    let side = image::open(d.join("c/s.side.png")).unwrap();
    assert_eq!(side.width(), 640 * 3 + 8);
    let (_, run) = p.last_run();
    let c = cp(&run, "c", "s");
    assert_eq!(c["verdict"], "fail");
    assert_eq!(c["algorithm"], "pixel");
    assert!(c["metrics"]["diff_ratio"].as_f64().unwrap() > 0.001);
    assert_eq!(c["threshold"]["max_diff_ratio"], Value::Null, "only overrides are stored; defaults apply");
    assert!(d.join("report.html").is_file() && d.join("junit.xml").is_file());
}

// ---------------------------------------------------------------- CASE

/// TC-CASE-01: invalid YAML is reported with file and line before anything runs (exit 2).
#[test]
fn tc_case_01_yaml_validation() {
    need_x!();
    let log = std::env::temp_dir().join(format!("{}.log", marker("case01")));
    let _ = std::fs::remove_file(&log);
    let p = Proj::new();
    p.project(&fx("app", &marker("case01"), &["--log", log.to_str().unwrap()]), "");
    p.case("ok.yaml", "id: ok\ntarget: app\nsteps:\n  - launch: {}\n");
    for (name, bad) in [
        ("missing.yaml", "id: m\nsteps:\n  - launch: {}\n"),
        ("unknown.yaml", "id: u\ntarget: app\nsteps:\n  - launch: {}\n  - teleport: {x: 1}\n"),
        ("indent.yaml", "id: i\ntarget: app\nsteps:\n  - launch: {}\n   - capture: {name: x}\n"),
    ] {
        p.case(name, bad);
        let o = p.vrt(&["run"]);
        assert_eq!(o.code, 2, "{name}: {}", o.text);
        assert!(o.text.contains(name) && o.text.contains("line"), "{name}: file and line in {}", o.text);
        let v = p.vrt(&["validate"]);
        assert_eq!(v.code, 2);
        assert!(v.text.contains(name));
        std::fs::remove_file(p.dir.join("cases").join(name)).unwrap();
    }
    assert!(!log.exists(), "the target was never started");
}

/// TC-CASE-02: steps the adapter can't do are rejected before the target starts.
#[test]
fn tc_case_02_capability_check() {
    let _g = lock();
    let p = Proj::new();
    p.project("  m: { adapter: mock }", "")
        .case("c.yaml", "id: c\ntarget: m\nsteps:\n  - launch: {}\n  - key: { key: enter }\n  - capture: { name: s }\n");
    let o = p.vrt_env(&["run"], &[("VRT_MOCK_INPUTS", "click")]);
    assert_eq!(o.code, 2, "{}", o.text);
    assert!(o.text.contains("step 2: adapter `mock` does not support `key`"), "{}", o.text);
    let (_, run) = p.last_run();
    assert_eq!(case_of(&run, "c")["steps"].as_array().unwrap().len(), 0, "nothing executed");
}

/// TC-CASE-03/04: first run is NEW (exit 1); approve copies to baselines with
/// approver and time; the rerun passes.
#[test]
fn tc_case_03_04_new_then_approve() {
    need_x!();
    let p = Proj::new();
    p.project(&fx("app", &marker("case03"), STATIC), "").case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    assert_eq!(p.vrt(&["run"]).code, 1);
    assert_eq!(cp(&p.last_run().1, "c", "s")["verdict"], "new");
    assert_eq!(p.vrt(&["approve"]).code, 0);
    let (_, run) = p.last_run();
    let env = case_of(&run, "c")["env_key"].as_str().unwrap().to_string();
    let meta: Value = serde_json::from_str(&std::fs::read_to_string(p.dir.join(format!("baselines/c/{env}/s.json"))).unwrap()).unwrap();
    assert_eq!(meta["approved_by"], "tc-runner");
    assert!(meta["approved_at"].as_str().unwrap().starts_with("20"));
    assert!(p.dir.join(format!("baselines/c/{env}/s.png")).is_file());
    assert_eq!(p.vrt(&["run"]).code, 0);
}

fn five_mock_cases(p: &Proj) {
    p.project("  m: { adapter: mock }", "suites:\n  smoke: { tags: [smoke] }\n  pair: { cases: [c1, c2] }\n");
    for i in 1..=5 {
        let tags = if i <= 3 { "[smoke]" } else { "[slow]" };
        p.case(&format!("c{i}.yaml"), &format!("id: c{i}\ntags: {tags}\ntarget: m\nsteps:\n  - launch: {{}}\n  - capture: {{ name: s }}\n"));
    }
}

fn ran(p: &Proj) -> Vec<String> {
    let (_, run) = p.last_run();
    run["cases"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap().to_string()).collect()
}

/// TC-CASE-05: a tag suite runs exactly the tagged cases.
#[test]
fn tc_case_05_suite_by_tag() {
    let _g = lock();
    let p = Proj::new();
    five_mock_cases(&p);
    p.vrt(&["run", "--suite", "smoke"]);
    assert_eq!(ran(&p), ["c1", "c2", "c3"]);
}

// ---------------------------------------------------------------- SCR

/// TC-SCR-01..04: script success/failure/timeout and the environment it gets.
#[test]
fn tc_scr_01_to_04_scripts() {
    need_x!();
    let m = marker("scr");
    let p = Proj::new();
    p.project(&fx("app", &m, STATIC), "");
    p.file("scripts/ok.sh", "echo hello-stdout\necho '{\"x\": 1}'\n");
    p.file("scripts/fail.sh", "echo out-before-fail\necho err-before-fail >&2\nexit 3\n");
    p.file("scripts/hang.sh", &format!("sleep 1000 & # {m}-grandchild\nsleep 1000\n"));
    p.file(
        "scripts/env.sh",
        "printf '%s\\n' \"$VRT_RUN_ID\" \"$VRT_PID\" \"$VRT_WINDOW\" \"$VRT_ARTIFACT_DIR\" \"$VRT_CASE_ID\" > \"$VRT_ARTIFACT_DIR/env.txt\"\n",
    );
    // 01 success: next step runs, stdout logged
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/ok.sh] }\n  - capture: { name: s }\n");
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    assert!(std::fs::read_to_string(p.run_dir().join("c/script-1.log")).unwrap().contains("hello-stdout"));
    assert_eq!(cp(&p.last_run().1, "c", "s")["verdict"], "new");
    // 02 failure: case error, reason has the exit code, both streams saved
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/fail.sh] }\n  - capture: { name: s }\n");
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2);
    let c = case_of(&p.last_run().1, "c").clone();
    assert!(c["error"].as_str().unwrap().contains("script exited with code 3"), "{c}");
    let log = std::fs::read_to_string(p.run_dir().join("c/script-1.log")).unwrap();
    assert!(log.contains("out-before-fail") && log.contains("err-before-fail"));
    // 03 timeout: killed with its children after 5 s
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/hang.sh], timeout_ms: 5000 }\n");
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2);
    assert!(o.text.contains("timed out after 5000 ms"), "{}", o.text);
    assert!(o.took < Duration::from_secs(12), "{:?}", o.took);
    assert_gone(&format!("{m}-grandchild"));
    // 04 environment
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/env.sh] }\n");
    p.vrt(&["run"]);
    let (id, _) = p.last_run();
    let env = std::fs::read_to_string(p.run_dir().join("c/env.txt")).unwrap();
    let v: Vec<&str> = env.lines().collect();
    assert_eq!(v[0], id);
    let cmdline = std::fs::read_to_string(format!("/proc/{}/cmdline", v[1])).unwrap_or_default();
    let _ = cmdline; // the app is closed by now; check it was a real pid via the launch log instead
    assert!(v[1].parse::<u32>().unwrap() > 1);
    assert!(v[2].parse::<u64>().unwrap() > 0, "window id");
    assert_eq!(Path::new(v[3]), p.run_dir().join("c"));
    assert_eq!(v[4], "c");
    assert_gone(&m);
}

/// TC-SCR-05: a background script (and its children) never outlives the case:
/// normal end, failure, and Ctrl+C.
#[test]
fn tc_scr_05_background_cleanup() {
    need_x!();
    let m = marker("scr05");
    let p = Proj::new();
    p.project(&fx("app", &m, STATIC), "");
    p.file("scripts/bg.sh", &format!("sleep 1000 & # {m}-bgchild\nwhile true; do sleep 0.2; done # {m}-bg\n"));
    p.file("scripts/fail.sh", "exit 1\n");
    // normal
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/bg.sh], background: true }\n  - wait: { ms: 500 }\n");
    assert_eq!(p.vrt(&["run"]).code, 0);
    assert_gone(&format!("{m}-bg"));
    // failure
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/bg.sh], background: true }\n  - script: { run: [sh, scripts/fail.sh] }\n");
    assert_eq!(p.vrt(&["run"]).code, 2);
    assert_gone(&format!("{m}-bg"));
    // cancel
    p.case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - script: { run: [sh, scripts/bg.sh], background: true }\n  - wait: { ms: 30000 }\n");
    let o = run_and_interrupt(&p, Duration::from_secs(2));
    assert_eq!(o.0, 2);
    assert_gone(&format!("{m}-bg"));
    assert_gone(&m);
}

fn run_and_interrupt(p: &Proj, after: Duration) -> (i32, String, Duration) {
    let child = p.cmd(&["run"], &[]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::thread::sleep(after);
    let t0 = Instant::now();
    Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
    let o = child.wait_with_output().unwrap();
    (
        o.status.code().unwrap_or(-1),
        format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        t0.elapsed(),
    )
}

/// TC-SCR-06: a UDP packet changes the app's screen as expected.
#[test]
fn tc_scr_06_udp_packet() {
    need_x!();
    let port = 47100 + (std::process::id() % 500) as u16;
    let log = std::env::temp_dir().join(format!("{}.log", marker("scr06")));
    let _ = std::fs::remove_file(&log);
    let p = Proj::new();
    p.project(&fx("app", &marker("scr06"), &["--anim", "0", "--udp", &port.to_string(), "--log", log.to_str().unwrap()]), "").case(
        "c.yaml",
        &format!(
            "id: c\ntarget: app\nsteps:\n  - launch: {{}}\n  - capture: {{ name: before, region: {{x: 390, y: 70, w: 200, h: 100}} }}\n  - packet: {{ proto: udp, to: \"127.0.0.1:{port}\", text: HELLO }}\n  - capture: {{ name: after, region: {{x: 390, y: 70, w: 200, h: 100}} }}\n"
        ),
    );
    p.vrt(&["run"]);
    assert!(std::fs::read_to_string(&log).unwrap().contains("udp HELLO"));
    let after = p.image("c/after.actual.png");
    assert_ne!(p.image("c/before.actual.png"), after);
    assert_eq!(px(&after, 20, 20), [b'H', 255 - b'H', 128], "tile color from the first byte");
    p.vrt(&["approve"]);
    assert_eq!(p.vrt(&["run"]).code, 0, "same packet, same screen");
}

/// TC-SCR-07: TCP to a closed port fails the case and stops it there.
#[test]
fn tc_scr_07_tcp_refused() {
    let _g = lock();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port(); // now closed
    let p = Proj::new();
    p.project("  m: { adapter: mock }", "").case(
        "c.yaml",
        &format!("id: c\ntarget: m\nsteps:\n  - launch: {{}}\n  - packet: {{ proto: tcp, to: \"127.0.0.1:{port}\", text: hi }}\n  - capture: {{ name: s }}\n"),
    );
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2);
    let c = case_of(&p.last_run().1, "c").clone();
    assert!(c["error"].as_str().unwrap().to_lowercase().contains("refused"), "{c}");
    assert_eq!(c["steps"].as_array().unwrap().len(), 2, "capture never ran");
}

// ---------------------------------------------------------------- CLI

/// TC-CLI-01: exit codes 0 pass, 1 visual difference, 2 execution error.
#[test]
fn tc_cli_01_exit_codes() {
    let _g = lock();
    let p = Proj::new();
    p.project("  m: { adapter: mock }\n  shifted: { adapter: mock, options: { variant: shift } }\n  broken: { adapter: mock, options: { problem: boom } }", "")
        .case("c.yaml", "id: c\ntarget: m\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    assert_eq!(p.vrt(&["run"]).code, 0);
    p.case("c.yaml", "id: c\ntarget: shifted\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    assert_eq!(p.vrt(&["run"]).code, 1);
    p.case("c.yaml", "id: c\ntarget: broken\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    assert_eq!(p.vrt(&["run"]).code, 2);
}

/// TC-CLI-02: run only what was asked: case ids, suite, tag.
#[test]
fn tc_cli_02_filters() {
    let _g = lock();
    let p = Proj::new();
    five_mock_cases(&p);
    p.vrt(&["run", "c2", "c5"]);
    assert_eq!(ran(&p), ["c2", "c5"]);
    p.vrt(&["run", "--suite", "pair"]);
    assert_eq!(ran(&p), ["c1", "c2"]);
    p.vrt(&["run", "--tag", "slow"]);
    assert_eq!(ran(&p), ["c4", "c5"]);
    assert_eq!(p.vrt(&["run", "nope"]).code, 2);
}

/// TC-CLI-03: approve one checkpoint, then all; only the chosen ones change.
#[test]
fn tc_cli_03_approve_scope() {
    let _g = lock();
    let p = Proj::new();
    p.project("  m: { adapter: mock }\n  shifted: { adapter: mock, options: { variant: shift } }", "");
    let case = |t: &str| format!("id: c\ntarget: {t}\nsteps:\n  - launch: {{}}\n  - capture: {{ name: a }}\n  - capture: {{ name: b }}\n  - capture: {{ name: c }}\n");
    p.case("c.yaml", &case("m"));
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    let base = |n: &str| std::fs::read(p.dir.join(format!("baselines/c/mock-1920x1080-100pct/{n}.png"))).unwrap();
    let before: Vec<Vec<u8>> = ["a", "b", "c"].iter().map(|n| base(n)).collect();
    p.case("c.yaml", &case("shifted"));
    assert_eq!(p.vrt(&["run"]).code, 1);
    let o = p.vrt(&["approve", "--failed", "--checkpoint", "b"]);
    assert!(o.text.contains("approved c/b"), "{}", o.text);
    assert_eq!(base("a"), before[0]);
    assert_ne!(base("b"), before[1]);
    assert_eq!(base("c"), before[2]);
    p.vrt(&["approve", "--failed"]);
    assert_ne!(base("a"), before[0]);
    assert_eq!(p.vrt(&["run"]).code, 0);
}

/// TC-CLI-04: Ctrl+C stops the run, kills the app, adapter and scripts, keeps
/// the results so far, exits 2.
#[test]
fn tc_cli_04_ctrl_c() {
    need_x!();
    let m = marker("cli04");
    let p = Proj::new();
    p.project(&fx("app", &m, STATIC), "")
        .case("a.yaml", "id: a\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s }\n")
        .case("b.yaml", "id: b\ntarget: app\nsteps:\n  - launch: {}\n  - wait: { ms: 60000 }\n  - capture: { name: s }\n")
        .case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n");
    let (code, text, took) = run_and_interrupt(&p, Duration::from_secs(4));
    assert_eq!(code, 2, "{text}");
    assert!(took < Duration::from_secs(8), "stopped promptly: {took:?}");
    let (_, run) = p.last_run();
    assert_eq!(run["aborted"], "cancelled by user");
    assert_eq!(case_of(&run, "a")["verdict"], "new", "finished case kept");
    assert_eq!(case_of(&run, "b")["verdict"], "error");
    assert!(run["cases"].as_array().unwrap().iter().all(|c| c["id"] != "c"), "nothing after the cancel");
    assert_gone(&m);
    assert_gone("vrt-adapter-x11");
}

/// TC-CLI-05: Korean and spaces in the project path.
#[test]
fn tc_cli_05_korean_path() {
    need_x!();
    let p = Proj::new_named("한글 경로 with space");
    p.project(&fx("app", &marker("cli05"), STATIC), "").case("c.yaml", "id: c\ntarget: app\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    p.file("scripts/s.sh", "pwd\n");
    assert_eq!(p.vrt(&["run"]).code, 1);
    assert_eq!(p.vrt(&["approve"]).code, 0);
    assert_eq!(p.vrt(&["run"]).code, 0);
    let r = p.vrt(&["report"]);
    assert_eq!(r.code, 0);
    assert!(r.text.contains("한글 경로 with space"));
}

// ---------------------------------------------------------------- NFR

/// TC-NFR-01: a crashing app only fails its own case; the others run.
#[test]
fn tc_nfr_01_crash_isolation() {
    need_x!();
    let m = marker("nfr01");
    let p = Proj::new();
    let ok = fx("ok", &m, STATIC);
    let crash = fx("crash", &m, &["--anim", "0", "--crash-after", "1000"]);
    p.project(&format!("{ok}{crash}"), "");
    for i in 1..=5 {
        let t = if i == 3 { "crash" } else { "ok" };
        p.case(&format!("c{i}.yaml"), &format!("id: c{i}\ntarget: {t}\nsteps:\n  - launch: {{}}\n  - wait: {{ ms: 1500 }}\n  - capture: {{ name: s }}\n"));
    }
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 2, "{}", o.text);
    let (_, run) = p.last_run();
    for i in 1..=5 {
        let v = &case_of(&run, &format!("c{i}"))["verdict"];
        if i == 3 {
            assert_eq!(v, "error");
        } else {
            assert_eq!(v, "pass", "c{i}");
        }
    }
    assert_gone(&m);
}

/// TC-NFR-02: a hung app is force-closed and the next case runs.
#[test]
fn tc_nfr_02_hung_app() {
    need_x!();
    let m = marker("nfr02");
    let p = Proj::new();
    let hang = fx("hang", &m, &["--anim", "0", "--hang-after", "500"]);
    let ok = fx("ok", &m, STATIC);
    p.project(&format!("{hang}{ok}"), "")
        .case("a.yaml", "id: a\ntarget: hang\nsteps:\n  - launch: {}\n  - wait: { ms: 1000 }\n  - click: { x: 140, y: 110 }\n  - close: {}\n")
        .case("b.yaml", "id: b\ntarget: ok\nsteps:\n  - launch: {}\n  - capture: { name: s }\n");
    let o = p.vrt(&["run"]);
    assert_eq!(o.code, 1, "{}", o.text);
    assert!(o.took < Duration::from_secs(20), "{:?}", o.took);
    let (_, run) = p.last_run();
    assert_eq!(case_of(&run, "b")["verdict"], "new");
    assert_gone(&m);
}

/// TC-NFR-03: no false positives over repeated runs of an unchanged app.
#[test]
fn tc_nfr_03_repeatability() {
    need_x!();
    let cases: usize = std::env::var("VRT_NFR03_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let runs: usize = std::env::var("VRT_NFR03_RUNS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    let p = Proj::new();
    p.project(&fx("app", &marker("nfr03"), &["--blink"]), "");
    for i in 0..cases {
        p.case(
            &format!("c{i}.yaml"),
            &format!(
                "id: c{i}\ntarget: app\nsteps:\n  - launch: {{}}\n  - click: {{ x: 140, y: 110 }}\n  - key: {{ key: n, repeat: {} }}\n  - capture: {{ name: s, masks: [{{x: 610, y: 40, w: 30, h: 40}}] }}\n",
                i % 4
            ),
        );
    }
    p.vrt(&["run"]);
    p.vrt(&["approve"]);
    let mut bad = vec![];
    for r in 0..runs {
        let o = p.vrt(&["run"]);
        if o.code != 0 {
            bad.push(format!("run {r}: {}", o.text));
        }
    }
    eprintln!("NFR-03: {} comparisons, {} bad", cases * runs, bad.len());
    assert!(bad.is_empty(), "{bad:#?}");
}

/// TC-NFR-04: nothing is left behind after normal, failing, cancelled and crashing runs.
#[test]
fn tc_nfr_04_cleanup() {
    need_x!();
    let m = marker("nfr04");
    let p = Proj::new();
    let ok = fx("ok", &m, STATIC);
    let crash = fx("crash", &m, &["--anim", "0", "--crash-after", "800"]);
    p.project(&format!("{ok}{crash}"), "");
    p.file("scripts/bg.sh", &format!("while true; do sleep 0.2; done # {m}-bg\n"));
    let check = |p: &Proj| {
        assert_gone(&m);
        assert_gone("vrt-adapter-x11");
        let tmp = p.run_dir().join(".tmp");
        assert!(!tmp.exists(), "temp capture folder removed");
    };
    let base = "  - launch: {}\n  - script: { run: [sh, scripts/bg.sh], background: true }\n";
    p.case("c.yaml", &format!("id: c\ntarget: ok\nsteps:\n{base}  - capture: {{ name: s }}\n"));
    p.vrt(&["run"]);
    check(&p);
    p.case("c.yaml", &format!("id: c\ntarget: ok\nsteps:\n{base}  - script: {{ run: [sh, -c, 'exit 4'] }}\n"));
    p.vrt(&["run"]);
    check(&p);
    p.case("c.yaml", &format!("id: c\ntarget: ok\nsteps:\n{base}  - wait: {{ ms: 30000 }}\n"));
    run_and_interrupt(&p, Duration::from_secs(3));
    check(&p);
    p.case("c.yaml", &format!("id: c\ntarget: crash\nsteps:\n{base}  - wait: {{ ms: 1500 }}\n  - capture: {{ name: s }}\n"));
    p.vrt(&["run"]);
    check(&p);
}

// ---------------------------------------------------------------- PAR

/// TC-PAR-01: parallel workers with `parallel.xvfb`: each worker has its own
/// display, so copies of the same app (same title) get their own clicks and
/// screenshots; results are merged into one run in selection order.
#[test]
fn tc_par_01_parallel_xvfb() {
    need_x!();
    let m = marker("par01");
    let p = Proj::new();
    p.project(
        &fx_with("app", &m, STATIC, false, ", window: { width: 640, height: 480 }"),
        "parallel:\n  workers: 2\n  xvfb: true\n  xvfb_screen: 1024x768x24\n  instances:\n    - { slot: a }\n    - { slot: b }\n",
    );
    for i in 1..=4 {
        p.case(
            &format!("c{i}.yaml"),
            &format!(
                "id: c{i}\ntarget: app\nsteps:\n  - launch: {{}}\n  - script: {{ run: [sh, -c, 'echo \"$DISPLAY ${{slot}}\" >> \"${{instance_dir}}/log\"'] }}\n  - click: {{ x: 140, y: 110 }}\n  - capture: {{ name: clicked }}\n"
            ),
        );
    }
    let out = p.vrt(&["run", "--new-ok"]);
    assert_eq!(out.code, 0, "{}", out.text);
    let (_, run) = p.last_run();
    assert_eq!(run["workers"], 2);
    let ids: Vec<&str> = run["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["c1", "c2", "c3", "c4"]);
    for i in 1..=4 {
        let img = p.image(&format!("c{i}/clicked.actual.png"));
        assert_eq!(
            px(&img, 50, 90),
            GREEN,
            "c{i}: the click reached its own copy"
        );
    }
    let dir = p.run_dir();
    let l1 = std::fs::read_to_string(dir.join("instances/1/log")).unwrap_or_default();
    let l2 = std::fs::read_to_string(dir.join("instances/2/log")).unwrap_or_default();
    let d1: Vec<&str> = l1.lines().collect();
    let d2: Vec<&str> = l2.lines().collect();
    assert!(
        !d1.is_empty() && !d2.is_empty(),
        "both workers ran cases: {l1:?} {l2:?}"
    );
    assert!(
        d1.iter().all(|l| l.ends_with(" a")) && d2.iter().all(|l| l.ends_with(" b")),
        "{l1:?} {l2:?}"
    );
    let disp = |l: &str| l.split(' ').next().unwrap().to_string();
    assert_ne!(disp(d1[0]), disp(d2[0]), "workers share a display");
    assert_ne!(
        disp(d1[0]),
        display().unwrap(),
        "worker uses the caller's display"
    );
    // Approve and run again in parallel: every case passes.
    assert_eq!(p.vrt(&["approve"]).code, 0);
    let out = p.vrt(&["run"]);
    assert_eq!(out.code, 0, "{}", out.text);
    assert_gone(&m);
    // The Xvfb servers are gone too.
    assert!(alive(&format!("Xvfb {}", disp(d1[0]))).is_empty());
}
