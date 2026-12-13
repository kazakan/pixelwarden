//! Test asset model: project, targets, cases, steps, checkpoints.
//!
//! Everything here is (de)serialized from/to YAML files that live in the
//! project folder and are reviewed through Git.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// `vrt.yaml` at the root of a project folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub name: String,
    #[serde(default)]
    pub defaults: Defaults,
    /// Template used to compute the environment key that separates baselines.
    /// Variables: `{os}`, `{os_version}`, `{screen}`, `{dpi}`, `{scale}`, `{host}`.
    #[serde(default = "default_env_key")]
    pub env_key: String,
    #[serde(default)]
    pub targets: BTreeMap<String, Target>,
    /// Named suites: which cases to run together.
    #[serde(default)]
    pub suites: BTreeMap<String, Suite>,
    /// Project variables, usable as `${name}` in every case and in target
    /// fields. Also read from `vars.yaml` (see [`crate::store::VARS_FILE`]).
    /// A case's own `vars` override them.
    #[serde(default, deserialize_with = "crate::vars::scalar_map::deserialize", skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    /// Running cases on several instances at once (`parallel:` in `vrt.yaml`).
    #[serde(default, skip_serializing_if = "Parallel::is_default")]
    pub parallel: Parallel,
}

/// `parallel:` in `vrt.yaml`. Each worker runs one case at a time with its
/// own adapter and its own copy of the target; cases are handed out to free
/// workers in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parallel {
    /// How many cases run at the same time. Default: the number of
    /// `instances`, or 1. `vrt run --workers` overrides it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<usize>,
    /// Variables for each worker (the first map is worker 1, ...), e.g. the
    /// serial port and folder its copy of the target should use. They win
    /// over project, case and `--var` values. Every map must define the same
    /// names. A one-worker run uses the first map.
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "instance_maps")]
    pub instances: Vec<BTreeMap<String, String>>,
    /// Linux: start a private Xvfb display for each worker and point its
    /// adapter and scripts at it (`DISPLAY`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub xvfb: bool,
    /// Screen of those Xvfb displays, `WIDTHxHEIGHTxDEPTH`. Default `1920x1080x24`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xvfb_screen: Option<String>,
}

