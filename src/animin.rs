//! Opens animated pictures as animated layers: GIF, animated PNG, films and numbered
//! picture files. A thread reads and packs one picture after the other, so only the packed
//! drawings are ever held.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::anim::{Key, MAX_FPS, MAX_FRAMES, Track};
use crate::app::{App, Dialog};
use crate::canvas::Op;
use crate::depth::Depth;
use crate::icc::DocProfile;
use crate::pack::Cel;

/// Endings the file window offers.
pub const ENDINGS: [&str; 11] = ["gif", "png", "apng", "mp4", "mov", "m4v", "jpg", "jpeg", "webp", "tif", "tiff"];
/// Those that are always an animation.
pub fn moving(ext: &str) -> bool {
    matches!(ext, "gif" | "apng" | "mp4" | "mov" | "m4v")
}

/// Packed drawings of one import, at most.
const MOST: u64 = 512 << 20;

/// What was read: every drawing with the seconds it stays, 0 when the file does not say.
pub struct Clip {
    pub size: [u32; 2],
    pub cels: Vec<(Arc<Cel>, f64)>,
    /// Pictures a second, when they are all as long.
    pub fps: Option<u32>,
    /// Something to say about it.
    pub note: &'static str,
}

pub struct Import {
    rx: Receiver<Result<Clip, String>>,
    stop: Arc<AtomicBool>,
    done: Arc<AtomicUsize>,
    name: String,
    /// A document of its own, or a layer in the one open.
    fresh: bool,
}

