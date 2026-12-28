//! Fill layers: a colour, a gradient or a repeated pattern, kept as settings and worked
//! out by the compositor for every pixel it draws. The layer's texture is only the
//! colour (1 x 1), the gradient's table (256 x 1) or one tile of the pattern, whatever
//! the size of the picture. Painting on one paints its mask.

use std::sync::Arc;

use crate::canvas::{Canvas, IRect, Layer, Op};
use crate::depth::Depth;
use crate::gpu::{self, cflag, CompUniform, Gpu, Tex};

pub const KINDS: [&str; 3] = ["Colour", "Gradient", "Pattern"];
pub const SHAPES: [&str; 5] = ["Linear", "Radial", "Angle", "Reflected", "Diamond"];
/// Built-in patterns, drawn in two colours.
pub const PATTERNS: [&str; 10] = ["Dots", "Lines", "Grid", "Checks", "Hatching", "Cross hatching", "Bricks", "Canvas", "Paper fibres", "Sponge"];
/// The first pattern that comes from the brush textures (`tips::paper_pixels`).
pub const PAPERS: usize = 7;
/// Side of a drawn tile in texels, and how many of them make one pixel at 100 %.
const DRAWN: u32 = 128;
const DRAWN_PX: f32 = 4.0;
/// As many as the count in the file can say. Versions before 0.4 read the first 16.
pub const MAX_STOPS: usize = 255;

/// Position 0..1 and straight colour with opacity.
pub type Stops = Vec<(f32, [f32; 4])>;

