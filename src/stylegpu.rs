//! Drawing layer styles. Every effect behind the layer (shadow, glow, stroke) is kept as a
//! one byte per pixel coverage picture as big as the layer's paint plus the effect's
//! reach; the compositor draws it in the effect's colour and blend mode. Effects inside
//! the layer are baked into one copy of its paint. Only what changed is worked out again,
//! tile by tile, so the working textures stay small, and they go once nothing changes any
//! more. A layer without a style costs nothing, and the pipelines are made on first use.

use crate::canvas::{IRect, Layer};
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use crate::fill::Fill;
use crate::style::{self, Fx, Style};
use crate::stylemore::{self as more, Item, Paint};

const SEED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;
/// Heights of a bevel: a byte would show as steps in its slopes.
const HEIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// Document pixels worked on at once, along each side.
const TILE: i32 = 512;
/// Uniform slots one effect can need for a tile.
const TILE_SLOTS: usize = 96;

mod mode {
    pub const SEED: u32 = 0;
    pub const JUMP: u32 = 1;
    pub const SHAPE: u32 = 0;
    pub const BLUR_X: u32 = 1;
    pub const BLUR_Y: u32 = 2;
    pub const PLACE: u32 = 3;
    pub const EDGE: u32 = 4;
    pub const DEEP: u32 = 5;
    pub const HEIGHT: u32 = 6;
    pub const SHADE: u32 = 7;
    pub const SATIN: u32 = 8;
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct FxUniform {
    win: [i32; 2],
    org: [i32; 2],
    dim: [i32; 2],
    shift: [i32; 2],
    mode: u32,
    inner: u32,
    step: i32,
    f: i32,
    grow: f32,
    radius: f32,
    kind: u32,
    lit: u32,
    light: [f32; 4],
}

/// Pipelines for the effects.
pub struct StyleGpu {
    layout: wgpu::BindGroupLayout,
    seed: wgpu::RenderPipeline,
    cover: wgpu::RenderPipeline,
    height: wgpu::RenderPipeline,
    /// Stands in where a pass reads no seeds.
    no_seeds: Tex,
}

impl StyleGpu {
    fn new(gpu: &Gpu) -> Self {
        let d = &gpu.device;
        let module = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("style"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/style.wgsl").into()),
        });
        let mut seeds = gpu::tex_entry(2, false);
        if let wgpu::BindingType::Texture { sample_type, .. } = &mut seeds.ty {
            *sample_type = wgpu::TextureSampleType::Uint;
        }
        let layout = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("style"),
            entries: &[gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true), gpu::tex_entry(1, false), seeds, gpu::tex_entry(3, false)],
        });
        let make = |entry: &str, format| {
            let pl = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("style"), bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let seed = make("fs_seed", SEED_FORMAT);
        let cover = make("fs_cover", gpu::SEL_FORMAT);
        let height = make("fs_cover", HEIGHT_FORMAT);
        let no_seeds = Tex::editable(d, "no seeds", 1, 1, SEED_FORMAT);
        Self { layout, seed, cover, height, no_seeds }
    }
}

/// A texture and the document position of its top left corner.
pub struct Placed {
    pub tex: Tex,
    pub org: [i32; 2],
}

impl Placed {
    fn rect(&self) -> IRect {
        IRect::new(self.org[0], self.org[1], self.org[0] + self.tex.w as i32, self.org[1] + self.tex.h as i32)
    }
}

/// What the baked pictures were made from.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Key {
    pub rev: u64,
    pub mask: bool,
    /// A stroke or preview was shown on the layer.
    pub live: bool,
    /// Number of the picture keyframes made of it, 0 for none.
    pub moved: u64,
}

/// The picture of one effect behind the layer.
struct Behind {
    /// The effect in the style, and for a bevel its lit (1) or dark (0) side.
    id: usize,
    part: u8,
    pic: Option<Placed>,
}

/// How an effect's picture is drawn.
#[derive(Clone, Copy)]
pub struct Look {
    pub color: [f32; 3],
    pub opacity: f32,
    pub mode: u32,
    /// The picture has colours of its own (a gradient or pattern).
    pub painted: bool,
}

impl Look {
    fn of(i: &Item, part: u8) -> Self {
        match i.bevel {
            Some(b) if part == 0 => {
                let f = Fx { blend: b.dark_blend, color: b.dark, opacity: b.dark_opacity, ..*i.fx };
                Self { color: f.color, opacity: f.opacity, mode: f.draw_mode(), painted: false }
            }
            _ if i.paint.is_some() => Self { color: [0.0; 3], opacity: i.fx.opacity, mode: i.fx.blend, painted: true },
            _ => Self { color: i.fx.color, opacity: i.fx.opacity, mode: i.fx.draw_mode(), painted: false },
        }
    }
}

/// The pictures an effect needs: a bevel has a dark and a lit side.
fn parts(i: &Item) -> &'static [u8] {
    match i.bevel {
        None => &[1],
        Some(b) if b.dark_opacity <= 0.0 => &[1],
        Some(_) if i.fx.opacity <= 0.0 => &[0],
        Some(_) => &[0, 1],
    }
}

