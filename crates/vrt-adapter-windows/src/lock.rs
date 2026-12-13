//! Coordination between Windows adapter processes that share one desktop,
//! for parallel runs (`vrt run --workers N`).
//!
//! SendInput goes to whatever window has the focus, and the focus is one per
//! desktop. So every adapter takes the machine-wide *input lock* (a named
//! mutex in the session namespace) for the whole of an input action: focus
//! the target, send the events, let the app take them. Everything else
//! (waiting, scripts, Windows.Graphics.Capture screenshots, comparing) runs
//! in parallel. Launching also holds the lock, from starting the program
//! until its window is found and *claimed*, so that two copies of the same
//! program with the same title can't swap windows.
//!
//! A claim is a named mutex derived from the window handle that the adapter
//! keeps open while it drives the window; other adapters skip claimed windows.

use anyhow::{bail, Result};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, ReleaseMutex, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE};

const INPUT_MUTEX: &str = "Local\\pixelwarden-input";

/// How long to wait for another adapter's input action or launch.
pub const WAIT: Duration = Duration::from_secs(300);

pub struct InputLock(HANDLE);

/// Held input lock; released on drop.
pub struct InputGuard(HANDLE);

impl InputLock {
    pub fn open() -> Result<Self> {
        let h = unsafe { CreateMutexW(None, false, &HSTRING::from(INPUT_MUTEX)) }?;
        Ok(InputLock(h))
    }

    /// Wait for the lock. Taking it again on the same thread is fine (the
    /// mutex counts). A lock left by a crashed adapter is taken over.
    pub fn acquire(&self, timeout: Duration) -> Result<InputGuard> {
        let r = unsafe { WaitForSingleObject(self.0, timeout.as_millis().min(u32::MAX as u128 - 1) as u32) };
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            Ok(InputGuard(self.0))
        } else if r == WAIT_TIMEOUT {
            bail!("another vrt run kept the input lock for more than {} s (a launch that waits long for its window, or a hung adapter)", timeout.as_secs())
        } else {
            bail!("waiting for the input lock failed: {}", windows::core::Error::from_win32())
        }
    }
}

impl Drop for InputGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
        }
    }
}

impl Drop for InputLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn claim_name(h: HWND) -> HSTRING {
    HSTRING::from(format!("Local\\pixelwarden-window-{:x}", h.0 as usize))
}

/// This adapter drives the window; released on drop.
pub struct Claim(HANDLE);

impl Claim {
    pub fn new(h: HWND) -> Result<Claim> {
        Ok(Claim(unsafe { CreateMutexW(None, false, &claim_name(h)) }?))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Another adapter (or this one, before it closes) has claimed the window.
pub fn is_claimed(h: HWND) -> bool {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &claim_name(h)) } {
        Ok(m) => {
            unsafe {
                let _ = CloseHandle(m);
            }
            true
        }
        Err(_) => false,
    }
}
