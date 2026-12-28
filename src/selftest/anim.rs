//! Self test checks for the animation timeline. `--part 6` runs only these.

use std::path::Path;
use std::time::Instant;

use crate::anim::Cmd;
use crate::app::{Action, App, Tool};
use crate::timeline::Act;

/// What the whole animation looks like: frame, range and a checksum of every frame.
pub(super) type Look = (u32, u32, u32, Vec<u32>);

/// Processor time this thread has used, in ms. Other programs do not add to it.
#[cfg(windows)]
pub(super) fn thread_ms() -> f32 {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut t = [FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }; 4];
    let [a, b, kernel, user] = &mut t;
    // SAFETY: a handle to this thread and four places to write to.
    unsafe { GetThreadTimes(GetCurrentThread(), a, b, kernel, user) };
    t[2..].iter().map(|t| ((t.dwHighDateTime as u64) << 32 | t.dwLowDateTime as u64) as f32 / 1e4).sum()
}

#[cfg(not(windows))]
pub(super) fn thread_ms() -> f32 {
    0.0
}

impl App {
    pub(super) fn animation(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.anim_steps(r, check);
        self.anim_document(r, check);
        self.onion_skin(dir, r, check);
        self.anim_files(dir, r, check);
        self.anim_colors(dir, r, check);
        self.anim_styles(dir, r, check);
        self.anim_kinds(dir, r, check);
        self.anim_play(dir, r, check);
        self.anim_ui(dir, r, check);
        self.stop_playing();
        self.timeline.open = false;
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        self.tool = Tool::Brush;
        self.test_frame();
        self.fit_view();
    }

    pub(super) fn time(&mut self, a: Act) {
        self.actions.push(Action::Time(a));
        self.test_frame();
    }

    pub(super) fn cmd(&mut self, c: Cmd) {
        self.time(Act::Cmd(c));
    }

    /// Checksum of the picture as it is now.
    pub(super) fn picture(&mut self) -> u32 {
        crc32fast::hash(&self.canvas.read_composite(&mut self.gpu))
    }

    /// Goes through every frame and back to the one shown.
    pub(super) fn look(&mut self) -> Look {
        let Some(a) = self.canvas.anim.as_deref().cloned() else { return (0, 0, 0, vec![self.picture()]) };
        let mut all = Vec::new();
        for f in 0..=a.end {
            self.canvas.anim_goto(&self.gpu, f);
            all.push(self.picture());
        }
        self.canvas.anim_goto(&self.gpu, a.frame);
        (a.frame, a.start, a.end, all)
    }

    fn starts(&self) -> Vec<u32> {
        self.canvas.active_layer().and_then(|l| l.track.as_ref()).map(|t| t.keys.iter().map(|k| k.at).collect()).unwrap_or_default()
    }

    /// Paints a square in its own place and colour.
    pub(super) fn mark(&mut self, n: u32) {
        let x = (n % 7) as f32 * 32.0 + 8.0;
        let y = (n / 7) as f32 * 32.0 + 8.0;
        self.fill_rect([x, y], [x + 24.0, y + 24.0], [0.9 - n as f32 * 0.05, 0.1 + n as f32 * 0.05, 0.4]);
    }

