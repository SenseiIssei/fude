//! Document size: image size, canvas size, turning and mirroring.

use crate::aids::Follow;
use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};
use super::{Canvas, IRect, Op};

/// A copy of `src` for a document of another size: moved by `offset`, or scaled without one.
fn resized(gpu: &mut Gpu, src: &Tex, w: u32, h: u32, offset: Option<[i32; 2]>, way: super::Sampling) -> Tex {
    let (ow, oh) = (src.w, src.h);
    let depth = Depth::of(src.format);
    let tex = Tex::layer(&gpu.device, "layer", w, h, depth);
    let mut enc = gpu.encoder("resize");
    match offset {
        Some([dx, dy]) => {
            gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::TRANSPARENT);
            let dst = IRect::new(dx, dy, dx + ow as i32, dy + oh as i32).intersect(&IRect::full(w, h));
            if !dst.is_empty() {
                let s = (dst.x0 - dx, dst.y0 - dy);
                gpu::copy_region(&mut enc, &src.texture, (s.0 as u32, s.1 as u32), &tex.texture, (dst.x0 as u32, dst.y0 as u32), dst.w(), dst.h());
            }
        }
        None => {
            let mut u = gpu::XformUniform::affine(
                [ow as f32 / w as f32, 0.0, 0.0, oh as f32 / h as f32],
                [w as f32 * 0.5, h as f32 * 0.5],
                [ow as f32, oh as f32],
                false,
            );
            (u.way, u.open) = (way as u32, (depth == Depth::F32) as u32);
            let off = gpu.arena.push(&u);
            let view = &src.view;
            let bind = gpu.pair_bind::<gpu::XformUniform>(view, view);
            let mut pass = gpu::load_pass(&mut enc, &tex.view, "scale");
            pass.set_pipeline(&gpu.pipes(depth).xform);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
    }
    gpu.submit(enc);
    tex
}

impl Canvas {
    /// New document size: rebuilds the size bound working textures and drops anything
    /// tied to the old pixels (selection, previews).
    pub(super) fn set_size(&mut self, gpu: &Gpu, w: u32, h: u32) {
        self.w = w;
        self.h = h;
        self.sel = None;
        (self.qm_on, self.qm_blank) = (false, false);
        // Fill layers have no pixels whose change would tell their effects to follow.
        self.layers.iter_mut().filter_map(|l| l.style.as_mut()).for_each(|s| s.free());
        self.mask = Tex::new(
            &gpu.device,
            "stroke mask",
            w,
            h,
            gpu::MASK_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
        );
        self.renew_working(gpu);
    }

    /// Makes the composites anew after the size or bit depth changed and drops previews.
    pub(crate) fn renew_working(&mut self, gpu: &Gpu) {
        let (d, w, h) = (&gpu.device, self.w, self.h);
        self.comp = [Tex::layer(d, "composite a", w, h, self.depth), Tex::layer(d, "composite b", w, h, self.depth)];
        self.group_comp.clear();
        self.final_idx = 0;
        self.comp_n = usize::MAX;
        self.scratch = None;
        self.fx_job = None;
        self.fx_tmp.take();
        self.before = None;
        self.lut = None;
        self.film = None;
        self.xform = None;
        self.xform_due = false;
        self.grad = None;
        self.grad_due = false;
        self.preview = None;
        self.move_offset = None;
        self.dirty = None;
        self.full_dirty = true;
    }

