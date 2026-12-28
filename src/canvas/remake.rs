//! Gives the whole document other pixels at another size: seams taken out, or a turned or
//! perspective crop. Every layer, mask, saved selection and frame goes the same way.

use super::{Canvas, IRect, Op};
use crate::aids::Follow;
use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};

/// How a document is remade.
pub struct Remake<'a> {
    pub w: u32,
    pub h: u32,
    pub label: &'static str,
    /// A whole layer at the old size to one at the new size.
    pub pixels: &'a mut dyn FnMut(&mut Gpu, &Tex) -> Tex,
    /// The same for a mask, one byte a pixel.
    pub mask: &'a dyn Fn(&[u8]) -> Vec<u8>,
    /// Where a point goes, for shapes, placed files and drawing assistants.
    pub point: &'a dyn Fn([f32; 2]) -> [f32; 2],
    pub follow: Follow,
}

impl Canvas {
    pub fn remake(&mut self, gpu: &mut Gpu, r: Remake) {
        self.ensure_all_full(gpu);
        let (ow, oh, w, h) = (self.w, self.h, r.w, r.h);
        let pixels = r.pixels;
        let depth = self.depth;
        let frames = self.anim_map(gpu, None, w, &mut |gpu, px| {
            let src = Tex::layer(&gpu.device, "layer", ow, oh, depth);
            gpu.write_raw(&src.texture, 0, 0, ow, oh, &px);
            let tex = pixels(gpu, &src);
            gpu.read_raw(&tex.texture, 0, 0, w, h)
        });
        self.anim_map_rest([w, h], r.mask, &|m| m.mapped(r.point));
        let mut old = Vec::with_capacity(self.layers.len());
        for i in 0..self.layers.len() {
            if self.layers[i].pixels() {
                let tex = pixels(gpu, &self.layers[i].tex);
                let l = &mut self.layers[i];
                old.push((l.id, std::mem::replace(&mut l.tex, tex)));
                l.rev += 1;
            }
        }
        let saved = self.map_saved(r.mask);
        let mut masks = Vec::new();
        for i in 0..self.layers.len() {
            let Some(src) = self.read_mask(gpu, i) else { continue };
            let tex = Tex::mask(&gpu.device, "layer mask", w, h);
            gpu.write_rgba(&tex.texture, 0, 0, w, h, &(r.mask)(&src), 1);
            let l = &mut self.layers[i];
            if let Some(m) = l.mask.replace(tex) {
                masks.push((l.id, m));
            }
        }
        // The selection goes first, so undo brings it back once the size is right again.
        let mut ops: Vec<Op> = self.sel_op(None).into_iter().collect();
        self.set_size(gpu, w, h);
        ops.push(Op::Resize { w: ow, h: oh, texs: old, masks });
        ops.extend(saved);
        ops.extend(frames);
        ops.extend(self.map_assists(r.point));
        ops.push(self.follow_aids(r.follow));
        ops.extend(self.map_sources(gpu, IRect::full(ow, oh), |_| true, r.point, None));
        self.push_history(r.label, ops);
    }

    /// The picture inside a quad of the document (top left, top right, bottom right, bottom
    /// left), pulled straight to `w` x `h`.
    pub fn crop_quad(&mut self, gpu: &mut Gpu, quad: [[f32; 2]; 4], w: u32, h: u32, label: &'static str) -> bool {
        let to_doc = super::homography(quad);
        let Some(back) = super::invert3(to_doc) else { return false };
        let (ow, oh, fw, fh) = (self.w as f32, self.h as f32, w as f32, h as f32);
        let (way, nearest) = (self.sampling as u32, self.sampling == super::Sampling::Nearest);
        // From a pixel of the new picture to the old one's unit square, rows.
        let m = to_doc;
        let row = |k: usize, by: f32| [m[k * 3] / fw / by, m[k * 3 + 1] / fh / by, m[k * 3 + 2] / by, 0.0];
        let hinv = [row(0, ow), row(1, oh), row(2, 1.0)];
        let mut pixels = |gpu: &mut Gpu, src: &Tex| {
            let depth = Depth::of(src.format);
            let tex = Tex::layer(&gpu.device, "layer", w, h, depth);
            let mut u = gpu::XformUniform::affine([1.0, 0.0, 0.0, 1.0], [0.0; 2], [ow, oh], false);
            (u.mode, u.hinv, u.way, u.open) = (1, hinv, way, (depth == Depth::F32) as u32);
            let mut enc = gpu.encoder("crop");
            let off = gpu.arena.push(&u);
            let bind = gpu.pair_bind::<gpu::XformUniform>(&src.view, &src.view);
            {
                let mut pass = gpu::load_pass(&mut enc, &tex.view, "crop");
                pass.set_pipeline(&gpu.pipes(depth).xform);
                pass.set_bind_group(0, &bind, &[off]);
                pass.draw(0..3, 0..1);
            }
            gpu.submit(enc);
            tex
        };
        let mask = |src: &[u8]| -> Vec<u8> {
            (0..w as usize * h as usize)
                .map(|k| {
                    let uv = [((k % w as usize) as f32 + 0.5) / fw, ((k / w as usize) as f32 + 0.5) / fh];
                    let p = super::apply3(&to_doc, uv);
                    let p = if nearest { p.map(|v| v.floor() + 0.5) } else { p };
                    (crate::selmath::at(src, ow as i32, oh as i32, p) + 0.5) as u8
                })
                .collect()
        };
        let point = |p: [f32; 2]| {
            let q = super::apply3(&back, p);
            [q[0] * fw, q[1] * fh]
        };
        // Guides stay level: they go along with the middle of the crop.
        let mid = super::apply3(&to_doc, [0.5, 0.5]);
        let follow = Follow::shift([(fw * 0.5 - mid[0]).round() as i32, (fh * 0.5 - mid[1]).round() as i32]);
        self.remake(gpu, Remake { w, h, label, pixels: &mut pixels, mask: &mask, point: &point, follow });
        true
    }
}
