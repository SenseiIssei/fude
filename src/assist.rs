//! Drawing assistants as in Krita: ruler, parallel lines, ellipse, concentric ellipses and
//! curve. They belong to the document (saved in .fude, every change is an undo step) and
//! cost nothing while none is set. While snapping is on, a stroke follows the assistant
//! nearest to where it starts. Round handles shape an assistant, the square moves it, and
//! a handle dropped outside the picture removes it.

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke};

use crate::app::App;
use crate::canvas::{Canvas, Op};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Ruler,
    Parallel,
    Ellipse,
    Concentric,
    Curve,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Ruler, Kind::Parallel, Kind::Ellipse, Kind::Concentric, Kind::Curve];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ruler => "Ruler",
            Kind::Parallel => "Parallel lines",
            Kind::Ellipse => "Ellipse",
            Kind::Concentric => "Concentric ellipses",
            Kind::Curve => "Curve",
        }
    }

    /// How many of the four points shape it.
    pub fn handles(self) -> usize {
        match self {
            Kind::Ruler | Kind::Parallel => 2,
            Kind::Ellipse | Kind::Concentric => 3,
            Kind::Curve => 4,
        }
    }

    fn code(self) -> u8 {
        self as u8
    }

    fn from_code(c: u8) -> Option<Kind> {
        Kind::ALL.get(c as usize).copied()
    }
}

/// One assistant in document pixels. Lines: the two ends. Ellipses: both ends of the long
/// axis and a point on the short one. Curve: ends and the two control points.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Assist {
    pub kind: Kind,
    pub p: [[f32; 2]; 4],
}

/// The square handle that moves the whole assistant.
pub const MOVE: usize = 4;

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn len(a: [f32; 2]) -> f32 {
    a[0].hypot(a[1])
}
fn unit(a: [f32; 2]) -> [f32; 2] {
    let l = len(a).max(1e-6);
    [a[0] / l, a[1] / l]
}
fn seg_dist(q: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = sub(b, a);
    let t = (dot(sub(q, a), d) / dot(d, d).max(1e-6)).clamp(0.0, 1.0);
    len(sub(q, [a[0] + d[0] * t, a[1] + d[1] * t]))
}

/// An ellipse: centre, unit direction of the long axis and both half axes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ell {
    pub c: [f32; 2],
    pub u: [f32; 2],
    pub a: f32,
    pub b: f32,
}

impl Ell {
    fn local(&self, q: [f32; 2]) -> [f32; 2] {
        let d = sub(q, self.c);
        [dot(d, self.u), d[1] * self.u[0] - d[0] * self.u[1]]
    }

    pub fn at(&self, t: f32) -> [f32; 2] {
        let (x, y) = (self.a * t.cos(), self.b * t.sin());
        [self.c[0] + self.u[0] * x - self.u[1] * y, self.c[1] + self.u[1] * x + self.u[0] * y]
    }

    /// How much larger an ellipse of the same shape through `q` would be.
    fn scale_through(&self, q: [f32; 2]) -> f32 {
        let l = self.local(q);
        ((l[0] / self.a).powi(2) + (l[1] / self.b).powi(2)).sqrt()
    }

    /// The point on the ellipse closest to `q`.
    pub fn nearest(&self, q: [f32; 2]) -> [f32; 2] {
        let [x, y] = self.local(q);
        let (a, b) = (self.a, self.b);
        let mut t = (y * a).atan2(x * b);
        // Newton on the derivative of the squared distance.
        for _ in 0..6 {
            let (s, c) = t.sin_cos();
            let f = (a * a - b * b) * s * c - x * a * s + y * b * c;
            let df = (a * a - b * b) * (c * c - s * s) - x * a * c - y * b * s;
            if df.abs() < 1e-6 {
                break;
            }
            t -= f / df;
        }
        self.at(t)
    }
}

fn bez(p: &[[f32; 2]; 4], t: f32) -> [f32; 2] {
    let m = 1.0 - t;
    let (a, b, c, d) = (m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t);
    [a * p[0][0] + b * p[1][0] + c * p[2][0] + d * p[3][0], a * p[0][1] + b * p[1][1] + c * p[2][1] + d * p[3][1]]
}

