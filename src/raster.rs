//! CPU side rasterising: flood fill and selection shapes.

use crate::canvas::IRect;

/// Scanline fill of the pixels `ok` accepts, connected to (x, y). Marks them with 1 in
/// `filled` and returns their bounds.
fn scan_fill(filled: &mut [u8], w: i32, h: i32, x: i32, y: i32, ok: impl Fn(usize) -> bool) -> IRect {
    let idx = |x: i32, y: i32| (y * w + x) as usize;
    let mut stack = vec![(x, y)];
    let mut b = IRect::EMPTY;
    while let Some((sx, sy)) = stack.pop() {
        if filled[idx(sx, sy)] != 0 || !ok(idx(sx, sy)) {
            continue;
        }
        let mut l = sx;
        while l > 0 && filled[idx(l - 1, sy)] == 0 && ok(idx(l - 1, sy)) {
            l -= 1;
        }
        let mut r = sx;
        while r + 1 < w && filled[idx(r + 1, sy)] == 0 && ok(idx(r + 1, sy)) {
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
                if filled[idx(i, ny)] == 0 && ok(idx(i, ny)) {
                    stack.push((i, ny));
                    while i <= r && filled[idx(i, ny)] == 0 && ok(idx(i, ny)) {
                        i += 1;
                    }
                }
                i += 1;
            }
        }
    }
    b
}

/// Chamfer (3-4) distance from every pixel to the nearest pixel `open` rejects, in
/// thirds of a pixel. Pixels outside the picture count as open, so the border is no line.
fn line_distance(open: &[u8], w: usize, h: usize) -> Vec<u16> {
    let mut d: Vec<u16> = open.iter().map(|&o| if o != 0 { u16::MAX } else { 0 }).collect();
    let at = |d: &[u16], i: usize, add: u16| d[i].saturating_add(add);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            let mut v = d[i];
            if x > 0 {
                v = v.min(at(&d, i - 1, 3));
            }
            if y > 0 {
                v = v.min(at(&d, i - w, 3));
                if x > 0 {
                    v = v.min(at(&d, i - w - 1, 4));
                }
                if x + 1 < w {
                    v = v.min(at(&d, i - w + 1, 4));
                }
            }
            d[i] = v;
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            let mut v = d[i];
            if x + 1 < w {
                v = v.min(at(&d, i + 1, 3));
            }
            if y + 1 < h {
                v = v.min(at(&d, i + w, 3));
                if x + 1 < w {
                    v = v.min(at(&d, i + w + 1, 4));
                }
                if x > 0 {
                    v = v.min(at(&d, i + w - 1, 4));
                }
            }
            d[i] = v;
        }
    }
    d
}

