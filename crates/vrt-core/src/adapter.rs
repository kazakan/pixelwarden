//! The adapter contract. Every target type (Windows desktop/SDL black box,
//! web, Android, ...) implements it; the core only knows this trait.
//!
//! Adapters normally run as separate processes (`vrt-adapter-<name>`) and
//! speak the JSON-RPC protocol in [`crate::rpc`], so a crashing target or
//! adapter cannot take the core down and adapters may be written in any
//! language.

use crate::model::{MouseButton, Rect, WindowSpec};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Capabilities {
    pub adapter: String,
    pub version: String,
    /// Step kinds this adapter supports, e.g. `click`, `key`, `type`, `scroll`, `drag`.
    pub inputs: Vec<String>,
    /// Can capture a region of the window.
    pub capture_region: bool,
    /// Can attach to an already running window (by title).
    pub attach: bool,
    /// Free-form notes, e.g. which capture backend is in use.
    #[serde(default)]
    pub notes: Vec<String>,
    /// Can record what the user does in the target window (`record_*` methods).
    #[serde(default)]
    pub record: bool,
}

/// A raw input event recorded in the target window, in client coordinates.
/// `t` is milliseconds since `record_start`. [`crate::record::to_steps`]
/// turns a list of them into case steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecordedEvent {
    MouseDown { t: u64, x: i32, y: i32, button: MouseButton },
    MouseUp { t: u64, x: i32, y: i32, button: MouseButton },
    /// Wheel notches, positive = up / right.
    Wheel {
        t: u64,
        x: i32,
        y: i32,
        #[serde(default)]
        dx: i32,
        #[serde(default)]
        dy: i32,
    },
    /// A key press. `key` is the key name as in a `key` step (`a`, `enter`, `f5`);
    /// `mods` the held modifiers (`ctrl`, `alt`, `shift`, `win`); `text` the
    /// character it typed, if any.
    Key {
        t: u64,
        key: String,
        #[serde(default)]
        mods: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

impl RecordedEvent {
    pub fn t(&self) -> u64 {
        match self {
            RecordedEvent::MouseDown { t, .. } | RecordedEvent::MouseUp { t, .. } | RecordedEvent::Wheel { t, .. } | RecordedEvent::Key { t, .. } => *t,
        }
    }
}

impl Capabilities {
    pub fn supports_input(&self, kind: &str) -> bool {
        self.inputs.iter().any(|k| k == kind)
    }
}

/// Everything the adapter needs to start or attach to the target.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LaunchSpec {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSpec>,
    pub startup_timeout_ms: u64,
    #[serde(default)]
    pub options: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Native window handle as a number (HWND on Windows).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    pub title: String,
    /// Client area size in physical pixels.
    pub width: u32,
    pub height: u32,
    /// DPI of the window (96 = 100 %).
    pub dpi: u32,
    /// Detected details, e.g. `sdl: "SDL2 (dynamic)"`.
    #[serde(default)]
    pub details: BTreeMap<String, String>,
}

/// The host environment, used for the baseline environment key and by `doctor`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EnvInfo {
    /// `windows`, `linux`, `mock`, ...
    pub os: String,
    pub os_version: String,
    pub host: String,
    pub screen_width: u32,
    pub screen_height: u32,
    /// System DPI (96 = 100 %).
    pub dpi: u32,
    /// Problems that make capturing unreliable (locked screen, ...).
    #[serde(default)]
    pub problems: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum InputAction {
    Click { x: i32, y: i32, button: MouseButton, double: bool },
    MouseMove { x: i32, y: i32 },
    Drag { from: [i32; 2], to: [i32; 2], button: MouseButton },
    Scroll { x: i32, y: i32, dx: i32, dy: i32 },
    /// Key chord, e.g. `ctrl+shift+s`.
    Key { key: String },
    Type { text: String },
}

impl InputAction {
    pub fn kind(&self) -> &'static str {
        match self {
            InputAction::Click { .. } => "click",
            InputAction::MouseMove { .. } => "mouse_move",
            InputAction::Drag { .. } => "drag",
            InputAction::Scroll { .. } => "scroll",
            InputAction::Key { .. } => "key",
            InputAction::Type { .. } => "type",
        }
    }
}

/// A target session. All coordinates are client-area coordinates in physical pixels.
pub trait Adapter {
    fn capabilities(&mut self) -> anyhow::Result<Capabilities>;
    fn environment(&mut self) -> anyhow::Result<EnvInfo>;
    fn launch(&mut self, spec: &LaunchSpec) -> anyhow::Result<SessionInfo>;
    /// Capture the client area (or `region` of it).
    fn capture(&mut self, region: Option<Rect>) -> anyhow::Result<RgbaImage>;
    fn input(&mut self, action: &InputAction) -> anyhow::Result<()>;
    /// Close the target. Must be safe to call when nothing is running.
    fn close(&mut self) -> anyhow::Result<()>;
    /// Stop the adapter itself.
    fn shutdown(&mut self) -> anyhow::Result<()> {
        Ok(())
    }
    /// Start recording the user's mouse and keyboard input in the target window.
    /// Input the adapter sends itself is not recorded.
    fn record_start(&mut self) -> anyhow::Result<()> {
        anyhow::bail!("this adapter cannot record input")
    }
    /// Events recorded since the last call.
    fn record_poll(&mut self) -> anyhow::Result<Vec<RecordedEvent>> {
        anyhow::bail!("this adapter cannot record input")
    }
    /// Stop recording; returns the events not polled yet.
    fn record_stop(&mut self) -> anyhow::Result<Vec<RecordedEvent>> {
        anyhow::bail!("this adapter cannot record input")
    }
}

/// Steps of `case` that the adapter cannot execute (checked before running).
pub fn unsupported_steps(case: &crate::model::Case, caps: &Capabilities) -> Vec<(usize, String)> {
    use crate::model::Step;
    let mut out = Vec::new();
    for (i, s) in case.steps.iter().enumerate() {
        let kind = if matches!(s, Step::ClickImage(_)) { "click" } else { s.kind() };
        let needs_input = matches!(
            s,
            Step::Click { .. }
                | Step::MouseMove { .. }
                | Step::Drag { .. }
                | Step::Scroll { .. }
                | Step::Key { .. }
                | Step::Type { .. }
                | Step::ClickImage(_)
        );
        if needs_input && !caps.supports_input(kind) {
            out.push((i, format!("adapter `{}` does not support `{kind}`", caps.adapter)));
        }
    }
    out
}
