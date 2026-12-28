//! Animation export: PNG sequence, GIF, APNG and MP4. The window reads one frame per redraw and
//! hands it to a thread that scales, encodes and writes; at most one frame waits in
//! between, so a long animation needs no more memory than a short one.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use egui::Ui;

use crate::app::{Action, App, Dialog, SaveResult};
use crate::gif::{Gif, bounds};
use crate::gpu::{self, Gpu};
use crate::icc::{self, DocProfile, Intent, Transform};
use crate::io::{encode_png, encode_png_in, file_stem, unpremultiply, write_atomic_with};
use crate::lapse::{Replay, Tools};
use crate::sheet::{Layout, Sheet};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Kind {
    Png,
    #[default]
    Gif,
    Apng,
    Mp4,
    /// All drawings in one PNG with a JSON file (sheet.rs).
    Sheet,
}

impl Kind {
    pub const ALL: [(Kind, &'static str, &'static str); 5] = [
        (Kind::Mp4, "MP4 video", "H.264, plays on phones, on television and on every site for films. No transparency"),
        (Kind::Gif, "GIF", "Plays everywhere. At most 255 colours a frame, no soft transparency"),
        (Kind::Apng, "Animated PNG", "Every colour and soft transparency. Plays in browsers"),
        (Kind::Png, "PNG sequence", "One file per frame in a folder, for video programs"),
        (Kind::Sheet, "Sprite sheet", "Every drawing in one PNG, with a JSON file for games"),
    ];
}

/// What the export window asks for.
#[derive(Clone, PartialEq, Debug)]
pub struct Choice {
    pub kind: Kind,
    /// Size in percent.
    pub pct: u32,
    /// Length of a time lapse, None for the animation.
    pub secs: Option<u32>,
    /// Film pictures a second; 0 takes the animation's own.
    pub fps: u32,
    /// 1 to 100, of a film.
    pub quality: u32,
    /// What a film shows where the picture is see-through.
    pub back: [u8; 3],
    pub sheet: Layout,
}

impl Choice {
    pub fn new(kind: Kind, pct: u32, secs: Option<u32>) -> Self {
        Self { kind, pct, secs, fps: if secs.is_some() { 30 } else { 0 }, quality: 80, back: [255; 3], sheet: Layout::default() }
    }

    /// Size of the result for a canvas of this size, and whether that is smaller than asked.
    fn size(&self, w: u32, h: u32) -> (u32, u32, bool) {
        let (w, h) = scaled(w, h, self.pct);
        if self.kind == Kind::Mp4 { crate::film::film_size(w, h) } else { (w, h, false) }
    }
}

/// How the file gets written.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Spec {
    pub kind: Kind,
    /// Size of the result.
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub looped: bool,
    /// What the file's colours mean. PNG files say so; GIF and MP4 are always sRGB.
    pub profile: DocProfile,
    /// Of a film only.
    pub quality: u32,
    pub back: [u8; 3],
    pub sound: Option<crate::sound::Clip>,
    pub sheet: Layout,
}

enum Msg {
    /// Premultiplied pixels of the whole picture, its size, what its colours mean, and how
    /// many frames it stays.
    Frame(Vec<u8>, [u32; 2], DocProfile, u32),
    /// The same seen through the camera: where it is, and what it turns round.
    Seen(Vec<u8>, [u32; 2], DocProfile, u32, crate::motion::Pose, [f32; 2]),
    End,
}

pub struct Export {
    tx: SyncSender<Msg>,
    /// A frame the thread had no room for yet.
    held: Option<Msg>,
    source: Source,
    next: usize,
    len: usize,
}

enum Source {
    Timeline {
        /// Frames to read, each with how long it stays.
        list: Vec<(u32, u32)>,
        /// The frame shown before.
        back: u32,
    },
    /// The recording, and how long its last picture stays.
    Lapse(Box<Replay>, u32),
}

/// Animated PNG: ordinary PNG data with frame headers around it.
struct Apng<'a> {
    out: &'a mut BufWriter<File>,
    spec: &'a Spec,
    seq: u32,
    frames: u32,
    base: Vec<u8>,
    last: Option<(Vec<u8>, u32)>,
}

pub(crate) fn chunk(out: &mut impl Write, tag: &[u8; 4], parts: &[&[u8]]) -> io::Result<()> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(tag);
    out.write_all(&(parts.iter().map(|p| p.len()).sum::<usize>() as u32).to_be_bytes())?;
    out.write_all(tag)?;
    for p in parts {
        crc.update(p);
        out.write_all(p)?;
    }
    out.write_all(&crc.finalize().to_be_bytes())
}

