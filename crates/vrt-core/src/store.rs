//! Storage behind two interfaces so a central server can be added later
//! without touching the core:
//!
//! * [`AssetStore`]: project, targets, cases and baselines (Git-tracked).
//! * [`ResultStore`]: run results and their images (`.vrt/runs/`, not tracked).
//!
//! [`LocalStore`] implements both on a project folder:
//!
//! ```text
//! <project>/
//!   vrt.yaml
//!   vars.yaml                (project variables written by `vrt var` and the app)
//!   suites/*.yaml
//!   cases/**/*.yaml
//!   scripts/
//!   baselines/<case>/<env>/<checkpoint>.png (+ .json metadata)
//!   .vrt/runs/<run-id>/result.json, report.html, junit.xml, <case>/*.png
//! ```

use crate::model::{Case, Project};
use crate::result::{RunResult, Verdict};
use anyhow::{bail, Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BaselineMeta {
    /// Stable id (first 16 hex chars of the image hash) so that baselines can
    /// be moved to a server later without changing their identity.
    pub id: String,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub approved_by: String,
    pub approved_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_run: Option<String>,
}

/// A case file, parsed or not.
#[derive(Debug)]
pub struct CaseEntry {
    pub path: PathBuf,
    pub case: Result<Case, String>,
}

pub trait AssetStore {
    fn project(&self) -> Result<Project>;
    fn cases(&self) -> Result<Vec<CaseEntry>>;
    fn baseline(&self, case_id: &str, env_key: &str, checkpoint: &str) -> Result<Option<(RgbaImage, Option<BaselineMeta>)>>;
    fn put_baseline(&self, case_id: &str, env_key: &str, checkpoint: &str, img: &RgbaImage, meta: &BaselineMeta) -> Result<()>;
    fn remove_baseline(&self, case_id: &str, env_key: &str, checkpoint: &str) -> Result<bool>;
    /// Folder that relative paths in the project (targets, scripts) are resolved against.
    fn root(&self) -> &Path;
}

pub trait ResultStore {
    /// Create a new run folder and return its id.
    fn new_run(&self) -> Result<String>;
    fn run_dir(&self, run_id: &str) -> PathBuf;
    /// Save `img` as `rel` inside the run folder; returns `rel`.
    fn save_image(&self, run_id: &str, rel: &str, img: &RgbaImage) -> Result<String>;
    fn load_image(&self, run_id: &str, rel: &str) -> Result<RgbaImage>;
    fn save_result(&self, run: &RunResult) -> Result<()>;
    fn load_result(&self, run_id: &str) -> Result<RunResult>;
    /// Run ids, oldest first.
    fn list_runs(&self) -> Result<Vec<String>>;
}

pub struct LocalStore {
    root: PathBuf,
}

pub const PROJECT_FILE: &str = "vrt.yaml";

/// Project variables managed by `vrt var` and the desktop app: a flat
/// `name: value` map. Variables can also be written under `vars:` in
/// `vrt.yaml`; a name may not be in both.
pub const VARS_FILE: &str = "vars.yaml";

/// Header written at the top of `vars.yaml`.
const VARS_HEADER: &str = "# Project variables, usable as ${name} in every case and in targets.\n# Written by `vrt var` and the pixelwarden app; comments below this header are not kept.\n";

impl LocalStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        if !root.join(PROJECT_FILE).is_file() {
            bail!("{} not found in {} (run `vrt init` first)", PROJECT_FILE, root.display());
        }
        // Absolute, so that `${project_dir}`, `${artifact_dir}` and `${instance_dir}` still
        // work for programs started in another folder (`vrt -C proj`).
        let root = std::path::absolute(&root).unwrap_or(root);
        Ok(LocalStore { root })
    }

    /// Walk up from `start` to find a folder containing `vrt.yaml`.
    pub fn discover(start: &Path) -> Result<Self> {
        let mut cur = Some(start);
        while let Some(d) = cur {
            if d.join(PROJECT_FILE).is_file() {
                return Ok(LocalStore { root: std::path::absolute(d).unwrap_or_else(|_| d.to_path_buf()) });
            }
            cur = d.parent();
        }
        bail!("no {} found in {} or its parents (run `vrt init`)", PROJECT_FILE, start.display())
    }

    fn baseline_path(&self, case_id: &str, env_key: &str, checkpoint: &str) -> PathBuf {
        self.root.join("baselines").join(case_id).join(env_key).join(format!("{checkpoint}.png"))
    }

    fn runs_dir(&self) -> PathBuf {
        self.root.join(".vrt").join("runs")
    }

    /// Folder holding the case files.
    pub fn cases_dir(&self) -> PathBuf {
        self.root.join("cases")
    }

    /// Folder holding the suite files written by `vrt suite` and the GUI.
    pub fn suites_dir(&self) -> PathBuf {
        self.root.join("suites")
    }

    /// Folder of all baselines of one case.
    pub fn case_baselines_dir(&self, case_id: &str) -> PathBuf {
        self.root.join("baselines").join(case_id)
    }

    /// The variables in `vars.yaml` (empty when the file does not exist).
    pub fn vars_file(&self) -> Result<std::collections::BTreeMap<String, String>> {
        #[derive(Deserialize)]
        struct VarsFile(#[serde(deserialize_with = "crate::vars::scalar_map::deserialize")] std::collections::BTreeMap<String, String>);
        let p = self.root.join(VARS_FILE);
        if !p.is_file() {
            return Ok(Default::default());
        }
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        if s.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')) {
            return Ok(Default::default());
        }
        let v: VarsFile = serde_yaml::from_str(&s).map_err(|e| anyhow::anyhow!("parsing {}: {}", p.display(), yaml_error(&e)))?;
        Ok(v.0)
    }

    /// Replace `vars.yaml` with `vars` (removes the file when empty).
    pub fn write_vars_file(&self, vars: &std::collections::BTreeMap<String, String>) -> Result<()> {
        let p = self.root.join(VARS_FILE);
        if vars.is_empty() {
            if p.is_file() {
                std::fs::remove_file(&p).with_context(|| format!("removing {}", p.display()))?;
            }
            return Ok(());
        }
        let body = serde_yaml::to_string(vars)?;
        std::fs::write(&p, format!("{VARS_HEADER}{body}")).with_context(|| format!("writing {}", p.display()))
    }

    /// The variables written in `vrt.yaml` itself (without `vars.yaml`).
    pub fn project_file_vars(&self) -> Result<std::collections::BTreeMap<String, String>> {
        let p = self.root.join(PROJECT_FILE);
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let project: Project = serde_yaml::from_str(&s).with_context(|| format!("parsing {}", p.display()))?;
        Ok(project.vars)
    }

    /// `(name, path)` of every `suites/*.yaml`, sorted by name.
    pub fn suite_files(&self) -> Result<Vec<(String, PathBuf)>> {
        let dir = self.suites_dir();
        if !dir.is_dir() {
            return Ok(vec![]);
        }
        let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_file() && matches!(p.extension().and_then(|s| s.to_str()), Some("yaml" | "yml")))
            .filter_map(|p| Some((p.file_stem()?.to_str()?.to_string(), p.clone())))
            .collect();
        v.sort();
        Ok(v)
    }

    /// Delete a run folder.
    pub fn delete_run(&self, run_id: &str) -> Result<()> {
        if !crate::model::valid_name(run_id) {
            bail!("bad run id {run_id:?}");
        }
        let dir = self.run_dir(run_id);
        if !dir.join("result.json").is_file() {
            bail!("no run {run_id}");
        }
        std::fs::remove_dir_all(&dir).with_context(|| format!("deleting {}", dir.display()))
    }
}

