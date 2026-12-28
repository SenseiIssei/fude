//! Speech balloons: a shape around a text that follows whatever is written, with tails
//! that point at who says it. A balloon belongs to its text and is drawn behind it.

use crate::pathops::{self, Join};
use crate::source::Bytes;
use crate::text::{Laid, above};
use crate::vector::{Anchor, Path, Vector};

type P = [f32; 2];

pub const KINDS: [&str; 5] = ["Oval", "Rounded box", "Box", "Thought", "Shout"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tail {
    /// Where it points to, in the text's coordinates.
    pub tip: P,
    /// How broad it begins, in parts of the balloon.
    pub width: f32,
    /// How far it bends to one side, -1 to 1.
    pub bend: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Balloon {
    pub kind: u8,
    pub fill: [f32; 3],
    pub line: [f32; 3],
    pub width: f32,
    /// Room between the text and the line.
    pub pad: f32,
    pub tails: Vec<Tail>,
}

impl Default for Balloon {
    fn default() -> Self {
        Self { kind: 0, fill: [1.0; 3], line: [0.0; 3], width: 4.0, pad: 24.0, tails: Vec::new() }
    }
}

/// The same number between 0 and 1 for the same `k`, all over the place otherwise.
pub(crate) fn chance(k: u32) -> f32 {
    let mut h = k.wrapping_add(0x9e3779b9).wrapping_mul(0x85ebca6b);
    h = (h ^ (h >> 13)).wrapping_mul(0xc2b2ae35);
    ((h ^ (h >> 16)) >> 8) as f32 / (1 << 24) as f32
}

impl Balloon {
    pub fn scale(&mut self, k: f32) {
        self.width *= k;
        self.pad *= k;
        self.tails.iter_mut().for_each(|t| t.tip = t.tip.map(|v| v * k));
    }

    /// Middle and half the size of the body around a text in the box from `a` to `z`.
    fn body(&self, a: P, z: P, laid: &Laid) -> (P, P) {
        let c = [(a[0] + z[0]) * 0.5, (a[1] + z[1]) * 0.5];
        let mut r = [(z[0] - a[0]) * 0.5 + self.pad, (z[1] - a[1]) * 0.5 + self.pad].map(|v| v.max(1.0));
        if matches!(self.kind, 0 | 3 | 4) {
            // Round: large enough for the corners of every line. Short lines at the top
            // and bottom leave it small.
            let k = laid.lines.iter().filter(|l| !l.spots.is_empty()).flat_map(|l| {
                let u = above(l.dir);
                let ends = [l.spots.iter().map(|s| (s.a[0] - c[0]).abs().max((s.b[0] - c[0]).abs())).fold(0.0, f32::max), l.spots.iter().map(|s| (s.a[1] - c[1]).abs().max((s.b[1] - c[1]).abs())).fold(0.0, f32::max)];
                [l.up, -l.down].map(|h| {
                    let q = [ends[0] + (u[0] * h).abs() * (u[0] != 0.0) as u32 as f32, if u[1] != 0.0 { (l.at[1] + u[1] * h - c[1]).abs() } else { ends[1] }];
                    ((q[0] + self.pad * 0.5) / r[0]).hypot((q[1] + self.pad * 0.5) / r[1])
                })
            }).fold(0.7f32, f32::max);
            r = r.map(|v| v * k);
        }
        (c, r)
    }

    fn outline(&self, c: P, r: P) -> Path {
        let (a, b) = ([c[0] - r[0], c[1] - r[1]], [c[0] + r[0], c[1] + r[1]]);
        let round = std::f32::consts::PI * (r[0] + r[1]);
        let small = r[0].min(r[1]);
        let on = |t: f32, k: f32| {
            let (s, co) = (t * std::f32::consts::TAU).sin_cos();
            [c[0] + r[0] * k * s, c[1] - r[1] * k * co]
        };
        match self.kind {
            1 => pathops::round_corners(&Path::rect(a, b), small * 0.55),
            2 => Path::rect(a, b),
            3 => {
                // Bumps all around, each a curve that swells outwards.
                let n = (round / (small * 0.75 + 4.0)).round().clamp(7.0, 24.0) as usize;
                let p: Vec<P> = (0..n).map(|i| on((i as f32 + 0.35 * chance(i as u32)) / n as f32, 0.98)).collect();
                let hook = |i: usize| {
                    let (u, v) = (p[i % n], p[(i + 1) % n]);
                    let d = [v[0] - u[0], v[1] - u[1]];
                    // Outwards is to the left of the way round.
                    let o = [d[1] * 0.62, -d[0] * 0.62];
                    ([u[0] + o[0], u[1] + o[1]], [v[0] + o[0], v[1] + o[1]])
                };
                Path { pts: (0..n).map(|i| Anchor::curve(p[i], hook(i + n - 1).1, hook(i).0)).collect(), closed: true }
            }
            4 => {
                let n = (round / (small * 0.5 + 6.0)).round().clamp(9.0, 28.0) as usize;
                let pts = (0..n * 2).map(|i| {
                    let t = i as f32 / (n * 2) as f32;
                    Anchor::corner(if i % 2 == 0 { on(t, 1.0) } else { on(t + (chance(i as u32) - 0.5) * 0.5 / n as f32, 1.22 + 0.3 * chance(i as u32 + 99)) })
                });
                Path { pts: pts.collect(), closed: true }
            }
            _ => Path::ellipse(a, b),
        }
    }

    /// Where the way from the middle to a tip leaves the body, and the direction.
    fn root(&self, c: P, r: P, tip: P) -> Option<(P, P)> {
        let d = [tip[0] - c[0], tip[1] - c[1]];
        let k = if matches!(self.kind, 1 | 2) { (d[0] / r[0]).abs().max((d[1] / r[1]).abs()) } else { (d[0] / r[0]).hypot(d[1] / r[1]) };
        let l = d[0].hypot(d[1]);
        // A tip inside the balloon is no tail.
        (k > 1.02 && l > 1e-3).then(|| ([c[0] + d[0] / k, c[1] + d[1] / k], [d[0] / l, d[1] / l]))
    }

    /// The balloon around a text in the box from `a` to `z`, in the text's coordinates.
    pub fn shapes(&self, a: P, z: P, laid: &Laid) -> Vec<Vector> {
        let (c, r) = self.body(a, z, laid);
        let look = Vector { fill_on: true, fill: self.fill, line_on: self.width > 0.0, line: self.line, width: self.width, ..Default::default() };
        let mut body = Vector { paths: vec![self.outline(c, r)], ..look.clone() };
        let small = r[0].min(r[1]);
        for t in &self.tails {
            let Some((foot, d)) = self.root(c, r, t.tip) else { continue };
            let side = [-d[1], d[0]];
            let long = (t.tip[0] - foot[0]).hypot(t.tip[1] - foot[1]);
            if self.kind == 3 {
                // Little clouds on the way.
                for (k, s) in [(0.25, 0.2), (0.62, 0.13), (0.95, 0.08)] {
                    let bend = t.bend * long * 0.3 * (k * std::f32::consts::PI).sin();
                    let m = [foot[0] + d[0] * long * k + side[0] * bend, foot[1] + d[1] * long * k + side[1] * bend];
                    let e = (small * s * (0.6 + t.width * 2.0)).max(1.0);
                    body.paths.push(Path::ellipse([m[0] - e, m[1] - e * 0.85], [m[0] + e, m[1] + e * 0.85]));
                }
                continue;
            }
            let w = small * t.width.clamp(0.02, 1.0);
            // It begins inside the body, so that the two become one.
            let from = [c[0] + (foot[0] - c[0]) * 0.6, c[1] + (foot[1] - c[1]) * 0.6];
            let (p, q) = ([from[0] - side[0] * w, from[1] - side[1] * w], [from[0] + side[0] * w, from[1] + side[1] * w]);
            let b = t.bend * long * 0.5;
            let mid = |s: P| [(s[0] + t.tip[0]) * 0.5 + side[0] * b, (s[1] + t.tip[1]) * 0.5 + side[1] * b];
            let third = |s: P, m: P| [s[0] + (m[0] - s[0]) * 2.0 / 3.0, s[1] + (m[1] - s[1]) * 2.0 / 3.0];
            let (mp, mq) = (mid(p), mid(q));
            let tail = Path { pts: vec![Anchor::curve(p, p, third(p, mp)), Anchor::curve(t.tip, third(t.tip, mp), third(t.tip, mq)), Anchor::curve(q, third(q, mq), q)], closed: true };
            let paths = pathops::join(&body, &Vector { paths: vec![tail], ..Default::default() }, Join::Unite);
            body = Vector { paths, holes: true, wind: true, ..look.clone() };
        }
        // Corners of a shout and tips of tails are pointed, but never far out.
        body.sharp = matches!(self.kind, 2);
        vec![body]
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&[self.kind, self.tails.len().min(16) as u8]);
        for v in self.fill.iter().chain(&self.line).chain([&self.width, &self.pad]).chain(self.tails.iter().take(16).flat_map(|t| [&t.tip[0], &t.tip[1], &t.width, &t.bend])) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    pub(crate) fn decode(b: &mut Bytes) -> Option<Self> {
        let (kind, n) = (b.u8()?.min(KINDS.len() as u8 - 1), b.u8()?.min(16));
        let mut color = || Some([b.f32()?, b.f32()?, b.f32()?].map(|v| v.clamp(0.0, 1.0)));
        let (fill, line) = (color()?, color()?);
        let (width, pad) = (b.f32()?.clamp(0.0, 10000.0), b.f32()?.clamp(0.0, 10000.0));
        let tails = (0..n).map(|_| Some(Tail { tip: b.point()?, width: b.f32()?.clamp(0.0, 1.0), bend: b.f32()?.clamp(-1.0, 1.0) })).collect::<Option<_>>()?;
        Some(Self { kind, fill, line, width, pad, tails })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::{self, Open};
    use crate::text::{Look, Text};

    #[test]
    fn balloons_hold_their_text() {
        if fonts::family("Arial").is_none() {
            return;
        }
        let mut f = Open::default();
        for s in ["Hi!", "What on earth\nis that thing over there", "a\nb\nc\nd\ne"] {
            let mut size = 0.0;
            for kind in 0..KINDS.len() as u8 {
                let mut t = Text { align: 1, ..Default::default() };
                t.insert(0, s, &Look { font: "Arial".into(), size: 30.0, ..Default::default() });
                let laid = t.lay(&mut f);
                let plain = t.shapes(&mut f, &laid);
                t.balloon = Some(Balloon { kind, pad: 12.0, tails: vec![Tail { tip: [30.0, 400.0], width: 0.2, bend: 0.3 }], ..Default::default() });
                let all = t.shapes(&mut f, &laid);
                assert_eq!(all.len(), plain.len() + 1);
                let mut body = all[0].clone();
                body.line_on = false;
                let r = body.bounds();
                assert!(r.y1 >= 395 || kind == 3 && r.y1 > 370, "the tail reaches its tip: {r:?}");
                // Every letter lies inside.
                let (br, px) = body.render(r).unwrap();
                let (tr, ink) = crate::vector::render_all(&plain, r).unwrap();
                for (k, p) in ink.chunks_exact(4).enumerate().filter(|(_, p)| p[3] > 128) {
                    let (x, y) = (tr.x0 + (k % tr.w() as usize) as i32, tr.y0 + (k / tr.w() as usize) as i32);
                    let at = ((y - br.y0) as usize * br.w() as usize + (x - br.x0) as usize) * 4 + 3;
                    assert!(px[at] == 255, "{s:?} kind {kind}: {x} {y} is outside ({})", p[3]);
                }
                if kind != 3 {
                    assert_eq!(body.paths.len(), 1, "body and tail are one outline, kind {kind}");
                }
                size += body.bounds().w() as f32;
            }
            assert!(size > 0.0);
        }
    }
}
