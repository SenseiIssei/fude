//! Fills a hole in a picture with pieces of its surroundings: classic patch matching
//! (PatchMatch by Barnes et al., the coarse to fine completion of Wexler et al.), no
//! learned model. Every 7 x 7 patch that touches the hole looks for the most similar
//! patch outside; the hole's pixels are then the weighted mean of what their patches
//! found, and both steps repeat, first on small versions of the picture, then on larger.
//! Works on premultiplied RGBA bytes. Needs about 12 bytes per pixel of the region and 16
//! per pixel of the hole while it runs.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Patch radius.
const R: usize = 3;
const SIDE: usize = 2 * R + 1;
const NONE: u32 = u32::MAX;

pub struct Job<'a> {
    pub w: usize,
    pub h: usize,
    /// Selection of the region, one byte per pixel; everything above 0 is filled.
    pub sel: &'a [u8],
    /// Copy from around the selection moved by this much, instead of from everywhere.
    pub shift: Option<[i32; 2]>,
    /// Match brightness and colour to the edge of the hole.
    pub blend: bool,
    /// Keep the transparency there is.
    pub keep_alpha: bool,
    pub seed: u32,
    /// Set from outside to end early.
    pub stop: &'a AtomicBool,
    /// Called with 0..1 now and then, from any thread.
    pub progress: &'a (dyn Fn(f32) + Sync),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fail {
    Stopped,
    /// Nothing outside the hole is big enough to copy from.
    NoSource,
}

struct Rng(u32);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }
    /// 0..n
    fn below(&mut self, n: usize) -> usize {
        ((self.next() as u64 * n as u64) >> 32) as usize
    }
}

/// The picture at one size.
struct Level {
    w: usize,
    h: usize,
    px: Vec<[u8; 4]>,
    hole: Vec<bool>,
}

/// Rows and columns, end exclusive.
#[derive(Clone, Copy)]
struct Rect {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Rect {
    fn w(&self) -> usize {
        self.x1 - self.x0
    }
    fn grow(&self, n: usize, w: usize, h: usize) -> Rect {
        Rect { x0: self.x0.saturating_sub(n), y0: self.y0.saturating_sub(n), x1: (self.x1 + n).min(w), y1: (self.y1 + n).min(h) }
    }
}

fn bounds(m: &[bool], w: usize) -> Option<Rect> {
    let mut r = Rect { x0: usize::MAX, y0: usize::MAX, x1: 0, y1: 0 };
    for (y, row) in m.chunks_exact(w).enumerate() {
        if let Some(a) = row.iter().position(|v| *v) {
            let b = row.iter().rposition(|v| *v).unwrap_or(a) + 1;
            r = Rect { x0: r.x0.min(a), y0: r.y0.min(y), x1: r.x1.max(b), y1: y + 1 };
        }
    }
    (r.x1 > 0).then_some(r)
}

/// Every pixel within `n` of a marked one, sideways and up and down.
fn dilate(m: &[bool], w: usize, h: usize, n: usize) -> Vec<bool> {
    let mut a = vec![false; m.len()];
    for (row, out) in m.chunks_exact(w).zip(a.chunks_exact_mut(w)) {
        let mut until = 0;
        for x in 0..w {
            if x + n < w && row[x + n] || x == 0 && row[..(n + 1).min(w)].iter().any(|v| *v) {
                let last = (x..(x + n + 1).min(w)).rev().find(|&k| row[k]).unwrap_or(x);
                until = last + n + 1;
            }
            out[x] = x < until;
        }
    }
    let mut out = vec![false; m.len()];
    for y in 0..h {
        let (lo, hi) = (y.saturating_sub(n), (y + n + 1).min(h));
        let o = &mut out[y * w..(y + 1) * w];
        for yy in lo..hi {
            o.iter_mut().zip(&a[yy * w..(yy + 1) * w]).for_each(|(o, v)| *o |= *v);
        }
    }
    out
}

impl Level {
    /// Half the size. A pixel is hole when any of its four is, so what is left is known.
    fn half(&self) -> Level {
        let (w, h) = (self.w.div_ceil(2), self.h.div_ceil(2));
        let mut l = Level { w, h, px: vec![[0; 4]; w * h], hole: vec![false; w * h] };
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut hole) = ([0u32; 4], false);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let i = (2 * y + dy).min(self.h - 1) * self.w + (2 * x + dx).min(self.w - 1);
                    hole |= self.hole[i];
                    (0..4).for_each(|c| sum[c] += self.px[i][c] as u32);
                }
                l.hole[y * w + x] = hole;
                l.px[y * w + x] = sum.map(|s| ((s + 2) / 4) as u8);
            }
        }
        l
    }

    /// Distance of every hole pixel to the nearest known one (1 at the edge), up to 200.
    fn depth(&self) -> Vec<u8> {
        let (w, h) = (self.w, self.h);
        let mut d: Vec<u8> = self.hole.iter().map(|v| if *v { 200 } else { 0 }).collect();
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                if d[i] == 0 {
                    continue;
                }
                let mut m = d[i];
                if x > 0 {
                    m = m.min(d[i - 1] + 1);
                }
                if y > 0 {
                    m = m.min(d[i - w] + 1);
                }
                d[i] = m;
            }
        }
        for i in (0..w * h).rev() {
            if d[i] == 0 {
                continue;
            }
            let mut m = d[i];
            if i % w + 1 < w {
                m = m.min(d[i + 1] + 1);
            }
            if i + w < w * h {
                m = m.min(d[i + w] + 1);
            }
            d[i] = m.min(200);
        }
        d
    }
}

