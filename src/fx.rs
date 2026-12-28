//! The filters: what they are called, their settings, and how they run. Each is a piece of
//! shaders/fx.wgsl. They work in horizontal bands with only small extra textures: a band
//! never reads more than the graphics card does in a moment, so big radii on big pictures
//! neither stall the driver nor the window. A preview does as many bands per frame as fit
//! and starts over when a setting changes. Large blurs run on a picture 2^k times smaller.
//! Pipelines are made when a filter is used for the first time.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::canvas::{Canvas, IRect};
use crate::depth::Depth;
use crate::gpu::{self, Gpu, Tex};

pub const VALUES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Blur,
    Motion,
    Spin,
    Zoom,
    Lens,
    Surface,
    Sharpen,
    Unsharp,
    HighPass,
    Median,
    Dust,
    Denoise,
    Noise,
    Edges,
    Emboss,
    Oil,
    Halftone,
    Pixelate,
    Glow,
    Vignette,
    Clouds,
    Undistort,
    Fringe,
    Ripple,
    Twirl,
    Sphere,
    Polar,
    Displace,
    Offset,
    LineArt,
    Tones,
}

/// How a setting is shown in the window.
#[derive(Clone, Copy, PartialEq)]
pub enum Row {
    Slide,
    /// Finer steps for small values.
    Log,
    Whole,
    Check,
    Choice(&'static [&'static str]),
    /// A pattern number with a button for another one.
    Seed,
    /// The first of two values, in percent of the picture; a click on the canvas sets both.
    Centre,
    /// The layer that says where pixels go.
    Map,
    /// Not used by this filter.
    None,
}

pub struct Param {
    pub name: &'static str,
    pub lo: f32,
    pub hi: f32,
    pub start: f32,
    pub row: Row,
}

