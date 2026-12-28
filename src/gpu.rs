//! GPU context: device, window surface and every pipeline the canvas uses.

use std::cell::OnceCell;
use std::sync::Arc;
use winit::window::Window;

use crate::depth::Depth;

/// Stands in for shaders/adjust.wgsl in the passes that do not need it.
macro_rules! no_rich {
    () => {
        "fn rich(kind: i32, c: vec3<f32>, t: texture_2d<f32>) -> vec3<f32> { return c; }"
    };
}

/// What layers hold in an 8 bit document; `Depth::format` has the others.
pub const LAYER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
pub const SEL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;
pub const THUMB_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Uniform entries are 256 byte aligned so one buffer can serve many passes per submit.
pub const UNIFORM_STRIDE: u64 = 256;
pub const UNIFORM_SLOTS: u64 = 512;

pub struct Tex {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub w: u32,
    pub h: u32,
    pub format: wgpu::TextureFormat,
}

impl Tex {
    pub fn new(
        device: &wgpu::Device,
        label: &str,
        w: u32,
        h: u32,
        format: wgpu::TextureFormat,
        usage: wgpu::TextureUsages,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self { texture, view, w: w.max(1), h: h.max(1), format }
    }

    /// A texture like a layer's or a layer mask's (`format`), of any size.
    pub fn editable(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat) -> Self {
        Self::new(
            device,
            label,
            w,
            h,
            format,
            wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
        )
    }

    /// Layer mask: one byte per pixel, white shows the layer.
    pub fn mask(device: &wgpu::Device, label: &str, w: u32, h: u32) -> Self {
        Self::editable(device, label, w, h, SEL_FORMAT)
    }

    pub fn layer(device: &wgpu::Device, label: &str, w: u32, h: u32, depth: Depth) -> Self {
        Self::editable(device, label, w, h, depth.format())
    }

    pub fn bytes(&self) -> u64 {
        self.w as u64 * self.h as u64 * self.format.block_copy_size(None).unwrap_or(4) as u64
    }
}

/// Collects uniform blocks for one submit and uploads them with a single write.
pub struct UniformArena {
    pub buffer: wgpu::Buffer,
    data: Vec<u8>,
}

impl UniformArena {
    fn new(device: &wgpu::Device) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniform arena"),
            size: UNIFORM_STRIDE * UNIFORM_SLOTS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { buffer, data: Vec::with_capacity(4096) }
    }

    pub fn push<T: bytemuck::Pod>(&mut self, value: &T) -> u32 {
        let offset = self.data.len();
        assert!((offset as u64) < UNIFORM_STRIDE * UNIFORM_SLOTS, "uniform arena full");
        self.data.extend_from_slice(bytemuck::bytes_of(value));
        self.data.resize(offset + UNIFORM_STRIDE as usize, 0);
        offset as u32
    }

    /// Uniform blocks that still fit before the next submit.
    pub fn room(&self) -> usize {
        UNIFORM_SLOTS as usize - self.data.len() / UNIFORM_STRIDE as usize
    }

    pub fn flush(&mut self, queue: &wgpu::Queue) {
        if !self.data.is_empty() {
            queue.write_buffer(&self.buffer, 0, &self.data);
            self.data.clear();
        }
    }
}

/// The pipelines that draw into layers and composites of one bit depth.
pub struct LayerPipes {
    pub comp: wgpu::RenderPipeline,
    pub filter: wgpu::RenderPipeline,
    pub xform: wgpu::RenderPipeline,
    pub smudge: wgpu::RenderPipeline,
    pub gradient: wgpu::RenderPipeline,
}

/// What their shaders read.
pub struct LayerLayouts {
    comp_u: wgpu::BindGroupLayout,
    pub comp_t: wgpu::BindGroupLayout,
    pub filter: wgpu::BindGroupLayout,
    pub pair: wgpu::BindGroupLayout,
}