impl Drop for Import {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Names in the order people count: 2 before 10.
fn natural(a: &Path, b: &Path) -> std::cmp::Ordering {
    let parts = |p: &Path| {
        let s = p.file_name().map_or(String::new(), |n| n.to_string_lossy().to_lowercase());
        let mut out: Vec<(u64, String)> = Vec::new();
        let mut rest = s.as_str();
        while !rest.is_empty() {
            let text = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
            let (t, r) = rest.split_at(text);
            let digits = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
            out.push((r[..digits].parse().unwrap_or(u64::MAX), t.to_string()));
            rest = &r[digits..];
        }
        out
    };
    let (x, y) = (parts(a), parts(b));
    for (p, q) in x.iter().zip(&y) {
        let o = p.1.cmp(&q.1).then(p.0.cmp(&q.0));
        if o.is_ne() {
            return o;
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// Collects drawings; equal ones after each other become one that stays longer.
struct Pile<'a> {
    cels: Vec<(Arc<Cel>, f64)>,
    last: Vec<u8>,
    bytes: u64,
    stop: &'a AtomicBool,
    done: &'a AtomicUsize,
    wake: &'a dyn Fn(),
}

impl Pile<'_> {
    /// Premultiplied pixels. False when there is no room for more.
    fn put(&mut self, px: Vec<u8>, depth: Depth, w: u32, at: [i32; 2], secs: f64) -> Result<bool, String> {
        if self.stop.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        if self.done.fetch_add(1, Ordering::Relaxed) % 8 == 0 {
            (self.wake)();
        }
        // Without a time every picture counts as one of its own.
        if let Some(l) = self.cels.last_mut().filter(|_| secs > 0.0 && self.last == px) {
            l.1 += secs;
            return Ok(true);
        }
        let c = Cel::pack_in(depth, &px, w, at);
        self.bytes += c.bytes();
        self.cels.push((Arc::new(c), secs));
        self.last = px;
        Ok(self.cels.len() < MAX_FRAMES as usize && self.bytes < MOST)
    }
}

const CUT: &str = ". It is too long, the rest was left out";

fn read(files: &[PathBuf], depth: Depth, profile: &DocProfile, stop: &AtomicBool, done: &AtomicUsize, wake: &dyn Fn()) -> Result<Clip, String> {
    let mut pile = Pile { cels: Vec::new(), last: Vec::new(), bytes: 0, stop, done, wake };
    let (mut size, mut fps, mut note) = ([0, 0], None, "");
    let turn = |px: &mut Vec<u8>, from: &DocProfile| {
        Depth::U8.premultiply(px);
        crate::icc::convert_pixels(px, Depth::U8, from, profile)
    };
    let ext = |p: &Path| p.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    let open = |p: &Path| std::fs::File::open(p).map(std::io::BufReader::new).map_err(|e| e.to_string());
    let deep = |px: Vec<u8>| if depth == Depth::U8 { px } else { Depth::U8.converted(px, depth) };
    match files {
        [] => return Err("no file".into()),
        [p] if ext(p) == "gif" => {
            let mut g = crate::gifread::Reader::new(open(p)?).map_err(crate::gifread::told)?;
            size = [g.w as u32, g.h as u32];
            loop {
                match g.next() {
                    Ok(Some((px, d))) => {
                        // Browsers show very short times as a tenth of a second.
                        let secs = if d < 2 { 0.1 } else { d as f64 / 100.0 };
                        let mut px = px.to_vec();
                        turn(&mut px, &None)?;
                        if !pile.put(deep(px), depth, size[0], [0, 0], secs)? {
                            note = CUT;
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) if pile.cels.is_empty() => return Err(crate::gifread::told(e)),
                    Err(_) => {
                        note = ". The file is damaged, what could be read is there";
                        break;
                    }
                }
            }
        }
        [p] if matches!(ext(p).as_str(), "mp4" | "mov" | "m4v") => {
            let mut f = crate::mf::FilmReader::open(p)?;
            size = f.size;
            fps = Some((f.fps.round() as u32).clamp(1, MAX_FPS)).filter(|_| f.fps > 0.0);
            let secs = 1.0 / fps.unwrap_or(24) as f64;
            while let Some((_, mut px)) = f.next()? {
                turn(&mut px, &None)?;
                if !pile.put(deep(px), depth, size[0], [0, 0], secs)? {
                    note = CUT;
                    break;
                }
            }
        }
        [p] => {
            use image::{AnimationDecoder, ImageDecoder};
            let mut dec = image::codecs::png::PngDecoder::new(open(p)?).map_err(|_| "one picture is no animation. Pick all files of the sequence, or a GIF, animated PNG or film")?;
            if !dec.is_apng().unwrap_or(false) {
                return Err("one picture is no animation. Pick all files of the sequence".into());
            }
            let icc = dec.icc_profile().ok().flatten();
            let from = icc.and_then(|b| crate::icc::Profile::parse(b).ok());
            let (w, h) = dec.dimensions();
            size = [w, h];
            for f in dec.apng().map_err(|e| e.to_string())?.into_frames() {
                let f = match f {
                    Ok(f) => f,
                    Err(e) if pile.cels.is_empty() => return Err(e.to_string()),
                    Err(_) => {
                        note = ". The file is damaged, what could be read is there";
                        break;
                    }
                };
                let (n, d) = f.delay().numer_denom_ms();
                let mut px = f.into_buffer().into_raw();
                turn(&mut px, &from)?;
                if !pile.put(deep(px), depth, w, [0, 0], (n as f64 / d.max(1) as f64 / 1000.0).max(0.001))? {
                    note = CUT;
                    break;
                }
            }
        }
        _ => {
            for p in files {
                let pic = crate::io::import_image(p).map_err(|e| format!("{}: {e}", p.display()))?;
                let (w, h) = (pic.w, pic.h);
                if size[0] == 0 {
                    size = [w, h];
                }
                // Pictures of another size sit in the middle.
                let at = [(size[0] as i32 - w as i32) / 2, (size[1] as i32 - h as i32) / 2];
                if !pile.put(pic.fit(depth, profile), depth, w, at, 0.0)? {
                    note = CUT;
                    break;
                }
            }
        }
    }
    if pile.cels.is_empty() {
        return Err("there are no pictures in it".into());
    }
    Ok(Clip { size, cels: pile.cels, fps, note })
}

/// The slowest rate at which every picture gets close to its time.
fn rate_for(secs: &[f64]) -> u32 {
    let off = |fps: u32| secs.iter().map(|s| (s * fps as f64 - (s * fps as f64).round().max(1.0)).abs()).fold(0.0, f64::max);
    // The first one that is close, or a neighbour that is closer still.
    let near = (1..=MAX_FPS).find(|&f| off(f) < 0.06).map(|f| (f..MAX_FPS).find(|&f| off(f + 1) >= off(f)).unwrap_or(MAX_FPS));
    near.unwrap_or_else(|| {
        let shortest = secs.iter().copied().fold(f64::MAX, f64::min);
        ((1.0 / shortest).round() as u32).clamp(1, MAX_FPS)
    })
}

/// First frame of each picture, and of what comes after the last.
fn places(secs: &[f64], fps: u32) -> Vec<u32> {
    let (mut t, mut at) = (0.0, vec![0u32]);
    for s in secs {
        t += if *s > 0.0 { *s } else { 1.0 / fps as f64 };
        let next = (t * fps as f64).round() as u32;
        at.push(next.max(at.last().map_or(0, |a| a + 1)));
    }
    at
}

impl App {
    /// Asks for the files.
    pub(crate) fn ask_animation(&mut self) {
        let files = rfd::FileDialog::new().add_filter("Animations, films and picture files", &ENDINGS).pick_files();
        if let Some(f) = files {
            self.import_animation(f);
        }
    }

    /// Into the document open, or into one of its own from the start screen.
    pub(crate) fn import_animation(&mut self, files: Vec<PathBuf>) {
        let fresh = self.home;
        self.start_import(files, fresh);
    }

    /// As a document of its own, in place of the one open.
    pub(crate) fn open_animation(&mut self, p: PathBuf) {
        self.start_import(vec![p], true);
    }

    fn start_import(&mut self, mut files: Vec<PathBuf>, fresh: bool) {
        files.sort_by(|a, b| natural(a, b));
        let Some(first) = files.first() else { return };
        self.stop_playing();
        let name = crate::io::file_stem(first);
        // A number at the end belongs to the file, not to the layer.
        let short = name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches([' ', '_', '-', '.']);
        let name = if files.len() > 1 && !short.is_empty() { short.to_string() } else { name };
        let (tx, rx) = channel();
        let (stop, done) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
        let (depth, profile) = if fresh { (Depth::U8, None) } else { (self.canvas.depth, self.canvas.profile.clone()) };
        let (s, d, window) = (stop.clone(), done.clone(), self.window.clone());
        let _ = std::thread::Builder::new().name("import".into()).spawn(move || {
            let r = read(&files, depth, &profile, &s, &d, &|| window.request_redraw());
            let _ = tx.send(r);
            window.request_redraw();
        });
        self.anim_import = Some(Import { rx, stop, done, name, fresh });
        self.dialog = Dialog::ImportFrames;
    }

    /// Whether an import still runs.
    pub(crate) fn importing(&self) -> bool {
        self.anim_import.is_some()
    }

    /// At the start of a redraw: takes over what the thread has read.
    pub(crate) fn import_tick(&mut self) {
        let Some(i) = &self.anim_import else { return };
        if !matches!(self.dialog, Dialog::ImportFrames) {
            self.anim_import = None;
            self.say("Import cancelled");
            return;
        }
        let r = match i.rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("the reader stopped".into()),
            Ok(r) => r,
        };
        let (name, fresh) = (i.name.clone(), i.fresh);
        self.anim_import = None;
        self.dialog = Dialog::None;
        match r {
            Ok(c) => self.add_clip(c, &name, fresh),
            Err(e) => self.say(format!("Could not import: {e}")),
        }
    }

    pub(crate) fn import_body(&self, ui: &mut egui::Ui) -> bool {
        let n = self.anim_import.as_ref().map_or(0, |i| i.done.load(Ordering::Relaxed));
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("{n} pictures read"));
        });
        crate::theme::footer(ui, "", Some("Cancel"), &[]) != crate::theme::Btn::Cancel
    }

    fn add_clip(&mut self, c: Clip, name: &str, fresh: bool) {
        let [w, h] = c.size;
        if fresh {
            if let Err(e) = self.fits(w, h) {
                return self.say(e);
            }
            self.new_document(w, h, None);
        }
        let secs: Vec<f64> = c.cels.iter().map(|c| c.1).collect();
        let timed = secs.iter().all(|s| *s > 0.0);
        let had = self.canvas.animated();
        let fps = match &self.canvas.anim {
            Some(a) if had => a.fps,
            _ => c.fps.unwrap_or(if timed { rate_for(&secs) } else { 12 }),
        };
        let from = if had { self.canvas.anim.as_ref().map_or(0, |a| a.frame) } else { 0 };
        let at = places(&secs, fps);
        // Drawings of another size sit in the middle of the document and are cut to it.
        let (dx, dy) = ((self.canvas.w as i32 - w as i32) / 2, (self.canvas.h as i32 - h as i32) / 2);
        let (dw, dh, depth) = (self.canvas.w, self.canvas.h, self.canvas.depth);
        let mut keys: Vec<Key> = c.cels.into_iter().zip(&at).filter(|(_, at)| from + **at <= MAX_FRAMES).map(|((cel, _), at)| {
            let cel = if (dx, dy) == (0, 0) || cel.rect.is_empty() { cel } else { Arc::new(cel.moved(dx, dy)) };
            let cel = match (!cel.rect.is_empty()).then(|| cel.made_to_fit(dw, dh, depth)).flatten() {
                Some(c) => Arc::new(c),
                None => cel,
            };
            Key::new(from + at, cel)
        }).collect();
        let n = keys.len();
        if from > 0 {
            // Nothing before it begins.
            keys.insert(0, Key::new(0, Arc::new(Cel::empty())));
        }
        let end = (from + at.last().copied().unwrap_or(1) - 1).min(MAX_FRAMES);
        self.canvas.add_animated_layer(&self.gpu, name, Track::new(keys, 0), fps, end);
        if !self.timeline.open {
            self.time_act(crate::timeline::Act::Show);
        }
        self.say(format!("{n} drawings at {fps} frames a second{}", c.note));
    }
}