fn instance_maps<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<BTreeMap<String, String>>, D::Error> {
    #[derive(Deserialize)]
    struct M(#[serde(deserialize_with = "crate::vars::scalar_map::deserialize")] BTreeMap<String, String>);
    let v: Option<Vec<M>> = Option::deserialize(d)?;
    Ok(v.unwrap_or_default().into_iter().map(|m| m.0).collect())
}

impl Parallel {
    pub fn is_default(&self) -> bool {
        *self == Parallel::default()
    }

    /// Workers when the command line does not say.
    pub fn default_workers(&self) -> usize {
        self.workers.unwrap_or(self.instances.len()).max(1)
    }

    /// Problems with the settings, for `vrt validate` and `vrt run`.
    pub fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.workers == Some(0) {
            out.push("parallel.workers must be at least 1".into());
        }
        if let (Some(w), n) = (self.workers, self.instances.len()) {
            if n > 0 && w > n {
                out.push(format!("parallel.workers is {w} but only {n} instances are listed"));
            }
        }
        if let Some(first) = self.instances.first() {
            for (i, m) in self.instances.iter().enumerate().skip(1) {
                if m.keys().ne(first.keys()) {
                    out.push(format!("parallel.instances: instance {} defines different variables than instance 1", i + 1));
                }
            }
        }
        for m in &self.instances {
            for k in m.keys() {
                if crate::vars::is_builtin(k) || !crate::vars::valid_var_name(k) {
                    out.push(format!("parallel.instances: cannot define variable `{k}`"));
                }
            }
        }
        if let Some(s) = &self.xvfb_screen {
            if crate::xvfb::parse_screen(s).is_none() {
                out.push(format!("parallel.xvfb_screen {s:?} must look like 1920x1080x24"));
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

pub fn default_env_key() -> String {
    "{os}-{screen}-{scale}".to_string()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defaults {
    #[serde(default)]
    pub threshold: Threshold,
    #[serde(default)]
    pub stabilize: Stabilize,
    /// Default timeout for a script step.
    #[serde(default = "default_script_timeout")]
    pub script_timeout_ms: u64,
}

fn default_script_timeout() -> u64 {
    30_000
}

/// Pass/fail criteria. Every field is optional so that suites and
/// checkpoints can override only what they need.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Threshold {
    /// Per-pixel color tolerance in 0..1 (YIQ delta, like pixelmatch). Default 0.1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixel_tolerance: Option<f64>,
    /// Max ratio of differing pixels in 0..1. Default 0.001 (0.1 %).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_diff_ratio: Option<f64>,
    /// Max absolute number of differing pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_diff_pixels: Option<u64>,
    /// Max size (pixels) of the biggest connected cluster of differing pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cluster_pixels: Option<u64>,
    /// Treat anti-aliased pixels as equal. Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignore_antialiasing: Option<bool>,
    /// Minimum SSIM (only used with `algorithm: ssim`). Default 0.98.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ssim: Option<f64>,
}

impl Threshold {
    /// No field set.
    pub fn is_empty(&self) -> bool {
        *self == Threshold::default()
    }

    /// `other` wins where it has a value.
    pub fn overlay(&self, other: &Threshold) -> Threshold {
        Threshold {
            pixel_tolerance: other.pixel_tolerance.or(self.pixel_tolerance),
            max_diff_ratio: other.max_diff_ratio.or(self.max_diff_ratio),
            max_diff_pixels: other.max_diff_pixels.or(self.max_diff_pixels),
            max_cluster_pixels: other.max_cluster_pixels.or(self.max_cluster_pixels),
            ignore_antialiasing: other.ignore_antialiasing.or(self.ignore_antialiasing),
            min_ssim: other.min_ssim.or(self.min_ssim),
        }
    }

    pub fn pixel_tolerance(&self) -> f64 {
        self.pixel_tolerance.unwrap_or(0.1)
    }
    pub fn max_diff_ratio(&self) -> f64 {
        self.max_diff_ratio.unwrap_or(0.001)
    }
    pub fn ignore_antialiasing(&self) -> bool {
        self.ignore_antialiasing.unwrap_or(true)
    }
    pub fn min_ssim(&self) -> f64 {
        self.min_ssim.unwrap_or(0.98)
    }
}

/// Wait until N consecutive frames are equal before capturing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stabilize {
    #[serde(default = "d_interval")]
    pub interval_ms: u64,
    /// Number of consecutive frames that must match the previous one.
    #[serde(default = "d_stable")]
    pub stable_frames: u32,
    #[serde(default = "d_timeout")]
    pub timeout_ms: u64,
    /// Max ratio of pixels allowed to change between two frames that are still "stable".
    #[serde(default)]
    pub max_diff_ratio: f64,
}

fn d_interval() -> u64 {
    100
}
fn d_stable() -> u32 {
    3
}
fn d_timeout() -> u64 {
    10_000
}

impl Default for Stabilize {
    fn default() -> Self {
        Stabilize { interval_ms: d_interval(), stable_frames: d_stable(), timeout_ms: d_timeout(), max_diff_ratio: 0.0 }
    }
}

/// Something that can be launched or attached to and then captured.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    /// Adapter name: `windows`, `mock`, ... resolved to an executable `vrt-adapter-<name>`.
    pub adapter: String,
    /// Executable (or URL for web targets). Relative paths are relative to the project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// Find the window by (a substring of) its title instead of by process id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_title: Option<String>,
    /// Force the window's client area to this size and position.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSpec>,
    #[serde(default = "d_startup")]
    pub startup_timeout_ms: u64,
    /// Adapter-specific options, passed through untouched.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub options: BTreeMap<String, serde_json::Value>,
    /// Per-host-OS overrides, keyed by `windows`, `linux`, `macos`.
    /// Lets one case run the same app on several platforms.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub on: BTreeMap<String, TargetOverride>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetOverride {
    #[serde(default)]
    pub adapter: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    #[serde(default)]
    pub options: BTreeMap<String, serde_json::Value>,
}

impl Target {
    /// The target with the override for `os` (e.g. `std::env::consts::OS`) applied.
    pub fn for_os(&self, os: &str) -> Target {
        let mut t = self.clone();
        if let Some(o) = self.on.get(os) {
            if let Some(a) = &o.adapter {
                t.adapter = a.clone();
            }
            if o.path.is_some() {
                t.path = o.path.clone();
            }
            if let Some(a) = &o.args {
                t.args = a.clone();
            }
            if o.cwd.is_some() {
                t.cwd = o.cwd.clone();
            }
            if o.window_title.is_some() {
                t.window_title = o.window_title.clone();
            }
            t.options.extend(o.options.clone());
        }
        t.on.clear();
        t
    }
}

fn d_startup() -> u64 {
    15_000
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowSpec {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub x: i32,
    #[serde(default)]
    pub y: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    /// Free text shown in `vrt suite list` and the GUI.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Include cases that have any of these tags.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Include these case ids explicitly.
    #[serde(default)]
    pub cases: Vec<String>,
    #[serde(default, skip_serializing_if = "Threshold::is_empty")]
    pub threshold: Threshold,
}

/// How important a case is. Only used to sort and filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
}

impl Priority {
    pub fn as_str(&self) -> &'static str {
        match self {
            Priority::P0 => "p0",
            Priority::P1 => "p1",
            Priority::P2 => "p2",
            Priority::P3 => "p3",
        }
    }
}

impl std::str::FromStr for Priority {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "p0" | "0" => Ok(Priority::P0),
            "p1" | "1" => Ok(Priority::P1),
            "p2" | "2" => Ok(Priority::P2),
            "p3" | "3" => Ok(Priority::P3),
            _ => Err(format!("unknown priority {s:?} (p0, p1, p2, p3)")),
        }
    }
}

