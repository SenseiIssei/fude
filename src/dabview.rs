//! Small pictures of what a brush paints, for the lists. The real engine runs a short
//! stroke and the dabs are drawn here on the CPU the way stamp.wgsl does it, one picture
//! at a time. They live in one texture of a fixed size; when it is full the picture not
//! seen for the longest makes room.

use egui::{Color32, ColorImage, Rect, TextureHandle, TextureOptions};

use crate::brush::{Brush, Sample, StrokeEngine};
use crate::dual::tex_mode;
use crate::gpu::{StampInstance, PAPER_SIZE, TIP_SIZE};
use crate::sensors;

/// One picture's size in pixels.
pub const W: usize = 176;
pub const H: usize = 32;
const COLUMNS: usize = 2;
const ROWS: usize = 20;
/// Longer strokes than this say nothing more at this size.
const MAX_DABS: usize = 1500;

/// Brushes with colours of their own are shown in these, everything else in white to be
/// tinted.
const INK: [[f32; 3]; 2] = [[0.25, 0.55, 0.95], [0.98, 0.7, 0.3]];

struct Slot {
    key: u64,
    seen: u64,
}

/// The pictures there are.
#[derive(Default)]
pub struct Shelf {
    tex: Option<TextureHandle>,
    slots: Vec<Slot>,
    frame: u64,
    /// Drawn in this frame.
    fresh: u32,
}

impl Shelf {
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// To be called before the pictures of a frame are asked for.
    pub fn begin(&mut self, ctx: &egui::Context) {
        let n = ctx.cumulative_frame_nr();
        if n != self.frame {
            (self.frame, self.fresh) = (n, 0);
        }
    }

    /// The picture for `key`, where it is in the texture and whether it has colours. None
    /// while it is still to be drawn: one or two come with every frame.
    pub fn picture(&mut self, ctx: &egui::Context, key: u64, b: &Brush) -> Option<(egui::TextureId, Rect)> {
        let k = match self.slots.iter().position(|s| s.key == key) {
            Some(k) => k,
            None => {
                let k = if self.slots.len() < COLUMNS * ROWS {
                    self.slots.len()
                } else {
                    // What is on screen now stays.
                    let (k, s) = self.slots.iter().enumerate().min_by_key(|(_, s)| s.seen)?;
                    if s.seen >= self.frame {
                        return None;
                    }
                    k
                };
                if self.fresh >= 2 {
                    ctx.request_repaint();
                    return None;
                }
                self.fresh += 1;
                let img = ColorImage::from_rgba_unmultiplied([W, H], &stroke(b));
                let tex = self.tex.get_or_insert_with(|| ctx.load_texture("brush strokes", ColorImage::filled([COLUMNS * W, ROWS * H], Color32::TRANSPARENT), TextureOptions::LINEAR));
                tex.set_partial([k % COLUMNS * W, k / COLUMNS * H], img, TextureOptions::LINEAR);
                let s = Slot { key, seen: 0 };
                if k < self.slots.len() { self.slots[k] = s } else { self.slots.push(s) }
                k
            }
        };
        self.slots[k].seen = self.frame;
        let at = |x: usize, y: usize| egui::pos2(x as f32 / (COLUMNS * W) as f32, y as f32 / (ROWS * H) as f32);
        let (x, y) = (k % COLUMNS * W, k / COLUMNS * H);
        Some((self.tex.as_ref()?.id(), Rect::from_min_max(at(x, y), at(x + W, y + H))))
    }
}

/// How large a brush is drawn at this size: bigger brushes look bigger, but all fit.
fn shown_size(b: &Brush) -> f32 {
    (H as f32 * 0.8).min(3.0 + b.size.sqrt() * 2.2).max(1.5)
}

