//! Pixel art: strokes made of whole pixels without soft edges, one pixel lines without
//! corners, and a grid that shows the pixels.

use egui::{Color32, Pos2, Rect, Stroke};

use crate::app::App;
use crate::brush::Brush;
use crate::canvas::Sampling;
use crate::gpu::StampInstance;

/// `StampInstance::hardness` of a dab made of whole pixels: a disc or a square.
pub const DISC: f32 = 4.0;
pub const SQUARE: f32 = 5.0;

#[derive(Clone, Copy, PartialEq)]
struct Dot {
    cell: [i32; 2],
    size: i32,
}

/// The way of a stroke through whole pixels. One pixel wide lines run a pixel behind the
/// pen, because only the pixel after a corner tells that the corner has to go.
#[derive(Clone, Default)]
pub struct Line {
    pub square: bool,
    done: Option<Dot>,
    held: Option<Dot>,
}

/// The cell a brush of `n` pixels covers around a point: its middle for odd sizes, the
/// corner in its middle for even ones.
pub fn cell(x: f32, y: f32, n: i32) -> [i32; 2] {
    if n % 2 == 1 { [x.floor() as i32, y.floor() as i32] } else { [(x + 0.5).floor() as i32, (y + 0.5).floor() as i32] }
}

impl Line {
    pub fn new(square: bool) -> Self {
        Self { square, done: None, held: None }
    }

    /// Goes on to `x`, `y` with a brush of `size`; `put` gets the middle and size of dabs.
    pub fn to(&mut self, x: f32, y: f32, size: f32, put: &mut dyn FnMut([f32; 2], f32)) {
        let n = (size.round() as i32).max(1);
        let to = cell(x, y, n);
        let Some(from) = self.held else {
            self.held = Some(Dot { cell: to, size: n });
            return;
        };
        let (dx, dy) = (to[0] - from.cell[0], to[1] - from.cell[1]);
        let steps = dx.abs().max(dy.abs());
        if steps == 0 {
            if n > from.size {
                self.held = Some(Dot { cell: to, size: n });
            }
            return;
        }
        for i in 1..=steps.min(100_000) {
            let at = |d: i32| (d as f32 * i as f32 / steps as f32).round() as i32;
            self.next(Dot { cell: [from.cell[0] + at(dx), from.cell[1] + at(dy)], size: n }, put);
        }
    }

    fn next(&mut self, q: Dot, put: &mut dyn FnMut([f32; 2], f32)) {
        let Some(h) = self.held else {
            self.held = Some(q);
            return;
        };
        if let Some(a) = self.done.filter(|a| a.size == 1 && h.size == 1 && q.size == 1) {
            let (a, h, q) = (a.cell, h.cell, q.cell);
            let corner = (a[0] == h[0] && h[1] == q[1] && a[1] != h[1] && h[0] != q[0]) || (a[1] == h[1] && h[0] == q[0] && a[0] != h[0] && h[1] != q[1]);
            if corner {
                self.held = Some(Dot { cell: q, size: 1 });
                return;
            }
        }
        Self::out(h, put);
        self.done = Some(h);
        self.held = Some(q);
    }

    /// The stroke is over: what was held back.
    pub fn end(&mut self, put: &mut dyn FnMut([f32; 2], f32)) {
        if let Some(h) = self.held.take() {
            Self::out(h, put);
        }
        self.done = None;
    }

    fn out(d: Dot, put: &mut dyn FnMut([f32; 2], f32)) {
        let half = (d.size % 2) as f32 * 0.5;
        put([d.cell[0] as f32 + half, d.cell[1] as f32 + half], d.size as f32);
    }

    /// The dab for `put`'s values.
    pub fn stamp(&self, pos: [f32; 2], size: f32) -> StampInstance {
        StampInstance { pos, radius: size * 0.5, angle: 0.0, roundness: 1.0, hardness: if self.square { SQUARE } else { DISC }, flow: 1.0, opacity: 1.0, seed: 0.0 }
    }
}

/// The pixel mode's settings; the brush size and sampling from before come back after it.
#[derive(Clone, Copy, Default)]
pub struct Mode {
    pub on: bool,
    pub square: bool,
    /// Lines between the pixels at large zoom, also without the mode.
    pub grid: bool,
    pub(crate) before: Option<([f32; 2], Sampling)>,
}

impl App {
    pub(crate) fn toggle_pixel_mode(&mut self) {
        let on = !self.pixel.on;
        self.pixel.on = on;
        if on {
            self.pixel.before = Some(([self.brush.size, self.eraser.size], self.canvas.sampling));
            (self.brush.size, self.eraser.size) = (1.0, 1.0);
            self.canvas.sampling = Sampling::Nearest;
            self.pixel.grid = true;
            self.say("Pixel art mode: hard pixels, one pixel lines without corners, nearest neighbour when transforming");
        } else {
            if let Some((s, way)) = self.pixel.before.take() {
                (self.brush.size, self.eraser.size) = (s[0], s[1]);
                self.canvas.sampling = way;
            }
            self.pixel.grid = false;
            self.say("Pixel art mode off");
        }
    }

    /// Whole pixels for the stroke about to begin, or nothing for a soft one.
    pub(crate) fn pixel_line(&self) -> Option<Line> {
        self.pixel.on.then(|| Line::new(self.pixel.square))
    }

