//! Pictures kept small in memory: the painted box of an RGBA picture, losslessly packed
//! with a byte code in the manner of QOI. Unpacks at several hundred megapixels a second,
//! so an animation frame is ready within a few milliseconds.

use crate::canvas::IRect;
use crate::depth::Depth;

/// One packed picture and where it sits in the document. Empty when nothing is painted.
pub struct Cel {
    pub rect: IRect,
    /// Deep pixels are packed in planes, the leading bytes of every channel first: those
    /// change little from pixel to pixel, the trailing ones a lot.
    pub depth: Depth,
    data: Box<[u8]>,
}

const DIFF: u8 = 0x40;
const LUMA: u8 = 0x80;
const RUN: u8 = 0xC0;
/// Runs up to this many pixels fit into the tag byte.
const SHORT_RUN: u32 = 60;
/// A run whose length follows as a u32.
const LONG_RUN: u8 = 0xFD;
const RGB: u8 = 0xFE;
const RGBA: u8 = 0xFF;

#[inline]
fn slot(p: [u8; 4]) -> usize {
    (p[0] as usize * 3 + p[1] as usize * 5 + p[2] as usize * 7 + p[3] as usize * 11) & 63
}

fn put_run(out: &mut Vec<u8>, n: u32) {
    if n > SHORT_RUN {
        out.push(LONG_RUN);
        out.extend_from_slice(&n.to_le_bytes());
    } else if n > 0 {
        out.push(RUN + (n - 1) as u8);
    }
}

/// The box around every pixel `some` finds something in, in a picture `w` pixels of `n`
/// bytes wide.
fn painted(px: &[u8], w: usize, n: usize, some: impl Fn(&[u8]) -> bool) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, usize::MAX, 0);
    for (y, row) in px.chunks_exact(w * n).enumerate() {
        let Some(a) = row.chunks_exact(n).position(&some) else { continue };
        let b = row.chunks_exact(n).rposition(&some).unwrap_or(a);
        (x0, x1) = (x0.min(a), x1.max(b + 1));
        y0 = y0.min(y);
        y1 = y + 1;
    }
    (y0 != usize::MAX).then_some((x0, y0, x1, y1))
}

/// Where in a pixel the bytes of plane `k` are, channel by channel, first plane first.
fn place(depth: Depth, k: usize) -> [usize; 4] {
    let size = depth.bytes() / 4;
    let byte = if cfg!(target_endian = "little") { size - 1 - k } else { k };
    std::array::from_fn(|c| c * size + byte)
}

/// The packing side of the byte code.
struct Packer {
    seen: [[u8; 4]; 64],
    last: [u8; 4],
    run: u32,
}

impl Packer {
    fn new() -> Self {
        Self { seen: [[0; 4]; 64], last: [0; 4], run: 0 }
    }

    #[inline(always)]
    fn push(&mut self, p: [u8; 4], out: &mut Vec<u8>) {
        let last = self.last;
        if p == last {
            self.run += 1;
            return;
        }
        put_run(out, self.run);
        self.run = 0;
        let s = slot(p);
        if self.seen[s] == p {
            out.push(s as u8);
        } else {
            self.seen[s] = p;
            if p[3] != last[3] {
                out.push(RGBA);
                out.extend_from_slice(&p);
            } else {
                let d = |i: usize| p[i].wrapping_sub(last[i]) as i8 as i32;
                let (r, g, b) = (d(0), d(1), d(2));
                let (rg, bg) = (r - g, b - g);
                if (-2..2).contains(&r) && (-2..2).contains(&g) && (-2..2).contains(&b) {
                    out.push(DIFF | ((r + 2) << 4 | (g + 2) << 2 | (b + 2)) as u8);
                } else if (-32..32).contains(&g) && (-8..8).contains(&rg) && (-8..8).contains(&bg) {
                    out.push(LUMA | (g + 32) as u8);
                    out.push(((rg + 8) << 4 | (bg + 8)) as u8);
                } else {
                    out.push(RGB);
                    out.extend_from_slice(&p[..3]);
                }
            }
        }
        self.last = p;
    }
}

