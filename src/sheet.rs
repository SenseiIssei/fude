//! Sprite sheets for games: every drawing of the animation in one PNG, side by side, and a
//! JSON file that says where each one is and how long it stays, in the form Aseprite and
//! TexturePacker write (an array of frames).

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use miniz_oxide::deflate::core::{CompressorOxide, create_comp_flags_from_zip_params};
use miniz_oxide::deflate::stream::deflate;
use miniz_oxide::{MZFlush, MZStatus};

use crate::canvas::IRect;
use crate::frames::chunk;
use crate::icc::DocProfile;
use crate::pack::Cel;

/// How the sheet is laid out.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Layout {
    /// Drawings in a line, 0 for about as wide as high.
    pub cols: u32,
    /// See-through pixels between drawings.
    pub gap: u32,
    /// Leaves out the see-through borders all drawings share.
    pub trim: bool,
}

/// Longest side of a sheet: what graphics cards take as one texture.
pub const MAX_SIDE: u32 = 16384;

/// The drawings, packed until all of them are there.
pub struct Sheet {
    size: [u32; 2],
    layout: Layout,
    fps: u32,
    /// Each with how many frames it stays, and which drawing it is.
    frames: Vec<(usize, u32)>,
    cels: Vec<Cel>,
    last: Vec<u8>,
}

impl Sheet {
    pub fn new(size: [u32; 2], fps: u32, layout: Layout) -> Self {
        Self { size, layout, fps, frames: Vec::new(), cels: Vec::new(), last: Vec::new() }
    }

    /// The next picture, straight RGBA. The same one again takes no room of its own.
    pub fn push(&mut self, px: Vec<u8>, ticks: u32) {
        if self.last == px {
            if let Some(f) = self.frames.last_mut() {
                f.1 += ticks;
                return;
            }
        }
        let c = Cel::pack(&px, self.size[0], [0, 0]);
        let k = self.cels.iter().position(|x| x.same(&c)).unwrap_or_else(|| {
            self.cels.push(c);
            self.cels.len() - 1
        });
        self.frames.push((k, ticks));
        self.last = px;
    }

    /// The part of every picture that goes into the sheet.
    fn part(&self) -> IRect {
        let all = IRect::full(self.size[0], self.size[1]);
        if !self.layout.trim {
            return all;
        }
        let used = self.cels.iter().filter(|c| !c.rect.is_empty()).map(|c| c.rect).reduce(|a, b| a.union(&b));
        used.unwrap_or(IRect::new(0, 0, 1, 1))
    }

    fn cols(&self, w: u32, h: u32) -> u32 {
        let n = self.cels.len().max(1) as u32;
        let auto = (n as f64 * h as f64 / w as f64).sqrt().ceil() as u32;
        (if self.layout.cols > 0 { self.layout.cols } else { auto }).clamp(1, n)
    }

