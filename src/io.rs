//! Files: the native .fude format, layered PSD export, flat PNG/JPEG export and image import.
//! Pixel data arrives from the GPU premultiplied; encoding runs on a worker thread.

use std::io::{Cursor, Read, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::cmyk::Ink;
use crate::depth::Depth;
use crate::guard;
use crate::icc::{self, DocProfile, Embedded};
use crate::ora::Notes;
use crate::psd_adjust::Found;

#[derive(Clone, Default)]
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
    /// Premultiplied RGBA in the document's depth. Empty for a group.
    pub rgba: Vec<u8>,
    /// Layer mask, one byte per pixel (w * h), white shows the layer.
    pub mask: Option<Vec<u8>>,
    pub mask_on: bool,
    /// An adjustment layer's settings: no pixels then (`rgba` is empty).
    pub adjust: Option<crate::adjust::Adjust>,
    /// Layer style and what else a layer carries.
    pub extra: crate::extras::Extras,
}

#[derive(Default)]
pub struct DocData {
    pub w: u32,
    pub h: u32,
    pub active: usize,
    pub depth: Depth,
    /// Bottom to top.
    pub layers: Vec<LayerData>,
    /// What the colours mean, None is sRGB.
    pub profile: DocProfile,
    /// Something the reader has to say about the colours.
    pub note: Option<&'static str>,
    pub extra: Extra,
}

impl DocData {
    /// Takes every layer to another depth, one at a time.
    pub fn convert(&mut self, to: Depth) {
        for l in &mut self.layers {
            l.rgba = self.depth.converted(std::mem::take(&mut l.rgba), to);
        }
        self.depth = to;
    }
}

/// What only Fude files hold. Each part is a block of its own after the layers: a tag of
/// four letters, a length and the content. Readers skip tags they do not know, and files
/// without any are the same as before, so this needs no new version number.
#[derive(Default)]
pub struct Extra {
    /// "ANIM"
    pub anim: Option<crate::anim::AnimData>,
    /// "LAPS"
    pub lapse: Option<crate::lapse::Saved>,
    /// "OBJS": what the layers with an object show. Written from the layers themselves.
    pub objects: Vec<std::sync::Arc<crate::object::Contents>>,
    /// "COMP"
    pub comps: Vec<crate::canvas::comps::Comp>,
    /// "CHAN"
    pub saved: Vec<crate::channels::Saved>,
}

impl Extra {
    fn write(&self, out: &mut Vec<u8>) {
        if let Some(a) = &self.anim {
            block(out, b"ANIM", |out| a.write(out));
            if a.has_more() {
                block(out, b"ANI2", |out| a.write_more(out));
            }
        }
        if let Some(l) = &self.lapse {
            block(out, b"LAPS", |out| l.write(out));
        }
        if !self.comps.is_empty() {
            block(out, b"COMP", |out| crate::canvas::comps::write(&self.comps, out));
        }
        if !self.saved.is_empty() {
            block(out, b"CHAN", |out| crate::channels::write(&self.saved, out));
        }
    }

    /// The parts, and a note when one is damaged: the picture opens all the same.
    fn read(mut b: &[u8], w: u32, h: u32, layers: usize) -> (Self, Option<&'static str>) {
        use crate::pack::{take, take_u32};
        let (mut e, mut note) = (Self::default(), None);
        while let Some(tag) = take(&mut b, 4) {
            let data = take_u32(&mut b).and_then(|n| take(&mut b, n as usize));
            if tag == b"ANIM" {
                e.anim = data.and_then(|mut d| crate::anim::AnimData::read(&mut d, w, h, layers));
                if e.anim.is_none() {
                    note = Some("its animation is damaged and was left out");
                }
            } else if let (b"ANI2", Some(a)) = (tag, &mut e.anim) {
                if data.and_then(|mut d| a.read_more(&mut d, w, h)).is_none() {
                    note = Some("a part of its animation (masks, motion, names or sound) is damaged and was left out");
                }
            } else if tag == b"LAPS" {
                e.lapse = data.and_then(|mut d| crate::lapse::Saved::read(&mut d));
                if e.lapse.is_none() {
                    note = Some("its time lapse is damaged and was left out");
                }
            } else if tag == b"COMP" {
                match data.and_then(|d| crate::canvas::comps::read(d, layers)) {
                    Some(v) => e.comps = v,
                    None => note = Some("its layer comps are damaged and were left out"),
                }
            } else if tag == b"OBJS" {
                match data.and_then(crate::object::read) {
                    Some(v) => e.objects = v,
                    None => note = Some("an object in it is damaged, its layers stay as pixels"),
                }
            } else if tag == b"CHAN" {
                match data.and_then(|mut d| crate::channels::read(&mut d, w, h)) {
                    Some(s) => e.saved = s,
                    None => note = Some("its saved selections are damaged and were left out"),
                }
            }
            if data.is_none() {
                break;
            }
        }
        (e, note)
    }
}

fn block(out: &mut Vec<u8>, tag: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    out.extend_from_slice(tag);
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    f(out);
    let n = (out.len() - at - 4) as u32;
    out[at..at + 4].copy_from_slice(&n.to_le_bytes());
}

const MAGIC: &[u8; 4] = b"FUDE";
/// 2 added groups: a flag byte and the parent's position per layer.
/// 3 added layer masks: after each pixel layer a flag byte (mask on) and a grey PNG
/// (length 0 when the layer has no mask).
/// 4 added adjustment layers: flag bit 4, then their settings where the PNG would be.
/// 5 added a list of tagged blocks at the end of each layer (extras.rs), its length first.
/// 6 is written for documents of more than 8 bits only: the bits per channel follow the
/// header. 16 bit layers are 16 bit PNGs, float layers four packed channels (planes.rs).
const VERSION: u32 = 6;
const NO_PARENT: u32 = u32::MAX;
/// After the layers a file can end with extra blocks: a four letter tag, the length and
/// the data. Readers skip the tags they do not know, so these need no new version.
/// ICCP holds the document's colour profile, missing for sRGB.
const TAG_PROFILE: &[u8; 4] = b"ICCP";

pub(crate) fn encode_png(rgba: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    png_with(rgba, w, h, Depth::U8, Vec::new())
}

/// A PNG that says what its colours mean.
pub(crate) fn encode_png_in(rgba: &[u8], w: u32, h: u32, profile: &DocProfile) -> Result<Vec<u8>, String> {
    png_with(rgba, w, h, Depth::U8, icc::or_srgb(profile).bytes.clone())
}

/// The encoders of the image crate end the program when a picture is not as long as its
/// size and `n` bytes per pixel say, so everything that writes one asks here first.
pub(crate) fn whole(px: &[u8], w: u32, h: u32, n: usize) -> Result<(), String> {
    let want = w as u64 * h as u64 * n as u64;
    if px.len() as u64 == want { Ok(()) } else { Err(format!("a {w} x {h} picture has {} bytes instead of {want}", px.len())) }
}

fn png_with(rgba: &[u8], w: u32, h: u32, d: Depth, icc: Vec<u8>) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    whole(rgba, w, h, if d == Depth::U16 { 8 } else { 4 })?;
    let mut out = Vec::new();
    let mut enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    );
    if !icc.is_empty() {
        enc.set_icc_profile(icc).map_err(|e| e.to_string())?;
    }
    let kind = if d == Depth::U16 { image::ExtendedColorType::Rgba16 } else { image::ExtendedColorType::Rgba8 };
    enc.write_image(rgba, w, h, kind).map_err(|e| e.to_string())?;
    Ok(out)
}

fn encode_gray_png(px: &[u8], w: u32, h: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    whole(px, w, h, 1)?;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(px, w, h, image::ExtendedColorType::L8)
    .map_err(|e| e.to_string())?;
    Ok(out)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_atomic_with(path, |f| f.write_all(bytes))
}

