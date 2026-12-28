//! Quick mask (Q): the selection shown as a red film that the brush paints on. Strokes
//! go straight into the selection texture, so there is no buffer besides the selection
//! itself; one small pass draws the film over the canvas.

use crate::canvas::{ActiveStroke, Canvas, IRect, Op, Selection, StrokeStyle};
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex, ViewUniform};

/// Stands for the selection where a stroke names its layer.
pub const QM_LAYER: u64 = u64::MAX;

/// The film's pipeline, made the first time quick mask is used.
pub struct QmPipe {
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct QmUniform {
    view: ViewUniform,
    stroke: [f32; 4],
}

impl QmPipe {
    fn new(gpu: &Gpu) -> Self {
        let d = &gpu.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("quick mask"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/quickmask.wgsl").into()),
        });
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("quick mask"),
            entries: &[
                gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                gpu::tex_entry(1, true),
                gpu::tex_entry(2, true),
            ],
        });
        let blend = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        let pipe = gpu::fullscreen_pipeline(d, "quick mask", &module, &[Some(&layout)], gpu.config.format, blend);
        Self { pipe, layout }
    }

    pub fn pipeline(&self) -> &wgpu::RenderPipeline {
        &self.pipe
    }
}

fn grey(c: [f32; 3]) -> f32 {
    c[0] * 0.299 + c[1] * 0.587 + c[2] * 0.114
}

impl Canvas {
    /// Shows the selection as a film to paint on; without one, all of the picture is
    /// selected to start with.
    pub fn quick_mask_on(&mut self, gpu: &Gpu) {
        if self.qm_on {
            return;
        }
        self.qm_on = true;
        if self.sel.is_none() {
            self.sel_none(gpu);
        }
    }

    /// Back to a normal selection with marching ants. All selected means no selection.
    pub fn quick_mask_off(&mut self, gpu: &Gpu) {
        if !self.qm_on {
            return;
        }
        if self.stroke.as_ref().is_some_and(|s| s.layer == QM_LAYER) {
            self.cancel_stroke();
        }
        self.qm_on = false;
        if std::mem::take(&mut self.qm_blank) {
            self.sel = None;
            return;
        }
        if self.sel.as_ref().is_some_and(|s| s.mask.iter().all(|&v| v == 255) || s.mask.iter().all(|&v| v == 0)) {
            // A step of its own: the strokes before it need the painted mask back first.
            self.deselect(gpu);
            return;
        }
        let Some(s) = self.sel.take() else { return };
        let outlines = crate::raster::mask_outline(&s.mask, self.w, self.h).unwrap_or_default();
        let Selection { tex, mask, .. } = s;
        self.sel = Some(Selection { tex, mask: Vec::new(), bounds: IRect::EMPTY, outlines: Vec::new() });
        self.set_selection(gpu, mask, outlines);
    }

    /// Starts a stroke on the selection. The eraser paints white: it takes the film away.
    pub(crate) fn qm_begin(&mut self, gpu: &Gpu, mut style: StrokeStyle) -> bool {
        if self.sel.is_none() {
            return false;
        }
        if style.erase {
            style.erase = false;
            style.color = [1.0; 3];
        }
        self.stroke_prep(gpu, &style);
        let wants = crate::dynamics::Wants { colors: None, ..style.extra };
        let extra = crate::dynamics::StrokeExtra::for_stroke(gpu, self.w, self.h, wants, crate::depth::Depth::U8);
        let dual = crate::dual::DualStroke::for_stroke(gpu, self.w, self.h, style.dual);
        self.stroke = Some(ActiveStroke { style, layer: QM_LAYER, on_mask: true, bounds: IRect::EMPTY, mask_full: false, smudge: None, extra, dual });
        true
    }

    /// Bakes a quick mask stroke into the selection, with an undo step for the region.
    pub(crate) fn qm_end(&mut self, gpu: &mut Gpu, mut enc: wgpu::CommandEncoder, st: ActiveStroke, label: &'static str) {
        let r = st.bounds.intersect(&self.full());
        let Some(sel) = self.sel.as_ref().filter(|_| !r.is_empty()) else {
            gpu.submit(enc);
            return;
        };
        let y = grey(st.style.color);
        let u = CompUniform {
            color: [y, y, y, 1.0],
            layer_opacity: 1.0,
            stroke_opacity: st.style.opacity,
            mode: 0,
            flags: cflag::STROKE_MASK | cflag::OUT_LAYER | cflag::LMASK,
            offset: [0, 0],
            origin: [r.x0, r.y0],
            clip_off: [0, 0],
            pad: [0, 0],
        };
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &self.comp[0].view, &sel.tex.view, None, Some(&sel.tex.view));
        let tmp = Tex::editable(&gpu.device, "quick mask", r.w(), r.h(), gpu::SEL_FORMAT);
        {
            let mut pass = gpu::load_pass(&mut enc, &tmp.view, "quick mask");
            pass.set_pipeline(&gpu.comp_pipeline_r8);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        let (x, y) = (r.x0 as u32, r.y0 as u32);
        // The first stroke on a clear film goes back to no selection at all.
        let op = if self.qm_blank {
            Op::SelMask { w: self.w, h: self.h, r: IRect::EMPTY, bytes: Vec::new(), outlines: Vec::new(), had: false }
        } else {
            let undo = Tex::editable(&gpu.device, "undo", r.w(), r.h(), gpu::SEL_FORMAT);
            gpu::copy_region(&mut enc, &sel.tex.texture, (x, y), &undo.texture, (0, 0), r.w(), r.h());
            Op::Sel { x, y, tex: undo }
        };
        gpu::copy_region(&mut enc, &tmp.texture, (0, 0), &sel.tex.texture, (x, y), r.w(), r.h());
        gpu.submit(enc);
        self.qm_sync(gpu, r);
        self.qm_blank = false;
        self.push_history(label, vec![op]);
    }

