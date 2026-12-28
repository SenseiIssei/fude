//! Self test checks for the retouching tools, brush tips and selection by colour.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Tool};
use crate::brush::Brush;
use crate::dual::{self, Dual};
use crate::tone::{Kind, Range, Tone};

/// A hard, full strength brush without pressure, so results can be worked out.
fn plain(size: f32) -> Brush {
    Brush { size, hardness: 1.0, flow: 1.0, opacity: 1.0, size_pressure: 0.0, spacing: 0.1, smoothing: 0.0, ..Brush::base("Test") }
}

impl App {
    pub(super) fn brush_tools(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tone_tool(dir, r, check);
        self.dual_brush(dir, r, check);
        self.texture_modes(r, check);
        self.abr_presets(dir, r, check);
        self.colour_range(dir, r, check);
        self.content_fill(dir, r, check);
        self.tints(dir, r, check);
        self.histogram(dir, r, check);
    }

    /// A fresh document with one transparent layer on white.
    pub(super) fn fresh(&mut self, w: u32, h: u32) {
        self.new_document(w, h, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
    }

    /// Three grey bands (0.2, 0.5, 0.8) across the picture.
    fn bands(&mut self) {
        self.fresh(300, 300);
        for (k, v) in [0.2, 0.5, 0.8].into_iter().enumerate() {
            let y = k as f32 * 100.0;
            self.fill_rect([0.0, y], [300.0, y + 100.0], [v; 3]);
        }
        self.actions.push(Action::Deselect);
        self.test_frame();
    }

    /// One stroke down through the bands; the change in each.
    fn tone_down(&mut self, x: f32, t: Tone) -> [i32; 3] {
        self.tone = t;
        let ys = [50, 150, 250];
        let before = ys.map(|y| self.layer_px(x as i32, y)[0] as i32);
        self.pressure_line([x, 10.0], [x, 290.0], 1.0);
        let after = ys.map(|y| self.layer_px(x as i32, y)[0] as i32);
        [0, 1, 2].map(|k| after[k] - before[k])
    }

    /// Dodge, burn and sponge: each range changes its tones most, the result does not
    /// depend on the dab spacing, alpha stays, the selection holds, one undo step.
    fn tone_tool(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color, self.tone);
        self.bands();
        self.tool = Tool::Brush;
        self.run_command(crate::keys::Target::Tool(Tool::Tone));
        let key = self.keymap.find("O").is_some_and(|c| c.id == "t_tone") && self.tool == Tool::Tone;
        self.brush = plain(20.0);
        let mut d = Vec::new();
        let mut x = 20.0;
        for kind in [Kind::Dodge, Kind::Burn] {
            for range in [Range::Shadows, Range::Midtones, Range::Highlights] {
                d.push(self.tone_down(x, Tone { kind, range, exposure: 0.5, saturate: false }));
                x += 30.0;
            }
        }
        let signs = d[..3].iter().flatten().all(|v| *v > 0) && d[3..].iter().flatten().all(|v| *v < 0);
        let most = |v: [i32; 3]| (0..3).max_by_key(|&k| v[k].abs()).unwrap_or(9);
        let ranges = [most(d[0]), most(d[1]), most(d[2]), most(d[3]), most(d[4]), most(d[5])] == [0, 1, 2, 0, 1, 2];
        check(r, key && signs && ranges, &format!("dodge and burn (O): shadows, midtones and highlights each change their own tones most (change in dark, middle, light: {d:?})"));

        // Weak and dense dabs: no loss to rounding, no dependence on the spacing.
        self.bands();
        let t = Tone { kind: Kind::Dodge, range: Range::Midtones, exposure: 0.1, saturate: false };
        let steps = self.canvas.undo.len();
        let coarse = self.tone_down(50.0, t);
        self.brush.spacing = 0.02;
        let fine = self.tone_down(100.0, t);
        let label = self.canvas.undo.last().map(|e| e.label);
        let two = self.canvas.undo.len() == steps + 2;
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.layer_px(100, 150)[0];
        self.actions.push(Action::Redo);
        self.test_frame();
        let again = self.layer_px(100, 150)[0] as i32 - back as i32;
        check(
            r,
            coarse == fine && coarse[1] >= 5 && label == Some("Dodge") && two && back.abs_diff(128) <= 1 && again == fine[1],
            &format!("dodge at 10%: the same with 10% and 2% spacing ({coarse:?}, {fine:?}), one step each, undo and redo"),
        );

        // Alt swaps, the selection holds, empty pixels stay empty, cancel puts all back.
        self.fresh(300, 200);
        self.fill_rect([0.0, 0.0], [200.0, 200.0], [0.5; 3]);
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [100.0, 200.0]), crate::raster::SelMode::Replace);
        self.brush.size = 40.0;
        self.tone.exposure = 1.0;
        self.set_test_mods(false, true);
        self.pressure_line([20.0, 100.0], [280.0, 100.0], 1.0);
        self.set_test_mods(false, false);
        let (inside, outside, empty) = (self.layer_px(50, 100), self.layer_px(150, 100), self.layer_px(250, 100));
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.pressure_line([150.0, 40.0], [280.0, 40.0], 1.0);
        let (lit, empty2) = (self.layer_px(170, 40), self.layer_px(250, 40));
        let n = self.canvas.undo.len();
        let before = self.canvas.read_layer(&self.gpu, self.canvas.active);
        self.pointer_down(self.pen([20.0, 160.0], 1.0));
        self.pointer_move(self.pen([120.0, 160.0], 1.0));
        self.test_frame();
        let live = self.layer_px(60, 160)[0];
        self.canvas.cancel_stroke_gpu(&self.gpu);
        self.pointer_up(self.pen([120.0, 160.0], 1.0));
        self.test_frame();
        let restored = self.canvas.read_layer(&self.gpu, self.canvas.active) == before && self.canvas.undo.len() == n;
        check(
            r,
            inside[0] < 80 && outside[0].abs_diff(128) <= 1 && empty[3] == 0 && lit[0] > 170 && empty2[3] == 0 && live > 170 && restored,
            &format!("dodge: Alt burns ({inside:?}), the selection holds ({outside:?}), empty pixels stay empty, cancelling restores the layer ({restored})"),
        );

        // Sponge: colour towards grey and away from it at the same brightness.
        self.fresh(300, 200);
        self.fill_rect([0.0, 0.0], [300.0, 200.0], [0.7, 0.45, 0.4]);
        self.actions.push(Action::Deselect);
        self.test_frame();
        let was = self.layer_px(5, 5);
        self.tone = Tone { kind: Kind::Sponge, range: Range::Midtones, exposure: 0.6, saturate: false };
        self.pressure_line([20.0, 50.0], [280.0, 50.0], 1.0);
        self.tone.saturate = true;
        self.pressure_line([20.0, 150.0], [280.0, 150.0], 1.0);
        let (less, more) = (self.layer_px(150, 50), self.layer_px(150, 150));
        let spread = |p: [u8; 4]| p[0] as i32 - p[2] as i32;
        let luma = |p: [u8; 4]| p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114;
        let same = (luma(less) - luma(was)).abs() < 1.5 && (luma(more) - luma(was)).abs() < 1.5;
        let sp_label = self.canvas.undo.last().map(|e| e.label);
        // The key again walks through the three, the number keys set the exposure.
        self.tone.kind = Kind::Dodge;
        self.run_command(crate::keys::Target::Tool(Tool::Tone));
        let next = self.tone.kind == Kind::Burn;
        let op = self.brush.opacity;
        self.actions.push(Action::Opacity(3));
        self.test_frame();
        let keys = next && (self.tone.exposure - 0.3).abs() < 1e-3 && self.brush.opacity == op;
        let _ = self.shot(&dir.join("tone.png"));
        check(
            r,
            spread(less) < spread(was) / 2 && spread(more) > spread(was) * 5 / 4 && same && sp_label == Some("Sponge") && keys,
            &format!("sponge: less and more colour at the same brightness ({was:?} to {less:?} and {more:?}); O again picks the next, 3 sets 30%"),
        );

        // What a stroke costs once the pipeline exists, next to the plain brush.
        self.new_document(3000, 2000, Some([0.5, 0.5, 0.5]));
        self.test_frame();
        self.brush = plain(60.0);
        self.tone = Tone::default();
        let mut cost = [f32::MAX; 2];
        for k in 0..6 {
            self.tool = if k % 2 == 0 { Tool::Tone } else { Tool::Brush };
            let y = 300.0 + k as f32 * 200.0;
            let t0 = Instant::now();
            self.pressure_line([400.0, y], [2600.0, y], 1.0);
            cost[k % 2] = cost[k % 2].min(t0.elapsed().as_secs_f32() * 1000.0);
        }
        check(r, self.canvas.stroke.is_none(), &format!("dodge, 2200 px line with 4 frames at 3000 x 2000: {:.1} ms (plain brush {:.1} ms); nothing kept after the stroke", cost[0], cost[1]));
        (self.brush, self.tool, self.color, self.tone) = old;
    }

    /// A second tip as a mask: gaps where it lays no dab, the same while drawing and
    /// after, one undo step, nothing kept, both tips under the selection and mirrors.
    fn dual_brush(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color);
        self.tool = Tool::Brush;
        self.color = [0.0, 0.0, 0.0];
        self.fresh(400, 200);
        let dots = Dual { on: true, tip: 0, size: 0.25, hardness: 1.0, spacing: 2.0, scatter: 0.0, ..Dual::default() };
        self.brush = Brush { dual: dots, ..plain(40.0) };
        let n = self.canvas.undo.len();
        self.pointer_down(self.pen([40.0, 100.0], 1.0));
        for k in 1..=30 {
            self.pointer_move(self.pen([40.0 + k as f32 * 10.0, 100.0], 1.0));
            if k % 10 == 0 {
                self.test_frame();
            }
        }
        let live = self.canvas.read_composite(&mut self.gpu);
        self.pointer_up(self.pen([340.0, 100.0], 1.0));
        self.test_frame();
        let done = self.canvas.read_composite(&mut self.gpu);
        let far = live.iter().zip(&done).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(255);
        let row: Vec<u8> = (60..320).map(|x| self.layer_px(x, 100)[3]).collect();
        let (full, none) = (row.iter().filter(|a| **a > 250).count(), row.iter().filter(|a| **a == 0).count());
        let beside = (60..320).all(|x| self.layer_px(x, 112)[3] == 0);
        let runs = row.windows(2).filter(|w| w[0] <= 127 && w[1] > 127).count();
        let kept = self.canvas.stroke.is_none();
        let one = self.canvas.undo.len() == n + 1;
        self.actions.push(Action::Undo);
        self.test_frame();
        let gone = (60..320).all(|x| self.layer_px(x, 100)[3] == 0);
        check(
            r,
            (95..150).contains(&full) && (110..150).contains(&none) && beside && (12..=14).contains(&runs) && far <= 1 && kept && one && gone,
            &format!("dual brush: a second tip of a quarter of the size with 200% spacing leaves {runs} dots ({full} px painted, {none} px free), live and committed differ by {far}, one undo step, nothing kept"),
        );

        // Selection, symmetry and opacity from pressure work as with one tip.
        self.fresh(400, 200);
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [200.0, 200.0]), crate::raster::SelMode::Replace);
        self.brush.dual.spacing = 0.2;
        self.brush.opacity_pressure = 1.0;
        self.pressure_line([40.0, 60.0], [360.0, 60.0], 0.5);
        let (a, b, c) = (self.layer_px(100, 60)[3], self.layer_px(300, 60)[3], self.layer_px(100, 70)[3]);
        self.actions.push(Action::Deselect);
        self.test_frame();
        self.brush.dual.on = false;
        self.pressure_line([40.0, 140.0], [360.0, 140.0], 0.5);
        let one = self.layer_px(100, 140)[3];
        check(r, a.abs_diff(one) <= 1 && a < 200 && b == 0 && c == 0, &format!("dual brush: half pressure stops at the same opacity as with one tip ({a}, {one}), nothing outside the selection ({b}) or the second tip ({c})"));

        // A picture of the new preset, and the cost next to the plain brush.
        self.fresh(700, 300);
        self.brush = crate::brush::presets().into_iter().find(|b| b.name == "Dry Paint").unwrap_or_else(|| plain(48.0));
        let known = self.brush.dual.on;
        for (k, p) in [0.35, 0.7, 1.0].into_iter().enumerate() {
            self.pressure_line([60.0, 60.0 + 90.0 * k as f32], [640.0, 60.0 + 90.0 * k as f32], p);
        }
        let covered = |app: &mut App, y: i32| (100..600).map(|x| app.layer_px(x, y)[3] as u32).sum::<u32>() / 500;
        let (light, firm) = (covered(self, 60), covered(self, 240));
        let _ = self.shot(&dir.join("dual.png"));
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        let mut cost = [f32::MAX; 2];
        for k in 0..6 {
            self.brush = plain(60.0);
            self.brush.dual.on = k % 2 == 0;
            let y = 300.0 + k as f32 * 200.0;
            let t0 = Instant::now();
            self.pressure_line([400.0, y], [2600.0, y], 1.0);
            cost[k % 2] = cost[k % 2].min(t0.elapsed().as_secs_f32() * 1000.0);
        }
        check(r, known && light > 5 && firm > light + 20, &format!("preset Dry Paint: light strokes only touch the peaks ({light}), firm ones fill ({firm}); 2200 px line at 3000 x 2000 with two tips {:.1} ms, with one {:.1} ms", cost[0], cost[1]));
        (self.brush, self.tool, self.color) = old;
    }

    /// Every texture mode against the same sum on the processor, one texel to a pixel.
    fn texture_modes(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color);
        self.tool = Tool::Brush;
        self.color = [0.0, 0.0, 0.0];
        self.fresh(256, 256);
        let paper = crate::tips::paper_pixels(1, "").unwrap_or_default();
        let mut worst = Vec::new();
        let mut spread = Vec::new();
        for m in 0..dual::MODES.len() as u32 {
            for invert in [false, true] {
                self.brush = Brush { flow: 0.6, texture: 1, grain: 0.7, grain_scale: 256.0 / 48.0, grain_mode: m, grain_invert: invert, ..plain(600.0) };
                self.pointer_down(self.pen([128.0, 128.0], 1.0));
                self.pointer_up(self.pen([128.0, 128.0], 1.0));
                self.test_frame();
                let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
                let (mut off, mut lo, mut hi) = (0.0f32, 255, 0);
                for (p, t) in px.chunks_exact(4).zip(&paper) {
                    let t = *t as f32 / 255.0;
                    let want = dual::tex_mode(m, 0.6, if invert { 1.0 - t } else { t }, 0.7) * 255.0;
                    // On the edge of a hard step rounding decides.
                    if m == 7 && (0.6 + if invert { 1.0 - t } else { t } - 1.0).abs() < 0.01 {
                        continue;
                    }
                    off = off.max((p[3] as f32 - want).abs());
                    (lo, hi) = (lo.min(p[3]), hi.max(p[3]));
                }
                worst.push(off.round() as i32);
                spread.push(hi - lo);
                self.actions.push(Action::Undo);
                self.test_frame();
            }
        }
        check(r, worst.iter().all(|w| *w <= 2) && spread.iter().all(|s| *s > 10), &format!("texture modes ({}), also inverted: at most {} of 255 away from the sum, spread {spread:?}", dual::MODES.join(", "), worst.iter().max().unwrap_or(&99)));
        (self.brush, self.tool, self.color) = old;
    }

    /// A Photoshop file with dynamics, a dual brush, a texture with its pattern and a round
    /// brush: all of it arrives, survives saving, and paints.
    fn abr_presets(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.brush_idx, self.tool, self.color);
        let before = self.brushes.len();
        let file = dir.join("dynamics.abr");
        let _ = std::fs::write(&file, crate::abr_presets::fixtures::v10_file());
        let t0 = Instant::now();
        let n = self.import_abr(&file);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let new: Vec<Brush> = self.brushes[before..].iter().filter_map(|b| Brush::from_line(&b.to_line())).collect();
        let names: Vec<&str> = new.iter().map(|b| b.name.as_str()).collect();
        let mut ok = n == 3 && names == ["Dry leaf", "Weave round", "Brush 3"];
        self.color = [0.0, 0.0, 0.0];
        let mut said = String::new();
        if let [leaf, weave, loose] = &new[..] {
            let picture = |k: u32, f: &str| crate::tips::tip_pixels(k, f).is_some_and(|t| t.iter().any(|v| *v > 200));
            let shapes = leaf.dual.on && picture(leaf.tip, &leaf.tip_file) && picture(leaf.dual.tip, &leaf.dual.tip_file) && picture(loose.tip, &loose.tip_file) && leaf.tip_file != leaf.dual.tip_file;
            // 32 px wide at 300%: stripes of 12 px, dark ones let the paint through (inverted),
            // also with the speckles of the preset. Its links would change the opacity by chance.
            self.fresh(300, 200);
            self.brush = Brush { flow: 0.6, opacity_pressure: 0.0, size: 400.0, hardness: 1.0, roundness: 1.0, dy: crate::sensors::Dynamics { links: Vec::new(), ..weave.dy.clone() }, ..weave.clone() };
            ok &= self.brush.dy.noise > 0.0 && weave.dy.links.len() == 2;
            self.pointer_down(self.pen([150.0, 100.0], 1.0));
            self.pointer_up(self.pen([150.0, 100.0], 1.0));
            self.test_frame();
            let at = [6, 18, 30, 42, 102, 114].map(|x| self.layer_px(x, 100)[3]);
            let stripes = at.iter().enumerate().all(|(k, a)| if k % 2 == 0 { *a < 10 } else { *a > 200 });
            self.fresh(400, 200);
            self.brush = leaf.clone();
            self.pressure_line([60.0, 100.0], [340.0, 100.0], 1.0);
            let ink = self.canvas.read_layer(&self.gpu, self.canvas.active).chunks_exact(4).filter(|p| p[3] > 60).count();
            said = format!("texture stripes {at:?}, {ink} px painted with both tips");
            ok &= shapes && stripes && ink > 300;
        }
        check(r, ok, &format!("ABR import (version 10) with dual brush, pattern, dynamics and a round brush: {names:?}, {said}, {ms:.1} ms"));
        for b in &new {
            for f in [&b.tip_file, &b.dual.tip_file, &b.texture_file].into_iter().filter(|f| f.starts_with("abr-")) {
                let _ = std::fs::remove_file(crate::brush::tips_dir().join(f));
            }
        }
        self.brushes.truncate(before);
        (self.brush, self.brush_idx, self.tool, self.color) = old;
    }

    /// Colour range: samples from the picture, tolerance, tones, joining a selection, and
    /// one history step for each result.
    fn colour_range(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::app::Dialog;
        use crate::colour_range::{Pick, Range, What};
        use crate::raster::SelMode;
        let old = (self.brush.clone(), self.tool, self.color, self.wand_merged);
        self.tool = Tool::Brush;
        self.wand_merged = true;
        self.bands();
        self.fill_rect([200.0, 0.0], [300.0, 300.0], [0.9, 0.1, 0.1]);
        self.fill_rect([260.0, 0.0], [300.0, 300.0], [0.8, 0.1, 0.1]);
        self.actions.push(Action::Deselect);
        self.test_frame();
        let share = |app: &App, x0: usize, x1: usize, y0: usize, y1: usize| {
            app.canvas.sel.as_ref().map_or(-1, |s| {
                let sum: u64 = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| s.mask[y * 300 + x] as u64).sum();
                (sum / ((x1 - x0) * (y1 - y0)) as u64) as i32
            })
        };
        self.run_command(crate::keys::Target::Act(Action::ColourRange));
        self.test_frame();
        let opened = matches!(self.dialog, Dialog::ColourRange(_));
        // A click on the red, another with "Add" on the grey in the middle.
        self.pointer_down(self.pen([230.0, 150.0], 1.0));
        self.pointer_up(self.pen([230.0, 150.0], 1.0));
        if let Dialog::ColourRange(s) = &mut self.dialog {
            s.pick = Pick::Add;
        }
        self.pointer_down(self.pen([50.0, 150.0], 1.0));
        self.pointer_up(self.pen([50.0, 150.0], 1.0));
        self.test_frame();
        let _ = self.shot(&dir.join("colour_range.png"));
        let mut range = Range::default();
        let mut mode = SelMode::Add;
        if let Dialog::ColourRange(s) = &mut self.dialog {
            s.range.tolerance = 10;
            (range, mode) = (s.range.clone(), s.mode);
        }
        let undo = self.canvas.undo.len();
        let made = self.colour_range_select(&range, mode);
        self.dialog = Dialog::None;
        self.test_frame();
        let got = [share(self, 200, 260, 0, 300), share(self, 260, 300, 0, 300), share(self, 0, 200, 100, 200), share(self, 0, 200, 0, 100)];
        let label = self.canvas.undo.last().map(|e| e.label);
        let one = self.canvas.undo.len() == undo + 1 && label == Some("Colour range");
        // Tolerance past the darker red takes it in.
        range.tolerance = 60;
        range.add.truncate(1);
        self.colour_range_select(&range, SelMode::Replace);
        let wide = share(self, 260, 300, 0, 300);
        // Only the shadows of what is selected already: none, so the selection stays.
        self.actions.push(Action::SelectAll);
        self.test_frame();
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [100.0, 300.0]), SelMode::Replace);
        let tones: Vec<[i32; 4]> = [What::Shadows, What::Midtones, What::Highlights]
            .into_iter()
            .map(|what| {
                self.colour_range_select(&Range { what, ..Range::default() }, SelMode::Intersect);
                let v = [share(self, 0, 100, 0, 100), share(self, 0, 100, 100, 200), share(self, 0, 100, 200, 300), share(self, 100, 200, 0, 300)];
                self.actions.push(Action::Undo);
                self.test_frame();
                v
            })
            .collect();
        let back = share(self, 0, 100, 0, 300);
        let n = self.canvas.undo.len();
        let mut none = Range::default();
        none.sample([0, 255, 0], Pick::New);
        let refused = !self.colour_range_select(&none, SelMode::Replace) && self.canvas.undo.len() == n && share(self, 0, 100, 0, 300) == 255;
        check(
            r,
            opened && made && got == [255, 0, 255, 0] && one && wide == 255 && back == 255 && refused && tones == [[255, 0, 0, 0], [0, 255, 0, 0], [0, 0, 255, 0]],
            &format!("colour range: two sampled colours ({got:?}), wider tolerance ({wide}), shadows, midtones and highlights inside a selection ({tones:?}), one undo step each, no match keeps the selection ({refused})"),
        );
        self.new_document(3000, 2000, Some([0.5, 0.5, 0.5]));
        self.test_frame();
        let t0 = Instant::now();
        self.open_colour_range();
        let open = t0.elapsed().as_secs_f32() * 1000.0;
        let t0 = Instant::now();
        self.colour_range_select(&Range { what: What::Midtones, ..Range::default() }, SelMode::Replace);
        let select = t0.elapsed().as_secs_f32() * 1000.0;
        self.dialog = Dialog::None;
        self.test_frame();
        check(r, self.canvas.sel.is_some(), &format!("colour range at 3000 x 2000: opens in {open:.0} ms, selects in {select:.0} ms"));
        self.actions.push(Action::Deselect);
        self.test_frame();
        (self.brush, self.tool, self.color, self.wand_merged) = old;
    }

    /// Starts the open fill window's work and draws frames until it closes. Returns the
    /// time and the most memory seen on the way.
    fn run_fill(&mut self) -> (f32, u64) {
        use crate::app::Dialog;
        let t0 = Instant::now();
        let mut most = 0;
        if let Dialog::ContentFill(mut s) = std::mem::replace(&mut self.dialog, Dialog::None) {
            self.content_fill_start(&mut s);
            self.dialog = Dialog::ContentFill(s);
        }
        while matches!(self.dialog, Dialog::ContentFill(_)) && t0.elapsed().as_secs() < 60 {
            most = most.max(crate::ui::private_bytes());
            self.test_frame();
            std::thread::sleep(std::time::Duration::from_millis(3));
        }
        (t0.elapsed().as_secs_f32() * 1000.0, most)
    }

    /// Content-aware fill and patch: the pattern goes on through the hole, nothing else
    /// changes, one undo step; another command stops the work at once.
    fn content_fill(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::app::Dialog;
        use crate::raster::{rect_poly, SelMode};
        let old = (self.brush.clone(), self.tool, self.color);
        self.tool = Tool::Brush;
        let stripes = |w: usize, h: usize| -> Vec<u8> { (0..w * h).flat_map(|i| if (i % w + i / w) / 7 % 2 == 0 { [230, 220, 200, 255] } else { [40, 60, 90, 255] }).collect() };
        self.actions.push(Action::Deselect);
        self.fresh(400, 300);
        let nothing = {
            self.actions.push(Action::ContentFill);
            self.test_frame();
            matches!(self.dialog, Dialog::None) && self.status_text().contains("Select")
        };
        let clean = stripes(400, 300);
        let i = self.canvas.active;
        self.canvas.upload_layer(&self.gpu, i, &crate::depth::Depth::U8.converted(clean.clone(), self.canvas.depth));
        self.fill_rect([150.0, 100.0], [220.0, 170.0], [1.0, 0.0, 0.0]);
        self.apply_selection(rect_poly([148.0, 98.0], [222.0, 172.0]), SelMode::Replace);
        self.test_frame();
        let spoiled = self.canvas.read_layer(&self.gpu, i);
        let key = self.keymap.find("Shift+F5").is_some_and(|c| c.id == "content_fill");
        let n = self.canvas.undo.len();
        self.run_command(crate::keys::Target::Act(Action::ContentFill));
        self.test_frame();
        let _ = self.shot(&dir.join("content_fill.png"));
        let (ms, _) = self.run_fill();
        self.test_frame();
        let filled = self.canvas.read_layer(&self.gpu, i);
        let (mut inside, mut outside) = (0u64, 0u64);
        for (k, (a, b)) in filled.iter().zip(&clean).enumerate() {
            let (x, y) = (k / 4 % 400, k / 1600);
            let d = a.abs_diff(*b) as u64;
            if (148..222).contains(&x) && (98..172).contains(&y) { inside += d } else { outside += d }
        }
        let mean = inside as f32 / (74.0 * 74.0 * 4.0);
        let one = self.canvas.undo.len() == n + 1 && self.canvas.undo.last().map(|e| e.label) == Some("Content-aware fill");
        self.actions.push(Action::Undo);
        self.test_frame();
        let back = self.canvas.read_layer(&self.gpu, i) == spoiled;
        self.actions.push(Action::Redo);
        self.test_frame();
        let again = self.canvas.read_layer(&self.gpu, i) == filled;
        check(
            r,
            nothing && key && mean < 14.0 && outside == 0 && one && back && again,
            &format!("content-aware fill (Shift+F5): stripes go on through the hole (mean error {mean:.1} of 255), nothing outside changes, one undo step, redo; {ms:.0} ms"),
        );

        // From a dragged place: a green square is copied over the red one.
        self.fresh(400, 300);
        self.fill_rect([0.0, 0.0], [400.0, 300.0], [0.5, 0.5, 0.5]);
        self.fill_rect([60.0, 60.0], [100.0, 100.0], [0.1, 0.7, 0.2]);
        self.fill_rect([260.0, 60.0], [300.0, 100.0], [1.0, 0.0, 0.0]);
        self.apply_selection(rect_poly([250.0, 50.0], [310.0, 110.0]), SelMode::Replace);
        self.actions.push(Action::ContentFill);
        self.test_frame();
        let mut drag = [0.0; 2];
        if let Dialog::ContentFill(s) = &mut self.dialog {
            (s.patch, drag) = (true, s.shift);
        }
        self.pointer_down(self.pen([280.0 + drag[0], 80.0 + drag[1]], 1.0));
        self.pointer_move(self.pen([80.0, 80.0], 1.0));
        self.pointer_up(self.pen([80.0, 80.0], 1.0));
        self.test_frame();
        let _ = self.shot(&dir.join("patch.png"));
        self.run_fill();
        let (green, ground, label) = (self.layer_px(280, 80), self.layer_px(254, 54), self.canvas.undo.last().map(|e| e.label));
        let near = |p: [u8; 4], q: [u8; 3]| (0..3).all(|k| p[k].abs_diff(q[k]) <= 6);
        check(r, near(green, [25, 178, 51]) && near(ground, [128; 3]) && label == Some("Patch"), &format!("patch: the dragged outline copies that place ({green:?} on {ground:?})"));

        // A big hole: time, memory, and how fast another command ends it.
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        let i = self.canvas.active;
        self.canvas.upload_layer(&self.gpu, i, &crate::depth::Depth::U8.converted(stripes(3000, 2000), self.canvas.depth));
        self.apply_selection(rect_poly([1000.0, 700.0], [1500.0, 1200.0]), SelMode::Replace);
        self.test_frame();
        let rest = crate::ui::private_bytes();
        self.actions.push(Action::ContentFill);
        self.test_frame();
        let mut thread = None;
        if let Dialog::ContentFill(mut s) = std::mem::replace(&mut self.dialog, Dialog::None) {
            self.content_fill_start(&mut s);
            thread = s.thread();
            self.dialog = Dialog::ContentFill(s);
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        self.test_frame();
        let running = matches!(self.dialog, Dialog::ContentFill(_)) && thread.as_ref().is_some_and(|t| t.strong_count() > 0);
        let n = self.canvas.undo.len();
        let t0 = Instant::now();
        self.actions.push(Action::Deselect);
        self.test_frame();
        while thread.as_ref().is_some_and(|t| t.strong_count() > 0) && t0.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let stop = t0.elapsed().as_secs_f32() * 1000.0;
        self.actions.push(Action::Undo);
        self.test_frame();
        let stopped = matches!(self.dialog, Dialog::None) && self.canvas.undo.len() == n;
        self.actions.push(Action::ContentFill);
        self.test_frame();
        let (ms, most) = self.run_fill();
        let done = self.canvas.undo.len() == n + 1;
        let mb = |v: u64| v as f32 / 1048576.0;
        check(
            r,
            running && stopped && stop < 2000.0 && done,
            &format!("content-aware fill of 500 x 500 px at 3000 x 2000: {ms:.0} ms in the background, {:.0} MB more while it works; another command ends it within {stop:.0} ms and changes nothing", mb(most.saturating_sub(rest))),
        );
        self.actions.push(Action::Deselect);
        self.test_frame();
        (self.brush, self.tool, self.color) = old;
    }

    /// Colour balance and photo filter: the pixel version and the layer give the same
    /// picture, "Keep brightness" keeps it, one step each, saved and loaded.
    fn tints(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::adjust::Adjust;
        use crate::app::Dialog;
        let old = (self.brush.clone(), self.tool, self.color);
        let ys = [50, 150, 250];
        let bright = |p: [u8; 4]| 0.3 * p[0] as f32 + 0.59 * p[1] as f32 + 0.11 * p[2] as f32;
        let key = self.keymap.find("Ctrl+B").is_some_and(|c| c.id == "colour_balance");
        let mut v = [0.0; 9];
        (v[3], v[2], v[6]) = (60.0, 50.0, -40.0);
        let sets = [
            Adjust::ColourBalance { v, keep: true },
            Adjust::ColourBalance { v, keep: false },
            Adjust::PhotoFilter { color: [1.0, 0.5, 0.0], density: 40.0, keep: true },
            Adjust::PhotoFilter { color: [1.0, 0.5, 0.0], density: 40.0, keep: false },
        ];
        let (mut same, mut kept, mut steps, mut files) = (true, true, true, true);
        let mut seen = Vec::new();
        for a in sets {
            let k = a.kind() as u8;
            let keeps = a.shade() == crate::adjust::SHADE_KEEP;
            // On the pixels, in the window.
            self.bands();
            let before = ys.map(|y| self.layer_px(150, y));
            let n = self.canvas.undo.len();
            self.actions.push(Action::Tint(k));
            self.test_frame();
            if let Dialog::Tint(d) = &mut self.dialog {
                *d = a.clone();
            }
            self.update_filter_preview();
            self.test_frame();
            if keeps {
                let _ = self.shot(&dir.join(if k == 8 { "balance.png" } else { "photo_filter.png" }));
            }
            self.filter_done(Some(a.name()));
            self.dialog = Dialog::None;
            self.test_frame();
            let px = ys.map(|y| self.layer_px(150, y));
            steps &= self.canvas.undo.len() == n + 1 && self.canvas.undo.last().map(|e| e.label) == Some(a.name());
            self.actions.push(Action::Undo);
            self.test_frame();
            steps &= ys.map(|y| self.layer_px(150, y)) == before && px != before;
            if keeps {
                kept &= (0..3).all(|i| (bright(px[i]) - bright(before[i])).abs() <= 1.5);
            }
            // As a layer.
            self.actions.push(Action::NewAdjust(k));
            self.test_frame();
            steps &= matches!(self.dialog, Dialog::Tint(_));
            if let Dialog::Tint(d) = &mut self.dialog {
                *d = a.clone();
            }
            self.update_filter_preview();
            self.filter_done(Some("Adjustment settings"));
            self.dialog = Dialog::None;
            self.test_frame();
            let shown = ys.map(|y| self.comp_px(150, y));
            same &= (0..3).all(|i| (0..4).all(|c| shown[i][c].abs_diff(px[i][c]) <= 1));
            let path = dir.join("tint.fude");
            files &= crate::io::save_fude(&path, &self.collect_doc()).is_ok();
            self.open_path(path);
            self.test_frame();
            files &= ys.map(|y| self.comp_px(150, y)) == shown && self.canvas.layers.iter().any(|l| l.adjust.as_deref() == Some(&a));
            // And as a Photoshop file.
            let psd = dir.join("tint.psd");
            let merged = self.canvas.read_composite_raw(&mut self.gpu);
            files &= crate::io::export_psd(&psd, &self.collect_doc(), merged).is_ok();
            self.open_path(psd);
            self.test_frame();
            let back = ys.map(|y| self.comp_px(150, y));
            files &= (0..3).all(|i| (0..4).all(|c| back[i][c].abs_diff(shown[i][c]) <= 1)) && self.canvas.layers.iter().any(|l| l.adjust.as_ref().is_some_and(|b| b.kind() == a.kind()));
            seen.push(px.map(|p| [p[0], p[1], p[2]]));
        }
        // 0.5 grey through 40% of an orange glass: 100%, 80% and 60% of it.
        let glass = seen[3][1];
        let sums = glass[0].abs_diff(128) <= 1 && glass[1].abs_diff(102) <= 1 && glass[2].abs_diff(77) <= 1;
        check(r, key && steps, "colour balance (Ctrl+B) and photo filter: a window with preview, one step, undo puts the pixels back");
        check(r, same && files, "colour balance and photo filter layers show what the pixel versions give, also after saving and opening (.fude and PSD)");
        check(r, kept && sums, &format!("photo filter takes the light its colour does not let through ({glass:?} of 128), \"Keep brightness\" holds the brightness ({:?})", seen[0]));

        // Inside the selection only.
        self.bands();
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [100.0, 300.0]), crate::raster::SelMode::Replace);
        self.actions.push(Action::Tint(9));
        self.test_frame();
        self.filter_done(Some("Photo filter"));
        self.dialog = Dialog::None;
        self.actions.push(Action::Deselect);
        self.test_frame();
        let (inside, outside) = (self.layer_px(50, 150), self.layer_px(200, 150));
        check(r, inside[0] > inside[2] + 10 && outside[0] == outside[2], &format!("photo filter stays inside the selection ({inside:?}, outside {outside:?})"));
        (self.brush, self.tool, self.color) = old;
    }

    /// Histogram panel: right counts, the selection counts, not during a stroke, only
    /// while it shows.
    fn histogram(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color, self.ui.dock.encode());
        let rest = || std::thread::sleep(std::time::Duration::from_millis(230));
        self.bands();
        self.hist = Default::default();
        rest();
        self.test_frame();
        let hidden = self.hist.counts.is_none();
        self.ui.dock.show(crate::ui::Pane::Histogram);
        rest();
        self.test_frame();
        let thirds = self.hist.counts.as_ref().is_some_and(|n| [51, 128, 204].iter().all(|&v| (v - 1..=v + 1).map(|i: usize| n[0][i]).sum::<u32>() == 30_000));
        // Red on the top band, only that band selected.
        self.fill_rect([0.0, 0.0], [300.0, 100.0], [1.0, 0.0, 0.0]);
        self.apply_selection(crate::raster::rect_poly([0.0, 0.0], [300.0, 100.0]), crate::raster::SelMode::Replace);
        self.test_frame();
        rest();
        self.test_frame();
        let part = self.hist.counts.as_ref().is_some_and(|n| n[1][255] == 30_000 && n[2][0] == 30_000 && n[1].iter().sum::<u32>() == 30_000);
        self.actions.push(Action::Deselect);
        self.hist.show = 4;
        self.test_frame();
        rest();
        self.test_frame();
        let _ = self.shot(&dir.join("histogram.png"));
        // Pen down and held: the old counts stay until it is lifted.
        self.tool = Tool::Brush;
        self.brush = plain(40.0);
        self.color = [0.0, 0.0, 1.0];
        let before = self.hist.counts.clone();
        let blue = |n: &Option<Box<crate::histogram::Counts>>| n.as_ref().map_or(0, |n| n[3][255]);
        self.pointer_down(self.pen([150.0, 150.0], 1.0));
        self.pointer_move(self.pen([200.0, 150.0], 1.0));
        rest();
        self.test_frame();
        let waits = self.hist.counts == before;
        self.pointer_up(self.pen([200.0, 150.0], 0.0));
        self.test_frame();
        rest();
        self.test_frame();
        let after = blue(&self.hist.counts) > blue(&before) + 500;
        // Hiding the layer leaves the white paper.
        let i = self.canvas.active;
        self.canvas.layers[i].visible = false;
        self.canvas.mark_all_dirty();
        self.test_frame();
        let after = after && self.hist.counts.as_ref().is_some_and(|n| n[0][255] == 90_000);
        check(
            r,
            hidden && thirds && part && waits && after,
            &format!("histogram: only counted while it shows ({hidden}), three bands are three equal bars ({thirds}), the selection only ({part}), waits for the end of a stroke ({waits}, {after})"),
        );
        self.fresh(3000, 2000);
        let _ = self.histogram_now();
        let t0 = std::time::Instant::now();
        let n = self.histogram_now();
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let all = n[0].iter().sum::<u32>();
        check(r, ms < 200.0 && n[0][255] == all && all == 500 * 334, &format!("histogram of 3000 x 2000: {ms:.1} ms, once per change after a rest ({all} pixels looked at)"));
        if let Some(d) = crate::ui::Dock::decode(&old.3) {
            self.ui.dock = d;
        }
        (self.brush, self.tool, self.color) = (old.0, old.1, old.2);
        self.test_frame();
    }
}
