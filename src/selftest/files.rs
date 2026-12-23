//! Self test: TIFF and WebP files, odd and damaged ones, blend modes from the keyboard, adjustment layers in PSD files.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Tool};
use crate::canvas::{BLEND_MENU, BLEND_NAMES};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

/// Largest difference between two pictures of the same size, 255 if the sizes differ.
fn apart(a: &[u8], b: &[u8]) -> u8 {
    if a.len() != b.len() { 255 } else { a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0) }
}

impl App {
    pub(super) fn file_checks(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.flat_files(dir, r, check);
        self.odd_sizes(dir, r, check);
        self.export_menu(dir, r, check);
        self.blend_keys(r, check);
    }

    /// A see-through picture out as TIFF and as WebP and in again.
    fn flat_files(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.new_document(1200, 800, None);
        self.test_frame();
        self.fill_rect([100.0, 80.0], [900.0, 500.0], [0.8, 0.3, 0.1]);
        self.brush.size = 120.0;
        self.brush.hardness = 0.0;
        self.tool = Tool::Brush;
        self.pressure_line([300.0, 600.0], [1000.0, 650.0], 0.6);
        let want = self.canvas.read_composite(&mut self.gpu);
        for ext in ["tif", "webp"] {
            let p = dir.join(format!("export.{ext}"));
            let t0 = Instant::now();
            let res = if ext == "tif" { crate::tiff::export(&p, &want, 1200, 800, &None) } else { crate::webp::export(&p, want.clone(), 1200, 800, &None) };
            let out = t0.elapsed().as_secs_f32() * 1000.0;
            let t0 = Instant::now();
            self.open_path(p.clone());
            self.test_frame();
            let back = t0.elapsed().as_secs_f32() * 1000.0;
            let off = apart(&self.canvas.read_composite(&mut self.gpu), &want);
            let kb = std::fs::metadata(&p).map(|m| m.len() / 1024).unwrap_or(0);
            let ok = res.is_ok() && off <= 1 && self.path.is_none();
            check(r, ok, &format!("{ext} with transparency: written in {out:.0} ms ({kb} KB), opens in {back:.0} ms, off by {off}/255 at most"));
        }
    }

    /// Pictures smaller than a new document may be open as they are; what cannot be a
    /// document, or is damaged, leaves the open one alone.
    fn odd_sizes(&mut self, dir: &Path, r: &mut String, check: Check) {
        let open = |a: &mut App, name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            let _ = std::fs::write(&p, bytes);
            a.open_path(p);
            a.test_frame();
            (a.canvas.w, a.canvas.h, a.status.contains("Could not open"))
        };
        let png = |w: u32, h: u32| crate::io::encode_png_in(&[200, 40, 90, 255].repeat((w * h) as usize), w, h, &None).unwrap_or_default();
        let tiny = open(self, "tiny.png", &png(5, 3));
        let px = self.canvas.read_composite(&mut self.gpu);
        check(r, tiny == (5, 3, false) && px == [200, 40, 90, 255].repeat(15), "a picture of 5 x 3 pixels opens in its own size");
        let long = open(self, "long.png", &png(self.gpu.max_tex.min(16384) + 1, 1));
        let whole = std::fs::read(dir.join("export.tif")).unwrap_or_default();
        let cut = open(self, "cut.tif", &whole[..whole.len().min(60)]);
        let cut_ora = open(self, "cut.ora", &whole[..whole.len().min(60)]);
        check(r, [long, cut, cut_ora].iter().all(|s| *s == (5, 3, true)), "a picture too long for the graphics card and damaged files are refused, the open picture stays");
    }

    /// Every picture format of the Export menu writes what it says, by the file's first
    /// bytes. (CMYK is checked with the colours, GIF and APNG with the animation.)
    fn export_menu(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.new_document(64, 48, Some([0.2, 0.5, 0.8]));
        self.test_frame();
        let mut wrong = Vec::new();
        for (action, _, name, ext) in crate::app::EXPORTS {
            let p = dir.join(format!("menu.{ext}"));
            let _ = std::fs::remove_file(&p);
            self.export(p.clone(), ext);
            let done = self.wait_export();
            let b = std::fs::read(&p).unwrap_or_default();
            let at = |i: usize, s: &[u8]| b.get(i..i + s.len()) == Some(s);
            let right = match action {
                Action::ExportPng => at(0, b"\x89PNG\r\n\x1a\n"),
                Action::ExportJpeg => at(0, &[0xff, 0xd8, 0xff]),
                Action::ExportPsd => at(0, b"8BPS\0\x01"),
                Action::ExportOra => at(0, b"PK\x03\x04") && at(30, b"mimetypeimage/openraster"),
                Action::ExportTiff => at(0, b"II*\0"),
                Action::ExportWebp => at(0, b"RIFF") && at(8, b"WEBP"),
                _ => false,
            };
            if !right || !done.starts_with("Exported") {
                wrong.push(format!("{name}: {done}, starts with {:02x?}", &b[..b.len().min(12)]));
            }
        }
        self.export(dir.join("menu.xyz"), "xyz");
        let unknown = self.wait_export();
        check(r, wrong.is_empty() && unknown.starts_with("Export failed"), &format!("all {} picture formats of the Export menu write their own kind of file {wrong:?}", crate::app::EXPORTS.len()));
    }

    /// Shift+Alt+letter sets the layer's blend mode, Shift+Plus and Minus step through.
    fn blend_keys(&mut self, r: &mut String, check: Check) {
        use crate::keys::Profile;
        self.new_document(64, 64, Some([1.0, 1.0, 1.0]));
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let mode = |a: &App| BLEND_NAMES[a.canvas.layers[a.canvas.active].blend as usize];
        let steps = self.canvas.undo.len();
        self.key_test("m", false, true, true, false);
        let multiply = mode(self) == "Multiply" && self.canvas.undo.len() == steps + 1;
        self.key_test("y", false, true, true, false);
        let lum = mode(self) == "Luminosity";
        self.key_test("+", false, true, false, false);
        let round = mode(self) == "Normal";
        self.key_test("-", false, true, false, false);
        let back = mode(self) == "Luminosity";
        self.actions.push(Action::Undo);
        self.run_actions();
        let undone = mode(self) == "Normal";
        // Once through the whole list and home again.
        let mut seen = std::collections::HashSet::new();
        for _ in 0..BLEND_NAMES.len() {
            self.key_test("+", false, true, false, false);
            seen.insert(mode(self));
        }
        let all = seen.len() == BLEND_NAMES.len() && BLEND_MENU.iter().map(|g| g.len()).sum::<usize>() == seen.len() && mode(self) == "Normal";
        let mut fake = crate::settings::Settings::default();
        self.keymap.set_profile(Profile::Krita, &mut fake);
        self.key_test("+", false, true, true, false);
        let krita = mode(self) == "Dissolve";
        self.key_test("s", false, true, true, false);
        let krita = krita && mode(self) == "Screen";
        self.keymap.set_profile(Profile::Photoshop, &mut fake);
        check(
            r,
            multiply && lum && round && back && undone && all && krita,
            &format!("blend modes by key: Shift+Alt+M and Y, Shift+Plus and Minus go through all {} and round, one undo step each, Krita set with Alt ({multiply} {lum} {round} {back} {undone} {all} {krita})", seen.len()),
        );
    }
}
