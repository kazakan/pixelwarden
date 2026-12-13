//! `vrt` — command line front end. All logic lives in `vrt-core`; this file
//! only parses arguments, prints events and maps results to exit codes:
//! 0 = all passed, 1 = visual differences (fail/new), 2 = execution error.

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use vrt_core::model::{Algorithm, Rect, Threshold};
use vrt_core::report;
use vrt_core::result::Verdict;
use vrt_core::runner::{AdapterFactory, ProcessAdapterFactory, RunEvent, Runner, Selection};
use vrt_core::store::{approve, current_user, ApproveFilter, AssetStore, LocalStore, ResultStore};

mod init;
mod manage;
mod schedule;

#[derive(Parser)]
#[command(name = "vrt", version, about = "Visual regression testing for any app (black-box first)")]
struct Cli {
    /// Project folder (default: search upward from the current folder for vrt.yaml).
    #[arg(short = 'C', long, global = true)]
    project: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new project skeleton.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// Check vrt.yaml and all case files without running anything.
    Validate,
    /// List cases with filters (or runs with --runs).
    List {
        #[command(flatten)]
        filter: manage::FilterArgs,
        #[arg(long)]
        runs: bool,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Manage cases: show, new, set, tag, mv, rename, cp, rm, history.
    Case {
        #[command(subcommand)]
        cmd: manage::CaseCmd,
    },
    /// Manage suites (suites/*.yaml).
    Suite {
        #[command(subcommand)]
        cmd: manage::SuiteCmd,
    },
    /// Project variables (vrt.yaml `vars:` and vars.yaml): list, set, rm.
    Var {
        #[command(subcommand)]
        cmd: manage::VarCmd,
    },
    /// Run history: list, rm, prune.
    Runs {
        #[command(subcommand)]
        cmd: Option<manage::RunsCmd>,
    },
    /// Open the desktop app (pixelwarden-gui) on this project.
    Gui,
    /// Run cases and compare checkpoints with baselines.
    Run {
        /// Case ids to run (default: all).
        cases: Vec<String>,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        suite: Option<String>,
        #[arg(long)]
        fail_fast: bool,
        /// Exit 0 even if some checkpoints have no baseline yet.
        #[arg(long)]
        new_ok: bool,
        /// Print events as JSON lines instead of text.
        #[arg(long)]
        json: bool,
        /// Set a variable for this run only, overriding project and case
        /// values (repeatable): --var host=10.0.0.5
        #[arg(long = "var", value_name = "NAME=VALUE")]
        vars: Vec<String>,
        /// Run this many cases at the same time (default: parallel.workers in vrt.yaml, else 1).
        #[arg(short = 'j', long, value_name = "N")]
        workers: Option<usize>,
    },
    /// Accept actual images of a run as the new baselines.
    Approve {
        /// Run id (default: latest).
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        case: Vec<String>,
        #[arg(long)]
        checkpoint: Vec<String>,
        /// Also approve failed checkpoints (default: only new ones).
        #[arg(long)]
        failed: bool,
    },
    /// (Re)generate report.html and junit.xml for a run and print its path.
    Report {
        #[arg(long)]
        run: Option<String>,
    },
    /// Check the environment: adapters, targets, screen lock, DPI.
    Doctor,
    /// Inspect a Windows executable: architecture, imports, SDL linkage.
    Inspect { exe: PathBuf },
    /// Compare two PNG files directly.
    Compare {
        expected: PathBuf,
        actual: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long, default_value = "pixel")]
        algorithm: String,
        #[arg(long)]
        max_diff_ratio: Option<f64>,
        /// Mask as x,y,w,h (repeatable).
        #[arg(long)]
        mask: Vec<String>,
        /// Count anti-aliased pixels as differences too.
        #[arg(long)]
        no_aa: bool,
    },
    /// Register a nightly run in Windows Task Scheduler.
    Schedule {
        /// Time of day, HH:MM.
        #[arg(long, default_value = "22:00")]
        time: String,
        #[arg(long, default_value = "VRT nightly")]
        name: String,
        /// Extra arguments for `vrt run` (e.g. "--suite nightly").
        #[arg(long, default_value = "")]
        run_args: String,
        /// Remove the task instead.
        #[arg(long)]
        remove: bool,
        /// Only print the schtasks command.
        #[arg(long)]
        dry_run: bool,
    },
}

fn main() {
    let cli = Cli::parse();
    // First Ctrl+C: stop after the current step, clean up, save results (exit 2).
    // Second Ctrl+C: exit immediately.
    let _ = ctrlc::set_handler(|| {
        if vrt_core::cancel::is_cancelled() {
            std::process::exit(130);
        }
        eprintln!("\ncancelling: finishing the current step and cleaning up (Ctrl+C again to force)");
        vrt_core::cancel::cancel();
    });
    let code = match real_main(cli) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e:#}");
            2
        }
    };
    std::process::exit(code);
}

