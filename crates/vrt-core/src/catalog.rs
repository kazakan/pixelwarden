//! Test-case management on a project folder: list, filter, create, edit,
//! tag, group (folders under `cases/`), rename, copy and delete cases;
//! manage suites; read the run history.
//!
//! The CLI (`vrt case`, `vrt suite`, `vrt runs`) and the GUI both call these
//! functions, so the two always agree.
//!
//! Groups are the folders under `cases/`: `cases/login/ok.yaml` is in group
//! `login`, `cases/a/b/c.yaml` in `a/b`, and `cases/x.yaml` in the root group `""`.
//!
//! Functions that change a case through its fields ([`update_case`],
//! [`set_tags`], [`rename_case`]) rewrite the file from the parsed case, which
//! drops YAML comments. [`save_case_text`] writes text as given and keeps them.

use crate::model::{Case, CaseStatus, Priority, Project, Step, Suite, Target};
use crate::result::{RunResult, Summary, Verdict};
use crate::store::{AssetStore, LocalStore, ResultStore, PROJECT_FILE};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One case file as shown in lists.
#[derive(Debug, Clone, Serialize)]
pub struct CaseInfo {
    pub id: String,
    pub title: String,
    pub description: String,
    pub tags: Vec<String>,
    pub priority: Option<Priority>,
    pub status: CaseStatus,
    pub owner: Option<String>,
    pub meta: BTreeMap<String, String>,
    pub target: String,
    /// Folder under `cases/`, `/`-separated; `""` for the top level.
    pub group: String,
    /// Path relative to the project folder, `/`-separated.
    pub path: String,
    pub steps: usize,
    pub checkpoints: Vec<String>,
    /// Latest result of this case in any run.
    pub last: Option<LastResult>,
    /// Set when the file could not be parsed; `id` is then the file name.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastResult {
    pub run_id: String,
    pub started_at: String,
    pub verdict: Verdict,
    pub env_key: String,
}

/// Filter for [`CaseInfo`] lists. Empty fields match everything.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CaseFilter {
    /// Case-insensitive substring of id, title, description, owner or a meta value.
    pub text: Option<String>,
    /// Cases having any of these tags.
    pub tags: Vec<String>,
    /// This group and its sub-groups.
    pub group: Option<String>,
    pub priority: Vec<Priority>,
    pub status: Vec<CaseStatus>,
    /// Latest verdict: `pass`, `fail`, `new`, `unstable`, `error`, or `none` (never run).
    pub last: Vec<String>,
}

impl CaseFilter {
    pub fn matches(&self, c: &CaseInfo) -> bool {
        if let Some(t) = self.text.as_deref().map(str::to_lowercase).filter(|t| !t.is_empty()) {
            let hit = c.id.to_lowercase().contains(&t)
                || c.title.to_lowercase().contains(&t)
                || c.description.to_lowercase().contains(&t)
                || c.owner.as_deref().unwrap_or("").to_lowercase().contains(&t)
                || c.meta.values().any(|v| v.to_lowercase().contains(&t));
            if !hit {
                return false;
            }
        }
        if !self.tags.is_empty() && !c.tags.iter().any(|t| self.tags.contains(t)) {
            return false;
        }
        if let Some(g) = self.group.as_deref().map(|g| g.trim_matches('/')).filter(|g| !g.is_empty()) {
            if c.group != g && !c.group.starts_with(&format!("{g}/")) {
                return false;
            }
        }
        if !self.priority.is_empty() && !c.priority.is_some_and(|p| self.priority.contains(&p)) {
            return false;
        }
        if !self.status.is_empty() && !self.status.contains(&c.status) {
            return false;
        }
        if !self.last.is_empty() {
            let v = c.last.as_ref().map(|l| l.verdict.as_str()).unwrap_or("none");
            if !self.last.iter().any(|x| x == v) {
                return false;
            }
        }
        true
    }
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

fn group_of(store: &LocalStore, path: &Path) -> String {
    path.parent().map(|d| rel(&store.cases_dir(), d)).unwrap_or_default()
}

/// Check a group path: `/`-separated folder names, no `..`, nothing a file
/// system would reject. Returns it normalized (no leading/trailing `/`).
pub fn check_group(group: &str) -> Result<String> {
    let g = group.trim().replace('\\', "/");
    let g = g.trim_matches('/');
    for seg in g.split('/').filter(|s| !g.is_empty() || !s.is_empty()) {
        if seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.') {
            bail!("bad group {group:?}: empty, `.` or `..` folder name");
        }
        if seg.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || c.is_control()) {
            bail!("bad group {group:?}: folder names may not contain < > : \" | ? *");
        }
    }
    Ok(g.to_string())
}

fn check_id(id: &str) -> Result<()> {
    if !crate::model::valid_name(id) {
        bail!("case id {id:?} may only contain A-Z a-z 0-9 - _ .");
    }
    Ok(())
}

/// All case files, with the latest result of each case.
pub fn list_cases(store: &LocalStore) -> Result<Vec<CaseInfo>> {
    let last = last_results(store)?;
    let mut out = Vec::new();
    for e in store.cases()? {
        let group = group_of(store, &e.path);
        let path = rel(store.root(), &e.path);
        match e.case {
            Ok(c) => out.push(CaseInfo {
                last: last.get(&c.id).cloned(),
                checkpoints: c
                    .steps
                    .iter()
                    .filter_map(|s| match s {
                        Step::Capture(cp) => Some(cp.name.clone()),
                        _ => None,
                    })
                    .collect(),
                steps: c.steps.len(),
                id: c.id,
                title: c.title,
                description: c.description,
                tags: c.tags,
                priority: c.priority,
                status: c.status,
                owner: c.owner,
                meta: c.meta,
                target: c.target,
                group,
                path,
                error: None,
            }),
            Err(err) => out.push(CaseInfo {
                id: e.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                title: String::new(),
                description: String::new(),
                tags: vec![],
                priority: None,
                status: CaseStatus::Active,
                owner: None,
                meta: BTreeMap::new(),
                target: String::new(),
                group,
                path,
                steps: 0,
                checkpoints: vec![],
                last: None,
                error: Some(err),
            }),
        }
    }
    Ok(out)
}

/// Sorted list of all groups (folders under `cases/`, including empty ones and their parents).
pub fn list_groups(store: &LocalStore) -> Result<Vec<String>> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
        if !dir.is_dir() {
            return Ok(());
        }
        for e in std::fs::read_dir(dir)? {
            let p = e?.path();
            if p.is_dir() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')) {
                out.push(rel(base, &p));
                walk(&p, base, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&store.cases_dir(), &store.cases_dir(), &mut out)?;
    out.sort();
    Ok(out)
}