struct Baked {
    key: Key,
    set: Style,
    /// Where the layer has paint (it may have less).
    content: IRect,
    /// `content` was only guessed; looked at again once nothing happens.
    loose: bool,
    /// Bottom to top.
    behind: Vec<Behind>,
    front: Option<Placed>,
    /// What gradients and patterns were placed by.
    ink: IRect,
}

/// A layer's style and the pictures made for it.
pub struct Styled {
    pub set: Style,
    baked: Option<Box<Baked>>,
    /// Known bounds of the paint for the next full bake.
    hint: Option<IRect>,
    /// A group: what its picture was made from (canvas/groupfx.rs).
    pub(crate) flat: Option<Key>,
    /// Exact bounds of the paint, kept only for a gradient or pattern placed by them.
    ink: Option<IRect>,
    /// Tables of the gradients and patterns, kept while something changes.
    tables: Vec<(Fill, Tex)>,
}

impl Styled {
    pub fn new(set: Style) -> Box<Self> {
        Box::new(Self { set, baked: None, hint: None, flat: None, ink: None, tables: Vec::new() })
    }

    /// Frees everything that can be worked out again (hidden layers, the history).
    pub fn free(&mut self) {
        self.baked = None;
        self.flat = None;
        self.ink = None;
        self.tables = Vec::new();
    }

    /// The layer with its inner effects, when it has any: drawn instead of its pixels.
    pub(crate) fn front(&self) -> Option<&Placed> {
        self.baked.as_ref()?.front.as_ref()
    }

    /// GPU bytes held for the effects.
    pub fn bytes(&self) -> u64 {
        let t: u64 = self.tables.iter().map(|t| t.1.bytes()).sum();
        t + self.baked.as_ref().map_or(0, |b| b.behind.iter().filter_map(|b| b.pic.as_ref()).chain(b.front.iter()).map(|p| p.tex.bytes()).sum())
    }
}

/// Working textures shared by all styled layers, kept only while something changes.
#[derive(Default)]
pub struct StyleTmp {
    /// The layer's look in the window around a tile.
    src: Option<Tex>,
    seeds: Option<[Tex; 2]>,
    grid: Option<[Tex; 2]>,
    /// A bevel's heights.
    height: Option<[Tex; 2]>,
    /// One tile: coverage, and the layer's paint before and after an inner effect.
    cover: Option<Tex>,
    tile: Option<[Tex; 2]>,
}

fn grown(r: IRect, by: i32, shift: [i32; 2]) -> IRect {
    if r.is_empty() {
        return IRect::EMPTY;
    }
    IRect::new(r.x0 - by + shift[0], r.y0 - by + shift[1], r.x1 + by + shift[0], r.y1 + by + shift[1])
}

fn contains(a: &IRect, b: &IRect) -> bool {
    b.is_empty() || (a.x0 <= b.x0 && a.y0 <= b.y0 && a.x1 >= b.x1 && a.y1 >= b.y1)
}

fn area(r: &IRect) -> u64 {
    r.w() as u64 * r.h() as u64
}

/// How far an effect reaches beyond the paint, and how far it is moved.
fn reach(i: &Item) -> (i32, [i32; 2]) {
    let f = i.fx;
    match i.kind {
        more::SATIN => (f.size.ceil() as i32 + 2 + far(f.shift()), [0, 0]),
        more::BEVEL => ((f.size + i.bevel.map_or(0.0, |b| rounding(f, b))).ceil() as i32 + 3, [0, 0]),
        style::STROKE => (stroke_grow(f).ceil() as i32 + 2, [0, 0]),
        style::SHADOW | style::INNER_SHADOW => (f.size.ceil() as i32 + 2, f.shift()),
        _ => (f.size.ceil() as i32 + 2, [0, 0]),
    }
}

fn far(s: [i32; 2]) -> i32 {
    s[0].abs().max(s[1].abs())
}

/// How much the edges of a bevel are smoothed.
fn rounding(f: &Fx, b: &more::Bevel) -> f32 {
    b.soften + if b.hard { 0.0 } else { f.size * 0.5 }
}

/// Wide blurs run on a coarser grid: at most 16 steps to each side.
fn coarser(blur: f32) -> i32 {
    let mut c = 1;
    while blur / c as f32 > 16.0 {
        c *= 2;
    }
    c
}

/// Sets `u` up to draw `p`, placed by `ink` or the whole picture.
fn place_paint(p: &Paint, u: &mut CompUniform, ink: IRect, doc: IRect) {
    let r = if p.align && !ink.is_empty() { ink } else { doc };
    p.fill.setup(u, r.w(), r.h());
    let (x, y) = (r.x0 as f32, r.y0 as f32);
    let [_, a, b, e] = u.color;
    u.color[3] = e - a * x - b * y;
    u.pad[1] = (f32::from_bits(u.pad[1] as u32) + b * x - a * y).to_bits() as i32;
}

