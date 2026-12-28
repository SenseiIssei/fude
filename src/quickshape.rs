//! Quick shapes: a stroke held still at its end becomes the line, arc, ellipse or
//! rectangle it was meant to be. While the pen stays down the shape follows it.

use std::time::{Duration, Instant};

use crate::app::{App, Pointer};
use crate::brush::{Brush, Sample};

type P = [f32; 2];

/// How long the pen has to rest.
pub const HOLD: Duration = Duration::from_millis(600);
/// Points kept of a stroke; a longer one is thinned out.
const MOST: usize = 2048;
const TAU: f32 = std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Line { a: P, b: P },
    Arc { c: P, r: f32, from: f32, sweep: f32 },
    Ellipse { c: P, r: [f32; 2], rot: f32 },
    Rect { c: P, half: [f32; 2], rot: f32 },
}

fn dist(a: P, b: P) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn turn(v: P, a: f32) -> P {
    let (s, c) = a.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

impl Shape {
    pub fn name(&self) -> &'static str {
        match self {
            Shape::Line { .. } => "Line",
            Shape::Arc { .. } => "Arc",
            Shape::Ellipse { r, .. } if r[0] == r[1] => "Circle",
            Shape::Ellipse { .. } => "Ellipse",
            Shape::Rect { half, .. } if half[0] == half[1] => "Square",
            Shape::Rect { .. } => "Rectangle",
        }
    }

    fn closed(&self) -> bool {
        matches!(self, Shape::Ellipse { .. } | Shape::Rect { .. })
    }

    /// Points along the shape; closed ones end where they began.
    pub fn path(&self) -> Vec<P> {
        let round = |n: usize, f: &dyn Fn(f32) -> P| (0..=n).map(|i| f(i as f32 / n as f32)).collect();
        match *self {
            Shape::Line { a, b } => vec![a, b],
            Shape::Arc { c, r, from, sweep } => {
                let n = ((r * sweep.abs()) / 3.0).clamp(12.0, 400.0) as usize;
                round(n, &|t| {
                    let (s, k) = (from + sweep * t).sin_cos();
                    [c[0] + r * k, c[1] + r * s]
                })
            }
            Shape::Ellipse { c, r, rot } => {
                let n = ((r[0] + r[1]) * 1.1).clamp(24.0, 600.0) as usize;
                round(n, &|t| {
                    let (s, k) = (t * TAU).sin_cos();
                    let v = turn([r[0] * k, r[1] * s], rot);
                    [c[0] + v[0], c[1] + v[1]]
                })
            }
            Shape::Rect { c, half, rot } => [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [-1.0, -1.0f32]]
                .map(|q| {
                    let v = turn([q[0] * half[0], q[1] * half[1]], rot);
                    [c[0] + v[0], c[1] + v[1]]
                })
                .to_vec(),
        }
    }

    /// The shape after the pen went from `p` to `q`: a line and an arc hold their start
    /// and end at the pen, closed shapes grow and turn around their middle.
    pub fn follow(&self, p: P, q: P) -> Shape {
        if let Shape::Line { a, .. } = *self {
            return Shape::Line { a, b: q };
        }
        let still = match *self {
            Shape::Arc { c, r, from, .. } => [c[0] + r * from.cos(), c[1] + r * from.sin()],
            Shape::Ellipse { c, .. } | Shape::Rect { c, .. } => c,
            Shape::Line { a, .. } => a,
        };
        let (d0, d1) = (dist(still, p), dist(still, q));
        if d0 < 1e-3 || d1 < 1e-3 {
            return *self;
        }
        let k = d1 / d0;
        let a = (q[1] - still[1]).atan2(q[0] - still[0]) - (p[1] - still[1]).atan2(p[0] - still[0]);
        let move_to = |c: P| {
            let v = turn([(c[0] - still[0]) * k, (c[1] - still[1]) * k], a);
            [still[0] + v[0], still[1] + v[1]]
        };
        match *self {
            Shape::Arc { c, r, from, sweep } => Shape::Arc { c: move_to(c), r: r * k, from: from + a, sweep },
            Shape::Ellipse { c, r, rot } => Shape::Ellipse { c, r: [r[0] * k, r[1] * k], rot: rot + a },
            Shape::Rect { c, half, rot } => Shape::Rect { c, half: [half[0] * k, half[1] * k], rot: rot + a },
            s => s,
        }
    }
}