/// Tag and content of each chunk of a PNG file.
fn chunks(png: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut rest = png.get(8..).unwrap_or_default();
    std::iter::from_fn(move || {
        let (head, tail) = rest.split_at_checked(8)?;
        let n = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let data = tail.get(..n)?;
        rest = tail.get(n + 4..)?;
        Some((&head[4..], data))
    })
}

/// Where the frame count stands: after the signature and IHDR.
const ACTL: u64 = 8 + 25;

impl Apng<'_> {
    fn actl(&mut self) -> io::Result<()> {
        chunk(self.out, b"acTL", &[&self.frames.to_be_bytes(), &(!self.spec.looped as u32).to_be_bytes()])
    }

    fn push(&mut self, px: Vec<u8>, ticks: u32) -> io::Result<()> {
        if let Some((old, n)) = &mut self.last {
            if *old == px && *n + ticks <= 65535 {
                *n += ticks;
                return Ok(());
            }
        }
        if let Some((old, n)) = self.last.replace((px, ticks)) {
            self.write(old, n)?;
        }
        Ok(())
    }

    fn write(&mut self, px: Vec<u8>, ticks: u32) -> io::Result<()> {
        let (w, h) = (self.spec.w, self.spec.h);
        let first = self.frames == 0;
        // Later frames store only the box that changed.
        let [x0, y0, x1, y1] = if first { [0, 0, w, h] } else { bounds(w, h, |i| px[i * 4..i * 4 + 4] != self.base[i * 4..i * 4 + 4]).unwrap_or([0, 0, 1, 1]) };
        let (fw, fh) = (x1 - x0, y1 - y0);
        let png = if first {
            encode_png_in(&px, w, h, &self.spec.profile)
        } else {
            let mut part = Vec::with_capacity((fw * fh * 4) as usize);
            for y in y0..y1 {
                let s = ((y * w + x0) * 4) as usize;
                part.extend_from_slice(&px[s..s + fw as usize * 4]);
            }
            encode_png(&part, fw, fh)
        }
        .map_err(io::Error::other)?;
        if first {
            self.out.write_all(&png[..8])?;
            let head = chunks(&png).find(|c| c.0 == b"IHDR").ok_or_else(|| io::Error::other("no PNG header"))?;
            chunk(self.out, b"IHDR", &[head.1])?;
            self.actl()?;
            for c in chunks(&png).filter(|c| c.0 == b"iCCP") {
                chunk(self.out, b"iCCP", &[c.1])?;
            }
        }
        let mut f = Vec::with_capacity(26);
        for v in [self.seq, fw, fh, x0, y0] {
            f.extend_from_slice(&v.to_be_bytes());
        }
        f.extend_from_slice(&(ticks as u16).to_be_bytes());
        f.extend_from_slice(&(self.spec.fps as u16).to_be_bytes());
        // Stays, and replaces what is there, transparency included.
        f.extend_from_slice(&[0, 0]);
        chunk(self.out, b"fcTL", &[&f])?;
        self.seq += 1;
        for (_, data) in chunks(&png).filter(|c| c.0 == b"IDAT") {
            if first {
                chunk(self.out, b"IDAT", &[data])?;
            } else {
                chunk(self.out, b"fdAT", &[&self.seq.to_be_bytes(), data])?;
                self.seq += 1;
            }
        }
        self.frames += 1;
        self.base = px;
        Ok(())
    }

    fn finish(mut self) -> io::Result<()> {
        if let Some((px, n)) = self.last.take() {
            self.write(px, n)?;
        }
        chunk(self.out, b"IEND", &[])?;
        self.out.seek(SeekFrom::Start(ACTL))?;
        self.actl()?;
        self.out.seek(SeekFrom::End(0))?;
        Ok(())
    }
}

/// Scales a picture into another size. Another shape (the canvas was cropped along the way)
/// is centred with see-through borders.
fn fit(px: Vec<u8>, from: [u32; 2], to: [u32; 2]) -> Option<Vec<u8>> {
    let img = image::RgbaImage::from_raw(from[0], from[1], px)?;
    // Films have even sides: leaving out the last line keeps all others sharp.
    if (0..2).all(|i| to[i] <= from[i] && from[i] - to[i] <= 1) {
        return Some(image::imageops::crop_imm(&img, 0, 0, to[0], to[1]).to_image().into_raw());
    }
    // Whole times as large: every pixel becomes a square, for pixel art.
    let times = to[0] / from[0].max(1);
    if times > 1 && [0, 1].iter().all(|&i| to[i] == from[i] * times) {
        return Some(image::imageops::resize(&img, to[0], to[1], image::imageops::FilterType::Nearest).into_raw());
    }
    let k = (to[0] as f64 / from[0] as f64).min(to[1] as f64 / from[1] as f64);
    let size = [0, 1].map(|i| {
        let v = (from[i] as f64 * k).round() as u32;
        // Rounding alone gives no border.
        if v.abs_diff(to[i]) <= 1 { to[i] } else { v.clamp(1, to[i]) }
    });
    let small = image::imageops::resize(&img, size[0], size[1], image::imageops::FilterType::Triangle);
    if size == to {
        return Some(small.into_raw());
    }
    let mut out = image::RgbaImage::new(to[0], to[1]);
    image::imageops::replace(&mut out, &small, ((to[0] - size[0]) / 2) as i64, ((to[1] - size[1]) / 2) as i64);
    Some(out.into_raw())
}