fn open_store(p: &Option<PathBuf>) -> Result<LocalStore> {
    match p {
        Some(p) => LocalStore::open(p),
        None => LocalStore::discover(&std::env::current_dir()?),
    }
}

fn latest_run(store: &LocalStore, run: Option<String>) -> Result<String> {
    match run {
        Some(r) if r != "latest" => Ok(r),
        _ => store.list_runs()?.pop().ok_or_else(|| anyhow!("no runs yet")),
    }
}

fn parse_rect(s: &str) -> Result<Rect> {
    let v: Vec<u32> = s.split(',').map(|p| p.trim().parse()).collect::<Result<_, _>>().with_context(|| format!("bad rect {s:?}"))?;
    if v.len() != 4 {
        bail!("rect must be x,y,w,h: {s:?}");
    }
    Ok(Rect { x: v[0], y: v[1], w: v[2], h: v[3] })
}

fn real_main(cli: Cli) -> Result<i32> {
    match cli.cmd {
        Cmd::Init { dir, name } => {
            init::init(&dir, name.as_deref())?;
            Ok(0)
        }
        Cmd::Validate => {
            let store = open_store(&cli.project)?;
            let project = store.project()?;
            let mut bad = 0;
            let mut ids = std::collections::BTreeMap::new();
            let entries = store.cases()?;
            for e in &entries {
                let rel = e.path.strip_prefix(store.root()).unwrap_or(&e.path).display().to_string();
                match &e.case {
                    Err(err) => {
                        bad += 1;
                        println!("✗ {rel}: {err}");
                    }
                    Ok(c) => {
                        if let Some(prev) = ids.insert(c.id.clone(), rel.clone()) {
                            bad += 1;
                            println!("✗ {rel}: duplicate case id `{}` (also in {prev})", c.id);
                        }
                        let issues = c.validate(&project);
                        if issues.is_empty() {
                            println!("✓ {rel} ({}, {} steps)", c.id, c.steps.len());
                        } else {
                            bad += issues.len();
                            for i in issues {
                                println!("✗ {rel}: {i}");
                            }
                        }
                    }
                }
            }
            for p in project.validate_vars() {
                bad += 1;
                println!("✗ project variables: {p}");
            }
            for (name, t) in project.targets.iter().map(|(n, t)| (n, t.for_os(std::env::consts::OS))) {
                if vrt_core::rpc::find_adapter(&t.adapter).is_none() {
                    println!("! target `{name}`: adapter `{}` not found (run would fail)", t.adapter);
                }
            }
            println!("{} case files, {bad} problems", entries.len());
            Ok(if bad == 0 { 0 } else { 2 })
        }
        Cmd::List { filter, runs, json } => {
            let store = open_store(&cli.project)?;
            if runs {
                // Oldest first, as before 0.2.0 (scripts take the last line as the latest run).
                let mut list = vrt_core::catalog::list_runs(&store, 0)?;
                list.reverse();
                return manage::print_runs(list, json);
            }
            manage::list(&store, &filter, json)
        }
        Cmd::Case { cmd } => manage::case(&open_store(&cli.project)?, cmd),
        Cmd::Suite { cmd } => manage::suite(&open_store(&cli.project)?, cmd),
        Cmd::Var { cmd } => manage::var(&open_store(&cli.project)?, cmd),
        Cmd::Runs { cmd } => manage::runs(&open_store(&cli.project)?, cmd),
        Cmd::Gui => manage::gui(cli.project.clone()),
        Cmd::Run { cases, tag, suite, fail_fast, new_ok, json, vars, workers } => {
            let vars = vars.iter().map(|a| vrt_core::vars::parse_assignment(a).map_err(|e| anyhow!("--var: {e}"))).collect::<Result<_>>()?;
            let store = open_store(&cli.project)?;
            let mut factory = ProcessAdapterFactory::default();
            let mut printer = EventPrinter::default();
            let mut print = |ev: &RunEvent| {
                if json {
                    println!("{}", serde_json::to_string(ev).unwrap_or_default());
                } else {
                    printer.print(ev);
                }
            };
            let mut runner = Runner { assets: &store, results: &store, factory: &mut factory, on_event: &mut print, fail_fast, workers };
            let run = runner.run(&Selection { cases, tags: manage::split_list(&tag), suite, vars })?;
            let dir = store.run_dir(&run.run_id);
            report::write_reports(&run, &dir)?;
            if !json {
                println!("report: {}", dir.join("report.html").display());
                if run.summary.new + run.summary.failed > 0 {
                    println!("review, then accept with: vrt approve{}", if run.summary.failed > 0 { " [--failed]" } else { "" });
                }
            }
            if let Some(a) = &run.aborted {
                eprintln!("run aborted: {a}");
                return Ok(2);
            }
            Ok(run.summary.exit_code(new_ok))
        }
        Cmd::Approve { run, case, checkpoint, failed } => {
            let store = open_store(&cli.project)?;
            let run_id = latest_run(&store, run)?;
            let done = approve(&store, &store, &run_id, &ApproveFilter { cases: case, checkpoints: checkpoint, include_failed: failed }, &current_user())?;
            if done.is_empty() {
                println!("nothing to approve in run {run_id} (use --failed to accept failed checkpoints)");
            }
            for a in &done {
                println!("approved {}/{} [{}] (was {})", a.case_id, a.checkpoint, a.env_key, a.previous);
            }
            if !done.is_empty() {
                let res = store.load_result(&run_id)?;
                report::write_reports(&res, &store.run_dir(&run_id))?;
                println!("baselines changed under {}; commit them with git", store.root().join("baselines").display());
            }
            Ok(0)
        }
        Cmd::Report { run } => {
            let store = open_store(&cli.project)?;
            let run_id = latest_run(&store, run)?;
            let res = store.load_result(&run_id)?;
            let dir = store.run_dir(&run_id);
            report::write_reports(&res, &dir)?;
            println!("{}", dir.join("report.html").display());
            Ok(res.summary.exit_code(false))
        }
        Cmd::Doctor => doctor(&cli.project),
        Cmd::Inspect { exe } => {
            let bytes = std::fs::read(&exe).with_context(|| format!("reading {}", exe.display()))?;
            let info = vrt_core::pe::parse(&bytes)?;
            let sdl = vrt_core::pe::detect_sdl(&bytes, &info);
            println!("file:     {}", exe.display());
            println!("machine:  {} ({}-bit)", info.machine, if info.is_64 { 64 } else { 32 });
            println!("imports:  {}", info.imports.join(", "));
            println!("sdl:      {sdl}");
            let mode = match sdl {
                vrt_core::pe::SdlLink::Dynamic { .. } => "black-box now; proxy-DLL advanced mode possible later",
                _ => "black-box (capture + SendInput)",
            };
            println!("vrt mode: {mode}");
            Ok(0)
        }
        Cmd::Compare { expected, actual, out, algorithm, max_diff_ratio, mask, no_aa } => {
            let e = image::open(&expected).with_context(|| expected.display().to_string())?.to_rgba8();
            let a = image::open(&actual).with_context(|| actual.display().to_string())?.to_rgba8();
            let masks = mask.iter().map(|m| parse_rect(m)).collect::<Result<Vec<_>>>()?;
            let alg = match algorithm.as_str() {
                "pixel" => Algorithm::Pixel,
                "ssim" => Algorithm::Ssim,
                o => bail!("unknown algorithm {o:?} (pixel, ssim)"),
            };
            let th = Threshold { max_diff_ratio, ignore_antialiasing: Some(!no_aa), ..Default::default() };
            let m = vrt_core::compare::mask_bitmap(e.width(), e.height(), &masks, None);
            let o = vrt_core::compare::compare(&e, &a, &m, alg, &th)?;
            println!("{}", serde_json::to_string_pretty(&o.metrics)?);
            if let Some(out) = out {
                o.diff_image.save(&out)?;
            }
            println!("{}", if o.passed { "PASS".to_string() } else { format!("FAIL: {}", o.reasons.join("; ")) });
            Ok(if o.passed { 0 } else { 1 })
        }
        Cmd::Schedule { time, name, run_args, remove, dry_run } => {
            let store = open_store(&cli.project)?;
            schedule::schedule(store.root(), &time, &name, &run_args, remove, dry_run)
        }
    }
}