/// All tags in use with the number of cases carrying each.
pub fn tag_counts(cases: &[CaseInfo]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    for c in cases {
        for t in &c.tags {
            *m.entry(t.clone()).or_insert(0) += 1;
        }
    }
    m
}

/// The file and parsed case for `id`.
pub fn find_case(store: &LocalStore, id: &str) -> Result<(PathBuf, Case)> {
    let mut found: Option<(PathBuf, Case)> = None;
    for e in store.cases()? {
        if let Ok(c) = e.case {
            if c.id == id {
                if let Some((p, _)) = &found {
                    bail!("case id `{id}` is used twice: {} and {}", p.display(), e.path.display());
                }
                found = Some((e.path, c));
            }
        }
    }
    found.ok_or_else(|| anyhow!("unknown case `{id}`"))
}

fn case_exists(store: &LocalStore, id: &str) -> Result<bool> {
    Ok(store.cases()?.iter().any(|e| e.case.as_ref().is_ok_and(|c| c.id == id)))
}

/// The YAML text of a case and its path relative to the project.
pub fn read_case_text(store: &LocalStore, id: &str) -> Result<(String, String)> {
    let (path, _) = find_case(store, id)?;
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    Ok((rel(store.root(), &path), text))
}

/// Serialize a case the way `vrt` writes case files.
pub fn case_to_yaml(c: &Case) -> Result<String> {
    let text = serde_yaml::to_string(c)?;
    Ok(with_steps(&text, &c.steps)?.unwrap_or(text))
}

/// `text` with its `steps:` block replaced by [`steps_yaml`], if the result
/// still parses to the same steps.
fn with_steps(text: &str, steps: &[Step]) -> Result<Option<String>> {
    let block = steps_yaml(steps)?;
    let lines: Vec<&str> = text.lines().collect();
    let Some((a, b)) = top_block(&lines, "steps") else { return Ok(None) };
    let mut out: Vec<&str> = lines[..a].to_vec();
    out.extend(block.lines());
    out.extend(&lines[b..]);
    let mut s = out.join("\n");
    s.push('\n');
    let same = serde_yaml::from_str::<Case>(&s).is_ok_and(|c| c.steps == steps);
    Ok(same.then_some(s))
}

fn write_case(path: &Path, c: &Case) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(path, case_to_yaml(c)?).with_context(|| format!("writing {}", path.display()))
}

/// What a save produced.
#[derive(Debug, Clone, Serialize)]
pub struct SaveOutcome {
    pub id: String,
    pub path: String,
    /// Validation problems (the file is saved anyway, so drafts can be incomplete).
    pub issues: Vec<String>,
    /// Other things that happened (baselines moved, suites updated...).
    pub notes: Vec<String>,
}

/// Save case YAML text as typed (comments kept).
///
/// `existing` is the id of the case being edited, or `None` to create a new
/// file `cases/<group>/<id>.yaml`. If the text changes the id of an existing
/// case, the case is renamed as by [`rename_case`] (baselines and suites follow).
pub fn save_case_text(store: &LocalStore, existing: Option<&str>, group: &str, text: &str) -> Result<SaveOutcome> {
    let case: Case = serde_yaml::from_str(text).map_err(|e| anyhow!("{e}"))?;
    check_id(&case.id)?;
    let project = store.project()?;
    let issues = case.validate(&project).iter().map(|i| i.to_string()).collect();
    let mut notes = Vec::new();
    let path = match existing {
        None => {
            if case_exists(store, &case.id)? {
                bail!("case id `{}` already exists", case.id);
            }
            let dir = store.cases_dir().join(check_group(group)?);
            let path = dir.join(format!("{}.yaml", case.id));
            if path.exists() {
                bail!("{} already exists", path.display());
            }
            std::fs::create_dir_all(&dir)?;
            path
        }
        Some(old) => {
            let (path, _) = find_case(store, old)?;
            if case.id != old {
                if case_exists(store, &case.id)? {
                    bail!("case id `{}` already exists", case.id);
                }
                notes.extend(move_case_assets(store, old, &case.id)?);
                let renamed = renamed_path(&path, old, &case.id);
                std::fs::write(&renamed, text).with_context(|| format!("writing {}", renamed.display()))?;
                if renamed != path {
                    std::fs::remove_file(&path)?;
                }
                return Ok(SaveOutcome { id: case.id, path: rel(store.root(), &renamed), issues, notes });
            }
            path
        }
    };
    std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
    Ok(SaveOutcome { id: case.id, path: rel(store.root(), &path), issues, notes })
}

/// A new case to create from the built-in template.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NewCase {
    pub id: String,
    pub title: String,
    pub group: String,
    /// Default: the only target, or the first one alphabetically.
    pub target: Option<String>,
    pub tags: Vec<String>,
    pub priority: Option<Priority>,
    pub owner: Option<String>,
    pub description: String,
    /// Starting steps: `capture` (default: launch, capture `start`, close),
    /// `launch` (launch, close) or `empty`. Ignored when `steps` is given.
    pub template: Option<String>,
    pub steps: Option<Vec<Step>>,
    /// Status of the new case; default draft.
    pub status: Option<CaseStatus>,
}

/// The steps of a built-in template (see [`NewCase::template`]).
pub fn template_steps(name: &str) -> Result<Vec<Step>> {
    let yaml = match name {
        "" | "capture" => "[{launch: {}}, {capture: {name: start}}, {close: {}}]",
        "launch" => "[{launch: {}}, {close: {}}]",
        "empty" => "[]",
        other => bail!("unknown template `{other}` (capture, launch, empty)"),
    };
    let c: Case = serde_yaml::from_str(&format!("id: x\ntarget: x\nsteps: {yaml}\n"))?;
    Ok(c.steps)
}

/// Create `cases/<group>/<id>.yaml` from a template (default launch → capture → close), as a draft.
pub fn new_case(store: &LocalStore, n: &NewCase) -> Result<SaveOutcome> {
    check_id(&n.id)?;
    let project = store.project()?;
    let target = match &n.target {
        Some(t) => t.clone(),
        None => project.targets.keys().next().cloned().ok_or_else(|| anyhow!("{PROJECT_FILE} has no targets"))?,
    };
    let steps = match &n.steps {
        Some(s) => s.clone(),
        None => template_steps(n.template.as_deref().unwrap_or(""))?,
    };
    let case = Case {
        id: n.id.clone(),
        title: if n.title.is_empty() { n.id.clone() } else { n.title.clone() },
        description: n.description.clone(),
        tags: n.tags.clone(),
        priority: n.priority,
        status: n.status.unwrap_or(CaseStatus::Draft),
        owner: n.owner.clone(),
        meta: BTreeMap::new(),
        target,
        vars: BTreeMap::new(),
        steps,
    };
    save_case_text(store, None, &n.group, &case_to_yaml(&case)?)
}

