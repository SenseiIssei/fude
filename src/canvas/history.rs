//! Undo and redo.

use crate::gpu::{self, Gpu, Tex};
use super::{Canvas, HistoryEntry, IRect, Layer, Op};

pub(super) const UNDO_BUDGET: u64 = 320 * 1024 * 1024;
const UNDO_STEPS: usize = 100;

impl Canvas {
    pub fn push_history(&mut self, label: &'static str, mut ops: Vec<Op>) {
        if let Some(b) = &mut self.batch {
            b.append(&mut ops);
            return;
        }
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
        let bytes = |e: &HistoryEntry| e.ops.iter().map(|o| o.bytes()).sum::<u64>();
        // Counted again after dropping steps: what they shared with the rest now counts there.
        loop {
            let mut total: u64 = self.undo.iter().map(bytes).sum();
            let full = self.undo.len();
            while self.undo.len() > 1 && (total > self.undo_budget || self.undo.len() > UNDO_STEPS) {
                total = total.saturating_sub(bytes(&self.undo.remove(0)));
            }
            if self.undo.len() == full {
                break;
            }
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
            Op::Aids(m) => Some(self.follow_aids(m)),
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
                // The active layer stays the same one when something below it goes.
                if i < self.active {
                    self.active -= 1;
                }
                if self.active >= self.layers.len() {
                    self.active = self.layers.len().saturating_sub(1);
                }
                self.full_dirty = true;
                Some(Op::Insert { index: i, layer: Box::new(layer) })
            }
            Op::Comps(l) => Some(self.swap_comps(l)),
            Op::Anim(s) => Some(Op::Anim(self.anim_swap(gpu, s))),
            Op::Saved(l) => Some(Op::Saved(std::mem::replace(&mut self.saved, l))),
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
                (l.name, l.opacity, l.blend, l.visible, l.lock_alpha, l.clip, l.parent, l.mask_on, l.tags) = props;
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
}