/// Where on the curve `q` is closest, searched near `around` once a stroke follows it so
/// it does not jump to another part of the curve.
fn curve_t(p: &[[f32; 2]; 4], q: [f32; 2], around: Option<f32>) -> f32 {
    let (mut lo, mut hi, mut n) = match around {
        Some(t) => ((t - 0.15).max(0.0), (t + 0.15).min(1.0), 16),
        None => (0.0, 1.0, 64),
    };
    let mut best = lo;
    for _ in 0..4 {
        let mut bd = f32::MAX;
        for i in 0..=n {
            let t = lo + (hi - lo) * i as f32 / n as f32;
            let d = len(sub(bez(p, t), q));
            if d < bd {
                bd = d;
                best = t;
            }
        }
        let step = (hi - lo) / n as f32;
        (lo, hi, n) = ((best - step).max(0.0), (best + step).min(1.0), 8);
    }
    best
}

impl Assist {
    pub fn ell(&self) -> Ell {
        let c = [(self.p[0][0] + self.p[1][0]) * 0.5, (self.p[0][1] + self.p[1][1]) * 0.5];
        let d = sub(self.p[1], self.p[0]);
        let u = unit(d);
        let b = (sub(self.p[2], c)[1] * u[0] - sub(self.p[2], c)[0] * u[1]).abs().max(1.0);
        Ell { c, u, a: (len(d) * 0.5).max(1.0), b }
    }

    /// Where the square handle sits.
    pub fn centre(&self) -> [f32; 2] {
        let (a, b) = if self.kind == Kind::Curve { (self.p[0], self.p[3]) } else { (self.p[0], self.p[1]) };
        [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
    }

    fn dist(&self, q: [f32; 2]) -> f32 {
        match self.kind {
            Kind::Ruler | Kind::Parallel => seg_dist(q, self.p[0], self.p[1]),
            Kind::Ellipse | Kind::Concentric => len(sub(q, self.ell().nearest(q))),
            Kind::Curve => len(sub(q, bez(&self.p, curve_t(&self.p, q, None)))),
        }
    }
}

/// What a stroke follows once it has started.
#[derive(Clone, Copy, Debug)]
pub enum Lock {
    Line { o: [f32; 2], u: [f32; 2] },
    Ell(Ell),
    Curve { k: usize, t: f32 },
}

impl Canvas {
    /// Undo and redo: puts a list of assistants back, giving the one it replaces.
    pub(crate) fn assist_swap(&mut self, list: Vec<Assist>) -> Op {
        Op::Assist { list: std::mem::replace(&mut self.assists, list) }
    }

    /// Moves the assistants along with a picture that gets another size or is turned.
    pub(crate) fn map_assists(&mut self, f: &dyn Fn([f32; 2]) -> [f32; 2]) -> Option<Op> {
        let new = self.assists.iter().map(|a| Assist { kind: a.kind, p: a.p.map(f) }).collect::<Vec<_>>();
        (!new.is_empty()).then(|| self.assist_swap(new))
    }

    fn assist_step(&mut self, label: &'static str, before: Vec<Assist>) {
        if before != self.assists {
            self.push_history(label, vec![Op::Assist { list: before }]);
        }
    }
}

impl App {
    /// The point a stroke starting at `s` begins from, and what it follows from then on.
    /// None (and no work) without assistants or with snapping off.
    pub(crate) fn assist_begin(&mut self, s: [f32; 2]) -> Option<[f32; 2]> {
        self.assist_lock = None;
        if !self.persp_snap || self.canvas.assists.is_empty() {
            return None;
        }
        let (k, a) = self.canvas.assists.iter().enumerate().min_by(|x, y| x.1.dist(s).total_cmp(&y.1.dist(s)))?;
        let lock = match a.kind {
            Kind::Ruler => Lock::Line { o: a.p[0], u: unit(sub(a.p[1], a.p[0])) },
            Kind::Parallel => Lock::Line { o: s, u: unit(sub(a.p[1], a.p[0])) },
            Kind::Ellipse => Lock::Ell(a.ell()),
            Kind::Concentric => {
                let e = a.ell();
                let f = e.scale_through(s).max(1e-3);
                Lock::Ell(Ell { a: e.a * f, b: e.b * f, ..e })
            }
            Kind::Curve => Lock::Curve { k, t: curve_t(&a.p, s, None) },
        };
        self.assist_lock = Some(lock);
        self.assist_snap(s)
    }

