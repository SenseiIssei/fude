//! Files: the native .fude format, layered PSD export, flat PNG/JPEG export and image import.
//! Pixel data arrives from the GPU premultiplied; encoding runs on a worker thread.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

pub struct LayerData {
    pub name: String,
    pub opacity: f32,
    pub blend: u32,
    pub visible: bool,
    pub lock_alpha: bool,
    pub clip: bool,
    /// A group: no pixels, its layers sit right below it.
    pub group: bool,
    pub open: bool,
    /// Position of the group this layer is in (always above it), None at the top level.
    pub parent: Option<usize>,
    /// Premultiplied RGBA, w * h * 4. Empty for a group.
    pub rgba: Vec<u8>,
}

pub struct DocData {
    pub w: u32,
    pub h: u32,
    pub active: usize,
    /// Bottom to top.
    pub layers: Vec<LayerData>,
}

const MAGIC: &[u8; 4] = b"FUDE";
/// 2 added groups: a flag byte and the parent's position per layer.
const VERSION: u32 = 2;
const NO_PARENT: u32 = u32::MAX;

fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
    .map_err(|e| e.to_string())?;
    Ok(out)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp-save");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn save_fude(path: &Path, doc: &DocData) -> Result<(), String> {
    let mut out = Vec::with_capacity(1 << 20);
    out.extend_from_slice(MAGIC);
    for v in [VERSION, doc.w, doc.h, doc.layers.len() as u32, doc.active as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for l in &doc.layers {
        let name = l.name.as_bytes();
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&l.opacity.to_le_bytes());
        out.extend_from_slice(&l.blend.to_le_bytes());
        out.push(l.visible as u8);
        out.push(l.lock_alpha as u8);
        out.push(l.clip as u8);
        out.push(l.group as u8 | (l.open as u8) << 1);
        let parent = l.parent.map(|p| p as u32).unwrap_or(NO_PARENT);
        out.extend_from_slice(&parent.to_le_bytes());
        if l.group {
            out.extend_from_slice(&0u32.to_le_bytes());
            continue;
        }
        // Stored premultiplied, exactly as the GPU holds it, so reopening never drifts.
        let png = encode_png(&l.rgba, doc.w, doc.h)?;
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&png);
    }
    write_atomic(path, &out)
}

fn rd_u32(c: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut b = [0u8; 4];
    c.read_exact(&mut b).map_err(|_| "file is truncated".to_string())?;
    Ok(u32::from_le_bytes(b))
}

pub fn load_fude(path: &Path) -> Result<DocData, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let mut c = Cursor::new(bytes.as_slice());
    let mut magic = [0u8; 4];
    c.read_exact(&mut magic).map_err(|e| e.to_string())?;
    if &magic != MAGIC {
        return Err("not a Fude file".into());
    }
    let version = rd_u32(&mut c)?;
    if version > VERSION {
        return Err(format!("file version {version} is newer than this app"));
    }
    let w = rd_u32(&mut c)?;
    let h = rd_u32(&mut c)?;
    let n = rd_u32(&mut c)? as usize;
    let active = rd_u32(&mut c)? as usize;
    if w == 0 || h == 0 || w > 30000 || h > 30000 || n > 1000 {
        return Err("file header is damaged".into());
    }
    let mut layers = Vec::with_capacity(n);
    for _ in 0..n {
        let len = rd_u32(&mut c)? as usize;
        let mut name = vec![0u8; len.min(4096)];
        c.read_exact(&mut name).map_err(|e| e.to_string())?;
        let opacity = f32::from_bits(rd_u32(&mut c)?);
        let blend = rd_u32(&mut c)?;
        let mut flags = [0u8; 4];
        c.read_exact(&mut flags).map_err(|e| e.to_string())?;
        let (group, open, parent) = if version >= 2 {
            let p = rd_u32(&mut c)?;
            (flags[3] & 1 != 0, flags[3] & 2 != 0, (p != NO_PARENT).then_some(p as usize))
        } else {
            (false, true, None)
        };
        let png_len = rd_u32(&mut c)? as usize;
        let rgba = if group {
            c.set_position(c.position() + png_len as u64);
            Vec::new()
        } else {
            let start = c.position() as usize;
            let end = start.checked_add(png_len).filter(|&e| e <= bytes.len()).ok_or("file is truncated")?;
            let img = image::load_from_memory_with_format(&bytes[start..end], image::ImageFormat::Png)
                .map_err(|e| e.to_string())?
                .into_rgba8();
            c.set_position(end as u64);
            if img.width() != w || img.height() != h {
                return Err("layer size does not match the document".into());
            }
            img.into_raw()
        };
        layers.push(LayerData {
            name: String::from_utf8_lossy(&name).into_owned(),
            opacity: opacity.clamp(0.0, 1.0),
            blend: blend.min(13),
            visible: flags[0] != 0,
            lock_alpha: flags[1] != 0,
            clip: flags[2] != 0,
            group,
            open,
            parent,
            rgba,
        });
    }
    Ok(DocData { w, h, active: active.min(n.saturating_sub(1)), layers })
}

