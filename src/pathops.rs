//! Joining, cutting and intersecting the areas of shapes. Curves are cut as fine straight
//! pieces on a grid, where every step is exact, and put together again from the parts of
//! the old curves that are left: the result has the same curves, not hundreds of points.

use std::collections::HashMap;

use crate::vector::{Anchor, Path, Vector};

type P = [f32; 2];
type G = [i64; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Join {
    Unite,
    Subtract,
    Intersect,
    Exclude,
}

pub const JOINS: [(Join, &str); 4] = [(Join::Unite, "Unite"), (Join::Subtract, "Subtract"), (Join::Intersect, "Intersect"), (Join::Exclude, "Exclude overlaps")];

/// Grid steps per pixel.
const GRID: f32 = 1024.0;

fn snap(p: P) -> G {
    p.map(|v| (v.clamp(-1e6, 1e6) * GRID).round() as i64)
}

fn back(p: G) -> P {
    p.map(|v| (v as f64 / GRID as f64) as f32)
}

fn cross(o: G, a: G, b: G) -> i64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// A straight piece of curve `src`, from `t[0]` to `t[1]` of it.
#[derive(Clone, Copy)]
struct Seg {
    a: G,
    b: G,
    t: [f32; 2],
    src: u32,
    /// Which of the two areas it borders.
    set: usize,
}

impl Seg {
    fn low(&self, k: usize) -> i64 {
        self.a[k].min(self.b[k])
    }
    fn high(&self, k: usize) -> i64 {
        self.a[k].max(self.b[k])
    }
    fn within(&self, p: G) -> bool {
        p != self.a && p != self.b && (0..2).all(|k| self.low(k) <= p[k] && p[k] <= self.high(k))
    }
}

/// Adds the outlines of `v`, each closed, and the curves they are made of.
fn collect(v: &Vector, set: usize, segs: &mut Vec<Seg>, curves: &mut Vec<[P; 4]>) {
    for p in v.paths.iter().filter(|p| p.pts.len() > 1) {
        let mut p = p.clone();
        p.closed = true;
        if !v.holes {
            // Every outline the same way round: overlaps add up, as when it is drawn.
            let f = p.flat(0.0);
            let area: f64 = (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])).map(|(a, b)| a[0] as f64 * b[1] as f64 - b[0] as f64 * a[1] as f64).sum();
            if area < 0.0 {
                p.reverse();
            }
        }
        let first = curves.len() as u32;
        curves.extend((0..p.segs()).map(|i| p.seg(i)));
        let mut last: Option<(G, f32)> = None;
        let start = snap(p.pts[0].p);
        let n = p.segs();
        p.walk(0.0, &mut |i, t, q| {
            let g = if i + 1 == n && t == 1.0 { start } else { snap(q) };
            if let Some((a, ta)) = last {
                if a != g {
                    segs.push(Seg { a, b: g, t: [ta, t], src: first + i as u32, set });
                }
            }
            last = Some((g, if t == 1.0 { 0.0 } else { t }));
        });
    }
}

/// Cuts pieces where they meet, until they only touch at their ends.
fn split(mut segs: Vec<Seg>) -> Vec<Seg> {
    for _ in 0..12 {
        segs.sort_unstable_by_key(|s| s.low(0));
        let mut cuts: Vec<(usize, G)> = Vec::new();
        let mut live: Vec<usize> = Vec::new();
        for i in 0..segs.len() {
            let s = segs[i];
            let x = s.low(0);
            live.retain(|&j| segs[j].high(0) >= x);
            for &j in &live {
                let o = segs[j];
                if o.high(1) < s.low(1) || o.low(1) > s.high(1) {
                    continue;
                }
                let (d1, d2) = (cross(o.a, o.b, s.a), cross(o.a, o.b, s.b));
                let (d3, d4) = (cross(s.a, s.b, o.a), cross(s.a, s.b, o.b));
                let mut touched = false;
                for (d, p, k, on) in [(d1, s.a, j, &o), (d2, s.b, j, &o), (d3, o.a, i, &s), (d4, o.b, i, &s)] {
                    if d == 0 && on.within(p) {
                        cuts.push((k, p));
                        touched = true;
                    }
                }
                if !touched && (d1 > 0) != (d2 > 0) && (d3 > 0) != (d4 > 0) && d1 != 0 && d2 != 0 && d3 != 0 && d4 != 0 {
                    let t = d3 as f64 / (d3 as f64 - d4 as f64);
                    let p = [0, 1].map(|k| (o.a[k] as f64 + (o.b[k] - o.a[k]) as f64 * t).round() as i64);
                    for (k, on) in [(i, &s), (j, &o)] {
                        if p != on.a && p != on.b {
                            cuts.push((k, p));
                        }
                    }
                }
            }
            live.push(i);
        }
        if cuts.is_empty() {
            break;
        }
        let far = |s: &Seg, p: G| ((p[0] - s.a[0]) as f64).hypot((p[1] - s.a[1]) as f64);
        cuts.sort_by(|x, y| x.0.cmp(&y.0).then(far(&segs[x.0], x.1).total_cmp(&far(&segs[y.0], y.1))));
        cuts.dedup();
        let mut out = Vec::with_capacity(segs.len() + cuts.len());
        let mut k = 0;
        for (i, s) in segs.iter().enumerate() {
            let whole = far(s, s.b).max(1e-9);
            let (mut a, mut ta) = (s.a, s.t[0]);
            while let Some(&(_, p)) = cuts.get(k).filter(|c| c.0 == i) {
                k += 1;
                let t = s.t[0] + (s.t[1] - s.t[0]) * (far(s, p) / whole).min(1.0) as f32;
                if p != a {
                    out.push(Seg { a, b: p, t: [ta, t], ..*s });
                    (a, ta) = (p, t);
                }
            }
            if a != s.b {
                out.push(Seg { a, t: [ta, s.t[1]], ..*s });
            }
        }
        segs = out;
    }
    segs
}