    /// Where a stroke point goes while it follows an assistant.
    pub(crate) fn assist_snap(&mut self, q: [f32; 2]) -> Option<[f32; 2]> {
        let lock = self.assist_lock.as_mut()?;
        Some(match lock {
            Lock::Line { o, u } => {
                let t = dot(sub(q, *o), *u);
                [o[0] + u[0] * t, o[1] + u[1] * t]
            }
            Lock::Ell(e) => e.nearest(q),
            Lock::Curve { k, t } => {
                let p = self.canvas.assists.get(*k)?.p;
                *t = curve_t(&p, q, Some(*t));
                bez(&p, *t)
            }
        })
    }

    /// The assistant handle under a screen point: (assistant, handle or MOVE).
    pub(crate) fn assist_hit(&self, at: [f32; 2]) -> Option<(usize, usize)> {
        if self.canvas.assists.is_empty() {
            return None;
        }
        let doc = self.doc_size();
        let reach = 9.0 * self.ppp();
        let near = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            (s[0] - at[0]).hypot(s[1] - at[1]) <= reach
        };
        self.canvas.assists.iter().enumerate().rev().find_map(|(k, a)| {
            (0..a.kind.handles()).find(|&h| near(a.p[h])).or_else(|| near(a.centre()).then_some(MOVE)).map(|h| (k, h))
        })
    }

    /// Moves handle `h` of assistant `k` to a screen point.
    pub(crate) fn assist_drag(&mut self, k: usize, h: usize, at: [f32; 2]) {
        let doc = self.doc_size();
        let d = self.view.screen_to_doc(at, doc);
        let Some(a) = self.canvas.assists.get_mut(k) else { return };
        if h == MOVE {
            let c = a.centre();
            let dv = [d[0] - c[0], d[1] - c[1]];
            for q in &mut a.p {
                *q = [q[0] + dv[0], q[1] + dv[1]];
            }
        } else if matches!(a.kind, Kind::Ellipse | Kind::Concentric) && h < 2 {
            // Moving an end of the long axis keeps the short axis as it was.
            let e = a.ell();
            let side = if (sub(a.p[2], e.c)[1] * e.u[0] - sub(a.p[2], e.c)[0] * e.u[1]) < 0.0 { -1.0 } else { 1.0 };
            a.p[h] = d;
            let n = a.ell();
            a.p[2] = [n.c[0] - n.u[1] * e.b * side, n.c[1] + n.u[0] * e.b * side];
        } else {
            a.p[h] = d;
        }
        self.window.request_redraw();
    }

    /// The end of a handle drag: off the picture removes the assistant. One undo step.
    pub(crate) fn assist_drop(&mut self, k: usize, at: [f32; 2], before: Vec<Assist>) {
        let r = self.canvas_rect.get();
        let ppp = self.ppp();
        if !r.contains(pos2(at[0] / ppp, at[1] / ppp)) && k < self.canvas.assists.len() {
            self.canvas.assists.remove(k);
            self.canvas.assist_step("Remove assistant", before);
            self.say("Assistant removed");
        } else {
            self.canvas.assist_step("Move assistant", before);
        }
    }

    /// View, Assistants: adds one in the middle of what is on screen.
    pub(crate) fn assist_add(&mut self, kind: Kind) {
        let doc = self.doc_size();
        let c = self.view.screen_to_doc(self.area_center(), doc);
        let r = self.canvas_rect.get();
        let r = (r.width().min(r.height()) * self.ppp() / self.view.zoom.max(1e-6) * 0.25).max(16.0);
        let p = match kind {
            Kind::Ruler | Kind::Parallel => [[c[0] - r, c[1]], [c[0] + r, c[1]], c, c],
            Kind::Ellipse | Kind::Concentric => [[c[0] - r, c[1]], [c[0] + r, c[1]], [c[0], c[1] - r * 0.6], c],
            Kind::Curve => [[c[0] - r, c[1] + r * 0.4], [c[0] - r * 0.3, c[1] - r * 0.9], [c[0] + r * 0.3, c[1] + r * 0.9], [c[0] + r, c[1] - r * 0.4]],
        };
        let before = self.canvas.assists.clone();
        self.canvas.assists.push(Assist { kind, p });
        self.canvas.assist_step("Add assistant", before);
        self.say(&format!("{}: drag the round handles to shape it, the square to move it, a handle off the picture removes it", kind.label()));
    }

