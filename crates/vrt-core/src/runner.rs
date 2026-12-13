//! RunService: selects cases, drives adapters step by step, compares
//! checkpoints with baselines, records results and emits progress events
//! (printed by the CLI, rendered live by the GUI).

use crate::adapter::{unsupported_steps, Adapter, EnvInfo, InputAction, LaunchSpec};
use crate::compare::{self, crop, mask_bitmap};
use crate::envkey::env_key;
use crate::model::{Case, Checkpoint, ClickImage, PacketStep, Project, Proto, ScriptStep, Step, Target, Threshold};
use crate::result::{CaseResult, CheckpointResult, RunResult, StepLog, Verdict};
use crate::stabilize::{wait_stable, StabilizeError};
use crate::store::{sha256_image, AssetStore, ResultStore};
use crate::vars::{expand, vars_from_output};
use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Progress events.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // short-lived events, boxing buys nothing
pub enum RunEvent {
    /// `workers`: cases that run at the same time (1 = one after another).
    RunStarted { run_id: String, cases: Vec<String>, workers: usize },
    /// `instance`: the worker (1-based) that runs the case.
    CaseStarted { case_id: String, title: String, instance: usize },
    EnvDetected { case_id: String, env_key: String, env: EnvInfo },
    StepFinished { case_id: String, index: usize, kind: String, ok: bool, message: String, duration_ms: u64 },
    Checkpoint { case_id: String, result: CheckpointResult },
    CaseFinished { case_id: String, verdict: Verdict, error: Option<String>, instance: usize },
    RunFinished { run_id: String, summary: crate::result::Summary },
}

/// Opens adapters by name. The default opens `vrt-adapter-<name>` processes.
pub trait AdapterFactory {
    fn open(&mut self, name: &str, tmp_dir: &Path) -> Result<Box<dyn Adapter>>;

    /// A factory for another parallel worker whose adapters get `env` on top
    /// of the inherited environment. Factories that can't be used from other
    /// threads keep the default, and parallel runs with them fail.
    fn fork(&self, env: &BTreeMap<String, String>) -> Result<Box<dyn AdapterFactory + Send>> {
        let _ = env;
        bail!("this adapter factory cannot run cases in parallel")
    }
}

/// Starts adapters as `vrt-adapter-<name>` processes.
#[derive(Debug, Clone, Default)]
pub struct ProcessAdapterFactory {
    /// Extra environment for the adapter processes (and so for the targets they start).
    pub env: BTreeMap<String, String>,
}

impl AdapterFactory for ProcessAdapterFactory {
    fn fork(&self, env: &BTreeMap<String, String>) -> Result<Box<dyn AdapterFactory + Send>> {
        let mut all = self.env.clone();
        all.extend(env.iter().map(|(k, v)| (k.clone(), v.clone())));
        Ok(Box::new(ProcessAdapterFactory { env: all }))
    }

