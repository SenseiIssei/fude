//! Layers whose pixels are drawn from something else that stays editable: a picture file
//! (file layers) or a shape (vector.rs). The layer's texture holds the finished pixels, so
//! the compositor, the layer styles and every export treat it like any other layer; only
//! painting is refused. Moving, scaling or turning such a layer changes where the source
//! goes and draws it anew from there, so nothing is lost however often it happens.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::canvas::{Canvas, IRect, Op, Xform, apply3, homography, invert3};
use crate::gpu::{self, Gpu, Tex, XformUniform};
use crate::object::Contents;
use crate::rays::Rays;
use crate::text::Text;
use crate::vector::{Vector, render_all};

pub const LOCKED: &str = "This layer is drawn from its source. Rasterize it first (Layer menu), or add a layer mask to paint on";

/// Time of the last change and length of a file: what tells two versions apart.
pub type Stamp = (u64, u64);

pub fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(p).ok().filter(|m| m.is_file())?;
    let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((t.as_nanos() as u64, m.len()))
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileLayer {
    pub path: Arc<Path>,
    /// Size of the picture in the file.
    pub size: [u32; 2],
    /// The version of the file the pixels come from.
    pub stamp: Stamp,
    /// Where the picture goes, in document pixels: its corners (top left, top right,
    /// bottom right, bottom left), or 4 x 4 bezier points when it is warped.
    pub pts: Vec<[f32; 2]>,
    /// The pixels want drawing anew from the file (scaled, or cut off before).
    pub stale: bool,
    /// The file is inside this document (object.rs); `path` only stands for it then.
    pub embedded: Option<Arc<Contents>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    File(FileLayer),
    Vector(Vector),
    Text(Text),
    Rays(Rays),
}

/// The corners when they make a parallelogram: top left, and the two edges from there.
fn affine(p: &[[f32; 2]]) -> Option<([f32; 2], [f32; 2], [f32; 2])> {
    let [a, b, c, d] = *<&[[f32; 2]; 4]>::try_from(p).ok()?;
    let (u, v) = ([b[0] - a[0], b[1] - a[1]], [d[0] - a[0], d[1] - a[1]]);
    let off = (a[0] + u[0] + v[0] - c[0]).abs() + (a[1] + u[1] + v[1] - c[1]).abs();
    let det = u[0] * v[1] - u[1] * v[0];
    (off < 0.02 && det.abs() > 1e-3).then_some((a, u, v))
}

/// Turn, width and height of an upright or turned box (height negative when mirrored).
pub fn box_of(p: &[[f32; 2]]) -> Option<(f32, f32, f32)> {
    let (_, u, v) = affine(p)?;
    let (w, h) = (u[0].hypot(u[1]), v[0].hypot(v[1]));
    if (u[0] * v[0] + u[1] * v[1]).abs() > 1e-3 * w * h {
        return None;
    }
    Some((u[1].atan2(u[0]), w, h * (u[0] * v[1] - u[1] * v[0]).signum()))
}

