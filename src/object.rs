//! Embedded objects: a layer that shows a document (or a picture) kept inside this one.
//! It is a file layer whose file travels along (source.rs), so moving, scaling and
//! warping always start from the whole contents. The contents open in place of the
//! document, are changed like any other and go back into every layer that shows them.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::app::{Action, App};
use crate::canvas::{Canvas, Op};
use crate::gpu::{Gpu, Tex};
use crate::io::{DocData, LayerData, Picture};
use crate::source::{Bytes, FileLayer, Source, Stamp};
use crate::app::View;

/// What the Object menu does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    /// The picked layers become one object.
    Make,
    /// Opens the contents.
    Edit,
    /// Ends that, keeping the changes or not.
    Done(bool),
    /// Another file as contents.
    Replace,
    Export,
    /// Contents of its own, no longer shared with copies of the layer.
    Split,
    /// A file from disk as a new object.
    Place,
}

/// What an object holds: a file's bytes, and how it looks when that takes a whole
/// document to work out.
pub struct Contents {
    pub id: u64,
    /// Goes up with every change.
    pub rev: u64,
    /// A file name, whose ending says what the bytes are.
    pub name: String,
    pub size: [u32; 2],
    pub bytes: Vec<u8>,
    /// The finished picture as a .fude file of one layer; empty when `bytes` do.
    pub flat: Vec<u8>,
}

impl PartialEq for Contents {
    fn eq(&self, o: &Self) -> bool {
        (self.id, self.rev, self.size, &self.name) == (o.id, o.rev, o.size, &o.name)
    }
}

impl std::fmt::Debug for Contents {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} ({:x}, {} bytes)", self.name, self.id, self.bytes.len())
    }
}

fn new_id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(1);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_nanos() as u64);
    // Spread out, so two ids made right after each other differ in every part.
    (t ^ N.fetch_add(1, Relaxed) << 48).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1
}

/// Endings of the files an object can hold.
pub const KINDS: [&str; 9] = ["fude", "psd", "psb", "png", "jpg", "jpeg", "tif", "tiff", "webp"];

impl Contents {
    pub fn new(name: &str, size: [u32; 2], bytes: Vec<u8>, flat: Vec<u8>) -> Arc<Self> {
        Arc::new(Self { id: new_id(), rev: 1, name: name.into(), size, bytes, flat })
    }

    /// The contents of a picture file, once it proves to be one. `id`: 0 for a new one.
    #[cfg(test)]
    pub fn of_file(name: &str, bytes: Vec<u8>, id: u64) -> Result<Arc<Self>, String> {
        let mut c = Self { id: if id == 0 { new_id() } else { id }, rev: 1, name: name.into(), size: [1; 2], bytes, flat: Vec::new() };
        let p = c.picture()?;
        c.size = [p.w, p.h];
        Ok(Arc::new(c))
    }

