//! The document on the GPU: layers, the stroke mask, compositing, selection and history.

use crate::adjust::Adjust;
use crate::depth::Depth;
use crate::fill::Fill;
use crate::source::Source;
use crate::raster;
use crate::style::Style;
use crate::stylegpu::Styled;
use crate::gpu::{self, cflag, CompUniform, FilterUniform, Gpu, StampGlobals, StampInstance, Tex};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const EMPTY: IRect = IRect { x0: i32::MAX, y0: i32::MAX, x1: i32::MIN, y1: i32::MIN };
    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        Self { x0, y0, x1, y1 }
    }
    pub fn full(w: u32, h: u32) -> Self {
        Self::new(0, 0, w as i32, h as i32)
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn union(&self, o: &IRect) -> IRect {
        IRect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }
    pub fn intersect(&self, o: &IRect) -> IRect {
        IRect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1))
    }
    pub fn add_circle(&mut self, x: f32, y: f32, r: f32) {
        let r = r + 2.0;
        *self = self.union(&IRect::new(
            (x - r).floor() as i32,
            (y - r).floor() as i32,
            ((x + r).ceil() as i32).saturating_add(1),
            ((y + r).ceil() as i32).saturating_add(1),
        ));
    }
    /// Nothing for an empty one, also when its corners are as far apart as numbers go.
    pub fn w(&self) -> u32 {
        self.x1.saturating_sub(self.x0).max(0) as u32
    }
    pub fn h(&self) -> u32 {
        self.y1.saturating_sub(self.y0).max(0) as u32
    }
}

/// Layer blend modes. The index is what files store, so new modes go at the end;
/// `BLEND_MENU` gives Photoshop's order for the menu.
pub const BLEND_NAMES: [&str; 27] = [
    "Normal",
    "Multiply",
    "Screen",
    "Overlay",
    "Darken",
    "Lighten",
    "Color Dodge",
    "Color Burn",
    "Hard Light",
    "Soft Light",
    "Difference",
    "Exclusion",
    "Add",
    "Subtract",
    "Hue",
    "Saturation",
    "Color",
    "Luminosity",
    "Linear Burn",
    "Linear Light",
    "Vivid Light",
    "Pin Light",
    "Hard Mix",
    "Divide",
    "Darker Color",
    "Lighter Color",
    "Dissolve",
];

/// The blend menu in Photoshop's order and groups.
pub const BLEND_MENU: [&[u32]; 6] = [&[0, 26], &[4, 1, 7, 18, 24], &[5, 2, 6, 12, 25], &[3, 9, 8, 20, 19, 21, 22], &[10, 11, 13, 23], &[14, 15, 16, 17]];

pub struct Layer {
    pub id: u64,
    pub name: String,
    pub tex: Tex,
    pub opacity: f32,
    pub blend: u32,
    pub visible: bool,
    pub lock_alpha: bool,
    /// Clipping mask: only shows where the nearest unclipped layer below has paint.
    pub clip: bool,
    /// Bumped on every pixel change; thumbnails compare against it.
    pub rev: u64,
    /// A group has no pixels of its own (a 1 x 1 placeholder texture). Its layers sit
    /// directly below it in the list, in one unbroken run.
    pub group: bool,
    /// Id of the group this layer is in, 0 at the top level.
    pub parent: u64,
    /// Group shown open in the layers panel.
    pub open: bool,
    /// Layer mask (one byte per pixel, white shows), and whether it is switched on.
    pub mask: Option<Tex>,
    pub mask_on: bool,
    /// Document position of the texture's top left corner. A layer nobody is working on
    /// is kept only as big as its paint (`compact_idle`); every edit first makes it whole
    /// again (`ensure_full`), so all editing code sees a document-sized texture.
    pub origin: [i32; 2],
    /// `rev` when the layer was last looked at for shrinking.
    pub(crate) seen_rev: u64,
    /// An adjustment layer: no pixels, `tex` is its 256 x 1 table.
    pub adjust: Option<Box<Adjust>>,
    /// A fill layer: no pixels, `tex` is what its settings need (fill.rs).
    pub fill: Option<Box<Fill>>,
    /// Layer style: effects like a drop shadow or a stroke (style.rs).
    pub style: Option<Box<Styled>>,
    /// Where the pixels are drawn from, when they are not painted (source.rs).
    pub source: Option<Box<Source>>,
    /// An animated layer's drawings (anim.rs); `tex` holds the one under the playhead.
    pub track: Option<Box<crate::anim::Track>>,
}

/// Name, opacity, blend, visible, lock alpha, clip, parent, mask on: what a "Layer
/// properties" step restores.
pub type LayerProps = (String, f32, u32, bool, bool, bool, u64, bool);

impl Layer {
    pub fn props(&self) -> LayerProps {
        (self.name.clone(), self.opacity, self.blend, self.visible, self.lock_alpha, self.clip, self.parent, self.mask_on)
    }

    /// Holds pixels of its own (not a group, not an adjustment or fill layer).
    pub fn pixels(&self) -> bool {
        !self.group && !self.computed()
    }

    /// Worked out from settings (an adjustment or fill layer); painting goes to its mask.
    pub fn computed(&self) -> bool {
        self.adjust.is_some() || self.fill.is_some()
    }

    /// The mask as the compositor uses it: present and switched on.
    pub fn live_mask(&self) -> Option<&Tex> {
        self.mask.as_ref().filter(|_| self.mask_on)
    }
}

/// What the compositor draws: a layer, or a group drawn on its own first and then
/// blended as one picture.
pub(crate) enum Node {
    Layer(usize),
    /// One effect of a layer's style, drawn behind it.
    Fx(usize, usize),
    Group(usize, Vec<Node>),
    /// Onion skin number `.0`, for layer `.1` (onion.rs).
    Skin(usize, usize),
}

fn node_depth(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Layer(_) | Node::Fx(..) | Node::Skin(..) => 0,
            Node::Group(_, kids) => 1 + node_depth(kids),
        })
        .max()
        .unwrap_or(0)
}

fn node_count(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Layer(_) | Node::Fx(..) | Node::Skin(..) => 1,
            Node::Group(_, kids) => 1 + node_count(kids),
        })
        .sum()
}

/// Where a layer block lands when it moves in the stack.
#[derive(Clone, Copy)]
enum Place {
    /// Right above this layer's entry.
    Above(u64),
    /// Right below this layer's entry (the top of a group's contents).
    Below(u64),
    /// Where it is (only the parent changes).
    Stay,
}

#[derive(Clone, Copy)]
pub struct StrokeStyle {
    pub color: [f32; 3],
    pub opacity: f32,
    pub erase: bool,
    pub grain: f32,
    pub grain_scale: f32,
    /// Use the tip texture instead of the round tip.
    pub tip: bool,
    /// Use the paper texture instead of the built-in noise.
    pub paper: bool,
    /// Opacity from pressure and colour dynamics (dynamics.rs).
    pub extra: crate::dynamics::Wants,
    /// How the texture cuts in, and whether it is inverted (dual.rs).
    pub grain_mode: u32,
    pub grain_invert: bool,
    /// Second tip of a dual brush.
    pub dual: Option<crate::dual::DualStyle>,
}

impl StrokeStyle {
    /// A plain round stroke without grain.
    pub fn plain(color: [f32; 3], opacity: f32, erase: bool) -> Self {
        Self { color, opacity, erase, grain: 0.0, grain_scale: 1.0, tip: false, paper: false, extra: crate::dynamics::Wants { ceiling: false, colors: None }, grain_mode: 0, grain_invert: false, dual: None }
    }
}

pub(crate) struct ActiveStroke {
    pub(crate) style: StrokeStyle,
    pub(crate) layer: u64,
    /// Paints on the layer's mask instead of its pixels.
    pub(crate) on_mask: bool,
    pub(crate) bounds: IRect,
    pub(crate) mask_full: bool,
    pub(crate) smudge: Option<Smudge>,
    /// Opacity from pressure and colour dynamics: extra targets, only for such strokes.
    pub(crate) extra: Option<Box<crate::dynamics::StrokeExtra>>,
    /// Dual brush: each tip's own coverage, only for such strokes.
    pub(crate) dual: Option<Box<crate::dual::DualStroke>>,
}

/// A smudge stroke works on the layer directly, dab by dab.
pub(crate) struct Smudge {
    /// The layer as it was before the stroke; cropped into the undo step at the end.
    pub(crate) orig: Tex,
    /// Copy of one dab's surroundings, grown when a dab needs more room.
    tmp: Tex,
    tmp_size: u32,
    last: Option<[f32; 2]>,
    strength: f32,
    /// Brush colour and paint load for wet mixing.
    paint: [f32; 4],
    /// How far the stroke has gone, for the paint running out.
    travel: f32,
    /// Clone stamp or healing brush: copy from `orig` at this offset instead of smudging.
    clone: Option<crate::clone::Source>,
    /// Dodge, burn or sponge: the dabs go through the stroke mask instead.
    pub(crate) tone: Option<crate::tone::ToneStroke>,
}

/// A gradient being dragged out on the active layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gradient {
    pub a: [f32; 2],
    pub b: [f32; 2],
    /// Straight colours at the start and end.
    pub c0: [f32; 4],
    pub c1: [f32; 4],
    pub radial: bool,
    pub opacity: f32,
}

/// Free transform in progress: floating pixels shown scaled and rotated over the rest.
pub struct Xform {
    pub layer: u64,
    src: Tex,
    /// The layer with the floating pixels cut out (only when transforming a selection).
    base: Option<Tex>,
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
    sel_mask: Option<Vec<u8>>,
    /// The layer has a source, which takes the change (source.rs).
    sourced: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum XMode {
    Free,
    Perspective,
    Warp,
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
        let f = |v: i32| v as f32;
        let quad = [[f(rect.x0), f(rect.y0)], [f(rect.x1), f(rect.y0)], [f(rect.x1), f(rect.y1)], [f(rect.x0), f(rect.y1)]];
        let center = [(quad[0][0] + quad[2][0]) * 0.5, (quad[0][1] + quad[2][1]) * 0.5];
        Xform { layer, src, base: None, rect, center, sx: 1.0, sy: 1.0, rot: 0.0, mode: XMode::Free, quad, mesh: [[0.0; 2]; 16], sel_mask: None, sourced: true }
    }

    /// Where a document point goes.
    pub(crate) fn forward(&self, p: [f32; 2]) -> [f32; 2] {
        let [w, h] = self.size();
        let l = [p[0] - self.rect.x0 as f32, p[1] - self.rect.y0 as f32];
        match self.mode {
            XMode::Free => self.to_doc([l[0] - w * 0.5, l[1] - h * 0.5]),
            XMode::Perspective => apply3(&homography(self.quad), [l[0] / w, l[1] / h]),
            XMode::Warp => self.patch([l[0] / w, l[1] / h]).0,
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
            XMode::Free => {}
            XMode::Perspective => self.quad = q,
            XMode::Warp => {
                let hm = homography(q);
                for j in 0..4 {
                    for i in 0..4 {
                        self.mesh[j * 4 + i] = apply3(&hm, [i as f32 / 3.0, j as f32 / 3.0]);
                    }
                }
            }
        }
        self.mode = m;
    }

    /// Handles for the current mode (perspective corners or warp points).
    pub fn points(&self) -> &[[f32; 2]] {
        match self.mode {
            XMode::Free => &[],
            XMode::Perspective => &self.quad,
            XMode::Warp => &self.mesh,
        }
    }