/// The area a fill from (x, y) covers when openings in the lines up to `gap` pixels wide
/// count as closed. The fill first spreads only where a disc of the gap's size fits
/// between the lines, so it cannot squeeze through an opening, then grows back toward the
/// lines by the gap's radius, never into another area's middle.
fn gap_region(open: &[u8], w: i32, h: i32, x: i32, y: i32, gap: u32, filled: &mut [u8]) -> IRect {
    let (wu, hu) = (w as usize, h as usize);
    let g = gap as f32 * 0.5;
    let dist = line_distance(open, wu, hu);
    let lim = (g * 3.0).round() as u16;
    let core = |i: usize| dist[i] > lim;
    let reach = g.ceil() as i32 + 2;
    let idx = |x: i32, y: i32| (y * w + x) as usize;
    // A seed close to a line moves to the nearest pixel with room around it that it can
    // reach without crossing a line.
    let mut seed = None;
    {
        let r = 2 * reach;
        let side = (2 * r + 1) as usize;
        let mut seen = vec![false; side * side];
        let mut queue = std::collections::VecDeque::from([(x, y)]);
        seen[(r as usize) * side + r as usize] = true;
        while let Some((px, py)) = queue.pop_front() {
            if core(idx(px, py)) {
                seed = Some((px, py));
                break;
            }
            for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                let (nx, ny) = (px + dx, py + dy);
                let (lx, ly) = (nx - x + r, ny - y + r);
                if nx < 0 || ny < 0 || nx >= w || ny >= h || lx < 0 || ly < 0 || lx > 2 * r || ly > 2 * r {
                    continue;
                }
                let k = ly as usize * side + lx as usize;
                if !seen[k] && open[idx(nx, ny)] != 0 {
                    seen[k] = true;
                    queue.push_back((nx, ny));
                }
            }
        }
    }
    let Some((sx, sy)) = seed else {
        // Narrower than the gap everywhere: an ordinary fill.
        return scan_fill(filled, w, h, x, y, |i| open[i] != 0);
    };
    let mut b = scan_fill(filled, w, h, sx, sy, core);
    // Grow back over the band next to the lines, one ring per step.
    let mut ring: Vec<u32> = Vec::new();
    for yy in b.y0..b.y1 {
        for xx in b.x0..b.x1 {
            let i = idx(xx, yy);
            if filled[i] == 0 {
                continue;
            }
            let edge = [(-1, 0), (1, 0), (0, -1), (0, 1)].iter().any(|&(dx, dy)| {
                let (nx, ny) = (xx + dx, yy + dy);
                nx >= 0 && ny >= 0 && nx < w && ny < h && filled[idx(nx, ny)] == 0
            });
            if edge {
                ring.push(i as u32);
            }
        }
    }
    let mut next = Vec::new();
    for _ in 0..reach {
        for &i in &ring {
            let (px, py) = ((i as i32) % w, (i as i32) / w);
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (nx, ny) = (px + dx, py + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let j = idx(nx, ny);
                    if filled[j] == 0 && open[j] != 0 && !core(j) {
                        filled[j] = 1;
                        b = b.union(&IRect::new(nx, ny, nx + 1, ny + 1));
                        next.push(j as u32);
                    }
                }
            }
        }
        if next.is_empty() {
            break;
        }
        std::mem::swap(&mut ring, &mut next);
        next.clear();
    }
    b
}

/// Flood fill on premultiplied RGBA. Returns the covered rectangle and a 0..1 coverage
/// mask for it, already grown by `expand` pixels so fills tuck under anti aliased lines.
/// `gap` > 0 closes openings in the lines up to that many pixels wide.
#[allow(clippy::too_many_arguments)]
pub fn flood_fill(
    rgba: &[u8],
    w: u32,
    h: u32,
    x: i32,
    y: i32,
    tolerance: u8,
    gap: u32,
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
    let b = if gap > 0 {
        let open: Vec<u8> = (0..(w * h) as usize).map(|i| matches(i) as u8).collect();
        gap_region(&open, w, h, x, y, gap, &mut filled)
    } else {
        scan_fill(&mut filled, w, h, x, y, matches)
    };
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

/// Magic wand: a 0..255 mask of the pixels close to the colour under (x, y), either the
/// connected area or every matching pixel of the picture.
pub fn wand_mask(rgba: &[u8], w: u32, h: u32, x: i32, y: i32, tolerance: u8, contiguous: bool) -> Option<Vec<u8>> {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return None;
    }
    let mut mask = vec![0u8; (w * h) as usize];
    if contiguous {
        let (r, cov) = flood_fill(rgba, w, h, x, y, tolerance, 0, 0, None)?;
        let rw = r.w() as usize;
        for (yy, row) in cov.chunks_exact(rw).enumerate() {
            let o = (r.y0 as usize + yy) * w as usize + r.x0 as usize;
            for (m, &c) in mask[o..o + rw].iter_mut().zip(row) {
                *m = (c * 255.0) as u8;
            }
        }
    } else {
        let i = (y as u32 * w + x as u32) as usize * 4;
        let seed = [rgba[i] as i32, rgba[i + 1] as i32, rgba[i + 2] as i32, rgba[i + 3] as i32];
        let tol = tolerance as i32;
        for (m, p) in mask.iter_mut().zip(rgba.chunks_exact(4)) {
            if (0..4).all(|c| (p[c] as i32 - seed[c]).abs() <= tol) {
                *m = 255;
            }
        }
    }
    Some(mask)
}

