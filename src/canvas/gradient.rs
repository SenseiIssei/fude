//! The gradient tool's picture: any number of colours in five shapes, drawn over the
//! active layer. The pipeline is made with the first gradient.

use crate::depth::Depth;
use crate::fill::Stops;
use crate::gpu::{self, Gpu, Tex};
use super::Canvas;

/// A gradient being dragged out on the active layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    pub a: [f32; 2],
    pub b: [f32; 2],
    /// Position and straight colour, sorted by position, at least one.
    pub stops: std::sync::Arc<Stops>,
    /// As in `fill::SHAPES`.
    pub shape: u8,
    /// Beyond the end: 0 the last colour, 1 from the start again, 2 there and back.
    pub repeat: u8,
    pub opacity: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    a: [f32; 2],
    b: [f32; 2],
    shape: u32,
    flags: u32,
    opacity: f32,
    stops: u32,
}

pub struct GradPipe {
    depth: Depth,
    pipe: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// The stops in video memory and what they were made from.
    table: Option<(std::sync::Arc<Stops>, Tex)>,
}

impl GradPipe {
    fn new(gpu: &Gpu, depth: Depth) -> Self {
        let d = &gpu.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("gradient"), source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/gradient.wgsl").into()) });
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("gradient"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true), gpu::tex_entry(1, false), gpu::tex_entry(2, false), gpu::tex_entry(3, false)],
        });
        let pipe = gpu::layer_pipeline(d, "gradient", &module, &[Some(&layout)], depth, true);
        Self { depth, pipe, layout, table: None }
    }
}

impl Canvas {
    pub(super) fn draw_gradient(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        self.grad_due = false;
        let (Some(g), Some(scratch), Some(id)) = (&self.grad, &self.scratch, self.preview) else { return };
        let Some(layer) = self.layers.iter().find(|l| l.id == id) else { return };
        if self.grad_pipe.as_ref().is_none_or(|p| p.depth != self.depth) {
            self.grad_pipe = Some(GradPipe::new(gpu, self.depth));
        }
        let Some(p) = &mut self.grad_pipe else { return };
        let n = g.stops.len().clamp(1, 256);
        if p.table.as_ref().is_none_or(|t| t.0 != g.stops) {
            // One row of premultiplied colours, one of positions.
            let row = g.stops.iter().take(n).flat_map(|(_, c)| [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]]);
            let data: Vec<f32> = row.chain(g.stops.iter().take(n).flat_map(|s| [s.0, 0.0, 0.0, 0.0])).collect();
            let tex = Tex::editable(&gpu.device, "gradient stops", n as u32, 2, Depth::F32.format());
            gpu.write_raw(&tex.texture, 0, 0, n as u32, 2, bytemuck::cast_slice(&data));
            p.table = Some((g.stops.clone(), tex));
        }
        let Some((_, table)) = &p.table else { return };
        let u = Uniform {
            a: g.a,
            b: g.b,
            shape: g.shape as u32,
            flags: (self.sel.is_some() as u32) | ((layer.lock_alpha as u32) << 1) | ((g.repeat as u32).min(2) << 2),
            opacity: g.opacity,
            stops: n as u32,
        };
        let off = gpu.arena.push(&u);
        let sel = self.sel.as_ref().map(|s| &s.tex.view).unwrap_or(&gpu.white.view);
        let view = |n: u32, v| wgpu::BindGroupEntry { binding: n, resource: wgpu::BindingResource::TextureView(v) };
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gradient"),
            layout: &p.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &gpu.arena.buffer, offset: 0, size: wgpu::BufferSize::new(size_of::<Uniform>() as u64) }),
                },
                view(1, &layer.tex.view),
                view(2, sel),
                view(3, &table.view),
            ],
        });
        let mut pass = gpu::load_pass(enc, &scratch.view, "gradient");
        pass.set_pipeline(&p.pipe);
        pass.set_bind_group(0, &bind, &[off]);
        pass.draw(0..3, 0..1);
    }
}