/// A border both areas are looked at from: ends in order, how often each area's outline
/// runs along it (less the times it runs back), and the curve it is part of.
struct Border {
    a: G,
    b: G,
    turn: [i32; 2],
    t: [f32; 2],
    src: u32,
}

fn borders(segs: Vec<Seg>) -> Vec<Border> {
    let mut at: HashMap<(G, G), usize> = HashMap::with_capacity(segs.len());
    let mut out: Vec<Border> = Vec::with_capacity(segs.len());
    for s in segs {
        // Downwards, level ones to the left: the direction that counts +1.
        let ahead = (s.a[1], -s.a[0]) < (s.b[1], -s.b[0]);
        let (a, b, t) = if ahead { (s.a, s.b, s.t) } else { (s.b, s.a, [s.t[1], s.t[0]]) };
        let k = *at.entry((a, b)).or_insert_with(|| {
            out.push(Border { a, b, turn: [0; 2], t, src: s.src });
            out.len() - 1
        });
        out[k].turn[s.set] += if ahead { 1 } else { -1 };
    }
    out
}

/// How often the outlines run around the place just left of (above) the middle of every
/// border.
fn windings(b: &[Border]) -> Vec<[i32; 2]> {
    let (low, high) = b.iter().fold((i64::MAX, i64::MIN), |m, e| (m.0.min(e.a[1]), m.1.max(e.b[1])));
    let rows = (b.len() / 4).clamp(1, 1024);
    let size = ((high - low) / rows as i64 + 1).max(1);
    let row = |y: i64| ((y - low) / size) as usize;
    let mut lists: Vec<Vec<u32>> = vec![Vec::new(); rows + 1];
    for (k, e) in b.iter().enumerate().filter(|(_, e)| e.a[1] != e.b[1]) {
        (row(e.a[1])..=row(e.b[1])).for_each(|r| lists[r].push(k as u32));
    }
    b.iter()
        .enumerate()
        .map(|(k, e)| {
            // Twice the middle stays on the grid.
            let m = [e.a[0] + e.b[0], e.a[1] + e.b[1]];
            let mut n = [0; 2];
            let mut count = |f: &Border, u: usize, v: usize, way: i32| {
                // Along `v` it has to pass the middle, on `u` it has to lie before it.
                let (p, q) = if f.a[v] < f.b[v] { (f.a, f.b) } else { (f.b, f.a) };
                if p[v] * 2 <= m[v] && m[v] < q[v] * 2 {
                    let d = (q[v] - p[v]) as i128;
                    let x = (q[u] - p[u]) as i128 * (m[v] - 2 * p[v]) as i128 + 2 * p[u] as i128 * d;
                    if x < m[u] as i128 * d {
                        (0..2).for_each(|s| n[s] += f.turn[s] * way);
                    }
                }
            };
            if e.a[1] != e.b[1] {
                for &j in &lists[row(m[1].div_euclid(2))] {
                    if j as usize != k {
                        count(&b[j as usize], 0, 1, 1);
                    }
                }
            } else {
                for f in b.iter().filter(|f| f.a[0] != f.b[0]) {
                    // To the left counts +1 from below, whichever way it goes up or down.
                    if !std::ptr::eq(f, e) {
                        count(f, 1, 0, if f.b[0] < f.a[0] { 1 } else { -1 });
                    }
                }
            }
            n
        })
        .collect()
}

