//! Layers, strokes, selections, history steps and the other types of the document.

use crate::adjust::Adjust;
use crate::depth::Depth;
use crate::fill::Fill;
use crate::gpu::Tex;
use crate::source::Source;
use crate::style::Style;
use crate::stylegpu::Styled;
use super::IRect;

/// Layer blend modes. The index is what files store, so new modes go at the end;
/// `BLEND_MENU` gives Photoshop's order for the menu.
pub const BLEND_NAMES: [&str; 31] = [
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
    // From here on Krita's own, which Photoshop does not have.
    "Grain Merge",
    "Grain Extract",
    "Easy Dodge",
    "Gamma Dark",
];

/// What Krita's modes become where only Photoshop's 27 are known, from index 27 on. Grain
/// Merge is the same as Linear Light at half the opacity, wherever something opaque lies below.
const STANDINS: [u32; 4] = [19, 13, 6, 7];

/// Mode and opacity for a file that knows Photoshop's modes only.
pub fn standin(blend: u32, opacity: f32) -> (u32, f32) {
    match (blend as usize).checked_sub(27).and_then(|k| STANDINS.get(k)) {
        Some(&m) => (m, if m == 19 { opacity * 0.5 } else { opacity }),
        None => (blend.min(26), opacity),
    }
}

/// The blend menu in Photoshop's order and groups.
pub const BLEND_MENU: [&[u32]; 6] = [&[0, 26], &[4, 1, 7, 18, 30, 24], &[5, 2, 6, 12, 29, 25], &[3, 9, 8, 20, 19, 21, 22, 27], &[10, 11, 13, 23, 28], &[14, 15, 16, 17]];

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
    pub tags: Tags,
}

/// What the layers panel keeps about a layer besides its look (ui/layerui.rs).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Tags {
    /// Colour mark, 0 for none.
    pub mark: u8,
    /// `lock::` bits.
    pub lock: u8,
    /// Layers with the same number move together, 0 for none.
    pub link: u32,
}

/// Name, opacity, blend, visible, lock alpha, clip, parent, mask on, tags: what a "Layer
/// properties" step restores.
pub type LayerProps = (String, f32, u32, bool, bool, bool, u64, bool, Tags);

impl Layer {
    pub fn props(&self) -> LayerProps {
        (self.name.clone(), self.opacity, self.blend, self.visible, self.lock_alpha, self.clip, self.parent, self.mask_on, self.tags)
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

pub(super) fn node_depth(nodes: &[Node]) -> usize {
    nodes
        .iter()
        .map(|n| match n {
            Node::Layer(_) | Node::Fx(..) | Node::Skin(..) => 0,
            Node::Group(_, kids) => 1 + node_depth(kids),
        })
        .max()
        .unwrap_or(0)
}

pub(super) fn node_count(nodes: &[Node]) -> usize {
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
pub(super) enum Place {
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
    pub(super) tmp: Tex,
    pub(super) tmp_size: u32,
    pub(super) last: Option<[f32; 2]>,
    pub(super) strength: f32,
    /// Brush colour and paint load for wet mixing.
    pub(super) paint: [f32; 4],
    /// How far the stroke has gone, for the paint running out.
    pub(super) travel: f32,
    /// Clone stamp or healing brush: copy from `orig` at this offset instead of smudging.
    pub(super) clone: Option<crate::clone::Source>,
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

/// What the locks of a layer keep from changing.
pub mod lock {
    pub const PIXELS: u8 = 1;
    pub const POSITION: u8 = 2;
    pub const ALL: u8 = 4;
}

pub struct Selection {
    pub tex: Tex,
    pub mask: Vec<u8>,
    pub bounds: IRect,
    /// Outlines in document pixels, drawn as marching ants.
    pub outlines: Vec<Vec<[f32; 2]>>,
}

impl Selection {
    /// The rows inside `r` of a selection `w` wide, so it can follow a transform.
    pub(super) fn part(&self, r: IRect, w: u32) -> Vec<u8> {
        let mut m = Vec::with_capacity((r.w() * r.h()) as usize);
        for y in r.y0 as usize..r.y1 as usize {
            m.extend_from_slice(&self.mask[y * w as usize + r.x0 as usize..y * w as usize + r.x1 as usize]);
        }
        m
    }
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
    /// Which way guides, vanishing points and the centre of symmetry go.
    Aids(crate::aids::Follow),
    /// A layer's style (None: it had none).
    Style { id: u64, style: Option<Box<Style>> },
    /// The document's colour profile.
    Profile(crate::icc::DocProfile),
    /// The bit depth: every layer's pixels and origin in it.
    Depth { depth: Depth, texs: Vec<(u64, Tex, [i32; 2])> },
    /// The timeline: which drawing shows when.
    Anim(crate::anim::AnimState),
    /// The layer comps.
    Comps(Vec<super::comps::Comp>),
}

impl Op {
    pub(super) fn bytes(&self) -> u64 {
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
            Op::Comps(l) => 64 + l.iter().map(|c| c.layers.len() as u64 * 48).sum::<u64>(),
            Op::Style { style: Some(s), .. } => 64 + s.size(),
            Op::Assist { list } => 64 + list.len() as u64 * 36,
            _ => 64,
        }
    }
}

pub struct HistoryEntry {
    pub label: &'static str,
    pub(crate) ops: Vec<Op>,
    /// The animation frame the step was made on.
    pub(super) frame: u32,
    /// The stroke's number in the time lapse, 0 for none.
    pub(super) stroke: u32,
}