pub fn sha256_image(img: &RgbaImage) -> String {
    let mut h = Sha256::new();
    h.update(img.width().to_le_bytes());
    h.update(img.height().to_le_bytes());
    h.update(img.as_raw());
    hex(&h.finalize())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn collect_yaml(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(|e| e.path());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            collect_yaml(&p, out)?;
        } else if matches!(p.extension().and_then(|s| s.to_str()), Some("yaml" | "yml")) {
            out.push(p);
        }
    }
    Ok(())
}

/// serde_yaml omits the location for some errors (e.g. a missing top-level
/// field); always name a line so the user knows where to look.
fn yaml_error(e: &serde_yaml::Error) -> String {
    let msg = e.to_string();
    if msg.contains(" line ") {
        return msg;
    }
    match e.location() {
        Some(l) => format!("{msg} at line {} column {}", l.line(), l.column()),
        None => format!("{msg} at line 1 (top level of the document)"),
    }
}

impl AssetStore for LocalStore {
    fn project(&self) -> Result<Project> {
        let p = self.root.join(PROJECT_FILE);
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        let mut project: Project = serde_yaml::from_str(&s).with_context(|| format!("parsing {}", p.display()))?;
        // Suites can also live in suites/<name>.yaml (that is where `vrt suite`
        // and the GUI write them, so vrt.yaml and its comments stay untouched).
        for (name, path) in self.suite_files()? {
            let s = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            let suite = serde_yaml::from_str(&s).map_err(|e| anyhow::anyhow!("parsing {}: {}", path.display(), yaml_error(&e)))?;
            if project.suites.contains_key(&name) {
                bail!("suite `{name}` is defined both in {PROJECT_FILE} and in {}", path.display());
            }
            project.suites.insert(name, suite);
        }
        for (name, value) in self.vars_file()? {
            if project.vars.contains_key(&name) {
                bail!("variable `{name}` is defined both in {PROJECT_FILE} and in {VARS_FILE}");
            }
            project.vars.insert(name, value);
        }
        Ok(project)
    }

