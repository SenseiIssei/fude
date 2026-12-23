//! Self test: TIFF and WebP files, blend modes from the keyboard, adjustment layers in PSD files.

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
