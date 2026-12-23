//! ICC colour profiles: a small reader for matrix, grey and table (LUT) profiles of
//! version 2 and 4, the profiles fude makes itself, and conversion between two profiles.
//! Tables stay in the profile's own bytes and are read from there, nothing is unpacked.

use std::sync::{Arc, OnceLock};

use crate::depth::Depth;

/// The profile connection space's white (D50).
const D50: [f32; 3] = [0.9642, 1.0, 0.8249];
const BAD: &str = "the colour profile is damaged";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Rgb,
    Gray,
    Cmyk,
}

impl Space {
    pub fn channels(self) -> usize {
        match self {
            Space::Rgb => 3,
            Space::Gray => 1,
            Space::Cmyk => 4,
        }
    }
}

/// Rendering intents, numbered as in the files.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Intent {
    Perceptual,
    Relative,
    Saturation,
    Absolute,
}

impl Intent {
    pub const ALL: [Intent; 4] = [Intent::Perceptual, Intent::Relative, Intent::Saturation, Intent::Absolute];

    pub fn name(self) -> &'static str {
        ["Perceptual", "Relative colorimetric", "Saturation", "Absolute colorimetric"][self as usize]
    }
}

pub struct Profile {
    pub bytes: Vec<u8>,
    pub name: String,
    pub space: Space,
    /// Made for printers ("prtr"), so it can be a proof or CMYK target.
    pub printer: bool,
    /// Gives the same colours as sRGB (within what 8 bit can show).
    pub srgb: bool,
    display: bool,
    v4: bool,
    lab: bool,
    white: [f32; 3],
}

impl PartialEq for Profile {
    fn eq(&self, o: &Self) -> bool {
        self.bytes == o.bytes
    }
}

impl std::fmt::Debug for Profile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Profile({}, {} bytes)", self.name, self.bytes.len())
    }
}

/// A document's profile; None stands for sRGB and costs nothing.
pub type DocProfile = Option<Arc<Profile>>;

fn be16(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?))
}

fn fixed(b: &[u8], o: usize) -> Option<f32> {
    Some(be32(b, o)? as i32 as f32 / 65536.0)
}

impl Profile {
    /// Reads a profile. Kinds fude cannot use (Lab, device links, named colours) are errors.
    pub fn parse(bytes: Vec<u8>) -> Result<Arc<Profile>, String> {
        let mut p = Self::parse_raw(bytes)?;
        if p.space == Space::Rgb && p.matrix().is_some() && p.tag(b"A2B0").is_none() {
            let p2 = Arc::new(p);
            let same = Transform::new(&p2, &srgb(), Intent::Relative, false).is_ok_and(|t| t.is_identity());
            p = Arc::into_inner(p2).ok_or(BAD)?;
            p.srgb = same;
        }
        // Everything it takes to read colours out of it must be there.
        let p = Arc::new(p);
        Side::source(&p, Intent::Relative)?;
        Ok(p)
    }

    /// Like `parse`, for a profile that came with a picture: fude's own sRGB is None.
    pub fn for_document(bytes: Vec<u8>) -> Result<DocProfile, String> {
        if bytes == srgb().bytes {
            return Ok(None);
        }
        Self::parse(bytes).map(Some)
    }

    /// Name, space and whether it is a printer's, from the start of a profile file: the
    /// tables stay on the disk. For lists.
    pub fn peek(path: &std::path::Path) -> Option<(String, Space, bool)> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        let mut head = vec![0u8; 132];
        f.read_exact(&mut head).ok()?;
        let n = be32(&head, 128)?.min(200) as usize;
        head.resize(132 + 12 * n, 0);
        f.read_exact(&mut head[132..]).ok()?;
        // Just the name's data, put right behind the tag table with its entry pointing there.
        let e = (0..n).map(|i| 132 + 12 * i).find(|&e| &head[e..e + 4] == b"desc")?;
        let (o, l) = (be32(&head, e + 4)?, be32(&head, e + 8)?.min(1 << 16));
        let at = head.len();
        head.resize(at + l as usize, 0);
        f.seek(SeekFrom::Start(o as u64)).ok()?;
        f.read_exact(&mut head[at..]).ok()?;
        head[e + 4..e + 8].copy_from_slice(&(at as u32).to_be_bytes());
        head[e + 8..e + 12].copy_from_slice(&l.to_be_bytes());
        let size = head.len() as u32;
        head[0..4].copy_from_slice(&size.to_be_bytes());
        let p = Self::parse_raw(head).ok()?;
        Some((p.name, p.space, p.printer))
    }

    fn parse_raw(mut bytes: Vec<u8>) -> Result<Profile, String> {
        let size = be32(&bytes, 0).ok_or(BAD)? as usize;
        if bytes.get(36..40) != Some(b"acsp") || size < 132 || size > bytes.len() {
            return Err(BAD.into());
        }
        bytes.truncate(size);
        let space = match &bytes[16..20] {
            b"RGB " => Space::Rgb,
            b"GRAY" => Space::Gray,
            b"CMYK" => Space::Cmyk,
            s => return Err(format!("{} profiles are not supported", String::from_utf8_lossy(s).trim())),
        };
        let class = &bytes[12..16];
        if !matches!(class, b"mntr" | b"scnr" | b"prtr" | b"spac") {
            return Err("only display, camera, printer and colour space profiles are supported".into());
        }
        let lab = match &bytes[20..24] {
            b"XYZ " => false,
            b"Lab " => true,
            _ => return Err(BAD.into()),
        };
        let (printer, display, v4) = (class == b"prtr", class == b"mntr", bytes[8] >= 4);
        let mut p = Profile { bytes, name: String::new(), space, printer, srgb: false, display, v4, lab, white: D50 };
        p.name = p.read_name().unwrap_or_else(|| "Unnamed profile".into());
        if let Some(w) = p.xyz(b"wtpt").filter(|w| w.iter().all(|v| *v > 0.0)) {
            p.white = w;
        }
        Ok(p)
    }

    /// A tag's data: where it starts and its bytes.
    fn tag(&self, sig: &[u8; 4]) -> Option<(usize, &[u8])> {
        let b = &self.bytes;
        let n = be32(b, 128)?.min(200) as usize;
        let e = (0..n).map(|i| 132 + 12 * i).find(|&e| b.get(e..e + 4) == Some(sig))?;
        let (o, l) = (be32(b, e + 4)? as usize, be32(b, e + 8)? as usize);
        Some((o, b.get(o..o.checked_add(l)?)?))
    }

    fn xyz(&self, sig: &[u8; 4]) -> Option<[f32; 3]> {
        let (_, d) = self.tag(sig)?;
        (d.get(..4)? == b"XYZ ").then_some(())?;
        Some([fixed(d, 8)?, fixed(d, 12)?, fixed(d, 16)?])
    }

    fn read_name(&self) -> Option<String> {
        let (_, d) = self.tag(b"desc")?;
        let s = match d.get(..4)? {
            b"desc" => {
                let n = be32(d, 8)? as usize;
                d.get(12..12usize.checked_add(n)?)?.iter().take_while(|c| **c != 0).map(|&c| c as char).collect::<String>()
            }
            b"mluc" => {
                let n = be32(d, 8)?.min(100) as usize;
                let rec = (0..n).map(|i| 16 + 12 * i).find(|&r| d.get(r..r + 2) == Some(b"en")).unwrap_or(16);
                let (l, o) = (be32(d, rec + 4)? as usize, be32(d, rec + 8)? as usize);
                let u: Vec<u16> = d.get(o..o.checked_add(l)?)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                String::from_utf16_lossy(&u)
            }
            _ => return None,
        };
        let s = s.trim_matches(|c: char| c.is_control() || c.is_whitespace()).to_string();
        (!s.is_empty()).then_some(s)
    }

    /// Colorants as columns: device RGB (linear) to XYZ.
    fn matrix(&self) -> Option<[f32; 9]> {
        let (r, g, b) = (self.xyz(b"rXYZ")?, self.xyz(b"gXYZ")?, self.xyz(b"bXYZ")?);
        Some([r[0], g[0], b[0], r[1], g[1], b[1], r[2], g[2], b[2]])
    }

    fn curve_tag(&self, sig: &[u8; 4]) -> Result<Curve, String> {
        let (o, d) = self.tag(sig).ok_or(BAD)?;
        Curve::parse(&self.bytes, o, o + d.len()).map(|(c, _)| c)
    }

    /// The curves of a profile made of curves and a matrix, if they can go on past 1.
    fn open_curves(&self) -> Option<([Curve; 3], [Open; 3])> {
        if self.space != Space::Rgb || self.tag(b"A2B0").is_some() || self.tag(b"B2A0").is_some() {
            return None;
        }
        self.matrix()?;
        let c = [self.curve_tag(b"rTRC").ok()?, self.curve_tag(b"gTRC").ok()?, self.curve_tag(b"bTRC").ok()?];
        let [Some(r), Some(g), Some(b)] = c.map(|c| Open::new(&c, &self.bytes)) else { return None };
        Some((c, [r, g, b]))
    }

    /// Can be the target of a conversion.
    pub fn is_output(&self) -> bool {
        self.tag(b"B2A0").is_some() || (self.space == Space::Rgb && self.matrix().is_some())
    }
}

