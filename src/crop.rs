//! The crop tool: a box over the picture with a fixed or free ratio that can be turned,
//! levelled along a line or pulled into perspective, with guides to compose by.

use egui::{Color32, Pos2, Shape, Stroke, Ui};

use crate::app::{App, Drag, Grab, Tool};
use crate::canvas::{Canvas, IRect};
use crate::gpu::Gpu;
use crate::theme::{th, Tip};

type P = [f32; 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Guide {
    None,
    Thirds,
    Golden,
    Grid,
    Diagonals,
    Spiral,
}

const GUIDES: [(Guide, &str); 6] = [
    (Guide::None, "No guide"),
    (Guide::Thirds, "Thirds"),
    (Guide::Golden, "Golden ratio"),
    (Guide::Grid, "Grid"),
    (Guide::Diagonals, "Diagonals"),
    (Guide::Spiral, "Golden spiral"),
];

/// What stays the same from one crop to the next.
#[derive(Clone, Copy, Debug)]
pub struct Opts {
    /// Width by height, None for any.
    pub ratio: Option<P>,
    pub guide: Guide,
    /// A turned box shrinks so no empty corners come in.
    pub inside: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Opts { ratio: None, guide: Guide::Thirds, inside: true }
    }
}

const RATIOS: [(&str, Option<P>); 8] = [
    ("Free", None),
    ("1 : 1", Some([1.0, 1.0])),
    ("4 : 3", Some([4.0, 3.0])),
    ("3 : 2", Some([3.0, 2.0])),
    ("16 : 9", Some([16.0, 9.0])),
    ("5 : 4", Some([5.0, 4.0])),
    ("A paper", Some([1.414_213_5, 1.0])),
    ("2 : 1", Some([2.0, 1.0])),
];

/// The box while it is worked on.
#[derive(Clone, Debug)]
pub struct Crop {
    /// Size of the picture the box was made for.
    of: [u32; 2],
    pub center: P,
    pub size: P,
    /// Radians.
    pub rot: f32,
    /// Corners pulled apart: top left, top right, bottom right, bottom left.
    pub quad: Option<[P; 4]>,
    /// The next drag draws the line that is to be level or upright.
    pub level: bool,
    line: Option<[P; 2]>,
    /// Nothing was changed: a drag draws a new box.
    fresh: bool,
}

/// A drag of the box: the handle, where it began and the box then.
#[derive(Clone, Debug)]
pub struct Pull {
    grab: Grab,
    start: P,
    was: Crop,
    draw: bool,
}

fn turn(v: P, a: f32) -> P {
    let (s, c) = a.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}

