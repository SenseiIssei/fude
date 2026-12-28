//! Channels of more than 8 bits in files: Photoshop's packed planes (ZIP with prediction)
//! for 16 and 32 bit, which fude's own files use for float layers too, and the light
//! numbers a 32 bit PSD holds. One row at a time is in memory besides the packed result.

use std::io::Write;
use std::sync::Arc;

use crate::depth::Depth;
use crate::icc::{self, DocProfile, Intent, Light, Profile, Transform};

/// A row of Photoshop's prediction: every sample is the difference to the one before it.
/// Float rows are split into their four bytes first, the highest ones in front.
fn predict(row: &mut [u8], tmp: &mut Vec<u8>, bpc: usize) {
    match bpc {
        2 => {
            for i in (2..row.len()).step_by(2).rev() {
                let at = |i: usize| u16::from_be_bytes([row[i], row[i + 1]]);
                let v = at(i).wrapping_sub(at(i - 2));
                row[i..i + 2].copy_from_slice(&v.to_be_bytes());
            }
            return;
        }
        4 => {
            tmp.clear();
            tmp.extend_from_slice(row);
            let n = row.len() / 4;
            for (i, s) in tmp.chunks_exact(4).enumerate() {
                (0..4).for_each(|k| row[k * n + i] = s[k]);
            }
        }
        _ => {}
    }
    for i in (1..row.len()).rev() {
        row[i] = row[i].wrapping_sub(row[i - 1]);
    }
}

/// Undoes `predict` on one row.
pub fn unpredict(row: &mut [u8], tmp: &mut Vec<u8>, bpc: usize) {
    if bpc == 2 {
        let mut prev = 0u16;
        for s in row.chunks_exact_mut(2) {
            prev = prev.wrapping_add(u16::from_be_bytes([s[0], s[1]]));
            s.copy_from_slice(&prev.to_be_bytes());
        }
        return;
    }
    for i in 1..row.len() {
        row[i] = row[i].wrapping_add(row[i - 1]);
    }
    if bpc == 4 {
        tmp.clear();
        tmp.extend_from_slice(row);
        let n = row.len() / 4;
        for (i, s) in row.chunks_exact_mut(4).enumerate() {
            (0..4).for_each(|k| s[k] = tmp[k * n + i]);
        }
    }
}

/// Appends channel `ch` of a row of pixels as big-endian samples.
fn samples(d: Depth, line: &[u8], ch: usize, out: &mut Vec<u8>) {
    match d {
        Depth::U8 => out.extend(line.chunks_exact(4).map(|p| p[ch])),
        Depth::U16 => out.extend(line.chunks_exact(8).flat_map(|p| u16::from_ne_bytes([p[ch * 2], p[ch * 2 + 1]]).to_be_bytes())),
        Depth::F32 => out.extend(line.chunks_exact(16).flat_map(|p| f32::from_ne_bytes([p[ch * 4], p[ch * 4 + 1], p[ch * 4 + 2], p[ch * 4 + 3]]).to_be_bytes())),
    }
}

/// Packs rows with prediction into one zlib stream after `head`.
fn zip(head: &[u8], bpc: usize, rows: usize, mut row: impl FnMut(usize, &mut Vec<u8>)) -> Vec<u8> {
    use miniz_oxide::deflate::core::{compress_to_output, create_comp_flags_from_zip_params, CompressorOxide, TDEFLFlush, TDEFLStatus};
    let mut z = Box::new(CompressorOxide::new(create_comp_flags_from_zip_params(3, 1, 0)));
    let (mut out, mut line, mut tmp) = (head.to_vec(), Vec::new(), Vec::new());
    for y in 0..rows {
        line.clear();
        row(y, &mut line);
        predict(&mut line, &mut tmp, bpc);
        let mut left = &line[..];
        while !left.is_empty() {
            let (st, n) = compress_to_output(&mut z, left, TDEFLFlush::None, |b| {
                out.extend_from_slice(b);
                true
            });
            debug_assert!(st == TDEFLStatus::Okay);
            left = &left[n.max(1).min(left.len())..];
        }
    }
    compress_to_output(&mut z, &[], TDEFLFlush::Finish, |b| {
        out.extend_from_slice(b);
        true
    });
    out
}

/// The four channels of a picture `w` wide, each packed after `head`, side by side on
/// four threads.
pub fn pack(d: Depth, px: &[u8], w: usize, head: &[u8]) -> [Vec<u8>; 4] {
    let stride = w * d.bytes();
    let one = |ch: usize| zip(head, d.bytes() / 4, px.len() / stride, |y, out| samples(d, &px[y * stride..][..stride], ch, out));
    std::thread::scope(|s| [0, 1, 2, 3].map(|ch| s.spawn(move || one(ch))).map(|t| t.join().unwrap_or_default()))
}

/// A mask in a file of depth `d`.
pub fn pack_mask(d: Depth, m: &[u8], w: usize, head: &[u8]) -> Vec<u8> {
    zip(head, d.bytes() / 4, m.len() / w, |y, out| {
        for &v in &m[y * w..][..w] {
            if d == Depth::F32 {
                out.extend((v as f32 / 255.0).to_be_bytes());
            } else {
                out.extend([v, v]);
            }
        }
    })
}

/// The flattened picture at the end of a PSD, not packed.
pub fn write_raw(f: &mut impl Write, d: Depth, px: &[u8], w: usize) -> std::io::Result<()> {
    let mut row = Vec::new();
    for ch in 0..4 {
        for line in px.chunks_exact(w * d.bytes()) {
            row.clear();
            samples(d, line, ch, &mut row);
            f.write_all(&row)?;
        }
    }
    Ok(())
}

