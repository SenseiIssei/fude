//! OpenRaster (.ora, read and write) and Krita (.kra, read): layers, groups, blend modes,
//! opacity and visibility. What a format cannot hold comes back as a short note.

use crate::depth::Depth;
use crate::guard;
use crate::icc::{self, DocProfile, Embedded};
use crate::io::{DocData, LayerData, premultiply, unpremultiply};
use crate::zip::{Node, ZipReader, ZipWriter, escape, parse_xml};
use std::path::Path;

/// Krita's composite op ids by fude blend index (`canvas::BLEND_NAMES`).
const KRITA_OPS: [&str; 31] = [
    "normal", "multiply", "screen", "overlay", "darken", "lighten", "dodge", "burn", "hard_light", "soft_light_svg",
    "diff", "exclusion", "add", "subtract", "hue", "saturation", "color", "luminize", "linear_burn", "linear light",
    "vivid_light", "pin_light", "hard_mix_photoshop", "divide", "darker color", "lighter color", "dissolve",
    "grain_merge", "grain_extract", "easy dodge", "gamma_dark",
];

/// OpenRaster's own names for the modes it has (the rest are written as krita:...).
const SVG_OPS: [(u32, &str); 16] = [
    (0, "src-over"),
    (1, "multiply"),
    (2, "screen"),
    (3, "overlay"),
    (4, "darken"),
    (5, "lighten"),
    (6, "color-dodge"),
    (7, "color-burn"),
    (8, "hard-light"),
    (9, "soft-light"),
    (10, "difference"),
    (12, "plus"),
    (14, "hue"),
    (15, "saturation"),
    (16, "color"),
    (17, "luminosity"),
];

fn krita_blend(id: &str) -> Option<u32> {
    let alias = match id {
        "soft_light" => Some(9),
        "linear_dodge" => Some(12),
        "hard mix" => Some(22),
        _ => None,
    };
    alias.or_else(|| KRITA_OPS.iter().position(|o| *o == id).map(|i| i as u32))
}

fn ora_blend(op: &str) -> Option<u32> {
    if let Some(s) = op.strip_prefix("svg:") {
        SVG_OPS.iter().find(|(_, n)| *n == s).map(|(i, _)| *i)
    } else if let Some(k) = op.strip_prefix("krita:") {
        krita_blend(k)
    } else {
        None
    }
}

fn ora_op(blend: u32) -> String {
    match SVG_OPS.iter().find(|(i, _)| *i == blend) {
        Some((_, n)) => format!("svg:{n}"),
        None => format!("krita:{}", KRITA_OPS.get(blend as usize).unwrap_or(&"normal")),
    }
}

/// Notes on what was left out, counted by kind so a big file gives a short list.
#[derive(Default)]
pub struct Notes(Vec<(String, usize)>);

impl Notes {
    pub fn add(&mut self, what: impl Into<String>) {
        let what = what.into();
        match self.0.iter_mut().find(|(w, _)| *w == what) {
            Some((_, n)) => *n += 1,
            None => self.0.push((what, 1)),
        }
    }

    pub fn text(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let parts: Vec<String> = self.0.iter().map(|(w, n)| if *n > 1 { format!("{w} ({n}x)") } else { w.clone() }).collect();
        Some(parts.join("; "))
    }
}

/// Builds the layer list bottom to top from a tree read top first.
struct Builder {
    w: u32,
    h: u32,
    layers: Vec<LayerData>,
    active: Option<usize>,
    /// The document's profile once one turned up, and each pixel layer's own.
    profile: DocProfile,
    own: Vec<(usize, DocProfile)>,
}

impl Builder {
    fn new(w: u32, h: u32) -> Self {
        Builder { w, h, layers: Vec::new(), active: None, profile: None, own: Vec::new() }
    }

    fn group(&mut self, name: String, opacity: f32, blend: u32, visible: bool, open: bool, kids: impl FnOnce(&mut Self)) -> usize {
        let first = self.layers.len();
        kids(self);
        let gi = self.layers.len();
        for l in &mut self.layers[first..] {
            if l.parent.is_none() {
                l.parent = Some(gi);
            }
        }
        self.layers.push(LayerData { name, opacity, blend, visible, lock_alpha: false, clip: false, group: true, open, parent: None, rgba: Vec::new(), mask: None, mask_on: true, adjust: None, extra: Default::default() });
        gi
    }