    fn open(&mut self, name: &str, tmp_dir: &Path) -> Result<Box<dyn Adapter>> {
        let exe = crate::rpc::find_adapter(name).ok_or_else(|| {
            anyhow!(
                "adapter `{name}` not found: put vrt-adapter-{name}{} next to vrt or on PATH, or set VRT_ADAPTER_{}",
                std::env::consts::EXE_SUFFIX,
                name.to_uppercase()
            )
        })?;
        Ok(Box::new(crate::rpc::RpcAdapter::spawn_with_env(name, &exe, tmp_dir, &self.env)?))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Selection {
    /// Case ids (exact) to run; empty = all (subject to tags/suite).
    pub cases: Vec<String>,
    /// Run cases having any of these tags.
    pub tags: Vec<String>,
    pub suite: Option<String>,
    /// Variables set for this run only (`vrt run --var`); they override
    /// project and case variables.
    pub vars: BTreeMap<String, String>,
}

/// Pick the cases to run. Returns the cases plus the suite threshold override.
pub fn select_cases(project: &Project, all: Vec<Case>, sel: &Selection) -> Result<(Vec<Case>, Threshold)> {
    let mut want_ids: Vec<String> = sel.cases.clone();
    let mut want_tags: Vec<String> = sel.tags.clone();
    let mut th = Threshold::default();
    if let Some(name) = &sel.suite {
        let s = project.suites.get(name).ok_or_else(|| anyhow!("unknown suite `{name}`"))?;
        want_ids.extend(s.cases.iter().cloned());
        want_tags.extend(s.tags.iter().cloned());
        th = s.threshold.clone();
    }
    for id in &want_ids {
        if !all.iter().any(|c| &c.id == id) {
            bail!("unknown case `{id}`");
        }
    }
    let everything = want_ids.is_empty() && want_tags.is_empty();
    // Draft and disabled cases only run when named by id on the command line
    // (or picked in the GUI), not when they come in through "all", a tag or a suite.
    let picked = all
        .into_iter()
        .filter(|c| {
            sel.cases.contains(&c.id) || (c.status.is_active() && (everything || want_ids.contains(&c.id) || c.tags.iter().any(|t| want_tags.contains(t))))
        })
        .collect();
    Ok((picked, th))
}

pub struct Runner<'a, A: AssetStore + Sync + ?Sized, R: ResultStore + Sync + ?Sized> {
    pub assets: &'a A,
    pub results: &'a R,
    pub factory: &'a mut dyn AdapterFactory,
    pub on_event: &'a mut dyn FnMut(&RunEvent),
    /// Stop after the first case that is not `pass`.
    pub fail_fast: bool,
    /// Cases to run at the same time; `None` = `parallel.workers` from `vrt.yaml`.
    pub workers: Option<usize>,
}

/// The slot a case runs in. With one worker there is a single instance (1 of 1).
#[derive(Debug, Clone, Default)]
pub struct Instance {
    /// 1-based.
    pub index: usize,
    pub count: usize,
    /// `parallel.instances[index - 1]`.
    pub vars: BTreeMap<String, String>,
    /// Extra environment for this instance's adapter processes and scripts
    /// (`DISPLAY` of its Xvfb).
    pub env: BTreeMap<String, String>,
    /// A folder of this instance inside the run folder (`${instance_dir}`),
    /// for files the target or scripts of this instance should keep apart.
    pub dir: PathBuf,
}

impl Instance {
    /// Instance 1 of 1, as used outside runs (authoring).
    pub fn single(project: &Project, dir: PathBuf) -> Self {
        Instance { index: 1, count: 1, vars: project.instance_layer().clone(), env: BTreeMap::new(), dir }
    }
}

/// What a worker sends to the thread that owns the event callback and the result.
#[allow(clippy::large_enum_variant)] // short-lived messages, boxing buys nothing
enum WorkerMsg {
    Event(RunEvent),
    Done { index: usize, result: CaseResult, env_problem: Option<String> },
}

impl<'a, A: AssetStore + Sync + ?Sized, R: ResultStore + Sync + ?Sized> Runner<'a, A, R> {
    pub fn run(&mut self, sel: &Selection) -> Result<RunResult> {
        let project = self.assets.project()?;
        let var_problems = project.validate_vars();
        if !var_problems.is_empty() {
            bail!("project variables: {}", var_problems.join("; "));
        }
        for k in sel.vars.keys() {
            if crate::vars::is_builtin(k) || !crate::vars::valid_var_name(k) {
                bail!("cannot set variable `{k}` for a run");
            }
        }
        let mut parsed = Vec::new();
        for e in self.assets.cases()? {
            match e.case {
                Ok(c) => parsed.push(c),
                Err(err) => bail!("{}: {err}", e.path.display()),
            }
        }
        let mut ids = std::collections::BTreeSet::new();
        for c in &parsed {
            if !ids.insert(c.id.clone()) {
                bail!("duplicate case id `{}`", c.id);
            }
        }
        let (cases, suite_th) = select_cases(&project, parsed, sel)?;
        if cases.is_empty() {
            bail!("no cases selected");
        }
        let asked = self.workers.unwrap_or_else(|| project.parallel.default_workers());
        if asked == 0 {
            bail!("--workers must be at least 1");
        }
        let listed = project.parallel.instances.len();
        if listed > 0 && asked > listed {
            bail!("{asked} workers asked for but parallel.instances lists only {listed}");
        }
        let workers = asked.min(cases.len());
        let run_id = self.results.new_run()?;
        let run_dir = self.results.run_dir(&run_id);
        let started = chrono::Local::now();
        (self.on_event)(&RunEvent::RunStarted { run_id: run_id.clone(), cases: cases.iter().map(|c| c.id.clone()).collect(), workers });

        let mut run = RunResult {
            run_id: run_id.clone(),
            project: project.name.clone(),
            started_at: started.to_rfc3339(),
            finished_at: String::new(),
            host: hostname(),
            cases: vec![],
            summary: Default::default(),
            aborted: None,
            selection: Some(crate::result::RunSelection { cases: sel.cases.clone(), tags: sel.tags.clone(), suite: sel.suite.clone(), vars: sel.vars.clone() }),
            workers: (workers > 1).then_some(workers),
        };
        let base_th = project.defaults.threshold.overlay(&suite_th);

        // Instances and their displays. Xvfb servers live until the run ends.
        let mut displays = Vec::new();
        let mut instances = Vec::new();
        for i in 1..=workers {
            let mut inst = Instance {
                index: i,
                count: workers,
                vars: project.parallel.instances.get(i - 1).cloned().unwrap_or_default(),
                env: BTreeMap::new(),
                dir: run_dir.join("instances").join(i.to_string()),
            };
            std::fs::create_dir_all(&inst.dir).with_context(|| format!("creating {}", inst.dir.display()))?;
            if project.parallel.xvfb {
                let screen = project.parallel.xvfb_screen.as_deref().unwrap_or(crate::xvfb::DEFAULT_SCREEN);
                let x = crate::xvfb::Xvfb::start(screen).with_context(|| format!("starting Xvfb for instance {i}"))?;
                inst.env.insert("DISPLAY".into(), x.display());
                displays.push(x);
            }
            instances.push(inst);
        }

        if workers == 1 && instances[0].env.is_empty() {
            // One worker: run in this thread with the caller's factory.
            let inst = &instances[0];
            let mut exec = CaseExec { assets: self.assets, results: self.results, factory: &mut *self.factory, on_event: &mut *self.on_event };
            for case in &cases {
                if crate::cancel::is_cancelled() {
                    run.aborted = Some("cancelled by user".into());
                }
                if run.aborted.is_some() {
                    break;
                }
                let (result, env_problem) = exec.exec_case(&project, case, &base_th, &sel.vars, &run_id, &run_dir, inst);
                if env_problem.is_some() {
                    run.aborted = env_problem;
                }
                let verdict = result.verdict;
                run.cases.push(result);
                run.compute_summary();
                self.results.save_result(&run)?;
                if self.fail_fast && verdict != Verdict::Pass {
                    break;
                }
            }
        } else {
            self.run_parallel(&project, &cases, &base_th, sel, &run_id, &run_dir, &instances, &mut run)?;
        }
        drop(displays);
        let _ = std::fs::remove_dir_all(run_dir.join(".tmp"));
        if crate::cancel::is_cancelled() && run.aborted.is_none() {
            run.aborted = Some("cancelled by user".into());
        }
        run.finished_at = chrono::Local::now().to_rfc3339();
        run.compute_summary();
        self.results.save_result(&run)?;
        (self.on_event)(&RunEvent::RunFinished { run_id: run_id.clone(), summary: run.summary.clone() });
        Ok(run)
    }

