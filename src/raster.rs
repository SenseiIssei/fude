//! CPU side rasterising: flood fill and selection shapes.

use crate::canvas::IRect;

/// Flood fill on premultiplied RGBA. Returns the covered rectangle and a 0..1 coverage
/// mask for it, already grown by `expand` pixels so fills tuck under anti aliased lines.
pub fn flood_fill(
    rgba: &[u8],
    w: u32,
    h: u32,
    x: i32,
    y: i32,
    tolerance: u8,
    expand: i32,
    sel: Option<&[u8]>,
) -> Option<(IRect, Vec<f32>)> {
    let (w, h) = (w as i32, h as i32);
    if x < 0 || y < 0 || x >= w || y >= h {
        return None;
    }
    let idx = |x: i32, y: i32| (y * w + x) as usize;
    let seed = &rgba[idx(x, y) * 4..idx(x, y) * 4 + 4];
    let seed = [seed[0] as i32, seed[1] as i32, seed[2] as i32, seed[3] as i32];
    let tol = tolerance as i32;
    let matches = |i: usize| -> bool {
        let p = &rgba[i * 4..i * 4 + 4];
        (p[0] as i32 - seed[0]).abs() <= tol
            && (p[1] as i32 - seed[1]).abs() <= tol
            && (p[2] as i32 - seed[2]).abs() <= tol
            && (p[3] as i32 - seed[3]).abs() <= tol
    };
    let mut filled = vec![0u8; (w * h) as usize];
    let mut stack = vec![(x, y)];
    let mut b = IRect::EMPTY;
    while let Some((sx, sy)) = stack.pop() {
        if filled[idx(sx, sy)] != 0 || !matches(idx(sx, sy)) {
            continue;
        }
        let mut l = sx;
        while l > 0 && filled[idx(l - 1, sy)] == 0 && matches(idx(l - 1, sy)) {
            l -= 1;
        }
        let mut r = sx;
        while r + 1 < w && filled[idx(r + 1, sy)] == 0 && matches(idx(r + 1, sy)) {
            r += 1;
        }
        for i in l..=r {
            filled[idx(i, sy)] = 1;
        }
        b = b.union(&IRect::new(l, sy, r + 1, sy + 1));
        for ny in [sy - 1, sy + 1] {
            if ny < 0 || ny >= h {
                continue;
            }
            let mut i = l;
            while i <= r {
                if filled[idx(i, ny)] == 0 && matches(idx(i, ny)) {
                    stack.push((i, ny));
                    while i <= r && filled[idx(i, ny)] == 0 && matches(idx(i, ny)) {
                        i += 1;
                    }
                }
                i += 1;
            }
        }
    }
    if b.is_empty() {
        return None;
    }
    let e = expand.max(0);
    let r = IRect::new(b.x0 - e, b.y0 - e, b.x1 + e, b.y1 + e).intersect(&IRect::new(0, 0, w, h));
    let (rw, rh) = (r.w() as usize, r.h() as usize);
    let mut cov = vec![0f32; rw * rh];
    for yy in 0..rh {
        for xx in 0..rw {
            if filled[idx(r.x0 + xx as i32, r.y0 + yy as i32)] != 0 {
                cov[yy * rw + xx] = 1.0;
            }
        }
    }
    if e > 0 {
        // Separable square dilation.
        let mut tmp = cov.clone();
        for yy in 0..rh {
            let row = &cov[yy * rw..(yy + 1) * rw];
            for xx in 0..rw {
                let a = xx.saturating_sub(e as usize);
                let z = (xx + e as usize).min(rw - 1);
                tmp[yy * rw + xx] = row[a..=z].iter().cloned().fold(0.0, f32::max);
            }
        }
        for xx in 0..rw {
            for yy in 0..rh {
                let a = yy.saturating_sub(e as usize);
                let z = (yy + e as usize).min(rh - 1);
                let mut m = 0f32;
                for k in a..=z {
                    m = m.max(tmp[k * rw + xx]);
                }
                cov[yy * rw + xx] = m;
            }
        }
    }
    if let Some(s) = sel {
        for yy in 0..rh {
            for xx in 0..rw {
                cov[yy * rw + xx] *= s[idx(r.x0 + xx as i32, r.y0 + yy as i32)] as f32 / 255.0;
            }
        }
    }
    Some((r, cov))
}

