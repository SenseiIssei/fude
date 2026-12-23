//! Adjustment layers in PSD files: fude's settings to and from Photoshop's tagged blocks
//! (levl, curv, hue2, brit, nvrt, post, grdm, blwh, blnc, phfl; thrs is read as a gradient map).
//! All numbers are big endian.

use crate::adjust::Adjust;

/// What a layer record said about being an adjustment layer.
pub enum Found {
    /// The settings, and what of them fude cannot show.
    Yes(Adjust, Option<&'static str>),
    /// An adjustment fude does not have, by its Photoshop name.
    Unknown(&'static str),
}

/// Photoshop's hue ranges (falloff start, start, end, falloff end) for reds to magentas.
const HUES: [[i16; 4]; 6] = [[315, 345, 15, 45], [15, 45, 75, 105], [75, 105, 135, 165], [135, 165, 195, 225], [195, 225, 255, 285], [255, 285, 315, 345]];

/// Black and white with these shares of red, yellow, green, cyan, blue and magenta is
/// exactly the brightness fude uses (0.3, 0.59, 0.11).
const LUMA_MIX: [(&[u8; 4], i32); 6] = [(b"Rd  ", 30), (b"Yllw", 89), (b"Grn ", 59), (b"Cyn ", 70), (b"Bl  ", 11), (b"Mgnt", 41)];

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
    /// A descriptor key: four letters, or a length and a longer name.
    fn key(&mut self, k: &[u8]) {
        self.u32(if k.len() == 4 { 0 } else { k.len() as u32 });
        self.raw(k);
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
                w.i16s(&r.map(f32::from));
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
            w.u32(16);
            w.u32(1);
            w.u16(0);
            w.key(b"null");
            w.u32(9);
            for (k, v) in LUMA_MIX {
                w.key(k);
                w.raw(b"long");
                w.u32(v as u32);
            }
            w.key(b"useTint");
            w.raw(b"bool\0");
            w.key(b"bwPresetKind");
            w.raw(b"long");
            w.u32(1);
            w.key(b"blackAndWhitePresetFileName");
            w.raw(b"TEXT");
            w.u32(1);
            w.u16(0);
            b"blwh"
        }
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
    if colorize {
        let [h, s, l] = tint;
        let mid = hsl(h / 360.0, s / 100.0, 0.5);
        let shade = |c: [f32; 3]| c.map(|v| if l > 0.0 { v + (1.0 - v) * l / 100.0 } else { v * (1.0 + l / 100.0) });
        let stops = vec![(0.0, shade([0.0; 3])), (0.5, shade(mid)), (1.0, shade([1.0; 3]))];
        return Some((Adjust::GradientMap { preset: 0, reverse: false, stops }, Some("colorize became a gradient map")));
    }
    let ranges = r.0.chunks_exact(14).take(6).any(|c| c[8..].iter().any(|&b| b != 0));
    let v = [main[0].clamp(-180.0, 180.0), main[1].clamp(-100.0, 100.0), main[2].clamp(-100.0, 100.0)];
    Some((Adjust::HueSat(v), ranges.then_some("hue settings for single colours left out")))
}

fn hsl(h: f32, s: f32, l: f32) -> [f32; 3] {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h.rem_euclid(1.0) * 12.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    })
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
        b"thrs" => {
            // Black below the value, white from it on.
            let t = R(d).u16()?.clamp(1, 255) as f32 / 255.0;
            let stops = vec![(0.0, [0.0; 3]), (t - 0.6 / 255.0, [0.0; 3]), (t - 0.4 / 255.0, [1.0; 3]), (1.0, [1.0; 3])];
            Some(Found::Yes(Adjust::GradientMap { preset: 0, reverse: false, stops }, Some("threshold became a gradient map")))
        }
        b"grdm" => ok(gradient(d), "gradient map"),
        b"blwh" => {
            let same = LUMA_MIX.iter().all(|(k, v)| long(d, k) == Some(*v));
            Some(Found::Yes(Adjust::BlackWhite, (!same).then_some("black and white uses fude's own mix")))
        }
        b"blnc" => ok(balance(d), "colour balance"),
        b"mixr" => Some(Found::Unknown("channel mixer")),
        b"selc" => Some(Found::Unknown("selective colour")),
        b"phfl" => ok(photo_filter(d), "photo filter"),
        b"expA" => Some(Found::Unknown("exposure")),
        b"vibA" => Some(Found::Unknown("vibrance")),
        b"clrL" => Some(Found::Unknown("colour lookup")),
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
        ] {
            assert_eq!(back(&a), a);
        }
        let a = Adjust::GradientMap { preset: 3, reverse: true, stops: vec![(0.0, [0.1, 0.2, 0.3]), (0.4, [1.0, 0.0, 0.5]), (1.0, [0.9, 0.8, 0.7])] };
        assert!(a.table_8().iter().zip(back(&a).table_8()).all(|(x, y)| x.abs_diff(y) <= 1));
    }

    #[test]
    fn sizes_match_the_format() {
        let len = |k| encode(&Adjust::new(k, [0.0; 3], [1.0; 3])).1.len();
        assert_eq!((len(0), len(2), len(3), len(4), len(5)), (292, 100, 8, 0, 4));
        assert_eq!((len(8), len(9)), (20, 20));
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
        let Some(Found::Yes(a, Some(_))) = decode(b"thrs", &[0, 128, 0, 0], false, None) else { panic!() };
        let t = a.table_8();
        assert_eq!((t[127 * 4], t[128 * 4]), (0, 255));
        for k in 0..crate::adjust::KINDS.len() {
            let (key, d) = encode(&Adjust::new(k, [0.0; 3], [1.0; 3]));
            for n in 0..d.len() {
                let _ = decode(key, &d[..n], false, None);
            }
        }
    }
}
