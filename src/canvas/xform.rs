//! The geometry of a free transform: affine, perspective and warp.

use crate::gpu::Tex;
use super::IRect;
use super::together::Part;

/// Free transform in progress: floating pixels shown scaled and rotated over the rest.
pub struct Xform {
    pub layer: u64,
    pub(super) src: Tex,
    /// The layer with the floating pixels cut out (only when transforming a selection).
    pub(super) base: Option<Tex>,
    /// Where the floating pixels came from.
    pub rect: IRect,
    /// Document position of their centre now.
    pub center: [f32; 2],
    pub sx: f32,
    pub sy: f32,
    /// Radians.
    pub rot: f32,
    pub mode: XMode,
    /// Perspective: document positions of the corners (top left, top right, bottom
    /// right, bottom left).
    pub quad: [[f32; 2]; 4],
    /// Warp: 4 x 4 bezier control points in document space, row by row.
    pub mesh: [[f32; 2]; 16],
    /// The selection that was lifted, so it can follow the pixels (row major, document size).
    pub(super) sel_mask: Option<Vec<u8>>,
    /// The layer has a source, which takes the change (source.rs).
    pub(super) sourced: bool,
    /// Several layers and masks at once: `layer` is 0 then and `src` empty (together.rs).
    pub(super) parts: Vec<Part>,
    /// The reference point, from the middle of the floating pixels.
    pub pivot: [f32; 2],
    /// Mesh, cage and puppet (bend.rs).
    pub bend: Option<Box<super::Bend>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum XMode {
    Free,
    Perspective,
    Warp,
    /// These three end in a net of triangles (bend.rs).
    Mesh,
    Cage,
    Puppet,
}

/// Homography from the unit square to a quad (TL, TR, BR, BL), row major 3 x 3.
pub fn homography(q: [[f32; 2]; 4]) -> [f32; 9] {
    let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = q;
    let (sx, sy) = (x0 - x1 + x2 - x3, y0 - y1 + y2 - y3);
    let (mut g, mut h) = (0.0, 0.0);
    if sx.abs() > 1e-6 || sy.abs() > 1e-6 {
        let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
        let den = dx1 * dy2 - dx2 * dy1;
        if den.abs() > 1e-9 {
            g = (sx * dy2 - dx2 * sy) / den;
            h = (dx1 * sy - sx * dy1) / den;
        }
    }
    [x1 - x0 + g * x1, x3 - x0 + h * x3, x0, y1 - y0 + g * y1, y3 - y0 + h * y3, y0, g, h, 1.0]
}

pub fn invert3(m: [f32; 9]) -> Option<[f32; 9]> {
    let [a, b, c, d, e, f, g, h, i] = m.map(|v| v as f64);
    let det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g);
    if det.abs() < 1e-12 {
        return None;
    }
    let r = [
        (e * i - f * h) / det,
        (c * h - b * i) / det,
        (b * f - c * e) / det,
        (f * g - d * i) / det,
        (a * i - c * g) / det,
        (c * d - a * f) / det,
        (d * h - e * g) / det,
        (b * g - a * h) / det,
        (a * e - b * d) / det,
    ];
    Some(r.map(|v| v as f32))
}

pub(crate) fn apply3(m: &[f32; 9], p: [f32; 2]) -> [f32; 2] {
    let w = m[6] * p[0] + m[7] * p[1] + m[8];
    [(m[0] * p[0] + m[1] * p[1] + m[2]) / w, (m[3] * p[0] + m[4] * p[1] + m[5]) / w]
}

fn bern(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    [s * s * s, 3.0 * t * s * s, 3.0 * t * t * s, t * t * t]
}

fn dbern(t: f32) -> [f32; 4] {
    let s = 1.0 - t;
    [-3.0 * s * s, 3.0 * s * s - 6.0 * t * s, 6.0 * t * s - 3.0 * t * t, 3.0 * t * t]
}

impl Xform {
    /// The whole picture of a file layer, where the layer has it now.
    pub(crate) fn of_file(layer: u64, src: Tex, f: &crate::source::FileLayer) -> Self {
        let p = &f.pts;
        let (w, h) = (src.w as f32, src.h as f32);
        let mut x = Xform {
            layer,
            rect: IRect::new(0, 0, src.w as i32, src.h as i32),
            src,
            base: None,
            center: [0.0; 2],
            sx: 1.0,
            sy: 1.0,
            rot: 0.0,
            mode: XMode::Free,
            quad: [[0.0; 2]; 4],
            mesh: [[0.0; 2]; 16],
            sel_mask: None,
            sourced: true,
            parts: Vec::new(),
            pivot: [0.0; 2],
            bend: None,
        };
        if p.len() == 16 {
            x.mode = XMode::Warp;
            x.mesh.copy_from_slice(p);
        } else {
            x.quad.copy_from_slice(p);
            match crate::source::box_of(p) {
                Some((rot, bw, bh)) => (x.rot, x.sx, x.sy) = (rot, bw / w, bh / h),
                None => x.mode = XMode::Perspective,
            }
        }
        let q = x.quad;
        x.center = [(q[0][0] + q[2][0]) * 0.5, (q[0][1] + q[2][1]) * 0.5];
        x
    }