/// Even-odd polygon fill with 4x vertical and exact horizontal coverage.
pub fn polygon_mask(w: u32, h: u32, poly: &[[f32; 2]]) -> Vec<u8> {
    let (wi, hi) = (w as usize, h as usize);
    let mut acc = vec![0u16; wi * hi];
    if poly.len() < 3 {
        return vec![0; wi * hi];
    }
    let ymin = poly.iter().map(|p| p[1]).fold(f32::MAX, f32::min).floor().max(0.0) as usize;
    let ymax = (poly.iter().map(|p| p[1]).fold(f32::MIN, f32::max).ceil() as usize).min(hi);
    let mut xs: Vec<f32> = Vec::with_capacity(16);
    const SUB: usize = 4;
    for y in ymin..ymax {
        for k in 0..SUB {
            let sy = y as f32 + (k as f32 + 0.5) / SUB as f32;
            xs.clear();
            for i in 0..poly.len() {
                let a = poly[i];
                let b = poly[(i + 1) % poly.len()];
                if (a[1] <= sy) != (b[1] <= sy) {
                    let t = (sy - a[1]) / (b[1] - a[1]);
                    xs.push(a[0] + (b[0] - a[0]) * t);
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in xs.chunks_exact(2) {
                let xa = pair[0].clamp(0.0, w as f32);
                let xb = pair[1].clamp(0.0, w as f32);
                if xb <= xa {
                    continue;
                }
                let ia = xa.floor() as usize;
                let ib = xb.floor() as usize;
                let row = &mut acc[y * wi..(y + 1) * wi];
                if ia == ib {
                    if ia < wi {
                        row[ia] += ((xb - xa) * 64.0) as u16;
                    }
                    continue;
                }
                if ia < wi {
                    row[ia] += (((ia + 1) as f32 - xa) * 64.0) as u16;
                }
                for v in row.iter_mut().take(ib.min(wi)).skip(ia + 1) {
                    *v += 64;
                }
                if ib < wi {
                    row[ib] += ((xb - ib as f32) * 64.0) as u16;
                }
            }
        }
    }
    acc.into_iter().map(|v| v.min(255) as u8).collect()
}

pub fn ellipse_poly(a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
    let cx = (a[0] + b[0]) * 0.5;
    let cy = (a[1] + b[1]) * 0.5;
    let rx = (b[0] - a[0]).abs() * 0.5;
    let ry = (b[1] - a[1]).abs() * 0.5;
    let n = ((rx + ry) * 0.5).clamp(32.0, 360.0) as usize;
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * std::f32::consts::TAU;
            [cx + rx * t.cos(), cy + ry * t.sin()]
        })
        .collect()
}

pub fn rect_poly(a: [f32; 2], b: [f32; 2]) -> Vec<[f32; 2]> {
    let (x0, x1) = (a[0].min(b[0]).round(), a[0].max(b[0]).round());
    let (y0, y1) = (a[1].min(b[1]).round(), a[1].max(b[1]).round());
    vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SelMode {
    Replace,
    Add,
    Subtract,
    Intersect,
}

pub fn combine(base: Option<&[u8]>, new: Vec<u8>, mode: SelMode) -> Vec<u8> {
    match (mode, base) {
        (SelMode::Replace, _) | (_, None) => {
            if mode == SelMode::Subtract || mode == SelMode::Intersect {
                if base.is_none() {
                    return if mode == SelMode::Intersect { new } else { vec![0; new.len()] };
                }
            }
            new
        }
        (SelMode::Add, Some(b)) => b.iter().zip(new).map(|(a, n)| (*a).max(n)).collect(),
        (SelMode::Subtract, Some(b)) => b.iter().zip(new).map(|(a, n)| ((*a as u16 * (255 - n as u16)) / 255) as u8).collect(),
        (SelMode::Intersect, Some(b)) => b.iter().zip(new).map(|(a, n)| (*a).min(n)).collect(),
    }
}