/// The texture of `fill` in `tables`.
fn table<'a>(tables: &'a [(Fill, Tex)], fill: &Fill) -> Option<&'a Tex> {
    tables.iter().find(|t| t.0.same_table(fill)).map(|t| &t.1)
}

fn stroke_grow(f: &Fx) -> f32 {
    if f.pos == style::CENTER { f.size * 0.5 } else { f.size }
}

fn tiles(r: IRect) -> impl Iterator<Item = IRect> {
    let (nx, ny) = ((r.w() as i32 + TILE - 1) / TILE, (r.h() as i32 + TILE - 1) / TILE);
    (0..ny).flat_map(move |j| {
        (0..nx).map(move |i| {
            let (x, y) = (r.x0 + i * TILE, r.y0 + j * TILE);
            IRect::new(x, y, (x + TILE).min(r.x1), (y + TILE).min(r.y1))
        })
    })
}

/// Makes sure `slot` covers `need`, keeping what it already holds.
fn fit(gpu: &Gpu, enc: &mut wgpu::CommandEncoder, slot: &mut Option<Placed>, need: IRect, format: wgpu::TextureFormat, label: &str) {
    if let Some(p) = slot {
        if contains(&p.rect(), &need) && area(&p.rect()) <= area(&need) * 2 {
            return;
        }
    }
    let new = Placed { tex: Tex::editable(&gpu.device, label, need.w(), need.h(), format), org: [need.x0, need.y0] };
    if let Some(p) = slot {
        let r = p.rect().intersect(&need);
        if !r.is_empty() {
            let at = |o: [i32; 2]| ((r.x0 - o[0]) as u32, (r.y0 - o[1]) as u32);
            gpu::copy_region(enc, &p.tex.texture, at(p.org), &new.tex.texture, at(new.org), r.w(), r.h());
        }
    }
    *slot = Some(new);
}

fn window(tile: IRect, shift: [i32; 2], by: i32) -> IRect {
    let r = grown(tile, by, [-shift[0], -shift[1]]);
    let down = |v: i32| v.div_euclid(16) * 16;
    IRect::new(down(r.x0), down(r.y0), down(r.x1 + 15), down(r.y1 + 15))
}

fn grow_tex(gpu: &Gpu, slot: &mut Option<Tex>, side: u32, format: wgpu::TextureFormat, label: &str) {
    if slot.as_ref().is_none_or(|t| t.w < side) {
        *slot = Some(Tex::editable(&gpu.device, label, side, side, format));
    }
}

fn grow_pair(gpu: &Gpu, slot: &mut Option<[Tex; 2]>, side: u32, format: wgpu::TextureFormat, label: &str) {
    if slot.as_ref().is_none_or(|t| t[0].w < side) {
        *slot = Some([0, 1].map(|_| Tex::editable(&gpu.device, label, side, side, format)));
    }
}

/// Which of the effect shader's pipelines.
#[derive(Clone, Copy, PartialEq)]
enum Pipe {
    Seed,
    Cover,
    Height,
}

/// Finds the nearest edge for every pixel of the window (jump flooding, with one extra
/// round of single steps to clean up). Returns which of `s` holds the result.
fn flood(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, src: &Tex, s: &[Tex; 2], u: &FxUniform) -> usize {
    let all = IRect::new(0, 0, u.dim[0], u.dim[1]);
    pass(gpu, enc, Pipe::Seed, &s[0].view, all, &FxUniform { mode: mode::SEED, ..*u }, &src.view, None, None);
    let mut cur = 0;
    let mut step = (u.grow.ceil() as u32 + 2).next_power_of_two() as i32;
    let mut last = false;
    loop {
        pass(gpu, enc, Pipe::Seed, &s[1 - cur].view, all, &FxUniform { mode: mode::JUMP, step, ..*u }, &src.view, Some(&s[cur].view), None);
        cur = 1 - cur;
        if last {
            return cur;
        }
        last = step == 1;
        step = (step / 2).max(1);
    }
}

/// One pass of the effect shader into `target`, inside `at` (target pixels).
#[allow(clippy::too_many_arguments)]
fn pass(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, pipe: Pipe, target: &wgpu::TextureView, at: IRect, u: &FxUniform, src: &wgpu::TextureView, seeds: Option<&wgpu::TextureView>, blur: Option<&wgpu::TextureView>) {
    let off = gpu.arena.push(u);
    let sg = gpu.style_gpu.get_or_init(|| StyleGpu::new(gpu));
    let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("style"),
        layout: &sg.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &gpu.arena.buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<FxUniform>() as u64),
                }),
            },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(seeds.unwrap_or(&sg.no_seeds.view)) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(blur.unwrap_or(&gpu.white.view)) },
        ],
    });
    let mut pass = gpu::load_pass(enc, target, "style");
    pass.set_pipeline(match pipe {
        Pipe::Seed => &sg.seed,
        Pipe::Cover => &sg.cover,
        Pipe::Height => &sg.height,
    });
    pass.set_bind_group(0, &bind, &[off]);
    pass.set_scissor_rect(at.x0 as u32, at.y0 as u32, at.w(), at.h());
    pass.draw(0..3, 0..1);
}