/// A mask behind it, as one more channel.
pub fn write_raw_mask(f: &mut impl Write, d: Depth, m: &[u8], w: usize) -> std::io::Result<()> {
    let mut row = Vec::new();
    for line in m.chunks_exact(w) {
        row.clear();
        for &v in line {
            match d {
                Depth::F32 => row.extend((v as f32 / 255.0).to_be_bytes()),
                Depth::U16 => row.extend([v, v]),
                Depth::U8 => row.push(v),
            }
        }
        f.write_all(&row)?;
    }
    Ok(())
}

// ---------- light ----------

/// How a document's float colours become the light numbers of a 32 bit PSD.
pub struct ToLight {
    /// First into sRGB, for profiles that are more than curves and a matrix.
    first: Option<Transform>,
    /// None: they are light already.
    light: Option<Light>,
    pub profile: Arc<Profile>,
}

impl ToLight {
    pub fn new(p: &DocProfile) -> Result<ToLight, String> {
        let p = icc::or_srgb(p);
        let (first, light) = match Light::of(&p) {
            Some(l) => (None, l),
            None => {
                let s = icc::srgb();
                (Some(Transform::new(&p, &s, Intent::Relative, true)?), Light::of(&s).ok_or("the colour profile cannot be used")?)
            }
        };
        if light.is_plain() {
            return Ok(ToLight { first, light: None, profile: p });
        }
        Ok(ToLight { first, profile: light.plain(), light: Some(light) })
    }

    /// Premultiplied float pixels become light that is not premultiplied.
    pub fn apply(&self, px: &mut [u8]) {
        Depth::F32.map(px, |[r, g, b, a]| {
            if a <= 0.0 {
                return [0.0; 4];
            }
            let mut c = [r / a, g / a, b / a];
            if let Some(t) = &self.first {
                c = t.wide(c);
            }
            if let Some(l) = &self.light {
                c = l.up(c);
            }
            [c[0], c[1], c[2], a]
        });
    }
}

/// The way back when a 32 bit PSD is opened: its light numbers get a curve made for
/// painting. None when the file's profile says its numbers are not light.
pub fn from_light(p: &DocProfile, named: bool) -> Option<(DocProfile, Light)> {
    let l = Light::of(&icc::or_srgb(p))?;
    if named && !l.is_plain() {
        return None;
    }
    let to = l.curved();
    Some((to.clone(), Light::of(&icc::or_srgb(&to))?))
}

/// Gives premultiplied light the curve of `l`.
pub fn curve(l: &Light, px: &mut [u8]) {
    Depth::F32.map(px, |[r, g, b, a]| {
        if a <= 0.0 {
            return [0.0; 4];
        }
        let c = l.down([r / a, g / a, b / a]);
        [c[0] * a, c[1] * a, c[2] * a, a]
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prediction_goes_both_ways() {
        // Photoshop's order for floats: all first bytes, then all second ones.
        let mut row: Vec<u8> = [1.0f32, 1.0, -2.0].iter().flat_map(|v| v.to_be_bytes()).collect();
        let was = row.clone();
        let mut tmp = Vec::new();
        predict(&mut row, &mut tmp, 4);
        assert_eq!(row, [0x3f, 0, 0x81, 0xc0, 0, 0x80, 0, 0, 0, 0, 0, 0]);
        unpredict(&mut row, &mut tmp, 4);
        assert_eq!(row, was);
        let mut row = [0x01u8, 0x00, 0x00, 0xff, 0x80, 0x00];
        predict(&mut row, &mut tmp, 2);
        assert_eq!(row, [0x01, 0x00, 0xff, 0xff, 0x7f, 0x01]);
        unpredict(&mut row, &mut tmp, 2);
        assert_eq!(row, [0x01, 0x00, 0x00, 0xff, 0x80, 0x00]);
    }

    #[test]
    fn light_is_exact_and_open_at_the_top() {
        let t = ToLight::new(&None).unwrap();
        let one = |v: [f32; 4]| v.iter().flat_map(|v| v.to_ne_bytes()).collect::<Vec<u8>>();
        // sRGB's own formula, also above white; the second pixel is half covered.
        let mut px = [one([0.5, 0.02, 2.0, 1.0]), one([0.25, 0.0, -0.25, 0.5])].concat();
        let was = px.clone();
        t.apply(&mut px);
        let f = |x: f64| ((x + 0.055) / 1.055).powf(2.4) as f32;
        let want = [[f(0.5), 0.02 / 12.92, f(2.0), 1.0], [f(0.5), 0.0, -f(0.5), 0.5]];
        for (p, w) in px.chunks_exact(16).zip(want) {
            let p = Depth::F32.get(p);
            assert!((0..4).all(|k| (p[k] - w[k]).abs() < 2e-4 * w[k].abs().max(1.0)), "{p:?} {w:?}");
        }
        assert!(Light::of(&t.profile).unwrap().is_plain());
        // And back: the file's profile is light, the document gets sRGB itself.
        Depth::F32.premultiply(&mut px);
        let (p, l) = from_light(&Some(t.profile.clone()), true).unwrap();
        assert!(p.is_none());
        curve(&l, &mut px);
        for (p, w) in px.chunks_exact(16).zip(was.chunks_exact(16)) {
            let (p, w) = (Depth::F32.get(p), Depth::F32.get(w));
            assert!((0..4).all(|k| (p[k] - w[k]).abs() < 1e-3), "{p:?} {w:?}");
        }
        assert!(from_light(&None, true).is_none(), "a profile with a curve is taken at its word");
        let p3 = icc::builtin(1);
        let l = ToLight::new(&p3).unwrap();
        assert!(from_light(&Some(l.profile), true).unwrap().0 == p3);
    }
}