const fn p(name: &'static str, lo: f32, hi: f32, start: f32) -> Param {
    Param { name, lo, hi, start, row: Row::Slide }
}
const fn whole(name: &'static str, lo: f32, hi: f32, start: f32) -> Param {
    Param { name, lo, hi, start, row: Row::Whole }
}
const fn log(name: &'static str, lo: f32, hi: f32, start: f32) -> Param {
    Param { name, lo, hi, start, row: Row::Log }
}
const fn check(name: &'static str, on: bool) -> Param {
    Param { name, lo: 0.0, hi: 1.0, start: if on { 1.0 } else { 0.0 }, row: Row::Check }
}
const fn choice(name: &'static str, of: &'static [&'static str], start: f32) -> Param {
    Param { name, lo: 0.0, hi: of.len() as f32 - 1.0, start, row: Row::Choice(of) }
}
const SEED: Param = Param { name: "New pattern", lo: 1.0, hi: 997.0, start: 1.0, row: Row::Seed };
const UNUSED: Param = Param { name: "", lo: 0.0, hi: 0.0, start: 0.0, row: Row::None };
const CX: Param = Param { name: "Centre across %", lo: 0.0, hi: 100.0, start: 50.0, row: Row::Centre };
const CY: Param = p("Centre down %", 0.0, 100.0, 50.0);
const EDGES: &[&str] = &["Clear", "Stretch the edge", "Wrap around"];

pub struct Def {
    pub kind: Kind,
    /// For settings and shortcuts.
    pub key: &'static str,
    pub name: &'static str,
    pub group: &'static str,
    /// Its part of shaders/fx.wgsl.
    part: &'static str,
    pub params: &'static [Param],
    pub hint: &'static str,
}

const fn d(kind: Kind, key: &'static str, name: &'static str, group: &'static str, part: &'static str, params: &'static [Param], hint: &'static str) -> Def {
    Def { kind, key, name, group, part, params, hint }
}

/// Menu groups in their order.
pub const GROUPS: [&str; 7] = ["Blur", "Sharpen", "Noise", "Distort", "Stylize", "Render", "Other"];

/// In the order of `Kind`.
pub const DEFS: [Def; 31] = [
    d(Kind::Blur, "blur", "Gaussian blur", "Blur", "blur", &[log("Radius px", 0.5, 1000.0, 4.0)], ""),
    d(Kind::Motion, "motion_blur", "Motion blur", "Blur", "path", &[p("Angle °", -180.0, 180.0, 0.0), log("Distance px", 1.0, 2000.0, 20.0)], ""),
    d(Kind::Spin, "spin_blur", "Spin blur", "Blur", "path", &[p("Angle °", 0.1, 100.0, 10.0), UNUSED, CX, CY], ""),
    d(Kind::Zoom, "zoom_blur", "Zoom blur", "Blur", "path", &[p("Amount", 0.5, 100.0, 15.0), UNUSED, CX, CY], ""),
    d(
        Kind::Lens,
        "lens_blur",
        "Lens blur",
        "Blur",
        "lens",
        &[log("Radius px", 0.5, 300.0, 12.0), choice("Opening", &["Round", "5 blades", "6 blades", "7 blades", "8 blades"], 0.0), p("Turned °", 0.0, 90.0, 0.0), p("Brighter lights %", 0.0, 100.0, 0.0), p("Lights from", 0.0, 254.0, 220.0)],
        "",
    ),
    d(Kind::Surface, "surface_blur", "Surface blur", "Blur", "surface", &[log("Radius px", 1.0, 200.0, 8.0), whole("Threshold", 1.0, 255.0, 20.0)], "Softens areas and leaves edges that differ by more than the threshold"),
    d(Kind::Sharpen, "sharpen", "Sharpen", "Sharpen", "sharpen", &[p("Amount", 0.0, 3.0, 0.5)], ""),
    d(Kind::Unsharp, "unsharp", "Unsharp mask", "Sharpen", "unsharp", &[log("Radius px", 0.5, 500.0, 2.0), p("Amount %", 0.0, 500.0, 100.0), whole("Threshold", 0.0, 255.0, 0.0)], ""),
    d(Kind::HighPass, "high_pass", "High pass", "Sharpen", "highpass", &[log("Radius px", 0.5, 500.0, 10.0)], "Set the layer to overlay or soft light to sharpen what is below"),
    d(Kind::Median, "median", "Median", "Noise", "median", &[log("Radius px", 1.0, 100.0, 2.0)], ""),
    d(Kind::Dust, "dust", "Dust and scratches", "Noise", "median", &[log("Radius px", 1.0, 100.0, 3.0), whole("Threshold", 0.0, 255.0, 20.0)], "Only spots that differ by at least the threshold change"),
    d(Kind::Denoise, "reduce_noise", "Reduce noise", "Noise", "denoise", &[p("Strength", 0.0, 100.0, 30.0), p("Colour noise", 0.0, 100.0, 30.0), p("Keep detail %", 0.0, 100.0, 10.0)], ""),
    d(Kind::Noise, "noise", "Add noise", "Noise", "noise", &[p("Amount %", 0.0, 100.0, 15.0), check("Grey noise", true), SEED, check("Bell shaped", false)], ""),
    d(Kind::Edges, "find_edges", "Find edges", "Stylize", "edges", &[p("Strength", 1.0, 200.0, 25.0), check("Light lines on black", false), check("Grey", false)], ""),
    d(Kind::Emboss, "emboss", "Emboss", "Stylize", "emboss", &[p("Light from °", -180.0, 180.0, 135.0), log("Height px", 1.0, 100.0, 3.0), p("Amount %", 1.0, 500.0, 100.0), check("Keep colours", false)], ""),
    d(Kind::Oil, "oil_paint", "Oil paint", "Stylize", "oil", &[log("Brush size px", 2.0, 60.0, 6.0), p("Hard strokes", 0.0, 100.0, 40.0), p("Follow shapes %", 0.0, 100.0, 80.0)], ""),
    d(
        Kind::Halftone,
        "halftone",
        "Halftone",
        "Stylize",
        "halftone",
        &[log("Cell size px", 3.0, 200.0, 8.0), p("Angle °", -90.0, 90.0, 45.0), choice("Pattern", &["Dots", "Lines"], 0.0), choice("Colours", &["Black on white", "Four inks", "Black on clear"], 0.0)],
        "",
    ),
    d(Kind::Pixelate, "pixelate", "Pixelate", "Stylize", "pixelate", &[whole("Cell size px", 2.0, 500.0, 8.0)], ""),
    d(Kind::Glow, "glow", "Glow", "Render", "glow", &[log("Radius px", 1.0, 500.0, 20.0), p("Strength %", 0.0, 300.0, 80.0), p("Glows from", 0.0, 255.0, 150.0)], ""),
    d(Kind::Vignette, "vignette", "Vignette", "Render", "vignette", &[p("Amount", -100.0, 100.0, -50.0), p("Middle %", 0.0, 100.0, 60.0), p("Roundness %", 0.0, 100.0, 0.0), p("Softness %", 0.0, 100.0, 60.0), CX, CY], ""),
    d(
        Kind::Clouds,
        "clouds",
        "Clouds",
        "Render",
        "clouds",
        &[log("Size px", 4.0, 4000.0, 300.0), whole("Detail", 1.0, 10.0, 7.0), p("Contrast", 0.0, 100.0, 50.0), check("Difference with the picture", false), SEED],
        "From the foreground to the background colour",
    ),
    d(Kind::Undistort, "lens_correction", "Lens correction", "Distort", "undistort", &[p("Distortion", -100.0, 100.0, 0.0), p("Towards the corners", -100.0, 100.0, 0.0), p("Size %", 50.0, 200.0, 100.0), choice("Edges", EDGES, 0.0)], ""),
    d(
        Kind::Fringe,
        "fringe",
        "Colour fringes",
        "Distort",
        "fringe",
        &[p("Red px", -50.0, 50.0, 4.0), p("Blue px", -50.0, 50.0, -4.0), choice("Way", &["From the centre", "One way"], 0.0), p("Angle °", -180.0, 180.0, 0.0), CX, CY],
        "The other way round it takes away the fringes of a lens",
    ),
    d(
        Kind::Ripple,
        "waves",
        "Waves",
        "Distort",
        "ripple",
        &[p("Height px", 0.0, 500.0, 10.0), log("Length px", 2.0, 4000.0, 100.0), p("Angle °", -180.0, 180.0, 0.0), choice("Shape", &["Round", "Pointed", "Square"], 0.0), choice("Way", &["Across", "Along", "Rings"], 0.0), p("Shift °", 0.0, 360.0, 0.0), choice("Edges", EDGES, 1.0)],
        "",
    ),
    d(Kind::Twirl, "twirl", "Twirl", "Distort", "twirl", &[p("Angle °", -999.0, 999.0, 90.0), p("Radius %", 1.0, 300.0, 100.0), CX, CY], ""),
    d(Kind::Sphere, "sphere", "Sphere", "Distort", "sphere", &[p("Amount %", -100.0, 100.0, 100.0), p("Radius %", 1.0, 200.0, 100.0), CX, CY, choice("Way", &["Both", "Sideways", "Up and down"], 0.0)], ""),
    d(Kind::Polar, "polar", "Polar coordinates", "Distort", "polar", &[choice("Way", &["Into a circle", "Out of a circle"], 0.0)], ""),
    d(
        Kind::Displace,
        "displace",
        "Displace",
        "Distort",
        "displace",
        &[p("Sideways px", -999.0, 999.0, 20.0), p("Up and down px", -999.0, 999.0, 20.0), choice("Edges", EDGES, 1.0), Param { name: "Map", lo: 0.0, hi: 1e9, start: 0.0, row: Row::Map }],
        "Red in the map moves sideways, green up and down, middle grey not at all",
    ),
    d(Kind::Offset, "offset", "Offset", "Other", "offset", &[whole("Right px", -16384.0, 16384.0, 0.0), whole("Down px", -16384.0, 16384.0, 0.0), choice("Edges", EDGES, 2.0)], "Wrapped around, the seams of a pattern come to the middle"),
    d(Kind::LineArt, "line_art", "White to transparent", "Other", "lineart", &[whole("Black point", 0.0, 254.0, 0.0), whole("White point", 1.0, 255.0, 240.0), check("Keep colours", false)], "Turns a scanned sketch into lines on a clear layer"),
    d(
        Kind::Tones,
        "shadows_highlights",
        "Shadows / Highlights",
        "",
        "tones",
        &[p("Shadows %", 0.0, 100.0, 35.0), p("Up to %", 1.0, 100.0, 50.0), p("Highlights %", 0.0, 100.0, 0.0), p("Down to %", 1.0, 100.0, 50.0), log("Radius px", 1.0, 1000.0, 30.0), p("Colour", -100.0, 100.0, 20.0)],
        "",
    ),
];

impl Kind {
    pub fn def(self) -> &'static Def {
        &DEFS[self as usize]
    }

    /// What the window starts with the first time.
    pub fn start(self) -> [f32; VALUES] {
        let mut v = [0.0; VALUES];
        self.def().params.iter().zip(&mut v).for_each(|(p, v)| *v = p.start);
        v
    }

    /// Values from a file or the settings, made sound.
    pub fn sound(self, mut v: [f32; VALUES]) -> [f32; VALUES] {
        let ps = self.def().params;
        for (i, x) in v.iter_mut().enumerate() {
            *x = ps.get(i).map_or(0.0, |p| if x.is_finite() { x.clamp(p.lo, p.hi) } else { p.start });
        }
        v
    }

    /// Where its centre is among the values.
    pub fn centre(self) -> Option<usize> {
        self.def().params.iter().position(|p| p.row == Row::Centre)
    }
}

