//! Adjustments that need more than a table per channel: exposure, vibrance, channel mixer,
//! selective colour, black and white by colour, hue / saturation by colour range and colour
//! lookup from a .cube file. Their settings go to the GPU as a small float texture in the
//! place of the table; shaders/adjust.wgsl has the formulas. Its pipelines are made the
//! first time one of them is used.

use std::io::BufRead;
use std::sync::Arc;

use crate::adjust::{Adjust, Reader};

/// Black and white with these shares of red, yellow, green, cyan, blue and magenta (percent)
/// is the plain brightness, 0.3, 0.59 and 0.11.
pub const LUMA_MIX: [f32; 6] = [30.0, 89.0, 59.0, 70.0, 11.0, 41.0];

/// Reds to magentas: where a hue range starts, is full, ends being full and ends (degrees).
pub const HUES: [[f32; 4]; 6] =
    [[315.0, 345.0, 15.0, 45.0], [15.0, 45.0, 75.0, 105.0], [75.0, 105.0, 135.0, 165.0], [135.0, 165.0, 195.0, 225.0], [195.0, 225.0, 255.0, 285.0], [255.0, 285.0, 315.0, 345.0]];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HueRange {
    pub at: [f32; 4],
    /// Hue, saturation and lightness as in `Adjust::HueSat`.
    pub v: [f32; 3],
}

#[derive(Clone, Debug, PartialEq)]
pub enum Rich {
    /// Stops, offset and gamma, worked out in linear light.
    Exposure([f32; 3]),
    /// Vibrance (weak colours first, skin least) and saturation in percent.
    Vibrance([f32; 2]),
    /// For red, green and blue out: shares of red, green and blue and a constant, in
    /// percent. `mono`: grey, all from the first row.
    Mixer { rows: [[f32; 4]; 3], mono: bool },
    /// Cyan, magenta, yellow and black in percent for reds, yellows, greens, cyans, blues,
    /// magentas, whites, neutrals and blacks.
    Selective { v: [[f32; 4]; 9], absolute: bool },
    /// Shares as in `LUMA_MIX`, and the colour the grey is tinted with.
    BlackWhite { mix: [f32; 6], tint: Option<[f32; 3]> },
    /// `all` as in `Adjust::HueSat`, the same for six hue ranges, or everything in one hue
    /// (`tint`: hue 0..360, saturation 0..100, lightness).
    Hue { all: [f32; 3], colorize: bool, tint: [f32; 3], ranges: [HueRange; 6] },
    Lookup(Option<Arc<Cube>>),
}

/// The first number `Rich` uses for `Adjust::shade`, in the order of the variants.
pub const SHADE: i32 = 4;

/// A colour table from a .cube file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cube {
    pub name: String,
    /// Entries along each side.
    n: u32,
    /// One table per channel instead of a cube.
    flat: bool,
    /// Lowest and highest input, as bits so that comparing is quick.
    lo: [u32; 3],
    hi: [u32; 3],
    /// Red, green, blue as half floats, red changing fastest.
    data: Vec<u16>,
}

/// Bigger cubes are worked down to this.
const MOST: usize = 65;
const MOST_READ: usize = 129;
const MOST_FLAT: usize = 4096;

impl Cube {
    pub fn size(&self) -> (u32, bool) {
        (self.n, self.flat)
    }

