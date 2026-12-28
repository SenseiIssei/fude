//! Documents: new, open, copy and paste, save, export, recovery copy and settings.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::canvas::{Canvas, StrokeStyle};
use crate::depth::Depth;
use crate::gpu::{self, Tex, ViewUniform};
use crate::io;
use crate::settings;
use super::{ADJUST_NO_PIXELS, Action, App, BarrelAction, Dialog, Drag, EXPORTS, FILL_NO_PIXELS, GROUP_NO_PIXELS, SaveResult};

impl App {
    /// Swaps in another document. Layer thumbnails belong to the old one, so free them.
    fn replace_canvas(&mut self, c: Canvas) {
        drop(self.swap_canvas(c));
    }

    /// The same, and returns the canvas that was open.
    pub(crate) fn swap_canvas(&mut self, c: Canvas) -> Canvas {
        self.stop_playing();
        for (_, t) in self.thumbs.drain() {
            self.renderer.free_texture(&t.id);
        }
        self.crop = None;
        let mut was = std::mem::replace(&mut self.canvas, c);
        (self.canvas.sampling, self.canvas.last_xform) = (was.sampling, was.last_xform.take());
        self.canvas.undo_budget = self.undo_mb as u64 * 1024 * 1024;
        self.hist.counts = None;
        // A clone source belongs to the picture it was set on.
        (self.clone_src, self.clone_off) = (None, None);
        self.vector.forget();
        self.text.forget();
        if self.style_old.take().is_some() | self.fill_old.take().is_some() {
            self.dialog = Dialog::None;
        }
        self.goal = None;
        self.palette = None;
        self.drag = Drag::None;
        self.drag_src = None;
        self.last_end = None;
        self.saved_revision = 0;
        was
    }

    pub fn new_document(&mut self, w: u32, h: u32, bg: Option<[f32; 3]>) {
        self.new_document_in(w, h, bg, crate::selftest::depth());
    }

    pub fn new_document_in(&mut self, w: u32, h: u32, bg: Option<[f32; 3]>, depth: Depth) {
        let max = self.gpu.max_tex.min(16384);
        let (w, h) = (w.clamp(16, max), h.clamp(16, max));
        // Free the old document's video memory before the new one is made.
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        self.replace_canvas(Canvas::new(&self.gpu, w, h, bg, depth));
        self.path = None;
        self.home = false;
        self.fit_view();
    }

    /// Back to the start screen, with only a tiny placeholder canvas in memory.
    pub fn go_home(&mut self) {
        if !self.outer.is_empty() {
            return self.leave_object();
        }
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        self.path = None;
        self.home = true;
        self.ui.home_cache.clear();
    }

    pub fn add_recent(&mut self, p: &std::path::Path) {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        let key = p.to_string_lossy().to_lowercase();
        self.recent_files.retain(|r| r.to_string_lossy().to_lowercase() != key);
        self.recent_files.insert(0, p);
        self.recent_files.truncate(12);
        self.ui.home_cache.clear();
        if self.persist {
            self.save_settings();
        }
    }

    pub fn forget_recent(&mut self, p: &std::path::Path) {
        self.recent_files.retain(|r| r != p);
        self.ui.home_cache.clear();
        if self.persist {
            let _ = std::fs::remove_file(settings::thumb_path(p));
            self.save_settings();
        }
    }