    fn pixels(&mut self, name: String, opacity: f32, blend: u32, visible: bool, clip: bool, rgba: Vec<u8>, mask: Option<Vec<u8>>) -> usize {
        self.layers.push(LayerData { name, opacity, blend, visible, lock_alpha: false, clip, group: false, open: true, parent: None, rgba, mask, mask_on: true, adjust: None, extra: Default::default() });
        self.layers.len() - 1
    }

    /// Copies a picture of size `sw` x `sh` to (x, y) on a document sized buffer.
    fn place(&self, src: &[u8], sw: u32, sh: u32, x: i32, y: i32) -> Result<Vec<u8>, String> {
        let (w, h, sw, x, y) = (self.w as i64, self.h as i64, sw as i64, x as i64, y as i64);
        guard::room((w * h * 4) as u64)?;
        let mut out = vec![0u8; (w * h * 4) as usize];
        let x0 = x.max(0);
        let x1 = (x + sw).min(w);
        if x1 > x0 {
            for sy in 0..sh as i64 {
                let dy = y + sy;
                if dy < 0 || dy >= h {
                    continue;
                }
                let s = ((sy * sw + (x0 - x)) * 4) as usize;
                let d = ((dy * w + x0) * 4) as usize;
                let n = ((x1 - x0) * 4) as usize;
                out[d..d + n].copy_from_slice(&src[s..s + n]);
            }
        }
        Ok(out)
    }

    /// Notes what colours layer `i` was stored in. The first profile found becomes the
    /// document's when the file names none.
    fn colors(&mut self, i: usize, e: Embedded, notes: &mut Notes) {
        e.apply(Depth::U8, &mut self.layers[i].rgba);
        if let Some(n) = e.note {
            notes.add(n);
        }
        if self.profile.is_none() {
            self.profile = e.profile.clone();
        }
        self.own.push((i, e.profile));
    }

    /// Layers in other colours than the document's are converted to them.
    fn finish(mut self, notes: &mut Notes) -> DocData {
        for (i, p) in std::mem::take(&mut self.own) {
            if let Err(e) = icc::convert_pixels(&mut self.layers[i].rgba, Depth::U8, &p, &self.profile) {
                notes.add(e);
            }
        }
        let n = self.layers.len();
        DocData { w: self.w, h: self.h, active: self.active.unwrap_or(n.saturating_sub(1)), depth: Depth::U8, layers: self.layers, profile: self.profile, note: None, extra: Default::default() }
    }
}

const MAX_ENTRY: u64 = 1 << 31;
const MAX_ICC: u64 = 64 << 20;

fn size_of(w: Option<&str>, h: Option<&str>, file: u64) -> Result<(u32, u32), String> {
    let w: u32 = w.and_then(|v| v.trim().parse().ok()).ok_or("the picture size is missing")?;
    let h: u32 = h.and_then(|v| v.trim().parse().ok()).ok_or("the picture size is missing")?;
    guard::document(w, h, Depth::U8, file)?;
    Ok((w, h))
}

fn num<T: std::str::FromStr>(n: &Node, k: &str) -> Option<T> {
    n.attr(k).and_then(|v| v.trim().parse().ok())
}

fn picture(png: &[u8]) -> Result<crate::io::Picture, String> {
    let r = image::ImageReader::new(std::io::Cursor::new(png)).with_guessed_format().map_err(|e| e.to_string())?;
    crate::io::decode_picture(r, false)
}

pub fn load_ora(path: &Path) -> Result<(DocData, Notes), String> {
    read_ora(ZipReader::open(path)?)
}