    /// Reads the text of a .cube file, line by line.
    pub fn read(name: &str, r: impl BufRead) -> Result<Self, String> {
        let (mut n, mut flat) = (0usize, false);
        let (mut lo, mut hi) = ([0.0f32; 3], [1.0f32; 3]);
        let mut v: Vec<f32> = Vec::new();
        for line in r.lines() {
            let line = line.map_err(|_| "this is not a .cube text file")?;
            let line = line.split('#').next().unwrap_or("").trim();
            let mut words = line.split_whitespace();
            let Some(first) = words.next() else { continue };
            let mut num = || words.next().and_then(|w| w.parse::<f32>().ok()).filter(|v| v.is_finite());
            match first {
                "TITLE" => {}
                "LUT_3D_SIZE" | "LUT_1D_SIZE" => {
                    if n != 0 {
                        return Err("the file holds more than one table".into());
                    }
                    flat = first == "LUT_1D_SIZE";
                    n = num().unwrap_or(0.0) as usize;
                    if n < 2 || n > if flat { 65536 } else { MOST_READ } {
                        return Err(format!("a table of {n} entries a side is not supported"));
                    }
                    v.reserve(if flat { n * 3 } else { n * n * n * 3 });
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    let d = [num(), num(), num()].map(|v| v.unwrap_or(0.0));
                    if first == "DOMAIN_MIN" { lo = d } else { hi = d }
                }
                "LUT_3D_INPUT_RANGE" | "LUT_1D_INPUT_RANGE" => {
                    let (Some(a), Some(b)) = (num(), num()) else { return Err("the input range is damaged".into()) };
                    (lo, hi) = ([a; 3], [b; 3]);
                }
                _ => {
                    let Ok(a) = first.parse::<f32>() else {
                        // Words other programs add; a file with none of ours fails below.
                        continue;
                    };
                    let (Some(b), Some(c)) = (num(), num()) else { return Err("a line of the table is damaged".into()) };
                    if n == 0 || !a.is_finite() || v.len() >= if flat { n * 3 } else { n * n * n * 3 } {
                        return Err("the table does not have the size the file says".into());
                    }
                    v.extend([a, b, c].map(|x| x.clamp(-64.0, 64.0)));
                }
            }
        }
        if n == 0 || v.len() != if flat { n * 3 } else { n * n * n * 3 } {
            return Err("the table does not have the size the file says".into());
        }
        if (0..3).any(|k| hi[k] <= lo[k]) {
            return Err("the input range is damaged".into());
        }
        if flat && n > MOST_FLAT {
            v = resample(&v, [n, 1, 1], [MOST_FLAT, 1, 1]);
            n = MOST_FLAT;
        } else if !flat && n > MOST {
            v = resample(&v, [n; 3], [MOST; 3]);
            n = MOST;
        }
        Ok(Cube { name: name.chars().take(200).collect(), n: n as u32, flat, lo: lo.map(f32::to_bits), hi: hi.map(f32::to_bits), data: v.iter().map(|&x| to_half(x)).collect() })
    }

    /// The table as the text of a .cube file (for Photoshop files).
    pub fn text(&self) -> String {
        use std::fmt::Write;
        let mut s = format!("LUT_{}_SIZE {}\n", if self.flat { "1D" } else { "3D" }, self.n);
        for (k, v) in [("DOMAIN_MIN", self.lo), ("DOMAIN_MAX", self.hi)] {
            let v = v.map(f32::from_bits);
            let _ = writeln!(s, "{k} {} {} {}", v[0], v[1], v[2]);
        }
        for c in self.data.chunks_exact(3) {
            let c = [c[0], c[1], c[2]].map(half);
            let _ = writeln!(s, "{:.6} {:.6} {:.6}", c[0], c[1], c[2]);
        }
        s
    }

    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.name.len() as u16).to_le_bytes());
        out.extend_from_slice(self.name.as_bytes());
        out.push(self.flat as u8);
        out.extend_from_slice(&self.n.to_le_bytes());
        self.lo.iter().chain(&self.hi).for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        self.data.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
    }

    fn decode(r: &mut Reader) -> Option<Self> {
        let len = u16::from_le_bytes([r.u8()?, r.u8()?]) as usize;
        let name = String::from_utf8_lossy(r.take(len)?).into_owned();
        let flat = r.u8()? != 0;
        let n = u32::from_le_bytes(r.take(4)?.try_into().ok()?);
        if n < 2 || n as usize > if flat { MOST_FLAT } else { MOST } {
            return None;
        }
        let (lo, hi) = ([r.f()?, r.f()?, r.f()?], [r.f()?, r.f()?, r.f()?]);
        if (0..3).any(|k| hi[k] <= lo[k]) {
            return None;
        }
        let count = if flat { n as usize } else { (n as usize).pow(3) } * 3;
        let data: Vec<u16> = r.take(count * 2)?.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        // No infinities and nothing that is not a number.
        (data.iter().all(|v| v & 0x7c00 != 0x7c00)).then_some(Cube { name, n, flat, lo: lo.map(f32::to_bits), hi: hi.map(f32::to_bits), data })
    }
}