#[derive(Clone, Copy)]
enum Curve {
    Linear,
    Gamma(f32),
    /// Parametric: function type and g a b c d e f.
    Para(u16, [f32; 7]),
    /// Entries in the profile's bytes: offset, count, bytes each.
    Table(usize, usize, usize),
}

impl Curve {
    /// A curve at `o`; gives back where its data ends.
    fn parse(b: &[u8], o: usize, end: usize) -> Result<(Curve, usize), String> {
        let read = || -> Option<(Curve, usize)> {
            match b.get(o..o + 4)? {
                b"curv" => {
                    let n = be32(b, o + 8)? as usize;
                    let e = (o + 12).checked_add(n.checked_mul(2)?)?;
                    let c = match n {
                        0 => Curve::Linear,
                        1 => Curve::Gamma(be16(b, o + 12)? as f32 / 256.0),
                        _ => Curve::Table(o + 12, n, 2),
                    };
                    Some((c, e))
                }
                b"para" => {
                    let kind = be16(b, o + 8)?;
                    let n = *[1usize, 3, 4, 5, 7].get(kind as usize)?;
                    let mut p = [0.0; 7];
                    for (i, v) in p[..n].iter_mut().enumerate() {
                        *v = fixed(b, o + 12 + 4 * i)?;
                    }
                    Some((Curve::Para(kind, p), o + 12 + 4 * n))
                }
                _ => None,
            }
        };
        read().filter(|(_, e)| *e <= end && *e <= b.len()).ok_or_else(|| BAD.into())
    }

    fn eval(&self, b: &[u8], x: f32) -> f32 {
        match *self {
            Curve::Linear => x,
            Curve::Gamma(g) => x.max(0.0).powf(g),
            Curve::Para(kind, [g, a, bb, c, d, e, f]) => {
                let pow = |v: f32| v.max(0.0).powf(g);
                match kind {
                    0 => pow(x),
                    1 => if x >= -bb / a { pow(a * x + bb) } else { 0.0 },
                    2 => if x >= -bb / a { pow(a * x + bb) + c } else { c },
                    3 => if x >= d { pow(a * x + bb) } else { c * x },
                    _ => if x >= d { pow(a * x + bb) + e } else { c * x + f },
                }
            }
            Curve::Table(o, n, w) => {
                let p = x.clamp(0.0, 1.0) * (n - 1) as f32;
                let i = (p as usize).min(n - 2);
                let at = |i: usize| if w == 1 { b[o + i] as f32 / 255.0 } else { u16::from_be_bytes([b[o + 2 * i], b[o + 2 * i + 1]]) as f32 / 65535.0 };
                let (lo, hi) = (at(i), at(i + 1));
                lo + (hi - lo) * (p - i as f32)
            }
        }
    }
}

/// A curve turned around, sampled evenly over the square root of its input: that keeps
/// the steep start of a gamma curve exact enough for 16 bit.
struct Inverse(Vec<f32>);

const INV_N: usize = 4096;

impl Inverse {
    fn new(c: &Curve, b: &[u8]) -> Self {
        let falling = c.eval(b, 1.0) < c.eval(b, 0.0);
        let mut lo = 0.0f64;
        Self(
            (0..=INV_N)
                .map(|i| {
                    let t = i as f32 / INV_N as f32;
                    let y = t * t;
                    // Smallest x whose value reaches y; it only grows with y.
                    let (mut a, mut z) = (if falling { 0.0 } else { lo }, 1.0f64);
                    for _ in 0..30 {
                        let m = (a + z) * 0.5;
                        if (c.eval(b, m as f32) < y) != falling { a = m } else { z = m }
                    }
                    lo = a;
                    ((a + z) * 0.5) as f32
                })
                .collect(),
        )
    }

    #[inline]
    fn eval(&self, y: f32) -> f32 {
        let p = y.clamp(0.0, 1.0).sqrt() * INV_N as f32;
        let i = (p as usize).min(INV_N - 1);
        let (a, b) = (self.0[i], self.0[i + 1]);
        a + (b - a) * (p - i as f32)
    }
}

/// A curve from `x0` (value `y0`) upwards without an end: s * (a x + b) ^ g + e. Goes past
/// 1 for float pictures and, where the curve is a formula, is exact below it.
#[derive(Clone, Copy)]
struct Open {
    x0: f32,
    y0: f32,
    s: f32,
    a: f32,
    b: f32,
    g: f32,
    e: f32,
}

impl Open {
    fn new(c: &Curve, bytes: &[u8]) -> Option<Self> {
        let f = |x0, a, b, g, e| Open { x0, y0: 0.0, s: 1.0, a, b, g, e };
        let mut o = match *c {
            Curve::Linear => f(0.0, 1.0, 0.0, 1.0, 0.0),
            Curve::Gamma(g) | Curve::Para(0, [g, ..]) => f(0.0, 1.0, 0.0, g, 0.0),
            Curve::Para(1, [g, a, b, ..]) => f(-b / a, a, b, g, 0.0),
            Curve::Para(2, [g, a, b, c, ..]) => f(-b / a, a, b, g, c),
            Curve::Para(3, [g, a, b, _, d, ..]) => f(d, a, b, g, 0.0),
            Curve::Para(_, [g, a, b, _, d, e, _]) => f(d, a, b, g, e),
            Curve::Table(..) => {
                // As steep as at its end.
                let (y, y9) = (c.eval(bytes, 1.0), c.eval(bytes, 0.99));
                Open { s: y, ..f(1.0, 1.0, 0.0, (y9 / y).ln() / 0.99f32.ln(), 0.0) }
            }
        };
        o.y0 = c.eval(bytes, o.x0);
        ([o.s, o.a, o.g].iter().all(|v| v.is_finite() && *v > 0.0) && (0.0..=1.0).contains(&o.x0) && o.y0.is_finite()).then_some(o)
    }

    /// The light of value `x`; negative ones mirror the positive.
    fn up(&self, c: &Curve, b: &[u8], x: f32) -> f32 {
        let v = x.abs();
        let y = if v >= self.x0 { self.s * (self.a * v + self.b).max(0.0).powf(self.g) + self.e } else { c.eval(b, v) };
        y.copysign(x)
    }

    /// The value that has light `y`.
    fn down(&self, inv: &Inverse, y: f32) -> f32 {
        let v = y.abs();
        let x = if v >= self.y0 { (((v - self.e) / self.s).max(0.0).powf(1.0 / self.g) - self.b) / self.a } else { inv.eval(v) };
        x.copysign(y)
    }
}

/// A profile's curves and the numbers of light behind them, for files that hold light
/// itself (32 bit PSD). Only profiles made of curves and a matrix have it.
pub struct Light {
    p: Arc<Profile>,
    curves: [Curve; 3],
    inv: Box<[Inverse; 3]>,
    open: [Open; 3],
}

impl Light {
    pub fn of(p: &Arc<Profile>) -> Option<Light> {
        let (curves, open) = p.open_curves()?;
        let inv = Box::new([0, 1, 2].map(|k| Inverse::new(&curves[k], &p.bytes)));
        Some(Light { p: p.clone(), curves, inv, open })
    }

    pub fn up(&self, v: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|k| self.open[k].up(&self.curves[k], &self.p.bytes, v[k]))
    }

    pub fn down(&self, v: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|k| self.open[k].down(&self.inv[k], v[k]))
    }

    /// The numbers are light already.
    pub fn is_plain(&self) -> bool {
        [0.02, 0.2, 0.5, 0.9].iter().all(|&x| self.up([x; 3]).iter().all(|y| (y - x).abs() < 0.002))
    }

    /// The same colours, the numbers being light.
    pub fn plain(&self) -> Arc<Profile> {
        make(&format!("{} (linear)", self.p.name), self.prim(), Some(256))
    }

    /// The same colours with a curve made for painting: fude's own profile when it has
    /// these colours, otherwise one with sRGB's curve.
    pub fn curved(&self) -> DocProfile {
        let m = self.p.matrix().unwrap_or_default();
        let near = |q: &Profile| q.matrix().is_some_and(|n| (0..9).all(|i| (n[i] - m[i]).abs() < 0.0015));
        if near(&srgb()) {
            return None;
        }
        let own = [1, 2].into_iter().filter_map(builtin).find(|q| near(q));
        own.or_else(|| Some(make(&format!("{} (sRGB curve)", self.p.name.trim_end_matches(" (linear)")), self.prim(), None)))
    }

    fn prim(&self) -> [[f64; 3]; 3] {
        let m = self.p.matrix().unwrap_or_default();
        [0, 1, 2].map(|k| [m[k] as f64, m[k + 3] as f64, m[k + 6] as f64])
    }
}

