//! Child process helpers: start scripts in their own process group so that
//! the whole tree (script + whatever it started) can be killed on timeout,
//! failure or cancel.

use std::process::{Child, Command};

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
        cmd.creation_flags(CREATE_NEW_PROCESS_GROUP);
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
        let _ = std::process::Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}
