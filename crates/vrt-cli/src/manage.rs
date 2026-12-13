//! `vrt case`, `vrt suite`, `vrt runs`: test-case management commands.
//! The logic is in `vrt_core::catalog`; this file parses and prints.

use anyhow::{anyhow, bail, Result};
use clap::Subcommand;
use std::path::PathBuf;
use vrt_core::catalog::{self, CaseFilter, CaseInfo, NewCase};
use vrt_core::model::{CaseStatus, Priority, Suite};
use vrt_core::store::{AssetStore, LocalStore};

/// Split repeatable, comma-separated values: `--tag a,b --tag c` → a, b, c.
pub fn split_list(v: &[String]) -> Vec<String> {
    v.iter().flat_map(|s| s.split(',')).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

fn parse_all<T: std::str::FromStr<Err = String>>(v: &[String]) -> Result<Vec<T>> {
    split_list(v).iter().map(|s| s.parse::<T>().map_err(|e| anyhow!(e))).collect()
}

#[derive(clap::Args, Debug, Default)]
pub struct FilterArgs {
    /// Cases with any of these tags (repeatable or comma-separated).
    #[arg(long)]
    pub tag: Vec<String>,
    /// Cases in this group (folder under cases/) or its sub-groups.
    #[arg(long)]
    pub group: Option<String>,
    /// p0, p1, p2, p3 (repeatable or comma-separated).
    #[arg(long)]
    pub priority: Vec<String>,
    /// active, draft, disabled (repeatable or comma-separated).
    #[arg(long)]
    pub status: Vec<String>,
    /// Latest result: pass, fail, new, unstable, error, none (repeatable or comma-separated).
    #[arg(long)]
    pub last: Vec<String>,
    /// Text in id, title, description, owner or metadata.
    #[arg(long, short = 's')]
    pub search: Option<String>,
}

impl FilterArgs {
    pub fn to_filter(&self) -> Result<CaseFilter> {
        Ok(CaseFilter {
            text: self.search.clone(),
            tags: split_list(&self.tag),
            group: self.group.clone(),
            priority: parse_all(&self.priority)?,
            status: parse_all(&self.status)?,
            last: split_list(&self.last),
        })
    }
}

/// `vrt list` with filters.
pub fn list(store: &LocalStore, f: &FilterArgs, json: bool) -> Result<i32> {
    let filter = f.to_filter()?;
    let cases: Vec<CaseInfo> = catalog::list_cases(store)?.into_iter().filter(|c| c.error.is_some() || filter.matches(c)).collect();
    if json {
        println!("{}", serde_json::to_string_pretty(&cases)?);
        return Ok(0);
    }
    for c in &cases {
        if let Some(e) = &c.error {
            println!("(invalid) {}: {e}", c.path);
            continue;
        }
        let last = c.last.as_ref().map(|l| l.verdict.as_str()).unwrap_or("-");
        let pri = c.priority.map(|p| p.as_str()).unwrap_or("-");
        let status = if c.status.is_active() { String::new() } else { format!(" ({})", c.status.as_str()) };
        println!(
            "{:<28} {:<3} {:<8} {:<16} {:>2} cp  [{}]  {}{status}",
            c.id,
            pri,
            last,
            if c.group.is_empty() { "/" } else { &c.group },
            c.checkpoints.len(),
            c.tags.join(","),
            c.title
        );
    }
    println!("{} case(s)", cases.len());
    Ok(0)
}

#[derive(Subcommand)]
pub enum CaseCmd {
    /// Show a case: metadata, steps, latest results.
    Show {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Create a case from a template as a draft.
    New {
        id: String,
        #[arg(long)]
        title: Option<String>,
        /// Folder under cases/, e.g. `login` or `menu/settings`.
        #[arg(long, default_value = "")]
        group: String,
        #[arg(long)]
        target: Option<String>,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        priority: Option<Priority>,
        #[arg(long)]
        owner: Option<String>,
        #[arg(long, default_value = "")]
        description: String,
        /// Starting steps: `capture` (launch, capture start, close), `launch` (launch, close) or `empty`.
        #[arg(long, default_value = "capture")]
        template: String,
    },
    /// Change metadata fields (rewrites the file; YAML comments are not kept).
    Set {
        ids: Vec<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// p0..p3, or `none` to clear.
        #[arg(long)]
        priority: Option<String>,
        #[arg(long)]
        status: Option<CaseStatus>,
        /// Owner, or an empty string to clear.
        #[arg(long)]
        owner: Option<String>,
        #[arg(long)]
        target: Option<String>,
        /// key=value (repeatable); an empty value removes the key.
        #[arg(long)]
        meta: Vec<String>,
    },
    /// Add or remove tags on one or more cases.
    Tag {
        ids: Vec<String>,
        #[arg(long)]
        add: Vec<String>,
        #[arg(long)]
        remove: Vec<String>,
    },
    /// Move cases to another group (folder under cases/; "" = top level).
    Mv {
        #[arg(required = true)]
        ids: Vec<String>,
        #[arg(long)]
        to: String,
    },
    /// Change a case id; moves its baselines and updates suites/*.yaml.
    Rename { id: String, new_id: String },
    /// Copy a case under a new id (as a draft, without baselines).
    Cp { id: String, new_id: String },
    /// Delete cases.
    Rm {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Also delete their baselines.
        #[arg(long)]
        baselines: bool,
    },
    /// Results of a case across runs, newest first.
    History {
        id: String,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Launch the target and record what you do in its window as steps
    /// (adapters that can record: windows). Type `c [name]` + Enter to add a
    /// checkpoint, Enter alone to stop. The steps go before the final `close`.
    Record {
        id: String,
        /// Insert after this step number (1-based) instead of before the final close.
        #[arg(long)]
        after: Option<usize>,
    },
    /// Print the path of a case file (to open it in an editor).
    Path { id: String },
    /// List groups (folders under cases/), or create one with --create.
    Groups {
        #[arg(long)]
        create: Option<String>,
    },
    /// List tags with the number of cases using each.
    Tags,
}

fn print_notes(notes: &[String], issues: &[String]) {
    for n in notes {
        println!("  {n}");
    }
    for i in issues {
        println!("  ! {i}");
    }
}

pub fn case(store: &LocalStore, cmd: CaseCmd) -> Result<i32> {
    match cmd {
        CaseCmd::Show { id, json } => {
            let info = catalog::list_cases(store)?.into_iter().find(|c| c.id == id && c.error.is_none()).ok_or_else(|| anyhow!("unknown case `{id}`"))?;
            let (_, case) = catalog::find_case(store, &id)?;
            let history = catalog::case_history(store, &id, 5)?;
            if json {
                let v = serde_json::json!({ "info": info, "case": case, "history": history });
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(0);
            }
            println!("id:          {}", info.id);
            println!("title:       {}", info.title);
            println!("file:        {}", info.path);
            println!("group:       {}", if info.group.is_empty() { "/" } else { &info.group });
            println!("target:      {}", info.target);
            println!("status:      {}", info.status.as_str());
            println!("priority:    {}", info.priority.map(|p| p.as_str()).unwrap_or("-"));
            println!("owner:       {}", info.owner.as_deref().unwrap_or("-"));
            println!("tags:        {}", info.tags.join(", "));
            for (k, v) in &info.meta {
                println!("meta.{k}: {v}");
            }
            if !info.description.is_empty() {
                println!("description:");
                for l in info.description.lines() {
                    println!("  {l}");
                }
            }
            println!("steps:       {}", case.steps.iter().map(|s| s.kind()).collect::<Vec<_>>().join(" → "));
            println!("checkpoints: {}", info.checkpoints.join(", "));
            println!("recent runs:");
            if history.is_empty() {
                println!("  (none)");
            }
            for h in history {
                println!("  {}  {:<8} {}", h.run_id, h.verdict.as_str(), h.env_key);
            }
            Ok(0)
        }
        CaseCmd::New { id, title, group, target, tag, priority, owner, description, template } => {
            let out = catalog::new_case(
                store,
                &NewCase {
                    id,
                    title: title.unwrap_or_default(),
                    group,
                    target,
                    tags: split_list(&tag),
                    priority,
                    owner,
                    description,
                    template: Some(template),
                    ..Default::default()
                },
            )?;
            println!("created {} (status: draft; set `status: active` or run `vrt case set {} --status active` when it is ready)", out.path, out.id);
            print_notes(&out.notes, &out.issues);
            Ok(0)
        }
        CaseCmd::Set { ids, title, description, priority, status, owner, target, meta } => {
            if ids.is_empty() {
                bail!("name at least one case id");
            }
            let priority = match priority.as_deref() {
                None => None,
                Some("none" | "") => Some(None),
                Some(p) => Some(Some(p.parse::<Priority>().map_err(|e| anyhow!(e))?)),
            };
            let mut kv = Vec::new();
            for m in &meta {
                let (k, v) = m.split_once('=').ok_or_else(|| anyhow!("--meta needs key=value, got {m:?}"))?;
                kv.push((k.trim().to_string(), v.trim().to_string()));
            }
            for id in &ids {
                catalog::update_case(store, id, |c| {
                    if let Some(t) = &title {
                        c.title = t.clone();
                    }
                    if let Some(d) = &description {
                        c.description = d.clone();
                    }
                    if let Some(p) = priority {
                        c.priority = p;
                    }
                    if let Some(s) = status {
                        c.status = s;
                    }
                    if let Some(o) = &owner {
                        c.owner = if o.is_empty() { None } else { Some(o.clone()) };
                    }
                    if let Some(t) = &target {
                        c.target = t.clone();
                    }
                    for (k, v) in &kv {
                        if v.is_empty() {
                            c.meta.remove(k);
                        } else {
                            c.meta.insert(k.clone(), v.clone());
                        }
                    }
                    Ok(())
                })?;
                println!("updated {id}");
            }
            Ok(0)
        }
        CaseCmd::Tag { ids, add, remove } => {
            let (add, remove) = (split_list(&add), split_list(&remove));
            if add.is_empty() && remove.is_empty() {
                bail!("give --add and/or --remove");
            }
            let changed = catalog::set_tags(store, &ids, &add, &remove)?;
            println!("{} of {} case(s) changed", changed.len(), ids.len());
            Ok(0)
        }
        CaseCmd::Mv { ids, to } => {
            for id in ids {
                println!("{id} → {}", catalog::move_case(store, &id, &to)?);
            }
            Ok(0)
        }
        CaseCmd::Rename { id, new_id } => {
            let out = catalog::rename_case(store, &id, &new_id)?;
            println!("renamed {id} → {} ({})", out.id, out.path);
            print_notes(&out.notes, &out.issues);
            Ok(0)
        }
        CaseCmd::Cp { id, new_id } => {
            let out = catalog::duplicate_case(store, &id, &new_id)?;
            println!("copied {id} → {} ({}, draft)", out.id, out.path);
            print_notes(&out.notes, &out.issues);
            Ok(0)
        }
        CaseCmd::Rm { ids, baselines } => {
            for id in ids {
                print_notes(&catalog::delete_case(store, &id, baselines)?, &[]);
            }
            Ok(0)
        }
        CaseCmd::Record { id, after } => record(store, &id, after),
        CaseCmd::History { id, limit, json } => {
            let h = catalog::case_history(store, &id, limit)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&h)?);
                return Ok(0);
            }
            if h.is_empty() {
                println!("{id} has not run yet");
            }
            for r in h {
                let cps: Vec<String> = r
                    .checkpoints
                    .iter()
                    .map(|c| format!("{}={}{}", c.name, c.verdict.as_str(), c.diff_ratio.map(|d| format!("({:.3}%)", d * 100.0)).unwrap_or_default()))
                    .collect();
                println!("{}  {:<8} {:>6} ms  {}  {}", r.run_id, r.verdict.as_str(), r.duration_ms, r.env_key, cps.join(" "));
                if let Some(e) = r.error {
                    println!("    {e}");
                }
            }
            Ok(0)
        }
        CaseCmd::Path { id } => {
            println!("{}", catalog::find_case(store, &id)?.0.display());
            Ok(0)
        }
        CaseCmd::Groups { create } => {
            if let Some(g) = create {
                catalog::create_group(store, &g)?;
                println!("created cases/{}", catalog::check_group(&g)?);
                return Ok(0);
            }
            let cases = catalog::list_cases(store)?;
            println!("{:<30} {}", "/", cases.iter().filter(|c| c.group.is_empty()).count());
            for g in catalog::list_groups(store)? {
                println!("{g:<30} {}", cases.iter().filter(|c| c.group == g).count());
            }
            Ok(0)
        }
        CaseCmd::Tags => {
            for (t, n) in catalog::tag_counts(&catalog::list_cases(store)?) {
                println!("{t:<24} {n}");
            }
            Ok(0)
        }
    }
}

