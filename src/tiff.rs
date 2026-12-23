//! TIFF, read and written strip by strip so the file is never in memory as a whole.
//!
//! Writing: `write` takes a `Spec` (colour model, 8, 16 or 32 bit samples, alpha, ICC
//! profile) and asks for one row of samples at a time. `export` is the 8 bit RGB one.
//! Reading: `Tiff::open` reads the header, `Tiff::decode` hands out rows of samples as the
//! file has them, `load` turns those into fude's 8 bit pixels.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Colour models, with the number TIFF uses for them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Color {
    /// Grey where 0 is white (old scans).
    GrayInverted = 0,
    Gray = 1,
    Rgb = 2,
    Palette = 3,
    /// Ink amounts, 0 is no ink.
    Cmyk = 5,
}

impl Color {
    pub fn channels(self) -> usize {
        match self {
            Color::Rgb => 3,
            Color::Cmyk => 4,
            _ => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Alpha {
    None,
    /// Colour already multiplied by alpha.
    Premultiplied,
    Straight,
}

/// What to write.
pub struct Spec<'a> {
    pub w: u32,
    pub h: u32,
    pub color: Color,
    pub alpha: Alpha,
    /// 8 or 16 (unsigned) or 32 (float) per sample.
    pub bits: u16,
    pub icc: Option<&'a [u8]>,
    pub dpi: f32,
}

impl Spec<'_> {
    pub fn row_bytes(&self) -> usize {
        self.w as usize * (self.color.channels() + (self.alpha != Alpha::None) as usize) * self.bits as usize / 8
    }
}

/// About this much per strip: small enough to stream, large enough to pack well.
const STRIP: usize = 256 << 10;

/// Writes a TIFF, deflate packed. `row(y, buf)` fills `buf` (`Spec::row_bytes` long) with
/// the samples of row `y`, interleaved, little endian, alpha last.
pub fn write<W: Write + Seek>(out: &mut W, s: &Spec, mut row: impl FnMut(u32, &mut [u8])) -> std::io::Result<()> {
    let bad = |m: &str| std::io::Error::other(m.to_string());
    if !matches!(s.bits, 8 | 16 | 32) || s.color == Color::Palette || s.w == 0 || s.h == 0 {
        return Err(bad("this kind of TIFF cannot be written"));
    }
    let rb = s.row_bytes();
    let samples = s.color.channels() + (s.alpha != Alpha::None) as usize;
    let per_strip = (STRIP / rb).clamp(1, s.h as usize) as u32;
    // The header's pointer to the tags is filled in at the end.
    out.write_all(b"II\x2a\0\0\0\0\0")?;
    let mut pos = 8u64;
    let (mut offsets, mut counts) = (Vec::new(), Vec::new());
    let mut buf = vec![0u8; rb * per_strip as usize];
    let mut y = 0;
    while y < s.h {
        let n = per_strip.min(s.h - y);
        let part = &mut buf[..rb * n as usize];
        for (k, line) in part.chunks_exact_mut(rb).enumerate() {
            row(y + k as u32, line);
            // Each sample as the difference to the pixel before it.
            match s.bits {
                8 => (samples..rb).rev().for_each(|i| line[i] = line[i].wrapping_sub(line[i - samples])),
                16 => {
                    for i in (samples..rb / 2).rev() {
                        let v = u16::from_le_bytes([line[i * 2], line[i * 2 + 1]]).wrapping_sub(u16::from_le_bytes([line[(i - samples) * 2], line[(i - samples) * 2 + 1]]));
                        line[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
                    }
                }
                _ => {}
            }
        }
        let packed = miniz_oxide::deflate::compress_to_vec_zlib(part, 3);
        if pos + packed.len() as u64 > u32::MAX as u64 - (1 << 20) {
            return Err(bad("the picture needs more than the 4 GB a TIFF can hold"));
        }
        out.write_all(&packed)?;
        offsets.push(pos as u32);
        counts.push(packed.len() as u32);
        pos += packed.len() as u64;
        y += n;
    }
    drop(buf);

    let shorts = |v: &[u16]| (3u16, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
    let longs = |v: &[u32]| (4u16, v.len() as u32, v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>());
    let res = {
        let (t, _, v) = longs(&[(s.dpi.max(1.0) * 100.0).round() as u32, 100]);
        (t + 1, 1, v)
    };
    let mut tags = vec![
        (256u16, longs(&[s.w])),
        (257, longs(&[s.h])),
        (258, shorts(&vec![s.bits; samples])),
        (259, shorts(&[8])),
        (262, shorts(&[s.color as u16])),
        (273, longs(&offsets)),
        (277, shorts(&[samples as u16])),
        (278, longs(&[per_strip])),
        (279, longs(&counts)),
        (282, res.clone()),
        (283, res),
        (284, shorts(&[1])),
        (296, shorts(&[2])),
        (317, shorts(&[if s.bits == 32 { 1 } else { 2 }])),
    ];
    if s.alpha != Alpha::None {
        tags.push((338, shorts(&[if s.alpha == Alpha::Premultiplied { 1 } else { 2 }])));
    }
    if s.bits == 32 {
        tags.push((339, shorts(&vec![3; samples])));
    }
    if let Some(p) = s.icc {
        tags.push((34675, (7, p.len() as u32, p.to_vec())));
    }
    // Tags start on an even byte; values over 4 bytes follow the list.
    let pad = (pos & 1) as usize;
    let dir_at = pos + pad as u64;
    let mut dir = (tags.len() as u16).to_le_bytes().to_vec();
    let mut extra: Vec<u8> = Vec::new();
    let extra_at = dir_at + 2 + tags.len() as u64 * 12 + 4;
    for (tag, (ty, n, mut v)) in tags {
        dir.extend_from_slice(&tag.to_le_bytes());
        dir.extend_from_slice(&ty.to_le_bytes());
        dir.extend_from_slice(&n.to_le_bytes());
        if v.len() <= 4 {
            v.resize(4, 0);
            dir.extend_from_slice(&v);
        } else {
            dir.extend_from_slice(&((extra_at + extra.len() as u64) as u32).to_le_bytes());
            extra.append(&mut v);
            extra.resize(extra.len().next_multiple_of(2), 0);
        }
    }
    if extra_at + extra.len() as u64 > u32::MAX as u64 {
        return Err(bad("the picture needs more than the 4 GB a TIFF can hold"));
    }
    out.write_all(&[0][..pad])?;
    out.write_all(&dir)?;
    out.write_all(&[0; 4])?;
    out.write_all(&extra)?;
    out.seek(SeekFrom::Start(4))?;
    out.write_all(&(dir_at as u32).to_le_bytes())?;
    out.seek(SeekFrom::End(0))?;
    Ok(())
}

/// The flat picture (premultiplied RGBA) as 8 bit RGB, with alpha only where it is needed.
pub fn export(path: &Path, rgba: &[u8], w: u32, h: u32, profile: &crate::icc::DocProfile) -> Result<(), String> {
    let opaque = rgba.chunks_exact(4).all(|p| p[3] == 255);
    let profile = crate::icc::or_srgb(profile);
    let spec = Spec { w, h, color: Color::Rgb, alpha: if opaque { Alpha::None } else { Alpha::Straight }, bits: 8, icc: Some(&profile.bytes), dpi: 72.0 };
    let stride = w as usize * 4;
    crate::io::write_atomic_with(path, |f| {
        write(f, &spec, |y, line| {
            let src = &rgba[y as usize * stride..][..stride];
            if opaque {
                line.chunks_exact_mut(3).zip(src.chunks_exact(4)).for_each(|(d, s)| d.copy_from_slice(&s[..3]));
            } else {
                line.copy_from_slice(src);
                crate::io::unpremultiply(line);
            }
        })
    })
}

/// A TIFF's first picture, header read, pixels still in the file.
pub struct Tiff<R = File> {
    file: R,
    len: u64,
    big: bool,
    pub w: u32,
    pub h: u32,
    pub color: Color,
    pub alpha: Alpha,
    /// 1, 2, 4, 8, 16 or 32.
    pub bits: u16,
    pub float: bool,
    /// Samples per pixel in the file, colour first; may be more than colour and alpha.
    pub samples: usize,
    /// The colour profile.
    pub icc: Option<Vec<u8>>,
    /// How the picture is turned, 1 to 8 as in EXIF.
    pub orientation: u16,
    /// Red, green and blue tables one after another, 16 bit (`Palette` only).
    palette: Vec<u16>,
    compression: u16,
    predictor: u16,
    planar: bool,
    tiled: bool,
    chunk: (u32, u32),
    offsets: Vec<u32>,
    counts: Vec<u32>,
    /// More pages follow; only the first one is read.
    pages: bool,
    /// Photoshop put its layers in too; only the flat picture is read.
    photoshop_layers: bool,
}

const BAD: &str = "the TIFF file is damaged";

impl Tiff {
    pub fn open(path: &Path) -> Result<Tiff, String> {
        Tiff::new(File::open(path).map_err(|e| e.to_string())?)
    }
}

impl<R: Read + Seek> Tiff<R> {
    pub fn new(mut file: R) -> Result<Tiff<R>, String> {
        let len = file.seek(SeekFrom::End(0)).and_then(|n| file.rewind().map(|_| n)).map_err(|e| e.to_string())?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).map_err(|_| BAD)?;
        let big = match &head[..2] {
            b"II" => false,
            b"MM" => true,
            _ => return Err("this is not a TIFF file".into()),
        };
        let u16_at = |b: &[u8], i: usize| if big { u16::from_be_bytes([b[i], b[i + 1]]) } else { u16::from_le_bytes([b[i], b[i + 1]]) };
        let u32_at = |b: &[u8], i: usize| {
            let v = [b[i], b[i + 1], b[i + 2], b[i + 3]];
            if big { u32::from_be_bytes(v) } else { u32::from_le_bytes(v) }
        };
        match u16_at(&head, 2) {
            42 => {}
            43 => return Err("BigTIFF files (over 4 GB) are not supported".into()),
            _ => return Err("this is not a TIFF file".into()),
        }
        let mut at = |pos: u64, n: usize| -> Result<Vec<u8>, String> {
            if pos + n as u64 > len {
                return Err(BAD.into());
            }
            let mut b = vec![0; n];
            file.seek(SeekFrom::Start(pos)).and_then(|_| file.read_exact(&mut b)).map_err(|e| e.to_string())?;
            Ok(b)
        };
        let dir_at = u32_at(&head, 4) as u64;
        let n = u16_at(&at(dir_at, 2)?, 0) as usize;
        let dir = at(dir_at + 2, n * 12 + 4)?;
        let find = |tag: u16| dir[..n * 12].chunks_exact(12).find(|e| u16_at(e, 0) == tag);
        // A tag's raw bytes and type.
        let mut raw = |tag: u16| -> Result<Option<(u16, Vec<u8>)>, String> {
            let Some(e) = find(tag) else { return Ok(None) };
            let ty = u16_at(e, 2);
            let size = match ty {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 | 13 => 4,
                _ => 8,
            };
            let bytes = u32_at(e, 4) as usize * size;
            Ok(Some((ty, if bytes <= 4 { e[8..8 + bytes].to_vec() } else { at(u32_at(e, 8) as u64, bytes)? })))
        };
        let mut nums = |tag: u16| -> Result<Vec<u32>, String> {
            Ok(match raw(tag)? {
                Some((1, v)) => v.iter().map(|&b| b as u32).collect(),
                Some((3, v)) => v.chunks_exact(2).map(|b| u16_at(b, 0) as u32).collect(),
                Some((4, v)) => v.chunks_exact(4).map(|b| u32_at(b, 0)).collect(),
                _ => Vec::new(),
            })
        };
        let mut one = |tag: u16, default: u32| -> Result<u32, String> { Ok(nums(tag)?.first().copied().unwrap_or(default)) };

        let (w, h) = (one(256, 0)?, one(257, 0)?);
        if w == 0 || h == 0 || w > 32768 || h > 32768 {
            return Err(format!("{w} x {h} is not a picture size fude can open"));
        }
        let samples = one(277, 1)? as usize;
        let compression = one(259, 1)? as u16;
        let photometric = one(262, 1)?;
        let predictor = one(317, 1)? as u16;
        let planar = one(284, 1)? == 2 && samples > 1;
        let orientation = one(274, 1)? as u16;
        let format = one(339, 1)?;
        let tiled = find(322).is_some();
        let chunk = if tiled { (one(322, 0)?, one(323, 0)?) } else { (w, one(278, h)?.clamp(1, h)) };
        let depths = nums(258)?;
        let bits = depths.first().copied().unwrap_or(1) as u16;
        let extra = nums(338)?;
        let offsets = nums(if tiled { 324 } else { 273 })?;
        let mut counts = nums(if tiled { 325 } else { 279 })?;
        let palette: Vec<u16> = if photometric == 3 { nums(320)?.iter().map(|&v| v as u16).collect() } else { Vec::new() };

        let color = match photometric {
            0 => Color::GrayInverted,
            1 => Color::Gray,
            2 => Color::Rgb,
            3 => Color::Palette,
            5 => Color::Cmyk,
            6 => return Err("TIFF files in YCbCr colour are not supported".into()),
            8..=10 => return Err("TIFF files in Lab colour are not supported".into()),
            p => return Err(format!("TIFF colour model {p} is not supported")),
        };
        match compression {
            1 | 5 | 8 | 32946 | 32773 => {}
            2..=4 => return Err("fax compressed TIFF files are not supported".into()),
            6 | 7 => return Err("JPEG compressed TIFF files are not supported".into()),
            c => return Err(format!("TIFF compression {c} is not supported")),
        }
        let float = format == 3;
        let small = matches!(bits, 1 | 2 | 4) && color.channels() == 1 && samples == 1 && predictor == 1;
        let depth_ok = if float { bits == 32 } else { matches!(bits, 8 | 16 | 32) || small };
        if !depth_ok || format == 2 || depths.iter().any(|&d| d != bits as u32) || (color == Color::Palette && bits > 8) {
            return Err(format!("TIFF files with {bits} bit {} samples are not supported", if float { "float" } else { "" }).replace("  ", " "));
        }
        if !matches!((predictor, float), (1, _) | (2, false) | (3, true)) {
            return Err(format!("TIFF predictor {predictor} is not supported"));
        }
        let c = color.channels();
        // Tiles are at most the picture rounded up, small pictures aside.
        if tiled && chunk.0 as u64 * chunk.1 as u64 > (w as u64 * h as u64).max(1 << 20) * 4 {
            return Err(BAD.into());
        }
        if samples < c || samples > 64 || chunk.0 == 0 || chunk.1 == 0 || chunk.0 > 1 << 16 || chunk.1 > 1 << 16 {
            return Err(BAD.into());
        }
        if color == Color::Palette && palette.len() < 3 << bits {
            return Err(BAD.into());
        }
        let alpha = match extra.first() {
            Some(1) if samples > c => Alpha::Premultiplied,
            Some(2) if samples > c => Alpha::Straight,
            _ => Alpha::None,
        };
        // Empty LZW strips pack a little tighter than deflate, hence the four.
        let (rows, wide) = (chunk.1 as u64, chunk.0 as u64);
        let row = wide * samples as u64 * bits as u64 / 8;
        let whole = w as u64 * h as u64 * samples as u64 * bits as u64 / 8;
        crate::guard::packed(whole.max(row * rows), len.saturating_mul(4))?;
        let need = w.div_ceil(chunk.0) as usize * h.div_ceil(chunk.1) as usize * if planar { samples } else { 1 };
        if offsets.len() < need {
            return Err(BAD.into());
        }
        if counts.len() < need {
            // Old files leave the sizes out; only fine when nothing is packed.
            if compression != 1 {
                return Err(BAD.into());
            }
            counts = vec![u32::MAX; need];
        }
        let icc = raw(34675)?.map(|(_, v)| v).filter(|v| !v.is_empty());
        let photoshop_layers = find(37724).is_some_and(|e| u32_at(e, 4) > 64);
        let pages = u32_at(&dir, n * 12) != 0;
        Ok(Tiff { file, len, big, w, h, color, alpha, bits, float, samples, icc, orientation, palette, compression, predictor, planar, tiled, chunk, offsets, counts, pages, photoshop_layers })
    }

    /// Decodes the picture strip by strip (or tile by tile). `sink(x, y, row)` gets part of
    /// row `y` from column `x` on: interleaved samples, 16 and 32 bit ones little endian.
    pub fn decode(&mut self, mut sink: impl FnMut(u32, u32, &[u8])) -> Result<(), String> {
        let (cw, ch) = self.chunk;
        let planes = if self.planar { self.samples } else { 1 };
        let spp = if self.planar { 1 } else { self.samples };
        let bytes = self.bits as usize / 8;
        let stride = (cw as usize * spp * self.bits as usize).div_ceil(8);
        let (across, down) = (self.w.div_ceil(cw), self.h.div_ceil(ch));
        let (mut packed, mut plain) = (Vec::new(), Vec::new());
        let mut woven = if planes > 1 { vec![0u8; stride * planes * ch.min(self.h) as usize] } else { Vec::new() };
        let mut tmp = Vec::new();
        for cy in 0..down {
            // A last strip is short, a tile always has its full size.
            let rows = ch.min(self.h - cy * ch) as usize;
            for cx in 0..across {
                for p in 0..planes {
                    let i = p * (across * down) as usize + (cy * across + cx) as usize;
                    let want = stride * if self.tiled { ch as usize } else { rows };
                    let at = self.offsets[i] as u64;
                    let n = if self.compression == 1 { want as u64 } else { self.counts[i] as u64 }.min(self.len.saturating_sub(at));
                    packed.resize(n as usize, 0);
                    self.file.seek(SeekFrom::Start(at)).and_then(|_| self.file.read_exact(&mut packed)).map_err(|_| BAD)?;
                    match self.compression {
                        1 => std::mem::swap(&mut plain, &mut packed),
                        5 => lzw(&packed, &mut plain, want)?,
                        32773 => packbits(&packed, &mut plain, want),
                        _ => {
                            plain = match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&packed, want) {
                                Ok(v) => v,
                                // Longer than it should be: what fits is what counts.
                                Err(e) if e.output.len() >= want => e.output,
                                Err(_) => return Err(BAD.into()),
                            }
                        }
                    }
                    // A strip cut short keeps what it has, the rest stays empty.
                    plain.resize(want, 0);
                    for line in plain[..stride * rows].chunks_exact_mut(stride) {
                        self.undo(line, spp, &mut tmp);
                    }
                    if planes > 1 {
                        for (k, s) in plain[..stride * rows].chunks_exact(bytes).enumerate() {
                            woven[(k * planes + p) * bytes..][..bytes].copy_from_slice(s);
                        }
                    }
                }
                let (x, wide) = (cx * cw, cw.min(self.w - cx * cw) as usize);
                let (src, st) = if planes > 1 { (&woven, stride * planes) } else { (&plain, stride) };
                let used = (wide * self.samples * self.bits as usize).div_ceil(8);
                for r in 0..rows {
                    sink(x, cy * ch + r as u32, &src[r * st..][..used]);
                }
            }
        }
        Ok(())
    }

    /// Byte order and predictor of one row, in place.
    fn undo(&self, line: &mut [u8], spp: usize, tmp: &mut Vec<u8>) {
        let bytes = self.bits as usize / 8;
        if self.predictor == 3 {
            // Differences over the bytes, which are sorted by significance.
            (spp..line.len()).for_each(|i| line[i] = line[i].wrapping_add(line[i - spp]));
            tmp.clear();
            tmp.extend_from_slice(line);
            let n = line.len() / 4;
            for i in 0..n {
                (0..4).for_each(|b| line[i * 4 + 3 - b] = tmp[b * n + i]);
            }
            return;
        }
        if self.big && bytes > 1 {
            line.chunks_exact_mut(bytes).for_each(|s| s.reverse());
        }
        if self.predictor != 2 {
            return;
        }
        match bytes {
            1 => (spp..line.len()).for_each(|i| line[i] = line[i].wrapping_add(line[i - spp])),
            2 => {
                for i in spp..line.len() / 2 {
                    let v = u16::from_le_bytes([line[i * 2], line[i * 2 + 1]]).wrapping_add(u16::from_le_bytes([line[(i - spp) * 2], line[(i - spp) * 2 + 1]]));
                    line[i * 2..i * 2 + 2].copy_from_slice(&v.to_le_bytes());
                }
            }
            _ => {
                let g = |l: &[u8], i: usize| u32::from_le_bytes([l[i * 4], l[i * 4 + 1], l[i * 4 + 2], l[i * 4 + 3]]);
                for i in spp..line.len() / 4 {
                    let v = g(line, i).wrapping_add(g(line, i - spp));
                    line[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
}

/// What the reader left aside in this file, for the status line (None for other files).
pub fn note(path: &Path) -> Option<&'static str> {
    let mut t = Tiff::open(path).ok().filter(|_| crate::io::is_tiff(path))?;
    if t.photoshop_layers {
        Some("its Photoshop layers were not read, this is the flat picture")
    } else if t.pages {
        Some("it has several pages, this is the first")
    } else if t.color == Color::Cmyk {
        Some(crate::cmyk::Ink::new(t.icc.take(), false).note())
    } else {
        None
    }
}

/// TIFF's LZW: codes from the high bit down, widths change one code early. Every string is
/// a stretch of what is already out, so the table only holds where it starts and its length.
fn lzw(src: &[u8], out: &mut Vec<u8>, max: usize) -> Result<(), String> {
    out.clear();
    if src.starts_with(&[0]) && src.get(1).is_some_and(|b| b & 1 == 1) {
        return Err("old style LZW TIFF files are not supported".into());
    }
    let mut table = [(0u32, 0u32); 4096];
    let (mut next, mut width) = (258usize, 9u32);
    let mut prev: Option<(u32, u32)> = None;
    let (mut acc, mut have) = (0u32, 0u32);
    let mut bytes = src.iter();
    while out.len() < max {
        while have < width {
            // Cut short: keep what is there.
            let Some(&b) = bytes.next() else { return Ok(()) };
            acc = acc << 8 | b as u32;
            have += 8;
        }
        have -= width;
        let code = (acc >> have) as usize & ((1 << width) - 1);
        acc &= (1 << have) - 1;
        match code {
            256 => {
                (next, width, prev) = (258, 9, None);
                continue;
            }
            257 => return Ok(()),
            _ => {}
        }
        let start = out.len() as u32;
        if let Some((s, n)) = prev {
            // The string before plus the first byte of this one, which comes right after it.
            if next < 4096 {
                table[next] = (s, n + 1);
                next += 1;
            }
        }
        if code < 256 {
            out.push(code as u8);
        } else {
            if code >= next {
                return Err(BAD.into());
            }
            let (s, n) = table[code];
            for i in s..s + n {
                out.push(out[i as usize]);
            }
        }
        prev = Some((start, out.len() as u32 - start));
        if next + 1 >= 1 << width && width < 12 {
            width += 1;
        }
    }
    Ok(())
}

fn packbits(src: &[u8], out: &mut Vec<u8>, max: usize) {
    out.clear();
    let mut i = 0;
    while i < src.len() && out.len() < max {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let end = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            let Some(&b) = src.get(i) else { return };
            out.resize(out.len() + 1 + n.unsigned_abs() as usize, b);
            i += 1;
        }
    }
}

/// Opens a TIFF as premultiplied 8 bit RGBA, turned upright. CMYK becomes sRGB through its
/// profile; float samples are taken as linear light, as Photoshop writes them.
pub fn load(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    load_with_profile(path).map(|(w, h, px, ..)| (w, h, px))
}

/// The same with the picture's ICC profile, and whether it is grey. Float pictures are
/// linear and come out as sRGB, so their profile is left out.
#[allow(clippy::type_complexity)]
pub fn load_with_profile(path: &Path) -> Result<(u32, u32, Vec<u8>, Option<Vec<u8>>, bool), String> {
    pixels(Tiff::open(path)?)
}

#[allow(clippy::type_complexity)]
pub(crate) fn pixels<R: Read + Seek>(mut t: Tiff<R>) -> Result<(u32, u32, Vec<u8>, Option<Vec<u8>>, bool), String> {
    let (icc, gray) = (t.icc.take().filter(|_| !t.float), matches!(t.color, Color::Gray | Color::GrayInverted));
    let (w, h) = (t.w as usize, t.h as usize);
    let turned = (5..=8).contains(&t.orientation);
    let (ow, oh) = if turned { (h, w) } else { (w, h) };
    crate::guard::room(ow as u64 * oh as u64 * 4)?;
    let mut out = vec![0u8; ow * oh * 4];
    // Ink takes all four bytes of a pixel until it is RGB, so its transparency waits here.
    let ink = (t.color == Color::Cmyk).then(|| crate::cmyk::Ink::new(icc.clone(), false));
    let icc = icc.filter(|_| ink.is_none());
    let mut clear = vec![0u8; if ink.is_some() && t.alpha != Alpha::None { ow * oh } else { 0 }];
    let (color, bits, float, samples, alpha, turn) = (t.color, t.bits as usize, t.float, t.samples, t.alpha, t.orientation);
    let palette = std::mem::take(&mut t.palette);
    let encode = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let v = if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (v * 255.0 + 0.5) as u8
    };
    t.decode(|x0, y, row| {
        // Sample `i` of the row as 8 bit.
        let get = |i: usize, linear: bool| -> u8 {
            match bits {
                8 => row[i],
                16 => ((u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]) as u32 + 128) / 257) as u8,
                32 if float => {
                    let v = f32::from_le_bytes([row[i * 4], row[i * 4 + 1], row[i * 4 + 2], row[i * 4 + 3]]);
                    if linear { encode(v) } else { (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8 }
                }
                32 => row[i * 4 + 3],
                b => row[i * b / 8] >> (8 - b - i * b % 8) & ((1 << b) - 1),
            }
        };
        let n = row.len() * 8 / (samples * bits);
        for k in 0..n.min(w - x0 as usize) {
            let (x, y) = (x0 as usize + k, y as usize);
            let i = k * samples;
            // Up to 4 bits a grey sample still needs spreading to 0..255.
            let grey = |v: u8| if bits < 8 { (v as u32 * 255 / ((1 << bits) - 1)) as u8 } else { v };
            let mut px = match color {
                Color::Gray => [grey(get(i, true)); 3],
                Color::GrayInverted => [255 - grey(get(i, true)); 3],
                Color::Rgb => [get(i, true), get(i + 1, true), get(i + 2, true)],
                Color::Palette => {
                    let (v, n) = (get(i, false) as usize, 1 << bits);
                    [0, 1, 2].map(|c| (palette[c * n + v] >> 8) as u8)
                }
                Color::Cmyk => [0; 3],
            };
            let a = if alpha == Alpha::None { 255 } else { get(i + color.channels(), false) };
            match alpha {
                Alpha::Straight => px = px.map(|v| ((v as u32 * a as u32 + 127) / 255) as u8),
                Alpha::Premultiplied => px = px.map(|v| v.min(a)),
                Alpha::None => {}
            }
            let (dx, dy) = match turn {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                8 => (y, w - 1 - x),
                _ => (x, y),
            };
            let at = dy * ow + dx;
            if color == Color::Cmyk {
                let mut c = [0, 1, 2, 3].map(|c| get(i + c, false));
                if alpha == Alpha::Premultiplied && a > 0 {
                    c = c.map(|v| (v as u32 * 255 / a as u32).min(255) as u8);
                }
                out[at * 4..][..4].copy_from_slice(&c);
                if alpha != Alpha::None {
                    clear[at] = a;
                }
                continue;
            }
            out[at * 4..][..4].copy_from_slice(&[px[0], px[1], px[2], a]);
        }
    })?;
    if let Some(ink) = ink {
        ink.to_rgb(crate::depth::Depth::U8, &mut out, 1.0);
        if alpha != Alpha::None {
            out.chunks_exact_mut(4).zip(&clear).for_each(|(p, a)| p[3] = *a);
            crate::io::premultiply(&mut out);
        }
    }
    Ok((ow as u32, oh as u32, out, icc, gray))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("fude-tiff-{name}-{}.tif", std::process::id()))
    }