enum Stage {
    Curves(Vec<Curve>),
    /// 3 x 3 matrix, then an offset.
    Matrix([f32; 9], [f32; 3]),
    Clut(Clut),
}

/// A colour table inside the profile's bytes, first input slowest.
struct Clut {
    off: usize,
    grid: Vec<usize>,
    out: usize,
    /// Bytes per entry.
    width: usize,
    /// Interpolate along every axis on its own (Lab input).
    linear: bool,
}

impl Clut {
    fn new(off: usize, end: usize, grid: Vec<usize>, out: usize, width: usize, linear: bool) -> Result<Self, String> {
        let n = grid.iter().try_fold(out * width, |a, &g| a.checked_mul(g)).ok_or(BAD)?;
        if grid.is_empty() || grid.len() > 4 || grid.contains(&0) || out == 0 || out > 4 || off.checked_add(n).is_none_or(|e| e > end) {
            return Err("this kind of colour table is not supported".into());
        }
        Ok(Self { off, grid, out, width, linear })
    }

    /// Tetrahedral over the last three inputs, linear over the one before (CMYK). Lab input
    /// goes linear along each axis instead: its greys do not lie on the cells' diagonal.
    /// LittleCMS does the same.
    fn eval(&self, b: &[u8], v: &[f32; 4]) -> [f32; 4] {
        let n = self.grid.len();
        let (mut base, mut step, mut frac) = (0usize, [0usize; 4], [0.0f32; 4]);
        let mut stride = self.out;
        for k in (0..n).rev() {
            let g = self.grid[k];
            let p = v[k].clamp(0.0, 1.0) * (g - 1) as f32;
            let i = (p as usize).min(g.saturating_sub(2));
            base += i * stride;
            frac[k] = p - i as f32;
            step[k] = if g > 1 { stride } else { 0 };
            stride *= g;
        }
        let mut out = [0.0f32; 4];
        let mut add = |at: usize, w: f32| {
            if w != 0.0 {
                for (c, o) in out[..self.out].iter_mut().enumerate() {
                    let e = at + c;
                    *o += w * if self.width == 1 {
                        b[self.off + e] as f32 / 255.0
                    } else {
                        u16::from_be_bytes([b[self.off + 2 * e], b[self.off + 2 * e + 1]]) as f32 / 65535.0
                    };
                }
            }
        };
        if self.linear {
            for corner in 0..1usize << n {
                let (mut at, mut w) = (base, 1.0);
                for k in 0..n {
                    if corner >> k & 1 == 1 {
                        at += step[k];
                        w *= frac[k];
                    } else {
                        w *= 1.0 - frac[k];
                    }
                }
                add(at, w);
            }
            return out;
        }
        let first = n.saturating_sub(3);
        let mut order = [first, first + 1, first + 2];
        let order = &mut order[..n - first];
        order.sort_by(|a, b| frac[*b].total_cmp(&frac[*a]));
        for half in 0..=first {
            let (mut at, w) = if first == 0 { (base, 1.0) } else if half == 0 { (base, 1.0 - frac[0]) } else { (base + step[0], frac[0]) };
            let mut last = 1.0;
            for &k in order.iter() {
                add(at, w * (last - frac[k]));
                last = frac[k];
                at += step[k];
            }
            add(at, w * last);
        }
        out
    }
}

/// How a table's connection space values are packed into 0..1.
#[derive(Clone, Copy)]
enum Pack {
    Xyz,
    /// Lab in 16 bit version 2 tables: 100 is 0xFF00.
    LabOld,
    Lab,
}

const XYZ_MAX: f32 = 1.0 + 32767.0 / 32768.0;
const OLD_LAB: f32 = 65535.0 / 65280.0;

struct Lut {
    stages: Vec<Stage>,
    pack: Pack,
}

impl Lut {
    fn parse(p: &Profile, sig: &[u8; 4], to_pcs: bool) -> Result<Lut, String> {
        let (o, d) = p.tag(sig).ok_or(BAD)?;
        let (b, end) = (&p.bytes[..], o + d.len());
        if d.len() < 32 {
            return Err(BAD.into());
        }
        let (ni, no) = (d[8] as usize, d[9] as usize);
        let dev = p.space.channels();
        if (ni, no) != if to_pcs { (dev, 3) } else { (3, dev) } {
            return Err(BAD.into());
        }
        let mut stages = Vec::new();
        let mut pack = if p.lab { Pack::Lab } else { Pack::Xyz };
        match &d[..4] {
            kind @ (b"mft1" | b"mft2") => {
                let w = if kind == b"mft1" { 1 } else { 2 };
                let mut m = [0.0; 9];
                for (i, v) in m.iter_mut().enumerate() {
                    *v = fixed(d, 12 + 4 * i).ok_or(BAD)?;
                }
                if ni == 3 && m != [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
                    stages.push(Stage::Matrix(m, [0.0; 3]));
                }
                let (n_in, n_out, mut at) = if w == 1 {
                    (256, 256, o + 48)
                } else {
                    (be16(d, 48).ok_or(BAD)? as usize, be16(d, 50).ok_or(BAD)? as usize, o + 52)
                };
                if n_in < 2 || n_out < 2 {
                    return Err(BAD.into());
                }
                let mut tables = |n: usize, count: usize| -> Result<Stage, String> {
                    let c = (0..count).map(|k| Curve::Table(at + k * n * w, n, w)).collect();
                    at += n * w * count;
                    if at > end { Err(BAD.into()) } else { Ok(Stage::Curves(c)) }
                };
                stages.push(tables(n_in, ni)?);
                let g = d[10] as usize;
                let size = g.checked_pow(ni as u32).ok_or(BAD)? * no;
                let clut_at = o + if w == 1 { 48 } else { 52 } + n_in * w * ni;
                stages.push(Stage::Clut(Clut::new(clut_at, end, vec![g; ni], no, w, p.lab && !to_pcs)?));
                // The output tables follow the colour table.
                at = clut_at + size * w;
                let c = (0..no).map(|k| Curve::Table(at + k * n_out * w, n_out, w)).collect();
                if at + no * n_out * w > end {
                    return Err(BAD.into());
                }
                stages.push(Stage::Curves(c));
                if p.lab && w == 2 {
                    pack = Pack::LabOld;
                }
            }
            b"mAB " | b"mBA " => {
                let part = |k: usize| be32(d, k).filter(|v| *v != 0).map(|v| o + v as usize);
                let curves = |at: Option<usize>, n: usize| -> Result<Option<Stage>, String> {
                    let Some(mut at) = at else { return Ok(None) };
                    let mut c = Vec::with_capacity(n);
                    for _ in 0..n {
                        let (cv, e) = Curve::parse(b, at, end)?;
                        c.push(cv);
                        // Each curve starts on a multiple of four, counted from the tag.
                        at = o + (e - o).next_multiple_of(4);
                    }
                    Ok(Some(Stage::Curves(c)))
                };
                let bc = curves(part(12), 3)?;
                let mat = match part(16) {
                    None => None,
                    Some(at) => {
                        let mut v = [0.0; 12];
                        for (i, x) in v.iter_mut().enumerate() {
                            *x = fixed(b, at + 4 * i).ok_or(BAD)?;
                        }
                        Some(Stage::Matrix(v[..9].try_into().unwrap(), [v[9], v[10], v[11]]))
                    }
                };
                let mc = curves(part(20), 3)?;
                let clut = match part(24) {
                    None => None,
                    Some(at) => {
                        let h = b.get(at..at + 20).ok_or(BAD)?;
                        let grid = h[..ni].iter().map(|g| *g as usize).collect();
                        if !matches!(h[16], 1 | 2) {
                            return Err(BAD.into());
                        }
                        Some(Stage::Clut(Clut::new(at + 20, end, grid, no, h[16] as usize, p.lab && !to_pcs)?))
                    }
                };
                let ac = curves(part(28), dev)?;
                if clut.is_none() && ni != no {
                    return Err(BAD.into());
                }
                let mut s = [ac, clut, mc, mat, bc];
                if !to_pcs {
                    s.reverse();
                }
                stages.extend(s.into_iter().flatten());
            }
            _ => return Err("this kind of colour table is not supported".into()),
        }
        Ok(Lut { stages, pack })
    }

    fn run(&self, b: &[u8], mut v: [f32; 4]) -> [f32; 4] {
        for s in &self.stages {
            match s {
                Stage::Curves(c) => {
                    for (x, c) in v.iter_mut().zip(c) {
                        *x = c.eval(b, *x);
                    }
                }
                Stage::Matrix(m, o) => {
                    let r = mul(m, [v[0], v[1], v[2]]);
                    v = [r[0] + o[0], r[1] + o[1], r[2] + o[2], 0.0];
                }
                Stage::Clut(c) => v = c.eval(b, &v),
            }
        }
        v
    }
}