    fn cases(&self) -> Result<Vec<CaseEntry>> {
        let mut files = Vec::new();
        collect_yaml(&self.root.join("cases"), &mut files)?;
        let mut out = Vec::new();
        for path in files {
            let case = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|s| serde_yaml::from_str::<Case>(&s).map_err(|e| yaml_error(&e)));
            out.push(CaseEntry { path, case });
        }
        Ok(out)
    }

    fn baseline(&self, case_id: &str, env_key: &str, checkpoint: &str) -> Result<Option<(RgbaImage, Option<BaselineMeta>)>> {
        let p = self.baseline_path(case_id, env_key, checkpoint);
        if !p.is_file() {
            return Ok(None);
        }
        let img = image::open(&p).with_context(|| format!("reading {}", p.display()))?.to_rgba8();
        let meta = std::fs::read_to_string(p.with_extension("json")).ok().and_then(|s| serde_json::from_str(&s).ok());
        Ok(Some((img, meta)))
    }

    fn put_baseline(&self, case_id: &str, env_key: &str, checkpoint: &str, img: &RgbaImage, meta: &BaselineMeta) -> Result<()> {
        let p = self.baseline_path(case_id, env_key, checkpoint);
        std::fs::create_dir_all(p.parent().unwrap())?;
        img.save(&p).with_context(|| format!("writing {}", p.display()))?;
        std::fs::write(p.with_extension("json"), serde_json::to_string_pretty(meta)? + "\n")?;
        Ok(())
    }

    fn remove_baseline(&self, case_id: &str, env_key: &str, checkpoint: &str) -> Result<bool> {
        let p = self.baseline_path(case_id, env_key, checkpoint);
        if !p.is_file() {
            return Ok(false);
        }
        std::fs::remove_file(&p)?;
        let _ = std::fs::remove_file(p.with_extension("json"));
        Ok(true)
    }

    fn root(&self) -> &Path {
        &self.root
    }
}

impl ResultStore for LocalStore {
    fn new_run(&self) -> Result<String> {
        let base = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        std::fs::create_dir_all(self.runs_dir())?;
        for n in 0..1000 {
            let id = if n == 0 { base.clone() } else { format!("{base}-{n}") };
            let dir = self.runs_dir().join(&id);
            if std::fs::create_dir(&dir).is_ok() {
                return Ok(id);
            }
        }
        bail!("could not allocate a run folder")
    }

    fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }

    fn save_image(&self, run_id: &str, rel: &str, img: &RgbaImage) -> Result<String> {
        let p = self.run_dir(run_id).join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        crate::rpc::save_png_fast(img, &p)?;
        Ok(rel.replace('\\', "/"))
    }

    fn load_image(&self, run_id: &str, rel: &str) -> Result<RgbaImage> {
        let p = self.run_dir(run_id).join(rel);
        Ok(image::open(&p).with_context(|| format!("reading {}", p.display()))?.to_rgba8())
    }

    fn save_result(&self, run: &RunResult) -> Result<()> {
        let p = self.run_dir(&run.run_id).join("result.json");
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, serde_json::to_string_pretty(run)? + "\n")?;
        Ok(())
    }

    fn load_result(&self, run_id: &str) -> Result<RunResult> {
        let p = self.run_dir(run_id).join("result.json");
        let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
        Ok(serde_json::from_str(&s)?)
    }

    fn list_runs(&self) -> Result<Vec<String>> {
        let dir = self.runs_dir();
        if !dir.is_dir() {
            return Ok(vec![]);
        }
        let mut v: Vec<String> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().join("result.json").is_file())
            .filter_map(|e| e.file_name().into_string().ok())
            .collect();
        v.sort();
        Ok(v)
    }
}

