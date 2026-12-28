//! Putting the layers together into the picture.

use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use super::{ActiveStroke, Canvas, IRect, Layer, Node, node_count, node_depth};

impl Canvas {
    /// A layer's pixels as shown and where they start: the filter or transform preview,
    /// always as large as the document, stands in for its layer, and so does its picture
    /// where keyframes move it.
    pub(crate) fn shown<'a>(&'a self, l: &'a Layer) -> (&'a wgpu::TextureView, [i32; 2]) {
        if let Some(t) = self.xform.as_ref().and_then(|x| x.part(l.id, false)) {
            return (&t.view, [0, 0]);
        }
        match (&self.scratch, self.preview == Some(l.id) && self.before != Some(l.id), self.posed.picture(l.id)) {
            (_, _, Some((t, org))) => (&t.view, org),
            (Some(s), true, _) => (&s.view, [0, 0]),
            _ => (&l.tex.view, l.origin),
        }
    }

    /// `clip` is the clipping base's pixels; without one the layer itself fills the slot
    /// (the shader only reads it when CLIP is set).
    pub(crate) fn comp_bind(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView, clip: Option<&wgpu::TextureView>, lmask: Option<&wgpu::TextureView>) -> wgpu::BindGroup {
        self.comp_bind_for(gpu, below, layer, clip, lmask, self.stroke.as_ref())
    }

    /// `comp_bind` with the stroke given (when it was already taken out to be committed).
    pub(super) fn comp_bind_for(&self, gpu: &Gpu, below: &wgpu::TextureView, layer: &wgpu::TextureView, clip: Option<&wgpu::TextureView>, lmask: Option<&wgpu::TextureView>, st: Option<&ActiveStroke>) -> wgpu::BindGroup {
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let scol = st.and_then(|s| s.extra.as_ref()).and_then(|e| e.colors()).unwrap_or(&gpu.white.view);
        let clip = clip.unwrap_or(layer);
        let lmask = lmask.unwrap_or(&gpu.white.view);
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite"),
            layout: &gpu.layouts.comp_t,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(below) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(layer) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.mask.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(clip) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(lmask) },
                wgpu::BindGroupEntry { binding: 6, resource: wgpu::BindingResource::TextureView(scol) },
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
        self.sync_skins(gpu);
        self.sync_posed(gpu, enc);
        self.bake_styles(gpu, enc, 0..0);
        let nodes = self.build_nodes(0, self.layers.len(), 0);
        // Buffers only for groups that must be drawn on their own; dropped once unneeded.
        let need = node_depth(&nodes).max(self.flat_need);
        if self.group_comp.len() != need {
            self.group_comp.truncate(need);
            self.ensure_levels(gpu, need);
            self.full_dirty = true;
        }
        let n = node_count(&nodes);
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
        if nodes.is_empty() {
            gpu::clear_pass(enc, &self.comp[0].view, wgpu::Color::TRANSPARENT);
            self.final_idx = 0;
            return true;
        }
        self.compose_changed(gpu, enc, &nodes, region);
        true
    }

    /// The shown layers in [lo, hi) whose parent is `pid`, bottom to top. A group whose
    /// result cannot differ from drawing its layers straight in (normal blend, full
    /// opacity, only normal layers) is drawn straight in and needs no buffer of its own.
    pub(super) fn build_nodes(&self, lo: usize, hi: usize, pid: u64) -> Vec<Node> {
        let mut out = Vec::new();
        let mut i = lo;
        while i < hi {
            let mut j = i;
            while j < hi && self.layers[j].parent != pid {
                j += 1;
            }
            if j >= hi {
                break;
            }
            let l = &self.layers[j];
            if l.visible && !(l.adjust.is_some() && self.before == Some(l.id)) {
                if self.styled_group(j) {
                    // Its picture is drawn like a layer.
                    out.extend(self.style_nodes(j).map(|s| Node::Fx(j, s)));
                    out.push(Node::Layer(j));
                } else if l.group {
                    let kids = self.build_nodes(i, j, l.id);
                    if !kids.is_empty() {
                        let normal = |n: &Node| match n {
                            Node::Layer(k) | Node::Group(k, _) => self.layers[*k].blend == 0 && self.layers[*k].adjust.is_none(),
                            Node::Fx(k, s) => self.style_behind(*k, *s).is_none_or(|(_, f)| f.mode == 0),
                            Node::Skin(..) => true,
                        };
                        if l.opacity >= 1.0 && l.blend == 0 && !self.masked_group(j) && kids.iter().all(normal) {
                            out.extend(kids);
                        } else {
                            out.push(Node::Group(j, kids));
                        }
                    }
                } else if self.clip_base(j).is_none_or(|b| self.layers[b].visible) {
                    // A clipped layer disappears with its base.
                    out.extend(self.skins.of(l.id).map(|k| Node::Skin(k, j)));
                    out.extend(self.style_nodes(j).map(|s| Node::Fx(j, s)));
                    out.push(Node::Layer(j));
                }
            }
            i = j + 1;
        }
        out
    }

    /// Document sized buffers held for groups right now (two per level).
    pub fn group_buffers(&self) -> usize {
        self.group_comp.len() * 2
    }

    pub(crate) fn ensure_levels(&mut self, gpu: &Gpu, need: usize) {
        while self.group_comp.len() < need {
            let d = &gpu.device;
            self.group_comp.push([Tex::layer(d, "group a", self.w, self.h, self.depth), Tex::layer(d, "group b", self.w, self.h, self.depth)]);
        }
    }

    /// A layer's uniform with its live stroke, and its mask when it counts.
    pub(crate) fn layer_uniform<'a>(&'a self, layer: &'a Layer) -> (CompUniform, Option<&'a Tex>) {
        let painting_mask = self.stroke.as_ref().is_some_and(|st| st.layer == layer.id && st.on_mask);
        // A moved layer has its mask in the picture already.
        let baked = self.posed.picture(layer.id).is_some();
        let lmask = if painting_mask { layer.mask.as_ref() } else { layer.live_mask().filter(|_| !baked) };
        let lmask = lmask.map(|m| self.xform.as_ref().and_then(|x| x.part(layer.id, true)).unwrap_or(m));
        let u = match &self.stroke {
            Some(st) if st.layer == layer.id && st.smudge.is_none() => self.stroke_uniform(st, layer, 0),
            _ => CompUniform {
                color: [0.0; 4],
                layer_opacity: layer.opacity,
                stroke_opacity: 0.0,
                mode: layer.blend,
                flags: 0,
                offset: [0, 0],
                origin: [0, 0],
                clip_off: [0, 0],
                pad: [0, 0],
            },
        };
        let mut u = u;
        if let Some(f) = &layer.fill {
            f.setup(&mut u, self.w, self.h);
        }
        (u, lmask)
    }

    /// Draws `nodes` into the ping-pong pair of `level` (0 is the document) within
    /// `region`. Returns which of the pair holds the result.
    pub(crate) fn compose(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, nodes: &[Node], level: usize, region: IRect) -> usize {
        // Layers under a filter are drawn as far around as it reads (fxlayer.rs).
        let (part, mut left) = (region, self.fx_reach(nodes));
        for (k, node) in nodes.iter().enumerate() {
            let target = k % 2;
            let below = 1 - target;
            if left > 0 {
                left -= self.fx_reach(std::slice::from_ref(node));
            }
            let region = self.fx_region(part, left);
            if let (Node::Layer(li), true) = (node, k > 0) {
                let pair = if level == 0 { &self.comp } else { &self.group_comp[level - 1] };
                if self.compose_fx(gpu, enc, *li, &pair[below].view, &pair[target].view, region) {
                    continue;
                }
            }
            let mut adjust = None;
            let (src, base, mut u, lmask) = match node {
                Node::Layer(li) | Node::Fx(li, _) => {
                    let layer = &self.layers[*li];
                    let (mut u, mut lmask) = self.layer_uniform(layer);
                    let (mut view, mut at) = self.shown(layer);
                    // With a style the stroke and the mask are already in its pictures.
                    let fx = if let Node::Fx(_, s) = node { self.style_behind(*li, *s) } else { None };
                    if let Some(p) = fx.map(|(p, _)| p).or_else(|| layer.style.as_ref().and_then(|s| s.front())) {
                        (view, at, lmask) = (&p.tex.view, p.org, None);
                        u.flags = 0;
                    }
                    if let Some((_, f)) = fx {
                        // One with a gradient or pattern is a picture in colour.
                        u.flags = if f.painted { 0 } else { cflag::COVER };
                        u.color = [f.color[0], f.color[1], f.color[2], 1.0];
                        u.layer_opacity = layer.opacity * f.opacity;
                        u.mode = f.mode;
                    }
                    u.layer_opacity *= self.posed.opacity(layer.id);
                    u.offset = at;
                    if let Some((id, off)) = self.move_offset {
                        if self.shown_moved(*li, id) {
                            u.offset = [at[0] + off[0], at[1] + off[1]];
                        }
                    }
                    let base = self.clip_base(*li).map(|b| {
                        let (view, org) = self.shown(&self.layers[b]);
                        u.flags |= cflag::CLIP;
                        // The base may be on its way as well.
                        let off = self.move_offset.filter(|(id, _)| self.travels(b, *id)).map_or([0, 0], |m| m.1);
                        u.clip_off = [org[0] + off[0], org[1] + off[1]];
                        view
                    });
                    if lmask.is_some() {
                        u.flags |= cflag::LMASK;
                    }
                    if let Some(a) = &layer.adjust {
                        // The mask grey of a live mask stroke stays in color.r.
                        u.flags |= cflag::ADJUST;
                        u.pad = [a.shade(), a.steps() as i32];
                        let [h, s, l] = a.hsl();
                        u.color[1..4].copy_from_slice(&[h, s, l]);
                        adjust = Some(&**a);
                    }
                    (view, base, u, lmask.map(|m| &m.view))
                }
                Node::Skin(s, li) => {
                    let (view, origin, opacity) = self.skins.part(*s);
                    let base = self.clip_base(*li).map(|b| &self.layers[b]);
                    let u = CompUniform {
                        color: [0.0; 4],
                        layer_opacity: opacity,
                        stroke_opacity: 0.0,
                        mode: 0,
                        flags: if base.is_some() { cflag::CLIP } else { 0 },
                        offset: origin,
                        origin: [0, 0],
                        clip_off: base.map_or([0, 0], |b| self.shown(b).1),
                        pad: [0, 0],
                    };
                    (view, base.map(|b| self.shown(b).0), u, None)
                }
                Node::Group(gi, kids) => {
                    let fi = self.compose(gpu, enc, kids, level + 1, region);
                    let (mut u, lmask) = self.layer_uniform(&self.layers[*gi]);
                    if lmask.is_some() {
                        u.flags |= cflag::LMASK | cflag::GROUP;
                        // What is in the group is moved already, the mask follows.
                        u.clip_off = self.move_offset.filter(|(id, _)| self.travels(*gi, *id)).map_or([0, 0], |m| m.1);
                    }
                    (&self.group_comp[level][fi].view, None, u, lmask.map(|m| &m.view))
                }
            };
            if k > 0 {
                u.flags |= cflag::HAS_BELOW;
            }
            let pair = if level == 0 { &self.comp } else { &self.group_comp[level - 1] };
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &pair[below].view, src, base, lmask);
            let mut pass = gpu::load_pass(enc, &pair[target].view, "composite");
            pass.set_pipeline(gpu.comp_for(self.depth, adjust));
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.set_scissor_rect(region.x0 as u32, region.y0 as u32, region.w(), region.h());
            pass.draw(0..3, 0..1);
        }
        (nodes.len() - 1) % 2
    }

    /// Makes sure the composite is complete and current (before export or colour picking).
    pub fn settle(&mut self, gpu: &mut Gpu) {
        self.finish_fx(gpu);
        // Onion skins are not part of the picture: without them now, back with the next frame.
        let skins = !self.skins.is_empty();
        self.full_dirty |= skins;
        self.skins.skip = true;
        let mut enc = gpu.encoder("settle");
        self.render(gpu, &mut enc);
        gpu.submit(enc);
        self.skins.skip = false;
        self.full_dirty |= skins;
    }
}