#[derive(Subcommand)]
pub enum VarCmd {
    /// List project variables and the file each one is defined in.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Set a variable in vars.yaml (variables in vrt.yaml are edited there).
    Set { name: String, value: String },
    /// Remove a variable from vars.yaml.
    Rm { name: String },
}

pub fn var(store: &LocalStore, cmd: VarCmd) -> Result<i32> {
    match cmd {
        VarCmd::List { json } => {
            let (list, problems) = catalog::list_vars(store)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&serde_json::json!({ "vars": list, "problems": problems }))?);
            } else {
                if list.is_empty() {
                    println!("no project variables (add one with: vrt var set NAME VALUE)");
                }
                let w = list.iter().map(|v| v.name.len()).max().unwrap_or(0);
                for v in &list {
                    println!("{:<w$}  {:<9}  {}", v.name, v.source, v.value);
                }
                for p in &problems {
                    println!("✗ {p}");
                }
            }
            Ok(if problems.is_empty() { 0 } else { 2 })
        }
        VarCmd::Set { name, value } => {
            let problems = catalog::set_var(store, &name, &value)?;
            println!("set {name} in {}", vrt_core::store::VARS_FILE);
            for p in &problems {
                println!("✗ {p}");
            }
            Ok(if problems.is_empty() { 0 } else { 2 })
        }
        VarCmd::Rm { name } => {
            if catalog::remove_var(store, &name)? {
                println!("removed {name} from {}", vrt_core::store::VARS_FILE);
                Ok(0)
            } else {
                bail!("no variable `{name}` in {}", vrt_core::store::VARS_FILE)
            }
        }
    }
}

