//! The pictures of patterns in Photoshop files. Effects name a pattern only by its id, the
//! picture is in a "Patt" block after the layers. Written for every pattern the layer
//! styles use, read for those they name.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::depth::Depth;
use crate::descriptor::R;
use crate::fill::{Fill, PATTERNS, Pattern, Tile};
use crate::io::LayerData;
use crate::stylemore::tile;

/// Put before an id that stands in for a picture until `settle` has found it.
const NAMED: &[u8] = b"id:";
/// Channel slots of a pattern: 24 for colours, two for masks.
const SLOTS: u32 = 26;

/// A name of Photoshop's shape for a pattern, the same for the same picture.
pub fn id(p: &Pattern) -> String {
    let part = |salt: u8| {
        let mut h = std::hash::DefaultHasher::new();
        salt.hash(&mut h);
        match &p.tile {
            Tile::Image(b) => b.hash(&mut h),
            Tile::Drawn(k) => (k, p.fg.map(f32::to_bits), p.bg.map(f32::to_bits)).hash(&mut h),
            Tile::Tone { lines, density } => (lines, density, p.fg.map(f32::to_bits), p.bg.map(f32::to_bits)).hash(&mut h),
        }
        h.finish()
    };
    let (a, b) = (part(0), part(1));
    format!("{:08x}-{:04x}-{:04x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xffff, b >> 48, b & 0xffff_ffff_ffff)
}

pub fn name(p: &Pattern) -> &'static str {
    match p.tile {
        Tile::Drawn(k) => PATTERNS[(k as usize).min(PATTERNS.len() - 1)],
        Tile::Tone { .. } => "Screentone",
        Tile::Image(_) => "Pattern",
    }
}

/// A tile that only knows its id.
pub fn named(id: &str) -> Tile {
    Tile::Image([NAMED, id.as_bytes()].concat().into())
}

// ---------- writing ----------

fn be32(o: &mut Vec<u8>, v: u32) {
    o.extend_from_slice(&v.to_be_bytes());
}

fn rect(o: &mut Vec<u8>, w: u32, h: u32) {
    [0, 0, h, w].into_iter().for_each(|v| be32(o, v));
}

/// One pattern as Photoshop keeps it.
fn picture(p: &Pattern) -> Vec<u8> {
    let (w, h, mut px) = Fill::Pattern(p.clone()).table(30000, Depth::U8);
    crate::io::unpremultiply(&mut px);
    let mut o = Vec::new();
    be32(&mut o, 1);
    be32(&mut o, 3); // RGB
    o.extend_from_slice(&(h as u16).to_be_bytes());
    o.extend_from_slice(&(w as u16).to_be_bytes());
    let name = name(p);
    be32(&mut o, name.len() as u32 + 1);
    name.encode_utf16().chain([0]).for_each(|c| o.extend_from_slice(&c.to_be_bytes()));
    let id = id(p);
    o.push(id.len() as u8);
    o.extend_from_slice(id.as_bytes());
    // The channels: each slot says whether it is used.
    let mut a = Vec::new();
    rect(&mut a, w, h);
    be32(&mut a, SLOTS - 2);
    let (mut row, mut counts, mut data) = (Vec::new(), Vec::new(), Vec::new());
    for slot in 0..SLOTS {
        let ch = match slot {
            0..=2 => slot as usize,
            s if s == SLOTS - 1 => 3,
            _ => {
                be32(&mut a, 0);
                continue;
            }
        };
        counts.clear();
        data.clear();
        crate::io::rle_rows(&px, w as usize, ch, &mut row, &mut counts, &mut data);
        be32(&mut a, 1);
        be32(&mut a, (4 + 16 + 2 + 1 + counts.len() + data.len()) as u32);
        be32(&mut a, 8);
        rect(&mut a, w, h);
        a.extend_from_slice(&8u16.to_be_bytes());
        a.push(1);
        a.extend_from_slice(&counts);
        a.extend_from_slice(&data);
    }
    be32(&mut o, 3);
    be32(&mut o, a.len() as u32);
    o.extend_from_slice(&a);
    o
}

/// The "Patt" block with every pattern the styles of `layers` use, or nothing.
pub fn block(layers: &[LayerData]) -> Vec<u8> {
    let mut seen: Vec<String> = Vec::new();
    let mut body = Vec::new();
    for s in layers.iter().filter_map(|l| l.extra.style.as_ref()) {
        for (p, _) in s.items().filter(|i| i.fx.on).filter_map(|i| tile(i.paint)) {
            let key = id(p);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let one = picture(p);
            be32(&mut body, one.len() as u32);
            body.extend_from_slice(&one);
            body.resize(body.len().next_multiple_of(4), 0);
        }
    }
    if body.is_empty() {
        return body;
    }
    let mut out = b"8BIMPatt".to_vec();
    be32(&mut out, body.len() as u32);
    out.extend_from_slice(&body);
    out
}