#[inline]
fn mul(m: &[f32; 9], v: [f32; 3]) -> [f32; 3] {
    [m[0] * v[0] + m[1] * v[1] + m[2] * v[2], m[3] * v[0] + m[4] * v[1] + m[5] * v[2], m[6] * v[0] + m[7] * v[1] + m[8] * v[2]]
}

pub fn lab_to_xyz(l: [f32; 3]) -> [f32; 3] {
    let fy = (l[0] + 16.0) / 116.0;
    let g = |t: f32| if t > 24.0 / 116.0 { t * t * t } else { (108.0 / 841.0) * (t - 16.0 / 116.0) };
    [g(fy + l[1] / 500.0) * D50[0], g(fy) * D50[1], g(fy - l[2] / 200.0) * D50[2]]
}

pub fn xyz_to_lab(v: [f32; 3]) -> [f32; 3] {
    let f = |t: f32| if t > (24.0f32 / 116.0).powi(3) { t.cbrt() } else { (841.0 / 108.0) * t + 16.0 / 116.0 };
    let (x, y, z) = (f(v[0] / D50[0]), f(v[1] / D50[1]), f(v[2] / D50[2]));
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// One end of a conversion.
enum Side {
    /// Device to linear, linear to XYZ.
    Matrix([Curve; 3], [f32; 9]),
    Gray(Curve),
    Lut(Lut),
    /// XYZ to linear, linear to device.
    Unmatrix(Box<[Inverse; 3]>, [f32; 9]),
}

impl Side {
    fn lut(p: &Profile, tags: [&[u8; 4]; 3], intent: Intent, to_pcs: bool) -> Option<Result<Side, String>> {
        let k = [0, 1, 2, 1][intent as usize];
        let sig = [tags[k], tags[0]].into_iter().find(|t| p.tag(t).is_some())?;
        Some(Lut::parse(p, sig, to_pcs).map(Side::Lut))
    }

    /// Device to connection space.
    fn source(p: &Profile, intent: Intent) -> Result<Side, String> {
        if let Some(s) = Self::lut(p, [b"A2B0", b"A2B1", b"A2B2"], intent, true) {
            return s;
        }
        match p.space {
            Space::Rgb => {
                let m = p.matrix().ok_or(BAD)?;
                Ok(Side::Matrix([p.curve_tag(b"rTRC")?, p.curve_tag(b"gTRC")?, p.curve_tag(b"bTRC")?], m))
            }
            Space::Gray => Ok(Side::Gray(p.curve_tag(b"kTRC")?)),
            Space::Cmyk => Err(BAD.into()),
        }
    }

    /// Connection space to device.
    fn target(p: &Profile, intent: Intent) -> Result<Side, String> {
        if let Some(s) = Self::lut(p, [b"B2A0", b"B2A1", b"B2A2"], intent, false) {
            return s;
        }
        let no = || format!("\"{}\" only describes colours, nothing can be converted to it", p.name);
        if p.space != Space::Rgb {
            return Err(no());
        }
        let m = p.matrix().and_then(crate::canvas::invert3).ok_or_else(no)?;
        let c = [p.curve_tag(b"rTRC")?, p.curve_tag(b"gTRC")?, p.curve_tag(b"bTRC")?];
        Ok(Side::Unmatrix(Box::new([0, 1, 2].map(|k| Inverse::new(&c[k], &p.bytes))), m))
    }

    fn to_xyz(&self, b: &[u8], v: [f32; 4]) -> [f32; 3] {
        match self {
            Side::Matrix(c, m) => mul(m, [c[0].eval(b, v[0]), c[1].eval(b, v[1]), c[2].eval(b, v[2])]),
            Side::Gray(c) => {
                let y = c.eval(b, v[0]);
                D50.map(|w| w * y)
            }
            Side::Lut(l) => {
                let r = l.run(b, v);
                match l.pack {
                    Pack::Xyz => [r[0] * XYZ_MAX, r[1] * XYZ_MAX, r[2] * XYZ_MAX],
                    Pack::Lab => lab_to_xyz([r[0] * 100.0, r[1] * 255.0 - 128.0, r[2] * 255.0 - 128.0]),
                    Pack::LabOld => {
                        let k = 255.0 * OLD_LAB;
                        lab_to_xyz([r[0] * 100.0 * OLD_LAB, r[1] * k - 128.0, r[2] * k - 128.0])
                    }
                }
            }
            Side::Unmatrix(..) => [0.0; 3],
        }
    }

    fn from_xyz(&self, b: &[u8], x: [f32; 3]) -> [f32; 4] {
        match self {
            Side::Unmatrix(c, m) => {
                let l = mul(m, x);
                [c[0].eval(l[0]), c[1].eval(l[1]), c[2].eval(l[2]), 0.0]
            }
            Side::Lut(l) => {
                let v = match l.pack {
                    Pack::Xyz => x.map(|v| v / XYZ_MAX),
                    Pack::Lab => {
                        let l = xyz_to_lab(x);
                        [l[0] / 100.0, (l[1] + 128.0) / 255.0, (l[2] + 128.0) / 255.0]
                    }
                    Pack::LabOld => {
                        let l = xyz_to_lab(x);
                        let k = 255.0 * OLD_LAB;
                        [l[0] / (100.0 * OLD_LAB), (l[1] + 128.0) / k, (l[2] + 128.0) / k]
                    }
                };
                let r = l.run(b, [v[0].clamp(0.0, 1.0), v[1].clamp(0.0, 1.0), v[2].clamp(0.0, 1.0), 0.0]);
                r.map(|v| v.clamp(0.0, 1.0))
            }
            _ => [0.0; 4],
        }
    }
}

/// Black of the version 4 perceptual intent, fixed by its specification.
const V4_BLACK: [f32; 3] = [0.00336, 0.0034731, 0.00287];

/// Darkest neutral a profile reaches, for black point compensation.
fn black_point(p: &Arc<Profile>, intent: Intent) -> [f32; 3] {
    let table = p.tag(b"A2B0").is_some();
    if p.v4 && table && matches!(intent, Intent::Perceptual | Intent::Saturation) {
        return V4_BLACK;
    }
    let Ok(src) = Side::source(p, intent) else { return [0.0; 3] };
    let dark = match p.space {
        // What black turns into on this printer: 400 % ink would be darker than it prints.
        Space::Cmyk if intent == Intent::Relative => match Side::target(p, Intent::Perceptual) {
            Ok(t) => t.from_xyz(&p.bytes, if p.v4 { V4_BLACK } else { [0.0; 3] }),
            Err(_) => [1.0; 4],
        },
        Space::Cmyk => [1.0; 4],
        _ => [0.0; 4],
    };
    let l = xyz_to_lab(src.to_xyz(&p.bytes, dark))[0];
    lab_to_xyz([l.clamp(0.0, 50.0), 0.0, 0.0])
}

/// Conversion from one profile's colours to another's.
pub struct Transform {
    a: Arc<Profile>,
    b: Arc<Profile>,
    from: Side,
    to: Side,
    /// Applied in the connection space: black point compensation or absolute white.
    scale: [f32; 3],
    shift: [f32; 3],
    /// First curves of a matrix source for the 256 values 8 bit has.
    fast: Option<Box<[[f32; 256]; 3]>>,
    /// The curves past 1 on both sides, for float pictures.
    open: Option<[[Open; 3]; 2]>,
}

impl Transform {
    pub fn new(a: &Arc<Profile>, b: &Arc<Profile>, intent: Intent, bpc: bool) -> Result<Transform, String> {
        let from = Side::source(a, intent)?;
        let to = Side::target(b, intent)?;
        let (mut scale, mut shift) = ([1.0; 3], [0.0; 3]);
        if intent == Intent::Absolute {
            // Version 2 display profiles give their white unadapted; it means D50.
            let w = |p: &Profile| if p.display && !p.v4 { D50 } else { p.white };
            let (wa, wb) = (w(a), w(b));
            scale = [0, 1, 2].map(|k| wa[k] / wb[k]);
        } else if bpc || (a.v4 && b.v4 && matches!(intent, Intent::Perceptual | Intent::Saturation)) {
            let (i, o) = (black_point(a, intent), black_point(b, intent));
            scale = [0, 1, 2].map(|k| (o[k] - D50[k]) / (i[k] - D50[k]));
            shift = [0, 1, 2].map(|k| -D50[k] * (o[k] - i[k]) / (i[k] - D50[k]));
        }
        let fast = match &from {
            Side::Matrix(c, _) => Some(Box::new([0, 1, 2].map(|k| std::array::from_fn(|i| c[k].eval(&a.bytes, i as f32 / 255.0))))),
            _ => None,
        };
        let open = a.open_curves().zip(b.open_curves()).map(|(a, b)| [a.1, b.1]);
        Ok(Transform { a: a.clone(), b: b.clone(), from, to, scale, shift, fast, open })
    }

    #[inline]
    fn adjust(&self, x: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|k| x[k] * self.scale[k] + self.shift[k])
    }

    /// Converts one colour, device values 0..1 on both sides (ink for CMYK).
    pub fn color(&self, v: [f32; 4]) -> [f32; 4] {
        self.to.from_xyz(&self.b.bytes, self.adjust(self.from.to_xyz(&self.a.bytes, v)))
    }

    pub fn rgb(&self, c: [f32; 3]) -> [f32; 3] {
        let r = self.color([c[0], c[1], c[2], 0.0]);
        [r[0], r[1], r[2]]
    }

    pub(crate) fn rgb8(&self, c: [u8; 3]) -> [f32; 4] {
        match (&self.from, &self.fast) {
            (Side::Matrix(_, m), Some(f)) => {
                let x = mul(m, [f[0][c[0] as usize], f[1][c[1] as usize], f[2][c[2] as usize]]);
                self.to.from_xyz(&self.b.bytes, self.adjust(x))
            }
            _ => self.color([c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 0.0]),
        }
    }

    /// `rgb` without cutting colours off at 0 and 1, where both profiles allow it.
    pub fn wide(&self, c: [f32; 3]) -> [f32; 3] {
        let (Side::Matrix(f, m), Side::Unmatrix(inv, n), Some([up, down])) = (&self.from, &self.to, &self.open) else {
            return self.rgb(c.map(|v| v.clamp(0.0, 1.0)));
        };
        let x = mul(m, [0, 1, 2].map(|k| up[k].up(&f[k], &self.a.bytes, c[k])));
        let l = mul(n, self.adjust(x));
        [0, 1, 2].map(|k| down[k].down(&inv[k], l[k]))
    }

    /// Converts premultiplied pixels of any depth in place.
    pub fn premul(&self, d: Depth, px: &mut [u8]) {
        if d == Depth::U8 {
            return self.premul8(px);
        }
        d.map(px, |[r, g, b, a]| {
            if a <= 0.0 {
                return [0.0; 4];
            }
            let mut o = self.wide([r / a, g / a, b / a]);
            if d == Depth::U16 {
                o = o.map(|v| v.clamp(0.0, 1.0));
            }
            [o[0] * a, o[1] * a, o[2] * a, a]
        });
    }

    /// Changes nothing that 8 bit could show.
    pub fn is_identity(&self) -> bool {
        const S: [f32; 8] = [0.0, 0.03, 0.08, 0.2, 0.4, 0.6, 0.8, 1.0];
        self.a.space == Space::Rgb
            && self.b.space == Space::Rgb
            && S.iter().all(|&r| {
                S.iter().all(|&g| {
                    S.iter().all(|&b| {
                        let o = self.rgb([r, g, b]);
                        (o[0] - r).abs().max((o[1] - g).abs()).max((o[2] - b).abs()) < 0.6 / 255.0
                    })
                })
            })
    }

    /// Converts premultiplied RGBA in place, spread over the processor's cores for a big
    /// picture. The result is rounded once.
    pub fn premul8(&self, px: &mut [u8]) {
        self.convert8(px, false);
    }

    /// The same for pixels that are not premultiplied.
    pub(crate) fn straight8(&self, px: &mut [u8]) {
        self.convert8(px, true);
    }

    fn convert8(&self, px: &mut [u8], straight: bool) {
        in_parallel(px, 4, |px| {
            let mut last = ([0u8; 4], [0u8; 4]);
            for p in px.chunks_exact_mut(4) {
                let c = [p[0], p[1], p[2], p[3]];
                if c[3] == 0 {
                    continue;
                }
                if c != last.0 {
                    let a = c[3] as f32;
                    let o = if straight || c[3] == 255 {
                        self.rgb8([c[0], c[1], c[2]])
                    } else {
                        self.color([c[0] as f32 / a, c[1] as f32 / a, c[2] as f32 / a, 0.0].map(|v| v.min(1.0)))
                    };
                    let k = if straight { 255.0 } else { a };
                    let q = |v: f32| (v * k + 0.5) as u8;
                    last = (c, [q(o[0]), q(o[1]), q(o[2]), c[3]]);
                }
                p.copy_from_slice(&last.1);
            }
        });
    }
}