    fn round(s: &Spec, sample: impl Fn(usize) -> Vec<u8>) -> (Tiff, Vec<u8>, Vec<u8>) {
        let path = temp(&format!("{:?}{}{:?}", s.color, s.bits, s.alpha));
        let n = s.row_bytes() * 8 / s.bits as usize;
        let want: Vec<u8> = (0..n * s.h as usize).flat_map(&sample).collect();
        let rb = s.row_bytes();
        write(&mut File::create(&path).unwrap(), s, |y, l| l.copy_from_slice(&want[y as usize * rb..][..rb])).unwrap();
        let mut t = Tiff::open(&path).unwrap();
        let mut got = vec![0; want.len()];
        t.decode(|x, y, row| {
            assert_eq!(x, 0);
            got[y as usize * rb..][..rb].copy_from_slice(row);
        })
        .unwrap();
        let _ = std::fs::remove_file(&path);
        (t, want, got)
    }

    #[test]
    fn every_kind_round_trips() {
        // Tall enough for several strips.
        for (color, alpha, bits) in [
            (Color::Rgb, Alpha::Straight, 8),
            (Color::Rgb, Alpha::None, 16),
            (Color::Cmyk, Alpha::Straight, 16),
            (Color::Cmyk, Alpha::None, 8),
            (Color::Gray, Alpha::Premultiplied, 32),
        ] {
            let icc = vec![7u8; 333];
            let s = Spec { w: 301, h: 500, color, alpha, bits, icc: Some(&icc), dpi: 300.0 };
            let (t, want, got) = round(&s, |i| match bits {
                8 => vec![(i * 7 / 3) as u8],
                16 => ((i * 77) as u16).to_le_bytes().to_vec(),
                _ => (i as f32 * 0.001).to_le_bytes().to_vec(),
            });
            assert_eq!((t.w, t.h, t.color, t.alpha, t.bits, t.float), (301, 500, color, alpha, bits, bits == 32));
            assert_eq!(t.icc.as_deref(), Some(&icc[..]));
            assert!(t.offsets.len() > 1 || s.row_bytes() * 500 < STRIP);
            assert!(want == got, "{color:?} {bits}");
        }
    }

