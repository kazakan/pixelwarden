//! Child process helpers: start scripts in their own process group so that
//! the whole tree (script + whatever it started) can be killed on timeout,
//! failure or cancel.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};

static HIDE_CONSOLES: AtomicBool = AtomicBool::new(false);

/// Start console children (adapters, scripts) without a console window.
/// The GUI turns this on: it has no console of its own, so each console
/// child would otherwise open a window. No effect outside Windows.
pub fn hide_child_consoles(on: bool) {
    HIDE_CONSOLES.store(on, Ordering::SeqCst);
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Put the command in a new process group (Unix) / process group + no console
/// signal inheritance (Windows).
pub fn new_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let hide = if HIDE_CONSOLES.load(Ordering::SeqCst) { CREATE_NO_WINDOW } else { 0 };
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP | hide);
    }
}

/// Kill `child` and its descendants (it must have been started with [`new_group`]).
pub fn kill_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill").args(["-KILL", "--", &format!("-{pid}")]).status();
    }
    #[cfg(windows)]
    kill_pid_tree(pid);
    let _ = child.kill();
    let _ = child.wait();
}

/// Kill a process we did not start ourselves (the app an adapter launched) and
/// its descendants. On Unix only the process itself is killed: it may not lead
/// its own process group.
pub fn kill_pid_tree(pid: u32) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("taskkill")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}
