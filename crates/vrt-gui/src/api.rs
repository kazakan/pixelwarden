//! What the GUI can ask for. Plain functions over a project folder so they can
//! be tested without a window; `main.rs` exposes them as Tauri commands.
//! All the logic is in `vrt_core::catalog`, shared with the CLI.

use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use vrt_core::catalog::{self, CaseFilter, CaseInfo, CaseRun, NewCase, RunInfo, SaveOutcome, SuiteInfo};
use vrt_core::model::{Case, CaseStatus, Priority, Step, Suite, Target};
use vrt_core::result::RunResult;
use vrt_core::store::{AssetStore, LocalStore, ResultStore};

#[derive(Debug, Serialize)]
pub struct ProjectInfo {
    pub root: String,
    pub name: String,
    pub targets: Vec<String>,
    pub suites: Vec<String>,
    /// The targets as written in vrt.yaml, for the wizard.
    pub target_specs: BTreeMap<String, Target>,
    /// The adapter for desktop apps on this OS.
    pub default_adapter: String,
}

pub fn default_adapter() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else {
        "x11"
    }
}

pub fn project_info(store: &LocalStore) -> Result<ProjectInfo> {
    let p = store.project()?;
    Ok(ProjectInfo {
        root: store.root().display().to_string(),
        name: p.name,
        targets: p.targets.keys().cloned().collect(),
        suites: p.suites.keys().cloned().collect(),
        target_specs: p.targets,
        default_adapter: default_adapter().into(),
    })
}

#[derive(Debug, Serialize)]
pub struct CaseList {
    pub cases: Vec<CaseInfo>,
    /// All groups (folders), even empty ones.
    pub groups: Vec<String>,
    pub tags: BTreeMap<String, usize>,
    /// Number of cases before filtering.
    pub total: usize,
}

pub fn list_cases(store: &LocalStore, filter: &CaseFilter) -> Result<CaseList> {
    let all = catalog::list_cases(store)?;
    let tags = catalog::tag_counts(&all);
    let total = all.len();
    let cases = all.into_iter().filter(|c| c.error.is_some() || filter.matches(c)).collect();
    Ok(CaseList { cases, groups: catalog::list_groups(store)?, tags, total })
}

#[derive(Debug, Serialize)]
pub struct CaseDetail {
    pub info: CaseInfo,
    /// The file as it is on disk.
    pub text: String,
    pub history: Vec<CaseRun>,
}

pub fn get_case(store: &LocalStore, id: &str) -> Result<CaseDetail> {
    let info = catalog::list_cases(store)?.into_iter().find(|c| c.id == id).ok_or_else(|| anyhow!("unknown case `{id}`"))?;
    let text = std::fs::read_to_string(store.root().join(&info.path))?;
    let history = if info.error.is_none() { catalog::case_history(store, id, 50)? } else { vec![] };
    Ok(CaseDetail { info, text, history })
}

/// Parse and validate YAML text without saving. Returns the problems found.
pub fn check_case_text(store: &LocalStore, text: &str) -> Result<Vec<String>> {
    match serde_yaml::from_str::<Case>(text) {
        Err(e) => Ok(vec![e.to_string()]),
        Ok(c) => Ok(c.validate(&store.project()?).iter().map(|i| i.to_string()).collect()),
    }
}

/// Metadata edited in the form (everything but the steps).
#[derive(Debug, Deserialize)]
pub struct MetaEdit {
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub priority: Option<Priority>,
    pub status: CaseStatus,
    pub owner: Option<String>,
    pub meta: BTreeMap<String, String>,
    pub target: String,
}

pub fn update_meta(store: &LocalStore, id: &str, m: MetaEdit) -> Result<()> {
    for t in &m.tags {
        if !vrt_core::model::valid_tag(t) {
            bail!("tag {t:?} may not be empty or contain spaces or commas");
        }
    }
    catalog::update_case(store, id, |c| {
        c.title = m.title;
        c.description = m.description;
        c.tags = m.tags;
        c.priority = m.priority;
        c.status = m.status;
        c.owner = m.owner.filter(|o| !o.trim().is_empty());
        c.meta = m.meta.into_iter().filter(|(k, _)| !k.trim().is_empty()).collect();
        c.target = m.target;
        Ok(())
    })?;
    Ok(())
}