/// The nearest half float.
fn to_half(v: f32) -> u16 {
    let sign = if v < 0.0 { 0x8000 } else { 0 };
    let a = v.abs().min(65504.0);
    if a < 2f32.powi(-14) {
        return sign | (a * 2f32.powi(24)).round() as u16;
    }
    // Rounded in the bits: a full mantissa carries into the exponent by itself.
    let bits = a.to_bits() + 0x1000;
    sign | ((bits >> 13) - ((127 - 15) << 10)) as u16
}

/// A half float as a number.
fn half(v: u16) -> f32 {
    let sign = if v & 0x8000 != 0 { -1.0 } else { 1.0 };
    let (e, m) = ((v >> 10 & 31) as i32, (v & 1023) as f32);
    sign * if e == 0 { m * 2f32.powi(-24) } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) }
}

/// A table of another size, straight between the entries.
fn resample(v: &[f32], from: [usize; 3], to: [usize; 3]) -> Vec<f32> {
    let mut out = Vec::with_capacity(to[0] * to[1] * to[2] * 3);
    let at = |k: usize, i: usize| {
        let x = if to[k] > 1 { i as f32 * (from[k] - 1) as f32 / (to[k] - 1) as f32 } else { 0.0 };
        let a = (x as usize).min(from[k].saturating_sub(2));
        (a, x - a as f32)
    };
    for b in 0..to[2] {
        for g in 0..to[1] {
            for r in 0..to[0] {
                let p = [at(0, r), at(1, g), at(2, b)];
                let mut sum = [0.0f32; 3];
                for corner in 0..8 {
                    let (mut w, mut i, mut step) = (1.0, 0, 1);
                    for (k, &(a, f)) in p.iter().enumerate() {
                        let up = corner >> k & 1;
                        w *= if up == 1 { f } else { 1.0 - f };
                        i += (a + up).min(from[k] - 1) * step;
                        step *= from[k];
                    }
                    if w > 0.0 {
                        (0..3).for_each(|c| sum[c] += v[i * 3 + c] * w);
                    }
                }
                out.extend(sum);
            }
        }
    }
    out
}

impl Rich {
    /// The neutral settings of menu entry `k` (`adjust::KINDS`).
    pub fn new(k: usize) -> Self {
        match k {
            11 => Rich::Exposure([0.0, 0.0, 1.0]),
            12 => Rich::Vibrance([0.0; 2]),
            13 => Rich::Mixer { rows: [[100.0, 0.0, 0.0, 0.0], [0.0, 100.0, 0.0, 0.0], [0.0, 0.0, 100.0, 0.0]], mono: false },
            14 => Rich::Selective { v: [[0.0; 4]; 9], absolute: false },
            _ => Rich::Lookup(None),
        }
    }

    /// Hue / saturation with nothing moved.
    pub fn hue(all: [f32; 3]) -> Self {
        Rich::Hue { all, colorize: false, tint: [0.0, 25.0, 0.0], ranges: HUES.map(|at| HueRange { at, v: [0.0; 3] }) }
    }

