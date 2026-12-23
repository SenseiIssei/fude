//! Writes animated GIFs. Each frame gets its own palette and stores only what changed.
//! Colours go in as they are while a frame has up to 255 of them; beyond that a median cut
//! picks the palette and a fixed dither pattern (still from frame to frame) hides the steps.

use std::collections::HashMap;
use std::io::{self, Write};

pub struct Gif<W: Write> {
    out: W,
    w: u32,
    h: u32,
    fps: u32,
    /// What a viewer shows before `last` is drawn.
    base: Vec<u8>,
    /// The frame waiting to be written and when it starts, in ticks. How it has to be
    /// cleaned up is known only once the next one is here.
    last: Option<(Vec<u8>, u64)>,
    now: u64,
}

/// Box of the pixels for which `f` holds: x0, y0, x1, y1.
pub fn bounds(w: u32, h: u32, f: impl Fn(usize) -> bool) -> Option<[u32; 4]> {
    let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
    for y in 0..h {
        let row = (y * w) as usize;
        let Some(a) = (0..w as usize).find(|x| f(row + x)) else { continue };
        let b = (0..w as usize).rev().find(|x| f(row + x)).unwrap_or(a);
        (x0, x1) = (x0.min(a as u32), x1.max(b as u32 + 1));
        (y0, y1) = (y0.min(y), y + 1);
    }
    (x0 < x1).then_some([x0, y0, x1, y1])
}

fn at(px: &[u8], i: usize) -> [u8; 4] {
    let p = &px[i * 4..i * 4 + 4];
    [p[0], p[1], p[2], p[3]]
}

