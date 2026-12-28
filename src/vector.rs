//! Shape layers: paths of points with curve handles, a fill and a line. What is saved is
//! the shape; the layer's pixels are worked out from it on the CPU, only as large as the
//! shape, whenever it changes.

use crate::canvas::{Canvas, IRect, Op, XMode, Xform};
use crate::gpu::{Gpu, Tex};
use crate::source::{Bytes, Source};

type P = [f32; 2];

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}
fn mul(a: P, k: f32) -> P {
    [a[0] * k, a[1] * k]
}
fn len(a: P) -> f32 {
    a[0].hypot(a[1])
}
fn lerp(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// A point of a path. `a` is the handle towards the point before, `b` towards the next;
/// both sit on the point where the path is straight or has a plain corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub p: P,
    pub a: P,
    pub b: P,
}

impl Anchor {
    pub fn corner(p: P) -> Self {
        Self { p, a: p, b: p }
    }

    pub fn has_handles(&self) -> bool {
        self.a != self.p || self.b != self.p
    }

    /// Both handles on one line through the point: the path runs through without a kink.
    pub fn smooth(&self) -> bool {
        let (u, v) = (sub(self.p, self.a), sub(self.b, self.p));
        let k = len(u) * len(v);
        k > 0.0 && u[0] * v[0] + u[1] * v[1] > 0.0 && (u[0] * v[1] - u[1] * v[0]).abs() < 0.01 * k
    }

    fn shift(&mut self, d: P) {
        (self.p, self.a, self.b) = (add(self.p, d), add(self.a, d), add(self.b, d));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub pts: Vec<Anchor>,
    pub closed: bool,
}

impl Path {
    pub fn line(a: P, b: P) -> Self {
        Self { pts: vec![Anchor::corner(a), Anchor::corner(b)], closed: false }
    }

    pub fn rect(a: P, b: P) -> Self {
        let (x0, x1, y0, y1) = (a[0].min(b[0]), a[0].max(b[0]), a[1].min(b[1]), a[1].max(b[1]));
        Self { pts: [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(Anchor::corner).to_vec(), closed: true }
    }

    pub fn ellipse(a: P, b: P) -> Self {
        let m = lerp(a, b, 0.5);
        let (rx, ry) = ((b[0] - a[0]).abs() * 0.5, (b[1] - a[1]).abs() * 0.5);
        // The handle length that makes four curves a circle.
        const K: f32 = 0.552_284_8;
        let at = |x: f32, y: f32| [m[0] + x * rx, m[1] + y * ry];
        let pts = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)].map(|(x, y): (f32, f32)| Anchor { p: at(x, y), a: at(x + y * K, y - x * K), b: at(x - y * K, y + x * K) });
        Self { pts: pts.to_vec(), closed: true }
    }

    /// Curves between points: one less than the points, or as many when closed.
    pub fn segs(&self) -> usize {
        if self.closed { self.pts.len() } else { self.pts.len().saturating_sub(1) }
    }

    pub fn seg(&self, i: usize) -> [P; 4] {
        let (s, e) = (&self.pts[i], &self.pts[(i + 1) % self.pts.len()]);
        [s.p, s.b, e.a, e.p]
    }

    /// The path as short straight lines. `r`: half the width of a line drawn along it.
    pub fn flat(&self, r: f32) -> Vec<P> {
        let mut out = Vec::with_capacity(self.pts.len() * 8);
        out.extend(self.pts.first().map(|a| a.p));
        for i in 0..self.segs() {
            let c = self.seg(i);
            if c[0] == c[1] && c[2] == c[3] {
                out.push(c[3]);
                continue;
            }
            let bend = |a: P, b: P, c: P| len([a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]]);
            let d = bend(c[0], c[1], c[2]).max(bend(c[1], c[2], c[3]));
            // Off by at most a twentieth of a pixel, also along the edge of a wide line.
            let n = (d * 15.0).sqrt().max(1.8 * (r + 1.0).sqrt()).ceil().clamp(2.0, 400.0) as usize;
            out.extend((1..=n).map(|k| point(&c, k as f32 / n as f32)));
        }
        out
    }

    /// Splits curve `i` at `t`, the shape stays the same. Returns the new point's place.
    pub fn split(&mut self, i: usize, t: f32) -> usize {
        let c = self.seg(i);
        let j = (i + 1) % self.pts.len();
        if c[0] == c[1] && c[2] == c[3] {
            self.pts.insert(i + 1, Anchor::corner(lerp(c[0], c[3], t)));
            return i + 1;
        }
        let (ab, bc, cd) = (lerp(c[0], c[1], t), lerp(c[1], c[2], t), lerp(c[2], c[3], t));
        let (l, r) = (lerp(ab, bc, t), lerp(bc, cd, t));
        self.pts[i].b = ab;
        self.pts[j].a = cd;
        self.pts.insert(i + 1, Anchor { p: lerp(l, r, t), a: l, b: r });
        i + 1
    }

    pub fn reverse(&mut self) {
        self.pts.reverse();
        self.pts.iter_mut().for_each(|p| std::mem::swap(&mut p.a, &mut p.b));
    }

    pub fn shift(&mut self, d: P) {
        self.pts.iter_mut().for_each(|p| p.shift(d));
    }
}