/// Writes to a temporary file next to `path` and renames it over `path` only when every
/// byte reached the disk, so a failed save never leaves half a file behind.
pub(crate) fn write_atomic_with(path: &Path, write: impl FnOnce(&mut std::io::BufWriter<std::fs::File>) -> std::io::Result<()>) -> Result<(), String> {
    let tmp = path.with_extension("tmp-save");
    let result = (|| {
        let mut f = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        write(&mut f)?;
        f.into_inner().map_err(|e| e.into_error())?.sync_all()
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

pub fn save_fude(path: &Path, doc: &DocData) -> Result<(), String> {
    save_fude_ext(path, doc, &[])
}

/// `ext`: chunks after the layers (a 4 byte tag, a length and the bytes each). Older
/// versions of fude stop reading before them.
pub fn save_fude_ext(path: &Path, doc: &DocData, ext: &[u8]) -> Result<(), String> {
    write_atomic(path, &encode_fude(doc, ext)?)
}

/// The bytes of a .fude file.
pub(crate) fn encode_fude(doc: &DocData, ext: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(1 << 20);
    out.extend_from_slice(MAGIC);
    let version = if doc.depth == Depth::U8 { 5 } else { VERSION };
    for v in [version, doc.w, doc.h, doc.layers.len() as u32, doc.active as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if version >= 6 {
        out.extend_from_slice(&doc.depth.bits().to_le_bytes());
    }
    for l in &doc.layers {
        let name = l.name.as_bytes();
        out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&l.opacity.to_le_bytes());
        out.extend_from_slice(&crate::canvas::standin(l.blend, 1.0).0.to_le_bytes());
        out.push(l.visible as u8);
        out.push(l.lock_alpha as u8);
        out.push(l.clip as u8);
        out.push(l.group as u8 | (l.open as u8) << 1 | (l.adjust.is_some() as u8) << 2);
        let parent = l.parent.map(|p| p as u32).unwrap_or(NO_PARENT);
        out.extend_from_slice(&parent.to_le_bytes());
        let mut extra = l.extra.encode_with(l.adjust.as_ref());
        if l.blend as usize >= PSD_KEYS.len() {
            extra.extend_from_slice(crate::extras::BLEND);
            extra.extend_from_slice(&[1, 0, 0, 0, l.blend as u8]);
        }
        if l.group {
            // Its mask is a block of its own, which older versions skip.
            if let Some(m) = &l.mask {
                let png = encode_gray_png(m, doc.w, doc.h)?;
                extra.extend_from_slice(crate::extras::GROUP_MASK);
                extra.extend_from_slice(&(png.len() as u32 + 1).to_le_bytes());
                extra.push(l.mask_on as u8);
                extra.extend_from_slice(&png);
            }
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&(extra.len() as u32).to_le_bytes());
            out.extend_from_slice(&extra);
            continue;
        }
        if let Some(a) = &l.adjust {
            let b = a.older().as_ref().unwrap_or(a).encode();
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(&b);
        } else if l.rgba.is_empty() {
            // A fill layer: its settings are in the blocks at the end.
            out.extend_from_slice(&0u32.to_le_bytes());
        } else {
            // Stored premultiplied, exactly as the GPU holds it, so reopening never drifts.
            if doc.depth == Depth::F32 {
                let ch = crate::planes::pack(doc.depth, &l.rgba, doc.w as usize, &[]);
                let n: usize = ch.iter().map(|c| 4 + c.len()).sum();
                out.extend_from_slice(&u32::try_from(n).map_err(|_| "a layer is too big for the file")?.to_le_bytes());
                for c in ch {
                    out.extend_from_slice(&(c.len() as u32).to_le_bytes());
                    out.extend_from_slice(&c);
                }
            } else {
                let png = png_with(&l.rgba, doc.w, doc.h, doc.depth, Vec::new())?;
                out.extend_from_slice(&(png.len() as u32).to_le_bytes());
                out.extend_from_slice(&png);
            }
        }
        out.push(l.mask_on as u8);
        match &l.mask {
            Some(m) => {
                let png = encode_gray_png(m, doc.w, doc.h)?;
                out.extend_from_slice(&(png.len() as u32).to_le_bytes());
                out.extend_from_slice(&png);
            }
            None => out.extend_from_slice(&0u32.to_le_bytes()),
        }
        out.extend_from_slice(&(extra.len() as u32).to_le_bytes());
        out.extend_from_slice(&extra);
    }
    out.extend_from_slice(ext);
    if let Some(p) = &doc.profile {
        out.extend_from_slice(TAG_PROFILE);
        out.extend_from_slice(&(p.bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&p.bytes);
    }
    doc.extra.write(&mut out);
    let objects = crate::object::all(&doc.layers);
    if !objects.is_empty() {
        block(&mut out, b"OBJS", |out| crate::object::write(&objects, out));
    }
    Ok(out)
}

fn rd_u32(c: &mut Cursor<&[u8]>) -> Result<u32, String> {
    let mut b = [0u8; 4];
    c.read_exact(&mut b).map_err(|_| "file is truncated".to_string())?;
    Ok(u32::from_le_bytes(b))
}

pub fn load_fude(path: &Path) -> Result<DocData, String> {
    load_fude_ext(path).map(|(d, _)| d)
}

/// The document and the chunks after its layers.
pub fn load_fude_ext(path: &Path) -> Result<(DocData, Vec<u8>), String> {
    parse_fude(&std::fs::read(path).map_err(|e| e.to_string())?)
}

pub(crate) fn parse_fude(bytes: &[u8]) -> Result<(DocData, Vec<u8>), String> {
    let mut c = Cursor::new(bytes);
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
    // Layers are held against their own length; a group or adjustment takes no pixels.
    guard::document(w, h, Depth::U8, u64::MAX)?;
    if n > 1000 {
        return Err("file header is damaged".into());
    }
    let depth = if version >= 6 { Depth::from_bits(rd_u32(&mut c)?).ok_or("file header is damaged")? } else { Depth::U8 };
    let mut layers = Vec::with_capacity(n);
    for _ in 0..n {
        let len = rd_u32(&mut c)? as usize;
        let at = c.position() as usize;
        let name = String::from_utf8_lossy(bytes.get(at..at.saturating_add(len)).ok_or("file is truncated")?).into_owned();
        c.set_position((at + len) as u64);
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
        let is_adjust = version >= 4 && flags[3] & 4 != 0 && !group;
        let png_len = rd_u32(&mut c)? as usize;
        let mut adjust = None;
        let rgba = if group {
            c.set_position(c.position() + png_len as u64);
            Vec::new()
        } else if is_adjust {
            let start = c.position() as usize;
            let end = start.checked_add(png_len).filter(|&e| e <= bytes.len()).ok_or("file is truncated")?;
            adjust = Some(crate::adjust::Adjust::decode(&bytes[start..end]).ok_or("an adjustment layer is damaged")?);
            c.set_position(end as u64);
            Vec::new()
        } else if version >= 5 && png_len == 0 {
            Vec::new()
        } else {
            let start = c.position() as usize;
            let end = start.checked_add(png_len).filter(|&e| e <= bytes.len()).ok_or("file is truncated")?;
            c.set_position(end as u64);
            if depth == Depth::F32 {
                read_float_layer(&bytes[start..end], w as usize, h as usize)?
            } else {
                let (_, _, d, px) = read_pixels(guard::png_reader(&bytes[start..end], w, h)?, true)?;
                if d != depth {
                    return Err("layer depth does not match the document".into());
                }
                px
            }
        };
        let (mut mask, mut mask_on) = (None, true);
        if version >= 3 && !group {
            let mut on = [0u8; 1];
            c.read_exact(&mut on).map_err(|_| "file is truncated".to_string())?;
            mask_on = on[0] != 0;
            let len = rd_u32(&mut c)? as usize;
            if len > 0 {
                let start = c.position() as usize;
                let end = start.checked_add(len).filter(|&e| e <= bytes.len()).ok_or("file is truncated")?;
                c.set_position(end as u64);
                mask = Some(guard::png(&bytes[start..end], w, h)?.into_luma8().into_raw());
            }
        }
        let mut extra = crate::extras::Extras::default();
        let mut mode = None;
        if version >= 5 {
            let len = rd_u32(&mut c)? as usize;
            let start = c.position() as usize;
            let end = start.checked_add(len).filter(|&e| e <= bytes.len()).ok_or("file is truncated")?;
            extra = crate::extras::Extras::decode(&bytes[start..end]);
            mode = crate::extras::find(&bytes[start..end], crate::extras::BLEND).and_then(|d| Some(*d.first()? as u32));
            if let Some((on, png)) = crate::extras::find(&bytes[start..end], crate::extras::GROUP_MASK).filter(|_| group).and_then(|d| d.split_first()) {
                mask_on = *on != 0;
                mask = Some(guard::png(png, w, h)?.into_luma8().into_raw());
            }
            c.set_position(end as u64);
            if let Some(a) = extra.adjust.take().filter(|_| adjust.is_some()) {
                adjust = Some(a);
            }
        }
        layers.push(LayerData {
            extra,
            mask,
            mask_on,
            adjust,
            name,
            opacity: guard::unit(opacity),
            blend: mode.unwrap_or(blend).min(LAST_BLEND),
            visible: flags[0] != 0,
            lock_alpha: flags[1] != 0,
            clip: flags[2] != 0,
            group,
            open,
            parent,
            rgba,
        });
    }
    let (mut extra, mut damaged) = Extra::read(bytes.get(c.position() as usize..).unwrap_or_default(), w, h, layers.len());
    if !crate::object::settle(&mut layers, &std::mem::take(&mut extra.objects)) {
        damaged = damaged.or(Some("an object in it is missing, its layer stays as pixels"));
    }
    let mut color = Embedded::default();
    let mut at = c.position() as usize;
    while let Some(head) = bytes.get(at..at + 8) {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some(data) = bytes.get(at + 8..(at + 8).saturating_add(len)) else { break };
        if &head[..4] == TAG_PROFILE {
            color = Embedded::read(Some(data.to_vec()), false);
        }
        at += 8 + len;
    }
    let ext = bytes[(c.position() as usize).min(bytes.len())..].to_vec();
    Ok((DocData { w, h, active: active.min(n.saturating_sub(1)), depth, layers, profile: color.profile, note: damaged.or(color.note), extra }, ext))
}

/// The four packed channels of a float layer in a .fude file.
fn read_float_layer(mut b: &[u8], w: usize, h: usize) -> Result<Vec<u8>, String> {
    use crate::pack::{take, take_u32};
    let bytes = w as u64 * h as u64 * 16;
    guard::packed(bytes, b.len() as u64)?;
    guard::room(bytes)?;
    let mut px = vec![0u8; bytes as usize];
    let pl = Place { left: 0, top: 0, lw: w, lh: h, bpc: 4, w, h, step: 16 };
    let (mut scratch, mut parts) = (Vec::new(), Vec::new());
    for _ in 0..4 {
        parts.push(take_u32(&mut b).and_then(|n| take(&mut b, n as usize)).ok_or("file is truncated")?);
    }
    for (ch, data) in parts.into_iter().enumerate() {
        inflate_plane(true, data, &pl, &mut px, &[ch], &mut scratch).map_err(|_| "a layer is damaged")?;
    }
    Ok(px)
}

/// Decodes a picture to RGBA that is not premultiplied. With `deep` one that has 16 bits
/// keeps them.
fn read_pixels(dec: impl image::ImageDecoder, deep: bool) -> Result<(u32, u32, Depth, Vec<u8>), String> {
    use image::ColorType as C;
    let (w, h) = dec.dimensions();
    let n = match dec.color_type() {
        C::L16 => 1,
        C::La16 => 2,
        C::Rgb16 => 3,
        C::Rgba16 => 4,
        _ => 0,
    };
    if !deep || n == 0 {
        let img = image::DynamicImage::from_decoder(dec).map_err(|e| e.to_string())?;
        return Ok((w, h, Depth::U8, img.into_rgba8().into_raw()));
    }
    let mut px = vec![0u8; usize::try_from(dec.total_bytes()).map_err(|e| e.to_string())?];
    dec.read_image(&mut px).map_err(|e| e.to_string())?;
    if n < 4 {
        let mut out = Vec::with_capacity(px.len() / n * 4);
        for p in px.chunks_exact(n * 2) {
            let grey = [p[0], p[1]];
            match n {
                3 => out.extend_from_slice(p),
                _ => (0..3).for_each(|_| out.extend_from_slice(&grey)),
            }
            out.extend_from_slice(if n == 2 { &p[2..4] } else { &[255, 255] });
        }
        px = out;
    }
    Ok((w, h, Depth::U16, px))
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

pub fn export_png(path: &Path, mut rgba: Vec<u8>, w: u32, h: u32, profile: &DocProfile) -> Result<(), String> {
    unpremultiply(&mut rgba);
    write_atomic(path, &encode_png_in(&rgba, w, h, profile)?)
}

/// A picture of more than 8 bits as a 16 bit PNG. Float colours beyond white become white.
pub fn export_png16(path: &Path, px: Vec<u8>, d: Depth, w: u32, h: u32, profile: &DocProfile) -> Result<(), String> {
    let px = d.straight16(px);
    write_atomic(path, &png_with(&px, w, h, Depth::U16, icc::or_srgb(profile).bytes.clone())?)
}

pub fn export_jpeg(path: &Path, rgba: Vec<u8>, w: u32, h: u32, profile: &DocProfile) -> Result<(), String> {
    use image::ImageEncoder;
    whole(&rgba, w, h, 4)?;
    // Premultiplied over white is simply rgb + (1 - a) * 255.
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in rgba.chunks_exact(4) {
        let k = 255 - px[3] as u32;
        for c in &px[..3] {
            rgb.push((*c as u32 + k).min(255) as u8);
        }
    }
    let mut out = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92);
    enc.set_icc_profile(icc::or_srgb(profile).bytes.clone()).map_err(|e| e.to_string())?;
    enc.encode(&rgb, w, h, image::ExtendedColorType::Rgb8).map_err(|e| e.to_string())?;
    write_atomic(path, &out)
}

/// Photoshop's blend mode keys, by fude's blend index (`BLEND_NAMES`), without Krita's.
const PSD_KEYS: [&[u8; 4]; 27] = [
    b"norm", b"mul ", b"scrn", b"over", b"dark", b"lite", b"div ", b"idiv", b"hLit", b"sLit", b"diff", b"smud",
    b"lddg", b"fsub", b"hue ", b"sat ", b"colr", b"lum ", b"lbrn", b"lLit", b"vLit", b"pLit", b"hMix", b"fdiv",
    b"dkCl", b"lgCl", b"diss",
];
/// Image resource with the ICC profile.
pub(crate) const PSD_ICC: u16 = 1039;
pub(crate) const LAST_BLEND: u32 = crate::canvas::BLEND_NAMES.len() as u32 - 1;

fn psd_key(l: Option<&LayerData>) -> &'static [u8; 4] {
    PSD_KEYS[crate::canvas::standin(l.map_or(0, |l| l.blend), 1.0).0 as usize]
}

/// The blend modes of `doc` a Photoshop file gets another one for.
pub fn psd_swaps(doc: &DocData) -> Option<String> {
    let styled = |l: &LayerData| l.extra.style.as_ref().is_some_and(|s| s.shown().any(|i| i.fx.blend.max(i.bevel.map_or(0, |b| b.dark_blend)) as usize >= PSD_KEYS.len()));
    let mut v: Vec<&str> = doc.layers.iter().filter(|l| l.blend as usize >= PSD_KEYS.len()).map(|l| crate::canvas::BLEND_NAMES[l.blend as usize]).collect();
    if doc.layers.iter().any(styled) {
        v.push("those of effects");
    }
    v.sort_unstable();
    v.dedup();
    (!v.is_empty()).then(|| format!("blend modes Photoshop does not have (the nearest is used): {}", v.join(", ")))
}

enum Rec<'a> {
    Pixels(&'a LayerData),
    /// A group's own record, above its layers.
    Group(&'a LayerData),
    /// The marker below a group's layers.
    End,
}

impl Rec<'_> {
    /// It has channels of its own; the others get four empty ones.
    fn has_blob(&self) -> bool {
        match self {
            Rec::Pixels(_) => true,
            Rec::Group(l) => l.mask.is_some(),
            Rec::End => false,
        }
    }
}

/// Photoshop's bottom to top record order: an end marker, the group's layers, then the
/// group itself.
fn psd_records(layers: &[LayerData]) -> Vec<Rec<'_>> {
    let mut recs = Vec::with_capacity(layers.len() + 4);
    let mut open: Vec<usize> = Vec::new();
    for (i, l) in layers.iter().enumerate() {
        // PSD files have no filter layers; the merged picture keeps their look.
        if l.adjust.as_ref().is_some_and(|a| a.fx().is_some()) {
            continue;
        }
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

/// PackBits for one row, appended to `out`: runs of three or more equal bytes become one
/// repeat, everything else goes in literal runs of up to 128 bytes.
fn pack_row(row: &[u8], out: &mut Vec<u8>) {
    fn literal(row: &[u8], out: &mut Vec<u8>) {
        for part in row.chunks(128) {
            out.push((part.len() - 1) as u8);
            out.extend_from_slice(part);
        }
    }
    let (mut i, mut lit) = (0, 0);
    while i < row.len() {
        let mut run = 1;
        while i + run < row.len() && run < 128 && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            literal(&row[lit..i], out);
            out.push((1 - run as i32) as i8 as u8);
            out.push(row[i]);
            lit = i + run;
        }
        i += run;
    }
    literal(&row[lit..], out);
}

/// RLE rows of one channel of an RGBA plane: big-endian byte counts to `counts`, packed rows
/// to `data`. `row` is scratch space.
pub(crate) fn rle_rows(rgba: &[u8], w: usize, ch: usize, row: &mut Vec<u8>, counts: &mut Vec<u8>, data: &mut Vec<u8>) {
    for line in rgba.chunks_exact(w * 4) {
        row.clear();
        row.extend(line.chunks_exact(4).map(|p| p[ch]));
        let before = data.len();
        pack_row(row, data);
        counts.extend_from_slice(&((data.len() - before) as u16).to_be_bytes());
    }
}

/// Layered Photoshop file, RGB, packed like Photoshop's own files: RLE for 8 bit, ZIP with
/// prediction for more. A 32 bit file holds light, as Photoshop expects it. Only the packed
/// channels are held in memory, the file is written through a buffer.
/// `merged`: the flattened picture in the document's depth.
pub fn export_psd(path: &Path, doc: &DocData, merged: Vec<u8>) -> Result<(), String> {
    make_psd(doc, merged, |write| write_atomic_with(path, |f| write(f)))
}

/// The same in memory, for a document inside another one.
pub(crate) fn psd_bytes(doc: &DocData, merged: Vec<u8>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    make_psd(doc, merged, |write| write(&mut out).map_err(|e| e.to_string()))?;
    Ok(out)
}

type WritePsd<'a> = &'a dyn Fn(&mut dyn Write) -> std::io::Result<()>;

fn make_psd(doc: &DocData, mut merged: Vec<u8>, to: impl FnOnce(WritePsd) -> Result<(), String>) -> Result<(), String> {
    let (w, h) = (doc.w, doc.h);
    if w > 30000 || h > 30000 {
        return Err("PSD files can be at most 30000 x 30000 pixels".into());
    }
    let be16 = |o: &mut Vec<u8>, v: u16| o.extend_from_slice(&v.to_be_bytes());
    let be32 = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_be_bytes());
    let d = doc.depth;
    let light = if d == Depth::F32 { Some(crate::planes::ToLight::new(&doc.profile)?) } else { None };
    let bare = |px: &mut [u8]| match &light {
        Some(l) => l.apply(px),
        None => d.unpremultiply(px),
    };

    // Pixel layers first, so the records can carry each channel's length.
    let recs = psd_records(&doc.layers);
    let (mut buf, mut row, mut counts) = (Vec::new(), Vec::with_capacity(w as usize), Vec::new());
    let mut blobs: Vec<Vec<(i16, Vec<u8>)>> = Vec::new();
    for rec in &recs {
        let (Rec::Pixels(l) | Rec::Group(l)) = rec else { continue };
        if l.group && l.mask.is_none() {
            continue;
        }
        let mask = l.mask.as_ref().map(|m| (-2i16, if d == Depth::U8 { mask_channel(m, w as usize) } else { crate::planes::pack_mask(d, m, w as usize, &[0, 3]) }));
        if l.adjust.is_some() || l.group {
            // No pixels: four empty channels, as Photoshop writes them.
            blobs.push([-1i16, 0, 1, 2].map(|id| (id, vec![0; 2])).into_iter().chain(mask).collect());
            continue;
        }
        buf.clear();
        buf.extend_from_slice(&l.rgba);
        bare(&mut buf);
        if d != Depth::U8 {
            let [r, g, b, a] = crate::planes::pack(d, &buf, w as usize, &[0, 3]);
            blobs.push([(-1i16, a), (0, r), (1, g), (2, b)].into_iter().chain(mask).collect());
            continue;
        }
        let chans = [(-1i16, 3usize), (0, 0), (1, 1), (2, 2)].map(|(id, ch)| {
            counts.clear();
            let mut data = Vec::new();
            rle_rows(&buf, w as usize, ch, &mut row, &mut counts, &mut data);
            let mut c = Vec::with_capacity(2 + counts.len() + data.len());
            be16(&mut c, 1);
            c.extend_from_slice(&counts);
            c.extend_from_slice(&data);
            (id, c)
        });
        blobs.push(chans.into_iter().chain(mask).collect());
    }
    drop(buf);

    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(b"8BPS");
    be16(&mut out, 1);
    out.extend_from_slice(&[0; 6]);
    // Saved selections follow the flattened picture and its transparency.
    let saved = &doc.extra.saved;
    be16(&mut out, 4 + saved.len() as u16);
    be32(&mut out, h);
    be32(&mut out, w);
    be16(&mut out, d.bits() as u16);
    be16(&mut out, 3);
    be32(&mut out, 0); // colour mode data
    // Image resources: the colour profile and which layers are linked, with empty names.
    let icc = light.as_ref().map_or_else(|| icc::or_srgb(&doc.profile), |l| l.profile.clone());
    let n = icc.bytes.len();
    let links = crate::extras::psd_links(recs.iter().map(|r| match r {
        Rec::Pixels(l) | Rec::Group(l) => Some(*l),
        Rec::End => None,
    }));
    let names = if saved.is_empty() { Vec::new() } else { crate::channels::psd_names(saved) };
    be32(&mut out, (12 + n + n % 2 + links.as_ref().map_or(0, |l| 12 + l.len()) + names.len()) as u32);
    out.extend_from_slice(b"8BIM");
    be16(&mut out, PSD_ICC);
    be16(&mut out, 0);
    be32(&mut out, n as u32);
    out.extend_from_slice(&icc.bytes);
    out.resize(out.len() + n % 2, 0);
    if let Some(l) = links {
        out.extend_from_slice(b"8BIM");
        be16(&mut out, crate::extras::PSD_LINKS);
        be16(&mut out, 0);
        be32(&mut out, l.len() as u32);
        out.extend_from_slice(&l);
    }
    out.extend_from_slice(&names);

    let mut info = Vec::new();
    // A negative count says that the fourth channel is the picture's transparency and not
    // a saved selection.
    be16(&mut info, if saved.is_empty() { recs.len() as i16 } else { -(recs.len() as i16) } as u16);
    let mut pixel_blobs = blobs.iter();
    for rec in &recs {
        let (l, section) = match rec {
            Rec::Pixels(l) => (Some(*l), None),
            Rec::Group(l) => (Some(*l), Some(if l.open { 1u32 } else { 2 })),
            Rec::End => (None, Some(3)),
        };
        // Groups and their end markers carry no pixels, but a group can have a mask.
        let pixels = if rec.has_blob() { pixel_blobs.next() } else { None };
        let adjust = l.and_then(|l| l.adjust.as_ref());
        let (bh, bw) = if section.is_none() && adjust.is_none() { (h, w) } else { (0, 0) };
        for v in [0u32, 0, bh, bw] {
            be32(&mut info, v);
        }
        be16(&mut info, pixels.map_or(4, Vec::len) as u16);
        for k in 0..pixels.map_or(4, Vec::len) {
            let (id, len) = pixels.map_or((k as i16 - 1, 2), |b| (b[k].0, b[k].1.len()));
            info.extend_from_slice(&id.to_be_bytes());
            be32(&mut info, len as u32);
        }
        info.extend_from_slice(b"8BIM");
        info.extend_from_slice(psd_key(l));
        info.push(l.map(|l| (crate::canvas::standin(l.blend, l.opacity).1.clamp(0.0, 1.0) * 255.0).round() as u8).unwrap_or(255));
        // 1 = clipped to the layer below, as Photoshop writes it. Krita (5.3) ignores this
        // byte on import, so there clipped layers show as normal layers.
        info.push(l.is_some_and(|l| l.clip && !l.group) as u8);
        let mut flags = 0u8;
        if l.is_some_and(|l| l.lock_alpha && !l.group) {
            flags |= 1;
        }
        if l.is_some_and(|l| !l.visible) {
            flags |= 2;
        }
        if adjust.is_some() {
            flags |= 0b11000; // the (empty) pixels do not matter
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
        let mut lsct: Vec<u8> = match section {
            // Its layer style and fill go in the same place.
            None => l.map(|l| l.extra.psd_blocks(l.mask.is_some() && l.mask_on)).unwrap_or_default(),
            Some(kind) => {
                let mut s = Vec::with_capacity(24);
                s.extend_from_slice(b"8BIMlsct");
                let key = psd_key(l);
                if kind == 3 {
                    be32(&mut s, 4);
                    be32(&mut s, kind);
                } else {
                    be32(&mut s, 12);
                    be32(&mut s, kind);
                    s.extend_from_slice(b"8BIM");
                    s.extend_from_slice(key);
                    s.extend(l.map(|l| l.extra.psd_blocks(false)).unwrap_or_default());
                }
                s
            }
        };
        lsct.extend(l.map(|l| crate::extras::psd_tags(l)).unwrap_or_default());
        // The mask's place (the whole picture), white around it, and whether it is off.
        let mut mask = Vec::new();
        if let Some(l) = l.filter(|l| pixels.is_some() && l.mask.is_some()) {
            for v in [0, 0, h, w] {
                be32(&mut mask, v);
            }
            mask.extend_from_slice(&[255, if l.mask_on { 0 } else { 2 }, 0, 0]);
        }
        let mut block = Vec::new();
        if let Some(a) = adjust {
            let (key, data) = crate::psd_adjust::encode(a);
            block.extend_from_slice(b"8BIM");
            block.extend_from_slice(key);
            be32(&mut block, data.len() as u32);
            block.extend_from_slice(&data);
        }
        be32(&mut info, (8 + mask.len() + pascal.len() + lsct.len() + block.len()) as u32);
        be32(&mut info, mask.len() as u32);
        info.extend_from_slice(&mask);
        be32(&mut info, 0);
        info.extend_from_slice(&pascal);
        info.extend_from_slice(&lsct);
        info.extend_from_slice(&block);
    }
    let blob_len: usize = blobs.iter().flatten().map(|b| b.1.len()).sum::<usize>() + 8 * (recs.len() - blobs.len());
    let deep = d != Depth::U8;
    let pad = (info.len() + blob_len).next_multiple_of(if deep { 4 } else { 2 }) - info.len() - blob_len;
    let section = info.len() + blob_len + pad;
    // The pictures of the patterns in the layer styles, and the files of the objects.
    let patt = [crate::patt::block(&doc.layers), crate::objectpsd::files(&doc.layers)].concat();
    if section as u64 + patt.len() as u64 + 20 > u32::MAX as u64 {
        return Err("the picture is too big for a PSD file".into());
    }
    if deep {
        // The usual place stays empty, the layers are in a block behind it.
        be32(&mut out, (section + patt.len()) as u32 + 20);
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(if d == Depth::U16 { b"8BIMLr16" } else { b"8BIMLr32" });
    } else {
        be32(&mut out, (section + patt.len()) as u32 + 8);
    }
    be32(&mut out, section as u32);

    // The flattened image at the end: all row counts first, then all rows.
    // More than 8 bits hardly pack that way and stay as they are.
    bare(&mut merged);
    let (mut mcounts, mut mdata) = (Vec::new(), Vec::new());
    if !deep {
        for ch in [0usize, 1, 2, 3] {
            rle_rows(&merged, w as usize, ch, &mut row, &mut mcounts, &mut mdata);
        }
        merged = Vec::new();
        for s in saved {
            // Compression, the row lengths, the rows.
            let c = mask_channel(&s.mask((w * h) as usize), w as usize);
            mcounts.extend_from_slice(&c[2..2 + h as usize * 2]);
            mdata.extend_from_slice(&c[2 + h as usize * 2..]);
        }
    }

    to(&|mut f| {
        f.write_all(&out)?;
        f.write_all(&info)?;
        let mut pixel_blobs = blobs.iter();
        for rec in &recs {
            if rec.has_blob() {
                for (_, c) in pixel_blobs.next().into_iter().flatten() {
                    f.write_all(c)?;
                }
            } else {
                f.write_all(&[0; 8])?;
            }
        }
        f.write_all(&[0; 3][..pad])?;
        if deep {
            f.write_all(&patt)?;
            f.write_all(&[0, 0])?;
            crate::planes::write_raw(&mut f, d, &merged, w as usize)?;
            return saved.iter().try_for_each(|s| crate::planes::write_raw_mask(&mut f, d, &s.mask((w * h) as usize), w as usize));
        }
        f.write_all(&[0; 4])?; // global layer mask
        f.write_all(&patt)?;
        f.write_all(&[0, 1])?;
        f.write_all(&mcounts)?;
        f.write_all(&mdata)
    })
}

const PSD_TRUNC: &str = "PSD file is truncated";

/// Bounds checked big-endian reader over a byte slice.
struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    fn left(&self) -> usize {
        self.b.len() - self.p
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.p.checked_add(n).filter(|&e| e <= self.b.len()).ok_or(PSD_TRUNC)?;
        let s = &self.b[self.p..end];
        self.p = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn key(&mut self) -> Result<[u8; 4], String> {
        let s = self.take(4)?;
        Ok([s[0], s[1], s[2], s[3]])
    }
    /// Writers disagree on whether tagged block lengths include their padding: skip up to
    /// three zero bytes when they stand between us and the next signature.
    fn skip_block_pad(&mut self) {
        let is_sig = |s: &[u8]| s == b"8BIM" || s == b"8B64";
        for _ in 0..3 {
            match self.b.get(self.p..self.p + 4) {
                Some(s) if !is_sig(s) && s[0] == 0 => self.p += 1,
                _ => break,
            }
        }
    }
}

pub(crate) fn blend_from_key(k: &[u8; 4]) -> u32 {
    PSD_KEYS.iter().position(|p| *p == k).unwrap_or(0) as u32
}

/// One layer record from the layer info section.
struct PsdRecord {
    top: i32,
    left: i32,
    bottom: i32,
    right: i32,
    /// Channel id and the length of its data, compression word included.
    chans: Vec<(i16, usize)>,
    blend: [u8; 4],
    opacity: u8,
    clipping: u8,
    flags: u8,
    name: String,
    /// lsct / lsdk type: 0 plain layer, 1 open group, 2 closed group, 3 end of a group.
    section: u32,
    section_blend: Option<[u8; 4]>,
    lspf: Option<u32>,
    mask: Option<PsdMask>,
    adjust: Option<crate::psd_adjust::Found>,
    extra: crate::extras::Extras,
}

/// Where a layer's mask lies, its value around that, and whether it is switched off.
struct PsdMask {
    rect: [i32; 4],
    around: u8,
    off: bool,
}

/// A layer mask as an RLE packed channel.
fn mask_channel(m: &[u8], w: usize) -> Vec<u8> {
    let rows = m.len() / w;
    let mut out = vec![0; 2 + rows * 2];
    out[1] = 1;
    for (y, row) in m.chunks_exact(w).enumerate() {
        let at = out.len();
        pack_row(row, &mut out);
        let n = (out.len() - at) as u16;
        out[2 + y * 2..4 + y * 2].copy_from_slice(&n.to_be_bytes());
    }
    out
}

fn parse_psd_record(r: &mut Rd, gray: bool) -> Result<PsdRecord, String> {
    let mut rect = [0i32; 4];
    for v in &mut rect {
        *v = r.u32()? as i32;
    }
    let n = r.u16()? as usize;
    if n > 64 {
        return Err("PSD layer record is damaged".into());
    }
    let mut chans = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u16()? as i16;
        chans.push((id, r.u32()? as usize));
    }
    if r.take(4)? != b"8BIM" {
        return Err("PSD layer record is damaged".into());
    }
    let blend = r.key()?;
    let opacity = r.u8()?;
    let clipping = r.u8()?;
    let flags = r.u8()?;
    r.u8()?;
    let extra_len = r.u32()? as usize;
    let mut x = Rd::new(r.take(extra_len)?);
    let mask_len = x.u32()? as usize;
    let mut m = Rd::new(x.take(mask_len)?);
    let mask = if mask_len >= 18 {
        let rect = [m.u32()?, m.u32()?, m.u32()?, m.u32()?].map(|v| v as i32);
        Some(PsdMask { rect, around: m.u8()?, off: m.u8()? & 2 != 0 })
    } else {
        None
    };
    let ranges_len = x.u32()? as usize;
    x.take(ranges_len)?;
    let name_len = x.u8()? as usize;
    let raw = x.take(name_len)?;
    // Pascal string padded to a multiple of 4, the length byte included.
    x.take(((4 - (1 + name_len) % 4) % 4).min(x.left()))?;
    let mut name = match std::str::from_utf8(raw) {
        Ok(s) => s.to_string(),
        Err(_) => raw.iter().map(|&b| b as char).collect(),
    };
    let (mut section, mut section_blend, mut lspf, mut adjust) = (0, None, None, None);
    let (mut extra, mut fx_rank) = (crate::extras::Extras::default(), 0);
    while x.left() >= 12 {
        let sig = x.take(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        let key = x.key()?;
        let len = x.u32()? as usize;
        let d = x.take(len.min(x.left()))?;
        let be32 = |s: &[u8]| u32::from_be_bytes([s[0], s[1], s[2], s[3]]);
        match &key {
            b"luni" if d.len() >= 4 => {
                let count = be32(d) as usize;
                let units: Vec<u16> =
                    d[4..].chunks_exact(2).take(count).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                let s = String::from_utf16_lossy(&units);
                let s = s.trim_end_matches('\0');
                if !s.is_empty() {
                    name = s.to_string();
                }
            }
            b"lsct" | b"lsdk" if d.len() >= 4 => {
                section = be32(d);
                if d.len() >= 12 && &d[4..8] == b"8BIM" {
                    section_blend = Some([d[8], d[9], d[10], d[11]]);
                }
            }
            b"lspf" if d.len() >= 4 => {
                lspf = Some(be32(d));
                extra.tags.lock = crate::extras::lock_from_psd(be32(d));
            }
            _ => {
                if let Some(a) = crate::psd_adjust::decode(&key, d, gray, adjust.as_ref()) {
                    adjust = Some(a);
                } else {
                    extra.take_psd(&key, d, &mut fx_rank);
                }
            }
        }
        x.skip_block_pad();
    }
    let [top, left, bottom, right] = rect;
    Ok(PsdRecord { top, left, bottom, right, chans, blend, opacity, clipping, flags, name, section, section_blend, lspf, mask, adjust, extra })
}

/// Where a channel plane lands on the canvas.
struct Place {
    left: i64,
    top: i64,
    lw: usize,
    lh: usize,
    /// Bytes per sample: 1, 2, or 4 for float.
    bpc: usize,
    w: usize,
    h: usize,
    /// Bytes per pixel of the target: 1 for a mask, otherwise four samples as fine as the
    /// file's.
    step: usize,
}

impl Place {
    fn row_on_canvas(&self, y: usize) -> Option<usize> {
        let cy = self.top + y as i64;
        (cy >= 0 && cy < self.h as i64).then_some(cy as usize)
    }

    /// Writes one decoded row into every channel of `offs` inside the target pixels,
    /// clipped to the canvas.
    fn store_row(&self, y: usize, row: &[u8], dst: &mut [u8], offs: &[usize]) {
        let Some(cy) = self.row_on_canvas(y) else { return };
        let x0 = self.left.max(0);
        let x1 = (self.left + self.lw as i64).min(self.w as i64);
        if x0 >= x1 {
            return;
        }
        let (x0, x1) = (x0 as usize, x1 as usize);
        let sx0 = (x0 as i64 - self.left) as usize;
        let n = x1 - x0;
        let line = &mut dst[(cy * self.w + x0) * self.step..(cy * self.w + x1) * self.step];
        let Some(src) = row.get(sx0 * self.bpc..(sx0 + n) * self.bpc) else { return };
        fn fill<const S: usize, const T: usize>(line: &mut [u8], step: usize, src: &[u8], offs: &[usize], f: impl Fn([u8; S]) -> [u8; T]) {
            for (px, s) in line.chunks_exact_mut(step).zip(src.as_chunks::<S>().0) {
                let v = f(*s);
                for &o in offs {
                    px[o * T..(o + 1) * T].copy_from_slice(&v);
                }
            }
        }
        // What is not a number becomes nothing.
        let float = |s| Some(f32::from_be_bytes(s)).filter(|v| v.is_finite()).unwrap_or(0.0);
        match (self.bpc, self.step) {
            (1, _) => fill(line, self.step, src, offs, |s: [u8; 1]| s),
            (2, 1) => fill(line, 1, src, offs, |s| [((u16::from_be_bytes(s) as u32 * 255 + 32767) / 65535) as u8]),
            (2, _) => fill(line, self.step, src, offs, |s| u16::from_be_bytes(s).to_ne_bytes()),
            (_, 1) => fill(line, 1, src, offs, |s| [(float(s) * 255.0 + 0.5) as u8]),
            _ => fill(line, self.step, src, offs, |s| float(s).to_ne_bytes()),
        }
    }
}

/// PackBits: n >= 0 copies n + 1 bytes, n in -127..=-1 repeats the next byte 1 - n times.
fn unpack_bits(src: &[u8], len: usize, out: &mut Vec<u8>) {
    out.clear();
    let mut i = 0;
    while out.len() < len && i < src.len() {
        let n = src[i] as i8;
        i += 1;
        if n >= 0 {
            let end = (i + n as usize + 1).min(src.len());
            out.extend_from_slice(&src[i..end]);
            i = end;
        } else if n != -128 {
            if let Some(&v) = src.get(i) {
                out.resize(out.len() + (1 - n as i32) as usize, v);
            }
            i += 1;
        }
    }
    out.resize(len, 0);
}

/// Decodes one channel plane straight into the canvas buffer. `counts` holds the RLE row
/// byte counts (empty for raw data).
fn decode_plane(
    comp: u16,
    counts: &[u8],
    data: &[u8],
    pl: &Place,
    dst: &mut [u8],
    offs: &[usize],
    scratch: &mut Vec<u8>,
) -> Result<(), String> {
    let rb = pl.lw * pl.bpc;
    match comp {
        0 => {
            for y in 0..pl.lh {
                if pl.row_on_canvas(y).is_none() {
                    continue;
                }
                let row = data.get(y * rb..(y + 1) * rb).ok_or(PSD_TRUNC)?;
                pl.store_row(y, row, dst, offs);
            }
            Ok(())
        }
        1 => {
            let mut pos = 0usize;
            for y in 0..pl.lh {
                let c = counts.get(2 * y..2 * y + 2).ok_or(PSD_TRUNC)?;
                let n = u16::from_be_bytes([c[0], c[1]]) as usize;
                let packed = data.get(pos..pos + n).ok_or(PSD_TRUNC)?;
                pos += n;
                if pl.row_on_canvas(y).is_some() {
                    unpack_bits(packed, rb, scratch);
                    pl.store_row(y, scratch, dst, offs);
                }
            }
            Ok(())
        }
        2 | 3 => inflate_plane(comp == 3, data, pl, dst, offs, scratch),
        c => Err(format!("unknown PSD compression {c}")),
    }
}

/// ZIP (zlib) channel data, inflated one row at a time into `scratch`. With prediction
/// (`delta`) every sample is stored as the difference to the one before it in the row.
fn inflate_plane(delta: bool, data: &[u8], pl: &Place, dst: &mut [u8], offs: &[usize], scratch: &mut Vec<u8>) -> Result<(), String> {
    use miniz_oxide::inflate::stream::{inflate, InflateState};
    use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
    let rb = pl.lw * pl.bpc;
    scratch.clear();
    scratch.resize(rb, 0);
    let mut st = InflateState::new_boxed(DataFormat::Zlib);
    let mut input = data;
    let mut tmp = Vec::new();
    for y in 0..pl.lh {
        let mut filled = 0;
        while filled < rb {
            let res = inflate(&mut st, input, &mut scratch[filled..rb], MZFlush::None);
            input = &input[res.bytes_consumed..];
            filled += res.bytes_written;
            let progress = res.bytes_written > 0 || res.bytes_consumed > 0;
            match res.status {
                Ok(MZStatus::Ok) | Err(MZError::Buf) if progress => {}
                Ok(MZStatus::StreamEnd) if filled == rb => {}
                Ok(MZStatus::Ok | MZStatus::StreamEnd) | Err(MZError::Buf) => return Err(PSD_TRUNC.into()),
                _ => return Err("PSD layer has broken ZIP data".into()),
            }
        }
        if delta {
            crate::planes::unpredict(scratch, &mut tmp, pl.bpc);
        }
        pl.store_row(y, scratch, dst, offs);
    }
    Ok(())
}

/// The channels of an RGBA pixel that a channel id fills
/// (`colours` of them: 1 grey, 3 RGB, 4 ink).
fn channel_offsets(id: i16, colours: usize) -> &'static [usize] {
    match (id, colours) {
        (-1, _) => &[3],
        (0, 1) => &[0, 1, 2],
        (0, _) => &[0],
        (1, 3 | 4) => &[1],
        (2, 3 | 4) => &[2],
        (3, 4) => &[3],
        _ => &[],
    }
}

/// The layer info block: normally right at the start of the layer and mask section, for
/// Photoshop's 16 and 32 bit files inside an "Lr16" or "Lr32" block after the global mask.
fn find_layer_info(lm: &[u8]) -> Option<&[u8]> {
    let mut r = Rd::new(lm);
    let li_len = r.u32().ok()? as usize;
    let li = r.take(li_len.min(r.left())).ok()?;
    if li.len() >= 2 {
        return Some(li);
    }
    let gm = r.u32().ok()? as usize;
    r.take(gm).ok()?;
    r.skip_block_pad();
    while r.left() >= 12 {
        let sig = r.take(4).ok()?;
        if sig != b"8BIM" && sig != b"8B64" {
            return None;
        }
        let key = r.key().ok()?;
        let len = r.u32().ok()? as usize;
        let d = r.take(len.min(r.left())).ok()?;
        if matches!(&key, b"Layr" | b"Lr16" | b"Lr32") && d.len() >= 2 {
            return Some(d);
        }
        r.skip_block_pad();
    }
    None
}

/// Reads all layers into `layers` (bottom to top, groups rebuilt from the section
/// dividers). Returns true when the merged image's first extra channel is transparency.
fn read_psd_layers(li: &[u8], colours: usize, ink: Option<&Ink>, bpc: usize, w: usize, h: usize, layers: &mut Vec<LayerData>, notes: &mut Notes) -> Result<bool, String> {
    let mut r = Rd::new(li);
    let count = r.u16()? as i16;
    let n = count.unsigned_abs() as usize;
    if n > 4000 {
        return Err("PSD has too many layers".into());
    }
    let mut recs = (0..n).map(|_| parse_psd_record(&mut r, colours != 3)).collect::<Result<Vec<_>, _>>()?;
    recs.iter_mut().enumerate().for_each(|(k, rc)| rc.extra.tags.link = k as u32 + 1);
    let pixel_layers = recs.iter().filter(|rc| !matches!(rc.section, 1..=3)).count();
    let d = depth_of(bpc);
    if pixel_layers as u64 * (w * h * d.bytes()) as u64 > 16 << 30 {
        return Err("PSD is too large to open".into());
    }
    layers.reserve(recs.len());
    // One list of direct children per group whose end marker was seen but not the group yet.
    let mut open: Vec<Vec<usize>> = Vec::new();
    let mut scratch = Vec::new();
    for rec in &recs {
        let visible = rec.flags & 2 == 0;
        let opacity = rec.opacity as f32 / 255.0;
        if matches!(rec.section, 1..=3) {
            let mut mask = None;
            for &(id, len) in &rec.chans {
                let data = r.take(len)?;
                if let (-2, Some(m), 1..=2) = (id, &rec.mask, rec.section) {
                    mask = Some(read_psd_mask(data, m, bpc, w, h, &mut scratch)?);
                }
            }
            if rec.section == 3 {
                open.push(Vec::new());
                continue;
            }
            let idx = layers.len();
            for c in open.pop().unwrap_or_default() {
                layers[c].parent = Some(idx);
            }
            let blend = match rec.section_blend {
                Some(k) if &k != b"pass" => blend_from_key(&k),
                _ => blend_from_key(&rec.blend),
            };
            layers.push(LayerData {
                mask,
                mask_on: rec.mask.as_ref().is_none_or(|m| !m.off),
                adjust: None,
                name: rec.name.clone(),
                opacity,
                blend,
                visible,
                lock_alpha: false,
                clip: false,
                group: true,
                open: rec.section == 1,
                parent: None,
                rgba: Vec::new(),
                extra: rec.extra.settled(),
            });
            if let Some(top) = open.last_mut() {
                top.push(idx);
            }
            continue;
        }
        let (lw, lh) = (rec.right as i64 - rec.left as i64, rec.bottom as i64 - rec.top as i64);
        if !(0..=300_000).contains(&lw) || !(0..=300_000).contains(&lh) {
            return Err("PSD layer bounds are damaged".into());
        }
        let pl = Place { left: rec.left as i64, top: rec.top as i64, lw: lw as usize, lh: lh as usize, bpc, w, h, step: d.bytes() };
        let adjust = match &rec.adjust {
            Some(Found::Yes(a, note)) => {
                note.iter().for_each(|n| notes.add(*n));
                if ink.is_some() {
                    notes.add("the ink channels of adjustment layers");
                }
                Some(a.clone())
            }
            Some(Found::Unknown(name)) => {
                notes.add(format!("a {name} layer"));
                for &(_, len) in &rec.chans {
                    r.take(len)?;
                }
                continue;
            }
            None => None,
        };
        // A fill layer is drawn from its settings, its pixels are not needed either.
        let extra = rec.extra.settled();
        let bare = adjust.is_some() || extra.fill.is_some();
        if !bare {
            guard::room(w as u64 * h as u64 * d.bytes() as u64)?;
        }
        let mut rgba = vec![0u8; if bare { 0 } else { w * h * d.bytes() }];
        let mut has_alpha = bare;
        let mut mask = None;
        let mut chans = rec.chans.iter().map(|&(id, len)| Ok((id, r.take(len)?))).collect::<Result<Vec<_>, String>>()?;
        // Ink fills all four bytes until it is RGB, so the transparency has to wait.
        chans.sort_by_key(|c| c.0 == -1);
        let colour_end = chans.iter().position(|c| c.0 == -1).unwrap_or(chans.len());
        for i in 0..=chans.len() {
            if let Some(ink) = ink.filter(|_| i == colour_end) {
                ink.to_rgb(d, &mut rgba, 0.0);
            }
            let Some(&(id, data)) = chans.get(i) else { break };
            if let (-2, Some(m)) = (id, &rec.mask) {
                mask = Some(read_psd_mask(data, m, bpc, w, h, &mut scratch)?);
                continue;
            }
            let offs = channel_offsets(id, colours);
            if offs.is_empty() || data.len() < 2 || bare {
                continue;
            }
            has_alpha |= id == -1;
            let comp = u16::from_be_bytes([data[0], data[1]]);
            let rest = &data[2..];
            let (counts, body) = if comp == 1 { rest.split_at((pl.lh * 2).min(rest.len())) } else { (&[][..], rest) };
            decode_plane(comp, counts, body, &pl, &mut rgba, offs, &mut scratch)?;
        }
        if !has_alpha {
            // No transparency channel (a Photoshop background layer): opaque inside its bounds.
            let x0 = pl.left.clamp(0, w as i64) as usize;
            let x1 = (pl.left + pl.lw as i64).clamp(0, w as i64) as usize;
            for y in 0..pl.lh {
                if let Some(cy) = pl.row_on_canvas(y) {
                    d.set_alpha(&mut rgba[(cy * w + x0) * d.bytes()..(cy * w + x1) * d.bytes()]);
                }
            }
        }
        d.premultiply(&mut rgba);
        let idx = layers.len();
        layers.push(LayerData {
            mask,
            mask_on: rec.mask.as_ref().is_none_or(|m| !m.off),
            adjust,
            name: rec.name.clone(),
            opacity,
            blend: blend_from_key(&rec.blend),
            visible,
            lock_alpha: rec.flags & 1 != 0 || rec.lspf.is_some_and(|v| v & 1 != 0),
            clip: rec.clipping != 0,
            group: false,
            open: true,
            parent: None,
            rgba,
            extra,
        });
        if let Some(top) = open.last_mut() {
            top.push(idx);
        }
    }
    Ok(count < 0)
}

/// A layer mask, laid onto a picture sized grey buffer.
fn read_psd_mask(data: &[u8], m: &PsdMask, bpc: usize, w: usize, h: usize, scratch: &mut Vec<u8>) -> Result<Vec<u8>, String> {
    guard::room(w as u64 * h as u64)?;
    let mut out = vec![m.around; w * h];
    let [top, left, bottom, right] = m.rect.map(i64::from);
    let (lw, lh) = (right - left, bottom - top);
    if !(0..=300_000).contains(&lw) || !(0..=300_000).contains(&lh) {
        return Err("PSD mask bounds are damaged".into());
    }
    if data.len() < 2 || lw == 0 || lh == 0 {
        return Ok(out);
    }
    let pl = Place { left, top, lw: lw as usize, lh: lh as usize, bpc, w, h, step: 1 };
    let comp = u16::from_be_bytes([data[0], data[1]]);
    let rest = &data[2..];
    let (counts, body) = if comp == 1 { rest.split_at((pl.lh * 2).min(rest.len())) } else { (&[][..], rest) };
    decode_plane(comp, counts, body, &pl, &mut out, &[0], scratch)?;
    Ok(out)
}

/// The depth of a document made from a file with `bpc` bytes per sample.
fn depth_of(bpc: usize) -> Depth {
    Depth::from_bits(bpc as u32 * 8).unwrap_or_default()
}

/// The flattened image at the end of the file as one layer.
fn read_psd_merged(data: &[u8], nch: usize, colour: usize, ink: Option<&Ink>, alpha: bool, bpc: usize, w: usize, h: usize) -> Result<LayerData, String> {
    let mut r = Rd::new(data);
    let comp = r.u16()?;
    if matches!(comp, 2 | 3) {
        // Photoshop writes the merged image raw or RLE; ZIP here is only in rare files.
        return Err("PSD with a ZIP compressed merged image and no layers is not supported".into());
    }
    let used = nch.min(colour + alpha as usize);
    if used < colour {
        return Err("PSD merged image has too few channels".into());
    }
    let d = depth_of(bpc);
    let pl = Place { left: 0, top: 0, lw: w, lh: h, bpc, w, h, step: d.bytes() };
    guard::room(w as u64 * h as u64 * d.bytes() as u64)?;
    let mut rgba = vec![0u8; w * h * d.bytes()];
    let counts = if comp == 1 { r.take(nch * h * 2)? } else { &[][..] };
    let mut scratch = Vec::new();
    for ch in 0..used {
        let (c, body) = if comp == 1 {
            let c = &counts[ch * h * 2..(ch + 1) * h * 2];
            (c, &r.b[r.p..])
        } else {
            (&[][..], r.take(w * h * bpc)?)
        };
        let offs = if ch == colour { &[3usize][..] } else { channel_offsets(ch as i16, colour) };
        if let Some(ink) = ink.filter(|_| ch == colour) {
            ink.to_rgb(d, &mut rgba, 0.0);
        }
        decode_plane(comp, c, body, &pl, &mut rgba, offs, &mut scratch)?;
        if comp == 1 {
            let n: usize = c.chunks_exact(2).map(|s| u16::from_be_bytes([s[0], s[1]]) as usize).sum();
            r.take(n)?;
        }
    }
    if let Some(ink) = ink.filter(|_| used == colour) {
        ink.to_rgb(d, &mut rgba, 0.0);
    }
    if used == colour {
        d.set_alpha(&mut rgba);
    }
    d.premultiply(&mut rgba);
    Ok(LayerData {
        mask: None,
        mask_on: true,
        adjust: None,
        name: "Background".into(),
        opacity: 1.0,
        blend: 0,
        visible: true,
        lock_alpha: false,
        clip: false,
        group: false,
        open: true,
        parent: None,
        rgba,
        extra: Default::default(),
    })
}

/// Opens a Photoshop file: 8, 16 or 32 bit RGB, CMYK (turned into sRGB) or Grayscale,
/// layers with groups. The document gets the file's depth. Without layers the flattened image becomes a single "Background" layer.
/// The notes say which of the file's layers and settings fude does not have.
pub fn load_psd(path: &Path) -> Result<(DocData, Notes), String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    parse_psd(&bytes)
}

