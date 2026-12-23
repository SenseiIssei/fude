//! Animation export: PNG sequence, GIF and APNG. The window reads one frame per redraw and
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

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Png,
    Gif,
    Apng,
}

impl Kind {
    pub const ALL: [(Kind, &'static str, &'static str); 3] = [
        (Kind::Gif, "GIF", "Plays everywhere. At most 255 colours a frame, no soft transparency"),
        (Kind::Apng, "Animated PNG", "Every colour and soft transparency. Plays in browsers"),
        (Kind::Png, "PNG sequence", "One file per frame in a folder, for video programs"),
    ];
}

/// How the file gets written.
#[derive(Clone, PartialEq, Debug)]
pub struct Spec {
    pub kind: Kind,
    /// Size of the result.
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub looped: bool,
    /// What the file's colours mean. PNG files say so; a GIF cannot and is always sRGB.
    pub profile: DocProfile,
}

enum Msg {
    /// Premultiplied pixels of the whole picture, its size, what its colours mean, and how
    /// many frames it stays.
    Frame(Vec<u8>, [u32; 2], DocProfile, u32),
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

fn chunk(out: &mut impl Write, tag: &[u8; 4], parts: &[&[u8]]) -> io::Result<()> {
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
        match rx.recv() {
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
    }
    Ok(path.to_path_buf())
}

/// Size in percent as pixels.
pub fn scaled(w: u32, h: u32, pct: u32) -> (u32, u32) {
    let f = |v: u32| ((v as u64 * pct as u64 + 50) / 100).max(1) as u32;
    (f(w), f(h))
}

impl App {
    pub(crate) fn exporting(&self) -> bool {
        self.frame_export.is_some()
    }

    /// Asks where to, then starts. `secs` is the length of a time lapse, None exports the
    /// animation.
    pub(crate) fn export_frames(&mut self, kind: Kind, pct: u32, secs: Option<u32>) {
        let mut name = self.path.as_deref().map(file_stem).unwrap_or_else(|| "Untitled".into());
        if secs.is_some() {
            name.push_str(" time lapse");
        }
        let (label, ext) = match kind {
            Kind::Png => ("Folder of PNG files", "png"),
            Kind::Gif => ("GIF", "gif"),
            Kind::Apng => ("Animated PNG", "png"),
        };
        if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
            self.start_export(crate::io::ensure_ext(p, ext), kind, pct, secs);
        }
    }

    pub(crate) fn start_export(&mut self, path: PathBuf, kind: Kind, pct: u32, secs: Option<u32>) {
        self.stop_playing();
        let (w, h) = scaled(self.canvas.w, self.canvas.h, pct);
        if kind == Kind::Gif && w.max(h) > 65535 {
            self.say("Too large for a GIF");
            return;
        }
        let profile = if kind == Kind::Gif { None } else { self.canvas.profile.clone() };
        if let Some(secs) = secs {
            self.canvas.lapse_flush(&self.gpu, true);
            let Some(data) = self.canvas.lapse_data() else {
                self.say("There is no time lapse. Record one first");
                return;
            };
            // GIF times are hundredths of a second: 20 a second is exact.
            let fps = if kind == Kind::Gif { 20 } else { 24 };
            let replay = Box::new(Replay::new(&self.gpu, data));
            let tx = self.spawn_writer(path, Spec { kind, w, h, fps, looped: true, profile });
            self.frame_export = Some(Export { tx, held: None, source: Source::Lapse(replay, fps * 2), next: 0, len: (secs.max(1) * fps) as usize });
            self.dialog = Dialog::ExportFrames { kind, pct, secs: Some(secs) };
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
                Some((g, n)) if self.canvas.same_frame(*g, f) => *n += 1,
                _ => list.push((f, 1)),
            }
        }
        let tx = self.spawn_writer(path, Spec { kind, w, h, fps: a.fps, looped: a.looped, profile });
        self.frame_export = Some(Export { tx, held: None, next: 0, len: list.len(), source: Source::Timeline { list, back: a.frame } });
        self.dialog = Dialog::ExportFrames { kind, pct, secs };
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
        let mut over = !matches!(self.dialog, Dialog::ExportFrames { .. });
        if !over {
            let msg = match e.held.take() {
                Some(m) => m,
                None if e.next >= e.len => Msg::End,
                None => match &mut e.source {
                    Source::Timeline { list, .. } => {
                        let (f, n) = list[e.next];
                        e.next += 1;
                        self.canvas.anim_goto(&self.gpu, f);
                        Msg::Frame(self.canvas.read_composite(&mut self.gpu), [self.canvas.w, self.canvas.h], self.canvas.profile.clone(), n)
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
            if matches!(self.dialog, Dialog::ExportFrames { .. }) {
                self.dialog = Dialog::None;
            }
        } else {
            self.frame_export = Some(e);
        }
    }

    /// Inside of the export window. Some(true) starts, Some(false) closes.
    pub(crate) fn export_body(&self, ui: &mut Ui, kind: &mut Kind, pct: &mut u32, secs: &mut Option<u32>) -> Option<bool> {
        use crate::theme;
        if let Some(e) = &self.frame_export {
            ui.label(format!("Frame {} of {}", e.next, e.len));
            ui.add(egui::ProgressBar::new(e.next as f32 / e.len.max(1) as f32));
            return match theme::footer(ui, "", Some("Cancel"), &[]) {
                theme::Btn::Cancel => Some(false),
                _ => None,
            };
        }
        for (k, name, about) in Kind::ALL {
            ui.radio_value(kind, k, name);
            theme::hint(ui, about);
            ui.add_space(2.0);
        }
        ui.horizontal(|ui| {
            ui.label("Size");
            ui.add(egui::DragValue::new(pct).range(5..=100).suffix("%"));
            let (w, h) = scaled(self.canvas.w, self.canvas.h, *pct);
            ui.label(format!("{w} x {h} px"));
        });
        if let Some(s) = secs {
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
            self.dialog = Dialog::ExportFrames { kind: Kind::Gif, pct: 100, secs: None };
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
                self.dialog = Dialog::ExportFrames { kind: Kind::Gif, pct: (100_000 / side).clamp(5, 100), secs: Some(20) };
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
        let spec = Spec { kind: Kind::Apng, w: 8, h: 6, fps: 24, looped: true, profile: None };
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
            write(&path, &rx, &Spec { kind, w: 2, h: 2, fps: 12, looped: true, profile: to }, &|| {}).unwrap()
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
        assert_eq!(fit(vec![255; 3 * 3 * 4], [3, 3], [2, 2]).unwrap(), [255; 16]);
    }

    #[test]
    fn a_cancelled_export_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("fude-seq-{}", std::process::id()));
        for kind in [Kind::Png, Kind::Gif] {
            let (tx, rx) = sync_channel(4);
            tx.send(Msg::Frame(vec![255; 16], [2, 2], None, 3)).unwrap();
            drop(tx);
            std::fs::create_dir_all(&dir).unwrap();
            let r = write(&dir.join("walk.png"), &rx, &Spec { kind, w: 2, h: 2, fps: 12, looped: false, profile: None }, &|| {});
            assert_eq!(r, Err("cancelled".into()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        }
        let _ = std::fs::remove_dir(&dir);
    }
}
