//! Layer masks.

use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};
use super::{Canvas, Op};

impl Canvas {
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

    pub fn delete_mask(&mut self, gpu: &Gpu) -> bool {
        let Some(i) = self.mask_index() else { return false };
        if self.layers[i].mask.is_none() {
            return false;
        }
        let id = self.layers[i].id;
        // The mask's own drawings go with it.
        let mut ops = Vec::new();
        if self.layers[i].track.as_ref().is_some_and(|t| t.mask.is_some()) {
            self.anim_stash(gpu);
            ops.push(Op::Anim(self.anim_state(|l| l.id == id)));
            if let Some(t) = &mut self.layers[i].track {
                t.mask = None;
            }
        }
        let Some(old) = self.layers[i].mask.take() else { return false };
        ops.push(Op::Mask { id, tex: Some(old) });
        self.edit_mask = false;
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history("Delete layer mask", ops);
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
        // One mask fits every drawing, several do not.
        if self.layers[i].track.as_ref().is_some_and(|t| t.mask.is_some()) {
            return false;
        }
        let d = self.depth;
        let apply = |mut px: Vec<u8>| {
            for (p, &v) in px.chunks_exact_mut(d.bytes()).zip(&m) {
                if d == Depth::U8 {
                    p.iter_mut().for_each(|c| *c = ((*c as u32 * v as u32 + 127) / 255) as u8);
                } else {
                    d.put(p, d.get(p).map(|c| c * v as f32 / 255.0));
                }
            }
            px
        };
        let frames = self.anim_map(gpu, Some(self.layers[i].id), self.w, &mut |_, px| apply(px));
        let px = apply(self.read_raw(gpu, i));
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
        // An adjustment layer or a group has nothing else to paint on.
        self.mask_index().is_some_and(|i| self.layers[i].mask.is_some() && (self.edit_mask || self.layers[i].computed() || self.layers[i].group))
    }
}