impl FileLayer {
    /// A picture in the middle of a document, made smaller when it does not fit.
    pub fn new(path: &Path, size: [u32; 2], stamp: Stamp, doc: [u32; 2]) -> Self {
        let [w, h] = size.map(|v| v as f32);
        let k = (doc[0] as f32 / w).min(doc[1] as f32 / h).min(1.0);
        let (w, h) = (w * k, h * k);
        let (x, y) = (((doc[0] as f32 - w) * 0.5).floor(), ((doc[1] as f32 - h) * 0.5).floor());
        Self { path: path.into(), size, stamp, pts: vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]], stale: false, embedded: None }
    }

    pub fn name(&self) -> String {
        if let Some(c) = &self.embedded {
            return format!("object {}", c.stem());
        }
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The file now holds a picture of another size. One of the same shape fills the same
    /// place; otherwise it keeps its width and middle, and its height follows.
    pub fn refit(&mut self, size: [u32; 2]) {
        let ratio = |s: [u32; 2]| s[1] as f32 / s[0].max(1) as f32;
        let k = ratio(size) / ratio(self.size).max(1e-6);
        self.size = size;
        if (k - 1.0).abs() < 0.01 {
            return;
        }
        if let Some((a, u, v)) = affine(&self.pts) {
            let m = [a[0] + (u[0] + v[0]) * 0.5, a[1] + (u[1] + v[1]) * 0.5];
            let at = |s: f32, t: f32| [m[0] + u[0] * s + v[0] * t * k, m[1] + u[1] * s + v[1] * t * k];
            self.pts = vec![at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
        }
    }

    /// What maps document pixels back to the picture, for a target starting at `o`.
    fn uniform(&self, o: [i32; 2]) -> XformUniform {
        let size = self.size.map(|v| v as f32);
        let p: Vec<[f32; 2]> = self.pts.iter().map(|p| [p[0] - o[0] as f32, p[1] - o[1] as f32]).collect();
        if let Some((a, u, v)) = affine(&p) {
            let (u, v) = (u.map(|c| c / size[0]), v.map(|c| c / size[1]));
            let det = u[0] * v[1] - u[1] * v[0];
            let mid = [a[0] + (u[0] * size[0] + v[0] * size[1]) * 0.5, a[1] + (u[1] * size[0] + v[1] * size[1]) * 0.5];
            return XformUniform::affine([v[1] / det, -u[1] / det, -v[0] / det, u[0] / det], mid, size, false);
        }
        let mut uni = XformUniform::affine([1.0, 0.0, 0.0, 1.0], [0.0; 2], size, false);
        let quad = if p.len() == 16 { [p[0], p[3], p[15], p[12]] } else { [p[0], p[1], p[2], p[3]] };
        let h = invert3(homography(quad)).unwrap_or([0.0; 9]);
        uni.mode = if p.len() == 16 { 2 } else { 1 };
        uni.hinv = [[h[0], h[1], h[2], 0.0], [h[3], h[4], h[5], 0.0], [h[6], h[7], h[8], 0.0]];
        if p.len() == 16 {
            for k in 0..8 {
                uni.mesh[k] = [p[k * 2][0], p[k * 2][1], p[k * 2 + 1][0], p[k * 2 + 1][1]];
            }
        }
        uni
    }
}

impl Source {
    /// The box everything drawn stays inside, in document pixels.
    pub fn bounds(&self) -> IRect {
        let f = match self {
            Source::File(f) => f,
            Source::Vector(v) => return v.bounds(),
            Source::Text(t) => return t.bounds(),
            Source::Rays(r) => return r.shape().bounds(),
        };
        // Enlarged pixels fade out over half their size around the edge.
        let whole = f.pts.iter().flatten().all(|v| v.fract() == 0.0);
        let soft = match affine(&f.pts) {
            Some((_, u, v)) if whole && u == [f.size[0] as f32, 0.0] && v == [0.0, f.size[1] as f32] => 0.0,
            Some((_, u, v)) => 1.0 + (u[0].hypot(u[1]) / f.size[0] as f32).max(v[0].hypot(v[1]) / f.size[1] as f32),
            // How far a pixel reaches is only guessed from its neighbours there.
            None => 3.0,
        };
        let bent = affine(&f.pts).is_none();
        // Half a pixel of the file around it, however large that gets in perspective. A
        // warp stays within what its points span.
        let (du, dv) = (0.5 / f.size[0] as f32, 0.5 / f.size[1] as f32);
        let mut rim = Vec::new();
        if let (true, Ok(q)) = (bent, <[[f32; 2]; 4]>::try_from(&f.pts[..])) {
            let h = homography(q);
            for (u, v) in [(-du, -dv), (1.0 + du, -dv), (1.0 + du, 1.0 + dv), (-du, 1.0 + dv)] {
                if h[6] * u + h[7] * v + h[8] > 1e-3 {
                    rim.push(apply3(&h, [u, v]));
                } else {
                    // Up to the horizon and beyond: the canvas cuts it off.
                    rim.extend([[-1e5; 2], [1e5; 2]]);
                }
            }
        } else if bent {
            let step = |a: usize, b: usize| (f.pts[a][0] - f.pts[b][0]).hypot(f.pts[a][1] - f.pts[b][1]);
            let across = (0..16).filter(|k| k % 4 < 3).map(|k| step(k, k + 1)).fold(0.0, f32::max) * 3.0 * du;
            let down = (0..12).map(|k| step(k, k + 4)).fold(0.0, f32::max) * 3.0 * dv;
            let m = across + down;
            rim.extend(f.pts.iter().flat_map(|p| [[p[0] - m, p[1] - m], [p[0] + m, p[1] + m]]));
        }
        let (mut a, mut b) = ([f32::MAX; 2], [f32::MIN; 2]);
        for p in f.pts.iter().chain(&rim) {
            (0..2).for_each(|k| (a[k], b[k]) = (a[k].min(p[k]), b[k].max(p[k])));
        }
        IRect::new((a[0] - soft).floor() as i32, (a[1] - soft).floor() as i32, (b[0] + soft).ceil() as i32, (b[1] + soft).ceil() as i32)
    }

    /// Moves every point through `f`; lines get `k` times as wide.
    pub fn map(&mut self, f: &dyn Fn([f32; 2]) -> [f32; 2], k: f32) {
        match self {
            Source::Vector(v) => v.map(f, k),
            Source::File(l) => l.pts.iter_mut().for_each(|p| *p = f(*p)),
            Source::Text(t) => t.map(f),
            Source::Rays(r) => r.map(f),
        }
    }

    /// The pixels inside `clip` (premultiplied, 8 bit) and where they go. None for a file,
    /// whose pixels are read elsewhere, and for something that does not show there.
    pub fn drawn(&self, clip: IRect) -> Option<(IRect, Vec<u8>)> {
        render_all(&self.parts()?, clip)
    }

    /// What it is drawn from, bottom to top (None: a file).
    pub fn parts(&self) -> Option<Vec<Vector>> {
        match self {
            Source::File(_) => None,
            Source::Vector(v) => Some(vec![v.clone()]),
            Source::Rays(r) => Some(vec![r.shape()]),
            Source::Text(t) => {
                let mut fonts = crate::fonts::Open::default();
                let laid = t.lay(&mut fonts);
                Some(t.shapes(&mut fonts, &laid))
            }
        }
    }

    /// What the layers panel says it is.
    pub fn kind(&self) -> String {
        match self {
            Source::File(f) => f.name(),
            Source::Vector(v) if v.panel => "panel".into(),
            Source::Vector(_) => "shape".into(),
            Source::Text(t) if t.balloon.is_some() => "balloon".into(),
            Source::Text(_) => "text".into(),
            Source::Rays(r) => if r.speed { "speed lines" } else { "focus lines" }.into(),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        match self {
            Source::Vector(v) => {
                out.push(1);
                v.encode(&mut out);
            }
            Source::Text(t) => {
                out.push(2);
                t.encode(&mut out);
            }
            Source::Rays(r) => {
                out.push(3);
                r.encode(&mut out);
            }
            Source::File(f) => {
                out.push(if f.embedded.is_some() { 4 } else { 0 });
                let path = f.path.to_string_lossy();
                out.extend_from_slice(&(path.len() as u32).to_le_bytes());
                out.extend_from_slice(path.as_bytes());
                f.size.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
                out.extend_from_slice(&f.stamp.0.to_le_bytes());
                out.extend_from_slice(&f.stamp.1.to_le_bytes());
                out.push(f.pts.len() as u8);
                f.pts.iter().flatten().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
                f.embedded.iter().for_each(|c| out.extend_from_slice(&c.id.to_le_bytes()));
            }
        }
        out
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let mut b = Bytes(b);
        match b.u8()? {
            kind @ (0 | 4) => {
                let n = b.u32()? as usize;
                let path = PathBuf::from(std::str::from_utf8(b.take(n)?).ok()?);
                let size = [b.u32()?, b.u32()?];
                let stamp = (b.u64()?, b.u64()?);
                let n = b.u8()?;
                if !matches!(n, 4 | 16) || size.contains(&0) || path.as_os_str().is_empty() {
                    return None;
                }
                let pts = (0..n).map(|_| b.point()).collect::<Option<Vec<_>>>()?;
                // Only its number is here; the document has the object itself.
                let embedded = match kind {
                    4 => Some(Arc::new(Contents { id: b.u64()?, rev: stamp.0, name: String::new(), size, bytes: Vec::new(), flat: Vec::new() })),
                    _ => None,
                };
                Some(Source::File(FileLayer { path: path.into(), size, stamp, pts, stale: false, embedded }))
            }
            1 => Vector::decode(&mut b).map(Source::Vector),
            2 => Text::decode(&mut b).map(Source::Text),
            3 => Rays::decode(&mut b).map(Source::Rays),
            _ => None,
        }
    }

    /// A document was opened from `dir`: when the file is not where it was, look for it
    /// beside the document, with as much of its old folders as fits.
    pub fn find_from(&mut self, dir: &Path) {
        let Source::File(f) = self else { return };
        if f.embedded.is_some() || f.path.exists() {
            return;
        }
        let parts: Vec<_> = f.path.components().collect();
        let tail = (1..=parts.len().min(5)).map(|n| dir.join(parts[parts.len() - n..].iter().collect::<PathBuf>()));
        if let Some(p) = tail.into_iter().find(|p| p.is_file()) {
            f.path = p.into();
        }
    }
}

/// Reads little endian values and stops at the end.
pub(crate) struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
    pub fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn u64(&mut self) -> Option<u64> {
        Some(self.u32()? as u64 | (self.u32()? as u64) << 32)
    }
    /// A number a drawing can use: finite and not absurd.
    pub fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits).filter(|v| v.is_finite() && v.abs() < 1e7)
    }
    pub fn point(&mut self) -> Option<[f32; 2]> {
        Some([self.f32()?, self.f32()?])
    }
}