    pub fn kind(&self) -> usize {
        match self {
            Rich::Exposure(_) => 11,
            Rich::Vibrance(_) => 12,
            Rich::Mixer { .. } => 13,
            Rich::Selective { .. } => 14,
            Rich::Lookup(_) => 15,
            Rich::Hue { .. } => 2,
            Rich::BlackWhite { .. } => 7,
        }
    }

    pub fn shade(&self) -> i32 {
        SHADE
            + match self {
                Rich::Exposure(_) => 0,
                Rich::Vibrance(_) => 1,
                Rich::Mixer { .. } => 2,
                Rich::Selective { .. } => 3,
                Rich::BlackWhite { .. } => 4,
                Rich::Hue { .. } => 5,
                Rich::Lookup(_) => 6,
            }
    }

    /// The simple kind with the same effect, when there is one.
    pub fn simple(self) -> Adjust {
        match &self {
            Rich::BlackWhite { mix, tint: None } if *mix == LUMA_MIX => Adjust::BlackWhite,
            Rich::Hue { all, colorize: false, ranges, .. } if ranges.iter().zip(HUES).all(|(r, at)| r.v == [0.0; 3] && r.at == at) => Adjust::HueSat(*all),
            _ => Adjust::Rich(Box::new(self)),
        }
    }

