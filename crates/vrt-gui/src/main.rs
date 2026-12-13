//! pixelwarden desktop app: test-case management, runs and diff review on a
//! project folder. Approving baselines stays in the CLI (`vrt approve`).
//!
//! The UI is plain HTML/JS in `ui/` (no build step); it calls the Tauri
//! commands below, which wrap `api.rs`. Images are served from the project by
//! the `vrt` URI scheme (`vrt://localhost/run/...`, `http://vrt.localhost/...` on Windows).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod author;

use serde::Deserialize;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{Emitter, Manager, State};
use tauri_plugin_opener::OpenerExt;
use vrt_core::catalog::{CaseFilter, NewCase};
use vrt_core::model::{Step, Suite, Target};
use vrt_core::runner::{ProcessAdapterFactory, RunEvent, Runner, Selection};
use vrt_core::store::{AssetStore, LocalStore, ResultStore};

#[derive(Default)]
struct AppState {
    root: Mutex<Option<PathBuf>>,
    running: Arc<AtomicBool>,
    author: author::Author,
}

type Res<T> = Result<T, String>;

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

fn store(state: &State<AppState>) -> Res<LocalStore> {
    let root = state.root.lock().unwrap().clone().ok_or("no project open")?;
    LocalStore::open(root).map_err(err)
}

#[tauri::command]
fn open_project(state: State<AppState>, path: String) -> Res<api::ProjectInfo> {
    let s = LocalStore::discover(&PathBuf::from(&path)).map_err(err)?;
    let info = api::project_info(&s).map_err(err)?;
    *state.root.lock().unwrap() = Some(s.root().to_path_buf());
    Ok(info)
}

#[tauri::command]
fn project_info(state: State<AppState>) -> Res<api::ProjectInfo> {
    api::project_info(&store(&state)?).map_err(err)
}

/// Folder given on the command line (`pixelwarden-gui <project>`, used by `vrt gui`).
#[tauri::command]
fn startup_project() -> Option<String> {
    std::env::args().nth(1)
}

#[tauri::command]
fn init_project(state: State<AppState>, path: String, name: Option<String>) -> Res<api::ProjectInfo> {
    let dir = PathBuf::from(&path);
    if dir.join("vrt.yaml").exists() {
        return Err(format!("{path} already contains vrt.yaml"));
    }
    let vrt = sibling("vrt").ok_or("vrt executable not found next to the app")?;
    let mut cmd = std::process::Command::new(vrt);
    cmd.arg("init").arg(&dir);
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        cmd.arg("--name").arg(n);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    open_project(state, path)
}

fn sibling(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [dir.join(&file), dir.parent()?.join(&file)].into_iter().find(|p| p.is_file())
}

#[tauri::command]
fn list_cases(state: State<AppState>, filter: CaseFilter) -> Res<api::CaseList> {
    api::list_cases(&store(&state)?, &filter).map_err(err)
}

#[tauri::command]
fn get_case(state: State<AppState>, id: String) -> Res<api::CaseDetail> {
    api::get_case(&store(&state)?, &id).map_err(err)
}

#[tauri::command]
fn check_case_text(state: State<AppState>, text: String) -> Res<Vec<String>> {
    api::check_case_text(&store(&state)?, &text).map_err(err)
}

#[tauri::command]
fn save_case_text(state: State<AppState>, existing: Option<String>, group: String, text: String) -> Res<vrt_core::catalog::SaveOutcome> {
    api::save_case_text(&store(&state)?, existing.as_deref(), &group, &text).map_err(err)
}

#[tauri::command]
fn update_meta(state: State<AppState>, id: String, meta: api::MetaEdit) -> Res<()> {
    api::update_meta(&store(&state)?, &id, meta).map_err(err)
}

#[tauri::command]
fn new_case(state: State<AppState>, case: NewCase) -> Res<vrt_core::catalog::SaveOutcome> {
    api::new_case(&store(&state)?, &case).map_err(err)
}

#[tauri::command]
fn duplicate_case(state: State<AppState>, id: String, new_id: String) -> Res<vrt_core::catalog::SaveOutcome> {
    vrt_core::catalog::duplicate_case(&store(&state)?, &id, &new_id).map_err(err)
}

#[tauri::command]
fn rename_case(state: State<AppState>, id: String, new_id: String) -> Res<vrt_core::catalog::SaveOutcome> {
    vrt_core::catalog::rename_case(&store(&state)?, &id, &new_id).map_err(err)
}

#[tauri::command]
fn set_tags(state: State<AppState>, ids: Vec<String>, add: Vec<String>, remove: Vec<String>) -> Res<Vec<String>> {
    vrt_core::catalog::set_tags(&store(&state)?, &ids, &add, &remove).map_err(err)
}

#[tauri::command]
fn move_cases(state: State<AppState>, ids: Vec<String>, group: String) -> Res<()> {
    api::move_cases(&store(&state)?, &ids, &group).map_err(err)
}

#[tauri::command]
fn create_group(state: State<AppState>, group: String) -> Res<()> {
    vrt_core::catalog::create_group(&store(&state)?, &group).map_err(err)
}