impl<W: Write> Gif<W> {
    pub fn new(mut out: W, w: u32, h: u32, fps: u32, looped: bool) -> io::Result<Self> {
        out.write_all(b"GIF89a")?;
        out.write_all(&(w as u16).to_le_bytes())?;
        out.write_all(&(h as u16).to_le_bytes())?;
        // No global palette.
        out.write_all(&[0x70, 0, 0])?;
        if looped {
            out.write_all(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\0\0\0")?;
        }
        Ok(Self { out, w, h, fps, base: vec![0; (w * h * 4) as usize], last: None, now: 0 })
    }

    /// Hundredths of a second up to a tick. Rounding the running time instead of each delay
    /// keeps a long animation at its speed.
    fn time(&self, tick: u64) -> u64 {
        (tick * 100 + self.fps as u64 / 2) / self.fps as u64
    }

    /// Adds a frame (straight RGBA) that stays for `ticks` frames of the timeline.
    pub fn push(&mut self, mut px: Vec<u8>, ticks: u32) -> io::Result<()> {
        // A pixel is there or it is not.
        for p in px.chunks_exact_mut(4) {
            if p[3] < 128 {
                p.fill(0);
            } else {
                p[3] = 255;
            }
        }
        let start = self.now;
        self.now += ticks as u64;
        match self.last.take() {
            Some((old, from)) if old == px => self.last = Some((old, from)),
            // Viewers slow down anything shorter than two hundredths.
            Some((_, from)) if self.time(start) - self.time(from) < 2 => self.last = Some((px, from)),
            Some((old, from)) => {
                let delay = self.time(start) - self.time(from);
                self.frame(old, delay, Some(&px))?;
                self.last = Some((px, start));
            }
            None => self.last = Some((px, start)),
        }
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        if let Some((old, from)) = self.last.take() {
            let delay = (self.time(self.now) - self.time(from)).max(2);
            self.frame(old, delay, None)?;
        }
        self.out.write_all(&[0x3B])?;
        Ok(self.out)
    }

    fn frame(&mut self, px: Vec<u8>, delay: u64, next: Option<&[u8]>) -> io::Result<()> {
        let n = (self.w * self.h) as usize;
        // GIF frames can only add pixels. When the next one has holes where this one is
        // painted, this one is drawn whole and taken away again after its time.
        let clear = next.is_some_and(|x| (0..n).any(|i| px[i * 4 + 3] != 0 && x[i * 4 + 3] == 0));
        let base = &self.base;
        let drawn = |i: usize| px[i * 4 + 3] != 0 && (clear || at(&px, i) != at(base, i));
        let [x0, y0, x1, y1] = bounds(self.w, self.h, drawn).unwrap_or([0, 0, 1, 1]);
        let cells = || (y0..y1).flat_map(move |y| (x0..x1).map(move |x| (x, y)));
        let index = |x: u32, y: u32| (y * self.w + x) as usize;
        let palette = Palette::new(cells().map(|(x, y)| index(x, y)).filter(|&i| drawn(i)).map(|i| at(&px, i)));
        let none = palette.colors.len() as u8;
        let bits = (usize::BITS - (none as usize).leading_zeros()).clamp(2, 8);
        let dispose = if clear { 2 } else { 1 };
        self.out.write_all(&[0x21, 0xF9, 4, dispose << 2 | 1])?;
        self.out.write_all(&(delay.min(65535) as u16).to_le_bytes())?;
        self.out.write_all(&[none, 0, 0x2C])?;
        for v in [x0, y0, x1 - x0, y1 - y0] {
            self.out.write_all(&(v as u16).to_le_bytes())?;
        }
        self.out.write_all(&[0x80 | (bits as u8 - 1)])?;
        let mut table = vec![0u8; 3 << bits];
        for (t, c) in table.chunks_exact_mut(3).zip(&palette.colors) {
            t.copy_from_slice(c);
        }
        self.out.write_all(&table)?;
        let mut find = palette.finder();
        let pixels = cells().map(|(x, y)| {
            let i = index(x, y);
            if drawn(i) { find.index(at(&px, i), x, y) } else { none }
        });
        lzw(&mut self.out, bits, pixels)?;
        if clear {
            self.base.fill(0);
        } else {
            self.base = px;
        }
        Ok(())
    }
}

struct Palette {
    colors: Vec<[u8; 3]>,
    /// Every colour's place, while there are few enough to keep them all.
    exact: Option<HashMap<[u8; 3], u8>>,
}

fn bin(c: [u8; 3]) -> usize {
    (c[0] as usize >> 3) << 10 | (c[1] as usize >> 3) << 5 | c[2] as usize >> 3
}

impl Palette {
    fn new(px: impl Iterator<Item = [u8; 4]> + Clone) -> Self {
        let mut exact = HashMap::new();
        let mut colors = Vec::new();
        for [r, g, b, _] in px.clone() {
            if let std::collections::hash_map::Entry::Vacant(e) = exact.entry([r, g, b]) {
                if colors.len() == 255 {
                    return Self { colors: median_cut(px), exact: None };
                }
                e.insert(colors.len() as u8);
                colors.push([r, g, b]);
            }
        }
        Self { colors, exact: Some(exact) }
    }

    fn finder(&self) -> Finder<'_> {
        Finder { palette: self, near: if self.exact.is_some() { Vec::new() } else { vec![u16::MAX; 1 << 15] } }
    }
}

struct Finder<'a> {
    palette: &'a Palette,
    /// The palette colour for each group of colours, looked up on first use.
    near: Vec<u16>,
}

