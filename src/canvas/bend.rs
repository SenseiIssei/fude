//! Transforms that bend: a mesh with as many points as wanted, a cage around the pixels and
//! a puppet with pins. All three end in a net of triangles that carries the pixels.

use super::{Canvas, IRect, XMode, Xform};
use crate::depth::Depth;
use crate::gpu::{self, Gpu};

/// How pixels are read between their centres when they are moved.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Sampling {
    #[default]
    Bilinear,
    Nearest,
    Bicubic,
    Lanczos,
}

impl Sampling {
    pub const ALL: [(Sampling, &str, &str); 4] = [
        (Sampling::Nearest, "Nearest", "Every pixel stays one colour, for pixel art"),
        (Sampling::Bilinear, "Bilinear", "Smooth and soft"),
        (Sampling::Bicubic, "Bicubic", "Sharper than bilinear"),
        (Sampling::Lanczos, "Lanczos", "The sharpest, may leave faint halos at hard edges"),
    ];

    pub fn from_index(i: u32) -> Self {
        [Sampling::Bilinear, Sampling::Nearest, Sampling::Bicubic, Sampling::Lanczos][i.min(3) as usize]
    }
}

type P = [f32; 2];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: P, b: P) -> P {
    [a[0] + b[0], a[1] + b[1]]
}

