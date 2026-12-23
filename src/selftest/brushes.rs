//! Self test checks for the retouching tools, brush tips and selection by colour.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Tool};
use crate::brush::Brush;
use crate::tone::{Kind, Range, Tone};

/// A hard, full strength brush without pressure, so results can be worked out.
fn plain(size: f32) -> Brush {
    Brush { size, hardness: 1.0, flow: 1.0, opacity: 1.0, size_pressure: 0.0, spacing: 0.1, smoothing: 0.0, ..Brush::base("Test") }
}

impl App {
    pub(super) fn brush_tools(&mut self, dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.tone_tool(dir, r, check);
    }

    /// A fresh document with one transparent layer on white.
    fn fresh(&mut self, w: u32, h: u32) {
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
}
