//! Animation export: PNG sequence, GIF and APNG. The window reads one frame per redraw and
//! hands it to a thread that scales, encodes and writes; at most one frame waits in
//! between, so a long animation needs no more memory than a short one.

use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

use egui::Ui;

use crate::app::{App, Dialog, SaveResult};
use crate::gif::{Gif, bounds};
use crate::io::{encode_png, file_stem, unpremultiply, write_atomic_with};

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
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spec {
    pub kind: Kind,
    /// Size of the result.
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub looped: bool,
}

enum Msg {
    /// Premultiplied pixels of the whole picture, and how many timeline frames they stay.
    Frame(Vec<u8>, u32),
    End,
}

pub struct Export {
    tx: SyncSender<Msg>,
    /// A frame the thread had no room for yet.
    held: Option<Msg>,
    /// Timeline frames to read, each with how long it stays.
    list: Vec<(u32, u32)>,
    next: usize,
    /// The frame shown before.
    back: u32,
}

/// Animated PNG: ordinary PNG data with frame headers around it.
struct Apng<'a> {
    out: &'a mut BufWriter<File>,
    spec: Spec,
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
            encode_png(&px, w, h)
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

/// Takes frames until the end; an error when the other side gave up.
fn each(rx: &Receiver<Msg>, from: [u32; 2], spec: Spec, wake: &dyn Fn(), mut f: impl FnMut(Vec<u8>, u32) -> io::Result<()>) -> io::Result<()> {
    loop {
        match rx.recv() {
            Ok(Msg::Frame(mut px, n)) => {
                wake();
                if from != [spec.w, spec.h] {
                    let img = image::RgbaImage::from_raw(from[0], from[1], px).ok_or_else(|| io::Error::other("frame has the wrong size"))?;
                    px = image::imageops::resize(&img, spec.w, spec.h, image::imageops::FilterType::Triangle).into_raw();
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
fn sequence(path: &Path, rx: &Receiver<Msg>, from: [u32; 2], spec: Spec, wake: &dyn Fn()) -> Result<PathBuf, String> {
    let name = file_stem(path);
    // Never into a folder that is there already: its files are not ours.
    let dir = (1..)
        .map(|n| path.with_file_name(if n == 1 { name.clone() } else { format!("{name} {n}") }))
        .find(|d| !d.exists())
        .ok_or("no free folder name")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut n = 0u32;
    let file = |k: u32| dir.join(format!("{name}_{k:04}.png"));
    let r = each(rx, from, spec, wake, |px, ticks| {
        let png = encode_png(&px, spec.w, spec.h).map_err(io::Error::other)?;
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
fn write(path: &Path, rx: &Receiver<Msg>, from: [u32; 2], spec: Spec, wake: &dyn Fn()) -> Result<PathBuf, String> {
    match spec.kind {
        Kind::Png => return sequence(path, rx, from, spec, wake),
        Kind::Gif => write_atomic_with(path, |out| {
            let mut g = Gif::new(out, spec.w, spec.h, spec.fps, spec.looped)?;
            each(rx, from, spec, wake, |px, n| g.push(px, n))?;
            g.finish().map(|_| ())
        })?,
        Kind::Apng => write_atomic_with(path, |out| {
            let mut a = Apng { out, spec, seq: 0, frames: 0, base: Vec::new(), last: None };
            each(rx, from, spec, wake, |px, n| a.push(px, n))?;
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

    /// Asks where to, then starts.
    pub(crate) fn export_frames(&mut self, kind: Kind, pct: u32) {
        let name = self.path.as_deref().map(file_stem).unwrap_or_else(|| "Untitled".into());
        let (label, ext) = match kind {
            Kind::Png => ("Folder of PNG files", "png"),
            Kind::Gif => ("GIF", "gif"),
            Kind::Apng => ("Animated PNG", "png"),
        };
        if let Some(p) = rfd::FileDialog::new().add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file() {
            self.start_export(crate::io::ensure_ext(p, ext), kind, pct);
        }
    }

    pub(crate) fn start_export(&mut self, path: PathBuf, kind: Kind, pct: u32) {
        self.stop_playing();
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
        let (w, h) = scaled(self.canvas.w, self.canvas.h, pct);
        if kind == Kind::Gif && w.max(h) > 65535 {
            self.say("Too large for a GIF");
            return;
        }
        let tx = self.spawn_writer(path, Spec { kind, w, h, fps: a.fps, looped: a.looped });
        self.frame_export = Some(Export { tx, held: None, list, next: 0, back: a.frame });
        self.dialog = Dialog::ExportFrames { kind, pct };
        self.window.request_redraw();
    }

    fn spawn_writer(&mut self, path: PathBuf, spec: Spec) -> SyncSender<Msg> {
        let (tx, rx) = sync_channel(1);
        let from = [self.canvas.w, self.canvas.h];
        let done = self.save_tx.clone();
        let window = self.window.clone();
        let _ = std::thread::Builder::new().name("frames".into()).spawn(move || {
            let message = match write(&path, &rx, from, spec, &|| window.request_redraw()) {
                Ok(p) => format!("Exported {}", p.display()),
                Err(e) if e == "cancelled" => "Export cancelled".into(),
                Err(e) => format!("Export failed: {e}"),
            };
            // Gone before the news, so a full channel reports the failure instead of waiting.
            drop(rx);
            let _ = done.send(SaveResult { message, ok: false, path: None, revision: 0, recovery: true });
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
            let msg = e.held.take().unwrap_or_else(|| match e.list.get(e.next) {
                Some(&(f, n)) => {
                    e.next += 1;
                    self.canvas.anim_goto(&self.gpu, f);
                    Msg::Frame(self.canvas.read_composite(&mut self.gpu), n)
                }
                None => Msg::End,
            });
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
            self.canvas.anim_goto(&self.gpu, e.back);
            if matches!(self.dialog, Dialog::ExportFrames { .. }) {
                self.dialog = Dialog::None;
            }
        } else {
            self.frame_export = Some(e);
        }
    }

    /// Inside of the export window. Some(true) starts, Some(false) closes.
    pub(crate) fn export_body(&self, ui: &mut Ui, kind: &mut Kind, pct: &mut u32) -> Option<bool> {
        use crate::theme;
        if let Some(e) = &self.frame_export {
            ui.label(format!("Frame {} of {}", e.next, e.list.len()));
            ui.add(egui::ProgressBar::new(e.next as f32 / e.list.len().max(1) as f32));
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
        if let Some(a) = &self.canvas.anim {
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
            self.dialog = Dialog::ExportFrames { kind: Kind::Gif, pct: 100 };
        } else {
            self.say("Nothing is animated yet. New frame turns a layer into an animated one");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apng_holds_every_frame() {
        let path = std::env::temp_dir().join(format!("fude-apng-{}.png", std::process::id()));
        let spec = Spec { kind: Kind::Apng, w: 8, h: 6, fps: 24, looped: true };
        let (tx, rx) = sync_channel(8);
        let frame = |n: usize| (0..48).flat_map(|i| if i == n { [9, 8, 7, 255] } else { [200, 100, 50, 255] }).collect::<Vec<u8>>();
        for n in [0, 1, 1, 9] {
            tx.send(Msg::Frame(frame(n), 2)).unwrap();
        }
        tx.send(Msg::End).unwrap();
        write(&path, &rx, [8, 6], spec, &|| {}).unwrap();
        let b = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        let tags: Vec<String> = chunks(&b).map(|c| String::from_utf8_lossy(c.0).into_owned()).collect();
        assert_eq!(tags, ["IHDR", "acTL", "fcTL", "IDAT", "fcTL", "fdAT", "fcTL", "fdAT", "IEND"]);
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

    #[test]
    fn a_cancelled_export_leaves_nothing() {
        let dir = std::env::temp_dir().join(format!("fude-seq-{}", std::process::id()));
        for kind in [Kind::Png, Kind::Gif] {
            let (tx, rx) = sync_channel(4);
            tx.send(Msg::Frame(vec![255; 16], 3)).unwrap();
            drop(tx);
            std::fs::create_dir_all(&dir).unwrap();
            let r = write(&dir.join("walk.png"), &rx, [2, 2], Spec { kind, w: 2, h: 2, fps: 12, looped: false }, &|| {});
            assert_eq!(r, Err("cancelled".into()));
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        }
        let _ = std::fs::remove_dir(&dir);
    }
}