/// Which results `approve` should accept.
#[derive(Debug, Clone, Default)]
pub struct ApproveFilter {
    /// Case ids; empty = all.
    pub cases: Vec<String>,
    /// Checkpoint names; empty = all.
    pub checkpoints: Vec<String>,
    /// Also approve failed checkpoints (not only new ones).
    pub include_failed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Approved {
    pub case_id: String,
    pub checkpoint: String,
    pub env_key: String,
    pub previous: Verdict,
}

/// Copy the actual images of a run into the baselines and mark them approved
/// in the run's result.json.
pub fn approve<A: AssetStore + ?Sized, R: ResultStore + ?Sized>(
    assets: &A,
    results: &R,
    run_id: &str,
    filter: &ApproveFilter,
    approver: &str,
) -> Result<Vec<Approved>> {
    let mut run = results.load_result(run_id)?;
    let now = chrono::Local::now().to_rfc3339();
    let mut done = Vec::new();
    for case in &mut run.cases {
        if !filter.cases.is_empty() && !filter.cases.iter().any(|c| c == &case.id) {
            continue;
        }
        for cp in &mut case.checkpoints {
            if !filter.checkpoints.is_empty() && !filter.checkpoints.iter().any(|c| c == &cp.name) {
                continue;
            }
            let eligible = cp.verdict == Verdict::New || (filter.include_failed && cp.verdict == Verdict::Fail);
            if !eligible || cp.approved.is_some() {
                continue;
            }
            let Some(actual) = &cp.actual else { continue };
            let img = results.load_image(run_id, actual)?;
            let sha = sha256_image(&img);
            let meta = BaselineMeta {
                id: sha[..16].to_string(),
                sha256: sha,
                width: img.width(),
                height: img.height(),
                approved_by: approver.to_string(),
                approved_at: now.clone(),
                source_run: Some(run_id.to_string()),
            };
            assets.put_baseline(&case.id, &case.env_key, &cp.name, &img, &meta)?;
            cp.approved = Some(now.clone());
            done.push(Approved { case_id: case.id.clone(), checkpoint: cp.name.clone(), env_key: case.env_key.clone(), previous: cp.verdict });
        }
    }
    if !done.is_empty() {
        results.save_result(&run)?;
    }
    Ok(done)
}

/// Current OS user, for "approved by".
pub fn current_user() -> String {
    std::env::var("VRT_USER").or_else(|_| std::env::var("USERNAME")).or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn project_dir() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("vrt.yaml"), "name: t\ntargets:\n  app: {adapter: mock}\n").unwrap();
        std::fs::create_dir_all(d.path().join("cases/sub")).unwrap();
        std::fs::write(d.path().join("cases/a.yaml"), "id: a\ntarget: app\nsteps:\n  - launch: {}\n").unwrap();
        std::fs::write(d.path().join("cases/sub/b.yml"), "id: b\ntarget: app\nsteps: [ {launch: {}} ]\n").unwrap();
        std::fs::write(d.path().join("cases/bad.yaml"), "id: c\nsteps: 3\n").unwrap();
        d
    }

    #[test]
    fn loads_project_and_cases() {
        let d = project_dir();
        let s = LocalStore::open(d.path()).unwrap();
        assert_eq!(s.project().unwrap().name, "t");
        let cases = s.cases().unwrap();
        assert_eq!(cases.len(), 3);
        assert_eq!(cases.iter().filter(|c| c.case.is_ok()).count(), 2);
        let sub = d.path().join("cases/sub");
        assert_eq!(LocalStore::discover(&sub).unwrap().root(), d.path());
    }

    #[test]
    fn baseline_round_trip() {
        let d = project_dir();
        let s = LocalStore::open(d.path()).unwrap();
        assert!(s.baseline("a", "env", "cp").unwrap().is_none());
        let img = RgbaImage::from_pixel(3, 2, Rgba([1, 2, 3, 255]));
        let sha = sha256_image(&img);
        let meta =
            BaselineMeta { id: sha[..16].into(), sha256: sha, width: 3, height: 2, approved_by: "me".into(), approved_at: "now".into(), source_run: None };
        s.put_baseline("a", "env", "cp", &img, &meta).unwrap();
        let (got, m) = s.baseline("a", "env", "cp").unwrap().unwrap();
        assert_eq!(got, img);
        assert_eq!(m.unwrap(), meta);
        assert!(s.remove_baseline("a", "env", "cp").unwrap());
        assert!(!s.remove_baseline("a", "env", "cp").unwrap());
    }

    #[test]
    fn run_ids_are_unique() {
        let d = project_dir();
        let s = LocalStore::open(d.path()).unwrap();
        let a = s.new_run().unwrap();
        let b = s.new_run().unwrap();
        assert_ne!(a, b);
    }
}
