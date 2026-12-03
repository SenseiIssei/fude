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
    /// Bumped on every pixel change; thumbnails compare against it.
    pub rev: u64,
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
    Props { id: u64, name: String, opacity: f32, blend: u32, visible: bool, lock_alpha: bool },
    Order { ids: Vec<u64> },
}

impl Op {
    fn bytes(&self) -> u64 {
        match self {
            Op::Pixels { tex, .. } => tex.bytes(),
            Op::Insert { layer, .. } => layer.tex.bytes(),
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
    pub undo: Vec<HistoryEntry>,
    pub redo: Vec<HistoryEntry>,
    pub modified: bool,
    pub revision: u64,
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
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, rev: 1 }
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
            Op::Props { id, name, opacity, blend, visible, lock_alpha } => {
                let i = self.index_of(id)?;
                let l = &mut self.layers[i];
                let inv = Op::Props {
                    id,
                    name: std::mem::replace(&mut l.name, name),
                    opacity: std::mem::replace(&mut l.opacity, opacity),
                    blend: std::mem::replace(&mut l.blend, blend),
                    visible: std::mem::replace(&mut l.visible, visible),
                    lock_alpha: std::mem::replace(&mut l.lock_alpha, lock_alpha),
                };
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
        }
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
        let (opacity, blend, lock) = (src.opacity, src.blend, src.lock_alpha);
        let mut layer = self.create_layer(gpu, &name, None);
        let mut enc = gpu.encoder("duplicate");
        gpu::copy_region(&mut enc, &self.layers[self.active].tex.texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        layer.opacity = opacity;
        layer.blend = blend;
        layer.lock_alpha = lock;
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
    pub fn record_props(&mut self, id: u64, before: (String, f32, u32, bool, bool)) {
        let (name, opacity, blend, visible, lock_alpha) = before;
        self.push_history("Layer properties", vec![Op::Props { id, name, opacity, blend, visible, lock_alpha }]);
        self.full_dirty = true;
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
        let off = gpu.arena.push(&CompUniform {
            color: [0.0; 4],
            layer_opacity: if up.visible { up.opacity } else { 0.0 },
            stroke_opacity: 0.0,
            mode: up.blend,
            flags: cflag::HAS_BELOW,
            offset: [0, 0],
            origin: [0, 0],
        });
        let bind = self.comp_bind(gpu, &lo.tex.view, &up.tex.view);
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
        self.stroke = Some(ActiveStroke { style, layer: id, bounds: IRect::EMPTY, mask_full: false });
        true
    }

    pub fn add_stamps(&mut self, stamps: &[StampInstance]) {
        let Some(st) = self.stroke.as_mut() else { return };
        for s in stamps {
            st.bounds.add_circle(s.pos[0], s.pos[1], s.radius);
        }
        self.pending.extend_from_slice(stamps);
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
        let bind = self.comp_bind(gpu, &self.comp[0].view, &layer.tex.view);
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
        self.stroke = Some(ActiveStroke { style, layer: layer.id, bounds, mask_full: true });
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
        self.stroke = Some(ActiveStroke { style, layer: id, bounds: r, mask_full: false });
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

    fn comp_bind(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView) -> wgpu::BindGroup {
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite"),
            layout: &gpu.comp_tlayout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(below) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(layer) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.mask.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
            ],
        })
    }

    /// Draws pending stamps and recomposites what changed. Returns true if anything ran.
    pub fn render(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) -> bool {
        self.flush_stamps(gpu, enc);
        let visible: Vec<usize> = (0..self.layers.len()).filter(|&i| self.layers[i].visible).collect();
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
                Some(st) if st.layer == layer.id => self.stroke_uniform(st, layer, 0),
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
            let src = match (&self.scratch, self.preview == Some(layer.id)) {
                (Some(s), true) => &s.view,
                _ => &layer.tex.view,
            };
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &self.comp[below].view, src);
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
        let bind = self.comp_bind(gpu, &self.comp[0].view, &layer.tex.view);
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
