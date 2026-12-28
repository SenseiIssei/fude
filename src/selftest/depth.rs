//! Self test: documents with 16 and 32 bits per channel. What 8 bit cannot hold is
//! compared with the plain formula or with LittleCMS, everything else with the same work
//! done in 8 bit.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Dialog, Tool};
use crate::brush::Brush;
use crate::color::Cmd;
use crate::depth::Depth;
use crate::fill::Fill;
use crate::icc::{self, Intent};
use crate::vector::{Path as Shape, Vector};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

const DEEP: [Depth; 2] = [Depth::U16, Depth::F32];

/// Pixels of a depth from numbers per pixel.
fn pixels(d: Depth, n: u32, f: impl Fn(u32) -> [f32; 4]) -> Vec<u8> {
    let mut px = vec![0u8; n as usize * d.bytes()];
    for (i, p) in px.chunks_exact_mut(d.bytes()).enumerate() {
        d.put(p, f(i as u32));
    }
    px
}

/// Largest difference of two pictures' channels, in full scale.
fn off(d: Depth, a: &[u8], b: &[u8]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 9.0;
    }
    let n = d.bytes();
    a.chunks_exact(n).zip(b.chunks_exact(n)).flat_map(|(a, b)| {
        let (a, b) = (d.get(a), d.get(b));
        [0, 1, 2, 3].map(|k| (a[k] - b[k]).abs())
    }).fold(0.0, f32::max)
}

/// How many different red values a row of pixels has.
fn steps(d: Depth, px: &[u8]) -> usize {
    let mut v: Vec<u32> = px.chunks_exact(d.bytes()).map(|p| d.get(p)[0].to_bits()).collect();
    v.sort_unstable();
    v.dedup();
    v.len()
}

impl App {
    fn deep_doc(&mut self, w: u32, h: u32, d: Depth) {
        self.new_document_in(w, h, None, d);
        self.test_frame();
        self.canvas.active = 0;
    }

    pub(super) fn depth_checks(&mut self, dir: &Path, r: &mut String, mut check: &mut impl FnMut(&mut String, bool, &str)) {
        let have: Vec<Depth> = DEEP.into_iter().filter(|&d| self.gpu.offers(d)).collect();
        check(r, true, &format!("this graphics card offers {}", have.iter().map(|d| d.name()).collect::<Vec<_>>().join(" and ")));
        for &d in &have {
            self.fine_steps(d, r, &mut check);
            self.deep_files(d, dir, r, &mut check);
            self.deep_colour(d, r, &mut check);
            self.same_as_8_bit(d, r, &mut check);
            self.computed_layers(d, dir, r, &mut check);
            self.computed_files(d, dir, r, &mut check);
        }
        if have.len() == 2 {
            self.depth_ui_checks(dir, r, &mut check);
        }
        if have.contains(&Depth::F32) {
            self.beyond_white(dir, r, &mut check);
        }
        self.new_document(64, 64, None);
    }

    /// Steps that 8 bit has no numbers for survive painting, many layers and corrections.
    fn fine_steps(&mut self, d: Depth, r: &mut String, check: Check) {
        let one = if d == Depth::U16 { 1.0 / 65535.0 } else { 1e-6 };
        self.deep_doc(256, 64, d);
        let c = [0.5012f32, 0.2503, 0.7504];
        self.fill_rect([0.0, 0.0], [256.0, 64.0], c);
        let got = self.canvas.pick(&mut self.gpu, 100, 30, false).unwrap_or_default();
        let fill = (0..3).all(|k| (got[k] - c[k]).abs() <= one);

        // Thirty glazes of 3%, against the formula.
        for _ in 0..30 {
            self.actions.push(Action::NewLayer);
            self.test_frame();
            let a = self.canvas.active;
            self.canvas.layers[a].opacity = 0.03;
            self.fill_rect([0.0, 0.0], [256.0, 64.0], [0.9, 0.1, 0.4]);
        }
        let got = self.canvas.pick(&mut self.gpu, 100, 30, true).unwrap_or_default();
        let keep = 0.97f64.powi(30);
        let want = [0, 1, 2].map(|k| (c[k] as f64 * keep + [0.9, 0.1, 0.4][k] * (1.0 - keep)) as f32);
        let worst = (0..3).map(|k| (got[k] - want[k]).abs()).fold(0.0, f32::max);
        check(
            r,
            fill && worst < if d == Depth::U16 { 2e-4 } else { 1e-5 },
            &format!("{}: a fill keeps its exact colour, thirty layers of 3% are {worst:.6} from the formula (8 bit steps are 0.0039)", d.name()),
        );

        // A dark, narrow ramp stretched to the full range.
        self.deep_doc(256, 64, d);
        let ramp = |i: u32| (102.0 + (i % 256) as f32 / 255.0 * 5.0) / 255.0;
        let px = pixels(d, 256 * 64, |i| [ramp(i), ramp(i), ramp(i), 1.0]);
        self.canvas.upload_layer(&self.gpu, 0, &px);
        self.canvas.mark_all_dirty();
        let exact = off(d, &self.canvas.read_raw(&self.gpu, 0), &px) == 0.0 && off(d, &self.canvas.read_composite_raw(&mut self.gpu), &px) <= one;
        self.dialog = Dialog::Levels { hist: vec![0; 256], v: [102.0, 107.0, 1.0, 0.0, 255.0] };
        self.update_filter_preview();
        self.canvas.apply_preview(&mut self.gpu, "Levels");
        self.dialog = Dialog::None;
        let row = &self.canvas.read_raw(&self.gpu, 0)[..256 * d.bytes()];
        let n = steps(d, row);
        let worst = row.chunks_exact(d.bytes()).enumerate().map(|(i, p)| (d.get(p)[0] - i as f32 / 255.0).abs()).fold(0.0, f32::max);
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = off(d, &self.canvas.read_raw(&self.gpu, 0), &px) == 0.0;
        check(
            r,
            exact && back && n >= 250 && worst < 0.0005,
            &format!("{}: levels stretch a ramp of 2% to the full range with {n} of 256 steps ({worst:.6} from the formula at most), undo is exact", d.name()),
        );
    }