/// Takes frames until the end; an error when the other side gave up.
fn each(rx: &Receiver<Msg>, spec: &Spec, wake: &dyn Fn(), mut f: impl FnMut(Vec<u8>, u32) -> io::Result<()>) -> io::Result<()> {
    // Pictures come in the document's colours, in a time lapse also in those it had before.
    let mut turn: Option<(DocProfile, Transform)> = None;
    loop {
        let msg = match rx.recv() {
            Ok(Msg::Seen(px, from, profile, n, pose, pivot)) => {
                Ok(Msg::Frame(crate::motion::film(&px, from, &pose, pivot, spec.w, spec.h), [spec.w, spec.h], profile, n))
            }
            m => m,
        };
        match msg {
            Ok(Msg::Seen(..)) => {}
            Ok(Msg::Frame(mut px, from, profile, n)) => {
                wake();
                if from != [spec.w, spec.h] {
                    px = fit(px, from, [spec.w, spec.h]).ok_or_else(|| io::Error::other("frame has the wrong size"))?;
                }
                if profile != spec.profile {
                    if turn.as_ref().is_none_or(|t| t.0 != profile) {
                        let t = Transform::new(&icc::or_srgb(&profile), &icc::or_srgb(&spec.profile), Intent::Relative, true).map_err(io::Error::other)?;
                        turn = Some((profile, t));
                    }
                    if let Some((_, t)) = &turn {
                        t.premul8(&mut px);
                    }
                }
                unpremultiply(&mut px);
                f(px, n)?;
            }
            Ok(Msg::End) => return Ok(()),
            Err(_) => return Err(io::Error::other("cancelled")),
        }
    }
}

/// Writes a sequence into a new folder named after `path`; returns the folder.
fn sequence(path: &Path, rx: &Receiver<Msg>, spec: &Spec, wake: &dyn Fn()) -> Result<PathBuf, String> {
    let name = file_stem(path);
    // Never into a folder that is there already: its files are not ours.
    let dir = (1..)
        .map(|n| path.with_file_name(if n == 1 { name.clone() } else { format!("{name} {n}") }))
        .find(|d| !d.exists())
        .ok_or("no free folder name")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut n = 0u32;
    let file = |k: u32| dir.join(format!("{name}_{k:04}.png"));
    let r = each(rx, spec, wake, |px, ticks| {
        let png = encode_png_in(&px, spec.w, spec.h, &spec.profile).map_err(io::Error::other)?;
        for _ in 0..ticks {
            n += 1;
            std::fs::write(file(n), &png)?;
        }
        Ok(())
    });
    match r {
        Ok(()) => Ok(dir),
        Err(e) => {
            for k in 1..=n + 1 {
                let _ = std::fs::remove_file(file(k));
            }
            let _ = std::fs::remove_dir(&dir);
            Err(e.to_string())
        }
    }
}

