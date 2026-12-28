//! Strokes: stamps, smudging and putting the finished stroke on the layer.

use crate::gpu::{self, cflag, CompUniform, Gpu, StampGlobals, StampInstance, Tex};
use super::{ActiveStroke, Canvas, f32_to_f16, IRect, Layer, Op, Smudge, StrokeStyle};

impl Canvas {
    pub fn stroke_active(&self) -> bool {
        self.stroke.is_some()
    }

    pub fn begin_stroke(&mut self, gpu: &Gpu, style: StrokeStyle) -> bool {
        if self.qm_on {
            return self.qm_begin(gpu, style);
        }
        self.ensure_active_full(gpu);
        let Some(i) = self.stroke_index() else { return false };
        let layer = &self.layers[i];
        if !self.shows(i) {
            return false;
        }
        let id = layer.id;
        self.stroke_prep(gpu, &style);
        let on_mask = self.painting_mask();
        // Painting a mask has no colours to vary.
        let wants = crate::dynamics::Wants { colors: style.extra.colors.filter(|_| !on_mask), ..style.extra };
        let extra = crate::dynamics::StrokeExtra::for_stroke(gpu, self.w, self.h, wants, self.depth);
        let dual = crate::dual::DualStroke::for_stroke(gpu, self.w, self.h, style.dual);
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask, bounds: IRect::EMPTY, mask_full: false, smudge: None, extra, dual });
        self.lapse_begin(gpu, None);
        true
    }

    /// Clears the stroke mask and sets the stamp shader up for `style`.
    pub(crate) fn stroke_prep(&mut self, gpu: &Gpu, style: &StrokeStyle) {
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
                tip: style.tip as u32,
                paper: style.paper as u32,
                grain_mode: style.grain_mode,
                grain_invert: style.grain_invert as u32,
            }),
        );
    }

    /// Starts a smudge stroke on the active layer. `strength` is the brush opacity, `paint`
    /// the brush colour and how much of it each dab mixes in (wet mixing, 0 only smears).
    /// With `clone` it is a clone stamp or healing brush stroke instead.
    pub fn begin_smudge(&mut self, gpu: &Gpu, strength: f32, paint: [f32; 4], clone: Option<crate::clone::Source>) -> bool {
        self.ensure_active_full(gpu);
        let Some(i) = self.paint_index().filter(|_| !self.qm_on) else { return false };
        let layer = &self.layers[i];
        if !self.shows(i) || self.painting_mask() {
            return false;
        }
        let id = layer.id;
        self.pending.clear();
        let orig = Tex::layer(&gpu.device, "smudge undo", self.w, self.h, self.depth);
        let mut enc = gpu.encoder("begin smudge");
        gpu::copy_region(&mut enc, &layer.tex.texture, (0, 0), &orig.texture, (0, 0), self.w, self.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let tmp_size = 128;
        let tmp = Tex::layer(&gpu.device, "smudge dab", tmp_size, tmp_size, self.depth);
        let style = StrokeStyle::plain([0.0; 3], 0.0, false);
        let smudge = Smudge { orig, tmp, tmp_size, last: None, strength, paint, travel: 0.0, clone, tone: None };
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask: false, bounds: IRect::EMPTY, mask_full: false, smudge: Some(smudge), extra: None, dual: None });
        self.lapse_begin(gpu, Some((strength, paint, clone)));
        true
    }

    pub fn smudging(&self) -> bool {
        self.stroke.as_ref().is_some_and(|s| s.smudge.is_some())
    }

    /// The history name of the dab by dab stroke in progress.
    pub fn smudge_label(&self) -> &'static str {
        if let Some(t) = self.toning() {
            return t.label();
        }
        match self.stroke.as_ref().and_then(|s| s.smudge.as_ref()).and_then(|s| s.clone) {
            Some(c) if c.heal => "Healing brush",
            Some(_) => "Clone stamp",
            None => "Smudge",
        }
    }

    pub fn add_stamps(&mut self, gpu: &mut Gpu, stamps: &[StampInstance]) {
        if self.smudging() && self.toning().is_none() {
            self.lapse_smudge(stamps);
            self.smudge_stamps(gpu, stamps);
            return;
        }
        let Some(st) = self.stroke.as_mut() else { return };
        let start = self.pending.len();
        self.pending.extend_from_slice(stamps);
        if let Some((n, c)) = self.radial {
            crate::seltools::radial(&mut self.pending, start, n, c);
        }
        if self.wrap {
            crate::tile::wrap(&mut self.pending, start, self.w as f32, self.h as f32);
        }
        for s in &self.pending[start..] {
            st.bounds.add_circle(s.pos[0], s.pos[1], s.radius);
        }
        self.lapse_dabs(start);
    }

    /// The second tip's dabs of a dual brush, drained from `stamps`.
    pub fn add_second(&mut self, stamps: &mut Vec<StampInstance>) {
        let radial = self.radial;
        let wrap = self.wrap.then_some([self.w as f32, self.h as f32]);
        match self.stroke.as_mut().and_then(|s| s.dual.as_mut()) {
            Some(d) => {
                let start = d.add(stamps, radial, wrap);
                if let Some(l) = self.lapse.as_mut() {
                    l.second_dabs(&d.pending[start..]);
                }
            }
            None => stamps.clear(),
        }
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
        let wrap = self.wrap;
        // A dab, and in tile mode its twins across the edges.
        let mut twins: Vec<StampInstance> = Vec::new();
        for chunk in stamps.chunks(if wrap { 50 } else { 200 }) {
            let mut enc = gpu.encoder("smudge");
            for s in chunk {
                let delta = match sm.clone {
                    Some(c) => c.offset,
                    None => {
                        let Some(last) = sm.last.replace(s.pos) else { continue };
                        [s.pos[0] - last[0], s.pos[1] - last[1]]
                    }
                };
                let paint = crate::dynamics::wet_paint(sm.paint, &mut sm.travel, delta, s.radius);
                twins.clear();
                twins.push(*s);
                if wrap {
                    crate::tile::wrap(&mut twins, 0, self.w as f32, self.h as f32);
                }
                for s in &twins {
                    let mut dab = IRect::EMPTY;
                    dab.add_circle(s.pos[0], s.pos[1], s.radius);
                    let mut dab = dab.intersect(&full);
                    if let Some(b) = sel_bounds {
                        dab = dab.intersect(&b);
                    }
                    if dab.is_empty() || s.flow <= 0.0 {
                        continue;
                    }
                    // Room around the dab for the pixels it pulls in (a clone reads orig instead).
                    let reach = if sm.clone.is_some() { 2 } else { delta[0].abs().max(delta[1].abs()).ceil() as i32 + 2 };
                    let src = IRect::new(dab.x0 - reach, dab.y0 - reach, dab.x1 + reach, dab.y1 + reach);
                    let src = if wrap { src } else { src.intersect(&full) };
                    let need = src.w().max(src.h());
                    if need > sm.tmp_size {
                        sm.tmp_size = need.next_power_of_two().min(gpu.max_tex);
                        sm.tmp = Tex::layer(&gpu.device, "smudge dab", sm.tmp_size, sm.tmp_size, self.depth);
                    }
                    let (cw, ch) = (src.w().min(sm.tmp_size), src.h().min(sm.tmp_size));
                    let layer = &self.layers[i];
                    for (from, to, n) in crate::tile::pieces(IRect::new(src.x0, src.y0, src.x0 + cw as i32, src.y0 + ch as i32), self.w, self.h) {
                        gpu::copy_region(&mut enc, &layer.tex.texture, (from[0], from[1]), &sm.tmp.texture, (to[0], to[1]), n[0], n[1]);
                    }
                    let u = gpu::SmudgeUniform {
                        pos: s.pos,
                        delta,
                        radius: s.radius,
                        roundness: s.roundness.abs(),
                        angle: s.angle,
                        hardness: s.hardness.min(1.0),
                        strength: (s.flow * s.opacity * sm.strength).clamp(0.0, 1.0),
                        flags: (has_sel as u32) | ((lock as u32) << 1) | if sm.clone.is_some_and(|c| c.heal) { crate::clone::HEAL } else { 0 } | if wrap { crate::clone::WRAP } else { 0 },
                        origin: [src.x0, src.y0],
                        paint,
                        size: [cw as i32, ch as i32],
                        pad: [0; 2],
                    };
                    if sm.clone.is_some() {
                        let sel = self.sel.as_ref().map(|s| &s.tex.view);
                        crate::clone::dab(gpu, self.depth, &mut enc, &layer.tex.view, &sm.tmp.view, sel, &sm.orig.view, &u, [dab.x0 as u32, dab.y0 as u32, dab.w(), dab.h()]);
                        dirty = dirty.union(&dab);
                        continue;
                    }
                    let off = gpu.arena.push(&u);
                    let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
                    let bind = gpu.pair_bind::<gpu::SmudgeUniform>(&sm.tmp.view, sel);
                    let mut pass = gpu::load_pass(&mut enc, &layer.tex.view, "smudge");
                    pass.set_pipeline(&gpu.pipes(self.depth).smudge);
                    pass.set_bind_group(0, &bind, &[off]);
                    pass.set_scissor_rect(dab.x0 as u32, dab.y0 as u32, dab.w(), dab.h());
                    pass.draw(0..3, 0..1);
                    drop(pass);
                    dirty = dirty.union(&dab);
                }
            }
            gpu.submit(enc);
        }
        if !dirty.is_empty() {
            st.bounds = st.bounds.union(&dirty);
            self.mark_dirty(dirty);
        }
    }

    /// Ends a smudge stroke: the undo step keeps only what the stroke touched.
    fn end_smudge(&mut self, gpu: &mut Gpu, st: ActiveStroke, label: &'static str) {
        let Some(sm) = st.smudge else { return };
        let r = self.sel_clip(st.bounds.intersect(&self.full()));
        let Some(i) = self.index_of(st.layer) else { return };
        if r.is_empty() {
            return;
        }
        let tex = Tex::layer(&gpu.device, "undo", r.w(), r.h(), self.depth);
        let mut enc = gpu.encoder("smudge undo");
        gpu::copy_region(&mut enc, &sm.orig.texture, (r.x0 as u32, r.y0 as u32), &tex.texture, (0, 0), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(r);
        self.push_history(label, vec![Op::Pixels { layer: st.layer, x: r.x0 as u32, y: r.y0 as u32, tex, mask: false }]);
    }

    pub(super) fn flush_stamps(&mut self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder) {
        let dual = self.stroke.as_ref().and_then(|s| s.dual.as_ref());
        if self.pending.is_empty() && !dual.is_some_and(|d| d.waiting()) {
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
        let full = self.full();
        let Some(st) = self.stroke.as_mut() else { return };
        // A dual brush collects the first tip in a target of its own, wet edges the stroke.
        let extra = st.extra.as_ref();
        let whole = extra.and_then(|e| e.raw()).unwrap_or(&self.mask.view);
        let first = st.dual.as_ref().map_or(whole, |d| &d.first.view);
        if let Some(c) = extra {
            c.draw(gpu, enc, first, &self.stamp_buf, self.pending.len() as u32, r.intersect(&full));
        } else {
            let mut pass = gpu::load_pass(enc, first, "stamps");
            pass.set_pipeline(&gpu.stamp_pipeline);
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            pass.set_vertex_buffer(0, self.stamp_buf.slice(..));
            pass.draw(0..6, 0..self.pending.len() as u32);
        }
        if let Some(d) = st.dual.as_mut() {
            r = d.draw(gpu, enc, whole, r, full);
        }
        if let Some(e) = extra {
            r = e.finish(gpu, enc, &self.mask.view, r, full);
        }
        if let (Some(t), Some(i)) = (self.toning(), self.stroke.as_ref().and_then(|s| self.index_of(s.layer))) {
            t.draw(gpu, self.depth, enc, &self.layers[i].tex.view, self.sel_clip(r.intersect(&self.full())));
        }
        self.pending.clear();
        self.mark_dirty(r);
    }

    /// Drops the stroke in progress. A smudge or clone stroke has already changed the
    /// layer; it is put back from the copy taken at the start.
    pub fn cancel_stroke(&mut self) {
        if let Some(st) = self.stroke.take() {
            self.pending.clear();
            self.mark_dirty(st.bounds);
            self.lapse_ending(false);
        }
    }

    /// `cancel_stroke` that also restores what a smudge or clone stroke changed.
    pub fn cancel_stroke_gpu(&mut self, gpu: &Gpu) {
        let r = self.stroke.as_ref().map(|s| s.bounds.intersect(&self.full())).unwrap_or(IRect::EMPTY);
        let layer = self.stroke.as_ref().and_then(|s| self.index_of(s.layer));
        if let (Some(sm), Some(i)) = (self.stroke.as_ref().and_then(|s| s.smudge.as_ref()), layer) {
            if !r.is_empty() {
                let mut enc = gpu.encoder("cancel smudge");
                gpu::copy_region(&mut enc, &sm.orig.texture, (r.x0 as u32, r.y0 as u32), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
                gpu.queue.submit(std::iter::once(enc.finish()));
                self.layers[i].rev += 1;
            }
        }
        self.cancel_stroke();
    }

    pub(crate) fn sel_clip(&self, r: IRect) -> IRect {
        match &self.sel {
            Some(s) => r.intersect(&s.bounds),
            None => r,
        }
    }

    /// Bakes the stroke mask into its layer and records the undo step.
    pub fn end_stroke(&mut self, gpu: &mut Gpu, label: &'static str) {
        self.lapse_ending(true);
        self.commit_stroke(gpu, label);
        self.lapse_ending(false);
    }

    fn commit_stroke(&mut self, gpu: &mut Gpu, label: &'static str) {
        let mut enc = gpu.encoder("commit stroke");
        self.flush_stamps(gpu, &mut enc);
        let Some(st) = self.stroke.take() else {
            gpu.submit(enc);
            return;
        };
        if st.smudge.is_some() {
            gpu.submit(enc);
            self.end_smudge(gpu, st, label);
            return;
        }
        if st.layer == crate::quickmask::QM_LAYER {
            self.qm_end(gpu, enc, st, label);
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
        let on_mask = st.on_mask && layer.mask.is_some();
        let mut u = self.stroke_uniform(&st, layer, cflag::OUT_LAYER);
        u.origin = [r.x0, r.y0];
        if on_mask {
            u.flags |= cflag::LMASK;
        }
        let off = gpu.arena.push(&u);
        let lmask = if on_mask { layer.mask.as_ref().map(|m| &m.view) } else { None };
        let bind = self.comp_bind_for(gpu, &self.comp[0].view, &layer.tex.view, None, lmask, Some(&st));
        // The baked result only needs a target as large as the stroke.
        let (format, pipeline) = if on_mask { (gpu::SEL_FORMAT, &gpu.comp_pipeline_r8) } else { (self.depth.format(), &gpu.pipes(self.depth).comp) };
        let tmp = Tex::editable(&gpu.device, "commit", r.w(), r.h(), format);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "commit");
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let snap = self.snapshot_of(gpu, &mut enc, i, r, on_mask);
        let target = if on_mask { self.layers[i].mask.as_ref().unwrap() } else { &self.layers[i].tex };
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &target.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.mark_dirty(st.bounds);
        self.push_history(label, vec![snap]);
    }

    /// Fills (or erases) the whole selection, or the whole layer without one.
    pub fn apply_full(&mut self, gpu: &mut Gpu, style: StrokeStyle, label: &'static str) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.stroke_index().map(|i| &self.layers[i]) else { return };
        let bounds = self.sel_clip(self.full());
        let on_mask = self.painting_mask();
        self.stroke = Some(ActiveStroke { style, layer: layer.id, on_mask, bounds, mask_full: true, smudge: None, extra: None, dual: None });
        self.end_stroke(gpu, label);
    }

    /// Commits a coverage mask (0..1 per pixel, row major over `r`) in the given style.
    pub fn apply_mask(&mut self, gpu: &mut Gpu, r: IRect, coverage: &[f32], style: StrokeStyle, label: &'static str) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.stroke_index().map(|i| &self.layers[i]) else { return };
        let id = layer.id;
        let mut enc = gpu.encoder("mask upload");
        gpu::clear_pass(&mut enc, &self.mask.view, wgpu::Color::TRANSPARENT);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let halfs: Vec<u16> = coverage.iter().map(|&v| f32_to_f16(v)).collect();
        gpu.write_rgba(&self.mask.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h(), bytemuck::cast_slice(&halfs), 2);
        self.pending.clear();
        let on_mask = self.painting_mask();
        self.stroke = Some(ActiveStroke { style, layer: id, on_mask, bounds: r, mask_full: false, smudge: None, extra: None, dual: None });
        self.end_stroke(gpu, label);
    }

    pub(super) fn stroke_uniform(&self, st: &ActiveStroke, layer: &Layer, extra: u32) -> CompUniform {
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
        if st.extra.as_ref().is_some_and(|e| e.colors().is_some()) {
            flags |= cflag::STROKE_COLORS;
        }
        let mut c = st.style.color;
        if st.on_mask && layer.mask.is_some() {
            // Masks are grey: the colour's brightness is what gets painted.
            flags = (flags | cflag::STROKE_MASK) & !(cflag::STROKE | cflag::LOCK_ALPHA);
            let y = c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114;
            c = [y, y, y];
        }
        CompUniform {
            color: [c[0], c[1], c[2], 1.0],
            layer_opacity: layer.opacity,
            stroke_opacity: st.style.opacity,
            mode: layer.blend,
            flags,
            offset: [0, 0],
            origin: [0, 0],
            clip_off: [0, 0],
            pad: [0, 0],
        }
    }
}