/// Change a case through its fields and rewrite its file (comments are lost).
/// The id cannot be changed here: use [`rename_case`].
pub fn update_case(store: &LocalStore, id: &str, f: impl FnOnce(&mut Case) -> Result<()>) -> Result<Case> {
    let (path, mut c) = find_case(store, id)?;
    f(&mut c)?;
    if c.id != id {
        bail!("use rename to change a case id");
    }
    write_case(&path, &c)?;
    Ok(c)
}

/// Add and remove tags on several cases. Returns the ids that changed.
pub fn set_tags(store: &LocalStore, ids: &[String], add: &[String], remove: &[String]) -> Result<Vec<String>> {
    for t in add {
        if !crate::model::valid_tag(t) {
            bail!("tag {t:?} may not be empty or contain spaces or commas");
        }
    }
    let mut changed = Vec::new();
    for id in ids {
        let (path, mut c) = find_case(store, id)?;
        let before = c.tags.clone();
        c.tags.retain(|t| !remove.contains(t));
        for t in add {
            if !c.tags.contains(t) {
                c.tags.push(t.clone());
            }
        }
        if c.tags != before {
            write_case(&path, &c)?;
            changed.push(id.clone());
        }
    }
    Ok(changed)
}

/// Move a case file to another group (folder). The file is moved, not rewritten.
pub fn move_case(store: &LocalStore, id: &str, group: &str) -> Result<String> {
    let (path, _) = find_case(store, id)?;
    let dir = store.cases_dir().join(check_group(group)?);
    let dest = dir.join(path.file_name().unwrap());
    if dest == path {
        return Ok(rel(store.root(), &dest));
    }
    if dest.exists() {
        bail!("{} already exists", dest.display());
    }
    std::fs::create_dir_all(&dir)?;
    std::fs::rename(&path, &dest).with_context(|| format!("moving {} to {}", path.display(), dest.display()))?;
    Ok(rel(store.root(), &dest))
}

/// Create a folder (group) under `cases/`.
pub fn create_group(store: &LocalStore, group: &str) -> Result<()> {
    let g = check_group(group)?;
    if g.is_empty() {
        bail!("group name is empty");
    }
    std::fs::create_dir_all(store.cases_dir().join(g))?;
    Ok(())
}

fn renamed_path(path: &Path, old: &str, new: &str) -> PathBuf {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if stem == old {
        path.with_file_name(format!("{new}.{}", path.extension().and_then(|e| e.to_str()).unwrap_or("yaml")))
    } else {
        path.to_path_buf()
    }
}

/// Move baselines and update the managed suites (suites/*.yaml) from `old` to `new`.
fn move_case_assets(store: &LocalStore, old: &str, new: &str) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let from = store.case_baselines_dir(old);
    if from.is_dir() {
        let to = store.case_baselines_dir(new);
        if to.exists() {
            bail!("{} already exists", to.display());
        }
        std::fs::rename(&from, &to).with_context(|| format!("moving {}", from.display()))?;
        notes.push(format!("moved baselines/{old} to baselines/{new}"));
    }
    notes.extend(replace_in_suites(store, old, Some(new))?);
    Ok(notes)
}

/// Rename `old` to `new` in (or with `None`, remove `old` from) the case lists
/// of suites/*.yaml. Suites in vrt.yaml are only reported.
fn replace_in_suites(store: &LocalStore, old: &str, new: Option<&str>) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    for (name, path) in store.suite_files()? {
        let mut s: Suite = serde_yaml::from_str(&std::fs::read_to_string(&path)?).with_context(|| format!("parsing {}", path.display()))?;
        if s.cases.iter().any(|c| c == old) {
            s.cases = s.cases.iter().filter_map(|c| if c == old { new.map(String::from) } else { Some(c.clone()) }).collect();
            std::fs::write(&path, serde_yaml::to_string(&s)?)?;
            notes.push(format!("updated suite {name}"));
        }
    }
    let text = std::fs::read_to_string(store.root().join(PROJECT_FILE))?;
    let p: Project = serde_yaml::from_str(&text)?;
    for (name, s) in &p.suites {
        if s.cases.iter().any(|c| c == old) {
            notes.push(format!("suite {name} in {PROJECT_FILE} still lists `{old}`: edit it by hand"));
        }
    }
    Ok(notes)
}

/// Change a case id: renames the file (if it was named after the id),
/// moves its baselines and updates suites/*.yaml.
pub fn rename_case(store: &LocalStore, old: &str, new: &str) -> Result<SaveOutcome> {
    check_id(new)?;
    if old == new {
        bail!("the new id is the same as the old one");
    }
    if case_exists(store, new)? {
        bail!("case id `{new}` already exists");
    }
    let (path, mut c) = find_case(store, old)?;
    let notes = move_case_assets(store, old, new)?;
    c.id = new.to_string();
    let dest = renamed_path(&path, old, new);
    write_case(&dest, &c)?;
    if dest != path {
        std::fs::remove_file(&path)?;
    }
    let issues = c.validate(&store.project()?).iter().map(|i| i.to_string()).collect();
    Ok(SaveOutcome { id: new.into(), path: rel(store.root(), &dest), issues, notes })
}

/// Copy a case under a new id, in the same group, as a draft. Baselines are not copied.
pub fn duplicate_case(store: &LocalStore, id: &str, new_id: &str) -> Result<SaveOutcome> {
    check_id(new_id)?;
    let (path, _) = find_case(store, id)?;
    let text = std::fs::read_to_string(&path)?;
    let mut c: Case = serde_yaml::from_str(&text)?;
    c.id = new_id.to_string();
    c.title = format!("{} (copy)", c.title);
    c.status = CaseStatus::Draft;
    let group = group_of(store, &path);
    save_case_text(store, None, &group, &case_to_yaml(&c)?)
}

/// Delete a case file; with `baselines`, also its baselines. It is removed from suites/*.yaml.
pub fn delete_case(store: &LocalStore, id: &str, baselines: bool) -> Result<Vec<String>> {
    let (path, _) = find_case(store, id)?;
    std::fs::remove_file(&path).with_context(|| format!("deleting {}", path.display()))?;
    let mut notes = vec![format!("deleted {}", rel(store.root(), &path))];
    let b = store.case_baselines_dir(id);
    if baselines && b.is_dir() {
        std::fs::remove_dir_all(&b)?;
        notes.push(format!("deleted baselines/{id}"));
    } else if b.is_dir() {
        notes.push(format!("kept baselines/{id}"));
    }
    notes.extend(replace_in_suites(store, id, None)?);
    Ok(notes)
}

// ---------------------------------------------------------------- suites