    /// What versions before 0.4 show instead: something they know that comes close.
    pub fn older(&self) -> Adjust {
        match self {
            Rich::Exposure([e, o, g]) => {
                let f = |x: f32| {
                    let l = if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
                    let l = (l * 2f32.powf(*e) + o).max(0.0).powf(1.0 / g);
                    (if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }).clamp(0.0, 1.0)
                };
                let line = vec![[0.0, 0.0], [1.0, 1.0]];
                let master = (0..=16).map(|i| i as f32 / 16.0).map(|x| [x, f(x)]).collect();
                Adjust::Curves(Box::new([master, line.clone(), line.clone(), line]))
            }
            Rich::Vibrance([v, s]) => Adjust::HueSat([0.0, (s + v / 2.0).clamp(-100.0, 100.0), 0.0]),
            Rich::BlackWhite { .. } | Rich::Mixer { mono: true, .. } => Adjust::BlackWhite,
            Rich::Hue { colorize: true, tint: [h, s, l], .. } => {
                let mid = hsl(h / 360.0, s / 100.0, 0.5);
                let shade = |c: [f32; 3]| c.map(|v| if *l > 0.0 { v + (1.0 - v) * l / 100.0 } else { v * (1.0 + l / 100.0) });
                Adjust::GradientMap { preset: 0, reverse: false, stops: vec![(0.0, shade([0.0; 3])), (0.5, shade(mid)), (1.0, shade([1.0; 3]))] }
            }
            Rich::Hue { all, .. } => Adjust::HueSat(*all),
            _ => Adjust::new(0, [0.0; 3], [1.0; 3]),
        }
    }

    /// The settings as the shader reads them: width, height, format and texels.
    pub fn data(&self) -> (u32, u32, wgpu::TextureFormat, Vec<u8>) {
        let mut t: Vec<[f32; 4]> = Vec::with_capacity(13);
        match self {
            Rich::Exposure([e, o, g]) => t.push([2f32.powf(*e), *o, 1.0 / g.max(0.01), 0.0]),
            Rich::Vibrance([v, s]) => t.push([v / 100.0, s / 100.0, 0.0, 0.0]),
            Rich::Mixer { rows, mono } => t.extend((0..3).map(|k| rows[if *mono { 0 } else { k }].map(|v| v / 100.0))),
            Rich::Selective { v, absolute } => {
                t.extend(v.iter().map(|r| r.map(|v| v / 100.0)));
                t.push([*absolute as u8 as f32, 0.0, 0.0, 0.0]);
            }
            Rich::BlackWhite { mix, tint } => {
                let m = mix.map(|v| v / 100.0);
                t.push([m[0], m[1], m[2], m[3]]);
                t.push([m[4], m[5], tint.is_some() as u8 as f32, 0.0]);
                let c = tint.unwrap_or([0.0; 3]);
                t.push([c[0], c[1], c[2], 0.0]);
            }
            Rich::Hue { all, colorize, tint, ranges } => {
                let v = if *colorize { tint } else { all };
                t.push([v[0] / 360.0, v[1] / 100.0, v[2] / 100.0, *colorize as u8 as f32]);
                for r in ranges {
                    t.push(r.at);
                    t.push([r.v[0] / 360.0, r.v[1] / 100.0, r.v[2] / 100.0, 0.0]);
                }
            }
            Rich::Lookup(None) => t.push([0.0; 4]),
            Rich::Lookup(Some(c)) => {
                let n = c.n as usize;
                let (w, h) = if c.flat { (n.max(3), 2) } else { (n * n, n + 1) };
                let mut px = vec![0u16; w * h * 4];
                let head = [[n as f32, c.flat as u8 as f32, 0.0], c.lo.map(f32::from_bits), c.hi.map(f32::from_bits)];
                for (k, v) in head.into_iter().enumerate() {
                    (0..3).for_each(|i| px[k * 4 + i] = to_half(v[i]));
                }
                for (i, v) in c.data.chunks_exact(3).enumerate() {
                    let (x, y) = if c.flat { (i, 1) } else { (i / (n * n) * n + i % n, 1 + i / n % n) };
                    px[(y * w + x) * 4..][..3].copy_from_slice(v);
                }
                return (w as u32, h as u32, wgpu::TextureFormat::Rgba16Float, bytemuck::cast_slice(&px).to_vec());
            }
        }
        (t.len() as u32, 1, wgpu::TextureFormat::Rgba32Float, bytemuck::cast_slice(&t).to_vec())
    }

    pub fn encode(&self) -> Vec<u8> {
        let code = match self {
            Rich::Hue { .. } => 20,
            Rich::BlackWhite { .. } => 21,
            r => r.kind() as u8,
        };
        let mut out = vec![code];
        let f = |out: &mut Vec<u8>, v: &[f32]| v.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        match self {
            Rich::Exposure(v) => f(&mut out, v),
            Rich::Vibrance(v) => f(&mut out, v),
            Rich::Mixer { rows, mono } => {
                out.push(*mono as u8);
                f(&mut out, rows.as_flattened());
            }
            Rich::Selective { v, absolute } => {
                out.push(*absolute as u8);
                f(&mut out, v.as_flattened());
            }
            Rich::BlackWhite { mix, tint } => {
                out.push(tint.is_some() as u8);
                f(&mut out, mix);
                f(&mut out, &tint.unwrap_or([0.0; 3]));
            }
            Rich::Hue { all, colorize, tint, ranges } => {
                out.push(*colorize as u8);
                f(&mut out, all);
                f(&mut out, tint);
                for r in ranges {
                    f(&mut out, &r.at);
                    f(&mut out, &r.v);
                }
            }
            Rich::Lookup(c) => {
                out.push(c.is_some() as u8);
                if let Some(c) = c {
                    c.encode(&mut out);
                }
            }
        }
        out
    }

    /// Reads what follows the first byte (`code`); None for damaged data.
    pub(crate) fn decode(code: u8, r: &mut Reader) -> Option<Self> {
        let pct = |v: f32| v.clamp(-200.0, 200.0);
        let three = |r: &mut Reader| Some([r.f()?.clamp(-360.0, 360.0), r.f()?.clamp(-100.0, 100.0), r.f()?.clamp(-100.0, 100.0)]);
        Some(match code {
            11 => Rich::Exposure([r.f()?.clamp(-20.0, 20.0), r.f()?.clamp(-0.5, 0.5), r.f()?.clamp(0.01, 9.99)]),
            12 => Rich::Vibrance([r.f()?.clamp(-100.0, 100.0), r.f()?.clamp(-100.0, 100.0)]),
            13 => {
                let mono = r.u8()? != 0;
                let mut rows = [[0.0; 4]; 3];
                for v in rows.as_flattened_mut() {
                    *v = pct(r.f()?);
                }
                Rich::Mixer { rows, mono }
            }
            14 => {
                let absolute = r.u8()? != 0;
                let mut v = [[0.0; 4]; 9];
                for x in v.as_flattened_mut() {
                    *x = r.f()?.clamp(-100.0, 100.0);
                }
                Rich::Selective { v, absolute }
            }
            15 => Rich::Lookup(if r.u8()? != 0 { Some(Arc::new(Cube::decode(r)?)) } else { None }),
            20 => {
                let colorize = r.u8()? != 0;
                let (all, tint) = (three(r)?, three(r)?);
                let mut ranges = HUES.map(|at| HueRange { at, v: [0.0; 3] });
                for g in &mut ranges {
                    for a in &mut g.at {
                        *a = r.f()?.clamp(0.0, 360.0);
                    }
                    g.v = three(r)?;
                }
                Rich::Hue { all, colorize, tint, ranges }
            }
            21 => {
                let tinted = r.u8()? != 0;
                let mut mix = [0.0; 6];
                for v in &mut mix {
                    *v = r.f()?.clamp(-300.0, 300.0);
                }
                let c = [r.f()?, r.f()?, r.f()?].map(|v| v.clamp(0.0, 1.0));
                Rich::BlackWhite { mix, tint: tinted.then_some(c) }
            }
            _ => return None,
        })
    }
}

