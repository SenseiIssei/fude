//! What the selection commands compute: smooth, border, growing by colour, moving and
//! resampling a mask. Plain functions over one byte per pixel, no document needed.

use crate::raster;

/// Rounds off corners and drops specks smaller than about `r` pixels. The edge stays as
/// crisp as it was: the blurred mask is steepened around its middle.
pub fn smooth(mask: &[u8], w: u32, h: u32, r: f32) -> Vec<u8> {
    let mut m = raster::feather_mask(mask, w, h, r);
    // The slope of the blurred edge is about 1 / (2.5 r) a pixel; this makes it one pixel.
    let k = (2.5 * r).max(1.0);
    for v in &mut m {
        *v = (((*v as f32 / 255.0 - 0.5) * k + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    m
}

/// A band `width` pixels wide, half inside and half outside the edge. The edge of the
/// picture is no edge of the selection.
pub fn border(mask: &[u8], w: u32, h: u32, width: f32) -> Vec<u8> {
    let half = (width * 0.5).max(0.5);
    let out = raster::distance2(|i| mask[i] >= 128, w as usize, h as usize);
    let inn = raster::distance2(|i| mask[i] < 128, w as usize, h as usize);
    // Distances run from pixel centre to pixel centre, the edge lies half way between.
    out.iter().zip(&inn).map(|(&o, &i)| ((half + 0.5 - (o.max(i).sqrt() - 0.5)).clamp(0.0, 1.0) * 255.0) as u8).collect()
}

/// Colours in steps of two levels a channel, with everything within a tolerance of a
/// colour that was put in.
struct Colours {
    set: Vec<bool>,
    /// Empty pixels count as a colour of their own.
    empty: bool,
}

const N: usize = 128;

fn slot(p: &[u8]) -> Option<usize> {
    let a = p[3] as u32;
    if a < 8 {
        return None;
    }
    let s = |v: u8| (((v as u32 * 255 + a / 2) / a).min(255) >> 1) as usize;
    Some((s(p[0]) * N + s(p[1])) * N + s(p[2]))
}

impl Colours {
    fn new() -> Self {
        Self { set: vec![false; N * N * N], empty: false }
    }

    fn add(&mut self, p: &[u8]) {
        match slot(p) {
            Some(i) => self.set[i] = true,
            None => self.empty = true,
        }
    }

    /// Everything within `t` levels in every channel joins.
    fn widen(&mut self, t: u8) {
        let r = t as usize / 2;
        if r == 0 {
            return;
        }
        let mut line = [false; N];
        for step in [1, N, N * N] {
            for start in (0..N * N * N).filter(|i| i / step % N == 0) {
                let mut last = None;
                for k in 0..N {
                    if self.set[start + k * step] {
                        last = Some(k);
                    }
                    line[k] = last.is_some_and(|l| k - l <= r);
                }
                let mut next = None;
                for k in (0..N).rev() {
                    if self.set[start + k * step] {
                        next = Some(k);
                    }
                    line[k] |= next.is_some_and(|n| n - k <= r);
                }
                for (k, &v) in line.iter().enumerate() {
                    self.set[start + k * step] = v;
                }
            }
        }
    }

    fn has(&self, p: &[u8]) -> bool {
        slot(p).map_or(self.empty, |i| self.set[i])
    }
}

/// Adds every pixel whose colour is within `tolerance` of a selected one: anywhere in the
/// picture, or only where it touches the selection. Pixels are premultiplied.
pub fn by_colour(mask: &[u8], rgba: &[u8], w: u32, tolerance: u8, touching: bool) -> Vec<u8> {
    let mut c = Colours::new();
    for (m, p) in mask.iter().zip(rgba.chunks_exact(4)) {
        if *m >= 128 {
            c.add(p);
        }
    }
    c.widen(tolerance);
    let mut out = mask.to_vec();
    if !touching {
        for (o, p) in out.iter_mut().zip(rgba.chunks_exact(4)) {
            if c.has(p) {
                *o = 255;
            }
        }
        return out;
    }
    let (w, n) = (w as usize, mask.len());
    let mut open: Vec<u32> = (0..n as u32).filter(|&i| mask[i as usize] >= 128).collect();
    while let Some(i) = open.pop() {
        let i = i as usize;
        let x = i % w;
        for j in [(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1), i.checked_sub(w), (i + w < n).then_some(i + w)].into_iter().flatten() {
            if out[j] < 128 && c.has(&rgba[j * 4..j * 4 + 4]) {
                out[j] = 255;
                open.push(j as u32);
            }
        }
    }
    out
}

/// The mask moved by whole pixels; what leaves the picture is gone.
pub fn shifted(mask: &[u8], w: u32, h: u32, by: [i32; 2]) -> Vec<u8> {
    let (w, h) = (w as i32, h as i32);
    let mut out = vec![0u8; mask.len()];
    let (x0, x1) = (by[0].clamp(0, w), (w + by[0]).clamp(0, w));
    if x0 >= x1 {
        return out;
    }
    for y in by[1].clamp(0, h)..(h + by[1]).clamp(0, h) {
        let from = ((y - by[1]) * w + x0 - by[0]) as usize;
        let to = (y * w + x0) as usize;
        let n = (x1 - x0) as usize;
        out[to..to + n].copy_from_slice(&mask[from..from + n]);
    }
    out
}

/// Bilinear value at a point (pixel centres at .5), 0 outside.
pub fn at(mask: &[u8], w: i32, h: i32, p: [f32; 2]) -> f32 {
    let (x, y) = (p[0] - 0.5, p[1] - 0.5);
    if !(x > -1.0 && y > -1.0 && x < w as f32 && y < h as f32) {
        return 0.0;
    }
    let (x0, y0) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let g = |x: i32, y: i32| if x < 0 || y < 0 || x >= w || y >= h { 0.0 } else { mask[(y * w + x) as usize] as f32 };
    let a = g(x0, y0) + (g(x0 + 1, y0) - g(x0, y0)) * fx;
    let b = g(x0, y0 + 1) + (g(x0 + 1, y0 + 1) - g(x0, y0 + 1)) * fx;
    a + (b - a) * fy
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(w: i32, h: i32, r: [i32; 4]) -> Vec<u8> {
        (0..w * h).map(|i| if (r[0]..r[2]).contains(&(i % w)) && (r[1]..r[3]).contains(&(i / w)) { 255 } else { 0 }).collect()
    }

    #[test]
    fn smoothing_rounds_corners_and_drops_specks() {
        let mut m = square(64, 64, [16, 16, 48, 48]);
        m[5 * 64 + 5] = 255;
        let s = smooth(&m, 64, 64, 4.0);
        assert_eq!(s[5 * 64 + 5], 0, "a speck goes");
        assert!(s[16 * 64 + 16] < 128, "the corner is cut");
        assert_eq!(s[32 * 64 + 32], 255);
        // A straight edge stays where it was, and crisp.
        assert!(s[32 * 64 + 18] > 220 && s[32 * 64 + 13] < 35, "{} {}", s[32 * 64 + 18], s[32 * 64 + 13]);
    }

    #[test]
    fn the_border_is_a_band_over_the_edge() {
        let m = square(40, 40, [10, 10, 30, 30]);
        let b = border(&m, 40, 40, 4.0);
        let row = &b[20 * 40..21 * 40];
        let on: Vec<usize> = (0..20).filter(|&x| row[x] > 127).collect();
        assert_eq!(on, [8, 9, 10, 11]);
        assert_eq!(b[20 * 40 + 20], 0);
        // Everything selected has no edge.
        assert!(border(&vec![255; 400], 20, 20, 4.0).iter().all(|&v| v == 0));
    }

    #[test]
    fn colours_join_near_or_everywhere() {
        // Grey 100, 104, 100 | 200 | 100: the last one does not touch.
        let px: Vec<u8> = [100u8, 104, 100, 200, 100, 120].iter().flat_map(|&v| [v, v, v, 255]).collect();
        let m = [255, 0, 0, 0, 0, 0];
        assert_eq!(by_colour(&m, &px, 6, 8, true), [255, 255, 255, 0, 0, 0]);
        assert_eq!(by_colour(&m, &px, 6, 8, false), [255, 255, 255, 0, 255, 0]);
        assert_eq!(by_colour(&m, &px, 6, 24, false), [255, 255, 255, 0, 255, 255]);
        // Empty pixels only match empty ones.
        let px = [0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 0];
        assert_eq!(by_colour(&[255, 0, 0], &px, 3, 255, false), [255, 0, 255]);
    }

    #[test]
    fn a_moved_mask_loses_what_leaves_the_picture() {
        let m = square(8, 8, [2, 2, 5, 5]);
        assert_eq!(shifted(&m, 8, 8, [1, 2]), square(8, 8, [3, 4, 6, 7]));
        assert_eq!(shifted(&m, 8, 8, [-3, 0]), square(8, 8, [0, 2, 2, 5]));
        assert!(shifted(&m, 8, 8, [20, 0]).iter().all(|&v| v == 0));
        assert_eq!(at(&m, 8, 8, [3.5, 3.5]), 255.0);
        assert_eq!(at(&m, 8, 8, [2.0, 3.5]), 127.5);
    }
}