fn point(c: &[P; 4], t: f32) -> P {
    let s = 1.0 - t;
    let k = [s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t];
    [0, 1].map(|i| c[0][i] * k[0] + c[1][i] * k[1] + c[2][i] * k[2] + c[3][i] * k[3])
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vector {
    pub paths: Vec<Path>,
    pub fill_on: bool,
    pub fill: [f32; 3],
    pub line_on: bool,
    pub line: [f32; 3],
    /// Width of the line, drawn along the middle of the path.
    pub width: f32,
    /// Pointed corners and flat ends instead of round ones.
    pub sharp: bool,
    /// Where paths overlap an even number of times there is a hole.
    pub holes: bool,
}

impl Default for Vector {
    fn default() -> Self {
        Self { paths: Vec::new(), fill_on: false, fill: [1.0; 3], line_on: true, line: [0.0; 3], width: 4.0, sharp: false, holes: false }
    }
}

/// What a press near a shape hits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Anchor(usize, usize),
    /// The handle towards the point before, or the next one (true).
    Handle(usize, usize, bool),
    /// On the curve after point `.1`, at `.2` of its way.
    Seg(usize, usize, f32),
}

impl Vector {
    /// Moves every point through `f`; the line gets `k` times as wide.
    pub fn map(&mut self, f: &dyn Fn(P) -> P, k: f32) {
        for a in self.paths.iter_mut().flat_map(|p| &mut p.pts) {
            (a.p, a.a, a.b) = (f(a.p), f(a.a), f(a.b));
        }
        self.width *= k;
    }

    /// The nearest thing to `d` within `tol`. Handles count for the point `sel` only,
    /// the others are not shown.
    pub fn hit(&self, d: P, tol: f32, sel: Option<(usize, usize)>) -> Option<Hit> {
        if let Some(a) = sel.and_then(|(p, i)| self.paths.get(p)?.pts.get(i)) {
            let (p, i) = sel?;
            for (h, next) in [(a.b, true), (a.a, false)] {
                if h != a.p && len(sub(h, d)) <= tol {
                    return Some(Hit::Handle(p, i, next));
                }
            }
        }
        let mut best = (tol, None);
        for (p, path) in self.paths.iter().enumerate() {
            for (i, a) in path.pts.iter().enumerate() {
                let e = len(sub(a.p, d));
                if e <= best.0 {
                    best = (e, Some(Hit::Anchor(p, i)));
                }
            }
        }
        if best.1.is_some() {
            return best.1;
        }
        for (p, path) in self.paths.iter().enumerate() {
            for i in 0..path.segs() {
                let c = path.seg(i);
                let at = |t: f32| len(sub(point(&c, t), d));
                let mut t = (0..=32).map(|k| k as f32 / 32.0).min_by(|a, b| at(*a).total_cmp(&at(*b))).unwrap_or(0.0);
                let mut step = 1.0 / 64.0;
                for _ in 0..12 {
                    for u in [t - step, t + step] {
                        if (0.0..=1.0).contains(&u) && at(u) < at(t) {
                            t = u;
                        }
                    }
                    step *= 0.6;
                }
                if at(t) <= best.0 {
                    best = (at(t), Some(Hit::Seg(p, i, t)));
                }
            }
        }
        best.1
    }

    /// The edges of the filled area and of the line.
    pub(crate) fn edges(&self) -> [Edges; 2] {
        let (mut fill, mut line) = (Edges::new(self.holes), Edges::new(false));
        let r = self.width * 0.5;
        for p in &self.paths {
            if self.fill_on && p.pts.len() > 1 {
                fill.polygon(&p.flat(0.0), !self.holes);
            }
            if self.line_on && r > 0.0 {
                line.along(p, r, self.sharp);
            }
        }
        [fill, line]
    }

