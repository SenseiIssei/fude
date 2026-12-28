//! Brush dynamics that need more than the stroke's coverage mask. Everything here exists
//! only while a stroke that uses it is drawn; the pipelines are made the first time.
//!
//! Opacity from pressure: every dab carries the highest coverage it may leave. The stamps
//! also write, into a one byte target, the highest ceiling seen at each pixel (max blend),
//! and after each batch the coverage is capped by it.
//!
//! Wet mixing (`wet_paint`): a smudge brush that carries paint of its own.
//!
//! Colour dynamics: every dab gets its own colour (hue, saturation and brightness jitter,
//! a mix towards the background colour). The stamps paint those colours into a colour
//! target the same way the coverage builds up; the composite takes the stroke's colour
//! from there instead of one colour for the whole stroke. Opacity, selection, lock alpha
//! and undo work as for any stroke. Where links set the colour (sensors.rs) the engine
//! works it out and each dab brings it along in place of its seed.
//!
//! Speckles and wet edges (`wetedge`) work on the coverage as well, so they mix with all
//! of this.

use std::cell::OnceCell;

use crate::canvas::IRect;
use crate::depth::Depth;
use crate::gpu::{self, Gpu, StampInstance, Tex, MASK_FORMAT};
use crate::wetedge::{WetGpu, WetStroke};

const CEIL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
/// The dabs' colours, for 8 bit documents and for finer ones.
const COLOR_FORMATS: [wgpu::TextureFormat; 2] = [wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureFormat::Rgba16Float];

/// Wet mixing: the paint a smudge dab mixes in. `paint` is the brush colour and its load;
/// the brush carries that much paint, which runs out along the stroke (after about load
/// times ten brush widths it is down to a third), after which it only smears. While it
/// lasts it mixes in about half per brush width travelled, whatever the spacing.
pub fn wet_paint(paint: [f32; 4], travel: &mut f32, delta: [f32; 2], radius: f32) -> [f32; 4] {
    let load = paint[3];
    if load <= 0.0 {
        return [paint[0], paint[1], paint[2], 0.0];
    }
    let width = (radius * 2.0).max(1.0);
    let d = delta[0].hypot(delta[1]);
    *travel += d;
    let left = (-*travel / (load * 10.0 * width)).exp();
    let rate = left * (1.0 - 0.5f32.powf(d / width));
    [paint[0], paint[1], paint[2], rate.clamp(0.0, 1.0)]
}

/// Colour jitter for one stroke, as the stamp shader reads it.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct DynUniform {
    pub fg: [f32; 4],
    pub bg: [f32; 4],
    /// Hue (fraction of the wheel), saturation, brightness, towards the background.
    pub jitter: [f32; 4],
    /// Speckles; whether the dabs bring their colours along.
    pub more: [f32; 4],
}

/// What a stroke needs beyond the plain coverage.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Wants {
    pub ceiling: bool,
    pub colors: Option<DynColors>,
    /// Speckles where the tip is not solid, 0..1.
    pub noise: f32,
    /// How much paint gathers at the stroke's edge, 0..1, and how wide that rim is.
    pub wet: f32,
    pub rim: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct DynColors {
    pub fg: [f32; 3],
    pub bg: [f32; 3],
    pub jitter: [f32; 4],
    /// The dabs have their colour in the seed, the rest does not matter.
    pub tint: bool,
}