/// Hands every pixel of a packed plane and how often it repeats to `put`, `left` pixels in
/// all. Damaged data ends early.
fn unpacked(d: &[u8], mut left: usize, mut put: impl FnMut([u8; 4], usize)) {
    let mut seen = [[0u8; 4]; 64];
    let mut last = [0u8; 4];
    let mut i = 0;
    while left > 0 && i < d.len() {
        let t = d[i];
        i += 1;
        match t {
            RUN..=LONG_RUN => {
                let n = if t == LONG_RUN {
                    let Some(b) = d.get(i..i + 4) else { break };
                    i += 4;
                    u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
                } else {
                    (t - RUN) as usize + 1
                };
                let n = n.min(left);
                left -= n;
                put(last, n);
                continue;
            }
            RGBA => {
                let Some(b) = d.get(i..i + 4) else { break };
                last = [b[0], b[1], b[2], b[3]];
                i += 4;
            }
            RGB => {
                let Some(b) = d.get(i..i + 3) else { break };
                last = [b[0], b[1], b[2], last[3]];
                i += 3;
            }
            0..DIFF => {
                last = seen[t as usize];
                left -= 1;
                put(last, 1);
                continue;
            }
            DIFF..LUMA => {
                last[0] = last[0].wrapping_add((t >> 4 & 3).wrapping_sub(2));
                last[1] = last[1].wrapping_add((t >> 2 & 3).wrapping_sub(2));
                last[2] = last[2].wrapping_add((t & 3).wrapping_sub(2));
            }
            LUMA..RUN => {
                let Some(&b) = d.get(i) else { break };
                i += 1;
                let g = (t & 63).wrapping_sub(32);
                last[0] = last[0].wrapping_add(g).wrapping_add((b >> 4).wrapping_sub(8));
                last[1] = last[1].wrapping_add(g);
                last[2] = last[2].wrapping_add(g).wrapping_add((b & 15).wrapping_sub(8));
            }
        }
        seen[slot(last)] = last;
        left -= 1;
        put(last, 1);
    }
}

impl Cel {
    pub fn empty() -> Self {
        Cel { rect: IRect::new(0, 0, 0, 0), depth: Depth::U8, data: Box::new([]) }
    }

    /// Packs an 8 bit picture `w` pixels wide whose top left corner is at `origin`.
    pub fn pack(px: &[u8], w: u32, origin: [i32; 2]) -> Self {
        Self::pack_in(Depth::U8, px, w, origin)
    }

    /// The same for a picture of any depth.
    pub fn pack_in(depth: Depth, px: &[u8], w: u32, origin: [i32; 2]) -> Self {
        let (w, n) = (w.max(1) as usize, depth.bytes());
        match painted(px, w, n, |p| depth.covered(p)) {
            Some(r) => Self::of(depth, px, w, r, origin),
            None => Self::empty(),
        }
    }

    fn of(depth: Depth, px: &[u8], w: usize, (x0, y0, x1, y1): (usize, usize, usize, usize), [ox, oy]: [i32; 2]) -> Self {
        let n = depth.bytes();
        let mut out = Vec::with_capacity(1024);
        let rows = || (y0..y1).map(|y| &px[(y * w + x0) * n..(y * w + x1) * n]);
        if depth == Depth::U8 {
            let mut e = Packer::new();
            for row in rows() {
                row.chunks_exact(4).for_each(|p| e.push([p[0], p[1], p[2], p[3]], &mut out));
            }
            put_run(&mut out, e.run);
        } else {
            for k in 0..n / 4 {
                let at = out.len();
                out.extend_from_slice(&[0; 4]);
                let [a, b, c, d] = place(depth, k);
                let mut e = Packer::new();
                for row in rows() {
                    row.chunks_exact(n).for_each(|p| e.push([p[a], p[b], p[c], p[d]], &mut out));
                }
                put_run(&mut out, e.run);
                let len = (out.len() - at - 4) as u32;
                out[at..at + 4].copy_from_slice(&len.to_le_bytes());
            }
        }
        Cel { rect: IRect::new(ox + x0 as i32, oy + y0 as i32, ox + x1 as i32, oy + y1 as i32), depth, data: out.into_boxed_slice() }
    }