/// A filter with its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub kind: Kind,
    pub v: [f32; VALUES],
    pub fg: [f32; 3],
    pub bg: [f32; 3],
}

impl Fx {
    pub fn new(kind: Kind, v: [f32; VALUES]) -> Self {
        Fx { kind, v: kind.sound(v), fg: [0.0; 3], bg: [1.0; 3] }
    }
}

const HAS_SEL: u32 = 1;
const LOCK: u32 = 2;
const FLOAT: u32 = 4;
const FROM_AUX: u32 = 8;
const HAS_AUX: u32 = 16;
const HAS_MAP: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct U {
    v: [f32; VALUES],
    fg: [f32; 4],
    bg: [f32; 4],
    dims: [i32; 2],
    dst_at: [i32; 2],
    aux_at: [i32; 2],
    aux_size: [i32; 2],
    map_at: [i32; 2],
    k: i32,
    flags: u32,
    sigma: f32,
    way: i32,
    pad: [i32; 2],
}

/// The small picture a filter wants next to the layer.
#[derive(Clone, Copy, Debug)]
struct Aux {
    /// 2^k times smaller.
    k: i32,
    /// Blurred by this much, in its own pixels.
    sigma: f32,
    /// How far from a pixel it is read, in the layer's pixels.
    reach: i32,
    /// All of the layer, whatever the band.
    whole: bool,
}