pub(crate) fn parse_psd(b: &[u8]) -> Result<(DocData, Notes), String> {
    parse_psd_as(b, false)
}

/// Only the finished picture of a PSD, as a document of one layer.
pub(crate) fn parse_psd_flat(b: &[u8]) -> Result<DocData, String> {
    parse_psd_as(b, true).map(|(d, _)| d)
}

fn parse_psd_as(b: &[u8], flat: bool) -> Result<(DocData, Notes), String> {
    let small;
    let b = if crate::psb::is_psb(b) {
        guard::room(b.len() as u64)?;
        small = crate::psb::to_psd(b)?;
        &small[..]
    } else {
        b
    };
    let mut r = Rd::new(b);
    if r.take(4).ok() != Some(&b"8BPS"[..]) {
        return Err("not a PSD file".into());
    }
    match r.u16()? {
        1 => {}
        v => return Err(format!("unknown PSD version {v}")),
    }
    r.take(6)?;
    let nch = r.u16()? as usize;
    let h = r.u32()?;
    let w = r.u32()?;
    let depth = r.u16()?;
    let mode = r.u16()?;
    let bpc = match depth {
        8 => 1,
        16 => 2,
        32 => 4,
        d => return Err(format!("{d} bit PSD files are not supported, only 8, 16 and 32 bit")),
    };
    guard::document(w, h, depth_of(bpc), b.len() as u64)?;
    let colours = match mode {
        3 => 3,
        1 => 1,
        4 => 4,
        m => return Err(format!("PSD colour mode {m} is not supported, only RGB, CMYK and Grayscale")),
    };
    let (w, h) = (w as usize, h as usize);
    let cm = r.u32()? as usize;
    r.take(cm)?;
    let res = r.u32()? as usize;
    let res = r.take(res)?;
    let icc = psd_resource(res, PSD_ICC).map(|p| p.to_vec());
    let named = icc.is_some();
    let (mut color, ink) = if colours == 4 {
        let ink = Ink::new(icc, true);
        (Embedded { note: Some(ink.note()), ..Default::default() }, Some(ink))
    } else {
        (Embedded::read(icc, colours == 1), None)
    };
    let lm_len = r.u32()? as usize;
    let lm = r.take(lm_len)?;

    let mut layers = Vec::new();
    let mut notes = Notes::default();
    let merged_alpha = match find_layer_info(lm) {
        // A layer count below zero says that the picture has transparency.
        Some(li) if flat => li[0] & 0x80 != 0,
        Some(li) => read_psd_layers(li, colours, ink.as_ref(), bpc, w, h, &mut layers, &mut notes)?,
        None => false,
    };
    crate::stylepsd::settle_light(&mut layers, res);
    crate::extras::settle_links(&mut layers, psd_resource(res, crate::extras::PSD_LINKS));
    crate::patt::settle(&mut layers, lm);
    crate::objectpsd::settle(&mut layers, lm);
    if !layers.iter().any(|l| !l.group) {
        layers.push(read_psd_merged(&b[r.p..], nch, colours, ink.as_ref(), merged_alpha, bpc, w, h)?);
    }
    let active = layers.iter().rposition(|l| !l.group).unwrap_or(0);
    let mut extra = Extra::default();
    let names = crate::channels::psd_read_names(|id| psd_resource(res, id));
    extra.saved = read_psd_saved(&b[r.p..], nch, colours, &names, merged_alpha, bpc, w, h).unwrap_or_default();
    for l in &mut layers {
        color.apply(depth_of(bpc), &mut l.rgba);
    }
    // 32 bit files hold light. Painting needs a curve.
    if let Some((p, light)) = crate::planes::from_light(&color.profile, named).filter(|_| bpc == 4 && color.gray.is_none()) {
        for l in &mut layers {
            crate::planes::curve(&light, &mut l.rgba);
        }
        color.profile = p;
    }
    Ok((DocData { w: w as u32, h: h as u32, active, depth: depth_of(bpc), layers, profile: color.profile, note: color.note, extra }, notes))
}

