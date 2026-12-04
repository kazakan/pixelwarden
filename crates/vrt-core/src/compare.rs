//! Image comparison engine: preprocessing (region, masks), comparison
//! (pixel with tolerance + anti-aliasing detection, or SSIM), judgment and a
//! diff image.

use crate::model::{Algorithm, Rect, Threshold};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompareMetrics {
    pub width: u32,
    pub height: u32,
    /// Pixels that took part in the comparison (total minus masked).
    pub compared_pixels: u64,
    pub diff_pixels: u64,
    pub diff_ratio: f64,
    pub antialiased_pixels: u64,
    /// Size of the biggest 8-connected cluster of differing pixels.
    pub largest_cluster: u64,
    /// Bounding box of all differing pixels.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_bbox: Option<Rect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssim: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct CompareOutcome {
    pub passed: bool,
    pub metrics: CompareMetrics,
    /// Human readable reasons of a failure.
    pub reasons: Vec<String>,
    pub diff_image: RgbaImage,
}

#[derive(Debug, thiserror::Error)]
pub enum CompareError {
    #[error("image size differs: expected {0}x{1}, actual {2}x{3}")]
    SizeMismatch(u32, u32, u32, u32),
    #[error("region {0:?} is outside the {1}x{2} image")]
    RegionOutside(Rect, u32, u32),
}

/// Cut `region` out of `img` (or clone it when `None`).
pub fn crop(img: &RgbaImage, region: Option<Rect>) -> Result<RgbaImage, CompareError> {
    match region {
        None => Ok(img.clone()),
        Some(r) => {
            if r.x + r.w > img.width() || r.y + r.h > img.height() {
                return Err(CompareError::RegionOutside(r, img.width(), img.height()));
            }
            Ok(image::imageops::crop_imm(img, r.x, r.y, r.w, r.h).to_image())
        }
    }
}

/// Mask in image coordinates. `region` offset is subtracted from mask coordinates
/// so masks are always written in client-area coordinates.
pub fn mask_bitmap(width: u32, height: u32, masks: &[Rect], region: Option<Rect>) -> Vec<bool> {
    let (ox, oy) = region.map(|r| (r.x as i64, r.y as i64)).unwrap_or((0, 0));
    let mut m = vec![false; (width * height) as usize];
    for r in masks {
        let x0 = (r.x as i64 - ox).max(0);
        let y0 = (r.y as i64 - oy).max(0);
        let x1 = (r.x as i64 + r.w as i64 - ox).min(width as i64);
        let y1 = (r.y as i64 + r.h as i64 - oy).min(height as i64);
        for y in y0..y1.max(y0) {
            for x in x0..x1.max(x0) {
                m[(y as u32 * width + x as u32) as usize] = true;
            }
        }
    }
    m
}