/// The writing side. Returns what was written.
fn write(path: &Path, rx: &Receiver<Msg>, spec: &Spec, wake: &dyn Fn()) -> Result<PathBuf, String> {
    match spec.kind {
        Kind::Png => return sequence(path, rx, spec, wake),
        Kind::Gif => write_atomic_with(path, |out| {
            let mut g = Gif::new(out, spec.w, spec.h, spec.fps, spec.looped)?;
            each(rx, spec, wake, |px, n| g.push(px, n))?;
            g.finish().map(|_| ())
        })?,
        Kind::Apng => write_atomic_with(path, |out| {
            let mut a = Apng { out, spec, seq: 0, frames: 0, base: Vec::new(), last: None };
            each(rx, spec, wake, |px, n| a.push(px, n))?;
            a.finish()
        })?,
        Kind::Sheet => {
            let mut s = Sheet::new([spec.w, spec.h], spec.fps, spec.sheet);
            each(rx, spec, wake, |px, n| {
                s.push(px, n);
                Ok(())
            })
            .map_err(|e| e.to_string())?;
            let mut json = String::new();
            write_atomic_with(path, |out| {
                json = s.write(out, &file_stem(path), &spec.profile)?;
                Ok(())
            })?;
            crate::sheet::write_json(path, &json).map_err(|e| e.to_string())?;
        }
        Kind::Mp4 => {
            let film = crate::mf::FilmSpec { w: spec.w, h: spec.h, fps: spec.fps, quality: spec.quality, sound: spec.sound.is_some() };
            let look = crate::film::Look { spec: film, back: spec.back, sound: spec.sound.as_ref() };
            crate::film::write(path, &look, |put| each(rx, spec, wake, |px, n| put(&px, n).map_err(io::Error::other)).map_err(|e| e.to_string()))?
        }
    }
    Ok(path.to_path_buf())
}

/// Size in percent as pixels.
pub fn scaled(w: u32, h: u32, pct: u32) -> (u32, u32) {
    let f = |v: u32| ((v as u64 * pct as u64 + 50) / 100).max(1) as u32;
    (f(w), f(h))
}

/// Turns how long pictures stay from frames at `from` a second into frames at `to`. The
/// whole keeps its length; pictures too short to be seen drop out.
fn retime(list: &mut Vec<(u32, u32)>, from: u32, to: u32) {
    let at = |t: u64| (t * to as u64 + from as u64 / 2) / from.max(1) as u64;
    let mut t = 0u64;
    for (_, n) in list.iter_mut() {
        let end = t + *n as u64;
        *n = (at(end) - at(t)) as u32;
        t = end;
    }
    // Even the shortest film shows its first picture.
    if let Some(f) = list.first_mut().filter(|_| at(t) == 0) {
        f.1 = 1;
    }
    list.retain(|f| f.1 > 0);
}

impl App {
    pub(crate) fn exporting(&self) -> bool {
        self.frame_export.is_some()
    }