fn lerp(a: P, b: P, t: f32) -> P {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The state of a bending transform.
#[derive(Clone)]
pub struct Bend {
    /// Mesh: points across and down.
    pub cols: usize,
    pub rows: usize,
    /// The points in the document as they are now: the mesh's, the cage's or the pins.
    pub pts: Vec<P>,
    /// Where cage points and pins sit on the floating pixels.
    pub rest: Vec<P>,
    /// Puppet: parts may grow and shrink instead of only turning.
    pub soft: bool,
    /// Cage: points are being placed, nothing bends.
    pub setup: bool,
    pub touched: bool,
    /// The net: cells across and down, where its corners sit on the pixels and where the
    /// transform found them, and where they are now.
    nx: usize,
    ny: usize,
    src: Vec<P>,
    home: Vec<P>,
    pub(super) out: Vec<P>,
    /// Cells with something in them.
    solid: Vec<bool>,
    /// Cage: how much every point counts for every corner of the net.
    weights: Vec<f32>,
    /// How far the drag in progress has moved all of it.
    moved: P,
    due: bool,
}

/// Mean value coordinates of `p` in the polygon `c` (Floater 2003), for any place.
fn mean_value(c: &[P], p: P, out: &mut [f32]) {
    let n = c.len();
    out.fill(0.0);
    let d: Vec<P> = c.iter().map(|q| sub(*q, p)).collect();
    let len: Vec<f32> = d.iter().map(|v| v[0].hypot(v[1])).collect();
    if let Some(k) = len.iter().position(|l| *l < 1e-3) {
        out[k] = 1.0;
        return;
    }
    let mut half = vec![0.0f32; n];
    for i in 0..n {
        let j = (i + 1) % n;
        let cross = d[i][0] * d[j][1] - d[i][1] * d[j][0];
        let dot = d[i][0] * d[j][0] + d[i][1] * d[j][1];
        let edge = (c[j][0] - c[i][0]).hypot(c[j][1] - c[i][1]);
        if cross.abs() < 1e-3 * edge.max(1e-3) && dot < 0.0 {
            // On the edge itself only its two ends count.
            let t = len[i] / (len[i] + len[j]);
            out[i] = 1.0 - t;
            out[j] = t;
            return;
        }
        // tan of half the angle between the two, with the turn's sign.
        half[i] = cross / (len[i] * len[j] + dot).max(1e-6);
    }
    let mut sum = 0.0;
    for i in 0..n {
        out[i] = (half[(i + n - 1) % n] + half[i]) / len[i];
        sum += out[i];
    }
    if sum.abs() < 1e-9 {
        out.fill(1.0 / n as f32);
        return;
    }
    out.iter_mut().for_each(|w| *w /= sum);
}

/// A smooth curve through points `n` apart in parameter, straight past both ends.
fn spline(get: impl Fn(usize) -> P, n: usize, t: f32) -> P {
    let i = (t.floor().max(0.0) as usize).min(n - 2);
    let f = t - i as f32;
    let (b, c) = (get(i), get(i + 1));
    let a = if i > 0 { get(i - 1) } else { sub(add(b, b), c) };
    let d = if i + 2 < n { get(i + 2) } else { sub(add(c, c), b) };
    std::array::from_fn(|k| {
        let (a, b, c, d) = (a[k], b[k], c[k], d[k]);
        b + 0.5 * f * (c - a + f * (2.0 * a - 5.0 * b + 4.0 * c - d + f * (3.0 * (b - c) + d - a)))
    })
}

impl Bend {
    fn cells(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nx * self.ny).filter(|&c| self.solid[c])
    }

    /// The corners of a cell: top left, top right, bottom right, bottom left.
    fn corners(&self, c: usize) -> [usize; 4] {
        let (x, y) = (c % self.nx, c / self.nx);
        let a = y * (self.nx + 1) + x;
        [a, a + 1, a + self.nx + 2, a + self.nx + 1]
    }

    fn triangles(&self) -> Vec<[usize; 3]> {
        self.cells().flat_map(|c| {
            let [a, b, c, d] = self.corners(c);
            [[a, b, c], [a, c, d]]
        }).collect()
    }

    /// Where a place on the pixels is now.
    pub(super) fn forward(&self, l: P, size: P) -> P {
        self.on(&self.out, l, size)
    }

    fn on(&self, net: &[P], l: P, size: P) -> P {
        let at = |v: f32, w: f32, n: usize| {
            let t = (v + 1.0) / (w + 2.0) * n as f32;
            let i = (t.floor().max(0.0) as usize).min(n - 1);
            (i, t - i as f32)
        };
        let ((x, fx), (y, fy)) = (at(l[0], size[0], self.nx), at(l[1], size[1], self.ny));
        let [a, b, c, d] = self.corners(y * self.nx + x).map(|k| net[k]);
        lerp(lerp(a, b, fx), lerp(d, c, fx), fy)
    }

    /// The place on the pixels under a document point, None beside them.
    pub fn back(&self, d: P) -> Option<P> {
        // The one on top was drawn last.
        self.triangles().into_iter().rev().find_map(|t| {
            let [a, b, c] = t.map(|k| self.out[k]);
            let [sa, sb, sc] = t.map(|k| self.src[k]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let u = ((d[0] - a[0]) * (c[1] - a[1]) - (d[1] - a[1]) * (c[0] - a[0])) / area;
            let v = ((b[0] - a[0]) * (d[1] - a[1]) - (b[1] - a[1]) * (d[0] - a[0])) / area;
            (area.abs() > 1e-6 && u >= 0.0 && v >= 0.0 && u + v <= 1.0).then(|| [0, 1].map(|k| sa[k] + (sb[k] - sa[k]) * u + (sc[k] - sa[k]) * v))
        })
    }

    /// The net's outer corners before it was bent.
    fn frame(&self) -> [P; 4] {
        let (nx, n) = (self.nx, self.home.len());
        [self.home[0], self.home[nx], self.home[n - 1], self.home[n - 1 - nx]]
    }

    /// The place on the pixels under a document point before anything was bent, also
    /// beside the pixels.
    pub fn back_home(&self, d: P, size: P) -> P {
        let Some(m) = super::invert3(super::homography(self.frame())) else { return d };
        let uv = super::apply3(&m, d);
        [uv[0] * (size[0] + 2.0) - 1.0, uv[1] * (size[1] + 2.0) - 1.0]
    }

    /// Cage: back to where the points were placed, to place them anew (`on`) or to bend.
    pub fn set_setup(&mut self, on: bool, size: P) {
        self.setup = on;
        let m = super::homography(self.frame());
        self.pts = self.rest.iter().map(|l| super::apply3(&m, [(l[0] + 1.0) / (size[0] + 2.0), (l[1] + 1.0) / (size[1] + 2.0)])).collect();
        self.due = true;
    }

    /// Mesh: other numbers of points on the shape as it is.
    pub fn regrid(&mut self, cols: usize, rows: usize, size: P) {
        let (cols, rows) = (cols.clamp(2, 12), rows.clamp(2, 12));
        self.solve();
        let pts = (0..rows * cols).map(|k| self.forward([(k % cols) as f32 / (cols - 1) as f32 * size[0], (k / cols) as f32 / (rows - 1) as f32 * size[1]], size)).collect();
        (self.cols, self.rows, self.pts) = (cols, rows, pts);
        self.changed();
    }

    pub fn changed(&mut self) {
        self.due = true;
        self.touched = true;
    }

    /// Everything goes along with a drag that is `dv` long by now.
    pub fn move_all(&mut self, dv: P) {
        let by = sub(dv, self.moved);
        self.moved = dv;
        for p in self.pts.iter_mut().chain(&mut self.home).chain(&mut self.out) {
            *p = add(*p, by);
        }
        self.touched = true;
    }

    pub fn start_move(&mut self) {
        self.moved = [0.0; 2];
    }

    fn cage_weights(&mut self) {
        let n = self.rest.len();
        self.weights = vec![0.0; self.src.len() * n];
        if n >= 3 {
            for (p, w) in self.src.iter().zip(self.weights.chunks_exact_mut(n)) {
                mean_value(&self.rest, *p, w);
            }
        }
    }

    /// Cage: a point on the nearest edge, or None when there is none near `l`.
    pub fn cage_add(&mut self, l: P, near: f32) -> Option<usize> {
        let n = self.rest.len();
        let mut best = (near, 0, 0.0);
        for i in 0..n {
            let (a, b) = (self.rest[i], self.rest[(i + 1) % n]);
            let v = sub(b, a);
            let t = (((l[0] - a[0]) * v[0] + (l[1] - a[1]) * v[1]) / (v[0] * v[0] + v[1] * v[1]).max(1e-6)).clamp(0.0, 1.0);
            let q = lerp(a, b, t);
            let d = (q[0] - l[0]).hypot(q[1] - l[1]);
            if d < best.0 && t > 0.02 && t < 0.98 {
                best = (d, i + 1, t);
            }
        }
        let (_, k, t) = best;
        if k == 0 {
            return None;
        }
        self.rest.insert(k, lerp(self.rest[k - 1], self.rest[k % n], t));
        self.pts.insert(k, lerp(self.pts[k - 1], self.pts[k % n], t));
        self.cage_weights();
        self.changed();
        Some(k)
    }

    /// Takes a cage point or pin away.
    pub fn remove(&mut self, k: usize, cage: bool) -> bool {
        if k >= self.rest.len() || (cage && self.rest.len() <= 3) {
            return false;
        }
        self.rest.remove(k);
        self.pts.remove(k);
        if cage {
            self.cage_weights();
        }
        self.changed();
        true
    }

    /// A cage point moves on the picture itself: nothing bends by it.
    pub fn cage_place(&mut self, k: usize, l: P, d: P) {
        (self.rest[k], self.pts[k]) = (l, d);
        self.cage_weights();
        self.changed();
    }

    /// Puppet: a pin at `l` on the pixels. None when there is nothing, or a pin already.
    pub fn pin(&mut self, l: P, size: P) -> Option<usize> {
        self.solve();
        let v = self.nearest(l)?;
        let cell = [(size[0] + 2.0) / self.nx as f32, (size[1] + 2.0) / self.ny as f32];
        let at = self.src[v];
        if (at[0] - l[0]).abs() > cell[0] || (at[1] - l[1]).abs() > cell[1] || self.rest.iter().any(|r| (r[0] - l[0]).hypot(r[1] - l[1]) < cell[0].max(cell[1]) * 1.5) {
            return None;
        }
        self.rest.push(l);
        self.pts.push(self.forward(l, size));
        self.changed();
        Some(self.rest.len() - 1)
    }

    /// The corner of the net's filled cells nearest to a place on the pixels.
    fn nearest(&self, l: P) -> Option<usize> {
        let mut best = (f32::MAX, None);
        for c in self.cells() {
            for v in self.corners(c) {
                let d = sub(self.src[v], l);
                let d = d[0] * d[0] + d[1] * d[1];
                if d < best.0 {
                    best = (d, Some(v));
                }
            }
        }
        best.1
    }

    /// Works out where the net is. Nothing to do when no point moved.
    pub(super) fn solve(&mut self) {
        if !std::mem::take(&mut self.due) {
            return;
        }
        if !self.weights.is_empty() {
            let n = self.rest.len();
            if self.setup || n < 3 {
                self.out.clone_from(&self.home);
                return;
            }
            for (o, w) in self.out.iter_mut().zip(self.weights.chunks_exact(n)) {
                *o = w.iter().zip(&self.pts).fold([0.0; 2], |s, (w, p)| [s[0] + w * p[0], s[1] + w * p[1]]);
            }
        } else if self.cols > 0 {
            let (nx, ny) = (self.nx, self.ny);
            let end = self.src[self.src.len() - 1];
            let size = [end[0] - 1.0, end[1] - 1.0];
            for y in 0..=ny {
                let tv = self.src[y * (nx + 1)][1] / size[1] * (self.rows - 1) as f32;
                // The row of points this line crosses, then along it.
                let line: Vec<P> = (0..self.cols).map(|c| spline(|r| self.pts[r * self.cols + c], self.rows, tv)).collect();
                for x in 0..=nx {
                    let tu = self.src[x][0] / size[0] * (self.cols - 1) as f32;
                    self.out[y * (nx + 1) + x] = spline(|c| line[c], self.cols, tu);
                }
            }
        } else {
            self.solve_puppet();
        }
    }

    /// As rigid as possible (Sorkine and Alexa 2007): turns that fit every corner's
    /// neighbourhood best, then the places that fit those turns, a few times over.
    fn solve_puppet(&mut self) {
        if self.pts.is_empty() {
            self.out.clone_from(&self.home);
            return;
        }
        let n = self.src.len();
        // Neighbours in filled cells, each pair in both lists.
        let mut near: Vec<Vec<u32>> = vec![Vec::new(); n];
        let cells: Vec<usize> = self.cells().collect();
        for c in cells {
            let v = self.corners(c);
            for i in 0..4 {
                for j in 0..4 {
                    if i != j && !near[v[i]].contains(&(v[j] as u32)) {
                        near[v[i]].push(v[j] as u32);
                    }
                }
            }
        }
        // A pin takes over the corner next to it, which sits where the pin is.
        let mut held: Vec<Option<P>> = vec![None; n];
        let mut home = self.home.clone();
        let mut pins: Vec<(P, P)> = Vec::with_capacity(self.pts.len());
        // A pin's corner, where the pin is, and how far beside the corner it sits.
        let mut beside: Vec<(usize, P, P)> = Vec::with_capacity(self.pts.len());
        for (r, p) in self.rest.iter().zip(&self.pts) {
            if let Some(v) = self.nearest(*r) {
                let step = [self.src[1][0] - self.src[0][0], self.src[self.nx + 1][1] - self.src[0][1]];
                // How the transform found that place, from the corner and its cell.
                let (dx, dy) = ((r[0] - self.src[v][0]) / step[0], (r[1] - self.src[v][1]) / step[1]);
                let across = if v % (self.nx + 1) < self.nx { sub(home[v + 1], home[v]) } else { sub(home[v], home[v - 1]) };
                let down = if v + self.nx + 1 < n { sub(home[v + self.nx + 1], home[v]) } else { sub(home[v], home[v - self.nx - 1]) };
                let off = [across[0] * dx + down[0] * dy, across[1] * dx + down[1] * dy];
                // The corner itself lands beside the pin by as much as it is beside it now.
                held[v] = Some(sub(*p, off));
                beside.push((v, *p, off));
                pins.push(([home[v][0] + off[0], home[v][1] + off[1]], *p));
                home[v] = self.home[v];
            }
        }
        // Parts without a pin stay where they were.
        let mut part = vec![false; n];
        let mut todo: Vec<usize> = (0..n).filter(|&v| held[v].is_some()).collect();
        todo.iter().for_each(|&v| part[v] = true);
        while let Some(v) = todo.pop() {
            for &m in &near[v] {
                if !std::mem::replace(&mut part[m as usize], true) {
                    todo.push(m as usize);
                }
            }
        }
        let list: Vec<usize> = (0..n).filter(|&v| part[v]).collect();
        let free: Vec<usize> = list.iter().copied().filter(|&v| held[v].is_none()).collect();
        // Where to start: every corner turns with the pins, near ones most. Far turns are
        // right from the beginning, and the same pins always give the same result.
        let mut x = std::mem::take(&mut self.out);
        for v in 0..n {
            x[v] = match held[v] {
                _ if !part[v] => home[v],
                Some(p) => p,
                None => with_pins(&pins, home[v]),
            };
        }
        let mut turn = vec![[1.0f32, 0.0]; n];
        let (mut r, mut d, mut q) = (vec![[0.0f32; 2]; n], vec![[0.0f32; 2]; n], vec![[0.0f32; 2]; n]);
        for _ in 0..24 {
            for &v in &list {
                let (mut a, mut b, mut l) = (0.0, 0.0, 1e-9);
                for &m in &near[v] {
                    let e = sub(home[m as usize], home[v]);
                    let f = sub(x[m as usize], x[v]);
                    a += e[0] * f[0] + e[1] * f[1];
                    b += e[0] * f[1] - e[1] * f[0];
                    l += e[0] * e[0] + e[1] * e[1];
                }
                let len = a.hypot(b);
                turn[v] = if len < 1e-6 {
                    [1.0, 0.0]
                } else if self.soft {
                    let k = (len / l).clamp(0.3, 3.0) / len;
                    [a * k, b * k]
                } else {
                    [a / len, b / len]
                };
            }
            // What lies beside a corner turns with it.
            for &(v, p, o) in &beside {
                let t = turn[v];
                x[v] = sub(p, [o[0] * t[0] - o[1] * t[1], o[0] * t[1] + o[1] * t[0]]);
            }
            // Conjugate gradients on the free corners, both coordinates at once.
            let mut rr = [0.0f32; 2];
            for &v in &free {
                let mut s = [0.0f32; 2];
                for &m in &near[v] {
                    let m = m as usize;
                    let e = sub(home[v], home[m]);
                    let t = [(turn[v][0] + turn[m][0]) * 0.5, (turn[v][1] + turn[m][1]) * 0.5];
                    s[0] += e[0] * t[0] - e[1] * t[1] - (x[v][0] - x[m][0]);
                    s[1] += e[0] * t[1] + e[1] * t[0] - (x[v][1] - x[m][1]);
                }
                r[v] = s;
                d[v] = s;
                rr = [rr[0] + s[0] * s[0], rr[1] + s[1] * s[1]];
            }
            let mut most = 0.0f32;
            for _ in 0..60 {
                if rr[0] + rr[1] < 1e-3 {
                    break;
                }
                let mut dq = [0.0f32; 2];
                for &v in &free {
                    let mut s = [0.0f32; 2];
                    for &m in &near[v] {
                        let m = m as usize;
                        let o = if held[m].is_some() { [0.0; 2] } else { d[m] };
                        s = [s[0] + d[v][0] - o[0], s[1] + d[v][1] - o[1]];
                    }
                    q[v] = s;
                    dq = [dq[0] + d[v][0] * s[0], dq[1] + d[v][1] * s[1]];
                }
                let a: P = std::array::from_fn(|k| if dq[k] > 1e-12 { rr[k] / dq[k] } else { 0.0 });
                let mut next = [0.0f32; 2];
                for &v in &free {
                    for k in 0..2 {
                        x[v][k] += a[k] * d[v][k];
                        most = most.max((a[k] * d[v][k]).abs());
                        r[v][k] -= a[k] * q[v][k];
                        next[k] += r[v][k] * r[v][k];
                    }
                }
                for &v in &free {
                    for k in 0..2 {
                        d[v][k] = r[v][k] + if rr[k] > 1e-12 { next[k] / rr[k] } else { 0.0 } * d[v][k];
                    }
                }
                rr = next;
            }
            if most < 0.02 {
                break;
            }
        }
        self.out = x;
    }

    /// The lifted mask `m` (`rw` wide) on the net, over an empty `w` x `h` mask.
    pub(super) fn mask(&self, m: &[u8], rw: i32, rh: i32, w: u32, h: u32) -> Vec<u8> {
        let mut out = vec![0u8; (w * h) as usize];
        for t in self.triangles() {
            let [a, b, c] = t.map(|k| self.out[k]);
            let [sa, sb, sc] = t.map(|k| self.src[k]);
            let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            if area.abs() < 1e-6 {
                continue;
            }
            let lo = [0, 1].map(|k| (a[k].min(b[k]).min(c[k]).floor() as i32).max(0));
            let hi = [(a[0].max(b[0]).max(c[0]).ceil() as i32).min(w as i32), (a[1].max(b[1]).max(c[1]).ceil() as i32).min(h as i32)];
            for y in lo[1]..hi[1] {
                for x in lo[0]..hi[0] {
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    let u = ((p[0] - a[0]) * (c[1] - a[1]) - (p[1] - a[1]) * (c[0] - a[0])) / area;
                    let v = ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area;
                    if u < -1e-5 || v < -1e-5 || u + v > 1.0 + 1e-5 {
                        continue;
                    }
                    let s = [0, 1].map(|k| sa[k] + (sb[k] - sa[k]) * u + (sc[k] - sa[k]) * v);
                    let at = (y as u32 * w + x as u32) as usize;
                    out[at] = out[at].max((crate::selmath::at(m, rw, rh, s) + 0.5) as u8);
                }
            }
        }
        out
    }

    pub(super) fn bounds(&self) -> IRect {
        let mut r = IRect::EMPTY;
        for c in self.cells() {
            for v in self.corners(c) {
                r.add_circle(self.out[v][0], self.out[v][1], 1.0);
            }
        }
        r
    }

    /// Lines to show the net of a mesh: along its points, as they run now.
    pub fn lines(&self, size: P) -> Vec<Vec<P>> {
        let mut v = Vec::new();
        let n = 24;
        for r in 0..self.rows {
            let y = r as f32 / (self.rows - 1) as f32 * size[1];
            v.push((0..=n).map(|k| self.forward([k as f32 / n as f32 * size[0], y], size)).collect());
        }
        for c in 0..self.cols {
            let x = c as f32 / (self.cols - 1) as f32 * size[0];
            v.push((0..=n).map(|k| self.forward([x, k as f32 / n as f32 * size[1]], size)).collect());
        }
        v
    }
}

impl XMode {
    pub fn bends(self) -> bool {
        matches!(self, XMode::Mesh | XMode::Cage | XMode::Puppet)
    }
}

impl Xform {
    /// Starts a mesh, cage or puppet on the shape as it is now. `has` says which pixels
    /// hold something, for the puppet.
    pub(super) fn begin_bend(&mut self, mode: XMode, has: Option<Vec<bool>>) {
        let size = self.size();
        // A puppet's net is coarser, everything in it is worked out again and again.
        let (cell, most) = if mode == XMode::Puppet { (6.0, 40) } else { (8.0, 64) };
        let side = (size[0].max(size[1]) / most as f32).max(cell);
        let (nx, ny) = (((size[0] / side).ceil() as usize).clamp(2, most), ((size[1] / side).ceil() as usize).clamp(2, most));
        let src: Vec<P> = (0..(nx + 1) * (ny + 1))
            .map(|k| [(k % (nx + 1)) as f32 / nx as f32 * (size[0] + 2.0) - 1.0, (k / (nx + 1)) as f32 / ny as f32 * (size[1] + 2.0) - 1.0])
            .collect();
        let doc = |l: P| self.forward([l[0] + self.rect.x0 as f32, l[1] + self.rect.y0 as f32]);
        let home: Vec<P> = src.iter().map(|l| doc(*l)).collect();
        let (w, h) = (size[0] as i32, size[1] as i32);
        let solid = match &has {
            Some(has) => (0..nx * ny)
                .map(|c| {
                    let (a, b) = (src[c / nx * (nx + 1) + c % nx], src[(c / nx + 1) * (nx + 1) + c % nx + 1]);
                    let (x0, y0) = ((a[0].floor() as i32 - 1).max(0), (a[1].floor() as i32 - 1).max(0));
                    let (x1, y1) = ((b[0].ceil() as i32 + 1).min(w), (b[1].ceil() as i32 + 1).min(h));
                    (y0..y1).any(|y| (x0..x1).any(|x| has[(y * w + x) as usize]))
                })
                .collect(),
            None => vec![true; nx * ny],
        };
        let mut b = Bend {
            cols: 0,
            rows: 0,
            pts: Vec::new(),
            rest: Vec::new(),
            soft: false,
            setup: false,
            touched: false,
            nx,
            ny,
            src,
            out: home.clone(),
            home,
            solid,
            weights: Vec::new(),
            moved: [0.0; 2],
            due: false,
        };
        match mode {
            XMode::Mesh => {
                (b.cols, b.rows) = (4, 4);
                b.pts = (0..16).map(|k| doc([(k % 4) as f32 / 3.0 * size[0], (k / 4) as f32 / 3.0 * size[1]])).collect();
            }
            XMode::Cage => {
                let [w, h] = size;
                b.rest = vec![[0.0, 0.0], [w * 0.5, 0.0], [w, 0.0], [w, h * 0.5], [w, h], [w * 0.5, h], [0.0, h], [0.0, h * 0.5]];
                b.pts = b.rest.iter().map(|l| doc(*l)).collect();
                b.cage_weights();
            }
            _ => {}
        }
        b.touched = !self.identity();
        self.bend = Some(Box::new(b));
        self.mode = mode;
    }

    /// Takes over a bend made on another box, its size and place fitted to this one.
    pub(super) fn bend_like(&mut self, of: &Bend, from: IRect) {
        let cage = self.mode == XMode::Cage;
        let Some(b) = &mut self.bend else { return };
        let k = [self.rect.w() as f32 / from.w().max(1) as f32, self.rect.h() as f32 / from.h().max(1) as f32];
        let o = [self.rect.x0 as f32, self.rect.y0 as f32];
        let doc = |p: &P| [(p[0] - from.x0 as f32) * k[0] + o[0], (p[1] - from.y0 as f32) * k[1] + o[1]];
        (b.cols, b.rows, b.soft) = (of.cols, of.rows, of.soft);
        b.pts = of.pts.iter().map(doc).collect();
        b.rest = of.rest.iter().map(|p| [p[0] * k[0], p[1] * k[1]]).collect();
        // It may have been scaled or moved before it was bent.
        let size = [from.w() as f32, from.h() as f32];
        b.home = b.src.iter().map(|l| doc(&of.on(&of.home, [l[0] / k[0], l[1] / k[1]], size))).collect();
        if cage {
            b.cage_weights();
        }
        b.changed();
    }
}

/// A finished transform, to do again on something else.
#[derive(Clone)]
pub struct Last {
    rect: IRect,
    mode: XMode,
    by: P,
    sx: f32,
    sy: f32,
    rot: f32,
    pts: Vec<P>,
    bend: Option<Box<Bend>>,
}

impl Last {
    pub(super) fn of(x: &Xform) -> Self {
        let r = x.rect;
        Last {
            rect: r,
            mode: x.mode,
            by: [x.center[0] - (r.x0 + r.x1) as f32 * 0.5, x.center[1] - (r.y0 + r.y1) as f32 * 0.5],
            sx: x.sx,
            sy: x.sy,
            rot: x.rot,
            pts: x.points().to_vec(),
            // Only what the next one cannot work out itself.
            bend: x.bend.as_ref().map(|b| Box::new(Bend { src: Vec::new(), out: Vec::new(), solid: Vec::new(), weights: Vec::new(), ..(**b).clone() })),
        }
    }
}

impl Canvas {
    /// Puts the last transform on the one that was just begun. False when it does not fit.
    pub fn transform_like_last(&mut self, gpu: &Gpu) -> bool {
        let Some(l) = self.last_xform.clone() else { return false };
        if l.mode.bends() {
            if self.xform.as_ref().is_none_or(|x| x.sourced || x.several()) || !self.can_bend(gpu) {
                return false;
            }
            self.set_xform_mode(gpu, l.mode);
            if let (Some(x), Some(b)) = (&mut self.xform, &l.bend) {
                x.bend_like(b, l.rect);
            }
            self.update_transform();
            return true;
        }
        if l.mode != XMode::Free && self.transform_stiff() {
            return false;
        }
        let Some(x) = &mut self.xform else { return false };
        // The box around what is there now; the last one's points are taken relative to it.
        let q = x.quad_now();
        let ends = |k: usize| q.iter().fold((f32::MAX, f32::MIN), |s, p| (s.0.min(p[k]), s.1.max(p[k])));
        let ((x0, x1), (y0, y1)) = (ends(0), ends(1));
        let (from, size) = ([l.rect.x0 as f32, l.rect.y0 as f32], [l.rect.w().max(1) as f32, l.rect.h().max(1) as f32]);
        let fit = |p: P| [x0 + (p[0] - from[0]) / size[0] * (x1 - x0), y0 + (p[1] - from[1]) / size[1] * (y1 - y0)];
        match l.mode {
            XMode::Free if x.mode == XMode::Free => {
                x.center = add(x.center, l.by);
                (x.sx, x.sy, x.rot) = (x.sx * l.sx, x.sy * l.sy, x.rot + l.rot);
            }
            XMode::Free => {
                let c = [(x0 + x1) * 0.5, (y0 + y1) * 0.5];
                let (s, co) = l.rot.sin_cos();
                for p in x.points_mut() {
                    let v = [(p[0] - c[0]) * l.sx, (p[1] - c[1]) * l.sy];
                    *p = [c[0] + l.by[0] + v[0] * co - v[1] * s, c[1] + l.by[1] + v[0] * s + v[1] * co];
                }
            }
            XMode::Perspective => {
                if x.mode == XMode::Free {
                    x.set_mode(XMode::Perspective);
                }
                let m = super::homography([fit(l.pts[0]), fit(l.pts[1]), fit(l.pts[2]), fit(l.pts[3])]);
                for p in x.points_mut() {
                    *p = super::apply3(&m, [(p[0] - x0) / (x1 - x0).max(1e-3), (p[1] - y0) / (y1 - y0).max(1e-3)]);
                }
            }
            _ if x.mode == XMode::Free => {
                x.set_mode(XMode::Warp);
                for (p, q) in x.points_mut().iter_mut().zip(&l.pts) {
                    *p = fit(*q);
                }
            }
            _ => return false,
        }
        self.update_transform();
        true
    }
}

pub(crate) struct BendPipe {
    depth: Depth,
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BendUniform {
    size: [f32; 2],
    way: u32,
    open: u32,
}

impl BendPipe {
    fn new(gpu: &Gpu, depth: Depth) -> Self {
        let d = &gpu.device;
        let code = concat!(include_str!("../shaders/bend.wgsl"), include_str!("../shaders/sample.wgsl"));
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("bend"), source: wgpu::ShaderSource::Wgsl(code.into()) });
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("bend"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, true), gpu::tex_entry(1, false)],
        });
        let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("bend"), bind_group_layouts: &[Some(&layout)], ..Default::default() });
        let pipe = d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("bend"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout { array_stride: 16, step_mode: wgpu::VertexStepMode::Vertex, attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2] })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState { format: depth.format(), blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING), write_mask: wgpu::ColorWrites::ALL })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { depth, pipe, layout }
    }
}