impl crate::canvas::Canvas {
    /// A new layer with these drawings, as one undo step.
    pub(crate) fn add_animated_layer(&mut self, gpu: &crate::gpu::Gpu, name: &str, t: Track, fps: u32, end: u32) {
        self.anim_stash(gpu);
        let had = self.animated();
        let before = self.anim_state(|_| false);
        let name = self.unique_name(name);
        let i = self.add_in_slot(gpu, &name);
        let id = self.layers[i].id;
        self.layers[i].track = Some(Box::new(t));
        self.active = i;
        self.edit_mask = false;
        let a = self.anim.get_or_insert_with(Default::default);
        if had {
            a.end = a.end.max(end);
        } else {
            (a.fps, a.start, a.end, a.frame) = (fps, 0, end, 0);
        }
        self.anim_show(gpu, &mut Default::default(), 0);
        self.push_history("Import animation", vec![Op::Remove { id }, Op::Anim(before)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_counted_the_way_people_do() {
        let mut v: Vec<PathBuf> = ["walk10.png", "Walk2.png", "walk1.png", "a.png", "walk_1b.png"].iter().map(PathBuf::from).collect();
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(v.iter().map(|p| p.to_str().unwrap()).collect::<Vec<_>>(), ["a.png", "walk1.png", "Walk2.png", "walk10.png", "walk_1b.png"]);
    }

    #[test]
    fn times_become_frames() {
        assert_eq!(rate_for(&[0.1, 0.2, 0.1]), 10);
        assert_eq!(rate_for(&[0.04, 0.08]), 25);
        for n in [12, 24, 25, 30, 50, 60] {
            assert_eq!(rate_for(&[1.0 / n as f64; 5]), n);
        }
        assert_eq!((rate_for(&[0.03, 0.06]), rate_for(&[0.07])), (33, 14));
        assert_eq!(places(&[0.1, 0.2, 0.1], 10), [0, 1, 3, 4]);
        // Without times one after the other, and too short ones still show.
        assert_eq!(places(&[0.0, 0.0], 12), [0, 1, 2]);
        assert_eq!(places(&[0.001, 0.001, 1.0], 10), [0, 1, 2, 10]);
    }
}