    /// The pixels of `rect`, row by row, into `out` (its old contents are dropped).
    /// Damaged data gives a wrong picture, never a crash.
    pub fn unpack(&self, out: &mut Vec<u8>) {
        let pixels = self.rect.w() as usize * self.rect.h() as usize;
        let n = self.depth.bytes();
        out.clear();
        if self.depth == Depth::U8 {
            out.reserve(pixels * 4);
            unpacked(&self.data, pixels, |p, n| {
                if n == 1 {
                    out.extend_from_slice(&p);
                } else if p == [p[0]; 4] {
                    out.resize(out.len() + n * 4, p[0]);
                } else {
                    out.extend(std::iter::repeat_n(p, n).flatten());
                }
            });
            out.resize(pixels * 4, 0);
            return;
        }
        out.resize(pixels * n, 0);
        let mut d = &self.data[..];
        for k in 0..n / 4 {
            let Some(plane) = take_u32(&mut d).and_then(|len| take(&mut d, len as usize)) else { break };
            let at = place(self.depth, k);
            let mut i = 0;
            unpacked(plane, pixels, |p, times| {
                let part = &mut out[i..i + times * n];
                i += times * n;
                if p != [0; 4] {
                    for q in part.chunks_exact_mut(n) {
                        (0..4).for_each(|c| q[at[c]] = p[c]);
                    }
                }
            });
        }
    }

    /// The same picture somewhere else.
    pub fn moved(&self, dx: i32, dy: i32) -> Self {
        let r = self.rect;
        Self { rect: IRect::new(r.x0 + dx, r.y0 + dy, r.x1 + dx, r.y1 + dy), depth: self.depth, data: self.data.clone() }
    }

    /// Whether both show the same picture at the same place.
    pub fn same(&self, o: &Cel) -> bool {
        (self.rect.x0, self.rect.y0, self.rect.x1, self.rect.y1, self.depth) == (o.rect.x0, o.rect.y0, o.rect.x1, o.rect.y1, o.depth) && self.data == o.data
    }

    /// The same picture in another depth.
    pub fn in_depth(&self, to: Depth) -> Self {
        let mut px = Vec::new();
        self.unpack(&mut px);
        Self::pack_in(to, &self.depth.converted(px, to), self.rect.w(), [self.rect.x0, self.rect.y0])
    }

    /// Packs a layer mask `w` bytes wide. Four bytes side by side count as one pixel, and
    /// white, which hides nothing, as nothing.
    pub fn pack_mask(m: &[u8], w: u32) -> Self {
        let w = w.max(1) as usize;
        let wide = w.div_ceil(4);
        let mut px = vec![0u8; wide * 4 * (m.len() / w)];
        for (o, row) in px.chunks_exact_mut(wide * 4).zip(m.chunks_exact(w)) {
            o.iter_mut().zip(row).for_each(|(o, v)| *o = 255 - v);
        }
        match painted(&px, wide, 4, |p| p != [0; 4]) {
            Some(r) => Self::of(Depth::U8, &px, wide, r, [0, 0]),
            None => Self::empty(),
        }
    }

    /// The mask for a document of this size.
    pub fn unpack_mask(&self, w: u32, h: u32) -> Vec<u8> {
        let px = self.unpack_doc(w.div_ceil(4), h);
        let (w, wide) = (w as usize, w.div_ceil(4) as usize * 4);
        px.chunks_exact(wide.max(4)).flat_map(|r| r[..w].iter().map(|v| 255 - v)).collect()
    }