impl LayerPipes {
    fn new(device: &wgpu::Device, l: &LayerLayouts, comp: &wgpu::ShaderModule, depth: Depth) -> Self {
        let make = |label: &str, source: &str, layout, knows: bool| {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(source.into()) });
            layer_pipeline(device, label, &module, &[Some(layout)], depth, knows)
        };
        Self {
            comp: layer_pipeline(device, "composite", comp, &[Some(&l.comp_u), Some(&l.comp_t)], depth, true),
            filter: make("filter", concat!(include_str!("shaders/filter.wgsl"), no_rich!()), &l.filter, true),
            xform: make("transform", include_str!("shaders/xform.wgsl"), &l.pair, false),
            smudge: make("smudge", include_str!("shaders/smudge.wgsl"), &l.pair, false),
            gradient: make("gradient", include_str!("shaders/gradient.wgsl"), &l.pair, true),
        }
    }
}

fn comp_module(device: &wgpu::Device) -> wgpu::ShaderModule {
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("composite"),
        source: wgpu::ShaderSource::Wgsl(concat!(include_str!("shaders/composite.wgsl"), no_rich!(), "fn filtered(below: vec4<f32>, to: vec4<f32>, k: f32) -> vec4<f32> { return below; }").into()),
    })
}

pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub surface: wgpu::Surface<'static>,
    pub config: wgpu::SurfaceConfiguration,
    pub max_tex: u32,
    pub adapter_name: String,

    pub arena: UniformArena,
    pub linear: wgpu::Sampler,

    pub stamp_pipeline: wgpu::RenderPipeline,
    pub stamp_layout: wgpu::BindGroupLayout,
    /// Pipelines for brush dynamics, made the first time a brush uses them.
    pub dynamics: std::cell::OnceCell<crate::dynamics::DynGpu>,
    /// Clone stamp and healing brush pipeline, made the first time one paints.
    pub clone_gpu: [OnceCell<crate::clone::CloneGpu>; 3],
    /// Dodge, burn and sponge pipeline, made the first time one paints.
    pub tone_gpu: [OnceCell<crate::tone::ToneGpu>; 3],
    /// Second tip of dual brushes, made the first time one paints.
    pub dual_gpu: std::cell::OnceCell<crate::dual::DualGpu>,
    /// Histogram panel, made the first time it shows.
    pub hist_gpu: std::cell::OnceCell<crate::histogram::HistGpu>,
    /// Layer style pipelines, made with the first layer style.
    pub style_gpu: std::cell::OnceCell<crate::stylegpu::StyleGpu>,
    pub stamp_globals: wgpu::Buffer,
    pub stamp_bind: wgpu::BindGroup,
    /// Brush tip and paper texture the stamps read (filled from the CPU when the brush changes).
    pub tip_tex: Tex,
    pub paper_tex: Tex,

    pub layouts: LayerLayouts,
    /// By bit depth; those above 8 bit are made with the first such document.
    layer_pipes: [OnceCell<LayerPipes>; 3],
    /// The composite and filter passes with the formulas of rich.rs, made with the first
    /// such adjustment.
    rich_pipes: [[OnceCell<wgpu::RenderPipeline>; 2]; 3],
    /// The filters' pipelines (fx.rs), each made when it is used.
    pub fx: crate::fx::FxGpu,
    /// Bit depths this graphics card can work with.
    offered: [bool; 3],
    /// The composite pass writing one channel: bakes strokes into a layer mask.
    pub comp_pipeline_r8: wgpu::RenderPipeline,
    xform_r8: OnceCell<wgpu::RenderPipeline>,
    pub comp_ubind: wgpu::BindGroup,

    pub view_layout: wgpu::BindGroupLayout,
    pub view_pipeline: wgpu::RenderPipeline,
    pub thumb_pipeline: wgpu::RenderPipeline,

    /// 1x1 white texture standing in for "no selection".
    pub white: Tex,
}

pub(crate) fn tex_entry(binding: u32, filterable: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    }
}

pub(crate) fn uniform_entry(binding: u32, vis: wgpu::ShaderStages, dynamic: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: vis,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    fullscreen_pipeline_at(device, label, module, layouts, format, blend, "fs_main")
}