    /// A shape layer's pixels, which sit at `rect`.
    pub(crate) fn of_shape(layer: u64, src: Tex, rect: IRect) -> Self {
        Xform { sourced: true, ..Self::over(layer, src, rect, None) }
    }

    /// Pixels that sit at `rect`, still untouched.
    pub(super) fn over(layer: u64, src: Tex, rect: IRect, sel_mask: Option<Vec<u8>>) -> Self {
        let f = |v: i32| v as f32;
        let quad = [[f(rect.x0), f(rect.y0)], [f(rect.x1), f(rect.y0)], [f(rect.x1), f(rect.y1)], [f(rect.x0), f(rect.y1)]];
        let center = [(quad[0][0] + quad[2][0]) * 0.5, (quad[0][1] + quad[2][1]) * 0.5];
        Xform { layer, src, base: None, rect, center, sx: 1.0, sy: 1.0, rot: 0.0, mode: XMode::Free, quad, mesh: [[0.0; 2]; 16], sel_mask, sourced: false, parts: Vec::new(), pivot: [0.0; 2], bend: None }
    }

    /// Whether the layer keeps what it is drawn from, so there are no pixels to bend.
    pub fn is_sourced(&self) -> bool {
        self.sourced
    }

    /// What the transform shader needs, without anything that stays behind.
    pub(super) fn uniform(&self) -> crate::gpu::XformUniform {
        let (s, c) = self.rot.sin_cos();
        let some = |v: f32| if v.abs() < 1e-4 { 1e-4 } else { v };
        let (sx, sy) = (some(self.sx), some(self.sy));
        let mut u = crate::gpu::XformUniform::affine([c / sx, -s / sy, s / sx, c / sy], self.center, self.size(), false);
        if self.mode != XMode::Free {
            u.mode = if self.mode == XMode::Perspective { 1 } else { 2 };
            let h = self.hinv();
            u.hinv = [[h[0], h[1], h[2], 0.0], [h[3], h[4], h[5], 0.0], [h[6], h[7], h[8], 0.0]];
            if self.mode == XMode::Warp {
                for k in 0..8 {
                    let (a, b) = (self.mesh[k * 2], self.mesh[k * 2 + 1]);
                    u.mesh[k] = [a[0], a[1], b[0], b[1]];
                }
            }
        }
        u
    }

    /// Where a document point goes.
    pub(crate) fn forward(&self, p: [f32; 2]) -> [f32; 2] {
        let [w, h] = self.size();
        let l = [p[0] - self.rect.x0 as f32, p[1] - self.rect.y0 as f32];
        match self.mode {
            XMode::Free => self.to_doc([l[0] - w * 0.5, l[1] - h * 0.5]),
            XMode::Perspective => apply3(&homography(self.quad), [l[0] / w, l[1] / h]),
            XMode::Warp => self.patch([l[0] / w, l[1] / h]).0,
            _ => self.bend.as_ref().map_or(p, |b| b.forward(l, [w, h])),
        }
    }

    /// How many times longer things get, on average.
    pub(crate) fn growth(&self) -> f32 {
        let q = self.quad_now();
        let [w, h] = self.size();
        let area: f32 = (0..4).map(|i| q[i][0] * q[(i + 1) % 4][1] - q[(i + 1) % 4][0] * q[i][1]).sum();
        (area.abs() * 0.5 / (w * h)).sqrt()
    }

    /// The corners or warp points as a file layer keeps them.
    pub(crate) fn place_now(&self) -> Vec<[f32; 2]> {
        match self.mode {
            XMode::Warp => self.mesh.to_vec(),
            _ => self.quad_now().to_vec(),
        }
    }

    /// The four outer corners as they are now, whatever the mode.
    pub fn quad_now(&self) -> [[f32; 2]; 4] {
        match self.mode {
            XMode::Free => self.corners(),
            XMode::Perspective => self.quad,
            XMode::Warp => [self.mesh[0], self.mesh[3], self.mesh[15], self.mesh[12]],
            _ => {
                let [x0, y0, x1, y1] = [self.rect.x0, self.rect.y0, self.rect.x1, self.rect.y1].map(|v| v as f32);
                [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|p| self.forward(p))
            }
        }
    }

    /// Switches mode keeping the corners where they are. A warp starts as the current
    /// shape with its inner points spread evenly (through the perspective of the corners).
    pub fn set_mode(&mut self, m: XMode) {
        if m == self.mode {
            return;
        }
        let q = self.quad_now();
        match m {
            XMode::Perspective => self.quad = q,
            XMode::Warp => {
                let hm = homography(q);
                for j in 0..4 {
                    for i in 0..4 {
                        self.mesh[j * 4 + i] = apply3(&hm, [i as f32 / 3.0, j as f32 / 3.0]);
                    }
                }
            }
            // The bending ones are set up in bend.rs.
            _ => {}
        }
        self.mode = m;
    }