    /// Renders a small preview of the whole document and writes it as PNG on a worker.
    pub fn write_thumb(&mut self, dest: PathBuf) {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let k = (w / 320.0).max(h / 220.0).max(1.0);
        let (tw, th) = (((w / k).round() as u32).max(1), ((h / k).round() as u32).max(1));
        let tex = Tex::new(
            &self.gpu.device,
            "doc thumb",
            tw,
            th,
            gpu::THUMB_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let mut enc = self.gpu.encoder("doc thumb");
        self.canvas.render(&mut self.gpu, &mut enc);
        let u = ViewUniform {
            m: [k, 0.0, 0.0, k],
            t: [w * 0.5 - k * tw as f32 * 0.5, h * 0.5 - k * th as f32 * 0.5],
            doc_size: [w, h],
            paste: [0.16, 0.165, 0.18, 1.0],
            target_size: [tw as f32, th as f32],
            scale: k,
            checker: 6.0,
        };
        let off = self.gpu.arena.push(&u);
        let bind = self.gpu.view_bind(&self.canvas.final_tex().view);
        {
            let mut pass = gpu::load_pass(&mut enc, &tex.view, "doc thumb");
            pass.set_pipeline(&self.gpu.thumb_pipeline);
            pass.set_bind_group(0, &bind, &[off]);
            pass.draw(0..3, 0..1);
        }
        self.gpu.arena.flush(&self.gpu.queue);
        self.gpu.queue.submit(std::iter::once(enc.finish()));
        let mut px = self.gpu.read_rgba(&tex.texture, 0, 0, tw, th);
        drop(tex);
        let profile = self.canvas.profile.clone();
        let _ = std::thread::Builder::new().name("thumb".into()).spawn(move || {
            for p in px.chunks_exact_mut(4) {
                p[3] = 255;
            }
            let _ = crate::icc::convert_pixels(&mut px, Depth::U8, &profile, &None);
            if let Some(d) = dest.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let _ = image::save_buffer(&dest, &px, tw, th, image::ExtendedColorType::Rgba8);
        });
    }

    /// The depth a file's picture gets here, and a word when the graphics card is too old.
    fn depth_here(&self, d: Depth) -> (Depth, &'static str) {
        if self.gpu.offers(d) { (d, "") } else { (Depth::U8, ". This graphics card only does 8 bit, so it became 8 bit") }
    }

    /// Returns something to say about it, mostly nothing.
    pub(super) fn load_doc(&mut self, doc: io::DocData) -> &'static str {
        self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
        let (c, less) = self.canvas_of(doc);
        self.replace_canvas(c);
        self.home = false;
        self.fit_view();
        less
    }

    /// The document as a canvas, and something to say about it, mostly nothing.
    pub(crate) fn canvas_of(&self, mut doc: io::DocData) -> (Canvas, &'static str) {
        let (depth, less) = self.depth_here(doc.depth);
        if depth != doc.depth {
            doc.convert(depth);
        }
        let mut c = Canvas::new(&self.gpu, doc.w, doc.h, None, depth);
        c.remove_all_layers();
        c.profile = doc.profile.clone();
        for l in &doc.layers {
            let i = if l.group {
                let g = c.create_group(&self.gpu, &l.name);
                c.layers.push(g);
                let i = c.layers.len() - 1;
                if let Some(m) = &l.mask {
                    c.put_mask_raw(&self.gpu, i, m, l.mask_on);
                }
                i
            } else if let Some(a) = &l.adjust {
                let g = c.create_adjust(&self.gpu, &l.name, a.clone());
                c.layers.push(g);
                let i = c.layers.len() - 1;
                if let Some(m) = &l.mask {
                    c.put_mask_raw(&self.gpu, i, m, l.mask_on);
                }
                i
            } else {
                let i = if let Some(f) = &l.extra.fill {
                    let g = c.create_fill(&self.gpu, &l.name, f.clone());
                    c.layers.push(g);
                    c.layers.len() - 1
                } else {
                    c.push_layer_raw(&self.gpu, &l.name)
                };
                if l.extra.fill.is_none() && !l.rgba.is_empty() {
                    c.upload_layer(&self.gpu, i, &l.rgba);
                }
                if let Some(m) = &l.mask {
                    c.put_mask_raw(&self.gpu, i, m, l.mask_on);
                }
                i
            };
            let layer = &mut c.layers[i];
            layer.opacity = l.opacity;
            layer.blend = l.blend;
            layer.visible = l.visible;
            layer.lock_alpha = l.lock_alpha;
            layer.clip = l.clip;
            layer.open = l.open;
            layer.tags = l.extra.tags;
            layer.style = l.extra.style.clone().map(crate::stylegpu::Styled::new);
            layer.source = l.extra.source.clone().filter(|_| layer.pixels()).map(Box::new);
        }
        // Parents are stored as positions in the file; the canvas links by id.
        for (i, l) in doc.layers.iter().enumerate() {
            if let Some(p) = l.parent.filter(|&p| p < c.layers.len()) {
                c.layers[i].parent = c.layers[p].id;
            }
        }
        c.repair_tree();
        if c.layers.is_empty() {
            c.push_layer_raw(&self.gpu, "Layer 1");
        }
        c.active = doc.active.min(c.layers.len() - 1);
        c.set_comp_data(std::mem::take(&mut doc.extra.comps));
        if let Some(a) = doc.extra.anim {
            c.set_anim_data(&self.gpu, a);
        }
        if let Some(l) = doc.extra.lapse {
            c.set_lapse_data(l);
        }
        c.saved = doc.extra.saved;
        (c, less)
    }

