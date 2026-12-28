//! Focus and speed lines as a layer that stays editable: a handful of numbers from which
//! the lines are drawn anew.

use crate::balloon::chance;
use crate::source::Bytes;
use crate::vector::{Anchor, Path, Vector};

type P = [f32; 2];

#[derive(Clone, Debug, PartialEq)]
pub struct Rays {
    /// Lines side by side instead of towards a middle.
    pub speed: bool,
    /// Half the size of the area: an oval around the middle, or a box.
    pub size: P,
    /// Half the size of the empty oval in the middle.
    pub hole: P,
    pub count: u32,
    /// Of a line where it is widest.
    pub width: f32,
    /// How uneven the lines are, 0 to 1.
    pub vary: f32,
    /// Speed lines: pointed at both ends, not only at one.
    pub both: bool,
    pub color: [f32; 3],
    pub seed: u32,
    /// From here to the document, as in `Text`.
    pub m: [f32; 6],
}

pub const MAX_LINES: u32 = 2000;

impl Rays {
    /// Lines over a whole picture with the middle at `at`.
    pub fn new(speed: bool, at: P, doc: P, color: [f32; 3]) -> Self {
        let far = [at[0].max(doc[0] - at[0]), at[1].max(doc[1] - at[1])];
        let long = doc[0].hypot(doc[1]);
        Self {
            speed,
            size: if speed { [doc[0] * 0.5, doc[1] * 0.5] } else { far.map(|v| v * std::f32::consts::SQRT_2) },
            hole: if speed { [0.0; 2] } else { [doc[0] * 0.22, doc[1] * 0.22] },
            count: if speed { 60 } else { 140 },
            width: (long * 0.006).max(1.0),
            vary: 0.6,
            both: speed,
            color,
            seed: 1,
            m: [1.0, 0.0, 0.0, 1.0, at[0], at[1]],
        }
    }

    pub fn map(&mut self, f: &dyn Fn(P) -> P) {
        let m = self.m;
        let to = |p: P| [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]];
        const L: f32 = 1000.0;
        let (o, x, y) = (f(to([0.0, 0.0])), f(to([L, 0.0])), f(to([0.0, L])));
        self.m = [(x[0] - o[0]) / L, (x[1] - o[1]) / L, (y[0] - o[0]) / L, (y[1] - o[1]) / L, o[0], o[1]];
    }

    pub fn shape(&self) -> Vector {
        let n = self.count.clamp(1, MAX_LINES);
        let mut paths = Vec::with_capacity(n as usize);
        for i in 0..n {
            let r = |k: u32| chance(self.seed.wrapping_mul(7919).wrapping_add(i * 5 + k));
            let w = self.width * 0.5 * (1.0 - self.vary * 0.8 * r(0));
            if self.speed {
                let y = ((i as f32 + 0.5 + (r(1) - 0.5) * self.vary) / n as f32 * 2.0 - 1.0) * self.size[1];
                let (a, b) = (-self.size[0] * (1.0 - self.vary * r(2)), self.size[0] * (1.0 - self.vary * r(3)));
                let pts = if self.both { vec![[a, y], [(a + b) * 0.5, y - w], [b, y], [(a + b) * 0.5, y + w]] } else { vec![[a, y - w], [b, y], [a, y + w]] };
                paths.push(Path { pts: pts.into_iter().map(Anchor::corner).collect(), closed: true });
            } else {
                let t = (i as f32 + (r(1) - 0.5) * self.vary) / n as f32 * std::f32::consts::TAU;
                let (s, c) = t.sin_cos();
                // How far the ovals are in this direction.
                let edge = |e: P| 1.0 / (c / e[0].max(1e-3)).hypot(s / e[1].max(1e-3));
                let far = edge(self.size);
                let near = (edge(self.hole) * (1.0 + self.vary * r(2) * 0.8)).min(far * 0.98);
                let at = |l: f32, o: f32| [c * l - s * o, s * l + c * o];
                paths.push(Path { pts: [at(near, 0.0), at(far, w), at(far, -w)].map(Anchor::corner).to_vec(), closed: true });
            }
        }
        let mut v = Vector { paths, fill_on: true, fill: self.color, line_on: false, ..Default::default() };
        let m = self.m;
        v.map(&|p| [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]], 1.0);
        v
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.push(self.speed as u8 | (self.both as u8) << 1);
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.seed.to_le_bytes());
        for v in self.size.iter().chain(&self.hole).chain([&self.width, &self.vary]).chain(&self.color).chain(&self.m) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }

    pub(crate) fn decode(b: &mut Bytes) -> Option<Self> {
        let f = b.u8()?;
        let (count, seed) = (b.u32()?.clamp(1, MAX_LINES), b.u32()?);
        let (size, hole) = (b.point()?, b.point()?);
        let (width, vary) = (b.f32()?.clamp(0.0, 10000.0), b.f32()?.clamp(0.0, 1.0));
        let color = [b.f32()?, b.f32()?, b.f32()?].map(|v| v.clamp(0.0, 1.0));
        let m = [b.f32()?, b.f32()?, b.f32()?, b.f32()?, b.f32()?, b.f32()?];
        Some(Self { speed: f & 1 != 0, both: f & 2 != 0, size, hole, count, width, vary, color, seed, m })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::IRect;
    use crate::source::Source;

    #[test]
    fn lines_leave_the_middle_free_and_reach_the_edge() {
        let all = IRect::new(0, 0, 400, 300);
        let r = Rays::new(false, [150.0, 120.0], [400.0, 300.0], [0.0; 3]);
        let (b, px) = r.shape().render(all).unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (0, 0, 400, 300));
        let at = |x: usize, y: usize| px[(y * 400 + x) * 4 + 3];
        let (mut middle, mut rim) = (0, 0);
        for y in 0..300 {
            for x in 0..400 {
                let d = ((x as f32 - 150.0) / 88.0).hypot((y as f32 - 120.0) / 66.0);
                middle += (d < 0.97 && at(x, y) > 0) as u32;
                rim += ((x == 0 || y == 0 || x == 399 || y == 299) && at(x, y) > 128) as u32;
            }
        }
        assert!(middle == 0 && rim > 150, "{middle} {rim}");
        assert_eq!(r.shape(), r.shape(), "always the same lines");
        assert_ne!(Rays { seed: 2, ..r.clone() }.shape(), r.shape());
    }

    #[test]
    fn saving_survives_damage() {
        let mut r = Rays::new(true, [50.0, 40.0], [100.0, 80.0], [0.1, 0.2, 0.3]);
        r.map(&|p| [p[1], -p[0]]);
        let b = Source::Rays(r.clone()).encode();
        assert_eq!(Source::decode(&b), Some(Source::Rays(r)));
        for k in 0..b.len() {
            assert_eq!(Source::decode(&b[..k]), None);
        }
    }
}
