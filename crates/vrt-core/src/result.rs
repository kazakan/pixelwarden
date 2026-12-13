//! Run results. Serialized as `result.json` in each run folder.

use crate::compare::CompareMetrics;
use crate::model::Threshold;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    /// No baseline yet for this environment: needs approval.
    New,
    Fail,
    /// The screen never became stable (endless animation without a mask).
    /// Kept apart from `fail` because it says nothing about visual correctness.
    Unstable,
    /// The run itself broke (adapter, target, script, environment, cancel).
    Error,
}

impl Verdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::New => "new",
            Verdict::Fail => "fail",
            Verdict::Unstable => "unstable",
            Verdict::Error => "error",
        }
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointResult {
    pub name: String,
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// `pixel` or `ssim`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub algorithm: Option<String>,
    /// The effective criteria (project → suite → checkpoint).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<Threshold>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<CompareMetrics>,
    /// The images were byte-identical, so the pixel comparison was skipped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hash_match: bool,
    /// Paths relative to the run folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
    /// expected | actual | diff in one image.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_by_side: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_sha256: Option<String>,
    pub stabilize_frames: u32,
    pub duration_ms: u64,
    /// Set by `approve`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StepLog {
    pub index: usize,
    pub kind: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaseResult {
    pub id: String,
    pub title: String,
    pub target: String,
    pub env_key: String,
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub checkpoints: Vec<CheckpointResult>,
    pub steps: Vec<StepLog>,
    pub duration_ms: u64,
    /// The worker that ran the case, in parallel runs (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Summary {
    pub cases: usize,
    pub passed: usize,
    pub failed: usize,
    pub new: usize,
    #[serde(default)]
    pub unstable: usize,
    pub errors: usize,
    pub checkpoints: usize,
}

impl Summary {
    /// CLI exit code: 0 all passed, 1 visual problems (fail, new, unstable), 2 execution errors.
    pub fn exit_code(&self, new_is_ok: bool) -> i32 {
        if self.errors > 0 {
            2
        } else if self.failed > 0 || self.unstable > 0 || (self.new > 0 && !new_is_ok) {
            1
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunResult {
    pub run_id: String,
    pub project: String,
    pub started_at: String,
    pub finished_at: String,
    pub host: String,
    pub cases: Vec<CaseResult>,
    pub summary: Summary,
    /// Set when the run stopped early (locked screen, Ctrl+C).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aborted: Option<String>,
    /// What was asked for (missing in results written before 0.2.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<RunSelection>,
    /// Cases that ran at the same time, for parallel runs (absent = 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<usize>,
}

/// The selection a run was started with.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RunSelection {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suite: Option<String>,
    /// Variables set for this run only (`vrt run --var`).
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub vars: std::collections::BTreeMap<String, String>,
}

impl RunSelection {
    /// Short human form: `suite nightly`, `tags smoke`, `2 cases`, `all`.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = &self.suite {
            parts.push(format!("suite {s}"));
        }
        if !self.tags.is_empty() {
            parts.push(format!("tags {}", self.tags.join(",")));
        }
        match self.cases.len() {
            0 => {}
            1 => parts.push(format!("case {}", self.cases[0])),
            n => parts.push(format!("{n} cases")),
        }
        if parts.is_empty() {
            "all".into()
        } else {
            parts.join(", ")
        }
    }
}

impl RunResult {
    pub fn compute_summary(&mut self) {
        let mut s = Summary { cases: self.cases.len(), ..Default::default() };
        for c in &self.cases {
            s.checkpoints += c.checkpoints.len();
            match c.verdict {
                Verdict::Pass => s.passed += 1,
                Verdict::New => s.new += 1,
                Verdict::Fail => s.failed += 1,
                Verdict::Unstable => s.unstable += 1,
                Verdict::Error => s.errors += 1,
            }
        }
        self.summary = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exit_codes() {
        let mut s = Summary::default();
        assert_eq!(s.exit_code(false), 0);
        s.new = 1;
        assert_eq!(s.exit_code(false), 1);
        assert_eq!(s.exit_code(true), 0);
        s.unstable = 1;
        assert_eq!(s.exit_code(true), 1);
        s.failed = 1;
        assert_eq!(s.exit_code(true), 1);
        s.errors = 1;
        assert_eq!(s.exit_code(true), 2);
        assert!(Verdict::Error > Verdict::Unstable && Verdict::Unstable > Verdict::Fail);
        assert!(Verdict::Fail > Verdict::New && Verdict::New > Verdict::Pass);
    }
}