/// Tells which of a document's colours a proof profile cannot reproduce: sent there and
/// measured again, they come back as another colour.
pub struct Gamut {
    there: Transform,
    back: Side,
    /// Difference (Lab) that counts.
    limit: f32,
}

fn lab_diff(x: [f32; 3], y: [f32; 3]) -> f32 {
    (0..3).map(|k| (x[k] - y[k]).powi(2)).sum::<f32>().sqrt()
}

impl Gamut {
    pub fn new(doc: &Arc<Profile>, proof: &Arc<Profile>) -> Result<Gamut, String> {
        let there = Transform::new(doc, proof, Intent::Relative, false)?;
        let back = Side::source(proof, Intent::Relative)?;
        let mut limit = 1.0;
        if !matches!((&there.to, &back), (Side::Unmatrix(..), Side::Matrix(..))) {
            // Tables miss by themselves, old ones by a lot: what calm, printable colours
            // lose on a second trip does not count.
            let trip = |x| back.to_xyz(&proof.bytes, there.to.from_xyz(&proof.bytes, x));
            let mut own = 0.0;
            for i in 0..27 {
                let [l, a, b] = [i / 9, i / 3 % 3, i % 3].map(|v| v as f32 - 1.0);
                let once = trip(lab_to_xyz([55.0 + 20.0 * l, 15.0 * a, 15.0 * b]));
                own += lab_diff(xyz_to_lab(once), xyz_to_lab(trip(once))) / 27.0;
            }
            limit = 5.0 + own;
        }
        Ok(Gamut { there, back, limit })
    }

    /// Above 1 the colour is out of reach.
    pub fn error(&self, c: [f32; 3]) -> f32 {
        let (a, b) = (&self.there.a.bytes, &self.there.b.bytes);
        let want = self.there.from.to_xyz(a, [c[0], c[1], c[2], 0.0]);
        let got = self.back.to_xyz(b, self.there.to.from_xyz(b, want));
        lab_diff(xyz_to_lab(want), xyz_to_lab(got)) / self.limit
    }
}

/// Runs `f` over `data` cut into one piece per core (up to 8), whole items of `item`.
pub fn in_parallel<T: Send>(data: &mut [T], item: usize, f: impl Fn(&mut [T]) + Sync) {
    let n = data.len() / item.max(1);
    let cores = if n < 1 << 15 { 1 } else { std::thread::available_parallelism().map_or(1, |c| c.get()).min(8) };
    if cores == 1 {
        return f(data);
    }
    std::thread::scope(|s| {
        for part in data.chunks_mut(n.div_ceil(cores) * item) {
            s.spawn(|| f(part));
        }
    });
}

/// Converts premultiplied pixels from one document profile to another (None is sRGB), as
/// for a picture placed into a document. Leaves them alone when both mean the same.
pub fn convert_pixels(px: &mut [u8], d: Depth, from: &DocProfile, to: &DocProfile) -> Result<(), String> {
    if let Some(t) = between(from, to)? {
        t.premul(d, px);
    }
    Ok(())
}

/// The same for RGBA8 that is not premultiplied (the clipboard).
pub fn convert_straight(px: &mut [u8], from: &DocProfile, to: &DocProfile) -> Result<(), String> {
    if let Some(t) = between(from, to)? {
        t.convert8(px, true);
    }
    Ok(())
}

fn between(from: &DocProfile, to: &DocProfile) -> Result<Option<Transform>, String> {
    if from == to {
        return Ok(None);
    }
    let t = Transform::new(&or_srgb(from), &or_srgb(to), Intent::Relative, true)?;
    Ok((!t.is_identity()).then_some(t))
}

/// What the profile inside a picture file means for its pixels.
#[derive(Default)]
pub struct Embedded {
    pub profile: DocProfile,
    /// A grey picture's own curve: applied on loading, the picture is sRGB then.
    pub gray: Option<Transform>,
    pub note: Option<&'static str>,
}

impl Embedded {
    /// `gray`: the picture has no colour. No profile at all means sRGB.
    pub fn read(bytes: Option<Vec<u8>>, gray: bool) -> Embedded {
        let mut e = Embedded::default();
        let Some(bytes) = bytes.filter(|b| !b.is_empty()) else { return e };
        match Profile::for_document(bytes) {
            Ok(None) => {}
            Ok(Some(p)) => match p.space {
                Space::Rgb => e.profile = Some(p),
                Space::Gray if gray => e.gray = Transform::new(&p, &srgb(), Intent::Relative, true).ok(),
                Space::Gray => e.note = Some("its grey colour profile does not fit a colour picture, shown as sRGB"),
                Space::Cmyk => e.note = Some("CMYK colours converted without its profile"),
            },
            Err(_) => e.note = Some("its colour profile cannot be used, shown as sRGB"),
        }
        e
    }

