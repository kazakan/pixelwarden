//! End-to-end: the real `vrt` binary drives the mock adapter process over the
//! JSON-RPC protocol: new -> approve -> pass -> regression -> fail.

use std::path::{Path, PathBuf};
use std::process::Command;

fn bin_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_vrt")).parent().unwrap().to_path_buf()
}

fn mock_adapter() -> PathBuf {
    let p = bin_dir().join(format!("vrt-adapter-mock{}", std::env::consts::EXE_SUFFIX));
    if !p.is_file() {
        let st = Command::new(env!("CARGO")).args(["build", "-p", "vrt-adapter-mock"]).status().unwrap();
        assert!(st.success());
    }
    p
}

fn vrt(dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_vrt"));
    c.arg("-C").arg(dir).args(args).env("VRT_ADAPTER_MOCK", mock_adapter()).env("VRT_USER", "tester");
    for (k, v) in envs {
        c.env(k, v);
    }
    let o = c.output().unwrap();
    let s = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    (o.status.code().unwrap_or(-1), s)
}

const PROJECT: &str = r#"
name: e2e
defaults:
  stabilize: { interval_ms: 5, stable_frames: 2, timeout_ms: 3000 }
targets:
  mock: { adapter: mock }
suites:
  nightly: { tags: [nightly] }
"#;

const CASE: &str = r#"
id: button
title: button changes color
tags: [nightly]
target: mock
steps:
  - launch: {}
  - capture: { name: start }
  - click: { x: 60, y: 100 }
  - key: { key: n, repeat: 2 }
  - type: { text: "abc" }
  - capture: { name: after, masks: [{x: 0, y: 0, w: 320, h: 30}] }
  - capture: { name: button-only, region: {x: 30, y: 70, w: 150, h: 70}, algorithm: ssim }
  - close: {}
"#;

fn setup() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("vrt.yaml"), PROJECT).unwrap();
    std::fs::create_dir_all(d.path().join("cases")).unwrap();
    std::fs::write(d.path().join("cases/button.yaml"), CASE).unwrap();
    d
}