    /// .fude, PSD and PNG keep what the document has.
    fn deep_files(&mut self, d: Depth, dir: &Path, r: &mut String, check: Check) {
        let (w, h) = (300u32, 200u32);
        // See-through at the left, all channels different.
        let px = pixels(d, w * h, |i| {
            let (x, y) = ((i % w) as f32 / (w - 1) as f32, (i / w) as f32 / (h - 1) as f32);
            let a = (x * 3.0).min(1.0);
            [x * a, y * a, (0.3 + 0.01 * x) * a, a]
        });
        let top = pixels(d, w * h, |i| if i % 7 == 0 { [0.25, 0.0, 0.125, 0.5] } else { [0.0; 4] });
        for ext in ["fude", "psd", "png"] {
            self.deep_doc(w, h, d);
            self.canvas.profile = icc::builtin(1);
            self.canvas.upload_layer(&self.gpu, 0, &px);
            self.canvas.mark_all_dirty();
            if ext != "png" {
                self.canvas.add_layer_with_pixels(&self.gpu, "top", w, h, &top);
                self.canvas.put_mask_raw(&self.gpu, 0, &(0..w * h).map(|i| (i % 251) as u8).collect::<Vec<_>>(), false);
            }
            let path = dir.join(format!("deep-{}.{ext}", d.bits()));
            let _ = std::fs::remove_file(&path);
            let t0 = Instant::now();
            let done = if ext == "fude" {
                crate::io::save_fude(&path, &self.collect_doc()).map_or_else(|e| e, |_| "Exported".into())
            } else {
                self.export(path.clone(), ext);
                self.save_rx.recv_timeout(std::time::Duration::from_secs(20)).map(|m| m.message).unwrap_or_default()
            };
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            let mask = self.canvas.read_mask(&self.gpu, 0);
            self.new_document(16, 16, None);
            self.open_path(path.clone());
            self.test_frame();
            // A float picture becomes a PNG with 16 bits.
            let want = if ext == "png" { Depth::U16 } else { d };
            let ok = self.canvas.depth == want && self.canvas.profile == icc::builtin(1);
            let same = off(want, &self.canvas.read_raw(&self.gpu, 0), &d.converted(px.clone(), want));
            let all = ext == "png" || {
                let l = &self.canvas.layers;
                l.len() == 2 && l[1].name == "top" && !l[0].mask_on && self.canvas.read_mask(&self.gpu, 0) == mask && off(d, &self.canvas.read_raw(&self.gpu, 1), &top) < 2.0 / 65535.0
            };
            // Without a round trip through light nothing is lost but the last bit where
            // the colour is divided by the transparency.
            let tol = if ext == "fude" { 0.0 } else if d == Depth::F32 && ext == "psd" { 2e-5 } else { 1.6 / 65535.0 };
            let kb = std::fs::metadata(&path).map_or(0, |m| m.len() / 1024);
            check(
                r,
                done.starts_with("Exported") && ok && all && same <= tol,
                &format!("{}: .{ext} there and back is {same:.7} off at most, {} again ({kb} KB, {ms:.0} ms, {done})", d.name(), self.canvas.depth.name()),
            );
        }
    }