/// Where patches may be taken from at one size.
struct Sources {
    ok: Vec<bool>,
    /// Some of the allowed centres, spread out, for random starts.
    some: Vec<u32>,
}

fn sources(l: &Level, no_empty: bool, shift: Option<[i32; 2]>, targets: &[bool]) -> Sources {
    let (w, h) = (l.w, l.h);
    let bad: Vec<bool> = l.hole.iter().zip(&l.px).map(|(h, p)| *h || no_empty && p[3] == 0).collect();
    let mut ok = dilate(&bad, w, h, R);
    drop(bad);
    ok.iter_mut().for_each(|v| *v = !*v);
    let near = shift.map(|s| (s, dilate(targets, w, h, 1)));
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let inside = x >= R && y >= R && x + R < w && y + R < h;
            let wanted = near.as_ref().is_none_or(|(s, m)| {
                let (a, b) = (x as i32 - s[0], y as i32 - s[1]);
                a >= 0 && b >= 0 && a < w as i32 && b < h as i32 && m[b as usize * w + a as usize]
            });
            ok[i] &= inside && wanted;
        }
    }
    let n = ok.iter().filter(|v| **v).count();
    let step = n.div_ceil(4096).max(1);
    let some = ok.iter().enumerate().filter(|(_, v)| **v).step_by(step).map(|(i, _)| pack(i % w, i / w)).collect();
    Sources { ok, some }
}

fn pack(x: usize, y: usize) -> u32 {
    x as u32 | (y as u32) << 16
}

fn unpack(v: u32) -> (usize, usize) {
    ((v & 0xffff) as usize, (v >> 16) as usize)
}

/// Sum of squared differences of two patches; stops once it is past `limit`. Parts of the
/// target patch outside the picture do not count, the rest is scaled up for them.
fn distance(l: &Level, t: (usize, usize), s: (usize, usize), limit: u32) -> u32 {
    let w = l.w;
    let (x0, x1) = (R.min(t.0), R.min(w - 1 - t.0));
    let (y0, y1) = (R.min(t.1), R.min(l.h - 1 - t.1));
    let (cols, rows) = (x0 + x1 + 1, y0 + y1 + 1);
    let whole = cols == SIDE && rows == SIDE;
    let limit = if whole { limit } else { (limit as u64 * (cols * rows) as u64 / (SIDE * SIDE) as u64) as u32 };
    let mut sum = 0u32;
    for k in 0..rows {
        let a = (t.1 - y0 + k) * w + t.0 - x0;
        let b = (s.1 - y0 + k) * w + s.0 - x0;
        let (a, b) = (&l.px[a..a + cols], &l.px[b..b + cols]);
        sum += a
            .as_flattened()
            .iter()
            .zip(b.as_flattened())
            .map(|(a, b)| {
                let d = *a as i32 - *b as i32;
                (d * d) as u32
            })
            .sum::<u32>();
        if sum > limit {
            return NONE;
        }
    }
    if whole { sum } else { (sum as u64 * (SIDE * SIDE) as u64 / (cols * rows) as u64) as u32 }
}