/// Compare `expected` (baseline) and `actual`. Both must already be cropped to the region.
pub fn compare(
    expected: &RgbaImage,
    actual: &RgbaImage,
    mask: &[bool],
    algorithm: Algorithm,
    th: &Threshold,
) -> Result<CompareOutcome, CompareError> {
    let (w, h) = expected.dimensions();
    if actual.dimensions() != (w, h) {
        return Err(CompareError::SizeMismatch(w, h, actual.width(), actual.height()));
    }
    assert_eq!(mask.len(), (w * h) as usize, "mask size");

    let pd = pixel_diff(expected, actual, mask, th.pixel_tolerance(), th.ignore_antialiasing());
    let compared = mask.iter().filter(|m| !**m).count() as u64;
    let diff_count = pd.diff.iter().filter(|d| **d == PixelState::Diff).count() as u64;
    let aa_count = pd.diff.iter().filter(|d| **d == PixelState::AntiAliased).count() as u64;
    let ratio = if compared == 0 { 0.0 } else { diff_count as f64 / compared as f64 };
    let (largest_cluster, diff_bbox) = clusters(&pd.diff, w, h);

    let mut metrics = CompareMetrics {
        width: w,
        height: h,
        compared_pixels: compared,
        diff_pixels: diff_count,
        diff_ratio: ratio,
        antialiased_pixels: aa_count,
        largest_cluster,
        diff_bbox,
        ssim: None,
    };

    let mut reasons = Vec::new();
    let diff_image;
    match algorithm {
        Algorithm::Pixel => {
            if ratio > th.max_diff_ratio() {
                reasons.push(format!(
                    "diff ratio {:.4}% > {:.4}%",
                    ratio * 100.0,
                    th.max_diff_ratio() * 100.0
                ));
            }
            diff_image = render_diff(actual, &pd.diff, mask);
        }
        Algorithm::Ssim => {
            let (score, map) = ssim(expected, actual, mask);
            metrics.ssim = Some(score);
            if score < th.min_ssim() {
                reasons.push(format!("SSIM {:.5} < {:.5}", score, th.min_ssim()));
            }
            diff_image = render_ssim(actual, &map, mask);
        }
    }
    if let Some(max) = th.max_diff_pixels {
        if diff_count > max {
            reasons.push(format!("{diff_count} differing pixels > {max}"));
        }
    }
    if let Some(max) = th.max_cluster_pixels {
        if largest_cluster > max {
            reasons.push(format!("largest diff cluster {largest_cluster} px > {max}"));
        }
    }
    Ok(CompareOutcome { passed: reasons.is_empty(), metrics, reasons, diff_image })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelState {
    Same,
    Masked,
    AntiAliased,
    Diff,
}

pub struct PixelDiff {
    pub diff: Vec<PixelState>,
}

/// Fast check used by stabilization: ratio of pixels whose color delta exceeds
/// `tolerance`, ignoring masked pixels and without anti-aliasing detection.
pub fn quick_diff_ratio(a: &RgbaImage, b: &RgbaImage, mask: &[bool], tolerance: f64) -> f64 {
    if a.dimensions() != b.dimensions() {
        return 1.0;
    }
    let max_delta = 35215.0 * tolerance * tolerance;
    let (ar, br) = (a.as_raw(), b.as_raw());
    let mut diff = 0u64;
    let mut total = 0u64;
    for (i, masked) in mask.iter().enumerate().take((a.width() * a.height()) as usize) {
        if *masked {
            continue;
        }
        total += 1;
        let k = i * 4;
        if ar[k..k + 4] != br[k..k + 4] && color_delta(ar, br, k, k, false).abs() > max_delta {
            diff += 1;
        }
    }
    if total == 0 {
        0.0
    } else {
        diff as f64 / total as f64
    }
}

/// Port of the pixelmatch algorithm (ISC, Mapbox): YIQ color delta and
/// anti-aliasing detection (Vysniauskas 2009).
pub fn pixel_diff(a: &RgbaImage, b: &RgbaImage, mask: &[bool], tolerance: f64, ignore_aa: bool) -> PixelDiff {
    let (w, h) = a.dimensions();
    let (ar, br) = (a.as_raw(), b.as_raw());
    let max_delta = 35215.0 * tolerance * tolerance;
    let mut diff = vec![PixelState::Same; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            if mask[i] {
                diff[i] = PixelState::Masked;
                continue;
            }
            let k = i * 4;
            if ar[k..k + 4] == br[k..k + 4] {
                continue;
            }
            let delta = color_delta(ar, br, k, k, false);
            if delta.abs() > max_delta {
                if ignore_aa && (antialiased(ar, x, y, w, h, br) || antialiased(br, x, y, w, h, ar)) {
                    diff[i] = PixelState::AntiAliased;
                } else {
                    diff[i] = PixelState::Diff;
                }
            }
        }
    }
    PixelDiff { diff }
}

fn blend(c: f64, a: f64) -> f64 {
    255.0 + (c - 255.0) * a
}
fn rgb2y(r: f64, g: f64, b: f64) -> f64 {
    r * 0.29889531 + g * 0.58662247 + b * 0.11448223
}
fn rgb2i(r: f64, g: f64, b: f64) -> f64 {
    r * 0.59597799 - g * 0.27417610 - b * 0.32180189
}
fn rgb2q(r: f64, g: f64, b: f64) -> f64 {
    r * 0.21147017 - g * 0.52261711 + b * 0.31114694
}

fn px(img: &[u8], k: usize) -> (f64, f64, f64) {
    let (mut r, mut g, mut b, a) = (img[k] as f64, img[k + 1] as f64, img[k + 2] as f64, img[k + 3] as f64);
    if a < 255.0 {
        let a = a / 255.0;
        r = blend(r, a);
        g = blend(g, a);
        b = blend(b, a);
    }
    (r, g, b)
}