    /// Asks where to, then starts.
    pub(crate) fn export_frames(&mut self, c: Choice) {
        let mut name = self.path.as_deref().map(file_stem).unwrap_or_else(|| "Untitled".into());
        if c.secs.is_some() {
            name.push_str(" time lapse");
        }
        let (label, ext) = match c.kind {
            Kind::Png => ("Folder of PNG files", "png"),
            Kind::Gif => ("GIF", "gif"),
            Kind::Apng => ("Animated PNG", "png"),
            Kind::Mp4 => ("MP4 video", "mp4"),
            Kind::Sheet => ("Sprite sheet", "png"),
        };
        if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
            self.start_export_as(crate::io::ensure_ext(p, ext), c);
        }
    }

    /// The plain settings, for the self test.
    pub(crate) fn start_export(&mut self, path: PathBuf, kind: Kind, pct: u32, secs: Option<u32>) {
        self.start_export_as(path, Choice::new(kind, pct, secs));
    }

    pub(crate) fn start_export_as(&mut self, path: PathBuf, c: Choice) {
        self.stop_playing();
        let kind = c.kind;
        let (w, h, _) = c.size(self.canvas.w, self.canvas.h);
        if kind == Kind::Gif && w.max(h) > 65535 {
            self.say("Too large for a GIF");
            return;
        }
        let profile = if matches!(kind, Kind::Gif | Kind::Mp4) { None } else { self.canvas.profile.clone() };
        let spec = Spec { kind, w, h, fps: 0, looped: true, profile, quality: c.quality, back: c.back, sound: None, sheet: c.sheet };
        if let Some(secs) = c.secs {
            self.canvas.lapse_flush(&self.gpu, true);
            let Some(data) = self.canvas.lapse_data() else {
                self.say("There is no time lapse. Record one first");
                return;
            };
            // GIF times are hundredths of a second: 20 a second is exact.
            let fps = match kind {
                Kind::Gif => 20,
                Kind::Mp4 => c.fps.clamp(1, 60),
                _ => 24,
            };
            let replay = Box::new(Replay::new(&self.gpu, data));
            let tx = self.spawn_writer(path, Spec { fps, ..spec });
            self.frame_export = Some(Export { tx, held: None, source: Source::Lapse(replay, fps * 2), next: 0, len: (secs.max(1) * fps) as usize });
            self.dialog = Dialog::ExportFrames(Box::new(c));
            self.window.request_redraw();
            return;
        }
        let Some(a) = self.canvas.anim.as_deref().cloned().filter(|_| self.canvas.animated()) else {
            self.say("Nothing is animated yet. New frame turns a layer into an animated one");
            return;
        };
        // Frames that show the same drawings are read once.
        let mut list: Vec<(u32, u32)> = Vec::new();
        for f in a.start..=a.end {
            match list.last_mut() {
                Some((g, n)) if self.canvas.same_frame(*g, f) && self.canvas.same_view(*g, f) => *n += 1,
                _ => list.push((f, 1)),
            }
        }
        let mut fps = a.fps;
        if kind == Kind::Mp4 && c.fps > 0 && c.fps != fps {
            fps = c.fps.min(60);
            retime(&mut list, a.fps, fps);
        }
        let sound = a.more.sound.as_ref().filter(|_| kind == Kind::Mp4).and_then(|s| s.clip(a.start, a.fps));
        let tx = self.spawn_writer(path, Spec { fps, looped: a.looped, sound, ..spec });
        self.frame_export = Some(Export { tx, held: None, next: 0, len: list.len(), source: Source::Timeline { list, back: a.frame } });
        self.dialog = Dialog::ExportFrames(Box::new(c));
        self.window.request_redraw();
    }

    fn spawn_writer(&mut self, path: PathBuf, spec: Spec) -> SyncSender<Msg> {
        let (tx, rx) = sync_channel(1);
        let done = self.save_tx.clone();
        let window = self.window.clone();
        let _ = std::thread::Builder::new().name("frames".into()).spawn(move || {
            let message = match write(&path, &rx, &spec, &|| window.request_redraw()) {
                Ok(p) => format!("Exported {}", p.display()),
                Err(e) if e == "cancelled" => "Export cancelled".into(),
                Err(e) => format!("Export failed: {e}"),
            };
            // Gone before the news, so a full channel reports the failure instead of waiting.
            drop(rx);
            let _ = done.send(SaveResult { message, ok: false, path: None, revision: 0, recovery: true, export: true });
            window.request_redraw();
        });
        tx
    }

    /// One step of a running export, at the start of a redraw. A full queue ends the step;
    /// the thread asks for the next redraw when it has room.
    pub(crate) fn export_tick(&mut self) {
        let Some(mut e) = self.frame_export.take() else { return };
        // Esc or Cancel closed the window.
        let mut over = !matches!(self.dialog, Dialog::ExportFrames(_));
        if !over {
            let msg = match e.held.take() {
                Some(m) => m,
                None if e.next >= e.len => Msg::End,
                None => match &mut e.source {
                    Source::Timeline { list, .. } => {
                        let (f, n) = list[e.next];
                        e.next += 1;
                        self.canvas.anim_goto(&self.gpu, f);
                        let (px, size, icc) = (self.canvas.read_composite(&mut self.gpu), [self.canvas.w, self.canvas.h], self.canvas.profile.clone());
                        match self.canvas.camera_shown() {
                            Some((pose, pivot)) if pose != crate::motion::Pose::default() => Msg::Seen(px, size, icc, n, pose, pivot),
                            _ => Msg::Frame(px, size, icc, n),
                        }
                    }
                    Source::Lapse(r, hold) => {
                        // Many strokes may fall into one frame: a little at a time, so the
                        // window stays alive and Cancel works.
                        let part = (e.next + 1) as f32 / e.len as f32;
                        let until = Instant::now() + Duration::from_millis(30);
                        let (loaded, on) = (&mut self.tools_loaded, &mut self.tools_on);
                        if !r.run(&mut self.gpu, part, until, &mut |gpu, t| load_tools(gpu, loaded, on, t)) {
                            self.frame_export = Some(e);
                            self.window.request_redraw();
                            return;
                        }
                        e.next += 1;
                        let n = if e.next == e.len { *hold } else { 1 };
                        Msg::Frame(r.canvas.read_composite(&mut self.gpu), [r.canvas.w, r.canvas.h], r.canvas.profile.clone(), n)
                    }
                },
            };
            let end = matches!(msg, Msg::End);
            match e.tx.try_send(msg) {
                Ok(()) => {
                    over = end;
                    self.window.request_redraw();
                }
                Err(TrySendError::Full(m)) => e.held = Some(m),
                // The thread stopped with an error, which it reports itself.
                Err(TrySendError::Disconnected(_)) => over = true,
            }
        }
        if over {
            if let Source::Timeline { back, .. } = e.source {
                self.canvas.anim_goto(&self.gpu, back);
            }
            if matches!(self.dialog, Dialog::ExportFrames(_)) {
                self.dialog = Dialog::None;
            }
        } else {
            self.frame_export = Some(e);
        }
    }

    /// Inside of the export window. Some(true) starts, Some(false) closes.
    pub(crate) fn export_body(&self, ui: &mut Ui, c: &mut Choice) -> Option<bool> {
        use crate::theme;
        if let Some(e) = &self.frame_export {
            ui.label(format!("Frame {} of {}", e.next, e.len));
            ui.add(egui::ProgressBar::new(e.next as f32 / e.len.max(1) as f32));
            return match theme::footer(ui, "", Some("Cancel"), &[]) {
                theme::Btn::Cancel => Some(false),
                _ => None,
            };
        }
        // A time lapse has far too many pictures for one sheet.
        for (k, name, about) in Kind::ALL.into_iter().filter(|k| c.secs.is_none() || k.0 != Kind::Sheet) {
            ui.radio_value(&mut c.kind, k, name);
            theme::hint(ui, about);
            ui.add_space(2.0);
        }
        ui.horizontal(|ui| {
            ui.label("Size");
            ui.add(egui::DragValue::new(&mut c.pct).range(5..=800).suffix("%"));
            let (w, h, less) = c.size(self.canvas.w, self.canvas.h);
            ui.label(format!("{w} x {h} px{}", if less { ", the largest a film can be" } else { "" }));
        });
        if c.kind == Kind::Sheet {
            ui.horizontal(|ui| {
                ui.label("In a line");
                let auto = |v: f64, _: std::ops::RangeInclusive<usize>| if v < 1.0 { "Automatic".into() } else { format!("{v:.0}") };
                ui.add(egui::DragValue::new(&mut c.sheet.cols).range(0..=256).custom_formatter(auto));
                ui.label("Gap");
                ui.add(egui::DragValue::new(&mut c.sheet.gap).range(0..=64).suffix(" px"));
            });
            ui.checkbox(&mut c.sheet.trim, "Leave out the empty border all drawings share");
        }
        if c.kind == Kind::Mp4 {
            let own = self.canvas.anim.as_ref().map_or(24, |a| a.fps);
            ui.horizontal(|ui| {
                ui.label("Pictures a second");
                let mut fps = if c.fps == 0 { own } else { c.fps };
                if ui.add(egui::DragValue::new(&mut fps).range(1..=60)).changed() {
                    c.fps = if c.secs.is_none() && fps == own { 0 } else { fps };
                }
            });
            ui.horizontal(|ui| {
                ui.label("Quality");
                ui.add(egui::Slider::new(&mut c.quality, 1..=100));
            });
            ui.horizontal(|ui| {
                ui.label("Behind see-through parts");
                ui.color_edit_button_srgb(&mut c.back);
            });
        }
        if let Some(s) = &mut c.secs {
            ui.horizontal(|ui| {
                ui.label("Length");
                ui.add(egui::DragValue::new(s).range(2..=300).suffix(" s"));
            });
            theme::hint(ui, "Paints the recording again, squeezed into this time. The finished picture stays two seconds longer.");
        } else if let Some(a) = &self.canvas.anim {
            let n = a.end + 1 - a.start;
            theme::hint(ui, &format!("Frames {} to {} of the timeline, {:.2} seconds at {} a second.", a.start + 1, a.end + 1, n as f32 / a.fps as f32, a.fps));
        }
        match theme::footer(ui, "Export...", Some("Cancel"), &[]) {
            theme::Btn::Primary => Some(true),
            theme::Btn::Cancel => Some(false),
            _ => None,
        }
    }

    /// Opens the export window, or says what is missing.
    pub(crate) fn export_dialog(&mut self) {
        if self.canvas.animated() {
            self.dialog = Dialog::ExportFrames(Box::new(Choice::new(Kind::Mp4, 100, None)));
        } else {
            self.say("Nothing is animated yet. New frame turns a layer into an animated one");
        }
    }
}

