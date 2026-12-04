//! `vrt init`: project skeleton.

use anyhow::{bail, Result};
use std::path::Path;

const PROJECT: &str = r#"# VRT project. Docs: docs/case-format.md
name: {name}

# Baselines are kept per environment; this template decides what counts as "the same environment".
# Variables: {os} {os_version} {screen} {dpi} {scale} {host}
env_key: "{os}-{screen}-{scale}"

defaults:
  threshold:
    max_diff_ratio: 0.001     # 0.1 % of pixels may differ
    pixel_tolerance: 0.1      # per-pixel color tolerance (0..1)
    ignore_antialiasing: true
  stabilize:
    interval_ms: 100
    stable_frames: 3
    timeout_ms: 10000

targets:
  app:
    adapter: windows          # vrt-adapter-windows: black-box capture + SendInput
    path: C:/path/to/your/app.exe
    args: []
    window: { width: 800, height: 600, x: 0, y: 0 }   # client area size
    startup_timeout_ms: 15000

suites:
  nightly:
    tags: [nightly]
"#;

const CASE: &str = r#"id: example
title: Example — first screen
tags: [smoke, nightly]
target: app
steps:
  - launch: {}
  - capture:
      name: start
      masks: []               # e.g. [{x: 700, y: 0, w: 100, h: 20}] to ignore a clock
  - click: { x: 100, y: 100 }
  - capture: { name: after-click }
  - close: {}
"#;

pub fn init(dir: &Path, name: Option<&str>) -> Result<()> {
    if dir.join("vrt.yaml").exists() {
        bail!("{} already contains vrt.yaml", dir.display());
    }
    let name = name.map(String::from).unwrap_or_else(|| {
        std::fs::canonicalize(dir).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_else(|| "vrt-project".into())
    });
    std::fs::create_dir_all(dir.join("cases"))?;
    std::fs::create_dir_all(dir.join("scripts"))?;
    std::fs::create_dir_all(dir.join("baselines"))?;
    std::fs::write(dir.join("vrt.yaml"), PROJECT.replace("{name}", &name))?;
    std::fs::write(dir.join("cases").join("example.yaml"), CASE)?;
    let gi = dir.join(".gitignore");
    let mut s = std::fs::read_to_string(&gi).unwrap_or_default();
    if !s.lines().any(|l| l.trim() == ".vrt/") {
        s.push_str(".vrt/\n");
        std::fs::write(&gi, s)?;
    }
    let ga = dir.join(".gitattributes");
    let mut s = std::fs::read_to_string(&ga).unwrap_or_default();
    if !s.contains("baselines/**/*.png") {
        s.push_str("baselines/**/*.png filter=lfs diff=lfs merge=lfs -text\n");
        std::fs::write(&ga, s)?;
    }
    println!("created VRT project `{name}` in {}", dir.display());
    println!("next: edit vrt.yaml (target path) and cases/example.yaml, then `vrt doctor` and `vrt run`");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn templates_parse() {
        let p: vrt_core::model::Project = serde_yaml_check(&super::PROJECT.replace("{name}", "x"));
        assert!(p.targets.contains_key("app"));
        let c: vrt_core::model::Case = serde_yaml_check(super::CASE);
        assert!(c.validate(&p).is_empty());
    }
    fn serde_yaml_check<T: serde::de::DeserializeOwned>(s: &str) -> T {
        serde_yaml::from_str(s).unwrap()
    }
}