    /// Undo and redo of a quick mask stroke, also after leaving quick mask: then the
    /// marching ants follow.
    pub(crate) fn qm_apply(&mut self, gpu: &Gpu, x: u32, y: u32, tex: Tex) -> Option<Op> {
        if x + tex.w > self.w || y + tex.h > self.h {
            return Some(Op::Sel { x, y, tex });
        }
        let Some(sel) = self.sel.as_ref() else {
            return Some(Op::Sel { x, y, tex });
        };
        let cur = Tex::editable(&gpu.device, "undo", tex.w, tex.h, tex.format);
        let mut enc = gpu.encoder("undo quick mask");
        gpu::copy_region(&mut enc, &sel.tex.texture, (x, y), &cur.texture, (0, 0), tex.w, tex.h);
        gpu::copy_region(&mut enc, &tex.texture, (0, 0), &sel.tex.texture, (x, y), tex.w, tex.h);
        gpu.queue.submit(std::iter::once(enc.finish()));
        self.qm_sync(gpu, IRect::new(x as i32, y as i32, (x + tex.w) as i32, (y + tex.h) as i32));
        if !self.qm_on {
            let (w, h) = (self.w, self.h);
            if let Some(s) = self.sel.as_mut() {
                s.outlines = crate::raster::mask_outline(&s.mask, w, h).unwrap_or_default();
            }
        }
        Some(Op::Sel { x, y, tex: cur })
    }

    /// Reads a region of the selection texture back into its pixel copy, so selection
    /// commands keep working on what was painted.
    fn qm_sync(&mut self, gpu: &Gpu, r: IRect) {
        let w = self.w as usize;
        let Some(sel) = self.sel.as_mut() else { return };
        let px = gpu.read_r8(&sel.tex.texture, r.x0 as u32, r.y0 as u32, r.w(), r.h());
        let rw = r.w() as usize;
        for (row, line) in px.chunks_exact(rw).enumerate() {
            let at = (r.y0 as usize + row) * w + r.x0 as usize;
            sel.mask[at..at + rw].copy_from_slice(line);
        }
        // Larger than needed is fine: the bounds only limit where work is done.
        sel.bounds = sel.bounds.union(&r);
    }

    /// The film's bind group and uniform for this frame, while quick mask is on.
    pub fn qm_prepare(&mut self, gpu: &mut Gpu, view: ViewUniform) -> Option<(u32, wgpu::BindGroup)> {
        if !self.qm_on {
            return None;
        }
        if self.qm_pipe.is_none() {
            self.qm_pipe = Some(QmPipe::new(gpu));
        }
        let sel = self.sel.as_ref()?;
        let stroke = match &self.stroke {
            Some(s) if s.layer == QM_LAYER => [grey(s.style.color), s.style.opacity, 1.0, 0.0],
            _ => [0.0; 4],
        };
        let off = gpu.arena.push(&QmUniform { view, stroke });
        let pipe = self.qm_pipe.as_ref()?;
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("quick mask"),
            layout: &pipe.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &gpu.arena.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<QmUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&sel.tex.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&self.mask.view) },
            ],
        });
        Some((off, bind))
    }
}

impl crate::app::App {
    /// Which tools work in quick mask: the brush and eraser paint the film, selection
    /// and view tools work as always. The rest says why not.
    pub(crate) fn quick_mask_allows(&mut self, tool: crate::app::Tool) -> bool {
        use crate::app::Tool as T;
        let ok = match tool {
            T::Brush => !self.brush.smudge,
            T::Eraser | T::RectSel | T::EllipseSel | T::Lasso | T::PolyLasso | T::MagLasso | T::Wand | T::SelBrush | T::Picker | T::Hand | T::Zoom | T::Rotate => true,
            _ => false,
        };
        if !ok {
            self.say("In quick mask the brush and eraser paint the selection. Q goes back");
        }
        ok
    }
}