    /// Brings a layer's premultiplied pixels to `profile` (only grey pictures need it).
    pub fn apply(&self, d: Depth, px: &mut [u8]) {
        if let Some(t) = &self.gray {
            t.premul(d, px);
        }
    }

    /// The same for a picture's only pixels; nothing is left to apply after it.
    pub fn apply_all(&mut self, d: Depth, px: &mut [u8]) {
        self.apply(d, px);
        self.gray = None;
    }
}

pub fn or_srgb(p: &DocProfile) -> Arc<Profile> {
    p.clone().unwrap_or_else(srgb)
}

pub fn name_of(p: &DocProfile) -> &str {
    p.as_ref().map_or("sRGB", |p| &p.name)
}

// ---------- the profiles fude makes itself ----------

/// The profiles offered without a file.
pub const BUILTIN: [&str; 3] = ["sRGB", "Display P3", "Adobe RGB (1998) compatible"];

/// Built-in profile `k` of `BUILTIN`, as a document holds it.
pub fn builtin(k: usize) -> DocProfile {
    static P3: OnceLock<Arc<Profile>> = OnceLock::new();
    static ADOBE: OnceLock<Arc<Profile>> = OnceLock::new();
    match k {
        1 => Some(P3.get_or_init(|| make(BUILTIN[1], [[0.51512, 0.2412, -0.00105], [0.29198, 0.69225, 0.04189], [0.1571, 0.06657, 0.78407]], None)).clone()),
        2 => Some(ADOBE.get_or_init(|| make(BUILTIN[2], [[0.60974, 0.31111, 0.01947], [0.20528, 0.62567, 0.06087], [0.14919, 0.06322, 0.74457]], Some(563))).clone()),
        _ => None,
    }
}

pub fn srgb() -> Arc<Profile> {
    static SRGB: OnceLock<Arc<Profile>> = OnceLock::new();
    SRGB.get_or_init(|| make(BUILTIN[0], [[0.43607, 0.22249, 0.01392], [0.38515, 0.71687, 0.09708], [0.14307, 0.06061, 0.7141]], None)).clone()
}

/// A version 4 display profile from D50 adapted colorants, with sRGB's curve or a gamma
/// in 1/256 steps.
fn make(name: &str, prim: [[f64; 3]; 3], gamma: Option<u16>) -> Arc<Profile> {
    let fx = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let text = |s: &str| {
        let u: Vec<u8> = s.encode_utf16().flat_map(|c| c.to_be_bytes()).collect();
        let mut t = b"mluc\0\0\0\0\0\0\0\x01\0\0\0\x0cenUS".to_vec();
        t.extend_from_slice(&(u.len() as u32).to_be_bytes());
        t.extend_from_slice(&28u32.to_be_bytes());
        t.extend(u);
        t
    };
    let xyz = |v: [f64; 3]| {
        let mut t = b"XYZ \0\0\0\0".to_vec();
        t.extend(v.iter().flat_map(|v| fx(*v)));
        t
    };
    let mut chad = b"sf32\0\0\0\0".to_vec();
    chad.extend([1.04788, 0.02292, -0.05022, 0.02959, 0.99048, -0.01707, -0.00925, 0.01508, 0.75168].iter().flat_map(|v| fx(*v)));
    let trc = match gamma {
        Some(g) => {
            let mut t = b"curv\0\0\0\0\0\0\0\x01".to_vec();
            t.extend(g.to_be_bytes());
            t
        }
        None => {
            let mut t = b"para\0\0\0\0\0\x03\0\0".to_vec();
            t.extend([2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045].iter().flat_map(|v| fx(*v)));
            t
        }
    };
    let tags: [([u8; 4], Vec<u8>); 10] = [
        (*b"desc", text(name)),
        (*b"cprt", text("CC0")),
        (*b"wtpt", xyz([0.9642, 1.0, 0.8249])),
        (*b"chad", chad),
        (*b"rXYZ", xyz(prim[0])),
        (*b"gXYZ", xyz(prim[1])),
        (*b"bXYZ", xyz(prim[2])),
        (*b"rTRC", trc.clone()),
        (*b"gTRC", trc.clone()),
        (*b"bTRC", trc),
    ];
    let bytes = assemble(b"mntr", b"RGB ", b"XYZ ", 4, &tags);
    let mut p = Profile::parse_raw(bytes).expect("fude's own profile reads");
    p.srgb = name == BUILTIN[0];
    Arc::new(p)
}