    pub fn ext(&self) -> String {
        Path::new(&self.name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
    }

    pub fn stem(&self) -> String {
        crate::io::file_stem(Path::new(&self.name))
    }

    /// Which version of it a layer's pixels come from.
    pub fn stamp(&self) -> Stamp {
        (self.rev, self.bytes.len() as u64)
    }

    /// Stands for a path: one for each object.
    pub fn key(&self) -> Arc<Path> {
        Path::new(&format!("{:016x}/{}", self.id, self.name)).into()
    }

    /// The finished picture.
    pub fn picture(&self) -> Result<Picture, String> {
        let flat = if self.flat.is_empty() { &self.bytes } else { &self.flat };
        match self.ext().as_str() {
            "fude" => {
                let (d, _) = crate::io::parse_fude(flat)?;
                one_layer(d)
            }
            _ if !self.flat.is_empty() => one_layer(crate::io::parse_fude(flat)?.0),
            "psd" | "psb" => one_layer(crate::io::parse_psd_flat(flat)?),
            _ => crate::io::picture_from(&self.name, flat),
        }
    }

    /// The document to edit, and the blocks after its layers.
    pub fn document(&self) -> Result<(DocData, Vec<u8>), String> {
        match self.ext().as_str() {
            "fude" => crate::io::parse_fude(&self.bytes),
            "psd" | "psb" => crate::io::parse_psd(&self.bytes).map(|(d, _)| (d, Vec::new())),
            _ => {
                let p = self.picture()?;
                Ok((flat_doc(&self.stem(), p.w, p.h, p.depth, p.rgba, p.color.profile), Vec::new()))
            }
        }
    }

    /// The same contents changed.
    fn next(&self, size: [u32; 2], bytes: Vec<u8>, flat: Vec<u8>) -> Arc<Self> {
        Arc::new(Self { id: self.id, rev: self.rev + 1, name: format!("{}.fude", self.stem()), size, bytes, flat })
    }
}

fn one_layer(d: DocData) -> Result<Picture, String> {
    let (w, h, depth, profile) = (d.w, d.h, d.depth, d.profile);
    let rgba = d.layers.into_iter().map(|l| l.rgba).find(|px| !px.is_empty()).ok_or("the object holds no picture")?;
    Ok(Picture { w, h, depth, rgba, color: crate::icc::Embedded { profile, ..Default::default() } })
}

fn flat_doc(name: &str, w: u32, h: u32, depth: crate::depth::Depth, rgba: Vec<u8>, profile: crate::icc::DocProfile) -> DocData {
    let l = LayerData { name: name.into(), opacity: 1.0, visible: true, open: true, mask_on: true, rgba, ..Default::default() };
    DocData { w, h, depth, layers: vec![l], profile, ..Default::default() }
}

/// Every object of `layers` once.
pub fn all(layers: &[LayerData]) -> Vec<Arc<Contents>> {
    let mut v: Vec<Arc<Contents>> = Vec::new();
    for c in layers.iter().filter_map(|l| l.extra.source.as_ref()?.contents()) {
        if !v.iter().any(|o| o.id == c.id) {
            v.push(c.clone());
        }
    }
    v
}

/// The objects of a document, for its .fude file.
pub fn write(list: &[Arc<Contents>], out: &mut Vec<u8>) {
    out.extend_from_slice(&(list.len() as u32).to_le_bytes());
    for c in list {
        out.extend_from_slice(&c.id.to_le_bytes());
        out.extend_from_slice(&c.rev.to_le_bytes());
        c.size.iter().for_each(|v| out.extend_from_slice(&v.to_le_bytes()));
        for b in [c.name.as_bytes(), &c.bytes, &c.flat] {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
    }
}

pub fn read(b: &[u8]) -> Option<Vec<Arc<Contents>>> {
    let mut b = Bytes(b);
    let mut v = Vec::new();
    for _ in 0..b.u32()? {
        let (id, rev, size) = (b.u64()?, b.u64()?, [b.u32()?, b.u32()?]);
        let mut part = || {
            let n = b.u32()? as usize;
            b.take(n)
        };
        let (name, bytes, flat) = (part()?, part()?, part()?);
        if size.contains(&0) {
            return None;
        }
        v.push(Arc::new(Contents { id, rev, size, name: std::str::from_utf8(name).ok()?.into(), bytes: bytes.to_vec(), flat: flat.to_vec() }));
    }
    Some(v)
}

/// Gives the layers their objects. False when one is missing: its layer keeps its pixels.
pub fn settle(layers: &mut [LayerData], list: &[Arc<Contents>]) -> bool {
    let mut whole = true;
    for e in layers.iter_mut().map(|l| &mut l.extra) {
        let Some(Source::File(f)) = &mut e.source else { continue };
        let Some(c) = &f.embedded else { continue };
        match list.iter().find(|o| o.id == c.id) {
            Some(o) => (f.path, f.embedded) = (o.key(), Some(o.clone())),
            None => (whole, e.source) = (false, None),
        }
    }
    whole
}

impl Source {
    /// The object a layer shows.
    pub fn contents(&self) -> Option<&Arc<Contents>> {
        match self {
            Source::File(f) => f.embedded.as_ref(),
            Source::Vector(_) => None,
        }
    }
}

impl FileLayer {
    /// An object in the middle of a document.
    pub fn of_object(c: &Arc<Contents>, doc: [u32; 2]) -> Self {
        Self { embedded: Some(c.clone()), ..Self::new(&c.key(), c.size, c.stamp(), doc) }
    }

    /// Other contents: every pixel of them stays as big as it was, around the same middle.
    fn show(&mut self, c: &Arc<Contents>) {
        let k = [c.size[0] as f32 / self.size[0] as f32, c.size[1] as f32 / self.size[1] as f32];
        if let Ok([a, b, z, d]) = <[[f32; 2]; 4]>::try_from(&self.pts[..]) {
            let level = (0..2).all(|i| (a[i] + z[i] - b[i] - d[i]).abs() < 0.02);
            if level && k != [1.0; 2] {
                let at = |s: f32, t: f32| [0, 1].map(|i| (a[i] + z[i]) * 0.5 + (b[i] - a[i]) * s * k[0] + (d[i] - a[i]) * t * k[1]);
                self.pts = vec![at(-0.5, -0.5), at(0.5, -0.5), at(0.5, 0.5), at(-0.5, 0.5)];
                // An upright one stays on whole pixels, where nothing is blurred.
                let whole = b == [a[0] + self.size[0] as f32, a[1]] && d == [a[0], a[1] + self.size[1] as f32];
                if whole {
                    let o = [self.pts[0][0].round() - self.pts[0][0], self.pts[0][1].round() - self.pts[0][1]];
                    self.pts.iter_mut().for_each(|p| *p = [p[0] + o[0], p[1] + o[1]]);
                }
            }
        }
        (self.path, self.size, self.stamp, self.stale, self.embedded) = (c.key(), c.size, c.stamp(), false, Some(c.clone()));
    }
}

impl Canvas {
    /// The object of the active layer.
    pub fn active_object(&self) -> Option<&Arc<Contents>> {
        self.active_source()?.contents()
    }

    fn picture_tex(&self, gpu: &Gpu, c: &Contents, px: &[u8]) -> Tex {
        let t = Tex::layer(&gpu.device, "object", c.size[0], c.size[1], self.depth);
        gpu.write_raw(&t.texture, 0, 0, c.size[0], c.size[1], px);
        t
    }

    /// Puts an object in place of the picked layers, as one history step. `px`: its
    /// picture as this document needs it.
    fn swap_for_object(&mut self, gpu: &mut Gpu, f: FileLayer, px: &[u8], name: &str) {
        let Some(c) = f.embedded.clone() else { return };
        let roots = self.roots();
        let Some(&top) = roots.last() else { return };
        let src = self.picture_tex(gpu, &c, px);
        let mut layer = self.create_layer(gpu, name, None);
        let l = &self.layers[top];
        (layer.parent, layer.clip) = (l.parent, roots.iter().all(|&r| self.layers[r].clip));
        if roots.len() == 1 {
            (layer.blend, layer.opacity, layer.visible, layer.tags) = (l.blend, l.opacity, l.visible, l.tags);
        }
        (layer.tex, layer.origin) = self.draw_file(gpu, &f, &src);
        layer.source = Some(Box::new(Source::File(f)));
        let id = layer.id;
        self.layers.insert(top + 1, layer);
        let mut ops = vec![Op::Remove { id }];
        let gone: Vec<usize> = roots.iter().flat_map(|&r| self.block_start(r)..=r).collect();
        for &j in gone.iter().rev() {
            ops.push(Op::Insert { index: j, layer: Box::new(self.layers.remove(j)) });
        }
        self.pick_ids(Vec::new(), id);
        self.full_dirty = true;
        self.push_history("Convert to object", ops);
    }

    /// New contents for every layer that shows object `id`, as one history step.
    /// `only`: just for this layer.
    fn set_contents(&mut self, gpu: &mut Gpu, id: u64, only: Option<u64>, c: &Arc<Contents>, px: &[u8], label: &'static str) {
        let src = self.picture_tex(gpu, c, px);
        let mut ops = Vec::new();
        for i in 0..self.layers.len() {
            let l = &self.layers[i];
            let Some(Source::File(f)) = l.source.as_deref() else { continue };
            if f.embedded.as_ref().is_none_or(|o| o.id != id) || only.is_some_and(|o| o != l.id) {
                continue;
            }
            let (mut f, id) = (f.clone(), l.id);
            f.show(c);
            let t = self.draw_file(gpu, &f, &src);
            ops.extend(self.swap_source(gpu, id, Some(Box::new(Source::File(f))), Some(t)));
        }
        if !ops.is_empty() {
            ops.reverse();
            self.push_history(label, ops);
        }
    }
}

/// The document around the object being edited.
pub struct Outer {
    canvas: Canvas,
    path: Option<std::path::PathBuf>,
    saved_revision: u64,
    view: View,
    object: Arc<Contents>,
}

/// What one level of nested documents holds, for the recovery copy: written on a thread.
pub struct Level {
    doc: DocData,
    ext: Vec<u8>,
    flat: Option<DocData>,
    object: Option<Arc<Contents>>,
}

/// Puts the innermost document into the one around it, up to the outermost.
pub fn fold(levels: Vec<Level>) -> Result<(DocData, Vec<u8>), String> {
    let mut inner: Option<Arc<Contents>> = None;
    let mut last = None;
    for mut l in levels {
        if let Some(c) = inner.take() {
            for f in l.doc.layers.iter_mut().filter_map(|l| match &mut l.extra.source {
                Some(Source::File(f)) => Some(f),
                _ => None,
            }) {
                // Its pixels are still the old ones: the stamp stays, so they are drawn
                // anew once the file is open.
                if f.embedded.as_ref().is_some_and(|o| o.id == c.id) {
                    f.embedded = Some(c.clone());
                }
            }
        }
        if let (Some(o), Some(flat)) = (&l.object, &l.flat) {
            inner = Some(o.next([l.doc.w, l.doc.h], crate::io::encode_fude(&l.doc, &l.ext)?, crate::io::encode_fude(flat, &[])?));
        }
        last = Some((l.doc, l.ext));
    }
    last.ok_or_else(|| "nothing to save".into())
}

impl App {
    /// The open document as it looks now, as one layer.
    fn flat_now(&mut self) -> DocData {
        let px = self.canvas.read_composite_raw(&mut self.gpu);
        let c = &self.canvas;
        flat_doc("Picture", c.w, c.h, c.depth, px, c.profile.clone())
    }

    /// Does `f` with another document in place of the open one.
    fn inside<R>(&mut self, doc: DocData, f: impl FnOnce(&mut Self) -> R) -> R {
        let (c, _) = self.canvas_of(doc);
        let own = std::mem::replace(&mut self.canvas, c);
        let r = f(self);
        self.canvas = own;
        r
    }

    /// The picture of `c` as the open document needs it.
    fn picture_here(&self, c: &Contents) -> Result<Vec<u8>, String> {
        let p = c.picture()?;
        self.fits(p.w, p.h)?;
        Ok(p.fit(self.canvas.depth, &self.canvas.profile))
    }

    pub(crate) fn object_action(&mut self, c: Cmd) {
        let r = match c {
            Cmd::Make => self.make_object(),
            Cmd::Edit => self.edit_object(),
            Cmd::Done(keep) => self.object_done(keep),
            Cmd::Split => self.split_object(),
            Cmd::Export => self.export_object(),
            Cmd::Replace | Cmd::Place => {
                let Some(p) = rfd::FileDialog::new().add_filter("Pictures and documents", &KINDS).pick_file() else { return };
                if c == Cmd::Place { self.place_object(&p) } else { self.replace_object(&p) }
            }
        };
        if let Err(e) = r {
            self.say(e);
        }
    }

    fn make_object(&mut self) -> Result<(), String> {
        let roots = self.canvas.roots();
        let list: Vec<usize> = roots.iter().flat_map(|&r| self.canvas.block_start(r)..=r).collect();
        if list.iter().any(|&i| self.canvas.layers[i].track.is_some()) {
            return Err(crate::anim::ONE_FRAME.into());
        }
        let Some(&top) = roots.last() else { return Err("Pick the layers first".into()) };
        let name = self.canvas.layers[top].name.clone();
        let (alone, clipped) = (roots.len() == 1, roots.iter().all(|&r| self.canvas.layers[r].clip));
        let mut layers: Vec<LayerData> = list.iter().map(|&i| self.layer_data(i)).collect();
        for (l, &i) in layers.iter_mut().zip(&list) {
            l.parent = l.parent.and_then(|p| list.iter().position(|&k| k == p));
            if roots.contains(&i) {
                l.clip &= !clipped;
                if alone {
                    // These stay with the object.
                    (l.blend, l.opacity, l.visible) = (0, 1.0, true);
                }
            }
        }
        let active = layers.len() - 1;
        let doc = DocData { w: self.canvas.w, h: self.canvas.h, active, depth: self.canvas.depth, layers, profile: self.canvas.profile.clone(), note: None, extra: Default::default() };
        let (doc, flat, at) = self.inside(doc, |a| {
            // As big as what the layers show or hold.
            let px = a.canvas.read_composite_raw(&mut a.gpu);
            let mut r = a.canvas.depth.bounds(&px, a.canvas.w);
            drop(px);
            for i in 0..a.canvas.layers.len() {
                let b = a.canvas.paint_bounds(&a.gpu, i);
                r = if r.is_empty() { b } else if b.is_empty() { r } else { r.union(&b) };
            }
            let r = if r.is_empty() { a.canvas.full() } else { r };
            a.canvas.resize(&mut a.gpu, r.w(), r.h(), Some([-r.x0, -r.y0]), "Crop");
            (a.collect_doc(), a.flat_now(), r)
        });
        let bytes = crate::io::encode_fude(&doc, &[])?;
        let c = Contents::new(&format!("{}.fude", clean(&name)), [doc.w, doc.h], bytes, crate::io::encode_fude(&flat, &[])?);
        let mut f = FileLayer::of_object(&c, [self.canvas.w, self.canvas.h]);
        let (x0, y0, x1, y1) = (at.x0 as f32, at.y0 as f32, at.x1 as f32, at.y1 as f32);
        f.pts = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
        let px = flat.layers.into_iter().next().map(|l| l.rgba).unwrap_or_default();
        self.canvas.swap_for_object(&mut self.gpu, f, &px, &name);
        self.say(format!("{name} is an object now. Double click its picture in the layers panel to edit what is inside"));
        Ok(())
    }

    fn edit_object(&mut self) -> Result<(), String> {
        let Some(c) = self.canvas.active_object().cloned() else { return Err("Pick a layer with an object first".into()) };
        if self.outer.len() >= 8 {
            return Err("At most eight objects can be open inside each other".into());
        }
        let (doc, ext) = c.document().map_err(|e| format!("Could not open the object: {e}"))?;
        self.fits(doc.w, doc.h)?;
        let (inner, note) = self.canvas_of(doc);
        // The thumbnails and dialogs belong to the document around it.
        let view = self.view;
        let (path, saved_revision) = (self.path.take(), self.saved_revision);
        let canvas = self.swap_canvas(inner);
        self.outer.push(Outer { canvas, path, saved_revision, view, object: c.clone() });
        self.load_guides_chunk(&ext);
        self.fit_view();
        self.say(format!("Editing {}. Ctrl+S puts it back into the picture, Close returns there{note}", c.stem()));
        Ok(())
    }

    /// Puts the contents being edited back into the layers that show them.
    pub(crate) fn keep_object(&mut self) -> Result<(), String> {
        let doc = self.collect_doc();
        let flat = self.flat_now();
        let bytes = crate::io::encode_fude(&doc, &self.guides_chunk())?;
        let small = crate::io::encode_fude(&flat, &[])?;
        let Some(o) = self.outer.last_mut() else { return Ok(()) };
        let c = o.object.next([doc.w, doc.h], bytes, small);
        drop(doc);
        let px = one_layer(flat)?.fit(o.canvas.depth, &o.canvas.profile);
        o.canvas.set_contents(&mut self.gpu, c.id, None, &c, &px, "Edit object");
        o.object = c;
        self.saved_revision = self.canvas.revision;
        Ok(())
    }

    /// Back to the document around the object.
    pub(crate) fn leave_object(&mut self) {
        let Some(o) = self.outer.pop() else { return };
        drop(self.swap_canvas(o.canvas));
        (self.path, self.saved_revision, self.view) = (o.path, o.saved_revision, o.view);
        self.canvas.mark_all_dirty();
    }

    fn object_done(&mut self, keep: bool) -> Result<(), String> {
        if self.outer.is_empty() {
            return Err("No object is being edited".into());
        }
        if keep && self.is_dirty() {
            self.keep_object()?;
        }
        self.leave_object();
        Ok(())
    }

    fn split_object(&mut self) -> Result<(), String> {
        let Some(c) = self.canvas.active_object().cloned() else { return Err("Pick a layer with an object first".into()) };
        let px = self.picture_here(&c)?;
        let own = Contents::new(&c.name, c.size, c.bytes.clone(), c.flat.clone());
        let id = self.canvas.layers[self.canvas.active].id;
        self.canvas.set_contents(&mut self.gpu, c.id, Some(id), &own, &px, "Separate object");
        self.say("This layer has contents of its own now");
        Ok(())
    }

    fn export_object(&mut self) -> Result<(), String> {
        let Some(c) = self.canvas.active_object().cloned() else { return Err("Pick a layer with an object first".into()) };
        let ext = c.ext();
        if let Some(p) = rfd::FileDialog::new().add_filter("Object", &[&ext]).set_file_name(&c.name).save_file() {
            let p = crate::io::ensure_ext(p, &ext);
            self.export_job(p, move |p| crate::io::write_atomic_with(p, |f| f.write_all(&c.bytes)).map(|_| None));
        }
        Ok(())
    }

    /// The file at `p` as contents, with its picture for this document.
    fn read_object(&mut self, p: &Path) -> Result<(Arc<Contents>, Vec<u8>), String> {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let bytes = std::fs::read(p).map_err(|e| format!("Could not read the file: {e}"))?;
        let probe = Contents { id: 1, rev: 1, name: name.clone(), size: [1; 2], bytes, flat: Vec::new() };
        // Only a document of layers takes the whole program to look at.
        let flat = match probe.ext().as_str() {
            "fude" => {
                let (doc, _) = probe.document()?;
                self.fits(doc.w, doc.h)?;
                let flat = self.inside(doc, |a| a.flat_now());
                crate::io::encode_fude(&flat, &[])?
            }
            _ => Vec::new(),
        };
        let probe = Contents { flat, ..probe };
        let pic = probe.picture()?;
        self.fits(pic.w, pic.h)?;
        let c = Contents::new(&name, [pic.w, pic.h], probe.bytes, probe.flat);
        Ok((c, pic.fit(self.canvas.depth, &self.canvas.profile)))
    }

    pub(crate) fn place_object(&mut self, p: &Path) -> Result<(), String> {
        let (c, px) = self.read_object(p)?;
        let f = FileLayer::of_object(&c, [self.canvas.w, self.canvas.h]);
        self.canvas.add_file_layer(&mut self.gpu, f, &px);
        self.say(format!("{} placed. The file is kept inside this picture", c.name));
        Ok(())
    }

    pub(crate) fn replace_object(&mut self, p: &Path) -> Result<(), String> {
        let Some(old) = self.canvas.active_object().cloned() else { return Err("Pick a layer with an object first".into()) };
        let (c, px) = self.read_object(p)?;
        self.canvas.set_contents(&mut self.gpu, old.id, None, &c, &px, "Replace object");
        Ok(())
    }

    /// Everything that is open, from the innermost object outwards.
    pub(crate) fn levels(&mut self) -> Vec<Level> {
        let mut out = Vec::new();
        let n = self.outer.len();
        for k in (0..=n).rev() {
            // Level n is the open document, the others wait in `outer`.
            if k < n {
                std::mem::swap(&mut self.canvas, &mut self.outer[k].canvas);
            }
            let object = k.checked_sub(1).map(|k| self.outer[k].object.clone());
            let flat = object.is_some().then(|| self.flat_now());
            out.push(Level { doc: self.collect_doc(), ext: self.guides_chunk(), flat, object });
            if k < n {
                std::mem::swap(&mut self.canvas, &mut self.outer[k].canvas);
            }
        }
        out
    }

    /// Photoshop knows no .fude file: objects go into a PSD as PSD files.
    pub(crate) fn objects_for_psd(&mut self, doc: &mut DocData) -> Result<(), String> {
        for c in all(&doc.layers) {
            if c.ext() != "fude" {
                continue;
            }
            let bytes = self.inside(c.document()?.0, |a| {
                let merged = a.canvas.read_composite_raw(&mut a.gpu);
                let mut d = a.collect_doc();
                a.bake_for_export(&mut d, true);
                a.objects_for_psd(&mut d)?;
                crate::io::psd_bytes(&d, merged)
            })?;
            let new = Arc::new(Contents { id: c.id, rev: c.rev, name: format!("{}.psd", c.stem()), size: c.size, bytes, flat: Vec::new() });
            let list: Vec<_> = [new].into_iter().chain(all(&doc.layers).into_iter().filter(|o| o.id != c.id)).collect();
            settle(&mut doc.layers, &list);
        }
        Ok(())
    }

    /// What the open document is called.
    pub(crate) fn doc_name(&self) -> String {
        match self.outer.last() {
            Some(o) => o.object.stem(),
            None => self.path.as_deref().map(crate::io::file_stem).unwrap_or_else(|| "Untitled".into()),
        }
    }

    /// The Object entries of the Layer menu.
    pub(crate) fn object_menu(&mut self, ui: &mut egui::Ui) {
        self.item(ui, "Convert to object", "", Action::Object(Cmd::Make));
        if self.canvas.active_object().is_none() {
            return;
        }
        ui.menu_button("Object", |ui| {
            self.item(ui, "Edit contents", "", Action::Object(Cmd::Edit));
            self.item(ui, "Replace contents...", "", Action::Object(Cmd::Replace));
            self.item(ui, "Export contents...", "", Action::Object(Cmd::Export));
            self.item(ui, "Separate from its copies", "", Action::Object(Cmd::Split));
        });
    }

    /// The strip that says an object is open instead of the picture around it.
    pub(crate) fn object_bar(&mut self, ctx: &egui::Context) {
        let Some(o) = self.outer.last() else { return };
        let name = o.object.stem();
        let r = self.canvas_rect.get();
        let mut ask = None;
        egui::Area::new(egui::Id::unique("object bar")).order(egui::Order::Middle).pivot(egui::Align2::CENTER_TOP).fixed_pos(egui::pos2(r.center().x, r.top() + 8.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(format!("Object: {name}"));
                    if ui.button("Done").clicked() {
                        ask = Some(true);
                    }
                    if ui.button("Discard").clicked() {
                        ask = Some(false);
                    }
                });
            });
        });
        if let Some(keep) = ask {
            self.actions.push(Action::Object(Cmd::Done(keep)));
        }
    }
}