    /// `b` without what makes soft or patterned dabs, in pixel mode.
    pub(crate) fn pixel_brush(&self, b: &Brush) -> Brush {
        let mut b = b.clone();
        if self.pixel.on && !b.smudge {
            (b.tip, b.texture, b.grain, b.dual.on) = (0, 0, 0.0, false);
            (b.opacity_pressure, b.hue_jitter, b.sat_jitter, b.val_jitter, b.bg_jitter) = (0.0, 0.0, 0.0, 0.0, 0.0);
            b.dy = Default::default();
        }
        b
    }

    /// The brush sizes to remember: those from before the mode.
    pub(crate) fn pixel_sizes(&self) -> [f32; 2] {
        self.pixel.before.filter(|_| self.pixel.on).map_or([self.brush.size, self.eraser.size], |b| b.0)
    }

    /// In pixel mode a mask has no half covered pixels.
    pub(crate) fn pixel_mask(&self, mask: &mut [u8]) {
        if self.pixel.on {
            mask.iter_mut().for_each(|m| *m = if *m >= 128 { 255 } else { 0 });
        }
    }

    pub(crate) fn pixel_grid(&self, p: &egui::Painter, to: &dyn Fn([f32; 2]) -> Pos2, clip: Rect) {
        let ppp = self.ppp();
        if !self.pixel.grid || self.view.zoom < 6.0 * ppp {
            return;
        }
        let doc = self.doc_size();
        // Only the pixels in sight get lines.
        let see = [clip.left_top(), clip.right_top(), clip.right_bottom(), clip.left_bottom()].map(|q| self.view.screen_to_doc([q.x * ppp, q.y * ppp], doc));
        let ends = |a: usize| {
            let lo = see.iter().map(|s| s[a]).fold(f32::MAX, f32::min).floor().max(0.0);
            let hi = see.iter().map(|s| s[a]).fold(f32::MIN, f32::max).ceil().min(doc[a]);
            (lo, hi)
        };
        let ((x0, x1), (y0, y1)) = (ends(0), ends(1));
        let st = Stroke::new(1.0 / ppp, Color32::from_rgba_unmultiplied(128, 128, 128, 90));
        for x in x0 as i32..=x1 as i32 {
            p.line_segment([to([x as f32, y0]), to([x as f32, y1])], st);
        }
        for y in y0 as i32..=y1 as i32 {
            p.line_segment([to([x0, y as f32]), to([x1, y as f32])], st);
        }
    }

    /// The pixels the brush would cover at document point `d`, as a box.
    pub(crate) fn pixel_cursor(&self, d: [f32; 2]) -> Option<[[f32; 2]; 2]> {
        if !self.pixel.on {
            return None;
        }
        let n = (self.current_brush().size.round() as i32).max(1);
        let c = cell(d[0], d[1], n);
        let a = [c[0] - n / 2, c[1] - n / 2];
        Some([[a[0] as f32, a[1] as f32], [(a[0] + n) as f32, (a[1] + n) as f32]])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(pts: &[[f32; 2]], size: f32) -> Vec<[f32; 2]> {
        let (mut l, mut out) = (Line::default(), Vec::new());
        for p in pts {
            l.to(p[0], p[1], size, &mut |q, _| out.push(q));
        }
        l.end(&mut |q, _| out.push(q));
        out
    }

    #[test]
    fn a_line_has_no_corners_and_no_gaps() {
        // A shaky diagonal in tiny steps, as a pen makes it.
        let pts: Vec<[f32; 2]> = (0..400).map(|i| [i as f32 * 0.1 + 0.3, i as f32 * 0.07 + (i as f32 * 0.9).sin() * 0.4]).collect();
        let v = draw(&pts, 1.0);
        assert!(v.len() > 30);
        for w in v.windows(2) {
            let (dx, dy) = ((w[1][0] - w[0][0]).abs(), (w[1][1] - w[0][1]).abs());
            assert!(dx.max(dy) == 1.0, "{w:?}");
        }
        for w in v.windows(3) {
            let straight = |a: [f32; 2], b: [f32; 2]| a[0] == b[0] || a[1] == b[1];
            assert!(!(straight(w[0], w[1]) && straight(w[1], w[2]) && !straight(w[0], w[2])), "{w:?}");
        }
        assert_eq!((v[0], v.last().copied()), ([0.5, 0.5], Some([40.5, (pts[399][1].floor()) + 0.5])));
    }

    #[test]
    fn dabs_sit_on_whole_pixels() {
        assert_eq!(draw(&[[7.9, 3.2]], 1.0), [[7.5, 3.5]]);
        assert_eq!(draw(&[[7.9, 3.2]], 2.0), [[8.0, 3.0]]);
        assert_eq!(draw(&[[7.9, 3.2]], 3.0), [[7.5, 3.5]]);
        assert_eq!(draw(&[[-0.2, 0.0], [2.4, 0.0]], 1.0), [[-0.5, 0.5], [0.5, 0.5], [1.5, 0.5], [2.5, 0.5]]);
        // A corner with a wider brush stays.
        assert_eq!(draw(&[[1.0, 1.0], [2.0, 1.0], [2.0, 2.0]], 2.0).len(), 3);
        assert_eq!(draw(&[[1.0, 1.0], [2.0, 1.0], [2.0, 2.0]], 1.0).len(), 2);
    }
}
