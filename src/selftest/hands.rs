//! Self test checks for the colour tools, gradients, palettes, the mixing pad and what the
//! hands do while painting. Part 14, called from area.rs.

use std::path::Path;

use winit::event::{MouseButton, TouchPhase};
use winit::keyboard::ModifiersState;

use super::styles::near;
use crate::app::{Action, App, Dialog, Palette, Pointer, Src, Tool};
use crate::brush::Sample;
use crate::colours::{self, Mask};
use crate::mixer::Hand;
use crate::pen::{PenEvent, PenPhase};

type Check<'a> = &'a mut dyn FnMut(&mut String, bool, &str);

fn off(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).fold(0.0, f32::max)
}

impl App {
    /// The colour panel: disc, mask, harmonies, sliders and shades.
    pub(super) fn area_colour(&mut self, dir: &Path, r: &mut String, check: Check) {
        let (mode, before) = (self.ui.color_mode, self.color);
        self.area_page(300, 200);
        self.ui.color_mode = 0;
        self.colour.disc = true;
        self.colour.harmony = 2;
        self.set_color([0.9, 0.3, 0.2]);
        self.test_frame();
        self.test_frame();
        let at = self.colour.at;
        let spot = |h: f32, s: f32| {
            let p = colours::on_disc(h, s);
            at.center() + egui::vec2(p[0], p[1]) * (at.width() * 0.5 - 4.0)
        };
        self.click(spot(0.25, 0.8));
        let free = self.hsv;
        self.colour.mask = Some(Mask::preset(2));
        self.test_frame();
        self.click(spot(0.25, 0.8));
        let held = self.hsv;
        let ok = (free[0] - 0.25).abs() < 0.02 && (free[1] - 0.8).abs() < 0.03 && held[1] < 0.3;
        check(r, ok, &format!("the disc picks hue and saturation, a gamut mask keeps them inside ({free:?}, {held:?})"));
        let _ = self.shot(&dir.join("colour_disc.png"));
        self.colour.mask = None;
        self.colour.disc = false;
        self.colour.models = 0b11111;
        for (k, name) in [(1u8, "sliders"), (2, "shades"), (0, "wheel")] {
            self.ui.color_mode = k;
            let _ = self.shot(&dir.join(format!("colour_{name}.png")));
        }
        // Every model leads to the same colour, and the panels only look.
        let c = [0.62, 0.35, 0.18];
        self.set_color(c);
        self.ui.color_mode = 1;
        self.test_frame();
        let worst = (0..5).map(|m| off(colours::from_model(m, self.colour.sliders.vals[m]), c)).fold(0.0, f32::max);
        check(r, worst < 0.004 && off(self.color, c) < 1e-6, &format!("the sliders of all five models show the same colour (off by {worst:.4})"));
        (self.ui.color_mode, self.colour.models) = (mode, 0b01001);
        self.set_color(before);
    }

    pub(super) fn area_gradients(&mut self, dir: &Path, r: &mut String, check: Check) {
        let keep = (self.grad.clone(), self.grad_clear, self.grad_opacity);
        self.area_page(200, 120);
        self.set_color([0.0; 3]);
        self.bg = [1.0; 3];
        (self.grad, self.grad_clear, self.grad_opacity) = (Default::default(), false, 1.0);
        self.tool = Tool::Gradient;
        let drag = [[50.0, 60.0], [100.0, 60.0], [150.0, 60.0]];
        // Shape, repeat, reversed, a pixel and how white it has to be there.
        let runs: [(u8, u8, bool, [i32; 2], f32, &str); 9] = [
            (0, 0, false, [100, 20], 0.5, "linear"),
            (1, 0, false, [50, 110], 0.5, "radial"),
            (2, 0, false, [50, 100], 0.25, "angle"),
            (3, 0, false, [0, 30], 0.5, "reflected"),
            (4, 0, false, [75, 85], 0.5, "diamond"),
            (0, 0, false, [175, 60], 1.0, "beyond the end"),
            (0, 1, false, [175, 60], 0.25, "repeated"),
            (0, 2, false, [175, 60], 0.75, "there and back"),
            (0, 0, true, [75, 60], 0.75, "reversed"),
        ];
        let mut bad = Vec::new();
        for (shape, repeat, reverse, [x, y], want, name) in runs {
            (self.grad.shape, self.grad.repeat, self.grad.reverse) = (shape, repeat, reverse);
            self.area_drag(&drag);
            let p = self.layer_px(x, y);
            if (p[0] as f32 / 255.0 - want).abs() > 0.02 || p[3] != 255 {
                bad.push(format!("{name}: {p:?} instead of {want}"));
            }
            self.area_do(Action::Undo);
        }
        check(r, bad.is_empty(), &format!("gradients in five shapes, repeated, there and back, reversed {bad:?}"));

        self.grad = Default::default();
        let three = vec![(0.5, [0.0, 1.0, 0.0, 1.0]), (0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 0.0])];
        self.set_tool_gradient("Three".into(), three);
        self.area_drag(&drag);
        let (a, b, c, d) = (self.layer_px(20, 60), self.layer_px(75, 60), self.layer_px(100, 60), self.layer_px(125, 60));
        let ok = near(a, [255, 0, 0], 1) && near(b, [127, 127, 0], 4) && near(c, [2, 252, 0], 4) && d[3].abs_diff(127) < 4 && self.layer_px(180, 60)[3] == 0;
        check(r, ok, &format!("a gradient of three colours that ends transparent ({a:?} {b:?} {c:?} {d:?})"));
        self.area_do(Action::Undo);