#[derive(Subcommand)]
pub enum SuiteCmd {
    /// List suites and the cases each one runs.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Show one suite.
    Show { name: String },
    /// Create a suite in suites/<name>.yaml.
    New {
        name: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        case: Vec<String>,
    },
    /// Add tags or cases to a suite in suites/.
    Add {
        name: String,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        case: Vec<String>,
    },
    /// Remove tags or cases from a suite in suites/.
    Remove {
        name: String,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        case: Vec<String>,
    },
    /// Change the description of a suite in suites/.
    Describe { name: String, description: String },
    /// Delete suites/<name>.yaml.
    Rm { name: String },
}

pub fn suite(store: &LocalStore, cmd: SuiteCmd) -> Result<i32> {
    match cmd {
        SuiteCmd::List { json } => {
            let list = catalog::list_suites(store)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(0);
            }
            for s in list {
                println!("{:<20} {:>3} case(s)  {:<22} {}", s.name, s.resolved.len(), s.source, s.suite.description);
            }
            Ok(0)
        }
        SuiteCmd::Show { name } => {
            let s = catalog::list_suites(store)?.into_iter().find(|s| s.name == name).ok_or_else(|| anyhow!("unknown suite `{name}`"))?;
            println!("suite:       {}", s.name);
            println!("file:        {}{}", s.source, if s.editable { "" } else { " (edit by hand)" });
            if !s.suite.description.is_empty() {
                println!("description: {}", s.suite.description);
            }
            println!("tags:        {}", s.suite.tags.join(", "));
            println!("cases:       {}", s.suite.cases.join(", "));
            if !s.suite.threshold.is_empty() {
                println!("threshold:   {}", serde_json::to_string(&s.suite.threshold)?);
            }
            println!("runs:        {} ({} case(s))", s.resolved.join(", "), s.resolved.len());
            for m in &s.missing {
                println!("! unknown case `{m}`");
            }
            Ok(0)
        }
        SuiteCmd::New { name, description, tag, case } => {
            if store.project()?.suites.contains_key(&name) {
                bail!("suite `{name}` already exists");
            }
            let p = catalog::save_suite(store, &name, &Suite { description, tags: split_list(&tag), cases: split_list(&case), ..Default::default() })?;
            println!("created {p}");
            Ok(0)
        }
        SuiteCmd::Add { name, tag, case } => {
            let (tag, case) = (split_list(&tag), split_list(&case));
            catalog::update_suite(store, &name, |s| {
                for t in tag {
                    if !s.tags.contains(&t) {
                        s.tags.push(t);
                    }
                }
                for c in case {
                    if !s.cases.contains(&c) {
                        s.cases.push(c);
                    }
                }
            })?;
            println!("updated suite {name}");
            Ok(0)
        }
        SuiteCmd::Remove { name, tag, case } => {
            let (tag, case) = (split_list(&tag), split_list(&case));
            catalog::update_suite(store, &name, |s| {
                s.tags.retain(|t| !tag.contains(t));
                s.cases.retain(|c| !case.contains(c));
            })?;
            println!("updated suite {name}");
            Ok(0)
        }
        SuiteCmd::Describe { name, description } => {
            catalog::update_suite(store, &name, |s| s.description = description)?;
            println!("updated suite {name}");
            Ok(0)
        }
        SuiteCmd::Rm { name } => {
            catalog::delete_suite(store, &name)?;
            println!("deleted suite {name}");
            Ok(0)
        }
    }
}