#[test]
fn new_approve_pass_fail_cycle() {
    let d = setup();
    let dir = d.path();

    let (code, out) = vrt(dir, &["validate"], &[]);
    assert_eq!(code, 0, "{out}");

    // 1. First run: no baselines -> NEW, exit 1.
    let (code, out) = vrt(dir, &["run"], &[]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("checkpoint start NEW"), "{out}");
    assert!(out.contains("0 pass, 0 fail, 1 new"), "{out}");

    // 2. Approve -> baselines written.
    let (code, out) = vrt(dir, &["approve"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("approved button/start [mock-1920x1080-100pct]"), "{out}");
    let base = dir.join("baselines/button/mock-1920x1080-100pct");
    for cp in ["start", "after", "button-only"] {
        assert!(base.join(format!("{cp}.png")).is_file());
        let meta = std::fs::read_to_string(base.join(format!("{cp}.json"))).unwrap();
        assert!(meta.contains("\"approved_by\": \"tester\""), "{meta}");
    }

    // 3. Second run: identical -> PASS, exit 0.
    let (code, out) = vrt(dir, &["run", "--suite", "nightly"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("1 pass"), "{out}");

    // 4. Regression: button moved by 3 px -> FAIL, exit 1, diff image + report.
    let (code, out) = vrt(dir, &["run"], &[("VRT_MOCK_VARIANT", "shift")]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("checkpoint start FAIL"), "{out}");
    let runs = std::fs::read_dir(dir.join(".vrt/runs")).unwrap().count();
    assert_eq!(runs, 3);
    let (_, list) = vrt(dir, &["list", "--runs"], &[]);
    let last = list.lines().last().unwrap().split_whitespace().next().unwrap().to_string();
    let run_dir = dir.join(".vrt/runs").join(&last);
    assert!(run_dir.join("button/start.diff.png").is_file());
    assert!(run_dir.join("button/start.expected.png").is_file());
    let html = std::fs::read_to_string(run_dir.join("report.html")).unwrap();
    assert!(html.contains("button/start.diff.png"));
    let junit = std::fs::read_to_string(run_dir.join("junit.xml")).unwrap();
    assert!(junit.contains("failures=\"3\""), "{junit}");

    // 5. Accept the change, then the shifted variant passes.
    let (code, out) = vrt(dir, &["approve", "--failed"], &[]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = vrt(dir, &["run"], &[("VRT_MOCK_VARIANT", "shift")]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn environment_problem_aborts_with_exit_2() {
    let d = setup();
    let (code, out) = vrt(d.path(), &["run"], &[("VRT_MOCK_PROBLEM", "screen is locked")]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("screen is locked"), "{out}");
    let (code, out) = vrt(d.path(), &["doctor"], &[("VRT_MOCK_PROBLEM", "screen is locked")]);
    assert_eq!(code, 2, "{out}");
}

#[test]
fn script_vars_and_packets() {
    // Windows often has only `python`, and `python3` may be the Microsoft Store
    // stub that exists but fails, so require a successful `--version`.
    let Some(py) = ["python3", "python"]
        .into_iter()
        .find(|p| Command::new(p).arg("--version").output().is_ok_and(|o| o.status.success()))
    else {
        eprintln!("python not available, skipping");
        return;
    };
    let d = setup();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let port = sock.local_addr().unwrap().port();
    std::fs::create_dir_all(d.path().join("scripts")).unwrap();
    std::fs::write(
        d.path().join("scripts/hello.py"),
        "import json, os, sys\nprint('hello from', os.environ['VRT_CASE_ID'], sys.argv[1])\nprint(json.dumps({'token': 'ab', 'count': 2}))\n",
    )
    .unwrap();
    let case = format!(
        r#"
id: net
target: mock
steps:
  - launch: {{}}
  - script: {{ run: [{py}, scripts/hello.py, "${{run_id}}"] }}
  - packet: {{ proto: udp, to: "127.0.0.1:{port}", hex: "01 ${{token}} ff" }}
  - packet: {{ proto: udp, to: "127.0.0.1:{port}", text: "count=${{count}}" }}
  - capture: {{ name: s }}
"#
    );
    std::fs::write(d.path().join("cases/net.yaml"), case).unwrap();
    let (code, out) = vrt(d.path(), &["run", "net", "--new-ok"], &[]);
    assert_eq!(code, 0, "{out}");
    let mut buf = [0u8; 64];
    let n = sock.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], &[0x01, 0xab, 0xff]);
    let n = sock.recv(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"count=2");

    // A failing script makes the case an execution error (exit 2).
    std::fs::write(d.path().join("scripts/fail.py"), "import sys\nsys.stderr.write('boom\\n')\nsys.exit(3)\n").unwrap();
    std::fs::write(d.path().join("cases/net.yaml"), format!("id: net\ntarget: mock\nsteps:\n  - launch: {{}}\n  - script: {{ run: [{py}, scripts/fail.py] }}\n")).unwrap();
    let (code, out) = vrt(d.path(), &["run", "net"], &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("boom"), "{out}");
}

#[test]
fn project_variables() {
    let d = setup();
    let socks: Vec<std::net::UdpSocket> = (0..3)
        .map(|_| {
            let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
            s
        })
        .collect();
    let port = |i: usize| socks[i].local_addr().unwrap().port().to_string();
    let recv = |i: usize| {
        let mut buf = [0u8; 64];
        let n = socks[i].recv(&mut buf).unwrap();
        String::from_utf8_lossy(&buf[..n]).to_string()
    };
    std::fs::write(d.path().join("vrt.yaml"), format!("{PROJECT}vars:\n  host: 127.0.0.1\n  port: {}\n  to: \"${{host}}:${{port}}\"\n", port(0))).unwrap();
    let (code, out) = vrt(d.path(), &["var", "set", "who", "project"], &[]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = vrt(d.path(), &["var", "list"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("who") && out.contains("vars.yaml") && out.contains("vrt.yaml"), "{out}");

    let probe = |id: &str, vars: &str| format!("id: {id}\ntarget: mock\nvars: {vars}\nsteps:\n  - launch: {{}}\n  - packet: {{ proto: udp, to: \"${{to}}\", text: \"{id} ${{who}}\" }}\n  - close: {{}}\n");
    std::fs::write(d.path().join("cases/uses-project.yaml"), probe("uses-project", "{}")).unwrap();
    std::fs::write(d.path().join("cases/overrides.yaml"), probe("overrides", &format!("{{ port: \"{}\", who: case }}", port(1)))).unwrap();
    let (code, out) = vrt(d.path(), &["validate"], &[]);
    assert_eq!(code, 0, "{out}");

    // Project values, and a case that overrides `port` (so `to` follows) and `who`.
    let (code, out) = vrt(d.path(), &["run", "uses-project", "overrides"], &[]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(recv(0), "uses-project project");
    assert_eq!(recv(1), "overrides case");

    // --var wins over project and case values and is recorded in result.json.
    let (code, out) = vrt(d.path(), &["run", "uses-project", "overrides", "--var", &format!("port={}", port(2)), "--var", "who=run"], &[]);
    assert_eq!(code, 0, "{out}");
    let mut got = vec![recv(2), recv(2)];
    got.sort();
    assert_eq!(got, vec!["overrides run", "uses-project run"]);
    let (_, out) = vrt(d.path(), &["list", "--runs"], &[]);
    let last = out.lines().filter(|l| !l.trim().is_empty()).last().unwrap().split_whitespace().next().unwrap().to_string();
    let result = std::fs::read_to_string(d.path().join(".vrt/runs").join(&last).join("result.json")).unwrap();
    assert!(result.contains("\"who\": \"run\""), "{result}");

    // Built-in names cannot be set or defined.
    let (code, out) = vrt(d.path(), &["run", "uses-project", "--var", "run_id=x"], &[]);
    assert_eq!(code, 2, "{out}");
    let (code, _) = vrt(d.path(), &["var", "set", "case_id", "x"], &[]);
    assert_ne!(code, 0);
    std::fs::write(d.path().join("cases/bad.yaml"), probe("bad", "{ run_id: x }")).unwrap();
    let (code, out) = vrt(d.path(), &["validate"], &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("built in"), "{out}");
    std::fs::remove_file(d.path().join("cases/bad.yaml")).unwrap();

    // A cycle in the project variables is reported by validate and stops a run.
    let (code, out) = vrt(d.path(), &["var", "set", "a", "${b}"], &[]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = vrt(d.path(), &["var", "set", "b", "${a}"], &[]);
    assert_eq!(code, 2, "{out}");
    let (code, out) = vrt(d.path(), &["validate"], &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("cycle"), "{out}");
    let (code, out) = vrt(d.path(), &["run", "uses-project"], &[]);
    assert_eq!(code, 2, "{out}");
    let (code, out) = vrt(d.path(), &["var", "rm", "b"], &[]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn compare_and_init_commands() {
    let d = tempfile::tempdir().unwrap();
    let (code, out) = vrt(d.path(), &["init", d.path().to_str().unwrap(), "--name", "demo"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(d.path().join("cases/example.yaml").is_file());
    let a = image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 0, 0, 255]));
    let mut b = a.clone();
    b.put_pixel(5, 5, image::Rgba([255, 255, 255, 255]));
    a.save(d.path().join("a.png")).unwrap();
    b.save(d.path().join("b.png")).unwrap();
    let pa = d.path().join("a.png");
    let pb = d.path().join("b.png");
    let (code, out) = vrt(d.path(), &["compare", pa.to_str().unwrap(), pb.to_str().unwrap()], &[]);
    assert_eq!(code, 1, "{out}");
    let (code, out) = vrt(d.path(), &["compare", pa.to_str().unwrap(), pb.to_str().unwrap(), "--mask", "5,5,1,1"], &[]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn parallel_workers_get_their_own_instance() {
    let d = setup();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(20)))
        .unwrap();
    let port = sock.local_addr().unwrap().port();
    std::fs::write(
        d.path().join("vrt.yaml"),
        format!("{PROJECT}vars:\n  com: COM8\nparallel:\n  workers: 2\n  instances:\n    - {{ com: COM12 }}\n    - {{ com: COM13 }}\n"),
    )
    .unwrap();
    for i in 1..=4 {
        let case = format!(
            "id: p{i}\ntarget: mock\nsteps:\n  - launch: {{}}\n  - wait: {{ ms: 300 }}\n  - packet: {{ proto: udp, to: \"127.0.0.1:{port}\", text: \"${{case_id}} ${{instance}}/${{instances}} ${{com}}\" }}\n  - capture: {{ name: s }}\n"
        );
        std::fs::write(d.path().join(format!("cases/p{i}.yaml")), case).unwrap();
    }
    let (code, out) = vrt(d.path(), &["validate"], &[]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = vrt(d.path(), &["run", "p1", "p2", "p3", "p4", "--new-ok"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("4 case(s), 2 at a time"), "{out}");
    assert!(out.contains("[1] ▶") && out.contains("[2] ▶"), "{out}");
    let mut got = Vec::new();
    for _ in 0..4 {
        let mut buf = [0u8; 128];
        let n = sock.recv(&mut buf).unwrap();
        got.push(String::from_utf8_lossy(&buf[..n]).to_string());
    }
    got.sort();
    for g in &got {
        let parts: Vec<&str> = g.split(' ').collect();
        let want = if parts[1] == "1/2" { "COM12" } else { "COM13" };
        assert!(parts[1] == "1/2" || parts[1] == "2/2", "{g}");
        assert_eq!(
            parts[2], want,
            "instance variables win over project vars: {g}"
        );
    }
    // Both workers did work; results stay in selection order with the worker recorded.
    assert!(
        got.iter().any(|g| g.contains(" 1/2 ")) && got.iter().any(|g| g.contains(" 2/2 ")),
        "{got:?}"
    );
    let runs = d.path().join(".vrt/runs");
    let run = std::fs::read_dir(&runs)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let res: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(run.join("result.json")).unwrap()).unwrap();
    assert_eq!(res["workers"], 2);
    let ids: Vec<&str> = res["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["p1", "p2", "p3", "p4"]);
    assert!(res["cases"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["instance"].as_u64().is_some()));
    assert!(run.join("instances/1").is_dir() && run.join("instances/2").is_dir());

    // One worker from the command line: instance 1's variables, no prefixes.
    let (code, out) = vrt(d.path(), &["run", "p1", "-j", "1", "--new-ok"], &[]);
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("[1] "), "{out}");
    let mut buf = [0u8; 128];
    let n = sock.recv(&mut buf).unwrap();
    assert_eq!(String::from_utf8_lossy(&buf[..n]), "p1 1/1 COM12");

    // More workers than listed instances is an error.
    let (code, out) = vrt(d.path(), &["run", "-j", "3"], &[]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("lists only 2"), "{out}");
}

#[test]
fn relative_project_dir_gives_absolute_path_variables() {
    let d = setup();
    let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let port = sock.local_addr().unwrap().port();
    let case = format!("id: paths\ntarget: mock\nsteps:\n  - launch: {{}}\n  - packet: {{ proto: udp, to: \"127.0.0.1:{port}\", text: \"${{instance_dir}}\" }}\n");
    std::fs::write(d.path().join("cases/paths.yaml"), case).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_vrt"))
        .current_dir(d.path().parent().unwrap())
        .arg("-C")
        .arg(d.path().file_name().unwrap())
        .args(["run", "paths"])
        .env("VRT_ADAPTER_MOCK", mock_adapter())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let mut buf = [0u8; 512];
    let n = sock.recv(&mut buf).unwrap();
    let got = String::from_utf8_lossy(&buf[..n]).to_string();
    assert!(Path::new(&got).is_absolute() && Path::new(&got).is_dir(), "{got}");
}