    /// The box around everything drawn.
    pub fn bounds(&self) -> IRect {
        let [a, b] = self.edges();
        a.bounds().union(&b.bounds())
    }

    /// The shape's pixels inside `clip` (premultiplied) and where they go, None when
    /// nothing of it shows there.
    pub fn render(&self, clip: IRect) -> Option<(IRect, Vec<u8>)> {
        let mut e = self.edges();
        let r = e[0].bounds().union(&e[1].bounds()).intersect(&clip);
        if r.is_empty() {
            return None;
        }
        let (w, h) = (r.w() as usize, r.h() as usize);
        e.iter_mut().for_each(|e| e.place(&r));
        let mut out = vec![0u8; w * h * 4];
        let band = |y0: usize, out: &mut [u8]| self.rows(&e, [0, y0], w, out);
        // Small shapes on this thread, big ones on up to four.
        let n = if w * h < 200_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4)) };
        let rows = h.div_ceil(n);
        std::thread::scope(|s| {
            let mut parts = out.chunks_mut(rows * w * 4).enumerate();
            let first = parts.next();
            for (k, part) in parts {
                let band = &band;
                s.spawn(move || band(k * rows, part));
            }
            if let Some((_, part)) = first {
                band(0, part);
            }
        });
        Some((r, out))
    }

    /// Works out the pixels of a box `w` wide with its corner at `at`, `out` has room for
    /// and holds nothing yet. The edges know their places already.
    pub(crate) fn rows(&self, e: &[Edges; 2], at: [usize; 2], w: usize, out: &mut [u8]) {
        let (fill, line) = (self.fill, self.line);
        let mut scans = e.each_ref().map(|e| Scan::new(e, at, w));
        for (k, row) in out.chunks_exact_mut(w * 4).enumerate() {
            let any = scans.each_mut().map(|s| s.row(at[1] + k));
            if any == [false; 2] {
                continue;
            }
            let (f, l) = (&scans[0].cov, &scans[1].cov);
            // Most pixels are covered like the one before: inside or outside.
            let (mut was, mut now) = ((0.0, 0.0), [0; 4]);
            for ((px, &lc), &fc) in row.as_chunks_mut::<4>().0.iter_mut().zip(l).zip(f) {
                if (lc, fc) != was {
                    was = (lc, fc);
                    let lc = lc.min(1.0);
                    let fc = fc.min(1.0) * (1.0 - lc);
                    let c = |k: usize| ((line[k] * lc + fill[k] * fc) * 255.0 + 0.5) as u8;
                    now = [c(0), c(1), c(2), ((lc + fc) * 255.0 + 0.5) as u8];
                }
                *px = now;
            }
        }
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.fill_on as u8 | (self.line_on as u8) << 1 | (self.sharp as u8) << 2 | (self.holes as u8) << 3);
        for v in self.fill.iter().chain(&self.line).chain([&self.width]) {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&(self.paths.len() as u32).to_le_bytes());
        for p in &self.paths {
            out.push(p.closed as u8);
            out.extend_from_slice(&(p.pts.len() as u32).to_le_bytes());
            for v in p.pts.iter().flat_map(|a| [a.p, a.a, a.b]).flatten() {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }

    pub(crate) fn decode(b: &mut Bytes) -> Option<Self> {
        let on = b.u8()?;
        let mut color = || Some([b.f32()?, b.f32()?, b.f32()?].map(|v| v.clamp(0.0, 1.0)));
        let (fill, line) = (color()?, color()?);
        let width = b.f32()?.clamp(0.0, 10000.0);
        let mut paths = Vec::new();
        for _ in 0..b.u32()? {
            let closed = b.u8()? != 0;
            // Reading fails at the end of the data, so a wrong count cannot ask for more.
            let mut pts = Vec::new();
            for _ in 0..b.u32()? {
                pts.push(Anchor { p: b.point()?, a: b.point()?, b: b.point()? });
            }
            paths.push(Path { pts, closed });
        }
        Some(Self { paths, fill_on: on & 1 != 0, fill, line_on: on & 2 != 0, line, width, sharp: on & 4 != 0, holes: on & 8 != 0 })
    }
}

/// One straight edge going down, `dir` says which way it was drawn.
#[derive(Clone, Copy)]
pub(crate) struct Edge {
    pub x: f32,
    pub y0: f32,
    pub y1: f32,
    /// How far x moves per pixel down.
    pub dx: f32,
    pub dir: i32,
}