// ---------- reading ----------

/// One row of a packed channel into every fourth byte of `out`.
fn unpack(src: &[u8], out: &mut [u8]) {
    let (mut i, mut x) = (0, 0);
    let n = out.len().div_ceil(4);
    while x < n && i < src.len() {
        let k = src[i] as i8 as i32;
        i += 1;
        if k >= 0 {
            for _ in 0..=k {
                let (Some(&v), true) = (src.get(i), x < n) else { return };
                out[x * 4] = v;
                (i, x) = (i + 1, x + 1);
            }
        } else if k != -128 {
            let Some(&v) = src.get(i) else { return };
            i += 1;
            for _ in 0..=-k {
                if x < n {
                    out[x * 4] = v;
                    x += 1;
                }
            }
        }
    }
}

/// The pattern's id and, when `want` says so, its picture as PNG data.
fn read_one(d: &[u8], want: &dyn Fn(&str) -> bool) -> Option<(String, Arc<[u8]>)> {
    let mut r = R(d);
    if r.u32()? != 1 {
        return None;
    }
    let mode = r.u32()?;
    let (h, w) = (r.u16()? as u32, r.u16()? as u32);
    r.text()?;
    let n = r.u8()? as usize;
    let id: String = r.take(n)?.iter().map(|&b| b as char).collect();
    if !want(&id) || !matches!(mode, 1 | 3) || crate::guard::fits(w, h, 30000).is_err() || w * h == 0 {
        return None;
    }
    crate::guard::room(w as u64 * h as u64 * 4).ok()?;
    r.u32()?;
    let len = r.u32()? as usize;
    let mut r = R(&r.0[..len.min(r.0.len())]);
    r.take(16)?;
    let slots = r.u32()?.min(64) + 2;
    let (w, h) = (w as usize, h as usize);
    let mut px = vec![255u8; w * h * 4];
    for slot in 0..slots {
        // The file may end after the last channel that is used.
        let Some(used) = r.u32() else { break };
        if used == 0 {
            continue;
        }
        let len = r.u32()? as usize;
        if len == 0 {
            continue;
        }
        let mut c = R(r.take(len)?);
        let deep = match c.u32()? {
            8 => 1,
            16 => 2,
            _ => return None,
        };
        let at = [c.u32()?, c.u32()?, c.u32()?, c.u32()?];
        if at != [0, 0, h as u32, w as u32] {
            return None;
        }
        c.u16()?;
        let packed = c.u8()? == 1;
        let offs: &[usize] = match (mode, slot) {
            (1, 0) => &[0, 1, 2],
            (3, 0) => &[0],
            (3, 1) => &[1],
            (3, 2) => &[2],
            _ if slot == slots - 1 => &[3],
            _ => continue,
        };
        if packed && deep == 1 {
            let counts = c.take(h * 2)?;
            for (y, n) in counts.chunks_exact(2).enumerate() {
                let line = c.take(u16::from_be_bytes([n[0], n[1]]) as usize)?;
                for &o in offs {
                    unpack(line, &mut px[y * w * 4 + o..(y + 1) * w * 4]);
                }
            }
        } else if !packed {
            let raw = c.take(w * h * deep)?;
            for (i, v) in raw.chunks_exact(deep).enumerate() {
                offs.iter().for_each(|&o| px[i * 4 + o] = v[0]);
            }
        } else {
            return None;
        }
    }
    Some((id, crate::io::encode_png(&px, w as u32, h as u32).ok()?.into()))
}

/// The patterns of the layer and mask section `lm` that `want` asks for.
fn read(lm: &[u8], want: &dyn Fn(&str) -> bool) -> Vec<(String, Arc<[u8]>)> {
    let mut out = Vec::new();
    let mut go = || -> Option<()> {
        let mut r = R(lm);
        let n = r.u32()? as usize;
        r.take(n)?;
        let n = r.u32()? as usize;
        r.take(n)?;
        loop {
            // Blocks start on even or fourth bytes, depending on who wrote them.
            while r.0.first() == Some(&0) {
                r.take(1)?;
            }
            if !matches!(r.take(4)?, b"8BIM" | b"8B64") {
                return None;
            }
            let key = r.take(4)?;
            let n = r.u32()? as usize;
            let d = r.take(n)?;
            if !matches!(key, b"Patt" | b"Pat2" | b"Pat3") {
                continue;
            }
            let mut b = R(d);
            while let Some(n) = b.u32() {
                let n = n as usize;
                let Some(one) = b.take(n) else { break };
                out.extend(read_one(one, want));
                if b.take(n.next_multiple_of(4) - n).is_none() {
                    break;
                }
            }
        }
    };
    let _ = go();
    out
}