    /// Every command, painting in between, then back and forth through the history.
    fn anim_steps(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let mut log: Vec<(usize, Look)> = Vec::new();
        let mut note = |app: &mut App| {
            let l = app.look();
            log.push((app.canvas.undo.len(), l));
        };
        self.mark(0);
        note(self);
        let still = !self.canvas.animated() && self.canvas.anim.is_none();
        self.time(Act::Step(true));
        check(r, still && self.canvas.anim.is_none() && self.canvas.anim_bytes() == 0, "animation: a picture without frames has no timeline and the frame keys leave it alone");

        self.cmd(Cmd::New);
        let blank = self.layer_px(20, 20)[3] == 0;
        note(self);
        self.mark(1);
        note(self);
        self.cmd(Cmd::Duplicate);
        note(self);
        self.mark(2);
        note(self);
        let shown = |app: &mut App| [20, 52, 84].map(|x| app.layer_px(x, 20)[3] == 255);
        let at2 = shown(self);
        self.time(Act::Goto(0));
        let at0 = shown(self);
        self.time(Act::Goto(1));
        let at1 = shown(self);
        check(
            r,
            blank && self.starts() == [0, 1, 2] && at0 == [true, false, false] && at1 == [false, true, false] && at2 == [false, true, true],
            &format!("animation: a new frame is empty, a duplicate starts as a copy, each keeps its own paint ({at0:?} {at1:?} {at2:?})"),
        );

        self.cmd(Cmd::Hold(true));
        self.cmd(Cmd::Hold(true));
        let held = (self.starts(), self.canvas.anim.as_ref().map(|a| a.end));
        note(self);
        self.time(Act::Goto(3));
        let same = shown(self) == at1;
        self.cmd(Cmd::New);
        let split = self.starts();
        self.mark(3);
        note(self);
        check(
            r,
            held == (vec![0, 1, 4], Some(4)) && same && split == [0, 1, 3, 4],
            &format!("animation: holding a frame moves the later ones, a new frame lands on the held frame shown ({held:?}, {split:?})"),
        );
        self.cmd(Cmd::Swap(false));
        note(self);
        let swapped = self.starts();
        self.cmd(Cmd::Move(0, 7));
        note(self);
        let moved = (self.starts(), self.canvas.anim.as_ref().map(|a| (a.frame, a.end)));
        self.cmd(Cmd::SetHold(3));
        note(self);
        self.cmd(Cmd::Range(1, 5));
        self.cmd(Cmd::Fps(24));
        note(self);
        self.time(Act::Goto(1));
        self.cmd(Cmd::Delete);
        note(self);
        check(r, swapped == [0, 1, 2, 4] && moved.1 == Some((7, 7)) && moved.0.last() == Some(&7), &format!("animation: frames trade places and move ({swapped:?}, {moved:?})"));
        self.cmd(Cmd::Animate);
        let stopped = self.canvas.anim.is_none();
        note(self);

        // Back step by step, then forward again: every frame has to look as it did.
        let mut bad = Vec::new();
        for (n, l) in log.iter().rev() {
            while self.canvas.undo.len() > *n {
                self.actions.push(Action::Undo);
                self.test_frame();
            }
            let now = self.look();
            if now.3 != l.3 || (now.1, now.2) != (l.1, l.2) {
                bad.push(format!("undo to {n}: {now:x?} instead of {l:x?}"));
            }
        }
        for (n, l) in &log {
            while self.canvas.undo.len() < *n {
                self.actions.push(Action::Redo);
                self.test_frame();
            }
            let now = self.look();
            if now.3 != l.3 || (now.1, now.2) != (l.1, l.2) {
                bad.push(format!("redo to {n}: {now:x?} instead of {l:x?}"));
            }
        }
        check(r, stopped && bad.is_empty(), &format!("animation: {} steps back and forward give every frame back ({bad:?})", log.len()));
    }

    /// Steps on the whole document reach the drawings that are not shown.
    fn anim_document(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.mark(0);
        for n in 1..4 {
            self.cmd(Cmd::New);
            self.mark(n);
        }
        let before = self.look();
        let mut bad = Vec::new();
        for (name, a) in [("turn", Action::Reorient(1)), ("mirror", Action::Reorient(4))] {
            self.actions.push(a);
            self.test_frame();
            let turned = self.look();
            // Every frame changed, and each still shows its own picture.
            let mut own = turned.3.clone();
            own.sort_unstable();
            own.dedup();
            if own.len() != 4 || turned.3.iter().zip(&before.3).any(|(a, b)| a == b) {
                bad.push(name);
            }
            self.actions.push(Action::Undo);
            self.test_frame();
            if self.look() != before {
                bad.push(name);
            }
        }
        check(r, bad.is_empty(), &format!("animation: turning and mirroring the picture take every frame along, undo restores ({bad:?})"));

        // A second animated layer keeps its own drawings on the shared timeline.
        self.actions.push(Action::DuplicateLayer);
        self.test_frame();
        let copy = self.starts();
        self.time(Act::Goto(1));
        self.mark(9);
        let (own, below) = (self.layer_px(2 * 32 + 20, 52)[3], self.canvas.active - 1);
        self.canvas.active = below;
        let other = self.layer_px(2 * 32 + 20, 52)[3];
        self.canvas.active = below + 1;
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let refused = self.canvas.layers.iter().filter(|l| l.track.is_some()).count() == 2;
        check(r, copy == [0, 1, 2, 3] && own == 255 && other == 0 && refused, &format!("animation: a copied layer has frames of its own ({copy:?}, {own}/{other}), merging down is refused"));
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        let gone = self.look() == (1, before.1, before.2, before.3.clone());
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.canvas.layers.iter().filter(|l| l.track.is_some()).count() == 2 && self.starts() == copy;
        check(r, gone && back, &format!("animation: deleting an animated layer and undoing it keeps its frames ({gone}, {back})"));
    }

    /// Colour on screen, onion skins included.
    pub(super) fn seen_px(&mut self, x: u32, y: u32) -> [u8; 4] {
        self.test_frame();
        let t = self.canvas.final_tex();
        self.gpu.read_rgba(&t.texture, x, y, 1, 1).try_into().unwrap_or_default()
    }