/// Puts a brush's tip and paper pictures into video memory unless they are there already.
/// Says which exist, the second tip of a dual brush last.
pub(crate) fn load_tools(gpu: &mut Gpu, loaded: &mut Option<Tools>, on: &mut [bool; 2], t: &Tools) -> [bool; 3] {
    if loaded.as_ref().is_none_or(|l| (l.tip, &l.tip_file) != (t.tip, &t.tip_file)) {
        let px = crate::tips::tip_pixels(t.tip, &t.tip_file);
        if let Some(px) = &px {
            gpu.write_rgba(&gpu.tip_tex.texture, 0, 0, gpu::TIP_SIZE, gpu::TIP_SIZE, px, 1);
        }
        on[0] = px.is_some();
    }
    if loaded.as_ref().is_none_or(|l| (l.paper, &l.paper_file) != (t.paper, &t.paper_file)) {
        let px = crate::tips::paper_pixels(t.paper, &t.paper_file);
        if let Some(px) = &px {
            gpu.write_rgba(&gpu.paper_tex.texture, 0, 0, gpu::PAPER_SIZE, gpu::PAPER_SIZE, px, 1);
        }
        on[1] = px.is_some();
    }
    // The second tip has a texture of its own, which knows what is in it.
    if loaded.as_ref() != Some(t) {
        *loaded = Some(t.clone());
    }
    [on[0], on[1], t.second != 0 && crate::dual::load_tip(gpu, t.second, &t.second_file)]
}

