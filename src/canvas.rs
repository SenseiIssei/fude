//! The document on the GPU: layers, the stroke mask, compositing, selection and history.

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
            (x + r).ceil() as i32 + 1,
            (y + r).ceil() as i32 + 1,
        ));
    }
    pub fn w(&self) -> u32 {
        (self.x1 - self.x0).max(0) as u32
    }
    pub fn h(&self) -> u32 {
        (self.y1 - self.y0).max(0) as u32
    }
}

pub const BLEND_NAMES: [&str; 14] = [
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
];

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
}

/// Name, opacity, blend, visible, lock alpha, clip: what a "Layer properties" step restores.
pub type LayerProps = (String, f32, u32, bool, bool, bool);

impl Layer {
    pub fn props(&self) -> LayerProps {
        (self.name.clone(), self.opacity, self.blend, self.visible, self.lock_alpha, self.clip)
    }
}

#[derive(Clone, Copy)]
pub struct StrokeStyle {
    pub color: [f32; 3],
    pub opacity: f32,
    pub erase: bool,
    pub grain: f32,
    pub grain_scale: f32,
}

struct ActiveStroke {
    style: StrokeStyle,
    layer: u64,
    bounds: IRect,
    mask_full: bool,
    smudge: Option<Smudge>,
}

/// A smudge stroke works on the layer directly, dab by dab.
struct Smudge {
    /// The layer as it was before the stroke; cropped into the undo step at the end.
    orig: Tex,
    /// Copy of one dab's surroundings, grown when a dab needs more room.
    tmp: Tex,
    tmp_size: u32,
    last: Option<[f32; 2]>,
    strength: f32,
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
}

impl Xform {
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

    fn bounds(&self) -> IRect {
        let mut r = IRect::EMPTY;
        for p in self.corners() {
            r.add_circle(p[0], p[1], 1.0);
        }
        r
    }

