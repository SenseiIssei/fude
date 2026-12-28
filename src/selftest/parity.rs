//! Self test checks for the features from docs/FEATURES.md.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Dialog, Tool};
use crate::brush::Brush;

impl App {
    pub(super) fn parity_features(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.gap_fill(r, check);
        self.reference_image(dir, r, check);
        self.pulled_string(dir, r, check);
        self.lasso_fill_tool(dir, r, check);
        self.shortcuts(r, check);
    }

    /// Every blend mode against a reference worked out here on the CPU, two colour pairs
    /// each; dissolve by how many pixels it lets through at half opacity.
    fn blend_modes(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let pairs = [([0.2, 0.5, 0.8], [0.9, 0.3, 0.6]), ([0.7, 0.6, 0.1], [0.25, 0.75, 0.4])];
        let mut bad = Vec::new();
        let mut worst = 0;
        for (b, s) in pairs {
            self.new_document(64, 64, Some(b));
            self.test_frame();
            self.actions.push(Action::NewLayer);
            self.test_frame();
            self.fill_rect([0.0, 0.0], [64.0, 64.0], s);
            let i = self.canvas.active;
            // The inputs as the layers hold them.
            let px = |c: Option<[f32; 4]>| c.map(|c| [c[0], c[1], c[2]]).unwrap_or_default();
            let s = px(self.canvas.pick(&mut self.gpu, 10, 10, false));
            self.canvas.layers[i].visible = false;
            self.canvas.mark_all_dirty();
            let b = px(self.canvas.pick(&mut self.gpu, 10, 10, true));
            self.canvas.layers[i].visible = true;
            for m in 0..crate::canvas::BLEND_NAMES.len() as u32 {
                if m == 26 {
                    continue;
                }
                self.canvas.layers[i].blend = m;
                self.canvas.mark_all_dirty();
                let got = px(self.canvas.pick(&mut self.gpu, 10, 10, true)).map(|v| (v * 255.0).round() as i32);
                let want = blend_ref(m, b, s).map(|v| (v * 255.0).round() as i32);
                let d = (0..3).map(|k| (got[k] - want[k]).abs()).max().unwrap_or(0);
                worst = worst.max(d);
                if d > 2 {
                    bad.push(format!("{} {got:?} want {want:?}", crate::canvas::BLEND_NAMES[m as usize]));
                }
            }
        }
        // Dissolve at half opacity: about half the pixels show the top colour, the rest the
        // bottom, nothing in between.
        let i = self.canvas.active;
        self.canvas.layers[i].blend = 26;
        self.canvas.layers[i].opacity = 0.5;
        self.canvas.mark_all_dirty();
        let px = self.canvas.read_composite(&mut self.gpu);
        let top = [64u8, 191, 102];
        let (mut on, mut mixed) = (0, 0);
        for p in px.chunks_exact(4) {
            if p[..3].iter().zip(top).all(|(a, b)| (*a as i32 - b as i32).abs() <= 2) {
                on += 1;
            } else if p[..3].iter().zip([179u8, 153, 26]).any(|(a, b)| (*a as i32 - b as i32).abs() > 2) {
                mixed += 1;
            }
        }
        let share = on as f32 / (px.len() / 4) as f32;
        check(
            r,
            bad.is_empty() && (0.4..0.6).contains(&share) && mixed == 0,
            &format!(
                "{} blend modes match the reference within {worst}/255 for two colour pairs {bad:?}; dissolve at 50% shows {:.0}% of pixels, {mixed} in between",
                crate::canvas::BLEND_NAMES.len(),
                share * 100.0
            ),
        );
    }

    /// A Krita file with every blend mode in a group: fude's picture against Krita's own
    /// render of it. Dissolve is left out of the comparison, its noise differs.
    fn krita_file(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        // The test files are in the source folder, not in the exe: a downloaded fude has none.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata");
        if !dir.join("krita-modes.kra").exists() {
            r.push_str("[skip] Krita file with all blend modes: only with the source folder\n");
            return;
        }
        self.open_path(dir.join("krita-modes.kra"));
        self.test_frame();
        let got = self.canvas.read_composite(&mut self.gpu);
        let want = image::open(dir.join("krita-modes.png")).map(|i| i.into_rgba8().into_raw()).unwrap_or_default();
        let mut bad = Vec::new();
        let mut worst = 0;
        if got.len() == want.len() {
            let mut got = got;
            crate::io::unpremultiply(&mut got);
            for (i, (a, b)) in got.chunks_exact(4).zip(want.chunks_exact(4)).enumerate() {
                let (x, y) = (i % 40, i / 40);
                if (33..36).contains(&x) && (10..13).contains(&y) {
                    continue;
                }
                let d = a.iter().zip(b).map(|(p, q)| (*p as i32 - *q as i32).abs()).max().unwrap_or(0);
                worst = worst.max(d);
                if d > 3 && bad.len() < 6 {
                    bad.push(format!("({x},{y}) {a:?} vs {b:?}"));
                }
            }
        }
        check(
            r,
            got_len_ok(&want, self.canvas.w, self.canvas.h) && bad.is_empty() && self.canvas.layers.len() == 29,
            &format!("Krita file with all 27 blend modes in a group looks as Krita renders it (within {worst}/255) {bad:?}"),
        );
    }

    /// An Alt+click with the current tool.
    pub(super) fn alt_click(&mut self, d: [f32; 2]) {
        self.set_test_mods(false, true);
        self.pointer_down(self.pen(d, 0.5));
        self.pointer_up(self.pen(d, 0.5));
        self.set_test_mods(false, false);
    }

