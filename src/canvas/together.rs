//! Moving and transforming more than one layer's pixels at once: several layers, groups,
//! and layer masks, which follow what they belong to.

use crate::depth::Depth;
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex, XformUniform};
use crate::source::Source;
use super::{Canvas, IRect, lock, Op, Xform, XMode};

/// One layer, or one layer mask, on its way through a transform.
pub(crate) struct Part {
    pub(super) id: u64,
    /// The layer's mask instead of its pixels.
    pub(super) mask: bool,
    /// What the transform takes the pixels from when it is not the layer itself: the
    /// selected part, and what stays behind.
    pub(super) lifted: Option<[Tex; 2]>,
    /// The result, document sized. It becomes the layer's texture in the end.
    pub(super) out: Tex,
}

impl Xform {
    /// The transformed look of a layer (or its mask) among several.
    pub(crate) fn part(&self, id: u64, mask: bool) -> Option<&Tex> {
        self.parts.iter().find(|p| p.id == id && p.mask == mask).map(|p| &p.out)
    }

    /// More than one layer is transformed, or masks go along.
    pub fn several(&self) -> bool {
        self.layer == 0
    }
}

impl Canvas {
    /// Whether layer `i`, or a group around it, is locked in the way of `bit`.
    pub fn locked(&self, i: usize, bit: u8) -> bool {
        let mut j = i;
        for _ in 0..64 {
            let l = &self.layers[j];
            if l.tags.lock & (bit | lock::ALL) != 0 {
                return true;
            }
            match self.index_of(l.parent) {
                Some(p) if l.parent != 0 => j = p,
                _ => return false,
            }
        }
        false
    }

    /// The layers with something to move when the active one is moved: everything picked,
    /// linked and grouped with it, without what is locked in its place.
    pub(crate) fn movers(&self) -> Vec<usize> {
        self.layers.get(self.active).map_or(Vec::new(), |l| self.movers_of(l.id))
    }

    /// The same for the layer or group `id`.
    pub(crate) fn movers_of(&self, id: u64) -> Vec<usize> {
        (0..self.layers.len())
            .filter(|&i| {
                let l = &self.layers[i];
                (l.pixels() || l.mask.is_some()) && self.goes_along(i, id) && !self.locked(i, lock::POSITION)
            })
            .collect()
    }

    /// Whether the move tool has something to move.
    pub fn moves(&self) -> bool {
        !self.movers().is_empty()
    }