struct Plan {
    aux: Option<Aux>,
    /// Pixels read for one pixel, about.
    cost: f32,
}

/// Blur by `sigma` pixels: how many halvings and what is left to do afterwards.
fn split(sigma: f32) -> (i32, f32) {
    let k = (sigma / 5.0).log2().ceil().clamp(0.0, 9.0) as i32;
    if k == 0 {
        return (0, sigma);
    }
    // Averaging blocks and the smooth way back up blur as well.
    let n = 4f32.powi(k);
    (k, ((sigma * sigma - (n - 1.0) / 12.0) / n - 1.0 / 3.0).max(0.05).sqrt())
}

/// What a radius means in the filters: 2.5 sigma, as always in fude.
fn sigma_of(radius: f32) -> f32 {
    radius / 2.5
}

impl Aux {
    fn blur(sigma: f32) -> Self {
        let (k, sigma) = split(sigma);
        Aux { k, sigma, reach: 0, whole: false }
    }

    /// Small pixels around those that are needed.
    fn margin(&self) -> i32 {
        (self.sigma * 3.0).ceil() as i32 + if self.k > 0 { 3 } else { 1 }
    }
}

impl Fx {
    fn plan(&self, w: i32, h: i32) -> Plan {
        let v = &self.v;
        let blur = |sigma: f32| Some(Aux::blur(sigma));
        let far = (w as f32).hypot(h as f32);
        let long = |l: f32, reach: i32, whole: bool| Plan { aux: (l > 512.0).then_some(Aux { k: 2, sigma: 0.0, reach, whole }), cost: if l <= 24.0 { l * 16.0 + 4.0 } else { l.min(512.0) * 1.5 + 4.0 } };
        let (aux, cost) = match self.kind {
            Kind::Blur => (blur(sigma_of(v[0])), 18.0),
            Kind::HighPass | Kind::Unsharp => (blur(sigma_of(v[0])), 20.0),
            Kind::Glow => (blur(sigma_of(v[0])), 20.0),
            Kind::Tones => (blur(sigma_of(v[4])), 24.0),
            Kind::Halftone => (blur(v[0] * 0.25), 30.0),
            Kind::Motion => return long(v[1], (v[1] / 2.0) as i32 + 8, false),
            Kind::Spin => return long(far * v[0].to_radians(), 0, true),
            Kind::Zoom => return long(far * (2f32.powf(v[0] / 200.0) - 2f32.powf(-v[0] / 200.0)), 0, true),
            Kind::Lens => {
                let k = (v[0] / 10.0).log2().ceil().max(0.0) as i32;
                let r = v[0] / 2f32.powi(k) + 1.5;
                (Some(Aux { k, sigma: 0.0, reach: v[0].ceil() as i32 + (2 << k), whole: false }), 4.0 * r * r + 10.0)
            }
            Kind::Surface if v[0] > 6.5 => (Some(Aux { k: (v[0] * 0.125).log2().floor().max(0.0) as i32, sigma: 0.0, reach: v[0].ceil() as i32 + 2, whole: false }), 850.0),
            Kind::Surface => (None, (2.0 * v[0] + 1.0).powi(2) + 2.0),
            Kind::Median | Kind::Dust => (None, (2.0 * v[0].round() + 1.0).powi(2).min(121.0) * 12.0),
            Kind::Denoise => (None, 480.0),
            Kind::Oil => (Some(Aux { k: 0, sigma: 2.0, reach: 0, whole: false }), 800.0),
            Kind::Pixelate => (None, 257.0),
            Kind::Clouds => (None, 12.0 * v[1]),
            Kind::Undistort | Kind::Ripple | Kind::Twirl | Kind::Sphere | Kind::Polar | Kind::Displace | Kind::Offset => (None, 40.0),
            _ => (None, 12.0),
        };
        Plan { aux, cost }
    }

    /// How far a pixel can change others, for effects laid over a picture.
    pub fn reach(&self) -> i32 {
        self.plan(1, 1).aux.map_or(1, |a| ((a.margin() + 1) << a.k) + a.reach)
    }

    fn uniform(&self, dims: [i32; 2], flags: u32) -> U {
        let mut v = self.v;
        match self.kind {
            Kind::Motion => v[7] = 0.0,
            Kind::Spin => v[7] = 1.0,
            Kind::Zoom => v[7] = 2.0,
            // Blades: none, then five to eight.
            Kind::Lens if v[1] > 0.5 => v[1] = v[1].round() + 4.0,
            _ => {}
        }
        let c = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
        U { v, fg: c(self.fg), bg: c(self.bg), dims, dst_at: [0; 2], aux_at: [0; 2], aux_size: [1; 2], map_at: [0; 2], k: 0, flags, sigma: 0.0, way: 0, pad: [0; 2] }
    }
}

