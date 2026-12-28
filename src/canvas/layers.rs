//! Layer commands: new, duplicate, delete, move, group, merge and flatten.

use crate::adjust::Adjust;
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use crate::stylegpu::Styled;
use super::{Canvas, IRect, Layer, LayerProps, node_depth, Op, Place, premul, StrokeStyle, Tags};

impl Canvas {
    pub fn create_layer(&mut self, gpu: &Gpu, name: &str, fill: Option<([f32; 3], f32)>) -> Layer {
        let id = self.new_id();
        let tex = Tex::layer(&gpu.device, name, self.w, self.h, self.depth);
        let mut enc = gpu.encoder("new layer");
        let color = match fill {
            Some((c, a)) => premul(c, a),
            None => wgpu::Color::TRANSPARENT,
        };
        gpu::clear_pass(&mut enc, &tex.view, color);
        gpu.queue.submit(std::iter::once(enc.finish()));
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, rev: 1, group: false, parent: 0, open: true, mask: None, mask_on: true, origin: [0, 0], seen_rev: 0, adjust: None, fill: None, style: None, source: None, track: None, tags: Tags::default() }
    }

    /// A group entry: no pixels, so only a 1 x 1 placeholder texture.
    pub fn create_group(&mut self, gpu: &Gpu, name: &str) -> Layer {
        let id = self.new_id();
        let tex = Tex::layer(&gpu.device, "group", 1, 1, self.depth);
        Layer { id, name: name.to_string(), tex, opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, rev: 1, group: true, parent: 0, open: true, mask: None, mask_on: true, origin: [0, 0], seen_rev: 0, adjust: None, fill: None, style: None, source: None, track: None, tags: Tags::default() }
    }

    /// An adjustment layer: no pixels, only its table or settings.
    pub fn create_adjust(&mut self, gpu: &Gpu, name: &str, adj: Adjust) -> Layer {
        let mut l = self.create_group(gpu, name);
        l.group = false;
        l.tex = adj.upload(gpu, self.depth, None);
        l.adjust = Some(Box::new(adj));
        l
    }

    /// Writes layer `i`'s adjustment table to the GPU after its settings changed.
    pub(crate) fn write_adjust(&mut self, gpu: &Gpu, i: usize) {
        let l = &mut self.layers[i];
        if let Some(a) = &l.adjust {
            let (w, h, format, px) = a.data(self.depth);
            if (l.tex.w, l.tex.h, l.tex.format) != (w, h, format) {
                l.tex = a.upload(gpu, self.depth, None);
            } else {
                gpu.write_exact(&l.tex.texture, w, h, &px);
            }
            l.rev += 1;
            self.full_dirty = true;
        }
    }

    /// Adds an adjustment layer in the new layer slot; the selection, if any, becomes
    /// its mask (like Photoshop), otherwise it has none until painted on.
    pub fn add_adjust(&mut self, gpu: &Gpu, adj: Adjust) {
        let name = self.unique_name(adj.name());
        let layer = self.create_adjust(gpu, &name, adj);
        self.add_masked(gpu, layer, "New adjustment layer");
    }

    /// Adds a layer worked out from settings, with the selection as its mask.
    pub(crate) fn add_masked(&mut self, gpu: &Gpu, mut layer: Layer, label: &'static str) {
        let (at, parent) = self.new_slot();
        layer.parent = parent;
        if let Some(s) = &self.sel {
            let tex = Tex::mask(&gpu.device, "layer mask", self.w, self.h);
            gpu.write_rgba(&tex.texture, 0, 0, self.w, self.h, &s.mask, 1);
            layer.mask = Some(tex);
        }
        let id = layer.id;
        let at = at.min(self.layers.len());
        self.layers.insert(at, layer);
        self.active = at;
        self.full_dirty = true;
        self.push_history(label, vec![Op::Remove { id }]);
    }

    /// Changes an adjustment layer's settings while its dialog is open, with no history
    /// step (`commit_adjust` makes one when the dialog is applied).
    pub fn set_adjust(&mut self, gpu: &Gpu, id: u64, adj: Adjust) {
        let Some(i) = self.index_of(id) else { return };
        if self.layers[i].adjust.as_deref().is_some_and(|a| *a != adj) {
            self.layers[i].adjust = Some(Box::new(adj));
            self.write_adjust(gpu, i);
        }
    }

    /// One history step from `old` to the layer's current settings.
    pub fn commit_adjust(&mut self, id: u64, old: Adjust) {
        let Some(i) = self.index_of(id) else { return };
        if self.layers[i].adjust.as_deref().is_some_and(|a| *a != old) {
            self.push_history("Adjustment settings", vec![Op::Adjust { id, adj: Box::new(old) }]);
        }
    }

    pub fn active_adjust(&self) -> Option<&Adjust> {
        self.layers.get(self.active).and_then(|l| l.adjust.as_deref())
    }

    /// Merges every shown layer into one at the bottom; hidden layers stay as they are.
    pub fn merge_visible(&mut self, gpu: &mut Gpu) -> bool {
        let shown: Vec<usize> = (0..self.layers.len()).filter(|&i| !self.layers[i].group && self.shows(i)).collect();
        if shown.len() < 2 {
            return false;
        }
        self.flatten_where(gpu, |c, i| !c.layers[i].group && c.shows(i), "Merge visible", "Merged")
    }

    /// One layer holding the whole picture; hidden layers and groups are dropped.
    pub fn flatten_image(&mut self, gpu: &mut Gpu) -> bool {
        if self.layers.len() < 2 {
            return false;
        }
        self.flatten_where(gpu, |_, _| true, "Flatten image", "Background")
    }

    /// Replaces the layers `take` picks with one layer holding the current picture of the
    /// shown ones, placed where the lowest of them was.
    fn flatten_where(&mut self, gpu: &mut Gpu, take: impl Fn(&Canvas, usize) -> bool, label: &'static str, name: &str) -> bool {
        self.settle(gpu);
        let picked: Vec<usize> = (0..self.layers.len()).filter(|&i| take(self, i)).collect();
        let Some(&low) = picked.first() else { return false };
        // The picture of what is shown among the picked layers: hide the rest for one pass.
        let keep: Vec<(usize, bool)> = (0..self.layers.len()).filter(|i| !picked.contains(i)).map(|i| (i, self.layers[i].visible)).collect();
        for &(i, _) in &keep {
            if !self.layers[i].group {
                self.layers[i].visible = false;
            }
        }
        self.full_dirty = true;
        self.settle(gpu);
        let layer = self.create_layer(gpu, name, None);
        let mut enc = gpu.encoder("flatten");
        gpu::copy_region(&mut enc, &self.comp[self.final_idx].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        for (i, v) in keep {
            self.layers[i].visible = v;
        }
        // The result already holds every group's opacity and blend, so it goes to the top
        // level: below the top level item the lowest picked layer belongs to.
        let mut top = low;
        while let Some(p) = self.index_of(self.layers[top].parent).filter(|_| self.layers[top].parent != 0) {
            top = p;
        }
        let top_id = self.layers[top].id;
        let id = layer.id;
        let mut ops = Vec::with_capacity(picked.len() + 1);
        for &j in picked.iter().rev() {
            let l = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(l) });
        }
        // Groups whose layers were merged stay, empty, like Photoshop keeps them.
        let at = match self.index_of(top_id) {
            Some(t) => self.block_start(t),
            None => low.min(self.layers.len()),
        };
        self.layers.insert(at, layer);
        ops.push(Op::Remove { id });
        self.active = at;
        self.full_dirty = true;
        self.push_history(label, ops);
        true
    }

    /// Adds an empty layer where `new_slot` says, without history. Returns its index.
    pub(crate) fn add_in_slot(&mut self, gpu: &Gpu, name: &str) -> usize {
        let (at, parent) = self.new_slot();
        let i = self.add_layer_raw(gpu, name, None, at);
        self.layers[i].parent = parent;
        i
    }

    /// Adds a layer without history (the text tool fills it while typing). Returns its id.
    pub fn add_temp_layer(&mut self, gpu: &Gpu, name: &str) -> u64 {
        let i = self.add_in_slot(gpu, name);
        self.active = i;
        self.layers[i].id
    }

    /// Clears a layer and puts pixels at a document position, without history.
    pub fn put_pixels(&mut self, gpu: &Gpu, id: u64, at: [i32; 2], w: u32, h: u32, rgba_premul: &[u8]) {
        let Some(i) = self.index_of(id) else { return };
        self.ensure_full(gpu, i);
        let mut enc = gpu.encoder("put pixels");
        gpu::clear_pass(&mut enc, &self.layers[i].tex.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let dst = IRect::new(at[0], at[1], at[0] + w as i32, at[1] + h as i32).intersect(&self.full());
        if !dst.is_empty() {
            let mut rows = Vec::with_capacity((dst.w() * dst.h() * 4) as usize);
            for y in dst.y0..dst.y1 {
                let sy = (y - at[1]) as usize;
                let sx = (dst.x0 - at[0]) as usize;
                let s = (sy * w as usize + sx) * 4;
                rows.extend_from_slice(&rgba_premul[s..s + dst.w() as usize * 4]);
            }
            gpu.write_rgba(&self.layers[i].tex.texture, dst.x0 as u32, dst.y0 as u32, dst.w(), dst.h(), &rows, 4);
        }
        self.layers[i].rev += 1;
        self.full_dirty = true;
    }

    /// Records a layer made with `add_temp_layer` as one undoable step.
    pub fn commit_temp_layer(&mut self, id: u64, label: &'static str) {
        if self.index_of(id).is_some() {
            self.push_history(label, vec![Op::Remove { id }]);
        }
    }

    /// Throws away a layer made with `add_temp_layer`.
    pub fn drop_temp_layer(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.layers.remove(i);
            self.active = i.saturating_sub(1).min(self.layers.len().saturating_sub(1));
            self.full_dirty = true;
        }
    }

    pub fn add_layer(&mut self, gpu: &Gpu) {
        let name = self.unique_name("Layer");
        let i = self.add_in_slot(gpu, &name);
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("New layer", vec![Op::Remove { id }]);
    }

    /// The pixels are in the document's own depth, like those of `paste_layer`.
    pub fn add_layer_with_pixels(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, premul: &[u8]) {
        let n = self.depth.bytes();
        let i = self.add_in_slot(gpu, name);
        let (cw, ch) = (w.min(self.w), h.min(self.h));
        if cw > 0 && ch > 0 {
            let mut buf = Vec::with_capacity((cw * ch) as usize * n);
            for row in 0..ch as usize {
                let s = row * w as usize * n;
                buf.extend_from_slice(&premul[s..s + cw as usize * n]);
            }
            gpu.write_raw(&self.layers[i].tex.texture, 0, 0, cw, ch, &buf);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Place image", vec![Op::Remove { id }]);
    }

    /// Duplicates the active layer, or a group with everything in it, right above it.
    pub fn duplicate_layer(&mut self, gpu: &Gpu) {
        let top = self.active;
        if top >= self.layers.len() {
            return;
        }
        let start = self.block_start(top);
        for j in start..=top {
            self.ensure_full(gpu, j);
        }
        let mut map: Vec<(u64, u64)> = Vec::new();
        let mut copies = Vec::with_capacity(top + 1 - start);
        let mut enc = gpu.encoder("duplicate");
        for j in start..=top {
            let s = &self.layers[j];
            let name = if j == top { format!("{} copy", s.name) } else { s.name.clone() };
            let (old_id, group, opacity, blend, visible, lock, clip, parent, open) =
                (s.id, s.group, s.opacity, s.blend, s.visible, s.lock_alpha, s.clip, s.parent, s.open);
            let adjust = self.layers[j].adjust.as_deref().cloned();
            let fill = self.layers[j].fill.as_deref().cloned();
            let mut layer = match (adjust, fill) {
                _ if group => self.create_group(gpu, &name),
                (Some(a), _) => self.create_adjust(gpu, &name, a),
                (_, Some(f)) => self.create_fill(gpu, &name, f),
                _ => self.create_layer(gpu, &name, None),
            };
            if self.layers[j].pixels() {
                gpu::copy_region(&mut enc, &self.layers[j].tex.texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
            }
            if let Some(m) = &self.layers[j].mask {
                layer.mask = Some(super::groupfx::copy_mask(gpu, &mut enc, m));
                layer.mask_on = self.layers[j].mask_on;
            }
            layer.opacity = opacity;
            layer.blend = blend;
            layer.visible = visible;
            layer.lock_alpha = lock;
            layer.clip = clip;
            layer.open = open;
            layer.parent = parent;
            layer.style = self.layers[j].style.as_ref().map(|s| Styled::new(s.set.clone()));
            layer.source = self.layers[j].source.clone();
            layer.tags = self.layers[j].tags;
            layer.track = self.layers[j].track.as_ref().map(|t| Box::new(t.copied()));
            map.push((old_id, layer.id));
            copies.push(layer);
        }
        // Groups come after their layers, so link the copies once all of them exist.
        for l in &mut copies {
            if let Some(m) = map.iter().find(|m| m.0 == l.parent) {
                l.parent = m.1;
            }
        }
        gpu.queue.submit(std::iter::once(enc.finish()));
        let n = copies.len();
        let ops = copies.iter().map(|l| Op::Remove { id: l.id }).collect();
        for (k, l) in copies.into_iter().enumerate() {
            self.layers.insert(top + 1 + k, l);
        }
        self.active = top + n;
        self.full_dirty = true;
        self.push_history(if n > 1 { "Duplicate group" } else { "Duplicate layer" }, ops);
    }

    /// Deletes the active layer, or a group with everything in it. One layer always stays.
    pub fn delete_layer(&mut self) {
        let i = self.active;
        if i >= self.layers.len() {
            return;
        }
        let start = self.block_start(i);
        if self.layers.len() <= i + 1 - start {
            return;
        }
        // Top first, so undo puts them back bottom first at the right places.
        let mut ops = Vec::with_capacity(i + 1 - start);
        for j in (start..=i).rev() {
            let layer = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(layer) });
        }
        self.active = start.saturating_sub(1).min(self.layers.len() - 1);
        self.full_dirty = true;
        self.push_history(if ops.len() > 1 { "Delete group" } else { "Delete layer" }, ops);
    }

    /// One step up the stack: past the layer above, into a group above (at its bottom),
    /// or out of the top of the group it is in.
    pub fn move_up(&mut self) {
        let i = self.active;
        let n = self.layers.len();
        if i + 1 >= n {
            return;
        }
        let pid = self.layers[i].parent;
        let above = &self.layers[i + 1];
        if above.id == pid {
            let gp = above.parent;
            self.relocate(i, Place::Above(pid), gp, "Move layer");
            return;
        }
        let mut s = i + 1;
        while s < n && self.layers[s].parent != pid {
            s += 1;
        }
        let Some(sib) = self.layers.get(s) else { return };
        if sib.group {
            let gid = sib.id;
            self.relocate(i, Place::Stay, gid, "Move into group");
        } else {
            let sid = sib.id;
            self.relocate(i, Place::Above(sid), pid, "Move layer");
        }
    }

    /// One step down: past the layer below, into a group below (at its top), or out of
    /// the bottom of the group it is in.
    pub fn move_down(&mut self) {
        let i = self.active;
        if i >= self.layers.len() {
            return;
        }
        let start = self.block_start(i);
        let pid = self.layers[i].parent;
        if let Some(p) = self.index_of(pid).filter(|_| pid != 0) {
            if start == self.block_start(p) {
                let gp = self.layers[p].parent;
                self.relocate(i, Place::Stay, gp, "Move out of group");
                return;
            }
        }
        if start == 0 {
            return;
        }
        let sib = &self.layers[start - 1];
        let (sid, group) = (sib.id, sib.group);
        if group {
            self.relocate(i, Place::Below(sid), sid, "Move into group");
        } else {
            self.relocate(i, Place::Below(sid), pid, "Move layer");
        }
    }

    /// Drag and drop in the layers panel: onto a group puts the layer in it at the top,
    /// onto a layer puts it in that layer's place.
    pub fn drop_layer(&mut self, src: usize, dst: usize) {
        let n = self.layers.len();
        if src == dst || src >= n || dst >= n || self.is_inside(dst, self.layers[src].id) {
            return;
        }
        let d = &self.layers[dst];
        let (did, dparent) = (d.id, d.parent);
        if d.group {
            self.relocate(src, Place::Below(did), did, "Move into group");
        } else if dst < src {
            self.relocate(src, Place::Below(did), dparent, "Reorder layers");
        } else {
            self.relocate(src, Place::Above(did), dparent, "Reorder layers");
        }
    }

    /// Puts the active layer (or group) into a new group in its place. Returns false when
    /// there is no layer.
    pub fn group_layer(&mut self, gpu: &Gpu) -> bool {
        let i = self.active;
        if i >= self.layers.len() {
            return false;
        }
        let mut k = self.layers.iter().filter(|l| l.group).count() + 1;
        while self.layers.iter().any(|l| l.name == format!("Group {k}")) {
            k += 1;
        }
        let mut g = self.create_group(gpu, &format!("Group {k}"));
        g.parent = self.layers[i].parent;
        let gid = g.id;
        let before = self.layers[i].props();
        let id = self.layers[i].id;
        self.layers[i].parent = gid;
        self.layers.insert(i + 1, g);
        self.active = i + 1;
        self.full_dirty = true;
        self.push_history("Group", vec![Op::Remove { id: gid }, Op::Props { id, props: before }]);
        true
    }

    /// Dissolves the active group: its layers stay where they are, one level up.
    pub fn ungroup(&mut self) -> bool {
        let g = self.active;
        let Some(l) = self.layers.get(g).filter(|l| l.group) else { return false };
        let (gid, gp) = (l.id, l.parent);
        let start = self.block_start(g);
        let mut ops = Vec::new();
        for j in start..g {
            if self.layers[j].parent == gid {
                ops.push(Op::Props { id: self.layers[j].id, props: self.layers[j].props() });
                self.layers[j].parent = gp;
            }
        }
        let group = self.layers.remove(g);
        ops.insert(0, Op::Insert { index: g, layer: Box::new(group) });
        self.active = if g > start { g - 1 } else { g.min(self.layers.len().saturating_sub(1)) };
        self.full_dirty = true;
        self.push_history("Ungroup", ops);
        true
    }

    /// Records a property change made directly on a layer (opacity slider, blend mode...).
    pub fn record_props(&mut self, id: u64, before: LayerProps) {
        self.push_history("Layer properties", vec![Op::Props { id, props: before }]);
        self.full_dirty = true;
    }

    pub fn toggle_clip(&mut self) {
        let Some(i) = self.mask_index().filter(|&i| !self.layers[i].group) else { return };
        let l = &self.layers[i];
        let before = l.props();
        let id = l.id;
        self.layers[i].clip = !before.5;
        self.record_props(id, before);
    }

    /// Merges the active layer into the one below it, or flattens the active group into
    /// one layer. Err says why nothing happened.
    pub fn merge_down(&mut self, gpu: &mut Gpu) -> Result<(), &'static str> {
        let i = self.active;
        if i >= self.layers.len() {
            return Err("No layer");
        }
        if self.layers[i].group {
            if self.layers[self.block_start(i)..i].iter().any(|l| l.track.is_some()) {
                return Err(crate::anim::ONE_FRAME);
            }
            return self.flatten_group(gpu);
        }
        if i == 0 || self.layers[i - 1].group || self.layers[i - 1].parent != self.layers[i].parent {
            return Err("Nothing below this layer in its group to merge into");
        }
        if self.layers[i].track.is_some() || self.layers[i - 1].track.is_some() {
            return Err(crate::anim::ONE_FRAME);
        }
        if self.layers[i - 1].adjust.is_some() {
            return Err("The layer below is an adjustment layer; it has no pixels to merge into");
        }
        if self.layers[i - 1].fill.is_some() {
            return Err("The layer below is a fill layer; rasterize it first");
        }
        self.ensure_full(gpu, i);
        self.ensure_full(gpu, i - 1);
        let filter = self.layers[i].adjust.as_ref().is_some_and(|a| a.fx().is_some());
        if filter || self.layers[i].style.is_some() || self.layers[i - 1].style.is_some() {
            self.merge_styled(gpu, i);
            self.drop_source(i - 1);
            return Ok(());
        }
        let full = self.full();
        let mut enc = gpu.encoder("merge down");
        let snap = self.snapshot(gpu, &mut enc, i - 1, full);
        // Upper over lower with the upper's blend mode and opacity, written to scratch.
        let up = &self.layers[i];
        let lo = &self.layers[i - 1];
        // A clipped layer merging onto its own base keeps only what the base covers.
        let clip = up.clip && !lo.clip;
        // An adjustment layer merged down changes the layer's own colours for good.
        let (adj, shade, hsl) = match &up.adjust {
            Some(a) => (cflag::ADJUST, a.shade(), a.hsl()),
            None => (0, 0, [0.0; 3]),
        };
        let mut u = CompUniform {
            color: [0.0, hsl[0], hsl[1], hsl[2]],
            layer_opacity: if up.visible { up.opacity } else { 0.0 },
            stroke_opacity: 0.0,
            mode: up.blend,
            flags: cflag::HAS_BELOW | adj | if clip { cflag::CLIP } else { 0 } | if up.live_mask().is_some() { cflag::LMASK } else { 0 },
            offset: [0, 0],
            origin: [0, 0],
            clip_off: [0, 0],
            pad: [shade, up.adjust.as_ref().is_some_and(|a| a.steps()) as i32],
        };
        if let Some(f) = &up.fill {
            f.setup(&mut u, self.w, self.h);
        }
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &lo.tex.view, &up.tex.view, Some(&lo.tex.view), up.live_mask().map(|m| &m.view));
        let tmp = Tex::layer(&gpu.device, "merge tmp", self.w, self.h, self.depth);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "merge");
            pass.set_pipeline(gpu.comp_for(self.depth, up.adjust.as_deref()));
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
        self.drop_source(i - 1);
        Ok(())
    }

    /// Turns the active group into one layer that looks the same.
    fn flatten_group(&mut self, gpu: &mut Gpu) -> Result<(), &'static str> {
        let g = self.active;
        let start = self.block_start(g);
        let gl = &self.layers[g];
        let (gid, name, opacity, blend, visible, parent) = (gl.id, gl.name.clone(), gl.opacity, gl.blend, gl.visible, gl.parent);
        let mut enc = gpu.encoder("group styles");
        self.bake_styles(gpu, &mut enc, start..g);
        gpu.submit(enc);
        let kids = self.build_nodes(start, g, gid);
        let mut layer = self.create_layer(gpu, &name, None);
        if !kids.is_empty() {
            self.ensure_levels(gpu, 1 + node_depth(&kids));
            let mut enc = gpu.encoder("flatten group");
            let fi = self.compose(gpu, &mut enc, &kids, 1, self.full());
            gpu::copy_region(&mut enc, &self.group_comp[0][fi].texture, (0, 0), &layer.tex.texture, (0, 0), self.w, self.h);
            gpu.submit(enc);
        }
        layer.opacity = opacity;
        layer.blend = blend;
        layer.visible = visible;
        layer.parent = parent;
        // Its mask and style stay what they are.
        let gl = &self.layers[g];
        layer.tags = gl.tags;
        layer.style = gl.style.as_ref().map(|s| Styled::new(s.set.clone()));
        if let Some(m) = &gl.mask {
            let mut enc = gpu.encoder("group mask");
            layer.mask = Some(super::groupfx::copy_mask(gpu, &mut enc, m));
            layer.mask_on = gl.mask_on;
            gpu.submit(enc);
        }
        let id = layer.id;
        let mut ops = Vec::with_capacity(g + 2 - start);
        for j in (start..=g).rev() {
            let l = self.layers.remove(j);
            ops.push(Op::Insert { index: j, layer: Box::new(l) });
        }
        self.layers.insert(start, layer);
        ops.push(Op::Remove { id });
        self.active = start;
        self.full_dirty = true;
        self.push_history("Flatten group", ops);
        Ok(())
    }

    pub fn clear_layer(&mut self, gpu: &mut Gpu) {
        let style = StrokeStyle::plain([0.0; 3], 1.0, true);
        self.apply_full(gpu, style, "Clear");
    }

    /// Replaces a layer's pixels, given in the document's depth, without history (used
    /// when loading files).
    pub fn upload_layer(&mut self, gpu: &Gpu, i: usize, premul: &[u8]) {
        self.ensure_full(gpu, i);
        gpu.write_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h, premul);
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