fn dist(a: P, b: P) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Crop {
    pub fn new(r: IRect, full: bool) -> Self {
        Crop {
            of: [0; 2],
            center: [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5],
            size: [r.w() as f32, r.h() as f32],
            rot: 0.0,
            quad: None,
            level: false,
            line: None,
            fresh: full,
        }
    }

    pub fn place(&self, u: P) -> P {
        let v = turn([(u[0] - 0.5) * self.size[0], (u[1] - 0.5) * self.size[1]], self.rot);
        [self.center[0] + v[0], self.center[1] + v[1]]
    }

    pub fn corners(&self) -> [P; 4] {
        self.quad.unwrap_or_else(|| [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]].map(|u| self.place(u)))
    }

    /// The size the picture gets.
    pub fn out_size(&self, max: u32) -> [u32; 2] {
        let s = match self.quad {
            // Opposite edges hardly ever agree: the longer one keeps all of its pixels.
            Some(q) => [dist(q[0], q[1]).max(dist(q[3], q[2])), dist(q[0], q[3]).max(dist(q[1], q[2]))],
            None => self.size,
        };
        s.map(|v| (v.round() as u32).clamp(1, max))
    }

    /// Keeps the longer side and gives the box a ratio, turned to how the box lies.
    pub fn fit_ratio(&mut self, r: P) {
        let r = if (self.size[0] < self.size[1]) == (r[0] < r[1]) { r } else { [r[1], r[0]] };
        let k = (self.size[0] / r[0]).min(self.size[1] / r[1]);
        self.size = [r[0] * k, r[1] * k];
        self.fresh = false;
    }

    /// Shrinks the box around its middle until its corners are inside of `w` x `h`.
    pub fn keep_inside(&mut self, w: f32, h: f32) {
        if self.quad.is_some() {
            return;
        }
        self.center = [self.center[0].clamp(0.0, w), self.center[1].clamp(0.0, h)];
        let mut k = 1.0f32;
        for c in self.corners() {
            for (d, m, end) in [(c[0] - self.center[0], self.center[0], w), (c[1] - self.center[1], self.center[1], h)] {
                if m + d > end + 1e-3 {
                    k = k.min((end - m) / d);
                } else if m + d < -1e-3 {
                    k = k.min(-m / d);
                }
            }
        }
        if k < 1.0 {
            self.size = self.size.map(|s| (s * k).floor().max(1.0));
        }
    }

    /// Turns the box so that the line from `a` to `b` comes out level or upright,
    /// whichever is nearer.
    pub fn level_by(&mut self, a: P, b: P) {
        if dist(a, b) < 2.0 {
            return;
        }
        let q = std::f32::consts::FRAC_PI_2;
        let r = (b[1] - a[1]).atan2(b[0] - a[0]);
        self.rot = r - (r / q).round() * q;
        self.fresh = false;
    }

    fn hit(&self, d: P, reach: f32) -> Grab {
        if let Some(q) = &self.quad {
            return q.iter().position(|p| dist(*p, d) <= reach).map_or(Grab::Move, Grab::Point);
        }
        for k in 0..8 {
            let g = if k < 4 { Grab::Corner(k) } else { Grab::Edge(k - 4) };
            let s = g.signs();
            if dist(self.place([s[0] * 0.5 + 0.5, s[1] * 0.5 + 0.5]), d) <= reach {
                return g;
            }
        }
        let l = turn([d[0] - self.center[0], d[1] - self.center[1]], -self.rot);
        if l[0].abs() <= self.size[0] * 0.5 && l[1].abs() <= self.size[1] * 0.5 { Grab::Move } else { Grab::Rotate }
    }

    /// The box after a drag to `d`.
    fn pulled(p: &Pull, d: P, ratio: Option<P>, square: bool) -> Crop {
        let mut c = p.was.clone();
        let by = [d[0] - p.start[0], d[1] - p.start[1]];
        c.fresh = false;
        let ratio = ratio.or(square.then_some([1.0, 1.0]));
        if p.draw {
            let mut s = by;
            if let Some(r) = ratio {
                let r = if (s[0].abs() < s[1].abs()) == (r[0] < r[1]) { r } else { [r[1], r[0]] };
                let k = (s[0].abs() / r[0]).max(s[1].abs() / r[1]);
                s = [(r[0] * k).copysign(s[0]), (r[1] * k).copysign(s[1])];
            }
            c.center = [p.start[0] + s[0] * 0.5, p.start[1] + s[1] * 0.5];
            (c.size, c.rot) = (s.map(|v| v.abs().max(1.0)), 0.0);
            return c;
        }
        match p.grab {
            Grab::Point(k) => {
                if let Some(q) = &mut c.quad {
                    q[k] = [q[k][0] + by[0], q[k][1] + by[1]];
                }
            }
            Grab::Rotate => {
                let a = |v: P| (v[1] - c.center[1]).atan2(v[0] - c.center[0]);
                let mut r = p.was.rot + a(d) - a(p.start);
                if square {
                    let q = 15f32.to_radians();
                    r = (r / q).round() * q;
                }
                c.rot = (r + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            }
            Grab::Corner(_) | Grab::Edge(_) => {
                let [gx, gy] = p.grab.signs();
                // The other side stays put.
                let stay = c.place([0.5 - gx * 0.5, 0.5 - gy * 0.5]);
                let l = turn([d[0] - stay[0], d[1] - stay[1]], -c.rot);
                let mut s = c.size;
                if gx != 0.0 {
                    s[0] = (l[0] * gx).max(1.0);
                }
                if gy != 0.0 {
                    s[1] = (l[1] * gy).max(1.0);
                }
                if let Some(r) = ratio {
                    let r = if (c.size[0] < c.size[1]) == (r[0] < r[1]) { r } else { [r[1], r[0]] };
                    let k = if gy == 0.0 { s[0] / r[0] } else if gx == 0.0 { s[1] / r[1] } else { (s[0] / r[0]).max(s[1] / r[1]) };
                    s = [r[0] * k, r[1] * k];
                }
                let v = turn([gx * s[0] * 0.5, gy * s[1] * 0.5], c.rot);
                (c.center, c.size) = ([stay[0] + v[0], stay[1] + v[1]], s);
            }
            _ => {
                c.center = [c.center[0] + by[0], c.center[1] + by[1]];
                if let Some(q) = &mut c.quad {
                    q.iter_mut().for_each(|q| *q = [q[0] + by[0], q[1] + by[1]]);
                }
            }
        }
        c
    }
}

