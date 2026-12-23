//! Pixels to and from the graphics card, the clipboard and shrinking layers to what is painted.

use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};
use super::{Canvas, IRect, Op};

pub(super) fn premul(c: [f32; 3], a: f32) -> wgpu::Color {
    wgpu::Color { r: (c[0] * a) as f64, g: (c[1] * a) as f64, b: (c[2] * a) as f64, a: a as f64 }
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

impl Canvas {
    /// Selection mask from the active layer's alpha (Ctrl+click on a thumbnail).
    pub fn alpha_mask(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        let px = self.read_layer(gpu, i);
        px.chunks_exact(4).map(|p| p[3]).collect()
    }

    /// Premultiplied pixels in the document's depth of the selection (or everything
    /// painted) on the active layer or the whole picture, with where they came from. None
    /// when there is nothing to copy.
    pub fn copy_pixels(&mut self, gpu: &mut Gpu, merged: bool) -> Option<(IRect, Vec<u8>)> {
        let (full, d) = (self.full(), self.depth);
        let n = d.bytes();
        let px = if merged {
            self.read_composite_raw(gpu)
        } else {
            self.read_raw(gpu, self.active)
        };
        let r = match &self.sel {
            Some(s) => s.bounds.intersect(&full),
            None => d.bounds(&px, self.w),
        };
        if r.is_empty() {
            return None;
        }
        let (w, rw) = (self.w as usize, r.w() as usize);
        let mut out = Vec::with_capacity(rw * r.h() as usize * n);
        for y in r.y0 as usize..r.y1 as usize {
            let row = &px[(y * w + r.x0 as usize) * n..(y * w + r.x1 as usize) * n];
            match &self.sel {
                Some(s) => {
                    let m = &s.mask[y * w + r.x0 as usize..y * w + r.x1 as usize];
                    for (p, &m) in row.chunks_exact(n).zip(m) {
                        if d != Depth::U8 {
                            let mut b = [0u8; 16];
                            d.put(&mut b, d.get(p).map(|v| v * m as f32 / 255.0));
                            out.extend_from_slice(&b[..n]);
                            continue;
                        }
                        out.extend(p.iter().map(|&v| ((v as u32 * m as u32 + 127) / 255) as u8));
                    }
                }
                None => out.extend_from_slice(row),
            }
        }
        Some((r, out))
    }

    /// A new layer above the active one holding premultiplied pixels with their top left
    /// corner at `at` (cut off at the canvas edges).
    pub fn paste_layer(&mut self, gpu: &Gpu, name: &str, w: u32, h: u32, premul: &[u8], at: [i32; 2]) {
        let n = self.depth.bytes();
        let i = self.add_in_slot(gpu, name);
        let dst = IRect::new(at[0], at[1], at[0] + w as i32, at[1] + h as i32).intersect(&self.full());
        if !dst.is_empty() {
            let (sx, sy) = ((dst.x0 - at[0]) as usize, (dst.y0 - at[1]) as usize);
            let mut buf = Vec::with_capacity((dst.w() * dst.h()) as usize * n);
            for row in 0..dst.h() as usize {
                let s = ((sy + row) * w as usize + sx) * n;
                buf.extend_from_slice(&premul[s..s + dst.w() as usize * n]);
            }
            gpu.write_raw(&self.layers[i].tex.texture, dst.x0 as u32, dst.y0 as u32, dst.w(), dst.h(), &buf);
        }
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Paste", vec![Op::Remove { id }]);
    }

    /// A layer's pixels as RGBA8, whatever the depth; a group or adjustment layer reads as
    /// empty (none of its own).
    pub fn read_layer(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        self.read_as(gpu, i, 4)
    }

    /// `read_layer` in the document's own depth.
    pub fn read_raw(&self, gpu: &Gpu, i: usize) -> Vec<u8> {
        self.read_as(gpu, i, self.depth.bytes())
    }

    /// `n` bytes a pixel: 4 or those of the document's depth.
    fn read_as(&self, gpu: &Gpu, i: usize, n: usize) -> Vec<u8> {
        let read = |t: &Tex| if n == 4 { gpu.read_rgba(&t.texture, 0, 0, t.w, t.h) } else { gpu.read_raw(&t.texture, 0, 0, t.w, t.h) };
        let l = &self.layers[i];
        if l.pixels() && self.is_full(i) {
            return read(&l.tex);
        }
        let mut out = vec![0u8; self.w as usize * self.h as usize * n];
        if !l.pixels() {
            return out;
        }
        // A shrunk layer: its paint, placed where it belongs.
        let small = read(&l.tex);
        let (ox, oy) = (l.origin[0] as usize, l.origin[1] as usize);
        let rw = l.tex.w as usize * n;
        for y in 0..l.tex.h as usize {
            let d = ((oy + y) * self.w as usize + ox) * n;
            out[d..d + rw].copy_from_slice(&small[y * rw..(y + 1) * rw]);
        }
        out
    }

    /// The layer's texture covers the whole document (groups count as whole).
    pub fn is_full(&self, i: usize) -> bool {
        let l = &self.layers[i];
        !l.pixels() || (l.origin == [0, 0] && l.tex.w == self.w && l.tex.h == self.h)
    }

    /// Gives a shrunk layer its document-sized texture back, before anything edits it.
    pub fn ensure_full(&mut self, gpu: &Gpu, i: usize) {
        if i >= self.layers.len() || self.is_full(i) {
            return;
        }
        let full = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        let l = &self.layers[i];
        let mut enc = gpu.encoder("layer back to full size");
        gpu::clear_pass(&mut enc, &full.view, wgpu::Color::TRANSPARENT);
        gpu::copy_region(&mut enc, &l.tex.texture, (0, 0), &full.texture, (l.origin[0] as u32, l.origin[1] as u32), l.tex.w, l.tex.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        let l = &mut self.layers[i];
        l.tex = full;
        l.origin = [0, 0];
        l.seen_rev = l.rev;
    }

    /// The layer being painted on is always whole.
    pub fn ensure_active_full(&mut self, gpu: &Gpu) {
        if self.layers.get(self.active).is_some_and(|l| l.pixels()) {
            self.ensure_full(gpu, self.active);
        }
    }

    /// Layer `i` was merged into: it is plain pixels now, as part of the last step.
    pub(super) fn drop_source(&mut self, i: usize) {
        let Some(source) = self.layers[i].source.take() else { return };
        let op = Op::Source { id: self.layers[i].id, source: Some(source), tex: None };
        if let Some(e) = self.undo.last_mut() {
            e.ops.push(op);
        }
    }

    pub fn ensure_all_full(&mut self, gpu: &Gpu) {
        for i in 0..self.layers.len() {
            self.ensure_full(gpu, i);
        }
    }

    /// A layer that may be shrunk: pixels without a mask, not the one being worked on,
    /// changed since it was last looked at.
    fn may_shrink(&self, i: usize) -> bool {
        let l = &self.layers[i];
        l.pixels() && l.mask.is_none() && l.seen_rev != l.rev && Some(i) != self.paint_index() && self.preview != Some(l.id)
    }

    /// Whether `compact_idle` has work to do.
    pub fn shrink_pending(&self) -> bool {
        (0..self.layers.len()).any(|i| self.may_shrink(i))
    }

    /// Shrinks one idle layer to the box around its paint (it reads the layer back, so
    /// it runs only while nothing else happens). Returns true when it looked at one.
    pub fn compact_idle(&mut self, gpu: &Gpu) -> bool {
        if self.stroke.is_some() || self.xform.is_some() || self.preview.is_some() || self.move_offset.is_some() || self.grad.is_some() {
            return false;
        }
        let Some(i) = (0..self.layers.len()).find(|&i| self.may_shrink(i)) else { return false };
        self.layers[i].seen_rev = self.layers[i].rev;
        if !self.is_full(i) {
            return true;
        }
        let px = gpu.read_raw(&self.layers[i].tex.texture, 0, 0, self.w, self.h);
        let b = self.depth.bounds(&px, self.w);
        drop(px);
        // Worth it only when a good part of the layer is empty.
        let (full, area) = ((self.w * self.h) as u64, b.w() as u64 * b.h() as u64);
        if !b.is_empty() && area * 10 > full * 7 {
            return true;
        }
        let (x, y, w, h) = if b.is_empty() { (0, 0, 1, 1) } else { (b.x0, b.y0, b.w(), b.h()) };
        let small = Tex::layer(&gpu.device, "layer", w, h, self.depth);
        if !b.is_empty() {
            let mut enc = gpu.encoder("shrink layer");
            gpu::copy_region(&mut enc, &self.layers[i].tex.texture, (x as u32, y as u32), &small.texture, (0, 0), w, h);
            gpu.queue.submit(std::iter::once(enc.finish()));
        }
        let l = &mut self.layers[i];
        l.tex = small;
        l.origin = [x, y];
        true
    }

    pub fn read_composite(&mut self, gpu: &mut Gpu) -> Vec<u8> {
        self.settle(gpu);
        gpu.read_rgba(&self.comp[self.final_idx].texture, 0, 0, self.w, self.h)
    }

    /// `read_composite` in the document's own depth.
    pub fn read_composite_raw(&mut self, gpu: &mut Gpu) -> Vec<u8> {
        self.settle(gpu);
        gpu.read_raw(&self.comp[self.final_idx].texture, 0, 0, self.w, self.h)
    }

    /// Straight (not premultiplied) colour under a document pixel.
    pub fn pick(&mut self, gpu: &mut Gpu, x: i32, y: i32, merged: bool) -> Option<[f32; 4]> {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return None;
        }
        self.ensure_active_full(gpu);
        let px = if merged {
            self.settle(gpu);
            gpu.read_raw(&self.comp[self.final_idx].texture, x as u32, y as u32, 1, 1)
        } else {
            let l = self.layers.get(self.active).filter(|l| l.pixels())?;
            gpu.read_raw(&l.tex.texture, x as u32, y as u32, 1, 1)
        };
        let [r, g, b, a] = self.depth.get(&px);
        if a <= 0.0 {
            return Some([0.0, 0.0, 0.0, 0.0]);
        }
        Some([(r / a).min(1.0), (g / a).min(1.0), (b / a).min(1.0), a])
    }
}