fn buffer(gpu: &Gpu, usage: wgpu::BufferUsages, data: &[u8]) -> wgpu::Buffer {
    let b = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: Some("bend"), size: data.len() as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    gpu.queue.write_buffer(&b, 0, data);
    b
}

impl Canvas {
    /// Whether this card can bend pixels of this depth.
    pub fn can_bend(&self, gpu: &Gpu) -> bool {
        self.depth != Depth::F32 || gpu.device.features().contains(wgpu::Features::FLOAT32_BLENDABLE)
    }

    /// Changes how the running transform works. The puppet needs to know where the pixels are.
    pub fn set_xform_mode(&mut self, gpu: &Gpu, mode: XMode) {
        if mode.bends() && !self.can_bend(gpu) {
            return;
        }
        let Some(x) = &mut self.xform else { return };
        if x.mode == mode || (mode.bends() && (x.sourced || x.several())) {
            return;
        }
        if mode.bends() {
            let has = (mode == XMode::Puppet).then(|| match &x.sel_mask {
                Some(m) if x.layer == super::SEL_XFORM => m.iter().map(|v| *v > 0).collect(),
                _ => {
                    let d = Depth::of(x.src.format);
                    gpu.read_raw(&x.src.texture, 0, 0, x.src.w, x.src.h).chunks_exact(d.bytes()).map(|p| d.get(p)[3] > 0.0).collect()
                }
            });
            if let Some(b) = &mut x.bend {
                b.solve();
            }
            x.begin_bend(mode, has);
        } else {
            x.set_mode(mode);
            x.bend = None;
        }
        self.update_transform();
    }