/// Lines of a guide in a unit square.
fn guide_lines(g: Guide, size: P) -> Vec<Vec<P>> {
    let cross = |at: &[f32]| at.iter().flat_map(|&t| [vec![[t, 0.0], [t, 1.0]], vec![[0.0, t], [1.0, t]]]).collect::<Vec<_>>();
    match g {
        Guide::None => Vec::new(),
        Guide::Thirds => cross(&[1.0 / 3.0, 2.0 / 3.0]),
        Guide::Golden => cross(&[0.381_966, 0.618_034]),
        Guide::Grid => cross(&[0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875]),
        Guide::Diagonals => {
            // From every corner at 45 degrees.
            let s = size[0].min(size[1]);
            let (x, y) = (s / size[0], s / size[1]);
            vec![vec![[0.0, 0.0], [x, y]], vec![[1.0, 0.0], [1.0 - x, y]], vec![[0.0, 1.0], [x, 1.0 - y]], vec![[1.0, 1.0], [1.0 - x, 1.0 - y]]]
        }
        Guide::Spiral => {
            // Quarter circles in squares cut off one after the other, on a golden box that is
            // stretched to fit.
            let phi = 1.618_034f32;
            let (mut x, mut y, mut w, mut h) = (0.0f32, 0.0f32, phi, 1.0f32);
            let mut v = Vec::new();
            for k in 0..9 {
                let s = w.min(h);
                let (c, a0) = match k % 4 {
                    0 => ([x + s, y + s], 180.0f32),
                    1 => ([x + w - s, y + s], 270.0),
                    2 => ([x + w - s, y + h - s], 0.0),
                    _ => ([x + s, y + h - s], 90.0),
                };
                for i in 0..=12 {
                    let t = (a0 + i as f32 * 7.5).to_radians();
                    v.push([(c[0] + s * t.cos()) / phi, c[1] + s * t.sin()]);
                }
                match k % 4 {
                    0 => (x, w) = (x + s, w - s),
                    1 => (y, h) = (y + s, h - s),
                    2 => w -= s,
                    _ => h -= s,
                }
            }
            vec![v]
        }
    }
}

