//! Commands for paths and shapes: to a selection and back, drawn along with the brush,
//! filled, joined with each other, letters to shapes. And what the options bar has for them.

use egui::Ui;

use crate::app::{App, ShapeKind, Tool};
use crate::brush::{Brush, Sample};
use crate::canvas::Op;
use crate::pathops::{self, JOINS, Join};
use crate::source::Source;
use crate::theme::Tip;
use crate::vector::{CAPS, Path, Vector, render_all};

type P = [f32; 2];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cmd {
    ToSelection,
    FromSelection,
    /// The current brush along the paths, on a layer of its own.
    Stroke,
    Fill,
    RoundCorners,
    /// With the shape layer below, by its place in `JOINS`.
    Join(u8),
    /// Text and lines become shapes.
    ToShapes,
    /// The point the path tool picked: away, or between corner and curve.
    DeletePoint,
    TurnPoint,
    SvgOpen,
    SvgSave,
    /// A new speech balloon in the middle of the view, by its place in `balloon::KINDS`.
    Balloon(u8),
    /// New speed (true) or focus lines.
    Rays(bool),
    EditRays,
    /// A fill layer with the dots of a comic page.
    Tone,
    /// The active panel, or the whole picture, as a grid of panels.
    Panels,
}

/// Names of the width profiles of a line.
pub const TAPERS: [&str; 5] = ["Even", "Thin ends", "Thin end", "Thin start", "Thin middle"];

/// What the shape and path tools draw next, beside the look.
pub struct Extra {
    /// Corners of a polygon, tips of a star.
    pub sides: usize,
    /// Of a star: the inner corners, in parts of the outer ones.
    pub inner: f32,
    /// Radius of rounded corners.
    pub round: f32,
    /// Drawing along a path starts and ends with little pressure.
    pub pressure: bool,
}

impl Default for Extra {
    fn default() -> Self {
        Self { sides: 5, inner: 0.45, round: 0.0, pressure: true }
    }
}