    pub fn points_mut(&mut self) -> &mut [[f32; 2]] {
        match self.mode {
            XMode::Free => &mut [],
            XMode::Perspective => &mut self.quad,
            XMode::Warp => &mut self.mesh,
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
    fn bounds(&self) -> IRect {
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
        self.mode == XMode::Free && self.sx == 1.0 && self.sy == 1.0 && self.rot == 0.0 && self.center == c0
    }
}

pub struct Selection {
    pub tex: Tex,
    pub mask: Vec<u8>,
    pub bounds: IRect,
    /// Outlines in document pixels, drawn as marching ants.
    pub outlines: Vec<Vec<[f32; 2]>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Filter {
    HueSat { hue: f32, sat: f32, light: f32 },
    BrightContrast { bright: f32, contrast: f32 },
    Invert,
    Desaturate,
    Blur { radius: i32 },
    FlipH,
    FlipV,
    Posterize { levels: f32 },
    Sharpen { amount: f32 },
    /// Per channel table set with `set_lut` (levels, curves); `keep` puts the brightness
    /// back afterwards (colour balance, photo filter).
    Lut { keep: bool },
    /// Degrees and length in pixels.
    MotionBlur { angle: f32, distance: f32 },
    Noise { amount: f32, mono: bool, seed: f32 },
    Unsharp { radius: i32, amount: f32, threshold: f32 },
    Pixelate { size: f32 },
    /// Brightness looked up in the table set with `set_lut`.
    GradientMap,
    /// Warped through the grid set with `set_liquify` (`cell` px between points).
    Liquify { cell: f32 },
}

/// One reversible step. Applying an op returns the op that undoes it.
pub enum Op {
    /// A region of a layer's pixels, or of its mask when `mask` is set.
    Pixels { layer: u64, x: u32, y: u32, tex: Tex, mask: bool },
    /// A selection change: the rectangle that changed, the outlines and whether there
    /// was a selection, from before.
    SelMask { w: u32, h: u32, r: IRect, bytes: Vec<u8>, outlines: Vec<Vec<[f32; 2]>>, had: bool },
    /// A region of the selection, painted in quick mask.
    Sel { x: u32, y: u32, tex: Tex },
    /// A layer's whole mask (None: no mask).
    Mask { id: u64, tex: Option<Tex> },
    Insert { index: usize, layer: Box<Layer> },
    Remove { id: u64 },
    Props { id: u64, props: LayerProps },
    Order { ids: Vec<u64> },
    /// The whole document changed size: every layer's pixels and masks at that size.
    Resize { w: u32, h: u32, texs: Vec<(u64, Tex)>, masks: Vec<(u64, Tex)> },
    /// An adjustment layer's settings.
    Adjust { id: u64, adj: Box<Adjust> },
    /// A fill layer's settings.
    Fill { id: u64, fill: Box<Fill> },
    /// What a layer is drawn from, with its pixels and their place when they changed too.
    Source { id: u64, source: Option<Box<Source>>, tex: Option<(Tex, [i32; 2])> },
    /// The drawing assistants before a change.
    Assist { list: Vec<crate::assist::Assist> },
    /// A layer's style (None: it had none).
    Style { id: u64, style: Option<Box<Style>> },
    /// The document's colour profile.
    Profile(crate::icc::DocProfile),
    /// The bit depth: every layer's pixels and origin in it.
    Depth { depth: Depth, texs: Vec<(u64, Tex, [i32; 2])> },
    /// The timeline: which drawing shows when.
    Anim(crate::anim::AnimState),
}

impl Op {
    fn bytes(&self) -> u64 {
        match self {
            Op::Pixels { tex, .. } | Op::Sel { tex, .. } => tex.bytes(),
            Op::SelMask { bytes, outlines, .. } => bytes.len() as u64 + outlines.iter().map(|o| o.len() as u64 * 8).sum::<u64>() + 64,
            Op::Mask { tex, .. } => tex.as_ref().map_or(64, |t| t.bytes()),
            Op::Insert { layer, .. } => {
                let (mask, fill, track) = (layer.mask.as_ref(), layer.fill.as_ref(), layer.track.as_ref());
                layer.tex.bytes() + mask.map_or(0, |m| m.bytes()) + fill.map_or(0, |f| f.bytes()) + track.map_or(0, |t| t.bytes())
            }
            Op::Anim(s) => s.bytes(),
            Op::Resize { texs, masks, .. } => texs.iter().chain(masks.iter()).map(|(_, t)| t.bytes()).sum(),
            Op::Depth { texs, .. } => texs.iter().map(|(_, t, _)| t.bytes()).sum(),
            Op::Fill { fill, .. } => fill.bytes(),
            Op::Source { tex: Some((t, _)), .. } => t.bytes(),
            Op::Assist { list } => 64 + list.len() as u64 * 36,
            _ => 64,
        }
    }
}

pub struct HistoryEntry {
    pub label: &'static str,
    pub(crate) ops: Vec<Op>,
    /// The animation frame the step was made on.
    frame: u32,
    /// The stroke's number in the time lapse, 0 for none.
    stroke: u32,
}

const UNDO_BUDGET: u64 = 320 * 1024 * 1024;
const UNDO_STEPS: usize = 100;

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub layers: Vec<Layer>,
    pub active: usize,
    /// What the colours mean, None is sRGB.
    pub profile: crate::icc::DocProfile,
    /// Bits per channel of layers and composites.
    pub depth: Depth,
    next_id: u64,
    pub(crate) comp: [Tex; 2],
    /// Ping-pong pairs for groups drawn on their own, one pair per nesting level that
    /// needs it. Empty while no group needs one.
    pub(crate) group_comp: Vec<[Tex; 2]>,
    final_idx: usize,
    comp_n: usize,
    /// Full size scratch, only alive while a filter preview is shown.
    scratch: Option<Tex>,
    tmp: Option<Tex>,
    pub lut: Option<Tex>,
    pub(crate) mask: Tex,
    pub sel: Option<Selection>,
    pub(crate) stroke: Option<ActiveStroke>,
    /// Quick mask: strokes paint the selection, shown as a red film.
    pub qm_on: bool,
    /// The film stands for no selection at all: all of it is clear.
    pub(crate) qm_blank: bool,
    pub(crate) qm_pipe: Option<crate::quickmask::QmPipe>,
    /// Radial symmetry for the stroke: axis count and centre.
    pub radial: Option<(u32, [f32; 2])>,
    /// Drawing assistants (assist.rs) and tile mode (tile.rs).
    pub assists: Vec<crate::assist::Assist>,
    pub wrap: bool,
    pub(crate) pending: Vec<StampInstance>,
    stamp_buf: wgpu::Buffer,
    stamp_cap: usize,
    pub(crate) dirty: Option<IRect>,
    pub(crate) full_dirty: bool,
    /// Working textures for layer styles, gone when nothing changes.
    pub(crate) style_tmp: Option<crate::stylegpu::StyleTmp>,
    pub move_offset: Option<(u64, [i32; 2])>,
    pub preview: Option<u64>,
    pub xform: Option<Xform>,
    xform_due: bool,
    pub grad: Option<Gradient>,
    grad_due: bool,
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub modified: bool,
    pub revision: u64,
    /// Painting goes to the active layer's mask instead of its pixels.
    pub edit_mask: bool,
    /// History memory limit in bytes (preferences).
    pub undo_budget: u64,
    /// Undo steps recorded so far, also those since dropped for room.
    pub steps_total: u64,
    /// The timeline, None for a still picture.
    pub anim: Option<Box<crate::anim::Anim>>,
    pub skins: crate::onion::Skins,
    /// The time lapse being recorded (lapse.rs).
    pub lapse: Option<Box<crate::lapse::Rec>>,
}

/// A copy of `src` for a document of another size: moved by `offset`, or scaled without one.
fn resized(gpu: &mut Gpu, src: &Tex, w: u32, h: u32, offset: Option<[i32; 2]>) -> Tex {
    let (ow, oh) = (src.w, src.h);
    let depth = Depth::of(src.format);
    let tex = Tex::layer(&gpu.device, "layer", w, h, depth);
    let mut enc = gpu.encoder("resize");
    match offset {
        Some([dx, dy]) => {
            gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::TRANSPARENT);
            let dst = IRect::new(dx, dy, dx + ow as i32, dy + oh as i32).intersect(&IRect::full(w, h));
            if !dst.is_empty() {
                let s = (dst.x0 - dx, dst.y0 - dy);
                gpu::copy_region(&mut enc, &src.texture, (s.0 as u32, s.1 as u32), &tex.texture, (dst.x0 as u32, dst.y0 as u32), dst.w(), dst.h());
            }
        }
        None => {
            let u = gpu::XformUniform::affine(
                [ow as f32 / w as f32, 0.0, 0.0, oh as f32 / h as f32],
                [w as f32 * 0.5, h as f32 * 0.5],
                [ow as f32, oh as f32],
                false,
            );
            let off = gpu.arena.push(&u);
            let view = &src.view;
            let bind = gpu.pair_bind::<gpu::XformUniform>(view, view);
            let mut pass = gpu::load_pass(&mut enc, &tex.view, "scale");
            pass.set_pipeline(&gpu.pipes(depth).xform);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
    }
    gpu.submit(enc);
    tex
}

fn premul(c: [f32; 3], a: f32) -> wgpu::Color {
    wgpu::Color { r: (c[0] * a) as f64, g: (c[1] * a) as f64, b: (c[2] * a) as f64, a: a as f64 }
}

impl Canvas {
    pub fn new(gpu: &Gpu, w: u32, h: u32, background: Option<[f32; 3]>, depth: Depth) -> Self {
        let d = &gpu.device;
        let stamp_cap = 4096;
        let mut c = Self {
            w,
            h,
            layers: Vec::new(),
            active: 0,
            profile: None,
            depth,
            next_id: 1,
            comp: [Tex::layer(d, "composite a", w, h, depth), Tex::layer(d, "composite b", w, h, depth)],
            group_comp: Vec::new(),
            final_idx: 0,
            comp_n: usize::MAX,
            scratch: None,
            tmp: None,
            lut: None,
            mask: Tex::new(
                d,
                "stroke mask",
                w,
                h,
                gpu::MASK_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_DST,
            ),
            sel: None,
            stroke: None,
            qm_on: false,
            qm_blank: false,
            qm_pipe: None,
            radial: None,
            assists: Vec::new(),
            wrap: false,
            pending: Vec::with_capacity(1024),
            stamp_buf: Self::make_stamp_buf(gpu, stamp_cap),
            stamp_cap,
            dirty: None,
            full_dirty: true,
            style_tmp: None,
            move_offset: None,
            preview: None,
            xform: None,
            xform_due: false,
            grad: None,
            grad_due: false,
            undo: Vec::new(),
            redo: Vec::new(),
            modified: false,
            revision: 0,
            edit_mask: false,
            undo_budget: UNDO_BUDGET,
            steps_total: 0,
            anim: None,
            skins: Default::default(),
            lapse: None,
        };
        match background {
            Some(col) => {
                c.add_layer_raw(gpu, "Paper", Some((col, 1.0)), 0);
            }
            None => {
                c.add_layer_raw(gpu, "Layer 1", None, 0);
            }
        }
        if background.is_some() {
            let i = c.add_layer_raw(gpu, "Layer 1", None, 1);
            c.active = i;
        }
        c.modified = false;
        c
    }

    fn make_stamp_buf(gpu: &Gpu, cap: usize) -> wgpu::Buffer {
        gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stamps"),
            size: (cap * std::mem::size_of::<StampInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn final_tex(&self) -> &Tex {
        &self.comp[self.final_idx]
    }

    pub fn full(&self) -> IRect {
        IRect::full(self.w, self.h)
    }

    pub fn mark_dirty(&mut self, r: IRect) {
        let r = r.intersect(&self.full());
        if r.is_empty() {
            return;
        }
        self.dirty = Some(match self.dirty {
            Some(d) => d.union(&r),
            None => r,
        });
    }

    pub fn mark_all_dirty(&mut self) {
        self.full_dirty = true;
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn create_layer(&mut self, gpu: &Gpu, name: &str, fill: Option<([f32; 3], f32)>) -> Layer {
        let id = self.new_id();
        let tex = Tex::layer(&gpu.device, name, self.w, self.h, self.depth);
        let mut enc = gpu.encoder("new layer");
        let color = match fill {
            Some((c, a)) => premul(c, a),
            None => wgpu::Color::TRANSPARENT,
        };
        gpu::clear_pass(&mut enc, &tex.view, color);
        gpu.queue.submit(std::iter::once(enc.finish()));
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, rev: 1, group: false, parent: 0, open: true, mask: None, mask_on: true, origin: [0, 0], seen_rev: 0, adjust: None, fill: None, style: None, source: None, track: None }
    }

    /// A group entry: no pixels, so only a 1 x 1 placeholder texture.
    pub fn create_group(&mut self, gpu: &Gpu, name: &str) -> Layer {
        let id = self.new_id();
        let tex = Tex::layer(&gpu.device, "group", 1, 1, self.depth);
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, rev: 1, group: true, parent: 0, open: true, mask: None, mask_on: true, origin: [0, 0], seen_rev: 0, adjust: None, fill: None, style: None, source: None, track: None }
    }

    /// An adjustment layer: no pixels, only its 256 entry table.
    pub fn create_adjust(&mut self, gpu: &Gpu, name: &str, adj: Adjust) -> Layer {
        let mut l = self.create_group(gpu, name);
        l.group = false;
        l.tex = Tex::layer(&gpu.device, "adjustment", 256, 1, self.depth);
        gpu.write_raw(&l.tex.texture, 0, 0, 256, 1, &self.depth.pack(&adj.table(self.depth)));
        l.adjust = Some(Box::new(adj));
        l
    }

    /// Writes layer `i`'s adjustment table to the GPU after its settings changed.
    pub(crate) fn write_adjust(&mut self, gpu: &Gpu, i: usize) {
        let l = &mut self.layers[i];
        if let Some(a) = &l.adjust {
            if l.tex.format != self.depth.format() {
                l.tex = Tex::layer(&gpu.device, "adjustment", 256, 1, self.depth);
            }
            gpu.write_raw(&l.tex.texture, 0, 0, 256, 1, &self.depth.pack(&a.table(self.depth)));
            l.rev += 1;
            self.full_dirty = true;
        }
    }

    /// Adds an adjustment layer in the new layer slot; the selection, if any, becomes
    /// its mask (like Photoshop), otherwise it has none until painted on.
    pub fn add_adjust(&mut self, gpu: &Gpu, adj: Adjust) {
        let name = self.unique_name(adj.name());
        let layer = self.create_adjust(gpu, &name, adj);
        self.add_masked(gpu, layer, "New adjustment layer");
    }

    /// Adds a layer worked out from settings, with the selection as its mask.
    pub(crate) fn add_masked(&mut self, gpu: &Gpu, mut layer: Layer, label: &'static str) {
        let (at, parent) = self.new_slot();
        layer.parent = parent;
        if let Some(s) = &self.sel {
            let tex = Tex::mask(&gpu.device, "layer mask", self.w, self.h);
            gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &s.mask, 1);
            layer.mask = Some(tex);
        }
        let id = layer.id;
        let at = at.min(self.layers.len());
        self.layers.insert(at, layer);
        self.active = at;
        self.full_dirty = true;
        self.push_history(label, vec![Op::Remove { id }]);
    }

    /// Changes an adjustment layer's settings while its dialog is open, with no history
    /// step (`commit_adjust` makes one when the dialog is applied).
    pub fn set_adjust(&mut self, gpu: &Gpu, id: u64, adj: Adjust) {
        let Some(i) = self.index_of(id) else { return };
        if self.layers[i].adjust.as_deref().is_some_and(|a| *a != adj) {
            self.layers[i].adjust = Some(Box::new(adj));
            self.write_adjust(gpu, i);
        }
    }

    /// One history step from `old` to the layer's current settings.
    pub fn commit_adjust(&mut self, id: u64, old: Adjust) {
        let Some(i) = self.index_of(id) else { return };
        if self.layers[i].adjust.as_deref().is_some_and(|a| *a != old) {
            self.push_history("Adjustment settings", vec![Op::Adjust { id, adj: Box::new(old) }]);
        }
    }

    pub fn active_adjust(&self) -> Option<&Adjust> {
        self.layers.get(self.active).and_then(|l| l.adjust.as_deref())
    }

    // ---------- layer tree ----------

    /// True when layer `i` sits somewhere inside the group with id `group`.
    pub fn is_inside(&self, i: usize, group: u64) -> bool {
        let mut p = self.layers[i].parent;
        for _ in 0..64 {
            if p == 0 {
                return false;
            }
            if p == group {
                return true;
            }
            match self.index_of(p) {
                Some(j) => p = self.layers[j].parent,
                None => return false,
            }
        }
        false
    }

    /// Lowest index of layer `i`'s block: the layer itself, or a group with everything in it.
    pub fn block_start(&self, i: usize) -> usize {
        let l = &self.layers[i];
        if !l.group {
            return i;
        }
        let mut k = i;
        while k > 0 && self.is_inside(k - 1, l.id) {
            k -= 1;
        }
        k
    }

    /// Shown on the canvas: visible itself and every group around it visible.
    pub fn shows(&self, i: usize) -> bool {
        let mut j = i;
        for _ in 0..64 {
            let l = &self.layers[j];
            if !l.visible {
                return false;
            }
            match self.index_of(l.parent) {
                Some(p) if l.parent != 0 => j = p,
                _ => return true,
            }
        }
        true
    }

    /// The active layer when its pixels can be painted on (not a group or adjustment layer,
    /// and not drawn from a source).
    pub fn paint_index(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| l.pixels() && l.source.is_none()).map(|_| self.active)
    }

    /// The active layer when a stroke can go to it: to its mask, or to its pixels.
    fn stroke_index(&self) -> Option<usize> {
        if self.painting_mask() { self.mask_index() } else { self.paint_index() }
    }

    /// The active layer when it can have a mask (anything but a group).
    pub fn mask_index(&self) -> Option<usize> {
        self.layers.get(self.active).filter(|l| !l.group).map(|_| self.active)
    }

    /// The active layer is hidden, itself or by a hidden group around it.
    pub fn active_hidden(&self) -> bool {
        self.active < self.layers.len() && !self.shows(self.active)
    }

    /// The active layer has no pixels of its own (a group or an adjustment layer).
    pub fn active_no_pixels(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| !l.pixels())
    }