impl Finder<'_> {
    fn nearest(&mut self, c: [u8; 3]) -> u8 {
        let slot = &mut self.near[bin(c)];
        if *slot == u16::MAX {
            let mid = c.map(|v| (v & 0xF8 | 4) as i32);
            let d = |p: &[u8; 3]| (0..3).map(|k| (p[k] as i32 - mid[k]).pow(2)).sum::<i32>();
            *slot = (0..self.palette.colors.len()).min_by_key(|&i| d(&self.palette.colors[i])).unwrap_or(0) as u16;
        }
        *slot as u8
    }

    fn index(&mut self, [r, g, b, _]: [u8; 4], x: u32, y: u32) -> u8 {
        if let Some(e) = &self.palette.exact {
            return e.get(&[r, g, b]).copied().unwrap_or(0);
        }
        // Colours the palette has (flat areas) stay clean, only the others are dithered.
        let plain = self.nearest([r, g, b]);
        let p = self.palette.colors[plain as usize];
        if (0..3).all(|k| p[k].abs_diff([r, g, b][k]) <= 4) {
            return plain;
        }
        const BAYER: [[i32; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let d = BAYER[y as usize % 4][x as usize % 4] - 7;
        self.nearest([r, g, b].map(|v| (v as i32 + d).clamp(0, 255) as u8))
    }
}

/// 255 colours for a picture with more: the box with the most to gain is halved again and
/// again at its median.
fn median_cut(px: impl Iterator<Item = [u8; 4]>) -> Vec<[u8; 3]> {
    // Count and colour sums per group of 8 x 8 x 8 neighbouring colours.
    let mut hist = vec![[0u64; 4]; 1 << 15];
    for [r, g, b, _] in px {
        let h = &mut hist[bin([r, g, b])];
        for (s, v) in h.iter_mut().zip([1, r as u64, g as u64, b as u64]) {
            *s += v;
        }
    }
    let axis = |i: usize, k: usize| (i >> (10 - 5 * k)) & 31;
    let mut all: Vec<usize> = (0..1 << 15).filter(|&i| hist[i][0] > 0).collect();
    // Widest axis and its weight for a range of `all`.
    let score = |all: &[usize]| {
        let wide = |k: usize| {
            let (lo, hi) = all.iter().fold((31, 0), |(lo, hi), &i| (lo.min(axis(i, k)), hi.max(axis(i, k))));
            hi.saturating_sub(lo)
        };
        let k = (0..3).max_by_key(|&k| wide(k)).unwrap_or(0);
        let n: u64 = all.iter().map(|&i| hist[i][0]).sum();
        // The root lets small areas in odd colours have a say as well.
        ((n as f64).sqrt() * wide(k) as f64, k)
    };
    let mut boxes = vec![(0, all.len(), score(&all))];
    while boxes.len() < 255 {
        let Some(best) = (0..boxes.len()).max_by(|&a, &b| boxes[a].2.0.total_cmp(&boxes[b].2.0)).filter(|&b| boxes[b].2.0 > 0.0) else { break };
        let (lo, hi, (_, k)) = boxes[best];
        let part = &mut all[lo..hi];
        part.sort_unstable_by_key(|&i| axis(i, k));
        let half = part.iter().map(|&i| hist[i][0]).sum::<u64>() / 2;
        let mut sum = 0;
        let mut cut = part.iter().position(|&i| {
            sum += hist[i][0];
            sum > half
        });
        // Never through the middle of one value, and never an empty side.
        if let Some(c) = &mut cut {
            let v = axis(part[*c], k);
            let first = part.partition_point(|&i| axis(i, k) < v);
            *c = if first > 0 { first } else { part.partition_point(|&i| axis(i, k) <= v) };
        }
        let cut = lo + cut.unwrap_or(1).clamp(1, hi - lo - 1);
        boxes[best] = (lo, cut, score(&all[lo..cut]));
        boxes.push((cut, hi, score(&all[cut..hi])));
    }
    boxes
        .iter()
        .map(|&(lo, hi, _)| {
            let s = all[lo..hi].iter().fold([0u64; 4], |mut s, &i| {
                s.iter_mut().zip(hist[i]).for_each(|(s, v)| *s += v);
                s
            });
            [1, 2, 3].map(|k| ((s[k] + s[0] / 2) / s[0].max(1)) as u8)
        })
        .collect()
}

/// GIF's variable length LZW, in blocks of 255 bytes.
fn lzw(out: &mut impl Write, bits: u32, px: impl Iterator<Item = u8>) -> io::Result<()> {
    struct Bits<'a, W: Write> {
        out: &'a mut W,
        block: Vec<u8>,
        acc: u32,
        n: u32,
    }
    impl<W: Write> Bits<'_, W> {
        fn byte(&mut self, b: u8) -> io::Result<()> {
            self.block.push(b);
            if self.block.len() == 256 {
                self.flush()?;
            }
            Ok(())
        }
        fn flush(&mut self) -> io::Result<()> {
            if self.block.len() > 1 {
                self.block[0] = (self.block.len() - 1) as u8;
                self.out.write_all(&self.block)?;
                self.block.truncate(1);
            }
            Ok(())
        }
        fn code(&mut self, c: u32, len: u32) -> io::Result<()> {
            self.acc |= c << self.n;
            self.n += len;
            while self.n >= 8 {
                self.byte(self.acc as u8)?;
                self.acc >>= 8;
                self.n -= 8;
            }
            Ok(())
        }
    }
    out.write_all(&[bits as u8])?;
    let mut w = Bits { out, block: vec![0], acc: 0, n: 0 };
    let clear = 1u32 << bits;
    let (mut next, mut len) = (clear + 2, bits + 1);
    // Open hash table: (word so far, next byte) to code.
    const SLOTS: usize = 1 << 13;
    let mut table = vec![(u32::MAX, 0u16); SLOTS];
    w.code(clear, len)?;
    let mut word: Option<u32> = None;
    for b in px {
        let Some(p) = word else {
            word = Some(b as u32);
            continue;
        };
        let key = p << 8 | b as u32;
        let mut s = (key.wrapping_mul(0x9E37_79B1) >> 19) as usize;
        while table[s].0 != key && table[s].0 != u32::MAX {
            s = (s + 1) % SLOTS;
        }
        if table[s].0 == key {
            word = Some(table[s].1 as u32);
            continue;
        }
        w.code(p, len)?;
        word = Some(b as u32);
        if next == 4096 {
            w.code(clear, len)?;
            table.fill((u32::MAX, 0));
            (next, len) = (clear + 2, bits + 1);
        } else {
            table[s] = (key, next as u16);
            if next == 1 << len {
                len += 1;
            }
            next += 1;
        }
    }
    if let Some(p) = word {
        w.code(p, len)?;
        // The reader has added one more word by now and may read longer codes.
        if next == 1 << len && len < 12 {
            len += 1;
        }
    }
    w.code(clear + 1, len)?;
    if w.n > 0 {
        w.byte(w.acc as u8)?;
    }
    w.flush()?;
    w.out.write_all(&[0])
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A small reader: every frame as a viewer shows it, with its delay.
    pub fn read(b: &[u8]) -> Vec<(Vec<u8>, u32)> {
        let u16_at = |i: usize| b[i] as usize | (b[i + 1] as usize) << 8;
        let (w, h) = (u16_at(6), u16_at(8));
        let mut screen = vec![0u8; w * h * 4];
        let mut out = Vec::new();
        let (mut i, mut delay, mut dispose, mut none) = (13, 0, 0, 0);
        loop {
            match b[i] {
                0x3B => return out,
                0x21 => {
                    if b[i + 1] == 0xF9 {
                        (dispose, delay, none) = (b[i + 3] >> 2 & 7, u16_at(i + 4) as u32, b[i + 6]);
                    }
                    i += 2;
                    while b[i] != 0 {
                        i += b[i] as usize + 1;
                    }
                    i += 1;
                }
                0x2C => {
                    let (x, y, fw, fh) = (u16_at(i + 1), u16_at(i + 3), u16_at(i + 5), u16_at(i + 7));
                    let size = 2usize << (b[i + 9] & 7);
                    let pal = &b[i + 10..i + 10 + size * 3];
                    i += 10 + size * 3;
                    let bits = b[i] as u32;
                    i += 1;
                    let mut data = Vec::new();
                    while b[i] != 0 {
                        data.extend_from_slice(&b[i + 1..i + 1 + b[i] as usize]);
                        i += b[i] as usize + 1;
                    }
                    i += 1;
                    let px = unlzw(&data, bits);
                    assert_eq!(px.len(), fw * fh);
                    for (k, &c) in px.iter().enumerate().filter(|p| *p.1 != none) {
                        let to = ((y + k / fw) * w + x + k % fw) * 4;
                        screen[to..to + 3].copy_from_slice(&pal[c as usize * 3..c as usize * 3 + 3]);
                        screen[to + 3] = 255;
                    }
                    out.push((screen.clone(), delay));
                    if dispose == 2 {
                        for yy in y..y + fh {
                            screen[(yy * w + x) * 4..(yy * w + x + fw) * 4].fill(0);
                        }
                    }
                }
                c => panic!("unknown block {c:x} at {i}"),
            }
        }
    }

    fn unlzw(data: &[u8], bits: u32) -> Vec<u8> {
        let clear = 1usize << bits;
        let mut words: Vec<Vec<u8>> = Vec::new();
        let (mut len, mut pos, mut prev) = (bits + 1, 0usize, None::<usize>);
        let mut out = Vec::new();
        loop {
            let code = (0..len as usize).fold(0, |c, k| c | ((data[(pos + k) / 8] >> ((pos + k) % 8) & 1) as usize) << k);
            pos += len as usize;
            if code == clear {
                words = (0..clear + 2).map(|v| vec![v as u8]).collect();
                (len, prev) = (bits + 1, None);
                continue;
            }
            if code == clear + 1 {
                return out;
            }
            if let Some(p) = prev.filter(|_| words.len() < 4096) {
                let mut word = words[p].clone();
                word.push(if code < words.len() { words[code][0] } else { word[0] });
                words.push(word);
            }
            out.extend_from_slice(&words[code]);
            prev = Some(code);
            if words.len() == 1 << len && len < 12 {
                len += 1;
            }
        }
    }

    #[test]
    fn frames_come_back_as_they_went_in() {
        let (w, h) = (40u32, 30u32);
        // Few colours, holes that open and close, and a frame that repeats.
        let frame = |n: u32| -> Vec<u8> {
            (0..w * h)
                .flat_map(|i| {
                    let (x, y) = (i % w, i / w);
                    if (x / 5 + y / 5 + n) % 3 == 0 { [0; 4] } else { [(x / 4 * 20) as u8, (n * 40) as u8, (y / 10 * 60) as u8, 255] }
                })
                .collect()
        };
        let mut g = Gif::new(Vec::new(), w, h, 12, true).unwrap();
        for n in [0, 1, 1, 2, 3] {
            g.push(frame(n), if n == 2 { 3 } else { 1 }).unwrap();
        }
        let back = read(&g.finish().unwrap());
        assert_eq!(back.iter().map(|f| f.1).collect::<Vec<_>>(), [8, 17, 25, 8]);
        for (f, n) in back.iter().zip([0, 1, 2, 3]) {
            assert!(f.0 == frame(n), "frame {n}");
        }
    }

    #[test]
    fn many_colours_stay_close() {
        let (w, h) = (300u32, 200u32);
        let mut s = 1u32;
        let px: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                [(i % w * 255 / w) as u8, (i / w * 255 / h) as u8, (s >> 27) as u8, 255]
            })
            .collect();
        let mut g = Gif::new(Vec::new(), w, h, 60, false).unwrap();
        g.push(px.clone(), 1).unwrap();
        let back = read(&g.finish().unwrap());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].1, 2);
        let off = back[0].0.iter().zip(&px).map(|(a, b)| a.abs_diff(*b) as u64).sum::<u64>() as f64 / px.len() as f64;
        assert!(off < 7.0, "average error {off}");
    }

    #[test]
    fn fast_animations_keep_their_length() {
        let mut g = Gif::new(Vec::new(), 2, 1, 60, true).unwrap();
        for n in 0..120u8 {
            g.push(vec![n, 0, 0, 255, 0, n, 0, 255], 1).unwrap();
        }
        let back = read(&g.finish().unwrap());
        let total: u32 = back.iter().map(|f| f.1).sum();
        assert!(total.abs_diff(200) <= 2 && back.iter().all(|f| f.1 >= 2), "{total}");
    }
}