/// The width factor of a profile, `t` along the line.
fn taper(k: usize, t: f32) -> f32 {
    let rise = |t: f32| (t.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin();
    match k {
        1 => (t * std::f32::consts::PI).sin().max(0.0).sqrt(),
        2 => rise(1.0 - t),
        3 => rise(t),
        4 => 1.0 - 0.75 * (t * std::f32::consts::PI).sin().max(0.0),
        _ => 1.0,
    }
}

/// Gives a path a width profile. Long pieces get points in between, so that it is smooth.
pub fn set_taper(p: &mut Path, k: usize) {
    if k == 0 {
        p.pts.iter_mut().for_each(|a| a.w = 1.0);
        return;
    }
    // Four pieces are enough to follow every profile.
    while p.segs() > 0 && p.segs() < 4 {
        for i in (0..p.segs()).rev() {
            p.split(i, 0.5);
        }
    }
    let whole = p.length().max(1e-6);
    let mut at = vec![0.0; p.pts.len()];
    let (mut s, mut last) = (0.0, None::<P>);
    p.walk(0.0, &mut |seg, t, q| {
        if let Some(l) = last {
            s += (q[0] - l[0]).hypot(q[1] - l[1]);
        }
        last = Some(q);
        if t >= 1.0 && seg + 1 < at.len() {
            at[seg + 1] = s;
        }
    });
    for (a, s) in p.pts.iter_mut().zip(at) {
        a.w = taper(k, s / whole);
    }
}

impl App {
    /// The outline of the shape tool between two points.
    pub(crate) fn shape_curve(&self, a: P, b: P) -> Path {
        let x = &self.vector.extra;
        let p = match self.shape {
            ShapeKind::Line => return Path::line(a, b),
            ShapeKind::Ellipse => return Path::ellipse(a, b),
            ShapeKind::Rect => Path::rect(a, b),
            ShapeKind::Polygon => pathops::regular(a, b, x.sides, None),
            ShapeKind::Star => pathops::regular(a, b, x.sides, Some(x.inner)),
        };
        if x.round > 0.0 { pathops::round_corners(&p, x.round) } else { p }
    }

    pub(crate) fn path_act(&mut self, c: Cmd) {
        match c {
            Cmd::ToSelection => self.path_to_selection(),
            Cmd::FromSelection => self.selection_to_path(),
            Cmd::Stroke => self.stroke_path(),
            Cmd::Fill => self.fill_path(),
            Cmd::RoundCorners => self.round_path(),
            Cmd::Join(k) => self.join_shapes(JOINS[k as usize % JOINS.len()].0),
            Cmd::ToShapes => self.to_shapes(),
            Cmd::DeletePoint | Cmd::TurnPoint => {
                if !self.vec_point(c == Cmd::DeletePoint) {
                    self.say("Pick a point with the path tool first");
                }
            }
            Cmd::SvgOpen => self.svg_open(),
            Cmd::SvgSave => self.svg_save(),
            Cmd::Balloon(k) => self.new_balloon(k),
            Cmd::Rays(speed) => self.new_rays(speed),
            Cmd::EditRays => self.edit_rays(),
            Cmd::Tone => self.new_tone(),
            Cmd::Panels => self.panel_grid(),
        }
    }

    /// The shapes of the active layer, or a word about why there are none.
    fn path_parts(&mut self) -> Option<Vec<Vector>> {
        let v = self.canvas.active_source().and_then(|s| s.parts());
        if v.is_none() {
            self.say("Pick a shape or text layer first");
        }
        v
    }

    fn path_to_selection(&mut self) {
        let Some(parts) = self.path_parts() else { return };
        let open = parts.iter().all(|v| v.paths.iter().all(|p| !p.closed));
        // The area the paths enclose; lines that enclose nothing count with their width.
        let parts: Vec<Vector> = parts.into_iter().map(|v| Vector { fill_on: !open, line_on: open, ..v }).collect();
        let mut mask = vec![0u8; self.canvas.w as usize * self.canvas.h as usize];
        if let Some((r, px)) = render_all(&parts, self.canvas.full()) {
            for (y, row) in px.chunks_exact(r.w() as usize * 4).enumerate() {
                let at = (r.y0 as usize + y) * self.canvas.w as usize + r.x0 as usize;
                mask[at..at + r.w() as usize].iter_mut().zip(row.chunks_exact(4)).for_each(|(m, p)| *m = p[3]);
            }
        }
        self.set_selection_mask(mask, self.sel_mode);
    }

    fn selection_to_path(&mut self) {
        let Some(s) = &self.canvas.sel else {
            self.say("Select something first");
            return;
        };
        let Some(o) = crate::raster::mask_outline(&s.mask, self.canvas.w, self.canvas.h) else {
            self.say("The edge of the selection is too ragged for a path. Smooth it with Select > Feather first");
            return;
        };
        let paths: Vec<Path> = o.iter().map(|o| crate::pathfit::outline(o)).filter(|p| p.pts.len() > 1).collect();
        if paths.is_empty() {
            self.say("The selection has no edge inside the picture");
            return;
        }
        let v = Vector { paths, fill: self.bg, line: self.color, holes: true, ..self.vector.look.clone() };
        self.canvas.add_vector(&self.gpu, v);
        self.tool = Tool::Path;
    }

    /// Turns the layer just made into the only thing the last history step undoes.
    fn one_new_layer(&mut self, id: u64, steps: usize, label: &'static str) {
        // The strokes on the new layer go with it.
        while self.canvas.undo.len() > steps {
            self.canvas.undo.pop();
        }
        self.canvas.push_history(label, vec![Op::Remove { id }]);
    }

    fn stroke_path(&mut self) {
        if self.brush.smudge {
            self.say("Pick a painting brush to draw along the path with");
            return;
        }
        let Some(parts) = self.path_parts() else { return };
        let paths: Vec<Path> = parts.into_iter().flat_map(|v| v.paths).filter(|p| p.segs() > 0).collect();
        if paths.is_empty() {
            self.say("The layer has no path");
            return;
        }
        let from = self.canvas.active;
        let id = self.canvas.add_temp_layer(&self.gpu, &format!("{} brush", self.canvas.layers[from].name));
        let steps = self.canvas.undo.len();
        let brush = Brush { smoothing: 0.0, ..self.brush.clone() };
        let style = self.brush_style(&brush, false);
        if !self.canvas.begin_stroke(&self.gpu, style) {
            self.canvas.drop_temp_layer(id);
            return;
        }
        (self.engine.mirror_x, self.engine.mirror_y, self.engine.string) = (None, None, 0.0);
        self.canvas.radial = None;
        self.engine.pixel = None;
        self.engine_setup(0);
        for p in &paths {
            let whole = p.length().max(1e-6);
            let mut pts: Vec<(P, f32)> = Vec::new();
            p.walk(0.0, &mut |seg, t, q| {
                let (a, b) = (p.pts[seg].w, p.pts[(seg + 1) % p.pts.len()].w);
                pts.push((q, a + (b - a) * t));
            });
            // The width of the line and, with simulated pressure, thin ends.
            let thin = self.vector.extra.pressure && !p.closed;
            let sample = |q: P, w: f32, s: f32| Sample { x: q[0], y: q[1], pressure: (w * if thin { taper(1, s / whole).max(0.05) } else { 1.0 }).clamp(0.0, 1.0), ..Default::default() };
            // Straight pieces need points too, or the pressure would jump.
            let step = (whole / 64.0).max(1.0);
            self.stamps.clear();
            self.engine.begin(sample(pts[0].0, pts[0].1, 0.0), &brush, &mut self.stamps);
            let mut s = 0.0;
            for w in pts.windows(2) {
                let ((a, x), (b, y)) = (w[0], w[1]);
                let l = (b[0] - a[0]).hypot(b[1] - a[1]);
                let n = (l / step).ceil().max(1.0) as usize;
                for i in 1..=n {
                    let t = i as f32 / n as f32;
                    self.engine.add(sample([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t], x + (y - x) * t, s + l * t), &brush, &mut self.stamps);
                }
                s += l;
            }
            self.engine.end(&brush, &mut self.stamps);
            self.canvas.add_stamps(&mut self.gpu, &self.stamps);
            self.canvas.add_second(self.engine.second_dabs());
        }
        self.canvas.end_stroke(&mut self.gpu, "Stroke path");
        self.one_new_layer(id, steps, "Stroke path");
        self.remember_color();
        self.say("The brush followed the path on a layer of its own");
    }

    fn fill_path(&mut self) {
        let Some(parts) = self.path_parts() else { return };
        let parts: Vec<Vector> = parts.into_iter().map(|v| Vector { fill_on: true, line_on: false, fill: self.color, ..v }).collect();
        let mut px = render_all(&parts, self.canvas.full());
        // Inside the selection, as every fill.
        if let (Some((r, px)), Some(s)) = (&mut px, &self.canvas.sel) {
            let w = r.w() as usize;
            for (k, p) in px.chunks_exact_mut(4).enumerate() {
                let m = s.mask[(r.y0 as usize + k / w) * self.canvas.w as usize + r.x0 as usize + k % w] as u32;
                p.iter_mut().for_each(|v| *v = ((*v as u32 * m + 127) / 255) as u8);
            }
        }
        if px.is_none() {
            self.say("The paths enclose nothing inside the picture");
            return;
        }
        let name = format!("{} fill", self.canvas.layers[self.canvas.active].name);
        let id = self.canvas.add_temp_layer(&self.gpu, &name);
        let tex = self.canvas.drawn_tex(&self.gpu, px);
        let i = self.canvas.active;
        self.canvas.swap_pixels(&self.gpu, i, tex);
        self.canvas.commit_temp_layer(id, "Fill path");
        self.remember_color();
    }

    fn round_path(&mut self) {
        let Some(v) = self.canvas.active_vector() else {
            self.say("Pick a shape layer first");
            return;
        };
        let r = if self.vector.extra.round > 0.0 { self.vector.extra.round } else { 20.0 };
        let mut v = v.clone();
        v.paths.iter_mut().for_each(|p| *p = pathops::round_corners(p, r));
        self.vec_put(v, "Round corners");
        self.say(format!("Corners rounded by {r:.0} px. The radius is in the bar of the shape tool"));
    }

    /// The active shape with the one below it, or the paths of the active shape with each
    /// other when there is none.
    fn join_shapes(&mut self, how: Join) {
        let Some(top) = self.canvas.active_vector().cloned() else {
            self.say("Pick the upper one of two shape layers first");
            return;
        };
        let label = JOINS.iter().find(|j| j.0 == how).map_or("Join shapes", |j| j.1);
        let (a, parent) = (self.canvas.active, self.canvas.layers[self.canvas.active].parent);
        let below = (0..a).rev().find(|&i| self.canvas.layers[i].parent == parent);
        let low = below.and_then(|i| match self.canvas.layers[i].source.as_deref() {
            Some(Source::Vector(v)) => Some((i, v.clone())),
            _ => None,
        });
        let done = |v: &Vector, paths: Vec<Path>| Vector { paths, holes: true, wind: true, ..v.clone() };
        let Some((i, low)) = low else {
            if top.paths.len() < 2 {
                self.say("There is no shape layer right below this one");
                return;
            }
            let mut all = Vector { paths: vec![top.paths[0].clone()], ..top.clone() };
            for p in &top.paths[1..] {
                let paths = pathops::join(&all, &Vector { paths: vec![p.clone()], ..Default::default() }, how);
                all = done(&top, paths);
            }
            self.vec_put(all, label);
            return;
        };
        let v = done(&low, pathops::join(&low, &top, how));
        if v.paths.is_empty() {
            self.say("Nothing would be left of the shapes");
            return;
        }
        let id = self.canvas.layers[i].id;
        let tex = self.canvas.draw_vector(&self.gpu, &v, self.canvas.full());
        let Some(op) = self.canvas.swap_source(&self.gpu, id, Some(Box::new(Source::Vector(v))), Some(tex)) else { return };
        let gone = self.canvas.layers.remove(a);
        self.canvas.active = i;
        self.canvas.mark_all_dirty();
        self.canvas.push_history(label, vec![Op::Insert { index: a, layer: Box::new(gone) }, op]);
    }

    /// Text and lines as shape layers, one for every colour, in a group when there are several.
    fn to_shapes(&mut self) {
        let i = self.canvas.active;
        let parts = match self.canvas.active_source() {
            Some(s @ (Source::Text(_) | Source::Rays(_))) => s.parts().unwrap_or_default(),
            _ => {
                self.say("Pick a text layer or a layer with speed or focus lines first");
                return;
            }
        };
        let parts: Vec<Vector> = parts.into_iter().filter(|v| !v.paths.is_empty()).collect();
        if parts.is_empty() {
            self.say("The layer is empty");
            return;
        }
        let name = self.canvas.layers[i].name.clone();
        if parts.len() == 1 {
            let v = parts.into_iter().next().unwrap_or_default();
            let tex = self.canvas.draw_vector(&self.gpu, &v, self.canvas.full());
            let id = self.canvas.layers[i].id;
            if let Some(op) = self.canvas.swap_source(&self.gpu, id, Some(Box::new(Source::Vector(v))), Some(tex)) {
                self.canvas.push_history("Convert to shapes", vec![op]);
            }
        } else {
            // The group takes the place and the settings of the layer.
            let mut g = self.canvas.create_group(&self.gpu, &name);
            let l = &self.canvas.layers[i];
            (g.parent, g.opacity, g.blend, g.visible) = (l.parent, l.opacity, l.blend, l.visible);
            let mut ops = vec![Op::Remove { id: g.id }];
            let gid = g.id;
            let gone = self.canvas.layers.remove(i);
            self.canvas.layers.insert(i, g);
            self.canvas.active = i;
            for (k, v) in parts.into_iter().enumerate() {
                self.canvas.active = self.canvas.index_of(gid).unwrap_or(i);
                let id = self.canvas.place_source(&self.gpu, &format!("{name} {}", k + 1), Source::Vector(v));
                ops.push(Op::Remove { id });
            }
            self.canvas.active = self.canvas.index_of(gid).unwrap_or(i);
            self.canvas.mark_all_dirty();
            ops.push(Op::Insert { index: i, layer: Box::new(gone) });
            self.canvas.push_history("Convert to shapes", ops);
        }
        self.tool = Tool::Path;
    }

    /// Changes the active shape as one history step.
    pub(crate) fn vec_put(&mut self, v: Vector, label: &'static str) {
        self.vec_show(v);
        self.vec_settle(label);
    }

    // ---------- in the bar ----------

    /// Corners, ends, dashes and arrows, after line and fill. True when something changed.
    pub(crate) fn look_bar(&mut self, ui: &mut Ui, v: &mut Vector) {
        ui.add_enabled_ui(v.line_on, |ui| {
            egui::ComboBox::from_id_salt("line caps").width(76.0).selected_text(CAPS[v.cap as usize % CAPS.len()]).show_ui(ui, |ui| {
                for (k, n) in CAPS.iter().enumerate() {
                    ui.selectable_value(&mut v.cap, k as u8, *n);
                }
            }).response.tip("How open lines end");
            let mut on = v.dash[1] > 0.0;
            if ui.checkbox(&mut on, "Dashed").changed() {
                v.dash = if on { [3.0, 2.0] } else { [0.0, 0.0] };
            }
            if on {
                ui.add(egui::DragValue::new(&mut v.dash[0]).range(0.0..=100.0).speed(0.05).max_decimals(1)).tip("Length of a dash, in widths of the line. 0 with round ends makes dots");
                ui.add(egui::DragValue::new(&mut v.dash[1]).range(0.1..=100.0).speed(0.05).max_decimals(1)).tip("Gap between two dashes, in widths of the line");
            }
            ui.checkbox(&mut v.tips[0], "Arrow at start");
            ui.checkbox(&mut v.tips[1], "at end");
            if !v.paths.is_empty() {
                egui::ComboBox::from_id_salt("line taper").width(92.0).selected_text("Line width").show_ui(ui, |ui| {
                    for (k, n) in TAPERS.iter().enumerate() {
                        if ui.button(*n).clicked() {
                            v.paths.iter_mut().for_each(|p| set_taper(p, k));
                        }
                    }
                }).response.tip("How the width changes along the line");
            }
        });
    }

    /// The width at the picked point, and what can be done with the paths.
    pub(crate) fn point_bar(&mut self, ui: &mut Ui, v: &mut Vector) {
        if let Some((p, i)) = self.vec_sel() {
            if let Some(a) = v.paths.get_mut(p).and_then(|p| p.pts.get_mut(i)) {
                let mut w = a.w * 100.0;
                if ui.add_enabled(v.line_on, egui::DragValue::new(&mut w).range(0.0..=400.0).speed(1.0).max_decimals(0).suffix(" %")).tip("Width of the line at the picked point").changed() {
                    a.w = w / 100.0;
                }
            }
        }
        ui.menu_button("Path", |ui| self.path_menu(ui));
    }

    /// Sides of a polygon, tips of a star, rounded corners.
    pub(crate) fn shape_bar(&mut self, ui: &mut Ui) {
        let x = &mut self.vector.extra;
        match self.shape {
            ShapeKind::Polygon => {
                ui.add(egui::DragValue::new(&mut x.sides).range(3..=60).suffix(" sides"));
            }
            ShapeKind::Star => {
                ui.add(egui::DragValue::new(&mut x.sides).range(3..=60).suffix(" tips"));
                let mut k = x.inner * 100.0;
                if ui.add(egui::DragValue::new(&mut k).range(5.0..=95.0).max_decimals(0).suffix(" %")).tip("How far the inner corners are out").changed() {
                    x.inner = k / 100.0;
                }
            }
            _ => {}
        }
        if !matches!(self.shape, ShapeKind::Line | ShapeKind::Ellipse) {
            ui.add(egui::DragValue::new(&mut x.round).range(0.0..=2000.0).speed(0.5).max_decimals(0).suffix(" px")).tip("Radius of the corners");
        }
    }

    /// The entries of Layer > Paths and shapes, also in the bar of the path tool.
    pub(crate) fn path_menu(&mut self, ui: &mut Ui) {
        use crate::app::Action::Path as A;
        self.item(ui, "Path to selection", "", A(Cmd::ToSelection));
        self.item(ui, "Selection to path", "", A(Cmd::FromSelection));
        self.item(ui, "Draw along with the brush", "", A(Cmd::Stroke));
        ui.checkbox(&mut self.vector.extra.pressure, "Thin ends, like a pen");
        self.item(ui, "Fill with foreground colour", "", A(Cmd::Fill));
        ui.separator();
        for (k, (_, n)) in JOINS.iter().enumerate() {
            self.item(ui, n, "", A(Cmd::Join(k as u8)));
        }
        ui.separator();
        self.item(ui, "Round corners", "", A(Cmd::RoundCorners));
        self.item(ui, "Point between corner and curve", "Alt+click", A(Cmd::TurnPoint));
        self.item(ui, "Delete point", "Delete", A(Cmd::DeletePoint));
        ui.separator();
        self.item(ui, "Text or lines to shapes", "", A(Cmd::ToShapes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapers_are_smooth_and_leave_the_path_alone() {
        for k in 0..TAPERS.len() {
            let mut p = Path::line([0.0, 0.0], [100.0, 0.0]);
            set_taper(&mut p, k);
            assert!(p.pts.iter().all(|a| (0.0..=1.0).contains(&a.w) && a.p[1] == 0.0));
            assert!((p.length() - 100.0).abs() < 1e-3);
            let (first, last) = (p.pts[0].w, p.pts[p.pts.len() - 1].w);
            let want = [(1.0, 1.0), (0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)][k];
            assert!((first - want.0).abs() < 1e-3 && (last - want.1).abs() < 1e-3, "{}: {first} {last}", TAPERS[k]);
        }
    }
}