/// Outlines of a mask (at half coverage) along pixel edges, as closed loops with straight
/// runs merged, for drawing marching ants. Gives up (None) on extremely ragged masks.
pub fn mask_outline(mask: &[u8], w: u32, h: u32) -> Option<Vec<Vec<[f32; 2]>>> {
    let (wi, hi) = (w as i64, h as i64);
    let inside = |x: i64, y: i64| x >= 0 && y >= 0 && x < wi && y < hi && mask[(y * wi + x) as usize] >= 128;
    let vid = |x: i64, y: i64| (y * (wi + 1) + x) as u64;
    // Directed edges clockwise around inside pixels (y down): (start, end).
    let mut edges: Vec<(u64, u64)> = Vec::new();
    for y in 0..hi {
        for x in 0..wi {
            if !inside(x, y) {
                continue;
            }
            if !inside(x, y - 1) {
                edges.push((vid(x, y), vid(x + 1, y)));
            }
            if !inside(x + 1, y) {
                edges.push((vid(x + 1, y), vid(x + 1, y + 1)));
            }
            if !inside(x, y + 1) {
                edges.push((vid(x + 1, y + 1), vid(x, y + 1)));
            }
            if !inside(x - 1, y) {
                edges.push((vid(x, y + 1), vid(x, y)));
            }
        }
        if edges.len() > 4_000_000 {
            return None;
        }
    }
    edges.sort_unstable();
    let mut used = vec![false; edges.len()];
    let pos = |v: u64| [(v % (wi as u64 + 1)) as f32, (v / (wi as u64 + 1)) as f32];
    let mut loops = Vec::new();
    for start in 0..edges.len() {
        if used[start] {
            continue;
        }
        let mut pts: Vec<[f32; 2]> = Vec::new();
        let mut e = start;
        loop {
            used[e] = true;
            let (a, b) = edges[e];
            let p = pos(a);
            // Keep only corners: drop a point that continues the previous direction.
            if pts.len() >= 2 {
                let (q, r) = (pts[pts.len() - 2], pts[pts.len() - 1]);
                if (r[0] - q[0]) * (p[1] - r[1]) == (r[1] - q[1]) * (p[0] - r[0]) {
                    pts.pop();
                }
            }
            pts.push(p);
            // Next unused edge starting where this one ends.
            let first = edges.partition_point(|&(s, _)| s < b);
            let next = (first..edges.len()).take_while(|&k| edges[k].0 == b).find(|&k| !used[k]);
            match next {
                Some(k) => e = k,
                None => break,
            }
        }
        // The loop started mid-run: merge across the seam too.
        let straight = |q: [f32; 2], r: [f32; 2], p: [f32; 2]| (r[0] - q[0]) * (p[1] - r[1]) == (r[1] - q[1]) * (p[0] - r[0]);
        while pts.len() >= 3 && straight(pts[pts.len() - 2], pts[pts.len() - 1], pts[0]) {
            pts.pop();
        }
        while pts.len() >= 3 && straight(pts[pts.len() - 1], pts[0], pts[1]) {
            pts.remove(0);
        }
        if pts.len() >= 3 {
            loops.push(pts);
        }
    }
    Some(loops)
}