impl crate::canvas::Canvas {
    /// The layer as it looks without its style (stroke, preview and mask included) in the
    /// document window `win`, at the top left of `target`.
    fn style_source(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, layer: &Layer, win: IRect, target: &wgpu::TextureView) {
        gpu::clear_pass(enc, target, wgpu::Color::TRANSPARENT);
        let r = win.intersect(&self.full());
        if r.is_empty() {
            return;
        }
        let (mut u, lmask) = self.layer_uniform(layer);
        u.flags |= cflag::BAKE;
        let (view, org) = self.shown(layer);
        u.offset = org;
        u.origin = [win.x0, win.y0];
        if lmask.is_some() {
            u.flags |= cflag::LMASK;
        }
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &gpu.white.view, view, None, lmask.map(|m| &m.view));
        let mut pass = gpu::load_pass(enc, target, "style source");
        pass.set_pipeline(&gpu.pipes(self.depth).comp);
        pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
        pass.set_bind_group(1, &bind, &[]);
        pass.set_scissor_rect((r.x0 - win.x0) as u32, (r.y0 - win.y0) as u32, r.w(), r.h());
        pass.draw(0..3, 0..1);
    }

    /// Works out how strongly an effect covers `tile` and writes it into `target`, whose
    /// top left corner is at `org`.
    #[allow(clippy::too_many_arguments)]
    fn style_cover(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, it: &Item, inner: bool, part: u8, tile: IRect, target: &wgpu::TextureView, org: [i32; 2]) {
        if let Some(b) = it.bevel {
            return self.style_bevel(gpu, enc, tmp, layer, it.fx, b, part, tile, target, org);
        }
        let (k, f) = (it.kind, it.fx);
        let satin = k == more::SATIN;
        let shift = if satin { f.shift() } else { reach(it).1 };
        let (grow, blur) = match k {
            style::STROKE => (stroke_grow(f), 0.0),
            more::SATIN => (0.0, f.size),
            _ => f.grow_blur(),
        };
        let c = coarser(blur);
        let by = f.size.ceil() as i32 + 3 + if c > 1 { 2 * c } else { 0 };
        // Satin looks to both sides, a shadow only to one.
        let win = if satin { window(tile, [0, 0], by + far(shift)) } else { window(tile, shift, by) };
        let side = win.w().max(win.h()).next_multiple_of(128);
        grow_tex(gpu, &mut tmp.src, side, self.depth.format(), "style source");
        let Some(src) = &tmp.src else { return };
        self.style_source(gpu, enc, layer, win, &src.view);
        let (w, h) = (win.w() as i32, win.h() as i32);
        let kind = (satin && f.pos == 1) as u32;
        let mut u = FxUniform { win: [win.x0, win.y0], org, dim: [w, h], shift, mode: 0, inner: inner as u32, step: 0, f: c, grow, radius: blur / c as f32, kind, lit: 0, light: [0.0; 4] };
        let mut cur = 0;
        if grow > 0.0 {
            grow_pair(gpu, &mut tmp.seeds, side, SEED_FORMAT, "style seeds");
            let Some(s) = &tmp.seeds else { return };
            cur = flood(gpu, enc, src, s, &u);
        }
        let seeds = tmp.seeds.as_ref().filter(|_| grow > 0.0).map(|s| &s[cur].view);
        let out = IRect::new(tile.x0 - org[0], tile.y0 - org[1], tile.x1 - org[0], tile.y1 - org[1]);
        if k == style::STROKE {
            pass(gpu, enc, Pipe::Cover, target, out, &FxUniform { mode: mode::EDGE, ..u }, &src.view, seeds, None);
            return;
        }
        grow_pair(gpu, &mut tmp.grid, side.div_ceil(c as u32), gpu::SEL_FORMAT, "style blur");
        let Some(g) = &tmp.grid else { return };
        let small = IRect::new(0, 0, w / c, h / c);
        pass(gpu, enc, Pipe::Cover, &g[0].view, small, &FxUniform { mode: mode::SHAPE, ..u }, &src.view, seeds, None);
        u.dim = [w / c, h / c];
        if blur > 0.0 {
            pass(gpu, enc, Pipe::Cover, &g[1].view, small, &FxUniform { mode: mode::BLUR_X, ..u }, &src.view, None, Some(&g[0].view));
            pass(gpu, enc, Pipe::Cover, &g[0].view, small, &FxUniform { mode: mode::BLUR_Y, ..u }, &src.view, None, Some(&g[1].view));
        }
        let last = if satin { mode::SATIN } else { mode::PLACE };
        pass(gpu, enc, Pipe::Cover, target, out, &FxUniform { mode: last, ..u }, &src.view, None, Some(&g[0].view));
    }

    /// The lit or dark side of a bevel in `tile`: the distance to the edge gives a height,
    /// the slope of the height how much light it gets.
    #[allow(clippy::too_many_arguments)]
    fn style_bevel(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, f: &Fx, b: &more::Bevel, part: u8, tile: IRect, target: &wgpu::TextureView, org: [i32; 2]) {
        let size = f.size.max(1.0);
        let blur = rounding(f, b);
        let c = coarser(blur);
        let win = window(tile, [0, 0], (size + blur).ceil() as i32 + 3 + 2 * c);
        let side = win.w().max(win.h()).next_multiple_of(128);
        grow_tex(gpu, &mut tmp.src, side, self.depth.format(), "style source");
        grow_pair(gpu, &mut tmp.seeds, side, SEED_FORMAT, "style seeds");
        grow_pair(gpu, &mut tmp.height, side.div_ceil(c as u32), HEIGHT_FORMAT, "style height");
        let (Some(src), Some(s), Some(g)) = (&tmp.src, &tmp.seeds, &tmp.height) else { return };
        self.style_source(gpu, enc, layer, win, &src.view);
        let (w, h) = (win.w() as i32, win.h() as i32);
        let (sin, cos) = f.angle.to_radians().sin_cos();
        let (up, flat) = b.altitude.to_radians().sin_cos();
        let tall = b.depth * if b.kind == more::PILLOW { size * 0.5 } else { size } * if b.down { -1.0 } else { 1.0 };
        let mut u = FxUniform {
            win: [win.x0, win.y0],
            org,
            dim: [w, h],
            shift: [0, 0],
            mode: 0,
            inner: 1,
            step: 0,
            f: c,
            grow: size,
            radius: blur / c as f32,
            kind: b.kind as u32,
            lit: part as u32,
            light: [cos * flat, -sin * flat, up, tall],
        };
        let small = IRect::new(0, 0, w / c, h / c);
        if b.kind != more::OUTER {
            let k = flood(gpu, enc, src, s, &u);
            pass(gpu, enc, Pipe::Height, &g[1].view, small, &FxUniform { mode: mode::DEEP, ..u }, &src.view, Some(&s[k].view), None);
        }
        u.inner = 0;
        let k = if b.kind != more::INNER { flood(gpu, enc, src, s, &u) } else { 0 };
        pass(gpu, enc, Pipe::Height, &g[0].view, small, &FxUniform { mode: mode::HEIGHT, ..u }, &src.view, Some(&s[k].view), Some(&g[1].view));
        u.dim = [w / c, h / c];
        if blur > 0.0 {
            pass(gpu, enc, Pipe::Height, &g[1].view, small, &FxUniform { mode: mode::BLUR_X, ..u }, &src.view, None, Some(&g[0].view));
            pass(gpu, enc, Pipe::Height, &g[0].view, small, &FxUniform { mode: mode::BLUR_Y, ..u }, &src.view, None, Some(&g[1].view));
        }
        let out = IRect::new(tile.x0 - org[0], tile.y0 - org[1], tile.x1 - org[0], tile.y1 - org[1]);
        pass(gpu, enc, Pipe::Cover, target, out, &FxUniform { mode: mode::SHADE, ..u }, &src.view, None, Some(&g[0].view));
    }

    /// One tile of an effect behind the layer that has a gradient or pattern.
    #[allow(clippy::too_many_arguments)]
    fn style_painted(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, it: &Item, paint: &Paint, table: &Tex, ink: IRect, tile: IRect, p: &Placed) {
        grow_tex(gpu, &mut tmp.cover, TILE as u32, gpu::SEL_FORMAT, "style cover");
        let Some(cover) = tmp.cover.take() else { return };
        let org = [tile.x0, tile.y0];
        self.style_cover(gpu, enc, tmp, layer, it, false, 1, tile, &cover.view, org);
        let mut u = CompUniform { color: [0.0; 4], layer_opacity: 1.0, stroke_opacity: 0.0, mode: 0, flags: cflag::BAKE | cflag::LMASK | cflag::GROUP, offset: [0, 0], origin: p.org, clip_off: org, pad: [0, 0] };
        place_paint(paint, &mut u, ink, self.full());
        let at = IRect::new(tile.x0 - p.org[0], tile.y0 - p.org[1], tile.x1 - p.org[0], tile.y1 - p.org[1]);
        self.style_draw(gpu, enc, &u, &gpu.white.view.clone(), &table.view, Some(&cover.view), &p.tex.view, at);
        tmp.cover = Some(cover);
    }

    /// One pass of the compositor for the style pictures.
    #[allow(clippy::too_many_arguments)]
    fn style_draw(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, u: &CompUniform, below: &wgpu::TextureView, layer: &wgpu::TextureView, cover: Option<&wgpu::TextureView>, target: &wgpu::TextureView, at: IRect) {
        let off = gpu.arena.push(u);
        let bind = self.comp_bind(gpu, below, layer, None, cover);
        let mut pass = gpu::load_pass(enc, target, "style");
        pass.set_pipeline(&gpu.pipes(self.depth).comp);
        pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
        pass.set_bind_group(1, &bind, &[]);
        pass.set_scissor_rect(at.x0 as u32, at.y0 as u32, at.w(), at.h());
        pass.draw(0..3, 0..1);
    }

    /// The layer's paint with its overlays and inner effects, for one tile of `front`.
    #[allow(clippy::too_many_arguments)]
    fn style_front(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, set: &Style, tables: &[(Fill, Tex)], ink: IRect, tile: IRect, front: &Placed) {
        grow_pair(gpu, &mut tmp.tile, TILE as u32, self.depth.format(), "style tile");
        grow_tex(gpu, &mut tmp.cover, TILE as u32, gpu::SEL_FORMAT, "style cover");
        // Taken out so the coverage passes can use the rest of the working textures.
        let (Some(pair), Some(cover)) = (tmp.tile.take(), tmp.cover.take()) else { return };
        let org = [tile.x0, tile.y0];
        self.style_source(gpu, enc, layer, tile, &pair[0].view);
        let mut cur = 0;
        for it in set.shown().filter(|i| i.inside()) {
            // An overlay covers all of the layer.
            let all = matches!(it.kind, style::OVERLAY | more::GRADIENT | more::PATTERN);
            for &part in parts(&it) {
                Self::style_room(gpu, enc);
                if !all {
                    self.style_cover(gpu, enc, tmp, layer, &it, true, part, tile, &cover.view, org);
                }
                let look = Look::of(&it, part);
                let mut u = CompUniform {
                    color: [look.color[0], look.color[1], look.color[2], 1.0],
                    layer_opacity: look.opacity,
                    stroke_opacity: 0.0,
                    mode: if look.painted { look.mode } else if let (Some(b), 0) = (it.bevel, part) { b.dark_blend } else { it.fx.blend },
                    flags: cflag::HAS_BELOW | cflag::ATOP,
                    offset: org,
                    origin: org,
                    clip_off: [0, 0],
                    pad: [0, 0],
                };
                let at = IRect::new(0, 0, tile.w() as i32, tile.h() as i32);
                let (below, target) = (&pair[cur].view, &pair[1 - cur].view);
                match it.paint {
                    Some(p) => {
                        let Some(t) = table(tables, &p.fill) else { continue };
                        place_paint(p, &mut u, ink, self.full());
                        if !all {
                            u.flags |= cflag::LMASK | cflag::GROUP;
                            u.clip_off = org;
                        }
                        self.style_draw(gpu, enc, &u, below, &t.view, (!all).then_some(&cover.view), target, at);
                    }
                    None => {
                        u.flags |= cflag::COVER | if all { cflag::MASK_FULL } else { 0 };
                        self.style_draw(gpu, enc, &u, below, &cover.view, None, target, at);
                    }
                }
                cur = 1 - cur;
            }
        }
        let at = ((tile.x0 - front.org[0]) as u32, (tile.y0 - front.org[1]) as u32);
        gpu::copy_region(enc, &pair[cur].texture, (0, 0), &front.tex.texture, at, tile.w(), tile.h());
        tmp.tile = Some(pair);
        tmp.cover = Some(cover);
    }

    /// Submits what is recorded so far when    /// Submits what is recorded so far when the next tile might not find enough room for
    /// its uniforms.
    fn style_room(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder) {
        if gpu.arena.room() < TILE_SLOTS {
            let done = std::mem::replace(enc, gpu.encoder("style"));
            gpu.submit(done);
        }
    }

    /// Brings the pictures of every styled layer up to date and frees those of hidden
    /// layers (those in `force` are made even when hidden). Runs before each composite; what has to
    /// be redrawn because of it is added to the dirty region.
    pub(crate) fn bake_styles(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, force: std::ops::Range<usize>) {
        if self.layers.iter().all(|l| l.style.is_none()) {
            return;
        }
        let dirty = if self.full_dirty { Some(self.full()) } else { self.dirty };
        for i in 0..self.layers.len() {
            let Some(mut st) = self.layers[i].style.take() else { continue };
            // Effects of layers in a group change what the group looks like.
            let dirty = if self.layers[i].group && !self.full_dirty { self.dirty } else { dirty };
            if !st.set.live() || !(force.contains(&i) || self.shows(i)) {
                st.free();
                self.drop_group_look(gpu, i);
            } else if let Some(r) = self.bake_style(gpu, enc, i, &mut st, dirty) {
                self.mark_dirty(r);
            }
            self.layers[i].style = Some(st);
        }
    }

    /// Updates one layer's pictures; returns the document area that looks different.
    fn bake_style(&mut self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, i: usize, st: &mut Styled, dirty: Option<IRect>) -> Option<IRect> {
        if self.layers[i].group {
            self.group_look(gpu, enc, i, st, dirty);
        }
        let live = self.live_look(i);
        // Somewhere else on this frame: nothing of the old pictures is right any more.
        if st.baked.as_ref().is_some_and(|b| b.key.moved != self.posed.area(self.layers[i].id).map_or(0, |m| m.1)) {
            (st.baked, st.ink) = (None, None);
        }
        if !st.set.aligned() {
            st.ink = None;
        } else if st.ink.is_none() {
            // The picture of a group is still on its way to the card.
            let done = std::mem::replace(enc, gpu.encoder("style"));
            gpu.submit(done);
            st.ink = Some(self.ink_of(gpu, i));
        }
        let l = &self.layers[i];
        let moved = self.posed.area(l.id);
        let key = Key { rev: self.look_rev(i), mask: l.live_mask().is_some(), live, moved: moved.map_or(0, |m| m.1) };
        let whole = IRect::new(l.origin[0], l.origin[1], l.origin[0] + l.tex.w as i32, l.origin[1] + l.tex.h as i32);
        let fresh = st.baked.is_none();
        // The part of the layer that changed since the last time.
        let mut changed = None;
        let mut b = match st.baked.take() {
            Some(mut b) => {
                // A stroke or preview changes only what it marks.
                if live {
                    changed = dirty;
                } else if key != b.key {
                    changed = dirty.or(Some(self.full()));
                }
                if let Some(d) = changed {
                    if !contains(&b.content, &d) {
                        // A stroke keeps growing: give it the whole layer at once.
                        b.content = if live { self.full() } else { b.content.union(&d.intersect(&self.full())) };
                        b.loose = true;
                    }
                    // Its bounds may be others now.
                    b.loose |= st.ink.is_some();
                    b.key = key;
                }
                b
            }
            None => {
                let content = match st.hint.take() {
                    _ if live => self.full(),
                    _ if moved.is_some() => moved.map_or(whole, |m| m.0),
                    Some(h) => h,
                    // Looked at once nothing happens, its picture is still being made.
                    None if l.group => self.full(),
                    None if !self.is_full(i) => whole,
                    None if l.fill.is_some() => self.fill_bounds(gpu, i),
                    None => self.depth.bounds(&gpu.read_raw(&l.tex.texture, 0, 0, self.w, self.h), self.w),
                };
                Box::new(Baked { key, set: st.set.clone(), content, loose: live || l.group, behind: Vec::new(), front: None, ink: IRect::EMPTY })
            }
        };
        let ink = st.ink.unwrap_or(IRect::EMPTY);
        let restyled = st.set != b.set || ink != b.ink;
        if (changed.is_none() && !restyled && !fresh) || b.content.is_empty() {
            b.set = st.set.clone();
            st.baked = Some(b);
            return None;
        }
        st.tables.retain(|t| st.set.shown().any(|i| i.paint.is_some_and(|p| p.fill.same_table(&t.0))));
        for p in st.set.shown().filter_map(|i| i.paint) {
            if table(&st.tables, &p.fill).is_none() {
                st.tables.push((p.fill.clone(), self.fill_tex(gpu, &p.fill)));
            }
        }
        let (max, doc) = (gpu.max_tex, self.full());
        let room = |r: IRect| if r.w() > max || r.h() > max { r.intersect(&doc) } else { r };
        let mut tmp = self.style_tmp.take().unwrap_or_default();
        let l = &self.layers[i];
        let mut seen: Option<IRect> = None;
        let mut add = |r: IRect| seen = Some(seen.map_or(r, |s: IRect| s.union(&r)));
        // A gradient or pattern placed by the paint moves with its bounds.
        let moved = |i: &Item| ink != b.ink && i.paint.is_some_and(|p| p.align);
        let mut old = std::mem::take(&mut b.behind);
        for (it, part_no) in st.set.shown().filter(|i| i.behind()).flat_map(|i| parts(&i).iter().map(move |&p| (i, p))) {
            let (by, shift) = reach(&it);
            let mut slot = Behind { id: it.id, part: part_no, pic: None };
            let same = !fresh && !moved(&it) && b.set.on && b.set.item(it.id).is_some_and(|o| o.same_shape(&it));
            if let Some(o) = old.iter_mut().find(|o| same && (o.id, o.part) == (it.id, part_no)) {
                slot.pic = o.pic.take();
            }
            let redo = slot.pic.is_none();
            let part = match changed {
                _ if redo => IRect::EMPTY,
                Some(d) => grown(d, by, shift),
                None => {
                    b.behind.push(slot);
                    continue;
                }
            };
            let format = if it.paint.is_some() { self.depth.format() } else { gpu::SEL_FORMAT };
            fit(gpu, enc, &mut slot.pic, room(grown(b.content, by, shift)), format, "style");
            b.behind.push(slot);
            let Some(p) = b.behind.last().and_then(|b| b.pic.as_ref()) else { continue };
            let part = if redo { p.rect() } else { part.intersect(&p.rect()) };
            if part.is_empty() {
                continue;
            }
            for t in tiles(part) {
                Self::style_room(gpu, enc);
                match it.paint.map(|p| (p, table(&st.tables, &p.fill))) {
                    Some((paint, Some(tex))) => self.style_painted(gpu, enc, &mut tmp, l, &it, paint, tex, ink, t, p),
                    _ => self.style_cover(gpu, enc, &mut tmp, l, &it, false, part_no, t, &p.tex.view, p.org),
                }
            }
            add(part);
        }
        if !st.set.inner() {
            b.front = None;
        } else {
            let inside = |s: &Style| s.shown().filter(|i| i.inside()).map(|i| (i.kind, *i.fx, i.paint.cloned(), i.bevel.copied())).collect::<Vec<_>>();
            let same = inside(&b.set) == inside(&st.set) && !st.set.shown().any(|i| i.inside() && moved(&i));
            let redo = fresh || b.front.is_none() || !same;
            if redo || changed.is_some() {
                if redo {
                    b.front = None;
                }
                fit(gpu, enc, &mut b.front, b.content, self.depth.format(), "styled layer");
                if let Some(p) = &b.front {
                    let mut part = changed.unwrap_or(IRect::EMPTY);
                    if !redo {
                        for it in st.set.shown().filter(|i| i.inside()) {
                            let (by, shift) = reach(&it);
                            part = part.union(&grown(changed.unwrap_or(IRect::EMPTY), by, shift));
                        }
                    }
                    let part = if redo { p.rect() } else { part.intersect(&p.rect()) };
                    if !part.is_empty() {
                        for t in tiles(part) {
                            Self::style_room(gpu, enc);
                            self.style_front(gpu, enc, &mut tmp, l, &st.set, &st.tables, ink, t, p);
                        }
                        add(part);
                    }
                }
            }
        }
        b.set = st.set.clone();
        b.ink = ink;
        st.baked = Some(b);
        self.style_tmp = Some(tmp);
        seen
    }

    /// The effects drawn behind layer `i` right now, bottom to top.
    pub(crate) fn style_nodes(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let b = self.layers[i].style.as_ref().and_then(|s| s.baked.as_ref());
        0..b.map_or(0, |b| b.behind.len())
    }

    /// Picture, position and look of one effect behind layer `i`.
    pub(crate) fn style_behind(&self, i: usize, slot: usize) -> Option<(&Placed, Look)> {
        let s = self.layers[i].style.as_ref()?;
        let b = s.baked.as_ref()?.behind.get(slot)?;
        Some((b.pic.as_ref()?, Look::of(&s.set.item(b.id)?, b.part)))
    }

    /// Something of the styles can be made smaller or let go.
    pub fn style_idle_due(&self) -> bool {
        self.style_tmp.is_some() || self.flat_need > 0 || self.fx_tmp.borrow().is_some() || self.layers.iter().any(|l| l.style.as_ref().and_then(|s| s.baked.as_ref()).is_some_and(|b| b.loose))
    }

    /// Run when nothing has happened for a moment: lets the working textures go and cuts
    /// one layer's effect pictures back to its paint. Returns true when it did something.
    pub fn style_idle(&mut self, gpu: &mut Gpu) -> bool {
        if self.stroke.is_some() || self.preview.is_some() || self.xform.is_some() {
            return false;
        }
        self.flat_need = 0;
        self.layers.iter_mut().filter_map(|l| l.style.as_mut()).for_each(|s| s.tables = Vec::new());
        let loose = |l: &Layer| l.style.as_ref().and_then(|s| s.baked.as_ref()).is_some_and(|b| b.loose);
        let Some(i) = self.layers.iter().position(loose) else { return self.style_tmp.take().is_some() | self.fx_tmp.take().is_some() };
        let r = self.ink_of(gpu, i);
        let l = &mut self.layers[i];
        let Some(st) = &mut l.style else { return true };
        let Some(b) = &mut st.baked else { return true };
        b.loose = false;
        // Worth it only when a good part of the pictures is empty.
        let placed = st.ink.is_some_and(|k| k != r);
        if area(&r) * 10 > area(&b.content) * 7 && !placed {
            return true;
        }
        st.ink = st.ink.map(|_| r);
        st.baked = None;
        st.hint = Some(r);
        let mut enc = gpu.encoder("style idle");
        self.bake_styles(gpu, &mut enc, 0..0);
        gpu.submit(enc);
        self.style_tmp = None;
        self.layers[i].style.iter_mut().for_each(|s| s.tables = Vec::new());
        true
    }

    /// Where layer `i` really has paint.
    fn ink_of(&self, gpu: &mut Gpu, i: usize) -> IRect {
        let l = &self.layers[i];
        if let Some((r, _)) = self.posed.area(l.id) {
            return r;
        }
        if l.fill.is_some() {
            return self.fill_bounds(gpu, i);
        }
        let px = gpu.read_raw(&l.tex.texture, 0, 0, l.tex.w, l.tex.h);
        grown(self.depth.bounds(&px, l.tex.w), 0, l.origin)
    }

    /// GPU bytes held for all layer styles, working textures included.
    pub fn style_bytes(&self) -> u64 {
        let t = self.style_tmp.as_ref().map_or(0, |t| {
            t.src.iter().chain(t.cover.iter()).chain(t.seeds.iter().flatten()).chain(t.grid.iter().flatten()).chain(t.height.iter().flatten()).chain(t.tile.iter().flatten()).map(|t| t.bytes()).sum()
        });
        t + self.layers.iter().filter_map(|l| l.style.as_ref()).map(|s| s.bytes()).sum::<u64>()
    }
}