    pub fn identity(&self) -> bool {
        let c0 = [(self.rect.x0 + self.rect.x1) as f32 * 0.5, (self.rect.y0 + self.rect.y1) as f32 * 0.5];
        self.sx == 1.0 && self.sy == 1.0 && self.rot == 0.0 && self.center == c0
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
}

/// One reversible step. Applying an op returns the op that undoes it.
pub enum Op {
    Pixels { layer: u64, x: u32, y: u32, tex: Tex },
    Insert { index: usize, layer: Box<Layer> },
    Remove { id: u64 },
    Props { id: u64, props: LayerProps },
    Order { ids: Vec<u64> },
    /// The whole document changed size: every layer's pixels at that size.
    Resize { w: u32, h: u32, texs: Vec<(u64, Tex)> },
}

impl Op {
    fn bytes(&self) -> u64 {
        match self {
            Op::Pixels { tex, .. } => tex.bytes(),
            Op::Insert { layer, .. } => layer.tex.bytes(),
            Op::Resize { texs, .. } => texs.iter().map(|(_, t)| t.bytes()).sum(),
            _ => 64,
        }
    }
}

pub struct HistoryEntry {
    pub label: &'static str,
    ops: Vec<Op>,
}

const UNDO_BUDGET: u64 = 320 * 1024 * 1024;
const UNDO_STEPS: usize = 100;

pub struct Canvas {
    pub w: u32,
    pub h: u32,
    pub layers: Vec<Layer>,
    pub active: usize,
    next_id: u64,
    comp: [Tex; 2],
    final_idx: usize,
    comp_n: usize,
    /// Full size scratch, only alive while a filter preview is shown.
    scratch: Option<Tex>,
    tmp: Option<Tex>,
    mask: Tex,
    pub sel: Option<Selection>,
    stroke: Option<ActiveStroke>,
    pending: Vec<StampInstance>,
    stamp_buf: wgpu::Buffer,
    stamp_cap: usize,
    dirty: Option<IRect>,
    full_dirty: bool,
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
}

/// Tight bounds of every pixel with some alpha in a row major RGBA image.
fn alpha_bounds(px: &[u8], w: u32) -> IRect {
    let mut r = IRect::EMPTY;
    for (y, row) in px.chunks_exact(w as usize * 4).enumerate() {
        if let Some(x0) = row.chunks_exact(4).position(|p| p[3] > 0) {
            let x1 = row.chunks_exact(4).rposition(|p| p[3] > 0).unwrap_or(x0);
            r = r.union(&IRect::new(x0 as i32, y as i32, x1 as i32 + 1, y as i32 + 1));
        }
    }
    r
}

fn premul(c: [f32; 3], a: f32) -> wgpu::Color {
    wgpu::Color { r: (c[0] * a) as f64, g: (c[1] * a) as f64, b: (c[2] * a) as f64, a: a as f64 }
}

impl Canvas {
    pub fn new(gpu: &Gpu, w: u32, h: u32, background: Option<[f32; 3]>) -> Self {
        let d = &gpu.device;
        let stamp_cap = 4096;
        let mut c = Self {
            w,
            h,
            layers: Vec::new(),
            active: 0,
            next_id: 1,
            comp: [Tex::layer(d, "composite a", w, h), Tex::layer(d, "composite b", w, h)],
            final_idx: 0,
            comp_n: usize::MAX,
            scratch: None,
            tmp: None,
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
            pending: Vec::with_capacity(1024),
            stamp_buf: Self::make_stamp_buf(gpu, stamp_cap),
            stamp_cap,
            dirty: None,
            full_dirty: true,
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
        let tex = Tex::layer(&gpu.device, name, self.w, self.h);
        let mut enc = gpu.encoder("new layer");
        let color = match fill {
            Some((c, a)) => premul(c, a),
            None => wgpu::Color::TRANSPARENT,
        };
        gpu::clear_pass(&mut enc, &tex.view, color);
        gpu.queue.submit(std::iter::once(enc.finish()));
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, rev: 1 }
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

    pub fn push_history(&mut self, label: &'static str, ops: Vec<Op>) {
        if ops.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(HistoryEntry { label, ops });
        self.modified = true;
        self.revision += 1;
        let mut total: u64 = self.undo.iter().flat_map(|e| e.ops.iter()).map(|o| o.bytes()).sum();
        while self.undo.len() > 1 && (total > UNDO_BUDGET || self.undo.len() > UNDO_STEPS) {
            let e = self.undo.remove(0);
            total -= e.ops.iter().map(|o| o.bytes()).sum::<u64>();
        }
    }

    fn apply_op(&mut self, gpu: &Gpu, op: Op) -> Option<Op> {
        match op {
            Op::Pixels { layer, x, y, tex } => {
                let i = self.index_of(layer)?;
                let cur = Tex::layer(&gpu.device, "undo", tex.w, tex.h);
                let mut enc = gpu.encoder("undo pixels");
                let l = &self.layers[i];
                gpu::copy_region(&mut enc, &l.tex.texture, (x, y), &cur.texture, (0, 0), tex.w, tex.h);
                gpu::copy_region(&mut enc, &tex.texture, (0, 0), &l.tex.texture, (x, y), tex.w, tex.h);
                gpu.queue.submit(std::iter::once(enc.finish()));
                self.layers[i].rev += 1;
                self.mark_dirty(IRect::new(x as i32, y as i32, (x + tex.w) as i32, (y + tex.h) as i32));
                Some(Op::Pixels { layer, x, y, tex: cur })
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
                let layer = self.layers.remove(i);
                if self.active >= self.layers.len() {
                    self.active = self.layers.len().saturating_sub(1);
                }
                self.full_dirty = true;
                Some(Op::Insert { index: i, layer: Box::new(layer) })
            }
            Op::Props { id, props } => {
                let i = self.index_of(id)?;
                let l = &mut self.layers[i];
                let inv = Op::Props { id, props: l.props() };
                (l.name, l.opacity, l.blend, l.visible, l.lock_alpha, l.clip) = props;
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
            Op::Resize { w, h, texs } => {
                let (ow, oh) = (self.w, self.h);
                let mut old = Vec::with_capacity(texs.len());
                for (id, tex) in texs {
                    if let Some(i) = self.index_of(id) {
                        let l = &mut self.layers[i];
                        old.push((id, std::mem::replace(&mut l.tex, tex)));
                        l.rev += 1;
                    }
                }
                self.set_size(gpu, w, h);
                Some(Op::Resize { w: ow, h: oh, texs: old })
            }
        }
    }

    /// New document size: rebuilds the size bound working textures and drops anything
    /// tied to the old pixels (selection, previews).
    fn set_size(&mut self, gpu: &Gpu, w: u32, h: u32) {
        let d = &gpu.device;
        self.w = w;
        self.h = h;
        self.comp = [Tex::layer(d, "composite a", w, h), Tex::layer(d, "composite b", w, h)];
        self.mask = Tex::new(
            d,
            "stroke mask",
            w,
            h,
            gpu::MASK_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
        );
        self.final_idx = 0;
        self.comp_n = usize::MAX;
        self.scratch = None;
        self.tmp = None;
        self.sel = None;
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
        if (w, h) == (self.w, self.h) && offset.is_none_or(|o| o == [0, 0]) {
            return;
        }
        let (ow, oh) = (self.w, self.h);
        let mut old = Vec::with_capacity(self.layers.len());
        for i in 0..self.layers.len() {
            let tex = Tex::layer(&gpu.device, "layer", w, h);
            let mut enc = gpu.encoder("resize");
            match offset {
                Some([dx, dy]) => {
                    gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::TRANSPARENT);
                    let dst = IRect::new(dx, dy, dx + ow as i32, dy + oh as i32).intersect(&IRect::full(w, h));
                    if !dst.is_empty() {
                        let s = (dst.x0 - dx, dst.y0 - dy);
                        gpu::copy_region(&mut enc, &self.layers[i].tex.texture, (s.0 as u32, s.1 as u32), &tex.texture, (dst.x0 as u32, dst.y0 as u32), dst.w(), dst.h());
                    }
                }
                None => {
                    let u = gpu::XformUniform {
                        inv: [ow as f32 / w as f32, 0.0, 0.0, oh as f32 / h as f32],
                        center: [w as f32 * 0.5, h as f32 * 0.5],
                        size: [ow as f32, oh as f32],
                        has_base: 0,
                        pad: [0; 3],
                    };
                    let off = gpu.arena.push(&u);
                    let view = &self.layers[i].tex.view;
                    let bind = gpu.pair_bind::<gpu::XformUniform>(view, view);
                    let mut pass = gpu::load_pass(&mut enc, &tex.view, "scale");
                    pass.set_pipeline(&gpu.xform_pipeline);
                    pass.set_bind_group(0, &bind, &[off]);
                    pass.draw(0..3, 0..1);
                }
            }
            gpu.submit(enc);
            let l = &mut self.layers[i];
            old.push((l.id, std::mem::replace(&mut l.tex, tex)));
            l.rev += 1;
        }
        self.set_size(gpu, w, h);
        self.push_history(label, vec![Op::Resize { w: ow, h: oh, texs: old }]);
    }

    pub fn undo(&mut self, gpu: &Gpu) -> Option<&'static str> {
        self.cancel_stroke();
        let e = self.undo.pop()?;
        let mut inv = Vec::new();
        for op in e.ops.into_iter().rev() {
            if let Some(i) = self.apply_op(gpu, op) {
                inv.push(i);
            }
        }
        inv.reverse();
        self.redo.push(HistoryEntry { label: e.label, ops: inv });
        self.modified = true;
        self.revision += 1;
        Some(e.label)
    }