/// The alpha channels behind the flattened picture that have a name: selections kept with
/// the file. A damaged or unusual one is left out, the picture opens all the same.
#[allow(clippy::too_many_arguments)]
fn read_psd_saved(data: &[u8], nch: usize, colours: usize, names: &[String], alpha: bool, bpc: usize, w: usize, h: usize) -> Result<Vec<crate::channels::Saved>, String> {
    // The transparency has a name of its own in newer files only.
    let own = names.first().is_some_and(|n| n == "Transparency") && alpha;
    let names = &names[own as usize..];
    let first = colours + alpha as usize;
    let count = nch.saturating_sub(first).min(names.len()).min(crate::channels::MAX);
    let mut out = Vec::new();
    if count == 0 {
        return Ok(out);
    }
    let mut r = Rd::new(data);
    let comp = r.u16()?;
    if comp > 1 {
        return Ok(out);
    }
    let pl = Place { left: 0, top: 0, lw: w, lh: h, bpc, w, h, step: 1 };
    let counts = if comp == 1 { r.take(nch * h * 2)? } else { &[][..] };
    let mut scratch = Vec::new();
    for ch in 0..first + count {
        let (c, body) = if comp == 1 {
            let c = &counts[ch * h * 2..(ch + 1) * h * 2];
            (c, r.take(c.chunks_exact(2).map(|s| u16::from_be_bytes([s[0], s[1]]) as usize).sum())?)
        } else {
            (&[][..], r.take(w * h * bpc)?)
        };
        if ch >= first {
            let mut m = vec![0u8; w * h];
            decode_plane(comp, c, body, &pl, &mut m, &[0], &mut scratch)?;
            out.push(crate::channels::Saved::new(&names[ch - first], &m));
        }
    }
    Ok(out)
}