pub fn unpremultiply(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

pub fn premultiply(rgba: &mut [u8]) {
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

pub fn export_png(path: &Path, mut rgba: Vec<u8>, w: u32, h: u32) -> Result<(), String> {
    unpremultiply(&mut rgba);
    write_atomic(path, &encode_png(&rgba, w, h)?)
}

pub fn export_jpeg(path: &Path, rgba: Vec<u8>, w: u32, h: u32) -> Result<(), String> {
    // Premultiplied over white is simply rgb + (1 - a) * 255.
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in rgba.chunks_exact(4) {
        let k = 255 - px[3] as u32;
        for c in &px[..3] {
            rgb.push((*c as u32 + k).min(255) as u8);
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;
    write_atomic(path, &out)
}

const PSD_KEYS: [&[u8; 4]; 14] = [
    b"norm", b"mul ", b"scrn", b"over", b"dark", b"lite", b"div ", b"idiv", b"hLit", b"sLit", b"diff", b"smud",
    b"lddg", b"fsub",
];

enum Rec<'a> {
    Pixels(&'a LayerData),
    /// A group's own record, above its layers.
    Group(&'a LayerData),
    /// The marker below a group's layers.
    End,
}

/// Photoshop's bottom to top record order: an end marker, the group's layers, then the
/// group itself.
fn psd_records(layers: &[LayerData]) -> Vec<Rec<'_>> {
    let mut recs = Vec::with_capacity(layers.len() + 4);
    let mut open: Vec<usize> = Vec::new();
    for (i, l) in layers.iter().enumerate() {
        let mut anc = Vec::new();
        let mut p = l.parent;
        while let Some(j) = p.filter(|&j| j > i && j < layers.len() && anc.len() < 64) {
            anc.push(j);
            p = layers[j].parent;
        }
        anc.reverse();
        let had_layers = l.group && open.last() == Some(&i);
        if had_layers {
            open.pop();
        }
        while !anc.starts_with(&open) {
            open.pop();
        }
        for &g in &anc[open.len()..] {
            recs.push(Rec::End);
            open.push(g);
        }
        if l.group {
            if !had_layers {
                recs.push(Rec::End);
            }
            recs.push(Rec::Group(l));
        } else {
            recs.push(Rec::Pixels(l));
        }
    }
    recs
}

/// Layered Photoshop file, 8 bit RGB, uncompressed channels.
pub fn export_psd(path: &Path, doc: &DocData, mut merged: Vec<u8>) -> Result<(), String> {
    let (w, h) = (doc.w, doc.h);
    let plane = (w * h) as usize;
    let be16 = |o: &mut Vec<u8>, v: u16| o.extend_from_slice(&v.to_be_bytes());
    let be32 = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_be_bytes());

    let mut out = Vec::with_capacity(plane * 4 * (doc.layers.len() + 1) + 4096);
    out.extend_from_slice(b"8BPS");
    be16(&mut out, 1);
    out.extend_from_slice(&[0; 6]);
    be16(&mut out, 4);
    be32(&mut out, h);
    be32(&mut out, w);
    be16(&mut out, 8);
    be16(&mut out, 3);
    be32(&mut out, 0); // colour mode data
    be32(&mut out, 0); // image resources

    let recs = psd_records(&doc.layers);
    let mut info = Vec::new();
    be16(&mut info, recs.len() as u16);
    for rec in &recs {
        let (l, section) = match rec {
            Rec::Pixels(l) => (Some(*l), None),
            Rec::Group(l) => (Some(*l), Some(if l.open { 1u32 } else { 2 })),
            Rec::End => (None, Some(3)),
        };
        // Groups and their end markers carry no pixels.
        let (bh, bw, chan) = if section.is_none() { (h, w, 2 + plane as u32) } else { (0, 0, 2) };
        for v in [0u32, 0, bh, bw] {
            be32(&mut info, v);
        }
        be16(&mut info, 4);
        for id in [-1i16, 0, 1, 2] {
            info.extend_from_slice(&id.to_be_bytes());
            be32(&mut info, chan);
        }
        info.extend_from_slice(b"8BIM");
        info.extend_from_slice(PSD_KEYS[l.map(|l| l.blend as usize).unwrap_or(0).min(13)]);
        info.push(l.map(|l| (l.opacity.clamp(0.0, 1.0) * 255.0).round() as u8).unwrap_or(255));
        info.push(l.is_some_and(|l| l.clip && !l.group) as u8); // 1 = clipped to the layer below
        let mut flags = 0u8;
        if l.is_some_and(|l| l.lock_alpha && !l.group) {
            flags |= 1;
        }
        if l.is_some_and(|l| !l.visible) {
            flags |= 2;
        }
        info.push(flags);
        info.push(0);
        let name: Vec<u8> = l.map(|l| l.name.as_str()).unwrap_or("</Layer group>").bytes().filter(|b| b.is_ascii()).take(255).collect();
        let mut pascal = vec![name.len() as u8];
        pascal.extend_from_slice(&name);
        while pascal.len() % 4 != 0 {
            pascal.push(0);
        }
        // Section divider ("lsct"): 1 open group, 2 closed group, 3 end of a group.
        let lsct: Vec<u8> = match section {
            None => Vec::new(),
            Some(kind) => {
                let mut s = Vec::with_capacity(24);
                s.extend_from_slice(b"8BIMlsct");
                let key = PSD_KEYS[l.map(|l| l.blend as usize).unwrap_or(0).min(13)];
                if kind == 3 {
                    be32(&mut s, 4);
                    be32(&mut s, kind);
                } else {
                    be32(&mut s, 12);
                    be32(&mut s, kind);
                    s.extend_from_slice(b"8BIM");
                    s.extend_from_slice(key);
                }
                s
            }
        };
        be32(&mut info, 8 + pascal.len() as u32 + lsct.len() as u32);
        be32(&mut info, 0);
        be32(&mut info, 0);
        info.extend_from_slice(&pascal);
        info.extend_from_slice(&lsct);
    }
    let mut buf = Vec::new();
    for rec in &recs {
        let Rec::Pixels(l) = rec else {
            for _ in 0..4 {
                be16(&mut info, 0);
            }
            continue;
        };
        buf.clear();
        buf.extend_from_slice(&l.rgba);
        unpremultiply(&mut buf);
        for ch in [3usize, 0, 1, 2] {
            be16(&mut info, 0);
            info.extend(buf.chunks_exact(4).map(|p| p[ch]));
        }
    }
    if info.len() % 2 != 0 {
        info.push(0);
    }
    be32(&mut out, info.len() as u32 + 8);
    be32(&mut out, info.len() as u32);
    out.extend_from_slice(&info);
    drop(info);
    be32(&mut out, 0); // global layer mask

    unpremultiply(&mut merged);
    be16(&mut out, 0);
    for ch in [0usize, 1, 2, 3] {
        out.extend(merged.chunks_exact(4).map(|p| p[ch]));
    }
    write_atomic(path, &out)
}

/// Loads PNG/JPEG into premultiplied RGBA.
pub fn import_image(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let img = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = img.dimensions();
    let mut data = img.into_raw();
    premultiply(&mut data);
    Ok((w, h, data))
}

pub fn file_stem(p: &Path) -> String {
    p.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_string()
}

pub fn ensure_ext(mut p: PathBuf, ext: &str) -> PathBuf {
    let ok = p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case(ext)).unwrap_or(false);
    if !ok {
        p.set_extension(ext);
    }
    p
}