/// A piece of curve `c` between two places on it, in that direction.
fn part(c: &[P; 4], t0: f32, t1: f32) -> [P; 4] {
    let mix = |a: P, b: P, t: f32| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    let blossom = |a: f32, b: f32, d: f32| {
        let (p, q, r) = (mix(c[0], c[1], a), mix(c[1], c[2], a), mix(c[2], c[3], a));
        mix(mix(p, q, b), mix(q, r, b), d)
    };
    [blossom(t0, t0, t0), blossom(t0, t0, t1), blossom(t0, t1, t1), blossom(t1, t1, t1)]
}

/// One loop of borders as a path, curves that were only cut up put together again.
fn rebuild(ring: &[(G, G, [f32; 2], u32)], curves: &[[P; 4]]) -> Option<Path> {
    let n = ring.len();
    let goes_on = |i: usize| {
        let (x, y) = (&ring[(i + n - 1) % n], &ring[i]);
        x.3 == y.3 && (x.2[1] - y.2[0]).abs() < 1e-4 && (x.2[1] > x.2[0]) == (y.2[1] > y.2[0])
    };
    let first = (0..n).find(|&i| !goes_on(i)).unwrap_or(0);
    let mut parts: Vec<(G, [P; 4], bool)> = Vec::new();
    let mut i = 0;
    while i < n {
        let s = &ring[(first + i) % n];
        let mut e = s;
        i += 1;
        while i < n && goes_on((first + i) % n) {
            e = &ring[(first + i) % n];
            i += 1;
        }
        let c = &curves[s.3 as usize];
        let straight = c[0] == c[1] && c[2] == c[3];
        parts.push((s.0, part(c, s.2[0], e.2[1]), straight));
    }
    // One curve that crosses itself makes a loop of its own: a path needs two points.
    if let ([(p, ..)], true) = (&parts[..], n > 1) {
        let (p, s, h, e) = (*p, &ring[first], &ring[(first + n / 2) % n], &ring[(first + n - 1) % n]);
        let c = &curves[s.3 as usize];
        let straight = parts[0].2;
        parts = vec![(p, part(c, s.2[0], h.2[0]), straight), (h.0, part(c, h.2[0], e.2[1]), straight)];
    }
    let m = parts.len();
    let mut pts: Vec<Anchor> = Vec::with_capacity(m);
    for k in 0..m {
        let (p, c, line) = &parts[k];
        let (_, before, was_line) = &parts[(k + m - 1) % m];
        let q = back(*p);
        // The old ends are off the grid by a little: the handles move along.
        let b = if *line { q } else { [q[0] + c[1][0] - c[0][0], q[1] + c[1][1] - c[0][1]] };
        let a = if *was_line { q } else { [q[0] + before[2][0] - before[3][0], q[1] + before[2][1] - before[3][1]] };
        pts.push(Anchor::curve(q, a, b));
    }
    // Points in the middle of a straight side say nothing.
    let mut k = 0;
    while pts.len() > 2 && k < pts.len() {
        let l = pts.len();
        let (u, v, w) = (pts[(k + l - 1) % l], pts[k], pts[(k + 1) % l]);
        let flat = !v.has_handles() && u.b == u.p && w.a == w.p;
        let (d, e) = ([w.p[0] - u.p[0], w.p[1] - u.p[1]], [v.p[0] - u.p[0], v.p[1] - u.p[1]]);
        let off = (d[0] * e[1] - d[1] * e[0]).abs() / d[0].hypot(d[1]).max(1e-6);
        let between = d[0] * e[0] + d[1] * e[1] > 0.0 && e[0].hypot(e[1]) < d[0].hypot(d[1]);
        if flat && between && off < 3e-3 {
            pts.remove(k);
        } else {
            k += 1;
        }
    }
    (pts.len() > 1).then_some(Path { pts, closed: true })
}

fn area(p: &Path) -> f32 {
    let f = p.flat(0.0);
    let o = f[0];
    (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])).map(|(a, b)| (a[0] - o[0]) * (b[1] - o[1]) - (b[0] - o[0]) * (a[1] - o[1])).sum::<f32>() * 0.5
}