    pub(crate) fn assist_clear(&mut self) {
        if self.canvas.assists.is_empty() {
            self.say("There are no assistants");
            return;
        }
        let before = std::mem::take(&mut self.canvas.assists);
        self.canvas.assist_step("Remove assistants", before);
        self.say("Assistants removed");
    }

    /// Lines and handles of every assistant. Nothing to do without one.
    pub(crate) fn assist_overlay(&self, painter: &Painter, to: &impl Fn([f32; 2]) -> Pos2) {
        if self.canvas.assists.is_empty() || self.home {
            return;
        }
        let col = Color32::from_rgb(170, 140, 255);
        let faint = Color32::from_rgba_unmultiplied(170, 140, 255, 70);
        let line = |pts: Vec<Pos2>, c: Color32| {
            painter.add(Shape::line(pts.clone(), Stroke::new(3.0, Color32::from_black_alpha(90))));
            painter.add(Shape::line(pts, Stroke::new(1.2, c)));
        };
        let doc = self.doc_size();
        let reach = (doc[0] + doc[1]) * 2.0;
        let ell_pts = |e: Ell| (0..=96).map(|i| to(e.at(i as f32 / 96.0 * std::f32::consts::TAU))).collect::<Vec<_>>();
        let ell = |e: Ell, c: Color32| line(ell_pts(e), c);
        for a in &self.canvas.assists {
            match a.kind {
                Kind::Ruler | Kind::Parallel => {
                    let u = unit(sub(a.p[1], a.p[0]));
                    let ext = |o: [f32; 2]| vec![to([o[0] - u[0] * reach, o[1] - u[1] * reach]), to([o[0] + u[0] * reach, o[1] + u[1] * reach])];
                    painter.add(Shape::line(ext(a.p[0]), Stroke::new(1.0, faint)));
                    if a.kind == Kind::Parallel {
                        // A few of the lines it gives, either side.
                        let n = [-u[1], u[0]];
                        let gap = len(sub(a.p[1], a.p[0])) * 0.25;
                        for s in [-2.0, -1.0, 1.0, 2.0] {
                            painter.add(Shape::line(ext([a.p[0][0] + n[0] * gap * s, a.p[0][1] + n[1] * gap * s]), Stroke::new(1.0, faint)));
                        }
                    }
                    line(vec![to(a.p[0]), to(a.p[1])], col);
                }
                Kind::Ellipse => ell(a.ell(), col),
                Kind::Concentric => {
                    let e = a.ell();
                    for f in [0.5, 1.5, 2.0] {
                        painter.add(Shape::line(ell_pts(Ell { a: e.a * f, b: e.b * f, ..e }), Stroke::new(1.0, faint)));
                    }
                    ell(e, col);
                }
                Kind::Curve => {
                    for (x, y) in [(0, 1), (3, 2)] {
                        painter.line_segment([to(a.p[x]), to(a.p[y])], Stroke::new(1.0, faint));
                    }
                    line((0..=64).map(|i| to(bez(&a.p, i as f32 / 64.0))).collect(), col);
                }
            }
            for h in 0..a.kind.handles() {
                let c = to(a.p[h]);
                painter.circle_filled(c, 5.0, col);
                painter.circle_stroke(c, 5.0, Stroke::new(1.5, Color32::WHITE));
            }
            let c = to(a.centre());
            let r = Rect::from_center_size(c, vec2(8.0, 8.0));
            painter.rect_filled(r, 1.0, col);
            painter.rect_stroke(r, 1.0, Stroke::new(1.5, Color32::WHITE), egui::StrokeKind::Middle);
        }
    }

