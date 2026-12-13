//! Authoring sessions: drive a target live while a case is being written.
//!
//! The GUI's step editor and recorder use one [`AuthorSession`] per open
//! editor. It owns an adapter, runs single steps on demand (`exec`), grabs
//! frames for the live view and, when the adapter can (`capabilities.record`),
//! records what the user does in the real window. Nothing is compared and no
//! run is recorded: `capture` steps only return the image.

use crate::adapter::{Adapter, Capabilities, EnvInfo, InputAction, RecordedEvent, SessionInfo};
use crate::compare::crop;
use crate::envkey::env_key;
use crate::model::{ClickImage, Project, Step, Target};
use crate::record;
use crate::runner::{launch_spec, run_script, send_packet, AdapterFactory, CaseCtx};
use crate::stabilize::{wait_stable, StabilizeError};
use crate::vars::expand;
use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a step did, for the editor.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct StepOutcome {
    pub message: String,
    pub duration_ms: u64,
    /// Set by `launch`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionInfo>,
    /// Set by `capture`: the captured image (region applied).
    #[serde(skip)]
    pub image: Option<RgbaImage>,
}

pub struct AuthorSession {
    adapter: Box<dyn Adapter>,
    pub caps: Capabilities,
    pub env: EnvInfo,
    pub env_key: String,
    root: PathBuf,
    project: Project,
    target: Target,
    ctx: CaseCtx,
    tmp: PathBuf,
    /// The running app, if launched.
    pub session: Option<SessionInfo>,
    recording: bool,
    events: Vec<RecordedEvent>,
    closed: bool,
}