/// Hue in turns, saturation and lightness 0..1.
pub fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h.rem_euclid(1.0) * 12.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
}

/// Settings of every kind that are far from neutral, for the tests.
#[cfg(test)]
pub fn samples() -> Vec<Rich> {
    let cube = Cube::read("Warm", &b"TITLE \"x\"\nLUT_3D_SIZE 2\n0 0 0\n1 0.1 0\n0 1 0\n1 1 0\n0 0 0.8\n1 0 0.8\n0 1 0.8\n1 1 0.8\n"[..]).unwrap();
    let mut hue = Rich::hue([10.0, -20.0, 5.0]);
    if let Rich::Hue { ranges, .. } = &mut hue {
        ranges[2] = HueRange { at: [70.0, 100.0, 140.0, 170.0], v: [30.0, 40.0, -20.0] };
    }
    let mut sel = [[0.0; 4]; 9];
    (sel[0], sel[7]) = ([-50.0, 20.0, 10.0, 0.0], [5.0, 0.0, -10.0, 30.0]);
    vec![
        Rich::Exposure([1.5, -0.02, 1.2]),
        Rich::Vibrance([60.0, -20.0]),
        Rich::Mixer { rows: [[60.0, 50.0, -10.0, 5.0], [0.0, 90.0, 10.0, 0.0], [20.0, 0.0, 80.0, -5.0]], mono: false },
        Rich::Mixer { rows: [[40.0, 40.0, 20.0, 0.0], [0.0, 100.0, 0.0, 0.0], [0.0, 0.0, 100.0, 0.0]], mono: true },
        Rich::Selective { v: sel, absolute: true },
        Rich::BlackWhite { mix: [40.0, 60.0, 40.0, 60.0, 20.0, 80.0], tint: Some([0.8, 0.7, 0.5]) },
        hue,
        Rich::Hue { all: [0.0; 3], colorize: true, tint: [210.0, 40.0, -10.0], ranges: HUES.map(|at| HueRange { at, v: [0.0; 3] }) },
        Rich::Lookup(Some(Arc::new(cube))),
        Rich::Lookup(None),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_survives_saving_and_damage_is_noticed() {
        for r in samples() {
            let a = Adjust::Rich(Box::new(r));
            let b = a.encode();
            assert_eq!(Adjust::decode(&b).as_ref(), Some(&a));
            for n in 0..b.len() {
                assert_eq!(Adjust::decode(&b[..n]), None, "{} cut at {n}", a.name());
            }
            assert!(!matches!(a.older(), None | Some(Adjust::Rich(_) | Adjust::Threshold(_))));
            let (w, h, f, px) = a.data(crate::depth::Depth::U8);
            assert_eq!(px.len(), (w * h * f.block_copy_size(None).unwrap()) as usize);
        }
    }

    #[test]
    fn neutral_settings_go_back_to_the_simple_kinds() {
        assert_eq!(Rich::hue([1.0, 2.0, 3.0]).simple(), Adjust::HueSat([1.0, 2.0, 3.0]));
        assert_eq!(Rich::BlackWhite { mix: LUMA_MIX, tint: None }.simple(), Adjust::BlackWhite);
        assert!(matches!(samples()[6].clone().simple(), Adjust::Rich(_)));
    }

    #[test]
    fn cube_files() {
        let read = |s: &str| Cube::read("t", s.as_bytes());
        // Red fastest, comments, a domain and words of other programs.
        let c = read("# made by hand\nTITLE \"a\"\nSOMETHING 1\nDOMAIN_MIN 0 0 0\nDOMAIN_MAX 2 2 2\nLUT_3D_SIZE 2\n0 0 0\n.5 0 0\n0 .25 0\n0 0 0\n0 0 1\n0 0 0\n0 0 0\n1 1 1 # last\n").unwrap();
        assert_eq!((c.n, c.flat, f32::from_bits(c.hi[1])), (2, false, 2.0));
        let (w, h, _, px) = Rich::Lookup(Some(Arc::new(c.clone()))).data();
        let px: &[u16] = bytemuck::cast_slice(&px);
        let at = |r: usize, g: usize, b: usize| [0, 1, 2].map(|k| half(px[((1 + g) * w as usize + b * 2 + r) * 4 + k]));
        assert_eq!((w, h), (4, 3));
        assert_eq!((at(1, 0, 0), at(0, 1, 0), at(0, 0, 1), at(1, 1, 1)), ([0.5, 0.0, 0.0], [0.0, 0.25, 0.0], [0.0, 0.0, 1.0], [1.0; 3]));
        // Written as text it reads the same.
        assert_eq!(read(&c.text()).unwrap().data, c.data);
        assert!(read("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap().flat);
        for bad in ["", "hello", "LUT_3D_SIZE 2\n0 0 0\n", "LUT_3D_SIZE 1\n0 0 0\n", "LUT_3D_SIZE 999\n", "0 0 0\n", "LUT_1D_SIZE 2\n0 0\n1 1 1\n", "LUT_1D_SIZE 2\nDOMAIN_MAX 0 0 0\n0 0 0\n1 1 1\n"] {
            assert!(read(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_big_cube_keeps_its_colours() {
        let n = 80usize;
        let v: Vec<f32> = (0..n * n * n).flat_map(|i| [i % n, i / n % n, i / (n * n)].map(|k| k as f32 / (n - 1) as f32)).collect();
        let s = resample(&v, [n; 3], [MOST; 3]);
        assert_eq!(s.len(), MOST.pow(3) * 3);
        for (i, c) in s.chunks_exact(3).enumerate() {
            let want = [i % MOST, i / MOST % MOST, i / (MOST * MOST)].map(|k| k as f32 / (MOST - 1) as f32);
            assert!((0..3).all(|k| (c[k] - want[k]).abs() < 1e-4));
        }
    }

    #[test]
    fn half_floats_come_back() {
        for v in [0.0, 1.0, -0.5, 0.333, 0.9999, 12.25, 1e-5, 65504.0, 1.9999] {
            assert!((half(to_half(v)) - v).abs() <= v.abs() * 0.001 + 1e-7, "{v}");
        }
    }
}
