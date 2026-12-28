//! Drawing layer styles. Every effect behind the layer (shadow, glow, stroke) is kept as a
//! one byte per pixel coverage picture as big as the layer's paint plus the effect's
//! reach; the compositor draws it in the effect's colour and blend mode. Effects inside
//! the layer are baked into one copy of its paint. Only what changed is worked out again,
//! tile by tile, so the working textures stay small, and they go once nothing changes any
//! more. A layer without a style costs nothing, and the pipelines are made on first use.

use crate::canvas::{IRect, Layer};
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};
use crate::style::{self, Fx, Style};

const SEED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Uint;
/// Document pixels worked on at once, along each side.
const TILE: i32 = 512;
/// Uniform slots one tile can need.
const TILE_SLOTS: usize = 96;
/// The effects behind the layer, bottom to top.
pub const BEHIND: [usize; 3] = [style::SHADOW, style::GLOW, style::STROKE];

mod mode {
    pub const SEED: u32 = 0;
    pub const JUMP: u32 = 1;
    pub const SHAPE: u32 = 0;
    pub const BLUR_X: u32 = 1;
    pub const BLUR_Y: u32 = 2;
    pub const PLACE: u32 = 3;
    pub const EDGE: u32 = 4;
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
    pad: [f32; 2],
}

/// Pipelines for the effects.
pub struct StyleGpu {
    layout: wgpu::BindGroupLayout,
    seed: wgpu::RenderPipeline,
    cover: wgpu::RenderPipeline,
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
        let no_seeds = Tex::editable(d, "no seeds", 1, 1, SEED_FORMAT);
        Self { layout, seed, cover, no_seeds }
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
}

struct Baked {
    key: Key,
    set: Style,
    /// Where the layer has paint (it may have less).
    content: IRect,
    /// `content` was only guessed; looked at again once nothing happens.
    loose: bool,
    behind: [Option<Placed>; 3],
    front: Option<Placed>,
}

/// A layer's style and the pictures made for it.
pub struct Styled {
    pub set: Style,
    baked: Option<Box<Baked>>,
    /// Known bounds of the paint for the next full bake.
    hint: Option<IRect>,
    /// A group: what its picture was made from (canvas/groupfx.rs).
    pub(crate) flat: Option<Key>,
}

impl Styled {
    pub fn new(set: Style) -> Box<Self> {
        Box::new(Self { set, baked: None, hint: None, flat: None })
    }

    /// Frees everything that can be worked out again (hidden layers, the history).
    pub fn free(&mut self) {
        self.baked = None;
        self.flat = None;
    }

    /// The layer with its inner effects, when it has any: drawn instead of its pixels.
    pub(crate) fn front(&self) -> Option<&Placed> {
        self.baked.as_ref()?.front.as_ref()
    }

    /// GPU bytes held for the effects.
    pub fn bytes(&self) -> u64 {
        self.baked.as_ref().map_or(0, |b| b.behind.iter().flatten().chain(b.front.iter()).map(|p| p.tex.bytes()).sum())
    }
}