/// Header, tag table and tags; equal tags are stored once.
pub(crate) fn assemble(class: &[u8; 4], space: &[u8; 4], pcs: &[u8; 4], version: u8, tags: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut b = vec![0u8; 132 + 12 * tags.len()];
    b[8] = version;
    b[9] = if version == 4 { 0x30 } else { 0x20 };
    b[12..16].copy_from_slice(class);
    b[16..20].copy_from_slice(space);
    b[20..24].copy_from_slice(pcs);
    // Created 2026-01-01; the date is fixed so equal profiles have equal bytes.
    b[24..30].copy_from_slice(&[0x07, 0xea, 0, 1, 0, 1]);
    b[36..40].copy_from_slice(b"acsp");
    for (k, v) in [0x0000_f6d6u32, 0x0001_0000, 0x0000_d32d].iter().enumerate() {
        b[68 + 4 * k..72 + 4 * k].copy_from_slice(&v.to_be_bytes());
    }
    b[128..132].copy_from_slice(&(tags.len() as u32).to_be_bytes());
    let mut at: Vec<u32> = Vec::new();
    for (i, (sig, d)) in tags.iter().enumerate() {
        let off = match tags[..i].iter().position(|(_, o)| o == d) {
            Some(j) => at[j],
            None => {
                b.resize(b.len().next_multiple_of(4), 0);
                let o = b.len() as u32;
                b.extend_from_slice(d);
                o
            }
        };
        at.push(off);
        let e = 132 + 12 * i;
        b[e..e + 4].copy_from_slice(sig);
        b[e + 4..e + 8].copy_from_slice(&off.to_be_bytes());
        b[e + 8..e + 12].copy_from_slice(&(d.len() as u32).to_be_bytes());
    }
    b.resize(b.len().next_multiple_of(4), 0);
    let n = b.len() as u32;
    b[..4].copy_from_slice(&n.to_be_bytes());
    b
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn sides() -> &'static (Arc<Profile>, Side, Side) {
        static S: OnceLock<(Arc<Profile>, Side, Side)> = OnceLock::new();
        S.get_or_init(|| {
            let s = srgb();
            let (f, t) = (Side::source(&s, Intent::Relative).unwrap(), Side::target(&s, Intent::Relative).unwrap());
            (s, f, t)
        })
    }

    fn rgb_lab(c: [f32; 3]) -> [f32; 3] {
        let (s, f, _) = sides();
        xyz_to_lab(f.to_xyz(&s.bytes, [c[0], c[1], c[2], 0.0]))
    }

    fn lab_rgb(l: [f32; 3]) -> [f32; 3] {
        let (s, _, t) = sides();
        let o = t.from_xyz(&s.bytes, lab_to_xyz(l));
        [o[0], o[1], o[2]]
    }

    /// Ink on paper, simplified: paper is a warm white, black ink a dark grey.
    fn ink_lab(v: [f32; 4]) -> [f32; 3] {
        let l = rgb_lab([0, 1, 2].map(|k| (1.0 - 0.95 * v[k]) * (1.0 - 0.9 * v[3])));
        [l[0], l[1] * 0.8, l[2] * 0.8]
    }

    fn lab_ink(l: [f32; 3]) -> [f32; 4] {
        let c = lab_rgb([l[0], l[1] / 0.8, l[2] / 0.8]);
        let k = (1.0 - c[0].max(c[1]).max(c[2])) * 0.8;
        let i = |v: f32| ((1.0 - v / (1.0 - 0.9 * k)) / 0.95).clamp(0.0, 1.0);
        [i(c[0]), i(c[1]), i(c[2]), k]
    }

    /// All points of a grid, first input slowest.
    fn grid(n: usize, dims: u32, mut f: impl FnMut(&[f32])) {
        for i in 0..n.pow(dims) {
            let p: Vec<f32> = (0..dims).map(|d| (i / n.pow(dims - 1 - d) % n) as f32 / (n - 1) as f32).collect();
            f(&p);
        }
    }

    fn q16(v: f32) -> [u8; 2] {
        ((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes()
    }

    fn mft(two: bool, ni: usize, no: usize, g: usize, f: impl Fn(&[f32]) -> Vec<f32>) -> Vec<u8> {
        let mut t = if two { b"mft2".to_vec() } else { b"mft1".to_vec() };
        t.extend([0, 0, 0, 0, ni as u8, no as u8, g as u8, 0]);
        for i in 0..9 {
            t.extend((if i % 4 == 0 { 65536i32 } else { 0 }).to_be_bytes());
        }
        let put = |t: &mut Vec<u8>, v: f32| if two { t.extend(q16(v)) } else { t.push((v.clamp(0.0, 1.0) * 255.0).round() as u8) };
        let n = if two { 5 } else { 256 };
        if two {
            t.extend([0, 5, 0, 5]);
        }
        for _ in 0..ni * n {
            let i = (t.len() - if two { 52 } else { 48 }) / if two { 2 } else { 1 } % n;
            put(&mut t, i as f32 / (n - 1) as f32);
        }
        grid(g, ni as u32, |p| f(p).into_iter().for_each(|v| put(&mut t, v)));
        for _ in 0..no {
            // A bent output table, so mixing the two tables up would show.
            for i in 0..n {
                put(&mut t, i as f32 / (n - 1) as f32);
            }
        }
        t
    }

    /// mAB or mBA with every part: gamma curves, a matrix and a colour table.
    fn mab(to_pcs: bool, dev: usize, g: usize, f: impl Fn(&[f32]) -> Vec<f32>) -> Vec<u8> {
        let mut t = if to_pcs { b"mAB ".to_vec() } else { b"mBA ".to_vec() };
        let (ni, no) = if to_pcs { (dev, 3) } else { (3, dev) };
        t.extend([0, 0, 0, 0, ni as u8, no as u8, 0, 0]);
        t.resize(32, 0);
        let part = |t: &mut Vec<u8>, k: usize, d: Vec<u8>| {
            t.resize(t.len().next_multiple_of(4), 0);
            let o = t.len() as u32;
            t[k..k + 4].copy_from_slice(&o.to_be_bytes());
            t.extend(d);
        };
        let gamma = |g: f32, n: usize| -> Vec<u8> {
            (0..n)
                .flat_map(|_| {
                    let mut c = b"curv\0\0\0\0\0\0\0\x01".to_vec();
                    c.extend(((g * 256.0).round() as u16).to_be_bytes());
                    c.extend([0, 0]);
                    c
                })
                .collect()
        };
        part(&mut t, 12, gamma(1.0, 3));
        let m: Vec<u8> = [0.9, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.05, 0.95, 0.05, 0.0, 0.0].iter().flat_map(|v: &f64| ((v * 65536.0).round() as i32).to_be_bytes()).collect();
        part(&mut t, 16, m);
        part(&mut t, 20, gamma(1.0, 3));
        let mut c = vec![g as u8; ni];
        c.resize(16, 0);
        c.extend([2, 0, 0, 0]);
        grid(g, ni as u32, |p| f(p).into_iter().for_each(|v| c.extend(q16(v))));
        part(&mut t, 24, c);
        part(&mut t, 28, gamma(1.5, dev));
        t
    }

    fn tagged(class: &[u8; 4], space: &[u8; 4], version: u8, a: Vec<u8>, b: Vec<u8>) -> Vec<u8> {
        let wt: Vec<u8> = b"XYZ \0\0\0\0".iter().copied().chain([0.86f64, 0.89, 0.72].iter().flat_map(|v| ((v * 65536.0).round() as i32).to_be_bytes())).collect();
        let mut name = b"desc\0\0\0\0\0\0\0\x05Test\0".to_vec();
        name.resize(12 + 5 + 78, 0);
        assemble(class, space, b"Lab ", version, &[(*b"desc", name), (*b"cprt", b"text\0\0\0\0CC0\0".to_vec()), (*b"wtpt", wt), (*b"A2B0", a), (*b"B2A0", b)])
    }

    /// A grey profile with a plain gamma.
    pub(crate) fn gray(gamma: f64) -> Vec<u8> {
        let mut c = b"curv\0\0\0\0\0\0\0\x01".to_vec();
        c.extend_from_slice(&((gamma * 256.0).round() as u16).to_be_bytes());
        assemble(b"mntr", b"GRAY", b"XYZ ", 2, &[(*b"kTRC", c)])
    }

    /// A small printer profile with 16 bit version 2 tables.
    pub(crate) fn press_v2() -> Vec<u8> {
        let k = 65280.0 / 65535.0;
        let enc = |l: [f32; 3]| vec![l[0] / 100.0 * k, (l[1] + 128.0) / 255.0 * k, (l[2] + 128.0) / 255.0 * k];
        let dec = |p: &[f32]| [p[0] / k * 100.0, p[1] / k * 255.0 - 128.0, p[2] / k * 255.0 - 128.0];
        tagged(b"prtr", b"CMYK", 2, mft(true, 4, 3, 7, |p| enc(ink_lab([p[0], p[1], p[2], p[3]]))), mft(true, 3, 4, 17, |p| lab_ink(dec(p)).to_vec()))
    }

    pub(crate) fn press_v4() -> Vec<u8> {
        let enc = |l: [f32; 3]| vec![l[0] / 100.0, (l[1] + 128.0) / 255.0, (l[2] + 128.0) / 255.0];
        let dec = |p: &[f32]| [p[0] * 100.0, p[1] * 255.0 - 128.0, p[2] * 255.0 - 128.0];
        tagged(b"prtr", b"CMYK", 4, mab(true, 4, 6, |p| enc(ink_lab([p[0], p[1], p[2], p[3]]))), mab(false, 4, 11, |p| lab_ink(dec(p)).to_vec()))
    }

    fn table_rgb() -> Vec<u8> {
        let enc = |l: [f32; 3]| vec![l[0] / 100.0, (l[1] + 128.0) / 255.0, (l[2] + 128.0) / 255.0];
        let dec = |p: &[f32]| [p[0] * 100.0, p[1] * 255.0 - 128.0, p[2] * 255.0 - 128.0];
        tagged(b"mntr", b"RGB ", 2, mft(false, 3, 3, 9, |p| enc(rgb_lab([p[0], p[1], p[2]]))), mft(false, 3, 3, 13, |p| lab_rgb(dec(p)).to_vec()))
    }

    /// Every kind of profile against LittleCMS 2 (double precision, values cut to 0..1).
    /// `FUDE_ICC_DUMP=<folder>` writes the profiles, to work the references out again.
    /// Which of 8 x 8 x 8 colours are out of gamut, against those LittleCMS moves by more
    /// than 5 (tables) or 1 (matrices) in Lab.
    #[test]
    fn gamut_like_littlecms() {
        let press = Profile::parse(press_v2()).unwrap();
        for (a, p, bits) in [
            (srgb(), press, "3f8fffffffffffff7f838183f7ffffffff83818181c1e1ffff83818181c1c1e0ff8f8181c1c1c1e0ffff8181c1c1c1e0ffff81c1c1c1c0e0ffffffffffc5e1e0"),
            (builtin(1).unwrap(), srgb(), "01f1fffffffffffff18181ffffffffffff818181c1ffffffff818181c1c1c1ffff818181c1c1c1ffff8181c1c1c1c1ffffff81c1c1c1c1e0ffffffffffffffe0"),
        ] {
            let g = Gamut::new(&a, &p).unwrap();
            let (mut other, mut out) = (0, 0);
            for i in 0..512usize {
                let c = [i / 64, i / 8 % 8, i % 8].map(|v| v as f32 / 7.0);
                let theirs = bits.as_bytes()[i / 4] as char;
                let theirs = theirs.to_digit(16).unwrap() >> (3 - i % 4) & 1 == 1;
                let mine = g.error(c) > 1.0;
                other += (mine != theirs) as u32;
                out += mine as u32;
            }
            println!("{}: {out} out, {other} differ", p.name);
            assert!(other < 26, "{}: {other} of 512 differ", p.name);
        }
        let g = Gamut::new(&srgb(), &srgb()).unwrap();
        assert!(g.error([1.0, 0.0, 0.0]) < 0.5 && g.error([0.2, 0.9, 0.4]) < 0.5);
    }

    #[test]
    fn matches_littlecms() {
        let profile = |n: &str| match n {
            "srgb" => srgb().bytes.clone(),
            "p3" => builtin(1).unwrap().bytes.clone(),
            "adobe" => builtin(2).unwrap().bytes.clone(),
            "press2" => press_v2(),
            "press4" => press_v4(),
            _ => table_rgb(),
        };
        if let Ok(d) = std::env::var("FUDE_ICC_DUMP") {
            for n in ["srgb", "p3", "adobe", "press2", "press4", "table"] {
                std::fs::write(format!("{d}/{n}.icc"), profile(n)).unwrap();
            }
        }
        const RGB: [[f32; 4]; 7] = [[1.0, 1.0, 1.0, 0.0], [0.0; 4], [1.0, 0.0, 0.0, 0.0], [0.2, 0.5, 0.8, 0.0], [0.9, 0.6, 0.1, 0.0], [0.05, 0.03, 0.08, 0.0], [0.5, 0.5, 0.5, 0.0]];
        const INK: [[f32; 4]; 6] = [[0.0; 4], [1.0, 0.0, 0.0, 0.0], [0.0, 0.8, 0.9, 0.0], [0.3, 0.2, 0.2, 0.1], [0.6, 0.5, 0.4, 0.9], [0.0, 0.0, 0.0, 1.0]];
        #[rustfmt::skip]
        let refs: &[(&str, &str, usize, bool, &[[f32; 4]])] = &[
            ("srgb", "p3", 1, false, &[[1.0000, 0.9999, 1.0000, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [0.9175, 0.2002, 0.1385, 0.0000], [0.2833, 0.4934, 0.7773, 0.0000], [0.8566, 0.6131, 0.2365, 0.0000], [0.0467, 0.0307, 0.0768, 0.0000], [0.5000, 0.5000, 0.5001, 0.0000]]),
            ("p3", "srgb", 1, false, &[[0.9999, 1.0000, 0.9999, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [1.0000, 0.0000, 0.0000, 0.0000], [0.0000, 0.5082, 0.8241, 0.0000], [0.9513, 0.5828, 0.0000, 0.0000], [0.0539, 0.0291, 0.0834, 0.0000], [0.4999, 0.5000, 0.4999, 0.0000]]),
            ("srgb", "adobe", 1, false, &[[1.0000, 0.9999, 1.0000, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [0.8586, 0.0000, 0.0000, 0.0000], [0.3254, 0.4961, 0.7854, 0.0000], [0.8244, 0.5944, 0.1789, 0.0000], [0.0762, 0.0634, 0.1047, 0.0000], [0.4961, 0.4961, 0.4962, 0.0000]]),
            ("adobe", "srgb", 1, false, &[[0.9999, 1.0000, 0.9999, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [1.0000, 0.0003, 0.0002, 0.0000], [0.0000, 0.5040, 0.8146, 0.0000], [0.9909, 0.6057, 0.0000, 0.0000], [0.0226, 0.0058, 0.0509, 0.0000], [0.5039, 0.5040, 0.5039, 0.0000]]),
            ("srgb", "press2", 1, false, &[[0.0013, 0.0014, 0.0013, 0.0033], [0.9999, 1.0000, 1.0000, 0.8000], [0.0000, 1.0000, 1.0000, 0.0000], [0.9675, 0.4717, 0.0386, 0.0946], [0.0212, 0.4100, 1.0000, 0.0529], [0.8958, 0.9371, 0.8229, 0.7283], [0.2311, 0.2311, 0.2311, 0.3997]]),
            ("press2", "srgb", 1, false, &[[1.0000, 1.0000, 1.0000, 0.0000], [0.4198, 0.9820, 0.9787, 0.0000], [0.9258, 0.3455, 0.2372, 0.0000], [0.6673, 0.7349, 0.7343, 0.0000], [0.0902, 0.1018, 0.1201, 0.0000], [0.1000, 0.1000, 0.1000, 0.0000]]),
            ("press2", "srgb", 3, false, &[[0.9560, 0.9489, 0.9406, 0.0000], [0.4114, 0.9321, 0.9207, 0.0000], [0.8808, 0.3251, 0.2198, 0.0000], [0.6380, 0.6967, 0.6899, 0.0000], [0.0845, 0.0942, 0.1103, 0.0000], [0.0935, 0.0925, 0.0913, 0.0000]]),
            ("srgb", "press2", 3, false, &[[0.0090, 0.0000, 0.0000, 0.0000], [0.9999, 1.0000, 1.0000, 0.8000], [0.0000, 1.0000, 0.9996, 0.0000], [0.9485, 0.4609, 0.0222, 0.0562], [0.0118, 0.3891, 1.0000, 0.0300], [0.8894, 0.9318, 0.7992, 0.7200], [0.2247, 0.2160, 0.2076, 0.3720]]),
            ("srgb", "press4", 1, false, &[[0.0043, 0.0033, 0.0036, 0.0086], [0.8063, 0.8115, 0.8077, 0.6496], [0.0000, 1.0000, 0.9760, 0.0000], [0.8528, 0.3138, 0.0109, 0.0374], [0.0050, 0.2741, 0.9330, 0.0187], [0.7245, 0.7676, 0.6406, 0.5783], [0.1206, 0.1186, 0.1185, 0.2487]]),
            ("press4", "srgb", 1, false, &[[0.9434, 0.9435, 0.9434, 0.0000], [0.3537, 0.9358, 0.9435, 0.0000], [0.9179, 0.3909, 0.2628, 0.0000], [0.7920, 0.8452, 0.8454, 0.0000], [0.1653, 0.1837, 0.2040, 0.0000], [0.1324, 0.1324, 0.1324, 0.0000]]),
            ("table", "srgb", 1, false, &[[0.9999, 1.0000, 0.9999, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [0.9986, 0.0000, 0.0000, 0.0000], [0.2077, 0.5009, 0.8012, 0.0000], [0.9004, 0.6016, 0.1117, 0.0000], [0.0669, 0.0411, 0.0913, 0.0000], [0.4994, 0.4995, 0.4994, 0.0000]]),
            ("srgb", "table", 1, false, &[[0.9962, 0.9986, 0.9963, 0.0000], [0.0046, 0.0000, 0.0039, 0.0000], [0.9698, 0.0657, 0.0606, 0.0000], [0.2009, 0.5004, 0.8000, 0.0000], [0.8965, 0.5999, 0.1286, 0.0000], [0.0427, 0.0288, 0.0656, 0.0000], [0.5004, 0.5004, 0.5008, 0.0000]]),
            ("srgb", "press2", 1, true, &[[0.0013, 0.0014, 0.0013, 0.0033], [0.9701, 0.9701, 0.9701, 0.7902], [0.0000, 1.0000, 1.0000, 0.0000], [0.9640, 0.4707, 0.0386, 0.0945], [0.0212, 0.4092, 1.0000, 0.0530], [0.8781, 0.9143, 0.7990, 0.7205], [0.2304, 0.2304, 0.2305, 0.3990]]),
            ("press2", "srgb", 1, true, &[[1.0000, 1.0000, 1.0000, 0.0000], [0.4186, 0.9820, 0.9787, 0.0000], [0.9257, 0.3439, 0.2345, 0.0000], [0.6668, 0.7345, 0.7339, 0.0000], [0.0823, 0.0948, 0.1142, 0.0000], [0.0929, 0.0928, 0.0928, 0.0000]]),
            ("srgb", "press4", 1, true, &[[0.0043, 0.0033, 0.0036, 0.0086], [0.3008, 0.2971, 0.2972, 0.4284], [0.0002, 0.9150, 0.8159, 0.0006], [0.6953, 0.2660, 0.0115, 0.0384], [0.0048, 0.2404, 0.7955, 0.0179], [0.3012, 0.3025, 0.2788, 0.4131], [0.1003, 0.0985, 0.0984, 0.2188]]),
            ("press4", "srgb", 1, true, &[[0.9400, 0.9400, 0.9399, 0.0000], [0.2463, 0.9318, 0.9400, 0.0000], [0.9127, 0.3030, 0.0016, 0.0000], [0.7773, 0.8348, 0.8350, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000], [0.0000, 0.0000, 0.0000, 0.0000]]),
            ("srgb", "press4", 0, false, &[[0.0043, 0.0033, 0.0036, 0.0086], [0.7114, 0.7115, 0.7054, 0.6192], [0.0000, 1.0000, 0.9641, 0.0000], [0.8423, 0.3106, 0.0109, 0.0375], [0.0050, 0.2718, 0.9236, 0.0187], [0.6535, 0.6872, 0.5595, 0.5514], [0.1192, 0.1173, 0.1171, 0.2467]]),
        ];
        let mut bad = Vec::new();
        for &(a, b, i, bpc, want) in refs {
            let (pa, pb) = (Profile::parse(profile(a)).unwrap(), Profile::parse(profile(b)).unwrap());
            let t = Transform::new(&pa, &pb, Intent::ALL[i], bpc).unwrap();
            let input: &[[f32; 4]] = if pa.space == Space::Cmyk { &INK } else { &RGB };
            assert_eq!(input.len(), want.len());
            for (c, w) in input.iter().zip(want) {
                let g = t.color(*c).map(|v| v.clamp(0.0, 1.0));
                let d = (0..4).map(|k| (g[k] - w[k]).abs()).fold(0.0, f32::max);
                if d > 0.0015 {
                    bad.push(format!("{a} to {b}, intent {i}, bpc {bpc}: {c:?} gives {g:.4?}, want {w:?}"));
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