pub(crate) fn read_ora(mut z: ZipReader) -> Result<(DocData, Notes), String> {
    let xml = String::from_utf8(z.read("stack.xml", 64 << 20)?).map_err(|_| "stack.xml is not text")?;
    let root = parse_xml(&xml)?;
    if root.name != "image" {
        return Err("stack.xml has no image".into());
    }
    let (w, h) = size_of(root.attr("w"), root.attr("h"), z.len)?;
    let mut b = Builder::new(w, h);
    let mut notes = Notes::default();
    let top = root.child("stack").ok_or("stack.xml has no layers")?;
    fn walk(st: &Node, z: &mut ZipReader, b: &mut Builder, notes: &mut Notes) {
        // Listed top first; fude builds bottom up.
        for n in st.children.iter().rev() {
            let name = n.attr("name").unwrap_or("Layer").to_string();
            let opacity = guard::unit(num(n, "opacity").unwrap_or(1.0));
            let visible = n.attr("visibility") != Some("hidden");
            let op = n.attr("composite-op").unwrap_or("svg:src-over");
            let blend = ora_blend(op).unwrap_or_else(|| {
                notes.add(format!("blend mode {op} shown as normal"));
                0
            });
            let i = match n.name.as_str() {
                "stack" => b.group(name, opacity, blend, visible, true, |b| walk(n, z, b, notes)),
                "layer" => {
                    let src = n.attr("src").unwrap_or("");
                    let at = (num(n, "x").unwrap_or(0), num(n, "y").unwrap_or(0));
                    let read = z.read(src, MAX_ENTRY).and_then(|d| picture(&d).map_err(|e| format!("{src}: {e}")));
                    match read.and_then(|p| Ok((b.place(&p.rgba, p.w, p.h, at.0, at.1)?, p.color))) {
                        Ok((rgba, color)) => {
                            let i = b.pixels(name, opacity, blend, visible, false, rgba, None);
                            b.colors(i, color, notes);
                            i
                        }
                        Err(e) => {
                            notes.add(format!("a layer could not be read ({e})"));
                            continue;
                        }
                    }
                }
                other => {
                    notes.add(format!("{other} elements left out"));
                    continue;
                }
            };
            if n.attr("selected") == Some("true") {
                b.active = Some(i);
            }
        }
    }
    walk(top, &mut z, &mut b, &mut notes);
    Ok((b.finish(&mut notes), notes))
}