    /// Handles for the current mode (perspective corners or warp points).
    pub fn points(&self) -> &[[f32; 2]] {
        match self.mode {
            XMode::Free => &[],
            XMode::Perspective => &self.quad,
            XMode::Warp => &self.mesh,
            _ => self.bend.as_ref().map_or(&[], |b| &b.pts),
        }
    }

    pub fn points_mut(&mut self) -> &mut [[f32; 2]] {
        match self.mode {
            XMode::Free => &mut [],
            XMode::Perspective => &mut self.quad,
            XMode::Warp => &mut self.mesh,
            _ => self.bend.as_mut().map_or(&mut [], |b| &mut b.pts),
        }
    }

    fn patch(&self, uv: [f32; 2]) -> ([f32; 2], [f32; 2], [f32; 2]) {
        let (bu, bv, du, dv) = (bern(uv[0]), bern(uv[1]), dbern(uv[0]), dbern(uv[1]));
        let (mut p, mut pu, mut pv) = ([0.0f32; 2], [0.0f32; 2], [0.0f32; 2]);
        for j in 0..4 {
            for i in 0..4 {
                let c = self.mesh[j * 4 + i];
                for k in 0..2 {
                    p[k] += c[k] * bu[i] * bv[j];
                    pu[k] += c[k] * du[i] * bv[j];
                    pv[k] += c[k] * bu[i] * dv[j];
                }
            }
        }
        (p, pu, pv)
    }

    /// Where a document point comes from in the floating pixels (0..w, 0..h), the same
    /// mapping the transform shader uses.
    pub fn source_of(&self, d: [f32; 2], hinv: &[f32; 9]) -> [f32; 2] {
        let [w, h] = self.size();
        if self.mode == XMode::Free {
            let l = self.to_local(d);
            return [l[0] + w * 0.5, l[1] + h * 0.5];
        }
        let mut uv = apply3(hinv, d);
        if self.mode == XMode::Warp {
            for _ in 0..12 {
                let (p, pu, pv) = self.patch(uv);
                let r = [p[0] - d[0], p[1] - d[1]];
                let det = pu[0] * pv[1] - pv[0] * pu[1];
                if det.abs() < 1e-6 {
                    break;
                }
                let s = [(pv[1] * r[0] - pv[0] * r[1]) / det, (-pu[1] * r[0] + pu[0] * r[1]) / det];
                uv = [uv[0] - s[0], uv[1] - s[1]];
                if s[0] * s[0] + s[1] * s[1] < 1e-10 {
                    break;
                }
            }
        }
        [uv[0] * w, uv[1] * h]
    }

    /// Inverse homography of the current corners (identity in free mode).
    pub fn hinv(&self) -> [f32; 9] {
        if self.mode == XMode::Free {
            return [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        }
        invert3(homography(self.quad_now())).unwrap_or([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
    }
    pub fn size(&self) -> [f32; 2] {
        [self.rect.w() as f32, self.rect.h() as f32]
    }

    /// Document position of a point given in the floating pixels' own centred coordinates.
    pub fn to_doc(&self, l: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.rot.sin_cos();
        let (x, y) = (l[0] * self.sx, l[1] * self.sy);
        [self.center[0] + x * c - y * s, self.center[1] + x * s + y * c]
    }

    /// The inverse of `to_doc`.
    pub fn to_local(&self, d: [f32; 2]) -> [f32; 2] {
        let (s, c) = self.rot.sin_cos();
        let (x, y) = (d[0] - self.center[0], d[1] - self.center[1]);
        [(x * c + y * s) / self.sx, (-x * s + y * c) / self.sy]
    }

    /// Corners, clockwise from the top left.
    pub fn corners(&self) -> [[f32; 2]; 4] {
        let [w, h] = self.size();
        let (hw, hh) = (w * 0.5, h * 0.5);
        [self.to_doc([-hw, -hh]), self.to_doc([hw, -hh]), self.to_doc([hw, hh]), self.to_doc([-hw, hh])]
    }

    /// Everything the transformed pixels can cover (a bezier patch stays inside its points).
    pub(super) fn bounds(&self) -> IRect {
        if let Some(b) = &self.bend {
            return b.bounds();
        }
        let mut r = IRect::EMPTY;
        let pts: Vec<[f32; 2]> = match self.mode {
            XMode::Free => self.corners().to_vec(),
            _ => self.points().to_vec(),
        };
        for p in pts {
            r.add_circle(p[0], p[1], 1.0);
        }
        r
    }

    pub fn identity(&self) -> bool {
        let c0 = [(self.rect.x0 + self.rect.x1) as f32 * 0.5, (self.rect.y0 + self.rect.y1) as f32 * 0.5];
        if let Some(b) = &self.bend {
            return !b.touched;
        }
        self.mode == XMode::Free && self.sx == 1.0 && self.sy == 1.0 && self.rot == 0.0 && self.center == c0
    }
}