pub(crate) struct Edges {
    pub v: Vec<Edge>,
    even_odd: bool,
}

impl Edges {
    fn new(even_odd: bool) -> Self {
        Self { v: Vec::new(), even_odd }
    }

    fn edge(&mut self, a: P, b: P) {
        if a[1] == b[1] {
            return;
        }
        let (s, e, dir) = if a[1] < b[1] { (a, b, 1) } else { (b, a, -1) };
        self.v.push(Edge { x: s[0], y0: s[1], y1: e[1], dx: (e[0] - s[0]) / (e[1] - s[1]), dir });
    }

    /// Adds a closed outline. `turn`: always the same way round, so that overlapping
    /// ones join instead of cancelling out.
    fn polygon(&mut self, p: &[P], turn: bool) {
        let n = p.len();
        let area: f32 = (0..n).map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1]).sum();
        for i in 0..n {
            let (a, b) = (p[i], p[(i + 1) % n]);
            if turn && area < 0.0 { self.edge(b, a) } else { self.edge(a, b) }
        }
    }

    /// The line along a path, `r` to both sides: a box for every piece, and a piece of
    /// round or pointed corner where two of them meet. Along a curve the boxes grow
    /// together to one outline, which leaves far fewer edges to look at.
    fn along(&mut self, path: &Path, r: f32, sharp: bool) {
        let mut p = path.flat(r);
        p.dedup_by(|a, b| len(sub(*a, *b)) < 1e-3);
        if path.closed && p.len() > 2 && len(sub(p[0], p[p.len() - 1])) < 1e-3 {
            p.pop();
        }
        let n = p.len();
        if n < 2 {
            if let Some(&c) = p.first().filter(|_| !sharp) {
                self.fan(c, [r, 0.0], std::f32::consts::TAU);
            }
            return;
        }
        let closed = path.closed && n > 2;
        // Towards the right of every piece, as long as the line is wide.
        let side: Vec<P> = (0..if closed { n } else { n - 1 })
            .map(|i| {
                let d = sub(p[(i + 1) % n], p[i]);
                let k = r / len(d);
                [-d[1] * k, d[0] * k]
            })
            .collect();
        let long = |i: usize| len(sub(p[(i + 1) % n], p[i]));
        for (i, &s) in side.iter().enumerate() {
            let (a, b) = (p[i], p[(i + 1) % n]);
            // The same way round as `polygon` turns things.
            self.edge(add(b, s), add(a, s));
            self.edge(sub(a, s), sub(b, s));
        }
        for i in if closed { 0..n } else { 1..n - 1 } {
            let before = (i + side.len() - 1) % side.len();
            let (c, s, t) = (p[i], side[before], side[i]);
            let (dot, cross) = ((s[0] * t[0] + s[1] * t[1]) / (r * r), (s[0] * t[1] - s[1] * t[0]) / (r * r));
            if dot > 0.98 && r * cross.abs() * 1.01 < long(before).min(long(i)) {
                self.edge(add(c, t), add(c, s));
                self.edge(sub(c, s), sub(c, t));
            } else {
                self.edge(sub(c, s), add(c, s));
                self.edge(add(c, t), sub(c, t));
                self.join(c, s, t, sharp);
            }
        }
        if !closed {
            let (a, b) = (side[0], side[n - 2]);
            self.edge(add(p[0], a), sub(p[0], a));
            self.edge(sub(p[n - 1], b), add(p[n - 1], b));
        }
        if !closed && !sharp {
            let half = std::f32::consts::PI;
            self.fan(p[0], side[0], half);
            self.fan(p[n - 1], mul(side[n - 2], -1.0), half);
        }
    }

    fn join(&mut self, c: P, s: P, t: P, sharp: bool) {
        let rr = s[0] * s[0] + s[1] * s[1];
        let (dot, cross) = ((s[0] * t[0] + s[1] * t[1]) / rr, (s[0] * t[1] - s[1] * t[0]) / rr);
        // The gap opens on the outside of the bend.
        let (a, b) = if cross > 0.0 { (mul(s, -1.0), mul(t, -1.0)) } else { (s, t) };
        if dot > 0.98 {
            self.polygon(&[c, add(c, a), add(c, b)], true);
        } else if !sharp {
            self.fan(c, a, cross.atan2(dot));
        } else if dot > -0.98 {
            // Up to ten times as long as the line is wide.
            let tip = mul(add(a, b), 1.0 / (1.0 + dot));
            self.polygon(&[c, add(c, a), add(c, tip), add(c, b)], true);
        } else {
            self.polygon(&[c, add(c, a), add(c, b)], true);
        }
    }

    /// A piece of a disc around `c`, from the direction `v` on for `angle`.
    fn fan(&mut self, c: P, v: P, angle: f32) {
        let r = len(v);
        let n = (angle.abs() * 3.0 * (r + 1.0).sqrt() / 1.57).ceil().max(2.0) as usize;
        let mut poly = Vec::with_capacity(n + 2);
        if angle.abs() < 6.0 {
            poly.push(c);
        }
        poly.extend((0..=n).map(|k| {
            let (s, co) = (angle * k as f32 / n as f32).sin_cos();
            [c[0] + v[0] * co - v[1] * s, c[1] + v[0] * s + v[1] * co]
        }));
        self.polygon(&poly, true);
    }

    pub fn bounds(&self) -> IRect {
        let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
        for e in &self.v {
            let x1 = e.x + e.dx * (e.y1 - e.y0);
            a = [a[0].min(e.x).min(x1), a[1].min(e.y0)];
            b = [b[0].max(e.x).max(x1), b[1].max(e.y1)];
        }
        if self.v.is_empty() {
            return IRect::EMPTY;
        }
        IRect::new(a[0].floor() as i32, a[1].floor() as i32, b[0].ceil() as i32, b[1].ceil() as i32)
    }

    /// Counts from the corner of `r` from now on, in order from top to bottom.
    pub fn place(&mut self, r: &IRect) {
        let h = r.h() as f32;
        for e in &mut self.v {
            (e.x, e.y0, e.y1) = (e.x - r.x0 as f32, e.y0 - r.y0 as f32, e.y1 - r.y0 as f32);
        }
        self.v.retain(|e| e.y1 > 0.0 && e.y0 < h);
        self.v.sort_unstable_by(|a, b| a.y0.total_cmp(&b.y0));
    }
}