/// Pipelines made so far.
#[derive(Default)]
pub struct FxGpu {
    layout: std::cell::OnceCell<wgpu::BindGroupLayout>,
    modules: RefCell<HashMap<&'static str, wgpu::ShaderModule>>,
    pipes: RefCell<HashMap<(&'static str, &'static str, wgpu::TextureFormat), wgpu::RenderPipeline>>,
}

/// The part of a shader file under the line "//# name", whatever ends its lines: Git makes
/// CRLF of them on Windows.
fn cut<'a>(all: &'a str, name: &str) -> Option<&'a str> {
    all.split("//# ").skip(1).find_map(|p| p.strip_prefix(name)?.trim_start_matches('\r').strip_prefix('\n'))
}

/// The WGSL of one part: the common head, the piece itself and what it leaves out.
fn source(part: &str) -> String {
    let all = include_str!("shaders/fx.wgsl");
    let cut = |name: &str| cut(all, name).expect("part of fx.wgsl");
    let own = cut(part);
    let mut s = String::with_capacity(16 << 10);
    s.push_str(&all[..all.find("//# ").unwrap_or(0)]);
    if !own.contains("fn pre(") {
        s.push_str(cut("pre"));
    }
    if own.contains("fn source(") {
        s.push_str(cut("warp"));
    }
    if part == "fade" {
        s.push_str(&blend_functions());
    }
    s.push_str(own);
    s
}

/// The blend modes from composite.wgsl (its `lum` is the same as in fx.wgsl).
fn blend_functions() -> String {
    let c = include_str!("shaders/composite.wgsl");
    let find = |s: &str| c.find(s).expect("blend functions in composite.wgsl");
    let (a, b, d, e) = (find("fn blend_ch("), find("fn lum("), find("fn clip_color("), find("// Dissolve"));
    format!("{}{}", &c[a..b], &c[d..e])
}

/// Textures kept from band to band, at most two.
#[derive(Default)]
pub struct Tmp([Option<Tex>; 2]);

impl Tmp {
    fn make(&mut self, gpu: &Gpu, i: usize, w: i32, h: i32, format: wgpu::TextureFormat) {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        if self.0[i].as_ref().is_none_or(|t| t.w < w || t.h < h || t.format != format) {
            self.0[i] = None;
            self.0[i] = Some(Tex::new(&gpu.device, "filter band", w, h, format, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING));
        }
    }

    fn view(&self, i: usize) -> &wgpu::TextureView {
        &self.0[i].as_ref().expect("made before").view
    }
}

/// What a filter reads.
pub struct Input<'a> {
    pub src: &'a wgpu::TextureView,
    pub sel: Option<&'a wgpu::TextureView>,
    pub map: Option<(&'a wgpu::TextureView, [i32; 2])>,
    pub dims: [i32; 2],
    pub depth: Depth,
    pub lock: bool,
}

/// Where a filter writes: `at` is the place of the target's first pixel in the document.
pub struct Output<'a> {
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub at: [i32; 2],
}

#[allow(clippy::too_many_arguments)]
fn pass(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, part: &'static str, entry: &'static str, u: &U, views: [&wgpu::TextureView; 4], out: (&wgpu::TextureView, wgpu::TextureFormat), at: [i32; 2], size: [i32; 2]) {
    let off = gpu.arena.push(u);
    let gpu = &*gpu;
    let layout = gpu.fx.layout.get_or_init(|| {
        let mut e = vec![gpu::uniform_entry(0, wgpu::ShaderStages::FRAGMENT, true)];
        e.extend((1..5).map(|b| gpu::tex_entry(b, false)));
        gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("fx"), entries: &e })
    });
    let bind = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fx"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &gpu.arena.buffer, offset: 0, size: wgpu::BufferSize::new(std::mem::size_of::<U>() as u64) }),
            },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(views[0]) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(views[1]) },
            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(views[2]) },
            wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(views[3]) },
        ],
    });
    let mut pipes = gpu.fx.pipes.borrow_mut();
    let pipe = pipes.entry((part, entry, out.1)).or_insert_with(|| {
        let mut modules = gpu.fx.modules.borrow_mut();
        let module = modules.entry(part).or_insert_with(|| gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(part), source: wgpu::ShaderSource::Wgsl(source(part).into()) }));
        let pl = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some(part), bind_group_layouts: &[Some(layout)], immediate_size: 0 });
        gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(part),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            fragment: Some(wgpu::FragmentState { module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[Some(wgpu::ColorTargetState { format: out.1, blend: None, write_mask: wgpu::ColorWrites::ALL })] }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        })
    });
    let mut pass = gpu::load_pass(enc, out.0, part);
    pass.set_pipeline(pipe);
    pass.set_bind_group(0, &bind, &[off]);
    pass.set_scissor_rect(at[0] as u32, at[1] as u32, size[0] as u32, size[1] as u32);
    pass.draw(0..3, 0..1);
}

