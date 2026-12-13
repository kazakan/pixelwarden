//! `vrt-adapter-windows`: black-box adapter for Windows desktop apps,
//! including compiled SDL2/SDL3 binaries that can't be instrumented.
//!
//! * capture: Windows.Graphics.Capture (per window, cursor excluded), with
//!   PrintWindow and screen BitBlt as alternatives (`options.capture`).
//! * input: SendInput (absolute mouse, virtual key + scan code, unicode text).
//! * process: launch + find the top-level window of the process (or attach
//!   by title), force the client size, close with WM_CLOSE then kill.
//! * parallel runs: input actions and launches of all adapters on the desktop
//!   take turns through a machine-wide lock (see `lock`).
//!
//! Speaks the JSON-RPC protocol of `vrt_core::rpc` on stdio.

#[cfg_attr(not(windows), allow(dead_code))]
mod keys;
#[cfg(windows)]
mod lock;
#[cfg(windows)]
mod rec;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let mut a = win::WinAdapter::new()?;
    vrt_core::rpc::serve(&mut a)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("vrt-adapter-windows only runs on Windows");
    std::process::exit(2);
}