impl App {
    /// The Time lapse submenu.
    pub(crate) fn lapse_menu(&mut self, ui: &mut Ui) {
        let rec = self.canvas.lapse.as_ref().map(|r| (r.on, r.bytes()));
        let on = rec.is_some_and(|r| r.0);
        self.item(ui, if on { "Stop recording" } else if rec.is_some() { "Go on recording" } else { "Start recording" }, "", Action::LapseRecord);
        self.item(ui, "Export time lapse...", "", Action::LapseExport);
        self.item(ui, "Delete the recording", "", Action::LapseDelete);
        if let Some((_, n)) = rec {
            crate::theme::hint(ui, &format!("{:.1} MB of at most {} MB", n as f32 / 1048576.0, crate::lapse::LIMIT >> 20));
        }
    }

    pub(crate) fn lapse_action(&mut self, a: &Action) {
        match a {
            Action::LapseRecord => {
                self.canvas.lapse_toggle(&self.gpu);
                let d = self.canvas.depth;
                self.say(match self.canvas.lapse_on() {
                    true if d != crate::depth::Depth::U8 => format!("Recording the time lapse in 8 bit. Its colours can differ a little from the {} picture", d.name()),
                    true => "Recording the time lapse".into(),
                    false => "Time lapse stopped. File, Time lapse exports it".into(),
                });
            }
            Action::LapseDelete => {
                self.canvas.lapse = None;
                self.say("Time lapse deleted");
            }
            _ if self.canvas.lapse.is_none() => self.say("There is no time lapse. Record one first"),
            _ => {
                // About 1000 pixels are plenty for a film of a painting.
                let side = self.canvas.w.max(self.canvas.h).max(1);
                self.dialog = Dialog::ExportFrames(Box::new(Choice::new(Kind::Mp4, (100_000 / side).clamp(5, 100), Some(20))));
            }
        }
    }

