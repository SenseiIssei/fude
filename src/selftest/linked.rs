//! Self test of file layers.

use std::path::Path;
use std::time::{Duration, Instant};

use super::styles::{biggest_diff, near};
use crate::app::{Action, App, FilterKind, Tool};
use crate::source::{Source, stamp};

/// A picture with a pattern that shows every lost pixel, in a colour of its own.
fn picture(p: &Path, w: u32, h: u32, tint: u8) {
    let px: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| [((x * 37 + y * 91) % 251) as u8, ((x ^ y) & 1) as u8 * 255, tint, 255])).collect();
    let _ = image::save_buffer(p, &px, w, h, image::ExtendedColorType::Rgba8);
}

impl App {
    /// Runs frames until `done`, at most five seconds. The time it took in ms.
    fn wait_until(&mut self, done: impl Fn(&App) -> bool) -> Option<u128> {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            self.test_frame();
            if done(self) {
                return Some(t.elapsed().as_millis());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    fn settled(&mut self) -> bool {
        self.wait_until(|a| a.canvas.file_layers().all(|(_, f)| !f.stale && stamp(&f.path).is_none_or(|s| s == f.stamp))).is_some()
    }

    /// Transforms the active file layer through the real command.
    fn file_transform(&mut self, set: impl Fn(&mut crate::canvas::Xform)) -> Option<u8> {
        self.actions.push(Action::Transform);
        if self.wait_until(|a| a.canvas.xform.is_some()).is_none() {
            return None;
        }
        if let Some(x) = &mut self.canvas.xform {
            set(x);
        }
        self.canvas.update_transform();
        self.test_frame();
        let shown = self.flat();
        self.actions.push(Action::TransformApply);
        self.test_frame();
        self.canvas.xform.is_none().then(|| biggest_diff(&shown, &self.flat()))
    }

    fn flat(&mut self) -> Vec<u8> {
        self.canvas.read_composite(&mut self.gpu)
    }

    fn step(&mut self, a: Action) {
        self.actions.push(a);
        self.test_frame();
    }

    pub(super) fn file_layers_test(&mut self, dir: &Path, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        let none = self.files.is_none();
        let home = dir.join("linked");
        let _ = std::fs::create_dir_all(&home);
        let file = home.join("part.png");
        picture(&file, 120, 80, 40);
        let (w0, h0, data) = crate::io::import_image(&file).map(|p| (p.w, p.h, p.rgba)).unwrap_or_default();
        self.place_file(&file);
        self.test_frame();
        let l = &self.canvas.layers[self.canvas.active];
        let (bytes, at) = (l.tex.bytes(), l.origin);
        let shown = self.flat();
        let exact = |shown: &[u8], x0: usize, y0: usize| (0..h0 as usize).all(|y| shown[((y0 + y) * 400 + x0) * 4..][..w0 as usize * 4] == data[y * w0 as usize * 4..][..w0 as usize * 4]);
        check(
            r,
            none && exact(&shown, 140, 110) && at == [140, 110] && bytes == 120 * 80 * 4,
            &format!("a file layer shows its picture pixel for pixel in the middle and holds only that ({bytes} bytes)"),
        );

        // ---------- locked ----------
        self.tool = Tool::Brush;
        self.brush = crate::brush::Brush { size: 40.0, smoothing: 0.0, ..crate::brush::Brush::base("Test") };
        self.test_stroke(150.0, 150.0, 250.0, 150.0);
        self.test_frame();
        let refused = self.status.contains("Rasterize");
        self.status.clear();
        self.step(Action::Filter(FilterKind::Blur));
        let locked = self.status.contains("Rasterize");
        let same = biggest_diff(&shown, &self.flat());
        check(r, refused && locked && same == 0, "painting and filters leave a file layer alone and say why");
        self.step(Action::AddMask);
        self.set_color([0.0; 3]);
        self.test_stroke(150.0, 150.0, 250.0, 150.0);
        self.test_frame();
        let masked = self.comp_px(200, 150);
        self.step(Action::Undo);
        self.step(Action::Undo);
        let back = biggest_diff(&shown, &self.flat());
        check(r, near(masked, [255; 3], 2) && back == 0, &format!("its mask can be painted ({masked:?}, undo {back})"));

        // ---------- lossless ----------
        let small = self.file_transform(|x| (x.sx, x.sy, x.rot) = (0.1, 0.1, 0.7));
        let tiny = self.flat();
        let warped = self.file_transform(|x| {
            x.set_mode(crate::canvas::XMode::Perspective);
            x.points_mut()[1] = [330.0, 20.0];
        });
        let there = self.file_transform(|x| {
            x.points_mut().copy_from_slice(&[[140.0, 110.0], [260.0, 110.0], [260.0, 190.0], [140.0, 190.0]]);
        });
        let again = self.flat();
        let steps = self.canvas.undo.len();
        check(
            r,
            [small, warped, there].iter().all(|d| d.is_some_and(|d| d <= 1)) && biggest_diff(&tiny, &shown) > 50 && exact(&again, 140, 110),
            &format!("scaled to a tenth, turned, put in perspective and back: every pixel is there again (worst {}), and the preview looked like it (off by {small:?}, {warped:?}, {there:?})", biggest_diff(&shown, &again)),
        );
        (0..2).for_each(|_| self.step(Action::Undo));
        let undone = biggest_diff(&tiny, &self.flat());
        (0..2).for_each(|_| self.step(Action::Redo));
        let redone = biggest_diff(&shown, &self.flat());
        check(r, undone == 0 && redone == 0 && self.canvas.undo.len() == steps, &format!("undo and redo of a file layer's transform (worst {undone}, {redone})"));

        // ---------- moved out and back ----------
        let id = self.canvas.layers[self.canvas.active].id;
        for off in [[-200, 0], [200, 0]] {
            self.canvas.move_offset = Some((id, off));
            self.canvas.commit_move(&mut self.gpu);
            self.settled();
        }
        let back = self.flat();
        check(r, exact(&back, 140, 110), "moved half off the canvas and back, nothing is cut off");

        // ---------- the file changes ----------
        std::thread::sleep(Duration::from_millis(20));
        picture(&file, 120, 80, 200);
        let ms = self.wait_until(|a| a.canvas.file_layers().all(|(_, f)| Some(f.stamp) == stamp(&f.path)));
        let blue = self.comp_px(200, 150)[2];
        self.step(Action::Undo);
        self.settled();
        let still = self.comp_px(200, 150)[2];
        self.step(Action::Redo);
        self.settled();
        let still2 = self.comp_px(200, 150)[2];
        check(r, ms.is_some() && blue == 200 && still != 40 && still2 == 200, &format!("a changed file is noticed by itself and shown ({ms:?} ms, blue {blue}), undo does not bring the old one back ({still}, {still2})"));
        // Another shape keeps the width.
        std::thread::sleep(Duration::from_millis(20));
        picture(&file, 120, 160, 90);
        self.settled();
        let pts = self.canvas.file_layers().next().map(|(_, f)| f.pts.clone()).unwrap_or_default();
        check(r, pts == [[140.0, 70.0], [260.0, 70.0], [260.0, 230.0], [140.0, 230.0]] && self.comp_px(200, 75)[2] == 90, &format!("a picture of another shape keeps its width and middle ({pts:?})"));

        // ---------- whole picture turned, mirrored, scaled ----------
        let before = self.flat();
        self.step(Action::FlipLayerH);
        let fine = self.settled();
        let flipped = self.flat();
        self.file_transform(|x| x.center[1] += 0.0);
        let row = |p: &[u8], y: usize| p[y * 1600..(y + 1) * 1600].as_chunks::<4>().0.to_vec();
        let ok = (0..300).all(|y| {
            let mut a = row(&before, y);
            a.reverse();
            a == row(&flipped, y)
        });
        self.step(Action::Reorient(1));
        self.settled();
        self.step(Action::Reorient(3));
        self.settled();
        let turned = biggest_diff(&flipped, &self.flat());
        check(r, fine && ok && turned == 0, &format!("flipping the layer and turning the picture carry the file along ({turned})"));
        self.canvas.resize(&mut self.gpu, 40, 30, None, "Image size");
        let a = self.settled();
        self.canvas.resize(&mut self.gpu, 400, 300, None, "Image size");
        let b = self.settled();
        let now = self.flat();
        // The paper itself fades at its edges when enlarged, so only the file is compared.
        let at = |y: usize| (y * 400 + 140) * 4..(y * 400 + 260) * 4;
        let scaled = (70..230).map(|y| biggest_diff(&flipped[at(y)], &now[at(y)])).max().unwrap_or(255);
        check(r, a && b && scaled <= 2, &format!("the picture made ten times smaller and bigger again keeps the file sharp ({scaled})"));
        (0..5).for_each(|_| self.step(Action::Undo));
        self.settled();
        let undone = biggest_diff(&before, &self.flat());
        check(r, undone == 0, &format!("and all of it can be undone ({undone})"));

        // ---------- saving, moved folder, missing file ----------
        let doc = home.join("doc.fude");
        let _ = crate::io::save_fude(&doc, &self.collect_doc());
        let moved = dir.join("linked2");
        let _ = std::fs::create_dir_all(&moved);
        for n in ["part.png", "doc.fude"] {
            let _ = std::fs::rename(home.join(n), moved.join(n));
        }
        self.open_path(moved.join("doc.fude"));
        self.settled();
        let found = self.canvas.file_layers().next().is_some_and(|(_, f)| *f.path == *moved.join("part.png"));
        let same = biggest_diff(&before, &self.flat());
        // The file of the document before is gone from its folder: no longer a concern.
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(400) {
            self.test_frame();
            std::thread::sleep(Duration::from_millis(5));
        }
        let quiet = !self.status.contains("missing");
        let _ = std::fs::remove_file(moved.join("part.png"));
        let told = self.wait_until(|a| a.status.contains("missing")).is_some();
        let kept = biggest_diff(&before, &self.flat());
        self.step(Action::Transform);
        let sorry = self.wait_until(|a| a.status.contains("Could not read")).is_some() && self.canvas.xform.is_none();
        check(r, found && same == 0 && quiet, &format!("saved, moved to another folder with its file and opened again ({same}, no word about the old place: {quiet})"));
        check(r, told && kept == 0 && sorry, &format!("a missing file is reported and the layer keeps its picture ({told}, {kept}, {sorry})"));
        picture(&moved.join("other.png"), 60, 80, 10);
        self.canvas.active = self.canvas.layers.iter().position(|l| l.source.is_some()).unwrap_or(0);
        self.relink_file(&moved.join("other.png"));
        self.test_frame();
        let other = self.comp_px(200, 150)[2];
        check(r, other == 10, &format!("another file can take its place (blue {other})"));

        // ---------- plain pixels again ----------
        self.step(Action::DuplicateLayer);
        let look = self.flat();
        let two = self.canvas.file_layers().count() == 2;
        self.step(Action::MergeDown);
        let merged = biggest_diff(&look, &self.flat()) <= 1 && self.canvas.file_layers().count() == 0;
        self.step(Action::Undo);
        self.step(Action::Undo);
        let look = self.flat();
        let one = self.canvas.file_layers().count() == 1;
        self.step(Action::RasterizeLayer);
        let plain = self.canvas.active_source().is_none() && biggest_diff(&look, &self.flat()) == 0;
        let asleep = self.files.is_none();
        self.step(Action::Undo);
        let linked = matches!(self.canvas.active_source(), Some(Source::File(_))) && self.files.is_some();
        check(r, two && merged && one && plain && linked, &format!("duplicate, merge and rasterize ({two}, {merged}, {one}, {plain}, {linked})"));
        check(r, asleep, "nothing watches files while no layer shows one");

        // ---------- big ----------
        self.new_document(3000, 2000, Some([1.0; 3]));
        self.test_frame();
        let big = moved.join("big.png");
        picture(&big, 6000, 4000, 128);
        let t = Instant::now();
        self.place_file(&big);
        let load = t.elapsed().as_millis();
        self.test_frame();
        let grey = self.comp_px(1500, 1000);
        self.actions.push(Action::Transform);
        let t = Instant::now();
        self.test_frame();
        let block = t.elapsed().as_millis();
        self.wait_until(|a| a.canvas.xform.is_some());
        let t = Instant::now();
        for k in 0..20 {
            if let Some(x) = &mut self.canvas.xform {
                x.rot = k as f32 * 0.01;
            }
            self.canvas.update_transform();
            self.test_frame();
        }
        let frame = t.elapsed().as_secs_f32() * 50.0;
        self.step(Action::TransformCancel);
        // The pattern's green flips every pixel: averaged well it is an even grey.
        check(
            r,
            // Reading it again would take about as long as placing it did.
            (grey[1] as i32 - 128).abs() <= 3 && block * 3 < load,
            &format!("a 24 megapixel file at half size: evenly averaged ({grey:?}), placed in {load} ms, asking to transform it holds a frame for {block} ms, then {frame:.1} ms per frame"),
        );

        // ---------- shrunk layers and document size ----------
        self.new_document(400, 300, Some([1.0; 3]));
        self.canvas.add_layer(&self.gpu);
        self.set_color([1.0, 0.0, 0.0]);
        self.brush.size = 20.0;
        self.test_stroke(300.0, 200.0, 340.0, 200.0);
        self.test_frame();
        self.canvas.active = 0;
        let look = self.flat();
        self.canvas.resize(&mut self.gpu, 200, 150, None, "Image size");
        while self.canvas.compact_idle(&self.gpu) {}
        self.step(Action::Undo);
        let same = biggest_diff(&look, &self.flat());
        check(r, same == 0, &format!("undoing an image size change after idle layers were shrunk ({same})"));
    }
}