/// The outlines of what `how` makes of the areas of two shapes. Holes run the other way
/// round: they want `holes` and `wind`.
pub fn join(a: &Vector, b: &Vector, how: Join) -> Vec<Path> {
    let (mut segs, mut curves) = (Vec::new(), Vec::new());
    collect(a, 0, &mut segs, &mut curves);
    collect(b, 1, &mut segs, &mut curves);
    let odd = [a, b].map(|v| v.holes && !v.wind);
    let inside = |n: [i32; 2]| {
        let [x, y] = [0, 1].map(|k| if odd[k] { n[k] & 1 != 0 } else { n[k] != 0 });
        match how {
            Join::Unite => x || y,
            Join::Subtract => x && !y,
            Join::Intersect => x && y,
            Join::Exclude => x != y,
        }
    };
    let b = borders(split(segs));
    let wind = windings(&b);
    let mut edges: Vec<(G, G, [f32; 2], u32)> = Vec::new();
    for (e, n) in b.iter().zip(wind) {
        let after = [n[0] + e.turn[0], n[1] + e.turn[1]];
        match (inside(n), inside(after)) {
            (false, true) => edges.push((e.a, e.b, e.t, e.src)),
            (true, false) => edges.push((e.b, e.a, [e.t[1], e.t[0]], e.src)),
            _ => {}
        }
    }
    let mut from: HashMap<G, Vec<usize>> = HashMap::with_capacity(edges.len());
    edges.iter().enumerate().for_each(|(k, e)| from.entry(e.0).or_default().push(k));
    let mut used = vec![false; edges.len()];
    let mut out = Vec::new();
    for s in 0..edges.len() {
        if used[s] {
            continue;
        }
        let mut ring = Vec::new();
        let mut k = s;
        loop {
            used[k] = true;
            ring.push(edges[k]);
            let (p, q) = (edges[k].0, edges[k].1);
            if q == edges[s].0 {
                break;
            }
            let d = [(q[0] - p[0]) as f64, (q[1] - p[1]) as f64];
            // Where several go on, the one that turns the most towards the inside: areas
            // that only touch stay apart.
            let turn = |j: usize| {
                let o = edges[j].1;
                let e = [(o[0] - q[0]) as f64, (o[1] - q[1]) as f64];
                (d[0] * e[1] - d[1] * e[0]).atan2(d[0] * e[0] + d[1] * e[1])
            };
            let next = from.get(&q).into_iter().flatten().copied().filter(|&j| !used[j]).min_by(|&x, &y| turn(x).total_cmp(&turn(y)));
            match next {
                Some(j) => k = j,
                None => break,
            }
        }
        if let Some(p) = rebuild(&ring, &curves).filter(|p| area(p).abs() > 0.01) {
            out.push(p);
        }
    }
    out
}

/// The separate areas of `paths` (from `join`): every outline with the holes in it.
pub fn islands(paths: Vec<Path>) -> Vec<Vec<Path>> {
    // `join` gives every outer outline the same turn, holes the other.
    let (holes, outer): (Vec<Path>, Vec<Path>) = paths.into_iter().partition(|p| area(p) > 0.0);
    let mut out: Vec<Vec<Path>> = outer.into_iter().map(|p| vec![p]).collect();
    for h in holes {
        let at = h.pts[0].p;
        let best = out.iter_mut().filter(|o| within(&o[0], at)).min_by(|a, b| area(&a[0]).abs().total_cmp(&area(&b[0]).abs()));
        if let Some(o) = best {
            o.push(h);
        }
    }
    out
}

/// Whether `p` lies in the closed outline.
pub fn within(path: &Path, p: P) -> bool {
    let f = path.flat(0.0);
    (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])).filter(|(a, b)| (a[1] <= p[1]) != (b[1] <= p[1]) && a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) < p[0]).count() % 2 == 1
}