fn color_delta(img1: &[u8], img2: &[u8], k: usize, m: usize, y_only: bool) -> f64 {
    if img1[k..k + 4] == img2[m..m + 4] {
        return 0.0;
    }
    let (r1, g1, b1) = px(img1, k);
    let (r2, g2, b2) = px(img2, m);
    let y1 = rgb2y(r1, g1, b1);
    let y2 = rgb2y(r2, g2, b2);
    let y = y1 - y2;
    if y_only {
        return y;
    }
    let i = rgb2i(r1, g1, b1) - rgb2i(r2, g2, b2);
    let q = rgb2q(r1, g1, b1) - rgb2q(r2, g2, b2);
    let delta = 0.5053 * y * y + 0.299 * i * i + 0.1957 * q * q;
    if y1 > y2 {
        -delta
    } else {
        delta
    }
}

fn antialiased(img: &[u8], x1: u32, y1: u32, w: u32, h: u32, img2: &[u8]) -> bool {
    let x0 = x1.saturating_sub(1);
    let y0 = y1.saturating_sub(1);
    let x2 = (x1 + 1).min(w - 1);
    let y2 = (y1 + 1).min(h - 1);
    let pos = ((y1 * w + x1) * 4) as usize;
    let mut zeroes = if x1 == x0 || x1 == x2 || y1 == y0 || y1 == y2 { 1 } else { 0 };
    let (mut min, mut max) = (0.0f64, 0.0f64);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (0, 0, 0, 0);
    for x in x0..=x2 {
        for y in y0..=y2 {
            if x == x1 && y == y1 {
                continue;
            }
            let delta = color_delta(img, img, pos, ((y * w + x) * 4) as usize, true);
            if delta == 0.0 {
                zeroes += 1;
                if zeroes > 2 {
                    return false;
                }
            } else if delta < min {
                min = delta;
                min_x = x;
                min_y = y;
            } else if delta > max {
                max = delta;
                max_x = x;
                max_y = y;
            }
        }
    }
    if min == 0.0 || max == 0.0 {
        return false;
    }
    (has_many_siblings(img, min_x, min_y, w, h) && has_many_siblings(img2, min_x, min_y, w, h))
        || (has_many_siblings(img, max_x, max_y, w, h) && has_many_siblings(img2, max_x, max_y, w, h))
}

fn has_many_siblings(img: &[u8], x1: u32, y1: u32, w: u32, h: u32) -> bool {
    let x0 = x1.saturating_sub(1);
    let y0 = y1.saturating_sub(1);
    let x2 = (x1 + 1).min(w - 1);
    let y2 = (y1 + 1).min(h - 1);
    let pos = ((y1 * w + x1) * 4) as usize;
    let mut zeroes = if x1 == x0 || x1 == x2 || y1 == y0 || y1 == y2 { 1 } else { 0 };
    for x in x0..=x2 {
        for y in y0..=y2 {
            if x == x1 && y == y1 {
                continue;
            }
            let pos2 = ((y * w + x) * 4) as usize;
            if img[pos..pos + 4] == img[pos2..pos2 + 4] {
                zeroes += 1;
            }
            if zeroes > 2 {
                return true;
            }
        }
    }
    false
}