/// Whether nothing of `r` is cut off by the document.
fn inside(r: &IRect, doc: &IRect) -> bool {
    r.x0 >= doc.x0 && r.y0 >= doc.y0 && r.x1 <= doc.x1 && r.y1 <= doc.y1
}

impl Canvas {
    pub fn active_source(&self) -> Option<&Source> {
        self.layers.get(self.active)?.source.as_deref()
    }

    pub fn file_layers(&self) -> impl Iterator<Item = (u64, &FileLayer)> {
        self.layers.iter().filter_map(|l| match l.source.as_deref() {
            Some(Source::File(f)) => Some((l.id, f)),
            _ => None,
        })
    }

    /// Draws a file's picture where the layer has it. The texture is only as big as what
    /// shows of it.
    pub(crate) fn draw_file(&self, gpu: &mut Gpu, f: &FileLayer, src: &Tex) -> (Tex, [i32; 2]) {
        let r = Source::File(f.clone()).bounds().intersect(&self.full());
        let (o, w, h) = if r.is_empty() { ([0, 0], 1, 1) } else { ([r.x0, r.y0], r.w(), r.h()) };
        let tex = Tex::layer(&gpu.device, "layer", w, h, self.depth);
        let mut enc = gpu.encoder("file layer");
        let off = gpu.arena.push(&f.uniform(o));
        let bind = gpu.pair_bind::<XformUniform>(&src.view, &src.view);
        {
            let mut pass = gpu::load_pass(&mut enc, &tex.view, "file layer");
            pass.set_pipeline(&gpu.pipes(self.depth).xform);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        gpu.submit(enc);
        (tex, o)
    }

    /// Gives layer `i` new pixels, returns the old ones.
    pub(crate) fn swap_pixels(&mut self, gpu: &Gpu, i: usize, (tex, origin): (Tex, [i32; 2])) -> (Tex, [i32; 2]) {
        let l = &mut self.layers[i];
        let old = (std::mem::replace(&mut l.tex, tex), std::mem::replace(&mut l.origin, origin));
        l.rev += 1;
        // Masked layers are always whole.
        if l.mask.is_some() {
            self.ensure_full(gpu, i);
        }
        self.full_dirty = true;
        self.lapse_turned(i);
        old
    }

    /// Swaps in a layer's source, and its pixels when `tex` has some (history).
    pub(crate) fn swap_source(&mut self, gpu: &Gpu, id: u64, source: Option<Box<Source>>, tex: Option<(Tex, [i32; 2])>) -> Option<Op> {
        let i = self.index_of(id)?;
        let source = std::mem::replace(&mut self.layers[i].source, source);
        let tex = tex.map(|t| self.swap_pixels(gpu, i, t));
        Some(Op::Source { id, source, tex })
    }

    /// A new layer showing a picture file, as one history step. `px` has the document's
    /// depth.
    pub fn add_file_layer(&mut self, gpu: &mut Gpu, f: FileLayer, px: &[u8]) {
        let src = Tex::layer(&gpu.device, "file", f.size[0], f.size[1], self.depth);
        gpu.write_raw(&src.texture, 0, 0, f.size[0], f.size[1], px);
        let i = self.add_in_slot(gpu, &crate::io::file_stem(&f.path));
        let t = self.draw_file(gpu, &f, &src);
        self.swap_pixels(gpu, i, t);
        self.layers[i].source = Some(Box::new(Source::File(f)));
        self.active = i;
        let id = self.layers[i].id;
        self.push_history("Place file", vec![Op::Remove { id }]);
    }

    /// The picture of a file was read: draws every layer that wants it. Not a history
    /// step, like the change of the file. True when the picture itself was new.
    pub fn show_file(&mut self, gpu: &mut Gpu, path: &Path, stamp: Stamp, size: [u32; 2], src: &Tex) -> bool {
        let mut new = false;
        for i in 0..self.layers.len() {
            let Some(Source::File(f)) = self.layers[i].source.as_deref() else { continue };
            if &*f.path != path || !(f.stale || f.stamp != stamp) {
                continue;
            }
            let mut f = f.clone();
            new |= f.stamp != stamp;
            f.refit(size);
            (f.stamp, f.stale) = (stamp, false);
            let t = self.draw_file(gpu, &f, src);
            self.swap_pixels(gpu, i, t);
            self.layers[i].source = Some(Box::new(Source::File(f)));
        }
        if new {
            self.modified = true;
            self.revision += 1;
        }
        new
    }

    /// Points the active file layer at another file, as one history step.
    pub fn relink(&mut self, gpu: &mut Gpu, path: &Path, stamp: Stamp, size: [u32; 2], px: &[u8]) {
        let Some(Source::File(f)) = self.active_source() else { return };
        let mut f = f.clone();
        f.refit(size);
        (f.path, f.stamp, f.stale) = (path.into(), stamp, false);
        let src = Tex::layer(&gpu.device, "file", size[0], size[1], self.depth);
        gpu.write_raw(&src.texture, 0, 0, size[0], size[1], px);
        let t = self.draw_file(gpu, &f, &src);
        let id = self.layers[self.active].id;
        if let Some(op) = self.swap_source(gpu, id, Some(Box::new(Source::File(f))), Some(t)) {
            self.push_history("Choose another file", vec![op]);
        }
    }

    /// Moves the sources of the layers `which` along with their pixels. Returns what
    /// undoes it. `was`: the document before its size changed. `k`: None when the pixels moved by whole pixels, so they stay good as
    /// long as nothing was cut off; otherwise how much bigger everything got.
    pub(crate) fn map_sources(&mut self, gpu: &Gpu, was: IRect, which: impl Fn(u64) -> bool, f: &dyn Fn([f32; 2]) -> [f32; 2], k: Option<f32>) -> Vec<Op> {
        let doc = self.full();
        let mut ops = Vec::new();
        for i in 0..self.layers.len() {
            let l = &mut self.layers[i];
            let Some(s) = l.source.as_mut().filter(|_| which(l.id)) else { continue };
            let old = s.clone();
            s.map(f, k.unwrap_or(1.0));
            let good = k.is_none() && inside(&old.bounds(), &was) && inside(&s.bounds(), &doc);
            ops.push(Op::Source { id: l.id, source: Some(old), tex: None });
            match &mut **s {
                _ if good => {}
                Source::File(p) => p.stale = true,
                _ => drop(self.redraw_source(gpu, i)),
            }
        }
        ops
    }

    /// Mirrors the active layer when it has a source (`across`: left to right).
    pub fn flip_source(&mut self, gpu: &mut Gpu, across: bool) {
        let i = self.active;
        self.ensure_full(gpu, i);
        let (w, h) = (self.w as usize, self.h as usize);
        let mut px = self.read_raw(gpu, i);
        let n = self.depth.bytes();
        if across {
            for row in px.chunks_exact_mut(w * n) {
                for x in 0..w / 2 {
                    let (a, b) = row.split_at_mut((w - 1 - x) * n);
                    a[x * n..(x + 1) * n].swap_with_slice(&mut b[..n]);
                }
            }
        } else {
            for y in 0..h / 2 {
                let (a, b) = px.split_at_mut((h - 1 - y) * w * n);
                a[y * w * n..(y + 1) * w * n].swap_with_slice(&mut b[..w * n]);
            }
        }
        let tex = Tex::layer(&gpu.device, "layer", self.w, self.h, self.depth);
        gpu.write_raw(&tex.texture, 0, 0, self.w, self.h, &px);
        let id = self.layers[i].id;
        let old = self.swap_pixels(gpu, i, (tex, [0, 0]));
        let (fw, fh) = (w as f32, h as f32);
        let mut ops = self.map_sources(gpu, self.full(), |l| l == id, &|p| if across { [fw - p[0], p[1]] } else { [p[0], fh - p[1]] }, None);
        if let Some(Op::Source { tex, .. }) = ops.first_mut() {
            *tex = Some(old);
        }
        self.push_history("Flip layer", ops);
    }

    /// Starts a free transform of a file layer with the whole picture, so every size comes
    /// from the file and not from pixels already scaled.
    pub fn begin_file_transform(&mut self, gpu: &mut Gpu, id: u64, src: Tex) -> bool {
        if self.xform.is_some() || self.stroke.is_some() || self.preview.is_some() {
            return false;
        }
        let Some(i) = self.index_of(id).filter(|&i| self.shows(i)) else { return false };
        let Some(Source::File(f)) = self.layers[i].source.as_deref() else { return false };
        self.xform = Some(Xform::of_file(id, src, f));
        self.start_preview(gpu, id);
        true
    }

    /// Ends a transform of a layer with a source. A file's place changes, and its pixels
    /// are the ones just shown.
    pub(crate) fn apply_source_transform(&mut self, gpu: &mut Gpu, x: Xform, shown: Tex) {
        let Some(i) = self.index_of(x.layer) else { return };
        if matches!(self.layers[i].source.as_deref(), Some(Source::Vector(_))) {
            return self.apply_vector_transform(gpu, x);
        }
        if let Some(s @ (Source::Text(_) | Source::Rays(_))) = self.layers[i].source.as_deref() {
            if x.identity() {
                return;
            }
            let s = x.placed_source(s);
            let t = self.draw_source(gpu, &s, self.full());
            if let Some(op) = self.swap_source(gpu, x.layer, Some(Box::new(s)), Some(t)) {
                self.push_history("Transform", vec![op]);
            }
            return;
        }
        let Some(Source::File(f)) = self.layers[i].source.as_deref() else { return };
        let mut f = f.clone();
        let pts = x.place_now();
        if pts == f.pts {
            return;
        }
        (f.pts, f.stale) = (pts, false);
        let s = Source::File(f);
        let r = s.bounds().intersect(&self.full());
        let (o, w, h) = if r.is_empty() { ([0, 0], 1, 1) } else { ([r.x0, r.y0], r.w(), r.h()) };
        let tex = Tex::layer(&gpu.device, "layer", w, h, self.depth);
        let mut enc = gpu.encoder("file layer");
        if r.is_empty() {
            gpu::clear_pass(&mut enc, &tex.view, wgpu::Color::TRANSPARENT);
        } else {
            gpu::copy_region(&mut enc, &shown.texture, (o[0] as u32, o[1] as u32), &tex.texture, (0, 0), w, h);
        }
        gpu.submit(enc);
        if let Some(op) = self.swap_source(gpu, x.layer, Some(Box::new(s)), Some((tex, o))) {
            self.push_history("Transform", vec![op]);
        }
    }

    /// The active layer keeps its pixels and forgets where they came from.
    pub fn rasterize_source(&mut self, gpu: &Gpu) -> bool {
        let Some(l) = self.layers.get(self.active).filter(|l| l.source.is_some()) else { return false };
        let id = l.id;
        if let Some(op) = self.swap_source(gpu, id, None, None) {
            self.push_history("Rasterize layer", vec![op]);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(pts: Vec<[f32; 2]>) -> FileLayer {
        FileLayer { path: Path::new("C:/a/b ü.png").into(), size: [40, 20], stamp: (5, 1 << 40), pts, stale: false, embedded: None }
    }

    #[test]
    fn sources_survive_saving() {
        for n in [4, 16] {
            let s = Source::File(file((0..n).map(|k| [k as f32 * 1.5, -(k as f32)]).collect()));
            let b = s.encode();
            assert_eq!(Source::decode(&b), Some(s));
            for k in 0..b.len() {
                assert_eq!(Source::decode(&b[..k]), None);
            }
        }
        assert_eq!(Source::decode(&[9, 0, 0]), None);
    }

    #[test]
    fn places_and_refits() {
        let f = FileLayer::new(Path::new("x.png"), [40, 20], (0, 0), [100, 101]);
        assert_eq!(f.pts, [[30.0, 40.0], [70.0, 40.0], [70.0, 60.0], [30.0, 60.0]]);
        let mut f = FileLayer::new(Path::new("x.png"), [400, 200], (0, 0), [100, 100]);
        assert_eq!(f.pts[2], [100.0, 75.0]);
        f.refit([800, 400]);
        assert_eq!(f.pts[2], [100.0, 75.0]);
        f.refit([100, 100]);
        assert_eq!((f.pts[0], f.pts[2]), ([0.0, 0.0], [100.0, 100.0]));
    }

    #[test]
    fn boxes_are_found_turned_and_mirrored() {
        let turn = |a: f32, w: f32, h: f32| {
            let (s, c) = a.sin_cos();
            let at = |x: f32, y: f32| [x * c - y * s + 50.0, x * s + y * c + 50.0];
            [at(0.0, 0.0), at(w, 0.0), at(w, h), at(0.0, h)]
        };
        for (a, w, h) in [(0.0, 10.0, 5.0), (1.0, 10.0, 5.0), (-2.0, 3.0, -40.0)] {
            let (b, x, y) = box_of(&turn(a, w, h)).unwrap();
            assert!((a - b).abs() < 1e-4 && (w - x).abs() < 1e-3 && (h - y).abs() < 1e-3);
        }
        assert_eq!(box_of(&[[0.0, 0.0], [10.0, 0.0], [15.0, 10.0], [5.0, 10.0]]), None);
        assert_eq!(box_of(&[[0.0, 0.0], [10.0, 0.0], [15.0, 10.0], [0.0, 10.0]]), None);
    }
}
