//! Photoshop brush files (.abr): reads the sampled tips, the pictures most brushes are
//! made of, with their names and spacing where the file has them. Versions 1 and 2
//! (Photoshop up to 6) and 6 to 10 (Photoshop 7 to today). The settings of the newer
//! ones, round brushes included, are read in abr_presets.rs.
//! The layout follows the readers in GIMP and Krita; all numbers are big endian.

/// One sampled tip: one byte per pixel, 255 where it paints.
pub struct Tip {
    /// What the presets call it; empty in the old versions.
    pub id: String,
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
    /// Distance between stamps as a fraction of the size, when the file says.
    pub spacing: Option<f32>,
}

/// Tips bigger than this on a side are not real brushes; refuse them.
pub(crate) const MAX_SIDE: u32 = 5000;
/// Enough for any real brush set; a damaged count cannot make it read forever.
const MAX_TIPS: usize = 1000;

pub(crate) struct R<'a> {
    pub b: &'a [u8],
    pub pos: usize,
}

impl<'a> R<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.pos..self.pos.checked_add(n)?)?;
        self.pos += n;
        Some(s)
    }
    pub fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn i16(&mut self) -> Option<i16> {
        Some(self.u16()? as i16)
    }
    pub fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    pub fn i32(&mut self) -> Option<i32> {
        Some(self.u32()? as i32)
    }
    pub fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }
}

/// Reads every sampled tip in an .abr file and hands each to `out` as soon as it is
/// read, so only one full size tip is in memory at a time. Returns how many there were.
pub fn parse(b: &[u8], out: &mut dyn FnMut(Tip)) -> Result<usize, String> {
    let mut r = R { b, pos: 0 };
    let version = r.u16().ok_or("the file is empty")?;
    let mut n = 0;
    let mut sink = |t: Tip| {
        n += 1;
        out(t);
    };
    let ok = match version {
        1 | 2 => v12(&mut r, version, &mut sink),
        6 | 7 | 9 | 10 => v6(&mut r, &mut sink),
        v => return Err(format!("brush file version {v} is not known")),
    };
    match (ok, n) {
        (_, 0) if ok.is_some() => Err("no picture brushes in this file (only computed round ones)".into()),
        (None, 0) => Err("the brush file is damaged".into()),
        _ => Ok(n),
    }
}

/// Bounds, depth, compression and pixels: the part both layouts share.
pub(crate) fn sample(r: &mut R, name: String, spacing: Option<f32>) -> Option<Tip> {
    let (top, left, bottom, right) = (r.i32()?, r.i32()?, r.i32()?, r.i32()?);
    let depth = r.i16()?;
    let compressed = r.u8()? != 0;
    let (w, h) = (right.checked_sub(left)?, bottom.checked_sub(top)?);
    if w <= 0 || h <= 0 || w as u32 > MAX_SIDE || h as u32 > MAX_SIDE || !(depth == 8 || depth == 16) {
        return None;
    }
    let (w, h) = (w as u32, h as u32);
    let bpp = depth as usize / 8;
    let row = w as usize * bpp;
    let raw = if compressed { unpack(r, row, h as usize)? } else { r.take(row * h as usize)?.to_vec() };
    // 16 bit tips keep the high byte.
    let px: Vec<u8> = if bpp == 2 { raw.chunks_exact(2).map(|p| p[0]).collect() } else { raw };
    Some(Tip { id: String::new(), name, w, h, px, spacing })
}

/// PackBits rows, each row's packed length listed first.
fn unpack(r: &mut R, row: usize, h: usize) -> Option<Vec<u8>> {
    let mut lens = Vec::with_capacity(h);
    for _ in 0..h {
        lens.push(r.u16()? as usize);
    }
    let mut out = Vec::with_capacity(row * h);
    for len in lens {
        let data = r.take(len)?;
        let start = out.len();
        let mut i = 0;
        while i < data.len() && out.len() - start < row {
            let n = data[i] as i8;
            i += 1;
            if n >= 0 {
                let k = n as usize + 1;
                out.extend_from_slice(data.get(i..i + k)?);
                i += k;
            } else if n != -128 {
                let v = *data.get(i)?;
                i += 1;
                out.extend(std::iter::repeat_n(v, (1 - n as isize) as usize));
            }
        }
        // A short or long row is cut or padded to its width.
        out.resize(start + row, 0);
    }
    Some(out)
}