    pub(super) fn draw_bend(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        let depth = self.depth;
        if self.bend_pipe.as_ref().is_none_or(|p| p.depth != depth) {
            self.bend_pipe = Some(BendPipe::new(gpu, depth));
        }
        let (Some(x), Some(scratch), Some(p)) = (&mut self.xform, &self.scratch, &self.bend_pipe) else { return };
        let Some(b) = &mut x.bend else { return };
        b.solve();
        let verts: Vec<[P; 2]> = b.out.iter().zip(&b.src).map(|(o, s)| [*o, *s]).collect();
        let index: Vec<u32> = b.triangles().into_iter().flatten().map(|v| v as u32).collect();
        match &x.base {
            Some(base) => gpu::copy_region(enc, &base.texture, (0, 0), &scratch.texture, (0, 0), self.w, self.h),
            None => gpu::clear_pass(enc, &scratch.view, wgpu::Color::TRANSPARENT),
        }
        if index.is_empty() {
            return;
        }
        let vb = buffer(gpu, wgpu::BufferUsages::VERTEX, bytemuck::cast_slice(&verts));
        let ib = buffer(gpu, wgpu::BufferUsages::INDEX, bytemuck::cast_slice(&index));
        let off = gpu.arena.push(&BendUniform { size: [self.w as f32, self.h as f32], way: self.sampling as u32, open: (depth == Depth::F32) as u32 });
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("bend"),
            layout: &p.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &gpu.arena.buffer, offset: 0, size: wgpu::BufferSize::new(size_of::<BendUniform>() as u64) }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&x.src.view) },
            ],
        });
        let mut pass = gpu::load_pass(enc, &scratch.view, "bend");
        pass.set_pipeline(&p.pipe);
        pass.set_bind_group(0, &bind, &[off]);
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..index.len() as u32, 0, 0..1);
    }
}

