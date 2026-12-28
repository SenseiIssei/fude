//! Moving and transforming the pixels of a layer.

use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use crate::raster;
use super::{Canvas, Op, Xform};

impl Canvas {
    pub fn commit_move(&mut self, gpu: &mut Gpu) {
        let Some((id, off)) = self.move_offset.take() else { return };
        self.full_dirty = true;
        if off == [0, 0] {
            return;
        }
        let Some(top) = self.index_of(id) else { return };
        // A group moves every layer in it, and what is picked or linked goes along.
        let targets = self.movers_of(id);
        if targets.is_empty() {
            return;
        }
        let label = match self.layers[top].group {
            true if !self.several() => "Move group",
            false if targets.len() == 1 => "Move layer",
            _ => "Move layers",
        };
        self.move_layers(gpu, targets, off, label);
    }

    /// Moves the pixels and masks of `targets`, as one step.
    pub(super) fn move_layers(&mut self, gpu: &mut Gpu, targets: Vec<usize>, off: [i32; 2], label: &'static str) {
        for &i in &targets {
            self.ensure_full(gpu, i);
        }
        let full = self.full();
        let ids: Vec<u64> = targets.iter().map(|&i| self.layers[i].id).collect();
        let mut tmp = None;
        let mut snaps = Vec::with_capacity(targets.len());
        for i in targets {
            let mut enc = gpu.encoder("move");
            if let Some(m) = &self.layers[i].mask {
                let new = self.moved_mask(gpu, &mut enc, m, off);
                let l = &mut self.layers[i];
                snaps.push(Op::Mask { id: l.id, tex: l.mask.replace(new) });
                l.rev += 1;
            }
            if !self.layers[i].pixels() {
                gpu.submit(enc);
                continue;
            }
            let tmp: &Tex = tmp.get_or_insert_with(|| Tex::layer(&gpu.device, "move tmp", self.w, self.h, self.depth));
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
        snaps.extend(self.map_sources(gpu, self.full(), |id| ids.contains(&id), &|p| [p[0] + off[0] as f32, p[1] + off[1] as f32], None));
        self.full_dirty = true;
        self.push_history(label, snaps);
    }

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
        let (src, base) = if self.sel.is_some() {
            let [src, base] = self.lift(gpu, self.active, rect);
            (src, Some(base))
        } else {
            let src = Tex::layer(&gpu.device, "transform source", rect.w(), rect.h(), self.depth);
            let mut enc = gpu.encoder("transform source");
            gpu::copy_region(&mut enc, &layer.tex.texture, (rect.x0 as u32, rect.y0 as u32), &src.texture, (0, 0), rect.w(), rect.h());
            gpu.queue.submit(std::iter::once(enc.finish()));
            (src, None)
        };
        // Only the part of the selection inside the lifted box, so it can follow along.
        let sel_mask = self.sel.as_ref().map(|s| s.part(rect, self.w));
        let x = Xform { base, ..Xform::over(id, src, rect, sel_mask) };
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

    pub(super) fn draw_transform(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.xform_due = false;
        if self.xform.as_ref().is_some_and(|x| x.bend.is_some()) {
            return self.draw_bend(gpu, enc);
        }
        if let Some(x) = self.xform.take_if(|x| x.several()) {
            self.draw_parts(gpu, enc, &x);
            self.xform = Some(x);
            return;
        }
        let (Some(x), Some(scratch)) = (&self.xform, &self.scratch) else { return };
        let mut u = x.uniform();
        u.has_base = x.base.is_some() as u32;
        // Files and shapes are drawn again from what they are made of, always the same way.
        if !x.sourced {
            (u.way, u.open) = (self.sampling as u32, (self.depth == crate::depth::Depth::F32) as u32);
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
        let Some(mut x) = self.xform.take() else { return };
        self.preview = None;
        self.full_dirty = true;
        if let Some(b) = &mut x.bend {
            b.solve();
        }
        if !x.identity() {
            self.last_xform = Some(super::Last::of(&x));
        }
        if x.layer == super::SEL_XFORM {
            return self.apply_sel_transform(gpu, x);
        }
        if x.several() {
            return self.apply_parts(gpu, x);
        }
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
        ops.extend(self.selection_follows(gpu, &x));
        self.push_history("Transform", ops);
    }

    /// The selection follows the pixels: every document pixel the transform covers looks up
    /// where it came from in the lifted part of the old selection.
    pub(super) fn selection_follows(&mut self, gpu: &Gpu, x: &Xform) -> Option<Op> {
        let Some(m) = &x.sel_mask else {
            let op = self.sel_op(None);
            self.sel = None;
            return op;
        };
        let (w, h) = (self.w, self.h);
        let (rw, rh) = (x.rect.w() as i32, x.rect.h() as i32);
        if let Some(b) = &x.bend {
            let mask = b.mask(m, rw, rh, w, h);
            let outlines = raster::mask_outline(&mask, w, h).unwrap_or_default();
            let op = self.sel_op(Some(&mask));
            self.set_selection(gpu, mask, outlines);
            return op;
        }
        let mut mask = vec![0u8; (w * h) as usize];
        let hinv = x.hinv();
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
        let op = self.sel_op(Some(&mask));
        self.set_selection(gpu, mask, outlines);
        op
    }

    pub fn cancel_transform(&mut self) {
        self.xform_due = false;
        if self.xform.take().is_some() {
            self.preview = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }
}
