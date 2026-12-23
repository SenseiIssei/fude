//! What helps to draw but is no part of the picture: guides, the perspective guide and the
//! centre of symmetry. They belong to the document and follow it when it is cropped,
//! resized, turned or mirrored. The .fude file keeps them: guides and the centre in a
//! block of their own, the perspective guide with the assistants (assist.rs).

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

    /// Guides and the centre of symmetry as a block after the layers of a .fude file.
    /// Empty when there are none. Version 0.3.0 skips the block.
    pub fn chunk(&self) -> Vec<u8> {
        if self.guides.is_empty() && self.sym_center.is_none() {
            return Vec::new();
        }
        let guides = &self.guides[..self.guides.len().min(u16::MAX as usize)];
        let mut b = vec![1u8, self.sym_center.is_some() as u8];
        for v in self.sym_center.unwrap_or_default() {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&(guides.len() as u16).to_le_bytes());
        for &(vertical, at) in guides {
            b.push(vertical as u8);
            b.extend_from_slice(&at.to_le_bytes());
        }
        block(b"GDLN", &b)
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

/// A block for the end of a .fude file: name, length, content.
pub(crate) fn block(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&name[..], &(body.len() as u32).to_le_bytes(), body].concat()
}

/// The last block called `name` that `read` understands, among those after a file's layers.
pub(crate) fn find_block<T>(ext: &[u8], name: &[u8; 4], read: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    let mut rest = ext;
    let mut found = None;
    while let Some(head) = rest.first_chunk::<8>() {
        let n = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some(body) = rest.get(8..8 + n) else { break };
        if &head[..4] == name {
            found = read(body).or(found);
        }
        rest = &rest[8 + n..];
    }
    found
}

pub(crate) type Lines = (Vec<(bool, f32)>, Option<[f32; 2]>);

/// The guides and the centre of symmetry that `Aids::chunk` wrote; None when the block is
/// missing or damaged.
pub(crate) fn find(ext: &[u8]) -> Option<Lines> {
    find_block(ext, b"GDLN", |b| {
        let f = |b: &[u8]| Some(f32::from_le_bytes(b.try_into().ok()?)).filter(|v| v.is_finite());
        if *b.first()? != 1 {
            return None;
        }
        let center = [f(b.get(2..6)?)?, f(b.get(6..10)?)?];
        let n = u16::from_le_bytes(b.get(10..12)?.try_into().ok()?) as usize;
        let guides = b.get(12..12 + n * 5)?.chunks_exact(5).map(|g| Some((g[0] != 0, f(&g[1..])?))).collect::<Option<_>>()?;
        Some((guides, (b[1] != 0).then_some(center)))
    })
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
    /// Guides, vanishing points, the centre of symmetry or tile mode changed: no undo step,
    /// but something to save.
    pub(crate) fn touch(&mut self) {
        self.modified = true;
        self.revision += 1;
    }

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
    fn guides_and_centre_survive_the_file() {
        assert!(Aids::default().chunk().is_empty() && find(&[]).is_none());
        for a in [
            Aids { guides: vec![(true, 333.0), (false, -7.25)], sym_center: Some([10.5, 3.0]), ..Default::default() },
            Aids { guides: vec![(false, 1.0)], ..Default::default() },
            Aids { sym_center: Some([0.0, 9.0]), ..Default::default() },
        ] {
            // Between blocks of other kinds, known or not.
            let ext = [block(b"ASST", &[9, 9]), a.chunk(), block(b"NEXT", &[1, 2, 3])].concat();
            assert_eq!(find(&ext), Some((a.guides.clone(), a.sym_center)));
            // Cut off anywhere it is left out, never half read.
            let own = a.chunk();
            assert!((0..own.len()).all(|n| find(&own[..n]).is_none()));
            assert!((0..own.len() - 8).all(|n| find(&block(b"GDLN", &own[8..8 + n])).is_none()));
        }
        // Not a number, for a guide or the centre.
        let bad = |a: Aids| find(&a.chunk()).is_none();
        assert!(bad(Aids { guides: vec![(true, f32::NAN)], ..Default::default() }));
        assert!(bad(Aids { sym_center: Some([0.0, f32::INFINITY]), ..Default::default() }));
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