#[derive(Subcommand)]
pub enum RunsCmd {
    /// List runs, newest first.
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Delete runs.
    Rm {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Delete all but the newest N runs.
    Prune {
        #[arg(long)]
        keep: usize,
    },
}

pub fn runs(store: &LocalStore, cmd: Option<RunsCmd>) -> Result<i32> {
    match cmd.unwrap_or(RunsCmd::List { limit: 20, json: false }) {
        RunsCmd::List { limit, json } => print_runs(catalog::list_runs(store, limit)?, json),
        RunsCmd::Rm { ids } => {
            for id in ids {
                store.delete_run(&id)?;
                println!("deleted run {id}");
            }
            Ok(0)
        }
        RunsCmd::Prune { keep } => {
            let gone = catalog::prune_runs(store, keep)?;
            println!("deleted {} run(s)", gone.len());
            Ok(0)
        }
    }
}

/// Print runs in the given order (`vrt runs`: newest first; `vrt list --runs`: oldest first).
pub fn print_runs(list: Vec<catalog::RunInfo>, json: bool) -> Result<i32> {
    if json {
        println!("{}", serde_json::to_string_pretty(&list)?);
        return Ok(0);
    }
    {
        for r in list {
            let s = &r.summary;
            println!(
                "{:<20} {:<20} {:>3} cases: {} pass, {} fail, {} new, {} unstable, {} error{}",
                r.run_id,
                if r.selection.is_empty() { "-" } else { &r.selection },
                s.cases,
                s.passed,
                s.failed,
                s.new,
                s.unstable,
                s.errors,
                r.aborted.map(|a| format!("  (aborted: {a})")).unwrap_or_default()
            );
        }
        Ok(0)
    }
}

/// Start the desktop app next to `vrt`.
pub fn gui(project: Option<PathBuf>) -> Result<i32> {
    let name = format!("pixelwarden-gui{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe()?;
    let dir = exe.parent().ok_or_else(|| anyhow!("no exe folder"))?;
    let path = [dir.join(&name), dir.parent().map(|p| p.join(&name)).unwrap_or_default()]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("{name} not found next to vrt"))?;
    let root = match project {
        Some(p) => p,
        None => LocalStore::discover(&std::env::current_dir()?).map(|s| s.root().to_path_buf()).unwrap_or_else(|_| std::env::current_dir().unwrap_or_default()),
    };
    std::process::Command::new(path).arg(root).spawn()?;
    Ok(0)
}

fn record(store: &LocalStore, id: &str, after: Option<usize>) -> Result<i32> {
    use std::io::BufRead;
    use vrt_core::model::{Checkpoint, Step};
    let (_, case) = catalog::find_case(store, id)?;
    let project = store.project()?;
    let mut s = vrt_core::authoring::AuthorSession::open(store.root(), &project, &case.target, &case.id, &case.vars, &mut vrt_core::runner::ProcessAdapterFactory::default())?;
    if !s.caps.record {
        bail!("the `{}` adapter cannot record input; use the step editor in the app (`vrt gui`) to click and type on a live view", s.caps.adapter);
    }
    let info = s.exec(&Step::Launch {})?;
    eprintln!("launched: {}", info.message);
    let mut names: Vec<String> = case.steps.iter().filter_map(|st| if let Step::Capture(c) = st { Some(c.name.clone()) } else { None }).collect();
    let mut recorded: Vec<Step> = Vec::new();
    s.record_start()?;
    eprintln!("recording: use the app window. `c [name]` + Enter adds a checkpoint, Enter alone stops.");
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        let Some(rest) = line.strip_prefix('c').map(str::trim) else {
            eprintln!("? `c [name]` adds a checkpoint, Enter alone stops");
            continue;
        };
        recorded.extend(s.record_stop()?);
        let name = if rest.is_empty() {
            (1..).map(|i| if i == 1 { "start".to_string() } else { format!("screen{i}") }).find(|n| !names.contains(n)).unwrap()
        } else {
            rest.to_string()
        };
        names.push(name.clone());
        recorded.push(Step::Capture(Checkpoint {
            name: name.clone(),
            region: None,
            masks: vec![],
            algorithm: Default::default(),
            threshold: Default::default(),
            stable: true,
            stabilize: None,
        }));
        eprintln!("+ checkpoint {name}");
        s.record_start()?;
    }
    recorded.extend(s.record_stop()?);
    s.close();
    if recorded.is_empty() {
        eprintln!("nothing recorded; {id} unchanged");
        return Ok(0);
    }
    let mut steps = case.steps.clone();
    let at = match after {
        Some(n) => n.min(steps.len()),
        None => match steps.last() {
            Some(Step::Close {}) => steps.len() - 1,
            _ => steps.len(),
        },
    };
    let n = recorded.len();
    for (i, st) in recorded.into_iter().enumerate() {
        steps.insert(at + i, st);
    }
    let out = catalog::set_steps(store, id, &steps)?;
    println!("recorded {n} step(s) into {} (steps {}-{})", out.path, at + 1, at + n);
    for i in &out.issues {
        println!("  ! {i}");
    }
    Ok(0)
}