impl AuthorSession {
    /// Open the adapter of `target_name` for case `case_id` (used for `${case_id}`
    /// and the folder scripts write to). Does not launch the target.
    pub fn open(
        root: &Path,
        project: &Project,
        target_name: &str,
        case_id: &str,
        vars: &BTreeMap<String, String>,
        factory: &mut dyn AdapterFactory,
    ) -> Result<Self> {
        let target = project.targets.get(target_name).ok_or_else(|| anyhow!("unknown target `{target_name}`"))?.for_os(std::env::consts::OS);
        let run_dir = root.join(".vrt").join("authoring");
        let tmp = run_dir.join(format!(".tmp-{}", std::process::id()));
        std::fs::create_dir_all(&tmp)?;
        let mut adapter = factory.open(&target.adapter, &tmp)?;
        let caps = adapter.capabilities().context("adapter capabilities")?;
        let env = adapter.environment().context("adapter environment")?;
        let key = env_key(&project.env_key, &env);
        let inst = crate::runner::Instance::single(project, run_dir.join("instances").join("1"));
        let _ = std::fs::create_dir_all(&inst.dir);
        let mut ctx = CaseCtx::new("authoring", case_id, run_dir, &inst);
        if ctx.resolve_vars(root, &project.vars, vars, &Default::default()).is_err() {
            // Broken variables must not keep the editor from opening: keep the
            // raw values, and the steps that use them report the problem.
            for (k, v) in project.vars.iter().chain(vars.iter()).chain(project.instance_layer().iter()) {
                if !crate::vars::is_builtin(k) {
                    ctx.vars.insert(k.clone(), v.clone());
                }
            }
        }
        Ok(AuthorSession {
            adapter,
            caps,
            env,
            env_key: key,
            root: root.to_path_buf(),
            project: project.clone(),
            target,
            ctx,
            tmp,
            session: None,
            recording: false,
            events: vec![],
            closed: false,
        })
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The current screen of the target.
    pub fn frame(&mut self) -> Result<RgbaImage> {
        if self.session.is_none() {
            bail!("the target is not running: launch it first");
        }
        self.adapter.capture(None)
    }

    /// Run one step against the live target.
    pub fn exec(&mut self, step: &Step) -> Result<StepOutcome> {
        let t0 = Instant::now();
        let mut out = StepOutcome::default();
        let x = |s: &str, ctx: &CaseCtx| expand(s, &ctx.vars).map_err(|e| anyhow!(e));
        let msg = match step {
            Step::Launch {} => {
                if self.session.is_some() {
                    let _ = self.adapter.close();
                    self.session = None;
                }
                let info = self.adapter.launch(&launch_spec(&self.target, &self.root, &self.ctx.vars)?)?;
                if let Some(pid) = info.pid {
                    self.ctx.vars.insert("pid".into(), pid.to_string());
                }
                if let Some(w) = info.window {
                    self.ctx.vars.insert("window".into(), w.to_string());
                }
                self.ctx.app_pid = info.pid;
                let m = format!("{} {}x{} @{}dpi", info.title, info.width, info.height, info.dpi);
                self.session = Some(info.clone());
                out.session = Some(info);
                m
            }
            Step::Close {} => {
                self.stop_recording_quietly();
                self.adapter.close()?;
                self.session = None;
                self.ctx.app_pid = None;
                String::new()
            }
            Step::Wait { ms } => {
                std::thread::sleep(Duration::from_millis(*ms));
                String::new()
            }
            Step::WaitStable { stabilize, masks } => {
                self.need_running()?;
                let cfg = stabilize.clone().unwrap_or_else(|| self.project.defaults.stabilize.clone());
                let adapter = &mut self.adapter;
                let s = wait_stable(|| adapter.capture(None), &cfg, masks, None)?;
                format!("stable after {} frames, {} ms", s.frames, s.elapsed.as_millis())
            }
            Step::Click { x: px, y: py, button, double } => self.input(&InputAction::Click { x: *px, y: *py, button: *button, double: *double })?,
            Step::MouseMove { x: px, y: py } => self.input(&InputAction::MouseMove { x: *px, y: *py })?,
            Step::Drag { from, to, button } => self.input(&InputAction::Drag { from: *from, to: *to, button: *button })?,
            Step::Scroll { x: px, y: py, dx, dy } => self.input(&InputAction::Scroll { x: *px, y: *py, dx: *dx, dy: *dy })?,
            Step::Key { key, repeat } => {
                let key = x(key, &self.ctx)?;
                for _ in 0..*repeat {
                    self.input(&InputAction::Key { key: key.clone() })?;
                }
                String::new()
            }
            Step::Type { text } => {
                let text = x(text, &self.ctx)?;
                self.input(&InputAction::Type { text })?
            }
            Step::ClickImage(ci) => self.click_image(ci)?,
            Step::Capture(cp) => {
                self.need_running()?;
                let adapter = &mut self.adapter;
                let img = if cp.stable {
                    let cfg = cp.stabilize.clone().unwrap_or_else(|| self.project.defaults.stabilize.clone());
                    match wait_stable(|| crop(&adapter.capture(None)?, cp.region).map_err(Into::into), &cfg, &cp.masks, cp.region) {
                        Ok(s) => s.image,
                        Err(StabilizeError::Timeout { last, .. }) => {
                            out.message = format!("screen did not become stable within {} ms; mask the changing areas", cfg.timeout_ms);
                            *last
                        }
                        Err(e) => return Err(e.into()),
                    }
                } else {
                    crop(&adapter.capture(None)?, cp.region)?
                };
                let m = if out.message.is_empty() { format!("{} {}x{}", cp.name, img.width(), img.height()) } else { out.message.clone() };
                out.image = Some(img);
                m
            }
            Step::Script(sc) => run_script(&self.project, &self.root, &mut self.ctx, sc)?,
            Step::Packet(p) => send_packet(&self.ctx, p)?,
        };
        out.message = msg;
        out.duration_ms = t0.elapsed().as_millis() as u64;
        Ok(out)
    }

    fn need_running(&self) -> Result<()> {
        if self.session.is_none() {
            bail!("the target is not running: launch it first");
        }
        Ok(())
    }

    fn input(&mut self, a: &InputAction) -> Result<String> {
        self.need_running()?;
        self.adapter.input(a)?;
        Ok(String::new())
    }

    fn click_image(&mut self, ci: &ClickImage) -> Result<String> {
        self.need_running()?;
        let path = self.root.join(&ci.template);
        let tpl = image::open(&path).with_context(|| format!("reading template {}", path.display()))?.to_rgba8();
        let t0 = Instant::now();
        loop {
            let screen = self.adapter.capture(None)?;
            if let Some(m) = crate::template::find(&screen, &tpl, ci.min_score, ci.tolerance) {
                let [dx, dy] = ci.offset.unwrap_or([tpl.width() as i32 / 2, tpl.height() as i32 / 2]);
                let (x, y) = (m.x as i32 + dx, m.y as i32 + dy);
                self.adapter.input(&InputAction::Click { x, y, button: ci.button, double: false })?;
                return Ok(format!("found at {},{} (score {:.3}), clicked {x},{y}", m.x, m.y, m.score));
            }
            if t0.elapsed() > Duration::from_millis(ci.timeout_ms) {
                bail!("template {} not on screen within {} ms", ci.template, ci.timeout_ms);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn recording(&self) -> bool {
        self.recording
    }

    /// Start recording the user's input in the target window.
    pub fn record_start(&mut self) -> Result<()> {
        if !self.caps.record {
            bail!("the `{}` adapter cannot record input; click and type on the live view instead", self.caps.adapter);
        }
        self.need_running()?;
        self.adapter.record_start()?;
        self.events.clear();
        self.recording = true;
        Ok(())
    }

    /// The steps recorded so far.
    pub fn record_poll(&mut self) -> Result<Vec<Step>> {
        if self.recording {
            let ev = self.adapter.record_poll()?;
            self.events.extend(ev);
        }
        Ok(record::to_steps(&self.events, &record::Options::default()))
    }

    /// Stop recording; returns all the recorded steps.
    pub fn record_stop(&mut self) -> Result<Vec<Step>> {
        if self.recording {
            self.recording = false;
            let ev = self.adapter.record_stop()?;
            self.events.extend(ev);
        }
        let steps = record::to_steps(&self.events, &record::Options::default());
        self.events.clear();
        Ok(steps)
    }

    fn stop_recording_quietly(&mut self) {
        if self.recording {
            self.recording = false;
            let _ = self.adapter.record_stop();
            self.events.clear();
        }
    }

    /// Close the target and the adapter.
    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.stop_recording_quietly();
        for mut c in self.ctx.background.drain(..) {
            crate::proc::kill_tree(&mut c);
        }
        let closed = self.adapter.close().is_ok();
        let _ = self.adapter.shutdown();
        if !closed {
            if let Some(pid) = self.ctx.app_pid.take() {
                crate::proc::kill_pid_tree(pid);
            }
        }
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

impl Drop for AuthorSession {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Checkpoint, MouseButton, Rect};
    use std::sync::{Arc, Mutex};

    /// A 100x50 screen; records the inputs it gets and replays canned events.
    struct Fake {
        log: Arc<Mutex<Vec<String>>>,
        running: bool,
    }
    impl Adapter for Fake {
        fn capabilities(&mut self) -> Result<Capabilities> {
            Ok(Capabilities { adapter: "fake".into(), inputs: vec!["click".into(), "key".into(), "type".into()], record: true, ..Default::default() })
        }
        fn environment(&mut self) -> Result<EnvInfo> {
            Ok(EnvInfo { os: "fake".into(), screen_width: 100, screen_height: 50, dpi: 96, ..Default::default() })
        }
        fn launch(&mut self, _: &crate::adapter::LaunchSpec) -> Result<SessionInfo> {
            self.running = true;
            Ok(SessionInfo { pid: None, window: None, title: "fake".into(), width: 100, height: 50, dpi: 96, details: Default::default() })
        }
        fn capture(&mut self, _: Option<Rect>) -> Result<RgbaImage> {
            Ok(RgbaImage::new(100, 50))
        }
        fn input(&mut self, a: &InputAction) -> Result<()> {
            self.log.lock().unwrap().push(format!("{a:?}"));
            Ok(())
        }
        fn close(&mut self) -> Result<()> {
            self.running = false;
            self.log.lock().unwrap().push("close".into());
            Ok(())
        }
        fn record_start(&mut self) -> Result<()> {
            Ok(())
        }
        fn record_poll(&mut self) -> Result<Vec<RecordedEvent>> {
            Ok(vec![RecordedEvent::MouseDown { t: 0, x: 3, y: 4, button: MouseButton::Left }])
        }
        fn record_stop(&mut self) -> Result<Vec<RecordedEvent>> {
            Ok(vec![RecordedEvent::MouseUp { t: 50, x: 3, y: 4, button: MouseButton::Left }])
        }
    }
    struct F(Arc<Mutex<Vec<String>>>);
    impl AdapterFactory for F {
        fn open(&mut self, _: &str, _: &Path) -> Result<Box<dyn Adapter>> {
            Ok(Box::new(Fake { log: self.0.clone(), running: false }))
        }
    }

    #[test]
    fn steps_run_live_and_recording_becomes_steps() {
        let d = tempfile::tempdir().unwrap();
        let project: Project = serde_yaml::from_str("name: p\ntargets: {app: {adapter: fake}}\n").unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let vars = [("who".to_string(), "bob".to_string())].into();
        let mut s = AuthorSession::open(d.path(), &project, "app", "c1", &vars, &mut F(log.clone())).unwrap();
        assert!(s.exec(&Step::Click { x: 1, y: 2, button: MouseButton::Left, double: false }).is_err(), "not launched yet");
        s.exec(&Step::Launch {}).unwrap();
        s.exec(&Step::Type { text: "hi ${who}".into() }).unwrap();
        let cp = Checkpoint {
            name: "a".into(),
            region: Some(Rect { x: 10, y: 10, w: 20, h: 5 }),
            masks: vec![],
            algorithm: Default::default(),
            threshold: Default::default(),
            stable: false,
            stabilize: None,
        };
        let o = s.exec(&Step::Capture(cp)).unwrap();
        assert_eq!(o.image.as_ref().map(|i| (i.width(), i.height())), Some((20, 5)));
        s.record_start().unwrap();
        assert!(s.record_poll().unwrap().is_empty(), "press not finished yet");
        assert_eq!(s.record_stop().unwrap(), vec![Step::Click { x: 3, y: 4, button: MouseButton::Left, double: false }]);
        s.close();
        let log = log.lock().unwrap().clone();
        assert_eq!(log, vec![r#"Type { text: "hi bob" }"#.to_string(), "close".into()]);
        assert!(!d.path().join(".vrt/authoring").read_dir().unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with(".tmp")));
    }
}