/// The parts of a case the step editor needs.
#[derive(Debug, Serialize)]
pub struct CaseSteps {
    pub id: String,
    pub target: String,
    pub vars: BTreeMap<String, String>,
    pub steps: Vec<Step>,
}

pub fn get_steps(store: &LocalStore, id: &str) -> Result<CaseSteps> {
    let (_, c) = catalog::find_case(store, id)?;
    Ok(CaseSteps { id: c.id, target: c.target, vars: c.vars, steps: c.steps })
}

pub fn set_steps(store: &LocalStore, id: &str, steps: &[Step]) -> Result<SaveOutcome> {
    catalog::set_steps(store, id, steps)
}

/// Add or replace a target in vrt.yaml (the wizard's "new app").
pub fn set_target(store: &LocalStore, name: &str, target: &Target) -> Result<()> {
    if target.adapter.trim().is_empty() {
        bail!("pick an adapter");
    }
    catalog::set_target(store, name, target)
}

pub fn save_case_text(store: &LocalStore, existing: Option<&str>, group: &str, text: &str) -> Result<SaveOutcome> {
    catalog::save_case_text(store, existing, group, text)
}

pub fn new_case(store: &LocalStore, n: &NewCase) -> Result<SaveOutcome> {
    catalog::new_case(store, n)
}

pub fn move_cases(store: &LocalStore, ids: &[String], group: &str) -> Result<()> {
    for id in ids {
        catalog::move_case(store, id, group)?;
    }
    Ok(())
}

pub fn delete_cases(store: &LocalStore, ids: &[String], baselines: bool) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for id in ids {
        notes.extend(catalog::delete_case(store, id, baselines)?);
    }
    Ok(notes)
}

pub fn list_suites(store: &LocalStore) -> Result<Vec<SuiteInfo>> {
    catalog::list_suites(store)
}

/// Save a suite to suites/<name>.yaml. `old_name` renames it.
pub fn save_suite(store: &LocalStore, old_name: Option<&str>, name: &str, suite: &Suite) -> Result<()> {
    let exists = store.project()?.suites.contains_key(name);
    if exists && old_name != Some(name) {
        bail!("suite `{name}` already exists");
    }
    catalog::save_suite(store, name, suite)?;
    if let Some(old) = old_name.filter(|o| *o != name) {
        catalog::delete_suite(store, old)?;
    }
    Ok(())
}

pub fn list_runs(store: &LocalStore, limit: usize) -> Result<Vec<RunInfo>> {
    catalog::list_runs(store, limit)
}

pub fn get_run(store: &LocalStore, run_id: &str) -> Result<RunResult> {
    if !vrt_core::model::valid_name(run_id) {
        bail!("bad run id {run_id:?}");
    }
    store.load_result(run_id)
}

