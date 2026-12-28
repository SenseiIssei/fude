//! Smart objects of a PSD file. A layer names the file it shows and says where it goes
//! ("SoLd", in older files only "PlLd"); the files themselves are in one block behind all
//! layers ("lnk2"). What fude cannot show the same way stays the pixels it is.

use std::sync::Arc;

use crate::canvas::{apply3, homography};
use crate::descriptor::{R, Val, W};
use crate::extras::Extras;
use crate::io::LayerData;
use crate::object::{self, Contents};
use crate::source::{FileLayer, Source};

const PIXELS: &str = "smart objects of a kind fude cannot edit (kept as pixels)";

/// An object's id the way Photoshop writes one.
fn uuid(id: u64) -> String {
    format!("{:08x}-{:04x}-11ee-8000-{:012x}", id >> 32, id >> 16 & 0xffff, id & 0xffff_ffff_ffff)
}

/// A number for any id text: the one it was made from, or a hash.
fn number(s: &str) -> u64 {
    if let [a, b, "11ee", "8000", c] = s.split('-').collect::<Vec<_>>()[..] {
        if let (Ok(a), Ok(b), Ok(c)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16), u64::from_str_radix(c, 16)) {
            let id = a << 32 | c & 0xffff_ffff;
            if c >> 32 == a & 0xffff && id >> 16 & 0xffff == b {
                return id;
            }
        }
    }
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

fn pascal(o: &mut Vec<u8>, s: &str) {
    o.push(s.len() as u8);
    o.extend_from_slice(s.as_bytes());
}

fn doubles(w: &mut W, k: &str, v: &[f64]) {
    w.item(k, b"VlLs");
    w.u32(v.len() as u32);
    for v in v {
        w.0.extend_from_slice(b"doub");
        w.0.extend_from_slice(&v.to_be_bytes());
    }
}

/// How the contents are bent: not at all, or by 4 x 4 points given in the contents' own
/// pixels.
fn warp(w: &mut W, size: [f64; 2], mesh: Option<&[[f64; 2]]>) {
    w.head("warp", if mesh.is_some() { 9 } else { 8 });
    w.choice("warpStyle", "warpStyle", if mesh.is_some() { "warpCustom" } else { "warpNone" });
    for k in ["warpValue", "warpPerspective", "warpPerspectiveOther"] {
        w.number(k, 0.0);
    }
    w.choice("warpRotate", "Ornt", "Hrzn");
    w.item("bounds", b"Objc");
    w.head("classFloatRect", 4);
    for (k, v) in [("Top ", 0.0), ("Left", 0.0), ("Btom", size[1]), ("Rght", size[0])] {
        w.number(k, v);
    }
    w.long("uOrder", 4);
    w.long("vOrder", 4);
    let Some(m) = mesh else { return };
    w.item("customEnvelopeWarp", b"Objc");
    w.head("customEnvelopeWarp", 1);
    w.item("meshPoints", b"ObAr");
    w.u32(m.len() as u32);
    w.head("rationalPoint", 2);
    for (axis, k) in ["Hrzn", "Vrtc"].iter().enumerate() {
        w.item(k, b"UnFl");
        w.0.extend_from_slice(b"#Pxl");
        w.u32(m.len() as u32);
        m.iter().for_each(|p| w.0.extend_from_slice(&p[axis].to_be_bytes()));
    }
}

