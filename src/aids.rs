//! What helps to draw but is no part of the picture: guides, the perspective guide and the
//! centre of symmetry. They belong to the document and follow it when it is cropped,
//! resized, turned or mirrored.

use crate::canvas::{Canvas, Op};

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Aids {
    /// Guides: vertical (x) or horizontal (y) and their document position.
    pub guides: Vec<(bool, f32)>,
    /// Perspective guide: how many vanishing points (0 off) and where they are. With one
    /// point the second place holds `UPRIGHT` when the horizon runs from top to bottom.
    pub persp: u8,
    pub vps: [[f32; 2]; 3],
    /// Where the symmetry axes cross, in document pixels (None: the middle).
    pub sym_center: Option<[f32; 2]>,
}

const UPRIGHT: [f32; 2] = [0.0, 1.0];

impl Aids {
    /// The horizon of the perspective guide runs from top to bottom: the picture was
    /// turned by a quarter.
    pub fn upright(&self) -> bool {
        let [a, b, _] = self.vps;
        match self.persp {
            0 => false,
            1 => b == UPRIGHT,
            _ => (b[1] - a[1]).abs() > (b[0] - a[0]).abs(),
        }
    }

    fn follow(&mut self, m: &Follow) {
        for (vertical, at) in &mut self.guides {
            let q = m.map(if *vertical { [*at, 0.0] } else { [0.0, *at] });
            *vertical ^= m.swap;
            *at = q[if *vertical { 0 } else { 1 }];
        }
        for p in &mut self.vps[..self.persp as usize] {
            *p = m.map(*p);
        }
        if self.persp == 1 && m.swap {
            self.vps[1] = if self.vps[1] == UPRIGHT { [0.0; 2] } else { UPRIGHT };
        }
        self.sym_center = self.sym_center.map(|p| m.map(p));
    }
}

/// Where a point of the picture lands when the picture changes: x and y change places
/// first (a quarter turn), then each is scaled and moved.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Follow {
    swap: bool,
    k: [f64; 2],
    t: [f64; 2],
}

impl Follow {
    /// Canvas size and crop: the old top left corner lands at `by`.
    pub fn shift(by: [i32; 2]) -> Follow {
        Follow { swap: false, k: [1.0; 2], t: by.map(|v| v as f64) }
    }

    /// Image size.
    pub fn scale(from: [u32; 2], to: [u32; 2]) -> Follow {
        Follow { swap: false, k: [0, 1].map(|i| to[i] as f64 / from[i] as f64), t: [0.0; 2] }
    }

    /// Turning and mirroring a picture of `w` x `h`, numbered as in `Canvas::reorient`.
    pub fn turn(how: u8, w: u32, h: u32) -> Follow {
        let (w, h) = (w as f64, h as f64);
        let (swap, k, t) = match how {
            1 => (true, [-1.0, 1.0], [h, 0.0]),
            2 => (false, [-1.0, -1.0], [w, h]),
            3 => (true, [1.0, -1.0], [0.0, w]),
            4 => (false, [-1.0, 1.0], [w, 0.0]),
            _ => (false, [1.0, -1.0], [0.0, h]),
        };
        Follow { swap, k, t }
    }

    pub fn map(&self, p: [f32; 2]) -> [f32; 2] {
        let p = if self.swap { [p[1], p[0]] } else { p };
        [0, 1].map(|i| {
            let v = p[i] as f64 * self.k[i] + self.t[i];
            // There and back again ends on the whole pixel it came from.
            (if (v - v.round()).abs() < 5e-3 { v.round() } else { v }) as f32
        })
    }

    pub fn inverse(&self) -> Follow {
        let (k, t) = ([0, 1].map(|i| 1.0 / self.k[i]), [0, 1].map(|i| -self.t[i] / self.k[i]));
        match self.swap {
            true => Follow { swap: true, k: [k[1], k[0]], t: [t[1], t[0]] },
            false => Follow { swap: false, k, t },
        }
    }
}

impl Canvas {
    /// Moves the aids along with the picture and gives the step that takes them back. It
    /// holds the way, not the old places: a guide set since then comes along too.
    pub(crate) fn follow_aids(&mut self, m: Follow) -> Op {
        self.aids.follow(&m);
        Op::Aids(m.inverse())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn points_turn_with_the_picture() {
        // The pixel in the top left corner of 40 x 30: its outer corner lands on a corner.
        for (how, corner) in [(1, [30.0, 0.0]), (2, [40.0, 30.0]), (3, [0.0, 40.0]), (4, [40.0, 0.0]), (5, [0.0, 30.0])] {
            assert_eq!(Follow::turn(how, 40, 30).map([0.0, 0.0]), corner, "{how}");
        }
        assert_eq!(Follow::turn(1, 40, 30).map([10.0, 5.0]), [25.0, 10.0]);
        assert_eq!(Follow::turn(3, 40, 30).map([10.0, 5.0]), [5.0, 30.0]);
        assert_eq!(Follow::shift([-7, 4]).map([10.0, 5.0]), [3.0, 9.0]);
        assert_eq!(Follow::scale([40, 30], [80, 15]).map([10.0, 5.0]), [20.0, 2.5]);
    }

    #[test]
    fn there_and_back() {
        let a = Aids { guides: vec![(true, 333.0), (false, 77.0), (true, 12.5)], persp: 1, vps: [[-900.0, 41.0], [0.0; 2], [0.0; 2]], sym_center: Some([1001.0, 3.0]) };
        let mut all: Vec<Follow> = (1..=5).map(|h| Follow::turn(h, 1920, 1080)).collect();
        all.extend([Follow::shift([-300, 25]), Follow::scale([1920, 1080], [701, 97])]);
        for m in all {
            let mut b = a.clone();
            b.follow(&m);
            assert_ne!(a, b);
            assert_eq!(b.upright(), m.swap);
            b.follow(&m.inverse());
            let near = |x: f32, y: f32| (x - y).abs() < 1e-2;
            assert!(a.guides.iter().zip(&b.guides).all(|(x, y)| x.0 == y.0 && near(x.1, y.1)), "{m:?} {b:?}");
            assert!(a.vps == b.vps && a.sym_center == b.sym_center, "{m:?} {b:?}");
        }
    }
}