/// Where the pins' moves (from, to) take a point, without stretching.
fn with_pins(pins: &[(P, P)], v: P) -> P {
    let (mut all, mut p, mut q) = (0.0, [0.0f32; 2], [0.0f32; 2]);
    let weight = |a: P| {
        let d = sub(a, v);
        1.0 / (d[0] * d[0] + d[1] * d[1]).max(1e-3)
    };
    for (a, b) in pins {
        let w = weight(*a);
        all += w;
        p = [p[0] + a[0] * w, p[1] + a[1] * w];
        q = [q[0] + b[0] * w, q[1] + b[1] * w];
    }
    let (p, q) = (p.map(|c| c / all), q.map(|c| c / all));
    let (mut c, mut s) = (0.0, 0.0);
    for (a, b) in pins {
        let (w, a, b) = (weight(*a), sub(*a, p), sub(*b, q));
        c += w * (a[0] * b[0] + a[1] * b[1]);
        s += w * (a[0] * b[1] - a[1] * b[0]);
    }
    let l = c.hypot(s);
    let (c, s) = if l < 1e-6 { (1.0, 0.0) } else { (c / l, s / l) };
    let d = sub(v, p);
    [q[0] + d[0] * c - d[1] * s, q[1] + d[0] * s + d[1] * c]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(size: P, mode: XMode, has: Option<Vec<bool>>) -> Bend {
        let (nx, ny) = (20, 20);
        let src: Vec<P> = (0..21 * 21).map(|k| [(k % 21) as f32 / 20.0 * (size[0] + 2.0) - 1.0, (k / 21) as f32 / 20.0 * (size[1] + 2.0) - 1.0]).collect();
        let solid = has.unwrap_or_else(|| vec![true; 400]);
        let mut b = Bend { cols: 0, rows: 0, pts: vec![], rest: vec![], soft: false, setup: false, touched: false, nx, ny, home: src.clone(), out: src.clone(), src, solid, weights: vec![], moved: [0.0; 2], due: true };
        if mode == XMode::Mesh {
            (b.cols, b.rows) = (3, 3);
            b.pts = (0..9).map(|k| [(k % 3) as f32 * 0.5 * size[0], (k / 3) as f32 * 0.5 * size[1]]).collect();
        }
        if mode == XMode::Cage {
            b.rest = vec![[0.0, 0.0], [size[0], 0.0], size, [0.0, size[1]]];
            b.pts = b.rest.clone();
            b.cage_weights();
        }
        b
    }

    fn off(a: P, b: P) -> f32 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    #[test]
    fn untouched_nets_change_nothing() {
        for mode in [XMode::Mesh, XMode::Cage] {
            let mut b = net([100.0, 60.0], mode, None);
            b.solve();
            for (o, s) in b.out.iter().zip(&b.src) {
                assert!(off(*o, *s) < 0.02, "{mode:?} {o:?} {s:?}");
            }
        }
    }

    #[test]
    fn mesh_passes_through_its_points_and_stays_smooth() {
        let size = [100.0, 60.0];
        let mut b = net(size, XMode::Mesh, None);
        b.pts[4] = [70.0, 20.0];
        b.changed();
        b.solve();
        assert!(off(b.forward([50.0, 30.0], size), [70.0, 20.0]) < 1.5);
        assert!(off(b.forward([0.0, 0.0], size), [0.0, 0.0]) < 0.1);
        let was = b.forward([25.0, 30.0], size);
        b.regrid(7, 5, size);
        b.solve();
        assert!(b.pts.len() == 35 && off(b.forward([25.0, 30.0], size), was) < 1.0);
    }

    #[test]
    fn a_cage_carries_what_is_in_it() {
        let size = [100.0, 60.0];
        let mut b = net(size, XMode::Cage, None);
        // All corners moved the same way: everything moves with them.
        b.pts.iter_mut().for_each(|p| *p = [p[0] * 1.5 + 10.0, p[1] - 5.0]);
        b.changed();
        b.solve();
        assert!(off(b.forward([40.0, 20.0], size), [70.0, 15.0]) < 0.1);
        // One more point on an edge changes nothing until it is dragged.
        let k = b.cage_add([50.0, 1.0], 5.0).unwrap();
        b.solve();
        assert!(k == 1 && off(b.forward([40.0, 20.0], size), [70.0, 15.0]) < 0.2);
        b.pts[1][1] -= 30.0;
        b.changed();
        b.solve();
        assert!(b.forward([50.0, 2.0], size)[1] < -20.0 && off(b.forward([50.0, 60.0], size), [85.0, 55.0]) < 1.0);
        assert!(b.remove(1, true) && b.remove(1, true) && !b.remove(1, true));
    }

    #[test]
    fn a_puppet_turns_without_stretching() {
        let size = [200.0, 40.0];
        // A bar, and a separate dot at the right end.
        let has: Vec<bool> = (0..400).map(|c| (c % 20) < 14 || (c % 20) > 17).collect();
        let mut b = net(size, XMode::Puppet, Some(has));
        let a = b.pin([10.0, 20.0], size).unwrap();
        let e = b.pin([130.0, 20.0], size).unwrap();
        assert!(b.pin([131.0, 21.0], size).is_none(), "too close to another pin");
        // The far end goes up and round: a turn about the first pin.
        b.pts[e] = [10.0 + 120.0 * 0.6, 20.0 - 120.0 * 0.8];
        b.changed();
        b.solve();
        assert!(off(b.forward([130.0, 20.0], size), b.pts[e]) < 0.5 && off(b.forward([10.0, 20.0], size), b.pts[a]) < 0.5);
        let mid = b.forward([70.0, 20.0], size);
        assert!(off(mid, [10.0 + 60.0 * 0.6, 20.0 - 60.0 * 0.8]) < 3.0, "{mid:?}");
        let thick = off(b.forward([70.0, 5.0], size), b.forward([70.0, 35.0], size));
        assert!((thick - 30.0).abs() < 2.0, "{thick}");
        // The dot has no pin and stays.
        assert!(off(b.forward([192.0, 20.0], size), [192.0, 20.0]) < 0.01);
    }

    #[test]
    fn a_mask_follows_the_net() {
        let size = [40.0, 40.0];
        let mut b = net(size, XMode::Mesh, None);
        b.pts.iter_mut().for_each(|p| *p = [p[0] + 30.0, p[1] + 10.0]);
        b.changed();
        b.solve();
        let out = b.mask(&[255; 1600], 40, 40, 100, 80);
        assert_eq!(out.iter().filter(|v| **v > 127).count(), 1600);
        assert!(out[10 * 100 + 30] == 255 && out[49 * 100 + 69] == 255 && out[50 * 100 + 50] == 0);
    }
}
