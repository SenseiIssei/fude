//! The document on the GPU: layers, the stroke mask, compositing, selection and history.

mod arrange;
pub mod comps;
mod compose;
mod filters;
mod gradient;
mod groupfx;
mod history;
mod layers;
mod masks;
mod multi;
mod pixels;
mod rect;
mod bend;
mod remake;
mod selxform;
mod size;
mod stroke;
mod transform;
mod together;
mod tree;
mod types;
mod xform;

use crate::depth::Depth;
use crate::gpu::{self, Gpu, StampInstance, Tex};

use history::UNDO_BUDGET;
pub use arrange::{ALIGN, LOCKED_ALL, LOCKED_PIXELS, LOCKED_PLACE};
pub use pixels::*;
pub use rect::*;
pub use bend::{Bend, Last, Sampling};
pub use gradient::Gradient;
pub use remake::Remake;
pub use selxform::SEL_XFORM;
pub use types::*;
pub use xform::*;

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub layers: Vec<Layer>,
    pub active: usize,
    /// Layers picked together in the panel, the active one among them; empty for one alone
    /// (multi.rs).
    pub picked: Vec<u64>,
    /// Group buffers the pictures of styled groups needed, until nothing happens.
    pub(crate) flat_need: usize,
    /// Collects the steps of `as_one`.
    batch: Option<Vec<Op>>,
    /// What the colours mean, None is sRGB.
    pub profile: crate::icc::DocProfile,
    /// Bits per channel of layers and composites.
    pub depth: Depth,
    next_id: u64,
    pub(crate) comp: [Tex; 2],
    /// Ping-pong pairs for groups drawn on their own, one pair per nesting level that
    /// needs it. Empty while no group needs one.
    pub(crate) group_comp: Vec<[Tex; 2]>,
    pub(crate) final_idx: usize,
    comp_n: usize,
    /// Full size scratch, only alive while a filter preview is shown.
    pub(crate) scratch: Option<Tex>,
    /// A filter still working on the preview (fx.rs).
    pub(crate) fx_job: Option<Box<crate::fx::Job>>,
    /// Helper textures of filter layers (fxlayer.rs), let go when nothing happens.
    pub(crate) fx_tmp: std::cell::RefCell<Option<crate::fxlayer::LayerTmp>>,
    /// The layer whose preview or adjustment is taken away for a look.
    pub(crate) before: Option<u64>,
    pub lut: Option<Tex>,
    pub(crate) mask: Tex,
    pub sel: Option<Selection>,
    /// Selections kept under a name (channels.rs).
    pub saved: Vec<crate::channels::Saved>,
    pub(crate) stroke: Option<ActiveStroke>,
    /// Quick mask: strokes paint the selection, shown as a red film.
    pub qm_on: bool,
    /// The film stands for no selection at all: all of it is clear.
    pub(crate) qm_blank: bool,
    pub(crate) qm_pipe: Option<crate::quickmask::QmPipe>,
    /// The mask a window shows over the picture (selfilm.rs).
    pub(crate) film: Option<crate::selfilm::Film>,
    /// Radial symmetry for the stroke: axis count and centre.
    pub radial: Option<(u32, [f32; 2])>,
    /// Drawing assistants (assist.rs) and tile mode (tile.rs).
    pub assists: Vec<crate::assist::Assist>,
    /// Guides, vanishing points and the centre of symmetry (aids.rs).
    pub aids: crate::aids::Aids,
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
    /// How moved pixels are read, the finished transform to do again, and what bends.
    pub sampling: Sampling,
    pub last_xform: Option<Last>,
    bend_pipe: Option<bend::BendPipe>,
    xform_due: bool,
    pub grad: Option<Gradient>,
    grad_due: bool,
    grad_pipe: Option<gradient::GradPipe>,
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
    /// Kept states of the layer list (canvas/comps.rs).
    pub comps: Vec<comps::Comp>,
    pub skins: crate::onion::Skins,
    /// Layers moved by keyframes, as the frame shown has them (posed.rs).
    pub posed: crate::posed::PosedSet,
    /// The time lapse being recorded (lapse.rs).
    pub lapse: Option<Box<crate::lapse::Rec>>,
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
            picked: Vec::new(),
            flat_need: 0,
            batch: None,
            profile: None,
            depth,
            next_id: 1,
            comp: [Tex::layer(d, "composite a", w, h, depth), Tex::layer(d, "composite b", w, h, depth)],
            group_comp: Vec::new(),
            final_idx: 0,
            comp_n: usize::MAX,
            scratch: None,
            fx_job: None,
            fx_tmp: Default::default(),
            before: None,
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
            saved: Vec::new(),
            stroke: None,
            qm_on: false,
            qm_blank: false,
            qm_pipe: None,
            film: None,
            radial: None,
            assists: Vec::new(),
            aids: Default::default(),
            wrap: false,
            pending: Vec::with_capacity(1024),
            stamp_buf: Self::make_stamp_buf(gpu, stamp_cap),
            stamp_cap,
            dirty: None,
            full_dirty: true,
            style_tmp: None,
            move_offset: None,
            comps: Vec::new(),
            preview: None,
            xform: None,
            sampling: Sampling::default(),
            last_xform: None,
            bend_pipe: None,
            xform_due: false,
            grad: None,
            grad_due: false,
            grad_pipe: None,
            undo: Vec::new(),
            redo: Vec::new(),
            modified: false,
            revision: 0,
            edit_mask: false,
            undo_budget: UNDO_BUDGET,
            steps_total: 0,
            anim: None,
            skins: Default::default(),
            posed: Default::default(),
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

    /// Shows this layer without the change being previewed, or an adjustment layer not at all.
    pub fn set_before(&mut self, id: Option<u64>) {
        if self.before != id {
            self.before = id;
            self.full_dirty = true;
        }
    }

    pub fn mark_all_dirty(&mut self) {
        self.full_dirty = true;
    }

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
}
