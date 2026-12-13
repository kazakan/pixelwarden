//! Adapter process protocol: line-delimited JSON-RPC over stdio.
//!
//! Request:  `{"id": 1, "method": "launch", "params": {...}}`
//! Response: `{"id": 1, "result": ...}` or `{"id": 1, "error": {"message": "..."}}`
//!
//! Methods: `capabilities`, `environment`, `launch` (LaunchSpec),
//! `capture` (`{"region": Rect|null, "out": "<png path>"}` → `{"width", "height"}`),
//! `input` (InputAction), `close`, `shutdown`, and optionally (when
//! `capabilities.record` is true) `record_start`, `record_poll` and
//! `record_stop`, which return arrays of `RecordedEvent`.
//!
//! Captured images are exchanged as PNG files whose path the core chooses,
//! which keeps the protocol text-only and easy to implement in any language.
//! Adapters log to stderr; stdout is reserved for responses.

use crate::adapter::{Adapter, Capabilities, EnvInfo, InputAction, LaunchSpec, RecordedEvent, SessionInfo};
use crate::model::Rect;
use anyhow::{anyhow, bail, Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::time::Duration;

#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RpcError {
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CaptureParams {
    pub region: Option<Rect>,
    pub out: PathBuf,
}

/// Client side: an adapter running in a child process.
pub struct RpcAdapter {
    name: String,
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<std::io::Result<String>>,
    next_id: u64,
    tmp_dir: PathBuf,
    /// Timeout for ordinary calls.
    pub call_timeout: Duration,
}

impl RpcAdapter {
    /// Start `program` and talk to it over stdio.
    pub fn spawn(name: &str, program: &Path, tmp_dir: &Path) -> Result<Self> {
        Self::spawn_with_env(name, program, tmp_dir, &Default::default())
    }

    /// [`RpcAdapter::spawn`] with extra environment variables for the adapter process.
    pub fn spawn_with_env(name: &str, program: &Path, tmp_dir: &Path, env: &std::collections::BTreeMap<String, String>) -> Result<Self> {
        let mut cmd = Command::new(program);
        cmd.envs(env);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        // Ctrl+C goes to vrt only; vrt then closes the app and stops the adapter in order.
        // (On Windows a console Ctrl+C otherwise kills the adapter at once and the app is left running.)
        crate::proc::new_group(&mut cmd);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("starting adapter {}", program.display()))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match r.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => {
                        if tx.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                        break;
                    }
                }
            }
        });
        std::fs::create_dir_all(tmp_dir)?;
        Ok(RpcAdapter {
            name: name.to_string(),
            child,
            stdin,
            rx,
            next_id: 1,
            tmp_dir: tmp_dir.to_path_buf(),
            call_timeout: Duration::from_secs(60),
        })
    }

    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let req = Request { id, method: method.to_string(), params };
        let mut line = serde_json::to_string(&req)?;
        line.push('\n');
        self.stdin
            .write_all(line.as_bytes())
            .and_then(|_| self.stdin.flush())
            .with_context(|| format!("adapter `{}` is not accepting requests (crashed?)", self.name))?;
        loop {
            let line = match self.rx.recv_timeout(timeout) {
                Ok(Ok(l)) => l,
                Ok(Err(e)) => bail!("adapter `{}` read error: {e}", self.name),
                Err(RecvTimeoutError::Timeout) => {
                    bail!("adapter `{}` did not answer `{method}` within {:?}", self.name, timeout)
                }
                Err(RecvTimeoutError::Disconnected) => bail!("adapter `{}` exited during `{method}`", self.name),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let resp: Response = match serde_json::from_str(trimmed) {
                Ok(r) => r,
                // Stray stdout output from a misbehaving adapter: show it, keep waiting.
                Err(_) => {
                    eprintln!("[{}] {}", self.name, trimmed);
                    continue;
                }
            };
            if resp.id != id {
                continue;
            }
            if let Some(e) = resp.error {
                bail!("{}", e.message);
            }
            return Ok(resp.result.unwrap_or(Value::Null));
        }
    }
}