impl App {
    /// Puts the box on the picture when the tool is in the hand, takes it off when not.
    pub(crate) fn crop_follow(&mut self) {
        let of = [self.canvas.w, self.canvas.h];
        // Undo or another command changed the picture's size: the box starts over.
        if matches!(self.drag, Drag::None) && self.crop.as_ref().is_some_and(|c| c.of != of) {
            self.crop = None;
        }
        if self.tool != Tool::Crop || self.home {
            self.crop = None;
        } else if self.crop.is_none() {
            let full = self.canvas.full();
            let r = self.canvas.sel.as_ref().map(|s| s.bounds.intersect(&full)).filter(|r| !r.is_empty());
            let mut c = Crop::new(r.unwrap_or(full), r.is_none());
            if let Some(q) = self.crop_opts.ratio {
                c.fit_ratio(q);
                c.fresh = r.is_none();
            }
            c.of = of;
            self.crop = Some(c);
        }
    }

    pub(crate) fn crop_press(&mut self, d: P) {
        self.crop_follow();
        let reach = 11.0 * self.ppp() / self.view.zoom;
        let Some(c) = &mut self.crop else { return };
        if c.level {
            c.line = Some([d, d]);
        }
        let grab = c.hit(d, reach);
        let draw = c.fresh && grab == Grab::Move && c.quad.is_none();
        self.drag = Drag::Crop(Box::new(Pull { grab, start: d, was: c.clone(), draw }));
    }

    pub(crate) fn crop_drag(&mut self, p: &Pull, d: P) {
        let shift = self.mods.shift_key();
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let o = self.crop_opts;
        let Some(c) = &mut self.crop else { return };
        if let Some(l) = &mut c.line {
            l[1] = d;
            return;
        }
        *c = Crop::pulled(p, d, o.ratio, shift);
        if o.inside && p.grab == Grab::Rotate {
            c.keep_inside(w, h);
        }
        let label = match p.grab {
            Grab::Rotate if !p.draw => format!("{:.1}°", c.rot.to_degrees()),
            Grab::Move if !p.draw => return,
            _ => {
                let s = c.out_size(self.gpu.max_tex);
                format!("{} x {} px", s[0], s[1])
            }
        };
        self.show_osd(label);
    }

    pub(crate) fn crop_release(&mut self) {
        let (w, h) = (self.canvas.w as f32, self.canvas.h as f32);
        let inside = self.crop_opts.inside;
        let Some(c) = &mut self.crop else { return };
        if let Some([a, b]) = c.line.take() {
            c.level_by(a, b);
            c.level = false;
            if inside {
                c.keep_inside(w, h);
            }
        }
    }

    /// Enter crops, Escape puts the box back. True when the key was for the tool.
    pub(crate) fn crop_key(&mut self, enter: bool) -> bool {
        if self.tool != Tool::Crop || self.crop.is_none() || !matches!(self.drag, Drag::None) {
            return false;
        }
        if enter {
            self.crop_apply();
        } else if self.crop.as_ref().is_some_and(|c| c.fresh) {
            return false;
        } else {
            self.crop = None;
        }
        true
    }

    pub(crate) fn crop_apply(&mut self) {
        let Some(mut c) = self.crop.take() else { return };
        let [w, h] = c.out_size(self.gpu.max_tex.min(16384));
        if c.quad.is_none() {
            // Whole pixels, so a turned picture is not scaled by a hair as well.
            c.size = [w as f32, h as f32];
        }
        if c.quad.is_none() && c.rot.abs() < 1e-4 {
            // On whole pixels nothing is worked out anew.
            let at = c.corners()[0].map(|v| v.round() as i32);
            if at == [0, 0] && [w, h] == [self.canvas.w, self.canvas.h] {
                return self.say("Drag the box to what should stay first");
            }
            self.canvas.resize(&mut self.gpu, w, h, Some([-at[0], -at[1]]), "Crop");
        } else if !self.canvas.crop_quad(&mut self.gpu, c.corners(), w, h, if c.quad.is_some() { "Perspective crop" } else { "Crop" }) {
            self.crop = Some(c);
            return self.say("These corners do not make a picture");
        }
        self.fit_view();
        self.say(format!("Cropped to {w} x {h} px"));
    }