/// Best match and its distance for every patch in `r`.
struct Matches {
    r: Rect,
    at: Vec<u32>,
    cost: Vec<u32>,
}

/// What all steps at one size share.
struct Ctx<'a> {
    job: &'a Job<'a>,
    targets: &'a [bool],
    src: &'a Sources,
    threads: usize,
    done: &'a AtomicU64,
    total: u64,
}

impl Ctx<'_> {
    fn step(&self, n: usize) {
        let old = self.done.fetch_add(n as u64, Relaxed);
        let (a, b) = (old * 40 / self.total, (old + n as u64) * 40 / self.total);
        if a != b {
            (self.job.progress)((b as f32 / 40.0).min(1.0));
        }
    }

    /// One round of the search: good matches spread to their neighbours, then each patch
    /// tries random places closer and closer to its best one.
    fn search(&self, l: &Level, m: &mut Matches, forward: bool, fresh: bool, seed: u32) {
        let (r, bw) = (m.r, m.r.w());
        let rows = (r.y1 - r.y0).div_ceil(self.threads);
        std::thread::scope(|sc| {
            for (n, (at, cost)) in m.at.chunks_mut(rows * bw).zip(m.cost.chunks_mut(rows * bw)).enumerate() {
                let mut band = move || {
                    let y0 = r.y0 + n * rows;
                    let count = at.len() / bw;
                    let mut rng = Rng((seed ^ (n as u32 + 1).wrapping_mul(0x9e37_79b9)) | 1);
                    if fresh {
                        for (i, (a, c)) in at.iter().zip(cost.iter_mut()).enumerate() {
                            *c = if *a == NONE { NONE } else { distance(l, (r.x0 + i % bw, y0 + i / bw), unpack(*a), NONE) };
                        }
                    }
                    for k in 0..count {
                        if self.job.stop.load(Relaxed) {
                            return;
                        }
                        let k = if forward { k } else { count - 1 - k };
                        let mut seen = 0;
                        for j in 0..bw {
                            let j = if forward { j } else { bw - 1 - j };
                            let (x, y, i) = (r.x0 + j, y0 + k, k * bw + j);
                            if !self.targets[y * l.w + x] {
                                continue;
                            }
                            seen += 1;
                            let (mut best, mut low) = (at[i], cost[i]);
                            let mut attempt = |sx: i32, sy: i32, best: &mut u32| {
                                if sx < 0 || sy < 0 || sx >= l.w as i32 || sy >= l.h as i32 || !self.src.ok[sy as usize * l.w + sx as usize] {
                                    return;
                                }
                                let v = pack(sx as usize, sy as usize);
                                if v == *best {
                                    return;
                                }
                                let d = distance(l, (x, y), (sx as usize, sy as usize), low);
                                if d < low {
                                    (*best, low) = (v, d);
                                }
                            };
                            // The neighbours just done, moved along by one.
                            let (dx, dy) = if forward { (1i32, 1i32) } else { (-1, -1) };
                            let has = if forward { [j > 0, k > 0] } else { [j + 1 < bw, k + 1 < count] };
                            for (has, d) in [(has[0], [dx, 0]), (has[1], [0, dy])] {
                                if has {
                                    let v = at[(i as i32 - d[0] - d[1] * bw as i32) as usize];
                                    if v != NONE {
                                        let (sx, sy) = unpack(v);
                                        attempt(sx as i32 + d[0], sy as i32 + d[1], &mut best);
                                    }
                                }
                            }
                            let v = self.src.some[rng.below(self.src.some.len())];
                            let (sx, sy) = unpack(v);
                            attempt(sx as i32, sy as i32, &mut best);
                            let mut reach = l.w.max(l.h) as i32 / 2;
                            while reach >= 1 {
                                let (cx, cy) = unpack(best);
                                let side = 2 * reach as usize + 1;
                                attempt(cx as i32 + rng.below(side) as i32 - reach, cy as i32 + rng.below(side) as i32 - reach, &mut best);
                                reach /= 2;
                            }
                            (at[i], cost[i]) = (best, low);
                        }
                        self.step(seen);
                    }
                };
                if self.threads == 1 { band() } else { drop(sc.spawn(band)) }
            }
        });
    }

    /// The colour every pixel of `want` gets from the patches that cover it.
    fn vote(&self, l: &Level, m: &Matches, depth: &[u8], sharp: bool, want: &(dyn Fn(usize) -> bool + Sync)) -> Vec<[u8; 4]> {
        let (r, bw) = (m.r, m.r.w());
        // Matches worse than most of the others hardly count.
        let step = m.cost.len().div_ceil(8192).max(1);
        let mut some: Vec<u32> = m.cost.iter().step_by(step).copied().filter(|c| *c != NONE).collect();
        let k = some.len() * if sharp { 1 } else { 3 } / 4;
        let mid = if some.is_empty() { 1.0 } else { *some.select_nth_unstable(k).1 as f32 }.max(50.0);
        // The edge of the hole is certain, its middle a guess.
        let near: Vec<f32> = (0..=200).map(|d| 1.3f32.powi(-d)).collect();
        let weight: Vec<f32> = m
            .cost
            .iter()
            .enumerate()
            .map(|(i, c)| if *c == NONE { 0.0 } else { (-(*c as f32) / (2.0 * mid)).max(-30.0).exp() * near[depth[(r.y0 + i / bw) * l.w + r.x0 + i % bw] as usize] })
            .collect();
        let mut out = vec![[0u8; 4]; m.at.len()];
        let rows = (r.y1 - r.y0).div_ceil(self.threads);
        std::thread::scope(|sc| {
            for (n, part) in out.chunks_mut(rows * bw).enumerate() {
                let (weight, want) = (&weight, &want);
                let mut band = move || {
                    for (i, o) in part.iter_mut().enumerate() {
                        let (x, y) = (r.x0 + i % bw, r.y0 + n * rows + i / bw);
                        if !want(y * l.w + x) {
                            continue;
                        }
                        let (mut sum, mut all) = ([0f32; 4], 0f32);
                        for py in y.saturating_sub(R).max(r.y0)..(y + R + 1).min(r.y1) {
                            for px in x.saturating_sub(R).max(r.x0)..(x + R + 1).min(r.x1) {
                                let j = (py - r.y0) * bw + px - r.x0;
                                let g = weight[j];
                                if g > 0.0 {
                                    let (sx, sy) = unpack(m.at[j]);
                                    let c = l.px[(sy + y - py) * l.w + sx + x - px];
                                    (0..4).for_each(|k| sum[k] += c[k] as f32 * g);
                                    all += g;
                                }
                            }
                        }
                        *o = if all > 0.0 { sum.map(|s| (s / all + 0.5) as u8) } else { l.px[y * l.w + x] };
                    }
                };
                if self.threads == 1 { band() } else { drop(sc.spawn(band)) }
            }
        });
        out
    }
}