/// Largest 8-connected cluster of `Diff` pixels and the bounding box of all of them.
fn clusters(diff: &[PixelState], w: u32, h: u32) -> (u64, Option<Rect>) {
    let mut seen = vec![false; diff.len()];
    let mut largest = 0u64;
    let (mut bx0, mut by0, mut bx1, mut by1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    let mut stack = Vec::new();
    for start in 0..diff.len() {
        if diff[start] != PixelState::Diff || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut size = 0u64;
        while let Some(i) = stack.pop() {
            size += 1;
            let (x, y) = ((i as u32) % w, (i as u32) / w);
            bx0 = bx0.min(x);
            by0 = by0.min(y);
            bx1 = bx1.max(x);
            by1 = by1.max(y);
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = (ny as u32 * w + nx as u32) as usize;
                    if !seen[j] && diff[j] == PixelState::Diff {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        largest = largest.max(size);
    }
    let bbox = (bx0 != u32::MAX).then(|| Rect { x: bx0, y: by0, w: bx1 - bx0 + 1, h: by1 - by0 + 1 });
    (largest, bbox)
}

fn faded_gray(img: &RgbaImage, x: u32, y: u32) -> u8 {
    let p = img.get_pixel(x, y).0;
    let yv = rgb2y(p[0] as f64, p[1] as f64, p[2] as f64);
    blend(yv, 0.1 * p[3] as f64 / 255.0).clamp(0.0, 255.0) as u8
}

/// Faded grayscale of `actual` with red = diff, yellow = anti-aliased, blue tint = masked.
fn render_diff(actual: &RgbaImage, diff: &[PixelState], mask: &[bool]) -> RgbaImage {
    let (w, h) = actual.dimensions();
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let g = faded_gray(actual, x, y);
            let p = match diff[i] {
                PixelState::Diff => Rgba([255, 0, 0, 255]),
                PixelState::AntiAliased => Rgba([255, 255, 0, 255]),
                _ if mask[i] => Rgba([g / 2, g / 2, 200, 255]),
                _ => Rgba([g, g, g, 255]),
            };
            out.put_pixel(x, y, p);
        }
    }
    out
}

fn luma(img: &RgbaImage) -> Vec<f64> {
    img.pixels().map(|p| rgb2y(p[0] as f64, p[1] as f64, p[2] as f64)).collect()
}

const SSIM_WIN: u32 = 8;

/// Mean SSIM over 8x8 windows (step 4) on luminance. Masked pixels are taken
/// from `expected` in both images so they never count as a difference.
/// Returns (score, per-window map in window grid order with its grid width).
pub fn ssim(expected: &RgbaImage, actual: &RgbaImage, mask: &[bool]) -> (f64, SsimMap) {
    let (w, h) = expected.dimensions();
    let a = luma(expected);
    let mut b = luma(actual);
    for i in 0..b.len() {
        if mask[i] {
            b[i] = a[i];
        }
    }
    let win = SSIM_WIN.min(w).min(h).max(1);
    let step = (win / 2).max(1);
    let c1 = (0.01f64 * 255.0).powi(2);
    let c2 = (0.03f64 * 255.0).powi(2);
    let mut scores = Vec::new();
    let xs: Vec<u32> = (0..=w.saturating_sub(win)).step_by(step as usize).collect();
    let ys: Vec<u32> = (0..=h.saturating_sub(win)).step_by(step as usize).collect();
    for &y0 in &ys {
        for &x0 in &xs {
            let n = (win * win) as f64;
            let (mut ma, mut mb) = (0.0, 0.0);
            for y in y0..y0 + win {
                for x in x0..x0 + win {
                    let i = (y * w + x) as usize;
                    ma += a[i];
                    mb += b[i];
                }
            }
            ma /= n;
            mb /= n;
            let (mut va, mut vb, mut cov) = (0.0, 0.0, 0.0);
            for y in y0..y0 + win {
                for x in x0..x0 + win {
                    let i = (y * w + x) as usize;
                    let (da, db) = (a[i] - ma, b[i] - mb);
                    va += da * da;
                    vb += db * db;
                    cov += da * db;
                }
            }
            va /= n - 1.0;
            vb /= n - 1.0;
            cov /= n - 1.0;
            let s = ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
            scores.push(s);
        }
    }
    let mean = if scores.is_empty() { 1.0 } else { scores.iter().sum::<f64>() / scores.len() as f64 };
    (mean, SsimMap { scores, cols: xs.len() as u32, win, step })
}

pub struct SsimMap {
    pub scores: Vec<f64>,
    pub cols: u32,
    pub win: u32,
    pub step: u32,
}

fn render_ssim(actual: &RgbaImage, map: &SsimMap, mask: &[bool]) -> RgbaImage {
    let (w, h) = actual.dimensions();
    let mut worst = vec![1.0f64; (w * h) as usize];
    for (idx, s) in map.scores.iter().enumerate() {
        let cx = (idx as u32 % map.cols) * map.step;
        let cy = (idx as u32 / map.cols) * map.step;
        for y in cy..(cy + map.win).min(h) {
            for x in cx..(cx + map.win).min(w) {
                let i = (y * w + x) as usize;
                worst[i] = worst[i].min(*s);
            }
        }
    }
    let mut out = RgbaImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) as usize;
            let g = faded_gray(actual, x, y);
            let bad = ((1.0 - worst[i]).clamp(0.0, 1.0) * 4.0).min(1.0);
            let p = if mask[i] {
                Rgba([g / 2, g / 2, 200, 255])
            } else if bad > 0.02 {
                let r = (g as f64 * (1.0 - bad) + 255.0 * bad) as u8;
                let o = (g as f64 * (1.0 - bad)) as u8;
                Rgba([r, o, o, 255])
            } else {
                Rgba([g, g, g, 255])
            };
            out.put_pixel(x, y, p);
        }
    }
    out
}