    /// The whole document's pixels with this picture in its place.
    pub fn unpack_doc(&self, w: u32, h: u32) -> Vec<u8> {
        let n = self.depth.bytes();
        let mut full = vec![0u8; w as usize * h as usize * n];
        let r = self.rect;
        if r.is_empty() || r.x0 < 0 || r.y0 < 0 || r.x1 > w as i32 || r.y1 > h as i32 {
            return full;
        }
        let mut px = Vec::new();
        self.unpack(&mut px);
        let rw = r.w() as usize * n;
        for (y, row) in px.chunks_exact(rw).enumerate() {
            let d = ((r.y0 as usize + y) * w as usize + r.x0 as usize) * n;
            full[d..d + rw].copy_from_slice(row);
        }
        full
    }

    /// Memory the packed pixels take.
    pub fn bytes(&self) -> u64 {
        self.data.len() as u64 + 32
    }

    /// For files: the box, then the packed bytes, deflated on top.
    pub fn write(&self, out: &mut Vec<u8>) {
        for v in [self.rect.x0, self.rect.y0, self.rect.x1, self.rect.y1] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let z = miniz_oxide::deflate::compress_to_vec(&self.data, 4);
        out.extend_from_slice(&(self.data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(z.len() as u32).to_le_bytes());
        out.extend_from_slice(&z);
    }

    /// Reads what `write` wrote; None when it is damaged or lies outside a `w` x `h` document.
    pub fn read(b: &mut &[u8], w: u32, h: u32) -> Option<Self> {
        Self::read_in(Depth::U8, b, w, h)
    }

    /// The same for a picture of any depth, which the file says elsewhere.
    pub fn read_in(depth: Depth, b: &mut &[u8], w: u32, h: u32) -> Option<Self> {
        let mut n = || take_u32(b);
        let (x0, y0, x1, y1) = (n()? as i32, n()? as i32, n()? as i32, n()? as i32);
        let (len, zlen) = (n()? as usize, n()? as usize);
        let z = take(b, zlen)?;
        let rect = IRect::new(x0, y0, x1, y1);
        if !rect.is_empty() && (x0 < 0 || y0 < 0 || x1 > w as i32 || y1 > h as i32) {
            return None;
        }
        // Packed pixels never take more than five bytes each, in every plane.
        if len as u64 > (rect.w() as u64 * rect.h() as u64 * 5 + 8) * (depth.bytes() / 4) as u64 {
            return None;
        }
        let data = miniz_oxide::inflate::decompress_to_vec_with_limit(z, len).ok()?;
        (data.len() == len).then(|| Cel { rect, depth, data: data.into_boxed_slice() })
    }
}

/// The first `n` bytes of `b`, which moves on past them.
pub fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (a, rest) = b.split_at_checked(n)?;
    *b = rest;
    Some(a)
}

