//! Keeps file layers up to date: a thread that sleeps until Windows reports a change in a
//! folder, and short-lived threads that read a picture. None of it exists while no layer
//! shows a file.

use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use winit::window::Window;

use crate::app::{Action, App};
use crate::canvas::Canvas;
use crate::depth::Depth;
use crate::gpu::Tex;
use crate::icc::DocProfile;
use crate::object::Contents;
use crate::source::{FileLayer, Source, Stamp, stamp};

/// A picture as a layer needs it: its colours are those of the profile it was read for.
struct Picture {
    stamp: Stamp,
    size: [u32; 2],
    px: Vec<u8>,
    depth: Depth,
    profile: DocProfile,
    note: Option<&'static str>,
}

enum Msg {
    /// A file has this version now, or is gone.
    Seen(Arc<Path>, Option<Stamp>),
    Loaded(Arc<Path>, Result<Picture, String>),
}

pub struct Files {
    watch: Option<Watch>,
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    seen: Vec<(Arc<Path>, Option<Stamp>)>,
    /// Being read right now.
    busy: Vec<Arc<Path>>,
    /// Could not be read in this version, so it is not tried again and again.
    bad: Vec<(Arc<Path>, Stamp)>,
    /// The layer waiting for its picture to be transformed.
    grab: Option<u64>,
}

/// Reads a picture for a document with `profile` and `depth`, small enough for a texture: a bigger
/// one is averaged down.
fn load(p: &Path, inner: Option<&Contents>, max: u32, profile: &DocProfile, depth: Depth) -> Result<Picture, String> {
    let (stamp, pic) = match inner {
        Some(c) => (c.stamp(), c.picture()?),
        None => (stamp(p).ok_or("the file is missing")?, crate::io::import_image(p)?),
    };
    let (w, h, note) = (pic.w, pic.h, pic.color.note);
    let px = pic.fit(depth, profile);
    let profile = profile.clone();
    let k = w.max(h).div_ceil(max);
    if k <= 1 {
        return Ok(Picture { stamp, size: [w, h], px, depth, profile, note });
    }
    let (nw, nh) = ((w / k).max(1), (h / k).max(1));
    let b = depth.bytes();
    let mut out = vec![0u8; nw as usize * nh as usize * b];
    let mut to = out.chunks_exact_mut(b);
    for y in 0..nh {
        for x in 0..nw {
            let (mut sum, mut n) = ([0f64; 4], 0.0);
            for sy in y * k..((y + 1) * k).min(h) {
                for sx in x * k..((x + 1) * k).min(w) {
                    let i = (sy as usize * w as usize + sx as usize) * b;
                    let v = depth.get(&px[i..]);
                    (0..4).for_each(|c| sum[c] += v[c] as f64);
                    n += 1.0;
                }
            }
            if let Some(to) = to.next() {
                depth.put(to, sum.map(|v| (v / n) as f32));
            }
        }
    }
    Ok(Picture { stamp, size: [nw, nh], px: out, depth, profile, note })
}

impl Files {
    /// Whether files are being watched at all.
    pub(crate) fn watches(&self) -> bool {
        self.watch.is_some()
    }

    fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { watch: None, tx, rx, seen: Vec::new(), busy: Vec::new(), bad: Vec::new(), grab: None }
    }

    fn known(&self, p: &Path) -> Option<Stamp> {
        self.seen.iter().find(|s| &*s.0 == p).and_then(|s| s.1)
    }

    fn read(&mut self, path: Arc<Path>, max: u32, canvas: &Canvas, window: &Arc<Window>) {
        if self.busy.contains(&path) {
            return;
        }
        self.busy.push(path.clone());
        let (tx, window, profile) = (self.tx.clone(), window.clone(), canvas.profile.clone());
        let depth = canvas.depth;
        // An object's file is in the document.
        let inner = canvas.file_layers().find(|(_, f)| f.path == path).and_then(|(_, f)| f.embedded.clone());
        let _ = std::thread::Builder::new().name("file layer".into()).spawn(move || {
            let r = load(&path, inner.as_deref(), max, &profile, depth);
            let _ = tx.send(Msg::Loaded(path, r));
            window.request_redraw();
        });
    }
}