#[tauri::command]
fn delete_cases(state: State<AppState>, ids: Vec<String>, baselines: bool) -> Res<Vec<String>> {
    api::delete_cases(&store(&state)?, &ids, baselines).map_err(err)
}

#[tauri::command]
fn get_steps(state: State<AppState>, id: String) -> Res<api::CaseSteps> {
    api::get_steps(&store(&state)?, &id).map_err(err)
}

#[tauri::command]
fn set_steps(state: State<AppState>, id: String, steps: Vec<Step>) -> Res<vrt_core::catalog::SaveOutcome> {
    api::set_steps(&store(&state)?, &id, &steps).map_err(err)
}

#[tauri::command]
fn set_target(state: State<AppState>, name: String, target: Target) -> Res<api::ProjectInfo> {
    let s = store(&state)?;
    api::set_target(&s, &name, &target).map_err(err)?;
    api::project_info(&s).map_err(err)
}

// The step editor's live session. Async so a slow step does not block the window.

#[tauri::command]
async fn author_open(state: State<'_, AppState>, target: String, case_id: String, vars: Option<std::collections::BTreeMap<String, String>>) -> Res<serde_json::Value> {
    let s = store(&state)?;
    let project = s.project().map_err(err)?;
    let req = author::Req::Open { root: s.root().to_path_buf(), project: Box::new(project), target, case_id, vars: vars.unwrap_or_default() };
    state.author.call(req)
}

#[tauri::command]
async fn author_exec(state: State<'_, AppState>, step: Step) -> Res<serde_json::Value> {
    state.author.call(author::Req::Exec(Box::new(step)))
}

#[tauri::command]
async fn author_frame(state: State<'_, AppState>) -> Res<serde_json::Value> {
    state.author.call(author::Req::Frame)
}

#[tauri::command]
async fn author_record(state: State<'_, AppState>, action: String) -> Res<serde_json::Value> {
    let req = match action.as_str() {
        "start" => author::Req::RecordStart,
        "poll" => author::Req::RecordPoll,
        "stop" => author::Req::RecordStop,
        _ => return Err(format!("unknown record action {action}")),
    };
    state.author.call(req)
}

/// Save a region of the live view as `rel` (project-relative PNG) for a `click_image` step.
#[tauri::command]
async fn author_save_template(state: State<'_, AppState>, rel: String, rect: vrt_core::model::Rect) -> Res<serde_json::Value> {
    let s = store(&state)?;
    let rel_path = PathBuf::from(&rel);
    if rel_path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) || rel_path.extension().and_then(|e| e.to_str()) != Some("png") {
        return Err("give a .png path inside the project, like templates/ok-button.png".into());
    }
    state.author.call(author::Req::SaveTemplate { path: s.root().join(rel_path), rect })
}

#[tauri::command]
async fn author_close(state: State<'_, AppState>) -> Res<serde_json::Value> {
    state.author.call(author::Req::Close)
}

#[tauri::command]
fn list_suites(state: State<AppState>) -> Res<Vec<vrt_core::catalog::SuiteInfo>> {
    api::list_suites(&store(&state)?).map_err(err)
}

#[tauri::command]
fn save_suite(state: State<AppState>, old_name: Option<String>, name: String, suite: Suite) -> Res<()> {
    api::save_suite(&store(&state)?, old_name.as_deref(), &name, &suite).map_err(err)
}

#[tauri::command]
fn delete_suite(state: State<AppState>, name: String) -> Res<()> {
    vrt_core::catalog::delete_suite(&store(&state)?, &name).map_err(err)
}

#[derive(serde::Serialize)]
struct VarList {
    vars: Vec<vrt_core::catalog::VarInfo>,
    problems: Vec<String>,
}

#[tauri::command]
fn list_vars(state: State<AppState>) -> Res<VarList> {
    let (vars, problems) = vrt_core::catalog::list_vars(&store(&state)?).map_err(err)?;
    Ok(VarList { vars, problems })
}

/// Set a variable in vars.yaml; renames when `old_name` differs. Returns the
/// problems of the project variables afterwards.
#[tauri::command]
fn set_var(state: State<AppState>, old_name: Option<String>, name: String, value: String) -> Res<Vec<String>> {
    let s = store(&state)?;
    let problems = vrt_core::catalog::set_var(&s, &name, &value).map_err(err)?;
    if let Some(old) = old_name.filter(|o| o != &name) {
        vrt_core::catalog::remove_var(&s, &old).map_err(err)?;
        return s.project().map(|p| p.validate_vars()).map_err(err);
    }
    Ok(problems)
}

#[tauri::command]
fn delete_var(state: State<AppState>, name: String) -> Res<bool> {
    vrt_core::catalog::remove_var(&store(&state)?, &name).map_err(err)
}

#[tauri::command]
fn list_runs(state: State<AppState>, limit: usize) -> Res<Vec<vrt_core::catalog::RunInfo>> {
    api::list_runs(&store(&state)?, limit).map_err(err)
}

