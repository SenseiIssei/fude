//! Selection brush: paint roughly over a thing and the selection spreads to pixels of the
//! same colours next to it, up to the nearest edge.

use crate::app::{App, Drag};
use crate::canvas::IRect;
use crate::raster::{self, SelMode};
use crate::theme::Tip;

/// Settings of the magnetic lasso and the selection brush.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Opts {
    /// How far from the pen the magnetic lasso looks for an edge.
    pub mag_width: f32,
    pub size: f32,
    /// How far a colour may be from one under the brush.
    pub tolerance: u8,
    /// 0..1, how small a step in brightness already stops it.
    pub edge: f32,
    pub smooth: bool,
    pub mode: SelMode,
}

impl Default for Opts {
    fn default() -> Self {
        Self { mag_width: 10.0, size: 40.0, tolerance: 24, edge: 0.6, smooth: true, mode: SelMode::Add }
    }
}

/// More colours than this say little new and slow the spreading down.
const COLOURS: usize = 32;

/// A stroke with the selection brush.
pub struct Paint {
    px: Vec<u8>,
    w: i32,
    h: i32,
    pub new: Vec<u8>,
    /// Where `new` holds something.
    pub bounds: IRect,
    colours: Vec<[u8; 4]>,
    last: [f32; 2],
    pub mode: SelMode,
    /// The outline of `new`, for the overlay, and whether it has to be made again.
    pub live: Vec<Vec<[f32; 2]>>,
    stale: bool,
}

fn apart(a: &[u8], b: &[u8]) -> u8 {
    (0..4).map(|k| a[k].abs_diff(b[k])).max().unwrap_or(0)
}

impl Paint {
    pub fn new(px: Vec<u8>, w: u32, h: u32, mode: SelMode, at: [f32; 2]) -> Self {
        Self { px, w: w as i32, h: h as i32, new: vec![0; (w * h) as usize], bounds: IRect::EMPTY, colours: Vec::new(), last: at, mode, live: Vec::new(), stale: false }
    }

    /// Goes on to `to` in dabs a quarter of the brush apart.
    pub fn to(&mut self, to: [f32; 2], o: &Opts) {
        let from = self.last;
        let len = (to[0] - from[0]).hypot(to[1] - from[1]);
        let n = (len / (o.size * 0.25).max(1.0)).ceil().clamp(1.0, 500.0) as i32;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            self.dab([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t], o);
        }
        self.last = to;
    }

    fn dab(&mut self, c: [f32; 2], o: &Opts) {
        let r = (o.size * 0.5).max(1.0);
        let reach = r * 2.5 + 4.0;
        let win = |r: f32| IRect::new((c[0] - r).floor() as i32, (c[1] - r).floor() as i32, (c[0] + r).ceil() as i32 + 1, (c[1] + r).ceil() as i32 + 1).intersect(&IRect::full(self.w as u32, self.h as u32));
        let near = |x: i32, y: i32| (x as f32 + 0.5 - c[0]).hypot(y as f32 + 0.5 - c[1]);
        // The colours in the middle of the brush say what is meant.
        let core = win(r * 0.5);
        let step = ((core.w() * core.h()) as f32 / 400.0).sqrt().ceil().max(1.0) as usize;
        for y in (core.y0..core.y1).step_by(step) {
            for x in (core.x0..core.x1).step_by(step) {
                let p = &self.px[(y * self.w + x) as usize * 4..][..4];
                if self.colours.len() < COLOURS && near(x, y) <= r * 0.5 + 0.5 && self.colours.iter().all(|q| apart(p, q) > o.tolerance / 3) {
                    self.colours.push([p[0], p[1], p[2], p[3]]);
                }
            }
        }
        let area = win(reach);
        if area.is_empty() {
            return;
        }
        let aw = area.w() as usize;
        let mut seen = vec![false; aw * area.h() as usize];
        let mut open: Vec<(i32, i32)> = Vec::new();
        for y in core.y0..core.y1 {
            for x in core.x0..core.x1 {
                if near(x, y) <= r * 0.5 + 0.5 {
                    seen[(y - area.y0) as usize * aw + (x - area.x0) as usize] = true;
                    open.push((x, y));
                }
            }
        }
        let limit = (4.0 + 76.0 * (1.0 - o.edge.clamp(0.0, 1.0))) as u8;
        while let Some((x, y)) = open.pop() {
            let i = (y * self.w + x) as usize;
            self.new[i] = 255;
            self.bounds = self.bounds.union(&IRect::new(x, y, x + 1, y + 1));
            for (nx, ny) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if nx < area.x0 || ny < area.y0 || nx >= area.x1 || ny >= area.y1 {
                    continue;
                }
                let s = &mut seen[(ny - area.y0) as usize * aw + (nx - area.x0) as usize];
                if *s || near(nx, ny) > reach {
                    continue;
                }
                let q = &self.px[(ny * self.w + nx) as usize * 4..][..4];
                if apart(&self.px[i * 4..][..4], q) <= limit && self.colours.iter().any(|k| apart(k, q) <= o.tolerance) {
                    *s = true;
                    open.push((nx, ny));
                }
            }
        }
        self.stale = true;
    }

    /// The part of `new` that holds something, and its place.
    fn part(&self) -> (IRect, Vec<u8>) {
        let b = self.bounds;
        let r = IRect::new(b.x0 - 4, b.y0 - 4, b.x1 + 4, b.y1 + 4).intersect(&IRect::full(self.w as u32, self.h as u32));
        let mut out = Vec::with_capacity((r.w() * r.h()) as usize);
        for y in r.y0..r.y1 {
            out.extend_from_slice(&self.new[(y * self.w + r.x0) as usize..(y * self.w + r.x1) as usize]);
        }
        (r, out)
    }

    fn outline(&mut self) {
        if !std::mem::take(&mut self.stale) || self.bounds.is_empty() {
            return;
        }
        let (r, m) = self.part();
        self.live = raster::mask_outline(&m, r.w(), r.h()).unwrap_or_default();
        self.live.iter_mut().flatten().for_each(|p| *p = [p[0] + r.x0 as f32, p[1] + r.y0 as f32]);
    }

    /// The finished mask; `smooth` evens out ragged edges and closes pinholes.
    pub fn done(mut self, smooth: bool) -> Vec<u8> {
        if smooth && !self.bounds.is_empty() {
            let (r, m) = self.part();
            let s = crate::selmath::smooth(&m, r.w(), r.h(), 1.5);
            for (row, y) in s.chunks_exact(r.w() as usize).zip(r.y0..) {
                self.new[(y * self.w + r.x0) as usize..(y * self.w + r.x1) as usize].copy_from_slice(row);
            }
        }
        self.new
    }
}