pub(crate) fn fullscreen_pipeline_at(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    entry: &str,
) -> wgpu::RenderPipeline {
    pipeline_with(device, label, module, layouts, format, blend, entry, &[])
}

/// A pipeline that draws into layers of `depth`. `knows`: the shader has a constant for it.
pub(crate) fn layer_pipeline(device: &wgpu::Device, label: &str, module: &wgpu::ShaderModule, layouts: &[Option<&wgpu::BindGroupLayout>], depth: Depth, knows: bool) -> wgpu::RenderPipeline {
    let at = [("DEPTH", depth as u32 as f64)];
    pipeline_with(device, label, module, layouts, depth.format(), None, "fs_main", if knows { &at } else { &[] })
}

#[allow(clippy::too_many_arguments)]
fn pipeline_with(
    device: &wgpu::Device,
    label: &str,
    module: &wgpu::ShaderModule,
    layouts: &[Option<&wgpu::BindGroupLayout>],
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
    entry: &str,
    constants: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions { constants, ..Default::default() },
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    })
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct StampInstance {
    pub pos: [f32; 2],
    pub radius: f32,
    pub angle: f32,
    pub roundness: f32,
    pub hardness: f32,
    pub flow: f32,
    /// Highest coverage the dab may leave (opacity from pressure), 1 for none.
    pub opacity: f32,
    /// A random number in 0..1 for per dab colour.
    pub seed: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct StampGlobals {
    pub doc_size: [f32; 2],
    pub grain_scale: f32,
    pub grain: f32,
    /// 0: round tip from hardness, 1: the tip texture.
    pub tip: u32,
    /// 0: built-in noise grain, 1: the paper texture.
    pub paper: u32,
    /// How the texture cuts in (dual.rs, `MODES`), and whether it is inverted.
    pub grain_mode: u32,
    pub grain_invert: u32,
}

/// The stamp shader with the texture modes it uses.
pub const STAMP_WGSL: &str = concat!(include_str!("shaders/texmode.wgsl"), include_str!("shaders/stamp.wgsl"));

/// Size of the brush tip texture (square, one byte per pixel).
pub const TIP_SIZE: u32 = 128;
/// Size of the paper texture tile.
pub const PAPER_SIZE: u32 = 256;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct CompUniform {
    pub color: [f32; 4],
    pub layer_opacity: f32,
    pub stroke_opacity: f32,
    pub mode: u32,
    pub flags: u32,
    pub offset: [i32; 2],
    pub origin: [i32; 2],
    /// Document position of the clipping base's texture (a layer kept small).
    pub clip_off: [i32; 2],
    pub pad: [i32; 2],
}

pub mod cflag {
    pub const HAS_BELOW: u32 = 1;
    pub const STROKE: u32 = 2;
    pub const ERASE: u32 = 4;
    pub const LOCK_ALPHA: u32 = 8;
    pub const HAS_SEL: u32 = 16;
    pub const OUT_LAYER: u32 = 32;
    pub const MASK_FULL: u32 = 64;
    /// Multiply the layer by the clipping base's alpha (binding 4).
    pub const CLIP: u32 = 256;
    /// Multiply the layer by its layer mask (binding 5).
    pub const LMASK: u32 = 512;
    /// The live stroke paints on the layer mask, not on the pixels.
    pub const STROKE_MASK: u32 = 1024;
    /// An adjustment layer: `layer_tex` is its table, applied to what is below.
    pub const ADJUST: u32 = 2048;
    /// The live stroke's colour comes per pixel from binding 6 (colour dynamics).
    pub const STROKE_COLORS: u32 = 4096;
    /// Layer styles: writes the layer times its mask, without anything below.
    pub const BAKE: u32 = 8192;
    /// Layer styles: `layer_tex` is a coverage picture, drawn in `color`.
    pub const COVER: u32 = 16384;
    /// Layer styles: colours what is below and keeps its coverage; `below_tex` is as
    /// small as the target.
    pub const ATOP: u32 = 32768;
    /// A fill layer: worked out from `color.yzw`, `pad` and the table or tile in `layer_tex`.
    pub const FILL: u32 = 65536;
    /// With `OUT_LAYER`: cuts colours above full off (a float layer on its way down).
    pub const CUT: u32 = 131072;
    /// The picture of a group, whose mask starts at `clip_off`.
    pub const GROUP: u32 = 262144;
    /// A filter layer: `layer_tex` is what is below, filtered, its corner at `pad`.
    pub const FILTERED: u32 = 524288;
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ViewUniform {
    pub m: [f32; 4],
    pub t: [f32; 2],
    pub doc_size: [f32; 2],
    pub paste: [f32; 4],
    pub target_size: [f32; 2],
    pub scale: f32,
    pub checker: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FilterUniform {
    pub params: [f32; 4],
    pub mode: u32,
    pub flags: u32,
    pub radius: i32,
    pub dir: u32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct XformUniform {
    pub inv: [f32; 4],
    pub center: [f32; 2],
    pub size: [f32; 2],
    /// 1: over what stays behind; 2: a mask, whose edges go on outside of it.
    pub has_base: u32,
    /// 0 free, 1 perspective, 2 warp.
    pub mode: u32,
    /// Where the box starts in the source texture.
    pub shift: [i32; 2],
    /// Inverse homography rows (document point to the unit square).
    pub hinv: [[f32; 4]; 3],
    /// Warp control points, two per entry, row by row.
    pub mesh: [[f32; 4]; 8],
}

impl XformUniform {
    /// Scale and rotate only (image size, free transform).
    pub fn affine(inv: [f32; 4], center: [f32; 2], size: [f32; 2], has_base: bool) -> Self {
        Self { inv, center, size, has_base: has_base as u32, mode: 0, shift: [0; 2], hinv: [[0.0; 4]; 3], mesh: [[0.0; 4]; 8] }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SmudgeUniform {
    pub pos: [f32; 2],
    pub delta: [f32; 2],
    pub radius: f32,
    pub roundness: f32,
    pub angle: f32,
    pub hardness: f32,
    pub strength: f32,
    pub flags: u32,
    pub origin: [i32; 2],
    /// Wet mixing: the brush colour and how much of it each dab adds (0 only smears).
    pub paint: [f32; 4],
    /// Size of the part of tmp that holds the copy; reads stay inside it.
    pub size: [i32; 2],
    pub pad: [i32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GradientUniform {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub c0: [f32; 4],
    pub c1: [f32; 4],
    pub radial: u32,
    pub flags: u32,
    pub opacity: f32,
    pub pad: u32,
}

const NVIDIA: u32 = 0x10de;

/// Whether Windows knows an NVIDIA card. Asked before any graphics driver is loaded.
#[cfg(windows)]
fn has_nvidia() -> bool {
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayDevicesW, DISPLAY_DEVICEW};
    (0..32).any(|i| {
        let mut d: DISPLAY_DEVICEW = unsafe { std::mem::zeroed() };
        d.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
        let there = unsafe { EnumDisplayDevicesW(std::ptr::null(), i, &mut d, 0) } != 0;
        there && String::from_utf16_lossy(&d.DeviceID).contains(&format!("VEN_{NVIDIA:X}"))
    })
}

#[cfg(not(windows))]
fn has_nvidia() -> bool {
    false
}

/// More than 8 bit a channel, where the card can. Asking costs nothing by itself.
fn deep_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    let deep = wgpu::Features::TEXTURE_FORMAT_16BIT_NORM | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES | wgpu::Features::FLOAT32_FILTERABLE;
    deep & adapter.features()
}

fn open(adapter: &wgpu::Adapter) -> Result<(wgpu::Device, wgpu::Queue), String> {
    pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("fude"),
        required_features: deep_features(adapter),
        required_limits: wgpu::Limits {
            max_texture_dimension_2d: adapter.limits().max_texture_dimension_2d,
            ..wgpu::Limits::downlevel_defaults()
        },
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..Default::default()
    }))
    .map_err(|e| e.to_string())
}

/// Vulkan is worth it: the NVIDIA card, with the present mode that shows a stroke at once.
fn good_vulkan(surface: &wgpu::Surface, adapter: &wgpu::Adapter) -> bool {
    adapter.get_info().vendor == NVIDIA && surface.get_capabilities(adapter).present_modes.contains(&wgpu::PresentMode::Mailbox)
}

impl Gpu {
    /// Bind group for the transform, smudge and gradient passes (uniform from the arena).
    pub fn pair_bind<U>(&self, a: &wgpu::TextureView, b: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pair"),
            layout: &self.layouts.pair,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.arena.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<U>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(a) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(b) },
            ],
        })
    }

    pub fn new(window: Arc<Window>) -> Result<Self, String> {
        let size = window.inner_size();
        // On NVIDIA cards Vulkan first: the driver needs about 60 MB less for it. Everywhere
        // else DX12, then Vulkan (AMD has no mailbox there, so strokes would show later).
        // Last WARP, Windows' software renderer: slow, but the app still opens on a machine
        // whose driver is broken. FUDE_BACKEND=dx12, =vulkan or =warp picks one.
        let want = std::env::var("FUDE_BACKEND").unwrap_or_default().to_ascii_lowercase();
        let order: &[(wgpu::Backends, bool)] = match want.as_str() {
            "vulkan" => &[(wgpu::Backends::VULKAN, false)],
            "warp" => &[(wgpu::Backends::DX12, true)],
            "" if has_nvidia() => &[(wgpu::Backends::VULKAN, false), (wgpu::Backends::DX12, false), (wgpu::Backends::DX12, true)],
            _ => &[(wgpu::Backends::DX12, false), (wgpu::Backends::VULKAN, false), (wgpu::Backends::DX12, true)],
        };
        let mut last = String::from("no graphics backend");
        let mut found = None;
        for (k, &(backends, software)) in order.iter().enumerate() {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends,
                flags: wgpu::InstanceFlags::empty(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                backend_options: wgpu::BackendOptions::default(),
                display: None,
            });
            let surface = match instance.create_surface(window.clone()) {
                Ok(s) => s,
                Err(e) => {
                    last = e.to_string();
                    continue;
                }
            };
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: software,
                apply_limit_buckets: false,
            })) {
                // Vulkan ahead of DX12 only when it is as quick and really the NVIDIA card.
                Ok(a) if k == 0 && order.len() > 1 && backends == wgpu::Backends::VULKAN && !good_vulkan(&surface, &a) => {}
                // A driver can offer a card and still not open it: then the next one.
                Ok(a) => match open(&a) {
                    Ok(d) => {
                        found = Some((surface, a, d));
                        break;
                    }
                    Err(e) => last = e,
                },
                Err(e) => last = format!("no GPU adapter: {e}"),
            }
        }
        let (surface, adapter, (device, queue)) = found.ok_or(last)?;
        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        let limits = adapter.limits();
        let deep = deep_features(&adapter);
        let offered = Depth::ALL.map(|d| {
            use wgpu::TextureUsages as U;
            let f = adapter.get_texture_format_features(d.format());
            let all = U::TEXTURE_BINDING | U::RENDER_ATTACHMENT | U::COPY_SRC | U::COPY_DST;
            d == Depth::U8 || (deep.contains(d.format().required_features()) && deep.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES | wgpu::Features::FLOAT32_FILTERABLE) && f.allowed_usages.contains(all) && f.flags.contains(wgpu::TextureFormatFeatureFlags::FILTERABLE))
        });

        let mut config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("surface not supported")?;
        config.format = config.format.remove_srgb_suffix();
        let caps = surface.get_capabilities(&adapter);
        // Lowest latency without tearing: mailbox when the driver has it.
        config.present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        config.desired_maximum_frame_latency = 1;
        surface.configure(&device, &config);

        let arena = UniformArena::new(&device);
        let linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("linear"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });

        // Stamps
        let stamp_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stamp"),
            source: wgpu::ShaderSource::Wgsl(STAMP_WGSL.into()),
        });
        let stamp_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stamp"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, false),
                tex_entry(1, true),
                tex_entry(2, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let tip_tex = Tex::mask(&device, "brush tip", TIP_SIZE, TIP_SIZE);
        let paper_tex = Tex::mask(&device, "paper texture", PAPER_SIZE, PAPER_SIZE);
        let repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("repeat"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            ..Default::default()
        });
        let stamp_globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stamp globals"),
            size: std::mem::size_of::<StampGlobals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let stamp_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stamp"),
            layout: &stamp_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: stamp_globals.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&tip_tex.view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&paper_tex.view) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::Sampler(&repeat) },
            ],
        });
        let stamp_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stamp"),
            bind_group_layouts: &[Some(&stamp_layout)],
            immediate_size: 0,
        });
        const STAMP_ATTRS: [wgpu::VertexAttribute; 8] = wgpu::vertex_attr_array![
            0 => Float32x2, 1 => Float32, 2 => Float32, 3 => Float32, 4 => Float32, 5 => Float32, 6 => Float32, 7 => Float32
        ];
        let stamp_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("stamp"),
            layout: Some(&stamp_pl),
            vertex: wgpu::VertexState {
                module: &stamp_module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<StampInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &STAMP_ATTRS,
                })],
            },
            fragment: Some(wgpu::FragmentState {
                module: &stamp_module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: MASK_FORMAT,
                    // coverage = src + dst * (1 - src): builds up towards 1, never past it
                    blend: Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::OVER,
                    }),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // Composite
        let comp_module = comp_module(&device);
        let comp_ulayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite uniforms"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true)],
        });
        let comp_tlayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("composite textures"),
            entries: &[tex_entry(0, false), tex_entry(1, false), tex_entry(2, false), tex_entry(3, false), tex_entry(4, false), tex_entry(5, false), tex_entry(6, false)],
        });
        let comp_pipeline_r8 = fullscreen_pipeline(
            &device,
            "composite r8",
            &comp_module,
            &[Some(&comp_ulayout), Some(&comp_tlayout)],
            SEL_FORMAT,
            None,
        );
        let comp_ubind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("composite uniforms"),
            layout: &comp_ulayout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &arena.buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<CompUniform>() as u64),
                }),
            }],
        });

        // View + thumbnails
        let view_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("view"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/view.wgsl").into()),
        });
        let view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("view"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let view_pipeline =
            fullscreen_pipeline(&device, "view", &view_module, &[Some(&view_layout)], config.format, None);
        let thumb_pipeline =
            fullscreen_pipeline(&device, "thumb", &view_module, &[Some(&view_layout)], THUMB_FORMAT, None);

        // Filters
        let filter_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("filter"),
            entries: &[
                uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true),
                tex_entry(1, false),
                tex_entry(2, false),
                tex_entry(3, false),
                // 256 x 1 lookup table for levels and curves.
                tex_entry(4, false),
            ],
        });

        // Free transform and smudge: one uniform and two textures each.
        let pair_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform + two textures"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true), tex_entry(1, false), tex_entry(2, false)],
        });
        let layouts = LayerLayouts { comp_u: comp_ulayout, comp_t: comp_tlayout, filter: filter_layout, pair: pair_layout };
        let layer_pipes = [OnceCell::from(LayerPipes::new(&device, &layouts, &comp_module, Depth::U8)), OnceCell::new(), OnceCell::new()];

        let white = Tex::new(
            &device,
            "white",
            1,
            1,
            SEL_FORMAT,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        );
        queue.write_texture(
            white.texture.as_image_copy(),
            &[255u8],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(1), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );

        Ok(Self {
            max_tex: limits.max_texture_dimension_2d,
            device,
            queue,
            surface,
            config,
            adapter_name,
            arena,
            linear,
            stamp_pipeline,
            stamp_layout,
            dynamics: std::cell::OnceCell::new(),
            clone_gpu: Default::default(),
            tone_gpu: Default::default(),
            dual_gpu: std::cell::OnceCell::new(),
            hist_gpu: std::cell::OnceCell::new(),
            style_gpu: std::cell::OnceCell::new(),
            stamp_globals,
            stamp_bind,
            tip_tex,
            paper_tex,
            layouts,
            layer_pipes,
            rich_pipes: Default::default(),
            fx: Default::default(),
            offered,
            comp_pipeline_r8,
            xform_r8: OnceCell::new(),
            comp_ubind,
            view_layout,
            view_pipeline,
            thumb_pipeline,
            white,
        })
    }

    /// Whether this graphics card can work at a bit depth.
    pub fn offers(&self, d: Depth) -> bool {
        self.offered[d as usize]
    }

    /// The pipelines that draw into layers of `d`.
    pub fn pipes(&self, d: Depth) -> &LayerPipes {
        self.layer_pipes[d as usize].get_or_init(|| LayerPipes::new(&self.device, &self.layouts, &comp_module(&self.device), d))
    }

    pub fn xform_mask_made(&self) -> bool {
        self.xform_r8.get().is_some()
    }

    /// The transform for layer masks.
    pub fn xform_mask(&self) -> &wgpu::RenderPipeline {
        self.xform_r8.get_or_init(|| {
            let source = wgpu::ShaderSource::Wgsl(include_str!("shaders/xform.wgsl").into());
            let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("transform mask"), source });
            pipeline_with(&self.device, "transform mask", &module, &[Some(&self.layouts.pair)], SEL_FORMAT, None, "fs_main", &[])
        })
    }

    /// The composite pass for a layer's adjustment (None: any other layer).
    pub fn comp_for(&self, d: Depth, a: Option<&crate::adjust::Adjust>) -> &wgpu::RenderPipeline {
        if a.is_none_or(|a| a.shade() < crate::rich::SHADE && a.fx().is_none()) {
            return &self.pipes(d).comp;
        }
        self.rich_pipes[d as usize][0].get_or_init(|| {
            let source = concat!(include_str!("shaders/composite.wgsl"), include_str!("shaders/adjust.wgsl"), include_str!("shaders/filtered.wgsl"));
            let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("composite rich"), source: wgpu::ShaderSource::Wgsl(source.into()) });
            layer_pipeline(&self.device, "composite rich", &module, &[Some(&self.layouts.comp_u), Some(&self.layouts.comp_t)], d, true)
        })
    }

    /// The filter pass with the formulas of rich.rs.
    pub fn rich_filter(&self, d: Depth) -> &wgpu::RenderPipeline {
        self.rich_pipes[d as usize][1].get_or_init(|| {
            let source = concat!(include_str!("shaders/filter.wgsl"), include_str!("shaders/adjust.wgsl"));
            let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("filter rich"), source: wgpu::ShaderSource::Wgsl(source.into()) });
            layer_pipeline(&self.device, "filter rich", &module, &[Some(&self.layouts.filter)], d, true)
        })
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.config.width = w;
        self.config.height = h;
        self.surface.configure(&self.device, &self.config);
    }

    pub fn encoder(&self, label: &str) -> wgpu::CommandEncoder {
        self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) })
    }

    /// Uploads the queued uniforms and submits.
    pub fn submit(&mut self, encoder: wgpu::CommandEncoder) {
        self.arena.flush(&self.queue);
        self.queue.submit(std::iter::once(encoder.finish()));
    }

    /// Waits until the graphics card is done with everything.
    pub fn wait(&self) {
        let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
    }

    pub fn view_bind(&self, tex: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("view"),
            layout: &self.view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &self.arena.buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<ViewUniform>() as u64),
                    }),
                },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tex) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.linear) },
            ],
        })
    }

    /// Reads a region of a colour texture back to the CPU as RGBA8 (blocking, tightly
    /// packed rows), whatever its bit depth is.
    pub fn read_rgba(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        match Depth::of(tex.format()) {
            Depth::U8 => self.read_bytes(tex, x, y, w, h, 4),
            d => self.read_rows(tex, [x, y, w, h], d.bytes() as u32, 4, |row, out| d.cast(row, Depth::U8, out)),
        }
    }

    /// Reads a region of a layer or composite as it is, in the bytes of its `Depth`.
    pub fn read_raw(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        self.read_bytes(tex, x, y, w, h, Depth::of(tex.format()).bytes() as u32)
    }

    /// Same for a one byte per pixel texture (layer masks).
    pub fn read_r8(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32) -> Vec<u8> {
        self.read_bytes(tex, x, y, w, h, 1)
    }

    fn read_bytes(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32, bpp: u32) -> Vec<u8> {
        self.read_rows(tex, [x, y, w, h], bpp, bpp, |row, out| out.extend_from_slice(row))
    }

    /// `f` appends each row to the result, `out_bpp` bytes a pixel.
    fn read_rows(&self, tex: &wgpu::Texture, [x, y, w, h]: [u32; 4], bpp: u32, out_bpp: u32, f: impl Fn(&[u8], &mut Vec<u8>)) -> Vec<u8> {
        let row = w * bpp;
        let size = w as usize * h as usize * out_bpp as usize;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        // Big pictures of more than 8 bits do not fit into one buffer: band after band.
        let band = ((self.device.limits().max_buffer_size / padded.max(1) as u64) as u32).clamp(1, h.max(1));
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: padded as u64 * band as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut out = Vec::with_capacity(size);
        for top in (0..h).step_by(band as usize) {
            let rows = band.min(h - top);
            let mut enc = self.encoder("readback");
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo {
                    texture: tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y: y + top, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded),
                        rows_per_image: Some(rows),
                    },
                },
                wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
            );
            self.queue.submit(std::iter::once(enc.finish()));
            let (tx, rx) = std::sync::mpsc::channel();
            buffer.map_async(wgpu::MapMode::Read, .., move |r| {
                let _ = tx.send(r);
            });
            let _ = self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            if let Ok(Ok(())) = rx.recv() {
                if let Ok(mapped) = buffer.slice(..).get_mapped_range() {
                    for r in 0..rows as usize {
                        let s = r * padded as usize;
                        f(&mapped[s..s + row as usize], &mut out);
                    }
                }
            }
            buffer.unmap();
        }
        out.resize(size, 0);
        out
    }

    /// Writes pixels that are already in the bytes of the texture's `Depth`.
    pub fn write_raw(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        self.write_bytes(tex, x, y, w, h, data, Depth::of(tex.format()).bytes() as u32);
    }

    /// Writes `bpp` bytes a pixel. RGBA8 (4) is converted for a texture of another depth.
    pub fn write_rgba(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32, data: &[u8], bpp: u32) {
        match Depth::of(tex.format()) {
            d if bpp == 4 && d != Depth::U8 => {
                let mut deep = Vec::new();
                Depth::U8.cast(data, d, &mut deep);
                self.write_raw(tex, x, y, w, h, &deep);
            }
            _ => self.write_bytes(tex, x, y, w, h, data, bpp),
        }
    }

    /// Fills a whole texture with bytes in its own format.
    pub fn write_exact(&self, tex: &wgpu::Texture, w: u32, h: u32, data: &[u8]) {
        self.write_bytes(tex, 0, 0, w, h, data, tex.format().block_copy_size(None).unwrap_or(4));
    }

    #[allow(clippy::too_many_arguments)]
    fn write_bytes(&self, tex: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32, data: &[u8], bpp: u32) {
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * bpp), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
}

pub fn copy_region(
    enc: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    src_xy: (u32, u32),
    dst: &wgpu::Texture,
    dst_xy: (u32, u32),
    w: u32,
    h: u32,
) {
    if w == 0 || h == 0 {
        return;
    }
    enc.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: src,
            mip_level: 0,
            origin: wgpu::Origin3d { x: src_xy.0, y: src_xy.1, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: dst,
            mip_level: 0,
            origin: wgpu::Origin3d { x: dst_xy.0, y: dst_xy.1, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
}

/// Starts a render pass that keeps the target's contents.
pub fn load_pass<'a>(enc: &'a mut wgpu::CommandEncoder, view: &'a wgpu::TextureView, label: &str) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

pub fn clear_pass(enc: &mut wgpu::CommandEncoder, view: &wgpu::TextureView, color: wgpu::Color) {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("clear"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(color), store: wgpu::StoreOp::Store },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
}