/// Bakes a layer's mask into its pixels and gives the straight pixels inside the smallest
/// box that holds them, with that box: (x, y, w, h).
fn layer_png(l: &LayerData, base: Option<&LayerData>, d: Depth, w: u32, h: u32, profile: &DocProfile) -> Result<(Vec<u8>, [u32; 4]), String> {
    let mut px = Vec::new();
    d.cast(&l.rgba, Depth::U8, &mut px);
    let scale = |px: &mut [u8], m: &mut dyn Iterator<Item = u8>| {
        for (p, mv) in px.chunks_exact_mut(4).zip(m) {
            for c in p {
                *c = ((*c as u32 * mv as u32 + 127) / 255) as u8;
            }
        }
    };
    if let (Some(m), true) = (&l.mask, l.mask_on) {
        scale(&mut px, &mut m.iter().copied());
    }
    // Clipped: what the base layer (with its mask) does not cover goes.
    if let Some(b) = base {
        let mask = b.mask.as_ref().filter(|_| b.mask_on);
        let mut one = Vec::with_capacity(4);
        let mut cover = b.rgba.chunks_exact(d.bytes()).enumerate().map(|(i, p)| {
            one.clear();
            d.cast(p, Depth::U8, &mut one);
            mask.map_or(one[3], |m| ((one[3] as u32 * m[i] as u32 + 127) / 255) as u8)
        });
        scale(&mut px, &mut cover);
    }
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for y in 0..h {
        let row = &px[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        if let Some(a) = row.chunks_exact(4).position(|p| p[3] != 0) {
            let b = row.chunks_exact(4).rposition(|p| p[3] != 0).unwrap();
            (x0, x1, y0, y1) = (x0.min(a as u32), x1.max(b as u32 + 1), y0.min(y), y + 1);
        }
    }
    if x1 <= x0 {
        (x0, y0, x1, y1) = (0, 0, 1, 1);
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity((cw * ch * 4) as usize);
    for y in y0..y1 {
        out.extend_from_slice(&px[((y * w + x0) * 4) as usize..((y * w + x1) * 4) as usize]);
    }
    drop(px);
    unpremultiply(&mut out);
    let png = crate::io::encode_png_in(&out, cw, ch, profile)?;
    Ok((png, [x0, y0, cw, ch]))
}

/// Writes an OpenRaster file (8 bit; `merged` too): one PNG per layer, groups as stacks, the merged picture and
/// a thumbnail. Gives back notes on what OpenRaster cannot hold.
pub fn export_ora(path: &Path, doc: &DocData, mut merged: Vec<u8>) -> Result<Notes, String> {
    let (w, h) = (doc.w, doc.h);
    let mut notes = Notes::default();
    let mut kids: Vec<Vec<usize>> = vec![Vec::new(); doc.layers.len() + 1];
    for (i, l) in doc.layers.iter().enumerate() {
        let p = l.parent.filter(|&p| p > i && p < doc.layers.len() && doc.layers[p].group).unwrap_or(doc.layers.len());
        kids[p].push(i);
    }
    unpremultiply(&mut merged);
    crate::io::write_atomic_with(path, |f| {
        let mut z = ZipWriter::new(f);
        z.add("mimetype", b"image/openraster", false)?;
        let mut xml = format!("<?xml version='1.0' encoding='UTF-8'?>\n<image version=\"0.0.5\" w=\"{w}\" h=\"{h}\" xres=\"72\" yres=\"72\">\n");
        let mut n = 0;
        // Depth first from the top; each list is bottom to top, so walk it backwards.
        let mut todo: Vec<(usize, usize)> = vec![(doc.layers.len(), 0)];
        xml.push_str("<stack>\n");
        while let Some((g, k)) = todo.pop() {
            let list = &kids[g];
            if k >= list.len() {
                xml.push_str("</stack>\n");
                continue;
            }
            todo.push((g, k + 1));
            let i = list[list.len() - 1 - k];
            let l = &doc.layers[i];
            let common = format!(
                "name=\"{}\" opacity=\"{:.3}\" visibility=\"{}\" composite-op=\"{}\"{}",
                escape(&l.name),
                l.opacity,
                if l.visible { "visible" } else { "hidden" },
                ora_op(l.blend),
                if i == doc.active { " selected=\"true\"" } else { "" }
            );
            if l.adjust.is_some() {
                notes.add("adjustment layers left out (OpenRaster has none; the merged picture keeps their look)");
                continue;
            }
            if l.group {
                xml.push_str(&format!("<stack {common} isolation=\"isolate\">\n"));
                todo.push((i, 0));
                continue;
            }
            // OpenRaster has no clipping: bake the base layer's coverage in.
            let base = if l.clip {
                let b = (0..i).rev().map(|k| &doc.layers[k]).find(|b| b.parent == l.parent && !b.clip && b.adjust.is_none());
                match b {
                    Some(b) if !b.group && b.rgba.len() == l.rgba.len() => {
                        notes.add("clipping baked into the layer's pixels");
                        Some(b)
                    }
                    _ => {
                        notes.add("clipping to a group left out");
                        None
                    }
                }
            } else {
                None
            };
            if l.extra.style.is_some() || l.extra.fill.is_some() {
                notes.add("layer styles and fills baked into pixels");
            }
            if l.lock_alpha {
                notes.add("lock alpha left out");
            }
            let (png, [x, y, _, _]) = layer_png(l, base, doc.depth, w, h, &doc.profile).map_err(std::io::Error::other)?;
            let src = format!("data/layer{n}.png");
            n += 1;
            z.add(&src, &png, false)?;
            xml.push_str(&format!("<layer {common} src=\"{src}\" x=\"{x}\" y=\"{y}\"/>\n"));
        }
        xml.push_str("</image>\n");
        z.add("stack.xml", xml.as_bytes(), true)?;
        let png = crate::io::encode_png_in(&merged, w, h, &doc.profile).map_err(std::io::Error::other)?;
        z.add("mergedimage.png", &png, false)?;
        drop(png);
        let img = image::RgbaImage::from_raw(w, h, std::mem::take(&mut merged)).ok_or_else(|| std::io::Error::other("bad size"))?;
        let s = 256.0 / w.max(h) as f32;
        let (tw, th) = (((w as f32 * s).round() as u32).clamp(1, 256), ((h as f32 * s).round() as u32).clamp(1, 256));
        let thumb = if w.max(h) > 256 { image::imageops::thumbnail(&img, tw, th) } else { img };
        let png = crate::io::encode_png_in(thumb.as_raw(), thumb.width(), thumb.height(), &doc.profile).map_err(std::io::Error::other)?;
        z.add("Thumbnails/thumbnail.png", &png, false)?;
        z.finish()?;
        Ok(())
    })?;
    Ok(notes)
}

/// LZF, as Krita packs its tiles.
fn lzf(src: &[u8], out: &mut Vec<u8>, max: usize) -> Result<(), String> {
    let bad = "a Krita tile is damaged";
    out.clear();
    let mut i = 0;
    while i < src.len() {
        let ctrl = src[i] as usize;
        i += 1;
        if ctrl < 32 {
            let n = ctrl + 1;
            out.extend_from_slice(src.get(i..i + n).ok_or(bad)?);
            i += n;
        } else {
            let mut len = ctrl >> 5;
            if len == 7 {
                len += *src.get(i).ok_or(bad)? as usize;
                i += 1;
            }
            let back = ((ctrl & 0x1f) << 8) + *src.get(i).ok_or(bad)? as usize + 1;
            i += 1;
            let start = out.len().checked_sub(back).ok_or(bad)?;
            for k in 0..len + 2 {
                out.push(out[start + k]);
            }
        }
        if out.len() > max {
            return Err(bad.into());
        }
    }
    Ok(())
}

/// One Krita layer's pixels: tiles of 64 x 64, laid onto a document sized straight RGBA
/// (or grey for a mask) buffer. `depth` is the colour model: channels and bytes each.
struct KraPixels {
    chans: usize,
    bytes: usize,
}

fn kra_tiles(data: &[u8], fmt: &KraPixels, default: &[u8], ox: i32, oy: i32, w: u32, h: u32, out_ch: usize) -> Result<Vec<u8>, String> {
    let bad = "a Krita layer is damaged";
    let ps = fmt.chans * fmt.bytes;
    let mut p = 0;
    fn line<'d>(data: &'d [u8], p: &mut usize) -> Result<&'d str, String> {
        let bad = "a Krita layer is damaged";
        let e = data.get(*p..).and_then(|d| d.iter().position(|&c| c == b'\n')).ok_or(bad)?;
        let s = std::str::from_utf8(&data[*p..*p + e]).map_err(|_| bad)?;
        *p += e + 1;
        Ok(s)
    }
    let tiles: usize;
    let (mut tw, mut th, mut psize) = (64usize, 64usize, ps);
    loop {
        let l = line(data, &mut p)?;
        let (k, v) = l.split_once(' ').unwrap_or((l, ""));
        match k {
            "VERSION" if v != "2" => return Err(format!("Krita layer data version {v} is not supported")),
            "TILEWIDTH" => tw = v.parse().map_err(|_| bad)?,
            "TILEHEIGHT" => th = v.parse().map_err(|_| bad)?,
            "PIXELSIZE" => psize = v.parse().map_err(|_| bad)?,
            "DATA" => {
                tiles = v.parse().map_err(|_| bad)?;
                break;
            }
            _ => {}
        }
    }
    if psize != ps || tw == 0 || th == 0 || tw > 1024 || th > 1024 {
        return Err(bad.into());
    }
    // Turns one source pixel into the output's straight 8 bit channels.
    let conv = |px: &[u8], o: &mut [u8]| {
        let c = |k: usize| if fmt.bytes == 2 { px[k * 2 + 1] } else { px[k] };
        match (fmt.chans, out_ch) {
            (4, 4) => o.copy_from_slice(&[c(2), c(1), c(0), c(3)]), // stored as BGRA
            (2, 4) => o.copy_from_slice(&[c(0), c(0), c(0), c(1)]),
            (_, 1) => o[0] = c(0),
            _ => {}
        }
    };
    let (w, h) = (w as i64, h as i64);
    guard::room((w * h) as u64 * out_ch as u64)?;
    let mut out = vec![0u8; (w * h) as usize * out_ch];
    if default.len() == ps && default.iter().any(|&b| b != 0) {
        let mut d = [0u8; 4];
        conv(default, &mut d[..out_ch]);
        for o in out.chunks_exact_mut(out_ch) {
            o.copy_from_slice(&d[..out_ch]);
        }
    }
    let tile_bytes = tw * th * ps;
    let (mut raw, mut lin) = (Vec::with_capacity(tile_bytes), vec![0u8; tile_bytes]);
    for _ in 0..tiles {
        let l = line(data, &mut p)?;
        let mut it = l.split(',');
        let tx: i32 = it.next().and_then(|v| v.parse().ok()).ok_or(bad)?;
        let ty: i32 = it.next().and_then(|v| v.parse().ok()).ok_or(bad)?;
        let _codec = it.next();
        let n: usize = it.next().and_then(|v| v.trim().parse().ok()).ok_or(bad)?;
        let body = data.get(p..p.saturating_add(n)).ok_or(bad)?;
        p += n;
        let (flag, rest) = body.split_first().ok_or(bad)?;
        let tile: &[u8] = if *flag == 1 {
            lzf(rest, &mut raw, tile_bytes)?;
            if raw.len() != tile_bytes {
                return Err(bad.into());
            }
            // Stored byte plane by byte plane; put each pixel back together.
            let n = tw * th;
            for (k, plane) in raw.chunks_exact(n).enumerate() {
                for (i, &v) in plane.iter().enumerate() {
                    lin[i * ps + k] = v;
                }
            }
            &lin
        } else {
            rest.get(..tile_bytes).ok_or(bad)?
        };
        let (x0, y0) = (tx as i64 + ox as i64, ty as i64 + oy as i64);
        for y in 0..th as i64 {
            let dy = y0 + y;
            if dy < 0 || dy >= h {
                continue;
            }
            for x in 0..tw as i64 {
                let dx = x0 + x;
                if dx < 0 || dx >= w {
                    continue;
                }
                let s = (y as usize * tw + x as usize) * ps;
                let d = (dy * w + dx) as usize * out_ch;
                conv(&tile[s..s + ps], &mut out[d..d + out_ch]);
            }
        }
    }
    Ok(out)
}