impl App {
    pub(crate) fn sel_brush_press(&mut self, d: [f32; 2]) {
        let mode = match (self.mods.shift_key(), self.mods.alt_key()) {
            (true, true) => SelMode::Intersect,
            (true, _) => SelMode::Add,
            (_, true) => SelMode::Subtract,
            _ => self.sel_opts.mode,
        };
        let px = self.wand_pixels();
        let mut p = Paint::new(px, self.canvas.w, self.canvas.h, mode, d);
        p.to(d, &self.sel_opts);
        self.drag = Drag::SelBrush(Box::new(p));
    }

    pub(crate) fn sel_brush_done(&mut self, p: Paint) {
        let mode = p.mode;
        let m = p.done(self.sel_opts.smooth);
        self.mask_to_selection(m, mode, "Selection brush");
    }

    /// What the selection tools show besides the selection: outlines in document pixels.
    pub(crate) fn sel_tools_follow(&mut self) {
        self.mag_follow();
        if let Drag::SelBrush(p) = &mut self.drag {
            p.outline();
        }
    }

    /// Options of the magnetic lasso and the selection brush.
    pub(crate) fn mag_options(&mut self, ui: &mut egui::Ui) {
        ui.label("Width");
        ui.add(egui::Slider::new(&mut self.sel_opts.mag_width, 1.0..=40.0).max_decimals(0).suffix(" px")).tip("How far from the pen it looks for an edge");
        ui.checkbox(&mut self.wand_merged, "Sample all layers");
    }

    pub(crate) fn sel_brush_options(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.sel_opts;
        for (m, l) in [(SelMode::Replace, "New"), (SelMode::Add, "Add"), (SelMode::Subtract, "Subtract")] {
            ui.selectable_value(&mut o.mode, m, l);
        }
        ui.separator();
        ui.label("Size");
        ui.add(egui::Slider::new(&mut o.size, 2.0..=1000.0).logarithmic(true).max_decimals(0).suffix(" px"));
        ui.label("Tolerance");
        ui.add(egui::Slider::new(&mut o.tolerance, 0..=128)).tip("How far a colour may be from the ones under the brush");
        ui.label("Edge");
        crate::ui::pct_slider(ui, &mut o.edge, "");
        ui.checkbox(&mut o.smooth, "Smooth");
        ui.checkbox(&mut self.wand_merged, "Sample all layers");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_spreads_to_the_edge_and_no_further() {
        // A grey field with a light square of 40 pixels that shades slowly.
        let (w, h) = (100, 100);
        let px: Vec<u8> = (0..w * h).flat_map(|i| {
            let (x, y) = (i % w, i / w);
            let v = if (30..70).contains(&x) && (30..70).contains(&y) { 180 + (x - 30) as u8 / 2 } else { 90 };
            [v, v, v, 255]
        }).collect();
        let o = Opts { size: 20.0, ..Default::default() };
        let mut p = Paint::new(px, w, h, SelMode::Add, [42.0, 42.0]);
        for d in [[42.0, 42.0], [58.0, 42.0], [58.0, 58.0], [42.0, 58.0]] {
            p.to(d, &o);
        }
        let inside = |m: &[u8]| (0..w * h).filter(|i| (30..70).contains(&(i % w)) && (30..70).contains(&(i / w)) && m[*i as usize] > 127).count();
        let all = |m: &[u8]| m.iter().filter(|&&v| v > 127).count();
        assert_eq!((inside(&p.new), all(&p.new)), (1600, 1600));
        p.outline();
        assert_eq!(p.live.len(), 1);
        let m = p.done(true);
        assert!(inside(&m) > 1590 && all(&m) < 1604, "{} {}", inside(&m), all(&m));
    }

    #[test]
    fn beside_the_picture_nothing_happens() {
        let mut p = Paint::new(vec![0; 4 * 64], 8, 8, SelMode::Add, [-300.0, 4.0]);
        p.to([-290.0, 900.0], &Opts::default());
        assert!(p.bounds.is_empty());
        assert!(p.done(true).iter().all(|&v| v == 0));
    }
}