/// Working textures shared by all styled layers, kept only while something changes.
#[derive(Default)]
pub struct StyleTmp {
    /// The layer's look in the window around a tile.
    src: Option<Tex>,
    seeds: Option<[Tex; 2]>,
    grid: Option<[Tex; 2]>,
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
fn reach(k: usize, f: &Fx) -> (i32, [i32; 2]) {
    match k {
        style::STROKE => (stroke_grow(f).ceil() as i32 + 2, [0, 0]),
        style::SHADOW | style::INNER_SHADOW => (f.size.ceil() as i32 + 2, f.shift()),
        _ => (f.size.ceil() as i32 + 2, [0, 0]),
    }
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

/// One pass of the effect shader into `target`, inside `at` (target pixels).
#[allow(clippy::too_many_arguments)]
fn pass(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, seed: bool, target: &wgpu::TextureView, at: IRect, u: &FxUniform, src: &wgpu::TextureView, seeds: Option<&wgpu::TextureView>, blur: Option<&wgpu::TextureView>) {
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
    pass.set_pipeline(if seed { &sg.seed } else { &sg.cover });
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

    /// Works out how strongly effect `k` covers `tile` and writes it into `target`, whose
    /// top left corner is at `org`.
    #[allow(clippy::too_many_arguments)]
    fn style_cover(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, k: usize, f: &Fx, inner: bool, tile: IRect, target: &wgpu::TextureView, org: [i32; 2]) {
        let (_, shift) = reach(k, f);
        let (grow, blur) = if k == style::STROKE { (stroke_grow(f), 0.0) } else { f.grow_blur() };
        // Wide blurs run on a coarser grid: at most 16 steps to each side.
        let mut c = 1;
        while blur / c as f32 > 16.0 {
            c *= 2;
        }
        let win = window(tile, shift, f.size.ceil() as i32 + 3 + if c > 1 { 2 * c } else { 0 });
        let side = win.w().max(win.h()).next_multiple_of(128);
        grow_tex(gpu, &mut tmp.src, side, self.depth.format(), "style source");
        let Some(src) = &tmp.src else { return };
        self.style_source(gpu, enc, layer, win, &src.view);
        let (w, h) = (win.w() as i32, win.h() as i32);
        let mut u = FxUniform { win: [win.x0, win.y0], org, dim: [w, h], shift, mode: 0, inner: inner as u32, step: 0, f: c, grow, radius: blur / c as f32, pad: [0.0; 2] };
        let mut cur = 0;
        if grow > 0.0 {
            grow_pair(gpu, &mut tmp.seeds, side, SEED_FORMAT, "style seeds");
            let Some(s) = &tmp.seeds else { return };
            let all = IRect::new(0, 0, w, h);
            pass(gpu, enc, true, &s[0].view, all, &FxUniform { mode: mode::SEED, ..u }, &src.view, None, None);
            // Jump flooding, with one extra round of single steps to clean up.
            let mut step = (grow.ceil() as u32 + 2).next_power_of_two() as i32;
            let mut last = false;
            loop {
                pass(gpu, enc, true, &s[1 - cur].view, all, &FxUniform { mode: mode::JUMP, step, ..u }, &src.view, Some(&s[cur].view), None);
                cur = 1 - cur;
                if last {
                    break;
                }
                last = step == 1;
                step = (step / 2).max(1);
            }
        }
        let seeds = tmp.seeds.as_ref().filter(|_| grow > 0.0).map(|s| &s[cur].view);
        let out = IRect::new(tile.x0 - org[0], tile.y0 - org[1], tile.x1 - org[0], tile.y1 - org[1]);
        if k == style::STROKE {
            pass(gpu, enc, false, target, out, &FxUniform { mode: mode::EDGE, ..u }, &src.view, seeds, None);
            return;
        }
        grow_pair(gpu, &mut tmp.grid, side.div_ceil(c as u32), gpu::SEL_FORMAT, "style blur");
        let Some(g) = &tmp.grid else { return };
        let small = IRect::new(0, 0, w / c, h / c);
        pass(gpu, enc, false, &g[0].view, small, &FxUniform { mode: mode::SHAPE, ..u }, &src.view, seeds, None);
        u.dim = [w / c, h / c];
        if blur > 0.0 {
            pass(gpu, enc, false, &g[1].view, small, &FxUniform { mode: mode::BLUR_X, ..u }, &src.view, None, Some(&g[0].view));
            pass(gpu, enc, false, &g[0].view, small, &FxUniform { mode: mode::BLUR_Y, ..u }, &src.view, None, Some(&g[1].view));
        }
        pass(gpu, enc, false, target, out, &FxUniform { mode: mode::PLACE, ..u }, &src.view, None, Some(&g[0].view));
    }

    /// The layer's paint with its overlay and inner effects, for one tile of `front`.
    fn style_front(&self, gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut StyleTmp, layer: &Layer, set: &Style, tile: IRect, front: &Placed) {
        grow_pair(gpu, &mut tmp.tile, TILE as u32, self.depth.format(), "style tile");
        grow_tex(gpu, &mut tmp.cover, TILE as u32, gpu::SEL_FORMAT, "style cover");
        // Taken out so the coverage passes can use the rest of the working textures.
        let (Some(pair), Some(cover)) = (tmp.tile.take(), tmp.cover.take()) else { return };
        let org = [tile.x0, tile.y0];
        self.style_source(gpu, enc, layer, tile, &pair[0].view);
        let mut cur = 0;
        for k in style::OVERLAY..=style::STROKE {
            let f = &set.fx[k];
            if !f.live() || (k == style::STROKE && f.pos == style::OUTSIDE) {
                continue;
            }
            let mut flags = cflag::HAS_BELOW | cflag::COVER | cflag::ATOP;
            if k == style::OVERLAY {
                flags |= cflag::MASK_FULL;
            } else {
                self.style_cover(gpu, enc, tmp, layer, k, f, true, tile, &cover.view, org);
            }
            let u = CompUniform {
                color: [f.color[0], f.color[1], f.color[2], 1.0],
                layer_opacity: f.opacity,
                stroke_opacity: 0.0,
                mode: f.blend,
                flags,
                offset: org,
                origin: org,
                clip_off: [0, 0],
                pad: [0, 0],
            };
            let off = gpu.arena.push(&u);
            let bind = self.comp_bind(gpu, &pair[cur].view, &cover.view, None, None);
            let mut pass = gpu::load_pass(enc, &pair[1 - cur].view, "style inner");
            pass.set_pipeline(&gpu.pipes(self.depth).comp);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.set_scissor_rect(0, 0, tile.w(), tile.h());
            pass.draw(0..3, 0..1);
            drop(pass);
            cur = 1 - cur;
        }
        let at = ((tile.x0 - front.org[0]) as u32, (tile.y0 - front.org[1]) as u32);
        gpu::copy_region(enc, &pair[cur].texture, (0, 0), &front.tex.texture, at, tile.w(), tile.h());
        tmp.tile = Some(pair);
        tmp.cover = Some(cover);
    }

    /// Submits what is recorded so far when the next tile might not find enough room for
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
        let l = &self.layers[i];
        let key = Key { rev: self.look_rev(i), mask: l.live_mask().is_some(), live };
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
                    b.key = key;
                }
                b
            }
            None => {
                let content = match st.hint.take() {
                    _ if live => self.full(),
                    Some(h) => h,
                    // Looked at once nothing happens, its picture is still being made.
                    None if l.group => self.full(),
                    None if !self.is_full(i) => whole,
                    None if l.fill.is_some() => self.fill_bounds(gpu, i),
                    None => self.depth.bounds(&gpu.read_raw(&l.tex.texture, 0, 0, self.w, self.h), self.w),
                };
                Box::new(Baked { key, set: st.set.clone(), content, loose: live || l.group, behind: [None, None, None], front: None })
            }
        };
        let restyled = st.set != b.set;
        if (changed.is_none() && !restyled && !fresh) || b.content.is_empty() {
            b.set = st.set.clone();
            st.baked = Some(b);
            return None;
        }
        let (max, doc) = (gpu.max_tex, self.full());
        let room = |r: IRect| if r.w() > max || r.h() > max { r.intersect(&doc) } else { r };
        let mut tmp = self.style_tmp.take().unwrap_or_default();
        let l = &self.layers[i];
        let mut seen: Option<IRect> = None;
        let mut add = |r: IRect| seen = Some(seen.map_or(r, |s: IRect| s.union(&r)));
        for (slot, &k) in BEHIND.iter().enumerate() {
            if !st.set.behind(k) {
                b.behind[slot] = None;
                continue;
            }
            let f = st.set.fx[k];
            let (by, shift) = reach(k, &f);
            let redo = fresh || b.behind[slot].is_none() || !f.same_shape(&b.set.fx[k]);
            let part = match changed {
                _ if redo => IRect::EMPTY,
                Some(d) => grown(d, by, shift),
                None => continue,
            };
            if redo {
                b.behind[slot] = None;
            }
            fit(gpu, enc, &mut b.behind[slot], room(grown(b.content, by, shift)), gpu::SEL_FORMAT, "style");
            let Some(p) = &b.behind[slot] else { continue };
            let part = if redo { p.rect() } else { part.intersect(&p.rect()) };
            if part.is_empty() {
                continue;
            }
            for t in tiles(part) {
                Self::style_room(gpu, enc);
                self.style_cover(gpu, enc, &mut tmp, l, k, &f, false, t, &p.tex.view, p.org);
            }
            add(part);
        }
        if !st.set.inner() {
            b.front = None;
        } else {
            let same = b.set.on == st.set.on && (style::OVERLAY..=style::STROKE).all(|k| b.set.fx[k] == st.set.fx[k]);
            let redo = fresh || b.front.is_none() || !same;
            if redo || changed.is_some() {
                if redo {
                    b.front = None;
                }
                fit(gpu, enc, &mut b.front, b.content, self.depth.format(), "styled layer");
                if let Some(p) = &b.front {
                    let mut part = changed.unwrap_or(IRect::EMPTY);
                    if !redo {
                        for k in style::INNER_GLOW..=style::STROKE {
                            let f = &st.set.fx[k];
                            if f.live() {
                                let (by, shift) = reach(k, f);
                                part = part.union(&grown(changed.unwrap_or(IRect::EMPTY), by, shift));
                            }
                        }
                    }
                    let part = if redo { p.rect() } else { part.intersect(&p.rect()) };
                    if !part.is_empty() {
                        for t in tiles(part) {
                            Self::style_room(gpu, enc);
                            self.style_front(gpu, enc, &mut tmp, l, &st.set, t, p);
                        }
                        add(part);
                    }
                }
            }
        }
        b.set = st.set.clone();
        st.baked = Some(b);
        self.style_tmp = Some(tmp);
        seen
    }

    /// The effects drawn behind layer `i` right now, as positions in `BEHIND`.
    pub(crate) fn style_nodes(&self, i: usize) -> impl Iterator<Item = usize> + '_ {
        let b = self.layers[i].style.as_ref().and_then(|s| s.baked.as_ref());
        (0..BEHIND.len()).filter(move |&s| b.is_some_and(|b| b.behind[s].is_some()))
    }

    /// Picture, position, colour, opacity and blend mode of one effect behind layer `i`.
    pub(crate) fn style_behind(&self, i: usize, slot: usize) -> Option<(&Placed, &Fx)> {
        let s = self.layers[i].style.as_ref()?;
        let p = s.baked.as_ref()?.behind[slot].as_ref()?;
        Some((p, &s.set.fx[BEHIND[slot]]))
    }

    /// Something of the styles can be made smaller or let go.
    pub fn style_idle_due(&self) -> bool {
        self.style_tmp.is_some() || self.flat_need > 0 || self.layers.iter().any(|l| l.style.as_ref().and_then(|s| s.baked.as_ref()).is_some_and(|b| b.loose))
    }

    /// Run when nothing has happened for a moment: lets the working textures go and cuts
    /// one layer's effect pictures back to its paint. Returns true when it did something.
    pub fn style_idle(&mut self, gpu: &mut Gpu) -> bool {
        if self.stroke.is_some() || self.preview.is_some() || self.xform.is_some() {
            return false;
        }
        self.flat_need = 0;
        let loose = |l: &Layer| l.style.as_ref().and_then(|s| s.baked.as_ref()).is_some_and(|b| b.loose);
        let Some(i) = self.layers.iter().position(loose) else { return self.style_tmp.take().is_some() };
        let l = &self.layers[i];
        let r = if l.fill.is_some() {
            self.fill_bounds(gpu, i)
        } else {
            let px = gpu.read_raw(&l.tex.texture, 0, 0, l.tex.w, l.tex.h);
            grown(self.depth.bounds(&px, l.tex.w), 0, l.origin)
        };
        let l = &mut self.layers[i];
        let Some(st) = &mut l.style else { return true };
        let Some(b) = &mut st.baked else { return true };
        b.loose = false;
        // Worth it only when a good part of the pictures is empty.
        if area(&r) * 10 > area(&b.content) * 7 {
            return true;
        }
        st.baked = None;
        st.hint = Some(r);
        let mut enc = gpu.encoder("style idle");
        self.bake_styles(gpu, &mut enc, 0..0);
        gpu.submit(enc);
        self.style_tmp = None;
        true
    }

    /// GPU bytes held for all layer styles, working textures included.
    pub fn style_bytes(&self) -> u64 {
        let t = self.style_tmp.as_ref().map_or(0, |t| {
            t.src.iter().chain(t.cover.iter()).chain(t.seeds.iter().flatten()).chain(t.grid.iter().flatten()).chain(t.tile.iter().flatten()).map(|t| t.bytes()).sum()
        });
        t + self.layers.iter().filter_map(|l| l.style.as_ref()).map(|s| s.bytes()).sum::<u64>()
    }
}
