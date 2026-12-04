//! `vrt-adapter-x11`: black-box adapter for X11 apps (SDL apps included).
//! Capture with GetImage, input with the XTEST extension. Works headless on
//! Xvfb, which is how the VRT system tests itself on Linux with a real SDL
//! binary. Window lookup: `_NET_WM_PID` of the launched process, or title.

#[cfg(unix)]
mod x11;

#[cfg(unix)]
fn main() -> anyhow::Result<()> {
    let mut a = x11::X11Adapter::new()?;
    vrt_core::rpc::serve(&mut a)
}

#[cfg(not(unix))]
fn main() {
    eprintln!("vrt-adapter-x11 only runs on Unix with an X server");
    std::process::exit(2);
}