/// Middle and radius of the circle nearest to the points.
fn circle(pts: &[P]) -> Option<(P, f32)> {
    let n = pts.len() as f64;
    let m = [0, 1].map(|k| pts.iter().map(|p| p[k] as f64).sum::<f64>() / n);
    let (mut uu, mut uv, mut vv, mut a, mut b) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for p in pts {
        let (u, v) = (p[0] as f64 - m[0], p[1] as f64 - m[1]);
        (uu, uv, vv) = (uu + u * u, uv + u * v, vv + v * v);
        (a, b) = (a + u * (u * u + v * v) * 0.5, b + v * (u * u + v * v) * 0.5);
    }
    let det = uu * vv - uv * uv;
    if det.abs() < 1e-9 * (uu + vv).powi(2).max(1e-12) {
        return None;
    }
    let (x, y) = ((a * vv - b * uv) / det, (b * uu - a * uv) / det);
    let r = (x * x + y * y + (uu + vv) / n).sqrt();
    Some(([(x + m[0]) as f32, (y + m[1]) as f32], r as f32))
}

/// Snaps an angle to the nearest quarter turn when it is close.
fn upright(a: f32) -> f32 {
    let q = TAU / 4.0;
    let near = (a / q).round() * q;
    if (a - near).abs() < 5f32.to_radians() { near } else { a }
}