fn v12(r: &mut R, version: u16, out: &mut dyn FnMut(Tip)) -> Option<()> {
    let count = r.u16()? as usize;
    for k in 0..count.min(MAX_TIPS) {
        let kind = r.u16()?;
        let size = r.u32()? as usize;
        let next = r.pos.checked_add(size)?;
        if kind == 2 {
            let mut s = R { b: r.b.get(..next.min(r.b.len()))?, pos: r.pos };
            let _misc = s.u32()?;
            let spacing = s.u16()?;
            let mut name = String::new();
            if version == 2 {
                let n = s.u32()? as usize;
                let units: Vec<u16> = s.take(n.checked_mul(2)?)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                name = String::from_utf16_lossy(&units).trim_end_matches('\0').trim().to_string();
            }
            let _antialias = s.u8()?;
            s.skip(8)?;
            let spacing = (spacing > 0).then(|| (spacing as f32 / 100.0).clamp(0.01, 2.0));
            let name = if name.is_empty() { format!("Brush {}", k + 1) } else { name };
            if let Some(t) = sample(&mut s, name, spacing) {
                out(t);
            }
        }
        r.pos = next;
    }
    Some(())
}

/// The data of a "8BIM" section of a newer file: a four letter key, the length, the data,
/// then up to three bytes to the next multiple of four that the length may leave out.
pub(crate) fn section<'a>(file: &'a [u8], want: &[u8; 4]) -> Option<&'a [u8]> {
    let mut r = R { b: file, pos: 4 };
    if !matches!(file.get(..2)?, [0, 6 | 7 | 9 | 10]) {
        return None;
    }
    while r.pos + 12 <= file.len() {
        if !file[r.pos..].starts_with(b"8BIM") {
            r.pos = r.pos.next_multiple_of(4);
        }
        if r.take(4)? != b"8BIM" {
            return None;
        }
        let key = r.take(4)?;
        let len = r.u32()? as usize;
        let data = r.take(len.min(file.len() - r.pos))?;
        if key == want {
            return Some(data);
        }
    }
    None
}

fn v6(r: &mut R, out: &mut dyn FnMut(Tip)) -> Option<()> {
    let sub = r.u16()?;
    let samp = section(r.b, b"samp")?;
    let names = section(r.b, b"desc").map(preset_names).unwrap_or_default();
    let mut s = R { b: samp, pos: 0 };
    let mut k = 0;
    while s.pos + 4 <= samp.len() && k < MAX_TIPS {
        let size = s.u32()? as usize;
        let next = s.pos.checked_add(size.next_multiple_of(4))?;
        let mut t = R { b: samp.get(..(s.pos + size).min(samp.len()))?, pos: s.pos };
        let n = t.u8()? as usize;
        let id = String::from_utf8_lossy(t.take(n)?).trim_start_matches('$').to_string();
        // Subversion 1: short bounds and one more short; 2: 264 bytes not used here.
        t.skip(if sub == 1 { 10 } else { 264 })?;
        let (name, spacing) = names.iter().find(|p| p.0 == id).map(|p| (p.1.clone(), p.2)).unwrap_or((String::new(), None));
        k += 1;
        let name = if name.is_empty() { format!("Brush {k}") } else { name };
        if let Some(tip) = sample(&mut t, name, spacing) {
            out(Tip { id, ..tip });
        }
        s.pos = next;
    }
    Some(())
}