/// Cuts every corner of a path off with a round one, `r` from the corner at most.
pub fn round_corners(p: &Path, r: f32) -> Path {
    let n = p.pts.len();
    let mut pts = Vec::with_capacity(n * 2);
    for i in 0..n {
        let c = p.pts[i];
        let end = !p.closed && (i == 0 || i + 1 == n);
        if end || c.has_handles() || r <= 0.0 {
            pts.push(c);
            continue;
        }
        let (u, v) = (p.pts[(i + n - 1) % n], p.pts[(i + 1) % n]);
        let way = |q: P| ([q[0] - c.p[0], q[1] - c.p[1]], (q[0] - c.p[0]).hypot(q[1] - c.p[1]));
        let ((du, lu), (dv, lv)) = (way(u.p), way(v.p));
        // Straight sides only, and never more than half of one.
        if u.b != u.p || v.a != v.p || lu < 1e-3 || lv < 1e-3 {
            pts.push(c);
            continue;
        }
        let cos = ((du[0] * dv[0] + du[1] * dv[1]) / (lu * lv)).clamp(-1.0, 1.0);
        let half = cos.acos() * 0.5;
        if half.tan() < 1e-3 || half > 1.5 {
            pts.push(c);
            continue;
        }
        let cut = (r / half.tan()).min(lu * 0.5).min(lv * 0.5);
        let real = cut * half.tan();
        let k = 4.0 / 3.0 * ((std::f32::consts::PI - 2.0 * half) / 4.0).tan() * real;
        let at = |d: P, l: f32, s: f32| [c.p[0] + d[0] / l * s, c.p[1] + d[1] / l * s];
        let (a, b) = (at(du, lu, cut), at(dv, lv, cut));
        pts.push(Anchor { w: c.w, ..Anchor::curve(a, a, at(du, lu, cut - k)) });
        pts.push(Anchor { w: c.w, ..Anchor::curve(b, at(dv, lv, cut - k), b) });
    }
    Path { pts, closed: p.closed }
}