impl App {
    /// Once per frame. Costs a look at the layers while none of them shows a file.
    pub(crate) fn tend_files(&mut self) {
        if self.canvas.file_layers().next().is_none() {
            self.files = None;
            return;
        }
        if self.canvas.stroke_active() || self.canvas.xform.is_some() {
            return;
        }
        let mut files = self.files.take().unwrap_or_else(|| Box::new(Files::new()));
        if self.canvas.file_layers().any(|(_, f)| f.embedded.is_none() && files.watch.as_ref().is_none_or(|w| !w.paths.contains(&f.path))) {
            let mut paths: Vec<Arc<Path>> = self.canvas.file_layers().filter(|(_, f)| f.embedded.is_none()).map(|(_, f)| f.path.clone()).collect();
            paths.sort();
            paths.dedup();
            files.watch = Some(Watch::start(paths, files.tx.clone(), self.window.clone()));
        }
        while let Ok(m) = files.rx.try_recv() {
            match m {
                Msg::Seen(p, s) => {
                    // Not about a file of the document that was open before.
                    if s.is_none() && self.canvas.file_layers().any(|(_, f)| f.path == p) {
                        self.say(format!("{} is missing. Its layer keeps the last picture; Layer, File layer finds it again", short(&p)));
                    }
                    files.seen.retain(|f| f.0 != p);
                    files.seen.push((p, s));
                }
                Msg::Loaded(p, r) => {
                    files.busy.retain(|b| *b != p);
                    if r.as_ref().is_ok_and(|pic| pic.profile != self.canvas.profile || pic.depth != self.canvas.depth) {
                        // The document's colours mean something else by now, or are finer.
                        files.read(p, self.max_texture(), &self.canvas, &self.window);
                        continue;
                    }
                    let grab = files.grab.take_if(|id| self.canvas.file_layers().any(|(i, f)| i == *id && f.path == p));
                    match r {
                        Ok(Picture { stamp: s, size: [w, h], px, .. }) => {
                            let src = Tex::layer(&self.gpu.device, "file", w, h, self.canvas.depth);
                            self.gpu.write_raw(&src.texture, 0, 0, w, h, &px);
                            drop(px);
                            if self.canvas.show_file(&mut self.gpu, &p, s, [w, h], &src) && p.is_absolute() {
                                self.say(format!("{} changed and was loaded again", short(&p)));
                            }
                            let active = self.canvas.layers.get(self.canvas.active).map(|l| l.id);
                            if let Some(id) = grab.filter(|&id| Some(id) == active) {
                                if self.canvas.begin_file_transform(&mut self.gpu, id, src) {
                                    self.say(crate::app::TRANSFORM_HELP);
                                    self.xform_began();
                                    break;
                                }
                            }
                        }
                        Err(e) => {
                            if let Some(s) = files.known(&p).or_else(|| self.inner_stamp(&p)).or_else(|| stamp(&p)) {
                                files.bad.retain(|b| b.0 != p);
                                files.bad.push((p.clone(), s));
                            }
                            self.say(format!("Could not read {}: {e}", short(&p)));
                        }
                    }
                }
            }
        }
        // What changed on disk, or was scaled or moved in from outside.
        let due: Vec<Arc<Path>> = self
            .canvas
            .file_layers()
            .filter(|(_, f)| f.embedded.as_ref().map(|c| c.stamp()).or_else(|| files.known(&f.path)).is_some_and(|s| (f.stale || f.stamp != s) && !files.bad.iter().any(|b| b.0 == f.path && b.1 == s)))
            .map(|(_, f)| f.path.clone())
            .collect();
        for p in due {
            files.read(p, self.max_texture(), &self.canvas, &self.window);
        }
        self.files = Some(files);
    }

    /// The version of the object `p` stands for.
    fn inner_stamp(&self, p: &Path) -> Option<Stamp> {
        self.canvas.file_layers().find(|(_, f)| &*f.path == p)?.1.embedded.as_ref().map(|c| c.stamp())
    }