    pub fn active_is_group(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| l.group)
    }

    /// Where a new layer goes: inside the active group at its top, otherwise right above
    /// the active layer next to it. Returns (index, parent id).
    fn new_slot(&self) -> (usize, u64) {
        match self.layers.get(self.active) {
            Some(l) if l.group => (self.active, l.id),
            Some(l) => (self.active + 1, l.parent),
            None => (0, 0),
        }
    }

    /// Fixes a stack that breaks the rules (from a damaged file): every parent must be a
    /// group above its layers, and each group's layers must form one unbroken run.
    pub fn repair_tree(&mut self) {
        let mut chain: Vec<u64> = Vec::new();
        for i in (0..self.layers.len()).rev() {
            let p = self.layers[i].parent;
            match chain.iter().position(|&g| g == p) {
                Some(k) => chain.truncate(k + 1),
                None => {
                    chain.clear();
                    self.layers[i].parent = 0;
                }
            }
            if self.layers[i].group {
                chain.push(self.layers[i].id);
            }
        }
    }

    fn add_layer_raw(&mut self, gpu: &Gpu, name: &str, fill: Option<([f32; 3], f32)>, index: usize) -> usize {
        let layer = self.create_layer(gpu, name, fill);
        let index = index.min(self.layers.len());
        self.layers.insert(index, layer);
        self.full_dirty = true;
        index
    }

    pub fn unique_name(&self, base: &str) -> String {
        let mut n = self.layers.len() + 1;
        loop {
            let name = format!("{base} {n}");
            if !self.layers.iter().any(|l| l.name == name) {
                return name;
            }
            n += 1;
        }
    }

    // ---------- history ----------

    pub fn push_history(&mut self, label: &'static str, mut ops: Vec<Op>) {
        self.steps_total += 1;
        let stroke = self.lapse_step(&ops);
        // A layer waiting in the history needs no effect pictures.
        for op in &mut ops {
            if let Op::Insert { layer, .. } = op {
                layer.style.iter_mut().for_each(|s| s.free());
            }
        }
        if ops.is_empty() {
            return;
        }
        self.redo.clear();
        let frame = self.anim.as_ref().map_or(0, |a| a.frame);
        self.undo.push(HistoryEntry { label, ops, frame, stroke });
        self.modified = true;
        self.revision += 1;
        let mut total: u64 = self.undo.iter().flat_map(|e| e.ops.iter()).map(|o| o.bytes()).sum();
        while self.undo.len() > 1 && (total > self.undo_budget || self.undo.len() > UNDO_STEPS) {
            let e = self.undo.remove(0);
            total -= e.ops.iter().map(|o| o.bytes()).sum::<u64>();
        }
    }

    pub(crate) fn apply_op(&mut self, gpu: &Gpu, op: Op) -> Option<Op> {
        match op {
            Op::Pixels { layer, x, y, tex, mask } => {
                let i = self.index_of(layer)?;
                self.ensure_full(gpu, i);
                let l = &self.layers[i];
                let target = if mask { l.mask.as_ref()? } else { &l.tex };
                let cur = Tex::editable(&gpu.device, "undo", tex.w, tex.h, tex.format);
                let mut enc = gpu.encoder("undo pixels");
                gpu::copy_region(&mut enc, &target.texture, (x, y), &cur.texture, (0, 0), tex.w, tex.h);
                gpu::copy_region(&mut enc, &tex.texture, (0, 0), &target.texture, (x, y), tex.w, tex.h);
                gpu.queue.submit(std::iter::once(enc.finish()));
                self.layers[i].rev += 1;
                self.mark_dirty(IRect::new(x as i32, y as i32, (x + tex.w) as i32, (y + tex.h) as i32));
                Some(Op::Pixels { layer, x, y, tex: cur, mask })
            }
            Op::Sel { x, y, tex } => self.qm_apply(gpu, x, y, tex),
            op @ Op::SelMask { .. } => self.sel_swap(gpu, op),
            Op::Assist { list } => Some(self.assist_swap(list)),
            Op::Mask { id, tex } => {
                let i = self.index_of(id)?;
                self.ensure_full(gpu, i);
                let old = std::mem::replace(&mut self.layers[i].mask, tex);
                if self.layers[i].mask.is_none() && i == self.active {
                    self.edit_mask = false;
                }
                self.layers[i].rev += 1;
                self.full_dirty = true;
                Some(Op::Mask { id, tex: old })
            }
            Op::Insert { index, layer } => {
                let id = layer.id;
                let index = index.min(self.layers.len());
                self.layers.insert(index, *layer);
                self.active = index;
                self.full_dirty = true;
                Some(Op::Remove { id })
            }
            Op::Remove { id } => {
                let i = self.index_of(id)?;
                let mut layer = self.layers.remove(i);
                layer.style.iter_mut().for_each(|s| s.free());
                if self.active >= self.layers.len() {
                    self.active = self.layers.len().saturating_sub(1);
                }
                self.full_dirty = true;
                Some(Op::Insert { index: i, layer: Box::new(layer) })
            }
            Op::Anim(s) => Some(Op::Anim(self.anim_swap(gpu, s))),
            Op::Adjust { id, adj } => {
                let i = self.index_of(id)?;
                let old = self.layers[i].adjust.replace(adj)?;
                self.write_adjust(gpu, i);
                Some(Op::Adjust { id, adj: old })
            }
            Op::Fill { id, fill } => {
                let old = self.set_fill(gpu, id, *fill)?;
                Some(Op::Fill { id, fill: Box::new(old) })
            }
            Op::Source { id, source, tex } => self.swap_source(gpu, id, source, tex),
            Op::Style { id, style } => {
                let i = self.index_of(id)?;
                let old = self.set_style(i, style.map(|s| *s));
                Some(Op::Style { id, style: old.map(Box::new) })
            }
            Op::Profile(p) => Some(Op::Profile(self.swap_profile(p))),
            Op::Depth { depth, texs } => Some(self.swap_depth(gpu, depth, texs)),
            Op::Props { id, props } => {
                let i = self.index_of(id)?;
                let l = &mut self.layers[i];
                let inv = Op::Props { id, props: l.props() };
                (l.name, l.opacity, l.blend, l.visible, l.lock_alpha, l.clip, l.parent, l.mask_on) = props;
                self.full_dirty = true;
                Some(inv)
            }
            Op::Order { ids } => {
                let old: Vec<u64> = self.layers.iter().map(|l| l.id).collect();
                let active_id = self.layers.get(self.active).map(|l| l.id);
                let mut taken: Vec<Option<Layer>> = self.layers.drain(..).map(Some).collect();
                for id in &ids {
                    if let Some(pos) = old.iter().position(|o| o == id) {
                        if let Some(l) = taken[pos].take() {
                            self.layers.push(l);
                        }
                    }
                }
                self.layers.extend(taken.into_iter().flatten());
                if let Some(a) = active_id.and_then(|id| self.index_of(id)) {
                    self.active = a;
                }
                self.full_dirty = true;
                Some(Op::Order { ids: old })
            }
            Op::Resize { w, h, texs, masks } => {
                // Layers shrunk since are whole again before their pixels are swapped.
                self.ensure_all_full(gpu);
                let (ow, oh) = (self.w, self.h);
                let mut old = Vec::with_capacity(texs.len());
                for (id, tex) in texs {
                    if let Some(i) = self.index_of(id) {
                        let l = &mut self.layers[i];
                        old.push((id, std::mem::replace(&mut l.tex, tex)));
                        l.rev += 1;
                    }
                }
                let mut old_masks = Vec::with_capacity(masks.len());
                for (id, tex) in masks {
                    if let Some(i) = self.index_of(id) {
                        if let Some(m) = self.layers[i].mask.replace(tex) {
                            old_masks.push((id, m));
                        }
                    }
                }
                self.set_size(gpu, w, h);
                Some(Op::Resize { w: ow, h: oh, texs: old, masks: old_masks })
            }
        }
    }

    /// New document size: rebuilds the size bound working textures and drops anything
    /// tied to the old pixels (selection, previews).
    fn set_size(&mut self, gpu: &Gpu, w: u32, h: u32) {
        self.w = w;
        self.h = h;
        self.sel = None;
        (self.qm_on, self.qm_blank) = (false, false);
        // Fill layers have no pixels whose change would tell their effects to follow.
        self.layers.iter_mut().filter_map(|l| l.style.as_mut()).for_each(|s| s.free());
        self.mask = Tex::new(
            &gpu.device,
            "stroke mask",
            w,
            h,
            gpu::MASK_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
        );
        self.renew_working(gpu);
    }

    /// Makes the composites anew after the size or bit depth changed and drops previews.
    pub(crate) fn renew_working(&mut self, gpu: &Gpu) {
        let (d, w, h) = (&gpu.device, self.w, self.h);
        self.comp = [Tex::layer(d, "composite a", w, h, self.depth), Tex::layer(d, "composite b", w, h, self.depth)];
        self.group_comp.clear();
        self.final_idx = 0;
        self.comp_n = usize::MAX;
        self.scratch = None;
        self.tmp = None;
        self.lut = None;
        self.xform = None;
        self.xform_due = false;
        self.grad = None;
        self.grad_due = false;
        self.preview = None;
        self.move_offset = None;
        self.dirty = None;
        self.full_dirty = true;
    }

    /// Changes the document size for every layer as one history step. `offset` is where the
    /// old top left corner lands (canvas size, crop); `None` scales the pixels instead.
    pub fn resize(&mut self, gpu: &mut Gpu, w: u32, h: u32, offset: Option<[i32; 2]>, label: &'static str) {
        self.ensure_all_full(gpu);
        if (w, h) == (self.w, self.h) && offset.is_none_or(|o| o == [0, 0]) {
            return;
        }
        let (ow, oh) = (self.w, self.h);
        let frames = self.anim_map(gpu, None, w, &mut |gpu, px| {
            let src = Tex::layer(&gpu.device, "layer", ow, oh, Depth::U8);
            gpu.write_rgba(&src.texture, 0, 0, ow, oh, &px, 4);
            let tex = resized(gpu, &src, w, h, offset);
            gpu.read_rgba(&tex.texture, 0, 0, w, h)
        });
        let mut old = Vec::with_capacity(self.layers.len());
        for i in 0..self.layers.len() {
            if !self.layers[i].pixels() {
                continue;
            }
            let tex = resized(gpu, &self.layers[i].tex, w, h, offset);
            let l = &mut self.layers[i];
            old.push((l.id, std::mem::replace(&mut l.tex, tex)));
            l.rev += 1;
        }
        // Masks: one byte per pixel, resized on the CPU.
        let mut old_masks = Vec::new();
        for i in 0..self.layers.len() {
            let Some(src) = self.read_mask(gpu, i) else { continue };
            let px = match offset {
                Some([dx, dy]) => {
                    let mut out = vec![0u8; (w * h) as usize];
                    for y in 0..h as i32 {
                        let sy = y - dy;
                        if sy < 0 || sy >= oh as i32 {
                            continue;
                        }
                        for x in 0..w as i32 {
                            let sx = x - dx;
                            if sx >= 0 && sx < ow as i32 {
                                out[(y as u32 * w + x as u32) as usize] = src[(sy as u32 * ow + sx as u32) as usize];
                            }
                        }
                    }
                    out
                }
                None => crate::raster::resample_gray(&src, ow, oh, w, h),
            };
            let tex = Tex::mask(&gpu.device, "layer mask", w, h);
            gpu.write_rgba(&tex.texture, 0, 0, w, h, &px, 1);
            let l = &mut self.layers[i];
            if let Some(m) = l.mask.replace(tex) {
                old_masks.push((l.id, m));
            }
        }
        // The selection goes first, so undo brings it back once the size is right again.
        let mut ops: Vec<Op> = self.sel_op(None).into_iter().collect();
        self.set_size(gpu, w, h);
        ops.push(Op::Resize { w: ow, h: oh, texs: old, masks: old_masks });
        ops.extend(frames);
        if offset.is_none() {
            let k = ((w as f32 * h as f32) / (ow as f32 * oh as f32)).sqrt();
            ops.extend(self.scale_styles(k));
            ops.extend(self.scale_fills(gpu, k));
        }
        let (kx, ky) = (w as f32 / ow as f32, h as f32 / oh as f32);
        if let Some([dx, dy]) = offset {
            ops.extend(self.shift_fills(gpu, [dx as f32, dy as f32]));
        }
        ops.extend(self.map_assists(&|p| offset.map_or([p[0] * kx, p[1] * ky], |o| [p[0] + o[0] as f32, p[1] + o[1] as f32])));
        ops.extend(match offset {
            Some([dx, dy]) => self.map_sources(gpu, IRect::full(ow, oh), |_| true, &|p| [p[0] + dx as f32, p[1] + dy as f32], None),
            None => self.map_sources(gpu, IRect::full(ow, oh), |_| true, &|p| [p[0] * kx, p[1] * ky], Some((kx * ky).sqrt())),
        });
        self.push_history(label, ops);
    }

    /// Turns or mirrors the whole picture, every layer, as one history step.
    /// `how`: 1 quarter turn clockwise, 2 half turn, 3 quarter turn anticlockwise,
    /// 4 mirror left to right, 5 mirror top to bottom.
    pub fn reorient(&mut self, gpu: &mut Gpu, how: u8, label: &'static str) {
        self.ensure_all_full(gpu);
        let (ow, oh) = (self.w as usize, self.h as usize);
        let (nw, nh) = if how == 1 || how == 3 { (oh, ow) } else { (ow, oh) };
        let mut old = Vec::with_capacity(self.layers.len());
        // One layer at a time on the CPU: exact, and only one layer's pixels held at once.
        let n = self.depth.bytes();
        let mut out = vec![0u8; nw * nh * n];
        let turn = |px: &[u8], out: &mut [u8]| {
            for y in 0..oh {
                let row = &px[y * ow * n..(y + 1) * ow * n];
                for x in 0..ow {
                    let (nx, ny) = match how {
                        1 => (oh - 1 - y, x),
                        2 => (ow - 1 - x, oh - 1 - y),
                        3 => (y, ow - 1 - x),
                        4 => (ow - 1 - x, y),
                        _ => (x, oh - 1 - y),
                    };
                    let d = (ny * nw + nx) * n;
                    out[d..d + n].copy_from_slice(&row[x * n..x * n + n]);
                }
            }
        };
        let frames = self.anim_map(gpu, None, nw as u32, &mut |_, px| {
            let mut o = vec![0u8; nw * nh * n];
            turn(&px, &mut o);
            o
        });
        for i in 0..self.layers.len() {
            if !self.layers[i].pixels() {
                continue;
            }
            let px = self.read_raw(gpu, i);
            turn(&px, &mut out);
            let tex = Tex::layer(&gpu.device, "layer", nw as u32, nh as u32, self.depth);
            gpu.write_raw(&tex.texture, 0, 0, nw as u32, nh as u32, &out);
            let l = &mut self.layers[i];
            old.push((l.id, std::mem::replace(&mut l.tex, tex)));
            l.rev += 1;
        }
        drop(out);
        let mut old_masks = Vec::new();
        for i in 0..self.layers.len() {
            let Some(src) = self.read_mask(gpu, i) else { continue };
            let mut m = vec![0u8; nw * nh];
            for y in 0..oh {
                for x in 0..ow {
                    let (nx, ny) = match how {
                        1 => (oh - 1 - y, x),
                        2 => (ow - 1 - x, oh - 1 - y),
                        3 => (y, ow - 1 - x),
                        4 => (ow - 1 - x, y),
                        _ => (x, oh - 1 - y),
                    };
                    m[ny * nw + nx] = src[y * ow + x];
                }
            }
            let tex = Tex::mask(&gpu.device, "layer mask", nw as u32, nh as u32);
            gpu.write_rgba(&tex.texture, 0, 0, nw as u32, nh as u32, &m, 1);
            let l = &mut self.layers[i];
            if let Some(old) = l.mask.replace(tex) {
                old_masks.push((l.id, old));
            }
        }
        let mut ops: Vec<Op> = self.sel_op(None).into_iter().collect();
        self.set_size(gpu, nw as u32, nh as u32);
        ops.push(Op::Resize { w: ow as u32, h: oh as u32, texs: old, masks: old_masks });
        ops.extend(frames);
        ops.extend(self.turn_fills(gpu, how, ow as f32, oh as f32));
        let (fw, fh) = (ow as f32, oh as f32);
        let turn = |p: [f32; 2]| match how {
            1 => [fh - p[1], p[0]],
            2 => [fw - p[0], fh - p[1]],
            3 => [p[1], fw - p[0]],
            4 => [fw - p[0], p[1]],
            _ => [p[0], fh - p[1]],
        };
        ops.extend(self.map_sources(gpu, IRect::full(ow as u32, oh as u32), |_| true, &turn, None));
        ops.extend(self.map_assists(&turn));
        self.push_history(label, ops);
    }

    /// Selection mask from the active layer's alpha (Ctrl+click on a thumbnail).
    pub fn alpha_mask(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        let px = self.read_layer(gpu, i);
        px.chunks_exact(4).map(|p| p[3]).collect()
    }

    /// Merges every shown layer into one at the bottom; hidden layers stay as they are.
    pub fn merge_visible(&mut self, gpu: &mut Gpu) -> bool {
        let shown: Vec<usize> = (0..self.layers.len()).filter(|&i| !self.layers[i].group && self.shows(i)).collect();
        if shown.len() < 2 {
            return false;
        }
        self.flatten_where(gpu, |c, i| !c.layers[i].group && c.shows(i), "Merge visible", "Merged")
    }

    /// One layer holding the whole picture; hidden layers and groups are dropped.
    pub fn flatten_image(&mut self, gpu: &mut Gpu) -> bool {
        if self.layers.len() < 2 {
            return false;
        }
        self.flatten_where(gpu, |_, _| true, "Flatten image", "Background")
    }

    /// Replaces the layers `take` picks with one layer holding the current picture of the
    /// shown ones, placed where the lowest of them was.
    fn flatten_where(&mut self, gpu: &mut Gpu, take: impl Fn(&Canvas, usize) -> bool, label: &'static str, name: &str) -> bool {
        self.settle(gpu);
        let picked: Vec<usize> = (0..self.layers.len()).filter(|&i| take(self, i)).collect();
        let Some(&low) = picked.first() else { return false };
        // The picture of what is shown among the picked layers: hide the rest for one pass.
        let keep: Vec<(usize, bool)> = (0..self.layers.len()).filter(|i| !picked.contains(i)).map(|i| (i, self.layers[i].visible)).collect();
        for &(i, _) in &keep {
            if !self.layers[i].group {
                self.layers[i].visible = false;
            }
        }
        self.full_dirty = true;
        self.settle(gpu);
        let layer = self.create_layer(gpu, name, None);
        let mut enc = gpu.encoder("flatten");
        gpu::copy_region(&mut enc, &self.comp[self.final_idx].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        for (i, v) in keep {
            self.layers[i].visible = v;
        }
        // The result already holds every group's opacity and blend, so it goes to the top
        // level: below the top level item the lowest picked layer belongs to.
        let mut top = low;
        while let Some(p) = self.index_of(self.layers[top].parent).filter(|_| self.layers[top].parent != 0) {
            top = p;
        }
        let top_id = self.layers[top].id;
        let id = layer.id;
        let mut ops = Vec::with_capacity(picked.len() + 1);
        for &j in picked.iter().rev() {
            let l = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(l) });
        }
        // Groups whose layers were merged stay, empty, like Photoshop keeps them.
        let at = match self.index_of(top_id) {
            Some(t) => self.block_start(t),
            None => low.min(self.layers.len()),
        };
        self.layers.insert(at, layer);
        ops.push(Op::Remove { id });
        self.active = at;
        self.full_dirty = true;
        self.push_history(label, ops);
        true
    }

    pub fn undo(&mut self, gpu: &Gpu) -> Option<&'static str> {
        self.cancel_stroke_gpu(gpu);
        let e = self.undo.pop()?;
        self.anim_goto(gpu, e.frame);
        self.lapse_undo(gpu, e.stroke, &e.ops);
        let mut inv = Vec::new();
        for op in e.ops.into_iter().rev() {
            if let Some(i) = self.apply_op(gpu, op) {
                inv.push(i);
            }
        }
        let frame = self.anim_sync(gpu);
        self.redo.push(HistoryEntry { label: e.label, ops: inv, frame, stroke: e.stroke });
        self.modified = true;
        self.revision += 1;
        Some(e.label)
    }

    pub fn redo(&mut self, gpu: &Gpu) -> Option<&'static str> {
        self.cancel_stroke_gpu(gpu);
        let e = self.redo.pop()?;
        self.anim_goto(gpu, e.frame);
        self.lapse_undo(gpu, e.stroke, &e.ops);
        let mut inv = Vec::new();
        for op in e.ops.into_iter().rev() {
            if let Some(i) = self.apply_op(gpu, op) {
                inv.push(i);
            }
        }
        let frame = self.anim_sync(gpu);
        self.undo.push(HistoryEntry { label: e.label, ops: inv, frame, stroke: e.stroke });
        self.modified = true;
        self.revision += 1;
        Some(e.label)
    }

    /// Copies a region of a layer into a history op before it is changed.
    pub(crate) fn snapshot(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, index: usize, r: IRect) -> Op {
        self.snapshot_of(gpu, enc, index, r, false)
    }

    /// Like `snapshot`, of the layer's mask when `mask` is set.
    pub(crate) fn snapshot_of(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, index: usize, r: IRect, mask: bool) -> Op {
        let l = &self.layers[index];
        let src = if mask { l.mask.as_ref().unwrap_or(&l.tex) } else { &l.tex };
        let tex = Tex::editable(&gpu.device, "undo", r.w(), r.h(), src.format);
        gpu::copy_region(enc, &src.texture, (r.x0 as u32, r.y0 as u32), &tex.texture, (0, 0), r.w(), r.h());
        Op::Pixels { layer: l.id, x: r.x0 as u32, y: r.y0 as u32, tex, mask }
    }

    // ---------- layer masks ----------

    /// Adds a mask to the active layer: white, or from the selection when there is one.
    pub fn add_mask(&mut self, gpu: &Gpu) -> bool {
        self.add_mask_from(gpu, true)
    }

    /// A mask from the selection (`from_sel` and one exists) or a white one.
    pub fn add_mask_from(&mut self, gpu: &Gpu, from_sel: bool) -> bool {
        self.ensure_active_full(gpu);
        let Some(i) = self.mask_index() else { return false };
        if self.layers[i].mask.is_some() {
            return false;
        }
        let tex = Tex::mask(&gpu.device, "layer mask", self.w, self.h);
        match self.sel.as_ref().filter(|_| from_sel) {
            Some(s) => gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &s.mask, 1),
            None => {
                let mut enc = gpu.encoder("mask");
                gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::WHITE);
                gpu.queue.submit(std::iter::once(enc.finish()));
            }
        }
        let id = self.layers[i].id;
        self.layers[i].mask = Some(tex);
        self.layers[i].mask_on = true;
        self.layers[i].rev += 1;
        self.edit_mask = true;
        self.full_dirty = true;
        self.push_history("Add layer mask", vec![Op::Mask { id, tex: None }]);
        true
    }

    pub fn delete_mask(&mut self) -> bool {
        let Some(i) = self.mask_index() else { return false };
        let Some(old) = self.layers[i].mask.take() else { return false };
        let id = self.layers[i].id;
        self.edit_mask = false;
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history("Delete layer mask", vec![Op::Mask { id, tex: Some(old) }]);
        true
    }

    /// Gives layer `i` a mask from bytes (opening a file), without history.
    pub fn put_mask_raw(&mut self, gpu: &Gpu, i: usize, px: &[u8], on: bool) {
        if px.len() != (self.w * self.h) as usize {
            return;
        }
        let tex = Tex::mask(&gpu.device, "layer mask", self.w, self.h);
        gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, px, 1);
        self.layers[i].mask = Some(tex);
        self.layers[i].mask_on = on;
        self.layers[i].rev += 1;
    }

    /// The mask's bytes, row major.
    pub fn read_mask(&self, gpu: &Gpu, i: usize) -> Option<Vec<u8>> {
        let m = self.layers.get(i)?.mask.as_ref()?;
        Some(gpu.read_r8(&m.texture, 0, 0, m.w, m.h))
    }

    pub fn invert_mask(&mut self, gpu: &Gpu) -> bool {
        let Some(i) = self.mask_index() else { return false };
        let Some(mut px) = self.read_mask(gpu, i) else { return false };
        px.iter_mut().for_each(|v| *v = 255 - *v);
        let tex = Tex::mask(&gpu.device, "layer mask", self.w, self.h);
        gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &px, 1);
        let id = self.layers[i].id;
        let old = self.layers[i].mask.replace(tex);
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history("Invert layer mask", vec![Op::Mask { id, tex: old }]);
        true
    }

    /// Bakes the mask into the pixels and removes it.
    pub fn apply_layer_mask(&mut self, gpu: &mut Gpu) -> bool {
        let Some(i) = self.paint_index() else { return false };
        let Some(m) = self.read_mask(gpu, i) else { return false };
        let apply = |mut px: Vec<u8>| {
            for (p, &v) in px.chunks_exact_mut(4).zip(&m) {
                for c in p.iter_mut() {
                    *c = ((*c as u32 * v as u32 + 127) / 255) as u8;
                }
            }
            px
        };
        let frames = self.anim_map(gpu, Some(self.layers[i].id), self.w, &mut |_, px| apply(px));
        let px = match self.depth {
            Depth::U8 => apply(self.read_layer(gpu, i)),
            d => {
                let mut px = self.read_raw(gpu, i);
                for (p, &v) in px.chunks_exact_mut(d.bytes()).zip(&m) {
                    d.put(p, d.get(p).map(|c| c * v as f32 / 255.0));
                }
                px
            }
        };
        let full = self.full();
        let mut enc = gpu.encoder("apply mask");
        let snap = self.snapshot(gpu, &mut enc, i, full);
        gpu.submit(enc);
        gpu.write_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h, &px);
        let id = self.layers[i].id;
        let old = self.layers[i].mask.take();
        self.edit_mask = false;
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history("Apply layer mask", [snap, Op::Mask { id, tex: old }].into_iter().chain(frames).collect());
        true
    }

    /// Switches the active layer's mask off or on (Shift+click on it, like Photoshop).
    pub fn toggle_mask_on(&mut self) {
        let Some(i) = self.mask_index() else { return };
        if self.layers[i].mask.is_none() {
            return;
        }
        let before = self.layers[i].props();
        self.layers[i].mask_on = !self.layers[i].mask_on;
        let id = self.layers[i].id;
        self.full_dirty = true;
        self.record_props(id, before);
    }

    /// Painting goes to the mask: the active layer has one and it is the edit target.
    pub fn painting_mask(&self) -> bool {
        // An adjustment layer has nothing else to paint on.
        self.mask_index().is_some_and(|i| self.layers[i].mask.is_some() && (self.edit_mask || self.layers[i].computed()))
    }

    // ---------- layer commands ----------

    /// Adds an empty layer where `new_slot` says, without history. Returns its index.
    pub(crate) fn add_in_slot(&mut self, gpu: &Gpu, name: &str) -> usize {
        let (at, parent) = self.new_slot();
        let i = self.add_layer_raw(gpu, name, None, at);
        self.layers[i].parent = parent;
        i
    }

    /// Adds a layer without history (the text tool fills it while typing). Returns its id.
    pub fn add_temp_layer(&mut self, gpu: &Gpu, name: &str) -> u64 {
        let i = self.add_in_slot(gpu, name);
        self.active = i;
        self.layers[i].id
    }

    /// Clears a layer and puts pixels at a document position, without history.
    pub fn put_pixels(&mut self, gpu: &Gpu, id: u64, at: [i32; 2], w: u32, h: u32, rgba_premul: &[u8]) {
        let Some(i) = self.index_of(id) else { return };
        self.ensure_full(gpu, i);
        let mut enc = gpu.encoder("put pixels");
        gpu::clear_pass(&mut enc, &self.layers[i].tex.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let dst = IRect::new(at[0], at[1], at[0] + w as i32, at[1] + h as i32).intersect(&self.full());
        if !dst.is_empty() {
            let mut rows = Vec::with_capacity((dst.w() * dst.h() * 4) as usize);
            for y in dst.y0..dst.y1 {
                let sy = (y - at[1]) as usize;
                let sx = (dst.x0 - at[0]) as usize;
                let s = (sy * w as usize + sx) * 4;
                rows.extend_from_slice(&rgba_premul[s..s + dst.w() as usize * 4]);
            }
            gpu.write_rgba(&self.layers[i].tex.texture, dst.x0 as u32, dst.y0 as u32, dst.w(), dst.h(), &rows, 4);
        }
        self.layers[i].rev += 1;
        self.full_dirty = true;
    }

    /// Records a layer made with `add_temp_layer` as one undoable step.
    pub fn commit_temp_layer(&mut self, id: u64, label: &'static str) {
        if self.index_of(id).is_some() {
            self.push_history(label, vec![Op::Remove { id }]);
        }
    }

    /// Throws away a layer made with `add_temp_layer`.
    pub fn drop_temp_layer(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.layers.remove(i);
            self.active = i.saturating_sub(1).min(self.layers.len().saturating_sub(1));
            self.full_dirty = true;
        }
    }

    pub fn add_layer(&mut self, gpu: &Gpu) {
        let name = self.unique_name("Layer");
        let i = self.add_in_slot(gpu, &name);
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("New layer", vec![Op::Remove { id }]);
    }

    /// The pixels are in the document's own depth, like those of `paste_layer`.
    pub fn add_layer_with_pixels(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, premul: &[u8]) {
        let n = self.depth.bytes();
        let i = self.add_in_slot(gpu, name);
        let (cw, ch) = (w.min(self.w), h.min(self.h));
        if cw > 0 && ch > 0 {
            let mut buf = Vec::with_capacity((cw * ch) as usize * n);
            for row in 0..ch as usize {
                let s = row * w as usize * n;
                buf.extend_from_slice(&premul[s..s + cw as usize * n]);
            }
            gpu.write_raw(&self.layers[i].tex.texture, 0, 0, cw, ch, &buf);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Place image", vec![Op::Remove { id }]);
    }

    /// Duplicates the active layer, or a group with everything in it, right above it.
    pub fn duplicate_layer(&mut self, gpu: &Gpu) {
        let top = self.active;
        if top >= self.layers.len() {
            return;
        }
        let start = self.block_start(top);
        for j in start..=top {
            self.ensure_full(gpu, j);
        }
        let mut map: Vec<(u64, u64)> = Vec::new();
        let mut copies = Vec::with_capacity(top + 1 - start);
        let mut enc = gpu.encoder("duplicate");
        for j in start..=top {
            let s = &self.layers[j];
            let name = if j == top { format!("{} copy", s.name) } else { s.name.clone() };
            let (old_id, group, opacity, blend, visible, lock, clip, parent, open) =
                (s.id, s.group, s.opacity, s.blend, s.visible, s.lock_alpha, s.clip, s.parent, s.open);
            let adjust = self.layers[j].adjust.as_deref().cloned();
            let fill = self.layers[j].fill.as_deref().cloned();
            let mut layer = match (adjust, fill) {
                _ if group => self.create_group(gpu, &name),
                (Some(a), _) => self.create_adjust(gpu, &name, a),
                (_, Some(f)) => self.create_fill(gpu, &name, f),
                _ => self.create_layer(gpu, &name, None),
            };
            if !group {
                if self.layers[j].pixels() {
                    gpu::copy_region(&mut enc, &self.layers[j].tex.texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
                }
                if let Some(m) = &self.layers[j].mask {
                    let copy = Tex::mask(&gpu.device, "layer mask", m.w, m.h);
                    gpu::copy_region(&mut enc, &m.texture, (0, 0), &copy.texture, (0, 0), m.w, m.h);
                    layer.mask = Some(copy);
                    layer.mask_on = self.layers[j].mask_on;
                }
            }
            layer.opacity = opacity;
            layer.blend = blend;
            layer.visible = visible;
            layer.lock_alpha = lock;
            layer.clip = clip;
            layer.open = open;
            layer.parent = parent;
            layer.style = self.layers[j].style.as_ref().map(|s| Styled::new(s.set.clone()));
            layer.source = self.layers[j].source.clone();
            layer.track = self.layers[j].track.as_ref().map(|t| Box::new(t.copied()));
            map.push((old_id, layer.id));
            copies.push(layer);
        }
        // Groups come after their layers, so link the copies once all of them exist.
        for l in &mut copies {
            if let Some(m) = map.iter().find(|m| m.0 == l.parent) {
                l.parent = m.1;
            }
        }
        gpu.queue.submit(std::iter::once(enc.finish()));
        let n = copies.len();
        let ops = copies.iter().map(|l| Op::Remove { id: l.id }).collect();
        for (k, l) in copies.into_iter().enumerate() {
            self.layers.insert(top + 1 + k, l);
        }
        self.active = top + n;
        self.full_dirty = true;
        self.push_history(if n > 1 { "Duplicate group" } else { "Duplicate layer" }, ops);
    }

    /// Deletes the active layer, or a group with everything in it. One layer always stays.
    pub fn delete_layer(&mut self) {
        let i = self.active;
        if i >= self.layers.len() {
            return;
        }
        let start = self.block_start(i);
        if self.layers.len() <= i + 1 - start {
            return;
        }
        // Top first, so undo puts them back bottom first at the right places.
        let mut ops = Vec::with_capacity(i + 1 - start);
        for j in (start..=i).rev() {
            let layer = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(layer) });
        }
        self.active = start.saturating_sub(1).min(self.layers.len() - 1);
        self.full_dirty = true;
        self.push_history(if ops.len() > 1 { "Delete group" } else { "Delete layer" }, ops);
    }

    /// Moves layer `i` (with its contents when it is a group) to `place` under `parent`,
    /// as one history step.
    fn relocate(&mut self, i: usize, place: Place, parent: u64, label: &'static str) {
        let start = self.block_start(i);
        let id = self.layers[i].id;
        let old: Vec<u64> = self.layers.iter().map(|l| l.id).collect();
        let block = old[start..=i].to_vec();
        let mut order: Vec<u64> = old.iter().filter(|x| !block.contains(x)).copied().collect();
        let pos = match place {
            Place::Above(x) => order.iter().position(|&r| r == x).map(|p| p + 1),
            Place::Below(x) => order.iter().position(|&r| r == x),
            Place::Stay => Some(start),
        };
        let Some(pos) = pos else { return };
        for (k, b) in block.iter().enumerate() {
            order.insert(pos + k, *b);
        }
        let mut ops = Vec::new();
        if order != old {
            let mut taken: Vec<Option<Layer>> = self.layers.drain(..).map(Some).collect();
            for x in &order {
                if let Some(l) = old.iter().position(|o| o == x).and_then(|p| taken[p].take()) {
                    self.layers.push(l);
                }
            }
            ops.push(Op::Order { ids: old });
        }
        let Some(now) = self.index_of(id) else { return };
        let before = self.layers[now].props();
        if before.6 != parent {
            self.layers[now].parent = parent;
            ops.push(Op::Props { id, props: before });
        }
        self.active = now;
        if ops.is_empty() {
            return;
        }
        self.full_dirty = true;
        self.push_history(label, ops);
    }

    /// One step up the stack: past the layer above, into a group above (at its bottom),
    /// or out of the top of the group it is in.
    pub fn move_up(&mut self) {
        let i = self.active;
        let n = self.layers.len();
        if i + 1 >= n {
            return;
        }
        let pid = self.layers[i].parent;
        let above = &self.layers[i + 1];
        if above.id == pid {
            let gp = above.parent;
            self.relocate(i, Place::Above(pid), gp, "Move layer");
            return;
        }
        let mut s = i + 1;
        while s < n && self.layers[s].parent != pid {
            s += 1;
        }
        let Some(sib) = self.layers.get(s) else { return };
        if sib.group {
            let gid = sib.id;
            self.relocate(i, Place::Stay, gid, "Move into group");
        } else {
            let sid = sib.id;
            self.relocate(i, Place::Above(sid), pid, "Move layer");
        }
    }

    /// One step down: past the layer below, into a group below (at its top), or out of
    /// the bottom of the group it is in.
    pub fn move_down(&mut self) {
        let i = self.active;
        if i >= self.layers.len() {
            return;
        }
        let start = self.block_start(i);
        let pid = self.layers[i].parent;
        if let Some(p) = self.index_of(pid).filter(|_| pid != 0) {
            if start == self.block_start(p) {
                let gp = self.layers[p].parent;
                self.relocate(i, Place::Stay, gp, "Move out of group");
                return;
            }
        }
        if start == 0 {
            return;
        }
        let sib = &self.layers[start - 1];
        let (sid, group) = (sib.id, sib.group);
        if group {
            self.relocate(i, Place::Below(sid), sid, "Move into group");
        } else {
            self.relocate(i, Place::Below(sid), pid, "Move layer");
        }
    }

    /// Drag and drop in the layers panel: onto a group puts the layer in it at the top,
    /// onto a layer puts it in that layer's place.
    pub fn drop_layer(&mut self, src: usize, dst: usize) {
        let n = self.layers.len();
        if src == dst || src >= n || dst >= n || self.is_inside(dst, self.layers[src].id) {
            return;
        }
        let d = &self.layers[dst];
        let (did, dparent) = (d.id, d.parent);
        if d.group {
            self.relocate(src, Place::Below(did), did, "Move into group");
        } else if dst < src {
            self.relocate(src, Place::Below(did), dparent, "Reorder layers");
        } else {
            self.relocate(src, Place::Above(did), dparent, "Reorder layers");
        }
    }

    /// Puts the active layer (or group) into a new group in its place. Returns false when
    /// there is no layer.
    pub fn group_layer(&mut self, gpu: &Gpu) -> bool {
        let i = self.active;
        if i >= self.layers.len() {
            return false;
        }
        let mut k = self.layers.iter().filter(|l| l.group).count() + 1;
        while self.layers.iter().any(|l| l.name == format!("Group {k}")) {
            k += 1;
        }
        let mut g = self.create_group(gpu, &format!("Group {k}"));
        g.parent = self.layers[i].parent;
        let gid = g.id;
        let before = self.layers[i].props();
        let id = self.layers[i].id;
        self.layers[i].parent = gid;
        self.layers.insert(i + 1, g);
        self.active = i + 1;
        self.full_dirty = true;
        self.push_history("Group", vec![Op::Remove { id: gid }, Op::Props { id, props: before }]);
        true
    }

    /// Dissolves the active group: its layers stay where they are, one level up.
    pub fn ungroup(&mut self) -> bool {
        let g = self.active;
        let Some(l) = self.layers.get(g).filter(|l| l.group) else { return false };
        let (gid, gp) = (l.id, l.parent);
        let start = self.block_start(g);
        let mut ops = Vec::new();
        for j in start..g {
            if self.layers[j].parent == gid {
                ops.push(Op::Props { id: self.layers[j].id, props: self.layers[j].props() });
                self.layers[j].parent = gp;
            }
        }
        let group = self.layers.remove(g);
        ops.insert(0, Op::Insert { index: g, layer: Box::new(group) });
        self.active = if g > start { g - 1 } else { g.min(self.layers.len().saturating_sub(1)) };
        self.full_dirty = true;
        self.push_history("Ungroup", ops);
        true
    }

    /// Records a property change made directly on a layer (opacity slider, blend mode...).
    pub fn record_props(&mut self, id: u64, before: LayerProps) {
        self.push_history("Layer properties", vec![Op::Props { id, props: before }]);
        self.full_dirty = true;
    }

    /// The layer a clipped layer at `i` is clipped to, if any: the nearest unclipped layer
    /// below it in the same group. Groups are no clipping base.
    pub fn clip_base(&self, i: usize) -> Option<usize> {
        let l = self.layers.get(i)?;
        if !l.clip || l.group {
            return None;
        }
        let pid = l.parent;
        let b = (0..i).rev().find(|&j| self.layers[j].parent == pid && !self.layers[j].clip)?;
        self.layers[b].pixels().then_some(b)
    }

    pub fn toggle_clip(&mut self) {
        let Some(i) = self.mask_index() else { return };
        let l = &self.layers[i];
        let before = l.props();
        let id = l.id;
        self.layers[i].clip = !before.5;
        self.record_props(id, before);
    }

    /// Merges the active layer into the one below it, or flattens the active group into
    /// one layer. Err says why nothing happened.
    pub fn merge_down(&mut self, gpu: &mut Gpu) -> Result<(), &'static str> {
        let i = self.active;
        if i >= self.layers.len() {
            return Err("No layer");
        }
        if self.layers[i].group {
            if self.layers[self.block_start(i)..i].iter().any(|l| l.track.is_some()) {
                return Err(crate::anim::ONE_FRAME);
            }
            return self.flatten_group(gpu);
        }
        if i == 0 || self.layers[i - 1].group || self.layers[i - 1].parent != self.layers[i].parent {
            return Err("Nothing below this layer in its group to merge into");
        }
        if self.layers[i].track.is_some() || self.layers[i - 1].track.is_some() {
            return Err(crate::anim::ONE_FRAME);
        }
        if self.layers[i - 1].adjust.is_some() {
            return Err("The layer below is an adjustment layer; it has no pixels to merge into");
        }
        if self.layers[i - 1].fill.is_some() {
            return Err("The layer below is a fill layer; rasterize it first");
        }
        self.ensure_full(gpu, i);
        self.ensure_full(gpu, i - 1);
        if self.layers[i].style.is_some() || self.layers[i - 1].style.is_some() {
            self.merge_styled(gpu, i);
            self.drop_source(i - 1);
            return Ok(());
        }
        let full = self.full();
        let mut enc = gpu.encoder("merge down");
        let snap = self.snapshot(gpu, &mut enc, i - 1, full);
        // Upper over lower with the upper's blend mode and opacity, written to scratch.
        let up = &self.layers[i];
        let lo = &self.layers[i - 1];
        // A clipped layer merging onto its own base keeps only what the base covers.
        let clip = up.clip && !lo.clip;
        // An adjustment layer merged down changes the layer's own colours for good.
        let (adj, shade, hsl) = match &up.adjust {
            Some(a) => (cflag::ADJUST, a.shade(), a.hsl()),
            None => (0, 0, [0.0; 3]),
        };
        let mut u = CompUniform {
            color: [0.0, hsl[0], hsl[1], hsl[2]],
            layer_opacity: if up.visible { up.opacity } else { 0.0 },
            stroke_opacity: 0.0,
            mode: up.blend,
            flags: cflag::HAS_BELOW | adj | if clip { cflag::CLIP } else { 0 } | if up.live_mask().is_some() { cflag::LMASK } else { 0 },
            offset: [0, 0],
            origin: [0, 0],
            clip_off: [0, 0],
            pad: [shade, up.adjust.as_ref().is_some_and(|a| a.steps()) as i32],
        };
        if let Some(f) = &up.fill {
            f.setup(&mut u, self.w, self.h);
        }
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &lo.tex.view, &up.tex.view, Some(&lo.tex.view), up.live_mask().map(|m| &m.view));
        let tmp = Tex::layer(&gpu.device, "merge tmp", self.w, self.h, self.depth);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "merge");
            pass.set_pipeline(&gpu.pipes(self.depth).comp);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &self.layers[i - 1].tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        drop(tmp);
        let upper = self.layers.remove(i);
        self.active = i - 1;
        self.layers[i - 1].rev += 1;
        self.full_dirty = true;
        self.push_history("Merge down", vec![snap, Op::Insert { index: i, layer: Box::new(upper) }]);
        self.drop_source(i - 1);
        Ok(())
    }

    /// Turns the active group into one layer that looks the same.
    fn flatten_group(&mut self, gpu: &mut Gpu) -> Result<(), &'static str> {
        let g = self.active;
        let start = self.block_start(g);
        let gl = &self.layers[g];
        let (gid, name, opacity, blend, visible, parent) = (gl.id, gl.name.clone(), gl.opacity, gl.blend, gl.visible, gl.parent);
        let mut enc = gpu.encoder("group styles");
        self.bake_styles(gpu, &mut enc, start..g);
        gpu.submit(enc);
        let kids = self.build_nodes(start, g, gid);
        let mut layer = self.create_layer(gpu, &name, None);
        if !kids.is_empty() {
            self.ensure_levels(gpu, 1 + node_depth(&kids));
            let mut enc = gpu.encoder("flatten group");
            let fi = self.compose(gpu, &mut enc, &kids, 1, self.full());
            gpu::copy_region(&mut enc, &self.group_comp[0][fi].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
            gpu.submit(enc);
        }
        layer.opacity = opacity;
        layer.blend = blend;
        layer.visible = visible;
        layer.parent = parent;
        let id = layer.id;
        let mut ops = Vec::with_capacity(g + 2 - start);
        for j in (start..=g).rev() {
            let l = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(l) });
        }
        self.layers.insert(start, layer);
        ops.push(Op::Remove { id });
        self.active = start;
        self.full_dirty = true;
        self.push_history("Flatten group", ops);
        Ok(())
    }

    pub fn clear_layer(&mut self, gpu: &mut Gpu) {
        let style = StrokeStyle::plain([0.0; 3], 1.0, true);
        self.apply_full(gpu, style, "Clear");
    }

    // ---------- strokes ----------

    pub fn stroke_active(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn begin_stroke(&mut self, gpu: &Gpu, style: StrokeStyle) -> bool {
        if self.qm_on {
            return self.qm_begin(gpu, style);
        }
        self.ensure_active_full(gpu);
        let Some(i) = self.stroke_index() else { return false };
        let layer = &self.layers[i];
        if !self.shows(i) {
            return false;
        }
        let id = layer.id;
        self.stroke_prep(gpu, &style);
        let on_mask = self.painting_mask();
        // Painting a mask has no colours to vary.
        let wants = crate::dynamics::Wants { colors: style.extra.colors.filter(|_| !on_mask), ..style.extra };
        let extra = crate::dynamics::StrokeExtra::for_stroke(gpu, self.w, self.h, wants, self.depth);
        let dual = crate::dual::DualStroke::for_stroke(gpu, self.w, self.h, style.dual);
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask, bounds: IRect::EMPTY, mask_full: false, smudge: None, extra, dual });
        self.lapse_begin(gpu, None);
        true
    }

    /// Clears the stroke mask and sets the stamp shader up for `style`.
    pub(crate) fn stroke_prep(&mut self, gpu: &Gpu, style: &StrokeStyle) {
        self.pending.clear();
        let mut enc = gpu.encoder("begin stroke");
        gpu::clear_pass(&mut enc, &self.mask.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        gpu.queue.write_buffer(
            &gpu.stamp_globals,
            0,
            bytemuck::bytes_of(&StampGlobals {
                doc_size: [self.w as f32, self.h as f32],
                grain_scale: style.grain_scale,
                grain: style.grain,
                tip: style.tip as u32,
                paper: style.paper as u32,
                grain_mode: style.grain_mode,
                grain_invert: style.grain_invert as u32,
            }),
        );
    }

    /// Starts a smudge stroke on the active layer. `strength` is the brush opacity, `paint`
    /// the brush colour and how much of it each dab mixes in (wet mixing, 0 only smears).
    /// With `clone` it is a clone stamp or healing brush stroke instead.
    pub fn begin_smudge(&mut self, gpu: &Gpu, strength: f32, paint: [f32; 4], clone: Option<crate::clone::Source>) -> bool {
        self.ensure_active_full(gpu);
        let Some(i) = self.paint_index().filter(|_| !self.qm_on) else { return false };
        let layer = &self.layers[i];
        if !self.shows(i) || self.painting_mask() {
            return false;
        }
        let id = layer.id;
        self.pending.clear();
        let orig = Tex::layer(&gpu.device, "smudge undo", self.w, self.h, self.depth);
        let mut enc = gpu.encoder("begin smudge");
        gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &orig.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let tmp_size = 128;
        let tmp = Tex::layer(&gpu.device, "smudge dab", tmp_size, tmp_size, self.depth);
        let style = StrokeStyle::plain([0.0; 3], 0.0, false);
        let smudge = Smudge { orig, tmp, tmp_size, last: None, strength, paint, travel: 0.0, clone, tone: None };
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask: false, bounds: IRect::EMPTY, mask_full: false, smudge: Some(smudge), extra: None, dual: None });
        self.lapse_begin(gpu, Some((strength, paint, clone)));
        true
    }

    pub fn smudging(&self) -> bool {
        self.stroke.as_ref().is_some_and(|s| s.smudge.is_some())
    }

    /// The history name of the dab by dab stroke in progress.
    pub fn smudge_label(&self) -> &'static str {
        if let Some(t) = self.toning() {
            return t.label();
        }
        match self.stroke.as_ref().and_then(|s| s.smudge.as_ref()).and_then(|s| s.clone) {
            Some(c) if c.heal => "Healing brush",
            Some(_) => "Clone stamp",
            None => "Smudge",
        }
    }

    pub fn add_stamps(&mut self, gpu: &mut Gpu, stamps: &[StampInstance]) {
        if self.smudging() && self.toning().is_none() {
            self.lapse_smudge(stamps);
            self.smudge_stamps(gpu, stamps);
            return;
        }
        let Some(st) = self.stroke.as_mut() else { return };
        let start = self.pending.len();
        self.pending.extend_from_slice(stamps);
        if let Some((n, c)) = self.radial {
            crate::seltools::radial(&mut self.pending, start, n, c);
        }
        if self.wrap {
            crate::tile::wrap(&mut self.pending, start, self.w as f32, self.h as f32);
        }
        for s in &self.pending[start..] {
            st.bounds.add_circle(s.pos[0], s.pos[1], s.radius);
        }
        self.lapse_dabs(start);
    }

    /// The second tip's dabs of a dual brush, drained from `stamps`.
    pub fn add_second(&mut self, stamps: &mut Vec<StampInstance>) {
        let radial = self.radial;
        let wrap = self.wrap.then_some([self.w as f32, self.h as f32]);
        match self.stroke.as_mut().and_then(|s| s.dual.as_mut()) {
            Some(d) => {
                let start = d.add(stamps, radial, wrap);
                if let Some(l) = self.lapse.as_mut() {
                    l.second_dabs(&d.pending[start..]);
                }
            }
            None => stamps.clear(),
        }
    }

    /// One pass per dab straight into the layer. Runs in its own submits so a long burst
    /// of dabs never overflows the uniform arena.
    fn smudge_stamps(&mut self, gpu: &mut Gpu, stamps: &[StampInstance]) {
        let full = self.full();
        let sel_bounds = self.sel.as_ref().map(|s| s.bounds);
        let has_sel = self.sel.is_some();
        let Some(st) = self.stroke.as_mut() else { return };
        let Some(i) = self.layers.iter().position(|l| l.id == st.layer) else { return };
        let lock = self.layers[i].lock_alpha;
        let Some(sm) = st.smudge.as_mut() else { return };
        let mut dirty = IRect::EMPTY;
        let wrap = self.wrap;
        // A dab, and in tile mode its twins across the edges.
        let mut twins: Vec<StampInstance> = Vec::new();
        for chunk in stamps.chunks(if wrap { 50 } else { 200 }) {
            let mut enc = gpu.encoder("smudge");
            for s in chunk {
                let delta = match sm.clone {
                    Some(c) => c.offset,
                    None => {
                        let Some(last) = sm.last.replace(s.pos) else { continue };
                        [s.pos[0] - last[0], s.pos[1] - last[1]]
                    }
                };
                let paint = crate::dynamics::wet_paint(sm.paint, &mut sm.travel, delta, s.radius);
                twins.clear();
                twins.push(*s);
                if wrap {
                    crate::tile::wrap(&mut twins, 0, self.w as f32, self.h as f32);
                }
                for s in &twins {
                    let mut dab = IRect::EMPTY;
                    dab.add_circle(s.pos[0], s.pos[1], s.radius);
                    let mut dab = dab.intersect(&full);
                    if let Some(b) = sel_bounds {
                        dab = dab.intersect(&b);
                    }
                    if dab.is_empty() || s.flow <= 0.0 {
                        continue;
                    }
                    // Room around the dab for the pixels it pulls in (a clone reads orig instead).
                    let reach = if sm.clone.is_some() { 2 } else { delta[0].abs().max(delta[1].abs()).ceil() as i32 + 2 };
                    let src = IRect::new(dab.x0 - reach, dab.y0 - reach, dab.x1 + reach, dab.y1 + reach);
                    let src = if wrap { src } else { src.intersect(&full) };
                    let need = src.w().max(src.h());
                    if need > sm.tmp_size {
                        sm.tmp_size = need.next_power_of_two().min(gpu.max_tex);
                        sm.tmp = Tex::layer(&gpu.device, "smudge dab", sm.tmp_size, sm.tmp_size, self.depth);
                    }
                    let (cw, ch) = (src.w().min(sm.tmp_size), src.h().min(sm.tmp_size));
                    let layer = &self.layers[i];
                    for (from, to, n) in crate::tile::pieces(IRect::new(src.x0, src.y0, src.x0 + cw as i32, src.y0 + ch as i32), self.w, self.h) {
                        gpu::copy_region(&mut enc, &layer.tex.texture, (from[0], from[1]), &sm.tmp.texture, (to[0], to[1]), n[0], n[1]);
                    }
                    let u = gpu::SmudgeUniform {
                        pos: s.pos,
                        delta,
                        radius: s.radius,
                        roundness: s.roundness,
                        angle: s.angle,
                        hardness: s.hardness,
                        strength: (s.flow * s.opacity * sm.strength).clamp(0.0, 1.0),
                        flags: (has_sel as u32) | ((lock as u32) << 1) | if sm.clone.is_some_and(|c| c.heal) { crate::clone::HEAL } else { 0 } | if wrap { crate::clone::WRAP } else { 0 },
                        origin: [src.x0, src.y0],
                        paint,
                        size: [cw as i32, ch as i32],
                        pad: [0; 2],
                    };
                    if sm.clone.is_some() {
                        let sel = self.sel.as_ref().map(|s| &s.tex.view);
                        crate::clone::dab(gpu, self.depth, &mut enc, &layer.tex.view, &sm.tmp.view, sel, &sm.orig.view, &u, [dab.x0 as u32, dab.y0 as u32, dab.w(), dab.h()]);
                        dirty = dirty.union(&dab);
                        continue;
                    }
                    let off = gpu.arena.push(&u);
                    let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
                    let bind = gpu.pair_bind::<gpu::SmudgeUniform>(&sm.tmp.view, sel);
                    let mut pass = gpu::load_pass(&mut enc, &layer.tex.view, "smudge");
                    pass.set_pipeline(&gpu.pipes(self.depth).smudge);
                    pass.set_bind_group(0, &bind, &[off]);
                    pass.set_scissor_rect(dab.x0 as u32, dab.y0 as u32, dab.w(), dab.h());
                    pass.draw(0..3, 0..1);
                    drop(pass);
                    dirty = dirty.union(&dab);
                }
            }
            gpu.submit(enc);
        }
        if !dirty.is_empty() {
            st.bounds = st.bounds.union(&dirty);
            self.mark_dirty(dirty);
        }
    }

    /// Ends a smudge stroke: the undo step keeps only what the stroke touched.
    fn end_smudge(&mut self, gpu: &mut Gpu, st: ActiveStroke, label: &'static str) {
        let Some(sm) = st.smudge else { return };
        let r = self.sel_clip(st.bounds.intersect(&self.full()));
        let Some(i) = self.index_of(st.layer) else { return };
        if r.is_empty() {
            return;
        }
        let tex = Tex::layer(&gpu.device, "undo", r.w(), r.h(), self.depth);
        let mut enc = gpu.encoder("smudge undo");
        gpu::copy_region(&mut enc, &sm.orig.texture, (r.x0 as u32, r.y0 as u32), &tex.texture, (0, 0), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(r);
        self.push_history(label, vec![Op::Pixels { layer: st.layer, x: r.x0 as u32, y: r.y0 as u32, tex, mask: false }]);
    }

    fn flush_stamps(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder) {
        let dual = self.stroke.as_ref().and_then(|s| s.dual.as_ref());
        if self.pending.is_empty() && !dual.is_some_and(|d| d.waiting()) {
            return;
        }
        if self.pending.len() > self.stamp_cap {
            self.stamp_cap = self.pending.len().next_power_of_two();
            self.stamp_buf = Self::make_stamp_buf(gpu, self.stamp_cap);
        }
        gpu.queue.write_buffer(&self.stamp_buf, 0, bytemuck::cast_slice(&self.pending));
        let mut r = IRect::EMPTY;
        for s in &self.pending {
            r.add_circle(s.pos[0], s.pos[1], s.radius);
        }
        // A dual brush collects the first tip in a target of its own.
        let first = self.stroke.as_ref().and_then(|s| s.dual.as_ref()).map_or(&self.mask.view, |d| &d.first.view);
        if let Some(c) = self.stroke.as_ref().and_then(|s| s.extra.as_ref()) {
            c.draw(gpu, enc, first, &self.stamp_buf, self.pending.len() as u32, r.intersect(&self.full()));
        } else {
            let mut pass = gpu::load_pass(enc, first, "stamps");
            pass.set_pipeline(&gpu.stamp_pipeline);
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            pass.set_vertex_buffer(0, self.stamp_buf.slice(..));
            pass.draw(0..6, 0..self.pending.len() as u32);
        }
        let full = self.full();
        if let Some(d) = self.stroke.as_mut().and_then(|s| s.dual.as_mut()) {
            r = d.draw(gpu, enc, &self.mask.view, r, full);
        }
        if let (Some(t), Some(i)) = (self.toning(), self.stroke.as_ref().and_then(|s| self.index_of(s.layer))) {
            t.draw(gpu, self.depth, enc, &self.layers[i].tex.view, self.sel_clip(r.intersect(&self.full())));
        }
        self.pending.clear();
        self.mark_dirty(r);
    }

    /// Drops the stroke in progress. A smudge or clone stroke has already changed the
    /// layer; it is put back from the copy taken at the start.
    pub fn cancel_stroke(&mut self) {
        if let Some(st) = self.stroke.take() {
            self.pending.clear();
            self.mark_dirty(st.bounds);
            self.lapse_ending(false);
        }
    }

    /// `cancel_stroke` that also restores what a smudge or clone stroke changed.
    pub fn cancel_stroke_gpu(&mut self, gpu: &Gpu) {
        let r = self.stroke.as_ref().map(|s| s.bounds.intersect(&self.full())).unwrap_or(IRect::EMPTY);
        let layer = self.stroke.as_ref().and_then(|s| self.index_of(s.layer));
        if let (Some(sm), Some(i)) = (self.stroke.as_ref().and_then(|s| s.smudge.as_ref()), layer) {
            if !r.is_empty() {
                let mut enc = gpu.encoder("cancel smudge");
                gpu::copy_region(&mut enc, &sm.orig.texture, (r.x0 as u32, r.y0 as u32), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
                gpu.queue.submit(std::iter::once(enc.finish()));
                self.layers[i].rev += 1;
            }
        }
        self.cancel_stroke();
    }

    fn sel_clip(&self, r: IRect) -> IRect {
        match &self.sel {
            Some(s) => r.intersect(&s.bounds),
            None => r,
        }
    }

    /// Bakes the stroke mask into its layer and records the undo step.
    pub fn end_stroke(&mut self, gpu: &mut Gpu, label: &'static str) {
        self.lapse_ending(true);
        self.commit_stroke(gpu, label);
        self.lapse_ending(false);
    }

    fn commit_stroke(&mut self, gpu: &mut Gpu, label: &'static str) {
        let mut enc = gpu.encoder("commit stroke");
        self.flush_stamps(gpu, &mut enc);
        let Some(st) = self.stroke.take() else {
            gpu.submit(enc);
            return;
        };
        if st.smudge.is_some() {
            gpu.submit(enc);
            self.end_smudge(gpu, st, label);
            return;
        }
        if st.layer == crate::quickmask::QM_LAYER {
            self.qm_end(gpu, enc, st, label);
            return;
        }
        let r = self.sel_clip(st.bounds.intersect(&self.full()));
        let Some(i) = self.index_of(st.layer) else {
            gpu.submit(enc);
            return;
        };
        if r.is_empty() {
            gpu.submit(enc);
            self.mark_dirty(st.bounds);
            return;
        }
        let layer = &self.layers[i];
        let on_mask = st.on_mask && layer.mask.is_some();
        let mut u = self.stroke_uniform(&st, layer, cflag::OUT_LAYER);
        u.origin = [r.x0, r.y0];
        if on_mask {
            u.flags |= cflag::LMASK;
        }
        let off = gpu.arena.push(&u);
        let lmask = if on_mask { layer.mask.as_ref().map(|m| &m.view) } else { None };
        let bind = self.comp_bind_for(gpu, &self.comp[0].view, &layer.tex.view, None, lmask, Some(&st));
        // The baked result only needs a target as large as the stroke.
        let (format, pipeline) = if on_mask { (gpu::SEL_FORMAT, &gpu.comp_pipeline_r8) } else { (self.depth.format(), &gpu.pipes(self.depth).comp) };
        let tmp = Tex::editable(&gpu.device, "commit", r.w(), r.h(), format);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "commit");
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let snap = self.snapshot_of(gpu, &mut enc, i, r, on_mask);
        let target = if on_mask { self.layers[i].mask.as_ref().unwrap() } else { &self.layers[i].tex };
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &target.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(st.bounds);
        self.push_history(label, vec![snap]);
    }

    /// Fills (or erases) the whole selection, or the whole layer without one.
    pub fn apply_full(&mut self, gpu: &mut Gpu, style: StrokeStyle, label: &'static str) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.stroke_index().map(|i| &self.layers[i]) else { return };
        let bounds = self.sel_clip(self.full());
        let on_mask = self.painting_mask();
        self.stroke = Some(ActiveStroke { style, layer: layer.id, on_mask, bounds, mask_full: true, smudge: None, extra: None, dual: None });
        self.end_stroke(gpu, label);
    }

    /// Commits a coverage mask (0..1 per pixel, row major over `r`) in the given style.
    pub fn apply_mask(&mut self, gpu: &mut Gpu, r: IRect, coverage: &[f32], style: StrokeStyle, label: &'static str) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.stroke_index().map(|i| &self.layers[i]) else { return };
        let id = layer.id;
        let mut enc = gpu.encoder("mask upload");
        gpu::clear_pass(&mut enc, &self.mask.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let halfs: Vec<u16> = coverage.iter().map(|&v| f32_to_f16(v)).collect();
        gpu.write_rgba(&self.mask.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), bytemuck::cast_slice(&halfs), 2);
        self.pending.clear();
        let on_mask = self.painting_mask();
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask, bounds: r, mask_full: false, smudge: None, extra: None, dual: None });
        self.end_stroke(gpu, label);
    }

    fn stroke_uniform(&self, st: &ActiveStroke, layer: &Layer, extra: u32) -> CompUniform {
        let mut flags = cflag::STROKE | extra;
        if st.style.erase {
            flags |= cflag::ERASE;
        }
        if layer.lock_alpha {
            flags |= cflag::LOCK_ALPHA;
        }
        if self.sel.is_some() {
            flags |= cflag::HAS_SEL;
        }
        if st.mask_full {
            flags |= cflag::MASK_FULL;
        }
        if st.extra.as_ref().is_some_and(|e| e.colors().is_some()) {
            flags |= cflag::STROKE_COLORS;
        }
        let mut c = st.style.color;
        if st.on_mask && layer.mask.is_some() {
            // Masks are grey: the colour's brightness is what gets painted.
            flags = (flags | cflag::STROKE_MASK) & !(cflag::STROKE | cflag::LOCK_ALPHA);
            let y = c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114;
            c = [y, y, y];
        }
        CompUniform {
            color: [c[0], c[1], c[2], 1.0],
            layer_opacity: layer.opacity,
            stroke_opacity: st.style.opacity,
            mode: layer.blend,
            flags,
            offset: [0, 0],
            origin: [0, 0],
            clip_off: [0, 0],
            pad: [0, 0],
        }
    }

    /// A layer's pixels as shown and where they start: the filter or transform preview,
    /// always as large as the document, stands in for its layer.
    pub(crate) fn shown<'a>(&'a self, l: &'a Layer) -> (&'a wgpu::TextureView, [i32; 2]) {
        match (&self.scratch, self.preview == Some(l.id)) {
            (Some(s), true) => (&s.view, [0, 0]),
            _ => (&l.tex.view, l.origin),
        }
    }

    /// `clip` is the clipping base's pixels; without one the layer itself fills the slot
    /// (the shader only reads it when CLIP is set).
    pub(crate) fn comp_bind(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView, clip: Option<&wgpu::TextureView>, lmask: Option<&wgpu::TextureView>) -> wgpu::BindGroup {
        self.comp_bind_for(gpu, below, layer, clip, lmask, self.stroke.as_ref())
    }

    /// `comp_bind` with the stroke given (when it was already taken out to be committed).
    fn comp_bind_for(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView, clip: Option<&wgpu::TextureView>, lmask: Option<&wgpu::TextureView>, st: Option<&ActiveStroke>) -> wgpu::BindGroup {
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let scol = st.and_then(|s| s.extra.as_ref()).and_then(|e| e.colors()).unwrap_or(&gpu.white.view);
        let clip = clip.unwrap_or(layer);
        let lmask = lmask.unwrap_or(&gpu.white.view);
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite"),
            layout: &gpu.layouts.comp_t,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(below) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(layer) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.mask.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(clip) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(lmask) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(scol) },
            ],
        })
    }

    /// Draws pending stamps and recomposites what changed. Returns true if anything ran.
    pub fn render(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) -> bool {
        self.flush_stamps(gpu, enc);
        if self.xform_due {
            self.draw_transform(gpu, enc);
        }
        if self.grad_due {
            self.draw_gradient(gpu, enc);
        }
        self.sync_skins(gpu);
        self.bake_styles(gpu, enc, 0..0);
        let nodes = self.build_nodes(0, self.layers.len(), 0);
        // Buffers only for groups that must be drawn on their own; dropped once unneeded.
        let need = node_depth(&nodes);
        if self.group_comp.len() != need {
            self.group_comp.truncate(need);
            self.ensure_levels(gpu, need);
            self.full_dirty = true;
        }
        let n = node_count(&nodes);
        let region = if self.full_dirty || n != self.comp_n {
            self.full_dirty = false;
            self.dirty = None;
            self.comp_n = n;
            self.full()
        } else if let Some(d) = self.dirty.take() {
            d.intersect(&self.full())
        } else {
            return false;
        };
        if region.is_empty() {
            return false;
        }
        if nodes.is_empty() {
            gpu::clear_pass(enc, &self.comp[0].view, wgpu::Color::TRANSPARENT);
            self.final_idx = 0;
            return true;
        }
        self.final_idx = self.compose(gpu, enc, &nodes, 0, region);
        true
    }

    /// The shown layers in [lo, hi) whose parent is `pid`, bottom to top. A group whose
    /// result cannot differ from drawing its layers straight in (normal blend, full
    /// opacity, only normal layers) is drawn straight in and needs no buffer of its own.
    fn build_nodes(&self, lo: usize, hi: usize, pid: u64) -> Vec<Node> {
        let mut out = Vec::new();
        let mut i = lo;
        while i < hi {
            let mut j = i;
            while j < hi && self.layers[j].parent != pid {
                j += 1;
            }
            if j >= hi {
                break;
            }
            let l = &self.layers[j];
            if l.visible {
                if l.group {
                    let kids = self.build_nodes(i, j, l.id);
                    if !kids.is_empty() {
                        let normal = |n: &Node| match n {
                            Node::Layer(k) | Node::Group(k, _) => self.layers[*k].blend == 0 && self.layers[*k].adjust.is_none(),
                            Node::Fx(k, s) => self.style_behind(*k, *s).is_none_or(|(_, f)| f.draw_mode() == 0),
                            Node::Skin(..) => true,
                        };
                        if l.opacity >= 1.0 && l.blend == 0 && kids.iter().all(normal) {
                            out.extend(kids);
                        } else {
                            out.push(Node::Group(j, kids));
                        }
                    }
                } else if self.clip_base(j).is_none_or(|b| self.layers[b].visible) {
                    // A clipped layer disappears with its base.
                    out.extend(self.skins.of(l.id).map(|k| Node::Skin(k, j)));
                    out.extend(self.style_nodes(j).map(|s| Node::Fx(j, s)));
                    out.push(Node::Layer(j));
                }
            }
            i = j + 1;
        }
        out
    }

    /// Document sized buffers held for groups right now (two per level).
    pub fn group_buffers(&self) -> usize {
        self.group_comp.len() * 2
    }

    pub(crate) fn ensure_levels(&mut self, gpu: &Gpu, need: usize) {
        while self.group_comp.len() < need {
            let d = &gpu.device;
            self.group_comp.push([Tex::layer(d, "group a", self.w, self.h, self.depth), Tex::layer(d, "group b", self.w, self.h, self.depth)]);
        }
    }

    /// A layer's uniform with its live stroke, and its mask when it counts.
    pub(crate) fn layer_uniform<'a>(&self, layer: &'a Layer) -> (CompUniform, Option<&'a Tex>) {
        let painting_mask = self.stroke.as_ref().is_some_and(|st| st.layer == layer.id && st.on_mask);
        let lmask = if painting_mask { layer.mask.as_ref() } else { layer.live_mask() };
        let u = match &self.stroke {
            Some(st) if st.layer == layer.id && st.smudge.is_none() => self.stroke_uniform(st, layer, 0),
            _ => CompUniform {
                color: [0.0; 4],
                layer_opacity: layer.opacity,
                stroke_opacity: 0.0,
                mode: layer.blend,
                flags: 0,
                offset: [0, 0],
                origin: [0, 0],
                clip_off: [0, 0],
                pad: [0, 0],
            },
        };
        let mut u = u;
        if let Some(f) = &layer.fill {
            f.setup(&mut u, self.w, self.h);
        }
        (u, lmask)
    }

    /// Draws `nodes` into the ping-pong pair of `level` (0 is the document) within
    /// `region`. Returns which of the pair holds the result.
    pub(crate) fn compose(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, nodes: &[Node], level: usize, region: IRect) -> usize {
        for (k, node) in nodes.iter().enumerate() {
            let target = k % 2;
            let below = 1 - target;
            let (src, base, mut u, lmask) = match node {
                Node::Layer(li) | Node::Fx(li, _) => {
                    let layer = &self.layers[*li];
                    let (mut u, mut lmask) = self.layer_uniform(layer);
                    let (mut view, mut at) = self.shown(layer);
                    // With a style the stroke and the mask are already in its pictures.
                    let fx = if let Node::Fx(_, s) = node { self.style_behind(*li, *s) } else { None };
                    if let Some(p) = fx.map(|(p, _)| p).or_else(|| layer.style.as_ref().and_then(|s| s.front())) {
                        (view, at, lmask) = (&p.tex.view, p.org, None);
                        u.flags = 0;
                    }
                    if let Some((_, f)) = fx {
                        u.flags = cflag::COVER;
                        u.color = [f.color[0], f.color[1], f.color[2], 1.0];
                        u.layer_opacity = layer.opacity * f.opacity;
                        u.mode = f.draw_mode();
                    }
                    u.offset = at;
                    if let Some((id, off)) = self.move_offset {
                        if id == layer.id || self.is_inside(*li, id) {
                            u.offset = [at[0] + off[0], at[1] + off[1]];
                        }
                    }
                    let base = self.clip_base(*li).map(|b| {
                        let (view, org) = self.shown(&self.layers[b]);
                        u.flags |= cflag::CLIP;
                        u.clip_off = org;
                        view
                    });
                    if lmask.is_some() {
                        u.flags |= cflag::LMASK;
                    }
                    if let Some(a) = &layer.adjust {
                        // The mask grey of a live mask stroke stays in color.r.
                        u.flags |= cflag::ADJUST;
                        u.pad = [a.shade(), a.steps() as i32];
                        let [h, s, l] = a.hsl();
                        u.color[1..4].copy_from_slice(&[h, s, l]);
                    }
                    (view, base, u, lmask.map(|m| &m.view))
                }
                Node::Skin(s, li) => {
                    let (view, origin, opacity) = self.skins.part(*s);
                    let base = self.clip_base(*li).map(|b| &self.layers[b]);
                    let u = CompUniform {
                        color: [0.0; 4],
                        layer_opacity: opacity,
                        stroke_opacity: 0.0,
                        mode: 0,
                        flags: if base.is_some() { cflag::CLIP } else { 0 },
                        offset: origin,
                        origin: [0, 0],
                        clip_off: base.map_or([0, 0], |b| self.shown(b).1),
                        pad: [0, 0],
                    };
                    (view, base.map(|b| self.shown(b).0), u, None)
                }
                Node::Group(gi, kids) => {
                    let fi = self.compose(gpu, enc, kids, level + 1, region);
                    let g = &self.layers[*gi];
                    let u = CompUniform {
                        color: [0.0; 4],
                        layer_opacity: g.opacity,
                        stroke_opacity: 0.0,
                        mode: g.blend,
                        flags: 0,
                        offset: [0, 0],
                        origin: [0, 0],
                        clip_off: [0, 0],
                        pad: [0, 0],
                    };
                    (&self.group_comp[level][fi].view, None, u, None)
                }
            };
            if k > 0 {
                u.flags |= cflag::HAS_BELOW;
            }
            let pair = if level == 0 { &self.comp } else { &self.group_comp[level - 1] };
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &pair[below].view, src, base, lmask);
            let mut pass = gpu::load_pass(enc, &pair[target].view, "composite");
            pass.set_pipeline(&gpu.pipes(self.depth).comp);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.set_scissor_rect(region.x0 as u32, region.y0 as u32, region.w(), region.h());
            pass.draw(0..3, 0..1);
        }
        (nodes.len() - 1) % 2
    }

    /// Makes sure the composite is complete and current (before export or colour picking).
    pub fn settle(&mut self, gpu: &mut Gpu) {
        // Onion skins are not part of the picture: without them now, back with the next frame.
        let skins = !self.skins.is_empty();
        self.full_dirty |= skins;
        self.skins.skip = true;
        let mut enc = gpu.encoder("settle");
        self.render(gpu, &mut enc);
        gpu.submit(enc);
        self.skins.skip = false;
        self.full_dirty |= skins;
    }

    // ---------- move ----------

    /// Whether the move tool has pixels to move in the active layer or group.
    pub fn moves(&self) -> bool {
        self.active < self.layers.len() && (self.block_start(self.active)..=self.active).any(|j| self.layers[j].pixels())
    }

    pub fn commit_move(&mut self, gpu: &mut Gpu) {
        let Some((id, off)) = self.move_offset.take() else { return };
        self.full_dirty = true;
        if off == [0, 0] {
            return;
        }
        let Some(top) = self.index_of(id) else { return };
        let label = if self.layers[top].group { "Move group" } else { "Move layer" };
        // A group moves every layer in it.
        let targets: Vec<usize> = (self.block_start(top)..=top).filter(|&j| self.layers[j].pixels()).collect();
        if targets.is_empty() {
            return;
        }
        for &i in &targets {
            self.ensure_full(gpu, i);
        }
        let full = self.full();
        let tmp = Tex::layer(&gpu.device, "move tmp", self.w, self.h, self.depth);
        let mut snaps = Vec::with_capacity(targets.len());
        for i in targets {
            let mut enc = gpu.encoder("move");
            snaps.push(self.snapshot(gpu, &mut enc, i, full));
            let layer = &self.layers[i];
            let u = CompUniform {
                color: [0.0; 4],
                layer_opacity: 1.0,
                stroke_opacity: 0.0,
                mode: 0,
                flags: cflag::OUT_LAYER,
                offset: off,
                origin: [0, 0],
                clip_off: [0, 0],
                pad: [0, 0],
            };
            let o = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &self.comp[0].view, &layer.tex.view, None, None);
            {
                let mut pass = gpu::load_pass(&mut enc, &tmp.view, "move");
                pass.set_pipeline(&gpu.pipes(self.depth).comp);
                pass.set_bind_group(0, &gpu.comp_ubind, &[o]);
                pass.set_bind_group(1, &bind, &[]);
                pass.draw(0..3, 0..1);
            }
            gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &self.layers[i].tex.texture, (0, 0), self.w, self.h);
            gpu.submit(enc);
            self.layers[i].rev += 1;
        }
        drop(tmp);
        let ids: Vec<u64> = (self.block_start(top)..=top).map(|j| self.layers[j].id).collect();
        snaps.extend(self.map_sources(gpu, self.full(), |id| ids.contains(&id), &|p| [p[0] + off[0] as f32, p[1] + off[1] as f32], None));
        self.push_history(label, snaps);
    }

    // ---------- filters ----------

    fn filter_pass(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, u: FilterUniform, src: &wgpu::TextureView, orig: &wgpu::TextureView, dst: &wgpu::TextureView) {
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &gpu.layouts.filter,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gpu.arena.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<FilterUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(orig) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(self.lut.as_ref().map(|t| &t.view).unwrap_or(&gpu.white.view)) },
            ],
        });
        let mut pass = gpu::load_pass(enc, dst, "filter");
        pass.set_pipeline(&gpu.pipes(self.depth).filter);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    /// Renders the filtered active layer into scratch and shows it in place of the layer.
    pub fn preview_filter(&mut self, gpu: &mut Gpu, f: Filter) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.paint_index().map(|i| &self.layers[i]) else { return };
        let id = layer.id;
        let has_sel = if self.sel.is_some() { 1 } else { 0 };
        let mut enc = gpu.encoder("filter");
        let base = FilterUniform { params: [0.0; 4], mode: 0, flags: has_sel, radius: 0, dir: 0 };
        if matches!(f, Filter::Blur { .. } | Filter::Unsharp { .. }) && self.tmp.is_none() {
            self.tmp = Some(Tex::layer(&gpu.device, "blur tmp", self.w, self.h, self.depth));
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "filter preview", self.w, self.h, self.depth));
        }
        let scratch = &self.scratch.as_ref().unwrap().view;
        let lv = &self.layers[self.active].tex.view;
        match f {
            Filter::Blur { radius } => {
                let tmp = self.tmp.as_ref().unwrap();
                let h = FilterUniform { mode: 4, radius, dir: 0, flags: 0, ..base };
                let v = FilterUniform { mode: 4, radius, dir: 1, ..base };
                self.filter_pass(gpu, &mut enc, h, lv, lv, &tmp.view);
                self.filter_pass(gpu, &mut enc, v, &tmp.view, lv, scratch);
            }
            Filter::Unsharp { radius, amount, threshold } => {
                // Blur into scratch, then sharpen against it into tmp and copy back.
                let tmp = self.tmp.as_ref().unwrap();
                let plain = FilterUniform { flags: 0, ..base };
                self.filter_pass(gpu, &mut enc, FilterUniform { mode: 4, radius, dir: 0, ..plain }, lv, lv, &tmp.view);
                self.filter_pass(gpu, &mut enc, FilterUniform { mode: 4, radius, dir: 1, ..plain }, &tmp.view, lv, scratch);
                let u = FilterUniform { mode: 12, params: [0.0, amount, threshold, 0.0], ..base };
                self.filter_pass(gpu, &mut enc, u, scratch, lv, &tmp.view);
                let s = self.scratch.as_ref().unwrap();
                gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &s.texture, (0, 0), self.w, self.h);
            }
            other => {
                let u = match other {
                    Filter::HueSat { hue, sat, light } => FilterUniform { mode: 0, params: [hue, sat, light, 0.0], ..base },
                    Filter::BrightContrast { bright, contrast } => FilterUniform { mode: 1, params: [bright, contrast, 0.0, 0.0], ..base },
                    Filter::Invert => FilterUniform { mode: 2, ..base },
                    Filter::Desaturate => FilterUniform { mode: 3, ..base },
                    Filter::FlipH => FilterUniform { mode: 5, ..base },
                    Filter::FlipV => FilterUniform { mode: 6, ..base },
                    Filter::Posterize { levels } => FilterUniform { mode: 7, params: [levels, 0.0, 0.0, 0.0], ..base },
                    Filter::Sharpen { amount } => FilterUniform { mode: 8, params: [amount, 0.0, 0.0, 0.0], ..base },
                    Filter::Lut { keep } => FilterUniform { mode: 9, params: [keep as u8 as f32, 0.0, 0.0, 0.0], ..base },
                    Filter::MotionBlur { angle, distance } => {
                        let (s, c) = angle.to_radians().sin_cos();
                        FilterUniform { mode: 10, params: [c, s, distance, 0.0], ..base }
                    }
                    Filter::Noise { amount, mono, seed } => FilterUniform { mode: 11, params: [amount, mono as u32 as f32, seed, 0.0], ..base },
                    Filter::Pixelate { size } => FilterUniform { mode: 13, params: [size, 0.0, 0.0, 0.0], ..base },
                    Filter::GradientMap => FilterUniform { mode: 14, ..base },
                    Filter::Liquify { cell } => FilterUniform { mode: 15, params: [cell, 0.0, 0.0, 0.0], ..base },
                    Filter::Blur { .. } | Filter::Unsharp { .. } => unreachable!(),
                };
                self.filter_pass(gpu, &mut enc, u, lv, lv, scratch);
            }
        }
        gpu.submit(enc);
        self.preview = Some(id);
        self.full_dirty = true;
    }

    pub fn apply_preview(&mut self, gpu: &mut Gpu, label: &'static str) {
        let Some(id) = self.preview.take() else { return };
        self.tmp = None;
        self.lut = None;
        let Some(scratch) = self.scratch.take() else { return };
        let Some(i) = self.index_of(id) else { return };
        let full = self.full();
        let mut enc = gpu.encoder("apply filter");
        let snap = self.snapshot(gpu, &mut enc, i, full);
        gpu::copy_region(&mut enc, &scratch.texture, (0, 0), &self.layers[i].tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        drop(scratch);
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history(label, vec![snap]);
    }

    pub fn cancel_preview(&mut self) {
        self.lut = None;
        if self.preview.take().is_some() {
            self.tmp = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }

    /// Writes part of the liquify grid (`gw` x `gh` points, RG32F) to the table slot,
    /// which holds it until the preview is applied or cancelled.
    pub fn set_liquify(&mut self, gpu: &Gpu, gw: u32, gh: u32, x: u32, y: u32, w: u32, h: u32, bytes: &[u8]) {
        if self.lut.as_ref().is_none_or(|t| (t.w, t.h) != (gw, gh) || t.format != wgpu::TextureFormat::Rg32Float) {
            self.lut = Some(Tex::new(&gpu.device, "liquify grid", gw, gh, wgpu::TextureFormat::Rg32Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST));
        }
        if let Some(t) = &self.lut {
            gpu.write_rgba(&t.texture, x, y, w, h, bytes, 8);
        }
    }

    /// Sets the 256 entry RGBA table that `Filter::Lut` applies (1 KB on the GPU at 8 bit).
    pub fn set_lut(&mut self, gpu: &Gpu, rgba: &[f32]) {
        if self.lut.as_ref().is_none_or(|t| (t.w, t.h) != (256, 1) || t.format != self.depth.format()) {
            self.lut = Some(Tex::layer(&gpu.device, "lut", 256, 1, self.depth));
        }
        if let Some(t) = &self.lut {
            gpu.write_raw(&t.texture, 0, 0, 256, 1, &self.depth.pack(rgba));
        }
    }

    pub fn apply_filter(&mut self, gpu: &mut Gpu, f: Filter, label: &'static str) {
        self.preview_filter(gpu, f);
        self.apply_preview(gpu, label);
    }

    // ---------- gradient ----------

    /// Shows a gradient over the active layer (redrawn once per frame while dragging).
    pub fn set_gradient(&mut self, gpu: &Gpu, g: Gradient) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.paint_index().map(|i| &self.layers[i]) else { return };
        if self.xform.is_some() || self.stroke.is_some() {
            return;
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "gradient preview", self.w, self.h, self.depth));
        }
        self.preview = Some(layer.id);
        self.grad = Some(g);
        self.grad_due = true;
        self.full_dirty = true;
    }

    fn draw_gradient(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.grad_due = false;
        let (Some(g), Some(scratch), Some(id)) = (self.grad, &self.scratch, self.preview) else { return };
        let Some(layer) = self.layers.iter().find(|l| l.id == id) else { return };
        let pm = |c: [f32; 4]| [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        let u = gpu::GradientUniform {
            a: g.a,
            b: g.b,
            c0: pm(g.c0),
            c1: pm(g.c1),
            radial: g.radial as u32,
            flags: (self.sel.is_some() as u32) | ((layer.lock_alpha as u32) << 1),
            opacity: g.opacity,
            pad: 0,
        };
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let bind = gpu.pair_bind::<gpu::GradientUniform>(&layer.tex.view, sel);
        let mut pass = gpu::load_pass(enc, &scratch.view, "gradient");
        pass.set_pipeline(&gpu.pipes(self.depth).gradient);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    pub fn apply_gradient(&mut self, gpu: &mut Gpu) {
        if self.grad_due {
            let mut enc = gpu.encoder("gradient");
            self.draw_gradient(gpu, &mut enc);
            gpu.submit(enc);
        }
        if self.grad.take().is_none() {
            return;
        }
        let Some(id) = self.preview.take() else { return };
        self.full_dirty = true;
        let Some(scratch) = self.scratch.take() else { return };
        let Some(i) = self.index_of(id) else { return };
        let r = self.sel_clip(self.full());
        if r.is_empty() {
            return;
        }
        let mut enc = gpu.encoder("apply gradient");
        let snap = self.snapshot(gpu, &mut enc, i, r);
        gpu::copy_region(&mut enc, &scratch.texture, (r.x0 as u32, r.y0 as u32), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.push_history("Gradient", vec![snap]);
    }

    pub fn cancel_gradient(&mut self) {
        self.grad_due = false;
        if self.grad.take().is_some() {
            self.preview = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }

    // ---------- clipboard ----------

    /// Premultiplied pixels in the document's depth of the selection (or everything
    /// painted) on the active layer or the whole picture, with where they came from. None
    /// when there is nothing to copy.
    pub fn copy_pixels(&mut self, gpu: &mut Gpu, merged: bool) -> Option<(IRect, Vec<u8>)> {
        let (full, d) = (self.full(), self.depth);
        let n = d.bytes();
        let px = if merged {
            self.read_composite_raw(gpu)
        } else {
            self.read_raw(gpu, self.active)
        };
        let r = match &self.sel {
            Some(s) => s.bounds.intersect(&full),
            None => d.bounds(&px, self.w),
        };
        if r.is_empty() {
            return None;
        }
        let (w, rw) = (self.w as usize, r.w() as usize);
        let mut out = Vec::with_capacity(rw * r.h() as usize * n);
        for y in r.y0 as usize..r.y1 as usize {
            let row = &px[(y * w + r.x0 as usize) * n..(y * w + r.x1 as usize) * n];
            match &self.sel {
                Some(s) => {
                    let m = &s.mask[y * w + r.x0 as usize..y * w + r.x1 as usize];
                    for (p, &m) in row.chunks_exact(n).zip(m) {
                        if d != Depth::U8 {
                            let mut b = [0u8; 16];
                            d.put(&mut b, d.get(p).map(|v| v * m as f32 / 255.0));
                            out.extend_from_slice(&b[..n]);
                            continue;
                        }
                        out.extend(p.iter().map(|&v| ((v as u32 * m as u32 + 127) / 255) as u8));
                    }
                }
                None => out.extend_from_slice(row),
            }
        }
        Some((r, out))
    }

    /// A new layer above the active one holding premultiplied pixels with their top left
    /// corner at `at` (cut off at the canvas edges).
    pub fn paste_layer(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, premul: &[u8], at: [i32; 2]) {
        let n = self.depth.bytes();
        let i = self.add_in_slot(gpu, name);
        let dst = IRect::new(at[0], at[1], at[0] + w as i32, at[1] + h as i32).intersect(&self.full());
        if !dst.is_empty() {
            let (sx, sy) = ((dst.x0 - at[0]) as usize, (dst.y0 - at[1]) as usize);
            let mut buf = Vec::with_capacity((dst.w() * dst.h()) as usize * n);
            for row in 0..dst.h() as usize {
                let s = ((sy + row) * w as usize + sx) * n;
                buf.extend_from_slice(&premul[s..s + dst.w() as usize * n]);
            }
            gpu.write_raw(&self.layers[i].tex.texture, dst.x0 as u32, dst.y0 as u32, dst.w(), dst.h(), &buf);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Paste", vec![Op::Remove { id }]);
    }

    // ---------- free transform ----------

    /// Lifts the selection (or everything on the active layer) into a floating transform.
    /// Returns false when there is nothing to transform.
    pub fn begin_transform(&mut self, gpu: &mut Gpu) -> bool {
        self.ensure_active_full(gpu);
        if self.xform.is_some() || self.stroke.is_some() || self.preview.is_some() {
            return false;
        }
        let Some(layer) = self.paint_index().map(|i| &self.layers[i]) else { return false };
        if self.active_hidden() {
            return false;
        }
        let id = layer.id;
        let full = self.full();
        let rect = match &self.sel {
            Some(s) => s.bounds.intersect(&full),
            None => self.depth.bounds(&gpu.read_raw(&layer.tex.texture, 0, 0, self.w, self.h), self.w),
        };
        if rect.is_empty() {
            return false;
        }
        let (rw, rh) = (rect.w(), rect.h());
        let mut px = gpu.read_raw(&layer.tex.texture, rect.x0 as u32, rect.y0 as u32, rw, rh);
        let (d, n) = (self.depth, self.depth.bytes());
        let src = Tex::layer(&gpu.device, "transform source", rw, rh, d);
        let mut base = None;
        if let Some(s) = &self.sel {
            // Split the pixels by the selection: the selected part floats, the rest stays.
            let mut rest = px.clone();
            for y in 0..rh as usize {
                let mrow = (rect.y0 as usize + y) * self.w as usize + rect.x0 as usize;
                for x in 0..rw as usize {
                    let m = s.mask[mrow + x] as u32;
                    let k = (y * rw as usize + x) * n;
                    if d != Depth::U8 {
                        let was = d.get(&px[k..]);
                        d.put(&mut px[k..], was.map(|v| v * m as f32 / 255.0));
                        let took = d.get(&px[k..]);
                        d.put(&mut rest[k..], std::array::from_fn(|c| was[c] - took[c]));
                        continue;
                    }
                    for c in 0..4 {
                        let v = px[k + c] as u32;
                        px[k + c] = ((v * m + 127) / 255) as u8;
                        rest[k + c] = (v - (v * m + 127) / 255) as u8;
                    }
                }
            }
            let b = Tex::layer(&gpu.device, "transform base", self.w, self.h, d);
            let mut enc = gpu.encoder("transform base");
            gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &b.texture, (0, 0), self.w, self.h);
            gpu.queue.submit(std::iter::once(enc.finish()));
            gpu.write_raw(&b.texture, rect.x0 as u32, rect.y0 as u32, rw, rh, &rest);
            base = Some(b);
        }
        gpu.write_raw(&src.texture, 0, 0, rw, rh, &px);
        drop(px);
        let center = [(rect.x0 + rect.x1) as f32 * 0.5, (rect.y0 + rect.y1) as f32 * 0.5];
        // Only the part of the selection inside the lifted box, so it can follow along.
        let sel_mask = self.sel.as_ref().map(|s| {
            let mut m = Vec::with_capacity((rw * rh) as usize);
            for y in 0..rh as usize {
                let row = (rect.y0 as usize + y) * self.w as usize + rect.x0 as usize;
                m.extend_from_slice(&s.mask[row..row + rw as usize]);
            }
            m
        });
        let mut x = Xform {
            layer: id,
            src,
            base,
            rect,
            center,
            sx: 1.0,
            sy: 1.0,
            rot: 0.0,
            mode: XMode::Free,
            quad: [[0.0; 2]; 4],
            mesh: [[0.0; 2]; 16],
            sel_mask,
            sourced: false,
        };
        x.quad = x.corners();
        self.xform = Some(x);
        self.start_preview(gpu, id);
        true
    }

    /// Shows the transform in place of layer `id` from now on.
    pub(crate) fn start_preview(&mut self, gpu: &Gpu, id: u64) {
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "transform preview", self.w, self.h, self.depth));
        }
        self.preview = Some(id);
        self.update_transform();
    }

    /// Marks the transform preview for redrawing (once per frame, however many pen
    /// samples moved the box).
    pub fn update_transform(&mut self) {
        if self.xform.is_some() {
            self.xform_due = true;
            self.full_dirty = true;
        }
    }

    fn draw_transform(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.xform_due = false;
        let (Some(x), Some(scratch)) = (&self.xform, &self.scratch) else { return };
        let (s, c) = x.rot.sin_cos();
        let (sx, sy) = (if x.sx.abs() < 1e-4 { 1e-4 } else { x.sx }, if x.sy.abs() < 1e-4 { 1e-4 } else { x.sy });
        let mut u = gpu::XformUniform::affine([c / sx, -s / sy, s / sx, c / sy], x.center, x.size(), x.base.is_some());
        if x.mode != XMode::Free {
            u.mode = if x.mode == XMode::Perspective { 1 } else { 2 };
            let h = x.hinv();
            u.hinv = [[h[0], h[1], h[2], 0.0], [h[3], h[4], h[5], 0.0], [h[6], h[7], h[8], 0.0]];
            if x.mode == XMode::Warp {
                for k in 0..8 {
                    let (a, b) = (x.mesh[k * 2], x.mesh[k * 2 + 1]);
                    u.mesh[k] = [a[0], a[1], b[0], b[1]];
                }
            }
        }
        let off = gpu.arena.push(&u);
        let base = x.base.as_ref().map(|b| &b.view).unwrap_or(&x.src.view);
        let bind = gpu.pair_bind::<gpu::XformUniform>(&x.src.view, base);
        let mut pass = gpu::load_pass(enc, &scratch.view, "transform");
        pass.set_pipeline(&gpu.pipes(self.depth).xform);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    /// Writes the transformed pixels into the layer as one history step.
    pub fn apply_transform(&mut self, gpu: &mut Gpu) {
        if self.xform_due {
            let mut enc = gpu.encoder("transform");
            self.draw_transform(gpu, &mut enc);
            gpu.submit(enc);
        }
        let Some(x) = self.xform.take() else { return };
        self.preview = None;
        self.full_dirty = true;
        let Some(scratch) = self.scratch.take() else { return };
        if x.sourced {
            return self.apply_source_transform(gpu, x, scratch);
        }
        if x.identity() {
            return;
        }
        let Some(i) = self.index_of(x.layer) else { return };
        // Only what changed: where the pixels were and where they are now.
        let r = x.rect.union(&x.bounds()).intersect(&self.full());
        if r.is_empty() {
            return;
        }
        let mut enc = gpu.encoder("apply transform");
        let snap = self.snapshot(gpu, &mut enc, i, r);
        gpu::copy_region(&mut enc, &scratch.texture, (r.x0 as u32, r.y0 as u32), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        let mut ops = vec![snap];
        // The selection follows the pixels: every document pixel the transform covers
        // looks up where it came from in the lifted part of the old selection.
        match &x.sel_mask {
            Some(m) => {
                let (w, h) = (self.w, self.h);
                let mut mask = vec![0u8; (w * h) as usize];
                let hinv = x.hinv();
                let (rw, rh) = (x.rect.w() as i32, x.rect.h() as i32);
                let b = x.bounds().intersect(&self.full());
                for y in b.y0..b.y1 {
                    for xx in b.x0..b.x1 {
                        let s = x.source_of([xx as f32 + 0.5, y as f32 + 0.5], &hinv);
                        let (sx, sy) = (s[0].floor() as i32, s[1].floor() as i32);
                        if sx >= 0 && sy >= 0 && sx < rw && sy < rh {
                            mask[(y as u32 * w + xx as u32) as usize] = m[(sy * rw + sx) as usize];
                        }
                    }
                }
                let outlines = raster::mask_outline(&mask, w, h).unwrap_or_default();
                ops.extend(self.sel_op(Some(&mask)));
                self.set_selection(gpu, mask, outlines);
            }
            None => {
                ops.extend(self.sel_op(None));
                self.sel = None;
            }
        }
        self.push_history("Transform", ops);
    }

    pub fn cancel_transform(&mut self) {
        self.xform_due = false;
        if self.xform.take().is_some() {
            self.preview = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }

    // ---------- selection ----------

    pub fn set_selection(&mut self, gpu: &Gpu, mask: Vec<u8>, outlines: Vec<Vec<[f32; 2]>>) {
        let (w, h) = (self.w as i32, self.h as i32);
        let mut b = IRect::EMPTY;
        for y in 0..h {
            let row = &mask[(y * w) as usize..((y + 1) * w) as usize];
            if let Some(x0) = row.iter().position(|&v| v > 0) {
                let x1 = row.iter().rposition(|&v| v > 0).unwrap_or(x0 as usize);
                b = b.union(&IRect::new(x0 as i32, y, x1 as i32 + 1, y + 1));
            }
        }
        // In quick mask an empty mask is a state of its own: everything is red.
        if b.is_empty() && !self.qm_on {
            self.sel = None;
            return;
        }
        let tex = match self.sel.take() {
            Some(s) => s.tex,
            None => Tex::new(
                &gpu.device,
                "selection",
                self.w,
                self.h,
                gpu::SEL_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            ),
        };
        gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &mask, 1);
        self.sel = Some(Selection { tex, mask, bounds: b, outlines });
    }

    // ---------- readback ----------

    /// A layer's pixels as RGBA8, whatever the depth; a group or adjustment layer reads as
    /// empty (none of its own).
    pub fn read_layer(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        self.read_as(gpu, i, 4)
    }

    /// `read_layer` in the document's own depth.
    pub fn read_raw(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        self.read_as(gpu, i, self.depth.bytes())
    }

    /// `n` bytes a pixel: 4 or those of the document's depth.
    fn read_as(&self, gpu: &Gpu, i: usize, n: usize) -> Vec<u8> {
        let read = |t: &Tex| if n == 4 { gpu.read_rgba(&t.texture, 0, 0, t.w, t.h) } else { gpu.read_raw(&t.texture, 0, 0, t.w, t.h) };
        let l = &self.layers[i];
        if l.pixels() && self.is_full(i) {
            return read(&l.tex);
        }
        let mut out = vec![0u8; self.w as usize * self.h as usize * n];
        if !l.pixels() {
            return out;
        }
        // A shrunk layer: its paint, placed where it belongs.
        let small = read(&l.tex);
        let (ox, oy) = (l.origin[0] as usize, l.origin[1] as usize);
        let rw = l.tex.w as usize * n;
        for y in 0..l.tex.h as usize {
            let d = ((oy + y) * self.w as usize + ox) * n;
            out[d..d + rw].copy_from_slice(&small[y * rw..(y + 1) * rw]);
        }
        out
    }

    /// The layer's texture covers the whole document (groups count as whole).
    pub fn is_full(&self, i: usize) -> bool {
        let l = &self.layers[i];
        !l.pixels() || (l.origin == [0, 0] && l.tex.w == self.w && l.tex.h == self.h)
    }

    /// Gives a shrunk layer its document-sized texture back, before anything edits it.
    pub fn ensure_full(&mut self, gpu: &Gpu, i: usize) {
        if i >= self.layers.len() || self.is_full(i) {
            return;
        }
        let full = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        let l = &self.layers[i];
        let mut enc = gpu.encoder("layer back to full size");
        gpu::clear_pass(&mut enc, &full.view, wgpu::Color::TRANSPARENT);
        gpu::copy_region(&mut enc, &l.tex.texture, (0, 0), &full.texture, (l.origin[0] as u32, l.origin[1] as u32), l.tex.w, l.tex.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let l = &mut self.layers[i];
        l.tex = full;
        l.origin = [0, 0];
        l.seen_rev = l.rev;
    }

    /// The layer being painted on is always whole.
    pub fn ensure_active_full(&mut self, gpu: &Gpu) {
        if self.layers.get(self.active).is_some_and(|l| l.pixels()) {
            self.ensure_full(gpu, self.active);
        }
    }

    /// Layer `i` was merged into: it is plain pixels now, as part of the last step.
    fn drop_source(&mut self, i: usize) {
        let Some(source) = self.layers[i].source.take() else { return };
        let op = Op::Source { id: self.layers[i].id, source: Some(source), tex: None };
        if let Some(e) = self.undo.last_mut() {
            e.ops.push(op);
        }
    }

    pub fn ensure_all_full(&mut self, gpu: &Gpu) {
        for i in 0..self.layers.len() {
            self.ensure_full(gpu, i);
        }
    }

    /// A layer that may be shrunk: pixels without a mask, not the one being worked on,
    /// changed since it was last looked at.
    fn may_shrink(&self, i: usize) -> bool {
        let l = &self.layers[i];
        l.pixels() && l.mask.is_none() && l.seen_rev != l.rev && Some(i) != self.paint_index() && self.preview != Some(l.id)
    }

    /// Whether `compact_idle` has work to do.
    pub fn shrink_pending(&self) -> bool {
        (0..self.layers.len()).any(|i| self.may_shrink(i))
    }

    /// Shrinks one idle layer to the box around its paint (it reads the layer back, so
    /// it runs only while nothing else happens). Returns true when it looked at one.
    pub fn compact_idle(&mut self, gpu: &Gpu) -> bool {
        if self.stroke.is_some() || self.xform.is_some() || self.preview.is_some() || self.move_offset.is_some() || self.grad.is_some() {
            return false;
        }
        let Some(i) = (0..self.layers.len()).find(|&i| self.may_shrink(i)) else { return false };
        self.layers[i].seen_rev = self.layers[i].rev;
        if !self.is_full(i) {
            return true;
        }
        let px = gpu.read_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h);
        let b = self.depth.bounds(&px, self.w);
        drop(px);
        // Worth it only when a good part of the layer is empty.
        let (full, area) = ((self.w * self.h) as u64, b.w() as u64 * b.h() as u64);
        if !b.is_empty() && area * 10 > full * 7 {
            return true;
        }
        let (x, y, w, h) = if b.is_empty() { (0, 0, 1, 1) } else { (b.x0, b.y0, b.w(), b.h()) };
        let small = Tex::layer(&gpu.device, "layer", w, h, self.depth);
        if !b.is_empty() {
            let mut enc = gpu.encoder("shrink layer");
            gpu::copy_region(&mut enc, &self.layers[i].tex.texture, (x as u32, y as u32), &small.texture, (0, 0), w, h);
            gpu.queue.submit(std::iter::once(enc.finish()));
        }
        let l = &mut self.layers[i];
        l.tex = small;
        l.origin = [x, y];
        true
    }

    pub fn read_composite(&mut self, gpu: &mut Gpu) -> Vec<u8> {
        self.settle(gpu);
        gpu.read_rgba(&self.comp[self.final_idx].texture, 0, 0, self.w, self.h)
    }

    /// `read_composite` in the document's own depth.
    pub fn read_composite_raw(&mut self, gpu: &mut Gpu) -> Vec<u8> {
        self.settle(gpu);
        gpu.read_raw(&self.comp[self.final_idx].texture, 0, 0, self.w, self.h)
    }

    /// Straight (not premultiplied) colour under a document pixel.
    pub fn pick(&mut self, gpu: &mut Gpu, x: i32, y: i32, merged: bool) -> Option<[f32; 4]> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return None;
        }
        self.ensure_active_full(gpu);
        let px = if merged {
            self.settle(gpu);
            gpu.read_raw(&self.comp[self.final_idx].texture, x as u32, y as u32, 1, 1)
        } else {
            let l = self.layers.get(self.active).filter(|l| l.pixels())?;
            gpu.read_raw(&l.tex.texture, x as u32, y as u32, 1, 1)
        };
        let [r, g, b, a] = self.depth.get(&px);
        if a <= 0.0 {
            return Some([0.0, 0.0, 0.0, 0.0]);
        }
        Some([(r / a).min(1.0), (g / a).min(1.0), (b / a).min(1.0), a])
    }

    /// Replaces a layer's pixels, given in the document's depth, without history (used
    /// when loading files).
    pub fn upload_layer(&mut self, gpu: &Gpu, i: usize, premul: &[u8]) {
        self.ensure_full(gpu, i);
        gpu.write_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h, premul);
        self.layers[i].rev += 1;
        self.full_dirty = true;
    }

    /// Adds an empty layer at the top without history (used when loading files).
    pub fn push_layer_raw(&mut self, gpu: &Gpu, name: &str) -> usize {
        let n = self.layers.len();
        self.add_layer_raw(gpu, name, None, n)
    }

    pub fn remove_all_layers(&mut self) {
        self.layers.clear();
        self.active = 0;
        self.full_dirty = true;
    }
}

pub fn f32_to_f16(v: f32) -> u16 {
    let v = v.clamp(0.0, 1.0);
    if v == 0.0 {
        return 0;
    }
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = (bits >> 13) & 0x3ff;
    if exp <= 0 {
        return 0;
    }
    ((exp as u32) << 10 | mant) as u16
}
