//! Pulled string stabiliser: the length setting and the string drawn on the canvas while
//! a stroke uses it. The string itself lives in `brush::StrokeEngine`.

use egui::{pos2, Color32, Stroke};

use crate::app::App;

/// Longest string the setting offers, in points on screen.
pub const MAX_STRING: f32 = 80.0;

impl App {
    /// The string length in document pixels for the current zoom. It is set in points on
    /// screen, so it feels the same at every zoom.
    pub fn string_doc_len(&self) -> f32 {
        if self.string_len <= 0.0 {
            return 0.0;
        }
        self.string_len * self.ppp() / self.view.zoom.max(1e-3)
    }

    /// Draws the string from the brush to the pen, and the circle the pen can move in
    /// without moving the brush.
    pub fn string_overlay(&self, ctx: &egui::Context) {
        let Some((n, p)) = self.engine.string_ends() else { return };
        let doc = self.doc_size();
        let ppp = self.ppp();
        let to_pt = |d: [f32; 2]| {
            let s = self.view.doc_to_screen(d, doc);
            pos2(s[0] / ppp, s[1] / ppp)
        };
        let (n, p) = (to_pt(n), to_pt(p));
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("string"))).with_clip_rect(self.canvas_rect.get());
        for (w, c) in [(3.0, Color32::from_black_alpha(90)), (1.0, Color32::from_white_alpha(200))] {
            painter.line_segment([n, p], Stroke::new(w, c));
            painter.circle_stroke(n, self.string_len, Stroke::new(w * 0.6, c.gamma_multiply(0.6)));
        }
        painter.circle_filled(n, 2.5, Color32::WHITE);
    }
}