        // Selection and locked transparency.
        self.grad.own = None;
        self.sel_rect([0.0, 0.0], [100.0, 120.0]);
        self.area_drag(&drag);
        let ok = self.layer_px(99, 60)[3] == 255 && self.layer_px(101, 60)[3] == 0;
        self.area_do(Action::Undo);
        self.area_do(Action::Deselect);
        self.fill_rect([80.0, 20.0], [120.0, 100.0], [1.0, 0.0, 0.0]);
        self.set_color([0.0; 3]);
        let i = self.canvas.active;
        self.canvas.layers[i].lock_alpha = true;
        self.area_drag(&drag);
        let (p, q) = (self.layer_px(100, 60), self.layer_px(60, 60));
        self.canvas.layers[i].lock_alpha = false;
        check(r, ok && near(p, [129, 129, 129], 4) && p[3] == 255 && q[3] == 0, &format!("a gradient stays inside the selection and on what is painted ({p:?} {q:?})"));

        // A file, the collection and the window.
        let n = self.gradients().len();
        let f = dir.join("dusk.ggr");
        let text = "GIMP Gradient\nName: Dusk\n2\n0.0 0.25 0.5 1.0 0.0 0.0 1.0 0.0 1.0 0.0 1.0 0 0\n0.5 0.75 1.0 0.0 1.0 0.0 1.0 0.0 0.0 1.0 1.0 0 0\n";
        let _ = std::fs::write(&f, text);
        self.import_gradient_file(&f);
        self.import_gradient_file(&f);
        let names: Vec<String> = self.gradients()[n..].iter().map(|g| g.0.clone()).collect();
        let stops = self.gradients().last().map_or(0, |g| g.1.len());
        let _ = std::fs::write(&f, "8BGR nonsense");
        self.import_gradient_file(&f);
        let ok = names == ["Dusk", "Dusk 2"] && stops >= 3 && self.gradients().len() == n + 2;
        check(r, ok, &format!("gradients from a file join the collection, a broken file does not ({names:?}, {stops} colours)"));
        let got = self.gradients()[n].clone();
        self.set_tool_gradient(got.0, got.1);
        self.area_do(Action::EditGradient);
        let open = matches!(self.dialog, Dialog::Gradient(_));
        // The window fades in.
        (0..15).for_each(|_| drop(self.test_frame()));
        let _ = self.shot(&dir.join("gradient_window.png"));
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, open, "the gradient window opens");
        self.gradients().truncate(n);
        (self.grad, self.grad_clear, self.grad_opacity) = keep;
        self.tool = Tool::Brush;
    }

    pub(super) fn area_palettes(&mut self, dir: &Path, r: &mut String, check: Check) {
        let (n, sel) = (self.palettes.len(), self.palette_sel);
        let p = Palette { name: "Harbour".into(), colors: vec![[1.0, 0.0, 0.0], [0.2, 0.6, 0.4], [0.0, 0.0, 0.2], [1.0, 1.0, 1.0]] };
        let mut bad = Vec::new();
        for ext in ["gpl", "aco", "ase"] {
            let f = dir.join(format!("Harbour.{ext}"));
            self.write_palette(&p, &f);
            self.import_palette_file(&f);
            let q = self.palettes.last().cloned();
            let same = q.as_ref().is_some_and(|q| q.name == p.name && q.colors.len() == 4 && q.colors.iter().zip(&p.colors).all(|(a, b)| off(*a, *b) < 0.003));
            if !same || self.palettes.len() != n + 1 {
                bad.push(format!("{ext}: {q:?}"));
            }
            self.palettes.truncate(n);
            // Cut short it gives a message or fewer colours.
            let d = std::fs::read(&f).unwrap_or_default();
            let _ = std::fs::write(&f, &d[..d.len() / 2]);
            self.import_palette_file(&f);
            self.palettes.truncate(n);
        }
        check(r, bad.is_empty(), &format!("palettes go to .gpl, .aco and .ase and come back {bad:?}"));

        self.area_page(200, 120);
        self.fill_rect([0.0, 0.0], [100.0, 120.0], [0.8, 0.1, 0.1]);
        self.fill_rect([100.0, 0.0], [150.0, 120.0], [0.1, 0.2, 0.7]);
        self.area_do(Action::PaletteFromPicture);
        let all = self.palettes.last().map(|p| p.colors.clone()).unwrap_or_default();
        self.sel_rect([110.0, 10.0], [140.0, 100.0]);
        self.area_do(Action::PaletteFromPicture);
        let one = self.palettes.last().map(|p| p.colors.clone()).unwrap_or_default();
        self.area_do(Action::Deselect);
        let has = |v: &[[f32; 3]], c| v.iter().any(|q| off(*q, c) < 0.01);
        let ok = self.palettes.len() == n + 2 && all.len() == 3 && has(&all, [0.8, 0.1, 0.1]) && has(&all, [1.0; 3]) && one.len() == 1 && has(&one, [0.1, 0.2, 0.7]);
        check(r, ok, &format!("a palette from the picture, or from what is selected ({all:?}, {one:?})"));
        self.palettes.truncate(n);
        self.palette_sel = sel;
    }

    fn pad_px(&mut self, x: i32, y: i32) -> [u8; 4] {
        self.mixer.canvas().and_then(|c| c.pick(&mut self.gpu, x, y, false)).unwrap_or([0.0; 4]).map(|v| (v * 255.0).round() as u8)
    }

    fn pad_line(&mut self, a: [f32; 2], b: [f32; 2]) {
        let s = |t: f32| Sample { x: a[0] + (b[0] - a[0]) * t, y: a[1] + (b[1] - a[1]) * t, pressure: 1.0, ..Default::default() };
        self.mixer_down(s(0.0));
        for i in 1..=20 {
            self.mixer_to(s(i as f32 / 20.0));
        }
        self.test_frame();
        self.mixer_up();
        self.test_frame();
    }

    pub(super) fn area_mixer(&mut self, dir: &Path, r: &mut String, check: Check) {
        let (mode, brush, color) = (self.ui.color_mode, self.brush.clone(), self.color);
        self.area_page(300, 200);
        let steps = self.canvas.undo.len();
        self.ui.color_mode = 3;
        self.test_frame();
        self.brush = crate::brush::Brush { hardness: 1.0, smoothing: 0.0, size_pressure: 0.0, flow: 1.0, flow_pressure: 0.0, opacity: 1.0, ..crate::brush::Brush::base("Test") };
        self.mixer.hand = Hand::Paint;
        self.set_color([0.9, 0.1, 0.1]);
        self.pad_line([60.0, 100.0], [140.0, 100.0]);
        self.set_color([0.1, 0.1, 0.9]);
        self.pad_line([180.0, 100.0], [260.0, 100.0]);
        let (a, gap, b) = (self.pad_px(80, 100), self.pad_px(160, 60), self.pad_px(240, 100));
        check(r, near(a, [230, 26, 26], 3) && near(b, [26, 26, 230], 3) && gap[3] == 0, &format!("the brush paints on the mixing pad ({a:?} {b:?})"));
        self.mixer.hand = Hand::Blend;
        self.pad_line([100.0, 100.0], [230.0, 100.0]);
        let mixed: Vec<i32> = (150..260).filter(|x| { let m = self.pad_px(*x, 100); m[0] > 50 && m[2] > 50 && m[3] > 200 }).collect();
        let at = mixed.get(mixed.len() / 2).copied().unwrap_or(190);
        let m = self.pad_px(at, 100);
        check(r, mixed.len() > 8, &format!("blending mixes one paint into the other ({} px wide, {m:?})", mixed.len()));
        let _ = self.shot(&dir.join("mixing_pad.png"));
        // Out of sight it leaves video memory, and comes back as it was.
        self.ui.color_mode = 0;
        self.test_frame();
        let gone = self.mixer.canvas().is_none();
        self.ui.color_mode = 3;
        self.test_frame();
        let back = self.pad_px(at, 100);
        check(r, gone && back == m && self.canvas.undo.len() == steps, &format!("the pad is put away with its tab and keeps its paint ({back:?})"));
        (self.ui.color_mode, self.brush, self.mixer) = (mode, brush, Default::default());
        self.set_color(color);
        self.test_frame();
    }

    /// A stroke held at its end.
    fn held(&mut self, pts: &[[f32; 2]]) {
        self.pointer_down(self.pen(pts[0], 0.8));
        for p in &pts[1..] {
            self.pointer_move(self.pen(*p, 0.8));
        }
        self.quick_wait();
        self.quick_tick();
        self.test_frame();
    }

    pub(super) fn area_shapes(&mut self, dir: &Path, r: &mut String, check: Check) {
        let (brush, on) = (self.brush.clone(), self.quick_on);
        self.quick_on = true;
        self.brush = crate::brush::Brush { size: 6.0, hardness: 1.0, smoothing: 0.0, size_pressure: 0.0, flow: 1.0, flow_pressure: 0.0, opacity: 1.0, ..crate::brush::Brush::base("Test") };
        self.area_page(300, 200);
        self.tool = Tool::Brush;
        self.set_color([0.1, 0.1, 0.1]);
        let shaky: Vec<[f32; 2]> = (0..=50).map(|i| [40.0 + i as f32 * 4.0, 60.0 + (i as f32 * 0.7).sin() * 7.0]).collect();
        self.pointer_down(self.pen(shaky[0], 0.8));
        shaky[1..].iter().for_each(|p| self.pointer_move(self.pen(*p, 0.8)));
        self.test_frame();
        let due = self.quick_due().is_some();
        self.quick_wait();
        self.quick_tick();
        self.test_frame();
        // It follows the pen until the pen lifts.
        self.pointer_move(self.pen([240.0, 120.0], 0.8));
        self.test_frame();
        self.pointer_up(self.pen([240.0, 120.0], 0.8));
        self.test_frame();
        let a = shaky[0];
        let on_line = (0..=20).filter(|i| {
            let t = *i as f32 / 20.0;
            self.layer_px((a[0] + (240.0 - a[0]) * t) as i32, (a[1] + (120.0 - a[1]) * t) as i32)[3] > 200
        });
        let on_line = on_line.count();
        let n = self.layer_count();
        let len = (240.0 - a[0]).hypot(120.0 - a[1]);
        let ok = due && on_line == 21 && (n as f32 - len * 6.0).abs() < len * 0.6 && self.step_label("Quick shape") && self.quick_due().is_none();
        check(r, ok, &format!("a held stroke becomes a line that follows the pen ({on_line} of 21 on it, {n} pixels for {len:.0} px)"));
        self.area_do(Action::Undo);
        check(r, self.layer_count() == 0, "one undo takes the shape back");

        let round: Vec<[f32; 2]> = (0..=60).map(|i| (i as f32 / 60.0 * 6.2).sin_cos()).map(|(s, c)| [150.0 + 70.0 * c, 100.0 + 45.0 * s]).enumerate().map(|(i, p)| [p[0] + (i as f32 * 1.9).sin() * 2.0, p[1]]).collect();
        self.held(&round);
        let _ = self.shot(&dir.join("quick_ellipse.png"));
        self.pointer_up(self.pen(round[60], 0.8));
        self.test_frame();
        let hit: Vec<u8> = [[80, 100], [220, 100], [150, 55], [150, 145], [150, 100]].iter().map(|p| self.layer_px(p[0], p[1])[3]).collect();
        check(r, hit[..4].iter().all(|v| *v > 150) && hit[4] == 0, &format!("a round one becomes an ellipse ({hit:?})"));
        // The eraser does the same.
        self.fill_rect([0.0, 0.0], [300.0, 200.0], [0.5, 0.5, 0.5]);
        let eraser = std::mem::replace(&mut self.eraser, self.brush.clone());
        self.tool = Tool::Eraser;
        self.held(&shaky);
        self.pointer_up(self.pen(shaky[50], 0.8));
        self.test_frame();
        let left = 300 * 200 - self.layer_count();
        check(r, left.abs_diff(1180) < 110, &format!("and the eraser cuts a straight line ({left} pixels)"));
        self.eraser = eraser;
        self.tool = Tool::Brush;
        // Not asked for, or not held: the stroke stays as it was drawn.
        self.area_page(300, 200);
        self.quick_on = false;
        self.held(&shaky);
        self.pointer_up(self.pen(shaky[50], 0.8));
        self.test_frame();
        let plain = self.step_label("Quick shape");
        self.quick_on = true;
        self.area_drag(&shaky);
        check(r, !plain && !self.step_label("Quick shape") && self.canvas.undo.len() == 3, "without holding, or switched off, a stroke stays a stroke");
        (self.brush, self.quick_on) = (brush, on);
    }

    fn fingers(&mut self, phase: TouchPhase, at: &[[f32; 2]]) {
        for (i, p) in at.iter().enumerate() {
            self.on_touch(phase, i as u64 + 1, *p);
        }
    }

    pub(super) fn area_touch(&mut self, dir: &Path, r: &mut String, check: Check) {
        let on = std::mem::replace(&mut self.touch_on, true);
        self.area_page(300, 200);
        self.fill_rect([0.0, 0.0], [50.0, 50.0], [0.5; 3]);
        let steps = self.canvas.undo.len();
        let doc = self.doc_size();
        let mid = self.view.doc_to_screen([150.0, 100.0], doc);
        let two = |d: f32, a: f32| {
            let (s, c) = a.sin_cos();
            [[mid[0] - d * c, mid[1] - d * s], [mid[0] + d * c, mid[1] + d * s]]
        };
        let v = self.view;
        self.fingers(TouchPhase::Started, &two(60.0, 0.0));
        for i in 1..=10 {
            let t = i as f32 / 10.0;
            self.fingers(TouchPhase::Moved, &two(60.0 + 60.0 * t, 0.5 * t));
        }
        self.fingers(TouchPhase::Ended, &two(120.0, 0.5));
        self.test_frame();
        let held = self.view.screen_to_doc(mid, doc);
        let (z, rot) = (self.view.zoom / v.zoom, self.view.rot - v.rot);
        // Some way goes by before it counts as a drag.
        let ok = z > 1.4 && z < 2.01 && rot > 0.25 && rot < 0.51 && (held[0] - 150.0).hypot(held[1] - 100.0) < 3.0 && self.canvas.undo.len() == steps;
        check(r, ok, &format!("two fingers zoom and turn the view around them (x{z:.2}, {:.0} degrees, {held:?})", rot.to_degrees()));
        self.view = v;
        self.fingers(TouchPhase::Started, &[mid]);
        for i in 0..=10 {
            self.fingers(TouchPhase::Moved, &[[mid[0] + i as f32 * 10.0, mid[1]]]);
        }
        self.fingers(TouchPhase::Ended, &[mid]);
        let dx = self.view.pan[0] - v.pan[0];
        check(r, dx > 60.0 && dx < 101.0 && self.view.zoom == v.zoom, &format!("one finger moves it ({dx:.0} px)"));
        self.view = v;
        self.test_frame();

        let tap = |app: &mut App, n: usize| {
            let at: Vec<[f32; 2]> = (0..n).map(|i| [mid[0] + i as f32 * 50.0 - 50.0, mid[1]]).collect();
            app.fingers(TouchPhase::Started, &at);
            app.fingers(TouchPhase::Ended, &at);
            app.test_frame();
            app.canvas.undo.len()
        };
        let (one, undone, redone) = (tap(self, 1), tap(self, 2), tap(self, 3));
        check(r, [one, undone, redone] == [steps, steps - 1, steps], &format!("a tap with two fingers undoes, with three it redoes ({steps}: {one} {undone} {redone})"));
        // The hand that holds the pen.
        crate::pen::inject(PenEvent { phase: PenPhase::Hover, x: mid[0], y: mid[1], pressure: 0.0, tilt: [0.0; 2], twist: 0.0, barrel: false, eraser: false });
        let n = tap(self, 2);
        self.fingers(TouchPhase::Started, &[mid]);
        self.fingers(TouchPhase::Moved, &[[mid[0] + 40.0, mid[1]]]);
        self.fingers(TouchPhase::Moved, &[[mid[0] + 90.0, mid[1]]]);
        self.fingers(TouchPhase::Ended, &[mid]);
        check(r, n == steps && self.view == v, "while the pen is near, fingers and the ball of the hand do nothing");
        self.touch_on = on;

        // Size and hardness with Alt and the right button.
        let (brush, mods) = (self.brush.clone(), self.mods);
        self.tool = Tool::Brush;
        (self.brush.size, self.brush.hardness) = (40.0, 0.5);
        self.mods = ModifiersState::ALT;
        let at = |x: f32, y: f32| Pointer { pos: [mid[0] + x, mid[1] + y], pressure: 1.0, tilt: [0.0; 2], barrel: false, eraser: false, src: Src::Mouse(MouseButton::Right) };
        self.pointer_down(at(0.0, 0.0));
        self.pointer_move(at(100.0, 50.0));
        let _ = self.shot(&dir.join("brush_size_drag.png"));
        self.pointer_up(at(100.0, 50.0));
        self.mods = mods;
        self.test_frame();
        let (s, h) = (self.brush.size, self.brush.hardness);
        // The size field in the options bar goes by whole pixels.
        check(r, (s - 40.0 * 0.6f32.exp()).abs() < 0.51 && (h - 0.7).abs() < 0.001 && self.palette.is_none() && self.canvas.undo.len() == steps, &format!("Alt and the right button change size and hardness ({s:.1} px, {h:.2})"));
        self.brush = brush;
    }

    pub(super) fn area_pixels(&mut self, dir: &Path, r: &mut String, check: Check) {
        let brush = self.brush.clone();
        (self.brush.size, self.brush.opacity) = (23.0, 1.0);
        self.area_page(64, 48);
        self.tool = Tool::Brush;
        self.set_color([0.8, 0.2, 0.3]);
        self.area_do(Action::PixelMode);
        let size = self.brush.size;
        let quick = std::mem::replace(&mut self.quick_on, false);
        let curve: Vec<[f32; 2]> = (0..=200).map(|i| i as f32 / 200.0).map(|t| [5.3 + 50.0 * t, 24.0 + 15.0 * (t * 6.0).sin()]).collect();
        self.area_drag(&curve);
        let px: Vec<[f32; 4]> = {
            let (i, d) = (self.canvas.active, self.canvas.depth);
            self.canvas.read_raw(&self.gpu, i).chunks_exact(d.bytes()).map(|p| d.get(p)).collect()
        };
        let on = |x: i32, y: i32| x >= 0 && y >= 0 && x < 64 && y < 48 && px[(y * 64 + x) as usize][3] > 0.5;
        let half = px.iter().filter(|p| p[3] > 0.001 && p[3] < 0.999).count();
        let (mut n, mut corners, mut ends) = (0, 0, 0);
        for (x, y) in (0..48).flat_map(|y| (0..64).map(move |x| (x, y))).filter(|&(x, y)| on(x, y)) {
            n += 1;
            corners += ((on(x - 1, y) || on(x + 1, y)) && (on(x, y - 1) || on(x, y + 1))) as i32;
            let next = (-1..=1).flat_map(|j| (-1..=1).map(move |i| (i, j))).filter(|&(i, j)| (i, j) != (0, 0) && on(x + i, y + j)).count();
            ends += (next == 1) as i32;
        }
        check(r, size == 1.0 && n > 50 && half == 0 && corners == 0 && ends == 2, &format!("pixel art lines are one hard pixel wide, without corners or gaps ({n} pixels, {half} soft, {corners} corners, {ends} ends)"));
        self.view.zoom = 14.0;
        let _ = self.shot(&dir.join("pixel_mode.png"));
        self.fit_view();
        // Bigger brushes, both shapes, and a mask without half pixels.
        let mut count = [0; 2];
        for (k, square) in [false, true].into_iter().enumerate() {
            self.area_page(64, 48);
            (self.pixel.square, self.brush.size) = (square, 5.0);
            self.area_drag(&[[20.4, 20.7], [20.4, 20.7]]);
            count[k] = self.layer_count();
        }
        self.pixel.square = false;
        self.apply_selection((0..40).map(|i| (i as f32 / 40.0 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| [30.0 + 14.3 * c, 24.0 + 14.3 * s]).collect(), crate::raster::SelMode::Replace);
        let soft = self.canvas.sel.as_ref().map_or(1, |s| s.mask.iter().filter(|m| **m != 0 && **m != 255).count());
        self.area_do(Action::Deselect);
        check(r, count == [21, 25] && soft == 0, &format!("a 5 pixel disc and square, a round selection of whole pixels ({count:?}, {soft} soft)"));
        self.area_do(Action::PixelMode);
        check(r, self.brush.size == 23.0 && !self.pixel.on && !self.pixel.grid, "the mode gives the brush size back");
        (self.brush, self.quick_on) = (brush, quick);
    }
}