impl Adapter for RpcAdapter {
    fn capabilities(&mut self) -> Result<Capabilities> {
        Ok(serde_json::from_value(self.call("capabilities", Value::Null, self.call_timeout)?)?)
    }
    fn environment(&mut self) -> Result<EnvInfo> {
        Ok(serde_json::from_value(self.call("environment", Value::Null, self.call_timeout)?)?)
    }
    fn launch(&mut self, spec: &LaunchSpec) -> Result<SessionInfo> {
        let t = Duration::from_millis(spec.startup_timeout_ms) + Duration::from_secs(10);
        Ok(serde_json::from_value(self.call("launch", serde_json::to_value(spec)?, t)?)?)
    }
    fn capture(&mut self, region: Option<Rect>) -> Result<RgbaImage> {
        let out = self.tmp_dir.join(format!("cap-{}-{}.png", std::process::id(), self.next_id));
        let params = serde_json::to_value(CaptureParams { region, out: out.clone() })?;
        self.call("capture", params, self.call_timeout)?;
        let img = image::open(&out).with_context(|| format!("reading capture {}", out.display()))?.to_rgba8();
        let _ = std::fs::remove_file(&out);
        Ok(img)
    }
    fn input(&mut self, action: &InputAction) -> Result<()> {
        self.call("input", serde_json::to_value(action)?, self.call_timeout)?;
        Ok(())
    }
    fn close(&mut self) -> Result<()> {
        self.call("close", Value::Null, self.call_timeout)?;
        Ok(())
    }
    fn record_start(&mut self) -> Result<()> {
        self.call("record_start", Value::Null, self.call_timeout)?;
        Ok(())
    }
    fn record_poll(&mut self) -> Result<Vec<RecordedEvent>> {
        Ok(serde_json::from_value(self.call("record_poll", Value::Null, self.call_timeout)?)?)
    }
    fn record_stop(&mut self) -> Result<Vec<RecordedEvent>> {
        Ok(serde_json::from_value(self.call("record_stop", Value::Null, self.call_timeout)?)?)
    }
    fn shutdown(&mut self) -> Result<()> {
        let _ = self.call("shutdown", Value::Null, Duration::from_secs(5));
        for _ in 0..50 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        Ok(())
    }
}

impl Drop for RpcAdapter {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Server side: run `adapter` on stdin/stdout until `shutdown` or EOF.
/// Adapter binaries call this from `main`.
pub fn serve<A: Adapter>(adapter: &mut A) -> Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let (resp, stop) = match serde_json::from_str::<Request>(&line) {
            Err(e) => (Response { id: 0, result: None, error: Some(RpcError { message: format!("bad request: {e}") }) }, false),
            Ok(req) => {
                let stop = req.method == "shutdown";
                let r = dispatch(adapter, &req.method, req.params);
                let resp = match r {
                    Ok(v) => Response { id: req.id, result: Some(v), error: None },
                    Err(e) => Response { id: req.id, result: None, error: Some(RpcError { message: format!("{e:#}") }) },
                };
                (resp, stop)
            }
        };
        writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
        stdout.flush()?;
        if stop {
            break;
        }
    }
    let _ = adapter.close();
    Ok(())
}

fn dispatch<A: Adapter>(a: &mut A, method: &str, params: Value) -> Result<Value> {
    Ok(match method {
        "capabilities" => serde_json::to_value(a.capabilities()?)?,
        "environment" => serde_json::to_value(a.environment()?)?,
        "launch" => serde_json::to_value(a.launch(&serde_json::from_value(params)?)?)?,
        "capture" => {
            let p: CaptureParams = serde_json::from_value(params)?;
            let img = a.capture(p.region)?;
            save_png_fast(&img, &p.out)?;
            json!({"width": img.width(), "height": img.height()})
        }
        "input" => {
            a.input(&serde_json::from_value::<InputAction>(params)?)?;
            Value::Null
        }
        "close" => {
            a.close()?;
            Value::Null
        }
        "record_start" => {
            a.record_start()?;
            Value::Null
        }
        "record_poll" => serde_json::to_value(a.record_poll()?)?,
        "record_stop" => serde_json::to_value(a.record_stop()?)?,
        "shutdown" => {
            a.close()?;
            a.shutdown()?;
            Value::Null
        }
        other => return Err(anyhow!("unknown method `{other}`")),
    })
}

/// PNG with fast compression (captures are taken often during stabilization).
pub fn save_png_fast(img: &RgbaImage, path: &Path) -> Result<()> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let f = std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let enc = PngEncoder::new_with_quality(std::io::BufWriter::new(f), CompressionType::Fast, FilterType::Sub);
    enc.write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)?;
    Ok(())
}

/// Find the executable of adapter `name`: `VRT_ADAPTER_<NAME>` env var, next
/// to the current executable, then `PATH`.
pub fn find_adapter(name: &str) -> Option<PathBuf> {
    let env_name = format!("VRT_ADAPTER_{}", name.to_uppercase().replace('-', "_"));
    if let Ok(p) = std::env::var(&env_name) {
        return Some(PathBuf::from(p));
    }
    let file = format!("vrt-adapter-{name}{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join(&file);
            if p.is_file() {
                return Some(p);
            }
            // `cargo test` puts test binaries in target/<profile>/deps.
            if let Some(parent) = dir.parent() {
                let p = parent.join(&file);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(&file)).find(|p| p.is_file())
}