    /// Changes the document size for every layer as one history step. `offset` is where the
    /// old top left corner lands (canvas size, crop); `None` scales the pixels instead.
    pub fn resize(&mut self, gpu: &mut Gpu, w: u32, h: u32, offset: Option<[i32; 2]>, label: &'static str) {
        self.ensure_all_full(gpu);
        if (w, h) == (self.w, self.h) && offset.is_none_or(|o| o == [0, 0]) {
            return;
        }
        let (ow, oh) = (self.w, self.h);
        let way = self.sampling;
        let depth = self.depth;
        let frames = self.anim_map(gpu, None, w, &mut |gpu, px| {
            let src = Tex::layer(&gpu.device, "layer", ow, oh, depth);
            gpu.write_raw(&src.texture, 0, 0, ow, oh, &px);
            let tex = resized(gpu, &src, w, h, offset, way);
            gpu.read_raw(&tex.texture, 0, 0, w, h)
        });
        let grey = |src: &[u8]| match offset {
            Some([dx, dy]) => {
                let mut out = vec![0u8; (w * h) as usize];
                for y in 0..h as i32 {
                    let sy = y - dy;
                    if sy < 0 || sy >= oh as i32 {
                        continue;
                    }
                    for x in 0..w as i32 {
                        let sx = x - dx;
                        if sx >= 0 && sx < ow as i32 {
                            out[(y as u32 * w + x as u32) as usize] = src[(sy as u32 * ow + sx as u32) as usize];
                        }
                    }
                }
                out
            }
            None if way == super::Sampling::Nearest => {
                let at = |k: usize, n: u32, o: u32| ((k as f32 + 0.5) * o as f32 / n as f32) as usize;
                (0..w as usize * h as usize).map(|k| src[at(k / w as usize, h, oh) * ow as usize + at(k % w as usize, w, ow)]).collect()
            }
            None => crate::raster::resample_gray(src, ow, oh, w, h),
        };
        self.anim_map_rest([w, h], &grey, &|m| m.resized([w as f32 / ow as f32, h as f32 / oh as f32], offset.map(|o| o.map(|v| v as f32))));
        let mut old = Vec::with_capacity(self.layers.len());
        for i in 0..self.layers.len() {
            if !self.layers[i].pixels() {
                continue;
            }
            let tex = resized(gpu, &self.layers[i].tex, w, h, offset, way);
            let l = &mut self.layers[i];
            old.push((l.id, std::mem::replace(&mut l.tex, tex)));
            l.rev += 1;
        }
        // Masks: one byte per pixel, resized on the CPU.
        let saved = self.map_saved(grey);
        let mut old_masks = Vec::new();
        for i in 0..self.layers.len() {
            let Some(src) = self.read_mask(gpu, i) else { continue };
            let px = grey(&src);
            let tex = Tex::mask(&gpu.device, "layer mask", w, h);
            gpu.write_rgba(&tex.texture, 0, 0, w, h, &px, 1);
            let l = &mut self.layers[i];
            if let Some(m) = l.mask.replace(tex) {
                old_masks.push((l.id, m));
            }
        }
        // The selection goes first, so undo brings it back once the size is right again.
        let mut ops: Vec<Op> = self.sel_op(None).into_iter().collect();
        self.set_size(gpu, w, h);
        ops.push(Op::Resize { w: ow, h: oh, texs: old, masks: old_masks });
        ops.extend(saved);
        ops.extend(frames);
        if offset.is_none() {
            let k = ((w as f32 * h as f32) / (ow as f32 * oh as f32)).sqrt();
            ops.extend(self.scale_styles(k));
            ops.extend(self.scale_fills(gpu, k));
        }
        let (kx, ky) = (w as f32 / ow as f32, h as f32 / oh as f32);
        if let Some([dx, dy]) = offset {
            ops.extend(self.shift_fills(gpu, [dx as f32, dy as f32]));
        }
        ops.extend(self.map_assists(&|p| offset.map_or([p[0] * kx, p[1] * ky], |o| [p[0] + o[0] as f32, p[1] + o[1] as f32])));
        ops.push(self.follow_aids(offset.map_or(Follow::scale([ow, oh], [w, h]), Follow::shift)));
        ops.extend(match offset {
            Some([dx, dy]) => self.map_sources(gpu, IRect::full(ow, oh), |_| true, &|p| [p[0] + dx as f32, p[1] + dy as f32], None),
            None => self.map_sources(gpu, IRect::full(ow, oh), |_| true, &|p| [p[0] * kx, p[1] * ky], Some((kx * ky).sqrt())),
        });
        self.push_history(label, ops);
    }

