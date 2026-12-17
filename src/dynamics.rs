//! Brush dynamics that need more than the stroke's coverage mask.
//!
//! Opacity from pressure: every dab carries the highest coverage it may leave. The
//! stamps write the coverage as always and, into a second one byte target, the highest
//! ceiling seen at each pixel (blended with max). After each batch the coverage is capped
//! by it. The ceiling texture exists only while such a stroke is drawn; the pipelines are
//! made the first time a brush uses it.

use crate::gpu::{self, Gpu, StampInstance, Tex, MASK_FORMAT};
use crate::canvas::IRect;

const CEIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

pub struct CeilGpu {
    stamp: wgpu::RenderPipeline,
    cap: wgpu::RenderPipeline,
    cap_layout: wgpu::BindGroupLayout,
}

impl CeilGpu {
    fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let stamp_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stamp ceiling"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stamp.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp ceiling"),
            bind_group_layouts: &[Some(&gpu.stamp_layout)],
            immediate_size: 0,
        });
        const ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32, 2 => Float32, 3 => Float32, 4 => Float32, 5 => Float32, 6 => Float32, 7 => Float32
        ];
        let over = wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        };
        let max = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Max };
        let stamp = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stamp ceiling"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &stamp_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<StampInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &ATTRS,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &stamp_module,
                entry_point: Some("fs_ceil"),
                compilation_options: Default::default(),
                targets: &[
                    Some(wgpu::ColorTargetState { format: MASK_FORMAT, blend: Some(over), write_mask: wgpu::ColorWrites::ALL }),
                    Some(wgpu::ColorTargetState {
                        format: CEIL_FORMAT,
                        blend: Some(wgpu::BlendState { color: max, alpha: max }),
                        write_mask: wgpu::ColorWrites::ALL,
                    }),
                ],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        let cap_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ceiling cap"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/ceil.wgsl").into()),
        });
        let cap_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ceiling cap"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        let cap_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ceiling cap"),
            bind_group_layouts: &[Some(&cap_layout)],
            immediate_size: 0,
        });
        let min = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Min };
        let cap = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ceiling cap"),
            layout: Some(&cap_pl),
            vertex: wgpu::VertexState { module: &cap_module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState {
                module: &cap_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: MASK_FORMAT,
                    blend: Some(wgpu::BlendState { color: min, alpha: min }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { stamp, cap, cap_layout }
    }
}

/// The ceiling of one stroke: one byte per document pixel, dropped with the stroke.
pub struct Ceiling {
    tex: Tex,
    bind: wgpu::BindGroup,
}

impl Ceiling {
    /// A ceiling for a stroke whose brush has opacity from pressure, None otherwise.
    pub fn for_stroke(gpu: &Gpu, w: u32, h: u32, wanted: bool) -> Option<Box<Ceiling>> {
        if !wanted {
            return None;
        }
        let cg = gpu.ceil.get_or_init(|| CeilGpu::new(gpu));
        // New textures start out cleared to zero.
        let tex = Tex::editable(&gpu.device, "stroke ceiling", w, h, CEIL_FORMAT);
        let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ceiling cap"),
            layout: &cg.cap_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.view) }],
        });
        Some(Box::new(Ceiling { tex, bind }))
    }

    /// Draws a batch of stamps into the coverage mask and the ceiling, then caps the
    /// coverage inside `r` (the batch's bounds, already inside the document).
    pub fn draw(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, mask: &wgpu::TextureView, buf: &wgpu::Buffer, n: u32, r: IRect) {
        let Some(cg) = gpu.ceil.get() else { return };
        let attach = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })
        };
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stamps with ceiling"),
                color_attachments: &[attach(mask), attach(&self.tex.view)],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&cg.stamp);
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..6, 0..n);
        }
        if r.is_empty() {
            return;
        }
        let mut pass = gpu::load_pass(enc, mask, "ceiling cap");
        pass.set_pipeline(&cg.cap);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
        pass.draw(0..3, 0..1);
    }
}