/// The flat picture files fude opens, besides its own and the layered ones.
pub const IMAGE_EXTS: [&str; 6] = ["png", "jpg", "jpeg", "tif", "tiff", "webp"];

pub fn is_tiff(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("tif") || e.eq_ignore_ascii_case("tiff"))
}

/// The image resource `want` of a PSD.
fn psd_resource(res: &[u8], want: u16) -> Option<&[u8]> {
    let mut r = Rd::new(res);
    while r.take(4).ok()? == b"8BIM" {
        let id = r.u16().ok()?;
        // The name is a length byte and text, padded to an even size together.
        let n = r.take(1).ok()?[0] as usize;
        r.take(n + (n + 1) % 2).ok()?;
        let len = r.u32().ok()? as usize;
        let data = r.take(len).ok()?;
        if id == want {
            return Some(data);
        }
        r.take(len % 2).ok()?;
    }
    None
}

/// A flat picture: premultiplied RGBA and what its colours mean.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub depth: Depth,
    pub rgba: Vec<u8>,
    pub color: Embedded,
}

impl Picture {
    /// The pixels as a document of this depth and profile needs them. The conversion of
    /// the colours happens at the finer of the two depths.
    pub fn fit(self, to: Depth, profile: &DocProfile) -> Vec<u8> {
        let fine = if to.bits() > self.depth.bits() { to } else { self.depth };
        let mut px = self.depth.converted(self.rgba, fine);
        let _ = icc::convert_pixels(&mut px, fine, &self.color.profile, profile);
        fine.converted(px, to)
    }
}