/// The brush as it is shown, and how much smaller it got.
fn small(b: &Brush) -> (Brush, f32) {
    let size = shown_size(b);
    let k = (size / b.size.max(1.0)).min(4.0);
    let mut s = Brush { size, smoothing: 0.0, scatter: b.scatter.min(1.2), spacing: b.spacing.max(0.04), ..b.clone() };
    s.dy.air = 0.0;
    for l in &mut s.dy.links {
        // The way is as much shorter as the brush is smaller.
        l.span = match l.sensor {
            sensors::Sensor::Distance => (l.span * k).max(1.0),
            sensors::Sensor::Speed => 1500.0,
            _ => l.span,
        };
    }
    (s, k)
}

/// The brush's stroke as RGBA, `W` by `H`: white, or in colours for brushes that vary
/// them.
pub fn stroke(b: &Brush) -> Vec<u8> {
    let (b, k) = small(b);
    let mut e = StrokeEngine::default();
    e.ink = INK;
    let (mut first, mut second) = (Vec::new(), Vec::new());
    let r = b.size * 0.5;
    let n = 40;
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let way = (t * std::f32::consts::TAU).sin();
        let s = Sample {
            x: r + 2.0 + t * (W as f32 - 2.0 * r - 4.0),
            y: H as f32 * 0.5 - way * (H as f32 * 0.5 - r * 0.85 - 1.0).max(1.5),
            pressure: (t * std::f32::consts::PI).sin().max(0.04),
            tilt: [t * 55.0, 12.0],
            twist: t * 180.0,
            // Slow at the ends, fast in the middle.
            time: (t as f64 + 0.12 * (t as f64 * std::f64::consts::TAU).sin()) * 0.12,
        };
        if i == 0 { e.begin(s, &b, &mut first) } else { e.add(s, &b, &mut first) }
        second.append(e.second_dabs());
        if first.len() > MAX_DABS {
            break;
        }
    }
    first.truncate(MAX_DABS);
    second.truncate(MAX_DABS);
    let colours = b.colour_dynamics();
    let look = Look::new(&b, k, colours);
    let mut mask = vec![[0.0f32; 5]; W * H];
    first.iter().for_each(|d| look.dab(d, &mut mask));
    if b.opacity_dynamics() {
        mask.iter_mut().for_each(|m| m[0] = m[0].min(m[4]));
    }
    if b.dual.on && !b.smudge {
        let d = crate::dual::Dual::brush(&b);
        let look = Look { tip: crate::tips::tip_pixels(b.dual.tip, &b.dual.tip_file), paper: None, grain: 0.0, noise: 0.0, ..Look::new(&d, k, false) };
        let mut other = vec![[0.0f32; 5]; W * H];
        second.iter().for_each(|d| look.dab(d, &mut other));
        mask.iter_mut().zip(&other).for_each(|(m, o)| {
            let was = m[0];
            m[0] = tex_mode(b.dual.mode, was, o[0], 1.0);
        });
    }
    if b.dy.wet > 0.0 {
        wet(&mut mask, b.dy.wet, (crate::wetedge::rim(b.size)).max(1.5));
    }
    let mut out = Vec::with_capacity(W * H * 4);
    for m in &mask {
        let a = m[0].clamp(0.0, 1.0) * b.opacity.max(0.25);
        let c = if colours && m[0] > 0.0 { [m[1], m[2], m[3]] } else { [1.0; 3] };
        out.extend(c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8));
        out.push((a * 255.0).round() as u8);
    }
    out
}

/// What stamp.wgsl knows of the brush.
struct Look {
    tip: Option<Vec<u8>>,
    paper: Option<Vec<u8>>,
    grain: f32,
    grain_scale: f32,
    grain_mode: u32,
    grain_invert: bool,
    noise: f32,
    /// Colour jitter and whether the seed is a colour, for brushes that vary it.
    colour: Option<([f32; 4], bool)>,
}

