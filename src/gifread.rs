//! Reads animated GIF files picture by picture, the way a viewer shows them. Anything
//! damaged ends the reading with a message; what came before it counts.

use std::io::{self, Read};

/// Largest picture taken, in pixels.
const MOST: usize = 1 << 26;

pub struct Reader<R> {
    r: R,
    pub w: usize,
    pub h: usize,
    colors: Vec<[u8; 3]>,
    /// The screen as the last picture left it, straight RGBA.
    screen: Vec<u8>,
    /// What to do before the next picture: clear this box, or bring back what was there.
    after: After,
}

enum After {
    Keep,
    Clear([usize; 4]),
    Back(Vec<u8>),
}

/// What to tell about a file that could not be read.
pub fn told(e: io::Error) -> String {
    if e.kind() == io::ErrorKind::UnexpectedEof { "the file ends too early".into() } else { e.to_string() }
}

fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s)
}

impl<R: Read> Reader<R> {
    pub fn new(mut r: R) -> io::Result<Self> {
        let mut b = [0u8; 13];
        r.read_exact(&mut b)?;
        if &b[..3] != b"GIF" {
            return Err(bad("this is not a GIF"));
        }
        let (w, h) = (u16::from_le_bytes([b[6], b[7]]) as usize, u16::from_le_bytes([b[8], b[9]]) as usize);
        if w == 0 || h == 0 || w * h > MOST {
            return Err(bad("the GIF has no usable size"));
        }
        let mut g = Self { r, w, h, colors: Vec::new(), screen: vec![0; w * h * 4], after: After::Keep };
        g.colors = g.table(b[10])?;
        Ok(g)
    }

    fn byte(&mut self) -> io::Result<u8> {
        let mut b = [0];
        self.r.read_exact(&mut b)?;
        Ok(b[0])
    }

