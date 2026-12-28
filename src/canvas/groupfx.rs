//! Groups with a layer style or a mask. A group with a style keeps the picture of what is
//! in it as its own texture, so the effects see it like a layer's pixels and the compositor
//! draws it like one. A mask alone needs only the buffer the group is put together in.
//! Groups with neither cost nothing.

use std::hash::{Hash, Hasher};

use crate::gpu::{self, Gpu, Tex};
use crate::stylegpu::{Key, Styled};
use super::{Canvas, IRect, lock, node_depth, Op};

impl Canvas {
    /// The group has effects that show.
    pub(crate) fn styled_group(&self, i: usize) -> bool {
        self.layers[i].group && self.layers[i].style.as_ref().is_some_and(|s| s.set.live())
    }

    /// A group that cannot be drawn straight in because of its mask.
    pub(super) fn masked_group(&self, i: usize) -> bool {
        let l = &self.layers[i];
        l.live_mask().is_some() || self.stroke.as_ref().is_some_and(|s| s.layer == l.id && s.on_mask)
    }

    /// What the picture of layer `i` depends on besides its settings: for a group everything
    /// in it.
    pub(crate) fn look_rev(&self, i: usize) -> u64 {
        if !self.layers[i].group {
            return self.layers[i].rev;
        }
        let mut h = std::hash::DefaultHasher::new();
        for l in &self.layers[self.block_start(i)..i] {
            (l.id, l.rev, l.blend, l.opacity.to_bits(), l.visible, l.clip, l.parent, l.mask_on).hash(&mut h);
            l.adjust.as_ref().map(|a| a.encode()).hash(&mut h);
            l.style.as_ref().map(|s| s.set.encode()).hash(&mut h);
            // Keyframes show it somewhere else on every frame.
            (self.posed.area(l.id).map(|m| m.1), self.posed.opacity(l.id).to_bits()).hash(&mut h);
        }
        (self.layers[i].rev, h.finish()).hash(&mut h);
        h.finish()
    }

    /// A stroke, a preview or a move is under way in layer `i`, or in the group `i`.
    pub(crate) fn live_look(&self, i: usize) -> bool {
        let live = |l: &super::Layer| self.stroke.as_ref().is_some_and(|s| s.layer == l.id) || self.preview == Some(l.id) || self.xform.as_ref().is_some_and(|x| x.part(l.id, false).or(x.part(l.id, true)).is_some());
        if !self.layers[i].group {
            return live(&self.layers[i]);
        }
        let start = self.block_start(i);
        let moving = self.move_offset.is_some_and(|(id, _)| !self.shown_moved(i, id) && (start..i).any(|k| self.travels(k, id)));
        moving || self.layers[start..=i].iter().any(live)
    }

    /// Layer `i` is drawn somewhere else while `id` is dragged. The picture of a styled group
    /// moves as a whole when everything in it does; otherwise it is made anew.
    pub(super) fn shown_moved(&self, i: usize, id: u64) -> bool {
        self.travels(i, id) && (!self.styled_group(i) || self.layers[self.block_start(i)..i].iter().all(|l| (l.pixels() || l.group) && l.tags.lock & (lock::POSITION | lock::ALL) == 0))
    }