/// Resolve an image URL path to a file inside the project, refusing anything else.
///
/// * `run/<run-id>/<file inside the run folder>`
/// * `baseline/<case>/<env>/<checkpoint>.png`
pub fn image_path(root: &Path, url_path: &str) -> Result<PathBuf> {
    let decoded = percent_encoding::percent_decode_str(url_path.trim_start_matches('/')).decode_utf8()?.into_owned();
    let rel = Path::new(&decoded);
    if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        bail!("bad image path");
    }
    let mut parts = rel.components();
    let kind = parts.next().map(|c| c.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let rest = parts.as_path();
    let path = match kind.as_str() {
        "run" => root.join(".vrt").join("runs").join(rest),
        "baseline" => root.join("baselines").join(rest),
        _ => bail!("bad image path"),
    };
    if path.extension().and_then(|e| e.to_str()) != Some("png") {
        bail!("only PNG images are served");
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (tempfile::TempDir, LocalStore) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("vrt.yaml"), "name: g\ntargets:\n  app: {adapter: mock}\n").unwrap();
        std::fs::create_dir_all(d.path().join("cases")).unwrap();
        std::fs::write(d.path().join("cases/a.yaml"), "# c\nid: a\ntags: [t]\ntarget: app\nsteps:\n  - launch: {}\n").unwrap();
        let s = LocalStore::open(d.path()).unwrap();
        (d, s)
    }

    #[test]
    fn case_round_trip_through_api() {
        let (_d, s) = project();
        assert_eq!(project_info(&s).unwrap().targets, vec!["app"]);
        let n = NewCase { id: "b".into(), group: "g1".into(), ..Default::default() };
        new_case(&s, &n).unwrap();
        let l = list_cases(&s, &CaseFilter::default()).unwrap();
        assert_eq!(l.total, 2);
        assert_eq!(l.groups, vec!["g1"]);
        let d = get_case(&s, "a").unwrap();
        assert!(d.text.starts_with("# c"));
        assert!(check_case_text(&s, "id: a\n").unwrap()[0].contains("missing field"));
        assert!(check_case_text(&s, &d.text).unwrap().is_empty());
        update_meta(
            &s,
            "a",
            MetaEdit {
                title: "T".into(),
                description: "line1\nline2".into(),
                tags: vec!["x".into()],
                priority: Some(Priority::P2),
                status: CaseStatus::Disabled,
                owner: Some(" ".into()),
                meta: [("req".to_string(), "R1".to_string())].into(),
                target: "app".into(),
            },
        )
        .unwrap();
        let c = catalog::find_case(&s, "a").unwrap().1;
        assert_eq!(c.description, "line1\nline2");
        assert_eq!(c.owner, None);
        assert_eq!(c.status, CaseStatus::Disabled);
        move_cases(&s, &["a".into()], "g1").unwrap();
        assert_eq!(list_cases(&s, &CaseFilter { group: Some("g1".into()), ..Default::default() }).unwrap().cases.len(), 2);
        save_suite(&s, None, "s1", &Suite { cases: vec!["a".into()], ..Default::default() }).unwrap();
        assert!(save_suite(&s, None, "s1", &Suite::default()).is_err());
        save_suite(&s, Some("s1"), "s2", &Suite::default()).unwrap();
        assert_eq!(list_suites(&s).unwrap().iter().map(|x| x.name.clone()).collect::<Vec<_>>(), vec!["s2"]);
        let st = get_steps(&s, "b").unwrap();
        assert_eq!(st.steps.len(), 3);
        set_steps(&s, "b", &st.steps[..1]).unwrap();
        assert_eq!(get_steps(&s, "b").unwrap().steps.len(), 1);
        let t: Target = serde_json::from_str(r#"{"adapter":"windows","path":"C:/app.exe"}"#).unwrap();
        set_target(&s, "app2", &t).unwrap();
        assert_eq!(project_info(&s).unwrap().target_specs["app2"].path.as_deref(), Some("C:/app.exe"));
        assert!(set_target(&s, "x", &serde_json::from_str(r#"{"adapter":" "}"#).unwrap()).is_err());
        delete_cases(&s, &["a".into(), "b".into()], true).unwrap();
        assert_eq!(list_cases(&s, &CaseFilter::default()).unwrap().total, 0);
        assert!(get_run(&s, "../x").is_err());
    }

    #[test]
    fn image_paths_stay_inside_the_project() {
        let root = Path::new("/p");
        assert_eq!(image_path(root, "/run/r1/case/a%20b.png").unwrap(), root.join(".vrt/runs/r1/case/a b.png"));
        assert_eq!(image_path(root, "baseline/c/env/x.png").unwrap(), root.join("baselines/c/env/x.png"));
        assert!(image_path(root, "/run/../../etc/passwd.png").is_err());
        assert!(image_path(root, "/run/r1/%2e%2e/x.png").is_err());
        assert!(image_path(root, "/other/x.png").is_err());
        assert!(image_path(root, "/run/r1/result.json").is_err());
    }
}