    /// Writes `mask` moved by `off` into a new mask. What comes in at an edge continues it.
    pub(super) fn moved_mask(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, mask: &Tex, off: [i32; 2]) -> Tex {
        let out = Tex::mask(&gpu.device, "layer mask", mask.w, mask.h);
        let u = CompUniform {
            color: [0.0; 4],
            layer_opacity: 1.0,
            stroke_opacity: 0.0,
            mode: 0,
            flags: cflag::OUT_LAYER | cflag::STROKE_MASK | cflag::LMASK,
            offset: off,
            origin: [0, 0],
            clip_off: [0, 0],
            pad: [0, 0],
        };
        let o = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &gpu.white.view, &gpu.white.view, None, Some(&mask.view));
        {
            let mut pass = gpu::load_pass(enc, &out.view, "move mask");
            pass.set_pipeline(&gpu.comp_pipeline_r8);
            pass.set_bind_group(0, &gpu.comp_ubind, &[o]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        out
    }

    /// Where layer `i` has paint, in the document.
    pub(crate) fn paint_bounds(&self, gpu: &Gpu, i: usize) -> IRect {
        let l = &self.layers[i];
        if !l.pixels() {
            return IRect::EMPTY;
        }
        let b = self.depth.bounds(&gpu.read_raw(&l.tex.texture, 0, 0, l.tex.w, l.tex.h), l.tex.w);
        if b.is_empty() { b } else { IRect::new(b.x0 + l.origin[0], b.y0 + l.origin[1], b.x1 + l.origin[0], b.y1 + l.origin[1]) }
    }

    /// Whether a transform of the active layer has to take more along than its pixels.
    pub fn transforms_several(&self) -> bool {
        let m = self.movers();
        self.active_is_group() || m.len() > 1 || m.first().is_some_and(|&i| self.layers[i].mask.is_some() && self.sel.is_none())
    }

    /// Lifts everything `movers` names into one floating transform; with a selection only
    /// what is selected on layers with pixels of their own. Returns false when there is
    /// nothing to transform.
    pub fn begin_transform_all(&mut self, gpu: &mut Gpu) -> bool {
        if self.xform.is_some() || self.stroke.is_some() || self.preview.is_some() {
            return false;
        }
        let set: Vec<usize> = self.movers().into_iter().filter(|&i| self.shows(i)).collect();
        let full = self.full();
        let mut rect = IRect::EMPTY;
        let mut parts = Vec::new();
        let new_out = |c: &Self, gpu: &Gpu, mask: bool| if mask { Tex::mask(&gpu.device, "transformed mask", c.w, c.h) } else { Tex::layer(&gpu.device, "transformed", c.w, c.h, c.depth) };
        if let Some(r) = self.sel.as_ref().map(|s| s.bounds.intersect(&full)) {
            for i in set {
                if self.layers[i].pixels() && self.layers[i].source.is_none() && !r.is_empty() && !self.locked(i, lock::PIXELS) {
                    self.ensure_full(gpu, i);
                    let lifted = self.lift(gpu, i, r);
                    parts.push(Part { id: self.layers[i].id, mask: false, lifted: Some(lifted), out: new_out(self, gpu, false) });
                }
            }
            rect = r;
        } else {
            let mut masks = IRect::EMPTY;
            for i in set {
                let l = &self.layers[i];
                let b = self.paint_bounds(gpu, i);
                if !b.is_empty() {
                    parts.push(Part { id: l.id, mask: false, lifted: None, out: new_out(self, gpu, false) });
                    rect = rect.union(&b);
                }
                if l.mask.is_some() {
                    parts.push(Part { id: l.id, mask: true, lifted: None, out: new_out(self, gpu, true) });
                    masks = masks.union(&self.fill_bounds(gpu, i));
                }
            }
            if rect.is_empty() {
                rect = masks;
            }
        }
        if parts.is_empty() || rect.is_empty() {
            return false;
        }
        let sel_mask = self.sel.as_ref().map(|s| s.part(rect, self.w));
        let src = Tex::layer(&gpu.device, "no source", 1, 1, self.depth);
        self.xform = Some(Xform { parts, ..Xform::over(0, src, rect, sel_mask) });
        self.update_transform();
        true
    }

    /// Splits layer `i` by the selection inside `r`: the part that floats, as large as
    /// `r`, and the layer without it.
    pub(super) fn lift(&self, gpu: &mut Gpu, i: usize, r: IRect) -> [Tex; 2] {
        let layer = &self.layers[i];
        let (rw, rh) = (r.w(), r.h());
        let mut px = gpu.read_raw(&layer.tex.texture, r.x0 as u32, r.y0 as u32, rw, rh);
        let (d, n) = (self.depth, self.depth.bytes());
        let mut rest = px.clone();
        if let Some(s) = &self.sel {
            for y in 0..rh as usize {
                let mrow = (r.y0 as usize + y) * self.w as usize + r.x0 as usize;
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
        }
        let src = Tex::layer(&gpu.device, "transform source", rw, rh, d);
        gpu.write_raw(&src.texture, 0, 0, rw, rh, &px);
        let base = Tex::layer(&gpu.device, "transform base", self.w, self.h, d);
        let mut enc = gpu.encoder("transform base");
        gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &base.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        gpu.write_raw(&base.texture, r.x0 as u32, r.y0 as u32, rw, rh, &rest);
        [src, base]
    }

    /// Draws every part of a transform of several layers.
    pub(super) fn draw_parts(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, x: &Xform) {
        for p in &x.parts {
            let Some(l) = self.index_of(p.id).map(|i| &self.layers[i]) else { continue };
            let mut u = x.uniform();
            if l.source.is_none() {
                (u.way, u.open) = (self.sampling as u32, (self.depth == Depth::F32) as u32);
            }
            // The layer's own texture starts somewhere else than the box.
            let at = |o: [i32; 2]| [x.rect.x0 - o[0], x.rect.y0 - o[1]];
            let (src, base) = match (&p.lifted, p.mask) {
                (Some([src, base]), _) => {
                    u.has_base = 1;
                    (&src.view, &base.view)
                }
                (None, true) => {
                    let Some(m) = &l.mask else { continue };
                    u.has_base = 2;
                    u.shift = at([0, 0]);
                    (&m.view, &m.view)
                }
                _ => {
                    u.shift = at(l.origin);
                    (&l.tex.view, &l.tex.view)
                }
            };
            let off = gpu.arena.push(&u);
            let bind = gpu.pair_bind::<XformUniform>(src, base);
            let mut pass = gpu::load_pass(enc, &p.out.view, "transform");
            pass.set_pipeline(if p.mask { gpu.xform_mask() } else { &gpu.pipes(self.depth).xform });
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
    }

    /// Something in the transform keeps its straight lines: letters and focus lines only move,
    /// turn and scale.
    pub fn transform_stiff(&self) -> bool {
        let stiff = |l: &super::Layer| matches!(l.source.as_deref(), Some(Source::Text(_) | Source::Rays(_)));
        match &self.xform {
            Some(x) if !x.parts.is_empty() => x.parts.iter().filter_map(|p| self.index_of(p.id)).any(|i| stiff(&self.layers[i])),
            Some(x) => self.index_of(x.layer).is_some_and(|i| stiff(&self.layers[i])),
            None => false,
        }
    }

    /// Ends a transform of several layers as one history step.
    pub(super) fn apply_parts(&mut self, gpu: &mut Gpu, mut x: Xform) {
        if x.identity() {
            return;
        }
        let mut ops = Vec::new();
        for p in std::mem::take(&mut x.parts) {
            let Some(i) = self.index_of(p.id) else { continue };
            if p.mask {
                let old = self.layers[i].mask.replace(p.out);
                self.layers[i].rev += 1;
                ops.push(Op::Mask { id: p.id, tex: old });
                continue;
            }
            let (source, tex) = match self.layers[i].source.as_deref() {
                // A shape is drawn anew from its points, a file is read again.
                Some(Source::Vector(v)) => {
                    let v = x.vector(v);
                    let t = self.draw_vector(gpu, &v, self.full());
                    (Some(Box::new(Source::Vector(v))), t)
                }
                // Letters and focus lines too; they only move, turn and scale.
                Some(s @ (Source::Text(_) | Source::Rays(_))) => {
                    let s = x.placed_source(s);
                    let t = self.draw_source(gpu, &s, self.full());
                    (Some(Box::new(s)), t)
                }
                Some(Source::File(f)) => {
                    let mut f = f.clone();
                    f.pts = x.placed(&f.pts);
                    f.stale = true;
                    (Some(Box::new(Source::File(f))), (p.out, [0, 0]))
                }
                None => (None, (p.out, [0, 0])),
            };
            ops.extend(self.swap_source(gpu, p.id, source, Some(tex)));
        }
        // The other half of a comic panel follows when only one of them was picked.
        for (id, old) in ops.iter().filter_map(|o| if let Op::Source { id, source, .. } = o { Some((*id, source.clone())) } else { None }).collect::<Vec<_>>() {
            let Some(i) = self.index_of(id) else { continue };
            ops.extend(self.follow_panel(gpu, i, old.as_deref()));
        }
        ops.extend(self.selection_follows(gpu, &x));
        self.full_dirty = true;
        self.push_history("Transform", ops);
    }
}

impl Xform {
    /// A text or focus lines after the transform.
    pub(crate) fn placed_source(&self, s: &Source) -> Source {
        let mut s = s.clone();
        s.map(&|p| self.forward(p), self.growth());
        if let Source::Text(t) = &mut s {
            t.settle();
        }
        s
    }

    /// Where the corner or warp points of a placed picture go. A warp bends straight edges,
    /// so four corners become a grid of their own.
    fn placed(&self, pts: &[[f32; 2]]) -> Vec<[f32; 2]> {
        if pts.len() == 4 && self.mode == XMode::Warp {
            let h = super::homography([pts[0], pts[1], pts[2], pts[3]]);
            return (0..16).map(|k| self.forward(super::apply3(&h, [(k % 4) as f32 / 3.0, (k / 4) as f32 / 3.0]))).collect();
        }
        pts.iter().map(|&p| self.forward(p)).collect()
    }
}