    pub(crate) fn fits(&self, w: u32, h: u32) -> Result<(), String> {
        crate::guard::fits(w, h, self.gpu.max_tex)
    }

    pub fn open_path(&mut self, p: PathBuf) {
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if crate::animin::moving(&ext) {
            self.open_animation(p);
        } else if ext == "ora" || ext == "kra" {
            let read = if ext == "ora" { crate::ora::load_ora(&p) } else { crate::ora::load_kra(&p) };
            match read.and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((doc, notes)) => {
                    let n = doc.layers.len();
                    self.load_doc(doc);
                    self.path = None;
                    let what = if ext == "ora" { "Export writes OpenRaster again" } else { "Krita files are read only" };
                    let left = notes.text().map(|t| format!(". Left out: {t}")).unwrap_or_default();
                    self.say(format!("Opened {} ({n} layers). Save keeps it as a Fude file, {what}{left}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else if ext == "psd" || ext == "psb" {
            match io::load_psd(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((doc, notes)) => {
                    let n = doc.layers.len();
                    let left = [notes.text(), crate::extras::lost(&doc.layers)].into_iter().flatten().collect::<Vec<_>>().join(", ");
                    let left = if left.is_empty() { left } else { format!(". Left out: {left}") };
                    let note = crate::color::note(doc.note) + self.load_doc(doc);
                    // Saving goes to a .fude file next to it, never over the PSD.
                    self.path = None;
                    self.say(format!("Opened {} ({n} layers). Save keeps it as a Fude file, Export writes PSD again{left}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else if ext == "fude" {
            match io::load_fude_ext(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
                Ok((mut doc, ext)) => {
                    crate::files::find_files(&mut doc, &p);
                    let note = crate::color::note(doc.note) + self.load_doc(doc);
                    self.load_guides_chunk(&ext);
                    self.say(format!("Opened {}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p.clone());
                    self.path = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        } else {
            match io::import_image(&p).and_then(|d| self.fits(d.w, d.h).map(|_| d)) {
                Ok(pic) => {
                    let (depth, less) = self.depth_here(pic.depth);
                    // Not new_document: that has a smallest size, a picture can be tinier.
                    self.replace_canvas(Canvas::new(&self.gpu, 16, 16, None, Depth::U8));
                    self.replace_canvas(Canvas::new(&self.gpu, pic.w, pic.h, None, depth));
                    self.path = None;
                    self.home = false;
                    self.fit_view();
                    self.canvas.upload_layer(&self.gpu, 0, &pic.depth.converted(pic.rgba, depth));
                    self.canvas.profile = pic.color.profile;
                    self.canvas.layers[0].name = io::file_stem(&p);
                    self.saved_revision = 0;
                    let note = io::import_note(&p).map(|n| format!(": {n}")).unwrap_or_default() + &crate::color::note(pic.color.note) + less;
                    self.say(format!("Opened {}{note}", p.display()));
                    self.add_recent(&p);
                    self.thumb_due = Some(p);
                }
                Err(e) => self.say(format!("Could not open: {e}")),
            }
        }
    }

    /// Copies the selection (or everything painted) to the clipboard as a picture.
    pub(super) fn copy(&mut self, merged: bool, cut: bool) {
        let Some((r, mut px)) = self.canvas.copy_pixels(&mut self.gpu, merged) else {
            self.say("Nothing to copy here");
            return;
        };
        let d = self.canvas.depth;
        let fine = if d == Depth::U8 { Vec::new() } else { px.clone() };
        px = d.converted(px, Depth::U8);
        io::unpremultiply(&mut px);
        // Other programs take the clipboard for sRGB.
        let _ = crate::icc::convert_straight(&mut px, &self.canvas.profile, &None);
        self.copied = (d != Depth::U8).then(|| crate::depth::Copied::new(&px, d, self.canvas.profile.clone(), fine));
        let (w, h) = (r.w(), r.h());
        if self.persist {
            let img = arboard::ImageData { width: w as usize, height: h as usize, bytes: std::borrow::Cow::Owned(px) };
            if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_image(img)) {
                self.say(format!("Could not copy: {e}"));
                return;
            }
        } else {
            self.test_clipboard = Some((w, h, px));
        }
        self.last_copy = Some(r);
        if cut {
            let style = StrokeStyle::plain([0.0; 3], 1.0, true);
            self.canvas.apply_full(&mut self.gpu, style, "Cut");
            self.say(format!("Cut {w} x {h} px"));
        } else {
            self.say(format!("Copied {w} x {h} px{}", if merged { " of the whole picture" } else { "" }));
        }
    }

    /// Pastes a picture from the clipboard as a new layer: where it was copied from when
    /// the size matches, otherwise centred in the view.
    pub(super) fn paste(&mut self) {
        let img = if self.persist {
            arboard::Clipboard::new()
                .and_then(|mut c| c.get_image())
                .ok()
                .map(|i| (i.width as u32, i.height as u32, i.bytes.into_owned()))
        } else {
            self.test_clipboard.clone()
        };
        let Some((w, h, mut px)) = img.filter(|(w, h, px)| *w > 0 && *h > 0 && px.len() == (*w * *h * 4) as usize) else {
            self.say("The clipboard holds no picture");
            return;
        };
        let d = self.canvas.depth;
        match self.copied.as_ref().and_then(|c| c.take(&px, d, &self.canvas.profile)) {
            Some(fine) => px = fine,
            None if d == Depth::U8 => {
                let _ = crate::icc::convert_straight(&mut px, &None, &self.canvas.profile);
                io::premultiply(&mut px);
            }
            None => {
                px = Depth::U8.converted(px, d);
                d.premultiply(&mut px);
                let _ = crate::icc::convert_pixels(&mut px, d, &None, &self.canvas.profile);
            }
        }
        let fits = |r: &crate::canvas::IRect| r.w() == w && r.h() == h && r.x1 <= self.canvas.w as i32 && r.y1 <= self.canvas.h as i32;
        let at = match self.last_copy.filter(fits) {
            Some(r) => [r.x0, r.y0],
            None => {
                let d = self.view.screen_to_doc(self.area_center(), self.doc_size());
                [(d[0] - w as f32 * 0.5).round() as i32, (d[1] - h as f32 * 0.5).round() as i32]
            }
        };
        let name = self.canvas.unique_name("Pasted");
        self.canvas.paste_layer(&self.gpu, &name, w, h, &px, at);
        self.say(format!("Pasted {w} x {h} px as a new layer. Ctrl+T transforms it"));
    }

    pub(crate) fn place_image(&mut self, p: PathBuf) {
        match io::import_image(&p) {
            Ok(pic) => {
                let (w, h, note) = (pic.w, pic.h, pic.color.note);
                let px = pic.fit(self.canvas.depth, &self.canvas.profile);
                self.canvas.add_layer_with_pixels(&self.gpu, &io::file_stem(&p), w, h, &px);
                if w > self.canvas.w || h > self.canvas.h {
                    self.say("The image is larger than the canvas and was cropped");
                } else if let Some(n) = note {
                    self.say(format!("Placed: {n}"));
                }
            }
            Err(e) => self.say(format!("Could not place image: {e}")),
        }
    }

    pub(crate) fn no_pixels_msg(&self) -> &'static str {
        if self.canvas.active_fill().is_some() {
            FILL_NO_PIXELS
        } else if self.canvas.active_adjust().is_some() {
            ADJUST_NO_PIXELS
        } else {
            GROUP_NO_PIXELS
        }
    }

    /// Layer `i` as files hold it.
    pub(crate) fn layer_data(&self, i: usize) -> io::LayerData {
        let l = &self.canvas.layers[i];
        io::LayerData {
            name: l.name.clone(),
            opacity: l.opacity,
            blend: l.blend,
            visible: l.visible,
            lock_alpha: l.lock_alpha,
            clip: l.clip,
            group: l.group,
            open: l.open,
            parent: self.canvas.index_of(l.parent).filter(|_| l.parent != 0),
            rgba: if l.pixels() { self.canvas.read_raw(&self.gpu, i) } else { Vec::new() },
            mask: self.canvas.read_mask(&self.gpu, i),
            mask_on: l.mask_on,
            adjust: l.adjust.as_deref().cloned(),
            extra: crate::extras::Extras { style: l.style.as_ref().map(|s| s.set.clone()), fill: l.fill.as_deref().cloned(), source: l.source.as_deref().cloned(), tags: l.tags, ..Default::default() },
        }
    }

    pub fn collect_doc(&mut self) -> io::DocData {
        let layers = (0..self.canvas.layers.len()).map(|i| self.layer_data(i)).collect();
        self.canvas.lapse_flush(&self.gpu, true);
        let extra = io::Extra { anim: self.canvas.anim_data(), comps: self.canvas.comp_data(), lapse: self.canvas.lapse_data(), saved: self.canvas.saved.clone(), ..Default::default() };
        io::DocData { w: self.canvas.w, h: self.canvas.h, active: self.canvas.active, depth: self.canvas.depth, layers, profile: self.canvas.profile.clone(), note: None, extra }
    }

    pub fn save_to(&mut self, path: PathBuf, recovery: bool) {
        if self.saving {
            if !recovery {
                self.say("Still saving, try again in a moment");
            }
            return;
        }
        self.saving = true;
        if !recovery {
            self.add_recent(&path);
            self.thumb_due = Some(path.clone());
        }
        // The recovery copy is the whole picture, whatever object of it is open.
        let levels = self.levels();
        let tx = self.save_tx.clone();
        let window = self.window.clone();
        let revision = self.canvas.revision;
        if !recovery {
            self.say("Saving...");
        }
        let _ = std::thread::Builder::new().name("save".into()).spawn(move || {
            if let Some(d) = path.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            let r = crate::object::fold(levels).and_then(|(doc, ext)| io::save_fude_ext(&path, &doc, &ext));
            let res = match r {
                Ok(()) => SaveResult { message: format!("Saved {}", path.display()), ok: true, path: Some(path), revision, recovery, export: false },
                Err(e) => SaveResult { message: format!("Save failed: {e}"), ok: false, path: None, revision, recovery, export: false },
            };
            let _ = tx.send(res);
            window.request_redraw();
        });
    }

    pub(crate) fn export(&mut self, path: PathBuf, ext: &str) {
        let (w, h) = (self.canvas.w, self.canvas.h);
        let depth = if ext == "psd" || ext == "png" { self.canvas.depth } else { Depth::U8 };
        let merged = if depth == Depth::U8 { self.canvas.read_composite(&mut self.gpu) } else { self.canvas.read_composite_raw(&mut self.gpu) };
        let mut doc = if ext == "psd" || ext == "ora" { Some(self.collect_doc()) } else { None };
        if let Some(d) = doc.as_mut() {
            self.bake_for_export(d, ext == "psd");
            if let Err(e) = if ext == "psd" { self.objects_for_psd(d) } else { Ok(()) } {
                self.say(format!("Export failed: {e}"));
                return;
            }
        }
        let ext = ext.to_string();
        let profile = self.canvas.profile.clone();
        // Objects are the one source a PSD can hold.
        let linked = doc.is_some() && self.canvas.layers.iter().any(|l| l.source.as_ref().is_some_and(|s| ext != "psd" || s.contents().is_none()));
        let left = move |t: Option<String>| {
            let what = "files and shapes of layers (kept as pixels)";
            if linked { Some(t.map_or(what.to_string(), |t| format!("{t}, {what}"))) } else { t }
        };
        self.export_job(path, move |path| match (ext.as_str(), doc) {
            ("psd", Some(doc)) => {
                let filters = doc.layers.iter().any(|l| l.adjust.as_ref().is_some_and(|a| a.fx().is_some()));
                let filters = filters.then_some("filter layers (PSD has none; the merged picture keeps their look)");
                let lost = [io::psd_swaps(&doc), filters.map(String::from)].into_iter().flatten().reduce(|a, b| format!("{a}, {b}"));
                io::export_psd(path, &doc, merged).map(|_| left(lost))
            }
            ("ora", Some(doc)) => crate::ora::export_ora(path, &doc, merged).map(|n| left(n.text())),
            ("jpg", _) => io::export_jpeg(path, merged, w, h, &profile).map(|_| None),
            ("tif", _) => crate::tiff::export(path, &merged, w, h, &profile).map(|_| None),
            ("webp", _) => crate::webp::export(path, merged, w, h, &profile).map(|_| None),
            ("png", _) if depth != Depth::U8 => io::export_png16(path, merged, depth, w, h, &profile).map(|_| None),
            ("png", _) => io::export_png(path, merged, w, h, &profile).map(|_| None),
            (ext, _) => Err(format!("there is no export for .{ext}")),
        });
    }

    /// Writes a file on a thread. The job returns what it had to leave out.
    pub(crate) fn export_job(&mut self, path: PathBuf, job: impl FnOnce(&Path) -> Result<Option<String>, String> + Send + 'static) {
        let tx = self.save_tx.clone();
        let window = self.window.clone();
        let revision = self.canvas.revision;
        self.say("Exporting...");
        let _ = std::thread::Builder::new().name("export".into()).spawn(move || {
            let message = match job(&path) {
                Ok(left) => format!("Exported {}{}", path.display(), left.map(|t| format!(". Left out: {t}")).unwrap_or_default()),
                Err(e) => format!("Export failed: {e}"),
            };
            let _ = tx.send(SaveResult { message, ok: false, path: None, revision, recovery: true, export: true });
            window.request_redraw();
        });
    }

    pub(crate) fn poll_saves(&mut self) {
        self.tend_files();
        self.tend_vector();
        self.tend_text();
        self.tend_rays();
        while let Ok(r) = self.save_rx.try_recv() {
            // An export that ends says nothing about a save still being written.
            if !r.export {
                self.saving = false;
            }
            // Another document may be open by now.
            if r.ok && !r.recovery && r.path == self.path {
                self.saved_revision = r.revision;
                let _ = std::fs::remove_file(settings::recovery_path());
            }
            if !r.recovery || !r.ok {
                self.say(r.message);
            } else if r.message.starts_with("Export") {
                self.say(r.message);
            }
        }
    }

    /// Shrinks idle layers to their paint, one per wake-up, once nothing has happened for
    /// a moment. Returns when to look again, None when there is nothing left to shrink.
    pub fn compact_due(&mut self) -> Option<Instant> {
        // While an animation plays every frame looks different: nothing is idle.
        if self.home || self.playing() || !(self.canvas.shrink_pending() || self.canvas.style_idle_due()) {
            return None;
        }
        let at = self.last_busy + Duration::from_millis(1500);
        let now = Instant::now();
        if now < at {
            return Some(at);
        }
        if !matches!(self.drag, Drag::None) || !matches!(self.dialog, Dialog::None) || self.saving {
            return Some(now + Duration::from_millis(500));
        }
        if !self.canvas.style_idle(&mut self.gpu) {
            self.canvas.compact_idle(&self.gpu);
        }
        (self.canvas.shrink_pending() || self.canvas.style_idle_due()).then(|| now + Duration::from_millis(30))
    }

    /// Writes a recovery copy every few minutes while there are unsaved changes.
    pub fn autosave_due(&mut self) -> Option<Instant> {
        if !self.is_dirty() || self.saved_revision == u64::MAX && self.canvas.revision == 0 {
            return None;
        }
        let every = Duration::from_secs_f32(self.autosave_min * 60.0);
        let due = self.last_autosave + every;
        if Instant::now() >= due && matches!(self.drag, Drag::None) && !self.saving {
            self.last_autosave = Instant::now();
            self.save_to(settings::recovery_path(), true);
            return Some(self.last_autosave + every);
        }
        Some(due)
    }

    pub fn save_settings(&mut self) {
        let [size, eraser] = self.pixel_sizes();
        let s = &mut self.settings;
        s.set("brush", self.brush_idx);
        s.set("eraser", self.eraser_idx);
        s.set("brush_size", size);
        s.set("eraser_size", eraser);
        s.set_floats("color", &self.color);
        s.set_floats("curve", &[self.curve.p1[0], self.curve.p1[1], self.curve.p2[0], self.curve.p2[1]]);
        s.set(
            "barrel",
            match self.barrel {
                BarrelAction::Pan => 0,
                BarrelAction::Picker => 1,
                BarrelAction::Eraser => 2,
                BarrelAction::Rotate => 3,
                BarrelAction::Palette => 4,
            },
        );
        s.set("lefty", self.lefty as u8);
        let files: Vec<String> = self.recent_files.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        s.set("recent_files", files.join("|"));
        let flat: Vec<f32> = self.recent.iter().flatten().copied().collect();
        s.set_floats("recent", &flat);
        self.colour.store(s);
        s.set("pixel_grid", (self.pixel.grid && !self.pixel.on) as u8);
        s.set("pixel_square", self.pixel.square as u8);
        s.set("quick_shape", self.quick_on as u8);
        s.set("touch", self.touch_on as u8);
        s.set("grid_size", self.grid_size);
        s.set("grid_sub", self.grid_sub);
        s.set("snap", self.snap as u8);
        s.set("string_len", self.string_len);
        s.set("average", self.average);
        self.tone.store(s);
        self.fx.store(s);
        s.set("rulers", self.show_rulers as u8);
        s.set("navigator", self.show_navigator as u8);
        self.ui.dock.store(s);
        self.ui.layers.store(s);
        s.set("autosave_min", self.autosave_min);
        s.set("monitor_colors", self.display.on as u8);
        s.set("undo_mb", self.undo_mb);
        s.set("ui_size", self.ui_scale);
        s.remove("ui_scale");
        s.set("wintab", self.wintab as u8);
        self.text.save(s);
        match self.palette_sel {
            Some(i) => s.set("palette", i),
            None => s.remove("palette"),
        }
        s.save();
    }

    pub fn on_quit(&mut self) {
        if !self.persist {
            return;
        }
        self.save_settings();
        if !self.is_dirty() {
            let _ = std::fs::remove_file(settings::recovery_path());
        }
    }

    pub fn update_title(&mut self) {
        let name = self.doc_name();
        let t = format!("{}{} - Fude", name, if self.is_dirty() { " *" } else { "" });
        if t != self.title {
            self.window.set_title(&t);
            self.title = t;
        }
    }

    /// Asks which file to open.
    pub(super) fn ask_open(&mut self) {
        let file = rfd::FileDialog::new()
            .add_filter("Images", &["fude", "psd", "psb", "ora", "kra", "png", "jpg", "jpeg", "tif", "tiff", "webp", "gif", "apng", "mp4", "mov", "m4v"])
            .add_filter("Fude", &["fude"])
            .add_filter("Photoshop", &["psd", "psb"])
            .add_filter("OpenRaster", &["ora"])
            .add_filter("Krita", &["kra"])
            .pick_file();
        if let Some(p) = file {
            self.open_path(p);
        }
    }

    /// Asks where to save, then saves there.
    pub(super) fn ask_save(&mut self) {
        let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
        if let Some(p) = rfd::FileDialog::new().add_filter("Fude", &["fude"]).set_file_name(format!("{name}.fude")).save_file() {
            let p = io::ensure_ext(p, "fude");
            self.path = Some(p.clone());
            self.save_to(p, false);
        }
    }

    /// Asks where to export to; the action says which format.
    pub(super) fn ask_export(&mut self, a: Action) {
        let Some((_, _, label, ext)) = EXPORTS.into_iter().find(|e| e.0 == a) else { return };
        let name = self.path.as_deref().map(io::file_stem).unwrap_or_else(|| "Untitled".into());
        if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
            self.export(io::ensure_ext(p, ext), ext);
        }
    }

    /// Turns or mirrors the whole picture.
    pub(super) fn reorient_image(&mut self, how: u8) {
        let label = match how {
            1 => "Rotate 90° right",
            2 => "Rotate 180°",
            3 => "Rotate 90° left",
            4 => "Flip image horizontally",
            _ => "Flip image vertically",
        };
        self.canvas.reorient(&mut self.gpu, how, label);
        if how == 1 || how == 3 {
            self.fit_view();
        }
        self.say(label);
    }

    /// Opens the recovery copy as an unsaved document.
    pub(super) fn restore_recovery(&mut self) {
        let p = settings::recovery_path();
        match io::load_fude_ext(&p).and_then(|d| self.fits(d.0.w, d.0.h).map(|_| d)) {
            Ok((mut doc, ext)) => {
                crate::files::find_files(&mut doc, &p);
                self.load_doc(doc);
                self.load_guides_chunk(&ext);
                self.path = None;
                self.saved_revision = u64::MAX;
                self.say("Recovered your unsaved work. Save it to keep it.");
            }
            Err(e) => self.say(format!("Recovery failed: {e}")),
        }
        self.dialog = Dialog::None;
    }
}
