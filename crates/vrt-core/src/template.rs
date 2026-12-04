//! Image template matching: find where a small reference image (a button,
//! an icon) appears on the screen, so black-box steps don't depend on fixed
//! coordinates when the layout moves.

use image::RgbaImage;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    pub x: u32,
    pub y: u32,
    /// Fraction of template pixels that matched (0..1).
    pub score: f64,
}

fn close(a: &[u8], b: &[u8], tol: i32) -> bool {
    (a[0] as i32 - b[0] as i32).abs() <= tol && (a[1] as i32 - b[1] as i32).abs() <= tol && (a[2] as i32 - b[2] as i32).abs() <= tol
}

/// Best position of `tpl` in `hay` where at least `min_score` of the
/// template's opaque pixels are within `tolerance` (0..255 per channel).
/// Fully transparent template pixels are ignored (use them as "don't care").
/// Scans the whole image with early exit; fine for screen-sized images and
/// button-sized templates.
pub fn find(hay: &RgbaImage, tpl: &RgbaImage, min_score: f64, tolerance: u8) -> Option<Match> {
    let (hw, hh) = hay.dimensions();
    let (tw, th) = tpl.dimensions();
    if tw == 0 || th == 0 || tw > hw || th > hh {
        return None;
    }
    let tr = tpl.as_raw();
    let hr = hay.as_raw();
    let opaque: Vec<(u32, u32)> = (0..th).flat_map(|y| (0..tw).map(move |x| (x, y))).filter(|(x, y)| tr[((y * tw + x) * 4 + 3) as usize] > 0).collect();
    if opaque.is_empty() {
        return None;
    }
    let n = opaque.len();
    let allowed_miss = ((1.0 - min_score) * n as f64).floor() as usize;
    let tol = tolerance as i32;
    let mut best: Option<Match> = None;
    for oy in 0..=(hh - th) {
        for ox in 0..=(hw - tw) {
            let mut miss = 0usize;
            let budget = match best {
                // Only look for strictly better matches once one is found.
                Some(b) => (((1.0 - b.score) * n as f64).ceil() as usize).saturating_sub(1).min(allowed_miss),
                None => allowed_miss,
            };
            let mut ok = true;
            for (x, y) in &opaque {
                let t = ((y * tw + x) * 4) as usize;
                let h = (((oy + y) * hw + ox + x) * 4) as usize;
                if !close(&tr[t..t + 3], &hr[h..h + 3], tol) {
                    miss += 1;
                    if miss > budget {
                        ok = false;
                        break;
                    }
                }
            }
            if ok {
                let score = (n - miss) as f64 / n as f64;
                if best.map(|b| score > b.score).unwrap_or(true) {
                    best = Some(Match { x: ox, y: oy, score });
                    if miss == 0 {
                        return best;
                    }
                }
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn scene(bx: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(200, 100, Rgba([240, 240, 240, 255]));
        for y in 30..50 {
            for x in bx..bx + 40 {
                img.put_pixel(x, y, Rgba([200, 60, 60, 255]));
            }
        }
        img.put_pixel(bx + 5, 35, Rgba([255, 255, 255, 255]));
        img
    }

    #[test]
    fn finds_moved_button() {
        let tpl = image::imageops::crop_imm(&scene(20), 15, 25, 50, 30).to_image();
        assert_eq!(find(&scene(20), &tpl, 1.0, 0), Some(Match { x: 15, y: 25, score: 1.0 }));
        let m = find(&scene(90), &tpl, 1.0, 0).unwrap();
        assert_eq!((m.x, m.y), (85, 25));
    }

    #[test]
    fn not_found_returns_none() {
        let mut tpl = RgbaImage::from_pixel(10, 10, Rgba([0, 0, 255, 255]));
        tpl.put_pixel(0, 0, Rgba([0, 255, 0, 255]));
        assert_eq!(find(&scene(20), &tpl, 0.95, 10), None);
        assert_eq!(find(&RgbaImage::new(5, 5), &tpl, 0.9, 0), None);
    }

    #[test]
    fn tolerance_and_partial_score() {
        let tpl = image::imageops::crop_imm(&scene(20), 15, 25, 50, 30).to_image();
        let mut noisy = scene(60);
        for x in 60..100 {
            noisy.put_pixel(x, 40, Rgba([0, 0, 0, 255]));
        }
        assert_eq!(find(&noisy, &tpl, 1.0, 0), None);
        let m = find(&noisy, &tpl, 0.95, 0).unwrap();
        assert_eq!((m.x, m.y), (55, 25));
        assert!(m.score < 1.0 && m.score >= 0.95);
    }
}