    /// Neighbouring drawings show tinted, but never get into the picture itself.
    fn onion_skin(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fit_view();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.mark(0);
        for n in 1..5 {
            self.cmd(Cmd::New);
            self.mark(n);
        }
        self.time(Act::Goto(2));
        let plain = self.picture();
        let steps = self.canvas.undo.len();
        // Squares of the drawings 1 to 5, on the third one.
        let row = |app: &mut App| [20, 52, 84, 116, 148].map(|x| app.seen_px(x, 20));
        let off = row(self);
        let mut o = crate::onion::Onion { count: [2, 1], opacity: 50, tint: [[255, 0, 0], [0, 0, 255], [0, 255, 0]], ..Default::default() };
        self.time(Act::Skins(o));
        self.time(Act::Onion);
        let on = row(self);
        let white = [255u8; 4];
        let red = |p: [u8; 4]| p[0] as i32 - p[2] as i32;
        check(
            r,
            off[0] == white && off[1] == white && on[2] == off[2] && red(on[1]) > red(on[0]) && red(on[0]) > 20 && red(on[3]) < -40 && on[4] == white,
            &format!("onion skin: two drawings before in red, the further one fainter, one after in blue ({on:?})"),
        );
        let picked = self.comp_px(52, 20);
        let same = self.picture() == plain && picked == white && row(self) == on;
        check(r, same && self.canvas.undo.len() == steps, &format!("onion skin: export and colour picker see only the picture ({picked:?}), no history step"));
        let _ = self.shot(&dir.join("onion.png"));
        // Goes along with the frame, the undo history and a second layer without skins.
        self.time(Act::Goto(3));
        let next = row(self);
        self.time(Act::Goto(2));
        o.count = [1, 0];
        self.time(Act::Skins(o));
        let fewer = row(self);
        self.cmd(Cmd::Delete);
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = row(self) == fewer;
        let bytes = self.canvas.skins.bytes();
        self.time(Act::Play);
        let playing = (self.playing(), self.canvas.skins.bytes());
        self.time(Act::Play);
        self.time(Act::Goto(2));
        let again = row(self) == fewer;
        self.time(Act::Onion);
        let gone = row(self) == off && self.canvas.skins.bytes() == 0;
        check(
            r,
            red(next[2]) > 20 && next[0] == white && fewer[0] == white && fewer[3] == white && back && bytes > 0 && playing == (true, 0) && again && gone,
            &format!("onion skin: follows the frame and undo ({back}), rests while playing ({playing:?}), {} KB while on, nothing when off ({gone})", bytes / 1024),
        );
    }