    /// Converting profiles, the clipboard and placed pictures at full precision.
    fn deep_colour(&mut self, d: Depth, r: &mut String, check: Check) {
        const C: [f32; 3] = [0.5012, 0.2503, 0.7504];
        // LittleCMS in floating point: sRGB to Display P3 and to Adobe RGB.
        const WANT: [[f32; 3]; 2] = [[0.4685, 0.2634, 0.7246], [0.4448, 0.2584, 0.7322]];
        let near = |a: [f32; 4], b: [f32; 3], t: f32| (0..3).all(|k| (a[k] - b[k]).abs() <= t);
        let mut got = [[0.0; 4]; 2];
        for k in 0..2 {
            self.deep_doc(64, 64, d);
            self.fill_rect([0.0, 0.0], [64.0, 64.0], C);
            self.set_profile(icc::builtin(k + 1), Some((Intent::Relative, true)));
            self.test_frame();
            got[k] = self.canvas.pick(&mut self.gpu, 30, 30, false).unwrap_or_default();
        }
        let conv = near(got[0], WANT[0], 1.5e-4) && near(got[1], WANT[1], 1.5e-4);
        // The clipboard holds 8 bit, a paste in fude still brings back every step.
        self.deep_doc(64, 64, d);
        self.fill_rect([10.0, 10.0], [50.0, 50.0], C);
        self.actions.push(Action::Copy);
        self.actions.push(Action::Paste);
        self.test_frame();
        let fine = self.canvas.pick(&mut self.gpu, 30, 30, false).unwrap_or_default();
        let pasted = self.canvas.layers.len() == 2 && near(fine, C, 2e-5);
        if let Some(c) = &mut self.test_clipboard {
            c.2.fill(255);
        }
        self.actions.push(Action::Paste);
        self.test_frame();
        let other = near(self.canvas.pick(&mut self.gpu, 30, 30, false).unwrap_or_default(), [1.0; 3], 0.0);
        check(
            r,
            conv && pasted && other,
            &format!("{}: converting to Display P3 and Adobe RGB matches LittleCMS within 0.00015 ({:?}, {:?}), copy and paste keep {C:?} as {:?}, a new clipboard picture wins", d.name(), &got[0][..3], &got[1][..3], &fine[..3]),
        );
    }