/// The blocks of a layer record that make the layer a smart object.
pub fn block(s: Option<&Source>) -> Vec<u8> {
    let Some(Source::File(f)) = s else { return Vec::new() };
    let Some(c) = &f.embedded else { return Vec::new() };
    let size = f.size.map(|v| v as f64);
    let p: Vec<[f64; 2]> = f.pts.iter().map(|p| p.map(|v| v as f64)).collect();
    // A bent one is told in the document's pixels, with its box left where it began.
    let mesh = (p.len() == 16).then_some(&p[..]);
    let quad = if mesh.is_some() { vec![0.0, 0.0, size[0], 0.0, size[0], size[1], 0.0, size[1]] } else { p.concat() };
    let id = uuid(c.id);

    let mut old = W(b"plcL".to_vec());
    old.u32(3);
    pascal(&mut old.0, &id);
    [1, 1, 16, 2].into_iter().for_each(|v| old.u32(v));
    quad.iter().for_each(|v| old.0.extend_from_slice(&v.to_be_bytes()));
    old.u32(0);
    old.u32(16);
    warp(&mut old, size, mesh);

    let mut w = W(b"soLD".to_vec());
    w.u32(4);
    w.u32(16);
    w.head("null", 14);
    w.text("Idnt", &id);
    w.text("placed", &uuid(c.id.rotate_left(7) ^ quad.iter().fold(0, |h, v| h ^ v.to_bits().rotate_left(h as u32 & 31))));
    w.long("PgNm", 1);
    w.long("totalPages", 1);
    for k in ["frameStep", "duration"] {
        w.item(k, b"Objc");
        w.head("null", 2);
        w.long("numerator", 0);
        w.long("denominator", 600);
    }
    w.long("frameCount", 1);
    w.long("Annt", 16);
    w.long("Type", 2);
    doubles(&mut w, "Trnf", &quad);
    doubles(&mut w, "nonAffineTransform", &quad);
    w.item("warp", b"Objc");
    warp(&mut w, size, mesh);
    w.item("Sz  ", b"Objc");
    w.head("Pnt ", 2);
    w.number("Wdth", size[0]);
    w.number("Hght", size[1]);
    w.unit("Rslt", b"#Rsl", 72.0);
    let mut out = old.block(b"PlLd");
    out.extend(w.block(b"SoLd"));
    out
}

/// The files behind the layers, as one tagged block.
pub fn files(layers: &[LayerData]) -> Vec<u8> {
    let mut b = W::default();
    for c in object::all(layers) {
        let ty = match c.ext().as_str() {
            "psd" => b"8BPS",
            "psb" => b"8BPB",
            "png" => b"png ",
            "jpg" | "jpeg" => b"JPEG",
            "tif" | "tiff" => b"TIFF",
            "webp" => b"WebP",
            // Written without its file it would be an object that shows nothing.
            _ => continue,
        };
        let mut w = W(b"liFD".to_vec());
        w.u32(2);
        pascal(&mut w.0, &uuid(c.id));
        w.u32(c.name.encode_utf16().count() as u32 + 1);
        c.name.encode_utf16().chain([0]).for_each(|v| w.0.extend_from_slice(&v.to_be_bytes()));
        w.0.extend_from_slice(ty);
        w.0.extend_from_slice(b"8BIM");
        w.0.extend_from_slice(&(c.bytes.len() as u64).to_be_bytes());
        w.0.push(0);
        w.0.extend_from_slice(&c.bytes);
        b.0.extend_from_slice(&(w.0.len() as u64).to_be_bytes());
        b.0.append(&mut w.0);
        b.0.resize(b.0.len().next_multiple_of(4), 0);
    }
    if b.0.is_empty() { Vec::new() } else { b.block(b"lnk2") }
}

fn numbers(v: Option<&Val>) -> Option<Vec<f32>> {
    let Val::List(v) = v? else { return None };
    v.iter().map(|v| if let Val::Num(n) = v { Some(*n as f32).filter(|n| n.is_finite() && n.abs() < 1e6) } else { None }).collect()
}

/// The points an object goes to, from its corners and its warp. None: fude has no such.
fn place(quad: &[f32], warp: Option<&Val>) -> Option<Vec<[f32; 2]>> {
    let q: [f32; 8] = quad.try_into().ok()?;
    let q = [[q[0], q[1]], [q[2], q[3]], [q[4], q[5]], [q[6], q[7]]];
    let Some(w) = warp else { return Some(q.to_vec()) };
    match w.choice("warpStyle") {
        None | Some("warpNone") => return Some(q.to_vec()),
        Some("warpCustom") => {}
        _ => return None,
    }
    let b = w.get("bounds")?;
    let (x, y) = (b.num("Left")?, b.num("Top ")?);
    let (bw, bh) = (b.num("Rght")? - x, b.num("Btom")? - y);
    let m = w.get("customEnvelopeWarp")?.get("meshPoints")?;
    let (mx, my) = (numbers(m.get("Hrzn"))?, numbers(m.get("Vrtc"))?);
    let level = (0..2).all(|i| (q[0][i] + q[2][i] - q[1][i] - q[3][i]).abs() < 0.02);
    if mx.len() != 16 || my.len() != 16 || bw <= 0.0 || bh <= 0.0 || !level {
        return None;
    }
    let h = homography(q);
    let p: Vec<[f32; 2]> = mx.iter().zip(&my).map(|(u, v)| apply3(&h, [(u - x) / bw, (v - y) / bh])).collect();
    p.iter().flatten().all(|v| v.is_finite() && v.abs() < 1e6).then_some(p)
}

