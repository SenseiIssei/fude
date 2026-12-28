//! Moving and transforming the pixels of a layer.

use crate::depth::Depth;
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use crate::raster;
use super::{Canvas, Xform, XMode};

impl Canvas {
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
            pivot: [0.0; 2],
            bend: None,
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

    pub(super) fn draw_transform(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.xform_due = false;
        if self.xform.as_ref().is_some_and(|x| x.bend.is_some()) {
            return self.draw_bend(gpu, enc);
        }
        let (Some(x), Some(scratch)) = (&self.xform, &self.scratch) else { return };
        let (s, c) = x.rot.sin_cos();
        let (sx, sy) = (if x.sx.abs() < 1e-4 { 1e-4 } else { x.sx }, if x.sy.abs() < 1e-4 { 1e-4 } else { x.sy });
        let mut u = gpu::XformUniform::affine([c / sx, -s / sy, s / sx, c / sy], x.center, x.size(), x.base.is_some());
        // Files and shapes are drawn again from what they are made of, always the same way.
        if !x.sourced {
            (u.way, u.open) = (self.sampling as u32, (self.depth == Depth::F32) as u32);
        }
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
            Some(m) if x.bend.is_some() => {
                let mask = x.bend.as_ref().map(|b| b.mask(m, x.rect.w() as i32, x.rect.h() as i32, self.w, self.h)).unwrap_or_default();
                let outlines = raster::mask_outline(&mask, self.w, self.h).unwrap_or_default();
                ops.extend(self.sel_op(Some(&mask)));
                self.set_selection(gpu, mask, outlines);
            }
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
}