/// Draws the filtered pixels of `r` (document pixels) into `out`. Whatever `r` is, a pixel
/// always gets the same colour.
pub fn draw(gpu: &mut Gpu, enc: &mut wgpu::CommandEncoder, tmp: &mut Tmp, f: &Fx, input: &Input, r: IRect, out: &Output) {
    let [w, h] = input.dims;
    let part = f.kind.def().part;
    let plan = f.plan(w, h);
    let mut flags = 0;
    flags |= if input.sel.is_some() { HAS_SEL } else { 0 };
    flags |= if input.lock && f.kind != Kind::LineArt { LOCK } else { 0 };
    flags |= if input.depth == Depth::F32 { FLOAT } else { 0 };
    let mut u = f.uniform(input.dims, flags);
    let white = gpu.white.view.clone();
    let sel = input.sel.unwrap_or(&white);
    let mut aux = None;
    if let Some(a) = plan.aux {
        let format = if input.depth == Depth::U8 { wgpu::TextureFormat::Rgba16Float } else { wgpu::TextureFormat::Rgba32Float };
        let small = cells(if a.whole { IRect { x0: 0, y0: 0, x1: w, y1: h } } else { r }, &a, input.dims);
        // Down in steps of at most 8 x 8 pixels.
        let (mut left, mut now) = (a.k, 0);
        let mut last: Option<IRect> = None;
        loop {
            let step = if left == a.k { a.k - (a.k - 1).max(0) / 3 * 3 } else { 3 };
            left -= step;
            let c = IRect { x0: small.x0 << left, y0: small.y0 << left, x1: small.x1 << left, y1: small.y1 << left };
            tmp.make(gpu, now, c.x1 - c.x0, c.y1 - c.y0, format);
            let mut s = U { dst_at: [c.x0, c.y0], way: step, ..u };
            // The filter's own first look at the pixels, or none.
            let mut views = [input.src, &white, &white, &white];
            if let Some(b) = last {
                (s.aux_at, s.aux_size) = ([b.x0, b.y0], [b.x1 - b.x0, b.y1 - b.y0]);
                s.flags |= FROM_AUX;
                views[1] = tmp.view(1 - now);
            }
            pass(gpu, enc, part, "fs_reduce", &s, views, (tmp.view(now), format), [0; 2], [c.x1 - c.x0, c.y1 - c.y0]);
            last = Some(c);
            now = 1 - now;
            if left == 0 {
                break;
            }
        }
        let size = [small.x1 - small.x0, small.y1 - small.y0];
        if a.sigma > 0.0 {
            for way in 0..2 {
                tmp.make(gpu, now, size[0], size[1], format);
                let s = U { dst_at: [small.x0, small.y0], aux_at: [small.x0, small.y0], aux_size: size, sigma: a.sigma, way, ..u };
                pass(gpu, enc, "blur", "fs_blur", &s, [&white, tmp.view(1 - now), &white, &white], (tmp.view(now), format), [0; 2], size);
                now = 1 - now;
            }
        }
        (u.aux_at, u.aux_size, u.k) = ([small.x0, small.y0], size, a.k);
        u.flags |= HAS_AUX;
        aux = Some(1 - now);
    }
    u.dst_at = out.at;
    if let Some((_, at)) = input.map {
        u.map_at = at;
        u.flags |= HAS_MAP;
    }
    let views = [input.src, aux.map_or(&white, |i| tmp.view(i)), sel, input.map.map_or(&white, |m| m.0)];
    pass(gpu, enc, part, "fs_main", &u, views, (out.view, out.format), [r.x0 - out.at[0], r.y0 - out.at[1]], [r.x1 - r.x0, r.y1 - r.y0]);
}

/// The pixels of the small picture that `r` needs. Beyond one pixel outside the document
/// they are all like their neighbour, which reading beyond the end gives as well.
fn cells(r: IRect, a: &Aux, [w, h]: [i32; 2]) -> IRect {
    let (n, m) = (1 << a.k, a.margin());
    let span = |lo: i32, hi: i32, size: i32| {
        let (top, least) = ((size + n - 1) / n + 2, -2);
        ((lo - a.reach).div_euclid(n) - m, (hi + a.reach + n - 1).div_euclid(n) + m, least, top)
    };
    let (x0, x1, lx, tx) = span(r.x0, r.x1, w);
    let (y0, y1, ly, ty) = span(r.y0, r.y1, h);
    IRect { x0: x0.max(lx), y0: y0.max(ly), x1: x1.min(tx), y1: y1.min(ty) }
}

/// Pixels a frame may read; more waits for the next one.
const PER_FRAME: f32 = 300e6;
/// Pixels of a helper texture, 32 MB each in an 8 bit document.
const MOST_AUX: i64 = 4 << 20;