/// Prints run events as text. In parallel runs every line about a case
/// starts with `[n]`, the worker running it, because cases interleave.
#[derive(Default)]
struct EventPrinter {
    workers: usize,
    instance_of: std::collections::HashMap<String, usize>,
}

impl EventPrinter {
    fn print(&mut self, ev: &RunEvent) {
        let case_id = match ev {
            RunEvent::CaseStarted { case_id, instance, .. } => {
                self.instance_of.insert(case_id.clone(), *instance);
                Some(case_id)
            }
            RunEvent::EnvDetected { case_id, .. } | RunEvent::StepFinished { case_id, .. } | RunEvent::Checkpoint { case_id, .. } | RunEvent::CaseFinished { case_id, .. } => {
                Some(case_id)
            }
            RunEvent::RunStarted { workers, .. } => {
                self.workers = *workers;
                None
            }
            RunEvent::RunFinished { .. } => None,
        };
        let prefix = match case_id.and_then(|c| self.instance_of.get(c)) {
            Some(i) if self.workers > 1 => format!("[{i}] "),
            _ => String::new(),
        };
        print_event(ev, &prefix);
    }
}

fn print_event(ev: &RunEvent, p: &str) {
    match ev {
        RunEvent::RunStarted { run_id, cases, workers } => {
            println!("run {run_id}: {} case(s){}", cases.len(), if *workers > 1 { format!(", {workers} at a time") } else { String::new() })
        }
        RunEvent::CaseStarted { case_id, title, .. } => println!("\n{p}▶ {case_id} {title}"),
        RunEvent::EnvDetected { env_key, env, .. } => {
            println!("{p}  env {env_key}");
            for w in &env.warnings {
                println!("{p}  ! {w}");
            }
        }
        RunEvent::StepFinished { index, kind, ok, message, duration_ms, .. } => {
            if kind == "capture" {
                return; // printed by the Checkpoint event
            }
            let mark = if *ok { "·" } else { "✗" };
            println!("{p}  {mark} {:>2} {kind:<11} {message} ({duration_ms} ms)", index + 1);
        }
        RunEvent::Checkpoint { result, .. } => {
            let mark = match result.verdict {
                Verdict::Pass => "✓",
                Verdict::New => "＋",
                Verdict::Fail => "✗",
                Verdict::Unstable => "~",
                Verdict::Error => "!",
            };
            let detail = match &result.metrics {
                Some(m) => format!("diff {:.4}%{}", m.diff_ratio * 100.0, m.ssim.map(|s| format!(", ssim {s:.4}")).unwrap_or_default()),
                None => result.reasons.join("; "),
            };
            println!("{p}  {mark} checkpoint {} {} — {detail}", result.name, result.verdict.as_str().to_uppercase());
        }
        RunEvent::CaseFinished { case_id, verdict, error, .. } => {
            println!("{p}  = {case_id}: {}", verdict.as_str().to_uppercase());
            if let Some(e) = error {
                println!("{p}    {e}");
            }
        }
        RunEvent::RunFinished { summary: s, .. } => {
            println!("\n{} cases: {} pass, {} fail, {} new, {} unstable, {} error", s.cases, s.passed, s.failed, s.new, s.unstable, s.errors)
        }
    }
}