pub struct DynGpu {
    dyn_layout: wgpu::BindGroupLayout,
    cap: wgpu::RenderPipeline,
    cap_layout: wgpu::BindGroupLayout,
    /// Stamp pipelines: ceiling only, colours only, both, and the last two in fine colours;
    /// then the same for dabs with speckles or colours of their own, and those with
    /// nothing else.
    stamps: [OnceCell<wgpu::RenderPipeline>; 11],
    wet: OnceCell<WetGpu>,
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
        Self { dyn_layout, cap, cap_layout, stamps: Default::default(), wet: OnceCell::new() }
    }

    fn stamp(&self, gpu: &Gpu, k: usize) -> &wgpu::RenderPipeline {
        self.stamps[k].get_or_init(|| {
            let device = &gpu.device;
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("stamp dynamics"),
                source: wgpu::ShaderSource::Wgsl(gpu::STAMP_WGSL.into()),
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
            let color = COLOR_FORMATS[(k % 5 > 2) as usize];
            let own = k > 4;
            let pick = |plain, new| if own { new } else { plain };
            let (entry, targets) = match k {
                10 => ("fs_dyn", vec![t(MASK_FORMAT, over())]),
                0 | 5 => (pick("fs_ceil", "fs_dyn_ceil"), vec![t(MASK_FORMAT, over()), t(CEIL_FORMAT, one_one(wgpu::BlendOperation::Max))]),
                1 | 3 | 6 | 8 => (pick("fs_color", "fs_dyn_color"), vec![t(MASK_FORMAT, over()), t(color, over())]),
                _ => (pick("fs_both", "fs_dyn_both"), vec![t(MASK_FORMAT, over()), t(CEIL_FORMAT, one_one(wgpu::BlendOperation::Max)), t(color, over())]),
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("stamp dynamics"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(pick("vs_main", "vs_dyn")),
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
    /// Speckles or colours of their own.
    own: bool,
    wet: Option<WetStroke>,
    dyn_bind: wgpu::BindGroup,
    _dyn_buf: wgpu::Buffer,
}

impl StrokeExtra {
    /// The extra targets a stroke wants, None for a plain stroke.
    pub fn for_stroke(gpu: &Gpu, w: u32, h: u32, wants: Wants, depth: Depth) -> Option<Box<StrokeExtra>> {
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
        let colors = wants.colors.map(|_| Tex::editable(&gpu.device, "stroke colours", w, h, COLOR_FORMATS[(depth != Depth::U8) as usize]));
        let c = wants.colors.unwrap_or(DynColors { fg: [0.0; 3], bg: [0.0; 3], jitter: [0.0; 4], tint: false });
        let more = [wants.noise, c.tint as u8 as f32, 0.0, 0.0];
        let u = DynUniform { fg: [c.fg[0], c.fg[1], c.fg[2], 1.0], bg: [c.bg[0], c.bg[1], c.bg[2], 1.0], jitter: c.jitter, more };
        let wet = (wants.wet > 0.0).then(|| WetStroke::new(gpu, dg.wet.get_or_init(|| WetGpu::new(gpu)), w, h, wants.wet, wants.rim));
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
        Some(Box::new(StrokeExtra { ceil, colors, own: wants.noise > 0.0 || c.tint, wet, dyn_bind, _dyn_buf: buf }))
    }

    /// Where the coverage is collected when it does not go straight into the mask.
    pub fn raw(&self) -> Option<&wgpu::TextureView> {
        self.wet.as_ref().map(|w| &w.raw.view)
    }

    /// The last step of a batch that changed the coverage inside `r`: wet edges, from
    /// `raw` into the mask. Returns what changed in the mask.
    pub fn finish(&self, gpu: &Gpu, enc: &mut wgpu::CommandEncoder, mask: &wgpu::TextureView, r: IRect, full: IRect) -> IRect {
        match (&self.wet, gpu.dynamics.get().and_then(|d| d.wet.get())) {
            (Some(w), Some(wg)) => w.draw(wg, enc, mask, r, full),
            _ => r,
        }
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
        let fine = 2 * self.colors.as_ref().is_some_and(|c| c.format == COLOR_FORMATS[1]) as usize;
        let own = 5 * self.own as usize;
        let k = match (self.ceil.is_some(), self.colors.is_some()) {
            (true, false) => Some(own),
            (false, true) => Some(1 + fine + own),
            (true, true) => Some(2 + fine + own),
            (false, false) => self.own.then_some(10),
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
            pass.set_pipeline(k.map_or(&gpu.stamp_pipeline, |k| dg.stamp(gpu, k)));
            pass.set_bind_group(0, &gpu.stamp_bind, &[]);
            if k.is_some() {
                pass.set_bind_group(1, &self.dyn_bind, &[]);
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wet_paint_runs_out_and_ignores_spacing() {
        // Without load nothing is mixed in.
        let mut t = 0.0;
        assert_eq!(wet_paint([1.0, 0.0, 0.0, 0.0], &mut t, [5.0, 0.0], 10.0)[3], 0.0);
        // Over one brush width, fine and coarse spacing mix in the same amount.
        let kept = |step: f32| {
            let mut t = 0.0;
            let mut keep = 1.0f32;
            for _ in 0..(20.0 / step) as usize {
                keep *= 1.0 - wet_paint([0.0, 1.0, 0.0, 1.0], &mut t, [step, 0.0], 10.0)[3];
            }
            keep
        };
        assert!((kept(1.0) - kept(5.0)).abs() < 0.02, "{} {}", kept(1.0), kept(5.0));
        // Later in the stroke less paint is left.
        let mut t = 0.0;
        let first = wet_paint([0.0, 1.0, 0.0, 0.5], &mut t, [4.0, 0.0], 10.0)[3];
        for _ in 0..100 {
            wet_paint([0.0, 1.0, 0.0, 0.5], &mut t, [4.0, 0.0], 10.0);
        }
        let late = wet_paint([0.0, 1.0, 0.0, 0.5], &mut t, [4.0, 0.0], 10.0)[3];
        assert!(late < first * 0.25, "{first} {late}");
    }
}