    /// Clone stamp and healing brush: Alt+click sets the source, strokes copy from it at
    /// a fixed offset, healing takes on the light of the spot, Ctrl+Z mid stroke undoes it.
    fn clone_heal(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color);
        self.new_document(300, 200, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([40.0, 40.0], [80.0, 80.0], [0.9, 0.1, 0.1]);
        self.brush = Brush { size: 30.0, hardness: 1.0, flow: 1.0, opacity: 1.0, size_pressure: 0.0, spacing: 0.05, smoothing: 0.0, ..Brush::base("Test") };
        self.tool = Tool::Clone;
        let steps = self.canvas.undo.len();
        // No source yet: nothing happens.
        self.pressure_line([200.0, 60.0], [205.0, 60.0], 1.0);
        let refused = self.canvas.undo.len() == steps && self.status_text().contains("Alt+click");
        self.alt_click([60.0, 60.0]);
        let t0 = Instant::now();
        self.pressure_line([200.0, 60.0], [210.0, 60.0], 1.0);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let copied = self.layer_px(203, 60);
        let label = self.canvas.undo.last().map(|e| e.label);
        // Aligned: the next stroke keeps the offset, so below the square comes nothing.
        self.pressure_line([200.0, 160.0], [210.0, 160.0], 1.0);
        let aligned = self.layer_px(203, 160)[3] == 0 && self.clone_off == Some([140.0, 0.0]);
        check(
            r,
            refused && copied[0] > 200 && copied[1] < 50 && copied[3] == 255 && label == Some("Clone stamp") && aligned,
            &format!("clone stamp: refused without a source, copies the red square ({copied:?}) as one step, keeps the offset for the next stroke; {ms:.1} ms for a stroke"),
        );

        // Healing: dark ground with dots copied onto light ground stays light, dots kept.
        self.new_document(300, 200, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([0.0, 0.0], [150.0, 200.0], [0.3, 0.3, 0.3]);
        self.fill_rect([150.0, 0.0], [300.0, 200.0], [0.8, 0.8, 0.8]);
        self.fill_rect([58.0, 98.0], [62.0, 102.0], [0.0, 0.0, 0.0]);
        self.brush.size = 40.0;
        for (tool, at) in [(Tool::Clone, 100.0), (Tool::Heal, 160.0)] {
            self.tool = tool;
            self.alt_click([60.0, 100.0]);
            self.pressure_line([240.0, at], [241.0, at], 1.0);
        }
        let _ = self.shot(&dir.join("clone-heal.png"));
        let (cl, healed, dot) = (self.layer_px(252, 100), self.layer_px(252, 160), self.layer_px(240, 160));
        let label = self.canvas.undo.last().map(|e| e.label);
        // Cancelling a stroke that is still going (undo from inside the canvas) puts the
        // layer back instead of leaving the change without a step.
        let n = self.canvas.undo.len();
        let before = self.canvas.read_layer(&self.gpu, self.canvas.active);
        self.tool = Tool::Clone;
        self.alt_click([240.0, 40.0]);
        self.pointer_down(self.pen([100.0, 40.0], 1.0));
        for k in 1..=10 {
            self.pointer_move(self.pen([100.0 + k as f32 * 4.0, 40.0], 1.0));
        }
        self.test_frame();
        let changed = self.layer_px(120, 40)[0] > 150;
        self.canvas.cancel_stroke_gpu(&self.gpu);
        self.pointer_up(self.pen([140.0, 40.0], 1.0));
        self.test_frame();
        let back = self.canvas.read_layer(&self.gpu, self.canvas.active) == before && self.canvas.undo.len() == n;
        check(
            r,
            cl[0] < 100 && healed[0] > 170 && (healed[0] as i32 - dot[0] as i32) > 40 && label == Some("Healing brush") && changed && back,
            &format!("healing brush: dark ground copied onto light stays light ({} where the clone stamp gives {}), the dot comes along ({}); cancelling a stroke midway puts the layer back ({back})", healed[0], cl[0], dot[0]),
        );
        // Cost once the pipeline exists: a short stroke with 4 frames, small and big picture.
        self.tool = Tool::Heal;
        let t0 = Instant::now();
        self.pressure_line([240.0, 40.0], [280.0, 40.0], 1.0);
        let small = t0.elapsed().as_secs_f32() * 1000.0;
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.alt_click([500.0, 500.0]);
        let t0 = Instant::now();
        self.pressure_line([1500.0, 1000.0], [1540.0, 1000.0], 1.0);
        let big = t0.elapsed().as_secs_f32() * 1000.0;
        self.tool = Tool::Brush;
        let t0 = Instant::now();
        self.pressure_line([1500.0, 1200.0], [1540.0, 1200.0], 1.0);
        let plain = t0.elapsed().as_secs_f32() * 1000.0;
        check(r, true, &format!("healing brush, 40 px stroke with 4 frames: {small:.1} ms at 300 x 200, {big:.1} ms at 3000 x 2000 (plain brush {plain:.1} ms)"));
        (self.brush, self.tool, self.color) = old;
    }

    /// A straight line at one pressure.
    pub(super) fn pressure_line(&mut self, a: [f32; 2], b: [f32; 2], pressure: f32) {
        self.pointer_down(self.pen(a, pressure));
        for k in 1..=40 {
            let t = k as f32 / 40.0;
            self.pointer_move(self.pen([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], pressure));
            if k % 10 == 0 {
                self.test_frame();
            }
        }
        self.pointer_up(self.pen(b, pressure));
        self.test_frame();
    }

    /// Opacity from pressure: a light stroke stays light however many dabs overlap, and
    /// crossing a darker part of the stroke does not lighten it.
    fn brush_dynamics(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let old = (self.brush.clone(), self.tool, self.color);
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.tool = Tool::Brush;
        self.color = [0.0, 0.0, 0.0];
        self.brush = Brush { size: 20.0, hardness: 1.0, flow: 1.0, opacity: 1.0, size_pressure: 0.0, flow_pressure: 0.0, opacity_pressure: 1.0, smoothing: 0.0, spacing: 0.05, ..Brush::base("Test") };
        let t0 = Instant::now();
        self.pressure_line([40.0, 60.0], [360.0, 60.0], 0.3);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let light = self.comp_px(200, 60);
        // One stroke: firm across, then light down through it.
        self.pointer_down(self.pen([40.0, 200.0], 1.0));
        for k in 1..=40 {
            self.pointer_move(self.pen([40.0 + 4.0 * k as f32, 200.0], 1.0));
        }
        for k in 1..=40 {
            self.pointer_move(self.pen([200.0, 200.0 + 2.0 * k as f32], 0.3));
        }
        for k in 1..=60 {
            self.pointer_move(self.pen([200.0, 280.0 - 2.0 * k as f32], 0.3));
        }
        self.pointer_up(self.pen([200.0, 160.0], 0.3));
        self.test_frame();
        let (crossed, light2) = (self.comp_px(200, 200), self.comp_px(200, 170));
        let pipes = self.gpu.dynamics.get().is_some();
        // Flow from pressure for comparison: the same light line builds up much darker.
        self.brush.opacity_pressure = 0.0;
        self.brush.flow_pressure = 1.0;
        let t0 = Instant::now();
        self.pressure_line([40.0, 120.0], [360.0, 120.0], 0.3);
        let ms_plain = t0.elapsed().as_secs_f32() * 1000.0;
        let flow = self.comp_px(200, 120);
        check(
            r,
            (135..=165).contains(&light[0]) && crossed[0] < 20 && (135..=165).contains(&light2[0]) && flow[0] < 60 && pipes && self.canvas.stroke.is_none(),
            &format!("opacity from pressure: a light line (pressure 0.3, 0.41 after the curve) stays at {} (flow from pressure builds up to {}), crossing the firm part keeps it at {}; {ms:.1} ms for the line, {ms_plain:.1} ms without", light[0], flow[0], crossed[0]),
        );
        // Cost once the pipelines exist, on a small and a big picture.
        self.brush.opacity_pressure = 1.0;
        self.brush.flow_pressure = 0.0;
        let t0 = Instant::now();
        self.pressure_line([40.0, 250.0], [360.0, 250.0], 0.3);
        let again = t0.elapsed().as_secs_f32() * 1000.0;
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        let t0 = Instant::now();
        self.pressure_line([400.0, 1000.0], [2600.0, 1000.0], 0.3);
        let big = t0.elapsed().as_secs_f32() * 1000.0;
        self.brush.opacity_pressure = 0.0;
        let t0 = Instant::now();
        self.pressure_line([400.0, 1200.0], [2600.0, 1200.0], 0.3);
        let big_plain = t0.elapsed().as_secs_f32() * 1000.0;
        check(r, self.comp_px(1500, 1000)[0] < 200, &format!("opacity from pressure, cost per line with 4 frames: {again:.1} ms at 400 x 300; {big:.1} ms at 3000 x 2000 ({big_plain:.1} ms without)"));

        // Colour dynamics: dabs between the foreground and background colour, at the
        // brush opacity, one undo step, nothing left over after the stroke.
        let old_bg = self.bg;
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        (self.color, self.bg) = ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        self.brush = Brush { size: 24.0, hardness: 1.0, flow: 1.0, opacity: 1.0, size_pressure: 0.0, spacing: 0.6, smoothing: 0.0, bg_jitter: 1.0, ..Brush::base("Test") };
        let steps = self.canvas.undo.len();
        let t0 = Instant::now();
        self.pressure_line([30.0, 80.0], [370.0, 80.0], 1.0);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let px: Vec<[u8; 4]> = (0..12).map(|k| self.layer_px(40 + k * 28, 80)).collect();
        let reds: Vec<u8> = px.iter().map(|p| p[0]).collect();
        let spread = reds.iter().max().unwrap() - reds.iter().min().unwrap();
        let pure = px.iter().all(|p| p[1] < 20 && p[3] > 240 && (p[0] as u32 + p[2] as u32) > 200);
        let one_step = self.canvas.undo.len() == steps + 1 && self.canvas.stroke.is_none();
        // Hue jitter at half opacity: other hues, and the layer only half covered.
        self.brush = Brush { opacity: 0.5, hue_jitter: 1.0, bg_jitter: 0.0, ..self.brush.clone() };
        self.pressure_line([30.0, 200.0], [370.0, 200.0], 1.0);
        let hues: Vec<[u8; 4]> = (0..12).map(|k| self.layer_px(40 + k * 28, 200)).collect();
        let half = hues.iter().all(|p| (110..=145).contains(&p[3]));
        self.brush = Brush { opacity: 1.0, spacing: 0.1, hue_jitter: 0.3, val_jitter: 0.4, bg_jitter: 0.5, ..self.brush.clone() };
        let t0 = Instant::now();
        self.pressure_line([30.0, 140.0], [370.0, 140.0], 1.0);
        let again = t0.elapsed().as_secs_f32() * 1000.0;
        self.brush.size = 60.0;
        self.test_stroke(260.0, 40.0, 360.0, 25.0);
        self.test_frame();
        let _ = self.shot(&dir.join("colour-dynamics.png"));
        let other = hues.iter().filter(|p| p[1] > 40 || p[2] > 40).count();
        check(
            r,
            spread > 80 && pure && one_step && half && other >= 4,
            &format!("colour dynamics: dabs between red and blue (red {reds:?}), with hue jitter {other} of 12 dabs another hue at half opacity (alpha {}), one undo step; {ms:.1} ms for the first line (pipeline made), {again:.1} ms for the next", hues[0][3]),
        );
        self.bg = old_bg;

        // Wet mixing: a smudge brush with paint load lays down its own colour mixed with
        // the paint it drags along; without load it only smears.
        let wet = |load: f32| Brush { size: 40.0, hardness: 0.6, opacity: 1.0, flow_pressure: 0.0, size_pressure: 0.0, spacing: 0.04, smoothing: 0.0, smudge: true, paint_load: load, ..Brush::base("Test") };
        let mut mixed = Vec::new();
        let mut ms = 0.0;
        for load in [0.0, 0.5] {
            self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
            self.test_frame();
            self.actions.push(Action::NewLayer);
            self.test_frame();
            self.fill_rect([0.0, 0.0], [200.0, 300.0], [1.0, 0.0, 0.0]);
            self.fill_rect([200.0, 0.0], [400.0, 300.0], [0.0, 0.0, 1.0]);
            (self.color, self.brush) = ([0.0, 1.0, 0.0], wet(load));
            let steps = self.canvas.undo.len();
            let t0 = Instant::now();
            self.pressure_line([120.0, 150.0], [300.0, 150.0], 1.0);
            ms = t0.elapsed().as_secs_f32() * 1000.0;
            mixed.push((self.layer_px(250, 150), self.canvas.undo.len() == steps + 1 && self.canvas.stroke.is_none()));
        }
        // A smudge that starts over the right and bottom edge leaves no holes there.
        self.brush.paint_load = 0.0;
        self.pressure_line([396.0, 296.0], [300.0, 200.0], 1.0);
        let edge_ok = (0..12).all(|k| self.layer_px(399 - k, 299 - k)[3] == 255 && self.layer_px(399, 290 - k * 4)[3] == 255);
        self.color = [1.0, 0.85, 0.1];
        (self.brush.size, self.brush.paint_load) = (60.0, 0.5);
        self.test_stroke(70.0, 30.0, 380.0, 30.0);
        self.color = [0.0, 1.0, 0.0];
        self.test_stroke(240.0, 380.0, 30.0, 25.0);
        self.test_frame();
        let _ = self.shot(&dir.join("wet-mixing.png"));
        let (smear, wet_px) = (mixed[0].0, mixed[1].0);
        check(
            r,
            smear[0] > 60 && smear[1] < 10 && wet_px[1] > 50 && (wet_px[0] > 20 || wet_px[2] > 20) && mixed.iter().all(|m| m.1) && edge_ok,
            &format!("wet mixing: without paint load red is only dragged into the blue ({smear:?}), with paint load 0.5 the green brush mixes with it ({wet_px:?}); one undo step each; no holes where a smudge starts over the edge ({edge_ok}); {ms:.1} ms for the line"),
        );
        (self.brush, self.tool, self.color) = old;
    }

    /// Photoshop brush files: both layouts come in as presets with their names, spacing
    /// and tip picture, and paint. The tips this writes are removed again.
    fn abr_import(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::abr::fixtures;
        let before = self.brushes.len();
        let (old_brush, old_idx, old_tool) = (self.brush.clone(), self.brush_idx, self.tool);
        let (v2, v6) = (dir.join("leaves.abr"), dir.join("ink.abr"));
        let _ = std::fs::write(&v2, fixtures::v2_file());
        let _ = std::fs::write(&v6, fixtures::v6_file());
        let t0 = Instant::now();
        let n2 = self.import_abr(&v2);
        let n6 = self.import_abr(&v6);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let new: Vec<_> = self.brushes[before..].to_vec();
        let names: Vec<&str> = new.iter().map(|b| b.name.as_str()).collect();
        let spacing: Vec<f32> = new.iter().map(|b| b.spacing).collect();
        // The tip as the stamp shader gets it: dark (255) in the middle, clear at the corner.
        let tip = new.first().and_then(|b| crate::tips::tip_pixels(b.tip, &b.tip_file));
        let n = crate::gpu::TIP_SIZE as usize;
        let tip_ok = tip.as_ref().is_some_and(|t| t[n * n / 2 + n / 2] > 200 && t[0] == 0);
        let picked = self.brush.name == "Dry ink" && self.tool == Tool::Brush && self.brush_idx == before + 2;
        let bad = dir.join("bad.abr");
        let _ = std::fs::write(&bad, [0u8, 6, 0, 2, b'8', b'B']);
        let n_bad = self.import_abr(&bad);
        let said = self.status_text().contains("Could not read");

        self.new_document(300, 200, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.brush.size = 40.0;
        self.color = [0.0, 0.0, 0.0];
        self.test_stroke(100.0, 40.0, 260.0, 0.0);
        self.test_frame();
        let painted = self.comp_px(150, 100);
        check(
            r,
            n2 == 2 && n6 == 2 && names == ["Leaf 1", "Leaf 2", "Dry ink", "Grass tuft"] && spacing == [0.25, 0.5, 0.1, 0.5] && tip_ok && picked && n_bad == 0 && said && painted[0] < 128,
            &format!("ABR import (versions 2 and 6): {names:?}, spacing {spacing:?}, tip from the file, picked and paints ({painted:?}); a damaged file is refused; {ms:.1} ms for both"),
        );
        for b in &new {
            let _ = std::fs::remove_file(crate::brush::tips_dir().join(&b.tip_file));
        }
        self.brushes.truncate(before);
        (self.brush, self.brush_idx, self.tool) = (old_brush, old_idx, old_tool);
    }

    /// Liquify pushes paint along while the window is open, changes the layer only on
    /// Apply as one step, and frees its grid afterwards.
    fn liquify_check(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::liquify::Mode;
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([180.0, 0.0], [220.0, 300.0], [0.1, 0.2, 0.9]);
        let i = self.canvas.active;
        let before = self.canvas.read_layer(&self.gpu, i);
        let steps0 = self.canvas.undo.len();
        self.actions.push(Action::Liquify);
        self.test_frame();
        let opened = matches!(self.dialog, Dialog::Liquify);
        let kb = self.liquify.as_ref().map_or(0, |l| l.field.bytes() / 1024);
        if let Some(l) = self.liquify.as_mut() {
            (l.mode, l.size, l.strength) = (Mode::Push, 120.0, 1.0);
        }
        let t0 = Instant::now();
        self.pointer_down(self.pen([200.0, 150.0], 0.5));
        for k in 1..=12 {
            self.pointer_move(self.pen([200.0 + 5.0 * k as f32, 150.0], 0.5));
            if k % 4 == 0 {
                self.test_frame();
            }
        }
        self.pointer_up(self.pen([260.0, 150.0], 0.5));
        let ms = t0.elapsed().as_secs_f32() * 1000.0 / 12.0;
        self.test_frame();
        let (pushed, away) = (self.comp_px(240, 150), self.comp_px(240, 15));
        let untouched = self.canvas.read_layer(&self.gpu, i) == before;
        let _ = self.shot(&dir.join("liquify.png"));
        self.liquify_done(true);
        self.test_frame();
        let label = self.canvas.undo.last().map(|e| e.label);
        let applied = self.layer_px(240, 150);
        let freed = self.liquify.is_none() && self.canvas.lut.is_none();
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.canvas.read_layer(&self.gpu, i) == before;
        check(
            r,
            opened && pushed[2] > 200 && pushed[0] < 60 && away[0] > 240 && untouched && applied[2] > 200 && applied[3] > 240 && label == Some("Liquify") && freed && undone,
            &format!("liquify pushes the stripe along ({pushed:?}, above the brush {away:?}), the layer changes only on Apply, one step, undo; grid {kb} KB, freed after; {ms:.2} ms per move"),
        );

        // Twirl works while the pen rests; Restore all and Apply with nothing left adds no step.
        self.actions.push(Action::Liquify);
        self.test_frame();
        if let Some(l) = self.liquify.as_mut() {
            (l.mode, l.size, l.strength) = (Mode::TwirlRight, 200.0, 1.0);
        }
        self.pointer_down(self.pen([200.0, 150.0], 0.5));
        // About a second of rest; more frames when the machine is busy with other work.
        for n in 0..600 {
            std::thread::sleep(std::time::Duration::from_millis(15));
            self.test_frame();
            if n >= 59 && n % 20 == 19 && self.comp_px(200, 100)[0] > 100 {
                break;
            }
        }
        self.pointer_up(self.pen([200.0, 150.0], 0.5));
        let twisted = self.comp_px(200, 100);
        if let Some(l) = self.liquify.as_mut() {
            l.field.reset();
        }
        self.liquify_upload(None);
        self.test_frame();
        let restored = self.comp_px(200, 100);
        let steps = self.canvas.undo.len();
        self.liquify_done(true);
        check(
            r,
            twisted[0] > 100 && restored[2] > 200 && restored[0] < 60 && self.canvas.undo.len() == steps && steps == steps0,
            &format!("twirl turns the stripe while the pen rests ({twisted:?}), Restore all brings it back ({restored:?}) and adds no step"),
        );

        // Speed on a bigger picture: every move redraws the whole warped layer.
        self.new_document(3000, 2000, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.fill_rect([1400.0, 0.0], [1600.0, 2000.0], [0.1, 0.2, 0.9]);
        self.actions.push(Action::Liquify);
        self.test_frame();
        let kb = self.liquify.as_ref().map_or(0, |l| l.field.bytes() / 1024);
        if let Some(l) = self.liquify.as_mut() {
            (l.mode, l.size, l.strength) = (Mode::Push, 300.0, 1.0);
        }
        let t0 = Instant::now();
        self.pointer_down(self.pen([1500.0, 1000.0], 0.5));
        for k in 1..=30 {
            self.pointer_move(self.pen([1500.0 + 10.0 * k as f32, 1000.0], 0.5));
            self.test_frame();
        }
        self.pointer_up(self.pen([1800.0, 1000.0], 0.5));
        let _ = self.gpu.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None });
        let ms = t0.elapsed().as_secs_f32() * 1000.0 / 30.0;
        let pushed = self.comp_px(1650, 1000);
        self.liquify_done(false);
        check(r, pushed[2] > 200 && pushed[0] < 60, &format!("liquify on 3000 x 2000: {ms:.2} ms per move with a frame, grid {kb} KB"));
    }

    /// Adjustment layers change what is below without touching it, follow their mask,
    /// keep through undo and saving, merge down for good, and cost 1 KB until painted on.
    fn adjustment_layers(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::adjust::Adjust;
        let near = |a: [u8; 4], b: [u8; 3]| a[..3].iter().zip(b).all(|(x, y)| x.abs_diff(y) <= 2);
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([0.0, 0.0], [200.0, 300.0], [0.9, 0.1, 0.1]);
        let (n0, red_i) = (self.canvas.layers.len(), self.canvas.active);
        let t0 = Instant::now();
        self.actions.push(Action::NewAdjust(4));
        self.test_frame();
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let inv = (self.comp_px(100, 150), self.comp_px(300, 150));
        let l = &self.canvas.layers[self.canvas.active];
        let bytes = l.tex.bytes() + l.mask.as_ref().map_or(0, |m| m.bytes());
        let ok = self.canvas.layers.len() == n0 + 1 && matches!(l.adjust.as_deref(), Some(Adjust::Invert)) && l.mask.is_none();
        let below = self.canvas.read_layer(&self.gpu, red_i);
        let kept = below[(150 * 400 + 100) * 4] > 225;
        check(
            r,
            ok && bytes == 256 * self.canvas.depth.bytes() as u64 && near(inv.0, [25, 230, 230]) && near(inv.1, [0, 0, 0]) && kept,
            &format!("an Invert adjustment layer inverts what is below and leaves its pixels alone ({:?} {:?}, {bytes} bytes, {ms:.1} ms)", inv.0, inv.1),
        );

        // Painting on it paints its mask, made on the first stroke; undo takes both back.
        let pixels_before = self.canvas.read_layer(&self.gpu, red_i);
        self.tool = Tool::Brush;
        self.brush.size = 40.0;
        self.brush.opacity = 1.0;
        self.set_color([0.0, 0.0, 0.0]);
        // Wavy, so its box holds unpainted parts that must stay as they were.
        self.test_stroke(150.0, 20.0, 380.0, 40.0);
        self.test_frame();
        // Its crests are at x 80 and 320 (y 190); y 110 to 120 there is in its box, off it.
        let painted = (self.comp_px(80, 190), self.comp_px(80, 120), self.canvas.layers[self.canvas.active].mask.is_some());
        let off_stroke = self.comp_px(320, 110);
        let untouched = self.canvas.read_layer(&self.gpu, red_i) == pixels_before;
        self.actions.push(Action::Undo);
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.canvas.layers[self.canvas.active].mask.is_none() && near(self.comp_px(100, 150), [25, 230, 230]);
        check(
            r,
            painted.2 && painted.0[0] > 120 && near(painted.1, [25, 230, 230]) && near(off_stroke, [0, 0, 0]) && untouched && undone,
            &format!("painting on an adjustment layer paints its mask (hidden {:?}, shown {:?}, in the stroke's box {off_stroke:?}), undo removes it", painted.0, painted.1),
        );

        // Settings change live from the dialog, as one history step.
        self.actions.push(Action::NewAdjust(0));
        self.test_frame();
        let opened = matches!(self.dialog, Dialog::Levels { .. });
        let t0 = Instant::now();
        if let Dialog::Levels { v, .. } = &mut self.dialog {
            v[3] = 128.0;
        }
        self.update_filter_preview();
        self.test_frame();
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let live = self.comp_px(300, 150);
        self.filter_done(Some("Levels"));
        self.dialog = Dialog::None;
        self.actions.push(Action::Undo);
        self.test_frame();
        let undone = self.comp_px(300, 150);
        self.actions.push(Action::Redo);
        self.test_frame();
        let redone = self.comp_px(300, 150);
        check(
            r,
            opened && near(live, [128, 128, 128]) && near(undone, [0, 0, 0]) && near(redone, [128, 128, 128]),
            &format!("Levels as an adjustment layer: live {live:?}, undo {undone:?}, redo {redone:?}, {ms:.1} ms per change"),
        );

        for g in 0..3 {
            if let Some(k) = self.ui.dock.groups[g].iter().position(|p| *p == crate::ui::Pane::Layers) {
                self.ui.dock.open[g] = k;
                self.ui.dock.folded[g] = false;
            }
        }
        self.test_frame();
        let _ = self.shot(&dir.join("adjust.png"));
        // Pixel tools refuse it.
        let n = self.canvas.layers.len();
        self.actions.push(Action::FillFg);
        self.actions.push(Action::Filter(crate::app::FilterKind::Blur));
        self.test_frame();
        let refused = self.canvas.layers.len() == n && matches!(self.dialog, Dialog::None) && near(self.comp_px(300, 150), [128, 128, 128]);
        check(r, refused, "fill and filters refuse an adjustment layer instead of changing its table");

        // Saved and opened again: same picture, same settings.
        let shown = [self.comp_px(100, 150), self.comp_px(300, 150), self.comp_px(100, 30)];
        let kinds: Vec<Option<usize>> = self.canvas.layers.iter().map(|l| l.adjust.as_ref().map(|a| a.kind())).collect();
        let path = dir.join("adjust.fude");
        let saved = crate::io::save_fude(&path, &self.collect_doc());
        self.open_path(path.clone());
        self.test_frame();
        let back = [self.comp_px(100, 150), self.comp_px(300, 150), self.comp_px(100, 30)];
        let kinds_back: Vec<Option<usize>> = self.canvas.layers.iter().map(|l| l.adjust.as_ref().map(|a| a.kind())).collect();
        check(
            r,
            saved.is_ok() && kinds == kinds_back && shown.iter().zip(&back).all(|(a, b)| near(*a, [b[0], b[1], b[2]])),
            &format!("adjustment layers survive saving and opening ({kinds_back:?})"),
        );

        // A PSD keeps them as adjustment layers: opened again it looks the same.
        let merged = self.canvas.read_composite_raw(&mut self.gpu);
        let psd = dir.join("adjust.psd");
        let res = crate::io::export_psd(&psd, &self.collect_doc(), merged);
        self.open_path(psd);
        self.test_frame();
        let back = [self.comp_px(100, 150), self.comp_px(300, 150), self.comp_px(100, 30)];
        let kinds_back: Vec<Option<usize>> = self.canvas.layers.iter().map(|l| l.adjust.as_ref().map(|a| a.kind())).collect();
        check(
            r,
            res.is_ok() && kinds == kinds_back && shown.iter().zip(&back).all(|(a, b)| near(*a, [b[0], b[1], b[2]])),
            &format!("adjustment layers survive a PSD round trip ({kinds_back:?}, {shown:?} and {back:?})"),
        );
        self.open_path(path);
        self.test_frame();

        // Merge down makes the change part of the layer below.
        self.canvas.active = self.canvas.layers.iter().position(|l| matches!(l.adjust.as_deref(), Some(Adjust::Invert))).unwrap_or(0);
        self.actions.push(Action::MergeDown);
        self.test_frame();
        let px = self.canvas.read_layer(&self.gpu, self.canvas.active);
        let at = (150 * 400 + 100) * 4;
        let merged_ok = self.canvas.layers.iter().filter(|l| l.adjust.is_some()).count() == 1 && px[at] < 40 && px[at + 1] > 200;
        check(r, merged_ok, &format!("merging an Invert layer down inverts the layer's own pixels ({:?})", &px[at..at + 4]));
    }

    /// Every command is in the palette, no key does two things in either profile, and
    /// keys reach the brush, the layers and the view through the keyboard path.
    fn shortcuts(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        use crate::keys::{Keymap, Profile, Target};
        let entries = self.palette_entries();
        let missing: Vec<&str> = self
            .keymap
            .cmds
            .iter()
            .filter(|c| !matches!(c.target, Target::Act(Action::CommandPalette)))
            .filter(|c| !entries.iter().any(|e| e.1 == c.label))
            .map(|c| c.label)
            .collect();
        check(r, missing.is_empty() && self.keymap.cmds.len() > 120, &format!("every one of the {} commands is in the command palette (missing {missing:?})", self.keymap.cmds.len()));
        let mut clashes = Vec::new();
        for p in [Profile::Photoshop, Profile::Krita] {
            let mut s = crate::settings::Settings::default();
            s.set("key_profile", p.key());
            let km = Keymap::new(&s);
            let mut seen = std::collections::HashMap::new();
            for (i, c) in km.cmds.iter().enumerate() {
                for k in km.keys(i).split(", ").filter(|k| !k.is_empty()) {
                    if let Some(other) = seen.insert(k.to_string(), c.id) {
                        clashes.push(format!("{p:?} {k}: {other} and {}", c.id));
                    }
                    if crate::keys::RESERVED.contains(&k) {
                        clashes.push(format!("{p:?} {k} reserved"));
                    }
                }
            }
        }
        let bound = self.keymap.cmds.iter().enumerate().filter(|(i, _)| !self.keymap.keys(*i).is_empty()).count();
        check(r, clashes.is_empty(), &format!("no key does two things in the Photoshop or Krita set ({bound} commands have keys) {clashes:?}"));

        // Through the keyboard path: brush keys, AltGr on a German keyboard, layer steps.
        self.tool = Tool::Brush;
        let size0 = self.current_brush().size;
        self.key_test("]", false, false, false, false);
        let bigger = self.current_brush().size > size0;
        self.key_test("[", false, false, false, true);
        let altgr = (self.current_brush().size - size0).abs() < 0.01;
        let hard0 = self.current_brush().hardness;
        self.key_test("[", false, true, false, false);
        let softer = self.current_brush().hardness < hard0 || hard0 == 0.0;
        self.key_test("]", false, true, false, false);
        self.key_test("5", false, false, false, false);
        let half = (self.current_brush().opacity - 0.5).abs() < 0.01;
        self.key_test("0", false, false, false, false);
        let full = (self.current_brush().opacity - 1.0).abs() < 0.01;
        self.canvas.active = 0;
        self.key_test("]", false, false, true, false);
        let above = self.canvas.active;
        self.key_test("[", false, false, true, false);
        let steps = above > 0 && self.canvas.active == 0;
        check(
            r,
            bigger && altgr && softer && half && full && steps,
            &format!("] grows the brush, AltGr+8 ([) shrinks it, Shift+[ softens, 5 and 0 set opacity, Alt+] and Alt+[ step through layers ({bigger} {altgr} {softer} {half} {full} {steps})"),
        );
        let mirrored = self.view.flip;
        let mut fake = crate::settings::Settings::default();
        self.keymap.set_profile(Profile::Krita, &mut fake);
        self.key_test("m", false, false, false, false);
        let krita_m = self.view.flip != mirrored;
        self.key_test("m", false, false, false, false);
        self.keymap.set_profile(Profile::Photoshop, &mut fake);
        let ps_f = self.keymap.find("F").map(|c| c.id) == Some("mirror") && self.keymap.find("M").map(|c| c.id) == Some("t_rect");
        check(r, krita_m && ps_f && self.view.flip == mirrored, "the Krita set mirrors with M, the Photoshop set keeps M for the rectangle and F for mirroring");
    }

    /// Lasso fill: drag a loop with the pen, the inside fills; a selection limits it.
    fn lasso_fill_tool(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let n_layers = self.canvas.layers.len();
        self.tool = Tool::LassoFill;
        self.set_color([0.2, 0.6, 0.3]);
        let (c, rad) = ([800.0f32, 900.0f32], 120.0f32);
        let lasso = |app: &mut App| {
            app.pointer_down(app.pen([c[0] + rad, c[1]], 0.7));
            for i in 1..=60 {
                let a = i as f32 / 60.0 * std::f32::consts::TAU;
                let p = app.pen([c[0] + rad * a.cos(), c[1] + rad * a.sin()], 0.7);
                app.pointer_move(p);
                if i == 40 {
                    app.test_frame();
                }
            }
            let end = app.pen([c[0] + rad * 0.99, c[1] + 2.0], 0.7);
            app.pointer_up(end);
            app.test_frame();
        };
        let steps = self.canvas.steps_total;
        let t0 = Instant::now();
        lasso(self);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let inside = self.layer_px(c[0] as i32, c[1] as i32);
        let edge = self.layer_px((c[0] + rad - 4.0) as i32, c[1] as i32)[3];
        let out = self.layer_px((c[0] + rad + 6.0) as i32, c[1] as i32)[3];
        let label = self.canvas.undo.last().map(|e| e.label);
        check(
            r,
            inside[3] == 255 && inside[1] > 140 && edge == 255 && out == 0 && self.canvas.steps_total == steps + 1 && label == Some("Lasso fill"),
            &format!("lasso fill fills the loop and nothing outside it, one history step (inside {inside:?}, outside {out}, {ms:.0} ms)"),
        );
        let _ = self.shot(&dir.join("lasso-fill.png"));
        self.actions.push(Action::Undo);
        self.test_frame();
        check(r, self.layer_px(c[0] as i32, c[1] as i32)[3] == 0, "undo takes the lasso fill away");
        // Only the left half is selected: the right half stays empty.
        self.apply_selection(crate::raster::rect_poly([c[0] - 200.0, c[1] - 200.0], [c[0], c[1] + 200.0]), crate::raster::SelMode::Replace);
        lasso(self);
        let left = self.layer_px(c[0] as i32 - 40, c[1] as i32)[3];
        let right = self.layer_px(c[0] as i32 + 40, c[1] as i32)[3];
        check(r, left == 255 && right == 0, &format!("lasso fill keeps inside the selection (left {left}, right {right})"));
        self.actions.push(Action::Deselect);
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        check(r, self.canvas.layers.len() == n_layers - 1, "lasso fill test layer removed");
    }

    /// A zigzag stroke: without the string the brush hits every peak, with a string longer
    /// than the zigzag the line comes out straight and still ends where the pen lifted.
    fn pulled_string(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let n_layers = self.canvas.layers.len();
        self.tool = Tool::Brush;
        self.brush = self.brushes[1].clone();
        self.brush.size = 6.0;
        self.brush.size_pressure = 0.0;
        self.brush.smoothing = 0.0;
        self.set_color([0.1, 0.1, 0.12]);
        let string0 = self.string_len;
        let (x0, x1, amp) = (300.0f32, 1300.0f32, 25.0f32);
        let zigzag = |app: &mut App, y: f32| {
            app.pointer_down(app.pen([x0, y], 0.8));
            let mut k = 1;
            let mut x = x0 + 10.0;
            while x < x1 {
                let p = app.pen([x, y + if k % 2 == 1 { amp } else { -amp }], 0.8);
                app.pointer_move(p);
                if k % 20 == 0 {
                    app.test_frame();
                }
                x += 10.0;
                k += 1;
            }
            let last = app.pen([x1, y], 0.8);
            app.pointer_move(last);
            app.pointer_up(last);
            app.test_frame();
        };
        // Peaks sit at odd steps: x = x0 + 10 k, y + amp.
        let peak_x = (x0 + 10.0 * 51.0) as i32;
        self.string_len = 0.0;
        zigzag(self, 200.0);
        let plain_peak = self.layer_px(peak_x, 200 + amp as i32)[3];
        self.string_len = 60.0;
        let len = self.string_doc_len();
        zigzag(self, 400.0);
        let peak = self.layer_px(peak_x, 400 + amp as i32)[3];
        let row = (385..=415).filter(|&y| self.layer_px(peak_x, y)[3] > 128).count();
        let end = self.layer_px(x1 as i32 - 3, 400)[3];
        check(r, plain_peak > 128, &format!("without a string the zigzag reaches its peaks (alpha {plain_peak})"));
        check(
            r,
            len > 2.0 * amp && peak == 0 && (1..=12).contains(&row) && end > 128,
            &format!("a {len:.0} px string draws the zigzag as a straight line ({row} px thick at a peak, peak alpha {peak}, end alpha {end})"),
        );
        // The string shows on the canvas while drawing.
        self.pointer_down(self.pen([x0, 600.0], 0.8));
        for i in 1..=30 {
            let p = self.pen([x0 + i as f32 * 12.0, 600.0], 0.8);
            self.pointer_move(p);
        }
        let shown = self.engine.string_ends().is_some_and(|(n, p)| ((p[0] - n[0]).hypot(p[1] - n[1]) - len).abs() < 0.5);
        let _ = self.shot(&dir.join("string.png"));
        self.pointer_up(self.pen([x0 + 360.0, 600.0], 0.8));
        check(r, shown && self.engine.string_ends().is_none(), "the string is taut while drawing and gone after");
        self.string_len = string0;
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        check(r, self.canvas.layers.len() == n_layers - 1, "string test layer removed");
    }

    /// Opens a picture as reference, picks both halves' colours from its window, closes it.
    fn reference_image(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        let check_before = self.reference.is_none();
        let textures = self.ctx.tex_manager().read().num_allocated();
        let (w, h) = (2400u32, 1200u32);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for (i, p) in px.chunks_exact_mut(4).enumerate() {
            let left = (i as u32 % w) < w / 2;
            p.copy_from_slice(if left { &[200, 40, 30, 255] } else { &[30, 60, 210, 255] });
        }
        let path = dir.join("reference.png");
        let _ = image::save_buffer(&path, &px, w, h, image::ExtendedColorType::Rgba8);
        drop(px);
        let t0 = Instant::now();
        self.open_reference(&path);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.test_frame();
        self.test_frame();
        let size = self.reference.as_ref().map(|r| (r.w, r.h));
        check(
            r,
            check_before && size == Some((crate::reference::MAX_SIDE, crate::reference::MAX_SIDE / 2)),
            &format!("a 2400 x 1200 reference opens scaled to {size:?} ({ms:.0} ms)"),
        );
        let rect = self.reference.as_ref().map_or(egui::Rect::NOTHING, |r| r.rect);
        let tool = self.tool;
        self.set_color([0.5, 0.5, 0.5]);
        self.click(egui::pos2(rect.min.x + rect.width() * 0.25, rect.center().y));
        let left = self.color;
        self.click(egui::pos2(rect.min.x + rect.width() * 0.75, rect.center().y));
        let right = self.color;
        let near = |c: [f32; 3], t: [u8; 3]| c.iter().zip(t).all(|(a, b)| (a * 255.0 - b as f32).abs() < 3.0);
        check(
            r,
            rect.width() > 100.0 && near(left, [200, 40, 30]) && near(right, [30, 60, 210]) && self.tool == tool,
            &format!("clicks on the reference pick its colours (rect {:.0} x {:.0}, {left:?}, {right:?})", rect.width(), rect.height()),
        );
        let _ = self.shot(&dir.join("reference-window.png"));
        self.reference = None;
        self.test_frame();
        let after = self.ctx.tex_manager().read().num_allocated();
        check(r, after == textures, &format!("closing the reference frees its texture ({textures} textures before, {after} after)"));
    }

    /// A ring with an opening: an ordinary fill runs out, "Close gaps" keeps it inside.
    fn gap_fill(&mut self, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.actions.push(Action::NewLayer);
        self.test_frame();
        let n_layers = self.canvas.layers.len();
        self.tool = Tool::Brush;
        self.brush = self.brushes[1].clone();
        self.brush.size = 8.0;
        self.brush.smoothing = 0.0;
        self.set_color([0.1, 0.1, 0.12]);
        let (c, rad) = ([1200.0f32, 750.0f32], 150.0f32);
        let at = |deg: f32| [c[0] + rad * deg.to_radians().cos(), c[1] + rad * deg.to_radians().sin()];
        self.pointer_down(self.pen(at(5.0), 0.9));
        for i in 1..=120 {
            let p = self.pen(at(5.0 + 350.0 * i as f32 / 120.0), 0.9);
            self.pointer_move(p);
        }
        self.pointer_up(self.pen(at(355.0), 0.9));
        self.test_frame();
        let (merged, gap) = (self.fill_merged, self.fill_gap);
        self.fill_merged = false;
        self.set_color([0.9, 0.5, 0.1]);

        self.fill_gap = 0;
        self.flood_fill(c);
        let leak = self.layer_px(c[0] as i32 + 220, c[1] as i32)[3];
        self.actions.push(Action::Undo);
        self.test_frame();

        self.fill_gap = 24;
        let steps = self.canvas.steps_total;
        let t0 = Instant::now();
        self.flood_fill(c);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let mid = self.layer_px(c[0] as i32, c[1] as i32);
        let near = self.layer_px(c[0] as i32 - 140, c[1] as i32)[3];
        let out = self.layer_px(c[0] as i32 + 220, c[1] as i32)[3];
        let far = self.layer_px(100, 100)[3];
        check(r, leak == 255, &format!("without closing gaps the fill runs out of an open ring (alpha {leak} outside)"));
        check(
            r,
            mid[3] == 255 && mid[0] > 200 && near == 255 && out == 0 && far == 0 && self.canvas.steps_total == steps + 1,
            &format!("close gaps 24 px keeps the fill inside and reaches the line (inside {}, by the line {near}, outside {out}, {ms:.0} ms)", mid[3]),
        );

        self.fill_merged = merged;
        self.fill_gap = gap;
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        check(r, self.canvas.layers.len() == n_layers - 1, "gap fill test layer removed");
    }

    /// File checks, run at the end on a fresh document: a ZIP compressed PSD opens, and a
    /// clipping mask survives a PSD round trip.
    pub(super) fn parity_files(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        // ---- ZIP compressed layers, with and without prediction.
        let (w, h) = (300u32, 200u32);
        let plane = |f: &dyn Fn(u32, u32) -> u8| -> Vec<u8> { (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(x, y)).collect() };
        let alpha = plane(&|x, _| if x < 250 { 255 } else { 0 });
        let red = plane(&|x, _| (x * 255 / w) as u8);
        let green = plane(&|_, y| (y * 255 / h) as u8);
        let blue = plane(&|_, _| 90);
        let psd = zip_psd(w, h, &[(-1, &alpha, true), (0, &red, false), (1, &green, true), (2, &blue, false)]);
        let path = dir.join("zip.psd");
        let _ = std::fs::write(&path, psd);
        let t0 = Instant::now();
        self.open_path(path);
        self.test_frame();
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let px = self.layer_px(150, 100);
        let clear = self.layer_px(280, 100)[3];
        let want = [(150 * 255 / w) as u8, (100 * 255 / h) as u8, 90];
        let ok = (self.canvas.w, self.canvas.h) == (w, h) && self.canvas.layers.iter().any(|l| l.name == "zip") && px[3] == 255 && px[..3].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 1) && clear == 0;
        check(r, ok, &format!("a PSD with ZIP compressed layers opens ({px:?}, want {want:?}, {ms:.0} ms)"));

        // ---- Clipping mask: export, read back.
        self.new_document(400, 300, Some([1.0, 1.0, 1.0]));
        self.test_frame();
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([100.0, 100.0], [300.0, 200.0], [0.9, 0.1, 0.1]);
        self.actions.push(Action::Deselect);
        self.actions.push(Action::NewLayer);
        self.test_frame();
        self.fill_rect([0.0, 0.0], [400.0, 300.0], [0.1, 0.2, 0.9]);
        self.actions.push(Action::Deselect);
        self.actions.push(Action::ToggleClip);
        self.test_frame();
        let shown = (self.comp_px(200, 150), self.comp_px(50, 50));
        let path = dir.join("clip.psd");
        let merged = self.canvas.read_composite_raw(&mut self.gpu);
        let doc = self.collect_doc();
        let res = crate::io::export_psd(&path, &doc, merged);
        let back = crate::io::load_psd(&path);
        let clips: Vec<bool> = back.as_ref().map(|d| d.0.layers.iter().map(|l| l.clip).collect()).unwrap_or_default();
        let want: Vec<bool> = doc.layers.iter().map(|l| l.clip).collect();
        check(
            r,
            res.is_ok() && shown.0[2] > 200 && shown.1[0] > 240 && clips == want && clips.last() == Some(&true) && clips.iter().filter(|c| **c).count() == 1,
            &format!("a clipping mask survives a PSD round trip (clip flags {clips:?}, inside {:?}, outside {:?})", shown.0, shown.1),
        );
        self.adjustment_layers(dir, r, check);
        self.liquify_check(dir, r, check);
        self.abr_import(dir, r, check);
        self.brush_dynamics(dir, r, check);
        self.clone_heal(dir, r, check);
        self.blend_modes(r, check);
        self.krita_file(r, check);
        self.file_checks(dir, r, check);
    }
}