/// Lines looked at per pixel row; along them the cover is exact.
const SUB: usize = 16;

/// Goes through the edges row by row and works out how much of every pixel is covered.
struct Scan<'a> {
    e: &'a Edges,
    /// Where the row starts.
    x0: f32,
    /// Edges left of every row: they only turn the count.
    left: Vec<Edge>,
    next: usize,
    live: Vec<Edge>,
    cross: Vec<(f32, i32)>,
    cov: Vec<f32>,
}

impl<'a> Scan<'a> {
    fn new(e: &'a Edges, [x0, y0]: [usize; 2], w: usize) -> Self {
        let next = e.v.partition_point(|e| e.y0 < y0 as f32);
        let mut s = Self { e, x0: x0 as f32, left: Vec::new(), next, live: Vec::new(), cross: Vec::new(), cov: vec![0.0; w + 2] };
        e.v[..next].iter().filter(|e| e.y1 > y0 as f32).for_each(|e| s.add(*e));
        s
    }

    /// Takes in an edge that begins; one right of every row changes nothing.
    fn add(&mut self, e: Edge) {
        let (a, b) = (e.x - self.x0, e.x + (e.y1 - e.y0) * e.dx - self.x0);
        if a.max(b) <= 0.0 {
            self.left.push(e);
        } else if a.min(b) < (self.cov.len() - 2) as f32 {
            self.live.push(e);
        }
    }