/// A layer's name as the name of a file.
fn clean(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|.".contains(c) { '_' } else { c }).take(80).collect();
    if s.trim().is_empty() { "Object".into() } else { s }
}

/// Where a whole picture sits, as corners.
#[cfg(test)]
fn corners(r: crate::canvas::IRect) -> Vec<[f32; 2]> {
    let (a, b, c, d) = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
    vec![[a, b], [c, b], [c, d], [a, d]]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::IRect;

    #[test]
    fn objects_survive_saving_and_are_shared() {
        let c = Contents::new("a b.png", [4, 2], vec![1, 2, 3], vec![4]);
        assert_ne!(c.id, Contents::new("", [1; 2], Vec::new(), Vec::new()).id);
        let l = LayerData { extra: crate::extras::Extras { source: Some(Source::File(FileLayer::of_object(&c, [10, 10]))), ..Default::default() }, ..Default::default() };
        let mut two = [l.clone(), l];
        assert_eq!(all(&two).len(), 1);
        let mut b = Vec::new();
        write(&all(&two), &mut b);
        let back = read(&b).unwrap();
        assert_eq!((back.len(), &back[0], &back[0].bytes, &back[0].flat), (1, &c, &c.bytes, &c.flat));
        (0..b.len()).for_each(|n| assert!(read(&b[..n]).is_none()));
        // What a layer's own block holds finds its object again.
        for l in &mut two {
            let s = l.extra.source.take().unwrap();
            l.extra.source = Source::decode(&s.encode());
        }
        assert!(settle(&mut two, &back) && two[0].extra.source.as_ref().unwrap().contents().unwrap().bytes == c.bytes);
        assert!(!settle(&mut two, &[]) && two[0].extra.source.is_none());
    }

    #[test]
    fn other_contents_keep_their_scale_and_middle() {
        let c = Contents::new("a.png", [10, 20], Vec::new(), Vec::new());
        let mut f = FileLayer::of_object(&c, [100, 100]);
        f.pts = corners(IRect::new(10, 10, 20, 30));
        f.show(&Contents::new("b.png", [14, 20], Vec::new(), Vec::new()));
        assert_eq!(f.pts, corners(IRect::new(8, 10, 22, 30)));
        f.pts = corners(IRect::new(0, 0, 28, 40));
        f.show(&Contents::new("b.png", [7, 20], Vec::new(), Vec::new()));
        assert_eq!(f.pts, corners(IRect::new(7, 0, 21, 40)));
    }
}