    #[test]
    fn export_keeps_the_picture() {
        let path = temp("export");
        for a in [255u8, 90] {
            let mut px: Vec<u8> = (0..64u32 * 40).flat_map(|i| [(i * 3) as u8, (i / 7) as u8, 200, a]).collect();
            crate::io::premultiply(&mut px);
            export(&path, &px, 64, 40, &None).unwrap();
            assert_eq!(Tiff::open(&path).unwrap().alpha == Alpha::None, a == 255);
            let (w, h, back) = load(&path).unwrap();
            assert_eq!((w, h), (64, 40));
            assert!(px.iter().zip(&back).all(|(p, q)| p.abs_diff(*q) <= 1));
        }
        let _ = std::fs::remove_file(&path);
    }

    /// Big endian, tiles, one plane per colour, 16 bit, turned a quarter: put together by
    /// hand from the specification.
    #[test]
    fn tiles_planes_and_byte_order() {
        let (w, h) = (20usize, 10usize);
        let val = |x: usize, y: usize, c: usize| (x * 8 + y * 9 + c * 5) as u16 * 257;
        let mut b = b"MM\0\x2a\0\0\0\0".to_vec();
        let mut offs = Vec::new();
        for c in 0..3 {
            for t in 0..2 {
                offs.push(b.len() as u32);
                for y in 0..16 {
                    for x in 0..16 {
                        b.extend_from_slice(&val(t * 16 + x, y, c).to_be_bytes());
                    }
                }
            }
        }
        let bits_at = b.len() as u32;
        [16u16; 3].iter().for_each(|v| b.extend_from_slice(&v.to_be_bytes()));
        let offs_at = b.len() as u32;
        offs.iter().for_each(|v| b.extend_from_slice(&v.to_be_bytes()));
        let counts_at = b.len() as u32;
        (0..6).for_each(|_| b.extend_from_slice(&512u32.to_be_bytes()));
        let dir = b.len() as u32;
        b[4..8].copy_from_slice(&dir.to_be_bytes());
        let tags = [
            (256u16, 4u16, 1u32, w as u32),
            (257, 4, 1, h as u32),
            (258, 3, 3, bits_at),
            (259, 3, 1, 1 << 16),
            (262, 3, 1, 2 << 16),
            (274, 3, 1, 6 << 16),
            (277, 3, 1, 3 << 16),
            (284, 3, 1, 2 << 16),
            (322, 3, 1, 16 << 16),
            (323, 3, 1, 16 << 16),
            (324, 4, 6, offs_at),
            (325, 4, 6, counts_at),
        ];
        b.extend_from_slice(&(tags.len() as u16).to_be_bytes());
        for (t, ty, n, v) in tags {
            b.extend_from_slice(&t.to_be_bytes());
            b.extend_from_slice(&ty.to_be_bytes());
            b.extend_from_slice(&n.to_be_bytes());
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&[0; 4]);
        let path = temp("tiles");
        std::fs::write(&path, &b).unwrap();
        let (ow, oh, px) = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((ow, oh), (10, 20));
        for y in 0..h {
            for x in 0..w {
                let p = &px[(x * 10 + (h - 1 - y)) * 4..][..4];
                let want = [0, 1, 2].map(|c| (val(x, y, c) / 257) as u8);
                assert_eq!(p, [want[0], want[1], want[2], 255], "{x},{y}");
            }
        }
    }