/// A one layer PSD (8 bit RGB) whose channels are ZIP compressed; `true` means with
/// prediction (row differences), as Photoshop writes when asked for ZIP.
fn zip_psd(w: u32, h: u32, chans: &[(i16, &[u8], bool)]) -> Vec<u8> {
    let be16 = |o: &mut Vec<u8>, v: u16| o.extend_from_slice(&v.to_be_bytes());
    let be32 = |o: &mut Vec<u8>, v: u32| o.extend_from_slice(&v.to_be_bytes());
    let blobs: Vec<Vec<u8>> = chans
        .iter()
        .map(|&(_, plane, predict)| {
            let mut plain = plane.to_vec();
            if predict {
                for row in plain.chunks_exact_mut(w as usize) {
                    for i in (1..row.len()).rev() {
                        row[i] = row[i].wrapping_sub(row[i - 1]);
                    }
                }
            }
            let mut c = vec![0, if predict { 3 } else { 2 }];
            c.extend(miniz_oxide::deflate::compress_to_vec_zlib(&plain, 6));
            c
        })
        .collect();
    let mut li = Vec::new();
    be16(&mut li, 1);
    for v in [0, 0, h, w] {
        be32(&mut li, v);
    }
    be16(&mut li, chans.len() as u16);
    for ((id, _, _), b) in chans.iter().zip(&blobs) {
        li.extend_from_slice(&id.to_be_bytes());
        be32(&mut li, b.len() as u32);
    }
    li.extend_from_slice(b"8BIMnorm");
    li.extend_from_slice(&[255, 0, 0, 0]);
    be32(&mut li, 12);
    be32(&mut li, 0);
    be32(&mut li, 0);
    li.extend_from_slice(&[3, b'z', b'i', b'p']);
    for b in &blobs {
        li.extend_from_slice(b);
    }
    if li.len() % 2 != 0 {
        li.push(0);
    }
    let mut f = b"8BPS".to_vec();
    be16(&mut f, 1);
    f.extend_from_slice(&[0; 6]);
    be16(&mut f, 3);
    be32(&mut f, h);
    be32(&mut f, w);
    be16(&mut f, 8);
    be16(&mut f, 3);
    be32(&mut f, 0);
    be32(&mut f, 0);
    be32(&mut f, li.len() as u32 + 8);
    be32(&mut f, li.len() as u32);
    f.extend(li);
    be32(&mut f, 0);
    be16(&mut f, 0);
    f.extend(std::iter::repeat_n(255u8, (w * h * 3) as usize));
    f
}