    fn max_texture(&self) -> u32 {
        self.gpu.device.limits().max_texture_dimension_2d
    }

    /// Free transform of a file layer: starts once its picture is read.
    pub(crate) fn grab_file(&mut self) {
        let Some(Source::File(f)) = self.canvas.active_source() else { return };
        if self.canvas.active_hidden() {
            self.say("The active layer is hidden");
            return;
        }
        let (path, id) = (f.path.clone(), self.canvas.layers[self.canvas.active].id);
        let mut files = self.files.take().unwrap_or_else(|| Box::new(Files::new()));
        files.grab = Some(id);
        files.read(path, self.max_texture(), &self.canvas, &self.window);
        self.files = Some(files);
        self.say("Reading the picture...");
    }

    pub(crate) fn file_action(&mut self, a: &Action) {
        let link = match self.canvas.active_source() {
            Some(Source::File(f)) if f.embedded.is_none() => Some(f.path.clone()),
            _ => None,
        };
        let pick = || rfd::FileDialog::new().add_filter("Images", &crate::io::IMAGE_EXTS).pick_file();
        match (a, link) {
            (Action::PlaceFile, _) => {
                if let Some(p) = pick() {
                    self.place_file(&p);
                }
            }
            (_, None) => self.say("Pick a file layer first"),
            (Action::RelinkFile, Some(_)) => {
                if let Some(p) = pick() {
                    self.relink_file(&p);
                }
            }
            (Action::ReloadFile, Some(p)) => self.reload_file(p),
            (Action::OpenFile, Some(p)) => {
                self.say(format!("Opening {}. Saving it there updates the layer", short(&p)));
                crate::ui::shell_open(p.to_string_lossy().into_owned());
            }
            _ => {}
        }
    }

    fn reload_file(&mut self, p: Arc<Path>) {
        let mut files = self.files.take().unwrap_or_else(|| Box::new(Files::new()));
        files.bad.retain(|b| b.0 != p);
        for l in &mut self.canvas.layers {
            if let Some(Source::File(f)) = l.source.as_deref_mut() {
                f.stale |= f.path == p;
            }
        }
        files.read(p, self.max_texture(), &self.canvas, &self.window);
        self.files = Some(files);
    }

    /// Adds a layer that shows a file.
    pub(crate) fn place_file(&mut self, p: &Path) {
        match load(p, None, self.max_texture(), &self.canvas.profile, self.canvas.depth) {
            Ok(Picture { stamp, size, px, note, .. }) => {
                let f = FileLayer::new(p, size, stamp, [self.canvas.w, self.canvas.h]);
                self.canvas.add_file_layer(&mut self.gpu, f, &px);
                self.say(format!("{} placed. The layer follows the file{}", short(&p), crate::color::note(note)));
            }
            Err(e) => self.say(format!("Could not place the file: {e}")),
        }
    }

    pub(crate) fn relink_file(&mut self, p: &Path) {
        match load(p, None, self.max_texture(), &self.canvas.profile, self.canvas.depth) {
            Ok(Picture { stamp, size, px, .. }) => self.canvas.relink(&mut self.gpu, p, stamp, size, &px),
            Err(e) => self.say(format!("Could not read the file: {e}")),
        }
    }

    /// The file layer entries of the Layer menu.
    pub(crate) fn file_menu(&mut self, ui: &mut egui::Ui) {
        self.object_menu(ui);
        if !matches!(self.canvas.active_source(), Some(Source::File(f)) if f.embedded.is_none()) {
            return;
        }
        ui.menu_button("File layer", |ui| {
            self.item(ui, "Open the file", "", Action::OpenFile);
            self.item(ui, "Load again", "", Action::ReloadFile);
            self.item(ui, "Choose another file...", "", Action::RelinkFile);
        });
    }
}