#[tauri::command]
fn get_run(state: State<AppState>, run_id: String) -> Res<vrt_core::result::RunResult> {
    api::get_run(&store(&state)?, &run_id).map_err(err)
}

#[tauri::command]
fn delete_run(state: State<AppState>, run_id: String) -> Res<()> {
    store(&state)?.delete_run(&run_id).map_err(err)
}

#[derive(Deserialize)]
struct RunRequest {
    /// Variables for this run only.
    #[serde(default)]
    vars: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    cases: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    suite: Option<String>,
    #[serde(default)]
    fail_fast: bool,
    /// Cases at the same time; `None` = the project's `parallel.workers`.
    #[serde(default)]
    workers: Option<usize>,
}

/// Start a run in the background. Progress arrives as `run-event` events
/// (the same JSON as `vrt run --json`), then `run-done` with the run id or `run-failed`.
#[tauri::command]
fn start_run(app: tauri::AppHandle, state: State<AppState>, req: RunRequest) -> Res<()> {
    let s = store(&state)?;
    if state.running.swap(true, Ordering::SeqCst) {
        return Err("a run is already in progress".into());
    }
    let running = state.running.clone();
    vrt_core::cancel::reset();
    std::thread::spawn(move || {
        let mut factory = ProcessAdapterFactory::default();
        let app2 = app.clone();
        let mut on_event = move |ev: &RunEvent| {
            let _ = app2.emit("run-event", ev);
        };
        let mut runner = Runner { assets: &s, results: &s, factory: &mut factory, on_event: &mut on_event, fail_fast: req.fail_fast, workers: req.workers };
        let res = runner.run(&Selection { cases: req.cases, tags: req.tags, suite: req.suite, vars: req.vars });
        match res {
            Ok(run) => {
                let _ = vrt_core::report::write_reports(&run, &s.run_dir(&run.run_id));
                let _ = app.emit("run-done", &run.run_id);
            }
            Err(e) => {
                let _ = app.emit("run-failed", format!("{e:#}"));
            }
        }
        vrt_core::cancel::reset();
        running.store(false, Ordering::SeqCst);
    });
    Ok(())
}

#[tauri::command]
fn cancel_run() {
    vrt_core::cancel::cancel();
}

#[tauri::command]
fn is_running(state: State<AppState>) -> bool {
    state.running.load(Ordering::SeqCst)
}

/// Open a project file (case YAML, report.html) with the system's default program.
#[tauri::command]
fn open_in_system(app: tauri::AppHandle, state: State<AppState>, rel: String) -> Res<()> {
    let s = store(&state)?;
    let rel_path = PathBuf::from(&rel);
    if rel_path.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err("bad path".into());
    }
    let p = s.root().join(rel_path);
    app.opener().open_path(p.display().to_string(), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn reveal_project(app: tauri::AppHandle, state: State<AppState>) -> Res<()> {
    let s = store(&state)?;
    app.opener().open_path(s.root().display().to_string(), None::<&str>).map_err(|e| e.to_string())
}

fn main() {
    vrt_core::proc::hide_child_consoles(true);
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .register_uri_scheme_protocol("vrt", |ctx, request| {
            let state = ctx.app_handle().state::<AppState>();
            let resp = tauri::http::Response::builder();
            let path = request.uri().path();
            if path == "/author/frame.png" || path == "/author/capture.png" {
                let g = state.author.images.lock().unwrap();
                let bytes = if path.ends_with("frame.png") { g.frame.clone() } else { g.capture.clone() };
                return resp.header("Content-Type", "image/png").header("Cache-Control", "no-store").body(bytes).unwrap();
            }
            let root = state.root.lock().unwrap().clone();
            let found =
                root.ok_or_else(|| anyhow::anyhow!("no project")).and_then(|r| api::image_path(&r, request.uri().path())).and_then(|p| Ok(std::fs::read(p)?));
            match found {
                Ok(bytes) => resp.header("Content-Type", "image/png").header("Cache-Control", "no-store").body(bytes).unwrap(),
                Err(e) => resp.status(404).header("Content-Type", "text/plain").body(e.to_string().into_bytes()).unwrap(),
            }
        })
        .invoke_handler(tauri::generate_handler![
            open_project,
            project_info,
            startup_project,
            init_project,
            list_cases,
            get_case,
            check_case_text,
            save_case_text,
            update_meta,
            new_case,
            duplicate_case,
            rename_case,
            set_tags,
            move_cases,
            create_group,
            delete_cases,
            get_steps,
            set_steps,
            set_target,
            author_open,
            author_exec,
            author_frame,
            author_record,
            author_close,
            author_save_template,
            list_suites,
            save_suite,
            delete_suite,
            list_vars,
            set_var,
            delete_var,
            list_runs,
            get_run,
            delete_run,
            start_run,
            cancel_run,
            is_running,
            open_in_system,
            reveal_project,
        ])
        .build(tauri::generate_context!())
        .expect("error while building pixelwarden")
        .run(|app, ev| {
            // Close the app a step-editor session launched.
            if let tauri::RunEvent::Exit = ev {
                let _ = app.state::<AppState>().author.call(author::Req::Close);
            }
        });
}