/// What a "SoLd" or "PlLd" block says: which file, and where it goes. None when fude
/// cannot show it the way Photoshop does.
fn read(key: &[u8; 4], d: &[u8]) -> Option<(u64, Vec<[f32; 2]>)> {
    let mut r = R(d);
    if key == b"PlLd" {
        r.take(8)?;
        let n = r.u8()? as usize;
        let id = number(std::str::from_utf8(r.take(n)?).ok()?);
        r.take(16)?;
        let quad = (0..8).map(|_| r.f64().map(|v| v as f32)).collect::<Option<Vec<_>>>()?;
        r.take(8)?;
        let w = r.object(0)?;
        return Some((id, place(&quad, Some(&w))?));
    }
    r.take(12)?;
    let v = r.object(0)?;
    // Filters on it are in the pixels, which drawing them from the file would lose.
    if v.get("filterFX").is_some_and(|f| f.flag("enab") != Some(false)) || v.get("quiltWarp").is_some() {
        return None;
    }
    let quad = numbers(v.get("nonAffineTransform")).filter(|q| q.len() == 8).or_else(|| numbers(v.get("Trnf")))?;
    Some((number(v.text("Idnt")?), place(&quad, v.get("warp"))?))
}

/// Takes in one of the blocks that make a layer a smart object.
pub fn take(key: &[u8; 4], d: &[u8], e: &mut Extras) {
    // The newer block says more; it replaces what the older one said.
    if key == b"PlLd" && (e.source.is_some() || e.lost.contains(&PIXELS)) {
        return;
    }
    e.source = None;
    e.lost.retain(|l| *l != PIXELS);
    match read(key, d).filter(|_| key != b"SoLE") {
        Some((id, pts)) => {
            let c = Arc::new(Contents { id, rev: 1, name: String::new(), size: [1; 2], bytes: Vec::new(), flat: Vec::new() });
            e.source = Some(Source::File(FileLayer { path: c.key(), size: [1; 2], stamp: (0, 0), pts, stale: false, embedded: Some(c) }));
        }
        None => e.lost.push(PIXELS),
    }
}

/// The files in the blocks behind the layers, by number.
fn found(lm: &[u8]) -> Option<Vec<(u64, String, &[u8])>> {
    let mut out = Vec::new();
    let mut r = R(lm);
    for _ in 0..2 {
        let n = r.u32()? as usize;
        r.take(n)?;
    }
    loop {
        // Blocks may be padded.
        while r.0.first() == Some(&0) {
            r.take(1)?;
        }
        if r.0.len() < 12 {
            return Some(out);
        }
        r.take(4)?;
        let key = r.take(4)?;
        let n = r.u32()? as usize;
        let mut b = R(r.take(n)?);
        if matches!(key, b"lnk2" | b"lnk3" | b"lnkD") {
            while b.0.len() > 8 {
                let Some(f) = one_file(&mut b) else { break };
                out.extend(f);
            }
        }
    }
}

/// One file of such a block; the inner None is a file that is only linked.
fn one_file<'a>(b: &mut R<'a>) -> Option<Option<(u64, String, &'a [u8])>> {
    let n = usize::try_from(b.u32()? as u64 * (1 << 32) + b.u32()? as u64).ok()?;
    let mut f = R(b.take(n)?);
    b.take((n.next_multiple_of(4) - n).min(b.0.len()))?;
    let kind = f.take(4)?;
    f.u32()?;
    let n = f.u8()? as usize;
    let id = number(&String::from_utf8_lossy(f.take(n)?));
    let name = f.string()?;
    f.take(8)?;
    let n = usize::try_from(f.u32()? as u64 * (1 << 32) + f.u32()? as u64).ok()?;
    if f.u8()? != 0 {
        f.u32()?;
        f.object(0)?;
    }
    Some(if kind == b"liFD" { Some((id, name, f.take(n)?)) } else { None })
}

