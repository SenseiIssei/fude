//! Liquify: pushes, twirls, pinches and bloats paint like wet ink. The picture is
//! warped through a displacement field held on a coarse grid (about 250 000 points
//! whatever the document size, 2 MB) that exists only while the liquify window is open.
//! Each point says where the pixel at that place takes its colour from.

/// What a dab does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Push,
    TwirlRight,
    TwirlLeft,
    Pinch,
    Bloat,
    Reconstruct,
}

impl Mode {
    pub const ALL: [Mode; 6] = [Mode::Push, Mode::TwirlRight, Mode::TwirlLeft, Mode::Pinch, Mode::Bloat, Mode::Reconstruct];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Push => "Push",
            Mode::TwirlRight => "Twirl right",
            Mode::TwirlLeft => "Twirl left",
            Mode::Pinch => "Pinch",
            Mode::Bloat => "Bloat",
            Mode::Reconstruct => "Restore",
        }
    }

    pub fn tip(self) -> &'static str {
        match self {
            Mode::Push => "Drag to push the paint along",
            Mode::TwirlRight => "Hold or drag to turn the paint clockwise",
            Mode::TwirlLeft => "Hold or drag to turn the paint anticlockwise",
            Mode::Pinch => "Hold or drag to draw the paint towards the middle",
            Mode::Bloat => "Hold or drag to swell the paint out from the middle",
            Mode::Reconstruct => "Paint to bring back the picture as it was",
        }
    }

    /// Works while the pen rests (twirl, pinch, bloat, restore), not only while moving.
    pub fn while_held(self) -> bool {
        self != Mode::Push
    }
}

pub struct Field {
    /// Document pixels between grid points.
    pub cell: f32,
    pub gw: usize,
    pub gh: usize,
    /// Per grid point: offset from the point to where its colour comes from (pixels).
    d: Vec<[f32; 2]>,
    /// The rows a dab reads from, as they were before it (reused, never shrinks).
    prev: Vec<[f32; 2]>,
}

/// A rectangle of grid points, end exclusive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cells {
    pub i0: usize,
    pub j0: usize,
    pub i1: usize,
    pub j1: usize,
}

impl Cells {
    pub fn union(self, o: Cells) -> Cells {
        Cells { i0: self.i0.min(o.i0), j0: self.j0.min(o.j0), i1: self.i1.max(o.i1), j1: self.j1.max(o.j1) }
    }
}

impl Field {
    pub fn new(w: u32, h: u32) -> Self {
        // At least every 4 px; coarser for big documents so the grid stays near 250 000 points.
        let cell = (((w as f32 * h as f32) / 250_000.0).sqrt()).ceil().max(4.0);
        let gw = (w as f32 / cell).ceil() as usize + 1;
        let gh = (h as f32 / cell).ceil() as usize + 1;
        Field { cell, gw, gh, d: vec![[0.0; 2]; gw * gh], prev: Vec::new() }
    }

    pub fn bytes(&self) -> usize {
        (self.d.capacity() + self.prev.capacity()) * 8
    }

    pub fn is_identity(&self) -> bool {
        self.d.iter().all(|v| v[0] == 0.0 && v[1] == 0.0)
    }

    pub fn reset(&mut self) {
        self.d.fill([0.0; 2]);
    }

    pub fn all(&self) -> Cells {
        Cells { i0: 0, j0: 0, i1: self.gw, j1: self.gh }
    }

    /// The field in `c` as little endian f32 pairs, for the GPU.
    pub fn bytes_of(&self, c: Cells, out: &mut Vec<u8>) {
        out.clear();
        out.reserve((c.i1 - c.i0) * (c.j1 - c.j0) * 8);
        for j in c.j0..c.j1 {
            for v in &self.d[j * self.gw + c.i0..j * self.gw + c.i1] {
                out.extend_from_slice(&v[0].to_le_bytes());
                out.extend_from_slice(&v[1].to_le_bytes());
            }
        }
    }

    /// The offset at a document position (bilinear between grid points).
    #[cfg(test)]
    pub fn at(&self, p: [f32; 2]) -> [f32; 2] {
        sample(&self.d, self.gw, self.gh, 0, self.gh, [p[0] / self.cell, p[1] / self.cell])
    }