    pub fn redo(&mut self, gpu: &Gpu) -> Option<&'static str> {
        self.cancel_stroke();
        let e = self.redo.pop()?;
        let mut inv = Vec::new();
        for op in e.ops.into_iter().rev() {
            if let Some(i) = self.apply_op(gpu, op) {
                inv.push(i);
            }
        }
        inv.reverse();
        self.undo.push(HistoryEntry { label: e.label, ops: inv });
        self.modified = true;
        self.revision += 1;
        Some(e.label)
    }

    /// Copies a region of a layer into a history op before it is changed.
    fn snapshot(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, index: usize, r: IRect) -> Op {
        let l = &self.layers[index];
        let tex = Tex::layer(&gpu.device, "undo", r.w(), r.h());
        gpu::copy_region(enc, &l.tex.texture, (r.x0 as u32, r.y0 as u32), &tex.texture, (0, 0), r.w(), r.h());
        Op::Pixels { layer: l.id, x: r.x0 as u32, y: r.y0 as u32, tex }
    }

    // ---------- layer commands ----------

    pub fn add_layer(&mut self, gpu: &Gpu) {
        let name = self.unique_name("Layer");
        let at = (self.active + 1).min(self.layers.len());
        let i = self.add_layer_raw(gpu, &name, None, at);
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("New layer", vec![Op::Remove { id }]);
    }

