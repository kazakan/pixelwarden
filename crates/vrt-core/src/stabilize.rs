//! Wait until the screen stops changing. Black-box targets can't tell us when
//! they finished drawing, so we capture repeatedly until `stable_frames`
//! consecutive frames match the previous one.

use crate::compare::{mask_bitmap, quick_diff_ratio};
use crate::model::{Rect, Stabilize};
use image::RgbaImage;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Stable {
    pub image: RgbaImage,
    pub frames: u32,
    pub elapsed: Duration,
}

#[derive(Debug, thiserror::Error)]
pub enum StabilizeError {
    #[error("screen did not become stable within {timeout_ms} ms ({frames} frames, last change {last_ratio:.4}%)")]
    Timeout { timeout_ms: u64, frames: u32, last_ratio: f64, last: Box<RgbaImage> },
    #[error("cancelled by user")]
    Cancelled,
    #[error("capture failed: {0:#}")]
    Capture(anyhow::Error),
}

/// `capture` grabs one frame. `masks` are excluded (blinking cursor, clock).
pub fn wait_stable<F>(mut capture: F, cfg: &Stabilize, masks: &[Rect], region: Option<Rect>) -> Result<Stable, StabilizeError>
where
    F: FnMut() -> anyhow::Result<RgbaImage>,
{
    let start = Instant::now();
    let timeout = Duration::from_millis(cfg.timeout_ms);
    let mut prev = capture().map_err(StabilizeError::Capture)?;
    let mut frames = 1;
    let mut streak = 0;
    let mut last_ratio = 0.0;
    let need = cfg.stable_frames.max(1);
    loop {
        if start.elapsed() >= timeout {
            return Err(StabilizeError::Timeout { timeout_ms: cfg.timeout_ms, frames, last_ratio: last_ratio * 100.0, last: Box::new(prev) });
        }
        crate::cancel::sleep(Duration::from_millis(cfg.interval_ms)).map_err(|_| StabilizeError::Cancelled)?;
        let cur = capture().map_err(StabilizeError::Capture)?;
        frames += 1;
        let ratio = if cur.dimensions() != prev.dimensions() {
            1.0
        } else {
            let m = mask_bitmap(cur.width(), cur.height(), masks, region);
            // Exact comparison (tolerance 0) unless max_diff_ratio allows noise.
            quick_diff_ratio(&prev, &cur, &m, 0.0)
        };
        last_ratio = ratio;
        if ratio <= cfg.max_diff_ratio {
            streak += 1;
            if streak >= need {
                return Ok(Stable { image: cur, frames, elapsed: start.elapsed() });
            }
        } else {
            streak = 0;
        }
        prev = cur;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn cfg() -> Stabilize {
        Stabilize { interval_ms: 1, stable_frames: 3, timeout_ms: 2000, max_diff_ratio: 0.0 }
    }

    #[test]
    fn waits_for_animation_to_end() {
        let mut n = 0u8;
        let r = wait_stable(
            || {
                n = n.saturating_add(1);
                let v = if n < 6 { n * 20 } else { 200 };
                Ok(RgbaImage::from_pixel(4, 4, Rgba([v, 0, 0, 255])))
            },
            &cfg(),
            &[],
            None,
        )
        .unwrap();
        assert_eq!(r.image.get_pixel(0, 0)[0], 200);
        assert!(r.frames >= 8);
    }

    #[test]
    fn times_out_on_endless_change() {
        let mut n = 0u8;
        let cfg = Stabilize { timeout_ms: 50, ..cfg() };
        let r = wait_stable(
            || {
                n = n.wrapping_add(1);
                Ok(RgbaImage::from_pixel(4, 4, Rgba([n, 0, 0, 255])))
            },
            &cfg,
            &[],
            None,
        );
        assert!(matches!(r, Err(StabilizeError::Timeout { .. })));
    }

    #[test]
    fn masked_blinking_area_is_ignored() {
        let mut n = 0u8;
        let r = wait_stable(
            || {
                n = n.wrapping_add(1);
                let mut img = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
                img.put_pixel(0, 0, Rgba([n, n, n, 255]));
                Ok(img)
            },
            &cfg(),
            &[Rect { x: 0, y: 0, w: 1, h: 1 }],
            None,
        );
        assert!(r.is_ok());
    }
}