/// Names and spacing of the presets in the "desc" section, by the id of the tip they
/// use. Read by looking for the few keys needed rather than the whole descriptor: in
/// every preset the name comes first, then the spacing, then the tip's id.
fn preset_names(d: &[u8]) -> Vec<(String, String, Option<f32>)> {
    let text = |at: usize| -> Option<(String, usize)> {
        let mut r = R { b: d, pos: at };
        let n = r.u32()? as usize;
        let units: Vec<u16> = r.take(n.min(4096).checked_mul(2)?)?.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        Some((String::from_utf16_lossy(&units).trim_end_matches('\0').to_string(), r.pos))
    };
    let mut out = Vec::new();
    let (mut name, mut spacing) = (String::new(), None);
    let mut i = 0;
    while i + 16 <= d.len() {
        if d[i..].starts_with(b"Nm  TEXT") {
            if let Some((s, end)) = text(i + 8) {
                name = s;
                spacing = None;
                i = end;
                continue;
            }
        } else if d[i..].starts_with(b"SpcnUntF#Prc") {
            if let Some(v) = d.get(i + 12..i + 20) {
                let pct = f64::from_be_bytes(v.try_into().unwrap_or([0; 8]));
                spacing = (pct.is_finite() && pct > 0.0).then(|| (pct as f32 / 100.0).clamp(0.01, 2.0));
                i += 20;
                continue;
            }
        } else if d[i..].starts_with(b"sampledDataTEXT") {
            if let Some((s, end)) = text(i + 15) {
                out.push((s.trim_start_matches('$').to_string(), std::mem::take(&mut name), spacing.take()));
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Small .abr files built in code, for the unit tests and the self test.
pub mod fixtures {
    pub(crate) fn be16(o: &mut Vec<u8>, v: u16) {
        o.extend_from_slice(&v.to_be_bytes());
    }
    pub(crate) fn be32(o: &mut Vec<u8>, v: u32) {
        o.extend_from_slice(&v.to_be_bytes());
    }
    pub(crate) fn utf16(o: &mut Vec<u8>, s: &str) {
        let u: Vec<u16> = s.encode_utf16().chain([0]).collect();
        be32(o, u.len() as u32);
        u.iter().for_each(|c| be16(o, *c));
    }

    /// A w x h tip: a filled disc, 255 inside.
    pub(crate) fn disc(w: u32, h: u32) -> Vec<u8> {
        let (cx, cy, r) = (w as f32 / 2.0, h as f32 / 2.0, w.min(h) as f32 * 0.4);
        (0..w * h).map(|k| if ((k % w) as f32 + 0.5 - cx).hypot((k / w) as f32 + 0.5 - cy) < r { 255 } else { 0 }).collect()
    }

    /// Bounds, depth 8 and the pixels, packed (one literal or repeat run per row part).
    pub(crate) fn sample_bytes(o: &mut Vec<u8>, w: u32, h: u32, px: &[u8], packed: bool) {
        for v in [0i32, 0, h as i32, w as i32] {
            o.extend_from_slice(&v.to_be_bytes());
        }
        be16(o, 8);
        o.push(packed as u8);
        if !packed {
            o.extend_from_slice(px);
            return;
        }
        let rows: Vec<Vec<u8>> = px
            .chunks(w as usize)
            .map(|row| {
                let mut p = Vec::new();
                for part in row.chunk_by(|a, b| a == b) {
                    for c in part.chunks(128) {
                        if c.len() >= 2 {
                            p.push((1 - c.len() as i32) as i8 as u8);
                            p.push(c[0]);
                        } else {
                            p.push(0);
                            p.push(c[0]);
                        }
                    }
                }
                p
            })
            .collect();
        rows.iter().for_each(|r| be16(o, r.len() as u16));
        rows.iter().for_each(|r| o.extend_from_slice(r));
    }

    /// A version 2 file with one computed brush and two sampled ones.
    pub(crate) fn v2_file() -> Vec<u8> {
        let mut o = Vec::new();
        be16(&mut o, 2);
        be16(&mut o, 3);
        // Computed: skipped.
        be16(&mut o, 1);
        be32(&mut o, 14);
        o.extend_from_slice(&[0; 14]);
        for (k, (w, h, packed)) in [(40u32, 30u32, true), (20, 20, false)].into_iter().enumerate() {
            let mut b = Vec::new();
            be32(&mut b, 0);
            be16(&mut b, 25 + k as u16 * 25);
            utf16(&mut b, &format!("Leaf {}", k + 1));
            b.push(1);
            b.extend_from_slice(&[0; 8]);
            sample_bytes(&mut b, w, h, &disc(w, h), packed);
            be16(&mut o, 2);
            be32(&mut o, b.len() as u32);
            o.extend_from_slice(&b);
        }
        o
    }

    /// A version 6.2 file: two tips in "samp", their presets in "desc".
    pub(crate) fn v6_file() -> Vec<u8> {
        let ids = ["0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"];
        let mut samp = Vec::new();
        for (k, id) in ids.iter().enumerate() {
            let mut b = Vec::new();
            b.push(37);
            b.extend_from_slice(format!("${id}").as_bytes());
            b.extend_from_slice(&[0; 264]);
            let (w, h) = (32 + k as u32 * 8, 24);
            sample_bytes(&mut b, w, h, &disc(w, h), k == 0);
            be32(&mut samp, b.len() as u32);
            let n = b.len();
            samp.extend_from_slice(&b);
            samp.extend(std::iter::repeat_n(0, n.next_multiple_of(4) - n));
        }
        let mut desc = vec![0; 22];
        for (k, id) in ids.iter().enumerate() {
            desc.extend_from_slice(b"\0\0\0\0Nm  TEXT");
            utf16(&mut desc, &["Dry ink", "Grass tuft"][k]);
            desc.extend_from_slice(b"\0\0\0\0SpcnUntF#Prc");
            desc.extend_from_slice(&(10.0f64 + k as f64 * 40.0).to_be_bytes());
            desc.extend_from_slice(b"\0\0\0\x0bsampledDataTEXT");
            utf16(&mut desc, &format!("${id}"));
        }
        let mut o = Vec::new();
        be16(&mut o, 6);
        be16(&mut o, 2);
        for (key, data) in [(b"samp", &samp), (b"desc", &desc)] {
            o.extend_from_slice(b"8BIM");
            o.extend_from_slice(key);
            be32(&mut o, data.len() as u32);
            o.extend_from_slice(data);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    pub(crate) fn all(b: &[u8]) -> Result<Vec<Tip>, String> {
        let mut v = Vec::new();
        parse(b, &mut |t| v.push(t)).map(|_| v)
    }

    #[test]
    fn version_2_tips_with_names_and_spacing() {
        let tips = all(&v2_file()).unwrap();
        assert_eq!(tips.len(), 2);
        assert_eq!((tips[0].name.as_str(), tips[0].w, tips[0].h, tips[0].spacing), ("Leaf 1", 40, 30, Some(0.25)));
        assert_eq!(tips[0].px, disc(40, 30));
        assert_eq!((tips[1].name.as_str(), tips[1].spacing), ("Leaf 2", Some(0.5)));
        assert_eq!(tips[1].px, disc(20, 20));
    }

    #[test]
    fn version_6_tips_named_from_their_presets() {
        let tips = all(&v6_file()).unwrap();
        assert_eq!(tips.len(), 2);
        assert_eq!((tips[0].name.as_str(), tips[0].w, tips[0].spacing), ("Dry ink", 32, Some(0.1)));
        assert_eq!((tips[1].name.as_str(), tips[1].w, tips[1].spacing), ("Grass tuft", 40, Some(0.5)));
        assert_eq!(tips[0].px, disc(32, 24));
        assert_eq!(tips[1].px, disc(40, 24));
    }

    #[test]
    fn damaged_files_are_refused_not_read_past_their_end() {
        let f = v6_file();
        for cut in [0, 1, 3, 10, 40, f.len() / 2, f.len() - 1] {
            let _ = all(&f[..cut]);
        }
        assert!(all(&[0, 7, 0, 0]).is_err());
        let v2 = v2_file();
        let _ = all(&v2[..v2.len() - 5]);
    }
}