/// A first guess for the smallest picture: colours grow in from the edge.
fn grow_in(l: &mut Level) {
    let mut open = l.hole.clone();
    loop {
        let mut next = Vec::new();
        for i in 0..open.len() {
            if !open[i] {
                continue;
            }
            let (x, y) = (i % l.w, i / l.w);
            let (mut sum, mut n) = ([0u32; 4], 0);
            for yy in y.saturating_sub(1)..(y + 2).min(l.h) {
                for xx in x.saturating_sub(1)..(x + 2).min(l.w) {
                    let j = yy * l.w + xx;
                    if !open[j] {
                        (0..4).for_each(|c| sum[c] += l.px[j][c] as u32);
                        n += 1;
                    }
                }
            }
            if n > 0 {
                next.push((i, sum.map(|s| (s / n) as u8)));
            }
        }
        if next.is_empty() {
            return;
        }
        for (i, c) in next {
            l.px[i] = c;
            open[i] = false;
        }
    }
}

/// Spreads the values known at some pixels smoothly over the others (weight 0): averages
/// up to one pixel and back down.
fn spread(v: Vec<[f32; 5]>, w: usize, h: usize) -> Vec<[f32; 5]> {
    if w * h <= 1 {
        return v;
    }
    let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
    let mut up = vec![[0f32; 5]; hw * hh];
    for (i, p) in v.iter().enumerate() {
        let u = &mut up[(i / w / 2) * hw + i % w / 2];
        (0..4).for_each(|c| u[c] += p[c] * p[4]);
        u[4] += p[4];
    }
    for u in &mut up {
        if u[4] > 0.0 {
            (0..4).for_each(|c| u[c] /= u[4]);
            u[4] = 1.0;
        }
    }
    let up = spread(up, hw, hh);
    let mut out = v;
    for i in 0..out.len() {
        if out[i][4] > 0.0 {
            continue;
        }
        // Between the four nearest of the smaller picture.
        let at = |k: usize, n: usize| {
            let f = (k as f32 - 0.5) / 2.0;
            let a = f.floor();
            ((a.max(0.0) as usize).min(n - 1), ((a + 1.0) as usize).min(n - 1), f - a)
        };
        let ((x0, x1, fx), (y0, y1, fy)) = (at(i % w, hw), at(i / w, hh));
        for c in 0..4 {
            let g = |x: usize, y: usize| up[y * hw + x][c];
            out[i][c] = (g(x0, y0) * (1.0 - fx) + g(x1, y0) * fx) * (1.0 - fy) + (g(x0, y1) * (1.0 - fx) + g(x1, y1) * fx) * fy;
        }
        out[i][4] = 1.0;
    }
    out
}

