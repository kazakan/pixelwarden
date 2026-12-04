//! Process-wide cancellation (Ctrl+C). The runner checks it between steps
//! and inside waits, then cleans up and records what ran so far.

use std::sync::atomic::{AtomicBool, Ordering};

static CANCELLED: AtomicBool = AtomicBool::new(false);

pub fn cancel() {
    CANCELLED.store(true, Ordering::SeqCst);
}

pub fn is_cancelled() -> bool {
    CANCELLED.load(Ordering::SeqCst)
}

pub fn reset() {
    CANCELLED.store(false, Ordering::SeqCst);
}

/// Error used when a step stops because of cancellation.
#[derive(Debug, thiserror::Error)]
#[error("cancelled by user")]
pub struct Cancelled;

/// Sleep in small slices so a cancel is noticed quickly.
pub fn sleep(d: std::time::Duration) -> Result<(), Cancelled> {
    let end = std::time::Instant::now() + d;
    loop {
        if is_cancelled() {
            return Err(Cancelled);
        }
        let now = std::time::Instant::now();
        if now >= end {
            return Ok(());
        }
        std::thread::sleep((end - now).min(std::time::Duration::from_millis(20)));
    }
}