/// Gives the patterns that only know their id their pictures. An effect whose picture is
/// not in the file is left out.
pub fn settle(layers: &mut [LayerData], lm: &[u8]) {
    let key = |f: &Fill| match f {
        Fill::Pattern(Pattern { tile: Tile::Image(b), .. }) => b.strip_prefix(NAMED).map(|b| String::from_utf8_lossy(b).into_owned()),
        _ => None,
    };
    let mut names: Vec<String> = Vec::new();
    for s in layers.iter_mut().filter_map(|l| l.extra.style.as_mut()) {
        names.extend(s.paints_mut().filter_map(|p| key(&p.fill)));
    }
    if names.is_empty() {
        return;
    }
    let found = read(lm, &|id| names.iter().any(|n| n == id));
    for e in layers.iter_mut().map(|l| &mut l.extra) {
        let Some(s) = &mut e.style else { continue };
        let mut gone = false;
        // True when the paint can stay.
        let mut give = |f: &mut Fill| {
            let Some(id) = key(f) else { return true };
            let pic = found.iter().find(|p| p.0 == id);
            if let (Some((_, png)), Fill::Pattern(p)) = (pic, f) {
                p.tile = Tile::Image(png.clone());
                return true;
            }
            gone = true;
            false
        };
        if s.paint.as_mut().is_some_and(|p| !give(&mut p.fill)) {
            s.paint = None;
            s.fx[crate::style::STROKE].on = false;
        }
        s.more.retain_mut(|m| m.paint.as_mut().is_none_or(|p| give(&mut p.fill)));
        if gone {
            e.lost.push("patterns whose picture is not in the file");
        }
        e.style = e.style.take().filter(|s| s.any());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;
    use crate::stylemore::{More, PATTERN, Paint};

    fn with(p: Pattern) -> LayerData {
        let mut s = Style::default();
        let mut m = More::new(PATTERN);
        m.paint = Some(Box::new(Paint { fill: Fill::Pattern(p), align: true }));
        s.more.push(m);
        LayerData { name: "P".into(), opacity: 1.0, blend: 0, visible: true, lock_alpha: false, clip: false, group: false, open: true, parent: None, rgba: Vec::new(), mask: None, mask_on: true, adjust: None, extra: crate::extras::Extras { style: Some(s), ..Default::default() } }
    }

    fn pattern(tile: Tile) -> Pattern {
        Pattern { tile, fg: [0.0, 0.0, 0.0, 1.0], bg: [1.0, 0.5, 0.0, 1.0], scale: 1.0, angle: 0.0, offset: [0.0; 2] }
    }

    #[test]
    fn a_pattern_finds_its_picture_again() {
        let px: Vec<u8> = (0..7 * 5u32).flat_map(|i| [(i * 7) as u8, (i * 3) as u8, 200, if i % 3 == 0 { 128 } else { 255 }]).collect();
        let p = pattern(Tile::Image(crate::io::encode_png(&px, 7, 5).unwrap().into()));
        let layers = [with(p.clone()), with(p.clone()), with(pattern(Tile::Drawn(3)))];
        let b = block(&layers);
        let lm = [&[0u8; 8][..], &b].concat();
        let mut back = [with(pattern(named(&id(&p)))), with(pattern(named("other")))];
        settle(&mut back, &lm);
        let s = back[0].extra.style.as_ref().unwrap();
        let (got, png) = tile(s.item(6).unwrap().paint).unwrap();
        assert!(png.is_some());
        let (w, h, mut out) = Fill::Pattern(got.clone()).table(4096, Depth::U8);
        crate::io::unpremultiply(&mut out);
        assert_eq!((w, h), (7, 5));
        assert!(out.iter().zip(&px).all(|(a, b)| a.abs_diff(*b) <= 1));
        assert!(back[1].extra.style.is_none() && !back[1].extra.lost.is_empty());
        for n in 0..lm.len() {
            settle(&mut [with(pattern(named(&id(&p))))], &lm[..n]);
        }
    }
}