/// Fills the selected part of `px` (premultiplied RGBA) and returns the picture.
pub fn fill(px: Vec<u8>, job: &Job) -> Result<Vec<u8>, Fail> {
    let (w, h) = (job.w, job.h);
    let hole: Vec<bool> = job.sel.iter().map(|m| *m > 0).collect();
    if bounds(&hole, w).is_none() {
        return Ok(px);
    }
    let first = Level { w, h, px: px.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect(), hole };
    let around = dilate(&first.hole, w, h, R);
    // Empty pixels are a colour like any other when the hole lies next to some, as in line
    // art on its own layer. Otherwise nothing is taken from there.
    let ring = around.iter().zip(&first.hole).zip(&first.px).filter(|((a, h), _)| **a && !**h);
    let (all, empty) = ring.fold((0, 0), |(n, e), (_, p)| (n + 1, e + (p[3] == 0) as usize));
    let no_empty = empty * 20 < all;

    let mut levels = vec![first];
    let mut shift = job.shift;
    while let Some(l) = levels.last() {
        let deepest = l.depth().into_iter().max().unwrap_or(0);
        if deepest <= 4 || l.w.min(l.h) < 5 * SIDE {
            break;
        }
        let next = l.half();
        let t = dilate(&next.hole, next.w, next.h, R);
        let s = shift.map(|s| [s[0] / 2, s[1] / 2]);
        if sources(&next, no_empty, s, &t).some.len() < 64 {
            break;
        }
        shift = s;
        levels.push(next);
    }

    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let done = AtomicU64::new(0);
    // Rounds of matching and mixing at each size, most where they are cheap.
    let rounds = |k: usize, last: bool| if last { 20 } else { 4 + 3 * k.min(4) };
    let count = levels.len();
    let area = around.iter().filter(|v| **v).count() as u64;
    let total: u64 = (0..count).map(|k| (area >> (2 * k)) * (2 * rounds(k, k + 1 == count) as u64 + 2)).sum::<u64>().max(1);
    drop(around);

    let mut before: Option<(Matches, usize)> = None;
    let mut rng = Rng(job.seed | 1);
    let mut k = count;
    while let Some(mut l) = levels.pop() {
        k -= 1;
        let targets = dilate(&l.hole, l.w, l.h, R);
        let shift = job.shift.map(|s| [s[0] >> k, s[1] >> k]);
        let mut src = sources(&l, no_empty, shift, &targets);
        if src.some.is_empty() && no_empty {
            src = sources(&l, false, shift, &targets);
        }
        if src.some.is_empty() {
            return Err(Fail::NoSource);
        }
        let Some(r) = bounds(&targets, l.w) else { return Err(Fail::NoSource) };
        let depth = l.depth();
        let threads = if r.w() * (r.y1 - r.y0) < 4000 { 1 } else { (cores / 2).clamp(1, 4) };
        let ctx = Ctx { job, targets: &targets, src: &src, threads, done: &done, total };

        // Start from the matches of the smaller picture, or where the hand pointed.
        let mut m = Matches { r, at: vec![NONE; r.w() * (r.y1 - r.y0)], cost: vec![NONE; r.w() * (r.y1 - r.y0)] };
        for i in 0..m.at.len() {
            let (x, y) = (r.x0 + i % r.w(), r.y0 + i / r.w());
            if !targets[y * l.w + x] {
                continue;
            }
            let guess = match (&before, shift) {
                (Some((b, bw)), _) => {
                    let (cx, cy) = (x / 2, y / 2);
                    let inside = cx >= b.r.x0 && cy >= b.r.y0 && cx < b.r.x1 && cy < b.r.y1;
                    let v = if inside { b.at[(cy - b.r.y0) * bw + cx - b.r.x0] } else { NONE };
                    (v != NONE).then(|| unpack(v)).map(|(sx, sy)| (sx * 2 + x % 2, sy * 2 + y % 2))
                }
                (None, Some(s)) => Some(((x as i32 + s[0]).max(0) as usize, (y as i32 + s[1]).max(0) as usize)),
                (None, None) => None,
            };
            let guess = guess.filter(|g| g.0 < l.w && g.1 < l.h && src.ok[g.1 * l.w + g.0]);
            m.at[i] = guess.map(|g| pack(g.0, g.1)).unwrap_or_else(|| src.some[rng.below(src.some.len())]);
        }
        let mix = |l: &mut Level, m: &Matches, sharp: bool| {
            let hole = std::mem::take(&mut l.hole);
            let new = ctx.vote(l, m, &depth, sharp, &|i| hole[i]);
            for (i, c) in new.into_iter().enumerate() {
                let j = (r.y0 + i / r.w()) * l.w + r.x0 + i % r.w();
                if hole[j] {
                    l.px[j] = c;
                }
            }
            l.hole = hole;
        };
        if before.is_none() && job.shift.is_none() {
            grow_in(&mut l);
        } else {
            m.cost.iter_mut().zip(&m.at).filter(|(_, a)| **a != NONE).for_each(|(c, _)| *c = 0);
            mix(&mut l, &m, false);
        }
        let n = rounds(k, before.is_none());
        for round in 0..n {
            for pass in 0..if round == 0 { 4 } else { 2 } {
                ctx.search(&l, &mut m, pass % 2 == 0, pass == 0, rng.next());
            }
            if job.stop.load(Relaxed) {
                return Err(Fail::Stopped);
            }
            mix(&mut l, &m, k == 0 && round + 1 == n);
        }
        if k == 0 {
            return Ok(finish(px, &l, &ctx, &m, &depth));
        }
        before = Some((m, r.w()));
    }
    Err(Fail::NoSource)
}