    /// Cuts off what is empty around the picture, or has the colour of its corner.
    pub(crate) fn crop_to_content(&mut self) {
        let r = self.canvas.content_bounds(&mut self.gpu);
        if r.is_empty() {
            return self.say("There is nothing on the picture");
        }
        if r == self.canvas.full() {
            return self.say("There is nothing to cut off");
        }
        self.canvas.resize(&mut self.gpu, r.w(), r.h(), Some([-r.x0, -r.y0]), "Crop to content");
        self.fit_view();
        self.say(format!("Cropped to {} x {} px", r.w(), r.h()));
    }

    pub(crate) fn crop_overlay(&self, painter: &egui::Painter, to: &impl Fn(P) -> Pos2) {
        let Some(c) = &self.crop else { return };
        let q = c.corners();
        let s = q.map(to);
        let shade = Color32::from_black_alpha(130);
        // Everything outside is dimmed: a wide frame made of four pieces.
        let mid = pos_mid(&s);
        let far = s.map(|p| mid + (p - mid) * (1.0 + 40000.0 / (p - mid).length().max(1.0)));
        for k in 0..4 {
            let n = (k + 1) % 4;
            painter.add(Shape::convex_polygon(vec![s[k], s[n], far[n], far[k]], shade, Stroke::NONE));
        }
        let (dark, light) = (Stroke::new(3.0, Color32::from_black_alpha(110)), Stroke::new(1.0, Color32::WHITE));
        let hm = crate::canvas::homography(q);
        let at = |u: P| to(crate::canvas::apply3(&hm, u));
        let turning = matches!(&self.drag, Drag::Crop(p) if p.grab == Grab::Rotate && !p.draw);
        let guide = if turning { Guide::Grid } else { self.crop_opts.guide };
        for l in guide_lines(guide, c.size) {
            let l: Vec<Pos2> = l.into_iter().map(at).collect();
            painter.add(Shape::line(l.clone(), Stroke::new(2.0, Color32::from_black_alpha(60))));
            painter.add(Shape::line(l, Stroke::new(1.0, Color32::from_white_alpha(130))));
        }
        for st in [dark, light] {
            painter.add(Shape::closed_line(s.to_vec(), st));
        }
        let spots: Vec<P> = if c.quad.is_some() { vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]] } else { vec![[0.0, 0.0], [0.5, 0.0], [1.0, 0.0], [1.0, 0.5], [1.0, 1.0], [0.5, 1.0], [0.0, 1.0], [0.0, 0.5]] };
        for u in spots {
            painter.circle_filled(at(u), 5.0, Color32::WHITE);
            painter.circle_stroke(at(u), 5.0, Stroke::new(1.0, Color32::from_black_alpha(160)));
        }
        if let Some(l) = c.line {
            for st in [dark, Stroke::new(1.5, th().accent)] {
                painter.line_segment(l.map(to), st);
            }
        }
    }

    pub(crate) fn crop_options(&mut self, ui: &mut Ui) {
        self.crop_follow();
        let mut o = self.crop_opts;
        let doc = [self.canvas.w as f32, self.canvas.h as f32];
        let Some(c) = &mut self.crop else { return };
        let name = RATIOS.iter().find(|r| r.1 == o.ratio).map_or("Own", |r| r.0);
        let was = o.ratio;
        egui::ComboBox::from_id_salt("crop-ratio").selected_text(name).width(84.0).show_ui(ui, |ui| {
            for (name, r) in RATIOS {
                ui.selectable_value(&mut o.ratio, r, name);
            }
            ui.selectable_value(&mut o.ratio, Some(doc), "As the picture");
            if ui.selectable_label(name == "Own", "Own").clicked() {
                o.ratio = Some(c.size.map(|v| v.round()));
            }
        }).response.tip("Width by height");
        if let Some(r) = o.ratio.as_mut().filter(|_| name == "Own") {
            for v in r {
                ui.add(egui::DragValue::new(v).speed(0.1).range(0.1..=20000.0).max_decimals(2));
            }
        }
        if let Some(r) = o.ratio.filter(|_| o.ratio != was) {
            c.fit_ratio(r);
        }
        if ui.button("Turn").tip("Swap width and height").clicked() {
            c.size = [c.size[1], c.size[0]];
            c.fresh = false;
            c.keep_inside(doc[0], doc[1]);
        }
        ui.separator();
        ui.add_enabled_ui(c.quad.is_none(), |ui| {
            let mut s = c.size;
            for (k, name) in ["W", "H"].into_iter().enumerate() {
                ui.label(name);
                if ui.add(egui::DragValue::new(&mut s[k]).speed(1.0).range(1.0..=16384.0).max_decimals(0)).changed() {
                    if let Some(r) = o.ratio {
                        s[1 - k] = s[k] * c.size[1 - k] / c.size[k];
                        let _ = r;
                    }
                    c.size = s;
                    c.fresh = false;
                }
            }
            ui.label("Angle");
            let mut deg = c.rot.to_degrees();
            if ui.add(egui::DragValue::new(&mut deg).speed(0.1).range(-180.0..=180.0).suffix("°").max_decimals(2)).changed() {
                c.rot = deg.to_radians();
                c.fresh = false;
                if o.inside {
                    c.keep_inside(doc[0], doc[1]);
                }
            }
            ui.toggle_value(&mut c.level, "Straighten").tip("Draw a line along what should be level or upright");
            ui.checkbox(&mut o.inside, "No empty corners").tip("A turned box shrinks until it lies inside the picture");
        });
        let mut on = c.quad.is_some();
        if ui.toggle_value(&mut on, "Perspective").tip("Put the corners on something that should be a rectangle").changed() {
            c.quad = on.then(|| c.corners());
            c.level = false;
            c.fresh = false;
        }
        egui::ComboBox::from_id_salt("crop-guide").selected_text(GUIDES[o.guide as usize].1).width(100.0).show_ui(ui, |ui| {
            for (g, name) in GUIDES {
                ui.selectable_value(&mut o.guide, g, name);
            }
        });
        self.crop_opts = o;
        ui.add_space(8.0);
        if ui.add(egui::Button::new(egui::RichText::new("Crop").color(Color32::WHITE)).fill(th().accent)).tip("Enter").clicked() {
            self.crop_apply();
        }
        if ui.button("Reset").tip("Esc").clicked() {
            self.crop = None;
        }
    }
}