impl Look {
    fn new(b: &Brush, k: f32, colours: bool) -> Self {
        Self {
            tip: crate::tips::tip_pixels(b.tip, &b.tip_picture()),
            paper: if b.grain > 0.0 { crate::tips::paper_pixels(b.texture, &b.texture_file) } else { None },
            grain: b.grain,
            // Coarse enough to be seen, not so coarse that it is a blot.
            grain_scale: (b.grain_scale * k.max(0.5)).clamp(0.5, 3.0),
            grain_mode: b.grain_mode,
            grain_invert: b.grain_invert,
            noise: b.dy.noise,
            colour: colours.then_some(([b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter], b.dy.colours())),
        }
    }

    /// Adds one dab: coverage, colour, and the highest coverage allowed.
    fn dab(&self, d: &StampInstance, mask: &mut [[f32; 5]]) {
        let r = d.radius.max(0.5);
        let ry = (r * d.roundness.abs()).max(0.5);
        let flow = d.flow * (d.radius * 1.4).clamp(0.0, 1.0);
        if flow <= 0.0 {
            return;
        }
        let (sa, ca) = d.angle.sin_cos();
        let side = if d.roundness < 0.0 { -1.0 } else { 1.0 };
        let colour = self.colour.map(|(jitter, own)| if own { sensors::unpack_colour(d.seed) } else { sensors::colour(&INK, jitter, d.seed, &sensors::Mods::NONE) });
        let reach = (r + 1.0) * std::f32::consts::SQRT_2;
        let span = |c: f32, n: usize| ((c - reach).floor().max(0.0) as usize, ((c + reach).ceil().max(0.0) as usize).min(n));
        let ((x0, x1), (y0, y1)) = (span(d.pos[0], W), span(d.pos[1], H));
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = (px - d.pos[0], py - d.pos[1]);
                let (lx, ly) = (dx * ca + dy * sa, dy * ca - dx * sa);
                if lx.abs() > r + 1.0 || ly.abs() > ry + 1.0 {
                    continue;
                }
                let uv = [lx / r * side, ly / ry];
                let mut a = self.shape(uv, d.hardness, 1.0 / ry);
                if a <= 0.0 {
                    continue;
                }
                let whole = a;
                a = self.cut(a * flow, a, flow, px, py);
                if self.noise > 0.0 {
                    let full = a.max(flow.min(1.0));
                    let s = if speck(x as u32, y as u32) * full < a { full } else { 0.0 };
                    a += (s - a) * self.noise;
                }
                let m = &mut mask[y * W + x];
                m[0] = m[0] * (1.0 - a) + a;
                m[4] = m[4].max(whole * d.opacity);
                if let Some(c) = colour {
                    let k = if m[0] > 0.0 { (a / m[0]).min(1.0) } else { 1.0 };
                    (0..3).for_each(|i| m[1 + i] += (c[i] - m[1 + i]) * k);
                }
            }
        }
    }

    fn shape(&self, uv: [f32; 2], hardness: f32, aa: f32) -> f32 {
        if let Some(t) = &self.tip {
            let n = TIP_SIZE as f32;
            let at = uv.map(|v| (v * 0.5 + 0.5) * n);
            if at.iter().any(|v| *v < 0.0 || *v >= n) {
                return 0.0;
            }
            let a = t[at[1] as usize * TIP_SIZE as usize + at[0] as usize] as f32 / 255.0;
            return if hardness > 1.5 { smoothstep(3.0 - hardness, 3.2 - hardness, a) } else { a };
        }
        let d = uv[0].hypot(uv[1]);
        let a = 1.0 - smoothstep(hardness.min(1.0 - aa), 1.0, d);
        if hardness < 0.5 { a * a * (3.0 - 2.0 * a) } else { a }
    }

    /// The paper's part in it.
    fn cut(&self, both: f32, a: f32, flow: f32, x: f32, y: f32) -> f32 {
        if self.grain <= 0.0 {
            return both;
        }
        let mut g = match &self.paper {
            Some(p) => {
                let n = PAPER_SIZE as usize;
                let at = |v: f32| (v / (48.0 * self.grain_scale.max(0.25)) * n as f32) as usize % n;
                p[at(y) * n + at(x)] as f32 / 255.0
            }
            None => {
                let s = |v: f32| v / self.grain_scale;
                let n = value(s(x), s(y)) * 0.65 + value(s(x) * 2.13 + 17.0, s(y) * 2.13 + 17.0) * 0.35;
                smoothstep(0.25, 0.75, n)
            }
        };
        if self.grain_invert {
            g = 1.0 - g;
        }
        match self.grain_mode {
            0 => a * (1.0 + (g - 1.0) * self.grain) * flow,
            m => tex_mode(m, both.clamp(0.0, 1.0), g, self.grain),
        }
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Noise fixed to the pixels, as in the shader.
fn speck(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(1597334677) ^ y.wrapping_mul(3812015801);
    h = (h ^ (h >> 15)).wrapping_mul(2246822519);
    h = (h ^ (h >> 13)).wrapping_mul(3266489917);
    ((h ^ (h >> 16)) >> 8) as f32 / 16777216.0
}

fn value(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let u = [x - ix, y - iy].map(|f| f * f * (3.0 - 2.0 * f));
    let at = |dx: u32, dy: u32| speck(ix as u32 + dx, iy as u32 + dy);
    let row = |dy: u32| at(0, dy) + (at(1, dy) - at(0, dy)) * u[0];
    row(0) + (row(1) - row(0)) * u[1]
}

/// Wet edges, as in wetedge.wgsl with fewer places to look at.
fn wet(mask: &mut [[f32; 5]], amount: f32, rim: f32) {
    let raw: Vec<f32> = mask.iter().map(|m| m[0]).collect();
    let at = |x: f32, y: f32| raw[(y.round().clamp(0.0, H as f32 - 1.0) as usize) * W + x.round().clamp(0.0, W as f32 - 1.0) as usize];
    let ring: [[f32; 2]; 12] = std::array::from_fn(|i| {
        let a = i as f32 / 12.0 * std::f32::consts::TAU;
        [a.cos() * rim, a.sin() * rim]
    });
    for (i, m) in mask.iter_mut().enumerate().filter(|(_, m)| m[0] > 0.0) {
        let (x, y) = ((i % W) as f32, (i / W) as f32);
        let around = ring.map(|o| at(x + o[0], y + o[1]));
        let top = around.iter().fold(m[0], |a, b| a.max(*b));
        let edge = 1.0 - smoothstep(0.55, 0.98, around.iter().sum::<f32>() / (12.0 * top));
        let mid = 1.0 - 0.65 * amount;
        m[0] *= mid + (1.0 - mid) * edge;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::{eraser_presets, presets};

    #[test]
    fn every_preset_has_a_stroke_that_fits_its_picture() {
        for b in presets().iter().chain(&eraser_presets()) {
            let p = stroke(b);
            assert_eq!(p.len(), W * H * 4);
            let ink = p.chunks_exact(4).filter(|c| c[3] > 24).count();
            assert!(ink > 60 && ink < W * H * 9 / 10, "{}: {ink}", b.name);
        }
        // Different brushes look different.
        let all = presets();
        let differs = |a: &Brush, b: &Brush| stroke(a).iter().zip(&stroke(b)).filter(|(a, b)| a.abs_diff(**b) > 30).count();
        assert!(differs(&all[1], &all[8]) > 300 && differs(&all[3], &all[9]) > 300);
    }

    #[test]
    fn odd_brushes_draw_something_and_never_break() {
        for size in [1.0, 2000.0] {
            for spacing in [0.01, 2.0] {
                for roundness in [0.05, 1.0] {
                    let b = Brush { size, spacing, roundness, scatter: 10.0, tip: 77, texture: 77, grain: 1.0, tip_file: "../x".into(), ..Brush::base("Odd") };
                    stroke(&b);
                }
            }
        }
    }
}
