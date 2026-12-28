//! Adjustment layers in PSD files: fude's settings to and from Photoshop's tagged blocks
//! (levl, curv, hue2, brit, nvrt, post, grdm, blwh, blnc, phfl, thrs, expA, vibA, mixr, selc,
//! clrL). All numbers are big endian.

use std::sync::Arc;

use crate::adjust::Adjust;
use crate::descriptor;
use crate::rich::{hsl, Cube, HueRange, Rich, HUES, LUMA_MIX};

/// What a layer record said about being an adjustment layer.
pub enum Found {
    /// The settings, and what of them fude cannot show.
    Yes(Adjust, Option<&'static str>),
    /// An adjustment fude does not have, by its Photoshop name.
    Unknown(&'static str),
}

/// The shares of a black and white layer, in the order of `LUMA_MIX`.
const MIX_KEYS: [&[u8; 4]; 6] = [b"Rd  ", b"Yllw", b"Grn ", b"Cyn ", b"Bl  ", b"Mgnt"];

#[derive(Default)]
struct W(Vec<u8>);

impl W {
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u16s(&mut self, v: &[u16]) {
        v.iter().for_each(|&v| self.u16(v));
    }
    fn i16s(&mut self, v: &[f32]) {
        v.iter().for_each(|&v| self.raw(&(v.round() as i16).to_be_bytes()));
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn raw(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
}

/// Curve points as Photoshop holds them: 2 to 19 of them, (output, input) in whole steps.
fn curve_points(pts: &[[f32; 2]]) -> Vec<(u16, u16)> {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u16;
    let mut p: Vec<(u16, u16)> = pts.iter().map(|p| (q(p[1]), q(p[0]))).collect();
    if p.len() > 19 {
        let t = crate::raster::curve_table(pts);
        p = (0..19).map(|i| i * 255 / 18).map(|x| (q(t[x]), x as u16)).collect();
    }
    p.sort_by_key(|p| p.1);
    p.dedup_by_key(|p| p.1);
    if p.len() < 2 { vec![(0, 0), (255, 255)] } else { p }
}

fn black_white(mix: &[f32; 6], tint: Option<[f32; 3]>) -> Vec<u8> {
    let mut d = descriptor::W::default();
    d.u32(16);
    d.head("null", 9 + tint.is_some() as u32);
    for (k, v) in MIX_KEYS.iter().zip(mix) {
        d.long(&String::from_utf8_lossy(*k), v.round() as i32);
    }
    d.flag("useTint", tint.is_some());
    if let Some(c) = tint {
        d.item("tintColor", b"Objc");
        d.rgb(c);
    }
    d.long("bwPresetKind", 1);
    d.text("blackAndWhitePresetFileName", "");
    d.0
}

/// A colour lookup: the .cube file itself is inside. (Photoshop also keeps a profile it
/// makes from it, which this leaves out.)
fn lookup(c: Option<&Cube>) -> Vec<u8> {
    let mut d = descriptor::W::default();
    d.0.extend_from_slice(&1u16.to_be_bytes());
    d.u32(16);
    let Some(c) = c else {
        d.head("null", 0);
        return d.0;
    };
    let text = c.text();
    d.head("null", 8);
    d.choice("lookupType", "colorLookupType", "3DLUT");
    d.text("Nm  ", &c.name);
    d.flag("Dthr", true);
    d.choice("LUTFormat", "LUTFormatType", "LUTFormatCUBE");
    d.choice("dataOrder", "colorLookupOrder", "rgbOrder");
    d.choice("tableOrder", "colorLookupOrder", "bgrOrder");
    d.item("LUT3DFileData", b"tdta");
    d.u32(text.len() as u32);
    d.0.extend_from_slice(text.as_bytes());
    d.text("LUT3DFileName", &c.name);
    d.0
}

/// The tagged block for an adjustment: its key and data.
pub fn encode(a: &Adjust) -> (&'static [u8; 4], Vec<u8>) {
    let mut w = W::default();
    let key = match a {
        Adjust::Levels([lo, hi, gamma, olo, ohi]) => {
            w.u16(2);
            let lo = lo.round().clamp(0.0, 253.0) as u16;
            w.u16(lo);
            w.u16((hi.round().clamp(2.0, 255.0) as u16).max(lo + 2));
            w.u16(olo.round().clamp(0.0, 255.0) as u16);
            w.u16(ohi.round().clamp(0.0, 255.0) as u16);
            w.u16((gamma * 100.0).round().clamp(10.0, 999.0) as u16);
            // The channels, untouched, then two reserved sets.
            for k in 1..29 {
                w.u16s(if k < 27 { &[0, 255, 0, 255, 100] } else { &[0; 5] });
            }
            b"levl"
        }
        Adjust::Curves(c) => {
            let sets: Vec<_> = c.iter().map(|p| curve_points(p)).collect();
            let put = |w: &mut W, p: &[(u16, u16)]| {
                w.u16(p.len() as u16);
                p.iter().for_each(|&(o, i)| {
                    w.u16(o);
                    w.u16(i);
                });
            };
            w.raw(&[0]);
            w.u16(1);
            w.u32(0b1111); // master, red, green and blue follow
            sets.iter().for_each(|p| put(&mut w, p));
            w.raw(b"Crv ");
            w.u16(4);
            w.u32(4);
            for (k, p) in sets.iter().enumerate() {
                w.u16(k as u16);
                put(&mut w, p);
            }
            b"curv"
        }
        Adjust::HueSat(v) => {
            w.u16(2);
            w.raw(&[0, 0]);
            w.i16s(&[0.0, 25.0, 0.0]); // colorize, switched off
            w.i16s(v);
            for r in HUES {
                w.i16s(&r);
                w.i16s(&[0.0; 3]);
            }
            b"hue2"
        }
        Adjust::BrightContrast(v) => {
            w.i16s(v);
            w.u16(127);
            w.u16(0);
            b"brit"
        }
        Adjust::Invert => b"nvrt",
        Adjust::Posterize(n) => {
            w.u16(n.round().clamp(2.0, 255.0) as u16);
            w.u16(0);
            b"post"
        }
        Adjust::GradientMap { reverse, stops, .. } => {
            w.u16(1);
            w.raw(&[*reverse as u8, 0]);
            let name = "fude\0";
            w.u32(name.len() as u32);
            name.encode_utf16().for_each(|c| w.u16(c));
            let mut stops = stops.clone();
            stops.sort_by(|a, b| a.0.total_cmp(&b.0));
            if stops.len() < 2 {
                let c = stops.first().map_or([0.0; 3], |s| s.1);
                stops = vec![(0.0, c), (1.0, c)];
            }
            w.u16(stops.len() as u16);
            for (t, c) in &stops {
                w.u32((t.clamp(0.0, 1.0) * 4096.0).round() as u32);
                w.u32(50);
                w.u16(0); // RGB
                w.u16s(&c.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16));
                w.u32(0);
            }
            w.u16(2); // opaque from end to end
            for t in [0, 4096] {
                w.u32(t);
                w.u32(50);
                w.u16(100);
            }
            w.u16s(&[2, 4096, 32, 0]); // expansion, smoothness, length, solid
            w.u32(0);
            w.u16s(&[0, 0]);
            w.u32(2048);
            w.u16(3);
            w.raw(&[0; 8]);
            w.u16s(&[32768u16, 32768, 32768, 32768]);
            w.u16(0);
            b"grdm"
        }
        Adjust::BlackWhite => {
            w.0 = black_white(&LUMA_MIX, None);
            b"blwh"
        }
        // Never asked for (io.rs leaves these layers out): one that does nothing.
        Adjust::Fx(_) => return encode(&Adjust::BrightContrast([0.0; 2])),
        Adjust::Threshold(t) => {
            w.u16(t.round().clamp(1.0, 255.0) as u16);
            w.u16(0);
            b"thrs"
        }
        Adjust::Rich(r) => match &**r {
            Rich::Exposure(v) => {
                w.u16(1);
                v.iter().for_each(|v| w.raw(&v.to_be_bytes()));
                b"expA"
            }
            Rich::Vibrance([v, s]) => {
                let mut d = descriptor::W::default();
                d.u32(16);
                d.head("null", 2);
                d.long("vibrance", v.round() as i32);
                d.long("Strt", s.round() as i32);
                w.0 = d.0;
                b"vibA"
            }
            Rich::Mixer { rows, mono } => {
                w.u16s(&[1, *mono as u16]);
                // Grey is a set of its own, the first one when it is the only one.
                for r in if *mono { [rows[0], [0.0; 4], [0.0; 4], [0.0; 4]] } else { [rows[0], rows[1], rows[2], [40.0, 40.0, 20.0, 0.0]] } {
                    w.i16s(&[r[0], r[1], r[2], 0.0, r[3]]);
                }
                b"mixr"
            }
            Rich::Selective { v, absolute } => {
                w.u16s(&[1, *absolute as u16]);
                w.raw(&[0; 8]);
                v.iter().for_each(|r| w.i16s(r));
                b"selc"
            }
            Rich::BlackWhite { mix, tint } => {
                w.0 = black_white(mix, *tint);
                b"blwh"
            }
            Rich::Hue { all, colorize, tint, ranges } => {
                w.u16(2);
                w.raw(&[*colorize as u8, 0]);
                w.i16s(tint);
                w.i16s(all);
                for r in ranges {
                    w.i16s(&r.at);
                    w.i16s(&r.v);
                }
                b"hue2"
            }
            Rich::Lookup(c) => {
                w.0 = lookup(c.as_deref());
                b"clrL"
            }
        },
        Adjust::ColourBalance { v, keep } => {
            w.i16s(v);
            w.raw(&[*keep as u8, 0]);
            b"blnc"
        }
        Adjust::PhotoFilter { color, density, keep } => {
            w.u16(2);
            w.u16(0); // RGB
            w.u16s(&color.map(|v| (v.clamp(0.0, 1.0) * 65535.0).round() as u16));
            w.u16(0);
            w.u32(density.round().clamp(0.0, 100.0) as u32);
            w.raw(&[*keep as u8]);
            b"phfl"
        }
    };
    let mut out = w.0;
    out.resize(out.len().next_multiple_of(4), 0);
    (key, out)
}

/// Bounds checked reading; None ends the attempt.
struct R<'a>(&'a [u8]);

impl<'a> R<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Option<f32> {
        self.u16().map(|v| v as i16 as f32)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// A whole number in a descriptor, by its four letter key.
fn long(d: &[u8], key: &[u8; 4]) -> Option<i32> {
    let i = d.windows(8).position(|w| &w[..4] == key && &w[4..] == b"long")?;
    R(d.get(i + 8..)?).u32().map(|v| v as i32)
}

fn line() -> Vec<[f32; 2]> {
    vec![[0.0, 0.0], [1.0, 1.0]]
}

fn levels(d: &[u8], gray: bool) -> Option<Adjust> {
    let mut r = R(d);
    r.u16()?;
    let mut sets = [[0.0f32; 5]; 4];
    for s in &mut sets {
        let v = [r.u16()?, r.u16()?, r.u16()?, r.u16()?, r.u16()?].map(|v| v as f32);
        *s = [v[0], v[1], v[4].clamp(1.0, 999.0) / 100.0, v[2], v[3]];
    }
    let flat = [0.0, 255.0, 1.0, 0.0, 255.0];
    if gray || sets[1..].iter().all(|s| *s == flat) {
        return Some(Adjust::Levels(sets[0]));
    }
    // Channels of their own: fude's levels have none, its curves do.
    let curve = |s: [f32; 5]| {
        if s == flat {
            return line();
        }
        let [lo, hi, gamma, olo, ohi] = s;
        // Closer together at the dark end, where a gamma bends most.
        (0..=16)
            .map(|k| (k as f32 / 16.0).powi(2))
            .map(|t| [(lo + (hi - lo).max(1.0) * t).min(255.0) / 255.0, (olo + (ohi - olo) * t.powf(1.0 / gamma)) / 255.0])
            .collect()
    };
    Some(Adjust::Curves(Box::new(sets.map(curve))))
}

fn curves(d: &[u8], gray: bool) -> Option<Adjust> {
    let mut r = R(d);
    let map = r.u8()? != 0;
    let version = r.u16()?;
    let which = r.u32()?;
    let read = |r: &mut R| -> Option<Vec<[f32; 2]>> {
        if map {
            let t = r.take(256)?;
            return Some((0..=51).map(|i| i * 5).map(|x| [x as f32 / 255.0, t[x] as f32 / 255.0]).collect());
        }
        let n = r.u16()?;
        (0..n).map(|_| Some([r.u16()?, r.u16()?]).map(|[o, i]| [i.min(255) as f32 / 255.0, o.min(255) as f32 / 255.0])).collect()
    };
    let mut c = [line(), line(), line(), line()];
    if version == 1 {
        for ch in (0..32).filter(|ch| which >> ch & 1 == 1) {
            let p = read(&mut r)?;
            if ch < if gray { 1 } else { 4 } {
                c[ch] = p;
            }
        }
    } else {
        for ch in 0..which.min(64) as usize {
            let p = read(&mut r)?;
            if ch < if gray { 1 } else { 4 } {
                c[ch] = p;
            }
        }
    }
    // Newer files repeat them with the channel written next to each.
    if r.take(4) == Some(b"Crv ") {
        r.u16()?;
        for _ in 0..r.u32()?.min(64) {
            let (Some(ch), Some(p)) = (r.u16(), read(&mut r)) else { break };
            if (ch as usize) < if gray { 1 } else { 4 } {
                c[ch as usize] = p;
            }
        }
    }
    Some(Adjust::Curves(Box::new(c)))
}

fn hue(d: &[u8]) -> Option<(Adjust, Option<&'static str>)> {
    let mut r = R(d);
    r.u16()?;
    let colorize = r.u8()? != 0;
    r.u8()?;
    let mut three = || Some([r.i16()?, r.i16()?, r.i16()?]);
    let (tint, main) = (three()?, three()?);
    let three = |v: [f32; 3]| [v[0].clamp(-360.0, 360.0), v[1].clamp(-100.0, 100.0), v[2].clamp(-100.0, 100.0)];
    let mut ranges = HUES.map(|at| HueRange { at, v: [0.0; 3] });
    // A file may end before the ranges: then they are not used.
    for g in &mut ranges {
        let (Some(a), Some(b), Some(c), Some(d)) = (r.i16(), r.i16(), r.i16(), r.i16()) else { break };
        let (Some(h), Some(s), Some(l)) = (r.i16(), r.i16(), r.i16()) else { break };
        *g = HueRange { at: [a, b, c, d].map(|v| v.rem_euclid(360.0)), v: three([h, s, l]) };
    }
    let main = three(main);
    let mut a = Rich::Hue { all: [main[0].clamp(-180.0, 180.0), main[1], main[2]], colorize, tint: three(tint), ranges };
    // What colorize keeps for later does not matter while it is off.
    if let (Adjust::HueSat(_), Rich::Hue { tint, .. }) = (a.clone().simple(), &mut a) {
        *tint = [0.0, 25.0, 0.0];
    }
    Some((a.simple(), None))
}

fn exposure(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    r.u16()?;
    let mut f = || r.u32().map(f32::from_bits).filter(|v| v.is_finite());
    Some(Adjust::Rich(Box::new(Rich::Exposure([f()?.clamp(-20.0, 20.0), f()?.clamp(-0.5, 0.5), f()?.clamp(0.01, 9.99)]))))
}

/// The descriptor of a block that starts with its version.
fn object(d: &[u8]) -> Option<descriptor::Val> {
    let mut r = descriptor::R(d);
    r.u32()?;
    r.object(0)
}

fn vibrance(d: &[u8]) -> Option<Adjust> {
    let v = object(d)?;
    let get = |k| v.num(k).unwrap_or(0.0).clamp(-100.0, 100.0);
    Some(Adjust::Rich(Box::new(Rich::Vibrance([get("vibrance"), get("Strt")]))))
}

fn mixer(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    r.u16()?;
    let mono = r.u16()? != 0;
    let mut rows = [[100.0, 0.0, 0.0, 0.0], [0.0, 100.0, 0.0, 0.0], [0.0, 0.0, 100.0, 0.0]];
    for row in rows.iter_mut().take(if mono { 1 } else { 3 }) {
        let v = [r.i16()?, r.i16()?, r.i16()?, r.i16()?, r.i16()?];
        *row = [v[0], v[1], v[2], v[4]].map(|v| v.clamp(-200.0, 200.0));
    }
    Some(Adjust::Rich(Box::new(Rich::Mixer { rows, mono })))
}

fn selective(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    r.u16()?;
    let absolute = r.u16()? != 0;
    r.take(8)?;
    let mut v = [[0.0; 4]; 9];
    for x in v.as_flattened_mut() {
        *x = r.i16()?.clamp(-100.0, 100.0);
    }
    Some(Adjust::Rich(Box::new(Rich::Selective { v, absolute })))
}

fn read_black_white(d: &[u8]) -> Option<Adjust> {
    let v = object(d)?;
    let mut mix = LUMA_MIX;
    for (k, x) in MIX_KEYS.iter().zip(&mut mix) {
        *x = v.num(&String::from_utf8_lossy(*k))?.clamp(-300.0, 300.0);
    }
    let tint = v.get("tintColor").filter(|_| v.flag("useTint") == Some(true)).and_then(descriptor::rgb);
    Some(Rich::BlackWhite { mix, tint }.simple())
}

fn read_lookup(d: &[u8]) -> Option<Adjust> {
    let find = |key: &[u8]| {
        let i = d.windows(key.len()).position(|w| w == key)?;
        let mut r = R(&d[i + key.len()..]);
        let n = r.u32()? as usize;
        r.take(n)
    };
    // Only .cube files; the others Photoshop takes (3DL, LOOK, profiles) have forms of their own.
    let text = find(b"LUT3DFileDatatdta")?;
    let name = object(d.get(2..)?).and_then(|_| {
        let i = d.windows(8).position(|w| w == b"Nm  TEXT")?;
        let mut r = R(&d[i + 8..]);
        let n = r.u32()? as usize;
        let s: Vec<u16> = r.take(n.checked_mul(2)?)?.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).take_while(|&c| c != 0).collect();
        Some(String::from_utf16_lossy(&s))
    });
    let c = Cube::read(&name.unwrap_or_else(|| "Colour lookup".into()), text).ok()?;
    Some(Adjust::Rich(Box::new(Rich::Lookup(Some(Arc::new(c))))))
}

/// A colour as Photoshop's files hold it: the number of its colour space, then four values.
fn colour(space: u16, raw: [u16; 4]) -> [f32; 3] {
    let v = raw.map(|v| v as f32 / 65535.0);
    match space {
        1 => {
            let (h, s, b) = (v[0], v[1], v[2]);
            let l = b * (1.0 - s / 2.0);
            hsl(h, if l <= 0.0 || l >= 1.0 { 0.0 } else { (b - l) / l.min(1.0 - l) }, l)
        }
        // Ink the other way round: full is none.
        2 => [v[0] * v[3], v[1] * v[3], v[2] * v[3]],
        7 => {
            let [x, y, z] = crate::icc::lab_to_xyz([raw[0], raw[1], raw[2]].map(|v| v as i16 as f32 / 100.0));
            // From the D50 white of Lab to sRGB.
            [
                3.133_856 * x - 1.616_867 * y - 0.490_615 * z,
                -0.978_768 * x + 1.916_142 * y + 0.033_454 * z,
                0.071_945 * x - 0.228_991 * y + 1.405_243 * z,
            ]
            .map(|v| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 })
        }
        8 => [1.0 - v[0] * 6.5535; 3],
        _ => [v[0], v[1], v[2]],
    }
    .map(|v| v.clamp(0.0, 1.0))
}