/// A regular polygon or a star (`inner`: how far in its other points are, 0..1) filling
/// the box from `a` to `b`.
pub fn regular(a: P, b: P, n: usize, inner: Option<f32>) -> Path {
    let k = if inner.is_some() { 2 } else { 1 };
    let pts: Vec<P> = (0..n.clamp(3, 100) * k)
        .map(|i| {
            let r = if i % k == 1 { inner.unwrap_or(1.0) } else { 1.0 };
            let (s, c) = (i as f32 * std::f32::consts::TAU / (n.clamp(3, 100) * k) as f32).sin_cos();
            [s * r, -c * r]
        })
        .collect();
    let (lo, hi) = pts.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |m, p| ([m.0[0].min(p[0]), m.0[1].min(p[1])], [m.1[0].max(p[0]), m.1[1].max(p[1])]));
    let (o, e) = ([a[0].min(b[0]), a[1].min(b[1])], [a[0].max(b[0]), a[1].max(b[1])]);
    let at = |p: P| [0, 1].map(|k| o[k] + (p[k] - lo[k]) / (hi[k] - lo[k]) * (e[k] - o[k]));
    Path { pts: pts.into_iter().map(|p| Anchor::corner(at(p))).collect(), closed: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::IRect;

    fn shape(paths: Vec<Path>) -> Vector {
        Vector { paths, fill_on: true, line_on: false, ..Default::default() }
    }

    fn made(paths: Vec<Path>) -> Vector {
        Vector { holes: true, wind: true, ..shape(paths) }
    }

    fn ink(v: &Vector) -> f32 {
        v.render(IRect::new(-50, -50, 400, 400)).map_or(0.0, |(_, px)| px.chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum())
    }

    #[test]
    fn circles_join_as_they_should() {
        let a = shape(vec![Path::ellipse([0.0, 0.0], [200.0, 200.0])]);
        let b = shape(vec![Path::ellipse([100.0, 0.0], [300.0, 200.0])]);
        let whole = std::f32::consts::PI * 10000.0;
        // The lens of two circles whose middles are one radius apart.
        let lens = 10000.0 * (2.0 * std::f32::consts::PI / 3.0 - 3f32.sqrt() / 2.0);
        for (how, want, loops) in [(Join::Unite, 2.0 * whole - lens, 1), (Join::Subtract, whole - lens, 1), (Join::Intersect, lens, 1), (Join::Exclude, 2.0 * (whole - lens), 2)] {
            let p = join(&a, &b, how);
            assert_eq!(p.len(), loops, "{how:?}");
            assert!(p.iter().all(|p| p.pts.len() <= 8), "{how:?} keeps its curves: {:?}", p.iter().map(|p| p.pts.len()).collect::<Vec<_>>());
            let got = ink(&made(p));
            assert!((got - want).abs() < want * 0.002, "{how:?}: {got} for {want}");
        }
    }

    #[test]
    fn touching_sides_and_holes() {
        // Two boxes side by side make one with four corners.
        let a = shape(vec![Path::rect([0.0, 0.0], [50.0, 100.0])]);
        let b = shape(vec![Path::rect([50.0, 0.0], [120.0, 100.0])]);
        let p = join(&a, &b, Join::Unite);
        assert_eq!((p.len(), p[0].pts.len()), (1, 4), "{p:?}");
        assert!(join(&a, &b, Join::Intersect).is_empty());
        assert!(join(&a, &a, Join::Subtract).is_empty() && join(&a, &a, Join::Exclude).is_empty());
        // A hole in the middle, then a bar across it.
        let c = shape(vec![Path::rect([10.0, 10.0], [40.0, 90.0])]);
        let ring = made(join(&a, &c, Join::Subtract));
        assert_eq!(ring.paths.len(), 2);
        assert!((ink(&ring) - (5000.0 - 2400.0)).abs() < 1.0);
        assert_eq!(islands(ring.paths.clone()).len(), 1);
        let bar = shape(vec![Path::rect([-10.0, 45.0], [70.0, 55.0])]);
        let cut = join(&ring, &bar, Join::Subtract);
        assert_eq!(islands(cut.clone()).len(), 2, "{cut:?}");
        assert!((ink(&made(cut)) - (2600.0 - 200.0)).abs() < 1.0);
    }

    #[test]
    fn random_shapes_match_their_pixels() {
        // Against the areas pixel by pixel, over many crooked shapes.
        let mut s = 7u32;
        let mut rnd = move || {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            (s >> 8) as f32 / (1u32 << 24) as f32
        };
        for round in 0..60 {
            let one = |rnd: &mut dyn FnMut() -> f32| {
                let n = 3 + (rnd() * 6.0) as usize;
                let pts = (0..n).map(|_| Anchor::curve([rnd() * 300.0, rnd() * 300.0], [rnd() * 300.0, rnd() * 300.0], [rnd() * 300.0, rnd() * 300.0])).collect();
                Vector { holes: round % 3 == 0, ..shape(vec![Path { pts, closed: true }, Path::rect([(rnd() * 200.0).floor(), 40.0], [(rnd() * 300.0).floor(), 140.0])]) }
            };
            let (a, b) = (one(&mut rnd), one(&mut rnd));
            let all = IRect::new(0, 0, 300, 300);
            let full = |v: &Vector| {
                let mut out = vec![0u8; 90000];
                if let Some((r, px)) = v.render(all) {
                    for (k, p) in px.chunks_exact(4).enumerate() {
                        out[(r.y0 as usize + k / r.w() as usize) * 300 + r.x0 as usize + k % r.w() as usize] = p[3];
                    }
                }
                out
            };
            let (pa, pb) = (full(&a), full(&b));
            for (how, _) in JOINS {
                let got = full(&made(join(&a, &b, how)));
                let mut wrong = 0;
                for ((&x, &y), &g) in pa.iter().zip(&pb).zip(&got) {
                    // Only pixels wholly in or out of both say what the result has to be.
                    if matches!(x, 0 | 255) && matches!(y, 0 | 255) {
                        let (x, y) = (x == 255, y == 255);
                        let want = match how {
                            Join::Unite => x || y,
                            Join::Subtract => x && !y,
                            Join::Intersect => x && y,
                            Join::Exclude => x != y,
                        };
                        wrong += (g != want as u8 * 255 && (g as i32 - want as i32 * 255).abs() > 24) as usize;
                    }
                }
                assert!(wrong < 6, "round {round} {how:?}: {wrong} pixels");
            }
        }
    }

    #[test]
    fn corners_and_regular_shapes() {
        let r = round_corners(&Path::rect([0.0, 0.0], [100.0, 60.0]), 20.0);
        assert_eq!(r.pts.len(), 8);
        let want = 6000.0 - (4.0 - std::f32::consts::PI) * 400.0;
        assert!((ink(&shape(vec![r])) - want).abs() < 4.0);
        // More than fits: half circles at the ends.
        let r = round_corners(&Path::rect([0.0, 0.0], [100.0, 60.0]), 500.0);
        assert!((ink(&shape(vec![r])) - (2400.0 + std::f32::consts::PI * 900.0)).abs() < 6.0);
        let hex = regular([10.0, 10.0], [110.0, 90.0], 6, None);
        assert_eq!(hex.pts.len(), 6);
        let xs = hex.pts.iter().map(|a| a.p[0]);
        assert!(xs.clone().fold(f32::MAX, f32::min) == 10.0 && xs.fold(f32::MIN, f32::max) == 110.0);
        assert_eq!(regular([0.0, 0.0], [9.0, 9.0], 5, Some(0.4)).pts.len(), 10);
    }
}