/// Blend mode formulas on the CPU, for checking the shader.
fn blend_ref(m: u32, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
    let lum = |c: [f32; 3]| 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
    let clip = |c: [f32; 3]| {
        let l = lum(c);
        let n = c[0].min(c[1]).min(c[2]);
        let x = c[0].max(c[1]).max(c[2]);
        let mut o = c;
        if n < 0.0 {
            o = o.map(|v| l + (v - l) * l / (l - n));
        }
        if x > 1.0 {
            o = o.map(|v| l + (v - l) * (1.0 - l) / (x - l));
        }
        o
    };
    let set_lum = |c: [f32; 3], l: f32| {
        let d = l - lum(c);
        clip(c.map(|v| v + d))
    };
    let sat = |c: [f32; 3]| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2]);
    let set_sat = |c: [f32; 3], s: f32| {
        let n = c[0].min(c[1]).min(c[2]);
        let x = c[0].max(c[1]).max(c[2]);
        if x <= n { [0.0; 3] } else { c.map(|v| (v - n) * s / (x - n)) }
    };
    match m {
        14 => return set_lum(set_sat(s, sat(b)), lum(b)),
        15 => return set_lum(set_sat(b, sat(s)), lum(b)),
        16 => return set_lum(s, lum(b)),
        17 => return set_lum(b, lum(s)),
        24 => return if lum(s) < lum(b) { s } else { b },
        25 => return if lum(s) > lum(b) { s } else { b },
        _ => {}
    }
    let ch = |b: f32, s: f32| -> f32 {
        match m {
            1 => b * s,
            2 => b + s - b * s,
            3 => if b <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) },
            4 => b.min(s),
            5 => b.max(s),
            6 => if s >= 1.0 { 1.0 } else { (b / (1.0 - s)).min(1.0) },
            7 => if s <= 0.0 { 0.0 } else { 1.0 - ((1.0 - b) / s).min(1.0) },
            8 => if s <= 0.5 { 2.0 * b * s } else { 1.0 - 2.0 * (1.0 - b) * (1.0 - s) },
            9 => {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                    b + (2.0 * s - 1.0) * (d - b)
                }
            }
            10 => (b - s).abs(),
            11 => b + s - 2.0 * b * s,
            12 => (b + s).min(1.0),
            13 => (b - s).max(0.0),
            18 => (b + s - 1.0).max(0.0),
            19 => (b + 2.0 * s - 1.0).clamp(0.0, 1.0),
            20 => if s <= 0.5 { (1.0 - (1.0 - b) / (2.0 * s)).max(0.0) } else { (b / (2.0 * (1.0 - s))).min(1.0) },
            21 => if s <= 0.5 { b.min(2.0 * s) } else { b.max(2.0 * s - 1.0) },
            22 => if b + s >= 1.0 { 1.0 } else { 0.0 },
            23 => if s <= 0.0 { 1.0 } else { (b / s).min(1.0) },
            27 => (b + s - 0.5).clamp(0.0, 1.0),
            28 => (b - s + 0.5).clamp(0.0, 1.0),
            29 => if s >= 1.0 { 1.0 } else { b.powf((1.0 - s) * 1.04) },
            30 => if s <= 0.0 { 0.0 } else { b.powf(1.0 / s) },
            _ => s,
        }
    };
    [ch(b[0], s[0]), ch(b[1], s[1]), ch(b[2], s[2])]
}

fn got_len_ok(want: &[u8], w: u32, h: u32) -> bool {
    want.len() == (w * h * 4) as usize && w == 40 && h == 30
}