/// Life cycle of a case. `draft` and `disabled` cases are skipped when a run
/// selects all cases, by tag or by suite; they still run when named by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaseStatus {
    #[default]
    Active,
    Draft,
    Disabled,
}

impl CaseStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            CaseStatus::Active => "active",
            CaseStatus::Draft => "draft",
            CaseStatus::Disabled => "disabled",
        }
    }
    pub fn is_active(&self) -> bool {
        *self == CaseStatus::Active
    }
}

impl std::str::FromStr for CaseStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "active" => Ok(CaseStatus::Active),
            "draft" => Ok(CaseStatus::Draft),
            "disabled" => Ok(CaseStatus::Disabled),
            _ => Err(format!("unknown status {s:?} (active, draft, disabled)")),
        }
    }
}

fn is_active(s: &CaseStatus) -> bool {
    s.is_active()
}

/// One test case file (`cases/**/*.yaml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// What the case checks and why (free text, may span lines).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    #[serde(default, skip_serializing_if = "is_active")]
    pub status: CaseStatus,
    /// Person or team responsible for the case.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Free-form metadata, e.g. `requirement: REQ-12`, `ticket: BUG-301`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, String>,
    pub target: String,
    /// Case variables, usable as `${name}` in string fields. They override
    /// project variables of the same name.
    #[serde(default, deserialize_with = "crate::vars::scalar_map::deserialize", skip_serializing_if = "BTreeMap::is_empty")]
    pub vars: BTreeMap<String, String>,
    /// serde_yaml 0.9 writes enums as `!tags`; we want the friendlier `- click: {...}` form.
    #[serde(with = "serde_yaml::with::singleton_map_recursive")]
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

/// A single step. In YAML each step is a one-key map, e.g. `- click: {x: 10, y: 20}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Start the target (or attach to it).
    Launch {},
    /// Close the target.
    Close {},
    /// Sleep.
    Wait {
        ms: u64,
    },
    /// Wait until the screen stops changing.
    WaitStable {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stabilize: Option<Stabilize>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        masks: Vec<Rect>,
    },
    Click {
        x: i32,
        y: i32,
        #[serde(default, skip_serializing_if = "is_default")]
        button: MouseButton,
        #[serde(default, skip_serializing_if = "is_default")]
        double: bool,
    },
    MouseMove {
        x: i32,
        y: i32,
    },
    Drag {
        from: [i32; 2],
        to: [i32; 2],
        #[serde(default, skip_serializing_if = "is_default")]
        button: MouseButton,
    },
    Scroll {
        x: i32,
        y: i32,
        /// Wheel notches, positive = up.
        #[serde(default, skip_serializing_if = "is_default")]
        dy: i32,
        #[serde(default, skip_serializing_if = "is_default")]
        dx: i32,
    },
    /// Key chord like `enter`, `ctrl+s`, `alt+f4`, `a`.
    Key {
        key: String,
        #[serde(default = "one", skip_serializing_if = "is_one")]
        repeat: u32,
    },
    /// Type unicode text.
    Type {
        text: String,
    },
    /// Find a template image on the screen and click it (layout-independent).
    ClickImage(ClickImage),
    /// Capture a checkpoint and compare it with the baseline.
    Capture(Checkpoint),
    /// Run an external program (Python, PowerShell, exe...).
    Script(ScriptStep),
    /// Send raw bytes over TCP or UDP.
    Packet(PacketStep),
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