    /// The document's own guide settings as a chunk after the layers of a .fude file:
    /// assistants, the perspective guide and tile mode. Empty when none is set, so such a
    /// file is byte for byte what it was before.
    pub(crate) fn guides_chunk(&self) -> Vec<u8> {
        let c = &self.canvas;
        if c.assists.is_empty() && self.canvas.aids.persp == 0 && !c.wrap {
            return Vec::new();
        }
        let mut b = vec![1u8, c.wrap as u8, self.canvas.aids.persp];
        for v in self.canvas.aids.vps.iter().flatten() {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&(c.assists.len() as u16).to_le_bytes());
        for a in &c.assists {
            b.push(a.kind.code());
            for v in a.p.iter().flatten() {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        let mut out = b"ASST".to_vec();
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&b);
        out
    }

    /// Reads what `guides_chunk` wrote; unknown or damaged chunks are skipped.
    pub(crate) fn load_guides_chunk(&mut self, ext: &[u8]) {
        if let Some((wrap, persp, vps, list)) = find(ext) {
            self.canvas.wrap = wrap;
            self.canvas.aids.persp = persp;
            self.canvas.aids.vps = vps;
            self.canvas.assists = list;
        }
    }
}

/// The guides among the blocks after a file's layers.
pub(crate) fn find(ext: &[u8]) -> Option<Guides> {
    let mut rest = ext;
    let mut found = None;
    while let Some(head) = rest.first_chunk::<8>() {
        let n = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some(body) = rest.get(8..8 + n) else { break };
        if &head[..4] == b"ASST" {
            found = decode(body).or(found);
        }
        rest = &rest[8 + n..];
    }
    found
}

pub(crate) type Guides = (bool, u8, [[f32; 2]; 3], Vec<Assist>);

fn decode(b: &[u8]) -> Option<Guides> {
    let f = |i: usize| b.get(i..i + 4).map(|s| f32::from_le_bytes(s.try_into().unwrap())).filter(|v| v.is_finite());
    if *b.first()? != 1 {
        return None;
    }
    let (wrap, persp) = (*b.get(1)? != 0, (*b.get(2)?).min(3));
    let mut vps = [[0.0; 2]; 3];
    for (i, v) in vps.iter_mut().flatten().enumerate() {
        *v = f(3 + i * 4)?;
    }
    let n = u16::from_le_bytes(b.get(27..29)?.try_into().unwrap()) as usize;
    let mut list = Vec::with_capacity(n.min(256));
    for k in 0..n {
        let at = 29 + k * 33;
        let kind = Kind::from_code(*b.get(at)?)?;
        let mut p = [[0.0; 2]; 4];
        for (i, v) in p.iter_mut().flatten().enumerate() {
            *v = f(at + 1 + i * 4)?;
        }
        list.push(Assist { kind, p });
    }
    Some((wrap, persp, vps, list))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_point_lies_on_the_ellipse() {
        let e = Ell { c: [100.0, 50.0], u: unit([3.0, 1.0]), a: 80.0, b: 30.0 };
        for q in [[300.0, 10.0], [100.0, 52.0], [20.0, 140.0], [180.0, 75.0]] {
            let p = e.nearest(q);
            assert!((e.scale_through(p) - 1.0).abs() < 1e-3, "{q:?} -> {p:?}");
            // No point on the ellipse is closer.
            let best = (0..720).map(|i| len(sub(e.at(i as f32 / 720.0 * std::f32::consts::TAU), q))).fold(f32::MAX, f32::min);
            assert!(len(sub(p, q)) <= best + 0.05, "{q:?}");
        }
    }

    #[test]
    fn the_curve_search_finds_the_closest_point() {
        let p = [[0.0, 0.0], [30.0, 100.0], [70.0, -100.0], [100.0, 0.0]];
        for q in [[10.0, 30.0], [50.0, 5.0], [95.0, -20.0]] {
            let t = curve_t(&p, q, None);
            let best = (0..=2000).map(|i| len(sub(bez(&p, i as f32 / 2000.0), q))).fold(f32::MAX, f32::min);
            assert!(len(sub(bez(&p, t), q)) <= best + 0.05);
        }
    }

    #[test]
    fn guides_survive_a_round_trip() {
        let list = vec![Assist { kind: Kind::Curve, p: [[1.0, 2.0], [3.0, 4.0], [5.0, 6.0], [7.0, 8.0]] }, Assist { kind: Kind::Ellipse, p: [[0.5; 2]; 4] }];
        let mut b = vec![1u8, 1, 2];
        for v in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&2u16.to_le_bytes());
        for a in &list {
            b.push(a.kind.code());
            for v in a.p.iter().flatten() {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        let (wrap, persp, vps, got) = decode(&b).unwrap();
        assert!(wrap && persp == 2 && vps[2] == [5.0, 6.0] && got == list);
        assert!(decode(&b[..b.len() - 1]).is_none());
    }
}