pub fn take_u32(b: &mut &[u8]) -> Option<u32> {
    take(b, 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noisy(w: u32, h: u32) -> Vec<u8> {
        let mut s = 7u32;
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 5..h - 3 {
            for x in 9..w - 2 {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let k = ((y * w + x) * 4) as usize;
                let a = if x % 7 == 0 { (s >> 24) as u8 | 1 } else { 255 };
                let v = if y % 3 == 0 { (s >> 16) as u8 } else { (x + y) as u8 };
                px[k..k + 4].copy_from_slice(&[v.min(a), (v / 2).min(a), v.wrapping_add((s >> 8) as u8 & 3).min(a), a]);
            }
        }
        px
    }

    #[test]
    fn packs_without_loss_and_only_the_painted_box() {
        let (w, h) = (83, 41);
        let px = noisy(w, h);
        let c = Cel::pack(&px, w, [0, 0]);
        assert_eq!(c.rect, IRect::new(9, 5, w as i32 - 2, h as i32 - 3));
        assert_eq!(c.unpack_doc(w, h), px);
        // The same picture as a small piece somewhere in the document.
        let c = Cel::pack(&px, w, [100, 50]);
        assert_eq!((c.rect.x0, c.rect.y0), (109, 55));
        assert!(Cel::pack(&vec![0; 400], 10, [0, 0]).rect.is_empty());
    }

    #[test]
    fn flat_colour_takes_next_to_nothing() {
        let px: Vec<u8> = [200u8, 100, 50, 255].repeat(1000 * 1000);
        let c = Cel::pack(&px, 1000, [0, 0]);
        assert!(c.bytes() < 64, "{}", c.bytes());
        assert_eq!(c.unpack_doc(1000, 1000), px);
    }

    #[test]
    fn file_round_trip_and_damage() {
        let (w, h) = (83, 41);
        let px = noisy(w, h);
        let mut f = Vec::new();
        Cel::pack(&px, w, [0, 0]).write(&mut f);
        Cel::empty().write(&mut f);
        let mut b = &f[..];
        assert_eq!(Cel::read(&mut b, w, h).unwrap().unpack_doc(w, h), px);
        assert!(Cel::read(&mut b, w, h).unwrap().rect.is_empty());
        assert!(b.is_empty());
        assert!(Cel::read(&mut &f[..40], w, h).is_none());
        assert!(Cel::read(&mut &f[..], 20, 20).is_none());
        // Any flipped byte: an error or a wrong picture, no crash.
        for i in 0..f.len() {
            let mut g = f.clone();
            g[i] ^= 0x5A;
            if let Some(c) = Cel::read(&mut &g[..], w, h) {
                c.unpack(&mut Vec::new());
            }
        }
        let junk = Cel { rect: IRect::new(0, 0, 50, 50), depth: Depth::U8, data: (0..=255u8).rev().collect() };
        let mut out = Vec::new();
        junk.unpack(&mut out);
        assert_eq!(out.len(), 50 * 50 * 4);
    }

    #[test]
    fn deep_pictures_come_back_bit_by_bit() {
        let (w, h) = (83, 41);
        let small = noisy(w, h);
        for d in [Depth::U16, Depth::F32] {
            let mut px = Depth::U8.converted(small.clone(), d);
            // Values 8 bit does not have, and in float some beyond full.
            d.map(&mut px, |[r, g, b, a]| if a > 0.0 { [r * 0.9871, g * 0.3337, if d == Depth::F32 { b * 7.3 } else { b * 0.77 }, a] } else { [0.0; 4] });
            let c = Cel::pack_in(d, &px, w, [0, 0]);
            assert_eq!(c.rect, IRect::new(9, 5, w as i32 - 2, h as i32 - 3));
            assert!(c.unpack_doc(w, h) == px, "{}", d.name());
            let mut f = Vec::new();
            c.write(&mut f);
            assert!(Cel::read_in(d, &mut &f[..], w, h).unwrap().unpack_doc(w, h) == px);
            for i in 0..f.len() {
                let mut g = f.clone();
                g[i] ^= 0x5A;
                if let Some(c) = Cel::read_in(d, &mut &g[..], w, h) {
                    c.unpack(&mut Vec::new());
                }
            }
            // Down to 8 bit and up again: what 8 bit shows stays.
            let down = c.in_depth(Depth::U8);
            assert!(down.unpack_doc(w, h) == down.in_depth(d).in_depth(Depth::U8).unpack_doc(w, h));
            // Flat colour stays small in every depth.
            let flat = Depth::U8.converted([200u8, 100, 50, 255].repeat(250_000), d);
            assert!(Cel::pack_in(d, &flat, 500, [0, 0]).bytes() < 128);
        }
    }

    #[test]
    fn masks_come_back() {
        for (w, h) in [(83u32, 41u32), (4, 3), (1, 1), (6, 2)] {
            let m: Vec<u8> = (0..w * h).map(|i| if i % w > w / 2 { 255 } else { (i * 7) as u8 }).collect();
            assert_eq!(Cel::pack_mask(&m, w).unpack_mask(w, h), m, "{w} x {h}");
        }
        assert!(Cel::pack_mask(&[255; 80], 10).rect.is_empty());
        assert_eq!(Cel::empty().unpack_mask(10, 8), [255; 80]);
    }
}