/// Squared Euclidean distance (in pixels) from every pixel to the nearest pixel where
/// `seed` is true, by Felzenszwalb and Huttenlocher's separable transform.
pub fn distance2(seed: impl Fn(usize) -> bool, w: usize, h: usize) -> Vec<f32> {
    const INF: f32 = 1e20;
    let mut d: Vec<f32> = (0..w * h).map(|i| if seed(i) { 0.0 } else { INF }).collect();
    let n = w.max(h);
    let (mut f, mut out, mut v, mut z) = (vec![0f32; n], vec![0f32; n], vec![0usize; n], vec![0f32; n + 1]);
    let mut pass = |get: &mut dyn FnMut(usize) -> f32, len: usize, f: &mut Vec<f32>, out: &mut Vec<f32>| {
        for (q, fq) in f.iter_mut().enumerate().take(len) {
            *fq = get(q);
        }
        let mut k = 0usize;
        v[0] = 0;
        z[0] = -INF;
        z[1] = INF;
        for q in 1..len {
            // Lower envelope of parabolas; z[0] = -INF ends the loop at k = 0.
            let mut s;
            loop {
                let p = v[k];
                s = ((f[q] + (q * q) as f32) - (f[p] + (p * p) as f32)) / (2.0 * (q as f32 - p as f32));
                if s <= z[k] {
                    k -= 1;
                } else {
                    break;
                }
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = INF;
        }
        k = 0;
        for q in 0..len {
            while z[k + 1] < q as f32 {
                k += 1;
            }
            let p = v[k];
            out[q] = (q as f32 - p as f32).powi(2) + f[p];
        }
    };
    for x in 0..w {
        pass(&mut |y| d[y * w + x], h, &mut f, &mut out);
        for y in 0..h {
            d[y * w + x] = out[y];
        }
    }
    for y in 0..h {
        pass(&mut |x| d[y * w + x], w, &mut f, &mut out);
        d[y * w..(y + 1) * w].copy_from_slice(&out[..w]);
    }
    d
}

/// Grows (r > 0) or shrinks (r < 0) a mask by `r` pixels with a round, anti-aliased edge.
pub fn grow_mask(mask: &[u8], w: u32, h: u32, r: f32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    if r >= 0.0 {
        let d = distance2(|i| mask[i] >= 128, w, h);
        // A pixel whose centre is within r of a selected centre is fully in.
        d.iter().zip(mask).map(|(&d, &m)| m.max(((r + 1.0 - d.sqrt()).clamp(0.0, 1.0) * 255.0) as u8)).collect()
    } else {
        // A pixel stays when every unselected centre is more than |r| away.
        let d = distance2(|i| mask[i] < 128, w, h);
        d.iter().zip(mask).map(|(&d, &m)| m.min(((d.sqrt() + r).clamp(0.0, 1.0) * 255.0) as u8)).collect()
    }
}

/// Soft edge: three box blurs in each direction, close to a gaussian of radius `r`.
pub fn feather_mask(mask: &[u8], w: u32, h: u32, r: f32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let b = ((r / 3.0f32.sqrt()).round() as usize).max(1);
    let mut a: Vec<u32> = mask.iter().map(|&m| m as u32).collect();
    let mut line = vec![0u32; w.max(h)];
    let blur = |src: &mut [u32], line: &mut [u32], len: usize, stride: usize, start: usize| {
        for (i, l) in line.iter_mut().enumerate().take(len) {
            *l = src[start + i * stride];
        }
        let win = 2 * b + 1;
        let mut sum: u32 = (0..=b).map(|i| line[i.min(len - 1)]).sum::<u32>() + line[0] * b as u32;
        for i in 0..len {
            src[start + i * stride] = (sum + win as u32 / 2) / win as u32;
            let add = line[(i + b + 1).min(len - 1)];
            let sub = line[i.saturating_sub(b)];
            sum = sum + add - sub;
        }
    };
    for _ in 0..3 {
        for y in 0..h {
            blur(&mut a, &mut line, w, 1, y * w);
        }
        for x in 0..w {
            blur(&mut a, &mut line, h, w, x);
        }
    }
    a.into_iter().map(|v| v.min(255) as u8).collect()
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

/// A smooth curve through control points (0..1 both ways), sampled at 256 inputs.
/// Monotone cubic (Fritsch-Carlson), so it never overshoots between points.
pub fn curve_table(pts: &[[f32; 2]]) -> [f32; 256] {
    let mut p: Vec<[f32; 2]> = pts.to_vec();
    p.sort_by(|a, b| a[0].total_cmp(&b[0]));
    p.dedup_by(|a, b| (a[0] - b[0]).abs() < 1e-4);
    let mut out = [0.0f32; 256];
    if p.len() < 2 {
        for (i, o) in out.iter_mut().enumerate() {
            *o = i as f32 / 255.0;
        }
        return out;
    }
    let n = p.len();
    let d: Vec<f32> = (0..n - 1).map(|i| (p[i + 1][1] - p[i][1]) / (p[i + 1][0] - p[i][0])).collect();
    let mut m = vec![0.0f32; n];
    m[0] = d[0];
    m[n - 1] = d[n - 2];
    for i in 1..n - 1 {
        m[i] = if d[i - 1] * d[i] <= 0.0 { 0.0 } else { (d[i - 1] + d[i]) * 0.5 };
    }
    for i in 0..n - 1 {
        if d[i] == 0.0 {
            m[i] = 0.0;
            m[i + 1] = 0.0;
        } else {
            let (a, b) = (m[i] / d[i], m[i + 1] / d[i]);
            let s = a * a + b * b;
            if s > 9.0 {
                let t = 3.0 / s.sqrt();
                m[i] = t * a * d[i];
                m[i + 1] = t * b * d[i];
            }
        }
    }
    for (k, o) in out.iter_mut().enumerate() {
        let x = k as f32 / 255.0;
        let y = if x <= p[0][0] {
            p[0][1]
        } else if x >= p[n - 1][0] {
            p[n - 1][1]
        } else {
            let i = p.windows(2).position(|w| x <= w[1][0]).unwrap_or(n - 2);
            let h = p[i + 1][0] - p[i][0];
            let t = (x - p[i][0]) / h;
            let (t2, t3) = (t * t, t * t * t);
            (2.0 * t3 - 3.0 * t2 + 1.0) * p[i][1] + (t3 - 2.0 * t2 + t) * h * m[i] + (-2.0 * t3 + 3.0 * t2) * p[i + 1][1] + (t3 - t2) * h * m[i + 1]
        };
        *o = y.clamp(0.0, 1.0);
    }
    out
}

/// Levels: input black and white point, gamma, output black and white (0..255, gamma 0.1..10).
pub fn levels_table(v: [f32; 5]) -> [f32; 256] {
    let [lo, hi, gamma, olo, ohi] = v;
    let mut out = [0.0f32; 256];
    for (k, o) in out.iter_mut().enumerate() {
        let t = ((k as f32 - lo) / (hi - lo).max(1.0)).clamp(0.0, 1.0);
        let t = t.powf(1.0 / gamma.max(0.01));
        *o = ((olo + t * (ohi - olo)) / 255.0).clamp(0.0, 1.0);
    }
    out
}

/// Packs per channel tables (master applied after each channel) into 256 RGBA texels.
/// `fine`: for more than 8 bit, reads the master table between its entries.
pub fn pack_lut(master: &[f32; 256], chans: [&[f32; 256]; 3], fine: bool) -> Vec<f32> {
    let mut out = vec![1.0; 256 * 4];
    for i in 0..256 {
        for c in 0..3 {
            let v = chans[c][i] * 255.0;
            out[i * 4 + c] = if fine {
                let j = (v.max(0.0) as usize).min(254);
                master[j] + (master[j + 1] - master[j]) * (v - j as f32).clamp(0.0, 1.0)
            } else {
                master[(v.round() as usize).min(255)]
            };
        }
    }
    out
}

/// Bilinear resize of a one byte per pixel image (layer masks).
pub fn resample_gray(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut out = vec![0u8; dw * dh];
    if sw == 0 || sh == 0 {
        return out;
    }
    let (kx, ky) = (sw as f32 / dw as f32, sh as f32 / dh as f32);
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * ky - 0.5).clamp(0.0, (sh - 1) as f32);
        let (y0, ty) = (fy as usize, fy.fract());
        let y1 = (y0 + 1).min(sh - 1);
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * kx - 0.5).clamp(0.0, (sw - 1) as f32);
            let (x0, tx) = (fx as usize, fx.fract());
            let x1 = (x0 + 1).min(sw - 1);
            let g = |xx: usize, yy: usize| src[yy * sw + xx] as f32;
            let a = g(x0, y0) + (g(x1, y0) - g(x0, y0)) * tx;
            let b = g(x0, y1) + (g(x1, y1) - g(x0, y1)) * tx;
            out[y * dw + x] = (a + (b - a) * ty).round() as u8;
        }
    }
    out
}

