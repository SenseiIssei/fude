//! Brush dynamics that need more than the stroke's coverage mask. Everything here exists
//! only while a stroke that uses it is drawn; the pipelines are made the first time.
//!
//! Opacity from pressure: every dab carries the highest coverage it may leave. The stamps
//! also write, into a one byte target, the highest ceiling seen at each pixel (max blend),
//! and after each batch the coverage is capped by it.
//!
//! Colour dynamics: every dab gets its own colour (hue, saturation and brightness jitter,
//! a mix towards the background colour). The stamps paint those colours into a colour
//! target the same way the coverage builds up; the composite takes the stroke's colour
//! from there instead of one colour for the whole stroke. Opacity, selection, lock alpha
//! and undo work as for any stroke.

use std::cell::OnceCell;

use crate::canvas::IRect;
use crate::gpu::{self, Gpu, StampInstance, Tex, MASK_FORMAT};

const CEIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Colour jitter for one stroke, as the stamp shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DynUniform {
    pub fg: [f32; 4],
    pub bg: [f32; 4],
    /// Hue (fraction of the wheel), saturation, brightness, towards the background.
    pub jitter: [f32; 4],
}

/// What a stroke needs beyond the plain coverage.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Wants {
    pub ceiling: bool,
    pub colors: Option<DynColors>,
}

#[derive(Clone, Copy, PartialEq)]
pub struct DynColors {
    pub fg: [f32; 3],
    pub bg: [f32; 3],
    pub jitter: [f32; 4],
}

pub struct DynGpu {
    dyn_layout: wgpu::BindGroupLayout,
    cap: wgpu::RenderPipeline,
    cap_layout: wgpu::BindGroupLayout,
    /// Stamp pipelines: ceiling only, colours only, both.
    stamps: [OnceCell<wgpu::RenderPipeline>; 3],
}

fn over() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::OVER,
    }
}

fn one_one(op: wgpu::BlendOperation) -> wgpu::BlendState {
    let c = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::One, operation: op };
    wgpu::BlendState { color: c, alpha: c }
}

impl DynGpu {
    fn new(gpu: &Gpu) -> Self {
        let device = &gpu.device;
        let dyn_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stroke dynamics"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, false)],
        });
        let cap_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ceiling cap"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/ceil.wgsl").into()),
        });
        let cap_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ceiling cap"),
            entries: &[gpu::tex_entry(0, false)],
        });
        let cap_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ceiling cap"),
            bind_group_layouts: &[Some(&cap_layout)],
            immediate_size: 0,
        });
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
                    blend: Some(one_one(wgpu::BlendOperation::Min)),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self { dyn_layout, cap, cap_layout, stamps: Default::default() }
    }

    fn stamp(&self, gpu: &Gpu, k: usize) -> &wgpu::RenderPipeline {
        self.stamps[k].get_or_init(|| {
            let device = &gpu.device;
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("stamp dynamics"),
                source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stamp.wgsl").into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("stamp dynamics"),
                bind_group_layouts: &[Some(&gpu.stamp_layout), Some(&self.dyn_layout)],
                immediate_size: 0,
            });
            const ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
                0 => Float32x2, 1 => Float32, 2 => Float32, 3 => Float32, 4 => Float32, 5 => Float32, 6 => Float32, 7 => Float32
            ];
            let t = |format, blend| Some(wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL });
            let (entry, targets) = match k {
                0 => ("fs_ceil", vec![t(MASK_FORMAT, over()), t(CEIL_FORMAT, one_one(wgpu::BlendOperation::Max))]),
                1 => ("fs_color", vec![t(MASK_FORMAT, over()), t(COLOR_FORMAT, over())]),
                _ => ("fs_both", vec![t(MASK_FORMAT, over()), t(CEIL_FORMAT, one_one(wgpu::BlendOperation::Max)), t(COLOR_FORMAT, over())]),
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("stamp dynamics"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<StampInstance>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &ATTRS,
                    })],
                },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &targets }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        })
    }
}

/// The extra targets of one stroke, dropped with it.
pub struct StrokeExtra {
    ceil: Option<(Tex, wgpu::BindGroup)>,
    colors: Option<Tex>,
    dyn_bind: wgpu::BindGroup,
    _dyn_buf: wgpu::Buffer,
}

impl StrokeExtra {
    /// The extra targets a stroke wants, None for a plain stroke.
    pub fn for_stroke(gpu: &Gpu, w: u32, h: u32, wants: Wants) -> Option<Box<StrokeExtra>> {
        if wants == Wants::default() {
            return None;
        }
        let dg = gpu.dynamics.get_or_init(|| DynGpu::new(gpu));
        // New textures start out cleared to zero.
        let ceil = wants.ceiling.then(|| {
            let tex = Tex::editable(&gpu.device, "stroke ceiling", w, h, CEIL_FORMAT);
            let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ceiling cap"),
                layout: &dg.cap_layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.view) }],
            });
            (tex, bind)
        });
        let colors = wants.colors.map(|_| Tex::editable(&gpu.device, "stroke colours", w, h, COLOR_FORMAT));
        let c = wants.colors.unwrap_or(DynColors { fg: [0.0; 3], bg: [0.0; 3], jitter: [0.0; 4] });
        let u = DynUniform { fg: [c.fg[0], c.fg[1], c.fg[2], 1.0], bg: [c.bg[0], c.bg[1], c.bg[2], 1.0], jitter: c.jitter };
        let buf = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stroke dynamics"),
            size: std::mem::size_of::<DynUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&buf, 0, bytemuck::bytes_of(&u));
        let dyn_bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stroke dynamics"),
            layout: &dg.dyn_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
        });
        Some(Box::new(StrokeExtra { ceil, colors, dyn_bind, _dyn_buf: buf }))
    }

    /// The per dab colours, for the composite.
    pub fn colors(&self) -> Option<&wgpu::TextureView> {
        self.colors.as_ref().map(|t| &t.view)
    }

    /// Draws a batch of stamps into the coverage mask and the extra targets, then caps
    /// the coverage inside `r` (the batch's bounds, already inside the document).
    pub fn draw(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, mask: &wgpu::TextureView, buf: &wgpu::Buffer, n: u32, r: IRect) {
        let Some(dg) = gpu.dynamics.get() else { return };
        let attach = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })
        };
        let mut targets = vec![attach(mask)];
        targets.extend(self.ceil.as_ref().map(|c| attach(&c.0.view)));
        targets.extend(self.colors.as_ref().map(|c| attach(&c.view)));
        let k = match (self.ceil.is_some(), self.colors.is_some()) {
            (true, false) => 0,
            (false, true) => 1,
            _ => 2,
        };
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("stamps with dynamics"),
                color_attachments: &targets,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(dg.stamp(gpu, k));
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            pass.set_bind_group(1, &self.dyn_bind, &[]);
            pass.set_vertex_buffer(0, buf.slice(..));
            pass.draw(0..6, 0..n);
        }
        let Some((_, bind)) = self.ceil.as_ref().filter(|_| !r.is_empty()) else { return };
        let mut pass = gpu::load_pass(enc, mask, "ceiling cap");
        pass.set_pipeline(&dg.cap);
        pass.set_bind_group(0, bind, &[]);
        pass.set_scissor_rect(r.x0 as u32, r.y0 as u32, r.w(), r.h());
        pass.draw(0..3, 0..1);
    }
}