    /// Fills `cov` for row `y`. False when nothing is there.
    fn row(&mut self, y: usize) -> bool {
        let (top, w) = (y as f32, self.cov.len() - 2);
        while let Some(e) = self.e.v.get(self.next).filter(|e| e.y0 < top + 1.0) {
            self.add(*e);
            self.next += 1;
        }
        self.live.retain(|e| e.y1 > top);
        self.left.retain(|e| e.y1 > top);
        self.cov.fill(0.0);
        if self.live.is_empty() && self.left.is_empty() {
            return false;
        }
        const K: f32 = 1.0 / SUB as f32;
        let at = |k: usize| top + (k as f32 + 0.5) * K;
        // The count at the row's start for every sub-line. Most edges go right through.
        let (mut all, mut some) = (0, [0; SUB]);
        for e in &self.left {
            if e.y0 <= at(0) && at(SUB - 1) < e.y1 {
                all += e.dir;
            } else {
                some.iter_mut().enumerate().filter(|(k, _)| e.y0 <= at(*k) && at(*k) < e.y1).for_each(|(_, n)| *n += e.dir);
            }
        }
        for (k, some) in some.into_iter().enumerate() {
            let sy = at(k);
            self.cross.clear();
            let mut wind = all + some;
            if self.e.even_odd {
                wind &= 1;
            }
            for e in self.live.iter().filter(|e| e.y0 <= sy && sy < e.y1) {
                let x = e.x + (sy - e.y0) * e.dx - self.x0;
                if x <= 0.0 {
                    // Left of the row it only counts, in any order.
                    wind = if self.e.even_odd { wind ^ 1 } else { wind + e.dir };
                } else if x < w as f32 {
                    self.cross.push((x, e.dir));
                }
            }
            self.cross.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            if wind != 0 {
                self.cov[0] += K;
            }
            for &(x, dir) in &self.cross {
                let was = wind != 0;
                wind = if self.e.even_odd { wind ^ 1 } else { wind + dir };
                if was != (wind != 0) {
                    // Everything right of x counts (or stops to): the sum below spreads it.
                    let i = x as usize;
                    let (s, f) = (if was { -K } else { K }, x - i as f32);
                    self.cov[i] += s * (1.0 - f);
                    self.cov[i + 1] += s * f;
                }
            }
        }
        let mut sum = 0.0;
        for v in &mut self.cov {
            sum += *v;
            // Rounding must not leave a haze behind, nor make a full cover uneven.
            *v = if sum < 1e-4 { 0.0 } else if sum > 0.9999 { 1.0 } else { sum };
        }
        true
    }
}