fn balance(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    let mut v = [0.0; 9];
    for x in &mut v {
        *x = r.i16()?.clamp(-100.0, 100.0);
    }
    Some(Adjust::ColourBalance { v, keep: r.u8()? != 0 })
}

fn photo_filter(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    // Version 3 holds its colour in a way no source explains.
    if r.u16()? != 2 {
        return None;
    }
    let color = colour(r.u16()?, [r.u16()?, r.u16()?, r.u16()?, r.u16()?]);
    Some(Adjust::PhotoFilter { color, density: (r.u32()? as f32).clamp(0.0, 100.0), keep: r.u8()? != 0 })
}

fn gradient(d: &[u8]) -> Option<Adjust> {
    let mut r = R(d);
    let version = r.u16()?;
    let reverse = r.u8()? != 0;
    r.u8()?;
    if version == 3 {
        r.take(4)?;
    }
    let n = r.u32()? as usize;
    r.take(n.checked_mul(2)?)?;
    let count = r.u16()?;
    let mut stops: Vec<(f32, [f32; 3])> = Vec::new();
    let mut middle = 50.0;
    for _ in 0..count.min(64) {
        let t = (r.u32()? as f32 / 4096.0).min(1.0);
        let mid = r.u32()? as f32;
        let mode = r.u16()?;
        let c = colour(mode, [r.u16()?, r.u16()?, r.u16()?, r.u16()?]);
        r.u16()?;
        // A midpoint off the middle is a stop with the mixed colour there.
        if let Some(&(t0, c0)) = stops.last().filter(|_| middle != 50.0) {
            stops.push((t0 + (t - t0) * middle / 100.0, std::array::from_fn(|k| (c0[k] + c[k]) / 2.0)));
        }
        stops.push((t, c));
        middle = mid.clamp(0.0, 100.0);
    }
    stops.truncate(64);
    (!stops.is_empty()).then_some(Adjust::GradientMap { preset: 0, reverse, stops })
}