    /// Turns or mirrors the whole picture, every layer, as one history step.
    /// `how`: 1 quarter turn clockwise, 2 half turn, 3 quarter turn anticlockwise,
    /// 4 mirror left to right, 5 mirror top to bottom.
    pub fn reorient(&mut self, gpu: &mut Gpu, how: u8, label: &'static str) {
        self.ensure_all_full(gpu);
        let (ow, oh) = (self.w as usize, self.h as usize);
        let (nw, nh) = if how == 1 || how == 3 { (oh, ow) } else { (ow, oh) };
        let mut old = Vec::with_capacity(self.layers.len());
        // One layer at a time on the CPU: exact, and only one layer's pixels held at once.
        let n = self.depth.bytes();
        let mut out = vec![0u8; nw * nh * n];
        let turn = |px: &[u8], out: &mut [u8]| {
            for y in 0..oh {
                let row = &px[y * ow * n..(y + 1) * ow * n];
                for x in 0..ow {
                    let (nx, ny) = match how {
                        1 => (oh - 1 - y, x),
                        2 => (ow - 1 - x, oh - 1 - y),
                        3 => (y, ow - 1 - x),
                        4 => (ow - 1 - x, y),
                        _ => (x, oh - 1 - y),
                    };
                    let d = (ny * nw + nx) * n;
                    out[d..d + n].copy_from_slice(&row[x * n..x * n + n]);
                }
            }
        };
        let frames = self.anim_map(gpu, None, nw as u32, &mut |_, px| {
            let mut o = vec![0u8; nw * nh * n];
            turn(&px, &mut o);
            o
        });
        let turn_grey = |src: &[u8]| {
            let mut m = vec![0u8; nw * nh];
            for y in 0..oh {
                for x in 0..ow {
                    let (nx, ny) = match how {
                        1 => (oh - 1 - y, x),
                        2 => (ow - 1 - x, oh - 1 - y),
                        3 => (y, ow - 1 - x),
                        4 => (ow - 1 - x, y),
                        _ => (x, oh - 1 - y),
                    };
                    m[ny * nw + nx] = src[y * ow + x];
                }
            }
            m
        };
        self.anim_map_rest([nw as u32, nh as u32], &turn_grey, &|m| m.turned(how as u32, ow as f32, oh as f32));
        for i in 0..self.layers.len() {
            if !self.layers[i].pixels() {
                continue;
            }
            let px = self.read_raw(gpu, i);
            turn(&px, &mut out);
            let tex = Tex::layer(&gpu.device, "layer", nw as u32, nh as u32, self.depth);
            gpu.write_raw(&tex.texture, 0, 0, nw as u32, nh as u32, &out);
            let l = &mut self.layers[i];
            old.push((l.id, std::mem::replace(&mut l.tex, tex)));
            l.rev += 1;
        }
        drop(out);
        let mut old_masks = Vec::new();
        let saved = self.map_saved(turn_grey);
        for i in 0..self.layers.len() {
            let Some(src) = self.read_mask(gpu, i) else { continue };
            let m = turn_grey(&src);
            let tex = Tex::mask(&gpu.device, "layer mask", nw as u32, nh as u32);
            gpu.write_rgba(&tex.texture, 0, 0, nw as u32, nh as u32, &m, 1);
            let l = &mut self.layers[i];
            if let Some(old) = l.mask.replace(tex) {
                old_masks.push((l.id, old));
            }
        }
        let mut ops: Vec<Op> = self.sel_op(None).into_iter().collect();
        self.set_size(gpu, nw as u32, nh as u32);
        ops.push(Op::Resize { w: ow as u32, h: oh as u32, texs: old, masks: old_masks });
        ops.extend(saved);
        ops.extend(frames);
        ops.extend(self.turn_fills(gpu, how, ow as f32, oh as f32));
        let (fw, fh) = (ow as f32, oh as f32);
        let turn = |p: [f32; 2]| match how {
            1 => [fh - p[1], p[0]],
            2 => [fw - p[0], fh - p[1]],
            3 => [p[1], fw - p[0]],
            4 => [fw - p[0], p[1]],
            _ => [p[0], fh - p[1]],
        };
        ops.extend(self.map_sources(gpu, IRect::full(ow as u32, oh as u32), |_| true, &turn, None));
        ops.extend(self.map_assists(&turn));
        ops.push(self.follow_aids(Follow::turn(how, ow as u32, oh as u32)));
        self.push_history(label, ops);
    }
}
