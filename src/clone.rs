//! Clone stamp and healing brush. Both run on the smudge path in canvas.rs: the layer as
//! it was before the stroke is kept for the undo step anyway, and each dab copies from it
//! at a fixed offset. The healing brush also matches the copy's colour and brightness to
//! the spot (the difference of the blurred surroundings). The pipeline is made the first
//! time one of them paints.

use crate::depth::Depth;
use crate::gpu::{self, Gpu, SmudgeUniform};

/// Where a clone stroke copies from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Source {
    /// From the source to the spot being painted.
    pub offset: [f32; 2],
    pub heal: bool,
}

/// Flags for the shader.
pub const HEAL: u32 = 4;
/// Tile mode: the source goes on across the edges.
pub const WRAP: u32 = 8;

pub struct CloneGpu {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
}

impl CloneGpu {
    fn new(gpu: &Gpu, depth: Depth) -> Self {
        let device = &gpu.device;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("clone"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/clone.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("clone"),
            entries: &[
                gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                gpu::tex_entry(1, false),
                gpu::tex_entry(2, false),
                gpu::tex_entry(3, false),
            ],
        });
        let pipeline = gpu::layer_pipeline(device, "clone", &module, &[Some(&layout)], depth, true);
        Self { layout, pipeline }
    }
}

/// One dab: `tmp` holds the spot's surroundings, `orig` the layer before the stroke.
#[allow(clippy::too_many_arguments)]
pub fn dab(gpu: &mut Gpu, depth: Depth, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, tmp: &wgpu::TextureView, sel: Option<&wgpu::TextureView>, orig: &wgpu::TextureView, u: &SmudgeUniform, scissor: [u32; 4]) {
    let off = gpu.arena.push(u);
    let cg = gpu.clone_gpu[depth as usize].get_or_init(|| CloneGpu::new(gpu, depth));
    let sel = sel.unwrap_or(&gpu.white.view);
    let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("clone"),
        layout: &cg.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &gpu.arena.buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<SmudgeUniform>() as u64),
                }),
            },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tmp) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(sel) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(orig) },
        ],
    });
    let mut pass = gpu::load_pass(enc, target, "clone");
    pass.set_pipeline(&cg.pipeline);
    pass.set_bind_group(0, &bind, &[off]);
    pass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
    pass.draw(0..3, 0..1);
}