fn kra_format(cs: &str) -> Option<KraPixels> {
    match cs {
        "RGBA" => Some(KraPixels { chans: 4, bytes: 1 }),
        "RGBA16" => Some(KraPixels { chans: 4, bytes: 2 }),
        "GRAYA" => Some(KraPixels { chans: 2, bytes: 1 }),
        "GRAYAU16" | "GRAYA16" => Some(KraPixels { chans: 2, bytes: 2 }),
        "ALPHA" | "Alpha" => Some(KraPixels { chans: 1, bytes: 1 }),
        _ => None,
    }
}

pub fn load_kra(path: &Path) -> Result<(DocData, Notes), String> {
    read_kra(ZipReader::open(path)?)
}

pub(crate) fn read_kra(mut z: ZipReader) -> Result<(DocData, Notes), String> {
    let xml = String::from_utf8(z.read("maindoc.xml", 64 << 20)?).map_err(|_| "maindoc.xml is not text")?;
    let root = parse_xml(&xml)?;
    let img = root.find("IMAGE").ok_or("maindoc.xml has no image")?;
    let (w, h) = size_of(img.attr("width"), img.attr("height"), z.len)?;
    let dir = format!("{}/layers/", img.attr("name").unwrap_or(""));
    let mut b = Builder::new(w, h);
    let mut notes = Notes::default();
    let doc_cs = img.attr("colorspacename").unwrap_or("RGBA").to_string();
    struct Ctx<'a> {
        z: &'a mut ZipReader,
        dir: &'a str,
        doc_cs: &'a str,
    }
    /// The profile stored beside a layer.
    fn layer_icc(c: &mut Ctx, n: &Node) -> Embedded {
        let gray = n.attr("colorspacename").unwrap_or(c.doc_cs).starts_with("GRAY");
        let file = format!("{}{}.icc", c.dir, n.attr("filename").unwrap_or(""));
        Embedded::read(c.z.read(&file, MAX_ICC).ok(), gray)
    }
    fn read_px(c: &mut Ctx, n: &Node, out_ch: usize, w: u32, h: u32) -> Result<Vec<u8>, String> {
        let file = n.attr("filename").ok_or("a layer has no data")?;
        let cs = n.attr("colorspacename").unwrap_or(if out_ch == 1 { "ALPHA" } else { c.doc_cs });
        let fmt = kra_format(cs).ok_or_else(|| format!("layers in the {cs} colour model left out"))?;
        let data = c.z.read(&format!("{}{file}", c.dir), MAX_ENTRY)?;
        let def = c.z.read(&format!("{}{file}.defaultpixel", c.dir), 64).unwrap_or_default();
        kra_tiles(&data, &fmt, &def, num(n, "x").unwrap_or(0), num(n, "y").unwrap_or(0), w, h, out_ch)
    }
    fn walk(list: &Node, c: &mut Ctx, b: &mut Builder, notes: &mut Notes) {
        for n in list.children.iter().filter(|n| n.name == "layer").rev() {
            let name = n.attr("name").unwrap_or("Layer").to_string();
            let opacity = guard::unit(num::<f32>(n, "opacity").unwrap_or(255.0) / 255.0);
            let visible = n.attr("visible") != Some("0");
            let op = n.attr("compositeop").unwrap_or("normal");
            let blend = krita_blend(op).unwrap_or_else(|| {
                notes.add(format!("blend mode {op} shown as normal"));
                0
            });
            let i = match n.attr("nodetype").unwrap_or("") {
                "grouplayer" => {
                    if n.attr("passthrough") == Some("1") {
                        notes.add("pass-through groups shown as normal groups");
                    }
                    let open = n.attr("collapsed") != Some("1");
                    b.group(name, opacity, blend, visible, open, |b| {
                        if let Some(l) = n.child("layers") {
                            walk(l, c, b, notes)
                        }
                    })
                }
                "paintlayer" => {
                    let (w, h) = (b.w, b.h);
                    let px = match read_px(c, n, 4, w, h) {
                        Ok(px) => px,
                        Err(e) => {
                            notes.add(e);
                            continue;
                        }
                    };
                    let mut mask = None;
                    for m in n.child("masks").map(|m| &m.children[..]).unwrap_or(&[]) {
                        match m.attr("nodetype") {
                            Some("transparencymask") if mask.is_none() => match read_px(c, m, 1, w, h) {
                                Ok(v) => mask = Some(v),
                                Err(e) => notes.add(e),
                            },
                            Some("selectionmask") => {}
                            Some(t) => notes.add(format!("{t}s left out")),
                            None => {}
                        }
                    }
                    let mut rgba = px;
                    premultiply(&mut rgba);
                    if n.attr("channellockflags").is_some_and(|f| f.ends_with('0')) {
                        notes.add("lock alpha left out");
                    }
                    let i = b.pixels(name, opacity, blend, visible, n.attr("inheritalpha") == Some("1"), rgba, mask);
                    let e = layer_icc(c, n);
                    b.colors(i, e, notes);
                    i
                }
                t => {
                    let what = match t {
                        "adjustmentlayer" => "filter layers",
                        "generatorlayer" => "fill layers",
                        "shapelayer" => "vector layers",
                        "clonelayer" => "clone layers",
                        "filelayer" => "file layers",
                        _ => "unknown layers",
                    };
                    notes.add(format!("{what} left out"));
                    continue;
                }
            };
            if n.attr("selected") == Some("true") {
                b.active = Some(i);
            }
        }
    }
    let icc = z.read(&format!("{}/annotations/icc", img.attr("name").unwrap_or("")), MAX_ICC).ok();
    b.profile = Embedded::read(icc, doc_cs.starts_with("GRAY")).profile;
    if let Some(list) = img.child("layers") {
        let mut c = Ctx { z: &mut z, dir: &dir, doc_cs: &doc_cs };
        walk(list, &mut c, &mut b, &mut notes);
    }
    if !b.layers.iter().any(|l| !l.group) {
        // Nothing fude could read: the flattened picture Krita stores alongside.
        if let Ok(p) = z.read("mergedimage.png", MAX_ENTRY).and_then(|d| picture(&d)) {
            let rgba = b.place(&p.rgba, p.w, p.h, 0, 0)?;
            b.layers.clear();
            b.profile = None;
            let i = b.pixels("Merged".into(), 1.0, 0, true, false, rgba, None);
            b.colors(i, p.color, &mut notes);
            notes.add("only the merged picture could be read");
        }
    }
    Ok((b.finish(&mut notes), notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzf_round() {
        // literal "abc", then a back reference of 5 bytes at distance 3: "abcabcab"
        let src = [2, b'a', b'b', b'c', (3 << 5) | 0, 2];
        let mut out = Vec::new();
        lzf(&src, &mut out, 100).unwrap();
        assert_eq!(out, b"abcabcab");
    }

    #[test]
    fn blend_names_round_trip() {
        for m in 0..KRITA_OPS.len() as u32 {
            assert_eq!(ora_blend(&ora_op(m)), Some(m));
            assert_eq!(krita_blend(KRITA_OPS[m as usize]), Some(m));
        }
    }

    /// A file written by Krita 5.3 (from an OpenRaster file with every blend mode in a
    /// group; profiles and preview taken out to keep it small).
    #[test]
    fn krita_file_reads() {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/krita-modes.kra"));
        let (doc, notes) = load_kra(path).unwrap();
        assert!(notes.text().is_none(), "{:?}", notes.text());
        assert_eq!((doc.w, doc.h, doc.layers.len()), (40, 30, 29));
        assert_eq!(doc.layers[0].name, "Base");
        let g = doc.layers.iter().position(|l| l.group).unwrap();
        assert_eq!(doc.layers[g].name, "Group & co");
        assert!((doc.layers[g].opacity - 127.0 / 255.0).abs() < 1e-6);
        assert_eq!(doc.layers[28].name, "m0");
        for (i, l) in doc.layers.iter().enumerate() {
            if let Some(m) = l.name.strip_prefix('m').and_then(|m| m.parse::<u32>().ok()) {
                assert_eq!(l.blend, m, "{}", l.name);
                assert_eq!(l.visible, m != 5);
                assert_eq!(l.parent, if m == 0 { None } else { Some(g) }, "{}", l.name);
                assert!(i < g || m == 0);
            }
        }
        let px = |x: usize, y: usize| doc.layers[0].rgba[(y * 40 + x) * 4..][..4].to_vec();
        assert_eq!(px(7, 3), [42, 24, 200, 255]);
        // m0's 3 x 3 square at (1, 2): straight (0, 255, 0, 200), stored premultiplied.
        assert_eq!(doc.layers[28].rgba[(2 * 40 + 1) * 4..][..4], [0, 200, 0, 200]);
        assert_eq!(doc.layers[28].rgba[(2 * 40 + 4) * 4 + 3], 0);
    }

    /// Written by Krita 5.3 from a Display P3 picture, its preview and author data left out.
    #[test]
    fn krita_profile_reads() {
        let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/krita-p3.kra"));
        let (doc, notes) = load_kra(path).unwrap();
        assert!(notes.text().is_none(), "{:?}", notes.text());
        assert_eq!(doc.profile, icc::builtin(1));
        assert_eq!(doc.layers[0].rgba[..4], [30, 160, 220, 255]);
        assert_eq!(doc.layers[0].rgba[39 * 4..][..4], [200, 100, 50, 255]);
    }

    /// Layers in different colours: the first profile is the document's, the rest follow.
    #[test]
    fn mixed_layer_profiles() {
        let mut b = Builder::new(1, 1);
        let mut notes = Notes::default();
        for p in [None, icc::builtin(1), icc::builtin(2)] {
            let i = b.pixels("L".into(), 1.0, 0, true, false, vec![200, 100, 50, 255], None);
            b.colors(i, Embedded { profile: p, ..Default::default() }, &mut notes);
        }
        let doc = b.finish(&mut notes);
        assert_eq!(doc.profile, icc::builtin(1));
        assert_eq!(doc.layers[0].rgba, [187, 105, 62, 255]);
        assert_eq!(doc.layers[1].rgba, [200, 100, 50, 255]);
        assert_eq!(doc.layers[2].rgba[3], 255);
        assert_ne!(doc.layers[2].rgba, doc.layers[1].rgba);
    }

    #[test]
    fn ora_round_trip() {
        let (w, h) = (6u32, 4u32);
        let px = |c: [u8; 4]| -> Vec<u8> {
            let mut v: Vec<u8> = (0..w * h).flat_map(|i| if i % 3 == 0 { [0, 0, 0, 0] } else { c }).collect();
            premultiply(&mut v);
            v
        };
        let l = |name: &str, blend, parent, rgba: Vec<u8>, group| LayerData {
            name: name.into(),
            opacity: 0.6,
            blend,
            visible: blend != 3,
            lock_alpha: false,
            clip: false,
            group,
            open: true,
            parent,
            rgba,
            mask: None,
            mask_on: true,
            adjust: None,
            extra: Default::default(),
        };
        let doc = DocData {
            extra: Default::default(),
            w,
            h,
            active: 1,
            layers: vec![l("Base", 0, None, px([10, 20, 30, 255]), false), l("In & out", 19, Some(2), px([200, 100, 50, 128]), false), l("Group", 3, None, Vec::new(), true), l("Top", 26, None, px([1, 2, 3, 255]), false)],
            ..Default::default()
        };
        let path = std::env::temp_dir().join(format!("fude-ora-{}.ora", std::process::id()));
        export_ora(&path, &doc, vec![255; (w * h * 4) as usize]).unwrap();
        let (back, notes) = load_ora(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(notes.text().is_none());
        assert_eq!(back.layers.len(), 4);
        assert_eq!(back.active, 1);
        for (a, b) in doc.layers.iter().zip(&back.layers) {
            assert_eq!((a.name.as_str(), a.blend, a.visible, a.group, a.parent), (b.name.as_str(), b.blend, b.visible, b.group, b.parent));
            assert!((a.opacity - b.opacity).abs() < 0.002);
            for (x, y) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
                assert!(x.iter().zip(y).all(|(p, q)| (*p as i32 - *q as i32).abs() <= 1), "{} {x:?} {y:?}", a.name);
            }
        }
    }
}