#[derive(Debug, Clone, Serialize)]
pub struct SuiteInfo {
    pub name: String,
    #[serde(flatten)]
    pub suite: Suite,
    /// `vrt.yaml` or `suites/<name>.yaml`.
    pub source: String,
    /// Only suites in suites/ are changed by vrt; vrt.yaml is edited by hand.
    pub editable: bool,
    /// Case ids a run of this suite picks (active cases only).
    pub resolved: Vec<String>,
    /// Ids in `cases` that match no case file.
    pub missing: Vec<String>,
}

/// Case ids a suite selects, like `vrt run --suite` does.
pub fn resolve_suite(suite: &Suite, cases: &[CaseInfo]) -> (Vec<String>, Vec<String>) {
    let resolved = cases
        .iter()
        .filter(|c| c.error.is_none() && c.status.is_active())
        .filter(|c| suite.cases.contains(&c.id) || c.tags.iter().any(|t| suite.tags.contains(t)))
        .map(|c| c.id.clone())
        .collect();
    let missing = suite.cases.iter().filter(|id| !cases.iter().any(|c| &c.id == *id)).cloned().collect();
    (resolved, missing)
}

pub fn list_suites(store: &LocalStore) -> Result<Vec<SuiteInfo>> {
    let project = store.project()?;
    let managed: BTreeMap<String, PathBuf> = store.suite_files()?.into_iter().collect();
    let cases = list_cases(store)?;
    Ok(project
        .suites
        .into_iter()
        .map(|(name, suite)| {
            let (resolved, missing) = resolve_suite(&suite, &cases);
            let (source, editable) = match managed.get(&name) {
                Some(p) => (rel(store.root(), p), true),
                None => (PROJECT_FILE.to_string(), false),
            };
            SuiteInfo { name, suite, source, editable, resolved, missing }
        })
        .collect())
}

/// One project variable as shown by `vrt var list` and the app.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VarInfo {
    pub name: String,
    pub value: String,
    /// File it is defined in: `vrt.yaml` or `vars.yaml`.
    pub source: String,
    /// Only variables in `vars.yaml` are changed by tools.
    pub editable: bool,
}

/// Project variables with where they are defined, sorted by name, plus the
/// problems `vrt validate` would report for them.
pub fn list_vars(store: &LocalStore) -> Result<(Vec<VarInfo>, Vec<String>)> {
    let mut out: Vec<VarInfo> = store
        .project_file_vars()?
        .into_iter()
        .map(|(name, value)| VarInfo { name, value, source: PROJECT_FILE.into(), editable: false })
        .collect();
    out.extend(store.vars_file()?.into_iter().map(|(name, value)| VarInfo { name, value, source: crate::store::VARS_FILE.into(), editable: true }));
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.source.cmp(&b.source)));
    let problems = match store.project() {
        Ok(p) => p.validate_vars(),
        Err(e) => vec![format!("{e:#}")],
    };
    Ok((out, problems))
}

/// Set a variable in `vars.yaml`. Variables defined in vrt.yaml are refused.
/// Returns the problems the project variables have afterwards (the value is
/// saved even then, like a case with issues).
pub fn set_var(store: &LocalStore, name: &str, value: &str) -> Result<Vec<String>> {
    if crate::vars::is_builtin(name) {
        bail!("variable `{name}` is built in and cannot be set");
    }
    if !crate::vars::valid_var_name(name) {
        bail!("variable name {name:?} may only contain A-Z a-z 0-9 _ - . and must start with a letter or _");
    }
    if store.project_file_vars()?.contains_key(name) {
        bail!("variable `{name}` is defined in {PROJECT_FILE}; edit it there");
    }
    let mut vars = store.vars_file()?;
    vars.insert(name.to_string(), value.to_string());
    store.write_vars_file(&vars)?;
    Ok(store.project()?.validate_vars())
}

/// Remove a variable from `vars.yaml`. Returns false if it was not there.
pub fn remove_var(store: &LocalStore, name: &str) -> Result<bool> {
    let mut vars = store.vars_file()?;
    if vars.remove(name).is_none() {
        if store.project_file_vars()?.contains_key(name) {
            bail!("variable `{name}` is defined in {PROJECT_FILE}; edit it there");
        }
        return Ok(false);
    }
    store.write_vars_file(&vars)?;
    Ok(true)
}

fn check_suite_name(name: &str) -> Result<()> {
    if !crate::model::valid_name(name) {
        bail!("suite name {name:?} may only contain A-Z a-z 0-9 - _ .");
    }
    Ok(())
}

/// Create or replace `suites/<name>.yaml`. Suites defined in vrt.yaml are refused.
pub fn save_suite(store: &LocalStore, name: &str, suite: &Suite) -> Result<String> {
    check_suite_name(name)?;
    for t in &suite.tags {
        if !crate::model::valid_tag(t) {
            bail!("tag {t:?} may not be empty or contain spaces or commas");
        }
    }
    let text = std::fs::read_to_string(store.root().join(PROJECT_FILE))?;
    let p: Project = serde_yaml::from_str(&text)?;
    if p.suites.contains_key(name) {
        bail!("suite `{name}` is defined in {PROJECT_FILE}; edit it there, or move it to suites/{name}.yaml");
    }
    let dir = store.suites_dir();
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{name}.yaml"));
    std::fs::write(&path, serde_yaml::to_string(suite)?)?;
    Ok(rel(store.root(), &path))
}

/// Change a managed suite in place.
pub fn update_suite(store: &LocalStore, name: &str, f: impl FnOnce(&mut Suite)) -> Result<Suite> {
    let mut s = store.project()?.suites.remove(name).ok_or_else(|| anyhow!("unknown suite `{name}`"))?;
    f(&mut s);
    save_suite(store, name, &s)?;
    Ok(s)
}

/// Delete `suites/<name>.yaml`.
pub fn delete_suite(store: &LocalStore, name: &str) -> Result<()> {
    check_suite_name(name)?;
    match store.suite_files()?.into_iter().find(|(n, _)| n == name) {
        Some((_, p)) => Ok(std::fs::remove_file(p)?),
        None if store.project()?.suites.contains_key(name) => {
            bail!("suite `{name}` is defined in {PROJECT_FILE}; remove it there")
        }
        None => bail!("unknown suite `{name}`"),
    }
}

// --------------------------------------------------------------- history

/// One run in the history list.
#[derive(Debug, Clone, Serialize)]
pub struct RunInfo {
    pub run_id: String,
    pub started_at: String,
    pub finished_at: String,
    pub host: String,
    pub summary: Summary,
    pub aborted: Option<String>,
    /// `suite nightly`, `tags smoke`, `3 cases`, `all`; empty for runs before 0.2.0.
    pub selection: String,
}