    /// Brings the picture of the styled group `i` up to date.
    pub(crate) fn group_look(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, i: usize, st: &mut Styled, dirty: Option<IRect>) {
        let key = Key { rev: self.look_rev(i), mask: false, live: self.live_look(i), moved: 0 };
        let full = self.full();
        let l = &self.layers[i];
        let r = match st.flat {
            Some(k) if (l.tex.w, l.tex.h) == (self.w, self.h) => {
                if key.live {
                    dirty.unwrap_or(IRect::EMPTY)
                } else if k != key {
                    dirty.unwrap_or(full)
                } else {
                    IRect::EMPTY
                }
            }
            _ => {
                self.layers[i].tex = Tex::layer(&gpu.device, "group picture", self.w, self.h, self.depth);
                full
            }
        };
        st.flat = Some(key);
        let r = r.intersect(&full);
        if r.is_empty() {
            return;
        }
        // Onion skins are no part of the picture the effects are made from.
        let skip = std::mem::replace(&mut self.skins.skip, true);
        let nodes = self.build_nodes(self.block_start(i), i, self.layers[i].id);
        self.skins.skip = skip;
        if nodes.is_empty() {
            gpu::clear_pass(enc, &self.layers[i].tex.view, wgpu::Color::TRANSPARENT);
            return;
        }
        let need = 1 + node_depth(&nodes);
        self.ensure_levels(gpu, need);
        self.flat_need = self.flat_need.max(need);
        if gpu.arena.room() < super::node_count(&nodes) + 8 {
            let done = std::mem::replace(enc, gpu.encoder("group picture"));
            gpu.submit(done);
        }
        let k = self.compose(gpu, enc, &nodes, 1, r);
        let at = (r.x0 as u32, r.y0 as u32);
        gpu::copy_region(enc, &self.group_comp[0][k].texture, at, &self.layers[i].tex.texture, at, r.w(), r.h());
    }

    /// Lets the picture of a group go that needs none any more.
    pub(crate) fn drop_group_look(&mut self, gpu: &Gpu, i: usize) {
        if self.layers[i].group && self.layers[i].tex.w > 1 {
            self.layers[i].tex = Tex::layer(&gpu.device, "group", 1, 1, self.depth);
        }
    }

    /// The group `i` with its mask and style at full opacity, as a document sized texture.
    pub(crate) fn group_picture(&mut self, gpu: &mut Gpu, i: usize) -> Tex {
        let was = self.layers[i].props();
        {
            let l = &mut self.layers[i];
            (l.opacity, l.blend, l.visible) = (1.0, 0, true);
        }
        let start = self.block_start(i);
        let mut enc = gpu.encoder("group picture");
        self.bake_styles(gpu, &mut enc, start..i + 1);
        let nodes = self.build_nodes(start, i + 1, was.6);
        let out = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        if nodes.is_empty() {
            gpu::clear_pass(&mut enc, &out.view, wgpu::Color::TRANSPARENT);
        } else {
            self.ensure_levels(gpu, 1 + node_depth(&nodes));
            let k = self.compose(gpu, &mut enc, &nodes, 1, self.full());
            gpu::copy_region(&mut enc, &self.group_comp[0][k].texture, (0, 0), &out.texture, (0, 0), self.w, self.h);
        }
        gpu.submit(enc);
        let l = &mut self.layers[i];
        (l.opacity, l.blend, l.visible) = (was.1, was.2, was.3);
        self.full_dirty = true;
        out
    }

    /// Turns the group `i` with its mask and effects into one layer of pixels.
    pub(crate) fn rasterize_group(&mut self, gpu: &mut Gpu, i: usize, label: &'static str) {
        let tex = self.group_picture(gpu, i);
        let (start, p) = (self.block_start(i), self.layers[i].props());
        let mut layer = self.create_layer(gpu, &p.0, None);
        layer.tex = tex;
        (layer.opacity, layer.blend, layer.visible, layer.parent, layer.tags) = (p.1, p.2, p.3, p.6, p.8);
        let mut ops = Vec::with_capacity(i + 2 - start);
        for j in (start..=i).rev() {
            ops.push(Op::Insert { index: j, layer: Box::new(self.layers.remove(j)) });
        }
        ops.push(Op::Remove { id: layer.id });
        self.layers.insert(start, layer);
        self.active = start;
        self.edit_mask = false;
        self.full_dirty = true;
        self.push_history(label, ops);
    }
}

/// A copy of a layer mask.
pub(super) fn copy_mask(gpu: &Gpu, enc: &mut wgpu::CommandEncoder, m: &Tex) -> Tex {
    let copy = Tex::mask(&gpu.device, "layer mask", m.w, m.h);
    gpu::copy_region(enc, &m.texture, (0, 0), &copy.texture, (0, 0), m.w, m.h);
    copy
}