/// Side by side: expected | actual | diff, for reports.
pub fn side_by_side(expected: &RgbaImage, actual: &RgbaImage, diff: &RgbaImage) -> RgbaImage {
    let gap = 4;
    let h = expected.height().max(actual.height()).max(diff.height());
    let w = expected.width() + actual.width() + diff.width() + gap * 2;
    let mut out = RgbaImage::from_pixel(w, h, Rgba([40, 40, 40, 255]));
    image::imageops::overlay(&mut out, expected, 0, 0);
    image::imageops::overlay(&mut out, actual, (expected.width() + gap) as i64, 0);
    image::imageops::overlay(&mut out, diff, (expected.width() + actual.width() + gap * 2) as i64, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba(c))
    }

    fn th() -> Threshold {
        Threshold::default()
    }

    #[test]
    fn identical_images_pass() {
        let a = solid(20, 10, [10, 20, 30, 255]);
        let m = mask_bitmap(20, 10, &[], None);
        let o = compare(&a, &a.clone(), &m, Algorithm::Pixel, &th()).unwrap();
        assert!(o.passed);
        assert_eq!(o.metrics.diff_pixels, 0);
        assert_eq!(o.metrics.compared_pixels, 200);
        assert_eq!(o.metrics.diff_bbox, None);
    }

    #[test]
    fn detects_changed_block_and_cluster() {
        let a = solid(100, 100, [255, 255, 255, 255]);
        let mut b = a.clone();
        for y in 10..20 {
            for x in 30..35 {
                b.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let m = mask_bitmap(100, 100, &[], None);
        let o = compare(&a, &b, &m, Algorithm::Pixel, &th()).unwrap();
        assert!(!o.passed);
        assert_eq!(o.metrics.diff_pixels, 50);
        assert_eq!(o.metrics.largest_cluster, 50);
        assert_eq!(o.metrics.diff_bbox, Some(Rect { x: 30, y: 10, w: 5, h: 10 }));
        assert_eq!(*o.diff_image.get_pixel(31, 11), Rgba([255, 0, 0, 255]));
    }

    #[test]
    fn tolerance_ignores_tiny_color_shift() {
        let a = solid(10, 10, [100, 100, 100, 255]);
        let b = solid(10, 10, [102, 101, 100, 255]);
        let m = mask_bitmap(10, 10, &[], None);
        assert!(compare(&a, &b, &m, Algorithm::Pixel, &th()).unwrap().passed);
        let strict = Threshold { pixel_tolerance: Some(0.0), max_diff_ratio: Some(0.0), ..Default::default() };
        assert!(!compare(&a, &b, &m, Algorithm::Pixel, &strict).unwrap().passed);
    }

    #[test]
    fn masks_exclude_pixels() {
        let a = solid(50, 50, [255, 255, 255, 255]);
        let mut b = a.clone();
        for y in 0..10 {
            for x in 0..10 {
                b.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let m = mask_bitmap(50, 50, &[Rect { x: 0, y: 0, w: 10, h: 10 }], None);
        let o = compare(&a, &b, &m, Algorithm::Pixel, &th()).unwrap();
        assert!(o.passed, "{:?}", o.reasons);
        assert_eq!(o.metrics.compared_pixels, 2500 - 100);
    }

    #[test]
    fn mask_respects_region_offset() {
        let m = mask_bitmap(10, 10, &[Rect { x: 15, y: 15, w: 2, h: 2 }], Some(Rect { x: 10, y: 10, w: 10, h: 10 }));
        assert!(m[5 * 10 + 5]);
        assert_eq!(m.iter().filter(|b| **b).count(), 4);
        // Mask fully outside the region is ignored, not a panic.
        let m = mask_bitmap(10, 10, &[Rect { x: 0, y: 0, w: 3, h: 3 }], Some(Rect { x: 10, y: 10, w: 10, h: 10 }));
        assert_eq!(m.iter().filter(|b| **b).count(), 0);
    }

    #[test]
    fn size_mismatch_is_error() {
        let a = solid(10, 10, [0, 0, 0, 255]);
        let b = solid(11, 10, [0, 0, 0, 255]);
        let m = mask_bitmap(10, 10, &[], None);
        assert!(matches!(compare(&a, &b, &m, Algorithm::Pixel, &th()), Err(CompareError::SizeMismatch(..))));
    }

    #[test]
    fn crop_checks_bounds() {
        let a = solid(10, 10, [0, 0, 0, 255]);
        assert_eq!(crop(&a, Some(Rect { x: 2, y: 2, w: 5, h: 5 })).unwrap().dimensions(), (5, 5));
        assert!(crop(&a, Some(Rect { x: 8, y: 0, w: 5, h: 5 })).is_err());
    }

    /// A diagonal edge drawn with and without a 1px anti-aliasing shift.
    #[test]
    fn antialiasing_is_detected() {
        let mut a = solid(30, 30, [255, 255, 255, 255]);
        let mut b = a.clone();
        for y in 0..30u32 {
            for x in 0..30u32 {
                if x < y {
                    a.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                    b.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                } else if x == y {
                    a.put_pixel(x, y, Rgba([128, 128, 128, 255]));
                    b.put_pixel(x, y, Rgba([90, 90, 90, 255]));
                }
            }
        }
        let m = mask_bitmap(30, 30, &[], None);
        let strict = Threshold { max_diff_ratio: Some(0.0), ..Default::default() };
        let o = compare(&a, &b, &m, Algorithm::Pixel, &strict).unwrap();
        assert!(o.metrics.antialiased_pixels > 0);
        assert!(o.passed, "{:?} {:?}", o.reasons, o.metrics);
        let no_aa = Threshold { ignore_antialiasing: Some(false), ..strict };
        assert!(!compare(&a, &b, &m, Algorithm::Pixel, &no_aa).unwrap().passed);
    }

    #[test]
    fn ssim_scores() {
        let mut a = RgbaImage::new(64, 64);
        for (x, y, p) in a.enumerate_pixels_mut() {
            let v = ((x * 4 + y * 2) % 256) as u8;
            *p = Rgba([v, v, v, 255]);
        }
        let m = mask_bitmap(64, 64, &[], None);
        let (s, _) = ssim(&a, &a, &m);
        assert!((s - 1.0).abs() < 1e-9);
        let mut b = a.clone();
        for y in 20..40 {
            for x in 20..40 {
                b.put_pixel(x, y, Rgba([255, 0, 0, 255]));
            }
        }
        let o = compare(&a, &b, &m, Algorithm::Ssim, &Threshold::default()).unwrap();
        assert!(o.metrics.ssim.unwrap() < 0.98);
        assert!(!o.passed);
        // Masking the changed area restores a perfect score.
        let m2 = mask_bitmap(64, 64, &[Rect { x: 20, y: 20, w: 20, h: 20 }], None);
        let o = compare(&a, &b, &m2, Algorithm::Ssim, &Threshold::default()).unwrap();
        assert!((o.metrics.ssim.unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn quick_diff_ratio_works() {
        let a = solid(10, 10, [0, 0, 0, 255]);
        let mut b = a.clone();
        b.put_pixel(0, 0, Rgba([255, 255, 255, 255]));
        let m = mask_bitmap(10, 10, &[], None);
        assert!((quick_diff_ratio(&a, &b, &m, 0.1) - 0.01).abs() < 1e-9);
        let m = mask_bitmap(10, 10, &[Rect { x: 0, y: 0, w: 1, h: 1 }], None);
        assert_eq!(quick_diff_ratio(&a, &b, &m, 0.1), 0.0);
    }
}
