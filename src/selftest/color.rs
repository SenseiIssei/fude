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
    /// The window's pixel over a document position.
    fn window_px(&mut self, d: [f32; 2]) -> [u8; 4] {
        let t = self.test_frame();
        let s = self.view.doc_to_screen(d, self.doc_size());
        let p = self.gpu.read_rgba(&t.texture, s[0] as u32, s[1] as u32, 1, 1);
        let bgr = self.gpu.config.format == wgpu::TextureFormat::Bgra8Unorm;
        if bgr { [p[2], p[1], p[0], 255] } else { [p[0], p[1], p[2], 255] }
    }

    /// The canvas through the monitor's profile.
    fn display_checks(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        const AT: [f32; 2] = [100.0, 80.0];
        const IN_P3: [u8; 3] = [187, 105, 62];
        self.color_doc(0);
        self.test_frame();
        let plain = (self.window_px(AT), self.display.state());
        self.color_doc(1);
        self.display.monitor = icc::builtin(1);
        let own = (self.window_px(AT), self.display.state());
        check(
            r,
            near(plain.0, FROM, 0) && !plain.1 && near(own.0, FROM, 0) && !own.1,
            &format!("no colour table while document and monitor match: sRGB on sRGB {:?}, P3 on P3 {:?}", plain.0, own.0),
        );
        self.color_doc(0);
        let t0 = std::time::Instant::now();
        let wide = (self.window_px(AT), self.display.state());
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let swatch = crate::display::on_screen(FROM.map(|v| v as f32 / 255.0)).map(|v| (v * 255.0).round() as u8);
        self.display.monitor = icc::builtin(2);
        let adobe = self.window_px(AT);
        check(
            r,
            near(wide.0, IN_P3, 1) && wide.1 && swatch == IN_P3 && near(adobe, IN_ADOBE, 1),
            &format!("an sRGB picture on a Display P3 monitor is sent as {:?} (LittleCMS {IN_P3:?}), swatches as {swatch:?}, on an Adobe RGB one as {adobe:?} ({IN_ADOBE:?}); first frame {ms:.1} ms", wide.0),
        );
        self.actions.push(Action::Color(Cmd::Monitor));
        self.test_frame();
        let off = (self.window_px(AT), self.display.state());
        self.display.plain();
        // The monitor profile that came with this computer's screen, when it is there.
        let real = std::path::Path::new("C:/Windows/System32/spool/drivers/color/ACER_S271HL.icm");
        let mut note = String::new();
        let mut fits = true;
        if let Some(p) = std::fs::read(real).ok().and_then(|b| icc::Profile::parse(b).ok()) {
            self.display.monitor = Some(p);
            let px = self.window_px(AT);
            fits = near(px, [195, 100, 58], 1);
            note = format!(", through a real monitor profile {px:?} (LittleCMS [195, 100, 58])");
            self.display.monitor = None;
        }
        check(r, near(off.0, FROM, 0) && !off.1 && fits, &format!("View, Monitor colours switches it off ({:?}){note}", off.0));
        let t0 = std::time::Instant::now();
        let file = crate::display::Display::probe(&self.window);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let name = file.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned());
        let ok = file.as_ref().is_none_or(|f| icc::Profile::peek(f).is_some());
        check(r, ok, &format!("Windows names this monitor's profile in {ms:.2} ms ({})", name.unwrap_or_else(|| "none".into())));
        // The real lookup: at once for the first frame, later ones on a thread after an event.
        self.display.auto = true;
        self.display.on_event(&self.window, &winit::event::WindowEvent::Focused(true));
        self.test_frame();
        let first = self.display.asked();
        let again = self.display.on_event(&self.window, &winit::event::WindowEvent::Focused(true));
        let t0 = std::time::Instant::now();
        self.test_frame();
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let asked = self.display.asked();
        let quiet = !self.display.on_event(&self.window, &winit::event::WindowEvent::Occluded(false));
        for _ in 0..200 {
            if !self.display.asked() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            self.test_frame();
        }
        check(r, !first && again && asked && quiet && !self.display.asked(), &format!("back in front fude asks Windows for the profile again without holding up the frame ({ms:.1} ms) and is done after one answer"));
        self.display.plain();
        self.test_frame();
    }

    /// Soft proof and gamut warning for the SWOP profile Windows brings along.
    fn proof_checks(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        // Colour, on the proof, with paper and ink, out of reach. From LittleCMS.
        const PATCH: [([u8; 3], [u8; 3], [u8; 3], bool); 5] = [
            ([200, 100, 50], [209, 98, 54], [199, 98, 61], false),
            ([0, 0, 255], [26, 72, 130], [41, 75, 127], true),
            ([128, 128, 128], [140, 134, 129], [136, 130, 126], false),
            ([255, 255, 255], [255, 250, 247], [244, 238, 236], false),
            ([0, 255, 0], [105, 177, 51], [104, 170, 59], true),
        ];
        let file = Path::new("C:/Windows/System32/spool/drivers/color/RSWOP.icm");
        if !file.exists() {
            check(r, true, "soft proof skipped: Windows' RSWOP.icm is not here");
            return;
        }
        self.color_doc(0);
        for (i, p) in PATCH.iter().enumerate() {
            let x = i as f32 * 48.0;
            self.fill_rect([x, 0.0], [x + 48.0, 160.0], p.0.map(|v| v as f32 / 255.0));
        }
        let look = |app: &mut App| [0, 1, 2, 3, 4].map(|i| app.window_px([24.0 + 48.0 * i as f32, 80.0]));
        let plain = look(self);

        // No profile yet: Ctrl+Y opens the setup, choosing a file shows it at once, Enter keeps it.
        self.key_test("Y", true, false, false, false);
        self.test_frame();
        let asked = matches!(self.dialog, Dialog::Proof(_));
        if let Some(p) = self.open_picker() {
            p.load_file(file);
        }
        for _ in 0..3 {
            self.test_frame();
        }
        let _ = self.shot(&dir.join("proof-setup.png"));
        self.test_events.push(crate::ui::key_event(egui::Key::Enter));
        self.test_frame();
        self.test_frame();
        let kept = matches!(self.dialog, Dialog::None) && self.display.proof.on && self.display.proof.file.as_ref().is_some_and(|f| f.ends_with("RSWOP.icm"));
        let t0 = std::time::Instant::now();
        let shown = look(self);
        let ms = t0.elapsed().as_secs_f32() * 200.0;
        self.display.proof.paper = true;
        let paper = look(self);
        self.display.proof.paper = false;
        let ok = PATCH.iter().zip(plain).zip(shown.iter().zip(&paper)).all(|((p, a), (b, c))| near(a, p.0, 0) && near(*b, p.1, 3) && near(*c, p.2, 3));
        check(
            r,
            asked && kept && ok,
            &format!("Ctrl+Y asks for a printer, then shows its proof (setup {asked}, kept {kept}): {shown:?}, with paper and ink {paper:?}, as LittleCMS; {ms:.1} ms a frame"),
        );

        // Shift+Ctrl+Y: grey where the printer cannot follow; Ctrl+Y off leaves the warning.
        self.key_test("Y", true, true, false, false);
        let warn = look(self);
        self.key_test("Y", true, false, false, false);
        let only = look(self);
        self.key_test("Y", true, true, false, false);
        let off = look(self);
        let gray = |p: &[u8; 4]| p[..3].iter().all(|v| v.abs_diff(128) <= 1);
        let ok = (0..5).all(|i| {
            let (from, proofed, _, out) = PATCH[i];
            if out { gray(&warn[i]) && gray(&only[i]) } else { near(warn[i], proofed, 3) && near(only[i], from, 1) }
        });
        check(
            r,
            ok && off == plain && !self.display.state(),
            &format!("Shift+Ctrl+Y greys what SWOP cannot print ({warn:?}), also without the proof ({only:?}); both off gives the plain picture back"),
        );
        self.display.plain();
    }

    /// CMYK files for the same press: the ink in them, and opened again they look like the proof.
    fn press_checks(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        // Colour, ink (LittleCMS), what the press makes of it (as in the proof).
        const PATCH: [([u8; 3], [u8; 4], [u8; 3]); 3] = [
            ([200, 100, 50], [29, 183, 214, 4], [209, 98, 54]),
            ([128, 128, 128], [63, 53, 50, 88], [140, 134, 129]),
            ([255, 255, 255], [2, 4, 5, 0], [255, 250, 247]),
        ];
        let file = Path::new("C:/Windows/System32/spool/drivers/color/RSWOP.icm");
        if !file.exists() {
            check(r, true, "CMYK export skipped: Windows' RSWOP.icm is not here");
            return;
        }
        for (psd, name) in [(false, "press.tif"), (true, "press.psd")] {
            // The third patch is a hole in the picture: paper.
            self.new_document(240, 160, None);
            self.canvas.active = 0;
            for (i, p) in PATCH[..2].iter().enumerate() {
                let x = i as f32 * 80.0;
                self.fill_rect([x, 0.0], [x + 80.0, 160.0], p.0.map(|v| v as f32 / 255.0));
            }
            self.test_frame();
            self.color_cmd(super::super::color::Cmd::Press);
            if let Dialog::Press(d) = &mut self.dialog {
                d.pick.load_file(file);
                d.psd = psd;
            }
            self.test_frame();
            let chosen = match &mut self.dialog {
                Dialog::Press(d) => d.pick.chosen().flatten(),
                _ => None,
            };
            self.dialog = Dialog::None;
            let Some(profile) = chosen else {
                check(r, false, "the CMYK export dialog takes a press profile");
                continue;
            };
            let path = dir.join(name);
            let _ = std::fs::remove_file(&path);
            let t0 = std::time::Instant::now();
            self.export_press(path.clone(), crate::cmyk::Press { profile, intent: Intent::Relative, bpc: true }, psd);
            let done = self.save_rx.recv_timeout(std::time::Duration::from_secs(20)).map(|m| m.message).unwrap_or_default();
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            let mut ink = Vec::new();
            if !psd {
                let _ = crate::tiff::Tiff::open(&path).and_then(|mut t| t.decode(|_, y, row| if y == 80 { ink = row.to_vec() }));
            }
            let ink: Vec<[u8; 4]> = [0, 1, 2].iter().filter_map(|i| ink.get((40 + i * 80) * 4..)?.first_chunk().copied()).collect();
            let inked = psd || ink.len() == 3 && ink.iter().zip(PATCH).all(|(a, p)| a.iter().zip(p.1).all(|(a, b)| a.abs_diff(b) <= 2));
            self.open_path(path);
            self.test_frame();
            self.canvas.active = 0;
            let look = [0, 1, 2].map(|i| self.layer_px(40 + 80 * i, 80));
            let ok = look.iter().zip(PATCH).all(|(a, p)| near(*a, p.2, 4));
            check(
                r,
                done.starts_with("Exported") && inked && ok && self.canvas.profile.is_none(),
                &format!("{name}: SWOP ink {ink:?} as LittleCMS, opened again it looks like the proof {look:?} ({ms:.0} ms, {done})"),
            );
        }
    }

    /// Colours of styles, fill layers and shapes, and pictures of file layers.
    fn settings_convert(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::fill::{Fill, Gradient, Pattern, Tile};
        use crate::source::Source;
        use crate::style::{OVERLAY, Style};
        use crate::vector::{Path as Shape, Vector};
        let from = FROM.map(|v| v as f32 / 255.0);
        let solid = [from[0], from[1], from[2], 1.0];
        let file = dir.join("from.png");
        let px: Vec<u8> = (0..240 * 160).flat_map(|_| [FROM[0], FROM[1], FROM[2], 255]).collect();
        let _ = crate::io::export_png(&file, px.clone(), 240, 160, &None);
        let tile: std::sync::Arc<[u8]> = crate::io::encode_png(&px[..16 * 16 * 4], 16, 16).unwrap_or_default().into();
        let pattern = |tile: Tile| Fill::Pattern(Pattern { tile, fg: solid, bg: solid, scale: 1.0, angle: 0.0, offset: [0.0; 2] });
        let gradient = Fill::Gradient(Gradient { stops: vec![(0.0, solid), (1.0, solid)], shape: 0, angle: 90.0, scale: 1.0, offset: [0.0; 2], reverse: false });
        const AT: [(i32, i32); 3] = [(100, 80), (30, 30), (12, 80)];
        for (what, step) in ["style", "colour fill", "gradient fill", "pattern fill", "picture pattern", "shape", "file layer"].iter().zip(0..) {
            self.new_document(240, 160, Some([1.0; 3]));
            self.test_frame();
            match step {
                0 => {
                    self.canvas.active = 0;
                    let mut s = Style::default();
                    (s.fx[OVERLAY].on, s.fx[OVERLAY].color, s.fx[OVERLAY].opacity) = (true, from, 1.0);
                    self.canvas.apply_style(Some(s), "Layer style");
                }
                1 => self.canvas.add_fill(&self.gpu, Fill::Color(from)),
                2 => self.canvas.add_fill(&self.gpu, gradient.clone()),
                3 => self.canvas.add_fill(&self.gpu, pattern(Tile::Drawn(3))),
                4 => self.canvas.add_fill(&self.gpu, pattern(Tile::Image(tile.clone()))),
                5 => {
                    let v = Vector { paths: vec![Shape::rect([12.0, 12.0], [228.0, 148.0])], fill_on: true, fill: from, line_on: true, line: from, width: 8.0, ..Default::default() };
                    self.canvas.add_vector(&self.gpu, v);
                }
                _ => self.place_file(&file),
            }
            // A file is read again on a thread of its own.
            let look = |app: &mut App| {
                app.wait_until(|a| a.canvas.file_layers().all(|(_, f)| !f.stale));
                AT.map(|(x, y)| app.comp_px(x, y))
            };
            let is = |p: &[[u8; 4]; 3], c| p.iter().all(|p| near(*p, c, 2));
            let start = look(self);
            self.set_profile(icc::builtin(2), Some((Intent::Relative, true)));
            let conv = look(self);
            self.actions.push(Action::Undo);
            self.test_frame();
            let back = look(self);
            self.actions.push(Action::Redo);
            self.test_frame();
            let again = look(self);
            let mut ok = is(&start, FROM) && is(&conv, IN_ADOBE) && back == start && again == conv;
            let mut more = String::new();
            if let Some(Source::File(_)) = self.canvas.active_source() {
                // The file says what its colours are, so they also stay when the document
                // only gets another profile.
                self.actions.push(Action::Undo);
                self.test_frame();
                self.set_profile(icc::builtin(2), None);
                let assigned = look(self);
                self.actions.push(Action::Undo);
                self.test_frame();
                let undone = look(self);
                ok &= is(&assigned, IN_ADOBE) && undone == start;
                more = format!(", assigning {:?}", assigned[0]);
            }
            check(r, ok, &format!("converting the profile converts a {what}, with undo and redo: {:?} to {:?} (LittleCMS {IN_ADOBE:?}){more}", start[0], conv[0]));
        }
        self.color_doc(0);
    }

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
                "psd" => {
                    let merged = self.canvas.read_composite_raw(&mut self.gpu);
                    crate::io::export_psd(&path, &doc, merged)
                }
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

        self.settings_convert(dir, r, check);
        self.display_checks(r, check);
        self.proof_checks(dir, r, check);
        self.press_checks(dir, r, check);

        // ---- Speed: a 4K layer with soft paint.
        let (w, h) = (3840u32, 2160u32);
        let mut px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i / w % 241) as u8, (i % 239) as u8, 255]).collect();
        let t0 = std::time::Instant::now();
        let _ = icc::convert_pixels(&mut px, crate::depth::Depth::U8, &None, &icc::builtin(1));
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        check(r, ms < 1500.0, &format!("converting the pixels of a 4K layer takes {ms:.0} ms"));
        self.color_doc(0);
    }
}