/// Loads PNG/JPEG/TIFF/WebP. A PNG with 16 bits keeps them.
pub fn import_image(path: &Path) -> Result<Picture, String> {
    if is_tiff(path) {
        let (w, h, mut rgba, icc, gray) = crate::tiff::load_with_profile(path)?;
        let mut color = Embedded::read(icc, gray);
        color.apply_all(Depth::U8, &mut rgba);
        return Ok(Picture { w, h, depth: Depth::U8, rgba, color });
    }
    decode_picture(image::ImageReader::open(path).map_err(|e| e.to_string())?, true)
}

/// A picture file in memory; `name` tells what kind it is meant to be.
pub(crate) fn picture_from(name: &str, b: &[u8]) -> Result<Picture, String> {
    if is_tiff(Path::new(name)) {
        let (w, h, mut rgba, icc, gray) = crate::tiff::pixels(crate::tiff::Tiff::new(Cursor::new(b))?)?;
        let mut color = Embedded::read(icc, gray);
        color.apply_all(Depth::U8, &mut rgba);
        return Ok(Picture { w, h, depth: Depth::U8, rgba, color });
    }
    let r = image::ImageReader::new(Cursor::new(b)).with_guessed_format().map_err(|e| e.to_string())?;
    decode_picture(r, true)
}