fn doctor(project: &Option<PathBuf>) -> Result<i32> {
    let store = open_store(project)?;
    let p = store.project()?;
    println!("project: {} ({})", p.name, store.root().display());
    let mut problems = 0;
    let mut adapters: Vec<String> = p.targets.values().map(|t| t.for_os(std::env::consts::OS).adapter).collect();
    adapters.sort();
    adapters.dedup();
    for (name, t) in p.targets.iter().map(|(n, t)| (n, t.for_os(std::env::consts::OS))) {
        if let Some(path) = &t.path {
            if !path.contains("://") {
                let full = if Path::new(path).is_absolute() { PathBuf::from(path) } else { store.root().join(path) };
                if full.is_file() {
                    let sdl = std::fs::read(&full).ok().and_then(|b| vrt_core::pe::parse(&b).ok().map(|i| vrt_core::pe::detect_sdl(&b, &i).to_string()));
                    println!("✓ target {name}: {}{}", full.display(), sdl.map(|s| format!(" [{s}]")).unwrap_or_default());
                } else {
                    problems += 1;
                    println!("✗ target {name}: {} not found", full.display());
                }
            }
        }
    }
    let tmp = std::env::temp_dir().join(format!("vrt-doctor-{}", std::process::id()));
    for a in adapters {
        match ProcessAdapterFactory::default().open(&a, &tmp) {
            Err(e) => {
                problems += 1;
                println!("✗ adapter {a}: {e:#}");
            }
            Ok(mut ad) => {
                let caps = ad.capabilities();
                let env = ad.environment();
                let _ = ad.shutdown();
                match (caps, env) {
                    (Ok(c), Ok(e)) => {
                        println!("✓ adapter {a} {} — inputs: {}", c.version, c.inputs.join(", "));
                        for n in &c.notes {
                            println!("    {n}");
                        }
                        println!(
                            "    {} {} on {}, screen {}x{}, dpi {} ({}%), env key `{}`",
                            e.os,
                            e.os_version,
                            e.host,
                            e.screen_width,
                            e.screen_height,
                            e.dpi,
                            e.dpi * 100 / 96,
                            vrt_core::envkey::env_key(&p.env_key, &e)
                        );
                        for w in &e.warnings {
                            println!("  ! {w}");
                        }
                        for pr in &e.problems {
                            problems += 1;
                            println!("✗ {pr}");
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => {
                        problems += 1;
                        println!("✗ adapter {a}: {e:#}");
                    }
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    println!("{}", if problems == 0 { "ready".to_string() } else { format!("{problems} problem(s)") });
    Ok(if problems == 0 { 0 } else { 2 })
}