/// Puts the filled hole into the picture, through the selection's soft edge.
fn finish(mut px: Vec<u8>, l: &Level, ctx: &Ctx, m: &Matches, depth: &[u8]) -> Vec<u8> {
    let job = ctx.job;
    let (w, h) = (l.w, l.h);
    let r = bounds(&l.hole, w).unwrap_or(m.r).grow(1, w, h);
    // What the copied patches would have put just outside the hole, against what is there.
    let off = job.blend.then(|| {
        let edge = dilate(&l.hole, w, h, 1);
        let got = ctx.vote(l, m, depth, false, &|i| edge[i] && !l.hole[i]);
        let mut v = vec![[0f32; 5]; r.w() * (r.y1 - r.y0)];
        for (i, v) in v.iter_mut().enumerate() {
            let (x, y) = (r.x0 + i % r.w(), r.y0 + i / r.w());
            let j = y * w + x;
            if edge[j] && !l.hole[j] {
                let g = got[(y - m.r.y0) * m.r.w() + x - m.r.x0];
                (0..4).for_each(|c| v[c] = l.px[j][c] as f32 - g[c] as f32);
                v[4] = 1.0;
            }
        }
        spread(v, r.w(), r.y1 - r.y0)
    });
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let j = y * w + x;
            if !l.hole[j] {
                continue;
            }
            let mut c = l.px[j].map(|v| v as f32);
            if let Some(off) = &off {
                let d = off[(y - r.y0) * r.w() + x - r.x0];
                (0..4).for_each(|k| c[k] = (c[k] + d[k]).clamp(0.0, 255.0));
                (0..3).for_each(|k| c[k] = c[k].min(c[3]));
            }
            let o = &mut px[j * 4..j * 4 + 4];
            if job.keep_alpha {
                let k = o[3] as f32 / c[3].max(1.0);
                c = [c[0] * k, c[1] * k, c[2] * k, o[3] as f32];
            }
            let a = job.sel[j] as f32 / 255.0;
            for k in 0..4 {
                o[k] = (o[k] as f32 * (1.0 - a) + c[k] * a + 0.5) as u8;
            }
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(px: Vec<u8>, w: usize, h: usize, sel: &[u8], shift: Option<[i32; 2]>, blend: bool) -> Result<Vec<u8>, Fail> {
        fill(px, &Job { w, h, sel, shift, blend, keep_alpha: false, seed: 7, stop: &AtomicBool::new(false), progress: &|_| {} })
    }

    /// Selects a rectangle.
    fn hole(w: usize, h: usize, r: [usize; 4]) -> Vec<u8> {
        (0..w * h).map(|i| if (r[0]..r[2]).contains(&(i % w)) && (r[1]..r[3]).contains(&(i / w)) { 255 } else { 0 }).collect()
    }

    /// Largest and mean difference inside the hole.
    fn off(a: &[u8], b: &[u8], sel: &[u8]) -> (u8, f32) {
        let d: Vec<u8> = sel.iter().enumerate().filter(|(_, s)| **s > 0).flat_map(|(i, _)| (0..3).map(move |c| i * 4 + c)).map(|i| a[i].abs_diff(b[i])).collect();
        (d.iter().copied().max().unwrap_or(0), d.iter().map(|v| *v as f32).sum::<f32>() / d.len().max(1) as f32)
    }

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|i| { let c = f(i % w, i / w); [c[0], c[1], c[2], 255] }).collect()
    }

    #[test]
    fn dilate_marks_exactly_the_square_around() {
        let (w, h) = (23, 17);
        let mut rng = Rng(99);
        for n in [1, 3] {
            let m: Vec<bool> = (0..w * h).map(|_| rng.below(40) == 0).collect();
            let d = dilate(&m, w, h, n);
            for i in 0..w * h {
                let (x, y) = (i % w, i / w);
                let want = (y.saturating_sub(n)..(y + n + 1).min(h)).any(|b| (x.saturating_sub(n)..(x + n + 1).min(w)).any(|a| m[b * w + a]));
                assert_eq!(d[i], want, "{x} {y} {n}");
            }
        }
    }

    #[test]
    fn an_even_colour_stays_even() {
        let p = picture(90, 80, |_, _| [40, 120, 200]);
        let sel = hole(90, 80, [30, 20, 60, 60]);
        let mut q = p.clone();
        sel.iter().enumerate().filter(|(_, s)| **s > 0).for_each(|(i, _)| q[i * 4..i * 4 + 3].copy_from_slice(&[255, 0, 0]));
        for blend in [false, true] {
            let out = run(q.clone(), 90, 80, &sel, None, blend).unwrap();
            assert!(off(&out, &p, &sel).0 <= 1, "{:?}", off(&out, &p, &sel));
        }
    }

    #[test]
    fn stripes_go_on_through_the_hole() {
        let (w, h) = (160, 120);
        let p = picture(w, h, |x, y| if (x + y) / 6 % 2 == 0 { [220, 220, 210] } else { [30, 40, 60] });
        let sel = hole(w, h, [60, 40, 100, 80]);
        let mut q = p.clone();
        sel.iter().enumerate().filter(|(_, s)| **s > 0).for_each(|(i, _)| q[i * 4..i * 4 + 3].copy_from_slice(&[255, 0, 0]));
        let out = run(q, w, h, &sel, None, false).unwrap();
        let (_, mean) = off(&out, &p, &sel);
        assert!(mean < 12.0, "{mean}");
        // Nothing outside the hole changes.
        assert!(sel.iter().enumerate().filter(|(_, s)| **s == 0).all(|(i, _)| out[i * 4..i * 4 + 4] == p[i * 4..i * 4 + 4]));
    }

    #[test]
    fn a_pointed_place_is_copied_and_matched_to_the_edge() {
        let (w, h) = (200, 100);
        // Left half dots on grey, right half plain and 30 brighter.
        let dot = |x: usize, y: usize| x % 10 < 3 && y % 10 < 3;
        let p = picture(w, h, |x, y| if x < 100 { if dot(x, y) { [60; 3] } else { [120; 3] } } else { [150; 3] });
        let sel = hole(w, h, [130, 30, 170, 70]);
        let out = run(p.clone(), w, h, &sel, Some([-80, 0]), false).unwrap();
        let dark = (30..70).flat_map(|y| (130..170).map(move |x| y * w + x)).filter(|i| out[i * 4] < 90).count();
        assert!((100..200).contains(&dark), "{dark}");
        // Matched to its edge the ground between the dots gets as bright as around it.
        let out = run(p, w, h, &sel, Some([-80, 0]), true).unwrap();
        let mut ground: Vec<u8> = (35..65).flat_map(|y| (135..165).map(move |x| y * w + x)).map(|i| out[i * 4]).collect();
        ground.sort_unstable();
        let mid = ground[ground.len() / 2];
        assert!((138..=156).contains(&mid), "{mid}");
    }

    #[test]
    fn holes_at_the_edge_empty_ground_and_no_source() {
        let p = picture(64, 64, |x, _| [x as u8 * 3, 0, 0]);
        let out = run(p.clone(), 64, 64, &hole(64, 64, [40, 0, 64, 20]), None, false).unwrap();
        assert_eq!(out.len(), p.len());
        assert_eq!(run(p.clone(), 64, 64, &vec![255; 64 * 64], None, false), Err(Fail::NoSource));
        assert_eq!(run(p.clone(), 64, 64, &vec![0; 64 * 64], None, false), Ok(p));
        // A picture with nothing on its left half: the hole on the right takes no emptiness.
        let mut q = picture(128, 64, |_, y| [200, y as u8, 10]);
        (0..128 * 64).filter(|i| i % 128 < 60).for_each(|i| q[i * 4..i * 4 + 4].fill(0));
        let sel = hole(128, 64, [90, 20, 110, 44]);
        let out = run(q, 128, 64, &sel, None, true).unwrap();
        assert!(sel.iter().enumerate().filter(|(_, s)| **s > 0).all(|(i, _)| out[i * 4 + 3] == 255));
        // Stopping gives nothing back.
        let sel = hole(128, 64, [40, 20, 80, 44]);
        let job = Job { w: 128, h: 64, sel: &sel, shift: None, blend: false, keep_alpha: false, seed: 1, stop: &AtomicBool::new(true), progress: &|_| {} };
        assert_eq!(fill(picture(128, 64, |_, _| [9; 3]), &job), Err(Fail::Stopped));
    }
}