/// The file's name for the status bar: the whole path would push the rest of the
/// message out of sight.
fn short(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// Points sources of an opened document at files that moved along with it.
pub fn find_files(doc: &mut crate::io::DocData, at: &Path) {
    let Some(dir) = at.parent() else { return };
    for l in &mut doc.layers {
        if let Some(s) = &mut l.extra.source {
            s.find_from(dir);
        }
    }
    if let Some(s) = doc.extra.anim.as_mut().and_then(|a| a.doc.more.sound.as_mut()) {
        s.find(at);
    }
}

/// Watches the folders of some files until it is dropped.
struct Watch {
    paths: Vec<Arc<Path>>,
    #[cfg(windows)]
    stop: Arc<win::Event>,
}

impl Watch {
    fn start(paths: Vec<Arc<Path>>, tx: mpsc::Sender<Msg>, window: Arc<Window>) -> Self {
        #[cfg(windows)]
        let stop = Arc::new(win::Event::new());
        #[cfg(windows)]
        let on = stop.clone();
        let files = paths.clone();
        let _ = std::thread::Builder::new().name("watch files".into()).stack_size(128 * 1024).spawn(move || {
            let mut seen: Vec<Option<Stamp>> = files.iter().map(|p| stamp(p)).collect();
            for (p, s) in files.iter().zip(&seen) {
                let _ = tx.send(Msg::Seen(p.clone(), *s));
            }
            window.request_redraw();
            let mut dirs: Vec<PathBuf> = files.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
            dirs.sort();
            dirs.dedup();
            #[cfg(windows)]
            win::wait(&dirs, &on, || {
                for (p, old) in files.iter().zip(&mut seen) {
                    let s = stamp(p);
                    if s != *old {
                        *old = s;
                        let _ = tx.send(Msg::Seen(p.clone(), s));
                        window.request_redraw();
                    }
                }
            });
        });
        Self {
            paths,
            #[cfg(windows)]
            stop,
        }
    }
}

#[cfg(windows)]
impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.set();
    }
}

#[cfg(windows)]
mod win {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects};

    /// Tells the thread to stop.
    pub struct Event(HANDLE);

    // The handle stays valid until the last owner is gone, and may be used from any thread.
    unsafe impl Send for Event {}
    unsafe impl Sync for Event {}

    impl Event {
        pub fn new() -> Self {
            Self(unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) })
        }
        pub fn set(&self) {
            unsafe { SetEvent(self.0) };
        }
    }

    impl Drop for Event {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Sleeps until something changes in `dirs`, and calls `changed` once it is quiet
    /// again (a program may write a file in many small steps). Returns when stopped.
    pub fn wait(dirs: &[PathBuf], stop: &Event, mut changed: impl FnMut()) {
        use std::os::windows::ffi::OsStrExt;
        let mut on = vec![stop.0];
        // Windows waits for at most 64 things at once.
        for d in dirs.iter().take(63) {
            let wide: Vec<u16> = d.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
            let what = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE;
            let h = unsafe { FindFirstChangeNotificationW(wide.as_ptr(), 0, what) };
            if h != INVALID_HANDLE_VALUE {
                on.push(h);
            }
        }
        // Something may have changed before the folders were watched.
        changed();
        // Since when changes keep coming; a folder that never rests is looked at anyway.
        let mut since: Option<Instant> = None;
        loop {
            let quiet = if since.is_some() { 150 } else { INFINITE };
            let r = unsafe { WaitForMultipleObjects(on.len() as u32, on.as_ptr(), 0, quiet) };
            if r == WAIT_OBJECT_0 || r == WAIT_FAILED {
                break;
            }
            if r != WAIT_TIMEOUT {
                let k = (r - WAIT_OBJECT_0) as usize;
                if k >= on.len() || unsafe { FindNextChangeNotification(on[k]) } == 0 {
                    break;
                }
            }
            let t = *since.get_or_insert_with(Instant::now);
            if r == WAIT_TIMEOUT || t.elapsed() > Duration::from_secs(1) {
                since = None;
                changed();
            }
        }
        for h in &on[1..] {
            unsafe { FindCloseChangeNotification(*h) };
        }
    }
}
