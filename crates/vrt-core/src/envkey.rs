//! Environment key: separates baselines by OS, screen size and DPI scale,
//! because GPU and font rendering differ between environments.

use crate::adapter::EnvInfo;

/// Expand `template` (see [`crate::model::Project::env_key`]) and sanitize it
/// into a folder-safe name.
pub fn env_key(template: &str, env: &EnvInfo) -> String {
    let scale = (env.dpi as f64 * 100.0 / 96.0).round() as u32;
    let s = template
        .replace("{os}", &env.os)
        .replace("{os_version}", &env.os_version)
        .replace("{screen}", &format!("{}x{}", env.screen_width, env.screen_height))
        .replace("{dpi}", &env.dpi.to_string())
        .replace("{scale}", &format!("{scale}pct"))
        .replace("{host}", &env.host);
    sanitize(&s)
}

pub fn sanitize(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect();
    let out = out.trim_matches('.').to_string();
    if out.is_empty() {
        "default".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn builds_key() {
        let e = EnvInfo {
            os: "windows".into(),
            os_version: "10.0.22631".into(),
            host: "my pc".into(),
            screen_width: 1920,
            screen_height: 1080,
            dpi: 144,
            ..Default::default()
        };
        assert_eq!(env_key("{os}-{screen}-{scale}", &e), "windows-1920x1080-150pct");
        assert_eq!(env_key("{host}/{os_version}", &e), "my_pc_10.0.22631");
        assert_eq!(env_key("..", &e), "default");
    }
}