    /// Writes the PNG into `out` line by line. Returns the text of the JSON file, for a
    /// sheet called `name`.
    pub fn write(&self, out: &mut BufWriter<File>, name: &str, profile: &DocProfile) -> io::Result<String> {
        let part = self.part();
        let (w, h, gap) = (part.w(), part.h(), self.layout.gap);
        let cols = self.cols(w, h);
        let rows = (self.cels.len() as u32).div_ceil(cols).max(1);
        let (sw, sh) = (cols as u64 * (w + gap) as u64 - gap as u64, rows as u64 * (h + gap) as u64 - gap as u64);
        if sw.max(sh) > MAX_SIDE as u64 {
            return Err(io::Error::other(format!("the sheet would be {sw} x {sh} pixels, {MAX_SIDE} is the most. Make the pictures smaller")));
        }
        let (sw, sh) = (sw as u32, sh as u32);
        let mut png = PngLines::new(&mut *out, sw, sh, profile)?;
        let line = sw as usize * 4;
        let mut band = vec![0u8; line * (h + gap) as usize];
        let mut px = Vec::new();
        for (r, row) in self.cels.chunks(cols as usize).enumerate() {
            band.fill(0);
            for (k, c) in row.iter().enumerate().filter(|c| !c.1.rect.is_empty()) {
                c.unpack(&mut px);
                let at = c.rect.intersect(&part);
                for y in at.y0..at.y1 {
                    let s = ((y - c.rect.y0) as usize * c.rect.w() as usize + (at.x0 - c.rect.x0) as usize) * 4;
                    let d = (y - part.y0) as usize * line + (k * (w + gap) as usize + (at.x0 - part.x0) as usize) * 4;
                    let n = at.w() as usize * 4;
                    band[d..d + n].copy_from_slice(&px[s..s + n]);
                }
            }
            let lines = if r as u32 + 1 == rows { h } else { h + gap };
            png.write(&band[..line * lines as usize])?;
        }
        png.finish()?;
        let mut s = String::from("{ \"frames\": [\n");
        let mut from = 0u64;
        for (n, (k, ticks)) in self.frames.iter().enumerate() {
            let (x, y) = (*k as u32 % cols * (w + gap), *k as u32 / cols * (h + gap));
            // Rounded from the beginning on, so the whole keeps its length.
            let ms = |t: u64| (t * 1000 + self.fps as u64 / 2) / self.fps.max(1) as u64;
            let long = ms(from + *ticks as u64) - ms(from);
            from += *ticks as u64;
            s += &format!(
                " {{ \"filename\": {}, \"frame\": {{ \"x\": {x}, \"y\": {y}, \"w\": {w}, \"h\": {h} }}, \"rotated\": false, \"trimmed\": {}, \"spriteSourceSize\": {{ \"x\": {}, \"y\": {}, \"w\": {w}, \"h\": {h} }}, \"sourceSize\": {{ \"w\": {}, \"h\": {} }}, \"duration\": {long} }}{}\n",
                quoted(&format!("{name} {n}")),
                [w, h] != self.size,
                part.x0,
                part.y0,
                self.size[0],
                self.size[1],
                if n + 1 < self.frames.len() { "," } else { "" }
            );
        }
        s += &format!(
            "],\n\"meta\": {{ \"app\": \"fude\", \"version\": \"{}\", \"image\": {}, \"format\": \"RGBA8888\", \"size\": {{ \"w\": {sw}, \"h\": {sh} }}, \"scale\": \"1\", \"frameTags\": [] }}\n}}\n",
            env!("CARGO_PKG_VERSION"),
            quoted(&format!("{name}.png"))
        );
        Ok(s)
    }
}

/// A PNG written band by band, so the whole sheet is never in memory.
struct PngLines<'a> {
    out: &'a mut BufWriter<File>,
    zip: Box<CompressorOxide>,
    buf: Vec<u8>,
    line: usize,
    above: Vec<u8>,
}

impl<'a> PngLines<'a> {
    fn new(out: &'a mut BufWriter<File>, w: u32, h: u32, profile: &DocProfile) -> io::Result<Self> {
        out.write_all(&[0x89, b'P', b'N', b'G', 13, 10, 26, 10])?;
        // 8 bits a channel, RGB with alpha.
        chunk(out, b"IHDR", &[&w.to_be_bytes(), &h.to_be_bytes(), &[8, 6, 0, 0, 0]])?;
        let icc = crate::icc::or_srgb(profile);
        if !icc.bytes.is_empty() {
            chunk(out, b"iCCP", &[b"icc\0\0", &miniz_oxide::deflate::compress_to_vec_zlib(&icc.bytes, 6)])?;
        }
        let zip = Box::new(CompressorOxide::new(create_comp_flags_from_zip_params(6, 15, 0)));
        Ok(Self { out, zip, buf: vec![0; 1 << 16], line: w as usize * 4, above: vec![0; w as usize * 4] })
    }

    fn squeeze(&mut self, mut data: &[u8], flush: MZFlush) -> io::Result<()> {
        loop {
            let r = deflate(&mut self.zip, data, &mut self.buf, flush);
            data = &data[r.bytes_consumed..];
            if r.bytes_written > 0 {
                chunk(self.out, b"IDAT", &[&self.buf[..r.bytes_written]])?;
            }
            match r.status {
                Ok(MZStatus::StreamEnd) => return Ok(()),
                Ok(_) if flush == MZFlush::None && data.is_empty() => return Ok(()),
                Ok(_) => {}
                // Nothing more to be had without more to put in.
                Err(_) if flush == MZFlush::None && data.is_empty() => return Ok(()),
                Err(e) => return Err(io::Error::other(format!("PNG: {e:?}"))),
            }
        }
    }

