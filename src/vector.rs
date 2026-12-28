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
    /// How wide the line is here, 1 is the shape's own width.
    pub w: f32,
}

impl Anchor {
    pub fn corner(p: P) -> Self {
        Self { p, a: p, b: p, w: 1.0 }
    }

    pub fn curve(p: P, a: P, b: P) -> Self {
        Self { p, a, b, w: 1.0 }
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
        let pts = [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)].map(|(x, y): (f32, f32)| Anchor::curve(at(x, y), at(x + y * K, y - x * K), at(x - y * K, y + x * K)));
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
        self.walk(r, &mut |_, _, p| out.push(p));
        out
    }

    /// The points of `flat` one by one, each with the curve it lies on and how far along.
    pub fn walk(&self, r: f32, f: &mut dyn FnMut(usize, f32, P)) {
        if let Some(a) = self.pts.first() {
            f(0, 0.0, a.p);
        }
        for i in 0..self.segs() {
            let c = self.seg(i);
            if c[0] == c[1] && c[2] == c[3] {
                f(i, 1.0, c[3]);
                continue;
            }
            let bend = |a: P, b: P, c: P| len([a[0] - 2.0 * b[0] + c[0], a[1] - 2.0 * b[1] + c[1]]);
            let d = bend(c[0], c[1], c[2]).max(bend(c[1], c[2], c[3]));
            // Off by at most a twentieth of a pixel, also along the edge of a wide line.
            let n = (d * 15.0).sqrt().max(1.8 * (r + 1.0).sqrt()).ceil().clamp(2.0, 400.0) as usize;
            (1..=n).map(|k| k as f32 / n as f32).for_each(|t| f(i, t, point(&c, t)));
        }
    }

    /// The points of `flat` with how wide the line is there.
    fn flat_wide(&self, r: f32) -> Vec<(P, f32)> {
        let mut out = Vec::with_capacity(self.pts.len() * 8);
        let n = self.pts.len();
        let even = self.pts.iter().all(|a| a.w == 1.0);
        self.walk(r, &mut |i, t, p| {
            let w = if even { 1.0 } else { self.pts[i].w + (self.pts[(i + 1) % n].w - self.pts[i].w) * t };
            out.push((p, w));
        });
        out
    }

    /// Length of the path, measured along its straight pieces.
    pub fn length(&self) -> f32 {
        self.flat(0.0).windows(2).map(|w| len(sub(w[1], w[0]))).sum()
    }

    /// Splits curve `i` at `t`, the shape stays the same. Returns the new point's place.
    pub fn split(&mut self, i: usize, t: f32) -> usize {
        let c = self.seg(i);
        let j = (i + 1) % self.pts.len();
        let w = self.pts[i].w + (self.pts[j].w - self.pts[i].w) * t;
        if c[0] == c[1] && c[2] == c[3] {
            self.pts.insert(i + 1, Anchor { w, ..Anchor::corner(lerp(c[0], c[3], t)) });
            return i + 1;
        }
        let (ab, bc, cd) = (lerp(c[0], c[1], t), lerp(c[1], c[2], t), lerp(c[2], c[3], t));
        let (l, r) = (lerp(ab, bc, t), lerp(bc, cd, t));
        self.pts[i].b = ab;
        self.pts[j].a = cd;
        self.pts.insert(i + 1, Anchor { p: lerp(l, r, t), a: l, b: r, w });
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

pub(crate) fn point(c: &[P; 4], t: f32) -> P {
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
    /// Holes are where outlines run the other way round instead (letters, and what the
    /// path operations make). Only with `holes`.
    pub wind: bool,
    /// Ends of the line: 0 as `sharp` says, 1 round, 2 flat, 3 square.
    pub cap: u8,
    /// Dash and gap, in widths of the line. No gap: one line all along.
    pub dash: [f32; 2],
    /// An arrow at the start and at the end.
    pub tips: [bool; 2],
    /// The area of a comic panel: what is above it in its group shows only inside.
    pub panel: bool,
}

/// Names of `Vector::cap`.
pub const CAPS: [&str; 4] = ["Automatic", "Round", "Flat", "Square"];
/// Length and half the breadth of an arrow, in widths of the line.
const TIP: [f32; 2] = [3.6, 1.7];

impl Default for Vector {
    fn default() -> Self {
        Self { paths: Vec::new(), fill_on: false, fill: [1.0; 3], line_on: true, line: [0.0; 3], width: 4.0, sharp: false, holes: false, wind: false, cap: 0, dash: [0.0; 2], tips: [false; 2], panel: false }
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
        let (mut fill, mut line) = (Edges::new(self.holes && !self.wind), Edges::new(false));
        let r = self.width * 0.5;
        for p in &self.paths {
            if self.fill_on && p.pts.len() > 1 {
                fill.polygon(&p.flat(0.0), !self.holes);
            }
            if self.line_on && r > 0.0 {
                line.along(p, r, self);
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
        render_all(std::slice::from_ref(self), clip)
    }

    /// Works out the pixels of a box `w` wide with its corner at `at`, `out` has room for
    /// and holds nothing yet. The edges know their places already.
    pub(crate) fn rows(&self, e: &[Edges; 2], at: [usize; 2], w: usize, out: &mut [u8]) {
        self.paint::<false>(e, at, w, out);
    }

    /// `rows`, or with `OVER` on top of what `out` holds already.
    fn paint<const OVER: bool>(&self, e: &[Edges; 2], at: [usize; 2], w: usize, out: &mut [u8]) {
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
                if !OVER || now[3] == 255 || (px[3] == 0 && now[3] > 0) {
                    *px = now;
                } else if now[3] > 0 {
                    let k = 255 - now[3] as u32;
                    (0..4).for_each(|c| px[c] = (now[c] as u32 + (px[c] as u32 * k + 127) / 255).min(255) as u8);
                }
            }
        }
    }

    /// Whether anything is set that versions before 0.4 did not have. They skip it, and
    /// still find everything else.
    fn more(&self) -> bool {
        self.cap != 0 || self.dash[1] > 0.0 || self.tips != [false; 2] || self.panel || self.paths.iter().flat_map(|p| &p.pts).any(|a| a.w != 1.0)
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        let more = self.more();
        out.push(self.fill_on as u8 | (self.line_on as u8) << 1 | (self.sharp as u8) << 2 | (self.holes as u8) << 3 | (self.wind as u8) << 4 | (more as u8) << 5);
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
        if more {
            out.extend_from_slice(&[self.cap, self.tips[0] as u8 | (self.tips[1] as u8) << 1 | (self.panel as u8) << 2]);
            for v in self.dash.iter().chain(self.paths.iter().flat_map(|p| &p.pts).map(|a| &a.w)) {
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
                pts.push(Anchor::curve(b.point()?, b.point()?, b.point()?));
            }
            paths.push(Path { pts, closed });
        }
        let mut v = Self { paths, fill_on: on & 1 != 0, fill, line_on: on & 2 != 0, line, width, sharp: on & 4 != 0, holes: on & 8 != 0, wind: on & 16 != 0, ..Default::default() };
        if on & 32 != 0 {
            v.cap = b.u8()?.min(3);
            let tips = b.u8()?;
            (v.tips, v.panel) = ([tips & 1 != 0, tips & 2 != 0], tips & 4 != 0);
            v.dash = [b.f32()?.clamp(0.0, 1000.0), b.f32()?.clamp(0.0, 1000.0)];
            for a in v.paths.iter_mut().flat_map(|p| &mut p.pts) {
                a.w = b.f32()?.clamp(0.0, 100.0);
            }
        }
        Some(v)
    }
}

/// The pixels of several shapes on top of each other inside `clip` (premultiplied) and
/// where they go, None when nothing of them shows there.
pub(crate) fn render_all(parts: &[Vector], clip: IRect) -> Option<(IRect, Vec<u8>)> {
    let mut e: Vec<[Edges; 2]> = parts.iter().map(|v| v.edges()).collect();
    let r = e.iter().flatten().fold(IRect::EMPTY, |r, e| r.union(&e.bounds())).intersect(&clip);
    if r.is_empty() {
        return None;
    }
    let (w, h) = (r.w() as usize, r.h() as usize);
    e.iter_mut().flatten().for_each(|e| e.place(&r));
    let mut out = vec![0u8; w * h * 4];
    let band = |y0: usize, out: &mut [u8]| {
        for (k, (v, e)) in parts.iter().zip(&e).enumerate() {
            if k == 0 { v.paint::<false>(e, [0, y0], w, out) } else { v.paint::<true>(e, [0, y0], w, out) }
        }
    };
    // Small shapes on this thread, big ones on up to four.
    let n = if w * h < 200_000 { 1 } else { std::thread::available_parallelism().map_or(1, |n| n.get().clamp(1, 4)) };
    let rows = h.div_ceil(n);
    std::thread::scope(|s| {
        let mut chunks = out.chunks_mut(rows * w * 4).enumerate();
        let first = chunks.next();
        for (k, part) in chunks {
            let band = &band;
            s.spawn(move || band(k * rows, part));
        }
        if let Some((_, part)) = first {
            band(0, part);
        }
    });
    Some((r, out))
}

/// Cuts `cut` off the start of a line.
fn shorten(p: &mut Vec<(P, f32)>, mut cut: f32) {
    while p.len() > 1 && cut > 0.0 {
        let l = len(sub(p[1].0, p[0].0));
        if l > cut {
            let t = cut / l;
            p[0] = (lerp(p[0].0, p[1].0, t), p[0].1 + (p[1].1 - p[0].1) * t);
            return;
        }
        cut -= l;
        p.remove(0);
    }
}

/// The dashes of a line: `on` long with `off` between them. A closed line gets a whole
/// number of them, so that no short one is left where it meets itself.
fn dashes(p: &[(P, f32)], closed: bool, on: f32, off: f32) -> Vec<Vec<(P, f32)>> {
    let total: f32 = p.windows(2).map(|w| len(sub(w[1].0, w[0].0))).sum();
    let mut out: Vec<Vec<(P, f32)>> = Vec::new();
    // Never more than a picture can show.
    let least = total / 20000.0;
    let (mut on, mut off) = (on.max(0.0), off.max(1e-3));
    if on + off < least {
        (on, off) = (least * 0.5, least * 0.5);
    }
    if closed && total > 0.0 {
        let n = (total / (on + off)).round().max(1.0);
        let k = total / n / (on + off);
        (on, off) = (on * k, off * k);
    }
    let (mut left, mut drawing) = (on, true);
    let mut now: Vec<(P, f32)> = p.first().copied().into_iter().collect();
    for w in p.windows(2) {
        let l = len(sub(w[1].0, w[0].0));
        let mut done = 0.0;
        while l - done > left {
            done += left;
            let t = done / l;
            let at = (lerp(w[0].0, w[1].0, t), w[0].1 + (w[1].1 - w[0].1) * t);
            if drawing {
                now.push(at);
                out.push(std::mem::take(&mut now));
            } else {
                now = vec![at];
            }
            drawing = !drawing;
            left = if drawing { on } else { off };
        }
        left -= l - done;
        if drawing {
            now.push(w[1]);
        }
    }
    // What is left of the last gap or dash of a closed line is only a rounding error.
    if drawing && now.len() > 1 && !(closed && left > on * 0.99) {
        out.push(now);
    }
    out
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
    fn along(&mut self, path: &Path, r: f32, look: &Vector) {
        let cap = match (look.cap, look.sharp) {
            (0, sharp) => 1 + sharp as u8,
            (c, _) => c,
        };
        let plain = look.dash[1] <= 0.0 && look.tips == [false; 2];
        if plain && path.pts.iter().all(|a| a.w == 1.0) {
            return self.even(path.flat(r), path.closed, r, look.sharp, cap);
        }
        let mut p = path.flat_wide(r);
        let shut = path.closed && p.len() > 2;
        if !shut {
            for (k, _) in look.tips.iter().enumerate().filter(|t| *t.1) {
                if k == 1 {
                    p.reverse();
                }
                self.arrow(&mut p, r * 2.0);
                if k == 1 {
                    p.reverse();
                }
            }
        }
        if look.dash[1] <= 0.0 {
            return self.varied(p, shut, r, look.sharp, cap);
        }
        for d in dashes(&p, shut, look.dash[0] * r * 2.0, look.dash[1] * r * 2.0) {
            self.varied(d, false, r, look.sharp, cap);
        }
    }

    /// An arrow at the start of a line, which begins inside it from then on.
    fn arrow(&mut self, p: &mut Vec<(P, f32)>, width: f32) {
        let Some(&(tip, w)) = p.first() else { return };
        let (l, b) = (TIP[0] * width * w, TIP[1] * width * w);
        let last = p.last().map_or(tip, |q| q.0);
        shorten(p, l * 0.9);
        let foot = p.first().map_or(last, |q| q.0);
        let d = sub(tip, foot);
        let k = len(d);
        if k < 1e-3 || l < 1e-3 {
            return;
        }
        let d = mul(d, 1.0 / k);
        let base = sub(tip, mul(d, l));
        let side = [-d[1] * b, d[0] * b];
        self.polygon(&[tip, add(base, side), sub(base, side)], true);
    }

    /// A line as wide as every point of it says, `r` times that to both sides.
    fn varied(&mut self, mut p: Vec<(P, f32)>, closed: bool, r: f32, sharp: bool, cap: u8) {
        if p.iter().all(|q| q.1 == 1.0) {
            return self.even(p.into_iter().map(|q| q.0).collect(), closed, r, sharp, cap);
        }
        p.dedup_by(|a, b| len(sub(a.0, b.0)) < 1e-3);
        if closed && p.len() > 2 && len(sub(p[0].0, p[p.len() - 1].0)) < 1e-3 {
            p.pop();
        }
        let n = p.len();
        if n < 2 {
            if let Some(&(c, w)) = p.first().filter(|q| cap == 1 && q.1 > 0.0) {
                self.fan(c, [r * w, 0.0], std::f32::consts::TAU);
            }
            return;
        }
        let closed = closed && n > 2;
        let side: Vec<P> = (0..if closed { n } else { n - 1 })
            .map(|i| {
                let d = sub(p[(i + 1) % n].0, p[i].0);
                let k = r / len(d);
                [-d[1] * k, d[0] * k]
            })
            .collect();
        for (i, &s) in side.iter().enumerate() {
            let ((a, v), (b, w)) = (p[i], p[(i + 1) % n]);
            let (s, t) = (mul(s, v), mul(s, w));
            self.polygon(&[add(a, s), add(b, t), sub(b, t), sub(a, s)], true);
        }
        for i in if closed { 0..n } else { 1..n - 1 } {
            let (c, w) = p[i];
            if r * w > 1e-3 {
                self.join(c, mul(side[(i + side.len() - 1) % side.len()], w), mul(side[i], w), sharp);
            }
        }
        if !closed {
            for (end, s) in [(p[0], side[0]), (p[n - 1], mul(side[n - 2], -1.0))] {
                let (c, s) = (end.0, mul(s, end.1));
                if len(s) < 1e-3 {
                    continue;
                }
                match cap {
                    1 => self.fan(c, s, std::f32::consts::PI),
                    3 => {
                        let out = [-s[1], s[0]];
                        self.polygon(&[add(c, s), add(add(c, s), out), add(sub(c, s), out), sub(c, s)], true);
                    }
                    _ => {}
                }
            }
        }
    }

    fn even(&mut self, mut p: Vec<P>, closed: bool, r: f32, sharp: bool, cap: u8) {
        p.dedup_by(|a, b| len(sub(*a, *b)) < 1e-3);
        if closed && p.len() > 2 && len(sub(p[0], p[p.len() - 1])) < 1e-3 {
            p.pop();
        }
        let n = p.len();
        if n < 2 {
            if let Some(&c) = p.first().filter(|_| cap == 1) {
                self.fan(c, [r, 0.0], std::f32::consts::TAU);
            }
            return;
        }
        let closed = closed && n > 2;
        if cap == 3 && !closed {
            // Square ends: the line goes on for half its width.
            let (a, b) = (sub(p[0], p[1]), sub(p[n - 1], p[n - 2]));
            (p[0], p[n - 1]) = (add(p[0], mul(a, r / len(a))), add(p[n - 1], mul(b, r / len(b))));
        }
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
        if !closed && cap == 1 {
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
        self.drawn_tex(gpu, v.render(clip))
    }

    /// The pixels of a shape, a text or lines as a texture.
    pub(crate) fn draw_source(&self, gpu: &Gpu, s: &Source, clip: IRect) -> (Tex, [i32; 2]) {
        self.drawn_tex(gpu, s.drawn(clip))
    }

    pub(crate) fn drawn_tex(&self, gpu: &Gpu, px: Option<(IRect, Vec<u8>)>) -> (Tex, [i32; 2]) {
        let Some((r, px)) = px else {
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

    /// Draws layer `i` anew from its source. Returns the pixels it had.
    pub(crate) fn redraw_source(&mut self, gpu: &Gpu, i: usize) -> Option<(Tex, [i32; 2])> {
        let s = self.layers.get(i)?.source.as_deref().filter(|s| !matches!(s, Source::File(_)))?;
        let t = self.draw_source(gpu, s, self.full());
        Some(self.swap_pixels(gpu, i, t))
    }

    /// A new shape layer, as one history step.
    pub fn add_vector(&mut self, gpu: &Gpu, v: Vector) -> u64 {
        let name = self.unique_name("Shape");
        self.add_source(gpu, &name, Source::Vector(v), "New shape layer")
    }

    /// A new layer drawn from `s`, as one history step.
    pub fn add_source(&mut self, gpu: &Gpu, name: &str, s: Source, label: &'static str) -> u64 {
        let id = self.place_source(gpu, name, s);
        self.push_history(label, vec![Op::Remove { id }]);
        id
    }

    /// The same without a history step.
    pub(crate) fn place_source(&mut self, gpu: &Gpu, name: &str, s: Source) -> u64 {
        let i = self.add_in_slot(gpu, name);
        let t = self.draw_source(gpu, &s, self.full());
        self.swap_pixels(gpu, i, t);
        self.layers[i].source = Some(Box::new(s));
        self.active = i;
        self.layers[i].id
    }

    /// Starts a free transform of the active layer drawn from a shape, a text or lines with all of it, also what
    /// is outside the canvas.
    pub fn begin_vector_transform(&mut self, gpu: &mut Gpu) -> bool {
        if self.xform.is_some() || self.stroke_active() || self.active_hidden() {
            return false;
        }
        let Some(s) = self.active_source().filter(|s| !matches!(s, Source::File(_))) else { return false };
        let (w, h) = (self.w as i32, self.h as i32);
        let big = gpu.max_tex as i32;
        let clip = IRect::new((-w).max(-big / 3), (-h).max(-big / 3), (2 * w).min(big / 3 * 2), (2 * h).min(big / 3 * 2));
        let Some(px) = s.drawn(clip) else { return false };
        let (src, o) = self.drawn_tex(gpu, Some(px));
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
            let old = if let Op::Source { source, .. } = &op { source.clone() } else { None };
            let twin = self.follow_panel(gpu, i, old.as_deref());
            self.push_history("Transform", [op].into_iter().chain(twin).collect());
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
                    *a = Anchor { p: q, a: turn(a.a), b: turn(a.b), w: a.w };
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
                Anchor::curve([40.0, 60.0], [40.0, 60.0], [200.0, 40.0]),
                Anchor::curve([60.0, 90.0], [180.0, 95.0], [-20.0, 85.0]),
                Anchor::curve([150.0, 150.0], [30.0, 170.0], [240.0, 135.0]),
                Anchor::curve([120.0, 140.0], [90.0, 220.0], [120.0, 140.0]),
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
