//! Tile mode (wrap around), for seamless textures: the view repeats the picture on every
//! side and a dab that crosses an edge also paints on the opposite side. Nothing is copied:
//! the view shader wraps its lookups and each dab near an edge gets its shifted twins.

use crate::canvas::{Canvas, IRect};
use crate::gpu::StampInstance;

/// Folds the dabs from `start` on into the document and adds a twin across each edge a
/// dab reaches over.
pub fn wrap(st: &mut Vec<StampInstance>, start: usize, w: f32, h: f32) {
    let end = st.len();
    for i in start..end {
        let s = &mut st[i];
        s.pos = [s.pos[0].rem_euclid(w), s.pos[1].rem_euclid(h)];
        let s = *s;
        let r = s.radius;
        let xs = [0.0, if s.pos[0] - r < 0.0 { w } else { 0.0 }, if s.pos[0] + r > w { -w } else { 0.0 }];
        let ys = [0.0, if s.pos[1] - r < 0.0 { h } else { 0.0 }, if s.pos[1] + r > h { -h } else { 0.0 }];
        for (ix, &dx) in xs.iter().enumerate() {
            for (iy, &dy) in ys.iter().enumerate() {
                if (ix > 0 && dx == 0.0) || (iy > 0 && dy == 0.0) || (dx == 0.0 && dy == 0.0) {
                    continue;
                }
                st.push(StampInstance { pos: [s.pos[0] + dx, s.pos[1] + dy], ..s });
            }
        }
    }
}

/// The parts of `r` as the repeating picture shows them: where each lies in the document
/// (x, y), its place inside `r` (x, y) and its size.
pub fn pieces(r: IRect, w: u32, h: u32) -> impl Iterator<Item = ([u32; 2], [u32; 2], [u32; 2])> {
    let (w, h) = (w as i32, h as i32);
    let cut = |a: i32, b: i32, n: i32| {
        (a.div_euclid(n)..=(b - 1).div_euclid(n)).map(move |k| {
            let (s, e) = (a.max(k * n), b.min((k + 1) * n));
            ((s - k * n) as u32, (s - a) as u32, (e - s) as u32)
        })
    };
    cut(r.y0, r.y1, h).flat_map(move |y| cut(r.x0, r.x1, w).map(move |x| ([x.0, y.0], [x.1, y.1], [x.2, y.2])))
}

impl Canvas {
    /// Where a point of the repeating picture lies in the document.
    pub fn fold(&self, d: [f32; 2]) -> [f32; 2] {
        if self.wrap { [d[0].rem_euclid(self.w as f32), d[1].rem_euclid(self.h as f32)] } else { d }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dab(x: f32, y: f32) -> StampInstance {
        StampInstance { pos: [x, y], radius: 10.0, angle: 0.0, roundness: 1.0, hardness: 1.0, flow: 1.0, opacity: 1.0, seed: 0.0 }
    }

    #[test]
    fn a_dab_over_a_corner_paints_all_four_corners() {
        let mut v = vec![dab(105.0, -3.0), dab(50.0, 50.0)];
        wrap(&mut v, 0, 100.0, 80.0);
        let mut pos: Vec<[f32; 2]> = v.iter().map(|s| s.pos).collect();
        pos.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert_eq!(pos, vec![[5.0, -3.0], [5.0, 77.0], [50.0, 50.0], [105.0, -3.0], [105.0, 77.0]]);
    }
}