/// Reads one tagged block of a layer record. None: not an adjustment. `before` is what
/// earlier blocks of the same record gave (newer files say brightness twice).
pub fn decode(key: &[u8; 4], d: &[u8], gray: bool, before: Option<&Found>) -> Option<Found> {
    let ok = |a: Option<Adjust>, name| Some(a.map_or(Found::Unknown(name), |a| Found::Yes(a, None)));
    match key {
        b"levl" => ok(levels(d, gray), "levels"),
        b"curv" => ok(curves(d, gray), "curves"),
        b"hue2" => Some(hue(d).map_or(Found::Unknown("hue / saturation"), |(a, n)| Found::Yes(a, n))),
        b"brit" => {
            let mut r = R(d);
            let (b, c) = (r.i16()?, r.i16()?);
            Some(Found::Yes(Adjust::BrightContrast([b.clamp(-100.0, 100.0), c.clamp(-100.0, 100.0)]), None))
        }
        // Today's brightness goes to 150 and works a little differently; its numbers are
        // only here, the old block next to it is empty.
        b"CgEd" if matches!(before, Some(Found::Yes(Adjust::BrightContrast(_), _))) => {
            let (b, c) = (long(d, b"Brgh")?, long(d, b"Cntr")?);
            Some(Found::Yes(Adjust::BrightContrast([b as f32, c as f32].map(|v| v.clamp(-100.0, 100.0))), None))
        }
        b"nvrt" => Some(Found::Yes(Adjust::Invert, None)),
        b"post" => ok(R(d).u16().map(|n| Adjust::Posterize((n as f32).clamp(2.0, 255.0))), "posterize"),
        b"thrs" => ok(R(d).u16().map(|t| Adjust::Threshold(t.clamp(1, 255) as f32)), "threshold"),
        b"grdm" => ok(gradient(d), "gradient map"),
        b"blwh" => ok(read_black_white(d), "black and white"),
        b"blnc" => ok(balance(d), "colour balance"),
        b"mixr" => ok(mixer(d), "channel mixer"),
        b"selc" => ok(selective(d), "selective colour"),
        b"phfl" => ok(photo_filter(d), "photo filter"),
        b"expA" => ok(exposure(d), "exposure"),
        b"vibA" => ok(vibrance(d), "vibrance"),
        b"clrL" => ok(read_lookup(d), "colour lookup"),
        b"hue " => Some(Found::Unknown("old hue / saturation")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn back(a: &Adjust) -> Adjust {
        let (key, d) = encode(a);
        assert_eq!(d.len() % 4, 0);
        match decode(key, &d, false, None) {
            Some(Found::Yes(a, None)) => a,
            _ => panic!("{} did not come back", a.name()),
        }
    }

    #[test]
    fn every_kind_comes_back() {
        let p = |v: &[[u8; 2]]| v.iter().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0]).collect::<Vec<_>>();
        for a in [
            Adjust::Levels([12.0, 230.0, 1.37, 5.0, 250.0]),
            Adjust::Curves(Box::new([p(&[[0, 0], [60, 90], [255, 240]]), p(&[[0, 20], [255, 255]]), line(), p(&[[10, 0], [128, 128], [200, 255]])])),
            Adjust::HueSat([-40.0, 25.0, 10.0]),
            Adjust::BrightContrast([20.0, -35.0]),
            Adjust::Invert,
            Adjust::Posterize(5.0),
            Adjust::BlackWhite,
            Adjust::ColourBalance { v: [-4.0, 2.0, -5.0, 10.0, 4.0, -9.0, 100.0, -100.0, 0.0], keep: false },
            Adjust::PhotoFilter { color: [1.0, 0.2, 0.0], density: 25.0, keep: true },
            Adjust::Threshold(100.0),
        ] {
            assert_eq!(back(&a), a);
        }
        for r in crate::rich::samples().into_iter().filter(|r| *r != Rich::Lookup(None)) {
            // The rows a grey mixer does not use are not in the file, nor is a tint finer than 8 bit.
            let mut a = Adjust::Rich(Box::new(r));
            if let Adjust::Rich(r) = &mut a {
                if let Rich::BlackWhite { tint: Some(c), .. } = &mut **r {
                    *c = c.map(|v| (v * 255.0).round() / 255.0);
                }
            }
            assert_eq!(back(&a), a);
        }
        let a = Adjust::GradientMap { preset: 3, reverse: true, stops: vec![(0.0, [0.1, 0.2, 0.3]), (0.4, [1.0, 0.0, 0.5]), (1.0, [0.9, 0.8, 0.7])] };
        assert!(a.table_8().iter().zip(back(&a).table_8()).all(|(x, y)| x.abs_diff(y) <= 1));
    }

    #[test]
    fn sizes_match_the_format() {
        let len = |k| encode(&Adjust::new(k, [0.0; 3], [1.0; 3])).1.len();
        assert_eq!((len(0), len(2), len(3), len(4), len(5)), (292, 100, 8, 0, 4));
        assert_eq!((len(8), len(9), len(10), len(11), len(13), len(14)), (20, 20, 4, 16, 44, 84));
        // Two colour stops of 20 bytes, two opacity stops of 10.
        assert_eq!(len(6), (4 + 4 + 10 + 2 + 40 + 2 + 20 + 6 + 32 + 2usize).next_multiple_of(4));
    }

    #[test]
    fn levels_per_channel_become_curves() {
        let (_, mut d) = encode(&Adjust::Levels([10.0, 240.0, 1.2, 0.0, 255.0]));
        // Red: input 30 to 200, gamma 0.6, output 20 to 220.
        for (i, v) in [30u16, 200, 20, 220, 60].into_iter().enumerate() {
            d[12 + i * 2..14 + i * 2].copy_from_slice(&v.to_be_bytes());
        }
        let Some(Found::Yes(a @ Adjust::Curves(_), None)) = decode(b"levl", &d, false, None) else { panic!() };
        let id: [f32; 256] = std::array::from_fn(|i| i as f32 / 255.0);
        let want = crate::depth::Depth::U8.pack(&crate::raster::pack_lut(&crate::raster::levels_table([10.0, 240.0, 1.2, 0.0, 255.0]), [&crate::raster::levels_table([30.0, 200.0, 0.6, 20.0, 220.0]), &id, &id], false));
        let off = a.table_8().iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(off <= 4, "off by {off}");
    }

    /// Photoshop's own "Warming Filter (85)": its colour is written in Lab.
    #[test]
    fn photo_filter_from_photoshop() {
        let mut w = W::default();
        w.u16s(&[2, 7, 6706, 3200, 12000, 0]);
        w.u32(25);
        w.raw(&[1, 0, 0, 0]);
        let Some(Found::Yes(Adjust::PhotoFilter { color, density, keep }, None)) = decode(b"phfl", &w.0, false, None) else { panic!() };
        let c = color.map(|v| (v * 255.0).round() as i32);
        assert!((0..3).all(|k| (c[k] - [236, 138, 0][k]).abs() <= 2), "{c:?}");
        assert_eq!((density, keep), (25.0, true));
        w.0[1] = 3;
        assert!(matches!(decode(b"phfl", &w.0, false, None), Some(Found::Unknown("photo filter"))));
    }

    #[test]
    fn threshold_and_damage() {
        let Some(Found::Yes(a, None)) = decode(b"thrs", &[0, 128, 0, 0], false, None) else { panic!() };
        let t = a.table_8();
        assert_eq!((t[127 * 4], t[128 * 4]), (0, 255));
        let all = (0..crate::adjust::KINDS.len()).map(|k| Adjust::new(k, [0.0; 3], [1.0; 3]));
        for a in all.chain(crate::rich::samples().into_iter().map(|r| Adjust::Rich(Box::new(r)))) {
            let (key, d) = encode(&a);
            for n in 0..d.len() {
                let _ = decode(key, &d[..n], false, None);
            }
        }
    }
}