    /// One dab of `mode` at `c` with `radius` and `strength` (0..1); `delta` is how far
    /// the pen moved since the last dab (push), `dt` the seconds since it (held modes).
    /// Returns the grid points it changed.
    pub fn dab(&mut self, mode: Mode, c: [f32; 2], radius: f32, strength: f32, delta: [f32; 2], dt: f32) -> Option<Cells> {
        let r = radius.max(1.0);
        let s = strength.clamp(0.0, 1.0);
        // How far any point moves in this dab, so the rows read from are known.
        let reach = match mode {
            Mode::Push => delta[0].hypot(delta[1]) * s,
            Mode::Reconstruct => 0.0,
            _ => r * 0.5,
        };
        let cell = self.cell;
        let lo = |v: f32| ((v / cell).floor().max(0.0)) as usize;
        let i0 = lo(c[0] - r);
        let j0 = lo(c[1] - r);
        let i1 = (((c[0] + r) / cell).ceil() as usize + 1).min(self.gw);
        let j1 = (((c[1] + r) / cell).ceil() as usize + 1).min(self.gh);
        if i0 >= i1 || j0 >= j1 {
            return None;
        }
        let m = (reach / cell).ceil() as usize + 2;
        let (rj0, rj1) = (j0.saturating_sub(m), (j1 + m).min(self.gh));
        let gw = self.gw;
        self.prev.resize(gw * self.gh, [0.0; 2]);
        self.prev[rj0 * gw..rj1 * gw].copy_from_slice(&self.d[rj0 * gw..rj1 * gw]);
        // Per dab rates: twirl turns up to 1.5 rad a second at full strength, pinch and
        // bloat move up to 60% of the distance to the middle a second.
        let dt = dt.clamp(0.0, 0.1);
        for j in j0..j1 {
            for i in i0..i1 {
                let p = [i as f32 * cell, j as f32 * cell];
                let o = [p[0] - c[0], p[1] - c[1]];
                let dist = o[0].hypot(o[1]);
                if dist >= r {
                    continue;
                }
                let t = 1.0 - (dist / r) * (dist / r);
                let f = t * t;
                let k = j * gw + i;
                if mode == Mode::Reconstruct {
                    let a = 1.0 - (f * s * 8.0 * dt.max(0.016)).min(1.0);
                    self.d[k] = [self.d[k][0] * a, self.d[k][1] * a];
                    continue;
                }
                // How the paint at p moves in this dab.
                let v = match mode {
                    Mode::Push => [delta[0] * f * s, delta[1] * f * s],
                    Mode::TwirlRight | Mode::TwirlLeft => {
                        let dir = if mode == Mode::TwirlRight { 1.0 } else { -1.0 };
                        let (sn, cs) = (dir * 1.5 * s * f * dt).sin_cos();
                        [o[0] * cs - o[1] * sn - o[0], o[0] * sn + o[1] * cs - o[1]]
                    }
                    Mode::Pinch => [-o[0] * 0.6 * s * f * dt, -o[1] * 0.6 * s * f * dt],
                    _ => [o[0] * 0.6 * s * f * dt, o[1] * 0.6 * s * f * dt],
                };
                // The colour now at p is the one that was at p - v.
                let q = [(p[0] - v[0]) / cell, (p[1] - v[1]) / cell];
                let old = sample(&self.prev, gw, self.gh, rj0, rj1, q);
                self.d[k] = [old[0] - v[0], old[1] - v[1]];
            }
        }
        Some(Cells { i0, j0, i1, j1 })
    }
}

/// Bilinear sample of a grid at grid coordinates `q`, reading only rows [rj0, rj1).
fn sample(d: &[[f32; 2]], gw: usize, gh: usize, rj0: usize, rj1: usize, q: [f32; 2]) -> [f32; 2] {
    let x = q[0].clamp(0.0, (gw - 1) as f32);
    let y = q[1].clamp(rj0 as f32, (rj1.min(gh) - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(gw - 1), (y0 + 1).min(rj1 - 1));
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let g = |i: usize, j: usize| d[j * gw + i];
    let (a, b, c, e) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    let l = |u: f32, v: f32, t: f32| u + (v - u) * t;
    [l(l(a[0], b[0], tx), l(c[0], e[0], tx), ty), l(l(a[1], b[1], tx), l(c[1], e[1], tx), ty)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_stays_small_for_big_documents() {
        let f = Field::new(10000, 8000);
        assert!(f.gw * f.gh < 300_000, "{} x {}", f.gw, f.gh);
        assert!(Field::new(800, 600).cell == 4.0);
    }

    #[test]
    fn push_moves_paint_along_and_restore_brings_it_back() {
        let mut f = Field::new(400, 400);
        f.dab(Mode::Push, [200.0, 200.0], 80.0, 1.0, [20.0, 0.0], 0.016);
        // The middle now shows what was 20 px to its left.
        let d = f.at([200.0, 200.0]);
        assert!((d[0] + 20.0).abs() < 0.5 && d[1].abs() < 0.5, "{d:?}");
        // Outside the brush nothing moved.
        assert_eq!(f.at([20.0, 20.0]), [0.0, 0.0]);
        for _ in 0..200 {
            f.dab(Mode::Reconstruct, [200.0, 200.0], 120.0, 1.0, [0.0; 2], 0.05);
        }
        let d = f.at([200.0, 200.0]);
        assert!(d[0].abs() < 0.05, "{d:?}");
    }

    #[test]
    fn pinch_and_bloat_point_opposite_ways() {
        let mut p = Field::new(200, 200);
        let mut b = Field::new(200, 200);
        for _ in 0..10 {
            p.dab(Mode::Pinch, [100.0, 100.0], 60.0, 1.0, [0.0; 2], 0.05);
            b.dab(Mode::Bloat, [100.0, 100.0], 60.0, 1.0, [0.0; 2], 0.05);
        }
        // Pinch: a point right of the middle takes its colour from further out.
        assert!(p.at([120.0, 100.0])[0] > 0.5);
        assert!(b.at([120.0, 100.0])[0] < -0.5);
        assert!(p.at([100.0, 100.0])[0].abs() < 0.01);
    }
}