    fn write(&mut self, px: &[u8]) -> io::Result<()> {
        let mut best = Vec::with_capacity(self.line + 1);
        let mut one = Vec::with_capacity(self.line + 1);
        for row in px.chunks_exact(self.line) {
            let mut least = u64::MAX;
            // As it is, less the pixel to the left, less the one above.
            for kind in 0..3u8 {
                one.clear();
                one.push(kind);
                one.extend(row.iter().enumerate().map(|(i, v)| {
                    v.wrapping_sub(match kind {
                        1 if i >= 4 => row[i - 4],
                        2 => self.above[i],
                        _ => 0,
                    })
                }));
                let sum = one[1..].iter().map(|v| (*v as i8).unsigned_abs() as u64).sum();
                if sum < least {
                    least = sum;
                    std::mem::swap(&mut one, &mut best);
                }
            }
            self.above.copy_from_slice(row);
            self.squeeze(&best, MZFlush::None)?;
        }
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        self.squeeze(&[], MZFlush::Finish)?;
        chunk(self.out, b"IEND", &[])
    }
}

/// Text as JSON writes it.
fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if (c as u32) < 32 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// Puts the JSON file beside the sheet.
pub fn write_json(png: &Path, text: &str) -> io::Result<()> {
    crate::io::write_atomic_with(&png.with_extension("json"), |out| out.write_all(text.as_bytes())).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sheet_has_every_drawing_in_its_place() {
        let dir = std::env::temp_dir().join(format!("fude-sheet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A pixel walks through the lower half of 8 x 6; frame 4 shows the second again.
        let picture = |n: usize| {
            let mut p = vec![0u8; 8 * 6 * 4];
            let at = ((3 + n / 4) * 8 + 2 + n % 4) * 4;
            p[at..at + 4].copy_from_slice(&[n as u8 * 40 + 10, 90, 7, 255]);
            p
        };
        let run = |layout: Layout| {
            let mut s = Sheet::new([8, 6], 12, layout);
            for (n, t) in [(0, 1), (1, 2), (2, 1), (2, 3), (1, 1), (5, 1)] {
                s.push(picture(n), t);
            }
            let path = dir.join("wa\"lk.png".replace('"', "_"));
            let mut json = String::new();
            crate::io::write_atomic_with(&path, |out| {
                json = s.write(out, "walk", &None)?;
                Ok(())
            })
            .unwrap();
            let img = image::open(&path).unwrap().into_rgba8();
            let numbers = |key: &str| json.split(&format!("\"{key}\": ")).skip(1).map(|p| p.split([',', ' ']).next().unwrap().to_string()).collect::<Vec<_>>();
            let frames: Vec<[u32; 4]> = json.split("\"frame\": { ").skip(1).map(|p| {
                let v: Vec<u32> = p.split('}').next().unwrap().split(',').map(|v| v.split(':').nth(1).unwrap().trim().parse().unwrap()).collect();
                [v[0], v[1], v[2], v[3]]
            }).collect();
            (img, frames, numbers("duration"), json)
        };
        let (img, frames, times, json) = run(Layout { cols: 0, gap: 0, trim: false });
        assert_eq!((img.dimensions(), frames.len()), ((16, 12), 5));
        assert_eq!(times, ["83", "167", "333", "84", "83"].map(String::from), "{json}");
        for (f, n) in frames.iter().zip([0, 1, 2, 1, 5]) {
            assert_eq!(image::imageops::crop_imm(&img, f[0], f[1], 8, 6).to_image().into_raw(), picture(n));
        }
        assert_eq!(frames[1], frames[3]);
        // Trimmed to 3 x 2 with two pixels between.
        let (img, frames, _, json) = run(Layout { cols: 3, gap: 2, trim: true });
        assert_eq!(img.dimensions(), (3 * 5 - 2, 2 * 4 - 2));
        assert_eq!(frames[4], [0, 4, 3, 2]);
        assert_eq!(img.get_pixel(frames[4][0] + 1, frames[4][1] + 1).0, [210, 90, 7, 255]);
        assert!(json.contains("\"trimmed\": true, \"spriteSourceSize\": { \"x\": 2, \"y\": 3, \"w\": 3, \"h\": 2 }"), "{json}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn names_are_safe_in_json() {
        assert_eq!(quoted("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }
}