    pub fn add_layer_with_pixels(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, rgba_premul: &[u8]) {
        let at = (self.active + 1).min(self.layers.len());
        let i = self.add_layer_raw(gpu, name, None, at);
        let (cw, ch) = (w.min(self.w), h.min(self.h));
        if cw > 0 && ch > 0 {
            let mut buf = Vec::with_capacity((cw * ch * 4) as usize);
            for row in 0..ch as usize {
                let s = row * w as usize * 4;
                buf.extend_from_slice(&rgba_premul[s..s + cw as usize * 4]);
            }
            gpu.write_rgba(&self.layers[i].tex.texture, 0, 0, cw, ch, &buf, 4);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Place image", vec![Op::Remove { id }]);
    }

    pub fn duplicate_layer(&mut self, gpu: &Gpu) {
        let Some(src) = self.layers.get(self.active) else { return };
        let name = format!("{} copy", src.name);
        let (opacity, blend, lock, clip) = (src.opacity, src.blend, src.lock_alpha, src.clip);
        let mut layer = self.create_layer(gpu, &name, None);
        let mut enc = gpu.encoder("duplicate");
        gpu::copy_region(&mut enc, &self.layers[self.active].tex.texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        layer.opacity = opacity;
        layer.blend = blend;
        layer.lock_alpha = lock;
        layer.clip = clip;
        let id = layer.id;
        self.layers.insert(self.active + 1, layer);
        self.active += 1;
        self.full_dirty = true;
        self.push_history("Duplicate layer", vec![Op::Remove { id }]);
    }

    pub fn delete_layer(&mut self) {
        if self.layers.len() <= 1 {
            return;
        }
        let i = self.active;
        let layer = self.layers.remove(i);
        self.active = i.saturating_sub(1).min(self.layers.len() - 1);
        self.full_dirty = true;
        self.push_history("Delete layer", vec![Op::Insert { index: i, layer: Box::new(layer) }]);
    }

    pub fn move_layer(&mut self, from: usize, to: usize) {
        if from >= self.layers.len() || to >= self.layers.len() || from == to {
            return;
        }
        let old: Vec<u64> = self.layers.iter().map(|l| l.id).collect();
        let l = self.layers.remove(from);
        self.layers.insert(to, l);
        self.active = to;
        self.full_dirty = true;
        self.push_history("Reorder layers", vec![Op::Order { ids: old }]);
    }

    /// Records a property change made directly on a layer (opacity slider, blend mode...).
    pub fn record_props(&mut self, id: u64, before: LayerProps) {
        self.push_history("Layer properties", vec![Op::Props { id, props: before }]);
        self.full_dirty = true;
    }

    /// The layer a clipped layer at `i` is clipped to, if any.
    pub fn clip_base(&self, i: usize) -> Option<usize> {
        if !self.layers.get(i)?.clip {
            return None;
        }
        (0..i).rev().find(|&j| !self.layers[j].clip)
    }

    pub fn toggle_clip(&mut self) {
        let i = self.active;
        let Some(l) = self.layers.get(i) else { return };
        let before = l.props();
        let id = l.id;
        self.layers[i].clip = !before.5;
        self.record_props(id, before);
    }

    pub fn merge_down(&mut self, gpu: &mut Gpu) {
        let i = self.active;
        if i == 0 || i >= self.layers.len() {
            return;
        }
        let full = self.full();
        let mut enc = gpu.encoder("merge down");
        let snap = self.snapshot(gpu, &mut enc, i - 1, full);
        // Upper over lower with the upper's blend mode and opacity, written to scratch.
        let up = &self.layers[i];
        let lo = &self.layers[i - 1];
        // A clipped layer merging onto its own base keeps only what the base covers.
        let clip = up.clip && !lo.clip;
        let off = gpu.arena.push(&CompUniform {
            color: [0.0; 4],
            layer_opacity: if up.visible { up.opacity } else { 0.0 },
            stroke_opacity: 0.0,
            mode: up.blend,
            flags: cflag::HAS_BELOW | if clip { cflag::CLIP } else { 0 },
            offset: [0, 0],
            origin: [0, 0],
        });
        let bind = self.comp_bind(gpu, &lo.tex.view, &up.tex.view, Some(&lo.tex.view));
        let tmp = Tex::layer(&gpu.device, "merge tmp", self.w, self.h);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "merge");
            pass.set_pipeline(&gpu.comp_pipeline);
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
    }

    pub fn clear_layer(&mut self, gpu: &mut Gpu) {
        let style = StrokeStyle { color: [0.0; 3], opacity: 1.0, erase: true, grain: 0.0, grain_scale: 1.0 };
        self.apply_full(gpu, style, "Clear");
    }

    // ---------- strokes ----------

    pub fn stroke_active(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn begin_stroke(&mut self, gpu: &Gpu, style: StrokeStyle) -> bool {
        let Some(layer) = self.layers.get(self.active) else { return false };
        if !layer.visible {
            return false;
        }
        let id = layer.id;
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
            }),
        );
        self.stroke = Some(ActiveStroke { style, layer: id, bounds: IRect::EMPTY, mask_full: false, smudge: None });
        true
    }

    /// Starts a smudge stroke on the active layer. `strength` is the brush opacity.
    pub fn begin_smudge(&mut self, gpu: &Gpu, strength: f32) -> bool {
        let Some(layer) = self.layers.get(self.active) else { return false };
        if !layer.visible {
            return false;
        }
        let id = layer.id;
        self.pending.clear();
        let orig = Tex::layer(&gpu.device, "smudge undo", self.w, self.h);
        let mut enc = gpu.encoder("begin smudge");
        gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &orig.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let tmp_size = 128;
        let tmp = Tex::layer(&gpu.device, "smudge dab", tmp_size, tmp_size);
        let style = StrokeStyle { color: [0.0; 3], opacity: 0.0, erase: false, grain: 0.0, grain_scale: 1.0 };
        let smudge = Smudge { orig, tmp, tmp_size, last: None, strength };
        self.stroke = Some(ActiveStroke { style, layer: id, bounds: IRect::EMPTY, mask_full: false, smudge: Some(smudge) });
        true
    }

    pub fn smudging(&self) -> bool {
        self.stroke.as_ref().is_some_and(|s| s.smudge.is_some())
    }

    pub fn add_stamps(&mut self, gpu: &mut Gpu, stamps: &[StampInstance]) {
        if self.smudging() {
            self.smudge_stamps(gpu, stamps);
            return;
        }
        let Some(st) = self.stroke.as_mut() else { return };
        for s in stamps {
            st.bounds.add_circle(s.pos[0], s.pos[1], s.radius);
        }
        self.pending.extend_from_slice(stamps);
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
        for chunk in stamps.chunks(200) {
            let mut enc = gpu.encoder("smudge");
            for s in chunk {
                let Some(last) = sm.last.replace(s.pos) else { continue };
                let delta = [s.pos[0] - last[0], s.pos[1] - last[1]];
                let mut dab = IRect::EMPTY;
                dab.add_circle(s.pos[0], s.pos[1], s.radius);
                let mut dab = dab.intersect(&full);
                if let Some(b) = sel_bounds {
                    dab = dab.intersect(&b);
                }
                if dab.is_empty() || s.flow <= 0.0 {
                    continue;
                }
                // Room around the dab for the pixels it pulls in.
                let reach = delta[0].abs().max(delta[1].abs()).ceil() as i32 + 2;
                let src = IRect::new(dab.x0 - reach, dab.y0 - reach, dab.x1 + reach, dab.y1 + reach).intersect(&full);
                let need = src.w().max(src.h());
                if need > sm.tmp_size {
                    sm.tmp_size = need.next_power_of_two().min(gpu.max_tex);
                    sm.tmp = Tex::layer(&gpu.device, "smudge dab", sm.tmp_size, sm.tmp_size);
                }
                let (cw, ch) = (src.w().min(sm.tmp_size), src.h().min(sm.tmp_size));
                let layer = &self.layers[i];
                gpu::copy_region(&mut enc, &layer.tex.texture, (src.x0 as u32, src.y0 as u32), &sm.tmp.texture, (0, 0), cw, ch);
                let u = gpu::SmudgeUniform {
                    pos: s.pos,
                    delta,
                    radius: s.radius,
                    roundness: s.roundness,
                    angle: s.angle,
                    hardness: s.hardness,
                    strength: (s.flow * sm.strength).clamp(0.0, 1.0),
                    flags: (has_sel as u32) | ((lock as u32) << 1),
                    origin: [src.x0, src.y0],
                };
                let off = gpu.arena.push(&u);
                let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
                let bind = gpu.pair_bind::<gpu::SmudgeUniform>(&sm.tmp.view, sel);
                let mut pass = gpu::load_pass(&mut enc, &layer.tex.view, "smudge");
                pass.set_pipeline(&gpu.smudge_pipeline);
                pass.set_bind_group(0, &bind, &[off]);
                pass.set_scissor_rect(dab.x0 as u32, dab.y0 as u32, dab.w(), dab.h());
                pass.draw(0..3, 0..1);
                drop(pass);
                dirty = dirty.union(&dab);
            }
            gpu.submit(enc);
        }
        if !dirty.is_empty() {
            st.bounds = st.bounds.union(&dirty);
            self.mark_dirty(dirty);
        }
    }

    /// Ends a smudge stroke: the undo step keeps only what the stroke touched.
    fn end_smudge(&mut self, gpu: &mut Gpu, st: ActiveStroke) {
        let Some(sm) = st.smudge else { return };
        let r = st.bounds.intersect(&self.full());
        let Some(i) = self.index_of(st.layer) else { return };
        if r.is_empty() {
            return;
        }
        let tex = Tex::layer(&gpu.device, "undo", r.w(), r.h());
        let mut enc = gpu.encoder("smudge undo");
        gpu::copy_region(&mut enc, &sm.orig.texture, (r.x0 as u32, r.y0 as u32), &tex.texture, (0, 0), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(r);
        self.push_history("Smudge", vec![Op::Pixels { layer: st.layer, x: r.x0 as u32, y: r.y0 as u32, tex }]);
    }

    fn flush_stamps(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder) {
        if self.pending.is_empty() {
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
        {
            let mut pass = gpu::load_pass(enc, &self.mask.view, "stamps");
            pass.set_pipeline(&gpu.stamp_pipeline);
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            pass.set_vertex_buffer(0, self.stamp_buf.slice(..));
            pass.draw(0..6, 0..self.pending.len() as u32);
        }
        self.pending.clear();
        self.mark_dirty(r);
    }

    pub fn cancel_stroke(&mut self) {
        if let Some(st) = self.stroke.take() {
            self.pending.clear();
            self.mark_dirty(st.bounds);
        }
    }

    fn sel_clip(&self, r: IRect) -> IRect {
        match &self.sel {
            Some(s) => r.intersect(&s.bounds),
            None => r,
        }
    }

    /// Bakes the stroke mask into its layer and records the undo step.
    pub fn end_stroke(&mut self, gpu: &mut Gpu, label: &'static str) {
        let mut enc = gpu.encoder("commit stroke");
        self.flush_stamps(gpu, &mut enc);
        let Some(st) = self.stroke.take() else {
            gpu.submit(enc);
            return;
        };
        if st.smudge.is_some() {
            gpu.submit(enc);
            self.end_smudge(gpu, st);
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
        let mut u = self.stroke_uniform(&st, layer, cflag::OUT_LAYER);
        u.origin = [r.x0, r.y0];
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &self.comp[0].view, &layer.tex.view, None);
        // The baked result only needs a target as large as the stroke.
        let tmp = Tex::layer(&gpu.device, "commit", r.w(), r.h());
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "commit");
            pass.set_pipeline(&gpu.comp_pipeline);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let snap = self.snapshot(gpu, &mut enc, i, r);
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(st.bounds);
        self.push_history(label, vec![snap]);
    }

    /// Fills (or erases) the whole selection, or the whole layer without one.
    pub fn apply_full(&mut self, gpu: &mut Gpu, style: StrokeStyle, label: &'static str) {
        let Some(layer) = self.layers.get(self.active) else { return };
        let bounds = self.sel_clip(self.full());
        self.stroke = Some(ActiveStroke { style, layer: layer.id, bounds, mask_full: true, smudge: None });
        self.end_stroke(gpu, label);
    }

    /// Commits a coverage mask (0..1 per pixel, row major over `r`) in the given style.
    pub fn apply_mask(&mut self, gpu: &mut Gpu, r: IRect, coverage: &[f32], style: StrokeStyle, label: &'static str) {
        let Some(layer) = self.layers.get(self.active) else { return };
        let id = layer.id;
        let mut enc = gpu.encoder("mask upload");
        gpu::clear_pass(&mut enc, &self.mask.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let halfs: Vec<u16> = coverage.iter().map(|&v| f32_to_f16(v)).collect();
        gpu.write_rgba(&self.mask.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), bytemuck::cast_slice(&halfs), 2);
        self.pending.clear();
        self.stroke = Some(ActiveStroke { style, layer: id, bounds: r, mask_full: false, smudge: None });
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
        let c = st.style.color;
        CompUniform {
            color: [c[0], c[1], c[2], 1.0],
            layer_opacity: layer.opacity,
            stroke_opacity: st.style.opacity,
            mode: layer.blend,
            flags,
            offset: [0, 0],
            origin: [0, 0],
        }
    }

    /// A layer's pixels as shown: the filter or transform preview stands in for its layer.
    fn shown<'a>(&'a self, l: &'a Layer) -> &'a wgpu::TextureView {
        match (&self.scratch, self.preview == Some(l.id)) {
            (Some(s), true) => &s.view,
            _ => &l.tex.view,
        }
    }

    /// `clip` is the clipping base's pixels; without one the layer itself fills the slot
    /// (the shader only reads it when CLIP is set).
    fn comp_bind(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView, clip: Option<&wgpu::TextureView>) -> wgpu::BindGroup {
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let clip = clip.unwrap_or(layer);
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite"),
            layout: &gpu.comp_tlayout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(below) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(layer) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.mask.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(clip) },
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
        // A clipped layer disappears with its base; a clipped layer with no base shows as normal.
        let visible: Vec<usize> = (0..self.layers.len())
            .filter(|&i| self.layers[i].visible && self.clip_base(i).is_none_or(|b| self.layers[b].visible))
            .collect();
        let n = visible.len();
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
        if n == 0 {
            gpu::clear_pass(enc, &self.comp[0].view, wgpu::Color::TRANSPARENT);
            self.final_idx = 0;
            return true;
        }
        for (k, &li) in visible.iter().enumerate() {
            let target = k % 2;
            let below = 1 - target;
            let layer = &self.layers[li];
            let mut u = match &self.stroke {
                Some(st) if st.layer == layer.id && st.smudge.is_none() => self.stroke_uniform(st, layer, 0),
                _ => CompUniform {
                    color: [0.0; 4],
                    layer_opacity: layer.opacity,
                    stroke_opacity: 0.0,
                    mode: layer.blend,
                    flags: 0,
                    offset: [0, 0],
                    origin: [0, 0],
                },
            };
            if k > 0 {
                u.flags |= cflag::HAS_BELOW;
            }
            if let Some((id, off)) = self.move_offset {
                if id == layer.id {
                    u.offset = off;
                }
            }
            let src = self.shown(layer);
            let base = self.clip_base(li).map(|b| self.shown(&self.layers[b]));
            if base.is_some() {
                u.flags |= cflag::CLIP;
            }
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &self.comp[below].view, src, base);
            let mut pass = gpu::load_pass(enc, &self.comp[target].view, "composite");
            pass.set_pipeline(&gpu.comp_pipeline);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.set_scissor_rect(region.x0 as u32, region.y0 as u32, region.w(), region.h());
            pass.draw(0..3, 0..1);
        }
        self.final_idx = (n - 1) % 2;
        true
    }

    /// Makes sure the composite is complete and current (before export or colour picking).
    pub fn settle(&mut self, gpu: &mut Gpu) {
        let mut enc = gpu.encoder("settle");
        self.render(gpu, &mut enc);
        gpu.submit(enc);
    }

    // ---------- move ----------

    pub fn commit_move(&mut self, gpu: &mut Gpu) {
        let Some((id, off)) = self.move_offset.take() else { return };
        self.full_dirty = true;
        if off == [0, 0] {
            return;
        }
        let Some(i) = self.index_of(id) else { return };
        let full = self.full();
        let mut enc = gpu.encoder("move");
        let snap = self.snapshot(gpu, &mut enc, i, full);
        let layer = &self.layers[i];
        let u = CompUniform {
            color: [0.0; 4],
            layer_opacity: 1.0,
            stroke_opacity: 0.0,
            mode: 0,
            flags: cflag::OUT_LAYER,
            offset: off,
            origin: [0, 0],
        };
        let o = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &self.comp[0].view, &layer.tex.view, None);
        let tmp = Tex::layer(&gpu.device, "move tmp", self.w, self.h);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "move");
            pass.set_pipeline(&gpu.comp_pipeline);
            pass.set_bind_group(0, &gpu.comp_ubind, &[o]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &self.layers[i].tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        drop(tmp);
        self.layers[i].rev += 1;
        self.push_history("Move layer", vec![snap]);
    }

    // ---------- filters ----------

    fn filter_pass(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, u: FilterUniform, src: &wgpu::TextureView, orig: &wgpu::TextureView, dst: &wgpu::TextureView) {
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &gpu.filter_layout,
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
            ],
        });
        let mut pass = gpu::load_pass(enc, dst, "filter");
        pass.set_pipeline(&gpu.filter_pipeline);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    /// Renders the filtered active layer into scratch and shows it in place of the layer.
    pub fn preview_filter(&mut self, gpu: &mut Gpu, f: Filter) {
        let Some(layer) = self.layers.get(self.active) else { return };
        let id = layer.id;
        let has_sel = if self.sel.is_some() { 1 } else { 0 };
        let mut enc = gpu.encoder("filter");
        let base = FilterUniform { params: [0.0; 4], mode: 0, flags: has_sel, radius: 0, dir: 0 };
        if matches!(f, Filter::Blur { .. }) && self.tmp.is_none() {
            self.tmp = Some(Tex::layer(&gpu.device, "blur tmp", self.w, self.h));
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "filter preview", self.w, self.h));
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
                    Filter::Blur { .. } => unreachable!(),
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
        if self.preview.take().is_some() {
            self.tmp = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }

    pub fn apply_filter(&mut self, gpu: &mut Gpu, f: Filter, label: &'static str) {
        self.preview_filter(gpu, f);
        self.apply_preview(gpu, label);
    }

    // ---------- gradient ----------

    /// Shows a gradient over the active layer (redrawn once per frame while dragging).
    pub fn set_gradient(&mut self, gpu: &Gpu, g: Gradient) {
        let Some(layer) = self.layers.get(self.active) else { return };
        if self.xform.is_some() || self.stroke.is_some() {
            return;
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "gradient preview", self.w, self.h));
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
        pass.set_pipeline(&gpu.gradient_pipeline);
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

    /// Straight RGBA of the selection (or everything painted) on the active layer or the
    /// whole picture, with where it came from. None when there is nothing to copy.
    pub fn copy_pixels(&mut self, gpu: &mut Gpu, merged: bool) -> Option<(IRect, Vec<u8>)> {
        let full = self.full();
        let px = if merged {
            self.read_composite(gpu)
        } else {
            self.read_layer(gpu, self.active)
        };
        let r = match &self.sel {
            Some(s) => s.bounds.intersect(&full),
            None => alpha_bounds(&px, self.w),
        };
        if r.is_empty() {
            return None;
        }
        let (w, rw) = (self.w as usize, r.w() as usize);
        let mut out = Vec::with_capacity(rw * r.h() as usize * 4);
        for y in r.y0 as usize..r.y1 as usize {
            let row = &px[(y * w + r.x0 as usize) * 4..(y * w + r.x1 as usize) * 4];
            match &self.sel {
                Some(s) => {
                    let m = &s.mask[y * w + r.x0 as usize..y * w + r.x1 as usize];
                    for (p, &m) in row.chunks_exact(4).zip(m) {
                        out.extend(p.iter().map(|&v| ((v as u32 * m as u32 + 127) / 255) as u8));
                    }
                }
                None => out.extend_from_slice(row),
            }
        }
        drop(px);
        crate::io::unpremultiply(&mut out);
        Some((r, out))
    }

    /// A new layer above the active one holding premultiplied pixels with their top left
    /// corner at `at` (cut off at the canvas edges).
    pub fn paste_layer(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, rgba_premul: &[u8], at: [i32; 2]) {
        let pos = (self.active + 1).min(self.layers.len());
        let i = self.add_layer_raw(gpu, name, None, pos);
        let dst = IRect::new(at[0], at[1], at[0] + w as i32, at[1] + h as i32).intersect(&self.full());
        if !dst.is_empty() {
            let (sx, sy) = ((dst.x0 - at[0]) as usize, (dst.y0 - at[1]) as usize);
            let mut buf = Vec::with_capacity((dst.w() * dst.h() * 4) as usize);
            for row in 0..dst.h() as usize {
                let s = ((sy + row) * w as usize + sx) * 4;
                buf.extend_from_slice(&rgba_premul[s..s + dst.w() as usize * 4]);
            }
            gpu.write_rgba(&self.layers[i].tex.texture, dst.x0 as u32, dst.y0 as u32, dst.w(), dst.h(), &buf, 4);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Paste", vec![Op::Remove { id }]);
    }

    // ---------- free transform ----------

    /// Lifts the selection (or everything on the active layer) into a floating transform.
    /// Returns false when there is nothing to transform.
    pub fn begin_transform(&mut self, gpu: &mut Gpu) -> bool {
        if self.xform.is_some() || self.stroke.is_some() || self.preview.is_some() {
            return false;
        }
        let Some(layer) = self.layers.get(self.active) else { return false };
        if !layer.visible {
            return false;
        }
        let id = layer.id;
        let full = self.full();
        let rect = match &self.sel {
            Some(s) => s.bounds.intersect(&full),
            None => alpha_bounds(&gpu.read_rgba(&layer.tex.texture, 0, 0, self.w, self.h), self.w),
        };
        if rect.is_empty() {
            return false;
        }
        let (rw, rh) = (rect.w(), rect.h());
        let mut px = gpu.read_rgba(&layer.tex.texture, rect.x0 as u32, rect.y0 as u32, rw, rh);
        let src = Tex::layer(&gpu.device, "transform source", rw, rh);
        let mut base = None;
        if let Some(s) = &self.sel {
            // Split the pixels by the selection: the selected part floats, the rest stays.
            let mut rest = px.clone();
            for y in 0..rh as usize {
                let mrow = (rect.y0 as usize + y) * self.w as usize + rect.x0 as usize;
                for x in 0..rw as usize {
                    let m = s.mask[mrow + x] as u32;
                    let k = (y * rw as usize + x) * 4;
                    for c in 0..4 {
                        let v = px[k + c] as u32;
                        px[k + c] = ((v * m + 127) / 255) as u8;
                        rest[k + c] = (v - (v * m + 127) / 255) as u8;
                    }
                }
            }
            let b = Tex::layer(&gpu.device, "transform base", self.w, self.h);
            let mut enc = gpu.encoder("transform base");
            gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &b.texture, (0, 0), self.w, self.h);
            gpu.queue.submit(std::iter::once(enc.finish()));
            gpu.write_rgba(&b.texture, rect.x0 as u32, rect.y0 as u32, rw, rh, &rest, 4);
            base = Some(b);
        }
        gpu.write_rgba(&src.texture, 0, 0, rw, rh, &px, 4);
        drop(px);
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "transform preview", self.w, self.h));
        }
        let center = [(rect.x0 + rect.x1) as f32 * 0.5, (rect.y0 + rect.y1) as f32 * 0.5];
        self.xform = Some(Xform { layer: id, src, base, rect, center, sx: 1.0, sy: 1.0, rot: 0.0 });
        self.preview = Some(id);
        self.update_transform();
        true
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
        let u = gpu::XformUniform {
            inv: [c / sx, -s / sy, s / sx, c / sy],
            center: x.center,
            size: x.size(),
            has_base: x.base.is_some() as u32,
            pad: [0; 3],
        };
        let off = gpu.arena.push(&u);
        let base = x.base.as_ref().map(|b| &b.view).unwrap_or(&x.src.view);
        let bind = gpu.pair_bind::<gpu::XformUniform>(&x.src.view, base);
        let mut pass = gpu::load_pass(enc, &scratch.view, "transform");
        pass.set_pipeline(&gpu.xform_pipeline);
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
        // The old selection no longer matches the moved pixels.
        self.sel = None;
        self.push_history("Transform", vec![snap]);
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
        if b.is_empty() {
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
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            ),
        };
        gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &mask, 1);
        self.sel = Some(Selection { tex, mask, bounds: b, outlines });
    }

    pub fn clear_selection(&mut self) {
        self.sel = None;
    }

    // ---------- readback ----------

    pub fn read_layer(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        gpu.read_rgba(&self.layers[i].tex.texture, 0, 0, self.w, self.h)
    }

    pub fn read_composite(&mut self, gpu: &mut Gpu) -> Vec<u8> {
        self.settle(gpu);
        gpu.read_rgba(&self.comp[self.final_idx].texture, 0, 0, self.w, self.h)
    }

    /// Straight (not premultiplied) colour under a document pixel.
    pub fn pick(&mut self, gpu: &mut Gpu, x: i32, y: i32, merged: bool) -> Option<[f32; 4]> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return None;
        }
        let px = if merged {
            self.settle(gpu);
            gpu.read_rgba(&self.comp[self.final_idx].texture, x as u32, y as u32, 1, 1)
        } else {
            let l = self.layers.get(self.active)?;
            gpu.read_rgba(&l.tex.texture, x as u32, y as u32, 1, 1)
        };
        let a = px[3] as f32 / 255.0;
        if a <= 0.0 {
            return Some([0.0, 0.0, 0.0, 0.0]);
        }
        Some([
            (px[0] as f32 / 255.0 / a).min(1.0),
            (px[1] as f32 / 255.0 / a).min(1.0),
            (px[2] as f32 / 255.0 / a).min(1.0),
            a,
        ])
    }

    /// Replaces a layer's pixels without history (used when loading files).
    pub fn upload_layer(&mut self, gpu: &Gpu, i: usize, rgba_premul: &[u8]) {
        gpu.write_rgba(&self.layers[i].tex.texture, 0, 0, self.w, self.h, rgba_premul, 4);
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
