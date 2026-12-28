//! Adjustment layers: a colour change applied to everything below, kept as settings
//! instead of pixels, so it can be changed or switched off later. The layer holds a
//! 256 entry table (1 KB on the GPU) and, when painted on, a mask.

use crate::depth::Depth;
use crate::fx::{Fx, VALUES};
use crate::fxlayer::{FIRST, LAYERS};
use crate::gpu::{Gpu, Tex};
use crate::raster;
use crate::rich::Rich;

/// One adjustment and its settings, in the units its dialog shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Adjust {
    /// Input black, input white, midtones (gamma), output black, output white.
    Levels([f32; 5]),
    /// Control points of the master, red, green and blue curves (0..1 both ways).
    Curves(Box<[Vec<[f32; 2]>; 4]>),
    /// Hue in degrees, saturation and lightness in percent.
    HueSat([f32; 3]),
    /// Brightness and contrast in percent.
    BrightContrast([f32; 2]),
    Invert,
    Posterize(f32),
    /// Preset from the gradient map list, reversed, and the colours it stood for when
    /// set (the first preset follows the foreground and background colours of that time).
    GradientMap { preset: u8, reverse: bool, stops: Vec<(f32, [f32; 3])> },
    BlackWhite,
    /// Cyan to red, magenta to green, yellow to blue in percent, for shadows, midtones and
    /// highlights in turn; `keep` puts the brightness back afterwards.
    ColourBalance { v: [f32; 9], keep: bool },
    /// Light through a coloured glass, density in percent.
    PhotoFilter { color: [f32; 3], density: f32, keep: bool },
    /// White from this brightness (1..255) on, black below.
    Threshold(f32),
    /// Kinds that need more than a table (rich.rs).
    Rich(Box<Rich>),
    /// A filter of what is below (fxlayer.rs).
    Fx(Fx),
}

/// How the shader uses the table (`CompUniform::pad[0]`).
pub const SHADE_CHANNELS: i32 = 0;
pub const SHADE_LUMA: i32 = 1;
pub const SHADE_HSL: i32 = 2;
/// Per channel, then back to the brightness before.
pub const SHADE_KEEP: i32 = 3;

/// The kinds offered, in menu order.
pub const KINDS: [&str; 19] = [
    "Levels",
    "Curves",
    "Hue / Saturation",
    "Brightness / Contrast",
    "Invert",
    "Posterize",
    "Gradient map",
    "Black and white",
    "Colour balance",
    "Photo filter",
    "Threshold",
    "Exposure",
    "Vibrance",
    "Channel mixer",
    "Selective colour",
    "Colour lookup",
    "Gaussian blur",
    "Unsharp mask",
    "High pass",
];

fn identity() -> [f32; 256] {
    std::array::from_fn(|i| i as f32 / 255.0)
}

fn channel_lut(f: impl Fn(f32) -> f32) -> Vec<f32> {
    let mut out = vec![1.0; 256 * 4];
    for i in 0..256 {
        let v = f(i as f32 / 255.0).clamp(0.0, 1.0);
        out[i * 4..i * 4 + 3].fill(v);
    }
    out
}

impl Adjust {
    /// The neutral settings of menu entry `k` (see `KINDS`).
    pub fn new(k: usize, fg: [f32; 3], bg: [f32; 3]) -> Self {
        let line = vec![[0.0, 0.0], [1.0, 1.0]];
        match k {
            0 => Adjust::Levels([0.0, 255.0, 1.0, 0.0, 255.0]),
            1 => Adjust::Curves(Box::new([line.clone(), line.clone(), line.clone(), line])),
            2 => Adjust::HueSat([0.0; 3]),
            3 => Adjust::BrightContrast([0.0; 2]),
            4 => Adjust::Invert,
            5 => Adjust::Posterize(6.0),
            6 => Adjust::GradientMap { preset: 0, reverse: false, stops: vec![(0.0, fg), (1.0, bg)] },
            7 => Adjust::BlackWhite,
            8 => Adjust::ColourBalance { v: [0.0; 9], keep: true },
            9 => Adjust::PhotoFilter { color: crate::tint::filter_color(0), density: 25.0, keep: true },
            10 => Adjust::Threshold(128.0),
            k if k >= FIRST => {
                let kind = LAYERS[(k - FIRST).min(LAYERS.len() - 1)];
                Adjust::Fx(Fx::new(kind, kind.start()))
            }
            k => Adjust::Rich(Box::new(Rich::new(k))),
        }
    }