/// Brings a gradient with too many stops (sorted) down to what fude keeps.
pub fn thin(s: &mut Stops) {
    if s.len() > MAX_STOPS {
        *s = (0..MAX_STOPS).map(|i| i as f32 / (MAX_STOPS - 1) as f32).map(|t| (t, sample(s, t))).collect();
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gradient {
    /// Position 0..1 and colour with opacity, in any order.
    pub stops: Vec<(f32, [f32; 4])>,
    pub shape: u8,
    /// Degrees, 90 runs upwards.
    pub angle: f32,
    pub scale: f32,
    /// Where the middle sits, from the picture's centre, in parts of its size.
    pub offset: [f32; 2],
    pub reverse: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tile {
    Drawn(u8),
    /// Screentone: dots (0) or lines (1) that cover `density` percent.
    Tone { lines: bool, density: u8 },
    /// A picture as PNG data, unpacked only when the tile is uploaded.
    Image(Arc<[u8]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pattern {
    pub tile: Tile,
    /// Colours of a drawn pattern: the marks and the ground.
    pub fg: [f32; 4],
    pub bg: [f32; 4],
    pub scale: f32,
    pub angle: f32,
    pub offset: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Color([f32; 3]),
    Gradient(Gradient),
    Pattern(Pattern),
}

/// The gradient's colour at `t`; `stops` sorted by position.
fn sample(stops: &[(f32, [f32; 4])], t: f32) -> [f32; 4] {
    match stops.iter().position(|s| s.0 >= t) {
        None => stops.last().map_or([0.0; 4], |s| s.1),
        Some(0) => stops[0].1,
        Some(k) => {
            let (a, b) = (stops[k - 1], stops[k]);
            let f = ((t - a.0) / (b.0 - a.0).max(1e-6)).clamp(0.0, 1.0);
            std::array::from_fn(|c| a.1[c] + (b.1[c] - a.1[c]) * f)
        }
    }
}

fn premul(c: [f32; 4], d: Depth) -> Vec<u8> {
    let a = c[3].clamp(0.0, 1.0);
    let v = |x: f32| x.clamp(0.0, 1.0) * a;
    d.pack(&[v(c[0]), v(c[1]), v(c[2]), a])
}

/// Whether drawn pattern `k` has a mark at `u`, `v` (0..1 over the tile).
fn mark(k: u8, u: f32, v: f32) -> bool {
    let line = |x: f32, n: f32, w: f32| (x * n).rem_euclid(1.0) < w;
    match k {
        0 => {
            let near = |x: f32, y: f32| (u - x).hypot(v - y) < 0.17;
            near(0.25, 0.25) || near(0.75, 0.75)
        }
        1 => line(v, 4.0, 0.25),
        2 => line(u, 2.0, 0.0625) || line(v, 2.0, 0.0625),
        3 => ((u * 4.0) as i32 + (v * 4.0) as i32) % 2 == 0,
        4 => line(u + v, 4.0, 0.25),
        5 => line(u + v, 4.0, 0.2) || line(u - v, 4.0, 0.2),
        _ => line(v, 4.0, 0.125) || line(u + 0.25 * ((v * 4.0) as i32 % 2) as f32, 2.0, 0.0625),
    }
}

/// Whether a screentone that covers the part `d` has a mark there. Above one half the
/// ground shows as dots.
fn tone(lines: bool, d: f32, u: f32, v: f32) -> bool {
    if lines {
        return (v * 4.0).rem_euclid(1.0) < d;
    }
    // Two dots per tile, so rows are shifted against each other: a screen at 45 degrees.
    let dots = |d: f32, o: f32| {
        let r = (d / std::f32::consts::TAU).sqrt();
        let near = |x: f32, y: f32| {
            let far = |a: f32, b: f32| ((a - b + 0.5).rem_euclid(1.0) - 0.5).abs();
            far(u, x).hypot(far(v, y)) < r
        };
        near(0.25, 0.25 + o) || near(0.75, 0.75 + o)
    };
    if d <= 0.5 { dots(d, 0.0) } else { !dots(1.0 - d, 0.5) }
}

impl Gradient {
    pub fn sorted(&self) -> Stops {
        let mut s = self.stops.clone();
        s.sort_by(|a, b| a.0.total_cmp(&b.0));
        s
    }

    /// The colour at `t`, before turning it round.
    pub fn at(&self, t: f32) -> [f32; 4] {
        sample(&self.sorted(), t)
    }

    /// 256 premultiplied colours along the gradient.
    pub fn table(&self) -> Vec<u8> {
        self.table_in(Depth::U8)
    }

    fn table_in(&self, d: Depth) -> Vec<u8> {
        let s = self.sorted();
        (0..256)
            .flat_map(|i| {
                let t = i as f32 / 255.0;
                premul(sample(&s, if self.reverse { 1.0 - t } else { t }), d)
            })
            .collect()
    }

    /// One more stop in the middle of the widest gap, in the colour that is there.
    pub fn add_stop(&mut self) {
        if self.stops.len() >= MAX_STOPS {
            return;
        }
        let s = self.sorted();
        let gap = s.windows(2).max_by(|a, b| (a[1].0 - a[0].0).total_cmp(&(b[1].0 - b[0].0)));
        let t = gap.map_or(0.5, |g| (g[0].0 + g[1].0) * 0.5);
        self.stops.push((t, sample(&s, t)));
    }
}

impl Fill {
    /// Menu entry `k` of `KINDS` with settings to start from.
    pub fn new(k: usize, fg: [f32; 3], bg: [f32; 3]) -> Self {
        let solid = |c: [f32; 3]| [c[0], c[1], c[2], 1.0];
        match k {
            0 => Fill::Color(fg),
            1 => Fill::Gradient(Gradient { stops: vec![(0.0, solid(fg)), (1.0, solid(bg))], shape: 0, angle: 90.0, scale: 1.0, offset: [0.0; 2], reverse: false }),
            _ => Fill::Pattern(Pattern { tile: Tile::Drawn(0), fg: solid(fg), bg: [bg[0], bg[1], bg[2], 0.0], scale: 1.0, angle: 0.0, offset: [0.0; 2] }),
        }
    }

    pub fn kind(&self) -> usize {
        match self {
            Fill::Color(_) => 0,
            Fill::Gradient(_) => 1,
            Fill::Pattern(_) => 2,
        }
    }

    pub fn name(&self) -> &'static str {
        ["Colour fill", "Gradient fill", "Pattern fill"][self.kind()]
    }

    /// The layer's texture: size and premultiplied pixels, in the depth of `table_depth`.
    pub(crate) fn table(&self, max: u32, d: Depth) -> (u32, u32, Vec<u8>) {
        match self {
            Fill::Color(c) => (1, 1, premul([c[0], c[1], c[2], 1.0], d)),
            Fill::Gradient(g) => (256, 1, g.table_in(d)),
            Fill::Pattern(p) => match &p.tile {
                Tile::Image(png) => match crate::guard::any_png(png, |w, h| crate::guard::fits(w, h, max)) {
                    Ok(img) => {
                        let (w, h, mut px) = (img.width(), img.height(), img.into_rgba8().into_raw());
                        crate::io::premultiply(&mut px);
                        (w, h, px)
                    }
                    Err(_) => (1, 1, vec![0; 4]),
                },
                tile @ (Tile::Drawn(_) | Tile::Tone { .. }) => {
                    let k = if let Tile::Drawn(k) = tile { *k } else { 0 };
                    let marked = |u: f32, v: f32| match tile {
                        Tile::Tone { lines, density } => tone(*lines, *density as f32 / 100.0, u, v),
                        _ => mark(k, u, v),
                    };
                    let paper = (k as usize).checked_sub(PAPERS).and_then(|n| crate::tips::paper_pixels(n as u32 + 1, ""));
                    let (n, cover) = match paper {
                        Some(px) => (gpu::PAPER_SIZE, px),
                        None => {
                            // Sixteen samples per texel keep the edges smooth.
                            let at = |x: u32, s: u32| (x as f32 + (s as f32 + 0.5) / 4.0) / DRAWN as f32;
                            let texel = |i: u32| (0..16).filter(|s| marked(at(i % DRAWN, s % 4), at(i / DRAWN, s / 4))).count() as u32;
                            (DRAWN, (0..DRAWN * DRAWN).map(|i| ((texel(i) * 255 + 8) / 16) as u8).collect())
                        }
                    };
                    let pre = |c: [f32; 4]| [c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]];
                    let (f, b) = (pre(p.fg), pre(p.bg));
                    let shades: Vec<[u8; 4]> = (0..256).map(|v| std::array::from_fn(|c| ((b[c] + (f[c] - b[c]) * v as f32 / 255.0).clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
                    (n, n, cover.iter().flat_map(|&v| shades[v as usize]).collect())
                }
            },
        }
    }

    /// Colours and gradients come as fine as the document, patterns are 8 bit pictures.
    fn table_depth(&self, doc: Depth) -> Depth {
        if matches!(self, Fill::Pattern(_)) { Depth::U8 } else { doc }
    }

    /// The texture of `self` is the same as that of `o` (only its placing may differ).
    pub(crate) fn same_table(&self, o: &Fill) -> bool {
        match (self, o) {
            (Fill::Gradient(a), Fill::Gradient(b)) => a.stops == b.stops && a.reverse == b.reverse,
            (Fill::Pattern(a), Fill::Pattern(b)) => a.tile == b.tile && a.fg == b.fg && a.bg == b.bg,
            (a, b) => a == b,
        }
    }

    /// How the shader works this out: the kind, and a turn, zoom and shift from picture
    /// to gradient or tile coordinates (x' = ax + by + e, y' = -bx + ay + f).
    fn place(&self, w: u32, h: u32) -> (i32, [f32; 4]) {
        let (w, h) = (w as f32, h as f32);
        match self {
            Fill::Color(_) => (0, [0.0; 4]),
            Fill::Gradient(g) => {
                let (s, c) = g.angle.to_radians().sin_cos();
                let mut len = ((w * c).abs() + (h * s).abs()).max(1.0) * g.scale.max(0.01);
                let mut mid = 0.5;
                if g.shape != 0 {
                    // From the middle outwards.
                    len *= 0.5;
                    mid = 0.0;
                }
                let (a, b) = (c / len, -s / len);
                let (cx, cy) = (w * (0.5 + g.offset[0]), h * (0.5 + g.offset[1]));
                (1 + g.shape.min(4) as i32, [a, b, mid - cx * a - cy * b, cx * b - cy * a])
            }
            Fill::Pattern(p) => {
                let k = match &p.tile {
                    Tile::Drawn(k) if (*k as usize) < PAPERS => DRAWN_PX,
                    Tile::Tone { .. } => DRAWN_PX,
                    _ => 1.0,
                } / p.scale.max(0.01);
                let (s, c) = p.angle.to_radians().sin_cos();
                let (a, b) = (c * k, -s * k);
                let [x, y] = p.offset;
                (6, [a, b, -x * a - y * b, x * b - y * a])
            }
        }
    }

    /// Sets a compositing uniform up to draw this fill (its texture as the layer).
    pub fn setup(&self, u: &mut CompUniform, w: u32, h: u32) {
        let (kind, [a, b, e, f]) = self.place(w, h);
        u.flags |= cflag::FILL;
        // The grey of a live mask stroke stays in color.r.
        u.color[1..4].copy_from_slice(&[a, b, e]);
        u.pad = [kind, f.to_bits() as i32];
    }

    /// Turns or mirrors the fill with the picture (`Canvas::reorient`).
    /// `w`, `h`: the picture's size before.
    fn reorient(&mut self, how: u8, w: f32, h: f32) {
        let turn = |a: f32| {
            let a = match how {
                1 => a - 90.0,
                2 => a + 180.0,
                3 => a + 90.0,
                4 => 180.0 - a,
                _ => -a,
            };
            a - (a / 360.0).round() * 360.0
        };
        match self {
            Fill::Color(_) => {}
            Fill::Gradient(g) => {
                g.angle = turn(g.angle);
                let [x, y] = g.offset;
                g.offset = match how {
                    1 => [-y, x],
                    2 => [-x, -y],
                    3 => [y, -x],
                    4 => [-x, y],
                    _ => [x, -y],
                };
                // Mirrored, an angle gradient runs round the other way.
                g.reverse ^= g.shape == 2 && how >= 4;
            }
            // A tile cannot be mirrored, but it goes on starting at the same spot.
            Fill::Pattern(p) => {
                if how < 4 {
                    p.angle = turn(p.angle);
                }
                let [x, y] = p.offset;
                p.offset = match how {
                    1 => [h - y, x],
                    2 => [w - x, h - y],
                    3 => [y, w - x],
                    4 => [w - x, y],
                    _ => [x, h - y],
                };
            }
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![self.kind() as u8];
        let f = |out: &mut Vec<u8>, v: &[f32]| v.iter().for_each(|x| out.extend_from_slice(&x.to_le_bytes()));
        match self {
            Fill::Color(c) => f(&mut out, c),
            Fill::Gradient(g) => {
                out.extend_from_slice(&[g.shape, g.reverse as u8, g.stops.len().min(MAX_STOPS) as u8]);
                f(&mut out, &[g.angle, g.scale, g.offset[0], g.offset[1]]);
                for (t, c) in g.stops.iter().take(MAX_STOPS) {
                    f(&mut out, &[*t]);
                    f(&mut out, c);
                }
            }
            Fill::Pattern(p) => {
                out.push(match p.tile {
                    Tile::Drawn(k) => k,
                    // Version 0.3 shows dots and lines of its own instead.
                    Tile::Tone { lines, .. } => lines as u8,
                    Tile::Image(_) => 255,
                });
                f(&mut out, &p.fg);
                f(&mut out, &p.bg);
                f(&mut out, &[p.scale, p.angle, p.offset[0], p.offset[1]]);
                if let Tile::Image(png) = &p.tile {
                    out.extend_from_slice(png);
                }
                if let Tile::Tone { density, .. } = p.tile {
                    out.extend_from_slice(&[1, density]);
                }
            }
        }
        out
    }

    /// Reads what `encode` wrote; None for damaged or unknown data.
    pub fn decode(b: &[u8]) -> Option<Self> {
        fn floats<const N: usize>(b: &mut &[u8], lo: f32, hi: f32) -> Option<[f32; N]> {
            let (now, rest) = b.split_at_checked(N * 4)?;
            *b = rest;
            let v: [f32; N] = std::array::from_fn(|i| f32::from_le_bytes([now[i * 4], now[i * 4 + 1], now[i * 4 + 2], now[i * 4 + 3]]));
            v.iter().all(|x| x.is_finite()).then(|| v.map(|x| x.clamp(lo, hi)))
        }
        let (&kind, mut b) = b.split_first()?;
        let r = &mut b;
        Some(match kind {
            0 => Fill::Color(floats(r, 0.0, 1.0)?),
            1 => {
                let (head, rest) = r.split_at_checked(3)?;
                *r = rest;
                let [angle] = floats(r, -360.0, 360.0)?;
                let [scale] = floats(r, 0.01, 100.0)?;
                let offset = floats(r, -10.0, 10.0)?;
                let mut stops = Vec::new();
                for _ in 0..(head[2] as usize).min(MAX_STOPS) {
                    let [t] = floats(r, 0.0, 1.0)?;
                    stops.push((t, floats(r, 0.0, 1.0)?));
                }
                if stops.is_empty() {
                    return None;
                }
                Fill::Gradient(Gradient { stops, shape: head[0].min(4), angle, scale, offset, reverse: head[1] != 0 })
            }
            2 => {
                let (&k, rest) = r.split_first()?;
                *r = rest;
                let (fg, bg) = (floats(r, 0.0, 1.0)?, floats(r, 0.0, 1.0)?);
                let [scale] = floats(r, 0.01, 100.0)?;
                let [angle] = floats(r, -360.0, 360.0)?;
                let offset = floats(r, -1e6, 1e6)?;
                let tile = if k == 255 { Tile::Image((*r).into()) } else if let (0 | 1, [1, d, ..]) = (k, *r) { Tile::Tone { lines: k == 1, density: (*d).clamp(1, 99) } } else { Tile::Drawn(k.min(PATTERNS.len() as u8 - 1)) };
                Fill::Pattern(Pattern { tile, fg, bg, scale, angle, offset })
            }
            _ => return None,
        })
    }

    /// Memory the settings hold (a picture's data).
    pub fn bytes(&self) -> u64 {
        match self {
            Fill::Pattern(Pattern { tile: Tile::Image(p), .. }) => p.len() as u64 + 64,
            _ => 256,
        }
    }
}

impl Canvas {
    pub fn active_fill(&self) -> Option<&Fill> {
        self.layers.get(self.active)?.fill.as_deref()
    }

    /// The active layer is worked out from settings: painting on it paints its mask.
    pub fn active_computed(&self) -> bool {
        self.layers.get(self.active).is_some_and(|l| l.computed())
    }

    /// A fill layer: no pixels, only what its settings need.
    pub fn create_fill(&mut self, gpu: &Gpu, name: &str, fill: Fill) -> Layer {
        let mut l = self.create_group(gpu, name);
        l.group = false;
        l.tex = self.fill_tex(gpu, &fill);
        l.fill = Some(Box::new(fill));
        l
    }

    pub(crate) fn fill_tex(&self, gpu: &Gpu, fill: &Fill) -> Tex {
        let d = fill.table_depth(self.depth);
        let (w, h, px) = fill.table(gpu.max_tex, d);
        let tex = Tex::layer(&gpu.device, "fill", w, h, d);
        gpu.write_raw(&tex.texture, 0, 0, w, h, &px);
        tex
    }

    /// The document has another bit depth now: fill layer `i` gets its table anew.
    pub(crate) fn write_fill(&mut self, gpu: &Gpu, i: usize) {
        if let Some(f) = &self.layers[i].fill
            && self.layers[i].tex.format != f.table_depth(self.depth).format()
        {
            self.layers[i].tex = self.fill_tex(gpu, f);
            self.layers[i].rev += 1;
        }
    }

    /// Adds a fill layer in the new layer slot; the selection, if any, becomes its mask.
    pub fn add_fill(&mut self, gpu: &Gpu, fill: Fill) {
        let name = self.unique_name(fill.name());
        let layer = self.create_fill(gpu, &name, fill);
        self.add_masked(gpu, layer, "New fill layer");
    }

    /// Changes a fill layer's settings without a history step; returns the old ones.
    pub fn set_fill(&mut self, gpu: &Gpu, id: u64, new: Fill) -> Option<Fill> {
        let i = self.index_of(id)?;
        let old = std::mem::replace(self.layers[i].fill.as_deref_mut()?, new);
        let now = self.layers[i].fill.as_deref()?;
        if *now != old {
            let tex = (!now.same_table(&old)).then(|| self.fill_tex(gpu, now));
            let l = &mut self.layers[i];
            if let Some(tex) = tex {
                l.tex = tex;
            }
            l.rev += 1;
            self.full_dirty = true;
        }
        Some(old)
    }

    /// One history step from `old` to the layer's current settings.
    pub fn commit_fill(&mut self, id: u64, old: Fill) {
        if self.index_of(id).and_then(|i| self.layers[i].fill.as_deref()).is_some_and(|f| *f != old) {
            self.push_history("Fill settings", vec![Op::Fill { id, fill: Box::new(old) }]);
        }
    }

    fn change_fills(&mut self, gpu: &Gpu, change: impl Fn(&mut Fill)) -> Vec<Op> {
        let mut ops = Vec::new();
        for i in 0..self.layers.len() {
            let Some(mut f) = self.layers[i].fill.as_deref().cloned() else { continue };
            change(&mut f);
            let id = self.layers[i].id;
            if let Some(old) = self.set_fill(gpu, id, f) {
                ops.push(Op::Fill { id, fill: Box::new(old) });
            }
        }
        ops
    }

    /// Turns every fill with the picture; returns the steps that undo it.
    pub(crate) fn turn_fills(&mut self, gpu: &Gpu, how: u8, w: f32, h: f32) -> Vec<Op> {
        self.change_fills(gpu, |f| f.reorient(how, w, h))
    }

    /// Patterns move along when the picture gets another edge, so they stay under the
    /// paint they were under.
    pub(crate) fn shift_fills(&mut self, gpu: &Gpu, by: [f32; 2]) -> Vec<Op> {
        self.change_fills(gpu, |f| {
            if let Fill::Pattern(p) = f {
                p.offset = [p.offset[0] + by[0], p.offset[1] + by[1]];
            }
        })
    }

    /// Scales patterns with the picture (gradients follow its size anyway).
    pub(crate) fn scale_fills(&mut self, gpu: &Gpu, k: f32) -> Vec<Op> {
        self.change_fills(gpu, |f| {
            if let Fill::Pattern(p) = f {
                p.scale = (p.scale * k).clamp(0.01, 100.0);
                p.offset = p.offset.map(|v| v * k);
            }
        })
    }

    /// What fill layer `i` shows, as a document sized texture without its mask.
    fn fill_picture(&self, gpu: &mut Gpu, i: usize) -> Tex {
        let l = &self.layers[i];
        let out = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        let mut u = CompUniform { color: [0.0; 4], layer_opacity: 1.0, stroke_opacity: 0.0, mode: 0, flags: cflag::OUT_LAYER, offset: [0, 0], origin: [0, 0], clip_off: [0, 0], pad: [0, 0] };
        if let Some(f) = &l.fill {
            f.setup(&mut u, self.w, self.h);
        }
        let mut enc = gpu.encoder("fill picture");
        let off = gpu.arena.push(&u);
        let bind = self.comp_bind(gpu, &gpu.white.view, &l.tex.view, None, None);
        {
            let mut pass = gpu::load_pass(&mut enc, &out.view, "fill picture");
            pass.set_pipeline(&gpu.pipes(self.depth).comp);
            pass.set_bind_group(0, &gpu.comp_ubind, &[off]);
            pass.set_bind_group(1, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit(enc);
        out
    }

    /// In the document's depth.
    pub fn read_fill(&self, gpu: &mut Gpu, i: usize) -> Vec<u8> {
        let tex = self.fill_picture(gpu, i);
        gpu.read_raw(&tex.texture, 0, 0, self.w, self.h)
    }

    /// Puts a layer with the pixels `tex` where layer `i` is, as one step. `keep` takes
    /// its mask and style over, otherwise they are part of the pixels already.
    pub(crate) fn replace_layer(&mut self, gpu: &Gpu, i: usize, tex: Tex, keep: bool, label: &'static str) {
        let mut new = self.create_group(gpu, "");
        new.group = false;
        new.tex = tex;
        let l = &self.layers[i];
        (new.name, new.opacity, new.blend, new.visible, new.lock_alpha, new.clip, new.parent, new.mask_on, new.tags) = l.props();
        if keep {
            new.style = l.style.as_ref().map(|s| crate::stylegpu::Styled::new(s.set.clone()));
            if let Some(m) = &l.mask {
                let copy = Tex::mask(&gpu.device, "layer mask", m.w, m.h);
                let mut enc = gpu.encoder("copy mask");
                gpu::copy_region(&mut enc, &m.texture, (0, 0), &copy.texture, (0, 0), m.w, m.h);
                gpu.queue.submit(std::iter::once(enc.finish()));
                new.mask = Some(copy);
            }
        }
        let id = new.id;
        let mut old = std::mem::replace(&mut self.layers[i], new);
        old.style.iter_mut().for_each(|s| s.free());
        self.edit_mask = false;
        self.full_dirty = true;
        self.push_history(label, vec![Op::Insert { index: i, layer: Box::new(old) }, Op::Remove { id }]);
    }

    /// Turns the active fill layer into an ordinary layer that looks the same.
    pub fn rasterize_layer(&mut self, gpu: &mut Gpu) -> bool {
        let i = self.active;
        if self.active_fill().is_none() {
            return self.rasterize_source(gpu);
        }
        let tex = self.fill_picture(gpu, i);
        self.replace_layer(gpu, i, tex, true, "Rasterize layer");
        true
    }

    /// Where fill layer `i` can show anything: its mask's painted part, or everywhere.
    pub(crate) fn fill_bounds(&self, gpu: &Gpu, i: usize) -> IRect {
        let Some(m) = self.layers[i].live_mask() else { return self.full() };
        let px = gpu.read_r8(&m.texture, 0, 0, m.w, m.h);
        let mut r: Option<IRect> = None;
        for (y, row) in px.chunks_exact(m.w as usize).enumerate() {
            let Some(x0) = row.iter().position(|&v| v > 0) else { continue };
            let x1 = row.iter().rposition(|&v| v > 0).unwrap_or(x0) + 1;
            let line = IRect::new(x0 as i32, y as i32, x1 as i32, y as i32 + 1);
            r = Some(r.map_or(line, |r| r.union(&line)));
        }
        r.unwrap_or(IRect::EMPTY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> [Fill; 4] {
        let mut v = [0, 1, 2, 2].map(|k| Fill::new(k, [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]));
        if let Fill::Gradient(g) = &mut v[1] {
            (g.shape, g.angle, g.scale, g.offset, g.reverse) = (3, -30.0, 1.5, [0.1, -0.2], true);
            g.add_stop();
        }
        if let Fill::Pattern(p) = &mut v[3] {
            (p.tile, p.scale) = (Tile::Image(vec![1, 2, 3].into()), 2.0);
        }
        v
    }

    #[test]
    fn every_kind_survives_saving() {
        for f in all() {
            let b = f.encode();
            assert_eq!(Fill::decode(&b).as_ref(), Some(&f));
            for n in 0..b.len().min(30) {
                let _ = Fill::decode(&b[..n]);
            }
        }
        assert_eq!(Fill::decode(&[]), None);
        assert_eq!(Fill::decode(&[7, 0]), None);
    }

    #[test]
    fn gradients_run_from_edge_to_edge() {
        let mut f = Fill::new(1, [0.0; 3], [1.0; 3]);
        let at = |f: &Fill, x: f32, y: f32| {
            let (_, [a, b, e, _]) = f.place(200, 100);
            x * a + y * b + e
        };
        // Upwards: starts at the bottom.
        assert!(at(&f, 50.0, 100.0).abs() < 1e-5 && (at(&f, 50.0, 0.0) - 1.0).abs() < 1e-5);
        if let Fill::Gradient(g) = &mut f {
            g.angle = 0.0;
        }
        assert!(at(&f, 0.0, 30.0).abs() < 1e-5 && (at(&f, 200.0, 30.0) - 1.0).abs() < 1e-5);
        // Turned right by 90 degrees it runs down, and four turns change nothing.
        let first = f.clone();
        f.reorient(1, 200.0, 100.0);
        assert!(matches!(&f, Fill::Gradient(g) if g.angle == -90.0));
        [(100.0, 200.0), (200.0, 100.0), (100.0, 200.0)].iter().for_each(|&(w, h)| f.reorient(1, w, h));
        assert_eq!(f, first);
        // A pattern turns around the same spot of the picture, also mirrored twice.
        for (how, n) in [(1, 4), (2, 2), (3, 4), (4, 2), (5, 2)] {
            let mut p = Fill::new(2, [0.0; 3], [1.0; 3]);
            if let Fill::Pattern(p) = &mut p {
                p.offset = [30.0, 10.0];
            }
            let first = p.clone();
            let (mut w, mut h) = (200.0, 100.0);
            for _ in 0..n {
                p.reorient(how, w, h);
                if how == 1 || how == 3 {
                    (w, h) = (h, w);
                }
            }
            assert_eq!(p, first, "{how}");
        }
    }

    #[test]
    fn tables_have_their_size() {
        for (f, size) in all().iter().zip([(1, 1), (256, 1), (DRAWN, DRAWN), (1, 1)]) {
            let (w, h, px) = f.table(8192, Depth::U8);
            assert_eq!((w, h, px.len()), (size.0, size.1, (w * h * 4) as usize));
        }
        for k in 0..PATTERNS.len() as u8 {
            let Fill::Pattern(mut p) = Fill::new(2, [0.0; 3], [1.0; 3]) else { return };
            p.tile = Tile::Drawn(k);
            let (_, _, px) = Fill::Pattern(p).table(8192, Depth::U8);
            let (lo, hi) = px.chunks_exact(4).fold((255, 0), |(l, h), p| (p[3].min(l), p[3].max(h)));
            assert!(hi > 200 && hi - lo > 100, "{} {lo} {hi}", PATTERNS[k as usize]);
        }
    }

    #[test]
    fn many_stops_are_kept_and_far_too_many_thinned() {
        let Fill::Gradient(mut g) = Fill::new(1, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]) else { return };
        g.stops = (0..200).map(|i| (i as f32 / 199.0, [i as f32 / 199.0, 0.5, (i % 2) as f32, 1.0])).collect();
        let f = Fill::Gradient(g.clone());
        assert_eq!(Fill::decode(&f.encode()), Some(f));
        g.stops = (0..5000).map(|i| (i as f32 / 4999.0, [i as f32 / 4999.0, 0.0, 0.0, 1.0])).collect();
        thin(&mut g.stops);
        assert!(g.stops.len() == MAX_STOPS && g.stops[0].0 == 0.0 && g.stops[MAX_STOPS - 1].0 == 1.0 && g.stops.iter().all(|s| (s.0 - s.1[0]).abs() < 1e-3));
    }

    #[test]
    fn a_new_stop_keeps_the_look() {
        let Fill::Gradient(mut g) = Fill::new(1, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]) else { return };
        let before = g.table();
        g.add_stop();
        assert_eq!(g.stops.len(), 3);
        assert!(g.table().iter().zip(&before).all(|(a, b)| a.abs_diff(*b) <= 1));
    }
}