/// Rows of a band for the self test, 0 to work it out.
pub static ROWS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Rows to filter in one go when a band is `w` pixels wide.
pub fn band_rows(f: &Fx, w: i32, dims: [i32; 2]) -> i32 {
    let plan = f.plan(dims[0], dims[1]);
    // Reading what lies around a band costs as well.
    let mut rows = (PER_FRAME / 2.0 / (w as f32 * plan.cost)) as i64;
    if let Some(a) = plan.aux.filter(|a| !a.whole) {
        rows = rows.min((MOST_AUX << (2 * a.k.min(6))) / w as i64);
        rows = rows.max((a.reach + (a.margin() << a.k)) as i64 / 2);
    }
    match ROWS.load(std::sync::atomic::Ordering::Relaxed) {
        0 => rows.clamp(16, 1 << 20) as i32,
        n => n,
    }
}

/// A filter on its way through the layer.
pub struct Job {
    f: Fx,
    map: Option<u64>,
    /// What is left, first in line at the end.
    bands: Vec<IRect>,
    each: f32,
    tmp: Tmp,
}

impl Job {
    /// `first`: the row to begin with, the top of what is on screen.
    fn new(f: Fx, r: IRect, dims: [i32; 2], first: i32) -> Self {
        let plan = f.plan(dims[0], dims[1]);
        let rows = band_rows(&f, (r.x1 - r.x0).max(1), dims);
        let mut bands: Vec<IRect> = Vec::new();
        let mut y = r.y0;
        while y < r.y1 {
            let end = (y + rows).min(r.y1);
            bands.push(IRect { x0: r.x0, y0: y, x1: r.x1, y1: end });
            y = end;
        }
        // Taken from the end: what is on screen comes first, then on downwards and around.
        let start = bands.iter().position(|b| b.y1 > first).unwrap_or(0);
        bands.rotate_left(start);
        bands.reverse();
        Job { f, map: None, bands, each: plan.cost, tmp: Tmp::default() }
    }
}

impl Canvas {
    /// Shows the active layer filtered. Small jobs are done when this returns, others go on
    /// with `step_fx`.
    pub fn start_fx(&mut self, gpu: &mut Gpu, f: Fx, first: i32) {
        self.ensure_active_full(gpu);
        let Some(i) = self.paint_index() else { return };
        let id = self.layers[i].id;
        let r = self.sel_clip(self.full());
        self.scratch_of(gpu, i);
        let mut job = Job::new(f, r, [self.w as i32, self.h as i32], first);
        if f.kind == Kind::Displace {
            job.map = self.layers.iter().find(|l| l.id == f.v[3] as u64 && l.pixels()).map(|l| l.id);
        }
        // The helper textures go on being used while a slider moves.
        if let Some(old) = self.fx_job.take() {
            job.tmp = old.tmp;
        }
        self.preview = Some(id);
        self.fx_job = Some(Box::new(job));
        self.step_fx(gpu);
    }

    /// The preview texture, first filled with the layer as it is.
    fn scratch_of(&mut self, gpu: &mut Gpu, i: usize) {
        if self.scratch.is_none() || self.preview != Some(self.layers[i].id) {
            let t = Tex::layer(&gpu.device, "filter preview", self.w, self.h, self.depth);
            let mut enc = gpu.encoder("filter start");
            gpu::copy_region(&mut enc, &self.layers[i].tex.texture, (0, 0), &t.texture, (0, 0), self.w, self.h);
            gpu.submit(enc);
            self.scratch = Some(t);
        }
    }

    /// The next bands of a running filter. Says whether some are left.
    pub fn step_fx(&mut self, gpu: &mut Gpu) -> bool {
        let Some(mut job) = self.fx_job.take() else { return false };
        let (Some(i), Some(scratch)) = (self.preview.and_then(|id| self.index_of(id)), self.scratch.take()) else { return false };
        let mut left = PER_FRAME;
        while left > 0.0 {
            let Some(b) = job.bands.pop() else { break };
            left -= (b.x1 - b.x0) as f32 * (b.y1 - b.y0) as f32 * job.each;
            let l = &self.layers[i];
            let map = job.map.and_then(|m| self.layers.iter().find(|l| l.id == m));
            let input = Input {
                src: &l.tex.view,
                sel: self.sel.as_ref().map(|s| &s.tex.view),
                map: map.map(|l| (&l.tex.view, l.origin)),
                dims: [self.w as i32, self.h as i32],
                depth: self.depth,
                lock: l.lock_alpha,
            };
            let out = Output { view: &scratch.view, format: scratch.format, at: [0; 2] };
            let mut enc = gpu.encoder("filter band");
            draw(gpu, &mut enc, &mut job.tmp, &job.f, &input, b, &out);
            gpu.submit(enc);
            self.mark_dirty(b);
        }
        self.scratch = Some(scratch);
        let more = !job.bands.is_empty();
        if more {
            self.fx_job = Some(job);
        }
        more
    }

    /// Everything that is left of a running filter.
    pub fn finish_fx(&mut self, gpu: &mut Gpu) {
        while self.step_fx(gpu) {}
    }