/// The ending that fits what `b` is.
fn kind(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [b'8', b'B', b'P', b'S', 0, 1, ..] => "psd",
        [b'8', b'B', b'P', b'S', 0, 2, ..] => "psb",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [0xff, 0xd8, 0xff, ..] => "jpg",
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => "tif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "webp",
        _ => return None,
    })
}

/// Gives the smart objects of `layers` their files from the layer and mask section `lm`.
pub fn settle(layers: &mut [LayerData], lm: &[u8]) {
    let ids: Vec<u64> = object::all(layers).iter().map(|c| c.id).collect();
    if ids.is_empty() {
        return;
    }
    let mut list: Vec<Arc<Contents>> = Vec::new();
    for (id, name, b) in found(lm).unwrap_or_default() {
        if !ids.contains(&id) || list.iter().any(|c| c.id == id) {
            continue;
        }
        let Some(ext) = kind(b) else { continue };
        let Some(size) = crate::io::picture_size(ext, b) else { continue };
        let stem = crate::io::file_stem(std::path::Path::new(&name));
        list.push(Arc::new(Contents { id, rev: 1, name: format!("{stem}.{ext}"), size, bytes: b.to_vec(), flat: Vec::new() }));
    }
    for e in layers.iter_mut().map(|l| &mut l.extra) {
        let Some(Source::File(f)) = &mut e.source else { continue };
        let Some(c) = &f.embedded else { continue };
        match list.iter().find(|o| o.id == c.id) {
            // The pixels in the file are what these contents look like.
            Some(o) => (f.path, f.size, f.stamp, f.embedded) = (o.key(), o.size, o.stamp(), Some(o.clone())),
            None => {
                e.source = None;
                e.lost.push(PIXELS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there_and_back(pts: Vec<[f32; 2]>) -> Option<Vec<[f32; 2]>> {
        let png = crate::io::encode_png(&[9; 4 * 6 * 4], 6, 4).unwrap();
        let c = Contents::new("p\u{fc}.png", [6, 4], png, Vec::new());
        let s = Source::File(FileLayer { path: c.key(), size: [6, 4], stamp: c.stamp(), pts, stale: false, embedded: Some(c.clone()) });
        let b = block(Some(&s));
        let mut layers = [crate::fuzz::layer("One", Vec::new())];
        layers[0].extra.source = Some(s);
        let lnk = files(&layers);
        let e = &mut layers[0].extra;
        e.source = None;
        // Block by block, as the reader of a layer record does it.
        let mut r = R(&b);
        while !r.0.is_empty() {
            r.take(4)?;
            let key: [u8; 4] = r.take(4)?.try_into().ok()?;
            let n = r.u32()? as usize;
            take(&key, r.take(n)?, e);
        }
        settle(&mut layers, &[&[0; 8][..], &lnk].concat());
        let Some(Source::File(f)) = &layers[0].extra.source else { return None };
        let o = f.embedded.as_ref()?;
        assert_eq!((o.id, &o.name[..], o.size, &o.bytes), (c.id, "p\u{fc}.png", [6, 4], &c.bytes));
        assert_eq!(f.stamp, o.stamp());
        for n in 0..lnk.len() {
            settle(&mut layers.clone(), &[&[0; 8][..], &lnk[..n]].concat());
        }
        let Some(Source::File(f)) = &layers[0].extra.source else { return None };
        Some(f.pts.clone())
    }

    #[test]
    fn objects_go_through_a_psd() {
        let quad = vec![[1.0, 2.0], [30.5, 4.0], [28.0, 40.0], [-3.0, 33.0]];
        assert_eq!(there_and_back(quad.clone()), Some(quad));
        let bent: Vec<[f32; 2]> = (0..16).map(|k| [(k % 4) as f32 * 9.0 + (k / 4) as f32, (k / 4) as f32 * 7.0 - (k % 4) as f32]).collect();
        let back = there_and_back(bent.clone()).unwrap();
        assert!(back.iter().flatten().zip(bent.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-3), "{back:?}");
    }

    #[test]
    fn ids_come_back_from_their_text() {
        for id in [1, 0x1234_5678_9abc_def0, u64::MAX] {
            assert_eq!(number(&uuid(id)), id);
        }
        assert_ne!(number("5a96c404-ab9c-1177-97ef-96ca454b82b7"), number("5a96c404-ab9c-1177-97ef-96ca454b82b8"));
    }
}