    /// After every action: writes down what it changed, and says once when the limit is
    /// reached.
    pub(crate) fn lapse_poll(&mut self) {
        self.canvas.lapse_flush(&self.gpu, false);
        if self.canvas.lapse.as_mut().is_some_and(|r| std::mem::take(&mut r.full)) {
            self.say("The time lapse is full and has stopped. File, Time lapse exports it");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apng_holds_every_frame() {
        let path = std::env::temp_dir().join(format!("fude-apng-{}.png", std::process::id()));
        let spec = Spec { kind: Kind::Apng, w: 8, h: 6, fps: 24, looped: true, ..Default::default() };
        let (tx, rx) = sync_channel(8);
        let frame = |n: usize| (0..48).flat_map(|i| if i == n { [9, 8, 7, 255] } else { [200, 100, 50, 255] }).collect::<Vec<u8>>();
        for n in [0, 1, 1, 9] {
            tx.send(Msg::Frame(frame(n), [8, 6], None, 2)).unwrap();
        }
        tx.send(Msg::End).unwrap();
        write(&path, &rx, &spec, &|| {}).unwrap();
        let b = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let tags: Vec<String> = chunks(&b).map(|c| String::from_utf8_lossy(c.0).into_owned()).collect();
        assert_eq!(tags, ["IHDR", "acTL", "iCCP", "fcTL", "IDAT", "fcTL", "fdAT", "fcTL", "fdAT", "IEND"]);
        let actl = chunks(&b).nth(1).unwrap().1.to_vec();
        assert_eq!(actl, [0, 0, 0, 3, 0, 0, 0, 0]);
        let f: Vec<Vec<u8>> = chunks(&b).filter(|c| c.0 == b"fcTL").map(|c| c.1.to_vec()).collect();
        // The box around both changed pixels, and the held frame's time.
        assert_eq!(f[1][4..20], [0, 0, 0, 2, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(f[1][20..24], [0, 4, 0, 24]);
        // Still an ordinary PNG for programs that know nothing of frames.
        let first = image::load_from_memory_with_format(&b, image::ImageFormat::Png).unwrap().into_rgba8();
        assert_eq!(first.into_raw(), frame(0));
    }

    /// 200, 100, 50 in sRGB is 177, 100, 56 in Adobe RGB (LittleCMS).
    #[test]
    fn colours_keep_their_meaning() {
        let dir = std::env::temp_dir().join(format!("fude-frames-icc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let adobe = icc::builtin(2);
        let run = |kind: Kind, px: [u8; 4], from: DocProfile, to: DocProfile| {
            let path = dir.join("a.png");
            let (tx, rx) = sync_channel(4);
            tx.send(Msg::Frame(px.repeat(4), [2, 2], from, 1)).unwrap();
            tx.send(Msg::End).unwrap();
            write(&path, &rx, &Spec { kind, w: 2, h: 2, fps: 12, looped: true, profile: to, ..Default::default() }, &|| {}).unwrap()
        };
        // PNG files keep the numbers and carry the profile.
        for kind in [Kind::Apng, Kind::Png] {
            let mut p = run(kind, [177, 100, 56, 255], adobe.clone(), adobe.clone());
            if kind == Kind::Png {
                p = p.join("a_0001.png");
            }
            let pic = crate::io::import_image(&p).unwrap();
            assert_eq!(pic.color.profile, adobe, "{kind:?}");
            assert_eq!(image::open(&p).unwrap().into_rgba8().as_raw()[..4], [177, 100, 56, 255], "{kind:?}");
            let _ = std::fs::remove_dir_all(p.parent().filter(|d| *d != dir).unwrap_or(&p));
        }
        let near = |a: &[u8], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 1);
        // A time lapse from before the document was converted.
        let p = run(Kind::Apng, [200, 100, 50, 255], None, adobe.clone());
        assert!(near(&image::open(&p).unwrap().into_rgba8().as_raw()[..3], [177, 100, 56]));
        // A GIF has no profile: its colour table is sRGB.
        let b = std::fs::read(run(Kind::Gif, [177, 100, 56, 255], adobe, None)).unwrap();
        assert!(b.windows(3).any(|w| near(w, [200, 100, 50])) && !b.windows(3).any(|w| w == [177, 100, 56]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn another_shape_gets_borders() {
        let out = fit(vec![255; 4 * 2 * 4], [4, 2], [4, 4]).unwrap();
        assert!(out[..16].iter().all(|&v| v == 0) && out[16..48].iter().all(|&v| v == 255) && out[48..].iter().all(|&v| v == 0));
        assert_eq!(fit(vec![255; 3 * 3 * 4], [3, 3], [1, 1]).unwrap(), [255; 4]);
        // One line less is cut off, twice the size repeats pixels: no blur in either.
        let px: Vec<u8> = (0..3 * 2 * 4).collect();
        assert_eq!(fit(px.clone(), [3, 2], [2, 2]).unwrap(), [&px[..8], &px[12..20]].concat());
        assert_eq!(fit(px.clone(), [3, 2], [6, 4]).unwrap()[..12], [&px[..4], &px[..4], &px[4..8]].concat());
    }

    #[test]
    fn another_rate_keeps_the_length() {
        let run = |mut l: Vec<(u32, u32)>, a, b| {
            retime(&mut l, a, b);
            l
        };
        assert_eq!(run(vec![(0, 2), (2, 1), (3, 3)], 12, 24), [(0, 4), (2, 2), (3, 6)]);
        // Six frames at 24 are three at 12; a single one falls between two pictures.
        assert_eq!(run(vec![(0, 2), (2, 1), (3, 3)], 24, 12), [(0, 1), (2, 1), (3, 1)]);
        for (a, b) in [(12, 25), (25, 24), (60, 7), (7, 60)] {
            let all: u32 = run((0..100).map(|i| (i, 1 + i % 3)).collect(), a, b).iter().map(|f| f.1).sum();
            assert_eq!(all, (199 * b + a / 2) / a, "{a} to {b}");
        }
        assert_eq!(run(vec![(4, 1)], 60, 1), [(4, 1)]);
    }

    #[test]
    fn a_cancelled_export_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("fude-seq-{}", std::process::id()));
        for kind in [Kind::Png, Kind::Gif] {
            let (tx, rx) = sync_channel(4);
            tx.send(Msg::Frame(vec![255; 16], [2, 2], None, 3)).unwrap();
            drop(tx);
            std::fs::create_dir_all(&dir).unwrap();
            let r = write(&dir.join("walk.png"), &rx, &Spec { kind, w: 2, h: 2, fps: 12, ..Default::default() }, &|| {});
            assert_eq!(r, Err("cancelled".into()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        }
        let _ = std::fs::remove_dir(&dir);
    }
}
