//! Private Xvfb displays for parallel workers on Linux (`parallel.xvfb`).
//!
//! Each worker gets its own X server, so its target window, input (XTEST)
//! and screenshots never meet another worker's. The server is stopped when
//! the [`Xvfb`] value is dropped.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_SCREEN: &str = "1920x1080x24";

/// `1920x1080x24` → (1920, 1080, 24).
pub fn parse_screen(s: &str) -> Option<(u32, u32, u32)> {
    let v: Vec<u32> = s.split('x').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    match v[..] {
        [w, h, d] if w > 0 && h > 0 && [8, 16, 24, 32].contains(&d) => Some((w, h, d)),
        _ => None,
    }
}

pub struct Xvfb {
    child: Child,
    number: u32,
}

/// Display numbers already taken by a running or crashed X server.
fn taken(n: u32) -> bool {
    Path::new(&format!("/tmp/.X{n}-lock")).exists() || Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
}

impl Xvfb {
    /// Start Xvfb on the first free display from :90 and wait until it accepts connections.
    pub fn start(screen: &str) -> Result<Xvfb> {
        if !cfg!(unix) {
            bail!("parallel.xvfb works on Linux only");
        }
        if parse_screen(screen).is_none() {
            bail!("bad Xvfb screen {screen:?} (expected WIDTHxHEIGHTxDEPTH)");
        }
        // Two runs starting at once may pick the same number; the loser's
        // Xvfb exits at once (lock file) and we try the next one.
        for number in 90..190 {
            if taken(number) {
                continue;
            }
            let mut child = Command::new("Xvfb")
                .arg(format!(":{number}"))
                .args(["-screen", "0", screen, "-nolisten", "tcp", "-noreset"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("running Xvfb (install it, e.g. `apt install xvfb`)")?;
            let socket = format!("/tmp/.X11-unix/X{number}");
            let t0 = Instant::now();
            loop {
                if let Some(_status) = child.try_wait()? {
                    break; // display taken meanwhile: next number
                }
                if Path::new(&socket).exists() {
                    // The socket appears just before the server listens.
                    std::thread::sleep(Duration::from_millis(100));
                    return Ok(Xvfb { child, number });
                }
                if t0.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    let _ = child.wait();
                    bail!("Xvfb :{number} did not start within 10 s");
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        bail!("no free X display number between :90 and :189")
    }

    /// The value for `DISPLAY`, e.g. `:90`.
    pub fn display(&self) -> String {
        format!(":{}", self.number)
    }
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screens() {
        assert_eq!(parse_screen("1920x1080x24"), Some((1920, 1080, 24)));
        assert_eq!(parse_screen("800x600x16"), Some((800, 600, 16)));
        assert_eq!(parse_screen("800x600"), None);
        assert_eq!(parse_screen("0x600x24"), None);
        assert_eq!(parse_screen("800x600x7"), None);
    }
}