/// How big the picture in a file is, without unpacking it.
pub(crate) fn picture_size(ext: &str, b: &[u8]) -> Option<[u32; 2]> {
    let [w, h] = match ext {
        "psd" | "psb" => {
            let v = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
            [v(18)?, v(14)?]
        }
        "tif" => {
            let t = crate::tiff::Tiff::new(Cursor::new(b)).ok()?;
            if (5..=8).contains(&t.orientation) { [t.h, t.w] } else { [t.w, t.h] }
        }
        _ => image::ImageReader::new(Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok()?.into(),
    };
    ((1..=30000).contains(&w) && (1..=30000).contains(&h)).then_some([w, h])
}

pub(crate) fn decode_picture<R: std::io::BufRead + std::io::Seek>(r: image::ImageReader<R>, deep: bool) -> Result<Picture, String> {
    use image::ImageDecoder;
    let format = r.format().ok_or("this kind of picture is not known")?;
    let mut file = r.into_inner();
    let len = file.seek(SeekFrom::End(0)).and_then(|n| file.rewind().map(|_| n)).map_err(|e| e.to_string())?;
    let mut dec = image::ImageReader::with_format(file, format).into_decoder().map_err(|e| e.to_string())?;
    // JPEG and WebP can hold a plain picture in next to nothing, up to a point that is fine.
    if dec.total_bytes() > 512 << 20 {
        guard::packed(dec.total_bytes(), len)?;
    }
    guard::room(guard::unpacked(&dec, deep))?;
    let mut color = Embedded::read(dec.icc_profile().ok().flatten(), !dec.color_type().has_color());
    let (w, h, depth, mut rgba) = read_pixels(dec, deep)?;
    depth.premultiply(&mut rgba);
    color.apply_all(depth, &mut rgba);
    Ok(Picture { w, h, depth, rgba, color })
}

/// What `import_image` left aside in a file, for the status line.
pub fn import_note(path: &Path) -> Option<&'static str> {
    crate::tiff::note(path).or_else(|| crate::webp::note(path))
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

#[cfg(test)]
pub(crate) mod tests {
    /// A cut off or broken animation is named, never a reason not to open the picture.
    #[test]
    fn damaged_animation_is_left_out() {
        for b in [&b"ANIM\xff\0\0\0xx"[..], b"ANIM\x02\0\0\0xx", b"ANIM"] {
            let (e, note) = super::Extra::read(b, 4, 4, 1);
            assert!(e.anim.is_none() && note.is_some());
        }
        let (e, note) = super::Extra::read(b"NEXT\0\0\0\0tail", 4, 4, 1);
        assert!(e.anim.is_none() && note.is_none());
    }

    use super::*;

    fn layer(name: &str, opacity: f32, blend: u32, visible: bool, clip: bool, parent: Option<usize>, rgba: Vec<u8>) -> LayerData {
        LayerData { name: name.into(), opacity, blend, visible, lock_alpha: false, clip, group: false, open: true, parent, rgba, mask: None, mask_on: true, adjust: None, extra: Default::default() }
    }

    fn group(name: &str, opacity: f32, blend: u32, visible: bool, open: bool, parent: Option<usize>) -> LayerData {
        LayerData { name: name.into(), opacity, blend, visible, lock_alpha: false, clip: false, group: true, open, parent, rgba: Vec::new(), mask: None, mask_on: true, adjust: None, extra: Default::default() }
    }

    /// Straight colour pattern with alpha 0, partial and full, returned premultiplied.
    fn pattern(w: u32, h: u32, seed: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for i in 0..w * h {
            let k = i.wrapping_mul(37).wrapping_add(seed * 101);
            let a = [0u8, 1, 17, 128, 200, 254, 255][(k % 7) as usize];
            v.extend_from_slice(&[(k * 13) as u8, (k * 7 + 3) as u8, (k * 29 + seed) as u8, a]);
        }
        premultiply(&mut v);
        v
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("fude_psd_{}_{name}.psd", std::process::id()))
    }

    /// Pixels of another depth, or too few of them, are an error and leave no file behind.
    #[test]
    fn wrong_lengths_are_errors() {
        let (w, h) = (10u32, 9u32);
        let path = temp("fude-wrong-length");
        for n in [16, 8, 3] {
            let px = vec![255u8; (w * h) as usize * n];
            let said = encode_png(&px, w, h).unwrap_err();
            assert!(said.contains("instead of 360"), "{said}");
            assert!(encode_png_in(&px, w, h, &None).is_err() && encode_gray_png(&px, w, h).is_err());
            assert!(export_png(&path, px.clone(), w, h, &None).is_err());
            assert!(export_jpeg(&path, px.clone(), w, h, &None).is_err());
            assert!(crate::webp::export(&path, px.clone(), w, h, &None).is_err());
            assert!(n == 8 || png_with(&px, w, h, Depth::U16, Vec::new()).is_err());
            assert!(!path.exists());
        }
        assert!(encode_png(&[9; 360], w, h).is_ok() && encode_gray_png(&[9; 90], w, h).is_ok());
    }

    /// A file as fude wrote it at this version of the format.
    fn old_fude(version: u32, doc: &DocData) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for v in [version, doc.w, doc.h, doc.layers.len() as u32, doc.active as u32] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        let part = |out: &mut Vec<u8>, b: &[u8]| {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        };
        for l in &doc.layers {
            part(&mut out, l.name.as_bytes());
            out.extend_from_slice(&l.opacity.to_le_bytes());
            out.extend_from_slice(&l.blend.to_le_bytes());
            out.extend_from_slice(&[l.visible as u8, l.lock_alpha as u8]);
            if version == 1 {
                out.extend_from_slice(&[0, 0]);
            } else {
                out.extend_from_slice(&[l.clip as u8, l.group as u8 | (l.open as u8) << 1 | (l.adjust.is_some() as u8) << 2]);
                out.extend_from_slice(&l.parent.map_or(NO_PARENT, |p| p as u32).to_le_bytes());
            }
            match &l.adjust {
                _ if l.group => part(&mut out, &[]),
                Some(a) => part(&mut out, &a.encode()),
                None => part(&mut out, &encode_png(&l.rgba, doc.w, doc.h).unwrap()),
            }
            if version >= 3 && !l.group {
                out.push(l.mask_on as u8);
                part(&mut out, &l.mask.as_ref().map_or(Vec::new(), |m| encode_gray_png(m, doc.w, doc.h).unwrap()));
            }
            if version >= 5 {
                part(&mut out, &l.extra.encode());
            }
        }
        out
    }

    /// Every version of the format there has been still opens, in 8 bit and pixel for pixel.
    #[test]
    fn older_fude_files_open() {
        let (w, h) = (6u32, 4u32);
        for version in 1..=5 {
            let mut a = layer("Below", 0.5, 2, true, false, None, pattern(w, h, 1));
            a.lock_alpha = true;
            let mut layers = vec![a, layer("Top", 1.0, 0, false, version > 1, (version > 1).then_some(2), pattern(w, h, 2))];
            if version > 1 {
                layers.push(group("Group", 0.7, 0, true, false, None));
            }
            if version > 2 {
                layers[1].mask = Some((0..w * h).map(|i| (i * 10) as u8).collect());
                layers[1].mask_on = false;
            }
            if version > 3 {
                layers.push(LayerData { adjust: Some(crate::adjust::Adjust::Levels([9.0, 200.0, 1.5, 0.0, 255.0])), ..layer("Levels", 1.0, 0, true, false, None, Vec::new()) });
            }
            if version > 4 {
                layers[0].extra.style = Some(Default::default());
            }
            let doc = DocData { w, h, active: 1, layers, ..Default::default() };
            let file = old_fude(version, &doc);
            let (back, _) = parse_fude(&file).unwrap_or_else(|e| panic!("version {version}: {e}"));
            assert_eq!((back.w, back.h, back.active, back.depth, back.layers.len()), (w, h, 1, Depth::U8, doc.layers.len()), "version {version}");
            for (l, was) in back.layers.iter().zip(&doc.layers) {
                assert_eq!((&l.name, l.opacity, l.blend, l.visible, l.lock_alpha, l.clip), (&was.name, was.opacity, was.blend, was.visible, was.lock_alpha, was.clip), "version {version}");
                assert_eq!((l.group, l.parent, &l.mask, l.mask_on), (was.group, was.parent, &was.mask, was.mask_on), "version {version}");
                assert!(l.rgba == was.rgba && l.adjust == was.adjust && l.extra.style.is_some() == was.extra.style.is_some(), "version {version}");
            }
            // Version 5 is what an 8 bit document is still written as.
            if version == 5 {
                let path = temp("fude-v5.fude");
                save_fude(&path, &doc).unwrap();
                assert!(std::fs::read(&path).unwrap() == file);
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    #[test]
    fn fude_keeps_layer_masks() {
        let (w, h) = (6u32, 4u32);
        let mut a = layer("Masked", 1.0, 0, true, false, None, pattern(w, h, 1));
        a.mask = Some((0..w * h).map(|i| (i * 10) as u8).collect());
        a.mask_on = false;
        let b = layer("Plain", 0.5, 2, true, false, None, pattern(w, h, 2));
        let doc = DocData { w, h, active: 1, layers: vec![a, b], ..Default::default() };
        let path = std::env::temp_dir().join(format!("fude-mask-test-{}.fude", std::process::id()));
        save_fude(&path, &doc).unwrap();
        let back = load_fude(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.layers[0].mask, doc.layers[0].mask);
        assert!(!back.layers[0].mask_on);
        assert!(back.layers[1].mask.is_none());
        assert_eq!(back.layers[1].rgba, doc.layers[1].rgba);
    }

    #[test]
    fn psd_keeps_masks_and_adjustment_layers() {
        use crate::adjust::Adjust;
        let (w, h) = (300u32, 5u32);
        let mask: Vec<u8> = (0..w * h).map(|i| if i % 7 < 3 { 255 } else { (i / 4) as u8 }).collect();
        let mut a = layer("Off", 1.0, 0, true, false, None, pattern(w, h, 1));
        a.mask = Some(mask.clone());
        a.mask_on = false;
        let mut b = layer("Levels", 0.5, 1, true, true, None, Vec::new());
        b.adjust = Some(Adjust::Levels([9.0, 200.0, 1.5, 0.0, 255.0]));
        b.mask = Some(mask.clone());
        let mut c = layer("Invert", 1.0, 0, false, false, None, Vec::new());
        c.adjust = Some(Adjust::Invert);
        let doc = DocData { w, h, active: 0, layers: vec![a, b, c], ..Default::default() };
        let path = temp("adjust");
        export_psd(&path, &doc, vec![0; (w * h * 4) as usize]).unwrap();
        let back = load_psd(&path);
        let _ = std::fs::remove_file(&path);
        let (back, notes) = back.unwrap();
        assert!(notes.text().is_none());
        assert_eq!(back.layers.len(), 3);
        for (x, y) in doc.layers.iter().zip(&back.layers) {
            assert_eq!((&x.name, &x.adjust, x.mask_on, x.blend, x.clip, x.visible), (&y.name, &y.adjust, y.mask_on, y.blend, y.clip, y.visible));
            assert!(x.mask == y.mask && x.rgba.len() == y.rgba.len());
        }
    }

    #[test]
    fn psd_keeps_a_mask() {
        let (w, h) = (2u32, 1u32);
        let mut a = layer("Masked", 1.0, 0, true, false, None, vec![255, 0, 0, 255, 255, 0, 0, 255]);
        a.mask = Some(vec![255, 0]);
        let doc = DocData { w, h, active: 0, layers: vec![a], ..Default::default() };
        let path = std::env::temp_dir().join(format!("fude-mask-psd-{}.psd", std::process::id()));
        export_psd(&path, &doc, vec![255, 0, 0, 255, 0, 0, 0, 0]).unwrap();
        let back = load_psd(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.0.layers[0].rgba, [255, 0, 0, 255, 255, 0, 0, 255]);
        assert_eq!(back.0.layers[0].mask.as_deref(), Some(&[255, 0][..]));
    }

    #[test]
    fn pack_row_unpacks_to_the_same_bytes() {
        let mut rows: Vec<Vec<u8>> = vec![vec![], vec![7], vec![1, 1], vec![2, 2, 2], vec![0; 300], (0..=255).collect()];
        // Mixed runs and literals across the 128 byte limits.
        let mut seed = 12345u32;
        for len in [127usize, 128, 129, 255, 256, 257, 1000, 2400] {
            let mut r = Vec::with_capacity(len);
            while r.len() < len {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let run = 1 + (seed >> 24) as usize % 140;
                let v = (seed >> 8) as u8;
                r.extend(std::iter::repeat_n(v, run.min(len - r.len())));
            }
            rows.push(r);
        }
        let (mut packed, mut back) = (Vec::new(), Vec::new());
        for row in &rows {
            packed.clear();
            pack_row(row, &mut packed);
            assert!(packed.len() <= row.len() + row.len().div_ceil(128), "PackBits grew too much");
            unpack_bits(&packed, row.len(), &mut back);
            assert_eq!(&back, row);
        }
    }

    #[test]
    fn psd_keeps_every_blend_mode() {
        let (w, h) = (2u32, 2u32);
        let layers: Vec<LayerData> = (0..PSD_KEYS.len() as u32).map(|m| layer(&format!("m{m}"), 1.0, m, true, false, None, pattern(w, h, 1))).collect();
        let doc = DocData { w, h, active: 0, layers, ..Default::default() };
        let path = temp("blend_modes");
        export_psd(&path, &doc, vec![0; (w * h * 4) as usize]).unwrap();
        let back = load_psd(&path);
        let _ = std::fs::remove_file(&path);
        let modes: Vec<u32> = back.unwrap().0.layers.iter().map(|l| l.blend).collect();
        assert_eq!(modes, (0..PSD_KEYS.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn psd_round_trip() {
        let (w, h) = (7u32, 5u32);
        // Bottom to top: Base, then Outer { Inner { Detail }, Shade }, Top, an empty group.
        let mut detail = layer("Detail", 0.25, 3, true, true, Some(2), pattern(w, h, 3));
        detail.lock_alpha = true;
        let doc = DocData {
            extra: Default::default(),
            w,
            h,
            active: 0,
            layers: vec![
                layer("Base", 1.0, 0, true, false, None, pattern(w, h, 1)),
                detail,
                group("Inner", 1.0, 0, true, false, Some(4)),
                layer("Shade", 0.6, 1, false, false, Some(4), pattern(w, h, 2)),
                group("Outer", 0.5, 2, true, true, None),
                layer("Top", 0.8, 12, true, true, None, pattern(w, h, 4)),
                group("Empty", 1.0, 13, false, true, None),
            ],
            ..Default::default()
        };
        let path = temp("round_trip");
        export_psd(&path, &doc, vec![0; (w * h * 4) as usize]).unwrap();
        let back = load_psd(&path);
        let _ = std::fs::remove_file(&path);
        let back = back.unwrap().0;
        assert_eq!((back.w, back.h), (w, h));
        assert_eq!(back.layers.len(), doc.layers.len());
        assert_eq!(back.active, 5);
        for (a, b) in doc.layers.iter().zip(&back.layers) {
            assert_eq!(a.name, b.name);
            assert_eq!(a.blend, b.blend, "{}", a.name);
            assert!((a.opacity - b.opacity).abs() <= 1.0 / 255.0, "{}", a.name);
            assert_eq!(a.visible, b.visible, "{}", a.name);
            assert_eq!(a.clip, b.clip, "{}", a.name);
            assert_eq!(a.lock_alpha, b.lock_alpha, "{}", a.name);
            assert_eq!(a.group, b.group, "{}", a.name);
            assert_eq!(a.parent, b.parent, "{}", a.name);
            if a.group {
                assert_eq!(a.open, b.open, "{}", a.name);
                assert!(b.rgba.is_empty());
                continue;
            }
            assert_eq!(a.rgba.len(), b.rgba.len());
            for (i, (x, y)) in a.rgba.iter().zip(&b.rgba).enumerate() {
                assert!((*x as i32 - *y as i32).abs() <= 2, "{} byte {i}: {x} vs {y}", a.name);
            }
        }
    }

    fn be16(o: &mut Vec<u8>, v: u16) {
        o.extend_from_slice(&v.to_be_bytes());
    }

    fn be32(o: &mut Vec<u8>, v: u32) {
        o.extend_from_slice(&v.to_be_bytes());
    }

    fn packbits(row: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < row.len() {
            let mut run = 1;
            while i + run < row.len() && row[i + run] == row[i] && run < 128 {
                run += 1;
            }
            if run >= 2 {
                out.push((1 - run as i32) as i8 as u8);
                out.push(row[i]);
                i += run;
            } else {
                let start = i;
                i += 1;
                while i < row.len() && i - start < 128 && !(i + 1 < row.len() && row[i] == row[i + 1]) {
                    i += 1;
                }
                out.push((i - start - 1) as u8);
                out.extend_from_slice(&row[start..i]);
            }
        }
        out
    }

    /// RLE rows for a plane: byte counts, then the packed rows. The first row starts with a
    /// -128 no-op byte, which readers must skip.
    fn rle(rows: &[&[u8]]) -> (Vec<u8>, Vec<u8>) {
        let (mut counts, mut data) = (Vec::new(), Vec::new());
        for (i, row) in rows.iter().enumerate() {
            let mut p = if i == 0 { vec![0x80] } else { Vec::new() };
            p.extend(packbits(row));
            be16(&mut counts, p.len() as u16);
            data.extend(p);
        }
        (counts, data)
    }

    fn rle_channel(rows: &[&[u8]]) -> Vec<u8> {
        let (counts, data) = rle(rows);
        let mut c = vec![0, 1];
        c.extend(counts);
        c.extend(data);
        c
    }

    fn header(o: &mut Vec<u8>, nch: u16, w: u32, h: u32, depth: u16, mode: u16) {
        o.extend_from_slice(b"8BPS");
        be16(o, 1);
        o.extend_from_slice(&[0; 6]);
        be16(o, nch);
        be32(o, h);
        be32(o, w);
        be16(o, depth);
        be16(o, mode);
        be32(o, 0);
        be32(o, 0);
    }

    #[test]
    fn psd_rle_layer_with_offset_mask_and_unicode_name() {
        let (w, h) = (3u32, 2u32);
        // Layer rect top 1, left -1, bottom 3, right 3: 4 x 2, only its first row and last
        // three columns fall on the canvas.
        let a: [&[u8]; 2] = [&[255, 128, 0, 255], &[255; 4]];
        let rr: [&[u8]; 2] = [&[1, 200, 50, 9], &[7; 4]];
        let gg: [&[u8]; 2] = [&[2, 100, 100, 100], &[8; 4]];
        let bb: [&[u8]; 2] = [&[3, 4, 5, 6], &[9; 4]];
        let chans: Vec<(i16, Vec<u8>)> = vec![
            (-1, rle_channel(&a)),
            (0, rle_channel(&rr)),
            (1, rle_channel(&gg)),
            (2, rle_channel(&bb)),
            (-2, vec![0, 0, 77]), // 1 x 1 user mask, raw
        ];
        let mut li = Vec::new();
        be16(&mut li, 1);
        for v in [1i32, -1, 3, 3] {
            li.extend_from_slice(&v.to_be_bytes());
        }
        be16(&mut li, chans.len() as u16);
        for (id, d) in &chans {
            li.extend_from_slice(&id.to_be_bytes());
            be32(&mut li, d.len() as u32);
        }
        li.extend_from_slice(b"8BIMmul ");
        li.extend_from_slice(&[128, 1, 2, 0]); // opacity, clipped, hidden
        let mut extra = Vec::new();
        be32(&mut extra, 20);
        extra.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 0]);
        be32(&mut extra, 0);
        extra.extend_from_slice(&[3, b'a', b'b', b'c']);
        let units: Vec<u16> = "Ebene \u{e4}".encode_utf16().collect();
        extra.extend_from_slice(b"8BIMluni");
        be32(&mut extra, 4 + units.len() as u32 * 2);
        be32(&mut extra, units.len() as u32);
        for u in &units {
            be16(&mut extra, *u);
        }
        be32(&mut li, extra.len() as u32);
        li.extend(extra);
        for (_, d) in &chans {
            li.extend_from_slice(d);
        }
        if li.len() % 2 != 0 {
            li.push(0);
        }
        let mut f = Vec::new();
        header(&mut f, 3, w, h, 8, 3);
        be32(&mut f, li.len() as u32 + 8);
        be32(&mut f, li.len() as u32);
        f.extend(li);
        be32(&mut f, 0);
        be16(&mut f, 0);
        f.extend(std::iter::repeat_n(0, (w * h * 3) as usize));

        let doc = parse_psd(&f).unwrap().0;
        assert_eq!(doc.layers.len(), 1);
        let l = &doc.layers[0];
        assert_eq!(l.name, "Ebene \u{e4}");
        assert_eq!(l.blend, 1);
        assert!((l.opacity - 128.0 / 255.0).abs() < 1e-6);
        assert!(l.clip && !l.visible && !l.group && l.parent.is_none());
        let mut want = vec![0u8; 3 * 2 * 4];
        want[12..24].copy_from_slice(&[200, 100, 4, 128, 50, 100, 5, 0, 9, 100, 6, 255]);
        premultiply(&mut want);
        assert_eq!(l.rgba, want);
    }

    /// 16 bit, with a ZIP layer: raw and with prediction.
    pub(crate) fn deep_psd() -> Vec<u8> {
        let raw: Vec<u8> = (0..20u32 * 10).flat_map(|i| (i as u16 * 300).to_be_bytes()).collect();
        let z = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 6);
        let chan = |comp: u8| [&[0, comp][..], &z].concat();
        one_layer_psd(20, 10, 16, &[(-1, chan(2)), (0, chan(3)), (1, chan(2)), (2, chan(3))])
    }

    /// A PSD with one layer covering the canvas, channels as given (alpha, red, green, blue).
    fn one_layer_psd(w: u32, h: u32, depth: u16, chans: &[(i16, Vec<u8>)]) -> Vec<u8> {
        let mut li = Vec::new();
        be16(&mut li, 1);
        for v in [0i32, 0, h as i32, w as i32] {
            li.extend_from_slice(&v.to_be_bytes());
        }
        be16(&mut li, chans.len() as u16);
        for (id, d) in chans {
            li.extend_from_slice(&id.to_be_bytes());
            be32(&mut li, d.len() as u32);
        }
        li.extend_from_slice(b"8BIMnorm");
        li.extend_from_slice(&[255, 0, 0, 0]);
        let mut extra = Vec::new();
        be32(&mut extra, 0);
        be32(&mut extra, 0);
        extra.extend_from_slice(&[3, b'z', b'i', b'p']);
        be32(&mut li, extra.len() as u32);
        li.extend(extra);
        for (_, d) in chans {
            li.extend_from_slice(d);
        }
        if li.len() % 2 != 0 {
            li.push(0);
        }
        let mut f = Vec::new();
        header(&mut f, 3, w, h, depth, 3);
        be32(&mut f, li.len() as u32 + 8);
        be32(&mut f, li.len() as u32);
        f.extend(li);
        be32(&mut f, 0);
        be16(&mut f, 0);
        f.extend(std::iter::repeat_n(0, (w * h * 3 * depth as u32 / 8) as usize));
        f
    }

    /// ZIP channel data: compression word, then zlib. `predict` stores row differences.
    fn zip_channel(rows: &[&[u8]], predict: bool, bpc: usize) -> Vec<u8> {
        let mut plain = Vec::new();
        for row in rows {
            let mut r = row.to_vec();
            if predict {
                if bpc == 2 {
                    for i in (1..r.len() / 2).rev() {
                        let v = u16::from_be_bytes([r[2 * i], r[2 * i + 1]]).wrapping_sub(u16::from_be_bytes([r[2 * i - 2], r[2 * i - 1]]));
                        r[2 * i..2 * i + 2].copy_from_slice(&v.to_be_bytes());
                    }
                } else {
                    for i in (1..r.len()).rev() {
                        r[i] = r[i].wrapping_sub(r[i - 1]);
                    }
                }
            }
            plain.extend(r);
        }
        let mut c = vec![0, if predict { 3 } else { 2 }];
        c.extend(miniz_oxide::deflate::compress_to_vec_zlib(&plain, 6));
        c
    }

    #[test]
    fn psd_zip_layers_with_and_without_prediction() {
        let a: [&[u8]; 2] = [&[255, 255, 128], &[0, 255, 255]];
        let rr: [&[u8]; 2] = [&[10, 200, 30], &[250, 5, 128]];
        let gg: [&[u8]; 2] = [&[1, 2, 3], &[255, 0, 255]];
        let bb: [&[u8]; 2] = [&[9, 9, 9], &[100, 50, 25]];
        let chans = vec![(-1, zip_channel(&a, true, 1)), (0, zip_channel(&rr, false, 1)), (1, zip_channel(&gg, true, 1)), (2, zip_channel(&bb, false, 1))];
        let doc = parse_psd(&one_layer_psd(3, 2, 8, &chans)).unwrap().0;
        let mut want = Vec::new();
        for y in 0..2 {
            for x in 0..3 {
                want.extend_from_slice(&[rr[y][x], gg[y][x], bb[y][x], a[y][x]]);
            }
        }
        premultiply(&mut want);
        assert_eq!(doc.layers[0].name, "zip");
        assert_eq!(doc.layers[0].rgba, want);

        // 16 bit with prediction on words: every bit stays.
        let ne = |v: &[u16]| v.iter().flat_map(|x| x.to_ne_bytes()).collect::<Vec<u8>>();
        let w16 = |v: &[u16]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let full = w16(&[0xffff, 0xffff]);
        let red = w16(&[0x0000, 0x8012]);
        let rest = w16(&[0xffff, 0x0304]);
        let chans = vec![
            (-1, zip_channel(&[&full], true, 2)),
            (0, zip_channel(&[&red], true, 2)),
            (1, zip_channel(&[&rest], true, 2)),
            (2, zip_channel(&[&rest], false, 2)),
        ];
        let doc = parse_psd(&one_layer_psd(2, 1, 16, &chans)).unwrap().0;
        assert!(doc.depth == Depth::U16);
        assert_eq!(doc.layers[0].rgba, ne(&[0, 0xffff, 0xffff, 0xffff, 0x8012, 0x0304, 0x0304, 0xffff]));

        // Cut short: an error, not a panic.
        let mut cut = chans.clone();
        // Compression word, zlib header and one byte of data: the row cannot fill.
        cut[1].1.truncate(5);
        assert!(parse_psd(&one_layer_psd(2, 1, 16, &cut)).is_err());
    }

    #[test]
    fn psd_flat_rgb_rle_becomes_background() {
        let (w, h) = (2u32, 2u32);
        let planes: [[&[u8]; 2]; 3] = [[&[10, 20], &[30, 30]], [&[1, 1], &[2, 3]], [&[255, 0], &[9, 9]]];
        let mut counts = Vec::new();
        let mut data = Vec::new();
        for p in &planes {
            let (c, d) = rle(p);
            counts.extend(c);
            data.extend(d);
        }
        let mut f = Vec::new();
        header(&mut f, 3, w, h, 8, 3);
        be32(&mut f, 0);
        be16(&mut f, 1);
        f.extend(counts);
        f.extend(data);
        let doc = parse_psd(&f).unwrap().0;
        assert_eq!(doc.layers.len(), 1);
        assert_eq!(doc.layers[0].name, "Background");
        assert_eq!(doc.layers[0].rgba, [10, 1, 255, 255, 20, 1, 0, 255, 30, 2, 9, 255, 30, 3, 9, 255]);
    }

    #[test]
    fn psd_flat_gray_16_bit() {
        let mut f = Vec::new();
        header(&mut f, 1, 2, 1, 16, 1);
        be32(&mut f, 0);
        be16(&mut f, 0);
        f.extend_from_slice(&[0xff, 0xff, 0x80, 0x12]);
        let doc = parse_psd(&f).unwrap().0;
        assert!(doc.depth == Depth::U16);
        let want: Vec<u8> = [[0xffffu16; 4], [0x8012, 0x8012, 0x8012, 0xffff]].concat().iter().flat_map(|v| v.to_ne_bytes()).collect();
        assert_eq!(doc.layers[0].rgba, want);
    }

    /// Two CMYK layers put together by hand, without a profile: the plain formula, with and
    /// without a transparency channel, which comes first in the file.
    #[test]
    fn psd_cmyk_layers() {
        let (w, h) = (3u32, 1u32);
        let chans = |a: Option<[u8; 3]>, ink: [[u8; 3]; 4]| -> Vec<(i16, Vec<u8>)> {
            let raw = |v: [u8; 3]| [&[0u8, 0][..], &v].concat();
            a.map(|a| (-1i16, raw(a))).into_iter().chain(ink.iter().enumerate().map(|(k, v)| (k as i16, raw(*v)))).collect()
        };
        // Stored inverted: 255 is no ink.
        let layers = [
            chans(None, [[0, 255, 255], [255, 0, 255], [255, 255, 255], [255, 255, 0]]),
            chans(Some([255, 0, 128]), [[255, 9, 255], [255, 9, 0], [0, 9, 0], [255, 9, 255]]),
        ];
        let mut li = Vec::new();
        be16(&mut li, 2);
        for c in &layers {
            for v in [0, 0, h, w] {
                be32(&mut li, v);
            }
            be16(&mut li, c.len() as u16);
            for (id, d) in c {
                li.extend_from_slice(&id.to_be_bytes());
                be32(&mut li, d.len() as u32);
            }
            li.extend_from_slice(b"8BIMnorm");
            li.extend_from_slice(&[255, 0, 0, 0]);
            be32(&mut li, 12);
            be32(&mut li, 0);
            be32(&mut li, 0);
            li.extend_from_slice(&[1, b'a', 0, 0]);
        }
        layers.iter().flatten().for_each(|(_, d)| li.extend_from_slice(d));
        li.resize(li.len().next_multiple_of(2), 0);
        let mut f = Vec::new();
        header(&mut f, 4, w, h, 8, 4);
        be32(&mut f, li.len() as u32 + 8);
        be32(&mut f, li.len() as u32);
        f.extend(li);
        be32(&mut f, 0);
        let doc = parse_psd(&f).unwrap().0;
        assert_eq!(doc.layers.len(), 2);
        assert_eq!(doc.layers[0].rgba, [0, 255, 255, 255, 255, 0, 255, 255, 0, 0, 0, 255]);
        assert_eq!(doc.layers[1].rgba, [255, 255, 0, 255, 0, 0, 0, 0, 128, 0, 0, 128]);
        assert!(doc.note.unwrap().contains("CMYK"));
    }

    #[test]
    fn psd_rejects_unsupported() {
        let mut f = Vec::new();
        header(&mut f, 3, 1, 1, 8, 3);
        f[5] = 2;
        assert_eq!(parse_psd(&f).err().as_deref(), Some("PSB file is truncated"));
        let mut f = Vec::new();
        header(&mut f, 3, 1, 1, 8, 9);
        assert!(parse_psd(&f).err().unwrap().contains("mode 9"));
        let mut f = Vec::new();
        header(&mut f, 3, 1, 1, 8, 3);
        be32(&mut f, 0);
        be16(&mut f, 2);
        f.extend_from_slice(&[0; 8]);
        assert!(parse_psd(&f).err().unwrap().contains("ZIP"));
        assert!(parse_psd(b"8BPS\0\x01").is_err());
    }
}