impl Step {
    pub fn kind(&self) -> &'static str {
        match self {
            Step::Launch {} => "launch",
            Step::Close {} => "close",
            Step::Wait { .. } => "wait",
            Step::WaitStable { .. } => "wait_stable",
            Step::Click { .. } => "click",
            Step::MouseMove { .. } => "mouse_move",
            Step::Drag { .. } => "drag",
            Step::Scroll { .. } => "scroll",
            Step::Key { .. } => "key",
            Step::Type { .. } => "type",
            Step::Capture(_) => "capture",
            Step::Script(_) => "script",
            Step::Packet(_) => "packet",
            Step::ClickImage(_) => "click_image",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    #[default]
    Pixel,
    Ssim,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    /// Unique inside the case; used as the baseline file name.
    pub name: String,
    /// Only compare this region (client-area coordinates). Default: the whole client area.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<Rect>,
    /// Regions excluded from comparison (clock, cursor, ads...).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<Rect>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub algorithm: Algorithm,
    #[serde(default, skip_serializing_if = "Threshold::is_empty")]
    pub threshold: Threshold,
    /// Wait for a stable screen first (default true).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub stable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stabilize: Option<Stabilize>,
}

fn yes() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClickImage {
    /// PNG path relative to the project folder. Transparent pixels are ignored.
    pub template: String,
    #[serde(default)]
    pub button: MouseButton,
    /// Keep looking until this timeout (the element may appear late).
    #[serde(default = "d_find_timeout")]
    pub timeout_ms: u64,
    /// Fraction of template pixels that must match (0..1).
    #[serde(default = "d_min_score")]
    pub min_score: f64,
    /// Per-channel color tolerance 0..255.
    #[serde(default = "d_tpl_tol")]
    pub tolerance: u8,
    /// Click point inside the template; default its center.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<[i32; 2]>,
}

fn d_find_timeout() -> u64 {
    5_000
}
fn d_min_score() -> f64 {
    0.98
}
fn d_tpl_tol() -> u8 {
    16
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptStep {
    /// Program and arguments. Relative program paths are resolved against the project folder.
    pub run: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Start it and go on; it is killed when the case ends.
    #[serde(default)]
    pub background: bool,
    /// If the script prints a JSON object on its last stdout line, store its
    /// string/number fields as variables.
    #[serde(default = "yes")]
    pub capture_vars: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Proto {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PacketStep {
    pub proto: Proto,
    /// `host:port`
    pub to: String,
    /// Payload as hex (`"01 02 ff"`); exclusive with `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hex: Option<String>,
    /// Payload as UTF-8 text; exclusive with `hex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default = "one")]
    pub repeat: u32,
    #[serde(default)]
    pub interval_ms: u64,
}

impl PacketStep {
    pub fn payload(&self) -> Result<Vec<u8>, String> {
        match (&self.hex, &self.text) {
            (Some(h), None) => parse_hex(h),
            (None, Some(t)) => Ok(t.as_bytes().to_vec()),
            _ => Err("packet needs exactly one of `hex` or `text`".into()),
        }
    }
}

pub fn parse_hex(s: &str) -> Result<Vec<u8>, String> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace() && *c != ':' && *c != '-').collect();
    let clean = clean.strip_prefix("0x").unwrap_or(&clean);
    if !clean.len().is_multiple_of(2) {
        return Err(format!("hex payload has odd length: {s:?}"));
    }
    (0..clean.len()).step_by(2).map(|i| u8::from_str_radix(&clean[i..i + 2], 16).map_err(|e| format!("bad hex {s:?}: {e}"))).collect()
}

/// A validation problem found before running.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Issue {
    pub case_id: String,
    pub step: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.step {
            Some(i) => write!(f, "{} step {}: {}", self.case_id, i + 1, self.message),
            None => write!(f, "{}: {}", self.case_id, self.message),
        }
    }
}

/// Rule for case ids, checkpoint names and suite names.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.') && !s.starts_with('.')
}

/// Tags are free text without spaces or commas (commas separate tags on the command line).
pub fn valid_tag(t: &str) -> bool {
    !t.is_empty() && !t.contains(',') && !t.chars().any(char::is_whitespace)
}

impl Project {
    /// Static checks of the project variables (names, built-in clashes,
    /// cycles). References to names the project does not define are checked
    /// per case, because a case may define them.
    pub fn validate_vars(&self) -> Vec<String> {
        let mut out = crate::vars::check_definitions(&[&self.vars, self.instance_layer()], true);
        out.extend(self.parallel.validate());
        out
    }