impl RunInfo {
    fn of(r: &RunResult) -> RunInfo {
        RunInfo {
            run_id: r.run_id.clone(),
            started_at: r.started_at.clone(),
            finished_at: r.finished_at.clone(),
            host: r.host.clone(),
            summary: r.summary.clone(),
            aborted: r.aborted.clone(),
            selection: r.selection.as_ref().map(|s| s.describe()).unwrap_or_default(),
        }
    }
}

/// Runs, newest first; `limit` 0 = all. Unreadable result files are skipped.
pub fn list_runs(store: &LocalStore, limit: usize) -> Result<Vec<RunInfo>> {
    let mut ids = store.list_runs()?;
    ids.reverse();
    if limit > 0 {
        ids.truncate(limit);
    }
    Ok(ids.iter().filter_map(|id| store.load_result(id).ok()).map(|r| RunInfo::of(&r)).collect())
}

#[derive(Debug, Clone, Serialize)]
pub struct CheckpointBrief {
    pub name: String,
    pub verdict: Verdict,
    pub diff_ratio: Option<f64>,
    pub approved: bool,
}

/// One case in one run.
#[derive(Debug, Clone, Serialize)]
pub struct CaseRun {
    pub run_id: String,
    pub started_at: String,
    pub verdict: Verdict,
    pub env_key: String,
    pub duration_ms: u64,
    pub error: Option<String>,
    pub checkpoints: Vec<CheckpointBrief>,
}

/// The results of one case across runs, newest first; `limit` 0 = all.
pub fn case_history(store: &LocalStore, id: &str, limit: usize) -> Result<Vec<CaseRun>> {
    let mut ids = store.list_runs()?;
    ids.reverse();
    let mut out = Vec::new();
    for run_id in ids {
        let Ok(r) = store.load_result(&run_id) else {
            continue;
        };
        if let Some(c) = r.cases.iter().find(|c| c.id == id) {
            out.push(CaseRun {
                run_id: r.run_id.clone(),
                started_at: r.started_at.clone(),
                verdict: c.verdict,
                env_key: c.env_key.clone(),
                duration_ms: c.duration_ms,
                error: c.error.clone(),
                checkpoints: c
                    .checkpoints
                    .iter()
                    .map(|cp| CheckpointBrief {
                        name: cp.name.clone(),
                        verdict: cp.verdict,
                        diff_ratio: cp.metrics.as_ref().map(|m| m.diff_ratio),
                        approved: cp.approved.is_some(),
                    })
                    .collect(),
            });
            if limit > 0 && out.len() >= limit {
                break;
            }
        }
    }
    Ok(out)
}

/// Latest result of every case that ever ran.
pub fn last_results(store: &LocalStore) -> Result<BTreeMap<String, LastResult>> {
    let mut m = BTreeMap::new();
    for run_id in store.list_runs()? {
        let Ok(r) = store.load_result(&run_id) else {
            continue;
        };
        for c in &r.cases {
            m.insert(c.id.clone(), LastResult { run_id: r.run_id.clone(), started_at: r.started_at.clone(), verdict: c.verdict, env_key: c.env_key.clone() });
        }
    }
    Ok(m)
}

/// Line range `[start, end)` of the top-level `key:` block of YAML text,
/// without the blank and comment lines that end it (they belong to what follows).
fn top_block(lines: &[&str], key: &str) -> Option<(usize, usize)> {
    let start = lines.iter().position(|l| l.strip_prefix(key).is_some_and(|r| r.starts_with(':')))?;
    let mut end = start + 1;
    while end < lines.len() {
        let l = lines[end];
        if !l.is_empty() && !l.starts_with([' ', '\t', '#', '-']) {
            break;
        }
        end += 1;
    }
    while end > start + 1 && (lines[end - 1].trim().is_empty() || lines[end - 1].starts_with('#')) {
        end -= 1;
    }
    Some((start, end))
}

fn indent_of(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

/// A YAML value on one line in flow style: `{x: 10, y: 20}`, `[a, b]`.
fn flow(v: &serde_yaml::Value) -> Result<String> {
    use serde_yaml::Value as V;
    Ok(match v {
        V::Mapping(m) => {
            let items: Vec<String> = m.iter().map(|(k, v)| Ok(format!("{}: {}", flow(k)?, flow(v)?))).collect::<Result<_>>()?;
            format!("{{{}}}", items.join(", "))
        }
        V::Sequence(s) => format!("[{}]", s.iter().map(flow).collect::<Result<Vec<_>>>()?.join(", ")),
        V::String(s) => {
            // Plain when safe inside flow collections, else double-quoted (JSON escapes are valid YAML).
            let special = ['{', '}', '[', ']', ',', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '\n', '\t', '\r'];
            let plain = !s.is_empty()
                && !s.contains(special)
                && !s.contains(": ")
                && !s.ends_with(':')
                && !s.starts_with(['-', '?', ':', ' '])
                && !s.ends_with(' ')
                && serde_yaml::from_str::<V>(s).ok() == Some(V::String(s.clone()));
            if plain {
                s.clone()
            } else {
                serde_json::to_string(s)?
            }
        }
        other => serde_yaml::to_string(other)?.trim_end().to_string(),
    })
}

/// `steps:` with one step per line, the way cases are written by hand:
/// `  - click: {x: 10, y: 20}`.
pub fn steps_yaml(steps: &[Step]) -> Result<String> {
    #[derive(Serialize)]
    struct S<'a>(#[serde(with = "serde_yaml::with::singleton_map_recursive")] &'a [Step]);
    let v = serde_yaml::to_value(S(steps))?;
    let mut out = String::from("steps:\n");
    for st in v.as_sequence().map(|s| s.as_slice()).unwrap_or_default() {
        let m = st.as_mapping().ok_or_else(|| anyhow!("step is not a map"))?;
        let (k, body) = m.iter().next().ok_or_else(|| anyhow!("empty step"))?;
        out.push_str(&format!("  - {}: {}\n", flow(k)?, flow(body)?));
    }
    Ok(out)
}

/// Replace the steps of a case. Only the `steps:` part of the file is
/// rewritten, so comments and layout above and below it are kept.
pub fn set_steps(store: &LocalStore, id: &str, steps: &[Step]) -> Result<SaveOutcome> {
    let (path, _) = find_case(store, id)?;
    let text = std::fs::read_to_string(&path)?;
    // Fall back to rewriting the whole file if the text edit does not give the same case.
    let new_text = match with_steps(&text, steps)? {
        Some(t) => t,
        None => {
            let mut c: Case = serde_yaml::from_str(&text)?;
            c.steps = steps.to_vec();
            case_to_yaml(&c)?
        }
    };
    save_case_text(store, Some(id), "", &new_text)
}

