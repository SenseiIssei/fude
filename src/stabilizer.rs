//! What a stroke needs from the app besides the pen's points: the length of the pulled
//! string and its drawing on the canvas, the clock, and frames while the pen rests but the
//! brush does not (the averaging stabiliser catches up, the airbrush sprays on). The work
//! itself is in `brush::StrokeEngine`.

use std::time::Instant;

use egui::{pos2, Color32, Stroke};

use crate::app::{App, Drag};

/// Pen events come in bundles, one per frame, without times that all drivers agree on. The
/// time since the last bundle is spread over them, so the speed of the hand comes out even.
pub(crate) struct Pace {
    start: Instant,
    /// When the last bundle came, the time of the event at hand and the step to the next.
    last: f64,
    at: f64,
    step: f64,
    twist: f32,
    inside: bool,
    /// The last time the resting brush was looked after.
    rest: Option<Instant>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { start: Instant::now(), last: 0.0, at: 0.0, step: 0.0, twist: 0.0, inside: false, rest: None }
    }
}

/// A bundle after a longer pause than this did not take that long to draw.
const PAUSE: f64 = 0.05;

impl Pace {
    /// A bundle of `n` pen events has arrived.
    pub fn batch(&mut self, n: usize) {
        self.spread(self.start.elapsed().as_secs_f64(), n);
    }

    fn spread(&mut self, now: f64, n: usize) {
        let gap = now - self.last;
        let took = if gap < PAUSE { gap } else { (n.saturating_sub(1) as f64 * 0.004).min(PAUSE) };
        self.step = took / n.max(1) as f64;
        self.at = now - took;
        self.last = now;
        self.inside = true;
    }

    /// On to the next event of the bundle.
    pub fn next(&mut self, twist: f32) {
        self.at += self.step;
        self.twist = twist;
    }

    pub fn done(&mut self) {
        self.inside = false;
    }

    /// The pen's turn and the time of the event being handled.
    pub fn now(&self, pen: bool) -> (f32, f64) {
        match self.inside {
            true => (self.twist, self.at),
            false => (if pen { self.twist } else { 0.0 }, self.start.elapsed().as_secs_f64()),
        }
    }
}

/// Longest string the setting offers, in points on screen.
pub const MAX_STRING: f32 = 80.0;

impl App {
    /// Tells the stroke engine about the colours, the zoom and the stabiliser.
    pub(crate) fn engine_setup(&mut self, average: usize) {
        self.engine.ink = [self.color, self.bg];
        self.engine.screen = self.view.zoom / self.ppp();
        self.engine.average = average;
        self.pace.rest = None;
    }

    /// Called with every frame: while the pen is down and the brush goes on without it,
    /// lets the time pass for it and asks for the next frame. Otherwise nothing.
    pub(crate) fn brush_rest(&mut self) {
        let Drag::Stroke { erase } = self.drag else { return };
        // A line held still that has become a shape is not painted on.
        if self.quick_shaped() || !self.engine.rests(if erase { &self.eraser } else { &self.brush }) {
            self.pace.rest = None;
            return;
        }
        let now = Instant::now();
        // Late frames do not come out as a blot.
        let dt = self.pace.rest.replace(now).map_or(0.0, |t| (now - t).as_secs_f32().min(0.1));
        self.brush_rest_by(dt);
        self.window.request_redraw();
    }

    pub(crate) fn brush_rest_by(&mut self, dt: f32) {
        let Drag::Stroke { erase } = self.drag else { return };
        self.stamps.clear();
        self.engine.rest(dt, if erase { &self.eraser } else { &self.brush }, &mut self.stamps);
        self.canvas.add_stamps(&mut self.gpu, &self.stamps);
        self.canvas.add_second(self.engine.second_dabs());
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundles_of_pen_events_are_spread_over_the_time_they_took() {
        let mut p = Pace::default();
        p.spread(1.0, 1);
        p.spread(1.016, 4);
        let t: Vec<f64> = (0..4).map(|_| { p.next(5.0); p.now(true).1 }).collect();
        assert!(t.iter().enumerate().all(|(k, t)| (t - 1.004 - k as f64 * 0.004).abs() < 1e-9), "{t:?}");
        // After a pause the points are close together, not spread over the pause.
        p.spread(9.0, 3);
        p.next(0.0);
        assert!(p.now(true).1 > 8.98);
        p.done();
        assert!(p.now(false).1 < 5.0);
    }
}