/// What the stroke was meant to be; None when it is none of the shapes.
pub fn recognise(pts: &[P]) -> Option<Shape> {
    if pts.len() < 3 {
        return None;
    }
    let len: f32 = pts.windows(2).map(|w| dist(w[0], w[1])).sum();
    let (a, b) = (pts[0], pts[pts.len() - 1]);
    let chord = dist(a, b);
    if len < 1e-3 {
        return None;
    }
    if chord > len * 0.16 {
        let n = [(b[1] - a[1]) / chord, -(b[0] - a[0]) / chord];
        let off = pts.iter().map(|p| ((p[0] - a[0]) * n[0] + (p[1] - a[1]) * n[1]).abs()).fold(0.0, f32::max);
        if off < chord * 0.07 && len < chord * 1.35 {
            return Some(Shape::Line { a, b });
        }
        let (c, r) = circle(pts)?;
        let worst = pts.iter().map(|p| (dist(*p, c) - r).abs()).fold(0.0, f32::max);
        let at = |p: P| (p[1] - c[1]).atan2(p[0] - c[0]);
        let sweep: f32 = pts.windows(2).map(|w| (at(w[1]) - at(w[0]) + TAU * 1.5).rem_euclid(TAU) - TAU * 0.5).sum();
        // Shaky, or there and back again.
        if worst > r * 0.14 || sweep.abs() > TAU || (len / r) > sweep.abs() * 1.4 {
            return None;
        }
        return Some(Shape::Arc { c, r, from: at(a), sweep });
    }
    // Area and its spread, which give an ellipse directly.
    let (mut area, mut m, mut s) = (0f64, [0f64; 2], [0f64; 3]);
    for i in 0..pts.len() {
        let rel = |p: P| [(p[0] - a[0]) as f64, (p[1] - a[1]) as f64];
        let (p, q) = (rel(pts[i]), rel(pts[(i + 1) % pts.len()]));
        let x = p[0] * q[1] - q[0] * p[1];
        area += x * 0.5;
        m = [m[0] + (p[0] + q[0]) * x / 6.0, m[1] + (p[1] + q[1]) * x / 6.0];
        s[0] += (p[0] * p[0] + p[0] * q[0] + q[0] * q[0]) * x / 12.0;
        s[1] += (p[1] * p[1] + p[1] * q[1] + q[1] * q[1]) * x / 12.0;
        s[2] += (p[0] * q[1] + 2.0 * p[0] * p[1] + 2.0 * q[0] * q[1] + q[0] * p[1]) * x / 24.0;
    }
    if area.abs() < (len as f64).powi(2) * 0.01 {
        return None;
    }
    let g = [m[0] / area, m[1] / area];
    let (xx, yy, xy) = (s[0] / area - g[0] * g[0], s[1] / area - g[1] * g[1], s[2] / area - g[0] * g[1]);
    let c = [g[0] as f32 + a[0], g[1] as f32 + a[1]];
    // The box of least area around it.
    let bounds = |deg: usize| {
        let t = (deg as f32).to_radians();
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in pts {
            let v = turn([p[0] - c[0], p[1] - c[1]], -t);
            for k in 0..2 {
                (lo[k], hi[k]) = (lo[k].min(v[k]), hi[k].max(v[k]));
            }
        }
        (lo, hi, t)
    };
    let (lo, hi, t) = (0..90).map(bounds).min_by(|a, b| ((a.1[0] - a.0[0]) * (a.1[1] - a.0[1])).total_cmp(&((b.1[0] - b.0[0]) * (b.1[1] - b.0[1]))))?;
    let full = area.abs() as f32 / ((hi[0] - lo[0]) * (hi[1] - lo[1])).max(1e-6);
    if full > 0.87 {
        // The outline wavers around the edge that was meant.
        let mut half = [(hi[0] - lo[0]) * 0.5, (hi[1] - lo[1]) * 0.5].map(|h| h * full.sqrt().max(0.94));
        if (half[0] / half[1]).ln().abs() < 0.09 {
            half = [(half[0] + half[1]) * 0.5; 2];
        }
        let mid = turn([(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5], t);
        return Some(Shape::Rect { c: [c[0] + mid[0], c[1] + mid[1]], half, rot: upright(t) });
    }
    let (sum, dif) = ((xx + yy) * 0.5, (((xx - yy) * 0.5).powi(2) + xy * xy).sqrt());
    let mut r = [sum + dif, (sum - dif).max(0.0)].map(|v| 2.0 * v.sqrt() as f32);
    let rot = 0.5 * (2.0 * xy).atan2(xx - yy) as f32;
    let rough = pts
        .iter()
        .map(|p| {
            let v = turn([p[0] - c[0], p[1] - c[1]], -rot);
            ((v[0] / r[0].max(1e-3)).hypot(v[1] / r[1].max(1e-3)) - 1.0).abs()
        })
        .sum::<f32>()
        / pts.len() as f32;
    if rough > 0.13 || r[1] < r[0] * 0.04 {
        return None;
    }
    if r[1] > r[0] * 0.88 {
        r = [(r[0] * r[1]).sqrt(); 2];
    }
    Some(Shape::Ellipse { c, r, rot: upright(rot) })
}

/// The stroke being drawn, as far as a quick shape needs it.
pub struct Quick {
    pts: Vec<Sample>,
    /// Where the pen rests (screen pixels) and since when.
    rest: P,
    since: Instant,
    tried: bool,
    /// The shape as it was found, where the pen was then, and the shape now.
    shape: Option<(Shape, P, Shape)>,
    /// The shape has to be drawn again.
    due: bool,
    erase: bool,
}

impl App {
    /// A brush or eraser stroke begins.
    pub(crate) fn quick_begin(&mut self, p: &Pointer, s: Sample, erase: bool) {
        let free = !self.canvas.smudging() && self.persp_free() && self.assist_lock.is_none();
        self.quick = (self.quick_on && free).then(|| Quick { pts: vec![s], rest: p.pos, since: Instant::now(), tried: false, shape: None, due: false, erase });
    }

    /// The pen moved during a stroke. True when a shape took over.
    pub(crate) fn quick_move(&mut self, p: &Pointer, s: Sample) -> bool {
        let slack = 3.5 * self.ppp();
        let Some(q) = &mut self.quick else { return false };
        if let Some((found, from, now)) = &mut q.shape {
            *now = found.follow(*from, [s.x, s.y]);
            q.due = true;
            return true;
        }
        if dist(q.rest, p.pos) > slack {
            (q.rest, q.since, q.tried) = (p.pos, Instant::now(), false);
        }
        let near = 1.0 / self.view.zoom.max(1e-3);
        if q.pts.last().is_none_or(|l| dist([l.x, l.y], [s.x, s.y]) >= near) {
            q.pts.push(s);
            if q.pts.len() > MOST {
                let mut k = 0;
                q.pts.retain(|_| {
                    k += 1;
                    k % 2 == 1
                });
            }
        }
        false
    }

    /// When the pen will have rested long enough.
    pub(crate) fn quick_due(&self) -> Option<Instant> {
        let q = self.quick.as_ref().filter(|q| q.shape.is_none() && !q.tried)?;
        self.stroking().then_some(q.since + HOLD)
    }

    /// Looks for a shape once the pen rests, and draws the one that follows it.
    pub(crate) fn quick_tick(&mut self) {
        if self.quick.is_none() {
            return;
        }
        if !self.stroking() {
            self.quick = None;
            return;
        }
        let zoom = self.view.zoom / self.ppp();
        let Some(q) = &mut self.quick else { return };
        if q.shape.is_none() && !q.tried && q.since.elapsed() >= HOLD {
            q.tried = true;
            let pts: Vec<P> = q.pts.iter().map(|s| [s.x, s.y]).collect();
            let wide = |k: usize| pts.iter().map(|p| p[k]).fold(f32::MIN, f32::max) - pts.iter().map(|p| p[k]).fold(f32::MAX, f32::min);
            // A dot or a tiny mark stays what it is.
            if wide(0).hypot(wide(1)) * zoom >= 24.0
                && let (Some(s), Some(end)) = (recognise(&pts), pts.last())
            {
                q.shape = Some((s, *end, s));
                q.due = true;
                self.show_osd(s.name().into());
            }
        }
        self.quick_draw();
    }

    /// The stroke being drawn has become a shape.
    pub(crate) fn quick_shaped(&self) -> bool {
        self.quick.as_ref().is_some_and(|q| q.shape.is_some())
    }

    fn quick_draw(&mut self) {
        let Some(q) = self.quick.as_mut().filter(|q| q.due) else { return };
        q.due = false;
        let Some((_, _, s)) = q.shape else { return };
        let erase = q.erase;
        let path = s.path();
        // An open shape keeps the pressure's rise and fall, a closed one has its middle.
        let mean = q.pts.iter().map(|s| s.pressure).sum::<f32>() / q.pts.len().max(1) as f32;
        let tilt = q.pts.get(q.pts.len() / 2).map_or([0.0; 2], |s| s.tilt);
        // Turned and as fast as the line drawn by hand.
        let twist = q.pts.get(q.pts.len() / 2).map_or(0.0, |s| s.twist);
        let time = q.pts.first().zip(q.pts.last()).map_or([0.0; 2], |(a, b)| [a.time, b.time - a.time]);
        let clock = |t: f32| time[0] + time[1] * t as f64;
        let along = |t: f32| if s.closed() { mean } else { q.pts[((q.pts.len() - 1) as f32 * t).round() as usize].pressure };
        let total: f32 = path.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>().max(1e-3);
        let mut out = Vec::with_capacity(path.len() + 16);
        let mut gone = 0.0;
        for (i, p) in path.iter().enumerate() {
            if i > 0 {
                let d = dist(path[i - 1], *p);
                // A straight piece needs points in between for its pressure.
                let n = if s.closed() { 1 } else { (d / total * 24.0).ceil().max(1.0) as usize };
                for k in 1..n {
                    let t = k as f32 / n as f32;
                    let a = path[i - 1];
                    out.push(Sample { x: a[0] + (p[0] - a[0]) * t, y: a[1] + (p[1] - a[1]) * t, pressure: along((gone + d * t) / total), tilt, twist, time: clock((gone + d * t) / total) });
                }
                gone += d;
            }
            out.push(Sample { x: p[0], y: p[1], pressure: along((gone / total).min(1.0)), tilt, twist, time: clock((gone / total).min(1.0)) });
        }
        self.canvas.cancel_stroke();
        let brush = Brush { smoothing: 0.0, ..if erase { self.eraser.clone() } else { self.brush.clone() } };
        let style = self.brush_style(&brush, erase);
        if !self.canvas.begin_stroke(&self.gpu, style) {
            return;
        }
        self.engine.string = 0.0;
        self.stamp_path(&out, &brush);
        self.last_end = out.last().copied();
        self.window.request_redraw();
    }

    /// The pen lifts. True when the stroke is a finished shape, all its dabs drawn.
    pub(crate) fn quick_end(&mut self) -> bool {
        self.quick_draw();
        self.quick.take().is_some_and(|q| q.shape.is_some())
    }

    /// As if the pen had rested long enough, for the self test.
    pub(crate) fn quick_wait(&mut self) {
        if let Some(q) = &mut self.quick {
            q.since -= HOLD;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hand that shakes a little.
    fn shaky(p: impl Fn(f32) -> P, n: usize, by: f32) -> Vec<P> {
        (0..=n)
            .map(|i| {
                let q = p(i as f32 / n as f32);
                [q[0] + (i as f32 * 1.7).sin() * by, q[1] + (i as f32 * 2.3).cos() * by]
            })
            .collect()
    }

    #[test]
    fn strokes_become_what_they_were_meant_to_be() {
        let line = shaky(|t| [10.0 + t * 200.0, 20.0 + t * 80.0], 60, 2.0);
        assert!(matches!(recognise(&line), Some(Shape::Line { .. })), "{:?}", recognise(&line));
        let arc = shaky(|t| [100.0 + 80.0 * (t * 2.0).cos(), 100.0 + 80.0 * (t * 2.0).sin()], 60, 1.5);
        let Some(Shape::Arc { c, r, sweep, .. }) = recognise(&arc) else { panic!("{:?}", recognise(&arc)) };
        assert!(dist(c, [100.0; 2]) < 4.0 && (r - 80.0).abs() < 4.0 && (sweep - 2.0).abs() < 0.15, "{c:?} {r} {sweep}");
        let round = shaky(|t| [50.0 + 40.0 * (t * 6.2).cos(), 60.0 + 42.0 * (t * 6.2).sin()], 90, 1.2);
        let Some(Shape::Ellipse { c, r, .. }) = recognise(&round) else { panic!("{:?}", recognise(&round)) };
        assert!(dist(c, [50.0, 60.0]) < 2.0 && r[0] == r[1] && (r[0] - 41.0).abs() < 2.0, "{c:?} {r:?}");
        let oval = shaky(
            |t| {
                let v = turn([90.0 * (t * 6.1).cos(), 35.0 * (t * 6.1).sin()], 0.6);
                [200.0 + v[0], 150.0 + v[1]]
            },
            90,
            1.5,
        );
        let Some(Shape::Ellipse { r, rot, .. }) = recognise(&oval) else { panic!("{:?}", recognise(&oval)) };
        assert!((r[0] - 90.0).abs() < 4.0 && (r[1] - 35.0).abs() < 4.0 && (rot - 0.6).abs() < 0.05, "{r:?} {rot}");
        // A rectangle, slightly turned: it comes out upright.
        let side = |t: f32| {
            let (k, f) = ((t * 3.97) as usize, (t * 3.97).fract());
            let c = [[0.0, 0.0], [120.0, 0.0], [120.0, 70.0], [0.0, 70.0], [0.0, 0.0f32]];
            turn([c[k][0] + (c[k + 1][0] - c[k][0]) * f, c[k][1] + (c[k + 1][1] - c[k][1]) * f], 0.05)
        };
        let rect = shaky(side, 120, 1.0);
        let Some(Shape::Rect { half, rot, .. }) = recognise(&rect) else { panic!("{:?}", recognise(&rect)) };
        assert!((half[0].max(half[1]) - 60.0).abs() < 4.0 && (half[0].min(half[1]) - 35.0).abs() < 4.0 && (rot / (TAU / 4.0)).fract().abs() < 1e-4, "{half:?} {rot}");
    }

    #[test]
    fn scribbles_stay_scribbles() {
        let wave = shaky(|t| [t * 200.0, 50.0 * (t * 20.0).sin()], 200, 0.0);
        assert_eq!(recognise(&wave), None);
        let eight = shaky(|t| [100.0 * (t * TAU).sin(), 50.0 * (t * TAU * 2.0).sin()], 200, 0.0);
        assert_eq!(recognise(&eight), None);
        assert_eq!(recognise(&[[1.0, 1.0]; 5]), None);
        assert_eq!(recognise(&[]), None);
        let _ = recognise(&[[0.0, 0.0], [1.0, 0.0], [0.0, 0.0]]);
    }

    #[test]
    fn a_found_shape_follows_the_pen() {
        let l = Shape::Line { a: [0.0; 2], b: [10.0, 0.0] };
        assert_eq!(l.follow([10.0, 0.0], [5.0, 5.0]), Shape::Line { a: [0.0; 2], b: [5.0, 5.0] });
        let e = Shape::Ellipse { c: [10.0, 10.0], r: [4.0, 2.0], rot: 0.0 };
        let Shape::Ellipse { c, r, rot } = e.follow([14.0, 10.0], [10.0, 18.0]) else { panic!() };
        assert!(c == [10.0, 10.0] && (r[0] - 8.0).abs() < 1e-4 && (rot - TAU / 4.0).abs() < 1e-4);
        // An arc keeps its start and ends at the pen.
        let a = Shape::Arc { c: [0.0; 2], r: 10.0, from: 0.0, sweep: 1.5 };
        let end = *a.path().last().unwrap();
        let p = a.follow(end, [30.0, 40.0]).path();
        assert!(dist(p[0], [10.0, 0.0]) < 1e-3 && dist(*p.last().unwrap(), [30.0, 40.0]) < 0.01);
    }
}