/// Add or replace target `name` in vrt.yaml. Only that target's lines are
/// rewritten; the rest of the file (comments included) is kept.
pub fn set_target(store: &LocalStore, name: &str, target: &Target) -> Result<()> {
    if !crate::model::valid_name(name) {
        bail!("bad target name {name:?}: use letters, digits, `-`, `_` or `.`");
    }
    let path = store.root().join(PROJECT_FILE);
    let text = std::fs::read_to_string(&path)?;
    let lines: Vec<&str> = text.lines().collect();
    let body = serde_yaml::to_string(target)?;
    let new_text = match top_block(&lines, "targets") {
        None => {
            let mut s = text.clone();
            if !s.is_empty() && !s.ends_with('\n') {
                s.push('\n');
            }
            s.push_str(&format!("targets:\n  {name}:\n"));
            for l in body.lines() {
                s.push_str(&format!("    {l}\n"));
            }
            s
        }
        Some((a, b)) => {
            let rest = lines[a]["targets:".len()..].trim();
            if !rest.is_empty() && !rest.starts_with('#') {
                bail!("{PROJECT_FILE} writes `targets:` on one line; put each target on its own lines to edit targets here");
            }
            let child = lines[a + 1..b].iter().find(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).map(|l| indent_of(l)).unwrap_or(2).max(1);
            let pad = " ".repeat(child);
            let mut new_lines: Vec<String> = vec![format!("{pad}{name}:")];
            new_lines.extend(body.lines().map(|l| format!("{pad}  {l}")));
            // The existing entry: its key line and everything indented deeper.
            let key_line = (a + 1..b).find(|&i| indent_of(lines[i]) == child && lines[i].trim_start().strip_prefix(name).is_some_and(|r| r.starts_with(':')));
            let (from, to) = match key_line {
                Some(i) => {
                    let mut j = i + 1;
                    while j < b && (lines[j].trim().is_empty() || indent_of(lines[j]) > child) {
                        j += 1;
                    }
                    while j > i + 1 && lines[j - 1].trim().is_empty() {
                        j -= 1;
                    }
                    (i, j)
                }
                None => (b, b),
            };
            let mut out: Vec<String> = lines[..from].iter().map(|s| s.to_string()).collect();
            out.extend(new_lines);
            out.extend(lines[to..].iter().map(|s| s.to_string()));
            let mut s = out.join("\n");
            s.push('\n');
            s
        }
    };
    let p: Project = serde_yaml::from_str(&new_text).map_err(|e| anyhow!("{PROJECT_FILE} would not parse after adding the target: {e}"))?;
    if !p.targets.contains_key(name) {
        bail!("could not add target `{name}` to {PROJECT_FILE}");
    }
    std::fs::write(&path, new_text)?;
    Ok(())
}