    /// The per-instance variables as seen by static checks: the names of
    /// instance 1 (all instances define the same names).
    pub fn instance_layer(&self) -> &BTreeMap<String, String> {
        static EMPTY: BTreeMap<String, String> = BTreeMap::new();
        self.parallel.instances.first().unwrap_or(&EMPTY)
    }
}

impl Case {
    /// Static checks that don't need an adapter.
    pub fn validate(&self, project: &Project) -> Vec<Issue> {
        let mut out = Vec::new();
        let mut push = |step: Option<usize>, m: String| out.push(Issue { case_id: self.id.clone(), step, message: m });
        if !valid_name(&self.id) {
            push(None, format!("case id {:?} may only contain A-Z a-z 0-9 - _ .", self.id));
        }
        if !project.targets.contains_key(&self.target) {
            push(None, format!("unknown target {:?}", self.target));
        }
        if self.steps.is_empty() {
            push(None, "case has no steps".into());
        }
        // Case variables on top of the project's: built-in names, bad names,
        // unknown references and cycles. Problems that come from the project
        // variables alone are reported once by `Project::validate_vars`.
        let project_only: std::collections::BTreeSet<String> =
            crate::vars::check_definitions(&[&project.vars, project.instance_layer()], true).into_iter().collect();
        for m in crate::vars::check_definitions(&[&project.vars, &self.vars, project.instance_layer()], false) {
            if !project_only.contains(&m) {
                push(None, m);
            }
        }
        for t in &self.tags {
            if !valid_tag(t) {
                push(None, format!("tag {t:?} may not be empty or contain spaces or commas"));
            }
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut launched = false;
        for (i, s) in self.steps.iter().enumerate() {
            match s {
                Step::Launch {} => launched = true,
                Step::Close {} => launched = false,
                Step::Capture(cp) => {
                    if !valid_name(&cp.name) {
                        push(Some(i), format!("checkpoint name {:?} may only contain A-Z a-z 0-9 - _ .", cp.name));
                    }
                    if !seen.insert(cp.name.clone()) {
                        push(Some(i), format!("duplicate checkpoint name {:?}", cp.name));
                    }
                    if !launched {
                        push(Some(i), "capture before launch".into());
                    }
                    for m in &cp.masks {
                        if m.w == 0 || m.h == 0 {
                            push(Some(i), "mask with zero width or height".into());
                        }
                    }
                    if let Some(r) = cp.region {
                        if r.w == 0 || r.h == 0 {
                            push(Some(i), "region with zero width or height".into());
                        }
                    }
                    if let Some(r) = cp.threshold.max_diff_ratio {
                        if !(0.0..=1.0).contains(&r) {
                            push(Some(i), "max_diff_ratio must be within 0..1".into());
                        }
                    }
                }
                Step::Script(sc) => {
                    if sc.run.is_empty() {
                        push(Some(i), "script.run is empty".into());
                    }
                }
                Step::Packet(p) => {
                    if let Err(e) = p.payload() {
                        // ${vars} are substituted at run time, so only complain about structure.
                        if !(p.hex.as_deref().unwrap_or("").contains("${")) {
                            push(Some(i), e);
                        }
                    }
                }
                Step::Click { .. }
                | Step::MouseMove { .. }
                | Step::Drag { .. }
                | Step::Scroll { .. }
                | Step::Key { .. }
                | Step::Type { .. }
                | Step::WaitStable { .. }
                | Step::ClickImage(_) => {
                    if !launched {
                        push(Some(i), format!("{} before launch", s.kind()));
                    }
                }
                Step::Wait { .. } => {}
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASE: &str = r#"
id: main-menu
title: Main menu
tags: [smoke]
target: app
steps:
  - launch: {}
  - wait: { ms: 100 }
  - capture: { name: start, masks: [{x: 0, y: 0, w: 10, h: 10}] }
  - click: { x: 10, y: 20 }
  - key: { key: ctrl+s }
  - type: { text: "hello ${user}" }
  - script: { run: [python, scripts/send.py, "${run_id}"], timeout_ms: 1000 }
  - packet: { proto: udp, to: "127.0.0.1:9000", hex: "01 02 ff" }
  - capture: { name: after, algorithm: ssim, threshold: { min_ssim: 0.95 } }
  - close: {}
"#;

    fn project() -> Project {
        serde_yaml::from_str("name: p\ntargets:\n  app: { adapter: mock }\n").unwrap()
    }

    #[test]
    fn parses_case_yaml() {
        let c: Case = serde_yaml::from_str(CASE).unwrap();
        assert_eq!(c.steps.len(), 10);
        assert!(matches!(c.steps[3], Step::Click { x: 10, y: 20, button: MouseButton::Left, double: false }));
        match &c.steps[8] {
            Step::Capture(cp) => {
                assert_eq!(cp.algorithm, Algorithm::Ssim);
                assert_eq!(cp.threshold.min_ssim, Some(0.95));
                assert!(cp.stable);
            }
            _ => panic!(),
        }
        assert!(c.validate(&project()).is_empty(), "{:?}", c.validate(&project()));
    }

    #[test]
    fn round_trips_yaml() {
        let c: Case = serde_yaml::from_str(CASE).unwrap();
        let s = serde_yaml::to_string(&c).unwrap();
        let c2: Case = serde_yaml::from_str(&s).unwrap();
        assert_eq!(c.steps, c2.steps);
    }

    #[test]
    fn rejects_unknown_step_and_fields() {
        let bad = "id: x\ntarget: app\nsteps:\n  - teleport: {}\n";
        assert!(serde_yaml::from_str::<Case>(bad).is_err());
        let bad = "id: x\ntarget: app\nsteps:\n  - click: {x: 1, y: 2, z: 3}\n";
        assert!(serde_yaml::from_str::<Case>(bad).is_err());
    }

    #[test]
    fn validation_finds_problems() {
        let y = "id: 'bad id'\ntarget: nope\nsteps:\n  - click: {x: 1, y: 2}\n  - launch: {}\n  - capture: {name: a}\n  - capture: {name: a}\n  - packet: {proto: tcp, to: 'x:1', hex: 'abc'}\n";
        let c: Case = serde_yaml::from_str(y).unwrap();
        let issues = c.validate(&project());
        let msgs: Vec<String> = issues.iter().map(|i| i.message.clone()).collect();
        assert!(msgs.iter().any(|m| m.contains("case id")));
        assert!(msgs.iter().any(|m| m.contains("unknown target")));
        assert!(msgs.iter().any(|m| m.contains("click before launch")));
        assert!(msgs.iter().any(|m| m.contains("duplicate checkpoint")));
        assert!(msgs.iter().any(|m| m.contains("odd length")));
    }

    #[test]
    fn threshold_overlay() {
        let base = Threshold { max_diff_ratio: Some(0.01), pixel_tolerance: Some(0.2), ..Default::default() };
        let over = Threshold { max_diff_ratio: Some(0.0), ..Default::default() };
        let t = base.overlay(&over);
        assert_eq!(t.max_diff_ratio, Some(0.0));
        assert_eq!(t.pixel_tolerance, Some(0.2));
        assert_eq!(Threshold::default().max_diff_ratio(), 0.001);
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("01 02 ff").unwrap(), vec![1, 2, 255]);
        assert_eq!(parse_hex("0xDEAD").unwrap(), vec![0xde, 0xad]);
        assert!(parse_hex("zz").is_err());
    }

    #[test]
    fn parallel_settings() {
        let p: Project = serde_yaml::from_str(
            "name: p\ntargets: {app: {adapter: mock}}\nparallel:\n  instances:\n    - {com: COM12, n: 1}\n    - {com: COM13, n: 2}\n",
        )
        .unwrap();
        assert_eq!(p.parallel.default_workers(), 2);
        assert_eq!(p.parallel.instances[1]["n"], "2");
        assert!(p.validate_vars().is_empty(), "{:?}", p.validate_vars());
        // Cases may use instance variables.
        let c: Case = serde_yaml::from_str("id: c\ntarget: app\nsteps:\n  - launch: {}\n  - type: { text: \"${com} ${instance}\" }\n").unwrap();
        assert!(c.validate(&p).is_empty(), "{:?}", c.validate(&p));

        let bad: Project = serde_yaml::from_str(
            "name: p\nparallel:\n  workers: 3\n  xvfb_screen: big\n  instances:\n    - {com: COM12}\n    - {port: 1, instance: 2}\n",
        )
        .unwrap();
        let problems = bad.validate_vars().join("\n");
        assert!(problems.contains("only 2 instances"), "{problems}");
        assert!(problems.contains("instance 2 defines different variables"), "{problems}");
        assert!(problems.contains("cannot define variable `instance`"), "{problems}");
        assert!(problems.contains("xvfb_screen"), "{problems}");
        assert_eq!(Project { parallel: Parallel::default(), ..bad }.parallel.default_workers(), 1);
    }
}