    pub(super) fn wait_export(&mut self) -> String {
        let t0 = Instant::now();
        self.status.clear();
        while !self.status.starts_with("Export") && t0.elapsed().as_secs() < 30 {
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        self.status.clone()
    }

    /// Saving, opening and the three kinds of export.
    fn anim_files(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::frames::Kind;
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        // The paper goes, so frames have see-through parts.
        self.canvas.layers[0].visible = false;
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.mark(0);
        for n in 1..4 {
            self.cmd(Cmd::New);
            self.mark(n);
        }
        self.cmd(Cmd::Duplicate);
        self.cmd(Cmd::SetHold(3));
        self.time(Act::Goto(1));
        self.cmd(Cmd::Hold(true));
        self.cmd(Cmd::Fps(10));
        self.time(Act::Onion);
        // Painted after the last frame change: only in the layer so far.
        self.mark(8);
        let before = self.look();
        let doc = self.canvas.anim.as_deref().cloned();
        let path = dir.join("anim.fude");
        let data = self.collect_doc();
        let saved = crate::io::save_fude(&path, &data);
        drop(data);
        self.new_document(64, 64, None);
        self.test_frame();
        let bare = self.canvas.anim.is_none();
        self.open_path(path.clone());
        self.test_frame();
        let same = self.look() == before && self.canvas.anim.as_deref().cloned() == doc;
        let onion = self.canvas.layers.iter().any(|l| l.track.as_ref().is_some_and(|t| t.onion));
        check(
            r,
            saved.is_ok() && bare && same && onion && self.canvas.undo.is_empty(),
            &format!("animation: a .fude file keeps every frame, holds, range, rate and onion skin ({} KB, {saved:?}, {same}, {onion})", std::fs::metadata(&path).map_or(0, |m| m.len() / 1024)),
        );

        // Every timeline frame as pictures to compare the exports with.
        let end = self.canvas.anim.as_ref().map_or(0, |a| a.end);
        let mut wanted = Vec::new();
        for f in 0..=end {
            self.canvas.anim_goto(&self.gpu, f);
            let mut px = self.canvas.read_composite(&mut self.gpu);
            crate::io::unpremultiply(&mut px);
            wanted.push(px);
        }
        self.canvas.anim_goto(&self.gpu, 2);
        let _ = std::fs::remove_dir_all(dir.join("walk"));
        self.start_export(dir.join("walk.png"), Kind::Png, 100, None);
        let said = self.wait_export();
        let files = std::fs::read_dir(dir.join("walk")).map_or(0, |d| d.count());
        let good = wanted.iter().enumerate().filter(|(k, w)| image::open(dir.join(format!("walk/walk_{:04}.png", k + 1))).is_ok_and(|i| i.into_rgba8().as_raw() == *w)).count();
        let back = self.canvas.anim.as_ref().map(|a| a.frame) == Some(2) && self.canvas.undo.is_empty();
        check(
            r,
            said.starts_with("Exported") && files == wanted.len() && good == files && back && !self.exporting() && matches!(self.dialog, crate::app::Dialog::None),
            &format!("animation: PNG sequence has every timeline frame, held ones too ({good} of {} right), the frame shown stays ({back})", wanted.len()),
        );
        self.start_export(dir.join("walk.gif"), Kind::Gif, 100, None);
        let gif = self.wait_export();
        self.start_export(dir.join("walk-apng.png"), Kind::Apng, 50, None);
        let apng = self.wait_export();
        let g = std::fs::read(dir.join("walk.gif")).unwrap_or_default();
        let a = std::fs::read(dir.join("walk-apng.png")).unwrap_or_default();
        let first = image::load_from_memory(&a).map(|i| (i.width(), i.height())).ok();
        check(
            r,
            gif.starts_with("Exported") && apng.starts_with("Exported") && g.starts_with(b"GIF89a") && g.last() == Some(&0x3B) && a.windows(4).any(|w| w == b"acTL") && first == Some((128, 96)),
            &format!("animation: GIF ({} bytes) and animated PNG at half size ({} bytes, {first:?}) are written", g.len(), a.len()),
        );
        // Esc in the middle.
        self.start_export(dir.join("cancelled.gif"), Kind::Gif, 100, None);
        self.test_frame();
        let running = self.exporting();
        let _ = self.shot(&dir.join("export-running.png"));
        self.dialog = crate::app::Dialog::None;
        let said = self.wait_export();
        let clean = !dir.join("cancelled.gif").exists() && !dir.join("cancelled.tmp-save").exists();
        check(r, running && said == "Export cancelled" && clean && !self.exporting(), &format!("animation: closing the window cancels the export and leaves no file ({said})"));
        self.export_dialog();
        for _ in 0..15 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("export-dialog.png"));
        self.dialog = crate::app::Dialog::None;
        self.test_frame();
    }

    /// The picture of every frame, straight colours.
    pub(super) fn frames_seen(&mut self) -> Vec<Vec<u8>> {
        let Some(a) = self.canvas.anim.as_deref().cloned() else { return Vec::new() };
        let all = (0..=a.end)
            .map(|f| {
                self.canvas.anim_goto(&self.gpu, f);
                let mut px = self.canvas.read_composite(&mut self.gpu);
                crate::io::unpremultiply(&mut px);
                px
            })
            .collect();
        self.canvas.anim_goto(&self.gpu, a.frame);
        all
    }

