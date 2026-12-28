//! Self test of shape layers and the path tool.

use std::path::Path as FilePath;
use std::time::Instant;

use winit::keyboard::{Key, ModifiersState, NamedKey};

use super::styles::{biggest_diff, near};
use crate::app::{Action, App, ShapeKind, Tool};
use crate::vector::{Path, Vector};

impl App {
    /// Presses at the first point, drags through the others and lets go.
    pub(super) fn path_drag(&mut self, pts: &[[f32; 2]]) {
        self.pointer_down(self.pen(pts[0], 1.0));
        for q in pts {
            self.pointer_move(self.pen(*q, 1.0));
            self.test_frame();
        }
        self.pointer_up(self.pen(pts[pts.len() - 1], 1.0));
        self.test_frame();
    }

    fn vec_now(&self) -> Vector {
        self.canvas.active_vector().cloned().unwrap_or_default()
    }

    pub(super) fn seen(&mut self) -> Vec<u8> {
        self.canvas.read_composite(&mut self.gpu)
    }

    pub(super) fn vector_layers(&mut self, dir: &FilePath, r: &mut String, check: &mut dyn FnMut(&mut String, bool, &str)) {
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        self.snap = false;
        self.set_color([1.0, 0.0, 0.0]);
        self.bg = [0.0, 0.0, 1.0];
        let paper = self.seen();

        // ---------- shape tool ----------
        self.tool = Tool::Shape;
        self.shape = ShapeKind::Rect;
        self.vector.shapes = true;
        self.vector.look = Vector { fill_on: true, width: 10.0, sharp: true, ..Default::default() };
        self.path_drag(&[[100.0, 50.0], [150.0, 90.0], [200.0, 150.0]]);
        let l = &self.canvas.layers[self.canvas.active];
        let (bytes, layers) = (l.tex.bytes(), self.canvas.layers.len());
        let px = [(150, 100), (100, 100), (96, 46), (90, 100), (106, 100)].map(|(x, y)| self.comp_px(x, y));
        let ok = near(px[0], [0, 0, 255], 0) && near(px[1], [255, 0, 0], 0) && near(px[2], [255, 0, 0], 0) && near(px[3], [255; 3], 0) && near(px[4], [0, 0, 255], 0);
        check(r, ok && layers == 3 && bytes < 15_000 * self.canvas.depth.bytes() as u64, &format!("the shape tool makes a shape layer with line and fill, only as big as the shape ({bytes} bytes) {}", if ok { String::new() } else { format!("{px:?}") }));
        self.tool = Tool::Brush;
        self.status.clear();
        self.test_stroke(100.0, 120.0, 180.0, 0.0);
        let refused = self.status.contains("Rasterize");
        self.actions.push(Action::Undo);
        self.test_frame();
        let gone = biggest_diff(&paper, &self.seen());
        self.actions.push(Action::Redo);
        self.test_frame();
        let back = self.comp_px(150, 100);
        check(r, refused && gone == 0 && near(back, [0, 0, 255], 0), "it refuses the brush, and is one undo step");

        // ---------- pen: edit ----------
        self.tool = Tool::Path;
        let before = self.seen();
        self.path_drag(&[[200.0, 150.0], [220.0, 170.0], [250.0, 200.0]]);
        let v = self.vec_now();
        let moved = v.paths[0].pts[2].p == [250.0, 200.0] && near(self.comp_px(230, 185), [0, 0, 255], 0);
        // A press on the edge adds a point there and drags it.
        let edge = [100.0, 100.0];
        self.path_drag(&[edge, [80.0, 100.0], [60.0, 100.0]]);
        let v = self.vec_now();
        let added = v.paths[0].pts.len() == 5 && self.comp_px(75, 100)[2] == 255;
        // Alt turns the corner into a curve and back.
        self.mods = ModifiersState::ALT;
        self.path_drag(&[[60.0, 100.0]]);
        let round = self.vec_now().paths[0].pts.iter().any(|a| a.smooth());
        self.mods = ModifiersState::empty();
        let i = self.vec_now().paths[0].pts.iter().position(|a| a.smooth()).unwrap_or(0);
        let h = self.vec_now().paths[0].pts[i].b;
        self.path_drag(&[h, [h[0] - 5.0, h[1] - 5.0], [h[0] - 20.0, h[1] - 10.0]]);
        let bent = self.vec_now().paths[0].pts[i];
        let still = bent.smooth() && bent.b != h;
        let _ = self.shot(&dir.join("path.png"));
        self.vec_key(&Key::Named(NamedKey::Delete));
        self.test_frame();
        let deleted = self.vec_now().paths[0].pts.len() == 4;
        check(r, moved && added && round && still && deleted, &format!("path tool: move a point, add one on the edge, corner to curve, pull a handle, delete ({moved}, {added}, {round}, {still}, {deleted})"));
        let after = self.seen();
        let steps = 5;
        (0..steps).for_each(|_| self.actions.push(Action::Undo));
        self.test_frame();
        let undone = biggest_diff(&before, &self.seen());
        (0..steps).for_each(|_| self.actions.push(Action::Redo));
        self.test_frame();
        let redone = biggest_diff(&after, &self.seen());
        check(r, undone == 0 && redone == 0, &format!("every edit is one undo step ({undone}, {redone})"));

        // ---------- pen: draw ----------
        self.new_document(400, 300, Some([1.0; 3]));
        self.test_frame();
        self.vector.look = Vector { width: 6.0, ..Default::default() };
        self.path_drag(&[[50.0, 200.0]]);
        self.path_drag(&[[150.0, 100.0], [170.0, 100.0], [200.0, 100.0]]);
        self.path_drag(&[[300.0, 200.0]]);
        let v = self.vec_now();
        let ok = v.paths.len() == 1 && v.paths[0].pts.len() == 3 && !v.paths[0].closed && v.paths[0].pts[1].smooth();
        let on = near(self.comp_px(150, 100), [255, 0, 0], 1);
        self.vec_key(&Key::Named(NamedKey::Enter));
        self.path_drag(&[[300.0, 60.0]]);
        self.path_drag(&[[350.0, 60.0]]);
        self.path_drag(&[[350.0, 110.0]]);
        self.path_drag(&[[300.0, 60.0]]);
        let v = self.vec_now();
        let two = v.paths.len() == 2 && v.paths[1].closed && v.paths[1].pts.len() == 3 && self.canvas.layers.len() == 3;
        check(r, ok && on && two, &format!("path tool: clicks and a dragged curve make an open path, a second one closes on its first point ({ok}, {on}, {two})"));
        // Go on from the start of the open path.
        self.path_drag(&[[50.0, 200.0]]);
        self.path_drag(&[[50.0, 260.0]]);
        self.vec_key(&Key::Named(NamedKey::Escape));
        let v = self.vec_now();
        let longer = v.paths[0].pts.len() == 4 && near(self.comp_px(50, 240), [255, 0, 0], 1);
        self.path_drag(&[[20.0, 20.0]]);
        self.vec_key(&Key::Named(NamedKey::Enter));
        let lone = self.vec_now().paths.len() == 2;
        check(r, longer && lone, "path tool: an open path can be continued from either end, a lone point is not kept");
        let v = Vector { fill_on: true, holes: true, ..self.vec_now() };
        self.canvas.layers.pop();
        self.canvas.active = 0;
        self.canvas.add_vector(&self.gpu, v);
        self.test_frame();

        // ---------- transform, picture size, saving ----------
        let look = self.seen();
        let shape = self.vec_now();
        self.actions.push(Action::Transform);
        self.test_frame();
        let started = self.canvas.xform.is_some();
        if let Some(x) = &mut self.canvas.xform {
            (x.sx, x.sy) = (0.02, 0.02);
        }
        self.canvas.update_transform();
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let small = self.vec_now().width;
        self.actions.push(Action::Transform);
        self.test_frame();
        // The box is around what is drawn, so it grows about its own middle.
        if let Some(x) = &mut self.canvas.xform {
            (x.sx, x.sy) = (50.0, 50.0);
        }
        self.canvas.update_transform();
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let v = self.vec_now();
        // The box is whole pixels, so the middle may be off by some; the shape must not be.
        let off = [v.paths[0].pts[0].p[0] - shape.paths[0].pts[0].p[0], v.paths[0].pts[0].p[1] - shape.paths[0].pts[0].p[1]];
        let worst = v.paths.iter().zip(&shape.paths).flat_map(|(a, b)| a.pts.iter().zip(&b.pts)).flat_map(|(a, b)| [(a.p, b.p), (a.a, b.a), (a.b, b.b)]).map(|(a, b)| (a[0] - b[0] - off[0]).abs().max((a[1] - b[1] - off[1]).abs())).fold(0.0, f32::max);
        check(r, started && (small - 0.12).abs() < 1e-3 && worst < 0.05 && (v.width - 6.0).abs() < 0.01, &format!("a shape made 50 times smaller and bigger again is the same shape (off by {worst:.4} px, line {small} and {})", v.width));
        for (mode, at, to) in [(crate::canvas::XMode::Perspective, 1, [390.0, 10.0]), (crate::canvas::XMode::Warp, 5, [120.0, 160.0])] {
            self.actions.push(Action::Transform);
            self.test_frame();
            if let Some(x) = &mut self.canvas.xform {
                x.set_mode(mode);
                x.points_mut()[at] = to;
            }
            self.canvas.update_transform();
            self.test_frame();
            let shown = self.seen();
            let _ = self.shot(&dir.join(format!("shape-{mode:?}-shown.png")));
            self.actions.push(Action::TransformApply);
            self.test_frame();
            let drawn = self.seen();
            let _ = self.shot(&dir.join(format!("shape-{mode:?}-drawn.png")));
            let far = shown.chunks_exact(4).zip(drawn.chunks_exact(4)).filter(|(a, b)| biggest_diff(a, b) > 128).count();
            // The line keeps one width all along, unlike in the preview.
            check(r, far < 600, &format!("{mode:?} of a shape: its points follow what the preview showed ({far} px differ much)"));
        }
        (0..4).for_each(|_| self.actions.push(Action::Undo));
        self.test_frame();
        let undone = biggest_diff(&look, &self.seen());
        self.actions.push(Action::Reorient(1));
        self.actions.push(Action::Reorient(3));
        self.actions.push(Action::FlipLayerH);
        self.actions.push(Action::FlipLayerH);
        self.test_frame();
        let turned = biggest_diff(&look, &self.seen());
        let same = self.vec_now().paths.iter().zip(&shape.paths).all(|(a, b)| a.pts.iter().zip(&b.pts).all(|(a, b)| (a.p[0] - b.p[0]).abs() < 0.01 && (a.b[1] - b.b[1]).abs() < 0.01));
        self.canvas.resize(&mut self.gpu, 40, 30, None, "Image size");
        self.canvas.resize(&mut self.gpu, 400, 300, None, "Image size");
        let x = 150 * 4 + 100 * 1600;
        let scaled = biggest_diff(&look[x..x + 4], &self.seen()[x..x + 4]);
        self.canvas.layers[0].visible = false;
        check(r, undone == 0 && turned <= 1 && same && scaled <= 2, &format!("turning, flipping and scaling the picture carry the shape along ({undone}, {turned}, {same}, {scaled})"));
        self.canvas.layers[0].visible = true;
        let look = self.seen();
        let kept = self.vec_now();
        let path = dir.join("shape.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc());
        self.open_path(path);
        self.test_frame();
        let d = biggest_diff(&look, &self.seen());
        check(r, saved.is_ok() && self.vec_now() == kept && d == 0, &format!("shapes survive saving and opening ({d}/255)"));

        // ---------- with a style, plain pixels ----------
        self.put_style(|s| s.fx[crate::style::STROKE].on = true);
        self.actions.push(Action::Transform);
        self.test_frame();
        if let Some(x) = &mut self.canvas.xform {
            x.center[0] += 20.0;
        }
        self.canvas.update_transform();
        self.test_frame();
        let shown = self.seen();
        self.actions.push(Action::TransformApply);
        self.test_frame();
        let d = biggest_diff(&shown, &self.seen());
        let differs = biggest_diff(&shown, &look);
        check(r, d <= 2 && differs > 100, &format!("moving a shape with a layer style by free transform looks the same before and after applying ({d}/255)"));
        (0..2).for_each(|_| self.actions.push(Action::Undo));
        self.test_frame();
        let edit = self.canvas.active_vector().is_some() && biggest_diff(&look, &self.seen()) == 0;
        self.actions.push(Action::RasterizeLayer);
        self.test_frame();
        let plain = self.canvas.active_source().is_none() && biggest_diff(&look, &self.seen()) == 0;
        self.actions.push(Action::Undo);
        self.test_frame();
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let merged = self.canvas.layers.len() == 2 && self.canvas.active_source().is_none() && biggest_diff(&look, &self.seen()) <= 1;
        self.actions.push(Action::Undo);
        self.test_frame();
        let again = self.canvas.active_vector().is_some();
        check(r, edit && plain && merged && again, &format!("rasterize and merge ({edit}, {plain}, {merged}, {again})"));

        // ---------- while it is dragged ----------
        // Out of the old pixels' box, past the canvas edge and back, with effects and a mask.
        let mut bad = Vec::new();
        for what in ["plain", "style", "mask"] {
            self.new_document(400, 300, Some([1.0; 3]));
            self.test_frame();
            let paths = vec![Path::ellipse([120.0, 90.0], [260.0, 210.0]), Path::rect([150.0, 120.0], [180.0, 260.0])];
            self.canvas.add_vector(&self.gpu, Vector { paths, width: 6.0, fill_on: true, fill: [0.2, 0.7, 0.9], line: [0.5, 0.1, 0.0], holes: true, ..Default::default() });
            match what {
                "style" => {
                    let mut s = crate::style::Style::default();
                    (s.fx[crate::style::SHADOW].on, s.fx[crate::style::STROKE].on) = (true, true);
                    self.canvas.apply_style(Some(s), "Layer style");
                }
                "mask" => {
                    self.canvas.add_mask_from(&self.gpu, false);
                }
                _ => {}
            }
            self.tool = Tool::Path;
            self.test_frame();
            let start = self.seen();
            let small = self.canvas.layers[self.canvas.active].tex.bytes();
            let steps = self.canvas.undo.len();
            for cancel in [true, false] {
                self.pointer_down(self.pen([190.0, 90.0], 1.0));
                for p in [[195.0, 80.0], [230.0, 30.0], [330.0, 5.0], [500.0, -90.0], [380.0, 100.0], [210.0, 60.0]] {
                    self.pointer_move(self.pen(p, 1.0));
                    self.test_frame();
                    let seen = self.seen();
                    // The same shape, drawn as a whole.
                    let i = self.canvas.active;
                    let v = self.vec_now();
                    let t = self.canvas.draw_vector(&self.gpu, &v, self.canvas.full());
                    let part = self.canvas.swap_pixels(&self.gpu, i, t);
                    let d = biggest_diff(&seen, &self.seen());
                    self.canvas.swap_pixels(&self.gpu, i, part);
                    if d > 2 || biggest_diff(&seen, &start) < 50 {
                        bad.push(format!("{what} at {p:?}: {d}"));
                    }
                }
                if cancel {
                    self.vec_cancel();
                    self.drag = crate::app::Drag::None;
                    self.test_frame();
                    let d = biggest_diff(&start, &self.seen());
                    if d != 0 || self.canvas.undo.len() != steps {
                        bad.push(format!("{what} cancelled: {d}"));
                    }
                }
            }
            let last = self.seen();
            self.pointer_up(self.pen([210.0, 60.0], 1.0));
            self.test_frame();
            let end = biggest_diff(&last, &self.seen());
            let l = &self.canvas.layers[self.canvas.active];
            let tight = what == "mask" || l.tex.bytes() < small * 2;
            self.actions.push(Action::Undo);
            self.test_frame();
            let back = biggest_diff(&start, &self.seen());
            if end > 2 || !tight || back != 0 || self.canvas.undo.len() != steps {
                bad.push(format!("{what} let go: {end}, {tight}, undone {back}"));
            }
        }
        check(r, bad.is_empty(), &format!("while a point is dragged only what changed is drawn, and it looks like the whole ({bad:?})"));

        // ---------- time ----------
        self.new_document(3000, 2000, Some([1.0; 3]));
        self.test_frame();
        self.vector.look = Vector { width: 40.0, fill_on: true, ..Default::default() };
        let mut v = Vector { paths: vec![Path::ellipse([100.0, 100.0], [2900.0, 1900.0])], ..self.vector.look.clone() };
        v.paths.extend((0..20).map(|k| Path::ellipse([200.0 + k as f32 * 100.0, 500.0], [700.0 + k as f32 * 100.0, 1500.0])));
        let once = |_| {
            let t = Instant::now();
            drop(v.render(crate::canvas::IRect::new(0, 0, 3000, 2000)));
            t.elapsed().as_secs_f32() * 1000.0
        };
        let own = (0..5).map(once).fold(f32::MAX, f32::min);
        self.canvas.add_vector(&self.gpu, v);
        self.tool = Tool::Path;
        let at = [1500.0, 100.0];
        self.pointer_down(self.pen(at, 1.0));
        let frame = |app: &mut App, move_to: Option<[f32; 2]>| {
            let t = Instant::now();
            match move_to {
                Some(p) => app.pointer_move(app.pen(p, 1.0)),
                None => app.pointer_up(app.pen(at, 1.0)),
            }
            app.test_frame();
            let _ = app.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
            t.elapsed().as_secs_f32() * 1000.0
        };
        // Slowly, then 60 px a frame. The middle one of the frames, and the first, which
        // makes the working copy.
        let first = frame(self, Some([at[0] + 40.0, at[1] + 40.0]));
        let mut middle = |step: f32| {
            let mut ms: Vec<f32> = (1..=20).map(|k| frame(self, Some([at[0] + 40.0, at[1] + 40.0 + k as f32 * step]))).collect();
            ms.sort_by(f32::total_cmp);
            (ms[10], ms[0])
        };
        // Without moving on: what a frame costs anyway.
        let (still, slow, fast) = (middle(0.0), middle(5.0), middle(60.0));
        let v = self.vec_now();
        let mut w = v.clone();
        if let Some((p, i)) = self.vec_sel() {
            let a = &mut w.paths[p].pts[i];
            (a.p[1], a.a[1], a.b[1]) = (a.p[1] + 5.0, a.a[1] + 5.0, a.b[1] + 5.0);
        }
        let part = (0..9).map(|_| {
            let t = Instant::now();
            drop(crate::patch::patches(&v, &w, &self.canvas.full()));
            t.elapsed().as_secs_f32() * 1000.0
        });
        let part = part.fold(f32::MAX, f32::min);
        let up = frame(self, None);
        check(
            r,
            slow.1 < 100.0 && slow.1 < own * 1.5,
            &format!(
                "dragging a point of a shape that covers 3000 x 2000 px: {:.1} ms per frame (fastest {:.1}), 60 px a frame {:.1} ({:.1}), without moving {:.1} ({:.1}), first {first:.1}, letting go {up:.1}; what changed takes {part:.1}, all pixels {own:.1}",
                slow.0, slow.1, fast.0, fast.1, still.0, still.1
            ),
        );
        self.vector = Default::default();
        self.tool = Tool::Brush;
        self.style_page();
    }
}
