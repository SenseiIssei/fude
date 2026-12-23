//! Self test: colour profiles in documents and files. Reference values come from
//! LittleCMS 2 (relative colorimetric, black point compensation).

use std::path::Path;

use crate::app::{Action, App, Dialog};
use crate::color::Cmd;
use crate::icc::{self, Intent};

const FROM: [u8; 3] = [200, 100, 50];
const IN_ADOBE: [u8; 3] = [177, 100, 56];
const P3_IN_SRGB: [u8; 3] = [215, 93, 31];

fn near(a: [u8; 4], b: [u8; 3], tol: u8) -> bool {
    a[3] == 255 && a[..3].iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tol)
}

impl App {
    fn color_doc(&mut self, profile: usize) {
        self.new_document(240, 160, Some(FROM.map(|v| v as f32 / 255.0)));
        self.canvas.profile = icc::builtin(profile);
        self.canvas.active = 0; // the filled layer, not the empty one above it
        self.test_frame();
    }

    pub(super) fn color_checks(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        // ---- Convert and assign, with undo.
        self.color_doc(0);
        self.set_profile(icc::builtin(2), Some((Intent::Relative, true)));
        self.test_frame();
        let conv = self.layer_px(100, 80);
        let named = icc::name_of(&self.canvas.profile).to_string();
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = (self.layer_px(100, 80), self.canvas.profile.is_none());
        self.actions.push(Action::Redo);
        self.test_frame();
        let again = self.layer_px(100, 80) == conv && self.canvas.profile == icc::builtin(2);
        check(
            r,
            near(conv, IN_ADOBE, 1) && near(back.0, FROM, 0) && back.1 && again,
            &format!("converting sRGB {FROM:?} to {named} gives {conv:?} (LittleCMS {IN_ADOBE:?}), undo and redo bring both back ({:?})", back.0),
        );
        self.color_doc(0);
        self.set_profile(icc::builtin(1), None);
        let kept = near(self.layer_px(100, 80), FROM, 0) && self.canvas.profile == icc::builtin(1);
        self.actions.push(Action::Undo);
        self.test_frame();
        check(r, kept && self.canvas.profile.is_none(), "assigning a profile keeps the numbers, undo takes it away again");

        // ---- Every format carries the profile there and back.
        self.color_doc(1);
        let want = icc::builtin(1);
        let mut bad = Vec::new();
        for ext in ["png", "jpg", "psd", "ora", "fude"] {
            self.color_doc(1);
            let path = dir.join(format!("p3.{ext}"));
            let (w, h) = (self.canvas.w, self.canvas.h);
            let merged = self.canvas.read_composite(&mut self.gpu);
            let doc = self.collect_doc();
            let res = match ext {
                "png" => crate::io::export_png(&path, merged, w, h, &want),
                "jpg" => crate::io::export_jpeg(&path, merged, w, h, &want),
                "psd" => crate::io::export_psd(&path, &doc, merged),
                "ora" => crate::ora::export_ora(&path, &doc, merged).map(|_| ()),
                _ => crate::io::save_fude(&path, &doc),
            };
            self.color_doc(0);
            self.open_path(path);
            self.canvas.active = 0;
            self.test_frame();
            let px = self.layer_px(100, 80);
            if res.is_err() || self.canvas.profile != want || !near(px, FROM, if ext == "jpg" { 2 } else { 0 }) {
                bad.push(format!("{ext}: {res:?} {px:?} {:?}", self.canvas.profile));
            }
        }
        check(r, bad.is_empty(), &format!("PNG, JPEG, PSD, OpenRaster and .fude keep a Display P3 profile and the numbers ({bad:?})"));

        // ---- A picture from another colour space is converted on the way in, the clipboard is sRGB.
        self.color_doc(0);
        self.place_image(dir.join("p3.png"));
        self.test_frame();
        let placed = self.layer_px(100, 80);
        self.color_doc(1);
        self.actions.push(Action::SelectAll);
        self.actions.push(Action::Copy);
        self.test_frame();
        let clip = self.test_clipboard.as_ref().map_or([0; 4], |c| [c.2[0], c.2[1], c.2[2], c.2[3]]);
        self.actions.push(Action::Paste);
        self.test_frame();
        let pasted = self.layer_px(100, 80);
        check(
            r,
            near(placed, P3_IN_SRGB, 1) && near(clip, P3_IN_SRGB, 1) && near(pasted, FROM, 1),
            &format!("a Display P3 picture placed in an sRGB document becomes {placed:?} (LittleCMS {P3_IN_SRGB:?}), the clipboard gets {clip:?}, pasting gives {pasted:?} back"),
        );

        // ---- The dialogs, through the menu command and the Enter key.
        self.color_doc(0);
        self.actions.push(Action::Color(Cmd::Convert));
        self.test_frame();
        let open = matches!(self.dialog, Dialog::Profile(_));
        if let Some(p) = self.open_picker() {
            p.load_file(&dir.join("p3.png")); // not a profile: says so and stays open
            p.add(icc::builtin(2).unwrap());
        }
        for _ in 0..3 {
            self.test_frame();
        }
        self.test_events.push(crate::ui::key_event(egui::Key::Enter));
        self.test_frame();
        self.test_frame();
        let px = self.layer_px(100, 80);
        check(
            r,
            open && matches!(self.dialog, Dialog::None) && self.canvas.profile == icc::builtin(2) && near(px, IN_ADOBE, 1),
            &format!("Convert to colour profile works from the keyboard ({px:?}, {})", self.status),
        );

        // ---- Speed: a 4K layer with soft paint.
        let (w, h) = (3840u32, 2160u32);
        let mut px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 241) as u8, (i % 239) as u8, 255]).collect();
        let t0 = std::time::Instant::now();
        let _ = icc::convert_pixels(&mut px, &None, &icc::builtin(1));
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        check(r, ms < 1500.0, &format!("converting the pixels of a 4K layer takes {ms:.0} ms"));
        self.color_doc(0);
    }
}