    fn table(&mut self, flags: u8) -> io::Result<Vec<[u8; 3]>> {
        if flags & 128 == 0 {
            return Ok(Vec::new());
        }
        let mut b = vec![0u8; 3 * (2 << (flags & 7))];
        self.r.read_exact(&mut b)?;
        Ok(b.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    }

    /// The blocks up to the empty one, together.
    fn blocks(&mut self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        loop {
            let n = self.byte()? as usize;
            if n == 0 {
                return Ok(out);
            }
            let at = out.len();
            out.resize(at + n, 0);
            self.r.read_exact(&mut out[at..])?;
        }
    }

    /// The next picture, straight RGBA of the whole size, and how many hundredths of a
    /// second it stays. None at the end.
    pub fn next(&mut self) -> io::Result<Option<(&[u8], u32)>> {
        let (mut delay, mut dispose, mut none) = (0, 0, None);
        loop {
            match self.byte()? {
                0x3B => return Ok(None),
                0x21 => {
                    let kind = self.byte()?;
                    let b = self.blocks()?;
                    if let (0xF9, [flags, d0, d1, c, ..]) = (kind, b.as_slice()) {
                        (dispose, delay) = (flags >> 2 & 7, u16::from_le_bytes([*d0, *d1]) as u32);
                        none = (flags & 1 != 0).then_some(*c);
                    }
                }
                0x2C => break,
                // Some writers leave stray empty blocks.
                0 => {}
                _ => return Err(bad("the GIF is damaged")),
            }
        }
        let mut b = [0u8; 9];
        self.r.read_exact(&mut b)?;
        let v = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        let (x, y, fw, fh) = (v(0), v(2), v(4), v(6));
        let own = self.table(b[8])?;
        let bits = self.byte()? as u32;
        if !(1..=8).contains(&bits) || fw * fh > MOST {
            return Err(bad("the GIF is damaged"));
        }
        let data = self.blocks()?;
        let px = unlzw(&data, bits, fw * fh);
        match std::mem::replace(&mut self.after, After::Keep) {
            After::Keep => {}
            After::Clear([x0, y0, x1, y1]) => {
                for yy in y0..y1 {
                    self.screen[(yy * self.w + x0) * 4..(yy * self.w + x1) * 4].fill(0);
                }
            }
            After::Back(s) => self.screen = s,
        }
        self.after = match dispose {
            2 => After::Clear([x.min(self.w), y.min(self.h), (x + fw).min(self.w), (y + fh).min(self.h)]),
            3 => After::Back(self.screen.clone()),
            _ => After::Keep,
        };
        let colors = if own.is_empty() { &self.colors } else { &own };
        for (k, row) in px.chunks(fw.max(1)).enumerate() {
            let yy = y + if b[8] & 64 != 0 { woven(k, fh) } else { k };
            if yy >= self.h {
                continue;
            }
            for (i, &c) in row.iter().enumerate().take(self.w.saturating_sub(x)) {
                if let Some(&[r, g, bl]) = colors.get(c as usize).filter(|_| Some(c) != none) {
                    let to = (yy * self.w + x + i) * 4;
                    self.screen[to..to + 4].copy_from_slice(&[r, g, bl, 255]);
                }
            }
        }
        Ok(Some((&self.screen, delay)))
    }
}

/// Which line the `k`th one stored is, in a picture that builds up in four passes.
fn woven(mut k: usize, h: usize) -> usize {
    for (from, step) in [(0, 8), (4, 8), (2, 4), (1, 2)] {
        let n = h.saturating_sub(from).div_ceil(step);
        if k < n {
            return from + k * step;
        }
        k -= n;
    }
    h
}

/// At most `want` colour numbers; what is missing is left out.
fn unlzw(data: &[u8], bits: u32, want: usize) -> Vec<u8> {
    let clear = 1usize << bits;
    // Every word is the one before it and a last letter.
    let (mut prev_of, mut last, mut long) = (vec![0u16; 4096], vec![0u8; 4096], vec![0u16; 4096]);
    for i in 0..clear {
        (last[i], long[i]) = (i as u8, 1);
    }
    let (mut n, mut len, mut prev) = (clear + 2, bits + 1, None::<usize>);
    let (mut acc, mut have) = (0u32, 0u32);
    let mut out: Vec<u8> = Vec::with_capacity(want);
    for &b in data {
        acc |= (b as u32) << have;
        have += 8;
        while have >= len {
            let code = (acc & ((1 << len) - 1)) as usize;
            acc >>= len;
            have -= len;
            if code == clear {
                (n, len, prev) = (clear + 2, bits + 1, None);
                continue;
            }
            // The code being made right now stands for the last word and its own first letter.
            let fresh = code == n && prev.is_some() && n < 4096;
            if code == clear + 1 || (code >= n && !fresh) || out.len() >= want {
                out.truncate(want);
                return out;
            }
            let word = match prev {
                Some(p) if fresh => p,
                _ => code,
            };
            let at = out.len();
            let size = long[word] as usize;
            out.resize(at + size, 0);
            let mut c = word;
            for slot in out[at..].iter_mut().rev() {
                *slot = last[c];
                c = prev_of[c] as usize;
            }
            let first = out[at];
            if fresh {
                out.push(first);
            }
            if let Some(p) = prev.filter(|_| n < 4096) {
                (prev_of[n], last[n], long[n]) = (p as u16, first, long[p] + 1);
                n += 1;
                if n == 1 << len && len < 12 {
                    len += 1;
                }
            }
            prev = Some(code);
        }
    }
    out.truncate(want);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn all(b: &[u8]) -> io::Result<Vec<(Vec<u8>, u32)>> {
        let mut g = Reader::new(b)?;
        let mut out = Vec::new();
        while let Some((px, d)) = g.next()? {
            out.push((px.to_vec(), d));
        }
        Ok(out)
    }

    pub fn film() -> Vec<u8> {
        let (w, h) = (90u32, 70u32);
        let mut g = crate::gif::Gif::new(Vec::new(), w, h, 10, true).unwrap();
        for n in 0..5u32 {
            let px = (0..w * h).flat_map(|i| {
                let (x, y) = (i % w, i / w);
                if x / 9 == n { [0, 0, 0, 0] } else { [(x * 2) as u8 & 0xF0, (y * 3) as u8 & 0xF0, (n * 40) as u8, 255] }
            });
            g.push(px.collect(), 2).unwrap();
        }
        g.finish().unwrap()
    }

    #[test]
    fn reads_like_the_other_reader() {
        let b = film();
        let want = crate::gif::tests::read(&b);
        assert_eq!((want.len(), all(&b).unwrap() == want), (5, true));
    }

    #[test]
    fn damage_ends_it() {
        let b = film();
        for cut in (0..b.len()).step_by(37) {
            assert!(all(&b[..cut]).is_err());
        }
        for at in (0..b.len()).step_by(11) {
            for v in [0, 255, 0x2C] {
                let mut c = b.clone();
                c[at] = v;
                // The size stays small enough to try them all.
                if !(6..10).contains(&at) {
                    let _ = all(&c);
                }
            }
        }
    }

    #[test]
    fn lines_of_a_woven_picture() {
        for h in [1, 2, 5, 8, 21] {
            let mut v: Vec<usize> = (0..h).map(|k| woven(k, h)).collect();
            assert_eq!((v[0], v.last().copied()), (0, if h == 1 { Some(0) } else { v.last().copied() }));
            v.sort_unstable();
            assert_eq!(v, (0..h).collect::<Vec<_>>());
        }
        assert_eq!((0..10).map(|k| woven(k, 10)).collect::<Vec<_>>(), [0, 8, 4, 2, 6, 1, 3, 5, 7, 9]);
    }
}