/// Gradient map table: brightness 0..255 to a colour between the stops.
pub fn gradient_table(stops: &[(f32, [f32; 3])], reverse: bool) -> Vec<f32> {
    let mut out = vec![1.0; 256 * 4];
    for i in 0..256 {
        let mut t = i as f32 / 255.0;
        if reverse {
            t = 1.0 - t;
        }
        let c = match stops.iter().position(|s| s.0 >= t) {
            None => stops.last().map_or([t; 3], |s| s.1),
            Some(0) => stops[0].1,
            Some(k) => {
                let (a, b) = (stops[k - 1], stops[k]);
                let f = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
                [a.1[0] + (b.1[0] - a.1[0]) * f, a.1[1] + (b.1[1] - a.1[1]) * f, a.1[2] + (b.1[2] - a.1[2]) * f]
            }
        };
        for k in 0..3 {
            out[i * 4 + k] = c[k].clamp(0.0, 1.0);
        }
    }
    out
}

/// Luminance histogram of premultiplied RGBA, ignoring empty pixels.
pub fn histogram(rgba: &[u8]) -> Vec<u32> {
    let mut h = vec![0u32; 256];
    for p in rgba.chunks_exact(4) {
        let a = p[3] as u32;
        if a == 0 {
            continue;
        }
        let y = (p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8;
        h[((y * 255 + a / 2) / a).min(255) as usize] += 1;
    }
    h
}
#[cfg(test)]
mod tests {
    use super::*;

    /// White picture with a black square outline from (20, 20) to (80, 80), 2 px thick,
    /// and an opening of `gap` px in its right side.
    fn outline(gap: i32) -> (Vec<u8>, u32, u32) {
        let (w, h) = (100u32, 100u32);
        let mut px = vec![255u8; (w * h * 4) as usize];
        let mut line = |x: i32, y: i32| {
            let i = ((y as u32 * w + x as u32) * 4) as usize;
            px[i..i + 3].copy_from_slice(&[0, 0, 0]);
        };
        for t in 20..=80 {
            for k in 0..2 {
                line(t, 20 + k);
                line(t, 79 + k);
                line(20 + k, t);
                let opening = (50 - gap / 2..50 - gap / 2 + gap).contains(&t);
                if !opening {
                    line(79 + k, t);
                }
            }
        }
        (px, w, h)
    }

    fn covered(res: &Option<(IRect, Vec<f32>)>, x: i32, y: i32) -> bool {
        let Some((r, cov)) = res else { return false };
        x >= r.x0 && y >= r.y0 && x < r.x1 && y < r.y1 && cov[((y - r.y0) * r.w() as i32 + x - r.x0) as usize] > 0.5
    }

    #[test]
    fn fill_leaks_through_a_gap_unless_it_is_closed() {
        let (px, w, h) = outline(6);
        let open = flood_fill(&px, w, h, 50, 50, 24, 0, 0, None);
        assert!(covered(&open, 5, 5), "an ordinary fill runs out through the opening");
        let closed = flood_fill(&px, w, h, 50, 50, 24, 10, 0, None);
        assert!(covered(&closed, 50, 50) && !covered(&closed, 5, 5) && !covered(&closed, 95, 50), "the opening counts as closed");
        // The fill still reaches the lines and the corners.
        for (x, y) in [(22, 50), (78, 30), (50, 22), (50, 78), (22, 22), (78, 78), (22, 78)] {
            assert!(covered(&closed, x, y), "({x}, {y}) next to the line is filled");
        }
        // It does not spill far past the opening.
        assert!(!covered(&closed, 88, 50), "at most a few pixels leave through the opening");
        // A gap wider than the setting stays open.
        let wide = flood_fill(&px, w, h, 50, 50, 24, 4, 0, None);
        assert!(covered(&wide, 5, 5));
    }

    #[test]
    fn a_seed_next_to_the_line_still_fills_its_own_side() {
        let (px, w, h) = outline(6);
        let inside = flood_fill(&px, w, h, 23, 50, 24, 10, 0, None);
        assert!(covered(&inside, 50, 50) && !covered(&inside, 5, 5));
        let outside = flood_fill(&px, w, h, 17, 50, 24, 10, 0, None);
        assert!(covered(&outside, 5, 5) && !covered(&outside, 50, 50), "outside the square the fill stays outside");
    }

    #[test]
    fn a_closed_outline_fills_the_same_with_or_without_gap_closing() {
        let (px, w, h) = outline(0);
        let a = flood_fill(&px, w, h, 50, 50, 24, 0, 0, None).unwrap();
        let b = flood_fill(&px, w, h, 50, 50, 24, 12, 0, None).unwrap();
        assert_eq!(a.0, b.0);
        let diff = a.1.iter().zip(&b.1).filter(|(p, q)| (*p - *q).abs() > 0.5).count();
        assert!(diff < 8, "{diff} pixels differ");
    }
}
