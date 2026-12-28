//! Wet edges: the stroke's coverage is collected in a target of its own, and a small pass
//! writes it into the stroke mask with the paint gathered at the rim. The target goes with
//! the stroke, the pipeline is made the first time.

use crate::canvas::IRect;
use crate::gpu::{self, Gpu, Tex, MASK_FORMAT};

pub struct WetGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl WetGpu {
    pub fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("wet edges"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/wetedge.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("wet edges"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false), gpu::tex_entry(1, false)],
        });
        let pipeline = gpu::fullscreen_pipeline(device, "wet edges", &module, &[Some(&layout)], MASK_FORMAT, None);
        Self { layout, pipeline }
    }
}

/// The width of the rim for a brush of this size, in pixels.
pub fn rim(size: f32) -> f32 {
    (1.5 + size * 0.07).min(30.0)
}

pub struct WetStroke {
    /// The coverage as the dabs leave it.
    pub raw: Tex,
    bind: wgpu::BindGroup,
    rim: f32,
}

impl WetStroke {
    pub fn new(gpu: &Gpu, wg: &WetGpu, w: u32, h: u32, amount: f32, rim: f32) -> Self {
        // New textures start out cleared to zero.
        let raw = Tex::editable(&gpu.device, "wet edges", w, h, MASK_FORMAT);
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("wet edges"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&[amount, rim, 0.0, 0.0]));
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("wet edges"),
            layout: &wg.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&raw.view) },
            ],
        });
        Self { raw, bind, rim }
    }

    /// Works the mask out where the coverage changed inside `r`; paint nearby changes with
    /// it. Returns the whole rectangle.
    pub fn draw(&self, wg: &WetGpu, enc: &mut wgpu::CommandEncoder, mask: &wgpu::TextureView, r: IRect, full: IRect) -> IRect {
        let m = self.rim.ceil() as i32 + 1;
        let r = if r.is_empty() { r } else { IRect::new(r.x0 - m, r.y0 - m, r.x1 + m, r.y1 + m).intersect(&full) };
        if !r.is_empty() {
            let mut pass = gpu::load_pass(enc, mask, "wet edges");
            pass.set_pipeline(&wg.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
            pass.draw(0..3, 0..1);
        }
        r
    }
}
