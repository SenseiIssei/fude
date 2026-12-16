//! Self test checks for the features from docs/PARITY.md.

use std::path::Path;
use std::time::Instant;

use crate::app::{Action, App, Tool};

impl App {
    pub(super) fn parity_features(&mut self, _dir: &Path, r: &mut String, check: &mut impl FnMut(&mut String, bool, &str)) {
        self.gap_fill(r, check);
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
        let steps = self.canvas.undo.len();
        let (merged, gap) = (self.fill_merged, self.fill_gap);
        self.fill_merged = false;
        self.set_color([0.9, 0.5, 0.1]);

        self.fill_gap = 0;
        self.flood_fill(c);
        let leak = self.layer_px(c[0] as i32 + 220, c[1] as i32)[3];
        self.actions.push(Action::Undo);
        self.test_frame();

        self.fill_gap = 24;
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
            mid[3] == 255 && mid[0] > 200 && near == 255 && out == 0 && far == 0 && self.canvas.undo.len() == steps + 1,
            &format!("close gaps 24 px keeps the fill inside and reaches the line (inside {}, by the line {near}, outside {out}, {ms:.0} ms)", mid[3]),
        );

        self.fill_merged = merged;
        self.fill_gap = gap;
        self.actions.push(Action::DeleteLayer);
        self.test_frame();
        check(r, self.canvas.layers.len() == n_layers - 1, "gap fill test layer removed");
    }
}