/// Delete all but the newest `keep` runs. Returns the deleted ids.
pub fn prune_runs(store: &LocalStore, keep: usize) -> Result<Vec<String>> {
    let ids = store.list_runs()?;
    let n = ids.len().saturating_sub(keep);
    let old: Vec<String> = ids.into_iter().take(n).collect();
    for id in &old {
        store.delete_run(id)?;
    }
    Ok(old)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::result::{CaseResult, RunSelection};

    fn project() -> (tempfile::TempDir, LocalStore) {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("vrt.yaml"), "# keep me\nname: t\ntargets:\n  app: {adapter: mock}\nsuites:\n  legacy: {cases: [a]}\n").unwrap();
        std::fs::create_dir_all(d.path().join("cases/login")).unwrap();
        std::fs::write(
            d.path().join("cases/a.yaml"),
            "# comment\nid: a\ntitle: A\ntags: [smoke]\npriority: p1\ntarget: app\nsteps:\n  - launch: {}\n  - capture: {name: s}\n",
        )
        .unwrap();
        std::fs::write(
            d.path().join("cases/login/b.yaml"),
            "id: b\ntitle: Login B\ntags: [smoke, login]\nstatus: draft\nowner: qa\nmeta: {requirement: REQ-7}\ntarget: app\nsteps: [ {launch: {}} ]\n",
        )
        .unwrap();
        let s = LocalStore::open(d.path()).unwrap();
        (d, s)
    }

    #[test]
    fn set_steps_keeps_the_rest_of_the_file() {
        let (d, s) = project();
        std::fs::write(d.path().join("cases/a.yaml"), "# head\nid: a\ntarget: app\nsteps:\n  # old\n  - launch: {}\n\n# tail\nvars: {k: v}\n").unwrap();
        let steps = template_steps("capture").unwrap();
        set_steps(&s, "a", &steps).unwrap();
        let t = std::fs::read_to_string(d.path().join("cases/a.yaml")).unwrap();
        assert!(t.starts_with("# head\nid: a\n"), "{t}");
        assert!(t.contains("# tail\nvars:"), "{t}");
        assert!(!t.contains("# old"));
        assert_eq!(find_case(&s, "a").unwrap().1.steps, steps);
        // Flow-style steps fall back to a rewrite.
        set_steps(&s, "b", &steps).unwrap();
        assert_eq!(find_case(&s, "b").unwrap().1.steps, steps);
        assert!(template_steps("nope").is_err());
    }

    #[test]
    fn steps_are_written_one_per_line() {
        let c: Case = serde_yaml::from_str(
            r#"id: x
target: t
steps:
  - launch: {}
  - click: {x: 10, y: 20}
  - click: {x: 1, y: 2, button: right, double: true}
  - type: {text: "a: b, {c} 'q' \"dq\" #x\nline2"}
  - type: {text: "123"}
  - type: {text: "안녕 hello"}
  - key: {key: ctrl+s, repeat: 3}
  - scroll: {x: 5, y: 5, dy: -2}
  - capture: {name: start, region: {x: 1, y: 2, w: 3, h: 4}, masks: [{x: 0, y: 0, w: 1, h: 1}], stable: false}
  - script: {run: [python, "scripts/a b.py", --flag]}
  - wait_stable: {}
"#,
        )
        .unwrap();
        let y = steps_yaml(&c.steps).unwrap();
        assert!(y.contains("  - click: {x: 10, y: 20}\n"), "{y}");
        assert!(y.contains("  - key: {key: ctrl+s, repeat: 3}\n"), "{y}");
        assert!(y.contains("  - type: {text: '123'}\n") || y.contains("  - type: {text: \"123\"}\n"), "{y}");
        assert!(y.contains("  - type: {text: 안녕 hello}\n"), "{y}");
        assert!(y.contains("  - wait_stable: {}\n"), "{y}");
        let back: Case = serde_yaml::from_str(&format!("id: x\ntarget: t\n{y}")).unwrap();
        assert_eq!(back.steps, c.steps);
    }

    #[test]
    fn set_target_edits_only_that_target() {
        let (d, s) = project();
        let t: Target = serde_yaml::from_str("adapter: windows\npath: C:/x/app.exe\nargs: [--demo]\n").unwrap();
        set_target(&s, "new", &t).unwrap();
        set_target(&s, "app", &serde_yaml::from_str("adapter: mock\noptions: {variant: shift}\n").unwrap()).unwrap();
        let text = std::fs::read_to_string(d.path().join("vrt.yaml")).unwrap();
        assert!(text.starts_with("# keep me\n"));
        assert!(text.contains("suites:\n  legacy"), "{text}");
        let p = s.project().unwrap();
        assert_eq!(p.targets["new"].path.as_deref(), Some("C:/x/app.exe"));
        assert_eq!(p.targets["app"].options["variant"], "shift");
        assert!(set_target(&s, "bad name", &t).is_err());
        std::fs::write(d.path().join("vrt.yaml"), "name: t\ntargets: {app: {adapter: mock}}\n").unwrap();
        assert!(set_target(&s, "x", &t).is_err());
        std::fs::write(d.path().join("vrt.yaml"), "name: t\n").unwrap();
        set_target(&s, "x", &t).unwrap();
        assert!(s.project().unwrap().targets.contains_key("x"));
    }

    fn fake_run(s: &LocalStore, verdicts: &[(&str, Verdict)]) -> String {
        let id = s.new_run().unwrap();
        let mut r = RunResult {
            run_id: id.clone(),
            project: "t".into(),
            started_at: "2026-12-05T10:00:00+09:00".into(),
            finished_at: "2026-12-05T10:01:00+09:00".into(),
            host: "h".into(),
            cases: verdicts
                .iter()
                .map(|(c, v)| CaseResult {
                    id: c.to_string(),
                    title: String::new(),
                    target: "app".into(),
                    env_key: "env".into(),
                    verdict: *v,
                    error: None,
                    checkpoints: vec![],
                    steps: vec![],
                    duration_ms: 5,
                    instance: None,
                })
                .collect(),
            summary: Default::default(),
            aborted: None,
            selection: Some(RunSelection { suite: Some("nightly".into()), ..Default::default() }),
            workers: None,
        };
        r.compute_summary();
        s.save_result(&r).unwrap();
        id
    }

    #[test]
    fn lists_and_filters() {
        let (_d, s) = project();
        fake_run(&s, &[("a", Verdict::Fail)]);
        fake_run(&s, &[("a", Verdict::Pass)]);
        let cases = list_cases(&s).unwrap();
        assert_eq!(cases.len(), 2);
        let b = cases.iter().find(|c| c.id == "b").unwrap();
        assert_eq!(b.group, "login");
        assert_eq!(b.path, "cases/login/b.yaml");
        assert_eq!(b.status, CaseStatus::Draft);
        let a = cases.iter().find(|c| c.id == "a").unwrap();
        assert_eq!(a.last.as_ref().unwrap().verdict, Verdict::Pass);
        assert_eq!(a.checkpoints, vec!["s"]);
        let f = |f: CaseFilter| cases.iter().filter(|c| f.matches(c)).map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(f(CaseFilter { tags: vec!["login".into()], ..Default::default() }), vec!["b"]);
        assert_eq!(f(CaseFilter { group: Some("login".into()), ..Default::default() }), vec!["b"]);
        assert_eq!(f(CaseFilter { text: Some("req-7".into()), ..Default::default() }), vec!["b"]);
        assert_eq!(f(CaseFilter { last: vec!["none".into()], ..Default::default() }), vec!["b"]);
        assert_eq!(f(CaseFilter { priority: vec![Priority::P1], ..Default::default() }), vec!["a"]);
        assert_eq!(f(CaseFilter { status: vec![CaseStatus::Active], ..Default::default() }), vec!["a"]);
        assert_eq!(tag_counts(&cases)["smoke"], 2);
        assert_eq!(list_groups(&s).unwrap(), vec!["login"]);
    }

    #[test]
    fn create_edit_tag_move_rename_delete() {
        let (d, s) = project();
        let out = new_case(&s, &NewCase { id: "c".into(), group: "menu/sub".into(), tags: vec!["x".into()], ..Default::default() }).unwrap();
        assert_eq!(out.path, "cases/menu/sub/c.yaml");
        assert!(out.issues.is_empty(), "{:?}", out.issues);
        assert!(new_case(&s, &NewCase { id: "c".into(), ..Default::default() }).is_err());
        assert!(new_case(&s, &NewCase { id: "bad id".into(), ..Default::default() }).is_err());
        assert!(new_case(&s, &NewCase { id: "z".into(), group: "../out".into(), ..Default::default() }).is_err());

        // Text save keeps comments.
        let (_, text) = read_case_text(&s, "a").unwrap();
        let text = text.replace("title: A", "title: A2");
        save_case_text(&s, Some("a"), "", &text).unwrap();
        assert!(std::fs::read_to_string(d.path().join("cases/a.yaml")).unwrap().starts_with("# comment"));
        assert!(save_case_text(&s, Some("a"), "", "id: a\nsteps: 3\n").is_err());

        assert_eq!(set_tags(&s, &["a".into(), "c".into()], &["new".into()], &["x".into()]).unwrap(), vec!["a", "c"]);
        assert_eq!(find_case(&s, "c").unwrap().1.tags, vec!["new"]);
        assert!(set_tags(&s, &["a".into()], &["has space".into()], &[]).is_err());

        update_case(&s, "a", |c| {
            c.priority = Some(Priority::P0);
            c.meta.insert("ticket".into(), "BUG-1".into());
            Ok(())
        })
        .unwrap();
        let a = find_case(&s, "a").unwrap().1;
        assert_eq!(a.priority, Some(Priority::P0));
        assert_eq!(a.meta["ticket"], "BUG-1");

        assert_eq!(move_case(&s, "a", "login").unwrap(), "cases/login/a.yaml");

        // Rename moves baselines and updates managed suites.
        std::fs::create_dir_all(d.path().join("baselines/a/env")).unwrap();
        std::fs::write(d.path().join("baselines/a/env/s.png"), b"x").unwrap();
        save_suite(&s, "mine", &Suite { cases: vec!["a".into(), "b".into()], ..Default::default() }).unwrap();
        let r = rename_case(&s, "a", "a-renamed").unwrap();
        assert_eq!(r.path, "cases/login/a-renamed.yaml");
        assert!(d.path().join("baselines/a-renamed/env/s.png").is_file());
        assert!(r.notes.iter().any(|n| n.contains("legacy")), "{:?}", r.notes);
        assert_eq!(s.project().unwrap().suites["mine"].cases, vec!["a-renamed", "b"]);

        let dup = duplicate_case(&s, "b", "b2").unwrap();
        assert_eq!(dup.path, "cases/login/b2.yaml");
        assert!(find_case(&s, "b2").unwrap().1.title.ends_with("(copy)"));

        delete_case(&s, "a-renamed", true).unwrap();
        assert!(!d.path().join("baselines/a-renamed").exists());
        assert_eq!(s.project().unwrap().suites["mine"].cases, vec!["b"]);
        assert!(find_case(&s, "a-renamed").is_err());
        // vrt.yaml was never rewritten.
        assert!(std::fs::read_to_string(d.path().join("vrt.yaml")).unwrap().starts_with("# keep me"));
    }

    #[test]
    fn rename_through_text_save() {
        let (d, s) = project();
        std::fs::create_dir_all(d.path().join("baselines/a")).unwrap();
        let (_, text) = read_case_text(&s, "a").unwrap();
        let out = save_case_text(&s, Some("a"), "", &text.replace("id: a", "id: a1")).unwrap();
        assert_eq!(out.path, "cases/a1.yaml");
        assert!(!d.path().join("cases/a.yaml").exists());
        assert!(d.path().join("baselines/a1").is_dir());
        let err = save_case_text(&s, Some("a1"), "", &text.replace("id: a", "id: b")).unwrap_err();
        assert!(err.to_string().contains("already exists"));
    }

    #[test]
    fn project_vars() {
        let (d, s) = project();
        let yaml = std::fs::read_to_string(d.path().join("vrt.yaml")).unwrap();
        std::fs::write(d.path().join("vrt.yaml"), format!("{yaml}vars:\n  host: 127.0.0.1\n  port: 47001\n")).unwrap();
        assert!(!d.path().join("vars.yaml").exists());

        // vrt.yaml variables are read-only for tools; numbers become strings.
        let (list, problems) = list_vars(&s).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(list.len(), 2);
        assert_eq!(list[1], VarInfo { name: "port".into(), value: "47001".into(), source: "vrt.yaml".into(), editable: false });
        assert!(set_var(&s, "port", "1").unwrap_err().to_string().contains("vrt.yaml"));
        assert!(remove_var(&s, "port").is_err());
        assert!(set_var(&s, "case_id", "x").is_err());
        assert!(set_var(&s, "bad name", "x").is_err());

        // vars.yaml: written by tools, merged into the project, comments in vrt.yaml kept.
        assert!(set_var(&s, "server", "${host}:${port}").unwrap().is_empty());
        let p = s.project().unwrap();
        assert_eq!(p.vars["server"], "${host}:${port}");
        assert_eq!(p.vars.len(), 3);
        assert!(std::fs::read_to_string(d.path().join("vrt.yaml")).unwrap().starts_with("# keep me"));
        let (list, _) = list_vars(&s).unwrap();
        assert!(list.iter().any(|v| v.name == "server" && v.editable && v.source == "vars.yaml"));

        // Problems are reported, the value is still saved.
        let problems = set_var(&s, "loop", "${loop}").unwrap();
        assert!(problems.iter().any(|p| p.contains("cycle")), "{problems:?}");
        assert!(remove_var(&s, "loop").unwrap());
        assert!(!remove_var(&s, "loop").unwrap());

        // A name in both files is an error when loading the project.
        std::fs::write(d.path().join("vars.yaml"), "host: 10.0.0.1\n").unwrap();
        assert!(s.project().unwrap_err().to_string().contains("both"));

        // Removing the last variable removes the file; an empty or comment-only file is fine.
        std::fs::write(d.path().join("vars.yaml"), "a: 1\n").unwrap();
        remove_var(&s, "a").unwrap();
        assert!(!d.path().join("vars.yaml").exists());
        std::fs::write(d.path().join("vars.yaml"), "# nothing yet\n").unwrap();
        assert_eq!(s.project().unwrap().vars.len(), 2);
    }

    #[test]
    fn case_validation_checks_variables() {
        let (d, s) = project();
        let yaml = std::fs::read_to_string(d.path().join("vrt.yaml")).unwrap();
        std::fs::write(d.path().join("vrt.yaml"), format!("{yaml}vars:\n  server: \"${{host}}:1\"\n")).unwrap();
        let p = s.project().unwrap();
        // The project may refer to `host` that each case defines.
        assert!(p.validate_vars().is_empty());
        let mk = |vars: &str| -> Case { serde_yaml::from_str(&format!("id: c\ntarget: app\nvars: {vars}\nsteps: [{{launch: {{}}}}]\n")).unwrap() };
        assert!(mk("{host: h}").validate(&p).is_empty());
        let issues = mk("{}").validate(&p);
        assert!(issues.iter().any(|i| i.message.contains("${host}")), "{issues:?}");
        let issues = mk("{host: h, run_id: x}").validate(&p);
        assert!(issues.iter().any(|i| i.message.contains("built in")), "{issues:?}");
    }

    #[test]
    fn suites() {
        let (_d, s) = project();
        save_suite(&s, "smoke", &Suite { description: "quick".into(), tags: vec!["smoke".into()], cases: vec!["gone".into()], ..Default::default() }).unwrap();
        let list = list_suites(&s).unwrap();
        let smoke = list.iter().find(|x| x.name == "smoke").unwrap();
        assert!(smoke.editable);
        assert_eq!(smoke.source, "suites/smoke.yaml");
        // b is a draft, so only a runs.
        assert_eq!(smoke.resolved, vec!["a"]);
        assert_eq!(smoke.missing, vec!["gone"]);
        let legacy = list.iter().find(|x| x.name == "legacy").unwrap();
        assert!(!legacy.editable);
        assert!(save_suite(&s, "legacy", &Suite::default()).is_err());
        assert!(delete_suite(&s, "legacy").is_err());
        update_suite(&s, "smoke", |x| x.cases.clear()).unwrap();
        assert!(s.project().unwrap().suites["smoke"].cases.is_empty());
        delete_suite(&s, "smoke").unwrap();
        assert!(!s.project().unwrap().suites.contains_key("smoke"));
    }

    #[test]
    fn history_and_prune() {
        let (_d, s) = project();
        let r1 = fake_run(&s, &[("a", Verdict::New)]);
        let r2 = fake_run(&s, &[("a", Verdict::Pass), ("b", Verdict::Error)]);
        let h = case_history(&s, "a", 0).unwrap();
        assert_eq!(h.iter().map(|x| x.run_id.clone()).collect::<Vec<_>>(), vec![r2.clone(), r1.clone()]);
        assert_eq!(h[0].verdict, Verdict::Pass);
        assert_eq!(case_history(&s, "a", 1).unwrap().len(), 1);
        let runs = list_runs(&s, 0).unwrap();
        assert_eq!(runs[0].run_id, r2);
        assert_eq!(runs[0].selection, "suite nightly");
        assert_eq!(runs[0].summary.errors, 1);
        assert_eq!(prune_runs(&s, 1).unwrap(), vec![r1]);
        assert_eq!(s.list_runs().unwrap(), vec![r2]);
    }
}