fn pos_mid(p: &[Pos2; 4]) -> Pos2 {
    let s = p.iter().fold(egui::Vec2::ZERO, |s, p| s + p.to_vec2());
    (s / 4.0).to_pos2()
}

/// The smallest box with everything in it that is not clear, or not the first pixel's
/// colour when nothing is clear.
fn content(px: &[u8], n: usize, clear: &dyn Fn(&[u8]) -> bool, w: usize) -> IRect {
    let first = px[..n].to_vec();
    let any_clear = px.chunks_exact(n).any(clear);
    let empty = |p: &[u8]| if any_clear { clear(p) } else { p == &first[..] };
    let mut r = IRect::EMPTY;
    for (y, row) in px.chunks_exact(w * n).enumerate() {
        let Some(a) = row.chunks_exact(n).position(|p| !empty(p)) else { continue };
        let b = row.chunks_exact(n).rposition(|p| !empty(p)).unwrap_or(a);
        r = r.union(&IRect::new(a as i32, y as i32, b as i32 + 1, y as i32 + 1));
    }
    r
}

impl Canvas {
    pub fn content_bounds(&mut self, gpu: &mut Gpu) -> IRect {
        let (d, w) = (self.depth, self.w as usize);
        content(&self.read_composite_raw(gpu), d.bytes(), &|p| d.get(p)[3] <= 0.0, w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Crop {
        Crop::new(IRect::new(0, 0, 200, 100), true)
    }

    #[test]
    fn handles_and_ratios() {
        let c = full();
        assert_eq!(c.hit([200.0, 100.0], 5.0), Grab::Corner(2));
        assert_eq!(c.hit([100.0, 1.0], 5.0), Grab::Edge(0));
        assert!(c.hit([100.0, 50.0], 5.0) == Grab::Move && c.hit([230.0, 50.0], 5.0) == Grab::Rotate);
        let pull = |grab, start, draw| Pull { grab, start, was: full(), draw };
        // The right edge goes in, the left one stays.
        let r = Crop::pulled(&pull(Grab::Edge(1), [200.0, 50.0], false), [150.0, 50.0], None, false);
        assert_eq!((r.size, r.center), ([150.0, 100.0], [75.0, 50.0]));
        let r = Crop::pulled(&pull(Grab::Corner(2), [200.0, 100.0], false), [100.0, 80.0], Some([1.0, 1.0]), false);
        assert!(r.size == [100.0, 100.0] && r.corners()[0] == [0.0, 0.0]);
        // Drawn from right to left.
        let r = Crop::pulled(&pull(Grab::Move, [120.0, 60.0], true), [60.0, 40.0], Some([3.0, 2.0]), false);
        assert!((r.size[0] / r.size[1] - 1.5).abs() < 1e-4 && dist(r.corners()[2], [120.0, 60.0]) < 1e-3);
        let mut c = full();
        c.fit_ratio([4.0, 5.0]);
        assert!((c.size[0] - 125.0).abs() < 1e-3 && c.size[1] == 100.0, "it lies as the box does: {:?}", c.size);
    }

    #[test]
    fn a_line_levels_the_box_and_it_stays_inside() {
        let mut c = full();
        c.level_by([10.0, 10.0], [110.0, 20.0]);
        assert!((c.rot - 0.1f32.atan()).abs() < 1e-4);
        c.level_by([10.0, 10.0], [20.0, 110.0]);
        assert!((c.rot + 0.1f32.atan()).abs() < 1e-4, "nearly upright becomes upright");
        c.keep_inside(200.0, 100.0);
        assert!(c.corners().iter().all(|p| p[0] > -0.01 && p[1] > -0.01 && p[0] < 200.01 && p[1] < 100.01));
        // It ends on whole pixels, so the shape is right to within one.
        assert!(c.size[0] > 120.0 && c.size[0].fract() == 0.0 && (c.size[0] - c.size[1] * 2.0).abs() <= 2.0, "{:?}", c.size);
    }

    #[test]
    fn a_quad_keeps_its_longest_edges() {
        let mut c = full();
        c.quad = Some([[50.0, 0.0], [150.0, 0.0], [200.0, 100.0], [0.0, 100.0]]);
        assert_eq!(c.out_size(9999), [200, 112]);
    }

    #[test]
    fn guides_stay_in_the_box() {
        for (g, _) in GUIDES {
            for l in guide_lines(g, [300.0, 200.0]) {
                assert!(l.iter().flatten().all(|v| (-0.001..=1.001).contains(v)), "{g:?}");
            }
        }
    }

    #[test]
    fn content_is_what_is_not_clear_or_not_the_border() {
        let clear = |p: &[u8]| p[1] == 0;
        let mut px = vec![0u8; 10 * 8 * 2];
        px[(3 * 10 + 4) * 2 + 1] = 255;
        px[(5 * 10 + 7) * 2 + 1] = 9;
        assert_eq!(content(&px, 2, &clear, 10), IRect::new(4, 3, 8, 6));
        let mut px = [200u8, 255].repeat(80);
        px[(2 * 10 + 1) * 2] = 10;
        assert_eq!(content(&px, 2, &clear, 10), IRect::new(1, 2, 2, 3));
        assert!(content(&[200u8, 255].repeat(80), 2, &clear, 10).is_empty());
    }
}
