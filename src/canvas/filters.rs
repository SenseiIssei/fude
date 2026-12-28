//! Filters with their preview, channel tables, liquify and gradients.

use crate::gpu::{self, FilterUniform, Gpu, Tex};
use super::{Canvas, Filter, Gradient};

impl Canvas {
    fn filter_pass(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, u: FilterUniform, src: &wgpu::TextureView, orig: &wgpu::TextureView, dst: &wgpu::TextureView) {
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("filter"),
            layout: &gpu.layouts.filter,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gpu.arena.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<FilterUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(orig) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(sel) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(self.lut.as_ref().map(|t| &t.view).unwrap_or(&gpu.white.view)) },
            ],
        });
        let mut pass = gpu::load_pass(enc, dst, "filter");
        pass.set_pipeline(if u.mode == 16 { gpu.rich_filter(self.depth) } else { &gpu.pipes(self.depth).filter });
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    /// Renders the filtered active layer into scratch and shows it in place of the layer.
    pub fn preview_filter(&mut self, gpu: &mut Gpu, f: Filter) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.paint_index().map(|i| &self.layers[i]) else { return };
        let id = layer.id;
        let has_sel = if self.sel.is_some() { 1 } else { 0 };
        let mut enc = gpu.encoder("filter");
        let base = FilterUniform { params: [0.0; 4], mode: 0, flags: has_sel, radius: 0, dir: 0 };
        if matches!(f, Filter::Blur { .. } | Filter::Unsharp { .. }) && self.tmp.is_none() {
            self.tmp = Some(Tex::layer(&gpu.device, "blur tmp", self.w, self.h, self.depth));
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "filter preview", self.w, self.h, self.depth));
        }
        let scratch = &self.scratch.as_ref().unwrap().view;
        let lv = &self.layers[self.active].tex.view;
        match f {
            Filter::Blur { radius } => {
                let tmp = self.tmp.as_ref().unwrap();
                let h = FilterUniform { mode: 4, radius, dir: 0, flags: 0, ..base };
                let v = FilterUniform { mode: 4, radius, dir: 1, ..base };
                self.filter_pass(gpu, &mut enc, h, lv, lv, &tmp.view);
                self.filter_pass(gpu, &mut enc, v, &tmp.view, lv, scratch);
            }
            Filter::Unsharp { radius, amount, threshold } => {
                // Blur into scratch, then sharpen against it into tmp and copy back.
                let tmp = self.tmp.as_ref().unwrap();
                let plain = FilterUniform { flags: 0, ..base };
                self.filter_pass(gpu, &mut enc, FilterUniform { mode: 4, radius, dir: 0, ..plain }, lv, lv, &tmp.view);
                self.filter_pass(gpu, &mut enc, FilterUniform { mode: 4, radius, dir: 1, ..plain }, &tmp.view, lv, scratch);
                let u = FilterUniform { mode: 12, params: [0.0, amount, threshold, 0.0], ..base };
                self.filter_pass(gpu, &mut enc, u, scratch, lv, &tmp.view);
                let s = self.scratch.as_ref().unwrap();
                gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &s.texture, (0, 0), self.w, self.h);
            }
            other => {
                let u = match other {
                    Filter::HueSat { hue, sat, light } => FilterUniform { mode: 0, params: [hue, sat, light, 0.0], ..base },
                    Filter::BrightContrast { bright, contrast } => FilterUniform { mode: 1, params: [bright, contrast, 0.0, 0.0], ..base },
                    Filter::Invert => FilterUniform { mode: 2, ..base },
                    Filter::Desaturate => FilterUniform { mode: 3, ..base },
                    Filter::FlipH => FilterUniform { mode: 5, ..base },
                    Filter::FlipV => FilterUniform { mode: 6, ..base },
                    Filter::Posterize { levels } => FilterUniform { mode: 7, params: [levels, 0.0, 0.0, 0.0], ..base },
                    Filter::Sharpen { amount } => FilterUniform { mode: 8, params: [amount, 0.0, 0.0, 0.0], ..base },
                    Filter::Lut { keep } => FilterUniform { mode: 9, params: [keep as u8 as f32, 0.0, 0.0, 0.0], ..base },
                    Filter::MotionBlur { angle, distance } => {
                        let (s, c) = angle.to_radians().sin_cos();
                        FilterUniform { mode: 10, params: [c, s, distance, 0.0], ..base }
                    }
                    Filter::Noise { amount, mono, seed } => FilterUniform { mode: 11, params: [amount, mono as u32 as f32, seed, 0.0], ..base },
                    Filter::Pixelate { size } => FilterUniform { mode: 13, params: [size, 0.0, 0.0, 0.0], ..base },
                    Filter::GradientMap { steps } => FilterUniform { mode: 14, params: [steps as u8 as f32, 0.0, 0.0, 0.0], ..base },
                    Filter::Rich { shade } => FilterUniform { mode: 16, params: [shade as f32, 0.0, 0.0, 0.0], ..base },
                    Filter::Liquify { cell } => FilterUniform { mode: 15, params: [cell, 0.0, 0.0, 0.0], ..base },
                    Filter::Blur { .. } | Filter::Unsharp { .. } => unreachable!(),
                };
                self.filter_pass(gpu, &mut enc, u, lv, lv, scratch);
            }
        }
        gpu.submit(enc);
        self.preview = Some(id);
        self.full_dirty = true;
    }

    pub fn apply_preview(&mut self, gpu: &mut Gpu, label: &'static str) {
        let Some(id) = self.preview.take() else { return };
        self.tmp = None;
        self.lut = None;
        let Some(scratch) = self.scratch.take() else { return };
        let Some(i) = self.index_of(id) else { return };
        let full = self.full();
        let mut enc = gpu.encoder("apply filter");
        let snap = self.snapshot(gpu, &mut enc, i, full);
        gpu::copy_region(&mut enc, &scratch.texture, (0, 0), &self.layers[i].tex.texture, (0, 0), self.w, self.h);
        gpu.submit(enc);
        drop(scratch);
        self.layers[i].rev += 1;
        self.full_dirty = true;
        self.push_history(label, vec![snap]);
    }

    pub fn cancel_preview(&mut self) {
        self.lut = None;
        if self.preview.take().is_some() {
            self.tmp = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }

    /// Writes part of the liquify grid (`gw` x `gh` points, RG32F) to the table slot,
    /// which holds it until the preview is applied or cancelled.
    pub fn set_liquify(&mut self, gpu: &Gpu, gw: u32, gh: u32, x: u32, y: u32, w: u32, h: u32, bytes: &[u8]) {
        if self.lut.as_ref().is_none_or(|t| (t.w, t.h) != (gw, gh) || t.format != wgpu::TextureFormat::Rg32Float) {
            self.lut = Some(Tex::new(&gpu.device, "liquify grid", gw, gh, wgpu::TextureFormat::Rg32Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST));
        }
        if let Some(t) = &self.lut {
            gpu.write_rgba(&t.texture, x, y, w, h, bytes, 8);
        }
    }

    /// Sets the 256 entry RGBA table that `Filter::Lut` applies (1 KB on the GPU at 8 bit).
    pub fn set_lut(&mut self, gpu: &Gpu, rgba: &[f32]) {
        if self.lut.as_ref().is_none_or(|t| (t.w, t.h) != (256, 1) || t.format != self.depth.format()) {
            self.lut = Some(Tex::layer(&gpu.device, "lut", 256, 1, self.depth));
        }
        if let Some(t) = &self.lut {
            gpu.write_raw(&t.texture, 0, 0, 256, 1, &self.depth.pack(rgba));
        }
    }

    /// Puts an adjustment's table or settings where the filters read them.
    pub fn set_adjust_lut(&mut self, gpu: &Gpu, a: &crate::adjust::Adjust) {
        self.lut = Some(a.upload(gpu, self.depth, self.lut.take()));
    }

    pub fn apply_filter(&mut self, gpu: &mut Gpu, f: Filter, label: &'static str) {
        self.preview_filter(gpu, f);
        self.apply_preview(gpu, label);
    }

    /// Shows a gradient over the active layer (redrawn once per frame while dragging).
    pub fn set_gradient(&mut self, gpu: &Gpu, g: Gradient) {
        self.ensure_active_full(gpu);
        let Some(layer) = self.paint_index().map(|i| &self.layers[i]) else { return };
        if self.xform.is_some() || self.stroke.is_some() {
            return;
        }
        if self.scratch.is_none() {
            self.scratch = Some(Tex::layer(&gpu.device, "gradient preview", self.w, self.h, self.depth));
        }
        self.preview = Some(layer.id);
        self.grad = Some(g);
        self.grad_due = true;
        self.full_dirty = true;
    }

    pub(super) fn draw_gradient(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.grad_due = false;
        let (Some(g), Some(scratch), Some(id)) = (self.grad, &self.scratch, self.preview) else { return };
        let Some(layer) = self.layers.iter().find(|l| l.id == id) else { return };
        let pm = |c: [f32; 4]| [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
        let u = gpu::GradientUniform {
            a: g.a,
            b: g.b,
            c0: pm(g.c0),
            c1: pm(g.c1),
            radial: g.radial as u32,
            flags: (self.sel.is_some() as u32) | ((layer.lock_alpha as u32) << 1),
            opacity: g.opacity,
            pad: 0,
        };
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let bind = gpu.pair_bind::<gpu::GradientUniform>(&layer.tex.view, sel);
        let mut pass = gpu::load_pass(enc, &scratch.view, "gradient");
        pass.set_pipeline(&gpu.pipes(self.depth).gradient);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }

    pub fn apply_gradient(&mut self, gpu: &mut Gpu) {
        if self.grad_due {
            let mut enc = gpu.encoder("gradient");
            self.draw_gradient(gpu, &mut enc);
            gpu.submit(enc);
        }
        if self.grad.take().is_none() {
            return;
        }
        let Some(id) = self.preview.take() else { return };
        self.full_dirty = true;
        let Some(scratch) = self.scratch.take() else { return };
        let Some(i) = self.index_of(id) else { return };
        let r = self.sel_clip(self.full());
        if r.is_empty() {
            return;
        }
        let mut enc = gpu.encoder("apply gradient");
        let snap = self.snapshot(gpu, &mut enc, i, r);
        gpu::copy_region(&mut enc, &scratch.texture, (r.x0 as u32, r.y0 as u32), &self.layers[i].tex.texture, (r.x0 as u32, r.y0 as u32), r.w(), r.h());
        gpu.submit(enc);
        self.layers[i].rev += 1;
        self.push_history("Gradient", vec![snap]);
    }

    pub fn cancel_gradient(&mut self) {
        self.grad_due = false;
        if self.grad.take().is_some() {
            self.preview = None;
            self.scratch = None;
            self.full_dirty = true;
        }
    }
}