impl Canvas {
    pub fn active_vector(&self) -> Option<&Vector> {
        match self.active_source() {
            Some(Source::Vector(v)) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn draw_vector(&self, gpu: &Gpu, v: &Vector, clip: IRect) -> (Tex, [i32; 2]) {
        let Some((r, px)) = v.render(clip) else {
            let tex = Tex::layer(&gpu.device, "layer", 1, 1, self.depth);
            gpu.write_raw(&tex.texture, 0, 0, 1, 1, &[0; 16][..self.depth.bytes()]);
            return (tex, [0, 0]);
        };
        let tex = Tex::layer(&gpu.device, "layer", r.w(), r.h(), self.depth);
        gpu.write_raw(&tex.texture, 0, 0, r.w(), r.h(), &crate::depth::Depth::U8.converted(px, self.depth));
        (tex, [r.x0, r.y0])
    }

    /// Draws shape layer `i` anew. Returns the pixels it had.
    pub(crate) fn redraw_vector(&mut self, gpu: &Gpu, i: usize) -> Option<(Tex, [i32; 2])> {
        let Some(Source::Vector(v)) = self.layers.get(i)?.source.as_deref() else { return None };
        let t = self.draw_vector(gpu, v, self.full());
        Some(self.swap_pixels(gpu, i, t))
    }

    /// A new shape layer, as one history step.
    pub fn add_vector(&mut self, gpu: &Gpu, v: Vector) -> u64 {
        let name = self.unique_name("Shape");
        let i = self.add_in_slot(gpu, &name);
        let t = self.draw_vector(gpu, &v, self.full());
        self.swap_pixels(gpu, i, t);
        self.layers[i].source = Some(Box::new(Source::Vector(v)));
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("New shape layer", vec![Op::Remove { id }]);
        id
    }

    /// Starts a free transform of the active shape layer with all of the shape, also what
    /// is outside the canvas.
    pub fn begin_vector_transform(&mut self, gpu: &mut Gpu) -> bool {
        if self.xform.is_some() || self.stroke_active() || self.active_hidden() {
            return false;
        }
        let Some(v) = self.active_vector() else { return false };
        let (w, h) = (self.w as i32, self.h as i32);
        let big = gpu.max_tex as i32;
        let clip = IRect::new((-w).max(-big / 3), (-h).max(-big / 3), (2 * w).min(big / 3 * 2), (2 * h).min(big / 3 * 2));
        let r = v.bounds().intersect(&clip);
        if r.is_empty() {
            return false;
        }
        let (src, o) = self.draw_vector(gpu, v, clip);
        let rect = IRect::new(o[0], o[1], o[0] + src.w as i32, o[1] + src.h as i32);
        let id = self.layers[self.active].id;
        self.xform = Some(Xform::of_shape(id, src, rect));
        self.start_preview(gpu, id);
        true
    }

    /// Ends a transform of a shape layer: its points move, and it is drawn from them.
    pub(crate) fn apply_vector_transform(&mut self, gpu: &Gpu, x: Xform) {
        let Some(i) = self.index_of(x.layer).filter(|_| !x.identity()) else { return };
        let Some(Source::Vector(v)) = self.layers[i].source.as_deref() else { return };
        let v = x.vector(v);
        let t = self.draw_vector(gpu, &v, self.full());
        if let Some(op) = self.swap_source(gpu, x.layer, Some(Box::new(Source::Vector(v))), Some(t)) {
            self.push_history("Transform", vec![op]);
        }
    }
}

impl Xform {
    /// The shape after the transform.
    pub(crate) fn vector(&self, v: &Vector) -> Vector {
        let (x, mut v) = (self, v.clone());
        let k = x.growth();
        if x.mode == XMode::Free {
            v.map(&|p| x.forward(p), k);
        } else {
            for p in &mut v.paths {
                // A bent curve needs more points to follow; straight lines stay straight
                // in perspective.
                for s in (0..p.segs()).rev() {
                    let c = p.seg(s);
                    if x.mode == XMode::Warp || c[0] != c[1] || c[2] != c[3] {
                        if c[0] == c[1] && c[2] == c[3] {
                            let n = p.pts.len();
                            p.pts[s].b = lerp(c[0], c[3], 1.0 / 3.0);
                            p.pts[(s + 1) % n].a = lerp(c[0], c[3], 2.0 / 3.0);
                        }
                        p.split(s, 0.5);
                        p.split(s + 1, 0.5);
                        p.split(s, 0.5);
                    }
                }
                for a in &mut p.pts {
                    // A handle shows a direction: it follows the transform at its point.
                    let q = x.forward(a.p);
                    let turn = |h: P| if h == a.p { q } else { add(q, mul(sub(x.forward(lerp(a.p, h, 0.25)), q), 4.0)) };
                    *a = Anchor { p: q, a: turn(a.a), b: turn(a.b) };
                }
            }
            v.width *= k;
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: IRect = IRect { x0: 0, y0: 0, x1: 200, y1: 200 };

    fn shape(paths: Vec<Path>) -> Vector {
        Vector { paths, fill_on: true, line_on: false, ..Default::default() }
    }

    fn area(v: &Vector) -> f32 {
        v.render(ALL).map_or(0.0, |(_, px)| px.chunks_exact(4).map(|p| p[3] as f32 / 255.0).sum())
    }

    #[test]
    fn covers_are_exact() {
        let v = shape(vec![Path::rect([10.25, 20.5], [50.75, 60.0])]);
        let (r, px) = v.render(ALL).unwrap();
        assert_eq!((r.x0, r.y0, r.x1, r.y1), (10, 20, 51, 60));
        assert_eq!([px[3], px[7], px[41 * 4 + 3], px[41 * 4 + 7]], [96, 128, 191, 255]);
        let c = shape(vec![Path::ellipse([20.0, 20.0], [180.0, 180.0])]);
        let want = std::f32::consts::PI * 6400.0;
        assert!((area(&c) - want).abs() < want * 0.001, "{} {want}", area(&c));
    }

    #[test]
    fn overlaps_join_or_cut() {
        let (a, mut b) = (Path::rect([10.0, 10.0], [110.0, 110.0]), Path::rect([40.0, 40.0], [80.0, 80.0]));
        b.reverse();
        let mut v = shape(vec![a, b]);
        assert_eq!(area(&v), 10000.0);
        v.holes = true;
        assert_eq!(area(&v), 8400.0);
    }

    #[test]
    fn lines_have_their_width_corners_and_ends() {
        let mut v = Vector { width: 10.0, sharp: true, paths: vec![Path::line([20.0, 50.0], [120.0, 50.0])], ..Default::default() };
        assert!((area(&v) - 1000.0).abs() < 1.0);
        v.sharp = false;
        let cap = std::f32::consts::PI * 25.0;
        assert!((area(&v) - 1000.0 - cap).abs() < 1.0, "{}", area(&v));
        v.paths = vec![Path::rect([50.0, 50.0], [150.0, 150.0])];
        assert!((area(&v) - (110.0 * 110.0 - 90.0 * 90.0 - 100.0 + cap)).abs() < 1.5, "{}", area(&v));
        v.sharp = true;
        assert!((area(&v) - (110.0 * 110.0 - 90.0 * 90.0)).abs() < 1.0, "{}", area(&v));
        // A ring: no seams, bumps or gaps where its many pieces meet.
        v.paths = vec![Path::ellipse([30.0, 30.0], [170.0, 170.0])];
        let want = std::f32::consts::PI * (75.0f32.powi(2) - 65.0f32.powi(2));
        assert!((area(&v) - want).abs() < want * 0.002, "{} {want}", area(&v));
        let (r, px) = v.render(ALL).unwrap();
        for (k, p) in px.chunks_exact(4).enumerate() {
            let (x, y) = (r.x0 as f32 + (k % r.w() as usize) as f32 - 99.5, r.y0 as f32 + (k / r.w() as usize) as f32 - 99.5);
            let d = (5.0 - (x.hypot(y) - 70.0).abs() + 0.5).clamp(0.0, 1.0) * 255.0;
            assert!((p[3] as f32 - d).abs() < 40.0, "{x} {y} {} {d}", p[3]);
        }
    }

    #[test]
    fn tight_curves_are_covered_everywhere() {
        // Bends tighter than the line is wide, a loop and a point of return.
        let p = Path {
            pts: vec![
                Anchor { p: [40.0, 60.0], a: [40.0, 60.0], b: [200.0, 40.0] },
                Anchor { p: [60.0, 90.0], a: [180.0, 95.0], b: [-20.0, 85.0] },
                Anchor { p: [150.0, 150.0], a: [30.0, 170.0], b: [240.0, 135.0] },
                Anchor { p: [120.0, 140.0], a: [90.0, 220.0], b: [120.0, 140.0] },
            ],
            closed: false,
        };
        for closed in [false, true] {
            let v = Vector { width: 30.0, paths: vec![Path { closed, ..p.clone() }], ..Default::default() };
            let line = v.paths[0].flat(15.0);
            let away = |q: P| {
                line.windows(2).fold(f32::MAX, |m, w| {
                    let (d, e) = (sub(w[1], w[0]), sub(q, w[0]));
                    let t = ((e[0] * d[0] + e[1] * d[1]) / (d[0] * d[0] + d[1] * d[1]).max(1e-9)).clamp(0.0, 1.0);
                    m.min(len(sub(e, mul(d, t))))
                })
            };
            let (r, px) = v.render(ALL).unwrap();
            for (k, p) in px.chunks_exact(4).enumerate() {
                let q = [r.x0 as f32 + (k % r.w() as usize) as f32 + 0.5, r.y0 as f32 + (k / r.w() as usize) as f32 + 0.5];
                let d = away(q);
                assert!(p[3] == 255 || d > 14.0, "hole at {q:?}, {d} from the path: {}", p[3]);
                assert!(p[3] == 0 || d < 16.0, "bump at {q:?}, {d} from the path: {}", p[3]);
            }
        }
    }

    #[test]
    fn splitting_keeps_the_shape() {
        let mut p = Path::ellipse([20.0, 30.0], [180.0, 150.0]);
        let before = area(&shape(vec![p.clone()]));
        assert_eq!(p.split(3, 0.3), 4);
        assert_eq!(p.split(1, 0.7), 2);
        assert_eq!(p.pts.len(), 6);
        assert!((area(&shape(vec![p.clone()])) - before).abs() < 1.0);
        assert!(p.pts[2].smooth() && !Anchor::corner([1.0, 1.0]).smooth());
    }

    #[test]
    fn finds_what_is_near() {
        let v = shape(vec![Path::ellipse([20.0, 20.0], [180.0, 180.0])]);
        assert_eq!(v.hit([101.0, 21.0], 5.0, None), Some(Hit::Anchor(0, 0)));
        let h = v.paths[0].pts[1].b;
        assert_eq!(v.hit(h, 5.0, Some((0, 1))), Some(Hit::Handle(0, 1, true)));
        assert_eq!(v.hit(h, 5.0, None), None);
        let s = 100.0 + 80.0 * 0.5f32.sqrt();
        assert!(matches!(v.hit([s, s], 2.0, None), Some(Hit::Seg(0, 1, t)) if (t - 0.5).abs() < 0.01));
        assert_eq!(v.hit([100.0, 100.0], 5.0, None), None);
    }

    #[test]
    fn saving_survives_damage() {
        let v = Vector { paths: vec![Path::ellipse([0.0, 0.0], [9.0, 5.0]), Path::line([1.0, 2.0], [3.0, -4.0])], fill_on: true, holes: true, width: 2.5, ..Default::default() };
        let b = Source::Vector(v.clone()).encode();
        assert_eq!(Source::decode(&b), Some(Source::Vector(v)));
        for k in 0..b.len() {
            assert_eq!(Source::decode(&b[..k]), None);
        }
    }
}