    /// Several workers, one thread each. Each takes the next case that has
    /// not started yet; results are kept in selection order.
    #[allow(clippy::too_many_arguments)]
    fn run_parallel(
        &mut self,
        project: &Project,
        cases: &[Case],
        base_th: &Threshold,
        sel: &Selection,
        run_id: &str,
        run_dir: &Path,
        instances: &[Instance],
        run: &mut RunResult,
    ) -> Result<()> {
        let mut factories = Vec::new();
        for inst in instances {
            factories.push(self.factory.fork(&inst.env)?);
        }
        let next = AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let mut slots: Vec<Option<CaseResult>> = vec![None; cases.len()];
        let (assets, results) = (self.assets, self.results);
        let (tx, rx) = mpsc::channel::<WorkerMsg>();
        std::thread::scope(|s| -> Result<()> {
            for (inst, mut factory) in instances.iter().zip(factories) {
                let tx = tx.clone();
                let (next, stop) = (&next, &stop);
                s.spawn(move || {
                    let ev_tx = tx.clone();
                    let mut send = move |ev: &RunEvent| {
                        let _ = ev_tx.send(WorkerMsg::Event(ev.clone()));
                    };
                    let mut exec = CaseExec { assets, results, factory: factory.as_mut(), on_event: &mut send };
                    loop {
                        if stop.load(Ordering::SeqCst) || crate::cancel::is_cancelled() {
                            break;
                        }
                        let index = next.fetch_add(1, Ordering::SeqCst);
                        let Some(case) = cases.get(index) else { break };
                        let (result, env_problem) = exec.exec_case(project, case, base_th, &sel.vars, run_id, run_dir, inst);
                        if tx.send(WorkerMsg::Done { index, result, env_problem }).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            let mut save_err = None;
            for msg in rx {
                match msg {
                    WorkerMsg::Event(ev) => (self.on_event)(&ev),
                    WorkerMsg::Done { index, result, env_problem } => {
                        if env_problem.is_some() && run.aborted.is_none() {
                            run.aborted = env_problem;
                            stop.store(true, Ordering::SeqCst);
                        }
                        if self.fail_fast && result.verdict != Verdict::Pass {
                            stop.store(true, Ordering::SeqCst);
                        }
                        slots[index] = Some(result);
                        run.cases = slots.iter().flatten().cloned().collect();
                        run.compute_summary();
                        if let Err(e) = results.save_result(run) {
                            // Stop handing out cases; report the error after the workers end.
                            stop.store(true, Ordering::SeqCst);
                            save_err.get_or_insert(e);
                        }
                    }
                }
            }
            save_err.map_or(Ok(()), Err)
        })
    }
}

/// Runs cases one after another for one worker.
struct CaseExec<'x, A: AssetStore + ?Sized, R: ResultStore + ?Sized> {
    assets: &'x A,
    results: &'x R,
    factory: &'x mut dyn AdapterFactory,
    on_event: &'x mut dyn FnMut(&RunEvent),
}

impl<'x, A: AssetStore + ?Sized, R: ResultStore + ?Sized> CaseExec<'x, A, R> {
    /// Run one case and build its result. Also returns an environment
    /// problem (locked screen, ...) that should stop the whole run.
    #[allow(clippy::too_many_arguments)]
    fn exec_case(
        &mut self,
        project: &Project,
        case: &Case,
        base_th: &Threshold,
        run_vars: &BTreeMap<String, String>,
        run_id: &str,
        run_dir: &Path,
        inst: &Instance,
    ) -> (CaseResult, Option<String>) {
        (self.on_event)(&RunEvent::CaseStarted { case_id: case.id.clone(), title: case.title.clone(), instance: inst.index });
        let mut ctx = CaseCtx::new(run_id, &case.id, run_dir.to_path_buf(), inst);
        let result = self.run_case(project, case, base_th, run_vars, &mut ctx);
        let (verdict, error) = match &result {
            Ok(()) => (ctx.checkpoints.iter().map(|c| c.verdict).max().unwrap_or(Verdict::Pass), None),
            Err(e) => (Verdict::Error, Some(format!("{e:#}"))),
        };
        (self.on_event)(&RunEvent::CaseFinished { case_id: case.id.clone(), verdict, error: error.clone(), instance: inst.index });
        let r = CaseResult {
            id: case.id.clone(),
            title: case.title.clone(),
            target: case.target.clone(),
            env_key: ctx.env_key.clone().unwrap_or_default(),
            verdict,
            error,
            checkpoints: std::mem::take(&mut ctx.checkpoints),
            steps: std::mem::take(&mut ctx.steps),
            duration_ms: ctx.started.elapsed().as_millis() as u64,
            instance: (inst.count > 1).then_some(inst.index),
        };
        (r, ctx.env_problem.take())
    }

    fn run_case(&mut self, project: &Project, case: &Case, base_th: &Threshold, run_vars: &BTreeMap<String, String>, ctx: &mut CaseCtx) -> Result<()> {
        let issues = case.validate(project);
        if !issues.is_empty() {
            bail!("invalid case: {}", issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "));
        }
        ctx.resolve_vars(self.assets.root(), &project.vars, &case.vars, run_vars)?;
        let target = &project.targets.get(&case.target).unwrap().for_os(std::env::consts::OS);
        // Per instance: workers must not remove each other's files.
        let tmp = ctx.run_dir.join(".tmp").join(ctx.vars.get("instance").cloned().unwrap_or_default());
        let mut adapter = self.factory.open(&target.adapter, &tmp)?;
        let r = self.run_steps(project, case, target, base_th, adapter.as_mut(), ctx);
        // Cleanup always runs.
        for mut c in ctx.background.drain(..) {
            crate::proc::kill_tree(&mut c);
        }
        let closed = adapter.close().is_ok();
        let _ = adapter.shutdown();
        // The adapter died (crash, Ctrl+C) before closing the app: don't leave it running.
        if !closed {
            if let Some(pid) = ctx.app_pid.take() {
                crate::proc::kill_pid_tree(pid);
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        r
    }

    fn run_steps(&mut self, project: &Project, case: &Case, target: &Target, base_th: &Threshold, adapter: &mut dyn Adapter, ctx: &mut CaseCtx) -> Result<()> {
        let caps = adapter.capabilities().context("adapter capabilities")?;
        let unsupported = unsupported_steps(case, &caps);
        if !unsupported.is_empty() {
            bail!("unsupported steps: {}", unsupported.iter().map(|(i, m)| format!("step {}: {m}", i + 1)).collect::<Vec<_>>().join("; "));
        }
        let env = adapter.environment().context("adapter environment")?;
        if !env.problems.is_empty() {
            let p = format!("environment not usable: {}", env.problems.join("; "));
            ctx.env_problem = Some(p.clone());
            bail!(p);
        }
        let key = env_key(&project.env_key, &env);
        ctx.env_key = Some(key.clone());
        (self.on_event)(&RunEvent::EnvDetected { case_id: case.id.clone(), env_key: key.clone(), env });

        let root = self.assets.root().to_path_buf();

        for (i, step) in case.steps.iter().enumerate() {
            if crate::cancel::is_cancelled() {
                return Err(crate::cancel::Cancelled.into());
            }
            let t0 = Instant::now();
            let r = self.exec_step(project, case, target, base_th, &key, &root, adapter, ctx, step);
            let (ok, message) = match &r {
                Ok(m) => (true, m.clone()),
                Err(e) => (false, format!("{e:#}")),
            };
            let log = StepLog { index: i, kind: step.kind().into(), ok, message: message.clone(), duration_ms: t0.elapsed().as_millis() as u64 };
            (self.on_event)(&RunEvent::StepFinished { case_id: case.id.clone(), index: i, kind: log.kind.clone(), ok, message, duration_ms: log.duration_ms });
            ctx.steps.push(log);
            if let Err(e) = r {
                return Err(e.context(format!("step {} ({})", i + 1, step.kind())));
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn exec_step(
        &mut self,
        project: &Project,
        case: &Case,
        target: &Target,
        base_th: &Threshold,
        env_key: &str,
        root: &Path,
        adapter: &mut dyn Adapter,
        ctx: &mut CaseCtx,
        step: &Step,
    ) -> Result<String> {
        let x = |s: &str, ctx: &CaseCtx| expand(s, &ctx.vars).map_err(|e| anyhow!(e));
        match step {
            Step::Launch {} => {
                let spec = launch_spec(target, root, &ctx.vars)?;
                let info = adapter.launch(&spec)?;
                if let Some(pid) = info.pid {
                    ctx.vars.insert("pid".into(), pid.to_string());
                }
                ctx.app_pid = info.pid;
                if let Some(w) = info.window {
                    ctx.vars.insert("window".into(), w.to_string());
                }
                let mut msg = format!("{} {}x{} @{}dpi", info.title, info.width, info.height, info.dpi);
                for (k, v) in &info.details {
                    msg.push_str(&format!(", {k}: {v}"));
                }
                Ok(msg)
            }
            Step::Close {} => {
                adapter.close()?;
                ctx.app_pid = None;
                Ok(String::new())
            }
            Step::Wait { ms } => {
                crate::cancel::sleep(Duration::from_millis(*ms))?;
                Ok(String::new())
            }
            Step::WaitStable { stabilize, masks } => {
                let cfg = stabilize.clone().unwrap_or_else(|| project.defaults.stabilize.clone());
                let s = wait_stable(|| adapter.capture(None), &cfg, masks, None)?;
                Ok(format!("stable after {} frames, {} ms", s.frames, s.elapsed.as_millis()))
            }
            Step::Click { x: px, y: py, button, double } => {
                adapter.input(&InputAction::Click { x: *px, y: *py, button: *button, double: *double })?;
                Ok(String::new())
            }
            Step::MouseMove { x: px, y: py } => {
                adapter.input(&InputAction::MouseMove { x: *px, y: *py })?;
                Ok(String::new())
            }
            Step::Drag { from, to, button } => {
                adapter.input(&InputAction::Drag { from: *from, to: *to, button: *button })?;
                Ok(String::new())
            }
            Step::Scroll { x: px, y: py, dx, dy } => {
                adapter.input(&InputAction::Scroll { x: *px, y: *py, dx: *dx, dy: *dy })?;
                Ok(String::new())
            }
            Step::Key { key, repeat } => {
                let key = x(key, ctx)?;
                for _ in 0..*repeat {
                    adapter.input(&InputAction::Key { key: key.clone() })?;
                }
                Ok(String::new())
            }
            Step::Type { text } => {
                adapter.input(&InputAction::Type { text: x(text, ctx)? })?;
                Ok(String::new())
            }
            Step::Capture(cp) => {
                let r = self.capture_checkpoint(project, case, base_th, env_key, adapter, ctx, cp)?;
                let msg = format!("{} {}", r.name, r.verdict);
                (self.on_event)(&RunEvent::Checkpoint { case_id: case.id.clone(), result: r.clone() });
                ctx.checkpoints.push(r);
                Ok(msg)
            }
            Step::Script(sc) => run_script(project, root, ctx, sc),
            Step::Packet(p) => send_packet(ctx, p),
            Step::ClickImage(ci) => self.click_image(root, case, adapter, ctx, ci),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_checkpoint(
        &mut self,
        project: &Project,
        case: &Case,
        base_th: &Threshold,
        env_key: &str,
        adapter: &mut dyn Adapter,
        ctx: &mut CaseCtx,
        cp: &Checkpoint,
    ) -> Result<CheckpointResult> {
        let t0 = Instant::now();
        let th = base_th.overlay(&cp.threshold);
        let rel = |suffix: &str| format!("{}/{}.{suffix}.png", case.id, cp.name);
        let mut r = CheckpointResult {
            name: cp.name.clone(),
            verdict: Verdict::New,
            reasons: vec![],
            algorithm: Some(format!("{:?}", cp.algorithm).to_lowercase()),
            threshold: Some(th.clone()),
            metrics: None,
            hash_match: false,
            actual: None,
            expected: None,
            diff: None,
            side_by_side: None,
            baseline_sha256: None,
            actual_sha256: None,
            stabilize_frames: 1,
            duration_ms: 0,
            approved: None,
        };
        let actual = if cp.stable {
            let cfg = cp.stabilize.clone().unwrap_or_else(|| project.defaults.stabilize.clone());
            match wait_stable(|| crop(&adapter.capture(None)?, cp.region).map_err(Into::into), &cfg, &cp.masks, cp.region) {
                Ok(s) => {
                    r.stabilize_frames = s.frames;
                    s.image
                }
                Err(StabilizeError::Timeout { last, frames, .. }) => {
                    // Not a visual verdict: keep the last frame for diagnosis.
                    let e = format!(
                        "screen did not become stable within {} ms ({frames} frames); mask changing areas or raise stabilize.timeout_ms",
                        cfg.timeout_ms
                    );
                    r.verdict = Verdict::Unstable;
                    r.reasons.push(e);
                    r.stabilize_frames = frames;
                    r.actual_sha256 = Some(sha256_image(&last));
                    r.actual = Some(self.results.save_image(&ctx.run_id, &rel("last"), &last)?);
                    r.duration_ms = t0.elapsed().as_millis() as u64;
                    return Ok(r);
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            crop(&adapter.capture(None)?, cp.region)?
        };
        r.actual = Some(self.results.save_image(&ctx.run_id, &rel("actual"), &actual)?);
        let actual_sha = sha256_image(&actual);
        r.actual_sha256 = Some(actual_sha.clone());
        match self.assets.baseline(&case.id, env_key, &cp.name)? {
            None => {
                r.reasons.push(format!("no baseline for environment `{env_key}`"));
            }
            Some((expected, _meta)) => {
                let base_sha = sha256_image(&expected);
                r.baseline_sha256 = Some(base_sha.clone());
                if base_sha == actual_sha {
                    // Identical bytes: done without a pixel comparison.
                    r.verdict = Verdict::Pass;
                    r.hash_match = true;
                    let n = actual.width() as u64 * actual.height() as u64;
                    r.metrics = Some(compare::CompareMetrics {
                        width: actual.width(),
                        height: actual.height(),
                        compared_pixels: n,
                        diff_pixels: 0,
                        diff_ratio: 0.0,
                        antialiased_pixels: 0,
                        largest_cluster: 0,
                        diff_bbox: None,
                        ssim: None,
                    });
                } else {
                    let mask = mask_bitmap(expected.width(), expected.height(), &cp.masks, cp.region);
                    match compare::compare(&expected, &actual, &mask, cp.algorithm, &th) {
                        Ok(o) => {
                            r.verdict = if o.passed { Verdict::Pass } else { Verdict::Fail };
                            r.reasons = o.reasons;
                            r.metrics = Some(o.metrics);
                            if !o.passed {
                                r.expected = Some(self.results.save_image(&ctx.run_id, &rel("expected"), &expected)?);
                                r.diff = Some(self.results.save_image(&ctx.run_id, &rel("diff"), &o.diff_image)?);
                                let side = compare::side_by_side(&expected, &actual, &o.diff_image);
                                r.side_by_side = Some(self.results.save_image(&ctx.run_id, &rel("side"), &side)?);
                            }
                        }
                        Err(e) => {
                            r.verdict = Verdict::Fail;
                            r.reasons.push(e.to_string());
                            r.expected = Some(self.results.save_image(&ctx.run_id, &rel("expected"), &expected)?);
                        }
                    }
                }
            }
        }
        r.duration_ms = t0.elapsed().as_millis() as u64;
        Ok(r)
    }

    fn click_image(&mut self, root: &Path, case: &Case, adapter: &mut dyn Adapter, ctx: &mut CaseCtx, ci: &ClickImage) -> Result<String> {
        let path = root.join(&ci.template);
        let tpl = image::open(&path).with_context(|| format!("reading template {}", path.display()))?.to_rgba8();
        let t0 = Instant::now();
        loop {
            let screen = adapter.capture(None)?;
            if let Some(m) = crate::template::find(&screen, &tpl, ci.min_score, ci.tolerance) {
                let [dx, dy] = ci.offset.unwrap_or([tpl.width() as i32 / 2, tpl.height() as i32 / 2]);
                let (x, y) = (m.x as i32 + dx, m.y as i32 + dy);
                adapter.input(&InputAction::Click { x, y, button: ci.button, double: false })?;
                return Ok(format!("found at {},{} (score {:.3}), clicked {x},{y}", m.x, m.y, m.score));
            }
            if t0.elapsed() > Duration::from_millis(ci.timeout_ms) {
                ctx.script_n += 1;
                let rel = format!("{}/notfound-{}.png", case.id, ctx.script_n);
                let saved = self.results.save_image(&ctx.run_id, &rel, &screen)?;
                bail!("element not found: template {} not on screen within {} ms (screenshot {saved})", ci.template, ci.timeout_ms);
            }
            crate::cancel::sleep(Duration::from_millis(200))?;
        }
    }
}

pub(crate) struct CaseCtx {
    pub(crate) run_id: String,
    pub(crate) run_dir: PathBuf,
    started: Instant,
    /// Extra environment for scripts (the instance's `DISPLAY`).
    pub(crate) env: BTreeMap<String, String>,
    /// `parallel.instances` values of the instance; they win over the other layers.
    instance_vars: BTreeMap<String, String>,
    pub(crate) vars: BTreeMap<String, String>,
    checkpoints: Vec<CheckpointResult>,
    steps: Vec<StepLog>,
    pub(crate) background: Vec<Child>,
    /// The app the adapter launched and has not closed yet.
    pub(crate) app_pid: Option<u32>,
    env_key: Option<String>,
    env_problem: Option<String>,
    pub(crate) script_n: usize,
}

impl CaseCtx {
    /// Starts with the built-in variables only; [`CaseCtx::resolve_vars`] adds the user's.
    pub(crate) fn new(run_id: &str, case_id: &str, run_dir: PathBuf, inst: &Instance) -> Self {
        let mut vars = BTreeMap::new();
        vars.insert("run_id".into(), run_id.into());
        vars.insert("case_id".into(), case_id.into());
        let artifacts = run_dir.join(case_id);
        vars.insert("artifact_dir".into(), artifacts.display().to_string());
        vars.insert("instance".into(), inst.index.to_string());
        vars.insert("instances".into(), inst.count.to_string());
        vars.insert("instance_dir".into(), inst.dir.display().to_string());
        CaseCtx {
            run_id: run_id.into(),
            run_dir,
            started: Instant::now(),
            env: inst.env.clone(),
            instance_vars: inst.vars.clone(),
            vars,
            checkpoints: vec![],
            steps: vec![],
            background: vec![],
            app_pid: None,
            env_key: None,
            env_problem: None,
            script_n: 0,
        }
    }

    /// Add `project_dir` and the user's variables: project < case < run <
    /// instance, with references resolved after merging. Built-ins win.
    pub(crate) fn resolve_vars(&mut self, root: &Path, project: &BTreeMap<String, String>, case: &BTreeMap<String, String>, run: &BTreeMap<String, String>) -> Result<()> {
        self.vars.insert("project_dir".into(), root.display().to_string());
        let inst = std::mem::take(&mut self.instance_vars);
        let r = crate::vars::resolve(&[project, case, run, &inst], &self.vars).map_err(|e| anyhow!(e));
        self.instance_vars = inst;
        self.vars = r?;
        Ok(())
    }
}

fn resolve(root: &Path, p: &str) -> String {
    let path = Path::new(p);
    if path.is_absolute() {
        p.to_string()
    } else {
        root.join(path).display().to_string()
    }
}

/// What the adapter gets for `launch`. `${name}` in `path`, `args`, `cwd`,
/// `env` values and `window_title` is replaced with the case's variables.
pub fn launch_spec(t: &Target, root: &Path, vars: &BTreeMap<String, String>) -> Result<LaunchSpec> {
    let is_url = |s: &str| s.contains("://");
    let x = |field: &str, s: &str| expand(s, vars).map_err(|e| anyhow!("target {field}: {e}"));
    let path = t.path.as_deref().map(|p| x("path", p)).transpose()?;
    let cwd = t.cwd.as_deref().map(|c| x("cwd", c)).transpose()?;
    Ok(LaunchSpec {
        path: path.map(|p| if is_url(&p) { p } else { resolve(root, &p) }),
        args: t.args.iter().map(|a| x("args", a)).collect::<Result<_>>()?,
        cwd: cwd.map(|c| resolve(root, &c)),
        env: t.env.iter().map(|(k, v)| Ok((k.clone(), x(&format!("env.{k}"), v)?))).collect::<Result<_>>()?,
        window_title: t.window_title.as_deref().map(|w| x("window_title", w)).transpose()?,
        window: t.window,
        startup_timeout_ms: t.startup_timeout_ms,
        options: t.options.clone(),
    })
}

pub(crate) fn run_script(project: &Project, root: &Path, ctx: &mut CaseCtx, sc: &ScriptStep) -> Result<String> {
    let args: Vec<String> = sc.run.iter().map(|a| expand(a, &ctx.vars).map_err(|e| anyhow!(e))).collect::<Result<_>>()?;
    let program = {
        let p = &args[0];
        // `scripts/x.py` style paths are project-relative; bare names come from PATH.
        if (p.contains('/') || p.contains('\\')) && !Path::new(p).is_absolute() {
            root.join(p).display().to_string()
        } else {
            p.clone()
        }
    };
    let artifact_dir = ctx.run_dir.join(ctx.vars.get("case_id").cloned().unwrap_or_default());
    std::fs::create_dir_all(&artifact_dir)?;
    let mut cmd = Command::new(&program);
    cmd.args(&args[1..]).current_dir(root);
    crate::proc::new_group(&mut cmd);
    cmd.envs(&ctx.env);
    for (k, v) in &ctx.vars {
        cmd.env(format!("VRT_{}", k.to_uppercase()), v);
    }
    for (k, v) in &sc.env {
        cmd.env(k, expand(v, &ctx.vars).map_err(|e| anyhow!(e))?);
    }
    ctx.script_n += 1;
    let log_path = artifact_dir.join(format!("script-{}.log", ctx.script_n));
    if sc.background {
        let log = std::fs::File::create(&log_path)?;
        let child = cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).spawn().with_context(|| format!("starting {program}"))?;
        let pid = child.id();
        ctx.background.push(child);
        return Ok(format!("started in background (pid {pid})"));
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().with_context(|| format!("starting {program}"))?;
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = so.read_to_string(&mut s);
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = se.read_to_string(&mut s);
        s
    });
    let timeout = Duration::from_millis(sc.timeout_ms.unwrap_or(project.defaults.script_timeout_ms));
    let t0 = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break Some(st);
        }
        if t0.elapsed() > timeout || crate::cancel::is_cancelled() {
            crate::proc::kill_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = t_out.join().unwrap_or_default();
    let err = t_err.join().unwrap_or_default();
    std::fs::write(&log_path, format!("$ {}\n--- stdout ---\n{out}\n--- stderr ---\n{err}", args.join(" ")))?;
    let Some(status) = status else {
        if crate::cancel::is_cancelled() {
            return Err(crate::cancel::Cancelled.into());
        }
        bail!("script timed out after {} ms (process tree killed): {}", timeout.as_millis(), args.join(" "))
    };
    if !status.success() {
        let tail: String = err.lines().rev().take(5).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
        let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| status.to_string());
        bail!("script exited with code {code}: {tail}");
    }
    let mut msg = format!("exit 0 in {} ms", t0.elapsed().as_millis());
    if sc.capture_vars {
        let v = vars_from_output(&out);
        if !v.is_empty() {
            msg.push_str(&format!(", vars: {}", v.keys().cloned().collect::<Vec<_>>().join(", ")));
            ctx.vars.extend(v);
        }
    }
    Ok(msg)
}

pub(crate) fn send_packet(ctx: &CaseCtx, p: &PacketStep) -> Result<String> {
    let resolved = PacketStep {
        to: expand(&p.to, &ctx.vars).map_err(|e| anyhow!(e))?,
        hex: p.hex.as_ref().map(|h| expand(h, &ctx.vars)).transpose().map_err(|e| anyhow!(e))?,
        text: p.text.as_ref().map(|t| expand(t, &ctx.vars)).transpose().map_err(|e| anyhow!(e))?,
        ..p.clone()
    };
    let payload = resolved.payload().map_err(|e| anyhow!(e))?;
    use std::net::ToSocketAddrs;
    let addr =
        resolved.to.to_socket_addrs().with_context(|| format!("resolving {}", resolved.to))?.next().ok_or_else(|| anyhow!("no address for {}", resolved.to))?;
    match p.proto {
        Proto::Udp => {
            let bind = if addr.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
            let sock = std::net::UdpSocket::bind(bind)?;
            for i in 0..p.repeat {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(p.interval_ms));
                }
                sock.send_to(&payload, addr)?;
            }
        }
        Proto::Tcp => {
            use std::io::Write;
            let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(5)).with_context(|| format!("connecting {addr}"))?;
            for i in 0..p.repeat {
                if i > 0 {
                    std::thread::sleep(Duration::from_millis(p.interval_ms));
                }
                s.write_all(&payload)?;
            }
            s.flush()?;
        }
    }
    Ok(format!("{} bytes x{} -> {addr}", payload.len(), p.repeat))
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "unknown".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_spec_expands_target_fields() {
        let t: Target = serde_yaml::from_str(
            "adapter: mock\npath: \"${dir}/game.exe\"\nargs: [--port, \"${port}\", \"$${raw}\"]\ncwd: \"${dir}\"\nenv: {SERVER: \"127.0.0.1:${port}\"}\nwindow_title: \"Game ${port}\"\n",
        )
        .unwrap();
        let vars: BTreeMap<String, String> = [("dir", "bin"), ("port", "9")].iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let spec = launch_spec(&t, Path::new("/p"), &vars).unwrap();
        let under_root = |p: &str| Path::new("/p").join(p).display().to_string();
        assert_eq!(spec.path, Some(under_root("bin/game.exe")));
        assert_eq!(spec.args, vec!["--port", "9", "${raw}"]);
        assert_eq!(spec.cwd, Some(under_root("bin")));
        assert_eq!(spec.env["SERVER"], "127.0.0.1:9");
        assert_eq!(spec.window_title.as_deref(), Some("Game 9"));
        let e = launch_spec(&t, Path::new("/p"), &BTreeMap::new()).unwrap_err().to_string();
        assert!(e.contains("target path") && e.contains("${dir}"), "{e}");
    }

    #[test]
    fn draft_and_disabled_cases_run_only_when_named() {
        let project: Project = serde_yaml::from_str("name: p\ntargets: {app: {adapter: mock}}\nsuites: {s: {tags: [t], cases: [d]}}\n").unwrap();
        let mk = |id: &str, status: &str| -> Case {
            serde_yaml::from_str(&format!("id: {id}\ntags: [t]\nstatus: {status}\ntarget: app\nsteps: [{{launch: {{}}}}]\n")).unwrap()
        };
        let all = vec![mk("a", "active"), mk("d", "draft"), mk("x", "disabled")];
        let ids = |sel: Selection| select_cases(&project, all.clone(), &sel).unwrap().0.into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(Selection::default()), vec!["a"]);
        assert_eq!(ids(Selection { tags: vec!["t".into()], ..Default::default() }), vec!["a"]);
        assert_eq!(ids(Selection { suite: Some("s".into()), ..Default::default() }), vec!["a"]);
        assert_eq!(ids(Selection { cases: vec!["d".into(), "x".into()], ..Default::default() }), vec!["d", "x"]);
    }
}