    /// Converting to a colour profile reaches every drawing, and exports say what their
    /// colours mean.
    fn anim_colors(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::frames::Kind;
        use crate::icc::{self, Intent};
        self.new_document(256, 192, None);
        self.test_frame();
        for n in 0..5 {
            if n > 0 {
                self.cmd(Cmd::New);
            }
            // The fourth drawing stays empty.
            if n != 3 {
                self.mark(n);
            }
        }
        self.cmd(Cmd::Duplicate);
        self.time(Act::Goto(2));
        let before = self.frames_seen();
        let adobe = icc::builtin(2);
        let mut want = before.clone();
        for px in &mut want {
            let _ = icc::convert_straight(px, &None, &adobe);
        }
        let ok = self.canvas.convert_profile(&mut self.gpu, adobe.clone(), Intent::Relative, true).is_ok();
        self.test_frame();
        let off = |a: &[Vec<u8>], b: &[Vec<u8>]| a.iter().flatten().zip(b.iter().flatten()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(255);
        let after = self.frames_seen();
        let (diff, moved) = (off(&after, &want), off(&after, &before));
        self.act(Action::Undo);
        let undone = self.frames_seen() == before && self.canvas.profile.is_none();
        self.act(Action::Redo);
        let redone = self.frames_seen() == after && self.canvas.profile == adobe;
        check(
            r,
            ok && diff <= 1 && moved > 5 && undone && redone,
            &format!("animation: converting to a colour profile converts every drawing, in one step (off by {diff}, changed by {moved}, undo {undone}, redo {redone})"),
        );
        let _ = std::fs::remove_dir_all(dir.join("adobe"));
        self.start_export(dir.join("adobe.png"), Kind::Png, 100, None);
        self.wait_export();
        self.start_export(dir.join("adobe-apng.png"), Kind::Apng, 100, None);
        self.wait_export();
        self.start_export(dir.join("adobe.gif"), Kind::Gif, 100, None);
        self.wait_export();
        let mut good = 0;
        for (n, w) in after.iter().enumerate() {
            let p = dir.join(format!("adobe/adobe_{:04}.png", n + 1));
            let says = crate::io::import_image(&p).is_ok_and(|i| i.color.profile == adobe);
            good += (says && image::open(&p).is_ok_and(|i| i.into_rgba8().as_raw() == w)) as usize;
        }
        let film = crate::io::import_image(&dir.join("adobe-apng.png")).is_ok_and(|i| i.color.profile == adobe);
        // The first square's colour, as sRGB again, stands in the GIF's colour table.
        let at = (20 * 256 + 20) * 4;
        let gif = std::fs::read(dir.join("adobe.gif")).unwrap_or_default();
        let has = |c: &[u8]| gif.windows(3).any(|w| w.iter().zip(c).all(|(a, b)| a.abs_diff(*b) <= 2));
        let table = has(&before[0][at..at + 3]);
        check(
            r,
            good == after.len() && film && table,
            &format!("animation: exports carry the colour profile ({good} of {} PNG files, animated PNG {film}), a GIF is turned into sRGB ({table})", after.len()),
        );
    }

    /// Layer styles, masks and adjustment layers follow the frames.
    /// Fill, file and shape layers have no frames of their own, but stand still between
    /// animated layers and can be turned into pixels that do.
    fn anim_kinds(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::fill::Fill;
        use crate::vector::{Path as Shape, Vector};
        let file = dir.join("still.png");
        let _ = image::save_buffer(&file, &[90u8, 160, 30, 255].repeat(64 * 64), 64, 64, image::ExtendedColorType::Rgba8);
        let mut bad = Vec::new();
        for kind in ["fill", "file", "shape"] {
            self.new_document(256, 192, Some([1.0; 3]));
            self.test_frame();
            match kind {
                "fill" => self.canvas.add_fill(&self.gpu, Fill::Color([0.2, 0.4, 0.6])),
                "file" => self.place_file(&file),
                _ => {
                    let v = Vector { paths: vec![Shape::rect([60.0, 60.0], [200.0, 150.0])], fill_on: true, fill: [0.6, 0.2, 0.3], ..Default::default() };
                    self.canvas.add_vector(&self.gpu, v);
                }
            }
            self.test_frame();
            let still = self.canvas.active;
            let steps = self.canvas.undo.len();
            for c in [Cmd::Animate, Cmd::New, Cmd::Duplicate] {
                self.status.clear();
                self.cmd(c);
                if !self.status.contains("Rasterize") || self.canvas.anim.is_some() || self.canvas.undo.len() != steps {
                    bad.push(format!("{kind}: {c:?} says {:?}", self.status));
                }
            }
            // An animated layer above that shows only where the still one is.
            let base = self.comp_px(128, 96);
            self.act(Action::NewLayer);
            self.fill_rect([100.0, 0.0], [160.0, 192.0], [0.0; 3]);
            self.cmd(Cmd::New);
            self.act(Action::ToggleClip);
            let seen = [0, 1].map(|f| {
                self.canvas.anim_goto(&self.gpu, f);
                (self.comp_px(128, 96), self.comp_px(128, 4))
            });
            let outside = if kind == "fill" { [0, 0, 0, 255] } else { [255; 4] };
            if seen[0] != ([0, 0, 0, 255], outside) || seen[1].0 != base {
                bad.push(format!("{kind}: frames show {seen:?}, {base:?} below"));
            }
            // As pixels it can have frames.
            self.canvas.active = still;
            self.act(Action::RasterizeLayer);
            self.cmd(Cmd::New);
            let framed = self.canvas.active_layer().is_some_and(|l| l.track.is_some());
            let at = self.canvas.anim.as_ref().map_or(0, |a| a.frame);
            let empty = self.layer_px(128, 96)[3] == 0;
            self.canvas.anim_goto(&self.gpu, 0);
            if !framed || at == 0 || !empty || self.layer_px(128, 96)[3] != 255 {
                bad.push(format!("{kind}: rasterized frames {framed} {at} {empty}"));
            }
        }
        check(r, bad.is_empty(), &format!("animation: fill, file and shape layers stand still, say so, carry clipped frames and get frames once rasterized ({bad:?})"));
        // Turning a style into pixels would reach only the drawing shown.
        self.canvas.apply_style(Some(crate::style::Style { on: true, ..Default::default() }), "Layer style");
        let mut s = crate::style::Style::default();
        s.fx[crate::style::STROKE].on = true;
        self.canvas.apply_style(Some(s), "Layer style");
        self.status.clear();
        self.act(Action::RasterizeStyle);
        let kept = self.canvas.active_style().is_some() && self.status.contains("Stop animating");
        check(r, kept, &format!("animation: a style on an animated layer is not turned into pixels of one frame ({})", self.status));
    }

    fn anim_styles(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::anim::Ready;
        use crate::style;
        self.new_document(256, 192, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fit_view();
        self.act(Action::NewLayer);
        for n in 0..6 {
            if n > 0 {
                self.cmd(Cmd::New);
            }
            if n != 4 {
                self.mark(n * 3);
                self.mark(n * 3 + 8);
            }
        }
        let mut s = style::Style::default();
        for k in 0..style::COUNT {
            s.fx[k].on = true;
            s.fx[k].size = s.fx[k].size.clamp(3.0, 9.0);
        }
        s.fx[style::OVERLAY].opacity = 0.4;
        self.canvas.apply_style(Some(s), "Layer style");
        let animated = self.canvas.active;
        self.canvas.add_adjust(&self.gpu, crate::adjust::Adjust::HueSat([70.0, 20.0, 0.0]));
        self.canvas.add_adjust(&self.gpu, crate::adjust::Adjust::Posterize(9.0));
        self.act(Action::ToggleClip);
        self.canvas.active = animated;
        let window = |app: &mut App| {
            let t = app.test_frame();
            let q = app.canvas_rect.get();
            let k = app.ctx.pixels_per_point();
            let v = [q.min.x, q.min.y, q.width(), q.height()].map(|v| (v * k) as u32);
            app.gpu.read_rgba(&t.texture, v[0] + 30, v[1] + 30, v[2] - 60, v[3] - 60)
        };
        // Everything made again from nothing.
        let anew = |app: &mut App| {
            for l in &mut app.canvas.layers {
                l.style.iter_mut().for_each(|s| s.free());
            }
            app.canvas.mark_all_dirty();
        };
        for masked in [false, true] {
            if masked {
                self.apply_selection(crate::raster::ellipse_poly([10.0, 5.0], [200.0, 150.0]), crate::raster::SelMode::Replace);
                self.act(Action::AddMask);
                self.act(Action::Deselect);
            }
            let end = self.canvas.anim.as_ref().map_or(0, |a| a.end);
            let mut want = Vec::new();
            for f in 0..=end {
                self.canvas.anim_goto(&self.gpu, f);
                anew(self);
                want.push(self.canvas.read_composite(&mut self.gpu));
            }
            // Out of order, back and forth, without starting over.
            let wrong = [0, 4, 1, 5, 3, 2, 4, 0].into_iter().filter(|&f| {
                self.canvas.anim_goto(&self.gpu, f);
                self.canvas.read_composite(&mut self.gpu) != want[f as usize]
            });
            let wrong: Vec<u32> = wrong.collect();
            // As playback shows them, in the window.
            self.canvas.anim_goto(&self.gpu, 0);
            for _ in 0..20 {
                self.test_frame();
            }
            let mut ready = Ready::default();
            let mut played = Vec::new();
            for f in (1..=end).chain(0..=end) {
                while self.canvas.play_prepare(&self.gpu, &mut ready) {}
                self.canvas.play_show(&self.gpu, f, &mut ready);
                let a = window(self);
                anew(self);
                if a != window(self) {
                    played.push(f);
                }
            }
            let differ = want.windows(2).all(|w| w[0] != w[1]);
            check(
                r,
                wrong.is_empty() && played.is_empty() && differ,
                &format!("animation: layer style{} and adjustment layers follow every frame, stepping and playing (wrong {wrong:?}, {played:?}, all different {differ})", if masked { ", mask" } else { "" }),
            );
            let name = if masked { "styled-mask" } else { "styled" };
            let _ = std::fs::remove_dir_all(dir.join(name));
            self.start_export(dir.join(format!("{name}.png")), crate::frames::Kind::Png, 100, None);
            self.wait_export();
            let good = want.iter_mut().enumerate().filter_map(|(n, w)| {
                crate::io::unpremultiply(w);
                image::open(dir.join(format!("{name}/{name}_{:04}.png", n + 1))).ok().filter(|i| i.to_rgba8().as_raw() == w)
            });
            let good = good.count();
            check(r, good == want.len(), &format!("animation: exported with style{} and adjustment layers ({good} of {} frames right)", if masked { ", mask" } else { "" }, want.len()));
        }
        let _ = self.shot(&dir.join("anim-styled.png"));
        self.canvas.anim_goto(&self.gpu, 0);
        let hist = |app: &mut App| (app.histogram_of(), app.histogram_now());
        let first = hist(self);
        self.time(Act::Goto(2));
        let other = hist(self);
        self.time(Act::Goto(0));
        let back = hist(self);
        check(r, first.0 != other.0 && first.1 != other.1 && first.0 == back.0 && first.1 == back.1, "animation: the histogram belongs to the frame shown");
    }

    /// Playback on a large canvas: the right frames at the right time, within its memory.
    fn anim_play(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.new_document(2400, 1500, Some([0.97, 0.95, 0.9]));
        self.test_frame();
        self.fit_view();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.tool = Tool::Brush;
        self.brush = self.brushes[0].clone();
        self.set_color([0.1, 0.2, 0.5]);
        self.brush.size = 40.0;
        const N: u32 = 12;
        for f in 0..N {
            if f > 0 {
                self.cmd(Cmd::New);
            }
            self.test_stroke(300.0 + f as f32 * 70.0, 300.0 + f as f32 * 40.0, 1500.0 + f as f32 * 40.0, 120.0);
        }
        self.canvas.anim_stash(&self.gpu);
        let packed = self.canvas.anim_bytes();
        let raw = N as u64 * 2400 * 1500 * 4;
        check(r, packed < raw / 20, &format!("animation: {N} drawings on 2400 x 1500 take {} KB packed, {} MB as pixels", packed / 1024, raw / 1024 / 1024));
        let t0 = Instant::now();
        for f in 0..N {
            self.canvas.anim_goto(&self.gpu, f);
        }
        let step = t0.elapsed().as_secs_f32() * 1000.0 / N as f32;
        check(r, step < 100.0, &format!("animation: going to another frame takes {step:.1} ms"));

        let reference = self.look().3;
        let rev = self.canvas.revision;
        self.time(Act::First);
        self.cmd(Cmd::Fps(24));
        let said = self.status_text().starts_with("Frame ");
        self.time(Act::Play);
        let quiet = self.status_text().is_empty();
        let (t0, mut seen, mut most, mut wrong, mut due) = (Instant::now(), Vec::new(), 0, 0, 0);
        let mut slow = std::time::Duration::ZERO;
        let (mut rounds, mut idle, cpu) = (0, 0.0, thread_ms());
        while t0.elapsed() - slow < std::time::Duration::from_millis(1500) {
            self.test_frame();
            rounds += 1;
            let f = self.canvas.anim.as_ref().map_or(0, |a| a.frame);
            if seen.last() != Some(&f) {
                seen.push(f);
                // Now and then the picture is read back; that takes longer than a frame and
                // is not playback, so its time is left out.
                if seen.len() % 7 == 0 {
                    let t = (Instant::now(), thread_ms());
                    wrong += (self.picture() != reference[f as usize]) as u32;
                    slow += t.0.elapsed();
                    idle += thread_ms() - t.1;
                }
            }
            if let Some(t) = self.play_due() {
                due += 1;
                most = most.max(self.play_bytes());
                std::thread::sleep(t.saturating_duration_since(Instant::now()));
            }
        }
        let looped = seen.windows(2).any(|w| w[1] < w[0]);
        // 36 frames are due in this time. When other programs take the machine, frames have to
        // be left out: then every round still has to show a new one, for little work.
        let each = (thread_ms() - cpu - idle) / rounds as f32;
        let steady = seen.len() >= 30 || (seen.len() * 10 >= rounds * 8 && each < 12.0);
        check(
            r,
            self.playing() && looped && wrong == 0 && steady && each < 25.0 && due > 0 && most <= 64 << 20 && self.canvas.revision >= rev,
            &format!("animation: playback at 24 a second shows {} frames in 1.5 s, {each:.1} ms of work each, loops, right pictures ({wrong} wrong), at most {} MB of textures", seen.len(), most >> 20),
        );
        let _ = self.shot(&dir.join("timeline-playing.png"));
        // A pen press stops it.
        self.pointer_down(self.pen([200.0, 200.0], 0.5));
        let p = self.pen([210.0, 200.0], 0.1);
        self.pointer_up(p);
        let stopped = !self.playing() && self.play_due().is_none();
        self.actions.push(Action::Undo);
        self.test_frame();
        self.time(Act::Loop);
        self.time(Act::Last);
        self.time(Act::Play);
        let t0 = Instant::now();
        while self.playing() && t0.elapsed().as_secs() < 3 {
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let at = self.canvas.anim.as_ref().map(|a| a.frame);
        let same = self.look().3 == reference;
        let end_said = self.status_text() == format!("Frame {N} of {N}");
        check(r, said && quiet && end_said, &format!("animation: the status bar drops the last frame message while playing and names the frame it ends on ({:?})", self.status_text()));
        check(r, stopped && !self.playing() && at == Some(N - 1) && same, &format!("animation: a pen press stops playback; without loop it plays once and ends on the last frame ({at:?}), drawings unchanged ({same})"));
        self.time(Act::Loop);
    }

    /// The timeline itself: scrubbing, dragging, keys and quiet when idle.
    fn anim_ui(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.timeline.open = false;
        for _ in 0..3 {
            self.test_frame();
        }
        let tall = self.canvas_all.get().height();
        self.time(Act::Show);
        self.time(Act::First);
        for _ in 0..30 {
            self.test_frame();
        }
        let lost = tall - self.canvas_all.get().height();
        let Some(area) = self.ui.area_rects.iter().find(|a| a.0 == crate::ui::AREA_TIMELINE).map(|a| a.1) else {
            check(r, false, "animation: the timeline shows");
            return;
        };
        let _ = self.shot(&dir.join("timeline.png"));
        self.test_frame();
        let why: Vec<String> = self.ctx.repaint_causes().iter().map(|c| c.to_string()).filter(|c| !c.contains("text_selection")).collect();
        let quiet = !self.ctx.has_requested_repaint() || why.is_empty();
        check(r, lost > 40.0 && lost < 140.0 && quiet, &format!("animation: the timeline takes {lost:.0} points under the picture and goes quiet ({why:?})"));

        // Header 34, ruler 18, names 132 points, frames 14 points each.
        let at = |f: f32, y: f32| egui::pos2(area.min.x + 8.0 + 132.0 + f * 14.0, area.min.y + 34.0 + y);
        self.click(at(4.5, 9.0));
        self.test_frame();
        let scrubbed = self.canvas.anim.as_ref().map(|a| a.frame);
        let drag = |app: &mut App, a: egui::Pos2, b: egui::Pos2| {
            let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            app.test_events.push(egui::Event::PointerMoved(a));
            app.test_frame();
            app.test_events.push(button(a, true));
            app.test_frame();
            for i in 1..=5 {
                app.test_events.push(egui::Event::PointerMoved(a + (b - a) * (i as f32 / 5.0)));
                app.test_frame();
            }
            app.test_events.push(button(b, false));
            app.test_frame();
            app.test_frame();
        };
        // The right edge of the third drawing two frames on, then the first one to the end.
        drag(self, at(2.9, 29.0), at(4.95, 29.0));
        let longer = self.starts();
        drag(self, at(0.5, 29.0), at(20.5, 29.0));
        let moved = self.starts();
        check(
            r,
            scrubbed == Some(4) && longer.get(2..4) == Some(&[2, 5]) && moved.first() == Some(&1) && moved.last() == Some(&20),
            &format!("animation: the ruler scrubs ({scrubbed:?}), dragging an edge holds longer ({longer:?}), dragging a frame moves it ({moved:?})"),
        );
        let _ = self.shot(&dir.join("timeline-moved.png"));
        for _ in 0..2 {
            self.actions.push(Action::Undo);
            self.test_frame();
        }
        let undone = self.starts() == (0..12).collect::<Vec<u32>>();
        use winit::keyboard::NamedKey;
        self.time(Act::First);
        self.shortcut_test(NamedKey::ArrowRight);
        self.shortcut_test(NamedKey::ArrowRight);
        self.test_frame();
        let right = self.canvas.anim.as_ref().map(|a| a.frame);
        self.shortcut_test(NamedKey::ArrowLeft);
        self.test_frame();
        let left = self.canvas.anim.as_ref().map(|a| a.frame);
        self.shortcut_test(NamedKey::F8);
        self.test_frame();
        let n = self.starts().len();
        self.key_test("k", false, false, false, false);
        self.test_frame();
        let plays = self.playing();
        self.key_test("k", false, false, false, false);
        self.test_frame();
        check(
            r,
            undone && right == Some(2) && left == Some(1) && n == 13 && plays && !self.playing(),
            &format!("animation: arrow keys step ({right:?}, {left:?}), F8 duplicates ({n}), K plays and stops, drags undo ({undone})"),
        );
        // Light and large, for the eye.
        crate::theme::set_light(&self.ctx, true);
        let old = self.ui_scale;
        self.ui_scale = 1.5;
        let _ = self.shot(&dir.join("timeline-light.png"));
        self.ui_scale = old;
        crate::theme::set_light(&self.ctx, false);
        self.test_frame();
    }
}