    pub fn kind(&self) -> usize {
        match self {
            Adjust::Levels(_) => 0,
            Adjust::Curves(_) => 1,
            Adjust::HueSat(_) => 2,
            Adjust::BrightContrast(_) => 3,
            Adjust::Invert => 4,
            Adjust::Posterize(_) => 5,
            Adjust::GradientMap { .. } => 6,
            Adjust::BlackWhite => 7,
            Adjust::ColourBalance { .. } => 8,
            Adjust::PhotoFilter { .. } => 9,
            Adjust::Threshold(_) => 10,
            Adjust::Rich(r) => r.kind(),
            Adjust::Fx(f) => FIRST + LAYERS.iter().position(|k| *k == f.kind).unwrap_or(0),
        }
    }

    pub fn name(&self) -> &'static str {
        KINDS[self.kind()]
    }

    /// The filter, when it is one.
    pub fn fx(&self) -> Option<&Fx> {
        if let Adjust::Fx(f) = self { Some(f) } else { None }
    }

    /// Has settings to change in a dialog.
    pub fn editable(&self) -> bool {
        !matches!(self, Adjust::Invert)
    }

    pub fn shade(&self) -> i32 {
        match self {
            Adjust::HueSat(_) => SHADE_HSL,
            Adjust::GradientMap { .. } | Adjust::BlackWhite | Adjust::Threshold(_) => SHADE_LUMA,
            Adjust::Rich(r) => r.shade(),
            Adjust::ColourBalance { keep: true, .. } | Adjust::PhotoFilter { keep: true, .. } => SHADE_KEEP,
            _ => SHADE_CHANNELS,
        }
    }

    /// Hue (turns), saturation and lightness (-1..1) for the HSL shader path.
    pub fn hsl(&self) -> [f32; 3] {
        match self {
            Adjust::HueSat([h, s, l]) => [h / 360.0, s / 100.0, l / 100.0],
            _ => [0.0; 3],
        }
    }

    /// 256 RGBA texels: per channel output (channel path) or colour by brightness (luma
    /// path). The same formulas as the destructive filters in filter.wgsl.
    pub fn table(&self, depth: Depth) -> Vec<f32> {
        let fine = depth != Depth::U8;
        match self {
            Adjust::Levels(v) => raster::pack_lut(&raster::levels_table(*v), [&identity(); 3], fine),
            Adjust::Curves(pts) => {
                let [m, r, g, b] = [0, 1, 2, 3].map(|k| raster::curve_table(&pts[k]));
                raster::pack_lut(&m, [&r, &g, &b], fine)
            }
            Adjust::BrightContrast([b, c]) => channel_lut(|v| (v - 0.5) * (1.0 + c / 100.0) + 0.5 + b / 100.0),
            Adjust::Invert => channel_lut(|v| 1.0 - v),
            Adjust::Posterize(n) => {
                let n = n.round().max(2.0) - 1.0;
                channel_lut(|v| (v * n + 0.5).floor() / n)
            }
            Adjust::GradientMap { reverse, stops, .. } => raster::gradient_table(stops, *reverse),
            Adjust::BlackWhite | Adjust::HueSat(_) | Adjust::Rich(_) | Adjust::Fx(_) => channel_lut(|v| v),
            Adjust::Threshold(t) => channel_lut(|v| ((v * 255.0).round() >= t.round().max(1.0)) as u8 as f32),
            Adjust::ColourBalance { v, .. } => crate::tint::balance_table(v),
            Adjust::PhotoFilter { color, density, .. } => crate::tint::filter_table(*color, *density),
        }
    }

    /// The table has steps: finer documents must not blend between its entries.
    pub fn steps(&self) -> bool {
        matches!(self, Adjust::Posterize(_) | Adjust::Threshold(_))
    }

    /// What the shaders read, the table or the settings: width, height, format and texels.
    pub fn data(&self, depth: Depth) -> (u32, u32, wgpu::TextureFormat, Vec<u8>) {
        match self {
            Adjust::Rich(r) => r.data(),
            _ => (256, 1, depth.format(), depth.pack(&self.table(depth))),
        }
    }

    /// Puts `data` on the GPU. `old` is used again when it has the right size.
    pub fn upload(&self, gpu: &Gpu, depth: Depth, old: Option<Tex>) -> Tex {
        let (w, h, format, px) = self.data(depth);
        let t = old.filter(|t| (t.w, t.h, t.format) == (w, h, format));
        let t = t.unwrap_or_else(|| Tex::new(&gpu.device, "adjustment", w, h, format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST));
        gpu.write_exact(&t.texture, w, h, &px);
        t
    }

    /// The same change in a kind that versions before 0.4 know, or one that comes close;
    /// None when they know this one. Files hold both.
    pub fn older(&self) -> Option<Adjust> {
        match self {
            Adjust::Rich(r) => Some(r.older()),
            Adjust::Threshold(t) => {
                let t = t.round().clamp(1.0, 255.0) / 255.0;
                Some(Adjust::GradientMap { preset: 0, reverse: false, stops: vec![(0.0, [0.0; 3]), (t - 0.6 / 255.0, [0.0; 3]), (t - 0.4 / 255.0, [1.0; 3]), (1.0, [1.0; 3])] })
            }
            // They have no filters: a layer that does nothing.
            Adjust::Fx(_) => Some(Adjust::BrightContrast([0.0; 2])),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn table_8(&self) -> Vec<u8> {
        Depth::U8.pack(&self.table(Depth::U8))
    }

    pub fn encode(&self) -> Vec<u8> {
        if let Adjust::Rich(r) = self {
            return r.encode();
        }
        let mut out = vec![self.kind() as u8];
        let f = |out: &mut Vec<u8>, v: f32| out.extend_from_slice(&v.to_le_bytes());
        match self {
            Adjust::Levels(v) => v.iter().for_each(|&x| f(&mut out, x)),
            Adjust::Curves(c) => {
                for pts in c.iter() {
                    out.push(pts.len().min(64) as u8);
                    for p in pts.iter().take(64) {
                        f(&mut out, p[0]);
                        f(&mut out, p[1]);
                    }
                }
            }
            Adjust::HueSat(v) => v.iter().for_each(|&x| f(&mut out, x)),
            Adjust::BrightContrast(v) => v.iter().for_each(|&x| f(&mut out, x)),
            Adjust::Posterize(n) | Adjust::Threshold(n) => f(&mut out, *n),
            Adjust::GradientMap { preset, reverse, stops } => {
                out.extend_from_slice(&[*preset, *reverse as u8, stops.len().min(64) as u8]);
                for (t, c) in stops.iter().take(64) {
                    f(&mut out, *t);
                    c.iter().for_each(|&x| f(&mut out, x));
                }
            }
            Adjust::Invert | Adjust::BlackWhite | Adjust::Rich(_) => {}
            Adjust::Fx(x) => x.v.iter().for_each(|&x| f(&mut out, x)),
            Adjust::ColourBalance { v, keep } => {
                out.push(*keep as u8);
                v.iter().for_each(|&x| f(&mut out, x));
            }
            Adjust::PhotoFilter { color, density, keep } => {
                out.push(*keep as u8);
                color.iter().chain([density]).for_each(|&x| f(&mut out, x));
            }
        }
        out
    }

    /// Reads what `encode` wrote; None for damaged or unknown data.
    pub fn decode(b: &[u8]) -> Option<Self> {
        let mut r = Reader { b, pos: 1 };
        let a = match *b.first()? {
            0 => Adjust::Levels([r.f()?, r.f()?, r.f()?, r.f()?, r.f()?]),
            1 => {
                let mut c: [Vec<[f32; 2]>; 4] = Default::default();
                for pts in c.iter_mut() {
                    let n = r.u8()? as usize;
                    for _ in 0..n {
                        pts.push([r.f()?.clamp(0.0, 1.0), r.f()?.clamp(0.0, 1.0)]);
                    }
                }
                Adjust::Curves(Box::new(c))
            }
            2 => Adjust::HueSat([r.f()?.clamp(-180.0, 180.0), r.f()?.clamp(-100.0, 100.0), r.f()?.clamp(-100.0, 100.0)]),
            3 => Adjust::BrightContrast([r.f()?.clamp(-100.0, 100.0), r.f()?.clamp(-100.0, 100.0)]),
            4 => Adjust::Invert,
            5 => Adjust::Posterize(r.f()?.clamp(2.0, 255.0)),
            6 => {
                let (preset, reverse, n) = (r.u8()?, r.u8()? != 0, r.u8()? as usize);
                let mut stops = Vec::with_capacity(n);
                for _ in 0..n {
                    stops.push((r.f()?.clamp(0.0, 1.0), [r.f()?.clamp(0.0, 1.0), r.f()?.clamp(0.0, 1.0), r.f()?.clamp(0.0, 1.0)]));
                }
                Adjust::GradientMap { preset, reverse, stops }
            }
            7 => Adjust::BlackWhite,
            8 => {
                let keep = r.u8()? != 0;
                let mut v = [0.0; 9];
                for x in &mut v {
                    *x = r.f()?.clamp(-100.0, 100.0);
                }
                Adjust::ColourBalance { v, keep }
            }
            9 => {
                let keep = r.u8()? != 0;
                let color = [r.f()?.clamp(0.0, 1.0), r.f()?.clamp(0.0, 1.0), r.f()?.clamp(0.0, 1.0)];
                Adjust::PhotoFilter { color, density: r.f()?.clamp(0.0, 100.0), keep }
            }
            10 => Adjust::Threshold(r.f()?.clamp(1.0, 255.0)),
            code if (FIRST..FIRST + LAYERS.len()).contains(&(code as usize)) => {
                let mut v = [0.0; VALUES];
                for x in &mut v {
                    *x = r.f()?;
                }
                Adjust::Fx(Fx::new(LAYERS[code as usize - FIRST], v))
            }
            code => Adjust::Rich(Box::new(Rich::decode(code, &mut r)?)),
        };
        if let Adjust::Levels(v) = &a {
            if v.iter().any(|x| !x.is_finite()) {
                return None;
            }
        }
        Some(a)
    }
}

pub(crate) struct Reader<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    pub fn take(&mut self, n: usize) -> Option<&[u8]> {
        let s = self.b.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(s)
    }

    pub fn u8(&mut self) -> Option<u8> {
        let v = *self.b.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }

    pub fn f(&mut self) -> Option<f32> {
        let s = self.b.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        let v = f32::from_le_bytes(s.try_into().ok()?);
        v.is_finite().then_some(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_survives_saving() {
        for k in 0..KINDS.len() {
            let mut a = Adjust::new(k, [0.1, 0.2, 0.3], [0.9, 0.8, 0.7]);
            match &mut a {
                Adjust::Levels(v) => v[2] = 1.7,
                Adjust::Curves(c) => c[2].insert(1, [0.25, 0.6]),
                Adjust::HueSat(v) => *v = [-40.0, 25.0, 10.0],
                Adjust::Posterize(n) => *n = 4.0,
                Adjust::Threshold(n) => *n = 77.0,
                Adjust::ColourBalance { v, keep } => (v[4], *keep) = (-35.0, false),
                Adjust::PhotoFilter { density, .. } => *density = 60.0,
                Adjust::Fx(f) => f.v[0] = 21.5,
                _ => {}
            }
            assert_eq!(Adjust::decode(&a.encode()).as_ref(), Some(&a), "{}", a.name());
            assert_eq!(a.kind(), k);
            assert_eq!(a.table_8().len(), 1024);
        }
        assert_eq!(Adjust::decode(&[99]), None);
        assert_eq!(Adjust::decode(&[0, 1, 2]), None);
    }

    #[test]
    fn neutral_settings_change_nothing() {
        for k in [0, 1, 3, 8] {
            let t = Adjust::new(k, [0.0; 3], [1.0; 3]).table_8();
            for i in 0..256 {
                assert_eq!(&t[i * 4..i * 4 + 3], &[i as u8; 3], "{} at {i}", KINDS[k]);
            }
        }
        // White exactly from the level on.
        let t = Adjust::Threshold(100.0).table_8();
        assert_eq!((t[99 * 4], t[100 * 4]), (0, 255));
        let inv = Adjust::Invert.table_8();
        assert_eq!((inv[0], inv[255 * 4]), (255, 0));
    }
}