    /// Every tool that has its own pipeline, once in 8 bit and once deep.
    fn same_as_8_bit(&mut self, d: Depth, r: &mut String, check: Check) {
        let old = (self.brush.clone(), self.tool, self.color, self.bg);
        let mut shots: [Vec<Vec<u8>>; 2] = [Vec::new(), Vec::new()];
        let mut names = Vec::new();
        for (k, depth) in [Depth::U8, d].into_iter().enumerate() {
            names.clear();
            self.new_document_in(320, 240, Some([0.9, 0.85, 0.7]), depth);
            self.test_frame();
            self.brush = Brush { size: 30.0, hardness: 0.4, flow: 0.7, opacity: 0.8, spacing: 0.08, smoothing: 0.0, ..Brush::base("Test") };
            self.tool = Tool::Brush;
            let mut snap = |a: &mut App, name: &'static str| {
                a.test_frame();
                names.push(name);
                shots[k].push(a.canvas.read_composite(&mut a.gpu));
            };
            self.set_color([0.7, 0.2, 0.15]);
            self.pressure_line([30.0, 40.0], [280.0, 60.0], 0.7);
            snap(self, "brush");
            self.brush.smudge = true;
            self.brush.paint_load = 0.3;
            self.pressure_line([60.0, 20.0], [70.0, 200.0], 0.8);
            self.brush.smudge = false;
            snap(self, "smudge");
            self.tool = Tool::Eraser;
            self.pressure_line([200.0, 10.0], [210.0, 100.0], 0.5);
            snap(self, "eraser");
            self.tool = Tool::Gradient;
            (self.grad.shape, self.grad_clear, self.grad_opacity) = (0, true, 0.6);
            self.pressure_line([40.0, 230.0], [40.0, 120.0], 1.0);
            snap(self, "gradient");
            for (tool, y) in [(Tool::Clone, 150.0), (Tool::Heal, 190.0)] {
                self.tool = tool;
                self.alt_click([100.0, 50.0]);
                self.pressure_line([150.0, y], [260.0, y], 1.0);
            }
            snap(self, "clone and heal");
            self.tool = Tool::Tone;
            self.pressure_line([100.0, 60.0], [250.0, 70.0], 0.9);
            snap(self, "dodge");
            // From here on both start from the same picture, so what 8 bit rounded before
            // is not taken for a difference.
            let same: Vec<u8> = (0..320 * 240u32)
                .flat_map(|i| {
                    let (x, y) = ((i % 320) as f32, (i / 320) as f32);
                    let a = 255.0 * (1.0 - (x - 160.0).abs() / 200.0);
                    [(x * 0.07).sin() * 0.5 + 0.5, (y * 0.05).cos() * 0.5 + 0.5, (x + y) / 560.0, 1.0].map(|v| (v * a) as u8)
                })
                .collect();
            let a = self.canvas.active;
            self.canvas.upload_layer(&self.gpu, a, &Depth::U8.converted(same, depth));
            use crate::canvas::Filter as F;
            let fx = |k: crate::fx::Kind, set: &[f32]| {
                let mut v = k.start();
                v[..set.len()].copy_from_slice(set);
                F::Fx(crate::fx::Fx::new(k, v))
            };
            for (name, f) in [
                ("blur", fx(crate::fx::Kind::Blur, &[6.0])),
                ("sharpen", fx(crate::fx::Kind::Sharpen, &[0.8])),
                ("unsharp mask", fx(crate::fx::Kind::Unsharp, &[4.0, 70.0, 5.0])),
                ("motion blur", fx(crate::fx::Kind::Motion, &[30.0, 12.0])),
                ("hue and saturation", F::HueSat { hue: 40.0, sat: 0.2, light: 0.05 }),
                ("contrast", F::BrightContrast { bright: 0.1, contrast: 0.2 }),
                ("invert", F::Invert),
                ("pixelate", fx(crate::fx::Kind::Pixelate, &[8.0])),
            ] {
                self.canvas.preview_filter(&mut self.gpu, f);
                self.canvas.apply_preview(&mut self.gpu, "Filter");
                snap(self, name);
                // The next one starts from the same picture, not from this one's rounding.
                self.actions.push(Action::Undo);
                self.test_frame();
            }
            self.actions.push(Action::Transform);
            self.test_frame();
            if let Some(x) = &mut self.canvas.xform {
                (x.sx, x.sy, x.center[0]) = (0.8, 0.7, x.center[0] + 10.0);
            }
            self.actions.push(Action::TransformApply);
            snap(self, "transform");
            // Every blend mode, over what is there.
            self.actions.push(Action::NewLayer);
            self.test_frame();
            self.fill_rect([20.0, 20.0], [300.0, 220.0], [0.35, 0.6, 0.8]);
            let a = self.canvas.active;
            self.canvas.layers[a].opacity = 0.7;
            for (i, name) in crate::canvas::BLEND_NAMES.iter().enumerate() {
                self.canvas.layers[a].blend = i as u32;
                self.canvas.mark_all_dirty();
                snap(self, name);
            }
            self.canvas.layers[a].blend = 0;
            let mut st = crate::style::Style::default();
            st.fx.iter_mut().for_each(|f| f.on = true);
            self.canvas.apply_style(Some(st), "Layer style");
            snap(self, "layer style");
            self.actions.push(Action::Undo);
            self.test_frame();
        }
        let mut worst: Vec<(u8, usize, &str)> = names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let diff = shots[0][i].iter().zip(&shots[1][i]).map(|(a, b)| a.abs_diff(*b));
                (diff.clone().max().unwrap_or(255), diff.filter(|v| *v > 3).count(), *n)
            })
            .collect();
        worst.sort_by(|a, b| b.cmp(a));
        // 8 bit rounds after every step; modes that divide or switch at a threshold make
        // more of that, but only in few places.
        let far = worst.iter().filter(|w| w.1 > 320 * 240 * 4 / 100).count();
        check(
            r,
            names.len() > 40 && far == 0,
            &format!("{}: {} tools, filters, blend modes and a layer style look as in 8 bit; farthest (difference, places over 3, what): {:?}", d.name(), names.len(), &worst[..5]),
        );
        (self.brush, self.tool, self.color, self.bg) = old;
    }

    /// The new document dialog, Image > Bit depth, undo, and what is refused.
    fn depth_ui_checks(&mut self, dir: &Path, r: &mut String, check: Check) {
        self.new_document_in(400, 300, Some([0.5, 0.25, 0.75]), Depth::U8);
        self.test_frame();
        self.canvas.active = 0;
        let was = self.canvas.read_raw(&self.gpu, 0);
        let bytes = self.canvas.layers[0].tex.bytes();
        let menu = |a: &mut App, d: Depth| {
            a.actions.push(Action::Color(Cmd::Depth(d)));
            a.test_frame();
        };
        menu(self, Depth::U16);
        let up = self.canvas.depth == Depth::U16 && self.canvas.layers[0].tex.bytes() == 2 * bytes && off(Depth::U16, &self.canvas.read_raw(&self.gpu, 0), &Depth::U8.converted(was.clone(), Depth::U16)) == 0.0;
        menu(self, Depth::F32);
        let float = self.canvas.depth == Depth::F32 && self.canvas.layers[0].tex.bytes() == 4 * bytes;
        self.set_color([0.2, 0.9, 0.1]);
        self.tool = Tool::Brush;
        self.pressure_line([50.0, 50.0], [200.0, 60.0], 1.0);
        let painted = self.canvas.read_raw(&self.gpu, 0);
        for _ in 0..3 {
            self.actions.push(Action::Undo);
        }
        self.test_frame();
        let undone = self.canvas.depth == Depth::U8 && self.canvas.read_raw(&self.gpu, 0) == was;
        for _ in 0..3 {
            self.actions.push(Action::Redo);
        }
        self.test_frame();
        let redone = self.canvas.depth == Depth::F32 && self.canvas.read_raw(&self.gpu, 0) == painted;
        menu(self, Depth::U8);
        let down = self.canvas.depth == Depth::U8 && off(Depth::U8, &self.canvas.read_raw(&self.gpu, 0), &Depth::F32.converted(painted, Depth::U8)) < 1.01 / 255.0;
        check(
            r,
            up && float && undone && redone && down,
            &format!("Image, Bit depth: 8 to 16 to 32 bit, a stroke, three undos and redos, and back to 8 bit ({up} {float} {undone} {redone} {down})"),
        );

        // Drawings of an animation change along, all of them.
        let paint = |app: &mut App, c: [f32; 3]| app.fill_rect([10.0, 10.0], [40.0, 40.0], c);
        self.new_document(64, 64, None);
        self.test_frame();
        menu(self, Depth::U8);
        self.cmd(crate::anim::Cmd::Animate);
        paint(self, [0.5, 0.25, 0.75]);
        self.cmd(crate::anim::Cmd::New);
        paint(self, [0.2, 0.4, 0.6]);
        let eight = self.frames_seen();
        let kinds = |app: &App| app.canvas.layers.iter().filter_map(|l| l.track.as_ref()).flat_map(|t| t.keys.iter()).filter(|k| !k.cel.rect.is_empty()).map(|k| k.cel.depth).collect::<Vec<_>>();
        let mut bad = Vec::new();
        let mut look = |app: &mut App, d: Depth, way: &str| {
            // Going over the frames packs the one that was on screen, too.
            let seen = app.frames_seen();
            let off = seen.iter().zip(&eight).map(|(a, b)| super::styles::biggest_diff(a, b)).max().unwrap_or(255);
            if app.canvas.depth != d || kinds(app) != [d; 2] || seen.len() != eight.len() || off > 1 {
                bad.push(format!("{way} {d:?}: {:?}, drawings {:?}, off by {off}", app.canvas.depth, kinds(app)));
            }
        };
        for d in [Depth::U16, Depth::F32, Depth::U8] {
            menu(self, d);
            look(self, d, "to");
        }
        for d in [Depth::F32, Depth::U16, Depth::U8] {
            self.act(Action::Undo);
            look(self, d, "back to");
        }
        check(r, bad.is_empty(), &format!("the drawings of an animation change their depth with the document ({bad:?})"));

        // The dialog. Files of 8 bit documents stay readable for older versions.
        self.new_document_in(64, 64, None, Depth::U8);
        let _ = crate::io::save_fude(&dir.join("v5.fude"), &self.collect_doc());
        let version = |n: &str| std::fs::read(dir.join(n)).ok().and_then(|b| b.get(4).copied());
        let versions = (version("v5.fude"), version("deep-16.fude"), version("deep-32.fude"));
        self.actions.push(Action::NewConfirmed);
        self.test_frame();
        let std = matches!(&self.dialog, Dialog::NewDoc { depth: Depth::U8, .. });
        if let Dialog::NewDoc { w, h, depth, .. } = &mut self.dialog {
            (*w, *h, *depth) = (200, 100, Depth::U16);
        }
        self.test_frame();
        let _ = self.shot(&dir.join("new-16-bit.png"));
        self.test_events.push(crate::ui::key_event(egui::Key::Enter));
        self.test_frame();
        self.test_frame();
        check(
            r,
            std && versions == (Some(5), Some(6), Some(6)) && self.canvas.depth == Depth::U16 && (self.canvas.w, self.canvas.h) == (200, 100),
            &format!("the new canvas dialog starts at 8 bit and makes a 16 bit document; .fude versions for 8, 16 and 32 bit {versions:?}"),
        );
    }

    /// Float colours brighter than white.
    /// Fill, file and shape layers and the time lapse in a deep document.
    fn computed_layers(&mut self, d: Depth, dir: &Path, r: &mut String, check: Check) {
        const C: [f32; 3] = [0.5012, 0.2503, 0.7504];
        let one = if d == Depth::U16 { 1.01 / 65535.0 } else { 2e-6 };
        let near = |a: [f32; 4], b: [f32; 3], t: f32| (0..3).all(|k| (a[k] - b[k]).abs() <= t);
        self.deep_doc(256, 64, d);
        self.canvas.add_fill(&self.gpu, Fill::Color(C));
        self.test_frame();
        let colour = d.get(&self.canvas.read_composite_raw(&mut self.gpu)[(20 * 256 + 9) * d.bytes()..]);
        let mut soft = Fill::new(1, [0.4; 3], [0.42; 3]);
        if let Fill::Gradient(g) = &mut soft {
            g.angle = 0.0;
        }
        self.canvas.add_fill(&self.gpu, soft);
        self.test_frame();
        let was = self.canvas.read_composite_raw(&mut self.gpu);
        let n = steps(d, &was[..256 * d.bytes()]);
        let _ = self.canvas.convert_depth(&mut self.gpu, Depth::U8);
        self.test_frame();
        let low = off(Depth::U8, &self.canvas.read_composite(&mut self.gpu), &d.converted(was.clone(), Depth::U8));
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.canvas.read_composite_raw(&mut self.gpu) == was;
        check(
            r,
            near(colour, C, one) && n > 200 && low < 2.01 / 255.0 && back,
            &format!("{}: a colour fill is exact ({colour:?}), a gradient fill over 2% has {n} steps; in 8 bit {:.1} steps off, undo is exact ({back})", d.name(), low * 255.0),
        );

        // The selection has nothing to do with the depth: it stays.
        let (w, h) = (self.canvas.w, self.canvas.h);
        let half: Vec<u8> = (0..w * h).map(|k| if k % w < w / 2 { 255 } else { 0 }).collect();
        self.set_selection_mask(half, crate::raster::SelMode::Replace);
        let had = self.canvas.sel.as_ref().map(|s| s.bounds);
        let _ = self.canvas.convert_depth(&mut self.gpu, Depth::U8);
        let kept = self.canvas.sel.as_ref().map(|s| s.bounds);
        self.actions.push(Action::Undo);
        self.test_frame();
        let after = self.canvas.sel.as_ref().map(|s| s.bounds);
        self.actions.push(Action::Deselect);
        self.test_frame();
        check(r, had.is_some() && kept == had && after == had, &format!("{}: the selection survives a change of the bit depth and its undo", d.name()));

        // Brush tips and patterns made from the picture: straight 8 bit, also where it is
        // half clear.
        let mut same = true;
        for d in [Depth::U8, d] {
            self.deep_doc(64, 64, d);
            self.canvas.upload_layer(&self.gpu, 0, &pixels(d, 64 * 64, |_| [0.4, 0.2, 0.1, 0.5]));
            self.canvas.mark_all_dirty();
            self.pattern = None;
            self.actions.push(Action::DefinePattern);
            self.test_frame();
            let px = self.pattern.take().and_then(|p| image::load_from_memory(&p).ok()).map(|p| p.into_rgba8().into_raw()).unwrap_or_default();
            same &= px.len() == 64 * 64 * 4 && px.chunks_exact(4).all(|p| p.iter().zip([204u8, 102, 51, 128]).all(|(a, b)| a.abs_diff(b) <= 1));
        }
        check(r, same, &format!("{}: a pattern taken from a half clear picture has its true colours, as in 8 bit", d.name()));

        // A linked file with 16 bits, shown as it is, mirrored and back.
        let (w, h) = (100u32, 40u32);
        let ramp = pixels(Depth::U16, w * h, |i| [0.4 + i as f32 * 5e-6, 0.3, 0.2, 1.0]);
        let file = dir.join("linked-16.png");
        let _ = crate::io::export_png16(&file, ramp.clone(), Depth::U16, w, h, &None);
        self.deep_doc(200, 100, d);
        self.place_file(&file);
        self.test_frame();
        let i = self.canvas.active;
        let want = Depth::U16.converted(ramp, d);
        let shown = |a: &mut App| {
            let all = a.canvas.read_raw(&a.gpu, i);
            let row = |y: usize| all[((30 + y) * 200 + 50) * d.bytes()..][..w as usize * d.bytes()].to_vec();
            (0..h as usize).flat_map(row).collect::<Vec<u8>>()
        };
        let placed = off(d, &shown(self), &want);
        self.canvas.flip_source(&mut self.gpu, true);
        let turned: Vec<u8> = want.chunks_exact(w as usize * d.bytes()).flat_map(|r| r.chunks_exact(d.bytes()).rev().flatten().copied()).collect();
        let flipped = off(d, &shown(self), &turned);
        self.actions.push(Action::Undo);
        self.test_frame();
        // The document changes its depth, then the file is read again in the new one.
        let _ = self.canvas.convert_depth(&mut self.gpu, Depth::U8);
        self.actions.push(Action::Undo);
        self.test_frame();
        let again = self.wait_until(|a| a.canvas.file_layers().all(|(_, f)| !f.stale)).is_some();
        let again = again && off(d, &shown(self), &want) <= one;
        // A shape, in 8 bit colours.
        self.vector.look.fill = [1.0, 0.0, 0.0];
        let v = Vector { paths: vec![Shape::ellipse([20.0, 20.0], [180.0, 80.0])], fill_on: true, line_on: false, ..self.vector.look.clone() };
        self.canvas.add_vector(&self.gpu, v);
        self.test_frame();
        let shape = self.canvas.pick(&mut self.gpu, 100, 50, true).unwrap_or_default();
        check(
            r,
            placed <= one && flipped <= one && again && near(shape, [1.0, 0.0, 0.0], 1e-3),
            &format!("{}: a linked 16 bit file is {placed:.7} off, mirrored {flipped:.7}, read again after converting ({again}); a shape is drawn ({shape:?})", d.name()),
        );

        // The time lapse plays the same picture in 8 bit.
        self.deep_doc(256, 192, d);
        self.canvas.lapse_toggle(&self.gpu);
        (self.tool, self.color) = (Tool::Brush, [0.8, 0.2, 0.1]);
        self.pressure_line([40.0, 40.0], [200.0, 60.0], 1.0);
        self.pressure_line([40.0, 90.0], [200.0, 110.0], 1.0);
        self.actions.push(Action::Undo);
        self.test_frame();
        self.canvas.preview_filter(&mut self.gpu, crate::canvas::Filter::Fx(crate::fx::Fx::new(crate::fx::Kind::Blur, [2.0; 8])));
        self.canvas.apply_preview(&mut self.gpu, "Gaussian blur");
        self.canvas.add_fill(&self.gpu, Fill::new(1, [0.4; 3], [0.42; 3]));
        self.actions.push(Action::Undo);
        self.test_frame();
        let _ = self.canvas.convert_depth(&mut self.gpu, Depth::U8);
        self.pressure_line([40.0, 140.0], [200.0, 150.0], 1.0);
        self.test_frame();
        let painted = self.canvas.read_composite(&mut self.gpu).chunks_exact(4).filter(|p| p[3] > 0).count();
        let (_, most) = self.lapse_off();
        self.canvas.lapse = None;
        check(r, painted > 1000 && most <= 2, &format!("{}: a time lapse ends as the picture did ({painted} pixels painted, {most} of 255 off at most)", d.name()));
    }

    /// Fill, file and shape layers one by one: made in the document's depth, there and back
    /// through 8 bit with undo and redo, saved and opened.
    fn computed_files(&mut self, d: Depth, dir: &Path, r: &mut String, check: Check) {
        let file = dir.join("computed-16.png");
        let ramp = pixels(Depth::U16, 100 * 40, |i| [0.4 + i as f32 * 5e-6, 0.3, 0.2, 1.0]);
        let _ = crate::io::export_png16(&file, ramp, Depth::U16, 100, 40, &None);
        for (k, name) in ["fill", "file", "shape"].into_iter().enumerate() {
            self.deep_doc(200, 100, d);
            match k {
                0 => {
                    let mut soft = Fill::new(1, [0.4; 3], [0.42; 3]);
                    if let Fill::Gradient(g) = &mut soft {
                        g.angle = 0.0;
                    }
                    self.canvas.add_fill(&self.gpu, soft);
                }
                1 => self.place_file(&file),
                _ => {
                    let v = Vector { paths: vec![Shape::ellipse([20.0, 20.0], [180.0, 80.0])], fill_on: true, ..Default::default() };
                    self.canvas.add_vector(&self.gpu, v);
                }
            }
            self.test_frame();
            let i = self.canvas.active;
            let format = |a: &App| a.canvas.layers.get(i).map(|l| l.tex.texture.format());
            let kind = |a: &App| a.canvas.layers.get(i).map(|l| (l.fill.is_some(), l.source.is_some()));
            let settled = |a: &mut App| {
                a.test_frame();
                let _ = a.wait_until(|a| a.canvas.file_layers().all(|(_, f)| !f.stale));
                a.test_frame();
                a.canvas.read_composite_raw(&mut a.gpu)
            };
            let was = settled(self);
            let steps = steps(d, &was[50 * 200 * d.bytes()..][..200 * d.bytes()]);
            let made = (format(self), kind(self));
            self.actions.push(Action::Color(Cmd::Depth(Depth::U8)));
            let low = settled(self);
            let eight = format(self) != made.0 && off(Depth::U8, &low, &d.converted(was.clone(), Depth::U8)) < 2.01 / 255.0;
            self.actions.push(Action::Undo);
            let undone = settled(self) == was && format(self) == made.0;
            self.actions.push(Action::Redo);
            // The file is read again and rounds to 8 bit on its own, half a step to either side.
            let redone = off(Depth::U8, &settled(self), &low) * 255.0;
            self.actions.push(Action::Undo);
            let _ = settled(self);
            let path = dir.join(format!("computed-{name}-{}.fude", d.bits()));
            let saved = crate::io::save_fude(&path, &self.collect_doc()).is_ok();
            self.open_path(path);
            let opened = settled(self) == was && self.canvas.depth == d && (format(self), kind(self)) == made;
            check(
                r,
                steps > [50, 20, 1][k] && eight && undone && redone < if k == 1 { 1.01 } else { 0.01 } && saved && opened,
                &format!("{}: a {name} layer has {steps} steps in a row, to 8 bit ({eight}), undone ({undone}), redone ({redone:.0} of 255 off), saved and opened ({opened})", d.name()),
            );
        }
        // The film says that it is coarser than the picture.
        self.deep_doc(64, 64, d);
        self.actions.push(Action::LapseRecord);
        self.test_frame();
        let deep = self.status_text().to_string();
        self.canvas.lapse = None;
        self.deep_doc(64, 64, Depth::U8);
        self.actions.push(Action::LapseRecord);
        self.test_frame();
        let plain = !self.status_text().contains("8 bit");
        self.canvas.lapse = None;
        check(r, plain && deep.contains("8 bit") && deep.contains(d.name()), &format!("{}: recording a time lapse says what it leaves out ({deep})", d.name()));
    }

    fn beyond_white(&mut self, dir: &Path, r: &mut String, check: Check) {
        let d = Depth::F32;
        self.deep_doc(64, 64, d);
        let px = pixels(d, 64 * 64, |i| [2.0, 1.5, 0.5, 1.0].map(|v| if i % 64 < 32 { v } else { v * 0.5 }));
        self.canvas.upload_layer(&self.gpu, 0, &px);
        self.canvas.mark_all_dirty();
        let at = |a: &mut App, x: usize| {
            let d = a.canvas.depth;
            d.get(&a.canvas.read_composite_raw(&mut a.gpu)[(30 * 64 + x) * d.bytes()..])
        };
        let shown = at(self, 10);
        // A stroke next to it, an undo, a transform and a blur leave the light alone.
        self.tool = Tool::Brush;
        self.pressure_line([50.0, 10.0], [55.0, 20.0], 1.0);
        self.actions.push(Action::Undo);
        self.canvas.preview_filter(&mut self.gpu, crate::canvas::Filter::Fx(crate::fx::Fx::new(crate::fx::Kind::Blur, [2.0; 8])));
        self.canvas.apply_preview(&mut self.gpu, "Gaussian blur");
        self.test_frame();
        let blurred = at(self, 10);
        self.actions.push(Action::Undo);
        self.test_frame();
        // LittleCMS goes on past white the same way.
        self.set_profile(icc::builtin(1), Some((Intent::Relative, true)));
        self.test_frame();
        let p3 = at(self, 10);
        self.actions.push(Action::Undo);
        self.test_frame();
        let near = |a: [f32; 4], b: [f32; 3], t: f32| (0..3).all(|k| (a[k] - b[k]).abs() <= t);
        const C: [f32; 3] = [2.0, 1.5, 0.5];
        let path = dir.join("hdr.psd");
        let _ = std::fs::remove_file(&path);
        self.export(path.clone(), "psd");
        let _ = self.save_rx.recv_timeout(std::time::Duration::from_secs(20));
        self.open_path(path);
        self.test_frame();
        let file = at(self, 10);
        self.actions.push(Action::Color(Cmd::Depth(Depth::U8)));
        self.test_frame();
        let cut = at(self, 10);
        check(
            r,
            near(shown, C, 1e-6) && near(blurred, C, 1e-5) && near(p3, [1.924, 1.5202, 0.7106], 2e-3) && near(file, C, 1e-4) && near(cut, [1.0, 1.0, 0.5], 0.51 / 255.0),
            &format!("32 bit keeps colours beyond white: {shown:?}, blurred {blurred:?}, in Display P3 {p3:?} (LittleCMS [1.924, 1.5202, 0.7106]), from a PSD {file:?}, in 8 bit {cut:?}"),
        );
    }
}