    /// The last step can be mixed with what was there before.
    pub fn can_fade(&self) -> bool {
        let Some(e) = self.undo.last() else { return false };
        matches!(&e.ops[..], [crate::canvas::Op::Pixels { layer, mask: false, .. }] if self.index_of(*layer).is_some_and(|i| self.is_full(i)))
    }

    /// Shows the last step on its layer with this opacity (percent) and blend mode over the
    /// pixels from before.
    pub fn preview_fade(&mut self, gpu: &mut Gpu, opacity: f32, mode: u32) {
        if !self.can_fade() {
            return;
        }
        let Some(crate::canvas::Op::Pixels { layer, x, y, tex, .. }) = self.undo.last().and_then(|e| e.ops.first()) else { return };
        let (id, at, size) = (*layer, [*x as i32, *y as i32], [tex.w as i32, tex.h as i32]);
        let old = tex.view.clone();
        let Some(i) = self.index_of(id) else { return };
        self.scratch_of(gpu, i);
        self.preview = Some(id);
        let Some(scratch) = self.scratch.take() else { return };
        let mut u = Fx::new(Kind::Blur, [0.0; VALUES]).uniform([self.w as i32, self.h as i32], if self.depth == Depth::F32 { FLOAT } else { 0 });
        (u.v[0], u.v[1], u.aux_at, u.aux_size) = (opacity, mode as f32, at, size);
        let white = gpu.white.view.clone();
        let mut enc = gpu.encoder("fade");
        pass(gpu, &mut enc, "fade", "fs_main", &u, [&self.layers[i].tex.view, &old, &white, &white], (&scratch.view, scratch.format), at, size);
        gpu.submit(enc);
        self.scratch = Some(scratch);
        self.mark_dirty(IRect { x0: at[0], y0: at[1], x1: at[0] + size[0], y1: at[1] + size[1] });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_parts_are_found_with_every_line_ending() {
        let text = "head\n//# blurred\nx\n//# blur\nfn a() {}\n//# end\n";
        for t in [text.to_string(), text.replace('\n', "\r\n")] {
            assert_eq!(cut(&t, "blur").map(str::trim), Some("fn a() {}"));
            assert_eq!(cut(&t, "blu"), None);
        }
    }

    #[test]
    fn the_list_is_in_order_and_sound() {
        for (i, d) in DEFS.iter().enumerate() {
            assert_eq!(d.kind as usize, i, "{}", d.name);
            assert!(d.params.len() <= VALUES);
            assert_eq!(d.kind.sound(d.kind.start()), d.kind.start(), "{}", d.name);
            assert!(d.group.is_empty() || GROUPS.contains(&d.group));
            if let Some(c) = d.kind.centre() {
                assert_eq!(d.params[c + 1].name, CY.name);
            }
            assert!(DEFS.iter().filter(|o| o.key == d.key || o.name == d.name).count() == 1);
        }
        assert_eq!(Kind::Blur.sound([f32::NAN; 8])[0], 4.0);
    }

    #[test]
    fn every_part_of_the_shader_is_valid() {
        let parts: std::collections::BTreeSet<_> = DEFS.iter().map(|d| d.part).chain(["fade"]).collect();
        for part in parts {
            let s = source(part);
            let m = wgpu::naga::front::wgsl::parse_str(&s).unwrap_or_else(|e| panic!("{part}: {}", e.emit_to_string(&s)));
            let mut v = wgpu::naga::valid::Validator::new(wgpu::naga::valid::ValidationFlags::all(), wgpu::naga::valid::Capabilities::all());
            v.validate(&m).unwrap_or_else(|e| panic!("{part}: {e:?}"));
        }
    }

    #[test]
    fn a_blur_keeps_its_width_however_it_is_split() {
        for s in [0.4f32, 2.0, 5.0, 5.1, 11.0, 40.0, 400.0] {
            let (k, small) = split(s);
            let n = 4f32.powi(k);
            let all = small * small * n + if k > 0 { (n - 1.0) / 12.0 + n / 3.0 } else { 0.0 };
            assert!((all.sqrt() - s).abs() < 0.01 * s, "{s}: {k} {small}");
            assert!(small <= 5.0);
        }
    }

    #[test]
    fn bands_cover_the_picture_once_and_start_on_screen() {
        for kind in DEFS.iter().map(|d| d.kind) {
            let mut f = Fx::new(kind, kind.start());
            f.v[0] = kind.def().params[0].hi;
            let r = IRect { x0: 0, y0: 0, x1: 8000, y1: 8000 };
            let j = Job::new(f, r, [8000, 8000], 5000);
            let mut b = j.bands.clone();
            let last = b.last().copied().unwrap();
            assert!(last.y0 <= 5000 && last.y1 > 5000);
            b.sort_by_key(|b| b.y0);
            assert_eq!((b[0].y0, b[b.len() - 1].y1), (0, 8000));
            assert!(b.windows(2).all(|w| w[0].y1 == w[1].y0));
        }
    }
}