    /// Files written by libtiff, each next to the picture it holds.
    #[test]
    fn libtiff_files_read() {
        let dir = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/tiff"));
        let mut n = 0;
        for f in std::fs::read_dir(dir).unwrap().flatten().map(|f| f.path()).filter(|p| crate::io::is_tiff(p)) {
            let (w, h, got) = load(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
            let crate::io::Picture { w: ww, h: wh, rgba: want, .. } = crate::io::import_image(&f.with_extension("png")).unwrap();
            assert_eq!((w, h), (ww, wh), "{}", f.display());
            let off = got.iter().zip(&want).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(off <= 1, "{}: off by {off}", f.display());
            n += 1;
        }
        assert!(n >= 4);
    }

    #[test]
    fn damaged_files_say_so() {
        let path = temp("bad");
        let px = vec![200u8; 50 * 50 * 4];
        export(&path, &px, 50, 50, &None).unwrap();
        let whole = std::fs::read(&path).unwrap();
        // Any cut and any flipped byte gives a message or a picture, never a panic.
        for i in 0..whole.len() {
            std::fs::write(&path, &whole[..i]).unwrap();
            let _ = load(&path);
        }
        for i in 0..whole.len() {
            let mut b = whole.clone();
            b[i] ^= 0x55;
            std::fs::write(&path, &b).unwrap();
            // A flipped size could ask for gigabytes; that is not what this checks.
            if Tiff::open(&path).is_ok_and(|t| t.w as u64 * t.h as u64 <= 1 << 22) {
                let _ = load(&path);
            }
        }
        let _ = std::fs::remove_file(&path);
    }
}
